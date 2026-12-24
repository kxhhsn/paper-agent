//! GTK and WebKit, loaded at run time.
//!
//! The same program therefore also works on computers without them. Everything
//! here runs on the first thread of a process of its own.

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::path::Path;
use std::ptr::null_mut;

use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_LAZY};

pub type Object = *mut c_void;
pub type Callback = *const c_void;

/// Features of WebKit that slow a page down while it is hidden.
const SLOWING: [&str; 3] = [
    "HiddenPageDOMTimerThrottling",
    "HiddenPageDOMTimerThrottlingAutoIncreases",
    "PageVisibilityBasedProcessSuppression",
];

/// Exit code of a window that cannot be shown here.
pub const UNAVAILABLE: i32 = 3;

pub struct Toolkit {
    pub gtk: Library,
    pub webkit: Library,
    /// GTK 4 with WebKitGTK 6.0, otherwise GTK 3 with WebKitGTK 4.1.
    pub modern: bool,
}

/// Look up a C function. Its type has to match the library's documentation.
pub unsafe fn find<T: Copy>(library: &Library, name: &str) -> T {
    // SAFETY: promised by the caller.
    match unsafe { library.get::<T>(name.as_bytes()) } {
        Ok(symbol) => *symbol,
        Err(_) => {
            eprintln!("missing function {name}");
            std::process::exit(UNAVAILABLE)
        }
    }
}

/// The same for a function that older versions lack.
pub unsafe fn maybe<T: Copy>(library: &Library, name: &str) -> Option<T> {
    // SAFETY: promised by the caller.
    unsafe { library.get::<T>(name.as_bytes()) }.ok().map(|symbol| *symbol)
}

macro_rules! symbol {
    ($library:expr, $name:literal, $kind:ty) => {
        $crate::desktop::gtk::find::<$kind>(&$library, $name)
    };
}
pub(crate) use symbol;

pub type Connect =
    unsafe extern "C" fn(Object, *const c_char, Callback, *mut c_void, *mut c_void, c_uint) -> std::ffi::c_ulong;
pub type Idle = unsafe extern "C" fn(unsafe extern "C" fn(*mut c_void) -> c_int, *mut c_void) -> c_uint;

impl Toolkit {
    fn load() -> Option<Self> {
        let open = |name: &str| {
            // SAFETY: these are the desktop's own libraries; their
            // initialisers have no requirements.
            unsafe { Library::open(Some(name), RTLD_LAZY | RTLD_GLOBAL) }.ok()
        };
        // Loading both GTK versions into one process is not allowed, so look
        // for WebKit first, which decides about the version.
        if let Some(webkit) = open("libwebkitgtk-6.0.so.4") {
            return Some(Self { gtk: open("libgtk-4.so.1")?, webkit, modern: true });
        }
        let webkit = open("libwebkit2gtk-4.1.so.0")?;
        Some(Self { gtk: open("libgtk-3.so.0")?, webkit, modern: false })
    }

    /// Load and initialise everything, or `None` if no window can be shown.
    pub fn start() -> Option<Self> {
        // Proprietary NVIDIA drivers show an empty window otherwise.
        if Path::new("/proc/driver/nvidia/version").exists()
            && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
        {
            // SAFETY: no other thread exists yet.
            unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
        }
        let kit = Self::load()?;
        // SAFETY: plain calls with strings that outlive them; the arguments
        // follow the C declarations.
        let ready = unsafe {
            symbol!(kit.gtk, "g_set_prgname", unsafe extern "C" fn(*const c_char))(c"paper-agent".as_ptr());
            symbol!(kit.gtk, "g_set_application_name", unsafe extern "C" fn(*const c_char))(c"Paper Agent".as_ptr());
            if kit.modern {
                symbol!(kit.gtk, "gtk_init_check", unsafe extern "C" fn() -> c_int)()
            } else {
                symbol!(kit.gtk, "gtk_init_check", unsafe extern "C" fn(*mut c_int, *mut c_void) -> c_int)(
                    null_mut(),
                    null_mut(),
                )
            }
        };
        (ready != 0).then_some(kit)
    }

    /// A window around a view. It is not shown yet.
    ///
    /// # Safety
    /// `view` must be a widget without a parent.
    pub unsafe fn window(&self, view: Object, title: &CStr, width: c_int, height: c_int) -> Object {
        let gtk = &self.gtk;
        // SAFETY: as above, with a valid widget.
        unsafe {
            let shell = if self.modern {
                symbol!(gtk, "gtk_window_new", unsafe extern "C" fn() -> Object)()
            } else {
                symbol!(gtk, "gtk_window_new", unsafe extern "C" fn(c_int) -> Object)(0)
            };
            type Text = unsafe extern "C" fn(Object, *const c_char);
            symbol!(gtk, "gtk_window_set_title", Text)(shell, title.as_ptr());
            symbol!(gtk, "gtk_window_set_icon_name", Text)(shell, c"paper-agent".as_ptr());
            type Size = unsafe extern "C" fn(Object, c_int, c_int);
            symbol!(gtk, "gtk_window_set_default_size", Size)(shell, width, height);
            type Add = unsafe extern "C" fn(Object, Object);
            if self.modern {
                symbol!(gtk, "gtk_window_set_child", Add)(shell, view);
            } else {
                symbol!(gtk, "gtk_container_add", Add)(shell, view);
            }
            shell
        }
    }

    /// Call `callback` for a signal; its arguments are those of the signal.
    ///
    /// # Safety
    /// The callback's type has to match the signal.
    pub unsafe fn on(&self, object: Object, name: &CStr, callback: Callback, data: *mut c_void) {
        // SAFETY: promised by the caller.
        unsafe {
            let connect = symbol!(self.gtk, "g_signal_connect_data", Connect);
            connect(object, name.as_ptr(), callback, data, null_mut(), 0);
        }
    }

    /// Draw without the graphics card, which costs pages like these nothing
    /// and avoids driver trouble.
    ///
    /// # Safety
    /// `view` must be a web view.
    pub unsafe fn draw_plainly(&self, view: Object) -> Object {
        let (gtk, webkit) = (&self.gtk, &self.webkit);
        // SAFETY: as above. The numbers of this enumeration differ between the
        // versions, so they are looked up by name.
        unsafe {
            type Get = unsafe extern "C" fn(Object) -> Object;
            let settings = symbol!(webkit, "webkit_web_view_get_settings", Get)(view);
            type Kind = unsafe extern "C" fn() -> usize;
            let kind = symbol!(webkit, "webkit_hardware_acceleration_policy_get_type", Kind)();
            let class = symbol!(gtk, "g_type_class_ref", unsafe extern "C" fn(usize) -> Object)(kind);
            type ByNick = unsafe extern "C" fn(Object, *const c_char) -> *const c_int;
            let never = symbol!(gtk, "g_enum_get_value_by_nick", ByNick)(class, c"never".as_ptr());
            if !never.is_null() {
                // The value is the first member of the structure.
                type Set = unsafe extern "C" fn(Object, c_int);
                symbol!(webkit, "webkit_settings_set_hardware_acceleration_policy", Set)(settings, *never);
            }
            settings
        }
    }

    /// Let a page work at full speed and in a useful size although nobody
    /// sees it.
    ///
    /// # Safety
    /// `view` must be a web view inside of a realised window, and `settings`
    /// its settings.
    pub unsafe fn work_unseen(&self, view: Object, settings: Object, width: c_int, height: c_int) {
        let (gtk, webkit) = (&self.gtk, &self.webkit);
        // SAFETY: as above; the features live as long as their list.
        unsafe {
            type List = unsafe extern "C" fn() -> *mut c_void;
            type Length = unsafe extern "C" fn(*mut c_void) -> usize;
            type Item = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
            type Name = unsafe extern "C" fn(*mut c_void) -> *const c_char;
            type Enable = unsafe extern "C" fn(Object, *mut c_void, c_int);
            if let (Some(list), Some(length), Some(item), Some(name), Some(enable)) = (
                maybe::<List>(webkit, "webkit_settings_get_all_features"),
                maybe::<Length>(webkit, "webkit_feature_list_get_length"),
                maybe::<Item>(webkit, "webkit_feature_list_get"),
                maybe::<Name>(webkit, "webkit_feature_get_identifier"),
                maybe::<Enable>(webkit, "webkit_settings_set_feature_enabled"),
            ) {
                let features = list();
                for i in 0..length(features) {
                    let feature = item(features, i);
                    let id = name(feature);
                    if !id.is_null() && SLOWING.contains(&CStr::from_ptr(id).to_string_lossy().as_ref()) {
                        enable(settings, feature, 0);
                    }
                }
            }
            if self.modern {
                type Measure =
                    unsafe extern "C" fn(Object, c_int, c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_int);
                let (mut a, mut b, mut c, mut d) = (0, 0, 0, 0);
                symbol!(gtk, "gtk_widget_measure", Measure)(view, 0, -1, &mut a, &mut b, &mut c, &mut d);
                type Allocate = unsafe extern "C" fn(Object, c_int, c_int, c_int, *mut c_void);
                symbol!(gtk, "gtk_widget_allocate", Allocate)(view, width, height, -1, null_mut());
            } else {
                // x, y, width and height, as in `GdkRectangle`.
                let area = [0, 0, width, height];
                type Allocate = unsafe extern "C" fn(Object, *const c_int);
                symbol!(gtk, "gtk_widget_size_allocate", Allocate)(view, area.as_ptr());
            }
        }
    }

    /// Bring a window to the front. `token` is the desktop's permission to do
    /// so, handed over by the click that caused it.
    ///
    /// # Safety
    /// `shell` must be a window made here.
    pub unsafe fn present(&self, shell: Object, token: Option<&CStr>) {
        // SAFETY: as above.
        unsafe {
            if let Some(token) = token.filter(|t| !t.is_empty()) {
                type Text = unsafe extern "C" fn(Object, *const c_char);
                symbol!(self.gtk, "gtk_window_set_startup_id", Text)(shell, token.as_ptr());
            }
            type Act = unsafe extern "C" fn(Object);
            if !self.modern {
                symbol!(self.gtk, "gtk_widget_show_all", Act)(shell);
            }
            symbol!(self.gtk, "gtk_window_present", Act)(shell);
        }
    }
}
