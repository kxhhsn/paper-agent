//! Window, tray and browser on a Linux desktop.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use log::{info, warn};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::UnboundedReceiver;

use super::tray::TrayIcon;
use super::{Mode, Request, entry};
use crate::app::App;

/// The window's process. It ends when this is dropped.
struct Window {
    process: Child,
    input: ChildStdin,
}

impl Window {
    /// `None` if this computer cannot show a window.
    async fn open(app: &App, token: Option<String>) -> Option<Self> {
        let program = crate::paths::program()?;
        let mut command = Command::new(program);
        command
            .args(["window", "--url", &app.address()])
            .arg("--state")
            .arg(app.core.paths.file("window.json"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(token) = token {
            command.env("XDG_ACTIVATION_TOKEN", &token).env("DESKTOP_STARTUP_ID", token);
        }
        let mut process = command.spawn().ok()?;
        let input = process.stdin.take()?;
        let mut lines = BufReader::new(process.stdout.take()?).lines();
        match tokio::time::timeout(Duration::from_secs(20), lines.next_line()).await {
            Ok(Ok(Some(line))) if line == "ready" => Some(Self { process, input }),
            _ => None,
        }
    }

    async fn show(&mut self, token: Option<String>) -> bool {
        let line = format!("show {}\n", token.unwrap_or_default());
        self.input.write_all(line.as_bytes()).await.is_ok()
    }
}

fn browse(app: &App) {
    let opened = std::process::Command::new("xdg-open")
        .arg(app.address())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match opened {
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(_) => warn!("无法打开浏览器，请手动访问 {}", app.address()),
    }
}

/// Serve the desktop until the user quits.
pub fn run(runtime: &Runtime, app: Arc<App>, mode: Mode, requests: UnboundedReceiver<Request>) {
    runtime.block_on(serve(app, mode, requests));
}

async fn serve(app: Arc<App>, mode: Mode, mut requests: UnboundedReceiver<Request>) {
    let has_display =
        ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()));
    let desktop = mode != Mode::Headless && has_display;
    let mut shown = app.core.summary();
    let tray = if desktop { TrayIcon::show(app.requests(), shown.clone(), entry::autostart()).await } else { None };
    if mode == Mode::Window {
        let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
        let _ = app.requests().send(Request::Open(token));
    }
    // Children must not reuse a permission that was given to this start.
    // SAFETY: nothing else reads or changes the environment at this point.
    unsafe {
        std::env::remove_var("XDG_ACTIVATION_TOKEN");
        std::env::remove_var("DESKTOP_STARTUP_ID");
    }
    let mut window: Option<Window> = None;
    let mut versions = app.core.versions();
    // The tray changes rarely; spare it the frequent updates.
    let mut due: Option<tokio::time::Instant> = None;
    loop {
        let closed = async {
            match &mut window {
                Some(window) => drop(window.process.wait().await),
                None => std::future::pending().await,
            }
        };
        let settled = async {
            match due {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            request = requests.recv() => match request {
                Some(Request::Open(token)) if !has_display => {
                    drop(token);
                    info!("没有图形桌面，请在浏览器中打开 {}", app.address());
                }
                Some(Request::Open(token)) => {
                    let shown = match &mut window {
                        Some(window) => window.show(token.clone()).await,
                        None => false,
                    };
                    if !shown {
                        window = Window::open(&app, token).await;
                        if window.is_none() {
                            info!("没有可用的窗口组件（WebKitGTK），改用浏览器打开。");
                            browse(&app);
                        }
                    }
                }
                Some(Request::Browse) => browse(&app),
                Some(Request::Autostart(on)) => {
                    if let Err(e) = entry::set_autostart(on) {
                        warn!("{e}");
                    }
                    if let Some(tray) = &tray {
                        tray.update(shown.clone(), entry::autostart()).await;
                    }
                    app.core.touch();
                }
                Some(Request::Quit) | None => return,
            },
            _ = closed => window = None,
            changed = versions.changed(), if tray.is_some() && due.is_none() => {
                if changed.is_err() {
                    return;
                }
                due = Some(tokio::time::Instant::now() + Duration::from_millis(500));
            }
            () = settled => {
                due = None;
                versions.borrow_and_update();
                let status = app.core.summary();
                if status != shown && let Some(tray) = &tray {
                    shown = status;
                    tray.update(shown.clone(), entry::autostart()).await;
                }
            }
        }
    }
}
