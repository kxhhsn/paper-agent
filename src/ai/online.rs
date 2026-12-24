//! OpenAI-compatible services and Meta Muse transcription.

use std::collections::BTreeSet;
use std::time::Duration;

use base64::Engine;
use reqwest::RequestBuilder;
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};

use super::{Ai, Recording, spoken_object};
use crate::config::{Config, MIMO_AUDIO_MODELS, Role};
use crate::http::{self, HttpError};
use crate::intents::transcript_key;
use crate::prompts;
use crate::urls;
use crate::util::{Fail, Res, chars, printable, service};

const PATIENCE: Duration = Duration::from_secs(60);
const LIMIT: usize = 4 * 1024 * 1024;
const MUSE: &str = "https://api.meta.ai/v1/asr/transcribe";

fn is_mimo(model: &str) -> bool {
    model.to_lowercase().starts_with("mimo-")
}

/// What a chat model of a service is asked for, apart from the messages.
pub(super) fn chat_request(model: &str, messages: &[Value], tools: &[Value], stream: bool) -> Value {
    let mut body = json!({"model": model, "messages": messages, "stream": stream});
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    // Somebody waits for a spoken answer, and thinking takes seconds.
    if is_mimo(model) {
        body["thinking"] = json!({"type": "disabled"});
    }
    body
}

fn wav_part(recording: &Recording) -> Part {
    Part::bytes(recording.to_vec()).file_name("speech.wav").mime_str("audio/wav").expect("valid type")
}

fn wav_input(recording: &Recording) -> Res<Value> {
    if recording.len() > 7_500_000 {
        return service("小米语音录音为空或过长，请缩短录音再试。");
    }
    let data = base64::engine::general_purpose::STANDARD.encode(&recording[..]);
    Ok(json!({"type": "input_audio", "input_audio": {"data": format!("data:audio/wav;base64,{data}")}}))
}

fn content(result: &Value) -> Option<&str> {
    result["choices"][0]["message"]["content"].as_str().filter(|c| !c.trim().is_empty())
}

impl Ai {
    fn provider(&self, method: reqwest::Method, address: &str, key: &str) -> RequestBuilder {
        // A test server on this computer must not be asked for via a proxy.
        let client = if address.starts_with("http://") { self.http.lan() } else { self.http.web() };
        client.request(method, address).bearer_auth(key).header("Accept", "application/json")
    }

    async fn ask(&self, request: RequestBuilder, limit: usize, listing: bool) -> Res<Value> {
        let (status, value) = http::json(request, limit).await.map_err(|e| {
            Fail::Service(match e {
                HttpError::NotJson => "无法读取在线 AI 的响应。".into(),
                _ => "无法连接在线 AI 服务，或请求超时。".into(),
            })
        })?;
        match status {
            200 if value.is_object() => Ok(value),
            200 => service("在线 AI 返回的数据格式无效。"),
            401 | 403 => service("在线 AI 未授权，请检查密钥和模型访问权限。"),
            429 => service("在线 AI 达到频率或额度限制。"),
            300..=399 => service("在线 AI 地址发生重定向，请填写最终 API 地址。"),
            404 | 405 | 501 if listing => service("服务不支持获取模型列表，请手动输入模型 ID。"),
            _ => service("在线 AI 请求失败，请检查接口地址和模型名。"),
        }
    }

    async fn completion(&self, base: &str, key: &str, body: &Value, patience: Duration) -> Res<Value> {
        let request = self
            .provider(reqwest::Method::POST, &format!("{base}/chat/completions"), key)
            .header("Content-Type", "application/json")
            .timeout(patience)
            .body(body.to_string());
        self.ask(request, LIMIT, false).await
    }

    pub(super) async fn online_chat(&self, config: &Config, messages: &[Value], tools: &[Value]) -> Res<Value> {
        let (base, key) = self.keys.credentials(config, Role::Chat)?;
        let body = chat_request(&config.online_model, messages, tools, false);
        let mut result = self.completion(&base, &key, &body, PATIENCE).await?;
        let message = result["choices"][0]["message"].take();
        if !message.is_object() {
            return service("在线 AI 未返回兼容的对话结果。");
        }
        // A service that echoes the credential is not trusted with an answer.
        if message.to_string().contains(&key) {
            return service("在线 AI 没有返回可用的回答。");
        }
        Ok(message)
    }

    pub async fn test_connection(&self, config: &Config, key: &str) -> Res<()> {
        let key =
            if key.is_empty() { self.keys.require(Role::Chat, &config.online_base_url)? } else { key.to_string() };
        let body = json!({"model": config.online_model, "stream": false,
                          "messages": [{"role": "user", "content": "只回复 OK"}]});
        let result = self.completion(&config.online_base_url, &key, &body, Duration::from_secs(20)).await?;
        if content(&result).is_some() { Ok(()) } else { service("在线 AI 没有返回可用的回答。") }
    }

    /// Model names of a provider. The raw answer never reaches the page.
    pub async fn list_models(&self, role: Role, base: &str, key: &str) -> Res<Vec<String>> {
        let base = urls::online_base(base)?;
        let key = if key.is_empty() { self.keys.require(role, &base)? } else { key.to_string() };
        let request =
            self.provider(reqwest::Method::GET, &format!("{base}/models"), &key).timeout(Duration::from_secs(15));
        let result = self.ask(request, 12 * 1024 * 1024, true).await?;
        let Some(models) = result.get("data").or(result.get("models")).and_then(Value::as_array) else {
            return service("此接口未提供兼容的模型列表，请手动输入模型 ID。");
        };
        let names: BTreeSet<(String, String)> = models
            .iter()
            .filter_map(|m| m["id"].as_str().or(m["name"].as_str()).or(m.as_str()))
            .map(str::trim)
            .filter(|n| (1..=160).contains(&chars(n)) && printable(n) && !n.contains(&key))
            .take(5000)
            .map(|n| (n.to_lowercase(), n.to_string()))
            .collect();
        if names.is_empty() {
            return service("未获取到模型，请检查权限或手动输入模型 ID。");
        }
        Ok(names.into_iter().map(|(_, name)| name).collect())
    }

    /// The words of a recording from a chat model that can listen. Asked for
    /// an answer at the same time, these models leave the words out.
    async fn audio_words(
        &self, base: &str, key: &str, model: &str, recording: &Recording, patience: Duration,
    ) -> Res<String> {
        let parts = json!([wav_input(recording)?, {"type": "text", "text": prompts::CAPTION}]);
        let body = json!({"model": model, "messages": [{"role": "user", "content": parts}], "stream": false,
                          "thinking": {"type": "disabled"}, "response_format": {"type": "json_object"}});
        let result = self.completion(base, key, &body, patience).await?;
        let answer = content(&result).filter(|c| !c.contains(key)).unwrap_or("");
        let text = match spoken_object(answer) {
            Some(object) => object.get("transcript").and_then(Value::as_str).unwrap_or("").trim().to_string(),
            // Some just write the words.
            None if !answer.contains(['{', '<']) => answer.trim().to_string(),
            None => String::new(),
        };
        if transcript_key(&text).is_empty() { service("没有听清楚，请再说一次。") } else { Ok(text) }
    }

    pub(super) async fn online_transcribe(
        &self, config: &Config, recording: &Recording, patience: Duration,
    ) -> Res<String> {
        let (base, key) = self.keys.credentials(config, Role::Asr)?;
        let shared = config.audio_source(Role::Asr) == "chat_model";
        let model = if shared { &config.online_model } else { &config.online_asr_model };
        if MIMO_AUDIO_MODELS.contains(&model.as_str()) {
            return self.audio_words(&base, &key, model, recording, patience).await;
        }
        let result = if is_mimo(model) && model.to_lowercase().contains("asr") {
            let body = json!({"model": model, "stream": false, "asr_options": {"language": "zh"},
                              "messages": [{"role": "user", "content": [wav_input(recording)?]}]});
            let result = self.completion(&base, &key, &body, patience).await?;
            content(&result).map(str::to_string)
        } else {
            let form =
                Form::new().text("model", model.clone()).text("language", "zh").part("file", wav_part(recording));
            let address = format!("{base}/audio/transcriptions");
            let request = self.provider(reqwest::Method::POST, &address, &key).multipart(form).timeout(patience);
            self.ask(request, LIMIT, false).await?["text"].as_str().map(str::to_string)
        };
        match result.as_deref().map(str::trim).filter(|t| !t.is_empty() && !t.contains(&key)) {
            Some(text) => Ok(text.to_string()),
            None => service("在线语音识别未返回有效文字，请再说一次。"),
        }
    }

    pub(super) async fn muse(&self, recording: &Recording, patience: Duration) -> Res<String> {
        let key = self.keys.require_muse()?;
        let settings = json!({"model": "muse-voice-transcribe-1.0", "mode": "PUSH_TO_TALK",
                              "audioEncoding": "WAV", "languageBias": ["Mandarin Chinese"]});
        let settings = Part::text(settings.to_string()).mime_str("application/json").expect("valid type");
        let form = Form::new().part("request", settings).part("audio", wav_part(recording));
        let request = self.provider(reqwest::Method::POST, MUSE, &key).multipart(form).timeout(patience);
        let (status, value) = http::json(request, LIMIT).await.map_err(|e| {
            Fail::Service(match e {
                HttpError::NotJson => "Meta Muse 返回了无效的转写数据。".into(),
                _ => "连接 Meta Muse 转写服务失败或超时。".into(),
            })
        })?;
        match status {
            200 => match value["transcript"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                Some(text) => Ok(text.to_string()),
                None => service("Meta Muse 没有听清楚，请再说一次。"),
            },
            401 | 403 => service("Meta Muse 未授权，请检查密钥和模型访问权限。"),
            429 => service("Meta Muse 转写达到频率或额度限制。"),
            _ => service("Meta Muse 暂时无法处理这段录音。"),
        }
    }
}
