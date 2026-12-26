//! Search and playback in the official pages of music services.
//!
//! The pages run in the system's web component, in a process that exists only
//! while it is needed. Only what a site shows its own visitors is read, and
//! signing in happens on the site itself, in a window it is shown in.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use log::{debug, info};
use parking_lot::Mutex;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as Turn, oneshot};
use tokio::time::{sleep, timeout};

use super::library::{bare, normalize};
use super::online::{OnlineTrack, Provider, RESULT_LIMIT, is_excerpt};
use crate::urls;
use crate::util::{Fail, Res, clip, platform};

const SONGS: &str = include_str!("scripts/songs.js");
const PLAY: &str = include_str!("scripts/play.js");
const STATUS: &str = include_str!("scripts/status.js");
const ACCOUNT: &str = include_str!("scripts/account.js");
/// A page that is still blank after this time is opened again, because now and
/// then a connection just hangs.
const BLANK: Duration = Duration::from_secs(9);
/// A process without music is ended after this time.
const IDLE: Duration = Duration::from_secs(180);

const SEARCH_VIEW: &str = "search";
const PLAYER_VIEW: &str = "player";
const LOGIN_VIEW: &str = "login";

/// What a player reports about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub ended: bool,
    /// Only a piece of the song is given to this account.
    pub trial: bool,
    pub failed: bool,
    pub position: f64,
    pub duration: f64,
    pub lyric: String,
    pub lyrics: Vec<String>,
    pub cover: String,
    control: bool,
    login: bool,
    message: String,
}

/// Whether the user is signed in, as far as it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Account {
    #[default]
    Unknown,
    /// The window for signing in is open.
    Open,
    SignedIn,
    SignedOut,
}

/// The process with the pages of one service.
struct Site {
    process: Mutex<Option<Child>>,
    input: Turn<ChildStdin>,
    /// Lists are read one after another, because they share a view.
    reading: Turn<()>,
    /// Searches that wait for it. Somebody is waiting for their answer.
    searches: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<String, ()>>>>,
    next: AtomicU64,
    used: Mutex<Instant>,
    playing: AtomicBool,
    /// Views that could not load their page.
    failed: Mutex<Vec<String>>,
    login_closed: AtomicBool,
    gone: AtomicBool,
}

pub struct Web {
    folder: PathBuf,
    speaker: Mutex<String>,
    sites: Turn<HashMap<Provider, Arc<Site>>>,
    accounts: Mutex<HashMap<Provider, Account>>,
    /// Whether the user is a member, as far as a song has shown it.
    members: Mutex<HashMap<Provider, bool>>,
    /// Program that shows the pages; tests put their own here.
    pub program: Mutex<Option<PathBuf>>,
    changed: Box<dyn Fn() + Send + Sync>,
}

fn broken(provider: Provider) -> Fail {
    Fail::Platform(format!("{}的网页没有响应，请稍后再试。", provider.label()))
}

fn home(provider: Provider) -> &'static str {
    match provider {
        Provider::Netease => "https://music.163.com/",
        Provider::Qq => "https://y.qq.com/",
        _ => "https://www.kugou.com/",
    }
}

fn search_address(provider: Provider, words: &str) -> String {
    let words = utf8_percent_encode(words, NON_ALPHANUMERIC);
    match provider {
        Provider::Netease => format!("https://music.163.com/#/search/m/?s={words}&type=1"),
        Provider::Qq => format!("https://y.qq.com/n/ryqq/search?w={words}&t=song"),
        _ => format!("https://www.kugou.com/yy/html/search.html#searchType=song&searchKeyWord={words}"),
    }
}

/// The songs most people listen to, as every visitor sees them.
fn chart_address(provider: Provider) -> &'static str {
    match provider {
        Provider::Netease => "https://music.163.com/#/discover/toplist?id=3778678",
        Provider::Qq => "https://y.qq.com/n/ryqq/toplist/26",
        _ => "https://www.kugou.com/yy/rank/home/1-8888.html?from=rank",
    }
}

impl Site {
    async fn start(program: PathBuf, folder: PathBuf, speaker: &str) -> Res<Arc<Self>> {
        let unavailable =
            || Fail::Platform("这台电脑缺少显示网页的系统组件（WebKitGTK 或 WebView2），无法使用这个音源。".into());
        let mut command = Command::new(program);
        command
            .args(["music-site", "--data-dir"])
            .arg(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if !speaker.is_empty() {
            command.env("PULSE_SINK", speaker);
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut process = command.spawn().map_err(|_| unavailable())?;
        let input = process.stdin.take().ok_or_else(unavailable)?;
        let mut lines = BufReader::new(process.stdout.take().ok_or_else(unavailable)?).lines();
        match timeout(Duration::from_secs(20), lines.next_line()).await {
            Ok(Ok(Some(line))) if line.contains("ready") => {}
            _ => return Err(unavailable()),
        }
        let site = Arc::new(Self {
            process: Mutex::new(Some(process)),
            input: Turn::new(input),
            reading: Turn::new(()),
            searches: AtomicU64::new(0),
            waiting: Mutex::default(),
            next: AtomicU64::new(1),
            used: Mutex::new(Instant::now()),
            playing: AtomicBool::new(false),
            failed: Mutex::default(),
            login_closed: AtomicBool::new(false),
            gone: AtomicBool::new(false),
        });
        let listener = Arc::downgrade(&site);
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(site) = listener.upgrade() else { return };
                if let Ok(message) = serde_json::from_str::<Value>(&line) {
                    site.hear(&message);
                }
            }
            if let Some(site) = listener.upgrade() {
                site.gone.store(true, Ordering::Relaxed);
                site.waiting.lock().clear();
            }
        });
        Ok(site)
    }

    fn hear(&self, message: &Value) {
        let view = message["view"].as_str().unwrap_or("").to_string();
        match message["event"].as_str() {
            Some("failed") => {
                debug!("{view}: {}", message["reason"]);
                self.failed.lock().push(view);
            }
            Some("closed") if view == LOGIN_VIEW => self.login_closed.store(true, Ordering::Relaxed),
            Some(_) => {}
            None => {
                let waiting = message["id"].as_u64().and_then(|id| self.waiting.lock().remove(&id));
                if let Some(waiting) = waiting {
                    let value = message["value"].as_str().unwrap_or("").to_string();
                    let _ = waiting.send(if message["error"].is_null() { Ok(value) } else { Err(()) });
                }
            }
        }
    }

    async fn send(&self, mut message: Value) -> Result<String, ()> {
        *self.used.lock() = Instant::now();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        message["id"] = json!(id);
        let (sender, answer) = oneshot::channel();
        self.waiting.lock().insert(id, sender);
        self.input.lock().await.write_all(format!("{message}\n").as_bytes()).await.map_err(drop)?;
        timeout(Duration::from_secs(12), answer).await.map_err(drop)?.map_err(drop)?
    }

    async fn open(&self, view: &str, address: &str) -> Result<(), ()> {
        self.failed.lock().retain(|v| v != view);
        self.send(json!({"view": view, "open": address})).await.map(drop)
    }

    /// Run the body of a function in a view. A page that is still changing may
    /// refuse, which counts as an empty answer.
    async fn run(&self, view: &str, script: &str, arguments: Value) -> Result<Value, ()> {
        let code = format!(
            "(function(){{try{{const A={arguments};return JSON.stringify((function(){{{script}\n}})())}}catch(e){{return '{{}}'}}}})()"
        );
        match self.send(json!({"view": view, "run": code})).await {
            Ok(text) => Ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
            Err(()) if self.gone.load(Ordering::Relaxed) => Err(()),
            Err(()) => Ok(Value::Null),
        }
    }

    fn has_failed(&self, view: &str) -> bool {
        self.failed.lock().iter().any(|v| v == view)
    }

    async fn close(&self) {
        // The end of its input lets the process save its cookies and leave.
        let _ = self.input.lock().await.shutdown().await;
        let process = self.process.lock().take();
        if let Some(mut process) = process
            && timeout(Duration::from_secs(3), process.wait()).await.is_err()
        {
            let _ = process.kill().await;
        }
    }
}

impl Web {
    pub fn new(folder: PathBuf, speaker: &str, changed: Box<dyn Fn() + Send + Sync>) -> Self {
        Self {
            folder,
            speaker: Mutex::new(speaker.to_string()),
            sites: Turn::default(),
            accounts: Mutex::default(),
            members: Mutex::default(),
            program: Mutex::new(None),
            changed,
        }
    }

    pub fn set_speaker(&self, speaker: &str) {
        *self.speaker.lock() = speaker.to_string();
    }

    async fn site(&self, provider: Provider) -> Res<Arc<Site>> {
        let mut sites = self.sites.lock().await;
        if let Some(site) = sites.get(&provider).filter(|s| !s.gone.load(Ordering::Relaxed)) {
            return Ok(site.clone());
        }
        let program = self.program.lock().clone().or_else(crate::paths::program);
        let program = program.ok_or_else(|| broken(provider))?;
        let speaker = self.speaker.lock().clone();
        let site = Site::start(program, self.folder.join(provider.key()), &speaker).await?;
        sites.insert(provider, site.clone());
        Ok(site)
    }

    /// End processes that nobody needs. Call this now and then.
    pub async fn tidy(&self) {
        let idle: Vec<Arc<Site>> = {
            let mut sites = self.sites.lock().await;
            let unused = |s: &Site| {
                s.gone.load(Ordering::Relaxed) || (!s.playing.load(Ordering::Relaxed) && s.used.lock().elapsed() > IDLE)
            };
            let names: Vec<Provider> = sites.iter().filter(|(_, s)| unused(s)).map(|(p, _)| *p).collect();
            names.iter().filter_map(|name| sites.remove(name)).collect()
        };
        for site in idle {
            site.close().await;
        }
    }

    pub async fn close(&self) {
        let sites: Vec<Arc<Site>> = self.sites.lock().await.drain().map(|(_, s)| s).collect();
        futures_util::future::join_all(sites.iter().map(|s| s.close())).await;
    }

    // ------------------------------------------------------------- search

    pub async fn search(&self, provider: Provider, words: &str) -> Res<Vec<OnlineTrack>> {
        let site = self.site(provider).await?;
        site.searches.fetch_add(1, Ordering::Relaxed);
        let turn = site.reading.lock().await;
        site.searches.fetch_sub(1, Ordering::Relaxed);
        let result = self.list(&site, provider, Some(words)).await;
        drop(turn);
        result
    }

    /// The hit list of a service.
    pub async fn chart(&self, provider: Provider) -> Res<Vec<OnlineTrack>> {
        let site = self.site(provider).await?;
        let _turn = site.reading.lock().await;
        self.list(&site, provider, None).await
    }

    async fn list(&self, site: &Site, provider: Provider, words: Option<&str>) -> Res<Vec<OnlineTrack>> {
        let address = words.map_or_else(|| chart_address(provider).into(), |words| search_address(provider, words));
        site.open(SEARCH_VIEW, &address).await.map_err(|_| broken(provider))?;
        let result = self.read_list(site, provider, words, &address).await;
        // An empty page costs less memory until the process ends.
        let _ = site.open(SEARCH_VIEW, "about:blank").await;
        result
    }

    async fn read_list(
        &self, site: &Site, provider: Provider, words: Option<&str>, address: &str,
    ) -> Res<Vec<OnlineTrack>> {
        let name = provider.label();
        let started = Instant::now();
        let mut opened = started;
        let mut quiet: Option<Instant> = None;
        loop {
            sleep(Duration::from_millis(300)).await;
            let data =
                site.run(SEARCH_VIEW, SONGS, json!({"provider": provider.key(), "chart": words.is_none()})).await;
            let data = data.map_err(|_| broken(provider))?;
            let tracks = listed_tracks(provider, words.unwrap_or(""), &data["rows"]);
            if !tracks.is_empty() {
                return Ok(tracks);
            }
            if site.has_failed(SEARCH_VIEW) {
                return platform(format!("打不开{name}的网页，请检查网络。"));
            }
            if data["blank"] != false && opened.elapsed() > BLANK {
                opened = Instant::now();
                site.open(SEARCH_VIEW, address).await.map_err(|_| broken(provider))?;
            }
            if words.is_none() {
                if site.searches.load(Ordering::Relaxed) > 0 {
                    return platform("先搜索歌曲，稍后再读取热歌榜。");
                }
                if started.elapsed() > Duration::from_secs(30) {
                    return platform(format!("没有读到{name}的热歌榜，请检查网络。"));
                }
                continue;
            }
            // A page says “nothing found” for a moment before the results come.
            let settled = started.elapsed() > Duration::from_millis(2500);
            if data["region"] == true {
                return platform(format!("{name}在你现在的网络所在地区不能使用。"));
            }
            if data["login"] == true && settled {
                self.set_account(provider, Account::SignedOut);
                return platform(format!("{name}需要登录才能搜索，请在控制页的“音乐”中登录。"));
            }
            let empty = data["empty"] == true;
            let since = *quiet.get_or_insert_with(Instant::now);
            if !empty {
                quiet = None;
            } else if since.elapsed() > Duration::from_secs(4) {
                // Without a login some services simply find nothing.
                return if self.account(provider) == Account::SignedIn {
                    Ok(Vec::new())
                } else {
                    platform(format!("{name}没有给出结果。这个平台多半要先登录，请在控制页的“音乐”中登录。"))
                };
            }
            if started.elapsed() > Duration::from_secs(28) {
                return platform(format!("{name}没有返回搜索结果，请检查网络，或先在控制页的“音乐”中登录。"));
            }
        }
    }

    // ------------------------------------------------------------ playing

    pub async fn play(&self, track: &OnlineTrack) -> Res<Status> {
        let provider = track.provider;
        let site = self.site(provider).await?;
        site.playing.store(true, Ordering::Relaxed);
        let result = self.start(&site, track).await;
        match &result {
            Ok(status) => self.learn_membership(track, !status.trial),
            Err(e) => {
                if e.to_string().contains("会员") {
                    self.learn_membership(track, false);
                }
                site.playing.store(false, Ordering::Relaxed);
                let _ = site.open(PLAYER_VIEW, "about:blank").await;
            }
        }
        result
    }

    async fn start(&self, site: &Site, track: &OnlineTrack) -> Res<Status> {
        let provider = track.provider;
        let name = provider.label();
        // Kugou has no address of a song; its row is found again instead.
        let row: Value = serde_json::from_str(&track.locator).unwrap_or(Value::Null);
        let address = match row[0].as_str() {
            Some(words) => search_address(provider, words),
            None => track.locator.clone(),
        };
        site.open(PLAYER_VIEW, "about:blank").await.map_err(|_| broken(provider))?;
        site.open(PLAYER_VIEW, &address).await.map_err(|_| broken(provider))?;
        let started = Instant::now();
        let mut opened = started;
        loop {
            sleep(Duration::from_millis(250)).await;
            let data = site.run(PLAYER_VIEW, PLAY, json!({"provider": provider.key(), "row": row})).await;
            let data = data.map_err(|_| broken(provider))?;
            match data["problem"].as_str() {
                Some("region") => return platform(format!("{name}在你现在的网络所在地区不能播放这首歌。")),
                Some(_) => return platform(format!("{name}需要会员才能完整播放这首歌。")),
                None => {}
            }
            if let Some(next) = data["next"].as_str() {
                // Only the site itself may be opened this way.
                if !same_company(provider, next) {
                    return platform(format!("{name}没有打开播放器，请稍后再试。"));
                }
                site.open(PLAYER_VIEW, &player_address(provider, next)).await.map_err(|_| broken(provider))?;
                break;
            }
            if data["done"] == true {
                break;
            }
            if site.has_failed(PLAYER_VIEW) {
                return platform(format!("打不开{name}的网页，请检查网络。"));
            }
            if data["blank"] == true && opened.elapsed() > BLANK {
                opened = Instant::now();
                site.open(PLAYER_VIEW, &address).await.map_err(|_| broken(provider))?;
            }
            if started.elapsed() > Duration::from_secs(25) {
                return platform(format!("{name}的网页没有出现播放按钮，请先登录或换一首歌。"));
            }
        }
        self.confirm(site, track).await
    }

    /// Wait until the clock of the player actually moves.
    async fn confirm(&self, site: &Site, track: &OnlineTrack) -> Res<Status> {
        let provider = track.provider;
        let started = Instant::now();
        let mut first: Option<f64> = None;
        let mut other = false;
        let mut pressed = Instant::now();
        loop {
            sleep(Duration::from_millis(260)).await;
            // Most players start by themselves. A press may come too early for
            // the scripts of a page, so it is repeated.
            let set = (first.is_none() && pressed.elapsed() > Duration::from_millis(2200)).then(|| {
                pressed = Instant::now();
                true
            });
            let mut status = self.look(site, provider, set).await?;
            status.trial |= provider == Provider::Qq && is_excerpt(track.length, status.duration);
            if let Some(problem) = obstacle(track, &status) {
                // The player may still be restoring its session.
                let early = status.login && started.elapsed() < Duration::from_millis(2500);
                if !early {
                    if status.login {
                        self.set_account(provider, Account::SignedOut);
                    }
                    return platform(problem);
                }
            } else if status.failed && started.elapsed() > Duration::from_secs(4) {
                let name = provider.label();
                return platform(format!("{name}没有给出这首歌的声音。可能需要登录或会员，或者你所在的地区不能播放。"));
            } else if status.playing && status.position > 0.0 {
                match first {
                    Some(position) if status.position > position + 0.2 => {
                        if is_named(&status.title, &track.title) {
                            return Ok(status);
                        }
                        // A player may go on with the song of last time first.
                        (first, other) = (None, true);
                    }
                    Some(_) => {}
                    None => first = Some(status.position),
                }
            }
            if started.elapsed() > Duration::from_secs(20) {
                if other {
                    return platform("平台播放了另一首歌，请重新选择。");
                }
                let name = provider.label();
                return platform(format!("{name}没有开始播放。请确认已经登录，并且这首歌在网页上可以播放。"));
            }
        }
    }

    async fn look(&self, site: &Site, provider: Provider, set: Option<bool>) -> Res<Status> {
        self.ask(site, json!({"provider": provider.key(), "set": set})).await.map_err(|_| broken(provider))
    }

    async fn ask(&self, site: &Site, wish: Value) -> Result<Status, ()> {
        let v = site.run(PLAYER_VIEW, STATUS, wish).await;
        let v = v?;
        let text = |name: &str| v[name].as_str().unwrap_or("").to_string();
        let lyrics = v["lyrics"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(String::from));
        Ok(Status {
            title: text("title"),
            artist: text("artist"),
            playing: v["playing"] == true,
            ended: v["ended"] == true,
            trial: v["trial"] == true,
            failed: v["failed"] == true,
            position: v["position"].as_f64().unwrap_or(0.0),
            duration: v["duration"].as_f64().unwrap_or(0.0),
            lyric: text("lyric"),
            lyrics: lyrics.collect(),
            cover: text("cover"),
            control: v["control"] == true,
            login: v["login"] == true,
            message: text("message"),
        })
    }

    async fn running(&self, provider: Provider) -> Res<Arc<Site>> {
        let site = self.sites.lock().await.get(&provider).cloned();
        site.filter(|s| !s.gone.load(Ordering::Relaxed)).ok_or_else(|| broken(provider))
    }

    pub async fn status(&self, provider: Provider) -> Res<Status> {
        self.look(&*self.running(provider).await?, provider, None).await
    }

    pub async fn set_playing(&self, provider: Provider, playing: bool) -> Res<Status> {
        let site = self.running(provider).await?;
        let started = Instant::now();
        let mut status = self.look(&site, provider, Some(playing)).await?;
        while status.playing != playing {
            if started.elapsed() > Duration::from_secs(2) {
                let what = if playing { "继续播放" } else { "暂停" };
                return platform(format!("{}的播放器没有响应{what}。", provider.label()));
            }
            sleep(Duration::from_millis(120)).await;
            status = self.look(&site, provider, None).await?;
        }
        Ok(status)
    }

    /// Go to another second of the song.
    pub async fn seek(&self, provider: Provider, to: f64) -> Res<Status> {
        let site = self.running(provider).await?;
        let mut wish = json!({"provider": provider.key(), "set": null, "to": to});
        let started = Instant::now();
        loop {
            let status = self.ask(&site, wish.clone()).await.map_err(|_| broken(provider))?;
            if status.trial {
                return platform("试听片段不能快进或后退。");
            }
            if (status.position - to).abs() <= 3.0 {
                return Ok(status);
            }
            if started.elapsed() > Duration::from_millis(1800) {
                return platform(format!("{}的网页播放器不能快进或后退。", provider.label()));
            }
            // Some pages move their clock a moment later.
            sleep(Duration::from_millis(150)).await;
            wish["to"] = Value::Null;
        }
    }

    /// Stop the player of a service.
    pub async fn release(&self, provider: Provider) {
        if let Ok(site) = self.running(provider).await {
            site.playing.store(false, Ordering::Relaxed);
            let _ = site.open(PLAYER_VIEW, "about:blank").await;
        }
    }

    // ------------------------------------------------------------ account

    pub fn account(&self, provider: Provider) -> Account {
        let known = self.accounts.lock().get(&provider).copied();
        // Signing in leaves a mark, so that the page can show it after a start.
        known.unwrap_or_else(|| if self.mark(provider).exists() { Account::SignedIn } else { Account::Unknown })
    }

    /// Whether a song can be heard as a whole, as far as it is known.
    pub fn plays_whole(&self, track: &OnlineTrack) -> bool {
        let known = || self.member_mark(track.provider).exists();
        !track.members || *self.members.lock().entry(track.provider).or_insert_with(known)
    }

    /// A song for members was heard as a whole, or not.
    fn learn_membership(&self, track: &OnlineTrack, whole: bool) {
        if !track.members || self.members.lock().insert(track.provider, whole) == Some(whole) {
            return;
        }
        let mark = self.member_mark(track.provider);
        let _ = if whole { crate::util::write_private(&mark, b"") } else { std::fs::remove_file(mark) };
    }

    fn member_mark(&self, provider: Provider) -> PathBuf {
        self.folder.join(provider.key()).join("member")
    }

    fn mark(&self, provider: Provider) -> PathBuf {
        self.folder.join(provider.key()).join("signed-in")
    }

    fn set_account(&self, provider: Provider, account: Account) {
        match account {
            Account::SignedIn => drop(crate::util::write_private(&self.mark(provider), b"")),
            Account::SignedOut => drop(std::fs::remove_file(self.mark(provider))),
            _ => {}
        }
        if self.accounts.lock().insert(provider, account) != Some(account) {
            (self.changed)();
        }
    }

    /// Show the site so that the user can sign in, until that has happened or
    /// the window was closed.
    pub async fn login(self: &Arc<Self>, provider: Provider) -> Res<()> {
        if self.account(provider) == Account::Open {
            return Ok(());
        }
        let site = self.site(provider).await?;
        site.login_closed.store(false, Ordering::Relaxed);
        let title = format!("登录{}，完成后会自动关闭", provider.label());
        site.open(LOGIN_VIEW, home(provider)).await.map_err(|_| broken(provider))?;
        site.send(json!({"view": LOGIN_VIEW, "show": title})).await.map_err(|_| broken(provider))?;
        self.set_account(provider, Account::Open);
        let me = self.clone();
        tokio::spawn(async move { me.watch_login(&site, provider).await });
        Ok(())
    }

    async fn watch_login(&self, site: &Site, provider: Provider) {
        let started = Instant::now();
        let mut signed = 0;
        let account = loop {
            sleep(Duration::from_millis(1200)).await;
            let state = site.run(LOGIN_VIEW, ACCOUNT, json!({"provider": provider.key(), "help": true})).await;
            let Ok(state) = state else { break Account::Unknown };
            signed = if state["signed"] == true { signed + 1 } else { 0 };
            // Twice, because the page may be drawn in between.
            if signed >= 2 {
                break Account::SignedIn;
            }
            if site.login_closed.load(Ordering::Relaxed) {
                break if state["signed"] == false { Account::SignedOut } else { Account::Unknown };
            }
            if started.elapsed() > Duration::from_secs(900) {
                break Account::Unknown;
            }
        };
        info!("{}：{account:?}", provider.label());
        let _ = site.send(json!({"view": LOGIN_VIEW, "close": true})).await;
        self.set_account(provider, account);
    }

    /// Forget everything the site stored on this computer.
    pub async fn logout(&self, provider: Provider) -> Res<()> {
        let site = self.sites.lock().await.remove(&provider);
        if let Some(site) = site {
            site.close().await;
        }
        let folder = self.folder.join(provider.key());
        // Windows keeps the files of a page in use for a moment after it was closed.
        for tries in 1.. {
            match std::fs::remove_dir_all(&folder) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound && tries == 12 => {
                    debug!("{}: {e}", folder.display());
                    return Err(kept());
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
                _ => break,
            }
        }
        #[cfg(target_os = "macos")]
        self.forget(&folder).await?;
        self.set_account(provider, Account::SignedOut);
        Ok(())
    }

    /// The system keeps the login elsewhere, see `desktop/sites_native.rs`,
    /// and releases it a moment after the pages are closed.
    #[cfg(target_os = "macos")]
    async fn forget(&self, folder: &std::path::Path) -> Res<()> {
        let program = self.program.lock().clone().or_else(crate::paths::program).ok_or_else(kept)?;
        for _ in 0..5 {
            let mut command = Command::new(&program);
            command.args(["music-site", "forget", "--data-dir"]).arg(folder).stdin(Stdio::null()).kill_on_drop(true);
            let done = timeout(Duration::from_secs(10), command.stdout(Stdio::null()).stderr(Stdio::null()).status());
            if matches!(done.await, Ok(Ok(status)) if status.success()) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        Err(kept())
    }
}

fn kept() -> Fail {
    Fail::Io("登录信息没有完全删除，请稍后再试。".into())
}

/// The player of QQ decodes songs in a way of its own, which moves its clock
/// but stays silent in the web component of Linux. With this word, which the
/// site has for older browsers, it plays an ordinary file instead.
fn player_address(provider: Provider, address: &str) -> String {
    if provider != Provider::Qq {
        return address.to_string();
    }
    let (page, place) = address.split_at(address.find('#').unwrap_or(address.len()));
    let joint = if page.contains('?') { '&' } else { '?' };
    format!("{page}{joint}isIE=1{place}")
}

/// Whether a player shows this song. Lists put remarks behind the title that
/// a player leaves out, or the other way round.
pub fn is_named(shown: &str, title: &str) -> bool {
    let (shown, title, plain) = (normalize(shown), normalize(title), normalize(bare(title)));
    shown.is_empty() || shown.contains(&plain) || title.contains(&shown)
}

/// Why this song cannot be heard in full, if the page says so.
fn obstacle(track: &OnlineTrack, status: &Status) -> Option<String> {
    let name = track.provider.label();
    let says = |words: &[&str]| words.iter().any(|w| status.message.contains(w));
    let trial = ["仅支持试听", "试听版", "会员专享", "版权方", "当前地区", "去客户端播放", "请在客户端"];
    if says(&trial) || (status.message.contains("开通") && status.message.contains("畅听")) {
        return Some(format!("{name}的网页不能完整播放这首歌。"));
    }
    if status.login || says(&["扫码登录", "登录获取", "请先登录", "QQ登录", "微信登录", "登录后"])
    {
        return Some(format!("{name}需要登录才能播放这首歌，请在控制页的“音乐”中登录。"));
    }
    let piece = !status.trial && is_excerpt(track.length, status.duration);
    piece.then(|| format!("{name}只提供这首歌的试听片段。"))
}

fn same_company(provider: Provider, address: &str) -> bool {
    let domain = match provider {
        Provider::Netease => "163.com",
        Provider::Qq => "qq.com",
        _ => "kugou.com",
    };
    let host = urls::Parts::split(address).filter(|p| p.scheme == "https").and_then(|p| p.host());
    host.is_some_and(|h| h == domain || h.ends_with(&format!(".{domain}")))
}

/// The songs of a page. `words` find a song of Kugou again that has no address.
fn listed_tracks(provider: Provider, words: &str, rows: &Value) -> Vec<OnlineTrack> {
    let mut tracks: Vec<OnlineTrack> = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let text = |name: &str| row[name].as_str().unwrap_or("");
        let page = song_page(provider, text("href"));
        let mut track = if provider == Provider::Kugou {
            let raw = squash(text("name"));
            let (artist, title) = raw.split_once(" - ").unwrap_or(("", &raw));
            let again = || json!([words, raw, text("album"), text("length")]).to_string();
            OnlineTrack::new(provider, title, artist, &page.unwrap_or_else(again))
        } else {
            let Some(page) = page else { continue };
            let artists: Vec<String> = text("artist").split('/').map(squash).collect();
            OnlineTrack::new(provider, &squash(text("title")), &artists.join("/"), &page)
        };
        track.album = clip(text("album"), 160).to_string();
        track.artwork = picture(provider, text("artwork"));
        track.length = clock_seconds(text("length"));
        track.members = row["members"] == true;
        if track.title.is_empty() {
            continue;
        }
        match tracks.iter_mut().find(|t| t.locator == track.locator) {
            // The same song may be linked twice, once without its artist.
            Some(known) if known.artist.is_empty() => *known = track,
            Some(_) => {}
            None => tracks.push(track),
        }
        if tracks.len() >= RESULT_LIMIT {
            break;
        }
    }
    tracks
}

/// Canonical page of a song found in a site's search results. Anything that
/// is not a song page of that site is refused.
pub fn song_page(provider: Provider, href: &str) -> Option<String> {
    let parts = urls::Parts::split(href)?;
    let home = home(provider);
    if parts.scheme != "https" || !home.ends_with(&format!("{}/", parts.netloc)) || parts.netloc.is_empty() {
        return None;
    }
    let named = |text: &str, min: usize, max: usize| {
        (min..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    match provider {
        Provider::Netease => {
            let target = match parts.fragment {
                Some(fragment) if !fragment.is_empty() => fragment.to_string(),
                _ => format!("{}?{}", parts.path, parts.query.unwrap_or("")),
            };
            let id = target.strip_prefix("/song?id=")?.split('&').next()?;
            ((1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
                .then(|| format!("{home}#/song?id={id}"))
        }
        Provider::Qq => {
            let rest =
                parts.path.strip_prefix("/n/ryqq_v2/songDetail/").or(parts.path.strip_prefix("/n/ryqq/songDetail/"))?;
            named(rest, 5, 23).then(|| format!("{home}n/ryqq_v2/songDetail/{rest}"))
        }
        _ => {
            let rest = parts.path.strip_prefix("/mixsong/")?.strip_suffix(".html")?;
            named(rest, 4, 23).then(|| format!("{home}mixsong/{rest}.html"))
        }
    }
}

/// Address of a cover a page names, in a size that looks good on the screens.
fn picture(provider: Provider, named: &str) -> String {
    let word = |text: &str| text.len() >= 8 && text.bytes().all(|b| b.is_ascii_alphanumeric());
    match provider {
        // Only the page of the album is linked, whose name the picture has.
        Provider::Qq => named
            .rsplit('/')
            .next()
            .filter(|album| word(album))
            .map(|album| format!("https://y.qq.com/music/photo_new/T002R300x300M000{album}.jpg"))
            .unwrap_or_default(),
        Provider::Netease => {
            let place = named.split('?').next().unwrap_or("").replacen("http://", "https://", 1);
            let parts = urls::Parts::split(&place).filter(|p| p.scheme == "https");
            let own = parts.and_then(|p| p.host()).is_some_and(|h| h.ends_with(".music.126.net"));
            if own { place + "?param=400y400" } else { String::new() }
        }
        _ => String::new(),
    }
}

/// `m:ss` as shown in a result list.
fn clock_seconds(text: &str) -> u32 {
    let digits = |s: &str, min: usize, max: usize| {
        ((min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u32>().ok())?
    };
    let parse = || {
        let (minutes, seconds) = text.trim().split_once(':')?;
        Some(digits(minutes, 1, 3)? * 60 + digits(seconds, 2, 2)?)
    };
    parse().unwrap_or(0)
}

/// Collapse white space the way result lists are compared.
fn squash(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    clip(&words.join(" "), 260).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_rows_become_tracks() {
        let rows = json!([
            {"title": "晴天", "artist": "", "href": "https://y.qq.com/n/ryqq/songDetail/0039MnYb0qxYhV", "length": "04:29"},
            {"title": "晴天", "artist": "周杰伦 /某人", "href": "https://y.qq.com/n/ryqq_v2/songDetail/0039MnYb0qxYhV", "length": "04:29"},
            {"title": "坏链接", "artist": "x", "href": "https://evil.org/songDetail/0039MnYb0qxYhV"}]);
        let found = listed_tracks(Provider::Qq, "晴天", &rows);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].artist.as_str(), found[0].length), ("周杰伦/某人", 269));
        let rows = json!([{"name": "罗大佑 -  童年", "album": "之乎者也", "length": "03:46"}, {"name": "纯音乐"}]);
        let found = listed_tracks(Provider::Kugou, "童年", &rows);
        assert_eq!((found[0].title.as_str(), found[0].artist.as_str()), ("童年", "罗大佑"));
        assert_eq!(found[0].locator, r#"["童年","罗大佑 - 童年","之乎者也","03:46"]"#);
        assert_eq!((found[1].title.as_str(), found[1].artist.as_str()), ("纯音乐", ""));
        assert_ne!(found[0].id(), found[1].id());
    }

    #[test]
    fn songs_of_a_chart_have_their_own_page_and_picture() {
        let rows = json!([{"name": "陈奕迅 - 葡萄成熟时", "length": "4:37", "href": "https://www.kugou.com/mixsong/j4ak806.html"}]);
        let found = listed_tracks(Provider::Kugou, "", &rows);
        assert_eq!((found[0].title.as_str(), found[0].artist.as_str()), ("葡萄成熟时", "陈奕迅"));
        assert_eq!((found[0].locator.as_str(), found[0].length), ("https://www.kugou.com/mixsong/j4ak806.html", 277));
        let rows = json!([{"title": "两\u{a0}难", "artist": "加木", "length": "02:50",
            "href": "https://music.163.com/song?id=2163210456",
            "artwork": "http://p1.music.126.net/Qvenb5t_hL37b7hRfscjaw==/109951169686160429.jpg?param=50y50"}]);
        let found = listed_tracks(Provider::Netease, "", &rows);
        assert_eq!(found[0].title, "两 难");
        assert_eq!(
            found[0].artwork,
            "https://p1.music.126.net/Qvenb5t_hL37b7hRfscjaw==/109951169686160429.jpg?param=400y400"
        );
        assert_eq!(
            picture(Provider::Qq, "https://y.qq.com/n/ryqq/albumDetail/003J6fvc0bVJon"),
            "https://y.qq.com/music/photo_new/T002R300x300M000003J6fvc0bVJon.jpg"
        );
        for (provider, address) in
            [(Provider::Netease, "https://evil.org/x.jpg"), (Provider::Qq, ""), (Provider::Kugou, "x")]
        {
            assert_eq!(picture(provider, address), "");
        }
    }

    #[test]
    fn song_pages_belong_to_their_site() {
        let page = |p, href: &str| song_page(p, href);
        assert_eq!(
            page(Provider::Netease, "https://music.163.com/song?id=186016").unwrap(),
            "https://music.163.com/#/song?id=186016"
        );
        assert_eq!(
            page(Provider::Netease, "https://music.163.com/#/song?id=1&x=2").unwrap(),
            "https://music.163.com/#/song?id=1"
        );
        for bad in [
            "https://music.163.com.evil.org/song?id=1",
            "http://music.163.com/song?id=1",
            "https://music.163.com/song?id=1a",
            "javascript:1",
        ] {
            assert_eq!(page(Provider::Netease, bad), None, "{bad}");
        }
        let song = "https://www.kugou.com/mixsong/j4ak806.html";
        assert_eq!(page(Provider::Kugou, song).unwrap(), song);
        assert_eq!(page(Provider::Kugou, "https://www.kugou.com/mixsong/../x.html"), None);
        assert!(same_company(Provider::Kugou, "https://www.kugou.com/mixsong/x.html"));
        assert!(
            !same_company(Provider::Kugou, "https://kugou.com.evil.org/")
                && !same_company(Provider::Qq, "http://y.qq.com/")
        );
    }

    #[test]
    fn qq_plays_ordinary_files() {
        let player = "https://y.qq.com/n/ryqq_v2/player";
        assert_eq!(player_address(Provider::Qq, player), format!("{player}?isIE=1"));
        assert_eq!(player_address(Provider::Qq, &format!("{player}?a=1#x")), format!("{player}?a=1&isIE=1#x"));
        let other = "https://www.kugou.com/mixsong/x.html";
        assert_eq!(player_address(Provider::Kugou, other), other);
    }

    #[test]
    fn players_shorten_titles() {
        for (shown, title) in [
            ("因为爱情", "因为爱情《将爱情进行到底》电影主题曲"),
            ("因为爱情 (电影主题曲)", "因为爱情"),
            ("晴天 - 周杰伦", "晴天"),
            ("", "晴天"),
        ] {
            assert!(is_named(shown, title), "{shown}");
        }
        assert!(!is_named("七里香", "晴天") && !is_named("因为", "因果"));
    }

    #[test]
    fn obstacles_are_named() {
        let mut track = OnlineTrack::new(Provider::Netease, "x", "", "y");
        track.length = 240;
        let status = |message: &str, duration: f64| Status { message: message.into(), duration, ..Default::default() };
        assert!(obstacle(&track, &status("应版权方要求暂不提供", 0.0)).unwrap().contains("完整播放"));
        assert!(obstacle(&track, &status("请先登录", 0.0)).unwrap().contains("需要登录"));
        assert!(obstacle(&track, &status("", 30.0)).unwrap().contains("试听片段"));
        assert_eq!(obstacle(&track, &status("", 239.0)), None);
        let trial = Status { trial: true, ..status("", 60.0) };
        assert_eq!(obstacle(&track, &trial), None, "it is played, and named as what it is");
    }

    #[test]
    fn times_in_lists() {
        assert_eq!(
            [clock_seconds("04:29"), clock_seconds("1:05"), clock_seconds("x"), clock_seconds("4:5")],
            [269, 65, 0, 0]
        );
    }
}
