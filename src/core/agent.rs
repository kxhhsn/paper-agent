//! From a recognised sentence to an answer.
//!
//! Plain commands are carried out at once. Everything else goes to the
//! conversation model, which may look things up in several steps before it
//! answers. A call that may have changed something is never repeated.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use log::{debug, info};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use super::tools::{Outcome, PREFIX};
use super::{Core, music};
use crate::ai::stream::Sentences;
use crate::ai::{Choice, Message, chat_context, parse_choice};
use crate::config::{Config, Role};
use crate::intents::{self, MusicAction, TimeAsk, remove_opening_echo};
use crate::memory::{Context, Turn};
use crate::prompts;
use crate::queries::{self, Query};
use crate::render::scene::Clock;
use crate::util::{Res, chars};
use crate::weather::speak_number;

/// Steps a model may take before it has to answer.
const ROUNDS: usize = 4;
/// Calls it may ask for in one step.
const CALLS: usize = 6;
const LOOKING: &str = "正在查询…";
const NO_SUMMARY: &str = "已经查到结果，但对话模型没能整理成回答，请再问一次。";
const SPEECHLESS: &str = "抱歉，对话模型没有给出回答，请换个说法再试一次。";
const NOT_DONE: &str = "抱歉，这次没有操作成功，可能是没有相应的工具。请换个说法再试一次。";
const NOT_PLAYED: &str = "抱歉，这次没有操作成功。请直接说“下一首”，或者“播放”加歌名。";
const NOT_FOUND_OUT: &str = "抱歉，这次没有查到数据。请说得完整一些，例如“上海明天天气怎么样”。";
/// These are not remembered: nothing can be learned from having no answer.
pub(super) const FAILURES: [&str; 5] = [SPEECHLESS, NO_SUMMARY, NOT_DONE, NOT_PLAYED, NOT_FOUND_OUT];
/// Characters of a remark that may continue the last conversation.
const SHORT: usize = 14;
/// Functions whose answer is a sentence for the user, unless it is data.
const RECEIPTS: [&str; 5] = ["music_control", "show_page", "volume", "music_place", "data_source"];
/// Functions that only look something up.
const LOOKUPS: [&str; 6] = ["music_status", "music_list", "weather", "quote", "quote_history", "memory_find"];

/// One request with everything needed to answer it.
#[derive(Clone)]
pub struct Request {
    pub config: Arc<Config>,
    pub text: String,
    pub context: Context,
    pub epoch: u64,
}

/// Receives an answer sentence by sentence.
pub type Voice = mpsc::Sender<String>;

/// An answer, and how it came about.
pub struct Answer {
    pub text: String,
    /// It was sent sentence by sentence already.
    pub said: bool,
    /// The program did something or looked it up. Otherwise these are only the
    /// words of a model.
    pub done: bool,
}

impl Answer {
    /// What the program did or found out.
    pub fn report(text: impl Into<String>) -> Self {
        Self { text: text.into(), said: false, done: true }
    }

    pub fn words(text: impl Into<String>) -> Self {
        Self { text: text.into(), said: false, done: false }
    }
}

/// What tools have achieved for a request. A model may claim no more than that.
#[derive(Clone, Copy, Default)]
struct Achieved {
    /// Something was changed, for example the song.
    changed: bool,
    /// Something was looked up.
    found: bool,
}

impl Achieved {
    /// Nobody knows what the tools of others do, so they count as both.
    fn note(&mut self, called: &[Called]) {
        for call in called.iter().filter(|call| call.output.is_ok()) {
            let name = call.name.strip_prefix(PREFIX).unwrap_or("");
            self.changed |= !LOOKUPS.contains(&name);
            self.found |= !RECEIPTS.contains(&name);
        }
    }

    fn anything(self) -> bool {
        self.changed || self.found
    }
}

/// What a model has written.
struct Written {
    message: Message,
    /// Some of it was said already.
    said: bool,
    /// Says that something was done or looked up, although it was not. It was
    /// not said, and neither was what followed.
    claim: Option<String>,
}

/// A call of a tool and what came of it.
struct Called {
    id: String,
    name: String,
    arguments: Map<String, Value>,
    output: Result<String, String>,
}

impl Core {
    /// Open pages and move around by voice.
    async fn screen_command(&self, text: &str) -> Option<String> {
        let (actions, reply) = intents::screen_command(text)?;
        let view = self.state.lock().here();
        for action in actions {
            if let Err(e) = self.action(&view, action, true).await {
                return Some(e.to_string());
            }
        }
        Some(reply)
    }

    /// Commands and questions that need no model. With `model` there is one
    /// that may understand a wish for music better than the search does.
    async fn explicit(&self, r: &Request, model: bool) -> Option<String> {
        let text = &r.text;
        if let Some(reply) = self.music_by_words(r, model).await {
            return Some(reply);
        }
        if let Some(reply) = self.answer_weather(text).await {
            return Some(reply);
        }
        if let Some(query) = self.queries.triggered(text) {
            return Some(self.answer_endpoint(r, &query).await);
        }
        self.answer_quote(text).await
    }

    /// Wishes for music whose words leave no doubt.
    async fn music_by_words(&self, r: &Request, model: bool) -> Option<String> {
        let text = &r.text;
        let active = !self.player.is_idle();
        let last = self.last_answer();
        let about_music =
            last.is_none_or(|(question, answer)| intents::continues_music(text, &question, &answer, active));
        let named = if about_music { intents::music_command(text) } else { None };
        let short = || (about_music && active).then(|| intents::short_command(text)).flatten();
        let command = named.or_else(|| short().map(|action| (action, String::new())));
        if about_music
            && command.as_ref().is_none_or(|(action, _)| *action == MusicAction::Play)
            && let Some(wish) = intents::open_wish(text)
        {
            return Some(self.grant(&r.config, &wish).await.unwrap_or_else(|e| e.to_string()));
        }
        let (action, query, source) = match intents::sourced_music_command(text) {
            Some((source, query)) => (MusicAction::Play, query, source),
            None => command.map(|(action, query)| (action, query, "auto"))?,
        };
        if action == MusicAction::Play && intents::is_mood(&query) {
            return Some(self.play_kind(&r.config, &query, source).await.unwrap_or_else(|e| e.to_string()));
        }
        match self.control_music(action, &query, source).await {
            Ok(Outcome::Nothing(_)) if model && source == "auto" => None,
            Ok(Outcome::Done(text) | Outcome::Nothing(text)) => Some(text),
            Err(e) => Some(e.to_string()),
        }
    }

    /// Whether a sentence may be a wish for music that only a model can turn
    /// into steps for the player.
    fn may_steer(&self, r: &Request) -> bool {
        let (config, text) = (&r.config, r.text.as_str());
        let allowed = config.allows("music") && !config.tools_off.iter().any(|name| name == "music_control");
        // Beside the audio model no second one should have to be loaded.
        let alone =
            !config.online_chat() && config.voice_mode == "audio-direct" && config.audio_source(Role::Asr) == "local";
        let asks = [intents::asks_about_music, intents::asks_for_words, intents::asks_for_abilities];
        if !allowed || alone || self.continues_words(text) || asks.iter().any(|asks| asks(text)) {
            return false;
        }
        if intents::may_be_a_command(text) {
            return true;
        }
        // “用QQ音乐呀”, “第一个” and “不是这个” continue what was said about a song.
        let last = self.last_answer().map(|(_, answer)| answer).unwrap_or_default();
        let offered = intents::offers_music(&last);
        let about_a_song = offered || last.contains('《') || intents::claims_music(&last);
        chars(text) <= SHORT
            && (offered || !intents::is_small_talk(text))
            && (about_a_song || !self.player.is_idle() && !intents::is_question(text))
    }

    /// Decide who answers. `choice` is a tool an audio model picked while it
    /// was listening, `heard` an answer it already gave.
    pub async fn respond(
        &self, r: &Request, tools: Vec<Value>, choice: Option<Choice>, heard: Option<String>, voice: Voice,
    ) -> Res<Answer> {
        if let Some(reply) = self.screen_command(&r.text).await {
            return Ok(Answer::report(reply));
        }
        if let Some(reply) = self.device_wish(&r.text).await {
            return Ok(Answer::report(reply));
        }
        if let Some(reply) = self.music_follow_up(&r.text).await {
            return Ok(Answer::report(reply));
        }
        let tools = if self.ai.refuses_tools(&r.config) { Vec::new() } else { tools };
        let musical = tools.iter().any(|t| t["function"]["name"] == format!("{PREFIX}music_control").as_str());
        let accepted = self.offered_song(&r.text);
        if let Some(song) = &accepted {
            match self.control_music(MusicAction::Play, song, "auto").await {
                // The model has to think of another one.
                Ok(Outcome::Nothing(_)) if musical => {}
                Ok(Outcome::Done(reply) | Outcome::Nothing(reply)) => return Ok(Answer::report(reply)),
                Err(e) => return Ok(Answer::report(e.to_string())),
            }
        }
        if let Some(ask) = intents::time_ask(&r.text) {
            return Ok(Answer::report(spoken_time(ask, Clock::now())));
        }
        if intents::is_remember_request(&r.text) {
            return Ok(Answer::report(self.remember(&r.text, r.epoch).await));
        }
        if accepted.is_none()
            && let Some(reply) = self.explicit(r, musical).await
        {
            return Ok(Answer::report(reply));
        }
        if self.may_steer(r)
            && let Some(reply) = self.steer_music(r).await
        {
            return Ok(Answer::report(reply));
        }
        if let Some(choice) = choice {
            return self.follow_choice(r, &tools, choice, voice).await;
        }
        match heard {
            Some(reply) if tools.is_empty() || !self.is_made_up(r, &reply, Achieved::default()) => {
                Ok(Answer::words(reply))
            }
            _ => self.answer(r, &tools, voice).await,
        }
    }

    /// Ask the conversation model, which may use `tools` first.
    async fn answer(&self, r: &Request, tools: &[Value], voice: Voice) -> Res<Answer> {
        // The local audio model answers itself when it also did the listening,
        // so that no second model has to be loaded.
        let audio_model = !r.config.online_chat()
            && tools.is_empty()
            && r.config.voice_mode == "audio-direct"
            && r.config.audio_source(Role::Asr) == "local";
        if audio_model {
            let situation = self.situation(&r.config, &r.context, Some(&r.text));
            let reply = self.ai.local_audio_answer(&r.config, &r.text, &r.context, &situation, None).await;
            return reply.map(Answer::words);
        }
        let messages = self.messages(r, !tools.is_empty());
        self.discuss(r, tools, messages, HashSet::new(), voice, Achieved::default()).await
    }

    fn messages(&self, r: &Request, tools: bool) -> Vec<Value> {
        let mut prompt = r.config.system_prompt.clone();
        prompt = format!("{prompt}\n{}", self.about(&r.config));
        if tools {
            prompt = format!("{prompt}\n{}", prompts::TOOLS);
        }
        let mut messages = chat_context(&prompt, &r.context);
        let situation = self.situation(&r.config, &r.context, Some(&r.text));
        messages.push(json!({"role": "user", "content": format!("{situation}\n{}", r.text)}));
        messages
    }

    /// What a model cannot know about this moment. It would bring up the song
    /// in any answer, so it is only told of it when that may matter.
    pub(super) fn situation(&self, config: &Config, context: &Context, text: Option<&str>) -> String {
        let after_music = context.turns.last().is_some_and(|turn| turn.is_report() && turn.reply.contains('《'));
        let matters = |text: &str| {
            !self.continues_words(text) && (intents::may_mean_music(text) || after_music && chars(text) <= SHORT)
        };
        let music = if config.allows("music") && text.is_none_or(matters) {
            music::music_state(&self.player.snapshot())
        } else {
            String::new()
        };
        prompts::situation(&context.turns, &music)
    }

    /// Let the model look things up until it has an answer. `achieved` is what
    /// was done or found already.
    async fn discuss(
        &self, r: &Request, tools: &[Value], mut messages: Vec<Value>, mut done: HashSet<String>, voice: Voice,
        mut achieved: Achieved,
    ) -> Res<Answer> {
        let (mut reminded, mut doubted) = (false, false);
        // What was heard already, also before the model had to think again.
        let mut heard = Vec::new();
        for round in 0..=ROUNDS {
            // In the last round there is nothing left to do but to answer.
            let offered = if round < ROUNDS { tools } else { &[] };
            let Written { message, said, claim } =
                match self.write(r, &messages, offered, achieved, &voice, &mut heard).await {
                    Ok(written) => written,
                    Err(_) if round > 0 => return Ok(Answer::words(NO_SUMMARY)),
                    Err(e) => return Err(e),
                };
            if message.calls.is_empty() {
                if let Some(claim) = claim {
                    if doubted || offered.is_empty() {
                        return Ok(self.make_true(r, &claim).await);
                    }
                    info!("对话模型没有调用工具就声称已经完成，要求它重新处理。");
                    debug!("没有播报的话：{claim}");
                    doubted = true;
                    messages.push(json!({"role": "assistant", "content": message.content}));
                    messages.push(json!({"role": "user", "content": prompts::NOT_DONE}));
                    continue;
                }
                let Some(whole) = message.reply(&r.text) else {
                    // Some models fall silent when they do not know how to do
                    // something. Most of them find words when asked again.
                    if !std::mem::replace(&mut reminded, true) {
                        info!("对话模型没有返回内容，再问一次。");
                        messages.push(json!({"role": "user", "content": prompts::SPEAK}));
                        continue;
                    }
                    return Ok(Answer::words(if achieved.anything() { NO_SUMMARY } else { SPEECHLESS }));
                };
                return Ok(Answer { text: whole, said, done: achieved.anything() });
            }
            self.set_reply(LOOKING);
            let called = self.use_tools(r, tools, &message.calls, round, &mut done).await;
            achieved.note(&called);
            if let Some(receipt) = receipt(&called) {
                return Ok(Answer::report(receipt));
            }
            append(&mut messages, r.config.online_chat(), &message.content, &message.reasoning, &called);
        }
        Ok(Answer::words(NO_SUMMARY))
    }

    /// Ask the model and say its sentences while it still writes, up to one
    /// that claims more than was achieved.
    async fn write(
        &self, r: &Request, messages: &[Value], tools: &[Value], achieved: Achieved, voice: &Voice,
        heard: &mut Vec<String>,
    ) -> Res<Written> {
        let (sender, mut parts) = mpsc::channel(64);
        let asked = Instant::now();
        let writing = self.ai.chat_stream(&r.config, messages, tools, sender);
        let mut cutter = Sentences::default();
        let (mut claim, mut first) = (None, None);
        let before = heard.len();
        let speaking = async {
            while let Some(part) = parts.recv().await {
                first.get_or_insert_with(|| asked.elapsed().as_secs_f64());
                for sentence in cutter.push(&part) {
                    if claim.is_none() && self.is_made_up(r, &sentence, achieved) {
                        claim = Some(sentence);
                    } else if claim.is_none() {
                        say(voice, &r.text, sentence, heard, before).await;
                    }
                }
            }
        };
        let (message, ()) = tokio::join!(writing, speaking);
        if let Some(first) = first {
            info!("对话模型 {first:.2} 秒后开始回答，{:.2} 秒写完", asked.elapsed().as_secs_f64());
        }
        let message = message?;
        if message.reply(&r.text).is_some() {
            for sentence in cutter.finish() {
                if claim.is_none() && self.is_made_up(r, &sentence, achieved) {
                    claim = Some(sentence);
                } else if claim.is_none() {
                    say(voice, &r.text, sentence, heard, before).await;
                }
            }
        }
        if !message.calls.is_empty() {
            info!("对话模型用 {:.2} 秒选了 {} 个工具", asked.elapsed().as_secs_f64(), message.calls.len());
        }
        Ok(Written { message, said: !heard.is_empty(), claim })
    }

    /// Whether a model says that it did or knows something, which it cannot
    /// without a tool.
    fn is_made_up(&self, r: &Request, sentence: &str, achieved: Achieved) -> bool {
        !achieved.changed && self.claims_to_act(r, sentence) || !achieved.found && invents_data(r, sentence)
    }

    fn claims_to_act(&self, r: &Request, sentence: &str) -> bool {
        if !intents::claims_action(sentence) && !intents::claims_music(sentence) {
            return false;
        }
        let only_asks = [
            intents::asks_about_music,
            intents::asks_about_before,
            intents::asks_for_words,
            intents::asks_for_abilities,
        ];
        if only_asks.iter().any(|asks| asks(&r.text)) {
            return false;
        }
        let wants = |action| intents::music_action_supported(action, &r.text);
        // It may read from the question what plays now. That is no answer to
        // somebody who wants another song.
        let playing = self.player.snapshot();
        let present = !playing.title.is_empty() && !playing.paused && sentence.contains(&playing.title);
        if present && !wants(MusicAction::Next) && !wants(MusicAction::Previous) {
            return false;
        }
        let other = |name: &&str| intents::device_action_supported(name, &r.text);
        // Even if nobody asked for it in known words, no such song plays.
        MusicAction::ALL.into_iter().any(wants)
            || ["volume", "music_place", "data_source"].iter().any(other)
            // “好啊” after an offer
            || goes_on(r, |_| true)
            || !present && intents::named_song(sentence).is_some()
    }

    /// The model keeps saying that it did something. Do what it says as far as
    /// that is clear, or admit that nothing was done.
    async fn make_true(&self, r: &Request, claim: &str) -> Answer {
        if !intents::claims_action(claim) && !intents::claims_music(claim) {
            return Answer::words(NOT_FOUND_OUT);
        }
        // “把灯关掉” must not stop the music.
        if !intents::mentions_music(&r.text) && !intents::mentions_music(claim) {
            return Answer::words(NOT_DONE);
        }
        let allowed = r.config.allows("music") && !r.config.tools_off.iter().any(|name| name == "music_control");
        let wants = |action: &MusicAction| intents::music_action_supported(*action, &r.text);
        let song = intents::named_song(claim).filter(|_| wants(&MusicAction::Play));
        let other =
            [MusicAction::Next, MusicAction::Previous, MusicAction::Pause, MusicAction::Resume, MusicAction::Stop];
        let done = match (song, other.iter().find(|action| wants(action))) {
            _ if !allowed || intents::refuses(&r.text) => return Answer::words(NOT_PLAYED),
            (Some(song), _) => self.control_music(MusicAction::Play, &song, "auto").await,
            (None, Some(action)) => self.control_music(*action, "", "auto").await,
            // Any music is better than none, unless a certain song was meant.
            (None, None) if wants(&MusicAction::Play) && !intents::means_one(&r.text) => {
                let view = self.state.lock().here();
                self.surprise("auto", &view).await.map(Outcome::Done)
            }
            (None, None) => return Answer::words(NOT_PLAYED),
        };
        Answer::report(match done {
            Ok(Outcome::Done(text) | Outcome::Nothing(text)) => text,
            Err(e) => e.to_string(),
        })
    }

    async fn use_tools(
        &self, r: &Request, tools: &[Value], calls: &[Value], round: usize, done: &mut HashSet<String>,
    ) -> Vec<Called> {
        let looking = Instant::now();
        let mut called = Vec::new();
        for (i, call) in calls.iter().take(CALLS).enumerate() {
            let id = call["id"].as_str().filter(|id| !id.is_empty());
            let id = id.map_or_else(|| format!("call_{round}_{i}"), String::from);
            called.push(match parse_choice(&call["function"]) {
                Some(choice) => self.use_tool(r, tools, choice, id, done).await,
                None => Called {
                    id,
                    name: call["function"]["name"].as_str().unwrap_or("unknown").to_string(),
                    arguments: Map::new(),
                    output: Err("参数不是有效的 JSON".into()),
                },
            });
        }
        info!("工具用时 {:.2} 秒", looking.elapsed().as_secs_f64());
        called
    }

    /// Carry out the choice of an audio model and put its result into words.
    async fn follow_choice(&self, r: &Request, tools: &[Value], choice: Choice, voice: Voice) -> Res<Answer> {
        self.set_reply(LOOKING);
        let mut done = HashSet::new();
        let reasoning = choice.reasoning.clone();
        let called = [self.use_tool(r, tools, choice, "call_heard".into(), &mut done).await];
        if let Some(receipt) = receipt(&called) {
            return Ok(Answer::report(receipt));
        }
        let config = &r.config;
        if !config.online_chat() && config.voice_mode == "audio-direct" && config.audio_source(Role::Asr) == "local" {
            let output = match &called[0].output {
                Ok(output) => output.clone(),
                Err(reason) => return Ok(Answer::report(format!("抱歉，没有成功：{reason}"))),
            };
            let situation = self.situation(config, &r.context, Some(&r.text));
            let reply = self.ai.local_audio_answer(config, &r.text, &r.context, &situation, Some(&output)).await;
            return Ok(reply.map_or_else(|_| Answer::words(NO_SUMMARY), Answer::report));
        }
        let mut messages = self.messages(r, true);
        append(&mut messages, config.online_chat(), "", &reasoning, &called);
        let mut achieved = Achieved::default();
        achieved.note(&called);
        self.discuss(r, tools, messages, done, voice, achieved).await
    }

    async fn use_tool(
        &self, r: &Request, tools: &[Value], choice: Choice, id: String, done: &mut HashSet<String>,
    ) -> Called {
        let Choice { name, arguments, .. } = choice;
        let known = tools.iter().any(|t| t["function"]["name"] == name.as_str());
        let own = name.starts_with(PREFIX);
        // The same call twice is a model going in circles. For one that
        // changes something it would also do it twice.
        let again = !done.insert(format!("{name} {}", json!(arguments)));
        let output = if !known {
            Err("没有这个工具".to_string())
        } else if again {
            Err("这一步已经做过了，请直接根据前面的结果回答".to_string())
        } else {
            let result = if own {
                self.invoke(tools, &name, &arguments, &r.text).await
            } else {
                self.mcp.invoke(tools, &name, &arguments).await
            };
            self.tool_log.note(&name, result.is_ok());
            result.map_err(|e| e.to_string())
        };
        Called { id, name, arguments, output }
    }

    /// Ask one of the user's own addresses and say what it answered.
    pub(super) async fn answer_endpoint(&self, r: &Request, query: &Query) -> String {
        match query.ask(&self.http, &r.text, &Map::new()).await {
            Ok(queries::Answer::Sentence(text)) => text,
            Ok(queries::Answer::Data(data)) => {
                let mut messages = chat_context(&r.config.system_prompt, &Context::default());
                let question = format!("{}\n{}\n{}：\n{data}", prompts::now(), r.text, prompts::RESULT);
                messages.push(json!({"role": "user", "content": question}));
                let reply = self.ai.chat(&r.config, &messages, &[]).await.ok().and_then(|m| m.reply(&r.text));
                reply.unwrap_or_else(|| NO_SUMMARY.into())
            }
            Err(e) => e.to_string(),
        }
    }
}

/// Whether a short remark continues a conversation of this kind.
fn goes_on(r: &Request, kind: impl Fn(&Turn) -> bool) -> bool {
    chars(&r.text) <= SHORT && r.context.turns.last().is_some_and(kind)
}

/// Whether a model tells weather or prices that somebody has asked for.
fn invents_data(r: &Request, sentence: &str) -> bool {
    let about_data = |turn: &Turn| intents::wants_data(&turn.transcript) || intents::wants_data(&turn.reply);
    intents::claims_data(sentence) && (intents::wants_data(&r.text) || goes_on(r, about_data))
}

/// This device's own report of a change is the truth about it. A model could
/// only make it worse.
fn receipt(called: &[Called]) -> Option<String> {
    let own = |c: &Called| {
        (c.name.strip_prefix(PREFIX).is_some_and(|name| RECEIPTS.contains(&name)))
            .then_some(c.output.as_ref().ok())?
            .and_then(|text| serde_json::from_str::<String>(text).ok())
    };
    called.iter().map(own).collect::<Option<Vec<String>>>().filter(|all| !all.is_empty()).map(|all| all.join(""))
}

/// Add a step of the model and its results to the conversation.
fn append(messages: &mut Vec<Value>, online: bool, content: &str, reasoning: &str, called: &[Called]) {
    let calls: Vec<Value> = called
        .iter()
        .map(|c| {
            if online {
                json!({"id": c.id, "type": "function",
                    "function": {"name": c.name, "arguments": json!(c.arguments).to_string()}})
            } else {
                json!({"function": {"name": c.name, "arguments": c.arguments}})
            }
        })
        .collect();
    let mut step = json!({"role": "assistant", "content": content, "tool_calls": calls});
    if online && !reasoning.is_empty() {
        step["reasoning_content"] = json!(reasoning);
    }
    messages.push(step);
    for c in called {
        let content = match &c.output {
            Ok(output) => output.clone(),
            Err(reason) => json!({"error": reason}).to_string(),
        };
        messages.push(if online {
            json!({"role": "tool", "tool_call_id": c.id, "content": content})
        } else {
            json!({"role": "tool", "tool_name": c.name, "content": content})
        });
    }
}

fn spoken_time(ask: TimeAsk, clock: Clock) -> String {
    let n = |n: i8| speak_number(n as f64);
    let weekday = clock.weekday_name();
    match ask {
        TimeAsk::Time => {
            let part = match clock.hour {
                0..5 => "凌晨",
                5..11 => "上午",
                11..13 => "中午",
                13..18 => "下午",
                _ => "晚上",
            };
            let hour = if clock.hour > 12 { clock.hour - 12 } else { clock.hour };
            let hour = if hour == 2 { "两".to_string() } else { n(hour) };
            let minute = match clock.minute {
                0 => "整".to_string(),
                30 => "半".to_string(),
                m @ 1..10 => format!("零{}分", n(m)),
                m => format!("{}分", n(m)),
            };
            format!("现在是{part}{hour}点{minute}。")
        }
        TimeAsk::Date => format!("今天是{}月{}日，星期{weekday}。", n(clock.month), n(clock.day)),
        TimeAsk::Weekday => format!("今天是星期{weekday}，{}月{}日。", n(clock.month), n(clock.day)),
    }
}

/// Pass on a sentence unless it only repeats the question or the last one, or
/// one of those `before` the model began anew.
async fn say(voice: &Voice, question: &str, sentence: String, said: &mut Vec<String>, before: usize) {
    let sentence = if said.is_empty() {
        let same = intents::transcript_key(&sentence) == intents::transcript_key(question);
        if same && question.chars().count() >= 3 {
            return;
        }
        remove_opening_echo(question, &sentence)
    } else {
        sentence
    };
    if said.last() == Some(&sentence) || said[..before].contains(&sentence) {
        return;
    }
    said.push(sentence.clone());
    let _ = voice.send(sentence).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_said_the_usual_way() {
        let at = |hour, minute| Clock { month: 12, day: 24, weekday: 3, hour, minute };
        assert_eq!(spoken_time(TimeAsk::Time, at(14, 5)), "现在是下午两点零五分。");
        assert_eq!(spoken_time(TimeAsk::Time, at(0, 0)), "现在是凌晨零点整。");
        assert_eq!(spoken_time(TimeAsk::Time, at(12, 30)), "现在是中午十二点半。");
        assert_eq!(spoken_time(TimeAsk::Date, at(1, 1)), "今天是十二月二十四日，星期四。");
    }

    #[test]
    fn only_own_changes_are_receipts() {
        let call = |name: &str, output: Result<&str, &str>| Called {
            id: "1".into(),
            name: name.into(),
            arguments: Map::new(),
            output: output.map(String::from).map_err(String::from),
        };
        let play = || call("paper_music_control", Ok("\"正在播放晴天。\""));
        assert_eq!(receipt(&[play()]).as_deref(), Some("正在播放晴天。"));
        assert_eq!(receipt(&[play(), call("paper_weather", Ok("{}"))]), None);
        assert_eq!(receipt(&[call("paper_music_control", Err("x"))]), None);
        assert_eq!(receipt(&[]), None);
    }
}
