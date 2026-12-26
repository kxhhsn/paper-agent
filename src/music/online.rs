//! Tracks that do not live on this computer, and their streams.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::{Buf, Bytes, BytesMut};
use parking_lot::Mutex;
use reqwest::Response;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use url::Url;

use super::hls;
use crate::audio::decode::NetworkSource;
use crate::http::{self, Http};
use crate::urls;
use crate::util::{self, Fail, Res, clip, platform};

pub const RESULT_LIMIT: usize = 50;
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// The user's own server, see `server`.
    Server,
    Radio,
    Netease,
    Qq,
    Kugou,
}

impl Provider {
    pub const ALL: [Provider; 5] = [Self::Server, Self::Radio, Self::Netease, Self::Qq, Self::Kugou];
    /// Played inside the official pages.
    pub const WEB: [Provider; 3] = [Self::Netease, Self::Qq, Self::Kugou];

    pub fn key(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Radio => "radio",
            Self::Netease => "netease",
            Self::Qq => "qq",
            Self::Kugou => "kugou",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Server => "音乐服务器",
            Self::Radio => "电台",
            Self::Netease => "网易云音乐",
            Self::Qq => "QQ 音乐",
            Self::Kugou => "酷狗音乐",
        }
    }
    /// For a row of buttons.
    pub fn short(self) -> &'static str {
        match self {
            Self::Radio => "网络电台",
            Self::Netease => "网易云",
            Self::Kugou => "酷狗",
            _ => self.label(),
        }
    }
    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }
    pub fn is_web(self) -> bool {
        Self::WEB.contains(&self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlineTrack {
    pub provider: Provider,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// A stream address, a page or the server's name for the song.
    pub locator: String,
    pub length: u32,
    pub artwork: String,
    /// Only members of the service hear all of it.
    pub members: bool,
}

impl OnlineTrack {
    pub fn new(provider: Provider, title: &str, artist: &str, locator: &str) -> Self {
        Self {
            provider,
            title: clip(title.trim(), 160).into(),
            artist: clip(artist.trim(), 160).into(),
            album: String::new(),
            locator: locator.into(),
            length: 0,
            artwork: String::new(),
            members: false,
        }
    }

    pub fn id(&self) -> String {
        let key = format!("{}\n{}", self.provider.key(), self.locator);
        util::sha256_hex(key.as_bytes())[..24].to_string()
    }
}

/// Request an address the user gave or a public service told. Redirects are
/// followed by hand: a public address must not lead into the user's network.
pub async fn open(http: &Http, address: &str) -> Option<Response> {
    let mut address = urls::stream(address).ok()?;
    let own = urls::is_own_network(&address);
    for _ in 0..6 {
        if !own && urls::is_own_network(&address) {
            return None;
        }
        let client = if own { http.lan() } else { http.media() };
        let request = client.get(&address).header("Accept", "*/*").header("Icy-MetaData", "1");
        let response = tokio::time::timeout(PATIENCE, request.send()).await.ok()?.ok()?;
        if !response.status().is_redirection() {
            return response.status().is_success().then_some(response);
        }
        let target = response.headers().get("location").and_then(|l| l.to_str().ok())?;
        let next = Url::parse(&address).and_then(|base| base.join(target)).ok()?;
        address = urls::stream(next.as_str()).ok()?;
    }
    None
}

/// What a station says it is playing, updated while the stream runs.
#[derive(Default)]
pub struct Live {
    pub title: Mutex<String>,
}

pub struct Stream {
    pub source: NetworkSource,
    pub live: Arc<Live>,
}

fn mime_of(response: &Response) -> String {
    let mime = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
    mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
}

/// Start downloading a stream. `changed` is called when its title changes.
pub async fn stream(http: &Arc<Http>, address: &str, changed: impl Fn() + Send + 'static) -> Res<Stream> {
    const FAILED: &str = "暂时连接不上这个音源。";
    let failed = || Fail::Platform(FAILED.into());
    let mut address = address.to_string();
    let mut response = open(http, &address).await.ok_or_else(failed)?;
    // Playlists name the stream itself, sometimes through another playlist.
    for _ in 0..3 {
        let mime = mime_of(&response);
        let path = address.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        let list = mime.contains("mpegurl")
            || mime == "audio/x-scpls"
            || [".m3u8", ".m3u", ".pls"].iter().any(|e| path.ends_with(e) && !mime.starts_with("audio/mpeg"));
        if !list {
            break;
        }
        let base = response.url().to_string();
        let raw = http::body(response, 512 * 1024).await.map_err(|_| Fail::Platform(FAILED.into()))?;
        let text = String::from_utf8_lossy(&raw).into_owned();
        if hls::is_playlist(&text) {
            let source = hls::start(http.clone(), &base, &text).await?;
            return Ok(Stream { source, live: Arc::default() });
        }
        address = first_entry(&text, &base).ok_or_else(|| Fail::Platform("这个播放列表里没有音频地址。".into()))?;
        response = open(http, &address).await.ok_or_else(failed)?;
    }
    let mime = mime_of(&response);
    // Some servers forget the type; the decoder looks at the data anyway.
    if !(mime.is_empty()
        || mime.starts_with("audio/")
        || ["application/ogg", "application/octet-stream", "video/mp4"].contains(&mime.as_str()))
    {
        return platform("这个地址返回的不是音频。");
    }
    let length = response.content_length();
    let interval = response.headers().get("icy-metaint").and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    let live = Arc::new(Live::default());
    let (sender, chunks) = mpsc::channel(64);
    let mut titles = interval.filter(|n| *n > 0).map(|n| Titles::new(n, live.clone()));
    tokio::spawn(async move {
        loop {
            // A stalled station ends the stream instead of hanging forever.
            let item = match tokio::time::timeout(Duration::from_secs(20), response.chunk()).await {
                Ok(Ok(Some(chunk))) => Ok(chunk),
                Ok(Ok(None)) => break,
                _ => Err(std::io::ErrorKind::ConnectionAborted.into()),
            };
            let last = item.is_err();
            let item = item.map(|chunk| match &mut titles {
                Some(titles) => {
                    let (sound, news) = titles.split(chunk);
                    if news {
                        changed();
                    }
                    sound
                }
                None => chunk,
            });
            if matches!(&item, Ok(sound) if sound.is_empty()) {
                continue;
            }
            if sender.send(item).await.is_err() || last {
                break;
            }
        }
    });
    Ok(Stream { source: NetworkSource { chunks, current: Bytes::new(), length, mime }, live })
}

/// The first address inside a `.pls` or plain `.m3u` file.
fn first_entry(text: &str, base: &str) -> Option<String> {
    let line = |line: &str| {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', '[']) {
            return None;
        }
        let entry = match line.split_once('=') {
            Some((name, value)) if name.to_ascii_lowercase().starts_with("file") => value,
            Some(_) if !line.contains("://") => return None,
            _ => line,
        };
        Url::parse(base).ok()?.join(entry.trim()).ok().map(|u| u.to_string())
    };
    text.lines().find_map(line)
}

/// Takes the titles out of a stream that carries them every few kilobytes.
struct Titles {
    every: usize,
    /// Bytes of sound until the next title.
    left: usize,
    /// A title of which only a part has arrived.
    partial: BytesMut,
    live: Arc<Live>,
}

impl Titles {
    fn new(every: usize, live: Arc<Live>) -> Self {
        Self { every, left: every, partial: BytesMut::new(), live }
    }

    /// The sound of a chunk, and whether the title changed.
    fn split(&mut self, mut chunk: Bytes) -> (Bytes, bool) {
        if self.partial.is_empty() && chunk.len() < self.left {
            self.left -= chunk.len();
            return (chunk, false);
        }
        let mut sound = BytesMut::with_capacity(chunk.len());
        let mut news = false;
        while !chunk.is_empty() {
            if self.left > 0 {
                let part = chunk.split_to(self.left.min(chunk.len()));
                self.left -= part.len();
                sound.extend_from_slice(&part);
                continue;
            }
            if self.partial.is_empty() {
                self.partial.extend_from_slice(&chunk.split_to(1));
            }
            let wanted = 1 + self.partial[0] as usize * 16;
            let part = chunk.split_to((wanted - self.partial.len()).min(chunk.len()));
            self.partial.extend_from_slice(&part);
            if self.partial.len() == wanted {
                self.partial.advance(1);
                news |= self.read();
                self.partial.clear();
                self.left = self.every;
            }
        }
        (sound.freeze(), news)
    }

    fn read(&self) -> bool {
        let text = String::from_utf8_lossy(&self.partial);
        let Some((_, rest)) = text.split_once("StreamTitle='") else { return false };
        let title = rest.split("';").next().unwrap_or("").trim();
        let title = clip(title.trim_end_matches('\0'), 160).to_string();
        let mut current = self.live.title.lock();
        let changed = *current != title;
        *current = title;
        changed
    }
}

/// Download a picture. The renderer decodes it later.
pub async fn save_art(http: &Http, address: &str, path: &Path) -> bool {
    if address.is_empty() {
        return false;
    }
    let Some(response) = open(http, address).await else { return false };
    let mime = mime_of(&response);
    // The third is wrong, but what the servers of Netease say.
    if !["image/png", "image/jpeg", "image/jpg", "image/webp"].contains(&mime.as_str()) {
        return false;
    }
    match http::body(response, 4_000_000).await {
        Ok(data) if !data.is_empty() => util::write_private(path, &data).is_ok(),
        _ => false,
    }
}

/// A preview is much shorter than the song it belongs to.
pub fn is_excerpt(expected: u32, actual: f64) -> bool {
    let expected = expected as f64;
    expected > 0.0 && actual > 0.0 && actual < (expected - 8.0).min(expected * 0.85)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_depend_on_the_source() {
        let a = OnlineTrack::new(Provider::Radio, "x", "", "https://a.b/1");
        let b = OnlineTrack::new(Provider::Server, "x", "", "https://a.b/1");
        assert_ne!(a.id(), b.id());
        assert_eq!(a.id().len(), 24);
    }

    #[test]
    fn excerpts() {
        assert!(is_excerpt(240, 30.0) && !is_excerpt(240, 235.0) && !is_excerpt(0, 30.0) && !is_excerpt(240, 0.0));
    }

    #[test]
    fn titles_are_taken_out_of_the_sound() {
        let mut data = Vec::new();
        let mut meta = |text: &str| {
            data.extend([7u8; 10]);
            let blocks = text.len().div_ceil(16);
            data.push(blocks as u8);
            data.extend(text.bytes());
            data.resize(data.len() + blocks * 16 - text.len(), 0);
        };
        meta("StreamTitle='A - It's B';StreamUrl='';");
        meta("");
        meta("StreamTitle='C';");
        for size in [1, 3, 11, 500] {
            let live = Arc::new(Live::default());
            let mut titles = Titles::new(10, live.clone());
            let (mut sound, mut changes) = (0, Vec::new());
            for chunk in data.chunks(size) {
                let (part, news) = titles.split(Bytes::copy_from_slice(chunk));
                assert!(part.iter().all(|b| *b == 7));
                sound += part.len();
                if news {
                    changes.push(live.title.lock().clone());
                }
            }
            assert_eq!(sound, 30, "{size}");
            assert_eq!(changes.last().map(String::as_str), Some("C"));
            if size < 11 {
                assert_eq!(changes, ["A - It's B", "C"]);
            }
        }
    }

    #[test]
    fn plain_playlists() {
        let base = "http://a.b/x/list.pls";
        assert_eq!(first_entry("[playlist]\nNumberOfEntries=1\nFile1=http://c.d/s\n", base).unwrap(), "http://c.d/s");
        assert_eq!(first_entry("#EXTM3U\n#EXTINF:-1,Name\nlive.mp3\n", base).unwrap(), "http://a.b/x/live.mp3");
        assert_eq!(first_entry("http://c.d/s?a=b", base).unwrap(), "http://c.d/s?a=b");
        assert_eq!(first_entry("[playlist]\nVersion=2", base), None);
    }
}
