//! Zectrix NOTE4 screens. This program connects to them, shows them their
//! pages, and takes in their keys and questions.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use log::{info, warn};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::sleep;

use super::pages::Page;
use super::{Core, ScreenInfo};
use crate::app::lan_address;
use crate::audio::{Place, VolumeKey, step};
use crate::config::Note;
use crate::note4::{self, Connection, Event, Found, Gone, Key, Link, State, Trouble, Volume};
use crate::remote::atvv;
use crate::render::scene::Volume as Loudness;
use crate::util::Res;

const CONNECTING: &str = "正在连接";
const TAKEN: &str = "正由另一台电脑使用";
const SILENT: &str = "没有响应，请确认设备已唤醒并开启联网保持";
const REFUSED: &str = "设备没有接受连接，稍后重试";
const LOST: &str = "连接中断，正在重新连接";
const LEFT: &str = "已在设备上退出";
const OFF: &str = "已断开";
/// Seconds between two attempts, from the first to the last.
const PAUSES: [u64; 6] = [2, 5, 10, 20, 30, 60];

/// What serves one device, and the way to make it try again at once.
struct Task {
    work: JoinHandle<()>,
    again: Arc<Notify>,
}

#[derive(Default)]
pub(super) struct Notes {
    tasks: Mutex<HashMap<String, Task>>,
    links: Mutex<HashMap<String, Arc<Link>>>,
    invitations: Mutex<Option<JoinHandle<()>>>,
}

/// Lets go of everything that belongs to a connection.
struct Connected<'a>(&'a Core, &'a str);

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        let Self(core, id) = *self;
        core.notes.links.lock().remove(id);
        core.sync_sound();
        // Nobody will say any more what was said.
        if core.state.lock().voice.hears(id) {
            core.on_voice(id, atvv::Event::Aborted);
        }
        core.screen_gone(id);
    }
}

impl Core {
    /// Serve exactly the devices in the settings that are switched on.
    pub(super) fn sync_notes(&self) {
        let Some(me) = self.me.upgrade() else { return };
        let config = self.config();
        let wanted = |id: &str| config.note(id).is_some_and(|note| note.on);
        let mut tasks = self.notes.tasks.lock();
        tasks.retain(|id, task| {
            let stays = wanted(id) && !task.work.is_finished();
            if !stays {
                task.work.abort();
            }
            stays
        });
        self.state.lock().notes.retain(|id, _| wanted(id));
        for screen in config.screens.iter().filter(|s| wanted(&s.id)) {
            if let Some(task) = tasks.get(&screen.id) {
                // The address may have been corrected.
                task.again.notify_one();
                continue;
            }
            let again = Arc::new(Notify::new());
            let work = tokio::spawn(me.clone().serve_note(screen.id.clone(), again.clone()));
            tasks.insert(screen.id.clone(), Task { work, again });
        }
        let mut listening = self.notes.invitations.lock();
        if !config.has_note() {
            listening.take().inspect(JoinHandle::abort);
        } else if listening.is_none() {
            *listening = Some(tokio::spawn(me.accept_invitations()));
        }
    }

    /// Give all devices back, so that they show their own pages at once.
    pub(super) async fn close_notes(&self) {
        let links: Vec<Arc<Link>> = self.notes.links.lock().values().cloned().collect();
        futures_util::future::join_all(links.iter().map(|link| link.close())).await;
        for (_, task) in self.notes.tasks.lock().drain() {
            task.work.abort();
        }
        self.notes.invitations.lock().take().inspect(JoinHandle::abort);
    }

    /// Why a device shows something else at the moment; empty if it does not.
    pub(super) fn note_status(s: &super::State, id: &str, note: &Note) -> &'static str {
        s.notes.get(id).copied().unwrap_or(if note.on { CONNECTING } else { OFF })
    }

    fn note_is(&self, id: &str, status: &'static str) {
        if self.state.lock().notes.insert(id.to_string(), status) != Some(status) {
            self.touch();
        }
    }

    fn change_note(&self, id: &str, change: impl FnOnce(&mut Note)) -> Res<Value> {
        let mut screens = self.config().screens.clone();
        if let Some(note) = screens.iter_mut().find(|s| s.id == id).and_then(|s| s.note.as_mut()) {
            change(note);
        }
        self.set_config(&json!({"screens": screens}))
    }

    async fn serve_note(self: Arc<Self>, id: String, again: Arc<Notify>) {
        let mut attempts = 0;
        loop {
            let Some(note) = self.config().note(&id).filter(|note| note.on).cloned() else { return };
            let status = match self.reach_note(&id, &note).await {
                None => SILENT,
                Some(Found { state: State::Taken, .. }) => TAKEN,
                // It just shows its own page again after the last connection.
                Some(Found { state: State::Leaving, .. }) => CONNECTING,
                Some(found) => match Connection::open(&found, "Paper Agent").await {
                    Ok(connection) => {
                        attempts = 0;
                        match self.follow_note(&id, *found.place.ip(), connection).await {
                            Gone::Left => return self.note_left(id),
                            Gone::Closed => return,
                            Gone::Lost => {
                                warn!("与 NOTE4 的连接中断");
                                LOST
                            }
                        }
                    }
                    Err(Trouble::Silent) => SILENT,
                    Err(_) => REFUSED,
                },
            };
            self.note_is(&id, status);
            let pause = Duration::from_secs(PAUSES[attempts]);
            attempts = (attempts + 1).min(PAUSES.len() - 1);
            tokio::select! {
                _ = sleep(pause) => {}
                _ = again.notified() => attempts = 0,
            }
        }
    }

    /// Find a device where it was last, or wherever it is now.
    async fn reach_note(&self, id: &str, note: &Note) -> Option<Found> {
        if let Some(place) = note4::address(&note.address)
            && let Some(found) = note4::look(place).await.filter(|found| found.id == id)
        {
            return Some(found);
        }
        let Some(IpAddr::V4(own)) = lan_address() else { return None };
        let found = note4::find(own, false).await.into_iter().find(|found| found.id == id)?;
        info!("NOTE4 有了新的地址：{}", found.address);
        if let Err(e) = self.change_note(id, |note| note.address = found.address.clone()) {
            warn!("无法保存 NOTE4 的地址：{e}");
        }
        Some(found)
    }

    /// Somebody wants the device's own pages. Nobody may take them away again
    /// without being asked to.
    fn note_left(&self, id: String) {
        info!("NOTE4 已在设备上退出");
        // This ends the task it runs in, so it has to come last.
        self.spawn(|me| async move {
            if let Err(e) = me.change_note(&id, |note| note.on = false) {
                warn!("无法保存 NOTE4 的设置：{e}");
            }
            me.note_is(&id, LEFT);
        });
    }

    async fn accept_invitations(self: Arc<Self>) {
        let (sender, mut places) = mpsc::channel(4);
        let accept = async {
            while let Some(place) = places.recv().await {
                self.invited(place).await;
            }
        };
        tokio::join!(note4::invitations(sender), accept);
    }

    /// Somebody asked on the device for the computer it was used with last.
    async fn invited(&self, place: SocketAddrV4) {
        let Some(found) = note4::look(place).await else { return };
        if self.config().note(&found.id).is_none() || self.notes.links.lock().contains_key(&found.id) {
            return;
        }
        info!("NOTE4 请求连接");
        if let Err(e) = self.change_note(&found.id, |note| (note.on, note.address) = (true, found.address.clone())) {
            warn!("无法保存 NOTE4 的设置：{e}");
        }
        if let Some(task) = self.notes.tasks.lock().get(&found.id) {
            task.again.notify_one();
        }
    }

    /// Serve a device until the connection ends.
    async fn follow_note(&self, id: &str, address: Ipv4Addr, mut connection: Connection) -> Gone {
        let link = connection.link.clone();
        self.notes.links.lock().insert(id.to_string(), link.clone());
        self.sync_sound();
        let _connected = Connected(self, id);
        self.note_is(id, "");
        info!("已连接 NOTE4：{address}");
        let report = async {
            let mut about = ScreenInfo { model: "NOTE4".into(), ..Default::default() };
            let mut round = 0;
            loop {
                if round % 12 == 0
                    && let Some(status) = link.status().await
                {
                    // The signal always trembles a little.
                    (about.battery, about.signal) = (status.battery, status.signal.map(|s| s / 5 * 5));
                }
                let _ = self.screen_seen(id, address.into(), Some(about.clone()));
                sleep(Duration::from_secs(5)).await;
                round += 1;
            }
        };
        let listen = async {
            while let Some(event) = connection.events.recv().await {
                match event {
                    Event::Key(key, long) => self.on_note_key(id, key, long),
                    Event::Listening => self.on_voice(id, atvv::Event::Started),
                    Event::Heard(Some(pcm)) => self.on_voice(id, atvv::Event::Complete(pcm)),
                    Event::Heard(None) => self.on_voice(id, atvv::Event::Aborted),
                    Event::Gone(why) => return why,
                }
            }
            Gone::Lost
        };
        tokio::select! {
            why = listen => why,
            _ = report => Gone::Lost,
            _ = self.draw_note(id, &link) => Gone::Lost,
        }
    }

    /// Show the device its page whenever that changes. A picture takes it
    /// almost a second; what changes meanwhile is only shown as it is then.
    async fn draw_note(&self, id: &str, link: &Link) {
        let mut versions = self.versions();
        let (mut spoiled, mut recording) = (link.spoiled(), link.recording());
        // The picture on the device: its version, and its number there.
        let mut there: Option<(u64, u32)> = None;
        loop {
            // It takes no pictures while somebody talks into it.
            if recording.wait_for(|on| !on).await.is_err() {
                return;
            }
            versions.borrow_and_update();
            if there.is_some_and(|(_, number)| number == *spoiled.borrow_and_update()) {
                there = None;
                sleep(Duration::from_millis(300)).await;
            }
            let (name, version) = self.show(id).await;
            if there.is_none_or(|(known, _)| known != version) {
                let (version, dots) = self.frames.dots(&name);
                match link.show(&dots).await {
                    Ok(number) => there = Some((version, number)),
                    // The last picture is still being drawn.
                    Err(Trouble::Busy) => sleep(Duration::from_millis(40)).await,
                    // The end of the connection is reported separately.
                    Err(_) => sleep(Duration::from_millis(500)).await,
                }
                continue;
            }
            tokio::select! {
                _ = versions.changed() => {}
                _ = spoiled.changed() => {}
            }
        }
    }

    /// Three keys have to be enough, so what they do depends on the page. The
    /// bottom line of every page tells it.
    fn on_note_key(&self, id: &str, key: Key, long: bool) {
        let view = self.view_of(id);
        let page = self.state.lock().view(&view).keyed();
        let action = match (key, long) {
            (Key::Up, true) if page == Page::Home => "open_clock",
            (Key::Up, true) => "back",
            (Key::Down, true) if page == Page::MusicList => "music_source",
            (Key::Down, true) => "menu",
            (Key::Up, false) if page == Page::Music => "volume_up",
            (Key::Down, false) if page == Page::Music => "volume_down",
            (Key::Up, false) => "up",
            (Key::Down, false) => "down",
            (Key::Confirm, _) => "confirm",
        };
        self.spawn(|me| async move {
            if let Err(e) = me.press(&view, action).await {
                warn!("NOTE4 按键动作失败：{e}");
            }
        });
    }

    /// Let the music be heard where the settings say.
    pub(super) fn sync_sound(&self) {
        let (place, volume) = {
            let s = self.state.lock();
            match s.config.note(&s.config.music_screen) {
                None => (Place::Speaker(s.app.speaker.clone()), None),
                Some(note) => {
                    let link = self.notes.links.lock().get(&s.config.music_screen).cloned();
                    let place = |link| Place::Note(link, Volume::Live(self.note_volume.clone()));
                    (link.map_or(Place::Nowhere, place), Some(if s.note_muted { 0 } else { note.volume }))
                }
            }
        };
        volume.inspect(|volume| self.note_volume.store(*volume, Ordering::Relaxed));
        self.player.set_place(place);
    }

    /// Change the loudness of the NOTE4 that plays the music. `None` if it is
    /// this computer that is heard now.
    pub(super) fn change_note_volume(&self, key: VolumeKey, from_voice: bool) -> Option<Loudness> {
        let (id, volume, muted) = {
            let mut s = self.state.lock();
            let id = s.config.music_screen.clone();
            let old = s.config.note(&id)?.volume;
            // An answer may come from the computer meanwhile.
            if s.overlay.is_some() && s.voice.remote() != id && !from_voice {
                return None;
            }
            let (level, muted) = step(old as f64 / 100.0, s.note_muted, key);
            s.note_muted = muted;
            (id, (level * 100.0).round() as u8, muted)
        };
        if key != VolumeKey::Keep {
            if let Err(e) = self.change_note(&id, |note| note.volume = volume) {
                warn!("无法保存 NOTE4 的音量：{e}");
            }
            self.sync_sound();
        }
        Some(Loudness { percent: volume as u32, muted })
    }

    /// Where an answer is heard: on the device it was asked with, or from the
    /// speaker in the settings.
    pub(super) fn answer_place(&self) -> Place {
        let s = self.state.lock();
        let asked_with = s.voice.remote();
        let note = s.config.note(asked_with).filter(|note| note.speak);
        let link = note.and_then(|note| Some((self.notes.links.lock().get(asked_with)?.clone(), note.volume)));
        link.map_or_else(
            || Place::Speaker(s.app.speaker.clone()),
            |(link, volume)| Place::Note(link, Volume::Fixed(volume)),
        )
    }
}
