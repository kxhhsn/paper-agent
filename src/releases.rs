//! Versions of this project on GitHub, and getting their files.

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use log::{debug, info};
use serde::Serialize;
use serde_json::Value;

use crate::firmware::Board;
use crate::http::{self, Http, HttpError};
use crate::util::{self, Fail, Res, clip, service};

/// Where every version comes from. This is not a setting, because what is
/// installed from there may do everything on this computer.
pub const REPOSITORY: &str = "kxhhsn/paper-agent";

/// Passes on files of GitHub where that is slow or cannot be reached. The
/// whole address of a file is put behind it.
pub const MIRROR: &str = "https://github.662002.xyz";

/// The checksums of all files of the newest version.
const SUMS: &str = "SHA256SUMS.txt";
const LARGEST: usize = 64 * 1024 * 1024;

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
    /// The program for this computer.
    pub package: Option<File>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct File {
    pub name: String,
    /// In bytes, 0 if it is not known yet.
    pub size: u64,
    pub url: String,
    #[serde(skip)]
    pub sha256: String,
}

/// How this program was installed, which decides how it is upgraded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    Debian,
    Rpm,
    Windows,
    Mac,
    /// Somebody unpacked it.
    Archive,
}

impl Installed {
    pub fn here() -> Self {
        static HERE: LazyLock<Installed> = LazyLock::new(|| {
            let knows = |program: &str| {
                let answer = std::process::Command::new(program).args(["-q", "paper-agent"]).output();
                answer.is_ok_and(|answer| answer.status.success())
            };
            match std::env::consts::OS {
                "windows" => Installed::Windows,
                "macos" => Installed::Mac,
                _ if Path::new("/var/lib/dpkg/info/paper-agent.list").is_file() => Installed::Debian,
                _ if knows("rpm") => Installed::Rpm,
                _ => Installed::Archive,
            }
        });
        *HERE
    }

    /// Whether the new version can take the place of this one by itself.
    pub fn replaces_itself(self) -> bool {
        matches!(self, Self::Debian | Self::Rpm | Self::Windows)
    }

    /// How the name of the right package ends.
    fn ending(self) -> &'static str {
        let arm = cfg!(target_arch = "aarch64");
        match self {
            Self::Windows => "-windows-x86_64-setup.exe",
            Self::Mac => "-macos-arm64.dmg",
            Self::Debian if arm => "_arm64.deb",
            Self::Debian => "_amd64.deb",
            Self::Rpm if arm => ".aarch64.rpm",
            Self::Rpm => ".x86_64.rpm",
            Self::Archive if arm => "-linux-aarch64.tar.gz",
            Self::Archive => "-linux-x86_64.tar.gz",
        }
    }
}

/// Sort the files of a version by what they are for.
fn sorted(files: &[File]) -> (HashMap<&'static str, File>, Option<File>) {
    let firmware = |board: Board| {
        let wanted = format!("paper-agent-{}-", board.id());
        let file = files.iter().find(|f| f.name.starts_with(&wanted) && f.name.ends_with(".bin"))?;
        Some((board.id(), file.clone()))
    };
    let ending = Installed::here().ending();
    let package = files.iter().find(|f| f.name.starts_with("paper-agent") && f.name.ends_with(ending));
    (Board::ALL.into_iter().filter_map(firmware).collect(), package.cloned())
}

fn read(row: &Value) -> Option<Release> {
    if row["draft"] == true {
        return None;
    }
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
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
    let files: Vec<File> = row["assets"].as_array()?.iter().filter_map(file).collect();
    let (firmware, package) = sorted(&files);
    Some(Release {
        version: text(&row["tag_name"]).trim_start_matches('v').to_string(),
        published: text(&row["published_at"]).chars().take(10).collect(),
        notes: clip(&text(&row["body"]), 4000).to_string(),
        preview: row["prerelease"] == true,
        page: text(&row["html_url"]),
        firmware,
        package,
    })
}

/// Published versions, newest first. The list and its checksums come from
/// GitHub itself. Only if that cannot be reached, the mirror is asked for the
/// newest version.
pub async fn list(http: &Http, mirror: &str) -> Res<Vec<Release>> {
    match ask_github(http, if mirror.is_empty() { 20 } else { 8 }).await {
        Err(problem) if !mirror.is_empty() => match newest(http, mirror).await {
            Some(release) => {
                info!("GitHub 无法访问，已从镜像读取最新版本。");
                Ok(vec![release])
            }
            None => Err(problem),
        },
        answer => answer,
    }
}

async fn ask_github(http: &Http, seconds: u64) -> Res<Vec<Release>> {
    let request = http
        .github()
        .get(format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=20"))
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(seconds));
    let (status, data) = http::json(request, 4 * 1024 * 1024).await.map_err(|e| {
        debug!("releases: {e:?}");
        Fail::Service("无法连接 GitHub，请检查网络或系统代理。".into())
    })?;
    match status {
        200 => {}
        403 | 429 => return service("GitHub 暂时限制了访问次数，请过一会儿再试。"),
        _ => return service(format!("GitHub 返回了错误（{status}），请稍后再试。")),
    }
    Ok(data.as_array().into_iter().flatten().filter_map(read).collect())
}

/// A mirror only passes on files. The one with the checksums names all others.
async fn newest(http: &Http, mirror: &str) -> Option<Release> {
    let address = format!("{mirror}/https://github.com/{REPOSITORY}/releases/latest/download/{SUMS}");
    let response = http.github().get(address).timeout(Duration::from_secs(20)).send().await.ok()?;
    if response.status() != 200 {
        return None;
    }
    let raw = http::body(response, 64 * 1024).await.ok()?;
    by_checksums(std::str::from_utf8(&raw).ok()?)
}

fn by_checksums(text: &str) -> Option<Release> {
    let rows: Vec<(&str, &str)> = text.lines().filter_map(|line| line.split_once("  ")).collect();
    // This name is followed by nothing but the version.
    let version = rows.iter().find_map(|(_, name)| {
        let version = name.strip_prefix("paper-agent-papers3-v")?.strip_suffix(".bin")?;
        version.bytes().all(|b| b.is_ascii_alphanumeric() || b"-+.".contains(&b)).then_some(version)
    })?;
    let file = |&(sha256, name): &(&str, &str)| {
        let known = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
        let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+.".contains(&b));
        (known && plain).then(|| File {
            name: name.into(),
            size: 0,
            url: format!("https://github.com/{REPOSITORY}/releases/download/v{version}/{name}"),
            sha256: sha256.to_ascii_lowercase(),
        })
    };
    let files: Vec<File> = rows.iter().filter_map(file).collect();
    let (firmware, package) = sorted(&files);
    Some(Release {
        version: version.into(),
        published: String::new(),
        notes: String::new(),
        preview: false,
        page: format!("https://github.com/{REPOSITORY}/releases/tag/v{version}"),
        firmware,
        package,
    })
}

/// Download a file, reporting the share received, and check it. The mirror
/// goes first; what it cannot give comes from GitHub.
pub async fn download(http: &Http, mirror: &str, file: &File, progress: impl Fn(f32)) -> Res<Vec<u8>> {
    let mut problem = None;
    if !mirror.is_empty() {
        match fetch(http, &format!("{mirror}/{}", file.url), file, &progress).await {
            Ok(data) => return Ok(data),
            Err(e) => {
                info!("镜像没有提供 {}，改为直接从 GitHub 下载。", file.name);
                problem = Some(e);
            }
        }
    }
    fetch(http, &file.url, file, &progress).await.map_err(|e| problem.unwrap_or(e))
}

async fn fetch(http: &Http, address: &str, file: &File, progress: &impl Fn(f32)) -> Res<Vec<u8>> {
    const PATIENCE: Duration = Duration::from_secs(30);
    let broken = || Fail::Service("下载中断，请检查网络、镜像地址或系统代理后重试。".into());
    let sent = tokio::time::timeout(PATIENCE, http.github().get(address).send()).await;
    let mut response = sent.map_err(|_| broken())?.map_err(|_| broken())?;
    if response.status() != 200 {
        return Err(broken());
    }
    let size = if file.size > 0 { file.size } else { response.content_length().unwrap_or(0) };
    if size as usize > LARGEST {
        return service("文件太大，没有下载。");
    }
    let mut data = Vec::with_capacity(size as usize);
    loop {
        // A stalled download is an error, a slow one is not.
        let chunk = tokio::time::timeout(PATIENCE, response.chunk()).await.map_err(|_| broken())?;
        let Some(chunk) = chunk.map_err(|_| broken())? else { break };
        data.extend_from_slice(&chunk);
        if data.len() > LARGEST {
            return service("文件太大，没有下载。");
        }
        progress(data.len() as f32 / size.max(1) as f32);
    }
    if util::sha256_hex(&data) != file.sha256 {
        return service("下载的文件和 GitHub 上登记的校验值不一致，没有使用。请重试。");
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
            {"name": "paper-agent-other-v1.2.0.bin", "size": 6, "digest": format!("sha256:{sha}"),
             "browser_download_url": "https://github.com/a/b/releases/download/v1.2.0/paper-agent-other-v1.2.0.bin"}]});
        let release = read(&row).unwrap();
        assert_eq!((release.version.as_str(), release.published.as_str()), ("1.2.0", "2026-12-01"));
        assert_eq!(release.firmware["papers3"].sha256, "ab".repeat(32));
        assert_eq!((release.firmware["papers3"].size, release.firmware.len()), (5, 1));
        let mut other = row.clone();
        other["assets"][1]["browser_download_url"] = json!("https://evil.example/x.bin");
        assert!(read(&other).unwrap().firmware.is_empty());
        other = row.clone();
        other["assets"][1]["digest"] = Value::Null;
        assert!(!read(&other).unwrap().firmware.contains_key("papers3"));
        other["draft"] = json!(true);
        assert_eq!(read(&other), None);
    }

    #[test]
    fn the_checksums_name_the_newest_version() {
        let sum = "ab".repeat(32);
        let text = format!(
            "{sum}  firmware-licenses.txt\n{sum}  install-server.sh\n{sum}  paper-agent-1.6.0-1.aarch64.rpm\n\
             {sum}  paper-agent-1.6.0-1.x86_64.rpm\n{sum}  paper-agent-1.6.0-linux-aarch64.tar.gz\n\
             {sum}  paper-agent-1.6.0-linux-x86_64.tar.gz\n{sum}  paper-agent-1.6.0-macos-arm64.dmg\n\
             {sum}  paper-agent-1.6.0-windows-x86_64-setup.exe\n{sum}  paper-agent-papers3-v1.6.0.bin\n\
             {sum}  paper-agent-server-1.6.0-aarch64.tar.gz\n{sum}  paper-agent-server-1.6.0-x86_64.tar.gz\n\
             {sum}  paper-agent_1.6.0_amd64.deb\n{sum}  paper-agent_1.6.0_arm64.deb\n{sum}  ../../evil.bin\n"
        );
        let release = by_checksums(&text).unwrap();
        assert_eq!((release.version.as_str(), release.preview), ("1.6.0", false));
        let firmware = &release.firmware["papers3"];
        let folder = "https://github.com/kxhhsn/paper-agent/releases/download/v1.6.0";
        assert_eq!(firmware.url, format!("{folder}/paper-agent-papers3-v1.6.0.bin"));
        assert_eq!((firmware.sha256.as_str(), firmware.size), (sum.as_str(), 0));
        let package = release.package.unwrap();
        assert!(package.name.contains("1.6.0") && package.url.starts_with(folder), "{package:?}");
        assert_eq!(by_checksums("<!DOCTYPE html>"), None);
        // Every way to install the program has a package of its own, and none gets that of a server.
        let names: Vec<&str> = text.lines().filter_map(|line| line.split_whitespace().nth(1)).collect();
        for way in [Installed::Debian, Installed::Rpm, Installed::Windows, Installed::Mac, Installed::Archive] {
            let fitting: Vec<&&str> = names.iter().filter(|name| name.ends_with(way.ending())).collect();
            assert!(fitting.len() == 1 && !fitting[0].contains("server"), "{way:?} {fitting:?}");
        }
        assert_eq!(by_checksums(&format!("{sum}  paper-agent-papers3-v1/../x.bin")), None);
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert!(newer("1.10.0", "1.9.3") && newer("2.0.0", "1.9.9"));
        assert!(!newer("1.2.0", "1.2.0") && !newer("1.2.0-beta", "1.2.0") && !newer("0.9", "1.0"));
    }
}
