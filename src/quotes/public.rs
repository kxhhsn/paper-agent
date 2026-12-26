//! Prices from public market pages, which need no account.
//!
//! Shares, funds, indexes, currencies and metals come from Tencent Finance and
//! Sina Finance, coins from three exchanges; see `sources`. An identifier says
//! what is meant: `sh600519`, `hk00700`, `usAAPL`, `us.IXIC`, `jj110022`,
//! `fxUSDCNY`, `hf_XAU`, `BTCUSDT`, and `gold-cny` for a price that is
//! converted here.

use std::time::{Duration, Instant};

use encoding_rs::GB18030;
use futures_util::future::join_all;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use super::{History, Quote, Record, WINDOW, chart_points, convert_metal};
use crate::config::{Config, Symbol};
use crate::http::{self, Http};
use crate::sources::{self, Source, Sources};
use crate::util::unix_now;

const PATIENCE: Duration = Duration::from_secs(8);
const LIMIT: usize = 2 * 1024 * 1024;
const TROY_OUNCE_GRAMS: f64 = 31.1034768;
const BINANCE: &str = "https://data-api.binance.vision/api/v3";
const MINUTES: &str = "https://web.ifzq.gtimg.cn/appstock/app";

/// Common ones that a search finds by any of these words.
const WELL_KNOWN: [(&str, &str, &str); 26] = [
    ("gold-cny", "黄金", "黄金 金价 人民币黄金 gold au 元/克"),
    ("silver-cny", "白银", "白银 银价 人民币白银 silver ag 元/克"),
    ("hf_XAU", "国际黄金", "国际黄金 伦敦金 现货黄金 gold xau 美元/盎司"),
    ("hf_XAG", "国际白银", "国际白银 伦敦银 现货白银 silver xag 美元/盎司"),
    ("hf_GC", "纽约黄金", "纽约黄金 黄金期货 gold gc"),
    ("hf_CL", "纽约原油", "纽约原油 美油 wti 原油 石油 oil cl"),
    ("hf_OIL", "布伦特原油", "布伦特原油 布油 brent 原油 石油 oil"),
    ("fxUSDCNY", "美元兑人民币", "美元兑人民币 美元汇率 美金 usd cny 汇率"),
    ("fxEURCNY", "欧元兑人民币", "欧元兑人民币 欧元汇率 eur cny 汇率"),
    ("fxJPYCNY", "100 日元兑人民币", "日元兑人民币 日元汇率 日币 jpy cny 汇率"),
    ("fxHKDCNY", "港币兑人民币", "港币兑人民币 港币汇率 港元 hkd cny 汇率"),
    ("fxGBPCNY", "英镑兑人民币", "英镑兑人民币 英镑汇率 gbp cny 汇率"),
    ("sh000001", "上证指数", "上证指数 上证综指 大盘 沪指 a股"),
    ("sz399001", "深证成指", "深证成指 深成指"),
    ("sz399006", "创业板指", "创业板指 创业板"),
    ("sh000300", "沪深 300", "沪深300 沪深 300"),
    ("hkHSI", "恒生指数", "恒生指数 恒指 港股 hsi"),
    ("us.IXIC", "纳斯达克", "纳斯达克 纳指 美股 nasdaq ixic"),
    ("us.DJI", "道琼斯", "道琼斯 道指 美股 dow dji"),
    ("us.INX", "标普 500", "标普500 标普 500 美股 sp500 s&p inx"),
    ("BTCUSDT", "比特币", "比特币 btc bitcoin"),
    ("ETHUSDT", "以太坊", "以太坊 以太币 eth ethereum"),
    ("SOLUSDT", "Solana", "sol solana 索拉纳"),
    ("BNBUSDT", "BNB", "bnb 币安币"),
    ("XRPUSDT", "XRP", "xrp 瑞波币"),
    ("DOGEUSDT", "狗狗币", "狗狗币 doge dogecoin"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    China,
    HongKong,
    America,
    /// A fund with one price a day.
    Fund,
    Currency,
    Futures,
    Coin,
    /// A metal in yuan per gram.
    Converted(&'static str),
}

fn kind(id: &str) -> Option<Kind> {
    let upper = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    Some(match id {
        "gold-cny" => Kind::Converted("hf_XAU"),
        "silver-cny" => Kind::Converted("hf_XAG"),
        _ if id.strip_prefix("sh").or(id.strip_prefix("sz")).or(id.strip_prefix("bj")).is_some_and(digits) => {
            Kind::China
        }
        _ if id.strip_prefix("hk").is_some_and(upper) => Kind::HongKong,
        _ if id.strip_prefix("us").is_some_and(|t| t.bytes().all(|b| b.is_ascii_uppercase() || b == b'.')) => {
            Kind::America
        }
        _ if id.strip_prefix("jj").is_some_and(|t| t.len() == 6 && digits(t)) => Kind::Fund,
        _ if id.strip_prefix("fx").is_some_and(|t| t.len() == 6 && upper(t)) => Kind::Currency,
        _ if id.strip_prefix("hf_").is_some_and(upper) => Kind::Futures,
        _ if id.strip_suffix("USDT").is_some_and(upper) => Kind::Coin,
        _ => return None,
    })
}

impl Kind {
    fn zone(self) -> TimeZone {
        let name = if self == Kind::America { "America/New_York" } else { "Asia/Shanghai" };
        TimeZone::get(name).unwrap_or(TimeZone::UTC)
    }
}

/// Any of the notations these services use, for example `20261224144757`.
fn moment(text: &str, zone: &TimeZone) -> Option<Timestamp> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let part = |from: usize, to: usize| digits.get(from..to).and_then(|p| p.parse::<i16>().ok());
    let small = |from: usize| part(from, from + 2).map(|n| n as i8);
    let second = if digits.len() >= 14 { small(12)? } else { 0 };
    let time = DateTime::new(part(0, 4)?, small(4)?, small(6)?, small(8)?, small(10)?, second, 0).ok()?;
    time.to_zoned_datetime(zone.clone()).ok().map(|z| z.timestamp())
}

fn stamp(time: Option<Timestamp>) -> String {
    let local = |t: Timestamp| t.to_zoned_datetime(crate::localtime::zone()).strftime("%m-%d %H:%M").to_string();
    time.map(local).unwrap_or_default()
}

/// Everything that is needed to ask for prices.
#[derive(Clone, Copy)]
pub struct Market<'a> {
    pub http: &'a Http,
    pub sources: &'a Sources,
    pub config: &'a Config,
}

/// Prices of the wanted identifiers, in their order. Names are the user's.
/// `None` stands for a price that could not be read this time.
pub async fn fetch(market: Market<'_>, wanted: &[Symbol]) -> Vec<Option<Quote>> {
    let (mut shares, mut rates, mut coins): (Vec<&str>, Vec<&str>, Vec<&str>) = Default::default();
    for symbol in wanted {
        match kind(&symbol.id) {
            Some(Kind::Coin) => coins.push(&symbol.id),
            Some(Kind::Converted(metal)) => rates.extend([metal, "fxUSDCNY"]),
            Some(Kind::Currency | Kind::Futures) => rates.push(&symbol.id),
            Some(_) => shares.push(&symbol.id),
            None => {}
        }
    }
    rates.sort_unstable();
    rates.dedup();
    let (shares, rates, coins) = tokio::join!(
        market.ask(sources::Kind::Shares, shares),
        market.ask(sources::Kind::Rates, rates),
        market.ask(sources::Kind::Coins, coins),
    );
    let known: Vec<Quote> = shares.into_iter().chain(rates).chain(coins).collect();
    let find = |id: &str| known.iter().find(|q| super::symbol(q) == id);
    wanted
        .iter()
        .map(|symbol| {
            let mut quote = match kind(&symbol.id)? {
                Kind::Converted(metal) => per_gram(&symbol.id, find(metal)?, find("fxUSDCNY")?)?,
                _ => find(&symbol.id)?.clone(),
            };
            quote.insert("name".into(), json!(symbol.name));
            Some(quote)
        })
        .collect()
}

impl Market<'_> {
    /// Ask one service for something it must know, and remember how it did.
    pub async fn check(self, source: &'static Source) {
        let started = Instant::now();
        let known: &[&str] = match source.kind {
            sources::Kind::Coins => &["BTCUSDT"],
            sources::Kind::Rates => &["fxUSDCNY", "hf_XAU"],
            _ => &["sh000001", "hk00700", "usAAPL"],
        };
        let answer = self.from(source, known).await;
        self.sources.note(source.kind, source.id, started, problem(&answer));
    }

    async fn from(self, source: &Source, ids: &[&str]) -> Option<Vec<Quote>> {
        match source.id {
            "tencent" => tencent(self.http, ids).await,
            "sina" => sina_prices(self.http, ids).await,
            "okx" => coins(self.http, ids, Exchange::Okx).await,
            "gate" => coins(self.http, ids, Exchange::Gate).await,
            _ => binance(self.http, ids).await,
        }
    }

    /// Ask one service after another for what is still missing.
    async fn ask(self, kind: sources::Kind, mut ids: Vec<&str>) -> Vec<Quote> {
        let mut found: Vec<Quote> = Vec::new();
        for source in self.sources.order(kind, self.config) {
            if ids.is_empty() {
                break;
            }
            let started = Instant::now();
            let answer = self.from(source, &ids).await;
            self.sources.note(kind, source.id, started, problem(&answer));
            for mut quote in answer.unwrap_or_default() {
                quote.insert("source".into(), json!(source.name));
                ids.retain(|id| *id != super::symbol(&quote));
                found.push(quote);
            }
        }
        found
    }
}

/// What to tell about an answer; empty if nothing is wrong with it.
fn problem(answer: &Option<Vec<Quote>>) -> &'static str {
    match answer {
        None => "连接失败",
        Some(rows) if rows.is_empty() => "没有返回数据",
        Some(_) => "",
    }
}

/// An index has points, not a currency.
fn is_index(id: &str) -> bool {
    id.starts_with("us.")
        || id.starts_with("sz399")
        || (id.starts_with("sh000") && id.len() == 8)
        || id.strip_prefix("hk").is_some_and(|code| code.bytes().all(|b| b.is_ascii_uppercase()))
}

/// Currency and unit of a price.
fn units(kind: Kind, id: &str) -> (&'static str, &'static str) {
    match kind {
        _ if is_index(id) => ("点", ""),
        Kind::HongKong => ("港元", ""),
        Kind::America | Kind::Coin => ("美元", ""),
        Kind::Futures if id.starts_with("hf_XA") || id == "hf_GC" => ("美元", "盎司"),
        Kind::Futures => ("美元", "桶"),
        _ => ("元", ""),
    }
}

fn quote(
    id: &str, name: &str, price: f64, change: Option<f64>, currency: &str, unit: &str, at: String,
) -> Option<Quote> {
    if !(price.is_finite() && price > 0.0) {
        return None;
    }
    // Adding zero turns the negative one into the ordinary one.
    let change = change.map(|c| c + 0.0);
    let value = json!({"symbol": id, "name": name, "price": price, "change_percent": change, "currency": currency,
        "unit": unit, "updated_at": at});
    value.as_object().cloned()
}

fn per_gram(id: &str, metal: &Quote, rate: &Quote) -> Option<Quote> {
    let number = |q: &Quote, name: &str| q.get(name).and_then(Value::as_f64);
    let price = number(metal, "price")? * number(rate, "price")? / TROY_OUNCE_GRAMS;
    let change = || {
        let factor = |q: &Quote| number(q, "change_percent").map(|c| 1.0 + c / 100.0);
        Some(((factor(metal)? * factor(rate)? - 1.0) * 10_000.0).round() / 100.0)
    };
    let at = metal.get("updated_at").and_then(Value::as_str).unwrap_or("").to_string();
    let mut found = quote(id, "", (price * 100.0).round() / 100.0, change(), "元", "克", at)?;
    found.insert("source".into(), metal.get("source").cloned().unwrap_or_default());
    Some(found)
}

/// A text in the encoding these services still use.
async fn chinese(request: reqwest::RequestBuilder) -> Option<String> {
    let response = request.timeout(PATIENCE).send().await.ok().filter(|r| r.status().is_success())?;
    let raw = http::body(response, LIMIT).await.ok()?;
    Some(GB18030.decode(&raw).0.into_owned())
}

async fn tencent(http: &Http, ids: &[&str]) -> Option<Vec<Quote>> {
    let text = chinese(http.web().get(format!("https://qt.gtimg.cn/q={}", ids.join(",")))).await?;
    Some(parse_market(&text))
}

/// Lines such as `v_sh600519="1~贵州茅台~600519~1523.77~…";`.
fn parse_market(text: &str) -> Vec<Quote> {
    let row = |line: &str| {
        let (id, rest) = line.trim().strip_prefix("v_")?.split_once("=\"")?;
        let fields = rest.trim_end_matches(';').trim_end_matches('"');
        let kind = kind(id)?;
        let zone = kind.zone();
        let (currency, unit) = units(kind, id);
        if kind == Kind::Futures {
            let f: Vec<&str> = fields.split(',').collect();
            let at = moment(&format!("{} {}", f.get(12)?, f.get(6)?), &zone);
            return quote(id, f.get(13)?, f.first()?.parse().ok()?, f.get(1)?.parse().ok(), currency, unit, stamp(at));
        }
        let f: Vec<&str> = fields.split('~').collect();
        if kind == Kind::Fund {
            let change = f.get(7)?.parse().ok();
            return quote(id, f.get(1)?, f.get(5)?.parse().ok()?, change, currency, unit, net_value(f.get(8)?));
        }
        let (name, price) = (f.get(1)?, f.get(3)?.parse().ok()?);
        let (time, change) = if kind == Kind::Currency { (5, 13) } else { (30, 32) };
        let at = stamp(moment(f.get(time)?, &zone));
        let change = f.get(change)?.parse().ok();
        let mut found = quote(id, name, price, change, currency, unit, at)?;
        if kind == Kind::America {
            // The chart is asked for with the exchange behind the name.
            found.insert("chart_code".into(), json!(format!("us{}", f.get(2)?)));
        }
        Some(found)
    };
    text.lines().filter_map(row).collect()
}

/// A fund has one price for a day, not for a moment.
fn net_value(date: &str) -> String {
    format!("{} 净值", date.get(5..10).unwrap_or(date))
}

/// The name Sina uses for an identifier.
fn sina_name(id: &str) -> Option<String> {
    Some(match kind(id)? {
        Kind::America => format!("gb_{}", id[2..].to_lowercase().replace('.', "$")),
        Kind::Fund => format!("f_{}", &id[2..]),
        Kind::Currency => format!("fx_s{}", id[2..].to_lowercase()),
        Kind::China | Kind::HongKong | Kind::Futures => id.to_string(),
        Kind::Coin | Kind::Converted(_) => return None,
    })
}

async fn sina_prices(http: &Http, ids: &[&str]) -> Option<Vec<Quote>> {
    let names: Vec<String> = ids.iter().filter_map(|id| sina_name(id)).collect();
    let request = http.web().get(format!("https://hq.sinajs.cn/list={}", names.join(",")));
    // Without this it refuses to answer.
    let text = chinese(request.header("Referer", "https://finance.sina.com.cn/")).await?;
    Some(ids.iter().filter_map(|id| parse_sina_price(id, &text)).collect())
}

/// Lines such as `var hq_str_sh600519="贵州茅台,1529.570,1535.840,…";`.
fn parse_sina_price(id: &str, text: &str) -> Option<Quote> {
    let start = format!("var hq_str_{}=\"", sina_name(id)?);
    let line = text.lines().find_map(|l| l.trim().strip_prefix(start.as_str()))?;
    let f: Vec<&str> = line.trim_end_matches(';').trim_end_matches('"').split(',').collect();
    let kind = kind(id)?;
    let text = |i: usize| f.get(i).copied().unwrap_or("");
    let number = |i: usize| text(i).parse::<f64>().ok();
    let since = |price: f64, before: Option<f64>| {
        before.filter(|b| *b > 0.0).map(|b| ((price / b - 1.0) * 10_000.0).round() / 100.0)
    };
    let zone = Kind::China.zone();
    let at = |date: usize, time: usize| stamp(moment(&format!("{} {}", text(date), text(time)), &zone));
    let (name, price, change, at) = match kind {
        Kind::China => (0, number(3)?, since(number(3)?, number(2)), at(30, 31)),
        Kind::HongKong => (1, number(6)?, number(8), at(17, 18)),
        Kind::America => (0, number(1)?, number(2), stamp(moment(text(3), &zone))),
        Kind::Fund => (0, number(1)?, since(number(1)?, number(3)), net_value(text(4))),
        Kind::Currency => {
            // Here a hundred yen are quoted, there a single one.
            let hundred = if id == "fxJPYCNY" { 100.0 } else { 1.0 };
            (9, (number(8)? * hundred * 10_000.0).round() / 10_000.0, number(10), at(17, 0))
        }
        Kind::Futures => (13, number(0)?, since(number(0)?, number(7)), at(12, 6)),
        Kind::Coin | Kind::Converted(_) => return None,
    };
    let change = change.map(|c| (c * 100.0).round() / 100.0);
    let (currency, unit) = units(kind, id);
    let mut found = quote(id, text(name), price, change, currency, unit, at)?;
    if kind == Kind::America && !is_index(id) {
        // Only the other service has a chart; most of these are listed there.
        found.insert("chart_code".into(), json!(format!("{id}.OQ")));
    }
    Some(found)
}

async fn binance(http: &Http, ids: &[&str]) -> Option<Vec<Quote>> {
    let list = utf8_percent_encode(&json!(ids).to_string(), NON_ALPHANUMERIC).to_string();
    let request = http.web().get(format!("{BINANCE}/ticker/24hr?symbols={list}")).timeout(PATIENCE);
    let (200, rows) = http::json(request, LIMIT).await.ok()? else { return None };
    let row = |r: &Value| {
        let number = |name: &str| r[name].as_str().and_then(|t| t.parse::<f64>().ok());
        let at = r["closeTime"].as_i64().and_then(|t| Timestamp::from_millisecond(t).ok());
        coin(r["symbol"].as_str()?, number("lastPrice")?, number("priceChangePercent"), at)
    };
    Some(rows.as_array()?.iter().filter_map(row).collect())
}

fn coin(id: &str, price: f64, change: Option<f64>, at: Option<Timestamp>) -> Option<Quote> {
    let change = change.map(|c| (c * 100.0).round() / 100.0);
    quote(id, id.trim_end_matches("USDT"), price, change, "美元", "", stamp(at))
}

/// Exchanges that are asked for one pair at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exchange {
    Okx,
    Gate,
}

impl Exchange {
    fn price(self, id: &str) -> String {
        let name = id.trim_end_matches("USDT");
        match self {
            Exchange::Okx => format!("https://www.okx.com/api/v5/market/ticker?instId={name}-USDT"),
            Exchange::Gate => format!("https://api.gateio.ws/api/v4/spot/tickers?currency_pair={name}_USDT"),
        }
    }

    fn chart(self, id: &str) -> String {
        let name = id.trim_end_matches("USDT");
        match self {
            Exchange::Okx => {
                format!("https://www.okx.com/api/v5/market/candles?instId={name}-USDT&bar=15m&limit=96")
            }
            Exchange::Gate => {
                format!(
                    "https://api.gateio.ws/api/v4/spot/candlesticks?currency_pair={name}_USDT&interval=15m&limit=96"
                )
            }
        }
    }

    fn read(self, id: &str, answer: &Value) -> Option<Quote> {
        let number = |v: &Value| v.as_str().and_then(|t| t.parse::<f64>().ok());
        match self {
            Exchange::Okx => {
                let r = &answer["data"][0];
                let (price, before) = (number(&r["last"])?, number(&r["open24h"]).filter(|b| *b > 0.0));
                let at =
                    r["ts"].as_str().and_then(|t| t.parse().ok()).and_then(|t| Timestamp::from_millisecond(t).ok());
                coin(id, price, before.map(|b| (price / b - 1.0) * 100.0), at)
            }
            Exchange::Gate => {
                let r = &answer[0];
                coin(id, number(&r["last"])?, number(&r["change_percentage"]), Some(Timestamp::now()))
            }
        }
    }

    /// Closing prices of a quarter of an hour each.
    fn course(self, answer: &Value) -> Option<Vec<Record>> {
        let now = Timestamp::now();
        let row = |r: &Value| {
            let start: i64 = r[0].as_str()?.parse().ok()?;
            let start = if self == Exchange::Okx { start / 1000 } else { start };
            let price = if self == Exchange::Okx { &r[4] } else { &r[2] };
            let time = Timestamp::from_second(start + 900).ok()?.min(now);
            Some(record(time, price.as_str()?.parse().ok()?, ""))
        };
        let rows = if self == Exchange::Okx { &answer["data"] } else { answer };
        Some(rows.as_array()?.iter().filter_map(row).collect())
    }
}

/// `None` only if the exchange did not answer at all.
async fn coins(http: &Http, ids: &[&str], exchange: Exchange) -> Option<Vec<Quote>> {
    let ask = |id: &str| {
        let request = http.web().get(exchange.price(id)).timeout(PATIENCE);
        async move { http::json(request, LIMIT).await.ok().map(|(_, answer)| answer) }
    };
    let answers = join_all(ids.iter().map(|id| ask(id))).await;
    if answers.iter().all(Option::is_none) {
        return None;
    }
    let rows = ids.iter().zip(answers).filter_map(|(id, answer)| exchange.read(id, &answer?));
    Some(rows.collect())
}

// ---------------------------------------------------------------- charts

/// The course of one price: the last 24 hours, or the latest trading day.
pub async fn history(market: Market<'_>, quote: Option<&Quote>, id: &str) -> History {
    let http = market.http;
    let failed = History { status: Some("error".into()), ..Default::default() };
    let Some(kind) = kind(id) else { return failed };
    let now = unix_now() as i64;
    let day = (now - WINDOW, now);
    let records = match kind {
        Kind::China | Kind::HongKong | Kind::America => {
            let code = quote.and_then(|q| q.get("chart_code")).and_then(Value::as_str).unwrap_or(id);
            return match session(http, kind, code).await {
                Some((window, records)) => {
                    let points = chart_points(&records, window.0, window.1, Some(60.0));
                    History { points, status: Some("session".into()), window: Some(window), stale: false }
                }
                None => failed,
            };
        }
        Kind::Currency => currency_records(http, &id[2..]).await,
        Kind::Futures => futures_records(http, &id[3..]).await,
        Kind::Coin => coin_records(market, id).await,
        // It has one price a day.
        Kind::Fund => return History { status: Some("daily".into()), ..Default::default() },
        Kind::Converted(metal) => {
            let (metal, rate) = tokio::join!(futures_records(http, &metal[3..]), currency_records(http, "USDCNY"));
            metal.zip(rate).map(|(metal, rate)| convert_metal(&metal, &rate))
        }
    };
    match records {
        Some(records) => {
            let points = chart_points(&records, day.0, day.1, Some(900.0));
            History { points, status: None, window: Some(day), stale: false }
        }
        None => failed,
    }
}

fn record(time: Timestamp, price: f64, currency: &str) -> Record {
    Record { time: Some(time.as_second() as f64), price: Some(price), currency: currency.into(), resolution: None }
}

/// Minutes of the latest trading day.
async fn session(http: &Http, kind: Kind, code: &str) -> Option<((i64, i64), Vec<Record>)> {
    let page = match kind {
        Kind::HongKong => "hkMinute",
        Kind::America => "UsMinute",
        _ => "minute",
    };
    let request = http.web().get(format!("{MINUTES}/{page}/query?code={code}")).timeout(PATIENCE);
    let (200, data) = http::json(request, LIMIT).await.ok()? else { return None };
    parse_session(kind, &data["data"][code]["data"])
}

fn parse_session(kind: Kind, data: &Value) -> Option<((i64, i64), Vec<Record>)> {
    let date = data["date"].as_str()?;
    let zone = kind.zone();
    let row = |line: &Value| {
        let mut parts = line.as_str()?.split(' ');
        let (minute, price) = (parts.next()?, parts.next()?.parse().ok()?);
        Some(record(moment(&format!("{date}{minute}"), &zone)?, price, ""))
    };
    let records: Vec<Record> = data["data"].as_array()?.iter().filter_map(row).collect();
    let (open, close) = match kind {
        Kind::China => ("0930", "1500"),
        _ => ("0930", "1600"),
    };
    let at = |time: &str| moment(&format!("{date}{time}"), &zone).map(|t| t.as_second());
    (!records.is_empty()).then_some(((at(open)?, at(close)?), records))
}

/// Rows of Sina's chart services, which wrap JSON into a script.
async fn sina(http: &Http, address: String) -> Option<Vec<Record>> {
    let response = http.web().get(address).timeout(PATIENCE).send().await.ok()?;
    let raw = http::body(response, LIMIT).await.ok()?;
    parse_sina(&String::from_utf8_lossy(&raw))
}

fn parse_sina(text: &str) -> Option<Vec<Record>> {
    let rows = &text[text.find('[')?..=text.rfind(']')?];
    let rows: Value = serde_json::from_str(rows).ok()?;
    let zone = Kind::Futures.zone();
    let row = |r: &Value| Some(record(moment(r["d"].as_str()?, &zone)?, r["c"].as_str()?.parse().ok()?, ""));
    let records: Vec<Record> = rows.as_array()?.iter().filter_map(row).collect();
    (!records.is_empty()).then_some(records)
}

async fn currency_records(http: &Http, pair: &str) -> Option<Vec<Record>> {
    let pair = pair.to_lowercase();
    let list = "https://vip.stock.finance.sina.com.cn/forex/api/jsonp.php/x=/NewForexService.getMinKline";
    sina(http, format!("{list}?symbol=fx_s{pair}&scale=15&datalen=120")).await
}

async fn futures_records(http: &Http, name: &str) -> Option<Vec<Record>> {
    let list = "https://gu.sina.cn/ft/api/jsonp.php/x=/GlobalService.getMink";
    sina(http, format!("{list}?symbol={name}&type=15")).await
}

async fn coin_records(market: Market<'_>, id: &str) -> Option<Vec<Record>> {
    for source in market.sources.order(sources::Kind::Coins, market.config) {
        let other = match source.id {
            "okx" => Some(Exchange::Okx),
            "gate" => Some(Exchange::Gate),
            _ => None,
        };
        let address =
            other.map_or_else(|| format!("{BINANCE}/klines?symbol={id}&interval=15m&limit=96"), |e| e.chart(id));
        let request = market.http.web().get(address).timeout(PATIENCE);
        let Ok((200, rows)) = http::json(request, LIMIT).await else { continue };
        let records = other.map_or_else(|| binance_course(&rows), |e| e.course(&rows)).unwrap_or_default();
        if records.len() > 1 {
            return Some(records);
        }
    }
    None
}

/// Opening time, prices, volume, closing time. The running candle closes in
/// the future, so its price counts for now.
fn binance_course(rows: &Value) -> Option<Vec<Record>> {
    let now = Timestamp::now();
    let row = |r: &Value| {
        let time = Timestamp::from_millisecond(r[6].as_i64()?).ok()?.min(now);
        Some(record(time, r[4].as_str()?.parse().ok()?, ""))
    };
    Some(rows.as_array()?.iter().filter_map(row).collect())
}

// ---------------------------------------------------------------- search

/// Prices whose name or code fits, the best match first.
pub async fn search(market: Market<'_>, words: &str) -> Vec<Symbol> {
    let words = words.trim().to_lowercase();
    if words.is_empty() || words.chars().count() > 30 {
        return Vec::new();
    }
    let symbol = |id: &str, name: &str| Symbol { id: id.into(), name: name.into() };
    let mut found: Vec<Symbol> = WELL_KNOWN
        .iter()
        .filter(|(id, _, all)| id.eq_ignore_ascii_case(&words) || all.contains(words.as_str()))
        .map(|(id, name, _)| symbol(id, name))
        .collect();
    // An exact word comes before one that only contains it.
    let exact = |s: &Symbol| {
        let row = WELL_KNOWN.iter().find(|(id, ..)| *id == s.id);
        row.is_some_and(|(_, _, all)| all.split(' ').any(|w| w == words))
    };
    found.sort_by_key(|s| !exact(s));
    let (shares, coin) = tokio::join!(search_shares(market, &words), search_coin(market.http, &words));
    for symbol in shares.into_iter().chain(coin) {
        if !found.iter().any(|s| s.id == symbol.id) {
            found.push(symbol);
        }
    }
    found.truncate(12);
    found
}

/// Both services can be searched. The other one is only asked if the first
/// does not answer at all.
async fn search_shares(market: Market<'_>, words: &str) -> Vec<Symbol> {
    let encoded = utf8_percent_encode(words, NON_ALPHANUMERIC).to_string();
    let web = market.http.web();
    for source in market.sources.order(sources::Kind::Shares, market.config) {
        let found = if source.id == "sina" {
            let address = "https://suggest3.sinajs.cn/suggest/type=11,12,21,22,23,31,41";
            let request = web.get(format!("{address}&key={encoded}")).header("Referer", "https://finance.sina.com.cn/");
            chinese(request).await.map(|text| parse_sina_search(&text))
        } else {
            let request = web.get(format!("https://smartbox.gtimg.cn/s3/?v=2&q={encoded}&t=all"));
            chinese(request).await.map(|text| parse_shares(&text))
        };
        if let Some(found) = found {
            return found;
        }
    }
    Vec::new()
}

/// `var suggestvalue="贵州茅台,11,600519,sh600519,…;…";`
fn parse_sina_search(text: &str) -> Vec<Symbol> {
    let list = text.split('"').nth(1).unwrap_or("");
    let row = |entry: &str| {
        let f: Vec<&str> = entry.split(',').collect();
        let (name, group, code, full) = (*f.first()?, *f.get(1)?, *f.get(2)?, *f.get(3)?);
        let id = match group {
            "11" | "12" => full.to_string(),
            "21" => format!("jj{code}"),
            // Funds that are traded like shares, in Shanghai or Shenzhen.
            "22" | "23" => format!("{}{code}", if code.starts_with('5') { "sh" } else { "sz" }),
            "31" => format!("hk{code}"),
            "41" => format!("us{}", code.to_uppercase()),
            _ => return None,
        };
        kind(&id).map(|_| Symbol { id, name: name.to_string() })
    };
    let mut found: Vec<Symbol> = list.split(';').filter_map(row).collect();
    found.sort_by_key(|s| s.id.starts_with("jj"));
    found
}

/// `v_hint="sh~600519~贵州茅台~gzmt~GP-A^hk~…"` with escaped characters.
fn parse_shares(text: &str) -> Vec<Symbol> {
    let Some((_, list)) = text.trim().trim_end_matches(';').split_once('=') else { return Vec::new() };
    let list: String = serde_json::from_str(list).unwrap_or_default();
    let row = |entry: &str| {
        let f: Vec<&str> = entry.split('~').collect();
        let (market, code, name, group) = (*f.first()?, *f.get(1)?, *f.get(2)?, *f.get(4)?);
        // Warrants would only fill the list.
        if group == "QZ" {
            return None;
        }
        let code = code.split('.').next()?.to_uppercase();
        let id = match (market, group) {
            ("us", "ZS") => format!("us.{code}"),
            ("sh" | "sz" | "bj" | "hk" | "us" | "jj", _) => format!("{market}{code}"),
            _ => return None,
        };
        kind(&id).map(|_| Symbol { id, name: name.to_string() })
    };
    let mut found: Vec<Symbol> = list.split('^').filter_map(row).collect();
    // A word such as 黄金 is part of a hundred names of funds.
    found.sort_by_key(|s| s.id.starts_with("jj"));
    found
}

async fn search_coin(http: &Http, words: &str) -> Option<Symbol> {
    let name = words.to_uppercase();
    let name = name.trim_end_matches("USDT").trim_end_matches(['/', '-']);
    if !(2..=10).contains(&name.len()) || !name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return None;
    }
    let id = format!("{name}USDT");
    let known = |address: String| async move {
        matches!(http::json(http.web().get(address).timeout(PATIENCE), LIMIT).await, Ok((200, _)))
    };
    let found = known(format!("{BINANCE}/ticker/price?symbol={id}")).await || known(Exchange::Gate.price(&id)).await;
    found.then(|| Symbol { id, name: format!("{name}（加密货币）") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_known_ones_are_valid() {
        for (id, name, words) in WELL_KNOWN {
            assert!(kind(id).is_some() && !name.is_empty() && !words.is_empty(), "{id}");
        }
        for bad in ["", "sh", "shabc", "fxUSD", "USDT", "nope", "hf_"] {
            assert_eq!(kind(bad), None, "{bad}");
        }
        assert_eq!(kind("us.IXIC"), Some(Kind::America));
        assert_eq!(kind("hk00700"), Some(Kind::HongKong));
        assert_eq!((kind("jj110022"), kind("jj11")), (Some(Kind::Fund), None));
        assert!(
            is_index("hkHSI")
                && is_index("sh000001")
                && is_index("us.INX")
                && !is_index("usAAPL")
                && !is_index("sh600519")
        );
    }

    #[test]
    fn market_lines_become_quotes() {
        let blank = "~0".repeat(24);
        let text = format!(
            "v_sh600519=\"1~贵州茅台~600519~1523.77~1535.84~1529.57{blank}~20261224144758~-12.07~-0.79~1538\";\n\
             v_usAAPL=\"200~苹果~AAPL.OQ~342.43~341.54~342.47{blank}~2026-12-23 16:00:01~0.89~0.26~343\";\n\
             v_fxUSDCNY=\"310~美元人民币~USDCNY~6.6988~0~20261224144731~6.7040~6.7038~6.7038~6.6987~6.6988~6.6990~-0.0052~-0.08~1\";\n\
             v_hf_XAU=\"3656.64,0.89,3656.64,3656.84,3661.66,3606.47,14:46:00,3624.21,3624.00,0,0,0,2026-12-24,伦敦金（现货黄金）\";\n\
             v_pv_none_match=\"1\";\nv_sz000001=\"51~平安银行~000001~0.00~1~1{blank}~20261224144758~0~0~0\";\n"
        );
        let all = parse_market(&text);
        let ids: Vec<&str> = all.iter().map(super::super::symbol).collect();
        assert_eq!(ids, ["sh600519", "usAAPL", "fxUSDCNY", "hf_XAU"], "a share without a price is left out");
        assert_eq!((all[0]["price"].as_f64(), all[0]["change_percent"].as_f64()), (Some(1523.77), Some(-0.79)));
        assert_eq!(all[1]["chart_code"], "usAAPL.OQ");
        assert_eq!((&all[1]["currency"], &all[3]["unit"]), (&json!("美元"), &json!("盎司")));
        assert_eq!(all[2]["change_percent"], -0.08);
        let gold = per_gram("gold-cny", &all[3], &all[2]).unwrap();
        assert_eq!(gold["price"], 787.54);
        assert_eq!(gold["change_percent"], 0.81);
    }

    #[test]
    fn both_services_mean_the_same() {
        let blank = ",0".repeat(26);
        let text = format!(
            "var hq_str_sh600519=\"贵州茅台,1529.570,1535.840,1526.750{blank},2026-12-24,15:34:58,00\";\n\
             var hq_str_hk00700=\"TENCENT,腾讯控股,356.800,360.600,361.600,355.800,359.000,-1.600,-0.444,1,1,1,1,0,0,1,1,2026/12/24,12:08\";\n\
             var hq_str_gb_$ixic=\"纳斯达克,25028.9624,1.14,2026-12-24 09:17:03,282.9828\";\n\
             var hq_str_fx_sjpycny=\"18:44:56,0.0412575295,0.0412575295,0.0414311994,2.2,0.0414,0.0414,0.0412,0.0412575295,日元兑人民币,-0.4192,-0.0002,0.0002,x,0,0,,2026-12-24\";\n\
             var hq_str_hf_GC=\"3665.540,,3663.900,3664.200,3677.600,3621.400,18:45:31,3618.600,3641.600,0,1,1,2026-12-24,纽约黄金,0\";\n\
             var hq_str_f_110022=\"易方达消费行业股票A,3.115,3.115,3.112,2026-12-23,36.2264\";\n\
             var hq_str_sz000001=\"平安银行,0.000,10.1,0.000{blank},2026-12-24,15:34:58,00\";\n"
        );
        let read = |id: &str| parse_sina_price(id, &text);
        let row = |id: &str| {
            let q = read(id).unwrap();
            (
                q["name"].as_str().unwrap().to_string(),
                q["price"].as_f64().unwrap(),
                q["change_percent"].as_f64().unwrap(),
            )
        };
        assert_eq!(row("sh600519"), ("贵州茅台".into(), 1526.75, -0.59));
        assert_eq!(row("hk00700"), ("腾讯控股".into(), 359.0, -0.44));
        assert_eq!(row("us.IXIC"), ("纳斯达克".into(), 25028.9624, 1.14));
        assert_eq!(row("fxJPYCNY"), ("日元兑人民币".into(), 4.1258, -0.42));
        assert_eq!(row("hf_GC"), ("纽约黄金".into(), 3665.54, 1.3));
        assert_eq!(row("jj110022"), ("易方达消费行业股票A".into(), 3.115, 0.1));
        assert_eq!(read("us.IXIC").unwrap()["currency"], "点");
        assert_eq!(read("jj110022").unwrap()["updated_at"], "12-23 净值");
        assert!(read("sz000001").is_none() && read("sh600000").is_none(), "no price, no quote");
        let fund =
            parse_market("v_jj110022=\"110022~易方达消费行业股票A~0.0000~0.0000~~3.1150~3.1150~0.0964~2026-12-23~\";");
        assert_eq!((fund[0]["price"].as_f64(), fund[0]["change_percent"].as_f64()), (Some(3.115), Some(0.0964)));
    }

    #[test]
    fn other_exchanges() {
        let okx = json!({"code": "0", "data": [{"last": "48336.7", "open24h": "47276.2", "ts": "1798109252870"}]});
        let q = Exchange::Okx.read("BTCUSDT", &okx).unwrap();
        assert_eq!((q["price"].as_f64(), q["change_percent"].as_f64()), (Some(48336.7), Some(2.24)));
        let gate = json!([{"currency_pair": "BTC_USDT", "last": "48335.3", "change_percentage": "2.24"}]);
        assert_eq!(Exchange::Gate.read("BTCUSDT", &gate).unwrap()["price"], 48335.3);
        assert!(Exchange::Okx.read("XUSDT", &json!({"code": "51001", "data": []})).is_none());
        assert!(Exchange::Gate.read("XUSDT", &json!({"label": "INVALID_CURRENCY_PAIR"})).is_none());
        let rows = json!({"data": [["1798108200000", "1", "3", "0.5", "2.5", "9"], ["1798107300000", "1", "3", "0.5", "2", "9"]]});
        let course = Exchange::Okx.course(&rows).unwrap();
        assert_eq!((course.len(), course[0].price, course[1].time), (2, Some(2.5), Some(1798108200.0)));
        let rows = json!([["1798107300", "7", "48297.5", "48335.6", "48110.2", "48291.5", "164", "true"]]);
        assert_eq!(Exchange::Gate.course(&rows).unwrap()[0].price, Some(48297.5));
    }

    #[test]
    fn times_of_other_places() {
        let china = Kind::China.zone();
        let at = moment("2026/12/24 11:59:59", &china).unwrap();
        assert_eq!(at, moment("20261224115959", &china).unwrap());
        assert_eq!(at.as_second() - moment("202612241100", &china).unwrap().as_second(), 3599);
        let america = moment("2026-12-23 16:00:01", &Kind::America.zone()).unwrap();
        assert_eq!(america, moment("20261224050001", &china).unwrap());
        assert_eq!(moment("", &china), None);
        assert_eq!(moment("20261399000000", &china), None);
    }

    #[test]
    fn charts_of_a_trading_day() {
        let data = json!({"date": "20261224", "data": ["0930 3578.35 3262836 31.10", "0931 3577.31 1 2", "bad", 5, "1300 3580.00 1 1"]});
        let ((open, close), records) = parse_session(Kind::China, &data).unwrap();
        assert_eq!((close - open, records.len()), (5 * 3600 + 1800, 3));
        assert_eq!((records[0].time, records[0].price), (Some(open as f64), Some(3578.35)));
        assert_eq!(parse_session(Kind::China, &json!({"date": "", "data": [" 6.6988 0"]})), None);
        let text = "/*<script>location.href='//sina.com';</script>*/\nvar x=([{\"d\":\"2026-12-24 14:30:00\",\"o\":\"6.6818\",\"c\":\"6.6821\"}]);";
        assert_eq!(parse_sina(text).unwrap()[0].price, Some(6.6821));
        assert_eq!(parse_sina("null"), None);
    }

    #[test]
    fn search_results() {
        let text = r#"v_hint="us~ixic~\u7eb3\u65af\u8fbe\u514b~nsdk~ZS^us~aapl.oq~Apple~apple~GP^hk~13005~x~y~QZ^jj~000001~z~z~KJ^sh~513300~ETF~e~QDII-ETF""#;
        let ids: Vec<String> = parse_shares(text).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["us.IXIC", "usAAPL", "sh513300", "jj000001"]);
        assert!(parse_shares("v_hint=\"N\";").is_empty() && parse_shares("").is_empty());
        let text = r#"v_hint="jj~110022~\u6613\u65b9\u8fbe~yfd~KJ^sh~518880~\u9ec4\u91d1ETF~hjetf~ETF""#;
        let ids: Vec<String> = parse_shares(text).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["sh518880", "jj110022"], "funds come last");
        let text = "var suggestvalue=\"易方达消费,21,110022,of110022,x;沪深300ETF,22,510300,of510300,x;创业板,22,159915,of159915,x;贵州茅台,11,600519,sh600519,x;腾讯控股,31,00700,00700,x;苹果,41,aapl,aapl,x\";";
        let ids: Vec<String> = parse_sina_search(text).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["sh510300", "sz159915", "sh600519", "hk00700", "usAAPL", "jj110022"]);
        assert!(parse_sina_search("var suggestvalue=\"\";").is_empty() && parse_sina_search("").is_empty());
    }
}
