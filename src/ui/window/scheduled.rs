//! A scheduled send in the reader: the banner over a message of the Scheduled view with Cancel
//! send, Edit and Reschedule, and what each does over `schedule.rs` (cancel the submission, the
//! message goes back to Drafts; Edit opens it in the composer; Reschedule picks a new time in the
//! composer's schedule picker and moves the release).
use super::*;
use super::folder_menu::Ask;
use crate::ui::reader_pane::BannerView;
use mdshared_ui::infobar::Severity;
use mdshared_ui::theme::Palette;
use crate::schedule::Act;
use crate::ui::composer_dialog::{Action as DialogAction, Dialog};
use super::status::StatusAction;

/// The window's part of it: the Reschedule picker (row, submission) and a write under way.
#[derive(Default)]
pub struct SchedUi {
    dialog: Option<(Dialog, String, String)>,
    busy: bool,
    /// (row, submission) of a reschedule the server did not answer: its banner waits for the
    /// list to be read again, as a new time may be set already.
    unsure: Option<(String, String)>,
    /// The client of that reschedule, for the check once the list was read again.
    unsure_client: Option<Arc<jmap::Client>>,
    /// The unsure one is a cancel that was not answered (the old send may still be held).
    unsure_cancel: bool,
    /// A cancelled send whose message did not go back to Drafts: the client and submission
    /// its Retry moves it with.
    restore: Option<(Arc<jmap::Client>, String)>,
}

const NOT_CONNECTED: &str = "That account is not connected right now.";

/// After an unanswered reschedule of `row` (its old submission `old`), what a read of the
/// Scheduled list tells.
#[derive(Debug, PartialEq)]
enum UnsureRead {
    /// Not the Scheduled list, or it still shows the old submission (a cached page): wait.
    Wait,
    /// The row has another submission: the new time was set.
    Done,
    /// The row is gone: ask the server whether it has a send for the message.
    Check,
}

fn unsure_read(scheduled_open: bool, listed: Option<Option<String>>, old: &str) -> UnsureRead {
    match listed {
        _ if !scheduled_open => UnsureRead::Wait,
        Some(Some(now)) if now != old => UnsureRead::Done,
        Some(_) => UnsureRead::Wait,
        None => UnsureRead::Check,
    }
}

/// The line when the message of an unanswered reschedule has no send on the server: it is in
/// Sent, not scheduled, and can go back to Drafts.
fn unscheduled_status(submission: String) -> Status {
    Status::error("The new time was not set, and the message is no longer scheduled. It is in Sent for now.")
        .with_action(StatusAction::MoveToDrafts(submission))
}

/// What a Retry of the move back to Drafts says, and whether Retry stays: only an answer that
/// settles it (done, gone, sent, not cancelled) ends it; a timeout or any other failure keeps it.
fn restore_retry_answer(submission: &str, res: Result<(), String>) -> (bool, Status) {
    match res {
        Ok(()) => (false, Status::success("The message is back in Drafts.")),
        Err(e) if e == jmap::DRAFTS_RESTORE_FAILED => (true, not_restored_status(submission.into())),
        Err(e) if jmap::restore_retry_settled(&e) => (false, format!("Could not move the message back to Drafts: {e}").as_error()),
        Err(e) => (true, Status::error(format!("Could not move the message back to Drafts: {e} It is in Sent for now."))
            .with_action(StatusAction::RetryDraftRestore(submission.into()))),
    }
}

/// The line for a cancel that went through whose message stayed out of Drafts, with its Retry.
fn not_restored_status(submission: String) -> Status {
    Status::error("The send is cancelled, but the message could not be moved back to Drafts. It is in Sent for now.")
        .with_action(StatusAction::RetryDraftRestore(submission))
}

impl Shell {
    /// The banner of the open message when it is a held send in the Scheduled view.
    pub(super) fn scheduled_banner(&self) -> Option<BannerView> { self.scheduled_banner_of(self.reader.guard.current()) }

    fn scheduled_banner_of(&self, id: Option<&str>) -> Option<BannerView> {
        let id = id?;
        let row = mail::email(id);
        let (title, actions) = crate::schedule::reader_banner(self.open.as_deref(), row.as_ref())?;
        let unsure = self.sched_unsure(id);
        let message = if self.sched.busy { "Working on it\u{2026}" }
            else if unsure { "The server did not answer. Refresh to see whether the new time was set." }
            else { "It has not been sent yet." }.to_string();
        let actions = actions.into_iter().map(|(a, l, _)| (a, l, !self.sched.busy && !unsure)).collect();
        Some(BannerView { key: "scheduled".into(), severity: Severity::Info, title, message, actions, closable: false })
    }

    /// Whether `row` still shows the submission of a reschedule the server did not answer.
    fn sched_unsure(&self, row: &str) -> bool {
        self.sched.unsure.as_ref().is_some_and(|(r, submission)| r == row
            && crate::schedule::submission_of(row).is_some_and(|(now, _)| now == *submission))
    }

    /// A banner button of the scheduled banner.
    pub(super) fn scheduled_action(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(act) = Act::from_id(id) else { return };
        if self.sched.busy { return; }
        let Some(row) = self.reader.guard.current().map(String::from) else { return };
        if self.sched_unsure(&row) {
            self.status = "Refresh first: the server did not say whether the new time was set.".as_warning();
            return cx.request_redraw_all();
        }
        let Some((submission, current)) = crate::schedule::submission_of(&row) else {
            self.status = "This message is no longer scheduled.".as_warning();
            return;
        };
        if self.demo {
            self.status = "Demo: nothing is held, so nothing was changed.".as_warning();
            return;
        }
        let Some(client) = self.reader_client() else {
            self.status = NOT_CONNECTED.as_error();
            return;
        };
        match act {
            Act::Cancel => self.ask_open(Ask::CancelSend { row, submission }),
            Act::Edit => {
                if self.composer.is_some() {
                    self.status = "Finish or close the message you are writing first.".as_warning();
                    return;
                }
                self.sched_cancel(cx, client, row, submission, true);
            }
            Act::Reschedule => {
                let max = client.max_delayed_send();
                if max == 0 {
                    self.status = "Scheduled send is not supported for this account.".as_warning();
                } else {
                    self.sched.dialog = Some((Dialog::reschedule(current, chrono::Local::now(), max), row, submission));
                }
            }
        }
        cx.request_redraw_all();
    }

    /// "Cancel send" was confirmed.
    pub(super) fn cancel_send_confirmed(&mut self, cx: &mut Cx<'_, Msg>, row: String, submission: String) {
        if self.reader.guard.current() != Some(row.as_str()) {
            self.status = "The message is no longer open. Open it again to cancel its send.".as_warning();
            return cx.request_redraw_all();
        }
        match self.reader_client() {
            Some(client) => self.sched_cancel(cx, client, row, submission, false),
            None => self.status = NOT_CONNECTED.as_error(),
        }
        cx.request_redraw_all();
    }

    /// Cancels the submission on a worker; with `edit` the message then opens in the composer.
    fn sched_cancel(&mut self, cx: &mut Cx<'_, Msg>, client: Arc<jmap::Client>, row: String, submission: String, edit: bool) {
        self.sched.busy = true;
        self.refresh_banners();
        let c = client.clone();
        std::thread::spawn(move || {
            let res = crate::schedule::cancel(&c, &submission, edit);
            post::hop(move |sh, cx| {
                sh.sched.busy = false;
                if !sh.is_live(&client) { sh.refresh_banners(); return cx.request_redraw_all(); }
                match res {
                    Err(e) if e == jmap::DRAFTS_RESTORE_FAILED => {
                        // it is no longer held: the reader closes and the Scheduled list loses
                        // it, as after a cancel that worked; Retry moves only it
                        sh.sched_gone(cx, &row);
                        sh.sched_not_restored(client, submission);
                    }
                    Err(e) => {
                        let sent = e.contains("already been sent");
                        sh.status = format!("Could not cancel the send: {e}").as_error();
                        // the list still shows it as held: read it again so the banner goes
                        if sent { sh.reload_list(); }
                    }
                    Ok(draft) => {
                        sh.sched_gone(cx, &row);
                        match (edit, draft) {
                            (true, Some(message)) if sh.composer.is_none() => {
                                // an account change in progress says so itself
                                if sh.draft_open_blocked(cx) { return; }
                                sh.compose_draft_from(cx, Some(&row), &message);
                                sh.status = if sh.composer.is_some() {
                                    Status::success("Send cancelled. Edit the message, then send or schedule it again.")
                                } else {
                                    Status::warning("Send cancelled. It is in Drafts; it could not be opened here.")
                                };
                            }
                            (true, _) => sh.status = Status::warning("Send cancelled. The message is in Drafts; it could not be opened here."),
                            (false, _) => sh.status = Status::success("Send cancelled. The message is back in Drafts."),
                        }
                    }
                }
                sh.refresh_banners();
                cx.request_redraw_all();
            });
        });
        cx.request_redraw_all();
    }

    /// The send `submission` was cancelled but its message is not back in Drafts: say so, with Retry.
    fn sched_not_restored(&mut self, client: Arc<jmap::Client>, submission: String) {
        self.sched.restore = Some((client, submission.clone()));
        self.status = not_restored_status(submission);
    }

    /// Retry on [`not_restored_status`]: the message of cancelled send `submission` goes back
    /// to Drafts; the send is not cancelled again.
    pub(super) fn sched_retry_restore(&mut self, cx: &mut Cx<'_, Msg>, submission: String) {
        let Some((client, _)) = self.sched.restore.clone().filter(|(_, s)| *s == submission) else {
            self.status = "Nothing to retry: look for the message in Sent.".as_warning();
            return cx.request_redraw_all();
        };
        if !self.is_live(&client) {
            self.status = Status::warning("Switch back to that account to try again.");
            return cx.request_redraw_all();
        }
        self.status = "Moving the message back to Drafts\u{2026}".as_info();
        let c = client.clone();
        std::thread::spawn(move || {
            let res = c.restore_canceled_submission(&submission);
            post::hop(move |sh, cx| {
                if !sh.is_live(&client) { return; }
                let (keep, status) = restore_retry_answer(&submission, res.map(|_| ()));
                sh.sched.restore = keep.then(|| (client, submission));
                sh.status = status;
                sh.reload_list();
                sh.reload_folders_from(true);
                cx.request_redraw_all();
            });
        });
        cx.request_redraw_all();
    }

    /// A list was read: after an unanswered reschedule, the Scheduled list says whether the new
    /// time was set; when the row is gone, the server is asked whether it still has a send for
    /// the message, and when it has none, Move to Drafts is offered.
    pub(super) fn sched_list_read(&mut self) {
        let Some((row, old)) = self.sched.unsure.clone() else { return };
        if self.sched.unsure_cancel { return self.sched_cancel_check(row, old); }
        let listed = mail::email(&row).map(|m| m["submissionId"].as_str().map(String::from));
        match unsure_read(self.open.as_deref() == Some("__scheduled"), listed, &old) {
            UnsureRead::Wait => {}
            UnsureRead::Done => { self.sched.unsure = None; self.sched.unsure_client = None; }
            UnsureRead::Check => {
                self.sched.unsure = None;
                let Some(client) = self.sched.unsure_client.take() else { return };
                if !self.is_live(&client) { return; }
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = c.rescheduled_submission(&row, &old);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&client) { return; }
                        match res {
                            Ok(Some(_)) => sh.status = Status::success("Checked: the server has a send for the message, so nothing else was changed."),
                            Ok(None) => {
                                sh.sched.restore = Some((client, old.clone()));
                                sh.status = unscheduled_status(old);
                            }
                            Err(e) => {
                                // the next read of the list checks again
                                sh.sched.unsure = Some((row, old));
                                sh.sched.unsure_client = Some(client);
                                sh.status = format!("Could not check the rescheduled message: {e} Refresh to check again.").as_error();
                            }
                        }
                        cx.request_redraw_all();
                    });
                });
            }
        }
    }

    /// After an unanswered cancel inside a reschedule: once the Scheduled list is read, one
    /// look at the old send says whether it is still held, cancelled or sent.
    fn sched_cancel_check(&mut self, row: String, old: String) {
        if self.open.as_deref() != Some("__scheduled") { return; }
        self.sched.unsure = None;
        let Some(client) = self.sched.unsure_client.take() else { return };
        if !self.is_live(&client) { return; }
        let c = client.clone();
        std::thread::spawn(move || {
            let res = c.submission_undo_status(&old);
            post::hop(move |sh, cx| {
                if !sh.is_live(&client) { return; }
                match res {
                    Ok(Some(s)) if s == "canceled" => {
                        sh.sched.unsure_cancel = false;
                        sh.sched.restore = Some((client, old.clone()));
                        sh.status = unscheduled_status(old);
                        sh.reload_list();
                    }
                    Ok(other) => {
                        sh.sched.unsure_cancel = false;
                        sh.status = match other.as_deref() {
                            Some("pending") => Status::success("Checked: the message is still scheduled, nothing was changed."),
                            Some("final") => "The message was already sent.".as_warning(),
                            _ => "This message is no longer scheduled.".as_warning(),
                        };
                        sh.reload_list();
                    }
                    Err(e) => {
                        sh.sched.unsure = Some((row, old));
                        sh.sched.unsure_client = Some(client);
                        sh.status = format!("Could not check the cancelled send: {e} Refresh to check again.").as_error();
                    }
                }
                cx.request_redraw_all();
            });
        });
    }

    /// The row left the Scheduled view (cancelled): the reader closes and the lists are read again.
    fn sched_gone(&mut self, cx: &mut Cx<'_, Msg>, row: &str) {
        if self.reader.guard.current() == Some(row) { self.close_reader(cx); }
        self.reload_list();
        self.reload_folders_from(true);
    }

    /// The picker's time was chosen: moves the release to it.
    fn sched_reschedule(&mut self, row: String, submission: String, at_ms: i64) {
        let Some(when) = chrono::DateTime::from_timestamp_millis(at_ms).map(|d| d.with_timezone(&chrono::Local)) else { return };
        if self.reader.guard.current() != Some(row.as_str()) {
            self.status = "The message is no longer open. Open it again to reschedule it.".as_warning();
            return;
        }
        let Some(client) = self.reader_client() else {
            self.status = NOT_CONNECTED.as_error();
            return;
        };
        self.sched.busy = true;
        self.refresh_banners();
        let c = client.clone();
        std::thread::spawn(move || {
            let res = crate::schedule::reschedule(&c, &submission, when);
            post::hop(move |sh, cx| {
                sh.sched.busy = false;
                if !sh.is_live(&client) { sh.refresh_banners(); return cx.request_redraw_all(); }
                let cancel_unknown = res.as_ref().is_err_and(|e| e == jmap::CANCEL_UNKNOWN);
                let unknown = cancel_unknown || res.as_ref().is_err_and(|e| e == jmap::RESCHEDULE_UNKNOWN);
                sh.sched.unsure_cancel = cancel_unknown;
                let stranded = res.as_ref().is_err_and(|e| e == jmap::DRAFTS_RESTORE_FAILED);
                sh.status = match res { Ok(said) => Status::success(said), Err(e) => Status::error(e) };
                // cancelled, in Sent, not back in Drafts: the same Retry as after a cancel
                if stranded { sh.sched_not_restored(client.clone(), submission.clone()); }
                if unknown {
                    // nothing more was changed: the row stays, its buttons off until the list says
                    sh.sched.unsure = Some((row, submission));
                    sh.sched.unsure_client = Some(client.clone());
                }
                // the row has a new submission (or is back in Drafts): the list is the server's again
                else if sh.reader.guard.current() == Some(row.as_str()) { sh.close_reader(cx); }
                sh.reload_list();
                sh.reload_folders_from(true);
                sh.refresh_banners();
                cx.request_redraw_all();
            });
        });
    }

    /// The Reschedule picker is open: every event is its.
    pub(super) fn sched_modal(&self) -> bool { self.sched.dialog.is_some() }

    pub(super) fn sched_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some((dialog, _, _)) = self.sched.dialog.as_mut() else { return false };
        if matches!(event, Event::Focus(false) | Event::Resize { .. } | Event::Scale(_)) { dialog.close_time_list(); }
        if matches!(event, Event::Focus(_) | Event::Resize { .. } | Event::Scale(_) | Event::CloseRequested | Event::Theme { .. } | Event::Contrast { .. } | Event::Wake(_)) { return false; }
        let action = dialog.event(cx, event);
        match action {
            DialogAction::Stay => {}
            DialogAction::Cancel => self.sched.dialog = None,
            DialogAction::SendAt(at) => {
                if let Some((_, row, submission)) = self.sched.dialog.take() { self.sched_reschedule(row, submission, at); }
            }
            DialogAction::PickTemplate(_) | DialogAction::Insert(..) | DialogAction::Save(_) => {}
        }
        cx.request_redraw_all();
        true
    }

    pub(super) fn draw_sched(&mut self, p: &mut Painter, pal: &Palette, window: Rect, hc: bool) {
        if let Some((dialog, _, _)) = self.sched.dialog.as_mut() { dialog.draw(p, pal, window, hc); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    fn held_row(id: &str) { held_row_as(id, "sub-1") }

    fn held_row_as(id: &str, submission: &str) {
        mail::install_mailboxes("acc", "acc", vec![json!({"id": "in", "role": "inbox", "name": "Inbox"})]);
        let load = mail::start_list(json!({"scheduled": true}));
        let emails = vec![json!({"id": id, "threadId": id, "mailboxIds": {"in": true}, "keywords": {"$seen": true},
            "submissionId": submission, "receivedAt": "2030-01-02T09:00:00Z"})];
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails, total: 1, ..Default::default() });
    }

    #[test]
    fn a_cancel_whose_move_failed_says_the_send_is_cancelled_and_offers_retry() {
        let status = not_restored_status("sub-9".into());
        assert!(status.text().starts_with("The send is cancelled, but the message could not be moved back to Drafts."), "{}", status.text());
        assert!(!status.text().contains("Could not cancel"));
        assert_eq!(status.action(), Some(&StatusAction::RetryDraftRestore("sub-9".into())));
        assert_eq!(status.action().unwrap().label(), "Retry");
    }

    #[test]
    fn a_retry_that_times_out_keeps_retry_and_only_a_settled_answer_ends_it() {
        let retry = Some(StatusAction::RetryDraftRestore("sub-9".into()));
        let (keep, status) = restore_retry_answer("sub-9", Err("The request timed out.".into()));
        assert!(keep, "a timeout says nothing about the message: Retry stays");
        assert_eq!(status.action(), retry.as_ref());
        let (keep, status) = restore_retry_answer("sub-9", Err(jmap::DRAFTS_RESTORE_FAILED.into()));
        assert!(keep);
        assert_eq!(status.action(), retry.as_ref());
        for settled in [jmap::CANCELED_SEND_GONE, jmap::ALREADY_SENT, jmap::SEND_NOT_CANCELLED] {
            let (keep, status) = restore_retry_answer("sub-9", Err(settled.into()));
            assert!(!keep && status.action().is_none(), "{settled}");
        }
        let (keep, status) = restore_retry_answer("sub-9", Ok(()));
        assert!(!keep && status.action().is_none());
    }

    #[test]
    fn after_an_unanswered_reschedule_a_gone_row_is_checked_and_can_go_to_drafts() {
        let old = "sub-1";
        assert_eq!(unsure_read(true, None, old), UnsureRead::Check, "the row left Scheduled: ask the server");
        assert_eq!(unsure_read(true, Some(Some("sub-2".into())), old), UnsureRead::Done);
        assert_eq!(unsure_read(true, Some(Some(old.into())), old), UnsureRead::Wait, "a cached page still shows the old one");
        assert_eq!(unsure_read(false, None, old), UnsureRead::Wait, "another folder's list says nothing");
        let status = unscheduled_status(old.into());
        assert!(status.text().contains("It is in Sent for now."));
        assert_eq!(status.action(), Some(&StatusAction::MoveToDrafts(old.into())));
        assert_eq!(status.action().unwrap().label(), "Move to Drafts");
    }

    #[test]
    fn an_unanswered_reschedule_keeps_the_row_but_holds_its_buttons_until_the_list_is_read() {
        held_row("held4");
        let mut shell = Shell::new(true);
        shell.open = Some("__scheduled".into());
        shell.sched.unsure = Some(("held4".into(), "sub-1".into()));
        let b = shell.scheduled_banner_of(Some("held4")).expect("the row keeps its banner");
        assert!(b.actions.iter().all(|a| !a.2), "no Cancel or Reschedule on a submission that may be gone");
        assert!(b.message.contains("Refresh"), "{}", b.message);
        // the list read again: the server's new submission, so the buttons are back
        held_row_as("held4", "sub-2");
        let b = shell.scheduled_banner_of(Some("held4")).unwrap();
        assert!(b.actions.iter().all(|a| a.2));
        assert_eq!(b.message, "It has not been sent yet.");
    }

    #[test]
    fn the_banner_shows_only_for_a_held_send_in_scheduled() {
        held_row("held1");
        let mut shell = Shell::new(true);
        shell.open = Some("__scheduled".into());
        let b = shell.scheduled_banner_of(Some("held1")).expect("banner in Scheduled");
        assert!(b.title.starts_with("Scheduled for "), "{}", b.title);
        assert_eq!(b.actions.iter().map(|a| (a.0.as_str(), a.1.as_str())).collect::<Vec<_>>(),
            vec![("cancel", "Cancel send"), ("edit", "Edit"), ("reschedule", "Reschedule")]);
        assert!(b.actions.iter().all(|a| a.2));
        shell.open = Some("in".into());
        assert!(shell.scheduled_banner_of(Some("held1")).is_none(), "not in another folder");
        shell.open = Some("__scheduled".into());
        assert!(shell.scheduled_banner_of(Some("other")).is_none(), "not for a row that is not held");
        assert!(shell.scheduled_banner_of(None).is_none());
        shell.sched.busy = true;
        assert!(shell.scheduled_banner_of(Some("held1")).unwrap().actions.iter().all(|a| !a.2), "buttons off while writing");
    }

    #[test]
    fn the_actions_map_to_the_banner_ids() {
        for a in [Act::Cancel, Act::Edit, Act::Reschedule] { assert_eq!(Act::from_id(a.id()), Some(a)); }
        assert_eq!(Act::from_id("images"), None);
        assert_eq!(crate::schedule::banner_text(Some(&json!({"receivedAt": "2030-01-02T09:00:00Z"}))), "", "no submission, no banner");
    }

    #[test]
    fn cancel_send_asks_first_and_reschedule_opens_the_picker() {
        held_row("held2");
        let mut shell = Shell::new(true);
        shell.ask_open(Ask::CancelSend { row: "held2".into(), submission: "sub-1".into() });
        let (title, body, button) = shell.ask_words(shell.fm.ask.as_ref().unwrap());
        assert_eq!((title.as_str(), button), ("Cancel this scheduled send?", "Cancel send"));
        assert!(body.contains("Drafts"));
        assert!(!shell.sched_modal());
        let now = chrono::Local.with_ymd_and_hms(2026, 12, 14, 7, 0, 0).unwrap();
        shell.sched.dialog = Some((Dialog::reschedule(None, now, 7 * 86400), "held2".into(), "sub-1".into()));
        assert!(shell.sched_modal());
        assert_eq!(shell.sched.dialog.as_ref().unwrap().0.title(), "Reschedule send");
    }
}
