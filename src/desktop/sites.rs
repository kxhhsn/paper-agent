//! The official pages of music services, hidden inside a process of its own.
//!
//! The parent sends one JSON object per line and gets one back: which page to
//! open, which script to run in it, and when to show it so that the user can
//! sign in. Every service has its own folder for its cookies.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, Write};
use std::path::Path;
use std::ptr::null_mut;

use serde_json::{Value, json};

pub use super::gtk::UNAVAILABLE;
use super::gtk::{Callback, Idle, Object, Toolkit, symbol};

/// A new window would be invisible. Its address is remembered instead.
pub const BEFORE: &str = include_str!("../music/scripts/before.js");

const WIDTH: c_int = 1180;
const HEIGHT: c_int = 800;

struct Site {
    kit: Toolkit,
    /// Holds the cookies; a web context or a network session.
    session: Object,
    main: Object,
    /// Views by name, each with its window.
    views: HashMap<String, (Object, Object)>,
}

thread_local! {
    static SITE: RefCell<Option<Site>> = const { RefCell::new(None) };
}

fn tell(message: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}").and_then(|_| out.flush());
}

/// Serve the parent until it closes its end.
pub fn run(folder: &Path) -> i32 {
    let Some(kit) = Toolkit::start() else { return UNAVAILABLE };
    let _ = crate::util::private_folder(folder);
    let path = |name: &str| CString::new(folder.join(name).to_string_lossy().as_bytes()).unwrap_or_default();
    let (data, cache, cookies) = (path("data"), path("cache"), path("cookies.sqlite"));
    let webkit = &kit.webkit;
    type Get = unsafe extern "C" fn(Object) -> Object;
    // SAFETY: plain calls into GTK and WebKit on their main thread, with valid
    // objects and strings that outlive the calls. Arguments follow the C
    // declarations, and lists of properties end with a null pointer.
    let main = unsafe {
        let (session, jar) = if kit.modern {
            type New = unsafe extern "C" fn(*const c_char, *const c_char) -> Object;
            let session = symbol!(webkit, "webkit_network_session_new", New)(data.as_ptr(), cache.as_ptr());
            (session, symbol!(webkit, "webkit_network_session_get_cookie_manager", Get)(session))
        } else {
            type New = unsafe extern "C" fn(*const c_char, ...) -> Object;
            let manager = symbol!(webkit, "webkit_website_data_manager_new", New)(
                c"base-data-directory".as_ptr(),
                data.as_ptr(),
                c"base-cache-directory".as_ptr(),
                cache.as_ptr(),
                null_mut::<c_void>(),
            );
            let context = symbol!(webkit, "webkit_web_context_new_with_website_data_manager", Get)(manager);
            (context, symbol!(webkit, "webkit_web_context_get_cookie_manager", Get)(context))
        };
        const SQLITE: c_int = 1;
        type Store = unsafe extern "C" fn(Object, *const c_char, c_int);
        symbol!(webkit, "webkit_cookie_manager_set_persistent_storage", Store)(jar, cookies.as_ptr(), SQLITE);
        // Signing in happens in a frame of another address of the same company.
        const ALWAYS: c_int = 0;
        type Policy = unsafe extern "C" fn(Object, c_int);
        symbol!(webkit, "webkit_cookie_manager_set_accept_policy", Policy)(jar, ALWAYS);
        type Loop = unsafe extern "C" fn(*mut c_void, c_int) -> Object;
        let main = symbol!(kit.gtk, "g_main_loop_new", Loop)(null_mut(), 0);
        SITE.set(Some(Site { kit, session, main, views: HashMap::new() }));
        main
    };
    listen();
    tell(json!({"event": "ready"}));
    let run: unsafe extern "C" fn(Object) =
        // SAFETY: as above.
        SITE.with_borrow(|s| unsafe { symbol!(s.as_ref().expect("set above").kit.gtk, "g_main_loop_run", _) });
    // SAFETY: as above. The callbacks borrow the state while this runs.
    unsafe { run(main) };
    // WebKit does not survive the usual clean-up at the end of a program.
    // Cookies are written by a process of its own, which ends by itself.
    // SAFETY: nothing of this process is needed any more.
    unsafe { libc::_exit(0) }
}

fn listen() {
    // SAFETY: see `run`.
    let idle: Idle = SITE.with_borrow(|s| unsafe { symbol!(s.as_ref().expect("running").kit.gtk, "g_idle_add", Idle) });
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(message) = serde_json::from_str::<Value>(&line) {
                let message = Box::into_raw(Box::new(message));
                // SAFETY: this function may be called from any thread, and the
                // callback takes the box back.
                unsafe { idle(receive, message.cast()) };
            }
        }
        // SAFETY: as above.
        unsafe { idle(leave, null_mut()) };
    });
}

unsafe extern "C" fn leave(_: *mut c_void) -> c_int {
    SITE.with_borrow(|s| {
        if let Some(site) = s {
            // SAFETY: see `run`.
            unsafe { symbol!(site.kit.gtk, "g_main_loop_quit", unsafe extern "C" fn(Object))(site.main) }
        }
    });
    0
}

unsafe extern "C" fn receive(message: *mut c_void) -> c_int {
    // SAFETY: made by `listen`.
    let message: Box<Value> = unsafe { Box::from_raw(message.cast()) };
    SITE.with_borrow_mut(|s| {
        if let Some(site) = s {
            site.obey(&message);
        }
    });
    0
}

impl Site {
    fn obey(&mut self, message: &Value) {
        let name = message["view"].as_str().unwrap_or("");
        let id = message["id"].as_u64().unwrap_or(0);
        if message["close"] == true {
            if let Some((_, window)) = self.views.remove(name) {
                // SAFETY: see `run`. Destroying the window also ends its view.
                unsafe {
                    type Act = unsafe extern "C" fn(Object);
                    if self.kit.modern {
                        symbol!(self.kit.gtk, "gtk_window_destroy", Act)(window);
                    } else {
                        symbol!(self.kit.gtk, "gtk_widget_destroy", Act)(window);
                    }
                }
            }
            return tell(json!({"id": id}));
        }
        let (view, window) = match self.views.get(name) {
            Some(known) => *known,
            None => {
                let made = self.make(name);
                self.views.insert(name.to_string(), made);
                made
            }
        };
        if let Some(title) = message["show"].as_str() {
            let title = CString::new(title).unwrap_or_default();
            // SAFETY: see `run`.
            unsafe {
                type Text = unsafe extern "C" fn(Object, *const c_char);
                symbol!(self.kit.gtk, "gtk_window_set_title", Text)(window, title.as_ptr());
                self.kit.present(window, None);
            }
        }
        if let Some(address) = message["open"].as_str() {
            let address = CString::new(address).unwrap_or_default();
            // SAFETY: see `run`.
            unsafe {
                type Load = unsafe extern "C" fn(Object, *const c_char);
                symbol!(self.kit.webkit, "webkit_web_view_load_uri", Load)(view, address.as_ptr());
            }
        }
        match message["run"].as_str() {
            Some(script) => self.evaluate(view, script, id),
            None => tell(json!({"id": id})),
        }
    }

    /// A view that may play sound without a click, in a window of its own.
    fn make(&self, name: &str) -> (Object, Object) {
        let (gtk, webkit) = (&self.kit.gtk, &self.kit.webkit);
        type New = unsafe extern "C" fn() -> Object;
        let login = name == "login";
        // SAFETY: see `run`.
        unsafe {
            let content = symbol!(webkit, "webkit_user_content_manager_new", New)();
            if !login {
                const ALL_FRAMES: c_int = 0;
                const AT_START: c_int = 0;
                type Script = unsafe extern "C" fn(
                    *const c_char,
                    c_int,
                    c_int,
                    *const *const c_char,
                    *const *const c_char,
                ) -> *mut c_void;
                let source = CString::new(BEFORE).unwrap_or_default();
                let script = symbol!(webkit, "webkit_user_script_new", Script)(
                    source.as_ptr(),
                    ALL_FRAMES,
                    AT_START,
                    std::ptr::null(),
                    std::ptr::null(),
                );
                type Add = unsafe extern "C" fn(Object, *mut c_void);
                symbol!(webkit, "webkit_user_content_manager_add_script", Add)(content, script);
            }
            const ALLOW: c_int = 0;
            type Policies = unsafe extern "C" fn(*const c_char, ...) -> Object;
            let policies = symbol!(webkit, "webkit_website_policies_new_with_policies", Policies)(
                c"autoplay".as_ptr(),
                ALLOW,
                null_mut::<c_void>(),
            );
            let kind = symbol!(webkit, "webkit_web_view_get_type", unsafe extern "C" fn() -> usize)();
            let create = symbol!(gtk, "g_object_new", unsafe extern "C" fn(usize, *const c_char, ...) -> Object);
            let session = if self.kit.modern { c"network-session" } else { c"web-context" };
            let view = create(
                kind,
                session.as_ptr(),
                self.session,
                c"user-content-manager".as_ptr(),
                content,
                c"website-policies".as_ptr(),
                policies,
                null_mut::<c_void>(),
            );
            let settings = self.kit.draw_plainly(view);
            type Set = unsafe extern "C" fn(Object, c_int);
            symbol!(webkit, "webkit_settings_set_media_playback_requires_user_gesture", Set)(settings, 0);
            let window = self.kit.window(view, c"Paper Agent", WIDTH, HEIGHT);
            // The name travels with every signal; views live until the end.
            let name = CString::new(name).unwrap_or_default().into_raw().cast();
            if self.kit.modern {
                self.kit.on(window, c"close-request", hidden as Callback, name);
            } else {
                self.kit.on(window, c"delete-event", hidden_old as Callback, name);
            }
            self.kit.on(view, c"load-failed", failed as Callback, name);
            self.kit.on(view, c"web-process-terminated", crashed as Callback, name);
            self.kit.on(view, c"create", create_window as Callback, name);
            symbol!(gtk, "gtk_widget_realize", unsafe extern "C" fn(Object))(window);
            if !login {
                self.kit.work_unseen(view, settings, WIDTH, HEIGHT);
            }
            (view, window)
        }
    }

    fn evaluate(&self, view: Object, script: &str, id: u64) {
        type Evaluate = unsafe extern "C" fn(
            Object,
            *const c_char,
            isize,
            *const c_char,
            *const c_char,
            Object,
            Callback,
            *mut c_void,
        );
        let script = CString::new(script).unwrap_or_default();
        // SAFETY: see `run`. The number travels as the user data.
        unsafe {
            symbol!(self.kit.webkit, "webkit_web_view_evaluate_javascript", Evaluate)(
                view,
                script.as_ptr(),
                -1,
                std::ptr::null(),
                std::ptr::null(),
                null_mut(),
                evaluated as Callback,
                id as usize as *mut c_void,
            );
        }
    }
}

/// `GError`
#[repr(C)]
struct Trouble {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

unsafe extern "C" fn evaluated(view: Object, result: Object, id: *mut c_void) {
    let id = id as usize as u64;
    let answer = SITE.with_borrow(|s| {
        let kit = &s.as_ref()?.kit;
        // SAFETY: see `run`. The text is copied before it is given back.
        unsafe {
            type Finish = unsafe extern "C" fn(Object, Object, *mut *mut Trouble) -> Object;
            let value =
                symbol!(kit.webkit, "webkit_web_view_evaluate_javascript_finish", Finish)(view, result, null_mut());
            if value.is_null() {
                return None;
            }
            type Text = unsafe extern "C" fn(Object) -> *mut c_char;
            let text = symbol!(kit.webkit, "jsc_value_to_string", Text)(value);
            let copy = (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().into_owned());
            symbol!(kit.gtk, "g_free", unsafe extern "C" fn(*mut c_void))(text.cast());
            symbol!(kit.gtk, "g_object_unref", unsafe extern "C" fn(Object))(value);
            copy
        }
    });
    tell(match answer {
        Some(text) => json!({"id": id, "value": text}),
        None => json!({"id": id, "error": "script"}),
    });
}

fn name_of(name: *mut c_void) -> String {
    // SAFETY: made by `Site::make` and never freed.
    unsafe { CStr::from_ptr(name.cast()) }.to_string_lossy().into_owned()
}

/// The user closed the window. The page stays, so that its state can be read.
fn hide(window: Object, name: *mut c_void) -> c_int {
    SITE.with_borrow(|s| {
        if let Some(site) = s {
            // SAFETY: see `run`.
            unsafe {
                type Visible = unsafe extern "C" fn(Object, c_int);
                symbol!(site.kit.gtk, "gtk_widget_set_visible", Visible)(window, 0);
            }
        }
    });
    tell(json!({"event": "closed", "view": name_of(name)}));
    1
}

unsafe extern "C" fn hidden(window: Object, name: *mut c_void) -> c_int {
    hide(window, name)
}

unsafe extern "C" fn hidden_old(window: Object, _: *mut c_void, name: *mut c_void) -> c_int {
    hide(window, name)
}

unsafe extern "C" fn failed(_: Object, _: c_int, _: *const c_char, error: *const Trouble, name: *mut c_void) -> c_int {
    // Loading something else meanwhile counts as an error as well.
    const CANCELLED: [c_int; 2] = [302, 19];
    const INTERRUPTED: c_int = 102;
    // SAFETY: valid for the time of the call.
    let (code, reason) = match unsafe { error.as_ref() } {
        Some(e) if !e.message.is_null() => {
            (e.code, unsafe { CStr::from_ptr(e.message) }.to_string_lossy().into_owned())
        }
        _ => (0, String::new()),
    };
    if !CANCELLED.contains(&code) && code != INTERRUPTED {
        tell(json!({"event": "failed", "view": name_of(name), "reason": format!("{code} {reason}")}));
    }
    0
}

unsafe extern "C" fn crashed(_: Object, reason: c_int, name: *mut c_void) {
    tell(json!({"event": "failed", "view": name_of(name), "reason": format!("process ended ({reason})")}));
}

/// A link that wants a new window opens in the same one.
unsafe extern "C" fn create_window(view: Object, action: Object, _: *mut c_void) -> Object {
    SITE.with_borrow(|s| {
        let Some(site) = s else { return };
        // SAFETY: see `run`. The address lives as long as the action.
        unsafe {
            type Get = unsafe extern "C" fn(Object) -> Object;
            let request = symbol!(site.kit.webkit, "webkit_navigation_action_get_request", Get)(action);
            type Address = unsafe extern "C" fn(Object) -> *const c_char;
            let address = symbol!(site.kit.webkit, "webkit_uri_request_get_uri", Address)(request);
            if !address.is_null() {
                type Load = unsafe extern "C" fn(Object, *const c_char);
                symbol!(site.kit.webkit, "webkit_web_view_load_uri", Load)(view, address);
            }
        }
    });
    null_mut()
}
