//! Remote controls and what their keys do.
//!
//! The page shows these names, so everything a key can be set to is listed
//! here once.

use serde_json::{Value, json};

pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    /// Keys that are listed before any was pressed.
    keys: &'static [&'static str],
}

const COMMON: [&str; 8] =
    ["KEY_UP", "KEY_DOWN", "KEY_LEFT", "KEY_RIGHT", "KEY_ENTER", "KEY_BACK", "KEY_HOMEPAGE", "KEY_COMPOSE"];

pub const MODELS: [Model; 3] = [
    Model {
        id: "xiaomi2",
        name: "小米蓝牙遥控器 2",
        keys: &[
            "KEY_UP",
            "KEY_DOWN",
            "KEY_LEFT",
            "KEY_RIGHT",
            "KEY_ENTER",
            "KEY_BACK",
            "KEY_HOME",
            "KEY_COMPOSE",
            "KEY_GRAVE",
            "KEY_F24",
            "KEY_VOLUMEUP",
            "KEY_VOLUMEDOWN",
        ],
    },
    Model {
        id: "xiaomi2pro",
        name: "小米蓝牙遥控器 2 Pro",
        keys: &[
            "KEY_UP",
            "KEY_DOWN",
            "KEY_LEFT",
            "KEY_RIGHT",
            "KEY_ENTER",
            "KEY_BACK",
            "KEY_HOME",
            "KEY_COMPOSE",
            "KEY_GRAVE",
            "KEY_F24",
            "KEY_VOLUMEUP",
            "KEY_VOLUMEDOWN",
        ],
    },
    Model { id: "other", name: "其他遥控器", keys: &COMMON },
];

/// Everything a key can do: name in the settings, name for people, group.
const ACTIONS: [(&str, &str, &str); 30] = [
    ("up", "向上", "移动"),
    ("down", "向下", "移动"),
    ("left", "向左", "移动"),
    ("right", "向右", "移动"),
    ("confirm", "确认", "移动"),
    ("back", "返回", "移动"),
    ("home", "回首页", "页面"),
    ("menu", "菜单", "页面"),
    ("tv", "音源/时钟", "页面"),
    ("open_weather", "天气", "页面"),
    ("open_assets", "行情", "页面"),
    ("open_music", "音乐", "页面"),
    ("open_clock", "时钟", "页面"),
    ("music_toggle", "播放或暂停", "音乐"),
    ("music_previous", "上一首", "音乐"),
    ("music_next", "下一首", "音乐"),
    ("music_forward", "快进 10 秒", "音乐"),
    ("music_rewind", "后退 10 秒", "音乐"),
    ("music_pause", "暂停", "音乐"),
    ("music_resume", "继续播放", "音乐"),
    ("music_stop", "停止", "音乐"),
    ("music_random", "随便听听", "音乐"),
    ("music_list", "打开歌单", "音乐"),
    ("music_source", "切换音源", "音乐"),
    ("volume_up", "音量加", "声音"),
    ("volume_down", "音量减", "声音"),
    ("mute", "静音", "声音"),
    ("stop_talking", "停止播报", "声音"),
    ("repeat_answer", "重播上次回答", "声音"),
    ("none", "不使用", ""),
];

/// Keys a model has, whether they were pressed or not.
pub fn keys_of(model: &str) -> &'static [&'static str] {
    MODELS.iter().find(|m| m.id == model).map_or(&COMMON, |m| m.keys)
}

/// Prefix of an action that asks one of the user's own endpoints.
pub const TOOL: &str = "tool:";

pub fn is_action(name: &str) -> bool {
    let word = |id: &str| {
        (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    ACTIONS.iter().any(|(id, ..)| *id == name) || name.strip_prefix(TOOL).is_some_and(word)
}

/// What a key does unless the user chose something else.
pub fn usual(key: &str) -> &'static str {
    match key {
        "KEY_UP" => "up",
        "KEY_DOWN" => "down",
        "KEY_LEFT" => "left",
        "KEY_RIGHT" => "right",
        "KEY_ENTER" | "KEY_OK" | "KEY_SELECT" | "KEY_KPENTER" => "confirm",
        "KEY_ESC" | "KEY_BACK" | "KEY_BACKSPACE" => "back",
        "KEY_HOME" | "KEY_HOMEPAGE" | "KEY_F24" => "home",
        // The TV key. Remotes of Xiaomi send that of a keyboard's corner.
        "KEY_TV" | "KEY_GRAVE" => "tv",
        "KEY_MENU" | "KEY_COMPOSE" => "menu",
        "KEY_PLAYPAUSE" => "music_toggle",
        "KEY_PLAY" | "KEY_PLAYCD" => "music_resume",
        "KEY_PAUSE" | "KEY_PAUSECD" => "music_pause",
        "KEY_STOP" | "KEY_STOPCD" => "music_stop",
        "KEY_NEXTSONG" => "music_next",
        "KEY_PREVIOUSSONG" => "music_previous",
        "KEY_FASTFORWARD" => "music_forward",
        "KEY_REWIND" => "music_rewind",
        "KEY_VOLUMEUP" => "volume_up",
        "KEY_VOLUMEDOWN" => "volume_down",
        "KEY_MUTE" => "mute",
        _ => "none",
    }
}

/// The voice key of a remote that can talk also arrives as one of these, at
/// the moment it starts to listen.
pub fn is_voice_key(key: &str) -> bool {
    matches!(key, "KEY_F5" | "KEY_VOICECOMMAND")
}

pub fn key_name(key: &str) -> String {
    let known = match key {
        "KEY_UP" => "上",
        "KEY_DOWN" => "下",
        "KEY_LEFT" => "左",
        "KEY_RIGHT" => "右",
        "KEY_ENTER" | "KEY_OK" | "KEY_SELECT" | "KEY_KPENTER" => "确认",
        "KEY_ESC" | "KEY_BACK" | "KEY_BACKSPACE" => "返回",
        "KEY_HOME" | "KEY_HOMEPAGE" => "主页",
        "KEY_MENU" | "KEY_COMPOSE" => "菜单",
        "KEY_F24" => "电源",
        "KEY_PLAYPAUSE" => "播放/暂停",
        "KEY_PLAY" | "KEY_PLAYCD" => "播放",
        "KEY_PAUSE" | "KEY_PAUSECD" => "暂停",
        "KEY_STOP" | "KEY_STOPCD" => "停止",
        "KEY_NEXTSONG" => "下一曲",
        "KEY_PREVIOUSSONG" => "上一曲",
        "KEY_FASTFORWARD" => "快进",
        "KEY_REWIND" => "快退",
        "KEY_VOLUMEUP" => "音量 +",
        "KEY_VOLUMEDOWN" => "音量 −",
        "KEY_MUTE" => "静音",
        "KEY_TV" | "KEY_GRAVE" => "TV",
        "KEY_CHANNELUP" => "频道 +",
        "KEY_CHANNELDOWN" => "频道 −",
        "KEY_PAGEUP" => "上翻页",
        "KEY_PAGEDOWN" => "下翻页",
        "KEY_SEARCH" => "搜索",
        "KEY_SETUP" | "KEY_CONFIG" => "设置",
        "KEY_VOICECOMMAND" => "语音",
        _ => return key.trim_start_matches("KEY_").trim_start_matches("BTN_").replace('_', " "),
    };
    known.to_string()
}

/// The model a paired device probably is.
pub fn model_of(name: &str) -> &'static str {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&["2 pro", "2pro"]) {
        "xiaomi2pro"
    } else if has(&["小米", "xiaomi", "mi rc", "小爱"]) {
        "xiaomi2"
    } else {
        "other"
    }
}

/// Names of a remote's keys and what each does without any change.
pub fn describe<'a>(keys: impl Iterator<Item = &'a str>) -> Value {
    keys.map(|key| (key.to_string(), json!({"name": key_name(key), "usual": usual(key)})))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Models and actions for the page.
pub fn catalog() -> Value {
    let models: Vec<Value> = MODELS.iter().map(|m| json!({"id": m.id, "name": m.name, "keys": m.keys})).collect();
    let actions: Vec<Value> =
        ACTIONS.iter().map(|(id, name, group)| json!({"id": id, "name": name, "group": group})).collect();
    json!({"models": models, "actions": actions, "names": describe(MODELS[0].keys.iter().chain(&COMMON).copied())})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_usual_action_exists() {
        for model in &MODELS {
            for key in model.keys {
                assert!(is_action(usual(key)) && usual(key) != "none", "{key}");
                assert!(!key_name(key).contains("KEY"), "{key}");
            }
        }
        assert!(is_action("tool:abc-1") && !is_action("tool:") && !is_action("tool:a b") && !is_action("reboot"));
        assert_eq!(key_name("KEY_FN_F1"), "FN F1");
    }

    #[test]
    fn models_are_guessed_from_names() {
        for (name, model) in [
            ("小米蓝牙语音遥控器", "xiaomi2"),
            ("Xiaomi Bluetooth Remote 2 Pro", "xiaomi2pro"),
            ("MI RC", "xiaomi2"),
            ("G20S PRO", "other"),
            ("", "other"),
        ] {
            assert_eq!(model_of(name), model, "{name}");
        }
    }
}
