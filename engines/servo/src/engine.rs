//! One Servo per process, on the thread that started it, and the views mdmail shows with it.
//!
//! Servo calls the views' delegates from inside `spin_event_loop`; they only record what
//! happened in a queue, which `spin` hands to the host once Servo has returned. So the host may
//! call back into the engine from its event callback without meeting a borrowed engine.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::str::FromStr;

use dpi::PhysicalSize;
use servo::{
    Code, ConsoleLogLevel, Cursor, DevicePoint, EventLoopWaker, InputEvent, JSValue, Key, KeyState, KeyboardEvent,
    LoadStatus, Location, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent, MouseLeftViewportEvent,
    MouseMoveEvent, NavigationRequest, Preferences, RenderingContext, Servo, ServoBuilder, ServoDelegate,
    SoftwareRenderingContext, WebResourceLoad, WebResourceResponse, WebView, WebViewBuilder, WebViewDelegate,
    WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

use crate::abi;

/// The host every page is served from. `.invalid` never resolves, and the engine answers every
/// request for it itself.
pub const HOST: &str = "mdmail.invalid";

/// What a page's `window.ipc.postMessage(m)` becomes: a debug console line that starts with this
/// marker, which the console handler turns back into the message. `%s` keeps Servo's console
/// formatting away from the message's own `%` signs. Messages from a frame arrive the same way;
/// the app tells its own scripts' messages apart by the token they carry (as on WebKitGTK).
const MARK: &str = "\u{1}mdmail-ipc\u{1}";
/// Servo runs user scripts only after the document's own early scripts, and the shell posts from
/// its first line, so the page gets `window.ipc` as its first script instead.
const IPC_SCRIPT: &str = "(function(){var d=console.debug.bind(console);\
Object.defineProperty(window,'ipc',{value:Object.freeze({postMessage:function(m){d('%s','\\u0001mdmail-ipc\\u0001'+String(m))}}),configurable:false,writable:false})})();";

/// `html` with [`IPC_SCRIPT`] as its first script: right after `<head>`, else after the doctype.
pub fn with_ipc(html: &str) -> String {
    let tag = format!("<script>{IPC_SCRIPT}</script>");
    let lower = html.get(..html.len().min(4096)).unwrap_or(html).to_ascii_lowercase();
    let at = lower
        .find("<head")
        .filter(|&i| matches!(lower.as_bytes().get(i + 5), Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')))
        .and_then(|i| lower[i..].find('>').map(|j| i + j + 1))
        .or_else(|| lower.trim_start().starts_with("<!doctype").then(|| lower.find('>').map(|j| j + 1)).flatten())
        .unwrap_or(0);
    let mut out = String::with_capacity(html.len() + tag.len());
    out.push_str(&html[..at]);
    out.push_str(&tag);
    out.push_str(&html[at..]);
    out
}

/// `MDMAIL_SERVO_LOG=1`: what each view loads, where it navigates and what it logs, on stderr.
fn log(what: std::fmt::Arguments<'_>) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("MDMAIL_SERVO_LOG").is_some_and(|v| v == "1")) {
        eprintln!("mdmail-servo: {what}");
    }
}

struct Event {
    view: u64,
    kind: u32,
    value: i64,
    text: String,
}

type Queue = Rc<RefCell<Vec<Event>>>;

#[derive(Clone, Copy)]
struct HostRef(abi::Host);
// The host promises that `wake` may be called from any thread (abi.rs).
unsafe impl Send for HostRef {}
unsafe impl Sync for HostRef {}

#[derive(Clone)]
struct Waker(HostRef);
impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
    fn wake(&self) {
        let h = self.0.0;
        unsafe { (h.wake)(h.ctx) }
    }
}

/// Deny-by-default global delegate: Servo routes requests without a live WebView (e.g. while a
/// view is closing) here instead of to a view's `Page`. Only in-document schemes pass.
struct GlobalDelegate;
impl ServoDelegate for GlobalDelegate {
    fn load_web_resource(&self, load: WebResourceLoad) {
        let url = load.request().url.clone().into_url();
        log(format_args!("global resource {url}"));
        match url.scheme() {
            "data" | "about" | "blob" => {}
            _ => load.intercept(WebResourceResponse::new(url).status_code(http::StatusCode::FORBIDDEN)).finish(),
        }
    }
}

/// What a view's delegate knows: the page it serves and whether remote content may load.
struct Page {
    id: u64,
    html: RefCell<String>,
    serial: Cell<u64>,
    remote: Cell<bool>,
    dirty: Cell<bool>,
    queue: Queue,
}

impl Page {
    fn url(&self) -> String {
        format!("http://{HOST}/{}/{}", self.id, self.serial.get())
    }
    fn push(&self, kind: u32, value: i64, text: String) {
        self.queue.borrow_mut().push(Event { view: self.id, kind, value, text });
    }
}

impl WebViewDelegate for Page {
    fn notify_new_frame_ready(&self, webview: WebView) {
        webview.paint();
        self.dirty.set(true);
        self.push(abi::EV_FRAME, 0, String::new());
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        log(format_args!("view {} load {status:?} at {:?}", self.id, webview.url().map(|u| u.to_string())));
        // only the page this view serves now: not the blank page before it, not an older load
        if matches!(status, LoadStatus::Complete) && webview.url().is_some_and(|u| u.as_str() == self.url()) {
            self.push(abi::EV_LOADED, self.serial.get() as i64, String::new());
        }
    }

    fn notify_cursor_changed(&self, _: WebView, cursor: Cursor) {
        self.push(abi::EV_CURSOR, cursor as u8 as i64, String::new());
    }

    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        self.push(abi::EV_CRASHED, 0, reason);
    }

    fn show_console_message(&self, _: WebView, level: ConsoleLogLevel, message: String) {
        log(format_args!("view {} console {level:?} {message:?}", self.id));
        if let Some(m) = message.strip_prefix(MARK) {
            if matches!(level, ConsoleLogLevel::Debug) {
                self.push(abi::EV_MESSAGE, 0, m.to_owned());
            }
            return;
        }
        if matches!(level, ConsoleLogLevel::Warn | ConsoleLogLevel::Error) {
            self.push(abi::EV_CONSOLE, 0, message);
        }
    }

    fn request_navigation(&self, _: WebView, request: NavigationRequest) {
        let url = request.url.clone();
        log(format_args!("view {} navigation to {url}", self.id));
        // the page itself, and the frames the shell writes its messages into
        if url.as_str() == self.url() || matches!(url.as_str(), "about:srcdoc" | "about:blank") {
            request.allow();
            return;
        }
        request.deny();
        self.push(abi::EV_NAVIGATE, 0, url.to_string());
    }

    // request_create_new: not answered, so no new view opens. The app's shell routes link clicks
    // itself (as on WebKitGTK), so a message cannot open a window.

    fn load_web_resource(&self, _: WebView, load: WebResourceLoad) {
        let url = load.request().url.clone().into_url();
        log(format_args!("view {} resource {url}", self.id));
        if url.host_str() == Some(HOST) {
            let mut headers = http::HeaderMap::new();
            if url.as_str() == self.url() {
                headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/html; charset=utf-8"));
                headers.insert(http::header::CACHE_CONTROL, http::HeaderValue::from_static("no-store"));
                let body = self.html.borrow().clone().into_bytes();
                let mut l = load.intercept(WebResourceResponse::new(url).headers(headers).status_code(http::StatusCode::OK));
                l.send_body_data(body);
                l.finish();
            } else {
                load.intercept(WebResourceResponse::new(url).status_code(http::StatusCode::NOT_FOUND)).finish();
            }
            return;
        }
        match url.scheme() {
            // what the page carries inside itself
            "data" | "about" | "blob" => {}
            "http" | "https" if self.remote.get() => {}
            // remote content while it is off; file:, and anything else a message names
            _ => load.intercept(WebResourceResponse::new(url).status_code(http::StatusCode::FORBIDDEN)).finish(),
        }
    }
}

struct View {
    /// Made at the first `load`: Servo drops a `load` on a view that has not shown a page yet.
    webview: Option<WebView>,
    scale: f32,
    size: PhysicalSize<u32>,
    visible: bool,
    focused: bool,
    /// Remote-content permission staged for the next document `load()`. Opening remote content
    /// never mutates an already-live blocked `Page`, so a still-alive document cannot ride on it.
    next_remote: bool,
    context: Rc<SoftwareRenderingContext>,
    page: Rc<Page>,
    frame: Vec<u8>,
    frame_size: (u32, u32),
}

struct Engine {
    /// Dropped before `servo` so every WebView and rendering context is gone before Servo tears down.
    views: HashMap<u64, View>,
    servo: Servo,
    host: abi::Host,
    queue: Queue,
    next: u64,
    tokens: u64,
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

/// Runs `f` with the engine, if it started on this thread.
fn with<R>(f: impl FnOnce(&mut Engine) -> R) -> Option<R> {
    ENGINE.with(|e| e.try_borrow_mut().ok().and_then(|mut e| e.as_mut().map(f)))
}

fn view<R>(id: u64, f: impl FnOnce(&mut View) -> R) -> Option<R> {
    with(|e| e.views.get_mut(&id).map(f)).flatten()
}

pub fn start(host: abi::Host) -> bool {
    if ENGINE.with(|e| e.borrow().is_some()) {
        return true;
    }
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut prefs = Preferences::default();
    // the app's own proxy settings never apply here; remote content goes direct, as the system
    // engines' does
    prefs.network_http_proxy_uri = String::new();
    prefs.network_https_proxy_uri = String::new();
    // nothing a message loads is kept on disk
    prefs.network_http_disk_cache = String::new();
    // only the app's own scripts run (a message's are blocked by its policy); the interpreter is
    // enough for them and keeps generated code out of the process
    prefs.js_disable_jit = true;
    prefs.dom_serviceworker_enabled = false;
    prefs.dom_indexeddb_enabled = false;
    prefs.dom_webgpu_enabled = false;
    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ServoBuilder::default().preferences(prefs).event_loop_waker(Box::new(Waker(HostRef(host)))).build()
    }));
    let Ok(servo) = built else { return false };
    servo.set_delegate(Rc::new(GlobalDelegate));
    ENGINE.with(|e| {
        *e.borrow_mut() = Some(Engine {
            views: HashMap::new(),
            servo,
            host,
            queue: Rc::default(),
            next: 1,
            tokens: 0,
        })
    });
    true
}

/// Drops all remaining views and shuts down Servo on this thread.
///
/// Idempotent: calling when Servo was never started or already stopped is a no-op.
pub fn stop() {
    let gone = ENGINE.with(|e| e.try_borrow_mut().ok().and_then(|mut e| e.take()));
    if let Some(mut engine) = gone {
        engine.views.clear();
        drop(engine);
    }
}

pub fn spin() {
    let Some((servo, host, queue)) = with(|e| (e.servo.clone(), e.host, e.queue.clone())) else { return };
    servo.spin_event_loop();
    let events: Vec<Event> = std::mem::take(&mut *queue.borrow_mut());
    for ev in events {
        unsafe { (host.event)(host.ctx, ev.view, ev.kind, ev.value, ev.text.as_ptr(), ev.text.len()) }
    }
}

fn scale(s: f32) -> euclid::Scale<f32, servo::DeviceIndependentPixel, servo::DevicePixel> {
    euclid::Scale::new(if s.is_finite() && s > 0.0 { s } else { 1.0 })
}

pub fn view_new(width: u32, height: u32, s: f32) -> u64 {
    with(|e| {
        let size = PhysicalSize { width: width.max(1), height: height.max(1) };
        let Ok(context) = SoftwareRenderingContext::new(size) else { return 0 };
        let context = Rc::new(context);
        if context.make_current().is_err() {
            return 0;
        }
        let id = e.next;
        e.next += 1;
        let page = Rc::new(Page {
            id,
            html: RefCell::new(String::new()),
            serial: Cell::new(0),
            remote: Cell::new(false),
            dirty: Cell::new(false),
            queue: e.queue.clone(),
        });
        e.views.insert(
            id,
            View {
                webview: None,
                scale: s,
                size,
                visible: true,
                focused: false,
                next_remote: false,
                context,
                page,
                frame: Vec::new(),
                frame_size: (0, 0),
            },
        );
        id
    })
    .unwrap_or(0)
}

pub fn view_drop(id: u64) {
    // the WebView goes after the borrow ends: dropping it may run Servo code
    let gone = with(|e| e.views.remove(&id)).flatten();
    drop(gone);
}

pub fn load(id: u64, html: String) -> u64 {
    enum LoadPlan {
        Reuse(WebView, Url),
        Build { context: Rc<SoftwareRenderingContext>, page: Rc<Page>, url: Url, scale: f32, size: PhysicalSize<u32>, visible: bool, focused: bool },
    }
    let Some((servo, plan, serial)) = with(|e| {
        let servo = e.servo.clone();
        let queue = e.queue.clone();
        e.views.get_mut(&id).map(|v| {
            let serial = v.page.serial.get() + 1;
            let need_fresh_webview = v.webview.is_none() || (v.next_remote && !v.page.remote.get());
            if need_fresh_webview {
                // Mint a fresh Page (and WebView below) whenever opening remote content from a
                // blocked state so the old Page's `remote` flag stays `false` permanently and
                // delayed requests from the previous document cannot pass (SL-03/SM-03).
                let page = Rc::new(Page {
                    id,
                    html: RefCell::new(with_ipc(&html)),
                    serial: Cell::new(serial),
                    remote: Cell::new(v.next_remote),
                    dirty: Cell::new(false),
                    queue,
                });
                let url = Url::parse(&page.url()).expect("own url");
                v.page = page.clone();
                let plan = LoadPlan::Build {
                    context: v.context.clone(),
                    page,
                    url,
                    scale: v.scale,
                    size: v.size,
                    visible: v.visible,
                    focused: v.focused,
                };
                (servo, plan, serial)
            } else {
                v.page.serial.set(serial);
                *v.page.html.borrow_mut() = with_ipc(&html);
                let url = Url::parse(&v.page.url()).expect("own url");
                let w = v.webview.clone().expect("checked above");
                (servo, LoadPlan::Reuse(w, url), serial)
            }
        })
    })
    .flatten() else {
        return 0;
    };
    match plan {
        LoadPlan::Reuse(w, url) => w.load(url),
        LoadPlan::Build { context, page, url, scale: s, size, visible, focused } => {
            let built = WebViewBuilder::new(&servo, context).url(url).delegate(page).hidpi_scale_factor(scale(s)).build();
            built.resize(size);
            if !visible {
                built.hide();
            }
            if focused {
                built.set_focused(true);
            }
            // Drop any previous WebView after the `ENGINE` borrow ends.
            let old = view(id, |v| v.webview.replace(built)).flatten();
            drop(old);
        }
    }
    serial
}

/// The view's WebView, once it has shown a page.
fn webview(id: u64) -> Option<WebView> {
    view(id, |v| v.webview.clone()).flatten()
}

pub fn set_remote(id: u64, allow: bool) {
    view(id, |v| {
        v.next_remote = allow;
        // Tighten an active document immediately; opening remote content only takes effect on
        // the next `load()` (which mints a fresh WebView + Page).
        if !allow {
            v.page.remote.set(false);
        }
    });
}

pub fn script(id: u64, js: String, token: u64) {
    let Some((Some(w), page)) = view(id, |v| (v.webview.clone(), v.page.clone())) else { return };
    w.evaluate_javascript(js, move |r| {
        if token != 0 {
            let text = match r {
                Ok(v) => json(&v),
                Err(_) => String::new(),
            };
            page.push(abi::EV_SCRIPT, token as i64, text);
        }
    });
}

/// A script's result as JSON, for the app's serde_json.
fn json(v: &JSValue) -> String {
    fn esc(s: &str) -> String {
        let mut o = String::with_capacity(s.len() + 2);
        o.push('"');
        for c in s.chars() {
            match c {
                '"' => o.push_str("\\\""),
                '\\' => o.push_str("\\\\"),
                c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
                c => o.push(c),
            }
        }
        o.push('"');
        o
    }
    match v {
        JSValue::Undefined | JSValue::Null => "null".into(),
        JSValue::Boolean(b) => b.to_string(),
        JSValue::Number(n) if n.is_finite() => n.to_string(),
        JSValue::Number(_) => "null".into(),
        JSValue::String(s) => esc(s),
        JSValue::Array(a) => format!("[{}]", a.iter().map(json).collect::<Vec<_>>().join(",")),
        JSValue::Object(o) => format!("{{{}}}", o.iter().map(|(k, v)| format!("{}:{}", esc(k), json(v))).collect::<Vec<_>>().join(",")),
        _ => "null".into(),
    }
}

pub fn resize(id: u64, width: u32, height: u32, s: f32) {
    let size = PhysicalSize { width: width.max(1), height: height.max(1) };
    let Some(w) = view(id, |v| {
        v.scale = s;
        v.size = size;
        if v.webview.is_none() {
            v.context.resize(size);
        }
        v.webview.clone()
    })
    .flatten() else { return };
    w.set_hidpi_scale_factor(scale(s));
    w.resize(size);
}

pub fn frame(id: u64, out: &mut abi::Frame) -> bool {
    view(id, |v| {
        if v.webview.is_none() {
            return false;
        }
        if v.page.dirty.replace(false) || v.frame.is_empty() {
            // Make this view's GL context current before reading back: another view may have
            // painted during the same spin and left its own context bound.
            if v.context.make_current().is_err() {
                return false;
            }
            let size = v.context.size();
            let rect = servo::DeviceIntRect::from_size(servo::DeviceIntSize::new(size.width as i32, size.height as i32));
            let Some(img) = v.context.read_to_image(rect) else { return false };
            let (w, h) = img.dimensions();
            let mut px = img.into_raw();
            // RGBA to BGRA, in place
            for p in px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            v.frame = px;
            v.frame_size = (w, h);
        }
        if v.frame.is_empty() {
            return false;
        }
        *out = abi::Frame { pixels: v.frame.as_ptr(), width: v.frame_size.0, height: v.frame_size.1, stride: v.frame_size.0 * 4 };
        true
    })
    .unwrap_or(false)
}

fn modifiers(m: u32) -> Modifiers {
    let mut o = Modifiers::empty();
    if m & abi::MOD_SHIFT != 0 {
        o |= Modifiers::SHIFT;
    }
    if m & abi::MOD_CONTROL != 0 {
        o |= Modifiers::CONTROL;
    }
    if m & abi::MOD_ALT != 0 {
        o |= Modifiers::ALT;
    }
    if m & abi::MOD_META != 0 {
        o |= Modifiers::META;
    }
    o
}

fn send(id: u64, event: InputEvent) {
    if let Some(w) = webview(id) {
        w.notify_input_event(event);
    }
}

pub fn pointer(id: u64, kind: u32, x: f32, y: f32, button: u32, _mods: u32) {
    let point = WebViewPoint::Device(DevicePoint::new(x, y));
    let button = match button {
        abi::BUTTON_MIDDLE => MouseButton::Auxiliary,
        abi::BUTTON_RIGHT => MouseButton::Secondary,
        abi::BUTTON_BACK => MouseButton::Back,
        abi::BUTTON_FORWARD => MouseButton::Forward,
        _ => MouseButton::Primary,
    };
    let event = match kind {
        abi::POINTER_DOWN => InputEvent::MouseButton(MouseButtonEvent::new(MouseButtonAction::Down, button, point)),
        abi::POINTER_UP => InputEvent::MouseButton(MouseButtonEvent::new(MouseButtonAction::Up, button, point)),
        abi::POINTER_LEAVE => InputEvent::MouseLeftViewport(MouseLeftViewportEvent::default()),
        _ => InputEvent::MouseMove(MouseMoveEvent::new(point)),
    };
    send(id, event);
}

pub fn wheel(id: u64, dx: f64, dy: f64, unit: u32, x: f32, y: f32, mods: u32) {
    let mode = match unit {
        abi::WHEEL_LINES => WheelMode::DeltaLine,
        abi::WHEEL_PAGES => WheelMode::DeltaPage,
        _ => WheelMode::DeltaPixel,
    };
    let delta = WheelDelta { x: dx, y: dy, z: 0.0, mode };
    let point = WebViewPoint::Device(DevicePoint::new(x, y));
    send(id, InputEvent::Wheel(WheelEvent::new(delta, point, modifiers(mods))));
}

pub fn key(id: u64, down: bool, key: &str, code: &str, mods: u32, repeat: bool) {
    let state = if down { KeyState::Down } else { KeyState::Up };
    let key = Key::from_str(key).unwrap_or(Key::Character(key.to_owned()));
    let code = Code::from_str(code).unwrap_or(Code::Unidentified);
    let event = KeyboardEvent::new_without_event(state, key, code, Location::Standard, modifiers(mods), repeat, false);
    send(id, InputEvent::Keyboard(event));
}

pub fn focus(id: u64, focused: bool) {
    if let Some(w) = view(id, |v| {
        v.focused = focused;
        v.webview.clone()
    })
    .flatten()
    {
        w.set_focused(focused);
    }
}

pub fn set_visible(id: u64, visible: bool) {
    if let Some(w) = view(id, |v| {
        v.visible = visible;
        v.webview.clone()
    })
    .flatten()
    {
        if visible { w.show() } else { w.hide() }
    }
}

/// A fresh token for `script` results (the host may also choose its own).
pub fn token() -> u64 {
    with(|e| {
        e.tokens += 1;
        e.tokens
    })
    .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gets_ipc_as_its_first_script() {
        let tag = format!("<script>{IPC_SCRIPT}</script>");
        assert_eq!(with_ipc("<!doctype html><html><HEAD><meta charset=utf-8></head>"), format!("<!doctype html><html><HEAD>{tag}<meta charset=utf-8></head>"));
        assert_eq!(with_ipc("<html><head lang=en><title>x</title>"), format!("<html><head lang=en>{tag}<title>x</title>"));
        // <header> is not <head>
        assert_eq!(with_ipc("<!DOCTYPE html><body><header>"), format!("<!DOCTYPE html>{tag}<body><header>"));
        assert_eq!(with_ipc("<p>x"), format!("{tag}<p>x"));
    }
}
