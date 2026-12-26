//! The pages for a small panel with three keys, 400×300.
//!
//! Shades take this panel three times as long as black and white, so there are
//! none, and covers are made of dots. The bottom line tells what the keys do.

use super::canvas::{Gray, Rect};
use super::pages::{Renderer, notes_in, number, percent};
use super::scene::{
    Assets, Card, Clock, ClockPage, Forecast, Frame, Home, List, Month, Music, Quote, Scene, Talk, Weather, window,
};
use super::text::{H, Style, V, bold, digits, regular};

pub const W: usize = 400;
pub const H_PX: usize = 300;
/// The cover beside a song.
pub const MUSIC_COVER: Rect = Rect::new(10, 45, 146, 181);
/// Edges of the content, both included.
const LEFT: i32 = 10;
const RIGHT: i32 = 389;
const WIDTH: i32 = RIGHT - LEFT + 1;
const MIDDLE: i32 = 200;
/// Sources that are shown side by side above the songs.
const TABS: usize = 5;
pub const LIST_ROWS: usize = 4;
/// Between the header and the line about the keys.
const TOP: i32 = 42;
const BOTTOM: i32 = 274;

const BLACK: u8 = 0;
const WHITE: u8 = 255;

/// The cards of the start page, one below the other. The third and the fourth
/// share a line.
pub fn home_cards(count: usize) -> Vec<Rect> {
    const GAP: i32 = 5;
    let lines = count.clamp(1, 3) as i32;
    let height = (BOTTOM - TOP - GAP * (lines - 1)) / lines;
    let line = |i: i32| Rect::new(LEFT, TOP + i * (height + GAP), RIGHT + 1, TOP + i * (height + GAP) + height);
    let mut cards: Vec<Rect> = (0..lines).map(line).collect();
    if count > 3 {
        let last = cards[2];
        cards[2].x1 = MIDDLE - 3;
        cards.push(Rect::new(MIDDLE + 3, last.y0, last.x1, last.y1));
    }
    cards
}

/// Where a card shows an album cover.
pub fn card_cover(card: Rect) -> Rect {
    let size = (card.height() - 14).min(130);
    let top = (card.y0 + card.y1 - size) / 2;
    Rect::new(card.x0 + 9, top, card.x0 + 9 + size, top + size)
}

fn round(value: Option<f64>) -> String {
    number(value.map(f64::round), 0, "°")
}

impl Renderer {
    pub(super) fn draw_note(&mut self, frame: &Frame) -> Gray {
        let mut im = Gray::new(W, H_PX, WHITE);
        let mut picture = None;
        match &frame.scene {
            Scene::Home(s) => picture = self.note_home(&mut im, frame.clock, s, frame.battery),
            Scene::More(s) => self.note_more(&mut im, frame.clock, s),
            Scene::Calendar(s) => self.note_calendar(&mut im, frame.clock, s),
            Scene::Clock(s) => self.note_clock(&mut im, frame.clock, s),
            Scene::Weather(s) => self.note_weather(&mut im, frame.clock, s),
            Scene::Forecast(s) => self.note_forecast(&mut im, frame.clock, s),
            Scene::Assets(s) => self.note_assets(&mut im, frame.clock, s),
            Scene::Music(s) => picture = self.note_music(&mut im, frame.clock, s),
            Scene::List(s) => self.note_list(&mut im, frame.clock, s),
            Scene::Talk(s) => self.note_talk(&mut im, frame.clock, s),
        }
        im.threshold(picture);
        if let Some(area) = picture {
            im.dither(area);
            im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 0, 1, BLACK);
        }
        if let Some(volume) = frame.volume {
            let (value, part) = if volume.muted {
                ("静音".to_string(), 0.0)
            } else {
                (format!("{}%", volume.percent), volume.percent as f64 / 100.0)
            };
            self.note_strip(&mut im, "音量", &value, Some(part));
        } else if let Some(jump) = frame.jump {
            let clock = |seconds: f64| format!("{}:{:02}", seconds as u32 / 60, seconds as u32 % 60);
            if jump.problem.is_empty() {
                let value = format!("{} / {}", clock(jump.position), clock(jump.duration));
                let title = if jump.forward { "快进" } else { "后退" };
                self.note_strip(&mut im, title, &value, Some(jump.position / jump.duration.max(1.0)));
            } else {
                self.note_strip(&mut im, jump.problem, "", None);
            }
        }
        im
    }

    /// `side` stands at the right end.
    fn note_header(&mut self, im: &mut Gray, clock: Clock, title: &str, back: bool, side: &str) {
        let left = if back { 26 } else { LEFT };
        if back {
            im.line(&[(18, 10), (11, 17), (18, 24)], 2, BLACK);
        }
        let (title, style) = self.fonts.fitted(title, bold(20), 150 - left, 14);
        self.fonts.text(im, left, 18, &title, style, BLACK, H::Left, V::Middle);
        let time = format!("{:02}:{:02}", clock.hour, clock.minute);
        self.fonts.text(im, MIDDLE, 18, &time, digits(28), BLACK, H::Middle, V::Middle);
        let (side, style) = self.fonts.fitted(side, regular(15), 138, 13);
        self.fonts.text(im, RIGHT, 18, &side, style, BLACK, H::Right, V::Middle);
        im.line(&[(LEFT, 36), (RIGHT, 36)], 2, BLACK);
    }

    /// Keys and what they do here. Returns where the last one ends.
    fn note_keys(&mut self, im: &mut Gray, keys: &[(&str, &str)]) -> i32 {
        im.line(&[(LEFT, BOTTOM + 2), (RIGHT, BOTTOM + 2)], 1, BLACK);
        let mut x = LEFT;
        for (key, meaning) in keys {
            let width = self.fonts.width(key, regular(15));
            im.round_rect((x, 280, x + width + 7, 298), 4, 0, BLACK);
            self.fonts.text(im, x + 4, 289, key, regular(15), WHITE, H::Left, V::Middle);
            x += width + 12;
            self.fonts.text(im, x, 289, meaning, regular(15), BLACK, H::Left, V::Middle);
            x += self.fonts.width(meaning, regular(15)) + 12;
        }
        x
    }

    fn note_battery(&mut self, im: &mut Gray, level: u8) {
        // What stands beside it must not move with every number.
        let left = RIGHT - self.fonts.width("100%", digits(16));
        self.fonts.text(im, RIGHT, 18, &format!("{level}%"), digits(16), BLACK, H::Right, V::Middle);
        let (x0, x1) = (left - 34, left - 8);
        im.round_rect((x0, 11, x1, 24), 3, 1, BLACK);
        im.fill_rect(Rect::new(x1 + 1, 15, x1 + 3, 21), BLACK);
        let charge = (x1 - x0 - 3) * level.min(100) as i32 / 100;
        im.fill_rect(Rect::new(x0 + 2, 13, x0 + 2 + charge, 23), BLACK);
    }

    fn note_home(&mut self, im: &mut Gray, clock: Clock, s: &Home, battery: Option<u8>) -> Option<Rect> {
        let date = format!("{}月{}日 周{}", clock.month, clock.day, clock.weekday_name());
        self.note_header(im, clock, &date, false, "");
        if let Some(level) = battery {
            self.note_battery(im, level);
        }
        let mut picture = None;
        for (i, (area, card)) in home_cards(s.cards.len()).into_iter().zip(&s.cards).enumerate() {
            let edge = if Some(i) == s.focus { 4 } else { 1 };
            im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 10, edge, BLACK);
            let (left, right, middle) = (area.x0 + 14, area.x1 - 15, (area.y0 + area.y1) / 2);
            if area.width() < 300 {
                self.note_half(im, area, card);
                continue;
            }
            match card {
                Card::Weather(w) => self.weather_card(im, area, w),
                Card::Calendar(month) => self.note_week(im, area, month),
                Card::Fact { name, value, .. } => {
                    let (name, style) = self.fonts.fitted(name, bold(23), 150, 15);
                    self.fonts.text(im, left, middle, &name, style, BLACK, H::Left, V::Middle);
                    let room = right - left - self.fonts.width(&name, style) - 14;
                    let (value, style) = self.fonts.fitted(value, bold(36), room, 17);
                    self.fonts.text(im, right, middle, &value, style, BLACK, H::Right, V::Middle);
                }
                // Behind more than three cards, so always half a line.
                Card::More(_) => self.note_half(im, area, card),
                Card::Assets(rows) if rows.is_empty() => {
                    self.fonts.text(im, left, middle, "还没有行情", regular(19), BLACK, H::Left, V::Middle);
                }
                Card::Assets(rows) => {
                    let fit = ((area.height() - 6) / 33).min(rows.len() as i32);
                    let height = (area.height() - 6) / fit;
                    let place = right - self.change_width(&rows[..fit as usize], digits(18)) - 12;
                    for (i, (name, price, change)) in rows.iter().take(fit as usize).enumerate() {
                        let y = area.y0 + 3 + height / 2 + i as i32 * height;
                        let change = percent(*change);
                        self.fonts.text(im, right, y, &change, digits(18), BLACK, H::Right, V::Middle);
                        let (price, style) = self.fonts.fitted(price, digits(22), 120, 15);
                        self.fonts.text(im, place, y, &price, style, BLACK, H::Right, V::Middle);
                        let space = place - self.fonts.width(&price, style) - 8 - left;
                        let (name, style) = self.fonts.fitted(name, regular(19), space, 15);
                        self.fonts.text(im, left, y, &name, style, BLACK, H::Left, V::Middle);
                    }
                }
                Card::Music { title, artist, status, cover, .. } => {
                    let frame = card_cover(area);
                    if let Some(cover) = &cover.0 {
                        im.paste(cover, frame.x0, frame.y0);
                        picture = Some(frame);
                    } else {
                        let (x, r) = ((frame.x0 + frame.x1) / 2, frame.width() / 2);
                        for (r, width) in [(r - 2, 2), (r * 2 / 3, 1), (r / 4, 3)] {
                            im.ring(x, middle, r, width, BLACK);
                        }
                    }
                    let left = frame.x1 + 14;
                    let (title, style) = self.fonts.fitted(title, bold(24), right - left, 17);
                    let below = [artist.as_str(), status.as_str()].into_iter().filter(|t| !t.is_empty());
                    let below = self.fonts.fit(&below.collect::<Vec<_>>().join(" · "), regular(17), right - left);
                    let y = if below.is_empty() { middle } else { middle - 14 };
                    self.fonts.text(im, left, y, &title, style, BLACK, H::Left, V::Middle);
                    self.fonts.text(im, left, middle + 16, &below, regular(17), BLACK, H::Left, V::Middle);
                }
            }
        }
        self.note_keys(im, &[("上下", "选择"), ("确认", "打开"), ("按住确认", "说话")]);
        picture
    }

    /// A card in half a line.
    fn note_half(&mut self, im: &mut Gray, area: Rect, card: &Card) {
        let (left, right, middle) = (area.x0 + 12, area.x1 - 13, (area.y0 + area.y1) / 2);
        match card {
            Card::Calendar(month) => self.note_week(im, area, month),
            Card::Music { title, artist, status, .. } => {
                let below = if artist.is_empty() { status } else { artist };
                self.beside_sign(im, area, sign_of(card), title, below);
            }
            Card::More(names) => self.beside_sign(im, area, sign_of(card), "更多", &format!("{} 项", names.len())),
            Card::Fact { name, value, .. } => {
                let (name, style) = self.fonts.fitted(name, regular(17), right - left, 13);
                self.fonts.text(im, left, middle - 17, &name, style, BLACK, H::Left, V::Middle);
                let (value, style) = self.fonts.fitted(value, bold(28), right - left, 14);
                self.fonts.text(im, left, middle + 13, &value, style, BLACK, H::Left, V::Middle);
            }
            Card::Weather(w) => {
                let icon = self.icon(w.sky, w.night, 4);
                im.paste(&icon, area.x0 + 5, middle - 25);
                self.fonts.text(im, right, middle - 13, &round(w.temp), digits(32), BLACK, H::Right, V::Middle);
                let (label, style) = self.fonts.fitted(&format!("{} {}", w.city, w.label), bold(17), 88, 12);
                self.fonts.text(im, right, middle + 19, &label, style, BLACK, H::Right, V::Middle);
            }
            Card::Assets(rows) => {
                let Some((name, price, change)) = rows.first() else {
                    self.fonts.text(im, left, middle, "还没有行情", regular(17), BLACK, H::Left, V::Middle);
                    return;
                };
                let change = percent(*change);
                self.fonts.text(im, right, middle - 16, &change, digits(15), BLACK, H::Right, V::Middle);
                let room = right - left - self.fonts.width(&change, digits(15)) - 6;
                let (name, style) = self.fonts.fitted(name, regular(17), room, 13);
                self.fonts.text(im, left, middle - 16, &name, style, BLACK, H::Left, V::Middle);
                let (price, style) = self.fonts.fitted(price, digits(25), right - left, 15);
                self.fonts.text(im, left, middle + 14, &price, style, BLACK, H::Left, V::Middle);
            }
        }
    }

    /// A round sign, and two lines beside it.
    fn beside_sign(&mut self, im: &mut Gray, area: Rect, sign: Sign, title: &str, below: &str) {
        let y = (area.y0 + area.y1) / 2;
        draw_sign(im, sign, (area.x0 + 32, y), 20, BLACK, WHITE);
        let (left, room) = (area.x0 + 61, area.width() - 61 - 10);
        let (title, style) = self.fonts.fitted(title, bold(20), room, 15);
        let first = if below.is_empty() { y } else { y - 11 };
        self.fonts.text(im, left, first, &title, style, BLACK, H::Left, V::Middle);
        let (below, style) = self.fonts.fitted(below, regular(15), room, 13);
        self.fonts.text(im, left, y + 15, &below, style, BLACK, H::Left, V::Middle);
    }

    /// The days of this week.
    fn note_week(&mut self, im: &mut Gray, area: Rect, month: &Month) {
        let column = (area.width() - 12) / 7;
        let (names, figures) = if column > 40 { (18, 23) } else { (15, 15) };
        let (y, half) = ((area.y0 + area.y1) / 2, (column / 2 - 1).min(20));
        for (i, (name, day)) in ["一", "二", "三", "四", "五", "六", "日"].iter().zip(month.week).enumerate() {
            let x = area.x0 + 6 + column / 2 + i as i32 * column;
            self.fonts.text(im, x, y - 17, name, regular(names), BLACK, H::Middle, V::Middle);
            let today = day == month.today;
            if today {
                im.round_rect((x - half, y + 1, x + half - 1, y + 27), 5, 0, BLACK);
            }
            let ink = if today { WHITE } else { BLACK };
            self.fonts.text(im, x, y + 14, &day.to_string(), digits(figures), ink, H::Middle, V::Middle);
        }
    }

    /// The other cards, one in every line.
    fn note_more(&mut self, im: &mut Gray, clock: Clock, s: &Home) {
        self.note_header(im, clock, "更多", true, &format!("{} 项", s.cards.len()));
        let height = if s.cards.len() > 4 { 46 } else { 58 };
        for (i, card) in s.cards.iter().take(5).enumerate() {
            let y = TOP + i as i32 * height;
            let chosen = s.focus == Some(i);
            if chosen {
                im.round_rect((LEFT, y, RIGHT, y + height - 3), 8, 0, BLACK);
            } else if i > 0 && s.focus != Some(i - 1) {
                im.line(&[(LEFT, y - 2), (RIGHT, y - 2)], 1, BLACK);
            }
            let (ink, paper) = if chosen { (WHITE, BLACK) } else { (BLACK, WHITE) };
            let middle = y + height / 2 - 1;
            draw_sign(im, sign_of(card), (LEFT + 28, middle), 18, ink, paper);
            let (name, value) = in_words(clock, card);
            let (name, style) = self.fonts.fitted(&name, bold(21), 150, 14);
            self.fonts.text(im, LEFT + 58, middle, &name, style, ink, H::Left, V::Middle);
            let room = RIGHT - 12 - LEFT - 58 - self.fonts.width(&name, style) - 14;
            let (value, style) = self.fonts.fitted(&value, regular(19), room, 14);
            self.fonts.text(im, RIGHT - 12, middle, &value, style, ink, H::Right, V::Middle);
        }
        self.note_keys(im, &[("上下", "选择"), ("确认", "打开"), ("长按上", "返回")]);
    }

    fn note_calendar(&mut self, im: &mut Gray, clock: Clock, s: &Month) {
        self.note_header(im, clock, &format!("{}年{}月", s.year, s.month), true, "");
        self.days(im, Rect::new(LEFT, TOP - 2, RIGHT, BOTTOM), s);
        let back: &[_] = if s.today == 0 { &[("确认", "回到今天")] } else { &[] };
        self.note_keys(im, &[&[("上下", "换月")], back, &[("长按上", "返回")]].concat());
    }

    fn weather_card(&mut self, im: &mut Gray, area: Rect, w: &Weather) {
        let (right, middle) = (area.x1 - 15, (area.y0 + area.y1) / 2);
        let range = format!("{} / {}", round(w.low), round(w.high));
        if area.height() > 200 {
            // The only card.
            let icon = self.icon(w.sky, w.night, 2);
            im.paste(&icon, 30, 62);
            self.fonts.text(im, 283, 114, &round(w.temp), digits(88), BLACK, H::Middle, V::Middle);
            let (city, style) = self.fonts.fitted(&format!("{} {}", w.city, w.label), bold(30), WIDTH - 40, 18);
            self.fonts.text(im, MIDDLE, 196, &city, style, BLACK, H::Middle, V::Middle);
            self.fonts.text(im, MIDDLE, 239, &range, digits(27), BLACK, H::Middle, V::Middle);
            return;
        }
        let part = if area.height() < 100 { 4 } else { 3 };
        let icon = self.icon(w.sky, w.night, part);
        im.paste(&icon, area.x0 + 8, middle - icon.h as i32 / 2);
        let x = area.x0 + 14 + icon.w as i32;
        let style = digits(if part == 4 { 52 } else { 68 });
        let temp = round(w.temp);
        self.fonts.text(im, x, middle, &temp, style, BLACK, H::Left, V::Middle);
        let left = x + self.fonts.width(&temp, style) + 12;
        let (city, style) = self.fonts.fitted(&format!("{} {}", w.city, w.label), bold(21), right - left, 15);
        self.fonts.text(im, right, middle - 15, &city, style, BLACK, H::Right, V::Middle);
        self.fonts.text(im, right, middle + 15, &range, digits(20), BLACK, H::Right, V::Middle);
    }

    fn note_clock(&mut self, im: &mut Gray, clock: Clock, s: &ClockPage) {
        let time = format!("{:02}:{:02}", clock.hour, clock.minute);
        self.fonts.text(im, MIDDLE, 98, &time, digits(122), BLACK, H::Middle, V::Middle);
        let date = format!("{} 月 {} 日  星期{}", clock.month, clock.day, clock.weekday_name());
        self.fonts.text(im, MIDDLE, 202, &date, bold(27), BLACK, H::Middle, V::Middle);
        im.line(&[(LEFT, 228), (RIGHT, 228)], 1, BLACK);
        let mut y = if s.weather.is_some() && !s.music.is_empty() { 247 } else { 262 };
        if let Some(w) = &s.weather {
            let text = format!("{} {} {}  ({} / {})", w.city, w.label, round(w.temp), round(w.low), round(w.high));
            let (text, style) = self.fonts.fitted(&text, regular(20), WIDTH, 15);
            self.fonts.text(im, MIDDLE, y, &text, style, BLACK, H::Middle, V::Middle);
            y += 31;
        }
        if !s.music.is_empty() {
            let (text, style) = self.fonts.fitted(&s.music, regular(19), WIDTH - 24, 15);
            let x = MIDDLE - (self.fonts.width(&text, style) - 24) / 2;
            im.disc(x - 19, y + 5, 4, BLACK);
            im.line(&[(x - 15, y + 5), (x - 15, y - 9), (x - 9, y - 6)], 2, BLACK);
            self.fonts.text(im, x, y, &text, style, BLACK, H::Left, V::Middle);
        }
    }

    fn note_weather(&mut self, im: &mut Gray, clock: Clock, s: &Weather) {
        self.note_header(im, clock, &s.city, true, &s.status);
        let (temp, style) = self.fonts.fitted(&round(s.temp), digits(124), 200, 60);
        self.fonts.text(im, LEFT - 2, 105, &temp, style, BLACK, H::Left, V::Middle);
        let range = format!("最高 {}  最低 {}", round(s.high), round(s.low));
        let (range, style) = self.fonts.fitted(&range, bold(19), 200, 14);
        self.fonts.text(im, LEFT + 2, 181, &range, style, BLACK, H::Left, V::Middle);
        let icon = self.icon(s.sky, s.night, 2);
        im.paste(&icon, 225, 50);
        let (label, style) = self.fonts.fitted(&s.label, bold(27), 165, 16);
        self.fonts.text(im, 303, 178, &label, style, BLACK, H::Middle, V::Middle);
        im.line(&[(LEFT, 204), (RIGHT, 204)], 1, BLACK);
        let details = [
            ("体感", number(s.feels, 1, "°C")),
            ("湿度", number(s.humidity, 0, "%")),
            ("风速", number(s.wind, 1, " km/h")),
        ];
        for (i, (name, value)) in details.iter().enumerate() {
            let x = LEFT + WIDTH * (i as i32 * 2 + 1) / 6;
            let (value, style) = self.fonts.fitted(value, bold(22), 116, 15);
            self.fonts.text(im, x, 226, &value, style, BLACK, H::Middle, V::Middle);
            self.fonts.text(im, x, 254, name, regular(16), BLACK, H::Middle, V::Middle);
        }
        for i in 1..3 {
            im.line(&[(LEFT + WIDTH * i / 3, 214), (LEFT + WIDTH * i / 3, 264)], 1, BLACK);
        }
        let cities: &[_] = if s.beside.is_some() { &[("上下", "换城市")] } else { &[] };
        self.note_keys(im, &[cities, &[("确认", "未来几天"), ("长按上", "返回")]].concat());
    }

    fn note_forecast(&mut self, im: &mut Gray, clock: Clock, s: &Forecast) {
        self.note_header(im, clock, &s.city, true, "未来几天");
        if s.days.is_empty() {
            self.fonts.text(im, MIDDLE, 155, "还没有天气预报", regular(20), BLACK, H::Middle, V::Middle);
        }
        for (i, day) in s.days.iter().take(5).enumerate() {
            let y = 62 + i as i32 * 47;
            if i > 0 {
                im.line(&[(LEFT, y - 24), (RIGHT, y - 24)], 1, BLACK);
            }
            self.fonts.text(im, LEFT + 2, y - 9, &day.name, bold(19), BLACK, H::Left, V::Middle);
            self.fonts.text(im, LEFT + 2, y + 12, &day.date, digits(15), BLACK, H::Left, V::Middle);
            let icon = self.icon(day.sky, false, 5);
            im.paste(&icon, 66, y - 20);
            let (label, style) = self.fonts.fitted(&day.label, regular(19), 82, 14);
            self.fonts.text(im, 134, y, &label, style, BLACK, H::Left, V::Middle);
            // A drop, and how likely it is.
            im.disc(226, y + 3, 4, BLACK);
            im.polygon(&[(226, y - 7), (222, y + 1), (230, y + 1)], BLACK);
            self.fonts.text(im, 235, y, &number(day.rain, 0, "%"), regular(15), BLACK, H::Left, V::Middle);
            self.fonts.text(im, 337, y, &round(day.high), digits(22), BLACK, H::Right, V::Middle);
            self.fonts.text(im, RIGHT, y, &round(day.low), digits(19), BLACK, H::Right, V::Middle);
        }
        let cities: &[_] = if s.beside.is_some() { &[("上下", "换城市")] } else { &[] };
        self.note_keys(im, &[cities, &[("确认", "现在"), ("长按上", "返回")]].concat());
    }

    fn note_assets(&mut self, im: &mut Gray, clock: Clock, s: &Assets) {
        let q: &Quote = match s {
            Assets::Empty(message) => {
                self.note_header(im, clock, "行情", true, "");
                self.note_message(im, message, TOP + 20);
                self.note_keys(im, &[("长按上", "返回")]);
                return;
            }
            Assets::Quote(q) => q,
        };
        self.note_header(im, clock, "行情", true, &format!("{} / {}", q.position.0, q.position.1));
        let unit = self.fonts.fit(&q.unit, regular(15), 120);
        let taken = self.fonts.width(&unit, regular(15));
        self.fonts.text(im, RIGHT, 58, &unit, regular(15), BLACK, H::Right, V::Middle);
        let (name, style) = self.fonts.fitted(&q.name, bold(23), WIDTH - taken - 12, 16);
        self.fonts.text(im, LEFT, 58, &name, style, BLACK, H::Left, V::Middle);
        let (price, style) = self.fonts.fitted(&number(q.price, 4, ""), digits(52), 258, 24);
        self.fonts.text(im, LEFT, 100, &price, style, BLACK, H::Left, V::Middle);
        let change = percent(q.change);
        im.round_rect((283, 82, RIGHT, 117), 17, 0, BLACK);
        self.fonts.text(im, 336, 100, &change, digits(22), WHITE, H::Middle, V::Middle);
        let area = Rect::new(LEFT, 128, RIGHT + 1, BOTTOM - 4);
        im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 8, 1, BLACK);
        let title = q.chart.title();
        self.fonts.text(im, area.x0 + 9, 139, title, regular(14), BLACK, H::Left, V::Middle);
        if q.chart.stale {
            self.fonts.text(im, area.x1 - 10, 139, "上次走势", regular(14), BLACK, H::Right, V::Middle);
        }
        let place = Rect::new(area.x0 + 10, 155, area.x1 - 10, 243);
        match (&q.chart.window, q.chart.curves(place)) {
            (Some(window), Some(curves)) => {
                for line in curves {
                    match line[..] {
                        [(x, y)] => im.disc(x, y, 1, BLACK),
                        _ => im.line(&line, 2, BLACK),
                    }
                }
                self.fonts.text(im, area.x0 + 9, 258, &window.labels.0, regular(14), BLACK, H::Left, V::Middle);
                self.fonts.text(im, area.x1 - 10, 258, &window.labels.1, regular(14), BLACK, H::Right, V::Middle);
            }
            _ => self.fonts.text(im, MIDDLE, 200, "暂无走势", regular(18), BLACK, H::Middle, V::Middle),
        }
        let turn: &[_] = if q.position.1 > 1 { &[("上下", "切换")] } else { &[] };
        let end = self.note_keys(im, &[turn, &[("长按上", "返回")]].concat());
        let stamp = self.fonts.fit(&q.stamp, regular(13), RIGHT - end);
        self.fonts.text(im, RIGHT, 289, &stamp, regular(13), BLACK, H::Right, V::Middle);
    }

    fn note_music(&mut self, im: &mut Gray, clock: Clock, s: &Music) -> Option<Rect> {
        self.note_header(im, clock, "音乐", true, &s.status);
        let mut picture = None;
        let area = MUSIC_COVER;
        if let Some(cover) = &s.cover.0 {
            im.paste(cover, area.x0, area.y0);
            picture = Some(area);
        } else {
            im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 8, 0, BLACK);
            let (x, y) = ((area.x0 + area.x1) / 2, (area.y0 + area.y1) / 2);
            for r in [52, 42, 32] {
                im.ring(x, y, r, 1, WHITE);
            }
            im.disc(x, y, 15, WHITE);
            im.disc(x, y, 3, BLACK);
        }
        let left = area.x1 + 16;
        let width = RIGHT - left + 1;
        let title = if s.title.is_empty() { "未播放" } else { &s.title };
        let (lines, style) = self.note_title(title, width);
        let artist = if s.artist.is_empty() { "未知歌手" } else { &s.artist };
        let (artist, below) = self.fonts.fitted(artist, regular(21), width, 15);
        let step = style.size as i32 + 6;
        let mut y = 113 - (lines.len() as i32 * step + 34) / 2 + step / 2;
        for line in &lines {
            self.fonts.text(im, left, y, line, style, BLACK, H::Left, V::Middle);
            y += step;
        }
        self.fonts.text(im, left, y - step / 2 + 21, &artist, below, BLACK, H::Left, V::Middle);
        let lines = if s.error.is_empty() {
            s.lines.iter().map(|(line, _)| line.clone()).collect()
        } else {
            self.fonts.lines(&s.error, regular(18), WIDTH, 3)
        };
        for (i, line) in lines.iter().take(3).enumerate() {
            let (line, style) = self.fonts.fitted(line, regular(20), WIDTH, 14);
            let y = 231 + (i as i32 * 2 + 1 - lines.len().min(3) as i32) * 14;
            self.fonts.text(im, MIDDLE, y, &line, style, BLACK, H::Middle, V::Middle);
        }
        let toggle = if s.playing { "暂停" } else { "播放" };
        self.note_keys(im, &[("上下", "音量"), ("确认", toggle), ("长按上", "返回"), ("长按下", "歌单")]);
        picture
    }

    /// The largest title that fits on one line, or on two.
    fn note_title(&mut self, title: &str, width: i32) -> (Vec<String>, Style) {
        for size in (22..=34).rev().step_by(2) {
            let lines = self.fonts.lines(title, bold(size), width, 9);
            if lines.len() == 1 || (lines.len() == 2 && size <= 26) {
                return (lines, bold(size));
            }
        }
        let mut lines = self.fonts.lines(title, bold(22), width, 3);
        if lines.len() > 2 {
            lines.truncate(2);
            let last = lines[1].clone() + "……";
            lines[1] = self.fonts.fit(&last, bold(22), width);
        }
        (lines, bold(22))
    }

    fn note_list(&mut self, im: &mut Gray, clock: Clock, s: &List) {
        let place = if s.place.1 > 0 { format!("{} / {}", s.place.0, s.place.1) } else { String::new() };
        self.note_header(im, clock, "歌单", true, &place);
        // Only some fit side by side. The chosen one is always among them, and
        // arrows tell that there are more.
        let count = s.tabs.len();
        let shown = count.min(TABS);
        let first = window(s.tab, count, shown);
        let room = (WIDTH - 2 * 16) / shown.max(1) as i32;
        for (i, name) in s.tabs.iter().enumerate().skip(first).take(shown) {
            let x = LEFT + 16 + (i - first) as i32 * room;
            let chosen = i == s.tab;
            if chosen {
                im.round_rect((x + 2, 40, x + room - 3, 62), 7, 0, BLACK);
            }
            let style = if chosen { bold(18) } else { regular(18) };
            let (name, style) = self.fonts.fitted(name, style, room - 8, 13);
            let color = if chosen { WHITE } else { BLACK };
            self.fonts.text(im, x + room / 2, 52, &name, style, color, H::Middle, V::Middle);
        }
        for (there, x, turn) in [(first > 0, LEFT + 4, -1), (first + shown < count, RIGHT - 4, 1)] {
            if there {
                im.line(&[(x - 3 * turn, 45), (x + 3 * turn, 51), (x - 3 * turn, 57)], 2, BLACK);
            }
        }
        if s.rows.is_empty() {
            self.note_message(im, &s.message, 84);
            let next: &[_] = if count > 1 { &[("长按下", "音源")] } else { &[] };
            self.note_keys(im, &[&[("长按上", "返回")], next].concat());
            return;
        }
        for (i, (title, artist)) in s.rows.iter().enumerate() {
            let y = 66 + i as i32 * 52;
            let selected = i == s.selected;
            if selected {
                im.round_rect((LEFT, y, RIGHT, y + 50), 8, 0, BLACK);
            } else if i > 0 && i != s.selected + 1 {
                im.line(&[(LEFT, y - 1), (RIGHT, y - 1)], 1, BLACK);
            }
            let color = if selected { WHITE } else { BLACK };
            let (title, style) = self.fonts.fitted(title, bold(21), WIDTH - 20, 15);
            self.fonts.text(im, LEFT + 10, y + 16, &title, style, color, H::Left, V::Middle);
            let artist = if artist.is_empty() { "未知歌手" } else { artist };
            let artist = self.fonts.fit(artist, regular(15), WIDTH - 20);
            self.fonts.text(im, LEFT + 10, y + 38, &artist, regular(15), color, H::Left, V::Middle);
        }
        if s.message.is_empty() {
            let next: &[_] = if count > 1 { &[("长按下", "音源")] } else { &[] };
            self.note_keys(im, &[&[("上下", "选歌"), ("确认", "播放"), ("长按上", "返回")], next].concat());
            return;
        }
        // What is going on is worth more than the keys.
        let lines = self.fonts.lines(&s.message, regular(16), WIDTH, 3);
        let top = 298 - lines.len() as i32 * 21;
        im.fill_rect(Rect::new(0, top - 4, W as i32, H_PX as i32), WHITE);
        im.line(&[(LEFT, top - 4), (RIGHT, top - 4)], 1, BLACK);
        for (i, line) in lines.iter().enumerate() {
            self.fonts.text(im, LEFT, top + 10 + i as i32 * 21, line, regular(16), BLACK, H::Left, V::Middle);
        }
    }

    fn note_talk(&mut self, im: &mut Gray, clock: Clock, s: &Talk) {
        self.note_header(im, clock, s.title, false, "");
        for (i, line) in self.fonts.lines(&s.user, regular(19), WIDTH, 2).iter().enumerate() {
            self.fonts.text(im, LEFT, 54 + i as i32 * 25, line, regular(19), BLACK, H::Left, V::Middle);
        }
        im.line(&[(LEFT, 95), (RIGHT, 95)], 1, BLACK);
        for (i, line) in self.fonts.lines(&s.reply, regular(21), WIDTH, 6).iter().enumerate() {
            self.fonts.text(im, LEFT, 112 + i as i32 * 28, line, regular(21), BLACK, H::Left, V::Middle);
        }
        self.note_keys(im, &[("确认", "结束对话")]);
    }

    fn note_message(&mut self, im: &mut Gray, text: &str, top: i32) {
        for (i, line) in self.fonts.lines(text, regular(20), WIDTH, 6).iter().enumerate() {
            self.fonts.text(im, LEFT, top + 12 + i as i32 * 30, line, regular(20), BLACK, H::Left, V::Middle);
        }
    }

    /// Covers the lower part, with a bar that is filled in part.
    fn note_strip(&mut self, im: &mut Gray, title: &str, value: &str, part: Option<f64>) {
        const Y: i32 = 243;
        im.fill_rect(Rect::new(0, Y, W as i32, H_PX as i32), WHITE);
        im.line(&[(0, Y), (W as i32, Y)], 2, BLACK);
        let y = if part.is_some() { 260 } else { 271 };
        self.fonts.text(im, LEFT, y, title, bold(20), BLACK, H::Left, V::Middle);
        self.fonts.text(im, RIGHT, y, value, digits(23), BLACK, H::Right, V::Middle);
        if let Some(part) = part {
            im.round_rect((LEFT, 277, RIGHT, 293), 5, 2, BLACK);
            let filled = ((WIDTH - 6) as f64 * part.clamp(0.0, 1.0)).round() as i32;
            im.fill_rect(Rect::new(LEFT + 3, 280, LEFT + 3 + filled, 291), BLACK);
        }
        im.threshold(None);
    }
}

#[derive(Clone, Copy)]
enum Sign {
    Prices,
    Weather,
    Music,
    Calendar,
    Value,
    More,
}

fn sign_of(card: &Card) -> Sign {
    match card {
        Card::Assets(_) => Sign::Prices,
        Card::Weather(_) => Sign::Weather,
        Card::Music { .. } => Sign::Music,
        Card::Calendar(_) => Sign::Calendar,
        Card::Fact { .. } => Sign::Value,
        Card::More(_) => Sign::More,
    }
}

/// The name of a card, and what it says in a few words.
fn in_words(clock: Clock, card: &Card) -> (String, String) {
    match card {
        Card::Assets(rows) => {
            let first = rows.first().map(|(name, price, _)| format!("{name} {price}"));
            ("行情".into(), first.unwrap_or_else(|| "还没有行情".into()))
        }
        Card::Weather(w) => ("天气".into(), format!("{} {} {}", w.city, w.label, round(w.temp))),
        Card::Music { title, .. } => ("音乐".into(), title.clone()),
        Card::Calendar(_) => ("日历".into(), format!("{} 月 {} 日 周{}", clock.month, clock.day, clock.weekday_name())),
        Card::Fact { name, value, .. } => (name.clone(), value.clone()),
        Card::More(names) => ("更多".into(), names.join("、")),
    }
}

/// A sign in a round field.
fn draw_sign(im: &mut Gray, sign: Sign, (cx, cy): (i32, i32), r: i32, field: u8, ink: u8) {
    if let Sign::Music = sign {
        return notes_in(im, cx, cy, r, field, ink);
    }
    im.disc(cx, cy, r, field);
    let at = |x: i32, y: i32| (cx + x * r / 100, cy + y * r / 100);
    let width = (r / 9).max(2);
    match sign {
        Sign::Prices => im.line(&[at(-52, 28), at(-18, -10), at(8, 14), at(50, -34)], width, ink),
        Sign::Weather => {
            im.disc(cx, cy, r * 26 / 100, ink);
            for (x, y) in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
                im.line(&[at(x * 42, y * 42), at(x * 60, y * 60)], width, ink);
            }
            for (x, y) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
                im.line(&[at(x * 31, y * 31), at(x * 43, y * 43)], width, ink);
            }
        }
        Sign::Calendar => {
            let ((x0, y0), (x1, y1)) = (at(-44, -36), at(44, 46));
            im.round_rect((x0, y0, x1, y1), 2, width, ink);
            im.line(&[at(-44, -10), at(44, -10)], width, ink);
            for x in [-22, 22] {
                im.line(&[at(x, -56), at(x, -30)], width, ink);
            }
        }
        Sign::Value => {
            im.ring(cx, cy, r * 58 / 100, width, ink);
            im.line(&[at(0, 0), at(26, -26)], width, ink);
        }
        Sign::More => {
            for (x, y) in [(-42, -42), (8, -42), (-42, 8), (8, 8)] {
                let ((x0, y0), (x1, y1)) = (at(x, y), at(x + 32, y + 32));
                im.round_rect((x0, y0, x1, y1), 1, 0, ink);
            }
        }
        Sign::Music => {}
    }
}
