//! What one screen shows, with every text already decided.
//!
//! A frame is plain data. Comparing it with the previous one is enough to know
//! whether anything has to be drawn or sent to the panel.

use std::sync::Arc;

use super::canvas::Gray;

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub clock: Clock,
    pub scene: Scene,
    pub volume: Option<Volume>,
    pub jump: Option<Jump>,
    pub keys: Keys,
    /// Charge of the screen that shows this, in percent.
    pub battery: Option<u8>,
}

/// Names of the keys of a remote that do the same as a button in the header.
/// They are written on it; empty if there is no such key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    pub menu: String,
    pub source: String,
    /// Whether there are arrows, which go forward and back in a song.
    pub arrows: bool,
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
        let now = jiff::ZonedDateTime::now();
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
pub struct Card {
    pub name: String,
    pub body: CardBody,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CardBody {
    Weather(Weather),
    /// Name, price and change in percent.
    Assets(Vec<(String, String, Option<f64>)>),
    Music {
        title: String,
        artist: String,
        status: String,
        cover: Cover,
    },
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
    pub several: bool,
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
    pub several: bool,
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
}

#[derive(Clone, Debug, PartialEq)]
pub enum Assets {
    Empty(String),
    Quote(Box<Quote>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub position: (usize, usize),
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
    /// What is going on or went wrong. It takes the place of the cover.
    pub message: String,
    pub cover: Cover,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Talk {
    pub title: &'static str,
    pub user: String,
    pub reply: String,
}

/// First visible row of a list that keeps the selection in view.
pub fn window(index: usize, length: usize, count: usize) -> usize {
    index.saturating_sub(2).min(length.saturating_sub(count))
}
