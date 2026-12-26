//! The services that weather and prices come from: which there are, which one
//! is asked first, their keys, and how they have been doing.
//!
//! Every kind of data has several services. The preferred one is asked first.
//! If it does not answer, the others take its place, so that a page never
//! depends on a single one.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::Config;
use crate::util::{self, Fail, Res, input, is_token};

/// A service that failed is asked last for this long.
const REST: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Weather,
    /// Shares, funds and indexes.
    Shares,
    /// Currencies, metals and other futures.
    Rates,
    Coins,
}

pub struct Source {
    pub kind: Kind,
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// Where it introduces itself and hands out keys.
    pub site: &'static str,
    /// What its key is called; empty if it needs none.
    pub key: &'static str,
    /// Every account has an address of its own.
    pub host: bool,
}

const fn free(kind: Kind, id: &'static str, name: &'static str, about: &'static str, site: &'static str) -> Source {
    Source { kind, id, name, about, site, key: "", host: false }
}

/// In the order in which they stand in for each other.
pub static SOURCES: [Source; 12] = [
    free(Kind::Weather, "open-meteo", "Open-Meteo", "全球，实况与 10 天预报，含降水概率", "https://open-meteo.com"),
    free(Kind::Weather, "met-norway", "挪威气象局 MET", "全球，实况与 10 天预报", "https://api.met.no"),
    Source {
        kind: Kind::Weather,
        id: "weatherapi",
        name: "WeatherAPI.com",
        about: "全球，实况与逐日预报，天数取决于套餐",
        site: "https://www.weatherapi.com",
        key: "API Key",
        host: false,
    },
    Source {
        kind: Kind::Weather,
        id: "qweather",
        name: "和风天气",
        about: "国内到区县，实况与 10 天预报",
        site: "https://console.qweather.com",
        key: "API KEY",
        host: true,
    },
    Source {
        kind: Kind::Weather,
        id: "caiyun",
        name: "彩云天气",
        about: "国内，融合雷达数据的实况与预报",
        site: "https://platform.caiyunapp.com",
        key: "令牌（Token）",
        host: false,
    },
    free(Kind::Shares, "tencent", "腾讯财经", "沪深京、港股、美股、基金和指数，含分时走势", "https://gu.qq.com"),
    free(Kind::Shares, "sina", "新浪财经", "沪深京、港股、美股、基金和指数", "https://finance.sina.com.cn"),
    free(Kind::Rates, "tencent", "腾讯财经", "外汇、贵金属和国际期货", "https://gu.qq.com"),
    free(Kind::Rates, "sina", "新浪财经", "外汇、贵金属和国际期货，含走势", "https://finance.sina.com.cn"),
    free(Kind::Coins, "binance", "Binance", "USDT 交易对，含走势", "https://www.binance.com"),
    free(Kind::Coins, "okx", "OKX", "USDT 交易对，含走势", "https://www.okx.com"),
    free(Kind::Coins, "gate", "Gate", "USDT 交易对，含走势", "https://www.gate.com"),
];

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Weather, Kind::Shares, Kind::Rates, Kind::Coins];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Weather => "weather",
            Kind::Shares => "shares",
            Kind::Rates => "rates",
            Kind::Coins => "coins",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Weather => "天气",
            Kind::Shares => "股票、基金和指数",
            Kind::Rates => "外汇、贵金属和期货",
            Kind::Coins => "加密货币",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    pub fn has(self, id: &str) -> bool {
        self.sources().any(|s| s.id == id)
    }

    fn sources(self) -> impl Iterator<Item = &'static Source> {
        SOURCES.iter().filter(move |s| s.kind == self)
    }

    /// The service the user prefers.
    pub fn preferred(self, config: &Config) -> &str {
        match self {
            Kind::Weather => &config.weather_source,
            Kind::Shares => &config.share_source,
            Kind::Rates => &config.rate_source,
            Kind::Coins => &config.coin_source,
        }
    }
}

/// What one service needs from its user.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Access {
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
}

struct Health {
    at: Instant,
    took: Duration,
    /// Empty if it answered.
    problem: String,
}

pub struct Sources {
    file: PathBuf,
    access: Mutex<BTreeMap<String, Access>>,
    health: Mutex<HashMap<(Kind, &'static str), Health>>,
}

impl Sources {
    pub fn new(file: PathBuf) -> Self {
        let access = fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self { file, access: Mutex::new(access), health: Mutex::default() }
    }

    pub fn access(&self, id: &str) -> Access {
        self.access.lock().get(id).cloned().unwrap_or_default()
    }

    pub fn secrets(&self) -> Vec<String> {
        self.access.lock().values().map(|a| a.key.clone()).collect()
    }

    fn is_ready(&self, source: &Source) -> bool {
        let access = self.access(source.id);
        (source.key.is_empty() || !access.key.is_empty()) && (!source.host || !access.host.is_empty())
    }

    /// Those of a kind that can be asked at all.
    pub fn ready(&self, kind: Kind) -> Vec<&'static Source> {
        kind.sources().filter(|s| self.is_ready(s)).collect()
    }

    /// Services to ask, one after another until one answers.
    pub fn order(&self, kind: Kind, config: &Config) -> Vec<&'static Source> {
        let mut order = self.ready(kind);
        let first = kind.preferred(config);
        // Of the others, one with a key was chosen by the user as well.
        order.sort_by_key(|s| (s.id != first, s.key.is_empty()));
        let health = self.health.lock();
        let rests =
            |s: &Source| health.get(&(kind, s.id)).is_some_and(|h| !h.problem.is_empty() && h.at.elapsed() < REST);
        order.sort_by_key(|s| rests(s));
        order
    }

    /// Remember how a service did. An empty `problem` means that it answered.
    pub fn note(&self, kind: Kind, id: &'static str, started: Instant, problem: &str) {
        let health = Health { at: Instant::now(), took: started.elapsed(), problem: problem.to_string() };
        self.health.lock().insert((kind, id), health);
    }

    /// Check what the page sent for a service. An empty key keeps the saved one.
    pub fn check(&self, id: &str, data: &Value) -> Res<(&'static Source, Access)> {
        let source = SOURCES.iter().find(|s| s.id == id && !s.key.is_empty());
        let Some(source) = source else { return input("这个数据源不需要密钥。") };
        let text = |name: &str| data[name].as_str().unwrap_or("").trim().to_string();
        let mut access = Access { key: text("key"), host: text("host") };
        let saved = self.access(id);
        if source.host {
            let host = access.host.trim_start_matches("https://").trim_end_matches('/').to_ascii_lowercase();
            let label = |part: &str| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            };
            // The key must only ever reach this company.
            let own = [".qweatherapi.com", ".qweather.com"].iter().any(|end| host.ends_with(end));
            if !own || !host.split('.').all(label) {
                return input("请填写控制台“设置”里的 API Host，例如 abcxyz.qweatherapi.com。");
            }
            access.host = host;
        }
        if access.key.is_empty() {
            access.key = saved.key;
        }
        if !is_token(&access.key, 512) || access.key.contains(['/', '?', '#', '&', '%']) {
            return input(format!("请填写{}的{}。", source.name, source.key));
        }
        Ok((source, access))
    }

    pub fn save(&self, id: &str, access: Option<Access>) -> Res<()> {
        let mut all = self.access.lock();
        let mut next = all.clone();
        match access {
            Some(access) => next.insert(id.to_string(), access),
            None => next.remove(id),
        };
        let raw = serde_json::to_vec(&next).unwrap_or_default();
        util::write_private(&self.file, &raw).map_err(|_| Fail::Io("无法保存数据源的密钥。".into()))?;
        *all = next;
        // Others take these two locks the other way round.
        drop(all);
        self.health.lock().retain(|(_, known), _| *known != id);
        Ok(())
    }

    /// All services in groups, for the page. Keys are never part of it.
    pub fn public(&self, config: &Config) -> Value {
        let groups = Kind::ALL.map(|kind| {
            let order = self.order(kind, config);
            let health = self.health.lock();
            let sources: Vec<Value> = kind
                .sources()
                .map(|s| {
                    let access = self.access.lock().get(s.id).cloned().unwrap_or_default();
                    let health = health.get(&(kind, s.id));
                    json!({
                        "id": s.id, "name": s.name, "about": s.about, "site": s.site, "key": s.key, "needs_host": s.host,
                        "key_set": !access.key.is_empty(), "host": access.host,
                        "ready": order.iter().any(|o| o.id == s.id),
                        "problem": health.map(|h| h.problem.as_str()),
                        "milliseconds": health.map(|h| h.took.as_millis() as u64),
                        "seconds_ago": health.map(|h| h.at.elapsed().as_secs()),
                    })
                })
                .collect();
            json!({"kind": kind.id(), "name": kind.name(), "chosen": kind.preferred(config),
                   "used": order.first().map(|s| s.id), "sources": sources})
        });
        json!(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources() -> (tempfile::TempDir, Sources, Config) {
        let dir = tempfile::tempdir().unwrap();
        let sources = Sources::new(dir.path().join(".data-keys.json"));
        (dir, sources, Config::defaults())
    }

    #[test]
    fn a_failed_service_is_asked_last_for_a_while() {
        let (_dir, s, config) = sources();
        let ids = |s: &Sources, c: &Config| s.order(Kind::Weather, c).iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(&s, &config), ["open-meteo", "met-norway"], "those without a key are left out");
        s.save("weatherapi", Some(Access { key: "abc".into(), host: String::new() })).unwrap();
        assert_eq!(ids(&s, &config), ["open-meteo", "weatherapi", "met-norway"]);
        let config = config.with(&json!({"weather_source": "weatherapi"})).unwrap();
        assert_eq!(ids(&s, &config), ["weatherapi", "open-meteo", "met-norway"]);
        s.note(Kind::Weather, "weatherapi", Instant::now(), "连接失败");
        assert_eq!(ids(&s, &config), ["open-meteo", "met-norway", "weatherapi"]);
        s.note(Kind::Weather, "weatherapi", Instant::now(), "");
        assert_eq!(ids(&s, &config)[0], "weatherapi");
        assert!(config.with(&json!({"weather_source": "nobody"})).is_err());
        assert!(config.with(&json!({"coin_source": "sina"})).is_err());
    }

    #[test]
    fn keys_stay_private_and_with_their_service() {
        let (dir, s, config) = sources();
        let refused = |id: &str, data: Value| s.check(id, &data).is_err();
        assert!(refused("open-meteo", json!({"key": "x"})) && refused("weatherapi", json!({"key": ""})));
        assert!(refused("caiyun", json!({"key": "a/../b"})), "the token becomes a part of the address");
        for host in ["", "example.com", "evil.com/.qweatherapi.com", "x@y.qweatherapi.com", "a..qweatherapi.com"] {
            assert!(refused("qweather", json!({"key": "abc", "host": host})), "{host}");
        }
        let given = json!({"key": "secret-key", "host": "https://h2a9.xy.qweatherapi.com/"});
        let (source, access) = s.check("qweather", &given).unwrap();
        assert_eq!((source.name, access.host.as_str()), ("和风天气", "h2a9.xy.qweatherapi.com"));
        s.save("qweather", Some(access)).unwrap();
        assert!(!s.public(&config).to_string().contains("secret-key"));
        assert_eq!(s.secrets(), ["secret-key"]);
        // Without a new key the saved one stays.
        let (_, again) = s.check("qweather", &json!({"host": "b.qweatherapi.com"})).unwrap();
        assert_eq!((again.key.as_str(), again.host.as_str()), ("secret-key", "b.qweatherapi.com"));
        let read = Sources::new(dir.path().join(".data-keys.json"));
        assert_eq!(read.access("qweather").key, "secret-key");
        s.save("qweather", None).unwrap();
        assert!(s.secrets().is_empty());
    }

    #[test]
    fn saving_and_showing_do_not_wait_for_each_other() {
        let (_dir, s, config) = sources();
        let access = Access { key: "abc".into(), host: String::new() };
        std::thread::scope(|scope| {
            scope.spawn(|| (0..40).for_each(|_| s.save("caiyun", Some(access.clone())).unwrap()));
            scope.spawn(|| (0..4000).for_each(|_| drop(s.public(&config))));
            scope.spawn(|| (0..4000).for_each(|_| s.note(Kind::Weather, "caiyun", Instant::now(), "x")));
        });
        assert!(s.ready(Kind::Weather).iter().any(|s| s.id == "caiyun"));
    }
}
