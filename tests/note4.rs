//! A NOTE4 in use: pictures, keys, questions and answers.

mod common;
#[path = "common/note.rs"]
mod note;

use std::time::{Duration, Instant};

use common::{Bench, last_reply, within_a_minute};
use note::{ID, Note, settings, settled, state, talk, until};
use serde_json::{Value, json};

const UP: u8 = 1;
const DOWN: u8 = 2;
const CONFIRM: u8 = 3;

async fn page(b: &Bench) -> String {
    state(b).await["page"].as_str().unwrap().to_string()
}

fn tone(seconds: f32, loud: i16) -> Vec<i16> {
    (0..(seconds * 16_000.0) as i32).map(|i| if i / 40 % 2 == 0 { loud } else { -loud }).collect()
}

fn loudness(samples: &[i16]) -> f32 {
    (samples.iter().map(|s| (*s as f32).powi(2)).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

#[tokio::test]
async fn it_shows_the_pages_and_its_keys_turn_them() {
    within_a_minute(8).await;
    let note = Note::start(0).await;
    let b = Bench::new(settings(&note, "", json!({}))).await;
    let home = settled(&b, &note).await;
    assert_eq!(note.name(), "Paper Agent");
    // Black on white, so most of it is not black.
    let black = home.iter().map(|byte| byte.count_ones()).sum::<u32>();
    assert!((3000..40_000).contains(&black), "{black}");
    let screen = &state(&b).await["screens"][0];
    assert_eq!((&screen["online"], &screen["model"], &screen["battery"]), (&json!(true), &json!("NOTE4"), &json!(73)));
    assert_eq!((&screen["signal"], &screen["note4"]["status"]), (&json!(-55), &json!("")));
    // The control page sees the same picture.
    let (_, _, png) = b.request("GET", &format!("/api/preview.png?screen={ID}"), Value::Null, "127.0.0.1", &[]).await;
    let picture = image::load_from_memory(&png).unwrap().into_luma8();
    assert_eq!(picture.dimensions(), (400, 300));
    let dots: Vec<u8> = picture
        .as_raw()
        .as_chunks::<8>()
        .0
        .iter()
        .map(|run| run.iter().fold(0, |b, v| b << 1 | (*v < 128) as u8))
        .collect();
    assert!(dots == note.shown().pop().unwrap());

    // The second card is chosen, then opened.
    note.press(DOWN, false).await;
    assert!(settled(&b, &note).await != home);
    note.press(CONFIRM, false).await;
    settled(&b, &note).await;
    assert_eq!(page(&b).await, "weather");
    let shanghai = settled(&b, &note).await;
    note.press(DOWN, false).await;
    assert!(settled(&b, &note).await != shanghai, "the next city");
    note.press(UP, false).await;
    assert!(settled(&b, &note).await == shanghai);
    note.press(CONFIRM, false).await;
    assert!(settled(&b, &note).await != shanghai, "the coming days");
    // Holding the upper key goes back step by step.
    note.press(UP, true).await;
    assert!(settled(&b, &note).await == shanghai);
    note.press(UP, true).await;
    settled(&b, &note).await;
    assert_eq!(page(&b).await, "home");
    note.press(UP, true).await;
    settled(&b, &note).await;
    assert_eq!(page(&b).await, "clock");
    note.press(DOWN, false).await;
    settled(&b, &note).await;
    assert_eq!(page(&b).await, "home");
}

#[tokio::test]
async fn more_cards_are_a_page_behind_the_start_page() {
    let note = Note::start(0).await;
    let mut config = settings(&note, "", json!({}));
    let kinds = ["assets", "weather", "music", "calendar"];
    let home: Vec<Value> = kinds.iter().map(|kind| json!({"type": kind})).collect();
    config["home"] = json!(home);
    let b = Bench::new(config).await;
    settled(&b, &note).await;
    let press = async |key: u8, long: bool| {
        note.press(key, long).await;
        settled(&b, &note).await;
        page(&b).await
    };
    // The third and the fourth card share a line.
    for _ in 0..3 {
        assert_eq!(press(DOWN, false).await, "home");
    }
    assert_eq!(press(CONFIRM, false).await, "calendar");
    let month = settled(&b, &note).await;
    press(DOWN, false).await;
    assert!(settled(&b, &note).await != month, "the next month");
    press(CONFIRM, false).await;
    assert!(settled(&b, &note).await == month, "back to today");
    assert_eq!(press(UP, true).await, "home");
    // One more, and the last place leads to a list.
    let mut home = home;
    home.push(json!({"type": "tool:gone"}));
    assert_eq!(b.api("POST", "/api/config", json!({"home": home})).await.0, 200);
    assert_eq!(press(CONFIRM, false).await, "more");
    assert_eq!(press(CONFIRM, false).await, "calendar");
    assert_eq!(press(UP, true).await, "more", "the way back is the one that was taken");
    assert_eq!(press(UP, true).await, "home");
}

#[tokio::test]
async fn beside_a_song_the_keys_are_for_the_sound() {
    within_a_minute(10).await;
    let note = Note::start(0).await;
    let b = Bench::new(settings(&note, "music", json!({}))).await;
    // The timer takes the volume away again.
    tokio::spawn(b.core.clone().run());
    let song = settled(&b, &note).await;
    note.press(UP, false).await;
    until("the volume is shown", async || settled(&b, &note).await != song).await;
    // It disappears by itself.
    until("the volume stays", async || settled(&b, &note).await == song).await;
    note.press(DOWN, true).await;
    until("the list is shown", async || settled(&b, &note).await != song).await;
    let list = settled(&b, &note).await;
    let shelf = state(&b).await["music_shelf"].clone();
    note.press(DOWN, true).await;
    assert!(settled(&b, &note).await != list, "the next source");
    assert_ne!(state(&b).await["music_shelf"], shelf);
    note.press(UP, true).await;
    // It tells which source would be played now.
    let song = settled(&b, &note).await;
    assert!(note.shown().len() > 5 && song != list);
    note.press(UP, true).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(settled(&b, &note).await == song, "a fixed page stays");
}

#[tokio::test]
async fn quick_keys_do_not_queue_up() {
    let note = Note::start(0).await;
    let b = Bench::new(settings(&note, "", json!({}))).await;
    note.refresh(Duration::from_millis(400));
    settled(&b, &note).await;
    let before = note.shown().len();
    let started = Instant::now();
    for _ in 0..3 {
        note.press(CONFIRM, false).await;
        note.press(UP, true).await;
    }
    note.press(DOWN, false).await;
    note.press(CONFIRM, false).await;
    until("the last key counts", async || page(&b).await == "weather").await;
    settled(&b, &note).await;
    let pictures = note.shown().len() - before;
    assert!(pictures <= 3, "{pictures} pictures in {:?}", started.elapsed());
}

#[tokio::test]
async fn a_question_is_answered_where_it_was_asked() {
    within_a_minute(8).await;
    let note = Note::start(0).await;
    let b = Bench::new(settings(&note, "clock", json!({"volume": 35}))).await;
    let clock = settled(&b, &note).await;
    b.mock.hear("你好吗");
    b.mock.reply("我很好，谢谢。你呢？");
    b.mock.speech(70);
    let seen = talk(&b, &note, &tone(1.23, 6000), &[]).await;
    assert_eq!(last_reply(&seen), "我很好，谢谢。你呢？");
    // What the recognition got is what was said, to the sample.
    let heard = b.mock.asked("/v1/audio/transcriptions");
    let wav = &heard[0].body;
    let at = wav.windows(4).position(|w| w == b"RIFF").unwrap();
    let size = u32::from_le_bytes(wav[at + 40..at + 44].try_into().unwrap()) as usize;
    assert_eq!(size, (1.23f32 * 16_000.0) as usize * 2);
    // The conversation was seen although this screen has a fixed page.
    assert!(note.shown().len() >= 3);
    assert!(settled(&b, &note).await == clock);

    // Both sentences were heard one after the other, in good time.
    let sounds = note.sounds();
    let [sound] = &sounds[..] else { panic!("{} sounds", sounds.len()) };
    assert!(sound.volume == 35 && !sound.stopped);
    let samples = sound.samples();
    // Ten characters of 70 milliseconds each, and perhaps a pause.
    let seconds = samples.len() as f32 / 16_000.0;
    assert!((0.7..1.0).contains(&seconds), "{seconds}");
    assert!(loudness(&samples[1600..9600]) > 2000.0);
    let first = sound.packets[0].1;
    for (i, (frame, at, _)) in sound.packets.iter().enumerate() {
        assert_eq!(*frame, i as u32);
        let due = Duration::from_millis(60) * *frame;
        let early = due.saturating_sub(at.duration_since(first));
        // Three are on their way ahead of time. Some systems wake a program up to 16 ms off.
        assert!(early <= Duration::from_millis(240), "the device keeps only six packets: {frame} {early:?}");
        assert!(at.duration_since(first) <= due, "too late to be heard: {frame}");
    }
}

#[tokio::test]
async fn an_answer_can_come_from_the_computer() {
    let note = Note::start(0).await;
    let b = Bench::new(settings(&note, "", json!({"speak": false}))).await;
    settled(&b, &note).await;
    b.mock.hear("你好");
    b.mock.reply("你好。");
    assert_eq!(last_reply(&talk(&b, &note, &tone(0.5, 6000), &[]).await), "你好。");
    assert!(note.sounds().is_empty());
    // One that was typed is never heard on the device.
    let (status, _) = b.api("POST", "/api/config", settings(&note, "", json!({}))).await;
    assert_eq!(status, 200);
    b.mock.reply("在的。");
    b.core.ask("在吗").unwrap();
    assert_eq!(last_reply(&b.watch().await), "在的。");
    assert!(note.sounds().is_empty());
}

#[tokio::test]
async fn a_key_ends_an_answer() {
    within_a_minute(8).await;
    let note = Note::start(0).await;
    let b = Bench::new(settings(&note, "own", json!({}))).await;
    let home = settled(&b, &note).await;
    b.mock.hear("讲个故事");
    b.mock.reply(&"很久很久以前，有一座山。".repeat(8));
    b.mock.speech(100);
    note.say(&tone(0.5, 6000), &[]).await;
    until("the answer begins", async || note.sounds().first().is_some_and(|s| s.packets.len() > 6)).await;
    note.press(CONFIRM, false).await;
    until("the sound stops", async || note.sounds()[0].stopped).await;
    assert!(b.core.conversation().is_none());
    assert!(settled(&b, &note).await == home);
    // Who only taps the key says nothing.
    b.mock.forget();
    note.say(&[], &[]).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(b.core.conversation().is_none() && b.mock.asked("/v1/audio/transcriptions").is_empty());
}

#[tokio::test]
async fn lost_packets_change_nothing() {
    let note = Note::start(0).await;
    note.lose(5);
    let b = Bench::new(settings(&note, "", json!({}))).await;
    settled(&b, &note).await;
    for (key, long, expected) in [(DOWN, false, "home"), (CONFIRM, false, "weather"), (UP, true, "home")] {
        note.press(key, long).await;
        settled(&b, &note).await;
        assert_eq!(page(&b).await, expected);
    }
    b.mock.hear("你好");
    b.mock.reply("你好呀。");
    assert_eq!(last_reply(&talk(&b, &note, &tone(1.0, 6000), &[3, 9]).await), "你好呀。");
    let wav = b.mock.asked("/v1/audio/transcriptions").pop().unwrap().body;
    let at = wav.windows(4).position(|w| w == b"RIFF").unwrap();
    assert_eq!(u32::from_le_bytes(wav[at + 40..at + 44].try_into().unwrap()), 32_000);
}

#[tokio::test]
async fn a_lost_connection_comes_back() {
    let note = Note::start(0).await;
    let b = Bench::new(settings(&note, "", json!({}))).await;
    settled(&b, &note).await;
    note.restart();
    let before = note.shown().len();
    note.press(UP, false).await;
    // The next request shows that the device has forgotten this computer.
    b.api("POST", "/api/action", json!({"action": "open_weather"})).await;
    until("a new connection", async || note.is_taken() && note.shown().len() > before).await;
    settled(&b, &note).await;
    // Somebody else has it now.
    note.restart();
    note.take_away();
    b.api("POST", "/api/action", json!({"action": "home"})).await;
    until("the page tells it", async || state(&b).await["screens"][0]["note4"]["status"] == "正由另一台电脑使用").await;
}

#[tokio::test]
async fn the_control_page_finds_it() {
    let note = Note::start(0).await;
    let b = Bench::new(json!({})).await;
    let (status, answer) = b.api("POST", "/api/screens", json!({"operation": "find", "address": note.address()})).await;
    let mut found = json!({"id": ID, "kind": "note4", "address": note.address(), "state": "free", "added": false});
    assert_eq!((status.as_u16(), &answer["found"]), (200, &json!([found])));
    assert!(!note.is_taken(), "looking takes nothing over");
    found["operation"] = json!("add");
    assert_eq!(b.api("POST", "/api/screens", found).await.0, 200);
    settled(&b, &note).await;
    let row = state(&b).await["screens"][0].clone();
    assert_eq!((&row["main"], &row["note4"]["volume"]), (&json!(true), &json!(60)), "{row}");
    // Removing it gives it back, and so does quitting.
    assert_eq!(b.api("POST", "/api/screens", json!({"operation": "remove", "id": ID})).await.0, 200);
    until("the device is free", async || !note.is_taken()).await;
    assert_eq!(state(&b).await["screens"], json!([]));
    b.core.set_config(&settings(&note, "", json!({}))).unwrap();
    settled(&b, &note).await;
    b.core.close().await;
    assert!(!note.is_taken());
}

/// A folder with one song: a tone that rises, so that every moment of it can
/// be told from others.
fn song(folder: &std::path::Path, seconds: u32) {
    let rate = 16_000u32;
    let sample = |i: u32| {
        let at = i as f32 / rate as f32;
        ((at * std::f32::consts::TAU * (300.0 + 40.0 * at)).sin() * 12_000.0) as i16
    };
    let size = rate * seconds * 2;
    let mut file = Vec::from(*b"RIFF");
    file.extend((36 + size).to_le_bytes());
    file.extend(*b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend(rate.to_le_bytes());
    file.extend((rate * 2).to_le_bytes());
    file.extend(*b"\x02\0\x10\0data");
    file.extend(size.to_le_bytes());
    file.extend((0..rate * seconds).flat_map(|i| sample(i).to_le_bytes()));
    std::fs::write(folder.join("歌手 - 长音.wav"), file).unwrap();
}

/// How often the tone goes up and down in a second of what was heard, which
/// tells the moment of the song.
fn moment(samples: &[i16]) -> f32 {
    let crossings = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f32;
    let pitch = crossings * 16_000.0 / samples.len() as f32;
    // The pitch rises by 80 in every second.
    (pitch - 300.0) / 80.0
}

/// With music that is heard on the device.
async fn with_music(note: &Note, seconds: u32, more: Value) -> (Bench, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    song(folder.path(), seconds);
    let mut all = settings(note, "", more);
    all["music_dir"] = json!(folder.path());
    all["music_sources"] = json!(["local"]);
    all["music_screen"] = json!(ID);
    let b = Bench::in_real_time(all).await;
    tokio::spawn(b.core.clone().run());
    until("the folder is read", async || state(&b).await["library"]["count"] == 1).await;
    settled(&b, note).await;
    b.core.action("", "music_toggle", false).await.unwrap();
    (b, folder)
}

fn packets(note: &Note) -> usize {
    note.sounds().iter().map(|s| s.packets.len()).sum()
}

#[tokio::test]
async fn music_is_heard_on_it_and_becomes_louder() {
    let note = Note::start(0).await;
    let (b, _folder) = with_music(&note, 4, json!({"volume": 60})).await;
    until("a second is heard", async || packets(&note) > 20).await;
    let music = state(&b).await["music"].clone();
    assert_eq!((&music["playing"], &music["error"]), (&json!(true), &json!("")));
    for _ in 0..4 {
        b.core.action("", "volume_up", false).await.unwrap();
    }
    assert_eq!(state(&b).await["config"]["screens"][0]["note4"]["volume"], 80);
    until("the song ends", async || note.sounds()[0].end.is_some()).await;
    let sounds = note.sounds();
    assert_eq!((sounds.len(), sounds[0].volume), (1, 100), "the device plays at its loudest");
    let samples = sounds[0].samples();
    assert!((3.9..4.1).contains(&(samples.len() as f32 / 16_000.0)), "{}", samples.len());
    // 20 percent more are 10 decibels.
    let (before, after) = (loudness(&samples[3200..12_000]), loudness(&samples[40_000..60_000]));
    assert!((750.0..950.0).contains(&before) && (2.8..3.5).contains(&(after / before)), "{before} {after}");
}

#[tokio::test]
async fn music_goes_on_after_a_question() {
    let note = Note::start(0).await;
    let (b, _folder) = with_music(&note, 5, json!({"volume": 100})).await;
    until("a second is heard", async || packets(&note) > 18).await;
    b.mock.hear("你好");
    b.mock.reply("在的。");
    talk(&b, &note, &tone(0.4, 6000), &[]).await;
    until("the song goes on", async || note.sounds().len() == 3 && packets(&note) > 40).await;
    let sounds = note.sounds();
    assert_eq!((sounds[1].volume, sounds[1].stopped), (100, false), "the answer in between");
    // It goes on where it was, give or take what waited in the device.
    let (first, second) = (sounds[0].samples(), sounds[2].samples());
    let stopped = moment(&first[first.len() - 8000..]) + 0.25;
    let resumed = moment(&second[..8000]) - 0.25;
    assert!((resumed - stopped).abs() < 0.35, "stopped at {stopped}, went on at {resumed}");
    // Pausing stops the device at once, and resuming begins there.
    b.core.action("", "music_pause", false).await.unwrap();
    until("the device is quiet", async || note.sounds()[2].stopped).await;
    b.core.action("", "music_resume", false).await.unwrap();
    until("the song goes on", async || note.sounds().len() == 4).await;
}

#[tokio::test]
async fn an_older_device_gets_a_long_song_in_parts() {
    let note = Note::start(0).await;
    note.limit(20);
    let (b, _folder) = with_music(&note, 4, json!({"volume": 100})).await;
    until("the song ends", async || note.sounds().last().is_some_and(|s| s.end.is_some())).await;
    let sounds = note.sounds();
    assert!((4..=6).contains(&sounds.len()), "{}", sounds.len());
    // Nothing is missing between two parts.
    let ends: Vec<f32> = sounds
        .iter()
        .filter(|s| s.packets.len() > 12)
        .flat_map(|s| {
            let samples = s.samples();
            [moment(&samples[..6400]) - 0.2, moment(&samples[samples.len() - 6400..]) + 0.2]
        })
        .collect();
    for [end, start] in ends[1..].as_chunks::<2>().0 {
        assert!((-0.4..0.15).contains(&(start - end)), "{ends:?}");
    }
    drop(b);
}

#[tokio::test]
async fn music_moves_between_the_computer_and_the_device() {
    let note = Note::start(0).await;
    let (b, _folder) = with_music(&note, 20, json!({})).await;
    until("it is heard", async || packets(&note) > 10).await;
    let place = async |id: &str| assert_eq!(b.api("POST", "/api/config", json!({"music_screen": id})).await.0, 200);
    let playing = async || state(&b).await["music"]["playing"] == true;
    place("").await;
    until("the device is quiet", async || note.sounds()[0].stopped).await;
    assert!(playing().await);
    let before = packets(&note);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(packets(&note), before);
    place(ID).await;
    until("it is heard again", async || packets(&note) > before + 5).await;
    // Another computer takes the device. The song waits for it.
    note.restart();
    note.take_away();
    b.api("POST", "/api/action", json!({"action": "open_weather"})).await;
    until("the song waits", async || !playing().await).await;
    let music = state(&b).await["music"].clone();
    assert_eq!((&music["paused"], &music["error"]), (&json!(true), &json!("NOTE4 已断开，音乐已暂停。")));
    // Somebody who wants to hear it now is told why that is not possible.
    b.api("POST", "/api/action", json!({"action": "music_resume"})).await;
    assert!(state(&b).await["music"]["error"].as_str().unwrap().contains("改为由电脑播放"));
    note.restart();
    let count = packets(&note);
    b.api("POST", "/api/config", settings(&note, "", json!({"volume": 61}))).await;
    place(ID).await;
    until("the song goes on", async || packets(&note) > count + 5).await;
    assert!(playing().await);
}

#[tokio::test]
async fn a_second_screen_has_pages_and_conversations_of_its_own() {
    within_a_minute(10).await;
    let note = Note::start(0).await;
    let mut both = settings(&note, "own", json!({}));
    both["screens"].as_array_mut().unwrap().push(json!({"id": "aaaa00000001"}));
    let b = Bench::new(both).await;
    let ask = async || {
        let path = "/api/screen.png?after=-1";
        b.request("GET", path, Value::Null, "192.168.1.50", &[("x-paper-id", "aaaa00000001")]).await.2
    };
    ask().await;
    let home = settled(&b, &note).await;
    // The remote is for the PaperS3.
    b.core.on_key(common::REMOTE, "KEY_POWER", 1);
    until("the main screen follows", async || page(&b).await == "clock").await;
    assert!(settled(&b, &note).await == home);
    b.core.on_key(common::REMOTE, "KEY_HOME", 1);
    until("the main screen follows", async || page(&b).await == "home").await;
    // What is said into the NOTE4 is for the NOTE4, and shown nowhere else.
    b.mock.hear("打开音乐页面");
    b.mock.speech(150);
    let start = ask().await;
    note.say(&tone(0.5, 6000), &[]).await;
    until("the answer is shown", async || b.core.conversation().is_some_and(|o| !o.reply.is_empty())).await;
    assert!(ask().await == start);
    b.watch().await;
    assert_eq!(page(&b).await, "home");
    assert!(settled(&b, &note).await != home);
    // The remote's microphone is for the main screen.
    let music = settled(&b, &note).await;
    b.say("打开天气页面").await;
    assert_eq!(page(&b).await, "weather");
    assert!(settled(&b, &note).await == music);
}
