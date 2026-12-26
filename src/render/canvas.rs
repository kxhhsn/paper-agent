//! An 8-bit grey canvas with exact-area antialiasing.
//!
//! Shapes and glyph outlines share one rasteriser. It accumulates the signed
//! area each edge covers, so a pixel's value is its true coverage and the
//! final one-bit threshold follows the ideal outline.

use std::cell::RefCell;

/// A rectangle with exclusive right and bottom edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub const fn width(&self) -> i32 {
        self.x1 - self.x0
    }
    pub const fn height(&self) -> i32 {
        self.y1 - self.y0
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x0..self.x1).contains(&x) && (self.y0..self.y1).contains(&y)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

#[derive(Default, Clone)]
pub struct Path {
    points: Vec<(f32, f32)>,
    starts: Vec<usize>,
}

impl Path {
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.starts.push(self.points.len());
        self.points.push((x, y));
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.points.push((x, y));
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (x0, y0) = *self.points.last().unwrap_or(&(x, y));
        let bend = (x0 - 2.0 * cx + x).hypot(y0 - 2.0 * cy + y);
        let steps = ((bend * 2.0).sqrt().ceil() as usize).clamp(1, 32);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            self.line_to(u * u * x0 + 2.0 * u * t * cx + t * t * x, u * u * y0 + 2.0 * u * t * cy + t * t * y);
        }
    }

    pub fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (x0, y0) = *self.points.last().unwrap_or(&(x, y));
        let bend = (x0 - 2.0 * ax + bx).hypot(y0 - 2.0 * ay + by).max((ax - 2.0 * bx + x).hypot(ay - 2.0 * by + y));
        let steps = ((bend * 3.0).sqrt().ceil() as usize).clamp(1, 48);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.line_to(a * x0 + b * ax + c * bx + d * x, a * y0 + b * ay + c * by + d * y);
        }
    }

    /// An arc from `from` to `to` radians, joined to the current contour.
    fn arc(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, from: f32, to: f32) {
        let steps = ((to - from).abs() * rx.max(ry).max(1.0).sqrt() * 2.0).ceil().max(2.0) as usize;
        for i in 0..=steps {
            let a = from + (to - from) * i as f32 / steps as f32;
            self.line_to(cx + a.cos() * rx, cy + a.sin() * ry);
        }
    }

    /// Ellipse; the inner edge of a ring runs the other way to cut a hole.
    pub fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, hole: bool) {
        if rx <= 0.0 || ry <= 0.0 {
            return;
        }
        self.starts.push(self.points.len());
        let turn = if hole { -std::f32::consts::TAU } else { std::f32::consts::TAU };
        self.arc(cx, cy, rx, ry, 0.0, turn);
    }

    pub fn round_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, hole: bool) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let r = r.clamp(0.0, ((x1 - x0) / 2.0).min((y1 - y0) / 2.0));
        let q = std::f32::consts::FRAC_PI_2;
        let mut corners =
            [(x1 - r, y1 - r, 0.0), (x0 + r, y1 - r, q), (x0 + r, y0 + r, 2.0 * q), (x1 - r, y0 + r, 3.0 * q)];
        self.starts.push(self.points.len());
        if hole {
            corners.reverse();
        }
        for (cx, cy, a) in corners {
            if r == 0.0 {
                self.line_to(cx, cy);
            } else if hole {
                self.arc(cx, cy, r, r, a + q, a);
            } else {
                self.arc(cx, cy, r, r, a, a + q);
            }
        }
    }

    pub fn polygon(&mut self, points: &[(f32, f32)]) {
        self.starts.push(self.points.len());
        self.points.extend_from_slice(points);
    }

    fn contours(&self) -> impl Iterator<Item = &[(f32, f32)]> {
        self.starts.iter().enumerate().map(|(i, &start)| {
            let end = self.starts.get(i + 1).copied().unwrap_or(self.points.len());
            &self.points[start..end]
        })
    }

    fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let (&(x, y), rest) = self.points.split_first()?;
        let mut b = (x, y, x, y);
        for &(x, y) in rest {
            b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
        }
        (b.0.is_finite() && b.1.is_finite() && b.2.is_finite() && b.3.is_finite()).then_some(b)
    }
}

/// Coverage of a path, positioned on the pixel grid.
#[derive(Clone, Debug, Default)]
pub struct Mask {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub cover: Vec<u8>,
}

thread_local! {
    static SCRATCH: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

pub fn rasterize(path: &Path) -> Mask {
    let Some((left, top, right, bottom)) = path.bounds() else { return Mask::default() };
    let (x, y) = (left.floor() as i32, top.floor() as i32);
    let (w, h) = ((right.ceil() as i32 - x) as usize, (bottom.ceil() as i32 - y) as usize);
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return Mask::default();
    }
    SCRATCH.with_borrow_mut(|area| {
        // Two spare columns take the contribution of edges on the right border.
        let stride = w + 2;
        area.clear();
        area.resize(stride * h, 0.0);
        for contour in path.contours() {
            let mut from = contour[contour.len() - 1];
            for &to in contour {
                edge(area, stride, h, (from.0 - x as f32, from.1 - y as f32), (to.0 - x as f32, to.1 - y as f32));
                from = to;
            }
        }
        let mut cover = vec![0u8; w * h];
        for (line, out) in area.chunks_exact(stride).zip(cover.chunks_exact_mut(w)) {
            let mut sum = 0.0f32;
            for (delta, out) in line.iter().zip(out) {
                sum += delta;
                *out = (sum.abs().min(1.0) * 255.0 + 0.5) as u8;
            }
        }
        Mask { x, y, w, h, cover }
    })
}

/// Add one directed edge to the signed area buffer.
fn edge(area: &mut [f32], stride: usize, h: usize, p0: (f32, f32), p1: (f32, f32)) {
    if p0.1 == p1.1 {
        return;
    }
    let (dir, top, end) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
    let slope = (end.0 - top.0) / (end.1 - top.1);
    let mut x = top.0;
    let last = h.min(end.1.ceil() as usize);
    for row in top.1 as usize..last {
        let line = &mut area[row * stride..(row + 1) * stride];
        let dy = ((row + 1) as f32).min(end.1) - (row as f32).max(top.1);
        let next = x + slope * dy;
        let d = dy * dir;
        let (x0, x1) = if x < next { (x, next) } else { (next, x) };
        let x0 = x0.max(0.0);
        let first = x0.floor();
        let i = first as usize;
        let ceil = x1.ceil();
        let j = ceil as usize;
        if j <= i + 1 {
            // Entirely inside one column.
            let middle = 0.5 * (x0 + x1) - first;
            line[i] += d - d * middle;
            line[i + 1] += d * middle;
        } else {
            let s = 1.0 / (x1 - x0);
            let left = x0 - first;
            let a0 = 0.5 * s * (1.0 - left) * (1.0 - left);
            let right = x1 - ceil + 1.0;
            let am = 0.5 * s * right * right;
            line[i] += d * a0;
            if j == i + 2 {
                line[i + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - left);
                line[i + 1] += d * (a1 - a0);
                for cell in &mut line[i + 2..j - 1] {
                    *cell += d * s;
                }
                let a2 = a1 + (j - i - 3) as f32 * s;
                line[j - 1] += d * (1.0 - a2 - am);
            }
            line[j] += d * am;
        }
        x = next;
    }
}

impl Gray {
    pub fn new(w: usize, h: usize, value: u8) -> Self {
        Self { w, h, px: vec![value; w * h] }
    }

    pub fn fill_rect(&mut self, r: Rect, value: u8) {
        let (x0, x1) = (r.x0.clamp(0, self.w as i32) as usize, r.x1.clamp(0, self.w as i32) as usize);
        let (y0, y1) = (r.y0.clamp(0, self.h as i32) as usize, r.y1.clamp(0, self.h as i32) as usize);
        if x0 < x1 {
            for row in y0..y1 {
                self.px[row * self.w + x0..row * self.w + x1].fill(value);
            }
        }
    }

    /// Blend `value` through a coverage mask.
    pub fn blend(&mut self, mask: &Mask, dx: i32, dy: i32, value: u8) {
        let (left, top) = (mask.x + dx, mask.y + dy);
        let x0 = left.max(0);
        let x1 = (left + mask.w as i32).min(self.w as i32);
        if x0 >= x1 {
            return;
        }
        for row in top.max(0)..(top + mask.h as i32).min(self.h as i32) {
            let from = (row - top) as usize * mask.w;
            let cover = &mask.cover[from + (x0 - left) as usize..from + (x1 - left) as usize];
            let line = row as usize * self.w;
            let out = &mut self.px[line + x0 as usize..line + x1 as usize];
            for (out, &a) in out.iter_mut().zip(cover) {
                let mix = *out as i32 * (255 - a as i32) + value as i32 * a as i32;
                *out = ((mix * 257 + 32768) >> 16) as u8;
            }
        }
    }

    pub fn fill(&mut self, path: &Path, value: u8) {
        self.blend(&rasterize(path), 0, 0, value);
    }

    pub fn paste(&mut self, src: &Gray, x: i32, y: i32) {
        for row in 0..src.h as i32 {
            let ty = y + row;
            let (x0, x1) = (x.max(0), (x + src.w as i32).min(self.w as i32));
            if ty < 0 || ty >= self.h as i32 || x0 >= x1 {
                continue;
            }
            let from = row as usize * src.w;
            let to = ty as usize * self.w;
            self.px[to + x0 as usize..to + x1 as usize]
                .copy_from_slice(&src.px[from + (x0 - x) as usize..from + (x1 - x) as usize]);
        }
    }

    /// Paste through a mask of the same size, for pictures with round corners.
    pub fn paste_masked(&mut self, src: &Gray, mask: &Mask, x: i32, y: i32) {
        for row in 0..src.h.min(mask.h) {
            let ty = y as usize + row;
            for col in 0..src.w.min(mask.w) {
                let tx = x as usize + col;
                if ty < self.h && tx < self.w && mask.cover[row * mask.w + col] >= 128 {
                    self.px[ty * self.w + tx] = src.px[row * src.w + col];
                }
            }
        }
    }

    // The drawing calls below take pixel positions the way the original layout
    // was written: whole numbers name pixels and both ends are included.

    /// A line through pixel centres with square ends.
    pub fn line(&mut self, points: &[(i32, i32)], width: i32, value: u8) {
        let (before, after) = ((width - 1) / 2, width / 2);
        // Round joints keep polylines closed at sharp turns.
        if width > 2 && points.len() > 2 {
            let shift = if width % 2 == 0 { 1.0 } else { 0.5 };
            for &(x, y) in &points[1..points.len() - 1] {
                let mut joint = Path::default();
                joint.ellipse(x as f32 + shift, y as f32 + shift, width as f32 / 2.0, width as f32 / 2.0, false);
                self.fill(&joint, value);
            }
        }
        for pair in points.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            if y0 == y1 {
                self.fill_rect(Rect::new(x0.min(x1), y0 - before, x0.max(x1) + 1, y0 + after + 1), value);
            } else if x0 == x1 {
                self.fill_rect(Rect::new(x0 - before, y0.min(y1), x0 + after + 1, y0.max(y1) + 1), value);
            } else {
                let shift = if width % 2 == 0 { 1.0 } else { 0.5 };
                let (ax, ay) = (x0 as f32 + shift, y0 as f32 + shift);
                let (bx, by) = (x1 as f32 + shift, y1 as f32 + shift);
                let length = (bx - ax).hypot(by - ay);
                let (nx, ny) = ((ay - by) / length, (bx - ax) / length);
                let half = width as f32 / 2.0;
                let mut path = Path::default();
                path.polygon(&[
                    (ax + nx * half, ay + ny * half),
                    (bx + nx * half, by + ny * half),
                    (bx - nx * half, by - ny * half),
                    (ax - nx * half, ay - ny * half),
                ]);
                self.fill(&path, value);
            }
        }
    }

    pub fn polygon(&mut self, points: &[(i32, i32)], value: u8) {
        // Grow by half a pixel so the outline pixels named by the corners are filled.
        let n = points.len() as f32;
        let (cx, cy) = points.iter().fold((0.0, 0.0), |c, p| (c.0 + p.0 as f32 / n, c.1 + p.1 as f32 / n));
        let grow = |v: i32, c: f32| {
            let v = v as f32;
            v + 0.5
                + if v > c {
                    0.5
                } else if v < c {
                    -0.5
                } else {
                    0.0
                }
        };
        let points: Vec<(f32, f32)> = points.iter().map(|p| (grow(p.0, cx), grow(p.1, cy))).collect();
        let mut path = Path::default();
        path.polygon(&points);
        self.fill(&path, value);
    }

    pub fn disc(&mut self, cx: i32, cy: i32, r: i32, value: u8) {
        let mut path = Path::default();
        path.ellipse(cx as f32 + 0.5, cy as f32 + 0.5, r as f32 + 0.5, r as f32 + 0.5, false);
        self.fill(&path, value);
    }

    pub fn ring(&mut self, cx: i32, cy: i32, r: i32, width: i32, value: u8) {
        let (cx, cy, r) = (cx as f32 + 0.5, cy as f32 + 0.5, r as f32 + 0.5);
        let mut path = Path::default();
        path.ellipse(cx, cy, r, r, false);
        path.ellipse(cx, cy, r - width as f32, r - width as f32, true);
        self.fill(&path, value);
    }

    /// Rounded rectangle including both corner pixels; `width` 0 fills it.
    pub fn round_rect(&mut self, (x0, y0, x1, y1): (i32, i32, i32, i32), radius: i32, width: i32, value: u8) {
        let (x0, y0, x1, y1) = (x0 as f32, y0 as f32, x1 as f32 + 1.0, y1 as f32 + 1.0);
        let (r, w) = (radius as f32, width as f32);
        let mut path = Path::default();
        path.round_rect(x0, y0, x1, y1, r, false);
        if width > 0 {
            path.round_rect(x0 + w, y0 + w, x1 - w, y1 - w, (r - w).max(0.0), true);
        }
        self.fill(&path, value);
    }

    /// Turn the shades of a picture into dots, for panels that show black and
    /// white much faster than anything between.
    pub fn dither(&mut self, area: Rect) {
        let (left, width) = (area.x0 as usize, area.width() as usize);
        // Errors of this row and of the one below, with a spare cell at both
        // ends.
        let (mut now, mut below) = (vec![0f32; width + 2], vec![0f32; width + 2]);
        for y in area.y0 as usize..area.y1 as usize {
            let row = &mut self.px[y * self.w + left..][..width];
            for (x, p) in row.iter_mut().enumerate() {
                // Black dots spread on paper, so the middle tones are raised.
                let wanted = (*p as f32 / 255.0).powf(0.75) + now[x + 1];
                let white = wanted >= 0.5;
                *p = if white { 255 } else { 0 };
                let error = (wanted - white as u8 as f32) / 16.0;
                now[x + 2] += error * 7.0;
                below[x] += error * 3.0;
                below[x + 1] += error * 5.0;
                below[x + 2] += error;
            }
            std::mem::swap(&mut now, &mut below);
            below.fill(0.0);
        }
    }

    /// Reduce to black and white, leaving pictures untouched.
    pub fn threshold(&mut self, keep: Option<Rect>) {
        for (y, line) in self.px.chunks_exact_mut(self.w).enumerate() {
            let y = y as i32;
            let (a, b) = match keep {
                Some(r) if (r.y0..r.y1).contains(&y) => (r.x0 as usize, r.x1 as usize),
                _ => (line.len(), line.len()),
            };
            let (head, tail) = line.split_at_mut(a);
            let tail = &mut tail[b - a..];
            for p in head.iter_mut().chain(tail) {
                *p = if *p >= 128 { 255 } else { 0 };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(mask: &Mask) -> f64 {
        mask.cover.iter().map(|&c| c as f64 / 255.0).sum()
    }

    #[test]
    fn coverage_equals_geometric_area() {
        let mut disc = Path::default();
        disc.ellipse(40.3, 37.8, 25.5, 25.5, false);
        assert!((area(&rasterize(&disc)) - std::f64::consts::PI * 25.5 * 25.5).abs() < 6.0);
        let mut ring = disc.clone();
        ring.ellipse(40.3, 37.8, 20.0, 20.0, true);
        assert!((area(&rasterize(&ring)) - std::f64::consts::PI * (25.5 * 25.5 - 400.0)).abs() < 6.0);
        let mut slanted = Path::default();
        slanted.polygon(&[(1.25, 2.5), (90.75, 11.0), (60.0, 70.5)]);
        let exact = 0.5 * ((90.75f64 - 1.25) * (70.5 - 2.5) - (60.0 - 1.25) * (11.0 - 2.5));
        assert!((area(&rasterize(&slanted)) - exact).abs() < 2.0);
    }

    #[test]
    fn lines_name_whole_pixels() {
        let mut g = Gray::new(40, 40, 255);
        g.line(&[(5, 10), (20, 10)], 2, 0);
        g.line(&[(30, 5), (30, 9)], 3, 0);
        let dark: Vec<(usize, usize)> = (0..1600).filter(|i| g.px[*i] == 0).map(|i| (i % 40, i / 40)).collect();
        assert_eq!(dark.iter().filter(|p| p.0 < 25).count(), 32);
        assert!(dark.contains(&(5, 10)) && dark.contains(&(20, 11)) && !dark.contains(&(21, 10)));
        assert_eq!(dark.iter().filter(|p| p.0 > 25).count(), 15);
        assert!(dark.contains(&(29, 5)) && dark.contains(&(31, 9)));
    }

    #[test]
    fn polylines_have_no_holes_in_either_direction() {
        let line = [(4, 30), (14, 12), (24, 26), (34, 8)];
        let mut back = line;
        back.reverse();
        for points in [line, back] {
            let mut g = Gray::new(40, 40, 255);
            g.line(&points, 3, 0);
            for pair in points.windows(2) {
                for i in 0..=20 {
                    let t = i as f32 / 20.0;
                    let x = pair[0].0 as f32 + (pair[1].0 - pair[0].0) as f32 * t;
                    let y = pair[0].1 as f32 + (pair[1].1 - pair[0].1) as f32 * t;
                    let p = g.px[y.round() as usize * 40 + x.round() as usize];
                    assert!(p < 128, "{x} {y} is {p}");
                }
            }
        }
    }

    #[test]
    fn drawing_outside_the_canvas_is_clipped() {
        let mut g = Gray::new(20, 20, 255);
        g.round_rect((-10, -10, 40, 40), 6, 3, 0);
        g.disc(-3, 25, 9, 0);
        g.line(&[(-5, -9), (30, 45)], 5, 0);
        g.paste(&Gray::new(30, 5, 7), -4, 18);
        assert_eq!(g.px[19 * 20], 7);
    }

    #[test]
    fn threshold_keeps_pictures() {
        let mut g = Gray::new(8, 4, 100);
        g.threshold(Some(Rect::new(2, 1, 5, 3)));
        assert_eq!(g.px.iter().filter(|p| **p == 100).count(), 6);
        assert_eq!(g.px.iter().filter(|p| **p == 0).count(), 26);
    }
}
