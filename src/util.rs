//! Small helpers shared by the whole application.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use sha2::{Digest, Sha256};

/// An error whose text is safe to show on the screen, in the page or to speak.
///
/// The variants mirror where a failure comes from, because the web API maps
/// them to different status codes and the voice flow treats them differently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The request itself is wrong (HTTP 400).
    Input(String),
    /// A music service or player refused (HTTP 409).
    Platform(String),
    /// An MCP service or its permissions (HTTP 400 on its page, 409 elsewhere).
    Mcp(String),
    /// A model, recognition or speech service (HTTP 502).
    Service(String),
    /// Local files (HTTP 500).
    Io(String),
}

pub type Res<T> = Result<T, Fail>;

impl Fail {
    pub fn text(&self) -> &str {
        match self {
            Fail::Input(m) | Fail::Platform(m) | Fail::Mcp(m) | Fail::Service(m) | Fail::Io(m) => m,
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            Fail::Input(_) => 400,
            Fail::Platform(_) | Fail::Mcp(_) => 409,
            Fail::Service(_) => 502,
            Fail::Io(_) => 500,
        }
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl std::error::Error for Fail {}

pub fn input<T>(message: impl Into<String>) -> Res<T> {
    Err(Fail::Input(message.into()))
}
pub fn platform<T>(message: impl Into<String>) -> Res<T> {
    Err(Fail::Platform(message.into()))
}
pub fn mcp<T>(message: impl Into<String>) -> Res<T> {
    Err(Fail::Mcp(message.into()))
}
pub fn service<T>(message: impl Into<String>) -> Res<T> {
    Err(Fail::Service(message.into()))
}

/// Replace a file atomically, readable by the owner only.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temp = dir.join(format!(".{}.{}.tmp", name.trim_start_matches('.'), random_hex(6)));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// A folder only its owner can look into.
pub fn private_folder(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn write_json(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    write_private(path, &data)
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub fn random_hex(bytes: usize) -> String {
    let mut data = vec![0u8; bytes];
    rand::fill(&mut data[..]);
    hex(&data)
}

/// Keep at most `limit` characters, never cutting one in half.
pub fn clip(text: &str, limit: usize) -> &str {
    match text.char_indices().nth(limit) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

pub fn chars(text: &str) -> usize {
    text.chars().count()
}

/// Whether a name of a service or tool can be shown as it is.
pub fn printable(text: &str) -> bool {
    text.chars().all(|c| {
        !c.is_control()
            && (c == ' ' || !c.is_whitespace())
            && !matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{e000}'..='\u{f8ff}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
    })
}

/// Visible ASCII without spaces, the only characters a credential may contain.
pub fn is_token(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// Seconds since 1970 as a clock on the wall shows them, for devices that do
/// not know where they are.
pub fn wall_clock() -> i64 {
    let now = crate::localtime::now();
    now.timestamp().as_second() + now.offset().seconds() as i64
}

pub fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Addresses used by local proxies in "fake IP" mode.
pub fn is_fake_ip(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 198 && (18..=19).contains(&v4.octets()[1]))
}

/// True for ordinary Internet addresses. Private, local, reserved, documentation
/// and translation ranges are all refused.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && (18..20).contains(&b))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // Only 2000::/3 is assigned for global use; carve out the special parts.
    (s[0] & 0xe000) == 0x2000
        && !(s[0] == 0x2001 && s[1] < 0x0200)   // protocol assignments, Teredo
        && !(s[0] == 0x2001 && s[1] == 0x0db8)  // documentation
        && s[0] != 0x2002                        // 6to4
        && !(s[0] == 0x3fff && s[1] < 0x1000) // documentation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_classes() {
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700::1111", "2001:4860:4860::8888"] {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.0.2",
            "169.254.169.254",
            "198.18.1.2",
            "224.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "fc00::1",
            "2002:7f00:1::",
            "2001:0:1::",
            "64:ff9b::a00:1",
        ] {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_fake_ip("198.18.1.2".parse().unwrap()) && !is_fake_ip("198.20.0.1".parse().unwrap()));
    }

    #[test]
    fn private_files_are_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/.key");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn text_helpers() {
        assert_eq!(clip("上海天气", 2), "上海");
        assert_eq!(clip("ab", 5), "ab");
        assert!(printable("你好 a") && !printable("a\nb") && !printable("a\u{200b}"));
    }
}
