//! The song list of the screens: what was searched for, or what a source has
//! to offer when nobody named a song.
//!
//! Every source has one list. The library is on this computer, stations and
//! hit lists are read when somebody looks at them and kept for a while.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use log::debug;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::music::Found;
use super::pages::{Page, View, turn};
use super::{Core, State};
use crate::config::Config;
use crate::music::library::LocalTrack;
use crate::music::online::{OnlineTrack, Provider};
use crate::music::radio;
use crate::render::Panel;
use crate::render::pages::LIST_ROWS;
use crate::render::scene;
use crate::util::{self, Res, input, platform};

/// The official pages of these sources are shown in a hidden window.
pub(super) const NO_DESKTOP: &str = "网易云、QQ 与酷狗音乐通过官方网页播放，没有桌面的主机不能使用。";
const NO_SERVER: &str = "还没有设置音乐服务器。请在控制页的“音乐 - 音乐服务器”中填写地址、用户名和密码。";

/// Somebody who looks for another source passes this one more quickly.
const REST: Duration = Duration::from_millis(600);

/// The order of sources the user did not put in another one.
const USUAL: [&str; 6] = ["local", "radio", "server", "netease", "qq", "kugou"];

/// Which songs the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shelf {
    /// What was searched for.
    Found,
    Local,
    Online(Provider),
}

impl Shelf {
    /// The shelf of a source, by its name in the settings.
    pub fn of(source: &str) -> Option<Self> {
        if source == "local" { Some(Self::Local) } else { Provider::parse(source).map(Self::Online) }
    }

    /// Whether its songs only play in the web pages of the source.
    pub fn is_web(self) -> bool {
        matches!(self, Self::Online(provider) if provider.is_web())
    }

    /// Also what was searched for.
    pub fn named(name: &str) -> Option<Self> {
        if name == "found" { Some(Self::Found) } else { Self::of(name) }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Found => "found",
            Self::Local => "local",
            Self::Online(provider) => provider.key(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Found => "搜索结果",
            Self::Local => "本地音乐",
            Self::Online(provider) => provider.short(),
        }
    }

    /// For a panel without much room.
    fn brief(self) -> &'static str {
        match self {
            Self::Found => "搜索",
            Self::Local => "本地",
            Self::Online(Provider::Radio) => "电台",
            Self::Online(Provider::Server) => "服务器",
            Self::Online(Provider::Netease) => "网易云",
            Self::Online(Provider::Qq) => "QQ",
            Self::Online(Provider::Kugou) => "酷狗",
        }
    }
}

/// What a source offers, as far as it is known.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Stock {
    tracks: Arc<Vec<OnlineTrack>>,
    /// When it was read, in Unix seconds.
    at: u64,
    /// A newer list. It is put out when somebody comes the next time, so that
    /// no song moves away under a finger.
    #[serde(skip)]
    next: Option<Arc<Vec<OnlineTrack>>>,
    #[serde(skip)]
    problem: String,
    #[serde(skip)]
    loading: bool,
}

pub(super) type Stocks = HashMap<Provider, Stock>;

/// What an online source has for somebody without a wish.
fn offer(provider: Provider) -> &'static str {
    match provider {
        Provider::Radio => "热门电台",
        Provider::Server => "随机歌曲",
        _ => "热歌榜",
    }
}

fn keeps(provider: Provider) -> u64 {
    if provider == Provider::Server { 1800 } else { 8 * 3600 }
}

/// Hit lists of the last days, so that switching to a service is instant.
pub(super) fn remembered(file: &Path) -> Stocks {
    std::fs::read(file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
}

/// The songs of one shelf.
pub(super) enum Songs {
    Library(Arc<Vec<LocalTrack>>),
    Found(Arc<Vec<Found>>),
    /// Saved stations come before those of the directory.
    Stock(Vec<OnlineTrack>, Arc<Vec<OnlineTrack>>),
}

impl Songs {
    pub fn len(&self) -> usize {
        match self {
            Self::Library(tracks) => tracks.len(),
            Self::Found(tracks) => tracks.len(),
            Self::Stock(first, tracks) => first.len() + tracks.len(),
        }
    }

    pub fn get(&self, index: usize) -> Option<Found> {
        match self {
            Self::Library(tracks) => tracks.get(index).cloned().map(Found::Local),
            Self::Found(tracks) => tracks.get(index).cloned(),
            Self::Stock(first, tracks) => {
                first.get(index).or_else(|| tracks.get(index - first.len())).cloned().map(Found::Online)
            }
        }
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        match self {
            Self::Library(tracks) => tracks.iter().position(|t| t.id == id),
            _ => (0..self.len()).position(|i| self.get(i).is_some_and(|song| song.id() == id)),
        }
    }

    pub fn all(&self) -> Vec<Found> {
        (0..self.len()).filter_map(|i| self.get(i)).collect()
    }
}

impl State {
    /// All shelves in the order of their buttons: the sources in the order
    /// the user gave them, then those that are only used when asked for.
    pub(super) fn shelves(&self) -> Vec<Shelf> {
        let found = (!self.found.is_empty()).then_some(Shelf::Found);
        let chosen = self.config.music_sources.iter().map(String::as_str);
        let others = USUAL.into_iter().filter(|source| !self.config.uses(source));
        let usable = |shelf: &Shelf| !(self.app.server && shelf.is_web());
        found.into_iter().chain(chosen.chain(others).filter_map(Shelf::of).filter(usable)).collect()
    }

    /// The shelf that is shown. Without a choice it is one that has songs.
    pub(super) fn shelf(&self, library: &[LocalTrack]) -> Shelf {
        match self.shelf {
            Some(shelf) if shelf != Shelf::Found || !self.found.is_empty() => return shelf,
            Some(_) if self.source.is_some() => return self.source.and_then(Shelf::of).unwrap_or(Shelf::Local),
            _ => {}
        }
        let online = |shelf: &Shelf| matches!(shelf, Shelf::Online(_));
        let other = self.shelves().into_iter().find(online).filter(|_| library.is_empty());
        other.unwrap_or(Shelf::Local)
    }

    pub(super) fn songs(&self, shelf: Shelf, library: &Arc<Vec<LocalTrack>>) -> Songs {
        match shelf {
            Shelf::Local => Songs::Library(library.clone()),
            Shelf::Found => Songs::Found(self.found.clone()),
            Shelf::Online(provider) => {
                let stock = self.stocks.get(&provider).map(|s| s.tracks.clone()).unwrap_or_default();
                if provider != Provider::Radio {
                    return Songs::Stock(Vec::new(), stock);
                }
                let saved = saved_stations(&self.config);
                let other = |t: &&OnlineTrack| !saved.iter().any(|s| s.locator == t.locator || s.title == t.title);
                let others = stock.iter().filter(other).cloned().collect();
                Songs::Stock(saved, Arc::new(others))
            }
        }
    }

    /// Why a shelf is empty.
    fn why_empty(&self, shelf: Shelf, folder: bool) -> String {
        let Shelf::Online(provider) = shelf else {
            return if folder {
                "音乐文件夹里没有歌曲。可以按左右键换一个音源，或者在控制页的“音乐”中选择别的文件夹。"
            } else {
                "找不到音乐文件夹。请在控制页的“音乐 - 本地音乐”中重新选择。"
            }
            .into();
        };
        match self.stocks.get(&provider) {
            Some(stock) if !stock.problem.is_empty() => stock.problem.clone(),
            _ => format!("正在读取{}的{}…", provider.label(), offer(provider)),
        }
    }

    pub(super) fn list_scene(
        &self, view: &View, library: &Arc<Vec<LocalTrack>>, folder: bool, panel: Panel,
    ) -> scene::List {
        let shelves = self.shelves();
        let shelf = self.shelf(library);
        let songs = self.songs(shelf, library);
        let count = songs.len();
        let selected = view.song.min(count.saturating_sub(1));
        let fit = panel.list_rows();
        let first = scene::window(selected, count, fit);
        let several = shelf == Shelf::Found;
        let rows = (first..count.min(first + fit)).filter_map(|i| Some(songs.get(i)?.row(several))).collect();
        scene::List {
            tabs: shelves.iter().map(|s| if panel == Panel::Note { s.brief() } else { s.name() }).collect(),
            tab: shelves.iter().position(|s| *s == shelf).unwrap_or(0),
            rows,
            selected: selected - first,
            place: (if count > 0 { selected + 1 } else { 0 }, count),
            message: if count == 0 { self.why_empty(shelf, folder) } else { self.list_message.clone() },
        }
    }

    /// What the control page needs to know about the shelves.
    pub(super) fn shelves_state(&self) -> Value {
        let row = |provider: &Provider| {
            let stock = self.stocks.get(provider).cloned().unwrap_or_default();
            let value = json!({"name": offer(*provider), "count": stock.tracks.len(), "loading": stock.loading,
                "problem": stock.problem, "at": stock.at});
            (provider.key().to_string(), value)
        };
        Value::Object(Provider::ALL.iter().map(row).collect())
    }
}

pub(super) fn saved_stations(config: &Config) -> Vec<OnlineTrack> {
    let station = |s: &crate::config::Link| {
        let mut track = OnlineTrack::new(Provider::Radio, &s.name, "", &s.url);
        track.album = "收藏的电台".into();
        track
    };
    config.stations.iter().map(station).collect()
}

impl Core {
    /// Show a source in the song list, and use it first from now on.
    pub(super) fn open_shelf(&self, view: &str, shelf: Shelf) {
        {
            let s = &mut *self.state.lock();
            s.shelf = Some(shelf);
            if let Shelf::Online(provider) = shelf {
                let stock = s.stocks.entry(provider).or_default();
                if let Some(next) = stock.next.take() {
                    stock.tracks = next;
                }
            }
            if shelf != Shelf::Found {
                (s.source, s.switched) = (Some(shelf.key()), true);
            }
            s.view(view).song = 0;
        }
        self.open_list(view);
        self.touch();
    }

    /// The next source, or the one before. On the playback page this opens
    /// the list.
    pub(super) fn turn_shelf(&self, view: &str, forward: bool) {
        let library = self.player.library.tracks();
        let shelf = {
            let s = self.state.lock();
            let shelves = s.shelves();
            let now = shelves.iter().position(|shelf| *shelf == s.shelf(&library)).unwrap_or(0);
            shelves[turn(now, shelves.len(), forward)]
        };
        self.open_shelf(view, shelf);
    }

    /// Open a shelf by its button.
    pub(super) fn pick_shelf(&self, view: &str, button: usize) {
        let shelf = self.state.lock().shelves().get(button).copied();
        if let Some(shelf) = shelf {
            self.open_shelf(view, shelf);
        }
    }

    /// Switch to a source the user named. Returns what to answer.
    pub fn use_source(&self, source: &str) -> Res<String> {
        let Some(shelf) = Shelf::of(source) else { return input("没有这个音源。") };
        if self.app().server && shelf.is_web() {
            return platform(NO_DESKTOP);
        }
        let view = self.state.lock().here();
        self.open_shelf(&view, shelf);
        let name = shelf.name();
        let server = shelf == Shelf::Online(Provider::Server);
        Ok(match shelf {
            Shelf::Local => format!("已切换到{name}，共 {} 首。", self.player.library.tracks().len()),
            _ if server && !self.player.server.is_ready(&self.player.server_config()) => NO_SERVER.into(),
            _ => format!("已切换到{name}。"),
        })
    }

    /// Open the list where the song that plays is.
    pub(super) fn open_list(&self, view: &str) {
        let playing = self.player.snapshot().track_id;
        let library = self.player.library.tracks();
        let shelf = {
            let s = &mut *self.state.lock();
            let shelf = s.shelf(&library);
            let songs = s.songs(shelf, &library);
            let position = playing.and_then(|id| songs.position(&id));
            s.list_message.clear();
            let v = s.view(view);
            if !v.open(Page::MusicList) {
                return;
            }
            v.song = position.unwrap_or(v.song).min(songs.len().saturating_sub(1));
            shelf
        };
        match shelf {
            Shelf::Local => self.rescan(),
            Shelf::Found => {}
            Shelf::Online(provider) => self.spawn(|me| async move {
                tokio::time::sleep(REST).await;
                let library = me.player.library.tracks();
                if me.state.lock().shelf(&library) == shelf {
                    me.stock(provider, false);
                }
            }),
        }
    }

    /// Read what a source offers, unless that is still good.
    fn stock(&self, provider: Provider, again: bool) {
        {
            let mut s = self.state.lock();
            let stock = s.stocks.entry(provider).or_default();
            let fresh = !stock.tracks.is_empty() && util::unix_now() as u64 <= stock.at + keeps(provider);
            if stock.loading || (fresh && !again) {
                return;
            }
            stock.loading = true;
            stock.problem.clear();
        }
        self.touch();
        self.spawn(move |me| async move {
            let read = me.read_stock(provider).await;
            {
                let mut s = me.state.lock();
                let stock = s.stocks.entry(provider).or_default();
                stock.loading = false;
                match read {
                    Ok(tracks) => {
                        stock.at = util::unix_now() as u64;
                        if stock.tracks.is_empty() || again {
                            (stock.tracks, stock.next) = (Arc::new(tracks), None);
                        } else {
                            stock.next = Some(Arc::new(tracks));
                        }
                    }
                    Err(e) => {
                        debug!("{}: {e}", provider.label());
                        stock.problem = e.to_string();
                    }
                }
            }
            me.touch();
            if provider.is_web() {
                me.remember_charts();
            }
        });
    }

    async fn read_stock(&self, provider: Provider) -> Res<Vec<OnlineTrack>> {
        let tracks = match provider {
            Provider::Radio => {
                let station = |s: radio::Station| {
                    let mut track = OnlineTrack::new(provider, &s.name, "", &s.url);
                    track.album = "热门电台".into();
                    track
                };
                radio::search(&self.http, "").await?.into_iter().map(station).collect()
            }
            Provider::Server => {
                let config = self.player.server_config();
                if !self.player.server.is_ready(&config) {
                    return platform(NO_SERVER);
                }
                self.player.server.random(&self.http, &config).await?
            }
            _ => self.player.web.chart(provider).await?,
        };
        if tracks.is_empty() { platform(format!("{}没有返回内容。", provider.label())) } else { Ok(tracks) }
    }

    fn remember_charts(&self) {
        let charts: Stocks = {
            let s = self.state.lock();
            let known = s.stocks.iter().filter(|(p, stock)| p.is_web() && !stock.tracks.is_empty());
            let newest = |stock: &Stock| Stock {
                tracks: stock.next.clone().unwrap_or_else(|| stock.tracks.clone()),
                at: stock.at,
                ..Stock::default()
            };
            known.map(|(p, stock)| (*p, newest(stock))).collect()
        };
        let file = self.paths.cache().join("charts.json");
        tokio::task::spawn_blocking(move || {
            if let Ok(text) = serde_json::to_vec(&charts)
                && let Err(e) = util::write_private(&file, &text)
            {
                debug!("charts: {e}");
            }
        });
    }

    /// The songs of a source for the control page, once they are known.
    pub async fn shelf_page(&self, source: &str, again: bool) -> Res<Value> {
        let Some(Shelf::Online(provider)) = Shelf::of(source) else { return input("没有这个音源。") };
        self.stock(provider, again);
        for _ in 0..400 {
            if !self.state.lock().stocks.get(&provider).is_some_and(|s| s.loading) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut s = self.state.lock();
        let stock = s.stocks.entry(provider).or_default();
        if let Some(next) = stock.next.take() {
            stock.tracks = next;
        }
        let songs: Vec<Value> = stock.tracks.iter().map(|t| Found::Online(t.clone()).public()).collect();
        Ok(json!({"name": offer(provider), "tracks": songs, "problem": stock.problem, "at": stock.at}))
    }

    /// Songs a source offers, read now if they are not known.
    pub(super) async fn offered(&self, provider: Provider) -> Res<Vec<Found>> {
        // The user's own stations are known without asking anybody.
        if provider != Provider::Radio || self.config().stations.is_empty() {
            self.shelf_page(provider.key(), false).await?;
        }
        let library = self.player.library.tracks();
        let s = self.state.lock();
        let songs = s.songs(Shelf::Online(provider), &library).all();
        let problem = s.stocks.get(&provider).map(|s| s.problem.clone()).unwrap_or_default();
        if songs.is_empty() && !problem.is_empty() { platform(problem) } else { Ok(songs) }
    }

    /// The list a song is in: the one it was chosen from, if that is known.
    pub(super) fn shelf_with(&self, id: &str, from: Option<Shelf>) -> Option<(Shelf, Songs, usize)> {
        let library = self.player.library.tracks();
        let s = self.state.lock();
        let first = [from.unwrap_or(s.shelf(&library)), Shelf::Found, Shelf::Local];
        first.into_iter().chain(s.shelves()).find_map(|shelf| {
            let songs = s.songs(shelf, &library);
            songs.position(id).map(|index| (shelf, songs, index))
        })
    }

    /// Turn over a page of the list.
    pub(super) fn turn_list(&self, view: &str, forward: bool) {
        let count = self.list_length();
        let mut s = self.state.lock();
        let v = s.view(view);
        // The selection stays at its place on the page.
        let step = LIST_ROWS as isize * if forward { 1 } else { -1 };
        v.song = v.song.saturating_add_signed(step).min(count.saturating_sub(1));
        s.list_message.clear();
    }

    pub(super) fn list_length(&self) -> usize {
        let library = self.player.library.tracks();
        let s = self.state.lock();
        s.songs(s.shelf(&library), &library).len()
    }
}
