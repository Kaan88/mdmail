//! Linux HTML views: WebKitGTK inside X11 child slots (`linux-web`) and opt-in Servo pixel
//! composition layers (`servo-reader`, `linux_servo.rs`).
#[allow(unused_imports)]
use super::is_show_script;
#[cfg(feature = "linux-web")]
use super::{file_tag, next_reader_gen, receive_page_for, send_from, send_from_for, send_input_for, WebEvent};
use super::{FileFailure, Place, Under};
#[cfg(feature = "linux-web")]
use crate::ui::post;
use crate::ui::Msg;
#[cfg(feature = "linux-web")]
use gtk::prelude::*;
#[cfg(feature = "linux-web")]
use mdshared_ui::child_window::{DeviceBounds, Id, SetBounds, Visibility, X11ChildContainer};
use mdshared_ui::gfx::Rect;
use mdshared_ui::host::Cx;
#[cfg(feature = "linux-web")]
use std::borrow::Cow;
#[cfg(feature = "linux-web")]
use std::cell::Cell;
#[cfg(feature = "linux-web")]
use std::rc::{Rc, Weak};
#[cfg(feature = "linux-web")]
use std::sync::{Arc, Mutex};
use std::time::Instant;
#[cfg(feature = "linux-web")]
use webkit2gtk::{PermissionRequestExt, SettingsExt, WebViewExt};
#[cfg(feature = "linux-web")]
use winit::raw_window_handle::HasWindowHandle;
#[cfg(feature = "linux-web")]
use wry::http::{Method, Request, Response};
#[cfg(feature = "linux-web")]
use wry::{NewWindowResponse, WebView, WebViewBuilder, WebViewExtUnix};

#[cfg(feature = "linux-web")]
mod webkit {
    use super::*;

/// Whether `MDMAIL_WEBKIT_GPU=1` keeps WebKitGTK's own hardware acceleration policy for the
/// reader's, cards' and file previews' views (by default they draw without the GPU). Read once.
fn gpu_wanted() -> bool {
    static WANTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WANTED.get_or_init(|| std::env::var_os("MDMAIL_WEBKIT_GPU").is_some_and(|v| v == "1"))
}

const SCHEME: &str = "mdmail-preview";
const SHELL: &str = "mdmail-preview://local/shell.html";
const EMPTY: &str = "mdmail-preview://local/empty.html";
const PDF_VIEWER: &str = "webkit-pdfjs-viewer://pdfjs/web/viewer.html?file=";

struct FilePage {
    tag: u32,
    url: String,
    pdf: Option<Vec<u8>>,
}

type FileResource = Arc<Mutex<Option<FilePage>>>;
type Body = Cow<'static, [u8]>;

fn resource(req: Request<Vec<u8>>, file: Option<&FileResource>, shell: &[u8]) -> Response<Body> {
    let url = req.uri().to_string();
    let response = |mime, bytes: Body| {
        Response::builder()
            .header("Content-Type", mime)
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff")
            .body(bytes)
            .expect("static preview headers")
    };
    if req.method() == Method::GET {
        match file {
            None if url == SHELL => {
                return response("text/html; charset=utf-8", shell.to_vec().into())
            }
            Some(_) if url == EMPTY => {
                return response(
                    "text/html; charset=utf-8",
                    Cow::Borrowed(b"<!doctype html>"),
                )
            }
            Some(file) => {
                if let Some(page) = file.lock().unwrap().as_ref().filter(|page| page.url == url) {
                    return match &page.pdf {
                        Some(pdf) => response("application/pdf", pdf.clone().into()),
                        None => response("text/html; charset=utf-8", shell.to_vec().into()),
                    };
                }
            }
            None => {}
        }
    }
    Response::builder()
        .status(404)
        .body(Cow::Borrowed(&[][..]))
        .expect("static preview status")
}

struct Viewport(Weak<WebView>);

impl SetBounds for Viewport {
    fn set_device_bounds(&self, bounds: DeviceBounds) -> bool {
        self.0.upgrade().is_some_and(|web| {
            let scale = web.webview().scale_factor().max(1);
            let logical = |px| (px + scale - 1) / scale;
            web.set_bounds(wry::Rect {
                position: wry::dpi::LogicalPosition::new(0, 0).into(),
                size: wry::dpi::LogicalSize::new(logical(bounds.width), logical(bounds.height))
                    .into(),
            })
            .is_ok()
        })
    }
}

#[derive(Default)]
struct Input {
    tag: Cell<u32>,
    requested: Cell<u64>,
    revealed: Cell<u64>,
    file_undo: Cell<bool>,
}

fn accelerator(event: &gtk::gdk::EventKey) -> Option<u32> {
    let key = event.keyval();
    match key {
        gtk::gdk::keys::constants::Escape => Some(0x1b),
        gtk::gdk::keys::constants::Delete => Some(0x2e),
        gtk::gdk::keys::constants::Left => Some(0x25),
        gtk::gdk::keys::constants::Right => Some(0x27),
        _ if (gtk::gdk::keys::constants::F1..=gtk::gdk::keys::constants::F12).contains(&key) => {
            Some(0x70 + *key - *gtk::gdk::keys::constants::F1)
        }
        _ => key
            .to_unicode()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| u32::from(c.to_ascii_uppercase())),
    }
}

pub(super) struct WebKitView {
    // Keep wry alive until after unregistering. Drop it before destroying the outer X window.
    view: Rc<WebView>,
    container: Rc<X11ChildContainer>,
    child: Id,
    file: Option<FileResource>,
    input: Rc<Input>,
    failed: Rc<Cell<bool>>,
    visible: Cell<bool>,
    ready: bool,
    links_off: bool,
    link_check: bool,
    pending: Vec<String>,
    previews: u64,
    reader_gen: u64,
}

impl WebKitView {
    pub(super) fn build(cx: &mut Cx<'_, Msg>, tag: u32, file_kind: Option<bool>) -> Result<Self, String> {
        let reader_gen = if tag == 0 && file_kind.is_none() { next_reader_gen() } else { 0 };
        if !cx.child_window_capabilities().embedding {
            return Err("This window cannot embed WebKitGTK.".into());
        }
        let container = Rc::new(
            cx.create_x11_child_container()
                .map_err(|e| format!("{e:?}"))?,
        );
        let handle = container
            .window_handle()
            .map_err(|e| e.to_string())?
            .as_raw();
        let pdf = file_kind == Some(true);
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
        let nonce: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
        let shell = crate::mailview::gtk_shell_html(&nonce);
        let file: Option<FileResource> = file_kind.map(|_| Arc::new(Mutex::new(None)));
        let resources = file.clone();
        let navigation = file.clone();
        let popup = file.clone();
        let input = Rc::new(Input {
            tag: Cell::new(tag),
            ..Input::default()
        });
        // until the page has drawn, WebKitGTK shows this (white otherwise: R4, R5)
        let initial_bg = if let Some(pdf) = file_kind { super::super::file_stage_bg(pdf).to_string() } else { crate::mailview::reader_bg() };
        let builder = WebViewBuilder::new()
            .with_incognito(true)
            .with_visible(false)
            .with_focused(false)
            .with_devtools(false)
            .with_background_color(super::super::rgba_of(&initial_bg))
            .with_autoplay(false)
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(move |url, _| {
                // never a window of ours; a PDF's link opens through the app as its
                // navigation does (the window drops the same link come twice)
                let file = popup.as_ref().map(|f| f.lock().unwrap());
                if let Some(page) = file.as_ref().and_then(|f| f.as_ref()).filter(|p| p.pdf.is_some()) {
                    send_from(page.tag, WebEvent::Link(url));
                }
                NewWindowResponse::Deny
            })
            .with_custom_protocol(SCHEME.into(), move |_, req| {
                resource(req, resources.as_ref(), shell.as_bytes())
            })
            .with_navigation_handler(move |url| {
                if super::super::frame_navigation_allowed(&url) {
                    return true;
                }
                // WebKitGTK may implement PDF rendering with its built-in PDF.js.
                // Admit only its bundled viewer with an empty source parameter.
                if pdf && url == PDF_VIEWER {
                    return true;
                }
                match &navigation {
                    None => url == SHELL,
                    Some(file) => {
                        let file = file.lock().unwrap();
                        if url == EMPTY || file.as_ref().is_some_and(|p| p.url == url) {
                            return true;
                        }
                        // a link clicked in a PDF opens through the app, as a document's does
                        // (the window drops the same link come again, `files_web_event`)
                        if let Some(page) = file.as_ref().filter(|p| p.pdf.is_some()) {
                            send_from(page.tag, WebEvent::Link(url));
                        }
                        false
                    }
                }
            });
        let builder = if pdf {
            // A PDF has no application message bridge.
            builder
        } else {
            let ipc = file.clone();
            let input = input.clone();
            builder.with_ipc_handler(move |request| {
                let Some(message) = request.body().strip_prefix(&nonce) else {
                    return;
                };
                if message.len() > 1024 * 1024 {
                    return;
                }
                let uri = request.uri().to_string();
                let tag = match &ipc {
                    None if uri == SHELL => tag,
                    Some(file) => {
                        let file = file.lock().unwrap();
                        let Some(page) = file.as_ref().filter(|p| p.url == uri) else {
                            return;
                        };
                        page.tag
                    }
                    None => return,
                };
                if let Some((show, _)) = message.strip_prefix("link:").or_else(|| message.strip_prefix("riskylink:")).and_then(super::super::page_input) {
                    if show == 0 || show != input.revealed.get() {
                        return;
                    }
                }
                receive_page_for(tag, reader_gen, message, true, |show| {
                    if show == input.requested.get() {
                        input.revealed.set(show);
                    }
                });
            })
        };
        let view = Rc::new(
            builder
                .build_as_child(&*container)
                .map_err(|e| e.to_string())?,
        );
        let widget = view.webview();
        let settings =
            WebViewExt::settings(&widget).ok_or("WebKitGTK settings are unavailable.")?;
        settings.set_enable_dns_prefetching(false);
        settings.set_enable_hyperlink_auditing(false);
        // no GPU path (L1: its buffers can fail, a black page) unless MDMAIL_WEBKIT_GPU=1 asks for it
        if !gpu_wanted() {
            settings.set_hardware_acceleration_policy(webkit2gtk::HardwareAccelerationPolicy::Never);
        }
        if pdf && !widget.can_show_mime_type("application/pdf") {
            return Err("This WebKitGTK installation cannot display PDF files inline.".into());
        }
        widget.connect_context_menu(|_, _, _, _| true);
        widget.connect_permission_request(|_, request| {
            request.deny();
            true
        });

        let failed = Rc::new(Cell::new(false));
        let process = failed.clone();
        widget.connect_web_process_terminated(move |_, _| {
            process.set(true);
            post::hop(|_, cx| cx.request_redraw_all());
        });
        let failed_load = failed.clone();
        let load = file.clone();
        widget.connect_load_failed(move |_, _, uri, _| {
            if uri == SHELL
                || load
                    .as_ref()
                    .is_some_and(|file| file.lock().unwrap().as_ref().is_some_and(|p| p.url == uri))
            {
                failed_load.set(true);
                post::hop(|_, cx| cx.request_redraw_all());
            }
            true
        });

        let owner = Rc::downgrade(&container);
        widget.connect_button_press_event(move |view, event| {
            if let Some((container, target)) = owner
                .upgrade()
                .zip(view.toplevel().and_then(|top| top.window()))
            {
                container.focus_gtk_window(&target, event.time());
            }
            gtk::glib::Propagation::Proceed
        });
        let keys = input.clone();
        widget.connect_key_press_event(move |_, event| {
            use gtk::gdk::ModifierType;
            let state = event.state();
            let control = state.contains(ModifierType::CONTROL_MASK);
            let shift = state.contains(ModifierType::SHIFT_MASK);
            let alt = state.contains(ModifierType::MOD1_MASK);
            let key = accelerator(event).and_then(|key| {
                if file_kind.is_some() {
                    super::super::file_accel_key(key, control, shift, alt, keys.file_undo.get())
                } else {
                    super::super::accel_key(key, control, shift, alt)
                }
            });
            if let Some((name, mods)) = key {
                send_input_for(
                    keys.tag.get(),
                    reader_gen,
                    keys.revealed.get(),
                    WebEvent::Key {
                        name,
                        mods,
                        repeat: false,
                    },
                );
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });

        let child = cx
            .register_x11_child(handle, Some(Rc::new(Viewport(Rc::downgrade(&view)))))
            .map_err(|e| format!("{e:?}"))?;
        if let Err(error) = view
            .set_visible(true)
            .and_then(|()| view.load_url(if file.is_some() { EMPTY } else { SHELL }))
        {
            cx.unregister_child(child);
            return Err(error.to_string());
        }
        Ok(Self {
            view,
            container,
            child,
            file,
            input,
            failed,
            visible: Cell::new(false),
            ready: false,
            links_off: false,
            link_check: false,
            pending: Vec::new(),
            previews: 0,
            reader_gen,
        })
    }

    pub fn reader_gen(&self) -> u64 {
        self.reader_gen
    }

    pub fn process_failed(&self) -> bool {
        self.failed.get()
    }
    pub fn set_file_undo(&self, enabled: bool) {
        self.input.file_undo.set(enabled);
    }
    pub fn file_visible(&self) -> bool {
        self.visible.get()
    }
    pub fn file_loaded(&self) -> bool {
        let widget = self.view.webview();
        !widget.is_loading()
            && self.file.as_ref().is_some_and(|file| {
                file.lock().unwrap().as_ref().is_some_and(|page| {
                    widget.uri().as_deref() == Some(&*page.url)
                        && (page.pdf.is_some() || self.input.revealed.get() > 0)
                })
            })
    }
    pub fn file_clear_ready(&self) -> bool {
        !self.process_failed()
    }
    pub fn file_failure(&self) -> Option<FileFailure> {
        self.process_failed().then_some(FileFailure::Process)
    }
    pub fn expire_file_clear(&self, _: Instant) -> bool {
        false
    }
    pub fn clear_file(&mut self, _: Instant) -> bool {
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
        let tag = file_tag(generation);
        let extension = if pdf.is_some() { "pdf" } else { "html" };
        let url = format!("mdmail-preview://local/preview-{generation}.{extension}");
        *file.lock().unwrap() = Some(FilePage {
            tag,
            url: url.clone(),
            pdf,
        });
        self.input.tag.set(tag);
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
            self.script(&js);
        } else {
            if is_show_script(&js) {
                self.pending.retain(|p| !is_show_script(p));
            }
            self.pending.push(js);
        }
    }

    pub fn shell_loaded(&mut self) {
        self.ready = true;
        for script in std::mem::take(&mut self.pending) {
            self.script(&script);
        }
    }

    pub fn conv(&mut self, on: bool) {
        self.run(format!("window.__bb.conv({on})"));
    }
    pub fn at(&mut self, y: f32, keep_anchor: bool) {
        self.run(format!("window.__bb.at({},{})", y.max(0.0).round(), if keep_anchor { 1 } else { 0 }));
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

    fn next_show(&mut self) -> u64 {
        let seq = self.seq() + 1;
        self.input.requested.set(seq);
        self.input.revealed.set(0);
        if self.input.tag.get() == 0 {
            super::super::shown(seq);
        }
        seq
    }

    fn document(&mut self, html: &str, script: bool, bg: &str, under: Under) -> u64 {
        let seq = self.next_show();
        let args = serde_json::json!([
            seq,
            html,
            bg,
            crate::mailview::mail_sandbox(script),
            crate::search_ui::body_terms()
        ]);
        self.run(format!("{}window.__bb.show(...{args}){}", under.prefix(seq, bg), under.suffix()));
        seq
    }

    pub fn show(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.document(html, script, bg, Under::Ground)
    }
    pub fn show_under(&mut self, html: &str, script: bool, bg: &str, under: Under) -> u64 {
        self.document(html, script, bg, under)
    }
    pub fn reveal(&mut self, seq: u64, fade: bool) {
        if seq == self.seq() {
            self.script(&format!("window.__bb.reveal({seq},{fade})"));
        }
    }
    /// What the view shows before its page has drawn (a theme change: the new page colour).
    pub fn set_background(&self, bg: &str) {
        let _ = self.view.set_background_color(super::super::rgba_of(bg));
    }
    pub fn blank(&mut self, bg: &str) {
        self.next_show();
        self.run(format!("window.__bb.blank({})", serde_json::json!(bg)));
    }
    pub fn scroll(&self, key: &str) {
        self.script(&format!("window.__bb.scroll({})", serde_json::json!(key)));
    }

    pub fn seq(&self) -> u64 {
        self.input.requested.get()
    }
    pub fn script(&self, script: &str) {
        if self.ready {
            let _ = self.view.evaluate_script(script);
        }
    }

    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: Place) {
        let visibility = match place {
            Place::Shown => Visibility::Shown,
            Place::Parked if cx.child_window_capabilities().parking => Visibility::Parked,
            Place::Parked | Place::Hidden => Visibility::Hidden,
        };
        let placed = cx.place_child(self.child, slot, visibility).is_ok();
        self.visible.set(placed && place == Place::Shown);
    }

    pub fn keep_order_this_frame(&self, _: &mut Cx<'_, Msg>) {}
    pub fn capture(&self, _: &Cx<'_, Msg>) -> Option<(u32, u32, Vec<u8>)> {
        None
    }
    pub fn prime(&self, _: &(u32, u32, Vec<u8>)) {}
    pub fn prime_show(&self, _: Rect, _: f32, _: &mdshared_text::Bitmap) {}

    pub fn preview(&mut self) -> Result<u64, String> {
        let widget = self.view.webview();
        let w = widget.allocated_width();
        let h = widget.allocated_height();
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 8_000_000 {
            return Err("The WebKitGTK preview has no capturable viewport.".into());
        }
        self.previews += 1;
        let (request, tag, reader_gen) = (self.previews, self.input.tag.get(), self.reader_gen);
        widget.snapshot(
            webkit2gtk::SnapshotRegion::Visible,
            webkit2gtk::SnapshotOptions::NONE,
            gtk::gio::Cancellable::NONE,
            move |result| {
                let result = result.map_err(|e| e.to_string()).and_then(|surface| {
                    let image = gtk::gdk::pixbuf_get_from_surface(&surface, 0, 0, w, h)
                        .ok_or("WebKitGTK returned an empty picture.")?;
                    image.save_to_bufferv("png", &[]).map_err(|e| e.to_string())
                });
                send_from_for(tag, reader_gen, WebEvent::Preview(request, result));
            },
        );
        Ok(request)
    }

    /// Whether the keyboard is in the page: not followed on this system yet, so a popup over
    /// the page leaves the keyboard where it is (`window/page_keys.rs` acts on Windows).
    pub fn has_keyboard(&self) -> bool { false }

    pub fn focus(&self, into: bool) {
        // The toolkit returns focus to winit when it hides or parks the child.
        if into && self.visible.get() {
            let widget = self.view.webview();
            widget.grab_focus();
            if let Some(target) = widget.toplevel().and_then(|top| top.window()) {
                self.container.focus_gtk_window(&target, 0); // X11 CurrentTime
            }
        }
    }

    pub fn forget(self, cx: &mut Cx<'_, Msg>) {
        cx.unregister_child(self.child);
    }
}
}

enum Engine {
    #[cfg(feature = "linux-web")]
    WebKit(Box<webkit::WebKitView>),
    #[cfg(feature = "servo-reader")]
    Servo(Box<super::linux_servo::ServoPage>),
}

pub struct MailWeb {
    engine: Engine,
}

impl MailWeb {
    pub fn create(cx: &mut Cx<'_, Msg>) -> Result<Self, String> {
        Self::build(cx, 0, None)
    }
    pub fn create_card(cx: &mut Cx<'_, Msg>, tag: u32) -> Result<Self, String> {
        Self::build(cx, tag.max(1), None)
    }
    pub fn create_file(cx: &mut Cx<'_, Msg>, pdf: bool) -> Result<Self, String> {
        Self::build(cx, 0, Some(pdf))
    }

    fn build(cx: &mut Cx<'_, Msg>, tag: u32, file_kind: Option<bool>) -> Result<Self, String> {
        #[cfg(feature = "servo-reader")]
        if file_kind.is_none() && super::servo::wanted() && !super::servo::at_capacity() {
            if super::servo::is_ready() {
                match super::linux_servo::ServoPage::create(cx, tag) {
                    Ok(page) => return Ok(Self { engine: Engine::Servo(Box::new(page)) }),
                    Err(super::servo::StartError::Starting) => {}
                    Err(super::servo::StartError::Failed(e)) => {
                        eprintln!("mdmail: the Servo page could not be made ({e}); falling back to the system engine");
                        #[cfg(not(feature = "linux-web"))]
                        return Err(e);
                    }
                }
            } else {
                super::servo::warm_up();
            }
        }
        #[cfg(feature = "linux-web")]
        {
            Ok(Self { engine: Engine::WebKit(Box::new(webkit::WebKitView::build(cx, tag, file_kind)?)) })
        }
        #[cfg(not(feature = "linux-web"))]
        {
            let _ = (cx, tag, file_kind);
            Err("no HTML view on this system".into())
        }
    }

    pub fn process_failed(&self) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.process_failed(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn set_file_undo(&self, enabled: bool) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.set_file_undo(enabled),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = enabled; }
        }
    }

    pub fn file_visible(&self) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.file_visible(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn file_loaded(&self) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.file_loaded(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn file_clear_ready(&self) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.file_clear_ready(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => false,
        }
    }

    pub fn file_failure(&self) -> Option<FileFailure> {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.file_failure(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => None,
        }
    }

    pub fn expire_file_clear(&self, now: Instant) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.expire_file_clear(now),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = now; false }
        }
    }

    pub fn clear_file(&mut self, deadline: Instant) -> bool {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.clear_file(deadline),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = deadline; false }
        }
    }

    pub fn show_file(&mut self, generation: u64, html: Option<&str>, pdf: Option<Vec<u8>>, remote: bool) -> Result<(), String> {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.show_file(generation, html, pdf, remote),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = (generation, html, pdf, remote); Err("This web view is not a file preview.".into()) }
        }
    }

    pub fn shell_loaded(&mut self) {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.shell_loaded(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.shell_loaded(),
        }
    }

    pub fn conv(&mut self, on: bool) {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.conv(on),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.conv(on),
        }
    }

    pub fn at(&mut self, y: f32, keep_anchor: bool) {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.at(y, keep_anchor),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.at(y, keep_anchor),
        }
    }

    pub fn set_links_off(&mut self, on: bool) {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.set_links_off(on),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.set_links_off(on),
        }
    }

    pub fn links_off(&self) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.links_off(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.links_off(),
        }
    }

    pub fn monitor_link_check(&mut self, on: bool) {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.monitor_link_check(on),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.monitor_link_check(on),
        }
    }

    pub fn show(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.show_under(html, script, bg, Under::Ground)
    }

    pub fn reshow(&mut self, html: &str, script: bool, bg: &str) -> u64 {
        self.show_under(html, script, bg, Under::Keep)
    }

    pub fn show_under(&mut self, html: &str, script: bool, bg: &str, under: Under) -> u64 {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.show_under(html, script, bg, under),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.show_under(html, script, bg, under),
        }
    }

    pub fn reveal(&mut self, seq: u64, fade: bool) {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.reveal(seq, fade),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.reveal(seq, fade),
        }
    }

    pub fn set_background(&self, bg: &str) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.set_background(bg),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.set_background(bg),
        }
    }

    pub fn blank(&mut self, bg: &str) {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.blank(bg),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.blank(bg),
        }
    }

    pub fn scroll(&self, key: &str) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.scroll(key),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.scroll(key),
        }
    }

    pub fn reader_gen(&self) -> u64 {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.reader_gen(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.reader_gen(),
        }
    }

    pub fn layered(&self) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => false,
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => true,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn put(&self, cx: &mut Cx<'_, Msg>, p: &mut mdshared_ui::gfx::Painter, slot: Rect) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.put(cx, p, slot),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn size_held(&self, p: &mdshared_ui::gfx::Painter, slot: Rect) {
        match &self.engine {
            Engine::Servo(s) => s.size_held(p, slot),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn ground(&self) -> [u8; 3] {
        match &self.engine {
            Engine::Servo(s) => s.ground(),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => super::rgb_of(&crate::mailview::reader_bg()),
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn page_slot(&self) -> Option<Rect> {
        match &self.engine {
            Engine::Servo(s) => s.page_slot(),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => None,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn page_mouse(&self, kind: super::layer_input::MouseKind, keys: u32, data: u32, at: (f32, f32)) {
        match &self.engine {
            Engine::Servo(s) => s.page_mouse(kind, keys, data, at),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn page_mouse_away(&self, kind: super::layer_input::MouseKind, keys: u32, data: u32) {
        match &self.engine {
            Engine::Servo(s) => s.page_mouse_away(kind, keys, data),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn show_page_cursor(&self, cx: &mut Cx<'_, Msg>) {
        match &self.engine {
            Engine::Servo(s) => s.show_page_cursor(cx),
            #[cfg(feature = "linux-web")]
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
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn servo_key(&self, key: &mdshared_ui::host::KeyPress) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.servo_key(key),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn servo_text(&self, text: &str) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.servo_text(text),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => false,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn layer_id(&self) -> Option<mdshared_ui::host::LayerId> {
        match &self.engine {
            Engine::Servo(s) => s.layer_id(),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => None,
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn reattach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        match &self.engine {
            Engine::Servo(s) => s.reattach(cx),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => Ok(()),
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
        match &self.engine {
            Engine::Servo(s) => s.hold(cx),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => {}
        }
    }

    #[cfg(feature = "servo-reader")]
    pub fn can_hold(&self) -> bool {
        match &self.engine {
            Engine::Servo(s) => s.can_hold(),
            #[cfg(feature = "linux-web")]
            Engine::WebKit(_) => false,
        }
    }

    pub fn seq(&self) -> u64 {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.seq(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.seq(),
        }
    }

    pub fn script(&self, script: &str) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.script(script),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.script(script),
        }
    }

    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: Place) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.place(cx, slot, place),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.place(cx, slot, place),
        }
    }

    pub fn keep_order_this_frame(&self, cx: &mut Cx<'_, Msg>) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.keep_order_this_frame(cx),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = cx; }
        }
    }

    pub fn capture(&self, cx: &Cx<'_, Msg>) -> Option<(u32, u32, Vec<u8>)> {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.capture(cx),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = cx; None }
        }
    }

    pub fn prime(&self, still: &(u32, u32, Vec<u8>)) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.prime(still),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = still; }
        }
    }

    pub fn prime_show(&self, slot: Rect, scale: f32, bmp: &mdshared_text::Bitmap) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.prime_show(slot, scale, bmp),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => { let _ = (slot, scale, bmp); }
        }
    }

    pub fn preview(&mut self) -> Result<u64, String> {
        match &mut self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.preview(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(_) => Err("Servo pages do not use WebKitGTK snapshots.".into()),
        }
    }

    pub fn has_keyboard(&self) -> bool {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.has_keyboard(),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.has_keyboard(),
        }
    }

    pub fn focus(&self, into: bool) {
        match &self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.focus(into),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.focus(into),
        }
    }

    pub fn forget(self, cx: &mut Cx<'_, Msg>) {
        match self.engine {
            #[cfg(feature = "linux-web")]
            Engine::WebKit(w) => w.forget(cx),
            #[cfg(feature = "servo-reader")]
            Engine::Servo(s) => s.forget(cx),
        }
    }
}
