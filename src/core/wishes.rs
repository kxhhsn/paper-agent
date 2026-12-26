//! Wishes about the device itself: what the screens show, how loud it is,
//! where music is heard, and where data comes from.
//!
//! Short sentences are carried out at once. For everything else a model has
//! the same abilities as tools.

use serde_json::{Value, json};

use super::pages::Page;
use super::shelves::Shelf;
use super::{Ask, Core};
use crate::audio::VolumeKey;
use crate::config::Config;
use crate::intents::{self, DeviceAsk, Loudness};
use crate::music::library::LocalTrack;
use crate::music::online::Provider;
use crate::quotes;
use crate::sources::{Kind, Source};
use crate::util::{Fail, Res, input};
use crate::weather;

/// Songs or stations that are listed for a model, and songs of the library.
const LISTED: usize = 20;
const OWN_LISTED: usize = 60;

impl Core {
    /// Carry out a short sentence. `None` if it is about something else.
    pub(super) async fn device_wish(&self, text: &str) -> Option<String> {
        let reply = match intents::device_ask(text)? {
            DeviceAsk::Stations => Ok(self.tell_stations()),
            DeviceAsk::Volume(change) => self.set_loudness(change).await,
            DeviceAsk::Place { note, play } => self.move_music(note, play).await,
            DeviceAsk::Show { page, name, tell } => {
                let shown = self.show_item(page, &name).await?;
                match self.tell_item(&shown).await.filter(|_| tell) {
                    Some(told) => Ok(told),
                    None => Ok(format!("好的，已打开{}。", shown.title())),
                }
            }
        };
        Some(reply.unwrap_or_else(|e| e.to_string()))
    }

    /// Open the page of a city or a price that the screens know.
    async fn show_item(&self, page: &str, name: &str) -> Option<Shown> {
        if page != "weather" {
            if self.state.lock().quotes.is_empty() {
                self.load_quotes().await;
            }
            let found = {
                let s = &mut *self.state.lock();
                let found = quotes::find(&s.quotes, name).map(|q| (quotes::symbol(q).to_string(), quotes::row(q).0));
                let position = |symbol: &str| s.quotes.iter().position(|q| quotes::symbol(q) == symbol);
                found.and_then(|(symbol, label)| Some((position(&symbol)?, label)))
            };
            if let Some((position, label)) = found {
                let view = self.state.lock().here();
                self.state.lock().view(&view).asset = position;
                self.open_page(&view, Page::Assets);
                self.touch();
                return Some(Shown::Price(label));
            }
        }
        if page == "quotes" {
            return None;
        }
        let city = {
            let config = self.config();
            let same = |c: &&String| *c == name || name.strip_suffix('市') == Some(c) || crate::sound::alike(c, name);
            config.cities.iter().position(|c| same(&c)).map(|i| (i, config.cities[i].clone()))
        };
        let (position, city) = city?;
        let view = self.state.lock().here();
        self.state.lock().view(&view).city = position;
        self.open_page(&view, Page::Weather);
        self.touch();
        Some(Shown::Weather(city))
    }

    /// What is seen on the screen now, in a sentence.
    async fn tell_item(&self, shown: &Shown) -> Option<String> {
        match shown {
            Shown::Price(name) => {
                self.fresh_quotes().await;
                let s = self.state.lock();
                let quote = quotes::find(&s.quotes, name).filter(|q| q.contains_key("price"))?;
                Some(quotes::spoken(quote, name, !s.quote_error.is_empty()))
            }
            Shown::Weather(city) => {
                let (report, name, own) = self.weather_report(city).await.ok()?;
                Some(weather::spoken(&report, &name, own))
            }
        }
    }

    /// Open a page for a model. `name` is a city, a price or a source of songs.
    pub(super) async fn show_page(&self, page: &str, name: &str) -> Res<String> {
        let view = self.state.lock().here();
        if !name.is_empty() && matches!(page, "weather" | "forecast" | "quotes") {
            let Some(shown) = self.show_item(if page == "forecast" { "weather" } else { page }, name).await else {
                let s = self.state.lock();
                let known = if page == "quotes" {
                    s.quotes.iter().map(|q| quotes::row(q).0).collect::<Vec<_>>().join("、")
                } else {
                    s.config.cities.join("、")
                };
                return input(format!("屏幕上没有“{name}”，现有：{known}。可以在控制页面添加。"));
            };
            self.turn_forecast(&view, page == "forecast");
            return Ok(format!("好的，已打开{}。", shown.title()));
        }
        if page == "songs" && !name.is_empty() {
            return self.use_source(name);
        }
        let (action, title) = match page {
            "home" => ("home", "首页"),
            "weather" => ("open_weather", "天气页面"),
            "forecast" => ("open_weather", "天气预报"),
            "quotes" => ("open_assets", "行情页面"),
            "music" => ("open_music", "音乐页面"),
            "songs" => ("music_list", "歌单"),
            "clock" => ("open_clock", "时钟"),
            "calendar" => ("open_calendar", "日历"),
            _ => return input("没有这个页面。"),
        };
        self.action(&view, action, true).await?;
        if page == "forecast" || page == "weather" {
            self.turn_forecast(&view, page == "forecast");
        }
        Ok(format!("好的，已打开{title}。"))
    }

    /// Change how loud it is, and tell how loud that is.
    pub(super) async fn set_loudness(&self, change: Loudness) -> Res<String> {
        let key = match change {
            Loudness::Up => VolumeKey::Up,
            Loudness::Down => VolumeKey::Down,
            Loudness::To(percent) => VolumeKey::To(percent),
            Loudness::Unmute => VolumeKey::Unmute,
            // Saying it twice does not mean the opposite.
            Loudness::Mute if self.state.lock().volume.is_some_and(|(v, _)| v.muted) => VolumeKey::To(0),
            Loudness::Mute => VolumeKey::Mute,
        };
        // Whoever only says “louder” hardly hears five percent.
        let twice = matches!(change, Loudness::Up | Loudness::Down);
        let mut volume = self.change_volume(key, true).await;
        if twice && volume.is_some() {
            volume = self.change_volume(key, true).await;
        }
        match volume {
            Some(volume) if volume.muted => Ok("已静音。".into()),
            Some(volume) => Ok(format!("音量 {}%。", volume.percent)),
            None => Err(Fail::Service("无法调整音量，请检查系统的声音输出。".into())),
        }
    }

    /// Hear the music on the NOTE4 or on this computer from now on.
    pub(super) async fn move_music(&self, note: bool, play: bool) -> Res<String> {
        let config = self.config();
        let id = config.screens.iter().find(|s| s.note.is_some()).map(|s| s.id.clone());
        let id = match (note, id) {
            (false, _) => String::new(),
            (true, Some(id)) => id,
            (true, None) => return input("还没有添加 NOTE4，可以在控制页面的“屏幕”中搜索并添加。"),
        };
        self.set_config(&json!({"music_screen": id}))?;
        let place = if note { "NOTE4" } else { "电脑" };
        if play && self.player.is_idle() {
            let view = self.state.lock().here();
            return self.play_anything("auto", &view).await;
        }
        Ok(format!("音乐改由{place}播放。"))
    }

    fn tell_stations(&self) -> String {
        let config = self.config();
        let names: Vec<&str> = config.stations.iter().map(|s| s.name.as_str()).collect();
        if names.is_empty() {
            return "还没有收藏电台，可以在控制页面的“音乐”中添加。".into();
        }
        let more = if names.len() > 8 { "等" } else { "" };
        let listed = names[..names.len().min(8)].join("、");
        format!("收藏了 {} 个电台：{listed}{more}。说“播放”加电台名就可以收听。", names.len())
    }

    /// What a source has to offer, for a model.
    pub(super) async fn list_music(&self, source: &str) -> Res<Value> {
        let Some(shelf) = Shelf::of(if source.is_empty() { "local" } else { source }) else {
            return input("没有这个音源。");
        };
        let (count, songs) = match shelf {
            Shelf::Online(provider) => {
                let songs = self.offered(provider).await?;
                (songs.len(), songs)
            }
            _ => {
                let tracks = self.player.library.tracks();
                let some = self.some_songs(OWN_LISTED).into_iter().map(super::music::Found::Local).collect();
                (tracks.len(), some)
            }
        };
        let row = |song: &super::music::Found| {
            let (title, about) = song.row(false);
            if about.is_empty() { title } else { format!("{title}（{about}）") }
        };
        let most = if shelf == Shelf::Local { OWN_LISTED } else { LISTED };
        let listed: Vec<String> = songs.iter().take(most).map(row).collect();
        let part = if listed.len() < count { "这只是其中一部分" } else { "这是全部" };
        let mut value = json!({"source": shelf.name(), "count": count, "songs": listed, "note": part});
        if shelf == Shelf::Online(Provider::Radio) {
            value["saved_by_user"] = json!(self.config().stations.iter().map(|s| &s.name).collect::<Vec<_>>());
        }
        Ok(value)
    }

    /// Songs from all over the library, and others every time.
    fn some_songs(&self, most: usize) -> Vec<LocalTrack> {
        let tracks = self.player.library.tracks();
        let first = rand::random_range(0..tracks.len().max(1));
        let stride = (tracks.len() / most).max(1);
        (0..tracks.len().min(most)).map(|i| tracks[(first + i * stride) % tracks.len()].clone()).collect()
    }

    /// Some songs that can be played, for a model that has to choose one.
    pub(super) fn songs_to_choose(&self) -> String {
        let some = self.some_songs(LISTED);
        let names: Vec<String> = some.iter().map(|t| format!("{} {}", t.artist, t.title).trim().to_string()).collect();
        let config = self.config();
        let catalogues = config.music_sources.iter().any(|name| !matches!(name.as_str(), "local" | "radio"));
        match (names.is_empty(), catalogues) {
            (true, true) => "可以点在线音源里的任何歌曲。".into(),
            (true, false) => String::new(),
            (false, true) => {
                format!("例如 query=“{}”。本地有{}等，也可以点在线音源里的其他歌曲。", names[0], names.join("、"))
            }
            (false, false) => format!("例如 query=“{}”。只能播放本地的歌曲：{}。", names[0], names.join("、")),
        }
    }

    /// Ask another service for the weather or for prices from now on. Without
    /// a name it only tells which there are; `next` is any other one.
    pub(super) fn change_source(&self, kind: &str, name: &str) -> Res<Value> {
        let Some(kind) = Kind::parse(kind) else { return input("没有这类数据。") };
        let config = self.config();
        let ready = self.sources.ready(kind);
        let now = kind.preferred(&config);
        let at = ready.iter().position(|source| source.id == now).unwrap_or(0);
        if name.is_empty() {
            let names: Vec<&str> = ready.iter().map(|source| source.name).collect();
            return Ok(json!({"data": kind.name(), "used_now": names.get(at), "available": names}));
        }
        let wanted = name.to_lowercase();
        let named = |source: &&&'static Source| {
            source.id == wanted || source.name.to_lowercase().contains(&wanted) || wanted.contains(source.name)
        };
        let next = match name {
            "next" if ready.len() > 1 => Some(ready[(at + 1) % ready.len()]),
            "next" => return input(format!("{}只有一个可用的来源，其他来源需要先填写密钥。", kind.name())),
            _ => ready.iter().find(named).copied(),
        };
        let Some(next) = next else {
            return input(format!("没有可用的来源“{name}”，它可能需要先在控制页面填写密钥。"));
        };
        let field = match kind {
            Kind::Weather => "weather_source",
            Kind::Shares => "share_source",
            Kind::Rates => "rate_source",
            Kind::Coins => "coin_source",
        };
        self.set_config(&json!({field: next.id}))?;
        {
            // The screens show the new data at once.
            let mut s = self.state.lock();
            s.asked.retain(|ask, _| matches!(ask, Ask::Models));
        }
        self.wake.notify_one();
        Ok(json!(format!("{}的数据来源已改为{}。", kind.name(), next.name)))
    }

    /// What a model cannot know about the device it speaks through.
    pub(super) fn about(&self, config: &Config) -> String {
        let model = if config.online_chat() { &config.online_model } else { &config.text_model };
        let mut about = format!(
            "你是 Paper Agent 的语音助手，控制用户的墨水屏、音乐和数据看板。当前对话模型：{model}。\
                回答会被朗读，不用表情符号和列表。没有闹钟、提醒和家电控制功能，除非提供了相应的工具。"
        );
        let list = |names: Vec<String>| names[..names.len().min(12)].join("、");
        let mut add = |title: &str, names: Vec<String>| {
            if !names.is_empty() {
                about.push_str(&format!("{title}：{}。", list(names)));
            }
        };
        if config.allows("device") {
            add("屏幕上的行情", config.quotes.iter().map(|q| q.name.clone()).collect());
            add("屏幕上的城市", config.cities.clone());
        }
        if config.allows("music") {
            add("收藏的电台", config.stations.iter().map(|s| s.name.clone()).collect());
        }
        about
    }
}

/// What a page was opened for.
enum Shown {
    Price(String),
    Weather(String),
}

impl Shown {
    fn title(&self) -> String {
        match self {
            Self::Price(name) => format!("{name}的行情"),
            Self::Weather(city) => format!("{city}的天气"),
        }
    }
}
