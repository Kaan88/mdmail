//! Undo in the window: a mail action goes on the undo stack (`crate::undo`) and its toast
//! offers Undo; the toast's link undoes that action, Ctrl+Z (and Bulwark's `z` in the list or
//! the reader) the newest one still undoable, a held send included. A move is undone by
//! putting the rows back where they were and sending every message back to the folders it was
//! in (one `Email/set` in the account's write lane, after the action's own write); a mark or
//! tag by the opposite mark on the messages it changed, as any mark is made.
use super::*;
use crate::ui::actions;
use crate::undo::{self, Entry, MailUndo};
use std::time::Instant;

/// The glyph of a mail action's toast (the mockups' "Moved to Archive" has the archive box).
fn glyph(action: &str) -> &'static str {
    match action {
        "archive" => icons::ARCHIVE,
        "delete" => icons::DELETE,
        "spam" | "notspam" => icons::SPAM,
        "star" | "unstar" => icons::STAR,
        "read" | "unread" => icons::UNREAD,
        a if a.starts_with("tag:") || a.starts_with("untag:") => icons::TAG,
        _ => icons::MOVE_TO,
    }
}

impl Shell {
    /// An action that can be undone was made: it goes on the stack, and its toast (a move, a
    /// tag, a mark on several messages) offers Undo. The entry's number, for its write.
    pub(super) fn record_undo(&mut self, u: Option<MailUndo>) -> Option<u64> {
        let u = u?;
        let n = u.rows.len();
        let (text, action) = (u.text.clone(), u.action.clone());
        let seq = self.undo_stack.push(Entry::Mail(u), Instant::now());
        if undo::shows_toast(&action, n) {
            self.status = text.into();
            self.toasts.offer_undo(seq, glyph(&action));
        }
        Some(seq)
    }

    /// One group's write of action `seq` failed: its rows and counts are back already, so they
    /// leave the undo; the entry (and its toast) stays while other groups' messages remain.
    pub(super) fn undo_failed_group(&mut self, seq: u64, ids: &[String], deltas: &[(String, i64, i64)]) {
        if !self.undo_stack.drop_group(seq, ids, deltas) {
            self.hide_undo_mail_toast(seq);
        } else if let Some(Entry::Mail(undo)) = self.undo_stack.get(seq) {
            let keep = undo.ids();
            self.refresh_undo_mail_toast(seq, glyph(&undo.action), actions::undo_text(&undo.action, &keep, keep.len()));
        }
    }

    /// Ctrl+Z that no field took (`key`): the mail stack where mail has the keyboard
    /// ([`mail_undo_here`]), else only a held send, as before. True: something was undone.
    pub(super) fn ctrl_z(&mut self, cx: &mut Cx<'_, Msg>, focused: Option<Fid>) -> bool {
        if self.cal_on() && focused != Some(Fid::Search)
            && self.cal.page.as_ref().is_some_and(|p| !p.wants_text() && !p.popup_open())
        {
            if let Some(op) = self.cal_task_undo_op() {
                match op {
                    super::status::UndoOp::TaskPending => self.cal_undo_waiting_task_ticks(),
                    super::status::UndoOp::TaskSaving(batch) => self.cal_undo_saving_task_ticks(batch),
                    _ => self.run_status_action(cx),
                }
                cx.request_redraw_all();
                return true;
            }
        }
        if mail_undo_here(self.view, focused, self.fm.rename.is_some()) && self.can_undo() { return self.undo_last(cx); }
        if self.undo.is_some() && focused != Some(Fid::Search) { return self.undo_send(cx); }
        false
    }

    /// Whether Ctrl+Z has something to undo.
    pub(super) fn can_undo(&self) -> bool {
        let send_live = self.undo.as_ref().is_some_and(|u| Instant::now() < u.until);
        self.undo_stack.can_pop(Instant::now(), send_live)
    }

    /// Ctrl+Z / `z`: the newest action still undoable is undone. False: there was none.
    pub(super) fn undo_last(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        let now = Instant::now();
        let send_live = self.undo.as_ref().is_some_and(|u| now < u.until);
        // refused moments ago: this Ctrl+Z goes past them (they stay, for their toast's Undo)
        let skip: Vec<u64> = match self.rx.undo_skip.1 { Some(at) if now.saturating_duration_since(at) <= SKIP_AFTER => self.rx.undo_skip.0.clone(), _ => Vec::new() };
        let pick = undo_pick(&self.undo_stack, now, send_live, &skip, |u| self.undo_refused(u));
        match pick {
            None => false,
            // a login of its rows not connected: refused before anything changes, and it stays
            Some(Err((seq, why))) => {
                // only what is still refused stays skipped (a login back meanwhile: in order again)
                let mut skipped: Vec<u64> = skip.into_iter().filter(|s| matches!(self.undo_stack.get(*s), Some(Entry::Mail(u)) if self.undo_refused(u).is_some())).collect();
                skipped.push(seq);
                self.rx.undo_skip = (skipped, Some(now));
                self.status = format!("{why} Press Ctrl+Z again to skip it; Undo on its toast still works.").as_warning();
                cx.request_redraw_all();
                true
            }
            Some(Ok(seq)) => {
                self.rx.undo_skip = (Vec::new(), None);
                match self.undo_stack.take(seq) {
                    Some(Entry::Send) => {
                        let r = self.undo_send(cx);
                        // the draft being written could not be parked (`undo_send` keeps the send
                        // held): the send stays the newest thing Ctrl+Z reaches
                        if self.undo.as_ref().is_some_and(|u| Instant::now() < u.until) { self.undo_stack.push(Entry::Send, Instant::now()); }
                        r
                    }
                    Some(Entry::Mail(u)) => { self.undo_mail(cx, seq, u); true }
                    None => false,
                }
            }
        }
    }

    /// A toast's Undo link: its own action, wherever it is on the stack.
    pub(super) fn undo_entry(&mut self, cx: &mut Cx<'_, Msg>, seq: u64) {
        let refused = match self.undo_stack.get(seq) { Some(Entry::Mail(u)) => self.undo_refused(u), _ => None };
        if let Some(why) = refused { self.status = why.as_warning(); cx.request_redraw_all(); return; }
        match self.undo_stack.take(seq) {
            Some(Entry::Mail(u)) => self.undo_mail(cx, seq, u),
            Some(Entry::Send) => { self.undo_send(cx); }
            // gone (too old, signed out): the toast goes with it
            None => self.hide_undo_mail_toast(seq),
        }
    }

    /// The undo of `u` can't be sent now: a login of its rows is not connected here (checked for
    /// every account before anything changes, as an action is). The reason; None: it can go.
    fn undo_refused(&self, u: &MailUndo) -> Option<String> {
        if !matches!(self.session, Session::Live { .. }) { return None; }
        if !u.pending.is_empty() { return Some("The mail change is still being confirmed.".into()); }
        undo_refusal(u, |g| {
            let client = self.write_client(g)?;
            if g.first().is_some_and(|id| crate::shared_mail::is_shared(id)) {
                crate::shared_mail::account_writable(&client, &client.account)?;
            }
            Ok(())
        }).or_else(|| {
            if undo::moves(&u.action) { return None; }
            undo::keyword_undo(u).into_iter().find_map(|(action, ids)| {
                self.resolved_shared_action_error(&ids, &action, self.open.as_deref().unwrap_or(mail::CONV)).map(str::to_string)
            })
        })
    }

    /// Undoes mail action `u` (entry `seq`): locally at once, then on the server. "Action undone"
    /// only when every account's part was sent; else the status says what was not.
    fn undo_mail(&mut self, cx: &mut Cx<'_, Msg>, seq: u64, u: MailUndo) {
        self.hide_undo_mail_toast(seq);
        self.rx.last = format!("undo {} {}", u.action, u.ids().join(","));
        if u.rows.iter().any(|(_, m)| m.get("__restoreDestination").is_some()) {
            if let Session::Live { client } = &self.session {
                self.undo_guarded_move(cx, &u, client.clone(), client.login_key().to_owned());
                return;
            }
        }
        let sent = if undo::moves(&u.action) {
            self.undo_move(cx, &u)
        } else {
            // a mark or tag: the opposite one, through the usual path (counts, list, the write
            // in order); it is not an action of its own to undo
            let folder = self.mail_action_folder().to_string();
            let open = self.command_reader_id().unwrap_or("").to_string();
            let mut all = true;
            for (back, ids) in undo::keyword_undo(&u) {
                // account by account, each through the login and lane its action went through
                for (_, ids) in super::reader_actions::by_source(&ids) {
                    let p = actions::run_resolved(&ids, &back, &folder, &open, &ids);
                    all &= self.applied_quiet(cx, p, &ids);
                }
            }
            all
        };
        if sent {
            if self.demo && u.action.starts_with("untag:") && u.generation != mail::list_generation() {
                self.relist(cx);
            }
            self.status = "Action undone".into();
        }
        cx.request_redraw_all();
    }

    /// Wait for the server's current memberships before restoring moves with recorded destinations.
    fn undo_guarded_move(&mut self, cx: &mut Cx<'_, Msg>, u: &MailUndo, client: Arc<jmap::Client>, user: String) {
        use super::reader_actions::{pool_login, queue_restore, undo_groups, RestoreGuard};
        let loaded = mail::mailboxes().iter().filter_map(|m| m["id"].as_str().map(String::from)).collect::<Vec<_>>();
        let inbox = mail::role_folder("inbox");
        let groups = undo_groups(u, &loaded, inbox.as_deref());
        let progress = Arc::new(std::sync::Mutex::new((groups.len(), 0, Vec::new())));
        let active = client.clone();
        let done = move |result| {
            let (active, progress) = (active.clone(), progress.clone());
            post::hop(move |sh, cx| {
                if !sh.is_live(&active) { return; }
                let mut progress = progress.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(skipped) => progress.1 += skipped,
                    Err(error) => progress.2.push(error),
                }
                progress.0 -= 1;
                if progress.0 != 0 { return; }
                sh.status = conversation_undo_status(progress.1, &progress.2);
                sh.reload_folders();
                sh.sync_list();
                cx.request_redraw_all();
            });
        };
        self.status = "Restoring messages…".as_info();
        for (ids, patches) in groups {
            if let Err(error) = queue_restore(crate::writeq::global(), &client, &user, &ids, patches, RestoreGuard::Conversation, pool_login, done.clone()) {
                done(Err(error));
            }
        }
        cx.request_redraw_all();
    }

    /// The mark that undoes a mark: done as any action, with no undo of its own. True: sent.
    fn applied_quiet(&mut self, cx: &mut Cx<'_, Msg>, mut p: actions::Planned, ids: &[String]) -> bool {
        p.undo = None;
        let folder = self.open.clone().unwrap_or_default();
        self.applied(cx, p, ids, &folder, None)
    }

    /// A move undone: the rows back in the list (when it is the one they left), the folder
    /// counts back, and every message back in its folders on the server, account by account
    /// through the login and lane its action went through (`queue_restore`), never through the
    /// account on screen. True when every account's part was sent.
    fn undo_move(&mut self, cx: &mut Cx<'_, Msg>, u: &MailUndo) -> bool {
        if self.demo {
            demo::restore_tagged_moves(&u.rows);
            // a card deleted from an open conversation is the demo's again once undone (its
            // thread lists it again: `listed_thread`)
            for id in u.ids() { self.demo_out.gone.remove(&id); }
        }
        if mail::restore_rows(u.generation, &u.rows) {
            self.mlist.rebuild(mail::list_rows());
            // the rows came back above what the list kept in view: the first of them shows
            if let Some(r) = u.ids().first().and_then(|id| self.mlist.index_of(id)) { self.mlist.reveal(r); }
        }
        // an open conversation takes its card back at once (as it was: `conv_merged`'s returned cards)
        if self.reader.conv.is_some() { self.conv_refresh(cx); }
        actions::undo_counts(&u.deltas);
        self.folders_changed(cx);
        let Session::Live { client } = &self.session else { return true };
        let (session, user) = (client.clone(), client.login_key().to_owned());
        let loaded: Vec<String> = mail::mailboxes().iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
        let inbox = mail::role_folder("inbox");
        let mut all = true;
        for (ids, patches) in super::reader_actions::undo_groups(u, &loaded, inbox.as_deref()) {
            // nothing to send: the rows put back are not on the server either
            if patches.is_empty() { mail::unkeep(&ids); self.mlist.rebuild(mail::list_rows()); continue; }
            let (c, restored, kept_before) = (session.clone(), ids.clone(), u.kept.clone());
            use super::reader_actions::RestoreGuard;
            let guard = RestoreGuard::None;
            let queued = super::reader_actions::queue_restore(crate::writeq::global(), &session, &user, &ids, patches, guard, super::reader_actions::pool_login, move |res| {
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    match res {
                        Ok(_) => {
                            // kept until a sync begun from now on lands, then the server's list decides
                            mail::undo_written(&restored, &kept_before);
                            sh.writes_ok(); sh.reload_folders(); sh.sync_list();
                        }
                        Err(e) => {
                            // the server's own state is read again: the list and folders show what is true
                            sh.status = Status::error(format!("{}{}", undo_error(&e), super::reader_actions::account_note(&restored)));
                            // the rows put back are not on the server: they go with the reload
                            mail::unkeep(&restored);
                            sh.mlist.rebuild(mail::list_rows());
                            sh.writes_stale.failed();
                            sh.folders_changed(cx);
                            if !crate::writeq::unreachable(&e) { sh.writes_ok(); }
                        }
                    }
                    cx.request_redraw_all();
                });
            });
            if let Err(e) = queued {
                // a login gone since the undo was checked: nothing is sent, the rows go with the next sync
                self.status = format!("Could not undo: {e}").as_error();
                mail::unkeep(&ids);
                self.mlist.rebuild(mail::list_rows());
                all = false;
            }
        }
        all
    }

    /// The automation channel: `undo` (Ctrl+Z), `undo list` (the stack and the Undo toasts up),
    /// `undo toast` (the newest toast's Undo link).
    pub(super) fn undo_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        match rest.trim() {
            "" => if self.undo_last(cx) { format!("ok {}", self.rx.last) } else { "nothing to undo".into() },
            "list" => serde_json::json!({"stack": self.undo_stack.len(), "can": self.can_undo(), "toasts": self.undo_toasts()}).to_string(),
            "toast" => match self.undo_toasts().last().map(|t| t.1) {
                Some(seq) => { self.undo_entry(cx, seq); format!("ok {}", self.rx.last) }
                None => "no undo toast".into(),
            },
            _ => "usage: undo [list|toast]".into(),
        }
    }
}

fn conversation_undo_status(skipped: usize, errors: &[String]) -> Status {
    let mut status = if errors.is_empty() { Status::success("Action undone") } else { Status::error(undo_error(&errors.join("; "))) };
    if skipped > 0 {
        let noun = if skipped == 1 { "message" } else { "messages" };
        let skipped = format!("Skipped {skipped} {noun} because their folders changed.");
        if errors.is_empty() { return Status::warning(skipped); }
        status.append(&format!(" · {skipped}"));
    }
    status
}
/// How soon a second Ctrl+Z skips the entry the first one refused.
const SKIP_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// Why undo `u` can't be sent now, account by account (`write_ok` says whether rows of one account
/// can be written; `Shell::write_client`): the first account that can't, as the status says it;
/// None: every one can.
pub(super) fn undo_refusal(u: &MailUndo, write_ok: impl Fn(&[String]) -> Result<(), String>) -> Option<String> {
    super::reader_actions::by_source(&u.ids()).into_iter().find_map(|(_, g)| write_ok(&g).err()).map(|e| format!("Could not undo: {e}"))
}

/// What Ctrl+Z takes: the newest entry still undoable, past those in `skip` (refused by the
/// Ctrl+Z just before) while they are still refused: one whose login is back is in order again,
/// so nothing is undone out of order after a quick reconnect. Ok(its number) to undo it,
/// Err((its number, why)) when it is refused (`refused`; it stays on the stack), None: nothing.
pub(super) fn undo_pick(stack: &undo::Stack, now: Instant, send_live: bool, skip: &[u64], refused: impl Fn(&MailUndo) -> Option<String>) -> Option<Result<u64, (u64, String)>> {
    for (seq, e) in stack.candidates(now, send_live) {
        match e {
            Entry::Mail(u) => match refused(u) {
                Some(_) if skip.contains(&seq) => continue,
                Some(why) => return Some(Err((seq, why))),
                None => return Some(Ok(seq)),
            },
            Entry::Send => return Some(Ok(seq)),
        }
    }
    None
}

/// The status line for an undo the server refused: the server's reasons without the message ids
/// it names ("x1: It no longer exists." for each), one of each.
fn undo_error(e: &str) -> String {
    let mut why: Vec<&str> = Vec::new();
    for part in e.split("; ") {
        let r = part.split_once(": ").map_or(part, |(_, r)| r).trim();
        if !why.contains(&r) { why.push(r); }
    }
    format!("Could not undo: {}", why.join("; "))
}

/// Whether Ctrl+Z walks the mail undo stack: in Mail, with the keyboard in the list, its head,
/// the reader or the folder tree (or nowhere), and no rename field open. In a text field (the
/// composer's, search, Settings, Calendar, Contacts, a rename) it does not: there only a held
/// send is undone, as before. A multi-line box (the toolkit's `TextArea`: the composer's body,
/// a contact's notes, the Settings and event editors) takes Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z
/// itself before any of this sees them (checked in the app, v29-pin); so does a one-line field
/// with undo (K-undo, v30-pin) while it has typing to undo or redo. With none, the field leaves
/// the key alone (`textin::UndoPass`) and it comes here: a held send is still undone from the
/// Contacts search, the Settings search or the task box.
pub(super) fn mail_undo_here(view: RailItem, focused: Option<Fid>, renaming: bool) -> bool {
    view == RailItem::Mail && !renaming
        && matches!(focused, None | Some(Fid::List | Fid::ListHead(_) | Fid::Reader | Fid::ReaderDetails | Fid::Tree | Fid::GList | Fid::GReader | Fid::GSide))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(action: &str, ids: &[&str]) -> Entry {
        Entry::Mail(undo::capture(action, ids.iter().enumerate().map(|(i, id)| (i, serde_json::json!({"id": id, "mailboxIds": {"in": true}, "keywords": {}}))).collect(),
            1, vec![], None, false, false).expect("undoable"))
    }

    /// v31-xacct round 3: an undo of rows of a login that is not connected is refused with the
    /// reason, before anything; the account on screen's own rows are not held up by it.
    #[test]
    fn an_undo_is_refused_while_a_login_of_its_rows_is_not_connected() {
        let bob = crate::unified::row_id("undo-bob@example.test", None, "m1");
        let Entry::Mail(u) = entry("archive", &["p1", bob.as_str()]) else { unreachable!() };
        let bob_away = |g: &[String]| if g.iter().any(|i| i.contains("undo-bob")) { Err(super::super::reader_actions::not_connected("undo-bob@example.test")) } else { Ok(()) };
        let why = undo_refusal(&u, bob_away).expect("refused");
        assert!(why.starts_with("Could not undo: undo-bob@example.test is not connected"), "{why}");
        assert_eq!(undo_refusal(&u, |_| Ok(())), None);
        let Entry::Mail(own) = entry("archive", &["p2"]) else { unreachable!() };
        assert_eq!(undo_refusal(&own, bob_away), None, "only the account on screen's rows");
    }

    /// A refused undo stays; a second Ctrl+Z moments later goes past it to the next one.
    #[test]
    fn a_second_ctrl_z_skips_a_refused_undo() {
        let mut stack = undo::Stack::default();
        let now = Instant::now();
        let bob = crate::unified::row_id("skip-bob@example.test", None, "m1");
        let older = stack.push(entry("archive", &["p1"]), now);
        let newer = stack.push(entry("archive", &[bob.as_str()]), now);
        let refused = |u: &MailUndo| u.ids().iter().any(|i| i.contains("skip-bob")).then(|| "Could not undo: away".to_string());
        assert_eq!(undo_pick(&stack, now, false, &[], refused), Some(Err((newer, "Could not undo: away".into()))));
        assert!(stack.contains(newer), "the refused entry stays");
        assert_eq!(undo_pick(&stack, now, false, &[newer], refused), Some(Ok(older)), "skipped to the next");
        assert_eq!(undo_pick(&stack, now, false, &[newer, older], refused), Some(Ok(older)), "a skip of one that is not refused does not hold");
        // its toast's Undo still finds it
        assert!(stack.get(newer).is_some());
        // its login back: the skipped entry is the newest to undo again, before the older one
        assert_eq!(undo_pick(&stack, now, false, &[newer], |_| None), Some(Ok(newer)), "in order again after a reconnect");
    }

    #[test]
    fn a_refused_undo_names_no_ids() {
        assert_eq!(undo_error("guuaaabvf: It no longer exists."), "Could not undo: It no longer exists.");
        assert_eq!(undo_error("a1: It no longer exists.; b2: It no longer exists."), "Could not undo: It no longer exists.");
        assert_eq!(undo_error("The request timed out."), "Could not undo: The request timed out.");
    }

    #[test]
    fn ctrl_z_undoes_mail_only_where_mail_has_the_keyboard() {
        let mail = RailItem::Mail;
        for f in [None, Some(Fid::List), Some(Fid::Reader), Some(Fid::Tree), Some(Fid::ListHead(HeadPart::Refresh))] {
            assert!(mail_undo_here(mail, f, false), "{f:?}");
        }
        // text fields: the composer's, search, sign-in, and a rename open over the tree
        for f in [Some(Fid::Comp(crate::ui::composer::Part::Body)), Some(Fid::Search), Some(Fid::Settings), Some(Fid::Contacts), Some(Fid::Calendar), Some(Fid::Files)] {
            assert!(!mail_undo_here(mail, f, false), "{f:?}");
        }
        assert!(!mail_undo_here(mail, Some(Fid::Tree), true), "renaming a folder");
        for v in [RailItem::Calendar, RailItem::Contacts, RailItem::Files, RailItem::Settings] {
            assert!(!mail_undo_here(v, Some(Fid::List), false), "{v:?}");
            assert!(!mail_undo_here(v, None, false), "{v:?}");
        }
    }
}
