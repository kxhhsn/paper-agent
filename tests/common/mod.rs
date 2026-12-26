//! Stand-ins for the services the application talks to, and a running
//! application with its own empty data folder and no sound.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use paper_agent::app::App;
use paper_agent::audio::Audio;
use paper_agent::core::Core;
use paper_agent::http::Http;
use paper_agent::paths::Paths;
use paper_agent::remote::Signal;
use paper_agent::remote::atvv::Event;
use parking_lot::Mutex;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

/// One request a mock service received.
#[derive(Clone, Debug)]
pub struct Asked {
    pub path: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub at: Instant,
}

impl Asked {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    pub fn key(&self) -> &str {
        self.headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("")
    }
}

#[derive(Default)]
struct Script {
    transcript: String,
    replies: VecDeque<Value>,
    /// Answers to what the program asks beside the talk, see [`beside`].
    asides: HashMap<&'static str, VecDeque<String>>,
    asked: Vec<Asked>,
    broken: Vec<&'static str>,
    quotes: Value,
    delay: Duration,
    speech: usize,
    /// The language model answers that it cannot use tools.
    no_tools: bool,
}

/// What the program wants to know from the model without talking to anybody.
fn beside(data: &Value) -> Option<&'static str> {
    let task = data["messages"][0]["content"].as_str()?;
    let tasks = [("steps", "变成操作步骤"), ("choice", "从歌单中选出"), ("names", "说出 4 首")];
    tasks.into_iter().find(|(_, words)| task.contains(words)).map(|(name, _)| name)
}

/// A second of something that is loud enough to be speech.
pub fn speech() -> Vec<u8> {
    (0..16_000).flat_map(|i: i32| (if i / 40 % 2 == 0 { 4000i16 } else { -4000 }).to_le_bytes()).collect()
}

/// Speaks the APIs of Ollama, of OpenAI and of the quote service.
#[derive(Clone, Default)]
pub struct Mock(Arc<Mutex<Script>>);

impl Mock {
    pub async fn start(&self) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().fallback(answer).with_state(self.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{address}")
    }
    /// What the recognition service will understand.
    pub fn hear(&self, text: &str) {
        self.0.lock().transcript = text.into();
    }
    /// Next answer of the language model.
    pub fn reply(&self, text: &str) {
        self.0.lock().replies.push_back(json!({"content": text}));
    }
    pub fn reply_with(&self, message: Value) {
        self.0.lock().replies.push_back(message);
    }
    /// The steps for the player that the model makes of the next sentence. It
    /// makes none of others.
    pub fn steps(&self, steps: Value) {
        self.aside("steps", &steps.to_string());
    }
    /// Its next answer to one of these: `steps`, `choice` of songs, `names`.
    pub fn aside(&self, task: &'static str, text: &str) {
        self.0.lock().asides.entry(task).or_default().push_back(text.into());
    }
    pub fn call_tool(&self, name: &str, arguments: Value) {
        self.reply_with(json!({"content": "", "tool_calls": [{"function": {"name": name, "arguments": arguments}}]}));
    }
    pub fn break_path(&self, path: &'static str) {
        self.0.lock().broken.push(path);
    }
    pub fn refuse_tools(&self) {
        self.0.lock().no_tools = true;
    }
    pub fn repair(&self) {
        self.0.lock().broken.clear();
    }
    pub fn quotes(&self, quotes: Value) {
        self.0.lock().quotes = quotes;
    }
    /// Time between two words of a streamed answer.
    pub fn slow(&self, delay: Duration) {
        self.0.lock().delay = delay;
    }
    /// Milliseconds of sound per synthesised character.
    pub fn speech(&self, milliseconds: usize) {
        self.0.lock().speech = milliseconds;
    }
    pub fn asked(&self, path: &str) -> Vec<Asked> {
        self.0.lock().asked.iter().filter(|a| a.path == path).cloned().collect()
    }
    pub fn forget(&self) {
        let mut s = self.0.lock();
        s.asked.clear();
        s.replies.clear();
    }
    pub fn unused_replies(&self) -> usize {
        self.0.lock().replies.len()
    }
    /// Sentences sent to speech synthesis.
    pub fn spoken(&self) -> Vec<String> {
        self.asked("/v1/audio/speech").iter().map(|a| a.json()["input"].as_str().unwrap_or("").to_string()).collect()
    }
}

async fn answer(State(mock): State<Mock>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_string();
    let body = to_bytes(body, 32 << 20).await.unwrap().to_vec();
    let mut asked = Asked { path: path.clone(), headers: parts.headers, body, at: Instant::now() };
    let data = asked.json();
    let task = beside(&data);
    if let Some(task) = task {
        asked.path = task.into();
    }
    let (transcript, broken, quotes, delay, speech, no_tools) = {
        let mut s = mock.0.lock();
        s.asked.push(asked);
        (s.transcript.clone(), s.broken.contains(&path.as_str()), s.quotes.clone(), s.delay, s.speech, s.no_tools)
    };
    if broken {
        return (StatusCode::INTERNAL_SERVER_ERROR, "broken").into_response();
    }
    if no_tools && !data["tools"].is_null() {
        let error = json!({"error": "registry.ollama.ai/library/small does not support tools"});
        return (StatusCode::BAD_REQUEST, error.to_string()).into_response();
    }
    let next = || mock.0.lock().replies.pop_front().unwrap_or(json!({"content": "没有准备回答"}));
    let json = |value: Value| ([("content-type", "application/json")], value.to_string()).into_response();
    if let Some(task) = task {
        let text = mock.0.lock().asides.get_mut(task).and_then(VecDeque::pop_front).unwrap_or("[]".into());
        let message = json!({"content": text});
        return json(json!({"message": message, "choices": [{"message": message}], "done": true}));
    }
    match path.as_str() {
        "/v1/audio/transcriptions" => json(json!({"text": transcript})),
        "/v1/audio/speech" => {
            let characters = data["input"].as_str().unwrap_or("").chars().count();
            let sample = |i: usize| [4000i16, -4000][i / 60 % 2].to_le_bytes();
            let pcm: Vec<u8> = (0..characters * speech.max(20) * 24).flat_map(sample).collect();
            ([("content-type", "audio/pcm")], pcm).into_response()
        }
        "/api/ps" => json(json!({"models": [{"name": "small", "size": 3u64 << 30}]})),
        "/api/tags" => json(json!({"models": [{"name": "b"}, {"name": "A"}]})),
        "/api/generate" => {
            let reply = next();
            let text = reply["content"].as_str().unwrap_or("").to_string();
            json(json!({"response": text, "done": true}))
        }
        "/api/v1/quotes" if quotes.is_null() => StatusCode::BAD_GATEWAY.into_response(),
        "/api/v1/quotes" => json(json!({"quotes": quotes})),
        "/api/chat" => {
            let message = next();
            if data["stream"] != true {
                return json(json!({"message": message, "done": true}));
            }
            let mut lines: Vec<Value> =
                words(&message).into_iter().map(|w| json!({"message": {"content": w}})).collect();
            if !message["tool_calls"].is_null() {
                lines.push(json!({"message": {"content": "", "tool_calls": message["tool_calls"]}}));
            }
            lines.push(json!({"message": {"content": ""}, "done": true}));
            stream("application/x-ndjson", lines.into_iter().map(|l| format!("{l}\n")).collect(), delay)
        }
        "/v1/chat/completions" => {
            let message = next();
            if data["stream"] != true {
                return json(json!({"choices": [{"message": message}]}));
            }
            let mut deltas: Vec<Value> = words(&message).into_iter().map(|w| json!({"content": w})).collect();
            if let Some(thought) = message["reasoning_content"].as_str() {
                deltas.insert(0, json!({"reasoning_content": thought}));
            }
            for (i, call) in message["tool_calls"].as_array().into_iter().flatten().enumerate() {
                // Arguments arrive as pieces of a string.
                let arguments = call["function"]["arguments"].to_string();
                let cut = arguments.len() / 2;
                deltas.push(json!({"tool_calls": [{"index": i, "id": call["id"], "type": "function",
                    "function": {"name": call["function"]["name"], "arguments": ""}}]}));
                for part in [&arguments[..cut], &arguments[cut..]] {
                    deltas.push(json!({"tool_calls": [{"index": i, "function": {"arguments": part}}]}));
                }
            }
            let mut events: Vec<String> =
                deltas.into_iter().map(|d| format!("data: {}\n\n", json!({"choices": [{"delta": d}]}))).collect();
            events.push("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n".into());
            events.push("data: [DONE]\n\n".into());
            stream("text/event-stream", events, delay)
        }
        "/echo" => {
            json(json!({"body": String::from_utf8_lossy(&mock.0.lock().asked.last().unwrap().body).into_owned(),
            "list": [{"name": "甲", "value": 21.5}], "text": "收到"}))
        }
        "/page" => ([("content-type", "text/html")], "<html>x</html>").into_response(),
        "/v1/models" => json(json!({"data": [{"id": "gpt-b"}, {"id": "Gpt-a"}]})),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn words(message: &Value) -> Vec<String> {
    let text: Vec<char> = message["content"].as_str().unwrap_or("").chars().collect();
    text.chunks(3).map(|c| c.iter().collect()).collect()
}

fn stream(kind: &'static str, parts: Vec<String>, delay: Duration) -> Response {
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(1);
    tokio::spawn(async move {
        for part in parts {
            if sender.send(Ok(part.into())).await.is_err() {
                return;
            }
            tokio::time::sleep(delay).await;
        }
    });
    let body = futures_util::stream::unfold(receiver, |mut r| async move { r.recv().await.map(|v| (v, r)) });
    Response::builder().header("content-type", kind).body(Body::from_stream(body)).unwrap()
}

pub const REMOTE: &str = "AA:BB:CC:DD:EE:FF";

pub struct Bench {
    pub app: Arc<App>,
    pub core: Arc<Core>,
    pub mock: Mock,
    pub url: String,
    pub dir: TempDir,
    pub requests: tokio::sync::mpsc::UnboundedReceiver<paper_agent::desktop::Request>,
}

impl Bench {
    /// A running application whose services are all replaced by one mock.
    pub async fn new(config: Value) -> Self {
        Self::build(config, Audio::silent(200.0)).await
    }

    /// One whose music takes as long as it does for a listener.
    pub async fn in_real_time(config: Value) -> Self {
        Self::build(config, Audio::silent(1.0)).await
    }

    /// One that uses the speakers of this computer.
    pub async fn with_sound(config: Value) -> Self {
        Self::build(config, Audio::default()).await
    }

    /// One on a computer without a desktop, which others reach over the network.
    pub async fn on_a_server(config: Value) -> Self {
        Self::start(config, Audio::silent(200.0), true).await
    }

    async fn build(config: Value, audio: Audio) -> Self {
        Self::start(config, audio, false).await
    }

    async fn start(config: Value, audio: Audio, server: bool) -> Self {
        let mock = Mock::default();
        let url = mock.start().await;
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("music");
        std::fs::create_dir(&music).unwrap();
        let paths = Paths::new(Some(dir.path().join("data")));
        let (app, requests) = App::new(paths, Http::offline(), audio, server);
        let core = app.core.clone();
        // No prices from the internet in tests.
        let mut settings = json!({"quotes": [], "ollama_url": url, "asset_url": url, "music_dir": music});
        let online = format!("{url}/v1");
        for field in ["online_base_url", "online_asr_base_url", "online_tts_base_url"] {
            settings[field] = json!(online);
        }
        settings.as_object_mut().unwrap().extend(config.as_object().unwrap().clone());
        core.set_config(&settings).unwrap();
        core.set_app(core.app().merge(&json!({"lan": true})).unwrap());
        Self { app, core, mock, url, dir, requests }
    }

    /// Say something and wait until the answer has been spoken. Returns every
    /// picture of the conversation.
    pub async fn say(&self, text: &str) -> Vec<(String, String, String)> {
        self.mock.hear(text);
        self.core.on_signal(REMOTE, Signal::Voice(Event::Started));
        self.core.on_signal(REMOTE, Signal::Voice(Event::Complete(speech())));
        self.watch().await
    }

    pub async fn watch(&self) -> Vec<(String, String, String)> {
        let mut versions = self.core.versions();
        let mut seen: Vec<(String, String, String)> = Vec::new();
        let end = Instant::now() + Duration::from_secs(20);
        while let Some(o) = self.core.conversation() {
            let now = (o.title.to_string(), o.user, o.reply);
            if seen.last() != Some(&now) {
                seen.push(now);
            }
            assert!(Instant::now() < end, "conversation does not end: {seen:?}");
            let _ = tokio::time::timeout(Duration::from_millis(50), versions.changed()).await;
        }
        seen
    }

    /// Ask the control page's API.
    pub async fn api(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, body) = self.request(method, path, body, "127.0.0.1", &[]).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    pub async fn request(
        &self, method: &str, path: &str, body: Value, peer: &str, headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = Request::builder().method(method).uri(path).header("host", "127.0.0.1:8765");
        for (name, value) in headers {
            request
                .headers_mut()
                .unwrap()
                .insert(axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(), value.parse().unwrap());
        }
        let content = if body.is_null() { Body::empty() } else { Body::from(body.to_string()) };
        if !body.is_null() && !headers.iter().any(|(n, _)| *n == "content-type") {
            request = request.header("content-type", "application/json");
        }
        let mut request = request.body(content).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(peer.parse().unwrap(), 50000)));
        let response = paper_agent::server::router(self.app.clone()).oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        (parts.status, parts.headers, to_bytes(body, 32 << 20).await.unwrap().to_vec())
    }
}

/// The time is part of the pictures. A test that compares an earlier one with
/// a later one must not meet the change of the minute.
pub async fn within_a_minute(seconds: u64) {
    let left = 60 - paper_agent::localtime::now().second().clamp(0, 59) as u64;
    if left < seconds {
        tokio::time::sleep(Duration::from_secs(left + 1)).await;
    }
}

/// The last picture's answer without repeated line breaks.
pub fn last_reply(seen: &[(String, String, String)]) -> &str {
    seen.last().map_or("", |s| s.2.as_str())
}
