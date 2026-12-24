//! Versions published on GitHub.

use std::collections::HashMap;
use std::time::Duration;

use log::debug;
use serde::Serialize;
use serde_json::Value;

use super::image::Board;
use crate::http::{self, Http, HttpError};
use crate::util::{self, Fail, Res, clip, service};

const LARGEST: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Release {
    pub version: String,
    pub published: String,
    pub notes: String,
    pub preview: bool,
    /// Page with everything that belongs to this version.
    pub page: String,
    /// One file for each board.
    pub firmware: HashMap<&'static str, File>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct File {
    pub name: String,
    pub size: u64,
    #[serde(skip)]
    pub url: String,
    #[serde(skip)]
    pub sha256: String,
}

fn read(row: &Value) -> Option<Release> {
    if row["draft"] == true {
        return None;
    }
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let assets = row["assets"].as_array()?;
    let file = |asset: &Value| {
        let url = text(&asset["browser_download_url"]);
        let sha256 = text(&asset["digest"]).strip_prefix("sha256:").unwrap_or("").to_ascii_lowercase();
        (url.starts_with("https://github.com/") && sha256.len() == 64).then(|| File {
            name: text(&asset["name"]),
            size: asset["size"].as_u64().unwrap_or(0),
            url,
            sha256,
        })
    };
    let firmware = |board: Board| {
        let wanted = format!("paper-agent-{}", board.id());
        let asset = assets.iter().find(|a| {
            let name = a["name"].as_str().unwrap_or("");
            name.starts_with(&wanted) && name.ends_with(".bin")
        })?;
        Some((board.id(), file(asset)?))
    };
    Some(Release {
        version: text(&row["tag_name"]).trim_start_matches('v').to_string(),
        published: text(&row["published_at"]).chars().take(10).collect(),
        notes: clip(&text(&row["body"]), 4000).to_string(),
        preview: row["prerelease"] == true,
        page: text(&row["html_url"]),
        firmware: Board::ALL.into_iter().filter_map(firmware).collect(),
    })
}

/// Published versions, newest first.
pub async fn list(http: &Http, repository: &str) -> Res<Vec<Release>> {
    let request = http
        .github()
        .get(format!("https://api.github.com/repos/{repository}/releases?per_page=20"))
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20));
    let (status, data) = http::json(request, 4 * 1024 * 1024).await.map_err(|e| {
        debug!("releases: {e:?}");
        Fail::Service("无法连接 GitHub，请检查网络或系统代理。".into())
    })?;
    match status {
        200 => {}
        403 | 429 => return service("GitHub 暂时限制了访问次数，请过一会儿再试。"),
        404 => return service(format!("GitHub 上没有找到公开仓库 {repository}。")),
        _ => return service(format!("GitHub 返回了错误（{status}），请稍后再试。")),
    }
    Ok(data.as_array().into_iter().flatten().filter_map(read).collect())
}

/// Download a file, reporting the share received, and check it.
pub async fn download(http: &Http, file: &File, progress: impl Fn(f32)) -> Res<Vec<u8>> {
    let broken = || Fail::Service("固件下载中断，请检查网络或系统代理后重试。".into());
    if file.size as usize > LARGEST {
        return service("固件文件太大。");
    }
    let mut response = http.github().get(&file.url).send().await.map_err(|_| broken())?;
    if response.status() != 200 {
        return Err(broken());
    }
    let mut data = Vec::with_capacity(file.size as usize);
    loop {
        // A stalled download is an error, a slow one is not.
        let chunk = tokio::time::timeout(Duration::from_secs(30), response.chunk()).await.map_err(|_| broken())?;
        let Some(chunk) = chunk.map_err(|_| broken())? else { break };
        data.extend_from_slice(&chunk);
        if data.len() > LARGEST {
            return service("固件文件太大。");
        }
        progress(data.len() as f32 / file.size.max(1) as f32);
    }
    if util::sha256_hex(&data) != file.sha256 {
        return service("下载的固件和 GitHub 上登记的校验值不一致，没有刷写。请重试。");
    }
    Ok(data)
}

impl From<HttpError> for Fail {
    fn from(_: HttpError) -> Self {
        Fail::Service("网络请求失败。".into())
    }
}

/// Whether `candidate` is a later version than `current`.
pub fn newer(candidate: &str, current: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
    };
    parts(candidate) > parts(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn releases_are_read_with_their_checksums() {
        let sha = "AB".repeat(32);
        let row = json!({"tag_name": "v1.2.0", "draft": false, "prerelease": false, "published_at": "2026-12-01T10:00:00Z", "body": "x",
            "html_url": "https://github.com/a/b/releases/tag/v1.2.0", "assets": [
            {"name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/a/b/x"},
            {"name": "paper-agent-papers3-v1.2.0.bin", "size": 5, "digest": format!("sha256:{sha}"),
             "browser_download_url": "https://github.com/a/b/releases/download/v1.2.0/paper-agent-papers3-v1.2.0.bin"},
            {"name": "paper-agent-m5paper-v1.2.0.bin", "size": 6, "digest": format!("sha256:{sha}"),
             "browser_download_url": "https://github.com/a/b/releases/download/v1.2.0/paper-agent-m5paper-v1.2.0.bin"}]});
        let release = read(&row).unwrap();
        assert_eq!((release.version.as_str(), release.published.as_str()), ("1.2.0", "2026-12-01"));
        assert_eq!(release.firmware["papers3"].sha256, "ab".repeat(32));
        assert_eq!((release.firmware["papers3"].size, release.firmware["m5paper"].size), (5, 6));
        let mut other = row.clone();
        other["assets"][1]["browser_download_url"] = json!("https://evil.example/x.bin");
        assert_eq!(read(&other).unwrap().firmware.into_keys().collect::<Vec<_>>(), ["m5paper"]);
        other = row.clone();
        other["assets"][1]["digest"] = Value::Null;
        assert!(!read(&other).unwrap().firmware.contains_key("papers3"));
        other["draft"] = json!(true);
        assert_eq!(read(&other), None);
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert!(newer("1.10.0", "1.9.3") && newer("2.0.0", "1.9.9"));
        assert!(!newer("1.2.0", "1.2.0") && !newer("1.2.0-beta", "1.2.0") && !newer("0.9", "1.0"));
    }
}
