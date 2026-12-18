//! The writing tools' attachments, draft revision, send later, options, Markdown, undo delay and
//! send journal, against the fake server.
use super::super::{fake, mail, run_tool, Approve, Ctx, Host, Outcome};
use super::SUBMISSION;
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn run(ctx: &Ctx, name: &str, args: Value) -> Result<Outcome, String> {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx)
}

fn store() -> fake::Store {
    fake::store()
        .mailbox("a", json!({"id": "drafts", "name": "Drafts", "role": "drafts"}))
        .object("a", "FileNode", json!({"id": "f1", "name": "notes.md", "type": "text/markdown", "blobId": "fb1", "size": 9, "parentId": null}))
        .object("a", "FileNode", json!({"id": "dir", "name": "Projects", "nodeType": "directory", "parentId": null}))
        .blob("fb1", "the notes")
}

/// A context on `store`; with `hold` the account allows delayed sending (FUTURERELEASE).
fn context(store: &fake::Store, actions: Actions, host: Arc<dyn Host>, hold: bool, tags: Vec<crate::tags::TagDef>) -> Ctx {
    let mut client = store.client("a");
    if hold {
        client.session["accounts"]["a"]["accountCapabilities"][SUBMISSION] =
            json!({"maxDelayedSend": 7 * 86400, "submissionExtensions": {"FUTURERELEASE": [], "DSN": []}});
        client.set_live_session(client.session.clone());
    }
    let mail = fake::TestMail::new(vec![mail::Login::with_id(fake::LOGIN, client)], tags);
    Ctx::new(&Settings { actions, ..Default::default() }, host, Arc::new(mail), Cancel::new())
}

fn host(answer: bool) -> Arc<fake::TestHost> { Arc::new(fake::TestHost::new(answer)) }

fn drafts_in(store: &fake::Store) -> Vec<Value> {
    store.emails("a").into_iter().filter(|e| e["keywords"]["$draft"] == true).collect()
}

fn parts(email: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut queue = vec![email["bodyStructure"].clone()];
    while let Some(part) = queue.pop() {
        if let Some(children) = part["subParts"].as_array() { queue.extend(children.iter().cloned()); }
        if part["blobId"].is_string() { out.push(part); }
    }
    out
}

#[test]
fn attachments_of_messages_and_files_are_listed_on_the_card_and_attached() {
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    let args = json!({"to": ["to@example.test"], "subject": "Files", "body": "Attached.",
        "attachFromMessages": [{"message": fake::message("M2"), "name": "notes.txt"}], "attachFromFiles": ["f1"]});
    assert_eq!(run(&c, "send_message", args).unwrap().content, "Sent.");
    let card = &h.asked()[0];
    assert!(card.always && card.description.ends_with("with 2 attachments"), "{}", card.description);
    let details = card.details.as_deref().unwrap();
    assert!(details.contains("Attachment: notes.txt (text/plain, 12 bytes)"), "{details}");
    assert!(details.contains("Attachment: notes.md (text/markdown, 9 bytes)"), "{details}");
    let sent = &s.calls("Email/set")[0]["create"]["d"];
    let blobs: Vec<_> = parts(sent).iter().map(|p| p["blobId"].clone()).collect();
    assert!(blobs.contains(&json!("b2")) && blobs.contains(&json!("fb1")));
    assert!(s.calls("Blob/copy").is_empty(), "both blobs are in the sending account");

    // a PDF cannot be checked for keys: only the composer may send it
    let pdf = json!({"to": ["to@example.test"], "body": "PDF", "attachFromMessages": [{"message": fake::message("M2"), "name": "scan.pdf"}]});
    assert_eq!(run(&c, "save_draft", pdf.clone()).unwrap_err(), super::UNREADABLE_ATTACHMENT);
    assert_eq!(run(&c, "send_message", pdf).unwrap_err(), super::UNREADABLE_ATTACHMENT);
    assert_eq!(h.asked().len(), 1, "a refused message gets no approval card");
    // folders, unknown names and other logins are refused before any card
    let folder = run(&c, "save_draft", json!({"body": "x", "attachFromFiles": ["dir"]})).unwrap_err();
    assert!(folder.contains("folder"), "{folder}");
    let missing = run(&c, "save_draft", json!({"body": "x", "attachFromMessages": [{"message": fake::message("M2"), "name": "nope.doc"}]})).unwrap_err();
    assert!(missing.contains("notes.txt, scan.pdf"), "{missing}");
    let other = json!({"id": "M2", "account": "a", "login": "elsewhere"});
    assert!(run(&c, "save_draft", json!({"body": "x", "attachFromMessages": [{"message": other, "name": "notes.txt"}]})).is_err());
    assert_eq!(h.asked().len(), 1);
}

#[test]
fn open_compose_hands_the_reviewed_attachments_and_options_to_the_composer() {
    struct Composer(Mutex<Vec<Value>>);
    impl Host for Composer {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { true }
        fn compose(&self, args: &Value) -> Result<(), String> { self.0.lock().unwrap().push(args.clone()); Ok(()) }
    }
    let s = store();
    let tags = vec![crate::tags::TagDef { id: "work".into(), label: "Work".into(), color: "#3366FF".into() }];
    let h = Arc::new(Composer(Mutex::new(Vec::new())));
    let c = context(&s, Actions::Ask, h.clone(), false, tags);
    // the PDF goes to the composer: the user sends it there
    run(&c, "open_compose", json!({"to": ["to@example.test"], "body": "**Hi**", "bodyFormat": "markdown",
        "attachFromMessages": [{"message": fake::message("M2"), "name": "scan.pdf"}], "attachFromFiles": ["f1"],
        "priority": "high", "readReceipt": true, "deliveryNotice": true, "tags": ["Work"]})).unwrap();
    let opened = h.0.lock().unwrap().remove(0);
    let p = &opened["_prepared"];
    let names: Vec<_> = p["parts"].as_array().unwrap().iter().map(|part| part["name"].clone()).collect();
    assert_eq!(names, [json!("scan.pdf"), json!("notes.md")]);
    assert_eq!((p["priority"].clone(), p["readReceipt"].clone(), p["deliveryNotice"].clone()), (json!(1), json!(true), json!(true)));
    assert_eq!(p["keywords"], json!(["$label:work"]));
    assert!(p["bodyHtml"].as_str().unwrap().contains("<strong>Hi</strong>"));
    assert!(s.calls("Email/set").is_empty(), "nothing is written before the user sends");
    let unknown = run(&c, "open_compose", json!({"body": "x", "tags": ["Nope"]})).unwrap_err();
    assert!(unknown.contains("No tag called"), "{unknown}");
}

#[test]
fn a_revised_draft_replaces_the_old_one_and_keeps_its_attachments() {
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    run(&c, "save_draft", json!({"to": ["to@example.test"], "subject": "Plan", "body": "First version",
        "attachFromFiles": ["f1"]})).unwrap();
    let first = drafts_in(&s);
    assert_eq!(first.len(), 1);
    let first_id = first[0]["id"].as_str().unwrap().to_owned();
    let revised = run(&c, "save_draft", json!({"draftId": {"id": first_id, "account": "a", "login": fake::LOGIN},
        "to": ["to@example.test"], "body": "Second version"})).unwrap();
    assert_eq!(revised.content, "Saved to Drafts, replacing the earlier version.");
    let now = drafts_in(&s);
    assert_eq!(now.len(), 1, "no duplicate draft");
    assert_ne!(now[0]["id"], first_id.as_str());
    assert_eq!(now[0]["subject"], "Plan", "the draft's subject stays when none is given");
    assert_eq!(now[0]["bodyValues"]["t"]["value"], "Second version");
    assert!(parts(&now[0]).iter().any(|p| p["blobId"] == "fb1"), "the draft's attachment is kept");
    let card = h.asked().pop().unwrap();
    assert!(card.description.starts_with("Save a revised draft"), "{}", card.description);
    assert!(card.details.unwrap().contains("Replaces draft: “Plan”"));

    // sending the revision removes the draft it revises
    let id = now[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(run(&c, "send_message", json!({"draftId": {"id": id, "account": "a", "login": fake::LOGIN},
        "to": ["to@example.test"], "body": "Final"})).unwrap().content, "Sent.");
    assert!(drafts_in(&s).is_empty(), "{:?}", drafts_in(&s));
    assert!(s.email_of("a", &id).is_null());
    // a message that is not a draft cannot be revised
    let error = run(&c, "save_draft", json!({"draftId": fake::message("M1"), "body": "x"})).unwrap_err();
    assert!(error.contains("not a draft"), "{error}");
}

#[test]
fn options_reach_the_message_and_the_card() {
    let s = store();
    let tags = vec![crate::tags::TagDef { id: "work".into(), label: "Work".into(), color: "#3366FF".into() }];
    let h = host(true);
    let c = context(&s, Actions::Auto, h.clone(), true, tags);
    run(&c, "send_message", json!({"to": ["to@example.test"], "body": "Important", "priority": "high",
        "readReceipt": true, "deliveryNotice": true, "tags": ["work"]})).unwrap();
    let mail = &s.calls("Email/set")[0]["create"]["d"];
    assert_eq!(mail["header:Importance:asText"], "high");
    assert_eq!(mail["header:Disposition-Notification-To:asAddresses"][0]["email"], "ann@example.test");
    assert_eq!(mail["keywords"]["$label:work"], true);
    let envelope = &s.calls("EmailSubmission/set")[0]["create"]["s"]["envelope"];
    assert_eq!(envelope["rcptTo"][0]["parameters"]["NOTIFY"], "SUCCESS,FAILURE,DELAY");
    let details = h.asked()[0].details.clone().unwrap();
    for line in ["Priority: high", "Read receipt: requested", "Delivery notice: requested\n", "Tags: Work"] {
        assert!(details.contains(line), "{line}: {details}");
    }
    assert!(run(&c, "send_message", json!({"to": ["to@example.test"], "body": "x", "priority": "urgent"})).is_err());
}

#[test]
fn a_markdown_body_is_sent_formatted_and_its_links_are_reviewed() {
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    run(&c, "send_message", json!({"to": ["to@example.test"], "body": "Hello **team**\n\n- [agenda](https://example.test/agenda)",
        "bodyFormat": "markdown"})).unwrap();
    let mail = &s.calls("Email/set")[0]["create"]["d"];
    let html = mail["bodyValues"]["h"]["value"].as_str().unwrap();
    assert!(html.contains("<strong>team</strong>") || html.contains("<b>team</b>"), "{html}");
    assert!(html.contains("https://example.test/agenda"));
    assert!(!mail["bodyValues"]["t"]["value"].as_str().unwrap().contains("**"));
    assert_eq!(h.asked()[0].html_link_count, Some(1));
    assert!(run(&c, "save_draft", json!({"body": "x", "bodyFormat": "rtf"})).unwrap_err().contains("text or markdown"));
}

#[test]
fn a_send_waits_the_undo_delay_and_a_scheduled_one_is_listed_moved_and_cancelled() {
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Auto, h.clone(), true, vec![]);
    let delay = super::undo_delay().min(7 * 86400);
    let sent = run(&c, "send_message", json!({"to": ["to@example.test"], "subject": "Now", "body": "Now"})).unwrap();
    let envelope = &s.calls("EmailSubmission/set")[0]["create"]["s"]["envelope"];
    if delay > 0 {
        assert_eq!(envelope["mailFrom"]["parameters"]["HOLDFOR"], delay.to_string());
        assert!(sent.content.contains(&format!("held for {delay} seconds")), "{}", sent.content);
        assert!(h.asked()[0].details.as_deref().unwrap().contains(&format!("Undo delay: held {delay} seconds")));
    } else {
        assert!(envelope["mailFrom"]["parameters"]["HOLDFOR"].is_null());
    }

    let at = chrono::Utc::now().timestamp_millis() + 2 * 86_400_000;
    let iso = chrono::DateTime::from_timestamp_millis(at).unwrap().to_rfc3339();
    let scheduled = run(&c, "send_message", json!({"to": ["to@example.test"], "subject": "Later", "body": "Later", "sendAt": iso})).unwrap();
    assert!(scheduled.content.starts_with("Scheduled to send at "), "{}", scheduled.content);
    let card = h.asked().pop().unwrap();
    assert!(card.always, "a scheduled send is asked in Automatic mode too");
    assert_eq!(card.confirm_label.as_deref(), Some("Schedule email"));
    assert!(card.description.starts_with("Schedule new message “Later”") && card.description.contains("(your time, UTC"), "{}", card.description);
    let hold: u64 = s.calls("EmailSubmission/set")[1]["create"]["s"]["envelope"]["mailFrom"]["parameters"]["HOLDFOR"]
        .as_str().unwrap().parse().unwrap();
    assert!((2 * 86400 - 5..=2 * 86400).contains(&hold), "{hold}");
    assert!(run(&c, "save_draft", json!({"body": "x", "sendAt": iso})).unwrap_err().contains("only for send_message"));
    let past = run(&c, "send_message", json!({"to": ["to@example.test"], "body": "x", "sendAt": "2020-01-01T09:00"})).unwrap_err();
    assert!(past.contains("future"), "{past}");

    let listed = run(&c, "list_scheduled", json!({})).unwrap().content;
    assert!(listed.contains("\"Later\""), "{listed}");
    let later = s.emails("a").into_iter().find(|e| e["subject"] == "Later").unwrap();
    let id = json!({"id": later["id"], "account": "a", "login": fake::LOGIN});

    // moving and cancelling ask first, also in Automatic mode
    let new_at = chrono::Utc::now().timestamp_millis() + 3 * 86_400_000;
    let new_iso = chrono::DateTime::from_timestamp_millis(new_at).unwrap().to_rfc3339();
    let skip = context(&s, Actions::Auto, host(false), true, vec![]);
    run(&skip, "reschedule_message", json!({"id": id, "sendAt": new_iso})).unwrap();
    run(&skip, "cancel_scheduled", json!({"id": id})).unwrap();
    assert_eq!(s.calls("EmailSubmission/set").len(), 2, "a skipped card changes nothing");

    let moved = run(&c, "reschedule_message", json!({"id": id, "sendAt": new_iso})).unwrap();
    assert!(moved.content.starts_with("Rescheduled for "), "{}", moved.content);
    let card = h.asked().pop().unwrap();
    assert!(card.always && card.description.starts_with("Reschedule “Later” to to@example.test from "), "{}", card.description);
    let cancelled = run(&c, "cancel_scheduled", json!({"id": id})).unwrap();
    assert_eq!(cancelled.content, "Send cancelled. The message is back in Drafts.");
    let card = h.asked().pop().unwrap();
    assert!(card.always && card.description.starts_with("Cancel the send of “Later”"), "{}", card.description);
    assert_eq!(s.email_of("a", later["id"].as_str().unwrap())["keywords"]["$draft"], true);
    let gone = run(&c, "cancel_scheduled", json!({"id": id})).unwrap_err();
    assert!(gone.contains("not scheduled"), "{gone}");
}

#[test]
fn a_send_whose_answer_was_lost_is_looked_up_instead_of_sent_twice() {
    let args = || json!({"to": ["to@example.test"], "subject": "Once", "body": "Only once, please."});
    // The server made the submission and the answer was lost: the send is confirmed by a
    // look-up, and the same message sent again later is a new, separate send.
    {
        let s = store();
        let c = context(&s, Actions::Ask, host(true), false, vec![]);
        let lose = Arc::new(Mutex::new(true));
        let (server, flag) = (s.clone(), lose.clone());
        s.override_call(move |calls| {
            if calls[0][0] != "EmailSubmission/set" || !std::mem::replace(&mut *flag.lock().unwrap(), false) { return None; }
            server.client("a").call(calls.clone()).unwrap();
            Some(Err("connection reset".into()))
        });
        assert_eq!(run(&c, "send_message", args()).unwrap().content, "Sent.");
        assert_eq!(s.calls("EmailSubmission/set").len(), 1);
        run(&c, "send_message", args()).unwrap();
        assert_eq!(s.calls("EmailSubmission/set").len(), 2, "a confirmed send leaves no journal behind");
    }
    // The answer was lost and nothing shows the submission: the assistant says so, and a
    // repeat of the same message looks for the first send instead of sending a second copy.
    {
        let s = store();
        let c = context(&s, Actions::Ask, host(true), false, vec![]);
        let submits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = submits.clone();
        s.override_call(move |calls| (calls[0][0] == "EmailSubmission/set").then(|| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("connection reset".into())
        }));
        let first = run(&c, "send_message", args()).unwrap_err();
        assert!(first.contains("Do not send it again"), "{first}");
        let second = run(&c, "send_message", args()).unwrap_err();
        assert!(second.contains("Do not send it again"), "{second}");
        assert_eq!(submits.load(std::sync::atomic::Ordering::SeqCst), 1, "the repeat sent no second submission");
    }
}
