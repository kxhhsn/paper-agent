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

const HELP: &str = "\
Paper Agent —— 墨水屏看板与语音助手

用法：paper-agent [选项]
      paper-agent flash <固件.bin> [--port 串口] [--forget-settings]

选项：
  --background      只在托盘运行，不打开窗口（登录时自动启动用）
  --headless        不使用图形桌面，适合没有显示器的主机
  --silent          不发出声音，适合没有声卡的主机
  --data-dir 目录   数据文件夹，默认 ~/.local/share/paper-agent
  --verbose         输出调试信息
  --version         显示版本
  --help            显示这段说明

命令：
  flash             把固件文件写入用 USB 连接的屏幕";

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
    let (verbose, silent) = (take("--verbose"), take("--silent"));
    let mode = match (take("--headless"), take("--background")) {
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
    let (url, state, port) = (value("--url"), value("--state"), value("--port"));
    match args.first().map(String::as_str) {
        None => {}
        Some("music-site") => {
            let Some(folder) = data else { return ExitCode::from(2) };
            return ExitCode::from(desktop::sites::run(&folder) as u8);
        }
        #[cfg(target_os = "linux")]
        Some("window") => {
            return ExitCode::from(desktop::window::run(&url.unwrap_or_default(), state.map(PathBuf::from)) as u8);
        }
        #[cfg(target_os = "linux")]
        Some("install-rules") => {
            return ExitCode::from(desktop::access::install(&args[1..]) as u8);
        }
        Some("flash") => return flash(args.get(1), port, forget),
        Some(other) => {
            let _ = (url, state);
            eprintln!("不认识的参数：{other}\n\n{HELP}");
            return ExitCode::from(2);
        }
    }
    logging::init(verbose);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    let audio = if silent { Audio::silent(1.0) } else { Audio::default() };
    let code = serve(&runtime, Paths::new(data), mode, audio);
    // Do not wait for threads that are stuck in a system call.
    runtime.shutdown_timeout(Duration::from_millis(300));
    code
}

fn serve(runtime: &tokio::runtime::Runtime, paths: Paths, mode: Mode, audio: Audio) -> ExitCode {
    let instance = match Instance::claim(&paths) {
        Ok(Ok(instance)) => instance,
        // Opening the program after an upgrade means the new one.
        Ok(Err(port)) if mode == Mode::Window && is_other_version(port) => match replace_other(&paths, port) {
            Some(instance) => instance,
            None => {
                eprintln!("正在运行的是另一个版本，它没有退出。请先从托盘退出，再重新打开。");
                return ExitCode::FAILURE;
            }
        },
        Ok(Err(port)) => {
            if mode != Mode::Window {
                eprintln!("Paper Agent 已经在运行：http://127.0.0.1:{port}");
                return ExitCode::SUCCESS;
            }
            let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
            return match show_other(port, token) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => {
                    eprintln!("Paper Agent 已经在运行，但没有响应。请稍后再试，或结束它后重新打开。");
                    ExitCode::FAILURE
                }
            };
        }
        Err(e) => {
            eprintln!("无法使用数据文件夹 {}：{e}", paths.data.display());
            return ExitCode::FAILURE;
        }
    };
    let _runtime = runtime.enter();
    let (app, requests) = App::new(paths, Http::default(), audio);
    match runtime.block_on(app.server().listen()) {
        Ok(address) => instance.publish(address.port()),
        Err(e) => {
            error!("无法启动网页服务：{e}");
            return ExitCode::FAILURE;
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
    ExitCode::SUCCESS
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
