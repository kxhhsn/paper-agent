//! The proxy chosen in the desktop's settings.
//!
//! Programs started from a terminal find it in their environment, programs
//! started by the desktop do not.

use std::env;
use std::process::Command;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use reqwest::Url;

const FRESH: Duration = Duration::from_secs(20);

struct Known {
    at: Instant,
    proxy: Option<Url>,
    asking: bool,
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

/// The environment has the last word if it says anything.
pub fn from_environment() -> bool {
    ["https_proxy", "HTTPS_PROXY", "http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"]
        .iter()
        .any(|name| env::var_os(name).is_some_and(|v| !v.is_empty()))
}

/// The proxy to use now. Settings may change at any time, so an old answer is
/// renewed in the background.
pub fn current() -> Option<Url> {
    let mut known = KNOWN.lock();
    match &mut *known {
        None => {
            let proxy = ask();
            *known = Some(Known { at: Instant::now(), proxy: proxy.clone(), asking: false });
            proxy
        }
        Some(known) => {
            if known.at.elapsed() > FRESH && !known.asking {
                known.asking = true;
                std::thread::spawn(|| {
                    let proxy = ask();
                    *KNOWN.lock() = Some(Known { at: Instant::now(), proxy, asking: false });
                });
            }
            known.proxy.clone()
        }
    }
}

fn ask() -> Option<Url> {
    let output = Command::new("gsettings").args(["list-recursively", "org.gnome.system.proxy"]).output().ok()?;
    read(&String::from_utf8_lossy(&output.stdout))
}

fn read(settings: &str) -> Option<Url> {
    let value = |schema: &str, key: &str| {
        settings.lines().find_map(|line| {
            let mut words = line.splitn(3, ' ');
            (words.next() == Some(schema) && words.next() == Some(key))
                .then(|| words.next().unwrap_or("").trim().trim_matches('\''))
        })
    };
    if value("org.gnome.system.proxy", "mode") != Some("manual") {
        return None;
    }
    [("https", "http"), ("http", "http"), ("socks", "socks5h")].iter().find_map(|(kind, scheme)| {
        let schema = format!("org.gnome.system.proxy.{kind}");
        let host = value(&schema, "host").filter(|h| !h.is_empty())?;
        let port: u16 = value(&schema, "port")?.parse().ok().filter(|p| *p != 0)?;
        Url::parse(&format!("{scheme}://{host}:{port}")).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_settings() {
        let settings = |mode: &str, https: &str, port: u16| {
            format!(
                "org.gnome.system.proxy ignore-hosts ['localhost', '::1']\norg.gnome.system.proxy mode '{mode}'\n\
                     org.gnome.system.proxy.http host ''\norg.gnome.system.proxy.http port 8080\n\
                     org.gnome.system.proxy.https host '{https}'\norg.gnome.system.proxy.https port {port}\n\
                     org.gnome.system.proxy.socks host '127.0.0.1'\norg.gnome.system.proxy.socks port 7891\n"
            )
        };
        assert_eq!(read(&settings("manual", "127.0.0.1", 7890)).unwrap().as_str(), "http://127.0.0.1:7890/");
        assert_eq!(read(&settings("manual", "", 0)).unwrap().as_str(), "socks5h://127.0.0.1:7891");
        assert_eq!(read(&settings("none", "127.0.0.1", 7890)), None);
        assert_eq!(read(""), None);
    }
}
