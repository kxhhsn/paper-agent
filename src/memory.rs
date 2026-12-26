//! Private conversation memory: recent turns, confirmed facts and one song
//! request that waits for a login.
//!
//! Known secrets are removed before anything is stored. A damaged file is
//! reported and never overwritten.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::LazyLock;

use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::intents::{claims_action, claims_music, fact_slot, fact_text, is_nothing, is_remember_request};
use crate::util::{self, Fail, Res, chars, clip, unix_now};

/// Kept for looking things up. A model only sees the latest ones.
pub const MAX_TURNS: usize = 3000;
const MAX_FACTS: usize = 30;
const MAX_TEXT: usize = 4000;
const MAX_FILE: u64 = 12 * 1024 * 1024;
const PENDING_SECONDS: i64 = 1800;
const REDACTED: &str = "[已隐藏]";

static SECRET_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)((?:weatherapi[_-]?key|api[_-]?key|authorization|access[_-]?token)["']?\s*[:=]\s*["']?)([^\s,"';&}]+)"#,
    )
    .expect("valid pattern")
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(\bbearer\s+)([^\s,"';&}]+)"#).expect("valid pattern"));

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub transcript: String,
    pub reply: String,
    /// When it was said; 0 in files from before version 1.2.
    #[serde(default, skip_serializing_if = "is_unknown")]
    pub at: i64,
    /// The program did something for it or looked it up. Missing in files from
    /// before version 1.5.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

impl Turn {
    /// Whether the reply tells what the program did or found, or says so. A
    /// model that reads “正在播放…” as its own words learns to say just that,
    /// without playing anything.
    pub fn is_report(&self) -> bool {
        self.done || claims_action(&self.reply) || claims_music(&self.reply)
    }
}

fn is_unknown(at: &i64) -> bool {
    *at == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub facts: Vec<String>,
    pub turns: Vec<Turn>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub query: String,
    pub source: String,
    pub created: i64,
}

#[derive(Clone, Default)]
struct Data {
    turns: Vec<Turn>,
    facts: Vec<String>,
    pending: Option<Pending>,
}

pub struct Memory {
    path: PathBuf,
    data: Mutex<Option<Data>>,
    secrets: Mutex<Vec<String>>,
}

fn unreadable(message: &str) -> Fail {
    Fail::Io(message.into())
}

impl Memory {
    pub fn new(path: PathBuf) -> Self {
        Self { path, data: Mutex::new(None), secrets: Mutex::default() }
    }

    /// Texts to remove wherever they appear, longest first.
    pub fn set_secrets(&self, mut secrets: Vec<String>) {
        secrets.retain(|s| !s.is_empty());
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        secrets.dedup();
        *self.secrets.lock() = secrets;
    }

    fn sanitize(&self, text: &str) -> String {
        let mut text = text.to_string();
        for secret in self.secrets.lock().iter() {
            if text.contains(secret.as_str()) {
                text = text.replace(secret.as_str(), REDACTED);
            }
        }
        let text = SECRET_FIELD.replace_all(&text, format!("${{1}}{REDACTED}"));
        let text = BEARER.replace_all(&text, format!("${{1}}{REDACTED}"));
        clip(&text, MAX_TEXT).to_string()
    }

    fn read(&self) -> Res<Data> {
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Data::default()),
            Err(_) => return Err(unreadable("无法读取本地记忆。")),
        };
        if file.metadata().is_ok_and(|m| m.len() > MAX_FILE) {
            return Err(unreadable("本地记忆文件过大，已停止读取和写入。"));
        }
        #[derive(Deserialize)]
        struct Stored {
            version: u32,
            turns: Vec<Turn>,
            #[serde(default)]
            facts: Vec<String>,
            #[serde(default)]
            pending_music: Option<Value>,
        }
        let stored: Stored = serde_json::from_reader(io::BufReader::new(file))
            .map_err(|_| unreadable("本地记忆文件无法解析，已停止读取和写入。"))?;
        if stored.version != 1 {
            return Err(unreadable("本地记忆文件格式无效，已停止读取和写入。"));
        }
        let last = |n: usize, len: usize| len.saturating_sub(n);
        let turns = &stored.turns[last(MAX_TURNS, stored.turns.len())..];
        let facts = &stored.facts[last(MAX_FACTS, stored.facts.len())..];
        Ok(Data {
            // Apply the current limits and secrets to older files as well.
            turns: turns
                .iter()
                // Models copy what they said before, also when it was nothing.
                .filter(|t| !is_nothing(&t.reply))
                .map(|t| Turn { transcript: self.sanitize(&t.transcript), reply: self.sanitize(&t.reply), ..t.clone() })
                .collect(),
            facts: facts.iter().filter(|f| !f.trim().is_empty()).map(|f| self.sanitize(f)).collect(),
            pending: stored.pending_music.and_then(|p| serde_json::from_value(p).ok()),
        })
    }

    fn view<T>(&self, use_data: impl FnOnce(&Data) -> T) -> Res<T> {
        let mut slot = self.data.lock();
        if slot.is_none() {
            *slot = Some(self.read()?);
        }
        Ok(use_data(slot.as_ref().expect("just loaded")))
    }

    fn change<T>(&self, edit: impl FnOnce(&mut Data) -> Res<(bool, T)>) -> Res<T> {
        let mut slot = self.data.lock();
        let mut data = match slot.as_ref() {
            Some(data) => data.clone(),
            None => self.read()?,
        };
        let (changed, result) = edit(&mut data)?;
        if changed {
            data.turns.drain(..data.turns.len().saturating_sub(MAX_TURNS));
            data.facts.drain(..data.facts.len().saturating_sub(MAX_FACTS));
            let mut out = json!({"version": 1, "turns": data.turns, "facts": data.facts});
            if let Some(pending) = &data.pending {
                out["pending_music"] = json!(pending);
            }
            let raw = serde_json::to_vec(&out).map_err(|_| unreadable("无法保存本地记忆。"))?;
            util::write_private(&self.path, &raw).map_err(|_| unreadable("无法保存本地记忆。"))?;
        }
        *slot = Some(data);
        Ok(result)
    }

    pub fn all(&self) -> Res<Context> {
        self.view(|d| Context { facts: d.facts.clone(), turns: d.turns.clone() })
    }

    /// Keep a question and its answer. `done` as in [`Turn`].
    pub fn append(&self, transcript: &str, reply: &str, done: bool) -> Res<()> {
        let at = unix_now() as i64;
        let turn = Turn { transcript: self.sanitize(transcript), reply: self.sanitize(reply), at, done };
        self.change(|d| {
            d.turns.push(turn);
            Ok((true, ()))
        })
    }

    /// Store the fact in an explicit request; `None` when it names nothing.
    pub fn remember(&self, transcript: &str) -> Res<Option<String>> {
        let fact = fact_text(transcript).map(|f| self.sanitize(&f)).unwrap_or_default();
        if fact.is_empty() {
            return Ok(None);
        }
        self.change(|d| {
            replace_fact(&mut d.facts, &fact, &[]);
            Ok((true, Some(fact.clone())))
        })
    }

    pub fn add_fact(&self, fact: &str) -> Res<()> {
        let fact = self.sanitize(fact.trim());
        if fact.is_empty() {
            return Err(Fail::Input("记忆内容不能为空。".into()));
        }
        self.change(|d| {
            replace_fact(&mut d.facts, &fact, &[]);
            Ok((true, ()))
        })
    }

    pub fn edit_fact(&self, original: &str, replacement: &str) -> Res<()> {
        let replacement = self.sanitize(replacement.trim());
        if replacement.is_empty() {
            return Err(Fail::Input("修改后的记忆不能为空。".into()));
        }
        self.change(|d| {
            if !d.facts.iter().any(|f| f == original) {
                return Err(Fail::Input("此条记忆已改变，请刷新。".into()));
            }
            replace_fact(&mut d.facts, &replacement, &[original]);
            Ok((true, ()))
        })
    }

    pub fn delete_fact(&self, fact: &str) -> Res<()> {
        self.change(|d| {
            let before = d.facts.len();
            d.facts.retain(|f| f != fact);
            Ok((d.facts.len() != before, ()))
        })
    }

    /// Forget a single exchange.
    pub fn delete_turn(&self, transcript: &str, at: i64) -> Res<()> {
        self.change(|d| {
            let before = d.turns.len();
            d.turns.retain(|t| t.at != at || t.transcript != transcript);
            Ok((d.turns.len() != before, ()))
        })
    }

    /// Erase the conversation and the waiting song; confirmed facts stay.
    pub fn clear_turns(&self) -> Res<()> {
        self.change(|d| {
            d.turns.clear();
            d.pending = None;
            Ok((true, ()))
        })
    }

    pub fn clear_facts(&self) -> Res<()> {
        self.change(|d| {
            d.facts.clear();
            Ok((true, ()))
        })
    }

    pub fn pending(&self) -> Res<Option<Pending>> {
        self.view(|d| d.pending.clone().filter(|p| (0..=PENDING_SECONDS).contains(&(unix_now() as i64 - p.created))))
    }

    /// Keep a song request for a retry; an empty query clears it.
    pub fn set_pending(&self, query: &str, source: &str) -> Res<()> {
        let pending = (!query.is_empty()).then(|| Pending {
            query: self.sanitize(clip(query, 120)),
            source: source.to_string(),
            created: unix_now() as i64,
        });
        self.change(|d| {
            let changed = pending.is_some() || d.pending.is_some();
            d.pending = pending;
            Ok((changed, ()))
        })
    }
}

/// Append a fact, replacing the same one and any other of the same kind.
fn replace_fact(facts: &mut Vec<String>, fact: &str, removed: &[&str]) {
    let slot = fact_slot(fact);
    facts.retain(|old| old != fact && !removed.contains(&old.as_str()) && (slot.is_none() || fact_slot(old) != slot));
    facts.push(fact.to_string());
}

/// Choose what a model sees, keeping room for the latest exchange even when a
/// single answer or fact is very long.
pub fn for_model(data: &Context, limit: usize, budget: usize) -> Context {
    let size = |t: &Turn| chars(&t.transcript) + chars(&t.reply);
    // Requests to remember something only count while the fact is still known.
    let counts = |t: &&Turn| {
        !is_remember_request(&t.transcript) || fact_text(&t.transcript).is_some_and(|fact| data.facts.contains(&fact))
    };
    // The latest first.
    let turns: Vec<&Turn> = data.turns.iter().rev().filter(counts).take(limit.max(2)).collect();
    let mut remaining = budget;
    let recent: usize = turns.iter().take(2).map(|t| size(t)).sum();
    let reserve = (budget / 2).min(recent);
    let mut facts = Vec::new();
    for fact in data.facts.iter().rev() {
        let length = chars(fact);
        if length + reserve <= remaining {
            facts.push(fact.clone());
            remaining -= length;
        }
    }
    let mut chosen: Vec<Turn> = Vec::new();
    for turn in turns.iter().take(limit) {
        if size(turn) <= remaining {
            remaining -= size(turn);
            chosen.push((*turn).clone());
        } else {
            if chosen.is_empty() && remaining >= 80 {
                let transcript = clip(&turn.transcript, remaining / 2).to_string();
                let room = remaining - chars(&transcript) - 1;
                let skip = chars(&turn.reply).saturating_sub(room);
                let reply = format!("…{}", turn.reply.chars().skip(skip).collect::<String>());
                chosen.push(Turn { transcript, reply, ..(*turn).clone() });
            }
            break;
        }
    }
    facts.reverse();
    chosen.reverse();
    Context { facts, turns: chosen }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> (tempfile::TempDir, Memory) {
        let dir = tempfile::tempdir().unwrap();
        let memory = Memory::new(dir.path().join("memory.json"));
        (dir, memory)
    }

    #[test]
    fn turns_and_facts_survive_a_restart() {
        let (dir, m) = memory();
        m.append("你好", "你好呀", false).unwrap();
        assert_eq!(m.remember("帮我记一下，我住在上海").unwrap().as_deref(), Some("我住在上海"));
        assert_eq!(m.remember("记住我住在北京。").unwrap().as_deref(), Some("我住在北京"));
        m.add_fact("我喜欢茶").unwrap();
        let again = Memory::new(dir.path().join("memory.json"));
        let all = again.all().unwrap();
        assert_eq!(all.facts, ["我住在北京", "我喜欢茶"]);
        assert_eq!(all.turns.len(), 1);
        again.edit_fact("我喜欢茶", "我喜欢咖啡").unwrap();
        assert!(again.edit_fact("我喜欢茶", "x").is_err());
        again.delete_fact("我住在北京").unwrap();
        again.clear_turns().unwrap();
        assert_eq!(again.all().unwrap(), Context { facts: vec!["我喜欢咖啡".into()], turns: vec![] });
    }

    #[test]
    fn secrets_never_reach_the_file() {
        let (dir, m) = memory();
        m.set_secrets(vec!["sk-secret-value".into(), String::new()]);
        m.append("我的密钥是 sk-secret-value", "api_key=abc123 Bearer xyz.987", false).unwrap();
        let raw = fs::read_to_string(dir.path().join("memory.json")).unwrap();
        for secret in ["sk-secret-value", "abc123", "xyz.987"] {
            assert!(!raw.contains(secret), "{raw}");
        }
        assert!(raw.contains(REDACTED));
    }

    #[test]
    fn a_damaged_file_is_left_alone() {
        let (dir, m) = memory();
        let path = dir.path().join("memory.json");
        fs::write(&path, "{broken").unwrap();
        assert!(m.append("a", "b", false).is_err() && m.all().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
    }

    #[test]
    fn waiting_song_expires() {
        let (dir, m) = memory();
        m.set_pending("晴天", "qq").unwrap();
        assert_eq!(m.pending().unwrap().unwrap().query, "晴天");
        let path = dir.path().join("memory.json");
        let raw = fs::read_to_string(&path).unwrap();
        let created = m.pending().unwrap().unwrap().created;
        fs::write(&path, raw.replace(&created.to_string(), &(created - 1801).to_string())).unwrap();
        assert_eq!(Memory::new(path).pending().unwrap(), None);
        m.set_pending("", "auto").unwrap();
        assert_eq!(m.pending().unwrap(), None);
    }

    #[test]
    fn old_entries_are_dropped() {
        let (_dir, m) = memory();
        let turns: Vec<_> = (0..MAX_TURNS + 5).map(|i| json!({"transcript": i.to_string(), "reply": "x"})).collect();
        let path = _dir.path().join("memory.json");
        fs::write(&path, json!({"version": 1, "turns": turns}).to_string()).unwrap();
        m.append("新的", "x", false).unwrap();
        let all = Memory::new(path).all().unwrap();
        assert_eq!((all.turns.len(), all.turns[0].transcript.as_str(), all.turns[0].at), (MAX_TURNS, "6", 0));
        let last = all.turns.last().unwrap();
        assert!(last.transcript == "新的" && last.at > 1_700_000_000);
        m.delete_turn("新的", last.at).unwrap();
        m.delete_turn("7", 1).unwrap();
        assert_eq!(m.all().unwrap().turns.len(), MAX_TURNS - 1);
    }
}
