//! What touches and keys do on the pages of a screen.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Bench, within_a_minute};
use serde_json::{Value, json};

const REMOTE: &str = "AA:BB:CC:DD:EE:FF";

/// The buttons at the bottom of a page.
const BEFORE: (i32, i32) = (174, 496);
const MIDDLE: (i32, i32) = (480, 496);
const NEXT: (i32, i32) = (786, 496);

/// The screens of these tests.
fn with_screens(mut settings: Value) -> Value {
    settings["screens"] = json!([{"id": "aaaa00000001"}, {"id": "aaaa00000002"}, {"id": "ip:192.168.1.70"}]);
    settings
}

/// A screen that tells its charge, as the firmware does.
struct Panel<'a> {
    bench: &'a Bench,
    id: &'static str,
    battery: &'static str,
}

impl Panel<'_> {
    fn about(&self) -> [(&'static str, &'static str); 3] {
        [("user-agent", "PaperAgentFirmware/1.1.2"), ("x-paper-id", self.id), ("x-paper-battery", self.battery)]
    }

    async fn picture(&self) -> Vec<u8> {
        let path = "/api/screen.png?after=-1";
        self.bench.request("GET", path, Value::Null, "192.168.1.50", &self.about()).await.2
    }

    async fn tap(&self, (x, y): (i32, i32)) {
        self.touch(x, y).await;
    }

    async fn touch(&self, x: i32, y: i32) {
        let body = json!({"x": x, "y": y});
        let (status, ..) = self.bench.request("POST", "/api/touch", body, "192.168.1.50", &self.about()).await;
        assert_eq!(status, 200);
    }
}

async fn state(b: &Bench) -> Value {
    b.api("GET", "/api/state", Value::Null).await.1
}

async fn page(b: &Bench) -> String {
    state(b).await["page"].as_str().unwrap().to_string()
}

async fn press(b: &Bench, key: &str) {
    b.core.on_key(REMOTE, key, 1);
    b.core.on_key(REMOTE, key, 0);
    tokio::time::sleep(Duration::from_millis(40)).await;
}

/// Wait until the program has read a folder.
async fn songs_known(b: &Bench, count: u64) {
    let end = Instant::now() + Duration::from_secs(5);
    while state(b).await["library"]["count"] != count {
        assert!(Instant::now() < end, "the folder is not read");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Quiet songs of a minute, with names in the order the list has.
fn songs(folder: &Path, names: &[&str]) {
    let rate = 8000u32;
    let size = rate * 60 * 2;
    let mut head = Vec::from(*b"RIFF");
    head.extend((36 + size).to_le_bytes());
    head.extend(*b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    head.extend(rate.to_le_bytes());
    head.extend((rate * 2).to_le_bytes());
    head.extend(*b"\x02\0\x10\0data");
    head.extend(size.to_le_bytes());
    head.resize(head.len() + size as usize, 0);
    for name in names {
        std::fs::write(folder.join(format!("{name}.wav")), &head).unwrap();
    }
}

#[tokio::test]
async fn everything_that_looks_like_a_button_is_one() {
    let remotes = json!([{"address": REMOTE, "name": "小米蓝牙语音遥控器"}]);
    let b = Bench::new(with_screens(json!({"remotes": remotes, "cities": ["上海", "昆山", "北京"]}))).await;
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    within_a_minute(10).await;
    panel.touch(750, 200).await;
    assert_eq!(page(&b).await, "weather");
    let now = panel.picture().await;
    // The button “未来几天”, and the menu key of a remote.
    panel.tap(MIDDLE).await;
    let coming = panel.picture().await;
    assert_ne!(coming, now);
    panel.tap(MIDDLE).await;
    assert_eq!(panel.picture().await, now, "the same button leads back");
    press(&b, "KEY_COMPOSE").await;
    assert_eq!(panel.picture().await, coming);
    // The other cities are beside it on both pages.
    panel.tap(NEXT).await;
    let other = panel.picture().await;
    assert!(other != coming && other != now, "the next city");
    panel.tap(BEFORE).await;
    assert_eq!(panel.picture().await, coming);
    press(&b, "KEY_COMPOSE").await;
    panel.tap(BEFORE).await;
    let last = panel.picture().await;
    assert!(last != now && last != other, "the row has no end");
    panel.tap(NEXT).await;
    // What does not look like a button is none.
    for (x, y) in [(300, 200), (740, 200), (200, 400), (850, 40)] {
        panel.touch(x, y).await;
        assert_eq!(panel.picture().await, now, "{x}, {y}");
    }
    // Two cities are the same in both directions, so there is one button.
    assert_eq!(b.api("POST", "/api/config", json!({"cities": ["上海", "昆山"]})).await.0, 200);
    let two = panel.picture().await;
    panel.tap(BEFORE).await;
    assert_eq!(panel.picture().await, two);
    panel.tap(NEXT).await;
    assert_ne!(panel.picture().await, two);
    panel.tap(NEXT).await;
    assert_eq!(panel.picture().await, two);
    // The title belongs to the arrow back, and the time opens the clock.
    panel.touch(130, 40).await;
    assert_eq!(page(&b).await, "home");
    panel.touch(480, 40).await;
    assert_eq!(page(&b).await, "clock");
    panel.touch(300, 300).await;
    assert_eq!(page(&b).await, "home");
    press(&b, "KEY_GRAVE").await;
    assert_eq!(page(&b).await, "music", "the TV key");
    // The power key puts the screen to rest, and wakes it up.
    for expected in ["clock", "home", "clock"] {
        press(&b, "KEY_POWER").await;
        assert_eq!(page(&b).await, expected);
    }
}

#[tokio::test]
async fn sources_are_switched_on_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), &["甲 - 一", "乙 - 二", "丙 - 三", "丁 - 四", "戊 - 五", "己 - 六"]);
    let remotes = json!([{"address": REMOTE, "name": "小米蓝牙语音遥控器"}]);
    let settings = json!({"remotes": remotes, "music_dir": folder.path(), "music_sources": ["local", "radio"]});
    let b = Bench::in_real_time(with_screens(settings)).await;
    songs_known(&b, 6).await;
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    let shelf = async || state(&b).await["music_shelf"].as_str().unwrap().to_string();
    panel.touch(750, 420).await;
    assert_eq!(page(&b).await, "music");
    // The button for the list, and the way back with the same one.
    panel.touch(850, 40).await;
    assert_eq!((page(&b).await.as_str(), shelf().await.as_str()), ("music_list", "local"));
    panel.touch(850, 40).await;
    assert_eq!(page(&b).await, "music");
    press(&b, "KEY_COMPOSE").await;
    assert_eq!(page(&b).await, "music_list");
    press(&b, "KEY_COMPOSE").await;
    assert_eq!(page(&b).await, "music");
    press(&b, "KEY_COMPOSE").await;
    // The TV key leads from the list to the song, and stays there.
    for _ in 0..2 {
        press(&b, "KEY_GRAVE").await;
        assert_eq!((page(&b).await.as_str(), shelf().await.as_str()), ("music", "local"));
    }
    press(&b, "KEY_COMPOSE").await;
    // In the list the arrows go to the next source, and back.
    press(&b, "KEY_RIGHT").await;
    assert_eq!((page(&b).await.as_str(), shelf().await.as_str()), ("music_list", "radio"));
    press(&b, "KEY_RIGHT").await;
    assert_eq!(shelf().await, "server", "those that are not searched by themselves follow");
    press(&b, "KEY_LEFT").await;
    press(&b, "KEY_LEFT").await;
    press(&b, "KEY_LEFT").await;
    assert_eq!(shelf().await, "kugou", "the row has no end");
    press(&b, "KEY_RIGHT").await;
    assert_eq!(shelf().await, "local");
    // Every tab can be touched.
    for (tab, name) in ["local", "radio", "server", "netease", "qq", "kugou"].into_iter().enumerate() {
        panel.touch(28 + 151 * tab as i32 + 70, 108).await;
        assert_eq!(shelf().await, name);
    }
    panel.touch(28 + 70, 108).await;
    // A long list is turned over with the buttons below it.
    within_a_minute(8).await;
    let first = panel.picture().await;
    panel.tap(NEXT).await;
    let second = panel.picture().await;
    assert_ne!(first, second);
    panel.tap(BEFORE).await;
    assert_eq!(panel.picture().await, first);
    // A touch on a song plays it.
    panel.touch(200, 236).await;
    let s = state(&b).await;
    assert_eq!((s["page"].as_str(), s["music"]["place"].as_u64()), (Some("music"), Some(2)));
    // Its name leads to the others, and the words do nothing.
    panel.touch(600, 180).await;
    assert_eq!(page(&b).await, "music_list");
    panel.touch(850, 40).await;
    panel.touch(600, 380).await;
    let s = state(&b).await;
    assert_eq!((s["page"].as_str(), s["music"]["playing"].as_bool()), (Some("music"), Some(true)));
    panel.touch(180, 250).await;
    assert_eq!(state(&b).await["music"]["playing"], false, "the cover pauses");
    panel.touch(480, 480).await;
    assert_eq!(state(&b).await["music"]["playing"], true);
}

#[tokio::test]
async fn songs_go_forward_and_back() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), &["甲 - 一", "乙 - 二"]);
    let remotes = json!([{"address": REMOTE, "name": "小米蓝牙语音遥控器"}]);
    let settings = json!({"remotes": remotes, "music_dir": folder.path(), "music_sources": ["local"]});
    let b = Bench::in_real_time(with_screens(settings)).await;
    songs_known(&b, 2).await;
    b.core.action("", "music_toggle", false).await.unwrap();
    // The second at which the song would have begun moves the other way.
    let begin = async || {
        tokio::time::sleep(Duration::from_millis(400)).await;
        state(&b).await["music"]["begin"].as_i64().unwrap()
    };
    let (start, started) = (begin().await, Instant::now());
    let at = async |second: i64| {
        let mut seen = 0;
        for _ in 0..5 {
            seen = start - begin().await;
            // This moment is kept steady, so it may be a little off.
            if (seen - second).abs() <= 3 {
                return;
            }
        }
        panic!("the song is at {seen}, not at {second}");
    };
    press(&b, "KEY_UP").await;
    at(10).await;
    // Quick presses become one jump.
    for _ in 0..3 {
        press(&b, "KEY_UP").await;
    }
    at(40).await;
    press(&b, "KEY_DOWN").await;
    press(&b, "KEY_DOWN").await;
    at(20).await;
    // A key that is held repeats thirty times a second, but takes calm steps.
    b.core.on_key(REMOTE, "KEY_UP", 1);
    for _ in 0..6 {
        b.core.on_key(REMOTE, "KEY_UP", 2);
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    b.core.on_key(REMOTE, "KEY_UP", 0);
    at(40).await;
    // It neither begins before the beginning nor leaves the song.
    for _ in 0..9 {
        press(&b, "KEY_UP").await;
    }
    let s = state(&b).await["music"].clone();
    assert_eq!((s["place"].as_u64(), s["playing"].as_bool()), (Some(1), Some(true)));
    assert_eq!(b.api("POST", "/api/music/seek", json!({"to": 5})).await.0, 200);
    // This is a place in the song, and time has passed since the first one.
    at(5 - started.elapsed().as_secs() as i64).await;
    assert_eq!(b.api("POST", "/api/music/seek", json!({"to": -5})).await.0, 400);
    // A song that rests stays quiet.
    b.core.action("", "music_pause", false).await.unwrap();
    b.core.action("", "music_forward", false).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(state(&b).await["music"]["paused"], true);
    b.core.action("", "music_resume", false).await.unwrap();
    // It stood still for a second.
    at(14).await;
}

#[tokio::test]
async fn the_start_page_shows_the_charge_of_its_own_screen() {
    let b = Bench::new(with_screens(json!({}))).await;
    let one = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    within_a_minute(8).await;
    let full = one.picture().await;
    let preview = async |query: &str| {
        b.request("GET", &format!("/api/preview.png?{query}"), Value::Null, "127.0.0.1", &[]).await.2
    };
    let own = b.request("GET", "/api/screen.png?after=-1", Value::Null, "192.168.1.50", &one.about()).await.2;
    assert_eq!(preview("screen=").await, own, "the control page shows what the only screen shows");
    let low = Panel { battery: "20", ..one };
    let two = Panel { bench: &b, id: "aaaa00000002", battery: "20" };
    let other = two.picture().await;
    assert_ne!(full, other);
    assert_eq!(low.picture().await, other, "the same charge looks the same");
    // So does the clock, and no other page.
    b.core.action("", "open_clock", false).await.unwrap();
    assert_ne!(one.picture().await, two.picture().await);
    assert_eq!(low.picture().await, two.picture().await);
    b.core.action("", "open_weather", false).await.unwrap();
    assert_eq!(low.picture().await, two.picture().await);
    // A browser has no battery, and does not show that of somebody else.
    b.core.action("", "home", false).await.unwrap();
    let tablet = b.request("GET", "/api/screen.png?after=-1", Value::Null, "192.168.1.70", &[]).await.2;
    assert!(tablet != other && tablet != full);
}

/// An address that answers with a state, like those of a smart home.
async fn thermometer() -> String {
    let state = || async { axum::Json(json!({"state": "23.456"})) };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/state", listener.local_addr().unwrap());
    let service = axum::Router::new().route("/state", axum::routing::get(state));
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    address
}

#[tokio::test]
async fn cards_lead_to_what_they_show() {
    let b = Bench::new(with_screens(json!({}))).await;
    tokio::spawn(b.core.clone().run());
    let item =
        json!({"name": "客厅温度", "url": thermometer().await, "path": "state", "template": "{name}是 {value} 度"});
    let (_, saved) = b.api("POST", "/api/endpoints", json!({"operation": "save", "item": item})).await;
    assert_eq!(saved["items"][0]["card"], true);
    let own = format!("tool:{}", saved["items"][0]["id"].as_str().unwrap());
    let arrange = async |kinds: &[&str]| {
        let home: Vec<Value> = kinds.iter().map(|kind| json!({"type": kind})).collect();
        assert_eq!(b.api("POST", "/api/config", json!({"home": home})).await.0, 200);
    };
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    // Any of three can be the large one, which has the left side.
    for (kinds, large, upper, lower) in [
        (["assets", "weather", "music"], "assets", "weather", "music"),
        (["weather", "assets", "calendar"], "weather", "assets", "calendar"),
        (["calendar", "music", "weather"], "calendar", "music", "weather"),
    ] {
        arrange(&kinds).await;
        for ((x, y), expected) in [((200, 200), large), ((750, 200), upper), ((750, 420), lower)] {
            panel.touch(x, y).await;
            assert_eq!(page(&b).await, expected, "{kinds:?}");
            panel.touch(130, 40).await;
            assert_eq!(page(&b).await, "home");
        }
    }
    // Four stand in two columns, and from five on the last place leads to the others.
    arrange(&["assets", "weather", "music", "calendar"]).await;
    panel.touch(750, 420).await;
    assert_eq!(page(&b).await, "calendar");
    // The keys of a remote move the way the cards stand.
    for (keys, expected) in [(["home", "up", "up"], "weather"), (["home", "left", "down"], "music")] {
        for key in keys.into_iter().chain(["confirm"]) {
            b.core.action("", key, false).await.unwrap();
        }
        assert_eq!(page(&b).await, expected, "{keys:?}");
    }
    b.core.action("", "home", false).await.unwrap();
    arrange(&["assets", "weather", "music", "calendar", &own]).await;
    panel.touch(750, 420).await;
    assert_eq!(page(&b).await, "more");
    // The way back is the one that was taken.
    panel.touch(150, 200).await;
    assert_eq!(page(&b).await, "calendar");
    within_a_minute(8).await;
    let now = panel.picture().await;
    panel.tap(NEXT).await;
    let next = panel.picture().await;
    panel.tap(BEFORE).await;
    assert_eq!(panel.picture().await, now);
    panel.tap(BEFORE).await;
    assert!(![&now, &next].contains(&&panel.picture().await), "the month before");
    panel.tap(MIDDLE).await;
    assert_eq!(panel.picture().await, now, "back to today");
    panel.touch(130, 40).await;
    assert_eq!(page(&b).await, "more");
    // The value of the own interface is there, and a touch tells it.
    let end = Instant::now() + Duration::from_secs(5);
    let value = async || state(&b).await["facts"][&own["tool:".len()..]]["value"].clone();
    while value().await != "23.46 度" {
        assert!(Instant::now() < end, "{}", value().await);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panel.touch(480, 200).await;
    b.watch().await;
    assert!(b.mock.spoken().iter().any(|text| text.contains("客厅温度")), "{:?}", b.mock.spoken());
    panel.touch(130, 40).await;
    assert_eq!(page(&b).await, "home");
    // Its card goes with it, or when it is for changing something.
    let id = &own["tool:".len()..];
    let mut item = saved["items"][0].clone();
    item["method"] = json!("POST");
    for change in [json!({"operation": "save", "item": item}), json!({"operation": "delete", "id": id})] {
        arrange(&["assets", "weather", "music", "calendar", &own]).await;
        assert_eq!(b.api("POST", "/api/endpoints", change).await.0, 200);
        let state = state(&b).await;
        assert_eq!((state["config"]["home"].as_array().unwrap().len(), &state["facts"]), (4, &json!({})));
    }
    // Nobody stays on a page without cards.
    arrange(&["assets", "weather", "music", "calendar", "tool:other"]).await;
    panel.touch(750, 420).await;
    assert_eq!(page(&b).await, "more");
    arrange(&["assets", "weather", "music", "calendar"]).await;
    assert_eq!(page(&b).await, "home");
}

#[tokio::test]
async fn a_large_card_steers_the_music() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), &["甲 - 一", "乙 - 二", "丙 - 三"]);
    let home = json!([{"type": "music"}, {"type": "weather"}, {"type": "assets"}]);
    let settings = json!({"home": home, "music_dir": folder.path(), "music_sources": ["local"]});
    let b = Bench::in_real_time(with_screens(settings)).await;
    songs_known(&b, 3).await;
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    let song = async || {
        let s = state(&b).await;
        assert_eq!(s["page"], "home");
        (s["music"]["place"].as_u64(), s["music"]["playing"] == true)
    };
    // Previous, play and next are at the bottom of the card.
    let [before, play, next] = [(154, 458), (294, 458), (434, 458)];
    panel.tap(play).await;
    let (first, playing) = song().await;
    assert!(first.is_some() && playing);
    panel.tap(next).await;
    let (second, _) = song().await;
    assert_ne!(first, second);
    panel.tap(before).await;
    assert_eq!(song().await.0, first);
    panel.tap(play).await;
    assert!(!song().await.1);
    // Everything else on the card leads to the page.
    panel.touch(294, 200).await;
    assert_eq!(page(&b).await, "music");
    // A small card has no buttons.
    panel.touch(130, 40).await;
    let home = json!([{"type": "weather"}, {"type": "music"}, {"type": "assets"}]);
    assert_eq!(b.api("POST", "/api/config", json!({"home": home})).await.0, 200);
    panel.touch(750, 270).await;
    assert_eq!(page(&b).await, "music");
}

#[tokio::test]
async fn a_slow_station_does_not_stop_the_next_touch() {
    // It takes the connection but never says a word.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/stream", silent.local_addr().unwrap());
    let stations = json!([{"name": "慢台", "url": address}]);
    let b = Bench::new(with_screens(json!({"stations": stations, "music_sources": ["radio"]}))).await;
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    b.api("POST", "/api/music/source", json!({"source": "radio"})).await;
    let started = Instant::now();
    panel.touch(200, 190).await;
    assert!(started.elapsed() < Duration::from_millis(900), "{:?}", started.elapsed());
    let started = Instant::now();
    panel.touch(130, 40).await;
    assert!(started.elapsed() < Duration::from_millis(200), "{:?}", started.elapsed());
    assert_eq!(page(&b).await, "music");
    assert_eq!(b.api("POST", "/api/music/source", json!({"source": "tape"})).await.0, 400);
    // Without the internet the reason is told instead of a list.
    let (status, answer) = b.api("GET", "/api/music/shelf?source=server", Value::Null).await;
    assert_eq!((status.as_u16(), answer["tracks"].as_array().unwrap().len()), (200, 0));
    assert!(answer["problem"].as_str().unwrap().contains("音乐服务器"));
}
