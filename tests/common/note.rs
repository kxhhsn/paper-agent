//! A NOTE4 as the documentation of its protocol describes it.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use ropus::{Application, Channels, DecodeMode, Decoder, Encoder};
use serde_json::{Value, json};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

use crate::common::Bench;

pub const ID: &str = "dcb4d9abcdef";
const OK: u8 = 0;
const BUSY: u8 = 1;
const STALE: u8 = 3;
const OLD: u8 = 5;

/// Sound that arrived: the packets with their numbers and times.
#[derive(Clone, Debug, Default)]
pub struct Sound {
    pub volume: u8,
    pub packets: Vec<(u32, Instant, Vec<u8>)>,
    /// Number of packets and samples of the last one, as they were announced.
    pub end: Option<(u32, u16)>,
    pub stopped: bool,
}

impl Sound {
    /// What would be heard.
    pub fn samples(&self) -> Vec<i16> {
        let mut decoder = Decoder::new(16_000, Channels::Mono).unwrap();
        let packets: BTreeMap<u32, &Vec<u8>> = self.packets.iter().map(|(n, _, p)| (*n, p)).collect();
        let mut out = Vec::new();
        for frame in 0..self.end.map_or(packets.len() as u32, |e| e.0) {
            let mut samples = [0i16; 960];
            let packet = packets.get(&frame).map_or(&[][..], |p| p.as_slice());
            assert_eq!(decoder.decode(packet, &mut samples, DecodeMode::Normal).unwrap(), 960);
            out.extend(samples);
        }
        if let Some((frames, tail)) = self.end {
            out.truncate((frames.max(1) as usize - 1) * 960 + tail as usize);
        }
        out
    }
}

struct Device {
    connection: u64,
    owner: Option<SocketAddr>,
    name: String,
    last: (u32, u8),
    /// The picture that is arriving: its number, size and blocks.
    incoming: Option<(u32, usize, BTreeMap<u32, Vec<u8>>)>,
    busy_until: Instant,
    arrived: u32,
    shown: Vec<Vec<u8>>,
    recording: bool,
    playing: u32,
    sounds: Vec<Sound>,
    reports: u32,
    confirmed: HashSet<(u8, u32)>,
    pings: usize,
    kinds: HashMap<u8, usize>,
    packets: usize,
    /// One of so many packets gets lost in both directions; 0 loses none.
    lose: usize,
    refresh: Duration,
    /// An older device ends a sound after so many packets.
    limit: u32,
}

#[derive(Clone)]
pub struct Note {
    pub place: SocketAddrV4,
    socket: Arc<UdpSocket>,
    device: Arc<Mutex<Device>>,
    _task: Arc<Stop>,
}

struct Stop(JoinHandle<()>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn number(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

impl Note {
    pub async fn start(port: u16) -> Self {
        let socket = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).await.unwrap());
        let SocketAddr::V4(place) = socket.local_addr().unwrap() else { unreachable!() };
        let device = Arc::new(Mutex::new(Device {
            connection: 0x1122_3344_5566_7788,
            owner: None,
            name: String::new(),
            last: (0, OK),
            incoming: None,
            busy_until: Instant::now(),
            arrived: 0,
            shown: Vec::new(),
            recording: false,
            playing: 0,
            sounds: Vec::new(),
            reports: 0,
            confirmed: HashSet::new(),
            pings: 0,
            kinds: HashMap::new(),
            packets: 0,
            lose: 0,
            refresh: Duration::from_millis(120),
            limit: u32::MAX,
        }));
        let (us, it) = (socket.clone(), device.clone());
        let task = tokio::spawn(async move {
            let mut buffer = [0u8; 2048];
            loop {
                let Ok((size, from)) = us.recv_from(&mut buffer).await else { continue };
                let note = Self {
                    place,
                    socket: us.clone(),
                    device: it.clone(),
                    _task: Arc::new(Stop(tokio::spawn(async {}))),
                };
                note.take(&buffer[..size], from).await;
            }
        });
        Self { place, socket, device, _task: Arc::new(Stop(task)) }
    }

    pub fn address(&self) -> String {
        self.place.to_string()
    }

    fn lost(&self) -> bool {
        let mut d = self.device.lock();
        d.packets += 1;
        d.lose > 0 && d.packets.is_multiple_of(d.lose)
    }

    async fn send(&self, to: SocketAddr, kind: u8, connection: u64, sequence: u32, body: &[u8]) {
        let mut raw = b"ZL\x01".to_vec();
        raw.push(kind);
        raw.extend(connection.to_be_bytes());
        raw.extend(sequence.to_be_bytes());
        raw.extend(body);
        assert!(raw.len() <= 1200);
        if !self.lost() {
            self.socket.send_to(&raw, to).await.unwrap();
        }
    }

    async fn take(&self, raw: &[u8], from: SocketAddr) {
        // The question for another kind of screen.
        if raw.starts_with(b"paper-screen?") {
            return;
        }
        assert!(raw.starts_with(b"ZL\x01") && (16..=1200).contains(&raw.len()), "{raw:?}");
        if self.lost() {
            return;
        }
        let (kind, sequence, body) = (raw[3], number(raw, 12), &raw[16..]);
        let connection = u64::from_be_bytes(raw[4..12].try_into().unwrap());
        let mut then: Vec<(Duration, u8, Vec<u8>)> = Vec::new();
        let answer = {
            let d = &mut *self.device.lock();
            *d.kinds.entry(kind).or_default() += 1;
            if kind & 0x80 != 0 {
                assert_eq!(body, [OK]);
                d.confirmed.insert((kind & 0x7f, sequence));
                return;
            }
            if kind == 1 {
                assert_eq!(connection, 0);
                let state = if d.owner.is_some() { 2 } else { 0 };
                let mut out = vec![OK, state, 12];
                out.extend(ID.to_uppercase().bytes());
                out.push(21);
                out.extend(*b"zectrix-s3-epaper-4.2");
                out.extend([1, 144, 1, 44, 0, 0, 0, 0, 0, 0, 0, 0]);
                Some((d.connection, out))
            } else if connection != d.connection || (kind != 2 && d.owner != Some(from)) {
                Some((connection, vec![STALE]))
            } else {
                // Changes have rising numbers. A repeated one is not done
                // twice, and one that was overtaken is refused.
                let changes = matches!(kind, 2 | 4 | 5 | 8 | 10 | 11);
                if changes && sequence <= d.last.0 {
                    let code = if sequence == d.last.0 { d.last.1 } else { OLD };
                    Some((connection, vec![code]))
                } else {
                    let answer = d.answer(kind, sequence, body, from, &mut then);
                    if changes {
                        d.last = (sequence, answer.as_ref().map_or(OK, |a| a[0]));
                    }
                    answer.map(|answer| (connection, answer))
                }
            }
        };
        if let Some((connection, answer)) = answer {
            self.send(from, kind | 0x80, connection, sequence, &answer).await;
        }
        for (after, kind, body) in then {
            let note = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                note.report(kind, &body).await;
            });
        }
    }

    /// Tell something until it is confirmed. Returns its number.
    async fn report(&self, kind: u8, body: &[u8]) -> u32 {
        let (owner, connection, sequence) = {
            let d = &mut *self.device.lock();
            d.reports += 1;
            (d.owner, d.connection, d.reports)
        };
        let Some(owner) = owner else { return sequence };
        for _ in 0..40 {
            self.send(owner, kind, connection, sequence, body).await;
            tokio::time::sleep(Duration::from_millis(30)).await;
            if self.device.lock().confirmed.contains(&(kind, sequence)) {
                return sequence;
            }
        }
        sequence
    }

    // ------------------------------------------------- what a person does

    /// 1 is the upper key, 2 the lower and 3 the round one.
    pub async fn press(&self, key: u8, long: bool) {
        self.report(14, &[key, 1 + long as u8]).await;
    }

    /// Hold the round key and say something. So many packets get lost.
    pub async fn say(&self, pcm: &[i16], missing: &[u32]) {
        let playing = {
            let d = &mut *self.device.lock();
            (d.recording, d.incoming) = (true, None);
            std::mem::take(&mut d.playing)
        };
        if playing != 0 {
            // The key interrupts what is heard, and then there is a beep.
            self.report(13, &[&playing.to_be_bytes()[..], &[2, 5]].concat()).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        let stream = self.report(8, &[0]).await;
        let (owner, connection) = {
            let d = self.device.lock();
            (d.owner.unwrap(), d.connection)
        };
        let mut encoder = Encoder::builder(16_000, Channels::Mono, Application::Voip).build().unwrap();
        let mut frames = 0;
        for chunk in pcm.chunks(960) {
            let mut samples = [0i16; 960];
            samples[..chunk.len()].copy_from_slice(chunk);
            let mut packet = [0u8; 1100];
            let size = encoder.encode(&samples, &mut packet).unwrap();
            if !missing.contains(&frames) {
                self.send(owner, 9, connection, frames, &[&stream.to_be_bytes()[..], &packet[..size]].concat()).await;
            }
            frames += 1;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let tail = ((pcm.len() + 959) % 960 + 1) as u16;
        let end = [&stream.to_be_bytes()[..], &frames.to_be_bytes(), &tail.to_be_bytes(), &[0]].concat();
        self.device.lock().recording = false;
        self.report(10, &end).await;
    }

    /// Hold both side keys.
    pub async fn leave(&self) {
        self.report(4, &[1]).await;
        self.restart();
    }

    /// Whoever was connected has to begin again.
    pub fn restart(&self) {
        let d = &mut *self.device.lock();
        (d.owner, d.last, d.incoming) = (None, (0, OK), None);
        d.connection += 1;
    }

    pub async fn invite(&self) {
        let connection = self.device.lock().connection;
        self.send("127.0.0.1:32343".parse().unwrap(), 17, connection, 1, &[]).await;
    }

    // ------------------------------------------------------ what one sees

    pub fn lose(&self, one_of: usize) {
        self.device.lock().lose = one_of;
    }
    pub fn refresh(&self, time: Duration) {
        self.device.lock().refresh = time;
    }
    pub fn limit(&self, packets: u32) {
        self.device.lock().limit = packets;
    }
    pub fn is_taken(&self) -> bool {
        self.device.lock().owner.is_some()
    }
    pub fn name(&self) -> String {
        self.device.lock().name.clone()
    }
    /// All pictures so far; the last one is seen now.
    pub fn shown(&self) -> Vec<Vec<u8>> {
        self.device.lock().shown.clone()
    }
    pub fn sounds(&self) -> Vec<Sound> {
        self.device.lock().sounds.clone()
    }
    pub fn count(&self, kind: u8) -> usize {
        self.device.lock().kinds.get(&kind).copied().unwrap_or(0)
    }
    /// Another computer has the device.
    pub fn take_away(&self) {
        self.device.lock().owner = Some("127.0.0.1:9".parse().unwrap());
    }
}

impl Device {
    fn answer(
        &mut self, kind: u8, sequence: u32, body: &[u8], from: SocketAddr, then: &mut Vec<(Duration, u8, Vec<u8>)>,
    ) -> Option<Vec<u8>> {
        Some(match kind {
            2 if self.owner.is_some_and(|o| o != from) => vec![BUSY],
            2 => {
                assert_eq!(body.len(), 1 + body[0] as usize);
                self.owner = Some(from);
                self.name = String::from_utf8(body[1..].to_vec()).unwrap();
                vec![OK]
            }
            3 => {
                self.pings += 1;
                vec![OK]
            }
            4 => {
                self.owner = None;
                self.connection += 1;
                vec![OK]
            }
            5 if self.recording || Instant::now() < self.busy_until => vec![BUSY],
            5 => {
                assert_eq!((body.len(), body[0]), (3, 1), "one bit per pixel");
                self.incoming = Some((sequence, u16::from_be_bytes([body[1], body[2]]) as usize, BTreeMap::new()));
                vec![OK]
            }
            6 => {
                let (picture, size, blocks) = self.incoming.as_mut().filter(|i| i.0 == number(body, 0))?;
                blocks.insert(sequence, body[4..].to_vec());
                if blocks.values().map(Vec::len).sum::<usize>() == *size {
                    let packed: Vec<u8> = blocks.values().flatten().copied().collect();
                    let mut dots = Vec::new();
                    flate2::read::ZlibDecoder::new(&packed[..]).read_to_end(&mut dots).unwrap();
                    assert_eq!(dots.len(), 400 * 300 / 8);
                    then.push((self.refresh, 13, [&picture.to_be_bytes()[..], &[1, 0]].concat()));
                    self.arrived = *picture;
                    // The next one is accepted a moment before this one is
                    // complete.
                    self.busy_until = Instant::now() + self.refresh * 8 / 10;
                    self.shown.push(dots);
                    self.incoming = None;
                }
                return None;
            }
            7 => {
                let picture = number(body, 0);
                let (state, there) = match &self.incoming {
                    _ if self.arrived == picture => (2, u64::MAX),
                    Some((id, _, blocks)) if *id == picture => (1, blocks.keys().fold(0, |all, i| all | 1 << i)),
                    _ => (0, 0),
                };
                [&[OK, state][..], &there.to_be_bytes()].concat()
            }
            8 if self.recording => vec![BUSY],
            8 => {
                self.playing = sequence;
                self.sounds.push(Sound { volume: body[0], ..Default::default() });
                vec![OK]
            }
            9 => {
                assert!(body.len() > 4);
                let stream = number(body, 0);
                if stream == self.playing {
                    self.sounds.last_mut()?.packets.push((sequence, Instant::now(), body[4..].to_vec()));
                    if sequence + 1 >= self.limit {
                        self.playing = 0;
                        then.push((Duration::ZERO, 13, [&stream.to_be_bytes()[..], &[2, 6]].concat()));
                    }
                }
                return None;
            }
            10 | 11 => {
                let stream = number(body, 0);
                if stream == self.playing {
                    let sound = self.sounds.last_mut()?;
                    let first = sound.packets.first().map_or(Instant::now(), |p| p.1);
                    sound.stopped = kind == 11;
                    let mut left = Duration::ZERO;
                    if kind == 10 {
                        let frames = number(body, 4);
                        sound.end = Some((frames, u16::from_be_bytes([body[8], body[9]])));
                        left = (first + Duration::from_millis(60) * frames).saturating_duration_since(Instant::now());
                    }
                    self.playing = 0;
                    then.push((left, 13, [&stream.to_be_bytes()[..], &[2, 0]].concat()));
                }
                vec![OK]
            }
            15 => vec![OK, 73, 0, (-58i8) as u8],
            other => panic!("unexpected request {other}"),
        })
    }
}

// ----------------------------------------------------------- with a program

/// Settings with this device; `more` changes how it is used.
pub fn settings(note: &Note, show: &str, more: Value) -> Value {
    let mut own = json!({"address": note.address()});
    own.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    json!({"screens": [{"id": ID, "name": "", "show": show, "note4": own}], "cities": ["上海", "昆山"]})
}

pub async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !done().await {
        assert!(Instant::now() < end, "{what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Say something and wait until the answer is over. Returns every picture of
/// the conversation, however short it is.
pub async fn talk(b: &Bench, note: &Note, pcm: &[i16], missing: &[u32]) -> Vec<(String, String, String)> {
    let watching = async {
        until("the question is heard", async || b.core.conversation().is_some()).await;
        b.watch().await
    };
    tokio::join!(watching, note.say(pcm, missing)).0
}

/// The time is part of the pictures. A test that compares an earlier one with
/// a later one must not meet the change of the minute.
pub async fn within_a_minute(seconds: u64) {
    let left = 60 - paper_agent::localtime::now().second().clamp(0, 59) as u64;
    if left < seconds {
        tokio::time::sleep(Duration::from_secs(left + 1)).await;
    }
}

/// Wait until the device shows what it should.
pub async fn settled(b: &Bench, note: &Note) -> Vec<u8> {
    until("the device does not follow", async || {
        let (name, _) = b.core.show(ID).await;
        note.shown().last() == Some(&b.core.frames.dots(&name).1)
    })
    .await;
    note.shown().pop().unwrap()
}

pub async fn state(b: &Bench) -> Value {
    b.api("GET", "/api/state", Value::Null).await.1
}
