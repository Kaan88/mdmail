//! Reader actions that operate on a message or one of its attachments.
use super::*;
use super::folder_menu::Ask;
use super::reading::Cmd;
use crate::{quick_rules, reader};
use mdshared_ui::menu::{self, Item};

/// Which login reads list row `id`: `None` the active one, else the other login it came from
/// (a unified-inbox row), and the shared account it came from, if any.
pub(super) fn row_source(id: &str, active: &str) -> (Option<String>, Option<String>) {
    (mail::owner(id).filter(|o| o != active), mail::shared_account(id))
}

/// The client that reaches list row `id` (`Shell::row_client`): the session's own (`session`,
/// signed in as `active`) or the row's other login (`login`: a connected one by name), scoped to
/// the shared account the row came from. Every read and write of the row goes through it, so a
/// mark-read on opening and a later action share one write lane (`writeq::key`).
pub(super) fn route(session: &Arc<jmap::Client>, active: &str, id: &str, login: impl Fn(&str) -> Option<Arc<jmap::Client>>) -> Option<Arc<jmap::Client>> {
    let (other, shared) = row_source(id, active);
    let c = match other {
        Some(o) => login(&o)?,
        None => session.clone(),
    };
    Some(match shared { Some(a) if a != c.account => Arc::new(c.scoped(&a)), _ => c })
}

/// A connected login of the unified pool by name (not one the server turned down).
pub(super) fn pool_login(login: &str) -> Option<Arc<jmap::Client>> {
    crate::unified::cached(login).filter(|c| !c.is_rejected())
}

/// The client the writes on rows `ids` go through (all of one account, [`by_source`]): the rows'
/// own login (`login` finds a connected one by name) addressed to their account ([`route`]), so
/// its write lane is that account's (`writeq::key`). `session` (signed in as `active`) is used
/// only for the account on screen's own rows. Err: why nothing can be written.
pub(super) fn owner_of(session: &Arc<jmap::Client>, active: &str, ids: &[String], login: impl Fn(&str) -> Option<Arc<jmap::Client>>) -> Result<Arc<jmap::Client>, String> {
    let Some(first) = ids.first() else { return Err("Nothing selected.".into()) };
    let src = write_source(first);
    if ids.iter().any(|i| write_source(i) != src) { return Err("These messages are in different accounts.".into()); }
    route(session, active, first, login).ok_or_else(|| not_connected(&mail::owner(first).unwrap_or_default()))
}

/// The server write of an action made locally on rows `ids` (`Shell::applied`): through their
/// own client ([`owner_of`]), in that account's lane, after its earlier writes. Err: nothing was
/// queued (why).
pub(super) fn queue_mail(q: &crate::writeq::Queues, session: &Arc<jmap::Client>, active: &str, ids: &[String], plan: mail::ApplyPlan,
                         login: impl Fn(&str) -> Option<Arc<jmap::Client>>, done: impl FnOnce(mail::ApplyPlan, crate::writeq::Res) + Send + 'static) -> Result<(), String> {
    let owner = owner_of(session, active, ids, login)?;
    crate::writeq::mail(q, &owner, plan, false, done);
    Ok(())
}

/// What undoing move `u` sends, account by account ([`by_source`]): each group's rows and the
/// patch that puts each message back into the folders it was in. The account on screen's
/// messages go back only into folders still there (`loaded`; else the Inbox, `inbox`); another
/// account's folders (a unified row) are not loaded here and are taken as they were. A message
/// left with no folder is not sent (an empty set is refused).
pub(super) fn undo_groups(u: &crate::undo::MailUndo, loaded: &[String], inbox: Option<&str>) -> Vec<(Vec<String>, Vec<(String, Value)>)> {
    by_source(&u.ids()).into_iter().map(|(src, ids)| {
        let selected: std::collections::HashSet<_> = ids.iter().map(String::as_str).collect();
        let patches = u.rows.iter().filter(|(_, m)| m["id"].as_str().is_some_and(|i| selected.contains(i))).filter_map(|(_, m)| {
            let id = m["id"].as_str()?;
            let mut p = if !src.is_empty() { crate::undo::restore_patch(m, &u.action, u.read_after) } else { crate::undo::restore_patch_in(m, &u.action, u.read_after, loaded, inbox)? };
            if let Some(destination) = m.get("__restoreDestination") { p["__restoreDestination"] = destination.clone(); }
            (p["mailboxIds"].as_object().is_some_and(|o| !o.is_empty())
                || m.get("__scopedRestore").is_some()).then(|| (crate::unified::real_id(id).to_string(), p))
        }).collect();
        (ids, patches)
    }).collect()
}

#[derive(Clone, Copy)]
pub(super) enum RestoreGuard { None, Conversation }

fn restore_conversation(w: &jmap::Client, patches: &[(String, Value)], shared: bool) -> Result<usize, String> {
    let mut skipped = 0;
    for batch in patches.chunks(w.max_get().min(w.max_set())) {
        skipped += restore_conversation_batch(w, batch, shared)?;
    }
    Ok(skipped)
}

fn restore_conversation_batch(w: &jmap::Client, batch: &[(String, Value)], shared: bool) -> Result<usize, String> {
    let ids = batch.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
    for _ in 0..4 {
        let (state, messages) = w.email_snapshot(&ids, &["id", "mailboxIds"])?;
        let by_id = messages.iter().filter_map(|m| Some((m["id"].as_str()?, m))).collect::<HashMap<_, _>>();
        let mut skipped = 0;
        let mut eligible = Vec::new();
        for (id, patch) in batch {
            let destination = &patch["__restoreDestination"];
            let still_there = by_id.get(id.as_str()).is_some_and(|m| {
                if let Some(folder) = destination.as_str() { m["mailboxIds"][folder] == true }
                else { destination.is_object() && m["mailboxIds"] == *destination }
            });
            if !still_there {
                skipped += 1;
                continue;
            }
            let mut patch = patch.as_object().cloned().unwrap_or_default();
            patch.remove("__restoreDestination");
            if !patch.is_empty() { eligible.push((id.clone(), Value::Object(patch))); }
        }
        if eligible.is_empty() { return Ok(skipped); }
        if shared { crate::shared_mail::check_restore(w, &eligible)?; }
        let update = eligible.iter().cloned().collect::<serde_json::Map<_, _>>();
        let Some(reply) = w.email_set_in_state(&state, json!({"update": update}))? else { continue; };
        for (id, _) in &eligible {
            if let Some(error) = reply["notUpdated"].get(id) { return Err(jmap::set_error(error)); }
            if reply["updated"].get(id).is_none() { return Err("The server did not confirm the restore.".into()); }
        }
        return Ok(skipped);
    }
    Err("The mailbox kept changing. Could not restore the messages.".into())
}
/// Queue one account's restore in its own write lane. The callback reports skipped messages.
pub(super) fn queue_restore(q: &crate::writeq::Queues, session: &Arc<jmap::Client>, active: &str, ids: &[String], patches: Vec<(String, Value)>, guard: RestoreGuard,
                            login: impl Fn(&str) -> Option<Arc<jmap::Client>>, done: impl FnOnce(Result<usize, String>) + Send + 'static) -> Result<(), String> {
    let owner = owner_of(session, active, ids, login)?;
    let shared = ids.first().is_some_and(|id| crate::shared_mail::is_shared(id));
    crate::writeq::other(q, &owner, move |w: &jmap::Client| {
        // the client is scoped to the rows' account: its own id is theirs
        let acct = w.account.clone();
        if matches!(guard, RestoreGuard::Conversation) { return restore_conversation(w, &patches, shared); }
        if shared { crate::shared_mail::check_restore(w, &patches)?; }
        let (_, bad) = w.update("Email/set", &acct, patches)?;
        if bad.is_empty() { Ok(0) } else { Err(bad.join("; ")) }
    }, done);
    Ok(())
}

/// Whether any of `ids` is a unified-inbox row of a login other than `active`.
#[cfg(test)]
pub(super) fn other_login_rows(ids: &[String], active: &str) -> bool {
    ids.iter().any(|id| row_source(id, active).0.is_some())
}

/// The account a list row's message is in, as far as writes go: "" for the account on screen
/// (a plain id, or a unified row of the active login's own account), else the unified source
/// (`unified::source_key`: another login, or a shared account).
pub(super) fn write_source(id: &str) -> String {
    if mail::foreign(id) { crate::unified::row_source_key(id).unwrap_or_default() } else { String::new() }
}

/// `ids` split by the account they are in ([`write_source`]), each group in list order, the
/// groups in the order their first row came. A selection over several logins is written login
/// by login, each through its own client and write lane.
pub(super) fn by_source(ids: &[String]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for id in ids {
        let k = write_source(id);
        match out.iter_mut().find(|(s, _)| *s == k) { Some((_, v)) => v.push(id.clone()), None => out.push((k, vec![id.clone()])) }
    }
    out
}

/// " in <login>" (" in <login>'s shared account") for rows of another account, "" for the account
/// on screen: what a failure of one account's part of a selection names.
pub(super) fn account_note(ids: &[String]) -> String {
    let Some(id) = ids.first().filter(|i| mail::foreign(i)) else { return String::new() };
    let login = mail::owner(id).unwrap_or_default();
    if mail::shared_account(id).is_some() { format!(" in {login}'s shared account") } else { format!(" in {login}") }
}

/// Why rows of `login` can't be changed now: that login is not connected here.
pub(super) fn not_connected(login: &str) -> String {
    format!("{login} is not connected right now, so its messages can't be changed. Nothing was changed.")
}

/// Why a move to a folder of another account is refused (the sidebar and the picker of the
/// account on screen hold its own folders only).
pub(super) const OTHER_ACCOUNT_FOLDER: &str = "Messages can only be moved to folders of their own account. Use Copy to and pick the other account to put a copy there.";

/// A move to folder `folder` of source `source` ([`write_source`]; "" the account on screen),
/// as an action: what the picker built for that account's folders gives `act_in`.
pub(super) fn move_in(source: &str, folder: &str) -> String {
    if source.is_empty() { format!("move:{folder}") } else { format!("movein:{source}\u{1f}{folder}") }
}

/// The account and folder of a move action: `move:<id>` is a folder of the account on screen,
/// `movein:<source>\u{1f}<id>` one of `source`'s. None for any other action.
pub(super) fn move_target(action: &str) -> Option<(String, String)> {
    if let Some(f) = action.strip_prefix("move:") { return Some((String::new(), f.to_string())); }
    let (src, f) = action.strip_prefix("movein:")?.split_once('\u{1f}')?;
    Some((src.to_string(), f.to_string()))
}

#[cfg(test)]
mod row_source_tests {
    use super::*;

    /// A unified row names its login and shared account; the active login's own rows (plain or
    /// prefixed) need no other client, another login's rows do.
    #[test]
    fn a_row_names_the_login_and_account_it_came_from() {
        let mine = crate::unified::row_id("alice@barbican.test", None, "m1");
        let group = crate::unified::row_id("alice@barbican.test", Some("g7"), "m2");
        let other = crate::unified::row_id("bob@barbican.test", None, "m3");
        let active = "alice@barbican.test";
        assert_eq!(row_source("m1", active), (None, None));
        assert_eq!(row_source(&mine, active), (None, None));
        assert_eq!(row_source(&group, active), (None, Some("g7".into())));
        assert_eq!(row_source(&other, active), (Some("bob@barbican.test".into()), None));
        assert!(!other_login_rows(&["m1".into(), mine.clone(), group], active));
        assert!(other_login_rows(&[mine, other], active));
    }

    type Calls = Arc<std::sync::Mutex<Vec<Value>>>;

    /// A client of `account` whose requests are recorded in `log` (method, accountId, args);
    /// Mailbox/get answers an Inbox and a Trash of that account.
    fn recording(account: &str, log: &Calls) -> Arc<jmap::Client> {
        let (log, acct) = (log.clone(), account.to_string());
        Arc::new(jmap::Client::fake("https://mail.example.test", account, &[], move |calls| {
            let mut out = Vec::new();
            for c in calls.as_array().cloned().unwrap_or_default() {
                log.lock().unwrap().push(c.clone());
                let name = c[0].as_str().unwrap_or("").to_string();
                out.push(match name.as_str() {
                    "Mailbox/get" => json!([name, {"list": [{"id": "in", "role": "inbox", "name": "Inbox"}, {"id": format!("trash-{acct}"), "role": "trash", "name": "Trash"}], "state": "s"}, c[2]]),
                    "Email/get" => json!([name, {"state": "s", "list": [{
                        "id": "m1", "mailboxIds": {format!("trash-{acct}"): true}
                    }]}, c[2]]),
                    "Email/set" if c[1]["update"].is_object() && !c[1]["update"].as_object().unwrap().is_empty() => {
                        let updated: serde_json::Map<_, _> = c[1]["update"].as_object().unwrap().keys()
                            .map(|id| (id.clone(), Value::Null)).collect();
                        json!([name, {"updated": updated}, c[2]])
                    }
                    "Email/set" if c[1]["destroy"].is_array() => json!([name, {"destroyed": c[1]["destroy"]}, c[2]]),
                    _ => json!([name, {"updated": {}}, c[2]]),
                });
            }
            Ok(out)
        }))
    }

    fn plan(action: &str, shared: Option<&str>) -> mail::ApplyPlan {
        mail::ApplyPlan { action: action.into(), expanded: false, move_scope: vec![], failures: vec![], not_sent: None, restore_patches: Default::default(), restore_destinations: Default::default(), ids: vec!["m1".into()], shared: shared.map(String::from), permanent: false, confirmed_delete: vec![], read_after: false, received: vec![],
            archive_mode: "single".into(), removed: false, close_reader: false, open_next: None }
    }

    /// v31-xacct: a shared account's row is marked read on opening and then marked unread: both
    /// go through the row's own client, in the shared account's one write lane, in that order,
    /// and never to the account on screen (before, the action went through the active
    /// account's lane and could overtake the mark-read, or change its own message "m1").
    #[test]
    fn restoring_a_conversation_rechecks_each_destination_after_state_mismatch() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let reads = AtomicUsize::new(0);
        let client = jmap::Client::fake("https://restore.example.test", "A", &[], move |req| {
            let args = &req[0][1];
            let tag = &req[0][2];
            Ok(vec![match req[0][0].as_str() {
                Some("Email/get") => {
                    let first = reads.fetch_add(1, Ordering::Relaxed) == 0;
                    json!(["Email/get", {"state": if first { "s1" } else { "s2" }, "list": [
                        {"id": "keep", "mailboxIds": {"t1": true}},
                        {"id": "moved", "mailboxIds": {if first { "t2" } else { "inbox" }: true}}
                    ]}, tag])
                }
                Some("Email/set") if args["ifInState"] == "s1" => {
                    assert_eq!(args["update"].as_object().unwrap().len(), 2);
                    json!(["error", {"type": "stateMismatch"}, tag])
                }
                Some("Email/set") => {
                    assert_eq!(args["ifInState"], "s2");
                    assert_eq!(args["update"], json!({"keep": {"mailboxIds/inbox": true, "mailboxIds/t1": null}}));
                    json!(["Email/set", {"updated": {"keep": null}}, tag])
                }
                _ => panic!("unexpected test request: {req}"),
            }])
        });
        let patches = [
            ("keep".into(), json!({"__restoreDestination": "t1", "mailboxIds/inbox": true, "mailboxIds/t1": null})),
            ("moved".into(), json!({"__restoreDestination": "t2", "mailboxIds/inbox": true, "mailboxIds/t2": null})),
        ];
        assert_eq!(restore_conversation(&client, &patches, false).unwrap(), 1);
    }
    #[test]
    fn plain_delete_and_dated_archive_undo_leave_later_folder_changes_alone() {
        for action in ["delete", "archive"] {
            let target = if action == "delete" { "trash" } else { "year" };
            let client = jmap::Client::fake("https://plain-undo.example.test", "A", &[], move |req| {
                let args = &req[0][1];
                let tag = &req[0][2];
                Ok(vec![match req[0][0].as_str() {
                    Some("Mailbox/get") => json!(["Mailbox/get", {"list": [
                        {"id": "trash", "role": "trash"}, {"id": "archive", "role": "archive"},
                        {"id": "year", "parentId": "archive", "name": "2040"}
                    ]}, tag]),
                    Some("Email/set") if args["ifInState"].is_null() => {
                        assert_eq!(args["update"]["kept"]["mailboxIds"], json!({target: true}));
                        json!(["Email/set", {"updated": {"kept": null, "moved": null}}, tag])
                    }
                    Some("Email/get") => json!(["Email/get", {"state": "fresh", "list": [
                        {"id": "kept", "mailboxIds": {target: true}},
                        {"id": "moved", "mailboxIds": {target: true, "other": true}}
                    ]}, tag]),
                    Some("Email/set") => {
                        assert_eq!(args["ifInState"], "fresh");
                        assert_eq!(args["update"], json!({"kept": {"mailboxIds": {"inbox": true}}}));
                        json!(["Email/set", {"updated": {"kept": null}}, tag])
                    }
                    _ => panic!("unexpected request {req}"),
                }])
            });
            let mut plan = plan(action, None);
            plan.ids = vec!["kept".into(), "moved".into()];
            if action == "archive" {
                plan.archive_mode = "year".into();
                plan.received = plan.ids.iter().map(|id| (id.clone(), "2040-02-07T00:00:00Z".into())).collect();
            }
            mail::apply_remote_record(&client, &mut plan).unwrap();
            assert!(plan.failures.is_empty());
            let rows = plan.ids.iter().enumerate().map(|(i, id)| (i, json!({"id": id, "mailboxIds": {"inbox": true}}))).collect();
            let mut stack = crate::undo::Stack::default();
            let undo = crate::undo::capture(action, rows, 0, vec![], None, false, false).unwrap();
            let seq = stack.push(crate::undo::Entry::Mail(undo), std::time::Instant::now());
            stack.completed(seq, &plan.ids, &plan.restore_patches, &plan.restore_destinations);
            let undo = stack.get(seq).and_then(|entry| match entry { crate::undo::Entry::Mail(u) => Some(u), _ => None }).unwrap();
            let groups = undo_groups(undo, &["inbox".into()], None);
            assert_eq!(restore_conversation(&client, &groups[0].1, false).unwrap(), 1);
        }
    }

    #[test]
    fn search_review_plain_move_undo_checks_the_recorded_destination() {
        let client = jmap::Client::fake("https://plain-move-undo.example.test", "own", &[], |req| {
            let args = &req[0][1];
            let tag = &req[0][2];
            Ok(vec![match req[0][0].as_str() {
                Some("Email/set") if args["ifInState"].is_null() => {
                    assert_eq!(args["update"]["m1"], json!({"mailboxIds": {"in": true}}));
                    json!(["Email/set", {"updated": {"m1": null}}, tag])
                }
                Some("Email/get") => json!(["Email/get", {"state": "new", "list": [
                    {"id": "m1", "mailboxIds": {"elsewhere": true}}
                ]}, tag]),
                _ => panic!("undo must skip the message that left the destination: {req}"),
            }])
        });
        let mut plan = plan("move:in", None);
        mail::apply_remote_record(&client, &mut plan).unwrap();
        assert_eq!(plan.restore_destinations.get("m1"), Some(&json!({"in": true})));
        let mut stack = crate::undo::Stack::default();
        let rows = vec![(0, json!({"id": "m1", "mailboxIds": {"trash": true}}))];
        let undo = crate::undo::capture("move:in", rows, 0, vec![], None, false, false).unwrap();
        let seq = stack.push(crate::undo::Entry::Mail(undo), std::time::Instant::now());
        stack.completed(seq, &plan.ids, &plan.restore_patches, &plan.restore_destinations);
        let Some(crate::undo::Entry::Mail(undo)) = stack.get(seq) else { panic!("missing undo") };
        let groups = undo_groups(undo, &["in".into(), "trash".into()], None);
        assert_eq!(restore_conversation(&client, &groups[0].1, false).unwrap(), 1);
    }

    #[test]
    fn rereview_archive_receipts_count_only_messages_that_moved() {
        let _prefs = settings::CacheScope::new();
        settings::set_pref("archiveMode", json!("single"));
        mail::install_mailboxes("own", "archive-count", vec![json!({"id": "ar", "role": "archive"})]);
        mail::set_rows_for_test(false, vec![
            json!({"id": "already", "mailboxIds": {"ar": true}}),
            json!({"id": "multi", "mailboxIds": {"ar": true, "work": true}}),
        ]);
        assert!(mail::already_in_single_archive("already"));
        assert!(!mail::already_in_single_archive("multi"));
        let client = jmap::Client::fake("https://archive-count.example.test", "own", &[], |req| {
            let args = &req[0][1];
            let tag = &req[0][2];
            Ok(vec![match req[0][0].as_str() {
                Some("Mailbox/get") => json!(["Mailbox/get", {"list": [{"id": "ar", "role": "archive"}]}, tag]),
                Some("Email/get") => json!(["Email/get", {"list": [
                    {"id": "already", "mailboxIds": {"ar": true}},
                    {"id": "moving", "mailboxIds": {"in": true}}
                ]}, tag]),
                Some("Email/set") => {
                    assert_eq!(args["update"], json!({"moving": {"mailboxIds/in": null, "mailboxIds/ar": true}}));
                    json!(["Email/set", {"updated": {"moving": null}}, tag])
                }
                _ => panic!("unexpected Archive request: {req}"),
            }])
        });
        let mut plan = plan("archive", None);
        plan.expanded = true;
        plan.ids = vec!["already".into(), "moving".into()];
        plan.move_scope = vec![("already".into(), "ar".into()), ("moving".into(), "in".into())];
        mail::apply_remote_record(&client, &mut plan).unwrap();
        assert!(plan.failures.is_empty());
        assert_eq!(plan.restore_destinations, [("moving".to_string(), json!("ar"))].into_iter().collect());
        assert_eq!(plan.unchanged_archive_rows(&plan.ids), ["already"]);
    }

    #[test]
    fn a_shared_rows_mark_read_and_next_action_share_one_lane_in_order() {
        let log: Calls = Default::default();
        let session = recording("A", &log);
        let row = crate::unified::row_id("alice@example.test", Some("G"), "m1");
        let no_other = |_: &str| -> Option<Arc<jmap::Client>> { None };
        let seen_c = route(&session, "alice@example.test", &row, no_other).expect("the shared account");
        let act_c = route(&session, "alice@example.test", &row, no_other).expect("the shared account");
        assert_eq!(crate::writeq::key(&seen_c), crate::writeq::key(&act_c));
        assert_eq!(crate::writeq::key(&act_c), crate::login_store::account_scope(session.login_key(), "G"));
        let q = crate::writeq::Queues::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let t1 = tx.clone();
        crate::writeq::seen(&q, &seen_c, &row, move |r| { let _ = t1.send(("seen", r)); });
        crate::writeq::mail(&q, &act_c, plan("unread", Some("G")), false, move |_, r| { let _ = tx.send(("unread", r)); });
        let done: Vec<_> = (0..2).map(|_| rx.recv_timeout(std::time::Duration::from_secs(10)).expect("a write finished")).collect();
        assert_eq!(done.iter().map(|d| d.0).collect::<Vec<_>>(), ["seen", "unread"]);
        assert!(done.iter().all(|d| d.1.is_ok()), "{done:?}");
        let calls = log.lock().unwrap().clone();
        let sets: Vec<_> = calls.iter().filter(|c| c[0] == "Email/set").collect();
        assert_eq!(sets.len(), 2, "{calls:?}");
        assert!(calls.iter().all(|c| c[1]["accountId"] == "G"), "only the shared account: {calls:?}");
        assert_eq!(sets[0][1]["update"]["m1"], json!({"keywords/$seen": true}));
        assert_eq!(sets[1][1]["update"]["m1"], json!({"keywords/$seen": null}));
    }

    /// v31-xacct: Delete on another login's unified row goes through that login, to its own
    /// account's Trash; the account on screen (whose "m1" is some other message) gets nothing.
    #[test]
    fn another_logins_delete_goes_to_its_own_account_only() {
        let (alice_log, bob_log): (Calls, Calls) = Default::default();
        let alice = recording("A", &alice_log);
        let bob = recording("B", &bob_log);
        let row = crate::unified::row_id("bob@example.test", None, "m1");
        let b2 = bob.clone();
        let c = route(&alice, "alice@example.test", &row, move |o| (o == "bob@example.test").then(|| b2.clone())).expect("bob is connected");
        assert!(Arc::ptr_eq(&c, &bob));
        // bob not connected: no client, so nothing can be written (`write_client` refuses)
        assert!(route(&alice, "alice@example.test", &row, |_| None).is_none());
        mail::apply_remote(&c, &plan("delete", None)).expect("moved to bob's Trash");
        assert!(alice_log.lock().unwrap().is_empty(), "nothing reached the account on screen");
        let calls = bob_log.lock().unwrap().clone();
        assert!(calls.iter().all(|c| c[1]["accountId"] == "B"), "{calls:?}");
        let set = calls.iter().find(|c| c[0] == "Email/set").expect("one write");
        assert_eq!(set[1]["update"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()), Some(vec!["m1".to_string()]));
        assert_eq!(set[1]["update"]["m1"]["mailboxIds"], json!({"trash-B": true}));
    }

    /// A shared account's message deleted from its Trash is destroyed there (it was moved to Trash
    /// again before, a no-op), through the login scoped to that account.
    #[test]
    fn a_shared_rows_delete_for_good_destroys_in_that_account() {
        let log: Calls = Default::default();
        let session = recording("A", &log);
        let row = crate::unified::row_id("alice@example.test", Some("G"), "m1");
        let c = route(&session, "alice@example.test", &row, |_| None).expect("the shared account");
        let mut p = plan("delete", Some("G"));
        p.permanent = true;
        p.confirmed_delete = vec![("m1".into(), jmap::DeleteConfirmation::new(
            &json!({"mailboxIds": {"trash-A": true}}), jmap::DeleteReason::Setting).unwrap())];
        mail::apply_remote(&c, &p).expect("destroyed");
        let calls = log.lock().unwrap().clone();
        assert!(calls.iter().all(|c| c[1]["accountId"] == "G"));
        let writes = calls.iter().filter(|c| c[0] == "Email/set").collect::<Vec<_>>();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0][1]["ifInState"], "s");
        assert_eq!(writes[0][1]["destroy"], json!(["m1"]));
    }

    /// v31-xacct live: alice on screen, bob signed in beside her (the unified pool's two logins).
    /// Bob's tagged message, deleted from alice's unified view, goes to bob's Trash through bob's
    /// lane and nothing of alice's changes; Undo brings it back through the same login; its read
    /// receipt goes out from bob and flags bob's message; a forward of it from alice's composer
    /// carries its attachment into alice's account and sends. Run with the loopback passwords in
    /// MDMAIL_TEST_ALICE_PASSWORD / MDMAIL_TEST_BOB_PASSWORD.
    #[test]
    #[ignore = "requires the loopback Stalwart alice/bob test accounts"]
    fn live_cross_account_writes() {
        let connect = |user: &str, var: &str| -> Arc<jmap::Client> {
            let pw = std::env::var(var).expect("the loopback test password");
            Arc::new(crate::live_stalwart::connect(user, &pw))
        };
        let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
        let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
        let tag = format!("v31xacct{}", chrono::Utc::now().timestamp_millis());
        let tagged = |c: &jmap::Client| -> Vec<Value> {
            let ids = c.query_all("Email/query", &c.account, json!({})).unwrap_or_default();
            c.get_all("Email/get", &c.account, &ids, Some(&json!(["id", "subject", "keywords", "mailboxIds", "from"]))).unwrap_or_default()
                .into_iter().filter(|m| m["subject"].as_str().is_some_and(|s| s.contains(&tag))).collect()
        };
        let total = |c: &jmap::Client| -> u64 { c.call(json!([["Email/query", {"accountId": c.account, "limit": 0, "calculateTotal": true}, "t"]])).unwrap()[0][1]["total"].as_u64().unwrap() };
        struct Clean<'a>(Vec<(&'a jmap::Client, Box<dyn Fn(&jmap::Client) -> Vec<Value> + 'a>)>);
        impl Drop for Clean<'_> {
            fn drop(&mut self) {
                for (c, find) in &self.0 {
                    let ids: Vec<String> = find(c).iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
                    if !ids.is_empty() { eprintln!("cleaned {} tagged messages of {}", c.destroy(&ids).unwrap_or(0), c.username); }
                }
            }
        }
        let (alice_before, bob_before) = (total(&alice), total(&bob));
        let _clean = Clean(vec![(alice.as_ref(), Box::new(tagged)), (bob.as_ref(), Box::new(tagged))]);

        // bob's messages: ask for a receipt to alice, have an attachment
        let inbox = bob.role_ids().unwrap()["inbox"].clone();
        let trash = bob.role_ids().unwrap()["trash"].clone();
        let a_inbox = alice.role_ids().unwrap()["inbox"].clone();
        // Stalwart's ids are an account's own counters ((thread << 32) | document, in its base 32:
        // a-z then 7 9 2 0 1 3), so two
        // accounts repeat each other's ids once their counters meet. Bob's tagged messages go in
        // (in batches while far behind) until one of them has the id of a tagged message of alice's:
        // the case the old routing got wrong (the write went to alice's message of that id)
        let num = |id: &str| id.bytes().try_fold(0u64, |n, c| "abcdefghijklmnopqrstuvwxyz792013".bytes().position(|x| x == c).map(|d| n * 32 + d as u64));
        let mut next = 0usize;
        // made on the server (`Email/set` create with its parts inline): no upload, so Stalwart's
        // quota of temporary uploads is not used up
        let mut import = |c: &jmap::Client, mbox: &str, n: usize| -> Vec<String> {
            let mut create = serde_json::Map::new();
            for k in 0..n {
                let i = next + k;
                create.insert(format!("m{k}"), json!({"mailboxIds": {mbox: true}, "keywords": {}, "from": [{"name": "Alice", "email": "alice@barbican.test"}],
                    "to": [{"email": "bob@barbican.test"}], "subject": format!("{tag} plan {i}"), "messageId": [format!("{tag}.{i}@barbican.test")],
                    "header:Disposition-Notification-To:asText": "alice@barbican.test",
                    "bodyStructure": {"type": "multipart/mixed", "subParts": [{"partId": "t", "type": "text/plain"},
                        {"partId": "a", "type": "text/plain", "name": "plan.txt", "disposition": "attachment"}]},
                    "bodyValues": {"t": {"value": "The plan."}, "a": {"value": format!("step one {tag}")}}}));
            }
            next += n;
            let r = c.call(json!([["Email/set", {"accountId": c.account, "create": create}, "c"]])).unwrap();
            (0..n).map(|k| r[0][1]["created"][format!("m{k}")]["id"].as_str().unwrap_or_else(|| panic!("created: {}", r[0][1])).to_string()).collect()
        };
        let mut alice_tagged: Vec<String> = import(&alice, &a_inbox, 1);
        let mut bob_tagged: Vec<String> = Vec::new();
        let mut bid = String::new();
        // at most 700 of bob's (Stalwart counts made messages against its quota of 1000 temporary
        // blobs, and the receipt below needs one): when the counters are further apart than that,
        // the run goes on without a collision and says so
        for _ in 0..400 {
            if bob_tagged.len() >= 700 { break; }
            let (a_top, b_top) = (num(alice_tagged.last().unwrap()).unwrap(), bob_tagged.last().and_then(|i| num(i)).unwrap_or(0));
            if let Some(same) = bob_tagged.iter().find(|b| alice_tagged.contains(b)) { bid = same.clone(); break; }
            if b_top < a_top {
                // documents (the low half) apart: a batch while far, then one by one
                let gap = ((a_top & 0xffff_ffff).saturating_sub(b_top & 0xffff_ffff)) as usize;
                bob_tagged.extend(import(&bob, &inbox, if gap > 40 { (gap - 20).min(200).min(700 - bob_tagged.len()).max(1) } else { 1 }));
            } else {
                alice_tagged.extend(import(&alice, &a_inbox, 1));
            }
        }
        let collided = !bid.is_empty();
        if collided { eprintln!("COLLISION: bob's tagged message {bid} has the id of alice's tagged message {bid} ({} bob imports)", bob_tagged.len()); }
        else { eprintln!("no id collision (bob {}, alice {})", bob_tagged.last().cloned().unwrap_or_default(), alice_tagged.last().cloned().unwrap_or_default()); bid = bob_tagged[0].clone(); }
        // the message of alice's that has the same short id: it must not change
        let alice_same = || alice.get_all("Email/get", &alice.account, &[json!(bid)], Some(&json!(["id", "mailboxIds", "keywords"]))).unwrap();
        let alice_same_before = alice_same();
        assert_eq!(!alice_same_before.is_empty(), collided);
        eprintln!("bob's message {bid}; alice has a message with the same id: {}", !alice_same_before.is_empty());
        let alice_mid = total(&alice);
        let alice_tagged_before = tagged(&alice);

        // alice's unified view lists bob's row (bob's folders known, as the unified fetch keeps them)
        let row = crate::unified::row_id("bob@barbican.test", None, &bid);
        crate::unified::remember_boxes("bob@barbican.test", crate::unified::mailboxes_of(&bob, &bob.account).unwrap());
        mail::install_mailboxes(&alice.account, &alice.account, alice.mailboxes().unwrap());
        let listed = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["id", "subject", "mailboxIds", "keywords", "threadId", "receivedAt"]))).unwrap();
        assert!(listed.len() == 1 && listed[0]["subject"].as_str().unwrap().contains(&tag), "only the tagged message");
        let mut as_row = listed[0].clone();
        as_row["id"] = json!(row);
        let load = mail::start_list(json!({"unified": true}));
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails: vec![as_row], total: 1, ..Default::default() });
        let b2 = bob.clone();
        let login = move |o: &str| (o == "bob@barbican.test").then(|| b2.clone());
        let c = route(&alice, "alice@barbican.test", &row, login.clone()).expect("bob connected");
        assert_eq!(c.account, bob.account);

        // Delete, through the window's path (`applied` -> `queue_mail`)
        let ids = vec![row.clone()];
        let mut p = crate::ui::actions::run_confirmed(&ids, "delete", crate::unified::FOLDER_ID, "", &ids);
        // the plan holds only the tagged message, and goes to bob's Trash, not for good
        assert_eq!(p.plan.ids, vec![bid.clone()]);
        assert!(!p.plan.permanent);
        let u = p.undo.take().expect("the delete can be undone");
        let q = crate::writeq::Queues::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let t1 = tx.clone();
        queue_mail(&q, &alice, "alice@barbican.test", &ids, p.plan, login.clone(), move |_, r| { let _ = t1.send(r); }).expect("queued");
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap().expect("deleted");
        let now = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["mailboxIds"]))).unwrap();
        assert_eq!(now[0]["mailboxIds"], json!({&trash: true}), "in bob's Trash");
        assert_eq!(alice_same(), alice_same_before, "alice's message with the same id is untouched");
        assert_eq!(total(&alice), alice_mid, "nothing of alice's changed");
        assert_eq!(tagged(&alice), alice_tagged_before, "alice's tagged messages untouched");
        eprintln!("PASS delete of bob's row went to bob's Trash only");

        // Undo, through the window's path (`undo_move` -> `undo_groups` + `queue_restore`)
        let loaded: Vec<String> = mail::mailboxes().iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
        let groups = undo_groups(&u, &loaded, mail::role_folder("inbox").as_deref());
        assert_eq!(groups.len(), 1);
        for (group, patches) in groups {
            let t2 = tx.clone();
            queue_restore(&q, &alice, "alice@barbican.test", &group, patches, RestoreGuard::None, login.clone(), move |r| { let _ = t2.send(r.map(|_| ())); }).expect("queued");
        }
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap().expect("undone");
        let back = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["mailboxIds"]))).unwrap();
        assert_eq!(back[0]["mailboxIds"], json!({&inbox: true}), "back in bob's Inbox");
        assert_eq!(alice_same(), alice_same_before);
        eprintln!("PASS undo restored it through bob");

        // a mark, through the same path: bob's message starred, alice's untouched
        let p = crate::ui::actions::run_resolved(&ids, "star", crate::unified::FOLDER_ID, "", &ids);
        let t3 = tx.clone();
        queue_mail(&q, &alice, "alice@barbican.test", &ids, p.plan, login.clone(), move |_, r| { let _ = t3.send(r); }).expect("queued");
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap().expect("starred");
        let starred = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["keywords"]))).unwrap();
        assert_eq!(starred[0]["keywords"]["$flagged"], true);
        assert_eq!(alice_same(), alice_same_before);
        eprintln!("PASS star of bob's row reached bob's message only");

        // the read receipt: from bob, flagging bob's message (the banner's `on_server` clients)
        let mut m = bob.email_body(&bid).unwrap();
        m["id"] = json!(row);
        crate::mdn::send(&bob, &c, &m, false).expect("receipt sent");
        let flagged = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["keywords"]))).unwrap();
        assert_eq!(flagged[0]["keywords"]["$mdnsent"], true, "bob's message flagged");
        assert_eq!(alice_same(), alice_same_before, "no $mdnsent on alice's message with the same id");
        let t0 = std::time::Instant::now();
        let receipt = loop {
            let got: Vec<Value> = tagged(&alice).into_iter().filter(|x| x["from"][0]["email"] == "bob@barbican.test").collect();
            if !got.is_empty() || t0.elapsed() > std::time::Duration::from_secs(30) { break got; }
            std::thread::sleep(std::time::Duration::from_millis(500));
        };
        assert_eq!(receipt.len(), 1, "alice got bob's receipt");
        let sent = bob.role_ids().unwrap()["sent"].clone();
        assert!(tagged(&bob).iter().any(|x| x["mailboxIds"][&sent] == true), "the receipt is in bob's Sent");
        eprintln!("PASS read receipt went out from bob and flagged bob's message");

        // Forward from alice's composer: bob's attachment carried into alice's account, then sent
        let body = bob.email_body(&bid).unwrap();
        crate::compose::reset();
        crate::compose::start(crate::compose::ComposeKind::Forward, Some(&body), "alice@barbican.test", &[]);
        crate::compose::not_answering();
        let (atts, inline) = crate::compose::take_carried();
        assert_eq!(atts.len(), 1);
        let carried: Vec<jmap::Attachment> = atts.into_iter().map(|mut a| {
            a.blob_id = crate::reader::carry_blob(&c, &alice, &alice.account, &json!({"blobId": a.blob_id, "name": a.name, "type": a.mime})).expect("carried");
            a
        }).collect();
        crate::compose::put_carried(carried, inline);
        let mut o = crate::compose::outgoing(&Default::default());
        crate::compose::reset();
        o.from = "alice@barbican.test".into();
        o.to = "bob@barbican.test".into();
        o.subject = format!("Fwd: {tag} plan");
        assert_eq!(o.answering, None);
        alice.send_message(&o).expect("the forward sends with the carried attachment");
        let t0 = std::time::Instant::now();
        let fwd = loop {
            let got: Vec<Value> = tagged(&bob).into_iter().filter(|x| x["subject"].as_str().is_some_and(|s| s.starts_with("Fwd:")) && x["mailboxIds"][&inbox] == true).collect();
            if !got.is_empty() || t0.elapsed() > std::time::Duration::from_secs(30) { break got; }
            std::thread::sleep(std::time::Duration::from_millis(500));
        };
        let fwd = bob.email_body(fwd[0]["id"].as_str().expect("bob got the forward")).unwrap();
        let att = fwd["attachments"].as_array().and_then(|a| a.iter().find(|x| x["name"] == "plan.txt")).expect("the attachment arrived").clone();
        let bytes = bob.download(att["blobId"].as_str().unwrap(), "plan.txt", "text/plain").unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains(&format!("step one {tag}")));
        eprintln!("PASS forward of bob's message from alice carried its attachment");

        // round 4: a reply whose attachments were not copied in, saved to alice's Drafts, keeps
        // its mark through the server (read back as a draft opened again reads it)
        let mut d = jmap::Outgoing { from: "alice@barbican.test".into(), to: "bob@barbican.test".into(), subject: format!("Re: {tag} draft"), text: "Here.".into(), ..Default::default() };
        d.missing_attachments = Some("plan.txt: the other account did not answer".into());
        let draft = alice.save_draft(&d, None, &Default::default()).expect("draft saved");
        let back = alice.email_body(&draft).unwrap();
        assert_eq!(crate::compose::missing_mark(&back).as_deref(), Some(crate::compose::MISSING_AGAIN));
        eprintln!("PASS a draft keeps its missing-attachments mark on the server");

        drop(_clean);
        assert!(tagged(&alice).is_empty() && tagged(&bob).is_empty(), "every tagged message is gone");
        assert_eq!((total(&alice), total(&bob)), (alice_before, bob_before), "both accounts back as they were");
        // the colliding message of alice's was a tagged one of this test: gone with the rest; an
        // untagged one would still be there as it was
        if collided { assert!(alice_same().is_empty()); } else { assert_eq!(alice_same(), alice_same_before); }
        eprintln!("PASS both accounts restored");
    }

    /// v31-xacct review: the window's own write path (`Shell::applied` -> `queue_mail`,
    /// `Shell::undo_move` -> `undo_groups` + `queue_restore`) with alice on screen and bob's row
    /// listed beside her own message of the same id "m1": Delete, its Undo and a Star all reach
    /// bob's account only. It fails if either path used the session's client.
    #[test]
    fn the_window_write_path_sends_another_accounts_row_only_to_it() {
        let (alice_log, bob_log): (Calls, Calls) = Default::default();
        let alice = recording("A", &alice_log);
        let bob = recording("B", &bob_log);
        mail::install_mailboxes("A", "A", vec![json!({"id": "in", "role": "inbox", "name": "Inbox"}), json!({"id": "trash-A", "role": "trash", "name": "Trash"})]);
        crate::unified::remember_boxes("xpath-bob@example.test", vec![json!({"id": "in", "role": "inbox", "name": "Inbox"}), json!({"id": "trash-B", "role": "trash", "name": "Trash"})]);
        let row = crate::unified::row_id("xpath-bob@example.test", None, "m1");
        let load = mail::start_list(json!({"unified": true}));
        mail::list_landed_local(load.generation, crate::jmap::ListPage { emails: vec![
            json!({"id": "m1", "threadId": "t1", "mailboxIds": {"in": true}, "keywords": {}}),
            json!({"id": row, "threadId": "t2", "mailboxIds": {"in": true}, "keywords": {}}),
        ], total: 2, ..Default::default() });
        let b2 = bob.clone();
        let login = move |o: &str| (o == "xpath-bob@example.test").then(|| b2.clone());
        let q = crate::writeq::Queues::default();
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let ids = vec![row.clone()];
        // Delete, as act_in makes it
        let mut p = crate::ui::actions::run_confirmed(&ids, "delete", crate::unified::FOLDER_ID, "", &ids);
        assert!(!p.plan.permanent, "bob's row acts from bob's Inbox");
        let u = p.undo.take().expect("a delete can be undone");
        let t = tx.clone();
        queue_mail(&q, &alice, "alice@example.test", &ids, p.plan, login.clone(), move |_, r| { let _ = t.send(r); }).expect("queued");
        // its Undo, as undo_move sends it
        for (group, patches) in undo_groups(&u, &["in".to_string(), "trash-A".to_string()], Some("in")) {
            let t = tx.clone();
            queue_restore(&q, &alice, "alice@example.test", &group, patches, RestoreGuard::None, login.clone(), move |r| { let _ = t.send(r.map(|_| ())); }).expect("queued");
        }
        // a mark
        let p = crate::ui::actions::run_resolved(&ids, "star", crate::unified::FOLDER_ID, "", &ids);
        let t = tx.clone();
        queue_mail(&q, &alice, "alice@example.test", &ids, p.plan, login.clone(), move |_, r| { let _ = t.send(r); }).expect("queued");
        for _ in 0..3 { rx.recv_timeout(std::time::Duration::from_secs(10)).expect("a write finished").expect("written"); }
        assert!(alice_log.lock().unwrap().is_empty(), "nothing reached the account on screen: {:?}", alice_log.lock().unwrap());
        let calls = bob_log.lock().unwrap().clone();
        assert!(calls.iter().all(|c| c[1]["accountId"] == "B"), "{calls:?}");
        let sets: Vec<&Value> = calls.iter().filter(|c| c[0] == "Email/set").collect();
        assert_eq!(sets.len(), 3, "{calls:?}");
        for s in &sets { assert_eq!(s[1]["update"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()), Some(vec!["m1".to_string()]), "{s}"); }
        assert_eq!(sets[0][1]["update"]["m1"]["mailboxIds"], json!({"trash-B": true}), "to bob's Trash");
        assert_eq!(sets[1][1]["update"]["m1"]["mailboxIds"], json!({"in": true}), "back to bob's Inbox");
        assert_eq!(sets[2][1]["update"]["m1"], json!({"keywords/$flagged": true}), "starred in bob's account");
        // a login that is not connected: nothing is queued, the reason is given
        let none = |_: &str| -> Option<Arc<jmap::Client>> { None };
        let p = crate::ui::actions::run_resolved(&ids, "unstar", crate::unified::FOLDER_ID, "", &ids);
        let err = queue_mail(&q, &alice, "alice@example.test", &ids, p.plan, none, |_, _| {}).unwrap_err();
        assert!(err.contains("xpath-bob@example.test is not connected"), "{err}");
        assert!(alice_log.lock().unwrap().is_empty());
    }

    /// v31-xacct review: a selection split into groups gets one toast for all of it.
    #[test]
    fn a_split_selections_toast_counts_all_of_it() {
        let ids: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(crate::ui::actions::undo_text("delete", &ids, 3), "3 messages moved to Trash");
        crate::unified::remember_boxes("xtoast@example.test", vec![json!({"id": "f9", "name": "Receipts"})]);
        let other = vec![crate::unified::row_id("xtoast@example.test", None, "x1")];
        assert_eq!(crate::ui::actions::undo_text("move:f9", &other, 2), "2 messages moved to Receipts");
    }

    /// A selection is written account by account; a move names the account its folder is in.
    #[test]
    fn a_selection_splits_by_account_and_a_move_names_its_account() {
        let bob1 = crate::unified::row_id("bob@example.test", None, "b1");
        let bob2 = crate::unified::row_id("bob@example.test", None, "b2");
        let group = crate::unified::row_id("bob@example.test", Some("G"), "g1");
        let ids = vec!["p1".to_string(), bob1.clone(), group.clone(), "p2".into(), bob2.clone()];
        let groups = by_source(&ids);
        assert_eq!(groups.len(), 3, "{groups:?}");
        assert_eq!(groups[0], (String::new(), vec!["p1".to_string(), "p2".into()]));
        assert_eq!(groups[1], ("bob@example.test".to_string(), vec![bob1, bob2]));
        assert_eq!(groups[2], ("bob@example.test#G".to_string(), vec![group]));
        assert_eq!(move_target("move:f1"), Some((String::new(), "f1".into())));
        let a = move_in("bob@example.test", "f9");
        assert_eq!(move_target(&a), Some(("bob@example.test".into(), "f9".into())));
        assert_eq!(move_in("", "f1"), "move:f1");
        assert_eq!(move_target("archive"), None);
    }
}

impl Shell {
    /// The client that reaches list row `id`'s message: its own login (a unified-inbox row of
    /// another login: that login's), addressed to the shared account the row came from. None: no
    /// live session, or that login is not connected here (what needs it is not offered).
    pub(super) fn row_client(&self, id: &str) -> Option<Arc<jmap::Client>> {
        let Session::Live { client } = &self.session else { return None };
        route(client, client.login_key(), id, pool_login)
    }

    /// The open message's own client ([`Self::row_client`] of the row it was opened from).
    pub(super) fn reader_client(&self) -> Option<Arc<jmap::Client>> {
        self.row_client(self.reader.guard.current()?)
    }

    /// The client the writes on rows `ids` go through (all of one account: [`by_source`]): the
    /// rows' own login, addressed to their account ([`Self::row_client`]), so its write lane is
    /// that account's (`writeq::key`). Err: why nothing can be written (that login is not
    /// connected here, or the rows are of several accounts).
    pub(super) fn write_client(&self, ids: &[String]) -> Result<Arc<jmap::Client>, String> {
        let Session::Live { client } = &self.session else { return Err("Not signed in.".into()) };
        owner_of(client, client.login_key(), ids, pool_login)
    }

    /// The open message's own login, not scoped to a shared account: what sends for it (a read
    /// receipt, an unsubscribe mail) from that login's identities and Sent folder. None: no live
    /// session, or that login is not connected here.
    pub(super) fn reader_login_client(&self) -> Option<Arc<jmap::Client>> {
        let Session::Live { client } = &self.session else { return None };
        let id = self.reader.guard.current()?;
        match row_source(id, client.login_key()).0 {
            Some(o) => crate::unified::cached(&o).filter(|c| !c.is_rejected()),
            None => Some(client.clone()),
        }
    }

    /// Before an action on `ids` is made locally: every account it writes to can be reached, and a
    /// move goes to a folder of the rows' own account. Ok: the action as each group is to run it
    /// (`movein:` becomes `move:`); Err: why nothing is done.
    pub(super) fn write_plan(&self, ids: &[String], action: &str) -> Result<String, String> {
        if matches!(self.session, Session::Live { .. }) {
            for (_, g) in by_source(ids) { self.write_client(&g)?; }
        }
        match move_target(action) {
            Some((src, folder)) => {
                // the picker and the sidebar of one account: its folder ids mean nothing elsewhere
                if ids.iter().any(|i| write_source(i) != src) { return Err(OTHER_ACCOUNT_FOLDER.into()); }
                Ok(format!("move:{folder}"))
            }
            None => Ok(action.to_string()),
        }
    }

    pub(super) fn row_action(&mut self, cx: &mut Cx<'_, Msg>, index: usize, action: mlist::RowAction) {
        if !self.row_action_enabled(index, action) { return; }
        use mlist::RowAction::*;
        let Some(row) = self.mlist.rows.get(index) else { return };
        let id = row.id.clone();
        let row = row.clone();
        let f = self.frame(cx);
        let rect = self.mlist.row_rect(self.list_body(&f), index).unwrap_or_default();
        let width = if action == Tag { super::reading::TAG_PICKER_WIDTH } else { 240.0 };
        let at = mlist::RowControls::load().action_menu_anchor(rect, &self.m, &row, action, width);
        if action == More {
            // The button is specific to its row even if that row is part of a check selection.
            let Some(items) = self.message_menu_items(std::slice::from_ref(&id), true) else { return };
            // the message menu as a cascade (Tag and Copy to account open beside their rows)
            self.mlist.set_ctx(Some(id.clone()));
            self.set_menu_targets(vec![id], true);
            self.menu = Some(super::winmenu::WinMenu::tree(items, at, 240.0, cx.high_contrast()));
        } else if action == Tag {
            self.tag_menu_ids(cx, vec![id], true, at);
        } else if action == CopyCode {
            self.copy_code(cx, &row.code);
        } else if let Some(name) = self.row_mail_action(index, action) {
            self.act(cx, vec![id], name, true);
        }
        cx.request_redraw_all();
    }

    pub(super) fn row_action_enabled(&self, index: usize, action: mlist::RowAction) -> bool {
        let Some(row) = self.mlist.rows.get(index) else { return false; };
        self.row_mail_action(index, action).is_none_or(|command|
            self.list_action_error(std::slice::from_ref(&row.id), command).is_none())
    }

    pub(super) fn row_blocked_buttons(&self, index: usize) -> Vec<mlist::RowAction> {
        use mlist::RowAction::*;
        let Some(row) = self.mlist.rows.get(index).filter(|row| crate::shared_mail::is_shared(&row.id)) else { return vec![] };
        let ids = mail::action_ids(std::slice::from_ref(&row.id));
        let folder = self.mail_action_folder();
        [Delete, Archive, Read, Star, Tag, Spam].into_iter().filter(|&action|
            self.row_mail_action(index, action).is_some_and(|command| self.shared_action_error(&ids, command, folder).is_some())
        ).collect()
    }

    pub(super) fn row_mail_action(&self, index: usize, action: mlist::RowAction) -> Option<&'static str> {
        use mlist::RowAction::*;
        let row = self.mlist.rows.get(index)?;
        Some(match action {
            Delete => "delete", Star if row.flagged => "unstar", Star => "star",
            Read if row.unread => "read!", Read => "unread!",
            Archive if self.mail_action_folder() == mail::SEARCH => super::reading::SLOT,
            Archive => "archive", Tag => "tag",
            Spam if self.acting_role(std::slice::from_ref(&row.id)) == "junk" => "notspam",
            Spam => "spam", More | CopyCode => return None,
        })
    }

    pub(super) fn copy_code(&mut self, cx: &mut Cx<'_, Msg>, text: &str) {
        self.status = if crate::platform::copy_text(text) { "Code copied.".into() } else { "Could not copy the code.".as_error() };
        cx.request_redraw_all();
    }

    /// A message's Copy code button (`card`: in that conversation card's page): the code block's
    /// whole text is shown in the preview (`ui/code_dialog.rs`) and nothing is copied until Copy
    /// there. `why`: the page posted no text ("size": too long to post).
    pub(super) fn copy_code_block(&mut self, cx: &mut Cx<'_, Msg>, text: String, why: &str, card: Option<String>) {
        // one preview at a time: another block's text while one is up is not taken
        if self.rx.code.is_some() { return; }
        self.rx.last = format!("copy code {} {why}", text.len());
        let res = if why.is_empty() { crate::code_preview::preview(text) } else { Err(crate::code_preview::too_long()) };
        match res {
            Ok(p) => {
                // the keys go to the dialog, never to the page under it (as for the body's menu;
                // a background window never moves native focus, `body_page_focus`); the page gets
                // the keyboard back after if it had it
                let back = self.rx.web_focus;
                let page = card.clone().map_or(crate::ui::body_menu::BodyPage::Reader, crate::ui::body_menu::BodyPage::Card);
                let show = self.body_page_show(&page);
                self.body_page_focus(&page, false);
                self.focus.focus(Fid::Reader);
                let mut d = crate::ui::code_dialog::CodeDialog::new(p, back, card);
                d.show = show;
                d.wait_for_frame(cx.next_frame());
                self.rx.code = Some(d);
                self.popup_opened(cx);
            }
            Err(why) => self.status = why.as_warning(),
        }
        cx.request_redraw_all();
    }

    /// Copy or Cancel in Copy code's preview: Copy writes the previewed text as it is (byte for
    /// byte, `platform::copy_exact`) and says how many lines; the page gets the keyboard back if
    /// it had it.
    fn code_answer(&mut self, cx: &mut Cx<'_, Msg>, answer: crate::ui::code_dialog::Answer) {
        let Some(d) = self.rx.code.take() else { return };
        if answer == crate::ui::code_dialog::Answer::Copy {
            self.status = if crate::platform::copy_exact(&d.preview.text) { d.preview.copied().into() } else { "Could not copy the code.".as_error() };
        }
        self.rx.last = format!("copy code {answer:?} {}", d.preview.text.len());
        // the keyboard back to the page only when it had it, the reader still has the window's
        // focus and that very page (its show) is still the one on screen
        if d.back_to_page && self.focus.focused() == Some(Fid::Reader) {
            let page = d.card.clone().map_or(crate::ui::body_menu::BodyPage::Reader, crate::ui::body_menu::BodyPage::Card);
            let now = self.body_page_show(&page);
            if now.is_some() && now == d.show { self.body_page_focus(&page, true); }
        }
        cx.request_redraw_all();
    }

    pub(super) fn code_command_key(&mut self, cx: &mut Cx<'_, Msg>, name: KeyName, mods: Mods) -> String {
        self.code_event(cx, &Event::Key(KeyPress { name: Some(name), mods, text: None, repeat: false }));
        format!("ok open={} {}", self.rx.code.is_some(), self.status)
    }

    /// Input while Copy code's preview is up: it takes all of it.
    pub(super) fn code_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(d) = self.rx.code.as_mut() else { return false };
        if matches!(event, Event::Focus(false)) {
            d.lose_press();
            d.invalidate_frames(cx.next_frame());
            cx.request_redraw_all();
            return false;
        }
        if matches!(event, Event::PressLost { button: Button::Left }) {
            d.lose_press();
            cx.request_redraw_all();
            return true;
        }
        if !matches!(event, Event::Key(_) | Event::PointerMove { .. } | Event::Press { .. }
            | Event::Release { .. } | Event::Wheel { .. } | Event::Text(_)) { return false; }
        let native = d.native_input.take();
        let automation = native.is_none() && self.background;
        if native.is_none() && !automation { return true; }
        let input = native.unwrap_or_else(|| crate::ui::code_dialog::InputTime::new(cx.now(), None));
        let previous_focus = d.focus;
        let answer = match event {
            Event::Key(k) => k.name.as_ref().and_then(|name| d.key(name, k.mods, k.repeat, input,
                automation || crate::ui::code_dialog::native_keyboard(cx.window()))),
            Event::PointerMove { x, y } => { if d.pointer(*x, *y, input) { cx.request_redraw_all(); } return true; }
            Event::Press { x, y, button, clicks } => { d.press(*x, *y, *button, *clicks, input); None }
            Event::Release { x, y, button } => d.release(*x, *y, *button, input),
            Event::Wheel { dx, dy, .. } => { d.wheel(*dx, *dy); None }
            Event::Text(_) => None,
            _ => return false,
        };
        if d.focus != previous_focus { d.wait_for_frame(cx.next_frame()); }
        if let Some(a) = answer { self.code_answer(cx, a); }
        cx.request_redraw_all();
        true
    }

    pub(super) fn reader_source(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        self.drop_pending_open();
        // a card of the conversation (the ring's, from More): it becomes the open message, and its
        // source shows once it has landed (`message_landed`)
        if !self.reader.guard.is_open(id) && self.card_is_here(id) {
            let ring = self.reader.kb_focus && self.focus.is_focused(Fid::Reader);
            let view = self.reader.conv.as_ref().map(|c| c.save_view());
            let scroll = self.reader.check_scroll_offset();
            self.rx.source_on_open = Some(super::reading::SourceReturn { id: id.to_string(), view, scroll, ring });
            self.open_message(cx, id);
            return;
        }
        let Some(m) = self.rx.msg.clone().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        // where the keyboard was: the way back gives it back
        self.reader.bump_gesture();
        self.rx.source_ring = Some((id.to_string(), self.reader.kb_focus && self.focus.is_focused(Fid::Reader)));
        let guard = self.reader.guard.clone();
        // the message's own login and account (a unified-inbox row of another login or a shared
        // account), never the active login's account
        let row = self.row_client(id);
        let id = id.to_string();
        let done = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, res: Result<(String, Arc<Vec<u8>>), String>| {
            if sh.reader.guard != guard || sh.view != RailItem::Mail || !sh.reader.is_ready() { return; }
            match res {
                Ok((text, raw)) => {
                    let (shown, cut) = reader::source_shown(&text);
                    // the view stays where it is (the source replaces the body in place)
                    let keep = sh.reader.check_scroll_offset();
                    sh.reader.replace_body_text(shown, true);
                    sh.reader.restore_check_scroll(keep);
                    sh.reader.html = false;
                    reader::source_opened(&id, raw, text, cut, None);
                    sh.status.clear();
                    sh.refresh_banners();
                }
                Err(e) => sh.status = format!("Could not read message source: {e}").as_error(),
            }
            cx.request_redraw_all();
        };
        match &self.session {
            Session::Live { client, .. } => {
                let Some(blob) = m["blobId"].as_str().map(String::from) else { return };
                let Some(c) = row else { return };
                let session = client.clone();
                self.status = "Loading message source…".as_info();
                std::thread::spawn(move || {
                    let res = c.download(&blob, "message.eml", "message/rfc822")
                        .map(|raw| (String::from_utf8_lossy(&raw).into_owned(), Arc::new(raw)));
                    post::hop(move |sh, cx| if sh.is_live(&session) { done(sh, cx, res); });
                });
            }
            Session::Demo { .. } => {
                let text = super::reading::demo_eml(&m);
                let raw = Arc::new(text.as_bytes().to_vec());
                done(self, cx, Ok((text, raw)));
            }
            _ => {}
        }
    }

    pub(super) fn close_reader_source(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if reader::close_source(false).is_none() { return false; }
        self.reader.bump_gesture();
        // the one way back for Escape, More's Back to message and the banner's Close: the ring
        // the source opened with comes back on its card (the banner's press took it away)
        if let Some((id, true)) = self.rx.source_ring.take() {
            if self.reader.guard.is_open(&id) && self.reader.conv.is_some() && self.focus_in_reader() {
                self.reader.kb_focus = true;
                self.focus.focus(Fid::Reader);
            }
        }
        if let Some(m) = self.rx.msg.as_ref() {
            let (text, _) = rp::body_of(m);
            // back to the message where the view was: the cards, the ring and the scroll stay
            let keep = self.reader.check_scroll_offset();
            self.reader.replace_body_text(&text, false);
            self.reader.restore_check_scroll(keep);
        }
        self.reader.html = crate::current_state().is_some_and(|state| state.0) && self.web.is_some();
        if self.reader.html { self.show_page(); }
        self.refresh_banners();
        cx.request_redraw_all();
        true
    }

    pub(super) fn forward_attachment(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        // the open message, or a card of its conversation (the ring's card in More): that card's
        // own message and file, never the open one's
        let m = if self.reader.guard.is_open(id) { self.rx.msg.as_deref().cloned().filter(|_| self.reader.is_ready()) }
            else if self.card_is_here(id) { self.card_message(id) } else { None };
        let Some(m) = m else { return };
        let Some(blob) = m["blobId"].as_str().or(self.demo.then_some("demo-message")) else { return };
        let subject = crate::compose::forward_subject(m["subject"].as_str().unwrap_or_default());
        let attachment = jmap::Attachment {
            blob_id: blob.into(), name: crate::dlnames::forward_name(&m), mime: "message/rfc822".into(),
            size: m["size"].as_u64().unwrap_or(0) as usize,
        };
        // from the message's own login and account; the demo attaches it as it is
        let source = match &self.session { Session::Live { .. } => match self.row_client(id) { Some(c) => Some(c), None => return }, _ => None };
        self.compose_forward_attachment(cx, &subject, attachment, source);
    }

    pub(super) fn reader_files(&mut self, cx: &mut Cx<'_, Msg>, id: &str, index: Option<usize>) {
        // the open message, or a card of its conversation (the ring's, from More): its own file
        let m = if self.reader.guard.is_open(id) { self.rx.msg.as_deref().cloned().filter(|_| self.reader.is_ready()) }
            else if index.is_none() { self.scope_message(id) } else { None };
        let Some(m) = m else { return };
        let file = match index {
            Some(i) => self.att_value(i),
            None => Some(json!({"name": reader::eml_export_name(&m), "type": "message/rfc822", "blobId": m["blobId"]})),
        };
        let Some(file) = file else { return };
        let at = self.pointer;
        let id = id.to_string();
        let guard = self.reader.guard.clone();
        let done = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, folders: Result<(String, bool, Vec<(String, String, i32)>), String>| {
            if sh.view != RailItem::Mail || sh.reader.guard != guard || sh.menu.is_some() || sh.modal_open() { return; }
            match folders {
                Ok((account, draft, folders)) => {
                    let mut items = vec![Item::new(Pick::Do(Cmd::SaveFile(file.clone(), account.clone(), draft, None)), "My files").icon(icons::FOLDER)];
                    items.extend(folders.into_iter().take(250).map(|(folder, name, depth)| Item::new(
                        Pick::Do(Cmd::SaveFile(file.clone(), account.clone(), draft, Some(folder))),
                        format!("{}{}", "  ".repeat(depth.max(0) as usize), menu::escape_access(&name))).icon(icons::FOLDER)));
                    sh.status.clear();
                    sh.mail_menu_w(cx, at, vec![id], items, 230.0, false);
                }
                Err(e) => sh.status = format!("Could not read Files folders: {e}").as_error(),
            }
            cx.request_redraw_all();
        };
        if self.demo {
            done(self, cx, Ok(("demo".into(), false, vec![("projects".into(), "Projects".into(), 0)])));
        } else if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            self.status = "Loading Files folders…".as_info();
            std::thread::spawn(move || {
                let result = reader::load_files(&c);
                post::hop(move |sh, cx| if sh.is_live(&c) { done(sh, cx, result); });
            });
        }
    }

    pub(super) fn reader_save_file(&mut self, id: &str, file: Value, account: String, draft: bool, parent: Option<String>) {
        if !self.reader.guard.is_open(id) && !self.card_is_here(id) { return; }
        if self.demo { self.status = "Saved to Files (demo).".into(); return; }
        let Session::Live { client, .. } = &self.session else { return };
        // read through the message's own login and account, filed in the active login's Files
        let Some(from) = self.row_client(id) else { self.status = "Could not save to Files: that account is not connected.".as_error(); return };
        let c = client.clone();
        self.status = "Saving to Files…".as_info();
        std::thread::spawn(move || {
            let res = reader::save_to_files(&c, &from, &file, (&account, draft), parent.as_deref());
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if res.is_ok() { sh.files_load(true); }
                sh.status = match res { Ok(()) => Status::success("Saved to Files."), Err(e) => Status::error(format!("Could not save to Files: {e}")) };
                cx.request_redraw_all();
            });
        });
    }

    pub(super) fn can_reader_files(&self) -> bool {
        self.demo || matches!(&self.session, Session::Live { client, .. } if client.has("urn:ietf:params:jmap:filenode"))
    }

    pub(super) fn rules_subject(&self, id: &str) -> Option<quick_rules::Subject> {
        if !self.reader.is_ready() || !self.draft_is_ours(id) { return None; }
        // a card of the open conversation (the ring's): its own sender, through its own account
        if !self.reader.guard.is_open(id) {
            let m = self.card_is_here(id).then(|| self.scope_message(id)).flatten()?;
            let subject = if self.demo { quick_rules::subject_of(&m, &self.me()) }
                else { reader::rule_subject_of(&m, id, self.row_client(id).as_deref())? };
            return (!subject.senders.is_empty()).then_some(subject);
        }
        let subject = if self.demo {
            quick_rules::subject_of(self.rx.msg.as_ref()?, &self.me())
        } else {
            reader::rule_subject()?
        };
        (!subject.senders.is_empty()).then_some(subject)
    }

    pub(super) fn reader_rules(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        use mdshared_ui::submenu::{FolderRow, MarkedNode};
        use quick_rules::Preset;
        let Some(subject) = self.rules_subject(id) else { self.status = "No filters are available for this sender.".as_warning(); return; };
        let apply = |p| Pick::Do(Cmd::SaveRule(quick_rules::preset_rule(&p, &subject, &quick_rules::new_id())));
        let folders = reader::folder_rows();
        let move_rule = |kind, label| {
            let rows = folders.iter()
                .filter(|(key, _, _, role)| !key.is_empty() && !matches!(role.as_str(), "trash" | "junk" | "drafts" | "sent"))
                .map(|(key, name, _, _)| {
                    let path = quick_rules::sieve_path(&folders, key);
                    let folder = quick_rules::Folder { id: key.clone(), path: path.clone(), name: name.clone() };
                    let preset = match kind { "domain" => Preset::MoveDomain(folder), "list" => Preset::MoveList(folder), _ => Preset::MoveSender(folder) };
                    FolderRow::new(apply(preset), path, 0).with_icon(icons::FOLDER)
                });
            MarkedNode::folder_picker(Item::new(Pick::Do(Cmd::RuleFolders(kind)), label).icon(icons::MOVE_TO),
                super::reading::folder_picker(rows, None))
        };
        let mut nodes = vec![
            move_rule("sender", "Always move from sender…"),
            MarkedNode::new(Item::new(apply(Preset::MarkRead), "Always mark as read").icon(icons::UNREAD)),
        ];
        if subject.domain.is_some() { nodes.push(move_rule("domain", "Always move from sender’s domain…")); }
        if subject.list_id.is_some() { nodes.push(move_rule("list", "Always move this mailing list…")); }
        let login = mail::owner(id).unwrap_or_else(mail::view_login);
        nodes.extend(crate::tags::defs_for(&login).into_iter().map(|t| {
            let label = menu::escape_access(&format!("Always tag with {}", t.label));
            MarkedNode::new(Item::new(apply(Preset::Tag { id: t.id, name: t.label }), label).icon(icons::TAG))
        }));
        self.set_menu_targets(vec![id.into()], false);
        self.menu = Some(super::winmenu::WinMenu::tree(nodes, self.pointer, 265.0, cx.high_contrast()));
        cx.request_redraw_all();
    }

    pub(super) fn ask_block_sender(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(subject) = self.rules_subject(id) else { self.status = "No filters are available for this sender.".as_warning(); return; };
        let Some(junk) = reader::junk_folder() else { self.status = "No Junk folder is available.".as_warning(); return; };
        let rule = quick_rules::preset_rule(&quick_rules::Preset::Block(junk), &subject, &quick_rules::new_id());
        self.ask_open(Ask::BlockSender { id: id.into(), sender: quick_rules::sender_name(&subject), rule });
        cx.request_redraw_all();
    }

    pub(super) fn save_reader_rule(&mut self, cx: &mut Cx<'_, Msg>, id: &str, rule: Value) {
        if self.rules_subject(id).is_none() { return; }
        if self.demo { self.status = format!("Filter saved (demo): {}", rule["name"].as_str().unwrap_or_default()).into(); return; }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        self.status = "Saving filter…".as_info();
        super::settings_view::server_queue(Box::new(move || {
            let res = quick_rules::save(&c, &rule);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.status = match res { Ok(said) => Status::success(said), Err(e) => Status::error(format!("Could not save the filter: {e}")) };
                sh.settings_server_load();
                cx.request_redraw_all();
            });
        }));
        cx.request_redraw_all();
    }

    pub(super) fn add_message_sender(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        // the open message, or a card of its conversation (the ring's): its own sender
        let Some(m) = self.scope_message(id).filter(|_| self.reader.is_ready()) else { return };
        let sender = &m["from"][0];
        let Some(address) = sender["email"].as_str().filter(|e| reader::valid_email(e)) else { return };
        let name = sender["name"].as_str().unwrap_or_default().to_string();
        self.add_sender_contact(cx, name, address.into());
    }

    pub(super) fn add_sender_contact(&mut self, cx: &mut Cx<'_, Msg>, name: String, address: String) {
        if self.contacts.page.as_ref().is_some_and(|p| p.editing()) {
            self.ask_open(Ask::ReplaceContact { name, address });
        } else {
            self.open_sender_contact(cx, &name, &address);
        }
        cx.request_redraw_all();
    }

    pub(super) fn open_sender_contact(&mut self, cx: &mut Cx<'_, Msg>, name: &str, address: &str) {
        self.open_contacts(cx);
        if let Some(page) = self.contacts.page.as_mut() { page.start_new_for(name, address); }
    }
}
