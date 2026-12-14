//! WebKitGTK views inside X11 slots owned by the toolkit host.
use super::{file_tag, receive_page, send_from, send_input, FileFailure, Place, WebEvent};
use crate::ui::{post, Msg};
use gtk::prelude::*;
use mdshared_ui::child_window::{DeviceBounds, Id, SetBounds, Visibility, X11ChildContainer};
use mdshared_ui::gfx::Rect;
use mdshared_ui::host::Cx;
use std::borrow::Cow;
use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use webkit2gtk::{PermissionRequestExt, SettingsExt, WebViewExt};
use winit::raw_window_handle::HasWindowHandle;
use wry::http::{Method, Request, Response};
use wry::{NewWindowResponse, WebView, WebViewBuilder, WebViewExtUnix};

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

pub struct MailWeb {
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
}

impl MailWeb {
    pub fn create(cx: &mut Cx<'_, Msg>) -> Result<Self, String> {
        Self::build(cx, 0, None)
    }
    pub fn create_card(cx: &mut Cx<'_, Msg>, tag: u32) -> Result<Self, String> {
        Self::build(cx, tag, None)
    }
    pub fn create_file(cx: &mut Cx<'_, Msg>, pdf: bool) -> Result<Self, String> {
        Self::build(cx, 0, Some(pdf))
    }

    fn build(cx: &mut Cx<'_, Msg>, tag: u32, file_kind: Option<bool>) -> Result<Self, String> {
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
        let initial_bg = if let Some(pdf) = file_kind { super::file_stage_bg(pdf).to_string() } else { crate::mailview::reader_bg() };
        let builder = WebViewBuilder::new()
            .with_incognito(true)
            .with_visible(false)
            .with_focused(false)
            .with_devtools(false)
            .with_background_color(super::rgba_of(&initial_bg))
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
                if super::frame_navigation_allowed(&url) {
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
                if let Some((show, _)) = message.strip_prefix("link:").or_else(|| message.strip_prefix("riskylink:")).and_then(super::page_input) {
                    if show == 0 || show != input.revealed.get() {
                        return;
                    }
                }
                receive_page(tag, message, true, |show| {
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
                    super::file_accel_key(key, control, shift, alt, keys.file_undo.get())
                } else {
                    super::accel_key(key, control, shift, alt)
                }
            });
            if let Some((name, mods)) = key {
                send_input(
                    keys.tag.get(),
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
        })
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
            if js.starts_with("window.__bb.show(") {
                self.pending.retain(|p| !p.starts_with("window.__bb.show("));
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
            super::shown(seq);
        }
        seq
    }

    fn document(&mut self, html: &str, script: bool, bg: &str, under: super::Under) -> u64 {
        let seq = self.next_show();
        let args = serde_json::json!([
            seq,
            html,
            bg,
            crate::mailview::mail_sandbox(script),
            crate::search_ui::body_terms()
        ]);
        self.run(format!("window.__bb.show(...{args}){}", under.suffix()));
        seq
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
    pub fn reveal(&mut self, seq: u64, fade: bool) {
        if seq == self.seq() {
            self.script(&format!("window.__bb.reveal({seq},{fade})"));
        }
    }
    /// What the view shows before its page has drawn (a theme change: the new page colour).
    pub fn set_background(&self, bg: &str) {
        let _ = self.view.set_background_color(super::rgba_of(bg));
    }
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
        let (request, tag) = (self.previews, self.input.tag.get());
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
                send_from(tag, WebEvent::Preview(request, result));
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
