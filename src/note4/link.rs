//! One takeover of a device: requests that are repeated until they are
//! answered, pictures, and what the device reports.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use log::debug;
use parking_lot::Mutex;
use tokio::net::UdpSocket;
use tokio::sync::{Mutex as Turn, mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::find::Found;
use super::sound::Recording;
use super::wire::{self, *};

/// The device gives up a computer that was silent for 15 seconds, and so does
/// this side.
const PING_EVERY: Duration = Duration::from_secs(5);
const SILENCE: Duration = Duration::from_secs(15);
/// Time before a request is repeated for the first time, and at most.
const FIRST_PAUSE: Duration = Duration::from_millis(300);
const LONGEST_PAUSE: Duration = Duration::from_millis(1500);
/// How long it may take to answer a request that changes something.
const PATIENCE: Duration = Duration::from_secs(12);
const BLOCK: usize = 1024;

/// Why something did not work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It is doing something else, so try again soon.
    Busy,
    Refused,
    Silent,
    /// This takeover is over.
    Gone,
}

/// Why a takeover ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    /// Somebody pressed the keys for that on the device.
    Left,
    /// The device cannot be reached any more, or had to end it.
    Lost,
    /// This side ended it.
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Confirm,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A key came up, and whether it was held for a second.
    Key(Key, bool),
    /// Somebody talks into the device.
    Listening,
    /// What was said as 16 kHz 16-bit samples, or nothing.
    Heard(Option<Vec<u8>>),
    Gone(Gone),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub battery: Option<u8>,
    pub signal: Option<i32>,
}

/// Requests that wait for their answer, by kind and number.
type Waiting = HashMap<(u8, u32), oneshot::Sender<Vec<u8>>>;

pub struct Link {
    socket: UdpSocket,
    connection: u64,
    waiting: Mutex<Waiting>,
    /// Requests that change something go one after another.
    turn: Turn<()>,
    changes: AtomicU32,
    questions: AtomicU32,
    /// The device takes neither pictures nor sound meanwhile.
    recording: watch::Sender<bool>,
    /// The last picture that arrived there but was not shown.
    spoiled: watch::Sender<u32>,
    /// The last sound that ended, and why.
    played: watch::Sender<(u32, u8)>,
    gone: watch::Sender<Option<Gone>>,
}

/// Gives the device back when it is dropped.
pub struct Connection {
    pub link: Arc<Link>,
    pub events: mpsc::Receiver<Event>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.link.leave();
    }
}

impl Connection {
    /// Take over a device that was found free a moment ago. `name` is shown
    /// there until the first picture arrives.
    pub async fn open(found: &Found, name: &str) -> Result<Self, Trouble> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.map_err(|_| Trouble::Silent)?;
        socket.connect(found.place).await.map_err(|_| Trouble::Silent)?;
        let link = Arc::new(Link {
            socket,
            connection: found.connection,
            waiting: Mutex::default(),
            turn: Turn::new(()),
            changes: AtomicU32::new(0),
            questions: AtomicU32::new(0),
            recording: watch::Sender::new(false),
            spoiled: watch::Sender::new(0),
            played: watch::Sender::new((0, 0)),
            gone: watch::Sender::new(None),
        });
        let (sender, events) = mpsc::channel(64);
        tokio::spawn(Listener::new(link.clone(), sender).run());
        let connection = Self { link, events };
        let mut end = name.len().min(48);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        let mut body = vec![end as u8];
        body.extend(&name.as_bytes()[..end]);
        connection.link.change(CONNECT, &body).await?;
        tokio::spawn(connection.link.clone().keep_alive());
        Ok(connection)
    }
}

impl Link {
    pub fn is_open(&self) -> bool {
        self.gone.borrow().is_none()
    }

    fn end(&self, why: Gone) {
        self.gone.send_if_modified(|gone| {
            let first = gone.is_none();
            *gone = gone.or(Some(why));
            first
        });
    }

    /// Repeat a request until it is answered.
    async fn ask(&self, kind: u8, sequence: u32, body: &[u8], patience: Duration) -> Result<Vec<u8>, Trouble> {
        let raw = encode(kind, self.connection, sequence, &[body]);
        let (sender, mut answer) = oneshot::channel();
        {
            let mut waiting = self.waiting.lock();
            // Somebody may have stopped waiting.
            waiting.retain(|_, sender| !sender.is_closed());
            waiting.insert((kind, sequence), sender);
        }
        let mut gone = self.gone.subscribe();
        let end = Instant::now() + patience;
        let mut pause = FIRST_PAUSE;
        loop {
            // A lost packet and one that could not be sent are the same.
            let _ = self.socket.send(&raw).await;
            tokio::select! {
                biased;
                body = &mut answer => {
                    let body = body.map_err(|_| Trouble::Gone)?;
                    return match body.first() {
                        Some(&wire::OK) => Ok(body),
                        Some(&BUSY) => Err(Trouble::Busy),
                        Some(&STALE) => Err(Trouble::Gone),
                        _ => Err(Trouble::Refused),
                    };
                }
                _ = gone.wait_for(Option::is_some) => return Err(Trouble::Gone),
                _ = sleep_until((Instant::now() + pause).min(end)) => {}
            }
            if Instant::now() >= end {
                return Err(Trouble::Silent);
            }
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    /// Request a change and return its number. The device refuses one that is
    /// older than the last, so they may not overtake each other.
    async fn change(&self, kind: u8, body: &[u8]) -> Result<u32, Trouble> {
        let _turn = self.turn.lock().await;
        let sequence = self.changes.fetch_add(1, Ordering::Relaxed) + 1;
        self.ask(kind, sequence, body, PATIENCE).await.map(|_| sequence)
    }

    async fn question(&self, kind: u8, body: &[u8], patience: Duration) -> Result<Vec<u8>, Trouble> {
        let sequence = self.questions.fetch_add(1, Ordering::Relaxed) + 1;
        self.ask(kind, sequence, body, patience).await
    }

    pub async fn status(&self) -> Option<Status> {
        let body = self.question(STATUS, &[], Duration::from_secs(5)).await.ok()?;
        let signal = *body.get(3)? as i8 as i32;
        Some(Status { battery: Some(body[1]).filter(|b| *b <= 100), signal: Some(signal).filter(|s| *s < 0) })
    }

    // ------------------------------------------------------------- pictures

    /// Hand over a whole picture, one bit per pixel. Returns its number as
    /// soon as it is there; it is seen about a second later.
    pub async fn show(&self, dots: &[u8]) -> Result<u32, Trouble> {
        let mut encoder = ZlibEncoder::new(Vec::with_capacity(4096), Compression::new(6));
        encoder.write_all(dots).expect("writing to memory");
        let packed = encoder.finish().expect("writing to memory");
        let blocks: Vec<&[u8]> = packed.chunks(BLOCK).collect();
        let all = u64::MAX.checked_shr(64 - blocks.len() as u32).ok_or(Trouble::Refused)?;
        let [high, low] = (packed.len() as u16).to_be_bytes();
        let begun = Instant::now();
        let picture = self.change(IMAGE_BEGIN, &[1, high, low]).await?;
        let mut there = 0;
        let end = Instant::now() + SILENCE;
        while Instant::now() < end {
            for (i, block) in blocks.iter().enumerate().filter(|(i, _)| there >> i & 1 == 0) {
                let raw = encode(IMAGE_DATA, self.connection, i as u32, &[&picture.to_be_bytes(), block]);
                let _ = self.socket.send(&raw).await;
                sleep(Duration::from_millis(2)).await;
            }
            match self.question(IMAGE_STATUS, &picture.to_be_bytes(), Duration::from_secs(2)).await {
                Ok(body) => {
                    there |= long(&body, 2);
                    match body.get(1) {
                        Some(4) => return Err(Trouble::Refused),
                        // It is being shown, or was shown already.
                        Some(2 | 3) => {}
                        _ if there & all == all => {}
                        _ => continue,
                    }
                    debug!("NOTE4: picture {picture}, {} bytes, there after {:?}", packed.len(), begun.elapsed());
                    return Ok(picture);
                }
                Err(Trouble::Silent | Trouble::Busy) => {}
                Err(trouble) => return Err(trouble),
            }
        }
        Err(Trouble::Silent)
    }

    /// The number of the last picture that arrived but was not shown.
    pub fn spoiled(&self) -> watch::Receiver<u32> {
        self.spoiled.subscribe()
    }

    pub fn recording(&self) -> watch::Receiver<bool> {
        self.recording.subscribe()
    }

    // ---------------------------------------------------------------- sound

    pub(super) async fn begin_sound(&self, volume: u8) -> Result<u32, Trouble> {
        self.change(AUDIO_BEGIN, &[volume.min(100)]).await
    }

    pub(super) async fn send_sound(&self, stream: u32, frame: u32, packet: &[u8]) {
        let _ = self.socket.send(&encode(AUDIO_DATA, self.connection, frame, &[&stream.to_be_bytes(), packet])).await;
    }

    /// No more sound follows; only so many samples of the last packet count.
    pub(super) async fn end_sound(&self, stream: u32, frames: u32, samples: u16) -> Result<(), Trouble> {
        let body = [&stream.to_be_bytes()[..], &frames.to_be_bytes(), &samples.to_be_bytes(), &[0]].concat();
        self.change(AUDIO_END, &body).await.map(drop)
    }

    pub(super) async fn stop_sound(&self, stream: u32) {
        // This may not wait for its turn behind another request.
        let sequence = self.changes.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.ask(AUDIO_STOP, sequence, &stream.to_be_bytes(), Duration::from_secs(3)).await;
    }

    pub(super) fn played(&self) -> watch::Receiver<(u32, u8)> {
        self.played.subscribe()
    }

    // ----------------------------------------------------------------- end

    /// Give the device back and wait until it knows.
    pub async fn close(&self) {
        if self.is_open() {
            let sequence = self.changes.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = self.ask(CLOSE, sequence, &[0], Duration::from_millis(1200)).await;
            self.end(Gone::Closed);
        }
    }

    /// The same without waiting. If this gets lost, the device notices that
    /// nobody is there.
    fn leave(&self) {
        if self.is_open() {
            let sequence = self.changes.fetch_add(1, Ordering::Relaxed) + 1;
            for _ in 0..2 {
                let _ = self.socket.try_send(&encode(CLOSE, self.connection, sequence, &[&[0]]));
            }
            self.end(Gone::Closed);
        }
    }

    async fn keep_alive(self: Arc<Self>) {
        let mut heard = Instant::now();
        for sequence in 1.. {
            let begun = Instant::now();
            match self.ask(PING, sequence, &[], PING_EVERY).await {
                Ok(_) => heard = Instant::now(),
                Err(Trouble::Gone) => return,
                Err(_) if heard.elapsed() >= SILENCE => return self.end(Gone::Lost),
                Err(_) => {}
            }
            sleep_until(begun + PING_EVERY).await;
        }
    }

    // -------------------------------------------------------------- reports
}
/// Hears what the device sends by itself.
struct Listener {
    link: Arc<Link>,
    events: mpsc::Sender<Event>,
    /// Reports are repeated until their confirmation arrives.
    seen: VecDeque<(u8, u32)>,
    recording: Option<Recording>,
    last_recording: u32,
    /// When to give up, because the device does not know this takeover.
    stale: Option<Instant>,
}

impl Listener {
    fn new(link: Arc<Link>, events: mpsc::Sender<Event>) -> Self {
        Self { link, events, seen: VecDeque::new(), recording: None, last_recording: 0, stale: None }
    }

    fn report(&self, event: Event) {
        let _ = self.events.try_send(event);
    }

    async fn run(mut self) {
        let mut buffer = [0u8; LONGEST];
        let mut gone = self.link.gone.subscribe();
        while gone.borrow().is_none() {
            let far = Instant::now() + PING_EVERY;
            let due = self.recording.as_ref().map_or(far, Recording::due).min(self.stale.unwrap_or(far));
            tokio::select! {
                _ = async { drop(gone.wait_for(Option::is_some).await) } => break,
                _ = sleep_until(due) => {}
                received = self.link.socket.recv(&mut buffer) => match received {
                    Ok(size) => self.packet(&buffer[..size]).await,
                    // Nobody listens there at the moment. If that does not
                    // change, the pings will notice.
                    Err(_) => sleep(Duration::from_millis(50)).await,
                },
            }
            let now = Instant::now();
            if let Some(done) = self.recording.take_if(|r| r.due() <= now) {
                self.last_recording = done.stream;
                self.link.recording.send_replace(false);
                // Minutes of sound take a moment.
                let sound = tokio::task::spawn_blocking(move || done.samples()).await;
                self.report(Event::Heard(sound.unwrap_or_default()));
            }
            if self.stale.is_some_and(|at| at <= now) {
                self.link.end(Gone::Lost);
            }
        }
        if self.recording.is_some() {
            self.report(Event::Heard(None));
        }
        self.link.recording.send_replace(false);
        let why = self.link.gone.borrow().unwrap_or(Gone::Lost);
        // The last word may wait for its turn.
        let _ = timeout(Duration::from_secs(5), self.events.send(Event::Gone(why))).await;
    }

    async fn packet(&mut self, data: &[u8]) {
        let link = self.link.clone();
        let packet = decode(data).filter(|p| p.connection == link.connection);
        let Some(Packet { kind, sequence, body, .. }) = packet else { return };
        if kind & ANSWER != 0 {
            if body.first() == Some(&STALE) {
                // The reason may still be on its way.
                self.stale.get_or_insert(Instant::now() + Duration::from_millis(1500));
            }
            if let Some(waiting) = link.waiting.lock().remove(&(kind & !ANSWER, sequence)) {
                let _ = waiting.send(body.to_vec());
            }
            return;
        }
        if matches!(kind, KEY | RESULT | CLOSE | AUDIO_BEGIN | AUDIO_END) {
            let _ = link.socket.send(&encode(kind | ANSWER, link.connection, sequence, &[&[wire::OK]])).await;
            if self.seen.contains(&(kind, sequence)) {
                return;
            }
            self.seen.push_back((kind, sequence));
            if self.seen.len() > 64 {
                self.seen.pop_front();
            }
        }
        match (kind, body) {
            (CLOSE, _) => link.end(if body.first() == Some(&1) { Gone::Left } else { Gone::Lost }),
            (KEY, &[key @ 1..=3, action @ 1..=2]) => {
                let key = [Key::Up, Key::Down, Key::Confirm][key as usize - 1];
                self.report(Event::Key(key, action == 2));
            }
            (RESULT, &[_, _, _, _, 1, reason]) => {
                debug!("NOTE4: picture {} ended with {reason}", number(body, 0));
                if reason != 0 {
                    link.spoiled.send_replace(number(body, 0));
                }
            }
            (RESULT, &[_, _, _, _, 2, reason]) => {
                link.played.send_replace((number(body, 0), reason));
            }
            (AUDIO_BEGIN | AUDIO_DATA | AUDIO_END, _) => self.sound(kind, sequence, body),
            _ => {}
        }
    }

    /// A part of what somebody says into the device.
    fn sound(&mut self, kind: u8, sequence: u32, body: &[u8]) {
        let stream = if kind == AUDIO_BEGIN { sequence } else { number(body, 0) };
        if stream <= self.last_recording {
            return;
        }
        if self.recording.as_ref().is_none_or(|r| r.stream < stream) {
            if self.recording.take().is_some() {
                self.report(Event::Heard(None));
            }
            // The key came up before the microphone was on.
            if kind == AUDIO_END && number(body, 4) == 0 {
                self.last_recording = stream;
                self.link.recording.send_replace(false);
                return;
            }
            self.recording = Some(Recording::new(stream));
            self.link.recording.send_replace(true);
            self.report(Event::Listening);
        }
        let Some(now) = self.recording.as_mut().filter(|r| r.stream == stream) else { return };
        match kind {
            AUDIO_DATA => now.push(sequence, &body[4..]),
            AUDIO_END => now.finish(number(body, 4), (number(body, 6) & 0xffff) as usize),
            _ => {}
        }
        if now.is_too_long() {
            now.finish(u32::MAX, usize::MAX);
            let link = self.link.clone();
            tokio::spawn(async move { link.stop_sound(stream).await });
        }
    }
}
