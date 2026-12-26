//! One player for local files, streams and the official pages.
//!
//! At most one item is audible. A new item is prepared first and replaces the
//! old one only when it can really be played, so a failure never leaves
//! silence. All changes run one after another under `control`.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use log::{debug, warn};
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::{Mutex as Turn, oneshot};

use super::library::{self, Library, LocalTrack, Lyrics};
use super::online::{self, Live, OnlineTrack, Provider, is_excerpt};
use super::server::Server;
use super::web::{Status, Web, is_named};
use crate::audio::decode::{End, Playback, Source};
use crate::audio::{Audio, Place, QUIET, Relay};
use crate::config::MusicServer;
use crate::http::Http;
use crate::intents::MusicAction;
use crate::util::{Fail, Res, platform};

const NOTHING: &str = "现在没有播放音乐。";
const LOST: &str = "NOTE4 已断开，音乐已暂停。";
/// Music that stopped because its device was lost goes on by itself if that
/// comes back this soon.
const BACK_SOON: Duration = Duration::from_secs(60);
/// Several presses in a row become one jump.
const JUMP_REST: Duration = Duration::from_millis(220);

struct Sound {
    playback: Arc<Playback>,
    lyrics: Lyrics,
    /// What a radio station says it is playing.
    live: Option<Arc<Live>>,
}

enum Item {
    Local(Arc<Vec<LocalTrack>>, Sound),
    Stream(Arc<Vec<OnlineTrack>>, Sound),
    Web(Arc<Vec<OnlineTrack>>, Status, Instant),
}

impl Item {
    /// Take over what a page says now. A piece of a song stays one.
    fn heard(&mut self, mut status: Status) {
        if let Self::Web(_, known, at) = self {
            status.trial |= known.trial;
            (*known, *at) = (status, Instant::now());
        }
    }
}

struct Now {
    item: Item,
    index: usize,
    /// Tells this item from any later one.
    token: u64,
}

#[derive(Default)]
struct State {
    now: Option<Arc<Mutex<Now>>>,
    user_paused: bool,
    /// The user is talking or listening to an answer.
    interacting: bool,
    error: String,
    next_token: u64,
    /// What the user stopped, in case they want it back.
    stopped: Option<Target>,
    /// Second of the song somebody is on the way to.
    jump: Option<f64>,
    /// When the device that played was lost.
    lost: Option<Instant>,
}

pub struct Player {
    me: Weak<Player>,
    audio: Arc<Audio>,
    http: Arc<Http>,
    pub library: Arc<Library>,
    pub web: Arc<Web>,
    pub server: Server,
    server_config: Mutex<MusicServer>,
    /// Folder for pictures of songs that are not on this computer.
    covers: PathBuf,
    /// Where the music is heard.
    place: Mutex<Place>,
    /// Takes the sound of a page to a NOTE4.
    relay: Mutex<Option<Relay>>,
    state: Mutex<State>,
    control: Turn<()>,
    /// The tags of new files are being read.
    reading: AtomicBool,
    /// Last value of `Snapshot::begin`, so that rounding does not change it.
    begin: Mutex<f64>,
    changed: Arc<dyn Fn() + Send + Sync>,
}

/// Where the picture of an online song is kept.
pub fn cover_path(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.img"))
}

/// What the screens show about the music.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_label: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_id: Option<String>,
    pub playing: bool,
    pub paused: bool,
    /// A service gives only a piece of this song.
    pub trial: bool,
    pub interaction_paused: bool,
    #[serde(skip)]
    pub position: f64,
    /// Moment at which the song would have begun without any pause, in Unix
    /// seconds. Unlike the position it stays the same while a song plays.
    pub begin: u64,
    pub duration: f64,
    /// Number of songs in the list that is played, and the place in it.
    pub place: usize,
    pub count: usize,
    #[serde(skip)]
    pub lines: Vec<(String, bool)>,
    pub error: String,
    /// The local file being played.
    #[serde(skip)]
    pub path: Option<PathBuf>,
}

impl Player {
    pub fn new(
        audio: Arc<Audio>, http: Arc<Http>, library: Library, web: Arc<Web>, server: Server, config: &MusicServer,
        covers: PathBuf, speaker: &str, changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            audio,
            http,
            library: Arc::new(library),
            web,
            server,
            server_config: Mutex::new(config.clone()),
            covers,
            place: Mutex::new(Place::Speaker(speaker.to_string())),
            relay: Mutex::default(),
            state: Mutex::default(),
            control: Turn::new(()),
            reading: AtomicBool::new(false),
            begin: Mutex::default(),
            changed,
        })
    }

    /// Hear the music somewhere else. What plays now goes on there.
    pub fn set_place(&self, place: Place) {
        self.web.set_speaker(if let Place::Speaker(name) = &place { name } else { QUIET });
        let moved = !std::mem::replace(&mut *self.place.lock(), place.clone()).is(&place);
        if moved && !self.is_idle() {
            self.spawn(|me| async move {
                let _turn = me.control.lock().await;
                me.move_over().await;
            });
        }
    }

    fn place(&self) -> Place {
        self.place.lock().clone()
    }

    /// Let the music follow to the place that was set.
    async fn move_over(&self) {
        let place = self.place();
        if !place.is_there() {
            return self.suspend().await;
        }
        {
            let mut s = self.state.lock();
            // Whoever chose another device wants to hear it now.
            let soon = |at: Instant| at.elapsed() < BACK_SOON || matches!(place, Place::Speaker(_));
            if s.lost.take().is_some_and(soon) {
                s.user_paused = false;
                s.error.clear();
            }
        }
        self.settle().await;
    }

    /// Rest, because nobody can hear anything now.
    async fn suspend(&self) {
        let Some(now) = self.current() else { return };
        {
            let mut s = self.state.lock();
            if s.user_paused {
                return;
            }
            (s.user_paused, s.lost) = (true, Some(Instant::now()));
            s.error = LOST.into();
        }
        let _ = self.set_audible(&now, false).await;
        (self.changed)();
    }

    pub fn set_server(&self, config: &MusicServer) {
        *self.server_config.lock() = config.clone();
    }

    pub fn server_config(&self) -> MusicServer {
        self.server_config.lock().clone()
    }

    fn current(&self) -> Option<Arc<Mutex<Now>>> {
        self.state.lock().now.clone()
    }

    fn spawn<F: Future<Output = ()> + Send + 'static>(&self, work: impl FnOnce(Arc<Self>) -> F) {
        if let Some(me) = self.me.upgrade() {
            tokio::spawn(work(me));
        }
    }

    // ------------------------------------------------------------ status

    pub fn snapshot(&self) -> Snapshot {
        let mut out = self.look();
        let begin = crate::util::unix_now() - out.position;
        let mut known = self.begin.lock();
        if (*known - begin).abs() > 1.5 {
            *known = begin;
        }
        out.begin = if out.playing { known.round() as u64 } else { 0 };
        out
    }

    fn look(&self) -> Snapshot {
        let (now, user_paused, interacting, error) = {
            let s = self.state.lock();
            (s.now.clone(), s.user_paused, s.interacting, s.error.clone())
        };
        let Some(now) = now else { return Snapshot { error, ..Default::default() } };
        let now = now.lock();
        let mut out = Snapshot { error, interaction_paused: interacting, ..Default::default() };
        let audible = !user_paused && !interacting;
        let track = match &now.item {
            Item::Local(tracks, sound) => {
                let track = &tracks[now.index];
                (out.title, out.artist, out.album) = (track.title.clone(), track.artist.clone(), track.album.clone());
                out.path = Some(track.path.clone());
                out.track_id = Some(track.id.clone());
                (out.source, out.source_label) = (Some("local"), Some("本地"));
                (out.place, out.count) = (now.index + 1, tracks.len());
                out.sound(sound);
                (out.playing, out.paused) = (audible, user_paused);
                return out;
            }
            Item::Stream(tracks, sound) => {
                out.sound(sound);
                (out.playing, out.paused) = (audible, user_paused);
                &tracks[now.index]
            }
            Item::Web(tracks, status, at) => {
                let running = status.playing && audible;
                out.position = status.position + if running { at.elapsed().as_secs_f64() } else { 0.0 };
                out.duration = status.duration;
                out.trial = status.trial;
                out.playing = running;
                out.paused = user_paused || !(status.playing || interacting);
                out.lines = status.lyrics.iter().map(|l| (l.clone(), !l.is_empty() && *l == status.lyric)).collect();
                &tracks[now.index]
            }
        };
        out.title = track.title.clone();
        out.artist = track.artist.clone();
        out.album = track.album.clone();
        match &now.item {
            Item::Web(_, status, _) if out.artist.is_empty() => out.artist = status.artist.clone(),
            Item::Stream(_, Sound { live: Some(live), .. }) => {
                // The station's name stays the title; the song goes below it.
                let song = live.title.lock().clone();
                if !song.is_empty() {
                    out.artist = song;
                }
            }
            _ => {}
        }
        out.count = match &now.item {
            Item::Local(tracks, _) => tracks.len(),
            Item::Stream(tracks, _) | Item::Web(tracks, ..) => tracks.len(),
        };
        out.place = now.index + 1;
        out.source = Some(track.provider.key());
        out.source_label = Some(track.provider.label());
        out.track_id = Some(track.id());
        out
    }

    /// The lyrics as they will be shown some seconds later, if the times of
    /// the lines are known.
    pub fn lines_ahead(&self, seconds: f64) -> Option<Vec<(String, bool)>> {
        let now = self.current()?;
        let now = now.lock();
        let (Item::Local(_, sound) | Item::Stream(_, sound)) = &now.item else { return None };
        let at = library::current_line(&sound.lyrics, sound.playback.position() + seconds);
        Some(library::visible_lines(&sound.lyrics, at))
    }

    /// Time until the lyric line changes that belongs to a moment so many
    /// seconds ahead.
    pub fn next_line_in(&self, ahead: f64) -> Option<Duration> {
        let s = self.state.lock();
        if s.user_paused || s.interacting {
            return None;
        }
        let now = s.now.clone()?;
        drop(s);
        let now = now.lock();
        let (Item::Local(_, sound) | Item::Stream(_, sound)) = &now.item else { return None };
        let position = sound.playback.position() + ahead;
        let next = sound.lyrics.partition_point(|(time, _)| *time <= position);
        let wait = sound.lyrics.get(next)?.0 - position;
        Some(Duration::from_secs_f64(wait.clamp(0.0, 3600.0)))
    }

    pub fn is_idle(&self) -> bool {
        self.state.lock().now.is_none()
    }

    /// Whether playing needs an external player, which answers slowly.
    pub fn on_web(&self) -> bool {
        self.current().is_some_and(|n| matches!(n.lock().item, Item::Web(..)))
    }

    // --------------------------------------------------------- interaction

    /// Pause while the user speaks and the answer is heard.
    pub fn interact(&self, on: bool) {
        let changed = {
            let mut s = self.state.lock();
            std::mem::replace(&mut s.interacting, on) != on
        };
        if changed && !self.is_idle() {
            self.spawn(|me| async move {
                let _turn = me.control.lock().await;
                me.settle().await;
            });
        }
    }

    /// Make the sound match what the user and the conversation want.
    async fn settle(&self) {
        let Some(now) = self.current() else { return };
        let audible = {
            let s = self.state.lock();
            !s.user_paused && !s.interacting
        };
        if let Err(e) = self.set_audible(&now, audible).await {
            warn!("音乐暂停或继续失败：{e}");
            self.drop_current().await;
            self.state.lock().error = "平台未响应播放控制，请检查原播放器。".into();
        }
        (self.changed)();
    }

    async fn set_audible(&self, now: &Arc<Mutex<Now>>, audible: bool) -> Res<()> {
        if let Some(provider) = web_provider(now) {
            if audible {
                self.open_way().await?;
            }
            let status = self.web.set_playing(provider, audible).await?;
            now.lock().item.heard(status);
            if !audible {
                self.relay.lock().take();
            }
            return Ok(());
        }
        let Some(mut current) = playback(now) else { return Ok(()) };
        if audible && !current.is_at(&self.place()) {
            // A station has no place to go on from.
            let from = if station(now).is_some() { 0.0 } else { current.position() };
            self.reopen(now, from).await?;
            current = playback(now).unwrap_or(current);
        }
        current.pause(!audible).await
    }

    /// Let the sound of a page be heard where the music is.
    async fn open_way(&self) -> Res<()> {
        let place = self.place();
        place.check()?;
        let Place::Note(link, volume) = &place else {
            let was_away = self.relay.lock().take().is_some();
            if was_away && let Place::Speaker(name) = &place {
                self.audio.route(name).await?;
            }
            return Ok(());
        };
        if !self.relay.lock().as_ref().is_some_and(|relay| relay.is_at(&place)) {
            let relay = self.audio.relay(link, volume).await?;
            *self.relay.lock() = Some(relay);
        }
        self.audio.route(QUIET).await
    }

    // ------------------------------------------------------------ control

    pub async fn command(&self, action: MusicAction, _: &str) -> Res<String> {
        let _turn = self.control.lock().await;
        self.state.lock().error.clear();
        let Some(now) = self.current() else { return Ok(NOTHING.into()) };
        let result = match action {
            MusicAction::Stop => {
                let target = target(&now);
                self.drop_current().await;
                let mut s = self.state.lock();
                (s.user_paused, s.stopped, s.lost) = (false, Some(target), None);
                Ok("音乐已停止。".to_string())
            }
            MusicAction::Pause | MusicAction::Resume => {
                let paused = action == MusicAction::Pause;
                // Resuming a radio station means what it sends now, not what
                // was left in the buffer half an hour ago.
                if !paused
                    && self.state.lock().user_paused
                    && let Some(station) = station(&now)
                {
                    let result = self.start(station).await.map(|_| "继续播放音乐。".to_string());
                    (self.changed)();
                    return result;
                }
                let interacting = self.state.lock().interacting;
                match self.set_audible(&now, !paused && !interacting).await {
                    Ok(()) => {
                        let mut s = self.state.lock();
                        (s.user_paused, s.lost) = (paused, None);
                        Ok(if paused { "音乐已暂停。" } else { "继续播放音乐。" }.to_string())
                    }
                    Err(e) => Err(e),
                }
            }
            _ => {
                let step: isize = if action == MusicAction::Next { 1 } else { -1 };
                match self.neighbour(&now, step) {
                    Some(target) => self.start(target).await,
                    None => Ok(if step > 0 { "没有下一首了。" } else { "没有上一首了。" }.to_string()),
                }
            }
        };
        let result = result.or_else(|e| {
            // The listener sees and hears the reason; nothing else has to know.
            self.state.lock().error = e.to_string();
            Ok(e.to_string())
        });
        (self.changed)();
        result
    }

    /// Go on somewhere else in the song: `by` seconds from here, or at `to`.
    /// Returns that place and the length, or `None` for a live station.
    pub async fn seek(&self, by: f64, to: Option<f64>) -> Res<Option<(f64, f64)>> {
        let Some(now) = self.current() else { return platform(NOTHING) };
        if station(&now).is_some() {
            return Ok(None);
        }
        let place = self.look();
        if place.trial {
            return platform("试听片段不能快进或后退。");
        }
        // Not quite to the end, because the next song would begin.
        let last = if place.duration > 0.0 { (place.duration - 2.0).max(0.0) } else { f64::MAX };
        let target = {
            let mut s = self.state.lock();
            let from = to.unwrap_or_else(|| s.jump.unwrap_or(place.position));
            let target = (from + by).clamp(0.0, last);
            s.jump = Some(target);
            target
        };
        self.spawn(move |me| async move {
            tokio::time::sleep(JUMP_REST).await;
            let latest = |me: &Self| me.state.lock().jump == Some(target);
            if !latest(&me) {
                return;
            }
            let _turn = me.control.lock().await;
            if !latest(&me) {
                return;
            }
            let same = me.current().filter(|current| Arc::ptr_eq(current, &now));
            if let Some(now) = same
                && let Err(e) = me.jump(&now, target).await
            {
                me.state.lock().error = e.to_string();
            }
            let mut s = me.state.lock();
            s.jump = s.jump.filter(|jump| *jump != target);
            drop(s);
            (me.changed)();
        });
        Ok(Some((target, place.duration)))
    }

    async fn jump(&self, now: &Arc<Mutex<Now>>, to: f64) -> Res<()> {
        if let Some(provider) = web_provider(now) {
            let status = self.web.seek(provider, to).await?;
            now.lock().item.heard(status);
            return Ok(());
        }
        self.reopen(now, to).await?;
        self.settle().await;
        Ok(())
    }

    /// Replace the sound of an item by the same one from another second on, or
    /// at another place. It is silent at first.
    async fn reopen(&self, now: &Arc<Mutex<Now>>, to: f64) -> Res<()> {
        self.place().check()?;
        let (playback, end, live) = match target(now) {
            Target::Local(tracks, index) => {
                let ready = self.prepare(Source::File(tracks[index].path.clone()), to).await;
                let ready = ready.map_err(|_| Fail::Platform("不能跳到这首歌的这个位置，文件可能不完整。".into()))?;
                (ready.0, ready.1, None)
            }
            Target::Online(tracks, index) => {
                let (playback, end, live) = self.open_stream(&tracks[index], to).await?;
                (playback, end, Some(live))
            }
        };
        let token = {
            let mut s = self.state.lock();
            s.next_token += 1;
            s.next_token
        };
        let old = {
            let mut now = now.lock();
            now.token = token;
            match &mut now.item {
                Item::Local(_, sound) | Item::Stream(_, sound) => {
                    // Only a station tells what it plays.
                    sound.live = live.filter(|_| sound.live.is_some());
                    Some(std::mem::replace(&mut sound.playback, playback))
                }
                Item::Web(..) => None,
            }
        };
        if let Some(old) = old {
            old.stop();
        }
        self.spawn(|me| me.attend(token, Some(end)));
        Ok(())
    }

    fn neighbour(&self, now: &Arc<Mutex<Now>>, step: isize) -> Option<Target> {
        let target = target(now);
        self.another(&target, step).or_else(|| target.after(step))
    }

    /// Another song in this direction that is more than a trial.
    fn another(&self, target: &Target, step: isize) -> Option<Target> {
        let whole = |target: &Target| match target {
            Target::Online(tracks, i) => self.web.plays_whole(&tracks[*i]),
            Target::Local(..) => true,
        };
        let mut next = target.beside(step)?;
        while !whole(&next) || step > 0 && target.is_version_of(&next) {
            next = next.following(step)?;
        }
        Some(next)
    }

    /// Local songs that fit a request. The folder is only read again when
    /// nothing was found, because that takes long on a network drive.
    pub async fn find_local(&self, query: &str) -> Vec<LocalTrack> {
        if self.library.age().is_none() {
            self.rescan(Duration::ZERO).await;
        }
        let find = |library: Arc<Library>, query: String| async move {
            tokio::task::spawn_blocking(move || library.find(&query)).await.unwrap_or_default()
        };
        let found = find(self.library.clone(), query.to_string()).await;
        if !found.is_empty() || self.library.age().is_some_and(|age| age < Duration::from_secs(2)) {
            return found;
        }
        if self.rescan(Duration::ZERO).await { find(self.library.clone(), query.to_string()).await } else { found }
    }

    async fn play(&self, target: Target) -> Res<String> {
        let _turn = self.control.lock().await;
        let result = self.start(target).await;
        (self.changed)();
        result
    }

    /// Start again what the user stopped.
    pub async fn play_again(&self) -> Option<Res<String>> {
        let stopped = self.state.lock().stopped.clone()?;
        Some(self.play(stopped).await)
    }

    /// Go on beside the song the user has stopped; `None` if there is none.
    pub async fn play_beside(&self, step: isize) -> Option<Res<String>> {
        let stopped = self.state.lock().stopped.clone()?;
        Some(self.play(self.another(&stopped, step)?).await)
    }

    /// Whether anything comes after the present song in its list.
    pub fn has_following(&self) -> bool {
        self.current().is_some_and(|now| self.neighbour(&now, 1).is_some())
    }

    /// Whether the list goes on with another song.
    pub fn has_next(&self) -> bool {
        self.current().is_some_and(|now| self.another(&target(&now), 1).is_some())
    }

    /// Play the library in a random order, beginning with another song than the
    /// last one; `None` if it is empty.
    pub async fn play_random(&self) -> Option<Res<String>> {
        let mut tracks = (*self.library.tracks()).clone();
        for last in (1..tracks.len()).rev() {
            tracks.swap(last, rand::random_range(0..=last));
        }
        let before = self.current().map(|now| target(&now)).or_else(|| self.state.lock().stopped.clone());
        let same = |before: &Target| tracks.first().is_some_and(|track| before.is(track));
        if before.as_ref().is_some_and(same) {
            tracks.rotate_left(1);
        }
        if tracks.is_empty() { None } else { Some(self.play(Target::Local(Arc::new(tracks), 0)).await) }
    }

    /// Play the library from one of its files on.
    pub async fn play_file(&self, id: &str) -> Res<String> {
        let tracks = self.library.tracks();
        match tracks.iter().position(|t| t.id == id) {
            Some(index) => self.play(Target::Local(tracks, index)).await,
            None => platform("这首本地歌曲已不在音乐目录中。"),
        }
    }

    /// Play some songs of the library.
    pub async fn play_local(&self, tracks: Vec<LocalTrack>, index: usize) -> Res<String> {
        self.play(Target::Local(Arc::new(tracks), index)).await
    }

    pub async fn play_online(&self, tracks: Vec<OnlineTrack>, index: usize) -> Res<String> {
        self.play(Target::Online(Arc::new(tracks), index)).await
    }

    async fn start(&self, target: Target) -> Res<String> {
        let title = target.title();
        match target {
            Target::Local(tracks, index) => {
                let track = &tracks[index];
                let lyrics = {
                    let path = track.path.clone();
                    tokio::task::spawn_blocking(move || library::read_lyrics(&path)).await.unwrap_or_default()
                };
                let (playback, end) = self.prepare(Source::File(track.path.clone()), 0.0).await?;
                let sound = Sound { playback, lyrics, live: None };
                self.replace(Item::Local(tracks, sound), index, Some(end)).await;
            }
            Target::Online(tracks, index) if !tracks[index].provider.is_web() => {
                let track = tracks[index].clone();
                let server = self.server_config();
                let own = track.provider == Provider::Server;
                let (playback, end, live) = self.open_stream(&track, 0.0).await?;
                if is_excerpt(track.length, playback.seconds) {
                    return platform("这个音源只返回了歌曲片段。");
                }
                let lyrics = if own { self.server.lyrics(&self.http, &server, &track).await } else { Vec::new() };
                let live = (!own).then_some(live);
                self.replace(Item::Stream(tracks, Sound { playback, lyrics, live }), index, Some(end)).await;
                let art = if own { self.server.cover(&server, &track) } else { Some(track.artwork.clone()) };
                self.fetch_cover(&track, art);
            }
            Target::Online(tracks, index) => {
                let name = tracks[index].provider.label();
                if self.start_web(tracks, index).await? {
                    return Ok(format!("正在试听{title}。{name}需要会员才能完整播放这首歌。"));
                }
            }
        }
        Ok(format!("正在播放{title}。"))
    }

    /// Open a station or a song of the user's server.
    async fn open_stream(
        &self, track: &OnlineTrack, from: f64,
    ) -> Res<(Arc<Playback>, oneshot::Receiver<End>, Arc<Live>)> {
        let own = track.provider == Provider::Server;
        let server = self.server_config();
        let open = async |converted: bool| {
            let address = if own { self.server.stream(&server, track, converted)? } else { track.locator.clone() };
            let changed = self.changed.clone();
            let stream = online::stream(&self.http, &address, move || changed()).await?;
            let (playback, end) = self.prepare(Source::Stream(stream.source), from).await?;
            Ok((playback, end, stream.live))
        };
        match open(false).await {
            Err(_) if own => open(true).await,
            other => other,
        }
    }

    /// Open a source silently. The old item keeps playing meanwhile.
    async fn prepare(&self, source: Source, from: f64) -> Res<(Arc<Playback>, oneshot::Receiver<End>)> {
        let (playback, end) = Playback::start(&self.audio, source, from, &self.place(), true).await?;
        Ok((Arc::new(playback), end))
    }

    /// Returns whether only a piece of the song is played.
    async fn start_web(&self, tracks: Arc<Vec<OnlineTrack>>, index: usize) -> Res<bool> {
        let track = tracks[index].clone();
        // A page proves itself by playing, so the old item must rest.
        let old = self.current();
        let same = old.as_ref().and_then(web_provider) == Some(track.provider);
        if let Some(old) = old.as_ref().filter(|_| !same) {
            self.set_audible(old, false).await?;
        }
        let attempt = async {
            self.open_way().await?;
            let status = self.web.play(&track).await?;
            if self.state.lock().interacting { self.web.set_playing(track.provider, false).await } else { Ok(status) }
        };
        let status = match attempt.await {
            Ok(status) => status,
            Err(e) => {
                // Its only player was used for the attempt.
                if same {
                    self.drop_current().await
                } else {
                    self.relay.lock().take();
                    self.settle().await
                }
                return Err(e);
            }
        };
        // A page that was open before may still use the speaker of that time.
        if self.relay.lock().is_some() {
            self.audio.route(QUIET).await?;
        }
        let (cover, trial) = (status.cover.clone(), status.trial);
        self.replace(Item::Web(tracks, status, Instant::now()), index, None).await;
        self.fetch_cover(&track, Some(cover));
        Ok(trial)
    }

    /// Swap in a prepared item and let it sound if nothing speaks against it.
    async fn replace(&self, item: Item, index: usize, end: Option<oneshot::Receiver<End>>) {
        let next = match &item {
            Item::Web(tracks, ..) => Some(tracks[index].provider),
            _ => None,
        };
        self.release_current(next).await;
        let token = {
            let mut s = self.state.lock();
            s.next_token += 1;
            s.user_paused = false;
            (s.stopped, s.jump, s.lost) = (None, None, None);
            s.error.clear();
            let token = s.next_token;
            s.now = Some(Arc::new(Mutex::new(Now { item, index, token })));
            token
        };
        if next.is_none() {
            self.settle().await;
        }
        self.spawn(|me| me.attend(token, end));
    }

    /// Follow one item until it ends or is replaced. Following may start the
    /// next item, hence the explicit type.
    fn attend(
        self: Arc<Self>, token: u64, end: Option<oneshot::Receiver<End>>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(self.follow(token, end))
    }

    async fn follow(self: Arc<Self>, token: u64, end: Option<oneshot::Receiver<End>>) {
        let same = |me: &Self| me.current().filter(|now| now.lock().token == token);
        match end {
            Some(mut end) => {
                // Correct the clock soon after the start, when the real output
                // delay is known, and now and then afterwards.
                let mut pause = Duration::from_millis(1200);
                loop {
                    tokio::select! {
                        result = &mut end => {
                            if let Ok(end) = result { self.finished(token, end).await; }
                            return;
                        }
                        _ = tokio::time::sleep(pause) => {
                            let Some(now) = same(&self) else { return };
                            let playing = { let s = self.state.lock(); !s.user_paused && !s.interacting };
                            if let Some(playback) = playback(&now) {
                                playback.refresh(playing).await;
                            }
                            pause = Duration::from_secs(15);
                        }
                    }
                }
            }
            None => loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if same(&self).is_none() {
                    return;
                }
                self.poll_web(token).await;
            },
        }
    }

    async fn finished(&self, token: u64, end: End) {
        let same = || self.current().filter(|now| now.lock().token == token);
        if let End::Failed(reason) = &end {
            debug!("playback ended: {reason}");
        }
        // A radio station has no end; reconnect a few times. Others may use
        // the player meanwhile.
        if let Some(station) = same().and_then(|now| station(&now)).filter(|_| self.place().is_there()) {
            for pause in [1, 3, 8] {
                if self.state.lock().user_paused {
                    return; // Resuming connects again.
                }
                self.state.lock().error = "电台连接中断，正在重新连接…".into();
                (self.changed)();
                tokio::time::sleep(Duration::from_secs(pause)).await;
                let _turn = self.control.lock().await;
                if same().is_none() {
                    return;
                }
                if self.start(station.clone()).await.is_ok() {
                    (self.changed)();
                    return;
                }
            }
        }
        let _turn = self.control.lock().await;
        let Some(now) = same() else { return };
        if matches!(end, End::Failed(_)) && !self.place().is_there() {
            return self.suspend().await;
        }
        if station(&now).is_some() {
            self.drop_current().await;
            self.state.lock().error = "在线音频连接已中断。".into();
            (self.changed)();
            return;
        }
        self.advance(&now, if let End::Failed(reason) = end { reason } else { String::new() }).await;
    }

    /// Go on with the next song. A few that cannot be played are skipped
    /// instead of falling silent.
    async fn advance(&self, now: &Arc<Mutex<Now>>, mut error: String) {
        let mut target = self.neighbour(now, 1);
        // Trying a page takes long.
        let tries = if web_provider(now).is_some() { 3 } else { 5 };
        for _ in 0..tries {
            let Some(next) = target.take() else { break };
            match self.start(next.clone()).await {
                Ok(_) => {
                    (self.changed)();
                    return;
                }
                Err(e) => {
                    error = e.to_string();
                    target = self.another(&next, 1).or_else(|| next.after(1));
                }
            }
        }
        self.drop_current().await;
        self.state.lock().error = error;
        (self.changed)();
    }

    async fn poll_web(&self, token: u64) {
        let Ok(_turn) = self.control.try_lock() else { return };
        let Some(now) = self.current().filter(|now| now.lock().token == token) else { return };
        let known = {
            let now = now.lock();
            match &now.item {
                Item::Web(tracks, status, _) => Some((tracks[now.index].clone(), status.clone())),
                _ => None,
            }
        };
        let Some((track, before)) = known else { return };
        let provider = track.provider;
        let status = match self.web.status(provider).await {
            Ok(status) if status.failed => Err(Fail::Platform("在线音乐播放中断。".into())),
            other => other,
        };
        match status {
            Err(e) => {
                self.drop_current().await;
                self.state.lock().error = e.to_string();
            }
            Ok(status) => {
                let near_end = before.duration > 0.0 && before.duration - before.position < 2.0;
                let ended = status.ended
                    || (near_end && (status.position < 2.0 || !status.playing))
                    // A trial ends somewhere, and a site may go on with a song of its own.
                    || (before.trial && before.playing && !status.playing)
                    || !is_named(&status.title, &track.title);
                let quiet = {
                    let s = self.state.lock();
                    s.user_paused || s.interacting
                };
                if ended && !quiet {
                    return self.advance(&now, String::new()).await;
                }
                let same = status.lyric == before.lyric && status.playing == before.playing;
                now.lock().item.heard(status);
                if same {
                    return;
                }
            }
        }
        (self.changed)();
    }

    /// Stop the current item. The page of the service that plays next is kept.
    async fn release_current(&self, next: Option<Provider>) {
        let old = self.state.lock().now.take();
        let Some(old) = old else { return };
        if let Some(provider) = web_provider(&old).filter(|p| Some(*p) != next) {
            self.web.release(provider).await;
        }
        if next.is_none() {
            self.relay.lock().take();
        }
        if let Some(playback) = playback(&old) {
            playback.stop();
        }
    }

    async fn drop_current(&self) {
        self.release_current(None).await;
    }

    fn fetch_cover(&self, track: &OnlineTrack, address: Option<String>) {
        let path = cover_path(&self.covers, &track.id());
        let Some(address) = address.filter(|a| !a.is_empty() && !path.is_file()) else { return };
        self.spawn(|me| async move {
            if online::save_art(&me.http, &address, &path).await {
                (me.changed)();
            }
        });
    }

    /// Read the music folder again if the last look is older than `age`.
    pub async fn rescan(&self, age: Duration) -> bool {
        if self.library.age().is_some_and(|known| known < age) {
            return false;
        }
        let library = self.library.clone();
        let changed = tokio::task::spawn_blocking(move || library.refresh()).await.unwrap_or(false);
        // The names inside new files follow; that takes longer.
        if !self.reading.swap(true, Ordering::Relaxed) {
            self.spawn(|me| async move {
                let library = me.library.clone();
                let work = tokio::task::spawn_blocking(move || library.read_tags() && library.refresh());
                if work.await.unwrap_or(false) {
                    (me.changed)();
                }
                me.reading.store(false, Ordering::Relaxed);
            });
        }
        changed
    }

    pub async fn close(&self) {
        self.state.lock().interacting = false;
        if let Ok(_turn) = tokio::time::timeout(Duration::from_secs(2), self.control.lock()).await {
            self.drop_current().await;
        }
        self.web.close().await;
        self.audio.close().await;
    }
}

/// The service whose page plays an item.
fn web_provider(now: &Arc<Mutex<Now>>) -> Option<Provider> {
    match &now.lock().item {
        Item::Web(tracks, ..) => Some(tracks[0].provider),
        _ => None,
    }
}

/// The item again if it is a radio station, which has no known length.
fn station(now: &Arc<Mutex<Now>>) -> Option<Target> {
    let now = now.lock();
    match &now.item {
        Item::Stream(tracks, sound)
            if tracks[now.index].provider == Provider::Radio && sound.playback.seconds == 0.0 =>
        {
            Some(Target::Online(tracks.clone(), now.index))
        }
        _ => None,
    }
}

/// An item in its list, to start it again.
fn target(now: &Arc<Mutex<Now>>) -> Target {
    let now = now.lock();
    match &now.item {
        Item::Local(tracks, _) => Target::Local(tracks.clone(), now.index),
        Item::Stream(tracks, _) | Item::Web(tracks, ..) => Target::Online(tracks.clone(), now.index),
    }
}

/// The sound this program makes for an item, if it is not a page's.
fn playback(now: &Arc<Mutex<Now>>) -> Option<Arc<Playback>> {
    match &now.lock().item {
        Item::Local(_, sound) | Item::Stream(_, sound) => Some(sound.playback.clone()),
        Item::Web(..) => None,
    }
}

impl Snapshot {
    fn sound(&mut self, sound: &Sound) {
        self.position = sound.playback.position();
        self.duration = sound.playback.seconds;
        self.lines = library::visible_lines(&sound.lyrics, library::current_line(&sound.lyrics, self.position));
    }
}

#[derive(Clone)]
enum Target {
    Local(Arc<Vec<LocalTrack>>, usize),
    Online(Arc<Vec<OnlineTrack>>, usize),
}

impl Target {
    /// How the song is announced.
    fn title(&self) -> String {
        let (title, artist) = match self {
            Self::Local(tracks, i) => (&tracks[*i].title, &tracks[*i].artist),
            Self::Online(tracks, i) if tracks[*i].provider == Provider::Radio => return tracks[*i].title.clone(),
            Self::Online(tracks, i) => (&tracks[*i].title, &tracks[*i].artist),
        };
        let known = artist.is_empty() || title.contains(artist.as_str());
        if known { format!("《{title}》") } else { format!("{artist}的《{title}》") }
    }
    fn is(&self, track: &LocalTrack) -> bool {
        matches!(self, Self::Local(tracks, i) if tracks[*i].id == track.id)
    }

    /// The song before or after this one. A search finds the same song by many
    /// singers, and whoever wants the next one wants to hear another.
    fn beside(&self, step: isize) -> Option<Self> {
        let mut next = self.following(step)?;
        while step > 0 && self.is_version_of(&next) {
            next = next.following(step)?;
        }
        Some(next)
    }

    /// The same, or another version of the song before falling silent.
    fn after(&self, step: isize) -> Option<Self> {
        self.beside(step).or_else(|| self.following(step))
    }

    fn following(&self, step: isize) -> Option<Self> {
        let place = |i: usize, count: usize| i.checked_add_signed(step).filter(|index| *index < count);
        Some(match self {
            Self::Local(tracks, i) => Self::Local(tracks.clone(), place(*i, tracks.len())?),
            // Stations go round in a circle, as on any radio.
            Self::Online(tracks, i) if tracks.len() > 1 && tracks[*i].provider == Provider::Radio => {
                let next = (*i as isize + step).rem_euclid(tracks.len() as isize);
                Self::Online(tracks.clone(), next as usize)
            }
            Self::Online(tracks, i) => Self::Online(tracks.clone(), place(*i, tracks.len())?),
        })
    }

    fn is_version_of(&self, other: &Self) -> bool {
        let (Self::Online(a, i), Self::Online(b, j)) = (self, other) else { return false };
        let (one, two) = (&a[*i], &b[*j]);
        one.provider != Provider::Radio && library::plain_title(&one.title) == library::plain_title(&two.title)
    }
}
