//! The services that know the weather. Each one answers in its own way; here
//! every answer becomes the same [`Report`].

use std::collections::BTreeMap;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::Value;

use super::places::Place;
use super::{DAYS, Day, Report, WeatherError, fail};
use crate::http::Http;
use crate::render::scene::Sky;
use crate::sources::{Access, Source};

type Sight = (&'static str, Sky);

/// Ask one service about a place.
pub async fn ask(http: &Http, source: &Source, access: &Access, place: &Place) -> Result<Report, WeatherError> {
    let (lat, lon) = (place.latitude, place.longitude);
    let mut report = match source.id {
        "met-norway" => {
            let url = format!("https://api.met.no/weatherapi/locationforecast/2.0/complete?lat={lat:.3}&lon={lon:.3}");
            met_norway(&get(http, &url, None).await?, place, Timestamp::now())
        }
        "weatherapi" => {
            let url = format!(
                "https://api.weatherapi.com/v1/forecast.json?key={}&q={lat},{lon}&days={DAYS}&aqi=no&alerts=no",
                access.key
            );
            weather_api(&get(http, &url, None).await?, place)
        }
        "qweather" => {
            let page = |name: &str| format!("https://{}/weather/v1/{name}/{lat:.2}/{lon:.2}", access.host);
            let key = Some(("X-QW-Api-Key", access.key.as_str()));
            let (now, days) = (page("current"), format!("{}?days={DAYS}", page("daily")));
            let (now, days) = tokio::try_join!(get(http, &now, key), get(http, &days, key))?;
            qweather(&now, &days, place)
        }
        "caiyun" => {
            let url = format!(
                "https://api.caiyunapp.com/v2.6/{}/{lon:.4},{lat:.4}/weather?dailysteps={DAYS}&hourlysteps=1&unit=metric:v2",
                access.key
            );
            caiyun(&get(http, &url, None).await?, place)
        }
        _ => {
            let url = format!(
                "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
                 &current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,weather_code,wind_speed_10m\
                 &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max\
                 &timezone=auto&forecast_days={DAYS}&timeformat=unixtime"
            );
            open_meteo(&get(http, &url, None).await?, place)
        }
    }
    .ok_or_else(|| WeatherError(format!("{}返回的数据缺少必要字段。", source.name)))?;
    report.source = source.name;
    Ok(report)
}

/// An answer of a weather service, or why there is none.
async fn get(http: &Http, url: &str, header: Option<(&str, &str)>) -> Result<Value, WeatherError> {
    match super::get(http, url, header).await? {
        (200, answer) => Ok(answer),
        (400..=403, _) => fail("天气服务拒绝了请求，请检查密钥和套餐。"),
        (status, _) => fail(&format!("天气服务请求失败（HTTP {status}）。")),
    }
}

// ------------------------------------------------------------ time and place

/// Some services leave out where they are in time. Inside of China that is
/// known; elsewhere the hour follows from the longitude, which is close enough
/// to tell the days apart.
fn zone_of(place: &Place) -> String {
    if place.country == "中国" {
        return "Asia/Shanghai".into();
    }
    match (place.longitude / 15.0).round() as i64 {
        0 => "Etc/GMT".into(),
        // These names count westwards.
        hours => format!("Etc/GMT{:+}", -hours),
    }
}

fn local(zone: &str, second: i64) -> Option<jiff::ZonedDateTime> {
    let zone = TimeZone::get(zone).unwrap_or(TimeZone::UTC);
    Timestamp::from_second(second).ok().map(|t| t.to_zoned_datetime(zone))
}

/// `2026-12-24T10:00Z`, with or without seconds, also with an offset.
fn moment(text: &str) -> Option<i64> {
    let text = text.trim();
    let whole = match text.get(16..17) {
        // Only hours and minutes were given.
        Some("Z" | "+" | "-") => format!("{}:00{}", &text[..16], &text[16..]),
        _ => text.to_string(),
    };
    whole.parse::<Timestamp>().ok().map(|t| t.as_second())
}

struct Now {
    zone: String,
    observed: i64,
    sight: Sight,
    /// `None` if the service does not tell; then the hour decides.
    is_day: Option<bool>,
    temp: f64,
    feels: f64,
    /// Percent.
    humidity: f64,
    /// Kilometres an hour.
    wind: f64,
}

fn report(place: &Place, now: Now, days: Vec<Day>) -> Option<Report> {
    let time = local(&now.zone, now.observed)?;
    Some(Report {
        source: "",
        city: place.name.clone(),
        region: place.region.clone(),
        country: place.country.clone(),
        timezone: now.zone,
        updated_at: time.strftime("%Y-%m-%d %H:%M").to_string(),
        observed_at: now.observed,
        condition: now.sight.0,
        sky: now.sight.1,
        is_day: now.is_day.unwrap_or_else(|| (6..18).contains(&time.hour())),
        temp_c: now.temp,
        feelslike_c: now.feels,
        humidity_pct: now.humidity,
        wind_kph: now.wind,
        days,
    })
}

fn day(date: String, (condition, sky): Sight, high: Option<f64>, low: Option<f64>, rain: Option<f64>) -> Day {
    Day { date, condition, sky, high, low, rain }
}

// ---------------------------------------------------------------- Open-Meteo

pub fn open_meteo(payload: &Value, place: &Place) -> Option<Report> {
    let current = &payload["current"];
    let value = |field: &str| current[field].as_f64();
    let zone = payload["timezone"].as_str()?;
    let daily = &payload["daily"];
    let days = daily["time"].as_array()?.iter().enumerate().filter_map(|(i, time)| {
        let number = |field: &str| daily[field][i].as_f64();
        Some(day(
            local(zone, time.as_i64()?)?.strftime("%Y-%m-%d").to_string(),
            wmo(daily["weather_code"][i].as_i64()?),
            number("temperature_2m_max"),
            number("temperature_2m_min"),
            number("precipitation_probability_max"),
        ))
    });
    let now = Now {
        zone: zone.to_string(),
        observed: current["time"].as_i64()?,
        sight: wmo(current["weather_code"].as_i64()?),
        is_day: Some(current["is_day"].as_i64() != Some(0)),
        temp: value("temperature_2m")?,
        feels: value("apparent_temperature")?,
        humidity: value("relative_humidity_2m")?,
        wind: value("wind_speed_10m")?,
    };
    report(place, now, days.collect())
}

fn wmo(code: i64) -> Sight {
    match code {
        0 => ("晴", Sky::Clear),
        1 => ("晴间多云", Sky::Partly),
        2 => ("多云", Sky::Clouds),
        3 => ("阴", Sky::Overcast),
        45 => ("雾", Sky::Fog),
        48 => ("雾凇", Sky::Fog),
        51 | 53 | 55 => ("毛毛雨", Sky::Rain),
        56 | 57 | 66 | 67 => ("冻雨", Sky::Sleet),
        61 => ("小雨", Sky::Rain),
        63 => ("中雨", Sky::Rain),
        65 => ("大雨", Sky::HeavyRain),
        71 => ("小雪", Sky::Snow),
        73 => ("中雪", Sky::Snow),
        75 => ("大雪", Sky::Snow),
        77 => ("米雪", Sky::Snow),
        80 | 81 => ("阵雨", Sky::Showers),
        82 => ("强阵雨", Sky::HeavyRain),
        85 | 86 => ("阵雪", Sky::Snow),
        95 => ("雷阵雨", Sky::Thunder),
        96 | 99 => ("雷阵雨伴冰雹", Sky::Thunder),
        _ => ("未知", Sky::Unknown),
    }
}

// ---------------------------------------------------------------- MET Norway

/// Hours for the next days and then every sixth hour, without days of its own.
pub fn met_norway(payload: &Value, place: &Place, now: Timestamp) -> Option<Report> {
    struct Hour<'a> {
        time: i64,
        details: &'a Value,
        data: &'a Value,
    }
    let hours: Vec<Hour> = payload["properties"]["timeseries"]
        .as_array()?
        .iter()
        .filter_map(|h| {
            let data = &h["data"];
            Some(Hour { time: moment(h["time"].as_str()?)?, details: &data["instant"]["details"], data })
        })
        .collect();
    let zone = zone_of(place);
    let current = hours.iter().rfind(|h| h.time <= now.as_second()).or(hours.first())?;
    let ahead = |data: &Value| -> Option<Sight> {
        let next = ["next_1_hours", "next_6_hours", "next_12_hours"]
            .iter()
            .find_map(|n| data[n]["summary"]["symbol_code"].as_str());
        next.map(symbol)
    };
    let mut days: BTreeMap<String, Day> = BTreeMap::new();
    for hour in &hours {
        let Some(at) = local(&zone, hour.time) else { continue };
        let date = at.strftime("%Y-%m-%d").to_string();
        let entry = days.entry(date.clone()).or_insert_with(|| day(date, ("未知", Sky::Unknown), None, None, None));
        // The six hours that follow may reach into the next day.
        let next = if at.hour() <= 18 { &hour.data["next_6_hours"]["details"] } else { &Value::Null };
        let known = [&hour.details["air_temperature"], &next["air_temperature_max"], &next["air_temperature_min"]];
        for t in known.into_iter().filter_map(Value::as_f64) {
            entry.high = Some(entry.high.map_or(t, |h: f64| h.max(t)));
            entry.low = Some(entry.low.map_or(t, |l: f64| l.min(t)));
        }
        // As other services do it, the worst part of the day stands for it.
        if let Some(sight) = ahead(hour.data).filter(|_| (6..22).contains(&at.hour()))
            && (entry.sky == Sky::Unknown || severity(sight.1) > severity(entry.sky))
        {
            (entry.condition, entry.sky) = sight;
        }
        let chance = hour.data["next_6_hours"]["details"]["probability_of_precipitation"].as_f64();
        entry.rain = chance.map(|c| entry.rain.map_or(c, |r: f64| r.max(c))).or(entry.rain);
    }
    let value = |field: &str| current.details[field].as_f64();
    let temp = value("air_temperature")?;
    let now = Now {
        zone,
        observed: current.time,
        sight: ahead(current.data)?,
        is_day: None,
        temp,
        feels: value("apparent_air_temperature").unwrap_or(temp),
        humidity: value("relative_humidity")?,
        wind: value("wind_speed")? * 3.6,
    };
    let days = days.into_values().filter(|d| d.sky != Sky::Unknown).take(DAYS);
    report(place, now, days.collect())
}

/// `lightrainshowersandthunder_day` and its like.
fn symbol(code: &str) -> Sight {
    let code = code.split('_').next().unwrap_or(code);
    let (light, heavy, showers) = (code.contains("light"), code.contains("heavy"), code.contains("showers"));
    let sized = |small, middle, big| {
        if light {
            small
        } else if heavy {
            big
        } else {
            middle
        }
    };
    match code {
        _ if code.contains("thunder") => ("雷阵雨", Sky::Thunder),
        _ if code.contains("sleet") => ("雨夹雪", Sky::Sleet),
        _ if code.contains("snow") && showers => ("阵雪", Sky::Snow),
        _ if code.contains("snow") => (sized("小雪", "中雪", "大雪"), Sky::Snow),
        _ if code.contains("rain") && showers && heavy => ("强阵雨", Sky::HeavyRain),
        _ if code.contains("rain") && showers => ("阵雨", Sky::Showers),
        _ if code.contains("rain") => (sized("小雨", "中雨", "大雨"), if heavy { Sky::HeavyRain } else { Sky::Rain }),
        "fog" => ("雾", Sky::Fog),
        "cloudy" => ("阴", Sky::Overcast),
        "partlycloudy" => ("多云", Sky::Clouds),
        "fair" => ("晴间多云", Sky::Partly),
        "clearsky" => ("晴", Sky::Clear),
        _ => ("未知", Sky::Unknown),
    }
}

fn severity(sky: Sky) -> u8 {
    match sky {
        Sky::Unknown => 0,
        Sky::Clear => 1,
        Sky::Partly => 2,
        Sky::Clouds => 3,
        Sky::Overcast => 4,
        Sky::Fog => 5,
        Sky::Showers => 6,
        Sky::Rain => 7,
        Sky::HeavyRain => 8,
        Sky::Sleet => 9,
        Sky::Snow => 10,
        Sky::Thunder => 11,
    }
}

// ---------------------------------------------------------------- WeatherAPI

pub fn weather_api(payload: &Value, place: &Place) -> Option<Report> {
    let current = &payload["current"];
    let value = |field: &str| current[field].as_f64();
    let sight = |v: &Value| v["condition"]["code"].as_i64().map(weather_api_code);
    let days = payload["forecast"]["forecastday"].as_array().into_iter().flatten().filter_map(|d| {
        let known = &d["day"];
        let chance = |field: &str| known[field].as_f64();
        let rain = match (chance("daily_chance_of_rain"), chance("daily_chance_of_snow")) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        let number = |field: &str| known[field].as_f64();
        Some(day(d["date"].as_str()?.to_string(), sight(known)?, number("maxtemp_c"), number("mintemp_c"), rain))
    });
    let now = Now {
        zone: payload["location"]["tz_id"].as_str().map_or_else(|| zone_of(place), str::to_string),
        observed: current["last_updated_epoch"].as_i64()?,
        sight: sight(current)?,
        is_day: Some(current["is_day"].as_i64() != Some(0)),
        temp: value("temp_c")?,
        feels: value("feelslike_c")?,
        humidity: value("humidity")?,
        wind: value("wind_kph")?,
    };
    report(place, now, days.collect())
}

fn weather_api_code(code: i64) -> Sight {
    match code {
        1000 => ("晴", Sky::Clear),
        1003 => ("晴间多云", Sky::Partly),
        1006 => ("多云", Sky::Clouds),
        1009 => ("阴", Sky::Overcast),
        1030 | 1135 => ("雾", Sky::Fog),
        1147 => ("冻雾", Sky::Fog),
        1150 | 1153 => ("毛毛雨", Sky::Rain),
        1063 | 1180 | 1183 => ("小雨", Sky::Rain),
        1186 | 1189 => ("中雨", Sky::Rain),
        1192 | 1195 => ("大雨", Sky::HeavyRain),
        1072 | 1168 | 1171 | 1198 | 1201 => ("冻雨", Sky::Sleet),
        1069 | 1204 | 1207 | 1249 | 1252 => ("雨夹雪", Sky::Sleet),
        1237 | 1261 | 1264 => ("冰粒", Sky::Sleet),
        1066 | 1210 | 1213 => ("小雪", Sky::Snow),
        1216 | 1219 => ("中雪", Sky::Snow),
        1222 | 1225 => ("大雪", Sky::Snow),
        1114 | 1117 => ("暴风雪", Sky::Snow),
        1255 | 1258 => ("阵雪", Sky::Snow),
        1240 | 1243 => ("阵雨", Sky::Showers),
        1246 => ("强阵雨", Sky::HeavyRain),
        1087 | 1273 | 1276 => ("雷阵雨", Sky::Thunder),
        1279 | 1282 => ("雷阵雪", Sky::Thunder),
        _ => ("未知", Sky::Unknown),
    }
}

// ------------------------------------------------------------------ QWeather

pub fn qweather(current: &Value, daily: &Value, place: &Place) -> Option<Report> {
    let code = |v: &Value| {
        let code = &v["condition"]["code"];
        code.as_i64().or_else(|| code.as_str()?.parse().ok()).map(qweather_code)
    };
    let zone = zone_of(place);
    let value = |v: &Value| v["value"].as_f64();
    let days = daily["days"].as_array()?.iter().filter_map(|d| {
        // A day begins at midnight there; its middle belongs to it for sure.
        let noon = moment(d["forecastStartTime"].as_str()?)? + 12 * 3600;
        let chance =
            ["daytime", "nighttime"].iter().filter_map(|part| d[part]["precipitation"]["probability"].as_f64());
        let rain = chance.reduce(f64::max).map(|c| (c * 100.0).round());
        let date = local(&zone, noon)?.strftime("%Y-%m-%d").to_string();
        Some(day(date, code(&d["daytime"])?, value(&d["temperatureMax"]), value(&d["temperatureMin"]), rain))
    });
    let days = days.collect();
    let temp = value(&current["temperature"])?;
    let now = Now {
        zone: zone.clone(),
        observed: moment(current["validTime"].as_str()?)?,
        sight: code(current)?,
        is_day: None,
        temp,
        feels: value(&current["feelsLike"]).unwrap_or(temp),
        humidity: (current["humidity"].as_f64()? * 100.0).round(),
        wind: value(&current["wind"]["speed"])? * 3.6,
    };
    report(place, now, days)
}

fn qweather_code(code: i64) -> Sight {
    match code {
        100 | 150 => ("晴", Sky::Clear),
        102 | 103 | 152 | 153 => ("晴间多云", Sky::Partly),
        101 | 151 => ("多云", Sky::Clouds),
        104 => ("阴", Sky::Overcast),
        300 | 350 => ("阵雨", Sky::Showers),
        301 | 351 => ("强阵雨", Sky::HeavyRain),
        302 | 303 => ("雷阵雨", Sky::Thunder),
        304 => ("雷阵雨伴冰雹", Sky::Thunder),
        305 | 314 | 399 => ("小雨", Sky::Rain),
        309 => ("毛毛雨", Sky::Rain),
        306 | 315 => ("中雨", Sky::Rain),
        307 | 316 => ("大雨", Sky::HeavyRain),
        308 | 310..=312 | 317 | 318 => ("暴雨", Sky::HeavyRain),
        313 => ("冻雨", Sky::Sleet),
        404..=406 | 456 => ("雨夹雪", Sky::Sleet),
        400 | 408 | 499 => ("小雪", Sky::Snow),
        401 | 409 => ("中雪", Sky::Snow),
        402 | 410 => ("大雪", Sky::Snow),
        403 => ("暴雪", Sky::Snow),
        407 | 457 => ("阵雪", Sky::Snow),
        500 | 501 | 509 | 510 | 514 | 515 => ("雾", Sky::Fog),
        502 | 511..=513 => ("霾", Sky::Fog),
        503 | 504 => ("浮尘", Sky::Fog),
        507 | 508 => ("沙尘暴", Sky::Fog),
        _ => ("未知", Sky::Unknown),
    }
}

// -------------------------------------------------------------------- Caiyun

pub fn caiyun(payload: &Value, place: &Place) -> Option<Report> {
    let (now, daily) = (&payload["result"]["realtime"], &payload["result"]["daily"]);
    let value = |field: &str| now[field].as_f64();
    let chances: Vec<Option<f64>> = daily["precipitation"]
        .as_array()
        .map(|list| list.iter().map(|d| d["probability"].as_f64()).collect())
        .unwrap_or_default();
    // Percent, but the documentation leaves that open. Real fractions show it.
    let fractions = chances.iter().flatten().all(|c| *c <= 1.0) && chances.iter().flatten().any(|c| c.fract() != 0.0);
    let days = daily["temperature"].as_array()?.iter().enumerate().filter_map(|(i, t)| {
        let rain = chances.get(i).copied().flatten().map(|c| if fractions { (c * 100.0).round() } else { c });
        let sight = skycon(daily["skycon"][i]["value"].as_str()?);
        Some(day(t["date"].as_str()?.get(..10)?.to_string(), sight, t["max"].as_f64(), t["min"].as_f64(), rain))
    });
    let days = days.collect();
    let temp = value("temperature")?;
    let sky = now["skycon"].as_str()?;
    let now = Now {
        zone: payload["timezone"].as_str().map_or_else(|| zone_of(place), str::to_string),
        observed: payload["server_time"].as_i64()?,
        sight: skycon(sky),
        is_day: if sky.ends_with("_NIGHT") { Some(false) } else { sky.ends_with("_DAY").then_some(true) },
        temp,
        feels: value("apparent_temperature").unwrap_or(temp),
        humidity: (value("humidity")? * 100.0).round(),
        wind: now["wind"]["speed"].as_f64()?,
    };
    report(place, now, days)
}

fn skycon(name: &str) -> Sight {
    match name {
        "CLEAR_DAY" | "CLEAR_NIGHT" => ("晴", Sky::Clear),
        "PARTLY_CLOUDY_DAY" | "PARTLY_CLOUDY_NIGHT" => ("多云", Sky::Clouds),
        "CLOUDY" => ("阴", Sky::Overcast),
        "LIGHT_HAZE" | "MODERATE_HAZE" | "HEAVY_HAZE" => ("霾", Sky::Fog),
        "LIGHT_RAIN" => ("小雨", Sky::Rain),
        "MODERATE_RAIN" => ("中雨", Sky::Rain),
        "HEAVY_RAIN" => ("大雨", Sky::HeavyRain),
        "STORM_RAIN" => ("暴雨", Sky::HeavyRain),
        "FOG" => ("雾", Sky::Fog),
        "LIGHT_SNOW" => ("小雪", Sky::Snow),
        "MODERATE_SNOW" => ("中雪", Sky::Snow),
        "HEAVY_SNOW" => ("大雪", Sky::Snow),
        "STORM_SNOW" => ("暴雪", Sky::Snow),
        "DUST" => ("浮尘", Sky::Fog),
        "SAND" => ("沙尘", Sky::Fog),
        "WIND" => ("大风", Sky::Clouds),
        _ => ("未知", Sky::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn place(country: &str, longitude: f64) -> Place {
        let place =
            json!({"name": "昆山", "region": "江苏", "country": country, "latitude": 31.38, "longitude": longitude});
        Place::read(&place).unwrap()
    }

    #[test]
    fn times_and_zones() {
        assert_eq!(moment("2026-12-24T10:00Z"), moment("2026-12-24T18:00:00+08:00"));
        assert_eq!(moment("2026-12-24T18:00+08:00"), moment("2026-12-24T10:00:00Z"));
        assert_eq!((moment(""), moment("2026-12-24")), (None, None));
        assert_eq!(zone_of(&place("中国", 87.6)), "Asia/Shanghai");
        for (longitude, hour) in [(-74.0, 5), (139.7, 19), (0.1, 10), (77.2, 15)] {
            let zone = zone_of(&place("别处", longitude));
            assert_eq!(local(&zone, moment("2026-12-24T10:00Z").unwrap()).unwrap().hour(), hour, "{zone}");
        }
    }

    #[test]
    fn norwegian_hours_become_days() {
        let hour = |time: &str, t: f64, symbol: &str| {
            json!({"time": time, "data": {"instant": {"details": {"air_temperature": t, "apparent_air_temperature": t - 2.0,
                "relative_humidity": 90.0, "wind_speed": 5.0}}, "next_1_hours": {"summary": {"symbol_code": symbol}},
                "next_6_hours": {"summary": {"symbol_code": symbol}, "details": {"air_temperature_max": t + 1.0, "air_temperature_min": t - 1.0}}}})
        };
        let list = [
            hour("2026-12-24T01:00:00Z", 4.0, "cloudy"),
            hour("2026-12-24T07:00:00Z", 8.0, "lightrain"),
            hour("2026-12-24T14:00:00Z", 6.0, "heavyrainandthunder"),
            hour("2026-12-24T17:00:00Z", 2.0, "clearsky_night"),
            hour("2026-12-25T04:00:00Z", 9.0, "partlycloudy_day"),
        ];
        let payload = json!({"properties": {"timeseries": list}});
        let r = met_norway(&payload, &place("中国", 120.9), "2026-12-24T07:20:00Z".parse().unwrap()).unwrap();
        assert_eq!((r.condition, r.temp_c, r.feelslike_c, r.wind_kph), ("小雨", 8.0, 6.0, 18.0));
        assert_eq!((r.updated_at.as_str(), r.is_day), ("2026-12-24 15:00", true));
        let days: Vec<_> = r.days.iter().map(|d| (d.date.as_str(), d.condition, d.high, d.low)).collect();
        // What happens at night does not stand for the day.
        assert_eq!(days, [("2026-12-24", "小雨", Some(9.0), Some(3.0)), ("2026-12-25", "多云", Some(10.0), Some(1.0))]);
        for (code, name) in [
            ("fair_day", "晴间多云"),
            ("heavyrainshowers_day", "强阵雨"),
            ("lightsnow", "小雪"),
            ("sleet", "雨夹雪"),
            ("fog", "雾"),
        ] {
            assert_eq!(symbol(code).0, name);
        }
    }

    #[test]
    fn answers_of_services_with_a_key() {
        let day = |date: &str| {
            json!({"date": date, "day": {"maxtemp_c": 9.4, "mintemp_c": 2.1, "daily_chance_of_rain": 70,
            "daily_chance_of_snow": 0, "condition": {"text": "x", "code": 1183}}})
        };
        let payload = json!({"location": {"tz_id": "Asia/Shanghai"}, "current": {"last_updated_epoch": 1798108200, "temp_c": 8.0,
            "feelslike_c": 6.1, "humidity": 87, "wind_kph": 12.2, "is_day": 0, "condition": {"code": 1009}},
            "forecast": {"forecastday": [day("2026-12-24"), day("2026-12-25")]}});
        let r = weather_api(&payload, &place("中国", 120.9)).unwrap();
        assert_eq!((r.condition, r.is_day, r.humidity_pct, r.days.len()), ("阴", false, 87.0, 2));
        assert_eq!((r.days[0].condition, r.days[0].rain), ("小雨", Some(70.0)));

        let value = |v: f64, unit: &str| json!({"value": v, "unit": unit});
        let half = |chance: f64, code: &str| json!({"condition": {"text": "x", "code": code}, "precipitation": {"probability": chance}});
        let now = json!({"validTime": "2026-12-24T10:15Z", "condition": {"text": "霾", "code": "502"}, "temperature": value(8.0, "°C"),
            "feelsLike": value(6.0, "°C"), "humidity": 0.87, "wind": {"speed": value(2.5, "m/s"), "scale": 2}});
        let daily = json!({"days": [{"forecastStartTime": "2026-12-23T16:00Z", "forecastEndTime": "2026-12-24T16:00Z",
            "temperatureMax": value(9.0, "°C"), "temperatureMin": value(6.0, "°C"), "daytime": half(0.2, "104"), "nighttime": half(0.86, "305")}]});
        let r = qweather(&now, &daily, &place("中国", 120.9)).unwrap();
        assert_eq!((r.condition, r.humidity_pct, r.wind_kph, r.is_day), ("霾", 87.0, 9.0, false));
        assert_eq!((r.days[0].date.as_str(), r.days[0].condition, r.days[0].rain), ("2026-12-24", "阴", Some(86.0)));

        let payload = json!({"server_time": 1798108200, "timezone": "Asia/Shanghai", "result": {"realtime": {"temperature": 8.1,
            "apparent_temperature": 5.9, "humidity": 0.9, "skycon": "PARTLY_CLOUDY_NIGHT", "wind": {"speed": 11.0, "direction": 3.0}},
            "daily": {"temperature": [{"date": "2026-12-24T00:00+08:00", "max": 9.0, "min": 5.0}],
                "skycon": [{"date": "2026-12-24T00:00+08:00", "value": "LIGHT_RAIN"}], "precipitation": [{"probability": 80}]}}});
        let r = caiyun(&payload, &place("中国", 120.9)).unwrap();
        assert_eq!((r.condition, r.is_day, r.humidity_pct), ("多云", false, 90.0));
        assert_eq!((r.days[0].date.as_str(), r.days[0].condition, r.days[0].rain), ("2026-12-24", "小雨", Some(80.0)));
        // Nothing is made up when a service answers something else.
        for answer in [json!({}), json!({"error": {"code": 2006}}), json!({"status": "failed"}), json!([])] {
            let p = place("中国", 120.9);
            assert!(
                weather_api(&answer, &p).is_none()
                    && caiyun(&answer, &p).is_none()
                    && qweather(&answer, &answer, &p).is_none()
            );
            assert!(met_norway(&answer, &p, Timestamp::now()).is_none() && open_meteo(&answer, &p).is_none());
        }
    }
}
