//! A newer version of this program: getting it, and installing it where the
//! package manager of the system can do that.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use log::{info, warn};
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::mpsc::UnboundedSender;

use crate::desktop::Request;
use crate::http::Http;
use crate::paths::Paths;
use crate::releases::{File, Installed, Release};
use crate::util::{Fail, Res, input, service};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Downloading,
    Installing,
    Done,
    Failed,
}

/// Progress of the current or last update.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Job {
    pub phase: Phase,
    pub percent: u8,
    pub message: String,
}

pub struct Update {
    http: Arc<Http>,
    paths: Paths,
    job: Mutex<Job>,
    changed: Box<dyn Fn() + Send + Sync>,
    requests: UnboundedSender<Request>,
    /// The new version is there. It starts when this one has ended.
    installed: AtomicBool,
}

impl Update {
    pub fn new(
        http: Arc<Http>, paths: Paths, changed: Box<dyn Fn() + Send + Sync>, requests: UnboundedSender<Request>,
    ) -> Arc<Self> {
        // What an installer left behind that has started this version.
        let _ = std::fs::remove_dir_all(paths.cache().join("update"));
        Arc::new(Self { http, paths, job: Mutex::default(), changed, requests, installed: AtomicBool::new(false) })
    }

    pub fn is_installed(&self) -> bool {
        self.installed.load(Ordering::Relaxed)
    }

    pub fn job(&self) -> Job {
        self.job.lock().clone()
    }

    fn set(&self, phase: Phase, percent: u8, message: String) {
        let next = Job { phase, percent, message };
        if std::mem::replace(&mut *self.job.lock(), next.clone()) != next {
            (self.changed)();
        }
    }

    /// Get a version in the background, and install it if possible.
    pub fn start(self: &Arc<Self>, release: &Release, mirror: String) -> Res<()> {
        let Some(file) = release.package.clone() else {
            return input(format!("版本 {} 没有适用于本机的安装包。", release.version));
        };
        if matches!(self.job.lock().phase, Phase::Downloading | Phase::Installing) {
            return input("正在更新，请等它完成。");
        }
        self.set(Phase::Downloading, 0, String::new());
        let (me, version) = (self.clone(), release.version.clone());
        tokio::spawn(async move {
            match me.run(&file, &mirror, &version).await {
                Ok(message) => {
                    me.set(Phase::Done, 100, message);
                    if me.is_installed() {
                        // Pages that are open should still be told.
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        let _ = me.requests.send(Request::Quit);
                    }
                }
                Err(e) => {
                    warn!("更新失败：{e}");
                    me.set(Phase::Failed, 0, e.to_string());
                }
            }
        });
        Ok(())
    }

    async fn run(&self, file: &File, mirror: &str, version: &str) -> Res<String> {
        let report = |share: f32| self.set(Phase::Downloading, (share.min(1.0) * 100.0) as u8, String::new());
        let data = crate::releases::download(&self.http, mirror, file, report).await?;
        let here = Installed::here();
        let folder = if here.replaces_itself() { self.paths.cache().join("update") } else { crate::paths::downloads() };
        let path = folder.join(&file.name);
        let stored = std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&path, data));
        stored.map_err(|_| Fail::Io(format!("无法保存到 {}，请检查磁盘空间和权限。", folder.display())))?;
        let command: &[&str] = match here {
            Installed::Debian => &["/usr/bin/dpkg", "-i"],
            Installed::Rpm => &["/usr/bin/rpm", "-U"],
            Installed::Windows => {
                // It waits until this version has ended, and opens the new one.
                let started = tokio::process::Command::new(&path).args(["/S", "/UPDATE"]).spawn();
                started.map_err(|_| Fail::Service(format!("无法运行安装程序，请手动打开 {}。", path.display())))?;
                self.installed.store(true, Ordering::Relaxed);
                return Ok(format!("正在安装版本 {version}，完成后自动重新打开。"));
            }
            Installed::Mac => {
                let opened = tokio::process::Command::new("open").arg(&path).status().await;
                let place = path.display();
                return Ok(match opened {
                    Ok(status) if status.success() => {
                        "已打开安装包。请退出 Paper Agent，把新版本拖到“应用程序”中替换。".into()
                    }
                    _ => format!("已下载到 {place}。请退出 Paper Agent，打开安装包并替换旧版本。"),
                });
            }
            Installed::Archive => {
                return Ok(format!("已下载到 {}。请退出程序，解压后替换旧文件，再重新打开。", path.display()));
            }
        };
        self.set(Phase::Installing, 100, String::new());
        let result = install(command, &path).await;
        let _ = std::fs::remove_dir_all(&folder);
        result?;
        info!("已安装版本 {version}，正在重新启动。");
        self.installed.store(true, Ordering::Relaxed);
        Ok(format!("版本 {version} 已安装，正在重新启动。"))
    }
}

/// The desktop asks for the password of an administrator.
async fn install(command: &[&str], package: &Path) -> Res<()> {
    let result = tokio::process::Command::new("pkexec").args(command).arg(package).output().await;
    match result.map(|output| output.status.code()) {
        Ok(Some(0)) => Ok(()),
        Ok(Some(126)) => input("没有授权，未安装更新。"),
        Ok(Some(127)) => service("系统没有弹出授权窗口。请在图形桌面中操作，或下载安装包后手动安装。"),
        Ok(_) => service("安装没有完成，请下载安装包后手动安装。"),
        Err(_) => service("系统缺少 pkexec（polkit），请下载安装包后手动安装。"),
    }
}

/// The row of a version for the page.
pub fn row(release: &Release, mirror: &str) -> serde_json::Value {
    let link = |file: &File| if mirror.is_empty() { file.url.clone() } else { format!("{mirror}/{}", file.url) };
    let mut row = serde_json::json!(release);
    row["newer"] = crate::releases::newer(&release.version, env!("CARGO_PKG_VERSION")).into();
    row["link"] = release.package.as_ref().map(link).into();
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_goes_through_the_mirror() {
        let url = "https://github.com/kxhhsn/paper-agent/releases/download/v9.0.0/paper-agent_9.0.0_amd64.deb";
        let file = File { name: "x".into(), size: 1, url: url.into(), sha256: String::new() };
        let release = Release {
            version: "9.0.0".into(),
            published: String::new(),
            notes: String::new(),
            preview: false,
            page: String::new(),
            firmware: Default::default(),
            package: Some(file),
        };
        assert_eq!(row(&release, "https://m.example")["link"], format!("https://m.example/{url}"));
        assert_eq!((&row(&release, "")["link"], &row(&release, "")["newer"]), (&url.into(), &true.into()));
        assert!(row(&Release { package: None, ..release }, "")["link"].is_null());
    }
}
