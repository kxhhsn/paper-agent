//! The pages for panels with touch, 960×540. Positions are shared with touch
//! handling in `core`.

use std::collections::HashMap;

use image::imageops::FilterType;

use super::Panel;
use super::canvas::{Gray, Mask, Path, Rect, rasterize};
use super::scene::{
    Assets, Chart, Clock, ClockPage, Forecast, Frame, Jump, List, Music, Quote, Scene, Sky, Talk, Volume, Weather,
};
use super::text::{Fonts, H, Style, V, bold, digits, regular};

pub const W: usize = 960;
pub const H_PX: usize = 540;
/// Edges of the content; the right one is exclusive.
pub(super) const LEFT: i32 = 28;
pub(super) const RIGHT: i32 = 932;
pub(super) const WIDTH: i32 = RIGHT - LEFT;
const MIDDLE: i32 = 480;
/// The line below the header, and the height of what stands above it.
const LINE: i32 = 74;
pub(super) const HEAD: i32 = 38;

/// Touch and drawing areas; right and bottom edges are exclusive.
/// The arrow back, together with the title beside it.
pub const BACK: Rect = Rect::new(0, 0, 360, 84);
pub const TIME: Rect = Rect::new(385, 0, 575, 84);
/// The button at the right end of the header.
pub const MENU: Rect = Rect::new(762, 11, 932, 65);
pub const MUSIC_COVER: Rect = Rect::new(28, 94, 336, 402);
/// The bar below a song: quieter, previous, back, play, forward, next, louder.
pub const PLAYBACK: [Rect; 7] = [
    Rect::new(28, 426, 154, 530),
    Rect::new(154, 426, 274, 530),
    Rect::new(274, 426, 404, 530),
    Rect::new(404, 426, 556, 530),
    Rect::new(556, 426, 686, 530),
    Rect::new(686, 426, 806, 530),
    Rect::new(806, 426, 932, 530),
];
pub const LIST_ROWS: usize = 5;
/// Starts on a refresh row of the panel.
const VOLUME_Y: i32 = 420;

const BLACK: u8 = 0;
const WHITE: u8 = 255;

/// The buttons at the bottom of a page: back, something else, and on.
pub const BAR: [Rect; 3] = [Rect::new(28, 464, 320, 528), Rect::new(334, 464, 626, 528), Rect::new(640, 464, 932, 528)];

/// The sources above the song list, side by side.
pub fn list_tabs(count: usize) -> Vec<Rect> {
    let count = count.max(1) as i32;
    let edge = |i: i32| LEFT + (WIDTH * i + count / 2) / count;
    (0..count).map(|i| Rect::new(edge(i), 82, edge(i + 1), 134)).collect()
}

/// The songs below them.
pub fn list_row(index: usize) -> Rect {
    let top = 144 + index as i32 * 62;
    Rect::new(LEFT, top, RIGHT, top + 60)
}

pub struct Renderer {
    pub fonts: Fonts,
    icons: HashMap<(Sky, bool), Gray>,
    /// The same in other widths.
    small_icons: HashMap<(Sky, bool, u32), Gray>,
    corners: HashMap<(i32, i32), Mask>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self { fonts: Fonts::load(), icons: HashMap::new(), small_icons: HashMap::new(), corners: HashMap::new() }
    }
}

pub(super) fn round(value: Option<f64>) -> String {
    number(value.map(f64::round), 0, "°")
}

pub(super) fn percent(change: Option<f64>) -> String {
    change.filter(|c| c.is_finite()).map_or("--".into(), |c| format!("{c:+.2}%"))
}

impl Renderer {
    pub fn draw(&mut self, frame: &Frame) -> Gray {
        match frame.panel {
            Panel::Wide => self.draw_wide(frame),
            Panel::Note => self.draw_note(frame),
        }
    }

    fn draw_wide(&mut self, frame: &Frame) -> Gray {
        let mut im = Gray::new(W, H_PX, WHITE);
        let mut picture = None;
        match &frame.scene {
            Scene::Home(s) => self.home(&mut im, frame.clock, s, frame.battery),
            Scene::More(s) => self.more(&mut im, frame.clock, s),
            Scene::Calendar(s) => self.calendar(&mut im, frame.clock, s),
            Scene::Clock(s) => self.clock(&mut im, frame.clock, s, frame.battery),
            Scene::Weather(s) => self.weather(&mut im, frame.clock, s, &frame.menu),
            Scene::Forecast(s) => self.forecast(&mut im, frame.clock, s, &frame.menu),
            Scene::Assets(s) => self.assets(&mut im, frame.clock, s),
            Scene::Music(s) => {
                self.music(&mut im, frame.clock, s, &frame.menu);
                picture = Some(MUSIC_COVER);
            }
            Scene::List(s) => self.list(&mut im, frame.clock, s, &frame.menu),
            Scene::Talk(s) => self.talk(&mut im, frame.clock, s),
        }
        // Fast panel updates need pure black and white. Grey is reserved for
        // the cover picture.
        im.threshold(picture);
        if let Some(volume) = frame.volume {
            self.volume(&mut im, volume);
        } else if let Some(jump) = frame.jump {
            self.jump(&mut im, jump);
        }
        im
    }

    /// `side` stands at the right end.
    pub(super) fn header(&mut self, im: &mut Gray, clock: Clock, title: &str, back: bool, side: &str) {
        let left = if back { 58 } else { LEFT + 2 };
        if back {
            im.line(&[(43, HEAD - 14), (30, HEAD - 1), (43, HEAD + 12)], 4, BLACK);
        }
        let (title, style) = self.fonts.fitted(title, bold(41), 374 - left, 24);
        self.fonts.text(im, left, HEAD, &title, style, BLACK, H::Left, V::Middle);
        let time = format!("{:02}:{:02}", clock.hour, clock.minute);
        self.fonts.text(im, MIDDLE, HEAD, &time, digits(50), BLACK, H::Middle, V::Middle);
        let (side, style) = self.fonts.fitted(side, regular(26), 330, 18);
        self.fonts.text(im, RIGHT - 2, HEAD, &side, style, BLACK, H::Right, V::Middle);
        im.line(&[(LEFT, LINE), (RIGHT - 1, LINE)], 2, BLACK);
    }

    /// A button, with an arrow at the side it turns to, or the sign of the key
    /// of a remote that does the same.
    pub(super) fn button(&mut self, im: &mut Gray, area: Rect, key: &str, label: &str, turn: i32) {
        im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 14, 2, BLACK);
        let y = (area.y0 + area.y1) / 2;
        if turn != 0 {
            let x = if turn < 0 { area.x0 + 26 } else { area.x1 - 27 };
            im.line(&[(x - 6 * turn, y - 12), (x + 6 * turn, y), (x - 6 * turn, y + 12)], 4, BLACK);
        }
        // Remotes show three bars on their menu key, others have a name.
        let bars = key == "菜单";
        let (key, style) = self.fonts.fitted(key, bold(21), 44, 12);
        let sign = if key.is_empty() {
            0
        } else if bars {
            36
        } else {
            self.fonts.width(&key, style) + 26
        };
        let room = area.width() - 24 - sign - if turn == 0 { 0 } else { 2 * 34 };
        let (label, text) = self.fonts.fitted(label, bold(28), room, 18);
        let mut x = (area.x0 + area.x1 - sign - self.fonts.width(&label, text)) / 2;
        if bars {
            for dy in [-9, 0, 9] {
                im.line(&[(x, y + dy), (x + 23, y + dy)], 3, BLACK);
            }
        } else if sign > 0 {
            im.round_rect((x, y - 15, x + sign - 13, y + 15), 6, 0, BLACK);
            self.fonts.text(im, x + (sign - 12) / 2, y + 1, &key, style, WHITE, H::Middle, V::Middle);
        }
        x += sign;
        self.fonts.text(im, x, y + 1, &label, text, BLACK, H::Left, V::Middle);
    }

    /// The buttons at the bottom. Those at the sides turn to what they name.
    pub(super) fn bar(&mut self, im: &mut Gray, beside: Option<&(String, String)>, key: &str, label: &str) {
        if let Some((before, next)) = beside {
            // Two are the same in both directions.
            if before != next {
                self.button(im, BAR[0], "", before, -1);
            }
            self.button(im, BAR[2], "", next, 1);
        }
        if !label.is_empty() {
            self.button(im, BAR[1], key, label, 0);
        }
    }

    /// The charge of the screen itself.
    pub(super) fn battery(&mut self, im: &mut Gray, right: i32, y: i32, level: u8) {
        // What stands beside it must not move with every number.
        let left = right - self.fonts.width("100%", digits(25));
        self.fonts.text(im, right, y, &format!("{level}%"), digits(25), BLACK, H::Right, V::Middle);
        let (x0, x1) = (left - 58, left - 12);
        im.round_rect((x0, y - 12, x1, y + 11), 5, 2, BLACK);
        im.fill_rect(Rect::new(x1 + 1, y - 5, x1 + 5, y + 5), BLACK);
        let charge = (x1 - x0 - 7) * level.min(100) as i32 / 100;
        im.fill_rect(Rect::new(x0 + 4, y - 8, x0 + 4 + charge, y + 8), BLACK);
    }

    /// Time and date that can be read across the room.
    fn clock(&mut self, im: &mut Gray, clock: Clock, s: &ClockPage, battery: Option<u8>) {
        if let Some(level) = battery {
            self.battery(im, 900, 40, level);
        }
        let time = format!("{:02}:{:02}", clock.hour, clock.minute);
        self.fonts.text(im, 480, 200, &time, digits(275), BLACK, H::Middle, V::Middle);
        let date = format!("{} 月 {} 日  星期{}", clock.month, clock.day, clock.weekday_name());
        self.fonts.text(im, 480, 386, &date, bold(46), BLACK, H::Middle, V::Middle);
        im.line(&[(60, 433), (900, 433)], 2, BLACK);
        let mut left = 60;
        if let Some(w) = &s.weather {
            let text = format!("{}  {} {}  ({} / {})", w.city, w.label, round(w.temp), round(w.low), round(w.high));
            let space = if s.music.is_empty() { 840 } else { 440 };
            let (text, style) = self.fonts.fitted(&text, regular(34), space, 22);
            self.fonts.text(im, left, 486, &text, style, BLACK, H::Left, V::Middle);
            left = 540;
        }
        if !s.music.is_empty() {
            // A small note in front of the song.
            im.disc(left + 8, 496, 8, BLACK);
            im.line(&[(left + 14, 496), (left + 14, 468), (left + 26, 474)], 4, BLACK);
            let (text, style) = self.fonts.fitted(&s.music, regular(30), 900 - left - 42, 20);
            self.fonts.text(im, left + 42, 486, &text, style, BLACK, H::Left, V::Middle);
        }
    }

    /// The picture of the weather, 300×200, at one part of its size.
    pub(super) fn icon(&mut self, sky: Sky, night: bool, part: usize) -> Gray {
        shrink(self.icons.entry((sky, night)).or_insert_with(|| icon(sky, night)), part)
    }

    /// The same in any size.
    pub(super) fn icon_as_wide_as(&mut self, sky: Sky, night: bool, width: u32) -> Gray {
        let icons = &mut self.icons;
        let small = self.small_icons.entry((sky, night, width)).or_insert_with(|| {
            let full = icons.entry((sky, night)).or_insert_with(|| icon(sky, night));
            let im = image::GrayImage::from_raw(300, 200, full.px.clone()).expect("size of an icon");
            let small = image::imageops::resize(&im, width, width * 2 / 3, FilterType::CatmullRom);
            // Rather dark than broken: thin strokes must survive.
            let px = small.into_raw().into_iter().map(|p| if p < 150 { BLACK } else { WHITE }).collect();
            Gray { w: width as usize, h: width as usize * 2 / 3, px }
        });
        small.clone()
    }

    fn forecast(&mut self, im: &mut Gray, clock: Clock, s: &Forecast, menu: &str) {
        self.header(im, clock, &s.city, true, "未来几天");
        self.bar(im, s.beside.as_ref(), menu, "现在");
        if s.days.is_empty() {
            self.fonts.text(im, MIDDLE, 260, "还没有天气预报", regular(32), BLACK, H::Middle, V::Middle);
            return;
        }
        let column = WIDTH / s.days.len().max(1) as i32;
        for (i, day) in s.days.iter().enumerate() {
            let left = LEFT + i as i32 * column;
            let middle = left + column / 2;
            if i > 0 {
                im.line(&[(left, 98), (left, 444)], 1, BLACK);
            }
            self.fonts.text(im, middle, 114, &day.name, bold(34), BLACK, H::Middle, V::Middle);
            self.fonts.text(im, middle, 150, &day.date, digits(21), BLACK, H::Middle, V::Middle);
            let icon = self.icon(day.sky, false, 2);
            im.paste(&icon, middle - 75, 172);
            let (label, style) = self.fonts.fitted(&day.label, regular(28), column - 16, 18);
            self.fonts.text(im, middle, 296, &label, style, BLACK, H::Middle, V::Middle);
            self.fonts.text(im, middle, 345, &round(day.high), digits(43), BLACK, H::Middle, V::Middle);
            self.fonts.text(im, middle, 388, &round(day.low), digits(28), BLACK, H::Middle, V::Middle);
            // A drop, and how likely it is.
            let rain = number(day.rain, 0, "%");
            let x = middle - (self.fonts.width(&rain, regular(24)) + 22) / 2;
            im.disc(x + 7, 429, 7, BLACK);
            im.polygon(&[(x + 7, 413), (x + 1, 425), (x + 13, 425)], BLACK);
            self.fonts.text(im, x + 22, 427, &rain, regular(24), BLACK, H::Left, V::Middle);
        }
    }

    fn weather(&mut self, im: &mut Gray, clock: Clock, s: &Weather, menu: &str) {
        self.header(im, clock, &s.city, true, &s.status);
        let icon = self.icon_as_wide_as(s.sky, s.night, 222);
        im.paste(&icon, LEFT, 110);
        let (temp, style) = self.fonts.fitted(&round(s.temp), digits(186), 312, 90);
        self.fonts.text(im, 414, 172, &temp, style, BLACK, H::Middle, V::Middle);
        let range = format!("{} / {}", round(s.low), round(s.high));
        self.fonts.text(im, 556, 304, &range, digits(43), BLACK, H::Right, V::Middle);
        let room = 556 - self.fonts.width(&range, digits(43)) - 24 - LEFT - 8;
        let (label, style) = self.fonts.fitted(&s.label, bold(50), room, 26);
        self.fonts.text(im, LEFT + 8, 302, &label, style, BLACK, H::Left, V::Middle);
        im.line(&[(584, 92), (584, 338)], 1, BLACK);
        if s.coming.is_empty() {
            self.fonts.text(im, 758, 215, "还没有天气预报", regular(28), BLACK, H::Middle, V::Middle);
        }
        for (i, day) in s.coming.iter().take(3).enumerate() {
            let y = 132 + i as i32 * 83;
            if i > 0 {
                im.line(&[(608, y - 41), (RIGHT - 1, y - 41)], 1, BLACK);
            }
            self.fonts.text(im, 608, y, &day.name, bold(36), BLACK, H::Left, V::Middle);
            let icon = self.icon_as_wide_as(day.sky, false, 96);
            im.paste(&icon, 690, y - 32);
            let range = format!("{} / {}", round(day.low), round(day.high));
            let (range, style) = self.fonts.fitted(&range, digits(31), RIGHT - 796, 18);
            self.fonts.text(im, RIGHT - 1, y, &range, style, BLACK, H::Right, V::Middle);
        }
        const TOP: i32 = 356;
        const FOOT: i32 = 448;
        im.line(&[(LEFT, TOP), (RIGHT - 1, TOP)], 1, BLACK);
        let facts = [
            ("体感", round(s.feels)),
            ("湿度", number(s.humidity, 0, "%")),
            ("风速", number(s.wind.map(f64::round), 0, " km/h")),
            ("降水", number(s.rain, 0, "%")),
        ];
        for (i, (name, value)) in facts.iter().enumerate() {
            let x = LEFT + WIDTH * (i as i32 * 2 + 1) / 8;
            if i > 0 {
                let edge = LEFT + WIDTH * i as i32 / 4;
                im.line(&[(edge, TOP + 14), (edge, FOOT)], 1, BLACK);
            }
            let (value, style) = self.fonts.fitted(value, bold(46), WIDTH / 4 - 24, 24);
            self.fonts.text(im, x, 386, &value, style, BLACK, H::Middle, V::Middle);
            self.fonts.text(im, x, 432, name, regular(29), BLACK, H::Middle, V::Middle);
        }
        self.bar(im, s.beside.as_ref(), menu, "未来几天");
    }

    fn assets(&mut self, im: &mut Gray, clock: Clock, s: &Assets) {
        let q = match s {
            Assets::Empty(message) => {
                self.header(im, clock, "行情", true, "");
                for (i, line) in self.fonts.lines(message, regular(30), WIDTH, 5).iter().enumerate() {
                    self.fonts.text(im, LEFT + 4, 130 + i as i32 * 46, line, regular(30), BLACK, H::Left, V::Middle);
                }
                return;
            }
            Assets::Quote(q) => q,
        };
        self.quote(im, clock, q);
    }

    fn quote(&mut self, im: &mut Gray, clock: Clock, q: &Quote) {
        self.header(im, clock, "行情", true, &q.stamp);
        let unit = self.fonts.fit(&q.unit, regular(25), 330);
        let taken = self.fonts.width(&unit, regular(25));
        self.fonts.text(im, RIGHT - 4, 112, &unit, regular(25), BLACK, H::Right, V::Middle);
        let (name, style) = self.fonts.fitted(&q.name, bold(38), WIDTH - taken - 30, 24);
        self.fonts.text(im, LEFT + 4, 112, &name, style, BLACK, H::Left, V::Middle);
        let (price, style) = self.fonts.fitted(&number(q.price, 4, ""), digits(88), 660, 40);
        self.fonts.text(im, LEFT + 2, 182, &price, style, BLACK, H::Left, V::Middle);
        im.round_rect((730, 152, RIGHT - 1, 211), 29, 0, BLACK);
        self.fonts.text(im, 831, 182, &percent(q.change), digits(33), WHITE, H::Middle, V::Middle);
        self.chart(im, &q.chart);
        self.bar(im, q.beside.as_ref(), "", "");
        let place = format!("{} / {}", q.position.0, q.position.1);
        self.fonts.text(im, MIDDLE, 496, &place, bold(30), BLACK, H::Middle, V::Middle);
    }

    fn chart(&mut self, im: &mut Gray, c: &Chart) {
        let area = Rect::new(LEFT, 234, RIGHT, 448);
        im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 14, 2, BLACK);
        self.fonts.text(im, area.x0 + 22, 258, c.title(), regular(22), BLACK, H::Left, V::Middle);
        if c.stale {
            self.fonts.text(im, area.x1 - 23, 258, "上次走势", regular(20), BLACK, H::Right, V::Middle);
        }
        let place = Rect::new(area.x0 + 24, 284, area.x1 - 24, 404);
        let curves = c.window.as_ref().filter(|w| w.end > w.start).zip(c.curves(place));
        let Some((window, curves)) = curves else {
            let text = if c.converted && c.window.is_some() { "可换算数据不足" } else { "暂无走势" };
            self.fonts.text(im, MIDDLE, 344, text, regular(28), BLACK, H::Middle, V::Middle);
            return;
        };
        for line in curves {
            match line[..] {
                [(x, y)] => im.disc(x, y, 2, BLACK),
                _ => im.line(&line, 3, BLACK),
            }
        }
        self.fonts.text(im, area.x0 + 22, 427, &window.labels.0, regular(20), BLACK, H::Left, V::Middle);
        self.fonts.text(im, area.x1 - 23, 427, &window.labels.1, regular(20), BLACK, H::Right, V::Middle);
    }

    fn music(&mut self, im: &mut Gray, clock: Clock, s: &Music, menu: &str) {
        self.header(im, clock, "音乐", true, "");
        self.button(im, MENU, menu, "歌单", 0);
        self.cover(im, MUSIC_COVER, &s.cover);
        let left = MUSIC_COVER.x1 + 36;
        let width = RIGHT - left;
        let (status, style) = self.fonts.fitted(&s.status, regular(25), width, 18);
        self.fonts.text(im, left, 110, &status, style, BLACK, H::Left, V::Middle);
        let (lines, style) = self.title(if s.title.is_empty() { "未播放" } else { &s.title }, width);
        let step = style.size as i32 + 8;
        let mut y = 136 + step / 2;
        for line in &lines {
            self.fonts.text(im, left, y, line, style, BLACK, H::Left, V::Middle);
            y += step;
        }
        let artist = if s.artist.is_empty() { "未知歌手" } else { &s.artist };
        let (artist, below) = self.fonts.fitted(artist, regular(32), width, 22);
        y += 24 - step / 2;
        self.fonts.text(im, left, y, &artist, below, BLACK, H::Left, V::Middle);
        im.line(&[(left, y + 32), (left + 72, y + 32)], 3, BLACK);
        let top = y + 50;
        let room = MUSIC_COVER.y1 - top;
        let lines = if s.error.is_empty() {
            s.lines.clone()
        } else {
            self.fonts.lines(&s.error, regular(26), width, 3).into_iter().map(|l| (l, false)).collect()
        };
        // The line that is sung, the one before it, and what follows.
        let fit = (room / 42).clamp(1, 4) as usize;
        let current = lines.iter().position(|(_, now)| *now).unwrap_or(0);
        let first = current.saturating_sub(1).min(lines.len().saturating_sub(fit));
        for (i, (line, current)) in lines.iter().skip(first).take(fit).enumerate() {
            let style = if *current { bold(31) } else { regular(26) };
            let (line, style) = self.fonts.fitted(line, style, width, 18);
            let y = top + 21 + i as i32 * 42;
            self.fonts.text(im, left, y, &line, style, BLACK, H::Left, V::Middle);
        }
        self.playback(im, s.playing);
    }

    /// The bar below a song.
    fn playback(&mut self, im: &mut Gray, playing: bool) {
        const Y: i32 = 479;
        im.round_rect((LEFT, 432, RIGHT - 1, 526), 24, 2, BLACK);
        let middle = PLAYBACK.map(|area| (area.x0 + area.x1) / 2);
        im.disc(MIDDLE, Y, 38, BLACK);
        if playing {
            im.round_rect((465, Y - 17, 473, Y + 17), 2, 0, WHITE);
            im.round_rect((487, Y - 17, 495, Y + 17), 2, 0, WHITE);
        } else {
            im.polygon(&[(470, Y - 19), (470, Y + 19), (499, Y)], WHITE);
        }
        let x = middle[1] - 20;
        im.fill_rect(Rect::new(x, Y - 17, x + 7, Y + 18), BLACK);
        im.polygon(&[(x + 39, Y - 18), (x + 39, Y + 18), (x + 8, Y)], BLACK);
        let x = middle[5] - 20;
        im.polygon(&[(x, Y - 18), (x, Y + 18), (x + 31, Y)], BLACK);
        im.fill_rect(Rect::new(x + 32, Y - 17, x + 39, Y + 18), BLACK);
        for (x, on) in [(middle[2], -1), (middle[4], 1)] {
            for step in [-13, 13] {
                let x = x + step * on;
                im.polygon(&[(x - 13 * on, Y - 28), (x - 13 * on, Y + 4), (x + 13 * on, Y - 12)], BLACK);
            }
            self.fonts.text(im, x, Y + 24, "10 秒", regular(20), BLACK, H::Middle, V::Middle);
        }
        for (x, louder) in [(middle[0], false), (middle[6], true)] {
            let x = x - 30;
            im.fill_rect(Rect::new(x, Y - 8, x + 9, Y + 9), BLACK);
            im.polygon(&[(x + 8, Y - 8), (x + 22, Y - 20), (x + 22, Y + 20), (x + 8, Y + 8)], BLACK);
            im.fill_rect(Rect::new(x + 36, Y - 2, x + 61, Y + 3), BLACK);
            if louder {
                im.fill_rect(Rect::new(x + 46, Y - 12, x + 51, Y + 13), BLACK);
            }
        }
    }

    /// The largest title that fits on one line, or on two.
    fn title(&mut self, title: &str, width: i32) -> (Vec<String>, Style) {
        for size in (36..=58).rev().step_by(2) {
            let lines = self.fonts.lines(title, bold(size), width, 9);
            if lines.len() == 1 || (lines.len() == 2 && size <= 42) {
                return (lines, bold(size));
            }
        }
        let mut lines = self.fonts.lines(title, bold(36), width, 3);
        if lines.len() > 2 {
            lines.truncate(2);
            let last = lines[1].clone() + "……";
            lines[1] = self.fonts.fit(&last, bold(36), width);
        }
        (lines, bold(36))
    }

    fn list(&mut self, im: &mut Gray, clock: Clock, s: &List, menu: &str) {
        self.header(im, clock, "歌单", true, "");
        self.button(im, MENU, menu, "播放页", 0);
        for (i, (area, name)) in list_tabs(s.tabs.len()).into_iter().zip(&s.tabs).enumerate() {
            let chosen = i == s.tab;
            if chosen {
                im.round_rect((area.x0 + 2, 86, area.x1 - 3, 128), 12, 0, BLACK);
            }
            let style = if chosen { bold(25) } else { regular(25) };
            let (name, style) = self.fonts.fitted(name, style, area.width() - 14, 16);
            let color = if chosen { WHITE } else { BLACK };
            self.fonts.text(im, (area.x0 + area.x1) / 2, 108, &name, style, color, H::Middle, V::Middle);
        }
        im.line(&[(LEFT, 137), (RIGHT - 1, 137)], 2, BLACK);
        if s.rows.is_empty() {
            for (i, line) in self.fonts.lines(&s.message, regular(30), WIDTH - 20, 6).iter().enumerate() {
                self.fonts.text(im, LEFT + 10, 184 + i as i32 * 46, line, regular(30), BLACK, H::Left, V::Middle);
            }
            return;
        }
        for (i, (title, artist)) in s.rows.iter().enumerate() {
            let area = list_row(i);
            let selected = i == s.selected;
            if selected {
                im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 12, 0, BLACK);
            } else if i > 0 && i != s.selected + 1 {
                im.line(&[(area.x0, area.y0 - 1), (area.x1 - 1, area.y0 - 1)], 1, BLACK);
            }
            let (left, right, y) = (area.x0 + 20, area.x1 - 21, (area.y0 + area.y1) / 2);
            let color = if selected { WHITE } else { BLACK };
            let artist = if artist.is_empty() { "未知歌手" } else { artist };
            let (artist, style) = self.fonts.fitted(artist, regular(24), 300, 18);
            self.fonts.text(im, right, y, &artist, style, color, H::Right, V::Middle);
            let room = right - self.fonts.width(&artist, style) - 24 - left;
            let (title, style) = self.fonts.fitted(title, bold(30), room, 20);
            self.fonts.text(im, left, y, &title, style, color, H::Left, V::Middle);
        }
        if !s.message.is_empty() {
            // What is going on is worth more than turning over.
            let (message, style) = self.fonts.fitted(&s.message, regular(28), WIDTH - 20, 18);
            self.fonts.text(im, MIDDLE, 496, &message, style, BLACK, H::Middle, V::Middle);
            return;
        }
        if s.place.1 > LIST_ROWS {
            self.button(im, BAR[0], "", "上一页", -1);
            self.button(im, BAR[2], "", "下一页", 1);
        }
        let place = format!("{} / {}", s.place.0, s.place.1);
        self.fonts.text(im, MIDDLE, 496, &place, bold(30), BLACK, H::Middle, V::Middle);
    }

    fn cover(&mut self, im: &mut Gray, area: Rect, cover: &super::scene::Cover) {
        let (x0, y0, x1, y1) = (area.x0, area.y0, area.x1, area.y1);
        if let Some(picture) = &cover.0 {
            let mask = self.corners.entry((area.width(), area.height())).or_insert_with(|| {
                let mut path = Path::default();
                path.round_rect(0.0, 0.0, area.width() as f32, area.height() as f32, 14.0, false);
                rasterize(&path)
            });
            im.paste_masked(picture, mask, x0, y0);
            im.round_rect((x0, y0, x1 - 1, y1 - 1), 14, 2, 34);
            return;
        }
        im.round_rect((x0, y0, x1 - 1, y1 - 1), 14, 0, BLACK);
        let (cx, cy) = ((x0 + x1) / 2, (y0 + y1) / 2);
        for r in [100, 80, 60] {
            im.ring(cx, cy, r, 2, WHITE);
        }
        im.disc(cx, cy, 28, WHITE);
        im.disc(cx, cy, 6, BLACK);
    }

    fn talk(&mut self, im: &mut Gray, clock: Clock, s: &Talk) {
        self.header(im, clock, s.title, false, "");
        for (i, line) in self.fonts.lines(&s.user, regular(31), WIDTH - 8, 2).iter().enumerate() {
            self.fonts.text(im, LEFT + 4, 108 + i as i32 * 42, line, regular(31), BLACK, H::Left, V::Middle);
        }
        im.line(&[(LEFT, 178), (RIGHT - 1, 178)], 1, BLACK);
        for (i, line) in self.fonts.lines(&s.reply, regular(37), WIDTH - 8, 5).iter().enumerate() {
            self.fonts.text(im, LEFT + 4, 212 + i as i32 * 52, line, regular(37), BLACK, H::Left, V::Middle);
        }
        self.button(im, BAR[1], "", "结束对话", 0);
    }

    fn volume(&mut self, im: &mut Gray, volume: Volume) {
        let (text, style) =
            if volume.muted { ("静音".to_string(), bold(37)) } else { (format!("{}%", volume.percent), digits(37)) };
        let part = if volume.muted { 0.0 } else { volume.percent as f64 / 100.0 };
        self.strip(im, "音量", &text, style, Some(part));
    }

    fn jump(&mut self, im: &mut Gray, jump: Jump) {
        let clock = |seconds: f64| format!("{}:{:02}", seconds as u32 / 60, seconds as u32 % 60);
        if !jump.problem.is_empty() {
            return self.strip(im, jump.problem, "", bold(37), None);
        }
        let text = format!("{} / {}", clock(jump.position), clock(jump.duration));
        let title = if jump.forward { "快进" } else { "后退" };
        self.strip(im, title, &text, digits(37), Some(jump.position / jump.duration.max(1.0)));
    }

    /// A strip across the lower part, with a bar that is filled in part.
    fn strip(&mut self, im: &mut Gray, title: &str, value: &str, style: Style, part: Option<f64>) {
        let mut strip = Gray::new(W, H_PX - VOLUME_Y as usize, WHITE);
        strip.fill_rect(Rect::new(0, 0, W as i32, 3), BLACK);
        let y = if part.is_some() { 38 } else { 60 };
        self.fonts.text(&mut strip, LEFT + 4, y, title, bold(34), BLACK, H::Left, V::Middle);
        self.fonts.text(&mut strip, RIGHT - 4, y, value, style, BLACK, H::Right, V::Middle);
        if let Some(part) = part {
            strip.round_rect((LEFT + 4, 76, RIGHT - 5, 101), 6, 3, BLACK);
            let filled = ((WIDTH - 14) as f64 * part.clamp(0.0, 1.0)).round() as i32;
            if filled > 0 {
                strip.fill_rect(Rect::new(LEFT + 7, 79, LEFT + 7 + filled, 99), BLACK);
            }
        }
        strip.threshold(None);
        im.paste(&strip, 0, VOLUME_Y);
    }
}

/// Two joined notes in a black disc.
pub(super) fn notes(im: &mut Gray, cx: i32, cy: i32, r: i32) {
    notes_in(im, cx, cy, r, BLACK, WHITE);
}

pub(super) fn notes_in(im: &mut Gray, cx: i32, cy: i32, r: i32, field: u8, ink: u8) {
    im.disc(cx, cy, r, field);
    let at = |x: i32, y: i32| (cx + x * r / 100, cy + y * r / 100);
    for (x, y) in [(-32, 38), (24, 28)] {
        let (x, y) = at(x, y);
        let mut head = Path::default();
        head.ellipse(x as f32 + 0.5, y as f32 + 0.5, r as f32 * 0.17, r as f32 * 0.14, false);
        im.fill(&head, ink);
    }
    let width = (r / 12).max(3);
    for (x, low, high) in [(-18, 38, -36), (38, 28, -46)] {
        let ((x, y0), (_, y1)) = (at(x, low), at(x, high));
        im.line(&[(x, y0), (x, y1)], width, ink);
    }
    im.polygon(&[at(-20, -38), at(41, -49), at(41, -28), at(-20, -17)], ink);
}

/// Fixed decimals without trailing zeros, or `--` when there is no value.
pub fn number(value: Option<f64>, decimals: usize, suffix: &str) -> String {
    let Some(value) = value.filter(|v| v.is_finite()) else { return "--".into() };
    let mut text = format!("{value:.decimals$}");
    if decimals > 0 {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    if text == "-0" {
        text.remove(0);
    }
    text + suffix
}

/// A picture at one half, a third and so on of its size.
fn shrink(im: &Gray, part: usize) -> Gray {
    let mut out = Gray::new(im.w / part, im.h / part, WHITE);
    for y in 0..out.h {
        for x in 0..out.w {
            let rows = (0..part).map(|dy| &im.px[(y * part + dy) * im.w + x * part..][..part]);
            let sum: usize = rows.flatten().map(|v| *v as usize).sum();
            // Rather dark than broken: thin strokes must survive.
            out.px[y * out.w + x] = if sum < 160 * part * part { BLACK } else { WHITE };
        }
    }
    out
}

fn sun(im: &mut Gray, cx: i32, cy: i32, r: i32, (from, to): (f32, f32), stroke: i32) {
    im.ring(cx, cy, r, stroke, BLACK);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let at = |d: f32| (cx + (a.cos() * d).round() as i32, cy + (a.sin() * d).round() as i32);
        im.line(&[at(from), at(to)], stroke, BLACK);
    }
}

fn moon(im: &mut Gray, cx: i32, cy: i32, r: i32) {
    im.disc(cx, cy, r, BLACK);
    im.disc(cx + (r as f32 * 0.63).round() as i32, cy - (r as f32 * 0.32).round() as i32, r, WHITE);
}

fn cloud(im: &mut Gray, left: i32, top: i32, width: i32) {
    let s = width as f32 / 224.0;
    let (l, t) = (left as f32, top as f32);
    // The white body is the same shape drawn six pixels smaller.
    for (inset, value) in [(0.0, BLACK), (6.0, WHITE)] {
        for (x0, y0, x1, y1) in [(1.0, 45.0, 89.0, 123.0), (49.0, 2.0, 164.0, 115.0), (138.0, 39.0, 223.0, 122.0)] {
            let (cx, cy) = ((x0 + x1) / 2.0 * s + l, (y0 + y1) / 2.0 * s + t);
            let mut path = Path::default();
            path.ellipse(cx, cy, (x1 - x0) / 2.0 * s - inset, (y1 - y0) / 2.0 * s - inset, false);
            im.fill(&path, value);
        }
        let (x0, y0, x1, y1) = (3.0 * s + l, 64.0 * s + t, 221.0 * s + l, 124.0 * s + t);
        let mut path = Path::default();
        path.round_rect(x0 + inset, y0 + inset, x1 - inset, y1 - inset, 32.0 * s - inset, false);
        im.fill(&path, value);
    }
}

fn rain(im: &mut Gray, xs: &[i32]) {
    for x in xs {
        im.line(&[(x + 9, 154), (x - 5, 188)], 8, BLACK);
    }
}

fn flake(im: &mut Gray, x: i32, y: i32) {
    for i in 0..3 {
        let a = i as f32 * std::f32::consts::FRAC_PI_3;
        let (dx, dy) = ((a.cos() * 13.0).round() as i32, (a.sin() * 13.0).round() as i32);
        im.line(&[(x - dx, y - dy), (x + dx, y + dy)], 5, BLACK);
    }
}

fn icon(sky: Sky, night: bool) -> Gray {
    let mut picture = Gray::new(300, 200, WHITE);
    let im = &mut picture;
    let star = [(226, 31), (231, 47), (248, 51), (231, 56), (226, 73), (221, 56), (205, 51), (221, 47)];
    match sky {
        Sky::Clear if night => {
            moon(im, 141, 101, 76);
            im.polygon(&star, BLACK);
            im.disc(247, 107, 4, BLACK);
        }
        Sky::Clear => sun(im, 150, 99, 52, (65.0, 91.0), 8),
        Sky::Clouds => cloud(im, 26, 30, 248),
        Sky::Overcast => {
            cloud(im, 95, 16, 166);
            cloud(im, 28, 56, 225);
        }
        Sky::Partly | Sky::Showers => {
            if night {
                moon(im, 213, 51, 41);
            } else {
                sun(im, 213, 62, 28, (36.0, 50.0), 6);
            }
            cloud(im, 30, if sky == Sky::Partly { 55 } else { 39 }, 213);
            if sky == Sky::Showers {
                rain(im, &[94, 144, 194]);
            }
        }
        Sky::Fog => {
            cloud(im, 48, 4, 204);
            for (left, right, y) in [(46, 254, 141), (62, 238, 161), (80, 220, 181)] {
                im.line(&[(left, y), (right, y)], 7, BLACK);
            }
        }
        Sky::Unknown => {}
        _ => {
            cloud(im, 25, 14, 250);
            match sky {
                Sky::Thunder => {
                    let bolt = [(154, 136), (125, 170), (149, 170), (140, 198), (180, 156), (157, 156), (171, 136)];
                    im.polygon(&bolt, BLACK);
                    rain(im, &[78, 222]);
                }
                Sky::Snow => [83, 150, 217].iter().for_each(|x| flake(im, *x, 174)),
                Sky::Sleet => {
                    flake(im, 150, 174);
                    rain(im, &[83, 217]);
                }
                Sky::HeavyRain => rain(im, &[72, 112, 152, 192, 232]),
                _ => rain(im, &[91, 150, 209]),
            }
        }
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(number(Some(18.0), 1, "°C"), "18°C");
        assert_eq!(number(Some(-3.25), 1, ""), "-3.2");
        assert_eq!(number(Some(615.0495), 4, ""), "615.0495");
        assert_eq!(number(Some(62.4), 0, "%"), "62%");
        assert_eq!(number(Some(100.0), 0, "%"), "100%");
        assert_eq!(number(Some(-0.01), 1, ""), "0");
        assert_eq!(number(None, 1, "°C"), "--");
        assert_eq!(number(Some(f64::NAN), 1, "°C"), "--");
    }
}
