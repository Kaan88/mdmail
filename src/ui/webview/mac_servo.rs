//! macOS: a message page drawn by Servo (feature `servo-reader`, docs/SERVO-READER-PLAN.md)
//! as an AppKit composition layer (`mdshared_ui::host::LayerTarget::visual`, an `NSView*`).
//!
//! Servo draws offscreen (`engines/servo`, its software rendering context); each frame it says
//! is ready is presented as a `CGImage` on a Core Animation sublayer inside `MdmailServoView`
//! (`macos.m`), attached as a subview of the host's layer target view. The host's front
//! `CALayer` composites menus, tooltips, shadows, scrims and dialogs above it in the same Core
//! Animation transaction.
//!
//! `MdmailServoView` leaves mouse/scroll events on the responder chain (so they reach winit's
//! view and `Shell::page_pointer`) and does not take first responder (so winit keeps keyboard
//! focus and `Shell::servo_keys` drives the page).

use super::is_show_script;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use mdshared_ui::cursor::Cursor;
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use mdshared_ui::host::{Cx, KeyPress, LayerId};

use super::layer_input::{self, MouseKind};
use super::servo::{self, Event, View};
use super::{Place, Under, WebEvent};
use crate::ui::Msg;

/// The script token of a copy: the page's selection comes back with it.
const COPY: u64 = u64::MAX;

/// The size a page lays out at before its first slot (device px).
const FIRST_SIZE: (u32, u32) = (800, 600);

extern "C" {
    fn mdmail_servo_layer_attach(target: *mut c_void) -> *mut c_void;
    fn mdmail_servo_layer_present(
        view: *mut c_void,
        bgra: *const u8,
        width: u32,
        height: u32,
        stride: u32,
        scale: f64,
    );
    fn mdmail_servo_layer_detach(view: *mut c_void);
}

/// What the engine's events reach: the retained `MdmailServoView*`, current scale, and cursor.
struct Screen {
    view: Cell<u64>,
    native: Cell<*mut c_void>,
    scale: Cell<f32>,
    cursor: Cell<Cursor>,
}

impl Screen {
    /// Copies the page's newest frame (premultiplied BGRA) to the AppKit view's Core Animation layer.
    fn present(&self) {
        let ptr = self.native.get();
        if ptr.is_null() {
            return;
        }
        let Some(f) = servo::frame_of(self.view.get()) else {
            return;
        };
        if f.width == 0 || f.height == 0 || f.stride < f.width * 4 {
            return;
        }
        let Some(len) = (f.stride as usize).checked_mul(f.height as usize) else {
            return;
        };
        if f.pixels.len() < len {
            return;
        }
        // SAFETY: main thread; `ptr` is a live `MdmailServoView` retained by `Screen`, and
        // `f.pixels` holds at least `stride * height` premultiplied BGRA bytes.
        unsafe {
            mdmail_servo_layer_present(
                ptr,
                f.pixels.as_ptr(),
                f.width,
                f.height,
                f.stride,
                f64::from(self.scale.get()),
            );
        }
    }

    fn detach(&self) {
        let ptr = self.native.replace(std::ptr::null_mut());
        if !ptr.is_null() {
            // SAFETY: main thread; transfers ownership back to ARC and removes from superview.
            unsafe { mdmail_servo_layer_detach(ptr) };
        }
    }
}

/// One page drawn by Servo, as an AppKit composition layer.
pub struct ServoWeb {
    view: View,
    screen: Rc<Screen>,
    /// Current unguessable IPC token of the loaded shell; rotated on blocked -> allowed reload.
    shell_token: Rc<RefCell<String>>,
    /// Generation of the active shell load (1 for initial load, incremented on each reload).
    shell_gen: Arc<AtomicU64>,
    card: bool,
    /// Generation-specific watchdog that trips if the current shell load fails to post `"shell"`
    /// in time; replaced (cancelling the previous timer) on rotated-token reloads (SM-10).
    shell_watchdog: Rc<RefCell<Option<servo::ShellWatchdog>>>,
    /// Cleared on Drop so queued crash/watchdog callbacks from a retired view are ignored (SL-16).
    alive: Arc<AtomicBool>,
    /// The layer, until the page is let go of (`forget` removes it itself; `Drop` queues it
    /// for `servo::reap`).
    layer: Cell<Option<LayerId>>,
    /// The device px and scale the page lays out at.
    size: Cell<(u32, u32)>,
    scale: Cell<f32>,
    /// The slot as last put: device px of the window (the pointer's origin), and logical px
    /// while it shows.
    dev: Cell<(i32, i32, i32, i32)>,
    slot: Cell<Option<Rect>>,
    visible: Cell<bool>,
    put_now: Cell<bool>,
    refused: Cell<bool>,
    keyboard: Cell<bool>,
    /// Whether the current shell WebView's remote-content gate is open (`false` at start).
    remote_open: Cell<bool>,
}

impl ServoWeb {
    /// Starts the engine (once, off the UI thread), makes the page with the reader's shell and
    /// its AppKit layer. Returns [`servo::StartError::Starting`] without blocking if the engine
    /// is still initializing off-thread so the caller stays on WKWebView until ready.
    pub fn create(
        cx: &mut Cx<'_, Msg>,
        ipc: servo::Ipc,
        navigation: servo::Navigation,
        tag: u32,
        reader_gen: u64,
    ) -> Result<ServoWeb, servo::StartError> {
        let can = cx.layer_capabilities();
        if !can.embedding || !can.system {
            return Err(servo::StartError::Failed(
                "the window's layers take no AppKit view".into(),
            ));
        }
        let token = servo::token().map_err(servo::StartError::Failed)?;
        let shell_token = Rc::new(RefCell::new(token.clone()));
        let scale = cx.scale();
        let screen = Rc::new(Screen {
            view: Cell::new(0),
            native: Cell::new(std::ptr::null_mut()),
            scale: Cell::new(scale),
            cursor: Cell::new(Cursor::Default),
        });
        let heard = screen.clone();
        let ipc_token = shell_token.clone();
        let shell_gen = Arc::new(AtomicU64::new(1));
        let shell_watchdog: Rc<RefCell<Option<servo::ShellWatchdog>>> = Rc::new(RefCell::new(None));
        let alive = Arc::new(AtomicBool::new(true));
        let watchdog_cb = shell_watchdog.clone();
        let alive_ev = alive.clone();
        let view = View::new(FIRST_SIZE.0, FIRST_SIZE.1, scale, move |ev| match ev {
            Event::Message(m) => {
                let tok = ipc_token.borrow().clone();
                if let Some(b) = servo::shell_post(m, &tok) {
                    if b == "shell" {
                        if let Some(w) = watchdog_cb.borrow().as_ref() {
                            w.mark_ready();
                        }
                        servo::mark_running();
                    }
                    ipc("", b);
                }
            }
            Event::Capacity => {
                if let Some(w) = watchdog_cb.borrow().as_ref() {
                    w.mark_ready();
                }
                crate::ui::post::hop(move |sh, cx| sh.servo_capacity(cx, tag, reader_gen));
            }
            Event::Frame => heard.present(),
            Event::Cursor(n) => {
                let c = servo::cursor(n);
                if heard.cursor.replace(c) != c {
                    crate::ui::post::hop(|sh, cx| sh.page_cursor_changed(cx));
                }
            }
            Event::Script(COPY, v) => {
                if let Some(text) = serde_json::from_str::<String>(v)
                    .ok()
                    .filter(|t| !t.is_empty())
                {
                    crate::ui::body_menu::copy_text(&text);
                }
            }
            Event::Navigate(url) => {
                let _ = navigation(url.to_string());
            }
            Event::Loaded(_) | Event::Script(..) | Event::Console(_) => {}
            Event::Crashed(why) => {
                if !alive_ev.load(Ordering::Acquire) {
                    return;
                }
                eprintln!("mdmail: the Servo page stopped: {why}");
                if servo::stopped(why) {
                    crate::ui::post::hop(|sh, cx| sh.servo_check(cx));
                }
            }
        })?;
        screen.view.set(view.id());
        arm_shell_watchdog(&shell_watchdog, 1, &shell_gen, &alive);
        view.set_remote(false);
        view.load(&crate::mailview::servo_shell_html(&token, tag != 0));
        let layer = cx
            .create_layer()
            .map_err(|e| servo::StartError::Failed(format!("layer: {e}")))?;
        let web = ServoWeb {
            view,
            screen,
            shell_token,
            shell_gen,
            card: tag != 0,
            shell_watchdog,
            alive,
            layer: Cell::new(Some(layer)),
            size: Cell::new(FIRST_SIZE),
            scale: Cell::new(scale),
            dev: Cell::new((0, 0, 0, 0)),
            slot: Cell::new(None),
            visible: Cell::new(true),
            put_now: Cell::new(false),
            refused: Cell::new(false),
            keyboard: Cell::new(false),
            remote_open: Cell::new(false),
        };
        if let Err(e) = web.attach(cx) {
            web.layer.take();
            cx.remove_layer(layer);
            return Err(servo::StartError::Failed(e));
        }
        servo::layer_made();
        Ok(web)
    }

    fn layer_id(&self) -> Option<LayerId> {
        self.layer.get()
    }

    fn attach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        let layer = self.layer_id().ok_or("the page has no layer")?;
        let target = cx
            .layer_target(layer)
            .map_err(|e| format!("layer target: {e}"))?;
        if target.visual.is_null() {
            return Err("layer target: no AppKit view".into());
        }
        // SAFETY: main thread; `target.visual` is the host's live inner `NSView*` for this layer.
        let native = unsafe { mdmail_servo_layer_attach(target.visual) };
        if native.is_null() {
            return Err("could not attach Servo view to AppKit layer".into());
        }
        self.screen.detach();
        self.screen.native.set(native);
        self.screen.present();
        cx.commit_layers().map_err(|e| format!("commit: {e}"))
    }

    pub fn reattach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        self.screen.detach();
        self.attach(cx)
    }

    pub fn eval(&self, js: &str) {
        self.view.script(js, 0);
    }
    /// Whether the view's network gate is open (its document may fetch remote content).
    pub fn remote_open(&self) -> bool { self.remote_open.get() }


    /// Prepares the remote-content gate for the next show (`SM-03`).
    ///
    /// Tightening closes the current document's gate immediately in place. Opening
    /// (`false -> true`) rotates the shell token and reloads the shell into a fresh Servo
    /// `WebView` + `Page` so any still-alive blocked iframe can never ride on the newly opened
    /// gate. Returns `true` when the shell was reloaded and the caller must re-queue pending
    /// scripts until `"shell"` arrives again.
    pub fn prepare_remote(&self, allow: bool) -> bool {
        match servo::remote_transition(self.remote_open.get(), allow) {
            servo::RemoteTransition::Keep => false,
            servo::RemoteTransition::Tighten => {
                self.remote_open.set(false);
                self.view.set_remote(false);
                false
            }
            servo::RemoteTransition::ReloadFreshWebView => {
                let Ok(new_token) = servo::token() else {
                    return false;
                };
                let next_gen = self
                    .shell_gen
                    .fetch_add(1, Ordering::AcqRel)
                    .saturating_add(1);
                *self.shell_token.borrow_mut() = new_token.clone();
                arm_shell_watchdog(&self.shell_watchdog, next_gen, &self.shell_gen, &self.alive);
                self.remote_open.set(true);
                self.view.set_remote(true);
                // Discard the previous document's layer contents before the new shell paints.
                let ptr = self.screen.native.get();
                if !ptr.is_null() {
                    // SAFETY: the main thread owns the retained view and the call copies the pixel.
                    unsafe { mdmail_servo_layer_present(ptr, [0; 4].as_ptr(), 1, 1, 4, self.screen.scale.get() as f64) };
                }
                self.view.load(&crate::mailview::servo_shell_html(&new_token, self.card));
                true
            }
        }
    }

    fn size_to(&self, d: (i32, i32, i32, i32), scale: f32) {
        let (w, h) = ((d.2 - d.0).max(1) as u32, (d.3 - d.1).max(1) as u32);
        if self.size.get() == (w, h) && (self.scale.get() - scale).abs() <= f32::EPSILON {
            return;
        }
        self.size.set((w, h));
        self.scale.set(scale);
        self.screen.scale.set(scale);
        self.view.resize(w, h, scale);
    }

    fn set_visible(&self, on: bool) {
        if self.visible.replace(on) != on {
            self.view.set_visible(on);
        }
    }

    pub fn put(&self, cx: &mut Cx<'_, Msg>, p: &mut Painter, slot: Rect, ground: Rgb) -> bool {
        let Some(layer) = self.layer_id() else {
            return false;
        };
        if cx.place_layer(p, layer, slot, ground).is_err() {
            self.put_now.set(false);
            self.refused.set(true);
            self.slot.set(None);
            return false;
        }
        self.put_now.set(true);
        self.slot.set(Some(slot));
        let d = p.dev_rect(slot);
        self.dev.set(d);
        self.size_to(d, cx.scale());
        self.set_visible(true);
        true
    }

    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: Place) {
        let Some(layer) = self.layer_id() else { return };
        match place {
            Place::Shown => {
                if !self.put_now.get() && !self.refused.get() {
                    let _ = cx.hide_layer(layer);
                    self.slot.set(None);
                    cx.request_redraw(slot);
                }
            }
            Place::Parked => {
                let _ = cx.hide_layer(layer);
                self.slot.set(None);
                let s = cx.scale();
                let (w, h) = ((slot.w * s).round() as i32, (slot.h * s).round() as i32);
                if w > 0 && h > 0 {
                    self.size_to((0, 0, w, h), s);
                }
                self.set_visible(true);
            }
            Place::Hidden => {
                let _ = cx.hide_layer(layer);
                self.slot.set(None);
                self.set_visible(false);
            }
        }
        self.put_now.set(false);
        self.refused.set(false);
    }

    pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
        if let Some(layer) = self.layer_id() {
            let _ = cx.hide_layer(layer);
        }
        self.slot.set(None);
        self.set_visible(true);
        self.put_now.set(false);
        self.refused.set(false);
    }

    pub fn size_held(&self, p: &Painter, slot: Rect) {
        let d = p.dev_rect(slot);
        self.size_to(d, self.scale.get());
    }

    pub fn can_hold(&self) -> bool {
        let d = self.dev.get();
        d.2 > d.0 && d.3 > d.1
    }

    pub fn slot(&self) -> Option<Rect> {
        self.slot.get()
    }
    pub fn origin(&self) -> (i32, i32) {
        let d = self.dev.get();
        (d.0, d.1)
    }
    pub fn scale(&self) -> f32 {
        self.scale.get()
    }
    pub fn layer(&self) -> Option<LayerId> {
        self.layer_id()
    }
    pub fn show_cursor(&self, cx: &mut Cx<'_, Msg>) {
        cx.set_cursor(self.screen.cursor.get());
    }

    pub fn mouse(&self, kind: MouseKind, keys: u32, data: u32, at: (i32, i32)) {
        self.view.mouse(
            servo::mouse(kind, data, self.scale.get()),
            (at.0 as f32, at.1 as f32),
            servo::mouse_mods(keys),
        );
    }

    pub fn has_keyboard(&self) -> bool {
        self.keyboard.get()
    }

    pub fn focus(&self, into: bool) {
        if self.keyboard.replace(into) != into {
            self.view.focus(into);
        }
    }

    pub fn key(&self, key: &KeyPress) {
        if let Some((k, code)) = servo::dom_key(key.name.as_ref(), key.text.as_deref()) {
            self.view
                .press(&k, &code, servo::key_mods(key.mods), key.repeat);
        }
    }

    pub fn text(&self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            self.view.press(&c.to_string(), "Unidentified", 0, false);
        }
    }

    pub fn copy(&self) {
        self.view.script(servo::SELECTION_JS, COPY);
    }

    pub fn forget(self, cx: &mut Cx<'_, Msg>) {
        let layer = self.layer.take();
        drop(self);
        if let Some(layer) = layer {
            cx.remove_layer(layer);
            let _ = cx.commit_layers();
        }
    }
}

impl Drop for ServoWeb {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        *self.shell_watchdog.borrow_mut() = None;
        self.screen.detach();
        if let Some(layer) = self.layer.take() {
            servo::retire(layer);
        }
    }
}

/// Arms a fresh generation-specific shell watchdog on `slot`, cancelling any previous
/// generation's watchdog and ignoring timeouts if this view was dropped or reloaded (SM-10).
fn arm_shell_watchdog(
    slot: &Rc<RefCell<Option<servo::ShellWatchdog>>>,
    gen: u64,
    current_gen: &Arc<AtomicU64>,
    alive: &Arc<AtomicBool>,
) {
    // Drop any previous watchdog before arming the new generation.
    *slot.borrow_mut() = None;
    let alive_cb = alive.clone();
    let gen_cb = current_gen.clone();
    *slot.borrow_mut() = Some(servo::ShellWatchdog::start(
        servo::SHELL_START_TIMEOUT,
        move || {
            let alive_ui = alive_cb.clone();
            let gen_ui = gen_cb.clone();
            crate::ui::post::hop(move |sh, cx| {
                if !alive_ui.load(Ordering::Acquire) || gen_ui.load(Ordering::Acquire) != gen {
                    return;
                }
                if servo::stopped("the Servo shell did not start in time") {
                    sh.servo_check(cx);
                }
            });
        },
    ));
}

/// A message or conversation card page driven by Servo on macOS: holds the shell state, IPC
/// queue, ground colour and input routing around [`ServoWeb`].
pub struct ServoPage {
    view: ServoWeb,
    tag: u32,
    reader_gen: u64,
    card_show: Rc<Cell<(u64, u64)>>,
    locked: Rc<Cell<bool>>,
    links_off: Rc<Cell<bool>>,
    link_check: bool,
    conv_on: bool,
    at_y: Option<(f32, bool)>,
    pending: Vec<String>,
    seq: u64,
    ground: Rc<Cell<[u8; 3]>>,
    asked_bg: Rc<Cell<(u64, [u8; 3])>>,
}

impl ServoPage {
    /// Whether the view's network gate is open.
    pub fn remote_open(&self) -> bool { self.view.remote_open() }

    pub fn create(cx: &mut Cx<'_, Msg>, tag: u32) -> Result<Self, servo::StartError> {
        let reader_gen = if tag == 0 {
            super::next_reader_gen()
        } else {
            0
        };
        let locked = Rc::new(Cell::new(false));
        let links_off = Rc::new(Cell::new(false));
        let card_show = Rc::new(Cell::new((0u64, 0u64)));
        let initial_bg = crate::mailview::reader_bg();
        let ground = Rc::new(Cell::new(super::rgb_of(&initial_bg)));
        let asked_bg = Rc::new(Cell::new((0u64, super::rgb_of(&initial_bg))));
        let ready_bg = Rc::new(Cell::new((0u64, [0u8; 3])));

        let ipc_show = card_show.clone();
        let page_ground = ground.clone();
        let page_asked = asked_bg.clone();
        let ipc: servo::Ipc = Rc::new(move |_source: &str, b: &str| {
            if let Some((n, Some(rgb))) = b.strip_prefix("ready:").and_then(super::parse_ready) {
                ready_bg.set((n, rgb));
            }
            if let Some((show, _)) = b
                .strip_prefix("link:")
                .or_else(|| b.strip_prefix("riskylink:"))
                .and_then(super::page_input)
            {
                if show == 0 || show != ipc_show.get().1 {
                    return;
                }
            }
            super::receive_page_for(tag, reader_gen, b, true, |n| {
                if ipc_show.get().0 == n {
                    ipc_show.set((n, n));
                }
                let (ready, asked) = (ready_bg.get(), page_asked.get());
                if ready.0 == n {
                    page_ground.set(ready.1);
                } else if asked.0 == n {
                    page_ground.set(asked.1);
                }
            });
        });

        let lock = locked.clone();
        let card_off = links_off.clone();
        let navigation: servo::Navigation = Rc::new(move |url: String| {
            let off = if tag == 0 {
                crate::mailview::links_off()
            } else {
                card_off.get()
            };
            let (allow, link) = super::navigation(&url, lock.get(), off);
            if let (0, Some(u)) = (tag, link) {
                super::send_from_for(tag, reader_gen, WebEvent::Link(u));
            }
            allow
        });

        let view = ServoWeb::create(cx, ipc, navigation, tag, reader_gen)?;
        let mut page = Self {
            view,
            tag,
            reader_gen,
            card_show,
            locked,
            links_off,
            link_check: false,
            conv_on: false,
            at_y: None,
            pending: Vec::new(),
            seq: 0,
            ground,
            asked_bg,
        };
        if tag != 0 {
            page.run("window.__bb.card()".into());
        }
        Ok(page)
    }

    fn run(&mut self, js: String) {
        if self.locked.get() {
            self.view.eval(&js);
        } else {
            if is_show_script(&js) {
                self.pending.retain(|p| !is_show_script(p));
            }
            self.pending.push(js);
        }
    }

    pub fn shell_loaded(&mut self) {
        self.locked.set(true);
        for js in std::mem::take(&mut self.pending) {
            self.view.eval(&js);
        }
    }

    pub fn conv(&mut self, on: bool) {
        self.conv_on = on;
        if !on {
            self.at_y = None;
        }
        self.run(format!("window.__bb.conv({on})"));
    }
    pub fn at(&mut self, y: f32, keep_anchor: bool) {
        self.at_y = Some((y, keep_anchor));
        self.run(format!(
            "window.__bb.at({},{})",
            y.max(0.0).round(),
            if keep_anchor { 1 } else { 0 }
        ));
    }
    pub fn set_links_off(&self, on: bool) {
        self.links_off.set(on);
    }
    pub fn links_off(&self) -> bool {
        self.links_off.get()
    }
    pub fn monitor_link_check(&mut self, on: bool) {
        if self.link_check != on {
            self.link_check = on;
            self.run(format!("window.__bb.linkCheck({on})"));
        }
    }

    pub fn show_under(&mut self, html: &str, script: bool, bg: &str, under: Under) -> u64 {
        let (page, remote) = servo::page(html);
        if self.view.prepare_remote(remote) {
            self.locked.set(false);
            self.pending.clear();
            if self.tag != 0 {
                self.pending.push("window.__bb.card()".into());
            }
            if self.conv_on {
                self.pending.push("window.__bb.conv(true)".into());
            }
            if let Some((y, keep_anchor)) = self.at_y {
                self.pending.push(format!(
                    "window.__bb.at({},{})",
                    y.max(0.0).round(),
                    if keep_anchor { 1 } else { 0 }
                ));
            }
            if self.link_check {
                self.pending.push("window.__bb.linkCheck(true)".into());
            }
        }
        self.seq += 1;
        self.card_show.set((self.seq, 0));
        self.asked_bg.set((self.seq, super::rgb_of(bg)));
        let js = format!(
            "{}window.__bb.show({},{},{},{},{}){}",
            under.prefix(self.seq, bg),
            self.seq,
            serde_json::Value::from(page.as_ref()),
            serde_json::Value::from(bg),
            serde_json::Value::from(crate::mailview::mail_sandbox(script)),
            serde_json::json!(crate::search_ui::body_terms()),
            under.suffix(),
        );
        self.run(js);
        if self.tag == 0 {
            super::shown(self.seq);
        }
        self.seq
    }

    pub fn reveal(&mut self, n: u64, fade: bool) {
        if n == self.seq {
            self.view.eval(&format!("window.__bb.reveal({n},{fade})"));
        }
    }

    pub fn set_background(&self, bg: &str) {
        self.ground.set(super::rgb_of(bg));
    }

    pub fn blank(&mut self, bg: &str) {
        self.view.prepare_remote(false);
        self.seq += 1;
        self.card_show.set((self.seq, 0));
        self.ground.set(super::rgb_of(bg));
        if self.tag == 0 {
            super::shown(self.seq);
        }
        self.run(format!(
            "window.__bb.blank({})",
            serde_json::Value::from(bg)
        ));
    }

    pub fn scroll(&self, key: &str) {
        self.view.eval(&format!(
            "window.__bb.scroll({})",
            serde_json::Value::from(key)
        ));
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn script(&self, js: &str) {
        if self.locked.get() {
            self.view.eval(js);
        }
    }

    pub fn put(&self, cx: &mut Cx<'_, Msg>, p: &mut Painter, slot: Rect) -> bool {
        self.view.put(cx, p, slot, self.ground.get())
    }

    pub fn size_held(&self, p: &Painter, slot: Rect) {
        self.view.size_held(p, slot);
    }
    pub fn ground(&self) -> [u8; 3] {
        self.ground.get()
    }
    pub fn page_slot(&self) -> Option<Rect> {
        self.view.slot()
    }
    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: Place) {
        self.view.place(cx, slot, place);
    }
    pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
        self.view.hold(cx);
    }
    pub fn can_hold(&self) -> bool {
        self.view.can_hold()
    }
    pub fn layer_id(&self) -> Option<LayerId> {
        self.view.layer()
    }
    pub fn reattach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        self.view.reattach(cx)
    }
    pub fn show_page_cursor(&self, cx: &mut Cx<'_, Msg>) {
        self.view.show_cursor(cx);
    }

    pub fn page_mouse(&self, kind: MouseKind, keys: u32, data: u32, (x, y): (f32, f32)) {
        self.view.mouse(
            kind,
            keys,
            data,
            layer_input::view_point(x, y, self.view.origin(), self.view.scale()),
        );
    }

    pub fn page_mouse_away(&self, kind: MouseKind, keys: u32, data: u32) {
        self.view.mouse(kind, keys, data, layer_input::AWAY);
    }

    pub fn has_keyboard(&self) -> bool {
        self.view.has_keyboard()
    }
    pub fn focus(&self, into: bool) {
        self.view.focus(into);
    }

    pub fn reader_gen(&self) -> u64 {
        self.reader_gen
    }

    pub fn servo_key(&self, key: &KeyPress) -> bool {
        if !self.view.has_keyboard() {
            return false;
        }
        match servo::classify_key(key) {
            servo::ServoKeyAction::Accelerator { name, mods, repeat } => {
                super::send_input_for(
                    self.tag,
                    self.reader_gen,
                    self.card_show.get().1,
                    WebEvent::Key { name, mods, repeat },
                );
            }
            servo::ServoKeyAction::Copy => self.view.copy(),
            servo::ServoKeyAction::Page => self.view.key(key),
        }
        true
    }

    pub fn servo_text(&self, text: &str) -> bool {
        if !self.view.has_keyboard() {
            return false;
        }
        self.view.text(text);
        true
    }

    pub fn forget(self, cx: &mut Cx<'_, Msg>) {
        self.view.forget(cx);
    }
}
