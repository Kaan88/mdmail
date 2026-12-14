//! Servo as the message pages' engine (feature `servo-reader`, docs/SERVO-READER-PLAN.md).
//!
//! Servo lives in its own library, `mdmail_servo` (engines/servo, its own workspace: Servo's ICU
//! pins cannot share mdmail's lockfile), loaded here at run time behind the C table in
//! `engines/servo/src/abi.rs`. A library that is missing, of another interface version, or that
//! cannot start leaves the app on its system engine.
//!
//! The engine runs on the UI thread. Servo asks to be woken from its own threads; the wake hops
//! to the UI thread ([`post::hop`]) and runs [`spin`], which hands each view its events.
//!
//! A view shows the same shell as the system engines, in the form WebKitGTK gets
//! ([`crate::mailview::gtk_shell_html`]): its scripts post with an unguessable token (Servo
//! carries every frame's posts the same way, so the token tells the shell's own apart) and route
//! link clicks themselves (`card=true`), since a new window is refused without its address.

#![cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]

#[path = "../../../engines/servo/src/abi.rs"]
mod abi;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use abi::Frame;
// what the window's input code passes (Windows)
#[allow(unused_imports)]
pub use abi::{BUTTON_BACK, BUTTON_FORWARD, BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT};
#[allow(unused_imports)]
pub use abi::{MOD_ALT, MOD_CONTROL, MOD_META, MOD_SHIFT};
#[allow(unused_imports)]
pub use abi::{POINTER_DOWN, POINTER_LEAVE, POINTER_MOVE, POINTER_UP};
#[allow(unused_imports)]
pub use abi::{WHEEL_LINES, WHEEL_PAGES, WHEEL_PIXELS};

/// The library's file name next to the exe.
#[cfg(windows)]
const FILE: &str = "mdmail_servo.dll";
#[cfg(target_os = "macos")]
const FILE: &str = "libmdmail_servo.dylib";
#[cfg(not(any(windows, target_os = "macos")))]
const FILE: &str = "libmdmail_servo.so";

/// Where the library is: `MDMAIL_SERVO_LIBRARY` (a build or test that keeps it elsewhere), else
/// next to the exe, or in the bundle's sibling library folder (`../lib` in a Linux AppImage,
/// `../Frameworks` in a macOS `.app`).
fn library_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MDMAIL_SERVO_LIBRARY") { return Some(PathBuf::from(p)); }
    let exe = std::env::current_exe().ok()?;
    resolve_library_path(exe.parent()?)
}

fn resolve_library_path(exe_dir: &std::path::Path) -> Option<PathBuf> {
    let beside = exe_dir.join(FILE);
    if beside.is_file() { return Some(beside); }
    #[cfg(target_os = "linux")]
    if let Some(lib) = exe_dir.parent().map(|p| p.join("lib").join(FILE)).filter(|p| p.is_file()) {
        return Some(lib);
    }
    #[cfg(target_os = "macos")]
    if let Some(fw) = exe_dir.parent().map(|p| p.join("Frameworks").join(FILE)).filter(|p| p.is_file()) {
        return Some(fw);
    }
    Some(beside)
}

/// What one view hears from the engine.
#[derive(Debug, PartialEq)]
pub enum Event<'a> {
    /// The page posted this (`window.ipc.postMessage`).
    Message(&'a str),
    /// The page tried to go there; the engine refused it.
    Navigate(&'a str),
    /// A new frame is ready ([`View::frame`]).
    Frame,
    /// The cursor the page asks for (Servo's number, [`cursor`]).
    Cursor(i64),
    /// Load number `n` finished ([`View::load`]).
    Loaded(u64),
    /// The page's process is gone; the view shows nothing more.
    Crashed(&'a str),
    /// A script's result as JSON (empty when it failed), by its token.
    Script(u64, &'a str),
    /// A warning or error the page logged.
    Console(&'a str),
}

type Handler = Rc<dyn Fn(Event<'_>)>;

enum State {
    Untried,
    Failed(String),
    Ready(&'static abi::Api),
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State::Untried) };
    static HANDLERS: RefCell<HashMap<u64, Handler>> = RefCell::new(HashMap::new());
    /// Whether at least one Servo shell page has reported ready (`shell`).
    static SHELL_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Why the Servo pages stopped for the rest of the run (a page crashed).
    static STOPPED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// On non-Windows platforms, composition layers are used exclusively for Servo pages.
    #[cfg(not(windows))]
    static LAYER_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Layers of Servo pages dropped without the window at hand (reaped at the next draw).
    #[cfg(not(windows))]
    static RETIRED: RefCell<Vec<mdshared_ui::host::LayerId>> = const { RefCell::new(Vec::new()) };
}

/// `window.ipc.postMessage(body)` from a Servo page (the shell's token already stripped).
#[cfg(not(windows))]
pub type Ipc = Rc<dyn Fn(&str, &str)>;
/// A top-level navigation to `url` refused by Servo: returns whether it would have been allowed.
#[cfg(not(windows))]
pub type Navigation = Rc<dyn Fn(String) -> bool>;

/// Marks that a Servo composition layer is active (non-Windows).
#[cfg(not(windows))]
pub(super) fn layer_made() { LAYER_ON.with(|on| on.set(true)); }

/// Whether Servo composition layers are active on this platform (non-Windows).
#[cfg(not(windows))]
pub fn layers_active() -> bool { LAYER_ON.with(std::cell::Cell::get) && wanted() }

/// Schedules a dropped Servo page's layer to be removed from the host at the next draw.
#[cfg(not(windows))]
pub(super) fn retire(layer: mdshared_ui::host::LayerId) { RETIRED.with(|r| r.borrow_mut().push(layer)); }

/// Removes layers of Servo pages that were dropped without the window at hand.
#[cfg(not(windows))]
pub fn reap(cx: &mut mdshared_ui::host::Cx<'_, crate::ui::Msg>) {
    let gone = RETIRED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    if gone.is_empty() { return; }
    for layer in gone { cx.remove_layer(layer); }
    let _ = cx.commit_layers();
}

/// A wake asked for and not yet run: one hop for any number of wakes.
static WOKEN: AtomicBool = AtomicBool::new(false);
/// How a wake reaches the UI thread; tests spin by hand.
static WAKE_BY_HOP: AtomicBool = AtomicBool::new(true);

unsafe extern "C" fn wake(_: *mut std::ffi::c_void) {
    if WOKEN.swap(true, Ordering::AcqRel) { return; }
    if WAKE_BY_HOP.load(Ordering::Relaxed) && !crate::ui::post::hop(|_, _| spin()) {
        WOKEN.store(false, Ordering::Release);
    }
}

unsafe extern "C" fn event(_: *mut std::ffi::c_void, view: u64, kind: u32, value: i64, text: *const u8, len: usize) {
    let text = if text.is_null() || len == 0 { Cow::Borrowed("") }
        // SAFETY: the engine passes `len` bytes of UTF-8 that live for the call (abi.rs).
        else { String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text, len) }) };
    let ev = match kind {
        abi::EV_MESSAGE => Event::Message(&text),
        abi::EV_NAVIGATE => Event::Navigate(&text),
        abi::EV_FRAME => Event::Frame,
        abi::EV_CURSOR => Event::Cursor(value),
        abi::EV_LOADED => Event::Loaded(value as u64),
        abi::EV_CRASHED => Event::Crashed(&text),
        abi::EV_SCRIPT => Event::Script(value as u64, &text),
        abi::EV_CONSOLE => Event::Console(&text),
        _ => return,
    };
    // the handler runs with no borrow held: it may make or drop views
    let Some(h) = HANDLERS.with(|h| h.borrow().get(&view).cloned()) else { return };
    h(ev);
}

/// Loads the library and starts Servo on this (the UI) thread, once; later calls answer what
/// the first found.
pub fn engine() -> Result<&'static abi::Api, String> {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let State::Untried = *s {
            *s = match load() {
                Ok(api) => State::Ready(api),
                Err(e) => State::Failed(e),
            };
        }
        match &*s {
            State::Ready(api) => Ok(*api),
            State::Failed(e) => Err(e.clone()),
            State::Untried => unreachable!(),
        }
    })
}

/// Whether the engine started (without trying to start it).
pub fn started() -> bool { STATE.with(|s| matches!(*s.borrow(), State::Ready(_))) }

/// Marks that a Servo shell page finished starting up.
pub fn mark_running() { SHELL_READY.with(|r| r.set(true)); }

/// For the automation's `reader` probe: "never tried", "starting", "running", "failed: <reason>",
/// or "stopped: <reason>".
pub fn status() -> String {
    if let Some(why) = STOPPED.with(|s| s.borrow().clone()) { return format!("stopped: {why}"); }
    STATE.with(|s| match &*s.borrow() {
        State::Ready(_) => if SHELL_READY.with(|r| r.get()) { "running".into() } else { "starting".into() },
        State::Untried => "never tried".into(),
        State::Failed(e) => format!("failed: {e}"),
    })
}

fn load() -> Result<&'static abi::Api, String> {
    let path = library_path().ok_or("no path for the engine library")?;
    // SAFETY: the library is ours (engines/servo): loading it runs no code of its own beyond
    // Rust's static setup. It stays loaded for the life of the process (leaked below).
    let lib = unsafe { libloading::Library::new(&path) }.map_err(|e| format!("{}: {e}", path.display()))?;
    // SAFETY: the symbols' types are the interface's (abi.rs); the version is checked before
    // the table is read.
    let api = unsafe {
        let version: libloading::Symbol<unsafe extern "C" fn() -> u32> = lib.get(abi::ABI_SYMBOL).map_err(|e| e.to_string())?;
        let v = version();
        if v != abi::ABI_VERSION { return Err(format!("engine interface {v}, this build speaks {}", abi::ABI_VERSION)); }
        let table: libloading::Symbol<unsafe extern "C" fn() -> *const abi::Api> = lib.get(abi::API_SYMBOL).map_err(|e| e.to_string())?;
        let api = table();
        if api.is_null() || (*api).version != abi::ABI_VERSION { return Err("engine table of another version".into()); }
        &*api
    };
    std::mem::forget(lib);
    // the engine keeps a copy of the host
    let host = abi::Host { ctx: std::ptr::null_mut(), wake, event };
    // SAFETY: this is the UI thread, which every later call uses.
    if !unsafe { (api.start)(&host) } { return Err("Servo did not start".into()); }
    Ok(api)
}

/// Runs Servo's pending work and hands the views their events (UI thread).
pub fn spin() {
    WOKEN.store(false, Ordering::Release);
    let api = STATE.with(|s| if let State::Ready(api) = *s.borrow() { Some(api) } else { None });
    // SAFETY: the engine's own thread; `spin` calls back into `event` only.
    if let Some(api) = api { unsafe { (api.spin)() } }
}

/// The setting of the engine the message pages use (Settings > Reading): its index,
/// 0 the system's (WebView2 / WebKitGTK / WKWebView, the default) and 1 Servo's.
/// It applies from the next start.
pub const ENGINE_KEY: &str = crate::settings::MESSAGE_ENGINE_KEY;

/// Whether Servo is asked for: `MDMAIL_WEBVIEW` (`servo`, or `system` for the system's) over
/// the setting's index.
fn asked(env: Option<&str>, setting: i64) -> bool {
    match env.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("servo") => true,
        Some(v) if v.eq_ignore_ascii_case("system")
            || v.eq_ignore_ascii_case("webview2")
            || v.eq_ignore_ascii_case("webkit")
            || v.eq_ignore_ascii_case("webkitgtk")
            || v.eq_ignore_ascii_case("wkwebview") => false,
        _ => setting == 1,
    }
}

/// Whether the message pages are to be Servo's: asked for (the setting, or `MDMAIL_WEBVIEW`, read
/// once a run) and the engine has not failed to start.
pub fn wanted() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| asked(std::env::var("MDMAIL_WEBVIEW").ok().as_deref(), crate::settings::int_pref(ENGINE_KEY, 0)))
        && STATE.with(|s| !matches!(*s.borrow(), State::Failed(_)))
        && STOPPED.with(|s| s.borrow().is_none())
}

/// A Servo page crashed: the message pages are the system engine's for the rest of the run
/// (the plan's step 7). True the first time.
pub fn stopped(why: &str) -> bool {
    STOPPED.with(|s| {
        let mut s = s.borrow_mut();
        if s.is_some() { return false; }
        *s = Some(if why.is_empty() { "a page crashed".into() } else { why.to_string() });
        true
    })
}

/// The newest frame of view `id` (as [`View::frame`]), for a handler that has only the id.
pub fn frame_of(id: u64) -> Option<Frame> {
    let api = STATE.with(|s| if let State::Ready(api) = *s.borrow() { Some(api) } else { None })?;
    let mut f = Frame::EMPTY;
    // SAFETY: the engine's own thread; `f` is written by the call.
    unsafe { (api.frame)(id, &mut f) }.then_some(f).filter(|f| !f.pixels.is_null())
}

/// The longest post the shell's bridge takes (as WebKitGTK's, `linux.rs`).
const POST_LIMIT: usize = 1024 * 1024;

/// A post of the page as the shell's own: what follows the shell's token, or None (a message's
/// own script cannot post as the shell; nor can anything past the size limit).
pub fn shell_post<'a>(m: &'a str, token: &str) -> Option<&'a str> {
    if token.is_empty() { return None; }
    m.strip_prefix(token).filter(|b| b.len() <= POST_LIMIT)
}

/// One mouse event of the window's (`layer_input`) as Servo takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    /// `POINTER_*` with its `BUTTON_*`.
    Pointer { kind: u32, button: u32 },
    /// Device px; positive `dy` shows what is above, positive `dx` what is to the left.
    Wheel { dx: f64, dy: f64 },
}

/// The window's mouse event (`kind`, with `data` the wheel's in `WHEEL_DELTA` a notch, signed
/// as WebView2 takes it) for a page at `scale`: a notch moves the page as far as the window's
/// own lists move ([`mdshared_ui::host::WHEEL_LINE`] logical px).
pub fn mouse(kind: super::layer_input::MouseKind, data: u32, scale: f32) -> Mouse {
    use super::layer_input::{Btn, MouseKind};
    let button = |b: Btn| match b {
        Btn::Left => abi::BUTTON_LEFT,
        Btn::Right => abi::BUTTON_RIGHT,
        Btn::Middle => abi::BUTTON_MIDDLE,
        Btn::X1 => abi::BUTTON_BACK,
        Btn::X2 => abi::BUTTON_FORWARD,
    };
    let px = |d: u32| f64::from(d as i32) / 120.0 * f64::from(mdshared_ui::host::WHEEL_LINE) * f64::from(scale);
    match kind {
        MouseKind::Move => Mouse::Pointer { kind: abi::POINTER_MOVE, button: abi::BUTTON_LEFT },
        MouseKind::Leave => Mouse::Pointer { kind: abi::POINTER_LEAVE, button: abi::BUTTON_LEFT },
        // Servo counts a double click itself, from the presses' times and places
        MouseKind::Down(b) | MouseKind::Double(b) => Mouse::Pointer { kind: abi::POINTER_DOWN, button: button(b) },
        MouseKind::Up(b) => Mouse::Pointer { kind: abi::POINTER_UP, button: button(b) },
        // WebView2's wheel: positive scrolls up; its horizontal wheel: positive scrolls right
        MouseKind::Wheel => Mouse::Wheel { dx: 0.0, dy: px(data) },
        MouseKind::HWheel => Mouse::Wheel { dx: -px(data), dy: 0.0 },
    }
}

/// The keys held with a mouse event (`layer_input`'s `MK_` flags) as Servo's modifiers.
pub fn mouse_mods(keys: u32) -> u32 {
    use super::layer_input::{MK_CONTROL, MK_SHIFT};
    (if keys & MK_SHIFT != 0 { abi::MOD_SHIFT } else { 0 }) | (if keys & MK_CONTROL != 0 { abi::MOD_CONTROL } else { 0 })
}

/// A key the window got (by its name and the text it typed), as Servo takes it: its DOM key
/// value and code. None for a key with neither (a modifier alone).
pub fn dom_key(name: Option<&mdshared_ui::keys::KeyName>, text: Option<&str>) -> Option<(String, String)> {
    use mdshared_ui::keys::KeyName as K;
    let named = |key: &str, code: &str| Some((key.to_owned(), code.to_owned()));
    // the text typed, when it is text (Ctrl with a letter types a control character)
    let typed = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
    match name {
        Some(K::Tab) => named("Tab", "Tab"),
        Some(K::Escape) => named("Escape", "Escape"),
        Some(K::Enter) => named("Enter", "Enter"),
        Some(K::Space) => named(" ", "Space"),
        Some(K::Backspace) => named("Backspace", "Backspace"),
        Some(K::Delete) => named("Delete", "Delete"),
        Some(K::Home) => named("Home", "Home"),
        Some(K::End) => named("End", "End"),
        Some(K::PageUp) => named("PageUp", "PageUp"),
        Some(K::PageDown) => named("PageDown", "PageDown"),
        Some(K::Up) => named("ArrowUp", "ArrowUp"),
        Some(K::Down) => named("ArrowDown", "ArrowDown"),
        Some(K::Left) => named("ArrowLeft", "ArrowLeft"),
        Some(K::Right) => named("ArrowRight", "ArrowRight"),
        Some(K::F(n)) => Some((format!("F{n}"), format!("F{n}"))),
        Some(K::Char(c)) => {
            let code = if c.is_ascii_alphabetic() { format!("Key{}", c.to_ascii_uppercase()) }
                else if c.is_ascii_digit() { format!("Digit{c}") } else { "Unidentified".into() };
            Some((typed.map_or_else(|| c.to_string(), str::to_owned), code))
        }
        None => typed.map(|t| (t.to_owned(), "Unidentified".to_owned())),
    }
}

/// The window's modifiers as Servo's (the primary one is Command on a Mac).
pub fn key_mods(m: mdshared_ui::keys::Mods) -> u32 {
    let primary = if mdshared_ui::keys::MAC { abi::MOD_META } else { abi::MOD_CONTROL };
    (if m.ctrl { primary } else { 0 }) | (if m.shift { abi::MOD_SHIFT } else { 0 })
        | (if m.alt { abi::MOD_ALT } else { 0 }) | (if m.control { abi::MOD_CONTROL } else { 0 })
}

/// The text selected in the page: in the shell's document, else in a message's frame.
pub const SELECTION_JS: &str = "(function(){try{var s=String(getSelection());if(s)return s;var fs=document.querySelectorAll('iframe');for(var i=0;i<fs.length;i++){try{var t=String(fs[i].contentWindow.getSelection());if(t)return t}catch(e){}}}catch(e){}return ''})()";

/// One page of the engine. Dropped, the page goes.
pub struct View {
    id: u64,
    api: &'static abi::Api,
}

impl View {
    /// A new view of `width` x `height` device px at `scale`, telling `on` what happens in it.
    pub fn new(width: u32, height: u32, scale: f32, on: impl Fn(Event<'_>) + 'static) -> Result<View, String> {
        let api = engine()?;
        // SAFETY: the engine's own thread.
        let id = unsafe { (api.view_new)(width, height, scale) };
        if id == 0 { return Err("Servo could not make a view".into()); }
        HANDLERS.with(|h| h.borrow_mut().insert(id, Rc::new(on)));
        Ok(View { id, api })
    }

    pub fn id(&self) -> u64 { self.id }

    /// Shows `html` as the whole page; answers the load's number ([`Event::Loaded`]).
    pub fn load(&self, html: &str) -> u64 {
        // SAFETY: the engine's own thread; the text lives for the call.
        unsafe { (self.api.load)(self.id, html.as_ptr(), html.len()) }
    }

    /// Whether the page may fetch remote (http, https) resources.
    pub fn set_remote(&self, allow: bool) {
        // SAFETY: as above.
        unsafe { (self.api.set_remote)(self.id, allow) }
    }

    /// Runs `js` in the page; a nonzero `token` brings its result back ([`Event::Script`]).
    pub fn script(&self, js: &str, token: u64) {
        // SAFETY: as above.
        unsafe { (self.api.script)(self.id, js.as_ptr(), js.len(), token) }
    }

    pub fn resize(&self, width: u32, height: u32, scale: f32) {
        // SAFETY: as above.
        unsafe { (self.api.resize)(self.id, width, height, scale) }
    }

    /// The newest frame: premultiplied BGRA, good until the next call or the view's drop.
    pub fn frame(&self) -> Option<Frame> { frame_of(self.id) }

    /// One of the window's mouse events ([`mouse`]) at device px from the page's corner.
    pub fn mouse(&self, m: Mouse, at: (f32, f32), mods: u32) {
        match m {
            Mouse::Pointer { kind, button } => self.pointer(kind, at, button, mods),
            Mouse::Wheel { dx, dy } => self.wheel((dx, dy), abi::WHEEL_PIXELS, at, mods),
        }
    }

    /// A pointer event at device px from the page's corner.
    pub fn pointer(&self, kind: u32, (x, y): (f32, f32), button: u32, mods: u32) {
        // SAFETY: as above.
        unsafe { (self.api.pointer)(self.id, kind, x, y, button, mods) }
    }

    /// A wheel turn at device px; positive `dy` shows what is above.
    pub fn wheel(&self, (dx, dy): (f64, f64), unit: u32, (x, y): (f32, f32), mods: u32) {
        // SAFETY: as above.
        unsafe { (self.api.wheel)(self.id, dx, dy, unit, x, y, mods) }
    }

    /// A key by its DOM key value and code.
    pub fn key(&self, down: bool, key: &str, code: &str, mods: u32, repeat: bool) {
        // SAFETY: as above.
        unsafe { (self.api.key)(self.id, down, key.as_ptr(), key.len(), code.as_ptr(), code.len(), mods, repeat) }
    }

    /// A key pressed and let go (the window hears only the press), by its DOM key and code.
    pub fn press(&self, key: &str, code: &str, mods: u32, repeat: bool) {
        self.key(true, key, code, mods, repeat);
        self.key(false, key, code, mods, false);
    }

    pub fn focus(&self, focused: bool) {
        // SAFETY: as above.
        unsafe { (self.api.focus)(self.id, focused) }
    }

    pub fn set_visible(&self, visible: bool) {
        // SAFETY: as above.
        unsafe { (self.api.set_visible)(self.id, visible) }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        HANDLERS.with(|h| h.borrow_mut().remove(&self.id));
        // SAFETY: the engine's own thread.
        unsafe { (self.api.view_drop)(self.id) }
    }
}

/// The toolkit's cursor for Servo's number (abi.rs, Servo's own order).
pub fn cursor(n: i64) -> mdshared_ui::cursor::Cursor {
    use mdshared_ui::cursor::Cursor;
    match n {
        abi::CURSOR_POINTER => Cursor::Hand,
        abi::CURSOR_TEXT => Cursor::Text,
        _ => Cursor::Default,
    }
}

/// A message page as Servo is given it: when its policy lets no remote content in, the remote
/// sources in its markup are moved aside first, so Servo's speculative parser (which fetches
/// before the policy is read) finds none ([`crate::mailview::quiet_remote`]). The view's own
/// switch refuses the rest ([`View::set_remote`]).
pub fn page(html: &str) -> (Cow<'_, str>, bool) {
    let remote = crate::mailview::page_allows_remote(html);
    let page = if remote { Cow::Borrowed(html) } else { crate::mailview::quiet_remote(html) };
    (Cow::Owned(centred(&page)), remote)
}

/// What Chromium and WebKit do and Servo does not: `<td align=center>` centres the blocks in the
/// cell too (a nested table), not only its text. The rule has no weight (`:where`), so any rule
/// of the message's own wins, as over the other engines' hint.
const CENTRING: &str = r#"<style>:where(td[align="center" i],th[align="center" i]){text-align:-webkit-center}</style>"#;

/// `html` with [`CENTRING`] first, after a leading doctype (so the page keeps its mode).
fn centred(html: &str) -> String {
    let start = html.len() - html.trim_start().len();
    let rest = &html[start..];
    let at = if rest.get(..9).is_some_and(|d| d.eq_ignore_ascii_case("<!doctype")) {
        rest.find('>').map_or(html.len(), |e| start + e + 1)
    } else { 0 };
    format!("{}{CENTRING}{}", &html[..at], &html[at..])
}

/// A fresh token for the shell's posts (hex, 32 digits).
pub fn token() -> Result<String, String> {
    let mut t = [0u8; 16];
    getrandom::fill(&mut t).map_err(|e| e.to_string())?;
    Ok(t.iter().map(|b| format!("{b:02x}")).collect())
}

/// A cell the tests use to count wakes and spins by hand.
#[cfg(test)]
pub(crate) fn spin_by_hand() { WAKE_BY_HOP.store(false, Ordering::Relaxed); }

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Spins until `until` holds or the time runs out.
    fn spin_until(limit: Duration, mut until: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while !until() {
            if start.elapsed() > limit { return false; }
            spin();
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }

    /// The reader's own shell in Servo: it starts, shows a message in its frame, measures and
    /// reveals it, as the system engines do. Needs the engine library built
    /// (`cd engines/servo && cargo build --release`) and named by `MDMAIL_SERVO_LIBRARY`; without
    /// it the test says so and passes.
    #[test]
    fn the_shell_runs_in_servo() {
        if std::env::var_os("MDMAIL_SERVO_LIBRARY").is_none() {
            eprintln!("skipped: MDMAIL_SERVO_LIBRARY names no Servo engine library");
            return;
        }
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            // SAFETY: set before Servo starts, on the only thread that reads it now
            unsafe { std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir()) };
        }
        spin_by_hand();
        let token = token().unwrap();
        let heard: Rc<RefCell<Vec<String>>> = Rc::default();
        let other: Rc<RefCell<Vec<String>>> = Rc::default();
        let (h, o, t) = (heard.clone(), other.clone(), token.clone());
        let view = View::new(800, 600, 1.0, move |ev| match ev {
            Event::Message(m) => match m.strip_prefix(&t) {
                Some(m) => h.borrow_mut().push(m.to_owned()),
                None => o.borrow_mut().push(m.to_owned()),
            },
            Event::Crashed(r) => o.borrow_mut().push(format!("crashed {r}")),
            Event::Console(c) => o.borrow_mut().push(format!("console {c}")),
            Event::Loaded(n) => o.borrow_mut().push(format!("loaded {n}")),
            Event::Script(n, r) => o.borrow_mut().push(format!("script {n} {r}")),
            _ => {}
        }).expect("the engine starts");
        view.load(&crate::mailview::gtk_shell_html(&token));
        assert!(spin_until(Duration::from_secs(30), || heard.borrow().iter().any(|m| m == "shell")), "the shell says it is up: {:?} {:?}", heard.borrow(), other.borrow());

        // a message page as the reader builds it, remote content blocked by its policy
        let mail = "<!doctype html><html><head><meta charset=utf-8><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:; script-src 'none'\"></head>\
<body><p style=\"font-size:40px;color:#000\">Hello from Servo</p><img src=\"https://example.com/x.png\"></body></html>";
        let (shown, remote) = page(mail);
        assert!(!remote);
        assert!(!shown.contains(" src=\"https://example.com") && shown.contains("data-blocked-src=\"https://example.com"), "remote sources are moved aside before Servo sees them");
        view.set_remote(remote);
        let js = format!("window.__bb.show(1,{},{},{},[])", serde_json::Value::from(shown.as_ref()), serde_json::Value::from("#ffffff"),
            serde_json::Value::from(crate::mailview::mail_sandbox(false)));
        view.script(&js, 0);
        assert!(spin_until(Duration::from_secs(30), || heard.borrow().iter().any(|m| m.starts_with("ready:1:"))), "the message lays out: {:?} {:?}", heard.borrow(), other.borrow());
        view.script("window.__bb.reveal(1,false)", 0);
        assert!(spin_until(Duration::from_secs(30), || heard.borrow().iter().any(|m| m == "revealed:1")), "and shows: {:?}", heard.borrow());
        assert!(heard.borrow().iter().any(|m| m.starts_with("height:1:")), "the shell measures it: {:?}", heard.borrow());
        assert!(other.borrow().iter().all(|m| !m.starts_with("crashed") && m.contains(' ')), "nothing posts without the token: {:?}", other.borrow());

        // the frame shows the message: dark text on the white page (once Servo has painted the
        // reveal, which a busy machine takes a while for)
        let dark = || view.frame().map_or(0, |f| {
            // SAFETY: the engine's frame, read before the next call
            let px = unsafe { std::slice::from_raw_parts(f.pixels, (f.stride * f.height) as usize) };
            px.chunks_exact(4).filter(|p| p[0] < 100 && p[1] < 100 && p[2] < 100).count()
        });
        spin_until(Duration::from_secs(20), || dark() > 200);
        let dark = dark();
        assert!(dark > 200, "the text is drawn ({dark} dark pixels)");

        // where the text is: the rows and columns that have dark pixels
        let (mut top, mut bottom, mut left, mut right) = (u32::MAX, 0, u32::MAX, 0);
        {
            let f = view.frame().unwrap();
            // SAFETY: as above
            let px = unsafe { std::slice::from_raw_parts(f.pixels, (f.stride * f.height) as usize) };
            for y in 0..f.height {
                for x in 0..f.width {
                    let p = &px[(y * f.stride + x * 4) as usize..][..4];
                    if p[0] < 100 && p[1] < 100 && p[2] < 100 { top = top.min(y); bottom = bottom.max(y); left = left.min(x); right = right.max(x); }
                }
            }
        }
        let mid = ((top + bottom) / 2) as f32;
        // a drag across the text selects it, and the window reads the selection for a copy
        let picked: Rc<RefCell<Vec<(u64, String)>>> = Rc::default();
        {
            // the scripts' results come to the view's handler: watch them from here on
            let p = picked.clone();
            let h = HANDLERS.with(|h| h.borrow().get(&view.id()).cloned()).unwrap();
            HANDLERS.with(|hs| hs.borrow_mut().insert(view.id(), Rc::new(move |ev: Event<'_>| {
                if let Event::Script(n, v) = ev { p.borrow_mut().push((n, v.to_owned())); }
                h(ev);
            })));
        }
        let selected = |token: u64| -> String {
            view.script(SELECTION_JS, token);
            assert!(spin_until(Duration::from_secs(10), || picked.borrow().iter().any(|(n, _)| *n == token)), "the selection is read");
            let v = picked.borrow().iter().find(|(n, _)| *n == token).map(|(_, v)| v.clone()).unwrap();
            serde_json::from_str::<String>(&v).unwrap_or_else(|_| panic!("a string: {v}"))
        };
        assert_eq!(selected(1), "", "nothing is selected yet");
        view.pointer(abi::POINTER_MOVE, (left as f32 - 2.0, mid), abi::BUTTON_LEFT, 0);
        view.pointer(abi::POINTER_DOWN, (left as f32 - 2.0, mid), abi::BUTTON_LEFT, 0);
        spin();
        std::thread::sleep(Duration::from_millis(5));
        for i in 1..=10 { view.pointer(abi::POINTER_MOVE, (left as f32 + (right - left) as f32 * i as f32 / 10.0 + 2.0, mid), abi::BUTTON_LEFT, 0); spin(); }
        view.pointer(abi::POINTER_UP, (right as f32 + 2.0, mid), abi::BUTTON_LEFT, 0);
        let mut got = String::new();
        let mut token = 1;
        spin_until(Duration::from_secs(10), || { token += 1; got = selected(token); got.contains("Servo") });
        assert!(got.contains("Hello from Servo"), "a drag selects the text: {got:?}");
        // a click clears it; Ctrl+A in the message selects the message
        view.pointer(abi::POINTER_DOWN, (left as f32 + 5.0, mid), abi::BUTTON_LEFT, 0);
        view.pointer(abi::POINTER_UP, (left as f32 + 5.0, mid), abi::BUTTON_LEFT, 0);
        assert!(spin_until(Duration::from_secs(10), || { token += 1; selected(token).is_empty() }), "a click clears the selection");
        view.focus(true);
        let (key, code) = dom_key(Some(&mdshared_ui::keys::KeyName::Char('a')), Some("\u{1}")).unwrap();
        assert_eq!((key.as_str(), code.as_str()), ("a", "KeyA"));
        view.press(&key, &code, key_mods(mdshared_ui::keys::Mods { ctrl: true, ..Default::default() }), false);
        got.clear();
        spin_until(Duration::from_secs(10), || { token += 1; got = selected(token); got.contains("Servo") });
        assert!(got.contains("Hello from Servo"), "Ctrl+A selects the message: {got:?}");

        // a right-click in the message: the body menu's script reports what is under it, for the
        // window's own menu, as from WebView2
        view.pointer(abi::POINTER_MOVE, (left as f32 + 20.0, mid), abi::BUTTON_RIGHT, 0);
        view.pointer(abi::POINTER_DOWN, (left as f32 + 20.0, mid), abi::BUTTON_RIGHT, 0);
        view.pointer(abi::POINTER_UP, (left as f32 + 20.0, mid), abi::BUTTON_RIGHT, 0);
        assert!(spin_until(Duration::from_secs(10), || heard.borrow().iter().any(|m| m.starts_with("ctx:"))),
            "a right-click reports the menu's hit: {:?} {:?}", heard.borrow(), other.borrow());
        drop(view);

        // the window's wheel scrolls a page the way it scrolls the window's own lists: a notch
        // down shows what is below
        let results: Rc<RefCell<Vec<(u64, String)>>> = Rc::default();
        let loaded: Rc<RefCell<Vec<u64>>> = Rc::default();
        let (r, l) = (results.clone(), loaded.clone());
        let tall = View::new(400, 300, 1.0, move |ev| match ev {
            Event::Script(n, v) => r.borrow_mut().push((n, v.to_owned())),
            Event::Loaded(n) => l.borrow_mut().push(n),
            _ => {}
        }).unwrap();
        let n = tall.load("<!doctype html><body style=\"margin:0\"><div style=\"height:5000px;width:3000px\">tall</div></body>");
        assert!(spin_until(Duration::from_secs(30), || loaded.borrow().contains(&n)), "the tall page loads");
        assert!(spin_until(Duration::from_secs(10), || tall.frame().is_some()));
        let tokens = std::cell::Cell::new(0u64);
        let scrolled = || {
            tokens.set(tokens.get() + 1);
            let token = tokens.get();
            tall.script("[window.scrollX, window.scrollY]", token);
            assert!(spin_until(Duration::from_secs(10), || results.borrow().iter().any(|(n, _)| *n == token)));
            let v = results.borrow().iter().find(|(n, _)| *n == token).unwrap().1.clone();
            serde_json::from_str::<(f64, f64)>(&v).unwrap_or_else(|_| panic!("a position: {v}"))
        };
        use crate::ui::webview::layer_input::MouseKind;
        tall.mouse(mouse(MouseKind::Move, 0, 1.0), (100.0, 100.0), 0);
        // one notch down (WebView2's wheel: negative scrolls down)
        tall.mouse(mouse(MouseKind::Wheel, (-120i32) as u32, 1.0), (100.0, 100.0), 0);
        let mut at = (0.0, 0.0);
        spin_until(Duration::from_secs(5), || { at = scrolled(); at.1 > 0.0 });
        assert!(at.1 > 0.0 && at.0 == 0.0, "a notch down scrolls down: {at:?}");
        // a notch of the horizontal wheel to the right shows what is to the right
        tall.mouse(mouse(MouseKind::HWheel, 120, 1.0), (100.0, 100.0), 0);
        spin_until(Duration::from_secs(5), || { at = scrolled(); at.0 > 0.0 });
        assert!(at.0 > 0.0, "a notch right scrolls right: {at:?}");
    }

    #[test]
    fn the_centring_rule_goes_first_after_the_doctype() {
        assert_eq!(centred("<p>x"), format!("{CENTRING}<p>x"));
        assert_eq!(centred("\n <!DOCTYPE html>\n<html>"), format!("\n <!DOCTYPE html>{CENTRING}\n<html>"));
        assert_eq!(centred("<!doctype html PUBLIC \"x\"><b>"), format!("<!doctype html PUBLIC \"x\">{CENTRING}<b>"));
        assert_eq!(centred(""), CENTRING);
        // the remote switch is read before, from the message's own markup
        let (p, remote) = page("<!DOCTYPE html><img src=\"https://e.test/a.png\">");
        assert!(p.starts_with("<!DOCTYPE html><style>") && !remote);
    }

    #[test]
    fn the_environment_says_before_the_setting() {
        assert!(!asked(None, 0));
        assert!(asked(None, 1));
        assert!(!asked(None, 7), "an unknown index is the system's");
        assert!(asked(Some("Servo"), 0));
        assert!(!asked(Some("system"), 1));
        assert!(!asked(Some("WebView2"), 1));
        assert!(!asked(Some("WebKitGTK"), 1));
        assert!(!asked(Some("WKWebView"), 1));
        assert!(asked(Some(""), 1), "an empty variable leaves the setting");
    }

    #[test]
    fn library_path_falls_back_to_beside_exe() {
        let dir = std::env::temp_dir().join("mdmail-servo-path-nonexistent");
        assert_eq!(resolve_library_path(&dir), Some(dir.join(FILE)));
    }

    #[test]
    fn only_the_shells_own_posts_pass() {
        assert_eq!(shell_post("abcready:1:#fff", "abc"), Some("ready:1:#fff"));
        assert_eq!(shell_post("ready:1:#fff", "abc"), None);
        assert_eq!(shell_post("abc", ""), None, "no token, no posts");
        assert_eq!(shell_post(&format!("abc{}", "x".repeat(POST_LIMIT + 1)), "abc"), None);
    }

    #[test]
    fn the_windows_mouse_as_servo_takes_it() {
        use crate::ui::webview::layer_input::{Btn, MouseKind, MK_CONTROL, MK_LBUTTON, MK_SHIFT};
        assert_eq!(mouse(MouseKind::Down(Btn::Left), 0, 1.0), Mouse::Pointer { kind: abi::POINTER_DOWN, button: abi::BUTTON_LEFT });
        assert_eq!(mouse(MouseKind::Double(Btn::Right), 0, 1.0), Mouse::Pointer { kind: abi::POINTER_DOWN, button: abi::BUTTON_RIGHT });
        assert_eq!(mouse(MouseKind::Up(Btn::X1), 0, 1.0), Mouse::Pointer { kind: abi::POINTER_UP, button: abi::BUTTON_BACK });
        assert_eq!(mouse(MouseKind::Leave, 0, 1.0), Mouse::Pointer { kind: abi::POINTER_LEAVE, button: abi::BUTTON_LEFT });
        let line = f64::from(mdshared_ui::host::WHEEL_LINE);
        assert_eq!(mouse(MouseKind::Wheel, 120, 2.0), Mouse::Wheel { dx: 0.0, dy: line * 2.0 });
        assert_eq!(mouse(MouseKind::Wheel, (-240i32) as u32, 1.0), Mouse::Wheel { dx: 0.0, dy: -2.0 * line });
        assert_eq!(mouse(MouseKind::HWheel, 120, 1.0), Mouse::Wheel { dx: -line, dy: 0.0 });
        assert_eq!(mouse_mods(MK_LBUTTON | MK_SHIFT | MK_CONTROL), abi::MOD_SHIFT | abi::MOD_CONTROL);
        assert_eq!(mouse_mods(MK_LBUTTON), 0);
    }
}
