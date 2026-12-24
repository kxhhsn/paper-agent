//! Remote controls: speech, keys and battery.

pub mod atvv;
#[cfg(target_os = "linux")]
mod bluez;
#[cfg(target_os = "linux")]
mod keys;
pub mod profiles;
#[cfg(windows)]
mod windows;

use serde::Serialize;
use tokio::sync::mpsc;

use crate::util::Res;

/// State of the connection to a remote that has keys only.
pub const NO_VOICE: &str = "没有语音功能";

/// Something the remote did or a change of its state.
#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    Voice(atvv::Event),
    /// Key name with 1 for a press, 2 for a repeat and 0 for the release.
    Key(String, i32),
    Connection(&'static str),
    Keys(KeyState),
    Battery(Option<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    Missing,
    /// Present, but this user may not read it yet.
    Denied,
    Taken,
    Busy,
    /// Readable, but other programs see the keys as well.
    Shared,
}

impl KeyState {
    pub fn text(self) -> &'static str {
        match self {
            Self::Missing => "没有连接，按任意键唤醒",
            Self::Denied => "需要授权才能读取按键",
            Self::Taken => "按键可用",
            Self::Busy => "按键正被其他程序占用",
            Self::Shared => "按键可用。Windows 上按键也会作用于当前窗口",
        }
    }
}

/// A paired device the user can choose as remote.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Paired {
    pub address: String,
    pub name: String,
    pub connected: bool,
    /// Offers the voice service this program understands.
    pub voice: bool,
    /// More likely the keyboard or mouse of this computer.
    pub keyboard: bool,
}

/// Devices to choose from: paired ones, and on Linux also remotes with their
/// own USB receiver.
pub async fn paired() -> Res<Vec<Paired>> {
    #[cfg(target_os = "linux")]
    {
        let others = keys::others().into_iter().map(|(name, keyboard)| Paired {
            address: format!("input:{name}"),
            name,
            connected: true,
            voice: false,
            keyboard,
        });
        let others: Vec<Paired> = others.collect();
        match bluez::paired().await {
            Ok(mut found) => {
                found.extend(others);
                Ok(found)
            }
            Err(_) if !others.is_empty() => Ok(others),
            Err(e) => Err(e),
        }
    }
    #[cfg(windows)]
    return windows::paired().await;
    #[cfg(not(any(windows, target_os = "linux")))]
    crate::util::service("这个系统暂不支持蓝牙遥控器。")
}

/// Serve one remote until the task is dropped.
pub async fn run(address: String, signals: mpsc::Sender<Signal>) {
    #[cfg(target_os = "linux")]
    if address.starts_with("input:") {
        keys::run(&address, &signals).await;
    } else {
        tokio::join!(bluez::run(&address, &signals), keys::run(&address, &signals));
    }
    #[cfg(windows)]
    windows::run(&address, &signals).await;
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = (address, signals);
}
