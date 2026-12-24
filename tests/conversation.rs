//! Whole conversations: recording, recognition, model, tools, speech, memory.

mod common;

use std::time::{Duration, Instant};

use common::{Bench, REMOTE, last_reply, speech};
use paper_agent::remote::Signal;
use paper_agent::remote::atvv::Event;
use serde_json::{Value, json};

fn local(extra: Value) -> Value {
    let mut config =
        json!({"ai_provider": "local", "voice_mode": "standard", "captions": "off", "memory_enabled": true});
    config.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    config
}

fn online(extra: Value) -> Value {
    let mut config = json!({"ai_provider": "online", "online_model": "gpt-b", "asr_provider": "online", "tts_provider": "online",
        "captions": "off", "memory_enabled": true, "online_api_key": "sk-chat-1234567890", "online_asr_api_key": "sk-asr-1234567890",
        "online_tts_api_key": "sk-tts-1234567890"});
    config.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    config
}

#[tokio::test]
async fn a_question_is_heard_answered_spoken_and_remembered() {
    let b = Bench::new(local(json!({}))).await;
    b.core.edit_memory("add_fact", "我喜欢喝茶", "").await.unwrap();
    b.mock.reply("你可以喝**龙井**。它清香爽口，很适合下午。");
    let seen = b.say("下午喝点什么好").await;
    let titles: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
    assert_eq!(titles.first(), Some(&"正在听"));
    assert!(titles.contains(&"正在思考") && titles.last() == Some(&"正在回答"), "{titles:?}");
    assert_eq!(last_reply(&seen), "你可以喝龙井。它清香爽口，很适合下午。");
    assert_eq!(b.mock.spoken(), ["你可以喝龙井。它清香爽口，很适合下午。"]);
    let request = b.mock.asked("/api/chat")[0].json();
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("我喜欢喝茶"), "{system}");
    let question = request["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap();
    assert!(question.ends_with("\n下午喝点什么好") && question.starts_with("（现在是 20"), "{question}");
    let memory = b.core.memory.all().unwrap();
    assert_eq!((memory.turns.len(), memory.turns[0].reply.as_str()), (1, "你可以喝龙井。它清香爽口，很适合下午。"));

    // The next question brings the earlier turn along.
    b.mock.reply("不客气，祝你下午愉快。");
    b.say("谢谢你的建议").await;
    let request = b.mock.asked("/api/chat")[1].json();
    let roles: Vec<&str> =
        request["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
}

#[tokio::test]
async fn speaking_starts_before_the_answer_is_complete() {
    let b = Bench::new(local(json!({}))).await;
    b.mock.slow(Duration::from_millis(40));
    b.mock
        .reply("第一句话已经写好了。后面还有很多很多内容，需要慢慢地写出来，所以第一句应该先说。最后是结尾的一句话。");
    b.say("讲讲这个").await;
    let spoken = b.mock.asked("/v1/audio/speech");
    assert_eq!(spoken.len(), 3, "{:?}", b.mock.spoken());
    let started = b.mock.asked("/api/chat")[0].at;
    let first = spoken[0].at - started;
    let last = spoken[2].at - started;
    assert!(first < Duration::from_millis(400) && last > Duration::from_millis(500), "{first:?} {last:?}");
}

#[tokio::test]
async fn explicit_commands_need_no_model() {
    let b = Bench::new(local(json!({}))).await;
    for (words, answer) in [
        ("明天上海天气怎么样", "抱歉，无法连接天气服务，请检查网络。"),
        ("请帮我记一下，我的车停在三楼", "好的，我记住了。"),
        ("打开天气页面", "好的，已打开天气页面。"),
        ("暂停音乐", "现在没有播放音乐。"),
    ] {
        let seen = b.say(words).await;
        assert_eq!(last_reply(&seen), answer, "{words}");
    }
    assert!(b.mock.asked("/api/chat").is_empty());
    assert_eq!(b.core.memory.all().unwrap().facts, ["我的车停在三楼"]);
}

#[tokio::test]
async fn an_own_tool_acts_once_and_its_receipt_is_spoken() {
    let b = Bench::new(local(json!({"tools": ["music", "quotes"]}))).await;
    b.mock.call_tool("paper_music_control", json!({"action": "pause"}));
    let seen = b.say("把歌停一下").await;
    assert_eq!(last_reply(&seen), "现在没有播放音乐。");
    let requests = b.mock.asked("/api/chat");
    assert_eq!(requests.len(), 1, "the receipt needs no summary");
    let names: Vec<String> = requests[0].json()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["paper_music_status", "paper_music_control", "paper_quote", "paper_quote_history"]);

    // A model may not turn an unrelated sentence into an action.
    b.mock.call_tool("paper_music_control", json!({"action": "stop"}));
    b.mock.reply("今天过得不错。");
    let seen = b.say("今天过得怎么样").await;
    assert_eq!(last_reply(&seen), "今天过得不错。");
    let result =
        b.mock.asked("/api/chat").last().unwrap().json()["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(result["content"].as_str().unwrap().contains("没有要求这样做"), "{result}");

    // Neither can it use what was switched off.
    b.mock.call_tool("paper_weather", json!({}));
    b.mock.reply("好的。");
    b.say("随便聊聊").await;
    let result =
        b.mock.asked("/api/chat").last().unwrap().json()["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(result["content"].as_str().unwrap().contains("没有这个工具"), "{result}");
    assert_eq!(b.core.catalog()["recent"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn facts_are_kept_in_the_users_words() {
    let b = Bench::new(local(json!({}))).await;
    let seen = b.say("请记住我喜欢爬山").await;
    assert_eq!(last_reply(&seen), "好的，我记住了。");
    assert_eq!(b.core.memory.all().unwrap().facts, ["我喜欢爬山"]);
    assert!(b.mock.asked("/api/chat").is_empty());
}

#[tokio::test]
async fn a_model_can_look_things_up_in_several_steps() {
    let b = Bench::new(local(json!({"tools": ["quotes", "music"]}))).await;
    b.mock
        .quotes(json!([{"symbol": "XAU", "name": "黄金", "price": 4400.5, "currency": "USD", "change_percent": 1.2}]));
    b.mock.call_tool("paper_quote", json!({"symbol": "黄金"}));
    // The same question again is not asked twice.
    b.mock.call_tool("paper_quote", json!({"symbol": "黄金"}));
    b.mock.call_tool("paper_music_status", json!({}));
    b.mock.reply("黄金现在是四千四百美元左右，也没有在放歌。");
    let seen = b.say("帮我看看那个亮闪闪的金属多少钱，现在在放什么").await;
    assert_eq!(last_reply(&seen), "黄金现在是四千四百美元左右，也没有在放歌。");
    let requests = b.mock.asked("/api/chat");
    assert_eq!(requests.len(), 4);
    let messages = requests[3].json()["messages"].as_array().unwrap().clone();
    let results: Vec<&Value> = messages.iter().filter(|m| m["role"] == "tool").collect();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["tool_name"], "paper_quote");
    assert!(results[0]["content"].as_str().unwrap().contains("4400.5"));
    assert!(results[1]["content"].as_str().unwrap().contains("已经做过"));
    assert!(results[2]["content"].as_str().unwrap().contains("\"playing\":false"));
}

#[tokio::test]
async fn a_model_in_circles_has_to_answer_in_the_end() {
    let b = Bench::new(local(json!({"tools": ["music"]}))).await;
    for i in 0..4 {
        b.mock.call_tool("paper_music_control", json!({"action": "play", "query": format!("歌{i}")}));
    }
    b.mock.reply("没有找到合适的歌。");
    let seen = b.say("放一首适合下雨天听的歌").await;
    assert_eq!(last_reply(&seen), "没有找到合适的歌。");
    let requests = b.mock.asked("/api/chat");
    assert_eq!(requests.len(), 5);
    assert!(requests[4].json().get("tools").is_none(), "no more tools in the last step");
}

#[tokio::test]
async fn a_model_without_tools_still_answers() {
    let b = Bench::new(local(json!({}))).await;
    b.mock.refuse_tools();
    b.mock.reply("你好，我在。");
    b.mock.reply("当然可以。");
    let seen = b.say("你好呀").await;
    assert_eq!(last_reply(&seen), "你好，我在。");
    assert_eq!(b.mock.asked("/api/chat").len(), 2);
    let state = b.core.snapshot();
    assert!(state.iter().any(|(name, v)| *name == "tools_refused" && *v == json!(true)));
    // From now on it is asked without them at once.
    let seen = b.say("聊聊天可以吗").await;
    assert_eq!((last_reply(&seen), b.mock.asked("/api/chat").len()), ("当然可以。", 3));
}

#[tokio::test]
async fn own_addresses_answer_by_phrase_by_key_and_by_model() {
    let b = Bench::new(local(json!({"tools": []}))).await;
    let save = |item: Value| b.core.queries.save(&item).unwrap();
    let light = save(json!({"name": "台灯", "url": format!("{}/echo", b.url), "method": "POST",
        "body": "{\"room\": \"{{room:房间名}}\"}", "path": "text", "trigger": "台灯"}));
    save(json!({"id": "warm", "name": "室温", "url": format!("{}/echo", b.url), "trigger": "屋里多少度",
        "path": "list.0.value", "template": "屋里现在 {value} 度"}));
    let seen = b.say("屋里多少度呀").await;
    assert_eq!(last_reply(&seen), "屋里现在 21.5 度");
    assert!(b.mock.asked("/api/chat").is_empty());
    // A key does the same.
    b.core.action("", "tool:warm", false).await.unwrap();
    assert_eq!(last_reply(&b.watch().await), "屋里现在 21.5 度");
    assert!(b.core.action("", &format!("tool:{}", light.id), false).await.is_err(), "the room is missing");
    // An address with a blank needs a model to fill it in.
    b.mock.call_tool(&format!("paper_{}", light.alias()), json!({"room": "客\"厅"}));
    b.mock.reply("客厅的台灯打开了。");
    let seen = b.say("打开客厅的台灯").await;
    assert_eq!(last_reply(&seen), "客厅的台灯打开了。");
    let sent = b.mock.asked("/echo").last().unwrap().json();
    assert_eq!(sent, json!({"room": "客\"厅"}));
}

#[tokio::test]
async fn an_answer_can_be_stopped_and_repeated() {
    let b = Bench::new(local(json!({}))).await;
    b.mock.reply("今天是个好日子，适合出门走走。");
    b.say("说点什么").await;
    b.core.action("", "repeat_answer", false).await.unwrap();
    let seen = b.watch().await;
    assert_eq!((seen.last().unwrap().1.as_str(), last_reply(&seen)), ("说点什么", "今天是个好日子，适合出门走走。"));
    assert_eq!(b.mock.asked("/api/chat").len(), 1);
    assert_eq!(b.core.memory.all().unwrap().turns.len(), 1, "a repetition is no new turn");
    b.mock.speech(3000);
    b.core.action("", "repeat_answer", false).await.unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while b.core.conversation().is_none_or(|o| o.title != "正在回答") {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    b.core.action("", "stop_talking", false).await.unwrap();
    assert!(b.core.conversation().is_none());
}

#[tokio::test]
async fn online_services_get_their_own_keys() {
    let b = Bench::new(online(json!({"tools": ["music"]}))).await;
    b.mock.reply_with(json!({"content": "", "reasoning_content": "想一下", "tool_calls": [
        {"id": "call_7", "function": {"name": "paper_music_status", "arguments": {}}}]}));
    b.mock.reply("目前很安静，没有在放歌。");
    let seen = b.say("在放什么歌呀").await;
    assert_eq!(last_reply(&seen), "目前很安静，没有在放歌。");
    let requests = b.mock.asked("/v1/chat/completions");
    assert_eq!(requests[0].key(), "Bearer sk-chat-1234567890");
    assert_eq!(b.mock.asked("/v1/audio/transcriptions")[0].key(), "Bearer sk-asr-1234567890");
    assert_eq!(b.mock.asked("/v1/audio/speech")[0].key(), "Bearer sk-tts-1234567890");
    let messages = requests[1].json()["messages"].clone();
    let count = messages.as_array().unwrap().len();
    assert_eq!(messages[count - 2]["reasoning_content"], "想一下");
    assert_eq!(messages[count - 2]["tool_calls"][0]["id"], "call_7");
    assert_eq!(messages[count - 1]["tool_call_id"], "call_7");
}

#[tokio::test]
async fn one_audio_model_can_listen_and_answer() {
    let b = Bench::new(local(json!({"voice_mode": "audio-direct", "tools": []}))).await;
    b.mock.reply(r#"{"transcript": "你好呀", "reply": "你好，很高兴见到你。"}"#);
    let seen = b.say("(unused)").await;
    assert_eq!(seen.last().unwrap().1, "你好呀");
    assert_eq!(last_reply(&seen), "你好，很高兴见到你。");
    assert!(b.mock.asked("/v1/audio/transcriptions").is_empty() && b.mock.asked("/api/chat").is_empty());
    // An unusable answer is not guessed at: the recording is transcribed.
    b.mock.reply("这不是 JSON");
    b.mock.reply("我在的，请讲。");
    b.mock.hear("你在吗");
    let seen = b.say("你在吗").await;
    assert_eq!((seen.last().unwrap().1.as_str(), last_reply(&seen)), ("你在吗", "我在的，请讲。"));
}

#[tokio::test]
async fn a_chat_model_that_can_listen_writes_down_the_words_first() {
    let settings = json!({"online_model": "mimo-v2.6-flash", "asr_provider": "chat_model"});
    let b = Bench::new(online(settings)).await;
    b.mock.reply(r#"{"transcript": "讲个笑话"}"#);
    b.mock.reply("从前有座山，山里有个庙。");
    let seen = b.say("(unused)").await;
    assert_eq!((seen.last().unwrap().1.as_str(), last_reply(&seen)), ("讲个笑话", "从前有座山，山里有个庙。"));
    let requests = b.mock.asked("/v1/chat/completions");
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].json()["messages"][0]["content"][0]["type"], "input_audio");
    assert!(requests[0].json()["tools"].is_null() && requests[1].json()["tools"].is_array());
    // Plain commands need one request only, also when the words come without
    // the JSON around them.
    b.mock.reply("打开天气页面");
    assert_eq!(last_reply(&b.say("(unused)").await), "好的，已打开天气页面。");
    b.mock.reply(r#"{"transcript": ""}"#);
    assert_eq!(last_reply(&b.say("(unused)").await), "没有听清楚，请再说一次。");
    assert_eq!(b.mock.asked("/v1/chat/completions").len(), 4);
}

#[tokio::test]
async fn silence_is_not_sent_to_anybody() {
    let b = Bench::new(local(json!({}))).await;
    b.core.on_signal(REMOTE, Signal::Voice(Event::Started));
    b.core.on_signal(REMOTE, Signal::Voice(Event::Complete(vec![0; 64_000])));
    assert_eq!(last_reply(&b.watch().await), "没有听到声音，请按住语音键，对着遥控器再说一次。");
    assert!(b.mock.asked("/v1/audio/transcriptions").is_empty());
}

#[tokio::test]
async fn questions_can_be_typed() {
    let b = Bench::new(local(json!({}))).await;
    b.mock.reply("打字也可以的。");
    let (status, _) = b.api("POST", "/api/talk", json!({"text": " 可以打字问吗 "})).await;
    assert_eq!(status, 200);
    let seen = b.watch().await;
    assert_eq!((seen.last().unwrap().1.as_str(), last_reply(&seen)), ("可以打字问吗", "打字也可以的。"));
    assert!(b.mock.asked("/v1/audio/transcriptions").is_empty());
    assert_eq!(b.api("POST", "/api/talk", json!({"text": " "})).await.0, 400);
}

#[tokio::test]
async fn failures_are_shown_and_do_not_block_the_next_question() {
    let b = Bench::new(local(json!({}))).await;
    b.mock.break_path("/v1/audio/transcriptions");
    let seen = b.say("听得到吗").await;
    assert_eq!(
        (seen.last().unwrap().0.as_str(), last_reply(&seen)),
        ("暂时无法处理", "本机的语音识别没有回应。请在“AI 模型”页检查语音识别服务。")
    );
    b.mock.repair();
    // Without speech the answer can still be read, and it is remembered.
    b.mock.break_path("/v1/audio/speech");
    b.mock.reply("听得到。");
    let started = Instant::now();
    let seen = b.say("听得到吗").await;
    assert_eq!((seen.last().unwrap().0.as_str(), last_reply(&seen)), ("无法播报，请看文字", "听得到。"));
    assert!(started.elapsed() > Duration::from_secs(2));
    assert_eq!(b.core.memory.all().unwrap().turns.len(), 1);
}

#[tokio::test]
async fn a_new_question_interrupts_the_answer() {
    let b = Bench::new(local(json!({}))).await;
    b.mock.speech(3000);
    b.mock.reply("这是一个很长的回答，需要说很久很久才能全部说完，而且后面还有更多的话。");
    b.mock.hear("讲个故事");
    b.core.on_signal(REMOTE, Signal::Voice(Event::Started));
    b.core.on_signal(REMOTE, Signal::Voice(Event::Complete(speech())));
    let end = Instant::now() + Duration::from_secs(5);
    while b.core.conversation().is_none_or(|o| o.title != "正在回答") {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    b.mock.speech(1);
    b.mock.reply("好的，换一个话题。");
    let seen = b.say("换个话题").await;
    assert_eq!(last_reply(&seen), "好的，换一个话题。");
    let turns = b.core.memory.all().unwrap().turns;
    assert_eq!((turns.len(), turns[0].transcript.as_str()), (1, "换个话题"), "an interrupted answer is not remembered");
    // Releasing the key without a word ends the conversation.
    b.core.on_signal(REMOTE, Signal::Voice(Event::Started));
    assert_eq!(b.core.conversation().unwrap().title, "正在听");
    b.core.on_signal(REMOTE, Signal::Voice(Event::Aborted));
    assert!(b.core.conversation().is_none());
}

#[tokio::test]
async fn captions_follow_the_speech() {
    let b = Bench::new(local(json!({"captions": "on"}))).await;
    b.mock.hear("今天");
    b.core.on_signal(REMOTE, Signal::Voice(Event::Started));
    b.core.on_signal(REMOTE, Signal::Voice(Event::Partial(speech())));
    let end = Instant::now() + Duration::from_secs(5);
    while b.core.conversation().is_none_or(|o| o.user != "今天") {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    b.mock.reply("今天是个好天气，适合出门走走。");
    b.mock.hear("今天适合出门吗");
    b.core.on_signal(REMOTE, Signal::Voice(Event::Complete(speech())));
    let seen = b.watch().await;
    assert_eq!(seen.last().unwrap().1, "今天适合出门吗");
}

/// Three songs of two artists, each as long as `seconds`.
fn songs(folder: &std::path::Path, seconds: usize) {
    for name in ["甲乙 - 清晨", "甲乙 - 傍晚", "丙丁 - 远山"] {
        let size = seconds * 8000;
        let mut data = Vec::from(*b"RIFF");
        data.extend((36 + size as u32).to_le_bytes());
        data.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data");
        data.extend((size as u32).to_le_bytes());
        data.resize(data.len() + size, 128);
        std::fs::write(folder.join(format!("{name}.wav")), data).unwrap();
    }
}

#[tokio::test]
async fn asking_for_an_artist_plays_all_of_it() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 600);
    let b = Bench::new(local(json!({"music_dir": folder.path(), "music_sources": ["local"]}))).await;
    let reply = |seen: &[(String, String, String)]| last_reply(seen).to_string();
    let first = reply(&b.say("播放甲乙的歌").await);
    assert!(first.starts_with("找到 2 首，正在播放甲乙的"), "{first}");
    let now = b.core.player.snapshot();
    assert_eq!((now.artist.as_str(), now.place, now.count, now.playing), ("甲乙", 1, 2, true));
    // A song by its name, and what was stopped again.
    assert_eq!(reply(&b.say("播放远山").await), "正在播放丙丁的《远山》。");
    assert_eq!(b.core.player.snapshot().count, 3, "then the library goes on");
    b.say("停止播放").await;
    assert!(b.core.player.is_idle());
    assert_eq!(reply(&b.say("播放音乐").await), "正在播放丙丁的《远山》。");
    b.core.action("", "music_stop", false).await.unwrap();
    b.core.action("", "music_toggle", false).await.unwrap();
    assert_eq!(b.core.player.snapshot().title, "远山");
    // Within the song, and from one source to another.
    for (words, answer) in [
        ("快进五分钟", "已快进到"),
        ("后退二十秒", "已后退到"),
        ("从头播放", "好的，从头播放。"),
        ("切换到本地音乐", "已切换到本地音乐，共 3 首。"),
        ("切换音源", "已切换到网络电台。"),
        ("换成音乐服务器", "还没有设置音乐服务器。"),
    ] {
        let answered = reply(&b.say(words).await);
        assert!(answered.starts_with(answer), "{words}: {answered}");
    }
    assert!(b.mock.asked("/api/chat").is_empty());
    b.say("切换到本地音乐").await;
    // Anything at all, in another order than the folder's.
    b.core.action("", "music_stop", false).await.unwrap();
    b.core.action("", "music_random", false).await.unwrap();
    let now = b.core.player.snapshot();
    assert_eq!((now.place, now.count, now.playing), (1, 3, true));
}

#[tokio::test]
async fn a_touch_ends_an_answer() {
    let b = Bench::new(local(json!({}))).await;
    for touch in [true, false] {
        b.mock.reply("这是一个很长很长的回答，要说上好一会儿。");
        b.mock.speech(3000);
        b.core.ask("随便说说").unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while b.core.conversation().is_none_or(|o| o.title != "正在回答") {
            assert!(Instant::now() < end);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        b.core.action("", "down", false).await.unwrap();
        assert!(b.core.conversation().is_some(), "moving around does not end it");
        if touch {
            b.core.on_touch("", 500, 300).await.unwrap();
        } else {
            b.core.action("", "back", false).await.unwrap();
        }
        assert!(b.core.conversation().is_none());
    }
}
