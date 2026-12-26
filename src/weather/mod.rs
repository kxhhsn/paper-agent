//! Current conditions and the coming days, from any of several services.

pub mod places;
pub mod services;

use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use log::info;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::config::Config;
use crate::http::{self, Http, HttpError};
use crate::render::pages::number;
use crate::render::scene::{self, Sky};
use crate::sources::{Kind, Sources};
use crate::util::unix_now;
use places::Places;

const QUERY: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
const PATIENCE: Duration = Duration::from_secs(9);
const LIMIT: usize = 1024 * 1024;
/// Days that are fetched, today included.
pub const DAYS: usize = 10;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    /// Name of the service it comes from.
    pub source: &'static str,
    pub city: String,
    pub region: String,
    pub country: String,
    pub timezone: String,
    pub updated_at: String,
    pub observed_at: i64,
    pub condition: &'static str,
    pub is_day: bool,
    pub temp_c: f64,
    pub feelslike_c: f64,
    pub humidity_pct: f64,
    pub wind_kph: f64,
    pub sky: Sky,
    pub days: Vec<Day>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Day {
    /// `2026-12-24` where the place is.
    pub date: String,
    pub condition: &'static str,
    pub sky: Sky,
    pub high: Option<f64>,
    pub low: Option<f64>,
    /// Chance of rain or snow in percent.
    pub rain: Option<f64>,
}

/// What the dashboard knows about one city.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub data: Option<Report>,
    pub error: String,
    pub loading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeatherError(pub String);

fn fail<T>(message: &str) -> Result<T, WeatherError> {
    Err(WeatherError(message.into()))
}

/// Free services answer one address only a few requests at a time, so they go
/// out one after another, and a refused one is repeated once.
async fn get(http: &Http, url: &str, header: Option<(&str, &str)>) -> Result<(u16, Value), WeatherError> {
    static TURN: Semaphore = Semaphore::const_new(2);
    let mut last = "无法连接天气服务，请检查网络。";
    for pause in [0, 1500] {
        tokio::time::sleep(Duration::from_millis(pause)).await;
        let _turn = TURN.acquire().await;
        let mut request = http.web().get(url).header("Accept", "application/json").timeout(PATIENCE);
        if let Some((name, value)) = header {
            request = request.header(name, value);
        }
        match http::json(request, LIMIT).await {
            Ok((429, _)) => last = "天气服务现在太忙，稍后会自动再试。",
            Ok(answer) => return Ok(answer),
            Err(HttpError::Failed) => {}
            Err(_) => return fail("天气服务返回了无法解析的数据。"),
        }
    }
    fail(last)
}

/// Fetch the weather now; temperatures in °C and wind in km/h. The services
/// are asked one after another until one of them knows.
pub async fn fetch(
    http: &Http, places: &Places, sources: &Sources, config: &Config, city: &str,
) -> Result<Report, WeatherError> {
    let place = places.find(http, city.trim()).await?;
    let mut first = None;
    for source in sources.order(Kind::Weather, config) {
        let started = Instant::now();
        let answer = services::ask(http, source, &sources.access(source.id), &place).await;
        let problem = answer.as_ref().err().map_or("", |e| e.0.as_str());
        sources.note(Kind::Weather, source.id, started, problem);
        match answer {
            Ok(report) => return Ok(report),
            Err(e) => {
                info!("{}：{}", source.name, e.0);
                first.get_or_insert(e);
            }
        }
    }
    Err(first.unwrap_or_else(|| WeatherError("没有可以使用的天气服务。".into())))
}

impl Report {
    /// Day of the week where the place is; 0 is Monday.
    pub fn weekday(&self) -> usize {
        self.coming().first().and_then(|d| weekday(&d.date)).unwrap_or(0)
    }

    /// Recent enough to answer a question with.
    pub fn is_fresh(&self) -> bool {
        unix_now() - (self.observed_at as f64) < 1800.0
    }

    /// The days from today on. Yesterday's forecast may still be here when the
    /// connection was lost before midnight.
    pub fn coming(&self) -> &[Day] {
        let zone = TimeZone::get(&self.timezone).unwrap_or(TimeZone::UTC);
        let today = jiff::Timestamp::now().to_zoned_datetime(zone).strftime("%Y-%m-%d").to_string();
        let past = self.days.iter().take_while(|d| d.date < today).count();
        &self.days[past..]
    }
}

/// The weather page for one of the cities.
pub fn scene(cities: &[String], index: usize, known: &HashMap<String, Entry>) -> scene::Weather {
    let entry = known.get(&cities[index]).cloned().unwrap_or_default();
    let data = entry.data.as_ref();
    let clock = data.and_then(|d| d.updated_at.split_whitespace().last()).unwrap_or("");
    let old = !entry.error.is_empty() || data.is_some_and(|d| unix_now() - d.observed_at as f64 > 1800.0);
    let status = match clock {
        "" if entry.loading => "正在获取".to_string(),
        "" => "暂无天气数据".to_string(),
        _ if old => format!("上次更新 {clock}"),
        _ => format!("{clock} 更新"),
    };
    let mut days = coming(data);
    let today = (!days.is_empty()).then(|| days.remove(0));
    scene::Weather {
        city: cities[index].clone(),
        beside: scene::beside(cities, index),
        status,
        temp: data.map(|d| d.temp_c),
        high: today.as_ref().and_then(|d| d.high),
        low: today.as_ref().and_then(|d| d.low),
        label: match data {
            Some(d) => d.condition.to_string(),
            None if entry.loading => "正在获取天气".into(),
            None => "暂无天气".into(),
        },
        sky: data.map_or(Sky::Unknown, |d| d.sky),
        night: data.is_some_and(|d| !d.is_day),
        feels: data.map(|d| d.feelslike_c),
        humidity: data.map(|d| d.humidity_pct),
        wind: data.map(|d| d.wind_kph),
        rain: today.as_ref().and_then(|d| d.rain),
        coming: days,
    }
}

/// The page with the coming days.
pub fn forecast(cities: &[String], index: usize, known: &HashMap<String, Entry>) -> scene::Forecast {
    let data = known.get(&cities[index]).and_then(|e| e.data.as_ref());
    scene::Forecast { city: cities[index].clone(), beside: scene::beside(cities, index), days: coming(data) }
}

/// Today and the next four days.
fn coming(data: Option<&Report>) -> Vec<scene::ForecastDay> {
    let days = data.map(Report::coming).unwrap_or_default().iter().take(5).enumerate();
    let day = |(i, day): (usize, &Day)| scene::ForecastDay {
        name: day_name(i, &day.date),
        date: day.date.get(5..).unwrap_or("").replace('-', "/"),
        label: day.condition.to_string(),
        sky: day.sky,
        high: day.high,
        low: day.low,
        rain: day.rain,
    };
    days.map(day).collect()
}

fn weekday(date: &str) -> Option<usize> {
    date.parse::<Date>().ok().map(|d| d.weekday().to_monday_zero_offset() as usize)
}

/// 今天, 明天, 后天, and then the day of the week.
fn day_name(index: usize, date: &str) -> String {
    match (index, weekday(date)) {
        (0, _) => "今天".into(),
        (1, _) => "明天".into(),
        (2, _) => "后天".into(),
        (_, Some(day)) => format!("周{}", ['一', '二', '三', '四', '五', '六', '日'][day]),
        _ => date.to_string(),
    }
}

/// How a report names its place aloud: with the province if the user has not
/// added this city, because the name alone may be shared.
fn spoken_place(report: &Report, city: &str, known: bool) -> String {
    if known {
        return city.to_string();
    }
    let region = report.region.split(' ').next().unwrap_or("");
    let abroad = !report.country.is_empty() && report.country != "中国";
    let above = if abroad { report.country.as_str() } else { region.trim_end_matches(['省', '市']) };
    if above.is_empty() || report.city.contains(above) {
        report.city.clone()
    } else {
        format!("{above}{}", report.city)
    }
}

/// A sentence about the weather now, meant to be spoken.
pub fn spoken(report: &Report, city: &str, known: bool) -> String {
    info!("天气数据更新时间：{}", report.updated_at);
    let mut text = format!(
        "{}现在{}，气温{}度，体感{}度，湿度百分之{}。",
        spoken_place(report, city, known),
        report.condition,
        speak_number(report.temp_c.round()),
        speak_number(report.feelslike_c.round()),
        speak_number(report.humidity_pct.round()),
    );
    if let Some(Day { high: Some(high), low: Some(low), .. }) = report.coming().first() {
        text.push_str(&format!("今天{}。", span(*low, *high)));
    }
    text
}

fn span(low: f64, high: f64) -> String {
    let (low, high) = (low.round(), high.round());
    if low == high {
        format!("{}度左右", speak_number(low))
    } else {
        format!("{}到{}度", speak_number(low), speak_number(high))
    }
}

/// The short answer to “will it rain”, for the wettest of these days.
pub fn spoken_rain(report: &Report, days: Range<usize>) -> &'static str {
    let coming = report.coming();
    let wanted = || coming.iter().take(days.end).skip(days.start);
    let chance = wanted().filter_map(|d| d.rain).fold(None, |most: Option<f64>, r| Some(most.map_or(r, |m| m.max(r))));
    let snow = wanted().any(|d| d.condition.contains('雪'));
    match (chance, snow) {
        (Some(60.0..), true) => "会下雪。",
        (Some(60.0..), false) => "会下雨。",
        (Some(30.0..), _) => "可能会下。",
        (Some(_), _) => "应该不会下。",
        (None, _) => "",
    }
}

/// The wanted days as sentences. Days are counted from today.
pub fn spoken_days(report: &Report, city: &str, known: bool, days: Range<usize>) -> String {
    let coming = report.coming();
    if days.start >= coming.len() {
        return format!("目前只能查到今后{}天的天气。", speak_number(coming.len() as f64));
    }
    let end = days.end.min(coming.len());
    let one = |i: usize| {
        let day = &coming[i];
        // Beside other days of the week, 后天 would be hard to place.
        let name = if i == 2 && end > 3 { day_name(3, &day.date) } else { day_name(i, &day.date) };
        let mut text = format!("{name}{}", day.condition);
        if let (Some(low), Some(high)) = (day.low, day.high) {
            text.push_str(&format!("，{}", span(low, high)));
        }
        if let Some(rain) = day.rain.filter(|r| *r >= 20.0) {
            text.push_str(&format!("，降水概率百分之{}", speak_number(rain.round())));
        }
        text + "。"
    };
    let days: String = (days.start..end).map(one).collect();
    format!("{}{days}", spoken_place(report, city, known))
}

/// Read a common weather number the way it is said in Chinese.
pub fn speak_number(value: f64) -> String {
    let text = number(Some(value), 4, "");
    if let Some(positive) = text.strip_prefix('-') {
        return format!("零下{}", speak_number(positive.parse().unwrap_or(0.0)));
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let digits: Vec<char> = "零一二三四五六七八九".chars().collect();
    let Some(n) = whole.parse::<usize>().ok().filter(|n| *n < 1000) else { return text };
    let mut out = String::new();
    if n < 10 {
        out.push(digits[n]);
    } else {
        let rest = n % 100;
        if n >= 100 {
            out.push(digits[n / 100]);
            out.push('百');
            if (1..10).contains(&rest) {
                out.push('零');
                out.push(digits[rest]);
            }
        }
        if rest >= 10 {
            if rest >= 20 || n >= 100 {
                out.push(digits[rest / 10]);
            }
            out.push('十');
            if rest % 10 > 0 {
                out.push(digits[rest % 10]);
            }
        }
    }
    if !fraction.is_empty() {
        out.push('点');
        out.extend(fraction.bytes().map(|b| digits[(b - b'0') as usize]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::places::Place;
    use super::*;
    use serde_json::json;

    fn report(start: Date) -> Report {
        let zone = TimeZone::get("Asia/Shanghai").unwrap();
        let day = |i: i32| {
            start.checked_add(jiff::Span::new().days(i)).unwrap().to_zoned_datetime(zone.clone()).unwrap().timestamp()
        };
        let times: Vec<i64> = (0..DAYS as i32).map(|i| day(i).as_second()).collect();
        let payload = json!({"timezone": "Asia/Shanghai",
            "current": {"time": times[0] + 17 * 3600, "temperature_2m": 8.4, "relative_humidity_2m": 61, "is_day": 0,
                        "apparent_temperature": 5.9, "weather_code": 61, "wind_speed_10m": 11.2},
            "daily": {"time": times, "weather_code": [61, 3, 0, 0, 0, 0, 0, 0, 0, 0],
                "temperature_2m_max": [10.2, 8, 6, 5, 5, 5, 5, 5, 5, 5], "temperature_2m_min": [4.0, -2, 6, 1, 1, 1, 1, 1, 1, 1],
                "precipitation_probability_max": [90, 30, 5, 0, 0, 0, 0, 0, 0, 0]}});
        let place = Place::read(
            &json!({"name": "昆山", "region": "江苏省 苏州市", "country": "中国", "latitude": 31.4, "longitude": 121.0}),
        );
        services::open_meteo(&payload, &place.unwrap()).unwrap()
    }

    #[test]
    fn a_report_and_its_sentences() {
        let today = jiff::Timestamp::now().to_zoned_datetime(TimeZone::get("Asia/Shanghai").unwrap()).date();
        let r = report(today);
        assert_eq!((r.condition, r.sky, r.is_day, r.days.len()), ("小雨", Sky::Rain, false, DAYS));
        assert!(r.updated_at.ends_with(" 17:00") && r.days[0].date == today.to_string());
        assert_eq!(spoken(&r, "昆山", true), "昆山现在小雨，气温八度，体感六度，湿度百分之六十一。今天四到十度。");
        assert_eq!(spoken_days(&r, "昆山", false, 1..2), "江苏昆山明天阴，零下二到八度，降水概率百分之三十。");
        assert_eq!(
            spoken_days(&r, "昆山", true, 1..3),
            "昆山明天阴，零下二到八度，降水概率百分之三十。后天晴，六度左右。"
        );
        let name = |i: i32| day_name(9, &today.checked_add(jiff::Span::new().days(i)).unwrap().to_string());
        assert_eq!(
            spoken_days(&r, "昆山", true, 2..4),
            format!("昆山{}晴，六度左右。{}晴，一到五度。", name(2), name(3)),
            "beside another day of the week"
        );
        assert_eq!(spoken_days(&r, "昆山", true, 12..13), "目前只能查到今后十天的天气。");
        assert_eq!(
            [0..1, 1..2, 2..3, 0..3, 12..13].map(|d| spoken_rain(&r, d)),
            ["会下雨。", "可能会下。", "应该不会下。", "会下雨。", ""]
        );
    }

    #[test]
    fn yesterday_is_left_out() {
        let today = jiff::Timestamp::now().to_zoned_datetime(TimeZone::get("Asia/Shanghai").unwrap()).date();
        let r = report(today.yesterday().unwrap());
        assert_eq!(r.coming()[0].condition, "阴");
        let known = HashMap::from([("昆山".into(), Entry { data: Some(r), ..Default::default() })]);
        let cities = ["上海", "昆山", "北京"].map(String::from);
        let page = scene(&cities, 1, &known);
        assert_eq!((page.high, page.coming[0].name.as_str()), (Some(8.0), "明天"));
        assert_eq!(page.beside, Some(("上海".into(), "北京".into())));
        assert_eq!(scene(&cities[..1], 0, &known).beside, None);
        let days = forecast(&cities, 1, &known).days;
        assert_eq!((days.len(), days[0].name.as_str(), days[2].name.as_str()), (5, "今天", "后天"));
        assert!(days[3].name.starts_with('周') && days[0].date.len() == 5);
    }
}
