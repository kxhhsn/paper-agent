//! Speaks answers while they are still being synthesised.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use parking_lot::Mutex;
use reqwest::Response;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use super::{Ai, Loudness, raise, wav};
use crate::audio::convert::Converter;
use crate::audio::{Audio, Output, Spec, Use, float_bytes};
use crate::config::{Config, Role};
use crate::util::{Fail, Res, service};

/// The first sound may take long on a small computer; later gaps may not.
const FIRST: Duration = Duration::from_secs(60);
const NEXT: Duration = Duration::from_secs(30);
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// What services send that do not say what they send.
const PLAIN: Spec = Spec { rate: 24_000, channels: 1 };

fn incomplete() -> Fail {
    Fail::Service("语音合成数据不完整。".into())
}

/// Loudness of voiced sounds that speech is brought to, about that of music.
const TARGET: f32 = 0.2;
/// Quieter sound is a pause and says nothing about the loudness.
const PAUSE: f32 = 0.01;
const MOST: f32 = 8.0;

/// Brings the voices of different services to the same loudness, so that
/// nobody has to find the right volume for each of them.
#[derive(Clone, Copy, Debug)]
pub struct Level {
    /// Loudness of the louder parts so far; 0 before anything was heard.
    loudness: f32,
    gain: f32,
}

impl Default for Level {
    fn default() -> Self {
        Self { loudness: 0.0, gain: 1.0 }
    }
}

impl Level {
    fn apply(&mut self, samples: &mut [f32], volume: f32) {
        for block in samples.chunks_mut(480) {
            let loudness = (block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32).sqrt();
            if loudness > PAUSE {
                let first = self.loudness == 0.0;
                // Follow a louder voice at once and a quieter one slowly.
                self.loudness = loudness.max(self.loudness * 0.998);
                let wanted = (TARGET / self.loudness).clamp(0.25, MOST);
                // The beginning of a word is quieter than its middle.
                self.gain = if first { wanted.min(3.0) } else { self.gain + (wanted - self.gain) * 0.2 };
            }
            for sample in block {
                *sample = amplify(*sample, self.gain * volume);
            }
        }
    }
}

/// Raise quiet speech. Peaks are bent smoothly into the remaining headroom
/// instead of being cut off.
fn amplify(sample: f32, gain: f32) -> f32 {
    const THRESHOLD: f32 = 0.85;
    const HEADROOM: f32 = 0.98 - THRESHOLD;
    if gain == 1.0 {
        return sample;
    }
    let scaled = sample * gain;
    let size = scaled.abs();
    if size <= THRESHOLD {
        return scaled;
    }
    (THRESHOLD + HEADROOM * ((size - THRESHOLD) / HEADROOM).tanh()).copysign(scaled)
}

/// One spoken answer. Its sentences are synthesised one by one and played
/// without a gap. Dropping it stops the sound at once.
pub struct Speaking<'a> {
    ai: &'a Ai,
    audio: &'a Audio,
    config: &'a Config,
    speaker: String,
    output: Mutex<Option<Arc<Output>>>,
    /// Samples handed to the speaker so far, and when the first ones were.
    queued: AtomicU64,
    began: OnceLock<Instant>,
}

impl<'a> Speaking<'a> {
    pub fn new(ai: &'a Ai, audio: &'a Audio, config: &'a Config, speaker: &str) -> Self {
        let (output, queued) = (Mutex::new(None), AtomicU64::new(0));
        Self { ai, audio, config, speaker: speaker.to_string(), output, queued, began: OnceLock::new() }
    }

    /// When the first sound was ready.
    pub fn began(&self) -> Option<Instant> {
        self.began.get().copied()
    }

    fn output(&self) -> Option<Arc<Output>> {
        self.output.lock().clone()
    }

    /// Seconds of speech queued, and how many of them have been heard.
    pub async fn progress(&self) -> (f64, f64) {
        let Some(output) = self.output() else { return (0.0, 0.0) };
        let heard = output.heard().await.map_or(0.0, |d| d.as_secs_f64());
        (self.queued_seconds(), heard)
    }

    pub fn queued_seconds(&self) -> f64 {
        let Some(output) = self.output() else { return 0.0 };
        let spec = output.spec();
        self.queued.load(Ordering::Relaxed) as f64 / (spec.rate as f64 * spec.channels as f64)
    }

    /// Synthesise a sentence and queue its sound.
    pub async fn say(&self, text: &str) -> Res<()> {
        let source = self.ai.synthesise(self.config, text).await?;
        self.queue(source).await
    }

    /// Wait until everything has been heard.
    pub async fn finish(&self) -> Res<()> {
        let Some(output) = self.output() else { return service("语音内容为空。") };
        output.finish();
        output.finished().await
    }
}

impl Ai {
    async fn synthesise(&self, config: &Config, text: &str) -> Res<Pieces> {
        if text.trim().is_empty() {
            return service("语音内容为空。");
        }
        let online = matches!(config.audio_source(Role::Tts), "online" | "chat");
        let (request, events) = if online {
            let (base, key) = self.keys.credentials(config, Role::Tts)?;
            let model = &config.online_tts_model;
            let lower = model.to_lowercase();
            let events = lower.starts_with("mimo-") && lower.contains("tts");
            let (path, body) = if events {
                (
                    "/chat/completions",
                    json!({"model": model, "stream": true,
                    "messages": [{"role": "assistant", "content": text}],
                    "audio": {"format": "pcm16", "voice": config.online_voice}}),
                )
            } else {
                let mut body =
                    json!({"model": model, "input": text, "voice": config.online_voice, "response_format": "pcm"});
                if base.contains("api.siliconflow.") {
                    body["sample_rate"] = json!(24000);
                }
                ("/audio/speech", body)
            };
            let client = if base.starts_with("http://") { self.http.lan() } else { self.http.web() };
            (client.post(format!("{base}{path}")).bearer_auth(key).body(body.to_string()), events)
        } else {
            let body = json!({"model": config.audio_model, "input": text, "voice": "female-chinese", "response_format": "pcm"});
            (self.http.lan().post(format!("{}/v1/audio/speech", config.ollama_url)).body(body.to_string()), false)
        };
        let request = request.header("Content-Type", "application/json");
        let response = timeout(FIRST, request.send())
            .await
            .map_err(|_| Fail::Service("语音合成或播放超时。".into()))?
            .map_err(|_| Fail::Service("语音合成或播放连接失败。".into()))?;
        if response.status() != 200 {
            return service("语音合成服务返回错误。");
        }
        let kind = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
        let kind = kind.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if events && kind != "text/event-stream" {
            return service("小米语音合成没有返回音频事件流。");
        }
        let plain = ["audio/pcm", "application/octet-stream", "audio/l16", "audio/wav", "audio/x-wav", "audio/wave"];
        if !events && !plain.contains(&kind.as_str()) {
            return service("语音合成没有返回 PCM 音频。");
        }
        Ok(Pieces { response, events: events.then(Default::default), received: 0, first: true })
    }
}

/// How well the chosen voice and the chosen recognition do.
#[derive(Debug, Serialize)]
pub struct Trial {
    /// Milliseconds until the voice begins, and until its words are known.
    pub voice_ms: u64,
    pub words_ms: u64,
    /// What was understood.
    pub words: String,
}

/// As long as an ordinary request.
pub const TRIAL: &str = "今天天气怎么样？再放一首轻松的歌。";

impl Ai {
    /// Let the recognition listen to the voice, without any sound.
    pub async fn try_voice(&self, config: &Config) -> Res<Trial> {
        let started = Instant::now();
        let mut source = self.synthesise(config, TRIAL).await?;
        let mut voice_ms = 0;
        let mut data = Vec::new();
        while let Some(piece) = source.next().await? {
            if data.is_empty() {
                voice_ms = started.elapsed().as_millis() as u64;
            }
            data.extend(piece);
        }
        let (spec, skip) = match wav_header(&data) {
            Header::Plain => (PLAIN, 0),
            Header::Wav(spec, skip) => (spec, skip),
            Header::Incomplete | Header::Unsupported => return service("语音合成返回了无法播放的音频格式。"),
        };
        let samples: Vec<f32> =
            data[skip..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
        // As if it had come from a remote.
        let mut recording = vec![0.0; samples.len() / spec.channels as usize * 16_000 / spec.rate as usize];
        let mut converter = Converter::new(spec, 16_000);
        converter.push(&samples);
        converter.pull(&mut recording, 1);
        let pcm: Vec<u8> =
            recording.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
        let loudness = Loudness::of(&pcm);
        let started = Instant::now();
        let words = self.transcribe(config, &Arc::new(wav(&raise(pcm, loudness))), 30).await?;
        Ok(Trial { voice_ms, words_ms: started.elapsed().as_millis() as u64, words })
    }
}

/// Sound data as it arrives, unwrapped from its transport.
struct Pieces {
    response: Response,
    events: Option<EventState>,
    received: usize,
    first: bool,
}

#[derive(Default)]
struct EventState {
    buffer: Vec<u8>,
    done: bool,
}

impl Pieces {
    async fn next(&mut self) -> Res<Option<Vec<u8>>> {
        let limit = if self.events.is_some() { MAX_BYTES * 2 } else { MAX_BYTES };
        loop {
            if let Some(state) = &mut self.events
                && let Some(sound) = state.take()?
            {
                return Ok(Some(sound));
            }
            let patience = if self.first { FIRST } else { NEXT };
            let chunk = timeout(patience, self.response.chunk())
                .await
                .map_err(|_| Fail::Service("语音合成或播放超时。".into()))?
                .map_err(|_| incomplete())?;
            let Some(chunk) = chunk else {
                return match &self.events {
                    Some(state) if !state.done || !state.buffer.trim_ascii().is_empty() => {
                        service("小米语音合成数据不完整。")
                    }
                    _ => Ok(None),
                };
            };
            self.first = false;
            self.received += chunk.len();
            if self.received > limit {
                return service("合成音频太长。");
            }
            match &mut self.events {
                Some(state) => state.buffer.extend_from_slice(&chunk),
                None => return Ok(Some(chunk.to_vec())),
            }
        }
    }
}

impl EventState {
    /// Sound of the next event that carries any.
    fn take(&mut self) -> Res<Option<Vec<u8>>> {
        let invalid = || Fail::Service("小米语音合成响应格式无效。".into());
        while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            // Every event of this service fits on one data line.
            let Some(data) = line.trim_ascii().strip_prefix(b"data:") else { continue };
            let data = data.trim_ascii();
            if data == b"[DONE]" {
                self.done = true;
                continue;
            }
            let event: Value = serde_json::from_slice(data).map_err(|_| invalid())?;
            if event.get("error").is_some_and(|e| !e.is_null()) {
                return service("小米语音合成失败，请检查模型和音色。");
            }
            let choices = event["choices"].as_array().ok_or_else(invalid)?;
            let Some(choice) = choices.first() else { continue };
            match choice["finish_reason"].as_str() {
                None => {}
                Some("stop") => self.done = true,
                Some(_) => return service("小米语音合成提前结束。"),
            }
            if let Some(encoded) = choice["delta"]["audio"]["data"].as_str().filter(|d| !d.is_empty()) {
                return base64::engine::general_purpose::STANDARD.decode(encoded).map(Some).map_err(|_| invalid());
            }
        }
        Ok(None)
    }
}

impl Speaking<'_> {
    async fn queue(&self, mut source: Pieces) -> Res<()> {
        let volume = self.config.voice_volume as f32 / 100.0;
        // What was learned about this voice before is a good start.
        let voice = match self.config.audio_source(Role::Tts) {
            "local" => self.config.audio_model.clone(),
            _ => format!("{} {}", self.config.online_tts_model, self.config.online_voice),
        };
        let mut level = self.ai.levels.lock().get(&voice).copied().unwrap_or_default();
        let mut head: Vec<u8> = Vec::new();
        let mut rest: Vec<u8> = Vec::new();
        let mut opened: Option<Arc<Output>> = None;
        let mut samples: Vec<f32> = Vec::new();
        let mut total = 0;
        while let Some(piece) = source.next().await? {
            rest.extend_from_slice(&piece);
            if opened.is_none() {
                // Some services answer with a WAV file although PCM was asked for.
                head.append(&mut rest);
                let (spec, skip) = match wav_header(&head) {
                    Header::Plain => (PLAIN, 0),
                    Header::Wav(spec, skip) => (spec, skip),
                    Header::Incomplete => continue,
                    Header::Unsupported => return service("语音合成返回了无法播放的音频格式。"),
                };
                rest = head.split_off(skip);
                let output = match self.output() {
                    Some(output) if output.spec() == spec => output,
                    Some(_) => return service("语音合成的音频格式前后不一致。"),
                    None => {
                        let output = Arc::new(self.audio.open(spec, &self.speaker, Use::Speech).await?);
                        *self.output.lock() = Some(output.clone());
                        output
                    }
                };
                opened = Some(output);
            }
            let whole = rest.len() / 2 * 2;
            samples.clear();
            samples.extend(rest.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0));
            level.apply(&mut samples, volume);
            rest.drain(..whole);
            total += samples.len();
            if !opened.as_ref().expect("opened above").write(float_bytes(&samples)).await {
                return service("音箱播放失败。");
            }
            self.began.get_or_init(Instant::now);
            self.queued.fetch_add(samples.len() as u64, Ordering::Relaxed);
        }
        self.ai.levels.lock().insert(voice, level);
        if total == 0 { service("语音合成返回空的或不完整的音频。") } else { Ok(()) }
    }
}

enum Header {
    /// Raw samples without a header.
    Plain,
    Wav(Spec, usize),
    Incomplete,
    Unsupported,
}

fn wav_header(data: &[u8]) -> Header {
    if data.len() < 4 {
        return Header::Incomplete;
    }
    if &data[..4] != b"RIFF" {
        return Header::Plain;
    }
    let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let half = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let mut at = 12;
    let mut spec = None;
    loop {
        let (Some(name), Some(size)) = (data.get(at..at + 4), word(at + 4)) else {
            return if data.len() > 4096 { Header::Unsupported } else { Header::Incomplete };
        };
        match name {
            b"fmt " => {
                let (Some(kind), Some(channels), Some(rate), Some(bits)) =
                    (half(at + 8), half(at + 10), word(at + 12), half(at + 22))
                else {
                    return Header::Incomplete;
                };
                if !matches!(kind, 1 | 0xfffe)
                    || bits != 16
                    || !(1..=2).contains(&channels)
                    || !(8000..=192_000).contains(&rate)
                {
                    return Header::Unsupported;
                }
                spec = Some(Spec { rate, channels: channels as u8 });
            }
            b"data" => return spec.map_or(Header::Unsupported, |spec| Header::Wav(spec, at + 8)),
            _ => {}
        }
        at += 8 + (size as usize).min(1 << 20).next_multiple_of(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loud_speech_never_clips() {
        assert_eq!(amplify(0.1, 2.5), 0.25);
        assert_eq!(amplify(0.7, 1.0), 0.7);
        for s in [0.5, 0.9, 1.0, -1.0] {
            let v = amplify(s, 3.0);
            assert!(v.abs() > 0.85 && v.abs() <= 0.98 && v.signum() == s.signum());
        }
        assert_eq!(amplify(0.5, 0.0), 0.0);
    }

    #[test]
    fn voices_become_equally_loud() {
        let tone = |size: f32| -> Vec<f32> {
            (0..24_000).map(|i| (i as f32 * 0.06).sin() * size * if i % 8000 < 6000 { 1.0 } else { 0.0 }).collect()
        };
        let loudness = |s: &[f32]| (s.iter().map(|s| s * s).sum::<f32>() / s.len() as f32).sqrt();
        for size in [0.04, 0.1, 0.4, 0.95] {
            let mut level = Level::default();
            let mut samples = tone(size);
            level.apply(&mut samples, 1.0);
            let after = loudness(&samples[16_000..22_000]);
            assert!((0.14..0.24).contains(&after), "{size}: {after}");
            // The next answer starts with what was learned.
            let mut samples = tone(size);
            level.apply(&mut samples, 0.5);
            let after = loudness(&samples[..6000]);
            assert!((0.07..0.12).contains(&after), "{size}: {after}");
        }
        let mut silence = vec![0.001; 4800];
        Level::default().apply(&mut silence, 1.0);
        assert!(silence.iter().all(|s| *s == 0.001), "noise in a pause is not raised");
    }

    #[test]
    fn mimo_events() {
        let mut state = EventState::default();
        let event = |v: Value| format!("data: {v}\n\n").into_bytes();
        let sound = base64::engine::general_purpose::STANDARD.encode([1, 2, 3, 4]);
        let mut raw = event(json!({"choices": []}));
        raw.extend(event(json!({"choices": [{"delta": {"audio": {"data": sound}}}]})));
        raw.extend(event(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})));
        raw.extend(b"data: [DONE]\n\n");
        // Deliver byte by byte: events may be cut anywhere.
        let mut got = Vec::new();
        for byte in raw {
            state.buffer.push(byte);
            got.extend(state.take().unwrap());
        }
        assert!(state.done && got == vec![vec![1, 2, 3, 4]]);
        for bad in
            [json!({"error": {"code": 1}}), json!({"choices": [{"finish_reason": "length"}]}), json!({"choices": 5})]
        {
            let mut state = EventState { buffer: event(bad.clone()), done: false };
            assert!(state.take().is_err(), "{bad}");
        }
    }

    #[test]
    fn wav_answers_are_understood() {
        let file = super::super::wav(&[0; 8]);
        assert!(matches!(wav_header(&file), Header::Wav(Spec { rate: 16000, channels: 1 }, 44)));
        assert!(matches!(wav_header(&file[..20]), Header::Incomplete));
        assert!(matches!(wav_header(&[0, 0, 1, 0, 2]), Header::Plain));
        let mut float = file.clone();
        float[20] = 3;
        assert!(matches!(wav_header(&float), Header::Unsupported));
    }
}
