//! The community's directory of radio stations, <https://www.radio-browser.info>.

use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Serialize;
use serde_json::Value;

use crate::config::Link;
use crate::http::{self, Http};
use crate::sound::{alike, latin};
use crate::urls;
use crate::util::{Fail, Res, clip};

const MIRRORS: [&str; 3] = ["all.api.radio-browser.info", "de1.api.radio-browser.info", "fi1.api.radio-browser.info"];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Station {
    pub name: String,
    pub url: String,
    pub country: String,
    /// Codec and bit rate, for people who care.
    pub detail: String,
}

/// Stations with these words in their name; popular ones without any words.
pub async fn search(http: &Http, words: &str) -> Res<Vec<Station>> {
    let words = words.trim();
    let filter = if words.is_empty() {
        "countrycode=CN".to_string()
    } else {
        format!("name={}", utf8_percent_encode(words, NON_ALPHANUMERIC))
    };
    for mirror in MIRRORS {
        let url = format!(
            "https://{mirror}/json/stations/search?{filter}&limit=60&hidebroken=true&order=clickcount&reverse=true"
        );
        let request = http.web().get(url).timeout(Duration::from_secs(9));
        if let Ok((200, rows)) = http::json(request, 4 * 1024 * 1024).await {
            return Ok(read(&rows));
        }
    }
    Err(Fail::Platform("电台目录暂时连接不上，请稍后再试。".into()))
}

fn read(rows: &Value) -> Vec<Station> {
    let mut found: Vec<Station> = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let text = |name: &str| row[name].as_str().unwrap_or("").trim();
        let Ok(url) = urls::stream(text("url_resolved")).or_else(|_| urls::stream(text("url"))) else { continue };
        let name: String = clip(text("name"), 80).split_whitespace().collect::<Vec<_>>().join(" ");
        let codec = text("codec").to_uppercase();
        let playable = ["MP3", "AAC", "AAC+", "OGG", "FLAC", "UNKNOWN", ""].contains(&codec.as_str());
        if name.is_empty() || !playable || found.iter().any(|s| s.url == url || s.name == name) {
            continue;
        }
        let rate = row["bitrate"].as_u64().filter(|r| *r > 0).map(|r| format!("{r} kbps"));
        let codec = Some(codec).filter(|c| !c.is_empty() && c != "UNKNOWN");
        let detail = codec.into_iter().chain(rate).collect::<Vec<_>>().join(" ");
        found.push(Station { name, url, country: text("country").to_string(), detail });
    }
    found.truncate(40);
    found
}

/// Saved stations a request means, by their written name or by its sound.
pub fn saved<'a>(stations: &'a [Link], words: &str) -> Vec<&'a Link> {
    let words = words.trim();
    if words.is_empty() {
        return stations.iter().collect();
    }
    let key = |text: &str| -> String { text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect() };
    let wanted = key(words);
    let named: Vec<&Link> = stations.iter().filter(|s| !wanted.is_empty() && key(&s.name).contains(&wanted)).collect();
    if !named.is_empty() {
        return named;
    }
    stations.iter().filter(|s| alike(&s.name, words) || latin(&s.name) == latin(words)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn directory_rows() {
        let row = |name: &str, url: &str, codec: &str| json!({"name": name, "url": url, "url_resolved": "", "codec": codec, "bitrate": 128, "country": "China"});
        let rows = json!([
            row("CNR-3  音乐之声", "https://a.b/i.m3u8", "UNKNOWN"),
            row("x", "https://a.b/i.m3u8", "MP3"),
            row("y", "ftp://x/", "MP3"),
            row("z", "http://c.d:8000/s", "MP3"),
            row("w", "http://e.f/", "FLV"),
            5
        ]);
        let found = read(&rows);
        assert_eq!(found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["CNR-3 音乐之声", "z"]);
        assert_eq!((found[0].detail.as_str(), found[1].detail.as_str()), ("128 kbps", "MP3 128 kbps"));
    }

    #[test]
    fn saved_stations_by_sound() {
        let list: Vec<Link> =
            ["中国之声", "音乐之声", "Groove Salad"].map(|n| Link { name: n.into(), url: n.into() }).into();
        let names = |words: &str| saved(&list, words).iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("音乐之声"), ["音乐之声"]);
        assert_eq!(names("音乐知声"), ["音乐之声"], "misheard");
        assert_eq!(names("groove"), ["Groove Salad"]);
        assert_eq!(names("").len(), 3);
        assert!(names("晴天").is_empty());
    }
}
