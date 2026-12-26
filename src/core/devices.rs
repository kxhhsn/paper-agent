//! Remotes and screens: which are here, and what their keys do.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use log::{info, warn};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::Core;
use super::music::Found;
use super::pages::{Page, SHARED, View};
use crate::audio::VolumeKey;
use crate::config::{Config, Kind, MAX_SCREENS, Note, Remote, Screen};
use crate::remote::{self, KeyState, NO_VOICE, Signal, profiles};
use crate::render::Panel;
use crate::render::scene::Volume;
use crate::util::Res;

const SCREEN_GONE: Duration = Duration::from_secs(20);
pub(super) const VOLUME_SHOWN: Duration = Duration::from_secs(2);
/// A held key goes through a song this often.
const JUMPS: Duration = Duration::from_millis(250);

/// What a screen told about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ScreenInfo {
    /// Hardware, for example `PaperS3`; empty for old firmware.
    pub model: String,
    pub firmware: String,
    pub battery: Option<u8>,
    pub signal: Option<i32>,
}

/// Whether a screen that asks may show anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// It is one of the user's screens.
    Added,
    /// Nobody has agreed to it yet.
    Waiting,
    /// The user does not want it, or not any more.
    Refused,
}

pub(super) struct SeenScreen {
    info: ScreenInfo,
    address: String,
    at: Instant,
    pub(super) online: bool,
    /// The user removed it, or did not want it in the first place.
    refused: bool,
}

pub(super) struct RemoteState {
    connection: &'static str,
    battery: Option<u8>,
    keys: KeyState,
    /// Keys that were pressed since the start, for the page.
    seen: Vec<String>,
    last: String,
    presses: u64,
    /// When a held key last did something.
    repeated: Option<Instant>,
}

impl Default for RemoteState {
    fn default() -> Self {
        Self {
            connection: "正在连接",
            battery: None,
            keys: KeyState::Missing,
            seen: Vec::new(),
            last: String::new(),
            presses: 0,
            repeated: None,
        }
    }
}

/// A measured charge trembles. It only rises again when a screen is charged,
/// and then by more than one percent sooner or later.
fn steady(known: Option<u8>, now: Option<u8>) -> Option<u8> {
    match (known, now) {
        (Some(known), Some(now)) if now == known.saturating_add(1) && now < 100 => Some(known),
        _ => now,
    }
}

/// Only these repeat while a key is held.
fn repeats(action: &str) -> bool {
    matches!(action, "up" | "down" | "left" | "right" | "volume_up" | "volume_down" | "music_forward" | "music_rewind")
}

impl Core {
    // ------------------------------------------------------------ screens

    /// The view a screen shows.
    pub fn view_of(&self, screen: &str) -> String {
        let s = self.state.lock();
        if s.views.contains_key(screen) { screen.to_string() } else { SHARED.to_string() }
    }

    /// The screen whose charge belongs on a picture, and the charge: the one
    /// that asks, or for the control page the only one that shows this view.
    pub(super) fn charge(&self, view: &str, screen: &str) -> Option<(String, u8)> {
        let s = self.state.lock();
        if let Some(seen) = s.screens.get(screen) {
            return seen.info.battery.map(|level| (screen.to_string(), level));
        }
        let shows = |id: &str| if s.views.contains_key(id) { id == view } else { view == SHARED };
        let mut known = s.screens.iter().filter(|(id, seen)| seen.online && shows(id));
        let level = known.next().and_then(|(id, seen)| Some((id.clone(), seen.info.battery?)));
        level.filter(|_| known.next().is_none())
    }

    /// A screen asked for its picture or sent something. One that nobody has
    /// added is noted as well, so that the page can offer it.
    pub fn screen_seen(&self, id: &str, address: IpAddr, info: Option<ScreenInfo>) -> Standing {
        let changed = {
            let s = &mut *self.state.lock();
            let full = s.screens.len() >= MAX_SCREENS * 2 && s.config.screen(id).is_none();
            if full && !s.screens.contains_key(id) {
                return Standing::Waiting;
            }
            let address = address.to_canonical().to_string();
            let now = Instant::now();
            let new = || SeenScreen {
                info: ScreenInfo::default(),
                address: String::new(),
                at: now,
                online: false,
                refused: false,
            };
            let seen = s.screens.entry(id.to_string()).or_insert_with(new);
            seen.at = now;
            let mut changed = !std::mem::replace(&mut seen.online, true);
            if seen.address != address {
                seen.address = address;
                changed = true;
            }
            if let Some(mut info) = info {
                info.battery = steady(seen.info.battery, info.battery);
                if info != seen.info {
                    seen.info = info;
                    changed = true;
                }
            }
            changed
        };
        if changed {
            self.touch();
            self.wake.notify_one();
        }
        self.standing(id)
    }

    /// Whether a screen may show anything now.
    pub fn standing(&self, id: &str) -> Standing {
        let s = self.state.lock();
        match s.screens.get(id) {
            _ if s.config.screen(id).is_some() => Standing::Added,
            Some(seen) if seen.refused => Standing::Refused,
            _ => Standing::Waiting,
        }
    }

    /// Somebody at a screen that was removed wants it to be asked for again.
    pub fn screen_returns(&self, id: &str) {
        if let Some(seen) = self.state.lock().screens.get_mut(id) {
            seen.refused = false;
        }
    }

    /// Use a screen from now on. A NOTE4 has an address where it is called.
    pub fn add_screen(&self, id: &str, note: Option<&str>) -> Res<()> {
        let mut screens = self.config().screens.clone();
        if screens.iter().any(|s| s.id == id) {
            return Ok(());
        }
        let mut screen = Screen::new(id);
        if let Some(address) = note {
            // It has keys of its own.
            (screen.show, screen.note) = ("own".into(), Some(Note::at(address)));
        }
        screens.push(screen);
        self.set_config(&json!({"screens": screens})).map(drop)
    }

    /// Forget a screen, or do not take one that asks. It is told so when it
    /// asks the next time.
    pub fn remove_screen(&self, id: &str) -> Res<()> {
        let mut screens = self.config().screens.clone();
        let count = screens.len();
        screens.retain(|s| s.id != id);
        if let Some(seen) = self.state.lock().screens.get_mut(id) {
            seen.refused = true;
        }
        if screens.len() < count {
            self.set_config(&json!({"screens": screens}))?;
        }
        self.touch();
        self.wake.notify_one();
        Ok(())
    }

    /// Screens that ask although they were not added, with those the user did
    /// not want. For a search, which shows everything that is there.
    pub fn strangers(&self) -> Vec<Value> {
        let s = self.state.lock();
        let strange = s.screens.iter().filter(|(id, seen)| seen.online && s.config.screen(id).is_none());
        strange.map(|(id, seen)| Self::stranger(id, seen)).collect()
    }

    fn stranger(id: &str, seen: &SeenScreen) -> Value {
        json!({"id": id, "kind": Kind::of(id, false), "address": seen.address, "model": seen.info.model,
            "firmware": seen.info.firmware, "battery": seen.info.battery, "refused": seen.refused})
    }

    /// A screen says goodbye instead of falling silent.
    pub(super) fn screen_gone(&self, id: &str) {
        if let Some(seen) = self.state.lock().screens.get_mut(id) {
            seen.online = false;
        }
        self.touch();
    }

    /// What a screen shows its pages on.
    pub(super) fn panel(&self, screen: &str) -> Panel {
        if self.state.lock().config.note(screen).is_some() { Panel::Note } else { Panel::Wide }
    }

    /// Whether the state of any screen changed, and when to look again. One
    /// that was never added is forgotten when it is gone.
    pub(super) fn check_screens(
        screens: &mut std::collections::BTreeMap<String, SeenScreen>, config: &Config,
        due: &mut dyn FnMut(Instant) -> bool,
    ) -> bool {
        let mut changed = false;
        screens.retain(|id, seen| {
            if seen.online && due(seen.at + SCREEN_GONE) {
                (seen.online, changed) = (false, true);
            }
            seen.online || config.screen(id).is_some()
        });
        changed
    }

    /// Make the views fit to what the screens are supposed to show.
    pub(super) fn sync_views(&self, config: &Config) {
        let mut s = self.state.lock();
        s.views.retain(|id, v| id == SHARED || config.shown_on(id) == v.show());
        for screen in &config.screens {
            let show = config.shown_on(&screen.id);
            if !show.is_empty() {
                s.views.entry(screen.id.clone()).or_insert_with(|| View::new(show));
            }
        }
        self.frames.keep(|name| s.views.contains_key(name.split('\n').next().unwrap_or(name)));
    }

    /// The user's screens in the order they were added.
    pub(super) fn screens_state(s: &super::State) -> Value {
        let main = s.config.main_screen().map(|main| main.id.as_str());
        let row = |screen: &Screen| {
            let id = screen.id.as_str();
            let seen = s.screens.get(id);
            let info = seen.map(|s| s.info.clone()).unwrap_or_default();
            let mut row = json!({"id": id, "name": screen.name, "show": screen.show, "kind": screen.kind(),
                "main": main == Some(id), "online": seen.is_some_and(|s| s.online),
                "address": seen.map(|s| s.address.as_str()), "model": info.model, "firmware": info.firmware,
                "battery": info.battery, "signal": info.signal});
            if let Some(note) = &screen.note {
                row["address"] = json!(note.address);
                row["note4"] = json!({"on": note.on, "speak": note.speak, "volume": note.volume,
                    "status": Self::note_status(s, id, note)});
            }
            row
        };
        json!(s.config.screens.iter().map(row).collect::<Vec<_>>())
    }

    /// Screens that ask to be added.
    pub(super) fn waiting_state(s: &super::State) -> Value {
        let waits = |(id, seen): &(&String, &SeenScreen)| seen.online && !seen.refused && s.config.screen(id).is_none();
        json!(s.screens.iter().filter(waits).map(|(id, seen)| Self::stranger(id, seen)).collect::<Vec<_>>())
    }

    pub fn screens_online(&self) -> usize {
        let s = self.state.lock();
        s.screens.iter().filter(|(id, seen)| seen.online && s.config.screen(id).is_some()).count()
    }

    // ------------------------------------------------------------ remotes

    /// Serve exactly the remotes in the settings.
    pub fn sync_remotes(&self) {
        let config = self.config();
        let mut tasks = self.remote_tasks.lock();
        tasks.retain(|address, task| {
            let wanted = if address.is_empty() {
                config.remotes.is_empty() && config.find_remotes
            } else {
                config.remote(address).is_some()
            };
            if !wanted {
                task.abort();
            }
            wanted && !task.is_finished()
        });
        {
            let mut s = self.state.lock();
            s.remotes.retain(|address, _| config.remote(address).is_some());
            for remote in &config.remotes {
                s.remotes.entry(remote.address.clone()).or_default();
            }
        }
        let Some(me) = self.me.upgrade() else { return };
        for remote in &config.remotes {
            if tasks.contains_key(&remote.address) {
                continue;
            }
            let (me, address) = (me.clone(), remote.address.clone());
            let serve = async move {
                let (sender, mut signals) = mpsc::channel(256);
                let receive = async {
                    while let Some(signal) = signals.recv().await {
                        me.on_signal(&address, signal);
                    }
                };
                tokio::join!(remote::run(address.clone(), sender), receive);
            };
            tasks.insert(remote.address.clone(), tokio::spawn(serve));
        }
        if config.remotes.is_empty() && config.find_remotes && !tasks.contains_key("") {
            tasks.insert(String::new(), tokio::spawn(async move { me.discover_remotes().await }));
        }
    }

    pub fn restart_remotes(&self) {
        for (_, task) in self.remote_tasks.lock().drain() {
            task.abort();
        }
        self.state.lock().remotes.clear();
        self.sync_remotes();
        self.touch();
    }

    /// As long as none was chosen, use every paired remote that can talk.
    async fn discover_remotes(&self) {
        loop {
            let found = remote::paired().await.unwrap_or_default();
            let remotes: Vec<Remote> =
                found.iter().filter(|p| p.voice).map(|p| Remote::new(&p.address, &p.name)).collect();
            if !remotes.is_empty() {
                let names: Vec<&str> = remotes.iter().map(|r| r.name.as_str()).collect();
                info!("自动使用已配对的语音遥控器：{}", names.join("、"));
                // This ends the task it runs in, so it has to come last.
                self.spawn(|me| async move {
                    if let Err(e) = me.set_config(&json!({"remotes": remotes})) {
                        warn!("无法保存遥控器：{e}");
                    }
                });
                return;
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }

    pub fn on_signal(&self, address: &str, signal: Signal) {
        match signal {
            Signal::Voice(event) => return self.on_voice(address, event),
            Signal::Key(name, value) => return self.on_key(address, &name, value),
            Signal::Connection(state) => self.remote_state(address, |r| r.connection = state),
            Signal::Keys(state) => self.remote_state(address, |r| r.keys = state),
            Signal::Battery(level) => self.remote_state(address, |r| r.battery = level),
        }
        self.touch();
    }

    fn remote_state(&self, address: &str, change: impl FnOnce(&mut RemoteState)) {
        change(self.state.lock().remotes.entry(address.to_string()).or_default());
    }

    /// A key went down (1), is held (2) or came up (0).
    pub fn on_key(&self, address: &str, name: &str, value: i32) {
        let (view, action) = {
            let s = &mut *self.state.lock();
            let view = s.led();
            let remote = s.config.remote(address);
            let mut action = remote.map_or_else(|| profiles::usual(name), |r| r.action(name)).to_string();
            // The key that brought the clock takes it away again.
            if action == "open_clock" && s.seen(&view).page == Page::Clock {
                action = "home".into();
            }
            let beside_song = s.seen(&view).page == Page::Music && matches!(&*action, "up" | "down");
            let jumps = beside_song || matches!(&*action, "music_forward" | "music_rewind");
            let state = s.remotes.entry(address.to_string()).or_default();
            let talks = !address.starts_with("input:") && state.connection != NO_VOICE;
            if talks && profiles::is_voice_key(name) {
                return;
            }
            match value {
                1 => {
                    state.presses += 1;
                    state.last = name.to_string();
                    if state.seen.len() < 100 && !state.seen.iter().any(|k| k == name) {
                        state.seen.push(name.to_string());
                    }
                }
                2 if repeats(&action) => {
                    if jumps && state.repeated.is_some_and(|at| at.elapsed() < JUMPS) {
                        return;
                    }
                    state.repeated = Some(Instant::now());
                }
                _ => return,
            }
            (view, action)
        };
        if value == 1 {
            self.touch();
        }
        // The next key must not have to wait for this one.
        self.spawn(|me| async move {
            if let Err(e) = me.press(&view, &action).await {
                warn!("遥控器按键动作失败：{e}");
            }
        });
    }

    /// Do what a key or a touch stands for. Stations and the pages of music
    /// services answer slowly; what is pressed meanwhile is not queued up.
    pub async fn press(&self, view: &str, action: &str) -> Res<()> {
        let slow = self.is_slow(view, action);
        let turn = if slow { self.web_action.try_lock().ok() } else { None };
        if slow && turn.is_none() {
            return Ok(());
        }
        self.action(view, action, false).await
    }

    fn is_slow(&self, view: &str, action: &str) -> bool {
        let library = self.player.library.tracks();
        let s = self.state.lock();
        let v = s.seen(view);
        let command = matches!(
            action,
            "music_toggle" | "music_next" | "music_previous" | "music_pause" | "music_resume" | "music_stop"
        );
        let moves = v.page == Page::Music && matches!(action, "confirm" | "left" | "right");
        let selected = || s.songs(s.shelf(&library), &library).get(v.song);
        let opens = v.page == Page::MusicList && action == "confirm" && matches!(selected(), Some(Found::Online(_)));
        opens || action == "music_random" || ((command || moves) && self.player.on_web())
    }

    /// Turn it up or down where the music is heard. A key that is pressed
    /// during an answer is meant for the answer.
    async fn turn_volume(&self, key: VolumeKey, from_voice: bool) -> Res<Volume> {
        let volume = match self.change_note_volume(key, from_voice) {
            Some(volume) => volume,
            None => self.audio.volume(key).await?,
        };
        self.state.lock().loudness = Some(volume);
        self.touch();
        Ok(volume)
    }

    /// The same for the control page, which shows it itself. It asks first,
    /// because other programs change the volume of the computer as well.
    pub async fn loudness(&self, percent: Option<u8>) -> Res<Volume> {
        self.turn_volume(percent.map_or(VolumeKey::Keep, VolumeKey::To), false).await
    }

    /// The same with the volume shown on the screens for a moment.
    pub(super) async fn change_volume(&self, key: VolumeKey, from_voice: bool) -> Option<Volume> {
        match self.turn_volume(key, from_voice).await {
            Ok(volume) => {
                let mut s = self.state.lock();
                (s.volume, s.jump) = (Some((volume, Instant::now() + VOLUME_SHOWN)), None);
                drop(s);
                self.touch();
                self.wake.notify_one();
                Some(volume)
            }
            Err(e) => {
                warn!("无法调整系统音量：{e}");
                None
            }
        }
    }

    /// The name of the key that does the same as a button of a page, or
    /// nothing if no remote has one.
    pub(super) fn menu_key(s: &super::State) -> String {
        let on = |remote: &Remote| {
            let seen = s.remotes.get(&remote.address).map(|r| r.seen.as_slice()).unwrap_or_default();
            let keys = seen.iter().chain(remote.keys.keys()).map(String::as_str);
            let usual = profiles::keys_of(&remote.name).iter().copied();
            keys.chain(usual).find(|key| remote.action(key) == "menu").map(profiles::key_name)
        };
        s.config.remotes.iter().find_map(on).unwrap_or_default()
    }

    pub(super) fn remotes_state(s: &super::State) -> Value {
        let row = |remote: &Remote| {
            let blank = RemoteState::default();
            let state = s.remotes.get(&remote.address).unwrap_or(&blank);
            json!({"address": remote.address, "connection": state.connection, "battery": state.battery,
                "keys": state.keys.text(), "key_state": state.keys, "last": state.last, "presses": state.presses,
                "names": profiles::describe(
                    state.seen.iter().chain(remote.keys.keys()).map(String::as_str)),
                "usual": profiles::keys_of(&remote.name), "seen": state.seen})
        };
        json!(s.config.remotes.iter().map(row).collect::<Vec<_>>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trembling_charge_stays() {
        let mut shown = Some(84);
        let mut all = Vec::new();
        for now in [83, 84, 83, 84, 85, 86, 88, 87, 99, 100] {
            shown = steady(shown, Some(now));
            all.push(shown.unwrap());
        }
        assert_eq!(all, [83, 83, 83, 83, 85, 85, 88, 87, 99, 100]);
        assert_eq!((steady(None, Some(5)), steady(Some(5), None)), (Some(5), None));
    }
}
