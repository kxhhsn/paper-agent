//! The user's own web addresses that the assistant may ask: a price, a sensor,
//! a switch of the home automation.
//!
//! A `{{name}}` in the address or the body is filled in for every question. A
//! model decides what goes there; `{{query}}` is the whole question and works
//! without a model as well.

use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use parking_lot::Mutex;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::http::{self, Http};
use crate::render::pages::number;
use crate::urls;
use crate::util::{self, Fail, Res, chars, clip, input};

const QUERY: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
const LIMIT: usize = 1024 * 1024;
const MAX: usize = 40;
/// Longest answer that is handed to a model.
const RESULT: usize = 4000;

/// `{{city}}` or `{{city:name of the city}}`.
static PLACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*([A-Za-z_][A-Za-z0-9_]{0,31})\s*(?::([^{}]{0,120}))?\}\}").expect("valid"));

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Query {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Phrases that ask this address without a model.
    pub trigger: String,
    /// `GET` or `POST`.
    pub method: String,
    pub url: String,
    pub body: String,
    /// Dotted path to the value inside the answer; empty means all of it.
    pub path: String,
    pub template: String,
    pub header: String,
    pub secret: String,
    /// A model may use this address.
    pub model_enabled: bool,
}

/// What an address answered.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Ready to be spoken.
    Sentence(String),
    /// Data that a model has to put into words.
    Data(String),
}

pub struct Queries {
    file: PathBuf,
    items: Mutex<Option<Vec<Query>>>,
}

impl Queries {
    pub fn new(file: PathBuf) -> Self {
        Self { file, items: Mutex::new(None) }
    }

    pub fn list(&self) -> Vec<Query> {
        let read = || fs::read(&self.file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        self.items.lock().get_or_insert_with(read).clone()
    }

    pub fn find(&self, id: &str) -> Option<Query> {
        self.list().into_iter().find(|q| q.id == id)
    }

    /// Everything except the credentials.
    pub fn public(&self) -> Value {
        let items = self.list().into_iter().map(|q| {
            let set = !q.secret.is_empty();
            let mut item = json!(q);
            let map = item.as_object_mut().expect("a structure");
            map.remove("secret");
            map.insert("secret_set".into(), json!(set));
            map.insert("card".into(), json!(q.is_card()));
            item
        });
        Value::Array(items.collect())
    }

    pub fn secrets(&self) -> Vec<String> {
        self.list().into_iter().map(|q| q.secret).filter(|s| !s.is_empty()).collect()
    }

    /// Add an address or change the one with the same identifier.
    pub fn save(&self, item: &Value) -> Res<Query> {
        let mut items = self.list();
        let position = items.iter().position(|q| Some(q.id.as_str()) == item["id"].as_str());
        let query = check(item, position.map(|i| &items[i]))?;
        match position {
            Some(i) => items[i] = query.clone(),
            None if items.len() >= MAX => return input(format!("最多添加 {MAX} 个接口。")),
            None => items.push(query.clone()),
        }
        self.write(items)?;
        Ok(query)
    }

    pub fn delete(&self, id: &str) -> Res<()> {
        self.write(self.list().into_iter().filter(|q| q.id != id).collect())
    }

    fn write(&self, items: Vec<Query>) -> Res<()> {
        util::write_json(&self.file, &items).map_err(|_| Fail::Io("接口保存失败。".into()))?;
        *self.items.lock() = Some(items);
        Ok(())
    }

    /// The first address whose phrase appears in the sentence and that can be
    /// asked without a model.
    pub fn triggered(&self, text: &str) -> Option<Query> {
        let separators = ['，', ',', '、', ';', '；'];
        let says = |q: &Query| q.trigger.split(separators).any(|t| !t.trim().is_empty() && text.contains(t.trim()));
        self.list().into_iter().find(|q| says(q) && q.is_simple())
    }
}

/// Check a submitted address. `old` is the saved one it replaces. A test of an
/// address that is not saved yet goes through this as well.
pub fn check(item: &Value, old: Option<&Query>) -> Res<Query> {
    if !item.is_object() {
        return input("接口配置无效。");
    }
    let id = match item["id"].as_str().unwrap_or("") {
        "" => util::random_hex(6),
        id if id.len() <= 80 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') => id.into(),
        _ => return input("接口标识无效。"),
    };
    let field = |name: &str, limit: usize| -> Res<String> {
        match item.get(name).map_or(Some(""), Value::as_str) {
            Some(text) if chars(text) <= limit && !text.contains(['\n', '\r']) => Ok(text.trim().to_string()),
            _ => input("接口的内容过长或含有换行。"),
        }
    };
    let body = item["body"].as_str().unwrap_or("").trim();
    if chars(body) > 4000 {
        return input("请求内容最多 4000 字。");
    }
    let method = if item["method"] == "POST" { "POST" } else { "GET" };
    // Any placeholder may stand for a number, inside of a text as well.
    if method == "POST"
        && body.starts_with(['{', '['])
        && serde_json::from_str::<Value>(&PLACE.replace_all(body, "0")).is_err()
    {
        return input("提交的内容不是有效的 JSON，请检查括号、引号和逗号。");
    }
    let mut query = Query {
        id,
        name: field("name", 80)?,
        description: field("description", 300)?,
        trigger: field("trigger", 200)?,
        method: method.into(),
        url: field("url", 2000)?,
        body: if method == "POST" { body.to_string() } else { String::new() },
        path: field("path", 200)?,
        template: field("template", 500)?,
        header: field("header", 80)?,
        secret: String::new(),
        model_enabled: item["model_enabled"] != false,
    };
    if query.name.is_empty() || query.url.is_empty() {
        return input("请填写接口的名称和网址。");
    }
    if !query.template.is_empty() && !query.template.contains("{value}") {
        return input("播报的句子里要有 {value}，查询结果会放在那里。");
    }
    // Placeholders are no valid part of an address, but the result will be.
    urls::custom_query(&PLACE.replace_all(&query.url, "x"))?;
    if !is_path(&query.path) {
        return input("取值位置无效，请先发送请求，再从结果中选择。");
    }
    if !query.header.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return input("请求头名称无效。");
    }
    let secret = item.get("secret").map_or(Some(""), Value::as_str);
    let secret = secret.filter(|s| s.len() <= 2048 && !s.contains(['\n', '\r']));
    let Some(secret) = secret else { return input("接口密钥无效。") };
    query.secret = secret.trim().to_string();
    if query.secret.is_empty()
        && item["clear_secret"] != true
        && let Some(previous) = old.filter(|q| !q.secret.is_empty())
    {
        // A saved credential never follows to another address.
        if previous.header != query.header || host(&previous.url) != host(&query.url) {
            return input("换了网址或请求头，请重新填写密钥。");
        }
        query.secret = previous.secret.clone();
    }
    if !query.secret.is_empty() && query.header.is_empty() {
        query.header = "Authorization".into();
    }
    Ok(query)
}

/// A dotted path to a value, or nothing for the whole answer.
pub fn is_path(path: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-' || c == ' ';
    path.is_empty() || (chars(path) <= 200 && path.split('.').all(|p| !p.is_empty() && p.chars().all(word)))
}

/// The value a path leads to.
pub fn pick<'a>(data: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').filter(|p| !p.is_empty()).try_fold(data, |value, part| match value {
        Value::Array(list) => list.get(part.parse::<usize>().ok()?),
        other => other.get(part),
    })
}

fn host(url: &str) -> Option<String> {
    urls::Parts::split(url).map(|p| format!("{}://{}", p.scheme, p.netloc))
}

impl Query {
    /// Names of the placeholders with their explanations.
    fn places(&self) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = Vec::new();
        for place in PLACE.captures_iter(&self.url).chain(PLACE.captures_iter(&self.body)) {
            let about = place.get(2).map_or("", |m| m.as_str().trim()).to_string();
            match found.iter_mut().find(|(name, _)| name == &place[1]) {
                Some(known) if known.1.is_empty() => known.1 = about,
                Some(_) => {}
                None => found.push((place[1].to_string(), about)),
            }
        }
        found
    }

    /// The address is the same every time.
    pub fn is_fixed(&self) -> bool {
        self.places().is_empty()
    }

    /// Nothing has to be found out before it can be asked.
    pub fn is_simple(&self) -> bool {
        self.places().iter().all(|(name, _)| name == "query")
    }

    /// Asking it twice changes nothing.
    pub fn is_read_only(&self) -> bool {
        self.method != "POST"
    }

    /// Whether it can be asked again and again to show its value.
    pub fn is_card(&self) -> bool {
        self.is_fixed() && self.is_read_only()
    }

    /// Name under which a model sees this address. It changes with the
    /// configuration, which revokes choices made for an earlier version.
    pub fn alias(&self) -> String {
        let identity = json!([self.id, self.name, self.description, self.method, self.url, self.body, self.path]);
        format!("lookup_{}", &util::sha256_hex(identity.to_string().as_bytes())[..12])
    }

    pub fn purpose(&self) -> String {
        let mut parts = vec![self.name.clone()];
        if !self.description.is_empty() {
            parts.push(self.description.clone());
        }
        if !self.trigger.is_empty() {
            parts.push(format!("常见问法 {}", self.trigger));
        }
        parts.join("。")
    }

    /// Arguments a model has to give.
    pub fn schema(&self) -> Value {
        let mut properties = Map::new();
        for (name, about) in self.places() {
            let about = if name == "query" && about.is_empty() { "用户的原话".to_string() } else { about };
            let mut property = json!({"type": "string", "maxLength": 500});
            if !about.is_empty() {
                property["description"] = json!(about);
            }
            properties.insert(name, property);
        }
        let required: Vec<&String> = properties.keys().collect();
        json!({"type": "object", "required": required, "properties": properties, "additionalProperties": false})
    }

    /// Ask the address. `text` is the question, `arguments` a model's choice.
    pub async fn ask(&self, http: &Http, text: &str, arguments: &Map<String, Value>) -> Res<Answer> {
        let data = self.fetch(http, text, arguments).await?;
        self.answer(&data)
            .ok_or_else(|| Fail::Input(format!("“{}”的结果里没有找到要播报的内容，请在“工具”页重新选择。", self.name)))
    }

    /// The whole answer, for trying an address out.
    pub async fn fetch(&self, http: &Http, text: &str, arguments: &Map<String, Value>) -> Res<Value> {
        let name = &self.name;
        let value = |place: &str| -> String {
            match arguments.get(place) {
                Some(Value::String(given)) => given.clone(),
                Some(given) if !given.is_null() => given.to_string(),
                _ if place == "query" => text.to_string(),
                _ => String::new(),
            }
        };
        let url =
            PLACE.replace_all(&self.url, |c: &regex::Captures| utf8_percent_encode(&value(&c[1]), QUERY).to_string());
        let client = if urls::is_own_network(&url) { http.lan() } else { http.web() };
        let mut request = if self.is_read_only() {
            client.get(&*url)
        } else {
            // Inside of JSON a value must not end the text it is put into.
            let is_json = self.body.trim_start().starts_with(['{', '[']);
            let body = PLACE.replace_all(&self.body, |c: &regex::Captures| {
                let given = value(&c[1]);
                if is_json {
                    let quoted = json!(given).to_string();
                    quoted[1..quoted.len() - 1].to_string()
                } else {
                    utf8_percent_encode(&given, QUERY).to_string()
                }
            });
            let kind = if is_json { "application/json" } else { "application/x-www-form-urlencoded" };
            client.post(&*url).header("Content-Type", kind).body(body.into_owned())
        };
        request =
            request.header("Accept", "application/json, text/plain;q=0.8, */*;q=0.5").timeout(Duration::from_secs(10));
        if !self.secret.is_empty() && !self.header.is_empty() {
            let plain = self.header.eq_ignore_ascii_case("authorization") && !self.secret.contains(' ');
            let secret = if plain { format!("Bearer {}", self.secret) } else { self.secret.clone() };
            request = request.header(self.header.as_str(), secret);
        }
        let unreachable = || Fail::Input(format!("连接不上“{name}”，请检查网址和网络。"));
        let response = request.send().await.map_err(|_| unreachable())?;
        let status = response.status().as_u16();
        let raw = http::body(response, LIMIT).await.map_err(|_| Fail::Input(format!("“{name}”返回的内容太长。")))?;
        match status {
            200..=299 => {}
            401 | 403 => return input(format!("“{name}”拒绝了访问，请检查密钥。")),
            404 => return input(format!("“{name}”的网址不存在（404）。")),
            300..=399 => return input(format!("“{name}”跳转到了别的网址，请填写最终的网址。")),
            _ => return input(format!("“{name}”返回了错误（{status}）。")),
        }
        Ok(match serde_json::from_slice(&raw) {
            Ok(value) => value,
            Err(_) if raw.trim_ascii().is_empty() => json!("完成"),
            Err(_) => {
                let text = String::from_utf8_lossy(&raw);
                if text.trim_start().starts_with('<') {
                    return input(format!("“{name}”返回的是网页，不是数据。请填写接口的网址。"));
                }
                json!(clip(text.trim(), RESULT))
            }
        })
    }

    /// Only the chosen value, with the unit that follows it in the sentence.
    pub fn short(&self, data: &Value) -> Option<String> {
        const SIDES: [char; 12] = ['，', '。', '！', '；', '：', '、', ',', '.', ';', ':', '{', '('];
        let value = match pick(data, &self.path)? {
            // Nobody reads more than two decimals on a wall, and some services
            // put their numbers into quotes.
            Value::Number(n) => number(n.as_f64(), 2, ""),
            Value::String(text) if !text.trim().is_empty() => {
                let text = text.trim();
                let long = text.split_once('.').is_some_and(|(_, rest)| rest.len() > 2);
                text.parse().ok().filter(|_| long).map_or_else(|| text.into(), |n| number(Some(n), 2, ""))
            }
            Value::Bool(on) => if *on { "是" } else { "否" }.to_string(),
            _ => return None,
        };
        let after = self.template.split_once("{value}").map_or("", |(_, after)| after);
        let unit = after.split(SIDES).next().unwrap_or("").trim_end();
        let unit = if chars(unit.trim()) <= 6 { unit } else { "" };
        let text = format!("{value}{unit}");
        let text = if self.secret.is_empty() { text } else { text.replace(&self.secret, "[已隐藏]") };
        Some(clip(&text, 60).to_string())
    }

    /// Put the chosen value into the sentence.
    pub fn answer(&self, data: &Value) -> Option<Answer> {
        let value = pick(data, &self.path)?;
        let hide = |text: String| if self.secret.is_empty() { text } else { text.replace(&self.secret, "[已隐藏]") };
        let plain = match value {
            Value::String(text) if !text.trim().is_empty() => text.trim().to_string(),
            Value::Number(number) => number.to_string(),
            Value::Bool(on) => if *on { "是" } else { "否" }.to_string(),
            Value::Null | Value::String(_) => return None,
            list => return Some(Answer::Data(hide(clip(&list.to_string(), RESULT).to_string()))),
        };
        let template = if self.template.is_empty() { "{value}" } else { &self.template };
        let sentence = template.replace("{name}", &self.name).replace("{value}", &plain);
        Some(Answer::Sentence(clip(&hide(sentence), 1000).to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(extra: Value) -> Value {
        let mut item = json!({"id": "btc", "name": "比特币", "trigger": "比特币价格、BTC", "url": "http://127.0.0.1:9/p?q={{query}}",
            "path": "data.0.price", "template": "{name}现在 {value} 美元", "header": "", "secret": ""});
        item.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        item
    }

    #[test]
    fn saving_checks_and_keeps_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let q = Queries::new(dir.path().join("custom-tools.json"));
        q.save(&item(json!({"header": "X-Key", "secret": "s3cret"}))).unwrap();
        assert_eq!(q.public()[0]["secret_set"], true);
        assert!(q.public()[0].get("secret").is_none());
        q.save(&item(json!({"header": "X-Key", "url": "http://127.0.0.1:9/other"}))).unwrap();
        assert_eq!((q.secrets(), q.list().len()), (vec!["s3cret".to_string()], 1));
        assert!(q.save(&item(json!({"header": "X-Key", "url": "http://other/"}))).is_err(), "another host");
        q.save(&item(json!({"clear_secret": true}))).unwrap();
        assert!(q.secrets().is_empty());
        for bad in [
            json!({"id": "a b"}),
            json!({"template": "x"}),
            json!({"url": "ftp://x"}),
            json!({"path": "a..b"}),
            json!({"header": "a b"}),
            json!({"name": "a\nb"}),
            json!({"name": ""}),
            json!({"method": "POST", "body": "{\"on\": "}),
        ] {
            assert!(q.save(&item(bad.clone())).is_err(), "{bad}");
        }
        let body = "{\"on\": {{on:true or false}}, \"text\": \"{{query}}\"}";
        assert!(check(&item(json!({"method": "POST", "body": body})), None).is_ok());
        let new = q.save(&item(json!({"id": "", "secret": "x"}))).unwrap();
        assert_eq!((new.header.as_str(), q.list().len()), ("Authorization", 2));
        q.delete("btc").unwrap();
        assert_eq!(q.list().len(), 1);
    }

    #[test]
    fn triggers_and_sentences() {
        let dir = tempfile::tempdir().unwrap();
        let q = Queries::new(dir.path().join("c.json"));
        q.save(&item(json!({}))).unwrap();
        let found = q.triggered("帮我查一下BTC").unwrap();
        assert!(q.triggered("天气").is_none());
        let says = |q: &Query, data: Value| q.answer(&data);
        assert_eq!(
            says(&found, json!({"data": [{"price": 5.5}]})),
            Some(Answer::Sentence("比特币现在 5.5 美元".into()))
        );
        for bad in [json!({"data": []}), json!({"data": [{"price": null}]}), json!(1)] {
            assert_eq!(says(&found, bad.clone()), None, "{bad}");
        }
        let whole = Query { path: String::new(), template: String::new(), ..found.clone() };
        assert_eq!(says(&whole, json!("晴")), Some(Answer::Sentence("晴".into())));
        assert_eq!(says(&whole, json!({"a": 1})), Some(Answer::Data("{\"a\":1}".into())));
        assert_ne!(found.alias(), Query { url: "http://x/".into(), ..found.clone() }.alias());
    }

    #[test]
    fn a_card_shows_the_value_with_its_unit() {
        let short = |template: &str, value: Value| {
            let item = item(json!({"path": "state", "template": template}));
            check(&item, None).unwrap().short(&json!({"state": value}))
        };
        let shown = |template: &str, value: Value| short(template, value).unwrap();
        assert_eq!(shown("{name}是 {value} 度", json!(23.456)), "23.46 度");
        assert_eq!(shown("{name}是{value}%，空气很好。", json!("61.5")), "61.5%");
        assert_eq!(shown("现在 {value}。", json!("-3.14159")), "-3.14");
        assert_eq!(shown("", json!("1.2.10")), "1.2.10", "a version is no number");
        assert_eq!(shown("{value}这后面是一句很长的话", json!(true)), "是");
        assert_eq!([json!(null), json!(" "), json!([1])].map(|value| short("", value)), [None, None, None]);
        // Asking for it again and again must not change anything.
        let card =
            |method: &str, url: &str| check(&item(json!({"method": method, "url": url})), None).unwrap().is_card();
        assert!(card("GET", "https://example.com/state"));
        assert!(!card("POST", "https://example.com/lamp") && !card("GET", "https://example.com/?q={{city}}"));
    }

    #[test]
    fn placeholders_become_arguments() {
        let url = "http://x/api/{{city:城市名}}/{{query}}?again={{city}}";
        let q = check(&item(json!({"url": url, "method": "POST", "body": "{\"to\": \"{{who}}\"}"})), None).unwrap();
        let schema = q.schema();
        assert_eq!(schema["required"], json!(["city", "query", "who"]));
        assert_eq!(schema["properties"]["city"]["description"], "城市名");
        assert!(!q.is_simple() && !q.is_read_only());
        assert!(check(&item(json!({})), None).unwrap().is_simple());
    }
}
