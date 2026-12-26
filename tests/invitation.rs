//! Leaving on the device, and calling the computer from there. This needs the
//! two ports of the protocol, so nothing else may use them meanwhile.

mod common;
#[path = "common/note.rs"]
mod note;

use std::time::Duration;

use common::Bench;
use note::{Note, settings, settled, state, until};
use serde_json::json;

#[tokio::test]
async fn who_leaves_on_the_device_is_left_alone() {
    for port in [32342, 32343] {
        if let Err(e) = std::net::UdpSocket::bind(("0.0.0.0", port)) {
            return eprintln!("skipped, port {port} is in use: {e}");
        }
    }
    let note = Note::start(32342).await;
    let b = Bench::new(settings(&note, "", json!({}))).await;
    settled(&b, &note).await;
    let status = async || state(&b).await["screens"][0]["note4"].clone();
    note.leave().await;
    until("the page tells it", async || status().await["status"] == "已在设备上退出").await;
    assert_eq!(status().await["on"], false);
    assert_eq!(state(&b).await["screens"][0]["online"], false);
    let connects = note.count(2);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!note.is_taken() && note.count(2) == connects, "nobody asked for it");
    // The settings of the device can call this computer again.
    note.invite().await;
    until("the invitation is accepted", async || note.is_taken()).await;
    assert_eq!(status().await["on"], true);
    // So can the control page, and it can let go.
    let (code, _) = b.api("POST", "/api/config", settings(&note, "", json!({"on": false}))).await;
    assert_eq!(code, 200);
    until("the device is free", async || !note.is_taken()).await;
    assert_eq!(status().await["status"], "已断开");
}
