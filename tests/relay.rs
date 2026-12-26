//! The sound of a page on a NOTE4. It needs PipeWire or PulseAudio with
//! `pacat` and `pactl`, and a part of it is heard at the speaker:
//! `cargo test --test relay -- --ignored`
#![cfg(target_os = "linux")]

mod common;
#[path = "common/note.rs"]
mod note;

use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::Duration;

use common::Bench;
use note::{ID, Note, settings, state, until};
use serde_json::{Value, json};

/// A page whose song is a tone that `pacat` plays.
const PAGE: &str = r#"#!/bin/sh
player=; at=0
play() { [ -n "$player" ] || { pacat --raw --rate=16000 --channels=1 --format=s16le --latency-msec=50 "$0.tone" & player=$!; }; }
stop() { [ -z "$player" ] || kill "$player"; player=; }
trap stop EXIT
echo '{"event":"ready"}'
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  value='{}'
  case $line in
    *'The songs a page lists'*)
      value='{\"rows\":[{\"title\":\"远山\",\"artist\":\"丙丁\",\"length\":\"03:20\",\"href\":\"https://y.qq.com/n/ryqq/songDetail/00abc12345\"}]}' ;;
    *'Press the button that starts'*) play; value='{\"done\":true}' ;;
    *'What the player of the site is doing'*)
      case $line in *'\"set\":false'*) stop ;; *'\"set\":true'*) play ;; esac
      playing=false; [ -n "$player" ] && playing=true && at=$((at + 1))
      value="{\\\"title\\\":\\\"远山\\\",\\\"playing\\\":$playing,\\\"trial\\\":false,\\\"position\\\":$at,\\\"duration\\\":200,\\\"control\\\":true}" ;;
  esac
  printf '{"id":%s,"value":"%s"}\n' "$id" "$value"
done
"#;

fn listed(what: &str) -> Vec<Value> {
    let answer = Command::new("pactl").args(["--format=json", "list", what]).output().expect("pactl");
    serde_json::from_slice(&answer.stdout).unwrap_or_default()
}

/// The speaker at which the tone of the page is heard.
fn heard_at() -> String {
    let speaker = listed("sink-inputs")
        .iter()
        .find(|input| input["properties"]["application.name"] == "pacat")
        .map(|input| input["sink"].clone());
    let name = speaker.and_then(|sink| listed("sinks").into_iter().find(|s| s["index"] == sink));
    name.and_then(|sink| sink["name"].as_str().map(String::from)).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a sound server"]
async fn the_sound_of_a_page_goes_to_the_device_and_back() {
    const RELAY: &str = "paper_agent_note4";
    let note = Note::start(0).await;
    let mut config = settings(&note, "", json!({"volume": 100}));
    config
        .as_object_mut()
        .unwrap()
        .extend([("music_screen".into(), json!(ID)), ("music_sources".into(), json!(["qq"]))]);
    let b = Bench::with_sound(config).await;
    let program = b.dir.path().join("page.sh");
    std::fs::write(&program, PAGE).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let tone = (0..16_000 * 60).flat_map(|i: i32| (if i / 40 % 2 == 0 { 6000i16 } else { -6000 }).to_le_bytes());
    std::fs::write(b.dir.path().join("page.sh.tone"), tone.collect::<Vec<u8>>()).unwrap();
    *b.core.player.web.program.lock() = Some(program);
    until("the device is connected", async || state(&b).await["screens"][0]["online"] == true).await;

    let (_, list) = b.api("GET", "/api/music/shelf?source=qq", Value::Null).await;
    let song = json!({"id": list["tracks"][0]["id"], "shelf": "qq"});
    let (status, answer) = b.api("POST", "/api/music/play", song).await;
    assert_eq!(status, 200, "{answer}");
    let packets = || note.sounds().iter().map(|s| s.packets.len()).sum::<usize>();
    until("two seconds are heard", async || packets() > 33).await;
    assert_eq!(heard_at(), RELAY);
    let sound = note.sounds()[0].samples();
    let loud = |part: &[i16]| part.iter().map(|s| s.unsigned_abs() as u32).sum::<u32>() / part.len() as u32;
    assert!((4500..7500).contains(&loud(&sound[24_000..32_000])), "{}", loud(&sound[24_000..32_000]));

    // A pause ends the stream, so that the device can rest.
    b.core.action("", "music_pause", false).await.unwrap();
    until("the device is quiet", async || note.sounds()[0].stopped).await;
    let before = packets();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(packets(), before);
    b.core.action("", "music_resume", false).await.unwrap();
    until("it goes on", async || packets() > before + 10 && heard_at() == RELAY).await;

    // The computer plays it, and the device again.
    let place = async |id: &str| assert_eq!(b.api("POST", "/api/config", json!({"music_screen": id})).await.0, 200);
    place("").await;
    until("the speaker plays it", async || !["", RELAY].contains(&heard_at().as_str())).await;
    let before = packets();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(packets() <= before + 1);
    place(ID).await;
    until("the device plays it", async || packets() > before + 10 && heard_at() == RELAY).await;
    let music = state(&b).await["music"].clone();
    assert_eq!((&music["playing"], &music["error"]), (&json!(true), &json!("")));

    // Nothing is left behind.
    b.core.action("", "music_stop", false).await.unwrap();
    b.core.audio.close().await;
    assert!(!listed("sinks").iter().any(|sink| sink["name"] == RELAY));
}
