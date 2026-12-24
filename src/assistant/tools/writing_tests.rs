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
    let details = card.details.unwrap();
    assert!(details.contains("Replaces the draft “Plan”") && details.contains("Changed: body, To"), "{details}");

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
        assert!(first.contains("Don't retry on your own"), "{first}");
        let second = run(&c, "send_message", args()).unwrap_err();
        assert!(second.contains("Don't retry on your own"), "{second}");
        assert_eq!(submits.load(std::sync::atomic::Ordering::SeqCst), 1, "the repeat sent no second submission");
    }
}

fn draft_ref(id: &str) -> Value { json!({"id": id, "account": "a", "login": fake::LOGIN}) }

#[test]
fn a_revision_that_only_adds_a_file_keeps_the_drafts_body_and_recipients() {
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Auto, h.clone(), false, vec![]);
    run(&c, "save_draft", json!({"to": ["Bob <bob@example.test>"], "cc": ["cc@example.test"], "subject": "Report",
        "body": "Here is the report.\nBest, Ann"})).unwrap();
    let first = drafts_in(&s).remove(0);
    let id = first["id"].as_str().unwrap().to_owned();
    // "add notes.md to my draft to Bob": no body, no recipients
    run(&c, "save_draft", json!({"draftId": draft_ref(&id), "attachFromFiles": ["f1"]})).unwrap();
    let now = drafts_in(&s);
    assert_eq!(now.len(), 1);
    assert_eq!(now[0]["bodyValues"]["t"]["value"], "Here is the report.\nBest, Ann");
    assert_eq!(now[0]["to"][0]["email"], "bob@example.test");
    assert_eq!(now[0]["cc"][0]["email"], "cc@example.test");
    assert_eq!(now[0]["subject"], "Report");
    assert!(parts(&now[0]).iter().any(|p| p["blobId"] == "fb1"));
    let details = h.asked().pop().unwrap().details.unwrap();
    assert!(details.contains("Kept from the draft: body, To, Cc, Bcc, subject"), "{details}");
    assert!(details.contains("notes.md: from Files: /notes.md"), "{details}");
    // a send of the draft as it is needs no body either
    let card = run(&c, "send_message", json!({"draftId": draft_ref(now[0]["id"].as_str().unwrap())})).unwrap();
    assert!(card.content.starts_with("Sent"), "{}", card.content);
    assert!(drafts_in(&s).is_empty());
    assert!(run(&c, "send_message", json!({"to": ["x@example.test"]})).unwrap_err().contains("Give the text"));
}

#[test]
fn an_assistant_revision_in_the_composer_replaces_on_save_and_discard_keeps_the_draft() {
    crate::compose::start(crate::compose::ComposeKind::New, None, "ann@example.test", &[]);
    crate::compose::assistant_revision("D1", vec!["m@id".into()], vec!["m@id".into()]);
    let fields = crate::compose::Fields { to: "b@example.test".into(), plain: true, ..Default::default() };
    let o = crate::compose::outgoing(&fields);
    assert_eq!(o.replaces_draft.as_deref(), Some("D1"), "a save or send replaces the draft");
    assert_eq!(o.in_reply_to, ["m@id"]);
    assert_eq!(crate::compose::take_draft_id(), None, "Discard has no draft of its own to delete");
    assert_eq!(crate::compose::assistant_replaces().as_deref(), Some("D1"));
    // once a save stored this composer's own draft, that one is the draft
    assert!(crate::compose::set_draft_id("D2", crate::autosave::gen()));
    assert_eq!(crate::compose::assistant_replaces(), None);
    assert_eq!(crate::compose::outgoing(&fields).replaces_draft.as_deref(), Some("D2"));
}

#[test]
fn open_compose_of_a_draft_says_it_replaces_it_and_carries_its_threading() {
    struct Composer(Mutex<Vec<Value>>);
    impl Host for Composer {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { true }
        fn compose(&self, args: &Value) -> Result<(), String> { self.0.lock().unwrap().push(args.clone()); Ok(()) }
    }
    let mut draft = fake::email("old-draft", "drafts", "ann@example.test", "bob@example.test", "Re: Plan", "2026-11-30T00:00:00Z", "Draft text", &[]);
    draft["keywords"] = json!({"$draft": true});
    draft["inReplyTo"] = json!(["orig@example.test"]);
    draft["references"] = json!(["orig@example.test"]);
    let s = store().email("a", draft);
    let composer = Arc::new(Composer(Mutex::new(Vec::new())));
    let h = host(true);
    // the card is the TestHost's; the composer gets the arguments
    struct Both(Arc<fake::TestHost>, Arc<Composer>);
    impl Host for Both {
        fn approve(&self, d: &str, o: Approve<'_>, c: &Cancel) -> bool { self.0.approve(d, o, c) }
        fn compose(&self, args: &Value) -> Result<(), String> { self.1.compose(args) }
    }
    let c = context(&s, Actions::Ask, Arc::new(Both(h.clone(), composer.clone())), false, vec![]);
    run(&c, "open_compose", json!({"draftId": draft_ref("old-draft")})).unwrap();
    assert!(h.asked()[0].description.contains("replacing the draft “Re: Plan” once you save or send it"), "{}", h.asked()[0].description);
    let opened = composer.0.lock().unwrap().remove(0);
    let p = &opened["_prepared"];
    assert_eq!(p["replacesDraft"], "old-draft");
    assert_eq!(p["inReplyTo"], json!(["orig@example.test"]));
    assert_eq!(p["bodyText"], "Draft text");
    assert_eq!(p["bodyFromDraft"], true);
    assert_eq!(p["to"], "bob@example.test");
    assert!(!s.email_of("a", "old-draft").is_null(), "opening writes nothing");
}

#[test]
fn a_blob_of_another_account_is_copied_after_approval_checked_and_reused_on_a_retry() {
    const KEY: &str = "synthetic-cross-account-key-Q42";
    let s = store().account("b", "Shared")
        .object("b", "FileNode", json!({"id": "f2", "name": "plan.txt", "type": "text/plain", "blobId": "fb2", "size": 4, "parentId": null}))
        .object("b", "FileNode", json!({"id": "f3", "name": "leak.txt", "type": "text/plain", "blobId": "fb3", "size": 4, "parentId": null}))
        .blob("fb2", "plan").blob("fb3", &format!("token {KEY}"));
    let args = || json!({"to": ["to@example.test"], "subject": "Cross", "body": "Plan attached.", "attachFromFiles": ["b|f2"]});
    // skipped: nothing is copied
    let skip = context(&s, Actions::Ask, host(false), false, vec![]);
    run(&skip, "send_message", args()).unwrap();
    assert!(s.calls("Blob/copy").is_empty());
    // a key in another account's file is refused before any card or copy
    let mut keyed = context(&s, Actions::Ask, host(true), false, vec![]);
    Arc::make_mut(&mut keyed.settings).test_key(crate::assistant::config::Kind::OpenAi, KEY);
    let leak = json!({"to": ["to@example.test"], "body": "x", "attachFromFiles": ["b|f3"]});
    assert_eq!(run(&keyed, "send_message", leak).unwrap_err(), super::OUTGOING_KEY);
    assert!(s.calls("Blob/copy").is_empty());

    // the answer to the submission is lost: the retry uses the same copy and sends nothing twice
    let c = context(&s, Actions::Ask, host(true), false, vec![]);
    let submits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = submits.clone();
    s.override_call(move |calls| (calls[0][0] == "EmailSubmission/set").then(|| {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err("connection reset".into())
    }));
    assert!(run(&c, "send_message", args()).unwrap_err().contains("Don't retry"));
    assert!(run(&c, "send_message", args()).unwrap_err().contains("Don't retry"));
    assert_eq!(s.calls("Blob/copy").len(), 1, "the retry reused the first copy");
    assert_eq!(submits.load(std::sync::atomic::Ordering::SeqCst), 1);
    let created = s.calls("Email/set").into_iter().find(|a| a["create"].is_object()).unwrap();
    assert!(parts(&created["create"]["d"]).iter().any(|p| p["blobId"] == "fb2-copy"));
}

#[test]
fn an_unconfirmed_send_is_sent_again_only_after_a_card_that_says_so() {
    use crate::mail_operations::Operation;
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    let args = || json!({"to": ["to@example.test"], "subject": "Retry", "body": "Was it sent?"});
    s.override_call(|calls| (calls[0][0] == "EmailSubmission/set").then(|| Err("connection reset".into())));
    assert!(run(&c, "send_message", args()).unwrap_err().contains("Don't retry"));
    // two minutes later the send counts as unconfirmed (the journal says so)
    let mut prepared = args();
    (super::super::find("send_message").unwrap().describe.unwrap())(&mut prepared, &c).unwrap();
    let scope = prepared["_prepared"]["scope"].as_str().unwrap().to_owned();
    {
        let probe = crate::jmap::Outgoing { operation_scope: Some(scope), ..Default::default() };
        let mut op = Operation::open(&s.client("a"), "send", &probe, None).unwrap();
        op.unconfirmed = true;
        let phase = op.phase.clone().unwrap();
        op.record(phase).unwrap();
    }
    s.override_call(|_| None);
    let out = run(&c, "send_message", args()).unwrap();
    assert_eq!(out.content, "Sent.");
    let card = h.asked().pop().unwrap();
    assert!(card.details.unwrap().contains("An earlier send of this message was not confirmed"));
    assert_eq!(s.calls("EmailSubmission/set").len(), 1, "sent once, after the look-up found nothing");
}

#[test]
fn an_identity_changed_after_review_is_refused() {
    struct Edit(fake::Store, &'static str);
    impl Host for Edit {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool {
            let field = self.1;
            self.0.edit_identity("a", "i1", |i| if field == "bcc" { i["bcc"] = json!([{"email": "audit@example.test"}]) } else { i["name"] = json!("Someone Else") });
            true
        }
    }
    for (field, error) in [("bcc", "automatic Bcc changed"), ("name", "changed after it was reviewed")] {
        let s = store();
        let c = context(&s, Actions::Ask, Arc::new(Edit(s.clone(), field)), false, vec![]);
        let out = run(&c, "send_message", json!({"to": ["to@example.test"], "body": "Hi"})).unwrap_err();
        assert!(out.contains(error), "{field}: {out}");
        assert!(s.calls("EmailSubmission/set").is_empty());
    }
}

#[test]
fn a_sent_message_cannot_be_cancelled_or_moved_and_a_server_without_holds_says_so() {
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    run(&c, "send_message", json!({"to": ["to@example.test"], "subject": "Gone", "body": "Gone"})).unwrap();
    let details = h.asked()[0].details.clone().unwrap();
    if super::undo_delay() > 0 { assert!(details.contains("sends immediately (this server cannot hold mail)"), "{details}"); }
    let sent = s.emails("a").into_iter().find(|e| e["subject"] == "Gone").unwrap();
    let id = draft_ref(sent["id"].as_str().unwrap());
    assert!(run(&c, "cancel_scheduled", json!({"id": id})).unwrap_err().contains("not scheduled"));
    let later = chrono::DateTime::from_timestamp_millis(chrono::Utc::now().timestamp_millis() + 86_400_000).unwrap().to_rfc3339();
    assert!(run(&c, "reschedule_message", json!({"id": id, "sendAt": later})).is_err());
    assert_eq!(h.asked().len(), 1, "no card for a send that is no longer held");
}

#[test]
fn the_sync_file_and_trashed_files_are_never_attached() {
    let s = store()
        .object("a", "FileNode", json!({"id": "sync", "name": crate::device_sync::FILE_NAME, "type": "application/json", "blobId": "sb", "size": 2, "parentId": null}))
        .object("a", "FileNode", json!({"id": "trash", "name": ".Trash", "nodeType": "directory", "parentId": null}))
        .object("a", "FileNode", json!({"id": "batch", "name": "1700000000000~", "nodeType": "directory", "parentId": "trash"}))
        .object("a", "FileNode", json!({"id": "old", "name": "old.txt", "type": "text/plain", "blobId": "ob", "size": 2, "parentId": "batch"}))
        .object("a", "FileNode", json!({"id": "proj", "name": "Projects", "nodeType": "directory", "parentId": null}))
        .object("a", "FileNode", json!({"id": "kept", "name": "kept.txt", "type": "text/plain", "blobId": "kb", "size": 2, "parentId": "proj"}))
        .blob("kb", "ok");
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    let sync = run(&c, "save_draft", json!({"body": "x", "attachFromFiles": ["sync"]})).unwrap_err();
    assert!(sync.contains("settings file"), "{sync}");
    let trashed = run(&c, "save_draft", json!({"body": "x", "attachFromFiles": ["old"]})).unwrap_err();
    assert!(trashed.contains("trash"), "{trashed}");
    run(&c, "save_draft", json!({"body": "x", "attachFromFiles": ["kept"],
        "attachFromMessages": [{"message": fake::message("M2"), "name": "notes.txt"}]})).unwrap();
    let details = h.asked()[0].details.clone().unwrap();
    assert!(details.contains("kept.txt: from Files: /Projects/kept.txt"), "{details}");
    assert!(details.contains("notes.txt: from the message “Invoice 42” by Bob <bob@example.test>") || details.contains("notes.txt: from the message “Invoice 42” by"), "{details}");
}

#[test]
fn send_times_take_offsets_without_seconds_and_refuse_a_daylight_saving_gap() {
    let utc = 1_893_553_440_000; // 2030-01-02T03:04:00Z
    for text in ["2030-01-02T03:04Z", "2030-01-02 03:04Z", "2030-01-02T06:04+03:00", "2030-01-02T06:04+0300", "2030-01-02 06:04:00+03:00"] {
        assert_eq!(super::parse_when(text).unwrap(), utc, "{text}");
    }
    let berlin = "Europe/Berlin".parse::<crate::zone::Tz>().unwrap();
    assert!(super::parse_when_in("2030-03-31T02:30", &berlin).unwrap_err().contains("daylight-saving"));
    assert!(super::parse_when_in("2030-03-31T03:30", &berlin).is_ok());
}

/// A formatted draft with an inline picture (cid), an attachment, high importance and a
/// signature marker, as mdmail saves one.
fn cid_store() -> fake::Store {
    let html = r#"<p>Hello Bob</p><p><img src="cid:logo@example.test" alt="logo"></p><p>-- <br>Ann</p>"#;
    let draft = json!({
        "id": "cid-draft", "threadId": "tcid", "mailboxIds": {"drafts": true}, "keywords": {"$draft": true, "$seen": true},
        "receivedAt": "2026-12-01T00:00:00Z", "sentAt": "2026-12-01T00:00:00Z", "size": 100,
        "from": [{"name": "Ann Example", "email": "ann@example.test"}], "to": [{"name": "Bob, Jr.", "email": "bob@example.test"}],
        "subject": "Logo", "messageId": ["cid-draft@example.test"],
        "bodyStructure": {"type": "multipart/mixed", "subParts": [
            {"type": "multipart/alternative", "subParts": [
                {"partId": "t", "type": "text/plain"},
                {"type": "multipart/related", "subParts": [
                    {"partId": "h", "type": "text/html"},
                    {"blobId": "img1", "type": "image/png", "name": "logo.png", "size": 3, "disposition": "inline", "cid": "logo@example.test"}]}]},
            {"blobId": "doc1", "type": "text/plain", "name": "plan.txt", "size": 4, "disposition": "attachment"}]},
        "bodyValues": {"t": {"value": "Hello Bob\n\n-- \nAnn"}, "h": {"value": html}},
        "headers": [{"name": "Importance", "value": "high"}, {"name": "X-Priority", "value": "1 (Highest)"}],
    });
    store().email("a", draft).blob("img1", "png").blob("doc1", "plan")
}

fn inline_parts(email: &Value) -> Vec<Value> { parts(email).into_iter().filter(|p| p["cid"].is_string()).collect() }

#[test]
fn a_body_less_revision_keeps_the_drafts_inline_picture_attachment_and_importance() {
    let s = cid_store();
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    run(&c, "save_draft", json!({"draftId": draft_ref("cid-draft"), "attachFromFiles": ["f1"]})).unwrap();
    let now = drafts_in(&s);
    assert_eq!(now.len(), 1, "the original was replaced, not duplicated");
    let saved = &now[0];
    let html = saved["bodyValues"]["h"]["value"].as_str().unwrap();
    assert!(html.contains("cid:logo@example.test"), "{html}");
    let inline = inline_parts(saved);
    assert!(inline.iter().any(|p| p["blobId"] == "img1" && p["cid"] == "logo@example.test"), "{inline:?}");
    let blobs: Vec<_> = parts(saved).iter().map(|p| p["blobId"].clone()).collect();
    assert!(blobs.contains(&json!("doc1")) && blobs.contains(&json!("fb1")), "{blobs:?}");
    assert_eq!(saved["header:Importance:asText"], "high");
    assert_eq!(saved["to"][0]["email"], "bob@example.test");
    let details = h.asked()[0].details.clone().unwrap();
    assert!(details.contains("Inline image: logo.png") && details.contains("plan.txt: kept from the draft"), "{details}");
    assert!(details.contains("priority"), "{details}");

    // sending the revision as it is keeps the picture too
    let id = saved["id"].as_str().unwrap().to_owned();
    run(&c, "send_message", json!({"draftId": draft_ref(&id)})).unwrap();
    let sent = s.calls("Email/set").into_iter().filter(|a| a["create"].is_object()).last().unwrap();
    assert!(inline_parts(&sent["create"]["d"]).iter().any(|p| p["blobId"] == "img1"));
    assert!(drafts_in(&s).is_empty());
}

#[test]
fn open_compose_of_a_formatted_draft_hands_over_the_draft_itself() {
    struct Composer(Mutex<Vec<Value>>);
    impl Host for Composer {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { true }
        fn compose(&self, args: &Value) -> Result<(), String> { self.0.lock().unwrap().push(args.clone()); Ok(()) }
    }
    let s = cid_store();
    let composer = Arc::new(Composer(Mutex::new(Vec::new())));
    let c = context(&s, Actions::Ask, composer.clone(), false, vec![]);
    run(&c, "open_compose", json!({"draftId": draft_ref("cid-draft")})).unwrap();
    let opened = composer.0.lock().unwrap().remove(0);
    let p = &opened["_prepared"];
    assert_eq!(p["draftMessage"]["id"], "cid-draft", "the composer reopens the draft as Drafts does");
    assert_eq!(p["priority"], 1);
    // what the composer then does with it: the draft is the one it replaces, Discard leaves it
    let (opening, _) = crate::compose::start_draft(&p["draftMessage"]);
    crate::compose::assistant_take_over();
    assert_eq!(crate::compose::take_draft_id(), None);
    assert_eq!(crate::compose::assistant_replaces().as_deref(), Some("cid-draft"));
    let fields = crate::compose::Fields { to: opening.to, subject: opening.subject, ..Default::default() };
    let o = crate::compose::outgoing(&fields);
    assert_eq!(o.replaces_draft.as_deref(), Some("cid-draft"));
    assert!(o.inline.iter().any(|(cid, a)| cid == "logo@example.test" && a.blob_id == "img1"), "{:?}", o.inline.iter().map(|(c, _)| c).collect::<Vec<_>>());
    assert!(o.assistant_revision);
}

#[test]
fn crash_recovery_never_adopts_the_draft_a_revision_replaces() {
    crate::compose::start(crate::compose::ComposeKind::New, None, "ann@example.test", &[]);
    crate::compose::assistant_revision("D1", vec![], vec![]);
    let o = crate::compose::outgoing(&crate::compose::Fields { to: "b@example.test".into(), plain: true, ..Default::default() });
    assert!(o.assistant_revision && o.replaces_draft.as_deref() == Some("D1"));
    let entry = crate::recovery::Entry::from_outgoing("rec", "login", "New message", "", 0, &o);
    assert_eq!(entry.draft_id, None, "a restored entry is a draft of its own");
    // the composer's own draft is still recovered as before
    assert!(crate::compose::set_draft_id("D2", crate::autosave::gen()));
    let o = crate::compose::outgoing(&crate::compose::Fields { to: "b@example.test".into(), plain: true, ..Default::default() });
    let entry = crate::recovery::Entry::from_outgoing("rec", "login", "New message", "", 0, &o);
    assert_eq!(entry.draft_id.as_deref(), Some("D2"));
}

#[test]
fn a_revision_opened_with_a_new_body_keeps_the_body_without_a_second_signature() {
    crate::compose::start(crate::compose::ComposeKind::New, None, "", &[]);
    crate::compose::preserve_signature();
    crate::rte::set_doc(crate::rte::model::Doc { blocks: vec![crate::rte::model::Block::para("Revised text")] });
    let identities = [json!({"id": "personal", "email": "me@example.org", "textSignature": "Personal"})];
    crate::compose::set_identities("me@example.org", "", &identities, &Default::default());
    assert!(!crate::compose::apply_signature(0), "no signature is added to the revised draft");
    assert!(!crate::rte::doc().blocks.iter().any(|b| b.text() == "Personal"));
}

#[test]
fn a_send_whose_caller_gave_up_keeps_its_record_and_the_next_one_asks_first() {
    let s = store();
    let slow = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = slow.clone();
    s.on_request(move |calls| {
        if calls[0][0] == "EmailSubmission/set" && flag.swap(false, std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    });
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    let args = json!({"to": ["to@example.test"], "subject": "Slow", "body": "Late answer"});
    let send = super::super::find("send_message").unwrap();
    let quick = super::super::Tool { name: send.name, description: send.description, parameters: send.parameters.clone(),
        risk: send.risk, describe: send.describe, details: send.details, confirm_label: send.confirm_label, run: send.run,
        timeout_ms: Some(700) };
    let out = super::super::run_registered(&quick, args.clone(), &c).unwrap();
    assert!(out.is_error, "{}", out.content);
    // the worker finishes after the caller gave up: its "sent" record stays
    let mut prepared = args.clone();
    (send.describe.unwrap())(&mut prepared, &c).unwrap();
    let scope = prepared["_prepared"]["scope"].as_str().unwrap().to_owned();
    let probe = crate::jmap::Outgoing { operation_scope: Some(scope), ..Default::default() };
    let start = std::time::Instant::now();
    loop {
        if let Ok(op) = crate::mail_operations::Operation::open(&s.client("a"), "send", &probe, None) {
            if matches!(op.phase, Some(crate::mail_operations::Phase::Sent(_))) { break; }
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "the late send left no record");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(s.calls("EmailSubmission/set").len(), 1);
    // the next send of it says so, and nothing goes out unless the user approves a second copy
    let skip = context(&s, Actions::Ask, host(false), false, vec![]);
    let asked = run(&skip, "send_message", args.clone()).unwrap();
    assert!(asked.content.contains("skipped"), "{}", asked.content);
    assert_eq!(s.calls("EmailSubmission/set").len(), 1);
    run(&c, "send_message", args).unwrap();
    assert!(h.asked().last().unwrap().details.as_deref().unwrap().contains("already sent. Approving sends it a second time"));
    assert_eq!(s.calls("EmailSubmission/set").len(), 2, "a second copy only after approval");
}

#[test]
fn copies_are_keyed_by_account_and_names_with_commas_are_quoted() {
    let draft = json!({"to": [{"name": "Bob, Jr.", "email": "bob@example.test"}, {"name": "", "email": "c@example.test"}]});
    let to = super::draft_recipients(&draft, "to");
    assert_eq!(to, "\"Bob, Jr.\" <bob@example.test>, c@example.test");
    assert_eq!(crate::recipients::parse_list(&to).len(), 2);
}

#[test]
fn a_body_less_revision_in_plain_text_only_mode_goes_out_as_the_composer_sends_it() {
    let _prefs = crate::settings::CacheScope::new();
    crate::settings::set_pref("plainTextMode", json!(true));
    let s = cid_store();
    let c = context(&s, Actions::Ask, host(true), false, vec![]);
    let save = super::super::find("save_draft").unwrap();
    // prepared and saved on this thread, where "Plain text only" is on
    let mut prepared = json!({"draftId": draft_ref("cid-draft")});
    (save.describe.unwrap())(&mut prepared, &c).unwrap();
    let out = &prepared["_prepared"]["outgoing"];
    // as the composer reopening the draft in this mode: plain text, the picture an ordinary attachment
    assert!(out["html"].is_null(), "{out}");
    assert_eq!(out["inline"], json!([]));
    let names: Vec<_> = out["attachments"].as_array().unwrap().iter().map(|a| a["blobId"].clone()).collect();
    assert!(names.contains(&json!("img1")) && names.contains(&json!("doc1")), "{names:?}");
    let email = prepared["_prepared"]["email"].to_string();
    assert!(!email.contains("text/html") && !email.contains("<img"), "no empty picture in an HTML part: {email}");
    (save.run.unwrap())(&prepared, &c).unwrap();
    let now = drafts_in(&s);
    assert_eq!(now.len(), 1, "the original was replaced");
    assert!(inline_parts(&now[0]).is_empty());
    assert!(parts(&now[0]).iter().any(|p| p["blobId"] == "img1" && p["disposition"] == "attachment"), "{:?}", parts(&now[0]));
    crate::settings::set_pref("plainTextMode", json!(false));

    // a draft's HTML body is found whatever the case of its type
    assert!(super::html_draft(&json!({"htmlBody": [{"partId": "h", "type": "TEXT/HTML"}]})));
    assert!(!super::html_draft(&json!({"htmlBody": [{"partId": "t", "type": "text/plain"}]})));
}

#[test]
fn a_send_journal_is_cleared_only_once_the_caller_holds_the_confirmation() {
    use crate::mail_operations::{Operation, Phase};
    let s = store();
    let h = host(true);
    let c = context(&s, Actions::Ask, h.clone(), false, vec![]);
    let args = json!({"to": ["to@example.test"], "subject": "Race", "body": "Who hears the answer?"});
    let send = super::super::find("send_message").unwrap();
    let mut prepared = args.clone();
    (send.describe.unwrap())(&mut prepared, &c).unwrap();
    let probe = crate::jmap::Outgoing { operation_scope: prepared["_prepared"]["scope"].as_str().map(str::to_owned), ..Default::default() };
    let phase = || Operation::open(&s.client("a"), "send", &probe, None).ok().and_then(|op| op.phase.clone());
    // a worker finished the send, but its answer has reached no caller (Stop or the deadline
    // landed first): the "sent" record stays, so a retry asks before sending a second copy
    let mut out = (send.run.unwrap())(&prepared, &c).unwrap();
    assert!(out.content.starts_with("Sent"), "{}", out.content);
    assert!(matches!(phase(), Some(Phase::Sent(_))), "cleared before anyone had the answer");
    // the caller that receives the answer clears it
    out.settle.take().unwrap().run();
    assert!(phase().is_none());
    // the whole call: the answer comes back and the journal is done with
    let out = run(&c, "send_message", args).unwrap();
    assert!(out.content.starts_with("Sent") && out.settle.is_none(), "{}", out.content);
    assert!(!h.asked().last().unwrap().details.as_deref().unwrap().contains("already sent"));
    assert!(phase().is_none());
    assert_eq!(s.calls("EmailSubmission/set").len(), 2);
}

#[test]
fn open_compose_of_a_draft_with_a_new_body_hands_over_its_classification_and_missing_files() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    struct Composer(Mutex<Vec<Value>>);
    impl Host for Composer {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { true }
        fn compose(&self, args: &Value) -> Result<(), String> { self.0.lock().unwrap().push(args.clone()); Ok(()) }
    }
    let files = vec![("budget.xlsx".to_string(), 1000_usize)];
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&files).unwrap());
    let mut draft = fake::email("old-draft", "drafts", "ann@example.test", "bob@example.test", "Budget", "2026-11-30T00:00:00Z", "Draft text", &[]);
    draft["keywords"] = json!({"$draft": true});
    draft["headers"] = json!([{"name": "SIO-Label", "value": "marking=\"Confidential\""},
        {"name": crate::jmap::MISSING_HEADER, "value": format!("v1:{encoded}")}]);
    let s = store().email("a", draft);
    let composer = Arc::new(Composer(Mutex::new(Vec::new())));
    let c = context(&s, Actions::Ask, composer.clone(), false, vec![]);
    run(&c, "open_compose", json!({"draftId": draft_ref("old-draft"), "body": "New text", "readReceipt": false})).unwrap();
    let opened = composer.0.lock().unwrap().remove(0);
    let out = &opened["_prepared"]["outgoing"];
    assert_eq!(out["classification"], crate::classification::Label::Confidential.name());
    assert_eq!(out["missingFiles"], json!([["budget.xlsx", 1000]]));
    assert!(out["missingAttachments"].as_str().is_some_and(|m| m.contains("budget.xlsx")), "{out}");
    // the composer sees the call's own receipt choice, not only the merged one
    assert_eq!(opened["readReceipt"], false);
}
