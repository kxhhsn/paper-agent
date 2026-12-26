//! PulseAudio protocol client, also spoken by PipeWire.
//!
//! One connection stays open for all streams and volume changes, so a volume
//! key acts immediately and nothing has to be launched. The connection is
//! made on first use and again after the sound server restarts.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::time::{Duration, SystemTime};

use log::{debug, warn};
use pulseaudio::protocol::{self, Command, CommandReply, Descriptor, DescriptorFlags, Prop};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;

use super::{Feed, Speaker, Spec, Use, Volume, VolumeKey, step};
use crate::util::{Fail, Res};

const ALL: u32 = u32::MAX;
const PATIENCE: Duration = Duration::from_secs(5);

type Reply = oneshot::Sender<Result<Vec<u8>, String>>;

enum Op {
    Call(Box<Command>, Reply),
    Attach {
        channel: u32,
        wanted: usize,
        frame: usize,
        feed: Arc<Feed>,
        done: watch::Sender<End>,
    },
    /// The feed has new samples or has ended.
    Pump(u32),
    Detach(u32),
    /// Sound that is recorded goes into a feed.
    Listen(u32, Arc<Feed>),
    Unlisten(u32),
    Incoming(Descriptor, Vec<u8>),
    Lost,
}

#[derive(Clone, Debug, PartialEq)]
enum End {
    Playing,
    Drained,
    Failed,
}

struct Playing {
    feed: Arc<Feed>,
    /// Bytes the server is ready to take.
    wanted: usize,
    /// Bytes of one sample for every channel.
    frame: usize,
    draining: bool,
    done: watch::Sender<End>,
}

#[derive(Clone)]
struct Handle {
    ops: mpsc::UnboundedSender<Op>,
    /// Protocol version both sides agreed on.
    version: Arc<AtomicU16>,
}

#[derive(Default)]
pub struct Server(tokio::sync::Mutex<Option<Handle>>);

pub struct Stream {
    handle: Handle,
    channel: u32,
    done: watch::Receiver<End>,
    stopped: AtomicBool,
}

/// Nobody hears what is played into this sink, so that it can be recorded and
/// sent to a NOTE4.
pub const QUIET: &str = "paper_agent_note4";

/// Sound of other programs on its way into a feed, until it is dropped.
pub struct Recording {
    handle: Handle,
    channel: u32,
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.handle.ops.send(Op::Unlisten(self.channel));
    }
}

/// Whether this program started another one, directly or not.
fn is_ours(process: u32) -> bool {
    let parent = |process: u32| -> Option<u32> {
        let text = std::fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
        // The name may contain anything, but it ends with the last bracket.
        text.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    };
    let mut above = parent(process);
    for _ in 0..8 {
        match above {
            Some(process) if process == std::process::id() => return true,
            Some(process) if process > 1 => above = parent(process),
            _ => return false,
        }
    }
    false
}

fn unavailable() -> Fail {
    Fail::Service("无法连接系统音频服务，请检查 PipeWire 或 PulseAudio。".into())
}

impl Handle {
    async fn call(&self, command: Command) -> Result<Vec<u8>, String> {
        let (tx, rx) = oneshot::channel();
        self.ops.send(Op::Call(Box::new(command), tx)).map_err(|_| "closed".to_string())?;
        match timeout(PATIENCE, rx).await {
            Ok(Ok(reply)) => reply,
            _ => Err("no reply".into()),
        }
    }

    async fn ask<R: CommandReply>(&self, command: Command) -> Result<R, String> {
        let raw = self.call(command).await?;
        let mut cursor = Cursor::new(&raw[..]);
        let version = self.version.load(Ordering::Relaxed);
        protocol::TagStructReader::new(&mut cursor, version).read().map_err(|e| e.to_string())
    }
}

impl Server {
    async fn handle(&self) -> Res<Handle> {
        let mut slot = self.0.lock().await;
        if let Some(handle) = slot.as_ref().filter(|h| !h.ops.is_closed()) {
            return Ok(handle.clone());
        }
        let handle = timeout(PATIENCE, connect()).await.map_err(|_| unavailable())?.map_err(|e| {
            // Some computers never have sound. Once is enough to know that.
            static TOLD: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());
            let mut told = TOLD.lock();
            if *told != e {
                warn!("音频服务连接失败：{e}");
                *told = e;
            }
            unavailable()
        })?;
        *slot = Some(handle.clone());
        Ok(handle)
    }

    pub async fn open(&self, spec: Spec, target: &str, purpose: Use, feed: Arc<Feed>) -> Res<Stream> {
        let handle = self.handle().await?;
        let frame = spec.channels as u32 * 4;
        let ms = |ms: u64| (spec.bytes_per_second() * ms / 1000) as u32 / frame * frame;
        let mut props = protocol::Props::new();
        let (name, role) = match purpose {
            Use::Music => (c"音乐", c"music"),
            Use::Speech => (c"语音播报", c"a11y"),
        };
        props.set(Prop::MediaName, name);
        props.set(Prop::MediaRole, role);
        let (length, before, request) = match purpose {
            Use::Music => (ms(1000), ms(100), ms(200)),
            Use::Speech => (ms(400), ms(60), ms(60)),
        };
        let params = protocol::PlaybackStreamParams {
            sample_spec: protocol::SampleSpec {
                format: protocol::SampleFormat::Float32Le,
                channels: spec.channels,
                sample_rate: spec.rate,
            },
            channel_map: if spec.channels == 1 { protocol::ChannelMap::mono() } else { protocol::ChannelMap::stereo() },
            sink_name: if target.is_empty() { None } else { CString::new(target).ok() },
            buffer_attr: protocol::stream::BufferAttr {
                max_length: ALL,
                target_length: length,
                pre_buffering: before,
                minimum_request_length: request,
                ..Default::default()
            },
            props,
            ..Default::default()
        };
        let reply: protocol::CreatePlaybackStreamReply =
            handle.ask(Command::CreatePlaybackStream(params)).await.map_err(|e| {
                debug!("create stream: {e}");
                Fail::Service(if target.is_empty() {
                    "音箱暂时无法使用，请检查系统的声音输出。".into()
                } else {
                    "找不到指定的音箱，请在“设置”里重新选择。".into()
                })
            })?;
        let (done, watch) = watch::channel(End::Playing);
        let channel = reply.channel;
        let (wanted, frame) = (reply.requested_bytes as usize, frame as usize);
        let attach = Op::Attach { channel, wanted, frame, feed, done };
        handle.ops.send(attach).map_err(|_| unavailable())?;
        Ok(Stream { handle, channel, done: watch, stopped: AtomicBool::new(false) })
    }

    pub async fn speakers(&self) -> Res<Vec<Speaker>> {
        let handle = self.handle().await?;
        let server: protocol::ServerInfo = handle.ask(Command::GetServerInfo).await.map_err(|_| unavailable())?;
        let sinks: Vec<protocol::SinkInfo> = handle.ask(Command::GetSinkInfoList).await.map_err(|_| unavailable())?;
        let default = server.default_sink_name.unwrap_or_default();
        Ok(sinks
            .iter()
            .filter(|sink| sink.name.to_bytes() != QUIET.as_bytes())
            .map(|sink| Speaker {
                name: sink.name.to_string_lossy().into_owned(),
                description: sink.description.as_deref().unwrap_or(&sink.name).to_string_lossy().into_owned(),
                default: sink.name == default,
            })
            .collect())
    }

    async fn quiet_sink(&self, handle: &Handle) -> Result<protocol::SinkInfo, String> {
        let query = protocol::GetSinkInfo { index: None, name: CString::new(QUIET).ok() };
        handle.ask(Command::GetSinkInfo(query)).await
    }

    /// Record what is played into the quiet sink, which is made if needed.
    pub async fn record(&self, spec: Spec, feed: Arc<Feed>) -> Res<Recording> {
        let failed = |e: String| {
            warn!("无法转接声音：{e}");
            Fail::Service("系统音频服务无法把网页播放器的声音转到 NOTE4，请改为由电脑播放。".into())
        };
        let handle = self.handle().await?;
        if self.quiet_sink(&handle).await.is_err() {
            let arguments = format!(
                "sink_name={QUIET} rate={} channels={} channel_map=mono sink_properties=device.description=NOTE4",
                spec.rate, spec.channels
            );
            let module = protocol::LoadModuleParams {
                name: c"module-null-sink".into(),
                arguments: CString::new(arguments).ok(),
            };
            handle.call(Command::LoadModule(module)).await.map_err(failed)?;
        }
        let mut props = protocol::Props::new();
        props.set(Prop::MediaName, c"NOTE4");
        let piece = (spec.bytes_per_second() * 20 / 1000) as u32;
        let params = protocol::RecordStreamParams {
            sample_spec: protocol::SampleSpec {
                format: protocol::SampleFormat::Float32Le,
                channels: spec.channels,
                sample_rate: spec.rate,
            },
            channel_map: protocol::ChannelMap::mono(),
            source_name: CString::new(format!("{QUIET}.monitor")).ok(),
            buffer_attr: protocol::stream::BufferAttr { max_length: ALL, fragment_size: piece, ..Default::default() },
            flags: protocol::stream::StreamFlags { adjust_latency: true, ..Default::default() },
            props,
            ..Default::default()
        };
        // The new sink may need a moment.
        let mut result = Err(String::new());
        for _ in 0..20 {
            result = handle.ask(Command::CreateRecordStream(params.clone())).await;
            if result.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let reply: protocol::CreateRecordStreamReply = result.map_err(failed)?;
        handle.ops.send(Op::Listen(reply.channel, feed)).map_err(|_| unavailable())?;
        Ok(Recording { handle, channel: reply.channel })
    }

    /// Let the pages this program shows be heard at another speaker; empty for
    /// the usual one.
    pub async fn route(&self, target: &str) -> Res<()> {
        let handle = self.handle().await?;
        let failed = |_| unavailable();
        let target = if target.is_empty() {
            let server: protocol::ServerInfo = handle.ask(Command::GetServerInfo).await.map_err(failed)?;
            server.default_sink_name.unwrap_or_default()
        } else {
            CString::new(target).unwrap_or_default()
        };
        let query = protocol::GetSinkInfo { index: None, name: Some(target.clone()) };
        let sink: protocol::SinkInfo = handle.ask(Command::GetSinkInfo(query)).await.map_err(failed)?;
        let inputs: Vec<protocol::SinkInputInfo> = handle.ask(Command::GetSinkInputInfoList).await.map_err(failed)?;
        for input in inputs.iter().filter(|input| input.sink_index != sink.index) {
            let process = input.props.get(Prop::ApplicationProcessId).and_then(|id| std::str::from_utf8(id).ok());
            let process = process.and_then(|id| id.trim_end_matches('\0').parse().ok());
            if process.is_some_and(is_ours) {
                let to = protocol::MoveStreamParams {
                    index: Some(input.index),
                    device_index: None,
                    device_name: Some(target.clone()),
                };
                handle.call(Command::MoveSinkInput(to)).await.map_err(failed)?;
            }
        }
        Ok(())
    }

    /// Leave nothing behind.
    pub async fn close(&self) {
        let Some(handle) = self.0.lock().await.clone().filter(|h| !h.ops.is_closed()) else { return };
        if let Ok(sink) = self.quiet_sink(&handle).await
            && let Some(module) = sink.owner_module_index
        {
            let _ = handle.call(Command::UnloadModule(module)).await;
        }
    }

    pub async fn volume(&self, key: VolumeKey) -> Res<Volume> {
        let handle = self.handle().await?;
        let fail = |_| Fail::Service("无法调整系统音量。".into());
        let sink = protocol::DEFAULT_SINK.to_owned();
        let query = protocol::GetSinkInfo { index: None, name: Some(sink.clone()) };
        let info: protocol::SinkInfo = handle.ask(Command::GetSinkInfo(query)).await.map_err(fail)?;
        let norm = protocol::Volume::NORM.as_u32() as f64;
        let old = info.cvolume.channels().iter().map(|v| v.as_u32()).max().unwrap_or(0) as f64 / norm;
        let (level, muted) = step(old, info.muted, key);
        if muted != info.muted {
            let sink = Some(sink.clone());
            let params = protocol::SetDeviceMuteParams { device_index: None, device_name: sink, mute: muted };
            handle.call(Command::SetSinkMute(params)).await.map_err(fail)?;
        }
        if level != old {
            let mut volume = protocol::ChannelVolume::empty();
            for channel in info.cvolume.channels() {
                let balance = if old > 0.0 { channel.as_u32() as f64 / norm / old } else { 1.0 };
                volume.push(protocol::Volume::from_u32_clamped((level * balance * norm).round() as u32));
            }
            let params = protocol::SetDeviceVolumeParams { device_index: None, device_name: Some(sink), volume };
            handle.call(Command::SetSinkVolume(params)).await.map_err(fail)?;
        }
        Ok(Volume { percent: (level * 100.0).round() as u32, muted })
    }
}

impl Stream {
    pub fn wake(&self) {
        let _ = self.handle.ops.send(Op::Pump(self.channel));
    }

    pub async fn pause(&self, cork: bool) -> Res<()> {
        let params = protocol::CorkStreamParams { channel: self.channel, cork };
        self.handle.call(Command::CorkPlaybackStream(params)).await.map(drop).map_err(|_| unavailable())
    }

    pub async fn heard(&self, spec: Spec) -> Option<Duration> {
        let params = protocol::LatencyParams { channel: self.channel, now: SystemTime::now() };
        let info: protocol::PlaybackLatency = self.handle.ask(Command::GetPlaybackLatency(params)).await.ok()?;
        let read = info.read_offset.max(0) as u64 * 1_000_000 / spec.bytes_per_second();
        Some(Duration::from_micros(read.saturating_sub(info.sink_usec)))
    }

    pub async fn finished(&self) -> Res<()> {
        let mut done = self.done.clone();
        let end = done.wait_for(|end| *end != End::Playing).await.map(|end| end.clone());
        match end {
            Ok(End::Drained) => Ok(()),
            _ => Err(Fail::Service("音箱播放失败。".into())),
        }
    }

    pub fn stop(&self) {
        if !self.stopped.swap(true, Ordering::Relaxed) {
            let _ = self.handle.ops.send(Op::Detach(self.channel));
        }
    }
}

/// Places a local sound server may listen, most specific first.
fn sockets() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty());
    let mut list = Vec::new();
    for server in std::env::var("PULSE_SERVER").unwrap_or_default().split_whitespace() {
        let path = server.rsplit('}').next().unwrap_or(server);
        let path = path.strip_prefix("unix:").unwrap_or(path);
        if path.starts_with('/') {
            list.push(PathBuf::from(path));
        }
    }
    list.extend(env("PULSE_RUNTIME_PATH").map(|p| p.join("native")));
    list.extend(env("XDG_RUNTIME_DIR").map(|p| p.join("pulse/native")));
    // SAFETY: getuid has no preconditions.
    list.push(PathBuf::from(format!("/run/user/{}/pulse/native", unsafe { libc::getuid() })));
    list
}

async fn connect() -> Result<Handle, String> {
    let cookie = pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    let mut socket = Err("no sound server socket found".to_string());
    for path in sockets() {
        socket = UnixStream::connect(&path).await.map_err(|e| format!("{}: {e}", path.display()));
        if socket.is_ok() {
            break;
        }
    }
    let socket = socket?;
    let (reader, writer) = socket.into_split();
    let (ops, queue) = mpsc::unbounded_channel();
    let version = Arc::new(AtomicU16::new(protocol::MAX_VERSION));
    tokio::spawn(read(reader, ops.clone()));
    tokio::spawn(run(writer, queue, version.clone()));
    let handle = Handle { ops, version };
    let auth =
        protocol::AuthParams { version: protocol::MAX_VERSION, supports_shm: false, supports_memfd: false, cookie };
    let reply: protocol::AuthReply = handle.ask(Command::Auth(auth)).await?;
    handle.version.store(reply.version.min(protocol::MAX_VERSION), Ordering::Relaxed);
    debug!("sound server speaks protocol {}", reply.version);
    let mut props = protocol::Props::new();
    props.set(Prop::ApplicationName, c"Paper Agent");
    props.set(Prop::ApplicationId, c"paper-agent");
    props.set(Prop::ApplicationIconName, c"paper-agent");
    let pid = CString::new(std::process::id().to_string()).unwrap_or_default();
    props.set::<&CStr>(Prop::ApplicationProcessId, &pid);
    let _: protocol::SetClientNameReply = handle.ask(Command::SetClientName(props)).await?;
    Ok(handle)
}

async fn read(mut socket: OwnedReadHalf, ops: mpsc::UnboundedSender<Op>) {
    let mut head = [0u8; protocol::DESCRIPTOR_SIZE];
    loop {
        if socket.read_exact(&mut head).await.is_err() {
            break;
        }
        let Ok(desc) = protocol::read_descriptor(&mut Cursor::new(&head[..])) else { break };
        if desc.length as usize > protocol::MAX_MEMBLOCKQ_LENGTH {
            break;
        }
        let mut body = vec![0; desc.length as usize];
        if socket.read_exact(&mut body).await.is_err() || ops.send(Op::Incoming(desc, body)).is_err() {
            break;
        }
    }
    let _ = ops.send(Op::Lost);
}

struct Link {
    socket: OwnedWriteHalf,
    version: Arc<AtomicU16>,
    seq: u32,
    buffer: Vec<u8>,
    waiting: HashMap<u32, Reply>,
    /// Requests of a drain, answered once the last sample was played.
    drains: HashMap<u32, u32>,
    streams: HashMap<u32, Playing>,
    /// Requests that arrived before the stream was attached.
    early: HashMap<u32, usize>,
    /// Where recorded sound goes.
    listening: HashMap<u32, Arc<Feed>>,
}

async fn run(socket: OwnedWriteHalf, mut queue: mpsc::UnboundedReceiver<Op>, version: Arc<AtomicU16>) {
    let mut link = Link {
        socket,
        version,
        seq: 0,
        buffer: Vec::new(),
        waiting: HashMap::new(),
        drains: HashMap::new(),
        streams: HashMap::new(),
        early: HashMap::new(),
        listening: HashMap::new(),
    };
    while let Some(op) = queue.recv().await {
        if link.handle(op).await.is_err() {
            break;
        }
    }
    for playing in link.streams.values() {
        playing.feed.close();
        let _ = playing.done.send(End::Failed);
    }
}

impl Link {
    async fn send(&mut self, command: &Command) -> std::io::Result<u32> {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        self.buffer.clear();
        let version = self.version.load(Ordering::Relaxed);
        protocol::encode_command_message(&mut self.buffer, seq, command, version).map_err(std::io::Error::other)?;
        self.socket.write_all(&self.buffer).await?;
        Ok(seq)
    }

    async fn handle(&mut self, op: Op) -> std::io::Result<()> {
        match op {
            Op::Call(command, reply) => {
                let seq = self.send(&command).await?;
                self.waiting.insert(seq, reply);
            }
            Op::Attach { channel, wanted, frame, feed, done } => {
                let wanted = wanted + self.early.remove(&channel).unwrap_or(0);
                self.streams.insert(channel, Playing { feed, wanted, frame, draining: false, done });
                self.pump(channel).await?;
            }
            Op::Pump(channel) => self.pump(channel).await?,
            Op::Detach(channel) => {
                if self.streams.remove(&channel).is_some() {
                    self.send(&Command::DeletePlaybackStream(channel)).await?;
                }
            }
            Op::Listen(channel, feed) => drop(self.listening.insert(channel, feed)),
            Op::Unlisten(channel) => {
                if self.listening.remove(&channel).is_some() {
                    self.send(&Command::DeleteRecordStream(channel)).await?;
                }
            }
            Op::Incoming(desc, body) => {
                if desc.channel == ALL {
                    self.receive(&body).await?;
                } else if let Some(feed) = self.listening.get(&desc.channel) {
                    // What has no room is late already.
                    let _ = feed.offer(&body);
                }
            }
            Op::Lost => return Err(std::io::ErrorKind::ConnectionAborted.into()),
        }
        Ok(())
    }

    async fn receive(&mut self, body: &[u8]) -> std::io::Result<()> {
        let mut cursor = Cursor::new(body);
        let (seq, command) = match Command::read_tag_prefixed(&mut cursor, self.version.load(Ordering::Relaxed)) {
            Ok(message) => message,
            Err(e) => {
                debug!("unreadable message from the sound server: {e}");
                return Ok(());
            }
        };
        match command {
            Command::Reply | Command::Error(_) => {
                let error = match command {
                    Command::Error(e) => Some(format!("{e:?}")),
                    _ => None,
                };
                if let Some(reply) = self.waiting.remove(&seq) {
                    let rest = body[cursor.position() as usize..].to_vec();
                    let _ = reply.send(error.map_or(Ok(rest), Err));
                } else if let Some(channel) = self.drains.remove(&seq)
                    && let Some(playing) = self.streams.get(&channel)
                {
                    let _ = playing.done.send(if error.is_none() { End::Drained } else { End::Failed });
                }
            }
            Command::Request(protocol::Request { channel, length }) => {
                match self.streams.get_mut(&channel) {
                    Some(playing) => playing.wanted += length as usize,
                    None => *self.early.entry(channel).or_default() += length as usize,
                }
                self.pump(channel).await?;
            }
            Command::RecordStreamKilled(channel) => drop(self.listening.remove(&channel)),
            Command::PlaybackStreamKilled(channel) => {
                if let Some(playing) = self.streams.remove(&channel) {
                    playing.feed.close();
                    let _ = playing.done.send(End::Failed);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Hand over as much as the server asked for and the feed can provide.
    async fn pump(&mut self, channel: u32) -> std::io::Result<()> {
        loop {
            let Some(playing) = self.streams.get_mut(&channel) else { return Ok(()) };
            if playing.draining {
                return Ok(());
            }
            self.buffer.clear();
            self.buffer.resize(protocol::DESCRIPTOR_SIZE, 0);
            // Whole frames only, but every one the server waits for: it does not
            // ask again before it got them. Blocks stay below its size limit.
            let limit = playing.wanted.min(64 * 1024) / playing.frame * playing.frame;
            let finished = playing.feed.take(limit, &mut self.buffer);
            let count = self.buffer.len() - protocol::DESCRIPTOR_SIZE;
            playing.wanted -= count;
            if finished {
                playing.draining = true;
            }
            if count > 0 {
                let desc = Descriptor { length: count as u32, channel, offset: 0, flags: DescriptorFlags::empty() };
                let head = (&mut self.buffer[..protocol::DESCRIPTOR_SIZE]).try_into().expect("fixed size");
                protocol::encode_descriptor(head, &desc);
                self.socket.write_all(&self.buffer).await?;
            }
            if finished {
                let seq = self.send(&Command::DrainPlaybackStream(channel)).await?;
                self.drains.insert(seq, channel);
                return Ok(());
            }
            if count == 0 {
                return Ok(());
            }
        }
    }
}
