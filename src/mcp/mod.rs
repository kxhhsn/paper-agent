//! Tools of other programs and services (MCP): which exist, which of them the
//! assistant may use, and how to call them.
//!
//! Programs can only be registered from this computer. A service is used with
//! the tools it had when they were last loaded, never with new ones the user
//! has not seen.

pub mod schema;
pub mod transport;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::debug;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::Mutex as Turn;

use crate::http::Http;
use crate::paths::{self, Paths};
use crate::urls;
use crate::util::{self, Fail, Res, chars, clip, mcp, printable};
use transport::{Connection, Session};

const MAX_SERVICES: usize = 32;
/// More tools than this confuse a model and make every question slower.
const MAX_TOOLS: usize = 40;
const MAX_DEFINITIONS: usize = 48_000;
/// An open connection is kept this long after its last use.
const KEEP_OPEN: Duration = Duration::from_secs(300);
/// Before an older connection is used, it has to answer a ping.
const FRESH: Duration = Duration::from_secs(20);

/// What is remembered about a service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    /// Identifies the start parameters of a program.
    #[serde(skip_serializing_if = "String::is_empty")]
    fingerprint: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    connection: Option<Stored>,
    catalog: BTreeMap<String, Published>,
    allowed: Vec<String>,
    enabled: bool,
    status: String,
    /// The last attempt to load the tools failed.
    failed: bool,
    #[serde(skip)]
    process: Option<Connection>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Published {
    description: String,
    schema: Value,
    read_only: bool,
    /// The service itself says that this changes something.
    changes: bool,
}

/// Address of a web service, as saved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    url: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<String, String>,
    /// `streamable` or `sse`; found out when the tools are loaded.
    wire: String,
    // Version 1.0 kept one credential like this.
    #[serde(skip_serializing)]
    token: String,
    #[serde(skip_serializing)]
    auth: String,
}

impl Stored {
    fn upgraded(mut self) -> Self {
        if !self.token.is_empty() {
            let (name, value) = match self.auth.as_str() {
                "x-api-key" => ("X-API-Key", self.token.clone()),
                "api-key" => ("API-Key", self.token.clone()),
                "context7_api_key" => ("CONTEXT7_API_KEY", self.token.clone()),
                _ => ("Authorization", format!("Bearer {}", self.token)),
            };
            self.headers.insert(name.into(), value);
            self.token.clear();
        }
        self
    }
}

type Servers = Vec<(String, Entry)>;

impl Entry {
    fn target(&self) -> Res<Connection> {
        if let Some(process) = &self.process {
            return Ok(process.clone());
        }
        let c = self.connection.as_ref().ok_or_else(|| Fail::Mcp("这个服务没有保存地址。".into()))?;
        Ok(Connection::Http {
            url: c.url.clone(),
            headers: c.headers.clone().into_iter().collect(),
            sse: c.wire == "sse",
        })
    }
}

struct Bound {
    definition: Value,
    server: String,
    tool: String,
}

/// An open connection and when it was last used.
struct Open {
    target: Connection,
    session: Session,
    used: Instant,
}

pub struct Manager {
    http: Arc<Http>,
    settings: PathBuf,
    hosts: PathBuf,
    salt: String,
    statuses: Mutex<HashMap<String, String>>,
    open: Turn<HashMap<String, Arc<Turn<Option<Open>>>>>,
    writing: Mutex<()>,
}

fn read(path: &Path) -> Res<Map<String, Value>> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let bad = || Fail::Mcp(format!("无法读取 {name}，请检查文件的内容和权限。"));
    match fs::read(path) {
        Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(bad()),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
        Err(_) => Err(bad()),
    }
}

/// A service the user asked to add.
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    name: String,
    target: Target,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Web { url: String, headers: BTreeMap<String, String>, sse: bool },
    Program { command: String, args: Vec<String>, env: BTreeMap<String, String> },
}

impl Manager {
    pub fn new(http: Arc<Http>, paths: &Paths) -> Self {
        Self {
            http,
            settings: paths.mcp_settings(),
            hosts: paths.mcp_servers(),
            salt: util::random_hex(32),
            statuses: Mutex::default(),
            open: Turn::default(),
            writing: Mutex::new(()),
        }
    }

    /// Everything that is registered now.
    fn servers(&self) -> Res<Servers> {
        let saved = read(&self.settings)?;
        let entry = |key: &str| {
            let entry = saved.get(key).and_then(|v| serde_json::from_value::<Entry>(v.clone()).ok());
            entry.map(|mut e| {
                e.connection = e.connection.map(Stored::upgraded);
                e
            })
        };
        let mut servers = Servers::new();
        let programs = read(&self.hosts)?;
        for (name, item) in programs.get("mcpServers").and_then(Value::as_object).into_iter().flatten() {
            // Files are shared with other programs; skip what is not a program.
            let Some(Target::Program { command, args, env }) = read_target(item) else { continue };
            let identity = json!({"args": args, "command": command, "env": env, "transport": "stdio"});
            let fingerprint = util::sha256_hex(identity.to_string().as_bytes());
            let key = format!("host_{name}");
            // Changed start parameters revoke earlier permissions.
            let known = entry(&key).filter(|old| old.fingerprint == fingerprint).unwrap_or_default();
            let process = Connection::Stdio { command, args, env: env.into_iter().collect() };
            let entry = Entry { name: name.clone(), fingerprint, process: Some(process), connection: None, ..known };
            servers.push((key, entry));
        }
        for key in saved.keys().filter(|key| key.starts_with("http_")) {
            if let Some(entry) = entry(key).filter(|e| e.connection.is_some()) {
                servers.push((key.clone(), entry));
            }
        }
        Ok(servers)
    }

    fn save(&self, servers: &Servers) -> Res<()> {
        let kept: Map<String, Value> = servers
            .iter()
            .filter(|(key, e)| key.starts_with("http_") || !e.catalog.is_empty() || !e.status.is_empty())
            .map(|(key, e)| {
                let mut entry = e.clone();
                if e.process.is_some() {
                    entry.name.clear();
                }
                (key.clone(), json!(entry))
            })
            .collect();
        util::write_private(&self.settings, Value::Object(kept).to_string().as_bytes())
            .map_err(|_| Fail::Mcp("无法保存工具设置，请检查磁盘空间和文件权限。".into()))
    }

    /// Change one service. The file is read again, because loading tools takes
    /// time in which others may have been changed.
    fn update(&self, key: &str, change: impl FnOnce(&mut Entry) -> Res<()>) -> Res<()> {
        let _writing = self.writing.lock();
        let mut servers = self.servers()?;
        let entry = servers.iter_mut().find(|(k, _)| k == key).map(|(_, e)| e);
        change(entry.ok_or_else(|| Fail::Mcp("这个服务已经被删除。".into()))?)?;
        self.save(&servers)
    }

    fn public(&self, servers: &Servers) -> Value {
        let statuses = self.statuses.lock();
        let used = self.bindings(servers);
        let list: Vec<Value> = servers
            .iter()
            .map(|(key, e)| {
                let place = match (&e.connection, &e.process) {
                    // The rest of the address may contain a credential.
                    (Some(c), _) => urls::Parts::split(&c.url).map_or(String::new(), |p| p.netloc.to_string()),
                    (_, Some(Connection::Stdio { command, args, .. })) => {
                        let program = Path::new(command).file_name().unwrap_or_default().to_string_lossy();
                        let first = args.iter().find(|a| !a.starts_with('-')).map(String::as_str).unwrap_or("");
                        format!("{program} {first}").trim().to_string()
                    }
                    _ => String::new(),
                };
                json!({
                    "id": key, "name": e.name, "program": e.process.is_some(), "place": place, "enabled": e.enabled,
                    "keys": e.connection.as_ref().map(|c| c.headers.keys().collect::<Vec<_>>()),
                    "tools": e.catalog.iter().map(|(name, t)| json!({"name": name, "description": t.description,
                        "read_only": t.read_only, "changes": t.changes, "on": e.allowed.contains(name),
                        "used": used.iter().any(|(_, b)| b.server == *key && b.tool == *name)})).collect::<Vec<_>>(),
                    "failed": e.failed, "status": e.status, "last": statuses.get(key),
                })
            })
            .collect();
        json!({"services": list, "limit": MAX_TOOLS})
    }

    pub fn list(&self) -> Res<Value> {
        Ok(self.public(&self.servers()?))
    }

    /// Handle a request of the control page. Only a page on this computer
    /// (`local`) may register programs.
    pub async fn manage(&self, data: &Value, local: bool) -> Res<Value> {
        let id = data["id"].as_str().unwrap_or("");
        let on = data["on"] == true;
        match data["operation"].as_str().unwrap_or("") {
            "add" => {
                let wanted = understand(data["text"].as_str().unwrap_or(""), data["name"].as_str().unwrap_or(""))?;
                let key = data["key"].as_str().unwrap_or("").trim();
                let added = self.add(wanted, key, local)?;
                futures_util::future::join_all(added.iter().map(|id| self.load(id))).await;
            }
            "edit" => {
                self.edit(id, data)?;
                self.load(id).await;
            }
            "load" => self.load(id).await,
            "enable" => self.update(id, |e| {
                e.enabled = on;
                Ok(())
            })?,
            "allow" => {
                let tool = data["tool"].as_str().unwrap_or("");
                self.update(id, |e| {
                    if !e.catalog.contains_key(tool) {
                        return mcp("这个工具已经不存在，请重新读取。");
                    }
                    e.allowed.retain(|t| t != tool);
                    if on {
                        e.allowed.push(tool.to_string());
                        e.allowed.sort();
                    }
                    Ok(())
                })?;
            }
            "delete" => self.delete(id, local)?,
            _ => return mcp("不支持此操作。"),
        }
        // End programs that are not used any more.
        if data["operation"] == "delete" || (data["operation"] == "enable" && !on) {
            self.open.lock().await.remove(id);
        }
        self.list()
    }

    fn add(&self, wanted: Vec<Wanted>, credential: &str, local: bool) -> Res<Vec<String>> {
        if !credential.is_empty() && !util::is_token(credential, 4096) {
            return mcp("密钥里不能有空格或中文。");
        }
        let _writing = self.writing.lock();
        let mut servers = self.servers()?;
        let mut programs = read(&self.hosts)?;
        let mut added = Vec::new();
        for Wanted { name, target } in wanted {
            if servers.len() + added.len() >= MAX_SERVICES {
                return mcp(format!("最多添加 {MAX_SERVICES} 个服务。"));
            }
            match target {
                Target::Web { url, mut headers, sse } => {
                    let url = urls::service(&url)?;
                    if !credential.is_empty() {
                        headers.insert("Authorization".into(), format!("Bearer {credential}"));
                    }
                    if servers.iter().any(|(_, e)| e.connection.as_ref().is_some_and(|c| c.url == url)) {
                        return mcp("这个服务已经添加过了。");
                    }
                    let wire = if sse { "sse" } else { "streamable" }.to_string();
                    let connection = Stored { url, headers, wire, ..Default::default() };
                    let key = format!("http_{}", util::random_hex(8));
                    servers.push((
                        key.clone(),
                        Entry { name, connection: Some(connection), enabled: true, ..Default::default() },
                    ));
                    added.push(key);
                }
                Target::Program { command, args, env } => {
                    if !local {
                        return mcp("出于安全考虑，只能在运行 Paper Agent 的电脑上添加本机程序。");
                    }
                    let command = locate(&command)
                        .ok_or_else(|| Fail::Mcp(format!("找不到程序 {command}，请先安装它，或填写完整路径。")))?;
                    let list = programs.entry("mcpServers").or_insert_with(|| json!({}));
                    let list = list.as_object_mut().ok_or_else(|| Fail::Mcp("本机程序的清单文件格式不对。".into()))?;
                    let mut unique = name.clone();
                    for n in 2.. {
                        if !list.contains_key(&unique) {
                            break;
                        }
                        unique = format!("{name} {n}");
                    }
                    let mut item = json!({"command": command, "args": args});
                    if !env.is_empty() {
                        item["env"] = json!(env);
                    }
                    list.insert(unique.clone(), item);
                    added.push(format!("host_{unique}"));
                }
            }
        }
        if added.iter().any(|key| key.starts_with("host_")) {
            util::write_json(&self.hosts, &programs).map_err(|_| Fail::Mcp("无法保存本机程序的清单。".into()))?;
            let fresh = self.servers()?;
            let new = |key: &String| fresh.iter().find(|(k, _)| k == key).cloned();
            for (key, mut entry) in added.iter().filter_map(new) {
                entry.enabled = true;
                entry.status = "正在读取工具…".into();
                servers.retain(|(k, _)| *k != key);
                servers.push((key, entry));
            }
        }
        self.save(&servers)?;
        Ok(added)
    }

    /// Change name, address or credential of a web service.
    fn edit(&self, id: &str, data: &Value) -> Res<()> {
        let name = data["name"].as_str().unwrap_or("").trim().to_string();
        if name.is_empty() || !printable(&name) || chars(&name) > 48 {
            return mcp("请填写 1 到 48 个字的服务名称。");
        }
        self.update(id, |e| {
            let Some(connection) = &mut e.connection else { return mcp("本机程序请删除后重新添加。") };
            let url = data["url"].as_str().unwrap_or("").trim();
            if !url.is_empty() {
                let url = urls::service(url)?;
                if url != connection.url {
                    // A credential never follows to another address, and the
                    // tools there are not the ones that were allowed.
                    *connection = Stored { url, wire: "streamable".into(), ..Default::default() };
                    (e.catalog, e.allowed) = Default::default();
                }
            }
            let key = data["key"].as_str().unwrap_or("").trim();
            if data["clear_key"] == true {
                connection.headers.clear();
            } else if !key.is_empty() {
                if !util::is_token(key, 4096) {
                    return mcp("密钥里不能有空格或中文。");
                }
                let header = connection.headers.keys().next().cloned().unwrap_or_else(|| "Authorization".into());
                let bearer = header.eq_ignore_ascii_case("authorization");
                let value = if bearer { format!("Bearer {key}") } else { key.to_string() };
                connection.headers.insert(header, value);
            }
            e.name = name;
            Ok(())
        })
    }

    fn delete(&self, id: &str, local: bool) -> Res<()> {
        let _writing = self.writing.lock();
        if let Some(name) = id.strip_prefix("host_") {
            if !local {
                return mcp("只能在运行 Paper Agent 的电脑上删除本机程序。");
            }
            let mut programs = read(&self.hosts)?;
            if let Some(list) = programs.get_mut("mcpServers").and_then(Value::as_object_mut) {
                list.remove(name);
            }
            util::write_json(&self.hosts, &programs).map_err(|_| Fail::Mcp("无法保存本机程序的清单。".into()))?;
        }
        let mut servers = self.servers()?;
        servers.retain(|(key, _)| key != id);
        self.statuses.lock().remove(id);
        self.save(&servers)
    }

    /// Ask a service for its tools and keep the answer.
    async fn load(&self, id: &str) {
        let found = self.discover(id).await;
        let now = jiff::ZonedDateTime::now().strftime("%m-%d %H:%M").to_string();
        let result = self.update(id, |e| {
            match found {
                Ok((tools, sse)) => {
                    // New tools are used unless they say that they change
                    // something. Known ones keep the user's decision.
                    let allowed = tools
                        .iter()
                        .filter(
                            |(name, t)| {
                                if e.catalog.contains_key(*name) { e.allowed.contains(name) } else { !t.changes }
                            },
                        )
                        .map(|(name, _)| name.clone());
                    e.allowed = allowed.collect();
                    e.status = if tools.is_empty() {
                        "服务没有提供工具".into()
                    } else {
                        format!("{now} 读取了 {} 个工具", tools.len())
                    };
                    e.catalog = tools;
                    e.failed = false;
                    if let Some(c) = &mut e.connection {
                        c.wire = if sse { "sse" } else { "streamable" }.into();
                    }
                }
                Err(error) => {
                    e.failed = true;
                    e.status = error.to_string();
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            debug!("{e}");
        }
        self.statuses.lock().remove(id);
        self.open.lock().await.remove(id);
    }

    async fn discover(&self, id: &str) -> Res<(BTreeMap<String, Published>, bool)> {
        let servers = self.servers()?;
        let entry = servers.iter().find(|(key, _)| key == id).map(|(_, e)| e);
        let target = entry.ok_or_else(|| Fail::Mcp("这个服务已经被删除。".into()))?.target()?;
        let Connection::Http { url, headers, sse } = target else {
            return Ok((catalog(transport::discover(&self.http, &target).await?)?, false));
        };
        // Users do not know which of the two protocols a service speaks.
        let mut first = None;
        for sse in [sse, !sse] {
            let target = Connection::Http { url: url.clone(), headers: headers.clone(), sse };
            match transport::discover(&self.http, &target).await {
                Ok(tools) => return Ok((catalog(tools)?, sse)),
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        Err(first.expect("two attempts were made"))
    }

    /// Enabled tools under names no service can influence or guess, as many
    /// as a model can handle.
    fn bindings(&self, servers: &Servers) -> Vec<(String, Bound)> {
        let mut result = Vec::new();
        let mut size = 0;
        for (key, entry) in servers.iter().filter(|(_, e)| e.enabled) {
            for name in &entry.allowed {
                let Some(tool) = entry.catalog.get(name) else { continue };
                let connection = entry.connection.as_ref().map(|c| json!([c.url, c.headers]));
                let identity = json!([self.salt, key, connection, entry.fingerprint, name, tool]);
                let suffix = &util::sha256_hex(identity.to_string().as_bytes())[..8];
                let slug: String = name
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
                    .collect();
                let alias = format!("mcp_{}_{suffix}", clip(&slug, 40));
                let definition = json!({"type": "function", "function": {
                    "name": alias, "description": format!("{} · {name} {}", entry.name, tool.description),
                    "parameters": tool.schema}});
                size += definition.to_string().len();
                if result.len() >= MAX_TOOLS || size > MAX_DEFINITIONS {
                    return result;
                }
                let bound = Bound { definition, server: key.clone(), tool: name.clone() };
                result.push((alias, bound));
            }
        }
        result
    }

    /// Tools a model may call. Problems here never block ordinary speech.
    pub fn available(&self) -> Vec<Value> {
        if !self.settings.exists() {
            return Vec::new();
        }
        let servers = self.servers().unwrap_or_default();
        self.bindings(&servers).into_iter().map(|(_, b)| b.definition).collect()
    }

    /// Call a tool. Permissions are read again, because they may have changed
    /// while a model was thinking.
    pub async fn invoke(&self, offered: &[Value], alias: &str, arguments: &Map<String, Value>) -> Res<String> {
        let servers = self.servers()?;
        let bound = self.bindings(&servers).into_iter().find(|(name, _)| name == alias).map(|(_, b)| b);
        let Some(bound) = bound.filter(|b| offered.contains(&b.definition)) else {
            return mcp("这个工具已经停用。");
        };
        if json!(arguments).to_string().len() > 16_384 {
            return mcp("工具的参数太长。");
        }
        if schema::valid(&bound.definition["function"]["parameters"], &json!(arguments)) == Some(false) {
            return mcp("工具的参数不完整或格式不对，请补充信息后再试。");
        }
        let entry = servers.iter().find(|(key, _)| *key == bound.server).map(|(_, e)| e).expect("bound service exists");
        let result = self.call(&bound.server, entry.target()?, &bound.tool, arguments).await;
        let now = jiff::ZonedDateTime::now().strftime("%H:%M:%S").to_string();
        let outcome = if result.is_ok() { "成功" } else { "失败" };
        self.statuses.lock().insert(bound.server, format!("{now} 调用 {} {outcome}", bound.tool));
        result
    }

    /// Use the open connection of a service, or open one. The call itself is
    /// never repeated, because the first attempt may have had an effect.
    async fn call(&self, key: &str, target: Connection, tool: &str, arguments: &Map<String, Value>) -> Res<String> {
        let slot = self.open.lock().await.entry(key.to_string()).or_default().clone();
        let mut slot = slot.lock().await;
        let mut known = slot.take().filter(|o| o.target == target);
        if let Some(open) = &mut known
            && open.used.elapsed() > FRESH
            && open.session.ping().await.is_err()
        {
            known = None;
        }
        let mut open = match known {
            Some(open) => open,
            None => {
                let session = Session::open(&self.http, &target).await?;
                Open { target: target.clone(), session, used: Instant::now() }
            }
        };
        let result = open.session.call(&target, tool, arguments).await;
        // After trouble the state of a connection is unknown.
        if result.is_ok() || open.session.is_usable() {
            open.used = Instant::now();
            *slot = Some(open);
        }
        result
    }

    /// Close connections that were not used for a while.
    pub async fn tidy(&self) {
        let mut open = self.open.lock().await;
        let mut stale = Vec::new();
        for (key, slot) in open.iter() {
            if let Ok(slot) = slot.try_lock()
                && slot.as_ref().is_none_or(|o| o.used.elapsed() > KEEP_OPEN)
            {
                stale.push(key.clone());
            }
        }
        for key in stale {
            open.remove(&key);
        }
    }
}

fn catalog(tools: Vec<transport::Tool>) -> Res<BTreeMap<String, Published>> {
    let mut result = BTreeMap::new();
    for tool in tools {
        // One odd tool is no reason to refuse all others.
        if !printable(&tool.name) || result.contains_key(&tool.name) {
            continue;
        }
        let schema =
            if tool.schema["type"] == "object" { tool.schema } else { json!({"type": "object", "properties": {}}) };
        let published =
            Published { description: tool.description, schema, read_only: tool.read_only, changes: tool.changes };
        result.insert(tool.name, published);
    }
    Ok(result)
}

// ------------------------------------------------------------- what to add

/// Read what the user pasted: an address, a command line, or the JSON that
/// services publish for other programs.
fn understand(text: &str, name: &str) -> Res<Vec<Wanted>> {
    let (text, name) = (text.trim(), clip(name.trim(), 48));
    if text.is_empty() || text.len() > 64 * 1024 {
        return mcp("请粘贴服务的网址、启动命令，或服务说明里给出的 JSON 配置。");
    }
    if text.starts_with(['{', '"']) {
        // Instructions often show only the inner part of the object.
        let value = serde_json::from_str::<Value>(text).or_else(|_| serde_json::from_str(&format!("{{{text}}}")));
        let Ok(value) = value else { return mcp("这段 JSON 不完整，请复制整段配置。") };
        return from_json(&value, name);
    }
    if text.contains("://") && !text.contains(char::is_whitespace) {
        let sse = text.split('?').next().unwrap_or("").trim_end_matches('/').ends_with("/sse");
        let target = Target::Web { url: text.into(), headers: BTreeMap::new(), sse };
        let name = if name.is_empty() { host_name(text) } else { name.to_string() };
        return Ok(vec![Wanted { name, target }]);
    }
    let mut words = split_command(text).into_iter();
    let mut env = BTreeMap::new();
    let mut command = words.next().unwrap_or_default();
    // `KEY=value npx …` sets a variable for the program.
    while let Some((key, value)) = command.split_once('=').filter(|(k, _)| is_variable(k)) {
        env.insert(key.to_string(), value.to_string());
        command = words.next().unwrap_or_default();
    }
    if command.is_empty() {
        return mcp("没有看懂这段内容。请粘贴网址、启动命令或 JSON 配置。");
    }
    let args: Vec<String> = words.collect();
    let name = if name.is_empty() { program_name(&command, &args) } else { name.to_string() };
    Ok(vec![Wanted { name, target: Target::Program { command, args, env } }])
}

fn is_variable(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
}

fn from_json(value: &Value, name: &str) -> Res<Vec<Wanted>> {
    let nothing = || Fail::Mcp("这段 JSON 里没有找到服务的网址或启动命令。".into());
    if let Some(target) = read_target(value) {
        let name = if name.is_empty() { target_name(&target) } else { name.to_string() };
        return Ok(vec![Wanted { name, target }]);
    }
    let list = ["mcpServers", "servers", "mcp"].iter().find_map(|k| value[k].as_object()).or(value.as_object());
    let list = list.ok_or_else(nothing)?;
    let read = |(key, item): (&String, &Value)| {
        let name = if list.len() == 1 && !name.is_empty() { name } else { key };
        let clean: String = name.chars().filter(|c| c.is_alphanumeric() || " _.-".contains(*c)).collect();
        Some(Wanted { name: clip(clean.trim(), 48).to_string(), target: read_target(item)? })
    };
    let found: Vec<Wanted> = list.iter().filter_map(read).filter(|w| !w.name.is_empty()).collect();
    if found.is_empty() { Err(nothing()) } else { Ok(found) }
}

/// One service of a JSON list, in any of the spellings that are in use.
fn read_target(item: &Value) -> Option<Target> {
    let texts = |v: &Value| -> BTreeMap<String, String> {
        let row = |(k, v): (&String, &Value)| {
            let text = v.as_str().map(str::to_string).or_else(|| v.is_number().then(|| v.to_string()))?;
            (!text.contains(['\0', '\n', '\r'])).then(|| (k.clone(), text))
        };
        v.as_object().into_iter().flatten().filter_map(row).collect()
    };
    if let Some(command) = item["command"].as_str().filter(|c| !c.trim().is_empty() && !c.contains('\0')) {
        let args = item["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string);
        return Some(Target::Program {
            command: command.trim().into(),
            args: args.collect(),
            env: texts(&item["env"]),
        });
    }
    let url = ["url", "serverUrl", "baseUrl", "httpUrl"].iter().find_map(|k| item[k].as_str())?.trim().to_string();
    let kind = ["type", "transport"].iter().find_map(|k| item[k].as_str()).unwrap_or("");
    let sse = kind == "sse"
        || (kind.is_empty() && url.split('?').next().unwrap_or("").trim_end_matches('/').ends_with("/sse"));
    let valid = |name: &str| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
    let mut headers = texts(&item["headers"]);
    headers.retain(|name, value| valid(name) && value.is_ascii());
    Some(Target::Web { url, headers, sse })
}

fn target_name(target: &Target) -> String {
    match target {
        Target::Web { url, .. } => host_name(url),
        Target::Program { command, args, .. } => program_name(command, args),
    }
}

fn host_name(url: &str) -> String {
    let host = urls::Parts::split(url).and_then(|p| p.host()).unwrap_or_default();
    let host = host.trim_start_matches("www.").trim_start_matches("mcp.").trim_start_matches("api.");
    clip(if host.is_empty() { "网络服务" } else { host }, 48).to_string()
}

/// `npx -y @scope/server-name` is called `server-name`.
fn program_name(command: &str, args: &[String]) -> String {
    let runner = ["npx", "uvx", "node", "python", "python3", "bunx", "docker", "uv"];
    let program = Path::new(command).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let package = args.iter().find(|a| !a.starts_with('-') && !["run", "exec"].contains(&a.as_str()));
    let name = match package.filter(|_| runner.contains(&program.as_str())) {
        Some(package) => {
            let last = package.rsplit(['/', '\\']).next().unwrap_or(package);
            last.split('@').next().filter(|n| !n.is_empty()).unwrap_or(last).to_string()
        }
        None => program,
    };
    let clean: String = name.chars().filter(|c| c.is_alphanumeric() || " _.-".contains(*c)).collect();
    clip(if clean.is_empty() { "本机程序" } else { &clean }, 48).to_string()
}

/// Words of a command line, with quotes as in a shell.
fn split_command(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// Full path of a program. A desktop does not know the folders that a shell
/// adds, so the usual places of the tools for MCP are searched as well.
fn locate(command: &str) -> Option<PathBuf> {
    let given = paths::expand(command);
    if given.is_absolute() {
        return given.is_file().then_some(given);
    }
    if command.contains(['/', '\\']) {
        return None;
    }
    let home = paths::home();
    let mut folders: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    folders.extend([".local/bin", ".cargo/bin", ".bun/bin", ".volta/bin", ".deno/bin"].map(|f| home.join(f)));
    folders.extend(["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/snap/bin"].map(PathBuf::from));
    let mut versions: Vec<PathBuf> = fs::read_dir(home.join(".nvm/versions/node"))
        .map(|entries| entries.flatten().map(|e| e.path().join("bin")).collect())
        .unwrap_or_default();
    versions.sort();
    folders.extend(versions.into_iter().rev());
    let names: Vec<String> = if cfg!(windows) {
        ["exe", "cmd", "bat"].iter().map(|e| format!("{command}.{e}")).chain([command.to_string()]).collect()
    } else {
        vec![command.to_string()]
    };
    folders.iter().flat_map(|f| names.iter().map(move |n| f.join(n))).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anything_that_describes_a_service_is_understood() {
        let one = |text: &str| {
            let mut found = understand(text, "").unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(found.len(), 1, "{text}");
            found.remove(0)
        };
        let web = |url: &str, sse: bool| Target::Web { url: url.into(), headers: BTreeMap::new(), sse };
        assert_eq!(
            one("https://mcp.amap.com/mcp?key=abc"),
            Wanted { name: "amap.com".into(), target: web("https://mcp.amap.com/mcp?key=abc", false) }
        );
        assert_eq!(one("https://mcp.amap.com/sse?key=abc").target, web("https://mcp.amap.com/sse?key=abc", true));
        let program = one("API_KEY='a b' npx -y @modelcontextprotocol/server-everything@1.2 --flag");
        assert_eq!(program.name, "server-everything");
        let Target::Program { command, args, env } = program.target else { panic!() };
        assert_eq!((command.as_str(), args.len(), env["API_KEY"].as_str()), ("npx", 3, "a b"));
        let config = r#"{"mcpServers": {"amap-maps": {"type": "sse", "url": "https://x.org/s", "headers": {"X-Key": "k", "bad header": "v"}},
            "files": {"command": "npx", "args": ["-y", "files"], "env": {"N": 1}}}}"#;
        let found = understand(config, "").unwrap();
        assert_eq!(found.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["amap-maps", "files"]);
        let Target::Web { headers, sse, .. } = &found[0].target else { panic!() };
        assert!(*sse && headers.len() == 1 && headers["X-Key"] == "k");
        // Only the inner part, as many manuals show it.
        assert_eq!(one(r#""time": {"command": "uvx", "args": ["mcp-server-time"]}"#).name, "time");
        assert_eq!(one(r#"{"url": "http://192.168.1.5:3000/mcp"}"#).name, "192.168.1.5");
        assert_eq!(understand(r#"{"url": "http://nas/mcp"}"#, "家里").unwrap()[0].name, "家里");
        for bad in ["", "{", "{}", r#"{"a": 1}"#] {
            assert!(understand(bad, "").is_err(), "{bad}");
        }
    }

    #[test]
    fn command_lines_are_split_like_in_a_shell() {
        assert_eq!(split_command("a  'b c' \"d'e\" f\"g h\"i ''"), ["a", "b c", "d'e", "fg hi", ""]);
        assert!(locate("sh").is_some_and(|p| p.is_absolute()) || cfg!(windows));
        assert_eq!(locate("no-such-program-here"), None);
        assert_eq!(locate("./x"), None);
    }

    #[test]
    fn credentials_of_version_one_are_kept() {
        let old =
            json!({"transport": "http", "url": "https://x.org/mcp", "token": "t", "remote": true, "auth": "x-api-key"});
        let stored: Stored = serde_json::from_value(old).unwrap();
        let stored = stored.upgraded();
        assert_eq!(stored.headers["X-API-Key"], "t");
        assert!(!json!(stored).to_string().contains("token"));
        let stored: Stored = serde_json::from_value(json!({"url": "https://x.org/", "token": "t"})).unwrap();
        assert_eq!(stored.upgraded().headers["Authorization"], "Bearer t");
    }
}
