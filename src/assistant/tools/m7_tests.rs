use super::{fake, run_tool, Approve, Ctx, Host, Outcome};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::Arc;

fn run(ctx: &Ctx, name: &str, args: Value) -> Result<Outcome, String> {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx)
}

fn context(store: &fake::Store, actions: Actions, host: Arc<dyn Host>) -> Ctx {
    let mut settings = Settings::default();
    settings.actions = actions;
    Ctx::new(&settings, host, Arc::new(fake::mail(store, vec![])), Cancel::new())
}

#[test]
fn delete_cards_show_every_subject_before_any_write() {
    let mut store = fake::store();
    let mut ids = Vec::new();
    for i in 0..12 {
        let id = format!("review{i:02}");
        let subject = format!("Review subject {i:02}");
        let mut message = fake::email(&id, "work", "a@example.test", "b@example.test", &subject,
            "2026-11-30T00:00:00Z", "", &[]);
        if i == 11 { message["keywords"]["$phishing"] = json!(true); }
        store = store.email("a", message);
        ids.push(fake::message(&id));
    }
    let host = Arc::new(fake::TestHost::new(false));
    let ctx = context(&store, Actions::Auto, host.clone());
    for (tool, args) in [
        ("delete_messages", json!({"ids": ids, "permanent": false})),
        ("delete_messages", json!({"ids": ids, "permanent": true})),
        ("delete_folder", json!({"folder": "Clients"})),
    ] {
        let outcome = run(&ctx, tool, args).unwrap();
        assert!(outcome.mail_sources.messages.iter().any(|(id, verdict)| {
            id.id == "review11" && *verdict == Some(true)
        }), "{tool} should observe the flagged message even if the user declines");
    }
    let cards = host.asked();
    assert_eq!(cards.len(), 3);
    for card in &cards {
        let details = card.details.as_deref().unwrap();
        for i in 0..12 { assert!(details.contains(&format!("review{i:02}  Review subject {i:02}"))); }
    }
    assert!(store.calls("Email/set").is_empty());
    assert!(store.calls("Mailbox/set").is_empty());
}

#[test]
fn folders_resolve_and_use_mailbox_patches_and_email_updates() {
    let s = fake::store();
    let h = Arc::new(fake::TestHost::new(true));
    let c = context(&s, Actions::Ask, h.clone());
    assert_eq!(run(&c, "create_folder", json!({"parent": fake::LOGIN, "name": "New"})).unwrap().content, "Created /New.");
    assert!(s.calls("Mailbox/set")[0]["create"]["n"]["parentId"].is_null());
    assert_eq!(run(&c, "rename_folder", json!({"folder": "/New", "name": "Renamed"})).unwrap().content, "Renamed to /Renamed.");
    assert_eq!(run(&c, "move_folder", json!({"folder": "/Renamed", "destination": "/Inbox"})).unwrap().content, "Moved to /Inbox/Renamed.");
    let calls = s.calls("Mailbox/set");
    let id = s.mailboxes("a").into_iter().find(|f| f["name"] == "Renamed").unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(calls[1]["update"][&id], json!({"name": "Renamed"}));
    assert_eq!(calls[2]["update"][&id], json!({"parentId": "inbox"}));
    run(&c, "mark_folder_read", json!({"folder": "Inbox"})).unwrap();
    assert_eq!(s.email_of("a", "M1")["keywords"]["$seen"], true);
    assert_eq!(s.email_of("a", "M2")["keywords"]["$seen"], true);
    assert!(s.email_of("a", "M3")["keywords"]["$seen"].is_null());
    run(&c, "delete_folder", json!({"folder": "/Inbox/Renamed"})).unwrap();
    assert_eq!(s.calls("Mailbox/set")[3]["destroy"], json!([id]));
    assert_eq!(s.calls("Mailbox/set")[3]["onDestroyRemoveEmails"], false);
    assert!(h.asked().iter().all(|c| c.always));
    assert_eq!(h.asked().last().unwrap().confirm_label.as_deref(), Some("Delete folder"));
}

fn drafts() -> fake::Store {
    fake::store()
        .mailbox("a", json!({"id": "drafts", "name": "Drafts", "role": "drafts"}))
        .identity("a", json!({"id": "i2", "name": "Sales", "email": "sales@example.test",
            "bcc": [{"email": "archive@example.test"}]}))
}

fn compose_args() -> Value {
    json!({"to": ["to@example.test"], "cc": ["CC <cc@example.test>"], "bcc": ["blind@example.test"],
        "subject": "Sample", "body": "Hello\nHere is the update.", "from": "i2"})
}

#[test]
fn draft_and_send_use_the_approved_body_recipients_and_identity() {
    let s = drafts();
    let h = Arc::new(fake::TestHost::new(true));
    let c = context(&s, Actions::Ask, h.clone());
    let draft = run(&c, "save_draft", compose_args()).unwrap();
    assert_eq!(draft.content, "Saved to Drafts.");
    assert_eq!(draft.mail_sources.ids.len(), 1);
    assert!(s.calls("EmailSubmission/set").is_empty());
    assert_eq!(run(&c, "send_message", compose_args()).unwrap().content, "Sent.");
    let mail = &s.calls("Email/set")[1]["create"]["d"];
    assert_eq!(mail["from"][0]["email"], "sales@example.test");
    assert_eq!(mail["cc"][0]["email"], "cc@example.test");
    assert_eq!(mail["bcc"][0]["email"], "blind@example.test");
    assert_eq!(mail["keywords"]["$draft"], true);
    let submission = &s.calls("EmailSubmission/set")[0]["create"]["s"];
    // the composer's send pipeline: the send copy is created first, then submitted by its id
    let copy = s.emails("a").into_iter().find(|e| e["subject"] == "Sample" && e["mailboxIds"]["sent"] == true).unwrap();
    assert_eq!(submission["emailId"], copy["id"]);
    assert_eq!(submission["identityId"], "i2");
    assert!(submission["envelope"]["rcptTo"].as_array().unwrap().iter().any(|r| r["email"] == "archive@example.test"));
    let card = &h.asked()[1];
    assert_eq!(card.confirm_label.as_deref(), Some("Send email"));
    assert!(card.always && !card.danger);
    assert_eq!(card.account.as_deref(), Some("sales@example.test"));
    for text in ["Hello", "sales@example.test", "cc@example.test", "blind@example.test", "archive@example.test"] {
        assert!(card.details.as_deref().unwrap().contains(text));
    }
}

#[test]
fn skipping_or_switching_actions_off_never_writes() {
    for mode in [Actions::Ask, Actions::Auto, Actions::Off] {
        let store = drafts();
        let h = Arc::new(fake::TestHost::new(false));
        let c = context(&store, mode, h.clone());
        run(&c, "send_message", compose_args()).unwrap();
        run(&c, "delete_folder", json!({"folder": "Clients"})).unwrap();
        if mode != Actions::Auto {
            run(&c, "save_draft", compose_args()).unwrap();
            run(&c, "create_folder", json!({"parent": "Inbox", "name": "Skipped"})).unwrap();
        }
        assert!(store.calls("Email/set").is_empty());
        assert!(store.calls("EmailSubmission/set").is_empty());
        assert!(store.calls("Mailbox/set").is_empty());
        assert_eq!(h.asked().is_empty(), mode == Actions::Off);
    }
}

#[test]
fn reply_defaults_are_resolved_before_send_approval() {
    let s = drafts();
    let h = Arc::new(fake::TestHost::new(true));
    let c = context(&s, Actions::Auto, h.clone());
    let out = run(&c, "send_message", json!({"replyTo": fake::message("M2"), "body": "Yes."})).unwrap();
    assert_eq!(out.content, "Sent.");
    let cards = h.asked();
    assert!(cards[0].always);
    let body = cards[0].details.as_deref().unwrap();
    assert!(body.contains("bob@example.test") && body.contains("Re: Invoice 42") && body.contains("Yes."));
    assert_eq!(s.calls("Email/set")[0]["create"]["d"]["to"][0]["email"], "bob@example.test");
}


#[test]
fn verified_forward_target_comes_from_the_fetched_original() {
    let store = drafts();
    let host = Arc::new(fake::TestHost::new(true));
    let ctx = context(&store, Actions::Ask, host);
    let out = run(&ctx, "save_draft", json!({
        "forward": fake::message("M1"), "to": ["review@example.test"], "body": "For your review."
    })).unwrap();
    let target = out.draft_target.unwrap();
    assert_eq!(target.message.id, "M1");
    assert_eq!(target.message.account, "a");
    assert_eq!(target.subject, "Lunch on Thursday");
    assert!(target.sender.contains("ann@example.test"));
    assert!(!target.account_name.is_empty());
    assert!(target.forward);
}

#[test]
fn moving_a_folder_asks_in_automatic_and_saving_a_draft_does_not() {
    let store = drafts();
    let host = Arc::new(fake::TestHost::new(true));
    let ctx = context(&store, Actions::Auto, host.clone());
    run(&ctx, "move_folder", json!({"folder":"Clients","destination":"Trash"})).unwrap();
    run(&ctx, "save_draft", compose_args()).unwrap();
    let asked = host.asked();
    assert!(asked[0].always && asked[0].danger);
    assert!(!asked[1].always && !asked[1].danger);
    assert_eq!(store.calls("Mailbox/set").len(), 1);
    assert_eq!(store.calls("Email/set").len(), 1);
    assert!(store.calls("EmailSubmission/set").is_empty());
}

#[test]
fn folder_deletions_show_descendants_and_refuse_if_the_tree_grows() {
    struct AddFolder(fake::Store);
    impl Host for AddFolder {
        fn approve(&self, description: &str, opts: Approve<'_>, _: &Cancel) -> bool {
            assert!(opts.always);
            assert!(description.contains("“Child 0”") && description.contains("and "));
            assert!(description.contains("more") && !description.contains("Late child"));
            let details = opts.details.unwrap();
            for i in 0..10 { assert!(details.contains(&format!("/Inbox/Clients/Child {i}"))); }
            assert!(!details.contains("and 2 more"));
            self.0.clone().mailbox("a", json!({"id":"late","name":"Late child","parentId":"work"}));
            true
        }
    }
    {
        let mut store = fake::store();
        for i in 0..10 {
            store = store.mailbox("a", json!({"id":format!("child{i}"),"name":format!("Child {i}"),"parentId":"work"}));
        }
        let ctx = context(&store, Actions::Auto, Arc::new(AddFolder(store.clone())));
        let result = run(&ctx, "delete_folder", json!({"folder":"Clients"}));
        assert!(result.unwrap_err().contains("changed"));
        assert!(store.calls("Mailbox/set").is_empty());
    }
}

#[test]
fn folder_delete_processes_only_reviewed_messages_and_keeps_new_mail() {
    struct NewMail(fake::Store);
    impl Host for NewMail {
        fn approve(&self, description: &str, opts: Approve<'_>, _: &Cancel) -> bool {
            assert!(description.contains("2 reviewed messages"));
            assert_eq!(opts.details.as_deref(), Some("Reviewed folders\n/Inbox/Clients\n\nUndo restores the original folder memberships and recreates deleted folders as needed.\n\nReviewed messages\noriginal  Reviewed\nshared  Reviewed"));
            let late = fake::email("late", "work", "a@example.test", "b@example.test", "New mail", "2026-11-30T00:00:00Z", "", &[]);
            self.0.clone().email("a", late);
            true
        }
    }
    let store = fake::store();
    let original = fake::email("original", "work", "a@example.test", "b@example.test", "Reviewed", "2026-11-30T00:00:00Z", "", &[]);
    let mut shared = original.clone();
    shared["id"] = json!("shared");
    shared["mailboxIds"]["inbox"] = json!(true);
    let store = store.email("a", original).email("a", shared);
    let ctx = context(&store, Actions::Auto, Arc::new(NewMail(store.clone())));
    assert!(run(&ctx, "delete_folder", json!({"folder":"Clients"})).unwrap_err().contains("still has mail"));
    assert_eq!(store.email_of("a", "original")["mailboxIds"], json!({"trash":true}));
    assert_eq!(store.email_of("a", "shared")["mailboxIds"], json!({"inbox":true}));
    assert_eq!(store.email_of("a", "late")["mailboxIds"], json!({"work":true}));
    assert!(store.mailboxes("a").iter().any(|folder| folder["id"] == "work"));
    assert!(store.calls("Email/set").iter().all(|args| args["destroy"].is_null()));
    assert!(store.calls("Mailbox/set").is_empty());
}

#[test]
fn folder_delete_requires_fresh_approval_if_a_parent_changes() {
    struct Reparent(fake::Store);
    impl Host for Reparent {
        fn approve(&self, _: &str, opts: Approve<'_>, _: &Cancel) -> bool {
            let details = opts.details.unwrap();
            assert!(details.contains("/Projects/Clients/Child"));
            self.0.client("a").call(json!([["Mailbox/set", {"accountId":"a",
                "update":{"work":{"parentId":"other"}}}, "reparent"]])).unwrap();
            true
        }
    }
    // The two ancestors have the same displayed name. Only their IDs differ.
    let store = fake::store()
        .mailbox("a", json!({"id":"original","name":"Projects"}))
        .mailbox("a", json!({"id":"other","name":"Projects"}))
        .mailbox("a", json!({"id":"child","name":"Child","parentId":"work"}))
        .email("a", fake::email("pinned", "work", "a@example.test", "b@example.test", "Pinned", "2026-11-30T00:00:00Z", "", &[]));
    store.client("a").call(json!([["Mailbox/set", {"accountId":"a",
        "update":{"work":{"parentId":"original"}}}, "setup"]])).unwrap();
    let ctx = context(&store, Actions::Auto, Arc::new(Reparent(store.clone())));
    let error = run(&ctx, "delete_folder", json!({"folder":"Clients"})).unwrap_err();
    assert!(error.contains("ask again"), "{error}");
    assert!(store.calls("Email/set").is_empty());
    assert_eq!(store.calls("Mailbox/set").len(), 2);
    assert!(!store.email_of("a", "pinned").is_null());
}

#[test]
fn folder_delete_stops_if_the_path_changes_between_batches() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut store = fake::store().mailbox("a", json!({"id":"projects","name":"Projects"}));
    let batch_size = store.client("a").max_get().min(store.client("a").max_set());
    for n in 0..=batch_size {
        store = store.email("a", fake::email(&format!("reviewed-{n:04}"), "work", "a@example.test",
            "b@example.test", "Reviewed", "2026-11-30T00:00:00Z", "", &[]));
    }
    let observed = store.clone();
    let changed = Arc::new(AtomicBool::new(false));
    let changed_in_hook = changed.clone();
    store.on_request(move |requests| {
        let checking_path = requests.as_array().into_iter().flatten().any(|req| req[0] == "Mailbox/get");
        let wrote_batch = !observed.calls("Email/set").is_empty();
        if checking_path && wrote_batch && !changed_in_hook.swap(true, Ordering::SeqCst) {
            observed.client("a").call(json!([["Mailbox/set", {"accountId":"a",
                "update":{"work":{"parentId":"projects"}}}, "reparent"]])).unwrap();
        }
    });

    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(true)));
    let result = run(&ctx, "delete_folder", json!({"folder":"Clients"}));
    store.on_request(|_| {});
    assert!(changed.load(Ordering::SeqCst));
    let error = result.unwrap_err();
    assert!(error.contains("folder paths changed") && error.contains("ask again"), "{error}");
    let writes = store.calls("Email/set");
    assert_eq!(writes.len(), 1);
    assert!(writes[0]["destroy"].is_null());
    assert_eq!(writes[0]["update"].as_object().unwrap().len(), batch_size);
    assert!(writes[0]["ifInState"].is_string());
    assert_eq!(store.email_of("a", &format!("reviewed-{batch_size:04}"))["mailboxIds"], json!({"work":true}));
    assert!(store.calls("Mailbox/set").iter().all(|args| args["destroy"].is_null()));
}

#[test]
fn moving_the_folder_immediately_before_the_write_never_destroys_mail_and_offers_one_undo() {
    use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};
    use super::mail::MailChange;
    #[derive(Default)]
    struct Review(Mutex<Vec<MailChange>>);
    impl Host for Review {
        fn approve(&self, description: &str, _: Approve<'_>, _: &Cancel) -> bool {
            assert!(description.contains("to Trash"));
            true
        }
        fn mail_changed(&self, change: MailChange) { self.0.lock().unwrap().push(change); }
    }
    let store = fake::store().mailbox("a", json!({"id":"projects","name":"Projects"}))
        .email("a", fake::email("reviewed", "work", "a@example.test", "b@example.test", "Reviewed",
            "2026-11-30T00:00:00Z", "", &[]));
    let host = Arc::new(Review::default());
    let ctx = context(&store, Actions::Auto, host.clone());
    let observed = store.clone();
    let moved = AtomicBool::new(false);
    store.on_request(move |requests| {
        if requests[0][0] == "Email/set" && !moved.swap(true, Ordering::SeqCst) {
            observed.client("a").call(json!([["Mailbox/set", {"accountId":"a",
                "update":{"work":{"parentId":"projects"}}}, "reparent"]])).unwrap();
        }
    });
    let result = run(&ctx, "delete_folder", json!({"folder":"Clients"}));
    store.on_request(|_| {});
    assert!(result.unwrap_err().contains("changed before removal"));
    let mailboxes = || store.email_of("a", "reviewed")["mailboxIds"].clone();
    assert_eq!(mailboxes(), json!({"trash":true}));
    assert!(store.calls("Mailbox/set").iter().all(|args| args["destroy"].is_null()));
    let mut changes = std::mem::take(&mut *host.0.lock().unwrap());
    assert_eq!(changes.len(), 1);
    changes.remove(0).undo(&ctx).unwrap();
    assert_eq!(mailboxes(), json!({"work":true}));

    ctx.folders.clear();
    run(&ctx, "delete_folder", json!({"folder":"Clients"})).unwrap();
    assert!(!store.mailboxes("a").iter().any(|folder| folder["id"] == "work"));
    assert_eq!(mailboxes(), json!({"trash":true}));
    assert!(store.calls("Email/set").iter().all(|args| args["destroy"].is_null()));
    let mut changes = host.0.lock().unwrap();
    assert_eq!(changes.len(), 1);
    changes[0].undo(&ctx).unwrap();
    let restored = store.mailboxes("a").into_iter().find(|folder| folder["name"] == "Clients").unwrap();
    assert_eq!(restored["parentId"], "projects");
    assert_eq!(mailboxes(), json!({(restored["id"].as_str().unwrap()): true}));
}

#[test]
fn reviewed_forward_matches_its_email_set_and_secret_messages_get_only_a_refusal_card() {
    const KEY: &str = "synthetic-forward-credential-Z51";
    let attachment = json!({"partId":"2", "blobId":"private-attachment", "name":"settings.json", "type":"application/json"});
    let store = drafts()
        .email("a", fake::email("quoted", "inbox", "sender@example.test", "me@example.test", "Quoted",
            "2026-11-30T00:00:00Z", &format!("Original message contains {KEY}"), &[]))
        .email("a", fake::email("attached", "inbox", "sender@example.test", "me@example.test", "Attached",
            "2026-11-30T00:00:00Z", "Safe original text", &[attachment]))
        .identity("a", json!({"id":"private-header","email":"sender@example.test",
            "replyTo":[{"email":format!("{KEY}@example.test")}]}))
        .blob("private-attachment", &format!("{{\"credential\":\"{KEY}\"}}"));
    let host = Arc::new(fake::TestHost::new(true));
    let mut ctx = context(&store, Actions::Ask, host.clone());
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, KEY);
    let forward = |id| json!({"forward":fake::message(id),"to":["review@example.test"],"body":"For review"});
    assert_eq!(run(&ctx, "send_message", forward("M1")).unwrap().content, "Sent.");
    let writes = store.calls("Email/set").len();
    let submitted = &store.calls("Email/set")[0]["create"]["d"];
    let actual_body = submitted["bodyValues"]["t"]["value"].as_str().unwrap();
    let cards = host.asked();
    assert_eq!(cards.len(), 1);
    assert!(cards[0].details.as_deref().unwrap().ends_with(&format!("\n\n{actual_body}")));
    assert!(!submitted.to_string().contains(KEY));

    let new_message = |subject, body, from| json!({"to":["review@example.test"], "subject":subject, "body":body, "from":from});
    for tool in ["send_message", "save_draft"] {
        for args in [forward("quoted"), forward("attached"), new_message(KEY,"Safe body",""),
            new_message("Subject",KEY,""), new_message("Subject","Safe body","private-header")] {
            assert_eq!(run(&ctx, tool, args).unwrap_err(), super::writing::OUTGOING_KEY);
        }
    }
    assert_eq!(host.asked().len(), 1, "none of the refusals has a Send or Save control");
    assert_eq!(host.refused.lock().unwrap().as_slice(), [super::writing::OUTGOING_KEY; 10]);
    assert_eq!(store.calls("Email/set").len(), writes);
    assert_eq!(store.calls("EmailSubmission/set").len(), 1);
}

#[test]
fn binary_attachments_are_checked_before_either_send_or_save() {
    use super::writing::{OUTGOING_KEY, UNREADABLE_ATTACHMENT};
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    const KEY: &str = "synthetic-binary-attachment-key-Y67";
    let encoded = STANDARD.encode(format!("AI_KEY={KEY}\r\n"));
    let quoted = KEY.bytes().map(|byte| format!("={byte:02X}")).collect::<Vec<_>>();
    let quoted = quoted.chunks(12).map(|line| line.concat()).collect::<Vec<_>>().join("=\r\n");
    let mut store = drafts();
    let oversized = "!".repeat(super::jmap::BLOB_INSPECT_LIMIT + 1);
    let literal = format!("\0AI_KEY={KEY}\n");
    let disguised_mime = format!("Content-Type: application/octet-stream\r\nContent-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n");
    let examples = [("literal", Some(literal.as_str())), ("base64", Some(encoded.as_str())),
        ("quoted", Some(quoted.as_str())), ("mime", Some(disguised_mime.as_str())),
        ("oversized", Some(oversized.as_str())), ("missing", None), ("safe", Some("\0AI_KEY=disabled\n"))];
    for (id, bytes) in examples {
        let attachment = json!({"partId":"2", "blobId":id, "name":".env", "type":"application/octet-stream"});
        store = store.email("a", fake::email(id, "inbox", "sender@example.test", "me@example.test", "Attached",
            "2026-11-30T00:00:00Z", "Safe original text", &[attachment]));
        if let Some(bytes) = bytes { store = store.blob(id, bytes); }
    }
    let host = Arc::new(fake::TestHost::new(true));
    let mut ctx = context(&store, Actions::Auto, host.clone());
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, KEY);
    let forward = |id| json!({"forward":fake::message(id),"to":["review@example.test"],"body":"For review"});
    for tool in ["send_message", "save_draft"] {
        for (id, _) in &examples[..4] {
            assert_eq!(run(&ctx, tool, forward(id)).unwrap_err(), OUTGOING_KEY, "{tool}: {id}");
        }
        for id in ["oversized", "missing"] {
            assert_eq!(run(&ctx, tool, forward(id)).unwrap_err(), UNREADABLE_ATTACHMENT, "{tool}: {id}");
        }
    }
    assert!(host.asked().is_empty());
    let cards = [OUTGOING_KEY, OUTGOING_KEY, OUTGOING_KEY, OUTGOING_KEY, UNREADABLE_ATTACHMENT, UNREADABLE_ATTACHMENT];
    assert_eq!(host.refused.lock().unwrap().as_slice(), cards.repeat(2));
    assert!(store.calls("Email/set").is_empty());
    assert!(store.calls("EmailSubmission/set").is_empty());
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, "");
    assert_eq!(run(&ctx, "save_draft", forward("oversized")).unwrap_err(), UNREADABLE_ATTACHMENT);
    assert!(store.calls("Email/set").is_empty());
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, KEY);
    run(&ctx, "save_draft", forward("safe")).unwrap();
    run(&ctx, "send_message", forward("safe")).unwrap();
    let creates: Vec<_> = store.calls("Email/set").into_iter().filter(|args| args["create"].is_object()).collect();
    assert_eq!(creates.len(), 2);
    assert!(creates.iter().all(|args| args["create"]["d"]["bodyStructure"].to_string().contains(r#""blobId":"safe""#)));
    assert_eq!(store.calls("EmailSubmission/set").len(), 1);
}

#[test]
fn outgoing_text_attachments_are_checked_in_their_declared_charset() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use super::writing::{OUTGOING_KEY, UNREADABLE_ATTACHMENT};
    const KEY: &str = "synthetic-forward-charset-key-N31";
    let text = format!("credential={KEY} 東京");
    let little_endian = text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    let big_endian = text.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    let mime = format!("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-16BE\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        STANDARD.encode(&big_endian));
    let fixtures = [
        ("unlabelled", "note.txt", "text/plain", "", big_endian.as_slice()),
        ("le", "note.txt", "text/plain", "UTF-16LE", little_endian.as_slice()),
        ("be", "note.txt", "text/plain; charset=\"UTF-16BE\"", "", big_endian.as_slice()),
        ("mime", "attached.eml", "message/rfc822", "", mime.as_bytes()),
        ("broken", "note.txt", "text/plain", "UTF-16LE", &[0xff][..]),
    ];
    let mut store = drafts();
    for (id, name, kind, charset, bytes) in fixtures {
        let attachment = json!({"partId":"2", "blobId":id, "name":name, "type":kind, "charset":charset});
        store = store.email("a", fake::email(id, "inbox", "sender@example.test", "me@example.test", "Attached",
            "2026-11-30T00:00:00Z", "Safe original text", &[attachment])).blob_bytes(id, bytes);
    }
    let host = Arc::new(fake::TestHost::new(true));
    let mut ctx = context(&store, Actions::Auto, host.clone());
    Arc::make_mut(&mut ctx.settings).test_key(crate::assistant::config::Kind::OpenAi, KEY);
    for tool in ["send_message", "save_draft"] {
        for (id, reason) in [("unlabelled", OUTGOING_KEY), ("le", OUTGOING_KEY), ("be", OUTGOING_KEY), ("mime", OUTGOING_KEY), ("broken", UNREADABLE_ATTACHMENT)] {
            let args = json!({"forward":fake::message(id),"to":["review@example.test"],"body":"For review"});
            assert_eq!(run(&ctx, tool, args).unwrap_err(), reason, "{tool}: {id}");
        }
    }
    assert_eq!(host.refused.lock().unwrap().as_slice(), [OUTGOING_KEY, OUTGOING_KEY, OUTGOING_KEY, OUTGOING_KEY, UNREADABLE_ATTACHMENT].repeat(2));
    assert!(host.asked().is_empty());
    assert!(store.calls("Email/set").is_empty());
    assert!(store.calls("EmailSubmission/set").is_empty());
}

#[test]
fn folder_trash_keeps_one_undo_when_a_lost_reply_precedes_the_write() {
    use std::sync::Mutex;
    use super::mail::MailChange;
    #[derive(Default)]
    struct Review(Mutex<Vec<MailChange>>);
    impl Host for Review {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { true }
        fn mail_changed(&self, change: MailChange) { self.0.lock().unwrap().push(change); }
    }
    let store = fake::store()
        .email("a", fake::email("late", "work", "a@example.test", "b@example.test", "Late", "2026-11-30T00:00:00Z", "", &[]))
        .email("a", fake::email("kept", "work", "a@example.test", "b@example.test", "Kept", "2026-11-30T00:00:00Z", "", &[]))
        .deny_write("a", "kept");
    let deferred = Arc::new(Mutex::new(None));
    let lost = deferred.clone();
    store.override_call(move |calls| {
        let mut lost = lost.lock().unwrap();
        if calls[0][0] != "Email/set" || lost.is_some() { return None; }
        *lost = Some(calls.clone());
        Some(Err("Disconnected before the server applied the write".into()))
    });
    let host = Arc::new(Review::default());
    let ctx = context(&store, Actions::Auto, host.clone());
    let error = run(&ctx, "delete_folder", json!({"folder":"Clients"})).unwrap_err();
    assert!(error.contains("The folder was kept"));
    assert!(store.calls("Mailbox/set").is_empty());
    assert_eq!(store.calls("Email/get").len(), 2, "no read to reconcile the uncertain write");
    assert!(store.calls("Email/set").is_empty());
    assert_eq!(store.email_of("a", "late")["mailboxIds"], json!({"work":true}));
    let mut changes = host.0.lock().unwrap();
    assert_eq!(changes.len(), 1);
    let undo = &mut changes[0];
    assert_eq!(undo.summary, "Folder removal for 2 reviewed messages. Some of these may not have moved.");
    assert!(undo.can_undo());

    assert!(undo.undo(&ctx).unwrap_err().contains("Restored 0 of 2"));
    assert!(undo.can_undo() && undo.has_uncertain_undo());
    assert!(undo.summary.contains("Some of these may not have moved."));
    assert!(store.calls("Email/set").is_empty(), "no Undo write while both messages are still in their original folders");

    let delayed_write = deferred.lock().unwrap().clone().unwrap();
    store.client("a").call(delayed_write).unwrap();
    assert_eq!(store.email_of("a", "late")["mailboxIds"], json!({"trash":true}));
    assert_eq!(store.email_of("a", "kept")["mailboxIds"], json!({"work":true}));
    assert!(undo.undo(&ctx).unwrap_err().contains("Restored 1 of 2"));
    assert!(undo.can_undo(), "the entry with no confirmed Undo remains retryable");
    assert_eq!(store.email_of("a", "late")["mailboxIds"], json!({"work":true}));
    assert_eq!(store.email_of("a", "kept")["mailboxIds"], json!({"work":true}));
    assert_eq!(store.calls("Email/set").len(), 2, "Undo only writes for the message that moved");
}

#[test]
fn outgoing_archives_pdf_and_office_files_use_the_unreadable_refusal() {
    use super::writing::UNREADABLE_ATTACHMENT;
    let mut store = drafts();
    let examples: &[(&str, &str, &str, &[u8])] = &[
        ("zip", "notes.bin", "application/octet-stream", b"PK\x03\x04fixture"),
        ("pdf", "notes", "application/pdf", b"%PDF-1.7"),
        ("office", "notes.docx", "application/octet-stream", b"fixture"),
    ];
    for (id, name, mime, bytes) in examples {
        let attachment = json!({"partId":"2", "blobId":id, "name":name, "type":mime});
        store = store.email("a", fake::email(id, "inbox", "sender@example.test", "me@example.test", "Attached",
            "2026-11-30T00:00:00Z", "Safe original text", &[attachment])).blob_bytes(id, bytes);
    }
    let host = Arc::new(fake::TestHost::new(true));
    let ctx = context(&store, Actions::Auto, host.clone());
    for tool in ["send_message", "save_draft"] {
        for (id, _, _, _) in examples {
            let args = json!({"forward":fake::message(id),"to":["review@example.test"],"body":"For review"});
            assert_eq!(run(&ctx, tool, args).unwrap_err(), UNREADABLE_ATTACHMENT);
        }
    }
    assert_eq!(host.refused.lock().unwrap().as_slice(), [UNREADABLE_ATTACHMENT; 6]);
    assert!(host.asked().is_empty());
    assert!(store.calls("Email/set").is_empty());
}

#[test]
fn folder_delete_undo_recreates_shared_nested_memberships_without_adding_trash() {
    use std::sync::Mutex;
    #[derive(Default)]
    struct Review(Mutex<Vec<super::mail::MailChange>>);
    impl Host for Review {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { true }
        fn mail_changed(&self, change: super::mail::MailChange) { self.0.lock().unwrap().push(change); }
    }
    let mut email = fake::email("shared", "nested", "sender@example.test", "me@example.test", "Shared", "2026-11-30T00:00:00Z", "", &[]);
    email["mailboxIds"] = json!({"archive":true,"work":true,"nested":true});
    let store = fake::store().mailbox("a", json!({"id":"nested","name":"Nested","parentId":"work"})).email("a", email);
    let host = Arc::new(Review::default());
    let ctx = context(&store, Actions::Auto, host.clone());
    run(&ctx, "delete_folder", json!({"folder":"Clients"})).unwrap();
    assert_eq!(store.email_of("a", "shared")["mailboxIds"], json!({"archive":true}));
    let mut undo = host.0.lock().unwrap().remove(0);
    undo.undo(&ctx).unwrap();
    let folders = store.mailboxes("a");
    let clients = folders.iter().find(|folder| folder["name"] == "Clients").unwrap();
    let nested = folders.iter().find(|folder| folder["name"] == "Nested").unwrap();
    assert_eq!(clients["parentId"], "inbox");
    assert_eq!(nested["parentId"], clients["id"]);
    assert_eq!(store.email_of("a", "shared")["mailboxIds"],
        json!({"archive":true,(clients["id"].as_str().unwrap()):true,(nested["id"].as_str().unwrap()):true}));
    assert!(store.calls("Email/set").iter().all(|args| args["destroy"].is_null()));
}

#[test]
fn a_new_assistant_draft_reserves_the_sources_of_the_answer_before_creation() {
    use crate::assistant::{draft_origins, tools::mail::MessageId};
    struct ApproveDraft(Vec<MessageId>);
    impl Host for ApproveDraft {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { true }
        fn draft_origins(&self) -> Vec<MessageId> { self.0.clone() }
    }
    let mut message = fake::email("new-draft-answer-origin","inbox","a@example.test","b@example.test",
        "Flagged context","2026-11-30T09:05:00Z","Context",&[]);
    message["keywords"] = json!({"$phishing":true});
    let store = drafts().email("a", message);
    let mail = Arc::new(fake::TestMail::new(vec![super::mail::Login::with_id("round-seven-answer-draft", store.client("a"))], vec![]));
    let settings = Settings { actions:Actions::Ask, ..Default::default() };
    let reading = Ctx::new(&settings, Arc::new(fake::TestHost::new(false)), mail.clone(), Cancel::new());
    let read = run(&reading, "read_message", json!({"id":{
        "id":"new-draft-answer-origin", "login":"round-seven-answer-draft", "account":"a"
    }})).unwrap();
    let sources: Vec<_> = read.mail_sources.messages.into_iter().map(|(source, _)| source).collect();
    assert!(!sources.is_empty());
    let saving = Ctx::new(&settings, Arc::new(ApproveDraft(sources.clone())), mail, Cancel::new());
    let draft = run(&saving, "save_draft", compose_args()).unwrap();
    assert!(!draft.is_error);
    let id = draft.mail_sources.ids.first().unwrap();
    let mapped = draft_origins::cached(id);
    assert!(sources.iter().all(|origin| mapped.contains(origin)));
    assert!(store.email_of("a", &id.id)["keywords"]["$phishing"].is_null());
}
