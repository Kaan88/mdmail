//! What the reader's toolbar, its menus and the mail keys do (U5), apart from the window:
//!
//! * [`tool_action`] / [`key_do`]: a button or key as a mail action (mail.rs names: archive,
//!   delete, spam, notspam, read, unread, star, unstar, tag:ID, untag:ID, move:ID) or a composer;
//! * [`run_local`]: the old action path (OLD main.rs apply_routed / apply_confirmed): the
//!   confirmation, the toggle resolved from the first message, the folder counts moved at once
//!   ([`crate::mail::count_deltas`], so the unread counts follow a mark or a move without waiting
//!   for the server) and the optimistic change of the list; the window then sends the plan
//!   (`mail::apply_remote` on a worker, a reload when the server refuses);
//! * [`Draft`]: the composer placeholder (U6 builds the composer): what it would open with;
//! * [`Picker`]: the "Move to" folder picker over `outline`;
//! * [`ThumbGuard`]: the attachment thumbnails' guard (the files view's rules);
//! * [`bar_of`]: a reader banner (`reader::RxBannerData`) as a toolkit `infobar`.
use super::reader_pane::Tool;
use crate::compose::ComposeKind;
use crate::mail;
use crate::ui_types::Raster;
use mdshared_ui::infobar::Severity;
use serde_json::Value;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// What a button or key asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Compose(Kind),
    Mail(String),
}

/// The composer kinds the reader opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Reply, ReplyAll, Forward }

impl Kind {
    pub fn primary_reply() -> Kind {
        if crate::settings::str_pref("defaultReplyMode", "reply") == "replyAll" { Kind::ReplyAll } else { Kind::Reply }
    }

    pub fn alternate_reply() -> Kind {
        if Self::primary_reply() == Kind::Reply { Kind::ReplyAll } else { Kind::Reply }
    }

    pub fn compose(self) -> ComposeKind {
        match self { Kind::Reply => ComposeKind::Reply, Kind::ReplyAll => ComposeKind::ReplyAll, Kind::Forward => ComposeKind::Forward }
    }
    pub fn label(self) -> &'static str {
        match self { Kind::Reply => "Reply", Kind::ReplyAll => "Reply all", Kind::Forward => "Forward" }
    }
}

/// The mail action of a toolbar button for the open message (`flagged`, `unread` its state,
/// `junk`: it is in Junk, where the spam button says "Not spam"). None: not a mail action.
pub fn tool_action(t: Tool, flagged: bool, unread: bool, junk: bool) -> Option<Do> {
    Some(match t {
        Tool::Reply => Do::Compose(Kind::Reply),
        Tool::ReplyAll => Do::Compose(Kind::ReplyAll),
        Tool::Forward => Do::Compose(Kind::Forward),
        Tool::Archive => Do::Mail("archive".into()),
        Tool::Delete => Do::Mail("delete".into()),
        Tool::Spam => Do::Mail(if junk { "notspam" } else { "spam" }.into()),
        Tool::Unread => Do::Mail(if unread { "read!" } else { "unread!" }.into()),
        Tool::Star => Do::Mail(if flagged { "unstar" } else { "star" }.into()),
        _ => return None,
    })
}

/// A mail key (Bulwark's: r reply, R / a reply all, f forward, s star, e archive, # / Delete
/// delete, u unread, I read, ! spam) as what it asks for.
pub fn key_do(text: &str) -> Option<Do> {
    action_do(crate::shortcuts::mail_key_action(text)?)
}

/// What a mail action of the key table (`shortcuts::Action::Mail`) does.
pub fn action_do(action: &str) -> Option<Do> {
    Some(match action {
        "reply" => Do::Compose(Kind::Reply),
        "reply-all" => Do::Compose(Kind::ReplyAll),
        "forward" => Do::Compose(Kind::Forward),
        // z undoes (the window's undo stack), not a mail action
        "undo" => return None,
        a => Do::Mail(a.to_string()),
    })
}

/// An action applied on this side: the plan for the server and the count changes made.
pub struct Planned {
    pub plan: mail::ApplyPlan,
    pub deltas: Vec<(String, i64, i64)>,
    pub count_changes: Vec<(String, Vec<(String, i64, i64)>)>,
    /// What a failure of the server write puts back in the list (`mail::settle`).
    pub revert: mail::Revert,
    /// How to undo it (None: a delete for good, or nothing that can be undone).
    pub undo: Option<crate::undo::MailUndo>,
}

/// Runs `action` on `ids` locally (UI thread): asks first where the settings want it (Err: the
/// question, shown until the same action comes again), resolves a toggle from the first
/// message, moves the folder counts and changes the list. `folder` is the open folder, `open`
/// the open message, `selection` all that was acted on.
pub fn run_local(ids: &[String], action: &str, folder: &str, open: &str, selection: &[String]) -> Result<Planned, String> {
    if ids.is_empty() { return Err("Nothing selected.".into()); }
    let destroys = action == "delete" && mail::delete_destroys(&mail::acting_role(folder, ids));
    mail::confirm_action(ids, action, destroys)?;
    Ok(run_confirmed(ids, action, folder, open, selection))
}

/// [`run_local`] for an action that is not asked about (a notification's button: there is
/// nowhere to press it again).
pub fn run_confirmed(ids: &[String], action: &str, folder: &str, open: &str, selection: &[String]) -> Planned {
    run_resolved(ids, &mail::resolve_toggle(ids, action), folder, open, selection)
}

/// [`run_confirmed`] with star / read already resolved (from a whole selection run in groups:
/// every group goes the same way).
pub fn run_resolved(ids: &[String], action: &str, folder: &str, open: &str, selection: &[String]) -> Planned {
    run_resolved_rows(ids, action, folder, open, selection, false)
}

pub fn run_resolved_rows(ids: &[String], action: &str, folder: &str, open: &str, selection: &[String], expanded: bool) -> Planned {
    run_resolved_rows_scoped(ids, action, folder, open, selection, expanded, None)
}

pub fn run_resolved_rows_scoped(ids: &[String], action: &str, folder: &str, open: &str, selection: &[String],
                                expanded: bool, original_scope: Option<&[(String, String)]>) -> Planned {
    let action = action.to_string();
    let msgs = mail::messages_for_counts(ids);
    let role = mail::acting_role(folder, ids);
    let delete_how = crate::settings::str_pref("deleteAction", "trash");
    let permanent = action == "delete" && (role == "trash" || (role == "junk" && crate::settings::bool_pref("permanentlyDeleteJunk", false)) || delete_how == "permanent");
    let read_after = action == "delete" && !permanent && delete_how == "trash-and-read";
    // the folder counts on screen are the active account's: another account's message (a unified
    // row) is in folders of its own, whose ids may be the same short ids as folders here
    let move_scope = if let Some(original) = original_scope {
        let ids: std::collections::HashSet<_> = ids.iter().map(|row| crate::unified::real_id(row)).collect();
        original.iter().filter(|(id, _)| ids.contains(id.as_str())).cloned().collect()
    } else if expanded && mail::uses_move_scope(&action) {
        mail::conversation_move_scope(ids)
    } else { vec![] };
    let target = mail::action_target(&action);
    let patch_style = !permanent && !mail::replaces_mailboxes(&action) && !move_scope.is_empty();
    let sources: std::collections::HashMap<_, _> = move_scope.iter().map(|(id, source)| (id.as_str(), source)).collect();
    let count_changes: Vec<_> = if ids.iter().any(|i| mail::foreign(i)) { vec![] } else {
        msgs.iter().filter_map(|m| {
            let id = m["id"].as_str()?;
            let mut count = m.clone();
            if let Some(source) = sources.get(crate::unified::real_id(id)).filter(|_| patch_style) {
                if let Some(boxes) = count["mailboxIds"].as_object_mut() {
                    boxes.retain(|folder, _| folder == *source || target.as_ref() == Some(folder));
                }
            }
            Some((id.to_string(), mail::count_deltas(&[count], &action, target.as_deref(), permanent, read_after)))
        }).collect()
    };
    let deltas = if expanded { count_changes.iter().flat_map(|(_, deltas)| deltas.iter().cloned()).collect() }
        else if ids.iter().any(|i| mail::foreign(i)) { Vec::new() }
        else { mail::count_deltas(&msgs, &action, target.as_deref(), permanent, read_after) };
    mail::adjust_counts(&deltas);
    // what each message was, before the change (an undo puts it back)
    let mut undo = crate::undo::capture(&action, mail::listed_rows(ids), mail::list_generation(), deltas.clone(),
        ids.first().and_then(|i| mail::shared_account(i)), permanent, read_after);
    // which of them the list kept listed (a move takes them out of that set)
    if let Some(u) = undo.as_mut() { u.kept = mail::kept_among(ids); }
    if let Some(u) = undo.as_mut() { u.text = undo_text(&action, ids, u.rows.len()); }
    let revert = mail::revert_for(ids, &action);
    let mut plan = mail::apply_local_scoped(ids, &action, folder, open, selection, &move_scope);
    if plan.permanent && original_scope.is_some() {
        plan.confirmed_delete.retain(|(id, confirmed)|
            sources.get(id.as_str()).is_some_and(|mailbox| confirmed.mailboxes().contains(mailbox)));
    }
    plan.expanded = expanded;
    plan.move_scope = move_scope;
    Planned { plan, deltas, count_changes, revert, undo }
}

/// The toast of `action` on `n` messages (of which `ids` are some): a move to another account's
/// folder names that account's folder (its id may name another folder here). The whole
/// selection's count when its groups are merged into one undo.
pub fn undo_text(action: &str, ids: &[String], n: usize) -> String {
    if let (Some(f), Some(first)) = (action.strip_prefix("move:"), ids.first().filter(|i| mail::foreign(i))) {
        let name = crate::unified::row_boxes(first).and_then(|b| b.iter().find(|m| m["id"] == f).and_then(|m| m["name"].as_str().map(String::from)));
        return crate::undo::move_toast(n, &name.unwrap_or_default());
    }
    crate::undo::toast_text(action, n)
}

/// A selection split by folder role (`mail::role_groups`) as the actions each group gets:
/// Spam leaves what is in Junk alone and Not spam what is not; the rest act as asked.
pub fn group_actions(groups: Vec<(String, Vec<String>)>, action: &str) -> Vec<(String, Vec<String>)> {
    groups.into_iter().filter(|(role, _)| match action {
        "spam" => role != "junk",
        "notspam" => role == "junk",
        _ => true,
    }).collect()
}

/// A risky attachment may be opened this long after it was asked about at the earliest ...
pub const RISKY_GAP: Duration = Duration::from_millis(600);
/// ... and the question goes away after this long.
pub const RISKY_TTL: Duration = Duration::from_secs(10);

/// The question "Open anyway?" about an attachment that can run a program.
#[derive(Clone, Debug)]
pub struct RiskyAsk {
    /// The message and the attachment it is about (as the message lists it; None for a link).
    pub msg: String,
    pub att: Option<serde_json::Value>,
    pub name: String,
    pub at: Instant,
    /// The keyboard is on "Open anyway" (else on Cancel).
    pub on_open: bool,
    /// A web link that could deceive (`webview::link_warning`): its address and why it is asked
    /// about; `name` is then its real host. None: an attachment.
    pub link: Option<(String, &'static str)>,
}

/// What a press (or Enter) on "Open anyway" does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RiskyPress { Open, Ignore, Expired }

impl RiskyAsk {
    /// `clicks`: the host's click count. The second click of a double click, and anything too
    /// soon after the question showed, is ignored: it was not an answer to it.
    pub fn press(&self, now: Instant, clicks: u32) -> RiskyPress {
        let age = now.saturating_duration_since(self.at);
        if age >= RISKY_TTL { RiskyPress::Expired }
        else if clicks >= 2 || age < RISKY_GAP { RiskyPress::Ignore }
        else { RiskyPress::Open }
    }
}

/// The server refused: the counts go back (the list is reloaded by the caller).
pub fn undo_counts(deltas: &[(String, i64, i64)]) {
    let back: Vec<(String, i64, i64)> = deltas.iter().map(|(id, t, u)| (id.clone(), -t, -u)).collect();
    mail::adjust_counts(&back);
}

/// What the composer would open with (the placeholder until U6).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub kind: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    /// The message it answers or forwards.
    pub of: String,
}

/// The composer's opening for `kind` of message `m` (compose.rs: Reply to the sender or
/// Reply-To, Reply all without the user's own login, Forward with no recipient). `me` is the
/// login, `mine` the user's addresses.
pub fn draft_for(kind: Kind, m: &Value, me: &str, mine: &[String]) -> Draft {
    let o = crate::compose::start(kind.compose(), Some(m), me, mine);
    Draft { kind: kind.label().into(), to: o.to, cc: o.cc, bcc: o.bcc, subject: o.subject, of: m["id"].as_str().unwrap_or("").into() }
}

/// The attachment thumbnails' guard (the files view's rules, `files_view::can_thumb`): only with
/// the setting on, for an image under the cap, one fetch per blob at a time, a blob that failed
/// is not asked again, and a thumbnail that lands for another login is not shown.
#[derive(Default)]
pub struct ThumbGuard {
    login: String,
    running: HashSet<String>,
    failed: HashSet<String>,
}

impl ThumbGuard {
    /// Whether to fetch blob `blob` of attachment `a` now for `login` (and it is marked running).
    pub fn want(&mut self, login: &str, a: &Value, on: bool) -> bool {
        if self.login != login { self.login = login.to_string(); self.running.clear(); self.failed.clear(); }
        let Some(blob) = a["blobId"].as_str() else { return false };
        let ok = crate::files_view::can_thumb(a["name"].as_str().unwrap_or(""), a["type"].as_str().unwrap_or(""), a["size"].as_u64().unwrap_or(0), true, on);
        if !ok || self.running.contains(blob) || self.failed.contains(blob) || crate::attachments::cached_thumb(blob).is_some() { return false; }
        self.running.insert(blob.to_string());
        true
    }

    /// A fetch for `login` came back: Some(thumbnail) to show, None when it failed (not asked
    /// again) or it is another login's.
    pub fn landed(&mut self, login: &str, blob: &str, res: Option<Raster>) -> Option<Raster> {
        if login != self.login { return None; }
        self.running.remove(blob);
        match res {
            Some(r) => { crate::attachments::remember_thumb(blob.to_string(), r.clone()); Some(r) }
            None => { self.failed.insert(blob.to_string()); None }
        }
    }
}

/// A banner's tone as the bar's severity (rose an error, amber a warning, mint done, the rest news).
/// Preserve link blocking for messages already marked as phishing.
pub fn links_off_at_open(message: &Value, carried: bool) -> bool {
    carried || message["keywords"]["$phishing"] == true || message["__bodyLinksOff"] == true
        || message["__unknownBodyPolicy"] == true
}

pub fn severity_of(tone: &str) -> Severity {
    match tone { "rose" => Severity::Error, "amber" => Severity::Warning, "mint" => Severity::Success, _ => Severity::Info }
}

/// A reader banner as a bar: its severity, title, message and its actions (id, label, enabled).
/// The bar draws two actions; a third (the invitation's Decline) is drawn beside them by the
/// reader (a toolkit ask).
pub fn bar_of(b: &crate::reader::RxBannerData) -> (Severity, String, String, Vec<(String, String, bool)>) {
    let title = if b.kicker.is_empty() { b.title.clone() } else { format!("{}: {}", b.kicker, b.title) };
    let msg = [b.detail.as_str(), b.extra.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n");
    (severity_of(&b.tone), title, msg, b.actions.iter().map(|a| (a.id.clone(), a.label.clone(), a.enabled)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_on_a_mixed_selection_goes_one_way_for_every_group() {
        use serde_json::json;
        mail::install_mailboxes("acc", "acc", vec![
            json!({"id": "in", "role": "inbox", "name": "Inbox"}), json!({"id": "ar", "role": "archive", "name": "Archive"})]);
        let load = mail::start_list(json!({"hasKeyword": "$flagged"}));
        let emails = vec![
            json!({"id": "a", "threadId": "a", "mailboxIds": {"in": true}, "keywords": {"$seen": true}}),
            json!({"id": "b", "threadId": "b", "mailboxIds": {"ar": true}, "keywords": {"$seen": true, "$flagged": true}}),
        ];
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails, total: 2, ..Default::default() });
        let ids = vec!["a".to_string(), "b".to_string()];
        // as act does: resolved once from the whole selection (the first is not starred: star)
        let action = mail::resolve_toggle(&ids, "star");
        assert_eq!(action, "star");
        for (_, g) in mail::role_groups(mail::STARRED, &ids) {
            let p = run_resolved(&g, &action, mail::STARRED, "", &ids);
            assert_eq!(p.plan.action, "star", "the Archive group (already starred) is not flipped");
        }
        for id in &ids { assert_eq!(mail::email(id).unwrap()["keywords"]["$flagged"], true, "{id} starred"); }
    }

    #[test]
    fn mark_as_read_and_unread_keys_name_one_state() {
        use serde_json::json;
        mail::install_mailboxes("acc", "acc", vec![json!({"id": "in", "role": "inbox", "name": "Inbox"})]);
        let load = mail::start_list(json!({"inMailbox": "in"}));
        let emails = vec![
            json!({"id": "rd1", "threadId": "rd1", "mailboxIds": {"in": true}, "keywords": {"$seen": true}}),
            json!({"id": "un1", "threadId": "un1", "mailboxIds": {"in": true}, "keywords": {}}),
        ];
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails, total: 2, ..Default::default() });
        // Ctrl+Q on a message that is already read: it stays read (not flipped to unread)
        let ids = vec!["rd1".to_string()];
        assert_eq!(run_confirmed(&ids, "read!", "in", "rd1", &ids).plan.action, "read");
        assert_eq!(mail::email("rd1").unwrap()["keywords"]["$seen"], true);
        // Ctrl+U on an unread one: it stays unread
        let ids = vec!["un1".to_string()];
        assert_eq!(run_confirmed(&ids, "unread!", "in", "un1", &ids).plan.action, "unread");
        assert_ne!(mail::email("un1").unwrap()["keywords"]["$seen"], true);
    }

    #[test]
    fn an_archive_undone_puts_the_rows_back_where_they_were() {
        use serde_json::json;
        mail::install_mailboxes("acc", "acc", vec![
            json!({"id": "in", "role": "inbox", "name": "Inbox", "totalEmails": 3, "unreadEmails": 1}),
            json!({"id": "ar", "role": "archive", "name": "Archive", "totalEmails": 0, "unreadEmails": 0})]);
        let load = mail::start_list(json!({"inMailbox": "in"}));
        let emails = vec![
            json!({"id": "u1", "threadId": "u1", "mailboxIds": {"in": true}, "keywords": {"$seen": true}}),
            json!({"id": "u2", "threadId": "u2", "mailboxIds": {"in": true}, "keywords": {}}),
            json!({"id": "u3", "threadId": "u3", "mailboxIds": {"in": true}, "keywords": {"$seen": true}}),
        ];
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails, total: 3, ..Default::default() });
        let ids = vec!["u1".to_string(), "u3".to_string()];
        let p = run_confirmed(&ids, "archive", "in", "", &ids);
        assert_eq!(mail::list_ids(), ["u2"]);
        let u = p.undo.expect("an archive can be undone");
        assert_eq!(u.text, "2 messages archived");
        assert_eq!(u.ids(), ["u1", "u3"]);
        let inbox = || mail::mailboxes().into_iter().find(|m| m["id"] == "in").unwrap()["totalEmails"].as_i64();
        assert_eq!(inbox(), Some(1));
        // the window's undo of a move: rows and counts back, then the server patch
        assert!(mail::restore_rows(u.generation, &u.rows));
        undo_counts(&u.deltas);
        assert_eq!(mail::list_ids(), ["u1", "u2", "u3"], "back in their places");
        assert_eq!(inbox(), Some(3));
        assert_eq!(crate::undo::restore_patch(&u.rows[0].1, &u.action, u.read_after), json!({"mailboxIds": {"in": true}}));
        // a second undo of the same rows changes nothing
        assert!(!mail::restore_rows(u.generation, &u.rows));
        // another list since: nothing goes back locally (the sync after the write brings them)
        let p = run_confirmed(&["u2".to_string()], "archive", "in", "", &["u2".to_string()]);
        let u = p.undo.unwrap();
        let load = mail::start_list(json!({"inMailbox": "ar"}));
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails: vec![], total: 0, ..Default::default() });
        assert!(!mail::restore_rows(u.generation, &u.rows));
        assert!(mail::list_ids().is_empty());
    }

    #[test]
    fn a_similar_emails_group_row_acts_on_every_member_and_undo_puts_each_back_as_it_was() {
        use serde_json::json;
        let _s = crate::settings::CacheScope::new();
        mail::install_mailboxes("acc", "acc", vec![
            json!({"id": "in", "role": "inbox", "name": "Inbox", "totalEmails": 4, "unreadEmails": 1}),
            json!({"id": "tr", "role": "trash", "name": "Trash", "totalEmails": 0, "unreadEmails": 0})]);
        let load = mail::start_list(json!({"inMailbox": "in"}));
        assert!(load.collapse, "conversations are on");
        let pay = |id: &str, minute: u32, keywords: Value| json!({"id": id, "threadId": format!("t-{id}"),
            "from": [{"email": "no.reply@pay.example.net"}], "subject": "Payment edited",
            "receivedAt": format!("2024-06-15T12:{minute:02}:00Z"), "mailboxIds": {"in": true}, "keywords": keywords});
        let emails = vec![
            pay("g1", 9, json!({})),
            pay("g2", 8, json!({"$seen": true, "$flagged": true})),
            pay("g3", 7, json!({"$seen": true})),
            json!({"id": "o", "threadId": "t-o", "from": [{"email": "delia@example.org"}], "subject": "Invoice",
                "receivedAt": "2024-06-15T12:06:00Z", "mailboxIds": {"in": true}, "keywords": {"$seen": true}}),
        ];
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails, total: 4, ..Default::default() });
        let rows = mail::list_rows();
        assert_eq!(rows.iter().map(|r| (r.id.as_str(), r.similar_count())).collect::<Vec<_>>(), [("g1", Some(3)), ("o", None)]);
        // the row is what the list's keys and buttons take, as a conversation row: all its members
        let ids = mail::action_ids(&["g1".to_string()]);
        assert_eq!(ids, ["g1", "g2", "g3"]);
        let p = run_confirmed(&ids, "delete", "in", "g1", &["g1".to_string()]);
        assert_eq!(mail::list_ids(), ["o"], "the whole group went, the neighbour stayed");
        let u = p.undo.expect("a delete to Trash can be undone");
        assert_eq!(u.text, "3 messages moved to Trash");
        assert_eq!(u.ids(), ["g1", "g2", "g3"]);
        assert!(mail::restore_rows(u.generation, &u.rows));
        undo_counts(&u.deltas);
        assert_eq!(mail::list_ids(), ["g1", "g2", "g3", "o"], "back where they were");
        assert_eq!(mail::list_rows()[0].similar_count(), Some(3), "and folded again");
        // each member keeps its own flags: the read mark reaches all three, its undo only the unread one
        let ids = mail::action_ids(&["g1".to_string()]);
        let u = run_resolved(&ids, &mail::resolve_row_toggle(&["g1".to_string()], "read"), "in", "", &ids).undo.unwrap();
        assert!(ids.iter().all(|id| mail::email(id).unwrap()["keywords"]["$seen"] == true));
        assert_eq!(crate::undo::keyword_undo(&u), vec![("unread".to_string(), vec!["g1".to_string()])]);
        assert_eq!(mail::email("g2").unwrap()["keywords"]["$flagged"], true, "the star stays on its own message");
        mail::forget_list();
    }

    #[test]
    fn a_star_undone_unstars_only_what_it_starred_and_a_delete_for_good_has_no_undo() {
        use serde_json::json;
        mail::install_mailboxes("acc", "acc", vec![json!({"id": "tr", "role": "trash", "name": "Trash"}), json!({"id": "in", "role": "inbox", "name": "Inbox"})]);
        let load = mail::start_list(json!({"inMailbox": "in"}));
        let emails = vec![
            json!({"id": "s1", "threadId": "s1", "mailboxIds": {"in": true}, "keywords": {}}),
            json!({"id": "s2", "threadId": "s2", "mailboxIds": {"in": true}, "keywords": {"$flagged": true}}),
        ];
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails, total: 2, ..Default::default() });
        let ids = vec!["s1".to_string(), "s2".to_string()];
        let u = run_resolved(&ids, "star", "in", "", &ids).undo.unwrap();
        let back = crate::undo::keyword_undo(&u);
        assert_eq!(back, vec![("unstar".to_string(), vec!["s1".to_string()])]);
        for (a, g) in back { run_resolved(&g, &a, "in", "", &g); }
        assert_ne!(mail::email("s1").unwrap()["keywords"]["$flagged"], true);
        assert_eq!(mail::email("s2").unwrap()["keywords"]["$flagged"], true, "it was starred before");
        // in Trash a delete is for good: nothing to undo
        let load = mail::start_list(json!({"inMailbox": "tr"}));
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails: vec![json!({"id": "t1", "threadId": "t1", "mailboxIds": {"tr": true}, "keywords": {}})], total: 1, ..Default::default() });
        assert!(run_resolved(&["t1".to_string()], "delete", "tr", "", &["t1".to_string()]).undo.is_none());
    }

    #[test]
    fn spam_on_a_mixed_selection_leaves_junk_alone() {
        let g = |r: &str, i: &str| (r.to_string(), vec![i.to_string()]);
        let groups = vec![g("inbox", "a"), g("junk", "b"), g("", "c")];
        let ids = |v: Vec<(String, Vec<String>)>| v.into_iter().flat_map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(ids(group_actions(groups.clone(), "spam")), ["a", "c"]);
        assert_eq!(ids(group_actions(groups.clone(), "notspam")), ["b"]);
        assert_eq!(ids(group_actions(groups, "delete")), ["a", "b", "c"]);
    }
    use serde_json::json;

    fn msg(id: &str, boxes: &[&str], seen: bool) -> Value {
        let mb: serde_json::Map<String, Value> = boxes.iter().map(|b| (b.to_string(), json!(true))).collect();
        json!({"id": id, "mailboxIds": mb, "keywords": if seen { json!({"$seen": true}) } else { json!({}) }, "from": [{"email": "ada@example.com"}], "subject": "S"})
    }

    #[test]
    fn buttons_and_keys_map_to_the_write_actions() {
        assert_eq!(tool_action(Tool::Archive, false, false, false), Some(Do::Mail("archive".into())));
        assert_eq!(tool_action(Tool::Delete, false, false, false), Some(Do::Mail("delete".into())));
        assert_eq!(tool_action(Tool::Spam, false, false, false), Some(Do::Mail("spam".into())));
        assert_eq!(tool_action(Tool::Spam, false, false, true), Some(Do::Mail("notspam".into())), "in Junk the button is Not spam");
        assert_eq!(tool_action(Tool::Star, true, false, false), Some(Do::Mail("unstar".into())));
        assert_eq!(tool_action(Tool::Star, false, false, false), Some(Do::Mail("star".into())));
        assert_eq!(tool_action(Tool::Unread, false, true, false), Some(Do::Mail("read!".into())));
        assert_eq!(tool_action(Tool::Unread, false, false, false), Some(Do::Mail("unread!".into())));
        assert_eq!(tool_action(Tool::ReplyAll, false, false, false), Some(Do::Compose(Kind::ReplyAll)));
        assert_eq!(tool_action(Tool::Newer, false, false, false), None);
        assert_eq!(key_do("r"), Some(Do::Compose(Kind::Reply)));
        assert_eq!(key_do("R"), Some(Do::Compose(Kind::ReplyAll)));
        assert_eq!(key_do("f"), Some(Do::Compose(Kind::Forward)));
        assert_eq!(key_do("e"), Some(Do::Mail("archive".into())));
        assert_eq!(key_do("#"), Some(Do::Mail("delete".into())));
        assert_eq!(key_do("!"), Some(Do::Mail("spam".into())));
        assert_eq!(key_do("u"), Some(Do::Mail("unread!".into())));
        assert_eq!(key_do("z"), None);
    }

    #[test]
    fn counts_follow_marks_and_moves() {
        let a = msg("1", &["inbox"], false);
        let b = msg("2", &["inbox", "work"], true);
        let d = |v: Vec<(String, i64, i64)>| { let mut v = v; v.sort(); v };
        assert_eq!(d(mail::count_deltas(&[a.clone(), b.clone()], "read", None, false, false)), vec![("inbox".into(), 0, -1)], "only the unread one counts");
        assert_eq!(d(mail::count_deltas(&[a.clone(), b.clone()], "unread", None, false, false)), vec![("inbox".into(), 0, 1), ("work".into(), 0, 1)]);
        assert_eq!(d(mail::count_deltas(&[a.clone()], "archive", Some("arch"), false, false)), vec![("arch".into(), 1, 1), ("inbox".into(), -1, -1)]);
        assert_eq!(d(mail::count_deltas(&[a.clone()], "delete", Some("trash"), false, true)), vec![("inbox".into(), -1, -1), ("trash".into(), 1, 0)], "trash and mark read");
        assert_eq!(d(mail::count_deltas(&[a.clone()], "delete", Some("trash"), true, false)), vec![("inbox".into(), -1, -1)], "for good");
        assert_eq!(d(mail::count_deltas(&[b.clone()], "move:x", Some("x"), false, false)), vec![("inbox".into(), -1, 0), ("work".into(), -1, 0), ("x".into(), 1, 0)]);
        // already in the target (and in another folder): the target gets nothing added
        assert_eq!(d(mail::count_deltas(&[b.clone()], "move:work", Some("work"), false, false)), vec![("inbox".into(), -1, 0)]);
        assert!(mail::count_deltas(&[a.clone()], "star", None, false, false).is_empty());
        assert!(mail::count_deltas(&[a], "tag:red", None, false, false).is_empty());
    }

    #[test]
    fn an_action_moves_the_counts_and_the_list_at_once() {
        let _s = crate::settings::CacheScope::new();
        mail::install_mailboxes("acc", "scope", vec![
            json!({"id": "inbox", "name": "Inbox", "role": "inbox", "totalEmails": 3, "unreadEmails": 2}),
            json!({"id": "arch", "name": "Archive", "role": "archive", "totalEmails": 0, "unreadEmails": 0}),
            json!({"id": "trash", "name": "Trash", "role": "trash", "totalEmails": 0, "unreadEmails": 0}),
        ]);
        let load = mail::start_list(json!({"inMailbox": "inbox"}));
        let page = crate::jmap::ListPage { emails: vec![msg("1", &["inbox"], false), msg("2", &["inbox"], false), msg("3", &["inbox"], true)], total: 3,
            threads: Default::default(), query_state: None, email_state: None, thread_state: None, can_calculate_changes: false, mail_scope: None };
        mail::list_landed_local(load.generation, page);
        let count = |id: &str| mail::folder_rows().into_iter().find(|f| f.id == id).map(|f| (f.total, f.unread));
        // mark read: the inbox's unread count goes down at once
        let p = run_local(&["1".into()], "read", "inbox", "1", &["1".into()]).unwrap();
        assert_eq!(p.plan.action, "read");
        assert_eq!(p.plan.ids, vec!["1".to_string()]);
        assert!(!p.plan.removed);
        assert_eq!(count("inbox"), Some((3, 1)));
        // the toggle resolves from the message: read now, so "read" turns into "unread"
        let p = run_local(&["1".into()], "read", "inbox", "1", &["1".into()]).unwrap();
        assert_eq!(p.plan.action, "unread");
        assert_eq!(count("inbox"), Some((3, 2)));
        // archive the open one: it leaves the list and the reader, Archive counts it
        let p = run_local(&["2".into()], "archive", "inbox", "2", &["2".into()]).unwrap();
        assert!(p.plan.removed && p.plan.close_reader);
        assert_eq!(count("inbox"), Some((2, 1)));
        assert_eq!(count("arch"), Some((1, 1)));
        assert!(mail::email("2").is_none());
        // the server refused: the counts go back
        undo_counts(&p.deltas);
        assert_eq!(count("inbox"), Some((3, 2)));
        // star never moves a count
        let p = run_local(&["3".into()], "star", "inbox", "", &["3".into()]).unwrap();
        assert_eq!(p.plan.action, "star");
        assert!(p.deltas.is_empty());
        assert_eq!(mail::email("3").unwrap()["keywords"]["$flagged"], json!(true));
    }

    #[test]
    fn a_risky_open_needs_a_second_deliberate_press() {
        let t0 = Instant::now();
        let q = RiskyAsk { msg: "m".into(), att: None, name: "invoice.pdf.hta".into(), at: t0, on_open: false, link: None };
        let ms = |n| t0 + Duration::from_millis(n);
        assert_eq!(q.press(ms(100), 1), RiskyPress::Ignore, "too soon");
        assert_eq!(q.press(ms(900), 2), RiskyPress::Ignore, "the second click of a double click");
        assert_eq!(q.press(ms(900), 1), RiskyPress::Open);
        assert_eq!(q.press(ms(10_000), 1), RiskyPress::Expired);
    }

    #[test]
    fn replies_carry_the_right_recipients() {
        let m = json!({"id": "m1", "subject": "Venue for the offsite",
            "from": [{"name": "Ada Fernwood", "email": "ada@example.com"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}, {"name": "Basil", "email": "basil@example.org"}],
            "cc": [{"name": "Delia", "email": "delia@example.org"}]});
        let mine = vec!["robin@example.com".to_string()];
        let r = draft_for(Kind::Reply, &m, "robin@example.com", &mine);
        assert!(r.to.contains("ada@example.com") && !r.to.contains("basil"), "{r:?}");
        assert!(r.cc.is_empty());
        assert!(r.subject.starts_with("Re:") && r.subject.contains("Venue"), "{}", r.subject);
        assert_eq!(r.of, "m1");
        let all = draft_for(Kind::ReplyAll, &m, "robin@example.com", &mine);
        let both = format!("{} {}", all.to, all.cc);
        assert!(both.contains("ada@example.com") && both.contains("basil@example.org") && both.contains("delia@example.org"), "{all:?}");
        assert!(!both.contains("robin@example.com"), "never to myself: {all:?}");
        // an alias identity (not the login) and the address the mail was delivered to are mine too
        let m2 = json!({"id": "m2", "subject": "Venue",
            "from": [{"name": "Ada", "email": "ada@example.com"}],
            "to": [{"name": "Me alias", "email": "Alias@Example.com"}, {"name": "Basil", "email": "basil@example.org"}],
            "cc": [{"name": "Fwd", "email": "fwd@relay.example"}],
            "headers": [{"name": "Delivered-To", "value": "fwd@relay.example"}]});
        let mine2 = vec!["robin@example.com".to_string(), "alias@example.com".to_string()];
        let all2 = draft_for(Kind::ReplyAll, &m2, "robin@example.com", &mine2);
        let both2 = format!("{} {}", all2.to, all2.cc).to_lowercase();
        assert!(both2.contains("ada@example.com") && both2.contains("basil@example.org"), "{all2:?}");
        assert!(!both2.contains("alias@example.com") && !both2.contains("fwd@relay.example"), "no own alias or delivery address: {all2:?}");
        let f = draft_for(Kind::Forward, &m, "robin@example.com", &mine);
        assert!(f.to.is_empty() && f.cc.is_empty());
        assert!(f.subject.to_lowercase().starts_with("fwd:"), "{}", f.subject);
    }

    #[test]
    fn thumbnails_are_fetched_once_and_only_for_their_login() {
        let mut g = ThumbGuard::default();
        let img = json!({"name": "p.png", "type": "image/png", "size": 2000, "blobId": "b1"});
        let big = json!({"name": "p.png", "type": "image/png", "size": 20_000_000, "blobId": "b2"});
        let pdf = json!({"name": "a.pdf", "type": "application/pdf", "size": 2000, "blobId": "b3"});
        assert!(!g.want("me", &img, false), "the setting is off");
        assert!(g.want("me", &img, true));
        assert!(!g.want("me", &img, true), "one fetch per blob");
        assert!(!g.want("me", &big, true), "over the cap");
        assert!(!g.want("me", &pdf, true));
        assert!(g.landed("me", "b1", None).is_none());
        assert!(!g.want("me", &img, true), "a failed blob is not asked again");
        let img2 = json!({"name": "q.png", "type": "image/png", "size": 2000, "blobId": "b9"});
        assert!(g.want("me", &img2, true));
        // the user switched accounts meanwhile: the late result is not shown
        assert!(g.want("other", &json!({"name": "r.png", "type": "image/png", "size": 10, "blobId": "b8"}), true));
        let r: Raster = std::sync::Arc::new(image::RgbaImage::new(2, 2));
        assert!(g.landed("me", "b9", Some(r.clone())).is_none());
        assert!(g.landed("other", "b8", Some(r)).is_some());
    }

    #[test]
    fn banners_map_to_bars() {
        let b = crate::reader::RxBannerData { id: "unsub".into(), tone: "amber".into(), kicker: "Newsletter".into(), title: "Unsubscribe?".into(), detail: "To: x".into(),
            actions: vec![crate::reader::RxAction { id: "confirm".into(), label: "Confirm".into(), style: 1, enabled: true }], ..Default::default() };
        let (sev, title, msg, acts) = bar_of(&b);
        assert_eq!(sev, Severity::Warning);
        assert_eq!(title, "Newsletter: Unsubscribe?");
        assert_eq!(msg, "To: x");
        assert_eq!(acts, vec![("confirm".into(), "Confirm".into(), true)]);
        assert_eq!(severity_of("rose"), Severity::Error);
        assert_eq!(severity_of("sky"), Severity::Info);
        assert!(links_off_at_open(&json!({"keywords":{"$phishing":true}}), false));
        assert!(links_off_at_open(&json!({}), true));
        assert!(!links_off_at_open(&json!({}), false));
    }
}
