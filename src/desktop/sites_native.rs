//! The official pages of music services on Windows and macOS, see `sites.rs`
//! for what the parent may ask.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget};
#[cfg(target_os = "macos")]
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS, EventLoopWindowTargetExtMacOS};
use tao::window::{Window, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};
#[cfg(target_os = "macos")]
use wry::{WebViewBuilderExtDarwin, WebViewExtDarwin};

/// A new window would be invisible. Its address is remembered instead.
const BEFORE: &str = include_str!("../music/scripts/before.js");
pub const UNAVAILABLE: i32 = 3;

struct Page {
    // The view has to go before the window it was made for.
    view: WebView,
    window: Window,
}

/// macOS keeps the logins of all pages of a program together, and not in the
/// folder it is given. A store with a name of its own belongs to one service,
/// and can be removed when the user signs out.
#[cfg(target_os = "macos")]
fn store(folder: &Path) -> [u8; 16] {
    let name = crate::util::sha256_hex(folder.to_string_lossy().as_bytes());
    std::array::from_fn(|i| u8::from_str_radix(&name[2 * i..2 * i + 2], 16).unwrap_or(0))
}

/// Remove the store of a service whose pages are closed.
#[cfg(target_os = "macos")]
pub fn forget(folder: &Path) -> i32 {
    let mut events = EventLoopBuilder::<Option<i32>>::with_user_event().build();
    events.set_activation_policy(ActivationPolicy::Accessory);
    let (proxy, store) = (events.create_proxy(), store(folder));
    // WebKit crashes when it is asked about stores before it has any page.
    let window = WindowBuilder::new().with_visible(false).build(&events);
    let page = window.map(|window| (WebViewBuilder::new().with_incognito(true).build(&window), window));
    let Ok((Ok(view), window)) = page else { return 1 };
    let ask = proxy.clone();
    let asked = WebView::fetch_data_store_identifiers(move |known| {
        let _ = ask.send_event((!known.contains(&store)).then_some(0));
    });
    if asked.is_err() {
        return 1;
    }
    events.run(move |event, _, flow| {
        let _page = (&view, &window);
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Some(code)) => *flow = ControlFlow::ExitWithCode(code),
            Event::UserEvent(None) => {
                let proxy = proxy.clone();
                WebView::remove_data_store(&store, move |result| {
                    let _ = proxy.send_event(Some(result.is_err().into()));
                });
            }
            _ => {}
        }
    })
}

fn tell(message: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}").and_then(|_| out.flush());
}

/// Serve the parent until it closes its end.
pub fn run(folder: &Path) -> i32 {
    #[allow(unused_mut)]
    let mut events = EventLoopBuilder::<Option<Value>>::with_user_event().build();
    #[cfg(target_os = "macos")]
    events.set_activation_policy(ActivationPolicy::Accessory);
    let proxy = events.create_proxy();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(message) = serde_json::from_str::<Value>(&line) {
                let _ = proxy.send_event(Some(message));
            }
        }
        let _ = proxy.send_event(None);
    });
    let folder = folder.to_path_buf();
    let mut context = WebContext::new(Some(folder.clone()));
    let mut pages: HashMap<String, Page> = HashMap::new();
    tell(json!({"event": "ready"}));
    events.run(move |event, target, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(None) => *flow = ControlFlow::Exit,
            Event::UserEvent(Some(message)) => obey(target, &folder, &mut context, &mut pages, &message),
            Event::WindowEvent { event: WindowEvent::CloseRequested, window_id, .. } => {
                if let Some((name, page)) = pages.iter().find(|(_, p)| p.window.id() == window_id) {
                    page.window.set_visible(false);
                    #[cfg(target_os = "macos")]
                    target.set_activation_policy_at_runtime(ActivationPolicy::Accessory);
                    tell(json!({"event": "closed", "view": name}));
                }
            }
            _ => {}
        }
    })
}

fn obey(
    target: &EventLoopWindowTarget<Option<Value>>, folder: &Path, context: &mut WebContext,
    pages: &mut HashMap<String, Page>, message: &Value,
) {
    let name = message["view"].as_str().unwrap_or("").to_string();
    let id = message["id"].as_u64().unwrap_or(0);
    if message["close"] == true {
        pages.remove(&name);
        return tell(json!({"id": id}));
    }
    if !pages.contains_key(&name) {
        match make(target, folder, context, &name) {
            Ok(page) => drop(pages.insert(name.clone(), page)),
            Err(e) => {
                eprintln!("{e}");
                return tell(json!({"id": id, "error": "view"}));
            }
        }
    }
    let page = &pages[&name];
    if let Some(title) = message["show"].as_str() {
        #[cfg(target_os = "macos")]
        target.set_activation_policy_at_runtime(ActivationPolicy::Regular);
        page.window.set_title(title);
        page.window.set_visible(true);
        page.window.set_focus();
    }
    if let Some(address) = message["open"].as_str()
        && page.view.load_url(address).is_err()
    {
        return tell(json!({"id": id, "error": "address"}));
    }
    let Some(script) = message["run"].as_str() else { return tell(json!({"id": id})) };
    let answer = move |text: String| {
        // The result is a text that arrives as JSON.
        let value = serde_json::from_str::<String>(&text).unwrap_or(text);
        tell(json!({"id": id, "value": value}));
    };
    if page.view.evaluate_script_with_callback(script, answer).is_err() {
        tell(json!({"id": id, "error": "script"}));
    }
}

fn make(
    target: &EventLoopWindowTarget<Option<Value>>, folder: &Path, context: &mut WebContext, name: &str,
) -> Result<Page, String> {
    let window = WindowBuilder::new()
        .with_title("Paper Agent")
        .with_inner_size(LogicalSize::new(1080.0, 760.0))
        .with_visible(false)
        .build(target)
        .map_err(|e| e.to_string())?;
    let mut builder = WebViewBuilder::new_with_web_context(context)
        .with_url("about:blank")
        .with_autoplay(true)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
    if name != "login" {
        builder = builder.with_initialization_script(BEFORE);
    }
    #[cfg(target_os = "macos")]
    {
        builder = builder.with_data_store_identifier(store(folder));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = folder;
    let view = builder.build(&window).map_err(|e| e.to_string())?;
    Ok(Page { view, window })
}
