//! macOS HTML views: WKWebView inside AppKit child slots (default) and opt-in Servo AppKit
//! composition layers (`servo-reader`, `mac_servo.rs`).
use super::is_show_script;
use super::{
    file_tag, frame_navigation_allowed, next_reader_gen, receive_page_for, send_from,
    send_from_for, send_input_for, FileFailure, Place, WebEvent,
};
use crate::ui::{post, Msg};
use mdshared_ui::child_window::{Id, Visibility};
use mdshared_ui::gfx::Rect;
use mdshared_ui::host::Cx;
use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use wry::http::{Request, Response};
use wry::{
    NewWindowResponse, PageLoadEvent, WebView, WebViewBuilder, WebViewBuilderExtDarwin,
    WebViewBuilderExtMacos, WebViewExtMacOS,
};

const SCHEME: &str = "mdmail-preview";
const SHELL: &str = "mdmail-preview://local/shell.html";
const EMPTY: &str = "mdmail-preview://local/empty.html";

enum ViewKind {
    Mail(u32),
    File { pdf: bool },
}

struct FilePage {
    generation: u64,
    url: String,
    pdf: Option<Vec<u8>>,
}

type FileResource = Arc<Mutex<Option<FilePage>>>;
type ResponseBody = Cow<'static, [u8]>;

fn resource(
    req: Request<Vec<u8>>,
    file: Option<&FileResource>,
    shell: &[u8],
) -> Response<ResponseBody> {
    let url = req.uri().to_string();
    let response = |mime: &'static str, bytes: ResponseBody| {
        Response::builder()
            .header("Content-Type", mime)
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff")
            .body(bytes)
            .expect("static response headers")
    };
    if req.method() == wry::http::Method::GET {
        if file.is_none() && url == SHELL {
            return response("text/html; charset=utf-8", shell.to_vec().into());
        }
        if let Some(file) = file {
            if url == EMPTY {
                return response(
                    "text/html; charset=utf-8",
                    Cow::Borrowed(b"<!doctype html>"),
                );
            }
            if let Some(page) = file.lock().unwrap().as_ref().filter(|page| page.url == url) {
                return match &page.pdf {
                    Some(pdf) => response("application/pdf", pdf.clone().into()),
                    None => response("text/html; charset=utf-8", shell.to_vec().into()),
                };
            }
        }
    }
    Response::builder()
        .status(404)
        .body(Cow::Borrowed(&[][..]))
        .expect("static status")
}

struct NativeKeys {
    tag: Rc<Cell<u32>>,
    reader_gen: u64,
    show: Rc<Cell<(u64, u64)>>,
    file: bool,
    file_undo: Rc<Cell<bool>>,
}

type Snapshot = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

extern "C" {
    fn mdmail_wk_monitor(view: *const c_void, context: *const c_void, file: bool) -> *mut c_void;
    fn mdmail_wk_unmonitor(monitor: *mut c_void);
    fn mdmail_wk_snapshot(view: *const c_void, context: *mut c_void);
}

#[no_mangle]
extern "C" fn mdmail_wk_key(context: *const c_void, vk: u32, flags: u8, repeat: bool) -> bool {
    // The AppKit monitor holds this pointer until it is removed on the UI thread.
    let keys = unsafe { &*context.cast::<NativeKeys>() };
    if keys.file && keys.tag.get() == 0 {
        return false;
    }
    let ctrl = flags & 1 != 0;
    let shift = flags & 2 != 0;
    let alt = flags & 4 != 0;
    let key = if keys.file {
        super::file_accel_key(vk, ctrl, shift, alt, keys.file_undo.get())
    } else {
        super::accel_key(vk, ctrl, shift, alt)
    };
    let Some((name, mods)) = key else {
        return false;
    };
    send_input_for(
        keys.tag.get(),
        keys.reader_gen,
        keys.show.get().1,
        WebEvent::Key { name, mods, repeat },
    );
    true
}

#[no_mangle]
extern "C" fn mdmail_wk_snapshot_done(context: *mut c_void, data: *const u8, length: usize) {
    // WebKit calls back once, on the main thread. NSData owns the bytes until we return.
    let done = unsafe { Box::from_raw(context.cast::<Snapshot>()) };
    let result = if data.is_null() || length == 0 || length > 32 * 1024 * 1024 {
        Err("WKWebView could not capture the preview.".into())
    } else {
        Ok(unsafe { std::slice::from_raw_parts(data, length) }.to_vec())
    };
    done(result);
}

struct WebKitView {
    view: WebView,
    child: Id,
    file: Option<FileResource>,
    failed: Rc<Cell<bool>>,
    file_loaded: Rc<Cell<bool>>,
    keys: Box<NativeKeys>,
    monitor: *mut c_void,
    ready: bool,
    links_off: bool,
    link_check: bool,
    pending: Vec<String>,
    seq: u64,
    previews: u64,
    reader_gen: u64,
}

impl WebKitView {
    fn build(cx: &mut Cx<'_, Msg>, kind: ViewKind) -> Result<Self, String> {
        if !cx.child_window_capabilities().embedding {
            return Err("This window cannot embed a web view.".into());
        }

        let (tag, is_file, pdf) = match kind {
            ViewKind::Mail(tag) => (tag, false, false),
            ViewKind::File { pdf } => (0, true, pdf),
        };
        let reader_gen = if tag == 0 && !is_file { next_reader_gen() } else { 0 };
        let file = is_file.then(|| Arc::new(Mutex::new(None::<FilePage>)));
        let resource_file = file.clone();
        let nav_file = file.clone();
        let popup_file = file.clone();
        let ipc_file = file.clone();
        let current_file = file.clone();
        let keys = Box::new(NativeKeys {
            tag: Rc::new(Cell::new(tag)),
            reader_gen,
            show: Rc::new(Cell::new((0, 0))),
            file: is_file,
            file_undo: Rc::new(Cell::new(false)),
        });
        let show = keys.show.clone();
        let failed = Rc::new(Cell::new(false));
        let failure = failed.clone();
        let file_loaded = Rc::new(Cell::new(false));
        let loaded = file_loaded.clone();
        let shell = crate::mailview::shell_html();
        // A mail view draws no background of its own (wry turns WKWebView's drawsBackground off
        // when given a colour): until the shell has drawn, the reader colour the window paints
        // under the slot shows, never white (R4), and it follows a theme change by itself. The
        // file view is transparent the same way: the stage colour the window paints for the kind
        // of file shows until the document draws (R5), never WebKit's white over a dark stage.
        let initial_bg = if is_file { super::file_stage_bg(pdf).to_string() } else { crate::mailview::reader_bg() };
        let builder = WebViewBuilder::new().with_background_color(super::rgba_of(&initial_bg));
        let builder = builder
            // Cocoa has no private path option for WKWebsiteDataStore. Use one
            // nonpersistent store per view. Dropping a view drops its website data.
            .with_incognito(true)
            .with_visible(false)
            .with_focused(false)
            .with_devtools(false)
            .with_allow_link_preview(false)
            .with_download_started_handler(|_, _| false)
            .with_drag_drop_handler(|_| true)
            .with_custom_protocol(SCHEME.into(), move |_, req| {
                resource(req, resource_file.as_ref(), shell.as_bytes())
            })
            .with_url(if is_file { EMPTY } else { SHELL })
            .with_navigation_handler(move |url: String| {
                if frame_navigation_allowed(&url) {
                    return true;
                }
                match &nav_file {
                    None => url == SHELL,
                    Some(file) => {
                        let file = file.lock().unwrap();
                        if url == EMPTY || file.as_ref().is_some_and(|page| page.url == url) {
                            return true;
                        }
                        // a link clicked in a PDF opens through the app, as a document's does
                        // (the window drops the same link come again, `files_web_event`)
                        if let Some(page) = file.as_ref().filter(|page| page.pdf.is_some()) {
                            send_from(file_tag(page.generation), WebEvent::Link(url));
                        }
                        false
                    }
                }
            })
            .with_new_window_req_handler(move |url, _| {
                // never a window of ours; a PDF's link opens through the app as its
                // navigation does (the window drops the same link come twice)
                let file = popup_file.as_ref().map(|f| f.lock().unwrap());
                if let Some(page) = file.as_ref().and_then(|f| f.as_ref()).filter(|page| page.pdf.is_some()) {
                    send_from(file_tag(page.generation), WebEvent::Link(url));
                }
                NewWindowResponse::Deny
            });
        let builder = if pdf {
            use objc2_web_kit::{WKWebViewConfiguration, WKWebsiteDataStore};
            let main =
                objc2::MainThreadMarker::new().ok_or("WKWebView must open on the main thread.")?;
            // SAFETY: the main thread owns the new, unattached configuration. Pass an
            // explicit private store because wry preserves caller-supplied configurations.
            let config = unsafe {
                let config = WKWebViewConfiguration::new(main);
                config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(main));
                let preferences = config.defaultWebpagePreferences();
                preferences.setAllowsContentJavaScript(false);
                config.setDefaultWebpagePreferences(Some(&preferences));
                config
            };
            builder.with_webview_configuration(config)
        } else {
            builder.with_ipc_handler(move |req| {
                let uri = req.uri().to_string();
                let tag = match &ipc_file {
                    None if uri == SHELL => tag,
                    Some(file) => {
                        let file = file.lock().unwrap();
                        let Some(page) = file
                            .as_ref()
                            .filter(|page| page.pdf.is_none() && page.url == uri)
                        else {
                            return;
                        };
                        file_tag(page.generation)
                    }
                    None => return,
                };
                let body = req.body();
                if let Some((source, _)) = body.strip_prefix("link:").or_else(|| body.strip_prefix("riskylink:")).and_then(super::page_input) {
                    if source == 0 || source != show.get().1 {
                        return;
                    }
                }
                receive_page_for(tag, reader_gen, body, true, |n| {
                    if n == show.get().0 {
                        show.set((n, n));
                    }
                });
            })
        };
        let view = builder
            .with_on_page_load_handler(move |event, url| {
                if !matches!(event, PageLoadEvent::Finished) {
                    return;
                }
                let Some(file) = &current_file else { return };
                if file
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|page| page.url == url)
                {
                    loaded.set(true);
                    post::hop(|_, cx| cx.request_redraw_all());
                }
            })
            .with_on_web_content_process_terminate_handler(move || {
                failure.set(true);
                post::hop(|_, cx| cx.request_redraw_all());
            })
            .build_as_child(cx.window())
            .map_err(|e| e.to_string())?;
        let native = view.webview();
        let child = cx
            .register_appkit_child(&native)
            .map_err(|e| format!("{e:?}"))?;
        // SAFETY: this view and its boxed key state remain alive until the main-thread
        // monitor is removed in Drop. The toolkit only borrows the NSView.
        let monitor = unsafe {
            mdmail_wk_monitor(
                std::ptr::from_ref(&*native).cast(),
                std::ptr::from_ref(&*keys).cast(),
                is_file,
            )
        };
        Ok(Self {
            view,
            child,
            file,
            failed,
            file_loaded,
            keys,
            monitor,
            ready: false,
            links_off: false,
            link_check: false,
            pending: Vec::new(),
            seq: 0,
            previews: 0,
            reader_gen,
        })
    }

    pub fn reader_gen(&self) -> u64 {
        self.reader_gen
    }
    pub fn set_file_undo(&self, enabled: bool) {
        self.keys.file_undo.set(enabled);
    }
    pub fn file_visible(&self) -> bool {
        !self.view.webview().isHidden()
    }
    pub fn file_loaded(&self) -> bool {
        self.file_loaded.get()
    }
    pub fn process_failed(&self) -> bool {
        self.failed.get()
    }
    pub fn file_clear_ready(&self) -> bool {
        !self.failed.get()
    }
    pub fn file_failure(&self) -> Option<FileFailure> {
        self.failed.get().then_some(FileFailure::Process)
    }
    pub fn expire_file_clear(&self, _now: Instant) -> bool {
        false
    }
    pub fn clear_file(&mut self, _deadline: Instant) -> bool {
        false
    }

    /// `_remote` is not needed here: the document's CSP decides what it may load.
    pub fn show_file(
        &mut self,
        generation: u64,
        html: Option<&str>,
        pdf: Option<Vec<u8>>,
        _remote: bool,
    ) -> Result<(), String> {
        let file = self
            .file
            .as_ref()
            .ok_or("This web view is not a file preview.")?;
        if html.is_none() && pdf.is_none() {
            return Err("There is no PDF data.".into());
        }
        let suffix = if html.is_some() { "html" } else { "pdf" };
        let url = format!("mdmail-preview://local/preview-{generation}.{suffix}");
        *file.lock().unwrap() = Some(FilePage {
            generation,
            url: url.clone(),
            pdf,
        });
        self.keys.tag.set(file_tag(generation));
        self.file_loaded.set(false);
        self.ready = false;
        self.pending.clear();
        self.view.load_url(&url).map_err(|e| e.to_string())?;
        if let Some(html) = html {
            self.show(html, false, crate::mailview::FILE_BG);
        }
        Ok(())
    }

    fn run(&mut self, js: String) {
        if self.ready {
            let _ = self.view.evaluate_script(&js);
        } else {
            if is_show_script(&js) {
                self.pending.retain(|p| !is_show_script(p));
            }
            self.pending.push(js);
        }
    }

    pub fn shell_loaded(&mut self) {
        self.ready = true;
        for js in std::mem::take(&mut self.pending) {
            self.script(&js);
        }
    }

    pub fn conv(&mut self, on: bool) {
        self.run(format!("window.__bb.conv({on})"));
    }
    pub fn set_links_off(&mut self, on: bool) {
        self.links_off = on;
    }
    pub fn links_off(&self) -> bool {
        self.links_off
    }

    pub fn monitor_link_check(&mut self, on: bool) {
        if self.link_check != on {
            self.link_check = on;
            self.run(format!("window.__bb.linkCheck({on})"));
        }
    }

    pub fn at(&mut self, y: f32, keep_anchor: bool) {
        self.run(format!("window.__bb.at({},{})", y.max(0.0).round(), if keep_anchor { 1 } else { 0 }));
    }
    fn show(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.document(html, script, bg, super::Under::Ground)
    }
    /// Loads a message page with `under` under it until it is laid out (see [`super::Under`]).
    fn show_under(&mut self, html: &str, script: bool, bg: &str, under: super::Under) -> u64 {
        self.document(html, script, bg, under)
    }

    fn next_show(&mut self) {
        self.seq += 1;
        self.keys.show.set((self.seq, 0));
        if self.keys.tag.get() == 0 {
            super::shown(self.seq);
        }
    }

    fn document(&mut self, html: &str, script: bool, bg: &str, under: super::Under) -> u64 {
        self.next_show();
        let args = serde_json::json!([
            self.seq,
            html,
            bg,
            crate::mailview::mail_sandbox(script),
            crate::search_ui::body_terms()
        ]);
        self.run(format!("{}window.__bb.show(...{args}){}", under.prefix(self.seq, bg), under.suffix()));
        self.seq
    }

    pub fn reveal(&mut self, n: u64, fade: bool) {
        if n == self.seq {
            self.script(&format!("window.__bb.reveal({n},{fade})"));
        }
    }

    /// Nothing to do: a mail view is transparent until its page draws (`build`).
    pub fn set_background(&self, _bg: &str) {}

    pub fn blank(&mut self, bg: &str) {
        self.next_show();
        self.run(format!("window.__bb.blank({})", serde_json::json!(bg)));
    }

    pub fn scroll(&self, key: &str) {
        self.script(&format!("window.__bb.scroll({})", serde_json::json!(key)));
    }

    fn seq(&self) -> u64 {
        self.seq
    }

    pub fn script(&self, js: &str) {
        if self.ready {
            let _ = self.view.evaluate_script(js);
        }
    }

    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: Place) {
        let vis = match place {
            Place::Shown => Visibility::Shown,
            Place::Parked if cx.child_window_capabilities().parking => Visibility::Parked,
            Place::Parked | Place::Hidden => Visibility::Hidden,
        };
        let _ = cx.place_child(self.child, slot, vis);
    }

    pub fn keep_order_this_frame(&self, _cx: &mut Cx<'_, Msg>) {}
    pub fn capture(&self, _cx: &Cx<'_, Msg>) -> Option<(u32, u32, Vec<u8>)> {
        None
    }
    pub fn prime(&self, _still: &(u32, u32, Vec<u8>)) {}
    pub fn prime_show(&self, _slot: Rect, _scale: f32, _bmp: &mdshared_text::Bitmap) {}

    pub fn preview(&mut self) -> Result<u64, String> {
        if self.file.is_some() && !self.file_loaded.get() {
            return Err("The file is still loading.".into());
        }
        self.previews += 1;
        let (n, tag, reader_gen) = (self.previews, self.keys.tag.get(), self.reader_gen);
        let done: Snapshot = Box::new(move |result| send_from_for(tag, reader_gen, WebEvent::Preview(n, result)));
        let handle = self.view.webview();
        // SAFETY: this live view is called on its UI thread. The callback takes
        // ownership exactly once, even when WebKit cannot render the snapshot.
        unsafe {
            mdmail_wk_snapshot(
                std::ptr::from_ref(&*handle).cast(),
                Box::into_raw(Box::new(done)).cast(),
            );
        }
        Ok(n)
    }

    /// Whether the keyboard is in the page: not followed on this system yet, so a popup over
    /// the page leaves the keyboard where it is (`window/page_keys.rs` acts on Windows).
    pub fn has_keyboard(&self) -> bool { false }

    pub fn focus(&self, into: bool) {
        let _ = if into {
            self.view.focus()
        } else {
            self.view.focus_parent()
        };
    }

    fn forget(self, cx: &mut Cx<'_, Msg>) {
        cx.unregister_child(self.child);
    }
}

impl Drop for WebKitView {
    fn drop(&mut self) {
        // SAFETY: remove the monitor on the same thread before dropping its key state.
        unsafe {
            mdmail_wk_unmonitor(self.monitor);
        }
    }
}

enum Engine {
    WebKit(Box<WebKitView>),
    #[cfg(feature = "servo-reader")]
    Servo(Box<super::mac_servo::ServoPage>),
}

pub struct MailWeb {
    engine: Engine,
}

impl MailWeb {
    pub fn create(cx: &mut Cx<'_, Msg>) -> Result<Self, String> {
        Self::build(cx, ViewKind::Mail(0))
    }
    pub fn create_card(cx: &mut Cx<'_, Msg>, tag: u32) -> Result<Self, String> {
        Self::build(cx, ViewKind::Mail(tag.max(1)))
    }
    pub fn create_file(cx: &mut Cx<'_, Msg>, pdf: bool) -> Result<Self, String> {
        Self::build(cx, ViewKind::File { pdf })
    }

    fn build(cx: &mut Cx<'_, Msg>, kind: ViewKind) -> Result<Self, String> {
        #[cfg(feature = "servo-reader")]
        if let ViewKind::Mail(tag) = kind {
            if super::servo::wanted() && !super::servo::at_capacity() {
                if super::servo::is_ready() {
                    match super::mac_servo::ServoPage::create(cx, tag) {
                        Ok(page) => return Ok(Self { engine: Engine::Servo(Box::new(page)) }),
                        Err(super::servo::StartError::Starting) => {}
                        Err(super::servo::StartError::Failed(e)) => {
                            eprintln!("mdmail: the Servo page could not be made ({e}); WKWebView shows it");
                        }
                    }
                } else {
                    super::servo::warm_up();
                }
            }
        }
        Ok(Self { engine: Engine::WebKit(Box::new(WebKitView::build(cx, kind)?)) })
    }

    pub fn set_file_undo(&self, enabled: bool) {
        match &self.engine {
            Engine::WebKit(w) => w.set_file_undo(enabled),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = enabled; }
        }
    }

    pub fn file_visible(&self) -> bool {
        match &self.engine {
            Engine::WebKit(w) => w.file_visible(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn file_loaded(&self) -> bool {
        match &self.engine {
            Engine::WebKit(w) => w.file_loaded(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn process_failed(&self) -> bool {
        match &self.engine {
            Engine::WebKit(w) => w.process_failed(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn file_clear_ready(&self) -> bool {
        match &self.engine {
            Engine::WebKit(w) => w.file_clear_ready(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn file_failure(&self) -> Option<FileFailure> {
        match &self.engine {
            Engine::WebKit(w) => w.file_failure(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => None,
        }
    }

    pub fn expire_file_clear(&self, now: Instant) -> bool {
        match &self.engine {
            Engine::WebKit(w) => w.expire_file_clear(now),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = now; false }
        }
    }

    pub fn clear_file(&mut self, deadline: Instant) -> bool {
        match &mut self.engine {
            Engine::WebKit(w) => w.clear_file(deadline),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = deadline; false }
        }
    }

    pub fn show_file(&mut self, generation: u64, html: Option<&str>, pdf: Option<Vec<u8>>, remote: bool) -> Result<(), String> {
        match &mut self.engine {
            Engine::WebKit(w) => w.show_file(generation, html, pdf, remote),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = (generation, html, pdf, remote); Err("This web view is not a file preview.".into()) }
        }
    }

    pub fn shell_loaded(&mut self) {
        match &mut self.engine {
            Engine::WebKit(w) => w.shell_loaded(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.shell_loaded(),
        }
    }

    pub fn conv(&mut self, on: bool) {
        match &mut self.engine {
            Engine::WebKit(w) => w.conv(on),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.conv(on),
        }
    }

    pub fn set_links_off(&mut self, on: bool) {
        match &mut self.engine {
            Engine::WebKit(w) => w.set_links_off(on),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.set_links_off(on),
        }
    }

    pub fn links_off(&self) -> bool {
        match &self.engine {
            Engine::WebKit(w) => w.links_off(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.links_off(),
        }
    }

    pub fn monitor_link_check(&mut self, on: bool) {
        match &mut self.engine {
            Engine::WebKit(w) => w.monitor_link_check(on),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.monitor_link_check(on),
        }
    }

    pub fn at(&mut self, y: f32, keep_anchor: bool) {
        match &mut self.engine {
            Engine::WebKit(w) => w.at(y, keep_anchor),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.at(y, keep_anchor),
        }
    }

    pub fn show(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.show_under(html, script, bg, super::Under::Ground)
    }

    pub fn reshow(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.show_under(html, script, bg, super::Under::Keep)
    }

    pub fn show_under(&mut self, html: &str, script: bool, bg: &str, under: super::Under) -> u64 {
        match &mut self.engine {
            Engine::WebKit(w) => w.show_under(html, script, bg, under),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.show_under(html, script, bg, under),
        }
    }

    pub fn reveal(&mut self, n: u64, fade: bool) {
        match &mut self.engine {
            Engine::WebKit(w) => w.reveal(n, fade),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.reveal(n, fade),
        }
    }

    pub fn set_background(&self, bg: &str) {
        match &self.engine {
            Engine::WebKit(w) => w.set_background(bg),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.set_background(bg),
        }
    }

    pub fn blank(&mut self, bg: &str) {
        match &mut self.engine {
            Engine::WebKit(w) => w.blank(bg),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.blank(bg),
        }
    }

    pub fn scroll(&self, key: &str) {
        match &self.engine {
            Engine::WebKit(w) => w.scroll(key),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.scroll(key),
        }
    }

    pub fn reader_gen(&self) -> u64 {
        match &self.engine {
            Engine::WebKit(w) => w.reader_gen(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.reader_gen(),
        }
    }

    pub fn layered(&self) -> bool {
        match &self.engine {
            Engine::WebKit(_) => false,
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => true,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn put(&self, cx: &mut Cx<'_, Msg>, p: &mut mdshared_ui::gfx::Painter, slot: Rect) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.put(cx, p, slot),
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn size_held(&self, p: &mdshared_ui::gfx::Painter, slot: Rect) {
        match &self.engine {
            Engine::Servo(s) => s.size_held(p, slot),
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn ground(&self) -> [u8; 3] {
        match &self.engine {
            Engine::Servo(s) => s.ground(),
            Engine::WebKit(_) => super::rgb_of(&crate::mailview::reader_bg()),
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn page_slot(&self) -> Option<Rect> {
        match &self.engine {
            Engine::Servo(s) => s.page_slot(),
            Engine::WebKit(_) => None,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn page_mouse(&self, kind: super::layer_input::MouseKind, keys: u32, data: u32, at: (f32, f32)) {
        match &self.engine {
            Engine::Servo(s) => s.page_mouse(kind, keys, data, at),
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn page_mouse_away(&self, kind: super::layer_input::MouseKind, keys: u32, data: u32) {
        match &self.engine {
            Engine::Servo(s) => s.page_mouse_away(kind, keys, data),
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn show_page_cursor(&self, cx: &mut Cx<'_, Msg>) {
        match &self.engine {
            Engine::Servo(s) => s.show_page_cursor(cx),
            Engine::WebKit(_) => cx.set_cursor(mdshared_ui::cursor::Cursor::Default),
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn is_servo(&self) -> bool {
        matches!(self.engine, Engine::Servo(_))
    }

    #[cfg(not(feature = "servo-reader"))]
    pub fn is_servo(&self) -> bool { false }

    /// Holds back the page's new frames (Windows Servo only; nothing here yet).
    pub fn freeze(&self, _on: bool) {}

    /// Whether the window holds the page's frames and is told of each (not here yet: no frame
    /// is ever reported, so a page put on screen ahead of its header is never waited on).
    pub fn holds_frames(&self) -> bool { false }

    /// Lets held frames out without showing the last (nothing held here).
    pub fn thaw_dropping(&self) {}

    /// Frames from now on count as the page's (nothing here).
    pub fn mark_frames(&self) {}

    /// Servo's network gate (open or not, as the view stands); None for WebKit.
    pub fn remote_gate(&self) -> Option<bool> {
        #[cfg(feature = "servo-reader")]
        if let Engine::Servo(s) = &self.engine { return Some(s.remote_open()); }
        None
    }

    #[cfg(feature = "servo-reader")]
    pub fn servo_has_keyboard(&self) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.has_keyboard(),
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn servo_key(&self, key: &mdshared_ui::host::KeyPress) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.servo_key(key),
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn servo_text(&self, text: &str) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.servo_text(text),
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn layer_id(&self) -> Option<mdshared_ui::host::LayerId> {
        match &self.engine {
            Engine::Servo(s) => s.layer_id(),
            Engine::WebKit(_) => None,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn reattach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        match &self.engine {
            Engine::Servo(s) => s.reattach(cx),
            Engine::WebKit(_) => Ok(()),
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
        match &self.engine {
            Engine::Servo(s) => s.hold(cx),
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn can_hold(&self) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.can_hold(),
            Engine::WebKit(_) => false,
        }
    }

    pub fn seq(&self) -> u64 {
        match &self.engine {
            Engine::WebKit(w) => w.seq(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.seq(),
        }
    }

    pub fn script(&self, js: &str) {
        match &self.engine {
            Engine::WebKit(w) => w.script(js),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.script(js),
        }
    }

    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: Place) {
        match &self.engine {
            Engine::WebKit(w) => w.place(cx, slot, place),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.place(cx, slot, place),
        }
    }

    pub fn keep_order_this_frame(&self, cx: &mut Cx<'_, Msg>) {
        match &self.engine {
            Engine::WebKit(w) => w.keep_order_this_frame(cx),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = cx; }
        }
    }

    pub fn capture(&self, cx: &Cx<'_, Msg>) -> Option<(u32, u32, Vec<u8>)> {
        match &self.engine {
            Engine::WebKit(w) => w.capture(cx),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = cx; None }
        }
    }

    pub fn prime(&self, still: &(u32, u32, Vec<u8>)) {
        match &self.engine {
            Engine::WebKit(w) => w.prime(still),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = still; }
        }
    }

    pub fn prime_show(&self, slot: Rect, scale: f32, bmp: &mdshared_text::Bitmap) {
        match &self.engine {
            Engine::WebKit(w) => w.prime_show(slot, scale, bmp),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = (slot, scale, bmp); }
        }
    }

    pub fn preview(&mut self) -> Result<u64, String> {
        match &mut self.engine {
            Engine::WebKit(w) => w.preview(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => Err("Servo pages do not use WKWebView snapshots.".into()),
        }
    }

    pub fn has_keyboard(&self) -> bool {
        match &self.engine {
            Engine::WebKit(w) => w.has_keyboard(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.has_keyboard(),
        }
    }

    pub fn focus(&self, into: bool) {
        match &self.engine {
            Engine::WebKit(w) => w.focus(into),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.focus(into),
        }
    }

    pub fn forget(self, cx: &mut Cx<'_, Msg>) {
        match self.engine {
            Engine::WebKit(w) => w.forget(cx),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.forget(cx),
        }
    }
}
