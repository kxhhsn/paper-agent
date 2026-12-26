//! Settings of the application itself: network, sound output and update source.

use std::fs;

use log::warn;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::localtime;
use crate::paths::Paths;
use crate::releases::MIRROR;
use crate::util::{self, Fail, Res, input};

pub const DEFAULT_PORT: u16 = 8765;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub port: u16,
    /// Accept connections from the LAN, which the PaperS3 needs.
    pub lan: bool,
    /// Let browsers on other devices open the control page.
    pub web_control: bool,
    /// Extra host names for the control page, for example an mDNS name.
    pub allowed_hosts: Vec<String>,
    /// Audio output, empty for the system default.
    pub speaker: String,
    /// Passes on what is downloaded from GitHub; empty for the direct way.
    pub mirror: String,
    /// The first steps are not shown any more.
    pub guide_hidden: bool,
    /// Tells this computer from others in the network that run the program.
    pub id: String,
    /// The user's time zone, empty for that of the computer.
    pub time_zone: String,
    /// The program was started for a computer without a desktop. This is not
    /// a choice: the page can only be reached through the network then, and
    /// always asks for a password.
    pub server: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            lan: false,
            web_control: false,
            allowed_hosts: Vec::new(),
            speaker: String::new(),
            mirror: MIRROR.into(),
            guide_hidden: false,
            id: String::new(),
            time_zone: String::new(),
            server: false,
        }
    }
}

impl AppSettings {
    pub fn load(paths: &Paths, server: bool) -> Self {
        let saved = match fs::read(paths.app_settings()) {
            Ok(raw) => serde_json::from_slice::<Value>(&raw).ok().map(|v| Self::merge(Self::default(), &v)),
            Err(_) => None,
        };
        let mut settings = match saved {
            Some(Ok(settings)) => settings,
            Some(Err(e)) => {
                warn!("应用设置无效（{e}），使用默认设置。");
                Self { id: util::random_hex(8), ..Self::default() }
            }
            None => Self::default(),
        };
        settings.server = server;
        settings.open_for_a_server();
        if settings.id.is_empty() {
            settings.id = util::random_hex(8);
            let _ = settings.save(paths);
        }
        settings
    }

    fn open_for_a_server(&mut self) {
        self.lan |= self.server;
        self.web_control |= self.server;
    }

    /// Apply a partial change from the settings page.
    pub fn merge(mut self, change: &Value) -> Res<Self> {
        let Some(map) = change.as_object() else { return input("应用设置格式无效。") };
        for (key, value) in map {
            match key.as_str() {
                "port" => match value.as_u64() {
                    Some(port @ 1024..=65535) => self.port = port as u16,
                    _ => return input("端口须为 1024 到 65535。"),
                },
                "lan" => self.lan = value.as_bool().ok_or_else(|| Fail::Input("局域网开关无效。".into()))?,
                "web_control" => {
                    self.web_control = value.as_bool().ok_or_else(|| Fail::Input("网页控制开关无效。".into()))?;
                }
                "allowed_hosts" => {
                    let list = value.as_array().filter(|l| l.len() <= 10);
                    let hosts =
                        list.and_then(|l| l.iter().map(|h| h.as_str().and_then(host_name)).collect::<Option<Vec<_>>>());
                    self.allowed_hosts = hosts.ok_or_else(|| Fail::Input("主机名列表无效。".into()))?;
                }
                "guide_hidden" => self.guide_hidden = value == true,
                "id" => {
                    let known = value.as_str().filter(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()));
                    self.id = known.unwrap_or("").to_string();
                }
                "speaker" => match value.as_str().map(str::trim) {
                    Some(name) if name.len() <= 300 && util::printable(name) => self.speaker = name.into(),
                    _ => return input("音箱名称无效。"),
                },
                "time_zone" => match value.as_str() {
                    Some(name) if name.is_empty() || localtime::known(name).is_some() => self.time_zone = name.into(),
                    _ => return input("没有这个时区，请从列表中选择。"),
                },
                "mirror" => match value.as_str().and_then(mirror) {
                    Some(address) => self.mirror = address,
                    None => return input("镜像地址无效，须以 https:// 开头，例如 https://github.662002.xyz。"),
                },
                _ => {}
            }
        }
        self.open_for_a_server();
        Ok(self)
    }

    pub fn save(&self, paths: &Paths) -> Res<()> {
        util::write_json(&paths.app_settings(), self).map_err(|_| Fail::Io("无法保存应用设置。".into()))
    }
}

/// `AA:BB:CC:DD:EE:FF` in upper case.
pub fn bluetooth_address(text: &str) -> Option<String> {
    let text = text.trim().replace('-', ":").to_ascii_uppercase();
    let parts: Vec<&str> = text.split(':').collect();
    let valid = parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    valid.then_some(text)
}

fn host_name(text: &str) -> Option<String> {
    let name = text.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = (1..=253).contains(&name.len())
        && name.split('.').all(|label| {
            !label.is_empty() && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    ok.then_some(name)
}

/// The address of a mirror without the slash at its end; empty for none.
fn mirror(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    if text.is_empty() {
        return Some(String::new());
    }
    let address = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let rest = address.strip_prefix("https://")?;
    let host = rest.split(['/', ':']).next().and_then(host_name).filter(|host| host.contains('.'));
    let plain = address.len() <= 200 && address.bytes().all(|b| b.is_ascii_graphic()) && !address.contains(['?', '#']);
    host.filter(|_| plain).map(|_| address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn partial_changes_are_checked() {
        let base = AppSettings::default();
        let s = base.clone().merge(&json!({"lan": true, "allowed_hosts": ["Paper.local"]})).unwrap();
        assert!(s.lan && !s.web_control && s.allowed_hosts == ["paper.local"]);
        for bad in [json!({"port": 80}), json!({"allowed_hosts": ["a b"]}), json!({"mirror": "http://a.b"}), json!([])]
        {
            assert!(base.clone().merge(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn mirrors() {
        assert_eq!(AppSettings::default().mirror, "https://github.662002.xyz");
        for text in ["https://ghproxy.example.com/", " ghproxy.example.com ", "https://ghproxy.example.com"] {
            assert_eq!(mirror(text).as_deref(), Some("https://ghproxy.example.com"));
        }
        assert_eq!(mirror("https://a.example/gh/").as_deref(), Some("https://a.example/gh"));
        assert_eq!(mirror("  ").as_deref(), Some(""));
        for text in ["http://a.example", "https://", "https://a b.example", "localhost", "https://a.example/?x=1"] {
            assert_eq!(mirror(text), None, "{text}");
        }
    }
}
