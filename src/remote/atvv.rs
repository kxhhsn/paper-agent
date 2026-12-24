//! Voice protocol of Bluetooth remotes for Android TV (ATVV).
//!
//! Xiaomi remotes speak version 1.0 with 16 kHz sound. Remotes of older boxes
//! speak version 0.4, often with 8 kHz, and leave it to the listener to notice
//! the end of a sentence.
//!
//! Protocol and decoding adapted from remote-mic-app, GPL-3.0-only:
//! Copyright (C) 2026 SayAll contributors
//! <https://github.com/HD838A/remote-mic-app/blob/main/Sources/RemoteMic/ATVVProtocol.swift>
//!
//! This part only turns packets into events, so it works with any Bluetooth
//! implementation and can be tested without a remote.

use std::time::{Duration, Instant};

pub const SERVICE: &str = "ab5e0001-5a21-4f05-bc7d-af01f617b664";
pub const WRITE: &str = "ab5e0002-5a21-4f05-bc7d-af01f617b664";
pub const AUDIO: &str = "ab5e0003-5a21-4f05-bc7d-af01f617b664";
pub const CONTROL: &str = "ab5e0004-5a21-4f05-bc7d-af01f617b664";
pub const GET_CAPABILITIES: &[u8] = &[0x0a, 0x01, 0x00, 0x00, 0x03, 0x03];
const OPEN_MICROPHONE: &[u8] = &[0x0c, 0x00];
/// Version 0.4 wants to know the codec instead: 1 is 8 kHz, 2 is 16 kHz.
const OPEN_NARROW: &[u8] = &[0x0c, 0x00, 0x01];
const OPEN_WIDE: &[u8] = &[0x0c, 0x00, 0x02];
const CLOSE_MICROPHONE: &[u8] = &[0x0d];

/// The last sound may arrive after the stop message, on another channel. Wait
/// until there was none for this long, but somebody is waiting for an answer.
const DRAIN: Duration = Duration::from_millis(100);
const LONGEST_DRAIN: Duration = Duration::from_millis(300);
/// Bytes of 16-bit samples per second.
const SECOND: usize = 32_000;
const PARTIAL_EVERY: usize = 2 * SECOND;
const PARTIAL_LENGTH: usize = 20 * SECOND;
const LONGEST: usize = 180 * SECOND;
/// Silence that ends a sentence if the remote does not say so itself.
const SENTENCE_PAUSE: usize = SECOND * 13 / 10;
const NOTHING_SAID: usize = 7 * SECOND;

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107,
    118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963,
    1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894,
    6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];
const INDEX: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// IMA ADPCM, high nibble first, to 16-bit little-endian samples.
#[derive(Default)]
pub struct Decoder {
    predictor: i32,
    index: i32,
}

impl Decoder {
    pub fn reset(&mut self, predictor: i16, index: u8) {
        (self.predictor, self.index) = (predictor as i32, (index as i32).min(88));
    }

    pub fn decode(&mut self, data: &[u8], out: &mut Vec<u8>) {
        out.reserve(data.len() * 4);
        for byte in data {
            for nibble in [byte >> 4, byte & 15] {
                let step = STEPS[self.index as usize];
                let mut difference = step >> 3;
                if nibble & 1 != 0 {
                    difference += step >> 2;
                }
                if nibble & 2 != 0 {
                    difference += step >> 1;
                }
                if nibble & 4 != 0 {
                    difference += step;
                }
                let signed = if nibble & 8 != 0 { -difference } else { difference };
                self.predictor = (self.predictor + signed).clamp(-32768, 32767);
                self.index = (self.index + INDEX[(nibble & 7) as usize]).clamp(0, 88);
                out.extend((self.predictor as i16).to_le_bytes());
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The remote answered and can record.
    Ready,
    /// Write this to the remote.
    Command(&'static [u8]),
    Started,
    /// The latest seconds of a recording in progress.
    Partial(Vec<u8>),
    /// A whole recording as 16 kHz 16-bit samples.
    Complete(Vec<u8>),
    Aborted,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Format {
    /// Protocol 0.4: every frame starts with the state of the decoder.
    old: bool,
    frame: usize,
    /// 16 kHz instead of 8 kHz.
    wide: bool,
}

/// Bytes in front of the sound in a frame of version 0.4.
const OLD_HEADER: usize = 6;

fn format(data: &[u8]) -> Result<Format, &'static str> {
    if data.len() < 7 || data[0] != 0x0b {
        return Err("invalid capabilities");
    }
    let old = u16::from_be_bytes([data[1], data[2]]) < 0x0100;
    // Some firmware of version 1.0 shifts the codec mask by one byte.
    let shifted = data[3] == 0 && data.len() >= 9 && data[4] & 3 != 0;
    let codecs = if old || shifted { data[3] | data[4] } else { data[3] };
    if codecs & 3 == 0 {
        return Err("no known codec");
    }
    let frame = match u16::from_be_bytes([data[5], data[6]]) as usize {
        0 if old => 134,
        0 => 120,
        size if size <= 4096 && (!old || size > OLD_HEADER) => size,
        _ => return Err("invalid frame size"),
    };
    Ok(Format { old, frame, wide: codecs & 2 != 0 })
}

/// Notices when somebody stopped speaking.
#[derive(Default)]
struct Ear {
    floor: f32,
    spoken: bool,
    silent: usize,
}

impl Ear {
    /// Take in new samples; true when the sentence is over.
    fn hear(&mut self, pcm: &[u8]) -> bool {
        let samples = pcm.as_chunks::<2>().0;
        let sum: f32 = samples.iter().map(|b| (i16::from_le_bytes(*b) as f32).powi(2)).sum();
        let loudness = (sum / samples.len().max(1) as f32).sqrt();
        let quiet = loudness.max(1.0);
        // Many people start to speak before the recording does.
        self.floor = if self.floor == 0.0 { quiet.min(300.0) } else { self.floor.min(quiet) * 1.002 };
        if loudness > (self.floor * 3.0).max(350.0) {
            self.spoken = true;
            self.silent = 0;
        } else {
            self.silent += pcm.len();
        }
        self.silent >= if self.spoken { SENTENCE_PAUSE } else { NOTHING_SAID }
    }
}

/// State of one connection.
#[derive(Default)]
pub struct Receiver {
    format: Option<Format>,
    decoder: Decoder,
    ear: Ear,
    /// Last sample, for doubling the rate of narrow sound.
    previous: i16,
    pending: Vec<u8>,
    /// Decoder state announced for the next frame.
    sync: Option<(i16, u8)>,
    recording: Option<Vec<u8>>,
    next_partial: usize,
    /// When a stopped recording is complete, and the latest time for that.
    drain_until: Option<Instant>,
    drain_most: Option<Instant>,
    /// This remote marks the start and end of its recordings.
    explicit: bool,
}

impl Receiver {
    pub fn is_ready(&self) -> bool {
        self.format.is_some()
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    /// When [`Receiver::tick`] has to be called next.
    pub fn deadline(&self) -> Option<Instant> {
        self.drain_until
    }

    fn start(&mut self, events: &mut Vec<Event>) {
        if self.recording.take().is_some() {
            events.push(Event::Aborted);
        }
        self.pending.clear();
        self.sync = None;
        self.decoder.reset(0, 0);
        self.ear = Ear::default();
        self.previous = 0;
        self.drain_until = None;
        self.next_partial = PARTIAL_EVERY;
        self.recording = Some(Vec::with_capacity(8 * SECOND));
        events.push(Event::Started);
    }

    fn finish(&mut self, complete: bool, events: &mut Vec<Event>) {
        self.drain_until = None;
        let pending = std::mem::take(&mut self.pending);
        let sync = self.sync.take();
        let Some(mut pcm) = self.recording.take() else { return };
        if !pending.is_empty() {
            // The last frame may be short but still holds valid samples.
            if let Some((predictor, index)) = sync {
                self.decoder.reset(predictor, index);
            }
            if self.format.is_some_and(|f| !f.old) {
                self.decode(&pending, &mut pcm);
            }
        }
        events.push(if complete && !pcm.is_empty() { Event::Complete(pcm) } else { Event::Aborted });
    }

    /// Decode the sound of a frame to 16 kHz.
    fn decode(&mut self, data: &[u8], pcm: &mut Vec<u8>) {
        if self.format.is_none_or(|f| f.wide) {
            return self.decoder.decode(data, pcm);
        }
        let mut narrow = Vec::new();
        self.decoder.decode(data, &mut narrow);
        for b in narrow.as_chunks::<2>().0 {
            let sample = i16::from_le_bytes(*b);
            let between = ((self.previous as i32 + sample as i32) / 2) as i16;
            pcm.extend(between.to_le_bytes());
            pcm.extend(sample.to_le_bytes());
            self.previous = sample;
        }
    }

    pub fn control(&mut self, data: &[u8], now: Instant) -> Result<Vec<Event>, &'static str> {
        let mut events = Vec::new();
        let Some(&code) = data.first() else { return Ok(events) };
        if code == 0x0b {
            self.format = Some(format(data)?);
            events.push(Event::Ready);
            return Ok(events);
        }
        let Some(format) = &mut self.format else { return Ok(events) };
        match code {
            0x08 => events.push(Event::Command(match format {
                Format { old: false, .. } => OPEN_MICROPHONE,
                Format { wide: true, .. } => OPEN_WIDE,
                _ => OPEN_NARROW,
            })),
            0x04 => {
                if !format.old && data.len() >= 3 {
                    match data[2] {
                        1 => format.wide = false,
                        2 => format.wide = true,
                        _ => return Err("unsupported codec"),
                    }
                }
                self.explicit = true;
                self.start(&mut events);
            }
            0x00 => {
                self.explicit = true;
                if self.recording.is_some() {
                    self.drain_until = Some(now + DRAIN);
                    self.drain_most = Some(now + LONGEST_DRAIN);
                }
            }
            0x0a if data.len() >= 7 && !format.old => {
                self.pending.clear();
                self.sync = Some((i16::from_be_bytes([data[4], data[5]]), data[6]));
            }
            _ => {}
        }
        Ok(events)
    }

    pub fn audio(&mut self, data: &[u8], now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if self.drain_until.is_some() {
            self.drain_until = self.drain_most.map(|most| most.min(now + DRAIN));
        }
        let Some(Format { old, frame, .. }) = self.format else { return events };
        if self.recording.is_none() {
            if self.explicit {
                return events;
            }
            self.start(&mut events);
        }
        self.pending.extend_from_slice(data);
        let whole = self.pending.len() / frame * frame;
        let parts: Vec<u8> = self.pending.drain(..whole).collect();
        let mut pcm = self.recording.take().expect("started above");
        let known = pcm.len();
        for part in parts.chunks_exact(frame) {
            if let Some((predictor, index)) = self.sync.take() {
                self.decoder.reset(predictor, index);
            }
            let mut sound = part;
            if old {
                self.decoder.reset(i16::from_be_bytes([part[3], part[4]]), part[5]);
                sound = &part[OLD_HEADER..];
            }
            if pcm.len() < LONGEST {
                self.decode(sound, &mut pcm);
            }
        }
        let over = old && self.drain_until.is_none() && pcm.len() > known && self.ear.hear(&pcm[known..]);
        let spoken = self.ear.spoken;
        let pcm = self.recording.insert(pcm);
        if pcm.len() >= self.next_partial {
            self.next_partial = pcm.len() + PARTIAL_EVERY;
            events.push(Event::Partial(pcm[pcm.len().saturating_sub(PARTIAL_LENGTH)..].to_vec()));
        }
        if over {
            events.push(Event::Command(CLOSE_MICROPHONE));
            self.explicit = true;
            self.finish(spoken, &mut events);
        }
        events
    }

    /// Finish a recording whose tail had time to arrive.
    pub fn tick(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if self.drain_until.is_some_and(|t| now >= t) {
            self.finish(true, &mut events);
        }
        events
    }

    /// The connection is gone.
    pub fn disconnect(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        self.finish(false, &mut events);
        *self = Self::default();
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPABILITIES: [u8; 9] = [0x0b, 0x01, 0x00, 0x02, 0x01, 0x00, 0x04, 0x00, 0x00];

    fn ready() -> Receiver {
        let mut r = Receiver::default();
        assert_eq!(r.control(&CAPABILITIES, Instant::now()), Ok(vec![Event::Ready]));
        r
    }

    #[test]
    fn known_samples() {
        // Reference values of an independent implementation.
        let mut out = Vec::new();
        Decoder::default().decode(&[0x17, 0x8f, 0x00, 0xff, 0x42], &mut out);
        let samples: Vec<i16> = out.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(samples, [1, 12, 10, -15, -12, -9, -55, -156, -24, 64]);
    }

    #[test]
    fn a_recording_from_start_to_end() {
        let mut r = ready();
        let now = Instant::now();
        assert_eq!(r.control(&[0x08], now), Ok(vec![Event::Command(OPEN_MICROPHONE)]));
        assert!(r.audio(&[1, 2, 3, 4], now).contains(&Event::Started), "implicit start");
        assert_eq!(r.control(&[0x04, 0x03, 0x02, 0x01], now), Ok(vec![Event::Aborted, Event::Started]));
        assert!(r.audio(&[0x11; 6], now).is_empty());
        assert_eq!(r.control(&[0x00, 0x02], now), Ok(vec![]));
        // What still comes belongs to it and prolongs the wait, up to a point.
        let later = now + DRAIN / 2;
        assert!(r.audio(&[0x11; 1], later).is_empty() && r.tick(now + DRAIN).is_empty());
        assert_eq!(r.deadline(), Some(later + DRAIN));
        assert!(r.audio(&[0x11; 1], now + LONGEST_DRAIN - DRAIN / 2).is_empty());
        assert_eq!(r.deadline(), Some(now + LONGEST_DRAIN));
        let done = r.tick(now + LONGEST_DRAIN);
        assert!(matches!(&done[..], [Event::Complete(pcm)] if pcm.len() == 8 * 4));
        assert!(r.audio(&[1; 8], now).is_empty(), "sound outside a recording is ignored");
        assert!(r.disconnect().is_empty());
    }

    #[test]
    fn long_recordings_report_progress() {
        let mut r = ready();
        r.control(&[0x04], Instant::now()).unwrap();
        let mut partials = Vec::new();
        for _ in 0..25 * 8 {
            for event in r.audio(&[0x24; 1000], Instant::now()) {
                if let Event::Partial(pcm) = event {
                    partials.push(pcm.len());
                }
            }
        }
        assert_eq!(partials.len(), 12);
        assert!(partials[0] >= PARTIAL_EVERY && partials.iter().all(|n| *n <= PARTIAL_LENGTH));
        assert_eq!(r.disconnect(), vec![Event::Aborted]);
    }

    #[test]
    fn older_remotes_stop_after_the_sentence() {
        let mut r = Receiver::default();
        let now = Instant::now();
        assert_eq!(r.control(&[0x0b, 0, 4, 0, 1, 0, 134, 0, 20], now), Ok(vec![Event::Ready]));
        assert_eq!(r.control(&[0x08], now), Ok(vec![Event::Command(OPEN_NARROW)]));
        assert_eq!(r.control(&[0x04], now), Ok(vec![Event::Started]));
        // A frame carries 256 samples of 8 kHz: 32 ms. A loud one swings
        // widely, a quiet one stays near zero.
        let frame = |loud: bool| {
            let mut frame = vec![0, 1, 0, 0, 0, if loud { 60 } else { 0 }];
            frame.extend((0..128).map(|i| match (loud, i % 8 < 4) {
                (true, true) => 0x33,
                (true, false) => 0xbb,
                _ => 0x08,
            }));
            frame
        };
        let speak = |r: &mut Receiver, before: usize| {
            let mut events = Vec::new();
            for i in 0..300 {
                for packet in frame((before..50).contains(&i)).chunks(20) {
                    events.extend(r.audio(packet, now));
                }
                if events.iter().any(|e| matches!(e, Event::Complete(_))) {
                    return (events, i + 1);
                }
            }
            (events, 300)
        };
        // Without any silence in front, and with a little.
        assert!((85..=95).contains(&speak(&mut r, 0).1));
        r.control(&[0x04], now).unwrap();
        let (events, frames) = speak(&mut r, 10);
        // 50 frames with the sentence, and 1.3 seconds after it.
        assert!(
            (85..=95).contains(&frames),
            "{frames} {:?}",
            events.iter().map(|e| format!("{e:.12?}")).collect::<Vec<_>>()
        );
        assert!(events.contains(&Event::Command(CLOSE_MICROPHONE)));
        let Some(Event::Complete(pcm)) = events.last() else { panic!() };
        assert_eq!(pcm.len(), frames * 256 * 2 * 2, "doubled to 16 kHz");
        assert!(r.audio(&frame(true), now).is_empty(), "what comes late is ignored");
        // Without a word there is nothing to answer.
        r.control(&[0x04], now).unwrap();
        let mut events = Vec::new();
        for _ in 0..230 {
            events.extend(r.audio(&frame(false), now));
        }
        assert_eq!(events.last(), Some(&Event::Aborted));
    }

    #[test]
    fn synchronisation_restarts_the_decoder() {
        let mut r = ready();
        r.control(&[0x04], Instant::now()).unwrap();
        r.audio(&[0x77; 4], Instant::now());
        r.control(&[0x0a, 0, 0, 0, 0x01, 0x00, 5], Instant::now()).unwrap();
        r.audio(&[0; 4], Instant::now());
        let now = Instant::now();
        r.control(&[0], now).unwrap();
        let [Event::Complete(pcm)] = &r.tick(now + DRAIN)[..] else { panic!() };
        // 256 from the message plus an eighth of step 12.
        assert_eq!(i16::from_le_bytes([pcm[16], pcm[17]]), 257);
    }

    #[test]
    fn unsupported_remotes_are_refused() {
        let now = Instant::now();
        for bad in
            [&[0x0b, 0, 4, 0, 0, 0, 134][..], &[0x0b, 1, 0, 4, 0, 0, 120], &[0x0b, 1], &[0x0b, 1, 0, 2, 0, 0xff, 0xff]]
        {
            assert!(Receiver::default().control(bad, now).is_err(), "{bad:?}");
        }
        assert!(ready().control(&[4, 0, 9], now).is_err());
        assert_eq!(Receiver::default().control(&[8], now), Ok(vec![]), "nothing before the capabilities");
        // Firmware 2671 reports its codecs one byte later.
        assert!(Receiver::default().control(&[0x0b, 1, 0, 0, 3, 0, 120, 0, 0], now).is_ok());
    }
}
