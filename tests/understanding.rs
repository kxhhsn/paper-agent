//! Compares how sentences and data are understood with recorded answers.

use paper_agent::intents::{self, WeatherAsk};
use paper_agent::memory::{self, Context};
use paper_agent::music::library;
use paper_agent::quotes::{self, History};
use paper_agent::render::scene::Point;
use paper_agent::{urls, weather};
use serde_json::{Value, json};

fn path(name: &str) -> String {
    format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(path(name)).unwrap()).unwrap()
}

/// Collects differences so that one run shows all of them.
#[derive(Default)]
struct Diff(Vec<String>);

impl Diff {
    fn check(&mut self, what: &str, input: &Value, expected: &Value, got: Value) {
        // 1 and 1.0 are the same number.
        let same_number = expected.is_number() && expected.as_f64() == got.as_f64();
        if *expected != got && !same_number {
            self.0.push(format!("{what} {input}\n    expected {expected}\n    got      {got}"));
        }
    }
    fn finish(self) {
        assert!(self.0.is_empty(), "{} differences:\n{}", self.0.len(), self.0[..self.0.len().min(25)].join("\n"));
    }
}

const COLUMNS: [&str; 10] =
    ["screen", "music", "sourced", "follow-up", "weather", "negated", "forecast", "fact", "key", "quote"];

/// Everything that is found out about a sentence, spoken on a Thursday.
fn understood(text: &str) -> [Value; 10] {
    let screen = intents::screen_command(text).map(|(actions, reply)| json!([actions, reply]));
    let music = intents::music_command(text).map(|(action, query)| json!([action.name(), query]));
    let weather = match intents::weather_ask(text, 3) {
        None => Value::Null,
        Some(WeatherAsk::Unclear) => json!("unclear"),
        Some(WeatherAsk::City(city, days)) => json!([city, days.map(|d| [d.start, d.end])]),
    };
    [
        json!(screen),
        json!(music),
        json!(intents::sourced_music_command(text)),
        json!(intents::follow_up(text).map(|f| f.name())),
        json!(intents::is_weather_request(text)),
        json!(intents::weather_negated(text)),
        weather,
        json!(intents::fact_text(text)),
        json!(intents::transcript_key(text)),
        json!(intents::quote_label(text)),
    ]
}

#[test]
fn sentences_are_understood_the_same_way() {
    let mut diff = Diff::default();
    for row in fixture("sentences").as_array().unwrap() {
        for ((what, expected), got) in
            COLUMNS.iter().zip(&row.as_array().unwrap()[1..]).zip(understood(row[0].as_str().unwrap()))
        {
            diff.check(what, &row[0], expected, got);
        }
    }
    diff.finish();
}

/// Writes down how sentences are understood now, after a wanted change:
/// `cargo test --test understanding record -- --ignored`, then look at the difference.
#[test]
#[ignore]
fn record_sentences() {
    let rows: Vec<Value> = fixture("sentences")
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let mut out = vec![row[0].clone()];
            out.extend(understood(row[0].as_str().unwrap()));
            json!(out)
        })
        .collect();
    let lines: Vec<String> = rows.iter().map(Value::to_string).collect();
    std::fs::write(path("sentences"), format!("[{}]\n", lines.join(",\n"))).unwrap();
}

#[test]
fn replies_numbers_and_facts() {
    let mut diff = Diff::default();
    let replies = fixture("replies");
    for row in replies["clean"].as_array().unwrap() {
        diff.check("clean", &row[0], &row[1], json!(intents::clean_reply(row[0].as_str().unwrap())));
    }
    for row in replies["echo"].as_array().unwrap() {
        let got = intents::remove_opening_echo(row[0].as_str().unwrap(), row[1].as_str().unwrap());
        diff.check("echo", &json!([row[0], row[1]]), &row[2], json!(got));
    }
    for row in fixture("numbers").as_array().unwrap() {
        diff.check("number", &row[0], &row[1], json!(weather::speak_number(row[0].as_f64().unwrap())));
    }
    for row in fixture("slots").as_array().unwrap() {
        let slot =
            intents::fact_slot(row[0].as_str().unwrap()).map(|i| ["name", "nickname", "home", "birthday"][i as usize]);
        diff.check("slot", &row[0], &row[1], json!(slot));
    }
    diff.finish();
}

#[test]
fn addresses_are_accepted_alike() {
    let mut diff = Diff::default();
    let all = fixture("addresses");
    // Only acceptance and the normalised address matter, not the wording.
    for row in all["online"].as_array().unwrap() {
        let expected = row[1].get("ok").cloned().unwrap_or(Value::Null);
        let got = urls::online_base(row[0].as_str().unwrap()).map_or(Value::Null, |s| json!(s));
        diff.check("online", &row[0], &expected, got);
    }
    diff.finish();
}

#[test]
fn charts_match() {
    let all = fixture("charts");
    let mut diff = Diff::default();
    // The service sends rows from new to old.
    let rows = |v: &Value| {
        let mut rows = v.as_array().unwrap().clone();
        rows.reverse();
        quotes::records(&json!(rows)).unwrap()
    };
    for (i, case) in all["charts"].as_array().unwrap().iter().enumerate() {
        let (start, end) = (case["start"].as_i64().unwrap(), case["end"].as_i64().unwrap());
        let got = quotes::chart_points(&rows(&case["rows"]), start, end, case["interval"].as_f64());
        let got: Vec<Value> = got.iter().map(|p| json!([p.time as i64, p.price, p.segment])).collect();
        let expected: Vec<Value> =
            case["points"].as_array().unwrap().iter().map(|p| json!([p[0], p[1].as_f64().unwrap(), p[2]])).collect();
        diff.check("chart", &json!(i), &json!(expected), json!(got));
    }
    let converted = quotes::convert_metal(&rows(&all["metal"]), &rows(&all["fx"]));
    let expected = all["converted"].as_array().unwrap();
    assert_eq!(converted.len(), expected.len());
    for (got, want) in converted.iter().zip(expected) {
        assert_eq!(got.time, want[0].as_f64());
        assert!((got.price.unwrap() - want[1].as_f64().unwrap()).abs() < 1e-9);
    }
    let history = |v: &Value| History {
        points: v
            .as_array()
            .unwrap()
            .iter()
            .map(|p| Point { time: p[0].as_f64().unwrap(), price: p[1].as_f64().unwrap(), segment: 0 })
            .collect(),
        ..Default::default()
    };
    for row in all["keep"].as_array().unwrap() {
        let got = quotes::keep_better(&history(&row[0]), history(&row[1]));
        let points: Vec<Value> = got.points.iter().map(|p| json!([p.time as i64, p.price as i64])).collect();
        diff.check("keep", &json!([row[0], row[1]]), &json!([row[2], row[3]]), json!([points, got.stale]));
    }
    diff.finish();
}

#[test]
fn memory_selection_matches() {
    let all = fixture("memory");
    let data: Context = serde_json::from_value(all["data"].clone()).unwrap();
    let mut diff = Diff::default();
    for case in all["cases"].as_array().unwrap() {
        let got = memory::for_model(&data, case[0].as_u64().unwrap() as usize, case[1].as_u64().unwrap() as usize);
        diff.check("memory", &json!([case[0], case[1]]), &case[2], json!(got));
    }
    diff.finish();
}

#[test]
fn music_names_match() {
    let all = fixture("music");
    let mut diff = Diff::default();
    for row in all["normalize"].as_array().unwrap() {
        diff.check("normalize", &row[0], &row[1], json!(library::music_name(row[0].as_str().unwrap())));
    }
    for row in all["track_names"].as_array().unwrap() {
        diff.check("names", &row[0], &row[1], json!(library::track_names(row[0].as_str().unwrap())));
    }
    diff.finish();
}
