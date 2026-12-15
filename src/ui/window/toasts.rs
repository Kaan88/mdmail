//! The status line as toasts: what the window says about what it just did ("Message sent.",
//! "Could not load the list: ...") is drawn as the toolkit's rich toasts (`overlay::toast_stack`,
//! the mockups' shell-toasts), at the bottom centre of the window, piling up to three, rising and
//! fading in and out. `status` stays the model (the automation channel reads it, Escape clears
//! it); this file turns a change of it into a toast, ticks the stack, and answers a press on a
//! toast's Undo link or close button. A sent message held for undo keeps the Undo link and counts
//! its seconds down; a mail action (archive, delete, move, spam, a tag, a mark on several) has
//! an Undo link too ("3 messages archived · Undo", the mockups' "Moved to Archive"), for its own
//! entry on the undo stack (`window/undoing.rs`), and only the newest such toast stays up.
use super::*;
use super::status::{Status, StatusAction, StatusKind};
use mdshared_ui::anim::Animator;
use mdshared_ui::overlay::{toast_stack, toast_stack_new, RichToast, Toast, ToastHit};
use mdshared_ui::slider;
use std::time::Instant;

/// How long a toast that says something went wrong stays at least.
pub(super) const TOAST_ERROR_SHOWS: Duration = Duration::from_secs(12);
/// A mail action's toast with its Undo link.
pub(super) const UNDO_SHOWS: Duration = Duration::from_secs(8);

/// How long a toast stays (Settings > Accessibility > Notification duration, `a11y::toast_secs`):
/// None until it is closed; one that says something went wrong at least [`TOAST_ERROR_SHOWS`].
pub(super) fn toast_shows(secs: u64, err: bool) -> Option<Duration> {
    if secs == 0 { return None; }
    let d = Duration::from_secs(secs);
    Some(if err { d.max(TOAST_ERROR_SHOWS) } else { d })
}

/// Everything a stack of toasts can touch in the frames to come: each toast's bounds with its
/// shadow and its rise, and above the topmost the room the toasts lifting out of a new toast's
/// way move into. None for no toast. Its own rectangle, not the window's, is what the stack's
/// motion damages.
pub(super) fn toast_envelope(bounds: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    use mdshared_ui::overlay::{STACK_GAP, TOAST_H};
    let mut all: Option<Rect> = None;
    for r in bounds.into_iter().filter(|r| r.w > 0.0 && r.h > 0.0 && r.x.is_finite() && r.y.is_finite()) {
        all = Some(all.map_or(r, |a| crate::ui::fx::union(a, r)));
    }
    let a = all?;
    let lift = TOAST_H + STACK_GAP;
    Some(Rect::new(a.x, a.y - lift, a.w, a.h + lift))
}

/// Where toasts can stand in `page`: the bottom strip the stack, its rise and its shadows fill
/// at most. A line said with nothing else to draw asks for this and no more.
pub(super) fn toast_zone(page: Rect) -> Rect {
    use mdshared_ui::overlay::{STACK_GAP, STACK_MAX, TOAST_H};
    let h = (STACK_MAX as f32 * (TOAST_H + STACK_GAP) + 96.0).min(page.h);
    Rect::new(page.x, page.bottom() - h, page.w, h)
}

/// The toasts on screen and what is needed to place and hit them.
pub(super) struct Toasts {
    stack: mdshared_ui::anim::Stack<Toast>,
    /// The status and action represented by the current toast.
    seen: Status,
    /// The toast for the current status, while it is up.
    key: Option<u64>,
    /// Each drawn toast's key and place, from the last draw.
    hits: Vec<(u64, RichToast)>,
    /// The status line's toast has no end time (Notification duration "Until I close them").
    endless: bool,
    /// The status line's toast has an action link.
    actioned: bool,
    /// The status line just set is a mail action's: its undo entry and the toast's glyph.
    undo_next: Option<(u64, &'static str)>,
    /// The mail action toasts up: (toast key, undo entry).
    undo_keys: Vec<(u64, u64)>,
    /// The one visible mail Undo toast keeps its original deadline when its count changes.
    undo_until: Option<Instant>,
    send_restore: Vec<(u64, String)>,
    send_restore_toast: Option<(u64, u64)>,
    /// The version whose "ready to install" notice was already said (once per version).
    pub(super) update_announced: String,
}

impl Toasts {
    pub(super) fn new() -> Toasts {
        Toasts { stack: toast_stack_new(), seen: Status::empty(), key: None, hits: Vec::new(), endless: false, actioned: false, undo_next: None, undo_keys: Vec::new(), undo_until: None, send_restore: Vec::new(), send_restore_toast: None, update_announced: String::new() }
    }

    /// The status line changed to `next` (None: cleared). The old line's toast goes when the line
    /// was cleared or when it had no end time (it would stay for good under the new one); else it
    /// keeps its time. `endless`: the new toast has no end time.
    fn status_changed(&mut self, next: Option<(Toast, Option<Instant>)>, endless: bool) {
        // a toast with an action link goes when something else is said: its link would answer the wrong line
        let actioned = std::mem::take(&mut self.actioned);
        if let Some(k) = self.key.take() {
            if next.is_none() || self.endless || actioned { self.stack.hide(k); }
        }
        self.endless = false;
        if let Some((toast, until)) = next {
            self.key = Some(self.stack.show(toast, until));
            self.endless = endless;
        }
    }

    /// The status line about to be set is mail action `seq`'s, shown with `glyph` and an Undo link.
    pub(super) fn offer_undo(&mut self, seq: u64, glyph: &'static str) { self.undo_next = Some((seq, glyph)); }

    fn show_mail_undo(&mut self, seq: u64, glyph: &'static str, text: &str, now: Instant) {
        // Keep only the latest mail Undo toast. Ctrl+Z can still reach the older entries.
        for (key, _) in std::mem::take(&mut self.undo_keys) { self.stack.hide(key); }
        let toast = Toast::new(text.to_string()).glyph(glyph).action("Undo").closable(true);
        let until = now + UNDO_SHOWS;
        self.status_changed(Some((toast, Some(until))), false);
        self.undo_until = Some(until);
        if let Some(key) = self.key { self.undo_keys.push((key, seq)); }
    }

    /// Keep one visible Retry for the oldest pending restore, even if ordinary toasts
    /// bumped it out of the stack. Resolving it brings the next submission's Retry up.
    fn sync_send_restore(&mut self) {
        let pending = self.send_restore.first().map(|(id, _)| *id);
        if self.send_restore_toast.is_some_and(|(id, key)|
            Some(id) == pending && self.stack.current().any(|(shown, _)| shown == key)) { return; }
        if let Some((_, key)) = self.send_restore_toast.take() { self.stack.hide(key); }
        if let Some((id, error)) = self.send_restore.first() {
            let key = self.stack.push(Toast::new(error.clone()).glyph(WARN).action("Retry"), None);
            self.send_restore_toast = Some((*id, key));
        }
    }

    /// The toast key of undo entry `seq`, while its toast is up.
    fn undo_key(&self, seq: u64) -> Option<u64> { self.undo_keys.iter().find(|x| x.1 == seq).map(|x| x.0) }

    fn see_status(&mut self, status: &Status) -> bool {
        if status == &self.seen { return false; }
        self.seen = status.clone();
        true
    }
}

/// The warning triangle (the mockups' ic-warn).
const WARN: &str = "M8 2.2l6.2 10.9a.6 .6 0 0 1-.5 .9H2.3a.6 .6 0 0 1-.5-.9zM8 6.4v3.4M7.825 11.7a.175 .175 0 1 0 .35 0a.175 .175 0 1 0-.35 0z";

/// A status line's toast: the sending toast with its Undo link and seconds left (`undo`), else
/// the text with a check or a warning, and a close button when `closable`.
fn status_toast_of(status: &Status, undo: Option<u32>, closable: bool) -> Toast {
    let t = Toast::new(status.text().to_string());
    if let Some(secs) = undo { return t.glyph(crate::ui::icons::SEND).action("Undo").countdown(Some(secs)); }
    let glyph = match status.kind() {
        StatusKind::Info => crate::ui::icons::INFO,
        StatusKind::Success => crate::ui::icons::CHECK_CIRCLE,
        StatusKind::Warning | StatusKind::Error => WARN,
    };
    let t = t.glyph(glyph).closable(closable);
    match status.action() { Some(a) => t.action(a.label()), None => t }
}
impl Shell {
    /// Tells the stack of a change of the status line, counts the Undo toast down, ticks the stack
    /// and asks for a wake when the next toast is due to go.
    pub(super) fn sync_toasts(&mut self, cx: &mut Cx<'_, Msg>) {
        let now = Instant::now();
        let hint_wait = self.switch_hint_due();
        let undo = self.undo_offered();
        let mail_undo = self.toasts.undo_next.take();
        // a toast that went (its time, its close button) takes its Undo link with it
        let stack = &self.toasts.stack;
        self.toasts.undo_keys.retain(|(k, _)| stack.current().any(|(c, _)| c == *k));
        // the same words again ("Message archived" twice) are a new action: a new toast
        if self.toasts.see_status(&self.status) || mail_undo.is_some() {
            // an Undo toast does not stay when something else is said
            if !undo { self.hide_undo_toast(); }
            if let (Some((seq, glyph)), false) = (mail_undo, self.status.is_empty()) {
                self.toasts.show_mail_undo(seq, glyph, self.status.text(), now);
            } else {
                // the line was cleared (Escape): its toast goes; said again: the old one keeps its
                // time, or goes when it had none
                let err = self.status.is_problem();
                // a switch's line stays for the whole switch, and has no close button
                let pinned = self.switch_line_shown();
                let next = (!self.status.is_empty()).then(|| {
                    let secs = crate::a11y::toast_secs(&settings::Settings::load().prefs);
                    let until = if undo || pinned { None } else { toast_shows(secs, err).map(|d| now + d) };
                    // a toast with no end time can always be closed
                    (self.status_toast(undo, err || (!undo && !pinned && until.is_none())), until)
                });
                // a problem with no end time stays until it is closed (it has its close button): only
                // an ordinary toast with no end time gives way to the next line
                let endless = !err && next.as_ref().is_some_and(|(_, until)| !undo && until.is_none());
                self.toasts.status_changed(next, endless);
                self.toasts.actioned = self.status.action().is_some() && self.toasts.key.is_some();
            }
        } else if undo {
            // the countdown moves in place
            if let Some(k) = self.toasts.key {
                let toast = self.status_toast(true, false);
                self.toasts.stack.replace(k, toast, None);
            }
        }
        self.toasts.sync_send_restore();
        if self.toasts.stack.tick(now) { cx.request_redraw_all(); }
        if let Some(at) = self.toasts.stack.deadline() {
            self.timers.arm_in(Timer::Toast, cx.now(), at.saturating_duration_since(now));
        }
        // the Esc hint of a slow switch is due: the timer wakes this again
        if let Some(wait) = hint_wait { self.timers.arm_in(Timer::Toast, cx.now(), wait); }
    }

    pub(super) fn offer_send_restore_retry(&mut self, submission: u64, error: &str) {
        self.toasts.send_restore.retain(|(id, _)| *id != submission);
        if !self.undo_offered() {
            self.toasts.status_changed(None, false);
            self.toasts.seen = Status::error(error);
        }
        self.toasts.send_restore.push((submission, error.to_string()));
        self.toasts.sync_send_restore();
    }

    pub(super) fn hide_send_restore_retry(&mut self, submission: u64) {
        self.toasts.send_restore.retain(|(id, _)| *id != submission);
        self.toasts.sync_send_restore();
    }

    pub(super) fn visible_send_retry(&self) -> Option<u64> {
        let (id, key) = self.toasts.send_restore_toast?;
        self.toasts.hits.iter().any(|(shown, toast)| *shown == key && toast.action.is_some()).then_some(id)
    }

    /// The toast for the status line now; `closable` gives it a close button (a problem, or a
    /// toast with no end time).
    fn status_toast(&self, undo: bool, closable: bool) -> Toast {
        status_toast_of(&self.status, undo.then(|| self.undo.as_ref().map(|u| u.until.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u32).unwrap_or(0)), closable)
    }

    /// The Undo toast goes when its offer is over.
    fn hide_undo_toast(&mut self) {
        if let Some(k) = self.toasts.stack.find(|t| t.text().ends_with("Message sent.")).map(|(k, _)| k) { self.toasts.stack.hide(k); }
    }

    /// The timer: a toast's time is up. When it was the status line's own, the line is empty again.
    pub(super) fn toast_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        self.sync_toasts(cx);
        if let Some(k) = self.toasts.key {
            if !self.toasts.stack.current().any(|(c, _)| c == k) {
                self.status.clear();
                self.toasts.seen.clear();
                self.toasts.key = None;
                // the switch's own line comes back when another one that replaced it is gone
                if self.switching && self.switch_line { self.set_switch_line(); self.sync_toasts(cx); }
            }
        }
        cx.request_redraw_all();
    }

    /// Draws the stack over the window (`page`), and notes where each toast's parts are.
    pub(super) fn draw_toasts(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, page: Rect) {
        let pal = self.col.pal;
        let anim: &mut Animator = cx.anim();
        let hover = match self.hover {
            Some(Target::Undo) => self.toasts.key.map(|k| (k, ToastHit::Action)),
            Some(Target::RetryUndoSend(submission)) => self.toasts.send_restore_toast
                .filter(|(id, _)| *id == submission).map(|(_, key)| (key, ToastHit::Action)),
            Some(Target::UndoMail(seq)) => self.toasts.undo_key(seq).map(|k| (k, ToastHit::Action)),
            Some(Target::StatusAction(key)) => Some((key, ToastHit::Action)),
            Some(Target::ToastClose(k)) => Some((k, ToastHit::Close)),
            _ => None,
        };
        // the stack's motion is its own group, so what else moves in the window can be told apart
        anim.group("toasts");
        let placed = toast_stack(p, &pal, page, &mut self.toasts.stack, anim, "toasts", hover);
        self.comp.undo_link = None;
        let undo_key = if self.undo_offered() { self.toasts.key } else { None };
        for (key, rt) in &placed {
            // a toast with no glyph of its own for the spinner: the sending toast turns one
            if Some(*key) == undo_key {
                if let Some(a) = rt.action { self.comp.undo_link = Some(a); }
                if let Some(g) = rt.glyph_rect() {
                    p.fill(g.inset(-1.0), pal.popup);
                    slider::draw_spinner(p, &pal, anim, "toast-spinner", g.cx(), g.cy(), 7.0);
                }
            }
        }
        anim.ungroup();
        // the stack moves in its own rectangle: the next frame of its motion draws only there.
        // Named while it moves (its place changed, or the animator says its group is in flight)
        let tag = mdshared_ui::anim::Id::new("toasts");
        let rects = |v: &[(u64, RichToast)]| v.iter().map(|(k, t)| (*k, t.rect)).collect::<Vec<_>>();
        let moving = rects(&placed) != rects(&self.toasts.hits) || anim.group_deadlines().iter().any(|&(g, _)| g == tag);
        if moving {
            if let Some(r) = toast_envelope(placed.iter().map(|(_, t)| t.presence_bounds())) { cx.animating(r); }
            // other motion in the window that names nothing (a chevron turning, a drop target's fade)
            // would stall under the strip: then the whole window, as before
            if cx.anim().ungrouped_deadline().is_some() {
                let (w, h) = cx.size();
                cx.animating(Rect::new(0.0, 0.0, w, h));
            }
        }
        self.toasts.hits = placed;
    }

    pub(super) fn toast_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.toasts.hits.iter().map(|(_, toast)| toast.rect)
    }

    /// Hit the whole painted card. Only currently active toasts expose their controls.
    pub(super) fn toast_at(&self, x: f32, y: f32) -> Option<Target> {
        let undo_key = if self.undo_offered() { self.toasts.key } else { None };
        for (key, rt) in &self.toasts.hits {
            let Some(hit) = rt.hit(x, y) else { continue; };
            if !self.toasts.stack.current().any(|(k, _)| k == *key) { return Some(Target::ToastBody(*key)); }
            match hit {
                ToastHit::Action if Some(*key) == undo_key => return Some(Target::Undo),
                ToastHit::Action => {
                    if let Some((id, _)) = self.toasts.send_restore_toast.filter(|(_, toast)| toast == key) {
                        return Some(Target::RetryUndoSend(id));
                    }
                    if Some(*key) == self.toasts.key && self.status == self.toasts.seen && self.status.action().is_some() {
                        return Some(Target::StatusAction(*key));
                    }
                    if let Some((_, seq)) = self.toasts.undo_keys.iter().find(|(toast, _)| toast == key) {
                        return Some(Target::UndoMail(*seq));
                    }
                }
                ToastHit::Close => return Some(Target::ToastClose(*key)),
                ToastHit::Body => {}
            }
            return Some(Target::ToastBody(*key));
        }
        None
    }

    /// The status toast's action link was pressed: its line goes and the action runs again (the
    /// run says its own line).
    pub(super) fn run_toast_action(&mut self, cx: &mut Cx<'_, Msg>, key: u64) {
        if self.toasts.key == Some(key) && self.status == self.toasts.seen { self.run_status_action(cx); }
    }

    pub(super) fn run_status_action(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(action) = self.status.action().cloned() else { return };
        // its toast goes with its line: a new try says its own
        match self.toasts.key { Some(k) => self.close_toast(k), None => self.status.clear() }
        match action {
            StatusAction::RetryMail(r) => {
                if !self.retry_belongs_here(&r) {
                    self.status = Status::warning("Switch back to that account to try again.");
                    return cx.request_redraw_all();
                }
                if r.folder == mail::SEARCH && (r.action == "delete" || r.move_scope.is_some()) {
                    // Retry the exact hits. Delete gets a fresh confirmation if their roles require one.
                    if !r.ids.iter().all(|id| mail::has_email(id)) {
                        self.status = Status::warning("The search results changed. Select the messages and try again.");
                        return cx.request_redraw_all();
                    }
                    use super::reading::MailTargets;
                    let targets = if r.expanded { MailTargets::Members(r.move_scope) } else { MailTargets::Messages };
                    self.act_on_targets(cx, r.ids, &r.action, &r.folder, r.confirmed && r.action != "delete", targets);
                } else {
                    self.act_in(cx, r.ids, &r.action, &r.folder, r.confirmed, r.expanded);
                }
            }
            StatusAction::Undo { login, op } => {
                if login != self.retry_login() {
                    self.status = Status::warning("Switch back to that account to undo it.");
                    return cx.request_redraw_all();
                }
                self.run_undo_op(cx, op);
            }
            StatusAction::RetryDraftRestore(submission) | StatusAction::MoveToDrafts(submission) => self.sched_retry_restore(cx, submission),
            StatusAction::QuitWithoutSaving => self.ask_open(super::folder_menu::Ask::QuitWithoutSaving),
            StatusAction::ReviewQuitDraft(draft) => self.ask_open(super::folder_menu::Ask::QuitDraft(draft)),
            StatusAction::Restart => {
                #[cfg(windows)]
                if let Err(e) = crate::updater::install_now() { self.status = e.as_error(); }
                self.refresh_update_settings(cx);
            }
        }
        cx.request_redraw_all();
    }

    /// The Undo link of a drag's toast: the change is put back as it was.
    fn run_undo_op(&mut self, cx: &mut Cx<'_, Msg>, op: UndoOp) {
        match op {
            UndoOp::CalendarMove { id, to, all_day, scope } => self.cal_undo_move(id, to, all_day, scope),
            UndoOp::CalendarRsvp { id, rid, scope, pid, status, note, expected_status, expected_note } =>
                self.cal_undo_rsvp(id, rid, scope, pid, status, note, expected_status, expected_note),
            UndoOp::TaskReopen { id, rid } => self.cal_undo_task(id, rid),
            UndoOp::TaskBatch(restore) => self.cal_undo_task_batch(restore),
            UndoOp::TaskPending => self.cal_undo_waiting_task_ticks(),
            UndoOp::TaskSaving(batch) => self.cal_undo_saving_task_ticks(batch),
            UndoOp::FolderOrder(patches) => self.folder_undo_order(cx, patches),
            UndoOp::FilesMove(plans) => self.files_undo_move(cx, plans),
        }
    }

    /// An Undo link for the change just made, for the account on screen.
    pub(super) fn undo_action(&self, op: UndoOp) -> StatusAction { StatusAction::Undo { login: self.retry_login(), op } }

    /// The login of the account on screen ("" when none is live): what a Retry belongs to.
    pub(super) fn retry_login(&self) -> String {
        match &self.session { Session::Live { client, .. } => client.login_key().to_owned(), _ => String::new() }
    }

    /// Whether Retry may run `r`: its rows belong to the account on screen.
    pub(super) fn retry_belongs_here(&self, r: &super::status::MailRetry) -> bool { r.login == self.retry_login() }

    /// A mail action to offer again from a failure, for the account on screen.
    pub(super) fn mail_retry(&self, ids: Vec<String>, action: &str, folder: &str, expanded: bool, confirmed: bool) -> super::status::MailRetry {
        super::status::MailRetry { ids, action: action.to_string(), expanded, move_scope: None, folder: folder.to_string(), confirmed, login: self.retry_login() }
    }

    pub(super) fn retry_mail_plan(&self, ids: Vec<String>, plan: &mail::ApplyPlan, folder: &str) -> super::status::MailRetry {
        let mut retry = self.mail_retry(ids, &plan.action, folder, plan.expanded, true);
        if folder == mail::SEARCH && plan.expanded && mail::uses_move_scope(&plan.action) {
            retry.move_scope = Some(select_retry_scope(&retry.ids, &plan.move_scope, crate::unified::real_id));
        }
        retry
    }

    /// The close button of toast `key`.
    pub(super) fn close_toast(&mut self, key: u64) {
        self.toasts.stack.hide(key);
        if self.toasts.key == Some(key) { self.status.clear(); self.toasts.seen.clear(); self.toasts.key = None; self.toasts.endless = false; }
    }

    /// The toast of mail action `seq` goes (it was undone, or its write failed); when it was the
    /// status line's own, the line is empty again.
    pub(super) fn hide_undo_mail_toast(&mut self, seq: u64) {
        if self.toasts.undo_next.is_some_and(|(pending, _)| pending == seq) { self.toasts.undo_next = None; }
        let Some(k) = self.toasts.undo_key(seq) else { return };
        self.toasts.undo_keys.retain(|x| x.0 != k);
        self.close_toast(k);
    }

    pub(super) fn refresh_undo_mail_toast(&mut self, seq: u64, glyph: &'static str, text: String) {
        let now = Instant::now();
        if self.toasts.undo_next.is_some_and(|(pending, _)| pending == seq) {
            self.toasts.undo_next = None;
            self.toasts.show_mail_undo(seq, glyph, &text, now);
        } else {
            let Some(key) = self.toasts.undo_key(seq) else { return };
            let Some(until) = self.toasts.undo_until.filter(|until| now < *until) else { return };
            if !self.toasts.stack.current().any(|(shown, _)| shown == key) { return; }
            self.toasts.stack.replace(key, Toast::new(text.clone()).glyph(glyph).action("Undo").closable(true), Some(until));
            if self.toasts.key != Some(key) { return; }
        }
        self.status = text.into();
        self.toasts.seen.clone_from(&self.status);
    }

    /// The mail action toasts up, newest last: (text, undo entry), for the automation channel.
    pub(super) fn undo_toasts(&self) -> Vec<(String, u64)> {
        self.toasts.undo_keys.iter().filter_map(|(k, seq)| self.toasts.stack.current().find(|(c, _)| c == k).map(|(_, t)| (t.text().to_string(), *seq))).collect()
    }

    /// The close button of toast `key`, as last drawn (its tooltip's anchor).
    pub(super) fn toasts_close_rect(&self, key: u64) -> Option<Rect> {
        self.toasts.hits.iter().find(|(k, _)| *k == key).and_then(|(_, rt)| rt.close)
    }

    /// Space for the preview's WebView to leave above the toast stack.
    pub(super) fn preview_toast_height(&self) -> f32 {
        use mdshared_ui::overlay::{STACK_GAP, STACK_MAX, TOAST_H};
        let count = self.toasts.stack.current().count().max(self.toasts.hits.len()).min(STACK_MAX);
        if count == 0 { 0.0 } else { 36.0 + count as f32 * (TOAST_H + STACK_GAP) }
    }

    pub(super) fn preview_undo_is_latest(&self, files_undo_at: Option<Instant>) -> bool {
        let now = Instant::now();
        let send_live = self.undo.as_ref().is_some_and(|u| now < u.until);
        preview_has_latest_undo(&self.undo_stack, now, send_live, self.undo_offered(), files_undo_at,
            |seq| self.toasts.undo_next.is_some_and(|(pending, _)| pending == seq)
                || self.toasts.undo_key(seq).is_some_and(|key| self.toasts.stack.current().any(|(k, _)| k == key)))
    }

    pub(super) fn toast_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let toast_target = |t| matches!(t, Target::Undo | Target::UndoMail(_) | Target::RetryUndoSend(_) | Target::StatusAction(_) | Target::ToastClose(_));
        let pressed = self.pressed.filter(|&t| toast_target(t));
        match *event {
            Event::Press { x, y, button: Button::Left, .. } => {
                let Some(target) = self.toast_at(x, y) else { return false };
                self.pressed = Some(target);
            }
            Event::Release { x, y, button: Button::Left } if pressed.is_some() => {
                self.pressed = None;
                if let Some(target) = pressed.filter(|&t| Some(t) == self.toast_at(x, y)) { self.activate(cx, target); }
            }
            Event::PressLost { .. } if pressed.is_some() => self.pressed = None,
            Event::PointerMove { x, y } => {
                let target = self.toast_at(x, y);
                if target.is_none() && !self.hover.is_some_and(toast_target) { return false; }
                self.hover = target;
                cx.request_redraw_all();
                return target.is_some();
            }
            _ => return false,
        }
        cx.request_redraw_all();
        true
    }

    /// Whether anything of the toasts is on screen or on its way.
    pub(super) fn toasts_shown(&self) -> bool { !self.toasts.stack.is_empty() }
}

fn preview_has_latest_undo(stack: &crate::undo::Stack, now: Instant, send_live: bool, send_offered: bool,
    files_undo_at: Option<Instant>, mail_offered: impl FnOnce(u64) -> bool) -> bool {
    let Some((seq, entry)) = stack.candidates(now, send_live).into_iter().next() else { return false };
    if files_undo_at.is_some_and(|at| stack.recorded_at(seq).is_some_and(|toast_at| at > toast_at)) { return false; }
    match entry {
        crate::undo::Entry::Send => send_offered,
        crate::undo::Entry::Mail(_) => mail_offered(seq),
    }
}

fn select_retry_scope<'a>(ids: &'a [String], scope: &[(String, String)], real_id: impl Fn(&'a str) -> &'a str) -> Vec<(String, String)> {
    let ids: std::collections::HashSet<_> = ids.iter().map(|row| real_id(row)).collect();
    scope.iter().filter(|(id, _)| ids.contains(id.as_str())).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r5_2_toast_arriving_after_press_cancels_the_settings_switch() {
        let _scope = crate::settings::CacheScope::new();
        let mut shell = Shell::new(true);
        let mut bmp = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(104., 40., 416., 440.);
        let tab = crate::settings::page::NOTIFICATIONS;
        let key = "emailNotificationSound";
        let mut page = crate::ui::settings_page::Page::new(false, crate::settings::Account::default());
        assert!(page.open_id(tab));
        let pal = shell.col.pal;
        for on in [true, false] {
            let i = page.row_by_key(tab, key).expect("Sound for new mail switch");
            let id = page.form.rows().iter().find_map(|row| match row {
                mdshared_ui::settings::Row::Toggle { id, label, .. } if label == "Sound for new mail" => Some(*id),
                _ => None,
            }).expect("form switch");
            let value = mdshared_ui::settings::Value::Bool(on);
            assert!(page.form.set_value(id, value.clone()));
            page.draw_page(&mut p, &pal, area, &shell.m, false, &mut Animator::new());
            let switch = page.control_rect_of(i, None).expect("visible switch");
            let (x, y) = (switch.cx(), switch.cy());
            let press = Event::Press { x, y, button: Button::Left, clicks: 1 };
            let release = Event::Release { x, y, button: Button::Left };
            assert!(shell.overlay_pointer(&press, None).is_none());
            page.press(x, y, Mods::default(), 1);
            let text = "530 messages moved to Quarterly receipts and archived on this computer.";
            let rt = mdshared_ui::overlay::Bubble::toast_with(&mut p, Rect::new(area.x, y - 100., area.w, 145.), None, text, None, None, true);
            assert!(rt.hit(x, y).is_some(), "the new toast must cover the switch at {x},{y}");
            let toast = shell.toasts.stack.show(Toast::new(text).closable(true), None);
            shell.toasts.hits.push((toast, rt));
            match shell.overlay_pointer(&release, None) {
                None => { page.release(x, y); }
                Some(None) => { page.cancel_pointer(); }
                Some(Some(target)) => panic!("the new toast stole the press: {target:?}"),
            }
            assert_eq!(page.form.value(id), Some(value), "release toggled the covered switch");
            shell.toasts.hits.clear();
        }
    }

    #[test]
    fn r3_2_status_toast_body_keeps_unread_mail_untouched() {
        let mut shell = Shell::new(true);
        let mut bmp = mdshared_text::Bitmap::new(620, 620);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let page = Rect::new(104., 40., 516., 580.);
        let text = "Changes saved to this computer.";
        let rt = mdshared_ui::overlay::Bubble::toast_with(&mut p, page, None, text, None, None, true);
        let key = shell.toasts.stack.show(Toast::new(text).closable(true), None);
        let close = rt.close.unwrap();
        let (x, y) = (365., 575.);
        assert_eq!(rt.hit(x, y), Some(ToastHit::Body));
        shell.toasts.hits.push((key, rt));
        assert_eq!(shell.toast_at(close.cx(), close.cy()), Some(Target::ToastClose(key)));
        shell.mlist.rebuild((0..12).map(|i| mail::Mail { id: i.to_string(), unread: true, ..Default::default() }).collect());
        let press = Event::Press { x, y, button: Button::Left, clicks: 1 };
        let release = Event::Release { x, y, button: Button::Left };
        let pressed = shell.overlay_pointer(&press, None);
        shell.toasts.hits.clear(); // the status can disappear between press and release
        let released = shell.overlay_pointer(&release, None);
        if pressed.is_none() && released.is_none() {
            shell.mlist.click(5, Mods::default());
            mail::mark_read_local(&mut shell.mlist.rows, "5");
        }
        assert_eq!(shell.mlist.rows.iter().filter(|row| row.unread).count(), 12);
        assert_eq!((pressed, released), (Some(None), Some(None)));
    }

    #[test]
    fn rereview_retry_indexes_message_ids_once() {
        let ids: Vec<_> = (0..32).map(|i| format!("m{i}")).collect();
        let scope: Vec<_> = ids.iter().map(|id| (id.clone(), "inbox".to_string())).collect();
        let count = std::cell::Cell::new(0);
        let selected = select_retry_scope(&ids, &scope, |id| { count.set(count.get() + 1); id });
        assert_eq!(selected, scope);
        assert_eq!(count.get(), ids.len());
    }

    #[test]
    fn the_zone_for_a_new_line_is_a_strip_at_the_foot_of_the_page() {
        let page = Rect::new(300.0, 0.0, 980.0, 800.0);
        let z = toast_zone(page);
        assert_eq!((z.x, z.w, z.bottom()), (page.x, page.w, page.bottom()));
        assert!(z.h < 0.3 * page.h);
        // a page shorter than the strip: the page
        assert_eq!(toast_zone(Rect::new(0.0, 0.0, 200.0, 50.0)).h, 50.0);
    }

    #[test]
    fn a_toasts_motion_damages_its_own_rectangle_not_the_window() {
        use mdshared_ui::overlay::{STACK_GAP, TOAST_H};
        // one toast at the bottom centre of a 1280 x 800 window
        let toast = Rect::new(440.0, 720.0, 400.0, TOAST_H);
        let bounds = toast.inset(-16.0);
        let env = toast_envelope([bounds]).unwrap();
        // it holds the toast with its shadow, and the room the toasts above move into
        assert!(env.x <= bounds.x && env.right() >= bounds.right() && env.bottom() >= bounds.bottom());
        assert!(env.y <= bounds.y - (TOAST_H + STACK_GAP));
        // and is a few per cent of the window
        assert!(env.w * env.h < 0.05 * 1280.0 * 800.0, "{env:?}");
        // none, or only empty ones: nothing
        assert_eq!(toast_envelope([]), None);
        assert_eq!(toast_envelope([Rect::default()]), None);
        // a stack: the envelope holds every toast
        let upper = bounds.inset(0.0);
        let upper = Rect::new(upper.x, upper.y - 44.0, upper.w, upper.h);
        let both = toast_envelope([bounds, upper]).unwrap();
        assert!(both.y <= upper.y && both.bottom() >= bounds.bottom());
    }

    #[test]
    fn search_review_partial_failure_updates_the_visible_undo_count() {
        let mut shell = Shell::new(true);
        let rows = vec![(0, json!({"id": "kept"})), (1, json!({"id": "failed"}))];
        let undo = crate::undo::capture("delete", rows, 1, vec![], None, false, false).unwrap();
        let seq = shell.record_undo(Some(undo)).unwrap();
        let toast = Toast::new(shell.status.text().to_string()).glyph(icons::DELETE).action("Undo");
        let until = Instant::now() + UNDO_SHOWS;
        let key = shell.toasts.stack.push(toast, Some(until));
        shell.toasts.undo_until = Some(until);
        shell.toasts.key = Some(key);
        shell.toasts.undo_keys.push((key, seq));
        shell.toasts.undo_next = None;
        shell.undo_failed_group(seq, &["failed".into()], &[]);
        let expected = crate::undo::toast_text("delete", 1);
        assert_eq!(shell.status.text(), expected);
        assert_eq!(shell.undo_toasts(), vec![(expected, seq)]);
        assert_eq!(shell.toasts.stack.deadline(), Some(until));
    }

    #[test]
    fn identical_restore_failures_keep_distinct_retry_actions_after_toast_eviction() {
        let mut toasts = Toasts::new();
        let error = "Could not restore to Drafts.".to_string();
        toasts.send_restore = vec![(1, error.clone()), (2, error)];
        toasts.sync_send_restore();
        let first = toasts.send_restore_toast.unwrap();
        for n in 0..4 { toasts.stack.push(Toast::new(format!("Ordinary toast {n}")), None); }
        toasts.sync_send_restore();
        let restored = toasts.send_restore_toast.unwrap();
        assert_eq!(restored.0, 1);
        assert_ne!(restored.1, first.1);
        toasts.send_restore.remove(0);
        toasts.sync_send_restore();
        let next = toasts.send_restore_toast.unwrap();
        assert_eq!(next.0, 2);
        assert_ne!(next.1, restored.1);
    }

    #[test]
    fn files_preview_only_routes_undo_to_the_latest_action_with_a_toast() {
        let now = Instant::now();
        let mut stack = crate::undo::Stack::default();
        stack.push(crate::undo::Entry::Send, now);
        assert!(preview_has_latest_undo(&stack, now, true, true, None, |_| false));
        assert!(!preview_has_latest_undo(&stack, now, true, true, Some(now + Duration::from_secs(1)), |_| false));
        assert!(!preview_has_latest_undo(&stack, now, true, false, None, |_| false));
        let mail = crate::undo::capture("delete", vec![(0, json!({"id": "m"}))], 1, vec![], None, false, false).unwrap();
        let seq = stack.push(crate::undo::Entry::Mail(mail), now);
        assert!(!preview_has_latest_undo(&stack, now, true, true, None, |_| false));
        assert!(preview_has_latest_undo(&stack, now, true, true, None, |offered| offered == seq));
    }

    #[test]
    fn a_toast_with_no_end_time_can_be_closed_and_goes_when_replaced() {
        let now = Instant::now();
        let mut t = Toasts::new();
        // Notification duration 0, "Until I close them": no end time, a close button
        let show = |t: &mut Toasts, text: &str| {
            let until = toast_shows(0, false).map(|d| now + d);
            assert!(until.is_none());
            t.status_changed(Some((status_toast_of(&Status::from(text), None, until.is_none()), until)), until.is_none());
        };
        show(&mut t, "Saving\u{2026}");
        show(&mut t, "Saved.");
        t.stack.tick(now + Duration::from_secs(5));
        let shown: Vec<&Toast> = t.stack.current().map(|(_, x)| x).collect();
        assert_eq!(shown.len(), 1, "the toast of Saving… went when Saved. replaced it");
        assert_eq!(shown[0], &status_toast_of(&Status::from("Saved."), None, true));
        assert_ne!(shown[0], &status_toast_of(&Status::from("Saved."), None, false), "it has its close button");
        // with an end time an ordinary toast keeps it and has no close button; a problem stays 12 s at least
        assert_eq!(toast_shows(5, false), Some(Duration::from_secs(5)));
        assert_eq!(toast_shows(5, true), Some(TOAST_ERROR_SHOWS));
        assert_eq!(toast_shows(60, true), Some(Duration::from_secs(60)));
        // cleared: it goes
        t.status_changed(None, false);
        assert_eq!(t.stack.current().count(), 0);
        // a problem with no end time is kept when the next line comes (endless is false for it)
        let err = status_toast_of(&Status::error("Could not save"), None, true);
        t.status_changed(Some((err.clone(), toast_shows(0, true).map(|d| now + d))), false);
        show(&mut t, "Saved.");
        t.stack.tick(now + Duration::from_secs(5));
        let mut texts: Vec<&str> = t.stack.current().map(|(_, x)| x.text()).collect();
        texts.sort();
        assert_eq!(texts, ["Could not save", "Saved."]);
    }

fn mail_retry(ids: Vec<String>, action: &str, expanded: bool) -> super::super::status::MailRetry {        super::super::status::MailRetry { ids, action: action.into(), expanded, move_scope: None, folder: String::new(), confirmed: true, login: "a@example.test".into() }    }
    /// Every failure T2 names renders as a warning (a problem with the warning glyph), whatever its words.
    #[test]
    fn each_listed_failure_wears_the_warning_glyph() {
        use super::super::status::says;
        let ids = vec!["a".to_string()];
        let cases = [
            says::file_open_failed("report.pdf", "the server said no"),
            says::open_failed("Work", "Mailbox/get failed"),
            says::mail_write_failed(super::super::reader_actions::not_connected("bob@example.test"), mail_retry(ids.clone(), "archive", false)),
            says::mail_rows_failed(true, 3, "a: refused", mail_retry(ids.clone(), "delete", false)),
            says::mail_rows_failed(false, 3, "a: refused", mail_retry(ids.clone(), "move", false)),
            says::sign_in_again("Work"),
            says::mail_write_failed("Could not archive: offline".into(), mail_retry(ids, "archive", false)),
            Status::error("Could not save task notes: offline"),
        ];
        for s in cases {
            assert!(s.is_problem(), "{}", s.text());
            let warn = Status::warning(s.text().to_string());
            let warn = match s.action() { Some(a) => warn.with_action(a.clone()), None => warn };
            assert_eq!(status_toast_of(&s, None, true), status_toast_of(&warn, None, true), "{}", s.text());
            assert_ne!(status_toast_of(&s, None, true), status_toast_of(&Status::success(s.text().to_string()), None, true), "{}", s.text());
        }
    }

    #[test]
    fn mail_write_failures_offer_retry_and_skipped_ones_are_a_warning() {
        use super::super::status::says;
        let ids = vec!["a".to_string(), "b".to_string()];
        let s = says::mail_write_failed("Could not archive: offline".into(), mail_retry(ids.clone(), "archive", true));
        assert_eq!(s.kind(), StatusKind::Error);
        assert_eq!(s.action(), Some(&StatusAction::RetryMail(mail_retry(ids.clone(), "archive", true))));
        assert_eq!(s.action().map(StatusAction::label), Some("Retry"));
        let skipped = says::mail_rows_failed(true, 3, "", mail_retry(ids.clone(), "delete", false));
        assert_eq!(skipped.kind(), StatusKind::Warning);
        assert!(skipped.contains("2 of 3 messages were skipped"));
        assert!(skipped.action().is_some());
        assert_eq!(says::mail_rows_failed(false, 3, "", mail_retry(ids, "move", false)).kind(), StatusKind::Error);
        assert_eq!(says::sign_in_again("Work").kind(), StatusKind::Warning);
    }

    #[test]
    fn a_retry_does_not_run_for_another_account_and_its_toast_goes_when_something_else_is_said() {
        let shell = Shell::new(true);
        let mut r = mail_retry(vec!["a".into()], "archive", false);
        r.login = "bob@example.test".into();
        assert!(!shell.retry_belongs_here(&r), "bare ids of one account must not act on another");
        r.login = shell.retry_login();
        assert!(shell.retry_belongs_here(&r));
        // an actioned toast does not stay under another line: its link would answer the wrong thing
        let now = Instant::now();
        let mut t = Toasts::new();
        let failed = Status::error("Could not archive").with_action(StatusAction::RetryMail(mail_retry(vec!["a".into()], "archive", false)));
        t.status_changed(Some((status_toast_of(&failed, None, true), None)), false);
        t.actioned = true;
        t.status_changed(Some((status_toast_of(&Status::from("Saved."), None, true), None)), false);
        t.stack.tick(now + Duration::from_secs(5));
        let texts: Vec<&str> = t.stack.current().map(|(_, x)| x.text()).collect();
        assert_eq!(texts, ["Saved."]);
    }

    #[test]
    fn errors_are_told_from_the_rest() {
        let toast = |s: Status| status_toast_of(&s, None, true);
        assert_eq!(toast(Status::warning("x")), toast(Status::error("x")), "both wear the warning glyph");
        assert_ne!(toast(Status::warning("x")), toast(Status::success("x")));
        assert_ne!(toast(Status::info("x")), toast(Status::success("x")));
        let retry = StatusAction::RetryMail(mail_retry(vec!["a".into()], "archive", false));
        assert_ne!(toast(Status::error("x").with_action(retry)), toast(Status::error("x")), "Retry is on the toast");
    }
    #[test]
    fn review_10_identical_task_batch_messages_refresh_the_undo_toast() {
        let mut toasts = Toasts::new();
        let batch = |id| Status::success("Task completed")
            .with_action(StatusAction::Undo { login: "account".into(), op: UndoOp::TaskBatch(vec![]) })
            .tied("task-batch", id);
        assert!(toasts.see_status(&batch(1)));
        assert!(!toasts.see_status(&batch(1)));
        assert!(toasts.see_status(&batch(2)));
    }
}
