use super::*;
use crate::assistant::config::{Actions, Settings};
use crate::assistant::history::ToolCall;
use crate::assistant::tools::fake::{self, TestHost};
use crate::assistant::tools::{find, run_tool};
use crate::assistant::Cancel;
use std::sync::Arc;

fn ctx(store: &fake::Store, host: &Arc<TestHost>) -> Ctx {
    let settings = Settings { actions: Actions::Auto, ..Settings::default() };
    Ctx::new(&settings, host.clone(), Arc::new(fake::mail(store, vec![])), Cancel::new())
}

fn call(ctx: &Ctx, name: &str, args: Value) -> Result<Outcome, String> {
    run_tool(&ToolCall { id: "c1".into(), name: name.into(), args, invalid: false }, ctx)
}

const SKIPPED: &str = "The user skipped this action. Don't do it again unless asked.";

/// Identity/set answered as Stalwart answers it; the fake keeps no identity changes.
fn identity_server(store: &fake::Store) -> Arc<std::sync::Mutex<Vec<Value>>> {
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = sent.clone();
    store.override_call(move |calls| {
        if calls[0][0] != "Identity/set" { return None; }
        let args = &calls[0][1];
        seen.lock().unwrap().push(args.clone());
        let mut result = json!({"accountId": args["accountId"]});
        if args["create"].is_object() { result["created"] = json!({"new-identity": {"id": "i2"}}); }
        if let Some(update) = args["update"].as_object() {
            result["updated"] = Value::Object(update.keys().map(|k| (k.clone(), Value::Null)).collect());
        }
        Some(Ok(vec![json!(["Identity/set", result, calls[0][2]])]))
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
    let sent = identity_server(&store);
    let skip = Arc::new(TestHost::new(false));
    let listed = call(&ctx(&store, &skip), "list_identities", json!({})).unwrap().content;
    assert!(listed.contains("ann@example.test") && listed.contains("\"i1\""), "{listed}");

    let add = json!({"email": "sales@example.test", "name": "Ann Sales", "replyTo": "desk@example.test", "signature": "Ann\nSales desk"});
    assert_eq!(call(&ctx(&store, &skip), "add_identity", add.clone()).unwrap().content, SKIPPED);
    let card = &skip.asked()[0];
    assert!(card.always && card.description.starts_with("Add sending address sales@example.test to Ann Example"), "{}", card.description);
    let details = card.details.as_deref().unwrap();
    assert!(details.contains("Reply-to: desk@example.test") && details.contains("Sales desk"), "{details}");
    assert!(sent.lock().unwrap().is_empty(), "a skipped card sends nothing");
    assert!(call(&ctx(&store, &skip), "add_identity", json!({"email": "not an address"})).is_err());

    let allow = Arc::new(TestHost::new(true));
    assert!(call(&ctx(&store, &allow), "add_identity", add).unwrap().content.starts_with("Added sales@example.test"));
    let created = sent.lock().unwrap()[0]["create"]["new-identity"].clone();
    assert_eq!((created["email"].as_str(), created["textSignature"].as_str()), (Some("sales@example.test"), Some("Ann\nSales desk")));

    assert!(call(&ctx(&store, &allow), "edit_identity", json!({"identity": "ann@example.test", "name": "Ann Example"})).unwrap_err()
        .contains("would not change"));
    assert_eq!(call(&ctx(&store, &allow), "edit_identity", json!({"identity": "ANN@example.test", "name": "Ann E."})).unwrap().content,
        "Saved ann@example.test.");
    let asked = allow.asked();
    let card = asked.last().unwrap();
    assert!(card.description.starts_with("Change sending address ann@example.test"));
    assert!(card.details.as_deref().unwrap().contains("Name: Ann Example") && card.details.as_deref().unwrap().contains("Name: Ann E."));
    assert_eq!(sent.lock().unwrap()[1]["update"]["i1"], json!({"name": "Ann E."}));
    assert!(call(&ctx(&store, &allow), "list_identities", json!({"account": "nope"})).unwrap_err().contains("No account called"));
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
    let store = fake::store()
        .email("a", newsletter("N1", list_header("<mailto:leave@list.example?subject=Leave%20me>"), json!({})))
        .email("a", newsletter("N2", list_header("<mailto:leave@list.example>"), json!({"$phishing": true})))
        .email("a", newsletter("N3", json!([]), json!({})))
        .email("a", newsletter("N4", json!([{"name": "List-Unsubscribe", "value": "<https://list.example/u?x=1>"},
            {"name": "List-Unsubscribe-Post", "value": "List-Unsubscribe=One-Click"}]), json!({})));
    let skip = Arc::new(TestHost::new(false));
    let c = ctx(&store, &skip);
    assert_eq!(call(&c, "unsubscribe", json!({"id": fake::message("N1")})).unwrap().content, SKIPPED);
    let card = &skip.asked()[0];
    assert!(card.always && card.danger);
    assert_eq!(card.description, "Unsubscribe from “Weekly news”: send an unsubscribe email to leave@list.example from your account.");
    assert_eq!(card.details.as_deref(), Some("To: leave@list.example\nSubject: Leave me\nBody: "));
    assert_eq!(card.confirm_label.as_deref(), Some("Unsubscribe"));
    // phishing, no header, and a web page only are refused before any card
    assert!(call(&c, "unsubscribe", json!({"id": fake::message("N2")})).unwrap_err().contains("phishing"));
    assert!(call(&c, "unsubscribe", json!({"id": fake::message("N3")})).unwrap_err().contains("no usable List-Unsubscribe"));
    // one-click needs the sender's own signature, which this message lacks: its page is not opened
    let page = call(&c, "unsubscribe", json!({"id": fake::message("N4")})).unwrap_err();
    assert!(page.contains("list.example") && page.contains("does not open"), "{page}");
    assert_eq!(skip.asked().len(), 1);
    assert!(store.calls("EmailSubmission/set").is_empty());
}

#[test]
fn an_approved_unsubscribe_sends_the_list_email() {
    let store = fake::store().email("a", newsletter("N1", list_header("<mailto:leave@list.example?subject=Leave%20me>"), json!({})));
    let allow = Arc::new(TestHost::new(true));
    assert_eq!(call(&ctx(&store, &allow), "unsubscribe", json!({"id": fake::message("N1")})).unwrap().content,
        "Sent the unsubscribe email to leave@list.example.");
    assert_eq!(store.calls("EmailSubmission/set").len(), 1);
}
