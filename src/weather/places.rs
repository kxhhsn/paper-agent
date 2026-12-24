//! From the name of a city to its coordinates.
//!
//! The free search of Open-Meteo knows Chinese cities mainly by their Latin
//! names: 昆山 alone finds a village in Fujian. So both spellings are asked
//! for, the larger place wins, and OpenStreetMap decides doubtful cases. A
//! place that was found or chosen once is kept in a file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use parking_lot::Mutex;
use percent_encoding::utf8_percent_encode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{QUERY, WeatherError, get};
use crate::http::Http;
use crate::sound::latin;
use crate::util::{self, chars, clip};

/// Below this a place may only share its name with the one that was meant.
const CLEAR: u64 = 100_000;
const KEEP: usize = 300;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    /// Province and city above it, or the country's own parts.
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub country: String,
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    population: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Place {
    /// Checked data from the page, where the user picked one of several.
    pub fn read(value: &Value) -> Option<Self> {
        let text = |name: &str| {
            let text = value[name].as_str().unwrap_or("").trim();
            util::printable(text).then(|| clip(text, 60).to_string())
        };
        let (latitude, longitude) = (value["latitude"].as_f64()?, value["longitude"].as_f64()?);
        let valid = latitude.abs() <= 90.0 && longitude.abs() <= 180.0;
        let name = text("name").filter(|n| valid && !n.is_empty())?;
        Some(Self { name, region: text("region")?, country: text("country")?, latitude, longitude, population: 0 })
    }

    fn is_near(&self, other: &Self) -> bool {
        (self.latitude - other.latitude).abs() < 0.25 && (self.longitude - other.longitude).abs() < 0.25
    }
}

pub struct Places {
    file: PathBuf,
    known: Mutex<Option<BTreeMap<String, Place>>>,
}

impl Places {
    pub fn new(file: PathBuf) -> Self {
        Self { file, known: Mutex::new(None) }
    }

    fn with<T>(&self, work: impl FnOnce(&mut BTreeMap<String, Place>) -> T) -> T {
        let read = || std::fs::read(&self.file).ok().and_then(|raw| serde_json::from_slice(&raw).ok());
        work(self.known.lock().get_or_insert_with(|| read().unwrap_or_default()))
    }

    pub fn known(&self, city: &str) -> Option<Place> {
        self.with(|known| known.get(city).cloned())
    }

    pub fn keep(&self, city: &str, place: Place) {
        let known = self.with(|known| {
            if known.len() >= KEEP {
                known.clear();
            }
            known.insert(city.to_string(), place);
            known.clone()
        });
        if let Err(e) = util::write_json(&self.file, &known) {
            log::warn!("无法保存城市位置：{e}");
        }
    }

    /// The place a name most likely means.
    pub async fn find(&self, http: &Http, city: &str) -> Result<Place, WeatherError> {
        if let Some(place) = self.known(city) {
            return Ok(place);
        }
        let place = search(http, city, false).await?.into_iter().next();
        let place = place.ok_or_else(|| WeatherError(format!("没有找到“{city}”，请说得更完整一些。")))?;
        self.keep(city, place.clone());
        Ok(place)
    }
}

const PROVINCES: [&str; 34] = [
    "北京",
    "天津",
    "上海",
    "重庆",
    "河北",
    "山西",
    "辽宁",
    "吉林",
    "黑龙江",
    "江苏",
    "浙江",
    "安徽",
    "福建",
    "江西",
    "山东",
    "河南",
    "湖北",
    "湖南",
    "广东",
    "海南",
    "四川",
    "贵州",
    "云南",
    "陕西",
    "甘肃",
    "青海",
    "台湾",
    "内蒙古",
    "广西",
    "西藏",
    "宁夏",
    "新疆",
    "香港",
    "澳门",
];

/// The name without what kind of place it is, if enough is left.
fn short(name: &str) -> &str {
    let bare = ["新区", "市", "县", "区"].iter().find_map(|s| name.strip_suffix(s)).unwrap_or(name);
    if chars(bare) >= 2 || !is_chinese(name) { bare } else { name }
}

/// Split 江苏省昆山市 into a province and the name of the city itself.
fn split(city: &str) -> (Option<&'static str>, String) {
    let mut province = None;
    let mut rest = city;
    for name in PROVINCES {
        if let Some(tail) = city.strip_prefix(name) {
            let tail = ["壮族自治区", "回族自治区", "维吾尔自治区", "自治区", "特别行政区", "省", "市"]
                .iter()
                .find_map(|s| tail.strip_prefix(s))
                .unwrap_or(tail)
                .trim_start();
            if !tail.is_empty() {
                (province, rest) = (Some(name), tail);
            }
            break;
        }
    }
    // 泰州市兴化市 names a city below another one; the last part is meant.
    let last = match short(rest).rsplit_once('市') {
        Some((_, inner)) if chars(inner) >= 2 => inner,
        _ => short(rest),
    };
    (province, last.to_string())
}

fn is_chinese(text: &str) -> bool {
    text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// Places with this name, the likeliest first. With `all` the user is going to
/// choose, so every source is asked.
pub async fn search(http: &Http, city: &str, all: bool) -> Result<Vec<Place>, WeatherError> {
    let city = city.trim();
    if city.is_empty() || chars(city) > 60 {
        return Err(WeatherError("请提供有效的城市名称。".into()));
    }
    let (province, name) = split(city);
    let chinese = is_chinese(&name);
    let spelled = latin(&name);
    let ask_spelled = chinese && !spelled.is_empty();
    let (written, spelled) = tokio::join!(meteo(http, &name), async {
        if ask_spelled { meteo(http, &spelled).await } else { Ok(Value::Null) }
    });
    let reachable = written.is_ok() || spelled.is_ok();
    let mut found = Vec::new();
    for payload in [written, spelled].into_iter().flatten() {
        found.extend(read_meteo(&payload, &name));
    }
    let mut found = rank(found, province, chinese);
    let sure = found.first().is_some_and(|p| {
        p.population >= CLEAR
            && (!chinese || p.country == "中国" || province.is_some())
            && province.is_none_or(|q| p.region.starts_with(q))
    });
    if all || !sure {
        match street_map(http, city).await {
            Ok(payload) => {
                // Its first answer is the best known place of that name.
                let more = read_street_map(&payload, &name);
                let mut merged: Vec<Place> = Vec::new();
                let (first, second) = if sure { (found, more) } else { (more, found) };
                for place in first.into_iter().chain(second) {
                    if !merged.iter().any(|p| p.is_near(&place)) {
                        merged.push(place);
                    }
                }
                found = merged;
            }
            Err(e) if !reachable => return Err(e),
            Err(_) => {}
        }
    }
    found.truncate(8);
    Ok(found)
}

async fn meteo(http: &Http, name: &str) -> Result<Value, WeatherError> {
    let name = utf8_percent_encode(name, QUERY);
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={name}&count=30&language=zh&format=json");
    match get(http, &url, None).await? {
        (200, payload) => Ok(payload),
        (status, _) => Err(WeatherError(format!("天气服务请求失败（HTTP {status}）。"))),
    }
}

/// Rows whose name is the wanted one, written or spelled.
fn read_meteo(payload: &Value, name: &str) -> Vec<Place> {
    let wanted = latin(name);
    let row = |r: &Value| {
        let label = r["name"].as_str()?;
        // Airports and hills carry the name of their town.
        let inhabited = r["feature_code"].as_str().is_some_and(|c| c.starts_with("PPL"));
        let same = if is_chinese(label) { short(label) == name } else { latin(label) == wanted };
        if !inhabited || !same {
            return None;
        }
        let text = |field: &str| r[field].as_str().unwrap_or("").to_string();
        let (first, second) = (text("admin1"), text("admin2"));
        let region = if second.is_empty() || first.contains(&second) || second.contains(&first) {
            first
        } else {
            format!("{first} {second}")
        };
        Some(Place {
            // The user's own spelling is easier to recognise than Latin letters.
            name: if is_chinese(name) { name.to_string() } else { label.to_string() },
            region,
            country: text("country"),
            latitude: r["latitude"].as_f64()?,
            longitude: r["longitude"].as_f64()?,
            population: r["population"].as_u64().unwrap_or(0),
        })
    };
    payload["results"].as_array().into_iter().flatten().filter_map(row).collect()
}

fn rank(mut found: Vec<Place>, province: Option<&str>, chinese: bool) -> Vec<Place> {
    let home = |p: &Place| chinese && ["中国", "台湾", "香港", "澳门"].iter().any(|c| p.country.contains(c));
    found
        .sort_by_key(|p| std::cmp::Reverse((province.is_some_and(|q| p.region.starts_with(q)), home(p), p.population)));
    let mut kept: Vec<Place> = Vec::new();
    for place in found {
        if !kept.iter().any(|p| p.is_near(&place)) {
            kept.push(place);
        }
    }
    kept
}

async fn street_map(http: &Http, city: &str) -> Result<Value, WeatherError> {
    let city = utf8_percent_encode(city, QUERY);
    let url =
        format!("https://nominatim.openstreetmap.org/search?q={city}&format=jsonv2&limit=8&accept-language=zh-CN");
    match get(http, &url, None).await? {
        (200, payload) => Ok(payload),
        (status, _) => Err(WeatherError(format!("地点查询失败（HTTP {status}）。"))),
    }
}

/// One of several spellings such as `大倫敦;大伦敦`, preferably the simplified.
fn simplified(text: &str) -> &str {
    let common = |part: &str| {
        let (raw, ..) = encoding_rs::GBK.encode(part);
        // Simplified characters stand in the first part of this table.
        raw.chunks(2).all(|b| b.len() < 2 || b[0] < 0x80 || (b[0] >= 0xb0 && b[1] >= 0xa1))
    };
    let parts = || text.split([';', '/']).map(str::trim).filter(|p| !p.is_empty());
    parts().find(|p| common(p)).or(parts().next()).unwrap_or(text)
}

fn read_street_map(payload: &Value, name: &str) -> Vec<Place> {
    let row = |r: &Value| {
        let settled = matches!(r["category"].as_str(), Some("boundary" | "place"));
        let kind = r["addresstype"].as_str().unwrap_or("");
        let known = [
            "city",
            "town",
            "county",
            "district",
            "city_district",
            "suburb",
            "village",
            "state",
            "province",
            "municipality",
            "region",
            "island",
            "state_district",
        ];
        if !settled || !known.contains(&kind) {
            return None;
        }
        let number = |field: &str| r[field].as_str().and_then(|t| t.parse::<f64>().ok());
        let mut parts: Vec<&str> = r["display_name"].as_str()?.split(", ").map(simplified).collect();
        parts.retain(|p| !p.chars().next().is_some_and(|c| c.is_ascii_digit()));
        let country = if parts.len() > 1 { parts.pop()? } else { "" };
        let above: Vec<&str> = parts.iter().skip(1).rev().take(2).copied().collect();
        // 大伦敦 and 东京都 are what people call 伦敦 and 东京.
        let found = short(simplified(r["name"].as_str().filter(|n| !n.is_empty())?));
        let meant = is_chinese(name) && (found.contains(name) || latin(found) == latin(name));
        Some(Place {
            name: if meant && chars(found) <= chars(name) + 1 { name } else { found }.to_string(),
            region: above.join(" "),
            country: country.to_string(),
            latitude: number("lat")?,
            longitude: number("lon")?,
            population: 0,
        })
    };
    payload.as_array().into_iter().flatten().filter_map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_are_split() {
        for (city, province, name) in [
            ("江苏省昆山市", Some("江苏"), "昆山"),
            ("江苏昆山", Some("江苏"), "昆山"),
            ("上海", None, "上海"),
            ("上海浦东新区", Some("上海"), "浦东"),
            ("江苏省泰州市兴化市", Some("江苏"), "兴化"),
            ("泰州市兴化市", None, "兴化"),
            ("湖南新化县", Some("湖南"), "新化"),
            ("吉林市", None, "吉林"),
            ("赵县", None, "赵县"),
            ("London", None, "London"),
        ] {
            assert_eq!(split(city), (province, name.to_string()), "{city}");
        }
    }

    #[test]
    fn the_city_wins_over_the_village() {
        let row = |name: &str, admin: &str, country: &str, people: Value, at: f64| {
            json!({"name": name, "admin1": admin, "admin2": "x市", "country": country, "feature_code": "PPLA3",
                "population": people, "latitude": at, "longitude": 100.0})
        };
        let mut airport = row("Kunshan", "江苏", "中国", json!(9_000_000), 50.0);
        airport["feature_code"] = json!("AIRP");
        let payload = json!({"results": [row("昆山", "福建省", "中国", Value::Null, 25.0),
            row("Kunshan", "江苏", "中国", json!(2_092_496), 31.38), row("Kunshan", "江苏", "中国", Value::Null, 31.4),
            row("Kunshanzhen", "江苏", "中国", json!(5_000_000), 33.0), airport]});
        let found = rank(read_meteo(&payload, "昆山"), None, true);
        assert_eq!((found[0].name.as_str(), found[0].region.as_str(), found.len()), ("昆山", "江苏 x市", 2));
        let found = rank(read_meteo(&payload, "昆山"), Some("福建"), true);
        assert!(found[0].region.starts_with("福建"));
    }

    #[test]
    fn street_map_answers() {
        let payload = json!([
            {"category": "boundary", "addresstype": "city", "name": "昆山市", "lat": "31.38", "lon": "120.97",
             "display_name": "昆山市, 苏州市, 江苏省, 215300, 中国"},
            {"category": "natural", "addresstype": "peak", "name": "昆山", "lat": "31.1", "lon": "118.9", "display_name": "昆山, 中国"},
            {"category": "place", "addresstype": "city", "name": "新加坡", "lat": "1.3", "lon": "103.8", "display_name": "新加坡"}]);
        let found = read_street_map(&payload, "昆山");
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].name.as_str(), found[0].region.as_str(), found[0].country.as_str()),
            ("昆山", "江苏省 苏州市", "中国")
        );
        assert_eq!((found[1].name.as_str(), found[1].region.as_str(), found[1].country.as_str()), ("新加坡", "", ""));
    }

    #[test]
    fn spellings_of_the_street_map() {
        assert_eq!(simplified("大倫敦;大伦敦"), "大伦敦");
        assert_eq!(simplified("纽约;紐約"), "纽约");
        assert_eq!(simplified("臺灣"), "臺灣");
        let row = |name: &str| {
            json!([{"category": "boundary", "addresstype": "city", "name": name, "lat": "1", "lon": "2",
            "display_name": format!("{name}, 英国;英國")}])
        };
        let name = |given: &str, asked: &str| read_street_map(&row(given), asked)[0].name.clone();
        assert_eq!(name("大倫敦;大伦敦", "伦敦"), "伦敦");
        assert_eq!(name("东京都/東京都", "东京"), "东京");
        assert_eq!(name("臺北市", "台北"), "台北");
        assert_eq!(name("新化镇", "兴化"), "新化镇");
        assert_eq!(read_street_map(&row("x"), "x")[0].country, "英国");
    }

    #[test]
    fn choices_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let places = Places::new(dir.path().join("places.json"));
        let place = Place::read(
            &json!({"name": "昆山", "region": "江苏", "country": "中国", "latitude": 31.4, "longitude": 121.0}),
        );
        places.keep("昆山", place.unwrap());
        assert_eq!(Places::new(dir.path().join("places.json")).known("昆山").unwrap().region, "江苏");
        assert!(Place::read(&json!({"name": "x", "latitude": 91, "longitude": 0})).is_none());
        assert!(Place::read(&json!({"name": "", "latitude": 1, "longitude": 0})).is_none());
    }
}
