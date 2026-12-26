//! The start page of the large panel, and the page with the cards that have no
//! room on it. Positions are shared with touch handling in `core`.

use super::canvas::{Gray, Rect};
use super::pages::{BAR, HEAD, LEFT, RIGHT, Renderer, WIDTH, notes, percent, round};
use super::scene::{Card, Clock, Home, Month, Weather};
use super::text::{H, Style, V, bold, digits, regular};

const TOP: i32 = 92;
const BOTTOM: i32 = 526;
const GAP: i32 = 16;
const BLACK: u8 = 0;
const WHITE: u8 = 255;

type Prices = [(String, String, Option<f64>)];

/// So many cards are on the start page; the last one may lead to the others.
pub const PLACES: usize = 4;

/// The cards of the start page. The first one is large, unless there are four.
/// Those stand in two columns, and the left one is wider.
pub fn home_cards(count: usize) -> Vec<Rect> {
    let edge = LEFT + (WIDTH - GAP) * 3 / 5;
    let middle = (TOP + BOTTOM - GAP) / 2;
    let left = |y0, y1| Rect::new(LEFT, y0, edge, y1);
    let right = |y0, y1| Rect::new(edge + GAP, y0, RIGHT, y1);
    match count {
        0 | 1 => vec![Rect::new(LEFT, TOP, RIGHT, BOTTOM)],
        2 => vec![left(TOP, BOTTOM), right(TOP, BOTTOM)],
        3 => vec![left(TOP, BOTTOM), right(TOP, middle), right(middle + GAP, BOTTOM)],
        _ => {
            let low = middle + GAP;
            vec![left(TOP, middle), right(TOP, middle), left(low, BOTTOM), right(low, BOTTOM)]
        }
    }
}

/// The cards that have no room on the start page.
pub fn more_cards(count: usize) -> Vec<Rect> {
    let (width, height) = ((WIDTH - 2 * GAP) / 3, (BOTTOM - TOP - GAP) / 2);
    let cell = |i: i32| {
        let (x, y) = (LEFT + i % 3 * (width + GAP), TOP + i / 3 * (height + GAP));
        Rect::new(x, y, x + width, y + height)
    };
    (0..count.min(6) as i32).map(cell).collect()
}

/// The card an arrow key leads to: the nearest one on that side. `None` if
/// there is none.
pub fn card_towards(cards: &[Rect], from: usize, arrow: &str) -> Option<usize> {
    let here = *cards.get(from)?;
    let away = |c: &Rect| match arrow {
        "left" => here.x0 - c.x1,
        "right" => c.x0 - here.x1,
        "up" => here.y0 - c.y1,
        _ => c.y0 - here.y1,
    };
    let in_line = |c: &Rect| match arrow {
        "left" | "right" => c.y0 < here.y1 && here.y0 < c.y1,
        _ => c.x0 < here.x1 && here.x0 < c.x1,
    };
    let there = cards.iter().enumerate().filter(|(_, c)| in_line(c) && away(c) >= 0);
    there.min_by_key(|(_, c)| away(c)).map(|(i, _)| i)
}

/// Previous song, play or pause, and next song on a large card.
pub fn song_buttons(card: Rect) -> Option<[Rect; 3]> {
    let width = 140;
    let left = (card.x0 + card.x1) / 2 - (3 * width) / 2;
    let button = |i: i32| Rect::new(left + i * width, card.y1 - 124, left + (i + 1) * width, card.y1 - 12);
    (size(card) == Size::Large).then(|| [button(0), button(1), button(2)])
}

#[derive(Clone, Copy, PartialEq)]
enum Size {
    /// With room for details.
    Large,
    /// As high, but narrow.
    Column,
    Wide,
    Small,
}

fn size(area: Rect) -> Size {
    match (area.height() > 300, area.width() > 480) {
        (true, true) => Size::Large,
        (true, false) => Size::Column,
        (false, true) => Size::Wide,
        (false, false) => Size::Small,
    }
}

impl Renderer {
    pub(super) fn home(&mut self, im: &mut Gray, clock: Clock, s: &Home, battery: Option<u8>) {
        let date = format!("{} 月 {} 日  周{}", clock.month, clock.day, clock.weekday_name());
        self.header(im, clock, &date, false, "");
        if let Some(level) = battery {
            self.battery(im, RIGHT - 2, HEAD, level);
        }
        self.cards(im, home_cards(s.cards.len()), s);
    }

    pub(super) fn more(&mut self, im: &mut Gray, clock: Clock, s: &Home) {
        self.header(im, clock, "更多", true, &format!("{} 项", s.cards.len()));
        self.cards(im, more_cards(s.cards.len()), s);
    }

    fn cards(&mut self, im: &mut Gray, places: Vec<Rect>, s: &Home) {
        for (i, (area, card)) in places.into_iter().zip(&s.cards).enumerate() {
            let edge = if Some(i) == s.focus { 7 } else { 2 };
            im.round_rect((area.x0, area.y0, area.x1 - 1, area.y1 - 1), 18, edge, BLACK);
            let size = size(area);
            match card {
                Card::Assets(rows) if rows.is_empty() => {
                    let (x, y) = middle_of(area);
                    self.fonts.text(im, x, y, "还没有行情", regular(30), BLACK, H::Middle, V::Middle);
                }
                Card::Assets(rows) => match size {
                    Size::Large | Size::Wide => self.price_table(im, area, rows),
                    Size::Column => self.price_stack(im, area, rows),
                    Size::Small => self.price_lines(im, area, rows),
                },
                Card::Weather(w) => match size {
                    Size::Large => self.weather_large(im, area, w),
                    Size::Column => self.weather_column(im, area, w),
                    Size::Wide => self.weather_wide(im, area, w),
                    Size::Small => self.weather_small(im, area, w),
                },
                Card::Music { title, artist, status, playing, .. } => match size {
                    Size::Large => self.song_large(im, area, title, artist, *playing),
                    Size::Column => self.song_column(im, area, title, artist, status),
                    Size::Wide => self.song_wide(im, area, title, artist, status),
                    Size::Small => {
                        let below = [artist.as_str(), status.as_str()].into_iter().filter(|t| !t.is_empty());
                        self.centred(im, area, false, title, &below.collect::<Vec<_>>().join(" · "));
                    }
                },
                Card::Calendar(month) => self.month(im, area, month, matches!(size, Size::Large | Size::Column)),
                Card::Fact { name, value, at } => {
                    let at = if matches!(size, Size::Large | Size::Column) { at.as_str() } else { "" };
                    self.fact(im, area, name, value, at);
                }
                Card::More(names) => {
                    let some = names[..names.len().min(2)].join("、");
                    self.centred(im, area, true, "更多", &format!("{some}等 {} 项", names.len()));
                }
            }
        }
    }

    // ------------------------------------------------------------- prices

    /// One price in every line. All names have one size, and so do all prices.
    fn price_table(&mut self, im: &mut Gray, area: Rect, rows: &Prices) {
        let (left, right) = (area.x0 + 28, area.x1 - 29);
        let fit = ((area.height() - 14) / 47).min(6).min(rows.len() as i32);
        let height = ((area.height() - 14) / fit).min(130);
        let rows = &rows[..fit as usize];
        let (mut name_size, mut price_size, change_size) = match height {
            96.. => (36, 44, 30),
            80.. => (34, 41, 28),
            66.. => (32, 37, 27),
            54.. => (30, 34, 26),
            _ => (28, 31, 24),
        };
        let place = right - self.change_width(rows, digits(change_size)) - 18;
        while name_size > 20
            && rows.iter().any(|(name, price, _)| {
                let taken = self.fonts.width(name, regular(name_size)) + self.fonts.width(price, digits(price_size));
                taken + 16 > place - left
            })
        {
            (name_size, price_size) = (name_size - 1, price_size - 1);
        }
        // Few of them stand in the middle.
        let top = (area.y0 + area.y1 - height * fit) / 2;
        for (i, (name, price, change)) in rows.iter().enumerate() {
            let y = top + height / 2 + i as i32 * height;
            if i > 0 {
                im.line(&[(left, y - height / 2), (right, y - height / 2)], 1, BLACK);
            }
            self.fonts.text(im, right, y, &percent(*change), digits(change_size), BLACK, H::Right, V::Middle);
            self.fonts.text(im, place, y, price, digits(price_size), BLACK, H::Right, V::Middle);
            let room = place - self.fonts.width(price, digits(price_size)) - 12 - left;
            let name = self.fonts.fit(name, regular(name_size), room);
            self.fonts.text(im, left, y, &name, regular(name_size), BLACK, H::Left, V::Middle);
        }
    }

    /// Room for the changes of some prices, which is mostly the same.
    pub(super) fn change_width(&mut self, rows: &Prices, style: Style) -> i32 {
        let usual = self.fonts.width("+00.00%", style);
        rows.iter().map(|(_, _, change)| self.fonts.width(&percent(*change), style)).fold(usual, i32::max)
    }

    /// In a high and narrow card the price stands below its name.
    fn price_stack(&mut self, im: &mut Gray, area: Rect, rows: &Prices) {
        let (left, right) = (area.x0 + 26, area.x1 - 27);
        let rows = &rows[..rows.len().min(4)];
        let height = ((area.height() - 14) / rows.len() as i32).min(130);
        let taken = self.fonts.width("+0.00%", digits(25)) + 10;
        let size = self.name_size(rows, 31, |_| right - left - taken);
        let top = (area.y0 + area.y1 - height * rows.len() as i32) / 2;
        for (i, (name, price, change)) in rows.iter().enumerate() {
            let y = top + i as i32 * height;
            if i > 0 {
                im.line(&[(left, y), (right, y)], 1, BLACK);
            }
            let (line, change) = (y + height * 30 / 100, percent(*change));
            self.fonts.text(im, right, line, &change, digits(25), BLACK, H::Right, V::Middle);
            let room = right - left - self.fonts.width(&change, digits(25)) - 8;
            let name = self.fonts.fit(name, regular(size), room);
            self.fonts.text(im, left, line, &name, regular(size), BLACK, H::Left, V::Middle);
            let (price, style) = self.fonts.fitted(price, digits(45), right - left, 18);
            self.fonts.text(im, left - 1, y + height * 72 / 100, &price, style, BLACK, H::Left, V::Middle);
        }
    }

    /// In a small one the change stands below the price, and the name beside
    /// both.
    fn price_lines(&mut self, im: &mut Gray, area: Rect, rows: &Prices) {
        let (left, right) = (area.x0 + 24, area.x1 - 25);
        let rows = &rows[..rows.len().min(3)];
        let height = ((area.height() - 12) / rows.len() as i32).min(90);
        let price_size = if area.width() > 320 { 29 } else { 26 };
        let widths = rows.iter().map(|(_, price, _)| self.fonts.width(price, digits(price_size))).collect::<Vec<_>>();
        let size = self.name_size(rows, 27, |i| right - left - widths[i] - 12);
        let top = (area.y0 + area.y1 - height * rows.len() as i32) / 2;
        for (i, (name, price, change)) in rows.iter().enumerate() {
            let y = top + height / 2 + i as i32 * height;
            if i > 0 {
                im.line(&[(left, y - height / 2), (right, y - height / 2)], 1, BLACK);
            }
            let (price, style) = self.fonts.fitted(price, digits(price_size), (right - left) * 2 / 3, 16);
            self.fonts.text(im, right, y - 12, &price, style, BLACK, H::Right, V::Middle);
            self.fonts.text(im, right, y + 17, &percent(*change), digits(19), BLACK, H::Right, V::Middle);
            let name = self.fonts.fit(name, regular(size), right - left - widths[i] - 12);
            self.fonts.text(im, left, y, &name, regular(size), BLACK, H::Left, V::Middle);
        }
    }

    /// The largest size in which all names fit into the room beside the price.
    fn name_size(&mut self, rows: &Prices, most: u16, room: impl Fn(usize) -> i32) -> u16 {
        let mut fits =
            |size: u16| rows.iter().enumerate().all(|(i, (name, ..))| self.fonts.width(name, regular(size)) <= room(i));
        (19..=most).rev().find(|size| fits(*size)).unwrap_or(19)
    }

    // ------------------------------------------------------------ weather

    /// The city at the left and its weather at the right end of a line.
    fn weather_title(&mut self, im: &mut Gray, area: Rect, w: &Weather, y: i32, most: u16) {
        let (left, right) = (area.x0 + 26, area.x1 - 27);
        let (label, style) = self.fonts.fitted(&w.label, regular(most - 5), (right - left) / 2, 18);
        self.fonts.text(im, right, y, &label, style, BLACK, H::Right, V::Middle);
        let room = right - left - self.fonts.width(&label, style) - 14;
        let (city, style) = self.fonts.fitted(&w.city, bold(most), room, 20);
        self.fonts.text(im, left, y, &city, style, BLACK, H::Left, V::Middle);
    }

    fn weather_large(&mut self, im: &mut Gray, area: Rect, w: &Weather) {
        self.weather_title(im, area, w, area.y0 + 44, 42);
        let (left, right) = (area.x0 + 26, area.x1 - 27);
        let icon = self.icon_as_wide_as(w.sky, w.night, 228);
        im.paste(&icon, left - 4, area.y0 + 92);
        let middle = (left + 224 + right) / 2;
        let (temp, style) = self.fonts.fitted(&round(w.temp), digits(142), right - left - 220, 60);
        self.fonts.text(im, middle, area.y0 + 144, &temp, style, BLACK, H::Middle, V::Middle);
        let range = format!("{} / {}", round(w.low), round(w.high));
        self.fonts.text(im, middle, area.y0 + 232, &range, digits(36), BLACK, H::Middle, V::Middle);
        let top = area.y0 + 272;
        im.line(&[(left, top), (right, top)], 1, BLACK);
        let column = (right - left) / 3;
        for (i, day) in w.coming.iter().take(3).enumerate() {
            let x = left + i as i32 * column;
            if i > 0 {
                im.line(&[(x, top + 14), (x, area.y1 - 18)], 1, BLACK);
            }
            let middle = x + column / 2;
            self.fonts.text(im, middle, top + 30, &day.name, regular(29), BLACK, H::Middle, V::Middle);
            let icon = self.icon_as_wide_as(day.sky, false, 96);
            im.paste(&icon, middle - 48, top + 50);
            let range = format!("{} / {}", round(day.low), round(day.high));
            let (range, style) = self.fonts.fitted(&range, digits(26), column - 12, 16);
            self.fonts.text(im, middle, top + 134, &range, style, BLACK, H::Middle, V::Middle);
        }
    }

    fn weather_column(&mut self, im: &mut Gray, area: Rect, w: &Weather) {
        let (middle, room) = ((area.x0 + area.x1) / 2, area.width() - 44);
        let (city, style) = self.fonts.fitted(&w.city, bold(42), room, 22);
        self.fonts.text(im, middle, area.y0 + 48, &city, style, BLACK, H::Middle, V::Middle);
        let icon = self.icon_as_wide_as(w.sky, w.night, 228);
        im.paste(&icon, middle - 114, area.y0 + 82);
        self.fonts.text(im, middle + 8, area.y0 + 290, &round(w.temp), digits(112), BLACK, H::Middle, V::Middle);
        let (label, style) = self.fonts.fitted(&w.label, bold(36), room, 20);
        self.fonts.text(im, middle, area.y0 + 364, &label, style, BLACK, H::Middle, V::Middle);
        let range = format!("{} / {}", round(w.low), round(w.high));
        self.fonts.text(im, middle, area.y0 + 405, &range, digits(28), BLACK, H::Middle, V::Middle);
    }

    fn weather_wide(&mut self, im: &mut Gray, area: Rect, w: &Weather) {
        let y = (area.y0 + area.y1) / 2;
        let icon = self.icon_as_wide_as(w.sky, w.night, 180);
        im.paste(&icon, area.x0 + 20, y - 58);
        let (temp, style) = self.fonts.fitted(&round(w.temp), digits(100), 176, 40);
        self.fonts.text(im, area.x0 + 288, y, &temp, style, BLACK, H::Middle, V::Middle);
        let (middle, room) = (area.x1 - 84, 132);
        let (city, style) = self.fonts.fitted(&w.city, bold(36), room, 18);
        self.fonts.text(im, middle, y - 52, &city, style, BLACK, H::Middle, V::Middle);
        let (label, style) = self.fonts.fitted(&w.label, regular(30), room, 17);
        self.fonts.text(im, middle, y, &label, style, BLACK, H::Middle, V::Middle);
        let range = format!("{} / {}", round(w.low), round(w.high));
        let (range, style) = self.fonts.fitted(&range, digits(26), room, 16);
        self.fonts.text(im, middle, y + 50, &range, style, BLACK, H::Middle, V::Middle);
    }

    fn weather_small(&mut self, im: &mut Gray, area: Rect, w: &Weather) {
        self.weather_title(im, area, w, area.y0 + 39, 35);
        let (left, right) = (area.x0 + 26, area.x1 - 27);
        let width = (right - left) * 47 / 100;
        let icon = self.icon_as_wide_as(w.sky, w.night, width as u32);
        im.paste(&icon, left - 4, area.y0 + 126 - width / 3);
        let middle = (left + width + right) / 2;
        let (temp, style) = self.fonts.fitted(&round(w.temp), digits(90), right - left - width - 4, 40);
        self.fonts.text(im, middle, area.y0 + 109, &temp, style, BLACK, H::Middle, V::Middle);
        let range = format!("{} / {}", round(w.low), round(w.high));
        let (range, style) = self.fonts.fitted(&range, digits(28), right - left - width, 16);
        self.fonts.text(im, middle, area.y0 + 176, &range, style, BLACK, H::Middle, V::Middle);
    }

    // -------------------------------------------------------------- music

    /// A sign instead of the cover, because shades take a slow refresh. Songs
    /// can be changed here without leaving the start page.
    fn song_large(&mut self, im: &mut Gray, area: Rect, title: &str, artist: &str, playing: bool) {
        let (middle, room) = ((area.x0 + area.x1) / 2, area.width() - 60);
        notes(im, middle, area.y0 + 96, 66);
        let (title, style) = self.fonts.fitted(title, bold(48), room, 28);
        self.fonts.text(im, middle, area.y0 + 208, &title, style, BLACK, H::Middle, V::Middle);
        let (artist, style) = self.fonts.fitted(artist, regular(32), room, 22);
        self.fonts.text(im, middle, area.y0 + 264, &artist, style, BLACK, H::Middle, V::Middle);
        let Some(buttons) = song_buttons(area) else { return };
        let y = (buttons[0].y0 + buttons[0].y1) / 2;
        im.line(&[(area.x0 + 28, buttons[0].y0 - 8), (area.x1 - 29, buttons[0].y0 - 8)], 1, BLACK);
        for (button, turn) in [(buttons[0], -1), (buttons[2], 1)] {
            let x = (button.x0 + button.x1) / 2;
            im.polygon(&[(x - 17 * turn, y - 21), (x - 17 * turn, y + 21), (x + 14 * turn, y)], BLACK);
            let edge = x + 15 * turn;
            im.fill_rect(Rect::new(edge.min(edge + 8 * turn), y - 20, edge.max(edge + 8 * turn), y + 21), BLACK);
        }
        im.disc(middle, y, 44, BLACK);
        if playing {
            im.round_rect((middle - 17, y - 19, middle - 8, y + 19), 2, 0, WHITE);
            im.round_rect((middle + 8, y - 19, middle + 17, y + 19), 2, 0, WHITE);
        } else {
            im.polygon(&[(middle - 11, y - 21), (middle - 11, y + 21), (middle + 21, y)], WHITE);
        }
    }

    fn song_column(&mut self, im: &mut Gray, area: Rect, title: &str, artist: &str, status: &str) {
        let (middle, room) = ((area.x0 + area.x1) / 2, area.width() - 40);
        notes(im, middle, area.y0 + 140, 90);
        let (title, style) = self.fonts.fitted(title, bold(42), room, 24);
        self.fonts.text(im, middle, area.y0 + 284, &title, style, BLACK, H::Middle, V::Middle);
        let (artist, style) = self.fonts.fitted(artist, regular(31), room, 20);
        self.fonts.text(im, middle, area.y0 + 340, &artist, style, BLACK, H::Middle, V::Middle);
        self.fonts.text(im, middle, area.y0 + 398, status, regular(27), BLACK, H::Middle, V::Middle);
    }

    fn song_wide(&mut self, im: &mut Gray, area: Rect, title: &str, artist: &str, status: &str) {
        let y = (area.y0 + area.y1) / 2;
        notes(im, area.x0 + 98, y, 62);
        let (left, room) = (area.x0 + 188, area.width() - 188 - 28);
        // The lines that are there stand in the middle.
        let shift = match (artist, status) {
            ("", "") => 44,
            (_, "") => 22,
            _ => 0,
        };
        let (title, style) = self.fonts.fitted(title, bold(42), room, 24);
        self.fonts.text(im, left, y - 44 + shift, &title, style, BLACK, H::Left, V::Middle);
        let (artist, style) = self.fonts.fitted(artist, regular(30), room, 20);
        self.fonts.text(im, left, y + 9 + shift, &artist, style, BLACK, H::Left, V::Middle);
        self.fonts.text(im, left, y + 56, status, regular(26), BLACK, H::Left, V::Middle);
    }

    // ------------------------------------------------------------- others

    /// A round sign above two lines: notes, or four squares for more.
    fn centred(&mut self, im: &mut Gray, area: Rect, more: bool, title: &str, below: &str) {
        let ((middle, _), room) = (middle_of(area), area.width() - 40);
        // Without the second line the others move to the middle.
        let top = area.y0 + if below.is_empty() { 18 } else { 0 };
        let (y, r) = (top + 67, 44);
        if more {
            im.disc(middle, y, r, BLACK);
            for (dx, dy) in [(-18, -18), (3, -18), (-18, 3), (3, 3)] {
                im.round_rect((middle + dx, y + dy, middle + dx + 14, y + dy + 14), 3, 0, WHITE);
            }
        } else {
            notes(im, middle, y, r);
        }
        let (title, style) = self.fonts.fitted(title, bold(35), room, 22);
        self.fonts.text(im, middle, top + 138, &title, style, BLACK, H::Middle, V::Middle);
        let (below, style) = self.fonts.fitted(below, regular(26), room, 18);
        self.fonts.text(im, middle, top + 178, &below, style, BLACK, H::Middle, V::Middle);
    }

    /// A value from one of the user's own interfaces.
    fn fact(&mut self, im: &mut Gray, area: Rect, name: &str, value: &str, at: &str) {
        let ((middle, _), room, h) = (middle_of(area), area.width() - 48, area.height());
        let high = h > 300;
        let (name, style) = self.fonts.fitted(name, regular(if high { 38 } else { 31 }), room, 20);
        self.fonts.text(im, middle, area.y0 + if high { 64 } else { 48 }, &name, style, BLACK, H::Middle, V::Middle);
        let most = if high { 132 } else { 72 };
        let (value, style) = self.fonts.fitted(value, bold(most), room, 26);
        self.fonts.text(
            im,
            middle,
            area.y0 + h * if high { 50 } else { 62 } / 100,
            &value,
            style,
            BLACK,
            H::Middle,
            V::Middle,
        );
        if !at.is_empty() {
            self.fonts.text(im, middle, area.y1 - 56, at, regular(27), BLACK, H::Middle, V::Middle);
        }
    }

    /// The days of a month, with its name above them if there is room.
    fn month(&mut self, im: &mut Gray, area: Rect, month: &Month, titled: bool) {
        let mut top = area.y0 + 10;
        if titled {
            let (x, _) = middle_of(area);
            self.fonts.text(im, x, top + 34, &month.title(), bold(37), BLACK, H::Middle, V::Middle);
            top += 66;
        }
        self.days(im, Rect::new(area.x0 + 20, top, area.x1 - 20, area.y1 - 10), month);
    }

    /// The days in lines of seven, under the names of the days of the week.
    pub(super) fn days(&mut self, im: &mut Gray, area: Rect, month: &Month) {
        let (column, line) = (area.width() / 7, area.height() / (month.weeks() + 1));
        let left = area.x0 + (area.width() - 7 * column) / 2 + column / 2;
        let at = |i: i32| (left + i % 7 * column, area.y0 + line / 2 + i / 7 * line);
        let figures = (line * 72 / 100).min(column * 48 / 100).min(38) as u16;
        for (i, name) in ["一", "二", "三", "四", "五", "六", "日"].iter().enumerate() {
            let (x, y) = at(i as i32);
            self.fonts.text(im, x, y, name, regular(figures + 1), BLACK, H::Middle, V::Middle);
        }
        for day in 1..=month.days as i32 {
            let (x, y) = at(7 + month.first as i32 + day - 1);
            let today = day == month.today as i32;
            if today {
                let half = (figures as i32 * 98 / 100).min(column / 2 - 1);
                im.round_rect((x - half, y - line / 2 + 2, x + half - 1, y + line / 2 - 2), 9, 0, BLACK);
            }
            let ink = if today { WHITE } else { BLACK };
            self.fonts.text(im, x, y, &day.to_string(), digits(figures), ink, H::Middle, V::Middle);
        }
    }

    /// A month on a page of its own.
    pub(super) fn calendar(&mut self, im: &mut Gray, clock: Clock, s: &Month) {
        let today = format!("今天 {} 月 {} 日", clock.month, clock.day);
        self.header(im, clock, &s.title(), true, &today);
        self.days(im, Rect::new(LEFT, 82, RIGHT, 456), s);
        let names = [-1, 1].map(|by| format!("{} 月", (s.month as i32 - 1 + by).rem_euclid(12) + 1));
        self.button(im, BAR[0], "", &names[0], -1);
        self.button(im, BAR[2], "", &names[1], 1);
        if s.today == 0 {
            self.button(im, BAR[1], "", "回到今天", 0);
        }
    }
}

fn middle_of(area: Rect) -> (i32, i32) {
    ((area.x0 + area.x1) / 2, (area.y0 + area.y1) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_keys_follow_the_layout() {
        let ways = |cards: &[Rect], from| ["left", "right", "up", "down"].map(|arrow| card_towards(cards, from, arrow));
        // One large card, and two beside it.
        let three = home_cards(3);
        assert_eq!(ways(&three, 0), [None, Some(1), None, None]);
        assert_eq!(ways(&three, 1), [Some(0), None, None, Some(2)]);
        assert_eq!(ways(&three, 2), [Some(0), None, Some(1), None]);
        let four = home_cards(4);
        assert_eq!(ways(&four, 0), [None, Some(1), None, Some(2)]);
        assert_eq!(ways(&four, 3), [Some(2), None, Some(1), None]);
        let more = more_cards(5);
        assert_eq!(ways(&more, 1), [Some(0), Some(2), None, Some(4)]);
        assert_eq!(ways(&more, 2), [Some(1), None, None, None]);
        assert_eq!(ways(&more, 7), [None; 4]);
    }

    #[test]
    fn only_a_large_card_has_buttons() {
        for (count, large) in [(1, 1), (2, 1), (3, 1), (4, 0)] {
            let cards = home_cards(count);
            let with: Vec<_> = cards.iter().filter_map(|card| song_buttons(*card).map(|b| (card, b))).collect();
            assert_eq!(with.len(), large, "{count}");
            for (card, buttons) in with {
                assert!(buttons.iter().all(|b| b.x0 > card.x0 && b.x1 < card.x1 && b.y1 < card.y1));
            }
        }
    }
}
