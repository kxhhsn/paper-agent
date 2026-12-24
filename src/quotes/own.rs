//! Prices from an address of the user's own: any service that answers with
//! JSON, for example a paid market service, a fund or a shop.
//!
//! Such a service only knows the price of now, so its course is recorded here
//! while the program runs.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{History, Quote, Record, WINDOW, chart_points};
use crate::http::Http;
use crate::queries::{self, Query, pick};
use crate::util::{self, Fail, Res, chars, input, printable, unix_now};

/// Start of the identifiers these prices have among the others.
pub const PREFIX: &str = "own-";
const MAX: usize = 20;
/// Seconds between two requests that can be chosen.
const PACES: [u64; 6] = [30, 60, 300, 900, 3600, 21_600];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Own {
    /// The address; its `path` leads to the price.
    #[serde(flatten)]
    pub query: Query,
    /// Path to the change in percent, if there is one.
    pub change: String,
    pub unit: String,
    pub every: u64,
}

#[derive(Default)]
struct Known {
    asked: Option<Instant>,
    quote: Option<Quote>,
    course: Vec<Record>,
    problem: String,
}

pub struct Store {
    file: PathBuf,
    items: Mutex<Option<Vec<Own>>>,
    known: Mutex<HashMap<String, Known>>,
}

/// `1,526.75`, `0.35%` and plain numbers.
fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.replace([',', ' ', '%', '￥', '¥', '$'], "").parse().ok(),
        _ => None,
    };
    number.filter(|n| n.is_finite())
}

/// Check what the page sent. `old` is the saved one it replaces.
pub fn check(item: &Value, old: Option<&Own>) -> Res<Own> {
    let mut query = queries::check(item, old.map(|o| &o.query))?;
    if !query.is_fixed() {
        return input("行情的网址里不能有需要填写的部分。");
    }
    if query.id.strip_prefix(PREFIX).is_none() {
        query.id = format!("{PREFIX}{}", query.id);
    }
    (query.model_enabled, query.trigger, query.template) = (false, String::new(), String::new());
    if chars(&query.name) > 20 {
        return input("行情名称最多二十个字。");
    }
    let text = |name: &str| item[name].as_str().unwrap_or("").trim().to_string();
    let (change, unit) = (text("change"), text("unit"));
    if !queries::is_path(&change) {
        return input("涨跌幅的取值位置无效，请重新选择。");
    }
    if chars(&unit) > 12 || !printable(&unit) {
        return input("单位最多十二个字。");
    }
    let every = item["every"].as_u64().or_else(|| item["every"].as_str()?.parse().ok()).unwrap_or(60);
    if !PACES.contains(&every) {
        return input("更新间隔无效。");
    }
    Ok(Own { query, change, unit, every })
}

impl Own {
    pub fn id(&self) -> &str {
        &self.query.id
    }

    /// Price and change inside of an answer.
    pub fn read(&self, answer: &Value) -> Option<(f64, Option<f64>)> {
        let price = number(pick(answer, &self.query.path)?)?;
        let change = if self.change.is_empty() { None } else { pick(answer, &self.change).and_then(number) };
        Some((price, change.map(|c| (c * 100.0).round() / 100.0)))
    }

    fn quote(&self, price: f64, change: Option<f64>) -> Quote {
        let at = jiff::ZonedDateTime::now().strftime("%m-%d %H:%M").to_string();
        let value = json!({"symbol": self.id(), "name": self.query.name, "price": price, "change_percent": change,
            "currency": self.unit, "unit": "", "updated_at": at, "source": "自定义"});
        value.as_object().cloned().unwrap_or_default()
    }

    async fn ask(&self, http: &Http) -> Res<Quote> {
        let answer = self.query.fetch(http, "", &Map::new()).await?;
        let (price, change) = self
            .read(&answer)
            .ok_or_else(|| Fail::Input(format!("“{}”的结果里没有找到价格，请重新选择取值位置。", self.query.name)))?;
        Ok(self.quote(price, change))
    }
}

impl Store {
    pub fn new(file: PathBuf) -> Self {
        Self { file, items: Mutex::new(None), known: Mutex::default() }
    }

    pub fn list(&self) -> Vec<Own> {
        let read = || fs::read(&self.file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        self.items.lock().get_or_insert_with(read).clone()
    }

    pub fn find(&self, id: &str) -> Option<Own> {
        self.list().into_iter().find(|o| o.id() == id)
    }

    pub fn secrets(&self) -> Vec<String> {
        self.list().into_iter().map(|o| o.query.secret).filter(|s| !s.is_empty()).collect()
    }

    /// Everything except the credentials.
    pub fn public(&self) -> Value {
        let items = self.list().into_iter().map(|o| {
            let (set, id) = (!o.query.secret.is_empty(), o.id().to_string());
            let mut item = json!(o);
            let map = item.as_object_mut().expect("a structure");
            map.remove("secret");
            map.insert("secret_set".into(), json!(set));
            map.insert("problem".into(), json!(self.known.lock().get(&id).map_or("", |k| k.problem.as_str())));
            item
        });
        Value::Array(items.collect())
    }

    /// Add one or change the one with the same identifier.
    pub fn save(&self, item: &Value) -> Res<Own> {
        let mut items = self.list();
        let position = items.iter().position(|o| Some(o.id()) == item["id"].as_str());
        let own = check(item, position.map(|i| &items[i]))?;
        if own.query.path.is_empty() {
            return input("请先读取数据，再点选价格。");
        }
        match position {
            Some(i) => items[i] = own.clone(),
            None if items.len() >= MAX => return input(format!("最多添加 {MAX} 个自定义行情。")),
            None => items.push(own.clone()),
        }
        self.write(items)?;
        // Another address or unit: what was recorded no longer belongs here.
        self.known.lock().remove(own.id());
        Ok(own)
    }

    pub fn delete(&self, id: &str) -> Res<()> {
        self.known.lock().remove(id);
        self.write(self.list().into_iter().filter(|o| o.id() != id).collect())
    }

    fn write(&self, items: Vec<Own>) -> Res<()> {
        util::write_json(&self.file, &items).map_err(|_| Fail::Io("自定义行情保存失败。".into()))?;
        *self.items.lock() = Some(items);
        Ok(())
    }

    /// Prices of these identifiers. Each address is only asked as often as the
    /// user allows; in between the last price stays.
    pub async fn fetch(&self, http: &Http, ids: &[&str]) -> Vec<Quote> {
        let wanted: Vec<Own> = self.list().into_iter().filter(|o| ids.contains(&o.id())).collect();
        let due = |o: &&Own| {
            // A little early is better than a whole round late.
            let pause = Duration::from_secs(o.every.saturating_sub(5));
            self.known.lock().get(o.id()).and_then(|k| k.asked).is_none_or(|at| at.elapsed() >= pause)
        };
        let due: Vec<&Own> = wanted.iter().filter(due).collect();
        let answers = join_all(due.iter().map(|o| o.ask(http))).await;
        let mut known = self.known.lock();
        for (own, answer) in due.into_iter().zip(answers) {
            let entry = known.entry(own.id().to_string()).or_default();
            entry.asked = Some(Instant::now());
            match answer {
                Ok(quote) => {
                    let price = quote.get("price").and_then(Value::as_f64);
                    let now = unix_now();
                    entry.course.retain(|r| r.time.is_some_and(|t| t > now - WINDOW as f64));
                    entry.course.push(Record {
                        time: Some(now),
                        price,
                        currency: String::new(),
                        resolution: Some(own.every as f64),
                    });
                    entry.quote = Some(quote);
                    entry.problem.clear();
                }
                Err(e) => entry.problem = e.to_string(),
            }
        }
        wanted.iter().filter_map(|o| known.get(o.id())?.quote.clone()).collect()
    }

    /// What was recorded during the last day.
    pub fn history(&self, id: &str) -> History {
        let (end, every) = (unix_now() as i64, self.find(id).map(|o| o.every as f64));
        let course = self.known.lock().get(id).map(|k| k.course.clone()).unwrap_or_default();
        let points = chart_points(&course, end - WINDOW, end, every);
        History { points, status: None, window: Some((end - WINDOW, end)), stale: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_are_found_in_any_answer() {
        let item = |path: &str, change: &str| json!({"name": "金店", "url": "https://example.com/gold", "path": path, "change": change, "unit": "元/克", "every": 300});
        let own = check(&item("data.0.price", "data.0.rate"), None).unwrap();
        assert!(own.id().starts_with(PREFIX));
        let answer = json!({"data": [{"price": "1,026.50", "rate": "-0.35%"}]});
        assert_eq!(own.read(&answer), Some((1026.5, Some(-0.35))));
        assert_eq!(own.read(&json!({"data": [{"price": 7}]})), Some((7.0, None)));
        assert_eq!(own.read(&json!({"data": []})), None);
        let quote = own.quote(1026.5, Some(-0.35));
        assert_eq!((&quote["name"], &quote["currency"]), (&json!("金店"), &json!("元/克")));
        for bad in [item("data..price", ""), item("a", "b..c"), json!({"name": "", "url": "https://e.com"})] {
            assert!(check(&bad, None).is_err(), "{bad}");
        }
        assert!(check(&json!({"name": "x", "url": "https://e.com/{{city}}", "path": "a"}), None).is_err());
        assert!(check(&json!({"name": "x", "url": "https://e.com/", "path": "a", "every": 7}), None).is_err());
    }

    #[test]
    fn saved_ones_keep_their_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("quotes.json"));
        let mut item = json!({"name": "美股", "url": "https://finnhub.io/api/v1/quote?symbol=AAPL", "path": "c", "change": "dp",
            "unit": "美元", "every": "60", "header": "X-Finnhub-Token", "secret": "abc"});
        let own = store.save(&item).unwrap();
        assert!(!store.public().to_string().contains("abc") && store.secrets() == ["abc"]);
        item["id"] = json!(own.id());
        item["secret"] = json!("");
        item["name"] = json!("苹果");
        store.save(&item).unwrap();
        let again = Store::new(dir.path().join("quotes.json"));
        assert_eq!((again.list().len(), again.list()[0].query.name.as_str()), (1, "苹果"));
        assert_eq!(again.secrets(), ["abc"]);
        again.delete(own.id()).unwrap();
        assert!(again.list().is_empty());
        item["path"] = json!("");
        assert!(again.save(&item).is_err());
    }
}
