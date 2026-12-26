//! An output nobody hears. It takes the same time as a real one, or less.

use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::{Notify, watch};
use tokio::task::AbortHandle;

use super::{Feed, Spec, Volume, VolumeKey, step};
use crate::util::{Res, service};

const STEP: Duration = Duration::from_millis(10);

/// Stands in for the sound server.
pub struct Silence {
    /// How many times faster than real it plays.
    pub speed: f64,
    /// How loud it would be, and whether it is muted.
    volume: Mutex<(f64, bool)>,
}

impl Silence {
    pub fn new(speed: f64) -> Self {
        Self { speed, volume: Mutex::new((0.5, false)) }
    }

    pub fn volume(&self, key: VolumeKey) -> Volume {
        let mut volume = self.volume.lock();
        *volume = step(volume.0, volume.1, key);
        Volume { percent: (volume.0 * 100.0).round() as u32, muted: volume.1 }
    }
}

struct State {
    heard: Mutex<f64>,
    paused: Mutex<bool>,
    wake: Notify,
}

pub struct Stream {
    state: Arc<State>,
    done: watch::Receiver<bool>,
    task: AbortHandle,
}

impl Stream {
    pub fn open(spec: Spec, speed: f64, feed: Arc<Feed>) -> Self {
        let state = Arc::new(State { heard: Mutex::new(0.0), paused: Mutex::new(false), wake: Notify::new() });
        let (done_tx, done) = watch::channel(false);
        let rate = spec.bytes_per_second() as f64;
        let shared = state.clone();
        let task = tokio::spawn(async move {
            let mut scratch = Vec::new();
            loop {
                if *shared.paused.lock() {
                    shared.wake.notified().await;
                    continue;
                }
                let frame = spec.channels as usize * 4;
                let limit = (rate * speed * STEP.as_secs_f64()) as usize / frame * frame;
                scratch.clear();
                let finished = feed.take(limit.max(frame), &mut scratch);
                *shared.heard.lock() += scratch.len() as f64 / rate;
                if finished {
                    let _ = done_tx.send(true);
                    return;
                }
                tokio::time::sleep(STEP).await;
            }
        });
        Self { state, done, task: task.abort_handle() }
    }

    pub fn wake(&self) {}

    pub async fn pause(&self, paused: bool) -> Res<()> {
        *self.state.paused.lock() = paused;
        self.state.wake.notify_one();
        Ok(())
    }

    pub async fn heard(&self, _spec: Spec) -> Option<Duration> {
        Some(Duration::from_secs_f64(*self.state.heard.lock()))
    }

    pub async fn finished(&self) -> Res<()> {
        let mut done = self.done.clone();
        if done.wait_for(|d| *d).await.is_err() { service("播放已停止。") } else { Ok(()) }
    }

    pub fn stop(&self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Audio, Use};
    use super::*;

    #[tokio::test]
    async fn plays_at_the_given_speed() {
        let output = Audio::silent(100.0).open(Spec { rate: 24_000, channels: 1 }, "", Use::Speech).await.unwrap();
        assert!(output.write(&vec![0; 96_000 * 3]).await);
        output.finish();
        output.finished().await.unwrap();
        assert_eq!(output.heard().await.unwrap().as_secs_f64(), 3.0);
    }
}
