//! Fonts, glyph cache and text layout.
//!
//! Chinese text uses the system's font in its Simplified Chinese variant; the
//! large digits come from a small bundled font so that every platform shows
//! the same clock and temperatures. Glyphs are hinted to whole pixels because
//! the panel mostly displays pure black and white.

use std::collections::HashMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use log::{info, warn};
use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, Engine, HintingInstance, HintingOptions, OutlinePen, SmoothMode, Target};
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

use super::canvas::{Gray, Mask, Path, rasterize};

static DIGITS: &[u8] = include_bytes!("../../assets/digits.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Regular,
    Bold,
    Digits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Style {
    pub kind: Kind,
    pub size: u16,
}

pub const fn regular(size: u16) -> Style {
    Style { kind: Kind::Regular, size }
}
pub const fn bold(size: u16) -> Style {
    Style { kind: Kind::Bold, size }
}
pub const fn digits(size: u16) -> Style {
    Style { kind: Kind::Digits, size }
}

#[derive(Clone, Copy)]
pub enum H {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy)]
pub enum V {
    /// The font's ascender line, the usual position of a text box.
    Ascender,
    /// The top of the tallest character actually drawn.
    Top,
    Middle,
    Baseline,
}

struct Face {
    font: FontRef<'static>,
    location: Location,
}

struct Sized {
    hinting: Option<HintingInstance>,
    ascent: i32,
    descent: i32,
}

#[derive(Default)]
struct Glyph {
    /// Offsets from the pen position on the baseline.
    mask: Mask,
    advance: i32,
}

pub struct Fonts {
    faces: Vec<Face>,
    chains: [Vec<usize>; 3],
    extra: Option<Vec<usize>>,
    sizes: HashMap<(usize, u16), Sized>,
    glyphs: HashMap<(Style, char), Arc<Glyph>>,
    advances: HashMap<(Style, char), i32>,
    pub has_chinese: bool,
}

struct Pen<'a>(&'a mut Path);

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, -y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, -y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, -cy, x, -y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.curve_to(ax, -ay, bx, -by, x, -y);
    }
    fn close(&mut self) {}
}

fn map_file(path: &FilePath) -> Option<&'static [u8]> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: system font files are replaced, never modified in place, while
    // mapped. The mapping lives as long as the process.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(Box::leak(Box::new(map)))
}

/// Pick the Simplified Chinese member of a collection when there is one, in
/// the weight that comes closest.
fn choose(data: &'static [u8], index: Option<u32>, is_bold: bool) -> Option<FontRef<'static>> {
    let file = FileRef::new(data).ok()?;
    if let Some(index) = index {
        return FontRef::from_index(data, index).ok();
    }
    let fonts: Vec<FontRef<'static>> = file.fonts().filter_map(Result::ok).collect();
    let family = |font: &FontRef<'static>| {
        font.localized_strings(StringId::FAMILY_NAME).english_or_first().map(|s| s.to_string()).unwrap_or_default()
    };
    let fits = |font: &&FontRef<'static>| {
        let name = family(font);
        let chinese = name.contains(" SC") || name.contains(" CN") || name.contains("GB");
        // Apple's names with a dot are meant for its own programs.
        chinese && !name.contains("Mono") && !name.starts_with('.')
    };
    let off = |font: &FontRef<'static>| (font.attributes().weight.value() - weight(is_bold)).abs();
    let preferred = fonts.iter().filter(fits).min_by(|a, b| off(a).total_cmp(&off(b)));
    preferred.or(fonts.first()).cloned()
}

fn weight(is_bold: bool) -> f32 {
    if is_bold { 700.0 } else { 400.0 }
}

#[cfg(target_os = "linux")]
fn candidates(is_bold: bool) -> Vec<PathBuf> {
    let weight = if is_bold { "Bold" } else { "Regular" };
    let mut list = Vec::new();
    for dir in [
        "/usr/share/fonts/opentype/noto",
        "/usr/share/fonts/noto-cjk",
        "/usr/share/fonts/google-noto-cjk",
        "/usr/share/fonts/google-noto-sans-cjk-fonts",
        "/usr/share/fonts/truetype/noto",
    ] {
        list.push(PathBuf::from(format!("{dir}/NotoSansCJK-{weight}.ttc")));
        list.push(PathBuf::from(format!("{dir}/NotoSansCJKsc-{weight}.otf")));
        list.push(PathBuf::from(format!("{dir}/NotoSansSC-{weight}.otf")));
    }
    list.push(PathBuf::from("/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc"));
    // The package for computers without a desktop brings its own, because those have none.
    if let Some(folder) = crate::paths::program().as_deref().and_then(FilePath::parent) {
        list.extend(["../share/paper-agent", "."].map(|own| folder.join(own).join(format!("NotoSansSC-{weight}.otf"))));
    }
    list
}

#[cfg(windows)]
fn candidates(is_bold: bool) -> Vec<PathBuf> {
    let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
    let names: &[&str] =
        if is_bold { &["msyhbd.ttc", "msyhbd.ttf", "simhei.ttf"] } else { &["msyh.ttc", "msyh.ttf", "simhei.ttf"] };
    names.iter().map(|n| fonts.join(n)).collect()
}

#[cfg(target_os = "macos")]
fn candidates(is_bold: bool) -> Vec<PathBuf> {
    // One family for both weights. PingFang only comes in a format of Apple's own.
    let other = if is_bold { "STHeiti Medium.ttc" } else { "STHeiti Light.ttc" };
    ["Hiragino Sans GB.ttc", other].map(|n| PathBuf::from("/System/Library/Fonts").join(n)).to_vec()
}

/// Ask fontconfig; only needed when no usual location matched.
fn system_match(pattern: &str) -> Option<(PathBuf, u32)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let output = std::process::Command::new("fc-match").args(["-f", "%{file}\n%{index}", pattern]).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let (path, index) = text.split_once('\n')?;
    // The upper half of a fontconfig index names a variable font instance.
    Some((PathBuf::from(path), index.trim().parse::<u32>().unwrap_or(0) & 0xffff))
}

/// Whether a line may end between two characters: not inside a word, and not
/// so that a mark is torn from what it belongs to.
fn may_break(last: char, next: char) -> bool {
    let closes = "，。、；：？！…）》〉」』】”’％°,.;:?!)]}%".contains(next);
    let opens = "（《〈「『【“‘([{".contains(last);
    let word = |ch: char| !ch.is_whitespace() && (ch as u32) < 0x2e80 && !"-/—…”’".contains(ch);
    !closes && !opens && !(word(last) && word(next))
}

impl Fonts {
    pub fn load() -> Self {
        let mut fonts = Self {
            faces: Vec::new(),
            chains: Default::default(),
            extra: None,
            sizes: HashMap::new(),
            glyphs: HashMap::new(),
            advances: HashMap::new(),
            has_chinese: false,
        };
        let digits = fonts.add(FontRef::new(DIGITS).ok(), false).expect("bundled font");
        let mut found = [None, None];
        for (slot, is_bold) in [(0, false), (1, true)] {
            let usual = candidates(is_bold).into_iter().find(|p| p.is_file());
            let source = usual.map(|p| (p, None)).or_else(|| {
                let weight = if is_bold { "bold" } else { "regular" };
                system_match(&format!("sans:lang=zh-cn:{weight}")).map(|(p, i)| (p, Some(i)))
            });
            if let Some((path, index)) = source {
                let font = map_file(&path).and_then(|data| choose(data, index, is_bold));
                found[slot] = fonts.add(font, is_bold);
                info!("看板字体：{}", path.display());
            }
        }
        let regular = found[0].or(found[1]);
        let bold = found[1].or(found[0]);
        fonts.has_chinese = regular.is_some_and(|i| fonts.faces[i].font.charmap().map('中').is_some());
        if !fonts.has_chinese {
            warn!("没有找到中文字体，看板无法显示中文。请安装 Noto Sans CJK。");
        }
        fonts.chains = [
            regular.into_iter().chain([digits]).collect(),
            bold.into_iter().chain([digits]).collect(),
            [digits].into_iter().chain(bold).collect(),
        ];
        fonts
    }

    fn add(&mut self, font: Option<FontRef<'static>>, is_bold: bool) -> Option<usize> {
        let font = font?;
        let location = font.axes().location([("wght", weight(is_bold))]);
        self.faces.push(Face { font, location });
        Some(self.faces.len() - 1)
    }

    /// The face that draws `ch`, preferring the requested style.
    fn face_for(&mut self, kind: Kind, ch: char) -> Option<usize> {
        let has = |faces: &[Face], i: usize| faces[i].font.charmap().map(ch).is_some_and(|g| g.to_u32() != 0);
        if let Some(&i) = self.chains[kind as usize].iter().find(|&&i| has(&self.faces, i)) {
            return Some(i);
        }
        if self.extra.is_none() {
            let mut extra = Vec::new();
            let paths = [
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
                "C:\\Windows\\Fonts\\seguisym.ttf",
                "/System/Library/Fonts/Apple Symbols.ttf",
            ];
            for path in paths {
                if let Some(i) = map_file(FilePath::new(path)).and_then(|d| self.add(choose(d, None, false), false)) {
                    extra.push(i);
                }
            }
            self.extra = Some(extra);
        }
        self.extra.as_ref()?.iter().copied().find(|&i| has(&self.faces, i))
    }

    fn sized(&mut self, face: usize, size: u16) -> &Sized {
        let faces = &self.faces;
        self.sizes.entry((face, size)).or_insert_with(|| {
            let Face { font, location } = &faces[face];
            let options = HintingOptions {
                engine: Engine::AutoFallback,
                target: Target::Smooth {
                    mode: SmoothMode::Normal,
                    symmetric_rendering: false,
                    preserve_linear_metrics: false,
                },
            };
            let scale = Size::new(size as f32);
            let metrics = font.metrics(scale, location);
            Sized {
                hinting: HintingInstance::new(&font.outline_glyphs(), scale, location, options).ok(),
                ascent: metrics.ascent.ceil() as i32,
                descent: metrics.descent.floor() as i32,
            }
        })
    }

    fn advance(&mut self, style: Style, ch: char) -> i32 {
        if let Some(&advance) = self.advances.get(&(style, ch)) {
            return advance;
        }
        let advance = match self.face_for(style.kind, ch) {
            Some(i) => {
                let Face { font, location } = &self.faces[i];
                let glyph = font.charmap().map(ch).unwrap_or_default();
                let width = font.glyph_metrics(Size::new(style.size as f32), location).advance_width(glyph);
                width.unwrap_or(0.0).round() as i32
            }
            None => self.missing(style, ch).advance,
        };
        if self.advances.len() > 20_000 {
            self.advances.clear();
        }
        self.advances.insert((style, ch), advance);
        advance
    }

    /// An empty box for unknown letters; symbols such as emoji are left out.
    fn missing(&self, style: Style, ch: char) -> Glyph {
        if !ch.is_alphabetic() || matches!(ch as u32, 0xe000..=0xf8ff | 0x1f000..=0x1ffff) {
            return Glyph::default();
        }
        let s = style.size as f32;
        let mut path = Path::default();
        path.round_rect(s * 0.1, -s * 0.8, s * 0.9, s * 0.05, 0.0, false);
        path.round_rect(s * 0.1 + 2.0, -s * 0.8 + 2.0, s * 0.9 - 2.0, s * 0.05 - 2.0, 0.0, true);
        Glyph { mask: rasterize(&path), advance: style.size as i32 }
    }

    fn glyph(&mut self, style: Style, ch: char) -> Arc<Glyph> {
        if let Some(glyph) = self.glyphs.get(&(style, ch)) {
            return glyph.clone();
        }
        let glyph = Arc::new(self.draw(style, ch));
        // Song titles and replies bring new characters forever; start over
        // before the cache grows past a few megabytes.
        if self.glyphs.len() > 3000 {
            self.glyphs.clear();
        }
        self.glyphs.insert((style, ch), glyph.clone());
        glyph
    }

    fn draw(&mut self, style: Style, ch: char) -> Glyph {
        let Some(i) = self.face_for(style.kind, ch) else { return self.missing(style, ch) };
        let advance = self.advance(style, ch);
        self.sized(i, style.size);
        let Face { font, location } = &self.faces[i];
        let hinting = self.sizes[&(i, style.size)].hinting.as_ref();
        let Some(outline) = font.charmap().map(ch).and_then(|g| font.outline_glyphs().get(g)) else {
            return Glyph { advance, ..Default::default() };
        };
        let mut path = Path::default();
        let hinted = hinting.is_some_and(|h| outline.draw(DrawSettings::hinted(h, false), &mut Pen(&mut path)).is_ok());
        if !hinted {
            path = Path::default();
            let plain = DrawSettings::unhinted(Size::new(style.size as f32), location);
            if outline.draw(plain, &mut Pen(&mut path)).is_err() {
                return Glyph { advance, ..Default::default() };
            }
        }
        Glyph { mask: rasterize(&path), advance }
    }

    pub fn width(&mut self, text: &str, style: Style) -> i32 {
        text.chars().map(|ch| self.advance(style, ch)).sum()
    }

    /// Cut `text` with an ellipsis so that it fits.
    pub fn fit(&mut self, text: &str, style: Style, width: i32) -> String {
        if self.width(text, style) <= width {
            return text.to_string();
        }
        let room = width - self.advance(style, '…');
        let mut used = 0;
        let mut out = String::new();
        for ch in text.chars() {
            used += self.advance(style, ch);
            if used > room {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }

    /// Shrink the font down to `minimum`, then cut the text if necessary.
    pub fn fitted(&mut self, text: &str, style: Style, width: i32, minimum: u16) -> (String, Style) {
        let mut style = style;
        while style.size > minimum && self.width(text, style) > width {
            style.size -= 1;
        }
        (self.fit(text, style, width), style)
    }

    /// Break text into at most `limit` lines, between words where possible.
    pub fn lines(&mut self, text: &str, style: Style, width: i32, limit: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut line = String::new();
        let mut used = 0;
        // Where the line can be broken best.
        let mut place = 0;
        for ch in text.chars() {
            let advance = self.advance(style, ch);
            if line.chars().last().is_some_and(|last| may_break(last, ch)) {
                place = line.len();
            }
            if ch == '\n' || used + advance > width {
                let begun = if ch == '\n' || ch == ' ' || place == 0 { String::new() } else { line.split_off(place) };
                out.push(std::mem::replace(&mut line, begun).trim_end().to_string());
                if out.len() >= limit {
                    return out;
                }
                (used, place) = (self.width(&line, style), 0);
                if ch == '\n' || ch == ' ' {
                    continue;
                }
            }
            line.push(ch);
            used += advance;
        }
        if !line.is_empty() {
            out.push(line);
        }
        out
    }

    pub fn text(&mut self, canvas: &mut Gray, x: i32, y: i32, text: &str, style: Style, color: u8, h: H, v: V) {
        let glyphs: Vec<Arc<Glyph>> = text.chars().map(|ch| self.glyph(style, ch)).collect();
        let width: i32 = glyphs.iter().map(|g| g.advance).sum();
        let primary = self.chains[style.kind as usize].first().copied().unwrap_or(0);
        let (ascent, descent) = {
            let sized = self.sized(primary, style.size);
            (sized.ascent, sized.descent)
        };
        let mut pen = match h {
            H::Left => x,
            H::Middle => x - (width + 1) / 2,
            H::Right => x - width,
        };
        let baseline = match v {
            V::Ascender => y + ascent,
            V::Middle => y + (ascent + descent + 1).div_euclid(2),
            V::Baseline => y,
            V::Top => y - glyphs.iter().filter(|g| g.mask.h > 0).map(|g| g.mask.y).min().unwrap_or(0),
        };
        for glyph in glyphs {
            canvas.blend(&glyph.mask, pen, baseline, color);
            pen += glyph.advance;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_are_always_available() {
        let mut fonts = Fonts::load();
        let mut canvas = Gray::new(300, 80, 255);
        assert!(fonts.width("12:34", digits(52)) > 100);
        fonts.text(&mut canvas, 150, 40, "12:34", digits(52), 0, H::Middle, V::Middle);
        let dark = canvas.px.iter().filter(|p| **p < 128).count();
        assert!((1500..6000).contains(&dark), "{dark}");
    }

    #[test]
    fn long_text_is_shortened_or_wrapped() {
        let mut fonts = Fonts::load();
        let style = digits(20);
        let cut = fonts.fit("ABCDEFGHIJKLMNOP", style, 100);
        assert!(cut.ends_with('…') && fonts.width(&cut, style) <= 100);
        assert_eq!(fonts.fit("AB", style, 100), "AB");
        let (text, smaller) = fonts.fitted("ABCDEFGH", digits(40), 120, 10);
        assert!(text == "ABCDEFGH" && smaller.size < 40);
        assert_eq!(fonts.lines("AB\nCD", style, 100, 5), ["AB", "CD"]);
        assert_eq!(fonts.lines("ABCDEFGHIJKLMNOP", style, 60, 2).len(), 2);
    }

    #[test]
    fn lines_end_where_a_reader_expects_it() {
        let mut fonts = Fonts::load();
        // All digits of this font are equally wide.
        let width = fonts.width("0", digits(20));
        let mut lines = |text: &str, count: i32| fonts.lines(text, digits(20), count * width, 9);
        assert_eq!(lines("000 111 22", 6), ["000", "111 22"]);
        assert_eq!(lines("000000 1", 6), ["000000", "1"]);
        assert_eq!(lines("00\n\n1", 6), ["00", "", "1"]);
        // A word that is longer than a line has to be cut somewhere.
        assert_eq!(lines("00000000", 6), ["000000", "00"]);
        if !fonts.has_chinese {
            return;
        }
        let mut lines = |text: &str, count: i32| fonts.lines(text, regular(20), count * 20, 9);
        assert_eq!(lines("今天出门要带伞。", 7), ["今天出门要带", "伞。"]);
        // An opening mark goes along, and a closing one is never first.
        assert_eq!(lines("他说：“好的”，走了", 4), ["他说：", "“好", "的”，走", "了"]);
        assert_eq!(lines("放一首 Bohemian Rhapsody", 6), ["放一首", "Bohemian", "Rhapsody"]);
        assert_eq!(lines("一二三四五六", 3), ["一二三", "四五六"]);
    }

    #[test]
    fn unknown_symbols_take_no_space() {
        let mut fonts = Fonts::load();
        // No font has these. Private characters are used by some of them.
        assert_eq!(fonts.width("\u{fdd0}\u{1fffe}", digits(30)), 0);
    }
}
