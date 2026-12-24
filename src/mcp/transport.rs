//! A small MCP client.
//!
//! Speaks the Streamable HTTP, legacy SSE and stdio transports. Errors carry
//! fixed messages only, never text a service sent.

use std::collections::{HashSet, VecDeque};
use std::process::Stdio;
use std::time::Duration;

use log::debug;
use reqwest::header::HeaderMap;
use reqwest::{Client, Response};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use url::Url;

use crate::http::Http;
use crate::urls;
use crate::util::{Fail, Res, clip, mcp};

/// A program may have to be downloaded before it starts for the first time.
const FIRST_START: Duration = Duration::from_secs(90);
const PATIENCE: Duration = Duration::from_secs(30);
const MAX_TOOLS: usize = 128;
const MAX_PAGES: usize = 16;
const MAX_RESULT: usize = 6000;
const MAX_MESSAGE: usize = 4 * 1024 * 1024;
const PROTOCOL: &str = "2025-06-18";

const NO_CONTACT: &str = "连接不上这个服务，请检查网址和网络。";
const NO_PROGRAM: &str = "程序没有正常启动。请在终端里运行一次同样的命令，看看它提示什么。";

/// How to reach a service. Mirrors the stored connection object.
#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Stdio { command: String, args: Vec<String>, env: Vec<(String, String)> },
    Http { url: String, headers: Vec<(String, String)>, sse: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    pub read_only: bool,
    /// The service says that this tool changes something.
    pub changes: bool,
}

// There is only one of these for each open service.
#[allow(clippy::large_enum_variant)]
enum Wire {
    Stdio {
        _process: Child,
        input: ChildStdin,
        output: BufReader<ChildStdout>,
    },
    Http {
        client: Client,
        headers: HeaderMap,
        url: String,
        session: Option<String>,
        ready: bool,
        queue: VecDeque<Value>,
    },
    Sse {
        client: Client,
        headers: HeaderMap,
        endpoint: String,
        events: Events,
    },
}

pub struct Session {
    wire: Wire,
    next: u64,
    /// The service answered everything so far, even if with an error.
    usable: bool,
}

fn broken() -> Fail {
    Fail::Mcp(NO_CONTACT.into())
}

/// Load the list of tools with a connection of its own.
pub async fn discover(http: &Http, connection: &Connection) -> Res<Vec<Tool>> {
    let program = matches!(connection, Connection::Stdio { .. });
    let work = async {
        let mut session = Session::open(http, connection).await?;
        let mut tools: Vec<Tool> = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = cursor.as_ref().map_or(json!({}), |c| json!({"cursor": c}));
            let page = session.request("tools/list", params).await?;
            for row in page["tools"].as_array().ok_or_else(broken)? {
                let text = row.to_string();
                if redact(connection, &text) != text {
                    return mcp("工具的说明里含有你的密钥，已拒绝使用这个服务。");
                }
                tools.extend(parse_tool(row));
            }
            let next = page["nextCursor"].as_str().filter(|c| !c.is_empty());
            match next.filter(|next| tools.len() < MAX_TOOLS && seen.insert(next.to_string())) {
                Some(next) => cursor = Some(next.to_string()),
                None => break,
            }
        }
        tools.truncate(MAX_TOOLS);
        session.close().await;
        Ok(tools)
    };
    let patience = if program { FIRST_START } else { PATIENCE };
    let result = tokio::time::timeout(patience, work).await.unwrap_or_else(|_| mcp("服务太久没有响应。"));
    result.map_err(|e| if program && e == broken() { Fail::Mcp(NO_PROGRAM.into()) } else { e })
}

/// `None` for a definition no model could work with.
fn parse_tool(row: &Value) -> Option<Tool> {
    let name = row["name"].as_str().filter(|n| !n.is_empty() && n.chars().count() <= 128)?;
    if row.to_string().len() > 32 * 1024 {
        return None;
    }
    let about = &row["annotations"];
    Some(Tool {
        name: name.to_string(),
        description: clip(row["description"].as_str().unwrap_or(""), 600).to_string(),
        schema: row["inputSchema"].clone(),
        read_only: about["readOnlyHint"] == true,
        changes: about["readOnlyHint"] == false || (about["destructiveHint"] == true && about["readOnlyHint"] != true),
    })
}

/// Replace credentials a service might echo.
fn redact(connection: &Connection, text: &str) -> String {
    let mut secrets: Vec<&str> = Vec::new();
    match connection {
        Connection::Stdio { env, .. } => secrets.extend(env.iter().map(|(_, v)| v.as_str()).filter(|v| v.len() >= 6)),
        Connection::Http { url, headers, .. } => {
            secrets
                .extend(headers.iter().map(|(_, v)| v.strip_prefix("Bearer ").unwrap_or(v)).filter(|v| v.len() >= 6));
            // Some services put the key into the address.
            if let Some(parts) = urls::Parts::split(url) {
                secrets.extend(parts.path.split('/').filter(|s| s.len() >= 20));
                let values = parts.query.into_iter().flat_map(|q| q.split('&')).filter_map(|p| p.split_once('='));
                secrets.extend(values.map(|(_, v)| v).filter(|v| v.len() >= 12));
            }
        }
    }
    secrets.iter().filter(|s| !s.is_empty()).fold(text.to_string(), |t, s| t.replace(s, "[已隐藏]"))
}

impl Session {
    pub async fn open(http: &Http, connection: &Connection) -> Res<Self> {
        let work = Self::connect(http, connection);
        tokio::time::timeout(PATIENCE, work).await.unwrap_or_else(|_| mcp("服务太久没有响应。"))
    }

    pub async fn ping(&mut self) -> Res<()> {
        let work = self.request("ping", json!({}));
        tokio::time::timeout(Duration::from_secs(4), work).await.map_err(|_| broken())?.map(drop)
    }

    pub fn is_usable(&self) -> bool {
        self.usable
    }

    /// Call a tool and return its text or structured data.
    pub async fn call(&mut self, connection: &Connection, name: &str, arguments: &Map<String, Value>) -> Res<String> {
        let work = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        let result = match tokio::time::timeout(PATIENCE, work).await {
            Ok(result) => result?,
            Err(_) => {
                self.usable = false;
                return mcp("工具太久没有返回结果。");
            }
        };
        let texts = || {
            let parts = result["content"].as_array().into_iter().flatten();
            let texts: Vec<&str> = parts.filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect();
            texts.join("\n").trim().to_string()
        };
        let text =
            if result["structuredContent"].is_null() { texts() } else { result["structuredContent"].to_string() };
        let text = redact(connection, &text);
        if result["isError"] == true {
            let reason = clip(&text, 300);
            return mcp(if reason.is_empty() {
                "工具执行失败。".to_string()
            } else {
                format!("工具执行失败：{reason}")
            });
        }
        if text.is_empty() {
            return Ok("完成".into());
        }
        let short = clip(&text, MAX_RESULT);
        Ok(if short.len() < text.len() { format!("{}…", clip(short, MAX_RESULT - 1)) } else { text })
    }

    async fn connect(http: &Http, connection: &Connection) -> Res<Self> {
        let wire = match connection {
            Connection::Stdio { command, args, env } => start_process(command, args, env)?,
            Connection::Http { url, headers, sse } => {
                let mut all = HeaderMap::new();
                for (name, value) in headers {
                    let mut value: reqwest::header::HeaderValue = value.parse().map_err(|_| broken())?;
                    value.set_sensitive(true);
                    let name: reqwest::header::HeaderName = name.parse().map_err(|_| broken())?;
                    all.insert(name, value);
                }
                let client = if urls::is_own_network(url) { http.lan() } else { http.web() }.clone();
                if *sse {
                    open_sse(client, all, url).await?
                } else {
                    Wire::Http {
                        client,
                        headers: all,
                        url: url.clone(),
                        session: None,
                        ready: false,
                        queue: VecDeque::new(),
                    }
                }
            }
        };
        let mut session = Self { wire, next: 0, usable: true };
        let hello = json!({"protocolVersion": PROTOCOL, "capabilities": {},
                           "clientInfo": {"name": "paper-agent", "version": env!("CARGO_PKG_VERSION")}});
        let reply = session.request("initialize", hello).await?;
        if !reply["protocolVersion"].is_string() {
            return Err(broken());
        }
        if let Wire::Http { ready, .. } = &mut session.wire {
            *ready = true;
        }
        session.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;
        Ok(session)
    }

    async fn request(&mut self, method: &str, params: Value) -> Res<Value> {
        // Until the answer is here, nobody knows what comes next.
        self.usable = false;
        self.next += 1;
        let id = self.next;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await?;
        // A chatty service may interleave notifications and its own requests.
        for _ in 0..1000 {
            let mut message = self.receive().await?;
            if message.get("method").is_some() {
                if let Some(theirs) = message.get("id").filter(|v| !v.is_null()).cloned() {
                    let answer = if message["method"] == "ping" {
                        json!({"jsonrpc": "2.0", "id": theirs, "result": {}})
                    } else {
                        json!({"jsonrpc": "2.0", "id": theirs, "error": {"code": -32601, "message": "not supported"}})
                    };
                    self.send(&answer).await?;
                }
                continue;
            }
            if message["id"].as_u64() == Some(id) {
                self.usable = true;
                if message.get("error").is_some() {
                    debug!("MCP error code {}", message["error"]["code"]);
                    return mcp("服务报告了错误，请检查参数或稍后再试。");
                }
                return Ok(message["result"].take());
            }
        }
        Err(broken())
    }

    async fn send(&mut self, message: &Value) -> Res<()> {
        match &mut self.wire {
            Wire::Stdio { input, .. } => {
                let line = format!("{message}\n");
                input.write_all(line.as_bytes()).await.map_err(|_| broken())?;
                input.flush().await.map_err(|_| broken())
            }
            Wire::Sse { client, headers, endpoint, .. } => {
                let request = client.post(endpoint.as_str()).headers(headers.clone());
                let request = request.header("Content-Type", "application/json");
                let response = request.body(message.to_string()).send().await.map_err(|_| broken())?;
                accepted(&response)
            }
            Wire::Http { client, headers, url, session, ready, queue } => {
                let mut request = client
                    .post(url.as_str())
                    .headers(headers.clone())
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json, text/event-stream");
                if let Some(id) = session.as_deref() {
                    request = request.header("Mcp-Session-Id", id);
                }
                if *ready {
                    request = request.header("MCP-Protocol-Version", PROTOCOL);
                }
                let response = request.body(message.to_string()).send().await.map_err(|_| broken())?;
                accepted(&response)?;
                if let Some(id) = response.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
                    *session = Some(id.to_string());
                }
                if message.get("id").is_none() || message.get("method").is_none() {
                    return Ok(());
                }
                let kind = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
                if kind.starts_with("text/event-stream") {
                    let mut events = Events::new(response);
                    while let Some((_, data)) = events.next().await? {
                        let value: Value = serde_json::from_str(&data).map_err(|_| broken())?;
                        let done = value.get("id") == message.get("id") && value.get("method").is_none();
                        queue.push_back(value);
                        if done {
                            break;
                        }
                    }
                } else {
                    let raw = crate::http::body(response, MAX_MESSAGE).await.map_err(|_| broken())?;
                    match serde_json::from_slice(&raw).map_err(|_| broken())? {
                        Value::Array(list) => queue.extend(list),
                        value => queue.push_back(value),
                    }
                }
                Ok(())
            }
        }
    }

    async fn receive(&mut self) -> Res<Value> {
        match &mut self.wire {
            Wire::Stdio { output, .. } => loop {
                let mut line = String::new();
                let read = tokio::io::AsyncReadExt::take(&mut *output, MAX_MESSAGE as u64).read_line(&mut line).await;
                if read.map_err(|_| broken())? == 0 {
                    return Err(broken());
                }
                // Some programs print other text before they start talking.
                if let Ok(value) = serde_json::from_str::<Value>(line.trim())
                    && value.is_object()
                {
                    return Ok(value);
                }
            },
            Wire::Http { queue, .. } => queue.pop_front().ok_or_else(broken),
            Wire::Sse { events, .. } => loop {
                let (kind, data) = events.next().await?.ok_or_else(broken)?;
                if kind == "message" {
                    return serde_json::from_str(&data).map_err(|_| broken());
                }
            },
        }
    }

    async fn close(self) {
        if let Wire::Http { client, headers, url, session: Some(id), .. } = self.wire {
            // Freeing the session early is a courtesy; nobody waits for it.
            tokio::spawn(async move {
                let request = client.delete(url).headers(headers).header("Mcp-Session-Id", id);
                let request = request.timeout(Duration::from_secs(3));
                let _ = request.send().await;
            });
        }
    }
}

fn accepted(response: &Response) -> Res<()> {
    match response.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => mcp("服务拒绝了访问，请检查密钥。"),
        300..=399 => mcp("服务跳转到了别的网址，请填写最终的网址。"),
        404 => mcp("这个网址上没有服务（404），请检查网址。"),
        _ => Err(broken()),
    }
}

fn start_process(command: &str, args: &[String], env: &[(String, String)]) -> Res<Wire> {
    let mut launch = Command::new(command);
    launch.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).env_clear();
    // Only harmless variables are inherited; credentials must be configured.
    let inherited: &[&str] = if cfg!(windows) {
        &[
            "APPDATA",
            "HOMEDRIVE",
            "HOMEPATH",
            "LOCALAPPDATA",
            "PATH",
            "PATHEXT",
            "PROCESSOR_ARCHITECTURE",
            "SYSTEMDRIVE",
            "SYSTEMROOT",
            "TEMP",
            "USERNAME",
            "USERPROFILE",
        ]
    } else {
        &["HOME", "LANG", "LOGNAME", "PATH", "SHELL", "TERM", "USER"]
    };
    launch.envs(inherited.iter().filter_map(|n| Some((n, std::env::var_os(n)?))));
    // `npx` looks for `node` beside itself, which a desktop's path may lack.
    if let Some(folder) = std::path::Path::new(command).parent() {
        let known = std::env::var_os("PATH").unwrap_or_default();
        let folders = [folder.to_path_buf()].into_iter().chain(std::env::split_paths(&known));
        if let Ok(path) = std::env::join_paths(folders) {
            launch.env("PATH", path);
        }
    }
    launch.envs(env.iter().map(|(k, v)| (k, v)));
    #[cfg(windows)]
    launch.creation_flags(0x0800_0000);
    let mut process = launch.spawn().map_err(|e| {
        Fail::Mcp(if e.kind() == std::io::ErrorKind::NotFound {
            "找不到这个程序，请确认它已经安装。".into()
        } else {
            NO_CONTACT.into()
        })
    })?;
    let (Some(input), Some(output)) = (process.stdin.take(), process.stdout.take()) else { return Err(broken()) };
    Ok(Wire::Stdio { _process: process, input, output: BufReader::new(output) })
}

async fn open_sse(client: Client, headers: HeaderMap, url: &str) -> Res<Wire> {
    let request = client.get(url).headers(headers.clone()).header("Accept", "text/event-stream");
    let response = request.send().await.map_err(|_| broken())?;
    accepted(&response)?;
    let mut events = Events::new(response);
    let base = Url::parse(url).map_err(|_| broken())?;
    while let Some((kind, data)) = events.next().await? {
        if kind == "endpoint" {
            let endpoint = base.join(data.trim()).map_err(|_| broken())?;
            if endpoint.origin() != base.origin() {
                return mcp("服务跳转到了别的网址，已经停止连接。");
            }
            return Ok(Wire::Sse { client, headers, endpoint: endpoint.to_string(), events });
        }
    }
    Err(broken())
}

/// Server-sent events of one response.
pub struct Events {
    response: Response,
    buffer: Vec<u8>,
    total: usize,
}

impl Events {
    pub fn new(response: Response) -> Self {
        Self { response, buffer: Vec::new(), total: 0 }
    }

    /// The next event as (type, data).
    pub async fn next(&mut self) -> Res<Option<(String, String)>> {
        loop {
            if let Some(event) = take_event(&mut self.buffer) {
                if !event.1.is_empty() {
                    return Ok(Some(event));
                }
                continue;
            }
            match self.response.chunk().await.map_err(|_| broken())? {
                Some(chunk) => {
                    self.total += chunk.len();
                    if self.total > MAX_MESSAGE {
                        return Err(broken());
                    }
                    self.buffer.extend_from_slice(&chunk);
                }
                None => {
                    if self.buffer.is_empty() {
                        return Ok(None);
                    }
                    self.buffer.extend_from_slice(b"\n\n");
                }
            }
        }
    }
}

/// Cut one complete event off the front of `buffer`.
fn take_event(buffer: &mut Vec<u8>) -> Option<(String, String)> {
    let mut start = 0;
    let (mut kind, mut data) = (String::from("message"), Vec::new());
    while let Some(length) = buffer[start..].iter().position(|b| *b == b'\n') {
        let line = String::from_utf8_lossy(&buffer[start..start + length]);
        let line = line.trim_end_matches('\r');
        start += length + 1;
        if line.is_empty() {
            buffer.drain(..start);
            return Some((kind, data.join("\n")));
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => kind = value.to_string(),
            "data" => data.push(value.to_string()),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_cut_at_blank_lines() {
        let mut buffer =
            b": hi\r\nevent: endpoint\r\ndata: /m?x=1\r\n\r\ndata: {\"a\":\ndata: 1}\n\ndata: par".to_vec();
        assert_eq!(take_event(&mut buffer), Some(("endpoint".into(), "/m?x=1".into())));
        assert_eq!(take_event(&mut buffer), Some(("message".into(), "{\"a\":\n1}".into())));
        assert_eq!(take_event(&mut buffer), None);
        assert_eq!(buffer, b"data: par");
    }

    #[test]
    fn credentials_are_hidden() {
        let http = Connection::Http {
            url: "https://x.org/abcdefghijklmnopqrstuvwxyz/mcp?key=0123456789abcdef".into(),
            headers: vec![("Authorization".into(), "Bearer tok-123".into())],
            sse: false,
        };
        let text = "tok-123 abcdefghijklmnopqrstuvwxyz 0123456789abcdef";
        assert_eq!(redact(&http, text), "[已隐藏] [已隐藏] [已隐藏]");
        let local = Connection::Stdio {
            command: "x".into(),
            args: vec![],
            env: vec![("A".into(), "short".into()), ("B".into(), "longer-secret".into())],
        };
        assert_eq!(redact(&local, "short longer-secret"), "short [已隐藏]");
    }
}
