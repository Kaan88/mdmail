//! The message pages as composition layers (Windows `win_layer.rs` / `win_servo.rs`, Linux
//! `linux_servo.rs`, macOS `mac_servo.rs`): where they go in each frame, the pointer they get
//! from the window, their cursor, and what happens when the host's layers are made again or
//! turned off.
//!
//! **In the frame.** A page is put (`MailWeb::put`, `Cx::place_layer`) after the content is
//! drawn and before anything that lies over it (toasts, the tooltip, dialogs, menus, scrims):
//! those then show over the live page as over any other part of the window. Nothing is parked
//! or pictured (`web_overlays` yields no cover while layers are on).
//!
//! **The pointer.** A layer's page has no window of its own: the window hands it the pointer.
//! A move, a press or the wheel over a page, where the last frame drew nothing of the window's
//! over it (`Cx::layer_open_at`: popups, their shadows, toasts, the tooltip), goes to that page and nowhere
//! else; the window sees the pointer leave when it enters a page, as it did over a child window.
//! A press started in a page keeps the pointer there until every button is up (a selection
//! dragged out of it). A press while a popup is open stays the window's (it closes the popup),
//! and so does every press outside the pages: until its buttons are up, a drag of the window's
//! (a scrollbar's thumb, a divider, a selection of the window's text) goes on over a page and
//! the page sees nothing of it. While a popup is open the wheel is the window's. A press the
//! window loses ends in its page with a button-up far outside it (no click). The routing is
//! `layer_input::Route`, tested on every system.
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
    /// Which page is under the pointer, which one holds a press, which buttons the window holds.
    route: li::Route<PageRef>,
    /// The point of the event being routed (logical px of the window).
    point: (f32, f32),
    /// A leave the window sends itself (the pointer went into a page): not a page's.
    leaving: bool,
    /// The host's layer work after each present (`Cx::last_layer_frame`), counted for the probe.
    frames: LayerFrames,
    /// The screen reader's timer is armed (Windows only).
    #[cfg(windows)]
    reader_timer: bool,
    /// Idle timer armed to release a hidden main Servo view when no HTML message is shown.
    #[cfg(feature = "servo-reader")]
    servo_idle_timer: bool,
}

/// How often the system's screen reader flag is read while the pages are layers (S9).
#[cfg(windows)]
const SCREEN_READER_TIMER: &str = "layers-screen-reader";
#[cfg(windows)]
const SCREEN_READER_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// How long a hidden Servo reader view stays warm before being dropped to reclaim memory.
#[cfg(feature = "servo-reader")]
const SERVO_IDLE_TIMER: &str = "servo-idle-release";
#[cfg(feature = "servo-reader")]
const SERVO_IDLE_AFTER: std::time::Duration = std::time::Duration::from_secs(15);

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

    /// The page at the window's point, where nothing of the window's lies over it: the last
    /// frame's pixels say (`Cx::layer_open_at`: a menu, its shadow, a toast, the tooltip or a
    /// scrim drawn there keeps the point the window's).
    fn page_at(&self, cx: &Cx<'_, Msg>, x: f32, y: f32) -> Option<PageRef> {
        if self.popups().over(x, y) { return None; }
        let (layer, _, _) = cx.layer_open_at(x, y)?;
        self.shown_pages().into_iter().map(|(r, _)| r).find(|r| self.page_web(*r).and_then(MailWeb::layer_id) == Some(layer))
    }

    fn send_page(&self, cx: &Cx<'_, Msg>, r: PageRef, kind: MouseKind, data: u32, at: li::At, held: u32) {
        let mods = cx.mods();
        let keys = li::keys(held, mods.ctrl, mods.shift && kind != MouseKind::HWheel);
        let Some(w) = self.page_web(r) else { return };
        match at {
            li::At::Here => w.page_mouse(kind, keys, data, self.rx.page_ptr.point),
            li::At::Away => w.page_mouse_away(kind, keys, data),
        }
    }

    /// The pointer for a page (layers): true when the event went to a page and the window is
    /// to do nothing more with it. The routing itself is `layer_input::Route`.
    pub(super) fn page_pointer(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let input = match *event {
            Event::PointerMove { .. } => li::PtrIn::Move,
            Event::Press { button, clicks, .. } => li::PtrIn::Press { button, clicks },
            Event::Release { button, .. } => li::PtrIn::Release(button),
            Event::Wheel { dx, dy, .. } => li::PtrIn::Wheel { dx, dy },
            // the window's own leave as the pointer goes into a page is not a page's
            Event::PointerLeave if !self.rx.page_ptr.leaving => li::PtrIn::Leave,
            Event::PressLost { button } => li::PtrIn::PressLost(button),
            Event::Focus(false) => li::PtrIn::FocusLost,
            _ => return false,
        };
        let point = popup::event_point(event, self.pointer).unwrap_or(self.pointer);
        // without layers the window's own buttons are still followed (a drag going on when the
        // first page becomes a layer), and no page is ever under the pointer
        let active = webview::layers_active();
        let at = match input {
            li::PtrIn::Move | li::PtrIn::Press { .. } | li::PtrIn::Wheel { .. } if active => self.page_at(cx, point.0, point.1),
            _ => None,
        };
        let popup = self.popups().any() || self.modal_open();
        let (taken, out) = self.rx.page_ptr.route.route(input, at, popup);
        if !active { return false; }
        self.rx.page_ptr.point = point;
        for o in out {
            match o {
                li::PtrOut::Send { page, kind, data, at, held } => {
                    if matches!(page, PageRef::Reader | PageRef::Card(_))
                        && matches!(kind, MouseKind::Down(_) | MouseKind::Double(_) | MouseKind::Wheel | MouseKind::HWheel)
                    {
                        self.engage_reader();
                    }
                    self.send_page(cx, page, kind, data, at, held);
                }
                li::PtrOut::Cursor(page) => if let Some(w) = self.page_web(page) { w.show_page_cursor(cx); },
                // into a page from the window: the window's hovers and tooltip go, as when the
                // pointer went into a child window
                li::PtrOut::WindowLeave => {
                    self.rx.page_ptr.leaving = true;
                    self.event(cx, Event::PointerLeave);
                    self.rx.page_ptr.leaving = false;
                }
                // the keyboard goes into the page (never in a background test window)
                li::PtrOut::Focus(page) => if !self.background {
                    if let Some(w) = self.page_web(page) { w.focus(true); }
                },
            }
        }
        taken
    }

    /// Whether a key/text event should be routed to the focused Servo page rather than
    /// handled directly by the window (false while replaying a `WebEvent::Key` or while a
    /// popup/modal covers the window).
    #[cfg(feature = "servo-reader")]
    pub(super) fn servo_key_intercepts(&self, over: bool) -> bool {
        !self.rx.web_key_replay && !over
    }

    /// Classifies how a window key press is routed when a Servo page has keyboard focus:
    /// `None` means bypass Servo routing and let `Shell::event` handle the shortcut directly.
    #[cfg(feature = "servo-reader")]
    pub(super) fn route_key_for_servo(
        &self,
        key: &KeyPress,
        over: bool,
        has_keyed_servo: bool,
    ) -> Option<webview::servo::ServoKeyAction> {
        if !has_keyed_servo || !self.servo_key_intercepts(over) {
            return None;
        }
        Some(webview::servo::classify_key(key))
    }

    /// Releases keyboard focus from every Servo page (reader and conversation cards).
    #[cfg(feature = "servo-reader")]
    pub(super) fn blur_servo_pages(&mut self) {
        let mut blurred = false;
        if let Some(w) = self.web.as_ref().filter(|w| w.servo_has_keyboard()) {
            w.focus(false);
            blurred = true;
        }
        for (_, w) in self.tagged_card_webs() {
            if w.servo_has_keyboard() {
                w.focus(false);
                blurred = true;
            }
        }
        if blurred {
            self.rx.web_focus = false;
        }
    }

    /// The keyboard of a Servo page (`MDMAIL_WEBVIEW=servo`): such a page has no window of its
    /// own, so the window's keys and typed text go to the shown page that has the keyboard, the
    /// window's own shortcuts coming back as they do from a WebView2 page (`MailWeb::servo_key`).
    /// A press anywhere but on that page takes its keyboard back to the window, as a click out
    /// of a WebView2 page does; a popup over the pages takes it too (`window/page_keys.rs`).
    /// True when the event was a page's.
    #[cfg(feature = "servo-reader")]
    pub(super) fn servo_keys(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.rx.web_key_replay || !webview::servo_pages() { return false; }
        // (an attachment's preview over the reader takes the keys as a popup does)
        let over = self.popups().any() || self.modal_open() || self.files_has_preview();
        match event {
            Event::Key(k) => self.servo_key_target(
                k, over, self.keyed_servo(), self.web.as_ref().is_some_and(MailWeb::servo_has_keyboard),
                self.selected_servo_card(),
            ).and_then(|page| self.page_web(page)).is_some_and(|w| w.servo_key(k)),
            Event::Text(t) if self.servo_key_intercepts(over) => self.keyed_servo()
                .and_then(|page| self.page_web(page)).is_some_and(|w| w.servo_text(t)),
            Event::Press { .. } => {
                let point = popup::event_point(event, self.pointer).unwrap_or(self.pointer);
                let at = if webview::layers_active() { self.page_at(cx, point.0, point.1) } else { None };
                let mut out = false;
                if at != Some(PageRef::Reader) {
                    if let Some(w) = self.web.as_ref().filter(|w| w.servo_has_keyboard()) { w.focus(false); out = true; }
                }
                for (tag, w) in self.tagged_card_webs() {
                    if at == Some(PageRef::Card(tag)) { continue; }
                    if w.servo_has_keyboard() { w.focus(false); out = true; }
                }
                if out { self.rx.web_focus = false; }
                false
            }
            _ => false,
        }
    }

    /// Servo finished bounded off-UI-thread initialization (`servo::warm_up` / `begin_engine_init`):
    /// NEVER replaces a reader or card that is currently showing (no mid-reading migration).
    /// Only wakes a plain-text reader that had no system webview available while Servo was
    /// transiently starting (Linux Servo-only or Wayland); otherwise Servo takes over on the
    /// next message or conversation opened (`upgrade_reader_to_servo_on_open`).
    #[cfg(feature = "servo-reader")]
    pub(crate) fn servo_init_ready(&mut self, cx: &mut Cx<'_, Msg>) {
        if !webview::servo_ready() { return; }
        #[cfg(windows)]
        if self.rx.web_start.is_some() { return; }
        if self.web.is_none() && self.reader.is_ready() && !self.reader.html {
            self.reader_resume_html(cx);
        } else {
            cx.request_redraw_all();
        }
    }

    /// Called only when opening a different message (`open_message_in`): if Servo finished
    /// initializing while an earlier message was read in the system engine, retire the old
    /// system reader and card views now so the newly opened message/conversation uses Servo.
    #[cfg(feature = "servo-reader")]
    pub(super) fn upgrade_reader_to_servo_on_open(&mut self, cx: &mut Cx<'_, Msg>) {
        if !webview::servo_ready() { return; }
        let mut changed = false;
        #[cfg(windows)]
        if self.rx.web_start.take().is_some() {
            self.timers.cancel(Timer::WebStart);
            self.status.clear_answered(super::reading::SLOW_WEB_START, 0);
            changed = true;
        }
        if self.web.as_ref().is_some_and(|w| !w.is_servo()) {
            if let Some(w) = self.web.take() { w.forget(cx); }
            self.rx.web_gen = webview::next_reader_gen();
            self.rx.shell_ready = false;
            self.rx.place = None;
            self.rx.page_on = None;
            self.rx.page_next = None;
            self.rx.web_focus = false;
            self.rx.page_keys = Default::default();
            self.reader.html = false;
            changed = true;
        }
        if self.release_non_servo_cards(cx) {
            changed = true;
        }
        if changed {
            self.rx.page_ptr = PagePointer::default();
        }
    }

    /// Servo stopped (a page crashed): every Servo page goes, and the pages are made again with
    /// the system engine: the open message's at once (its text shows while WebView2 starts), the
    /// cards' when they are next shown.
    #[cfg(feature = "servo-reader")]
    pub(crate) fn servo_check(&mut self, cx: &mut Cx<'_, Msg>) {
        if webview::servo_pages() { return; }
        let keyed = self.web.iter().chain(self.card_webs()).any(|w| w.is_servo() && w.servo_has_keyboard());
        if keyed {
            self.rx.web_focus = false;
            self.rx.page_keys = Default::default();
        }
        let mut any = false;
        if self.web.as_ref().is_some_and(MailWeb::is_servo) {
            if let Some(w) = self.web.take() { w.forget(cx); }
            self.rx.web_gen = webview::next_reader_gen();
            self.rx.shell_ready = false;
            self.rx.place = None;
            self.rx.page_on = None;
            self.rx.page_next = None;
            self.reader.html = false;
            self.reader_resume_html(cx);
            any = true;
        }
        if self.card_webs().any(MailWeb::is_servo) { any |= self.release_layered_cards(cx); }
        // Clear any off-screen Servo-suspended placeholders so cards beyond WebView2's POOL_MAX
        // render fallback text instead of staying as permanent skeletons (SMEM-13).
        any |= self.clear_suspended_card_pages();
        if any {
            self.rx.page_ptr = PagePointer::default();
            self.status = status::Status::warning("The Servo message engine stopped, so messages use the system engine until mdmail restarts.");
            cx.request_redraw_all();
        }
    }

    /// The shown Servo page that has the keyboard.
    #[cfg(feature = "servo-reader")]
    fn keyed_servo(&self) -> Option<PageRef> {
        self.shown_pages().into_iter().map(|(r, _)| r)
            .find(|&r| self.page_web(r).is_some_and(MailWeb::servo_has_keyboard))
    }

    /// Scrolling a conversation parks secondary cards but hides the main page. Both can
    /// retain keyboard focus and a DOM selection. Only Copy can reach them offscreen.
    #[cfg(feature = "servo-reader")]
    fn servo_key_target(
        &self, key: &KeyPress, over: bool, shown: Option<PageRef>, main_keyed: bool, selected_card: Option<u32>,
    ) -> Option<PageRef> {
        let focused = shown.is_some() || main_keyed || selected_card.is_some();
        let action = self.route_key_for_servo(key, over, focused)?;
        if shown.is_some() || !matches!(action, webview::servo::ServoKeyAction::Copy) { return shown; }
        let conv = self.reader.conv.as_ref()?;
        if self.signing_out || !self.reader_shown() { return None; }
        if main_keyed && self.rx.place == Some(webview::Place::Hidden) && self.rx.shell_ready
            && self.reader.html && self.reader.is_ready() && conv.is_open(conv.main) && !conv.is_folded(conv.main)
        {
            return Some(PageRef::Reader);
        }
        selected_card.map(PageRef::Card)
    }

    /// The card page tag currently holding a pointer press (e.g. while dragging a selection).
    pub(super) fn card_pointer_held(&self) -> Option<u32> {
        match self.rx.page_ptr.route.held() {
            Some(PageRef::Card(tag)) => Some(tag),
            _ => None,
        }
    }

    /// For the automation's `reader` probe: whether the pages are layers, the pages shown and
    /// their slots, where the pointer is among them, and what the last frame drew over them.
    pub(super) fn layers_state(&self) -> Value {
        let pages: Vec<Value> = self.shown_pages().into_iter().map(|(r, s)| json!({"page": format!("{r:?}"), "slot": [s.x, s.y, s.w, s.h]})).collect();
        #[cfg(windows)]
        let (mode, holds, keyboard_wait) = (
            webview::win_layer::status(),
            webview::win_layer::holds(),
            webview::win_layer::keyboard_wait().map(|(ms, n)| json!({"ms": ms, "new_windows": n})),
        );
        #[cfg(not(windows))]
        let (mode, holds, keyboard_wait) = (
            if webview::layers_active() { "layers".to_string() } else { "windowed".to_string() },
            (0u64, 0u64, 0u64),
            Option::<Value>::None,
        );
        json!({
            "mode": mode,
            "servo": webview::servo_status(),
            "reader_layered": self.web.as_ref().is_some_and(MailWeb::layered),
            "pages": pages,
            "over": self.rx.page_ptr.route.over().map(|r| format!("{r:?}")),
            "held": self.rx.page_ptr.route.held().map(|r| format!("{r:?}")),
            "window_buttons": self.rx.page_ptr.route.win_buttons(),
            "frames": { "committed": self.rx.page_ptr.frames.committed, "whole": self.rx.page_ptr.frames.whole },
            "holds": holds,
            "keyboard_wait": keyboard_wait,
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
            #[cfg(windows)]
            "give-up" => {
                webview::win_layer::give_up("asked for (automation)");
                self.layers_check(cx);
                "ok".into()
            }
            // the Servo crash fallback in the middle of a session: every Servo page goes and is
            // made again with the system engine
            #[cfg(feature = "servo-reader")]
            "servo-crash" => {
                if webview::servo::stopped("asked for (automation)") {
                    self.servo_check(cx);
                }
                "ok".into()
            }
            _ => "usage: layers state|rebuild|give-up|servo-crash".into(),
        }
    }

    /// The page under the pointer asked for another cursor.
    pub(crate) fn page_cursor_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(r) = self.rx.page_ptr.route.held().or(self.rx.page_ptr.route.over()) else { return };
        if let Some(w) = self.page_web(r) { w.show_page_cursor(cx); }
    }

    /// During the draw, after the content: the open message's page and the conversation's card
    /// pages where they lie (the Files preview's comes with its overlay, `put_files_layer`).
    pub(super) fn put_page_layers(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        if !webview::layers_active() { return; }
        if let Some(w) = self.web.as_ref().filter(|w| w.layered()) {
            let slot = self.reader_page_slot(f).filter(|s| !self.reader.show_still && webview::placement(*s, true, false) == webview::Place::Shown);
            match slot {
                // held while it lays out the next message: at its slot's size already
                Some(s) if self.page_hold_now() => w.size_held(p, s),
                Some(s) => { w.put(cx, p, s); }
                None => {}
            }
        }
        self.put_card_layers(cx, p);
    }

    /// The frame was presented (a repeat too): once it is committed (not held for a page that
    /// paints a larger size: `win_layer::Sizer`), the pages take the sizes their slots got in it.
    pub(super) fn layers_presented(&mut self, cx: &mut Cx<'_, Msg>) {
        if !webview::layers_active() { return; }
        #[cfg(windows)]
        {
            webview::win_layer::presented(cx);
            // a page is on screen: the screen reader's flag is read while it is (`layers_timer`)
            self.arm_screen_reader_timer(cx);
        }
        // for the probe: how many frames had layer work, and how many carried the whole frame
        if let Some(f) = cx.last_layer_frame().filter(|f| Some(f.frame) != self.rx.page_ptr.frames.last) {
            let n = &mut self.rx.page_ptr.frames;
            n.last = Some(f.frame);
            n.committed += u64::from(f.committed);
            n.whole += u64::from(f.whole);
        }
    }

    /// The host made its layers again (a lost graphics device or rebuild): every page takes its
    /// new target. A page that cannot turns the layers off and falls back to the system engine.
    pub(super) fn layers_rebuilt(&mut self, cx: &mut Cx<'_, Msg>) {
        let mut failed = None;
        let mut webs: Vec<&MailWeb> = self.web.iter().collect();
        webs.extend(self.card_webs());
        webs.extend(self.files_web());
        for w in webs {
            if let Err(e) = w.reattach(cx) { failed = Some(e); }
        }
        #[cfg(windows)]
        {
            if let Some(e) = failed { webview::win_layer::give_up(&format!("the layers could not be made again: {e}")); }
            self.layers_check(cx);
        }
        #[cfg(all(not(windows), feature = "servo-reader"))]
        if let Some(e) = failed {
            if webview::servo::stopped(&format!("the layers could not be made again: {e}")) {
                self.servo_check(cx);
            }
        }
        cx.request_redraw_all();
    }

    /// Layers were turned off (a layer failed, or a screen reader started): every page that is
    /// still a layer goes, and is made again as a windowed page when it is next needed.
    #[cfg(windows)]
    pub(crate) fn layers_check(&mut self, cx: &mut Cx<'_, Msg>) {
        if webview::win_layer::wanted() { return; }
        // the keyboard comes out of a reader or card page that goes (a screen reader started
        // while it was in a message), and no popup gives it back to the page made in its place
        let keyed: Vec<&MailWeb> = self.web.iter().chain(self.card_webs()).filter(|w| w.layered() && w.has_keyboard()).collect();
        if !keyed.is_empty() {
            for w in keyed { w.focus(false); }
            self.rx.web_focus = false;
            self.rx.page_keys = Default::default();
        }
        let mut any = false;
        if self.web.as_ref().is_some_and(MailWeb::layered) {
            if let Some(w) = self.web.take() { w.forget(cx); }
            self.rx.web_gen = webview::next_reader_gen();
            self.rx.shell_ready = false;
            self.rx.place = None;
            if self.reader.html && self.reader.is_ready() {
                if self.web_ok(cx) { self.show_page(); } else {
                    // no windowed page could be made: the message's text shows
                    self.reader.html = false;
                    self.reader.web_waiting = false;
                    self.reader.web_fresh = false;
                }
            }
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
    #[cfg(windows)]
    pub(super) fn layers_screen_reader(&mut self, cx: &mut Cx<'_, Msg>) {
        if webview::layers_active() && !webview::win_layer::forced() && webview::win_layer::screen_reader() {
            webview::win_layer::give_up("a screen reader started");
            self.layers_check(cx);
        }
    }

    /// The screen reader's timer: a reader started while the window has the keyboard sends the
    /// window nothing (the toolkit passes no `WM_SETTINGCHANGE` on), so while the pages are
    /// layers the system's flag is read every [`SCREEN_READER_EVERY`]. True when `name` is it.
    #[cfg(windows)]
    pub(super) fn layers_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if name == webview::win_layer::HOLD_TIMER { webview::win_layer::hold_timer(cx); return true; }
        if name != SCREEN_READER_TIMER { return false; }
        self.rx.page_ptr.reader_timer = false;
        self.layers_screen_reader(cx);
        self.arm_screen_reader_timer(cx);
        true
    }

    #[cfg(feature = "servo-reader")]
    pub(super) fn servo_idle_fired(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if name != SERVO_IDLE_TIMER { return false; }
        if std::mem::take(&mut self.rx.page_ptr.servo_idle_timer) {
            self.release_idle_servo_reader(cx);
        }
        true
    }

    /// Arms or cancels the idle release timer for a hidden main Servo view (plain-text view or
    /// another rail view): keeps warm reveals instant during active reading while reclaiming
    /// memory after [`SERVO_IDLE_AFTER`] of idle.
    #[cfg(feature = "servo-reader")]
    pub(super) fn update_servo_idle_timer(&mut self, cx: &mut Cx<'_, Msg>, hidden: bool) {
        let should_arm = hidden && self.web.as_ref().is_some_and(MailWeb::is_servo)
            && !self.reader.html && self.reader.conv.is_none();
        if should_arm {
            if !self.rx.page_ptr.servo_idle_timer {
                self.rx.page_ptr.servo_idle_timer = true;
                cx.timer_at(SERVO_IDLE_TIMER, cx.now() + SERVO_IDLE_AFTER);
            }
        } else {
            self.rx.page_ptr.servo_idle_timer = false;
        }
    }

    #[cfg(feature = "servo-reader")]
    fn release_idle_servo_reader(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.reader.html || self.reader.conv.is_some() || self.rx.place != Some(webview::Place::Hidden) {
            return;
        }
        if self.web.as_ref().is_some_and(MailWeb::is_servo) {
            if let Some(w) = self.web.take() { w.forget(cx); }
            self.rx.shell_ready = false;
            self.rx.place = None;
            self.rx.page_on = None;
            self.rx.page_next = None;
            self.rx.web_gen = webview::next_reader_gen();
            self.rx.cards.main_page_replaced();
        }
    }

    /// Armed only while a page shows in a window that is on screen: with no page shown (another
    /// view, nothing open) or the window minimised or in the tray it stops, and the next frame
    /// that shows a page arms it again. (A focus coming back reads the flag at once: `event`.)
    #[cfg(windows)]
    fn arm_screen_reader_timer(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.rx.page_ptr.reader_timer || !webview::layers_active() || webview::win_layer::forced() { return; }
        if !screen_reader_watch(!self.shown_pages().is_empty(), cx.hidden(), cx.window().is_minimized() == Some(true)) { return; }
        self.rx.page_ptr.reader_timer = true;
        cx.timer_at(SCREEN_READER_TIMER, cx.now() + SCREEN_READER_EVERY);
    }
}

/// Whether the screen reader's flag is read every [`SCREEN_READER_EVERY`]: while a page shows
/// in a window on screen.
#[cfg(any(windows, test))]
fn screen_reader_watch(page_shown: bool, hidden: bool, minimised: bool) -> bool { page_shown && !hidden && !minimised }

#[cfg(test)]
mod tests {
    #[test]
    fn the_screen_reader_poll_runs_only_while_a_page_shows() {
        assert!(super::screen_reader_watch(true, false, false));
        assert!(!super::screen_reader_watch(false, false, false), "no page shown");
        assert!(!super::screen_reader_watch(true, true, false), "in the tray");
        assert!(!super::screen_reader_watch(true, false, true), "minimised");
    }

    /// SL-11 regression: overlay parking is computed from the backends actually visible in the
    /// active view, not solely from the global `layers_active()` flag.
    #[test]
    fn overlay_parking_tracks_visible_non_layered_backends() {
        use crate::ui::window::reading::overlays_needed_for_visible_backends as need;
        // Global layers off: always compute overlays.
        assert!(need(false, false, false, true, false, false));
        // Layers active globally, all visible mail views layered: no parking needed.
        assert!(!need(true, false, false, true, false, false));
        // Layers active globally, but reader fell back to non-layered system engine: MUST park!
        assert!(need(true, false, false, true, true, false));
        // Layers active globally, reader layered but a visible card is non-layered: MUST park!
        assert!(need(true, false, false, true, false, true));
        // Layers active globally, Files pane with non-layered preview: MUST park!
        assert!(need(true, true, true, false, false, false));
        // Layers active globally, Files pane with layered preview: no parking needed.
        assert!(!need(true, true, false, false, true, true));
        // Layers active globally, other pane (e.g. Settings): no webviews visible.
        assert!(!need(true, false, true, false, true, true));
    }

    /// SL-16 regression: queued `WebEvent`s from a retired reader generation are dropped
    /// while current-generation and untagged (`0`) events continue through.
    #[test]
    fn retired_reader_generation_events_are_dropped() {
        use crate::ui::window::reading::web_event_accepts_gen;
        assert!(web_event_accepts_gen(5, 5), "current reader generation accepted");
        assert!(web_event_accepts_gen(5, 0), "untagged synthetic/automation event accepted");
        assert!(!web_event_accepts_gen(5, 4), "stale retired reader generation dropped");
        assert!(!web_event_accepts_gen(5, 6), "mismatched future generation dropped");
    }

    #[cfg(feature = "servo-reader")]
    #[test]
    fn copy_follows_focus_across_the_conversation_viewport() {
        use super::{PageRef, Session, Shell, webview};
        use crate::ui::{reader_pane::Shown, thread_view::Conv, window::thread_web::cards_of};
        use mdshared_ui::{host::KeyPress, keys::{KeyName, Mods}};
        use serde_json::json;

        let mut shell = Shell::new(true);
        shell.session = Session::Demo { account: 0 };
        shell.reading = true;
        let (cards, main) = cards_of("a", &[json!({"id":"a"}), json!({"id":"b"})]);
        shell.reader.conv = Some(Conv::new(cards, &main));
        shell.reader.shown = Shown::Ready;
        shell.reader.html = true;
        shell.rx.shell_ready = true;
        shell.rx.place = Some(webview::Place::Hidden);
        let key = |ctrl| KeyPress {
            name: Some(KeyName::Char('c')), mods: Mods { ctrl, ..Mods::default() }, text: None, repeat: false,
        };
        let copy = key(true);
        let ordinary = key(false);
        // Supply the focus and placement observations normally read from native views.
        for (main, card, page) in [(true, None, PageRef::Reader), (false, Some(7), PageRef::Card(7))] {
            assert_eq!(shell.servo_key_target(&copy, false, None, main, card), Some(page));
            assert_eq!(shell.servo_key_target(&ordinary, false, None, main, card), None);
            assert_eq!(shell.servo_key_target(&ordinary, false, Some(page), main, card), Some(page));
            assert_eq!(shell.servo_key_target(&copy, true, None, main, card), None);
            shell.run_with_web_key_replay(|sh| assert_eq!(sh.servo_key_target(&copy, false, None, main, card), None));
        }
        assert_eq!(shell.servo_key_target(&copy, false, None, false, None), None);
        shell.signing_out = true;
        assert_eq!(shell.servo_key_target(&copy, false, None, true, None), None);
        shell.signing_out = false;
        shell.reader.conv = None;
        assert_eq!(shell.servo_key_target(&copy, false, None, true, None), None);
        assert_eq!(shell.servo_key_target(&copy, false, None, false, Some(7)), None);
    }

    /// SL-01/SM-01 regression: a shortcut pressed while a Servo page has keyboard focus
    /// (accelerator such as Ctrl+F / Ctrl+K / Escape, or a single-key shortcut bounced back
    /// from the shell as `WebEvent::Key`) must bypass `servo_keys` when replayed into
    /// `Shell::event` and fire the app command exactly once rather than looping forever.
    #[cfg(feature = "servo-reader")]
    #[test]
    fn servo_shortcuts_dispatch_once_without_looping() {
        use std::collections::VecDeque;
        use mdshared_ui::host::KeyPress;
        use mdshared_ui::keys::{KeyName, Mods};
        use crate::shortcuts::{self, Action, Place};
        use crate::ui::webview::{self, servo::ServoKeyAction, WebEvent};
        use crate::ui::window::{reading::replay_web_key_press, Shell};

        let mut shell = Shell::new(true);

        // Drives the real Shell::route_key_for_servo (called by Shell::servo_keys) ->
        // WebEvent::Key -> replay_web_key_press + Shell::run_with_web_key_replay ->
        // shortcuts::resolve_key chain while a Servo page continuously holds keyboard focus.
        let run_press = |shell: &mut Shell, initial: KeyPress, page_ipc: Option<&str>| -> Vec<(KeyPress, Action)> {
            let mut web_events: VecDeque<WebEvent> = VecDeque::new();
            let mut app_commands: Vec<(KeyPress, Action)> = Vec::new();
            let mut pending_shell_events: VecDeque<(KeyPress, bool)> = VecDeque::from([(initial, false)]);
            let mut steps = 0usize;

            while let Some((press, is_replay)) = pending_shell_events.pop_front() {
                steps += 1;
                assert!(steps <= 8, "shortcut looped back into Servo instead of executing once");
                let mut dispatch_event = |sh: &mut Shell, k: KeyPress| {
                    match sh.route_key_for_servo(&k, false, true) {
                        Some(ServoKeyAction::Accelerator { name, mods, repeat }) => {
                            web_events.push_back(WebEvent::Key { name, mods, repeat });
                        }
                        Some(ServoKeyAction::Copy) => {}
                        Some(ServoKeyAction::Page) => {
                            // Page shell JS intercepts single-key shortcuts and posts `key:` via IPC.
                            if let Some(spec) = page_ipc {
                                let ev = webview::page_key(spec).expect("valid shell page_key");
                                web_events.push_back(ev);
                            }
                        }
                        None => {
                            // Bypassed Servo routing: reaches Shell::event -> shortcuts::resolve_key.
                            let action = k.name.as_ref().map_or(Action::Pass, |name| {
                                shortcuts::resolve_key(Place::Mail, sh.key_ctx(), name, k.mods)
                            });
                            app_commands.push((k, action));
                        }
                    }
                };

                if is_replay {
                    shell.run_with_web_key_replay(|sh| dispatch_event(sh, press));
                } else {
                    dispatch_event(shell, press);
                }

                // Drain queued WebEvent::Key deliveries (exact replay_web_key_press used by Shell::web_event).
                while let Some(ev) = web_events.pop_front() {
                    if let WebEvent::Key { name, mods, repeat } = ev {
                        pending_shell_events.push_back((replay_web_key_press(name, mods, repeat), true));
                    }
                }
            }
            assert!(!shell.rx.web_key_replay, "replay flag must reset after dispatch");
            app_commands
        };

        let ctrl = Mods { ctrl: true, ..Mods::default() };

        // 1. Ctrl+F (accelerator -> FocusSearch)
        let cmds = run_press(
            &mut shell,
            KeyPress { name: Some(KeyName::Char('f')), mods: ctrl, text: None, repeat: false },
            None,
        );
        assert_eq!(cmds.len(), 1, "Ctrl+F must dispatch exactly one command");
        assert_eq!(cmds[0].0.name, Some(KeyName::Char('f')));
        assert_eq!(cmds[0].0.mods, ctrl);
        assert_eq!(cmds[0].1, Action::FocusSearch);

        // 2. Ctrl+K (accelerator -> Palette)
        let cmds = run_press(
            &mut shell,
            KeyPress { name: Some(KeyName::Char('k')), mods: ctrl, text: None, repeat: false },
            None,
        );
        assert_eq!(cmds.len(), 1, "Ctrl+K must dispatch exactly one command");
        assert_eq!(cmds[0].0.name, Some(KeyName::Char('k')));
        assert_eq!(cmds[0].0.mods, ctrl);
        assert_eq!(cmds[0].1, Action::Palette);

        // 3. Escape (accelerator -> Shell::key Escape handler)
        let cmds = run_press(
            &mut shell,
            KeyPress { name: Some(KeyName::Escape), mods: Mods::default(), text: None, repeat: false },
            None,
        );
        assert_eq!(cmds.len(), 1, "Escape must dispatch exactly one command");
        assert_eq!(cmds[0].0.name, Some(KeyName::Escape));
        assert_eq!(cmds[0].0.mods, Mods::default());

        // 4. Single-key shortcut (`j`, forwarded to Servo page -> shell posts `|j` -> WebEvent::Key -> Move(1))
        let cmds = run_press(
            &mut shell,
            KeyPress { name: Some(KeyName::Char('j')), mods: Mods::default(), text: Some("j".into()), repeat: false },
            Some("|j"),
        );
        assert_eq!(cmds.len(), 1, "single-key shortcut must dispatch exactly one command");
        assert_eq!(cmds[0].0.name, Some(KeyName::Char('j')));
        assert_eq!(cmds[0].0.mods, Mods::default());
        assert_eq!(cmds[0].0.text.as_deref(), Some("j"));
        assert_eq!(cmds[0].1, Action::Move(1));
    }
}
