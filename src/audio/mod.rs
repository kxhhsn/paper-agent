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

use crate::render::scene::Volume;
use crate::util::Res;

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
    Mute,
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
    fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self { state: Mutex::default(), capacity, room: Condvar::new(), room_async: Notify::new() })
    }

    /// Take up to `limit` bytes. The flag tells whether this was the end.
    fn take(&self, limit: usize, out: &mut Vec<u8>) -> bool {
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

    fn close(&self) {
        self.state.lock().closed = true;
        self.room.notify_all();
        self.room_async.notify_one();
    }

    /// Append what fits; `None` once the output has been stopped.
    fn offer(&self, data: &[u8]) -> Option<usize> {
        let mut state = self.state.lock();
        if state.closed {
            return None;
        }
        let count = data.len().min(self.capacity.saturating_sub(state.data.len()));
        state.data.extend(&data[..count]);
        Some(count)
    }
}

enum Stream {
    Speaker(backend::Stream),
    Silent(silent::Stream),
}

/// Forward a call to whichever stream this is.
macro_rules! stream {
    ($self:expr, $stream:ident => $call:expr) => {
        match &$self.stream {
            Stream::Speaker($stream) => $call,
            Stream::Silent($stream) => $call,
        }
    };
}

pub struct Output {
    feed: Arc<Feed>,
    spec: Spec,
    stream: Stream,
}

impl Output {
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
        self.feed.state.lock().ended = true;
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
    /// Swallow all sound at this multiple of its real speed.
    silent: Option<f64>,
}

impl Audio {
    /// For tests and machines without a sound system.
    pub fn silent(speed: f64) -> Self {
        Self { silent: Some(speed), ..Default::default() }
    }

    /// Open a stream. `target` names a speaker, empty for the system default.
    pub async fn open(&self, spec: Spec, target: &str, purpose: Use) -> Res<Output> {
        // Music keeps two seconds in reserve; speech should start at once but
        // may arrive much faster than it is spoken.
        let seconds = if purpose == Use::Music { 2 } else { 4 };
        let feed = Feed::new((spec.bytes_per_second() * seconds) as usize);
        let stream = match self.silent {
            Some(speed) => Stream::Silent(silent::Stream::open(spec, speed, feed.clone())),
            None => Stream::Speaker(self.server.open(spec, target, purpose, feed.clone()).await?),
        };
        Ok(Output { feed, spec, stream })
    }

    pub async fn speakers(&self) -> Res<Vec<Speaker>> {
        if self.silent.is_some() { Ok(Vec::new()) } else { self.server.speakers().await }
    }

    /// Change the system volume and report the result.
    pub async fn volume(&self, key: VolumeKey) -> Res<Volume> {
        if self.silent.is_some() {
            return Ok(Volume { percent: 50, muted: key == VolumeKey::Mute });
        }
        self.server.volume(key).await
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
