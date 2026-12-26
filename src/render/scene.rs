//! What one screen shows, with every text already decided.
//!
//! A frame is plain data. Comparing it with the previous one is enough to know
//! whether anything has to be drawn or sent to the panel.

use std::sync::Arc;

use super::Panel;
use super::canvas::{Gray, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub panel: Panel,
    pub clock: Clock,
    pub scene: Scene,
    pub volume: Option<Volume>,
    pub jump: Option<Jump>,
    /// Name of the key of a remote that leads to the other side of a page. It
    /// stands on the button that does the same; empty without such a key.
    pub menu: String,
    /// Charge of the screen that shows this, in percent.
    pub battery: Option<u8>,
}

/// Somebody goes forward or back in the song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Jump {
    pub forward: bool,
    pub position: f64,
    pub duration: f64,
    /// Why it is not possible, or empty.
    pub problem: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub month: i8,
    pub day: i8,
    /// 0 is Monday.
    pub weekday: u8,
    pub hour: i8,
    pub minute: i8,
}

impl Clock {
    pub fn now() -> Self {
        let now = crate::localtime::now();
        Self {
            month: now.month(),
            day: now.day(),
            weekday: now.weekday().to_monday_zero_offset() as u8,
            hour: now.hour(),
            minute: now.minute(),
        }
    }

    pub fn weekday_name(&self) -> char {
        ['一', '二', '三', '四', '五', '六', '日'][self.weekday as usize % 7]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Volume {
    pub percent: u32,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Scene {
    Home(Home),
    /// The cards that have no room on the start page.
    More(Home),
    Calendar(Month),
    Clock(ClockPage),
    Weather(Weather),
    Forecast(Forecast),
    Assets(Assets),
    Music(Music),
    List(List),
    Talk(Talk),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Home {
    /// The chosen card; `None` on a screen that has no keys.
    pub focus: Option<usize>,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Card {
    /// Name, price and change in percent.
    Assets(Vec<(String, String, Option<f64>)>),
    Weather(Weather),
    Music {
        title: String,
        artist: String,
        status: String,
        playing: bool,
        cover: Cover,
    },
    Calendar(Month),
    /// A value from one of the user's own interfaces, and when it was read.
    Fact {
        name: String,
        value: String,
        at: String,
    },
    /// Leads to the cards that have no room. These are their names.
    More(Vec<String>),
}

/// A month, and where its days are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub year: i16,
    pub month: i8,
    /// The day of the week it begins with; 0 is Monday.
    pub first: u8,
    pub days: u8,
    /// Today, or 0 in another month.
    pub today: u8,
    /// The days of this week, from Monday on.
    pub week: [u8; 7],
}

impl Month {
    /// The month that is so many months away from this one.
    pub fn away(by: i32) -> Self {
        let today = crate::localtime::now().date();
        Self::of(today, by)
    }

    fn of(today: jiff::civil::Date, by: i32) -> Self {
        let away = |date: jiff::civil::Date, days: i64| date.saturating_add(jiff::Span::new().days(days));
        let first = today.first_of_month().saturating_add(jiff::Span::new().months(by));
        let monday = away(today, -(today.weekday().to_monday_zero_offset() as i64));
        Self {
            year: first.year(),
            month: first.month(),
            first: first.weekday().to_monday_zero_offset() as u8,
            days: first.days_in_month() as u8,
            today: if by == 0 { today.day() as u8 } else { 0 },
            week: std::array::from_fn(|i| away(monday, i as i64).day() as u8),
        }
    }

    pub fn title(&self) -> String {
        format!("{} 年 {} 月", self.year, self.month)
    }

    /// Lines a calendar needs for it.
    pub fn weeks(&self) -> i32 {
        (self.first as i32 + self.days as i32 + 6) / 7
    }
}

/// Time and date in large figures, with a line about the weather and music.
#[derive(Clone, Debug, PartialEq)]
pub struct ClockPage {
    pub weather: Option<Weather>,
    pub music: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Forecast {
    pub city: String,
    /// As in [`Weather`].
    pub beside: Option<(String, String)>,
    pub days: Vec<ForecastDay>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ForecastDay {
    pub name: String,
    pub date: String,
    pub label: String,
    pub sky: Sky,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub rain: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sky {
    Clear,
    Partly,
    Clouds,
    Overcast,
    Fog,
    Showers,
    Rain,
    HeavyRain,
    Sleet,
    Snow,
    Thunder,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub city: String,
    /// The cities before and after it, if there are others.
    pub beside: Option<(String, String)>,
    pub status: String,
    pub temp: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub label: String,
    pub sky: Sky,
    pub night: bool,
    pub feels: Option<f64>,
    pub humidity: Option<f64>,
    pub wind: Option<f64>,
    /// How likely it is that it rains or snows today.
    pub rain: Option<f64>,
    /// The days after today.
    pub coming: Vec<ForecastDay>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Assets {
    Empty(String),
    Quote(Box<Quote>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub position: (usize, usize),
    /// Names of the prices before and after it, if there are others.
    pub beside: Option<(String, String)>,
    pub name: String,
    pub price: Option<f64>,
    pub unit: String,
    pub change: Option<f64>,
    pub stamp: String,
    pub chart: Chart,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chart {
    pub converted: bool,
    /// One trading day instead of the last 24 hours.
    pub session: bool,
    pub stale: bool,
    pub window: Option<Window>,
    pub points: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub start: f64,
    pub end: f64,
    pub labels: (String, String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub time: f64,
    pub price: f64,
    /// Points of different segments are not joined; there was a gap in the data.
    pub segment: u32,
}

impl Chart {
    pub fn title(&self) -> &'static str {
        match self {
            Self { session: true, .. } => "当日走势",
            Self { converted: true, .. } => "24 小时换算 · 元/克",
            _ => "近 24 小时走势",
        }
    }

    /// The prices as lines that fill an area, edges included, or `None` if
    /// there is nothing to draw.
    pub fn curves(&self, area: Rect) -> Option<Vec<Vec<(i32, i32)>>> {
        let window = self.window.as_ref().filter(|w| w.end > w.start && !self.points.is_empty())?;
        let low = self.points.iter().map(|p| p.price).fold(f64::INFINITY, f64::min);
        let high = self.points.iter().map(|p| p.price).fold(f64::NEG_INFINITY, f64::max);
        let middle = (low + high) / 2.0;
        // A tiny exchange rate change must not fill the whole height.
        let span = (high - low).max(if self.converted { middle * 0.005 } else { 0.0 });
        let centre = (area.y0 + area.y1) as f64 / 2.0;
        let place = |p: &Point| {
            let x = area.x0 as f64 + area.width() as f64 * (p.time - window.start) / (window.end - window.start);
            let rise = if span > 0.0 { (p.price - middle) * area.height() as f64 / span } else { 0.0 };
            (x.round() as i32, (centre - rise).round() as i32)
        };
        let parts = self.points.chunk_by(|a, b| a.segment == b.segment);
        Some(parts.map(|part| part.iter().map(place).collect()).collect())
    }
}

/// A picture that compares by identity, never pixel by pixel.
#[derive(Clone, Debug, Default)]
pub struct Cover(pub Option<Arc<Gray>>);

impl PartialEq for Cover {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Music {
    pub status: String,
    pub title: String,
    pub artist: String,
    /// Lyric lines around the current one, which is marked.
    pub lines: Vec<(String, bool)>,
    pub error: String,
    pub playing: bool,
    pub cover: Cover,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// The sources, and which one is shown.
    pub tabs: Vec<&'static str>,
    pub tab: usize,
    pub rows: Vec<(String, String)>,
    pub selected: usize,
    /// Number of the selected song and of all, 0 of 0 for an empty list.
    pub place: (usize, usize),
    /// What is going on or went wrong.
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Talk {
    pub title: &'static str,
    pub user: String,
    pub reply: String,
}

/// The names before and after one of several. The row has no end.
pub fn beside(names: &[impl AsRef<str>], index: usize) -> Option<(String, String)> {
    let count = names.len();
    let name = |i: usize| names[i % count].as_ref().to_string();
    (count > 1).then(|| (name(index + count - 1), name(index + 1)))
}

/// First visible row of a list that keeps the selection in view.
pub fn window(index: usize, length: usize, count: usize) -> usize {
    index.saturating_sub(2).min(length.saturating_sub(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_know_their_days() {
        let today = jiff::civil::date(2026, 12, 31);
        let now = Month::of(today, 0);
        // It begins on a Tuesday, and this week leads into the next year.
        assert_eq!((now.first, now.days, now.today, now.weeks()), (1, 31, 31, 5));
        assert_eq!(now.week, [28, 29, 30, 31, 1, 2, 3]);
        let later = Month::of(today, 2);
        assert_eq!((later.title().as_str(), later.first, later.days), ("2027 年 2 月", 0, 28));
        assert_eq!((later.today, later.weeks()), (0, 4));
        assert_eq!(Month::of(today, -12).title(), "2025 年 12 月");
    }

    #[test]
    fn a_row_of_names_has_no_end() {
        let names = ["甲", "乙", "丙"];
        assert_eq!(beside(&names, 0), Some(("丙".into(), "乙".into())));
        assert_eq!(beside(&names, 2), Some(("乙".into(), "甲".into())));
        assert_eq!(beside(&names[..1], 0), None);
    }
}
