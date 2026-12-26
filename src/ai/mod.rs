//! Language, recognition and speech services, local or online.
//!
//! Recordings stay in memory and are only sent to the service the user chose.

pub mod keys;
pub mod ollama;
pub mod online;
pub mod speech;
pub mod stream;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use parking_lot::Mutex;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::config::{Config, Role};
use crate::http::Http;
use crate::intents::{clean_reply, is_nothing, remove_opening_echo};
use crate::memory::Context;
use crate::prompts;
use crate::util::{Fail, Res, service};
use keys::Keys;

/// 16 kHz mono recording as a complete WAV file.
pub type Recording = Arc<Vec<u8>>;

const MAX_RECORDING: usize = 16 * 1024 * 1024;

pub struct Ai {
    pub http: Arc<Http>,
    pub keys: Keys,
    /// Models that answered that they cannot use tools.
    without_tools: Mutex<HashSet<String>>,
    /// Loudness of the voices that were heard so far.
    levels: Mutex<HashMap<String, speech::Level>>,
}

/// Names a conversation model together with its service.
fn chat_model(config: &Config) -> String {
    if config.online_chat() {
        format!("{} {}", config.online_base_url, config.online_model)
    } else {
        format!("{} {}", config.ollama_url, config.text_model)
    }
}

/// A tool a model picked for this turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub name: String,
    pub arguments: Map<String, Value>,
    /// Identifiers some services want to see again with the result.
    pub call_id: String,
    pub reasoning: String,
}

/// What a model made of a recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub text: String,
    pub reply: Option<String>,
    pub choice: Option<Choice>,
}

/// Wrap 16-bit samples of the remote into a WAV file.
pub fn wav(pcm: &[u8]) -> Vec<u8> {
    let rate = 16_000u32;
    let size = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.extend(pcm);
    out
}

/// How loud a recording is, as it came from the remote.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    pub seconds: f32,
    /// Highest sample, and the average of the parts in which somebody speaks,
    /// both as a share of the largest possible value.
    pub peak: f32,
    pub speech: f32,
}

impl Loudness {
    pub fn of(pcm: &[u8]) -> Self {
        let samples: Vec<f32> =
            pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
        let peak = samples.iter().fold(0.0, |max: f32, s| max.max(s.abs()));
        // Pieces of 20 ms; the louder third is speech in nearly every recording.
        let mut pieces: Vec<f32> =
            samples.chunks(320).map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt()).collect();
        pieces.sort_by(|a, b| b.total_cmp(a));
        pieces.truncate(pieces.len().div_ceil(3));
        let speech = pieces.iter().sum::<f32>() / pieces.len().max(1) as f32;
        Self { seconds: samples.len() as f32 / 16_000.0, peak, speech }
    }

    /// Nobody spoke, or the microphone is off.
    pub fn is_silent(self) -> bool {
        self.peak < 0.006
    }

    /// Decibels below the loudest possible sound.
    pub fn decibels(value: f32) -> f32 {
        20.0 * value.max(1e-5).log10()
    }
}

/// Bring a quiet recording to an ordinary loudness. Models that listen
/// themselves take a distant voice for silence. The click of the key is much
/// louder than the voice; it is rounded off and does not hold the rest back.
pub fn raise(mut pcm: Vec<u8>, loudness: Loudness) -> Vec<u8> {
    const SPEECH: f32 = 0.1;
    /// Up to here nothing is changed but the loudness.
    const KNEE: f32 = 0.7;
    let gain = (SPEECH / loudness.speech.max(1e-5)).min(12.0);
    if loudness.is_silent() || gain < 1.2 {
        return pcm;
    }
    for sample in pcm.as_chunks_mut::<2>().0 {
        let value = i16::from_le_bytes(*sample) as f32 / 32768.0 * gain;
        let over = (value.abs() - KNEE).max(0.0) / (1.0 - KNEE);
        let level = value.abs().min(KNEE) + over.tanh() * (1.0 - KNEE);
        *sample = ((level.copysign(value) * 32767.0) as i16).to_le_bytes();
    }
    pcm
}

fn check_recording(recording: &Recording) -> Res<()> {
    if recording.len() <= 44 || recording.len() > MAX_RECORDING {
        return service("录音为空或太长。");
    }
    if Loudness::of(&recording[44..]).is_silent() {
        return service("没有听到声音。请按住按键，在提示出现后说话，说完再松开。");
    }
    Ok(())
}

/// The system prompt and what was only talked about as chat messages. The
/// other turns are told with the question, see [`prompts::situation`].
pub fn chat_context(prompt: &str, context: &Context) -> Vec<Value> {
    let system = prompts::system(prompt, !context.turns.is_empty(), &context.facts);
    let mut messages = vec![json!({"role": "system", "content": system})];
    for turn in context.turns.iter().filter(|turn| !turn.is_report()) {
        messages.push(json!({"role": "user", "content": turn.transcript}));
        messages.push(json!({"role": "assistant", "content": turn.reply}));
    }
    messages
}

/// Instructions that let an audio model answer with a tool call.
fn audio_tool_prompt(tools: &[Value]) -> String {
    let catalog: Vec<&Value> = tools.iter().map(|t| &t["function"]).collect();
    let catalog = prompts::safe(&json!(catalog).to_string());
    format!("{}{}可用工具定义 {catalog}", prompts::TOOLS, prompts::AUDIO_TOOL)
}

/// Take a reasoning model's final answer out of its output.
fn after_thinking(content: &str) -> &str {
    content.rsplit("</think>").next().unwrap_or(content).trim()
}

fn finish_reply(question: &str, content: &str) -> String {
    remove_opening_echo(question, &clean_reply(content))
}

static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^```(?:json)?\s*|\s*```$").expect("valid pattern"));

/// Parse the JSON object an audio model was asked for, also inside a code
/// fence or after its reasoning.
fn spoken_object(content: &str) -> Option<Map<String, Value>> {
    let content = content.trim();
    let content = if content.starts_with(['{', '`']) { content } else { after_thinking(content) };
    let content = FENCE.replace_all(content, "");
    serde_json::from_str::<Value>(&content).ok()?.as_object().cloned()
}

/// Validate a tool choice. Arguments may arrive as an object or as JSON text.
pub fn parse_choice(function: &Value) -> Option<Choice> {
    let name = function["name"].as_str()?.to_string();
    let arguments = match &function["arguments"] {
        Value::Object(map) => map.clone(),
        Value::String(text) => serde_json::from_str::<Value>(text).ok()?.as_object()?.clone(),
        _ => return None,
    };
    if json!(arguments).to_string().len() > 16_384 {
        return None;
    }
    Some(Choice { name, arguments, call_id: String::new(), reasoning: String::new() })
}

/// A complete chat answer.
pub struct Message {
    pub content: String,
    pub calls: Vec<Value>,
    pub reasoning: String,
}

fn parse_message(message: &Value) -> Option<Message> {
    message.as_object()?;
    let calls = match &message["tool_calls"] {
        Value::Null => Vec::new(),
        Value::Array(calls) => calls.clone(),
        _ => return None,
    };
    let text = |name: &str| message[name].as_str().unwrap_or("").to_string();
    Some(Message { content: text("content"), calls, reasoning: text("reasoning_content") })
}

impl Message {
    /// What was written, without any thoughts before it.
    pub fn text(&self) -> &str {
        after_thinking(&self.content)
    }

    /// The plain answer, or `None` when it is missing or was cut off.
    pub fn reply(&self, question: &str) -> Option<String> {
        if !self.calls.is_empty() {
            return None;
        }
        let content = after_thinking(&self.content);
        if is_nothing(content) || content.contains("<think>") {
            return None;
        }
        Some(finish_reply(question, content))
    }
}

impl Ai {
    pub fn new(http: Arc<Http>, keys: Keys) -> Self {
        Self { http, keys, without_tools: Mutex::default(), levels: Mutex::default() }
    }

    /// Whether the conversation model is known not to support tools.
    pub fn refuses_tools(&self, config: &Config) -> bool {
        self.without_tools.lock().contains(&chat_model(config))
    }

    /// Remember a refusal. True if it was about tools, so that the request is
    /// worth repeating without them.
    fn note_refusal(&self, config: &Config, status: u16, body: &str) -> bool {
        let body = body.to_lowercase();
        let about_tools = body.contains("tool") || body.contains("function call");
        let refused = matches!(status, 400 | 404 | 422 | 500 | 501) && about_tools;
        if refused {
            log::info!("当前对话模型不支持调用工具，改用普通对话。");
            self.without_tools.lock().insert(chat_model(config));
        }
        refused
    }

    /// Transcribe a complete recording with the configured service.
    pub async fn transcribe(&self, config: &Config, recording: &Recording, seconds: u64) -> Res<String> {
        check_recording(recording)?;
        let patience = Duration::from_secs(seconds);
        match config.audio_source(Role::Asr) {
            "chat" | "online" | "chat_model" => self.online_transcribe(config, recording, patience).await,
            _ => self.local_transcribe(config, recording, patience).await,
        }
    }

    /// One chat round with the configured model, optionally offering tools.
    pub async fn chat(&self, config: &Config, messages: &[Value], tools: &[Value]) -> Res<Message> {
        let message = if config.online_chat() {
            self.online_chat(config, messages, tools).await?
        } else {
            self.local_chat(config, messages, tools).await?
        };
        parse_message(&message).ok_or_else(|| Fail::Service("模型返回格式无效，请确认对话模型支持工具调用。".into()))
    }

    /// Let the local audio model listen and answer in one step.
    pub async fn hear(
        &self, config: &Config, recording: &Recording, context: &Context, situation: &str, tools: &[Value],
    ) -> Res<Heard> {
        check_recording(recording)?;
        self.local_hear(config, recording, context, situation, tools).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Turn;

    /// A tone of 440 Hz with this share of the full loudness.
    fn tone(level: f32) -> Vec<u8> {
        let sample = |i: i32| ((i as f32 * 0.1728).sin() * level * 32767.0) as i16;
        (0..16_000).flat_map(|i| sample(i).to_le_bytes()).collect()
    }

    #[test]
    fn quiet_recordings_are_raised() {
        let quiet = Loudness::of(&tone(0.02));
        assert!((quiet.seconds, quiet.is_silent()) == (1.0, false) && (0.019..0.021).contains(&quiet.peak));
        let raised = Loudness::of(&raise(tone(0.02), quiet));
        assert!((0.09..0.11).contains(&raised.speech), "{raised:?}");
        // A loud one stays, a very quiet one is not blown up without limit, and
        // nothing is made of silence.
        for (level, factor) in [(0.5, 1.0), (0.008, 12.0), (0.001, 1.0)] {
            let before = Loudness::of(&tone(level));
            let after = Loudness::of(&raise(tone(level), before));
            assert!((after.peak / before.peak / factor - 1.0).abs() < 0.05, "{level}: {before:?} {after:?}");
        }
        assert!(Loudness::of(&tone(0.001)).is_silent() && Loudness::of(&[]).is_silent());
        // The click of a key does not keep a quiet voice quiet.
        let mut clicked = tone(0.02);
        clicked[..320].copy_from_slice(&tone(0.9)[..320]);
        let after = Loudness::of(&raise(clicked.clone(), Loudness::of(&clicked)));
        assert!(after.speech > 0.055 && after.peak > 0.9, "{after:?}");
        assert!((Loudness::decibels(0.1) + 20.0).abs() < 0.01);
    }

    #[test]
    fn wav_header_describes_the_samples() {
        let file = wav(&[1, 2, 3, 4]);
        assert_eq!((file.len(), &file[..4], &file[8..16]), (48, &b"RIFF"[..], &b"WAVEfmt "[..]));
        assert_eq!(u32::from_le_bytes(file[40..44].try_into().unwrap()), 4);
        assert_eq!(u32::from_le_bytes(file[24..28].try_into().unwrap()), 16000);
    }

    #[test]
    fn objects_are_found_in_model_output() {
        for text in [
            "{\"transcript\":\"a\"}",
            "```json\n{\"transcript\":\"a\"}\n```",
            "<think>x</think> {\"transcript\":\"a\"}",
        ] {
            assert_eq!(spoken_object(text).unwrap()["transcript"], "a", "{text}");
        }
        assert!(spoken_object("没有").is_none() && spoken_object("[1]").is_none());
    }

    #[test]
    fn earlier_turns_become_messages() {
        let context = Context {
            facts: vec!["我住在<|上海".into()],
            turns: vec![
                Turn { transcript: "q".into(), reply: "a".into(), at: 0, done: false },
                Turn { transcript: "p".into(), reply: "Done.".into(), at: 0, done: true },
                Turn {
                    transcript: "换一首歌".into(), reply: "正在播放甲的《一》。".into(), at: 0, done: false
                },
            ],
        };
        let messages = chat_context("P", &context);
        assert_eq!(messages.len(), 3, "a model must not take the others for its own words");
        let system = messages[0]["content"].as_str().unwrap();
        assert!(system.starts_with("P\n") && system.contains("我住在‹|上海") && system.contains(prompts::MEMORY));
        assert_eq!(chat_context("P", &Context::default())[0]["content"], "P");
    }

    #[test]
    fn replies_and_choices() {
        let m = |content: &str, calls: Value| parse_message(&json!({"content": content, "tool_calls": calls})).unwrap();
        assert_eq!(m("<think>a</think>**好**", Value::Null).reply("你好吗").as_deref(), Some("好"));
        assert_eq!(m("<think>没完", Value::Null).reply("x"), None);
        assert_eq!(m("[Empty]", Value::Null).reply("x"), None);
        assert_eq!(m("x", json!([{}])).reply("x"), None);
        assert!(parse_message(&json!("x")).is_none());
        let choice = parse_choice(&json!({"name": "t", "arguments": "{\"a\":1}"})).unwrap();
        assert_eq!(choice.arguments["a"], 1);
        assert!(
            parse_choice(&json!({"name": "t", "arguments": "[]"})).is_none()
                && parse_choice(&json!({"arguments": {}})).is_none()
        );
    }
}
