//! Answers that can be spoken while a model is still writing them.

use std::time::Duration;

use reqwest::RequestBuilder;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::{Ai, Message};
use crate::config::{Config, Role};
use crate::util::{Fail, Res, chars, service};

const FIRST: Duration = Duration::from_secs(90);
const NEXT: Duration = Duration::from_secs(45);
const LIMIT: usize = 4 * 1024 * 1024;

/// Why there is no answer. The status is 0 if it was in the answer itself.
fn refusal(online: bool, status: u16) -> Fail {
    Fail::Service(match status {
        404 if !online => "本机没有这个对话模型，请在“AI 模型”页重新选择。".into(),
        0 if !online => "无法完成本地模型请求。".into(),
        _ if !online => format!("无法完成本地模型请求（HTTP {status}）。"),
        401 | 403 => "在线 AI 未授权，请检查密钥和模型访问权限。".into(),
        429 => "在线 AI 达到频率或额度限制。".into(),
        300..=399 => "在线 AI 地址发生重定向，请填写最终 API 地址。".into(),
        _ => "在线 AI 请求失败，请检查接口地址和模型名。".into(),
    })
}

fn broken(online: bool) -> Fail {
    Fail::Service(if online { "无法连接在线 AI 服务，或请求超时。" } else { "无法完成本地模型请求。" }.into())
}

/// Collects the pieces of a streamed chat message.
#[derive(Default)]
struct Collector {
    content: String,
    reasoning: String,
    calls: Vec<Value>,
    finished: bool,
}

impl Collector {
    /// Take one line of the answer and return the visible text in it.
    fn read(&mut self, line: &[u8], online: bool) -> Res<String> {
        let line = line.trim_ascii();
        let line = if online { line.strip_prefix(b"data:").unwrap_or(line).trim_ascii() } else { line };
        self.finished |= line == b"[DONE]";
        let Ok(event) = serde_json::from_slice::<Value>(line) else { return Ok(String::new()) };
        if event.get("error").is_some_and(|e| !e.is_null()) {
            return Err(refusal(online, 0));
        }
        let piece = if online {
            let choice = &event["choices"][0];
            self.finished |= choice["finish_reason"].is_string();
            // A service without streaming answers with a whole message.
            if choice["delta"].is_object() { &choice["delta"] } else { &choice["message"] }
        } else {
            self.finished |= event["done"] == true;
            &event["message"]
        };
        Ok(self.add(piece))
    }

    /// Add a piece and return its visible text.
    fn add(&mut self, piece: &Value) -> String {
        if let Some(text) = piece["reasoning_content"].as_str() {
            self.reasoning.push_str(text);
        }
        for call in piece["tool_calls"].as_array().into_iter().flatten() {
            match call["index"].as_u64().map(|i| i as usize) {
                // Online services send arguments in fragments of a string.
                Some(index) if index < 16 => {
                    while self.calls.len() <= index {
                        self.calls.push(json!({"type": "function", "function": {"name": "", "arguments": ""}}));
                    }
                    let target = &mut self.calls[index];
                    if let Some(id) = call["id"].as_str() {
                        target["id"] = json!(id);
                    }
                    for field in ["name", "arguments"] {
                        if let Some(part) = call["function"][field].as_str() {
                            let known = target["function"][field].as_str().unwrap_or("").to_string();
                            target["function"][field] = json!(known + part);
                        }
                    }
                }
                Some(_) => {}
                None => self.calls.push(call.clone()),
            }
        }
        let text = piece["content"].as_str().unwrap_or("").to_string();
        self.content.push_str(&text);
        text
    }

    fn message(self) -> Message {
        Message { content: self.content, calls: self.calls, reasoning: self.reasoning }
    }
}

impl Ai {
    /// Like [`Ai::chat`], passing on text as soon as it is written.
    pub async fn chat_stream(
        &self, config: &Config, messages: &[Value], tools: &[Value], text: mpsc::Sender<String>,
    ) -> Res<Message> {
        let online = config.online_chat();
        // A model without tools still answers questions.
        let tools = if self.refuses_tools(config) { &[] } else { tools };
        let (request, key) = self.streamed(config, messages, tools)?;
        let mut response =
            timeout(FIRST, request.send()).await.map_err(|_| broken(online))?.map_err(|_| broken(online))?;
        let status = response.status().as_u16();
        if status != 200 {
            if !tools.is_empty() {
                let raw = crate::http::body(response, 64 * 1024).await.unwrap_or_default();
                if self.note_refusal(config, status, &String::from_utf8_lossy(&raw)) {
                    return Box::pin(self.chat_stream(config, messages, &[], text)).await;
                }
            }
            return Err(refusal(online, status));
        }
        let mut collector = Collector::default();
        let mut buffer: Vec<u8> = Vec::new();
        let (mut total, mut patience, mut last) = (0, FIRST, false);
        while !last {
            let chunk = timeout(patience, response.chunk()).await;
            patience = NEXT;
            match chunk.map_err(|_| broken(online))?.map_err(|_| broken(online))? {
                Some(chunk) => {
                    total += chunk.len();
                    buffer.extend_from_slice(&chunk);
                }
                None => {
                    buffer.push(b'\n');
                    last = true;
                }
            }
            if total > LIMIT {
                return service("回答内容过长。");
            }
            while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buffer.drain(..=end).collect();
                let part = collector.read(&line, online)?;
                if !key.is_empty() && collector.content.contains(&key) {
                    return service("在线 AI 没有返回可用的回答。");
                }
                if !part.is_empty() {
                    // Nobody listening is fine; the message is still complete.
                    let _ = text.send(part).await;
                }
            }
        }
        if !collector.finished && collector.content.is_empty() && collector.calls.is_empty() {
            return Err(broken(online));
        }
        Ok(collector.message())
    }

    /// The request for a streamed answer, and the key that must not show up in it.
    fn streamed(&self, config: &Config, messages: &[Value], tools: &[Value]) -> Res<(RequestBuilder, String)> {
        let (request, key) = if config.online_chat() {
            let (base, key) = self.keys.credentials(config, Role::Chat)?;
            let body = super::online::chat_request(&config.online_model, messages, tools, true);
            let client = if base.starts_with("http://") { self.http.lan() } else { self.http.web() };
            (client.post(format!("{base}/chat/completions")).bearer_auth(&key).body(body.to_string()), key)
        } else {
            let mut body = json!({"model": config.text_model, "stream": true, "think": false, "messages": messages,
                "options": {"num_ctx": config.audio_context, "num_predict": 512, "temperature": 0}});
            if !tools.is_empty() {
                body["tools"] = json!(tools);
            }
            (self.http.lan().post(format!("{}/api/chat", config.ollama_url)).body(body.to_string()), String::new())
        };
        Ok((request.header("Content-Type", "application/json"), key))
    }
}

/// Cuts a growing text into sentences that are worth speaking on their own.
#[derive(Default)]
pub struct Sentences {
    buffer: String,
    thinking: bool,
    given: usize,
}

/// Shorter pieces sound chopped and cost a request each.
const SHORT: usize = 8;
const LONG: usize = 60;

impl Sentences {
    pub fn push(&mut self, text: &str) -> Vec<String> {
        self.buffer.push_str(text);
        self.cut(false)
    }

    /// Everything that is left.
    pub fn finish(&mut self) -> Vec<String> {
        self.cut(true)
    }

    fn cut(&mut self, all: bool) -> Vec<String> {
        // Reasoning is never spoken. Its marks may arrive in pieces.
        loop {
            if self.thinking {
                let Some(end) = self.buffer.find("</think>") else {
                    if all {
                        self.buffer.clear();
                    }
                    return Vec::new();
                };
                self.buffer.drain(..end + "</think>".len());
                self.thinking = false;
            }
            match self.buffer.find("<think>") {
                Some(0) => {
                    self.buffer.drain(.."<think>".len());
                    self.thinking = true;
                }
                _ => break,
            }
        }
        if !all && "<think>".starts_with(self.buffer.trim_start()) && !self.buffer.trim_start().is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        while let Some(end) = self.boundary() {
            let rest = self.buffer.split_off(end);
            out.push(std::mem::replace(&mut self.buffer, rest));
        }
        if all && !self.buffer.is_empty() {
            out.push(std::mem::take(&mut self.buffer));
        }
        let out: Vec<String> = out.iter().map(|s| tidy(s)).filter(|s| !s.is_empty()).collect();
        self.given += out.len();
        out
    }

    /// Where the next sentence ends, once that is certain.
    fn boundary(&self) -> Option<usize> {
        let mut count = 0;
        let mut comma = None;
        let mut stopped = false;
        let mut chars = self.buffer.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            count += !is_mark(c) as usize;
            let next = chars.peek().map(|(_, c)| *c);
            let end = at + c.len_utf8();
            let closes = |c: char| matches!(c, '”' | '’' | '」' | '』' | '）' | '》' | '。' | '！' | '？' | '…');
            stopped = match c {
                '。' | '！' | '？' | '；' | '\n' | '…' => true,
                // “3.5” and “U.S.” go on; a sentence is followed by a space.
                '.' | '!' | '?' | ';' => next.is_some_and(char::is_whitespace),
                // Closing quotes belong to the sentence they end.
                _ => stopped && closes(c),
            };
            if stopped && count >= SHORT && next.is_some_and(|n| !closes(n)) {
                return Some(end);
            }
            if matches!(c, '，' | '、' | '：') && count >= SHORT {
                comma = Some(end);
            }
            // The first words should be heard soon, and very long sentences
            // are taken in two breaths.
            let patience = if self.given == 0 { LONG / 2 } else { LONG };
            if count >= patience
                && let Some(end) = comma
            {
                return Some(end);
            }
        }
        None
    }
}

/// Markdown that would be read out or shown literally, and little pictures
/// that no voice can say and no screen has.
fn is_mark(c: char) -> bool {
    matches!(c, '*' | '#' | '`' | '\u{200d}' | '\u{20e3}' | '\u{fe0f}')
        || matches!(c, '\u{2600}'..='\u{27bf}' | '\u{2b00}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}')
}

/// The text without marks and pictures.
pub fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for c in text.chars().filter(|c| !is_mark(*c)) {
        // “祝你快乐 🎄。” leaves no space behind.
        if matches!(c, '。' | '，' | '！' | '？' | '；' | '：') {
            plain.truncate(plain.trim_end_matches(' ').len());
        }
        plain.push(c);
    }
    plain
}

/// Remove Markdown marks, surrounding space and lines without any words.
fn tidy(text: &str) -> String {
    let plain = plain(text);
    let lines: Vec<&str> = plain.lines().map(str::trim).filter(|l| l.chars().any(char::is_alphanumeric)).collect();
    lines.join("\n")
}

/// Put sentences back together for the panel.
pub fn join(text: &mut String, sentence: &str) {
    if let (Some(last), Some(first)) = (text.chars().last(), sentence.chars().next()) {
        if last.is_alphanumeric() {
            text.push('\n');
        } else if last.is_ascii() && first.is_ascii() {
            text.push(' ');
        }
    }
    text.push_str(sentence);
}

/// Cut a finished answer the same way.
pub fn sentences(text: &str) -> Vec<String> {
    if chars(text) <= LONG / 2 {
        return vec![text.trim().to_string()].into_iter().filter(|s| !s.is_empty()).collect();
    }
    let mut cutter = Sentences::default();
    let mut out = cutter.push(text);
    out.extend(cutter.finish());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parts: &[&str]) -> Vec<String> {
        let mut cutter = Sentences::default();
        let mut out: Vec<String> = parts.iter().flat_map(|p| cutter.push(p)).collect();
        out.extend(cutter.finish());
        out
    }

    #[test]
    fn sentences_are_cut_once_complete() {
        assert_eq!(
            feed(&["今天上海多云，", "气温十八度。", "出门记得", "带伞。"]),
            ["今天上海多云，气温十八度。", "出门记得带伞。"]
        );
        assert_eq!(feed(&["好。", "没问题，我来帮你查。再见"]), ["好。没问题，我来帮你查。", "再见"]);
        assert_eq!(feed(&["圆周率约为3.14159，这是常识。对吧？"]), ["圆周率约为3.14159，这是常识。", "对吧？"]);
        assert_eq!(feed(&["他说：“今天真的很开心。”然后走了。"]), ["他说：“今天真的很开心。”", "然后走了。"]);
        assert_eq!(
            feed(&["This is version 1.2 of it. It works well."]),
            ["This is version 1.2 of it.", "It works well."]
        );
    }

    #[test]
    fn reasoning_and_marks_are_left_out() {
        assert_eq!(
            feed(&["<thi", "nk>先想一想。再想想。</th", "ink>**答案**是四十二，没有错。"]),
            ["答案是四十二，没有错。"]
        );
        assert_eq!(feed(&["<think>没有结束"]), Vec::<String>::new());
        assert_eq!(feed(&["# 标题\n\n---\n内容"]), ["标题", "内容"]);
        assert_eq!(feed(&["晚安，做个好梦 🌙。祝你圣诞快乐 🎄！❤️"]), ["晚安，做个好梦。", "祝你圣诞快乐！"]);
    }

    #[test]
    fn sentences_join_like_the_original() {
        let whole = |parts: &[&str]| {
            parts.iter().fold(String::new(), |mut text, part| {
                join(&mut text, part);
                text
            })
        };
        assert_eq!(whole(&["今天多云。", "记得带伞。"]), "今天多云。记得带伞。");
        assert_eq!(whole(&["It is late.", "Good night."]), "It is late. Good night.");
        assert_eq!(whole(&["标题", "内容"]), "标题\n内容");
    }

    #[test]
    fn the_first_long_sentence_starts_early() {
        let long = "这是一个很长很长的开头句子，它在前面有一个逗号，后面还有许多许多许多许多许多许多文字没有写完";
        let mut cutter = Sentences::default();
        let first = cutter.push(long);
        assert!(first.len() == 1 && first[0].ends_with('，'), "{first:?}");
    }

    #[test]
    fn finished_answers() {
        assert_eq!(sentences("短回答。"), ["短回答。"]);
        assert_eq!(sentences("  "), Vec::<String>::new());
        let long = "第一句话说明了情况。第二句话给出了更多的细节和解释。第三句话是最后的总结与建议。";
        assert_eq!(sentences(long).concat(), long);
        assert_eq!(sentences(long).len(), 3);
    }

    #[test]
    fn tool_calls_are_joined() {
        let mut c = Collector::default();
        c.add(&json!({"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "get", "arguments": "{\"a\""}}]}));
        c.add(&json!({"tool_calls": [{"index": 0, "function": {"arguments": ":1}"}}], "reasoning_content": "r"}));
        let m = c.message();
        assert_eq!((m.calls.len(), m.reasoning.as_str()), (1, "r"));
        assert_eq!(super::super::parse_choice(&m.calls[0]["function"]).unwrap().arguments["a"], 1);
        let mut c = Collector::default();
        assert_eq!(
            c.add(&json!({"content": "hi", "tool_calls": [{"function": {"name": "x", "arguments": {}}}]})),
            "hi"
        );
        assert_eq!(c.message().calls.len(), 1);
    }
}
