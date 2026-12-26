//! Abilities of this program that a model may use, and the user's own
//! addresses.
//!
//! A tool is only offered while its group is switched on, which is checked
//! again when it is called. Playback also needs the user's own words.

use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;
use std::time::Instant;

use futures_util::future::join_all;
use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use super::Core;
use crate::config::Config;
use crate::intents::{self, Loudness, MusicAction, WeatherAsk};
use crate::mcp::schema;
use crate::memory::Turn;
use crate::queries;
use crate::quotes::{self, Quote};
use crate::recall;
use crate::render::scene::Clock;
use crate::sources::{Access, Kind, Source};
use crate::util::{Fail, Res, chars, clip, mcp};
use crate::weather;

fn refuse<T>() -> Res<T> {
    Err(Fail::Input("用户这句话没有要求这样做".into()))
}

fn unknown_quote() -> Fail {
    Fail::Service("没有查到这个行情，请确认名称或代码".into())
}

struct Tool {
    name: &'static str,
    /// Switch in the settings, see `config::TOOL_GROUPS`.
    group: &'static str,
    description: &'static str,
    schema: Value,
}

static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    let query = json!({"type": "string", "maxLength": 120, "description": "歌名、歌手或电台名"});
    let source = json!({"type": "string", "maxLength": 16, "description": "用户指定了来源才填",
        "enum": ["auto", "local", "server", "radio", "netease", "qq", "kugou"]});
    let action = json!({"type": "string", "maxLength": 16, "enum": MusicAction::ALL.map(MusicAction::name)});
    let seconds = json!({"type": "integer", "minimum": 1, "maximum": 600, "description": "快进或后退多少秒，默认 10"});
    let symbol =
        json!({"symbol": {"type": "string", "maxLength": 100, "description": "名称或代码，例如 贵州茅台、黄金、美元"}});
    let tool = |name, group, description, properties: Value, required: &[&str]| Tool {
        name,
        group,
        description,
        schema: json!({"type": "object", "properties": properties, "additionalProperties": false, "required": required}),
    };
    let kinds = json!({"type": "string", "maxLength": 16, "enum": Kind::ALL.map(Kind::id),
        "description": "weather 天气，shares 股票基金和指数，rates 外汇和贵金属，coins 加密货币"});
    vec![
        tool(
            "show_page",
            "device",
            "让屏幕打开一个页面。用户要求屏幕显示、打开、切换到某个页面、城市或行情时使用。锁屏、息屏、待机都是 clock。",
            json!({"page": {"type": "string", "maxLength": 16, "enum": ["home", "weather", "forecast", "quotes", "music", "songs", "clock", "calendar"],
                    "description": "home 首页，forecast 未来几天，quotes 行情，music 正在播放，songs 歌单，calendar 日历"},
                "name": {"type": "string", "maxLength": 40, "description": "指定城市或行情时才填，例如 上海、比特币"}}),
            &["page"],
        ),
        tool(
            "volume",
            "device",
            "调整音量或静音。",
            json!({"change": {"type": "string", "maxLength": 8, "enum": ["up", "down", "mute", "unmute", "set"]},
                "percent": {"type": "integer", "minimum": 0, "maximum": 100, "description": "change 为 set 时的音量"}}),
            &["change"],
        ),
        tool(
            "music_place",
            "device",
            "选择由电脑还是 NOTE4 播放音乐。",
            json!({"place": {"type": "string", "maxLength": 8, "enum": ["computer", "note4"]}}),
            &["place"],
        ),
        tool(
            "data_source",
            "device",
            "查看或更换天气、行情的数据来源（信息源）。",
            json!({"kind": kinds, "name": {"type": "string", "maxLength": 40,
                "description": "来源的名称；用户只说换一个就填 next；只想知道有哪些就不填"}}),
            &["kind"],
        ),
        tool("music_status", "music", "查询正在播放的歌曲。", json!({}), &[]),
        tool(
            "music_control",
            "music",
            "播放音乐用 action=play，query 填歌名或歌手；也可以暂停、继续、切歌、停止、快进（forward）、后退（rewind）、从头放（restart），或用 switch 切换音源。用户只说了心情或场景时，由你选一首合适的歌。",
            json!({"action": action, "query": query, "source": source, "seconds": seconds}),
            &["action"],
        ),
        tool(
            "music_list",
            "music",
            "列出一个音源里有什么：radio 是电台，local 是本地歌曲，netease、qq、kugou 是热歌榜。用户问有哪些电台、有什么歌时使用。",
            json!({"source": {"type": "string", "maxLength": 16,
                "enum": ["local", "server", "radio", "netease", "qq", "kugou"]}}),
            &["source"],
        ),
        tool(
            "weather",
            "weather",
            "查询城市现在的天气和今后十天的预报。不填 city 时用默认城市。",
            json!({"city": {"type": "string", "maxLength": 60}}),
            &[],
        ),
        tool("quote", "quotes", "查询股票、指数、汇率、贵金属或加密货币的最新价格。", symbol.clone(), &["symbol"]),
        tool("quote_history", "quotes", "查询价格最近一天的走势。", symbol, &["symbol"]),
        tool(
            "memory_find",
            "memory",
            "查找用户让你记住的事和以前的对话，会找意思和读音相近的内容，并给出当时的时间。",
            json!({"keyword": {"type": "string", "maxLength": 80, "description": "要找的事，例如 停车位置；只想看某段时间的对话就留空"},
                "when": {"type": "string", "maxLength": 20, "description": "用户提到时间才填，例如 昨天、上周、12月20日"}}),
            &["keyword"],
        ),
    ]
});

/// Names of built-in tools as models see them.
pub const PREFIX: &str = "paper_";

/// What came of a request for music.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    /// No song was found. Somebody may have a better idea what to search for.
    Nothing(String),
}

/// Outcomes for the control page. Neither arguments nor results are kept.
#[derive(Default)]
pub struct ToolLog {
    recent: Mutex<VecDeque<Value>>,
    last: Mutex<HashMap<String, Value>>,
}

impl ToolLog {
    pub fn note(&self, name: &str, ok: bool) {
        let at = crate::localtime::now().strftime("%H:%M:%S").to_string();
        let entry = json!({"name": name, "ok": ok, "at": at});
        self.last.lock().insert(name.to_string(), entry.clone());
        let mut recent = self.recent.lock();
        recent.push_front(entry);
        recent.truncate(10);
    }
}

impl Core {
    /// Definitions of the tools a model may use now.
    pub fn model_tools(&self, config: &Config) -> Vec<Value> {
        let define = |name: String, description: &str, schema: &Value| json!({"type": "function", "function": {"name": name, "description": description, "parameters": schema}});
        let mut offered: Vec<Value> = TOOLS
            .iter()
            .filter(|t| config.allows(t.group) && !config.tools_off.iter().any(|name| name == t.name))
            .filter(|t| t.group != "memory" || config.memory_enabled)
            .filter(|t| t.name != "music_place" || config.has_note())
            .map(|t| define(format!("{PREFIX}{}", t.name), t.description, &t.schema))
            .collect();
        let queries = self.queries.list();
        let own = queries.iter().filter(|q| q.model_enabled);
        offered.extend(own.map(|q| define(format!("{PREFIX}{}", q.alias()), &q.purpose(), &q.schema())));
        offered
    }

    /// Everything the page shows about tools.
    pub fn catalog(&self) -> Value {
        let last = self.tool_log.last.lock();
        let named = |name: &str| last.get(&format!("{PREFIX}{name}")).cloned();
        let tools: Vec<Value> = TOOLS
            .iter()
            .map(|t| json!({"name": t.name, "group": t.group, "description": t.description, "last": named(t.name)}))
            .collect();
        let endpoints: Map<String, Value> =
            self.queries.list().iter().filter_map(|q| Some((q.id.clone(), named(&q.alias())?))).collect();
        json!({"tools": tools, "endpoints": endpoints, "prompt": crate::prompts::DEFAULT,
               "recent": self.tool_log.recent.lock().iter().collect::<Vec<_>>()})
    }

    /// Run a built-in tool a model chose. `offered` are the definitions it saw.
    pub async fn invoke(
        &self, offered: &[Value], alias: &str, arguments: &Map<String, Value>, transcript: &str,
    ) -> Res<String> {
        let allowed = self.model_tools(&self.config());
        let same = |list: &[Value]| list.iter().find(|t| t["function"]["name"] == alias).cloned();
        let Some(definition) = same(&allowed).filter(|d| same(offered).as_ref() == Some(d)) else {
            return mcp("这个功能已经关闭。");
        };
        if schema::valid(&definition["function"]["parameters"], &json!(arguments)) != Some(true) {
            return mcp("参数不完整或格式不对。");
        }
        let name = alias.strip_prefix(PREFIX).unwrap_or(alias);
        let value = self.execute(name, arguments, transcript).await?;
        Ok(clip(&value.to_string(), 6000).to_string())
    }

    async fn execute(&self, name: &str, arguments: &Map<String, Value>, transcript: &str) -> Res<Value> {
        let text = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("").trim();
        Ok(match name {
            "music_status" => {
                let m = self.player.snapshot();
                json!({"title": m.title, "artist": m.artist, "album": m.album, "source": m.source_label,
                       // It is only quiet while somebody talks.
                       "playing": !m.title.is_empty() && !m.paused, "paused": m.paused,
                       "position_seconds": m.position.round(),
                       "duration_seconds": m.duration.round()})
            }
            "music_control" => self.control_as_asked(arguments, transcript).await?,
            "show_page" => json!(self.show_page(text("page"), text("name")).await?),
            "volume" | "music_place" | "data_source" if !intents::device_action_supported(name, transcript) => {
                return refuse();
            }
            "volume" => {
                let percent = arguments.get("percent").and_then(Value::as_u64).unwrap_or(50).min(100);
                let change = match text("change") {
                    "up" => Loudness::Up,
                    "down" => Loudness::Down,
                    "mute" => Loudness::Mute,
                    "unmute" => Loudness::Unmute,
                    _ => Loudness::To(percent as u8),
                };
                json!(self.set_loudness(change).await?)
            }
            "music_place" => json!(self.move_music(text("place") == "note4", false).await?),
            "data_source" => self.change_source(text("kind"), text("name"))?,
            "music_list" => self.list_music(text("source")).await?,
            "weather" => {
                if intents::weather_negated(transcript) {
                    return refuse();
                }
                let (report, _, _) = self.weather_report(text("city")).await?;
                let mut value = json!(report);
                value["days"] = json!(report.coming());
                value
            }
            "quote" => {
                let (quote, stale) = self.look_up(text("symbol")).await.ok_or_else(unknown_quote)?;
                quotes::projection(&quote, stale)
            }
            "quote_history" => self.recent_prices(text("symbol")).await?,
            "memory_find" => self.find_memory(text("keyword"), text("when"), transcript)?,
            _ => {
                let query = self.queries.list().into_iter().find(|q| q.model_enabled && q.alias() == name);
                let Some(query) = query else { return refuse() };
                match query.ask(&self.http, transcript, arguments).await? {
                    queries::Answer::Sentence(text) | queries::Answer::Data(text) => json!(text),
                }
            }
        })
    }

    /// A model may choose the song, but not whether to play one. After an
    /// offer the user only has to agree.
    async fn control_as_asked(&self, arguments: &Map<String, Value>, transcript: &str) -> Res<Value> {
        let text = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("").trim();
        let Some(action) = MusicAction::parse(text("action")) else { return refuse() };
        let said = intents::music_command(transcript).map(|(said, _)| said);
        // There are more ways to ask for another song than words listed here,
        // and it does no harm.
        let another = matches!(action, MusicAction::Next | MusicAction::Previous) && !self.player.is_idle();
        let last = self.last_answer();
        // “好啊”, “第二个” and “都行” accept an offer.
        let accepted = action == MusicAction::Play
            && chars(transcript) <= 14
            && last.as_ref().is_some_and(|(_, answer)| intents::offers_music(answer));
        let asked = said == Some(action) || another || accepted || intents::music_action_supported(action, transcript);
        let poem = self.continues_words(transcript);
        if poem {
            return Err(Fail::Input("用户说的是刚才的内容，不是音乐，请直接接着说".into()));
        }
        if intents::refuses(transcript) || !asked {
            return refuse();
        }
        let source = if text("source").is_empty() { "auto" } else { text("source") };
        let seconds = arguments.get("seconds").and_then(Value::as_u64).unwrap_or(10).min(600).to_string();
        let query = match action {
            MusicAction::Forward | MusicAction::Rewind => &seconds,
            MusicAction::Switch => source.trim_start_matches("auto"),
            _ => text("query"),
        };
        // A kind of music is no name to search for.
        if action == MusicAction::Play && intents::is_mood(query) {
            return self.play_kind(&self.config(), query, source).await.map(|text| json!(text));
        }
        match self.control_music(action, query, source).await? {
            Outcome::Done(text) => Ok(json!(text)),
            Outcome::Nothing(text) => Err(Fail::Platform(format!("{text}{}", self.songs_to_choose()))),
        }
    }

    /// Prices of the last day, also of something the user has not listed.
    async fn recent_prices(&self, symbol: &str) -> Res<Value> {
        let (quote, _) = self.look_up(symbol).await.ok_or_else(unknown_quote)?;
        let symbol = quotes::symbol(&quote).to_string();
        let listed = self.state.lock().quotes.iter().any(|q| quotes::symbol(q) == symbol);
        let history = if listed {
            self.load_history(&symbol).await;
            self.state.lock().histories.get(&symbol).cloned().unwrap_or_default()
        } else {
            quotes::public::history(self.market(&self.config()), Some(&quote), &symbol).await
        };
        Ok(quotes::samples(&history))
    }

    /// What was said at a time or about something.
    fn find_memory(&self, keyword: &str, when: &str, transcript: &str) -> Res<Value> {
        if !self.config().memory_enabled {
            return refuse();
        }
        let now = crate::localtime::now();
        let span = recall::span(when, &now).or_else(|| recall::span(transcript, &now));
        if keyword.is_empty() && span.is_none() {
            return refuse();
        }
        let all = self.memory.all()?;
        let (found, elsewhere) = recall::look(&all, keyword, span, 5);
        let turn = |t: &Turn| json!({"time": recall::moment(t.at, &now), "user": t.transcript, "assistant": t.reply});
        let turns: Vec<Value> = found.turns.iter().map(turn).collect();
        let mut value = json!({"facts": found.facts, "conversations": turns});
        if elsewhere {
            value["note"] = json!("用户说的那段时间里没有找到，这些是其他时间的。");
        }
        Ok(value)
    }

    /// Playback control by voice. Every outcome is a sentence.
    pub async fn control_music(&self, action: MusicAction, query: &str, source: &str) -> Res<Outcome> {
        if matches!(action, MusicAction::Play | MusicAction::Stop) {
            self.keep_pending("", "auto").await;
        }
        if action == MusicAction::Stop {
            self.cancel_search();
        }
        let view = self.state.lock().here();
        let step = match action {
            MusicAction::Next => 1,
            MusicAction::Previous => -1,
            _ => 0,
        };
        // Stations are changed among themselves.
        if step != 0 && query == "radio" && self.player.snapshot().source != Some("radio") {
            return self.surprise("radio", &view).await.map(Outcome::Done);
        }
        if self.player.is_idle() && (step != 0 || action == MusicAction::Resume) {
            if step != 0
                && let Some(Ok(reply)) = self.player.play_beside(step).await
            {
                self.state.lock().view(&view).song_started();
                return Ok(Outcome::Done(reply));
            }
            return self.play_anything("auto", &view).await.map(Outcome::Done);
        }
        if action == MusicAction::Next {
            return self.another_song(&view).await.map(Outcome::Done);
        }
        let seconds = || query.parse::<f64>().unwrap_or(10.0);
        match action {
            MusicAction::Play => {}
            MusicAction::Forward => return self.go_to(seconds(), None).await.map(Outcome::Done),
            MusicAction::Rewind => return self.go_to(-seconds(), None).await.map(Outcome::Done),
            MusicAction::Restart => return self.go_to(0.0, Some(0.0)).await.map(Outcome::Done),
            MusicAction::Switch if query.is_empty() => {
                self.turn_shelf(&view, true);
                let library = self.player.library.tracks();
                let name = self.state.lock().shelf(&library).name();
                return Ok(Outcome::Done(format!("已切换到{name}。")));
            }
            MusicAction::Switch => return self.use_source(query).map(Outcome::Done),
            _ => return self.player.command(action, query).await.map(Outcome::Done),
        }
        if query.is_empty() {
            return self.play_anything(source, &view).await.map(Outcome::Done);
        }
        self.find_music(query, source, true).await
    }

    /// Go forward or back in the song, answered with a sentence.
    async fn go_to(&self, by: f64, to: Option<f64>) -> Res<String> {
        if self.player.is_idle() {
            return Ok("现在没有播放音乐。".into());
        }
        Ok(match self.player.seek(by, to).await? {
            None => "正在直播，不能快进或后退。".into(),
            Some(_) if to == Some(0.0) => "好的，从头播放。".into(),
            Some((position, _)) => {
                let (minutes, seconds) = (position as u32 / 60, position as u32 % 60);
                let minutes = if minutes > 0 { format!("{minutes}分") } else { String::new() };
                format!("已{}到{minutes}{seconds}秒。", if by > 0.0 { "快进" } else { "后退" })
            }
        })
    }

    /// The weather of a city, its name as the user knows it, and whether it is
    /// one of the user's own.
    pub(super) async fn weather_report(&self, city: &str) -> Res<(weather::Report, String, bool)> {
        let cities = self.config().cities.clone();
        let city = city.trim();
        let own = if matches!(city, "" | "当地" | "本地" | "这里" | "当前城市" | "默认") {
            cities.first()
        } else {
            // A recogniser writes 新化 for the 兴化 the user has in the list.
            cities.iter().find(|c| *c == city).or_else(|| cities.iter().find(|c| crate::sound::alike(c, city)))
        };
        let name = own.map_or_else(|| city.to_string(), String::clone);
        // What the screens show is recent enough most of the time.
        let known = self.state.lock().weathers.get(&name).and_then(|e| e.data.clone()).filter(|r| r.is_fresh());
        if let Some(report) = known {
            return Ok((report, name, own.is_some()));
        }
        let config = self.config();
        let report = weather::fetch(&self.http, &self.places, &self.sources, &config, &name).await?;
        Ok((report, name, own.is_some()))
    }

    /// Ask a weather service about the first city, whether it is used or not.
    pub async fn try_weather(&self, source: &'static Source, access: &Access) -> Res<String> {
        let city = self.config().cities[0].clone();
        let place = self.places.find(&self.http, &city).await?;
        let started = Instant::now();
        let answer = weather::services::ask(&self.http, source, access, &place).await;
        let problem = answer.as_ref().err().map_or("", |e| e.0.as_str());
        self.sources.note(Kind::Weather, source.id, started, problem);
        let report = answer?;
        Ok(format!("{city}现在{}，{:.0}°，预报 {} 天。", report.condition, report.temp_c, report.days.len()))
    }

    /// Ask every service of a kind for something it must know.
    pub async fn try_sources(&self, kind: Kind) {
        let config = self.config();
        let all = self.sources.ready(kind).into_iter().map(|source| {
            let config = &config;
            async move {
                match kind {
                    Kind::Weather => drop(self.try_weather(source, &self.sources.access(source.id)).await),
                    _ => self.market(config).check(source).await,
                }
            }
        });
        join_all(all).await;
        self.touch();
    }

    /// Answer an explicit weather question with real data or not at all.
    pub async fn answer_weather(&self, text: &str) -> Option<String> {
        let (city, days) = match intents::weather_ask(text, Clock::now().weekday as usize)? {
            WeatherAsk::Unclear => return Some("请再说一次要查询天气的城市。".into()),
            WeatherAsk::City(city, days) => (city, days),
        };
        Some(match self.weather_report(&city).await {
            // “周末” depends on the day it is there, not here.
            Ok((report, name, own)) => match days.and(intents::asked_days(text, report.weekday())) {
                days if intents::asks_for_rain(text) => {
                    let days = days.unwrap_or(0..1);
                    let answer = weather::spoken_rain(&report, days.clone());
                    format!("{answer}{}", weather::spoken_days(&report, &name, own, days))
                }
                Some(days) => weather::spoken_days(&report, &name, own, days),
                None => weather::spoken(&report, &name, own),
            },
            Err(e) => format!("抱歉，{e}"),
        })
    }

    /// Prices are not refreshed while nobody looks, so do it before answering.
    pub(super) async fn fresh_quotes(&self) {
        let fresh = self.state.lock().asked.get(&super::Ask::Quotes).is_some_and(|t| t.elapsed().as_secs() < 60);
        if !fresh {
            self.load_quotes().await;
        }
    }

    /// A price from the user's list, or else from the public search.
    async fn look_up(&self, name: &str) -> Option<(Quote, bool)> {
        self.fresh_quotes().await;
        {
            let s = self.state.lock();
            if let Some(quote) = quotes::find(&s.quotes, name).filter(|q| q.contains_key("price")) {
                return Some((quote.clone(), !s.quote_error.is_empty()));
            }
        }
        let config = self.config();
        let symbol = quotes::public::search(self.market(&config), name).await.into_iter().next()?;
        let quote = quotes::public::fetch(self.market(&config), &[symbol]).await.into_iter().next()??;
        Some((quote, false))
    }

    /// Answer an unambiguous price question.
    pub async fn answer_quote(&self, text: &str) -> Option<String> {
        let label = intents::quote_label(text)?;
        self.fresh_quotes().await;
        {
            let s = self.state.lock();
            if let Some(quote) = quotes::find(&s.quotes, &label).filter(|q| q.contains_key("price")) {
                return Some(quotes::spoken(quote, &label, !s.quote_error.is_empty()));
            }
        }
        // “苹果多少钱” may mean the fruit; these words do not.
        if !["股价", "行情", "汇率", "指数", "报价"].iter().any(|w| text.contains(w)) {
            return None;
        }
        let (quote, stale) = self.look_up(&label).await?;
        Some(quotes::spoken(&quote, &label, stale))
    }

    /// Save a fact the user asked to remember, and say what happened.
    pub async fn remember(&self, text: &str, epoch: u64) -> String {
        if !self.config().memory_enabled {
            return "记忆功能没有启用，这次没有保存。可以在“记忆”页启用。".into();
        }
        let _turn = self.memory_turn.lock().await;
        if self.memory_epoch() != epoch || !self.config().memory_enabled {
            return "记忆设置已改变，这次没有保存。".into();
        }
        match self.memory.remember(text) {
            Ok(Some(_)) => "好的，我记住了。".into(),
            Ok(None) => "你想让我记住什么？".into(),
            Err(_) => "抱歉，保存记忆失败了，这次没有记住。".into(),
        }
    }

    pub fn memory_epoch(&self) -> u64 {
        self.state.lock().memory_epoch
    }

    /// Change the memory from the control page.
    pub async fn edit_memory(&self, operation: &str, fact: &str, replacement: &str) -> Res<()> {
        let _turn = self.memory_turn.lock().await;
        // Answers that are still being spoken belong to the old state.
        if operation != "add_fact" {
            self.state.lock().memory_epoch += 1;
        }
        match operation {
            "add_fact" => self.memory.add_fact(fact),
            "edit_fact" => self.memory.edit_fact(fact, replacement),
            "delete_fact" => self.memory.delete_fact(fact),
            "clear_turns" => self.memory.clear_turns(),
            "clear_facts" => self.memory.clear_facts(),
            "clear_pending" => self.memory.set_pending("", "auto"),
            _ => Err(Fail::Input("请检查记忆操作或内容。".into())),
        }
    }
}
