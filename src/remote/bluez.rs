//! Connection to the remote through BlueZ.
//!
//! The remote sleeps most of the time and connects by itself when a key is
//! pressed. Instead of trying again and again, this waits for BlueZ to report
//! the connection.

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd as StdFd};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use log::{debug, info};
use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, Message, MessageStream, Proxy};

use super::atvv::{self, Event, Receiver};
use super::{Paired, Signal};
use crate::util::{Fail, Res};

const BLUEZ: &str = "org.bluez";
const DEVICE: &str = "org.bluez.Device1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";
const BATTERY: &str = "org.bluez.Battery1";
/// Services of devices with keys, over classic Bluetooth and Low Energy.
const KEYS: [&str; 2] = ["00001124-0000-1000-8000-00805f9b34fb", "00001812-0000-1000-8000-00805f9b34fb"];
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// How often to ask an absent remote, in case it does not call by itself.
const ASK_AGAIN: Duration = Duration::from_secs(60);

type Properties = HashMap<String, OwnedValue>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

fn text(properties: &Properties, name: &str) -> String {
    properties.get(name).and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").to_string()
}

fn flag(properties: &Properties, name: &str) -> bool {
    properties.get(name).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn list(properties: &Properties, name: &str) -> Vec<String> {
    properties.get(name).and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default()
}

/// Whether a device has one of these services.
fn offers(device: &Properties, services: &[&str]) -> bool {
    list(device, "UUIDs").iter().any(|u| services.iter().any(|s| u.eq_ignore_ascii_case(s)))
}

async fn objects(bus: &Connection) -> zbus::Result<Objects> {
    let manager = Proxy::new(bus, BLUEZ, "/", "org.freedesktop.DBus.ObjectManager").await?;
    manager.call("GetManagedObjects", &()).await
}

pub async fn paired() -> Res<Vec<Paired>> {
    let failed = |e: zbus::Error| {
        // Computers without a desktop often have no Bluetooth service at all.
        let none = matches!(&e, zbus::Error::MethodError(name, ..) if name.ends_with("ServiceUnknown"));
        let missing = "系统中没有蓝牙服务。使用蓝牙遥控器需要蓝牙适配器与 BlueZ（bluez 软件包）。";
        Fail::Service(if none { missing } else { "无法读取蓝牙设备，请确认系统蓝牙已打开。" }.into())
    };
    let bus = Connection::system().await.map_err(failed)?;
    let mut found: Vec<Paired> = timeout(Duration::from_secs(5), objects(&bus))
        .await
        .map_err(|_| failed(zbus::Error::Failure("timeout".into())))?
        .map_err(failed)?
        .values()
        .filter_map(|interfaces| interfaces.get(DEVICE))
        // Not headphones and telephones.
        .filter(|device| flag(device, "Paired") && (offers(device, &[atvv::SERVICE]) || offers(device, &KEYS)))
        .map(|device| {
            let voice = offers(device, &[atvv::SERVICE]);
            Paired {
                address: text(device, "Address"),
                name: Some(text(device, "Alias")).filter(|n| !n.is_empty()).unwrap_or_else(|| text(device, "Name")),
                connected: flag(device, "Connected"),
                voice,
                keyboard: !voice && matches!(&*text(device, "Icon"), "input-keyboard" | "input-mouse"),
            }
        })
        .collect();
    found.sort_by(|a, b| b.voice.cmp(&a.voice).then_with(|| a.name.cmp(&b.name)));
    Ok(found)
}

pub async fn run(address: &str, signals: &mpsc::Sender<Signal>) {
    loop {
        if let Err(e) = serve(address, signals).await {
            debug!("bluetooth: {e}");
        }
        if signals.send(Signal::Connection("蓝牙不可用")).await.is_err() {
            return;
        }
        sleep(Duration::from_secs(5)).await;
    }
}

/// Follow the device for as long as the connection to BlueZ lasts.
async fn serve(address: &str, signals: &mpsc::Sender<Signal>) -> zbus::Result<()> {
    let bus = Connection::system().await?;
    let mut changes = changes(&bus).await?;
    let mut asked: Option<Instant> = None;
    loop {
        let all = objects(&bus).await?;
        let device = all.iter().find(|(_, interfaces)| {
            interfaces
                .get(DEVICE)
                .is_some_and(|d| text(d, "Address").eq_ignore_ascii_case(address) && flag(d, "Paired"))
        });
        let Some((path, interfaces)) = device else {
            send(signals, Signal::Connection("未配对")).await?;
            wait(&mut changes, |_| true, Duration::from_secs(30)).await?;
            continue;
        };
        let properties = &interfaces[DEVICE];
        let path = path.clone();
        if !flag(properties, "Connected") || !flag(properties, "ServicesResolved") {
            let state = if flag(properties, "Connected") { "正在连接" } else { "等待唤醒" };
            send(signals, Signal::Connection(state)).await?;
            if !flag(properties, "Connected") && asked.is_none_or(|t| t.elapsed() > ASK_AGAIN) {
                asked = Some(Instant::now());
                let (bus, path) = (bus.clone(), path.clone());
                // The answer arrives as a property change like any connection.
                tokio::spawn(async move {
                    if let Ok(device) = Proxy::new(&bus, BLUEZ, path, DEVICE).await {
                        let _ = timeout(Duration::from_secs(20), device.call_method("Connect", &())).await;
                    }
                });
            }
            let here = path.as_str().to_string();
            wait(&mut changes, |m| m.header().path().is_some_and(|p| p.as_str() == here), ASK_AGAIN).await?;
            continue;
        }
        let battery = interfaces.get(BATTERY).and_then(|b| b.get("Percentage")).and_then(|v| u8::try_from(v).ok());
        send(signals, Signal::Battery(battery)).await?;
        if !offers(properties, &[atvv::SERVICE]) {
            // Its keys work without this connection.
            send(signals, Signal::Connection(super::NO_VOICE)).await?;
            let here = path.as_str().to_string();
            wait(&mut changes, |m| m.header().path().is_some_and(|p| p.as_str() == here), ASK_AGAIN).await?;
            continue;
        }
        match talk(&bus, &path, &all, &mut changes, signals).await {
            Ok(()) => {}
            Err(e) => {
                info!("遥控器语音连接中断：{e}");
                send(signals, Signal::Connection("正在重连")).await?;
                sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

async fn send(signals: &mpsc::Sender<Signal>, signal: Signal) -> zbus::Result<()> {
    signals.send(signal).await.map_err(|_| zbus::Error::Failure("receiver gone".into()))
}

/// Property changes of all Bluetooth objects.
async fn changes(bus: &Connection) -> zbus::Result<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(BLUEZ)?
        .interface(PROPERTIES)?
        .member("PropertiesChanged")?
        .build();
    MessageStream::for_match_rule(rule, bus, Some(256)).await
}

async fn wait(changes: &mut MessageStream, wanted: impl Fn(&Message) -> bool, longest: Duration) -> zbus::Result<()> {
    let found = async {
        loop {
            let message = changes.next().await.ok_or_else(|| zbus::Error::Failure("bus closed".into()))??;
            if wanted(&message) {
                return Ok(());
            }
        }
    };
    timeout(longest, found).await.unwrap_or(Ok(()))
}

struct Characteristic<'a> {
    proxy: Proxy<'a>,
    path: String,
    flags: Vec<String>,
}

async fn characteristic<'a>(
    bus: &Connection, device: &str, all: &Objects, uuid: &str,
) -> zbus::Result<Characteristic<'a>> {
    let found = all.iter().find_map(|(path, interfaces)| {
        let c = interfaces.get(CHARACTERISTIC)?;
        (path.as_str().starts_with(device) && text(c, "UUID").eq_ignore_ascii_case(uuid)).then_some((path, c))
    });
    let (path, properties) = found.ok_or_else(|| zbus::Error::Failure("remote has no voice service".into()))?;
    Ok(Characteristic {
        proxy: Proxy::new(bus, BLUEZ, path.clone(), CHARACTERISTIC).await?,
        path: path.to_string(),
        flags: list(properties, "Flags"),
    })
}

/// Notifications of one characteristic. BlueZ can hand over a socket, which
/// spares the message bus several hundred packets a second; older versions
/// report every packet as a property change.
enum Source {
    Socket(AsyncFd<StdFd>),
    Bus(String),
}

impl Source {
    async fn open(c: &Characteristic<'_>) -> zbus::Result<Self> {
        let options: HashMap<&str, Value> = HashMap::new();
        let answer: zbus::Result<(OwnedFd, u16)> = c.proxy.call("AcquireNotify", &(options,)).await;
        match answer {
            Ok((fd, _)) => {
                let fd: StdFd = fd.into();
                // SAFETY: changing the flags of a descriptor owned here.
                unsafe {
                    let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
                    libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
                }
                // SAFETY: the descriptor is owned and never replaced.
                let fd = unsafe { AsyncFd::register(fd) }.map_err(io::Error::from)?;
                Ok(Self::Socket(fd))
            }
            Err(e) => {
                debug!("AcquireNotify: {e}");
                c.proxy.call_method("StartNotify", &()).await?;
                Ok(Self::Bus(c.path.clone()))
            }
        }
    }

    /// The next packet; waits forever when packets arrive over the bus.
    async fn packet(&self) -> io::Result<Vec<u8>> {
        let Self::Socket(fd) = self else { return std::future::pending().await };
        loop {
            let mut ready = fd.readable().await?;
            let mut buffer = [0u8; 600];
            let read = ready.try_io(|fd| {
                // SAFETY: reading into a buffer of the given length.
                let n = unsafe { libc::read(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
                if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
            });
            match read {
                Ok(Ok(0)) => return Err(io::ErrorKind::ConnectionAborted.into()),
                Ok(result) => return result.map(|n| buffer[..n].to_vec()),
                Err(_) => {}
            }
        }
    }

    fn matches(&self, message: &Message) -> Option<Vec<u8>> {
        let Self::Bus(path) = self else { return None };
        if message.header().path().is_none_or(|p| p.as_str() != path) {
            return None;
        }
        let body = message.body();
        let (_, mut changed, _): (String, Properties, Vec<String>) = body.deserialize().ok()?;
        Vec::<u8>::try_from(changed.remove("Value")?).ok()
    }
}

/// Exchange voice messages until the remote disconnects.
async fn talk(
    bus: &Connection, device: &OwnedObjectPath, all: &Objects, changes: &mut MessageStream,
    signals: &mpsc::Sender<Signal>,
) -> zbus::Result<()> {
    let write = characteristic(bus, device.as_str(), all, atvv::WRITE).await?;
    let audio = characteristic(bus, device.as_str(), all, atvv::AUDIO).await?;
    let control = characteristic(bus, device.as_str(), all, atvv::CONTROL).await?;
    let quick = write.flags.iter().any(|f| f == "write-without-response");
    let command = async |data: &[u8]| -> zbus::Result<()> {
        let options = HashMap::from([("type", Value::from(if quick { "command" } else { "request" }))]);
        write.proxy.call_method("WriteValue", &(data, options)).await.map(drop)
    };
    let audio = Source::open(&audio).await?;
    let control = Source::open(&control).await?;
    command(atvv::GET_CAPABILITIES).await?;
    let mut receiver = Receiver::default();
    let begun = Instant::now();
    let result = loop {
        let deadline = match receiver.deadline() {
            Some(deadline) => deadline,
            None if !receiver.is_ready() => begun + Duration::from_secs(8),
            None => Instant::now() + Duration::from_secs(3600),
        };
        // Two sockets do not tell in which order their packets arrived. The
        // start message precedes the first sound, and sound that is already
        // waiting precedes the stop message.
        let recording = receiver.is_recording();
        let events = tokio::select! {
            biased;
            packet = control.packet(), if !recording => match packet.map(|p| receiver.control(&p, Instant::now())) {
                Ok(Ok(events)) => events,
                Ok(Err(e)) => break Err(zbus::Error::Failure(e.into())),
                Err(_) => break Ok(()),
            },
            packet = audio.packet() => match packet {
                Ok(packet) => receiver.audio(&packet, Instant::now()),
                Err(_) => break Ok(()),
            },
            packet = control.packet(), if recording => match packet.map(|p| receiver.control(&p, Instant::now())) {
                Ok(Ok(events)) => events,
                Ok(Err(e)) => break Err(zbus::Error::Failure(e.into())),
                Err(_) => break Ok(()),
            },
            message = changes.next() => {
                let Some(Ok(message)) = message else { break Err(zbus::Error::Failure("bus closed".into())) };
                if disconnected(&message, device.as_str()) {
                    break Ok(());
                }
                if let Some(packet) = audio.matches(&message) {
                    receiver.audio(&packet, Instant::now())
                } else if let Some(packet) = control.matches(&message) {
                    match receiver.control(&packet, Instant::now()) {
                        Ok(events) => events,
                        Err(e) => break Err(zbus::Error::Failure(e.into())),
                    }
                } else {
                    Vec::new()
                }
            },
            _ = tokio::time::sleep_until(deadline.into()) => {
                if !receiver.is_ready() {
                    break Err(zbus::Error::Failure("remote did not answer".into()));
                }
                receiver.tick(Instant::now())
            }
        };
        for event in events {
            match event {
                Event::Ready => send(signals, Signal::Connection("已连接")).await?,
                Event::Command(data) => command(data).await?,
                event => send(signals, Signal::Voice(event)).await?,
            }
        }
    };
    for event in receiver.disconnect() {
        send(signals, Signal::Voice(event)).await?;
    }
    result
}

fn disconnected(message: &Message, device: &str) -> bool {
    if message.header().path().is_none_or(|p| p.as_str() != device) {
        return false;
    }
    let body = message.body();
    let Ok((interface, changed, _)) = body.deserialize::<(String, Properties, Vec<String>)>() else { return false };
    interface == DEVICE && changed.get("Connected").is_some_and(|v| bool::try_from(v) == Ok(false))
}
