//! WKWebView backend for mdmail's toolkit child slots.
use super::{
    file_tag, frame_navigation_allowed, receive_page, send_from, send_input, FileFailure, Place,
    WebEvent,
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
    send_input(
        keys.tag.get(),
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

pub struct MailWeb {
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
}

impl MailWeb {
    pub fn create(cx: &mut Cx<'_, Msg>) -> Result<Self, String> {
        Self::build(cx, ViewKind::Mail(0))
    }
    pub fn create_card(cx: &mut Cx<'_, Msg>, tag: u32) -> Result<Self, String> {
        Self::build(cx, ViewKind::Mail(tag))
    }
    pub fn create_file(cx: &mut Cx<'_, Msg>, pdf: bool) -> Result<Self, String> {
        Self::build(cx, ViewKind::File { pdf })
    }

    fn build(cx: &mut Cx<'_, Msg>, kind: ViewKind) -> Result<Self, String> {
        if !cx.child_window_capabilities().embedding {
            return Err("This window cannot embed a web view.".into());
        }

        let (tag, is_file, pdf) = match kind {
            ViewKind::Mail(tag) => (tag, false, false),
            ViewKind::File { pdf } => (0, true, pdf),
        };
        let file = is_file.then(|| Arc::new(Mutex::new(None::<FilePage>)));
        let resource_file = file.clone();
        let nav_file = file.clone();
        let popup_file = file.clone();
        let ipc_file = file.clone();
        let current_file = file.clone();
        let keys = Box::new(NativeKeys {
            tag: Rc::new(Cell::new(tag)),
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
                receive_page(tag, body, true, |n| {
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
        })
    }

    pub fn reader_gen(&self) -> u64 {
        0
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

    pub fn show_file(
        &mut self,
        generation: u64,
        html: Option<&str>,
        pdf: Option<Vec<u8>>,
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
            if js.starts_with("window.__bb.show(") {
                self.pending.retain(|p| !p.starts_with("window.__bb.show("));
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
    pub fn show(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.document(html, script, bg, super::Under::Ground)
    }
    pub fn reshow(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.document(html, script, bg, super::Under::Keep)
    }
    /// Loads a message page with `under` under it until it is laid out (see [`super::Under`]).
    pub fn show_under(&mut self, html: &str, script: bool, bg: &str, under: super::Under) -> u64 {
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
        self.run(format!("window.__bb.show(...{args}){}", under.suffix()));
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

    /// Whether the page is a composition layer (Windows only).
    pub fn layered(&self) -> bool { false }

    pub fn seq(&self) -> u64 {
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
        let (n, tag) = (self.previews, self.keys.tag.get());
        let done: Snapshot = Box::new(move |result| send_from(tag, WebEvent::Preview(n, result)));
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

    pub fn forget(self, cx: &mut Cx<'_, Msg>) {
        cx.unregister_child(self.child);
    }
}

impl Drop for MailWeb {
    fn drop(&mut self) {
        // SAFETY: remove the monitor on the same thread before dropping its key state.
        unsafe {
            mdmail_wk_unmonitor(self.monitor);
        }
    }
}
