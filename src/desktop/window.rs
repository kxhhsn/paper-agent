//! The application window on Linux: the control page in the system's WebKit.
//!
//! GTK and WebKit are loaded at run time, so the same program also works on
//! computers without them, where a browser takes the window's place. The
//! window is a process of its own. Closing it gives back all of its memory
//! while the dashboard keeps running.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::OnceLock;

pub use super::gtk::UNAVAILABLE;
use super::gtk::{Callback, Idle, Object, Toolkit, symbol};

const TITLE: &CStr = c"Paper Agent";

/// What the callbacks need. There is one window per process.
struct Window {
    kit: Toolkit,
    window: Object,
    view: Object,
    main: Object,
    origin: String,
    state: Option<PathBuf>,
    closing: std::cell::Cell<bool>,
}

struct Shared(Window);
// SAFETY: only used on the thread that runs GTK's main loop.
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

static WINDOW: OnceLock<Shared> = OnceLock::new();

fn window() -> &'static Window {
    &WINDOW.get().expect("set before the main loop runs").0
}

/// Show `url` until the window is closed or the parent goes away.
pub fn run(url: &str, state: Option<PathBuf>) -> i32 {
    let Some(kit) = Toolkit::start() else { return UNAVAILABLE };
    let origin = url.split('/').take(3).collect::<Vec<_>>().join("/");
    let (width, height) = state.as_deref().and_then(remembered_size).unwrap_or((1240, 820));
    // SAFETY: plain calls into GTK on its main thread, with valid objects and
    // strings that outlive the calls. Arguments follow the C declarations.
    unsafe {
        let view = new_view(&kit);
        let shell = kit.window(view, TITLE, width, height);
        type Loop = unsafe extern "C" fn(*mut c_void, c_int) -> Object;
        let main = symbol!(kit.gtk, "g_main_loop_new", Loop)(null_mut(), 0);
        if kit.modern {
            kit.on(shell, c"close-request", close_request as Callback, null_mut());
        } else {
            kit.on(shell, c"delete-event", delete_event as Callback, null_mut());
        }
        kit.on(view, c"close", closed as Callback, null_mut());
        kit.on(view, c"decide-policy", decide_policy as Callback, null_mut());
        kit.on(view, c"web-process-terminated", crashed as Callback, null_mut());
        let address = CString::new(url).unwrap_or_default();
        type Text = unsafe extern "C" fn(Object, *const c_char);
        symbol!(kit.webkit, "webkit_web_view_load_uri", Text)(view, address.as_ptr());
        let _ = WINDOW.set(Shared(Window { kit, window: shell, view, main, origin, state, closing: false.into() }));
        listen();
        present(null_mut());
        println!("ready");
        let _ = std::io::stdout().flush();
        let run = symbol!(window().kit.gtk, "g_main_loop_run", unsafe extern "C" fn(Object));
        run(main);
    }
    0
}

/// A web view that keeps nothing on disk.
unsafe fn new_view(kit: &Toolkit) -> Object {
    let (gtk, webkit) = (&kit.gtk, &kit.webkit);
    type New = unsafe extern "C" fn() -> Object;
    // SAFETY: see `run`. The property list ends with a null pointer.
    unsafe {
        let view = if kit.modern {
            let session = symbol!(webkit, "webkit_network_session_new_ephemeral", New)();
            let kind = symbol!(webkit, "webkit_web_view_get_type", unsafe extern "C" fn() -> usize)();
            let create = symbol!(gtk, "g_object_new", unsafe extern "C" fn(usize, *const c_char, ...) -> Object);
            create(kind, c"network-session".as_ptr(), session, null_mut::<c_void>())
        } else {
            let context = symbol!(webkit, "webkit_web_context_new_ephemeral", New)();
            symbol!(webkit, "webkit_web_view_new_with_context", unsafe extern "C" fn(Object) -> Object)(context)
        };
        kit.draw_plainly(view);
        view
    }
}

fn remembered_size(path: &Path) -> Option<(c_int, c_int)> {
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let side = |name: &str| saved[name].as_i64().filter(|n| (400..=8000).contains(n)).map(|n| n as c_int);
    side("width").zip(side("height"))
}

fn remember_size() {
    let w = window();
    let Some(path) = &w.state else { return };
    let (mut width, mut height) = (0, 0);
    type Size = unsafe extern "C" fn(Object, *mut c_int, *mut c_int);
    // SAFETY: see `run`; both numbers outlive the call.
    unsafe {
        if w.kit.modern {
            symbol!(w.kit.gtk, "gtk_window_get_default_size", Size)(w.window, &mut width, &mut height);
        } else {
            symbol!(w.kit.gtk, "gtk_window_get_size", Size)(w.window, &mut width, &mut height);
        }
    }
    if width > 0 && height > 0 {
        let _ = crate::util::write_json(path, &serde_json::json!({"width": width, "height": height}));
    }
}

fn quit() {
    let w = window();
    // SAFETY: see `run`.
    unsafe { symbol!(w.kit.gtk, "g_main_loop_quit", unsafe extern "C" fn(Object))(w.main) }
}

/// The page may ask about unsaved changes before it goes. A second attempt
/// closes the window in any case.
fn ask_to_close() -> c_int {
    let w = window();
    remember_size();
    if w.closing.replace(true) {
        quit();
    } else {
        // SAFETY: see `run`.
        unsafe { symbol!(w.kit.webkit, "webkit_web_view_try_close", unsafe extern "C" fn(Object))(w.view) }
    }
    1
}

unsafe extern "C" fn close_request(_: Object, _: *mut c_void) -> c_int {
    ask_to_close()
}

unsafe extern "C" fn delete_event(_: Object, _: *mut c_void, _: *mut c_void) -> c_int {
    ask_to_close()
}

unsafe extern "C" fn closed(_: Object, _: *mut c_void) {
    quit();
}

unsafe extern "C" fn crashed(view: Object, _: c_int, _: *mut c_void) {
    // SAFETY: see `run`.
    unsafe { symbol!(window().kit.webkit, "webkit_web_view_reload", unsafe extern "C" fn(Object))(view) }
}

/// Links to other sites belong into the user's browser.
unsafe extern "C" fn decide_policy(view: Object, decision: Object, kind: c_int, _: *mut c_void) -> c_int {
    const RESPONSE: c_int = 2;
    if kind == RESPONSE {
        return 0;
    }
    let w = window();
    let webkit = &w.kit.webkit;
    // SAFETY: see `run`. The address belongs to the request, which lives as
    // long as the decision.
    unsafe {
        type Get = unsafe extern "C" fn(Object) -> Object;
        let action = symbol!(webkit, "webkit_navigation_policy_decision_get_navigation_action", Get)(decision);
        let request = symbol!(webkit, "webkit_navigation_action_get_request", Get)(action);
        let address =
            symbol!(webkit, "webkit_uri_request_get_uri", unsafe extern "C" fn(Object) -> *const c_char)(request);
        if address.is_null() {
            return 0;
        }
        let text = CStr::from_ptr(address).to_string_lossy();
        let own = text.starts_with("http://127.0.0.1:") || text.starts_with(&w.origin) || text.starts_with("about:");
        if own && kind == 0 {
            return 0;
        }
        if own {
            symbol!(webkit, "webkit_web_view_load_uri", unsafe extern "C" fn(Object, *const c_char))(view, address);
        } else if text.starts_with("https://") || text.starts_with("http://") {
            type Launch = unsafe extern "C" fn(*const c_char, *mut c_void, *mut c_void) -> c_int;
            symbol!(w.kit.gtk, "g_app_info_launch_default_for_uri", Launch)(address, null_mut(), null_mut());
        }
        symbol!(webkit, "webkit_policy_decision_ignore", unsafe extern "C" fn(Object))(decision);
    }
    1
}

/// Bring the window to the front. A token was made by `CString::into_raw`.
unsafe extern "C" fn present(token: *mut c_void) -> c_int {
    let w = window();
    // SAFETY: see `run`.
    unsafe {
        let token = (!token.is_null()).then(|| CString::from_raw(token.cast()));
        w.kit.present(w.window, token.as_deref());
    }
    w.closing.set(false);
    0
}

unsafe extern "C" fn parent_gone(_: *mut c_void) -> c_int {
    remember_size();
    quit();
    0
}

/// The parent writes `show [token]` to bring the window forward. The end of
/// its messages is the end of the program.
fn listen() {
    // SAFETY: see `run`.
    let idle = unsafe { symbol!(window().kit.gtk, "g_idle_add", Idle) };
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Some(token) = line.strip_prefix("show") {
                let token = CString::new(token.trim()).unwrap_or_default().into_raw();
                // SAFETY: this function may be called from any thread.
                unsafe { idle(present, token.cast()) };
            }
        }
        // SAFETY: as above.
        unsafe { idle(parent_gone, null_mut()) };
    });
}
