//! One Servo per process, on the thread that started it, and the views mdmail shows with it.
//!
//! All views share a single [`SoftwareRenderingContext`] (and therefore a single WebRender
//! `Painter`, shader cache, texture/glyph cache, worker pool, and ANGLE/D3D11 device). At most
//! one view is shown on that shared context at a time; when multiple views are visible (e.g.
//! conversation cards), `spin` time-slices them round-robin, reading each view's painted frame
//! back into its own BGRA buffer before activating the next view.
//!
//! Servo calls the views' delegates from inside `spin_event_loop`; they only record what
//! happened in a queue, which `spin` hands to the host once Servo has returned. So the host may
//! call back into the engine from its event callback without meeting a borrowed engine.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::str::FromStr;
use std::time::{Duration, Instant};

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

/// Maximum time one active view holds the shared rendering context while other views are queued
/// to run `requestAnimationFrame` or paint.
const PAINT_TIMESLICE: Duration = Duration::from_millis(16);

/// Triggers SpiderMonkey garbage collection via `TestUtils.gc()` (enabled via
/// `dom_testutils_enabled`, which exposes only `gc()`).
const GC_SCRIPT: &str = "if(globalThis.TestUtils)TestUtils.gc()";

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
    active_id: Rc<Cell<u64>>,
    active_painted: Rc<Cell<bool>>,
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
        self.dirty.set(true);
        if self.active_id.get() == self.id {
            webview.paint();
            self.active_painted.set(true);
        }
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        log(format_args!("view {} load {status:?} at {:?}", self.id, webview.url().map(|u| u.to_string())));
        // only the page this view serves now: not the blank page before it, not an older load
        if matches!(status, LoadStatus::Complete) && webview.url().is_some_and(|u| u.as_str() == self.url()) {
            // Release the served HTML buffer now that the document finished loading.
            *self.html.borrow_mut() = String::new();
            self.dirty.set(true);
            if self.serial.get() > 1 {
                webview.evaluate_javascript(GC_SCRIPT, |_| {});
            }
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
    want_size: PhysicalSize<u32>,
    scale: f32,
    visible: bool,
    waiting_frame: bool,
    page: Rc<Page>,
    frame: Vec<u8>,
    frame_size: (u32, u32),
}

struct Engine {
    servo: Servo,
    host: abi::Host,
    queue: Queue,
    /// One shared rendering context for all views: keeps a single WebRender Painter and a single
    /// ANGLE/D3D11 device across the whole process instead of duplicating ~50-100 MiB per view.
    shared_ctx: Option<Rc<SoftwareRenderingContext>>,
    /// The single view currently unhidden (`WebView::show`) on `shared_ctx`.
    active: Option<u64>,
    active_id: Rc<Cell<u64>>,
    active_painted: Rc<Cell<bool>>,
    active_since: Instant,
    /// Visible views waiting for a turn on `shared_ctx`.
    paint_queue: VecDeque<u64>,
    views: HashMap<u64, View>,
    next: u64,
    tokens: u64,
}

impl Engine {
    fn ensure_ctx(&mut self, size: PhysicalSize<u32>) -> Option<Rc<SoftwareRenderingContext>> {
        if let Some(ctx) = &self.shared_ctx {
            return Some(ctx.clone());
        }
        let ctx = Rc::new(SoftwareRenderingContext::new(size).ok()?);
        if ctx.make_current().is_err() {
            return None;
        }
        self.shared_ctx = Some(ctx.clone());
        Some(ctx)
    }

    fn enqueue(&mut self, id: u64) {
        if self.active == Some(id) {
            return;
        }
        if !self.paint_queue.contains(&id) {
            self.paint_queue.push_back(id);
        }
    }

    fn activate(&mut self, id: u64) {
        if self.active == Some(id) {
            if let Some(v) = self.views.get_mut(&id) {
                if let Some(w) = v.webview.as_ref() {
                    if let Some(ctx) = &self.shared_ctx {
                        if ctx.size() != v.want_size {
                            w.resize(v.want_size);
                        }
                    }
                    w.set_hidpi_scale_factor(scale(v.scale));
                    w.show();
                    v.waiting_frame = true;
                }
            }
            self.active_since = Instant::now();
            return;
        }
        if let Some(old_id) = self.active.take() {
            if let Some(old) = self.views.get_mut(&old_id) {
                if let Some(w) = old.webview.as_ref() {
                    w.hide();
                }
                old.waiting_frame = false;
            }
        }
        self.paint_queue.retain(|&q| q != id);
        let Some(v) = self.views.get_mut(&id) else {
            self.active_id.set(0);
            self.active_painted.set(false);
            return;
        };
        let Some(w) = v.webview.as_ref() else {
            self.active_id.set(0);
            self.active_painted.set(false);
            return;
        };
        self.active = Some(id);
        self.active_id.set(id);
        self.active_painted.set(false);
        self.active_since = Instant::now();
        if let Some(ctx) = &self.shared_ctx {
            if ctx.size() != v.want_size {
                w.resize(v.want_size);
            }
        }
        w.set_hidpi_scale_factor(scale(v.scale));
        w.show();
        v.waiting_frame = true;
    }

    fn readback_active(&mut self) -> bool {
        let Some(aid) = self.active else { return false };
        let Some(ctx) = self.shared_ctx.clone() else { return false };
        let Some(v) = self.views.get_mut(&aid) else { return false };
        if !v.visible || v.webview.is_none() {
            return false;
        }
        if ctx.make_current().is_err() {
            return false;
        }
        let ctx_size = ctx.size();
        let rw = v.want_size.width.min(ctx_size.width).max(1);
        let rh = v.want_size.height.min(ctx_size.height).max(1);
        let rect = servo::DeviceIntRect::from_size(servo::DeviceIntSize::new(rw as i32, rh as i32));
        let Some(img) = ctx.read_to_image(rect) else { return false };
        let (w, h) = img.dimensions();
        let mut px = img.into_raw();
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        v.frame = px;
        v.frame_size = (w, h);
        true
    }

    fn pop_next_ready(&mut self) -> Option<u64> {
        while let Some(id) = self.paint_queue.pop_front() {
            if self.active == Some(id) {
                continue;
            }
            if self.views.get(&id).is_some_and(|v| v.visible && v.webview.is_some()) {
                return Some(id);
            }
        }
        None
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
    prefs.layout_threads = 1;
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
    // exposes only TestUtils.gc() so we can collect JS heaps on blank/hide/navigation
    prefs.dom_testutils_enabled = true;

    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ServoBuilder::default().preferences(prefs).event_loop_waker(Box::new(Waker(HostRef(host)))).build()
    }));
    let Ok(servo) = built else { return false };
    servo.set_delegate(Rc::new(GlobalDelegate));
    ENGINE.with(|e| {
        *e.borrow_mut() = Some(Engine {
            servo,
            host,
            queue: Rc::default(),
            shared_ctx: None,
            active: None,
            active_id: Rc::new(Cell::new(0)),
            active_painted: Rc::new(Cell::new(false)),
            active_since: Instant::now(),
            paint_queue: VecDeque::new(),
            views: HashMap::new(),
            next: 1,
            tokens: 0,
        })
    });
    true
}

pub fn spin() {
    let Some((servo, host, queue)) = with(|e| (e.servo.clone(), e.host, e.queue.clone())) else { return };
    servo.spin_event_loop();

    let need_wake = with(|e| {
        // 1. If the active view just painted into the shared context, read back its pixels now
        //    before any other view can take the context.
        let active_just_painted = e.active_painted.replace(false);
        if active_just_painted {
            if let Some(aid) = e.active {
                if e.readback_active() {
                    e.queue.borrow_mut().push(Event { view: aid, kind: abi::EV_FRAME, value: 0, text: String::new() });
                }
                if let Some(v) = e.views.get_mut(&aid) {
                    v.waiting_frame = false;
                    v.page.dirty.set(false);
                }
            }
        }

        // 2. Collect any other visible views whose delegate saw a load or frame update.
        let dirty_others: Vec<u64> = e
            .views
            .iter()
            .filter_map(|(&id, v)| {
                if Some(id) != e.active && v.visible && v.webview.is_some() && v.page.dirty.replace(false) {
                    Some(id)
                } else {
                    None
                }
            })
            .collect();
        for id in dirty_others {
            e.enqueue(id);
        }

        // 3. Rotate the active view on the shared context when another view is queued.
        let active_invalid = match e.active {
            None => true,
            Some(aid) => !e.views.get(&aid).is_some_and(|v| v.visible && v.webview.is_some()),
        };
        if active_invalid {
            if let Some(next) = e.pop_next_ready() {
                e.activate(next);
            } else {
                let fallback = e.views.iter().find_map(|(&id, v)| (v.visible && v.webview.is_some()).then_some(id));
                if let Some(id) = fallback {
                    e.activate(id);
                } else {
                    e.active = None;
                    e.active_id.set(0);
                }
            }
        } else if let Some(aid) = e.active {
            let (waiting, animating) = e
                .views
                .get(&aid)
                .map(|v| (v.waiting_frame, v.webview.as_ref().is_some_and(WebView::animating)))
                .unwrap_or((false, false));
            let slice_expired = e.active_since.elapsed() >= PAINT_TIMESLICE;
            if let Some(next) = (!waiting || slice_expired).then(|| e.pop_next_ready()).flatten() {
                if waiting || animating {
                    e.paint_queue.push_back(aid);
                }
                e.activate(next);
            }
        }

        !e.paint_queue.is_empty()
    })
    .unwrap_or(false);

    let events: Vec<Event> = std::mem::take(&mut *queue.borrow_mut());
    for ev in events {
        unsafe { (host.event)(host.ctx, ev.view, ev.kind, ev.value, ev.text.as_ptr(), ev.text.len()) }
    }
    if need_wake {
        unsafe { (host.wake)(host.ctx) };
    }
}

fn scale(s: f32) -> euclid::Scale<f32, servo::DeviceIndependentPixel, servo::DevicePixel> {
    euclid::Scale::new(if s.is_finite() && s > 0.0 { s } else { 1.0 })
}

pub fn view_new(width: u32, height: u32, s: f32) -> u64 {
    with(|e| {
        let size = PhysicalSize { width: width.max(1), height: height.max(1) };
        if e.ensure_ctx(size).is_none() {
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
            active_id: e.active_id.clone(),
            active_painted: e.active_painted.clone(),
            queue: e.queue.clone(),
        });
        e.views.insert(
            id,
            View {
                webview: None,
                want_size: size,
                scale: s,
                visible: true,
                waiting_frame: false,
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
    let gone = with(|e| {
        e.paint_queue.retain(|&q| q != id);
        let was_active = e.active == Some(id);
        if was_active {
            e.active = None;
            e.active_id.set(0);
            e.active_painted.set(false);
        }
        let gone = e.views.remove(&id);
        if was_active {
            if let Some(next) = e.pop_next_ready() {
                e.activate(next);
            } else if let Some(fallback) = e.views.iter().find_map(|(&vid, v)| (v.visible && v.webview.is_some()).then_some(vid)) {
                e.activate(fallback);
            }
        }
        gone
    })
    .flatten();
    drop(gone);
}

pub fn load(id: u64, html: String) -> u64 {
    let Some((servo, ctx, w, url, serial, page, s, want_size)) = with(|e| {
        let servo = e.servo.clone();
        let ctx = e.shared_ctx.clone()?;
        e.views.get_mut(&id).map(|v| {
            let serial = v.page.serial.get() + 1;
            v.page.serial.set(serial);
            *v.page.html.borrow_mut() = with_ipc(&html);
            let url = Url::parse(&v.page.url()).expect("own url");
            (servo, ctx, v.webview.clone(), url, serial, v.page.clone(), v.scale, v.want_size)
        })
    })
    .flatten() else { return 0 };
    match w {
        Some(w) => {
            w.clear_session_history();
            w.load(url);
            with(|e| {
                if e.active == Some(id) {
                    if let Some(v) = e.views.get_mut(&id) {
                        v.waiting_frame = true;
                    }
                    e.active_since = Instant::now();
                } else if e.views.get(&id).is_some_and(|v| v.visible) {
                    if e.active.is_none() {
                        e.activate(id);
                    } else {
                        e.enqueue(id);
                    }
                }
            });
        }
        None => {
            let no_active = with(|e| e.active.is_none() && e.views.get(&id).is_some_and(|v| v.visible)).unwrap_or(false);
            if no_active && ctx.size() != want_size {
                let _ = ctx.make_current();
                ctx.resize(want_size);
            }
            let built = WebViewBuilder::new(&servo, ctx).url(url).delegate(page).hidpi_scale_factor(scale(s)).build();
            with(|e| {
                let visible = e.views.get(&id).is_some_and(|v| v.visible);
                if let Some(v) = e.views.get_mut(&id) {
                    v.webview = Some(built.clone());
                }
                if e.active.is_none() && visible {
                    e.active = Some(id);
                    e.active_id.set(id);
                    e.active_painted.set(false);
                    e.active_since = Instant::now();
                    if let Some(v) = e.views.get_mut(&id) {
                        v.waiting_frame = true;
                    }
                } else {
                    built.hide();
                    if visible {
                        e.enqueue(id);
                    }
                }
            });
        }
    }
    serial
}

/// The view's WebView, once it has shown a page.
fn webview(id: u64) -> Option<WebView> {
    view(id, |v| v.webview.clone()).flatten()
}

pub fn set_remote(id: u64, allow: bool) {
    view(id, |v| v.page.remote.set(allow));
}

pub fn script(id: u64, js: String, token: u64) {
    let Some((Some(w), page)) = with(|e| {
        let out = e.views.get(&id).map(|v| (v.webview.clone(), v.page.clone()));
        if e.active != Some(id) && e.views.get(&id).is_some_and(|v| v.visible && v.webview.is_some()) {
            e.enqueue(id);
        }
        out
    })
    .flatten() else { return };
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
    let active_w = with(|e| {
        let is_active = e.active == Some(id);
        let Some(v) = e.views.get_mut(&id) else { return None };
        let changed = v.want_size != size || (v.scale - s).abs() > f32::EPSILON;
        v.want_size = size;
        v.scale = s;
        if is_active {
            if changed {
                v.waiting_frame = true;
            }
            v.webview.clone()
        } else {
            if changed && v.visible && v.webview.is_some() {
                e.enqueue(id);
            }
            None
        }
    })
    .flatten();
    if let Some(w) = active_w {
        w.set_hidpi_scale_factor(scale(s));
        w.resize(size);
    }
}

pub fn frame(id: u64, out: &mut abi::Frame) -> bool {
    with(|e| {
        let is_active = e.active == Some(id);
        let empty = e.views.get(&id).is_none_or(|v| v.webview.is_none() || v.frame.is_empty());
        if empty && is_active {
            let _ = e.readback_active();
        }
        let Some(v) = e.views.get(&id) else { return false };
        if v.webview.is_none() || v.frame.is_empty() {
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
    let w = with(|e| {
        if e.active != Some(id) && e.views.get(&id).is_some_and(|v| v.visible && v.webview.is_some()) {
            e.activate(id);
        }
        e.views.get(&id).and_then(|v| v.webview.clone())
    })
    .flatten();
    if let Some(w) = w {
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
    if focused {
        with(|e| {
            if e.active != Some(id) && e.views.get(&id).is_some_and(|v| v.visible && v.webview.is_some()) {
                e.activate(id);
            }
        });
    }
    if let Some(w) = webview(id) {
        w.set_focused(focused);
    }
}

pub fn set_visible(id: u64, visible: bool) {
    let gc_w = with(|e| {
        let Some(v) = e.views.get_mut(&id) else { return None };
        let was = v.visible;
        v.visible = visible;
        if !visible {
            // Drop the BGRA readback buffer while hidden and trigger GC.
            v.frame = Vec::new();
            v.frame_size = (0, 0);
            v.waiting_frame = false;
            let w = v.webview.clone();
            e.paint_queue.retain(|&q| q != id);
            if e.active == Some(id) {
                if let Some(ref wv) = w {
                    wv.hide();
                }
                e.active = None;
                e.active_id.set(0);
                e.active_painted.set(false);
                if let Some(next) = e.pop_next_ready() {
                    e.activate(next);
                } else if let Some(fallback) = e.views.iter().find_map(|(&vid, v)| (v.visible && v.webview.is_some()).then_some(vid)) {
                    e.activate(fallback);
                }
            }
            return was.then_some(w).flatten();
        } else if !was && v.webview.is_some() {
            if e.active.is_none() {
                e.activate(id);
            } else {
                e.enqueue(id);
            }
        }
        None
    })
    .flatten();
    if let Some(w) = gc_w {
        w.evaluate_javascript(GC_SCRIPT, |_| {});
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
