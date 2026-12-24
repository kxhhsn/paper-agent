//! From a recognised sentence to an answer.
//!
//! Plain commands are carried out at once. Everything else goes to the
//! conversation model, which may look things up in several steps before it
//! answers. A call that may have changed something is never repeated.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use log::info;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use super::Core;
use super::tools::{Outcome, PREFIX};
use crate::ai::stream::Sentences;
use crate::ai::{Choice, chat_context, parse_choice};
use crate::config::{Config, Role};
use crate::intents::{self, MusicAction, TimeAsk, remove_opening_echo};
use crate::memory::Context;
use crate::prompts;
use crate::queries::{self, Query};
use crate::render::scene::Clock;
use crate::util::{Fail, Res};
use crate::weather::speak_number;

/// Steps a model may take before it has to answer.
const ROUNDS: usize = 4;
/// Calls it may ask for in one step.
const CALLS: usize = 6;
const LOOKING: &str = "正在查询…";
const NO_SUMMARY: &str = "已经查到结果，但对话模型没能整理成回答，请再问一次。";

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

/// The last part of the answer still has to be said, or everything was.
pub enum Answer {
    Say(String),
    /// Already sent sentence by sentence; this is the whole text.
    Said(String),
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
        for action in actions {
            if let Err(e) = self.action(super::pages::SHARED, action, true).await {
                return Some(e.to_string());
            }
        }
        Some(reply)
    }

    /// Commands and questions that need no model. With `model` there is one
    /// that may understand a wish for music better than the search does.
    async fn explicit(&self, r: &Request, model: bool) -> Option<String> {
        let text = &r.text;
        let music = match intents::sourced_music_command(text) {
            Some((source, query)) => Some((MusicAction::Play, query, source)),
            None => intents::music_command(text).map(|(action, query)| (action, query, "auto")),
        };
        if let Some((action, query, source)) = music {
            return match self.control_music(action, &query, source).await {
                Ok(Outcome::Nothing(_)) if model && source == "auto" => None,
                Ok(Outcome::Done(text) | Outcome::Nothing(text)) => Some(text),
                Err(e) => Some(e.to_string()),
            };
        }
        if let Some(reply) = self.answer_weather(text).await {
            return Some(reply);
        }
        if let Some(query) = self.queries.triggered(text) {
            return Some(self.answer_endpoint(r, &query).await);
        }
        self.answer_quote(text).await
    }

    /// Decide who answers. `choice` is a tool an audio model picked while it
    /// was listening, `heard` an answer it already gave.
    pub async fn respond(
        &self, r: &Request, tools: Vec<Value>, choice: Option<Choice>, heard: Option<String>, voice: Voice,
    ) -> Res<Answer> {
        if let Some(reply) = self.screen_command(&r.text).await {
            return Ok(Answer::Say(reply));
        }
        if let Some(reply) = self.music_follow_up(&r.text).await {
            return Ok(Answer::Say(reply));
        }
        if let Some(ask) = intents::time_ask(&r.text) {
            return Ok(Answer::Say(spoken_time(ask, Clock::now())));
        }
        if intents::is_remember_request(&r.text) {
            return Ok(Answer::Say(self.remember(&r.text, r.epoch).await));
        }
        let tools = if self.ai.refuses_tools(&r.config) { Vec::new() } else { tools };
        let musical = tools.iter().any(|t| t["function"]["name"] == format!("{PREFIX}music_control").as_str());
        if let Some(reply) = self.explicit(r, musical).await {
            return Ok(Answer::Say(reply));
        }
        if let Some(choice) = choice {
            return self.follow_choice(r, &tools, choice, voice).await;
        }
        match heard {
            Some(reply) => Ok(Answer::Say(reply)),
            None => self.answer(r, &tools, voice).await,
        }
    }

    /// Ask the conversation model, which may use `tools` first.
    async fn answer(&self, r: &Request, tools: &[Value], voice: Voice) -> Res<Answer> {
        // The local audio model answers itself when it also did the listening,
        // so that no second model has to be loaded.
        let audio_model = !r.config.online_chat()
            && tools.is_empty()
            && (r.config.voice_mode == "audio-direct" || r.config.voice_mode == "muse-transcribe")
            && matches!(r.config.audio_source(Role::Asr), "local" | "muse");
        if audio_model {
            return self.ai.local_audio_answer(&r.config, &r.text, &r.context, None).await.map(Answer::Say);
        }
        let messages = self.messages(r, !tools.is_empty());
        self.discuss(r, tools, messages, HashSet::new(), voice).await
    }

    fn messages(&self, r: &Request, tools: bool) -> Vec<Value> {
        let mut prompt = r.config.system_prompt.clone();
        if tools {
            prompt = format!("{prompt}\n{}", prompts::TOOLS);
        }
        let mut messages = chat_context(&prompt, &r.context);
        // The time comes last, because everything before it can be reused by
        // a model that remembers the beginning of the previous request.
        messages.push(json!({"role": "user", "content": format!("{}\n{}", prompts::now(), r.text)}));
        messages
    }

    /// Let the model look things up until it has an answer.
    async fn discuss(
        &self, r: &Request, tools: &[Value], mut messages: Vec<Value>, mut done: HashSet<String>, voice: Voice,
    ) -> Res<Answer> {
        for round in 0..=ROUNDS {
            // In the last round there is nothing left to do but to answer.
            let offered = if round < ROUNDS { tools } else { &[] };
            let (sender, mut parts) = mpsc::channel(64);
            let asked = Instant::now();
            let writing = self.ai.chat_stream(&r.config, &messages, offered, sender);
            let speaking = async {
                let mut cutter = Sentences::default();
                let mut said: Vec<String> = Vec::new();
                let mut first = None;
                while let Some(part) = parts.recv().await {
                    if first.is_none() {
                        first = Some(asked.elapsed().as_secs_f64());
                    }
                    for sentence in cutter.push(&part) {
                        say(&voice, &r.text, sentence, &mut said).await;
                    }
                }
                (cutter, said, first)
            };
            let (message, (mut cutter, mut said, first)) = tokio::join!(writing, speaking);
            if let Some(first) = first {
                info!("对话模型 {first:.2} 秒后开始回答，{:.2} 秒写完", asked.elapsed().as_secs_f64());
            }
            let message = match message {
                Ok(message) => message,
                Err(_) if round > 0 => return Ok(Answer::Say(NO_SUMMARY.into())),
                Err(e) => return Err(e),
            };
            if message.calls.is_empty() {
                let Some(whole) = message.reply(&r.text) else {
                    if round > 0 {
                        return Ok(Answer::Say(NO_SUMMARY.into()));
                    }
                    return Err(Fail::Service("模型没有返回回答，请再试一次或换一个模型。".into()));
                };
                for sentence in cutter.finish() {
                    say(&voice, &r.text, sentence, &mut said).await;
                }
                return Ok(if said.is_empty() { Answer::Say(whole) } else { Answer::Said(whole) });
            }
            self.set_reply(LOOKING);
            info!("对话模型用 {:.2} 秒选了 {} 个工具", asked.elapsed().as_secs_f64(), message.calls.len());
            let looking = Instant::now();
            let mut called = Vec::new();
            for (i, call) in message.calls.iter().take(CALLS).enumerate() {
                let id = call["id"].as_str().filter(|id| !id.is_empty());
                let id = id.map_or_else(|| format!("call_{round}_{i}"), String::from);
                called.push(match parse_choice(&call["function"]) {
                    Some(choice) => self.use_tool(r, tools, choice, id, &mut done).await,
                    None => Called {
                        id,
                        name: call["function"]["name"].as_str().unwrap_or("unknown").to_string(),
                        arguments: Map::new(),
                        output: Err("参数不是有效的 JSON".into()),
                    },
                });
            }
            info!("工具用时 {:.2} 秒", looking.elapsed().as_secs_f64());
            if let Some(receipt) = receipt(&called) {
                return Ok(Answer::Say(receipt));
            }
            append(&mut messages, r.config.online_chat(), &message.content, &message.reasoning, &called);
        }
        Ok(Answer::Say(NO_SUMMARY.into()))
    }

    /// Carry out the choice of an audio model and put its result into words.
    async fn follow_choice(&self, r: &Request, tools: &[Value], choice: Choice, voice: Voice) -> Res<Answer> {
        self.set_reply(LOOKING);
        let mut done = HashSet::new();
        let reasoning = choice.reasoning.clone();
        let called = [self.use_tool(r, tools, choice, "call_heard".into(), &mut done).await];
        if let Some(receipt) = receipt(&called) {
            return Ok(Answer::Say(receipt));
        }
        let config = &r.config;
        if !config.online_chat() && config.voice_mode == "audio-direct" && config.audio_source(Role::Asr) == "local" {
            let output = match &called[0].output {
                Ok(output) => output.clone(),
                Err(reason) => return Ok(Answer::Say(format!("抱歉，没有成功：{reason}"))),
            };
            let reply = self.ai.local_audio_answer(config, &r.text, &r.context, Some(&output)).await;
            return Ok(Answer::Say(reply.unwrap_or_else(|_| NO_SUMMARY.into())));
        }
        let mut messages = self.messages(r, true);
        append(&mut messages, config.online_chat(), "", &reasoning, &called);
        self.discuss(r, tools, messages, done, voice).await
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

/// This device's own report of a change is the truth about it. A model could
/// only make it worse.
fn receipt(called: &[Called]) -> Option<String> {
    let own = |c: &Called| {
        (c.name.strip_prefix(PREFIX) == Some("music_control"))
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

/// Pass on a sentence unless it only repeats the question or the last one.
async fn say(voice: &Voice, question: &str, sentence: String, said: &mut Vec<String>) {
    let sentence = if said.is_empty() {
        let same = intents::transcript_key(&sentence) == intents::transcript_key(question);
        if same && question.chars().count() >= 3 {
            return;
        }
        remove_opening_echo(question, &sentence)
    } else {
        sentence
    };
    if said.last() == Some(&sentence) {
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
