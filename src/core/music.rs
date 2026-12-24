//! Finding and choosing songs from every source the user enabled.

use std::sync::Arc;
use std::time::{Duration, Instant};

use log::warn;
use serde_json::{Value, json};

use super::pages::{Page, SHARED};
use super::shelves::{self, Shelf, Songs};
use super::tools::Outcome;
use super::{COVER_DELAY, Core};
use crate::covers;
use crate::intents::{FollowUp, MusicAction, follow_up};
use crate::memory::Pending;
use crate::music::library::{self, LocalTrack, music_name};
use crate::music::online::{OnlineTrack, Provider, RESULT_LIMIT};
use crate::music::player::{Snapshot, cover_path};
use crate::music::radio;
use crate::music::web::Account;
use crate::render::scene;
use crate::util::{Fail, Res, chars, input, platform};

#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Local(LocalTrack),
    Online(OnlineTrack),
}

impl Found {
    pub fn id(&self) -> String {
        match self {
            Self::Local(t) => t.id.clone(),
            Self::Online(t) => t.id(),
        }
    }

    /// The two lines of a list. `labelled` tells where the song is from.
    pub fn row(&self, labelled: bool) -> (String, String) {
        let (title, artist) = self.names();
        let (label, album) = match self {
            Self::Local(_) => ("本地", ""),
            Self::Online(t) => (t.provider.short(), t.album.as_str()),
        };
        let parts = [artist, if labelled { label } else { "" }, album];
        let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        (title.to_string(), parts.join(" · "))
    }

    fn names(&self) -> (&str, &str) {
        match self {
            Self::Local(t) => (&t.title, &t.artist),
            Self::Online(t) => (&t.title, &t.artist),
        }
    }

    pub fn public(&self) -> Value {
        let (title, artist) = self.names();
        let (source, label, album, seconds) = match self {
            Self::Local(t) => ("local", "本地", t.album.as_str(), t.seconds),
            Self::Online(t) => (t.provider.key(), t.provider.label(), t.album.as_str(), t.length),
        };
        json!({"id": self.id(), "title": title, "artist": artist, "source": source, "source_label": label,
               "album": album, "seconds": seconds})
    }
}

/// How well a track answers a request: 3 names title and artist, 2 the exact
/// title, 1 only contains the words.
fn score(query: &str, track: &Found) -> u8 {
    let (title, artist) = track.names();
    // Services put remarks behind the title, most of all behind that of the
    // version everybody knows.
    let title = if matches!(track, Found::Online(_)) { library::bare(title) } else { title };
    let (title, artist) = (music_name(title), music_name(artist));
    if query == title {
        return 2;
    }
    let both = [
        format!("{artist}{title}"),
        format!("{title}{artist}"),
        format!("{artist}的{title}"),
        format!("{title}的{artist}"),
    ];
    if !artist.is_empty() && both.iter().any(|b| b == query) {
        return 3;
    }
    (!query.is_empty() && title.contains(query)) as u8
}

/// Best matches first, and how many share the best score. Otherwise the order
/// of the source counts, but nobody wants to hear a mere piece of a song.
pub fn rank(query: &str, mut tracks: Vec<Found>) -> (Vec<Found>, usize) {
    let query = music_name(query);
    let piece = |t: &Found| matches!(t, Found::Online(t) if (1..100).contains(&t.length));
    tracks.sort_by_cached_key(|t| (std::cmp::Reverse(score(&query, t)), piece(t)));
    let best = tracks.first().map_or(0, |t| score(&query, t));
    let equal =
        tracks.iter().filter(|t| score(&query, t) == best && (best >= 2 || matches!(t, Found::Local(_)))).count();
    (tracks, equal)
}

/// Aborts a search when the request that waits for it is given up.
struct Abandon(tokio::task::AbortHandle);

impl Drop for Abandon {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Core {
    /// Sources to search: the one the user switched to, then the others in the
    /// order of the settings.
    fn sources(&self, source: &str) -> Res<Vec<String>> {
        let s = self.state.lock();
        let enabled = s.config.music_sources.iter().map(String::as_str);
        let sources: Vec<&str> = match source {
            "auto" => s.source.into_iter().chain(enabled.filter(|name| Some(*name) != s.source)).collect(),
            "online" => enabled.filter(|name| *name != "local").collect(),
            _ if Shelf::of(source).is_some() => vec![source],
            _ => return input("没有这个音源。"),
        };
        Ok(sources.into_iter().map(String::from).collect())
    }

    /// Look for songs; with `play` the best match starts right away.
    pub async fn find_music(&self, query: &str, source: &str, play: bool) -> Res<Outcome> {
        let query = query.trim();
        if chars(query) > 120 || (query.is_empty() && source != "radio") {
            return input("请输入歌名或歌手，最多 120 字。");
        }
        let sources = self.sources(source)?;
        let Some(me) = self.me.upgrade() else { return platform("搜索已取消。") };
        self.cancel_search();
        let query = query.to_string();
        let task = tokio::spawn(async move { me.search_sources(&query, &sources, play).await });
        let id = {
            let mut s = self.state.lock();
            s.search_message = "正在搜索歌曲…".into();
            s.searches += 1;
            s.search = Some((s.searches, task.abort_handle()));
            s.searches
        };
        self.touch();
        let _abandon = Abandon(task.abort_handle());
        let result = task.await.unwrap_or_else(|_| platform("搜索已取消。"));
        {
            let mut s = self.state.lock();
            if s.search.as_ref().is_some_and(|(current, _)| *current == id) {
                s.search = None;
            }
        }
        self.touch();
        result
    }

    pub fn cancel_search(&self) {
        if let Some((_, task)) = self.state.lock().search.take() {
            task.abort();
        }
    }

    async fn search_sources(&self, query: &str, sources: &[String], play: bool) -> Res<Outcome> {
        let mut errors: Vec<String> = Vec::new();
        let mut needs_login = None;
        for source in sources {
            match self.search_source(query, source, play).await {
                Ok(Some(message)) => {
                    // The user's own music has all of the song, if it is there.
                    let whole = if play && sources.len() > 1 { self.whole_song(query, sources).await } else { None };
                    return Ok(Outcome::Done(whole.unwrap_or(message)));
                }
                Ok(None) => {}
                Err(Fail::Platform(text)) => {
                    if text.contains("登录") && needs_login.is_none() {
                        needs_login = Some(source.clone());
                    }
                    if !errors.contains(&text) {
                        errors.push(text);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        let failed = !errors.is_empty();
        let mut message = if failed {
            errors.join(" ")
        } else if query.is_empty() {
            "还没有收藏电台，可以在控制页的“音乐 - 网络电台”中添加。".into()
        } else {
            format!("没有找到“{query}”。")
        };
        self.state.lock().found = Arc::default();
        if play
            && !query.is_empty()
            && let Some(source) = needs_login
            && self.keep_pending(query, &source).await
        {
            message.push_str(&format!(" 登录后说“再试一下”，我会重试《{query}》。"));
        }
        self.state.lock().search_message = message.clone();
        Ok(if failed { Outcome::Done(message) } else { Outcome::Nothing(message) })
    }

    /// Play a song from the library or the own server instead of the piece of
    /// it that a service has just begun.
    async fn whole_song(&self, query: &str, sources: &[String]) -> Option<String> {
        if !self.player.snapshot().trial {
            return None;
        }
        for source in sources {
            let tracks: Vec<Found> = match Provider::parse(source) {
                None => self.player.find_local(query).await.into_iter().map(Found::Local).collect(),
                Some(Provider::Server) => self.search_provider(Provider::Server, query).await.unwrap_or_default(),
                Some(_) => continue,
            };
            let wanted = music_name(query);
            if let Some(track) = tracks.into_iter().find(|t| score(&wanted, t) >= 2)
                && let Ok(reply) = self.play_found(&[track], 0).await
            {
                self.started(Shelf::of(source)?);
                return Some(reply);
            }
        }
        None
    }

    async fn search_provider(&self, provider: Provider, query: &str) -> Res<Vec<Found>> {
        let found = match provider {
            Provider::Radio => {
                let config = self.config();
                let named = radio::saved(&config.stations, query);
                let named = |t: &OnlineTrack| named.iter().any(|s| s.url == t.locator);
                shelves::saved_stations(&config).into_iter().filter(named).collect()
            }
            Provider::Server => {
                let server = &self.player.server;
                server.search(&self.http, &self.player.server_config(), query).await?
            }
            _ => self.player.web.search(provider, query).await?,
        };
        Ok(found.into_iter().map(Found::Online).collect())
    }

    /// Search one source. `None` means it has nothing.
    async fn search_source(&self, query: &str, source: &str, play: bool) -> Res<Option<String>> {
        let tracks: Vec<Found> = match Provider::parse(source) {
            Some(provider) => self.search_provider(provider, query).await?,
            None => self.player.find_local(query).await.into_iter().map(Found::Local).collect(),
        };
        if tracks.is_empty() {
            return Ok(None);
        }
        let (mut ranked, equal) = rank(query, tracks);
        ranked.truncate(RESULT_LIMIT);
        if play {
            let mut reply = self.play_found(&ranked, 0).await?;
            // Somebody who names an artist wants to hear all of it.
            let several = source == "local" && equal > 1;
            if several {
                reply = format!("找到 {} 首，{reply}", ranked.len());
            }
            let mut s = self.state.lock();
            let listed = several || matches!(ranked[0], Found::Online(_));
            s.shelf = Some(if listed { Shelf::Found } else { Shelf::Local });
            s.found = Arc::new(ranked);
            s.search_message = reply.clone();
            return Ok(Some(reply));
        }
        self.show_results(ranked, true);
        let count = self.state.lock().found.len();
        Ok(Some(format!("找到 {count} 首，请选择歌曲。")))
    }

    /// Put songs into the list; with `open` the screens show them.
    fn show_results(&self, tracks: Vec<Found>, open: bool) {
        {
            let mut s = self.state.lock();
            s.search_message = format!("共 {} 首", tracks.len());
            s.found = Arc::new(tracks);
            s.shelf = Some(Shelf::Found);
            s.list_message.clear();
            let v = s.view(SHARED);
            (v.song, v.song_cover, v.song_cover_due) = (0, 0, None);
            if open {
                v.open(Page::MusicList);
                v.used = Instant::now();
            }
        }
        self.fetch_list_cover();
        self.touch();
    }

    /// Lists a user can look through on the control page.
    pub async fn browse_music(&self, list: &str, id: &str) -> Res<Value> {
        let server = &self.player.server;
        let config = self.player.server_config();
        let tracks = match list {
            "playlists" => {
                let lists = server.playlists(&self.http, &config).await?;
                let row = |(name, id): &(String, String)| json!({"name": name, "id": id});
                return Ok(json!({"playlists": lists.iter().map(row).collect::<Vec<_>>()}));
            }
            "playlist" => server.playlist(&self.http, &config, id).await?,
            "random" => server.random(&self.http, &config).await?,
            _ => return input("没有这个歌单。"),
        };
        if tracks.is_empty() {
            return platform("这个歌单是空的。");
        }
        self.show_results(tracks.into_iter().map(Found::Online).collect(), false);
        Ok(json!({"message": "已列出歌单里的歌曲。"}))
    }

    /// “播放音乐” names no song: go on with what is there, or pick something.
    pub(super) async fn play_anything(&self, source: &str) -> Res<String> {
        // Somebody who has just switched to a source wants to hear that.
        if source == "auto" && !self.state.lock().switched {
            if !self.player.is_idle() {
                return self.player.command(MusicAction::Resume, "").await;
            }
            if let Some(Ok(reply)) = self.player.play_again().await {
                self.state.lock().view(SHARED).open(Page::Music);
                return Ok(reply);
            }
        }
        self.surprise(source).await
    }

    /// Play something from the first source that has anything.
    pub(super) async fn surprise(&self, source: &str) -> Res<String> {
        let mut problem = None;
        let chosen = self.state.lock().source;
        for name in self.sources(source)? {
            let Some(provider) = Provider::parse(&name) else {
                self.player.rescan(Duration::from_secs(60)).await;
                match self.player.play_random().await {
                    Some(Ok(reply)) => {
                        self.started(Shelf::Local);
                        return Ok(reply);
                    }
                    Some(Err(e)) => problem = Some(e),
                    None => {}
                }
                continue;
            };
            // Without an account these mostly answer that one is needed.
            let known = !provider.is_web() || self.player.web.account(provider) == Account::SignedIn;
            if source == "auto" && chosen != Some(provider.key()) && !known {
                continue;
            }
            let list = match self.offered(provider).await {
                Ok(list) => list,
                Err(e) => {
                    problem = Some(e);
                    continue;
                }
            };
            // The user's own station is the first of the list.
            let radio = provider == Provider::Radio;
            let first = if radio || list.is_empty() { 0 } else { rand::random_range(0..list.len()) };
            // Many hits are only for members, so the next ones get a chance.
            for index in (0..list.len().min(3)).map(|i| (first + i) % list.len()) {
                match self.play_found(&list, index).await {
                    Ok(reply) => {
                        self.started(Shelf::Online(provider));
                        return Ok(reply);
                    }
                    Err(e) => {
                        let login = e.to_string().contains("需要登录");
                        problem = Some(e);
                        if login {
                            break;
                        }
                    }
                }
            }
        }
        match problem {
            Some(e) => Err(e),
            None => Ok("还没有可以播放的音乐。请在控制页的“音乐”中选择文件夹，或添加其他音源。".into()),
        }
    }

    /// A song of this shelf plays now. Show it, and open the list there.
    fn started(&self, shelf: Shelf) {
        {
            let mut s = self.state.lock();
            (s.shelf, s.switched) = (Some(shelf), false);
            s.list_message.clear();
            s.view(SHARED).open(Page::Music);
        }
        self.settle_cover(true);
        self.touch();
    }

    async fn play_found(&self, list: &[Found], index: usize) -> Res<String> {
        let reply = match &list[index] {
            Found::Online(track) => {
                // The queue continues with the other results of this source.
                let queue: Vec<OnlineTrack> = list
                    .iter()
                    .filter_map(|f| match f {
                        Found::Online(t) if t.provider == track.provider => Some(t.clone()),
                        _ => None,
                    })
                    .collect();
                let position = queue.iter().position(|t| t == track).unwrap_or(0);
                self.player.play_online(queue, position).await?
            }
            Found::Local(track) => {
                let queue = |f: &Found| if let Found::Local(t) = f { Some(t.clone()) } else { None };
                let queue: Vec<LocalTrack> = list.iter().filter_map(queue).collect();
                let position = queue.iter().position(|t| t.id == track.id).unwrap_or(0);
                // After a single song the library goes on.
                if queue.len() > 1 {
                    self.player.play_local(queue, position).await?
                } else {
                    self.player.play_file(&track.id).await?
                }
            }
        };
        self.keep_pending("", "auto").await;
        {
            let mut s = self.state.lock();
            s.switched = false;
            s.view(SHARED).open(Page::Music);
        }
        self.settle_cover(true);
        self.touch();
        Ok(reply)
    }

    /// Start a station from the directory or from the saved ones.
    pub async fn play_station(&self, name: &str, url: &str) -> Res<String> {
        let url = crate::urls::stream(url)?;
        let list: Vec<Found> = shelves::saved_stations(&self.config()).into_iter().map(Found::Online).collect();
        let wanted = Found::Online(OnlineTrack::new(Provider::Radio, name, "", &url));
        let reply = match list.iter().position(|f| f.id() == wanted.id()) {
            Some(index) => self.play_found(&list, index).await?,
            None => self.play_found(&[wanted], 0).await?,
        };
        self.started(Shelf::Online(Provider::Radio));
        Ok(reply)
    }

    /// Play a song of any list, and go on with the others of the same list.
    pub async fn select_track(&self, id: &str, from: Option<Shelf>) -> Res<String> {
        let Some((shelf, songs, index)) = self.shelf_with(id, from) else {
            return input("歌曲已不在当前结果中，请重新搜索。");
        };
        if matches!(songs, Songs::Library(_)) {
            let reply = self.player.play_file(id).await?;
            self.keep_pending("", "auto").await;
            self.started(shelf);
            return Ok(reply);
        }
        let list = songs.all();
        let online = matches!(list[index], Found::Online(_));
        if online {
            let mut s = self.state.lock();
            s.search_message = "正在打开播放器…".into();
            s.list_message = format!("正在打开“{}”…", list[index].names().0);
            drop(s);
            self.touch();
        }
        let result = self.play_found(&list, index).await;
        {
            let mut s = self.state.lock();
            if shelf == Shelf::Found || online {
                s.search_message = result.as_ref().map_or_else(|e| e.to_string(), String::clone);
            }
            s.list_message = result.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
            if result.is_ok() {
                s.shelf = Some(shelf);
            }
        }
        self.touch();
        result
    }

    /// Songs of the library that fit some words, for the control page.
    pub fn library_page(&self, words: &str, from: usize) -> Value {
        let all;
        let found;
        let tracks: &[LocalTrack] = if words.trim().is_empty() {
            all = self.player.library.tracks();
            &all
        } else {
            found = self.player.library.find(words);
            &found
        };
        let rows: Vec<Value> = tracks.iter().skip(from).take(100).map(|t| Found::Local(t.clone()).public()).collect();
        json!({"total": tracks.len(), "from": from, "tracks": rows})
    }

    pub(super) async fn toggle_music(&self) -> Res<()> {
        let music = self.player.snapshot();
        if music.interaction_paused && !self.player.is_idle() {
            // During a conversation “pause” means: do not continue afterwards.
            self.player.command(MusicAction::Pause, "").await?;
        } else if self.player.is_idle() {
            let result = self.play_anything("auto").await;
            self.state.lock().search_message = result.unwrap_or_else(|e| e.to_string());
        } else {
            let action = if music.paused { MusicAction::Resume } else { MusicAction::Pause };
            self.player.command(action, "").await?;
        }
        Ok(())
    }

    // -------------------------------------------------------- song list

    pub(super) fn rescan(&self) {
        self.spawn(|me| async move {
            if me.player.rescan(Duration::from_secs(5)).await {
                me.touch();
            }
        });
    }

    pub(super) async fn play_selected(&self, view: &str) -> Res<()> {
        let library = self.player.library.tracks();
        let (shelf, song) = {
            let s = &mut *self.state.lock();
            let index = s.view(view).song;
            let shelf = s.shelf(&library);
            (shelf, s.songs(shelf, &library).get(index))
        };
        let Some(song) = song else { return Ok(()) };
        match self.select_track(&song.id(), Some(shelf)).await {
            Ok(_) => drop(self.state.lock().view(view).open(Page::Music)),
            // The reason is shown beside the list.
            Err(e) => {
                warn!("播放失败：{e}");
                self.state.lock().list_message = e.to_string();
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ covers

    /// Picture of the song that is playing.
    pub(super) fn playing_cover(&self, music: &Snapshot) -> Option<covers::Source> {
        match (&music.path, &music.track_id) {
            (Some(path), _) => Some(covers::Source::Track(path.clone())),
            (None, Some(id)) => {
                Some(cover_path(&self.cover_files, id)).filter(|p| p.is_file()).map(covers::Source::Picture)
            }
            _ => None,
        }
    }

    /// The cover of the current song as it was stored.
    pub async fn cover_file(&self) -> Option<Vec<u8>> {
        let source = self.playing_cover(&self.player.snapshot())?;
        tokio::task::spawn_blocking(move || covers::original(&source)).await.ok()?
    }

    /// The player changed; the lyrics follow at once, the cover a bit later.
    pub(super) fn music_changed(&self) {
        self.settle_cover(false);
        self.touch();
        self.wake.notify_one();
    }

    /// Give every view the picture of the current song: at once if nobody is
    /// looking at the old one, otherwise after a short rest.
    pub(super) fn settle_cover(&self, now: bool) {
        let cover = self.playing_cover(&self.player.snapshot());
        let mut wake = false;
        for v in self.state.lock().views.values_mut() {
            if cover == v.now_cover {
                v.now_cover_due = None;
            } else if now || !matches!(v.page, Page::Music | Page::Home) || v.now_cover.is_none() || cover.is_none() {
                v.now_cover = cover.clone();
                v.now_cover_due = None;
            } else if v.now_cover_due.is_none() {
                v.now_cover_due = Some(Instant::now() + COVER_DELAY);
                wake = true;
            }
        }
        if wake {
            self.wake.notify_one();
        }
    }

    /// Load the picture of the selected online song.
    pub(super) fn fetch_list_cover(&self) {
        let library = self.player.library.tracks();
        let song = {
            let s = &mut *self.state.lock();
            let song = s.view(SHARED).song_cover;
            s.songs(s.shelf(&library), &library).get(song)
        };
        if let Some(Found::Online(track)) = song {
            self.player.fetch_track_cover(&track);
        }
    }

    // ---------------------------------------------------- waiting request

    /// Remember a song for a retry after a login; an empty one forgets it.
    pub async fn keep_pending(&self, query: &str, source: &str) -> bool {
        if !self.config().memory_enabled {
            return false;
        }
        let _turn = self.memory_turn.lock().await;
        self.memory.set_pending(query, source).inspect_err(|_| warn!("无法更新待重试点歌。")).is_ok()
    }

    pub fn pending_music(&self) -> Option<Pending> {
        if !self.config().memory_enabled {
            return None;
        }
        self.memory.pending().unwrap_or(None)
    }

    /// Answer a remark about a song that waits for a login.
    pub async fn music_follow_up(&self, text: &str) -> Option<String> {
        let kind = follow_up(text)?;
        let Pending { query: song, source, .. } = self.pending_music()?;
        Some(match kind {
            FollowUp::Cancel => {
                self.keep_pending("", "auto").await;
                "已取消上次点歌。".into()
            }
            FollowUp::Recall => format!("刚才点的是《{song}》。"),
            FollowUp::Ready | FollowUp::Retry => match self.find_music(&song, &source, true).await {
                Ok(Outcome::Done(text) | Outcome::Nothing(text)) => text,
                Err(e) => e.to_string(),
            },
        })
    }
}

/// A song in one line.
pub fn spoken_name(m: &Snapshot) -> String {
    if m.artist.is_empty() { m.title.clone() } else { format!("{} · {}", m.title, m.artist) }
}

/// The playback page while nothing plays: what its button would do.
pub fn idle_scene(m: &Snapshot, shelf: Shelf, songs: usize) -> scene::Music {
    let hint = |text: &str| (text.to_string(), false);
    scene::Music {
        status: "没有在播放".into(),
        title: "随便听听".into(),
        artist: if shelf == Shelf::Local { format!("本地 {songs} 首") } else { shelf.name().into() },
        lines: vec![hint("按播放键开始"), hint("或者说“放一首……”")],
        error: m.error.clone(),
        playing: false,
        cover: scene::Cover(None),
    }
}

/// The playback page.
pub fn playing_scene(m: &Snapshot) -> scene::Music {
    let mut status = if m.playing && m.trial {
        "试听片段"
    } else if m.playing {
        "正在播放"
    } else if m.paused {
        "已暂停"
    } else {
        "未播放"
    }
    .to_string();
    if let Some(label) = m.source_label {
        status.push_str(&format!(" · {label}"));
    }
    let station = m.source == Some(Provider::Radio.key());
    let nothing = if station { "正在直播" } else { "暂无歌词" };
    let lines = if m.lines.is_empty() && !m.title.is_empty() { vec![(nothing.into(), false)] } else { m.lines.clone() };
    scene::Music {
        status,
        title: m.title.clone(),
        // A station tells the song it plays, but not every one does.
        artist: if station && m.artist.is_empty() { "网络电台".into() } else { m.artist.clone() },
        lines,
        error: m.error.clone(),
        playing: m.playing,
        cover: scene::Cover(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn online(title: &str, artist: &str) -> Found {
        Found::Online(OnlineTrack::new(Provider::Server, title, artist, &format!("{artist}/{title}")))
    }

    #[test]
    fn exact_titles_win() {
        let list = vec![online("晴天娃娃", "x"), online("晴天", "翻唱"), online("晴天", "周杰伦")];
        let (ranked, equal) = rank("周杰伦的晴天", list.clone());
        assert_eq!((ranked[0].names(), equal), (("晴天", "周杰伦"), 1));
        let (ranked, equal) = rank("晴天", list);
        assert_eq!((ranked[0].names().1, equal), ("翻唱", 2));
        // What a service really answered.
        let timed = |title: &str, artist: &str, length: u32| {
            let track = OnlineTrack::new(Provider::Qq, title, artist, &format!("{artist}/{title}"));
            Found::Online(OnlineTrack { length, ..track })
        };
        let list = vec![
            timed("因为爱情", "沈腾", 78),
            timed("因为爱情《将爱情进行到底》电影主题曲", "陈奕迅 /王菲", 216),
            timed("因为爱情 (独唱版)", "覆予", 187),
        ];
        let (ranked, _) = rank("因为爱情", list);
        assert_eq!(ranked.iter().map(|t| t.names().1).collect::<Vec<_>>(), ["陈奕迅 /王菲", "覆予", "沈腾"]);
        assert_eq!(rank("别的", vec![online("a", "b")]).1, 0);
        assert_eq!(rank("x", Vec::new()).1, 0);
    }
}
