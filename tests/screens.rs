//! What touches and keys do on the pages of a screen.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::Bench;
use serde_json::{Value, json};

const REMOTE: &str = "AA:BB:CC:DD:EE:FF";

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

    async fn touch(&self, x: i32, y: i32) {
        self.send(json!({"x": x, "y": y})).await;
    }

    async fn send(&self, body: Value) {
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
    let b = Bench::new(json!({"remotes": remotes, "cities": ["上海", "昆山"]})).await;
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    panel.touch(480, 300).await;
    assert_eq!(page(&b).await, "weather");
    let now = panel.picture().await;
    // The button “未来几天”, the name of the city and the menu key.
    panel.touch(850, 40).await;
    let coming = panel.picture().await;
    assert_ne!(coming, now);
    panel.touch(850, 40).await;
    assert_eq!(panel.picture().await, now, "the same button leads back");
    panel.touch(750, 300).await;
    assert_eq!(panel.picture().await, coming);
    // Arrows that are not shown must not change the city.
    panel.touch(900, 130).await;
    assert_eq!(panel.picture().await, now);
    press(&b, "KEY_COMPOSE").await;
    assert_eq!(panel.picture().await, coming);
    press(&b, "KEY_COMPOSE").await;
    assert_eq!(panel.picture().await, now);
    panel.touch(900, 130).await;
    let other = panel.picture().await;
    assert!(other != now && other != coming, "the next city");
    // The title belongs to the arrow back, and the time opens the clock.
    panel.touch(130, 40).await;
    assert_eq!(page(&b).await, "home");
    panel.touch(480, 40).await;
    assert_eq!(page(&b).await, "clock");
    panel.touch(300, 300).await;
    assert_eq!(page(&b).await, "home");
    press(&b, "KEY_GRAVE").await;
    assert_eq!(page(&b).await, "clock", "the TV key, away from the music");
}

#[tokio::test]
async fn sources_are_switched_on_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), &["甲 - 一", "乙 - 二", "丙 - 三", "丁 - 四", "戊 - 五", "己 - 六"]);
    let remotes = json!([{"address": REMOTE, "name": "小米蓝牙语音遥控器"}]);
    let settings = json!({"remotes": remotes, "music_dir": folder.path(), "music_sources": ["local", "radio"]});
    let b = Bench::in_real_time(settings).await;
    songs_known(&b, 6).await;
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    let shelf = async || state(&b).await["music_shelf"].as_str().unwrap().to_string();
    panel.touch(800, 300).await;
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
    // The TV key goes on to the next source, the arrows go there and back.
    press(&b, "KEY_GRAVE").await;
    assert_eq!((page(&b).await.as_str(), shelf().await.as_str()), ("music_list", "radio"));
    press(&b, "KEY_GRAVE").await;
    assert_eq!(shelf().await, "server", "those that are not searched by themselves follow");
    press(&b, "KEY_LEFT").await;
    press(&b, "KEY_LEFT").await;
    press(&b, "KEY_LEFT").await;
    assert_eq!(shelf().await, "kugou", "the row has no end");
    press(&b, "KEY_RIGHT").await;
    assert_eq!(shelf().await, "local");
    // Every tab can be touched.
    for (tab, name) in ["local", "radio", "server", "netease", "qq", "kugou"].into_iter().enumerate() {
        panel.touch(28 + 151 * tab as i32 + 70, 110).await;
        assert_eq!(shelf().await, name);
    }
    panel.touch(670, 40).await;
    assert_eq!(shelf().await, "local", "the button in the header");
    // A long list is turned over with the buttons beside it.
    let first = panel.picture().await;
    panel.touch(506, 490).await;
    let second = panel.picture().await;
    assert_ne!(first, second);
    panel.touch(506, 180).await;
    assert_eq!(panel.picture().await, first);
    // A touch on a song plays it, one on the cover as well.
    panel.touch(200, 290).await;
    let s = state(&b).await;
    assert_eq!((s["page"].as_str(), s["music"]["place"].as_u64()), (Some("music"), Some(2)));
    panel.touch(760, 250).await;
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
    let b = Bench::in_real_time(settings).await;
    songs_known(&b, 2).await;
    b.core.action("", "music_toggle", false).await.unwrap();
    // The second at which the song would have begun moves the other way.
    let begin = async || {
        tokio::time::sleep(Duration::from_millis(400)).await;
        state(&b).await["music"]["begin"].as_i64().unwrap()
    };
    let start = begin().await;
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
    at(5).await;
    assert_eq!(b.api("POST", "/api/music/seek", json!({"to": -5})).await.0, 400);
    // The wheel of a screen without a remote still changes the volume.
    let panel = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
    panel.send(json!({"key": "up"})).await;
    at(5).await;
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
    let b = Bench::new(json!({})).await;
    let one = Panel { bench: &b, id: "aaaa00000001", battery: "83" };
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
    // Other pages do not tell it.
    b.core.action("", "open_weather", false).await.unwrap();
    assert_eq!(low.picture().await, two.picture().await);
    // A browser has no battery, and does not show that of somebody else.
    b.core.action("", "home", false).await.unwrap();
    let tablet = b.request("GET", "/api/screen.png?after=-1", Value::Null, "192.168.1.70", &[]).await.2;
    assert!(tablet != other && tablet != full);
}

#[tokio::test]
async fn a_slow_station_does_not_stop_the_next_touch() {
    // It takes the connection but never says a word.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/stream", silent.local_addr().unwrap());
    let stations = json!([{"name": "慢台", "url": address}]);
    let b = Bench::new(json!({"stations": stations, "music_sources": ["radio"]})).await;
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
