//! Detachable composer window (`docs/mockups/fx-compose-window.html`): moves the single active
//! draft into a top-level window of its own so another message can stay open beside it, and docks
//! it back under the message (or in the main content area) with Put back.
//!
//! One draft throughout: `Shell::composer`, its `TextArea` / `RichBody` selection and undo steps,
//! `compose` state, attachments, and `autosave` stay untouched in place while only the window
//! presenting them changes.

use super::*;
use crate::ui::composer::{self, Fld, Part as CPart};
use crate::ui::layout::{self, ComposeWindow, MonitorWork, ResolvedCompose};
use mdshared_ui::chrome::{self, WinButton, TITLE_H};
use mdshared_ui::controls::button;
use mdshared_ui::gfx::{mix, Face, Painter, Rect};
use mdshared_ui::host::{Button, Cx, Event};
use mdshared_ui::keys::KeyName;
use mdshared_ui::tooltip::{Over, Tooltip};
use std::time::{Duration, Instant};

/// Duration of the brief accent ring shown when the draft pops out or is raised from the dock chip.
const FLASH_DURATION: Duration = Duration::from_millis(1100);
/// Small titlebar button height (Put back, AI).
const BAR_BTN_H: f32 = 28.0;

/// Interactive parts of the popped-out window's own title row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PopoutHit {
    Title,
    Caption(WinButton),
    PutBack,
    Ai,
}

/// Laid-out rectangles of the popped-out window's 40 px title row.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PopoutTitle {
    pub bar: Rect,
    pub tab: Rect,
    pub subject: Rect,
    pub ai: Option<Rect>,
    pub put_back: Rect,
    pub put_back_labeled: bool,
    pub captions: Vec<(WinButton, Rect)>,
    pub body: Rect,
}

impl PopoutTitle {
    pub(super) fn layout(p: &mut Painter, m: &Metrics, w: f32, h: f32, title: &str, has_ai: bool) -> Self {
        let bar = Rect::new(0.0, 0.0, w.max(0.0), TITLE_H);
        let body = Rect::new(0.0, TITLE_H, w.max(0.0), (h - TITLE_H).max(0.0));
        let mut captions = Vec::new();
        let mut right = w;
        if !chrome::NATIVE_FRAME {
            for (n, btn) in [(0, WinButton::Close), (1, WinButton::Max), (2, WinButton::Min)] {
                let r = chrome::win_button_rect(w, n);
                captions.push((btn, r));
                right = right.min(r.x);
            }
        }
        let by = ((TITLE_H - BAR_BTN_H) / 2.0).round();
        let tab_x = if chrome::NATIVE_FRAME { chrome::TABS_LEFT } else { 38.0 };
        let title_w = p.measure(Face::Semibold, m.text_small, title).ceil();
        let natural_tab_w = (12.0 + 16.0 + 6.0 + title_w + 14.0).clamp(96.0, 196.0);

        let pb_label_w = p.measure(Face::Ui, m.text_small, "Put back").ceil();
        let pb_full_w = 8.0 + 14.0 + 6.0 + pb_label_w + 10.0;
        let ai_w = if has_ai { 40.0 + 4.0 } else { 0.0 };

        let avail_after_tab = right - 8.0 - tab_x - natural_tab_w - 8.0;
        let put_back_labeled = avail_after_tab >= pb_full_w + ai_w;
        let pb_w = if put_back_labeled { pb_full_w } else { BAR_BTN_H };
        let put_back = Rect::new((right - 8.0 - pb_w).max(tab_x + 48.0), by, pb_w, BAR_BTN_H);

        let mut left_of_controls = put_back.x;
        let ai = if has_ai {
            let aw = 40.0;
            let ar = Rect::new((left_of_controls - 4.0 - aw).max(tab_x + 48.0), by, aw, BAR_BTN_H);
            left_of_controls = ar.x;
            Some(ar)
        } else {
            None
        };

        let max_tab_w = (left_of_controls - 8.0 - tab_x).max(48.0);
        let tab_w = natural_tab_w.min(max_tab_w);
        let tab = Rect::new(tab_x, 6.0, tab_w, TITLE_H - 6.0);

        let sx = tab.right() + 10.0;
        let sw = (left_of_controls - 10.0 - sx).max(0.0);
        let subject = if sw >= 24.0 { Rect::new(sx, 0.0, sw, TITLE_H) } else { Rect::default() };

        Self { bar, tab, subject, ai, put_back, put_back_labeled, captions, body }
    }

    pub(super) fn hit(&self, x: f32, y: f32) -> Option<PopoutHit> {
        if !self.bar.contains(x, y) { return None; }
        for &(btn, r) in &self.captions {
            if r.contains(x, y) { return Some(PopoutHit::Caption(btn)); }
        }
        if self.put_back.contains(x, y) { return Some(PopoutHit::PutBack); }
        if self.ai.is_some_and(|r| r.contains(x, y)) { return Some(PopoutHit::Ai); }
        Some(PopoutHit::Title)
    }

    pub(super) fn max_button(&self) -> Option<Rect> {
        self.captions.iter().find(|(b, _)| *b == WinButton::Max).map(|(_, r)| *r)
    }
}

/// Live save/status note shown on the main window's dock chip for the popped-out draft.
pub(super) fn popout_chip_note(c: &composer::Composer, uploading: usize) -> (String, bool) {
    if uploading > 0 { return ("Uploading\u{2026}".into(), false); }
    if c.busy == Some("Saving\u{2026}") || crate::autosave::in_flight() { return ("Saving\u{2026}".into(), false); }
    if let Some(b) = c.busy { return (b.to_string(), false); }
    if c.recovery_failed { return ("Not saved".into(), true); }
    if c.note_error && !c.note.is_empty() { return (c.note.clone(), true); }
    if c.save_error && !c.save_note.is_empty() { return (c.save_note.clone(), true); }
    (c.save_note.clone(), false)
}

/// Tooltip for Put back, matching whether the draft answers a message and whether the main window is closed.
pub(super) fn put_back_tip(inline: bool, main_closed: bool) -> String {
    match (inline, main_closed) {
        (true, true) => "Reopen the main window and put the reply back under its message".into(),
        (true, false) => "Put the reply back under its message".into(),
        (false, true) => "Reopen the main window and put the draft back".into(),
        (false, false) => "Put the draft back in the main window".into(),
    }
}

/// OS window title for the popped-out draft.
pub(super) fn window_title(title: &str, subject: &str) -> String {
    let s = subject.trim();
    if s.is_empty() { format!("{title} \u{2014} mdmail") } else { format!("{s} \u{2014} {title} \u{2014} mdmail") }
}

/// Focus inside the popped-out compose window: either a titlebar control or a composer/overlay stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PopoutFocus {
    PutBack,
    Ai,
    Shell(Fid),
}

/// Originating mail context captured when a draft pops out, so Put back can restore the account,
/// folder and answered message even if the user browsed elsewhere or narrowed the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PopoutOrigin {
    pub account_login: Option<String>,
    pub folder: Option<String>,
    pub message_id: String,
}

/// Windows sends the popout WM_MOUSEMOVE / WM_NCMOUSEMOVE on its own when the pointer did not
/// move (a window opening or closing under it, among other times). Only a move to a new place is
/// passed on as a pointer move: a repeat would put an open menu's highlight back under the
/// pointer (none, beside the rows) and lose the row Down lit, so Enter chose nothing. The main
/// window gets the same from winit, which drops such repeats too (and, like it, the last place is
/// kept across a leave). True when `at` (client device pixels) differs from the last one, which
/// it remembers.
#[cfg(any(windows, test))]
fn fresh_pointer_move(last: &mut Option<(i32, i32)>, at: (i32, i32)) -> bool {
    last.replace(at) != Some(at)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TestPopoutNative {
    Headless,
    Fail,
}

#[cfg(test)]
thread_local! {
    static TEST_POPOUT_NATIVE: std::cell::Cell<TestPopoutNative> = const { std::cell::Cell::new(TestPopoutNative::Headless) };
}

#[cfg(test)]
pub(super) fn set_test_popout_native(mode: TestPopoutNative) {
    TEST_POPOUT_NATIVE.with(|m| m.set(mode));
}

/// State of the popped-out composer window (when active, `Shell::composer` is rendered here rather
/// than in the main window).
pub(super) struct PopoutState {
    pub size: (f32, f32),
    pub scale: f32,
    pub maximized: bool,
    pub minimized: bool,
    pub focused: bool,
    pub pointer: (f32, f32),
    pub title_hover: Option<PopoutHit>,
    pub title_pressed: Option<PopoutHit>,
    pub comp_hover: Option<Target>,
    pub comp_pressed: Option<Target>,
    pub focus: PopoutFocus,
    pub ring_visible: bool,
    pub title_layout: PopoutTitle,
    pub flash_until: Option<Instant>,
    pub tooltip: Tooltip<String>,
    pub dirty: bool,
    pub placement: ComposeWindow,
    pub origin: PopoutOrigin,
    pub draft_gen: u64,
    pub os_title: String,
    pub dark_applied: bool,
    pub caret: Option<Rect>,
    #[cfg(windows)]
    native: Option<win32::NativeWin>,
}

impl PopoutState {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        placement: ComposeWindow, scale: f32, dark: bool, focus: Fid,
        origin: PopoutOrigin, draft_gen: u64, now: Instant, animate: bool,
    ) -> Self {
        Self {
            size: (placement.w, placement.h),
            scale: if scale.is_finite() && scale > 0.0 { scale } else { 1.0 },
            maximized: placement.maximized,
            minimized: false,
            focused: true,
            pointer: popup::AWAY,
            title_hover: None,
            title_pressed: None,
            comp_hover: None,
            comp_pressed: None,
            focus: PopoutFocus::Shell(focus),
            ring_visible: false,
            title_layout: PopoutTitle::default(),
            flash_until: animate.then(|| now + FLASH_DURATION),
            tooltip: Tooltip::new().with_delay(crate::ui::tips::DELAY),
            dirty: true,
            placement,
            origin,
            draft_gen,
            os_title: String::new(),
            dark_applied: dark,
            caret: None,
            #[cfg(windows)]
            native: None,
        }
    }

    pub(super) fn flash(&mut self, now: Instant, animate: bool) {
        if animate { self.flash_until = Some(now + FLASH_DURATION); }
        self.dirty = true;
    }

    pub(super) fn flash_strength(&self, now: Instant) -> f32 {
        let Some(until) = self.flash_until else { return 0.0 };
        if now >= until { return 0.0; }
        let rem = until.saturating_duration_since(now).as_secs_f32() / FLASH_DURATION.as_secs_f32();
        if rem > 0.6 { 1.0 } else { (rem / 0.6).clamp(0.0, 1.0) }
    }
}

impl Shell {
    /// True when the active composer is open in its own window rather than inside the main window.
    pub(super) fn composer_popped_out(&self) -> bool {
        self.composer.is_some() && self.popout.is_some()
    }

    /// True when the active composer is docked inside the main window (inline or full pane).
    pub(super) fn composer_in_main(&self) -> bool {
        self.composer.is_some() && self.popout.is_none()
    }

    /// True when the main window was closed while a draft stayed open in its own window.
    pub(super) fn main_closed_for_popout(&self) -> bool {
        self.main_closed_while_popout || self.desk.hidden
    }

    /// True when `self.menu` belongs to the popped-out compose window.
    pub(super) fn menu_in_popout(&self) -> bool {
        self.menu.is_some() && self.menu_popout && self.composer_popped_out()
    }

    /// True when `self.menu` belongs to the main window.
    pub(super) fn menu_in_main(&self) -> bool {
        self.menu.is_some() && !self.menu_in_popout()
    }

    /// True when `self.fm.ask` is a confirmation dialog belonging to the popped-out composer.
    pub(super) fn ask_in_popout(&self) -> bool {
        self.composer_popped_out() && self.fm.ask.as_ref().is_some_and(|a| a.is_composer())
    }

    /// True when `self.files.picker` belongs to the popped-out composer.
    pub(super) fn picker_in_popout(&self) -> bool {
        self.composer_popped_out() && self.files.picker.is_some()
    }

    /// Marks the popped-out compose window dirty (if open) so it repaints at the end of the turn.
    pub(super) fn mark_popout_dirty(&mut self) {
        if let Some(p) = self.popout.as_mut() { p.dirty = true; }
    }

    /// Moves the open composer into a top-level window of its own (`fx-compose-window.html`).
    /// Keeps the exact same `Composer` (selection, undo stack, autosave, `inline` head for Put back).
    pub(super) fn pop_out_composer(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.composer.is_none() { return; }
        if !composer::popout_supported() {
            self.status = "Pop-out compose windows are not supported on this platform.".as_warning();
            cx.request_redraw_all();
            return;
        }
        if self.composer_popped_out() {
            return self.raise_popout_window(cx);
        }
        // Clear any transient menu before changing windows so it does not linger in the main window.
        if self.menu.is_some() { self.menu = None; self.menu_popout = false; }
        // Clicking Pop out moves main-window focus onto `CPart::PopOut`, which does not exist in
        // the detached window; restore the last editable focus (field or body) instead.
        let fallback_focus = self.composer.as_ref()
            .and_then(|c| c.last_editable_focus)
            .map(Fid::Comp)
            .unwrap_or(Fid::Comp(CPart::Body));
        let current_focus = match self.focus.focused() {
            Some(Fid::Comp(CPart::PopOut | CPart::Close | CPart::More)) | None => fallback_focus,
            Some(f @ (Fid::Comp(_) | Fid::Files | Fid::Writing(_) | Fid::WritingCard)) => f,
            _ => fallback_focus,
        };
        let resolved = self.compute_popout_placement(cx);
        let animate = !self.reduced_motion(cx);
        let (os_title, draft_gen, answered_id) = match self.composer.as_ref() {
            Some(c) => (
                window_title(&c.title, &c.text(Fld::Subject)),
                c.gen,
                c.restore_row_id().unwrap_or_default().to_string(),
            ),
            None => return,
        };
        let login = self.rec_account();
        let origin = PopoutOrigin {
            account_login: (!login.is_empty()).then_some(login),
            folder: self.open.clone(),
            message_id: answered_id,
        };
        let mut state = PopoutState::new(
            resolved.logical.clone(), resolved.scale, self.dark(), current_focus,
            origin, draft_gen, cx.now(), animate,
        );
        state.os_title = os_title;
        #[cfg(test)]
        {
            if TEST_POPOUT_NATIVE.with(|m| m.get()) == TestPopoutNative::Fail {
                self.status = "Could not open a separate compose window.".as_warning();
                cx.request_redraw_all();
                return;
            }
        }
        #[cfg(all(windows, not(test)))]
        {
            if crate::automation::enabled() && std::env::var_os("MDMAIL_TEST_FAIL_POPOUT_NATIVE").is_some() {
                self.status = "Could not open a separate compose window.".as_warning();
                cx.request_redraw_all();
                return;
            }
            let corners = mdshared_ui::corners::Corners::from_setting(
                settings::Settings::load().int("windowCorners", 8) as u8,
            );
            let Some(native) = win32::NativeWin::create(
                &state.os_title, &resolved, draft_gen, self.dark(), corners, self.background,
            ) else {
                self.status = "Could not open a separate compose window.".as_warning();
                cx.request_redraw_all();
                return;
            };
            state.native = Some(native);
        }
        self.popout = Some(state);
        self.comp.restore_answered = None;
        // Main window is free for mail again: move main-window focus off the composer cleanly.
        self.focus.focus(if self.list_shown() { Fid::List } else { Fid::Reader });
        if self.view == RailItem::Mail && self.composer.is_some() {
            // Re-sync reader view in main window (e.g., if it was covered by an inline reply).
            self.selection_changed(cx);
        }
        self.paint_popout_now(cx);
        #[cfg(all(windows, not(test)))]
        if let Some(native) = self.popout.as_mut().and_then(|p| p.native.as_mut()) {
            native.show(self.background, resolved.logical.maximized);
        }
        self.arm_popout_tick(cx);
        cx.request_redraw_all();
    }

    /// Docks the popped-out draft back into the main window (under the message it answers, or in
    /// the main content area for a new message/draft). Reopens the main window if it was closed.
    pub(super) fn put_back_composer(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(popout) = self.popout.as_ref() else { return };
        let fallback_focus = self.composer.as_ref()
            .and_then(|c| c.last_editable_focus)
            .map(Fid::Comp)
            .unwrap_or(Fid::Comp(CPart::Body));
        let restored_focus = match popout.focus {
            PopoutFocus::Shell(Fid::Comp(CPart::PopOut | CPart::Close)) => fallback_focus,
            PopoutFocus::Shell(fid) => fid,
            PopoutFocus::PutBack | PopoutFocus::Ai => fallback_focus,
        };
        let mut origin = popout.origin.clone();
        if origin.message_id.is_empty() {
            if let Some(src) = self.composer.as_ref().and_then(|c| c.restore_row_id()) {
                origin.message_id = src.to_string();
            }
        }
        let draft_gen = popout.draft_gen;
        self.close_popout_host();
        self.menu_popout = false;
        if self.main_closed_while_popout || self.desk.hidden || cx.hidden() {
            self.main_closed_while_popout = false;
            self.show_main(cx);
        }
        self.view = RailItem::Mail;
        self.focus.focus(restored_focus);
        // Decision 3: if replying/forwarding a message (or a reopened reply draft whose original
        // was resolved) and the user browsed elsewhere, restore the originating mail context and
        // locate the message so the draft docks under it again.
        if self.composer.as_ref().is_some_and(|c| c.inline.is_some() || c.source_row_id.is_some())
            && !origin.message_id.is_empty()
        {
            self.restore_answered_context(cx, draft_gen, &origin);
            if self.composer.as_ref().is_some_and(|c| c.inline.is_some()) && self.list_only() {
                self.reading = true;
            }
        }
        self.focus.focus(restored_focus);
        self.timers.cancel(Timer::PopoutTick);
        cx.request_redraw_all();
    }

    /// Selects the answered message `id` in `self.mlist` without stranding the list in check mode
    /// or leaving stale `checks_return` state behind (M4d). Returns true if `id` is currently loaded.
    fn select_answered_row_in_list(&mut self, cx: &mut Cx<'_, Msg>, id: &str) -> bool {
        self.checks_return = None;
        if self.mlist.checks() {
            self.leave_checks(cx);
        }
        self.mlist.select_id(id)
    }

    /// Resolves which sidebar folder to open when restoring an answered message `row_id` whose
    /// server mailboxes (in its own source JMAP account) are `server_boxes`.
    /// - Combined/virtual origin folders (All inboxes, All mail, Unread, Starred) are kept intact.
    /// - Shared-mailbox rows qualify `server_boxes` with their `(login, shared_account)` prefix so
    ///   they open in the shared sidebar tree rather than colliding with personal folders.
    /// - Other-login rows (from a combined mailbox) never open a colliding raw mailbox id on the
    ///   active account.
    fn resolve_restore_folder(
        row_id: &str,
        origin_folder: Option<&str>,
        server_boxes: &[String],
        active_login: &str,
    ) -> Option<String> {
        if server_boxes.is_empty() { return None; }
        if let Some(f) = origin_folder.filter(|f| crate::unified::is_folder(f)) {
            return Some(f.to_string());
        }
        match crate::unified::parse_row(row_id) {
            Some((login, Some(shared_acct), _)) => {
                let qualified: Vec<String> = server_boxes.iter()
                    .map(|b| crate::unified::row_id(login, Some(shared_acct), b))
                    .collect();
                origin_folder
                    .filter(|f| qualified.iter().any(|q| q == f))
                    .map(str::to_owned)
                    .or_else(|| qualified.into_iter().next())
            }
            Some((login, None, _)) if !active_login.is_empty() && login != active_login => {
                Some(crate::unified::FOLDER_ID.to_string())
            }
            Some((_, None, _)) | None => {
                origin_folder
                    .filter(|f| server_boxes.iter().any(|b| b == f))
                    .map(str::to_owned)
                    .or_else(|| server_boxes.first().cloned())
            }
        }
    }

    /// Queries the source JMAP client for the real server id of a qualified or plain `row_id` (M4c).
    fn locate_answered_message(
        source: &jmap::Client,
        row_id: &str,
        origin_folder: Option<&str>,
    ) -> crate::notify::Location {
        let real = crate::unified::real_id(row_id);
        let r = crate::notify::MailRef {
            id: real.to_string(),
            mailbox: origin_folder.map(|f| crate::unified::real_id(f).to_string()),
            account: Some(source.login_key().to_string()),
        };
        crate::desktop::location(source, &r, true)
    }

    /// Restores the originating folder and answered message when putting back a reply/forward.
    /// Finds the message by qualified row id independently of first-page membership (routing
    /// shared-mailbox and combined-mailbox lookups through `row_client()` and `unified::real_id()`),
    /// preserves editor focus, leaves check mode cleanly, checks the draft generation across async
    /// fetches, and handles another account or a moved/deleted original gracefully.
    fn restore_answered_context(&mut self, cx: &mut Cx<'_, Msg>, draft_gen: u64, origin: &PopoutOrigin) {
        let id = origin.message_id.as_str();
        if id.is_empty() { return; }
        let current_login = self.rec_account();
        if let Some(orig_login) = origin.account_login.as_deref() {
            if !current_login.is_empty() && current_login != orig_login {
                self.status = "Draft docked here (the original message belongs to another account).".as_info();
                return;
            }
        }
        if self.reader.guard.current() == Some(id) {
            if self.select_answered_row_in_list(cx, id) {
                self.comp.restore_answered = None;
            } else if mail::has_more() || mail::list_loading() {
                self.comp.restore_answered = Some((draft_gen, id.to_string()));
            }
            // Leaving check mode via `leave_checks()` clears selection while the composer hides
            // the reader, which closes the reader; keep the answered message open for Put back.
            if self.reader.guard.current() != Some(id) {
                self.open_message_with_policy(cx, id, false, false);
            }
            return;
        }
        if self.mlist.index_of(id).is_some() {
            self.restore_answered_row_keeping_focus(cx, draft_gen, id);
            return;
        }
        // Not in the currently loaded rows: locate its current mailbox (cache/demo) or ask its
        // resolved source client asynchronously so messages beyond page 1, in shared mailboxes,
        // or in combined mailboxes (All inboxes) are found on the right account.
        let in_boxes = |m: &serde_json::Value| -> Option<Vec<String>> {
            m["mailboxIds"].as_object().map(|o| {
                o.iter().filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect()
            })
        };
        let known_boxes = if matches!(self.session, Session::Demo { .. }) {
            if self.demo_out.gone.contains(id) {
                Some(Vec::new())
            } else {
                crate::ui::demo::body(id, self.demo_now).as_ref().and_then(in_boxes)
            }
        } else {
            mail::email(id).as_ref().and_then(in_boxes)
        };
        match known_boxes {
            Some(ref boxes) if boxes.is_empty() => {
                self.status = "The original message is no longer available. Draft docked here.".as_info();
            }
            Some(ref boxes) => {
                let folder = Self::resolve_restore_folder(id, origin.folder.as_deref(), boxes, &current_login);
                self.finish_answered_restore_in_folder(cx, draft_gen, id, folder.as_deref());
            }
            None if matches!(self.session, Session::Demo { .. }) => {
                self.status = "The original message is no longer available. Draft docked here.".as_info();
            }
            None => {
                if let Session::Live { client, .. } = &self.session {
                    let active_client = client.clone();
                    let Some(source_client) = self.row_client(id) else {
                        self.status = "The original message's account is no longer connected. Draft docked here.".as_info();
                        return;
                    };
                    let origin_folder = origin.folder.clone();
                    let id_owned = id.to_string();
                    let active_login = current_login;
                    std::thread::spawn(move || {
                        let at = Self::locate_answered_message(&source_client, &id_owned, origin_folder.as_deref());
                        post::hop(move |sh, cx| {
                            if !sh.is_live(&active_client) || !sh.composer_in_main()
                                || sh.composer.as_ref().is_none_or(|k| k.gen != draft_gen)
                            {
                                return;
                            }
                            match at {
                                crate::notify::Location::Gone => {
                                    sh.status = "The original message is no longer available. Draft docked here.".as_info();
                                    cx.request_redraw_all();
                                }
                                crate::notify::Location::In(boxes) => {
                                    let folder = Self::resolve_restore_folder(
                                        &id_owned, origin_folder.as_deref(), &boxes, &active_login,
                                    );
                                    sh.finish_answered_restore_in_folder(cx, draft_gen, &id_owned, folder.as_deref());
                                }
                                crate::notify::Location::Unknown => {
                                    sh.finish_answered_restore_in_folder(cx, draft_gen, &id_owned, origin_folder.as_deref());
                                }
                            }
                        });
                    });
                } else {
                    self.finish_answered_restore_in_folder(cx, draft_gen, id, origin.folder.as_deref());
                }
            }
        }
    }

    /// Switches to `folder` (if provided and not already open unfiltered) and opens/tracks the
    /// answered message by id without stealing focus from the docked draft.
    fn finish_answered_restore_in_folder(&mut self, cx: &mut Cx<'_, Msg>, draft_gen: u64, id: &str, folder: Option<&str>) {
        if !self.composer_in_main() || self.composer.as_ref().is_none_or(|k| k.gen != draft_gen) {
            return;
        }
        let saved_focus = self.focus.focused();
        let saved_ring = saved_focus.is_some_and(|f| self.focus.ring_visible(f));
        if let Some(folder) = folder {
            let need_switch = self.open.as_deref() != Some(folder) || self.searching.is_some() || self.tab != Tab::All;
            if need_switch {
                self.searching = None;
                self.search.field_mut().set_text("");
                self.tab = Tab::All;
                self.open_folder(cx, folder);
            }
        }
        self.restore_answered_row_keeping_focus(cx, draft_gen, id);
        if let Some(f) = saved_focus {
            self.focus.focus(f);
            if saved_ring { self.focus.key_used(); } else { self.focus.pointer_used(); }
        }
        cx.request_redraw_all();
    }

    /// Opens the answered message `id` in the reader (independent of first-page list membership),
    /// selects it via `select_answered_row_in_list` (leaving check mode cleanly) when loaded, or
    /// records `comp.restore_answered` so its row is selected when the folder fetch or a later
    /// page arrives — always keeping the composer's keyboard focus.
    fn restore_answered_row_keeping_focus(&mut self, cx: &mut Cx<'_, Msg>, draft_gen: u64, id: &str) {
        if !self.composer_in_main() || self.composer.as_ref().is_none_or(|k| k.gen != draft_gen) {
            return;
        }
        let saved_focus = self.focus.focused();
        let saved_ring = saved_focus.is_some_and(|f| self.focus.ring_visible(f));
        if self.select_answered_row_in_list(cx, id) {
            self.comp.restore_answered = None;
            if self.reader.guard.current() != Some(id) {
                self.open_message_with_policy(cx, id, false, false);
            }
        } else {
            // Message is either waiting for the folder fetch or lives beyond the first loaded page:
            // track `(draft_gen, id)` for row selection once it arrives, and open it by id right now
            // when the folder list is not mid-fetch (or immediately on cached page 1).
            self.comp.restore_answered = Some((draft_gen, id.to_string()));
            if !mail::list_loading() && self.reader.guard.current() != Some(id) {
                self.open_message_with_policy(cx, id, false, false);
            }
        }
        if let Some(f) = saved_focus {
            self.focus.focus(f);
            if saved_ring { self.focus.key_used(); } else { self.focus.pointer_used(); }
        }
    }

    /// Called when a folder's first page, delta sync, or next page lands in `self.mlist`:
    /// completes a pending Put-back answered-message restore only for the matching docked draft
    /// generation and without stealing keyboard focus from the editor or stranding check mode.
    pub(super) fn try_finish_composer_answered_restore(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((draft_gen, id)) = self.comp.restore_answered.clone() else { return };
        if !self.composer_in_main() || self.composer.as_ref().is_none_or(|k| k.gen != draft_gen) {
            self.comp.restore_answered = None;
            return;
        }
        let saved_focus = self.focus.focused();
        let saved_ring = saved_focus.is_some_and(|f| self.focus.ring_visible(f));
        if self.select_answered_row_in_list(cx, &id) {
            if self.reader.guard.current() != Some(id.as_str()) {
                self.open_message_with_policy(cx, &id, false, false);
            }
            self.comp.restore_answered = None;
        } else if !mail::list_loading() && self.reader.guard.current() != Some(id.as_str()) {
            // Folder fetch completed with page 1, but the answered message is on a later page:
            // open it by id in the reader now while keeping `restore_answered` armed for its row.
            self.open_message_with_policy(cx, &id, false, false);
        }
        if let Some(f) = saved_focus {
            self.focus.focus(f);
            if saved_ring { self.focus.key_used(); } else { self.focus.pointer_used(); }
        }
    }

    /// Brings the popped-out compose window to the front (restoring if minimized) and flashes it.
    pub(super) fn raise_popout_window(&mut self, cx: &mut Cx<'_, Msg>) {
        let animate = !self.reduced_motion(cx);
        let now = cx.now();
        let Some(p) = self.popout.as_mut() else { return };
        p.minimized = false;
        p.flash(now, animate);
        #[cfg(windows)]
        if let Some(native) = p.native.as_mut() {
            native.raise(self.background);
        }
        self.paint_popout_now(cx);
        self.arm_popout_tick(cx);
    }

    /// Destroys the popped-out OS window (if open) and saves its placement to `shell.json`.
    pub(super) fn close_popout_host(&mut self) {
        let Some(mut popout) = self.popout.take() else { return };
        #[cfg(windows)]
        if let Some(native) = popout.native.as_mut() {
            if let Some(pl) = native.capture_placement() {
                popout.placement = pl;
            }
            native.destroy();
        }
        self.saved.compose_window = Some(popout.placement);
        if !self.demo { layout::save(&self.saved); }
        self.menu_popout = false;
        self.timers.cancel(Timer::PopoutTick);
    }

    /// Computes initial or remembered placement for the popped-out compose window across monitors
    /// and DPI scales.
    fn compute_popout_placement(&self, cx: &Cx<'_, Msg>) -> ResolvedCompose {
        let (main_phys, main_mon, monitors) = self.desktop_monitors_for_popout(cx);
        layout::resolve_compose_placement(
            self.saved.compose_window.as_ref(),
            main_phys,
            main_mon.as_deref(),
            &monitors,
        )
    }

    fn desktop_monitors_for_popout(&self, cx: &Cx<'_, Msg>) -> (Rect, Option<String>, Vec<MonitorWork>) {
        #[cfg(all(windows, not(test)))]
        if let Some(info) = win32::desktop_monitors_and_main(cx.window(), cx.scale()) {
            return info;
        }
        let scale = if cx.scale().is_finite() && cx.scale() > 0.0 { cx.scale() } else { 1.0 };
        let (mw, mh) = cx.size();
        let main_phys = Rect::new(40.0 * scale, 40.0 * scale, mw * scale, mh * scale);
        let work_phys = Rect::new(0.0, 0.0, ((mw + 700.0).max(1920.0)) * scale, ((mh + 200.0).max(1080.0)) * scale);
        (main_phys, Some("primary".into()), vec![MonitorWork { id: "primary".into(), work_phys, scale }])
    }

    fn reduced_motion(&self, cx: &mut Cx<'_, Msg>) -> bool {
        cx.anim().set_policy(motion_policy(&settings::str_pref("reduceMotion", "system")));
        !cx.anim().animates()
    }

    /// Schedules the next wake-up for the popout window (flash fade, tooltip delay, or caret blink).
    pub(super) fn arm_popout_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        let reduced = self.reduced_motion(cx);
        let Some(p) = self.popout.as_ref() else {
            self.timers.cancel(Timer::PopoutTick);
            return;
        };
        let now = cx.now();
        let mut next: Option<Duration> = None;
        let mut want = |d: Duration| {
            next = Some(match next { Some(cur) => cur.min(d), None => d });
        };
        if let Some(until) = p.flash_until {
            if until > now { want(Duration::from_millis(33)); }
        }
        if let Some(at) = p.tooltip.deadline() {
            want(at.saturating_duration_since(Instant::now()));
        }
        if (p.focused || self.background) && !reduced {
            if let Some(blink) = self.blink {
                want(blink);
            }
        }
        match next {
            Some(d) => { self.timers.arm_in(Timer::PopoutTick, now, d.max(Duration::from_millis(16))); }
            None => { self.timers.cancel(Timer::PopoutTick); }
        }
    }

    /// Timer handler for `Timer::PopoutTick`.
    pub(super) fn popout_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        let reduced = self.reduced_motion(cx);
        let blink = self.blink.is_some();
        let bg = self.background;
        let now = cx.now();
        let Some(p) = self.popout.as_mut() else { return };
        let mut redraw = false;
        if p.tooltip.tick(Instant::now()) { redraw = true; }
        if let Some(until) = p.flash_until {
            redraw = true;
            if now >= until { p.flash_until = None; }
        }
        if (p.focused || bg) && !reduced && blink {
            redraw = true;
        }
        if redraw {
            p.dirty = true;
            self.paint_popout_now(cx);
        }
        self.arm_popout_tick(cx);
    }

    /// Updates OS window title / dark mode and paints + blits the popped-out window if dirty.
    pub(super) fn paint_popout_now(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.composer_popped_out() { return; }
        let dark = self.dark();
        let new_title = self.composer.as_ref()
            .map(|c| window_title(&c.title, &c.text(Fld::Subject)))
            .unwrap_or_default();
        if let Some(p) = self.popout.as_mut() {
            if p.os_title != new_title {
                p.os_title = new_title.clone();
                p.dirty = true;
                #[cfg(windows)]
                if let Some(n) = p.native.as_mut() { n.set_title(&new_title); }
            }
            if p.dark_applied != dark {
                p.dark_applied = dark;
                p.dirty = true;
                #[cfg(windows)]
                if let Some(n) = p.native.as_mut() { n.set_dark(dark); }
            }
            if !p.dirty || p.minimized { return; }
        }
        #[cfg(windows)]
        {
            let Some((w, h, scale)) = self.popout.as_ref().map(|p| (p.size.0, p.size.1, p.scale)) else { return };
            let has_native = self.popout.as_ref().is_some_and(|p| p.native.is_some());
            if !has_native {
                if let Some(p) = self.popout.as_mut() { p.dirty = false; }
                return;
            }
            let pw = (w * scale).round().max(1.0) as u32;
            let ph = (h * scale).round().max(1.0) as u32;
            let hc = cx.high_contrast();
            let now = cx.now();
            let animates = !self.reduced_motion(cx);
            let mut bmp = mdshared_text::Bitmap::new(pw, ph);
            let Some(gfx) = cx.gfx() else {
                // Inside App::draw, cx.gfx() is held by the main Painter; schedule an immediate follow-up.
                let _ = cx.proxy().send(Msg::PopoutDraw);
                return;
            };
            let mut painter = Painter::new(&mut bmp, gfx, scale);
            self.draw_popout_frame(&mut painter, w, h, hc, now, animates);
            if let Some(p) = self.popout.as_mut() {
                p.dirty = false;
                let max_btn = p.title_layout.max_button();
                if let Some(native) = p.native.as_mut() {
                    native.set_max_button(max_btn, scale);
                    native.present(bmp);
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = cx;
            if let Some(p) = self.popout.as_mut() { p.dirty = false; }
        }
    }

    /// Automation: the popout's window gets a native pointer move to `at`, or with none to where
    /// the screen's pointer rests, as Windows sends it when a window opens or closes under it.
    #[cfg(windows)]
    pub(super) fn native_move_popout_for_automation(&mut self, cx: &mut Cx<'_, Msg>, at: Option<(f32, f32)>) -> bool {
        let Some(p) = self.popout.as_ref() else { return false; };
        let Some(native) = p.native.as_ref() else { return false; };
        native.send_mouse_move(at, p.scale);
        self.drain_popout_events(cx);
        true
    }

    #[cfg(windows)]
    pub(super) fn resize_popout_for_automation(&mut self, cx: &mut Cx<'_, Msg>, w: u32, h: u32) -> bool {
        let Some(p) = self.popout.as_ref() else { return false; };
        let ok = p.native.as_ref().is_some_and(|native| native.resize(w, h, p.scale));
        self.drain_popout_events(cx);
        ok
    }

    /// Draws the complete popped-out compose window (title bar + tab + subject + AI + Put back +
    /// caption buttons + composer body + composer overlays/menus/tooltips + flash ring) into `p`.
    /// Pure over `Painter`: used both by the live OS window and by layout/rendering tests.
    pub(super) fn draw_popout_frame(
        &mut self, p: &mut Painter, w: f32, h: f32, hc: bool, now: Instant, animates: bool,
    ) {
        let _selection = crate::ui::selection::frame(hc);
        let pal = self.col.pal;
        let m = self.m;
        let win = Rect::new(0.0, 0.0, w, h);

        let (focused, maximized, title_hover, title_pressed, comp_hover, comp_pressed, pop_focus, ring_vis, flash_t) = {
            let Some(pop) = self.popout.as_ref() else { return };
            (
                pop.focused || self.background,
                pop.maximized,
                pop.title_hover,
                pop.title_pressed,
                pop.comp_hover,
                pop.comp_pressed,
                pop.focus,
                pop.ring_visible,
                pop.flash_strength(now),
            )
        };
        let half = if !animates || (self.background && !self.caret_blink_bg) { None } else { self.blink };
        crate::ui::caret::begin(now, half, focused, win);
        kit::begin_frame(now, animates, hc);

        let (title, of, subject, has_ai, busy) = match self.composer.as_ref() {
            Some(c) => (c.title.clone(), c.of.clone(), c.text(Fld::Subject), c.writing_enabled, c.busy.is_some()),
            None => return,
        };
        let tl = PopoutTitle::layout(p, &m, w, h, &title, has_ai);

        // ---- title bar (40 px) ----
        p.fill(tl.bar, pal.title);
        p.fill(Rect::new(0.0, TITLE_H - 1.0, w, 1.0), pal.line);

        // App icon on the left
        if !chrome::NATIVE_FRAME {
            p.icon(icons::MAIL, 16.0, 12.0 + 8.0, TITLE_H / 2.0, pal.accent);
        }

        // Active tab seamlessly joining popbody (pal.page fill, rounded top corners)
        let tab = tl.tab;
        p.rbox(Rect::new(tab.x, tab.y, tab.w, tab.h + 6.0), 6.0, pal.page);
        // Top, left and right 1px hairlines of the active tab
        p.fill(Rect::new(tab.x + 6.0, tab.y, (tab.w - 12.0).max(0.0), 1.0), pal.line);
        p.fill(Rect::new(tab.x, tab.y + 6.0, 1.0, (tab.h - 6.0).max(0.0)), pal.line);
        p.fill(Rect::new(tab.right() - 1.0, tab.y + 6.0, 1.0, (tab.h - 6.0).max(0.0)), pal.line);
        // Cover the titlebar's bottom hairline under the active tab so it merges into popbody
        p.fill(Rect::new(tab.x + 1.0, TITLE_H - 1.0, (tab.w - 2.0).max(0.0), 2.0), pal.page);
        let tab_glyph = composer::title_glyph(&title, &of);
        p.icon(tab_glyph, 14.0, tab.x + 12.0 + 7.0, tab.cy() + 1.0, pal.muted);
        let tx = tab.x + 12.0 + 14.0 + 6.0;
        p.text(Face::Semibold, m.text_small, tx, tab.cy() + 1.0, &title, pal.text, (tab.right() - 10.0 - tx).max(0.0));

        // Elided subject beside the tab
        if tl.subject.w > 0.0 && !subject.trim().is_empty() {
            p.text(Face::Ui, m.text_small, tl.subject.x, TITLE_H / 2.0, subject.trim(), pal.muted, tl.subject.w);
        }

        // Optional AI writing help button (keeps existing feature accessible in popped-out window)
        if let Some(ar) = tl.ai {
            let look = button::Look {
                hovered: title_hover == Some(PopoutHit::Ai),
                pressed: title_pressed == Some(PopoutHit::Ai) && title_hover == Some(PopoutHit::Ai),
                disabled: busy,
                ..Default::default()
            };
            button::draw(p, &pal, ar, "AI", button::Kind::Subtle, look);
            if ring_vis && pop_focus == PopoutFocus::Ai {
                mdshared_ui::focus::draw_ring(p, &pal, ar, m.radius);
            }
        }

        // Put back button (icon + "Put back", collapsing cleanly to icon-only on very tight widths)
        {
            let pb = tl.put_back;
            let look = button::Look {
                hovered: title_hover == Some(PopoutHit::PutBack),
                pressed: title_pressed == Some(PopoutHit::PutBack) && title_hover == Some(PopoutHit::PutBack),
                disabled: busy,
                ..Default::default()
            };
            button::draw(p, &pal, pb, "", button::Kind::Subtle, look);
            let ink = if busy { pal.faint } else { pal.text };
            if tl.put_back_labeled {
                p.icon(icons::BACK_TO_WINDOW, 14.0, pb.x + 8.0 + 7.0, pb.cy(), ink);
                let lw = (pb.right() - (pb.x + 8.0 + 14.0 + 6.0) - 6.0).max(0.0);
                p.text(Face::Ui, m.text_small, pb.x + 8.0 + 14.0 + 6.0, pb.cy(), "Put back", ink, lw);
            } else {
                p.icon(icons::BACK_TO_WINDOW, 15.0, pb.cx(), pb.cy(), ink);
            }
            if ring_vis && pop_focus == PopoutFocus::PutBack {
                mdshared_ui::focus::draw_ring(p, &pal, pb, m.radius);
            }
        }

        // Window caption buttons (Min, Max/Restore, Close)
        for &(btn, r) in &tl.captions {
            let hov = title_hover == Some(PopoutHit::Caption(btn));
            let prs = title_pressed == Some(PopoutHit::Caption(btn));
            chrome::draw_win_button(p, &pal, btn, r, maximized, hov, prs);
        }

        // ---- composer body ----
        let body_rect = tl.body;
        let comp_focus = match pop_focus {
            PopoutFocus::Shell(Fid::Comp(part)) => Some(part),
            _ => None,
        };
        let look = composer::Look {
            focus: comp_focus,
            ring: ring_vis && comp_focus.is_some(),
            hover: match comp_hover { Some(Target::Comp(part)) => Some(part), _ => None },
            pressed: match comp_pressed { Some(Target::Comp(part)) => Some(part), _ => None },
            caret_on: focused && self.files.picker.is_none(),
            high_contrast: hc,
            popped_out: true,
            compact: w < composer::COMPACT_WIDTH,
        };
        let live = matches!(self.session, Session::Live { .. });
        let pending = self.comp.ids_pending.is_some();
        let failed = self.comp.ids_error.clone();
        let caret = if let Some(k) = self.composer.as_mut() {
            k.ids_note = match () {
                _ if pending || !live => "Loading\u{2026}".into(),
                _ if failed.is_some() => format!("Could not read your sending addresses: {}", failed.unwrap_or_default()),
                _ => "No sending address is set up for this account (Settings, Account).".into(),
            };
            k.check_armed();
            if k.last_focus != comp_focus {
                if k.last_focus == Some(CPart::Body) || comp_focus == Some(CPart::Body) { k.seal_body_edit(); }
                if let Some(CPart::Field(f)) = k.last_focus { k.blur(f); }
                k.last_focus = comp_focus;
            }
            k.known_domains = self.comp.known_domains.clone();
            composer::draw(p, &self.col, &m, body_rect, k, &look)
        } else {
            None
        };

        // ---- composer overlays inside the popped-out window ----
        if self.files.picker.is_some() {
            self.draw_files_picker_in(p, body_rect, focused);
        }
        if self.ask_in_popout() {
            self.draw_folder_ask_in(p, win, hc);
        }
        self.draw_writing(p, &pal, win);
        if self.menu_in_popout() {
            if let Some(menu) = self.menu.as_mut() {
                menu.place(p, win, Self::menu_look(), hc);
                menu.draw(p, &pal, win, Self::menu_look(), hc);
                self.menu_filter_input.draw_menu(p, &pal, win);
            }
        }
        if let Some(k) = self.composer.as_mut() {
            composer::draw_menus(p, &pal, win, k);
        }

        // Tooltip inside the popout window (under menus/modals)
        if !self.menu_in_popout() && !self.composer_modal() && !self.ask_in_popout() {
            if let Some(tip) = self.popout.as_ref().and_then(|pop| pop.tooltip.shown()).cloned() {
                if tip.key.starts_with("comp:Chip(") {
                    mdshared_ui::overlay::Bubble::tip_wrapped(p, &tip.text, tip.anchor, w, h, 420.0).draw(p, &pal);
                } else {
                    mdshared_ui::overlay::Bubble::tip(p, &tip.text, tip.anchor, w, h).draw(p, &pal);
                }
            }
        }

        // Brief accent ring flash when popping out or raising from dock chip
        if flash_t > 0.0 {
            let border = mix(pal.line, pal.accent, flash_t);
            let thick = 2.0 + flash_t;
            p.fill(Rect::new(0.0, 0.0, w, thick), border);
            p.fill(Rect::new(0.0, h - thick, w, thick), border);
            p.fill(Rect::new(0.0, 0.0, thick, h), border);
            p.fill(Rect::new(w - thick, 0.0, thick, h), border);
        } else if !maximized {
            // Subtle 1px outer frame edge
            let edge = pal.popup_line;
            p.fill(Rect::new(0.0, 0.0, w, 1.0), edge);
            p.fill(Rect::new(0.0, h - 1.0, w, 1.0), edge);
            p.fill(Rect::new(0.0, 0.0, 1.0, h), edge);
            p.fill(Rect::new(w - 1.0, 0.0, 1.0, h), edge);
        }

        if let Some(pop) = self.popout.as_mut() {
            pop.title_layout = tl;
            pop.caret = caret;
        }
    }

    /// Render a fresh detached frame at its current logical size and device scale.
    pub(super) fn screenshot_popout(&mut self, cx: &mut Cx<'_, Msg>, path: &str) -> Result<(), String> {
        let path = crate::ui::shot::check(path)?;
        let Some(popout) = self.popout.as_ref() else { return Err("no detached composer".into()); };
        let (w, h) = popout.size;
        let scale = popout.scale;
        let (pw, ph) = ((w * scale).round() as u32, (h * scale).round() as u32);
        let (hc, now) = (cx.high_contrast(), cx.now());
        let mut bmp = mdshared_text::Bitmap::new(pw, ph);
        let gfx = cx.gfx().ok_or("no painter available")?;
        self.draw_popout_frame(&mut Painter::new(&mut bmp, gfx, scale), w, h, hc, now, false);
        crate::ui::shot::write_png(&path, pw, ph, &bmp.pixels)
    }

    /// Tooltip for a point `(x, y)` in the popped-out compose window.
    fn popout_tip_at(&self, x: f32, y: f32) -> Option<Over<String>> {
        if self.menu_in_popout() || self.composer_modal() || self.ask_in_popout() { return None; }
        let pop = self.popout.as_ref()?;
        let tl = &pop.title_layout;
        if let Some(hit) = tl.hit(x, y) {
            return match hit {
                PopoutHit::Caption(btn) => {
                    let r = tl.captions.iter().find(|(b, _)| *b == btn)?.1;
                    Some(Over { key: format!("popcap:{btn:?}"), text: super::super::tips::caption(btn, pop.maximized), anchor: r })
                }
                PopoutHit::PutBack => {
                    let inline = self.composer.as_ref().is_some_and(|c| c.inline.is_some());
                    Some(Over { key: "pop:putback".into(), text: put_back_tip(inline, self.main_closed_for_popout()), anchor: tl.put_back })
                }
                PopoutHit::Ai => {
                    Some(Over { key: "pop:ai".into(), text: "AI writing help".into(), anchor: tl.ai? })
                }
                PopoutHit::Title => None,
            };
        }
        if let Some(page) = self.files.picker.as_ref() {
            if let Some((k, t, r)) = page.tip_at(x, y) {
                return Some(Over { key: format!("pick:{k}"), text: t, anchor: r });
            }
            return None;
        }
        let k = self.composer.as_ref()?;
        let part = k.part_at(x, y)?;
        let r = k.rect(part)?;
        let text = self.comp_tip(part)?;
        Some(Over { key: format!("comp:{part:?}"), text, anchor: r })
    }

    /// Processes a single event originating from the popped-out compose window.
    pub(super) fn popout_event(&mut self, cx: &mut Cx<'_, Msg>, event: Event) {
        if !self.composer_popped_out() { return; }

        if matches!(event, Event::Key(_) | Event::Text(_) | Event::Preedit(_) | Event::Press { .. }) {
            crate::ui::caret::restart();
        }

        // Lifecycle / geometry events handled directly before swapping shell focus/pointer state.
        match &event {
            Event::CloseRequested => {
                self.composer_act(cx, CPart::Close);
                self.paint_popout_now(cx);
                return;
            }
            Event::Resize { w, h } => {
                if let Some(p) = self.popout.as_mut() {
                    p.size = (*w, *h);
                    p.dirty = true;
                }
                self.paint_popout_now(cx);
                return;
            }
            Event::Scale(s) => {
                if let Some(p) = self.popout.as_mut() {
                    p.scale = *s;
                    p.dirty = true;
                }
                self.paint_popout_now(cx);
                return;
            }
            Event::Focus(f) => {
                if let Some(p) = self.popout.as_mut() {
                    p.focused = *f;
                    p.dirty = true;
                    if !*f {
                        p.tooltip.hide();
                        p.title_pressed = None;
                        p.comp_pressed = None;
                    }
                }
                if !*f {
                    if let Some(c) = self.composer.as_mut() {
                        c.seal_body_edit();
                        c.body_menu_choice_key = None;
                    }
                }
                self.paint_popout_now(cx);
                self.arm_popout_tick(cx);
                return;
            }
            Event::FilesDropped(drop) => {
                self.popout_files_dropped(cx, None, drop.at, drop.paths.clone());
                return;
            }
            _ => {}
        }

        // Update popout tooltip state
        {
            let now = Instant::now();
            let was = self.popout.as_ref().and_then(|p| p.tooltip.shown().map(|o| o.key.clone()));
            match &event {
                Event::PointerMove { x, y } => {
                    let over = self.popout_tip_at(*x, *y);
                    if let Some(p) = self.popout.as_mut() {
                        p.pointer = (*x, *y);
                        p.tooltip.hover_at(now, over, (*x, *y));
                    }
                }
                Event::Press { x, y, .. } => {
                    let k = self.popout_tip_at(*x, *y).map(|o| o.key);
                    if let Some(p) = self.popout.as_mut() { p.tooltip.press(k); }
                }
                Event::Key(_) | Event::Wheel { .. } | Event::PointerLeave | Event::Text(_) => {
                    if let Some(p) = self.popout.as_mut() { p.tooltip.hide(); }
                }
                _ => {}
            }
            let now_shown = self.popout.as_ref().and_then(|p| p.tooltip.shown().map(|o| o.key.clone()));
            if was != now_shown { self.mark_popout_dirty(); }
        }

        // Titlebar pointer interactions (when no modal/menu covers the titlebar)
        let blocked_by_overlay = self.menu_in_popout() || self.composer_modal() || self.ask_in_popout()
            || self.picker_in_popout() || self.composer.as_ref().is_some_and(|c| c.writing.is_some());
        if !blocked_by_overlay {
            match event {
                Event::PointerMove { x, y } => {
                    let hit = self.popout.as_ref().and_then(|p| p.title_layout.hit(x, y));
                    let changed = self.popout.as_mut().is_some_and(|p| {
                        let c = p.title_hover != hit;
                        p.title_hover = hit;
                        if hit.is_some() { p.comp_hover = None; }
                        c
                    });
                    if changed { self.mark_popout_dirty(); }
                    if hit.is_some() {
                        self.set_popout_cursor(Cursor::Default);
                        self.paint_popout_now(cx);
                        self.arm_popout_tick(cx);
                        return;
                    }
                }
                Event::PointerLeave => {
                    if let Some(p) = self.popout.as_mut() {
                        if p.title_hover.take().is_some() || p.comp_hover.take().is_some() { p.dirty = true; }
                        p.pointer = popup::AWAY;
                    }
                    self.paint_popout_now(cx);
                    return;
                }
                Event::Press { x, y, button: Button::Left, clicks } => {
                    let hit = self.popout.as_ref().and_then(|p| p.title_layout.hit(x, y));
                    if let Some(hit) = hit {
                        if let Some(p) = self.popout.as_mut() {
                            p.ring_visible = false;
                            p.title_hover = Some(hit);
                            p.title_pressed = Some(hit);
                            p.dirty = true;
                        }
                        if hit == PopoutHit::Title {
                            #[cfg(windows)]
                            if let Some(n) = self.popout.as_mut().and_then(|p| p.native.as_mut()) {
                                if clicks == 2 { n.toggle_maximize(); }
                                else if !self.background { n.start_drag(); }
                            }
                            let _ = clicks;
                        }
                        self.paint_popout_now(cx);
                        return;
                    }
                }
                Event::Release { x, y, button: Button::Left } => {
                    let pressed = self.popout.as_mut().and_then(|p| p.title_pressed.take());
                    if let Some(btn) = pressed {
                        let hit = self.popout.as_ref().and_then(|p| p.title_layout.hit(x, y));
                        self.mark_popout_dirty();
                        if hit == Some(btn) {
                            match btn {
                                PopoutHit::PutBack => { self.put_back_composer(cx); return; }
                                PopoutHit::Ai => {
                                    self.run_in_popout_context(cx, |sh, cx| sh.composer_act(cx, CPart::Ai));
                                    self.paint_popout_now(cx);
                                    return;
                                }
                                PopoutHit::Caption(WinButton::Close) => {
                                    self.composer_act(cx, CPart::Close);
                                    self.paint_popout_now(cx);
                                    return;
                                }
                                PopoutHit::Caption(WinButton::Min) => {
                                    #[cfg(windows)]
                                    if let Some(n) = self.popout.as_mut().and_then(|p| p.native.as_mut()) { n.minimize(); }
                                }
                                PopoutHit::Caption(WinButton::Max) => {
                                    #[cfg(windows)]
                                    if let Some(n) = self.popout.as_mut().and_then(|p| p.native.as_mut()) { n.toggle_maximize(); }
                                }
                                PopoutHit::Title => {}
                            }
                        }
                        self.paint_popout_now(cx);
                        return;
                    }
                }
                _ => {}
            }
        }

        // Enter/Space on popout titlebar controls (Tab runs after composer editors/autocomplete
        // so recipient suggestion accept and ghost-text accept see Tab first).
        if !blocked_by_overlay {
            if let Event::Key(ref k) = event {
                if !k.repeat && matches!(k.name, Some(KeyName::Enter | KeyName::Space)) {
                    match self.popout.as_ref().map(|p| p.focus) {
                        Some(PopoutFocus::PutBack) => { self.put_back_composer(cx); return; }
                        Some(PopoutFocus::Ai) => {
                            self.run_in_popout_context(cx, |sh, cx| sh.composer_act(cx, CPart::Ai));
                            self.paint_popout_now(cx);
                            return;
                        }
                        _ => {}
                    }
                }
            }
        }

        // Route composer overlays, menus, shortcuts, fields, and body inside the popout context.
        let tab_key = match &event {
            Event::Key(k) if !blocked_by_overlay && k.name == Some(KeyName::Tab) && !k.mods.ctrl && !k.mods.alt => Some(k.mods.shift),
            _ => None,
        };
        let (cursor, handled) = self.run_in_popout_context(cx, |sh, cx| {
            let event = menu_key_as_shift_f10(event);
            if let Some(c) = sh.composer.as_mut() {
                match &event {
                    Event::Key(key) if !key.repeat => c.body_menu_choice_key = None,
                    Event::Key(key) if c.body_menu_choice_key.as_ref().is_some_and(|name| key.name.as_ref() == Some(name)) => return (Cursor::Default, true),
                    _ => {}
                }
            }
            if sh.menu_in_popout() {
                if sh.folder_picker_event(cx, &event) || sh.menu_event(cx, &event) {
                    return (Cursor::Default, true);
                }
                if let Event::Key(ref k) = event {
                    sh.menu_key(cx, k);
                    return (Cursor::Default, true);
                }
            }
            if sh.writing_event(cx, &event) { return (Cursor::Default, true); }
            if sh.ask_in_popout() && sh.folder_ui_event(cx, &event) { return (Cursor::Default, true); }
            let (body, scale) = sh.popout.as_ref()
                .map(|p| (p.title_layout.body, p.scale))
                .unwrap_or_else(|| (Rect::default(), cx.scale()));
            if sh.picker_in_popout() && sh.files_picker_event_in(cx, body, &event) {
                return (Cursor::Default, true);
            }
            let composer_modal = sh.composer_modal();
            if composer_modal && sh.warn_event(cx, &event) { return (Cursor::Default, true); }
            if !composer_modal && sh.composer_body_menu_event_in(cx, scale, &event) { return (Cursor::Default, true); }
            if let Event::Key(ref k) = event {
                if sh.composer_format_key(cx, k) { return (Cursor::Default, true); }
            }
            let taken = sh.composer_event_in(cx, body, scale, &event);
            // Pick cursor for the popout window from the hovered composer part
            let cursor = match sh.hover {
                Some(Target::Comp(CPart::Body | CPart::Field(_) | CPart::Find | CPart::OverName | CPart::OverAddr)) => Cursor::Text,
                _ => Cursor::Default,
            };
            (cursor, taken)
        });
        if !handled {
            if let Some(shift) = tab_key {
                self.popout_step_focus(shift);
            }
        }

        self.set_popout_cursor(cursor);
        self.mark_popout_dirty();
        self.paint_popout_now(cx);
        self.arm_popout_tick(cx);
        // Any edit / save state change also updates the main window's dock chip!
        self.apply_timers(cx);
        cx.request_redraw_all();
    }

    /// Runs `f` with `Shell`'s pointer, hover, pressed and focus temporarily bound to the popout
    /// window, restoring the main window's own state afterwards so neither window clobbers the other.
    pub(super) fn run_in_popout_context<R>(&mut self, cx: &mut Cx<'_, Msg>, f: impl FnOnce(&mut Shell, &mut Cx<'_, Msg>) -> R) -> R {
        let saved_pointer = self.pointer;
        let saved_hover = self.hover;
        let saved_pressed = self.pressed;
        let saved_focus = self.focus.focused();
        let saved_ring = saved_focus.is_some_and(|id| self.focus.ring_visible(id));
        let saved_view = self.view;

        let had_menu_before = self.menu.is_some();
        let was_menu_popout = self.menu_popout;

        if let Some(pop) = self.popout.as_ref() {
            self.pointer = pop.pointer;
            self.hover = pop.comp_hover;
            self.pressed = pop.comp_pressed;
            if let PopoutFocus::Shell(fid) = pop.focus {
                self.focus.focus(fid);
                if pop.ring_visible { self.focus.key_used(); } else { self.focus.pointer_used(); }
            }
        }
        // Composer handlers check `self.view == RailItem::Mail`; temporarily bind while routing.
        self.view = RailItem::Mail;

        let out = f(self, cx);

        // If a menu was opened during this popout interaction, mark it as belonging to the popout window!
        if self.menu.is_some() && (!had_menu_before || was_menu_popout) {
            self.menu_popout = true;
        } else if self.menu.is_none() {
            self.menu_popout = false;
        }

        // Capture updated popout hover/pressed/focus before restoring main window's state.
        if let Some(pop) = self.popout.as_mut() {
            pop.comp_hover = self.hover;
            pop.comp_pressed = self.pressed;
            if let Some(fid) = self.focus.focused() {
                if matches!(fid, Fid::Comp(_) | Fid::Files | Fid::Writing(_) | Fid::WritingCard) {
                    pop.focus = PopoutFocus::Shell(fid);
                    pop.ring_visible = self.focus.ring_visible(fid);
                }
            }
        }

        self.view = saved_view;
        self.pointer = saved_pointer;
        self.hover = saved_hover;
        self.pressed = saved_pressed;
        if let Some(fid) = saved_focus {
            self.focus.focus(fid);
            if saved_ring { self.focus.key_used(); } else { self.focus.pointer_used(); }
        } else {
            self.focus.blur();
        }
        out
    }

    /// Moves keyboard focus between controls inside the popped-out compose window on Tab / Shift+Tab.
    fn popout_step_focus(&mut self, back: bool) {
        let Some(c) = self.composer.as_ref() else { return };
        let mut stops: Vec<PopoutFocus> = Vec::new();
        stops.push(PopoutFocus::PutBack);
        if c.writing_enabled { stops.push(PopoutFocus::Ai); }
        stops.extend(c.stops_for(true).into_iter().map(|p| PopoutFocus::Shell(Fid::Comp(p))));
        let Some(pop) = self.popout.as_mut() else { return };
        let idx = stops.iter().position(|s| *s == pop.focus).unwrap_or(0);
        let next = if back {
            if idx == 0 { stops.len() - 1 } else { idx - 1 }
        } else {
            (idx + 1) % stops.len()
        };
        pop.focus = stops[next];
        pop.ring_visible = true;
        pop.dirty = true;
    }

    fn set_popout_cursor(&mut self, cursor: Cursor) {
        #[cfg(windows)]
        if let Some(native) = self.popout.as_mut().and_then(|p| p.native.as_mut()) {
            native.set_cursor(cursor);
        }
        #[cfg(not(windows))]
        let _ = cursor;
    }

    /// Drains events queued by the native compose window procedure (Windows).
    pub(super) fn drain_popout_events(&mut self, cx: &mut Cx<'_, Msg>) {
        #[cfg(windows)]
        {
            for ev in win32::drain_events() {
                match ev {
                    win32::WinMsg::Event(e) => self.popout_event(cx, e),
                    win32::WinMsg::FilesDropped { gen, at, paths } => {
                        self.popout_files_dropped(cx, Some(gen), at, paths);
                    }
                    win32::WinMsg::State { maximized, minimized, placement } => {
                        if let Some(p) = self.popout.as_mut() {
                            p.maximized = maximized;
                            p.minimized = minimized;
                            if let Some(pl) = placement {
                                p.placement = pl.clone();
                                self.saved.compose_window = Some(pl);
                                self.timers.arm(Timer::SaveLayout, cx.now());
                            }
                            p.dirty = true;
                        }
                        self.paint_popout_now(cx);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = cx;
    }
}

// ================================================================================================
// Windows native top-level window backend (shares the main UI thread's Win32 message pump)
// ================================================================================================

#[cfg(windows)]
pub(super) mod win32 {
    use super::{ComposeWindow, MonitorWork};
    #[cfg(not(test))]
    use super::ResolvedCompose;
    use crate::ui::{layout, post, Msg};
    use mdshared_text::Bitmap;
    use mdshared_ui::cursor::Cursor;
    use mdshared_ui::gfx::Rect;
    use mdshared_ui::host::{Button, Event, KeyPress};
    use mdshared_ui::keys::{KeyName, Mods};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use winit::window::ResizeDirection;

    #[cfg(not(test))]
    use windows::core::BOOL;
    use windows::core::{PCWSTR, w};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    #[cfg(not(test))]
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, EndPaint, GetDeviceCaps, GetMonitorInfoW,
        MonitorFromPoint, MonitorFromWindow, ScreenToClient, SetDIBitsToDevice, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HMONITOR, LOGPIXELSX, MONITORINFO,
        MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, ReleaseCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
        VIRTUAL_KEY, VK_APPS, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
        VK_F12, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT,
        VK_SPACE, VK_TAB, VK_UP,
    };
    #[cfg(not(test))]
    use windows::Win32::UI::Shell::DragAcceptFiles;
    use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, DragQueryPoint, HDROP};
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WM_MOUSELEAVE: u32 = 0x02A3;
    const MDT_EFFECTIVE_DPI: i32 = 0;

    #[repr(C)]
    struct DwmMargins { left: i32, right: i32, top: i32, bottom: i32 }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmExtendFrameIntoClientArea(hwnd: isize, margins: *const DwmMargins) -> i32;
    }

    #[link(name = "shcore")]
    extern "system" {
        fn GetDpiForMonitor(hmonitor: isize, dpi_type: i32, dpi_x: *mut u32, dpi_y: *mut u32) -> i32;
    }

    const CLASS_NAME: PCWSTR = w!("mdmail.ComposeWindow");

    pub(super) enum WinMsg {
        Event(Event),
        FilesDropped { gen: u64, at: Option<(f32, f32)>, paths: Vec<PathBuf> },
        State { maximized: bool, minimized: bool, placement: Option<ComposeWindow> },
    }

    struct SharedWin {
        hwnd: isize,
        draft_gen: u64,
        bitmap: Option<Bitmap>,
        scale: f32,
        size: (f32, f32),
        maximized: bool,
        max_btn_dev: Option<[i32; 4]>,
        cursor: Cursor,
        tracking_leave: bool,
        /// The last pointer place passed on, client device pixels ([`super::fresh_pointer_move`]).
        last_move: Option<(i32, i32)>,
        background: bool,
        high_surrogate: Option<u16>,
    }

    thread_local! {
        static CLASS_REGISTERED: RefCell<bool> = const { RefCell::new(false) };
        static EVENTS: RefCell<VecDeque<WinMsg>> = const { RefCell::new(VecDeque::new()) };
        static ACTIVE: RefCell<Option<SharedWin>> = const { RefCell::new(None) };
    }

    static WAKE_PENDING: AtomicBool = AtomicBool::new(false);

    fn push_msg(msg: WinMsg) {
        EVENTS.with(|q| q.borrow_mut().push_back(msg));
        if !WAKE_PENDING.swap(true, Ordering::AcqRel) {
            post::post(Msg::PopoutEvents);
        }
    }

    pub(super) fn drain_events() -> Vec<WinMsg> {
        WAKE_PENDING.store(false, Ordering::Release);
        EVENTS.with(|q| q.borrow_mut().drain(..).collect())
    }

    fn monitor_info(mon: HMONITOR, fallback_scale: f32) -> Option<MonitorWork> {
        unsafe {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if !GetMonitorInfoW(mon, &mut mi as *mut MONITORINFOEXW as *mut _).as_bool() {
                return None;
            }
            let len = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
            let id = String::from_utf16_lossy(&mi.szDevice[..len]);
            let mut dx = 96u32;
            let mut dy = 96u32;
            let scale = if GetDpiForMonitor(mon.0 as isize, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx > 0 {
                (dx as f32 / 96.0).max(0.5)
            } else if fallback_scale.is_finite() && fallback_scale > 0.0 {
                fallback_scale
            } else {
                1.0
            };
            let r = mi.monitorInfo.rcWork;
            Some(MonitorWork {
                id,
                work_phys: Rect::new(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32),
                scale,
            })
        }
    }

    #[cfg(not(test))]
    unsafe extern "system" fn enum_monitor_cb(mon: HMONITOR, _hdc: HDC, _rect: *mut RECT, data: LPARAM) -> BOOL {
        let out = &mut *(data.0 as *mut Vec<MonitorWork>);
        if let Some(info) = monitor_info(mon, 1.0) {
            out.push(info);
        }
        BOOL(1)
    }

    /// Reads the main window's physical desktop rect, its monitor identity, and all active
    /// monitors' physical work areas + per-monitor DPI scales.
    #[cfg(not(test))]
    pub(super) fn desktop_monitors_and_main(
        window: &winit::window::Window,
        fallback_scale: f32,
    ) -> Option<(Rect, Option<String>, Vec<MonitorWork>)> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = window.window_handle() else { return None };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return None };
        let hwnd = HWND(h.hwnd.get() as *mut _);
        unsafe {
            let mut wr = RECT::default();
            GetWindowRect(hwnd, &mut wr).ok()?;
            let main_phys = Rect::new(
                wr.left as f32,
                wr.top as f32,
                (wr.right - wr.left) as f32,
                (wr.bottom - wr.top) as f32,
            );
            let main_mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let main_id = monitor_info(main_mon, fallback_scale).map(|m| m.id);
            let mut monitors = Vec::<MonitorWork>::new();
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(enum_monitor_cb),
                LPARAM(&mut monitors as *mut Vec<MonitorWork> as isize),
            );
            if monitors.is_empty() {
                if let Some(info) = monitor_info(main_mon, fallback_scale) {
                    monitors.push(info);
                }
            }
            Some((main_phys, main_id, monitors))
        }
    }

    pub(super) struct NativeWin {
        hwnd: HWND,
    }

    impl NativeWin {
        #[cfg(not(test))]
        pub(super) fn create(
            title: &str, resolved: &ResolvedCompose, draft_gen: u64, dark: bool,
            corners: mdshared_ui::corners::Corners, background: bool,
        ) -> Option<Self> {
            let scale = if resolved.scale.is_finite() && resolved.scale > 0.0 { resolved.scale } else { 1.0 };
            unsafe {
                ensure_class()?;
                let ex_style = WS_EX_APPWINDOW | if background { WS_EX_NOACTIVATE } else { WINDOW_EX_STYLE(0) };
                let style = WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN;
                let wide_title = wide(title);
                let hwnd = CreateWindowExW(
                    ex_style,
                    CLASS_NAME,
                    PCWSTR(wide_title.as_ptr()),
                    style,
                    resolved.phys_x, resolved.phys_y, resolved.phys_w, resolved.phys_h,
                    None, None, None, None,
                ).ok()?;

                // Rounded corners on Win 11 + drop shadow via 1 px DWM top margin + dark frame mode
                mdshared_ui::corners::set_window_corners(hwnd.0 as isize, corners);
                let margins = DwmMargins { left: 0, right: 0, top: 1, bottom: 0 };
                let _ = DwmExtendFrameIntoClientArea(hwnd.0 as isize, &margins);
                set_dark_hwnd(hwnd, dark);
                DragAcceptFiles(hwnd, true);
                set_window_icon(hwnd);

                ACTIVE.with(|slot| {
                    *slot.borrow_mut() = Some(SharedWin {
                        hwnd: hwnd.0 as isize,
                        draft_gen,
                        bitmap: None,
                        scale,
                        size: (resolved.logical.w, resolved.logical.h),
                        maximized: resolved.logical.maximized,
                        max_btn_dev: None,
                        cursor: Cursor::Default,
                        tracking_leave: false,
                        last_move: None,
                        background,
                        high_surrogate: None,
                    });
                });
                Some(Self { hwnd })
            }
        }

        pub(super) fn show(&mut self, background: bool, maximized: bool) {
            unsafe {
                let cmd = match (background, maximized) {
                    (true, _) => SW_SHOWNOACTIVATE,
                    (false, true) => SW_SHOWMAXIMIZED,
                    (false, false) => SW_SHOW,
                };
                let _ = ShowWindow(self.hwnd, cmd);
                if !background {
                    let _ = SetForegroundWindow(self.hwnd);
                    let _ = SetFocus(Some(self.hwnd));
                }
            }
        }

        pub(super) fn raise(&mut self, background: bool) {
            unsafe {
                if IsIconic(self.hwnd).as_bool() {
                    let _ = ShowWindow(self.hwnd, if background { SW_SHOWNOACTIVATE } else { SW_RESTORE });
                } else {
                    let _ = ShowWindow(self.hwnd, if background { SW_SHOWNOACTIVATE } else { SW_SHOW });
                }
                if !background {
                    let _ = SetForegroundWindow(self.hwnd);
                    let _ = SetFocus(Some(self.hwnd));
                }
            }
        }

        pub(super) fn set_title(&mut self, title: &str) {
            let w = wide(title);
            unsafe { let _ = SetWindowTextW(self.hwnd, PCWSTR(w.as_ptr())); }
        }

        pub(super) fn set_dark(&mut self, dark: bool) {
            unsafe { set_dark_hwnd(self.hwnd, dark); }
        }

        pub(super) fn resize(&self, w: u32, h: u32, scale: f32) -> bool {
            let (w, h) = ((w as f32 * scale).round() as i32, (h as f32 * scale).round() as i32);
            unsafe { SetWindowPos(self.hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).is_ok() }
        }

        /// Automation: a WM_MOUSEMOVE through the window procedure (so a repeat at the last place
        /// is dropped there, as a real one is), to the logical point `at`, or with none to where
        /// the screen's pointer rests (what Windows sends on its own when a window opens or closes
        /// under it).
        pub(super) fn send_mouse_move(&self, at: Option<(f32, f32)>, scale: f32) {
            let (px, py) = match at {
                Some((x, y)) => ((x * scale).round() as i32, (y * scale).round() as i32),
                None => unsafe {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                    (pt.x, pt.y)
                },
            };
            let lp = ((u32::from(py as i16 as u16) << 16) | u32::from(px as i16 as u16)) as isize;
            unsafe { let _ = SendMessageW(self.hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(LPARAM(lp))); }
        }

        pub(super) fn set_max_button(&mut self, rect: Option<Rect>, scale: f32) {
            let dev = rect.map(|r| [
                (r.x * scale).floor() as i32,
                (r.y * scale).floor() as i32,
                (r.right() * scale).ceil() as i32,
                (r.bottom() * scale).ceil() as i32,
            ]);
            ACTIVE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut() {
                    if s.hwnd == self.hwnd.0 as isize { s.max_btn_dev = dev; }
                }
            });
        }

        pub(super) fn set_cursor(&mut self, cursor: Cursor) {
            ACTIVE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut() {
                    if s.hwnd == self.hwnd.0 as isize && s.cursor != cursor {
                        s.cursor = cursor;
                        unsafe { apply_cursor(cursor); }
                    }
                }
            });
        }

        pub(super) fn present(&mut self, bmp: Bitmap) {
            ACTIVE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut() {
                    if s.hwnd == self.hwnd.0 as isize {
                        s.bitmap = Some(bmp);
                    }
                }
            });
            unsafe {
                let hdc = windows::Win32::Graphics::Gdi::GetDC(Some(self.hwnd));
                if !hdc.is_invalid() {
                    blit_current(hdc, self.hwnd.0 as isize);
                    windows::Win32::Graphics::Gdi::ReleaseDC(Some(self.hwnd), hdc);
                }
            }
        }

        pub(super) fn minimize(&mut self) {
            unsafe { let _ = ShowWindow(self.hwnd, SW_MINIMIZE); }
        }

        pub(super) fn toggle_maximize(&mut self) {
            unsafe {
                let cmd = if IsZoomed(self.hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
                let _ = ShowWindow(self.hwnd, cmd);
            }
        }

        pub(super) fn start_drag(&mut self) {
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
            }
        }

        pub(super) fn capture_placement(&self) -> Option<ComposeWindow> {
            capture_hwnd_placement(self.hwnd)
        }

        pub(super) fn destroy(&mut self) {
            ACTIVE.with(|slot| {
                if slot.borrow().as_ref().is_some_and(|s| s.hwnd == self.hwnd.0 as isize) {
                    *slot.borrow_mut() = None;
                }
            });
            unsafe { let _ = DestroyWindow(self.hwnd); }
        }
    }

    impl Drop for NativeWin {
        fn drop(&mut self) {
            ACTIVE.with(|slot| {
                if slot.borrow().as_ref().is_some_and(|s| s.hwnd == self.hwnd.0 as isize) {
                    *slot.borrow_mut() = None;
                }
            });
            unsafe {
                if IsWindow(Some(self.hwnd)).as_bool() {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn set_dark_hwnd(hwnd: HWND, dark: bool) {
        let on: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &on as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }

    unsafe fn set_window_icon(hwnd: HWND) {
        let png = include_bytes!("../../../packaging/icons/mdmail-64.png");
        if let Ok(icon) = CreateIconFromResourceEx(png, true, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR) {
            let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));
            let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));
        }
    }

    unsafe fn ensure_class() -> Option<()> {
        let done = CLASS_REGISTERED.with(|c| *c.borrow());
        if done { return Some(()); }
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return None;
        }
        CLASS_REGISTERED.with(|c| *c.borrow_mut() = true);
        Some(())
    }

    unsafe fn apply_cursor(cursor: Cursor) {
        let id = match cursor {
            Cursor::Text => IDC_IBEAM,
            Cursor::Hand => IDC_HAND,
            Cursor::ResizeEw => IDC_SIZEWE,
            Cursor::ResizeNs => IDC_SIZENS,
            Cursor::ResizeNwse => IDC_SIZENWSE,
            Cursor::ResizeNesw => IDC_SIZENESW,
            _ => IDC_ARROW,
        };
        if let Ok(h) = LoadCursorW(None, id) {
            SetCursor(Some(h));
        }
    }

    unsafe fn blit_current(hdc: windows::Win32::Graphics::Gdi::HDC, hwnd_id: isize) {
        ACTIVE.with(|slot| {
            let borrow = slot.borrow();
            let Some(s) = borrow.as_ref().filter(|s| s.hwnd == hwnd_id) else { return };
            let Some(bmp) = s.bitmap.as_ref() else { return };
            if bmp.width == 0 || bmp.height == 0 { return; }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: bmp.width as i32,
                    // Negative height = top-down DIB matching mdshared_text::Bitmap row order.
                    biHeight: -(bmp.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetDIBitsToDevice(
                hdc,
                0, 0,
                bmp.width, bmp.height,
                0, 0,
                0, bmp.height,
                bmp.pixels.as_ptr() as *const _,
                &bmi,
                DIB_RGB_COLORS,
            );
        });
    }

    fn capture_hwnd_placement(hwnd: HWND) -> Option<ComposeWindow> {
        let fallback_scale = ACTIVE.with(|slot| slot.borrow().as_ref().map(|s| s.scale)).unwrap_or(1.0).max(0.5);
        unsafe {
            let maximized = IsZoomed(hwnd).as_bool();
            let minimized = IsIconic(hwnd).as_bool();
            // `GetWindowRect` gives true physical screen coordinates when normal; when maximized or
            // minimized, `GetWindowPlacement`'s `rcNormalPosition` is offset by the primary
            // monitor's work-area origin.
            let r = if !maximized && !minimized {
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r).ok()?;
                r
            } else {
                let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                if GetWindowPlacement(hwnd, &mut wp).is_ok() {
                    let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                    let (ox, oy) = monitor_info(primary, fallback_scale)
                        .map(|m| (m.work_phys.x as i32, m.work_phys.y as i32))
                        .unwrap_or((0, 0));
                    RECT {
                        left: wp.rcNormalPosition.left + ox,
                        top: wp.rcNormalPosition.top + oy,
                        right: wp.rcNormalPosition.right + ox,
                        bottom: wp.rcNormalPosition.bottom + oy,
                    }
                } else {
                    let mut r = RECT::default();
                    GetWindowRect(hwnd, &mut r).ok()?;
                    r
                }
            };
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let info = monitor_info(mon, fallback_scale);
            let (monitor, origin_x, origin_y, scale) = match info {
                Some(m) => (Some(m.id), m.work_phys.x, m.work_phys.y, m.scale),
                None => (None, 0.0, 0.0, fallback_scale),
            };
            let w = ((r.right - r.left) as f32 / scale).max(layout::COMPOSE_MIN.0).round();
            let h = ((r.bottom - r.top) as f32 / scale).max(layout::COMPOSE_MIN.1).round();
            Some(ComposeWindow {
                monitor,
                x: ((r.left as f32 - origin_x) / scale).round() as i32,
                y: ((r.top as f32 - origin_y) / scale).round() as i32,
                w, h, maximized,
            })
        }
    }

    fn current_mods() -> Mods {
        unsafe {
            let down = |vk: VIRTUAL_KEY| (GetKeyState(i32::from(vk.0)) as u16 & 0x8000) != 0;
            Mods {
                ctrl: down(VK_CONTROL),
                shift: down(VK_SHIFT),
                alt: down(VK_MENU),
                control: false,
            }
        }
    }

    fn vk_to_keyname(vk: u16) -> Option<KeyName> {
        let v = VIRTUAL_KEY(vk);
        Some(match v {
            VK_BACK => KeyName::Backspace,
            VK_TAB => KeyName::Tab,
            VK_RETURN => KeyName::Enter,
            VK_ESCAPE => KeyName::Escape,
            VK_SPACE => KeyName::Space,
            VK_PRIOR => KeyName::PageUp,
            VK_NEXT => KeyName::PageDown,
            VK_END => KeyName::End,
            VK_HOME => KeyName::Home,
            VK_LEFT => KeyName::Left,
            VK_UP => KeyName::Up,
            VK_RIGHT => KeyName::Right,
            VK_DOWN => KeyName::Down,
            VK_DELETE => KeyName::Delete,
            _ if (VK_F1.0..=VK_F12.0).contains(&vk) => KeyName::F((vk - VK_F1.0 + 1) as u8),
            _ if (b'A' as u16..=b'Z' as u16).contains(&vk) => KeyName::Char((vk as u8 as char).to_ascii_lowercase()),
            _ if (b'0' as u16..=b'9' as u16).contains(&vk) => KeyName::Char(vk as u8 as char),
            _ => return None,
        })
    }

    /// A move of the popout `hid` to `at` (client device pixels) is a new place, not a repeat
    /// Windows sent on its own ([`super::fresh_pointer_move`]).
    fn fresh_move(hid: isize, at: (i32, i32)) -> bool {
        ACTIVE.with(|slot| {
            slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid).is_none_or(|s| super::fresh_pointer_move(&mut s.last_move, at))
        })
    }

    fn lp_point(lparam: LPARAM) -> (i32, i32) {
        let l = lparam.0 as u32;
        (i32::from(l as u16 as i16), i32::from((l >> 16) as u16 as i16))
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let hid = hwnd.0 as isize;
        let scale = ACTIVE.with(|slot| slot.borrow().as_ref().filter(|s| s.hwnd == hid).map(|s| s.scale)).unwrap_or(1.0);

        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() {
                    blit_current(hdc, hid);
                }
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_NCCALCSIZE => {
                if wparam.0 != 0 && IsZoomed(hwnd).as_bool() {
                    let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
                    if !params.is_null() {
                        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                        if GetMonitorInfoW(mon, &mut mi).as_bool() {
                            (*params).rgrc[0] = mi.rcWork;
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_GETMINMAXINFO => {
                let mmi = lparam.0 as *mut MINMAXINFO;
                if !mmi.is_null() {
                    (*mmi).ptMinTrackSize.x = (layout::COMPOSE_MIN.0 * scale).round() as i32;
                    (*mmi).ptMinTrackSize.y = (layout::COMPOSE_MIN.1 * scale).round() as i32;
                }
                return LRESULT(0);
            }
            WM_NCHITTEST => {
                let (sx, sy) = lp_point(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let (lw, lh, maximized, max_btn) = ACTIVE.with(|slot| {
                    slot.borrow().as_ref().filter(|s| s.hwnd == hid)
                        .map(|s| (s.size.0, s.size.1, s.maximized, s.max_btn_dev))
                        .unwrap_or((640.0, 640.0, false, None))
                });
                let (lx, ly) = (pt.x as f32 / scale, pt.y as f32 / scale);
                if !maximized {
                    if let Some(dir) = mdshared_ui::window::edge_at(lx, ly, lw, lh) {
                        let ht = match dir {
                            ResizeDirection::NorthWest => HTTOPLEFT,
                            ResizeDirection::NorthEast => HTTOPRIGHT,
                            ResizeDirection::SouthWest => HTBOTTOMLEFT,
                            ResizeDirection::SouthEast => HTBOTTOMRIGHT,
                            ResizeDirection::West => HTLEFT,
                            ResizeDirection::East => HTRIGHT,
                            ResizeDirection::North => HTTOP,
                            ResizeDirection::South => HTBOTTOM,
                        };
                        return LRESULT(ht as isize);
                    }
                }
                if let Some(mb) = max_btn {
                    if pt.x >= mb[0] && pt.x < mb[2] && pt.y >= mb[1] && pt.y < mb[3] {
                        return LRESULT(HTMAXBUTTON as isize);
                    }
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_NCMOUSEMOVE => {
                let (sx, sy) = lp_point(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                if fresh_move(hid, (pt.x, pt.y)) {
                    push_msg(WinMsg::Event(Event::PointerMove { x: pt.x as f32 / scale, y: pt.y as f32 / scale }));
                }
                return LRESULT(0);
            }
            WM_NCLBUTTONDOWN if wparam.0 == HTMAXBUTTON as usize => {
                let (sx, sy) = lp_point(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                push_msg(WinMsg::Event(Event::Press {
                    x: pt.x as f32 / scale, y: pt.y as f32 / scale, button: Button::Left, clicks: 1,
                }));
                return LRESULT(0);
            }
            WM_NCLBUTTONUP if wparam.0 == HTMAXBUTTON as usize => {
                let (sx, sy) = lp_point(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                push_msg(WinMsg::Event(Event::Release {
                    x: pt.x as f32 / scale, y: pt.y as f32 / scale, button: Button::Left,
                }));
                return LRESULT(0);
            }
            WM_MOUSEACTIVATE => {
                let bg = ACTIVE.with(|slot| slot.borrow().as_ref().filter(|s| s.hwnd == hid).is_some_and(|s| s.background));
                if bg { return LRESULT(MA_NOACTIVATE as isize); }
            }
            WM_SETCURSOR => {
                let hit = (lparam.0 & 0xffff) as u32;
                if hit == HTCLIENT {
                    let cur = ACTIVE.with(|slot| slot.borrow().as_ref().filter(|s| s.hwnd == hid).map(|s| s.cursor)).unwrap_or(Cursor::Default);
                    apply_cursor(cur);
                    return LRESULT(1);
                }
            }
            WM_MOUSEMOVE => {
                let need_track = ACTIVE.with(|slot| {
                    slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid).is_some_and(|s| {
                        let need = !s.tracking_leave;
                        s.tracking_leave = true;
                        need
                    })
                });
                if need_track {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                let (px, py) = lp_point(lparam);
                if fresh_move(hid, (px, py)) {
                    push_msg(WinMsg::Event(Event::PointerMove { x: px as f32 / scale, y: py as f32 / scale }));
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                ACTIVE.with(|slot| {
                    if let Some(s) = slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid) { s.tracking_leave = false; }
                });
                push_msg(WinMsg::Event(Event::PointerLeave));
                return LRESULT(0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (px, py) = lp_point(lparam);
                let bg = ACTIVE.with(|slot| slot.borrow().as_ref().filter(|s| s.hwnd == hid).is_some_and(|s| s.background));
                if !bg { let _ = SetFocus(Some(hwnd)); }
                let clicks = if msg == WM_LBUTTONDBLCLK { 2 } else { 1 };
                push_msg(WinMsg::Event(Event::Press {
                    x: px as f32 / scale, y: py as f32 / scale, button: Button::Left, clicks,
                }));
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let (px, py) = lp_point(lparam);
                push_msg(WinMsg::Event(Event::Release { x: px as f32 / scale, y: py as f32 / scale, button: Button::Left }));
                return LRESULT(0);
            }
            WM_RBUTTONDOWN => {
                let (px, py) = lp_point(lparam);
                push_msg(WinMsg::Event(Event::Press {
                    x: px as f32 / scale, y: py as f32 / scale, button: Button::Right, clicks: 1,
                }));
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let (px, py) = lp_point(lparam);
                push_msg(WinMsg::Event(Event::Release { x: px as f32 / scale, y: py as f32 / scale, button: Button::Right }));
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16 as i16) as f32 / 120.0;
                let mods = current_mods();
                let dy = delta * mdshared_ui::host::WHEEL_LINE;
                let (dx, dy) = if mods.shift { (dy, 0.0) } else { (0.0, dy) };
                push_msg(WinMsg::Event(Event::Wheel { dx, dy, precise: false }));
                return LRESULT(0);
            }
            WM_MOUSEHWHEEL => {
                let delta = ((wparam.0 >> 16) as u16 as i16) as f32 / 120.0;
                push_msg(WinMsg::Event(Event::Wheel { dx: -delta * mdshared_ui::host::WHEEL_LINE, dy: 0.0, precise: false }));
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = (wparam.0 & 0xffff) as u16;
                let repeat = (lparam.0 & (1 << 30)) != 0;
                let mods = current_mods();
                if VIRTUAL_KEY(vk) == VK_APPS {
                    push_msg(WinMsg::Event(Event::MenuKey { mods, repeat }));
                    return LRESULT(0);
                }
                if let Some(name) = vk_to_keyname(vk) {
                    if !(mods.alt && name == KeyName::F(4)) {
                        push_msg(WinMsg::Event(Event::Key(KeyPress { name: Some(name), mods, text: None, repeat })));
                        return LRESULT(0);
                    }
                }
            }
            WM_CHAR => {
                let unit = (wparam.0 & 0xffff) as u16;
                // Control chars (Enter, Tab, Backspace, Escape, Ctrl+letters) are handled via WM_KEYDOWN.
                if unit >= 0x20 && unit != 0x7f {
                    let ch = if (0xD800..=0xDBFF).contains(&unit) {
                        ACTIVE.with(|slot| {
                            if let Some(s) = slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid) { s.high_surrogate = Some(unit); }
                        });
                        None
                    } else if (0xDC00..=0xDFFF).contains(&unit) {
                        let hi = ACTIVE.with(|slot| {
                            slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid).and_then(|s| s.high_surrogate.take())
                        });
                        hi.and_then(|h| char::decode_utf16([h, unit]).next().and_then(Result::ok))
                    } else {
                        ACTIVE.with(|slot| {
                            if let Some(s) = slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid) { s.high_surrogate = None; }
                        });
                        char::from_u32(u32::from(unit))
                    };
                    if let Some(c) = ch {
                        push_msg(WinMsg::Event(Event::Text(c.to_string())));
                    }
                }
                return LRESULT(0);
            }
            WM_SETFOCUS => {
                push_msg(WinMsg::Event(Event::Focus(true)));
                return LRESULT(0);
            }
            WM_KILLFOCUS => {
                push_msg(WinMsg::Event(Event::Focus(false)));
                return LRESULT(0);
            }
            WM_SIZE => {
                let w = (lparam.0 & 0xffff) as u32;
                let h = ((lparam.0 >> 16) & 0xffff) as u32;
                let minimized = wparam.0 == SIZE_MINIMIZED as usize || w == 0 || h == 0;
                let maximized = wparam.0 == SIZE_MAXIMIZED as usize;
                let (lw, lh) = (w as f32 / scale, h as f32 / scale);
                ACTIVE.with(|slot| {
                    if let Some(s) = slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid) {
                        s.maximized = maximized;
                        if !minimized { s.size = (lw, lh); }
                    }
                });
                let placement = if minimized { None } else { capture_hwnd_placement(hwnd) };
                push_msg(WinMsg::State { maximized, minimized, placement });
                if !minimized {
                    push_msg(WinMsg::Event(Event::Resize { w: lw, h: lh }));
                }
                return LRESULT(0);
            }
            WM_EXITSIZEMOVE => {
                let placement = capture_hwnd_placement(hwnd);
                let maximized = IsZoomed(hwnd).as_bool();
                let minimized = IsIconic(hwnd).as_bool();
                push_msg(WinMsg::State { maximized, minimized, placement });
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let dpi = (wparam.0 & 0xffff) as f32;
                let new_scale = (dpi / 96.0).max(0.5);
                ACTIVE.with(|slot| {
                    if let Some(s) = slot.borrow_mut().as_mut().filter(|s| s.hwnd == hid) { s.scale = new_scale; }
                });
                let suggested = lparam.0 as *const RECT;
                if !suggested.is_null() {
                    let r = *suggested;
                    let _ = SetWindowPos(
                        hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                push_msg(WinMsg::Event(Event::Scale(new_scale)));
                return LRESULT(0);
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut _);
                let mut point = POINT::default();
                let in_client = DragQueryPoint(hdrop, &mut point).as_bool();
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
                let mut paths = Vec::with_capacity(count as usize);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None);
                    if len > 0 {
                        let mut buf = vec![0u16; len as usize + 1];
                        let n = DragQueryFileW(hdrop, i, Some(&mut buf));
                        if n > 0 {
                            paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])));
                        }
                    }
                }
                DragFinish(hdrop);
                if !paths.is_empty() {
                    let (gen, scale) = ACTIVE.with(|slot| slot.borrow().as_ref().map(|s| (s.draft_gen, s.scale)).unwrap_or((0, 1.0)));
                    let at = in_client.then_some((point.x as f32 / scale, point.y as f32 / scale));
                    push_msg(WinMsg::FilesDropped { gen, at, paths });
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                // Handled by Shell::compose_close so drafts save cleanly before destroying the HWND.
                push_msg(WinMsg::Event(Event::CloseRequested));
                return LRESULT(0);
            }
            _ => {}
        }
        let _ = (GetDeviceCaps, LOGPIXELSX);
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::composer::{Composer, InlineHead, Part as CPart};
    use crate::ui::layout::{clamp_compose_placement, place_compose_beside, ComposeWindow, Saved, COMPOSE_DEFAULT, COMPOSE_MIN};
    use mdshared_text::Bitmap;
    use mdshared_ui::gfx::{Gfx, Painter, Rect};

    fn rects_disjoint(a: Rect, b: Rect) -> bool {
        a.right() <= b.x + 0.5 || b.right() <= a.x + 0.5 || a.bottom() <= b.y + 0.5 || b.bottom() <= a.y + 0.5
    }

    fn metrics_scaled(scale: f32) -> Metrics {
        let mut m = Metrics::DEFAULT;
        m.text_scale = scale;
        m.text *= scale;
        m.text_small *= scale;
        m.text_label *= scale;
        m.text_caption *= scale;
        m.text_secondary *= scale;
        m.text_body *= scale;
        m
    }

    fn sample_reply() -> Composer {
        let m = serde_json::json!({
            "id": "ada-1",
            "messageId": ["a@example.com"],
            "from": [{"name": "Ada Fernwood", "email": "ada.fernwood@example.com"}],
            "to": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
            "cc": [{"name": "Basil Quarry", "email": "basil@example.org"}],
            "subject": "Q3 planning: draft agenda for Thursday",
            "receivedAt": "2026-12-13T10:42:00Z",
            "textBody": [{"partId": "t"}],
            "bodyValues": {"t": {"value": "Here is the draft agenda."}}
        });
        let o = crate::compose::start(
            crate::compose::ComposeKind::ReplyAll,
            Some(&m),
            "robin@example.com",
            &["robin@example.com".to_string()],
        );
        let mut c = Composer::new("Reply all", "ada-1", &o);
        c.inline = Some(InlineHead {
            name: "Ada Fernwood".into(),
            preview: "Here is the draft agenda.".into(),
            when: "13 Dec, 10:42".into(),
        });
        c
    }

    #[test]
    fn a_repeated_pointer_move_at_the_same_place_keeps_the_row_down_lit() {
        use super::super::reading::{Cmd, Pick};
        use super::super::winmenu::WinMenu;
        use mdshared_ui::keys::KeyName;
        use mdshared_ui::menu::{Item, Look, Menu};
        let pick = |t: &str| Pick::Do(Cmd::Mail(format!("tag:{t}")));
        let mut bmp = Bitmap::new(520, 480);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut menu: WinMenu = Menu::new(vec![Item::new(pick("a"), "Send later"), Item::new(pick("b"), "Templates")], 200.0, 100.0, false).into();
        menu.place(&mut p, Rect::new(0.0, 0.0, 520.0, 480.0), Look::ROUNDED, false);
        // the popout's window procedure: a move is passed on only when it is a new place
        let mut last = None;
        let mut move_to = |menu: &mut WinMenu, at: (i32, i32)| {
            if fresh_pointer_move(&mut last, at) { let _ = menu.route_pointer(at.0 as f32, at.1 as f32, std::time::Instant::now()); }
        };
        // the pointer rests beside the rows; Down lights the first row
        let beside = (20, 460);
        assert!(!menu.contains(beside.0 as f32, beside.1 as f32));
        move_to(&mut menu, beside);
        assert_eq!(menu.hover, None);
        menu.key(&KeyName::Down);
        assert_eq!(menu.hover, Some(0));
        // Windows repeats the move at the same place (a window opened or closed under it):
        // the lit row stays, so Enter chooses it
        move_to(&mut menu, beside);
        assert_eq!(menu.hover, Some(0), "a repeat at the same place left the lit row alone");
        assert!(matches!(menu.key(&KeyName::Enter), super::super::winmenu::KeyOut::Chose(id, false) if id == pick("a")));
        // a real move still moves the highlight: off the rows, none is lit
        let mut menu: WinMenu = Menu::new(vec![Item::new(pick("a"), "Send later")], 200.0, 100.0, false).into();
        menu.place(&mut p, Rect::new(0.0, 0.0, 520.0, 480.0), Look::ROUNDED, false);
        menu.key(&KeyName::Down);
        move_to(&mut menu, (21, 460));
        assert_eq!(menu.hover, None, "a move to a new place is still a pointer move");
    }

    #[test]
    fn only_a_move_to_a_new_place_is_a_fresh_pointer_move() {
        let mut last = None;
        assert!(fresh_pointer_move(&mut last, (10, 20)), "the first move");
        assert!(!fresh_pointer_move(&mut last, (10, 20)), "a repeat at the same place");
        assert!(fresh_pointer_move(&mut last, (11, 20)));
        assert!(fresh_pointer_move(&mut last, (10, 20)), "back to an earlier place is a move");
        assert_eq!(last, Some((10, 20)));
    }

    #[test]
    fn first_time_placement_opens_beside_main_window_and_remembered_placement_round_trips() {
        let work = Rect::new(0.0, 0.0, 1920.0, 1040.0);
        // Room on the right -> sits 12 px right of main window at 640x640
        let main_left = Rect::new(40.0, 60.0, 1100.0, 800.0);
        let p = place_compose_beside(main_left, work);
        assert_eq!((p.w, p.h), COMPOSE_DEFAULT);
        assert_eq!(p.x, 1152);
        assert_eq!(p.y, 60);
        assert!(!p.maximized);

        // Main window near the right edge -> sits 12 px left of main window
        let main_right = Rect::new(800.0, 60.0, 1100.0, 800.0);
        let p_left = place_compose_beside(main_right, work);
        assert_eq!(p_left.x, 800 - 12 - 640);
        assert_eq!(p_left.y, 60);

        // Small desktop (e.g., 1024x700) where neither side fits completely -> clamped on-screen
        let small_work = Rect::new(0.0, 0.0, 1024.0, 700.0);
        let p_small = place_compose_beside(Rect::new(40.0, 40.0, 900.0, 620.0), small_work);
        assert!(p_small.x >= 0 && (p_small.x as f32 + p_small.w) <= small_work.right());
        assert!(p_small.y >= 0 && (p_small.y as f32 + p_small.h) <= small_work.bottom());

        // Persistence round-trip via shell.json (`Saved`)
        let saved = Saved {
            compose_window: Some(ComposeWindow { monitor: Some("\\\\.\\DISPLAY2".into()), x: 240, y: 120, w: 720.0, h: 680.0, maximized: true }),
            ..Saved::default()
        };
        let parsed = Saved::parse(&saved.to_json());
        assert_eq!(parsed.compose_window, saved.compose_window);

        // Clamping remembered placement when monitor shrinks or window was saved below min size
        let clamped = clamp_compose_placement(
            &ComposeWindow { monitor: None, x: 3000, y: -50, w: 300.0, h: 200.0, maximized: false },
            Rect::new(0.0, 0.0, 800.0, 600.0),
        );
        assert_eq!((clamped.w, clamped.h), COMPOSE_MIN);
        assert!(clamped.x >= 0 && (clamped.x as f32 + clamped.w) <= 800.0);
        assert!(clamped.y >= 0 && (clamped.y as f32 + clamped.h) <= 600.0);
    }

    #[test]
    fn popout_title_and_body_fit_at_default_smallest_and_150_percent_text() {
        let mut gfx = Gfx::new();
        for (w, h, text_scale, dark, has_ai) in [
            (640.0_f32, 640.0_f32, 1.0_f32, false, false),
            (640.0, 640.0, 1.0, true, true),
            (520.0, 480.0, 1.0, false, true),
            (520.0, 480.0, 1.5, false, false),
            (520.0, 480.0, 1.5, true, true),
        ] {
            let mut sh = Shell::new(true);
            sh.col = Colours::new(dark);
            sh.m = metrics_scaled(text_scale);
            let mut comp = sample_reply();
            comp.writing_enabled = has_ai;
            comp.save_note = "Draft saved 10:47".into();
            sh.composer = Some(comp);
            let pl = ComposeWindow { monitor: None, x: 0, y: 0, w, h, maximized: false };
            sh.popout = Some(PopoutState::new(pl, 1.0, dark, Fid::Comp(CPart::Body), PopoutOrigin::default(), 0, Instant::now(), true));

            let mut bmp = Bitmap::new(w as u32, h as u32);
            let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
            sh.draw_popout_frame(&mut painter, w, h, false, Instant::now(), true);

            let tl = &sh.popout.as_ref().unwrap().title_layout;
            // Titlebar controls stay inside the 40 px bar and never overlap each other.
            assert!(tl.tab.x >= 0.0 && tl.tab.right() <= w);
            assert!(tl.put_back.x >= 0.0 && tl.put_back.right() <= w);
            assert!(tl.put_back.y >= 0.0 && tl.put_back.bottom() <= TITLE_H);
            assert!(rects_disjoint(tl.tab, tl.put_back), "tab vs put_back overlap at {w}x{h} scale={text_scale} ai={has_ai}");
            if let Some(ai) = tl.ai {
                assert!(ai.x >= 0.0 && ai.right() <= w);
                assert!(rects_disjoint(tl.tab, ai), "tab vs ai overlap at {w}x{h} scale={text_scale}");
                assert!(rects_disjoint(ai, tl.put_back), "ai vs put_back overlap at {w}x{h} scale={text_scale}");
            }
            if tl.subject.w > 0.0 {
                assert!(rects_disjoint(tl.tab, tl.subject));
                assert!(rects_disjoint(tl.subject, tl.put_back));
                if let Some(ai) = tl.ai { assert!(rects_disjoint(tl.subject, ai)); }
            }
            for &(_, cr) in &tl.captions {
                assert!(cr.x >= 0.0 && cr.right() <= w + 0.5);
                assert!(rects_disjoint(tl.put_back, cr), "put_back vs caption overlap at {w}x{h} scale={text_scale}");
            }
            // Body draws without duplicate inner Close/PopOut header, and footer stays inside window.
            let c = sh.composer.as_ref().unwrap();
            assert!(c.rect(CPart::PopOut).is_none(), "popped-out body must not draw inner Pop out");
            assert!(c.rect(CPart::Close).is_none(), "popped-out body must not draw inner Close");
            let from = c.rect(CPart::From).expect("From row laid out");
            assert!(from.y >= TITLE_H - 1.0, "From starts right under window title bar");
            let send = c.rect(CPart::Send).expect("Send button laid out");
            let action = if w < composer::COMPACT_WIDTH { CPart::More } else { CPart::Discard };
            let other = c.rect(action).expect("Footer action laid out");
            assert!(send.bottom() <= h + 0.5 && other.right() <= w + 0.5);
            assert!(rects_disjoint(send, other));
            let save = c.save_rect.expect("Save note laid out");
            assert!(save.bottom() <= h && rects_disjoint(send, save) && rects_disjoint(other, save));
        }
    }

    #[test]
    fn docked_composer_header_shows_pop_out_without_overlap_for_reply_and_new_message() {
        let mut gfx = Gfx::new();
        for (inline, text_scale, has_ai, w) in [
            (true, 1.0_f32, false, 720.0_f32),
            (false, 1.0, false, 720.0),
            (true, 1.5, true, 416.0),
            (false, 1.5, true, 416.0),
        ] {
            let mut c = if inline {
                sample_reply()
            } else {
                Composer::new("New message", "", &crate::compose::Opening::default())
            };
            c.writing_enabled = has_ai;
            let cols = Colours::new(false);
            let m = metrics_scaled(text_scale);
            let mut bmp = Bitmap::new(w as u32, 480);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            composer::draw(&mut p, &cols, &m, Rect::new(0.0, 0.0, w, 480.0), &mut c, &composer::Look::default());

            let close = c.rect(CPart::Close).expect("Close button");
            assert!(close.x >= 0.0 && close.right() <= w + 0.5);
            if composer::popout_supported() {
                let pop = c.rect(CPart::PopOut).expect("Pop out button must exist for both replies and new messages");
                assert!(pop.x >= 0.0 && pop.right() <= w + 0.5);
                assert!(rects_disjoint(pop, close), "Pop out vs Close overlap at w={w} scale={text_scale}");
                if has_ai {
                    let ai = c.rect(CPart::Ai).expect("AI button");
                    assert!(ai.x >= 0.0 && rects_disjoint(ai, pop), "AI vs Pop out overlap at w={w} scale={text_scale}");
                }
            } else {
                assert!(c.rect(CPart::PopOut).is_none(), "Pop out button must be absent where unsupported");
                if has_ai {
                    let ai = c.rect(CPart::Ai).expect("AI button");
                    assert!(ai.x >= 0.0 && rects_disjoint(ai, close), "AI vs Close overlap at w={w} scale={text_scale}");
                }
            }
        }
    }

    #[test]
    fn dock_strip_shows_popout_chip_live_save_note_and_put_back_at_smallest_window_and_150_percent() {
        let mut gfx = Gfx::new();
        for (content_w, text_scale) in [(900.0_f32, 1.0_f32), (416.0, 1.0), (416.0, 1.5)] {
            let mut sh = Shell::new(true);
            sh.m = metrics_scaled(text_scale);
            let mut c = sample_reply();
            c.save_note = "Draft saved 10:47".into();
            assert_eq!(popout_chip_note(&c, 0), ("Draft saved 10:47".into(), false));
            c.busy = Some("Saving\u{2026}");
            assert_eq!(popout_chip_note(&c, 0), ("Saving\u{2026}".into(), false));
            c.busy = None;
            assert_eq!(popout_chip_note(&c, 1), ("Uploading\u{2026}".into(), false));
            sh.composer = Some(c);
            let pl = ComposeWindow { monitor: None, x: 0, y: 0, w: 640.0, h: 640.0, maximized: false };
            sh.popout = Some(PopoutState::new(pl, 1.0, false, Fid::Comp(CPart::Body), PopoutOrigin::default(), 0, Instant::now(), false));

            let area = Rect::new(0.0, 0.0, content_w, dock::DOCK_H);
            let mut bmp = Bitmap::new(content_w as u32, dock::DOCK_H as u32);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            sh.draw_dock(&mut p, area);

            let chip = sh.dock.hits.iter().find(|(h, _)| *h == dock::DockHit::PopoutChip).map(|(_, r)| *r)
                .expect("PopoutChip hit in dock");
            let close = sh.dock.hits.iter().find(|(h, _)| *h == dock::DockHit::PopoutClose).map(|(_, r)| *r)
                .expect("PopoutClose hit in dock");
            let pb = sh.dock.hits.iter().find(|(h, _)| *h == dock::DockHit::PopoutPutBack).map(|(_, r)| *r)
                .expect("PopoutPutBack hit in dock");
            assert!(chip.x >= area.x && pb.right() <= area.right() + 0.5);
            assert!(close.x >= chip.x && close.right() <= chip.right() + 0.5);
            assert!(rects_disjoint(chip, pb), "dock chip vs Put back overlap at w={content_w} scale={text_scale}");
        }
    }

    #[test]
    fn one_draft_keeps_selection_undo_and_inline_head_across_popout_and_put_back() {
        for plain in [false, true] {
            let _plain_scope = plain.then(composer::quotes_on_text_area);
            let mut sh = Shell::new(true);
            let mut c = sample_reply();
            c.set_body_text("Hi Ada, twenty minutes works.");
            c.insert_body_text(" Let's confirm.");
            let target = "twenty minutes";
            let start = c.body.text().find(target).unwrap();
            let end = start + target.len();
            c.body.select_range(start..end);
            let gen_before = c.gen;
            sh.composer = Some(c);

            // Before popping out: composer owns the main window reading area.
            assert!(sh.composer_in_main());
            assert!(!sh.composer_popped_out());

            // Detach into its own window state (simulating pop_out_composer without live OS window).
            let pl = ComposeWindow { monitor: None, x: 100, y: 100, w: 640.0, h: 640.0, maximized: false };
            sh.popout = Some(PopoutState::new(pl, 1.0, false, Fid::Comp(CPart::Body), PopoutOrigin::default(), 0, Instant::now(), false));

            // While popped out: main window is free again, dock shows, nothing copied to dock.slots!
            assert!(sh.composer_popped_out());
            assert!(!sh.composer_in_main());
            assert!(sh.dock.slots.is_empty(), "popping out must not create a parked copy");
            let comp = sh.composer.as_ref().unwrap();
            assert_eq!(comp.gen, gen_before);
            assert_eq!(comp.body.selected_text(), target, "selection travels intact (plain={plain})");
            assert!(comp.inline.is_some(), "inline reply head is preserved for Put back");
            let can_undo = comp.format_editor().map_or_else(|| comp.body.can_undo(), |e| e.can_undo());
            assert!(can_undo, "undo history travels intact (plain={plain})");

            // Main window closed tooltip changes as designed.
            assert_eq!(put_back_tip(true, false), "Put the reply back under its message");
            assert_eq!(put_back_tip(true, true), "Reopen the main window and put the reply back under its message");
            assert_eq!(put_back_tip(false, false), "Put the draft back in the main window");
            assert_eq!(put_back_tip(false, true), "Reopen the main window and put the draft back");

            // Put back: popout state clears, inline reply & selection & undo stay intact, and Undo
            // still reverts what was typed before the move!
            sh.popout = None;
            assert!(sh.composer_in_main());
            let comp = sh.composer.as_mut().unwrap();
            assert_eq!(comp.gen, gen_before);
            assert_eq!(comp.body.selected_text(), target);
            assert!(comp.inline.is_some());
            assert!(comp.undo_body(), "Ctrl+Z still undoes edits made before pop out / put back (plain={plain})");
            assert!(!comp.body.text().contains("Let's confirm."), "undo reverted pre-move edit (plain={plain})");
        }
    }

    #[test]
    fn mixed_dpi_and_missing_monitor_placement_restore() {
        use crate::ui::layout::{resolve_compose_placement, MonitorWork};
        let mon_primary = MonitorWork {
            id: "\\\\.\\DISPLAY1".into(),
            work_phys: Rect::new(0.0, 0.0, 1920.0, 1040.0),
            scale: 1.0,
        };
        let mon_hidpi = MonitorWork {
            id: "\\\\.\\DISPLAY2".into(),
            work_phys: Rect::new(1920.0, 0.0, 2880.0, 1620.0), // 1920x1080 logical @ 1.5x
            scale: 1.5,
        };
        let main_phys = Rect::new(40.0, 40.0, 1100.0, 800.0);

        // Saved on secondary 1.5x monitor while main window is on primary 1.0x monitor:
        // must restore on DISPLAY2 using DISPLAY2's 1.5x scale and work origin (not main's 1.0x).
        let saved = ComposeWindow {
            monitor: Some("\\\\.\\DISPLAY2".into()),
            x: 200,
            y: 100,
            w: 700.0,
            h: 640.0,
            maximized: false,
        };
        let resolved = resolve_compose_placement(
            Some(&saved),
            main_phys,
            Some("\\\\.\\DISPLAY1"),
            &[mon_primary.clone(), mon_hidpi.clone()],
        );
        assert_eq!(resolved.scale, 1.5);
        assert_eq!(resolved.logical.monitor.as_deref(), Some("\\\\.\\DISPLAY2"));
        assert_eq!(resolved.phys_x, 1920 + (200.0 * 1.5) as i32);
        assert_eq!(resolved.phys_y, (100.0 * 1.5) as i32);
        assert_eq!(resolved.phys_w, (700.0 * 1.5) as i32);
        assert_eq!(resolved.phys_h, (640.0 * 1.5) as i32);

        // Unplug DISPLAY2: must fall back to the active primary monitor, clamped on-screen.
        let saved_offscreen = ComposeWindow {
            monitor: Some("\\\\.\\DISPLAY2".into()),
            x: 1700,
            y: 900,
            w: 700.0,
            h: 640.0,
            maximized: false,
        };
        let fallback = resolve_compose_placement(
            Some(&saved_offscreen),
            main_phys,
            Some("\\\\.\\DISPLAY1"),
            std::slice::from_ref(&mon_primary),
        );
        assert_eq!(fallback.scale, 1.0);
        assert_eq!(fallback.logical.monitor.as_deref(), Some("\\\\.\\DISPLAY1"));
        assert!(fallback.phys_x >= 0 && fallback.phys_x + fallback.phys_w <= 1920);
        assert!(fallback.phys_y >= 0 && fallback.phys_y + fallback.phys_h <= 1040);

        // Legacy saved JSON (monitor: None) picks nearest monitor and clamps.
        let legacy = ComposeWindow {
            monitor: None,
            x: 2100,
            y: 80,
            w: 640.0,
            h: 640.0,
            maximized: false,
        };
        let legacy_res = resolve_compose_placement(
            Some(&legacy),
            main_phys,
            Some("\\\\.\\DISPLAY1"),
            &[mon_primary, mon_hidpi],
        );
        assert_eq!(legacy_res.logical.monitor.as_deref(), Some("\\\\.\\DISPLAY2"));
        assert_eq!(legacy_res.scale, 1.5);
    }

    #[test]
    fn detached_composer_frees_main_key_place_and_validates_popout_drops() {
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.view = RailItem::Mail;
        let mut c = sample_reply();
        c.gen = 42;
        sh.composer = Some(c);

        // Docked: key_place is Composer, stops include PopOut iff supported.
        assert_eq!(sh.key_place(), crate::shortcuts::Place::Composer);
        assert_eq!(
            sh.composer.as_ref().unwrap().stops_for(false).contains(&CPart::PopOut),
            composer::popout_supported()
        );

        // Detached: main window key_place returns Mail so main-window shortcuts work (L3).
        let pl = ComposeWindow { monitor: None, x: 0, y: 0, w: 640.0, h: 640.0, maximized: false };
        sh.popout = Some(PopoutState::new(pl, 1.0, false, Fid::Comp(CPart::Body), PopoutOrigin::default(), 42, Instant::now(), false));
        assert_eq!(sh.key_place(), crate::shortcuts::Place::Mail);

        // Drop refusal checks (M7): detached composer's busy state refuses detached drops,
        // NOT main-window drops; generation mismatch also refuses detached drops.
        assert_eq!(sh.popout_drop_refusal(Some(42)), None);
        assert!(sh.popout_drop_refusal(Some(99)).unwrap().contains("changed"));

        sh.composer.as_mut().unwrap().busy = Some("Sending\u{2026}");
        assert!(sh.popout_drop_refusal(Some(42)).unwrap().contains("Wait until the composer is ready"));
        assert_eq!(sh.file_drop_refusal(), None, "main window drops are not blocked by detached composer busy state");

        sh.composer.as_mut().unwrap().busy = None;
        sh.comp.quitting = true;
        assert!(sh.popout_drop_refusal(Some(42)).unwrap().contains("mdmail is closing"));
    }

    /// M4c: Put-back lookup for a combined-mailbox (All inboxes) reply and a shared-mailbox reply
    /// resolves the source client via `row_client()`, queries the server with `unified::real_id()`,
    /// never opens a colliding id in the active account, and preserves virtual/shared folder targets.
    #[test]
    fn putback_lookup_routes_combined_and_shared_mailbox_replies_to_their_source() {
        use serde_json::json;
        use std::sync::{Arc, Mutex};

        type CallLog = Arc<Mutex<Vec<(String, Vec<String>)>>>;

        let active_calls: CallLog = Arc::new(Mutex::new(Vec::new()));
        let active_log = active_calls.clone();
        let active = Arc::new(jmap::Client::fake(
            "https://m4c-active.test",
            "acc-personal",
            &["urn:ietf:params:jmap:mail"],
            move |calls| {
                let acct = calls[0][1]["accountId"].as_str().unwrap_or("").to_string();
                let ids: Vec<String> = calls[0][1]["ids"].as_array().into_iter().flatten()
                    .filter_map(|v| v.as_str().map(String::from)).collect();
                active_log.lock().unwrap().push((acct.clone(), ids.clone()));
                if acct == "acc-shared-team" && ids == ["m-99"] {
                    return Ok(vec![json!(["Email/get", {
                        "list": [{"id": "m-99", "mailboxIds": {"mb-escalated": true}}]
                    }, "g"])]);
                }
                panic!("unexpected active-client lookup: acct={acct} ids={ids:?}");
            },
        ));

        let work_calls: CallLog = Arc::new(Mutex::new(Vec::new()));
        let work_log = work_calls.clone();
        let work = Arc::new(jmap::Client::fake(
            "https://m4c-work.test",
            "acc-work",
            &["urn:ietf:params:jmap:mail"],
            move |calls| {
                let acct = calls[0][1]["accountId"].as_str().unwrap_or("").to_string();
                let ids: Vec<String> = calls[0][1]["ids"].as_array().into_iter().flatten()
                    .filter_map(|v| v.as_str().map(String::from)).collect();
                work_log.lock().unwrap().push((acct, ids.clone()));
                assert_eq!(ids, ["m-42"], "must query server with unified::real_id, not qualified row id");
                Ok(vec![json!(["Email/get", {
                    "list": [{"id": "m-42", "mailboxIds": {"work-inbox": true}}]
                }, "g"])])
            },
        ));

        let active_key = active.login_key();
        let work_key = work.login_key();

        let mut sh = Shell::new(false);
        sh.session = Session::Live { client: active.clone() };

        // 1. Combined-mailbox (All inboxes) reply to a message from another login (`work`).
        //    Resolve via `reader_actions::route` (what `Shell::row_client` delegates to) without
        //    mutating the global unified pool across parallel tests.
        let combined_row = crate::unified::row_id(work_key, None, "m-42");
        let combined_origin = Some(crate::unified::FOLDER_ID);
        let source = super::reader_actions::route(&active, active_key, &combined_row, |login| {
            (login == work_key).then(|| work.clone())
        }).expect("route resolves second login");
        assert_eq!(source.login_key(), work_key);
        let loc = Shell::locate_answered_message(&source, &combined_row, combined_origin);
        assert_eq!(loc, crate::notify::Location::In(vec!["work-inbox".into()]));
        assert!(active_calls.lock().unwrap().is_empty(), "active account must not be queried for second login's row");
        assert_eq!(work_calls.lock().unwrap().as_slice(), &[("acc-work".into(), vec!["m-42".into()])]);
        let target = Shell::resolve_restore_folder(&combined_row, combined_origin, &["work-inbox".into()], active_key);
        assert_eq!(target.as_deref(), Some(crate::unified::FOLDER_ID), "combined-mailbox reply restores All inboxes");

        // 2. Shared-mailbox reply under the active login (`acc-shared-team`), moved to `mb-escalated`.
        let shared_row = crate::unified::row_id(active_key, Some("acc-shared-team"), "m-99");
        let shared_origin = crate::unified::row_id(active_key, Some("acc-shared-team"), "mb-support");
        let shared_client = sh.row_client(&shared_row).expect("row_client resolves shared account");
        assert_eq!(shared_client.account, "acc-shared-team");
        let shared_loc = Shell::locate_answered_message(&shared_client, &shared_row, Some(&shared_origin));
        assert_eq!(shared_loc, crate::notify::Location::In(vec!["mb-escalated".into()]));
        assert_eq!(
            active_calls.lock().unwrap().as_slice(),
            &[("acc-shared-team".into(), vec!["m-99".into()])],
            "shared lookup must target shared accountId with real id"
        );
        let shared_target = Shell::resolve_restore_folder(
            &shared_row, Some(&shared_origin), &["mb-escalated".into()], active_key,
        );
        assert_eq!(
            shared_target,
            Some(crate::unified::row_id(active_key, Some("acc-shared-team"), "mb-escalated")),
            "shared-mailbox folder target must stay qualified to the shared account"
        );
    }

    #[test]
    fn source_row_id_preserved_for_restore_and_recovery_without_mutating_of() {
        let active = jmap::Client::fake("https://m4c-draft.test", "acc-personal", &["urn:ietf:params:jmap:mail"], |_| Ok(vec![]));
        let shared = active.scoped("acc-shared-team");
        let work = jmap::Client::fake("https://m4c-work2.test", "acc-work", &["urn:ietf:params:jmap:mail"], |_| Ok(vec![]));
        let active_key = active.login_key();
        let work_key = work.login_key();

        // Composer keeps `of` as the raw server id while `restore_row_id()` prefers qualified `source_row_id`.
        let mut comp = sample_reply();
        comp.of = "m-same".into();
        let shared_row = crate::unified::row_id(active_key, Some("acc-shared-team"), "m-same");
        comp.source_row_id = Some(shared_row.clone());
        assert_eq!(comp.of, "m-same", "c.of must stay raw server id");
        assert_eq!(comp.restore_row_id(), Some(shared_row.as_str()));

        // A draft with no source id falls back to `of` (or None if empty).
        let mut plain = Composer::new("Draft", "", &crate::compose::Opening::default());
        assert_eq!(plain.restore_row_id(), None);
        plain.of = "m-plain".into();
        assert_eq!(plain.restore_row_id(), Some("m-plain"));

        // `qualify_draft_original` preserves shared-account, cross-login, and personal scoping.
        assert_eq!(
            Shell::qualify_draft_original(None, &shared, active_key, "acc-personal", "m-same"),
            shared_row
        );
        assert_eq!(
            Shell::qualify_draft_original(None, &work, active_key, "acc-personal", "m-same"),
            crate::unified::row_id(work_key, None, "m-same")
        );
        assert_eq!(
            Shell::qualify_draft_original(None, &active, active_key, "acc-personal", "m-same"),
            "m-same"
        );
        let draft_row = crate::unified::row_id(active_key, Some("acc-shared-team"), "d-1");
        assert_eq!(
            Shell::qualify_draft_original(Some(&draft_row), &shared, active_key, "acc-personal", "m-same"),
            shared_row
        );
    }
}
