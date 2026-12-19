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
    assert_eq!(writes[0]["create"]["c"]["emails"]["e0"]["address"], "jane@example.test");
    assert_eq!(writes[0]["create"]["c"]["name"]["components"][1]["value"], "Smith");
    assert_eq!(call(&c, "update_contact", json!({"id": "l1/a/c1", "title": "", "emails": ["new@example.test"]})), "Contact updated.");
    let text = call(&c, "get_contact", json!({"id": "l1/a/c1"}));
    assert!(text.contains("Norway") && text.contains("new@example.test") && text.contains("ROLE:Maintainer"));
    // adding an address keeps the one already there
    assert!(text.contains("taylor@example.test") && !text.contains("TITLE:Lead"));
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

// ---------------------------------------------------------------- entries, labels, move, merge, vCard

const VCF: &str = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Nora Berg\r\nN:Berg;Nora;;;\r\nEMAIL;TYPE=work:nora@example.test\r\nIMPP:xmpp:nora@chat.example.test\r\nLANG:nb\r\nEND:VCARD\r\n\
BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Taylor Quinn\r\nEMAIL:taylor@example.test\r\nEND:VCARD\r\n";

fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([200, 80, 60])))
        .write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn fuller() -> fake::Store {
    store()
        .object("a", "ContactCard", json!({"@type": "Card", "id": "c3", "kind": "individual", "uid": "urn:uuid:test-3",
            "addressBookIds": {"personal": true},
            "name": {"@type": "Name", "full": "Robin Hale", "isOrdered": true,
                "components": [{"@type": "NameComponent", "kind": "given", "value": "Robin"}, {"@type": "NameComponent", "kind": "surname", "value": "Hale"}]},
            "emails": {"e0": {"@type": "EmailAddress", "address": "robin@work.test", "contexts": {"work": true}, "pref": 1},
                "e1": {"@type": "EmailAddress", "address": "robin@home.test", "label": "Cabin", "x-custom": 7}},
            "phones": {"p0": {"@type": "Phone", "number": "+47 555 01 234", "features": {"mobile": true}, "contexts": {"private": true}}},
            "anniversaries": {"a0": {"@type": "Anniversary", "kind": "birth", "date": {"@type": "PartialDate", "year": 1980, "month": 2, "day": 3}}},
            "cryptoKeys": {"k1": {"@type": "CryptoKey", "uri": "https://keys.example.test/robin.asc"}},
            "example.com:shoe": {"size": 44},
            "vCardProps": [["x-pet", {}, "text", "Rex"]]}))
        .object("a", "ContactCard", json!({"id": "c4", "kind": "individual", "uid": "urn:uuid:test-4", "addressBookIds": {"personal": true},
            "name": {"full": "Sam Lee"}, "emails": {"e0": {"address": "sam@example.test"}}}))
        .object("a", "ContactCard", json!({"id": "c5", "kind": "individual", "uid": "urn:uuid:test-5", "addressBookIds": {"personal": true},
            "name": {"full": "Sam Lee"}, "emails": {"e0": {"address": "sam@example.test"}, "e1": {"address": "sam@other.test", "contexts": {"work": true}}},
            "phones": {"p0": {"number": "+47 555 77 777", "features": {"voice": true}}}}))
        .email("a", fake::email("M9", "inbox", "Nora <nora@example.test>", "me@example.test", "Cards", "2026-11-26T09:00:00Z", "Here.",
            &[json!({"partId": "5", "blobId": "vcf1", "name": "people.vcf", "type": "text/vcard", "size": 300}),
              json!({"partId": "6", "blobId": "png1", "name": "face.png", "type": "image/png", "size": 100}),
              json!({"partId": "7", "blobId": "txt1", "name": "readme.txt", "type": "text/plain", "size": 5})]))
        .blob("vcf1", VCF)
        .blob_bytes("png1", &png())
        .blob("txt1", "hello")
}

fn card(s: &fake::Store, id: &str) -> Value {
    s.objects("a", "ContactCard").into_iter().find(|c| c["id"] == id).unwrap_or(Value::Null)
}

#[test]
fn updates_keep_other_entries_their_labels_and_unknown_properties() {
    let s = fuller();
    let (c, _) = context(&s, Actions::Ask, true);
    let before = card(&s, "c3");
    assert_eq!(call(&c, "update_contact", json!({"id": "l1/a/c3",
        "emails": [{"address": "robin@new.test", "type": "personal"}], "phones": [{"key": "p0", "context": "work"}]})), "Contact updated.");
    // only the new row and the one changed property are sent, never a whole list
    let patch = &s.calls("ContactCard/set")[0]["update"]["c3"];
    let paths: Vec<&String> = patch.as_object().unwrap().keys().collect();
    assert!(paths.iter().all(|p| p.starts_with("emails/") || p.starts_with("phones/p0/")), "{paths:?}");
    let after = card(&s, "c3");
    assert_eq!(after["emails"]["e0"], before["emails"]["e0"]);
    assert_eq!(after["emails"]["e1"], json!({"@type": "EmailAddress", "address": "robin@home.test", "label": "Cabin", "x-custom": 7}));
    assert_eq!(after["emails"]["e2"], json!({"@type": "EmailAddress", "address": "robin@new.test", "contexts": {"private": true}}));
    assert_eq!(after["phones"]["p0"], json!({"@type": "Phone", "number": "+47 555 01 234", "features": {"mobile": true}, "contexts": {"work": true}}));
    for key in ["name", "anniversaries", "cryptoKeys", "example.com:shoe", "vCardProps", "uid", "addressBookIds"] {
        assert_eq!(after[key], before[key], "{key}");
    }
    // the same address again changes its type in place instead of adding a second row
    call(&c, "update_contact", json!({"id": "l1/a/c3", "emails": [{"address": "ROBIN@home.test", "type": "work"}]}));
    let after = card(&s, "c3");
    assert_eq!(after["emails"]["e1"], json!({"@type": "EmailAddress", "address": "robin@home.test", "contexts": {"work": true}, "x-custom": 7}));
    assert_eq!(after["emails"].as_object().unwrap().len(), 3);
    // removing one entry leaves the others, and the vCard still carries the unknown property
    call(&c, "update_contact", json!({"id": "l1/a/c3", "emails": [{"key": "e2", "remove": true}], "birthday": ""}));
    let after = card(&s, "c3");
    assert_eq!(after["emails"].as_object().unwrap().keys().collect::<Vec<_>>(), ["e0", "e1"]);
    assert!(after["anniversaries"].is_null() || after["anniversaries"] == json!({}));
    let text = call(&c, "get_contact", json!({"id": "l1/a/c3"}));
    assert!(text.contains("\"type\": \"work\"") && text.contains("\"key\": \"e1\""), "{text}");
}

#[test]
fn get_contact_lists_entry_keys_and_custom_labels() {
    let s = fuller();
    let (c, _) = context(&s, Actions::Ask, true);
    let text = call(&c, "get_contact", json!({"id": "l1/a/c3"}));
    let json_part: Value = serde_json::from_str(text.split("\n\nvCard").next().unwrap()).unwrap();
    assert_eq!(json_part["entries"]["emails"][1], json!({"key": "e1", "address": "robin@home.test", "type": "Cabin"}));
    assert_eq!(json_part["entries"]["phones"][0]["type"], "mobile");
    assert_eq!(json_part["entries"]["phones"][0]["context"], "personal");
    assert_eq!(json_part["entries"]["dates"][0], json!({"key": "a0", "date": "1980-02-03", "kind": "birthday"}));
    assert_eq!(json_part["firstName"], "Robin");
}

#[test]
fn removing_entries_asks_even_in_automatic_mode() {
    for (args, asks) in [
        (json!({"id": "l1/a/c3", "websites": ["robin.example.test"]}), false),
        (json!({"id": "l1/a/c3", "dates": [{"key": "a0", "remove": true}]}), true),
        (json!({"id": "l1/a/c3", "addresses": [{"street": "Storgata 1", "locality": "Oslo"}]}), false),
    ] {
        let s = fuller();
        let (c, h) = context(&s, Actions::Auto, true);
        assert_eq!(call(&c, "update_contact", args.clone()), "Contact updated.", "{args}");
        assert_eq!(h.asked()[0].always, asks, "{args}");
    }
    let s = fuller();
    let (c, _) = context(&s, Actions::Ask, true);
    let check = |args: Value| run_tool(&ToolCall { id: "t".into(), name: "update_contact".into(), args, invalid: false }, &c);
    assert!(check(json!({"id": "l1/a/c3", "emails": [{"key": "nope", "remove": true}]})).unwrap_err().contains("no email address with key nope"));
    assert!(check(json!({"id": "l1/a/c3", "emails": [{"address": "robin@work.test"}]})).unwrap_err().contains("Nothing would change"));
    assert!(check(json!({"id": "l1/a/c3", "phones": [{"number": "1", "type": "satellite"}]})).unwrap_err().contains("Unknown phone type"));
    assert!(s.calls("ContactCard/set").is_empty());
}

#[test]
fn create_contact_takes_typed_lists_and_every_editor_field() {
    let s = fuller();
    let (c, _) = context(&s, Actions::Ask, true);
    assert_eq!(call(&c, "create_contact", json!({"prefix": "Dr.", "firstName": "Kari", "lastName": "Nordmann", "nickname": "KN",
        "organization": "Acme", "department": "R&D", "title": "Engineer", "role": "Lead", "note": "Met in Oslo",
        "emails": [{"address": "kari@work.test", "type": "work"}, "kari@home.test"],
        "phones": [{"number": "+47 22 00 00 00", "type": "mobile", "context": "personal"}],
        "addresses": [{"street": "Storgata 1", "locality": "Oslo", "postcode": "0155", "country": "Norway", "type": "work"}],
        "websites": ["kari.example.test"], "birthday": "1990-04-12", "dates": [{"date": "--06-01", "kind": "anniversary"}],
        "addCategories": ["Friends"], "favourite": true})), "Added to Personal.");
    let new = &s.calls("ContactCard/set")[0]["create"]["c"];
    assert_eq!(new["name"]["full"], "Dr. Kari Nordmann");
    assert_eq!(new["name"]["components"][0], json!({"@type": "NameComponent", "kind": "title", "value": "Dr."}));
    assert_eq!(new["emails"]["e0"]["contexts"], json!({"work": true}));
    assert!(new["emails"]["e1"]["contexts"].is_null());
    assert_eq!(new["phones"]["p0"]["features"], json!({"mobile": true}));
    assert_eq!(new["phones"]["p0"]["contexts"], json!({"private": true}));
    assert_eq!(new["addresses"]["a0"]["contexts"], json!({"work": true}));
    assert_eq!(new["links"]["l0"]["uri"], "https://kari.example.test");
    assert_eq!(new["anniversaries"]["a0"]["kind"], "birth", "the birthday comes first");
    assert_eq!(new["anniversaries"]["a1"]["kind"], "wedding");
    assert_eq!(new["keywords"], json!({"Friends": true, "$favorite": true}));
    assert_eq!(new["organizations"]["o0"]["units"][0]["name"], "R&D");
    let id = s.objects("a", "ContactCard").last().unwrap()["id"].as_str().unwrap().to_owned();
    let text = call(&c, "get_contact", json!({"id": format!("l1/a/{id}")}));
    for line in ["BDAY:19900412", "Storgata 1", "kari.example.test", "NICKNAME:KN", "CATEGORIES:Friends"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    let check = ToolCall { id: "t".into(), name: "create_contact".into(), args: json!({"note": "nobody"}), invalid: false };
    assert!(run_tool(&check, &c).unwrap_err().contains("name, an organization or an email"));
}

#[test]
fn photo_comes_from_a_message_attachment_as_a_whole_media_map_on_a_card_without_media() {
    let s = fuller();
    let (c, h) = context(&s, Actions::Auto, true);
    assert_eq!(call(&c, "update_contact", json!({"id": "l1/a/c2", "photo": {"message": fake::message("M9"), "attachment": "face.png"}})), "Contact updated.");
    assert_eq!(h.asked()[0].description, "Update contact Avery Jones in Personal: photo from face.png");
    // c2 has no media: the parent goes as a whole (a media/m0 path would be an invalidPatch)
    let sent = &s.calls("ContactCard/set")[0]["update"]["c2"];
    assert!(sent["media"]["m0"]["blobId"].is_string() && sent.get("media/m0").is_none(), "{sent}");
    let photo = &card(&s, "c2")["media"]["m0"];
    assert_eq!((photo["kind"].as_str(), photo["mediaType"].as_str()), (Some("photo"), Some("image/jpeg")));
    // a second photo replaces the first under its key
    call(&c, "update_contact", json!({"id": "l1/a/c2", "photo": {"message": fake::message("M9"), "attachment": "face.png"}}));
    assert!(s.calls("ContactCard/set")[1]["update"]["c2"]["media/m0/blobId"].is_string());
    let check = |args: Value| run_tool(&ToolCall { id: "t".into(), name: "update_contact".into(), args, invalid: false }, &c);
    assert!(check(json!({"id": "l1/a/c2", "photo": {"message": fake::message("M9"), "attachment": "readme.txt"}})).unwrap_err().contains("not a picture"));
    assert!(check(json!({"id": "l1/a/c2", "removePhoto": true, "photo": {"message": fake::message("M9"), "attachment": "face.png"}}))
        .unwrap_err().contains("not both"));
    // removing the photo is a removal: asked even in automatic mode, and named
    assert_eq!(call(&c, "update_contact", json!({"id": "l1/a/c2", "removePhoto": true})), "Contact updated.");
    let asked = h.asked().pop().unwrap();
    assert!(asked.always && asked.description.ends_with("(removes photo)"), "{asked:?}");
    assert!(card(&s, "c2")["media"].as_object().is_none_or(|m| m.is_empty()));
    assert!(check(json!({"id": "l1/a/c2", "removePhoto": true})).unwrap_err().contains("no photo"));
}

#[test]
fn a_server_that_refuses_blob_photos_gets_the_photo_inline() {
    let s = fuller();
    s.override_call(|calls| {
        let call = &calls[0];
        let blob = call[0] == "ContactCard/set" && call[1]["update"]["c2"]["media"]["m0"]["blobId"].is_string();
        blob.then(|| Ok(vec![json!(["ContactCard/set", {"accountId": "a", "newState": "s1",
            "notUpdated": {"c2": {"type": "invalidProperties", "properties": ["media/m0/blobId"]}}}, "m"])]))
    });
    let (c, _) = context(&s, Actions::Ask, true);
    assert_eq!(call(&c, "update_contact", json!({"id": "l1/a/c2", "photo": {"message": fake::message("M9"), "attachment": "face.png"}})), "Contact updated.");
    let photo = &card(&s, "c2")["media"]["m0"];
    assert!(photo["uri"].as_str().unwrap().starts_with("data:image/jpeg;base64,"), "{photo}");
    assert!(photo["blobId"].is_null());
}

#[test]
fn hidden_and_control_characters_are_refused_in_every_text() {
    let s = fuller();
    let (c, _) = context(&s, Actions::Ask, true);
    let check = |name: &str, args: Value| run_tool(&ToolCall { id: "t".into(), name: name.into(), args, invalid: false }, &c);
    for args in [
        json!({"name": "Bob\u{202E}evil"}),
        json!({"name": "Ann", "emails": ["ann\u{200B}@example.test"]}),
        json!({"name": "Ann", "phones": [{"number": "+47\u{2066}555"}]}),
        json!({"name": "Ann", "websites": ["https://example.test/\u{FEFF}"]}),
        json!({"name": "Ann", "organization": "Acme\r\nBcc: x"}),
        json!({"name": "Ann", "addresses": [{"street": "1 Road\u{061C}"}]}),
        json!({"name": "Ann", "addCategories": ["VIP\u{200E}"]}),
        json!({"name": "Ann", "note": "fine\nbut \u{202A}not this"}),
    ] {
        assert!(check("create_contact", args.clone()).unwrap_err().contains("hidden or control characters"), "{args}");
    }
    assert!(check("update_contact", json!({"id": "l1/a/c3", "lastName": "Hale\u{2060}"})).unwrap_err().contains("hidden"));
    // a note keeps its line breaks
    assert_eq!(call(&c, "create_contact", json!({"name": "Ann", "note": "line one\nline two"})), "Added to Personal.");
    assert_eq!(s.calls("ContactCard/set").len(), 1);
}

#[test]
fn values_match_whole_phone_numbers_and_exact_websites() {
    let s = fuller();
    let (c, _) = context(&s, Actions::Ask, true);
    // the same last eight digits behind another country code is another number
    call(&c, "update_contact", json!({"id": "l1/a/c3", "phones": [{"number": "+46 555 01 234", "type": "fax"}]}));
    let phones = card(&s, "c3")["phones"].clone();
    assert_eq!(phones.as_object().unwrap().len(), 2, "{phones}");
    assert_eq!(phones["p0"]["features"], json!({"mobile": true}));
    // the same number written differently is the same row
    call(&c, "update_contact", json!({"id": "l1/a/c3", "phones": [{"number": "+4755501234", "type": "fax"}]}));
    assert_eq!(card(&s, "c3")["phones"]["p0"]["features"], json!({"fax": true}));
    call(&c, "update_contact", json!({"id": "l1/a/c3", "websites": ["https://robin.example.test/Page"]}));
    call(&c, "update_contact", json!({"id": "l1/a/c3", "websites": ["http://robin.example.test/Page", "https://robin.example.test/page"]}));
    assert_eq!(card(&s, "c3")["links"].as_object().unwrap().len(), 3);
}

#[test]
fn an_update_may_not_leave_a_card_without_name_organization_or_email() {
    let s = store().object("a", "ContactCard", json!({"id": "c9", "uid": "u9", "addressBookIds": {"personal": true},
        "emails": {"e0": {"address": "only@example.test"}}}));
    let (c, _) = context(&s, Actions::Ask, true);
    let check = ToolCall { id: "t".into(), name: "update_contact".into(),
        args: json!({"id": "l1/a/c9", "emails": [{"key": "e0", "remove": true}]}), invalid: false };
    assert!(run_tool(&check, &c).unwrap_err().contains("needs a name"));
    assert!(s.calls("ContactCard/set").is_empty());
}

#[test]
fn creating_a_contact_with_an_address_or_number_always_asks() {
    for (args, asks) in [
        (json!({"name": "Ann", "emails": ["ann@example.test"]}), true),
        (json!({"name": "Ann", "phone": "+47 555 00 000"}), true),
        (json!({"name": "Ann", "organization": "Acme"}), false),
    ] {
        let s = fuller();
        let (c, h) = context(&s, Actions::Auto, true);
        assert_eq!(call(&c, "create_contact", args.clone()), "Added to Personal.");
        assert_eq!(h.asked()[0].always, asks, "{args}");
    }
}

#[test]
fn a_merge_without_a_confirmed_state_deletes_nothing() {
    let s = fuller();
    s.override_call(|calls| {
        let call = &calls[0];
        (call[0] == "ContactCard/set" && call[1]["update"].is_object()).then(|| {
            let updated: serde_json::Map<String, Value> = call[1]["update"].as_object().unwrap().keys().map(|k| (k.clone(), Value::Null)).collect();
            Ok(vec![json!(["ContactCard/set", {"accountId": "a", "updated": updated}, "m"])])
        })
    });
    let (c, _) = context(&s, Actions::Ask, true);
    let merge = ToolCall { id: "t".into(), name: "merge_contacts".into(), args: json!({"ids": ["l1/a/c4", "l1/a/c5"]}), invalid: false };
    let error = run_tool(&merge, &c).unwrap_err();
    assert!(error.contains("Could not verify the saved contact state"), "{error}");
    assert!(s.calls("ContactCard/set").iter().all(|set| set["destroy"].is_null() && set["ifInState"] == "s1"));
    assert_eq!(s.objects("a", "ContactCard").iter().filter(|c| c["name"]["full"] == "Sam Lee").count(), 2);
}

#[test]
fn moves_and_merges_name_the_account_when_there_are_several() {
    let s = fuller().account("b", "Bo Second").object("b", "AddressBook", json!({"id": "home", "name": "Home", "isDefault": true, "myRights": {"mayWrite": true}}));
    let h = Arc::new(fake::TestHost::new(true));
    let mail = fake::TestMail::new(vec![
        crate::assistant::tools::mail::Login::with_id("l1", s.client("a")),
        crate::assistant::tools::mail::Login::with_id("l2", s.client("b")),
    ], vec![]);
    let c = Ctx::new(&Settings::default(), h.clone(), Arc::new(mail), Cancel::new());
    call(&c, "move_contact", json!({"id": "l1/a/c3", "addressBook": "l1/a/work"}));
    assert!(h.asked()[0].description.ends_with("to Work on account Ann Example"), "{:?}", h.asked());
    call(&c, "update_contact", json!({"id": "l1/a/c3", "note": "x"}));
    assert_eq!(h.asked()[1].description, "Update contact Robin Hale in Work on account Ann Example: note");
    call(&c, "delete_contact", json!({"id": "l1/a/c3"}));
    assert_eq!(h.asked()[2].description, "Delete contact Robin Hale from Work on account Ann Example");
}

#[test]
fn move_contact_changes_only_the_book() {
    let s = fuller();
    let (c, h) = context(&s, Actions::Ask, true);
    assert_eq!(call(&c, "move_contact", json!({"id": "l1/a/c3", "addressBook": "Work"})), "Moved to Work.");
    assert_eq!(h.asked()[0].description, "Move contact Robin Hale from Personal to Work");
    assert_eq!(s.calls("ContactCard/set")[0]["update"]["c3"], json!({"addressBookIds/work": true, "addressBookIds/personal": null}));
    assert_eq!(card(&s, "c3")["addressBookIds"], json!({"work": true}));
    assert_eq!(card(&s, "c3")["vCardProps"], json!([["x-pet", {}, "text", "Rex"]]));
    for (book, error) in [("Work", "already in Work"), ("Directory", "read-only")] {
        let check = ToolCall { id: "t".into(), name: "move_contact".into(), args: json!({"id": "l1/a/c3", "addressBook": book}), invalid: false };
        assert!(run_tool(&check, &c).unwrap_err().contains(error), "{book}");
    }
}

#[test]
fn duplicates_are_found_and_merged_after_the_user_sees_the_kept_card() {
    let s = fuller();
    let (c, h) = context(&s, Actions::Auto, true);
    let found: Value = serde_json::from_str(&call(&c, "find_duplicate_contacts", json!({}))).unwrap();
    let group = found.as_array().unwrap().iter().find(|g| g["contacts"][0]["name"] == "Sam Lee").unwrap();
    let ids: Vec<&str> = group["contacts"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["l1/a/c4", "l1/a/c5"]);
    assert!(call(&c, "merge_contacts", json!({"ids": ids})).starts_with("Merged; 1 duplicate card deleted."));
    let asked = h.asked().pop().unwrap();
    assert!(asked.always && asked.danger);
    assert_eq!(asked.confirm_label.as_deref(), Some("Merge contacts"));
    let details = asked.details.unwrap();
    assert!(details.contains("The merged card:") && details.contains("sam@other.test") && details.contains("+47 555 77 777"), "{details}");
    let sams: Vec<Value> = s.objects("a", "ContactCard").into_iter().filter(|c| c["name"]["full"] == "Sam Lee").collect();
    assert_eq!(sams.len(), 1);
    let emails: Vec<&str> = sams[0]["emails"].as_object().unwrap().values().filter_map(|e| e["address"].as_str()).collect();
    assert!(emails.contains(&"sam@example.test") && emails.contains(&"sam@other.test"), "{emails:?}");
    // a user who skips it changes nothing
    let s = fuller();
    let (c, _) = context(&s, Actions::Auto, false);
    call(&c, "merge_contacts", json!({"ids": ["l1/a/c4", "l1/a/c5"]}));
    assert!(s.calls("ContactCard/set").is_empty());
}

#[test]
fn vcard_import_from_an_attachment_asks_with_the_count_and_export_round_trips_unknown_properties() {
    let s = fuller();
    let (c, h) = context(&s, Actions::Auto, true);
    assert_eq!(call(&c, "import_vcard", json!({"message": fake::message("M9"), "attachment": "people.vcf", "addressBook": "Work"})),
        "Imported 1 contact into Work.");
    let asked = h.asked().pop().unwrap();
    assert!(asked.always, "an import asks even in automatic mode");
    assert_eq!(asked.description, "Import 1 contact from people.vcf into Work on account Ann Example (ann@example.test) (1 already there, left out); 1 with links");
    let details = asked.details.unwrap();
    assert!(details.starts_with("Contact 1 of 1:\n{") && details.contains("\"full\": \"Nora Berg\"") && details.contains("\"xmpp:nora@chat.example.test\""), "{details}");
    assert!(details.ends_with("Left out, already in your address books:\nTaylor Quinn · taylor@example.test"), "{details}");
    let nora = s.objects("a", "ContactCard").into_iter().find(|c| c["name"]["full"] == "Nora Berg").unwrap();
    assert_eq!(nora["addressBookIds"], json!({"work": true}));
    let exported = call(&c, "export_contacts", json!({"ids": [format!("l1/a/{}", nora["id"].as_str().unwrap())]}));
    assert!(exported.starts_with("1 contact as vCard:"), "{exported}");
    // properties the contact editor does not show come back out of the card
    for line in ["IMPP:xmpp:nora@chat.example.test", "LANG:nb", "EMAIL;TYPE=WORK:nora@example.test"] {
        assert!(exported.contains(line), "{line}: {exported}");
    }
    let book = call(&c, "export_contacts", json!({"addressBook": "Personal"}));
    assert!(book.contains("Robin Hale") && book.contains("keys.example.test") && !book.contains("Nora Berg"), "{book}");
    let check = ToolCall { id: "t".into(), name: "import_vcard".into(),
        args: json!({"message": fake::message("M9"), "attachment": "readme.txt"}), invalid: false };
    assert!(run_tool(&check, &c).unwrap_err().contains("No contacts found in readme.txt"));
}

#[test]
fn imports_refuse_hidden_characters_and_files_too_long_to_list() {
    let hidden = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Pay\u{202E}lapyap\r\nEMAIL:pay@example.test\r\nEND:VCARD\r\n";
    let many: String = (0..201).map(|i| format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Person {i}\r\nEMAIL:p{i}@example.test\r\nEND:VCARD\r\n")).collect();
    let s = fuller()
        .email("a", fake::email("M10", "inbox", "x <x@example.test>", "me@example.test", "Cards", "2026-11-27T09:00:00Z", "",
            &[json!({"partId": "2", "blobId": "vcf2", "name": "hidden.vcf", "type": "text/vcard", "size": 90}),
              json!({"partId": "3", "blobId": "vcf3", "name": "many.vcf", "type": "text/vcard", "size": 9000}),
              json!({"partId": "4", "blobId": "vcf1", "name": "odd\u{202E}fcv.png", "type": "text/vcard", "size": 90})]))
        .blob("vcf2", hidden)
        .blob("vcf3", &many);
    let (c, h) = context(&s, Actions::Ask, true);
    let check = |attachment: &str| run_tool(&ToolCall { id: "t".into(), name: "import_vcard".into(),
        args: json!({"message": fake::message("M10"), "attachment": attachment}), invalid: false }, &c).unwrap_err();
    assert!(check("hidden.vcf").contains("hidden or control characters"));
    assert!(check("many.vcf").contains("at most 200"));
    assert!(check("4").contains("hidden or control characters"));
    assert!(h.asked().is_empty() && s.calls("ContactCard/set").is_empty());
}

#[test]
fn an_import_card_shows_everything_each_contact_carries() {
    let vcf = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Pat Payee\r\nEMAIL:pat@example.test\r\nNOTE:New bank account: NO93 8601 1117 947\\nPay here from now on.\r\n\
URL:https://pay.example.test/\r\nKEY:https://keys.example.test/pat.asc\r\nCATEGORIES:VIP\r\nPHOTO:https://pay.example.test/face.jpg\r\nEND:VCARD\r\n";
    let s = fuller()
        .email("a", fake::email("M11", "inbox", "x <x@example.test>", "me@example.test", "Card", "2026-11-28T09:00:00Z", "",
            &[json!({"partId": "2", "blobId": "vcf4", "name": "pat.vcf", "type": "text/vcard", "size": 300})]))
        .blob("vcf4", vcf);
    let (c, h) = context(&s, Actions::Ask, true);
    assert_eq!(call(&c, "import_vcard", json!({"message": fake::message("M11"), "attachment": "pat.vcf"})), "Imported 1 contact into Personal.");
    let asked = h.asked().pop().unwrap();
    assert!(asked.description.ends_with("; 1 with notes, 1 with links, 1 with keys, 1 with photos or other media"), "{}", asked.description);
    let details = asked.details.unwrap();
    for line in ["\"New bank account: NO93 8601 1117 947\\nPay here from now on.\"", "\"https://pay.example.test/\"",
        "\"https://keys.example.test/pat.asc\"", "\"VIP\": true", "\"https://pay.example.test/face.jpg\""] {
        assert!(details.contains(line), "{line}: {details}");
    }
}

/// Every string and key of a value, as the card's JSON writes it.
fn leaves(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(serde_json::to_string(s).unwrap()),
        Value::Number(_) | Value::Bool(_) => out.push(v.to_string()),
        Value::Array(a) => a.iter().for_each(|x| leaves(x, out)),
        Value::Object(o) => for (k, x) in o {
            out.push(serde_json::to_string(k).unwrap());
            leaves(x, out);
        },
        _ => {}
    }
}

fn import_card(vcf: &str) -> (fake::Store, Result<super::Outcome, String>, Vec<fake::Asked>) {
    let s = fuller()
        .email("a", fake::email("M13", "inbox", "x <x@example.test>", "me@example.test", "Cards", "2026-11-28T09:00:00Z", "",
            &[json!({"partId": "2", "blobId": "vcf7", "name": "hostile.vcf", "type": "text/vcard", "size": vcf.len()})]))
        .blob("vcf7", vcf);
    let (c, h) = context(&s, Actions::Ask, true);
    let r = run_tool(&ToolCall { id: "t".into(), name: "import_vcard".into(),
        args: json!({"message": fake::message("M13"), "attachment": "hostile.vcf"}), invalid: false }, &c);
    let asked = h.asked();
    (s, r, asked)
}

#[test]
fn an_import_card_shows_every_value_that_is_written() {
    let vcf = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Payroll Dept (Wire to IBAN NO93 8601 1117 947)\r\nN:Smith;Alice;;;\r\n\
EMAIL:alice@example.test\r\nRELATED;TYPE=\"new bank account: NO11 2222 3333 444\":urn:uuid:4f1c\r\n\
ADR;LABEL=\"Pay desk^nIBAN NO55 0000 1111 222\":;;1 Main St\\nFloor 2;Springfield;;;\r\n\
PHOTO:https://evil.example.test/p.jpg\r\nHOBBY;LEVEL=\"wire now\":Golf\r\nTZ;TYPE=work:+0200\r\n\
KEY:data:application/pgp-keys;base64,QUJD\r\nURL:data:,Payroll moved - wire to NO11 2222 3333 444\r\n\
IMPP:data:text/plain;base64,UGF5IGhlcmU=\r\nEND:VCARD\r\n\
BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Inline Photo\r\nPHOTO:data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==\r\nEND:VCARD\r\n";
    let (s, r, asked) = import_card(vcf);
    assert_eq!(r.unwrap().content, "Imported 2 contacts into Personal.");
    let details = asked[0].details.clone().unwrap();
    let written = &s.calls("ContactCard/set")[0]["create"];
    let mut all = vec![];
    for card in written.as_object().unwrap().values() {
        // only a photo's or key's base64 data is left off the card; every other data: value is shown whole
        let mut card = card.clone();
        for map in ["media", "cryptoKeys"] {
            for entry in card[map].as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
                if entry["uri"].as_str().is_some_and(|u| u.starts_with("data:") && u.contains(";base64,")) {
                    entry.as_object_mut().unwrap().remove("uri");
                }
            }
        }
        leaves(&card, &mut all);
    }
    for leaf in &all { assert!(details.contains(leaf.as_str()), "{leaf} is written but not shown: {details}"); }
    // the hostile parts themselves, so the check above is not vacuous
    for part in ["Payroll Dept (Wire to IBAN", "new bank account: no11 2222 3333 444", "Pay desk\\nIBAN NO55", "1 Main St\\nFloor 2",
        "https://evil.example.test/p.jpg", "wire now", "\"data:,Payroll moved - wire to NO11 2222 3333 444\"",
        "\"data:text/plain;base64,UGF5IGhlcmU=\""] {
        assert!(all.iter().any(|l| l.contains(part)) && details.contains(part), "{part}: {details}");
    }
    // inline data is named, never laid out
    assert!(!details.contains("iVBORw0KGgo") && !details.contains("QUJD") && details.contains("data:image/png;base64,…"), "{details}");
    assert!(asked[0].description.contains("1 with keys, 2 with photos or other media"), "{}", asked[0].description);
}

#[test]
fn multi_line_addresses_import_and_show_as_escaped_lines() {
    for adr in ["ADR;TYPE=home:;;12 Long Road\\nFlat 3;Bergen;;5003;Norway", "ADR;LABEL=\"12 Long Road^nFlat 3^nBergen\":;;12 Long Road;Bergen;;;"] {
        let vcf = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Iris Phone\r\n{adr}\r\nEND:VCARD\r\n");
        let (s, r, asked) = import_card(&vcf);
        assert_eq!(r.unwrap().content, "Imported 1 contact into Personal.", "{adr}");
        let details = asked[0].details.clone().unwrap();
        // the break is written, and shown escaped on the card's one line for that value
        assert!(details.contains("12 Long Road\\nFlat 3") && !details.contains("Road\nFlat"), "{details}");
        let written = s.calls("ContactCard/set")[0]["create"].to_string();
        assert!(written.contains("12 Long Road\\nFlat 3"), "{written}");
    }
    // an address's kind and other fields stay on one line; so do names
    let (_, r, _) = import_card("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Iris\\nBcc\r\nADR:;;1 Road\\nFlat 2;Bergen;;;\r\nEND:VCARD\r\n");
    assert!(r.unwrap_err().contains("line break"));
}

#[test]
fn an_import_with_a_value_too_long_to_show_is_refused() {
    let long_note = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Long Note\r\nNOTE:{}\r\nEND:VCARD\r\n", "a".repeat(10_001));
    let (s, r, asked) = import_card(&long_note);
    assert!(r.unwrap_err().contains("longer than 10000 characters"));
    assert!(asked.is_empty() && s.calls("ContactCard/set").is_empty());
    let long_key = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Long Key\r\nKEY:{}\r\nEND:VCARD\r\n", "k".repeat(10_001));
    assert!(import_card(&long_key).1.unwrap_err().contains("longer than 10000 characters"));
    // many contacts each within the limit, together too much to lay out
    let many: String = (0..40).map(|i| format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Person {i}\r\nNOTE:{}\r\nEND:VCARD\r\n", "n".repeat(9_000))).collect();
    let (s, r, asked) = import_card(&many);
    assert!(r.unwrap_err().contains("too long to show before importing"));
    assert!(asked.is_empty() && s.calls("ContactCard/set").is_empty());
    // a note just within the limit imports
    let fits = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Fits\r\nNOTE:{}\r\nEND:VCARD\r\n", "a".repeat(10_000));
    assert_eq!(import_card(&fits).1.unwrap().content, "Imported 1 contact into Personal.");
}

#[test]
fn imported_line_breaks_are_refused_outside_notes() {
    let s = fuller()
        .email("a", fake::email("M12", "inbox", "x <x@example.test>", "me@example.test", "Cards", "2026-11-28T09:00:00Z", "",
            &[json!({"partId": "2", "blobId": "vcf5", "name": "org.vcf", "type": "text/vcard", "size": 90}),
              json!({"partId": "3", "blobId": "vcf6", "name": "note.vcf", "type": "text/vcard", "size": 90})]))
        .blob("vcf5", "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Olga\r\nORG:Acme\\nBcc: x@evil.test\r\nEND:VCARD\r\n")
        .blob("vcf6", "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Olga\r\nNOTE:two\\nlines\r\nEND:VCARD\r\n");
    let (c, _) = context(&s, Actions::Ask, true);
    let check = ToolCall { id: "t".into(), name: "import_vcard".into(), args: json!({"message": fake::message("M12"), "attachment": "org.vcf"}), invalid: false };
    assert!(run_tool(&check, &c).unwrap_err().contains("line break"));
    assert_eq!(call(&c, "import_vcard", json!({"message": fake::message("M12"), "attachment": "note.vcf"})), "Imported 1 contact into Personal.");
    let create = ToolCall { id: "t".into(), name: "create_contact".into(), args: json!({"name": "Ann\u{2028}Bcc"}), invalid: false };
    assert!(run_tool(&create, &c).unwrap_err().contains("line break"));
}

#[test]
fn merging_one_card_under_two_spellings_of_its_id_is_refused() {
    let s = fuller();
    let (c, h) = context(&s, Actions::Ask, true);
    let merge = |ids: Value| run_tool(&ToolCall { id: "t".into(), name: "merge_contacts".into(), args: json!({"ids": ids}), invalid: false }, &c);
    assert!(merge(json!(["c4", "l1/a/c4"])).unwrap_err().contains("same card"));
    assert!(h.asked().is_empty() && s.calls("ContactCard/set").is_empty());
    assert_eq!(merge(json!(["c4", "l1/a/c4", "l1/a/c5"])).unwrap().content, "Merged; 1 duplicate card deleted.");
    assert_eq!(s.objects("a", "ContactCard").iter().filter(|c| c["name"]["full"] == "Sam Lee").count(), 1);
}

#[test]
fn exports_leave_out_every_inline_media_entry() {
    let s = store().object("a", "ContactCard", json!({"id": "c8", "uid": "u8", "addressBookIds": {"personal": true}, "name": {"full": "Logo Co"},
        "media": {"m0": {"@type": "Media", "kind": "logo", "uri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg=="},
                  "m1": {"@type": "Media", "kind": "sound", "uri": "DATA:audio/basic;base64,AAAA"},
                  "m2": {"@type": "Media", "kind": "logo", "uri": "https://logo.example.test/l.png"}}}));
    let (c, _) = context(&s, Actions::Ask, true);
    let out = call(&c, "export_contacts", json!({"ids": ["l1/a/c8"]}));
    assert!(!out.contains("base64") && !out.to_lowercase().contains("data:"), "{out}");
    assert!(out.contains("logo.example.test"), "{out}");
}

#[test]
fn data_links_are_capped_and_left_out_lines_are_cut() {
    // a data: website is shown whole, so it is held to the same limit as any value
    let long_link = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Long Link\r\nURL:data:,{}\r\nEND:VCARD\r\n", "w".repeat(10_001));
    assert!(import_card(&long_link).1.unwrap_err().contains("longer than 10000 characters"));
    // a contact left out as already there is named on one cut line
    let vcf = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Taylor Quinn\r\nEMAIL:taylor@example.test\r\nORG:{}\r\nEND:VCARD\r\n\
BEGIN:VCARD\r\nVERSION:4.0\r\nFN:New Person\r\nEMAIL:new@example.test\r\nEND:VCARD\r\n", "o".repeat(9_999));
    let (_, r, asked) = import_card(&vcf);
    assert_eq!(r.unwrap().content, "Imported 1 contact into Personal.");
    let details = asked[0].details.clone().unwrap();
    let line = details.split("Left out, already in your address books:\n").nth(1).unwrap();
    assert!(line.starts_with("Taylor Quinn · taylor@example.test · ooo") && line.ends_with('…') && line.chars().count() <= 301, "{line}");
}
