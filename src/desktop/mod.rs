//! What makes the dashboard an application: window, tray, start and end.

use serde::Serialize;

#[cfg(target_os = "linux")]
pub mod access;
pub mod entry;
#[cfg(target_os = "linux")]
mod gtk;
pub mod instance;
#[cfg(target_os = "linux")]
pub mod sites;
#[cfg(not(target_os = "linux"))]
#[path = "sites_native.rs"]
pub mod sites;
#[cfg(target_os = "linux")]
mod tray;
#[cfg(target_os = "linux")]
pub mod window;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod native;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(not(target_os = "linux"))]
use native as platform;

/// Serve the desktop on the program's first thread until the user quits.
pub use platform::run;

/// Something the user asked for from the tray, the page or a second start.
#[derive(Debug, PartialEq)]
pub enum Request {
    /// Show the window, with the desktop's permission to take the focus.
    Open(Option<String>),
    /// Show the control page in the browser.
    Browse,
    Autostart(bool),
    Quit,
}

/// How much of the desktop the program uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Show the window at once.
    Window,
    /// Only the tray symbol, for the start at login.
    Background,
    /// No desktop at all.
    Headless,
}

/// State of the desktop integration for the settings page.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub autostart: bool,
    pub in_menu: bool,
    pub permissions: bool,
    /// This system needs permissions for remotes and the USB port.
    pub needs_permissions: bool,
    /// The system starts the program again when it ends.
    pub service: bool,
}

/// Whether systemd started this very process, and so starts it again when it
/// ends. Everything that a service starts inherits its variables.
pub fn is_service() -> bool {
    let variable = |name| std::env::var(name).unwrap_or_default();
    #[cfg(unix)]
    let direct = !variable("INVOCATION_ID").is_empty() && std::os::unix::process::parent_id() == 1;
    #[cfg(not(unix))]
    let direct = false;
    direct || variable("SYSTEMD_EXEC_PID") == std::process::id().to_string()
}

/// `server` stands for a computer without a desktop.
pub fn status(remotes: &[String], server: bool) -> Status {
    #[cfg(target_os = "linux")]
    return Status {
        autostart: entry::autostart(),
        in_menu: entry::in_menu(),
        permissions: access::is_installed(remotes, server.then(access::myself)),
        needs_permissions: true,
        service: is_service(),
    };
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (remotes, server);
        let autostart = entry::autostart();
        Status { autostart, in_menu: true, permissions: true, needs_permissions: false, service: false }
    }
}
