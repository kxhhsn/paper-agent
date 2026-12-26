//! User preferences for the pages, music, devices, voice and AI services.
//!
//! Every change is a partial one: fields that are not mentioned stay as they
//! are.

use std::collections::BTreeMap;
use std::fs;
use std::io;

use log::warn;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::note4;
use crate::paths::{self, Paths};
use crate::prompts;
use crate::remote::profiles;
use crate::settings::bluetooth_address;
use crate::sources;
use crate::urls;
use crate::util::{self, Fail, Res, chars, input};

/// Layout of the file. A later version that changes it can tell them apart.
const VERSION: u64 = 4;

/// Models that accept a whole recording as part of a chat message.
pub const MIMO_AUDIO_MODELS: [&str; 3] = ["mimo-v2.6-flash", "mimo-v2.6-pro", "mimo-v2.6-pro-ultraspeed"];
/// Cards of the start page. Others are `tool:` with one of the user's own
/// interfaces.
pub const CARDS: [&str; 4] = ["assets", "weather", "music", "calendar"];
/// The start page has room for four, and leads to the others.
pub const MAX_CARDS: usize = 8;
/// What a screen may show beside the main one: the same as that, pages of its
/// own, or always one page.
pub const SHOWS: [&str; 7] = ["", "own", "clock", "weather", "assets", "music", "calendar"];
/// Pages to return to after a while without input; empty stays where it is.
pub const IDLE_PAGES: [&str; 6] = ["", "home", "clock", "weather", "assets", "calendar"];
/// Places songs come from.
pub const SOURCES: [&str; 6] = ["local", "server", "radio", "netease", "qq", "kugou"];
/// Built-in abilities of the assistant that can be switched off.
pub const TOOL_GROUPS: [&str; 5] = ["weather", "quotes", "music", "memory", "device"];
pub const DEFAULT_CITY: &str = "上海";
pub const MAX_REMOTES: usize = 8;
pub const MAX_SCREENS: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tile {
    #[serde(rename = "type")]
    pub kind: String,
}

/// A radio station or another endless stream.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    pub name: String,
    pub url: String,
}

/// A price of the public sources, see `quotes::public`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Symbol {
    pub id: String,
    pub name: String,
}

/// The user's own music server. Its password is kept with the other keys.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MusicServer {
    pub url: String,
    pub user: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Remote {
    /// Bluetooth address, or `input:` and the name of another input device.
    pub address: String,
    pub name: String,
    /// Actions that differ from the usual ones.
    pub keys: BTreeMap<String, String>,
}

impl Remote {
    pub fn new(address: &str, name: &str) -> Self {
        Self { address: own(address), name: own(name), keys: BTreeMap::new() }
    }

    pub fn action(&self, key: &str) -> &str {
        self.keys.get(key).map_or_else(|| profiles::usual(key), String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Screen {
    /// Hardware address the screen reports, or its network address.
    pub id: String,
    pub name: String,
    pub show: String,
    #[serde(rename = "note4", skip_serializing_if = "Option::is_none")]
    pub note: Option<Note>,
}

/// The kinds of screens, the best main screen first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    PaperS3,
    Note4,
    Browser,
}

impl Kind {
    /// Browsers choose a name of their own; without one it is their address.
    pub fn of(id: &str, note: bool) -> Self {
        match id {
            _ if note => Self::Note4,
            _ if id.starts_with("web-") || id.starts_with("ip:") => Self::Browser,
            _ => Self::PaperS3,
        }
    }
}

impl Screen {
    pub fn new(id: &str) -> Self {
        Self { id: own(id), name: String::new(), show: String::new(), note: None }
    }

    pub fn kind(&self) -> Kind {
        Kind::of(&self.id, self.note.is_some())
    }

    /// Whether it always shows one page.
    fn is_fixed(&self) -> bool {
        !matches!(self.show.as_str(), "" | "own")
    }
}

/// A Zectrix NOTE4 keeps its own firmware, so this program connects to it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Note {
    /// Where it was last, with a port if that is not the usual one.
    pub address: String,
    /// Off after somebody left on the device, until somebody wants it again.
    pub on: bool,
    /// Answers to questions asked with it are heard there.
    pub speak: bool,
    /// Loudness of its speaker in percent.
    pub volume: u8,
}

impl Note {
    /// The settings of one that was just found.
    pub fn at(address: &str) -> Self {
        Self { address: own(address), on: true, speak: true, volume: 60 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Config {
    pub version: u64,
    // Conversation and speech.
    pub ai_provider: String,
    pub online_base_url: String,
    pub online_model: String,
    pub online_audio: bool,
    pub asr_provider: String,
    pub tts_provider: String,
    pub online_asr_base_url: String,
    pub online_tts_base_url: String,
    pub online_asr_model: String,
    pub online_tts_model: String,
    pub online_voice: String,
    pub voice_mode: String,
    /// `auto` shows words while they are spoken if that costs nothing.
    pub captions: String,
    /// Loudness of answers, where 100 is as loud as music usually is.
    pub voice_volume: u32,
    pub audio_context: u32,
    pub system_prompt: String,
    pub ollama_url: String,
    pub text_model: String,
    pub audio_model: String,
    pub memory_enabled: bool,
    pub memory_turns: usize,
    pub memory_chars: usize,
    pub tools: Vec<String>,
    /// Single functions of a switched on group that a model may not use.
    pub tools_off: Vec<String>,
    // Pages.
    pub home: Vec<Tile>,
    pub idle_page: String,
    pub idle_minutes: u32,
    pub cities: Vec<String>,
    pub quotes: Vec<Symbol>,
    /// The user's own quote service; empty when there is none.
    pub asset_url: String,
    pub asset_symbols: Vec<String>,
    /// Services that are asked first, see `sources`.
    pub weather_source: String,
    pub share_source: String,
    pub rate_source: String,
    pub coin_source: String,
    // Music.
    pub music_dir: String,
    /// Sources in the order they are searched.
    pub music_sources: Vec<String>,
    pub music_server: MusicServer,
    pub stations: Vec<Link>,
    /// The NOTE4 that plays the music, or empty for this computer.
    pub music_screen: String,
    // Devices.
    pub remotes: Vec<Remote>,
    /// Use a paired voice remote that was never chosen by hand.
    pub find_remotes: bool,
    pub screens: Vec<Screen>,
    /// The screen the user made the main one, see [`Config::main_screen`].
    pub main_screen: String,
}

pub fn tile_name(kind: &str) -> &'static str {
    match kind {
        "assets" => "行情",
        "weather" => "天气",
        "calendar" => "日历",
        _ => "音乐",
    }
}

fn own(text: &str) -> String {
    text.to_string()
}

impl Config {
    pub fn defaults() -> Self {
        let openai = own("https://api.openai.com/v1");
        let symbol = |id: &str, name: &str| Symbol { id: own(id), name: own(name) };
        let station = |name: &str, url: &str| Link { name: own(name), url: own(url) };
        Self {
            version: VERSION,
            ai_provider: own("local"),
            online_base_url: openai.clone(),
            online_model: own("gpt-4o-mini"),
            online_audio: false,
            asr_provider: own("auto"),
            tts_provider: own("auto"),
            online_asr_base_url: openai.clone(),
            online_tts_base_url: openai,
            online_asr_model: own("whisper-1"),
            online_tts_model: own("tts-1"),
            online_voice: own("alloy"),
            voice_mode: own("standard"),
            captions: own("auto"),
            voice_volume: 100,
            audio_context: 4096,
            system_prompt: own(prompts::DEFAULT),
            ollama_url: own("http://127.0.0.1:11434"),
            text_model: own("lfm3:latest"),
            audio_model: own("lfm3-audio:latest"),
            memory_enabled: false,
            memory_turns: 20,
            memory_chars: 12000,
            tools: TOOL_GROUPS.map(own).to_vec(),
            tools_off: Vec::new(),
            home: CARDS[..3].iter().map(|k| Tile { kind: own(k) }).collect(),
            idle_page: own(""),
            idle_minutes: 10,
            cities: vec![own(DEFAULT_CITY)],
            quotes: vec![
                symbol("sh000001", "上证指数"),
                symbol("gold-cny", "黄金"),
                symbol("fxUSDCNY", "美元兑人民币"),
                symbol("BTCUSDT", "比特币"),
            ],
            asset_url: own(""),
            asset_symbols: Vec::new(),
            weather_source: own("open-meteo"),
            share_source: own("tencent"),
            rate_source: own("tencent"),
            coin_source: own("binance"),
            music_dir: paths::default_music_dir().to_string_lossy().into_owned(),
            music_sources: ["local", "radio"].map(own).to_vec(),
            music_server: MusicServer::default(),
            stations: vec![
                station("中国之声", "https://ngcdn001.cnr.cn/live/zgzs/index.m3u8"),
                station("音乐之声", "https://ngcdn001.cnr.cn/live/yyzs/index.m3u8"),
                station("经典音乐广播", "https://ngcdn001.cnr.cn/live/dszs/index.m3u8"),
                station("Groove Salad", "https://ice5.somafm.com/groovesalad-128-mp3"),
            ],
            music_screen: own(""),
            remotes: Vec::new(),
            find_remotes: true,
            screens: Vec::new(),
            main_screen: own(""),
        }
    }

    /// These settings with the given fields changed, or why one is refused.
    pub fn with(&self, value: &Value) -> Res<Self> {
        let Some(map) = value.as_object() else { return input("配置必须是对象。") };
        let mut c = self.clone();
        c.read_services(map)?;
        c.read_voice(map)?;
        c.read_pages(map)?;
        c.read_music(map)?;
        c.read_devices(map)?;
        c.fit_models();
        Ok(c)
    }

    /// Xiaomi's service only has its own models. Those of another one are
    /// easily left behind when the service is changed.
    fn fit_models(&mut self) {
        const HOST: &str = "//api.xiaomimimo.com";
        let foreign = |model: &str| !model.to_lowercase().starts_with("mimo-");
        let address = |source: &str, own: &str| {
            if source == "online" { own.contains(HOST) } else { self.online_base_url.contains(HOST) }
        };
        let (asr, tts) = (own(self.audio_source(Role::Asr)), own(self.audio_source(Role::Tts)));
        let asr_here = matches!(asr.as_str(), "chat" | "online") && address(&asr, &self.online_asr_base_url);
        let tts_here = matches!(tts.as_str(), "chat" | "online") && address(&tts, &self.online_tts_base_url);
        if asr_here && foreign(&self.online_asr_model) {
            self.online_asr_model = own("mimo-v2.5-asr");
        }
        if tts_here && foreign(&self.online_tts_model) {
            (self.online_tts_model, self.online_voice) = (own("mimo-v2.5-tts"), own("mimo_default"));
        }
    }

    fn read_services(&mut self, map: &Map<String, Value>) -> Res<()> {
        self.read_providers(map)?;
        self.read_online(map)?;
        if self.asr_provider == "chat_model" && !MIMO_AUDIO_MODELS.contains(&self.online_model.as_str()) {
            return input("沿用对话模型需要支持音频理解的 MiMo V2.6 模型。请切换模型或选择其他识别方式。");
        }
        self.read_assistant(map)
    }

    /// Where answers, words and voice come from.
    fn read_providers(&mut self, map: &Map<String, Value>) -> Res<()> {
        let text = |field: &str, current: &str| -> Option<String> {
            match map.get(field) {
                None => Some(own(current)),
                Some(v) => v.as_str().map(own),
            }
        };
        let provider = text("ai_provider", &self.ai_provider);
        let audio = map.get("online_audio").map_or(Some(self.online_audio), Value::as_bool);
        match (provider, audio) {
            (Some(p), Some(a)) if p == "local" || p == "online" => (self.ai_provider, self.online_audio) = (p, a),
            _ => return input("在线 AI 模式无效。"),
        }
        for role in ["asr", "tts"] {
            let field = format!("{role}_provider");
            let slot = if role == "asr" { &mut self.asr_provider } else { &mut self.tts_provider };
            let mut source = text(&field, slot).unwrap_or_default();
            // A service that was offered up to 1.4.
            if source == "muse" {
                source = own("auto");
            }
            let known = matches!(source.as_str(), "auto" | "local" | "chat" | "online")
                || (role == "asr" && source == "chat_model");
            if !known {
                return input("请选择有效的语音服务。");
            }
            if matches!(source.as_str(), "chat" | "chat_model") && self.ai_provider != "online" {
                if map.contains_key(&field) {
                    return input("沿用对话 API 前请启用在线对话，或为语音选择独立接口。");
                }
                // The service this one shared was switched off.
                *slot = own("auto");
                continue;
            }
            *slot = source;
        }
        Ok(())
    }

    /// Addresses and models of the online services.
    fn read_online(&mut self, map: &Map<String, Value>) -> Res<()> {
        for (field, slot) in [
            ("online_base_url", &mut self.online_base_url),
            ("online_asr_base_url", &mut self.online_asr_base_url),
            ("online_tts_base_url", &mut self.online_tts_base_url),
        ] {
            if let Some(v) = map.get(field) {
                *slot = urls::online_base(v.as_str().unwrap_or(""))?;
            }
        }
        for (field, slot) in [
            ("online_model", &mut self.online_model),
            ("online_asr_model", &mut self.online_asr_model),
            ("online_tts_model", &mut self.online_tts_model),
            ("online_voice", &mut self.online_voice),
        ] {
            let Some(v) = map.get(field) else { continue };
            // A provider that recognises speech itself needs no separate model.
            if field == "online_asr_model" && self.asr_provider == "chat_model" && v.as_str() == Some("") {
                *slot = own("whisper-1");
                continue;
            }
            match v.as_str().map(str::trim) {
                Some(name) if (1..=160).contains(&chars(name)) && util::printable(name) => *slot = own(name),
                _ => return input("请填写在线 AI 的模型名和语音名称，每项最多 160 个字符。"),
            }
        }
        Ok(())
    }

    /// The prompt, the models of this computer, and the tools a model may use.
    fn read_assistant(&mut self, map: &Map<String, Value>) -> Res<()> {
        for (field, slot, max) in [
            ("system_prompt", &mut self.system_prompt, 8000),
            ("text_model", &mut self.text_model, 160),
            ("audio_model", &mut self.audio_model, 160),
        ] {
            if let Some(v) = map.get(field) {
                match v.as_str() {
                    Some(text) if !text.trim().is_empty() && chars(text) <= max => *slot = own(text.trim()),
                    _ => return input("提示词或模型名称无效。"),
                }
            }
        }
        if let Some(v) = map.get("ollama_url") {
            self.ollama_url = urls::plain_base(v.as_str().unwrap_or(""))?;
        }
        if let Some(v) = map.get("tools") {
            self.tools = choice(v, &TOOL_GROUPS).ok_or_else(|| Fail::Input("助手的功能选择无效。".into()))?;
        }
        if let Some(v) = map.get("tools_off") {
            let known = |name: &String| name.len() <= 40 && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            let list = strings(v).filter(|list| list.len() <= 40 && list.iter().all(known));
            self.tools_off = unique(list.ok_or_else(|| Fail::Input("助手的功能选择无效。".into()))?);
        }
        Ok(())
    }

    fn read_voice(&mut self, map: &Map<String, Value>) -> Res<()> {
        if let Some(v) = map.get("voice_mode") {
            match v.as_str() {
                Some(m @ ("standard" | "audio-direct")) => self.voice_mode = own(m),
                Some("muse-transcribe") => self.voice_mode = own("standard"),
                _ => return input("语音模式无效。"),
            }
        }
        if let Some(v) = map.get("captions") {
            match v.as_str() {
                Some(m @ ("auto" | "on" | "off")) => self.captions = own(m),
                _ => return input("实时字幕设置无效。"),
            }
        }
        if let Some(v) = map.get("memory_enabled") {
            let Some(on) = v.as_bool() else { return input("记忆开关无效。") };
            self.memory_enabled = on;
        }
        if let Some(n) = number(map, "voice_volume", 0, 200, "语音音量须为 0 到 200。")? {
            self.voice_volume = n as u32;
        }
        if let Some(n) = number(map, "memory_turns", 1, 100, "上下文轮数须为 1 到 100。")? {
            self.memory_turns = n as usize;
        }
        if let Some(n) = number(map, "memory_chars", 500, 48000, "记忆字数须为 500 到 48000。")? {
            self.memory_chars = n as usize;
        }
        if let Some(n) = number(map, "audio_context", 4096, 8192, "音频模型上下文须为 4096 或 8192。")? {
            if n != 4096 && n != 8192 {
                return input("音频模型上下文须为 4096 或 8192。");
            }
            self.audio_context = n as u32;
        }
        Ok(())
    }

    fn read_pages(&mut self, map: &Map<String, Value>) -> Res<()> {
        if let Some(v) = map.get("home") {
            let tiles = v.as_array().filter(|t| (1..=MAX_CARDS).contains(&t.len()));
            let Some(tiles) = tiles else { return input(format!("首页需要一到 {MAX_CARDS} 张卡片。")) };
            let mut home: Vec<Tile> = Vec::new();
            for tile in tiles {
                let known = |k: &&str| CARDS.contains(k) || (k.starts_with(profiles::TOOL) && profiles::is_action(k));
                let kind = tile["type"].as_str().filter(known).filter(|k| !home.iter().any(|t| t.kind == *k));
                let Some(kind) = kind else { return input("首页的卡片无效或重复。") };
                home.push(Tile { kind: own(kind) });
            }
            self.home = home;
        }
        if let Some(v) = map.get("idle_page") {
            let page = v.as_str().filter(|p| IDLE_PAGES.contains(p));
            self.idle_page = own(page.ok_or_else(|| Fail::Input("待机页面无效。".into()))?);
        }
        if let Some(n) = number(map, "idle_minutes", 1, 240, "待机时间须为 1 到 240 分钟。")? {
            self.idle_minutes = n as u32;
        }
        for (field, limit, length) in [("cities", 20, 40), ("asset_symbols", 100, 100)] {
            if let Some(v) = map.get(field) {
                let list = strings(v).filter(|list| {
                    list.len() <= limit && list.iter().all(|x| !x.trim().is_empty() && chars(x) <= length)
                });
                let Some(list) = list else { return input("城市或行情列表无效。") };
                let list = unique(list.iter().map(|x| own(x.trim())).collect());
                if field == "cities" { self.cities = list } else { self.asset_symbols = list }
            }
        }
        if self.cities.is_empty() {
            return input("至少保留一个天气城市。");
        }
        if let Some(v) = map.get("quotes") {
            let Some(items) = v.as_array().filter(|items| items.len() <= 30) else {
                return input("最多显示 30 个行情。");
            };
            let mut quotes: Vec<Symbol> = Vec::new();
            for item in items {
                let (id, name) = (item["id"].as_str().unwrap_or(""), item["name"].as_str().unwrap_or("").trim());
                let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
                if !(2..=40).contains(&id.len()) || !id.bytes().all(plain) || !(1..=40).contains(&chars(name)) {
                    return input("行情的代码或名称无效。");
                }
                if !quotes.iter().any(|q| q.id == id) {
                    quotes.push(Symbol { id: own(id), name: own(name) });
                }
            }
            self.quotes = quotes;
        }
        for (field, kind, slot) in [
            ("weather_source", sources::Kind::Weather, &mut self.weather_source),
            ("share_source", sources::Kind::Shares, &mut self.share_source),
            ("rate_source", sources::Kind::Rates, &mut self.rate_source),
            ("coin_source", sources::Kind::Coins, &mut self.coin_source),
        ] {
            if let Some(v) = map.get(field) {
                let id = v.as_str().filter(|id| kind.has(id));
                *slot = own(id.ok_or_else(|| Fail::Input("请选择有效的数据源。".into()))?);
            }
        }
        if let Some(v) = map.get("asset_url") {
            let Some(text) = v.as_str().map(str::trim) else { return input("接口地址无效。") };
            self.asset_url = if text.is_empty() { String::new() } else { urls::plain_base(text)? };
        }
        Ok(())
    }

    fn read_music(&mut self, map: &Map<String, Value>) -> Res<()> {
        if let Some(v) = map.get("music_dir") {
            match v.as_str() {
                Some(path) if chars(path) <= 512 && paths::expand(path).is_absolute() => {
                    self.music_dir = paths::expand(path).to_string_lossy().into_owned();
                }
                _ => return input("音乐目录须是完整的路径。"),
            }
        }
        if let Some(v) = map.get("music_sources") {
            self.music_sources = choice(v, &SOURCES).ok_or_else(|| Fail::Input("音乐来源无效。".into()))?;
        }
        if let Some(v) = map.get("music_server") {
            let (url, user) = (v["url"].as_str().unwrap_or("").trim(), v["user"].as_str().unwrap_or("").trim());
            if chars(user) > 100 || !util::printable(user) {
                return input("音乐服务器的用户名无效。");
            }
            let url = if url.is_empty() { String::new() } else { urls::plain_base(url)? };
            self.music_server = MusicServer { url, user: own(user) };
        }
        if let Some(v) = map.get("stations") {
            let Some(items) = v.as_array().filter(|items| items.len() <= 100) else {
                return input("最多保存 100 个电台。");
            };
            let mut stations: Vec<Link> = Vec::new();
            for item in items {
                let name = item["name"].as_str().unwrap_or("").trim();
                if !(1..=80).contains(&chars(name)) {
                    return input("电台名称须为 1 到 80 字。");
                }
                let url = urls::stream(item["url"].as_str().unwrap_or(""))?;
                if !stations.iter().any(|s| s.url == url) {
                    stations.push(Link { name: own(name), url });
                }
            }
            self.stations = stations;
        }
        Ok(())
    }

    fn read_devices(&mut self, map: &Map<String, Value>) -> Res<()> {
        if let Some(v) = map.get("find_remotes") {
            self.find_remotes = v == true;
        }
        if let Some(v) = map.get("remotes") {
            let Some(items) = v.as_array().filter(|items| items.len() <= MAX_REMOTES) else {
                return input(format!("最多使用 {MAX_REMOTES} 个遥控器。"));
            };
            let mut remotes: Vec<Remote> = Vec::new();
            for item in items {
                let remote = read_remote(item)?;
                if remotes.iter().any(|r| r.address == remote.address) {
                    return input("这个遥控器已经添加过了。");
                }
                remotes.push(remote);
            }
            self.remotes = remotes;
        }
        if let Some(v) = map.get("screens") {
            let Some(items) = v.as_array().filter(|items| items.len() <= MAX_SCREENS) else {
                return input(format!("最多保存 {MAX_SCREENS} 块屏幕。"));
            };
            let mut screens: Vec<Screen> = Vec::new();
            for item in items {
                let text = |name: &str| item[name].as_str().unwrap_or("").trim();
                let (id, name, show) = (text("id"), text("name"), text("show"));
                if !screen_id(id) || screens.iter().any(|s| s.id == id) || !SHOWS.contains(&show) {
                    return input("屏幕设置无效。");
                }
                if chars(name) > 20 {
                    return input("屏幕名称最多二十个字。");
                }
                let note = item.get("note4").filter(|note| !note.is_null()).map(read_note).transpose()?;
                screens.push(Screen { id: own(id), name: own(name), show: own(show), note });
            }
            self.screens = screens;
        }
        // Whoever is chosen here has to be there, also after a change of the
        // list.
        let known = |id: &str| id.is_empty() || self.screen(id).is_some();
        let plays = |id: &str| id.is_empty() || self.note(id).is_some();
        let main = map.get("main_screen").map(|v| v.as_str().filter(|id| known(id)).map(own));
        let music = map.get("music_screen").map(|v| v.as_str().filter(|id| plays(id)).map(own));
        if main == Some(None) || music == Some(None) {
            return input("没有这块屏幕，请重新选择。");
        }
        let kept = |id: &String, there: bool| if there { id.clone() } else { String::new() };
        let main = main.flatten().unwrap_or_else(|| kept(&self.main_screen, known(&self.main_screen)));
        let music = music.flatten().unwrap_or_else(|| kept(&self.music_screen, plays(&self.music_screen)));
        (self.main_screen, self.music_screen) = (main, music);
        Ok(())
    }

    // --------------------------------------------------------------- file

    /// Read the saved preferences. A single damaged field falls back to its
    /// default; everything else is kept, together with a copy of the original.
    pub fn load(paths: &Paths) -> Self {
        let defaults = Self::defaults();
        let path = paths.config();
        let raw = match fs::read(&path) {
            Ok(raw) => raw,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    warn!("无法读取设置：{e}，本次使用默认设置。");
                }
                return defaults;
            }
        };
        let mut parsed = serde_json::from_slice::<Value>(&raw);
        if let Ok(value) = &mut parsed {
            upgrade(value);
        }
        if let Ok(value) = &parsed
            && let Ok(config) = defaults.with(value)
        {
            return config;
        }
        let Ok(Value::Object(map)) = parsed else {
            warn!("设置文件不是有效的 JSON，已备份并使用默认设置。");
            defaults.replace(paths, &raw);
            return defaults;
        };
        let (config, dropped) = defaults.salvage(&map);
        warn!("设置中有无效字段，已恢复默认：{}。原文件已备份。", dropped.join("、"));
        config.replace(paths, &raw);
        config
    }

    /// Put the original aside and save what was read from it, so that this
    /// happens only once.
    fn replace(&self, paths: &Paths, original: &[u8]) {
        let name = |end: String| paths.config().with_file_name(format!("agent-config.json.invalid{end}"));
        let mut copy = name(String::new());
        if copy.exists() {
            copy = name(format!("-{}", util::unix_now() as u64));
        }
        if let Err(e) = util::write_private(&copy, original) {
            return warn!("无法备份原设置：{e}");
        }
        if let Err(e) = self.save(paths) {
            warn!("{e}");
        }
    }

    fn salvage(&self, map: &Map<String, Value>) -> (Self, Vec<String>) {
        let mut dropped = Vec::new();
        let mut config = self.clone();
        // Speech sources depend on the chat provider and model, and some
        // choices on the list of screens, so read those first.
        let first = ["ai_provider", "online_model", "screens"];
        let rest = map.keys().map(String::as_str).filter(|k| !first.contains(k));
        for key in first.into_iter().chain(rest) {
            let Some(value) = map.get(key) else { continue };
            match config.with(&json!({key: value})) {
                Ok(next) => config = next,
                Err(_) => dropped.push(own(key)),
            }
        }
        (config, dropped)
    }

    pub fn save(&self, paths: &Paths) -> Res<()> {
        util::write_json(&paths.config(), self).map_err(|_| Fail::Io("无法保存设置。".into()))
    }

    // ------------------------------------------------------------ services

    pub fn online_chat(&self) -> bool {
        self.ai_provider == "online"
    }

    /// Which service recognises (`asr`) or speaks (`tts`). Settings saved before
    /// the split keep their meaning until a source is chosen.
    pub fn audio_source(&self, role: Role) -> &str {
        let source = match role {
            Role::Asr => &self.asr_provider,
            Role::Tts => &self.tts_provider,
            Role::Chat => return if self.online_chat() { "online" } else { "local" },
        };
        if source != "auto" {
            return source;
        }
        if self.online_chat() && self.online_audio {
            return "chat";
        }
        "local"
    }

    /// Whether words appear while they are still being spoken. An online
    /// service would be paid for the same words several times.
    pub fn shows_captions(&self) -> bool {
        match self.captions.as_str() {
            "on" => true,
            "off" => false,
            _ => self.audio_source(Role::Asr) == "local",
        }
    }

    pub fn base_url(&self, role: Role) -> &str {
        match role {
            Role::Chat => &self.online_base_url,
            Role::Asr => &self.online_asr_base_url,
            Role::Tts => &self.online_tts_base_url,
        }
    }

    pub fn uses(&self, source: &str) -> bool {
        self.music_sources.iter().any(|s| s == source)
    }

    pub fn allows(&self, group: &str) -> bool {
        self.tools.iter().any(|t| t == group)
    }

    pub fn remote(&self, address: &str) -> Option<&Remote> {
        self.remotes.iter().find(|r| r.address == address)
    }

    pub fn screen(&self, id: &str) -> Option<&Screen> {
        self.screens.iter().find(|s| s.id == id)
    }

    /// The screen that remotes and the voice are for: the one the user chose,
    /// or else a PaperS3. One that always shows the same page cannot be it.
    pub fn main_screen(&self) -> Option<&Screen> {
        let able = self.screens.iter().filter(|s| !s.is_fixed());
        able.clone().find(|s| s.id == self.main_screen).or_else(|| able.min_by_key(|s| s.kind()))
    }

    /// What a screen shows, one of [`SHOWS`]. The main one is what others
    /// follow.
    pub fn shown_on(&self, id: &str) -> &str {
        let main = self.main_screen().is_some_and(|s| s.id == id);
        self.screen(id).filter(|_| !main).map_or("", |s| s.show.as_str())
    }

    /// The settings of a screen that is a NOTE4.
    pub fn note(&self, id: &str) -> Option<&Note> {
        self.screen(id)?.note.as_ref()
    }

    pub fn has_note(&self) -> bool {
        self.screens.iter().any(|s| s.note.is_some())
    }
}

/// Bring settings of an earlier version up to date.
fn upgrade(value: &mut Value) {
    if value["version"].as_u64().is_none_or(|version| version >= 4) {
        return;
    }
    // Nobody could switch this group on or off yet.
    if let Some(tools) = value.get_mut("tools").and_then(Value::as_array_mut) {
        tools.push(json!("device"));
    }
}

fn read_note(item: &Value) -> Res<Note> {
    let address = item["address"].as_str().unwrap_or("").trim();
    if note4::address(address).is_none() {
        return input("NOTE4 的地址须是局域网中的 IPv4 地址，例如 192.168.1.20。");
    }
    let volume = item.get("volume").map_or(Some(60), Value::as_u64).filter(|v| *v <= 100);
    let volume = volume.ok_or_else(|| Fail::Input("NOTE4 的音量须为 0 到 100。".into()))?;
    let on = |name: &str| item.get(name).is_none_or(|v| v == true);
    Ok(Note { address: own(address), on: on("on"), speak: on("speak"), volume: volume as u8 })
}

fn read_remote(item: &Value) -> Res<Remote> {
    let text = |name: &str| item[name].as_str().unwrap_or("").trim();
    let address = match text("address").strip_prefix("input:") {
        Some(name) if (1..=200).contains(&chars(name)) && util::printable(name) => format!("input:{name}"),
        Some(_) => return input("遥控器的名称无效。"),
        None => bluetooth_address(text("address")).ok_or_else(|| Fail::Input("遥控器的蓝牙地址无效。".into()))?,
    };
    if chars(text("name")) > 60 {
        return input("遥控器的名称最多六十个字。");
    }
    let map = |name: &str| -> Res<BTreeMap<String, String>> {
        let Some(value) = item.get(name) else { return Ok(BTreeMap::new()) };
        let entries = value.as_object().filter(|m| m.len() <= 200);
        let entries = entries.ok_or_else(|| Fail::Input("按键设置无效。".into()))?;
        entries
            .iter()
            .map(|(key, action)| {
                let named = key.starts_with("KEY_") || key.starts_with("BTN_");
                // Up to 1.4 the TV key had an action of its own.
                let action = action.as_str().map(|a| if a == "tv" { "open_music" } else { a });
                let action = action.filter(|a| profiles::is_action(a));
                match action.filter(|_| named && key.len() <= 40) {
                    Some(action) => Ok((key.clone(), own(action))),
                    None => input("按键设置无效。"),
                }
            })
            .collect()
    };
    let mut keys = map("keys")?;
    // Only differences are kept, so that better defaults reach everybody.
    keys.retain(|key, action| profiles::usual(key) != action);
    Ok(Remote { address, name: own(text("name")), keys })
}

/// A hardware address in small letters, or `ip:` and an address.
pub fn screen_id(id: &str) -> bool {
    match id.strip_prefix("ip:") {
        Some(address) => address.parse::<std::net::IpAddr>().is_ok(),
        None => {
            (4..=32).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Chat,
    Asr,
    Tts,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Chat, Role::Asr, Role::Tts];

    pub fn key(self) -> &'static str {
        match self {
            Role::Chat => "chat",
            Role::Asr => "asr",
            Role::Tts => "tts",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Role::Chat => "对话",
            Role::Asr => "语音识别",
            Role::Tts => "语音合成",
        }
    }
    /// Prefix of this service's fields in the configuration.
    pub fn prefix(self) -> &'static str {
        match self {
            Role::Chat => "online",
            Role::Asr => "online_asr",
            Role::Tts => "online_tts",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.key() == text)
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array()?.iter().map(|x| x.as_str().map(own)).collect()
}

fn unique(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for item in list {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// Known names in the user's order.
fn choice(value: &Value, known: &[&str]) -> Option<Vec<String>> {
    strings(value).filter(|list| list.iter().all(|x| known.contains(&x.as_str()))).map(unique)
}

fn number(map: &Map<String, Value>, field: &str, low: u64, high: u64, message: &str) -> Res<Option<u64>> {
    match map.get(field) {
        None => Ok(None),
        Some(v) => match v.as_u64().filter(|n| (low..=high).contains(n)) {
            Some(n) => Ok(Some(n)),
            None => input(message),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_needs_an_address_in_this_network() {
        let with = |note: Value| {
            Config::defaults().with(&json!({"screens": [{"id": "dcb4d9abcdef", "show": "own", "note4": note}]}))
        };
        let c = with(json!({"address": " 192.168.1.20 "})).unwrap();
        let note = c.note("dcb4d9abcdef").unwrap();
        assert_eq!((note.address.as_str(), note.on, note.speak, note.volume), ("192.168.1.20", true, true, 60));
        assert!(c.has_note() && c.with(&json!({"screens": json!(c.screens)})).unwrap() == c);
        assert!(!with(Value::Null).unwrap().has_note());
        for bad in [
            json!({}),
            json!({"address": "8.8.8.8"}),
            json!({"address": "note4.local"}),
            json!({"address": "10.0.0.5", "volume": 101}),
        ] {
            assert!(with(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_start_page_has_cards_of_every_kind() {
        let home = |kinds: &[&str]| {
            let cards: Vec<Value> = kinds.iter().map(|kind| json!({"type": kind, "name": "以前的名称"})).collect();
            let config = Config::defaults().with(&json!({"home": cards}))?;
            Ok::<_, Fail>(config.home.iter().map(|tile| tile.kind.clone()).collect::<Vec<_>>())
        };
        let all = ["weather", "tool:8f0e1a2b3c4d", "calendar", "music", "assets", "tool:x-1"];
        assert_eq!(home(&all).unwrap(), all);
        assert_eq!(json!(Config::defaults().home), json!([{"type": "assets"}, {"type": "weather"}, {"type": "music"}]));
        let many: Vec<String> = (0..9).map(|i| format!("tool:{i}")).collect();
        assert!(home(&many.iter().map(String::as_str).collect::<Vec<_>>()).is_err());
        for bad in [&[][..], &["music", "music"], &["tool:"], &["tool:a/b"], &["clock"]] {
            assert!(home(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn older_settings_get_the_new_functions() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(Some(dir.path().into()));
        let load = |text: Value| {
            fs::write(paths.config(), text.to_string()).unwrap();
            Config::load(&paths).tools
        };
        assert_eq!(load(json!({"version": 3, "tools": ["music"]})), ["music", "device"]);
        assert_eq!(load(json!({"version": 4, "tools": ["music"]})), ["music"]);
        assert_eq!(load(json!({"version": 3})).len(), TOOL_GROUPS.len());
    }

    #[test]
    fn a_service_that_is_gone_does_not_cost_the_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(Some(dir.path().into()));
        let gone = json!({"version": 4, "asr_provider": "muse", "tts_provider": "muse", "voice_mode": "muse-transcribe",
            "online_model": "deepseek-flash", "cities": ["昆山"]});
        fs::write(paths.config(), gone.to_string()).unwrap();
        let c = Config::load(&paths);
        assert_eq!([&c.asr_provider, &c.tts_provider, &c.voice_mode], ["auto", "auto", "standard"]);
        assert_eq!((c.online_model.as_str(), &c.cities[..]), ("deepseek-flash", &["昆山".to_string()][..]));
    }

    #[test]
    fn a_papers3_is_the_main_screen_unless_the_user_chose_another() {
        let note = json!({"address": "192.168.1.20"});
        let screens = json!([{"id": "web-0a1b2c3d"}, {"id": "dcb4d9abcdef", "show": "own", "note4": note},
            {"id": "e8f60a123456", "show": "own"}]);
        let c = Config::defaults().with(&json!({"screens": screens})).unwrap();
        let main = |c: &Config| c.main_screen().map(|s| s.id.clone()).unwrap_or_default();
        assert_eq!(main(&c), "e8f60a123456");
        let shown = |c: &Config| ["web-0a1b2c3d", "dcb4d9abcdef", "e8f60a123456"].map(|id| own(c.shown_on(id)));
        assert_eq!(shown(&c), ["", "own", ""], "the main one is what the others follow");
        let c = c.with(&json!({"main_screen": "dcb4d9abcdef", "music_screen": "dcb4d9abcdef"})).unwrap();
        assert_eq!((main(&c).as_str(), shown(&c)), ("dcb4d9abcdef", [own(""), own(""), own("own")]));
        // One that always shows the same cannot be led.
        let fixed = json!([{"id": "e8f60a123456", "show": "clock"}, {"id": "web-0a1b2c3d", "show": "own"}]);
        let c = c.with(&json!({"screens": fixed})).unwrap();
        assert_eq!((main(&c).as_str(), c.main_screen.as_str(), c.music_screen.as_str()), ("web-0a1b2c3d", "", ""));
        let c = c.with(&json!({"screens": [{"id": "e8f60a123456", "show": "clock"}]})).unwrap();
        assert_eq!((main(&c).as_str(), c.shown_on("e8f60a123456")), ("", "clock"));
        for bad in
            [json!({"main_screen": "nobody"}), json!({"music_screen": "e8f60a123456"}), json!({"main_screen": 1})]
        {
            assert!(c.with(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn models_fit_the_service_they_are_used_with() {
        let base = Config::defaults();
        let xiaomi = json!({"ai_provider": "online", "online_base_url": "https://api.xiaomimimo.com/v1",
            "online_model": "mimo-v2.6-flash", "asr_provider": "chat_model", "tts_provider": "chat"});
        let c = base.with(&xiaomi).unwrap();
        assert_eq!((c.online_tts_model.as_str(), c.online_voice.as_str()), ("mimo-v2.5-tts", "mimo_default"));
        // Names of its own stay, and so do those of other services.
        let c = c.with(&json!({"online_tts_model": "mimo-v3-tts", "online_voice": "冰糖"})).unwrap();
        assert_eq!((c.online_tts_model.as_str(), c.online_voice.as_str()), ("mimo-v3-tts", "冰糖"));
        let other = json!({"ai_provider": "online", "online_base_url": "https://api.openai.com/v1", "online_model": "gpt-x",
            "asr_provider": "chat", "tts_provider": "chat"});
        let c = base.with(&other).unwrap();
        assert_eq!((c.online_asr_model.as_str(), c.online_tts_model.as_str()), ("whisper-1", "tts-1"));
    }
}
