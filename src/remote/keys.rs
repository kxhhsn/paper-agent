//! Keys of the remote, read from the kernel.
//!
//! While this program runs it has the keys to itself, so that arrows do not
//! move the desktop's cursor. The remote's power key is turned into a harmless
//! F24, because the desktop would otherwise suspend the computer.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::time::Duration;

use evdev::{Device, EventStream, EventSummary, KeyCode};
use futures_util::StreamExt;
use futures_util::stream::select_all;
use log::{debug, warn};
use tokio::sync::mpsc;

use super::{KeyState, Signal};

/// HID keyboard usage “Power”.
const POWER_USAGE: u32 = 0x0007_0066;

#[repr(C)]
struct KeymapEntry {
    flags: u8,
    len: u8,
    index: u16,
    keycode: u32,
    scancode: [u8; 32],
}

const GET_KEYCODE: libc::c_ulong = 0x8028_4504;
const SET_KEYCODE: libc::c_ulong = 0x4028_4504;

/// What the kernel adds to the names of a device with several kinds of keys.
const PARTS: [&str; 4] = [" Consumer Control", " System Control", " Keyboard", " Mouse"];

/// Whether a list of keys, as the kernel writes it, contains one of them.
fn has(keys: &str, wanted: &[KeyCode]) -> bool {
    const BITS: usize = usize::BITS as usize;
    let words: Vec<usize> = keys.split_whitespace().rev().filter_map(|w| usize::from_str_radix(w, 16).ok()).collect();
    wanted.iter().map(|k| k.code() as usize).any(|k| words.get(k / BITS).is_some_and(|w| w >> (k % BITS) & 1 == 1))
}

/// Devices on USB that can move around on the screen, by name, and whether
/// each looks like an ordinary keyboard. Many receivers of remotes do as well.
pub fn others() -> Vec<(String, bool)> {
    let Ok(entries) = fs::read_dir("/sys/class/input") else { return Vec::new() };
    let nodes = entries.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("event")).map(|entry| {
        let read = |file: &str| {
            let text = fs::read_to_string(entry.path().join("device").join(file)).unwrap_or_default();
            text.trim().to_string()
        };
        [read("name"), read("id/bustype"), read("phys"), read("capabilities/key"), read("capabilities/led")]
    });
    remotes(nodes)
}

fn remotes(nodes: impl Iterator<Item = [String; 5]>) -> Vec<(String, bool)> {
    const USB: &str = "0003";
    /// Mice, headsets and cameras have none of these.
    const MOVES: [KeyCode; 4] = [KeyCode::KEY_UP, KeyCode::KEY_OK, KeyCode::KEY_SELECT, KeyCode::KEY_HOMEPAGE];
    #[derive(Default)]
    struct Whole {
        names: Vec<String>,
        moves: bool,
        lights: bool,
    }
    // One device has several nodes, which differ in the last part of their
    // place. The one of its keyboard has the lights.
    let mut devices: BTreeMap<String, Whole> = BTreeMap::new();
    for [name, bus, place, keys, lights] in nodes {
        if bus != USB || name.is_empty() {
            continue;
        }
        let place = place.rsplit_once('/').map_or_else(|| name.clone(), |(port, _)| port.to_string());
        let device = devices.entry(place).or_default();
        device.names.push(name);
        device.moves |= has(&keys, &MOVES);
        device.lights |= lights.split_whitespace().any(|w| w != "0");
    }
    let mut found: Vec<(String, bool)> =
        devices.into_values().filter(|d| d.moves).map(|d| (shared_name(&d.names), d.lights)).collect();
    found.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    found.dedup();
    found
}

/// Whether a node with this name belongs to the device.
fn is_part(node: &str, device: &str) -> bool {
    node.strip_prefix(device).is_some_and(|rest| rest.is_empty() || PARTS.contains(&rest))
}

/// The name that all nodes of a device begin with.
fn shared_name(nodes: &[String]) -> String {
    let shortest = nodes.iter().min_by_key(|n| n.len()).map_or("", String::as_str);
    let bare = PARTS.iter().find_map(|p| shortest.strip_suffix(p));
    let fits = |name: &&str| nodes.len() > 1 && nodes.iter().all(|n| is_part(n, name));
    bare.filter(fits).unwrap_or(shortest).to_string()
}

/// Event nodes that belong to a Bluetooth address, or that have the name after
/// `input:`. A remote usually has one for its keyboard and one for media keys.
fn nodes(address: &str) -> Vec<PathBuf> {
    let (file, wanted) = match address.strip_prefix("input:") {
        Some(name) => ("device/name", name),
        None => ("device/uniq", address),
    };
    let Ok(entries) = fs::read_dir("/sys/class/input") else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter(|e| {
            let owner = fs::read_to_string(e.path().join(file)).unwrap_or_default();
            let owner = owner.trim();
            if file == "device/name" { is_part(owner, wanted) } else { owner.eq_ignore_ascii_case(wanted) }
        })
        .map(|e| PathBuf::from("/dev/input").join(e.file_name()))
        .collect();
    found.sort();
    found
}

/// Make sure the power key can never reach the desktop as such.
fn disarm_power(device: &Device) -> io::Result<()> {
    let mut entry = KeymapEntry { flags: 0, len: 4, index: 0, keycode: 0, scancode: [0; 32] };
    entry.scancode[..4].copy_from_slice(&POWER_USAGE.to_ne_bytes());
    let fd = device.as_raw_fd();
    // SAFETY: both requests take a pointer to this 40 byte structure.
    if unsafe { libc::ioctl(fd, GET_KEYCODE as _, &mut entry) } < 0 {
        return Ok(()); // This node has no such key.
    }
    let safe = KeyCode::KEY_F24.code() as u32;
    if entry.keycode != safe {
        entry.keycode = safe;
        // SAFETY: as above.
        if unsafe { libc::ioctl(fd, SET_KEYCODE as _, &entry) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

enum Trouble {
    Denied,
    Busy,
    Other(io::Error),
}

fn take(paths: &[PathBuf]) -> Result<Vec<EventStream>, Trouble> {
    let sort = |e: io::Error| match e.raw_os_error() {
        Some(libc::EACCES | libc::EPERM) => Trouble::Denied,
        Some(libc::EBUSY) => Trouble::Busy,
        _ => Trouble::Other(e),
    };
    let mut streams = Vec::new();
    for path in paths {
        let mut device = Device::open(path).map_err(sort)?;
        disarm_power(&device).map_err(sort)?;
        device.grab().map_err(sort)?;
        streams.push(device.into_event_stream().map_err(sort)?);
    }
    Ok(streams)
}

pub async fn run(address: &str, signals: &mpsc::Sender<Signal>) {
    let mut last = None;
    loop {
        let paths = nodes(address);
        let state = if paths.is_empty() {
            KeyState::Missing
        } else {
            match take(&paths) {
                Ok(streams) => {
                    last = Some(KeyState::Taken);
                    if signals.send(Signal::Keys(KeyState::Taken)).await.is_err() {
                        return;
                    }
                    listen(streams, signals).await;
                    KeyState::Missing
                }
                Err(Trouble::Denied) => KeyState::Denied,
                Err(Trouble::Busy) => KeyState::Busy,
                Err(Trouble::Other(e)) => {
                    if last != Some(KeyState::Missing) {
                        warn!("无法读取遥控器按键：{e}");
                    }
                    KeyState::Missing
                }
            }
        };
        if last != Some(state) {
            last = Some(state);
            if signals.send(Signal::Keys(state)).await.is_err() {
                return;
            }
        }
        // Reading these small files costs microseconds; the nodes appear
        // when the remote wakes up.
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
}

async fn listen(streams: Vec<EventStream>, signals: &mpsc::Sender<Signal>) {
    let mut events = select_all(streams);
    while let Some(event) = events.next().await {
        let event = match event {
            Ok(event) => event,
            Err(e) => {
                debug!("remote keys: {e}");
                return;
            }
        };
        if let EventSummary::Key(_, key, value @ 0..=2) = event.destructure()
            && key != KeyCode::KEY_POWER
            && signals.send(Signal::Key(format!("{key:?}"), value)).await.is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_match_saved_mappings() {
        for (code, name) in [
            (103, "KEY_UP"),
            (28, "KEY_ENTER"),
            (172, "KEY_HOMEPAGE"),
            (127, "KEY_COMPOSE"),
            (194, "KEY_F24"),
            (158, "KEY_BACK"),
            (377, "KEY_TV"),
            (41, "KEY_GRAVE"),
            (352, "KEY_OK"),
        ] {
            assert_eq!(format!("{:?}", KeyCode::new(code)), name);
        }
        assert_eq!(std::mem::size_of::<KeymapEntry>(), 40);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn receivers_are_told_from_mice_and_keyboards() {
        const KEYBOARD: &str = "402000007 ff803078f800d001 feffffdfffcfffff fffffffffffffffe";
        const MEDIA: &str = "3f000300000000 0 0 483ffff17aff32d bfd4444600000000 1 130ff38b17c000 677bfad9415fed 9ed68000004400 10000002";
        let node = |name: &str, bus: &str, place: &str, keys: &str, lights: &str| {
            [name, bus, &format!("usb-1/{place}"), keys, lights].map(String::from)
        };
        const MOUSE: &str = "ff0000 0 0 0 0";
        let found = remotes(
            [
                node("AT Translated Set 2 keyboard", "0011", "0/input0", KEYBOARD, "7"),
                node("USB Keyboard", "0003", "1/input0", KEYBOARD, "7"),
                node("USB Keyboard Consumer Control", "0003", "1/input1", MEDIA, "0"),
                node("Optical Mouse", "0003", "2/input0", MOUSE, "0"),
                node("Webcam", "0003", "3/button", "100000 0 0 0", "0"),
                node("2.4G Remote Consumer Control", "0003", "4/input1", MEDIA, "0"),
                node("2.4G Remote Mouse", "0003", "4/input1", MOUSE, "0"),
            ]
            .into_iter(),
        );
        assert_eq!(found, [("2.4G Remote".to_string(), false), ("USB Keyboard".to_string(), true)]);
    }
}
