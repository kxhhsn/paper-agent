//! Music from the page of a service. The page is played by a small script that
//! answers like the process that shows the real ones.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use common::Bench;
use serde_json::{Value, json};

/// Every look at the player is one second later. `TRIAL` is replaced. The first
/// song of the list is for members.
const PAGE: &str = r#"#!/bin/sh
echo '{"event":"ready"}'
at=0; playing=true; title=远山
while IFS= read -r line; do
  case $line in *00abc67890*) title=别的歌 ;; *00abc12345*) title=远山 ;; esac
  id=$(printf '%s\n' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  value='{}'
  case $line in
    *'The songs a page lists'*)
      row='{\"members\":true,\"title\":\"远山《示例》主题曲\",\"artist\":\"丙丁\",\"length\":\"03:20\",\"href\":\"https://y.qq.com/n/ryqq/songDetail/00abc12345\"}'
      other='{\"title\":\"别的歌\",\"artist\":\"丙丁\",\"length\":\"03:00\",\"href\":\"https://y.qq.com/n/ryqq/songDetail/00abc67890\"}'
      value="{\\\"rows\\\":[$row,$other]}" ;;
    *'Press the button that starts'*) at=0; playing=true; value='{\"done\":true}' ;;
    *'What the player of the site is doing'*)
      to=$(printf '%s\n' "$line" | sed -n 's/.*\\"to\\":\([0-9]*\).*/\1/p')
      case $line in *'\"set\":false'*) playing=false ;; *'\"set\":true'*) playing=true ;; esac
      if [ -n "$to" ]; then at=$to; elif [ $playing = true ]; then at=$((at + 1)); fi
      value="{\\\"title\\\":\\\"$title\\\",\\\"playing\\\":$playing,\\\"trial\\\":TRIAL,\\\"position\\\":$at,\\\"duration\\\":200,\\\"control\\\":true}" ;;
  esac
  printf '{"id":%s,"value":"%s"}\n' "$id" "$value"
done
"#;

async fn bench(music: &Path, trial: bool) -> Bench {
    bench_with(music, if trial { "true" } else { "false" }).await
}

async fn bench_with(music: &Path, trial: &str) -> Bench {
    let settings = json!({"music_dir": music, "music_sources": ["qq", "local"]});
    let b = Bench::in_real_time(settings).await;
    let program = b.dir.path().join("page.sh");
    std::fs::write(&program, PAGE.replace("TRIAL", trial)).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    *b.core.player.web.program.lock() = Some(program);
    b
}

async fn music(b: &Bench) -> Value {
    b.api("GET", "/api/state", Value::Null).await.1["music"].clone()
}

async fn search(b: &Bench, source: &str) -> String {
    let wish = json!({"query": "远山", "source": source, "play": true});
    let action = paper_agent::intents::MusicAction::Play;
    let done = b.core.control_music(action, wish["query"].as_str().unwrap(), source).await.unwrap();
    let paper_agent::core::tools::Outcome::Done(text) = done else { panic!("nothing was found") };
    text
}

#[tokio::test]
async fn songs_of_a_page_are_listed_played_and_steered() {
    let folder = tempfile::tempdir().unwrap();
    let b = bench(folder.path(), false).await;
    let (_, list) = b.api("GET", "/api/music/shelf?source=qq", Value::Null).await;
    assert_eq!((list["name"].as_str(), list["tracks"].as_array().unwrap().len()), (Some("热歌榜"), 2));
    let song = json!({"id": list["tracks"][0]["id"], "shelf": "qq"});
    assert_eq!(b.api("POST", "/api/music/play", song).await.0, 200);
    let now = music(&b).await;
    assert_eq!(
        (now["source"].as_str(), now["trial"].as_bool(), now["place"].as_u64()),
        (Some("qq"), Some(false), Some(1))
    );
    // Forward and back, although the sound belongs to the page.
    let second = async || {
        tokio::time::sleep(Duration::from_millis(500)).await;
        b.core.player.snapshot().position
    };
    b.api("POST", "/api/music/seek", json!({"to": 90})).await;
    let at = second().await;
    assert!((90.0..95.0).contains(&at), "{at}");
    b.core.action("", "music_rewind", false).await.unwrap();
    let at = second().await;
    assert!((80.0..86.0).contains(&at), "{at}");
}

#[tokio::test]
async fn a_trial_is_named_and_gives_way_to_the_whole_song() {
    let folder = tempfile::tempdir().unwrap();
    let b = bench(folder.path(), true).await;
    // Only the service has the song: better a piece than nothing.
    let reply = search(&b, "auto").await;
    assert!(reply.starts_with("正在试听") && reply.contains("会员"), "{reply}");
    let now = music(&b).await;
    assert_eq!((now["source"].as_str(), now["trial"].as_bool()), (Some("qq"), Some(true)));
    let before = b.core.player.snapshot().position;
    b.core.action("", "music_forward", false).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(b.core.player.snapshot().position - before < 5.0, "a trial cannot be steered");
    // The library has all of it.
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media/tone.wav"),
        folder.path().join("丙丁 - 远山.wav"),
    )
    .unwrap();
    b.core.player.rescan(Duration::ZERO).await;
    let reply = search(&b, "auto").await;
    assert_eq!(reply, "正在播放丙丁的《远山》。");
    assert_eq!(b.core.player.snapshot().source, Some("local"));
    // But not if the service was asked for by its name.
    let reply = search(&b, "qq").await;
    assert!(reply.starts_with("正在试听"), "{reply}");
}

/// Without a membership any song is one that can be heard to its end.
#[tokio::test]
async fn songs_for_members_are_only_tried_if_somebody_asks_for_them() {
    let folder = tempfile::tempdir().unwrap();
    let b = bench_with(folder.path(), "$([ $title = 远山 ] && echo true || echo false)").await;
    let ask = async |action, query: &str, source: &str| {
        let done = b.core.control_music(action, query, source).await.unwrap();
        let paper_agent::core::tools::Outcome::Done(text) = done else { panic!("nothing was found") };
        let now = b.core.player.snapshot();
        (text, now.title, now.source, now.trial)
    };
    use paper_agent::intents::MusicAction::*;
    ask(Switch, "qq", "auto").await;
    for _ in 0..3 {
        b.core.action("", "music_stop", false).await.unwrap();
        let (reply, title, _, trial) = ask(Next, "", "auto").await;
        assert_eq!((title.as_str(), trial), ("别的歌", false), "{reply}");
    }
    // With songs of one's own there is more to choose from.
    let tone = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media/tone.wav");
    std::fs::copy(tone, folder.path().join("丙丁 - 清晨.wav")).unwrap();
    b.core.player.rescan(Duration::ZERO).await;
    assert_eq!(ask(Next, "", "auto").await.0, "正在播放丙丁的《清晨》。");
    // Whoever names a song gets what there is of it.
    let (reply, _, source, trial) = ask(Play, "远山", "qq").await;
    assert!(trial && source == Some("qq") && reply.contains("会员"), "{reply}");
    let (_, list) = b.api("GET", "/api/music/shelf?source=qq", Value::Null).await;
    assert_eq!((&list["tracks"][0]["members"], &list["tracks"][1]["members"]), (&json!(true), &json!(false)));

    // A member hears them all, which shows with the first one.
    let folder = tempfile::tempdir().unwrap();
    let b = bench(folder.path(), false).await;
    assert!(!search(&b, "qq").await.contains("会员"));
    assert!(walk(b.dir.path(), "member"), "it is known after a restart as well");
}

/// Whether there is a file of this name anywhere below a folder.
fn walk(folder: &Path, name: &str) -> bool {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name() == name || entry.path().is_dir() && walk(&entry.path(), name))
}
