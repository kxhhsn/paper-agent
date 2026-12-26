//! Prices and their charts, from public market pages, from single addresses of
//! the user, and from a quote service of their own.

pub mod own;
pub mod public;

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};

use crate::config::Symbol;
use crate::http::{self, Http};
use crate::render::pages::number;
use crate::render::scene::{self, Chart, Point, Window};
use crate::util::unix_now;

pub type Quote = Map<String, Value>;

const PATIENCE: Duration = Duration::from_secs(8);
const LIMIT: usize = 8 * 1024 * 1024;
pub const WINDOW: i64 = 24 * 3600;
const PAGE: usize = 1000;
const MAX_PAGES: usize = 12;
const DRAW_POINTS: usize = 180;
const TROY_OUNCE_GRAMS: f64 = 31.1034768;
const FX_MAX_AGE: i64 = 6 * 3600;

/// Metals quoted in yuan per gram, derived from dollars per ounce when the
/// service has no history of its own.
pub fn converted_metal(symbol: &str) -> Option<&'static str> {
    match symbol {
        "LOCAL:XAUCNYG" => Some("OANDA:XAUUSD"),
        "LOCAL:XAGCNYG" => Some("OANDA:XAGUSD"),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub points: Vec<Point>,
    pub status: Option<String>,
    pub window: Option<(i64, i64)>,
    pub stale: bool,
}

/// One row of the service. Only positive finite numbers count.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub time: Option<f64>,
    pub price: Option<f64>,
    pub currency: String,
    pub resolution: Option<f64>,
}

fn positive(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0)
}

pub fn records(rows: &Value) -> Option<Vec<Record>> {
    let rows = rows.as_array()?;
    Some(
        rows.iter()
            .filter_map(Value::as_object)
            .map(|row| {
                let price = row.get("price").filter(|v| !v.is_null()).or_else(|| row.get("close"));
                Record {
                    time: positive(row.get("timestamp")),
                    price: positive(price),
                    currency: row.get("currency").and_then(Value::as_str).unwrap_or("").to_string(),
                    resolution: positive(row.get("resolution_seconds")),
                }
            })
            .collect(),
    )
}

pub async fn fetch_quotes(http: &Http, base: &str) -> Option<Vec<Quote>> {
    let request = http.lan().get(format!("{base}/api/v1/quotes")).timeout(PATIENCE);
    let (status, data) = http::json(request, LIMIT).await.ok()?;
    let rows = data.get("quotes").filter(|_| status == 200)?.as_array()?;
    Some(rows.iter().filter_map(|row| row.as_object().cloned()).collect())
}

struct Fetched {
    records: Vec<Record>,
    status: Option<String>,
}

async fn fetch_records(http: &Http, base: &str, symbol: &str, since: i64) -> Option<Fetched> {
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    let mut status = None;
    for _ in 0..MAX_PAGES {
        let mut url =
            format!("{base}/api/v1/history?symbol={}&limit={PAGE}", utf8_percent_encode(symbol, NON_ALPHANUMERIC));
        if let Some(cursor) = &cursor {
            url.push_str("&cursor=");
            url.extend(utf8_percent_encode(cursor, NON_ALPHANUMERIC));
        }
        let (code, data) = http::json(http.lan().get(url).timeout(PATIENCE), LIMIT).await.ok()?;
        if code != 200 {
            return None;
        }
        let page = match data.get("records") {
            None => Vec::new(),
            Some(rows) => records(rows)?,
        };
        status = data.get("history_status").and_then(Value::as_str).map(str::to_string);
        let next = data.get("next_cursor").and_then(|c| match c {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        let reached = page.iter().any(|r| r.time.is_some_and(|t| t <= since as f64));
        let empty = page.is_empty();
        all.extend(page);
        if reached || empty || next.is_none() || next == cursor {
            break;
        }
        cursor = next;
    }
    Some(Fetched { records: all, status })
}

/// Prices of one currency, oldest first; the first record of a moment wins
/// because the service answers from newest to oldest.
fn prices(records: &[Record], currency: &str) -> Vec<(f64, f64)> {
    let mut by_time: BTreeMap<u64, f64> = BTreeMap::new();
    for r in records {
        if let (Some(time), Some(price)) = (r.time, r.price)
            && (r.currency.is_empty() || r.currency == currency)
        {
            by_time.entry(time.to_bits()).or_insert(price);
        }
    }
    // Positive floats sort the same way as their bit patterns.
    by_time.into_iter().map(|(t, p)| (f64::from_bits(t), p)).collect()
}

/// Dollars per ounce to yuan per gram, using the rate known at that time.
pub fn convert_metal(metal: &[Record], fx: &[Record]) -> Vec<Record> {
    let rates = prices(fx, "CNY");
    prices(metal, "USD")
        .into_iter()
        .filter_map(|(time, price)| {
            let index = rates.partition_point(|(t, _)| *t <= time).checked_sub(1)?;
            let (stamp, rate) = rates[index];
            (time - stamp <= FX_MAX_AGE as f64).then(|| Record {
                time: Some(time),
                price: Some(price * rate / TROY_OUNCE_GRAMS),
                currency: "CNY".into(),
                resolution: None,
            })
        })
        .collect()
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 1 { values[n / 2] } else { (values[n / 2 - 1] + values[n / 2]) / 2.0 }
}

/// Observed points inside the window, split where data is missing and thinned
/// for the panel without losing the ends or the extremes.
pub fn chart_points(records: &[Record], start: i64, end: i64, interval: Option<f64>) -> Vec<Point> {
    let mut by_time: BTreeMap<u64, &Record> = BTreeMap::new();
    for r in records {
        if let (Some(time), Some(_)) = (r.time, r.price)
            && time >= start as f64
            && time <= end as f64
        {
            by_time.entry(time.to_bits()).or_insert(r);
        }
    }
    let rows: Vec<(f64, &Record)> = by_time.into_iter().map(|(t, r)| (f64::from_bits(t), r)).collect();
    if rows.is_empty() {
        return Vec::new();
    }
    let interval = interval.filter(|v| v.is_finite() && *v > 0.0).unwrap_or_else(|| {
        let mut gaps: Vec<f64> = rows.windows(2).map(|w| w[1].0 - w[0].0).collect();
        if gaps.len() >= 4 {
            return median(&mut gaps);
        }
        let mut known: Vec<f64> = rows.iter().filter_map(|(_, r)| r.resolution).collect();
        if known.is_empty() { 60.0 } else { median(&mut known) }
    });
    let gap = (interval * 3.0).max(180.0);
    let mut segment = 0;
    let mut points: Vec<Point> = Vec::with_capacity(rows.len());
    for (i, (time, record)) in rows.iter().enumerate() {
        if i > 0 && time - rows[i - 1].0 > gap {
            segment += 1;
        }
        points.push(Point { time: *time, price: record.price.unwrap_or(0.0), segment });
    }
    if points.len() <= DRAW_POINTS {
        return points;
    }
    let last = points.len() - 1;
    let mut keep: Vec<usize> = (0..DRAW_POINTS - 2)
        .map(|i| (i as f64 * last as f64 / (DRAW_POINTS - 3) as f64).round_ties_even() as usize)
        .collect();
    let low = (0..points.len()).reduce(|a, b| if points[b].price < points[a].price { b } else { a });
    let high = (0..points.len()).reduce(|a, b| if points[b].price > points[a].price { b } else { a });
    keep.extend(low);
    keep.extend(high);
    keep.sort_unstable();
    keep.dedup();
    keep.into_iter().map(|i| points[i]).collect()
}

pub async fn fetch_history(http: &Http, base: &str, symbol: &str, interval: Option<f64>) -> History {
    let end = unix_now() as i64;
    let start = end - WINDOW;
    let failed = History { status: Some("error".into()), ..Default::default() };
    let Some(native) = fetch_records(http, base, symbol, start).await else { return failed };
    let mut points = chart_points(&native.records, start, end, interval);
    let mut status = native.status;
    if let Some(metal) = converted_metal(symbol)
        && points.len() < 2
    {
        let (metal, fx) = tokio::join!(
            fetch_records(http, base, metal, start),
            fetch_records(http, base, "FX_IDC:USDCNY", start - FX_MAX_AGE),
        );
        let (Some(metal), Some(fx)) = (metal, fx) else { return failed };
        points = chart_points(&convert_metal(&metal.records, &fx.records), start, end, interval);
        status = Some("converted".into());
    }
    History { points, status, window: Some((start, end)), stale: false }
}

/// A usable chart is not replaced by an empty, older or completely flat one.
pub fn keep_better(previous: &History, fetched: History) -> History {
    let (old, new) = (&previous.points, &fetched.points);
    let stale = || History { stale: true, ..previous.clone() };
    let (Some(old_last), Some(new_last)) = (old.last(), new.last()) else {
        return if old.is_empty() { fetched } else { stale() };
    };
    let varies = |points: &[Point]| points.iter().any(|p| p.price != points[0].price);
    if (new.len() == 1 && old.len() > 1)
        || new_last.time < old_last.time
        || (new_last.time == old_last.time && new_last.price == old_last.price)
        || (!varies(new) && varies(old))
    {
        return stale();
    }
    fetched
}

pub fn symbol(quote: &Quote) -> &str {
    quote.get("symbol").and_then(Value::as_str).unwrap_or("")
}

/// Text of a field that may also arrive as a number.
fn field(quote: &Quote, name: &str) -> String {
    match quote.get(name) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Quotes of the user's own service that were chosen, or all of them.
pub fn selected(quotes: Vec<Quote>, symbols: &[String]) -> Vec<Quote> {
    if symbols.is_empty() {
        return quotes;
    }
    let by_symbol: HashMap<&str, &Quote> = quotes.iter().map(|q| (symbol(q), q)).collect();
    symbols.iter().filter_map(|s| by_symbol.get(s.as_str()).map(|q| (*q).clone())).collect()
}

/// Stands for a price that could not be read yet.
pub fn blank(symbol: &Symbol) -> Quote {
    let value = json!({"symbol": symbol.id, "name": symbol.name});
    value.as_object().cloned().unwrap_or_default()
}

/// A short row of the start page: name, price and change.
pub fn row(quote: &Quote) -> (String, String, Option<f64>) {
    let price = quote.get("price").and_then(Value::as_f64);
    let decimals = if price.is_some_and(|p| p.abs() < 10.0) { 4 } else { 2 };
    let name = Some(field(quote, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| symbol(quote).to_string());
    (name, number(price, decimals, ""), quote.get("change_percent").and_then(Value::as_f64))
}

pub fn scene(shown: &[Quote], index: usize, error: &str, histories: &HashMap<String, History>) -> scene::Assets {
    if shown.is_empty() {
        let message = if error.is_empty() { "还没有选择要显示的行情" } else { error };
        return scene::Assets::Empty(message.to_string());
    }
    let index = index.min(shown.len() - 1);
    let q = &shown[index];
    let first = |q: &Quote, names: &[&str]| names.iter().map(|n| field(q, n)).find(|s| !s.is_empty());
    let name = |q: &Quote| first(q, &["name", "symbol"]).unwrap_or_else(|| "--".into());
    let stamp = first(q, &["updated_at", "timestamp"]).unwrap_or_else(|| error.to_string());
    let unit: Vec<String> = ["currency", "unit"].iter().map(|n| field(q, n)).filter(|s| !s.is_empty()).collect();
    let chart = histories.get(symbol(q)).map(|h| Chart {
        converted: h.status.as_deref() == Some("converted"),
        session: h.status.as_deref() == Some("session"),
        stale: h.stale,
        window: h.window.map(|(start, end)| Window {
            start: start as f64,
            end: end as f64,
            labels: (minute(start), minute(end)),
        }),
        points: h.points.clone(),
    });
    scene::Assets::Quote(Box::new(scene::Quote {
        position: (index + 1, shown.len()),
        beside: scene::beside(&shown.iter().map(name).collect::<Vec<_>>(), index),
        name: name(q),
        price: q.get("price").and_then(Value::as_f64),
        unit: unit.join(" / "),
        change: q.get("change_percent").and_then(Value::as_f64),
        // Funds have a word instead of the time.
        stamp: if stamp.ends_with(|c: char| c.is_ascii_digit()) { format!("{stamp} 更新") } else { stamp },
        chart: chart.unwrap_or_default(),
    }))
}

fn minute(time: i64) -> String {
    let zone = crate::localtime::zone();
    jiff::Timestamp::from_second(time)
        .map(|t| t.to_zoned_datetime(zone).strftime("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// The one quote a name or code refers to.
pub fn find<'a>(quotes: &'a [Quote], name: &str) -> Option<&'a Quote> {
    let key = name.trim().to_lowercase();
    if key.is_empty() {
        return None;
    }
    let lower = |q: &Quote, f: &str| field(q, f).to_lowercase();
    if let Some(q) = quotes.iter().find(|q| lower(q, "symbol") == key || lower(q, "name") == key) {
        return Some(q);
    }
    let alias = match key.as_str() {
        "人民币黄金" | "金价" => "local:xaucnyg",
        "人民币白银" | "银价" => "local:xagcnyg",
        "比特币" => "binance:btcusdt",
        "国际黄金" => "oanda:xauusd",
        "国际白银" => "oanda:xagusd",
        _ => "",
    };
    if !alias.is_empty()
        && let Some(quote) = quotes.iter().find(|q| lower(q, "symbol") == alias)
    {
        return Some(quote);
    }
    let mut matches = quotes.iter().filter(|q| format!("{} {}", lower(q, "name"), lower(q, "symbol")).contains(&key));
    matches.next().filter(|_| matches.next().is_none())
}

/// Fields a model may see.
pub fn projection(quote: &Quote, stale: bool) -> Value {
    let mut out = Map::new();
    for name in
        ["symbol", "name", "price", "change_percent", "currency", "unit", "market_time", "collected_at", "status"]
    {
        out.insert(name.into(), quote.get(name).cloned().unwrap_or(Value::Null));
    }
    out.insert("stale".into(), json!(stale));
    Value::Object(out)
}

/// A quote as a sentence.
pub fn spoken(quote: &Quote, label: &str, stale: bool) -> String {
    let name = Some(field(quote, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| label.to_string());
    let Some(price) = quote.get("price").filter(|p| p.is_number()) else { return format!("{name}暂无报价。") };
    let unit: Vec<String> = ["currency", "unit"].iter().map(|n| field(quote, n)).filter(|s| !s.is_empty()).collect();
    let mut out = format!("{name}{}报价 {price} {}", if stale { "上次" } else { "最新" }, unit.join(" "));
    // Points of an index have no unit.
    out.truncate(out.trim_end().len());
    match quote.get("change_percent").and_then(Value::as_f64) {
        Some(0.0) => out.push_str("，涨跌持平"),
        Some(change) => {
            let direction = if change > 0.0 { "上涨" } else { "下跌" };
            out.push_str(&format!("，{direction} {:.2}%", change.abs()));
        }
        None => {}
    }
    out + "。"
}

/// History for a model: at most about 36 samples.
pub fn samples(history: &History) -> Value {
    let rows = &history.points;
    let step = (rows.len() / 36).max(1);
    let mut list: Vec<Value> = rows.iter().step_by(step).map(|p| json!({"time": p.time, "price": p.price})).collect();
    if let Some(last) = rows.last()
        && !(rows.len() - 1).is_multiple_of(step)
    {
        list.push(json!({"time": last.time, "price": last.price}));
    }
    json!({"status": history.status, "stale": history.stale, "window_start": history.window.map(|w| w.0),
           "window_end": history.window.map(|w| w.1), "samples": list})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_is_one_sentence() {
        let quote = |change: Value| -> Quote {
            json!({"name": "贵州茅台", "price": 1526.75, "currency": "元", "change_percent": change})
                .as_object()
                .unwrap()
                .clone()
                .into_iter()
                .collect()
        };
        assert_eq!(spoken(&quote(json!(-0.592)), "茅台", false), "贵州茅台最新报价 1526.75 元，下跌 0.59%。");
        assert_eq!(spoken(&quote(json!(0)), "茅台", true), "贵州茅台上次报价 1526.75 元，涨跌持平。");
        assert_eq!(spoken(&quote(Value::Null), "茅台", false), "贵州茅台最新报价 1526.75 元。");
        assert_eq!(spoken(&Quote::default(), "茅台", false), "茅台暂无报价。");
    }
}
