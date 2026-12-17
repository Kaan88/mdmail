//! Windows: a message page drawn by Servo (feature `servo-reader`, docs/SERVO-READER-PLAN.md)
//! as a composition layer of the window.
//!
//! Servo draws offscreen (`engines/servo`, its software rendering context); each frame it says
//! is ready is copied whole into a composition swap chain made on the host's own Direct3D
//! device and set as the content of the page's layer (the toolkit's `examples/layers/content.rs`).
//! The page has no window of its own: the window hands it the pointer (`layer_input`, as a
//! WebView2 layer gets it) and shows the cursor it asks for.
//!
//! The page is the reader's shell in the form WebKitGTK gets ([`crate::mailview::gtk_shell_html`]):
//! its posts carry a token of this page's, and it routes link clicks itself. Every navigation is
//! refused by the engine, which serves the shell page itself and nothing else of its own
//! address; remote content follows each message's own policy ([`servo::page`]).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use mdshared_ui::cursor::Cursor;
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use mdshared_ui::host::{Cx, KeyPress, LayerId, LayerTarget};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D};
use windows::Win32::Graphics::DirectComposition::IDCompositionVisual;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

use super::layer_input::MouseKind;
use super::servo::{self, Event, View};
use super::win_layer;
use crate::ui::Msg;

/// The script token of a copy: the page's selection comes back with it.
const COPY: u64 = u64::MAX;

/// The size a page lays out at before its first slot (device px).
const FIRST_SIZE: (u32, u32) = (800, 600);

/// A swap chain shown by the page's layer.
struct Chain {
    chain: IDXGISwapChain1,
    ctx: ID3D11DeviceContext,
    visual: IDCompositionVisual,
    size: (u32, u32),
}

impl Chain {
    /// A `w` x `h` swap chain on the target's device, set as the content of the target's
    /// visual. The caller says `Cx::commit_layers` afterwards.
    fn attach(target: &LayerTarget, (w, h): (u32, u32)) -> windows::core::Result<Chain> {
        let (w, h) = (w.max(1), h.max(1));
        // SAFETY: the two pointers are the host's live COM objects (`Cx::layer_target` says which
        // interfaces); they are borrowed here and cloned, which counts them, before the borrow
        // ends. The other calls are COM calls on live objects.
        unsafe {
            let device = ID3D11Device::from_raw_borrowed(&target.device).ok_or_else(windows::core::Error::empty)?.clone();
            let visual = IDCompositionVisual::from_raw_borrowed(&target.visual).ok_or_else(windows::core::Error::empty)?.clone();
            let ctx = device.GetImmediateContext()?;
            let dxgi: IDXGIDevice = device.cast()?;
            let adapter: IDXGIAdapter = dxgi.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let chain = factory.CreateSwapChainForComposition(&device, &desc, None)?;
            visual.SetContent(&chain)?;
            Ok(Chain { chain, ctx, visual, size: (w, h) })
        }
    }

    /// Shows Servo's frame (premultiplied BGRA rows of `stride` bytes), at its own size.
    fn show(&mut self, f: &servo::FrameBuf) -> windows::core::Result<()> {
        if f.width == 0 || f.height == 0 || f.stride < f.width * 4 { return Ok(()); }
        let Some(need) = (f.stride as usize).checked_mul(f.height as usize) else { return Ok(()); };
        if f.pixels.len() < need { return Ok(()); }
        // SAFETY: COM calls on live objects. No buffer of the chain is held across the resize
        // (each `GetBuffer` below is released at the end of the call). `f.pixels` holds at least
        // `stride * height` valid premultiplied BGRA bytes.
        unsafe {
            if (f.width, f.height) != self.size {
                self.chain.ResizeBuffers(0, f.width, f.height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                self.size = (f.width, f.height);
            }
            let tex: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            let res: ID3D11Resource = tex.cast()?;
            self.ctx.UpdateSubresource(&res, 0, None, f.pixels.as_ptr().cast(), f.stride, 0);
            self.chain.Present(0, DXGI_PRESENT(0)).ok()
        }
    }

    /// Shrinks the swap chain backbuffers to 1x1 while the layer is hidden or parked so DXGI
    /// releases the full-size surfaces until the page shows again.
    fn shrink(&mut self) {
        if self.size == (1, 1) { return; }
        // SAFETY: COM call on a live swap chain with no buffer reference held.
        unsafe {
            if self.chain.ResizeBuffers(0, 1, 1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).is_ok() {
                self.size = (1, 1);
            }
        }
    }

    /// Takes the swap chain off the visual (the layer goes, or the host made its layers again).
    fn detach(self) {
        // SAFETY: a COM call on a live visual; it only lets go of the content.
        let _ = unsafe { self.visual.SetContent(None) };
    }
}

/// What the engine's events reach: the chain the frames go to, and the cursor asked for.
struct Screen {
    view: Cell<u64>,
    chain: RefCell<Option<Chain>>,
    cursor: Cell<Cursor>,
    /// True while the layer is shown on screen; while hidden/parked we do not grow the swap chain.
    shown: Cell<bool>,
    /// New frames are held back (`ServoWeb::freeze`): the one on the layer stays.
    frozen: Cell<bool>,
    /// Frames that came while held back.
    held: Cell<u32>,
}

impl Screen {
    /// The page's newest frame onto the layer.
    fn present(&self) {
        if self.frozen.get() {
            crate::ui::framerec::stage(|| "servo frame held".into());
            // the first frame held back: the window may show it with its own part now
            if self.held.replace(self.held.get() + 1) == 0 { crate::ui::post::hop(|sh, cx| sh.servo_frame_held(cx)); }
            return;
        }
        if !self.shown.get() { crate::ui::framerec::stage(|| "servo frame hidden".into()); return; }
        let Some(f) = servo::frame_of(self.view.get()) else { return };
        crate::ui::framerec::stage(|| format!("servo frame {}x{}", f.width, f.height));
        if let Some(chain) = self.chain.borrow_mut().as_mut() { let _ = chain.show(&f); }
    }

    fn shrink(&self) {
        self.shown.set(false);
        if let Some(chain) = self.chain.borrow_mut().as_mut() { chain.shrink(); }
    }
}

/// One page drawn by Servo, as a layer.
pub struct ServoWeb {
    view: View,
    screen: Rc<Screen>,
    /// Current unguessable IPC token of the loaded shell; rotated on blocked -> allowed reload.
    shell_token: Rc<RefCell<String>>,
    /// Generation counter for shell loads (initial load = 1; rotated-token reloads increment).
    shell_gen: Rc<Cell<u64>>,
    card: bool,
    /// Per-generation watchdog that trips if the active shell fails to post `"shell"` in time.
    shell_watchdog: Rc<RefCell<Option<servo::ShellWatchdog>>>,
    /// Cleared on drop so an already-queued watchdog callback from a retired view is ignored.
    alive: Arc<AtomicBool>,
    /// The layer, until the page is let go of ([`Self::forget`] takes it out itself; a drop
    /// leaves it for the next draw, `win_layer::reap`).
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

fn arm_shell_watchdog(
    slot: &Rc<RefCell<Option<servo::ShellWatchdog>>>,
    gen: u64,
    current_gen: &Rc<Cell<u64>>,
    alive: &Arc<AtomicBool>,
) {
    let alive_cb = alive.clone();
    // Dropping any previous watchdog cancels it before arming the new generation (SL-15).
    *slot.borrow_mut() = None;
    let current = current_gen.get();
    debug_assert_eq!(gen, current);
    let watchdog = servo::ShellWatchdog::start(servo::SHELL_START_TIMEOUT, move || {
        let alive_ui = alive_cb.clone();
        crate::ui::post::hop(move |sh, cx| {
            if !alive_ui.load(Ordering::Acquire) {
                return;
            }
            if servo::stopped("the Servo shell did not start in time") {
                sh.servo_check(cx);
            }
        });
    });
    *slot.borrow_mut() = Some(watchdog);
}

impl ServoWeb {
    /// Starts the engine (once, off the UI thread), makes the page with the reader's shell and
    /// its layer. Returns [`servo::StartError::Starting`] without blocking if the engine is
    /// still initializing off-thread so the caller stays on WebView2 until ready.
    pub fn create(cx: &mut Cx<'_, Msg>, ipc: win_layer::Ipc, navigation: win_layer::Navigation, tag: u32, reader_gen: u64) -> Result<ServoWeb, servo::StartError> {
        let can = cx.layer_capabilities();
        if !can.embedding || !can.system {
            return Err(servo::StartError::Failed("the window's layers take no system visual".into()));
        }
        let token = servo::token().map_err(servo::StartError::Failed)?;
        let shell_token = Rc::new(RefCell::new(token.clone()));
        let shell_gen = Rc::new(Cell::new(1u64));
        let shell_watchdog: Rc<RefCell<Option<servo::ShellWatchdog>>> = Rc::new(RefCell::new(None));
        let alive = Arc::new(AtomicBool::new(true));
        let screen = Rc::new(Screen { view: Cell::new(0), chain: RefCell::new(None), cursor: Cell::new(Cursor::Default), shown: Cell::new(true), frozen: Cell::new(false), held: Cell::new(0) });
        let heard = screen.clone();
        let ipc_token = shell_token.clone();
        let watchdog_cb = shell_watchdog.clone();
        let alive_ev = alive.clone();
        let scale = cx.scale();
        let view = View::new(FIRST_SIZE.0, FIRST_SIZE.1, scale, move |ev| match ev {
            Event::Message(m) => {
                let tok = ipc_token.borrow().clone();
                if let Some(b) = servo::shell_post(m, &tok) {
                    if b == "shell" {
                        if let Some(w) = watchdog_cb.borrow().as_ref() { w.mark_ready(); }
                        servo::mark_running();
                    }
                    ipc("", b);
                }
            }
            Event::Capacity => {
                if let Some(w) = watchdog_cb.borrow().as_ref() { w.mark_ready(); }
                crate::ui::post::hop(move |sh, cx| sh.servo_capacity(cx, tag, reader_gen));
            }
            Event::Frame => heard.present(),
            Event::Cursor(n) => {
                let c = servo::cursor(n);
                if heard.cursor.replace(c) != c { crate::ui::post::hop(|sh, cx| sh.page_cursor_changed(cx)); }
            }
            // a copy: the page's selection to the clipboard (nothing selected copies nothing)
            Event::Script(COPY, v) => {
                if let Some(text) = serde_json::from_str::<String>(v).ok().filter(|t| !t.is_empty()) {
                    crate::ui::body_menu::copy_text(&text);
                }
            }
            // the shell routes link clicks itself (`link:`); anything else that would leave the
            // page was refused, and goes to the window as WebView2's hook sends it (its answer is
            // moot: the page stays)
            Event::Navigate(url) => { let _ = navigation(url.to_string()); }
            Event::Loaded(_) | Event::Script(..) | Event::Console(_) => {}
            // the system's engine for the rest of the run: the window makes its pages again
            Event::Crashed(why) => {
                if !alive_ev.load(Ordering::Acquire) { return; }
                eprintln!("mdmail: the Servo page stopped: {why}");
                if servo::stopped(why) { crate::ui::post::hop(|sh, cx| sh.servo_check(cx)); }
            }
        })?;
        screen.view.set(view.id());
        arm_shell_watchdog(&shell_watchdog, 1, &shell_gen, &alive);
        view.set_remote(false);
        view.load(&crate::mailview::servo_shell_html(&token, tag != 0));
        let layer = cx.create_layer().map_err(|e| servo::StartError::Failed(format!("layer: {e}")))?;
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
        win_layer::layer_made();
        Ok(web)
    }

    fn layer_id(&self) -> Option<LayerId> { self.layer.get() }

    /// The swap chain goes into the layer's current target (after a make, and after the host's
    /// layers were made again), with the page's newest frame in it.
    fn attach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        let layer = self.layer_id().ok_or("the page has no layer")?;
        let target = cx.layer_target(layer).map_err(|e| format!("layer target: {e}"))?;
        let chain = Chain::attach(&target, self.size.get()).map_err(|e| format!("swap chain: {e}"))?;
        *self.screen.chain.borrow_mut() = Some(chain);
        self.screen.present();
        cx.commit_layers().map_err(|e| format!("commit: {e}"))
    }

    /// The host made its layers again (`Event::LayersRebuilt`): a new chain on the new target.
    pub fn reattach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        if let Some(old) = self.screen.chain.borrow_mut().take() { old.detach(); }
        self.attach(cx)
    }

    /// Runs one of the shell's own calls.
    pub fn eval(&self, js: &str) {
        self.view.script(js, 0);
    }
    /// Holds back new frames (the one on the layer stays), or lets them out: the newest shows now.
    pub fn freeze(&self, on: bool) {
        if on { self.screen.held.set(0); }
        if self.screen.frozen.replace(on) && !on { self.screen.present(); }
    }

    /// Frames from now on count: one held back before (an animation of the page before, a resize)
    /// does not stand for the page that went on screen.
    pub fn mark_frames(&self) { self.screen.held.set(0); }

    /// Lets frames out again, the one held back last dropped (it shows a page that is not coming):
    /// the layer keeps what it shows until the next frame.
    pub fn thaw_dropping(&self) { self.screen.frozen.set(false); }

    /// Whether the view's network gate is open (its document may fetch remote content).
    pub fn remote_open(&self) -> bool { self.remote_open.get() }


    /// Prepares the remote-content gate for the next show (`SL-03`/`SM-03`).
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
                // a new document holds nothing back
                self.screen.frozen.set(false);
                let Ok(new_token) = servo::token() else {
                    return false;
                };
                let next_gen = self.shell_gen.get().saturating_add(1);
                self.shell_gen.set(next_gen);
                *self.shell_token.borrow_mut() = new_token.clone();
                arm_shell_watchdog(&self.shell_watchdog, next_gen, &self.shell_gen, &self.alive);
                self.remote_open.set(true);
                self.view.set_remote(true);
                if let Some(chain) = self.screen.chain.borrow_mut().as_mut() { chain.shrink(); }
                self.view.load(&crate::mailview::servo_shell_html(&new_token, self.card));
                true
            }
        }
    }

    /// The page lays out at `d`'s size (device px) and the window's scale.
    fn size_to(&self, d: (i32, i32, i32, i32), scale: f32) {
        let (w, h) = ((d.2 - d.0).max(1) as u32, (d.3 - d.1).max(1) as u32);
        if self.size.get() == (w, h) && (self.scale.get() - scale).abs() <= f32::EPSILON { return; }
        self.size.set((w, h));
        self.scale.set(scale);
        self.view.resize(w, h, scale);
    }

    fn set_visible(&self, on: bool) {
        if self.visible.replace(on) != on {
            self.view.set_visible(on);

        }
    }

    /// During the window's draw: the page in `slot` (logical px) over `ground`, sized to it. False
    /// when the host refused (the page is not shown).
    pub fn put(&self, cx: &mut Cx<'_, Msg>, p: &mut Painter, slot: Rect, ground: Rgb) -> bool {
        let Some(layer) = self.layer_id() else { return false };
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
        let was_shown = self.screen.shown.replace(true);
        if !was_shown {
            self.screen.present();
        }
        true
    }

    /// After the frame: what the window decided for the page (as `LayerWeb::place`).
    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: super::Place) {
        let Some(layer) = self.layer_id() else { return };
        match place {
            super::Place::Shown => {
                if !self.put_now.get() && !self.refused.get() {
                    let _ = cx.hide_layer(layer);
                    self.slot.set(None);
                    cx.request_redraw(slot);
                }
            }
            super::Place::Parked => {
                let _ = cx.hide_layer(layer);
                self.slot.set(None);
                self.screen.shrink();
                // alive at a bounded height while off screen (a card measuring its initial height
                // stays unthrottled without allocating a multi-thousand-pixel framebuffer)
                let s = cx.scale();
                let (w, h) = ((slot.w * s).round() as i32, (slot.h.min(900.0) * s).round() as i32);
                if w > 0 && h > 0 { self.size_to((0, 0, w, h), s); }
                self.set_visible(true);
            }
            super::Place::Hidden => {
                let _ = cx.hide_layer(layer);
                self.slot.set(None);
                self.screen.shrink();
                self.set_visible(false);
            }
        }
        self.put_now.set(false);
        self.refused.set(false);
    }

    /// Out of view for a moment, still laying out at its size (as `LayerWeb::hold`).
    pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
        if let Some(layer) = self.layer_id() { let _ = cx.hide_layer(layer); }
        self.slot.set(None);
        self.screen.shown.set(false);
        self.set_visible(true);
        self.put_now.set(false);
        self.refused.set(false);
    }

    /// During the draw, a held page takes its slot's size now.
    pub fn size_held(&self, p: &Painter, slot: Rect) {
        let d = p.dev_rect(slot);
        self.size_to(d, self.scale.get());
    }

    /// The page has a place to be held at: it was put in a slot before.
    pub fn can_hold(&self) -> bool { let d = self.dev.get(); d.2 > d.0 && d.3 > d.1 }

    pub fn visible(&self) -> bool { self.visible.get() }

    pub fn slot(&self) -> Option<Rect> { self.slot.get() }

    pub fn origin(&self) -> (i32, i32) { let d = self.dev.get(); (d.0, d.1) }

    pub fn scale(&self) -> f32 { self.scale.get() }

    pub fn layer(&self) -> Option<LayerId> { self.layer_id() }

    pub fn show_cursor(&self, cx: &mut Cx<'_, Msg>) { cx.set_cursor(self.screen.cursor.get()); }

    /// One mouse event at `at` (device px from the page's corner, `layer_input::view_point`).
    pub fn mouse(&self, kind: MouseKind, keys: u32, data: u32, at: (i32, i32)) {
        self.view.mouse(servo::mouse(kind, data, self.scale.get()), (at.0 as f32, at.1 as f32), servo::mouse_mods(keys));
    }

    /// Whether the keyboard is the page's (the window passes it the keys then).
    pub fn has_keyboard(&self) -> bool { self.keyboard.get() }

    /// The keyboard into the page (`into`), or back to the window.
    pub fn focus(&self, into: bool) {
        if self.keyboard.replace(into) != into { self.view.focus(into); }
    }

    /// A key the window got while the page has the keyboard: pressed and let go in the page.
    pub fn key(&self, key: &KeyPress) {
        if let Some((k, code)) = servo::dom_key(key.name.as_ref(), key.text.as_deref()) {
            self.view.press(&k, &code, servo::key_mods(key.mods), key.repeat);
        }
    }

    /// Text an input method committed, into the page.
    pub fn text(&self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            self.view.press(&c.to_string(), "Unidentified", 0, false);
        }
    }

    /// Copies the page's selection to the clipboard.
    pub fn copy(&self) { self.view.script(servo::SELECTION_JS, COPY); }

    /// Takes the page out: the view, its chain and its layer.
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
    /// The view goes now; a layer still held goes at the next draw (`win_layer::reap`).
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        *self.shell_watchdog.borrow_mut() = None;
        if let Some(chain) = self.screen.chain.borrow_mut().take() { chain.detach(); }
        if let Some(layer) = self.layer.take() { win_layer::retire(layer); }
    }
}
