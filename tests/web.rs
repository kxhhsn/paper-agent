//! The API of the control page and of the panel.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::{Bench, within_a_minute};
use futures_util::StreamExt;
use serde_json::{Value, json};

#[tokio::test]
async fn the_panel_gets_pictures_and_sends_touches() {
    let b = Bench::new(json!({"screens": [{"id": "ip:192.168.1.50"}]})).await;
    let panel = "192.168.1.50";
    within_a_minute(8).await;
    let (status, headers, body) = b.request("GET", "/api/picture?after=-1", Value::Null, panel, &[]).await;
    assert_eq!(status, 200);
    let version: i64 = headers["x-frame-version"].to_str().unwrap().parse().unwrap();
    assert!(version > 0 && version < 1 << 31, "firmware keeps the version in 32 bits");
    // One bit for every pixel, then a byte about the shades and their area.
    let plane = |body: &[u8]| {
        let mut bits = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(body), &mut bits).unwrap();
        bits
    };
    let first = plane(&body);
    assert_eq!((first.len(), &first[64_800..]), (64_809, &[0; 9][..]), "a page without shades");
    assert!(headers.get("x-frame-base").is_none() && headers["x-idle"] == "0");
    // It is the picture that a browser shows.
    let (_, _, png) = b.request("GET", "/api/screen.png?after=-1", Value::Null, panel, &[]).await;
    let seen = image::load_from_memory(&png).unwrap().to_luma8();
    assert_eq!(seen.dimensions(), (960, 540));
    let byte = |run: &[u8]| run.iter().fold(0, |bits, v| bits << 1 | (*v >= 128) as u8);
    assert!(seen.as_raw().chunks(8).map(byte).eq(first[..64_800].iter().copied()));
    let screens = b.api("GET", "/api/state", Value::Null).await.1["screens"].clone();
    assert_eq!((screens[0]["id"].as_str(), screens[0]["online"].as_bool()), (Some("ip:192.168.1.50"), Some(true)));

    // An unchanged picture costs no body.
    let same = format!("/api/picture?after={version}");
    let (status, headers, body) = b.request("GET", &same, Value::Null, panel, &[]).await;
    assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0));
    assert_eq!(headers["x-frame-version"], version.to_string().as_str());

    // Touching the card of the weather opens its page.
    let (status, _, _) = b.request("POST", "/api/touch", json!({"x": 750, "y": 200}), panel, &[]).await;
    assert_eq!(status, 200);
    let (status, headers, _) = b.request("GET", &same, Value::Null, panel, &[]).await;
    assert_eq!(status, 200);
    let newer: i64 = headers["x-frame-version"].to_str().unwrap().parse().unwrap();
    assert!(newer > version);
    // The volume appears for a moment. Only that much is sent.
    b.core.action("", "volume_up", false).await.unwrap();
    let (_, headers, part) = b.request("GET", &format!("/api/picture?after={newer}"), Value::Null, panel, &[]).await;
    assert_eq!(headers["x-frame-base"], newer.to_string().as_str());
    assert!(part.len() < 4000 && plane(&part)[..64_800].iter().filter(|b| **b != 0).count() < 8000, "{}", part.len());
    assert_eq!(b.api("GET", "/api/state", Value::Null).await.1["page"], "weather");
    let (status, _, answer) = b.request("POST", "/api/touch", json!({"x": 960, "y": 1}), panel, &[]).await;
    assert_eq!((status, answer.as_slice()), (StatusCode::BAD_REQUEST, "{\"error\":\"坐标越界\"}".as_bytes()));
}

#[tokio::test]
async fn a_waiting_panel_gets_the_next_picture_at_once() {
    let b = Bench::new(json!({"screens": [{"id": "7cdfa1b2c3d4"}]})).await;
    let about = [
        ("user-agent", "PaperAgentFirmware/1.1.0"),
        ("x-paper-id", "7CDFA1B2C3D4"),
        ("x-paper-model", "PaperS3"),
        ("x-paper-battery", "83"),
        ("x-paper-signal", "-52"),
    ];
    let get = async |path: &str| b.request("GET", path, Value::Null, "192.168.1.50", &about).await;
    within_a_minute(8).await;
    let version = get("/api/picture?after=-1&wait=10").await.1["x-frame-version"].to_str().unwrap().to_string();
    let started = std::time::Instant::now();
    let waiting = format!("/api/picture?after={version}&wait=10");
    let change = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        b.core.action("", "open_music", false).await.unwrap();
    };
    let ((status, headers, _), _) = tokio::join!(get(&waiting), change);
    assert_eq!(status, 200);
    assert_ne!(headers["x-frame-version"].to_str().unwrap(), version);
    let took = started.elapsed();
    assert!(took > Duration::from_millis(140) && took < Duration::from_millis(600), "{took:?}");
    // The screen learns whose it is, and does not follow another computer.
    let id = headers["x-agent-id"].to_str().unwrap().to_string();
    assert_eq!(b.api("GET", "/api/state", Value::Null).await.1["app"]["id"], json!(id));
    // Without a change the answer comes after the given time.
    let version = headers["x-frame-version"].to_str().unwrap();
    let started = std::time::Instant::now();
    assert_eq!(get(&format!("/api/picture?after={version}&wait=1")).await.0, StatusCode::NOT_MODIFIED);
    assert!(started.elapsed() >= Duration::from_millis(990));
    let state = b.api("GET", "/api/state", Value::Null).await.1;
    assert_eq!(
        state["screens"],
        json!([{"id": "7cdfa1b2c3d4", "name": "", "show": "", "kind": "papers3", "main": true, "online": true,
            "address": "192.168.1.50", "model": "PaperS3", "firmware": "1.1.0", "battery": 83, "signal": -50}])
    );
}

#[tokio::test]
async fn every_screen_can_have_its_own_page() {
    let screens = json!([{"id": "aaaa00000001", "name": "厨房", "show": "music"},
        {"id": "aaaa00000002", "name": "书房", "show": "own"}, {"id": "aaaa00000003"}]);
    let b = Bench::new(json!({"screens": screens, "main_screen": "aaaa00000003"})).await;
    let frame = async |id: &str, after: &str| {
        let path = format!("/api/screen.png?after={after}");
        let (status, headers, body) = b.request("GET", &path, Value::Null, "192.168.1.50", &[("x-paper-id", id)]).await;
        (status, headers["x-frame-version"].to_str().unwrap().to_string(), body)
    };
    within_a_minute(8).await;
    let (_, kitchen, music) = frame("aaaa00000001", "-1").await;
    let (_, study, home) = frame("aaaa00000002", "-1").await;
    let (_, shared, same) = frame("aaaa00000003", "-1").await;
    assert!(music != home && home == same, "two of them show the start page");
    assert!(kitchen != study && study != shared, "but no two share a version");
    // The remote and the page move the main screen only.
    b.core.action("", "open_weather", false).await.unwrap();
    assert_eq!(frame("aaaa00000001", &kitchen).await.0, StatusCode::NOT_MODIFIED);
    assert_eq!(frame("aaaa00000002", &study).await.0, StatusCode::NOT_MODIFIED);
    assert_eq!(frame("aaaa00000003", &shared).await.0, 200);
    // A touch moves the screen that was touched.
    let touch = |id: &'static str, x: i32, y: i32| {
        let b = &b;
        async move {
            b.request("POST", "/api/touch", json!({"x": x, "y": y}), "192.168.1.50", &[("x-paper-id", id)]).await.0
        }
    };
    assert_eq!(touch("aaaa00000002", 750, 420).await, 200);
    assert_eq!(frame("aaaa00000002", &study).await.2, music, "the last card opens the music");
    assert_eq!(touch("aaaa00000001", 40, 40).await, 200);
    assert_eq!(frame("aaaa00000001", &kitchen).await.0, StatusCode::NOT_MODIFIED, "a fixed page has no way back");
    assert_eq!(b.api("GET", "/api/state", Value::Null).await.1["page"], "weather");
    // Following shows what the main screen shows.
    let screens = json!([{"id": "aaaa00000001", "name": "厨房", "show": ""}, {"id": "aaaa00000003"}]);
    assert_eq!(b.api("POST", "/api/config", json!({"screens": screens})).await.0, 200);
    let (_, _, now) = frame("aaaa00000001", &kitchen).await;
    assert_eq!(now, frame("aaaa00000003", "-1").await.2);
    let (status, headers, _) =
        b.request("GET", "/api/preview.png?screen=aaaa00000001", Value::Null, "127.0.0.1", &[]).await;
    assert_eq!((status, headers["content-type"].to_str().unwrap()), (StatusCode::OK, "image/png"));
    // Another one can be the main screen. One that is gone cannot stay it.
    let main = async |change: Value| {
        assert_eq!(b.api("POST", "/api/config", change.clone()).await.0, 200, "{change}");
        let state = b.api("GET", "/api/state", Value::Null).await.1;
        let rows = state["screens"].as_array().unwrap().clone();
        rows.iter().find(|s| s["main"] == true).map(|s| s["id"].as_str().unwrap().to_string())
    };
    assert_eq!(main(json!({"main_screen": "aaaa00000001"})).await.as_deref(), Some("aaaa00000001"));
    assert_eq!(main(json!({"screens": [{"id": "aaaa00000003"}]})).await.as_deref(), Some("aaaa00000003"));
    assert_eq!(frame("aaaa00000003", "-1").await.0, 200);
}

#[tokio::test]
async fn without_the_main_screen_the_remote_moves_another() {
    let screens = json!([{"id": "aaaa00000001"}, {"id": "aaaa00000002", "show": "own"}]);
    let b = Bench::new(json!({"screens": screens})).await;
    let ask = async |id: &str| {
        let path = "/api/screen.png?after=-1";
        b.request("GET", path, Value::Null, "192.168.1.50", &[("x-paper-id", id)]).await.2
    };
    let press = async |key: &str| {
        b.core.on_key(common::REMOTE, key, 1);
        tokio::time::sleep(Duration::from_millis(40)).await;
    };
    // Only the second one is switched on.
    within_a_minute(8).await;
    let home = ask("aaaa00000002").await;
    press("KEY_TV").await;
    let clock = ask("aaaa00000002").await;
    assert_ne!(clock, home);
    // The other one comes back, and gets the keys from then on.
    assert_eq!(ask("aaaa00000001").await, home);
    press("KEY_TV").await;
    assert_eq!((ask("aaaa00000001").await, ask("aaaa00000002").await), (clock.clone(), clock));
    press("KEY_HOME").await;
    assert_eq!(ask("aaaa00000001").await, home);
    assert_ne!(ask("aaaa00000002").await, home, "it stays where it was");
}

#[tokio::test]
async fn any_browser_can_be_a_screen() {
    let b = Bench::new(json!({})).await;
    let tablet = "192.168.1.70";
    let (status, _, page) = b.request("GET", "/screen", Value::Null, tablet, &[]).await;
    assert!(status == 200 && String::from_utf8(page).unwrap().contains("/static/screen.js"));
    assert_eq!(b.request("GET", "/static/screen.js", Value::Null, tablet, &[]).await.0, 200);
    let id = [("x-paper-id", "web-0a1b2c3d")];
    let ask = async |more: &[(&str, &str)]| {
        b.request("GET", "/api/screen.png?after=-1", Value::Null, tablet, &[&id[..], more].concat()).await
    };
    let state = async || b.api("GET", "/api/state", Value::Null).await.1;
    // Whoever knows the address could open it, so the user has to agree.
    let (status, headers, _) = ask(&[]).await;
    assert_eq!((status, &headers["x-screen"]), (StatusCode::FORBIDDEN, &"waiting".parse().unwrap()));
    assert!(headers.contains_key("x-clock") && !headers.contains_key("x-agent-id"));
    assert_eq!(b.request("POST", "/api/touch", json!({"x": 1, "y": 1}), tablet, &id).await.0, 400);
    let now = state().await;
    let row = json!({"id": "web-0a1b2c3d", "kind": "browser", "address": tablet, "model": "", "firmware": "",
        "battery": null, "refused": false});
    assert_eq!((&now["screens"], &now["waiting"]), (&json!([]), &json!([row])));
    let change = async |operation: &str| {
        let body = json!({"operation": operation, "id": "web-0a1b2c3d", "kind": "browser"});
        assert_eq!(b.api("POST", "/api/screens", body).await.0, 200, "{operation}");
    };
    change("add").await;
    let (status, headers, body) = ask(&[]).await;
    assert_eq!(
        (status, &body[1..4], headers["content-type"].to_str().unwrap()),
        (StatusCode::OK, &b"PNG"[..], "image/png")
    );
    let own = [("x-paper-id", "web-0a1b2c3d"), ("origin", "http://127.0.0.1:8765"), ("sec-fetch-site", "same-origin")];
    assert_eq!(b.request("POST", "/api/touch", json!({"x": 750, "y": 200}), tablet, &own).await.0, 200);
    let now = state().await;
    assert_eq!((now["page"].as_str(), now["screens"][0]["id"].as_str()), (Some("weather"), Some("web-0a1b2c3d")));
    assert_eq!(now["waiting"], json!([]));
    // Removing it takes effect while it waits for the next picture, and it
    // does not come back although it still asks.
    assert!(headers.contains_key("x-agent-id"));
    // The weather page changes once more when nothing could be read.
    tokio::time::sleep(Duration::from_millis(150)).await;
    within_a_minute(8).await;
    let version = ask(&[]).await.1["x-frame-version"].to_str().unwrap().to_string();
    let path = format!("/api/screen.png?after={version}&wait=10");
    let started = std::time::Instant::now();
    let ((status, headers, _), _) = tokio::join!(b.request("GET", &path, Value::Null, tablet, &id), async {
        tokio::time::sleep(Duration::from_millis(80)).await;
        change("remove").await;
    });
    assert_eq!((status, &headers["x-screen"]), (StatusCode::GONE, &"refused".parse().unwrap()));
    assert!(started.elapsed() < Duration::from_millis(700));
    assert_eq!(ask(&[]).await.0, StatusCode::GONE);
    let now = state().await;
    assert_eq!((&now["screens"], &now["waiting"]), (&json!([]), &json!([])));
    // A search still shows it, and so does somebody who asks again there.
    assert_eq!(b.core.strangers()[0]["refused"], true);
    assert_eq!(ask(&[("x-paper-ask", "1")]).await.0, StatusCode::FORBIDDEN);
    assert_eq!(state().await["waiting"][0]["id"], "web-0a1b2c3d");
    change("remove").await;
    assert_eq!(ask(&[]).await.0, StatusCode::GONE, "nobody wanted it");
}

/// A PaperS3 without a computer, as its firmware behaves.
async fn lost_screen(id: &'static str) -> (String, tokio::task::JoinHandle<String>) {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap().to_string();
    let task = tokio::spawn(async move {
        let mut buffer = [0u8; 200];
        loop {
            let (size, from) = socket.recv_from(&mut buffer).await.unwrap();
            let text = String::from_utf8_lossy(&buffer[..size]).into_owned();
            if let Some(order) = text.strip_prefix("paper-screen! ") {
                socket.send_to(b"paper-screen ok", from).await.unwrap();
                return order.to_string();
            }
            if text.starts_with("paper-screen?") {
                let about = format!("paper-screen id={id} model=PaperS3 firmware=1.5.0 battery=87 state=free agent=");
                socket.send_to(about.as_bytes(), from).await.unwrap();
            }
        }
    });
    (address, task)
}

#[tokio::test]
async fn a_screen_is_found_and_gets_this_computer() {
    let b = Bench::new(json!({})).await;
    let (address, screen) = lost_screen("e8f60a123456").await;
    let screens = async |body: Value| b.api("POST", "/api/screens", body).await;
    let (status, answer) = screens(json!({"operation": "find", "address": address})).await;
    let found = json!({"id": "e8f60a123456", "kind": "papers3", "address": address, "state": "free",
        "firmware": "1.5.0", "battery": 87, "added": false});
    assert_eq!((status, &answer["found"]), (StatusCode::OK, &json!([found])));
    for bad in ["8.8.8.8", "paper.local", "192.168.1"] {
        assert_eq!(screens(json!({"operation": "find", "address": bad})).await.0, 400, "{bad}");
    }
    let mut body = found.clone();
    body["operation"] = json!("add");
    assert_eq!(screens(body.clone()).await.0, 200);
    let order = screen.await.unwrap();
    let agent = b.core.app().id;
    assert_eq!(order, format!("e8f60a123456 8765 {agent}"));
    let state = b.api("GET", "/api/state", Value::Null).await.1;
    assert_eq!((&state["screens"][0]["id"], &state["screens"][0]["main"]), (&json!("e8f60a123456"), &json!(true)));

    // Once it was removed and has been told so, it has to be found again.
    let about = [("x-paper-id", "e8f60a123456"), ("user-agent", "PaperAgentFirmware/1.5.0")];
    assert_eq!(b.request("GET", "/api/picture", Value::Null, "127.0.0.1", &about).await.0, StatusCode::OK);
    assert_eq!(screens(json!({"operation": "remove", "id": "e8f60a123456"})).await.0, 200);
    assert_eq!(b.request("GET", "/api/picture", Value::Null, "127.0.0.1", &about).await.0, StatusCode::GONE);
    let (address, screen) = lost_screen("e8f60a123456").await;
    let answer = screens(json!({"operation": "find", "address": address})).await.1;
    assert_eq!((answer["found"].as_array().unwrap().len(), &answer["found"][0]["state"]), (1, &json!("free")));
    body["address"] = json!(address);
    assert_eq!(screens(body.clone()).await.0, 200);
    assert_eq!(screen.await.unwrap(), format!("e8f60a123456 8765 {agent}"));
    assert_eq!(b.request("GET", "/api/picture", Value::Null, "127.0.0.1", &about).await.0, StatusCode::OK);
    for bad in [json!({"operation": "add", "id": "<x>"}), json!({"operation": "sell"})] {
        assert_eq!(screens(bad.clone()).await.0, 400, "{bad}");
    }
}

#[tokio::test]
async fn remotes_have_their_own_keys() {
    let remotes = json!([
        {"address": "AA:BB:CC:DD:EE:FF", "name": "小米蓝牙语音遥控器", "keys": {"KEY_TV": "tv"}},
        {"address": "input:2.4G Receiver", "name": "客厅", "keys": {"KEY_TV": "open_assets"}}]);
    let b = Bench::new(json!({"remotes": remotes})).await;
    let page = async || {
        tokio::time::sleep(Duration::from_millis(30)).await;
        b.api("GET", "/api/state", Value::Null).await.1["page"].as_str().unwrap().to_string()
    };
    let press = |address: &str, key: &str| {
        b.core.on_key(address, key, 1);
        b.core.on_key(address, key, 0);
    };
    press("AA:BB:CC:DD:EE:FF", "KEY_TV");
    assert_eq!(page().await, "music");
    press("input:2.4G Receiver", "KEY_TV");
    assert_eq!(page().await, "assets");
    // A key acts when it goes down, and only once however long it is held.
    b.core.on_key("AA:BB:CC:DD:EE:FF", "KEY_HOMEPAGE", 1);
    assert_eq!(page().await, "home");
    b.core.action("", "open_music", false).await.unwrap();
    for value in [2, 2, 0] {
        b.core.on_key("AA:BB:CC:DD:EE:FF", "KEY_HOMEPAGE", value);
    }
    assert_eq!(page().await, "music");
    // The keys of a real Xiaomi remote. Its voice key is a key as well, but
    // must not turn a page while somebody starts to speak.
    b.core.on_key("AA:BB:CC:DD:EE:FF", "KEY_F5", 1);
    assert_eq!(page().await, "music");
    press("AA:BB:CC:DD:EE:FF", "KEY_HOME");
    assert_eq!(page().await, "home");
    press("AA:BB:CC:DD:EE:FF", "KEY_GRAVE");
    assert_eq!(page().await, "music");
    let state = b.api("GET", "/api/state", Value::Null).await.1;
    assert!(!state["remotes"][0]["seen"].as_array().unwrap().contains(&json!("KEY_F5")));
    assert_eq!(state["remotes"][0]["names"]["KEY_GRAVE"], json!({"name": "TV", "usual": "open_music"}));
    assert_eq!(state["config"]["remotes"][0]["keys"], json!({}), "what the TV key was called before");
    assert_eq!(
        (state["remotes"][0]["last"].as_str(), state["remotes"][0]["presses"].as_u64()),
        (Some("KEY_GRAVE"), Some(4))
    );
    assert_eq!(state["remotes"][1]["names"]["KEY_TV"]["name"], "TV");
    let usual = |i: usize| state["remotes"][i]["usual"].as_array().unwrap().contains(&json!("KEY_GRAVE"));
    assert!(usual(0) && !usual(1), "the name tells which keys to list");
    for bad in [
        json!([{"address": "x"}]),
        json!([{"address": "AA:BB:CC:DD:EE:FF", "keys": {"KEY_UP": "reboot"}}]),
        json!([{"address": "AA:BB:CC:DD:EE:FF"}, {"address": "aa-bb-cc-dd-ee-ff"}]),
    ] {
        assert_eq!(b.api("POST", "/api/config", json!({"remotes": bad})).await.0, 400, "{bad}");
    }
    let (_, list) = b.api("GET", "/api/remotes", Value::Null).await;
    assert!(list["catalog"]["names"].is_object() && list["catalog"]["actions"].is_array());
}

#[tokio::test]
async fn the_music_page_sets_the_volume_and_shows_folders() {
    let b = Bench::new(json!({})).await;
    let loudness = async || b.api("GET", "/api/state", Value::Null).await.1["loudness"].clone();
    assert!(loudness().await.is_null(), "nobody has asked yet");
    let volume = async |body: Value| b.api("POST", "/api/music/volume", body).await;
    assert_eq!(volume(json!({})).await, (StatusCode::OK, json!({"percent": 50, "muted": false})));
    for (percent, after) in [(35, 35), (400, 100), (60, 60)] {
        assert_eq!(volume(json!({"percent": percent})).await.1["percent"], after);
        assert_eq!(loudness().await["percent"], after);
    }
    // Keys change it as well. The page is told.
    b.core.action("", "volume_up", false).await.unwrap();
    b.core.action("", "mute", false).await.unwrap();
    assert_eq!(loudness().await, json!({"percent": 65, "muted": true}));
    assert_eq!(volume(json!({"percent": 40})).await.1, json!({"percent": 40, "muted": false}));

    let folders = async |path: &str| b.api("GET", &format!("/api/music/folders?q={path}"), Value::Null).await;
    let (status, start) = folders("").await;
    assert_eq!((status, &start["path"], &start["parent"]), (StatusCode::OK, &json!(""), &Value::Null));
    assert!(start["folders"].is_array());
    assert_eq!(folders("/proc").await.0, 400, "nothing but folders of the user");
}

#[tokio::test]
async fn an_unused_screen_goes_back_to_the_clock() {
    let b = Bench::new(json!({"idle_page": "clock", "idle_minutes": 1})).await;
    b.core.action("", "open_weather", false).await.unwrap();
    // Wait inside of the program, not in the test.
    b.core.pretend_idle(Duration::from_secs(61));
    let _viewer = b.core.viewer();
    let running = tokio::spawn(b.core.clone().run());
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(b.api("GET", "/api/state", Value::Null).await.1["page"], "clock");
    b.core.action("", "confirm", false).await.unwrap();
    assert_eq!(b.api("GET", "/api/state", Value::Null).await.1["page"], "home");
    running.abort();
}

#[tokio::test]
async fn desktop_actions_need_this_computer() {
    let mut b = Bench::new(json!({})).await;
    b.core.set_app(b.core.app().merge(&json!({"web_control": true})).unwrap());
    let quit = json!({"action": "quit"});
    assert_eq!(b.request("POST", "/api/app/action", quit.clone(), "192.168.1.60", &[]).await.0, StatusCode::FORBIDDEN);
    assert!(b.requests.try_recv().is_err());
    assert_eq!(b.api("POST", "/api/app/action", quit).await.0, 200);
    assert_eq!(b.requests.try_recv(), Ok(paper_agent::desktop::Request::Quit));
    assert_eq!(b.api("POST", "/api/app/action", json!({"action": "format"})).await.0, 400);
    let (_, info) = b.api("GET", "/api/app", Value::Null).await;
    assert_eq!((info["settings"]["port"].as_u64(), info["desktop"]["autostart"].is_boolean()), (Some(8765), true));
}

#[tokio::test]
async fn other_devices_see_only_the_panel_until_allowed() {
    let b = Bench::new(json!({})).await;
    let phone = "192.168.1.60";
    for path in ["/api/state", "/api/memory", "/static/page.js", "/api/app", "/api/preview.png", "/api/events"] {
        assert_eq!(b.request("GET", path, Value::Null, phone, &[]).await.0, StatusCode::FORBIDDEN, "{path}");
    }
    let (status, _, page) = b.request("GET", "/", Value::Null, phone, &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8(page).unwrap().contains("远程网页控制"));
    assert_eq!(b.request("POST", "/api/action", json!({"action": "home"}), phone, &[]).await.0, StatusCode::FORBIDDEN);
    b.core.set_app(b.core.app().merge(&json!({"web_control": true})).unwrap());
    assert_eq!(b.request("GET", "/api/state", Value::Null, phone, &[]).await.0, 200);
    b.core.set_app(b.core.app().merge(&json!({"lan": false})).unwrap());
    assert_eq!(b.request("GET", "/api/picture", Value::Null, phone, &[]).await.0, StatusCode::FORBIDDEN);
    b.core.set_app(b.core.app().merge(&json!({"lan": true})).unwrap());
    // IPv4 addresses may arrive in their IPv6 form.
    b.core.set_app(b.core.app().merge(&json!({"web_control": false})).unwrap());
    assert_eq!(b.request("GET", "/api/state", Value::Null, "::ffff:127.0.0.1", &[]).await.0, 200);
    assert_eq!(b.request("GET", "/api/state", Value::Null, "::ffff:192.168.1.60", &[]).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn other_sites_can_neither_read_nor_change() {
    let b = Bench::new(json!({})).await;
    let act = json!({"action": "open_music"});
    for headers in [
        &[("origin", "http://evil.example")][..],
        &[("sec-fetch-site", "cross-site")][..],
        &[("content-type", "text/plain")][..],
    ] {
        assert_eq!(
            b.request("POST", "/api/action", act.clone(), "127.0.0.1", headers).await.0,
            StatusCode::FORBIDDEN,
            "{headers:?}"
        );
    }
    let rebound = [("host", "evil.example:8765")];
    assert_eq!(b.request("GET", "/api/state", Value::Null, "127.0.0.1", &rebound).await.0, StatusCode::BAD_REQUEST);
    let own = [("origin", "http://127.0.0.1:8765"), ("sec-fetch-site", "same-origin")];
    let (status, headers, _) = b.request("POST", "/api/action", act, "127.0.0.1", &own).await;
    assert_eq!((status, headers["cross-origin-resource-policy"].to_str().unwrap()), (StatusCode::OK, "same-origin"));
}

#[tokio::test]
async fn settings_are_checked_saved_and_keys_stay_secret() {
    let b = Bench::new(json!({})).await;
    // Only what is mentioned changes.
    let before = b.api("GET", "/api/state", Value::Null).await.1["config"].clone();
    let change = json!({"cities": ["北京", "上海"], "online_api_key": "sk-secret-1234567890"});
    let (status, answer) = b.api("POST", "/api/config", change).await;
    assert_eq!((status, answer["online_key_configured"].as_bool()), (StatusCode::OK, Some(true)));
    let state = b.api("GET", "/api/state", Value::Null).await.1;
    assert_eq!(state["config"]["cities"], json!(["北京", "上海"]));
    let mut expected = before;
    expected["cities"] = json!(["北京", "上海"]);
    assert_eq!(state["config"], expected);
    assert!(!state.to_string().contains("sk-secret"));
    let (status, answer) = b.api("POST", "/api/config", json!({"cities": []})).await;
    assert_eq!((status, answer["error"].as_str()), (StatusCode::BAD_REQUEST, Some("至少保留一个天气城市。")));
    let again = paper_agent::config::Config::load(&b.core.paths);
    assert_eq!(again, *b.core.config());
    let (_, models) =
        b.api("POST", "/api/online/models", json!({"role": "chat", "base_url": format!("{}/v1", b.url)})).await;
    assert_eq!(models["models"], json!(["Gpt-a", "gpt-b"]));
    let (_, models) = b.api("POST", "/api/online/models", json!({"role": "local", "base_url": b.url})).await;
    assert_eq!(models["models"], json!(["A", "b"]));
    b.mock.reply("OK");
    let test = json!({"online_base_url": format!("{}/v1", b.url), "online_model": "gpt-b"});
    assert_eq!(b.api("POST", "/api/online/test", test).await.1["ok"], true);
    // The voice and the recognition of settings that are not saved yet.
    b.mock.hear("今天天气怎么样");
    let voice = json!({"audio_model": "another", "asr_provider": "local", "tts_provider": "local"});
    let (status, trial) = b.api("POST", "/api/online/voice", voice).await;
    assert_eq!((status, trial["words"].as_str()), (StatusCode::OK, Some("今天天气怎么样")), "{trial}");
    assert!(trial["voice_ms"].is_u64() && trial["words_ms"].is_u64());
    assert_eq!(b.mock.asked("/v1/audio/speech").last().unwrap().json()["model"], "another");
    assert_eq!(b.core.config().audio_model, again.audio_model);
    b.mock.break_path("/v1/audio/transcriptions");
    assert_eq!(b.api("POST", "/api/online/voice", json!({})).await.0, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn a_damaged_field_does_not_cost_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paper_agent::paths::Paths::new(Some(dir.path().to_path_buf()));
    std::fs::write(paths.config(), json!({"version": 3, "cities": ["北京"], "voice_volume": "loud"}).to_string())
        .unwrap();
    let c = paper_agent::config::Config::load(&paths);
    assert_eq!((c.cities[0].as_str(), c.voice_volume), ("北京", 100));
    assert!(dir.path().join("agent-config.json.invalid").exists(), "the original is kept");
    assert_eq!(paper_agent::config::Config::load(&paths), c);
}

#[tokio::test]
async fn memory_and_own_endpoints_are_editable() {
    let b = Bench::new(json!({"memory_enabled": true})).await;
    assert_eq!(b.api("POST", "/api/memory", json!({"operation": "add_fact", "fact": "我住在上海"})).await.0, 200);
    let change = json!({"operation": "edit_fact", "fact": "我住在上海", "replacement": "我住在杭州"});
    assert_eq!(b.api("POST", "/api/memory", change).await.0, 200);
    assert_eq!(b.api("GET", "/api/memory", Value::Null).await.1["facts"], json!(["我住在杭州"]));
    assert_eq!(b.api("POST", "/api/memory", json!({"operation": "nonsense"})).await.0, 400);
    let item = json!({"id": "gold", "name": "报价", "trigger": "金价", "url": format!("{}/api/tags?q={{{{query}}}}", b.url),
        "path": "models.0.name", "template": "结果是 {value}", "header": "X-Key", "secret": "top-secret"});
    // An address can be tried before it is saved, and shows everything it answered.
    let (_, answer) = b.api("POST", "/api/endpoints/test", json!({"item": item, "text": "今天 金价"})).await;
    assert_eq!((answer["sentence"].as_str(), &answer["result"]["models"][1]["name"]), (Some("结果是 b"), &json!("A")));
    assert!(b.core.queries.list().is_empty());
    let (status, saved) = b.api("POST", "/api/endpoints", json!({"operation": "save", "item": item})).await;
    assert_eq!((status, saved["items"][0]["secret_set"].as_bool()), (StatusCode::OK, Some(true)));
    assert!(!saved.to_string().contains("top-secret"));
    let asked = b.mock.asked("/api/tags");
    assert_eq!(asked[0].headers["x-key"], "top-secret");
    let page = json!({"name": "网页", "url": format!("{}/page", b.url)});
    let (status, answer) = b.api("POST", "/api/endpoints/test", json!({"item": page})).await;
    assert!(status == 400 && answer["error"].as_str().unwrap().contains("不是数据"));
    assert_eq!(
        b.api("POST", "/api/endpoints", json!({"operation": "delete", "id": "gold"})).await.1["items"],
        json!([])
    );
}

#[tokio::test]
async fn data_sources_are_chosen_on_the_page() {
    let b = Bench::new(json!({"weather_source": "met-norway"})).await;
    let groups = b.api("GET", "/api/sources", Value::Null).await.1["groups"].clone();
    let kinds: Vec<&str> = groups.as_array().unwrap().iter().map(|g| g["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["weather", "shares", "rates", "coins"]);
    assert_eq!((&groups[0]["used"], groups[0]["sources"].as_array().unwrap().len()), (&json!("met-norway"), 5));
    // A key is tried first. Nothing answers here, so it is not kept.
    let key = json!({"operation": "save", "id": "weatherapi", "key": "secret-key"});
    assert_ne!(b.api("POST", "/api/sources", key).await.0, 200);
    let (_, answer) = b.api("POST", "/api/sources", json!({"operation": "test", "kind": "coins"})).await;
    let coins = &answer["groups"][3]["sources"];
    assert!(coins.as_array().unwrap().iter().all(|s| s["problem"] == "连接失败"), "{coins}");
    assert_eq!(answer["groups"][0]["sources"][2]["key_set"], false);
    assert_eq!(b.api("POST", "/api/sources", json!({"operation": "test", "kind": "x"})).await.0, 400);
    for bad in [json!({"share_source": "binance"}), json!({"tools_off": ["Bad Name"]}), json!({"tools_off": "quote"})] {
        assert_eq!(b.api("POST", "/api/config", bad.clone()).await.0, 400, "{bad}");
    }
    assert_eq!(b.api("POST", "/api/config", json!({"share_source": "sina", "tools_off": ["quote"]})).await.0, 200);
}

#[tokio::test]
async fn own_prices_come_from_any_address() {
    let b = Bench::new(json!({"quotes": [], "asset_url": ""})).await;
    b.mock.quotes(json!([{"price": "1,026.50", "change": "-0.35%"}]));
    let mut item = json!({"name": "金店金价", "url": format!("{}/api/v1/quotes", b.url), "unit": "元/克", "every": "30",
        "path": "quotes.0.price", "change": "quotes.0.change", "header": "X-Key", "secret": "top-secret"});
    let test = json!({"operation": "test", "item": item});
    let (_, answer) = b.api("POST", "/api/quotes/own", test).await;
    assert_eq!((&answer["price"], &answer["change"]), (&json!(1026.5), &json!(-0.35)));
    let (status, saved) = b.api("POST", "/api/quotes/own", json!({"operation": "save", "item": item})).await;
    assert_eq!((status, saved["items"][0]["secret_set"].as_bool()), (StatusCode::OK, Some(true)));
    assert!(!saved.to_string().contains("top-secret"));
    let id = saved["items"][0]["id"].as_str().unwrap().to_string();
    b.core.load_quotes().await;
    let quote = b.api("GET", "/api/state", Value::Null).await.1["quotes"][0].clone();
    assert_eq!((&quote["symbol"], &quote["price"], &quote["currency"]), (&json!(id), &json!(1026.5), &json!("元/克")));
    assert_eq!(b.mock.asked("/api/v1/quotes").last().unwrap().headers["x-key"], "top-secret");
    // It is asked no more often than the user allows.
    let count = b.mock.asked("/api/v1/quotes").len();
    b.core.load_quotes().await;
    assert_eq!(b.mock.asked("/api/v1/quotes").len(), count);
    item["id"] = json!(id);
    item["path"] = json!("");
    assert_eq!(b.api("POST", "/api/quotes/own", json!({"operation": "save", "item": item})).await.0, 400);
    b.api("POST", "/api/quotes/own", json!({"operation": "delete", "id": id})).await;
    let (_, state) = b.api("GET", "/api/state", Value::Null).await;
    assert_eq!((&state["config"]["quotes"], &state["quotes"]), (&json!([]), &json!([])));
}

#[tokio::test]
async fn the_memory_is_searched_like_the_assistant_does() {
    let b = Bench::new(json!({"memory_enabled": true})).await;
    for i in 0..25 {
        b.core.memory.append(&format!("第 {i} 个问题"), "回答", false).unwrap();
    }
    b.core.memory.append("我把车停在了地下二层", "好的。", false).unwrap();
    let page = b.api("GET", "/api/memory", Value::Null).await.1;
    assert_eq!((page["turns"].as_array().unwrap().len(), &page["total"]), (20, &json!(26)));
    assert_eq!(page["turns"][0]["transcript"], "我把车停在了地下二层", "the latest comes first");
    assert!(page["turns"][0]["time"].as_str().unwrap().starts_with("今天"));
    assert_eq!(b.api("GET", "/api/memory?from=20", Value::Null).await.1["turns"].as_array().unwrap().len(), 6);
    // 停车位置
    let found = b.api("GET", "/api/memory?q=%E5%81%9C%E8%BD%A6%E4%BD%8D%E7%BD%AE", Value::Null).await.1;
    assert_eq!((&found["found"], &found["turns"][0]["transcript"]), (&json!(1), &json!("我把车停在了地下二层")));
    let turn = json!({"operation": "delete_turn", "transcript": "我把车停在了地下二层", "at": found["turns"][0]["at"]});
    assert_eq!(b.api("POST", "/api/memory", turn).await.0, 200);
    assert_eq!(b.api("GET", "/api/memory", Value::Null).await.1["total"], 25);
}

#[tokio::test]
async fn the_start_page_can_be_arranged_while_the_screens_show_something_else() {
    let b = Bench::new(json!({})).await;
    let picture = async |query: &str| {
        b.request("GET", &format!("/api/preview.png{query}"), Value::Null, "127.0.0.1", &[]).await.2
    };
    within_a_minute(8).await;
    let start = picture("?page=home").await;
    b.core.action("", "open_music", false).await.unwrap();
    assert_ne!(picture("").await, start);
    assert_eq!(picture("?page=home").await, start);
}

#[tokio::test]
async fn pages_only_receive_what_changed() {
    let b = Bench::new(json!({})).await;
    b.core.set_app(b.core.app().merge(&json!({"port": 18099, "lan": false})).unwrap());
    let address = b.app.server().listen().await.unwrap();
    let url = format!("ws://{address}/api/events");
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let mut next = async || {
        let message = tokio::time::timeout(Duration::from_secs(3), socket.next()).await.unwrap().unwrap().unwrap();
        serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap()
    };
    let first = next().await;
    assert!(first["config"].is_object() && first["page"] == "home");
    assert!(first["build"].as_str().unwrap().starts_with(env!("CARGO_PKG_VERSION")), "{}", first["build"]);
    b.core.action("", "open_music", false).await.unwrap();
    // Unrelated background updates may arrive first.
    let change = loop {
        let change = next().await;
        assert!(change.get("config").is_none(), "{change}");
        if change.get("page").is_some() {
            break change;
        }
    };
    assert_eq!(change["page"], "music");
    assert!(change["frame"].as_i64() > first["frame"].as_i64());
    let foreign =
        tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(url.as_str()).map(|mut r| {
            r.headers_mut().insert("origin", "http://evil.example".parse().unwrap());
            r
        });
    assert!(tokio_tungstenite::connect_async(foreign.unwrap()).await.is_err());
}

#[tokio::test]
async fn quotes_arrive_while_somebody_looks() {
    let b = Bench::new(json!({"asset_symbols": ["B", "A"]})).await;
    b.mock.quotes(json!([{"symbol": "A", "name": "甲", "price": 1}, {"symbol": "B", "name": "乙", "price": 2}]));
    let running = tokio::spawn(b.core.clone().run());
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(b.mock.asked("/api/v1/quotes").is_empty(), "nobody is looking");
    let viewer = b.core.viewer();
    let end = std::time::Instant::now() + Duration::from_secs(3);
    while b.api("GET", "/api/state", Value::Null).await.1["quotes"].as_array().unwrap().is_empty() {
        assert!(std::time::Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    drop(viewer);
    running.abort();
    b.core.action("", "open_assets", false).await.unwrap();
    assert!(
        !b.mock.asked("/api/v1/history").is_empty() || {
            tokio::time::sleep(Duration::from_millis(300)).await;
            !b.mock.asked("/api/v1/history").is_empty()
        }
    );
}

/// Everything a browser sends with a request, after it got a cookie.
fn with_cookie(headers: &axum::http::HeaderMap) -> String {
    headers["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn a_computer_without_a_desktop_asks_everybody_for_a_password() {
    let b = Bench::on_a_server(json!({})).await;
    let (phone, own) = ("192.168.1.30", "127.0.0.1");
    let settings = b.core.app();
    assert!(settings.server && settings.lan && settings.web_control, "there is no other way in");
    let text = |body: Vec<u8>| String::from_utf8(body).unwrap();

    // Until there is a password, the page only offers to choose one, even on the computer itself.
    for peer in [phone, own] {
        let (status, headers, page) = b.request("GET", "/", Value::Null, peer, &[]).await;
        assert!(status == 200 && text(page).contains("/static/login.js"), "{peer}");
        assert!(headers["cache-control"] == "no-store" && headers.contains_key("content-security-policy"));
        for path in ["/api/state", "/api/app", "/api/memory", "/api/app/log", "/api/preview.png"] {
            assert_eq!(b.request("GET", path, Value::Null, peer, &[]).await.0, StatusCode::UNAUTHORIZED, "{path}");
        }
        let change = b.request("POST", "/api/config", json!({"memory_enabled": true}), peer, &[]).await;
        assert_eq!(change.0, StatusCode::UNAUTHORIZED);
    }
    for path in ["/static/style.css", "/static/login.js", "/static/icon.svg"] {
        assert_eq!(b.request("GET", path, Value::Null, phone, &[]).await.0, 200, "{path}");
    }
    let state = async |peer: &str, headers: &[(&str, &str)]| {
        let (_, _, body) = b.request("GET", "/api/login", Value::Null, peer, headers).await;
        serde_json::from_slice::<Value>(&body).unwrap()
    };
    assert_eq!(state(phone, &[]).await, json!({"open": false, "new": true}));

    // Nobody from the Internet may be the first, nor a page that was pointed at this address.
    let enter = async |password: &str, peer: &str, headers: &[(&str, &str)]| {
        let data = json!({"password": password, "zone": "Asia/Nowhere"});
        b.request("POST", "/api/login", data, peer, headers).await
    };
    let (status, _, body) = enter("long enough", "8.8.8.8", &[]).await;
    assert!(status == 400 && text(body).contains("局域网"));
    assert_eq!(enter("long enough", own, &[("x-forwarded-for", "8.8.8.8")]).await.0, 400);
    assert_eq!(enter("long enough", phone, &[("host", "evil.example")]).await.0, 400);
    assert_eq!(enter("long enough", phone, &[("origin", "http://evil.example")]).await.0, 403);
    assert!(!b.app.login.is_set());

    let (status, headers, _) = enter("long enough", phone, &[]).await;
    assert_eq!(status, 200);
    let sent = headers["set-cookie"].to_str().unwrap();
    assert!(sent.contains("HttpOnly") && sent.contains("SameSite=Lax"), "{sent}");
    let cookie = with_cookie(&headers);
    let signed = [("cookie", cookie.as_str())];
    assert_eq!(state(phone, &signed).await, json!({"open": true, "new": false}));
    let (_, _, page) = b.request("GET", "/", Value::Null, phone, &signed).await;
    assert!(text(page).contains("/static/page.js"));
    let (_, _, info) = b.request("GET", "/api/app", Value::Null, phone, &signed).await;
    let info: Value = serde_json::from_slice(&info).unwrap();
    assert!(info["password"] == true && info["settings"]["server"] == true, "{info}");
    // A zone that does not exist is no reason to refuse the password, but cannot be chosen.
    assert_eq!(b.core.app().time_zone, "");
    let zone = async |name: &str| b.request("POST", "/api/app", json!({"time_zone": name}), phone, &signed).await.0;
    assert_eq!((zone("Asia/Nowhere").await, zone("").await), (StatusCode::BAD_REQUEST, StatusCode::OK));
    // With a password the name in the address does not matter any more.
    assert_eq!(state(phone, &[signed[0], ("host", "paper.example.com")]).await["open"], true);

    // The network stays open whatever is asked for, or nobody would get in again.
    let closed = json!({"lan": false, "web_control": false});
    assert_eq!(b.request("POST", "/api/app", closed, phone, &signed).await.0, 200);
    assert!(b.core.app().lan && b.core.app().web_control);
    // Neither windows nor updates exist here, and nothing would start this one again.
    for action in ["quit", "open", "restart"] {
        let status = b.request("POST", "/api/app/action", json!({"action": action}), phone, &signed).await.0;
        assert!(status.is_client_error() || status.is_server_error(), "{action}");
    }
    assert_eq!(b.request("POST", "/api/app/update", json!({}), phone, &signed).await.0, 403);

    // Somebody else needs the password, and signs out alone.
    assert_eq!(enter("a wrong one", "192.168.1.31", &[]).await.0, 400);
    let (_, headers, _) = enter("long enough", "192.168.1.31", &[]).await;
    let other = with_cookie(&headers);
    let post =
        async |path: &str, body: Value, cookie: &str| b.request("POST", path, body, phone, &[("cookie", cookie)]).await;
    assert_eq!(post("/api/login/leave", json!({}), &other).await.0, 200);
    assert_eq!(state(phone, &[("cookie", &other)]).await["open"], false);
    // Who uses a browser that was left open does not know the password.
    let wanted = json!({"old": "a guess", "password": "another one"});
    assert_eq!(post("/api/login/password", wanted, &cookie).await.0, 400);
    let wanted = json!({"old": "long enough", "password": "another one"});
    let (status, headers, _) = post("/api/login/password", wanted, &cookie).await;
    assert_eq!((status, state(phone, &signed).await["open"].clone()), (StatusCode::OK, json!(false)));
    assert_eq!(state(phone, &[("cookie", &with_cookie(&headers))]).await["open"], true);

    // Screens do not sign in. They are let in by adding them.
    let (status, headers, _) = b.request("GET", "/api/picture?after=-1", Value::Null, "192.168.1.50", &[]).await;
    assert_eq!((status, headers["x-screen"].to_str().unwrap()), (StatusCode::FORBIDDEN, "waiting"));
}

#[tokio::test]
async fn a_desktop_may_ask_other_devices_for_a_password() {
    let b = Bench::new(json!({})).await;
    let phone = "192.168.1.30";
    let open = async |peer: &str, headers: &[(&str, &str)]| {
        b.request("GET", "/api/state", Value::Null, peer, headers).await.0.as_u16()
    };
    assert_eq!((open("127.0.0.1", &[]).await, open(phone, &[]).await), (200, 403));
    // A program here that passes requests on speaks for others.
    assert_eq!(open("127.0.0.1", &[("x-forwarded-for", "8.8.8.8")]).await, 403);
    b.api("POST", "/api/app", json!({"web_control": true})).await;
    assert_eq!(open(phone, &[]).await, 200);
    // Signing in is not the way to choose the first password here.
    let first = json!({"password": "long enough"});
    assert_eq!(b.request("POST", "/api/login", first.clone(), phone, &[]).await.0, 400);

    assert_eq!(b.api("POST", "/api/login/password", first.clone()).await.0, 200);
    assert_eq!((open("127.0.0.1", &[]).await, open(phone, &[]).await), (200, 401));
    let (_, headers, _) = b.request("POST", "/api/login", first, phone, &[]).await;
    assert_eq!(open(phone, &[("cookie", &with_cookie(&headers))]).await, 200);
    // Its own user may change it without the old one, or do without.
    assert_eq!(b.api("POST", "/api/login/password", json!({"password": "short"})).await.0, 400);
    assert_eq!(b.api("POST", "/api/login/password", json!({"password": ""})).await.0, 200);
    assert_eq!(open(phone, &[]).await, 200);
}
