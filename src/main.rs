//! Command line entry point.

// A program with a window needs no console on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use log::{error, info};
use paper_agent::app::App;
use paper_agent::audio::Audio;
use paper_agent::desktop::instance::{Instance, is_other_version, replace_other, show_other};
use paper_agent::desktop::{self, Mode, Request};
use paper_agent::firmware::{self, Image, Step};
use paper_agent::http::Http;
use paper_agent::logging;
use paper_agent::paths::Paths;
use paper_agent::server::login::Login;

const HELP: &str = "\
Paper Agent —— 墨水屏看板与语音助手

用法：paper-agent [选项]
      paper-agent flash <固件.bin> [--port 串口] [--forget-settings]
      paper-agent reset-password
      paper-agent quit

选项：
  --background      只在托盘运行，不打开窗口（登录时自动启动用）
  --server          用于没有桌面的主机：在局域网中提供网页，用密码登录
  --headless        不使用图形桌面，网页仅限本机打开
  --silent          不发出声音，适合没有声卡的主机
  --data-dir 目录   数据文件夹，默认 ~/.local/share/paper-agent
  --verbose         输出调试信息
  --version         显示版本
  --help            显示这段说明

命令：
  flash             把固件文件写入用 USB 连接的屏幕
  reset-password    清除网页的访问密码，之后重新设置
  quit              结束正在运行的程序";

/// Where the service of a computer without a desktop keeps its data.
#[cfg(target_os = "linux")]
const SERVICE_DATA: &str = "/var/lib/paper-agent";

fn main() -> ExitCode {
    #[cfg(windows)]
    // SAFETY: shows what is printed in the console this was started from.
    unsafe {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut take = |name: &str| args.iter().position(|a| a == name).map(|i| args.remove(i)).is_some();
    if take("--help") || take("-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if take("--version") || take("-V") {
        println!("Paper Agent {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let (verbose, silent, server) = (take("--verbose"), take("--silent"), take("--server"));
    let mode = match (take("--headless") || server, take("--background")) {
        (true, _) => Mode::Headless,
        (_, true) => Mode::Background,
        _ => Mode::Window,
    };
    let forget = take("--forget-settings");
    let mut value = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        args.remove(at);
        (at < args.len()).then(|| args.remove(at))
    };
    let data = value("--data-dir").map(PathBuf::from);
    let (url, state, port, owner) = (value("--url"), value("--state"), value("--port"), value("--owner"));
    match args.first().map(String::as_str) {
        None => {}
        Some("music-site") => {
            let Some(folder) = data else { return ExitCode::from(2) };
            #[cfg(target_os = "macos")]
            if args.get(1).is_some_and(|word| word == "forget") {
                return ExitCode::from(desktop::sites::forget(&folder) as u8);
            }
            return ExitCode::from(desktop::sites::run(&folder) as u8);
        }
        #[cfg(target_os = "linux")]
        Some("window") => {
            return ExitCode::from(desktop::window::run(&url.unwrap_or_default(), state.map(PathBuf::from)) as u8);
        }
        #[cfg(target_os = "linux")]
        Some("install-rules") => {
            let code = match owner {
                Some(user) => desktop::access::install_for_service(&Paths::new(data), &user),
                None => desktop::access::install(&args[1..]),
            };
            return ExitCode::from(code as u8);
        }
        Some("reset-password") => return reset_password(data),
        Some("quit") => return quit(&Paths::new(data)),
        Some("flash") => return flash(args.get(1), port, forget),
        Some(other) => {
            let _ = (url, state, owner);
            eprintln!("不认识的参数：{other}\n\n{HELP}");
            return ExitCode::from(2);
        }
    }
    logging::init(verbose);
    give_memory_back();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    let audio = if silent { Audio::silent(1.0) } else { Audio::default() };
    let (code, updated) = serve(&runtime, Paths::new(data), mode, audio, server);
    // Do not wait for threads that are stuck in a system call.
    runtime.shutdown_timeout(Duration::from_millis(300));
    if updated { go_on_as_new_version() } else { code }
}

/// Become the program that was just installed, with the same options. The
/// window opens again, because that is where somebody has asked for it.
fn go_on_as_new_version() -> ExitCode {
    #[cfg(unix)]
    if let Some(program) = paper_agent::paths::program() {
        use std::os::unix::process::CommandExt;
        let options = std::env::args_os().skip(1).filter(|option| option != "--background");
        let e = std::process::Command::new(program).args(options).exec();
        eprintln!("无法启动新版本：{e}");
        return ExitCode::FAILURE;
    }
    // On Windows the installer opens it.
    ExitCode::SUCCESS
}

/// End the running program. Installers do this before they replace its file.
fn quit(paths: &Paths) -> ExitCode {
    match Instance::claim(paths) {
        Ok(Err(port)) if replace_other(paths, port).is_none() => {
            eprintln!("正在运行的 Paper Agent 没有退出。");
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}

/// Pictures of songs need many megabytes for a moment. The C library of most
/// systems would keep them for every thread that ever drew one.
fn give_memory_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: only sets numbers, before other threads exist.
    unsafe {
        const LARGE: libc::c_int = 128 * 1024;
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE);
        libc::mallopt(libc::M_TRIM_THRESHOLD, LARGE);
    }
}

/// Run until somebody ends the program. Also returns whether a newer version
/// has to be started then.
fn serve(runtime: &tokio::runtime::Runtime, paths: Paths, mode: Mode, audio: Audio, server: bool) -> (ExitCode, bool) {
    let instance = match Instance::claim(&paths) {
        Ok(Ok(instance)) => instance,
        // Opening the program after an upgrade means the new one.
        Ok(Err(port)) if mode == Mode::Window && is_other_version(port) => match replace_other(&paths, port) {
            Some(instance) => instance,
            None => {
                eprintln!("正在运行的是另一个版本，它没有退出。请先从托盘退出，再重新打开。");
                return (ExitCode::FAILURE, false);
            }
        },
        Ok(Err(port)) => {
            if mode != Mode::Window {
                eprintln!("Paper Agent 已经在运行：http://127.0.0.1:{port}");
                return (ExitCode::SUCCESS, false);
            }
            let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
            let code = match show_other(port, token) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => {
                    eprintln!("Paper Agent 已经在运行，但没有响应。请稍后再试，或结束它后重新打开。");
                    ExitCode::FAILURE
                }
            };
            return (code, false);
        }
        Err(e) => {
            eprintln!("无法使用数据文件夹 {}：{e}", paths.data.display());
            return (ExitCode::FAILURE, false);
        }
    };
    let _runtime = runtime.enter();
    let (app, requests) = App::new(paths, Http::default(), audio, server);
    match runtime.block_on(app.server().listen()) {
        Ok(address) => instance.publish(address.port()),
        Err(e) => {
            error!("无法启动网页服务：{e}");
            return (ExitCode::FAILURE, false);
        }
    }
    let running = runtime.spawn(app.core.clone().run());
    runtime.spawn(signals(app.clone()));
    desktop::run(runtime, app.clone(), mode, requests);
    info!("正在退出…");
    running.abort();
    // Stop music players and the hidden browser, but never hang.
    let closed = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(8), app.core.close()).await });
    if closed.is_err() {
        error!("有服务没有按时结束。");
    }
    (ExitCode::SUCCESS, app.update.is_installed())
}

/// End properly when the session or a service manager asks for it.
async fn signals(app: Arc<App>) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut wait = Vec::new();
        for kind in [SignalKind::terminate(), SignalKind::interrupt(), SignalKind::hangup()] {
            if let Ok(mut signal) = signal(kind) {
                wait.push(Box::pin(async move { signal.recv().await }));
            }
        }
        futures_util::future::select_all(wait).await;
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    let _ = app.requests().send(Request::Quit);
}

/// Let the next visitor choose a new password. The running program notices.
fn reset_password(data: Option<PathBuf>) -> ExitCode {
    #[cfg(target_os = "linux")]
    let data = data.or_else(|| Some(PathBuf::from(SERVICE_DATA)).filter(|folder| folder.exists()));
    match Login::new(Paths::new(data).login()).clear() {
        Ok(true) => println!("已清除访问密码。请在局域网中重新打开网页，设置新密码。"),
        Ok(false) => println!("没有设置访问密码。"),
        Err(e) => {
            eprintln!("无法清除访问密码：{e}。请使用 sudo 运行。");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// Write a firmware file from the command line.
fn flash(file: Option<&String>, port: Option<String>, forget: bool) -> ExitCode {
    logging::init(false);
    let Some(file) = file else {
        eprintln!("请给出固件文件：paper-agent flash <固件.bin>");
        return ExitCode::from(2);
    };
    let image =
        match std::fs::read(file).map_err(|e| e.to_string()).and_then(|d| Image::parse(d).map_err(|e| e.to_string())) {
            Ok(image) => image,
            Err(e) => {
                eprintln!("{file}：{e}");
                return ExitCode::FAILURE;
            }
        };
    let board = image.board.name();
    let port = match port.or_else(|| firmware::list().into_iter().find(|d| d.board == image.board).map(|d| d.port)) {
        Some(port) => port,
        None => {
            eprintln!("没有找到用 USB 连接的 {board}。");
            return ExitCode::FAILURE;
        }
    };
    println!("{board} 固件 {} → {port}", image.version.as_deref().unwrap_or("（未标明版本）"));
    let mut last = 101;
    let result = firmware::flash(&port, &image, forget, &mut |step| match step {
        Step::Connecting => println!("正在连接…"),
        Step::Writing(share) => {
            let percent = (share * 20.0) as u8 * 5;
            if percent != last {
                last = percent;
                println!("正在写入 {percent}%");
            }
        }
        Step::Restarting => println!("正在重启设备…"),
    });
    match result {
        Ok(true) => println!("完成。"),
        Ok(false) => println!("完成。请按一下侧边电源键，让设备重新启动。"),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
