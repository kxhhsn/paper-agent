//! Wi-Fi settings over the USB cable.
//!
//! The firmware answers lines that start with `@paper`. Texts are sent
//! as hexadecimal UTF-8, so names may contain any character.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::device::cannot_open;
use crate::util::{Fail, Res, chars, input, service};

const PREFIX: &str = "@paper ";

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Info {
    pub firmware: String,
    /// Empty before 1.1, like the identifier.
    pub model: String,
    pub id: String,
    /// `setup`, `connecting`, `offline` or `online`.
    pub state: String,
    pub ssid: String,
    pub server: String,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Network {
    pub ssid: String,
    pub signal: i32,
    pub secure: bool,
}

fn hex(text: &str) -> String {
    if text.is_empty() { "-".into() } else { text.bytes().map(|b| format!("{b:02x}")).collect() }
}

fn unhex(text: &str) -> String {
    let bytes: Vec<u8> =
        (0..text.len() / 2).filter_map(|i| u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

struct Line {
    port: espflash::connection::Port,
    buffer: Vec<u8>,
}

impl Line {
    fn open(port: &str) -> Res<Self> {
        let port = serialport::new(port, 115_200).timeout(Duration::from_millis(100)).open_native();
        Ok(Self { port: port.map_err(|e| cannot_open(&e))?, buffer: Vec::new() })
    }

    fn send(&mut self, command: &str) -> Res<()> {
        // The leading line break ends whatever was typed before.
        let gone = |_| Fail::Service("设备已经断开，请重新连接。".into());
        self.port.write_all(format!("\n{PREFIX}{command}\n").as_bytes()).map_err(gone)?;
        self.port.flush().map_err(gone)
    }

    /// The next answer. Other output of the device is skipped.
    fn answer(&mut self, until: Instant) -> Res<Option<String>> {
        while Instant::now() < until {
            while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line);
                if let Some(at) = line.find(PREFIX) {
                    return Ok(Some(line[at + PREFIX.len()..].trim().to_string()));
                }
            }
            let mut chunk = [0u8; 512];
            match self.port.read(&mut chunk) {
                Ok(0) => std::thread::sleep(Duration::from_millis(20)),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
                Err(_) => return service("设备已经断开，请重新连接。"),
            }
            if self.buffer.len() > 64 * 1024 {
                self.buffer.clear();
            }
        }
        Ok(None)
    }
}

fn read_info(answer: &str) -> Option<Info> {
    let mut words = answer.split(' ');
    if words.next() != Some("info") {
        return None;
    }
    let mut info = Info::default();
    for (name, value) in words.filter_map(|w| w.split_once('=')) {
        match name {
            "firmware" => info.firmware = value.into(),
            "model" => info.model = value.into(),
            "id" => info.id = value.into(),
            "state" => info.state = value.into(),
            "ssid" => info.ssid = unhex(value),
            "server" => info.server = unhex(value),
            "ip" => info.address = value.into(),
            _ => {}
        }
    }
    Some(info)
}

/// Ask the running firmware who it is. `None` if it does not answer.
pub fn info(port: &str) -> Res<Option<Info>> {
    greet(&mut Line::open(port)?)
}

fn greet(line: &mut Line) -> Res<Option<Info>> {
    // Opening the port restarts some boards, which takes a few seconds.
    for _ in 0..8 {
        line.send("info")?;
        let until = Instant::now() + Duration::from_millis(700);
        while let Some(answer) = line.answer(until)? {
            if let Some(info) = read_info(&answer) {
                return Ok(Some(info));
            }
        }
    }
    Ok(None)
}

/// A line to a firmware that listens, and who it is.
fn open(port: &str) -> Res<(Line, Info)> {
    let mut line = Line::open(port)?;
    match greet(&mut line)? {
        Some(info) => Ok((line, info)),
        None => service("屏幕没有回应。请确认它已经开机，并且装的是 Paper Agent 的固件。"),
    }
}

/// Networks the device can see, strongest first.
pub fn scan(port: &str) -> Res<Vec<Network>> {
    let (mut line, _) = open(port)?;
    line.send("scan")?;
    let until = Instant::now() + Duration::from_secs(20);
    let mut found: Vec<Network> = Vec::new();
    while let Some(answer) = line.answer(until)? {
        let words: Vec<&str> = answer.split(' ').collect();
        match words[..] {
            ["done"] => {
                found.sort_by_key(|n| -n.signal);
                return Ok(found);
            }
            ["net", name, signal, secure] => {
                let network =
                    Network { ssid: unhex(name), signal: signal.parse().unwrap_or(-100), secure: secure == "1" };
                match found.iter_mut().find(|n| n.ssid == network.ssid) {
                    Some(known) if known.signal < network.signal => *known = network,
                    None if !network.ssid.is_empty() => found.push(network),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    service("屏幕没有返回 Wi-Fi 列表，可以直接输入名称。")
}

/// Store the settings; the device restarts with them. Without a password it
/// keeps the one it knows for the same network. Returns its identifier.
pub fn save(port: &str, ssid: &str, password: &str, server: &str) -> Res<String> {
    if ssid.is_empty() || ssid.len() > 32 {
        return input("Wi-Fi 名称须为 1 到 32 个字节。");
    }
    if !password.is_empty() && !(8..=64).contains(&password.len()) {
        return input("Wi-Fi 密码须为 8 到 64 个字符，没有密码请留空。");
    }
    let server = server.trim().trim_end_matches('/');
    if !server.starts_with("http://") || chars(server) > 160 || server.contains(char::is_whitespace) {
        return input("Agent 地址须以 http:// 开头，例如 http://192.168.1.10:8765。");
    }
    let (mut line, info) = open(port)?;
    let known = password.is_empty() && info.ssid == ssid;
    line.send(&match known {
        true => format!("server {}", hex(server)),
        false => format!("set {} {} {}", hex(ssid), hex(password), hex(server)),
    })?;
    let until = Instant::now() + Duration::from_secs(4);
    while let Some(answer) = line.answer(until)? {
        match answer.as_str() {
            "saved" => return Ok(info.id),
            "refused" => return input("设备没有接受这些设置，请检查后重试。"),
            _ => {}
        }
    }
    if known {
        return service("屏幕上的固件还不能单独更改地址，请先更新固件，或把 Wi-Fi 密码也填上。");
    }
    service("屏幕没有确认保存，请重试，或按屏幕上的提示用手机设置。")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_survive_the_cable() {
        for text in ["我的 Wi-Fi=5", "a\"b\\c", "é"] {
            assert_eq!(unhex(&hex(text)), text);
        }
        assert_eq!((hex("").as_str(), unhex("-").as_str()), ("-", ""));
        let info = read_info(&format!(
            "info firmware=1.1.0 model=PaperS3 id=0011 state=online ssid={} server={} ip=10.0.0.7 later=1",
            hex("家"),
            hex("http://x")
        ))
        .unwrap();
        assert_eq!((info.firmware.as_str(), info.ssid.as_str(), info.address.as_str()), ("1.1.0", "家", "10.0.0.7"));
        assert_eq!((info.model.as_str(), info.id.as_str()), ("PaperS3", "0011"));
        assert_eq!(read_info("saved"), None);
    }

    #[test]
    fn settings_are_checked_before_sending() {
        for (ssid, password, server) in
            [("", "", "http://a"), ("a", "short", "http://a"), ("a", "", "https://a"), ("a", "", "http://a b")]
        {
            assert!(matches!(save("/nonexistent", ssid, password, server), Err(Fail::Input(_))));
        }
    }
}
