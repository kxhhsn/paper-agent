//! Whole conversations: recording, recognition, model, tools, speech, memory.

mod common;

use std::time::{Duration, Instant};

use common::{Bench, REMOTE, last_reply, speech};
use paper_agent::remote::Signal;
use paper_agent::remote::atvv::Event;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

/// What a user once asked and got no answer to.
#[tokio::test]
async fn wishes_about_the_device_are_carried_out() {
    let quote = |symbol: &str, name: &str, price: f64| json!({"symbol": symbol, "name": name, "price": price});
    let b = Bench::new(local(json!({"cities": ["上海", "北京"]}))).await;
    b.mock.quotes(json!([quote("sh000001", "上证指数", 3935.49), quote("btc", "比特币", 87648.06)]));
    let page = async || b.api("GET", "/api/state", Value::Null).await.1["page"].as_str().unwrap().to_string();
    let picture = async || b.request("GET", "/api/preview.png?screen=", Value::Null, "127.0.0.1", &[]).await.2;
    for (words, answer, shown) in [
        ("屏幕进入锁屏状态。", "好的，已显示时钟。", "clock"),
        ("打开行情页面并调到比特币页面。", "好的，已打开比特币的行情。", "assets"),
        ("嗯，屏幕看一下上证指数。", "上证指数最新报价 3935.49。", "assets"),
        ("切换到北京的天气", "好的，已打开北京的天气。", "weather"),
        ("打开日历", "好的，已打开日历。", "calendar"),
        ("打开天气页面", "好的，已打开天气页面。", "weather"),
        ("音量调到30", "音量 30%。", "weather"),
        (
            "电台有几个频道",
            "收藏了 4 个电台：中国之声、音乐之声、经典音乐广播、Groove Salad。说“播放”加电台名就可以收听。",
            "weather",
        ),
        ("在 NOTE4 上播放", "还没有添加 NOTE4，可以在控制页面的“屏幕”中搜索并添加。", "weather"),
    ] {
        let before = picture().await;
        let seen = b.say(words).await;
        assert_eq!((last_reply(&seen), page().await.as_str()), (answer, shown), "{words}");
        assert!(shown == "weather" || picture().await != before, "{words}");
    }
    assert!(b.mock.asked("/api/chat").is_empty(), "none of this needs a model");

    // Everything else is up to the model, which has the same abilities.
    b.mock.call_tool("paper_show_page", json!({"page": "quotes", "name": "比特币"}));
    assert_eq!(last_reply(&b.say("我想瞧瞧比特币现在啥样").await), "好的，已打开比特币的行情。");
    b.mock.call_tool("paper_data_source", json!({"kind": "weather", "name": "next"}));
    assert_eq!(last_reply(&b.say("把信息源换一个").await), "天气的数据来源已改为挪威气象局 MET。");
    assert_eq!(b.core.config().weather_source, "met-norway");
    b.mock.call_tool("paper_show_page", json!({"page": "weather", "name": "火星"}));
    b.mock.reply("屏幕上没有火星，只有上海和北京。");
    b.say("帮我在屏幕上找找火星").await;
    let asked = b.mock.asked("/api/chat");
    let result = asked.last().unwrap().json()["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(result["content"].as_str().unwrap().contains("现有：上海、北京"), "{result}");
    // It knows what it is and what there is.
    let system = asked[0].json()["messages"][0]["content"].as_str().unwrap().to_string();
    for part in ["当前对话模型：lfm3:latest", "屏幕上的城市：上海、北京", "收藏的电台：中国之声"]
    {
        assert!(system.contains(part), "{part}: {system}");
    }
    // A model may not make it loud out of the blue.
    b.mock.call_tool("paper_volume", json!({"change": "up"}));
    b.mock.reply("今天过得不错。");
    b.say("今天过得怎么样").await;
    let asked = b.mock.asked("/api/chat");
    let result = asked.last().unwrap().json()["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(result["content"].as_str().unwrap().contains("没有要求这样做"), "{result}");
}

#[tokio::test]
async fn a_model_that_says_nothing_is_asked_again() {
    let b = Bench::new(local(json!({}))).await;
    b.mock.reply("[Empty]");
    b.mock.reply("这个我做不到，因为没有合适的工具。");
    let seen = b.say("帮我订一张电影票").await;
    assert_eq!(last_reply(&seen), "这个我做不到，因为没有合适的工具。");
    assert!(!b.mock.spoken().iter().any(|s| s.contains("Empty")));
    b.mock.reply("[Empty]");
    b.mock.reply("");
    let seen = b.say("没有成功").await;
    assert_eq!(last_reply(&seen), "抱歉，对话模型没有给出回答，请换个说法再试一次。");
    // That is no example to learn from, so it is not told as words of the model.
    let turns = b.core.memory.all().unwrap().turns;
    assert_eq!(turns.iter().map(|t| t.done).collect::<Vec<_>>(), [false, true]);
    b.mock.reply("好的。");
    b.say("那算了吧").await;
    let messages = b.mock.asked("/api/chat").last().unwrap().json()["messages"].as_array().unwrap().clone();
    assert_eq!(messages.len(), 4, "{messages:?}");
}

#[tokio::test]
async fn an_own_tool_acts_once_and_its_receipt_is_spoken() {
    let b = Bench::new(local(json!({"tools": ["music", "quotes"]}))).await;
    b.mock.call_tool("paper_music_control", json!({"action": "pause"}));
    let seen = b.say("歌先停停，我接个电话").await;
    assert_eq!(last_reply(&seen), "现在没有播放音乐。");
    let requests = b.mock.asked("/api/chat");
    assert_eq!(requests.len(), 1, "the receipt needs no summary");
    let names: Vec<String> = requests[0].json()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect();
    let expected = ["music_status", "music_control", "music_list", "quote", "quote_history"];
    assert_eq!(names, expected.map(|name| format!("paper_{name}")));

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
    let seen = b.say("想听那首讲下雨的歌").await;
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
    assert_eq!(last_reply(&b.watch().await), "没有听到声音。请按住按键，在提示出现后说话，说完再松开。");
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
    // Whoever interrupts an answer often corrects it, so it is remembered too.
    let turns = b.core.memory.all().unwrap().turns;
    let said: Vec<(&str, &str, bool)> =
        turns.iter().map(|t| (t.transcript.as_str(), t.reply.as_str(), t.done)).collect();
    let cut = "这是一个很长的回答，需要说很久很久才能全部说完…";
    assert_eq!(said, [("讲个故事", cut, false), ("换个话题", "好的，换一个话题。", false)]);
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
    quiet_songs(folder, seconds, &["甲乙 - 清晨", "甲乙 - 傍晚", "丙丁 - 远山"]);
}

fn quiet_songs(folder: &std::path::Path, seconds: usize, names: &[&str]) {
    for name in names {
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

/// What once went wrong while music played: the answer was “正在播放…”, and the
/// old song went on. A model had read such answers as its own words.
#[tokio::test]
async fn another_song_is_played_and_not_only_talked_about() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 200);
    let settings = json!({"music_dir": folder.path(), "music_sources": ["local"], "tools": ["music", "weather"]});
    let b = Bench::in_real_time(local(settings)).await;
    let now = || b.core.player.snapshot();
    b.say("播放本地音乐").await;
    let mut before = now().title;
    // Many ways to say it, none of which needs a model.
    for words in ["换一首歌。", "下一首歌。", "嗯，再换一首", "这首不好听，换一首。", "切换歌曲"]
    {
        let answer = last_reply(&b.say(words).await).to_string();
        let title = now().title;
        assert!(title != before && answer.contains(&title) && now().playing, "{words}: {answer}, {title}");
        before = title;
    }
    assert!(b.mock.asked("/api/chat").is_empty());

    // Other words are for the model. It reads what happened as facts.
    b.mock.call_tool("paper_music_control", json!({"action": "next"}));
    b.say("这个听得我想睡觉，来个不一样的").await;
    assert!(now().title != before);
    assert_eq!(b.mock.asked("steps").len(), 1, "it was asked for steps first, and made none");
    let messages = b.mock.asked("/api/chat")[0].json()["messages"].as_array().unwrap().clone();
    assert_eq!(messages.len(), 2, "no earlier answer is a word of the model: {messages:?}");
    let question = messages[1]["content"].as_str().unwrap();
    assert!(question.contains("“切换歌曲”→正在播放"), "{question}");
    assert!(question.contains("（音乐现在的状态：正在播放"), "{question}");
    assert!(question.contains(&format!("的《{before}》，本地")), "{question}");

    // One that only says so is told to do it, and nobody hears the claim.
    before = now().title;
    b.mock.reply("好的。正在为你播放周杰伦的《晴天》，希望你喜欢。");
    b.mock.call_tool("paper_music_control", json!({"action": "next"}));
    let answer = last_reply(&b.say("像是冬天的风，给我来点有阳光的").await).to_string();
    assert!(now().title != before && answer.contains(&now().title), "{answer}");
    assert!(!b.mock.spoken().iter().any(|said| said.contains("晴天")), "{:?}", b.mock.spoken());
    let last = b.mock.asked("/api/chat").last().unwrap().json()["messages"].as_array().unwrap().clone();
    assert!(last.last().unwrap()["content"].as_str().unwrap().contains("没有调用工具"));

    // If it does not learn, its words are carried out, or it is said that nothing was done.
    let other = if now().title == "远山" { "清晨" } else { "远山" };
    b.mock.reply(&format!("正在播放《{other}》。"));
    b.mock.reply(&format!("正在播放《{other}》。"));
    b.say("放那首讲风景的歌来听听").await;
    assert_eq!((now().title.as_str(), now().playing), (other, true));
    b.mock.reply("好的，已经为你播放。");
    b.mock.reply("已经开始播放了。");
    let answer = last_reply(&b.say("放那首唱大海的").await).to_string();
    assert!(answer.starts_with("抱歉，这次没有操作成功"), "{answer}");
    // Agreeing to an offer is a wish as well.
    b.mock.reply("要不要为你换到别的音源，听点轻快的？");
    b.say("你有什么好主意").await;
    let before = now().title;
    b.mock.reply("好的，已经为你切换了。");
    b.mock.call_tool("paper_music_control", json!({"action": "next"}));
    b.say("好主意").await;
    assert!(now().title != before);
    // A vague wish gets some music, and hears which.
    let before = now().title;
    b.mock.reply("好的，为你播放一首老歌。");
    b.mock.reply("好的，为你播放一首老歌。");
    let answer = last_reply(&b.say("能不能给我放点有年代感的").await).to_string();
    assert!(now().title != before && answer.contains(&now().title), "{answer}");
    // Failures are no examples either.
    let turns = b.core.memory.all().unwrap().turns;
    assert!(turns.iter().all(|turn| turn.done || !turn.reply.contains("没有操作成功")));
}

/// The same with a service, and with a model that listens itself.
#[tokio::test]
async fn no_kind_of_model_can_only_claim_to_play() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 200);
    let music = json!({"music_dir": folder.path(), "music_sources": ["local"], "tools": ["music"]});
    let claim = "好的，正在为你播放周杰伦的《晴天》。";

    let b = Bench::in_real_time(online(music.clone())).await;
    b.say("播放远山").await;
    b.mock.reply_with(json!({"content": claim, "reasoning_content": "随便说一首"}));
    b.mock.call_tool("paper_music_control", json!({"action": "play", "query": "清晨"}));
    assert_eq!(last_reply(&b.say("像是冬天的风，给我来点有阳光的").await), "正在播放甲乙的《清晨》。");
    assert_eq!(b.core.player.snapshot().title, "清晨");
    let requests = b.mock.asked("/v1/chat/completions");
    let messages = requests[1].json()["messages"].as_array().unwrap().clone();
    let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    assert_eq!(messages[2]["content"], claim);
    // What was done is told with the next question, but not as words of the model.
    b.mock.reply("不客气。");
    b.say("谢谢你，这首好多了").await;
    let messages = b.mock.asked("/v1/chat/completions")[2].json()["messages"].as_array().unwrap().clone();
    assert_eq!(messages.len(), 2);
    assert!(messages[1]["content"].as_str().unwrap().contains("→正在播放甲乙的《清晨》"), "{}", messages[1]);

    let mut listening = music;
    listening["voice_mode"] = json!("audio-direct");
    let b = Bench::in_real_time(local(listening)).await;
    let heard = json!({"transcript": "像是冬天的风，给我来点有阳光的", "reply": claim, "tool": null});
    b.mock.reply(&heard.to_string());
    b.mock.call_tool("paper_music_control", json!({"action": "play", "query": "清晨"}));
    assert_eq!(last_reply(&b.say("(unused)").await), "正在播放甲乙的《清晨》。");
    assert_eq!(b.core.player.snapshot().title, "清晨");
}

#[tokio::test]
async fn another_song_can_always_be_had() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 200);
    let settings = json!({"music_dir": folder.path(), "music_sources": ["local"]});
    let b = Bench::in_real_time(local(settings)).await;
    let now = || b.core.player.snapshot();
    b.say("播放甲乙的歌").await;
    assert_eq!((now().place, now().count), (1, 2));
    b.say("换一首歌").await;
    assert_eq!((now().place, now().count), (2, 2));
    b.say("上一首歌").await;
    assert_eq!((now().place, now().count), (1, 2));
    b.say("下一首歌").await;
    // The list is at its end, but the user wants another one.
    b.say("换一首歌").await;
    assert!(now().playing && now().count == 3, "{:?}", now());
    // For somebody who presses a key it is the same.
    b.say("播放甲乙的歌").await;
    for (place, count) in [(2, 2), (1, 3)] {
        b.core.action("", "music_next", false).await.unwrap();
        assert_eq!((now().place, now().count, now().playing), (place, count, true));
    }
    // After a stop as well.
    b.say("关闭音乐").await;
    assert!(b.core.player.is_idle());
    b.say("下一首歌").await;
    assert!(now().playing);
    assert!(b.mock.asked("/api/chat").is_empty());
}

/// A talk that went wrong on the user's device: the model spoke about songs
/// instead of playing them, or offered one, and was corrected in vain.
#[tokio::test]
async fn wishes_end_in_music_and_not_in_words() {
    let folder = tempfile::tempdir().unwrap();
    let names = ["周杰伦 - 晴天", "陈奕迅 - 十年", "Delacey - Dream It Possible", "Vexento - Trippy Love"];
    quiet_songs(folder.path(), 200, &names);
    let settings = json!({"music_dir": folder.path(), "music_sources": ["local"], "tools": ["music"]});
    let b = Bench::in_real_time(local(settings)).await;
    let now = || b.core.player.snapshot();
    let mut before = String::new();
    for words in [
        "放一首音乐。",
        "换一首中文歌。",
        "不是，我说的随便一首歌。",
        "那你从本地音乐里面随便播放一首英文歌",
        // They only mean songs while one plays, and are often misheard.
        "换一个",
        "太难听了",
        "欢歌。",
    ] {
        let answer = last_reply(&b.say(words).await).to_string();
        let title = now().title;
        assert!(title != before && answer.contains(&title) && now().playing, "{words}: {answer}");
        let chinese = title.contains(['晴', '十']);
        assert!(!words.contains("中文") || chinese, "{words}: {title}");
        assert!(!words.contains("英文") || !chinese, "{words}: {title}");
        before = title;
    }
    assert!(b.mock.asked("/api/chat").is_empty() && b.mock.asked("steps").is_empty(), "none of this needs a model");

    // Whatever else is said, the model only writes down what is to be done.
    b.mock.steps(json!([{"do": "play", "song": "十年", "artist": "陈奕迅"}]));
    assert_eq!(last_reply(&b.say("还是要刚才那个陈奕迅的吧").await), "正在播放陈奕迅的《十年》。");
    let asked = b.mock.asked("steps")[0].json()["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(
        asked.contains("用户：欢歌。\n回答：正在播放") && asked.ends_with("用户现在说：还是要刚才那个陈奕迅的吧"),
        "{asked}"
    );
    // Of several it plays the first one there is.
    b.mock.steps(
        json!([{"do": "play", "song": "没有的歌"}, {"do": "play", "song": "晴天"}, {"do": "play", "song": "十年"}]),
    );
    assert_eq!(last_reply(&b.say("就放你说的那几首里面的").await), "正在播放周杰伦的《晴天》。");
    b.mock.steps(json!([{"do": "play", "song": "没有的歌", "artist": "某人"}]));
    assert_eq!(last_reply(&b.say("那放另外那首没有的歌").await), "没有找到“某人 没有的歌”。");
    b.mock.steps(json!([{"do": "volume", "to": 20}, {"do": "next"}]));
    let answer = last_reply(&b.say("把声音调到二十，然后再换别的歌").await).to_string();
    assert!(answer.starts_with("音量 20%。正在播放") && now().title != "晴天", "{answer}");
    b.say("别放了，我要睡觉了").await;
    assert!(b.core.player.is_idle());

    // For a mood it picks from the songs there are.
    b.mock.aside("choice", "2");
    b.say("放点适合睡觉的音乐").await;
    let asked = b.mock.asked("choice")[0].json()["messages"][1]["content"].as_str().unwrap().to_string();
    let second = asked.lines().find(|line| line.starts_with("2. ")).unwrap();
    assert!(second.ends_with(&now().title) && asked.ends_with("要求：适合睡觉的"), "{asked}: {}", now().title);
    // If nothing fits there is still some music, and the user hears why.
    b.mock.aside("choice", "0");
    let answer = last_reply(&b.say("放点适合跳舞的音乐").await).to_string();
    assert!(answer.starts_with("没有找到“适合跳舞的”的歌曲，先播放别的。正在播放") && now().playing, "{answer}");

    // What is no wish for music is answered as ever.
    b.mock.reply("它的歌词写得很真挚。");
    assert_eq!(last_reply(&b.say("我觉得它的歌词写得真好").await), "它的歌词写得很真挚。");
}

/// A model that uses the tools itself does not have to know about kinds.
#[tokio::test]
async fn a_mood_is_no_name_to_search_for() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 200);
    let settings = json!({"music_dir": folder.path(), "music_sources": ["local"], "tools": ["music"]});
    let b = Bench::in_real_time(local(settings)).await;
    let now = || b.core.player.snapshot();
    b.say("播放远山").await;
    b.mock.aside("choice", "1");
    b.mock.call_tool("paper_music_control", json!({"action": "play", "query": "欢快点的音乐"}));
    let answer = last_reply(&b.say("怎么都这么闷，给我整个欢快点的").await).to_string();
    assert!(now().title != "远山" && answer.contains(&now().title), "{answer}");
    // To look at the song is not to change it.
    b.mock.call_tool("paper_music_status", json!({}));
    b.mock.reply("好的，已经换成了一首新歌。");
    b.mock.call_tool("paper_music_control", json!({"action": "play", "query": "远山"}));
    let answer = last_reply(&b.say("它放得够久了，给我来点新鲜的").await).to_string();
    assert_eq!((now().title.as_str(), answer.as_str()), ("远山", "正在播放丙丁的《远山》。"));
    let asked = b.mock.asked("/api/chat");
    let status = asked[asked.len() - 2].json()["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(
        status["content"].as_str().unwrap().contains("\"playing\":true"),
        "it only rests while they talk: {status}"
    );
}

/// A station that sends silence for as long as anybody listens.
async fn station() -> String {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/live", server.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut listener, _)) = server.accept().await {
            tokio::spawn(async move {
                let _ = listener.read(&mut [0; 4096]).await;
                let mut head =
                    Vec::from(*b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\n\r\nRIFF\xff\xff\xff\x7fWAVEfmt ");
                head.extend(b"\x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\xdb\xff\xff\x7f");
                let mut sent = listener.write_all(&head).await;
                while sent.is_ok() {
                    sent = listener.write_all(&[128; 8000]).await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
        }
    });
    address
}

#[tokio::test]
async fn stations_are_changed_like_songs() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 200);
    let stations = json!([{"name": "甲台", "url": station().await}, {"name": "乙台", "url": station().await}]);
    let settings =
        json!({"music_dir": folder.path(), "music_sources": ["local", "radio"], "stations": stations, "tools": []});
    let b = Bench::in_real_time(local(settings)).await;
    b.say("播放音乐").await;
    assert_eq!(b.core.player.snapshot().source, Some("local"));
    for (words, title) in
        [("换个台", "甲台"), ("换个台吧。", "乙台"), ("下一个电台", "甲台"), ("上一个台", "乙台"), ("下一首", "甲台")]
    {
        let answer = last_reply(&b.say(words).await).to_string();
        let now = b.core.player.snapshot();
        assert_eq!((now.title.as_str(), now.playing, now.source), (title, true, Some("radio")), "{words}: {answer}");
    }
    assert!(b.mock.asked("/api/chat").is_empty());
}

#[tokio::test]
async fn other_talk_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 200);
    let settings = json!({"music_dir": folder.path(), "music_sources": ["local"], "tools": ["music"]});
    let b = Bench::in_real_time(local(settings)).await;
    b.say("播放远山").await;
    let talk = [
        ("背一首古诗吧", "床前明月光，疑是地上霜。"),
        // The next ones are poems too.
        ("再来一首", "白日依山尽，黄河入海流。"),
        ("再来一首", "春眠不觉晓，处处闻啼鸟。"),
        ("继续", "夜来风雨声，花落知多少。"),
        ("你会什么", "我会为你播放音乐、切换歌曲，也会帮你打开页面。"),
        ("推荐一本书", "推荐刘慈欣的《三体》，看看吧。"),
        ("好的", "祝你阅读愉快。"),
        ("讲个笑话", "收音机正在播放《晴天》，外面却下雨了。"),
    ];
    for (words, answer) in talk {
        b.mock.reply(answer);
        assert_eq!(last_reply(&b.say(words).await), answer, "{words}");
    }
    assert_eq!(b.mock.asked("/api/chat").len(), talk.len(), "nobody was asked twice");
    // Nor can a model take it for a song.
    b.mock.call_tool("paper_music_control", json!({"action": "next"}));
    b.mock.reply("小明问爸爸：为什么天这么黑？");
    b.say("再来一个").await;
    let now = b.core.player.snapshot();
    assert_eq!((now.title.as_str(), now.playing), ("远山", true));
    // The song is only mentioned to the model if it may matter.
    let told = |text: &str| {
        let asked = b.mock.asked("/api/chat");
        let last = |r: &common::Asked| r.json()["messages"].as_array().unwrap().last().unwrap()["content"].to_string();
        let question = asked.iter().map(last).find(|question| question.contains(text)).unwrap();
        question.contains("音乐现在的状态")
    };
    assert!(!told("推荐一本书") && !told("讲个笑话") && !told("再来一首"));
    b.mock.reply("它是丙丁唱的。");
    b.say("你知道这首歌是谁唱的吗").await;
    assert!(told("你知道这首歌是谁唱的吗"));
    // Whoever has to think again does not say the same twice.
    b.mock.reply("心情不好的时候别硬扛着。正在为你播放周杰伦的《晴天》。");
    b.mock.reply("心情不好的时候别硬扛着。想说说是什么事情吗？");
    b.say("今天心情不太好").await;
    let spoken = b.mock.spoken();
    assert_eq!(spoken.iter().filter(|said| said.contains("别硬扛着")).count(), 1, "{spoken:?}");
    assert_eq!(spoken.last().unwrap(), "想说说是什么事情吗？");
    // What nobody can do is not done to the music instead.
    b.mock.reply("好的，已经为你把灯关掉了。");
    b.mock.reply("已经关掉了。");
    let answer = last_reply(&b.say("把灯关掉").await).to_string();
    assert!(answer.starts_with("抱歉，这次没有操作成功") && b.core.player.snapshot().playing, "{answer}");
    // Songs are changed as ever.
    b.say("换一首歌").await;
    assert_ne!(b.core.player.snapshot().title, "远山");
}

#[tokio::test]
async fn a_model_does_not_make_up_the_weather() {
    let b = Bench::new(local(json!({"tools": ["music", "weather"]}))).await;
    let none = "抱歉，无法连接天气服务，请检查网络。";
    assert_eq!(last_reply(&b.say("今天天气怎么样").await), none);
    assert_eq!(last_reply(&b.say("那明天呢？").await), none, "the same question for another day");
    assert_eq!(last_reply(&b.say("后天呢").await), none, "and for one more");
    assert!(b.mock.asked("/api/chat").is_empty());
    b.mock.reply("明天上海晴，气温 3 到 10 度，适合洗车。");
    b.mock.call_tool("paper_weather", json!({}));
    b.mock.reply("现在查不到天气，没法判断。");
    let seen = b.say("那适合洗车不").await;
    assert_eq!(last_reply(&seen), "现在查不到天气，没法判断。");
    assert!(!b.mock.spoken().iter().any(|said| said.contains("10 度")));
    // Talk about other things is left alone.
    b.mock.reply("从前有个晴朗的早晨，气温很低。他正在播放一首老歌。");
    assert!(last_reply(&b.say("给我讲个很短的故事吧，要温馨一点的").await).contains("老歌"));
}

#[tokio::test]
async fn an_offered_song_is_played_on_a_yes() {
    let folder = tempfile::tempdir().unwrap();
    songs(folder.path(), 200);
    let settings = json!({"music_dir": folder.path(), "music_sources": ["local"], "tools": ["music"]});
    let b = Bench::in_real_time(local(settings)).await;
    b.mock.reply("推荐丙丁的《远山》，要播放吗？");
    b.say("你能给我推荐一首歌吗").await;
    assert!(b.core.player.is_idle());
    assert_eq!(last_reply(&b.say("好的").await), "正在播放丙丁的《远山》。");
    assert_eq!(b.core.player.snapshot().title, "远山");
    // A mere recommendation is enough, also while something else plays.
    b.mock.reply("推荐甲乙的《清晨》，旋律轻快，很适合开车。");
    b.say("你给我推荐一首适合开车听的吧，先别放").await;
    assert_eq!(b.core.player.snapshot().title, "远山");
    assert_eq!(last_reply(&b.say("好的，放吧").await), "正在播放甲乙的《清晨》。");
    // Without a name the model knows which one is meant.
    b.mock.reply("那就换个口味。你想听安静的，还是热闹的歌？");
    b.say("你有什么建议").await;
    b.mock.call_tool("paper_music_control", json!({"action": "play", "query": "傍晚"}));
    assert_eq!(last_reply(&b.say("第一种吧").await), "正在播放甲乙的《傍晚》。");
    // One that nobody has is no reason to go on with the present song.
    b.mock.reply("推荐戊己的《大海》。");
    b.say("再给我推荐一首吧，先别放").await;
    b.mock.call_tool("paper_music_control", json!({"action": "play", "query": "远山"}));
    assert_eq!(last_reply(&b.say("好的，放吧").await), "正在播放丙丁的《远山》。");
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
