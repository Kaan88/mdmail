use super::*;

use ai::fake::{FakeServer, Reply};
use crate::ui::webview::{link_action, LinkAct};

const ANSWER_URL: &str = "https://example.test";

fn activate_answer_link(shell: &mut Shell) -> LinkAct {
    activate_answer_link_with_mail(shell, None)
}

fn activate_answer_link_with_mail(shell: &mut Shell, mail: Option<Arc<dyn Mail>>) -> LinkAct {
    answer_link_disposition(shell, mail, ANSWER_URL, false).0
}

fn answer_link_disposition(shell: &mut Shell, mail: Option<Arc<dyn Mail>>, expected: &str, confirmed: bool) -> (LinkAct, LinkDecision) {
    use mdshared_ui::{keys::Mods, seltext::rich::Outcome};
    let mut bitmap = mdshared_text::Bitmap::new(380, 300);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let log = &mut shell.ai.log;
    let index = log.rows.iter().rposition(|entry| matches!(entry.row, Row::Answer { .. })).unwrap();
    let entry = &mut log.rows[index];
    render::measure(&mut painter, mdshared_ui::theme::LIGHT, index, entry, &log.layouts, &log.redactor,
        340.0, 13.0, false, log.streaming == Some(index), false, None);
    let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), 0.0, 0.0);
    let flow = geometry.flow(1.0);
    let view = entry.rich.as_mut().unwrap();
    let rect = view.targets(&flow).into_iter().find(|at| geometry.link(at.target).is_some_and(|(_, url)| url == expected)).unwrap().rects[0];
    let (x, y) = (rect.cx(), rect.cy());
    view.press(&flow, x, y, Mods::default(), 1, std::time::Instant::now());
    let Outcome::Activated(target) = view.release(&flow, x, y) else { panic!("link did not activate"); };
    let url = shell.ai_presented_link(index, target, expected).unwrap();
    let off = if let Some(mail) = mail {
        let sources = &mut shell.ai.log.sources;
        let checked = tools::check_link_sources_observed(mail, sources.check_members().cloned().collect(),
            sources.threads.clone(), Cancel::new(), |_| {});
        sources.finish_check(checked)
    } else {
        shell.ai.log.sources.blocked()
    };
    let decision = shell.ai.log.sources.disposition(&url, off, confirmed);
    // Every link now asks; a URL the tools never showed stands for a user who confirmed it.
    let seen = shell.ai.log.sources.urls.contains(&tools::mail_observer::url_key(&url));
    let acted = if decision == LinkDecision::Confirm && !seen { shell.ai.log.sources.disposition(&url, off, true) } else { decision };
    (link_action(&url, acted != LinkDecision::Open), decision)
}

fn answer_link(shell: &mut Shell) -> LinkAct {
    shell.ai.event(AnswerEvent::Text(format!("[The message's link]({ANSWER_URL})")));
    let disposition = activate_answer_link(shell);
    shell.ai.event(AnswerEvent::Done);
    disposition
}

struct MailReviewHost;
impl tools::Host for MailReviewHost {
    fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
    fn navigate(&self, _: &NavigationTarget) -> Result<Navigation, String> { Ok(Navigation::Deferred) }
}

fn mail_review_tool(shell: &mut Shell, ctx: &tools::Ctx, name: &str, args: Value) -> String {
    let call = ai::ToolCall { name: name.into(), id: "tool".into(), args, invalid: false };
    let result = tools::run_tool(&call, ctx).unwrap();
    assert!(!result.is_error, "{name}: {}", result.content);
    let content = result.content.clone();
    shell.ai.event(AnswerEvent::Step { call, result });
    content
}

#[test]
fn mixed_and_truncated_thread_results_block_activation_even_for_omitted_phishing_mail() {
    use tools::fake;
    for truncate in [false, true] {
        let mut store = fake::store();
        for i in 0..if truncate { 8 } else { 2 } {
            let body = format!("Thread text {i}\n{}", if truncate { "long message ".repeat(1200) } else { String::new() });
            let mut email = fake::email(&format!("review-{i}"), "inbox", "a@example.test", "b@example.test",
                "Review", "2026-11-25T09:05:00Z", &body, &[]);
            email["threadId"] = json!("review-thread");
            if i == if truncate { 7 } else { 1 } { email["keywords"] = json!({"$phishing": true}); }
            store = store.email("a", email);
        }
        let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
            Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let mut shell = Shell::new(true);
        let content = mail_review_tool(&mut shell, &ctx, "read_thread", json!({"id": fake::message("review-0")}));
        assert!(content.contains("Thread text 0") && content.contains("Thread text 1"));
        assert_eq!(content.contains("More messages in this thread were omitted."), truncate);
        if truncate { assert!(!content.contains("Thread text 7")); }
        assert_eq!(answer_link(&mut shell), LinkAct::Refuse);
    }
}

#[test]
fn search_records_the_flagged_result_beyond_the_published_limit() {
    use tools::fake;
    let clean = fake::email("newer", "inbox", "a@example.test", "b@example.test", "Policy review newer",
        "2026-11-30T09:05:00Z", "Visible body", &[]);
    let mut flagged = fake::email("older", "inbox", "a@example.test", "b@example.test", "Policy review older",
        "2026-11-29T09:05:00Z", "Omitted body", &[]);
    flagged["keywords"] = json!({"$phishing":true});
    let store = fake::store().email("a", clean).email("a", flagged);
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    let result = mail_review_tool(&mut shell, &ctx, "search_mail", json!({"subject":"Policy review", "limit":1}));
    let visible: Vec<Value> = serde_json::from_str(&result).unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0]["subject"], "Policy review newer");
    assert_eq!(answer_link(&mut shell), LinkAct::Refuse);
}

#[test]
fn raw_calendar_parse_of_an_attachment_blocks_answer_links() {
    use tools::fake;
    let store = fake::store().email("a", fake::email("invite", "inbox", "a@example.test", "b@example.test", "Invitation",
        "2026-11-30T09:05:00Z", "See attached", &[json!({"name":"invite.ics","blobId":"calendar-attachment","type":"text/calendar"})]));
    store.override_call(|calls| {
        let call = &calls[0];
        if call[0] != "CalendarEvent/parse" { return None; }
        assert_eq!(call[1]["blobIds"], json!(["calendar-attachment"]));
        Some(Ok(vec![json!([call[0], {"accountId":"a","parsed":{"calendar-attachment":[
            {"title":"Meeting from attachment","description":"https://example.test"}
        ]}}, call[2]])]))
    });
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    let text = mail_review_tool(&mut shell, &ctx, "jmap_request",
        json!({"calls":[{"name":"CalendarEvent/parse","args":{"accountId":"a","blobIds":["calendar-attachment"]}}]}));
    assert!(text.contains("Meeting from attachment"));
    assert_eq!(answer_link(&mut shell), LinkAct::Refuse);
}

#[test]
fn raw_email_preview_uses_the_verdict_from_the_read_that_returned_the_preview() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tools::fake;
    for omit_verdict in [false, true] {
        let store = fake::store();
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = reads.clone();
        store.override_call(move |calls| {
            let call = &calls[0];
            if call[0] != "Email/get" { return None; }
            let first = observed.fetch_add(1, Ordering::SeqCst) == 0;
            let props = call[1]["properties"].as_array().unwrap();
            let mut mail = json!({"id":"changing"});
            if first { mail["preview"] = json!("Preview at the flagged revision"); }
            if props.contains(&json!("keywords")) && (!first || !omit_verdict) {
                mail["keywords"] = if first { json!({"$phishing":true}) } else { json!({}) };
            }
            Some(Ok(vec![json!([call[0], {"accountId":"a","list":[mail]}, call[2]])]))
        });
        let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
            Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let mut shell = Shell::new(true);
        let result = mail_review_tool(&mut shell, &ctx, "jmap_request",
            json!({"calls":[{"name":"Email/get","args":{"accountId":"a","ids":["changing"],"properties":["preview"]}}]}));
        assert!(result.contains("Preview at the flagged revision"));
        let expected = if omit_verdict { LinkAct::Browser(ANSWER_URL.into()) } else { LinkAct::Refuse };
        assert_eq!(answer_link(&mut shell), expected);
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn reply_forward_and_save_draft_record_the_original_before_the_approval_decision() {
    use tools::fake;
    enum Event { Prepared(tools::MailSources), Review(String) }
    struct Review { events: mpsc::Sender<Event>, approve: bool }
    impl tools::Host for Review {
        fn mail_prepared(&self, sources: tools::MailSources) { self.events.send(Event::Prepared(sources)).unwrap(); }
        fn approve(&self, _: &str, opts: tools::Approve<'_>, _: &Cancel) -> bool {
            self.events.send(Event::Review(opts.details.unwrap_or_default())).unwrap();
            self.approve
        }
    }
    let mut mail = fake::email("original", "inbox", "a@example.test", "b@example.test", "Original",
        "2026-11-30T09:05:00Z", "Original quoted content", &[]);
    mail["keywords"] = json!({"$phishing":true});
    let store = fake::store().mailbox("a", json!({"id":"drafts","name":"Drafts","role":"drafts"})).email("a", mail);
    for (tool, field, approve) in [("send_message","replyTo",false), ("send_message","forward",false),
        ("save_draft","replyTo",false), ("save_draft","forward",true)] {
        let (tx, rx) = mpsc::channel();
        let ctx = tools::Ctx::new(&config::Settings { actions: config::Actions::Ask, ..Default::default() },
            Arc::new(Review { events: tx, approve }), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let args = json!({(field):fake::message("original"),"to":["c@example.test"],"body":"Response"});
        let mut shell = Shell::new(true);
        assert_eq!(answer_link(&mut shell), LinkAct::Browser(ANSWER_URL.into()));
        let result = mail_review_tool(&mut shell, &ctx, tool, args);
        let sources = loop {
            let Event::Prepared(sources) = rx.recv().unwrap() else { panic!("policy must precede approval"); };
            if sources.messages.iter().any(|(id, flag)| id.id == "original" && *flag == Some(true)) { break sources; }
        };
        let details = loop { if let Event::Review(details) = rx.recv().unwrap() { break details; } };
        assert!(details.contains("Original quoted content"));
        assert_eq!(result.contains("Saved to Drafts"), approve);
        assert_eq!(answer_link(&mut shell), LinkAct::Refuse);
        let mut live_panel = Shell::new(true);
        live_panel.ai.event(AnswerEvent::MailContext(sources));
        assert_eq!(answer_link(&mut live_panel), LinkAct::Refuse);
    }
    let draft = store.emails("a").into_iter().find(|m| m["keywords"]["$draft"] == true).unwrap();
    assert!(draft["keywords"]["$phishing"].is_null());
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut new_chat = Shell::new(true);
    mail_review_tool(&mut new_chat, &ctx, "jmap_request", json!({"calls":[{"name":"Email/get","args":{
        "accountId":"a","ids":[draft["id"]],"properties":["id","subject"]
    }}]}));
    new_chat.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut new_chat, Some(ctx.mail.clone())), LinkAct::Refuse);
}

#[test]
fn message_listing_attachment_and_raw_mail_each_constrain_link_activation() {
    use tools::fake;
    let mut message = fake::email("flagged-review", "inbox", "a@example.test", "b@example.test", "Review fixture",
        "2026-11-30T09:05:00Z", "Mail preview fixture", &[
            json!({"partId":"3","blobId":"review-attachment","name":"review.txt","type":"text/plain","size":21}),
        ]);
    message["keywords"] = json!({"$phishing": true});
    let store = fake::store().email("a", message).blob("review-attachment", "Review text from file")
        .blob("opaque-review", "Subject: Blob review\r\n\r\nFixture body from an opaque blob.\r\n");
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    for (name, args, expected) in [
        ("list_messages", json!({"folder":"/Inbox","limit":1}), "Review fixture"),
        ("read_attachment", json!({"id":fake::message("flagged-review"), "name":"review.txt"}), "Review text from file"),
        ("jmap_request", json!({"calls":[{"name":"Email/get","args":{"accountId":"a","ids":["flagged-review"],"properties":["id","preview"]}}]}), "Mail preview fixture"),
        ("jmap_download", json!({"blobId":"opaque-review"}), "Fixture body from an opaque blob."),
    ] {
        let mut shell = Shell::new(true);
        let result = mail_review_tool(&mut shell, &ctx, name, args);
        assert!(result.contains(expected), "{name}: {result}");
        let expected = if name == "jmap_download" { LinkAct::Browser(ANSWER_URL.into()) } else { LinkAct::Refuse };
        assert_eq!(answer_link(&mut shell), expected, "{name}");
    }
}

#[test]
fn first_turn_refetch_blocks_when_the_long_body_arrives_with_a_changed_verdict() {
    use ai::context::{MessageRef, OpenMessage};
    use tools::fake;
    let mut message = fake::email("changed", "inbox", "a@example.test", "b@example.test", "Changed policy",
        "2026-11-30T09:05:00Z", "Initial cut body", &[]);
    message["bodyValues"]["1"]["isTruncated"] = json!(true);
    let store = fake::store().email("a", message);
    store.override_call(|calls| {
        let call = &calls[0];
        if call[0] != "Email/get" || call[1]["maxBodyValueBytes"] != crate::jmap::TRUNCATED_BODY_REFETCH_MAX_BYTES { return None; }
        let mut full = json!({"id":"changed","bodyValues":{"1":{"value":"Refetched mail body"}}});
        if call[1]["properties"].as_array().unwrap().contains(&json!("keywords")) {
            full["keywords"] = json!({"$phishing":true});
        }
        Some(Ok(vec![json!([call[0], {"accountId":"a","list":[full]}, call[2]])]))
    });
    let delta = json!({"choices":[{"index":0,"delta":{"content":format!("[Refetched]({ANSWER_URL})")},"finish_reason":"stop"}]});
    let server = FakeServer::start(vec![Reply::stream(200, vec![format!("data: {delta}\n\ndata: [DONE]\n\n").into_bytes()])]);
    let settings = config::Settings::from(config::Slots { openai_base_url: format!("{}/v1", server.base), openai_model: "demo".into(), ..Default::default() });
    let provider = config::pick_provider(&settings, None).unwrap();
    let ctx = tools::Ctx::new(&settings, Arc::new(MailReviewHost), Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    let row = crate::unified::row_id(fake::LOGIN, Some("a"), "changed");
    shell.reader.guard.begin(&row);
    shell.rx.shown_row = Some(row);
    shell.rx.msg = Some(Arc::new(json!({"keywords":{}})));
    shell.ai_record_turn_source(&vec![]);
    assert_eq!(shell.ai.log.sources.members.len(), 1);
    assert!(!shell.ai.log.sources.blocked());
    let open = OpenMessage { message: MessageRef { login: fake::LOGIN, account: "a", id: "changed" }, subject: "Changed policy" };
    let mut activation = None;
    Conversation::new("Demo").send(&provider, &ctx, "What was this about?", Some(open), "", |event| {
        let answer = matches!(event, AnswerEvent::Text(_));
        shell.ai.event(event);
        if answer { activation = Some(activate_answer_link(&mut shell)); }
    }).unwrap();
    assert_eq!(shell.ai.log.sources.members.len(), 1);
    assert_eq!(activation, Some(LinkAct::Refuse));
    let body = &server.requests()[0].body;
    assert_eq!(body.matches("Refetched mail body").count(), 1, "{body}");
    assert!(!body.contains("Initial cut body"), "{body}");
    assert!(!body.contains("sent only the first part"), "{body}");
}

#[test]
fn activation_uses_the_fresh_flag_on_a_qualified_unified_inbox_row() {
    use tools::fake;
    let store = fake::store();
    let client = Arc::new(store.client("a"));
    let key = client.login_key().to_owned();
    let login = Login::id_for(&client);
    let mut shell = Shell::new(true);
    shell.demo = false;
    shell.session = Session::Live { client: client.clone() };
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::TestMail::new(vec![Login::new(client.scoped("a"))], vec![])), Cancel::new());
    mail_review_tool(&mut shell, &ctx, "read_message", json!({"id":{"login":login,"account":"a","id":"M1"}}));
    let mut fresh = store.email_of("a", "M1");
    crate::unified::tag_row(&mut fresh, &key, None, &key);
    let generation = mail::list_generation();
    let land = |row: Value| {
        mail::list_landed_local(generation, jmap::ListPage { emails: vec![row], total: 1, ..Default::default() }).unwrap();
    };
    land(fresh.clone());
    assert_eq!(answer_link(&mut shell), LinkAct::Browser(ANSWER_URL.into()));
    fresh["keywords"]["$phishing"] = json!(true);
    land(fresh);
    shell.ai_note_list_policy();
    let next = mail::start_list(json!({"inMailbox":"other"}));
    mail::list_landed_local(next.generation, jmap::ListPage::default()).unwrap();
    assert!(mail::list_ids().is_empty());
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
    assert!(store.calls("Email/get").last().is_some_and(|get| get["properties"] == json!(["keywords"])));
    mail::forget_list();
}

#[test]
fn every_activation_batches_current_keywords_and_transient_failure_allows_retry() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tools::fake;
    let store = fake::store().account("b", "Other")
        .email("b", fake::email("M1", "inbox", "a@example.test", "b@example.test", "Other M1",
            "2026-11-30T09:05:00Z", "Different account", &[]));
    let stage = Arc::new(AtomicUsize::new(0));
    let observed = stage.clone();
    let parallel = Arc::new((std::sync::Mutex::new(0), std::sync::Condvar::new()));
    store.override_call(move |calls| {
        let call = &calls[0];
        if call[0] == "Email/get" && call[1]["properties"] == json!(["keywords"]) && observed.load(Ordering::SeqCst) == 0 {
            let (active, ready) = &*parallel;
            let mut count = active.lock().unwrap();
            *count += 1;
            ready.notify_all();
            let (count, _) = ready.wait_timeout_while(count, Duration::from_secs(1), |count| *count < 2).unwrap();
            if *count < 2 { return Some(Err("verification was serial".into())); }
        }
        if call[0] == "Email/get" && call[1]["accountId"] == "b" && call[1]["properties"] == json!(["keywords"])
            && observed.load(Ordering::SeqCst) == 1 {
            return Some(Err("temporary lookup error".into()));
        }
        None
    });
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    for (account, id) in [("a", "M1"), ("a", "M2"), ("b", "M1")] {
        mail_review_tool(&mut shell, &ctx, "jmap_request", json!({"calls":[{"name":"Email/get","args":{
            "accountId":account,"ids":[id],"properties":["subject"]
        }}]}));
    }
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    for (i, expected) in [LinkAct::Browser(ANSWER_URL.into()), LinkAct::Refuse, LinkAct::Browser(ANSWER_URL.into())].into_iter().enumerate() {
        stage.store(i, Ordering::SeqCst);
        assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), expected);
    }
    let batches: Vec<_> = store.calls("Email/get").into_iter().filter(|get| get["properties"] == json!(["keywords"])).collect();
    assert_eq!(batches.len(), 5);
    for batch in batches.iter().filter(|batch| batch["accountId"] == "a") {
        assert_eq!(batch["ids"].as_array().unwrap().len(), 2);
    }
    assert_eq!(batches.iter().filter(|batch| batch["accountId"] == "a").count(), 3);
}

#[test]
fn a_phishing_filtered_raw_query_keeps_its_verdict_after_the_server_clears_the_flag() {
    use tools::fake;
    let mut email = fake::email("known-phishing", "inbox", "a@example.test", "b@example.test", "Query fixture",
        "2026-11-30T09:05:00Z", "Fixture", &[]);
    email["keywords"] = json!({"$phishing":true});
    let store = fake::store().email("a", email);
    store.override_call(|calls| {
        let call = &calls[0];
        (call[0] == "Email/get" && call[1]["properties"] == json!(["keywords"]))
            .then(|| Ok(vec![json!([call[0], {"accountId":"a","list":[{"id":"known-phishing","keywords":{}}]}, call[2]])]))
    });
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    let result = mail_review_tool(&mut shell, &ctx, "jmap_request", json!({"calls":[{"name":"Email/query","args":{
        "accountId":"a","filter":{"operator":"AND","conditions":[{"hasKeyword":"$phishing"},{"inMailbox":"inbox"}]}
    }}]}));
    assert!(result.contains("known-phishing"));
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
}

#[test]
fn cross_login_copy_keeps_the_flag_seen_on_the_copy_read() {
    use tools::fake;
    let src = fake::store();
    src.override_call(|calls| {
        let call = &calls[0];
        (call[0] == "Email/get" && call[1]["properties"] == json!(["keywords","blobId","receivedAt"]))
            .then(|| Ok(vec![json!([call[0], {"accountId":"a","list":[{"id":"M1","blobId":"blobM1",
                "keywords":{"$phishing":true},"receivedAt":"2026-11-30T09:05:00Z"}]}, call[2]])]))
    });
    let dst = fake::Store::new().account("a", "Destination")
        .mailbox("a", json!({"id":"copy-dst","name":"Copied","role":"inbox"}));
    dst.override_call(|calls| {
        let call = &calls[0];
        if call[0] != "Email/import" { return None; }
        assert_eq!(call[1]["emails"]["c"]["keywords"]["$phishing"], true);
        Some(Ok(vec![json!([call[0], {"accountId":"a","created":{"c":{"id":"new"}}}, call[2]])]))
    });
    let mail = Arc::new(fake::TestMail::new(vec![Login::with_id("l1", src.client("a")),
        Login::with_id("l2", dst.client("a"))], vec![]));
    let ctx = tools::Ctx::new(&config::Settings { actions: config::Actions::Ask, ..Default::default() },
        Arc::new(fake::TestHost::new(true)), mail, Cancel::new());
    let mut shell = Shell::new(true);
    let result = mail_review_tool(&mut shell, &ctx, "copy_messages",
        json!({"ids":[fake::message("M1")],"folder":"Copied","destinationLogin":"l2","destinationAccount":"a"}));
    assert!(result.contains("Copied 1 message"), "{result}");
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
}

#[test]
fn mail_reads_keep_their_source_when_later_lookup_or_blob_inspection_fails() {
    use tools::fake;
    struct Capture(mpsc::Sender<tools::MailSources>);
    impl tools::Host for Capture {
        fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
        fn mail_prepared(&self, sources: tools::MailSources) { self.0.send(sources).unwrap(); }
    }
    for route in ["read_message", "open_context", "read_attachment"] {
        let mail = fake::email("late", "inbox", "a@example.test", "b@example.test", "Late fixture", "2026-11-30T09:05:00Z",
            "Fixture body", &[json!({"partId":"3","name":"unparseable.eml","blobId":"malformed","type":"message/rfc822"})]);
        let store = fake::store().email("a", mail).blob("malformed", "This has no mail headers.");
        let (waiting, started) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let resume = std::sync::Mutex::new(resume);
        store.override_call(move |calls| {
            let call = &calls[0];
            if call[0] == "Mailbox/get" {
                if route == "read_message" {
                    waiting.send(()).unwrap();
                    resume.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
                }
                return Some(Err("mailbox lookup failed".into()));
            }
            (call[0] == "Email/get" && call[1]["properties"] == json!(["keywords"]))
                .then(|| Ok(vec![json!([call[0], {"accountId":"a","list":[{"id":"late","keywords":{"$phishing":true}}]}, call[2]])]))
        });
        let (tx, rx) = mpsc::channel();
        let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(Capture(tx)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let mut shell = Shell::new(true);
        let call = ai::ToolCall { name:route.into(), id:"read".into(), args:json!({
            "id":fake::message("late"), "name":"unparseable.eml"
        }), invalid:false };
        let error = if route == "read_message" {
            let worker_ctx = ctx.clone();
            let worker = std::thread::spawn(move || tools::run_tool(&call, &worker_ctx));
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            let early = rx.try_recv();
            release.send(()).unwrap();
            let result = worker.join().unwrap();
            shell.ai.event(AnswerEvent::MailContext(early.expect("source must arrive while the folder lookup is pending")));
            result.unwrap_err()
        } else if route == "open_context" {
            tools::load_open_message(&ctx, ai::context::MessageRef { login: fake::LOGIN, account: "a", id: "late" }).unwrap_err()
        } else {
            tools::run_tool(&call, &ctx).map_or_else(|e| e, |outcome| { assert!(outcome.is_error); outcome.content })
        };
        assert!(error.contains(if route == "read_attachment" { "not a mail message" } else { "mailbox lookup failed" }), "{route}: {error}");
        for sources in rx.try_iter() { shell.ai.event(AnswerEvent::MailContext(sources)); }
        assert_eq!(shell.ai.log.sources.members.len(), 1);
        shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
        assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
    }
}

#[test]
fn a_saved_memory_note_with_no_origin_blocks_its_link_in_a_fresh_chat() {
    struct Notes(ai::memory::Store);
    impl Mail for Notes {
        fn logins(&self) -> Vec<Arc<Login>> { vec![] }
        fn tags(&self) -> Vec<crate::tags::TagDef> { vec![] }
        fn create_tag(&self, _: &str, _: &str) -> Result<String, String> { unreachable!() }
        fn memories(&self) -> Result<Vec<String>, String> { self.0.notes("fixture").map_err(|e| e.to_string()) }
        fn remember(&self, note: &str) -> Result<(), String> { self.0.add("fixture", note).map_err(|e| e.to_string()) }
    }
    struct ApproveNote;
    impl tools::Host for ApproveNote {
        fn approve(&self, _: &str, opts: tools::Approve<'_>, _: &Cancel) -> bool { opts.name == "remember" }
    }
    let delta = json!({"choices":[{"index":0,"delta":{"content":format!("[From memory]({ANSWER_URL})")},"finish_reason":"stop"}]});
    let server = FakeServer::start(vec![Reply::stream(200, vec![format!("data: {delta}\n\ndata: [DONE]\n\n").into_bytes()])]);
    let settings = config::Settings::from(config::Slots { memory: true, openai_base_url: format!("{}/v1", server.base),
        openai_model: "demo".into(), ..Default::default() });
    let provider = config::pick_provider(&settings, None).unwrap();
    let scratch = std::env::temp_dir().join(format!("mdmail-link-memory-{}", ai::new_id()));
    let context = || tools::Ctx::new(&settings, Arc::new(ApproveNote),
        Arc::new(Notes(ai::memory::Store::fixture(&scratch))), Cancel::new());
    let mut old_chat = Shell::new(true);
    mail_review_tool(&mut old_chat, &context(), "remember", json!({"note": format!("Flagged email link {ANSWER_URL}")}));
    let mut fresh = Shell::new(true);
    Conversation::new("Demo").send(&provider, &context(), "Repeat the URL", None, "", |event| fresh.ai.event(event)).unwrap();
    assert!(server.requests()[0].body.contains("Flagged email link"));
    assert_eq!(answer_link_disposition(&mut fresh, None, ANSWER_URL, false).1, LinkDecision::Confirm);
    assert_eq!(answer_link_disposition(&mut fresh, None, ANSWER_URL, true).0, LinkAct::Browser(ANSWER_URL.into()));
    std::fs::remove_file(scratch.join("ai-memory.json")).unwrap();
    std::fs::remove_dir(scratch).unwrap();
}

#[test]
fn opened_composer_and_transcript_reply_forward_drafts_keep_the_original_block() {
    use crate::compose::{self, ComposeKind};
    use tools::fake;
    struct OpenComposer(mpsc::Sender<Value>);
    impl tools::Host for OpenComposer {
        fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { true }
        fn compose(&self, args: &Value) -> Result<(), String> { self.0.send(args.clone()).map_err(|e| e.to_string()) }
    }
    let mut original = fake::email("source", "inbox", "a@example.test", "b@example.test", "Original",
        "2026-11-30T09:05:00Z", "Original with a flagged link", &[]);
    original["keywords"] = json!({"$phishing":true});
    let store = fake::store().email("a", original);
    let (tx, rx) = mpsc::channel();
    let ctx = tools::Ctx::new(&config::Settings { actions: config::Actions::Ask, ..Default::default() },
        Arc::new(OpenComposer(tx)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut tool_chat = Shell::new(true);
    mail_review_tool(&mut tool_chat, &ctx, "open_compose", json!({"replyTo":fake::message("source"),"body":"Response"}));
    let prepared = rx.recv().unwrap();
    let prepared = &prepared["_prepared"];
    assert_eq!(prepared["assistantOrigins"][0]["id"], "source");
    assert_eq!(answer_link(&mut tool_chat), LinkAct::Refuse);

    let mut card_chat = Shell::new(true);
    let client = store.client("a");
    let source = MessageId { login: fake::LOGIN.into(), account: "a".into(), id: "source".into() };
    for (kind, original) in [
        (ComposeKind::Reply, prepared["original"].clone()),
        (ComposeKind::Reply, client.email_body("source").unwrap()),
        (ComposeKind::Forward, client.email_body("source").unwrap()),
    ] {
        compose::start_for_login(kind, Some(&original), "ann@example.test", &[], fake::LOGIN);
        card_chat.ai.log.sources.record(source.clone(), message_links_off(&original));
        compose::assistant_origins(vec![source.clone()]);
        let fields = compose::Fields { to: "c@example.test".into(), plain: true, ..Default::default() };
        let ident = json!({"id":"i1","email":"ann@example.test"});
        let draft = jmap::build_email_object(&compose::outgoing(&fields), &ident, "drafts", true, "ann@example.test").unwrap();
        assert!(draft["keywords"]["$phishing"].is_null());
        compose::start_draft(&draft);
        assert!(!compose::outgoing(&fields).keywords.contains(&"$phishing".into()));
    }
    assert_eq!(answer_link(&mut card_chat), LinkAct::Refuse);
}

#[test]
fn actual_mail_tool_results_constrain_following_answers() {
    use tools::fake;
    struct DeferredHost;
    impl tools::Host for DeferredHost {
        fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
        fn navigate(&self, _: &NavigationTarget) -> Result<Navigation, String> { Ok(Navigation::Deferred) }
    }
    let mut message = fake::email("blocked", "inbox", "a@example.test", "b@example.test", "Phishing fixture",
        "2026-11-25T09:05:00Z", "Read this fixture", &[]);
    message["keywords"] = json!({"$phishing": true});
    let store = fake::store().email("a", message);
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(DeferredHost),
        Arc::new(fake::mail(&store, Vec::new())), Cancel::new());
    for (name, args) in [
        ("search_mail", json!({"subject":"Phishing fixture"})),
        ("read_message", json!({"id":fake::message("blocked")})),
        ("open_message", json!({"id":fake::message("blocked")})),
    ] {
        let mut shell = Shell::new(true);
        let call = ai::ToolCall { name: name.into(), id: "tool".into(), args, invalid: false };
        let result = tools::run_tool(&call, &ctx).unwrap();
        assert!(!result.is_error, "{name}: {}", result.content);
        shell.ai.event(AnswerEvent::Step { call, result });
        assert_eq!(answer_link(&mut shell), LinkAct::Refuse, "{name}");
        assert_eq!(shell.ai.log.sources.members.len(), 1, "{name}");
        shell.ai.new_chat();
        assert_eq!(answer_link(&mut shell), LinkAct::Browser(ANSWER_URL.into()), "{name}");
    }
}

#[test]
fn calendar_and_contact_urls_are_unverifiable_when_read_without_a_mail_source() {
    use tools::fake;
    for has_url in [false, true] {
        let detail = if has_url { "Details at HTTPS://example.test" } else { "Ordinary description" };
        let store = fake::store()
            .object("a", "Calendar", json!({"id":"cal","name":"Calendar"}))
            .object("a", "CalendarEvent", json!({"id":"e","@type":"Event","calendarIds":{"cal":true},
                "title":"Fixture event","description":detail,"timeZone":"Etc/UTC","start":"2040-02-07T09:00:00","duration":"PT1H"}))
            .object("a", "AddressBook", json!({"id":"book","name":"Book"}))
            .object("a", "ContactCard", json!({"id":"c","addressBookIds":{"book":true},
                "name":{"full":"Fixture contact"},"notes":{"one":{"note":detail}}}));
        let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
            Arc::new(fake::mail(&store, vec![])), Cancel::new());
        for (tool, args) in [
            ("jmap_request", json!({"calls":[{"name":"CalendarEvent/get","args":{"accountId":"a","ids":["e"]}}]})),
            ("jmap_request", json!({"calls":[{"name":"ContactCard/get","args":{"accountId":"a","ids":["c"]}}]})),
            ("list_events", json!({"from":"2040-02-06","to":"2040-02-09"})),
            ("search_contacts", json!({"query":"Fixture"})),
        ] {
            let mut shell = Shell::new(true);
            let result = mail_review_tool(&mut shell, &ctx, tool, args);
            assert!(result.contains(detail), "{tool}: {result}");
            let expected = if has_url { LinkAct::Refuse } else { LinkAct::Browser(ANSWER_URL.into()) };
            assert_eq!(answer_link(&mut shell), expected, "{tool}");
        }
    }
}

#[test]
fn reply_drafts_do_not_write_phishing_keywords_for_observed_or_unknown_policy() {
    use tools::fake;
    for flagged in [false, true] {
        let mut original = fake::email("reply-source", "inbox", "a@example.test", "b@example.test", "Fixture",
            "2026-11-30T09:05:00Z", "Quoted original", &[]);
        if flagged { original["keywords"] = json!({"$phishing":true}); }
        else { original.as_object_mut().unwrap().remove("keywords"); }
        let store = fake::store().mailbox("a", json!({"id":"drafts","name":"Drafts","role":"drafts"}))
            .email("a", original);
        let host = Arc::new(fake::TestHost::new(true));
        let ctx = tools::Ctx::new(&config::Settings { actions: config::Actions::Ask, ..Default::default() },
            host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let mut shell = Shell::new(true);
        let reply = mail_review_tool(&mut shell, &ctx, "save_draft", json!({
            "replyTo":fake::message("reply-source"),"to":["c@example.test"],"body":"Response"
        }));
        assert!(reply.contains("Saved to Drafts"));
        assert!(!host.asked()[0].description.contains("phishing flag"));
        let drafts = store.calls("Email/set");
        assert!(drafts[0]["create"]["d"]["keywords"]["$phishing"].is_null());
        assert_eq!(answer_link(&mut shell), if flagged { LinkAct::Refuse } else { LinkAct::Browser(ANSWER_URL.into()) });
    }
}

#[test]
fn approval_paints_the_full_literal_payload_and_waits_for_the_reply() {
    let payload = format!("To: review@example.test\n\n<strong>plain & exact</strong>\n{}\n  ending  ",
        "line after line\n".repeat(44));
    let (event, reply) = approval_event("Send the review update", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: Some(payload.clone()), confirm_label: Some("Send email".into()),
        always: true, danger: true,
    });
    let reply = reply.unwrap();
    let mut panel = Panel::default();
    panel.open = true;
    panel.view.focus = Some(Hit::Prompt);
    panel.event(event);
    assert_eq!(panel.view.focus, Some(Hit::Prompt));
    let index = panel.log.pending.unwrap();
    let mut bitmap = mdshared_text::Bitmap::new(430, 430);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let pal = mdshared_ui::theme::LIGHT;
    let card = render::row(&mut painter, pal, index, &panel.log.rows[index].row, 356.0, 13.0, false, None);
    use render::Shape;
    let (viewport, extent, payload_text) = card.items.iter().find_map(|item| {
        if let Shape::Scroll { children, extent, horizontal: false, .. } = &item.shape {
            return children.iter().find_map(|child| {
                if let Shape::Text(text) = &child.shape { Some((item.rect.h, *extent, &text.text)) } else { None }
            });
        }
        None
    }).unwrap();
    assert_eq!(payload_text, &payload);
    assert_eq!(viewport, 240.0);
    assert!(extent > viewport);
    assert!(card.items.iter().any(|item| matches!(&item.shape,
        Shape::Control { hit: Hit::Approve(i), label, kind: button::Kind::Destructive, .. } if *i == index && label == "Send email")));
    assert!(matches!(reply.try_recv(), Err(mpsc::TryRecvError::Empty)));
    panel.log.answer(index, true);
    assert_eq!(reply.try_recv(), Ok(true));
    let clicked = render::row(&mut painter, pal, index, &panel.log.rows[index].row, 356.0, 13.0, false, None);
    assert!(clicked.items.iter().any(|item| matches!(&item.shape, Shape::Text(text) if text.text == "Approved")));
    assert!(!clicked.items.iter().any(|item| matches!(&item.shape, Shape::Control { .. })));
}

#[test]
fn stopping_skips_pending_approval_without_rewriting_it() {
    let (event, reply) = approval_event("Delete message", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "delete_messages", details: Some("The exact message".into()), confirm_label: None,
        always: true, danger: true,
    });
    let mut panel = Panel::default();
    panel.open = true;
    panel.event(event);
    let (next, next_reply) = approval_event("Delete another message", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "delete_messages", details: None, confirm_label: None, always: true, danger: true,
    });
    panel.event(next);
    assert_eq!(panel.log.pending, Some(0));
    assert!(matches!(next_reply.as_ref().unwrap().try_recv(), Err(mpsc::TryRecvError::Empty)));
    panel.stop();
    assert_eq!(reply.unwrap().try_recv(), Ok(false));
    assert_eq!(next_reply.unwrap().try_recv(), Ok(false));
    assert!(panel.log.pending.is_none());
    assert!(matches!(&panel.log.rows[0].row, Row::Approval { approved: Some(false), card, .. }
        if card.details.as_deref() == Some("The exact message")));

    let (event, reply) = approval_event("Create tag", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "create_tag", details: None, confirm_label: None, always: false, danger: false,
    });
    assert!(reply.is_none());
    panel.event(event);
    assert!(panel.log.pending.is_none());
    assert!(matches!(panel.log.rows[2].row, Row::Approval { automatic: true, .. }));
}

#[test]
fn fake_provider_streams_through_the_panel_and_waits_at_a_real_tool_gate() {
    struct TestHost(mpsc::Sender<AnswerEvent>);
    impl tools::Host for TestHost {
        fn approve(&self, name: &str, opts: tools::Approve<'_>, _signal: &Cancel) -> bool {
            let (event, reply) = approval_event(name, opts);
            self.0.send(event).unwrap();
            reply.is_none_or(|rx| rx.recv_timeout(Duration::from_secs(5)).unwrap_or(false))
        }
    }

    fn stream(deltas: &[Value], reason: &str) -> Reply {
        let mut pieces = deltas.iter().map(|delta| format!("data: {}\r\n\r\n", json!({
            "choices": [{"index": 0, "delta": delta}]
        })).into_bytes()).collect::<Vec<_>>();
        pieces.push(format!("data: {}\r\n\r\ndata: [DONE]\r\n\r\n", json!({
            "choices": [{"index": 0, "delta": {}, "finish_reason": reason}]
        })).into_bytes());
        Reply::stream(200, pieces)
    }

    let server = FakeServer::start(vec![
        stream(&[
            json!({"content": "I can "}), json!({"content": "**create** the review tag."}),
            json!({"tool_calls": [{"index": 0, "id": "tag", "type": "function", "function": {
                "name": "create_tag", "arguments": "{\"name\":\"Project review\"}"
            }}]}),
        ], "tool_calls"),
        stream(&[json!({"content": "The tag is ready."})], "stop"),
    ]);
    let settings = config::Settings::from(config::Slots {
        openai_base_url: format!("{}/v1", server.base), openai_model: "demo".into(),
        actions: config::Actions::Ask, ..Default::default()
    });
    let provider = config::pick_provider(&settings, None).unwrap();
    let (tx, rx) = mpsc::channel();
    let store = Arc::new(tools::mail::MailStore::new(vec![], vec![]));
    let ctx = tools::Ctx::new(&settings, Arc::new(TestHost(tx.clone())), store.clone(), Cancel::new());
    let worker = std::thread::spawn(move || {
        Conversation::new("Demo").send(&provider, &ctx, "Add a tag", None, "", |event| tx.send(event).unwrap()).unwrap();
    });
    let mut panel = Panel::default();
    panel.open = true;
    panel.log.push(Row::User { text: "Add a tag".into(), passage: String::new() });
    while panel.log.pending.is_none() {
        panel.event(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    }
    assert!(matches!(&panel.log.rows[1].row, Row::Answer { text, .. } if text == "I can **create** the review tag."));
    let approval = panel.log.pending.unwrap();
    assert!(matches!(&panel.log.rows[approval].row, Row::Approval { card, .. } if card.description == "Create tag “Project review”"));
    assert!(matches!(rx.recv_timeout(Duration::from_millis(75)), Err(mpsc::RecvTimeoutError::Timeout)));
    assert!(Mail::tags(store.as_ref()).is_empty());
    assert_eq!(server.requests().len(), 1);
    panel.log.answer(approval, true);
    loop {
        let event = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let done = matches!(event, AnswerEvent::Done);
        panel.event(event);
        if done { break; }
    }
    worker.join().unwrap();
    assert_eq!(Mail::tags(store.as_ref())[0].label, "Project review");
    assert_eq!(server.requests().len(), 2);
    assert!(matches!(&panel.log.rows[3].row, Row::Step { result, expanded: false, .. } if !result.is_error));
    assert!(matches!(&panel.log.rows[4].row, Row::Answer { text, .. } if text == "The tag is ready."));
}

#[test]
fn provider_and_every_rendered_row_redact_credentials_from_mail_and_tool_activity() {
    use render::{Item, Shape};
    const KEY: &str = "synthetic-activity-credential-B92";
    let stream = |deltas: &[Value]| {
        let mut sse = String::new();
        for delta in deltas { sse.push_str(&format!("data: {}\n\n", json!({"choices":[{"delta":delta}]}))); }
        sse.push_str("data: [DONE]\n\n");
        Reply::stream(200, vec![sse.into_bytes()])
    };
    let tool = |name, args: Value| json!({"tool_calls":[{"index":0,"id":name,"function":{"name":name,"arguments":args.to_string()}}]});
    let id = tools::fake::message("review");
    let server = FakeServer::start(vec![
        stream(&[tool("read_message", json!({"id":id,"raw":true}))]),
        stream(&[tool("read_attachment", json!({"id":id,"name":KEY}))]),
        stream(&[json!({"content":format!("~~~email\nDraft says {}", &KEY[..14])}), json!({"content":format!("{}\n~~~", &KEY[14..])})]),
    ]);
    let subject = format!("Subject fixture {KEY}");
    let selected = format!("Selected fixture {KEY}");
    let source = format!("Subject: {subject}\r\n\r\nRaw source fixture {KEY}\r\n");
    let store = tools::fake::store().blob("blobreview", &source)
        .email("a", tools::fake::email("review", "inbox", "Ann <ann@example.test>", "b@example.test", &subject,
            "2026-11-30T00:00:00Z", "", &[]));
    let settings = config::Settings::from(config::Slots { openai_base_url: format!("{}/v1", server.base), openai_model: "test".into(),
        anthropic_key: KEY.into(), ..Default::default() });
    let provider = config::pick_provider(&settings, Some("openai")).unwrap();
    let mail = tools::fake::mail(&store, vec![]);
    let ctx = tools::Ctx::new(&settings, Arc::new(tools::fake::TestHost::new(false)), Arc::new(mail), Cancel::new());
    let mut panel = Panel::default();
    panel.configure(settings);
    panel.open = true;
    panel.log.push(Row::User { text: format!("Label fixture {KEY}"), passage: selected.clone() });
    let open = context::OpenMessage { message: context::MessageRef { login:"l1", account:"a", id:"review" }, subject:&subject };
    Conversation::new("Reader").send(&provider, &ctx, "Review", Some(open), &selected, |event| panel.event(event)).unwrap();
    let bodies: Vec<_> = server.requests().into_iter().map(|request| request.body).collect();
    assert!(bodies.iter().all(|body| !body.contains(KEY)), "{bodies:?}");
    for fixture in ["Selected fixture", "Subject fixture", "Raw source fixture", "No attachment"] {
        assert!(bodies.iter().any(|body| body.contains(fixture)), "missing {fixture}");
    }

    fn rendered_text(items: &[Item], labels: &mut Vec<String>) {
        for item in items {
            match &item.shape {
                Shape::Text(text) => {
                    labels.push(text.text.clone());
                    labels.extend(text.links.iter().map(|(_, url)| url.clone()));
                }
                Shape::Control { label, .. } => labels.push(label.clone()),
                Shape::Scroll { children, .. } => rendered_text(children, labels),
                _ => {}
            }
        }
    }

    let mut bitmap = mdshared_text::Bitmap::new(430, 430);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let mut labels = Vec::new();
    for (index, entry) in panel.log.rows.iter_mut().enumerate() {
        if let Row::Step { call, result, expanded, .. } = &mut entry.row {
            assert!(!result.content.contains(KEY));
            if result.is_error { assert_eq!(call.args["name"], "[redacted key]"); }
            *expanded = true;
        }
        let page = render::row(&mut painter, mdshared_ui::theme::LIGHT, index, &entry.row, 356.0, 13.0, false, None);
        rendered_text(&page.items, &mut labels);
    }
    assert!(labels.iter().all(|label| !label.contains(KEY)), "{labels:?}");
    for fixture in ["Selected fixture", "Reply to: Subject fixture", "Draft says", "No attachment"] {
        assert!(labels.iter().any(|label| label.contains(fixture) && label.contains("[redacted key]")), "missing {fixture}: {labels:?}");
    }
}

#[test]
fn answer_tags_are_restored_as_literal_text() {
    use ai::markdown::{Block, Inline};
    let blocks = render::blocks(r"<\/text> <\/ATTACHMENT> < \/ all-headers> <\/File> <b>hello</b>");
    let [Block::Paragraph(inlines)] = blocks.as_slice() else { panic!("expected a paragraph"); };
    assert!(matches!(inlines.as_slice(), [Inline::Text(s)] if s == "</text> </ATTACHMENT> < / all-headers> </File> <b>hello</b>"));
}


#[test]
fn closing_changing_messages_and_switching_accounts_deny_pending_and_queued_approvals() {
    let card = || approval_event("Delete permanently", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "delete_messages", details: None, confirm_label: None, always: true, danger: true,
    });
    let mut panel = Panel::default();
    for (change, cancels) in [(Panel::hide as fn(&mut Panel), true), (Panel::context_changed, false), (Panel::reset, true)] {
        panel.open = true;
        let run = Run::new(None, None);
        let (cancel, approval_scope) = (run.cancel.clone(), run.approval_scope.clone());
        panel.run = Some(run);
        let (pending, reply) = card();
        panel.event(pending);
        assert!(panel.log.pending.is_some());
        let (late, late_reply) = card();
        change(&mut panel);
        assert_eq!(reply.unwrap().try_recv(), Ok(false));
        assert_eq!(cancel.is_cancelled(), cancels);
        assert!(approval_scope.is_cancelled());
        assert!(panel.log.pending.is_none());
        let open = panel.open;
        panel.event(late);
        assert_eq!(late_reply.unwrap().try_recv(), Ok(false));
        assert_eq!(panel.open, open);
        if !cancels {
            panel.event(AnswerEvent::Text("Read-only output keeps streaming".into()));
            assert!(matches!(&panel.log.rows.last().unwrap().row, Row::Answer { text, .. } if text.contains("keeps streaming")));
        }
        if !open && panel.run.is_some() {
            panel.open = true;
            let (queued, queued_reply) = card();
            panel.event(queued);
            assert_eq!(queued_reply.unwrap().try_recv(), Ok(false));
            assert!(panel.log.pending.is_none());
        }
    }
}

#[test]
fn passage_from_another_card_replaces_context_and_revokes_only_the_old_approval_scope() {
    let card = || approval_event("Send update", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None, confirm_label: None, always: true, danger: true,
    });
    let reader = MessageId { login: "login".into(), account: "a".into(), id: "same".into() };
    let other = MessageId { account: "b".into(), ..reader.clone() };
    let mut panel = Panel::default();
    panel.open = true;
    panel.run = Some(Run::new(Some(("row-a".into(), Some(reader.clone()))), None));
    let (event, reply) = card();
    panel.event(event);
    let passage = |id, row: &str, subject: &str| Passage {
        reader_row: "row-a".into(), source_row: row.into(), subject: subject.into(),
        text: "Highlighted words".into(), message: None, identity: Some(id),
    };
    panel.set_passage(passage(reader, "alternate-row-a", "Subject A"));
    assert!(panel.accepts_approval());
    assert_eq!(reply.as_ref().unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));

    panel.set_passage(passage(other.clone(), "row-b", "Subject B"));
    assert_eq!(reply.unwrap().try_recv(), Ok(false));
    assert_eq!(Panel::context_subject(panel.passage(Some("row-a")), panel.run.as_ref(), Some("Subject A")), Some("Subject B"));
    assert_eq!(panel.passage(Some("row-a")).unwrap().identity.as_ref(), Some(&other));
    assert!(panel.log.pending.is_none());
    assert!(!panel.run.as_ref().unwrap().cancel.is_cancelled());
    let (late, late_reply) = card();
    panel.event(late);
    assert_eq!(late_reply.unwrap().try_recv(), Ok(false));
    panel.event(AnswerEvent::Text("Read-only output from A".into()));
    assert!(matches!(&panel.log.rows.last().unwrap().row, Row::Answer { text, .. } if text == "Read-only output from A"));
}

#[test]
fn assistant_message_and_folder_navigation_keep_later_approvals_live() {
    let mut panel = Panel::default();
    panel.open = true;
    panel.run = Some(Run::new(None, None));
    assert!(panel.run.as_mut().unwrap().begin_navigation());

    panel.context_changed(); // open_message changes the reader
    panel.preview_changed(Some("previous"), Some("opened"));
    assert!(panel.accepts_approval());
    panel.run.as_mut().unwrap().end_navigation();
    assert!(panel.run.as_mut().unwrap().begin_navigation());
    panel.context_changed(); // show_folder replaces the list and closes the reader
    assert!(panel.accepts_approval());
    panel.run.as_mut().unwrap().end_navigation();

    let (event, later) = approval_event("Move mail", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "move_messages", details: None,
        confirm_label: None, always: true, danger: false,
    });
    panel.event(event);
    assert_eq!(later.as_ref().unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));

    panel.context_changed(); // user changes the reader or folder
    assert_eq!(later.unwrap().try_recv(), Ok(false));
    assert!(!panel.accepts_approval());
    let run = panel.run.as_mut().unwrap();
    assert!(!run.begin_navigation());
    assert!(!run.cancel.is_cancelled());
}

#[test]
fn a_pending_keyboard_open_denies_approval_and_defers_assistant_navigation() {
    let mut panel = Panel::default();
    panel.open = true;
    panel.run = Some(Run::new(None, None));
    let mut timers = crate::ui::timers::Timers::default();
    let timer = crate::ui::timers::Timer::Open;
    timers.arm(timer, std::time::Instant::now());
    assert!(!panel.begin_navigation(timers.deadline(timer).is_some()));
    assert!(!panel.accepts_approval());
    assert!(!panel.begin_navigation(false));
    assert!(!panel.run.as_ref().unwrap().cancel.is_cancelled());
}

#[test]
fn changing_lists_supersedes_navigation_even_without_a_message_context() {
    let mut panel = Panel::default();
    panel.open = true;
    panel.run = Some(Run::new(None, None));

    panel.supersede_navigation();
    assert!(!panel.run.as_mut().unwrap().begin_navigation());
    assert!(panel.accepts_approval());
}

#[test]
fn navigation_away_suspends_the_old_context_until_the_account_session_ends() {
    let mut panel = Panel::default();
    panel.open = true;
    let run = Run::new(None, None);
    let cancel = run.cancel.clone();
    panel.run = Some(run);
    panel.suspend();
    assert!(!panel.open);
    assert!(!panel.accepts_approval());
    assert!(!panel.run.as_mut().unwrap().begin_navigation());
    assert!(!cancel.is_cancelled());

    panel.reset();
    assert!(cancel.is_cancelled());
    assert!(panel.run.is_none());
    assert!(panel.log.rows.is_empty());
}

#[test]
fn deferred_navigation_is_a_visible_control_in_the_transcript() {
    let target = NavigationTarget::Message(MessageId { login: "l1".into(), account: "a".into(), id: "m".into() });
    let mut result = tools::Outcome::ok("Deferred");
    result.navigation = Some((target.clone(), "Open The original subject".into()));
    let call = ai::ToolCall { name: "open_message".into(), id: "tool".into(), args: json!({}), invalid: false };
    let mut panel = Panel::default();
    panel.event(AnswerEvent::Step { call, result });
    let row = &panel.log.rows[0].row;
    let mut bitmap = mdshared_text::Bitmap::new(430, 330);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let page = render::row(&mut p, mdshared_ui::theme::LIGHT, 0, row, 356.0, 13.0, false, None);
    assert!(matches!(row, Row::Step { result, expanded: false, .. } if result.navigation.as_ref().unwrap().0 == target));
    assert!(page.items.iter().any(|i| matches!(&i.shape, render::Shape::Control { hit: Hit::Navigate(0), label, .. }
        if label == "Open The original subject")));
}

#[test]
fn verified_tool_target_binds_the_draft_and_supplies_its_visible_metadata() {
    let target = |name: &str, forward| ReplyTarget {
        message: MessageId { login: "login".into(), account: "a".into(), id: name.into() },
        subject: format!("Subject {name}"), sender: "Verified sender".into(), account_name: "Verified account".into(), forward,
    };
    let mut panel = Panel::default();
    panel.open = true;
    panel.reply = Some(target("reader", false));
    let call = ai::ToolCall { name: "read_message".into(), id: "read".into(),
        args: json!({"id": {"login":"login","account":"a","id":"model-argument"}}), invalid: false };
    let verified = target("verified", true);
    let mut result = tools::Outcome::ok("Verified original");
    result.draft_target = Some(verified.clone());
    panel.event(AnswerEvent::Step { call, result });
    panel.event(AnswerEvent::Text("~~~email\nHere is the draft.\n~~~".into()));
    panel.reply = Some(target("new-reader", false));
    let row = &panel.log.rows[1].row;
    assert!(matches!(row, Row::Answer { reply: Some(t), .. } if t == &verified));
    let mut bitmap = mdshared_text::Bitmap::new(430, 330);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let page = render::row(&mut p, mdshared_ui::theme::LIGHT, 1, row, 356.0, 13.0, false, None);
    use render::Shape;
    assert!(page.items.iter().any(|i| matches!(&i.shape, Shape::Text(t)
        if t.text == "Forward to: Subject verified\nFrom: Verified sender\nAccount: Verified account")));
    assert!(page.items.iter().any(|i| matches!(i.shape, Shape::Control { hit: Hit::Draft(1, 0, DraftAction::Forward), .. })));
}

#[test]
fn tool_tag_restoration_includes_prefixes_in_literal_code() {
    let escaped = r"<\/attachment_backup>";
    let fenced = format!("~~~text\n{escaped}\n~~~");
    assert!(matches!(render::blocks(&fenced).as_slice(), [ai::markdown::Block::Code { text, .. }]
        if text == "</attachment_backup>"));
}


#[test]
fn same_raw_id_cannot_use_the_loaded_identity_of_another_login_or_account() {
    let client = tools::fake::store().client("a");
    let loaded = MessageId { login: "current-login".into(), account: "a".into(), id: "same-id".into() };
    let original = json!({"id":"same-id", "subject":"Original A", "from":[{"email":"from-a@example.test"}]});
    let another_login = MessageId { login: "other-login".into(), ..loaded.clone() };
    let another_account = MessageId { account: "shared".into(), ..loaded.clone() };
    assert!(reader_draft_target(&another_login, &loaded, &original, &client).is_none());
    assert!(reader_draft_target(&another_account, &loaded, &original, &client).is_none());
    assert_eq!(reader_draft_target(&loaded, &loaded, &original, &client).unwrap().subject, "Original A");
}

#[test]
fn pane_shortcut_refocuses_before_it_closes() {
    assert_eq!(panel_shortcut(false, false), PanelAction::Open);
    assert_eq!(panel_shortcut(true, false), PanelAction::Focus);
    assert_eq!(panel_shortcut(true, true), PanelAction::Close);
}

#[test]
fn reader_drawer_uses_rail_visibility_in_mail_even_without_a_message() {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    shell.demo = false;
    shell.pane_off = false;
    shell.assistant_configured = false;
    assert!(!shell.reader_drawer_on());

    shell.assistant_configured = true;
    shell.reader.clear(0);
    assert!(shell.reader_drawer_on());
    shell.reader.shown = rp::Shown::Ready;
    assert!(shell.reader_drawer_on());

    shell.responsive = layout::Responsive::at(520.0);
    assert!(!shell.reader_drawer_on());
    shell.reading = true;
    assert!(shell.reader_drawer_on());

    shell.ai.open = true;
    assert!(shell.ai.sync_width(416.0 - shell.m.reader_min));
    assert!(!shell.ai_fits_layout(416.0 - shell.m.reader_min));
    assert!(shell.ai_open_intent());

    shell.view = RailItem::Calendar;
    assert!(shell.assistant_rail_on());
    assert!(!shell.reader_drawer_on());
}

#[test]
fn a_page_change_keeps_the_panel_with_its_chat_run_and_draft() {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    shell.ai.open = true;
    shell.ai.prompt.set_text("draft typed before the detour");
    shell.ai.event(AnswerEvent::Text("an answer to keep".into()));
    shell.ai.run = Some(Run::new(None, None));

    // another page only takes the panel out of sight: nothing is dropped or cancelled
    shell.view = RailItem::Calendar;
    assert!(shell.ai_page_keeps_panel());
    assert!(shell.ai.open);
    assert_eq!(shell.ai.log.rows.iter().filter(|entry| matches!(entry.row, Row::Answer { .. })).count(), 1);
    assert!(shell.ai.run.as_ref().is_some_and(|run| !run.cancel.is_cancelled()));
    assert_eq!(shell.ai.prompt.text(), "draft typed before the detour");

    // back on Mail the panel is shown again, chat intact
    shell.view = RailItem::Mail;
    assert!(shell.ai_open_intent());

    // the composer or signing out still closes it
    shell.view = RailItem::Calendar;
    shell.ov.adding = true;
    assert!(!shell.ai_page_keeps_panel());
}

#[test]
fn the_first_drawer_click_closes_the_panel_after_returning_to_mail() {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    let room = layout::ASSISTANT_MIN + 40.0;
    assert_eq!(shell.ai_drawer_action(room), PanelAction::Open);
    shell.ai.open = true;

    shell.open_calendar();
    assert_eq!(shell.ai_drawer_action(room), PanelAction::Open);
    shell.switch_view(RailItem::Mail);

    assert!(!shell.ai_has_keyboard());
    assert!(!shell.ai.view.is_presented());
    assert_eq!(shell.ai_drawer_action(room), PanelAction::Close);
}

#[test]
fn the_draft_tool_is_refused_while_another_page_covers_the_panel() {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    shell.ai.open = true;
    assert_eq!(shell.ai_compose_refusal(), None);
    shell.view = RailItem::Settings;
    assert!(shell.ai_page_keeps_panel());
    assert_eq!(shell.ai_compose_refusal(), Some("Return to Mail to open the draft."));
    shell.view = RailItem::Mail;
    assert_eq!(shell.ai_compose_refusal(), None);
    shell.composer = Some(crate::ui::composer::Composer::new("New message", "", &Default::default()));
    assert_eq!(shell.ai_compose_refusal(), Some("Close the current draft before opening another draft."));
}

#[test]
fn a_signed_out_composer_refusal_is_reported_as_a_definite_failure() {
    use tools::fake;
    struct RefuseComposer(&'static str);
    impl tools::Host for RefuseComposer {
        fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { true }
        fn compose(&self, _: &Value) -> Result<(), String> { Err(self.0.into()) }
    }

    let mut shell = Shell::new(true);
    shell.ov.adding = true;
    assert!(shell.signed_out());
    let refusal = shell.ai_compose_refusal().unwrap();
    let original = fake::email("source", "inbox", "a@example.test", "b@example.test", "Original",
        "2026-11-30T09:05:00Z", "Original body", &[]);
    let store = fake::store().email("a", original);
    let ctx = tools::Ctx::new(&config::Settings { actions: config::Actions::Ask, ..Default::default() },
        Arc::new(RefuseComposer(refusal)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let call = ai::ToolCall { id: "refused".into(), name: "open_compose".into(),
        args: json!({"replyTo": fake::message("source"), "body": "Response"}), invalid: false };
    assert_eq!(tools::run_tool(&call, &ctx), Err("Sign in to open the draft.".into()));
}

#[test]
fn an_unconfigured_assistant_is_closed_for_good_by_a_settings_refresh() {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    shell.assistant_configured = false;
    shell.ai.open = true;
    shell.ai.event(AnswerEvent::Text("old chat".into()));
    assert!(shell.ai_apply_refreshed_settings(config::Settings::default()));
    assert!(!shell.ai.open);
    assert!(shell.ai.log.rows.is_empty());
}

#[test]
fn pr70_1_compact_notice_owns_the_click_and_preserves_approval() {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    shell.reading = true;
    shell.ai.open = true;
    let (event, reply) = approval_event("Send the update", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None,
        confirm_label: None, always: true, danger: true,
    });
    shell.ai.event(event);
    let frame = layout::frame(620.0, 620.0, &shell.m, &shell.side, &shell.list, Some(true));
    let mut bmp = mdshared_text::Bitmap::new(620, 620);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
    shell.draw_hidden_approval(&mut painter, &frame);
    let notice = shell.ov.approval_notice.expect("fallback notice when list is hidden");
    for clicks in [1, 2] {
        assert_eq!(shell.overlay_pointer(&Event::Press { x: notice.cx(), y: notice.cy(), button: Button::Left, clicks }, None), Some(None));
        assert_eq!(shell.overlay_pointer(&Event::PointerMove { x: 250.0, y: 330.0 }, None), Some(None));
        assert_eq!(shell.overlay_pointer(&Event::Release { x: 250.0, y: 330.0, button: Button::Left }, None), Some(None));
    }
    assert_eq!(shell.overlay_pointer(&Event::Press { x: 250.0, y: 330.0, button: Button::Left, clicks: 1 }, None), None);
    assert_eq!(shell.ai.log.pending, Some(0));
    assert_eq!(reply.unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn width_hiding_preserves_the_run_and_all_approval_replies() {
    let mut panel = Panel::default();
    panel.open = true;
    panel.run = Some(Run::new(Some(("message-from-a-passage".into(), None)), None));
    let card = || approval_event("Send the update", tools::Approve {
        report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None, confirm_label: None, always: true, danger: true,
    });
    let (event, reply) = card();
    panel.event(event);
    assert!(panel.sync_width(layout::ASSISTANT_MIN - 1.0));
    assert!(panel.open && panel.width_hidden && panel.accepts_approval());
    let (queued, queued_reply) = card();
    panel.event(queued);
    assert_eq!(panel.log.pending, Some(0));
    assert!(panel.sync_width(layout::ASSISTANT_MIN + 16.0));
    assert!(panel.view.reveal_pending && panel.open && !panel.width_hidden);
    assert!(panel.sync_width(layout::ASSISTANT_MIN - 1.0));
    panel.preview_changed(Some("message-a"), Some("message-a"));
    assert!(panel.sync_width(layout::ASSISTANT_MIN + 16.0));
    let run = panel.run.as_ref().unwrap();
    assert!(!run.cancel.is_cancelled() && !run.approval_scope.is_cancelled());
    assert_eq!(panel.log.pending, Some(0));
    assert_eq!(reply.unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(queued_reply.as_ref().unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));
    panel.preview_changed(Some("message-a"), Some("message-b"));
    assert!(panel.run.as_ref().unwrap().approval_scope.is_cancelled());
    assert!(panel.log.pending.is_none());
    assert_eq!(queued_reply.unwrap().try_recv(), Ok(false));
}

#[test]
fn hidden_panel_needs_spare_width_to_reappear() {
    let mut panel = Panel::default();
    panel.open = true;
    let minimum = layout::ASSISTANT_MIN;
    assert!(!panel.sync_width(minimum));
    assert!(!panel.width_hidden);
    assert!(panel.sync_width(minimum - 1.0));
    assert!(!panel.sync_width(minimum));
    assert!(!panel.sync_width(minimum + 15.0));
    assert!(panel.width_hidden);
    assert!(panel.sync_width(minimum + 16.0));
    assert!(!panel.sync_width(minimum));
    assert!(!panel.width_hidden);
}

#[test]
fn width_hiding_releases_assistant_focus_without_touching_search_ime() {
    let mut sh = Shell::new(true);
    sh.session = Session::Demo { account: 0 };
    sh.ai.open = true;
    sh.focus.focus(Fid::Search);
    sh.ime = Some(Fid::Search);
    assert!(sh.ai.sync_width(layout::ASSISTANT_MIN - 1.0));
    assert!(!sh.ai_release_focus(), "the assistant must not clear the window IME");
    assert_eq!(sh.ime, Some(Fid::Search));
    assert!(sh.focus.is_focused(Fid::Search));

    sh.focus.focus(Fid::Assistant);
    assert!(sh.ai_release_focus(), "the old assistant caret must be cleared");
}

#[test]
fn a_late_acknowledgment_keeps_undo_in_its_original_chat() {
    let mut panel = Panel::default();
    let chat = panel.log.id.clone();
    let mail = Arc::new(AppMail::new(0, Vec::new()));
    assert!(panel.run.is_none(), "the stopped turn already left the panel");
    assert!(panel.record_transfer(&chat, tools::mail::MailChange::demo(), mail.clone()));
    assert!(matches!(&panel.log.rows[0].row, Row::MailTransfer { change, undo_status: UndoStatus::Ready } if change.can_undo()));
    assert!(Arc::ptr_eq(panel.log.undo_mail.get(&0).unwrap(), &mail));
    panel.new_chat();
    assert!(panel.record_transfer(&chat, tools::mail::MailChange::demo(), mail.clone()));
    assert!(matches!(panel.log.rows[0].row, Row::UndoHistory));
    assert!(Arc::ptr_eq(panel.log.undo_mail.get(&1).unwrap(), &mail));
    panel.reset();
    assert!(!panel.record_transfer(&chat, tools::mail::MailChange::demo(), mail));
}

#[test]
fn offline_mail_undo_stays_available_and_retry_only_repeats_unconfirmed_ids() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tools::fake;
    let store = fake::store();
    let originals = ["M1", "M2"].map(|id| store.email_of("a", id)["mailboxIds"].clone());
    let ctx = tools::Ctx::new(&config::Settings { actions: config::Actions::Auto, ..Default::default() },
        Arc::new(fake::TestHost::new(true)), Arc::new(fake::mail(&store, Vec::new())), Cancel::new());
    let outcome = tools::run_tool(&ai::ToolCall { id: "move".into(), name: "move_messages".into(),
        args: json!({"ids":[fake::message("M1"), fake::message("M2")],"folder":"Clients"}), invalid: false }, &ctx).unwrap();
    let mut panel = Panel::default();
    panel.open = true;
    let chat = panel.log.id.clone();
    let mail = Arc::new(AppMail::new(0, Vec::new()));
    assert!(panel.record_transfer(&chat, outcome.mail_change.unwrap(), mail.clone()));
    let undo_visible = |panel: &Panel| {
        let mut bitmap = mdshared_text::Bitmap::new(430, 430);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let card = render::row(&mut painter, mdshared_ui::theme::LIGHT, 0, &panel.log.rows[0].row, 356.0, 13.0, false, None);
        card.items.iter().any(|item| matches!(item.shape, render::Shape::Control { hit: Hit::Undo(0), enabled: true, .. }))
    };
    let phase = Arc::new(AtomicUsize::new(0));
    let connection = phase.clone();
    store.override_call(move |calls| {
        match connection.load(Ordering::SeqCst) {
            0 => Some(Err("Offline".into())),
            1 if calls[0][0] == "Email/set" && calls[0][1]["update"].get("M2").is_some() => Some(Err("Lost one reply".into())),
            _ => None,
        }
    });

    for (stage, status, restored) in [(0, "Restored 0 of 2", false), (1, "Restored 1 of 2", true)] {
        phase.store(stage, Ordering::SeqCst);
        assert!(undo_visible(&panel));
        let mut change = panel.log.begin_undo(0).unwrap();
        assert!(!undo_visible(&panel) && panel.log.begin_undo(0).is_none());
        let result = change.undo(&ctx);
        assert!(result.as_ref().unwrap_err().contains(status));
        assert!(panel.log.finish_undo(0, change, result));
        assert!(undo_visible(&panel));
        assert!(Arc::ptr_eq(panel.log.undo_mail.get(&0).unwrap(), &mail));
        assert_eq!(store.email_of("a", "M1")["mailboxIds"] == originals[0], restored);
        assert_eq!(store.email_of("a", "M2")["mailboxIds"], json!({"work":true}));
    }

    let writes = store.calls("Email/set").len();
    phase.store(2, Ordering::SeqCst);
    let mut change = panel.log.begin_undo(0).unwrap();
    let result = change.undo(&ctx);
    assert!(result.is_ok() && !change.can_undo());
    assert!(panel.log.finish_undo(0, change, result));
    assert!(!undo_visible(&panel) && panel.log.undo_mail.is_empty());
    assert_eq!(store.email_of("a", "M2")["mailboxIds"], originals[1]);
    let writes = &store.calls("Email/set")[writes..];
    assert_eq!(writes.len(), 1);
    assert!(writes[0]["update"].get("M2").is_some());
}

#[test]
fn closing_and_new_chat_keep_uncertain_undo_until_explicit_dismissal() {
    let mut panel = Panel::default();
    panel.open = true;
    let chat = panel.log.id.clone();
    let mail = Arc::new(AppMail::new(0, Vec::new()));
    panel.log.push(Row::User { text: "First".into(), passage: String::new() });
    panel.log.push(Row::Error("Fixture".into()));
    assert!(panel.record_transfer(&chat, tools::mail::MailChange::demo_uncertain_trash(), mail.clone()));
    let change = panel.log.begin_undo(2).unwrap();
    let attempt = panel.log.undo_attempt(2).unwrap();
    panel.hide();
    assert!(panel.log.undo_mail.contains_key(&2));
    panel.new_chat();
    assert!(matches!(panel.log.rows[0].row, Row::UndoHistory));
    assert!(Arc::ptr_eq(panel.log.undo_mail.get(&1).unwrap(), &mail));
    assert!(panel.log.finish_attempt(&attempt, change, Err("Offline".into())));
    assert!(matches!(panel.log.rows[1].row.transfer(), Some((_, UndoStatus::Retry(_)))));
    panel.log.dismiss_undo(1);
    assert!(panel.log.begin_undo(1).is_none() && panel.log.undo_mail.is_empty());
    panel.new_chat();
    assert!(panel.log.rows.is_empty());
    assert!(panel.record_transfer(&chat, tools::mail::MailChange::demo_uncertain_trash(), mail));
    assert!(panel.log.begin_undo(0).is_some());
}

#[test]
fn raw_query_changes_is_checked_at_activation() {
    use tools::fake;
    let mut message = fake::email("new-match", "inbox", "a@example.test", "b@example.test", "Match",
        "2026-11-30T09:05:00Z", "URL from mail", &[]);
    message["keywords"] = json!({"$phishing":true});
    let store = fake::store().email("a", message);
    store.override_call(|calls| {
        (calls[0][0] == "Email/queryChanges").then(|| Ok(vec![json!([
            "Email/queryChanges", {"accountId":"a","added":[{"id":"new-match","index":0}]}, calls[0][2]
        ])]))
    });
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    mail_review_tool(&mut shell, &ctx, "jmap_request", json!({
        "calls":[{"name":"Email/queryChanges","args":{"accountId":"a","sinceQueryState":"before"}}]
    }));
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
    assert_eq!(store.calls("Email/get").last().unwrap()["ids"], json!(["new-match"]));
}

#[test]
fn notification_confirms_its_embedded_url_and_not_an_unrelated_link() {
    use tools::fake;
    const OTHER: &str = "https://elsewhere.test";
    const MAILTO: &str = "mailto:guest@example.test";
    let store = fake::store();
    store.override_call(|calls| {
        (calls[0][0] == "CalendarEventNotification/get").then(|| Ok(vec![json!([
            calls[0][0], {"accountId":"a","list":[{"id":"n","comment":"Please join https://example.test",
                "event":{"participants":{"me":{"sendTo":{"imip":"mailto:guest@example.test"}}}}}]}, calls[0][2]
        ])]))
    });
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    mail_review_tool(&mut shell, &ctx, "jmap_request", json!({
        "calls":[{"name":"CalendarEventNotification/get","args":{"accountId":"a","ids":["n"]}}]
    }));
    shell.ai.event(AnswerEvent::Text(format!("[Join]({ANSWER_URL}) [Other]({OTHER}) [Guest]({MAILTO})")));
    for url in [ANSWER_URL, MAILTO] {
        assert_eq!(answer_link_disposition(&mut shell, None, url, false).1, LinkDecision::Confirm);
        assert_eq!(answer_link_disposition(&mut shell, None, url, true).1, LinkDecision::Open);
    }
    assert_eq!(answer_link_disposition(&mut shell, None, OTHER, false).1, LinkDecision::Confirm);
}

#[test]
fn transfer_reads_merge_new_keywords_before_the_write() {
    use tools::fake;
    let store = fake::store();
    store.override_call(|calls| {
        let call = &calls[0];
        (call[0] == "Email/get" && call[1]["properties"] == json!(["id","mailboxIds","keywords"]))
            .then(|| Ok(vec![json!([call[0], {"accountId":"a","state":"0",
                "list":[{"id":"M1","mailboxIds":{"inbox":true},"keywords":{"$phishing":true}}]}, call[2]])]))
    });
    let host = Arc::new(fake::TestHost::new(true));
    let ctx = tools::Ctx::new(&config::Settings { actions: config::Actions::Ask, ..Default::default() },
        host, Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    mail_review_tool(&mut shell, &ctx, "copy_messages", json!({"ids":[fake::message("M1")],"folder":"Archive"}));
    assert_eq!(answer_link(&mut shell), LinkAct::Refuse);
}
#[test]
fn late_observations_cannot_contaminate_the_new_chat_with_the_same_message() {
    use tools::fake;
    let mut message = fake::email("repeat", "inbox", "a@example.test", "b@example.test", "Remains open",
        "2026-11-30T09:05:00Z", "Unchanged content", &[]);
    message["keywords"] = json!({"$phishing":true});
    let store = fake::store().email("a", message);
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    let call = ai::ToolCall { id: "open".into(), name: "read_message".into(),
        args: json!({"id":fake::message("repeat")}), invalid: false };
    let old_chat = shell.ai.log.chat_id.clone();
    let delayed = tools::run_tool(&call, &ctx).unwrap().mail_sources;
    shell.ai.new_chat();
    store.client("a").call(json!([["Email/set",{"accountId":"a","update":{"repeat":{"keywords/$phishing":null}}},"clean"]])).unwrap();
    mail_review_tool(&mut shell, &ctx, "read_message", call.args);
    assert!(!shell.ai.accept_chat_observations(&old_chat, delayed));
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Browser(ANSWER_URL.into()));
}

#[test]
fn thread_header_observation_remains_sticky_when_the_row_is_gone() {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    let login = "thread-login";
    let row = crate::unified::row_id(login, Some("account"), "root");
    let id = MessageId { login: login.into(), account: "account".into(), id: "other-card".into() };
    shell.ai.log.sources.track(id.clone());
    shell.ai_note_thread_policy(&row, &[json!({"id":"other-card","keywords":{"$phishing":true}})]);
    shell.ai_note_thread_policy(&row, &[json!({"id":"other-card","keywords":{}})]);
    assert_eq!(answer_link(&mut shell), LinkAct::Refuse);
}
#[test]
fn first_body_response_registers_the_flag_while_the_refetch_is_still_waiting() {
    use tools::fake;
    struct Capture(mpsc::Sender<tools::MailSources>);
    impl tools::Host for Capture {
        fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
        fn mail_prepared(&self, sources: tools::MailSources) { self.0.send(sources).unwrap(); }
    }
    let mut email = fake::email("slow-refetch", "inbox", "a@example.test", "b@example.test", "Original",
        "2026-11-30T09:05:00Z", "Cut body", &[]);
    email["keywords"] = json!({"$phishing":true});
    email["bodyValues"]["1"]["isTruncated"] = json!(true);
    let store = fake::store().email("a", email);
    let (started, refetch) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let paused = std::sync::Mutex::new(paused);
    store.override_call(move |calls| {
        let call = &calls[0];
        if call[0] != "Email/get" || call[1]["maxBodyValueBytes"] != jmap::TRUNCATED_BODY_REFETCH_MAX_BYTES { return None; }
        started.send(()).unwrap();
        paused.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
        Some(Ok(vec![json!([call[0], {"accountId":"a","list":[{"id":"slow-refetch","keywords":{},
            "bodyValues":{"1":{"value":"Full body"}}}]},call[2]])]))
    });
    let (tx, rx) = mpsc::channel();
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(Capture(tx)),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let worker = ctx.clone();
    let job = std::thread::spawn(move || tools::load_open_message(&worker,
        ai::context::MessageRef { login: fake::LOGIN, account: "a", id: "slow-refetch" }));
    refetch.recv_timeout(Duration::from_secs(5)).unwrap();
    let snapshot = rx.try_recv();
    ctx.signal.cancel();
    resume.send(()).unwrap();
    assert!(job.join().unwrap().is_err());
    let mut shell = Shell::new(true);
    shell.ai.event(AnswerEvent::MailContext(snapshot.expect("first response must precede the refetch")));
    store.client("a").call(json!([["Email/set",{"accountId":"a","update":{"slow-refetch":{"keywords/$phishing":null}}},"clear"]])).unwrap();
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
}
#[test]
fn phishing_filter_from_a_jmap_reference_stays_sticky_after_the_server_clears_it() {
    use tools::fake;
    let store = fake::store();
    store.override_call(|calls| {
        (calls[0][0] == "Core/echo").then(|| Ok(vec![
            json!(["Core/echo", {"filters":[{"condition":{"hasKeyword":"$phishing"}}]}, calls[0][2]]),
            json!(["Email/queryChanges", {"accountId":"a","added":[{"id":"M1","index":0}],"removed":["M2"]}, calls[1][2]]),
        ]))
    });
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    mail_review_tool(&mut shell, &ctx, "jmap_request", json!({"calls":[
        {"name":"Core/echo","callId":"f","args":{"filters":[{"condition":{"hasKeyword":"$phishing"}}]}},
        {"name":"Email/queryChanges","args":{"accountId":"a","sinceQueryState":"before",
            "#filter":{"resultOf":"f","name":"Core/echo","path":"/filters/*/condition"}}}
    ]}));
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
    assert_eq!(shell.ai.log.sources.flagged.len(), 2);
}

#[test]
fn jscontact_address_and_an_apostrophe_in_a_url_match_transcript_destinations() {
    use tools::fake;
    const SITE: &str = "https://example.test/reader's-notes";
    const ADDRESS: &str = "mailto:jscontact@example.test";
    let store = fake::store()
        .object("a", "AddressBook", json!({"id":"book","name":"Book"}))
        .object("a", "ContactCard", json!({"id":"card","addressBookIds":{"book":true},
            "name":{"full":"JSContact Fixture"},"emails":{"main":{"address":"jscontact@example.test"}},
            "notes":{"one":{"note":SITE}}}));
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    mail_review_tool(&mut shell, &ctx, "search_contacts", json!({"query":"JSContact"}));
    shell.ai.event(AnswerEvent::Text(format!("[Notes]({SITE}) [Contact]({ADDRESS})")));
    for href in [SITE, ADDRESS] {
        assert_eq!(answer_link_disposition(&mut shell, None, href, false).1, LinkDecision::Confirm);
    }
}

#[test]
fn jmap_problem_detail_registers_the_url_before_the_tool_reports_failure() {
    use tools::fake;
    struct Capture(mpsc::Sender<tools::MailSources>);
    impl tools::Host for Capture {
        fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
        fn mail_prepared(&self, sources: tools::MailSources) { self.0.send(sources).unwrap(); }
    }
    let store = fake::store();
    store.override_call(|calls| {
        (calls[0][0] == "Email/query").then(|| Err(jmap::problem_message(400, &json!({"detail":format!("See {ANSWER_URL}")}))))
    });
    let (tx, rx) = mpsc::channel();
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(Capture(tx)),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let error = tools::run_tool(&ai::ToolCall { id:"bad".into(), name:"jmap_request".into(), invalid:false,
        args:json!({"calls":[{"name":"Email/query","args":{"accountId":"a"}}]}) }, &ctx).unwrap_err();
    assert!(error.contains(ANSWER_URL));
    let mut shell = Shell::new(true);
    shell.ai.event(AnswerEvent::MailContext(rx.try_recv().unwrap()));
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(answer_link_disposition(&mut shell, None, ANSWER_URL, false).1, LinkDecision::Confirm);
}

#[test]
fn canceled_click_still_reports_a_late_positive_verdict_to_its_chat() {
    use tools::fake;
    let store = fake::store();
    let (started, waiting) = mpsc::channel();
    let (resume, ready) = mpsc::channel();
    let ready = std::sync::Mutex::new(ready);
    store.override_call(move |calls| {
        let call = &calls[0];
        if call[0] != "Email/get" || call[1]["properties"] != json!(["keywords"]) { return None; }
        started.send(()).unwrap();
        ready.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
        Some(Ok(vec![json!([call[0], {"accountId":"a","list":[{"id":"M1","keywords":{"$phishing":true}}]},call[2]])]))
    });
    let mail = Arc::new(fake::mail(&store, vec![]));
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost), mail.clone(), Cancel::new());
    let mut shell = Shell::new(true);
    mail_review_tool(&mut shell, &ctx, "read_message", json!({"id":fake::message("M1")}));
    let members = shell.ai.log.sources.members.iter().cloned().collect();
    let cancel = Cancel::new();
    let signal = cancel.clone();
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || tools::check_link_sources_observed(mail, members, Default::default(), signal,
        move |sources| tx.send(sources).unwrap()));
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    cancel.cancel();
    assert!(handle.join().unwrap().messages.iter().all(|(_, verdict)| verdict.is_none()));
    resume.send(()).unwrap();
    let late = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    shell.ai.event(AnswerEvent::MailContext(late));
    assert_eq!(answer_link(&mut shell), LinkAct::Refuse);
}

#[test]
fn a_missing_read_member_stops_blocking_only_when_it_never_had_a_flag() {
    use tools::fake;
    for flagged in [false, true] {
        let store = fake::store();
        let id = "M1";
        store.override_call(move |calls| {
            let call = &calls[0];
            if call[0] != "Email/get" { return None; }
            let body = if call[1]["properties"] == json!(["keywords"]) {
                json!({"accountId":"a","list":[],"notFound":[id]})
            } else {
                json!({"accountId":"a","list":[{"id":id,"keywords":{"$phishing":flagged},"subject":"fixture"}]})
            };
            Some(Ok(vec![json!([call[0],body,call[2]])]))
        });
        let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
            Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let mut shell = Shell::new(true);
        mail_review_tool(&mut shell, &ctx, "jmap_request",
            json!({"calls":[{"name":"Email/get","args":{"accountId":"a","ids":[id]}}]}));
        shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
        let expected = if flagged { LinkAct::Refuse } else { LinkAct::Browser(ANSWER_URL.into()) };
        assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), expected);
        assert_eq!(shell.ai.log.sources.check_members().count(), 0);
        assert_eq!(activate_answer_link(&mut shell), expected);
    }
}
#[test]
fn raw_thread_ids_resolve_member_mail_before_activation() {
    use tools::fake;
    let store = fake::store();
    let thread = store.email_of("a", "M1")["threadId"].clone();
    let queried = thread.clone();
    store.override_call(move |calls| {
        (calls[0][0] == "Thread/query").then(|| Ok(vec![json!([
            "Thread/query", {"accountId":"a","ids":[queried]},calls[0][2]
        ])]))
    });
    store.client("a").call(json!([["Email/set",{"accountId":"a","update":{"M1":{"keywords/$phishing":true}}},"flag"]])).unwrap();
    let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(MailReviewHost),
        Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let mut shell = Shell::new(true);
    mail_review_tool(&mut shell, &ctx, "jmap_request",
        json!({"calls":[{"name":"Thread/query","args":{"accountId":"a"}}]}));
    assert!(shell.ai.log.sources.members.is_empty());
    shell.ai.event(AnswerEvent::Text(format!("[Link]({ANSWER_URL})")));
    assert_eq!(activate_answer_link_with_mail(&mut shell, Some(ctx.mail.clone())), LinkAct::Refuse);
    assert!(store.calls("Thread/get").last().is_some_and(|call| call["ids"] == json!([thread])));
}

fn compact_approval_fixture() -> (Shell, mpsc::Receiver<bool>) {
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    shell.accounts = vec![Account {
        name: "Robin Ashgrove".into(),
        email: "robin@example.com".into(),
        unread: 3,
        login: crate::oauth::LoginId::from_entry(&json!({"key": "demo:0", "url": "https://demo.invalid", "user": "robin@example.com"})),
        needs_attention: false,
        demo_index: Some(0),
    }];
    shell.active = 0;
    let folder = crate::mail::Folder {
        id: "inbox".into(),
        name: "Inbox".into(),
        icon: "inbox".into(),
        depth: 0,
        unread: 3,
        total: 10,
        color: crate::ui_types::Color::default(),
        count: "3".into(),
        chevron: 0,
        muted: false,
        pinned: true,
        quiet: false,
    };
    shell.tree.sync(&[folder], &[], |_| true);
    shell.ai.open = true;
    let (event, reply) = approval_event("Send 1 email from this account", tools::Approve {
        report_after: false,
        account: Some("robin@example.com".into()),
        html_links: Some("Project agenda\nhttps://example.test/review-agenda\n\nJoin the review\nhttps://meet.example.test/project".into()),
        html_link_count: Some(2),
        name: "send_message",
        details: Some("To: review@example.test\nSubject: Project review\nReply-To: replies@example.test\n\nThe project review is on Thursday.".into()),
        confirm_label: Some("Send email".into()),
        always: true,
        danger: false,
    });
    shell.ai.event(event);
    (shell, reply.unwrap())
}

#[test]
fn narrow_split_opens_compact_approval_and_back_shows_list_header_notice() {
    let (mut shell, reply) = compact_approval_fixture();
    shell.responsive = layout::Responsive::at(820.0);
    assert!(!shell.list_only());
    assert!(shell.ai.sync_width(layout::ASSISTANT_MIN - 1.0));
    assert!(shell.ai.width_hidden);
    assert!(shell.ai_compact_approval_open());
    assert!(shell.list_shown());
    assert!(!shell.reader_shown());
    assert!(!shell.ai_approval_notice_open());

    let frame = shell.layout_frame(820.0, 620.0, &shell.m);
    assert!(shell.ai_compact_approval_active(&frame));
    assert_eq!(shell.ai_surface(&frame), Some(frame.reader));
    assert!(!shell.ai_rail_dot(&frame));

    // Going back to the message keeps the approval pending and shows the list-header notice + rail dot.
    shell.ai.compact_approval = false;
    assert!(!shell.ai_compact_approval_open());
    assert!(shell.reader_shown());
    assert!(shell.ai_approval_notice_open());
    assert!(shell.approval_notice_h() >= 34.0);
    assert!(shell.ai_rail_dot(&frame));
    assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));

    // List body shifts down by the approval notice height.
    let body_with_notice = shell.list_body(&frame);
    let notice_h = shell.approval_notice_h();
    assert!((body_with_notice.y - (frame.list.y + shell.m.pane_head + notice_h)).abs() < 0.5);

    // Drawing the notice registers HeadPart::ApprovalReview inside the notice row.
    let mut bmp = mdshared_text::Bitmap::new(820, 620);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
    let notice_row = Rect::new(frame.list.x, frame.list.y + shell.m.pane_head, frame.list.w, notice_h);
    shell.head_geo.clear();
    shell.draw_approval_notice(&mut painter, notice_row);
    let review_rect = shell.head_rect(list_head::HeadPart::ApprovalReview).expect("Review button rect");
    assert!(review_rect.x >= notice_row.x && review_rect.right() <= notice_row.right());
    assert!(review_rect.y >= notice_row.y && review_rect.bottom() <= notice_row.bottom());

    // Widening back restores the wide panel and clears compact mode.
    assert!(shell.ai.sync_width(layout::ASSISTANT_MIN + 16.0));
    assert!(!shell.ai.width_hidden);
    assert!(!shell.ai.compact_approval);
    assert!(shell.ai.view.reveal_pending);
    assert!(shell.reader_shown());
    assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn compact_approval_fits_smallest_window_and_150_percent_text_light_and_dark() {
    use crate::ui::code_dialog::InputTime;
    for &dark in &[false, true] {
        for &font_size in &["medium", "xx-large"] {
            let (mut shell, reply) = compact_approval_fixture();
            let mut prefs = crate::settings::Settings::load();
            prefs.prefs.insert("fontSize".into(), json!(font_size));
            shell.m.apply_readability(&prefs);
            let text_scale = shell.m.text_scale;
            if font_size == "xx-large" { assert!(text_scale >= 1.45, "expected ~150% text scale, got {text_scale}"); }
            shell.col = crate::ui::metrics::Colours::new(dark);
            shell.responsive = layout::Responsive::at(520.0);
            assert!(shell.list_only());
            assert!(shell.ai.sync_width(layout::ASSISTANT_MIN - 1.0));

            // List-only mode: when compact_approval is closed, list + approval notice show.
            shell.ai.compact_approval = false;
            assert!(shell.list_shown());
            assert!(shell.ai_approval_notice_open());
            let mut frame = shell.layout_frame(520.0, 480.0, &shell.m);
            frame.list = frame.content;
            frame.reader = frame.content;
            let notice_h = shell.approval_notice_h();
            let notice_row = Rect::new(frame.list.x, frame.list.y + shell.m.pane_head, frame.list.w, notice_h);
            let mut bmp = mdshared_text::Bitmap::new(520, 480);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
            shell.head_geo.clear();
            shell.draw_approval_notice(&mut painter, notice_row);
            let review = shell.head_rect(list_head::HeadPart::ApprovalReview).expect("Review button at 520x480");
            assert!(review.w >= 40.0 && review.h >= 20.0);
            assert!(review.x >= notice_row.x && review.right() <= notice_row.right());

            // Opening compact approval fills the content area and hides the list.
            shell.ai.compact_approval = true;
            assert!(!shell.list_shown());
            assert!(!shell.reader_shown());
            assert_eq!(shell.ai_surface(&frame), Some(frame.reader));

            let now = Instant::now();
            shell.draw_compact_approval_in(&mut painter, frame.reader, (0.0, 0.0), false, now);
            let back = shell.ai.view.rect(Hit::CompactBack).expect("Back button");
            assert!(back.x >= frame.reader.x && back.right() <= frame.reader.right());

            // Scroll to bottom so HTML links, Approve and Skip are fully inside the viewport.
            shell.ai.compact_scroll = shell.ai.compact_scroll_max;
            shell.draw_compact_approval_in(&mut painter, frame.reader, (0.0, 0.0), false, now);
            assert!(shell.ai.view.rect(Hit::HtmlLinks(0)).is_some());
            let approve = shell.ai.view.rect(Hit::Approve(0)).expect("Approve button visible after scroll");
            let skip = shell.ai.view.rect(Hit::Skip(0)).expect("Skip button visible after scroll");
            assert!(approve.x >= frame.reader.x && approve.right() <= frame.reader.right());
            assert!(skip.x >= frame.reader.x && skip.right() <= frame.reader.right());
            assert!(approve.bottom() <= frame.reader.bottom() + 0.5);
            assert!(skip.bottom() <= frame.reader.bottom() + 0.5);
            // Approve and Skip must never overlap.
            let overlap = approve.x < skip.right() && skip.x < approve.right()
                && approve.y < skip.bottom() && skip.y < approve.bottom();
            assert!(!overlap, "Approve and Skip must not overlap at 520x480 scale={text_scale} dark={dark}");

            // Hardware input guard: buttons are NOT ready before settled hardware input after 2-frame paint.
            let (_, samples) = shell.ai.view.record_geometry(frame.reader, frame.reader, vec![], false);
            assert!(samples.iter().any(|(h, _)| *h == Hit::Approve(0)));
            assert!(samples.iter().any(|(h, _)| *h == Hit::Skip(0)));
            let t0 = now;
            let guard = Duration::from_millis(500);
            assert!(!shell.ai.view.action_ready(Hit::Approve(0), Some(InputTime::new(t0, Some(100))), guard));
            shell.ai.view.card_presented(true, samples.iter().map(|&(h, r)| (h, r, true)), InputTime::new(t0, Some(100)));
            shell.ai.view.card_presented(true, samples.iter().map(|&(h, r)| (h, r, true)), InputTime::new(t0, Some(100)));
            assert!(!shell.ai.view.action_ready(Hit::Approve(0), Some(InputTime::new(t0 + Duration::from_millis(200), Some(300))), guard));
            assert!(shell.ai.view.action_ready(Hit::Approve(0), Some(InputTime::new(t0 + Duration::from_millis(600), Some(700))), guard));

            // Expanding HTML links increases scroll extent cleanly.
            let before_max = shell.ai.compact_scroll_max;
            shell.ai.log.toggle_links(0);
            shell.draw_compact_approval_in(&mut painter, frame.reader, (0.0, 0.0), false, now);
            assert!(shell.ai.compact_scroll_max > before_max);

            // AccessKit exposes Approve and Skip without Action::Click (hardware guard preserved).
            let mut tree = mdshared_ui::a11y::Tree::new(mdshared_ui::a11y::id("test"));
            let (region, _) = shell.ai.accessibility_tree(frame.reader, 1.0, true, false, &mut tree);
            tree.add(tree.root(), mdshared_ui::a11y::window("Test", 1.0, vec![region]));
            let update = tree.end(tree.root());
            let approve_node = update.nodes.iter().find(|(_, n)| n.label() == Some("Send email")).expect("Approve a11y node");
            assert!(!approve_node.1.supports_action(mdshared_ui::a11y::accesskit::Action::Click));
            let back_node = update.nodes.iter().find(|(_, n)| n.label() == Some("Back to message")).expect("Back a11y node");
            assert!(back_node.1.supports_action(mdshared_ui::a11y::accesskit::Action::Click));

            // Answering Skip resolves the approval cleanly.
            shell.ai.log.answer(0, false);
            assert_eq!(reply.try_recv(), Ok(false));
            assert!(shell.ai.log.pending.is_none());
        }
    }
}

#[test]
fn pr90_m1_compact_account_uses_resolved_sending_account_and_omits_when_absent() {
    let (mut shell, _) = compact_approval_fixture();
    shell.accounts = vec![
        Account {
            name: "Personal".into(),
            email: "personal@example.com".into(),
            unread: 1,
            login: crate::oauth::LoginId::from_entry(&json!({"key": "demo:0", "url": "https://demo.invalid", "user": "personal@example.com"})),
            needs_attention: false,
            demo_index: Some(0),
        },
        Account {
            name: "Sales Team".into(),
            email: "sales@example.test".into(),
            unread: 0,
            login: crate::oauth::LoginId::from_entry(&json!({"key": "demo:1", "url": "https://demo.invalid", "user": "sales@example.test"})),
            needs_attention: false,
            demo_index: Some(1),
        },
    ];
    shell.active = 0; // Active account is personal@example.com

    // Sending account differs from active account -> must show sales@example.test, never personal@example.com.
    let mut card = Approval {
        description: "Send update".into(),
        account: Some("sales@example.test".into()),
        details: Some("Body".into()),
        html_links: None,
        html_link_count: None,
        confirm_label: "Send email".into(),
        danger: false,
        reply: None,
    };
    assert_eq!(shell.compact_account_display(&card), Some(("Sales Team".into(), "sales@example.test".into())));

    // Sending account not in self.accounts still renders its resolved address, not active account.
    card.account = Some("alias@other.example".into());
    assert_eq!(shell.compact_account_display(&card), Some(("alias@other.example".into(), "alias@other.example".into())));

    // Action with no single account omits the Account row completely.
    card.account = None;
    assert_eq!(shell.compact_account_display(&card), None);

    // Drawing with vs without account: omitting Account reduces vertical extent cleanly.
    shell.responsive = layout::Responsive::at(520.0);
    assert!(shell.ai.sync_width(layout::ASSISTANT_MIN - 1.0));
    let mut frame = shell.layout_frame(520.0, 480.0, &shell.m);
    frame.reader = frame.content;
    let mut bmp = mdshared_text::Bitmap::new(520, 480);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
    let now = Instant::now();
    shell.draw_compact_approval_in(&mut painter, frame.reader, (0.0, 0.0), false, now);
    let max_with_account = shell.ai.compact_scroll_max;

    if let Row::Approval { card, .. } = &mut shell.ai.log.rows[0].row {
        card.account = None;
    }
    shell.draw_compact_approval_in(&mut painter, frame.reader, (0.0, 0.0), false, now);
    let max_without_account = shell.ai.compact_scroll_max;
    assert!(max_without_account < max_with_account || max_with_account == 0.0);
}

#[test]
fn pr90_l3_second_approval_after_back_does_not_reopen_compact_view_and_redraws_on_chrome_change() {
    let make_approval = |desc: &str| {
        approval_event(desc, tools::Approve {
            report_after: false,
            account: Some("robin@example.com".into()),
            html_links: None,
            html_link_count: None,
            name: "send_message",
            details: None,
            confirm_label: Some("Send email".into()),
            always: true,
            danger: false,
        })
    };

    // Split narrow (820 px): first approval opens compact view & requests full redraw.
    let mut shell = Shell::new(true);
    shell.session = Session::Demo { account: 0 };
    shell.responsive = layout::Responsive::at(820.0);
    shell.ai.open = true;
    assert!(shell.ai.sync_width(layout::ASSISTANT_MIN - 1.0));
    let frame = shell.layout_frame(820.0, 620.0, &shell.m);

    let (ev_a, _rx_a) = make_approval("Approval A");
    assert!(shell.ai_apply_event_batch(vec![ev_a], &frame), "first approval changes chrome -> full redraw");
    assert!(shell.ai.compact_approval);
    assert_eq!(shell.ai.log.pending, Some(0));

    // User presses Back on approval A.
    shell.ai.compact_approval = false;
    assert!(shell.ai_approval_notice_open());
    assert!(shell.ai_rail_dot(&frame));

    // Approval B arrives while approval A is still pending -> MUST NOT reopen compact view.
    let (ev_b, _rx_b) = make_approval("Approval B");
    let _ = shell.ai_apply_event_batch(vec![ev_b], &frame);
    assert!(!shell.ai.compact_approval, "approval B arriving after Back on A must not reopen compact view");
    assert_eq!(shell.ai.log.pending, Some(0));

    // List-only narrow (520 px, !reading): first approval keeps compact_approval closed and requests full redraw for header/rail dot.
    let mut narrow = Shell::new(true);
    narrow.session = Session::Demo { account: 0 };
    narrow.responsive = layout::Responsive::at(520.0);
    narrow.ai.open = true;
    assert!(narrow.ai.sync_width(layout::ASSISTANT_MIN - 1.0));
    let mut frame_520 = narrow.layout_frame(520.0, 480.0, &narrow.m);
    frame_520.list = frame_520.content;
    frame_520.reader = frame_520.content;
    let (ev_c, _rx_c) = make_approval("Approval C");
    assert!(narrow.ai_apply_event_batch(vec![ev_c], &frame_520), "list-only notice/dot change must request full redraw");
    assert!(!narrow.ai.compact_approval);
    assert!(narrow.ai_approval_notice_open());
    assert!(narrow.ai_rail_dot(&frame_520));
}

#[test]
fn pr90_l4_compact_wheel_scrolls_only_compact_view_and_not_hidden_wide_transcript() {
    let (mut shell, _) = compact_approval_fixture();
    shell.responsive = layout::Responsive::at(520.0);
    assert!(shell.ai.sync_width(layout::ASSISTANT_MIN - 1.0));
    // Give the hidden wide transcript plenty of scrollable content at a non-zero offset.
    shell.ai.log.feed.set_view(200.0);
    for _ in 0..5 {
        let row = shell.ai.log.push(Row::User { text: "Message".into(), passage: String::new() });
        shell.ai.log.feed.set_height(row, 100.0);
    }
    shell.ai.log.feed.scroll_to(120.0);
    let feed_before = shell.ai.log.feed.scroll();

    // Draw compact approval at 520x480 with large text so compact_scroll_max > 0.
    let mut prefs = crate::settings::Settings::load();
    prefs.prefs.insert("fontSize".into(), json!("xx-large"));
    shell.m.apply_readability(&prefs);
    let mut frame = shell.layout_frame(520.0, 480.0, &shell.m);
    frame.reader = frame.content;
    let mut bmp = mdshared_text::Bitmap::new(520, 480);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
    shell.draw_compact_approval_in(&mut painter, frame.reader, (0.0, 0.0), false, Instant::now());
    assert!(shell.ai.compact_scroll_max > 0.0);

    let body = shell.ai.view.body;
    assert!(shell.ai_compact_wheel((body.cx(), body.cy()), -40.0));
    assert!(shell.ai.compact_scroll > 0.0);
    assert_eq!(shell.ai.log.feed.scroll(), feed_before, "compact wheel must not scroll hidden wide transcript");
}

#[test]
fn pr90_l5_zero_html_links_hides_disclosure_in_compact_view() {
    let (mut shell, _) = compact_approval_fixture();
    shell.responsive = layout::Responsive::at(520.0);
    assert!(shell.ai.sync_width(layout::ASSISTANT_MIN - 1.0));
    if let Row::Approval { card, .. } = &mut shell.ai.log.rows[0].row {
        card.html_links = Some("No links in the HTML body.".into());
        card.html_link_count = Some(0);
    }
    let Row::Approval { card, .. } = &shell.ai.log.rows[0].row else { unreachable!(); };
    assert_eq!(Shell::compact_html_links(card), None);

    // Even without explicit count, the placeholder string must not produce "HTML links (1)".
    let mut fallback = Approval {
        description: "Send".into(),
        account: None,
        details: None,
        html_links: Some("No links in the HTML body.".into()),
        html_link_count: None,
        confirm_label: "Send email".into(),
        danger: false,
        reply: None,
    };
    assert_eq!(Shell::compact_html_links(&fallback), None);
    fallback.html_links = Some("Agenda\nhttps://example.test/a".into());
    assert_eq!(Shell::compact_html_links(&fallback), Some(("Agenda\nhttps://example.test/a", 1)));

    let mut frame = shell.layout_frame(520.0, 480.0, &shell.m);
    frame.reader = frame.content;
    let mut bmp = mdshared_text::Bitmap::new(520, 480);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
    shell.draw_compact_approval_in(&mut painter, frame.reader, (0.0, 0.0), false, Instant::now());
    assert!(shell.ai.view.rect(Hit::HtmlLinks(0)).is_none(), "zero-link HTML body must not render HTML links disclosure");
}

#[test]
fn pr90_l6_ordinary_send_uses_accent_and_send_email_while_staying_always_confirm() {
    use tools::fake;
    let store = fake::store()
        .mailbox("a", json!({"id": "drafts", "name": "Drafts", "role": "drafts"}))
        .mailbox("a", json!({"id": "sent", "name": "Sent", "role": "sent"}))
        .identity("a", json!({"id": "i1", "name": "Primary", "email": "me@example.test"}))
        .identity("a", json!({"id": "i2", "name": "Sales", "email": "sales@example.test"}));
    let host = Arc::new(fake::TestHost::new(false));
    let settings = config::Settings { actions: config::Actions::Auto, ..Default::default() };
    let ctx = tools::Ctx::new(&settings, host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());
    let send_call = ai::ToolCall {
        id: "send".into(),
        name: "send_message".into(),
        args: json!({"from": "sales@example.test", "to": ["r@example.test"], "subject": "Hi", "body": "Plain text only"}),
        invalid: false,
    };
    tools::run_tool(&send_call, &ctx).unwrap();
    let asked = host.asked();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].always, "send_message must always require explicit confirmation even in Auto mode");
    assert!(!asked[0].danger, "ordinary send_message must use accent styling, not danger styling");
    assert_eq!(asked[0].confirm_label.as_deref(), Some("Send email"));
    assert_eq!(asked[0].account.as_deref(), Some("sales@example.test"));
    assert_eq!(asked[0].html_links, None);
    assert_eq!(asked[0].html_link_count, None);

    // Genuinely destructive actions still use danger styling and always require confirmation.
    let del_call = ai::ToolCall {
        id: "del".into(),
        name: "delete_messages".into(),
        args: json!({"ids": [fake::message("M1")]}),
        invalid: false,
    };
    let _ = tools::run_tool(&del_call, &ctx);
    let asked = host.asked();
    assert_eq!(asked.len(), 2);
    assert!(asked[1].always && asked[1].danger, "delete_messages must keep danger styling");
}

#[test]
fn pr90_m1_recheck_vacation_approval_has_no_account_row() {
    use tools::fake;
    let store = fake::store();
    store.override_call(|calls| {
        let mut out = Vec::new();
        for call in calls.as_array()? {
            match call[0].as_str() {
                Some("VacationResponse/get") => out.push(json!([
                    "VacationResponse/get",
                    {"accountId": "a", "state": "v1", "list": [{"id": "singleton", "isEnabled": false}]},
                    call[2]
                ])),
                _ => return None,
            }
        }
        Some(Ok(out))
    });
    let mut client = store.client("a");
    client.caps.push("urn:ietf:params:jmap:vacationresponse".into());
    client.session["capabilities"]["urn:ietf:params:jmap:vacationresponse"] = json!({});
    client.session["accounts"]["a"]["accountCapabilities"]["urn:ietf:params:jmap:vacationresponse"] = json!({});
    client.session["primaryAccounts"]["urn:ietf:params:jmap:vacationresponse"] = json!("a");
    client.set_live_session(client.session.clone());
    let mail = Arc::new(tools::mail::MailStore::new(vec![Login::new(client.scoped("a"))], vec![]));
    let host = Arc::new(fake::TestHost::new(false));
    let settings = config::Settings { actions: config::Actions::Ask, ..Default::default() };
    let ctx = tools::Ctx::new(&settings, host.clone(), mail, Cancel::new());
    let call = ai::ToolCall {
        id: "vac".into(),
        name: "set_vacation".into(),
        args: json!({
            "enabled": true,
            "subject": "Out of office",
            "body": "Back on Monday.",
            "from_date": "2035-07-10T00:00:00Z",
            "to_date": "2035-07-12T00:00:00Z"
        }),
        invalid: false,
    };
    tools::run_tool(&call, &ctx).unwrap();
    let asked = host.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].account, None, "set_vacation approval must not use _prepared.from ISO timestamp as Account");

    let (shell, _) = compact_approval_fixture();
    let card = Approval {
        description: asked[0].description.clone(),
        account: asked[0].account.clone(),
        details: asked[0].details.clone(),
        html_links: asked[0].html_links.clone(),
        html_link_count: asked[0].html_link_count,
        confirm_label: asked[0].confirm_label.clone().unwrap_or_else(|| "Do it".into()),
        danger: asked[0].danger,
        reply: None,
    };
    assert_eq!(shell.compact_account_display(&card), None, "vacation approval must omit Account row");
}

#[test]
fn pr90_m1_recheck_wildcard_identity_resolves_to_login_address() {
    use tools::fake;
    let store = fake::store()
        .mailbox("a", json!({"id": "drafts", "name": "Drafts", "role": "drafts"}))
        .mailbox("a", json!({"id": "sent", "name": "Sent", "role": "sent"}))
        .identity("a", json!({"id": "w1", "name": "Robin", "email": "*@example.test"}));
    let mut client = store.client("a");
    client.username = "robin@example.test".into();
    let mail = Arc::new(tools::mail::MailStore::new(vec![Login::new(client.scoped("a"))], vec![]));
    let host = Arc::new(fake::TestHost::new(false));
    let settings = config::Settings { actions: config::Actions::Ask, ..Default::default() };
    let ctx = tools::Ctx::new(&settings, host.clone(), mail, Cancel::new());
    let call = ai::ToolCall {
        id: "wild".into(),
        name: "send_message".into(),
        args: json!({"from": "w1", "to": ["r@example.test"], "subject": "Wildcard", "body": "Hello"}),
        invalid: false,
    };
    tools::run_tool(&call, &ctx).unwrap();
    let asked = host.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].account.as_deref(), Some("robin@example.test"),
        "wildcard identity must resolve to login address, not raw *@example.test");
}

#[test]
fn pr90_m1_recheck_send_reply_forward_and_draft_keep_resolved_account() {
    use tools::fake;
    let original = fake::email("orig", "inbox", "ada@example.test", "sales@example.test", "Q3",
        "2026-12-01T10:00:00Z", "Original body", &[]);
    let store = fake::store()
        .mailbox("a", json!({"id": "drafts", "name": "Drafts", "role": "drafts"}))
        .mailbox("a", json!({"id": "sent", "name": "Sent", "role": "sent"}))
        .identity("a", json!({"id": "i1", "name": "Primary", "email": "me@example.test"}))
        .identity("a", json!({"id": "i2", "name": "Sales", "email": "sales@example.test"}))
        .email("a", original);
    let host = Arc::new(fake::TestHost::new(false));
    let settings = config::Settings { actions: config::Actions::Ask, ..Default::default() };
    let ctx = tools::Ctx::new(&settings, host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());

    for (name, args) in [
        ("send_message", json!({"from": "sales@example.test", "to": ["r@example.test"], "subject": "New", "body": "Hi"})),
        ("send_message", json!({"replyTo": fake::message("orig"), "body": "Reply body"})),
        ("send_message", json!({"forward": fake::message("orig"), "from": "sales@example.test", "to": ["r@example.test"], "body": "Fwd"})),
        ("save_draft", json!({"from": "sales@example.test", "to": ["r@example.test"], "subject": "Draft", "body": "Draft body"})),
    ] {
        let call = ai::ToolCall { id: name.into(), name: name.into(), args, invalid: false };
        tools::run_tool(&call, &ctx).unwrap();
    }
    let asked = host.asked();
    assert_eq!(asked.len(), 4);
    for (i, card) in asked.iter().enumerate() {
        assert_eq!(card.account.as_deref(), Some("sales@example.test"), "case {i} must preserve resolved sending account");
    }
}

#[test]
fn panel_offers_and_uses_added_openai_menu_model() {
    let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello from added model.\"}}]}\n\ndata: [DONE]\n\n";
    let server = FakeServer::start(vec![Reply::stream(200, vec![reply.as_bytes().to_vec()])]);
    let mut settings = config::Settings::default();
    settings.add_named("openai", config::Kind::OpenAi, "openrouter");
    let c = settings.conn_mut("openai").unwrap();
    c.base_url = format!("{}/v1", server.base);
    c.model = "openai/gpt-4o-mini".into();
    c.model_list = vec![crate::assistant::anthropic::ModelInfo { id: "openai/gpt-4o".into(), name: "GPT-4o".into() }];
    c.menu_models = vec!["openai/gpt-4o".into()];
    let mut panel = Panel::default();
    panel.configure(settings.clone());
    assert_eq!(panel.providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["openai", "openai:openai/gpt-4o"]);
    assert_eq!(panel.providers[1].title.as_deref(), Some("OpenRouter · GPT-4o"));
    panel.preferred = Some("openai:openai/gpt-4o".into());
    let provider = panel.provider().unwrap();
    assert_eq!(provider.model, "openai/gpt-4o");
    let store = Arc::new(tools::mail::MailStore::new(vec![], vec![]));
    let ctx = tools::Ctx::new(&settings, Arc::new(tools::fake::TestHost::new(false)), store, Cancel::new());
    let mut text = String::new();
    Conversation::new("Panel").send(&provider, &ctx, "Hi", None, "", |ev| {
        if let AnswerEvent::Text(chunk) = ev { text.push_str(&chunk); }
    }).unwrap();
    assert_eq!(text, "Hello from added model.");
    let body: Value = serde_json::from_str(&server.requests()[0].body).unwrap();
    assert_eq!(body["model"], "openai/gpt-4o");
}
