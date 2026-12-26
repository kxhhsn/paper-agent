//! Window and tray on Windows and macOS.
//!
//! Both systems want all of this on the program's first thread, so its event
//! loop runs there while the dashboard works on others. The web page belongs
//! to the system's own component, whose processes end with the window.

use std::sync::Arc;
use std::time::Duration;

use log::{info, warn};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
#[cfg(target_os = "macos")]
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS, EventLoopWindowTargetExtMacOS};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Window, WindowBuilder};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::UnboundedReceiver;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

use super::{Mode, Request, entry};
use crate::app::App;

const ICON: &[u8] = include_bytes!("../../assets/icon/paper-agent-64.png");

enum Message {
    Ask(Request),
    Status(String),
}

/// The window with the control page in it.
struct Shown {
    // The view has to go before the window it was made for.
    _view: WebView,
    window: Window,
}

struct Tray {
    _icon: TrayIcon,
    status: MenuItem,
    autostart: CheckMenuItem,
}

fn picture() -> Option<(Vec<u8>, u32, u32)> {
    let picture = image::load_from_memory(ICON).ok()?.into_rgba8();
    let (width, height) = picture.dimensions();
    Some((picture.into_raw(), width, height))
}

/// Open an address in the user's browser.
pub fn browse(address: &str) {
    #[cfg(windows)]
    let opened = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", address])
            .creation_flags(0x0800_0000)
            .spawn()
    };
    #[cfg(target_os = "macos")]
    let opened = std::process::Command::new("open").arg(address).spawn();
    if opened.is_err() {
        warn!("无法打开浏览器，请手动访问 {address}");
    }
}

fn is_own(address: &str) -> bool {
    address.starts_with("http://127.0.0.1:") || address.starts_with("about:")
}

fn is_web(address: &str) -> bool {
    address.starts_with("https://") || address.starts_with("http://")
}

impl Shown {
    fn open(target: &EventLoopWindowTarget<Message>, app: &App, context: &mut WebContext) -> Result<Self, String> {
        let icon = picture().and_then(|(data, width, height)| tao::window::Icon::from_rgba(data, width, height).ok());
        let window = WindowBuilder::new()
            .with_title("Paper Agent")
            .with_inner_size(LogicalSize::new(1240.0, 820.0))
            .with_min_inner_size(LogicalSize::new(420.0, 480.0))
            .with_window_icon(icon)
            .build(target)
            .map_err(|e| e.to_string())?;
        let view = WebViewBuilder::new_with_web_context(context)
            .with_url(app.address())
            .with_navigation_handler(|address| {
                let own = is_own(&address);
                if !own && is_web(&address) {
                    browse(&address);
                }
                own
            })
            .with_new_window_req_handler(|address, _| {
                if is_web(&address) {
                    browse(&address);
                }
                NewWindowResponse::Deny
            })
            .build(&window)
            .map_err(|e| e.to_string())?;
        Ok(Self { _view: view, window })
    }

    fn show(&self) {
        self.window.set_minimized(false);
        self.window.set_visible(true);
        self.window.set_focus();
    }
}

impl Tray {
    fn new(proxy: &EventLoopProxy<Message>) -> Option<Self> {
        let status = MenuItem::new("没有连接屏幕", false, None);
        let open = MenuItem::with_id("open", "打开 Paper Agent", true, None);
        let browser = MenuItem::with_id("browse", "在浏览器中打开", true, None);
        let autostart = CheckMenuItem::with_id("autostart", "登录时自动启动", true, entry::autostart(), None);
        let quit = MenuItem::with_id("quit", "退出", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &status,
            &open,
            &browser,
            &PredefinedMenuItem::separator(),
            &autostart,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .ok()?;
        let (data, width, height) = picture()?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // On Windows a click opens the window and a right click the menu.
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .with_tooltip("Paper Agent")
            .with_icon(tray_icon::Icon::from_rgba(data, width, height).ok()?)
            .build()
            .ok()?;
        let clicked = proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let request = match event.id().as_ref() {
                "open" => Request::Open(None),
                "browse" => Request::Browse,
                "autostart" => Request::Autostart(!entry::autostart()),
                "quit" => Request::Quit,
                _ => return,
            };
            let _ = clicked.send_event(Message::Ask(request));
        })));
        let clicked = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event
                && cfg!(windows)
            {
                let _ = clicked.send_event(Message::Ask(Request::Open(None)));
            }
        }));
        Some(Self { _icon: icon, status, autostart })
    }
}

/// Serve the desktop until the user quits.
pub fn run(runtime: &Runtime, app: Arc<App>, mode: Mode, requests: UnboundedReceiver<Request>) {
    if mode == Mode::Headless {
        return runtime.block_on(without_window(&app, requests));
    }
    let mut events = EventLoopBuilder::<Message>::with_user_event().build();
    #[cfg(target_os = "macos")]
    events.set_activation_policy(ActivationPolicy::Accessory);
    let proxy = events.create_proxy();
    runtime.spawn(pass_on(requests, proxy.clone()));
    runtime.spawn(tell_status(app.clone(), proxy.clone()));
    let mut desktop = Desktop::new(app);
    events.run_return(|event, target, flow| {
        *flow = ControlFlow::Wait;
        let request = match event {
            Event::NewEvents(StartCause::Init) => {
                desktop.tray = Tray::new(&proxy);
                if mode != Mode::Window {
                    return;
                }
                Request::Open(None)
            }
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } => Request::Open(None),
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // Changes in the page are saved as they are made.
                desktop.shown = None;
                #[cfg(target_os = "macos")]
                target.set_activation_policy_at_runtime(ActivationPolicy::Accessory);
                return;
            }
            Event::UserEvent(Message::Status(status)) => {
                if let Some(tray) = &desktop.tray {
                    tray.status.set_text(status);
                }
                return;
            }
            Event::UserEvent(Message::Ask(request)) => request,
            _ => return,
        };
        if !desktop.answer(request, target) {
            *flow = ControlFlow::Exit;
        }
    });
}

async fn without_window(app: &App, mut requests: UnboundedReceiver<Request>) {
    while let Some(request) = requests.recv().await {
        match request {
            Request::Quit => return,
            Request::Autostart(_) => {}
            _ => info!("请在浏览器中打开 {}", app.address()),
        }
    }
}

/// Bring requests to the thread of the window.
async fn pass_on(mut requests: UnboundedReceiver<Request>, window: EventLoopProxy<Message>) {
    while let Some(request) = requests.recv().await {
        if window.send_event(Message::Ask(request)).is_err() {
            return;
        }
    }
}

/// Keep the line at the top of the tray menu current.
async fn tell_status(app: Arc<App>, window: EventLoopProxy<Message>) {
    let mut versions = app.core.versions();
    let mut last = String::new();
    while versions.changed().await.is_ok() {
        tokio::time::sleep(Duration::from_millis(500)).await;
        versions.borrow_and_update();
        let status = app.core.summary();
        if status != last {
            last = status.clone();
            if window.send_event(Message::Status(status)).is_err() {
                return;
            }
        }
    }
}

struct Desktop {
    app: Arc<App>,
    context: WebContext,
    tray: Option<Tray>,
    shown: Option<Shown>,
}

impl Desktop {
    fn new(app: Arc<App>) -> Self {
        // The component keeps its cache here, because the program's own folder
        // cannot be written to.
        let context = WebContext::new(Some(app.core.paths.cache().join("webview")));
        Self { app, context, tray: None, shown: None }
    }

    /// Do what was asked for, and tell whether the program goes on.
    fn answer(&mut self, request: Request, target: &EventLoopWindowTarget<Message>) -> bool {
        match request {
            Request::Open(_) => {
                #[cfg(target_os = "macos")]
                target.set_activation_policy_at_runtime(ActivationPolicy::Regular);
                if self.shown.is_none() {
                    match Shown::open(target, &self.app, &mut self.context) {
                        Ok(new) => self.shown = Some(new),
                        Err(e) => {
                            info!("无法显示窗口（{e}），改用浏览器打开。");
                            browse(&self.app.address());
                        }
                    }
                }
                if let Some(shown) = &self.shown {
                    shown.show();
                }
            }
            Request::Browse => browse(&self.app.address()),
            Request::Autostart(on) => {
                if let Err(e) = entry::set_autostart(on) {
                    warn!("{e}");
                }
                if let Some(tray) = &self.tray {
                    tray.autostart.set_checked(entry::autostart());
                }
                self.app.core.touch();
            }
            Request::Quit => {
                self.shown = None;
                return false;
            }
        }
        true
    }
}
