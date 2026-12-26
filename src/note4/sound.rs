//! Sound to and from the device, as Opus packets of 60 milliseconds.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use log::debug;
use parking_lot::Mutex;
use ropus::{Application, Bitrate, Channels, DecodeMode, Decoder, Encoder};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::link::{Link, Trouble};
use super::{FRAME, RATE};
use crate::audio::convert::Converter;
use crate::audio::{Feed, Spec};
use crate::util::{Res, service};

const FRAME_TIME: Duration = Duration::from_millis(60);
/// Packets on the way before they are heard. The device begins with three and
/// can keep six.
const AHEAD: u32 = 4;
/// Three minutes of speech are enough for any question.
const MOST: u32 = 3000;

/// Sound for the device, and how many of its samples count.
type Packet = (Vec<u8>, usize);

/// What somebody says into the device, until it is complete.
pub struct Recording {
    pub stream: u32,
    packets: BTreeMap<u32, Vec<u8>>,
    /// Number of packets, and samples that count in the last one.
    end: Option<(u32, usize)>,
    due: Instant,
}

impl Recording {
    pub fn new(stream: u32) -> Self {
        Self { stream, packets: BTreeMap::new(), end: None, due: Instant::now() + Duration::from_secs(3) }
    }

    pub fn push(&mut self, frame: u32, packet: &[u8]) {
        if frame < MOST {
            self.packets.insert(frame, packet.to_vec());
        }
        match self.end {
            Some((frames, _)) if self.packets.len() >= frames as usize => self.due = Instant::now(),
            Some(_) => {}
            // It is over if nothing comes for this long.
            None => self.due = Instant::now() + Duration::from_secs(3),
        }
    }

    pub fn finish(&mut self, frames: u32, samples: usize) {
        if self.end.is_none() {
            // Only a few of the last packets can still be missing.
            let known = self.packets.last_key_value().map_or(0, |(last, _)| last + 1);
            let frames = frames.clamp(known, known + 6).min(MOST);
            self.end = Some((frames, samples.min(FRAME)));
            let complete = self.packets.len() >= frames as usize;
            self.due = Instant::now() + if complete { Duration::ZERO } else { Duration::from_millis(360) };
        }
    }

    /// When it is complete, or as complete as it will be.
    pub fn due(&self) -> Instant {
        self.due
    }

    pub fn is_too_long(&self) -> bool {
        self.end.is_none() && self.packets.contains_key(&(MOST - 1))
    }

    /// All of it as 16-bit samples. The gap of a lost packet is filled with
    /// something that fits.
    pub fn samples(self) -> Option<Vec<u8>> {
        let mut decoder = Decoder::new(RATE, Channels::Mono).ok()?;
        let last = *self.packets.last_key_value()?.0;
        let (_, tail) = self.end.unwrap_or((0, FRAME));
        let mut out = Vec::with_capacity((last as usize + 1) * FRAME * 2);
        for frame in 0..=last {
            let mut samples = [0i16; FRAME];
            let packet = self.packets.get(&frame).map_or(&[][..], Vec::as_slice);
            if !matches!(decoder.decode(packet, &mut samples, DecodeMode::Normal), Ok(FRAME)) {
                samples.fill(0);
                let _ = decoder.decode(&[], &mut samples, DecodeMode::Normal);
            }
            out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        }
        // The samples of a last packet that never came are not known.
        let complete = self.end.is_some_and(|(frames, _)| frames == last + 1);
        if complete {
            out.truncate((last as usize * FRAME + tail) * 2);
        }
        Some(out).filter(|out| !out.is_empty())
    }
}

/// How loud something is heard, in percent.
#[derive(Clone, Debug)]
pub enum Volume {
    /// Speech. The device sets it when the sound begins.
    Fixed(u8),
    /// Music, which may become louder while it plays. The device cannot change
    /// that, so it plays at its loudest and the sound is made quieter here.
    Live(Arc<AtomicU8>),
}

impl Volume {
    /// The share of the loudest sound. Every percent is half a decibel, like
    /// on the device.
    fn gain(&self) -> f32 {
        match self {
            Self::Fixed(_) => 1.0,
            Self::Live(percent) => match percent.load(Ordering::Relaxed).min(100) {
                0 => 0.0,
                percent => 10f32.powf((percent as f32 - 100.0) / 40.0),
            },
        }
    }
}

/// Turns what a producer writes into packets.
struct Source {
    feed: Arc<Feed>,
    volume: Volume,
    /// Loudness at the end of the last packet.
    gain: f32,
    channels: usize,
    converter: Converter,
    encoder: Encoder,
    raw: Vec<u8>,
    /// Frames of the producer taken in, and samples made of them.
    taken: u64,
    made: u64,
    rate: u64,
    ended: bool,
}

impl Source {
    fn new(feed: Arc<Feed>, spec: Spec, volume: Volume) -> Option<Self> {
        let (purpose, bits) = match volume {
            Volume::Fixed(_) => (Application::Voip, 32_000),
            Volume::Live(_) => (Application::Audio, 56_000),
        };
        let encoder = Encoder::builder(RATE, Channels::Mono, purpose).bitrate(Bitrate::Bits(bits)).build().ok()?;
        Some(Self {
            feed,
            gain: volume.gain(),
            volume,
            channels: spec.channels as usize,
            converter: Converter::new(spec, RATE),
            encoder,
            raw: Vec::new(),
            taken: 0,
            made: 0,
            rate: spec.rate as u64,
            ended: false,
        })
    }

    /// The next packet and how many of its samples count, if there is enough
    /// sound for one.
    fn next(&mut self) -> Option<Packet> {
        let wanted = self.converter.wanted(FRAME);
        if wanted > 0 && !self.ended {
            let size = self.channels * 4;
            self.raw.clear();
            self.ended = self.feed.take(wanted * size, &mut self.raw);
            let samples: Vec<f32> = self.raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            self.taken += (samples.len() / self.channels) as u64;
            self.converter.push(&samples);
        }
        let left = (self.taken * RATE as u64).div_ceil(self.rate) - self.made;
        let count = match self.ended {
            true => left.min(FRAME as u64) as usize,
            false if self.converter.wanted(FRAME) > 0 => return None,
            false => FRAME,
        };
        if count == 0 {
            return None;
        }
        self.made += count as u64;
        let mut sound = [0f32; FRAME];
        self.converter.pull(&mut sound, 1);
        sound[count..].fill(0.0);
        // A step in the loudness would be heard as a click.
        let (from, to) = (std::mem::replace(&mut self.gain, self.volume.gain()), self.volume.gain());
        for (i, sample) in sound.iter_mut().enumerate() {
            *sample *= from + (to - from) * i as f32 / FRAME as f32;
        }
        Some((self.encode(&sound), count))
    }

    fn encode(&mut self, sound: &[f32; FRAME]) -> Vec<u8> {
        let samples = sound.map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16);
        let mut packet = vec![0; 1100];
        let size = self.encoder.encode(&samples, &mut packet).unwrap_or(0);
        packet.truncate(size);
        packet
    }
}

/// How far the sound is, over all of its streams.
#[derive(Default)]
struct Progress {
    /// What was heard in earlier streams.
    before: Duration,
    /// The present stream: when it began, packets that were sent, and those of
    /// them that only filled a gap.
    begun: Option<Instant>,
    sent: u32,
    silent: u32,
}

impl Progress {
    /// What was heard of the present stream.
    fn now(&self) -> Duration {
        let Some(begun) = self.begun else { return Duration::ZERO };
        begun.elapsed().min(FRAME_TIME * self.sent).saturating_sub(FRAME_TIME * self.silent)
    }
}

/// An output of [`crate::audio`] that is heard on the device.
pub struct Speaker {
    link: Arc<Link>,
    progress: Arc<Mutex<Progress>>,
    paused: watch::Sender<bool>,
    done: watch::Receiver<Option<bool>>,
    task: AbortHandle,
}

impl Speaker {
    pub fn open(link: Arc<Link>, volume: Volume, spec: Spec, feed: Arc<Feed>) -> Self {
        let progress = Arc::new(Mutex::new(Progress::default()));
        let (paused, pauses) = watch::channel(false);
        let (sender, done) = watch::channel(None);
        let (shared, device) = (progress.clone(), link.clone());
        let task = tokio::spawn(async move {
            let result = match Source::new(feed.clone(), spec, volume.clone()) {
                Some(source) => {
                    let running = Running { link: link.clone(), stream: 0 };
                    let sound = Sound { link: &link, volume, source, progress: &shared, paused: pauses, running };
                    sound.play().await
                }
                None => Err(Trouble::Refused),
            };
            // Nobody must wait for room any more.
            feed.close();
            let _ = sender.send(Some(result.is_ok()));
        });
        Self { link: device, progress, paused, done, task: task.abort_handle() }
    }

    /// The producer is asked for more all the time.
    pub fn wake(&self) {}

    pub fn is_on(&self, link: &Arc<Link>) -> bool {
        Arc::ptr_eq(&self.link, link)
    }

    /// Whether the end was not reached yet, and nothing went wrong.
    pub fn is_playing(&self) -> bool {
        self.done.borrow().is_none()
    }

    pub async fn pause(&self, paused: bool) -> Res<()> {
        self.paused.send_replace(paused);
        Ok(())
    }

    pub async fn heard(&self, _spec: Spec) -> Option<Duration> {
        let progress = self.progress.lock();
        let any = progress.begun.is_some() || !progress.before.is_zero();
        any.then(|| progress.before + progress.now())
    }

    pub async fn finished(&self) -> Res<()> {
        let mut done = self.done.clone();
        match done.wait_for(Option::is_some).await.map(|done| *done) {
            Ok(Some(true)) => Ok(()),
            _ => service("NOTE4 播放失败。"),
        }
    }

    pub fn stop(&self) {
        self.task.abort();
    }
}

/// Ends the sound on the device when its task is stopped.
struct Running {
    link: Arc<Link>,
    stream: u32,
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.stream != 0
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let (link, stream) = (self.link.clone(), self.stream);
            runtime.spawn(async move { link.stop_sound(stream).await });
        }
    }
}

/// How a stream ended.
enum End {
    /// All of it was heard.
    Heard,
    Paused,
    /// The device ended it for this reason: 5 is a key or a sound of its own,
    /// 6 that it was too long for an older firmware.
    Cut(u8),
}

/// Something that is played. The device knows neither pauses nor long sounds,
/// so it may need several streams.
struct Sound<'a> {
    link: &'a Link,
    volume: Volume,
    source: Source,
    progress: &'a Mutex<Progress>,
    paused: watch::Receiver<bool>,
    running: Running,
}

impl Sound<'_> {
    async fn play(mut self) -> Result<(), Trouble> {
        // Packets that were sent but not heard go first in the next stream.
        let mut rest = VecDeque::new();
        let mut cuts = 0;
        loop {
            if self.paused.wait_for(|paused| !paused).await.is_err() {
                return Ok(());
            }
            let begun = Instant::now();
            let why = match self.stream(&mut rest).await? {
                End::Heard => return Ok(()),
                End::Paused => continue,
                End::Cut(why) => why,
            };
            if matches!(self.volume, Volume::Fixed(_)) {
                // Somebody did not want to hear more of an answer.
                return if matches!(why, 5 | 6) { Ok(()) } else { Err(Trouble::Refused) };
            }
            debug!("NOTE4: music was cut after {:?}, reason {why}", begun.elapsed());
            cuts = if begun.elapsed() > Duration::from_secs(20) { 1 } else { cuts + 1 };
            if cuts > 5 {
                return Err(Trouble::Refused);
            }
            // Whoever held the key wants to talk. That becomes known when the
            // microphone is on, and pauses this.
            let patience = Duration::from_millis(if why == 6 { 0 } else { 1500 });
            let _ = timeout(patience, self.paused.wait_for(|paused| *paused)).await;
        }
    }

    /// Play until the end or until something comes in between. What was not
    /// heard is put into `rest`.
    async fn stream(&mut self, rest: &mut VecDeque<Packet>) -> Result<End, Trouble> {
        // Begin only when there is enough to go on without a gap.
        while rest.len() < AHEAD as usize {
            match self.source.next() {
                Some(packet) => rest.push_back(packet),
                None if self.source.ended => break,
                None => sleep(Duration::from_millis(5)).await,
            }
            if *self.paused.borrow() {
                return Ok(End::Paused);
            }
        }
        if rest.is_empty() {
            return Ok(End::Heard);
        }
        let mut played = self.link.played();
        let Some(stream) = self.begin().await? else { return Ok(End::Paused) };
        self.running.stream = stream;
        let begun = Instant::now();
        self.progress.lock().begun = Some(begun);
        // The latest packets, of which some may not be heard.
        let mut sent: VecDeque<Packet> = VecDeque::new();
        let mut frame = 0u32;
        let end = loop {
            let due = begun + FRAME_TIME * frame.saturating_sub(AHEAD - 1);
            let Some((packet, silent)) = self.next(rest, due).await else {
                let samples = sent.back().map_or(FRAME, |(_, samples)| *samples);
                break self.end(stream, frame, samples).await?;
            };
            tokio::select! {
                biased;
                _ = async { drop(self.paused.wait_for(|paused| *paused).await) } => {
                    rest.push_front(packet);
                    break End::Paused;
                }
                _ = sleep_until(due) => {}
            }
            // Somebody talks into the device, or it cannot play.
            let (ended, why) = *played.borrow_and_update();
            if ended == stream {
                rest.push_front(packet);
                break End::Cut(why);
            }
            self.link.send_sound(stream, frame, &packet.0).await;
            frame += 1;
            sent.push_back(packet);
            if sent.len() > 2 * AHEAD as usize {
                sent.pop_front();
            }
            let mut progress = self.progress.lock();
            (progress.sent, progress.silent) = (frame, progress.silent + silent as u32);
        };
        // Otherwise the device has ended it already.
        if matches!(end, End::Paused) {
            self.link.stop_sound(stream).await;
        }
        self.running.stream = 0;
        let mut progress = self.progress.lock();
        let heard = (begun.elapsed().as_millis() / FRAME_TIME.as_millis()) as u32;
        let unheard = (frame - heard.min(frame)) as usize;
        for packet in sent.into_iter().rev().take(unheard) {
            rest.push_front(packet);
        }
        *progress = Progress { before: progress.before + progress.now(), ..Progress::default() };
        Ok(end)
    }

    /// Wait until the device takes a sound, or nothing if there is a pause
    /// before that.
    async fn begin(&self) -> Result<Option<u32>, Trouble> {
        let patience = Instant::now() + Duration::from_secs(3);
        let volume = if let Volume::Fixed(volume) = self.volume { volume } else { 100 };
        loop {
            match self.link.begin_sound(volume).await {
                Err(Trouble::Busy) if *self.paused.borrow() => return Ok(None),
                Err(Trouble::Busy) if Instant::now() < patience => sleep(Duration::from_millis(50)).await,
                result => return result.map(Some),
            }
        }
    }

    /// The next packet, and whether it only fills a gap.
    async fn next(&mut self, rest: &mut VecDeque<Packet>, due: Instant) -> Option<(Packet, bool)> {
        loop {
            if let Some(packet) = rest.pop_front().or_else(|| self.source.next()) {
                return Some((packet, false));
            }
            if self.source.ended {
                return None;
            }
            if Instant::now() >= due {
                // More is not there yet. The device counts time by packets, so
                // there has to be one.
                return Some(((self.source.encode(&[0.0; FRAME]), FRAME), true));
            }
            sleep(Duration::from_millis(5)).await;
        }
    }

    /// All of it was sent. Wait until it was heard as well.
    async fn end(&mut self, stream: u32, frames: u32, samples: usize) -> Result<End, Trouble> {
        let mut played = self.link.played();
        self.link.end_sound(stream, frames, samples as u16).await?;
        let most = FRAME_TIME * AHEAD + Duration::from_secs(5);
        tokio::select! {
            result = timeout(most, played.wait_for(|(ended, _)| *ended == stream)) => match result {
                Ok(Ok(result)) => Ok(if result.1 == 0 { End::Heard } else { End::Cut(result.1) }),
                // The report was lost, but all of it was sent.
                Err(_) => Ok(End::Heard),
                Ok(Err(_)) => Err(Trouble::Gone),
            },
            _ = async { drop(self.paused.wait_for(|paused| *paused).await) } => Ok(End::Paused),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(samples: usize) -> Vec<f32> {
        (0..samples).map(|i| (i as f32 * 0.12).sin() * 0.4).collect()
    }

    fn made(samples: usize, volume: Volume) -> Vec<Packet> {
        let spec = Spec { rate: 24_000, channels: 1 };
        let feed = Feed::new(samples * 4 + 4);
        feed.offer(crate::audio::float_bytes(&tone(samples)));
        feed.end();
        let mut source = Source::new(feed, spec, volume).unwrap();
        std::iter::from_fn(|| source.next()).collect()
    }

    fn packets(samples: usize) -> Vec<Packet> {
        made(samples, Volume::Fixed(60))
    }

    fn loudness(pcm: &[u8]) -> f32 {
        let sum: f32 = pcm.as_chunks::<2>().0.iter().map(|b| (i16::from_le_bytes(*b) as f32).powi(2)).sum();
        (sum / (pcm.len() as f32 / 2.0)).sqrt()
    }

    #[tokio::test]
    async fn speech_survives_the_way_there_and_back() {
        // 0.5 seconds are eight packets and a third.
        let sent = packets(12_000);
        assert_eq!(sent.len(), 9);
        assert_eq!(sent.iter().map(|(_, samples)| samples).sum::<usize>(), 8000);
        let mut recording = Recording::new(1);
        // They may overtake each other.
        for frame in [1, 0, 2, 3, 5, 4, 6, 7, 8] {
            recording.push(frame, &sent[frame as usize].0);
        }
        assert!(recording.due() > Instant::now());
        recording.finish(9, sent[8].1);
        assert!(recording.due() <= Instant::now(), "nothing is missing");
        let pcm = recording.samples().unwrap();
        assert_eq!(pcm.len(), 16_000);
        let heard = loudness(&pcm[4000..12_000]);
        assert!((0.25..0.31).contains(&(heard / 32768.0)), "{heard}");
    }

    #[tokio::test]
    async fn lost_packets_leave_no_hole() {
        let sent = packets(24_000);
        let mut recording = Recording::new(1);
        for (frame, (packet, _)) in sent.iter().enumerate().filter(|(i, _)| *i != 6) {
            recording.push(frame as u32, packet);
        }
        recording.finish(sent.len() as u32, sent.last().unwrap().1);
        assert!(recording.due() > Instant::now(), "it may still come");
        let pcm = recording.samples().unwrap();
        assert_eq!(pcm.len(), 32_000);
        assert!(loudness(&pcm[6 * 1920..7 * 1920]) > 1000.0);
    }

    #[tokio::test]
    async fn music_becomes_quieter_before_it_is_sent() {
        let heard = |percent: u8| {
            let sent = made(24_000, Volume::Live(Arc::new(AtomicU8::new(percent))));
            let mut recording = Recording::new(1);
            sent.iter().enumerate().for_each(|(i, (packet, _))| recording.push(i as u32, packet));
            recording.finish(sent.len() as u32, sent.last().unwrap().1);
            loudness(&recording.samples().unwrap()[8000..28_000])
        };
        let (full, less, none) = (heard(100), heard(80), heard(0));
        assert!((9000.0..9600.0).contains(&full), "{full}");
        // 20 percent are 10 decibels.
        assert!((0.28..0.36).contains(&(less / full)), "{}", less / full);
        assert!(none < 5.0, "{none}");
    }

    #[tokio::test]
    async fn nonsense_does_no_harm() {
        let mut recording = Recording::new(1);
        assert_eq!(Recording::new(2).samples(), None);
        recording.push(0, &[0xff; 40]);
        recording.push(u32::MAX, &[1]);
        recording.finish(u32::MAX, 70_000);
        assert_eq!(recording.samples().unwrap().len(), FRAME * 2);
    }
}
