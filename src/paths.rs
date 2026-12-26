//! Where the application keeps its files.

use std::env;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Paths {
    pub data: PathBuf,
}

impl Paths {
    pub fn new(explicit: Option<PathBuf>) -> Self {
        Self { data: explicit.unwrap_or_else(default_data) }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.data.join(name)
    }
    pub fn config(&self) -> PathBuf {
        self.file("agent-config.json")
    }
    pub fn app_settings(&self) -> PathBuf {
        self.file("app-settings.json")
    }
    pub fn memory(&self) -> PathBuf {
        self.file("conversation-memory.json")
    }
    pub fn custom_tools(&self) -> PathBuf {
        self.file("custom-tools.json")
    }
    pub fn online_keys(&self) -> PathBuf {
        self.file(".online-ai-key")
    }
    /// Keys of the services for weather and prices.
    pub fn source_keys(&self) -> PathBuf {
        self.file(".data-source-keys.json")
    }
    pub fn own_quotes(&self) -> PathBuf {
        self.file(".own-quotes.json")
    }
    pub fn mcp_settings(&self) -> PathBuf {
        self.file(".mcp-settings.json")
    }
    pub fn mcp_servers(&self) -> PathBuf {
        self.file(".mcp-servers.json")
    }
    /// The password of the control page.
    pub fn login(&self) -> PathBuf {
        self.file(".web-login.json")
    }
    /// Files that can be fetched again, such as covers.
    pub fn cache(&self) -> PathBuf {
        self.file("cache")
    }
}

/// The file of this program. If an upgrade replaced it while it runs, that is
/// the new one.
pub fn program() -> Option<PathBuf> {
    let path = env::current_exe().ok()?;
    let replaced = path.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map(PathBuf::from);
    Some(replaced.filter(|new| !path.exists() && new.is_file()).unwrap_or(path))
}

pub fn home() -> PathBuf {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(name).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

fn default_data() -> PathBuf {
    if cfg!(windows) {
        env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData/Roaming")).join("PaperAgent")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/PaperAgent")
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home().join(".local/share"))
            .join("paper-agent")
    }
}

/// Expand a leading `~` the way shells do.
pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home(),
        Some(rest) if rest.starts_with('/') || rest.starts_with('\\') => home().join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

/// The desktop's music folder, falling back to `~/Music`.
pub fn default_music_dir() -> PathBuf {
    own_folder("XDG_MUSIC_DIR=", "Music")
}

/// Where browsers put what they download.
pub fn downloads() -> PathBuf {
    own_folder("XDG_DOWNLOAD_DIR=", "Downloads")
}

/// A folder of the user, which has another name in every language on Linux.
fn own_folder(name: &str, usual: &str) -> PathBuf {
    let named = || {
        let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
        let text = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
        let value = text.lines().find_map(|line| line.trim().strip_prefix(name))?;
        let path = PathBuf::from(value.trim_matches('"').replace("$HOME", &home().to_string_lossy()));
        // The home folder itself stands for “none”.
        (path.is_absolute() && path != home()).then_some(path)
    };
    let found = if cfg!(target_os = "linux") { named() } else { None };
    found.unwrap_or_else(|| home().join(usual))
}
