//! One Servo per process, on the thread that started it, and the views mdmail shows with it.
//!
//! Each live view owns its own [`SoftwareRenderingContext`] (independent WebRender `Painter`,
//! independent size, independent hit-testing). Dropped views return their context (shrunk to 1x1
//! and blanked) to a small pool sized to the live-view cap so ANGLE/D3D11 devices are reused
//! instead of accumulating across open/close cycles.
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

#[cfg(windows)]
#[path = "windows_memory.rs"]
mod windows_memory;

/// The host every page is served from. `.invalid` never resolves, and the engine answers every
/// request for it itself.
pub const HOST: &str = "mdmail.invalid";

/// Hard upper bound on [`SoftwareRenderingContext`] instances ever allocated while the engine
/// runs (1 main reader + up to 7 live conversation cards). Contexts are never destroyed while
/// the engine runs — failed or shared contexts stay quarantined so surfman's
/// ANGLE/WARP device teardown leak cannot accumulate. When all `MAX_CONTEXTS` are in use,
/// `view_new` returns `0` until an existing view drops.
const MAX_CONTEXTS: usize = 8;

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
    serial: u64,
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

/// Tracks per-serial load progress so stale `LoadStatus::Complete` or `Url` notifications from
/// an earlier navigation can never satisfy a newer serial, regardless of notification order.
#[derive(Default)]
struct LoadTracker {
    serial: u64,
    loaded_serial: u64,
    served: bool,
    started: bool,
    completed: bool,
    url_matched: bool,
}

impl LoadTracker {
    fn begin(&mut self, serial: u64) {
        self.serial = serial;
        self.served = false;
        self.started = false;
        self.completed = false;
        self.url_matched = false;
    }

    fn on_resource(&mut self, url_matches: bool) {
        if url_matches && self.serial != 0 {
            self.served = true;
        }
    }

    fn on_url(&mut self, url_matches: bool) -> Option<u64> {
        if url_matches && self.serial != 0 {
            self.url_matched = true;
            return self.try_finish();
        }
        None
    }

    fn on_status(&mut self, status: LoadStatus, url_matches: bool) -> Option<u64> {
        if self.serial == 0 {
            return None;
        }
        if url_matches {
            self.url_matched = true;
        }
        match status {
            // Only count a navigation as started for this serial once its own resource has been
            // served (or its URL already matches), rejecting stale events from an earlier load.
            // Note: on a WebView's initial load (serial 1), Servo starts in `LoadStatus::Started`
            // and only emits `HeadParsed` then `Complete`.
            LoadStatus::Started | LoadStatus::HeadParsed => {
                if self.served || url_matches {
                    self.started = true;
                    self.completed = false;
                }
                None
            }
            LoadStatus::Complete => {
                if self.started {
                    self.completed = true;
                    self.try_finish()
                } else {
                    None
                }
            }
            LoadStatus::Stopped => None,
        }
    }

    fn try_finish(&mut self) -> Option<u64> {
        if self.serial != 0
            && self.loaded_serial != self.serial
            && self.served
            && self.started
            && self.completed
            && self.url_matched
        {
            self.loaded_serial = self.serial;
            Some(self.serial)
        } else {
            None
        }
    }
}

/// What a view's delegate knows: the page it serves and whether remote content may load.
struct Page {
    id: u64,
    html: RefCell<String>,
    serial: u64,
    load: RefCell<LoadTracker>,
    live: Cell<bool>,
    remote: Cell<bool>,
    visible: Cell<bool>,
    /// True once this view has painted at least one frame for its current load. Prevents
    /// reading back stale pixels from a pooled context before the new view paints.
    painted: Cell<bool>,
    queue: Queue,
}

impl Page {
    fn new(id: u64, serial: u64, html: String, remote: bool, queue: Queue) -> Rc<Self> {
        let mut tracker = LoadTracker::default();
        tracker.begin(serial);
        Rc::new(Self {
            id, serial, queue,
            html: RefCell::new(html),
            load: RefCell::new(tracker),
            live: Cell::new(true),
            remote: Cell::new(remote),
            visible: Cell::new(true),
            painted: Cell::new(false),
        })
    }

    fn replacement(&self, pending: &mut Option<Rc<Self>>, html: String, remote: bool) -> u64 {
        let serial = pending.as_ref().map_or(self.serial, |p| p.serial) + 1;
        self.retire();
        *pending = Some(Self::new(self.id, serial, html, remote, self.queue.clone()));
        serial
    }

    fn retire(&self) {
        self.live.set(false);
        self.remote.set(false);
        self.painted.set(false);
        self.queue.borrow_mut().retain(|ev| ev.view != self.id);
    }
    fn url(&self) -> String {
        format!("http://{HOST}/{}/{}", self.id, self.serial)
    }
    fn push(&self, kind: u32, value: i64, text: String) {
        if !self.live.get() { return; }
        self.queue.borrow_mut().push(Event { view: self.id, serial: self.serial, kind, value, text });
    }
    fn emit_loaded(&self, serial: u64) {
        // Release the served HTML buffer now that the document finished loading.
        *self.html.borrow_mut() = String::new();
        self.push(abi::EV_LOADED, serial as i64, String::new());
    }
}

impl WebViewDelegate for Page {
    fn notify_new_frame_ready(&self, webview: WebView) {
        if !self.live.get() || !self.visible.get() {
            return;
        }
        webview.paint();
        self.painted.set(true);
        self.push(abi::EV_FRAME, 0, String::new());
    }

    fn notify_url_changed(&self, _webview: WebView, url: Url) {
        let matches = url.as_str() == self.url();
        let done = self.load.borrow_mut().on_url(matches);
        if let Some(serial) = done {
            self.emit_loaded(serial);
        }
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        let cur_url = webview.url();
        log(format_args!("view {} load {status:?} at {:?}", self.id, cur_url.as_ref().map(|u| u.to_string())));
        let matches = cur_url.as_ref().is_some_and(|u| u.as_str() == self.url());
        let done = self.load.borrow_mut().on_status(status, matches);
        if let Some(serial) = done {
            self.emit_loaded(serial);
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
                self.load.borrow_mut().on_resource(true);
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
    context: Rc<SoftwareRenderingContext>,
    /// Made at the first `load`: Servo drops a `load` on a view that has not shown a page yet.
    webview: Option<WebView>,
    scale: f32,
    size: PhysicalSize<u32>,
    pending: Option<Rc<Page>>,
    focused: bool,
    /// Remote-content permission staged for the next document `load()`. Opening remote content
    /// never mutates an already-live blocked `Page`, so a still-alive document cannot ride on it.
    next_remote: bool,
    page: Rc<Page>,
    /// Last published BGRA frame buffer. Kept valid until the next `frame` call or `view_drop`
    /// (`abi.rs`).
    frame: Vec<u8>,
}

struct Engine {
    /// Dropped before `servo` so every WebView is gone before Servo tears down.
    views: HashMap<u64, View>,
    servo: Servo,
    host: abi::Host,
    queue: Queue,
    /// Idle contexts returned by dropped views (shrunk to 1x1). Never dropped while the engine
    /// runs so ANGLE/WARP devices do not leak; total created is capped at [`MAX_CONTEXTS`].
    free_contexts: Vec<Rc<SoftwareRenderingContext>>,
    quarantined: Vec<Rc<SoftwareRenderingContext>>,
    allocated_contexts: usize,
    next: u64,
    tokens: u64,
}

impl Engine {
    fn take_context(&mut self, size: PhysicalSize<u32>) -> Option<Rc<SoftwareRenderingContext>> {
        loop {
            let ctx = if let Some(ctx) = self.free_contexts.pop() {
                ctx
            } else {
                if self.allocated_contexts >= MAX_CONTEXTS { return None; }
                let ctx = Rc::new(SoftwareRenderingContext::new(size).ok()?);
                self.allocated_contexts += 1;
                ctx
            };
            if Rc::strong_count(&ctx) == 1 && ctx.make_current().is_ok() {
                ctx.resize(size);
                return Some(ctx);
            }
            self.quarantined.push(ctx);
        }
    }

    fn return_context(&mut self, ctx: Rc<SoftwareRenderingContext>) {
        if Rc::strong_count(&ctx) != 1 || ctx.make_current().is_err() {
            self.quarantined.push(ctx);
            return;
        }
        ctx.resize(PhysicalSize { width: 1, height: 1 });
        ctx.present();
        #[cfg(windows)]
        windows_memory::trim_current_device();
        self.free_contexts.push(ctx);
    }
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

/// Rust-only diagnostic for the offscreen lifecycle test. A surviving WebView's
/// painter would still own its context. Count only fully returned, shrunk contexts.
#[doc(hidden)]
pub fn idle_pool_size() -> Option<usize> {
    with(|e| {
        (e.views.is_empty()
            && e.quarantined.is_empty()
            && e.free_contexts.len() == e.allocated_contexts
            && e.free_contexts.iter().all(|ctx| {
                Rc::strong_count(ctx) == 1 && ctx.size() == PhysicalSize::new(1, 1)
            }))
        .then_some(e.allocated_contexts)
    }).flatten()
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
    // nothing a message loads is kept on disk; keep in-memory cache modest
    prefs.network_http_disk_cache = String::new();
    prefs.network_http_cache_size = 100;
    // only the app's own scripts run (a message's are blocked by its policy); the interpreter is
    // enough for them and keeps generated code out of the process
    prefs.js_disable_jit = true;
    prefs.js_asmjs_enabled = false;
    prefs.js_wasm_enabled = false;
    // tighter SpiderMonkey GC thresholds so closed frames and messages reclaim promptly
    prefs.js_mem_gc_empty_chunk_count_min = 0;
    prefs.js_mem_gc_malloc_threshold_base_mb = 8;
    prefs.js_mem_gc_urgent_threshold_mb = 8;
    prefs.js_mem_gc_low_frequency_heap_growth = 125;
    prefs.js_mem_gc_high_frequency_low_limit_mb = 32;
    prefs.js_mem_gc_high_frequency_high_limit_mb = 128;
    // no back-forward cache needed for mail views
    prefs.session_history_max_length = 1;
    // mail documents are small: small thread pools cut per-process threads and allocator arenas
    // Stylo's traversal caches are intentionally leaked once per thread. Keep styling
    // on its shared worker pool so short-lived page threads don't each allocate them.
    // Stylo disables the pool entirely at one thread.
    prefs.layout_threads = 2;
    prefs.thread_pool_workers_max = 2;
    prefs.thread_pool_webrender_workers_max = 1;
    prefs.thread_pool_async_runtime_workers_max = 2;
    prefs.thread_pool_canvas_workers = 0;
    // disable unused web platform subsystems
    prefs.dom_serviceworker_enabled = false;
    prefs.dom_sharedworker_enabled = false;
    prefs.dom_indexeddb_enabled = false;
    prefs.dom_webgpu_enabled = false;
    prefs.dom_gamepad_enabled = false;
    prefs.dom_webxr_enabled = false;
    prefs.dom_webxr_glwindow_enabled = false;
    prefs.dom_webxr_openxr_enabled = false;
    prefs.dom_webxr_hands_enabled = false;
    prefs.dom_offscreen_canvas_enabled = false;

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
            free_contexts: Vec::new(),
            quarantined: Vec::new(),
            allocated_contexts: 0,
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
        // the rendering contexts outlive Servo: its painters still use them while it shuts down
        let contexts: Vec<_> = engine.views.values().map(|v| v.context.clone()).collect();
        engine.views.clear();
        drop(engine);
        drop(contexts);
    }
}

pub fn spin() {
    let Some((servo, host, queue)) = with(|e| (e.servo.clone(), e.host, e.queue.clone())) else { return };
    let pending = with(|e| e.views.iter().filter_map(|(&id, v)| v.pending.is_some().then_some(id)).collect::<Vec<_>>()).unwrap_or_default();
    for id in pending { start_pending(&servo, id); }
    servo.spin_event_loop();
    let events: Vec<Event> = std::mem::take(&mut *queue.borrow_mut());
    for ev in events {
        // A host callback can replace or drop the view while this batch is draining.
        if view(ev.view, |v| v.page.live.get() && v.page.serial == ev.serial) != Some(true) { continue; }
        unsafe { (host.event)(host.ctx, ev.view, ev.kind, ev.value, ev.text.as_ptr(), ev.text.len()) }
    }
}

fn scale(s: f32) -> euclid::Scale<f32, servo::DeviceIndependentPixel, servo::DevicePixel> {
    euclid::Scale::new(if s.is_finite() && s > 0.0 { s } else { 1.0 })
}

pub fn view_new(width: u32, height: u32, s: f32) -> u64 {
    with(|e| {
        let size = PhysicalSize { width: width.max(1), height: height.max(1) };
        let Some(context) = e.take_context(size) else { return 0 };
        let id = e.next;
        e.next += 1;
        let page = Page::new(id, 0, String::new(), false, e.queue.clone());
        e.views.insert(
            id,
            View {
                webview: None,
                scale: s,
                size,
                pending: None,
                focused: false,
                next_remote: false,
                context,
                page,
                frame: Vec::new(),
            },
        );
        id
    })
    .unwrap_or(0)
}

pub fn view_drop(id: u64) {
    // Drop the WebView outside the borrow: dropping it synchronously calls Servo's
    // `Paint::remove_webview` and tears down its Painter before the context returns to the pool.
    let gone = with(|e| e.views.remove(&id)).flatten();
    if let Some(View { context, webview, page, frame, .. }) = gone {
        page.retire();
        drop(webview);
        drop(page);
        drop(frame);
        with(|e| e.return_context(context));
    }
}

pub fn load(id: u64, html: String) -> u64 {
    // Each request owns its HTML, permission and tracker. Coalesce replacements between
    // spins. A fresh WebView can start even when the old navigation never completes.
    view(id, |v| {
        v.page.replacement(&mut v.pending, with_ipc(&html), v.next_remote)
    }).unwrap_or(0)
}

fn start_pending(servo: &Servo, id: u64) {
    let Some((old, context, page, s, size, focused)) = view(id, |v| {
        let page = v.pending.take()?;
        page.visible.set(v.page.visible.get());
        v.page = page.clone();
        Some((v.webview.take(), v.context.clone(), page, v.scale, v.size, v.focused))
    }).flatten() else { return };
    // Tear down the previous Painter before binding this view's pooled context again.
    drop(old);
    let url = Url::parse(&page.url()).expect("own url");
    let built = WebViewBuilder::new(servo, context).url(url).delegate(page.clone()).hidpi_scale_factor(scale(s)).build();
    built.resize(size);
    if !page.visible.get() { built.hide(); }
    if focused { built.set_focused(true); }
    view(id, |v| v.webview = Some(built));
}

/// The view's WebView, once it has shown a page.
fn webview(id: u64) -> Option<WebView> {
    view(id, |v| v.webview.as_ref().filter(|_| v.page.live.get()).cloned()).flatten()
}

pub fn set_remote(id: u64, allow: bool) {
    view(id, |v| {
        v.next_remote = allow;
        // Tighten an active document immediately; opening remote content only takes effect on
        // the next `load()` (which mints a fresh WebView + Page).
        if !allow {
            v.page.remote.set(false);
            if let Some(p) = &v.pending { p.remote.set(false); }
        }
    });
}

pub fn script(id: u64, js: String, token: u64) {
    let Some((Some(w), page)) = view(id, |v| (v.webview.clone(), v.page.clone())) else { return };
    if !page.live.get() { return; }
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
    let Some((ctx, w)) = view(id, |v| {
        v.scale = s;
        v.size = size;
        (v.context.clone(), v.webview.clone())
    }) else { return };
    match w {
        Some(w) => {
            w.set_hidpi_scale_factor(scale(s));
            w.resize(size);
        }
        None => {
            if ctx.make_current().is_ok() {
                ctx.resize(size);
            }
        }
    }
}

pub fn frame(id: u64, out: &mut abi::Frame) -> bool {
    view(id, |v| {
        if !v.page.visible.get() || v.pending.is_some() {
            // Releasing the buffer on a `frame` call honours `abi.rs` ("valid until the next
            // `frame` call or `drop`") while freeing hidden readback memory.
            v.frame = Vec::new();
            return false;
        }
        if v.webview.is_none() || !v.page.painted.get() {
            return false;
        }
        if v.context.make_current().is_err() {
            return false;
        }
        let sz = v.context.size();
        let rect = servo::DeviceIntRect::from_size(servo::DeviceIntSize::new(sz.width as i32, sz.height as i32));
        let Some(img) = v.context.read_to_image(rect) else { return false };
        let (w, h) = img.dimensions();
        let mut px = img.into_raw();
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        v.frame = px;
        *out = abi::Frame { pixels: v.frame.as_ptr(), width: w, height: h, stride: w * 4 };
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
    let w = view(id, |v| {
        v.page.visible.set(visible);
        v.webview.clone()
    })
    .flatten();
    if let Some(w) = w {
        if visible {
            w.show();
        } else {
            w.hide();
        }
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

    #[test]
    fn replacement_between_complete_and_url_or_url_and_complete() {
        for complete_first in [true, false] {
            let queue = Queue::default();
            let active = Page::new(1, 1, "old".into(), false, queue.clone());
            active.load.borrow_mut().on_resource(true);
            active.load.borrow_mut().on_status(LoadStatus::HeadParsed, false);
            let notify = |complete| if complete {
                active.load.borrow_mut().on_status(LoadStatus::Complete, false)
            } else {
                active.load.borrow_mut().on_url(true)
            };
            assert_eq!(notify(complete_first), None);
            let mut pending = None;
            active.replacement(&mut pending, "middle".into(), false);
            assert_eq!(active.replacement(&mut pending, "latest".into(), true), 3);
            active.emit_loaded(notify(!complete_first).unwrap());
            assert!(queue.borrow().is_empty());
            let next = pending.take().unwrap();
            assert_eq!(&*next.html.borrow(), "latest");
            assert!(next.remote.get() && !active.remote.get());
            next.load.borrow_mut().on_resource(true);
            next.load.borrow_mut().on_status(LoadStatus::HeadParsed, true);
            let serial = next.load.borrow_mut().on_status(LoadStatus::Complete, true).unwrap();
            next.emit_loaded(serial);
            assert_eq!(queue.borrow()[0].value, 3);
        }
    }

    #[test]
    fn load_tracker_handles_both_orders_and_rejects_stale_complete() {
        // Order 1: initial load (HeadParsed -> Complete, no explicit Started event from Servo)
        let mut t = LoadTracker::default();
        t.begin(1);
        t.on_resource(true);
        assert_eq!(t.on_status(LoadStatus::HeadParsed, true), None);
        assert_eq!(t.on_status(LoadStatus::Complete, true), Some(1));
        assert_eq!(t.on_status(LoadStatus::Complete, true), None, "at most once per serial");
        assert_eq!(t.on_url(true), None, "duplicate url notification does not re-emit");

        // Order 2: Url changes BEFORE Started (while previous serial was Complete) must NOT emit
        t.begin(2);
        assert_eq!(t.on_url(true), None, "stale Complete cannot satisfy serial 2 before Started");
        assert_eq!(t.on_status(LoadStatus::Complete, true), None, "Complete before Started is ignored");
        t.on_resource(true);
        assert_eq!(t.on_status(LoadStatus::Started, true), None);
        assert_eq!(t.on_status(LoadStatus::Complete, true), Some(2));

        // Order 3: Started -> Complete arrives BEFORE notify_url_changed
        t.begin(3);
        t.on_resource(true);
        assert_eq!(t.on_status(LoadStatus::Started, false), None);
        assert_eq!(t.on_status(LoadStatus::Complete, false), None, "waits for matching url");
        assert_eq!(t.on_url(true), Some(3));
        assert_eq!(t.on_url(true), None, "at most once");

        // Rapid replacement: serial 4 superseded by serial 5 while serial 4 events are still in flight
        t.begin(4);
        t.on_resource(true);
        t.begin(5);
        // Stale events for serial 4 (url_matches = false, resource for 5 not served yet)
        assert_eq!(t.on_status(LoadStatus::Started, false), None);
        assert_eq!(t.on_status(LoadStatus::Complete, false), None);
        assert_eq!(t.on_url(false), None);
        // Now serial 5's own navigation runs
        t.on_resource(true);
        assert_eq!(t.on_status(LoadStatus::Started, false), None);
        assert_eq!(t.on_status(LoadStatus::Complete, true), Some(5));
    }
}
