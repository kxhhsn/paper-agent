//! The page layouts. Positions are shared with touch handling in `core`.

use std::collections::HashMap;

use super::canvas::{Gray, Mask, Path, Rect, rasterize};
use super::scene::{
    Assets, CardBody, Chart, Clock, ClockPage, Forecast, Frame, Home, Jump, Keys, List, Music, Quote, Scene, Sky, Talk,
    Volume, Weather,
};
use super::text::{Fonts, H, Style, V, bold, digits, regular};

pub const W: usize = 960;
pub const H_PX: usize = 540;
/// Touch and drawing areas; right and bottom edges are exclusive.
/// The arrow back, together with the title beside it.
pub const BACK: Rect = Rect::new(0, 0, 300, 80);
pub const TIME: Rect = Rect::new(385, 0, 575, 80);
/// Buttons in the header. The menu key of a remote does the same as the first.
pub const MENU: Rect = Rect::new(768, 14, 932, 67);
pub const SOURCE: Rect = Rect::new(590, 14, 754, 67);
/// The arrows around the number of a price.
pub const TURN: Rect = Rect::new(741, 24, 926, 73);
pub const CITY_ARROWS: [Rect; 2] = [Rect::new(570, 91, 614, 177), Rect::new(885, 91, 931, 177)];
pub const MUSIC_COVER: Rect = Rect::new(626, 101, 932, 407);
/// The bar below a song: quieter, previous, back, play, forward, next, louder.
pub const PLAYBACK: [Rect; 7] = [
    Rect::new(28, 449, 153, 519),
    Rect::new(153, 449, 257, 519),
    Rect::new(257, 449, 411, 519),
    Rect::new(411, 449, 550, 519),
    Rect::new(550, 449, 704, 519),
    Rect::new(704, 449, 808, 519),
    Rect::new(808, 449, 933, 519),
];
pub const LIST_COVER: Rect = Rect::new(550, 147, 932, 529);
/// The buttons that turn over a long list, and the place in it between them.
pub const LIST_PAGES: [Rect; 2] = [Rect::new(476, 147, 536, 219), Rect::new(476, 457, 536, 529)];
pub const LIST_ROWS: usize = 4;
/// Starts on a refresh row of the panel, below the album cover.
const VOLUME_Y: i32 = 420;
const CITY_X: i32 = 749;

const BLACK: u8 = 0;
const WHITE: u8 = 255;

/// The cards of the start page, side by side.
pub fn home_cards(count: usize) -> Vec<Rect> {
    const LEFT: i32 = 27;
    const RIGHT: i32 = 934;
    const GAP: i32 = 17;
    let count = count.clamp(1, 3) as i32;
    let width = (RIGHT - LEFT - GAP * (count - 1)) / count;
    (0..count).map(|i| LEFT + i * (width + GAP)).map(|x| Rect::new(x, 105, x + width, 528)).collect()
}

/// The sources above the song list, side by side.
pub fn list_tabs(count: usize) -> Vec<Rect> {
    let count = count.max(1) as i32;
    let edge = |i: i32| 28 + (904 * i + count / 2) / count;
    (0..count).map(|i| Rect::new(edge(i), 88, edge(i + 1), 135)).collect()
}

/// The songs below them.
pub fn list_row(index: usize) -> Rect {
    let top = 147 + index as i32 * 97;
    Rect::new(28, top, 462, top + 91)
}

/// Where a card of the start page shows an album cover.
pub fn card_cover(card: Rect) -> Rect {
    let left = (card.x0 + card.x1) / 2 - 92;
    Rect::new(left, 186, left + 184, 370)
}

pub struct Renderer {
    pub fonts: Fonts,
    icons: HashMap<(Sky, bool), Gray>,
    corners: HashMap<(i32, i32), Mask>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self { fonts: Fonts::load(), icons: HashMap::new(), corners: HashMap::new() }
    }
}

impl Renderer {
    pub fn draw(&mut self, frame: &Frame) -> Gray {
        let mut im = Gray::new(W, H_PX, WHITE);
        let mut picture = None;
        match &frame.scene {
            Scene::Home(s) => picture = self.home(&mut im, frame.clock, s, frame.battery),
            Scene::Clock(s) => self.clock(&mut im, frame.clock, s),
            Scene::Weather(s) => self.weather(&mut im, frame.clock, s, &frame.keys),
            Scene::Forecast(s) => self.forecast(&mut im, frame.clock, s, &frame.keys),
            Scene::Assets(s) => self.assets(&mut im, frame.clock, s),
            Scene::Music(s) => {
                self.music(&mut im, frame.clock, s, &frame.keys);
                picture = Some(MUSIC_COVER);
            }
            Scene::List(s) => {
                self.list(&mut im, frame.clock, s, &frame.keys);
                picture = Some(LIST_COVER);
            }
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

    fn header(&mut self, im: &mut Gray, clock: Clock, title: &str, back: bool) {
        if back {
            im.line(&[(42, 28), (29, 41), (42, 54)], 3, BLACK);
        }
        self.fonts.text(im, if back { 58 } else { 34 }, 15, title, bold(39), BLACK, H::Left, V::Ascender);
        let time = format!("{:02}:{:02}", clock.hour, clock.minute);
        self.fonts.text(im, 480, 39, &time, digits(52), BLACK, H::Middle, V::Middle);
        im.line(&[(28, 79), (932, 79)], 2, BLACK);
    }

    /// A button in the header, with the sign of the key that does the same.
    fn button(&mut self, im: &mut Gray, area: Rect, key: &str, label: &str) {
        im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 12, 2, BLACK);
        let y = (area.y0 + area.y1) / 2;
        // Remotes show three bars on their menu key, others have a name.
        let bars = key == "菜单";
        let (key, style) = self.fonts.fitted(key, bold(21), 44, 12);
        let sign = if bars { 22 } else { self.fonts.width(&key, style) + 14 };
        let sign = if key.is_empty() { 0 } else { sign + 9 };
        let (label, text) = self.fonts.fitted(label, regular(25), area.width() - 16 - sign, 16);
        let mut x = (area.x0 + area.x1 - sign - self.fonts.width(&label, text)) / 2;
        if bars {
            for dy in [-9, 0, 9] {
                im.line(&[(x, y + dy), (x + 21, y + dy)], 3, BLACK);
            }
        } else if !key.is_empty() {
            im.round_rect((x, y - 14, x + sign - 10, y + 14), 6, 0, BLACK);
            self.fonts.text(im, x + (sign - 9) / 2, y + 1, &key, style, WHITE, H::Middle, V::Middle);
        }
        x += sign;
        self.fonts.text(im, x, y + 1, &label, text, BLACK, H::Left, V::Middle);
    }

    /// The charge of the screen itself. Returns where it begins.
    fn battery(&mut self, im: &mut Gray, right: i32, y: i32, level: u8) -> i32 {
        // What stands beside it must not move with every number.
        let left = right - self.fonts.width("100%", digits(23));
        self.fonts.text(im, right, y, &format!("{level}%"), digits(23), BLACK, H::Right, V::Middle);
        let (x0, x1) = (left - 57, left - 13);
        im.round_rect((x0, y - 11, x1, y + 11), 5, 2, BLACK);
        im.fill_rect(Rect::new(x1 + 1, y - 5, x1 + 5, y + 6), BLACK);
        let charge = (x1 - x0 - 7) * level.min(100) as i32 / 100;
        im.fill_rect(Rect::new(x0 + 4, y - 7, x0 + 4 + charge, y + 8), BLACK);
        x0
    }

    /// Draws the cards and returns the area of an album cover on them.
    fn home(&mut self, im: &mut Gray, clock: Clock, s: &Home, battery: Option<u8>) -> Option<Rect> {
        self.header(im, clock, "我的看板", false);
        let date = format!("{} 月 {} 日  周{}", clock.month, clock.day, clock.weekday_name());
        let right = battery.map_or(925, |level| self.battery(im, 931, 42, level) - 18);
        self.fonts.text(im, right, 42, &date, regular(22), BLACK, H::Right, V::Middle);
        let mut picture = None;
        for (i, (area, card)) in home_cards(s.cards.len()).into_iter().zip(&s.cards).enumerate() {
            let edge = if Some(i) == s.focus { 8 } else { 3 };
            im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 18, edge, BLACK);
            let (left, right, middle) = (area.x0 + 24, area.x1 - 25, (area.x0 + area.x1) / 2);
            let width = right - left;
            // The city says more than the word “天气”.
            let name = match &card.body {
                CardBody::Weather(w) if card.name == "天气" => &w.city,
                _ => &card.name,
            };
            let (name, style) = self.fonts.fitted(name, bold(33), width, 20);
            self.fonts.text(im, left, 143, &name, style, BLACK, H::Left, V::Middle);
            im.line(&[(left, 171), (right, 171)], 2, BLACK);
            match &card.body {
                CardBody::Weather(w) => {
                    let icon = self.small_icon(w.sky, w.night);
                    im.paste(&icon, middle - 75, 181);
                    let temp = number(w.temp.map(f64::round), 0, "°");
                    self.fonts.text(im, middle + 8, 346, &temp, digits(104), BLACK, H::Middle, V::Middle);
                    let (label, style) = self.fonts.fitted(&w.label, bold(34), width, 20);
                    self.fonts.text(im, middle, 431, &label, style, BLACK, H::Middle, V::Middle);
                    let round = |t: Option<f64>| number(t.map(f64::round), 0, "°");
                    let range = format!("{} / {}", round(w.low), round(w.high));
                    self.fonts.text(im, middle, 481, &range, digits(29), BLACK, H::Middle, V::Middle);
                }
                CardBody::Assets(rows) => {
                    if rows.is_empty() {
                        self.fonts.text(im, left, 214, "还没有行情", regular(26), BLACK, H::Left, V::Middle);
                    }
                    for (i, (name, price, change)) in rows.iter().enumerate() {
                        let y = 178 + i as i32 * 86;
                        if i > 0 {
                            im.line(&[(left, y), (right, y)], 1, BLACK);
                        }
                        let name = self.fonts.fit(name, regular(25), width);
                        self.fonts.text(im, left, y + 23, &name, regular(25), BLACK, H::Left, V::Middle);
                        let change = change.map_or("--".into(), |c| format!("{c:+.2}%"));
                        let taken = self.fonts.width(&change, digits(23));
                        self.fonts.text(im, right, y + 59, &change, digits(23), BLACK, H::Right, V::Middle);
                        let (price, style) = self.fonts.fitted(price, digits(35), width - taken - 12, 18);
                        self.fonts.text(im, left, y + 58, &price, style, BLACK, H::Left, V::Middle);
                    }
                }
                CardBody::Music { title, artist, status, cover } => {
                    let frame = card_cover(area);
                    if cover.0.is_some() {
                        picture = Some(frame);
                        self.cover(im, frame, cover);
                    } else {
                        for (r, width) in [(72, 4), (50, 2), (13, 4)] {
                            im.ring(middle, 277, r, width, BLACK);
                        }
                    }
                    let (title, style) = self.fonts.fitted(title, bold(35), width, 22);
                    self.fonts.text(im, middle, 404, &title, style, BLACK, H::Middle, V::Middle);
                    let (artist, style) = self.fonts.fitted(artist, regular(26), width, 18);
                    self.fonts.text(im, middle, 447, &artist, style, BLACK, H::Middle, V::Middle);
                    self.fonts.text(im, middle, 488, status, regular(22), BLACK, H::Middle, V::Middle);
                }
            }
        }
        picture
    }

    /// Time and date that can be read across the room.
    fn clock(&mut self, im: &mut Gray, clock: Clock, s: &ClockPage) {
        let time = format!("{:02}:{:02}", clock.hour, clock.minute);
        self.fonts.text(im, 480, 200, &time, digits(275), BLACK, H::Middle, V::Middle);
        let date = format!("{} 月 {} 日  星期{}", clock.month, clock.day, clock.weekday_name());
        self.fonts.text(im, 480, 386, &date, bold(46), BLACK, H::Middle, V::Middle);
        im.line(&[(60, 433), (900, 433)], 2, BLACK);
        let mut left = 60;
        if let Some(w) = &s.weather {
            let round = |t: Option<f64>| number(t.map(f64::round), 0, "°");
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

    fn small_icon(&mut self, sky: Sky, night: bool) -> Gray {
        half(self.icons.entry((sky, night)).or_insert_with(|| icon(sky, night)))
    }

    fn forecast(&mut self, im: &mut Gray, clock: Clock, s: &Forecast, keys: &Keys) {
        self.header(im, clock, &s.city, true);
        self.button(im, MENU, &keys.menu, "现在");
        if s.days.is_empty() {
            self.fonts.text(im, 480, 300, "还没有天气预报", regular(32), BLACK, H::Middle, V::Middle);
            return;
        }
        let column = 904 / s.days.len().max(1) as i32;
        for (i, day) in s.days.iter().enumerate() {
            let left = 28 + i as i32 * column;
            let middle = left + column / 2;
            if i > 0 {
                im.line(&[(left, 102), (left, 518)], 1, BLACK);
            }
            self.fonts.text(im, middle, 119, &day.name, bold(38), BLACK, H::Middle, V::Middle);
            self.fonts.text(im, middle, 162, &day.date, digits(24), BLACK, H::Middle, V::Middle);
            let icon = self.small_icon(day.sky, false);
            im.paste(&icon, middle - 75, 188);
            let (label, style) = self.fonts.fitted(&day.label, bold(31), column - 16, 18);
            self.fonts.text(im, middle, 322, &label, style, BLACK, H::Middle, V::Middle);
            let round = |t: Option<f64>| number(t.map(f64::round), 0, "°");
            self.fonts.text(im, middle, 384, &round(day.high), digits(50), BLACK, H::Middle, V::Middle);
            self.fonts.text(im, middle, 435, &round(day.low), digits(34), BLACK, H::Middle, V::Middle);
            let rain = format!("降水 {}", number(day.rain, 0, "%"));
            self.fonts.text(im, middle, 490, &rain, regular(24), BLACK, H::Middle, V::Middle);
        }
    }

    fn weather(&mut self, im: &mut Gray, clock: Clock, s: &Weather, keys: &Keys) {
        self.header(im, clock, "天气", true);
        self.button(im, MENU, &keys.menu, "未来几天");
        let date = format!("{} 月 {} 日 星期{}", clock.month, clock.day, clock.weekday_name());
        let (line, style) = self.fonts.fitted(&format!("{date}   ·   {}", s.status), regular(28), 510, 18);
        self.fonts.text(im, 38, 92, &line, style, BLACK, H::Left, V::Ascender);
        self.temperature(im, s.temp);
        let range = format!("最高 {}   最低 {}", number(s.high, 1, "°C"), number(s.low, 1, "°C"));
        let (range, style) = self.fonts.fitted(&range, bold(36), 515, 22);
        self.fonts.text(im, 38, 428, &range, style, BLACK, H::Left, V::Baseline);

        im.line(&[(560, 101), (560, 447)], 2, BLACK);
        let (city, style) = self.fonts.fitted(&s.city, bold(104), if s.several { 270 } else { 349 }, 24);
        self.fonts.text(im, CITY_X, 89, &city, style, BLACK, H::Middle, V::Top);
        if s.several {
            for (area, direction) in CITY_ARROWS.iter().zip([-1, 1]) {
                let (x, y) = ((area.x0 + area.x1 - 1) / 2, (area.y0 + area.y1 - 1) / 2);
                im.line(&[(x - direction * 6, y - 11), (x + direction * 5, y), (x - direction * 6, y + 11)], 4, BLACK);
            }
        }
        let icon = self.icons.entry((s.sky, s.night)).or_insert_with(|| icon(s.sky, s.night));
        im.paste(icon, 599, 183);
        let (label, style) = self.fonts.fitted(&s.label, bold(72), 345, 24);
        self.fonts.text(im, CITY_X, 449, &label, style, BLACK, H::Middle, V::Baseline);
        im.line(&[(38, 464), (922, 464)], 2, BLACK);
        let details = [
            format!("体感 {}", number(s.feels, 1, "°C")),
            format!("湿度 {}", number(s.humidity, 0, "%")),
            format!("风速 {}", number(s.wind, 1, " km/h")),
        ];
        let column = 884.0 / 3.0;
        for (i, text) in details.iter().enumerate() {
            let (text, style) = self.fonts.fitted(text, bold(35), column as i32 - 12, 18);
            let x = (38.0 + i as f32 * column).round() as i32;
            self.fonts.text(im, x, 523, &text, style, BLACK, H::Left, V::Baseline);
        }
    }

    /// A very large whole number with a small decimal and unit beside it.
    fn temperature(&mut self, im: &mut Gray, value: Option<f64>) {
        let text = number(value, 1, "");
        let (whole, fraction) = match text.split_once('.') {
            Some((whole, rest)) => (whole.to_string(), format!(".{rest}")),
            None => (text, String::new()),
        };
        let small = |size: u16| ((size as f32 * 0.26).round() as u16).max(23);
        let unit = |size: u16| ((size as f32 * 0.143).round() as u16).max(20);
        let mut size = 300;
        let mut tail;
        loop {
            tail = self.fonts.width(&fraction, digits(small(size))).max(self.fonts.width("°C", digits(unit(size))));
            if size <= 48 || self.fonts.width(&whole, digits(size)) + tail <= 523 {
                break;
            }
            size -= 1;
        }
        let whole = self.fonts.fit(&whole, digits(size), (523 - tail).max(1));
        self.fonts.text(im, 32, 369, &whole, digits(size), BLACK, H::Left, V::Baseline);
        let x = 33 + self.fonts.width(&whole, digits(size));
        self.fonts.text(im, x, 369, &fraction, digits(small(size)), BLACK, H::Left, V::Baseline);
        self.fonts.text(im, x, 225, "°C", digits(unit(size)), BLACK, H::Left, V::Baseline);
    }

    fn assets(&mut self, im: &mut Gray, clock: Clock, s: &Assets) {
        self.header(im, clock, "行情", true);
        let q = match s {
            Assets::Empty(message) => {
                self.pill(im, "0 / 0");
                self.fonts.text(im, 48, 150, message, regular(30), BLACK, H::Left, V::Ascender);
                return;
            }
            Assets::Quote(q) => q,
        };
        self.quote(im, q);
    }

    fn quote(&mut self, im: &mut Gray, q: &Quote) {
        self.pill(im, &format!("{} / {}", q.position.0, q.position.1));
        let (name, style) = self.fonts.fitted(&q.name, bold(43), 470, 24);
        self.fonts.text(im, 48, 107, &name, style, BLACK, H::Left, V::Ascender);
        let (price, style) = self.fonts.fitted(&number(q.price, 4, ""), digits(91), 475, 32);
        self.fonts.text(im, 52, 171, &price, style, BLACK, H::Left, V::Ascender);
        if !q.unit.is_empty() {
            let unit = self.fonts.fit(&q.unit, regular(24), 470);
            self.fonts.text(im, 54, 301, &unit, regular(24), BLACK, H::Left, V::Ascender);
        }
        let change = q.change.filter(|c| c.is_finite()).map_or("--".into(), |c| format!("{c:+.2}%"));
        im.round_rect((51, 365, 269, 422), 28, 0, BLACK);
        self.fonts.text(im, 160, 392, &change, digits(29), WHITE, H::Middle, V::Middle);
        self.chart(im, &q.chart);
        im.line(&[(36, 450), (924, 450)], 2, BLACK);
        self.fonts.text(im, 46, 474, "点屏幕左右两侧切换", regular(20), BLACK, H::Left, V::Ascender);
        let stamp = self.fonts.fit(&q.stamp, regular(17), 490);
        self.fonts.text(im, 913, 475, &stamp, regular(17), BLACK, H::Right, V::Top);
    }

    fn pill(&mut self, im: &mut Gray, value: &str) {
        let x0 = TURN.x0;
        im.round_rect((x0, TURN.y0, TURN.x1 - 1, TURN.y1 - 1), 24, 2, BLACK);
        im.line(&[(x0 + 28, 42), (x0 + 22, 48), (x0 + 28, 54)], 2, BLACK);
        im.line(&[(897, 42), (903, 48), (897, 54)], 2, BLACK);
        let (value, style) = self.fonts.fitted(value, bold(31), 925 - x0 - 80, 15);
        self.fonts.text(im, (x0 + 925) / 2, 48, &value, style, BLACK, H::Middle, V::Middle);
    }

    fn chart(&mut self, im: &mut Gray, c: &Chart) {
        im.round_rect((565, 132, 916, 404), 14, 2, BLACK);
        let title = match c {
            Chart { session: true, .. } => "当日走势",
            Chart { converted: true, .. } => "24 小时换算 · 元/克",
            _ => "近 24 小时走势",
        };
        self.fonts.text(im, 589, 151, title, regular(22), BLACK, H::Left, V::Ascender);
        if c.stale {
            self.fonts.text(im, 894, 156, "上次走势", regular(17), BLACK, H::Right, V::Top);
        }
        let Some(window) = c.window.as_ref().filter(|w| w.end > w.start) else {
            self.fonts.text(im, 590, 245, "暂无走势", regular(25), 80, H::Left, V::Ascender);
            return;
        };
        let (left, right) = (590, 893);
        self.fonts.text(im, left, 372, &window.labels.0, regular(16), BLACK, H::Left, V::Top);
        self.fonts.text(im, right, 372, &window.labels.1, regular(16), BLACK, H::Right, V::Top);
        if c.points.is_empty() {
            let text = if c.converted { "可换算数据不足" } else { "暂无走势" };
            self.fonts.text(im, 590, 245, text, regular(25), 80, H::Left, V::Ascender);
            return;
        }
        let low = c.points.iter().map(|p| p.price).fold(f64::INFINITY, f64::min);
        let high = c.points.iter().map(|p| p.price).fold(f64::NEG_INFINITY, f64::max);
        let middle = (low + high) / 2.0;
        // A tiny exchange rate change must not fill the whole height.
        let span = (high - low).max(if c.converted { middle * 0.005 } else { 0.0 });
        let place = |p: &super::scene::Point| {
            let x = left as f64 + (right - left) as f64 * (p.time - window.start) / (window.end - window.start);
            let y = if span > 0.0 { 278.0 - (p.price - middle) * 146.0 / span } else { 278.0 };
            (x.round() as i32, y.round() as i32)
        };
        for part in c.points.chunk_by(|a, b| a.segment == b.segment) {
            let line: Vec<(i32, i32)> = part.iter().map(place).collect();
            if let [(x, y)] = line[..] {
                im.disc(x, y, 2, BLACK);
            } else {
                im.line(&line, 3, BLACK);
            }
        }
    }

    fn music(&mut self, im: &mut Gray, clock: Clock, s: &Music, keys: &Keys) {
        self.header(im, clock, "音乐", true);
        self.button(im, SOURCE, &keys.source, "切换音源");
        self.button(im, MENU, &keys.menu, "歌单");
        let (status, style) = self.fonts.fitted(&s.status, regular(31), 225, 19);
        self.fonts.text(im, 35, 120, &status, style, 51, H::Left, V::Ascender);
        let (title, size) = self.title(if s.title.is_empty() { "未播放" } else { &s.title });
        for (i, line) in title.iter().enumerate() {
            let y = 177 + i as i32 * (size as i32 + 4);
            self.fonts.text(im, 32, y, line, bold(size), BLACK, H::Left, V::Ascender);
        }
        im.line(&[(36, 310), (116, 310)], 3, BLACK);
        let artist = if s.artist.is_empty() { "未知歌手" } else { &s.artist };
        let (artist, style) = self.fonts.fitted(artist, regular(44), 225, 26);
        self.fonts.text(im, 35, 325, &artist, style, 34, H::Left, V::Ascender);
        im.line(&[(270, 106), (270, 415)], 2, BLACK);

        let lines = if s.error.is_empty() {
            s.lines.clone()
        } else {
            self.fonts.lines(&s.error, regular(25), 310, 3).into_iter().map(|l| (l, false)).collect()
        };
        for (i, (line, current)) in lines.iter().take(5).enumerate() {
            let style = if *current { bold(31) } else { regular(25) };
            let (line, style) = self.fonts.fitted(line, style, 320, 17);
            let color = if *current { BLACK } else { 85 };
            self.fonts.text(im, 450, 180 + i as i32 * 56, &line, style, color, H::Middle, V::Middle);
        }
        self.cover(im, MUSIC_COVER, &s.cover);
        im.round_rect((28, 449, 932, 518), 20, 2, BLACK);
        let middle = PLAYBACK.map(|area| (area.x0 + area.x1) / 2);
        let x = middle[1] - 20;
        im.fill_rect(Rect::new(x, 468, x + 7, 499), BLACK);
        im.polygon(&[(x + 35, 466), (x + 35, 500), (x + 7, 483)], BLACK);
        im.disc(480, 483, 29, BLACK);
        if s.playing {
            im.round_rect((469, 470, 475, 496), 1, 0, WHITE);
            im.round_rect((485, 470, 491, 496), 1, 0, WHITE);
        } else {
            im.polygon(&[(472, 468), (472, 498), (494, 483)], WHITE);
        }
        let x = middle[5] - 16;
        im.polygon(&[(x, 466), (x, 500), (x + 28, 483)], BLACK);
        im.fill_rect(Rect::new(x + 29, 468, x + 36, 499), BLACK);
        for (x, forward) in [(middle[2], false), (middle[4], true)] {
            let label = if forward { "快进" } else { "后退" };
            let sign = if keys.arrows { 34 } else { 0 };
            let mut x = x - (self.fonts.width(label, regular(25)) + sign) / 2;
            if keys.arrows {
                // The arrow key of the remote that does the same.
                im.round_rect((x, 471, x + 25, 496), 6, 0, BLACK);
                let up = if forward { 1 } else { -1 };
                im.line(&[(x + 6, 483 + 4 * up), (x + 12, 483 - 4 * up), (x + 18, 483 + 4 * up)], 3, WHITE);
                x += sign;
            }
            self.fonts.text(im, x, 485, label, regular(25), BLACK, H::Left, V::Middle);
        }
        for (x, louder) in [(middle[0], false), (middle[6], true)] {
            let x = x - 27;
            im.fill_rect(Rect::new(x, 476, x + 7, 491), BLACK);
            im.polygon(&[(x + 6, 476), (x + 18, 466), (x + 18, 500), (x + 6, 490)], BLACK);
            im.fill_rect(Rect::new(x + 32, 481, x + 54, 485), BLACK);
            if louder {
                im.fill_rect(Rect::new(x + 41, 472, x + 45, 494), BLACK);
            }
        }
    }

    /// The largest title that fits on one line, or on two from 48 pixels down.
    fn title(&mut self, title: &str) -> (Vec<String>, u16) {
        for size in (38..=78).rev().step_by(2) {
            let wrapped = self.fonts.lines(title, bold(size), 225, 10);
            if wrapped.len() == 1 || (wrapped.len() == 2 && size <= 48) {
                return (wrapped, size);
            }
        }
        let mut wrapped = self.fonts.lines(title, bold(38), 225, 2);
        if let Some(last) = wrapped.last_mut() {
            *last = self.fonts.fit(&format!("{last}…"), bold(38), 225);
        }
        (wrapped, 38)
    }

    fn list(&mut self, im: &mut Gray, clock: Clock, s: &List, keys: &Keys) {
        self.header(im, clock, "歌单", true);
        self.button(im, SOURCE, &keys.source, "切换音源");
        self.button(im, MENU, &keys.menu, "正在播放");
        for (i, (area, name)) in list_tabs(s.tabs.len()).into_iter().zip(&s.tabs).enumerate() {
            let chosen = i == s.tab;
            if chosen {
                im.round_rect((area.x0 + 2, area.y0, area.x1 - 3, area.y1 - 6), 10, 0, BLACK);
            }
            let (name, style) = self.fonts.fitted(name, if chosen { bold(24) } else { regular(24) }, 122, 16);
            let color = if chosen { WHITE } else { BLACK };
            self.fonts.text(im, (area.x0 + area.x1) / 2, 109, &name, style, color, H::Middle, V::Middle);
        }
        im.line(&[(28, 137), (932, 137)], 1, BLACK);
        if s.rows.is_empty() {
            for (i, line) in self.fonts.lines(&s.message, regular(28), 860, 5).iter().enumerate() {
                self.fonts.text(im, 48, 176 + i as i32 * 46, line, regular(28), BLACK, H::Left, V::Ascender);
            }
            return;
        }
        for (i, (title, artist)) in s.rows.iter().enumerate() {
            let area = list_row(i);
            let selected = i == s.selected;
            if selected {
                im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 12, 0, BLACK);
            }
            let (left, width) = (area.x0 + 18, area.width() - 36);
            let (title, style) = self.fonts.fitted(title, bold(31), width, 18);
            let color = if selected { WHITE } else { BLACK };
            self.fonts.text(im, left, area.y0 + 5, &title, style, color, H::Left, V::Ascender);
            let artist = if artist.is_empty() { "未知歌手" } else { artist };
            let artist = self.fonts.fit(artist, regular(21), width);
            let color = if selected { 221 } else { 85 };
            self.fonts.text(im, left, area.y0 + 51, &artist, regular(21), color, H::Left, V::Ascender);
        }
        if s.place.1 > LIST_ROWS {
            for (area, up) in LIST_PAGES.iter().zip([1, -1]) {
                im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 12, 2, BLACK);
                let (x, y) = ((area.x0 + area.x1) / 2, (area.y0 + area.y1) / 2);
                im.line(&[(x - 13, y + 7 * up), (x, y - 7 * up), (x + 13, y + 7 * up)], 4, BLACK);
            }
            let x = (LIST_PAGES[0].x0 + LIST_PAGES[0].x1) / 2;
            for (y, number) in [(318, s.place.0), (358, s.place.1)] {
                self.fonts.text(im, x, y, &number.to_string(), digits(25), BLACK, H::Middle, V::Middle);
            }
            im.line(&[(x - 16, 338), (x + 16, 338)], 2, BLACK);
        }
        if s.message.is_empty() {
            self.cover(im, LIST_COVER, &s.cover);
            return;
        }
        let area = LIST_COVER;
        im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 14, 2, BLACK);
        let lines = self.fonts.lines(&s.message, regular(28), area.width() - 60, 7);
        let top = (area.y0 + area.y1) / 2 - lines.len() as i32 * 23;
        for (i, line) in lines.iter().enumerate() {
            self.fonts.text(im, area.x0 + 30, top + i as i32 * 46, line, regular(28), BLACK, H::Left, V::Ascender);
        }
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
        self.header(im, clock, "对话", false);
        self.fonts.text(im, 32, 85, s.title, regular(25), BLACK, H::Left, V::Ascender);
        im.line(&[(32, 128), (928, 128)], 2, BLACK);
        self.fonts.text(im, 32, 148, "你", regular(24), BLACK, H::Left, V::Ascender);
        for (i, line) in self.fonts.lines(&s.user, regular(31), 840, 3).iter().enumerate() {
            self.fonts.text(im, 85, 141 + i as i32 * 43, line, regular(31), BLACK, H::Left, V::Ascender);
        }
        im.line(&[(32, 290), (928, 290)], 1, BLACK);
        self.fonts.text(im, 32, 305, "助手", regular(24), BLACK, H::Left, V::Ascender);
        for (i, line) in self.fonts.lines(&s.reply, regular(29), 810, 4).iter().enumerate() {
            self.fonts.text(im, 110, 300 + i as i32 * 42, line, regular(29), BLACK, H::Left, V::Ascender);
        }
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
        let right = W as i32 - 32;
        strip.fill_rect(Rect::new(0, 0, W as i32, 3), BLACK);
        let y = if part.is_some() { 38 } else { 60 };
        self.fonts.text(&mut strip, 32, y, title, bold(34), BLACK, H::Left, V::Middle);
        self.fonts.text(&mut strip, right, y, value, style, BLACK, H::Right, V::Middle);
        if let Some(part) = part {
            strip.round_rect((32, 76, right, 101), 6, 3, BLACK);
            let filled = ((right - 32 - 6) as f64 * part.clamp(0.0, 1.0)).round() as i32;
            if filled > 0 {
                strip.fill_rect(Rect::new(35, 79, 35 + filled, 99), BLACK);
            }
        }
        strip.threshold(None);
        im.paste(&strip, 0, VOLUME_Y);
    }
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

/// A picture at half its size.
fn half(im: &Gray) -> Gray {
    let mut out = Gray::new(im.w / 2, im.h / 2, WHITE);
    for y in 0..out.h {
        for x in 0..out.w {
            let at = |dx: usize, dy: usize| im.px[(y * 2 + dy) * im.w + x * 2 + dx] as u32;
            // Rather dark than broken: thin strokes must survive.
            let mean = (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4;
            out.px[y * out.w + x] = if mean < 160 { BLACK } else { WHITE };
        }
    }
    out
}

fn icon(sky: Sky, night: bool) -> Gray {
    let mut im = Gray::new(300, 200, WHITE);
    let sun = |im: &mut Gray, cx: i32, cy: i32, r: i32, from: f32, to: f32, stroke: i32| {
        im.ring(cx, cy, r, stroke, BLACK);
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let at = |d: f32| (cx + (a.cos() * d).round() as i32, cy + (a.sin() * d).round() as i32);
            im.line(&[at(from), at(to)], stroke, BLACK);
        }
    };
    let moon = |im: &mut Gray, cx: i32, cy: i32, r: i32| {
        im.disc(cx, cy, r, BLACK);
        im.disc(cx + (r as f32 * 0.63).round() as i32, cy - (r as f32 * 0.32).round() as i32, r, WHITE);
    };
    let cloud = |im: &mut Gray, left: i32, top: i32, width: i32| {
        let s = width as f32 / 224.0;
        // The white body is the same shape drawn six pixels smaller.
        for (inset, value) in [(0.0, BLACK), (6.0, WHITE)] {
            for (x0, y0, x1, y1) in [(1.0, 45.0, 89.0, 123.0), (49.0, 2.0, 164.0, 115.0), (138.0, 39.0, 223.0, 122.0)] {
                let (cx, cy) = ((x0 + x1) / 2.0 * s + left as f32, (y0 + y1) / 2.0 * s + top as f32);
                let mut path = Path::default();
                path.ellipse(cx, cy, (x1 - x0) / 2.0 * s - inset, (y1 - y0) / 2.0 * s - inset, false);
                im.fill(&path, value);
            }
            let (l, t) = (left as f32, top as f32);
            let mut path = Path::default();
            path.round_rect(
                3.0 * s + l + inset,
                64.0 * s + t + inset,
                221.0 * s + l - inset,
                124.0 * s + t - inset,
                32.0 * s - inset,
                false,
            );
            im.fill(&path, value);
        }
    };
    let rain = |im: &mut Gray, xs: &[i32]| {
        for x in xs {
            im.line(&[(x + 9, 154), (x - 5, 188)], 8, BLACK);
        }
    };
    let flake = |im: &mut Gray, x: i32, y: i32| {
        for i in 0..3 {
            let a = i as f32 * std::f32::consts::FRAC_PI_3;
            let (dx, dy) = ((a.cos() * 13.0).round() as i32, (a.sin() * 13.0).round() as i32);
            im.line(&[(x - dx, y - dy), (x + dx, y + dy)], 5, BLACK);
        }
    };
    let star = [(226, 31), (231, 47), (248, 51), (231, 56), (226, 73), (221, 56), (205, 51), (221, 47)];
    match sky {
        Sky::Clear if night => {
            moon(&mut im, 141, 101, 76);
            im.polygon(&star, BLACK);
            im.disc(247, 107, 4, BLACK);
        }
        Sky::Clear => sun(&mut im, 150, 99, 52, 65.0, 91.0, 8),
        Sky::Clouds => cloud(&mut im, 26, 30, 248),
        Sky::Overcast => {
            cloud(&mut im, 95, 16, 166);
            cloud(&mut im, 28, 56, 225);
        }
        Sky::Partly | Sky::Showers => {
            if night {
                moon(&mut im, 213, 51, 41);
            } else {
                sun(&mut im, 213, 62, 28, 36.0, 50.0, 6);
            }
            cloud(&mut im, 30, if sky == Sky::Partly { 55 } else { 39 }, 213);
            if sky == Sky::Showers {
                rain(&mut im, &[94, 144, 194]);
            }
        }
        Sky::Fog => {
            cloud(&mut im, 48, 4, 204);
            for (left, right, y) in [(46, 254, 141), (62, 238, 161), (80, 220, 181)] {
                im.line(&[(left, y), (right, y)], 7, BLACK);
            }
        }
        Sky::Unknown => {}
        _ => {
            cloud(&mut im, 25, 14, 250);
            match sky {
                Sky::Thunder => {
                    let bolt = [(154, 136), (125, 170), (149, 170), (140, 198), (180, 156), (157, 156), (171, 136)];
                    im.polygon(&bolt, BLACK);
                    rain(&mut im, &[78, 222]);
                }
                Sky::Snow => [83, 150, 217].iter().for_each(|x| flake(&mut im, *x, 174)),
                Sky::Sleet => {
                    flake(&mut im, 150, 174);
                    rain(&mut im, &[83, 217]);
                }
                Sky::HeavyRain => rain(&mut im, &[72, 112, 152, 192, 232]),
                _ => rain(&mut im, &[91, 150, 209]),
            }
        }
    }
    im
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
