//! The current pictures and how they are sent.
//!
//! The version only moves when pixels change. A state change that looks the
//! same on the panel therefore costs the device nothing.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use parking_lot::Mutex;

use super::Panel;
use super::canvas::Gray;
use super::pages::{H_PX, Renderer, W};
use super::scene::Frame;
use crate::util;

/// Pictures that screens have. A picture is sent as the difference to one of
/// these.
const KEEP: usize = 12;
/// A difference larger than this may be more than the whole picture.
const SMALL: usize = 2048;

/// What a screen is told about its picture.
pub struct Answer {
    pub version: u64,
    /// The picture this one is the difference to.
    pub base: Option<u64>,
    pub body: Bytes,
}

/// The pictures of all views. Views are named by the screen they belong to;
/// the shared one has an empty name.
pub struct Frames {
    renderer: Mutex<Option<Renderer>>,
    /// Counts the pictures of all views together, so that a screen that is
    /// moved to another view never mistakes one picture for another.
    version: AtomicU64,
    views: Mutex<HashMap<String, Arc<Mutex<Shown>>>>,
    sent: Mutex<VecDeque<(u64, Arc<Packed>)>>,
}

struct Shown {
    frame: Option<Frame>,
    image: Gray,
    version: u64,
    packed: Option<Arc<Packed>>,
    png: Option<Bytes>,
}

/// A picture as the firmware keeps it.
#[derive(Debug, PartialEq, Eq)]
struct Packed {
    /// One bit per pixel, 1 is white. It is white below the shades.
    plane: Vec<u8>,
    /// Left, top, width and height of what is more than black and white, such
    /// as a cover. All of it is empty if there is no such thing.
    area: [u16; 4],
    /// Two pixels per byte, left pixel in the high half.
    shades: Vec<u8>,
}

impl Default for Frames {
    fn default() -> Self {
        // Devices remember the last version across a restart of this program,
        // so never start again from a number that was used before. The value
        // stays below 2^31, the range of the firmware's integers.
        let start = (util::unix_now() as u64 % 2_000_000) * 1000;
        Self {
            renderer: Mutex::new(None),
            version: AtomicU64::new(start),
            views: Mutex::default(),
            sent: Mutex::default(),
        }
    }
}

impl Frames {
    fn view(&self, name: &str) -> Arc<Mutex<Shown>> {
        let mut views = self.views.lock();
        if let Some(shown) = views.get(name) {
            return shown.clone();
        }
        let (w, h) = Panel::default().size();
        let blank = Shown {
            frame: None,
            image: Gray::new(w, h, 255),
            version: self.version.load(Ordering::Relaxed),
            packed: None,
            png: None,
        };
        views.entry(name.to_string()).or_insert_with(|| Arc::new(Mutex::new(blank))).clone()
    }

    /// Show `frame` in a view and return the version of the resulting picture.
    pub fn update(&self, view: &str, frame: Frame) -> u64 {
        let shown = self.view(view);
        let shown = &mut *shown.lock();
        if shown.frame.as_ref() == Some(&frame) {
            return shown.version;
        }
        let image = self.renderer.lock().get_or_insert_default().draw(&frame);
        if shown.frame.is_none() || image != shown.image {
            shown.image = image;
            shown.version = self.version.fetch_add(1, Ordering::Relaxed) + 1;
            shown.packed = None;
            shown.png = None;
        }
        shown.frame = Some(frame);
        shown.version
    }

    /// Give back the memory of views that do not exist any more.
    pub fn keep(&self, wanted: impl Fn(&str) -> bool) {
        self.views.lock().retain(|name, _| wanted(name));
    }

    pub fn has_chinese(&self) -> bool {
        self.renderer.lock().get_or_insert_default().fonts.has_chinese
    }

    /// The picture of a view for a screen that shows the one numbered `known`.
    pub fn answer(&self, view: &str, known: Option<u64>) -> Answer {
        let shown = self.view(view);
        let (version, packed) = {
            let shown = &mut *shown.lock();
            (shown.version, shown.packed.get_or_insert_with(|| Arc::new(Packed::new(&shown.image))).clone())
        };
        let old = {
            let sent = &mut *self.sent.lock();
            let old = known.and_then(|known| sent.iter().position(|(v, _)| *v == known)).and_then(|i| sent.remove(i));
            sent.retain(|(v, _)| *v != version);
            // The last ones are those that are still in use.
            sent.extend(old.clone());
            sent.push_back((version, packed.clone()));
            while sent.len() > KEEP {
                sent.pop_front();
            }
            old
        };
        if let Some((base, old)) = old {
            let part = packed.encode(Some(&old));
            // Two pages have little in common.
            let whole = if part.len() > SMALL { packed.encode(None) } else { Vec::new() };
            if whole.is_empty() || whole.len() >= part.len() {
                return Answer { version, base: Some(base), body: part.into() };
            }
            return Answer { version, base: None, body: whole.into() };
        }
        Answer { version, base: None, body: packed.encode(None).into() }
    }

    /// The picture of a view for a browser, and its version.
    pub fn png(&self, view: &str) -> (u64, Bytes) {
        let shown = self.view(view);
        let shown = &mut *shown.lock();
        let body = shown.png.get_or_insert_with(|| png(&shown.image).into());
        (shown.version, body.clone())
    }

    /// The picture of a view without shades, and its version: one bit per
    /// pixel, left pixel first, 1 is black.
    pub fn dots(&self, view: &str) -> (u64, Vec<u8>) {
        let shown = self.view(view);
        let shown = shown.lock();
        let runs = shown.image.px.as_chunks::<8>().0.iter();
        (shown.version, runs.map(|run| run.iter().fold(0, |byte, &v| byte << 1 | (v < 128) as u8)).collect())
    }
}

/// Rounded division by 17 maps 0..=255 onto the panel's 16 levels.
fn level(v: u8) -> u8 {
    ((v as u16 + 8) / 17) as u8
}

impl Packed {
    fn new(image: &Gray) -> Self {
        let mut plane: Vec<u8> = image
            .px
            .as_chunks::<8>()
            .0
            .iter()
            .map(|run| run.iter().fold(0, |byte, &v| byte << 1 | (level(v) >= 8) as u8))
            .collect();
        let shade = |v: &u8| v.wrapping_sub(9) < 238;
        let (mut left, mut right, mut top, mut bottom) = (W, 0, H_PX, 0);
        for (y, row) in image.px.as_chunks::<W>().0.iter().enumerate() {
            // Almost all rows are plain, and this finds out quickly.
            if !row.iter().fold(false, |any, v| any | shade(v)) {
                continue;
            }
            left = left.min(row.iter().position(shade).unwrap_or(W));
            right = right.max(row.iter().rposition(shade).map_or(0, |x| x + 1));
            (top, bottom) = (top.min(y), y + 1);
        }
        if right == 0 {
            return Self { plane, area: [0; 4], shades: Vec::new() };
        }
        let (left, right) = (left / 8, right.div_ceil(8));
        let mut shades = Vec::with_capacity((right - left) * 4 * (bottom - top));
        for y in top..bottom {
            plane[y * W / 8..][left..right].fill(0xff);
            shades.extend(pack4(&image.px[y * W..][left * 8..right * 8]));
        }
        let area = [left * 8, top, (right - left) * 8, bottom - top];
        Self { plane, area: area.map(|v| v as u16), shades }
    }

    /// All of the picture, or what is different from an earlier one: the
    /// plane, then a byte about the shades, their area, and the shades.
    fn encode(&self, old: Option<&Packed>) -> Vec<u8> {
        let mut body = Vec::with_capacity(self.plane.len() + 9 + self.shades.len());
        match old {
            Some(old) => body.extend(self.plane.iter().zip(&old.plane).map(|(new, old)| new ^ old)),
            None => body.extend(&self.plane),
        }
        let known = old.is_some_and(|old| (old.area, &old.shades) == (self.area, &self.shades));
        body.push(if self.shades.is_empty() { 0 } else { 1 + known as u8 });
        body.extend(self.area.iter().flat_map(|v| v.to_le_bytes()));
        if !known {
            body.extend(&self.shades);
        }
        deflate(&body)
    }
}

fn pack4(px: &[u8]) -> Vec<u8> {
    px.as_chunks::<2>().0.iter().map(|[left, right]| level(*left) << 4 | level(*right)).collect()
}

fn deflate(data: &[u8]) -> Vec<u8> {
    // The level is a measured compromise between host time and bytes on air.
    let mut encoder = ZlibEncoder::new(Vec::with_capacity(16 * 1024), Compression::new(4));
    encoder.write_all(data).expect("writing to memory");
    encoder.finish().expect("writing to memory")
}

fn png(image: &Gray) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 * 1024);
    let mut encoder = png::Encoder::new(&mut out, image.w as u32, image.h as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Four);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::NoFilter);
    let written = encoder.write_header().and_then(|mut w| w.write_image_data(&pack4(&image.px)));
    written.expect("writing to memory");
    out
}

#[cfg(test)]
mod tests {
    use super::super::scene::{Clock, Cover, Music, Scene, Talk, Volume};
    use super::*;
    use std::io::Read;

    fn frame(text: &str, minute: i8) -> Frame {
        let clock = Clock { month: 1, day: 2, weekday: 3, hour: 4, minute };
        let talk = Talk { title: "正在听", user: text.into(), reply: String::new() };
        Frame {
            panel: Default::default(),
            clock,
            scene: Scene::Talk(talk),
            volume: None,
            jump: None,
            menu: String::new(),
            battery: None,
        }
    }

    #[test]
    fn version_follows_pixels() {
        let frames = Frames::default();
        let first = frames.update("", frame("0", 5));
        assert!(first < i32::MAX as u64);
        assert_eq!(frames.update("", frame("0", 5)), first);
        assert_eq!(frames.update("", frame("1", 5)), first + 1);
        // Drawn again but looks the same: two volumes while it is muted.
        let full = |percent| Frame { volume: Some(Volume { percent, muted: true }), ..frame("1", 5) };
        let shown = frames.update("", full(40));
        assert_eq!(frames.update("", full(70)), shown);
    }

    #[test]
    fn views_never_share_a_version() {
        let frames = Frames::default();
        let shared = frames.update("", frame("0", 5));
        let other = frames.update("kitchen", frame("0", 5));
        assert_ne!(shared, other, "the same picture, but asked for separately");
        assert_eq!(frames.png("").0, shared);
        assert_eq!(frames.answer("kitchen", None).version, other);
        frames.keep(|name| name.is_empty());
        assert!(frames.update("kitchen", frame("0", 5)) > other);
    }

    /// What the firmware makes of an answer.
    #[derive(Clone, Default)]
    struct Panel {
        version: Option<u64>,
        plane: Vec<u8>,
        area: [usize; 4],
        shades: Vec<u8>,
    }

    impl Panel {
        fn take(&mut self, answer: &Answer) {
            let mut raw = Vec::new();
            flate2::read::ZlibDecoder::new(&answer.body[..]).read_to_end(&mut raw).unwrap();
            let (plane, rest) = raw.split_at(W * H_PX / 8);
            if let Some(base) = answer.base {
                assert_eq!(Some(base), self.version, "the difference to a picture that this panel has");
                self.plane.iter_mut().zip(plane).for_each(|(old, change)| *old ^= change);
            } else {
                self.plane = plane.to_vec();
            }
            let area = std::array::from_fn(|i| u16::from_le_bytes([rest[1 + i * 2], rest[2 + i * 2]]) as usize);
            match rest[0] {
                2 => assert!(answer.base.is_some() && area == self.area && rest.len() == 9),
                kind => {
                    assert_eq!(kind == 1, area[2] > 0);
                    (self.area, self.shades) = (area, rest[9..].to_vec());
                }
            }
            assert_eq!(self.shades.len(), area[2] / 2 * area[3]);
            self.version = Some(answer.version);
        }

        fn levels(&self) -> Vec<u8> {
            let bit = |i: usize| if self.plane[i / 8] >> (7 - i % 8) & 1 == 1 { 15 } else { 0 };
            let mut out: Vec<u8> = (0..W * H_PX / 2).map(|i| bit(i * 2) << 4 | bit(i * 2 + 1)).collect();
            let [x, y, w, h] = self.area;
            for row in 0..h {
                out[(y + row) * W / 2 + x / 2..][..w / 2].copy_from_slice(&self.shades[row * w / 2..][..w / 2]);
            }
            out
        }
    }

    fn page(text: &str, cover: Option<u8>) -> Frame {
        let cover = cover.map(|seed| {
            let mut picture = Gray::new(336, 336, 0);
            picture.px.iter_mut().enumerate().for_each(|(i, v)| *v = (i / 336 + i % 336) as u8 ^ seed);
            Arc::new(picture)
        });
        let music = Music {
            status: "正在播放".into(),
            title: text.into(),
            artist: "歌手".into(),
            lines: Vec::new(),
            error: String::new(),
            playing: true,
            cover: Cover(cover),
        };
        Frame { scene: Scene::Music(music), ..frame("", 5) }
    }

    /// The picture as a browser shows it, two pixels in a byte.
    fn seen(frames: &Frames, view: &str) -> Vec<u8> {
        let picture = image::load_from_memory(&frames.png(view).1).unwrap().to_luma8();
        assert_eq!(picture.dimensions(), (W as u32, H_PX as u32));
        picture.as_raw().as_chunks::<2>().0.iter().map(|[left, right]| (left / 17) << 4 | (right / 17)).collect()
    }

    #[test]
    fn a_panel_follows_with_differences() {
        let frames = Frames::default();
        let mut panel = Panel::default();
        let pages = [
            (frame("你好", 5), usize::MAX),
            (frame("你好", 6), 800),
            (page("歌", Some(0)), usize::MAX),
            // The cover stays, so only the title is sent.
            (page("另一首歌", Some(0)), 1500),
            (page("另一首歌", Some(77)), usize::MAX),
            (page("另一首歌", None), usize::MAX),
            (frame("你好", 7), usize::MAX),
        ];
        for (page, most) in pages {
            frames.update("", page);
            let answer = frames.answer("", panel.version);
            assert!(answer.body.len() <= most, "{} bytes", answer.body.len());
            panel.take(&answer);
            assert_eq!(panel.levels(), seen(&frames, ""));
        }
        assert_eq!(panel.area, [0; 4]);
        // Another view has other pictures, but the same history.
        frames.update("kitchen", frame("你好", 8));
        let answer = frames.answer("kitchen", panel.version);
        assert_eq!(answer.base, panel.version);
        panel.take(&answer);
        assert_eq!(panel.levels(), seen(&frames, "kitchen"));
    }

    #[test]
    fn a_picture_nobody_remembers_is_sent_whole() {
        let frames = Frames::default();
        assert_eq!(frames.answer("", Some(1)).base, None);
        let first = frames.update("", frame("0", 5));
        frames.answer("", None);
        let slow = frames.answer("", None).version;
        for minute in 6..40 {
            frames.update("", frame("0", minute));
            // One screen is on, another one still has the first picture.
            let newest = frames.answer("", Some(first));
            assert_eq!(newest.base, Some(slow), "{minute}");
        }
        for minute in 6..40 {
            frames.update("", frame("1", minute));
            frames.answer("", None);
        }
        let mut panel = Panel::default();
        let answer = frames.answer("", Some(first));
        assert_eq!(answer.base, None);
        panel.take(&answer);
        assert_eq!(panel.levels(), seen(&frames, ""));
    }
}
