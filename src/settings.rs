//! Settings of the application itself: network, sound output and update source.

use std::fs;

use log::warn;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::Paths;
use crate::util::{self, Fail, Res, input};

pub const DEFAULT_PORT: u16 = 8765;

/// GitHub repository that publishes firmware and application releases. The
/// build sets it from the repository it runs in, see `build.rs`.
pub const REPOSITORY: &str = env!("PAPER_AGENT_REPOSITORY");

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
    /// Where firmware is downloaded from, as `owner/name`.
    pub firmware_repo: String,
    /// The first steps are not shown any more.
    pub guide_hidden: bool,
    /// Tells this computer from others in the network that run the program.
    pub id: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            lan: false,
            web_control: false,
            allowed_hosts: Vec::new(),
            speaker: String::new(),
            firmware_repo: String::new(),
            guide_hidden: false,
            id: String::new(),
        }
    }
}

impl AppSettings {
    pub fn load(paths: &Paths) -> Self {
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
        if settings.id.is_empty() {
            settings.id = util::random_hex(8);
            let _ = settings.save(paths);
        }
        settings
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
                "firmware_repo" => match value.as_str().map(str::trim) {
                    Some("") => self.firmware_repo.clear(),
                    Some(text) => match repository(text) {
                        Some(name) => self.firmware_repo = name,
                        None => return input("请填写 GitHub 仓库，例如 用户名/paper-agent。"),
                    },
                    None => return input("请填写 GitHub 仓库，例如 用户名/paper-agent。"),
                },
                _ => {}
            }
        }
        Ok(self)
    }

    pub fn save(&self, paths: &Paths) -> Res<()> {
        util::write_json(&paths.app_settings(), self).map_err(|_| Fail::Io("无法保存应用设置。".into()))
    }

    /// Repository to look for releases in, or `None` before the project is published.
    pub fn repository(&self) -> Option<String> {
        repository(if self.firmware_repo.is_empty() { REPOSITORY } else { &self.firmware_repo })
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

/// Accept `owner/name` or a pasted GitHub address.
fn repository(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/').trim_end_matches(".git");
    let text = ["https://github.com/", "http://github.com/", "github.com/", "git@github.com:"]
        .iter()
        .find_map(|p| text.strip_prefix(p))
        .unwrap_or(text);
    let (owner, name) = text.split_once('/')?;
    let valid = |part: &str, max: usize| {
        (1..=max).contains(&part.len())
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !part.starts_with('.')
    };
    (valid(owner, 39) && valid(name, 100)).then(|| format!("{owner}/{name}"))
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
        for bad in [json!({"port": 80}), json!({"allowed_hosts": ["a b"]}), json!({"firmware_repo": "nope"}), json!([])]
        {
            assert!(base.clone().merge(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn repositories() {
        for text in ["me/paper-agent", "https://github.com/me/paper-agent.git", "github.com/me/paper-agent/"] {
            assert_eq!(repository(text).as_deref(), Some("me/paper-agent"));
        }
        for text in ["", "OWNER", "a/b/c", "../x", "me/ x"] {
            assert_eq!(repository(text), None, "{text}");
        }
    }
}
