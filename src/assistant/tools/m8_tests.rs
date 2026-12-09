use super::{fake, run_tool, Ctx};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::Arc;

fn call(ctx: &Ctx, name: &str, args: Value) -> String {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx)
        .unwrap().content
}

fn store() -> fake::Store {
    fake::store()
        .object("a", "AddressBook", json!({"id": "personal", "name": "Personal", "isDefault": true, "myRights": {"mayWrite": true}}))
        .object("a", "AddressBook", json!({"id": "work", "name": "Work", "myRights": {"mayWrite": true}}))
        .object("a", "AddressBook", json!({"id": "directory", "name": "Directory", "myRights": {"mayWrite": false}}))
        .object("a", "ContactCard", json!({"id": "c1", "kind": "individual", "uid": "urn:uuid:test-1",
            "addressBookIds": {"personal": true}, "name": {"full": "Taylor Quinn"},
            "emails": {"e1": {"address": "taylor@example.test"}}, "addresses": {"a1": {"country": "Norway"}},
            "titles": {"r1": {"kind": "role", "name": "Maintainer"}, "t1": {"kind": "title", "name": "Lead"}}}))
        .object("a", "ContactCard", json!({"id": "c2", "kind": "individual", "uid": "urn:uuid:test-2",
            "addressBookIds": {"personal": true}, "name": {"full": "Avery Jones"}}))
}

fn context(store: &fake::Store, mode: Actions, yes: bool) -> (Ctx, Arc<fake::TestHost>) {
    let h = Arc::new(fake::TestHost::new(yes));
    let mut s = Settings::default();
    s.actions = mode;
    (Ctx::new(&s, h.clone(), Arc::new(fake::mail(store, vec![])), Cancel::new()), h)
}

#[test]
fn books_search_vcard_and_contact_patches_use_jscontact() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask, true);
    let books: Value = serde_json::from_str(&call(&c, "list_address_books", json!({}))).unwrap();
    assert_eq!(books[2]["readOnly"], true);
    let matches: Value = serde_json::from_str(&call(&c, "search_contacts", json!({"query": "tAyLoR@"}))).unwrap();
    assert_eq!(matches[0]["id"], "l1/a/c1");
    assert_eq!(matches[0]["addressBook"], "Personal");
    assert!(call(&c, "get_contact", json!({"id": "l1/a/c1"})).contains("BEGIN:VCARD"));
    assert_eq!(call(&c, "create_contact", json!({"name": "Jane Smith", "email": "jane@example.test",
        "phone": "555-0101", "addressBook": "Work", "title": "Consultant", "note": "Example"})), "Added to Work.");
    assert_eq!(call(&c, "create_contact", json!({"name": "Second"})), "Added to Personal.");
    let writes = s.calls("ContactCard/set");
    assert_eq!(writes[0]["create"]["c"]["addressBookIds"]["work"], true);
    assert_eq!(writes[0]["create"]["c"]["emails"]["v0"]["pref"], 1);
    assert_eq!(writes[0]["create"]["c"]["name"]["components"][1]["value"], "Smith");
    assert_eq!(call(&c, "update_contact", json!({"id": "l1/a/c1", "title": "", "emails": ["new@example.test"]})), "Contact updated.");
    let text = call(&c, "get_contact", json!({"id": "l1/a/c1"}));
    assert!(text.contains("Norway") && text.contains("new@example.test") && text.contains("ROLE:Maintainer"));
    assert!(!text.contains("taylor@example.test") && !text.contains("TITLE:Lead"));
    assert_eq!(call(&c, "delete_contact", json!({"id": "l1/a/c1"})), "Contact deleted.");
    assert_eq!(h.asked().last().unwrap().confirm_label.as_deref(), Some("Delete contact"));
}

#[test]
fn replacing_a_contacts_lists_asks_even_in_automatic_mode() {
    for (args, asks) in [
        (json!({"id": "l1/a/c1", "emails": ["x@example.test"]}), true),
        (json!({"id": "l1/a/c1", "phones": ["555-0100"]}), true),
        (json!({"id": "l1/a/c1", "note": "Hello"}), false),
    ] {
        let s = store();
        let (c, h) = context(&s, Actions::Auto, true);
        call(&c, "update_contact", args);
        assert_eq!(h.asked()[0].always, asks);
    }
}

#[test]
fn skipped_contact_actions_issue_no_set() {
    for mode in [Actions::Off, Actions::Ask, Actions::Auto] {
        let s = store();
        let (c, h) = context(&s, mode, false);
        call(&c, "delete_contact", json!({"id": "l1/a/c1"}));
        if mode != Actions::Auto {
            call(&c, "create_contact", json!({"name": "Skipped"}));
            call(&c, "update_contact", json!({"id": "l1/a/c1", "note": "Skipped"}));
        }
        assert!(s.calls("ContactCard/set").is_empty());
        assert!(h.asked().iter().all(|c| c.always));
    }
}

#[test]
fn explicit_contact_destinations_never_fall_back_and_approvals_name_the_account() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask, true);
    for dest in ["Directory", "Missing", "other/a/work", "l1/unknown/work"] {
        let check = ToolCall { id: "test".into(), name: "create_contact".into(),
            args: json!({"name":"Not Created","addressBook":dest}), invalid: false };
        let Err(message) = run_tool(&check, &c) else { panic!("invalid destination accepted: {dest}") };
        assert!(message.contains("could not be found or is read-only"), "{message}");
    }
    assert!(s.calls("ContactCard/set").is_empty());
    assert!(h.asked().is_empty());
    assert_eq!(call(&c, "create_contact", json!({"name":"Ada","addressBook":"l1/a/work"})), "Added to Work.");
    let approval = h.asked().pop().unwrap();
    assert!(approval.description.contains("Work on account Ann Example"));
    assert_eq!(s.calls("ContactCard/set")[0]["create"]["c"]["addressBookIds"], json!({"work":true}));
}
