//! Sound output on Windows and macOS.
//!
//! Every stream lives on a thread of its own, because the system's stream
//! objects may not be moved between threads.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use log::{debug, warn};
use tokio::sync::{oneshot, watch};

use super::convert::Converter;
use super::{Feed, Speaker, Spec, Use, VolumeKey};
use crate::render::scene::Volume;
use crate::util::{Fail, Res};

#[derive(Default)]
pub struct Server;

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Playing,
    Drained,
    Failed,
}

#[derive(Default)]
struct Shared {
    /// Input frames that reached the sound card.
    frames: AtomicU64,
    /// Time from there to the listener, in microseconds.
    delay: AtomicU64,
    paused: AtomicBool,
}

pub struct Stream {
    shared: Arc<Shared>,
    done: watch::Receiver<End>,
    /// Dropping this ends the thread and with it the stream.
    keep: parking_lot::Mutex<Option<mpsc::Sender<()>>>,
}

fn find(name: &str) -> Option<cpal::Device> {
    let host = cpal::default_host();
    if name.is_empty() {
        return host.default_output_device();
    }
    host.output_devices().ok()?.find(|d| d.description().is_ok_and(|about| about.name() == name))
}

fn play(
    spec: Spec, target: &str, feed: Arc<Feed>, shared: Arc<Shared>, done: watch::Sender<End>,
) -> Result<cpal::Stream, String> {
    let device = find(target).ok_or("no such device")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?.config();
    let (rate, channels) = (config.sample_rate, config.channels as usize);
    let mut converter = Converter::new(spec, rate);
    let frame = spec.channels as usize * 4;
    let mut bytes: Vec<u8> = Vec::new();
    let mut samples: Vec<f32> = Vec::new();
    let mut quiet = None;
    let done = Arc::new(done);
    let failed = done.clone();
    let fill = move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
        if shared.paused.load(Ordering::Relaxed) || quiet == Some(0) {
            return out.fill(0.0);
        }
        let stamp = info.timestamp();
        let delay = stamp.playback.saturating_duration_since(stamp.callback);
        shared.delay.store(delay.as_micros() as u64, Ordering::Relaxed);
        let frames = out.len() / channels;
        bytes.clear();
        let finished = feed.take(converter.wanted(frames) * frame, &mut bytes);
        samples.clear();
        samples.extend(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
        converter.push(&samples);
        let used = converter.pull(out, channels);
        shared.frames.fetch_add(used as u64, Ordering::Relaxed);
        if finished {
            // Wait until the last samples have left the card.
            let left = quiet.unwrap_or_else(|| (delay.as_secs_f64() * rate as f64) as usize + rate as usize / 20);
            quiet = Some(left.saturating_sub(frames));
            if quiet == Some(0) {
                let _ = done.send(End::Drained);
            }
        }
    };
    let stream = device
        .build_output_stream(
            config,
            fill,
            move |e| {
                debug!("sound card: {e}");
                let _ = failed.send(End::Failed);
            },
            Some(Duration::from_secs(5)),
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

impl Server {
    pub async fn open(&self, spec: Spec, target: &str, _: Use, feed: Arc<Feed>) -> Res<Stream> {
        let shared = Arc::new(Shared::default());
        let (end, done) = watch::channel(End::Playing);
        let (keep, wait) = mpsc::channel::<()>();
        let (opened, result) = oneshot::channel();
        let (target, parts) = (target.to_string(), shared.clone());
        std::thread::Builder::new()
            .name("sound".into())
            .spawn(move || match play(spec, &target, feed.clone(), parts, end) {
                Ok(stream) => {
                    let _ = opened.send(Ok(()));
                    let _ = wait.recv();
                    drop(stream);
                    feed.close();
                }
                Err(e) => drop(opened.send(Err(e))),
            })
            .map_err(|_| unavailable())?;
        match result.await {
            Ok(Ok(())) => Ok(Stream { shared, done, keep: parking_lot::Mutex::new(Some(keep)) }),
            Ok(Err(e)) => {
                warn!("音箱无法打开：{e}");
                Err(unavailable())
            }
            Err(_) => Err(unavailable()),
        }
    }

    pub async fn speakers(&self) -> Res<Vec<Speaker>> {
        let list = || {
            let host = cpal::default_host();
            let name = |d: &cpal::Device| d.description().ok().map(|about| about.name().to_string());
            let default = host.default_output_device().as_ref().and_then(name);
            let devices = host.output_devices().map_err(|_| unavailable())?;
            Ok(devices
                .filter_map(|d| name(&d))
                .map(|name| Speaker { default: Some(&name) == default.as_ref(), description: name.clone(), name })
                .collect())
        };
        tokio::task::spawn_blocking(list).await.unwrap_or_else(|_| Err(unavailable()))
    }

    pub async fn volume(&self, key: VolumeKey) -> Res<Volume> {
        let fail = || Fail::Service("无法调整系统音量。".into());
        tokio::task::spawn_blocking(move || system::volume(key)).await.ok().flatten().ok_or_else(fail)
    }
}

fn unavailable() -> Fail {
    Fail::Service("音箱暂时无法使用，请检查系统的声音输出。".into())
}

impl Stream {
    pub fn wake(&self) {}

    pub async fn pause(&self, paused: bool) -> Res<()> {
        self.shared.paused.store(paused, Ordering::Relaxed);
        Ok(())
    }

    pub async fn heard(&self, spec: Spec) -> Option<Duration> {
        let played = Duration::from_secs_f64(self.shared.frames.load(Ordering::Relaxed) as f64 / spec.rate as f64);
        Some(played.saturating_sub(Duration::from_micros(self.shared.delay.load(Ordering::Relaxed))))
    }

    pub async fn finished(&self) -> Res<()> {
        let mut done = self.done.clone();
        match done.wait_for(|end| *end != End::Playing).await.map(|end| *end) {
            Ok(End::Drained) => Ok(()),
            _ => Err(Fail::Service("音箱播放失败。".into())),
        }
    }

    pub fn stop(&self) {
        self.keep.lock().take();
    }
}

/// Five per cent steps on whole multiples of five.
fn step(level: f64, muted: bool, key: VolumeKey) -> (f64, bool) {
    let round = |v: f64| (v * 20.0).round() / 20.0;
    match key {
        VolumeKey::Up => (round(level + 0.05).min(1.0), muted),
        VolumeKey::Down => (round(level - 0.05).max(0.0), muted),
        VolumeKey::Mute => (level, !muted),
    }
}

#[cfg(windows)]
mod system {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

    use super::*;

    pub fn volume(key: VolumeKey) -> Option<Volume> {
        // SAFETY: ordinary COM calls. The thread is initialised first, and a
        // second initialisation of the same kind is harmless.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = list.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let control: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            let level = control.GetMasterVolumeLevelScalar().ok()? as f64;
            let (level, muted) = step(level, control.GetMute().ok()?.as_bool(), key);
            if key == VolumeKey::Mute {
                control.SetMute(muted, std::ptr::null()).ok()?;
            } else {
                control.SetMasterVolumeLevelScalar(level as f32, std::ptr::null()).ok()?;
            }
            Some(Volume { percent: (level * 100.0).round() as u32, muted })
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::process::Command;

    use super::*;

    fn ask(script: &str) -> Option<String> {
        let output = Command::new("osascript").args(["-e", script]).output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub fn volume(key: VolumeKey) -> Option<Volume> {
        let now = ask(
            "set v to get volume settings\nreturn (output volume of v as text) & \",\" & (output muted of v as text)",
        )?;
        let (level, muted) = now.split_once(',')?;
        // Some outputs, for example HDMI, have no volume of their own.
        let (level, muted) = step(level.trim().parse::<f64>().ok()? / 100.0, muted.trim() == "true", key);
        let percent = (level * 100.0).round() as u32;
        if key == VolumeKey::Mute {
            ask(&format!("set volume output muted {muted}"))?;
        } else {
            ask(&format!("set volume output volume {percent}"))?;
        }
        Some(Volume { percent, muted })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_moves_in_fives() {
        assert_eq!(step(0.52, false, VolumeKey::Up), (0.55, false));
        assert_eq!(step(0.98, true, VolumeKey::Up), (1.0, true));
        assert_eq!(step(0.03, false, VolumeKey::Down), (0.0, false));
        assert_eq!(step(0.5, false, VolumeKey::Mute), (0.5, true));
    }
}
