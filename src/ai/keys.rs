//! API keys, bound to the purpose and address they were entered for.
//!
//! A key is only ever used with the address it was saved with, and never sent
//! back to a page.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::{Config, Role};
use crate::paths::Paths;
use crate::util::{self, Fail, Res, input, is_token, service};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Bound {
    url: String,
    key: String,
}

type Saved = BTreeMap<String, Bound>;

pub struct Keys {
    online: PathBuf,
    muse: PathBuf,
    cache: Mutex<Option<Saved>>,
}

impl Keys {
    pub fn new(paths: &Paths) -> Self {
        Self { online: paths.online_keys(), muse: paths.muse_key(), cache: Mutex::new(None) }
    }

    fn saved(&self) -> Saved {
        self.cache.lock().get_or_insert_with(|| self.read()).clone()
    }

    fn read(&self) -> Saved {
        let raw = fs::read(&self.online).unwrap_or_default();
        let Ok(value) = serde_json::from_slice::<Value>(&raw) else { return Saved::new() };
        let map = value.as_object().cloned().unwrap_or_default();
        map.into_iter()
            .filter(|(role, _)| Role::parse(role).is_some())
            .filter_map(|(role, v)| Some((role, serde_json::from_value(v).ok()?)))
            .collect()
    }

    fn write(&self, saved: &Saved) -> Res<()> {
        let fail = |_| Fail::Io("无法保存 API 密钥。".into());
        if saved.is_empty() {
            match fs::remove_file(&self.online) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(fail(e)),
                _ => {}
            }
        } else {
            util::write_private(&self.online, json!(saved).to_string().as_bytes()).map_err(fail)?;
        }
        *self.cache.lock() = Some(saved.clone());
        Ok(())
    }

    /// Every stored secret, for removing them from conversation memory.
    pub fn all(&self) -> Vec<String> {
        self.saved().into_values().map(|b| b.key).chain([self.muse()]).filter(|k| !k.is_empty()).collect()
    }

    pub fn find(&self, role: Role, url: &str) -> Option<String> {
        self.saved().remove(role.key()).filter(|b| b.url == url && is_token(&b.key, 4096)).map(|b| b.key)
    }

    pub fn require(&self, role: Role, url: &str) -> Res<String> {
        self.find(role, url).ok_or_else(|| Fail::Service(format!("请为这个{}接口填写 API 密钥。", role.title())))
    }

    /// Address and key a voice service uses: its own, or those of the chat.
    pub fn credentials(&self, config: &Config, role: Role) -> Res<(String, String)> {
        let slot = if role != Role::Chat && config.audio_source(role) == "online" { role } else { Role::Chat };
        let url = config.base_url(slot).to_string();
        let key = self.require(slot, &url)?;
        Ok((url, key))
    }

    /// Which services have a usable key, for the page.
    pub fn status(&self, config: &Config) -> Map<String, Value> {
        let configured = |role: Role| self.find(role, config.base_url(role)).is_some();
        Role::ALL.iter().map(|r| (format!("{}_key_configured", r.prefix()), json!(configured(*r)))).collect()
    }

    /// Check the keys submitted with new settings and return how to store them.
    pub fn plan(&self, config: &Config, data: &Value) -> Res<Change> {
        let mut saved = self.saved();
        let mut changed = false;
        for role in Role::ALL {
            let name = role.title();
            let url = config.base_url(role);
            let key = data.get(format!("{}_api_key", role.prefix())).filter(|k| !k.is_null() && k.as_str() != Some(""));
            let clear = data.get(format!("{}_clear_key", role.prefix())).map_or(Some(false), Value::as_bool);
            let active = config.audio_source(role) == "online";
            let Some(clear) = clear.filter(|clear| !clear || (key.is_none() && !active)) else {
                return input(format!("停用独立的{name}接口并留空密钥后才能清除。"));
            };
            if clear {
                changed |= saved.remove(role.key()).is_some();
            } else if let Some(key) = key {
                let bound = Bound { url: url.to_string(), key: valid(key)? };
                saved.insert(role.key().to_string(), bound);
                changed = true;
            } else if active && self.find(role, url).is_none() {
                return input(format!("请为这个{name}接口填写 API 密钥。"));
            }
        }
        let muse = match data.get("muse_key").filter(|k| !k.is_null() && k.as_str() != Some("")) {
            Some(key) => {
                let key = key.as_str().map(str::trim).filter(|k| is_token(k, 4096));
                Some(key.ok_or_else(|| Fail::Input("Meta Model API 密钥无效。".into()))?.to_string())
            }
            None => None,
        };
        if config.audio_source(Role::Asr) == "muse" && muse.is_none() && self.muse().is_empty() {
            return input("启用 Muse 转写前，请填写 Meta Model API 密钥。");
        }
        Ok(Change { online: changed.then_some(saved), muse })
    }

    pub fn apply(&self, change: Change) -> Res<()> {
        if let Some(saved) = change.online {
            self.write(&saved)?;
        }
        if let Some(key) = change.muse {
            util::write_private(&self.muse, format!("{key}\n").as_bytes())
                .map_err(|_| Fail::Io("无法保存 API 密钥。".into()))?;
        }
        Ok(())
    }

    pub fn muse(&self) -> String {
        let saved = fs::read_to_string(&self.muse).unwrap_or_default();
        Some(saved.trim()).filter(|key| is_token(key, 4096)).unwrap_or_default().to_string()
    }

    pub fn require_muse(&self) -> Res<String> {
        let key = self.muse();
        if key.is_empty() { service("请在管理台配置 Meta Model API 密钥。") } else { Ok(key) }
    }
}

/// Checked key changes, applied after the settings themselves are accepted.
#[derive(Default)]
pub struct Change {
    online: Option<Saved>,
    muse: Option<String>,
}

pub fn valid(key: &Value) -> Res<String> {
    match key.as_str().map(str::trim).filter(|k| is_token(k, 4096)) {
        Some(key) => Ok(key.to_string()),
        None => input("在线 AI 密钥格式无效。"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Paths, Config) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { data: dir.path().to_path_buf() };
        (dir, paths, Config::defaults())
    }

    #[test]
    fn keys_belong_to_one_address() {
        let (_dir, paths, mut config) = setup();
        let keys = Keys::new(&paths);
        config.ai_provider = "online".into();
        assert!(keys.plan(&config, &json!({})).is_err());
        let plan = keys.plan(&config, &json!({"online_api_key": " sk-1 "})).unwrap();
        keys.apply(plan).unwrap();
        assert_eq!(keys.require(Role::Chat, &config.online_base_url).unwrap(), "sk-1");
        assert!(keys.require(Role::Chat, "https://other.org/v1").is_err());
        assert_eq!(keys.status(&config)["online_key_configured"], true);
        assert_eq!(keys.status(&config)["online_asr_key_configured"], false);
        // Another address needs its own key; clearing needs a disabled service.
        config.online_base_url = "https://other.org/v1".into();
        assert!(keys.plan(&config, &json!({})).is_err());
        assert!(keys.plan(&config, &json!({"online_clear_key": true})).is_err());
        config.ai_provider = "local".into();
        keys.apply(keys.plan(&config, &json!({"online_clear_key": true})).unwrap()).unwrap();
        assert!(!paths.online_keys().exists() && keys.all().is_empty());
    }

    #[test]
    fn voice_services_can_share_the_chat_key() {
        let (_dir, paths, mut config) = setup();
        let keys = Keys::new(&paths);
        (config.ai_provider, config.asr_provider) = ("online".into(), "chat".into());
        let both = json!({"online_api_key": "sk-1", "muse_key": "muse-key"});
        keys.apply(keys.plan(&config, &both).unwrap()).unwrap();
        assert_eq!(keys.credentials(&config, Role::Asr).unwrap().1, "sk-1");
        config.asr_provider = "online".into();
        assert!(keys.credentials(&config, Role::Asr).is_err());
        assert_eq!(keys.all(), ["sk-1", "muse-key"]);
    }
}
