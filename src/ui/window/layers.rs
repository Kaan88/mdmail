//! The message pages as composition layers (Windows; `webview/win_layer.rs`): where they go in
//! each frame, the pointer they get from the window, their cursor, and what happens when the
//! host's layers are made again or turned off.
//!
//! **In the frame.** A page is put (`MailWeb::put`, `Cx::place_layer`) after the content is
//! drawn and before anything that lies over it (toasts, the tooltip, dialogs, menus, scrims):
//! those then show over the live page as over any other part of the window. Nothing is parked
//! or pictured (`web_overlays` yields no cover while layers are on).
//!
//! **The pointer.** A layer's page has no window of its own: the window hands it the pointer.
//! A move, a press or the wheel over a page, where nothing of the window's lies over it (the
//! last frame's popups, toasts and tooltip: `Rx::layer_cover`), goes to that page and nowhere
//! else; the window sees the pointer leave when it enters a page, as it did over a child window.
//! A press started in a page keeps the pointer there until every button is up (a selection
//! dragged out of it). A press while a popup is open stays the window's (it closes the popup).
//!
//! Elsewhere (macOS, Linux, or Windows with windowed pages) every function here does nothing.
use super::*;
use crate::ui::webview::{self, layer_input::{self as li, MouseKind}, MailWeb};

/// Which page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageRef { Reader, Card(u32), Files }

/// Where the pointer is among the pages.
#[derive(Default, Debug)]
pub(super) struct PagePointer {
    /// The page under the pointer (it got the last move).
    over: Option<PageRef>,
    /// The page a press started in, while a button is held (`buttons`).
    held: Option<PageRef>,
    buttons: u32,
    /// A leave the window sends itself (the pointer went into a page): not a page's.
    leaving: bool,
    /// The host's layer work after each present (`Cx::last_layer_frame`), counted for the probe.
    frames: LayerFrames,
    /// The screen reader's timer is armed.
    reader_timer: bool,
}

/// How often the system's screen reader flag is read while the pages are layers (S9).
const SCREEN_READER_TIMER: &str = "layers-screen-reader";
const SCREEN_READER_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Default, Debug)]
pub(super) struct LayerFrames { last: Option<u64>, committed: u64, whole: u64 }

impl Shell {
    fn page_web(&self, r: PageRef) -> Option<&MailWeb> {
        match r {
            PageRef::Reader => self.web.as_ref(),
            PageRef::Card(tag) => self.card_web_of(tag),
            PageRef::Files => self.files_web(),
        }
    }

    /// The pages shown in the last frame, with their slots: the Files preview first (it lies
    /// over the reader), then the cards, then the open message.
    fn shown_pages(&self) -> Vec<(PageRef, Rect)> {
        let mut out = Vec::new();
        if let Some(s) = self.files_web().and_then(MailWeb::page_slot) { out.push((PageRef::Files, s)); }
        out.extend(self.card_pages_shown().into_iter().map(|(tag, s)| (PageRef::Card(tag), s)));
        if let Some(s) = self.web.as_ref().and_then(MailWeb::page_slot) { out.push((PageRef::Reader, s)); }
        out
    }

    /// The page at the window's point, where nothing of the window's lies over it.
    fn page_at(&self, x: f32, y: f32) -> Option<PageRef> {
        if self.rx.layer_cover.covers_point(x, y) || self.popups().over(x, y) { return None; }
        self.shown_pages().into_iter().find(|(_, s)| s.contains(x, y)).map(|(r, _)| r)
    }

    fn send_page(&self, cx: &Cx<'_, Msg>, r: PageRef, kind: MouseKind, data: u32, at: (f32, f32)) {
        let mods = cx.mods();
        let keys = li::keys(self.rx.page_ptr.buttons, mods.ctrl, mods.shift && kind != MouseKind::HWheel);
        if let Some(w) = self.page_web(r) { w.page_mouse(kind, keys, data, at); }
    }

    /// The pointer for a page (layers): true when the event went to a page and the window is
    /// to do nothing more with it.
    pub(super) fn page_pointer(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !webview::layers_active() { return false; }
        match *event {
            Event::PointerMove { x, y } => {
                if let Some(h) = self.rx.page_ptr.held {
                    self.send_page(cx, h, MouseKind::Move, 0, (x, y));
                    if let Some(w) = self.page_web(h) { cx.set_cursor(w.page_cursor()); }
                    return true;
                }
                let at = self.page_at(x, y);
                let was = self.rx.page_ptr.over;
                if at != was {
                    if let Some(o) = was { self.send_page(cx, o, MouseKind::Leave, 0, (x, y)); }
                    self.rx.page_ptr.over = at;
                    // into a page from the window: the window's hovers and tooltip go, as when
                    // the pointer went into a child window
                    if was.is_none() && at.is_some() {
                        self.rx.page_ptr.leaving = true;
                        self.event(cx, Event::PointerLeave);
                        self.rx.page_ptr.leaving = false;
                    }
                }
                let Some(a) = at else { return false };
                self.send_page(cx, a, MouseKind::Move, 0, (x, y));
                if let Some(w) = self.page_web(a) { cx.set_cursor(w.page_cursor()); }
                true
            }
            Event::Press { x, y, button, clicks } => {
                let kind = li::press_kind(button, clicks);
                let bit = li::held_bit(li::btn(button));
                if let Some(h) = self.rx.page_ptr.held {
                    self.rx.page_ptr.buttons |= bit;
                    self.send_page(cx, h, kind, li::x_data(kind), (x, y));
                    return true;
                }
                // a press while a popup is open is the window's: it closes the popup
                if self.popups().any() || self.modal_open() { return false; }
                let Some(a) = self.page_at(x, y) else { return false };
                self.rx.page_ptr.held = Some(a);
                self.rx.page_ptr.buttons |= bit;
                self.send_page(cx, a, kind, li::x_data(kind), (x, y));
                // the keyboard goes into the page (never in a background test window)
                if !self.background {
                    if let Some(w) = self.page_web(a) { w.focus(true); }
                }
                true
            }
            Event::Release { x, y, button } => {
                let Some(h) = self.rx.page_ptr.held else { return false };
                let kind = MouseKind::Up(li::btn(button));
                self.rx.page_ptr.buttons &= !li::held_bit(li::btn(button));
                self.send_page(cx, h, kind, li::x_data(kind), (x, y));
                if self.rx.page_ptr.buttons == 0 { self.rx.page_ptr.held = None; }
                true
            }
            Event::Wheel { dx, dy, .. } => {
                let (x, y) = self.pointer;
                let Some(a) = self.rx.page_ptr.held.or_else(|| self.page_at(x, y)) else { return false };
                for (kind, data) in li::wheel_events(dx, dy) { self.send_page(cx, a, kind, data, (x, y)); }
                true
            }
            Event::PointerLeave if !self.rx.page_ptr.leaving => {
                if let Some(o) = self.rx.page_ptr.over.take() {
                    let at = self.pointer;
                    self.send_page(cx, o, MouseKind::Leave, 0, at);
                }
                false
            }
            Event::PressLost { button } => {
                if let Some(h) = self.rx.page_ptr.held {
                    let kind = MouseKind::Up(li::btn(button));
                    self.rx.page_ptr.buttons &= !li::held_bit(li::btn(button));
                    let at = self.pointer;
                    self.send_page(cx, h, kind, li::x_data(kind), at);
                    if self.rx.page_ptr.buttons == 0 { self.rx.page_ptr.held = None; }
                }
                false
            }
            _ => false,
        }
    }

    /// For the automation's `reader` probe: whether the pages are layers, the pages shown and
    /// their slots, where the pointer is among them, and what the last frame drew over them.
    pub(super) fn layers_state(&self) -> Value {
        let pages: Vec<Value> = self.shown_pages().into_iter().map(|(r, s)| json!({"page": format!("{r:?}"), "slot": [s.x, s.y, s.w, s.h]})).collect();
        json!({
            "mode": webview::win_layer::status(),
            "reader_layered": self.web.as_ref().is_some_and(MailWeb::layered),
            "pages": pages,
            "over": self.rx.page_ptr.over.map(|r| format!("{r:?}")),
            "held": self.rx.page_ptr.held.map(|r| format!("{r:?}")),
            "covered_somewhere": !self.rx.layer_cover.is_empty(),
            "frames": { "committed": self.rx.page_ptr.frames.committed, "whole": self.rx.page_ptr.frames.whole },
            "keyboard_wait": webview::win_layer::keyboard_wait().map(|(ms, n)| json!({"ms": ms, "new_windows": n})),
            "ground": self.web.as_ref().map(|w| { let g = w.ground(); format!("#{:02x}{:02x}{:02x}", g[0], g[1], g[2]) }),
        })
    }

    /// The automation's `layers state` (as the `reader` probe's `web.layers`) and `layers
    /// rebuild` (the host drops and makes its layers again, as after a lost graphics device:
    /// `Event::LayersRebuilt` follows and the pages attach again).
    pub(super) fn layers_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        match rest.trim() {
            "state" => self.layers_state().to_string(),
            "rebuild" => match cx.rebuild_layers() {
                Ok(()) => "ok".into(),
                Err(e) => format!("error {e}"),
            },
            // the fallback in the middle of a session (a failed layer, a screen reader): every
            // page that is a layer goes and is made again windowed
            "give-up" => {
                webview::win_layer::give_up("asked for (automation)");
                self.layers_check(cx);
                "ok".into()
            }
            _ => "usage: layers state|rebuild|give-up".into(),
        }
    }

    /// The page under the pointer asked for another cursor.
    pub(crate) fn page_cursor_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(r) = self.rx.page_ptr.held.or(self.rx.page_ptr.over) else { return };
        if let Some(w) = self.page_web(r) { cx.set_cursor(w.page_cursor()); }
    }

    /// During the draw, after the content: the open message's page and the conversation's card
    /// pages where they lie (the Files preview's comes with its overlay, `put_files_layer`).
    pub(super) fn put_page_layers(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        if !webview::layers_active() { return; }
        self.arm_screen_reader_timer(cx);
        if let Some(w) = self.web.as_ref().filter(|w| w.layered()) {
            let slot = self.reader_page_slot(f).filter(|s| !self.reader.show_still && webview::placement(*s, true, false) == webview::Place::Shown);
            if let Some(s) = slot { w.put(cx, p, s); }
        }
        self.put_card_layers(cx, p);
    }

    /// At the end of the draw: what the frame drew over the pages, so the pointer there is the
    /// window's (`page_at`).
    pub(super) fn record_layer_cover(&mut self, p: &mut Painter, w: f32, h: f32, more: Vec<Rect>) {
        self.rx.layer_cover = if webview::layers_active() {
            self.overlay_cover(p, w, h).with(more.into_iter().chain(self.toast_rects()))
        } else { Default::default() };
    }

    /// The frame was presented: the pages take the sizes their slots got in it.
    pub(super) fn layers_presented(&mut self, cx: &mut Cx<'_, Msg>) {
        if !webview::layers_active() { return; }
        for w in self.web.iter().chain(self.card_webs()).chain(self.files_web()) { w.presented(); }
        // for the probe: how many frames had layer work, and how many carried the whole frame
        if let Some(f) = cx.last_layer_frame().filter(|f| Some(f.frame) != self.rx.page_ptr.frames.last) {
            let n = &mut self.rx.page_ptr.frames;
            n.last = Some(f.frame);
            n.committed += u64::from(f.committed);
            n.whole += u64::from(f.whole);
        }
    }

    /// The host made its layers again (a lost graphics device): every page takes its new target.
    /// A page that cannot turns the layers off: the pages are made again as windowed ones.
    pub(super) fn layers_rebuilt(&mut self, cx: &mut Cx<'_, Msg>) {
        let mut failed = None;
        let mut webs: Vec<&MailWeb> = self.web.iter().collect();
        webs.extend(self.card_webs());
        webs.extend(self.files_web());
        for w in webs {
            if let Err(e) = w.reattach(cx) { failed = Some(e); }
        }
        if let Some(e) = failed { webview::win_layer::give_up(&format!("the layers could not be made again: {e}")); }
        self.layers_check(cx);
        cx.request_redraw_all();
    }

    /// Layers were turned off (a layer failed, or a screen reader started): every page that is
    /// still a layer goes, and is made again as a windowed page when it is next needed.
    pub(crate) fn layers_check(&mut self, cx: &mut Cx<'_, Msg>) {
        if webview::win_layer::wanted() { return; }
        let mut any = false;
        if self.web.as_ref().is_some_and(MailWeb::layered) {
            if let Some(w) = self.web.take() { w.forget(cx); }
            self.rx.shell_ready = false;
            self.rx.place = None;
            if self.reader.html && self.reader.is_ready() && self.web_ok(cx) { self.show_page(); }
            any = true;
        }
        any |= self.release_layered_cards(cx);
        any |= self.files_forget_layered(cx);
        if any {
            self.rx.page_ptr = PagePointer::default();
            cx.request_redraw_all();
        }
    }

    /// A screen reader started while the pages are layers: their text is out of its reach
    /// (S9), so the pages become windowed ones.
    pub(super) fn layers_screen_reader(&mut self, cx: &mut Cx<'_, Msg>) {
        if webview::layers_active() && !webview::win_layer::forced() && webview::win_layer::screen_reader() {
            webview::win_layer::give_up("a screen reader started");
            self.layers_check(cx);
        }
    }

    /// The screen reader's timer: a reader started while the window has the keyboard sends the
    /// window nothing (the toolkit passes no `WM_SETTINGCHANGE` on), so while the pages are
    /// layers the system's flag is read every [`SCREEN_READER_EVERY`]. True when `name` is it.
    pub(super) fn layers_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if name != SCREEN_READER_TIMER { return false; }
        self.rx.page_ptr.reader_timer = false;
        self.layers_screen_reader(cx);
        self.arm_screen_reader_timer(cx);
        true
    }

    fn arm_screen_reader_timer(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.rx.page_ptr.reader_timer || !webview::layers_active() || webview::win_layer::forced() { return; }
        self.rx.page_ptr.reader_timer = true;
        cx.timer_at(SCREEN_READER_TIMER, cx.now() + SCREEN_READER_EVERY);
    }
}
