//! Sound output and system volume, the same on every platform.
//!
//! Producers fill a [`Feed`]; the platform's sound server empties it at its
//! own pace. Pausing, stopping and position reports go through [`Output`].

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use tokio::sync::Notify;

use crate::note4;
use crate::render::scene::Volume;
use crate::util::{Res, platform};

pub mod convert;
pub mod decode;
#[cfg(not(target_os = "linux"))]
mod device;
mod id3;
#[cfg(target_os = "linux")]
mod pulse;
#[cfg(not(target_os = "linux"))]
use device as backend;
#[cfg(target_os = "linux")]
use pulse as backend;
mod silent;

/// Interleaved 32-bit float samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub rate: u32,
    pub channels: u8,
}

impl Spec {
    pub fn bytes_per_second(&self) -> u64 {
        self.rate as u64 * self.channels as u64 * 4
    }
}

/// Speech should start at once but may arrive much faster than it is spoken,
/// so many seconds of it are kept.
const SPEECH_RESERVE: u64 = 4;
const MUSIC_RESERVE: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Music,
    Speech,
}

#[derive(Clone, Debug, Serialize)]
pub struct Speaker {
    pub name: String,
    pub description: String,
    pub default: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeKey {
    Up,
    Down,
    /// Silent, or not any more.
    Mute,
    Unmute,
    /// To this many percent.
    To(u8),
    /// Only asks how loud it is.
    Keep,
}

/// The loudness after a change, as a share of the usual maximum, and whether
/// it is silent. Steps land on whole multiples of five percent, as a listener
/// expects.
pub fn step(level: f64, muted: bool, key: VolumeKey) -> (f64, bool) {
    let round = |v: f64| (v * 20.0).round() / 20.0;
    match key {
        // Never raise above 100 %, but leave a louder setting made elsewhere
        // alone. Whoever wants it louder wants to hear something.
        VolumeKey::Up => (round(level + 0.05).min(level.max(1.0)), false),
        VolumeKey::Down => (round(level - 0.05).max(0.0), muted),
        VolumeKey::Mute => (level, !muted),
        VolumeKey::Unmute => (level, false),
        VolumeKey::To(percent) => (percent.min(100) as f64 / 100.0, muted && percent == 0),
        VolumeKey::Keep => (level, muted),
    }
}

#[derive(Default)]
struct FeedState {
    data: VecDeque<u8>,
    /// The producer is done; play what is left.
    ended: bool,
    /// Nobody listens any more.
    closed: bool,
}

/// A bounded queue between a decoder or network stream and the sound server.
pub struct Feed {
    state: Mutex<FeedState>,
    capacity: usize,
    room: Condvar,
    room_async: Notify,
}

impl Feed {
    pub(crate) fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self { state: Mutex::default(), capacity, room: Condvar::new(), room_async: Notify::new() })
    }

    /// Take up to `limit` bytes. The flag tells whether this was the end.
    pub(crate) fn take(&self, limit: usize, out: &mut Vec<u8>) -> bool {
        let mut state = self.state.lock();
        let count = limit.min(state.data.len());
        let (a, b) = state.data.as_slices();
        let first = count.min(a.len());
        out.extend_from_slice(&a[..first]);
        out.extend_from_slice(&b[..count - first]);
        state.data.drain(..count);
        let finished = state.ended && state.data.is_empty();
        drop(state);
        if count > 0 {
            self.room.notify_all();
            self.room_async.notify_one();
        }
        finished
    }

    /// No more samples will follow.
    pub(crate) fn end(&self) {
        self.state.lock().ended = true;
    }

    pub(crate) fn close(&self) {
        self.state.lock().closed = true;
        self.room.notify_all();
        self.room_async.notify_one();
    }

    /// Append what fits; `None` once the output has been stopped.
    pub(crate) fn offer(&self, data: &[u8]) -> Option<usize> {
        let mut state = self.state.lock();
        if state.closed {
            return None;
        }
        let count = data.len().min(self.capacity.saturating_sub(state.data.len()));
        state.data.extend(&data[..count]);
        Some(count)
    }
}

/// Where something is heard.
#[derive(Clone)]
pub enum Place {
    /// A speaker of this computer; an empty name is the usual one.
    Speaker(String),
    Note(Arc<note4::Link>, note4::Volume),
    /// A NOTE4 that is not connected at the moment.
    Nowhere,
}

impl Place {
    /// Whether this is the same device, however loud it is.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Speaker(a), Self::Speaker(b)) => a == b,
            (Self::Note(a, _), Self::Note(b, _)) => Arc::ptr_eq(a, b),
            (Self::Nowhere, Self::Nowhere) => true,
            _ => false,
        }
    }

    /// Whether anything can be heard there now.
    pub fn is_there(&self) -> bool {
        match self {
            Self::Speaker(_) => true,
            Self::Note(link, _) => link.is_open(),
            Self::Nowhere => false,
        }
    }

    pub fn check(&self) -> Res<()> {
        if self.is_there() {
            return Ok(());
        }
        platform("NOTE4 没有连接。请唤醒设备，或在“音乐”页改为由电脑播放。")
    }
}

/// Passes what other programs of this one play on to a NOTE4.
pub struct Relay {
    output: Output,
    _recording: Option<backend::Recording>,
}

impl Relay {
    pub fn is_at(&self, place: &Place) -> bool {
        let Stream::Note(speaker) = &self.output.stream else { return false };
        speaker.is_playing() && matches!(place, Place::Note(link, _) if speaker.is_on(link))
    }
}

/// The speaker for programs whose sound is passed on.
pub const QUIET: &str = backend::QUIET;

enum Stream {
    Speaker(backend::Stream),
    Silent(silent::Stream),
    Note(note4::Speaker),
}

/// Forward a call to whichever stream this is.
macro_rules! stream {
    ($self:expr, $stream:ident => $call:expr) => {
        match &$self.stream {
            Stream::Speaker($stream) => $call,
            Stream::Silent($stream) => $call,
            Stream::Note($stream) => $call,
        }
    };
}

pub struct Output {
    feed: Arc<Feed>,
    spec: Spec,
    stream: Stream,
}

impl Output {
    /// Something that is heard on a NOTE4.
    pub fn on_note(link: Arc<note4::Link>, volume: note4::Volume, spec: Spec) -> Self {
        let seconds = if matches!(volume, note4::Volume::Live(_)) { MUSIC_RESERVE } else { SPEECH_RESERVE };
        let feed = Feed::new((spec.bytes_per_second() * seconds) as usize);
        let stream = Stream::Note(note4::Speaker::open(link, volume, spec, feed.clone()));
        Self { feed, spec, stream }
    }

    pub fn spec(&self) -> Spec {
        self.spec
    }

    /// Queue samples from a thread, waiting for room. False after a stop.
    pub fn write_blocking(&self, mut data: &[u8]) -> bool {
        while !data.is_empty() {
            let Some(count) = self.feed.offer(data) else { return false };
            if count > 0 {
                data = &data[count..];
                stream!(self, s => s.wake());
            } else {
                let mut state = self.feed.state.lock();
                if !state.closed && state.data.len() >= self.feed.capacity {
                    self.feed.room.wait(&mut state);
                }
            }
        }
        true
    }

    /// Queue samples from a task, waiting for room. False after a stop.
    pub async fn write(&self, mut data: &[u8]) -> bool {
        while !data.is_empty() {
            let Some(count) = self.feed.offer(data) else { return false };
            if count > 0 {
                data = &data[count..];
                stream!(self, s => s.wake());
            } else {
                self.feed.room_async.notified().await;
            }
        }
        true
    }

    /// No more samples will follow.
    pub fn finish(&self) {
        self.feed.end();
        stream!(self, s => s.wake());
    }

    /// Wait until the last sample has been heard.
    pub async fn finished(&self) -> Res<()> {
        stream!(self, s => s.finished().await)
    }

    pub async fn pause(&self, paused: bool) -> Res<()> {
        stream!(self, s => s.pause(paused).await)
    }

    /// How much has left the speaker so far.
    pub async fn heard(&self) -> Option<Duration> {
        stream!(self, s => s.heard(self.spec).await)
    }

    pub fn stop(&self) {
        self.feed.close();
        stream!(self, s => s.stop());
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Estimates the playback position between two reports of the sound server.
#[derive(Clone, Copy, Debug)]
pub struct Position {
    at: Duration,
    since: Option<Instant>,
}

impl Default for Position {
    fn default() -> Self {
        Self { at: Duration::ZERO, since: None }
    }
}

impl Position {
    pub fn set(&mut self, heard: Duration, running: bool) {
        *self = Self { at: heard, since: running.then(Instant::now) };
    }
    pub fn now(&self) -> Duration {
        self.at + self.since.map_or(Duration::ZERO, |t| t.elapsed())
    }
    pub fn run(&mut self, running: bool) {
        self.set(self.now(), running);
    }
}

#[derive(Default)]
pub struct Audio {
    server: backend::Server,
    /// Swallows all sound instead.
    silent: Option<silent::Silence>,
}

impl Audio {
    /// For tests and machines without a sound system.
    pub fn silent(speed: f64) -> Self {
        Self { silent: Some(silent::Silence::new(speed)), ..Default::default() }
    }

    /// Open a stream. `target` names a speaker, empty for the system default.
    pub async fn open(&self, spec: Spec, target: &str, purpose: Use) -> Res<Output> {
        let seconds = if purpose == Use::Music { MUSIC_RESERVE } else { SPEECH_RESERVE };
        let feed = Feed::new((spec.bytes_per_second() * seconds) as usize);
        let stream = match &self.silent {
            Some(silence) => Stream::Silent(silent::Stream::open(spec, silence.speed, feed.clone())),
            None => Stream::Speaker(self.server.open(spec, target, purpose, feed.clone()).await?),
        };
        Ok(Output { feed, spec, stream })
    }

    /// Open a stream at any place.
    pub async fn open_at(&self, spec: Spec, place: &Place, purpose: Use) -> Res<Output> {
        place.check()?;
        match place {
            Place::Note(link, volume) => Ok(Output::on_note(link.clone(), volume.clone(), spec)),
            Place::Speaker(name) => self.open(spec, name, purpose).await,
            Place::Nowhere => unreachable!("checked before"),
        }
    }

    /// Pass on what is played into the quiet speaker.
    pub async fn relay(&self, link: &Arc<note4::Link>, volume: &note4::Volume) -> Res<Relay> {
        let spec = Spec { rate: 16_000, channels: 1 };
        // Whatever waits here is heard later than it is seen.
        let feed = Feed::new((spec.bytes_per_second() / 2) as usize);
        let recording = match self.silent {
            Some(_) => None,
            None => Some(self.server.record(spec, feed.clone()).await?),
        };
        let stream = Stream::Note(note4::Speaker::open(link.clone(), volume.clone(), spec, feed.clone()));
        Ok(Relay { output: Output { feed, spec, stream }, _recording: recording })
    }

    /// Let the pages this program shows be heard at another speaker.
    pub async fn route(&self, target: &str) -> Res<()> {
        if self.silent.is_some() { Ok(()) } else { self.server.route(target).await }
    }

    pub async fn close(&self) {
        if self.silent.is_none() {
            self.server.close().await;
        }
    }

    pub async fn speakers(&self) -> Res<Vec<Speaker>> {
        if self.silent.is_some() { Ok(Vec::new()) } else { self.server.speakers().await }
    }

    /// Change the system volume and report the result.
    pub async fn volume(&self, key: VolumeKey) -> Res<Volume> {
        match &self.silent {
            Some(silence) => Ok(silence.volume(key)),
            None => self.server.volume(key).await,
        }
    }
}

pub fn float_bytes(samples: &[f32]) -> &[u8] {
    // SAFETY: every bit pattern of f32 is valid as bytes and the length matches.
    // All supported platforms are little endian, as the sound servers expect.
    unsafe { std::slice::from_raw_parts(samples.as_ptr().cast(), std::mem::size_of_val(samples)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_keeps_order_and_limits() {
        let feed = Feed::new(10);
        assert_eq!(feed.offer(&[1; 8]), Some(8));
        assert_eq!(feed.offer(&[2; 8]), Some(2));
        let mut out = Vec::new();
        assert!(!feed.take(9, &mut out));
        assert_eq!(out, [1, 1, 1, 1, 1, 1, 1, 1, 2]);
        feed.offer(&[3; 5]);
        feed.state.lock().ended = true;
        out.clear();
        assert!(feed.take(100, &mut out));
        assert_eq!(out, [2, 3, 3, 3, 3, 3]);
        feed.close();
        assert_eq!(feed.offer(&[4]), None);
    }

    #[test]
    fn volume_moves_in_fives() {
        for (level, muted, key, after) in [
            (0.52, false, VolumeKey::Up, (0.55, false)),
            (0.98, true, VolumeKey::Up, (1.0, false)),
            (1.2, false, VolumeKey::Up, (1.2, false)),
            (0.03, true, VolumeKey::Down, (0.0, true)),
            (0.5, false, VolumeKey::Mute, (0.5, true)),
            (0.5, true, VolumeKey::Mute, (0.5, false)),
            (0.5, false, VolumeKey::Unmute, (0.5, false)),
            (0.5, true, VolumeKey::To(33), (0.33, false)),
            (0.5, true, VolumeKey::To(0), (0.0, true)),
            (0.53, true, VolumeKey::Keep, (0.53, true)),
        ] {
            assert_eq!(step(level, muted, key), after, "{key:?}");
        }
    }

    #[test]
    fn position_runs_only_while_playing() {
        let mut p = Position::default();
        p.set(Duration::from_secs(5), false);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(p.now(), Duration::from_secs(5));
        p.run(true);
        std::thread::sleep(Duration::from_millis(5));
        assert!(p.now() > Duration::from_secs(5));
    }
}
