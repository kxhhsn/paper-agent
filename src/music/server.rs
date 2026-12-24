//! The user's own music server, spoken to in the language Navidrome, Jellyfin
//! plug-ins, Airsonic, Gonic and many others share (Subsonic API).

use std::path::PathBuf;
use std::time::Duration;

use md5::{Digest, Md5};
use parking_lot::Mutex;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::library::Lyrics;
use super::online::{OnlineTrack, Provider, RESULT_LIMIT};
use crate::config::MusicServer;
use crate::http::{self, Http};
use crate::urls;
use crate::util::{self, Fail, Res, platform};

const PATIENCE: Duration = Duration::from_secs(12);

/// The password, usable only with the address and user it was entered for.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Secret {
    url: String,
    user: String,
    password: String,
}

pub struct Server {
    file: PathBuf,
    secret: Mutex<Option<Secret>>,
}

fn escape(text: &str) -> String {
    utf8_percent_encode(text, NON_ALPHANUMERIC).to_string()
}

impl Server {
    pub fn new(file: PathBuf) -> Self {
        Self { file, secret: Mutex::new(None) }
    }

    fn secret(&self) -> Secret {
        let read = || std::fs::read(&self.file).ok().and_then(|raw| serde_json::from_slice(&raw).ok());
        self.secret.lock().get_or_insert_with(|| read().unwrap_or_default()).clone()
    }

    pub fn password(&self) -> String {
        self.secret().password
    }

    pub fn set_password(&self, server: &MusicServer, password: &str) -> Res<()> {
        if password.len() > 500 || password.contains(['\n', '\r']) {
            return Err(Fail::Input("音乐服务器的密码无效。".into()));
        }
        let secret = Secret { url: server.url.clone(), user: server.user.clone(), password: password.into() };
        util::write_json(&self.file, &secret).map_err(|_| Fail::Io("无法保存音乐服务器的密码。".into()))?;
        *self.secret.lock() = Some(secret);
        Ok(())
    }

    pub fn is_ready(&self, server: &MusicServer) -> bool {
        let secret = self.secret();
        !server.url.is_empty() && secret.url == server.url && secret.user == server.user && !secret.password.is_empty()
    }

    /// Address of a request. The password itself is never sent.
    fn address(&self, server: &MusicServer, method: &str, arguments: &str) -> Res<String> {
        if !self.is_ready(server) {
            return platform("请先在控制页的“音乐 - 音乐服务器”中填写地址、用户名和密码。");
        }
        let salt = util::random_hex(8);
        let token = util::hex(&Md5::digest(format!("{}{salt}", self.secret().password)));
        let user = escape(&server.user);
        Ok(format!("{}/rest/{method}?u={user}&t={token}&s={salt}&v=1.16.1&c=PaperAgent&f=json{arguments}", server.url))
    }

    async fn ask(&self, http: &Http, server: &MusicServer, method: &str, arguments: &str) -> Res<Value> {
        let address = self.address(server, method, arguments)?;
        let client = if urls::is_own_network(&address) { http.lan() } else { http.web() };
        let answer = http::json(client.get(address).timeout(PATIENCE), 8 * 1024 * 1024).await;
        let Ok((200, mut data)) = answer else {
            return platform("音乐服务器没有响应，请检查地址和网络。");
        };
        let answer = data["subsonic-response"].take();
        if answer["status"] == "ok" {
            return Ok(answer);
        }
        match answer["error"]["code"].as_i64() {
            Some(40 | 41 | 44) => platform("音乐服务器的用户名或密码不对。"),
            Some(_) => platform("音乐服务器拒绝了请求。"),
            None => platform("这个地址不是支持 Subsonic 接口的音乐服务器。"),
        }
    }

    pub async fn test(&self, http: &Http, server: &MusicServer) -> Res<()> {
        self.ask(http, server, "ping", "").await.map(drop)
    }

    pub async fn search(&self, http: &Http, server: &MusicServer, words: &str) -> Res<Vec<OnlineTrack>> {
        let arguments = format!("&query={}&songCount={RESULT_LIMIT}&artistCount=0&albumCount=0", escape(words));
        let answer = self.ask(http, server, "search3", &arguments).await?;
        Ok(songs(&answer["searchResult3"]["song"]))
    }

    /// Songs without any wish.
    pub async fn random(&self, http: &Http, server: &MusicServer) -> Res<Vec<OnlineTrack>> {
        let answer = self.ask(http, server, "getRandomSongs", "&size=50").await?;
        Ok(songs(&answer["randomSongs"]["song"]))
    }

    /// Name and identifier of the user's playlists.
    pub async fn playlists(&self, http: &Http, server: &MusicServer) -> Res<Vec<(String, String)>> {
        let answer = self.ask(http, server, "getPlaylists", "").await?;
        let row = |r: &Value| Some((r["name"].as_str()?.to_string(), text(&r["id"])?));
        Ok(answer["playlists"]["playlist"].as_array().into_iter().flatten().filter_map(row).collect())
    }

    pub async fn playlist(&self, http: &Http, server: &MusicServer, id: &str) -> Res<Vec<OnlineTrack>> {
        let answer = self.ask(http, server, "getPlaylist", &format!("&id={}", escape(id))).await?;
        Ok(songs(&answer["playlist"]["entry"]))
    }

    /// Address of a song as it is, or `converted` by the server for a file
    /// that cannot be played while it arrives.
    pub fn stream(&self, server: &MusicServer, track: &OnlineTrack, converted: bool) -> Res<String> {
        let format = if converted { "mp3&maxBitRate=320" } else { "raw" };
        self.address(server, "stream", &format!("&id={}&format={format}", escape(&track.locator)))
    }

    pub fn cover(&self, server: &MusicServer, track: &OnlineTrack) -> Option<String> {
        let id = Some(&track.artwork).filter(|a| !a.is_empty())?;
        self.address(server, "getCoverArt", &format!("&id={}&size=600", escape(id))).ok()
    }

    /// Lyrics with times. Servers without them answer with an error.
    pub async fn lyrics(&self, http: &Http, server: &MusicServer, track: &OnlineTrack) -> Lyrics {
        let arguments = format!("&id={}", escape(&track.locator));
        let answer = self.ask(http, server, "getLyricsBySongId", &arguments).await.unwrap_or_default();
        let lists = answer["lyricsList"]["structuredLyrics"].as_array().cloned().unwrap_or_default();
        let Some(list) = lists.iter().find(|l| l["synced"] == true) else { return Vec::new() };
        let offset = list["offset"].as_f64().unwrap_or(0.0);
        let line = |l: &Value| {
            let time = (l["start"].as_f64()? + offset).max(0.0) / 1000.0;
            Some((time, l["value"].as_str()?.trim().to_string()))
        };
        list["line"].as_array().into_iter().flatten().filter_map(line).collect()
    }
}

/// Identifiers are texts or numbers, depending on the server.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn songs(rows: &Value) -> Vec<OnlineTrack> {
    let row = |r: &Value| {
        let words = |name: &str| r[name].as_str().unwrap_or("");
        let mut track = OnlineTrack::new(Provider::Server, r["title"].as_str()?, words("artist"), &text(&r["id"])?);
        track.album = util::clip(words("album"), 160).to_string();
        track.length = r["duration"].as_u64().unwrap_or(0).min(86400) as u32;
        track.artwork = text(&r["coverArt"]).unwrap_or_default();
        Some(track)
    };
    rows.as_array().into_iter().flatten().filter_map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_carry_a_token_instead_of_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::new(dir.path().join("server.json"));
        let config = MusicServer { url: "http://nas:4533".into(), user: "me".into() };
        assert!(server.address(&config, "ping", "").is_err());
        server.set_password(&config, "sesame").unwrap();
        let address = Server::new(dir.path().join("server.json")).address(&config, "ping", "&id=1").unwrap();
        assert!(address.starts_with("http://nas:4533/rest/ping?u=me&t=") && !address.contains("sesame"));
        let field = |name: &str| address.split(['?', '&']).find_map(|p| p.strip_prefix(name)).unwrap().to_string();
        assert_eq!(field("t="), util::hex(&Md5::digest(format!("sesame{}", field("s=")))));
        // Another address must not get to see it.
        let other = MusicServer { url: "http://evil:4533".into(), user: "me".into() };
        assert!(server.address(&other, "ping", "").is_err());
    }

    #[test]
    fn songs_of_different_servers() {
        let rows = json!([{"id": "a1", "title": "晴天", "artist": "周杰伦", "album": "叶惠美", "duration": 269, "coverArt": "al-1"},
            {"id": 7, "title": "x"}, {"title": "no id"}]);
        let found = songs(&rows);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].album.as_str(), found[0].length, found[1].locator.as_str()), ("叶惠美", 269, "7"));
    }
}
