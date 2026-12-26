//! The password of the control page.
//!
//! On a computer with a desktop the page belongs to whoever sits in front of
//! it, and the user may want a password from everybody else. A computer
//! without one is only reached through the network. There nobody gets in
//! without a password, and the first visitor from the home network chooses it.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use parking_lot::{Mutex, MutexGuard};
use ring::pbkdf2;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Refusal;
use crate::app::App;
use crate::localtime;
use crate::util::{self, Fail, Res, input};

/// Checking a password takes about a tenth of a second, so that guessing from
/// a stolen file takes forever.
const ROUNDS: u32 = 400_000;
const SHORTEST: usize = 8;
const LONGEST: usize = 200;
const DAY: i64 = 24 * 3600;
/// How long a browser stays signed in after its last visit.
const KEEP: i64 = 90 * DAY;
const BROWSERS: usize = 100;
const COOKIE: &str = "paper-agent=";

/// What the file holds.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    rounds: u32,
    salt: String,
    hash: String,
    browsers: Vec<Browser>,
}

/// One that is signed in. Its cookie itself is not kept.
#[derive(Clone, Serialize, Deserialize)]
struct Browser {
    key: String,
    at: i64,
}

#[derive(Default)]
struct Known {
    /// Tells whether the file has changed since it was read.
    stamp: Option<(SystemTime, u64)>,
    saved: Option<Saved>,
    mistakes: HashMap<IpAddr, (u32, Instant)>,
}

pub struct Login {
    file: PathBuf,
    known: Mutex<Known>,
    /// Only one password is checked at a time, or guessing would use up the
    /// processor.
    turn: tokio::sync::Mutex<()>,
}

impl Login {
    pub fn new(file: PathBuf) -> Self {
        Self { file, known: Mutex::default(), turn: tokio::sync::Mutex::new(()) }
    }

    fn stamp(&self) -> Option<(SystemTime, u64)> {
        match fs::metadata(&self.file) {
            Ok(about) => Some((about.modified().unwrap_or(SystemTime::UNIX_EPOCH), about.len())),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(_) => Some((SystemTime::UNIX_EPOCH, 0)),
        }
    }

    /// What is valid now. `paper-agent reset-password` removes the file while
    /// the program runs. A file that cannot be read lets nobody in.
    fn known(&self) -> MutexGuard<'_, Known> {
        let mut known = self.known.lock();
        let stamp = self.stamp();
        if stamp != known.stamp {
            known.stamp = stamp;
            known.saved = stamp.map(|_| {
                let saved = fs::read(&self.file).ok().and_then(|raw| serde_json::from_slice(&raw).ok());
                saved.unwrap_or_else(|| {
                    warn!("访问密码的文件已损坏，请运行 paper-agent reset-password 重新设置。");
                    Saved::default()
                })
            });
        }
        known
    }

    fn keep(&self, known: &mut Known, saved: Saved) -> Res<()> {
        util::write_json(&self.file, &saved).map_err(|_| Fail::Io("无法保存访问密码。".into()))?;
        known.stamp = self.stamp();
        known.saved = Some(saved);
        Ok(())
    }

    pub fn is_set(&self) -> bool {
        self.known().saved.is_some()
    }

    /// Whether the browser that sends these headers is signed in.
    pub fn knows(&self, headers: &HeaderMap) -> bool {
        let Some(key) = key(headers) else { return false };
        let now = util::unix_now() as i64;
        let mut known = self.known();
        let Some(mut saved) = known.saved.clone() else { return false };
        let Some(browser) = saved.browsers.iter_mut().find(|b| b.key == key && now - b.at < KEEP) else { return false };
        if now - browser.at > DAY {
            browser.at = now;
            let _ = self.keep(&mut known, saved);
        }
        true
    }

    /// Set the password; `first` only if there is none yet. Every browser has
    /// to sign in again, except the one that gets the cookie returned here.
    pub async fn choose(&self, password: &str, first: bool) -> Res<String> {
        if password.chars().count() < SHORTEST {
            return input(format!("密码至少需要 {SHORTEST} 个字符。"));
        }
        if password.len() > LONGEST {
            return input("密码过长。");
        }
        let _turn = self.turn.lock().await;
        let salt = util::random_hex(16);
        let hash = derive(password, &salt, ROUNDS).await;
        let mut known = self.known();
        if first && known.saved.is_some() {
            return input("访问密码已经设置，请直接登录。");
        }
        self.admit(&mut known, Saved { rounds: ROUNDS, salt, hash, browsers: Vec::new() })
    }

    /// Check the password of a browser and sign it in. Returns its cookie.
    pub async fn enter(&self, from: IpAddr, password: &str) -> Res<String> {
        let _turn = self.turn.lock().await;
        let saved = {
            let known = self.known();
            let left = known.mistakes.get(&from).map(|(count, at)| pause(*count).saturating_sub(at.elapsed()));
            if let Some(left) = left.filter(|left| !left.is_zero()) {
                return input(format!("密码错误次数过多，请在 {} 秒后再试。", left.as_secs() + 1));
            }
            known.saved.clone().unwrap_or_default()
        };
        let right = !saved.hash.is_empty() && derive(password, &saved.salt, saved.rounds).await == saved.hash;
        let mut known = self.known();
        if !right {
            known.mistakes.retain(|_, (count, at)| at.elapsed() < pause(*count).max(Duration::from_secs(600)));
            let mistakes = known.mistakes.entry(from).or_insert((0, Instant::now()));
            *mistakes = (mistakes.0 + 1, Instant::now());
            warn!("{from} 输入的访问密码不正确。");
            return input("密码不正确。");
        }
        known.mistakes.remove(&from);
        match known.saved.clone() {
            Some(now) if now.salt == saved.salt => self.admit(&mut known, now),
            _ => input("访问密码刚刚被修改，请重新登录。"),
        }
    }

    fn admit(&self, known: &mut Known, mut saved: Saved) -> Res<String> {
        let (token, now) = (util::random_hex(32), util::unix_now() as i64);
        saved.browsers.retain(|b| now - b.at < KEEP);
        saved.browsers.sort_by_key(|b| -b.at);
        saved.browsers.truncate(BROWSERS - 1);
        saved.browsers.push(Browser { key: util::sha256_hex(token.as_bytes()), at: now });
        self.keep(known, saved)?;
        Ok(format!("{COOKIE}{token}; Path=/; Max-Age={KEEP}; HttpOnly; SameSite=Lax"))
    }

    /// Sign a browser out.
    fn leave(&self, headers: &HeaderMap) -> Res<()> {
        let mut known = self.known();
        match (key(headers), known.saved.clone()) {
            (Some(key), Some(mut saved)) if saved.browsers.iter().any(|b| b.key == key) => {
                saved.browsers.retain(|b| b.key != key);
                self.keep(&mut known, saved)
            }
            _ => Ok(()),
        }
    }

    /// Ask nobody for a password any more. Returns whether there was one.
    pub fn clear(&self) -> std::io::Result<bool> {
        match fs::remove_file(&self.file) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// The name under which the browser with these headers is kept.
fn key(headers: &HeaderMap) -> Option<String> {
    let cookies = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok());
    let token = cookies.flat_map(|v| v.split(';')).find_map(|part| part.trim().strip_prefix(COOKIE))?;
    Some(util::sha256_hex(token.as_bytes()))
}

async fn derive(password: &str, salt: &str, rounds: u32) -> String {
    let (password, salt) = (password.to_string(), salt.to_string());
    let rounds = NonZeroU32::new(rounds).unwrap_or(NonZeroU32::MIN);
    let work = move || {
        let mut hash = [0; 32];
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, rounds, salt.as_bytes(), password.as_bytes(), &mut hash);
        util::hex(&hash)
    };
    tokio::task::spawn_blocking(work).await.expect("does not panic")
}

/// How long to wait after so many mistakes in a row.
fn pause(mistakes: u32) -> Duration {
    match mistakes {
        0..5 => Duration::ZERO,
        more => Duration::from_secs((5 << (more - 5).min(7)).min(600)),
    }
}

/// Whether another program passed the request on, so that its address says
/// nothing about the visitor.
pub fn passed_on(headers: &HeaderMap) -> bool {
    ["x-forwarded-for", "forwarded", "x-real-ip", "cf-connecting-ip"].iter().any(|name| headers.contains_key(*name))
}

// -------------------------------------------------------------- requests

type Shared = State<Arc<App>>;
type Peer = ConnectInfo<SocketAddr>;

fn signed_in(cookie: String) -> Response {
    ([(header::SET_COOKIE, cookie)], Json(json!({"ok": true}))).into_response()
}

/// What a browser has to do before it sees the page.
pub async fn status(State(app): Shared, ConnectInfo(peer): Peer, headers: HeaderMap) -> Json<Value> {
    let open = super::may_enter(&app, peer, &headers);
    Json(json!({"open": open, "new": !app.login.is_set()}))
}

/// Sign in. The first visitor of a computer without a desktop chooses the
/// password, which must not be somebody from the Internet.
pub async fn enter(
    State(app): Shared, ConnectInfo(peer): Peer, headers: HeaderMap, Json(data): Json<Value>,
) -> Result<Response, Refusal> {
    let password = data["password"].as_str().unwrap_or("");
    let from = peer.ip().to_canonical();
    if app.login.is_set() {
        return Ok(signed_in(app.login.enter(from, password).await?));
    }
    if !app.core.app().server {
        return Err(Fail::Input("没有设置访问密码。".into()).into());
    }
    if util::is_public_ip(from) || passed_on(&headers) {
        return Err(Fail::Input("首次设置密码只能在局域网中进行，请直接打开主机的局域网地址。".into()).into());
    }
    let cookie = app.login.choose(password, true).await?;
    info!("{from} 设置了访问密码。");
    // Servers often run on UTC. Then the time is that of the first visitor.
    let zone = data["zone"].as_str().unwrap_or("");
    if localtime::is_unset() && app.core.app().time_zone.is_empty() && localtime::known(zone).is_some() {
        app.change(&json!({"time_zone": zone})).await?;
        info!("主机没有设置时区，已使用 {zone}。");
    }
    Ok(signed_in(cookie))
}

pub async fn leave(State(app): Shared, headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    app.login.leave(&headers)?;
    Ok(Json(json!({"ok": true})))
}

/// Change the password. Only somebody at this computer need not know the old
/// one, and may do without any.
pub async fn change(
    State(app): Shared, ConnectInfo(peer): Peer, headers: HeaderMap, Json(data): Json<Value>,
) -> Result<Response, Refusal> {
    let text = |name: &str| data[name].as_str().unwrap_or("");
    let here = super::is_here(peer, &headers, &app.core.app());
    if here && text("password").is_empty() {
        app.login.clear().map_err(|_| Fail::Io("无法取消访问密码。".into()))?;
        app.core.touch();
        return Ok(Json(json!({"ok": true})).into_response());
    }
    if !here && app.login.is_set() {
        app.login.enter(peer.ip().to_canonical(), text("old")).await?;
    }
    let cookie = app.login.choose(text("password"), false).await?;
    // Pages that are open elsewhere have to ask again.
    app.core.touch();
    Ok(signed_in(cookie))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_cost_more_and_more_time() {
        let seconds: Vec<u64> = [0, 4, 5, 6, 8, 12, 40].iter().map(|n| pause(*n).as_secs()).collect();
        assert_eq!(seconds, [0, 0, 5, 10, 40, 600, 600]);
    }

    #[tokio::test]
    async fn a_password_lets_a_browser_in_until_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("login.json");
        let login = Login::new(file.clone());
        let from: IpAddr = "192.168.1.7".parse().unwrap();
        let headers = |cookie: &str| {
            let mut headers = HeaderMap::new();
            let cookie = cookie.split(';').next().unwrap();
            headers.insert(header::COOKIE, format!("theme=dark; {cookie}").parse().unwrap());
            headers
        };
        assert!(!login.is_set() && !login.knows(&HeaderMap::new()));
        assert!(login.choose("1234567", true).await.is_err(), "too short");
        let first = login.choose("墨水屏的密码在这里", true).await.unwrap();
        assert!(login.choose("somebody else", true).await.is_err(), "there is one already");
        assert!(login.is_set() && login.knows(&headers(&first)));
        assert!(!login.knows(&headers("paper-agent=0")) && !login.knows(&HeaderMap::new()));
        let raw = fs::read_to_string(&file).unwrap();
        let token = first.split(['=', ';']).nth(1).unwrap();
        assert!(!raw.contains("墨水屏") && !raw.contains(token), "neither is written down");

        assert!(login.enter(from, "wrong").await.is_err());
        let second = login.enter(from, "墨水屏的密码在这里").await.unwrap();
        // Another start of the program still knows both.
        let again = Login::new(file.clone());
        assert!(again.knows(&headers(&first)) && again.knows(&headers(&second)));
        login.leave(&headers(&first)).unwrap();
        assert!(!login.knows(&headers(&first)) && login.knows(&headers(&second)));
        let third = login.choose("a new one for all", false).await.unwrap();
        assert!(!login.knows(&headers(&second)) && login.knows(&headers(&third)));

        for _ in 0..5 {
            assert!(login.enter(from, "wrong").await.is_err());
        }
        let error = login.enter(from, "a new one for all").await.unwrap_err();
        assert!(error.text().contains("秒后再试"), "{}", error.text());
        assert!(login.enter("192.168.1.8".parse().unwrap(), "a new one for all").await.is_ok());

        // A damaged file must not look like none.
        fs::write(&file, "{").unwrap();
        assert!(login.is_set() && !login.knows(&headers(&third)));
        assert!(login.enter("192.168.1.9".parse().unwrap(), "").await.is_err());
        // The command that resets it works on the running program.
        assert!(Login::new(file).clear().unwrap() && !login.is_set());
    }
}
