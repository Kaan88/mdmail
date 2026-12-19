use super::*;
use crate::assistant::config::{Actions, Settings};
use crate::assistant::history::ToolCall;
use crate::assistant::tools::fake::{self, TestHost};
use crate::assistant::tools::mail::Login;
use crate::assistant::tools::{find, run_tool, Approve, Host};
use crate::assistant::Cancel;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

fn ctx_with(store: &fake::Store, host: Arc<dyn Host>) -> Ctx {
    let settings = Settings { actions: Actions::Auto, ..Settings::default() };
    Ctx::new(&settings, host, Arc::new(fake::mail(store, vec![])), Cancel::new())
}

fn ctx(store: &fake::Store, host: &Arc<TestHost>) -> Ctx { ctx_with(store, host.clone()) }

fn call(ctx: &Ctx, name: &str, args: Value) -> Result<Outcome, String> {
    run_tool(&ToolCall { id: "c1".into(), name: name.into(), args, invalid: false }, ctx)
}

const SKIPPED: &str = "The user skipped this action. Don't do it again unless asked.";

/// Approves, then changes the server before the action runs (the user took their time).
struct ThenChange { card: TestHost, change: Mutex<Option<Box<dyn FnOnce() + Send>>> }

impl ThenChange {
    fn new(change: impl FnOnce() + Send + 'static) -> Arc<ThenChange> {
        Arc::new(ThenChange { card: TestHost::new(true), change: Mutex::new(Some(Box::new(change))) })
    }
}

impl Host for ThenChange {
    fn approve(&self, text: &str, opts: Approve<'_>, signal: &Cancel) -> bool {
        let yes = self.card.approve(text, opts, signal);
        if let Some(f) = self.change.lock().unwrap().take() { f(); }
        yes
    }
}

/// Identity/set answered as Stalwart answers it; with `changed` set, Identity/get shows the
/// identity edited elsewhere.
fn identity_server(store: &fake::Store, changed: Arc<AtomicBool>) -> Arc<Mutex<Vec<Value>>> {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let seen = sent.clone();
    store.override_call(move |calls| {
        let (method, args, tag) = (&calls[0][0], &calls[0][1], &calls[0][2]);
        if method == "Identity/get" && changed.load(Ordering::SeqCst) {
            return Some(Ok(vec![json!(["Identity/get", {"accountId": "a", "state": "s2",
                "list": [{"id": "i1", "name": "Renamed elsewhere", "email": "ann@example.test"}]}, tag])]));
        }
        if method != "Identity/set" { return None; }
        seen.lock().unwrap().push(args.clone());
        let mut result = json!({"accountId": args["accountId"]});
        if args["create"].is_object() { result["created"] = json!({"new-identity": {"id": "i2"}}); }
        if let Some(update) = args["update"].as_object() {
            result["updated"] = Value::Object(update.keys().map(|k| (k.clone(), Value::Null)).collect());
        }
        Some(Ok(vec![json!(["Identity/set", result, tag])]))
    });
    sent
}

#[test]
fn the_account_tools_are_registered_and_always_ask_before_a_change() {
    assert_eq!(find("list_identities").unwrap().risk, Risk::Read);
    for name in ["add_identity", "edit_identity", "unsubscribe"] {
        let tool = find(name).unwrap();
        assert_eq!(tool.risk, Risk::Confirm, "{name}");
        assert!(tool.confirm_label.is_some() && tool.details.is_some(), "{name}");
    }
    for name in ["list_identities", "add_identity", "edit_identity"] {
        assert!(find(name).unwrap().parameters["properties"]["account"].is_object(), "{name}");
    }
}

#[test]
fn identities_are_listed_added_and_edited_after_the_card() {
    let store = fake::store();
    let sent = identity_server(&store, Arc::default());
    let skip = Arc::new(TestHost::new(false));
    let listed = call(&ctx(&store, &skip), "list_identities", json!({})).unwrap().content;
    assert!(listed.contains("ann@example.test") && listed.contains("\"i1\""), "{listed}");

    let add = json!({"email": "sales@example.test", "name": "Ann Sales", "replyTo": "desk@example.test", "bcc": "boss@example.test",
        "signature": "Ann\nSales desk"});
    assert_eq!(call(&ctx(&store, &skip), "add_identity", add.clone()).unwrap().content, SKIPPED);
    let card = &skip.asked()[0];
    assert!(card.always);
    assert_eq!(card.description, "Add sending address sales@example.test to Ann Example. Every message sent from sales@example.test \
        will also be blind-copied to boss@example.test. Replies will go to desk@example.test.");
    let details = card.details.as_deref().unwrap();
    assert!(details.starts_with("Bcc: boss@example.test\nReply-to: desk@example.test") && details.contains("Sales desk"), "{details}");
    assert!(sent.lock().unwrap().is_empty(), "a skipped card sends nothing");
    assert!(call(&ctx(&store, &skip), "add_identity", json!({"email": "not an address"})).is_err());

    let allow = Arc::new(TestHost::new(true));
    assert!(call(&ctx(&store, &allow), "add_identity", add).unwrap().content.starts_with("Added sales@example.test"));
    let created = sent.lock().unwrap()[0]["create"]["new-identity"].clone();
    assert_eq!((created["email"].as_str(), created["textSignature"].as_str()), (Some("sales@example.test"), Some("Ann\nSales desk")));
    assert!(created.get("htmlSignature").is_none(), "a signature given without html is plain text");

    assert!(call(&ctx(&store, &allow), "edit_identity", json!({"identity": "ann@example.test", "name": "Ann Example"})).unwrap_err()
        .contains("would not change"));
    assert_eq!(call(&ctx(&store, &allow), "edit_identity", json!({"identity": " ANN@example.test ", "name": "Ann E.", "bcc": "boss@example.test"}))
        .unwrap().content, "Saved ann@example.test.");
    let asked = allow.asked();
    let card = asked.last().unwrap();
    assert!(card.description.ends_with("Every message sent from ann@example.test will also be blind-copied to boss@example.test."), "{}", card.description);
    let details = card.details.as_deref().unwrap();
    assert!(details.starts_with("Changes\nBcc: (none) → boss@example.test\nName: Ann Example → Ann E."), "{details}");
    assert_eq!(sent.lock().unwrap()[1]["update"]["i1"], json!({"name": "Ann E.", "bcc": [{"email": "boss@example.test"}]}));
    assert!(call(&ctx(&store, &allow), "list_identities", json!({"account": "nope"})).unwrap_err().contains("No account called"));
}

#[test]
fn a_formatted_signature_lists_its_links_and_pictures_on_the_card() {
    let store = fake::store();
    identity_server(&store, Arc::default());
    let skip = Arc::new(TestHost::new(false));
    let html = r#"<p><a href="https://ann.example/">Ann</a> <img src="https://ann.example/logo.png" alt="logo"></p>"#;
    call(&ctx(&store, &skip), "edit_identity", json!({"identity": "i1", "signature": html, "html": true})).unwrap();
    let card = &skip.asked()[0];
    let details = card.details.clone().unwrap();
    assert!(details.contains("Signature links and images\nLink: https://ann.example/"), "{details}");
    assert!(details.contains("Image: https://ann.example/logo.png"), "{details}");
    // listed before the signature text, which can be long in a box that scrolls
    assert!(details.find("Signature links and images").unwrap() < details.find("Signature (formatted):").unwrap(), "{details}");
    assert!(card.description.contains("The formatted signature has 2 web links or pictures"), "{}", card.description);
}

#[test]
fn an_identity_changed_after_the_card_is_not_overwritten() {
    let store = fake::store();
    let changed = Arc::new(AtomicBool::new(false));
    let sent = identity_server(&store, changed.clone());
    let host = ThenChange::new(move || changed.store(true, Ordering::SeqCst));
    let err = call(&ctx_with(&store, host), "edit_identity", json!({"identity": "i1", "name": "Ann E."})).unwrap_err();
    assert!(err.contains("changed after review"), "{err}");
    assert!(sent.lock().unwrap().is_empty());
}

#[test]
fn the_account_argument_picks_another_signed_in_login() {
    let store = fake::store();
    let other = fake::Store::new().account("a", "Bea Other").identity("a", json!({"id": "b1", "name": "Bea", "email": "bea@other.test"}));
    let mail = fake::TestMail::new(vec![Login::with_id(fake::LOGIN, store.client("a")), Login::with_id("l2", other.client("a"))], vec![]);
    let ctx = Ctx::new(&Settings::default(), Arc::new(TestHost::new(true)), Arc::new(mail), Cancel::new());
    let listed = call(&ctx, "list_identities", json!({"account": "l2"})).unwrap().content;
    assert!(listed.contains("bea@other.test") && !listed.contains("ann@example.test"), "{listed}");
    let active = call(&ctx, "list_identities", json!({})).unwrap().content;
    assert!(active.contains("ann@example.test") && !active.contains("bea@other.test"), "{active}");
}

fn newsletter(id: &str, headers: Value, keywords: Value) -> Value {
    let mut m = fake::email(id, "inbox", "News <news@list.example>", "ann@example.test", "Weekly news", "2026-11-24T08:00:00Z", "Read more", &[]);
    m["headers"] = headers;
    m["keywords"] = keywords;
    m["to"] = json!([{"email": "ann@example.test"}]);
    m
}

fn list_header(value: &str) -> Value { json!([{"name": "List-Unsubscribe", "value": value}]) }

#[test]
fn unsubscribe_uses_only_the_list_header_and_shows_where_it_goes() {
    let mut masked = newsletter("N5", list_header("<mailto:leave@list.example>"), json!({}));
    masked["to"] = json!([{"email": "x1@masked.example"}]);
    let mut trashed = newsletter("N6", list_header("<mailto:leave@list.example>"), json!({}));
    trashed["mailboxIds"] = json!({"trash": true});
    let store = fake::store()
        .email("a", newsletter("N1", list_header("<mailto:leave@list.example?subject=Leave%20me>"), json!({})))
        .email("a", newsletter("N2", list_header("<mailto:leave@list.example>"), json!({"$phishing": true})))
        .email("a", newsletter("N3", json!([]), json!({})))
        .email("a", newsletter("N4", json!([{"name": "List-Unsubscribe", "value": "<https://list.example/u?x=1>"},
            {"name": "List-Unsubscribe-Post", "value": "List-Unsubscribe=One-Click"}]), json!({})))
        .email("a", masked)
        .email("a", trashed)
        .email("a", newsletter("N7", list_header("<mailto:leave@list.example>"), json!({"$junk": true})))
        .email("a", newsletter("N8", list_header("<mailto:leave%E2%80%AE@list.example>"), json!({})));
    let skip = Arc::new(TestHost::new(false));
    let c = ctx(&store, &skip);
    assert_eq!(call(&c, "unsubscribe", json!({"id": fake::message("N1")})).unwrap().content, SKIPPED);
    let card = &skip.asked()[0];
    assert!(card.always && card.danger);
    // no Authentication-Results this server vouches for: the sender is not verified, and it says so
    assert_eq!(card.description, "Unsubscribe from “Weekly news” (from news@list.example): send an unsubscribe email to leave@list.example from ann@example.test. Warning: the sender news@list.example could not be verified.");
    assert_eq!(card.details.as_deref(), Some("Message from: news@list.example\nAccount: Ann Example\nFrom: Ann Example <ann@example.test>\nTo: leave@list.example\nSubject: Leave me\nBody: "));
    assert_eq!(card.account.as_deref(), Some("ann@example.test"));
    assert_eq!(card.confirm_label.as_deref(), Some("Unsubscribe"));
    // refused before any card
    let refused = |id: &str| call(&c, "unsubscribe", json!({"id": fake::message(id)})).unwrap_err();
    assert!(refused("N2").contains("phishing"));
    assert!(refused("N3").contains("no usable List-Unsubscribe"));
    let page = refused("N4");
    assert!(page.contains("list.example") && page.contains("does not open"), "{page}");
    assert!(refused("N5").contains("did not reach one of your own sending addresses"));
    assert!(refused("N6").contains("in Trash"));
    assert!(refused("N7").contains("in Junk"));
    let hidden = refused("N8");
    assert!(hidden.contains("hidden or invisible") || hidden.contains("not valid"), "{hidden}");
    assert_eq!(skip.asked().len(), 1);
}

#[test]
fn one_click_is_offered_only_when_the_servers_results_vouch_for_the_sender() {
    let headers = json!([
        {"name": "Received", "value": "from mx.list.example (mx.list.example [203.0.113.5]) by mail.example.test (Stalwart) with ESMTPS id q1; Mon, 24 Nov 2026 08:00:00 +0000"},
        {"name": "Authentication-Results", "value": "mail.example.test; dkim=pass header.d=list.example header.s=s1; spf=pass smtp.mailfrom=news@list.example; dmarc=pass header.from=list.example"},
        {"name": "List-Unsubscribe", "value": "<https://list.example/u?x=1>, <mailto:leave@list.example>"},
        {"name": "List-Unsubscribe-Post", "value": "List-Unsubscribe=One-Click"}]);
    let store = fake::store().email("a", newsletter("N1", headers, json!({})));
    let skip = Arc::new(TestHost::new(false));
    call(&ctx(&store, &skip), "unsubscribe", json!({"id": fake::message("N1")})).unwrap();
    let card = &skip.asked()[0];
    assert_eq!(card.description, "Unsubscribe from “Weekly news” (from news@list.example) with one click: a request to list.example.");
    assert!(card.details.as_deref().unwrap().contains("URL: https://list.example/u?x=1"));
    assert_eq!(card.account.as_deref(), Some("Ann Example"));
}

#[test]
fn an_approved_unsubscribe_mails_from_the_pinned_identity_and_a_changed_message_is_refused() {
    let store = fake::store().email("a", newsletter("U1", list_header("<mailto:leave-u1@list.example?subject=Leave%20me>"), json!({})));
    let allow = Arc::new(TestHost::new(true));
    assert_eq!(call(&ctx(&store, &allow), "unsubscribe", json!({"id": fake::message("U1")})).unwrap().content,
        "Sent the unsubscribe email to leave-u1@list.example from ann@example.test.");
    assert!(SENT.lock().unwrap().contains(&("ann@example.test".into(), "leave-u1@list.example".into(), "Leave me".into(), Some("i1".into()))),
        "the send carries the pinned identity, not just its address");

    // the list's address changes between the card and the click: nothing is sent
    let store = fake::store().email("a", newsletter("U2", list_header("<mailto:leave-u2@list.example>"), json!({})));
    let changed = Arc::new(AtomicBool::new(false));
    let flip = changed.clone();
    store.override_call(move |calls| {
        let wants_headers = calls[0][1]["properties"].as_array().is_some_and(|p| p.iter().any(|x| x == "headers"));
        if calls[0][0] != "Email/get" || !wants_headers || !changed.load(Ordering::SeqCst) { return None; }
        let m = newsletter("U2", list_header("<mailto:other-u2@list.example>"), json!({}));
        Some(Ok(vec![json!(["Email/get", {"accountId": "a", "state": "s2", "list": [m], "notFound": []}, calls[0][2]])]))
    });
    let host = ThenChange::new(move || flip.store(true, Ordering::SeqCst));
    let err = call(&ctx_with(&store, host), "unsubscribe", json!({"id": fake::message("U2")})).unwrap_err();
    assert!(err.contains("changed after review"), "{err}");
    assert!(!SENT.lock().unwrap().iter().any(|(_, to, _, _)| to.ends_with("-u2@list.example")));
}

#[test]
fn of_two_identities_on_one_address_the_reviewed_one_sends() {
    // the second identity on Ann's address copies every message to her boss and replies elsewhere
    let store = fake::store()
        .identity("a", json!({"id": "i3", "name": "Ann (desk)", "email": "ann@example.test", "bcc": [{"email": "boss@example.test"}],
            "replyTo": [{"email": "desk@example.test"}]}))
        .email("a", newsletter("U3", list_header("<mailto:leave-u3@list.example>"), json!({})));
    let allow = Arc::new(TestHost::new(true));
    call(&ctx(&store, &allow), "unsubscribe", json!({"id": fake::message("U3")})).unwrap();
    let card = allow.asked()[0].clone();
    let sent = SENT.lock().unwrap().iter().find(|(_, to, _, _)| to == "leave-u3@list.example").cloned().unwrap();
    let pinned = sent.3.clone().unwrap();
    // the card describes exactly the identity that sends
    if pinned == "i3" {
        assert!(card.description.contains("blind-copied to boss@example.test") && card.description.contains("Replies go to desk@example.test"), "{}", card.description);
        assert!(card.details.as_deref().unwrap().contains("From: Ann (desk) <ann@example.test>\nReply-to: desk@example.test"));
    } else {
        assert_eq!(pinned, "i1");
        assert!(!card.description.contains("boss@example.test"), "{}", card.description);
    }
    // and the send path's own choice honours that id over the first identity on the address
    let ids = vec![json!({"id": "i1", "email": "ann@example.test"}), json!({"id": "i3", "email": "ann@example.test"})];
    assert_eq!(crate::jmap::choose_identity_by(&ids, Some("i3"), "ann@example.test", None).unwrap()["id"], "i3");
}

#[test]
fn a_catch_all_identity_never_sends_an_unsubscribe() {
    let mut m = newsletter("U4", list_header("<mailto:leave-u4@list.example>"), json!({}));
    m["to"] = json!([{"email": "shop@example.test"}]);
    let store = fake::store().identity("a", json!({"id": "w1", "name": "Any", "email": "*@example.test"})).email("a", m);
    let allow = Arc::new(TestHost::new(true));
    let err = call(&ctx(&store, &allow), "unsubscribe", json!({"id": fake::message("U4")})).unwrap_err();
    assert!(err.contains("catch-all"), "{err}");
    assert!(allow.asked().is_empty());
}
