//! Decoding of files and network streams on a thread of their own.
//!
//! Common formats are decoded in-process. Rare ones (WMA, APE and other
//! codecs) use an installed `ffmpeg`, if there is one.

use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use bytes::Bytes;
use log::debug;
use parking_lot::Mutex;
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Limit;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::{MetadataOptions, StandardTag, StandardVisualKey};
use symphonia::core::units::{Time, TimeBase};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use super::{Audio, Output, Place, Position, Spec, Use, float_bytes};
use crate::util::{Fail, Res};

pub enum Source {
    File(PathBuf),
    Stream(NetworkSource),
}

/// A download in progress, readable like a file that cannot be rewound.
pub struct NetworkSource {
    pub chunks: mpsc::Receiver<io::Result<Bytes>>,
    pub current: Bytes,
    pub length: Option<u64>,
    /// Content type, a hint for the container format.
    pub mime: String,
}

// The receiver is only ever used through `&mut self`.
unsafe impl Sync for NetworkSource {}

impl Read for NetworkSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.current.is_empty() {
            match self.chunks.blocking_recv() {
                Some(chunk) => self.current = chunk?,
                None => return Ok(0),
            }
        }
        let count = out.len().min(self.current.len());
        out[..count].copy_from_slice(&self.current.split_to(count));
        Ok(count)
    }
}

impl Seek for NetworkSource {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl MediaSource for NetworkSource {
    fn is_seekable(&self) -> bool {
        false
    }
    fn byte_len(&self) -> Option<u64> {
        self.length
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// Played to the last sample.
    Finished,
    Failed(String),
}

/// One item being played.
pub struct Playback {
    output: Arc<Output>,
    place: Place,
    ended: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    pub seconds: f64,
    /// Where in the song it began.
    from: f64,
    position: Mutex<Position>,
}

trait Decode {
    /// Append samples; false at the end.
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool, String>;
    fn spec(&self) -> Spec;
    fn seconds(&self) -> f64;
}

impl Playback {
    /// Open and start `source` at a second of it. The receiver reports when
    /// it ends by itself.
    pub async fn start(
        audio: &Audio, source: Source, from: f64, place: &Place, paused: bool,
    ) -> Res<(Self, oneshot::Receiver<End>)> {
        place.check()?;
        let live = matches!(source, Source::Stream(_));
        let cancel = Arc::new(AtomicBool::new(false));
        let (opened, wait_opened) = oneshot::channel::<Result<(Spec, f64), String>>();
        let (give_output, take_output) = std::sync::mpsc::channel::<Arc<Output>>();
        let (end, on_end) = oneshot::channel();
        let runtime = tokio::runtime::Handle::current();
        let stop = cancel.clone();
        let ended = Arc::new(AtomicBool::new(false));
        let over = ended.clone();
        std::thread::Builder::new()
            .name("decoder".into())
            .spawn(move || {
                let mut first = Vec::new();
                let mut decoder = match open(source, from, &mut first) {
                    Ok(decoder) => decoder,
                    Err(e) => return drop(opened.send(Err(e))),
                };
                let info = (decoder.spec(), decoder.seconds());
                if opened.send(Ok(info)).is_err() {
                    return;
                }
                let Ok(output) = take_output.recv() else { return };
                // A damaged file must never leave a silent player behind.
                let work = AssertUnwindSafe(|| decode(&mut *decoder, first, &output, &stop));
                let result = catch_unwind(work).unwrap_or_else(|_| Err("这个音乐文件无法解码。".into()));
                let end_state = match result {
                    // Nobody stopped it, so the device did.
                    Ok(done) if done || !stop.load(Ordering::Relaxed) => {
                        runtime.block_on(output.finished()).map_err(|e| e.to_string())
                    }
                    Ok(_) => return,
                    Err(e) => Err(e),
                };
                over.store(true, Ordering::Relaxed);
                let _ = end.send(end_state.map_or_else(End::Failed, |_| End::Finished));
            })
            .map_err(|_| Fail::Platform("音乐播放器启动失败。".into()))?;
        let patience = Duration::from_secs(if live { 10 } else { 20 });
        let waiting = Cancel(cancel.clone());
        let (spec, seconds) = match timeout(patience, wait_opened).await {
            Ok(Ok(Ok(info))) => info,
            Ok(Ok(Err(e))) => return Err(Fail::Platform(e)),
            _ => return Err(Fail::Platform("等待音频超时。".into())),
        };
        let output = Arc::new(audio.open_at(spec, place, Use::Music).await?);
        if paused {
            output.pause(true).await?;
        }
        let _ = give_output.send(output.clone());
        std::mem::forget(waiting);
        let mut position = Position::default();
        position.run(!paused);
        let position = Mutex::new(position);
        Ok((Self { output, place: place.clone(), ended, cancel, seconds, from, position }, on_end))
    }

    pub async fn pause(&self, paused: bool) -> Res<()> {
        self.output.pause(paused).await?;
        self.refresh(!paused).await;
        Ok(())
    }

    /// Whether it can go on at this place.
    pub fn is_at(&self, place: &Place) -> bool {
        self.place.is(place) && !self.ended.load(Ordering::Relaxed)
    }

    /// Synchronise the position with the sound server.
    pub async fn refresh(&self, running: bool) {
        if let Some(heard) = self.output.heard().await {
            self.position.lock().set(heard, running);
        } else {
            self.position.lock().run(running);
        }
    }

    pub fn position(&self) -> f64 {
        let now = self.from + self.position.lock().now().as_secs_f64();
        if self.seconds > 0.0 { now.min(self.seconds) } else { now }
    }
}

impl Playback {
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.output.stop();
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Stops the decoder thread when start-up is abandoned.
struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Feed the output. Ok(true) means everything was queued, Ok(false) stopped.
fn decode(decoder: &mut dyn Decode, first: Vec<f32>, output: &Output, stop: &AtomicBool) -> Result<bool, String> {
    if !output.write_blocking(float_bytes(&first)) {
        return Ok(false);
    }
    drop(first);
    let mut samples = Vec::with_capacity(16 * 1024);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        samples.clear();
        let more = decoder.next(&mut samples)?;
        if !output.write_blocking(float_bytes(&samples)) {
            return Ok(false);
        }
        if !more {
            output.finish();
            return Ok(true);
        }
    }
}

/// Open a decoder and produce its first samples, which settle the format.
fn open(source: Source, from: f64, first: &mut Vec<f32>) -> Result<Box<dyn Decode>, String> {
    let mut hint = Hint::new();
    let (path, media): (Option<PathBuf>, Box<dyn MediaSource>) = match source {
        Source::File(path) => {
            let file = std::fs::File::open(&path).map_err(|_| "无法打开这个音乐文件。".to_string())?;
            if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
                hint.with_extension(extension);
            }
            (Some(path), Box::new(file))
        }
        Source::Stream(stream) => {
            hint.mime_type(&stream.mime);
            (None, Box::new(stream))
        }
    };
    let native = Native::open(media, &hint, path.is_none()).and_then(|mut decoder| {
        if from > 0.0 {
            decoder.skip(from);
        }
        // Some formats only reveal their real sample rate in the first frames.
        while first.is_empty() && decoder.next(first)? {}
        if first.is_empty() { Err("empty".into()) } else { Ok(decoder) }
    });
    match (native, path) {
        (Ok(decoder), _) => Ok(Box::new(decoder)),
        (Err(reason), Some(path)) => {
            debug!("built-in decoder: {reason}");
            let mut external = External::open(&path, from)?;
            first.clear();
            while first.is_empty() && external.next(first)? {}
            if first.is_empty() {
                return Err("无法解码这个音乐文件。".into());
            }
            Ok(Box::new(external))
        }
        (Err(reason), None) => {
            debug!("network stream: {reason}");
            Err("公开音源未能开始播放。".into())
        }
    }
}

static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    codecs
});

struct Native {
    format: Box<dyn FormatReader>,
    codec: Box<dyn AudioDecoder>,
    track: u32,
    base: Option<TimeBase>,
    spec: Spec,
    seconds: f64,
    live: bool,
    raw: Vec<f32>,
    /// Frames that are decoded but not heard.
    unheard: usize,
}

impl Native {
    fn open(media: Box<dyn MediaSource>, hint: &Hint, live: bool) -> Result<Self, String> {
        let stream = MediaSourceStream::new(media, Default::default());
        let format = symphonia::default::get_probe()
            .probe(hint, stream, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| e.to_string())?;
        let track = format.default_track(TrackType::Audio).ok_or("no audio track")?;
        let params = audio_params(track)?;
        let codec = make_codec(params)?;
        let spec = Spec {
            rate: params.sample_rate.unwrap_or(44100),
            channels: params.channels.as_ref().map_or(2, |c| c.count()).clamp(1, 2) as u8,
        };
        let seconds = track_seconds(track, spec.rate);
        let (track, base) = (track.id, track.time_base);
        Ok(Self { format, codec, track, base, spec, seconds, live, raw: Vec::new(), unheard: 0 })
    }

    /// Begin later in the song. A download is read up to there, because it
    /// cannot be entered in the middle.
    fn skip(&mut self, seconds: f64) {
        let to = Time::try_from_secs_f64(seconds).map(|time| SeekTo::Time { time, track_id: Some(self.track) });
        let entered = to.filter(|_| !self.live).and_then(|to| self.format.seek(SeekMode::Accurate, to).ok());
        let rest = match entered {
            Some(place) => {
                self.codec.reset();
                // The packet that holds this moment begins a little earlier.
                let time = |at| self.base.and_then(|base| base.calc_time(at)).map(|time| time.as_secs_f64());
                time(place.required_ts).zip(time(place.actual_ts)).map_or(0.0, |(wanted, begin)| wanted - begin)
            }
            None => seconds,
        };
        self.unheard = (rest.max(0.0) * self.spec.rate as f64) as usize;
    }

    /// Fold more than two channels into stereo and note the actual format.
    fn emit(&mut self, rate: u32, channels: usize, out: &mut Vec<f32>) {
        if channels == 0 || self.raw.is_empty() {
            return;
        }
        self.spec = Spec { rate, channels: channels.min(2) as u8 };
        if channels <= 2 {
            out.extend_from_slice(&self.raw);
            return;
        }
        for frame in self.raw.chunks_exact(channels) {
            // The usual order is left, right, centre, bass, then surrounds.
            let center = frame[2] * 0.707;
            let (mut left, mut right) = (frame[0] + center, frame[1] + center);
            for (i, sample) in frame.iter().enumerate().skip(4) {
                if i % 2 == 0 { left += sample * 0.707 } else { right += sample * 0.707 }
            }
            out.extend([left * 0.5, right * 0.5]);
        }
    }
}

fn audio_params(track: &Track) -> Result<&AudioCodecParameters, String> {
    Ok(track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("no codec parameters")?)
}

fn make_codec(params: &AudioCodecParameters) -> Result<Box<dyn AudioDecoder>, String> {
    CODECS.make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(|e| e.to_string())
}

fn track_seconds(track: &Track, rate: u32) -> f64 {
    let by_time = track
        .duration
        .zip(track.time_base)
        .and_then(|(duration, base)| base.calc_duration(duration))
        .map(|time| time.as_secs_f64());
    by_time.or_else(|| track.num_frames.map(|n| n as f64 / rate as f64)).unwrap_or(0.0).max(0.0)
}

impl Decode for Native {
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool, String> {
        let packet = match self.format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => return Ok(false),
            Err(Error::ResetRequired) => {
                // A radio station started a new Ogg stream.
                let track = self.format.default_track(TrackType::Audio).ok_or("no audio track")?;
                self.track = track.id;
                self.codec = make_codec(audio_params(track)?)?;
                return Ok(true);
            }
            Err(Error::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof && !self.live => return Ok(false),
            Err(e) => {
                debug!("reading audio: {e}");
                return Err(if self.live {
                    "在线音频连接已中断。"
                } else {
                    "音乐文件不完整或已损坏。"
                }
                .into());
            }
        };
        if packet.track_id != self.track {
            return Ok(true);
        }
        self.raw.clear();
        let (rate, channels) = match self.codec.decode(&packet) {
            Ok(buffer) => {
                let channels = buffer.spec().channels().count();
                buffer.copy_to_vec_interleaved(&mut self.raw);
                let rate = buffer.spec().rate();
                // Every decoder drops the padding of the encoder but this one.
                if self.codec.codec_params().codec == CODEC_ID_OPUS {
                    let end = self.raw.len().saturating_sub(packet.trim_end.get() as usize * channels);
                    self.raw.truncate(end);
                    self.raw.drain(..(packet.trim_start.get() as usize * channels).min(end));
                }
                (rate, channels)
            }
            // Skip damaged frames; players are expected to carry on.
            Err(Error::DecodeError(_) | Error::IoError(_)) => return Ok(true),
            Err(e) => return Err(e.to_string()),
        };
        if self.unheard > 0 && channels > 0 {
            let frames = self.unheard.min(self.raw.len() / channels);
            self.raw.drain(..frames * channels);
            self.unheard -= frames;
        }
        self.emit(rate, channels, out);
        Ok(true)
    }

    fn spec(&self) -> Spec {
        self.spec
    }
    fn seconds(&self) -> f64 {
        self.seconds
    }
}

/// `ffmpeg` as a decoder of last resort.
struct External {
    process: Child,
    output: ChildStdout,
    seconds: Arc<Mutex<f64>>,
    rest: Vec<u8>,
}

impl External {
    fn open(path: &Path, from: f64) -> Result<Self, String> {
        let mut command = Command::new("ffmpeg");
        command
            .args(["-nostdin", "-hide_banner", "-v", "info", "-ss", &format!("{from:.3}"), "-i"])
            .arg(path)
            .args(["-vn", "-f", "f32le", "-ac", "2", "-ar", "48000", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut process = command.spawn().map_err(|_| "这种音乐格式需要安装 ffmpeg 才能播放。".to_string())?;
        let output = process.stdout.take().ok_or("no output")?;
        let messages = process.stderr.take().ok_or("no output")?;
        let seconds = Arc::new(Mutex::new(0.0));
        let found = seconds.clone();
        std::thread::spawn(move || {
            for line in io::BufRead::lines(io::BufReader::new(messages)).map_while(Result::ok) {
                if let Some(rest) = line.trim().strip_prefix("Duration: ")
                    && let Some(value) = parse_clock(rest.split(',').next().unwrap_or(""))
                {
                    *found.lock() = value;
                }
            }
        });
        Ok(Self { process, output, seconds, rest: Vec::new() })
    }
}

/// `HH:MM:SS.cc` in seconds.
fn parse_clock(text: &str) -> Option<f64> {
    let mut total = 0.0;
    for part in text.trim().split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(total)
}

impl Decode for External {
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool, String> {
        let mut buffer = [0u8; 16 * 1024];
        let count = self.output.read(&mut buffer).map_err(|e| e.to_string())?;
        self.rest.extend_from_slice(&buffer[..count]);
        let whole = self.rest.len() / 8 * 8;
        out.extend(self.rest[..whole].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
        self.rest.drain(..whole);
        Ok(count > 0)
    }
    fn spec(&self) -> Spec {
        Spec { rate: 48_000, channels: 2 }
    }
    fn seconds(&self) -> f64 {
        *self.seconds.lock()
    }
}

impl Drop for External {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// What a file says about its song.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 0 when unknown.
    pub seconds: u32,
}

/// Read the tags of a music file without decoding it.
pub fn tags(path: &Path) -> Option<Tags> {
    let file = std::fs::File::open(path).ok()?;
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    // Pictures are read when they are shown.
    let options = MetadataOptions::default().limit_visual_bytes(Limit::Maximum(0));
    // A damaged file must not end the scan of all others.
    let probe = || symphonia::default::get_probe().probe(&hint, stream, FormatOptions::default(), options);
    let mut format = catch_unwind(AssertUnwindSafe(probe)).ok()?.ok()?;
    let mut out = Tags::default();
    if let Some(track) = format.default_track(TrackType::Audio)
        && let (Some(base), Some(frames)) = (track.time_base, track.num_frames)
    {
        let length = base.numer.get() as f64 * frames as f64 / base.denom.get() as f64;
        out.seconds = length.clamp(0.0, 86_400.0) as u32;
    }
    // A file may hold several lists of tags, for example its encoder's own.
    let mut metadata = format.metadata();
    while let Some(revision) = metadata.current() {
        let per_track = revision.per_track.iter().flat_map(|t| &t.metadata.tags);
        for tag in revision.media.tags.iter().chain(per_track) {
            let (slot, text) = match &tag.std {
                Some(StandardTag::TrackTitle(text)) => (&mut out.title, text),
                Some(StandardTag::Artist(text)) => (&mut out.artist, text),
                Some(StandardTag::Album(text)) => (&mut out.album, text),
                _ => continue,
            };
            if slot.is_empty() {
                *slot = repaired(text.trim_matches(|c: char| c.is_whitespace() || c == '\0'));
            }
        }
        if metadata.pop().is_none() {
            break;
        }
    }
    if [&out.title, &out.artist, &out.album].iter().any(|name| name.contains(char::REPLACEMENT_CHARACTER))
        && let Some(names) = super::id3::swapped_names(path)
    {
        for (slot, name) in [&mut out.title, &mut out.artist, &mut out.album].into_iter().zip(names) {
            if !name.is_empty() {
                *slot = name;
            }
        }
    }
    Some(out)
}

/// Older Chinese files hold GBK text that is declared as Latin.
fn repaired(text: &str) -> String {
    let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c as u32).ok()).collect();
    if let Some(bytes) = bytes.filter(|b| b.iter().filter(|b| **b >= 0x80).count() >= 2)
        && let Some(chinese) = encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(&bytes)
        && chinese.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    {
        return chinese.into_owned();
    }
    text.to_string()
}

/// The front cover stored inside a music file.
pub fn embedded_picture(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
        .ok()?;
    let mut metadata = format.metadata();
    let revision = metadata.skip_to_latest()?;
    let visuals = &revision.media.visuals;
    let front = visuals.iter().find(|v| v.usage == Some(StandardVisualKey::FrontCover));
    front.or(visuals.first()).map(|v| v.data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_chinese_tags() {
        let (raw, ..) = encoding_rs::GB18030.encode("晴天");
        let latin: String = raw.iter().map(|b| *b as char).collect();
        assert_eq!(repaired(&latin), "晴天");
        assert_eq!(repaired("Café del Mar"), "Café del Mar");
        assert_eq!(repaired("童年"), "童年");
    }

    #[tokio::test]
    async fn every_format_plays_to_its_end() {
        let here = Place::Speaker(String::new());
        let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
        // MP3 pads its first and last frame.
        for (name, length) in [
            ("tone.opus", 0.6),
            ("tone.ogg", 0.6),
            ("tone.mp3", 0.6),
            ("tone.flac", 0.6),
            ("tone.m4a", 0.6),
            ("tone.wav", 0.6),
        ] {
            let source = Source::File(media.join(name));
            let (playback, end) = Playback::start(&Audio::silent(50.0), source, 0.0, &here, false).await.unwrap();
            assert!((playback.seconds - length).abs() < 0.1, "{name}: {}", playback.seconds);
            assert_eq!(timeout(Duration::from_secs(3), end).await.expect(name), Ok(End::Finished), "{name}");
            let heard = playback.output.heard().await.unwrap().as_secs_f64();
            assert!((heard - length).abs() < 0.1, "{name}: {heard}");
        }
        let broken = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(broken.path(), b"no music at all").unwrap();
        let broken = Source::File(broken.path().into());
        assert!(Playback::start(&Audio::silent(50.0), broken, 0.0, &here, false).await.is_err());
    }

    #[tokio::test]
    async fn songs_can_begin_in_the_middle() {
        let here = Place::Speaker(String::new());
        let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
        for name in ["tone.opus", "tone.ogg", "tone.mp3", "tone.flac", "tone.m4a", "tone.wav"] {
            let data = std::fs::read(media.join(name)).unwrap();
            let (tx, chunks) = mpsc::channel(4);
            let length = Some(data.len() as u64);
            tx.try_send(Ok(Bytes::from(data))).unwrap();
            drop(tx);
            let download = NetworkSource { chunks, current: Bytes::new(), length, mime: String::new() };
            // The list of samples stands at the end of this file, so it cannot
            // be played before all of it has arrived.
            let whole = name == "tone.m4a";
            let sources = [Some(Source::File(media.join(name))), (!whole).then_some(Source::Stream(download))];
            for source in sources.into_iter().flatten() {
                let started = Playback::start(&Audio::silent(50.0), source, 0.4, &here, false).await;
                let (playback, end) = started.unwrap_or_else(|e| panic!("{name}: {e}"));
                assert!((0.4..0.7).contains(&playback.position()), "{name}: {}", playback.position());
                assert_eq!(timeout(Duration::from_secs(3), end).await.expect(name), Ok(End::Finished), "{name}");
                let heard = playback.output.heard().await.unwrap().as_secs_f64();
                assert!((heard - 0.2).abs() < 0.08, "{name}: {heard}");
            }
        }
    }

    #[test]
    fn clocks() {
        assert_eq!(parse_clock("00:03:25.50"), Some(205.5));
        assert_eq!(parse_clock("N/A"), None);
    }

    #[test]
    fn network_source_reads_across_chunks() {
        let (tx, chunks) = mpsc::channel(4);
        tx.try_send(Ok(Bytes::from_static(b"hello "))).unwrap();
        tx.try_send(Ok(Bytes::from_static(b"world"))).unwrap();
        drop(tx);
        let mut source = NetworkSource { chunks, current: Bytes::new(), length: None, mime: String::new() };
        let mut text = String::new();
        source.read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello world");
    }
}
