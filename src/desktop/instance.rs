//! One running program per data folder.

use std::fs::{File, TryLockError};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

use serde_json::{Value, json};

use crate::paths::Paths;
use crate::util;

pub struct Instance {
    /// Held until the program ends; the system releases it even after a crash.
    _lock: File,
    port: std::path::PathBuf,
}

impl Instance {
    /// Become the running program, or learn the port of the one that is.
    pub fn claim(paths: &Paths) -> std::io::Result<Result<Self, u16>> {
        std::fs::create_dir_all(&paths.data)?;
        let lock = File::options().create(true).truncate(false).write(true).open(paths.file("instance.lock"))?;
        let port = paths.file("instance.json");
        // The other one may be starting right now and not have its port yet, or
        // be about to end.
        for _ in 0..60 {
            match lock.try_lock() {
                Ok(()) => return Ok(Ok(Self { _lock: lock, port })),
                Err(TryLockError::Error(e)) => return Err(e),
                Err(TryLockError::WouldBlock) => {}
            }
            let saved = std::fs::read(&port).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
            if let Some(port) = saved.and_then(|v| v["port"].as_u64()).filter(|p| (1..=65535).contains(p)) {
                return Ok(Err(port as u16));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err(std::io::ErrorKind::WouldBlock.into())
    }

    /// Tell later starts where to find this one.
    pub fn publish(&self, port: u16) {
        let _ = util::write_json(&self.port, &json!({"port": port}));
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.port);
    }
}

/// Ask the running program for something.
fn ask(port: u16, method: &str, path: &str, body: &Value) -> std::io::Result<Value> {
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let body = if body.is_null() { String::new() } else { body.to_string() };
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    let mut answer = String::new();
    stream.take(1 << 20).read_to_string(&mut answer)?;
    let body = answer.split_once("\r\n\r\n").map(|(_, body)| body).filter(|_| answer.starts_with("HTTP/1.1 200"));
    body.and_then(|body| serde_json::from_str(body).ok()).ok_or(std::io::ErrorKind::InvalidData.into())
}

/// Ask the running program to show its window.
pub fn show_other(port: u16, token: Option<String>) -> std::io::Result<()> {
    ask(port, "POST", "/api/app/action", &json!({"action": "open", "token": token})).map(drop)
}

/// Whether another version is running, for example the one before an upgrade.
pub fn is_other_version(port: u16) -> bool {
    let about = ask(port, "GET", "/api/app", &Value::Null);
    about.is_ok_and(|a| a["version"].as_str().is_some_and(|v| v != env!("CARGO_PKG_VERSION")))
}

/// End the running program and take its place.
pub fn replace_other(paths: &Paths, port: u16) -> Option<Instance> {
    ask(port, "POST", "/api/app/action", &json!({"action": "quit"})).ok()?;
    // It stops the music and saves its cookies first.
    (0..60).find_map(|_| {
        std::thread::sleep(Duration::from_millis(200));
        Instance::claim(paths).ok()?.ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_program_per_folder() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(Some(dir.path().join("data")));
        let first = Instance::claim(&paths).unwrap().expect("nobody else uses this folder");
        first.publish(8765);
        assert!(matches!(Instance::claim(&paths).unwrap(), Err(8765)));
        // A new start right after the end takes over. The system may release
        // the lock a little later.
        drop(first);
        assert!(Instance::claim(&paths).unwrap().is_ok());
    }
}
