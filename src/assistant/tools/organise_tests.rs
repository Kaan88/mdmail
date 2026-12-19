use super::*;
use crate::assistant::config::{Actions, Settings};
use crate::assistant::history::ToolCall;
use crate::assistant::tools::fake::{self, TestHost};
use crate::assistant::tools::mail::{Login, Mail};
use crate::assistant::tools::{find, run_tool};
use crate::assistant::Cancel;
use crate::saved_searches::Saved;
use std::sync::{Arc, Mutex};

/// The fake logins with the local settings the organising tools change, kept in memory.
struct Local {
    mail: fake::TestMail,
    tags: Mutex<Vec<TagDef>>,
    saved: Mutex<Vec<Saved>>,
    trusted: Mutex<Vec<String>>,
    mutes: Mutex<Vec<(String, String, bool)>>,
}

impl Local {
    fn new(store: &fake::Store) -> Arc<Local> { Local::with(fake::mail(store, vec![])) }

    fn with(mail: fake::TestMail) -> Arc<Local> {
        let tags = vec![
            TagDef { id: "work".into(), label: "Work".into(), color: "blue".into() },
            TagDef { id: "work/clients".into(), label: "Clients".into(), color: "blue".into() },
            TagDef { id: "red".into(), label: "Red".into(), color: "red".into() },
        ];
        Arc::new(Local { mail, tags: Mutex::new(tags), saved: Mutex::default(),
            trusted: Mutex::new(vec!["ann@example.test".into()]), mutes: Mutex::default() })
    }
}

impl Mail for Local {
    fn logins(&self) -> Vec<Arc<Login>> { self.mail.logins() }
    fn tags(&self) -> Vec<TagDef> { self.tags.lock().unwrap().clone() }
    fn create_tag(&self, name: &str, color: &str) -> Result<String, String> { mail::new_tag(&mut self.tags.lock().unwrap(), name, color) }
    fn edit_tags(&self, edit: &mut dyn FnMut(&mut Vec<TagDef>) -> Result<String, String>) -> Result<String, String> {
        let mut tags = self.tags.lock().unwrap();
        let mut next = tags.clone();
        let done = edit(&mut next)?;
        *tags = next;
        Ok(done)
    }
    fn saved_searches(&self) -> Result<Vec<Saved>, String> { Ok(self.saved.lock().unwrap().clone()) }
    fn add_saved_search(&self, name: &str, query: &str) -> Result<(), String> {
        let mut saved = self.saved.lock().unwrap();
        *saved = crate::saved_searches::with_added(&saved, name, query)?;
        Ok(())
    }
    fn remove_saved_search(&self, id: &str) -> Result<bool, String> {
        let mut saved = self.saved.lock().unwrap();
        let before = saved.len();
        *saved = crate::saved_searches::with_removed(&saved, id);
        Ok(saved.len() != before)
    }
    fn trusted_senders(&self) -> Result<Vec<String>, String> { Ok(self.trusted.lock().unwrap().clone()) }
    fn trust_sender(&self, address: &str) -> Result<String, String> {
        self.trusted.lock().unwrap().push(address.into());
        Ok(format!("Images from {address} will load from now on."))
    }
    fn untrust_sender(&self, address: &str) -> Result<(), String> {
        self.trusted.lock().unwrap().retain(|a| a != address);
        Ok(())
    }
    fn mute_folder(&self, scope: &str, folder: &str, muted: bool) -> Result<(), String> {
        self.mutes.lock().unwrap().push((scope.into(), folder.into(), muted));
        Ok(())
    }
}

fn ctx(local: &Arc<Local>, host: &Arc<TestHost>, actions: Actions) -> Ctx {
    let settings = Settings { actions, ..Settings::default() };
    Ctx::new(&settings, host.clone(), local.clone(), Cancel::new())
}

fn call(ctx: &Ctx, name: &str, args: Value) -> Result<Outcome, String> {
    run_tool(&ToolCall { id: "c1".into(), name: name.into(), args, invalid: false }, ctx)
}

const SKIPPED: &str = "The user skipped this action. Don't do it again unless asked.";

#[test]
fn the_new_tools_are_registered_with_their_risks() {
    let risk = |n: &str| find(n).unwrap_or_else(|| panic!("{n}")).risk;
    for n in ["list_saved_searches", "list_trusted_senders"] { assert_eq!(risk(n), Risk::Read, "{n}"); }
    for n in ["rename_tag", "recolor_tag", "save_search", "untrust_sender", "save_message_as_template", "mute_folder", "subscribe_folder"] {
        assert_eq!(risk(n), Risk::Change, "{n}");
    }
    // deleting, emptying and trusting are always asked, even in Automatic mode
    for n in ["delete_tag", "delete_saved_search", "trust_sender", "empty_folder"] {
        assert_eq!(risk(n), Risk::Confirm, "{n}");
        assert!(find(n).unwrap().confirm_label.is_some(), "{n}");
    }
}

#[test]
fn tags_are_renamed_recoloured_and_deleted_by_name_or_key() {
    let local = Local::new(&fake::store());
    let host = Arc::new(TestHost::new(true));
    let auto = ctx(&local, &host, Actions::Auto);
    assert_eq!(call(&auto, "rename_tag", json!({"tag": "red", "name": "Urgent"})).unwrap().content, "Renamed the tag to Urgent.");
    assert_eq!(host.asked()[0].description, "Rename tag “Red” to “Urgent”");
    assert!(!host.asked()[0].always, "a rename runs at once in Automatic mode");
    // the key stays, so messages keep the tag
    assert_eq!(local.tags()[2], TagDef { id: "red".into(), label: "Urgent".into(), color: "red".into() });
    assert!(call(&auto, "rename_tag", json!({"tag": "Urgent", "name": "work"})).unwrap_err().contains("already there"));

    assert_eq!(call(&auto, "recolor_tag", json!({"tag": "Urgent", "color": "Green-Dark"})).unwrap().content, "Tag Urgent is now Green dark.");
    assert_eq!(local.tags()[2].color, "green-dark");
    assert_eq!(call(&auto, "recolor_tag", json!({"tag": "work", "color": "#3366FF"})).unwrap().content, "Tag Work is now #3366ff.");
    assert!(call(&auto, "recolor_tag", json!({"tag": "work", "color": "mauve"})).unwrap_err().contains("Unknown colour"));
    assert!(call(&auto, "recolor_tag", json!({"tag": "nope", "color": "red"})).unwrap_err().contains("No tag called"));

    // delete is always asked with the danger style; a skip keeps the tag
    let skip = Arc::new(TestHost::new(false));
    assert_eq!(call(&ctx(&local, &skip, Actions::Auto), "delete_tag", json!({"tag": "Urgent"})).unwrap().content, SKIPPED);
    let card = &skip.asked()[0];
    assert!(card.always && card.danger);
    assert_eq!(card.description, "Delete tag “Urgent”. Messages keep it, but it is no longer listed.");
    assert_eq!(card.confirm_label.as_deref(), Some("Delete tag"));
    assert_eq!(local.tags().len(), 3);
    // a tag with tags inside it is refused before the card
    assert!(call(&auto, "delete_tag", json!({"tag": "Work"})).unwrap_err().contains("inside it first"));
    assert_eq!(call(&auto, "delete_tag", json!({"tag": "Urgent"})).unwrap().content, "Tag deleted.");
    assert!(!local.tags().iter().any(|t| t.id == "red"));
    assert_eq!(call(&auto, "list_tags", json!({})).unwrap().content.matches("\"key\"").count(), 2);
}

#[test]
fn saved_searches_are_listed_created_and_deleted_after_asking() {
    let local = Local::new(&fake::store());
    let host = Arc::new(TestHost::new(true));
    let auto = ctx(&local, &host, Actions::Auto);
    assert_eq!(call(&auto, "list_saved_searches", json!({})).unwrap().content, "[]");
    assert!(call(&auto, "save_search", json!({"name": "Bills", "query": "from:bob subject:invoice"})).unwrap().content.starts_with("Saved."));
    assert_eq!(host.asked()[0].description, "Save search “Bills”: from:bob subject:invoice");
    assert!(call(&auto, "save_search", json!({"name": "Empty", "query": " "})).unwrap_err().contains("nothing to save"));
    // a folder name is no search scope: the search box would refuse it, so it is not saved
    assert!(call(&auto, "save_search", json!({"name": "Work", "query": "in:Work invoice"})).unwrap_err().contains("Unknown search scope"));
    let listed: Value = serde_json::from_str(&call(&auto, "list_saved_searches", json!({})).unwrap().content).unwrap();
    assert_eq!((listed[0]["name"].as_str(), listed[0]["query"].as_str()), (Some("Bills"), Some("from:bob subject:invoice")));

    let skip = Arc::new(TestHost::new(false));
    assert_eq!(call(&ctx(&local, &skip, Actions::Auto), "delete_saved_search", json!({"search": "bills"})).unwrap().content, SKIPPED);
    assert!(skip.asked()[0].always && skip.asked()[0].description.contains("“Bills”"));
    assert_eq!(local.saved_searches().unwrap().len(), 1);
    assert!(call(&auto, "delete_saved_search", json!({"search": "nope"})).unwrap_err().contains("No saved search"));
    assert_eq!(call(&auto, "delete_saved_search", json!({"search": listed[0]["id"]})).unwrap().content, "Saved search deleted.");
    assert!(local.saved_searches().unwrap().is_empty());
}

#[test]
fn trusting_a_sender_is_always_asked_and_untrusting_is_a_change() {
    let local = Local::new(&fake::store());
    let skip = Arc::new(TestHost::new(false));
    assert_eq!(call(&ctx(&local, &skip, Actions::Auto), "trust_sender", json!({"address": "Bob <Bob@Example.test>"})).unwrap().content, SKIPPED);
    let card = &skip.asked()[0];
    assert!(card.always, "trusting asks even in Automatic mode");
    assert_eq!(card.description, "Trust bob@example.test: remote images in their mail will load automatically.");
    assert_eq!(local.trusted_senders().unwrap(), ["ann@example.test"]);

    let host = Arc::new(TestHost::new(true));
    let auto = ctx(&local, &host, Actions::Auto);
    assert!(call(&auto, "trust_sender", json!({"address": "not an address"})).unwrap_err().contains("email address"));
    assert!(call(&auto, "trust_sender", json!({"address": "bob\u{202E}@example.test"})).unwrap_err().contains("hidden or invisible"));
    assert!(call(&auto, "trust_sender", json!({"address": "bo\u{200B}b@example.test"})).unwrap_err().contains("hidden or invisible"));
    let skip = Arc::new(TestHost::new(false));
    call(&ctx(&local, &skip, Actions::Auto), "trust_sender", json!({"address": "news@bücher.example"})).unwrap();
    let card = &skip.asked()[0];
    assert_eq!(card.description, "Trust news@xn--bcher-kva.example (written news@bücher.example): remote images in their mail will load automatically.");
    assert!(card.account.is_some(), "the card names the account");
    assert!(call(&auto, "trust_sender", json!({"address": "ann@example.test"})).unwrap_err().contains("already trusted"));
    assert!(call(&auto, "trust_sender", json!({"address": "bob@example.test"})).unwrap().content.contains("bob@example.test"));
    assert!(call(&auto, "list_trusted_senders", json!({})).unwrap().content.contains("bob@example.test"));
    assert_eq!(call(&auto, "untrust_sender", json!({"address": "ann@example.test"})).unwrap().content, "No longer trusted.");
    assert!(!host.asked().last().unwrap().always);
    assert_eq!(local.trusted_senders().unwrap(), ["bob@example.test"]);
    assert!(call(&auto, "untrust_sender", json!({"address": "carol@example.test"})).unwrap_err().contains("not a trusted sender"));
}

fn trash_store() -> fake::Store {
    let mut both = fake::email("T2", "trash", "Bob <bob@example.test>", "me@example.test", "Also in Inbox", "2026-11-21T08:00:00Z", "", &[]);
    both["mailboxIds"]["inbox"] = json!(true);
    fake::store()
        .mailbox("a", json!({"id": "junk", "name": "Junk", "role": "junk", "totalEmails": 0, "unreadEmails": 0}))
        .email("a", fake::email("T1", "trash", "Bob <bob@example.test>", "me@example.test", "Old offer", "2026-11-22T08:00:00Z", "", &[]))
        .email("a", both)
}

#[test]
fn emptying_trash_is_always_asked_and_deletes_only_mail_that_is_only_there() {
    let store = trash_store();
    let local = Local::new(&store);
    let skip = Arc::new(TestHost::new(false));
    assert_eq!(call(&ctx(&local, &skip, Actions::Auto), "empty_folder", json!({"folder": "Trash"})).unwrap().content, SKIPPED);
    let card = &skip.asked()[0];
    assert!(card.always && card.danger);
    assert_eq!(card.description, "Empty Ann Example/Trash: permanently delete 1 message. This cannot be undone. 1 message also filed in another folder is kept.");
    assert_eq!(card.confirm_label.as_deref(), Some("Delete for good"));
    let details = card.details.as_deref().unwrap();
    assert!(details.contains("Old offer") && !details.contains("Also in Inbox"), "{details}");
    assert!(store.calls("Email/set").is_empty());

    let host = Arc::new(TestHost::new(true));
    let auto = ctx(&local, &host, Actions::Auto);
    let done = call(&auto, "empty_folder", json!({"folder": "Trash"})).unwrap().content;
    assert_eq!(done, "Deleted 1 messages from Trash for good. 1 kept because they are also filed in another folder.");
    assert!(store.email_of("a", "T1").is_null());
    assert!(!store.email_of("a", "T2").is_null(), "a message also in the Inbox is kept");
    // other folders, and an empty Junk, are refused before any card
    let before = host.asked().len();
    assert!(call(&auto, "empty_folder", json!({"folder": "Inbox"})).unwrap_err().contains("Only a Trash or Junk folder"));
    assert!(call(&auto, "empty_folder", json!({"folder": "Junk"})).unwrap_err().contains("already empty"));
    // what is left in Trash is also in the Inbox: nothing would go
    assert!(call(&auto, "empty_folder", json!({"folder": "Trash"})).unwrap_err().contains("also filed in another folder"));
    assert_eq!(host.asked().len(), before);
    assert!(!store.email_of("a", "M1").is_null());
}

#[test]
fn folders_are_muted_and_unsubscribed() {
    let store = fake::store();
    let local = Local::new(&store);
    let host = Arc::new(TestHost::new(true));
    let auto = ctx(&local, &host, Actions::Auto);
    assert!(call(&auto, "mute_folder", json!({"folder": "Clients", "muted": true})).unwrap().content.starts_with("Muted."));
    assert_eq!(host.asked()[0].description, "Mute new-mail notifications for Ann Example/Inbox/Clients");
    let scope = local.mail.logins()[0].client.scoped("a").account_scope();
    assert_eq!(local.mutes.lock().unwrap().as_slice(), [(scope, "work".to_owned(), true)]);
    assert!(call(&auto, "mute_folder", json!({"folder": "Clients"})).unwrap_err().contains("muted"));
    assert!(call(&auto, "mute_folder", json!({"folder": "Trash", "muted": true})).unwrap_err().contains("never shows new-mail notifications"));

    assert!(call(&auto, "subscribe_folder", json!({"folder": "Clients", "subscribed": false})).unwrap().content.starts_with("Unsubscribed"));
    // Hide unsubscribed folders is off here, so the folder stays in the sidebar and the card says so
    assert_eq!(host.asked().last().unwrap().description, "Unsubscribe from Ann Example/Inbox/Clients (it stays in the sidebar; its mail is kept)");
    assert_eq!(store.calls("Mailbox/set").last().unwrap()["update"]["work"], json!({"isSubscribed": false}));
    assert_eq!(store.mailboxes("a").iter().find(|m| m["id"] == "work").unwrap()["isSubscribed"], false);
}

#[test]
fn a_template_needs_a_server_that_keeps_metadata() {
    let store = fake::store();
    let local = Local::new(&store);
    let host = Arc::new(TestHost::new(true));
    let err = call(&ctx(&local, &host, Actions::Auto), "save_message_as_template", json!({"id": fake::message("M1")})).unwrap_err();
    assert!(err.contains("cannot store templates"), "{err}");
    assert!(host.asked().is_empty());
    assert_eq!(template_name(&json!({}), "Re: Fwd: Lunch on Thursday").unwrap(), "Lunch on Thursday");
    assert_eq!(template_name(&json!({"name": " Weekly "}), "x").unwrap(), "Weekly");
}

#[test]
fn a_message_is_saved_as_a_template_in_the_inbox_metadata() {
    let store = fake::store();
    let mut client = store.client("a");
    client.caps.push("urn:ietf:params:jmap:metadata".into());
    let local = Local::with(fake::TestMail::new(vec![Login::with_id(fake::LOGIN, client)], vec![]));
    let host = Arc::new(TestHost::new(true));
    let done = call(&ctx(&local, &host, Actions::Auto), "save_message_as_template", json!({"id": fake::message("M1")})).unwrap();
    assert!(done.content.starts_with("Saved as template"), "{}", done.content);
    assert_eq!(host.asked()[0].description, "Save “Lunch on Thursday” as template “Lunch on Thursday”");
    let inbox = store.mailboxes("a").into_iter().find(|m| m["id"] == "inbox").unwrap();
    let saved = inbox["metadata"].to_string();
    assert!(saved.contains("Lunch on Thursday") && saved.contains("lunch on Thursday?"), "{saved}");
}
#[test]
fn trusting_refuses_a_forged_sender_and_flags_look_alike_addresses() {
    use crate::assistant::tools::{Approve, Host};
    struct Forged(TestHost);
    impl Host for Forged {
        fn approve(&self, text: &str, opts: Approve<'_>, signal: &Cancel) -> bool { self.0.approve(text, opts, signal) }
        fn sender_forged(&self, address: &str) -> bool { address == "bank@example.test" }
    }
    let local = Local::new(&fake::store());
    let host = Arc::new(Forged(TestHost::new(false)));
    let ctx = Ctx::new(&Settings { actions: Actions::Auto, ..Settings::default() }, host.clone(), local.clone(), Cancel::new());
    assert!(call(&ctx, "trust_sender", json!({"address": "bank@example.test"})).unwrap_err().contains("fails its sender check"));
    for hidden in ["bob\u{2028}@example.test", "bob\u{E0041}@example.test"] {
        assert!(call(&ctx, "trust_sender", json!({"address": hidden})).unwrap_err().contains("hidden or invisible"), "{hidden:?}");
    }
    call(&ctx, "trust_sender", json!({"address": "p\u{0430}ypal@example.test"})).unwrap();
    let card = &host.0.asked()[0];
    assert!(card.description.starts_with("Trust p[U+0430]ypal@example.test (written p\u{0430}ypal@example.test)"), "{}", card.description);
    assert!(card.description.contains("non-Latin letters before the @"), "{}", card.description);
}