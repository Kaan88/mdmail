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

#![cfg_attr(not(windows), allow(dead_code))]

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
/// next to the exe.
fn library_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MDMAIL_SERVO_LIBRARY") { return Some(PathBuf::from(p)); }
    Some(std::env::current_exe().ok()?.parent()?.join(FILE))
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

/// For the automation's `reader` probe: "servo", "servo untried" or "servo failed: why".
pub fn status() -> String {
    STATE.with(|s| match &*s.borrow() {
        State::Ready(_) => "servo".into(),
        State::Untried => "servo untried".into(),
        State::Failed(e) => format!("servo failed: {e}"),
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
    pub fn frame(&self) -> Option<Frame> {
        let mut f = Frame::EMPTY;
        // SAFETY: as above; `f` is written by the call.
        unsafe { (self.api.frame)(self.id, &mut f) }.then_some(f).filter(|f| !f.pixels.is_null())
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
    (if remote { Cow::Borrowed(html) } else { crate::mailview::quiet_remote(html) }, remote)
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
    fn spin_until(limit: Duration, until: impl Fn() -> bool) -> bool {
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

        // the frame shows the message: dark text on the white page
        assert!(spin_until(Duration::from_secs(10), || view.frame().is_some()));
        let f = view.frame().unwrap();
        // SAFETY: the engine's frame, read before the next call
        let px = unsafe { std::slice::from_raw_parts(f.pixels, (f.stride * f.height) as usize) };
        let dark = px.chunks_exact(4).filter(|p| p[0] < 100 && p[1] < 100 && p[2] < 100).count();
        assert!(dark > 200, "the text is drawn ({dark} dark pixels)");
    }
}
