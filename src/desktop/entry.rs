//! Starting at login and the entry in the application menu.

#[cfg(target_os = "linux")]
use std::env;
use std::path::PathBuf;

use crate::util::{Fail, Res};

/// The program as it should be started again later.
fn program() -> Option<PathBuf> {
    crate::paths::program()
}

fn failed(_: std::io::Error) -> Fail {
    Fail::Io("无法更改系统的启动设置。".into())
}

#[cfg(target_os = "linux")]
mod system {
    use std::fs;

    use super::*;
    use crate::paths;
    use crate::util::service;

    const ICON: &[u8] = include_bytes!("../../assets/icon/paper-agent.svg");
    const NAME: &str = "paper-agent.desktop";

    fn folder(variable: &str, fallback: &str) -> PathBuf {
        env::var_os(variable)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| paths::home().join(fallback))
    }

    /// A path as an argument of an `Exec` line.
    pub fn quoted(path: &str) -> String {
        let mut out = String::from("\"");
        for c in path.chars() {
            match c {
                // The value is unescaped twice, once as a string and once as
                // a command line.
                '"' | '`' | '$' => out.extend(['\\', '\\', c]),
                '\\' => out.push_str("\\\\\\\\"),
                '%' => out.push_str("%%"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    fn entry(arguments: &str) -> Option<String> {
        let program = program()?;
        Some(format!(
            "[Desktop Entry]\nType=Application\nName=Paper Agent\nComment=PaperS3 桌面看板与语音助手\n\
             Exec={}{arguments}\nIcon=paper-agent\nTerminal=false\nCategories=Utility;\nStartupNotify=true\n\
             StartupWMClass=paper-agent\nX-GNOME-UsesNotifications=true\n",
            quoted(program.to_str()?)
        ))
    }

    fn autostart_file() -> PathBuf {
        folder("XDG_CONFIG_HOME", ".config").join("autostart").join(NAME)
    }

    pub fn autostart() -> bool {
        fs::read_to_string(autostart_file()).is_ok_and(|text| !text.contains("\nHidden=true"))
    }

    pub fn set_autostart(on: bool) -> Res<()> {
        let file = autostart_file();
        if !on {
            return match fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
                _ => Ok(()),
            };
        }
        let Some(text) = entry(" --background") else { return service("无法确定程序的位置。") };
        fs::create_dir_all(file.parent().expect("has a folder")).map_err(failed)?;
        fs::write(file, text).map_err(failed)
    }

    fn menu_file() -> PathBuf {
        folder("XDG_DATA_HOME", ".local/share").join("applications").join(NAME)
    }

    /// Whether the menu lists the program, by a package or by the user.
    pub fn in_menu() -> bool {
        let system = env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        menu_file().exists() || system.split(':').any(|d| PathBuf::from(d).join("applications").join(NAME).exists())
    }

    pub fn add_to_menu() -> Res<()> {
        let Some(text) = entry("") else { return service("无法确定程序的位置。") };
        let icons = folder("XDG_DATA_HOME", ".local/share").join("icons/hicolor/scalable/apps");
        fs::create_dir_all(&icons).map_err(failed)?;
        fs::write(icons.join("paper-agent.svg"), ICON).map_err(failed)?;
        let file = menu_file();
        fs::create_dir_all(file.parent().expect("has a folder")).map_err(failed)?;
        fs::write(file, text).map_err(failed)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn paths_are_quoted_for_the_desktop() {
            assert_eq!(quoted("/opt/paper agent"), "\"/opt/paper agent\"");
            assert_eq!(quoted("/a$b\"c%d"), "\"/a\\\\$b\\\\\"c%%d\"");
        }
    }
}

#[cfg(windows)]
mod system {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::{HSTRING, PCWSTR, w};

    use super::*;
    use crate::util::service;

    const FOLDER: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const NAME: PCWSTR = w!("Paper Agent");

    pub fn autostart() -> bool {
        // SAFETY: only asks whether the value exists.
        unsafe { RegGetValueW(HKEY_CURRENT_USER, FOLDER, NAME, RRF_RT_REG_SZ, None, None, None) }.is_ok()
    }

    pub fn set_autostart(on: bool) -> Res<()> {
        let changed = if on {
            let Some(program) = program() else { return service("无法确定程序的位置。") };
            let command = HSTRING::from(format!("\"{}\" --background", program.display()));
            // The size counts the final zero of the text.
            let size = (command.len() as u32 + 1) * 2;
            // SAFETY: the text lives longer than the call and has this size.
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, FOLDER, NAME, REG_SZ.0, Some(command.as_ptr().cast()), size) }
        } else {
            // SAFETY: plain call with constant names.
            match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, FOLDER, NAME) } {
                ERROR_FILE_NOT_FOUND => return Ok(()),
                result => result,
            }
        };
        changed.ok().map_err(|_| failed(std::io::ErrorKind::Other.into()))
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::fs;

    use super::*;
    use crate::paths;
    use crate::util::service;

    fn file() -> PathBuf {
        paths::home().join("Library/LaunchAgents/io.github.paper-agent.plist")
    }

    pub fn autostart() -> bool {
        file().is_file()
    }

    pub fn set_autostart(on: bool) -> Res<()> {
        if !on {
            return match fs::remove_file(file()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
                _ => Ok(()),
            };
        }
        let Some(program) = program() else { return service("无法确定程序的位置。") };
        let escaped = program.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>\n<key>Label</key><string>io.github.paper-agent</string>\n\
             <key>ProgramArguments</key><array><string>{escaped}</string><string>--background</string></array>\n\
             <key>RunAtLoad</key><true/>\n</dict></plist>\n"
        );
        fs::create_dir_all(file().parent().expect("has a folder")).map_err(failed)?;
        fs::write(file(), text).map_err(failed)
    }
}

pub use system::*;
