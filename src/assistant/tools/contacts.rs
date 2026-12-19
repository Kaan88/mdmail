//! Address books and individual JSContact cards (5.8).
//!
//! Creating and changing a card goes through the contact editor's own model
//! ([`crate::contacts_x::build_card`] and [`crate::contacts_x::patch_contact`]): the tool turns its
//! arguments into the editor's form and rows, so an entry the call does not name keeps its key,
//! its type label and every property the editor does not show, and an update sends only the paths
//! that changed. Merging reuses the Duplicates view's planner, and import reuses its batch.
use super::mail::{check_set, str_arg, Target};
use super::{json as pretty, obj, records, str_, str_list, bool_, Ctx, Outcome, Risk, Tool};
use crate::contacts_x::{self as cx, Field, Form};
use serde_json::{json, Map, Value};

const CAP: &str = "urn:ietf:params:jmap:contacts";
const GET: &str = "ContactCard/get";
const SET: &str = "ContactCard/set";
/// The most duplicate groups and imported names one answer or card lists.
const MAX_LISTED: usize = 50;
/// The most contacts one import may create: every one is listed on the approval card.
const MAX_IMPORT: usize = 200;
/// The longest note export_contacts hands over whole.
const EXPORT_NOTE: usize = 300;

/// Refuse text that hides what it says: bidi and zero-width format characters (the reader's
/// link check uses the same list), other control characters, and a line break outside a note.
fn plain<'a>(name: &str, s: &'a str, multiline: bool) -> Result<&'a str, String> {
    if hidden(s, multiline) {
        return Err(format!("{name} has hidden or control characters{}. Give it as plain text.", if multiline { "" } else { " or a line break" }));
    }
    Ok(s)
}

fn hidden(s: &str, multiline: bool) -> bool {
    s.chars().any(|c| crate::ui::body_menu::is_format_char(c)
        || (c.is_control() && !(multiline && matches!(c, '\n' | '\r' | '\t')))
        // the Unicode line and paragraph separators break a line as well as CR and LF do
        || (!multiline && matches!(c, '\u{2028}' | '\u{2029}')))
}

/// " on account X" when more than one account has contacts, so a card names where it acts.
fn on_account(ctx: &Ctx, t: &Target) -> String {
    if records::targets(ctx, CAP).len() < 2 { return String::new(); }
    format!(" on account {}", super::mail::account_name(&t.client, &t.account))
}

fn entry_schemas() -> Map<String, Value> {
    let ctx_type = || str_("personal, work or other. Leave out to keep an entry's type (and its own label).");
    let key = || str_("update_contact only: the entry's key from get_contact, to change or remove that entry.");
    let remove = || bool_("update_contact only: remove this entry (give its key or its value).");
    let list = |description: &str, item: Value| json!({"type": "array", "description": description, "items": item});
    let mut m = Map::new();
    m.insert("emails".into(), list(
        "Email addresses. An entry not listed is kept. A plain string adds that address.",
        json!({"type": "object", "properties": {"address": str_(""), "type": ctx_type(), "key": key(), "remove": remove()}})));
    m.insert("phones".into(), list(
        "Phone numbers. An entry not listed is kept. A plain string adds that number.",
        json!({"type": "object", "properties": {"number": str_(""),
            "type": str_("phone, mobile, fax, pager, text, video or main. Leave out to keep it."),
            "context": str_("any, personal or work."), "key": key(), "remove": remove()}})));
    m.insert("addresses".into(), list(
        "Postal addresses. An entry not listed is kept; to change one, give its key and only the parts to change.",
        json!({"type": "object", "properties": {"street": str_(""), "locality": str_("City or town."), "region": str_(""),
            "postcode": str_(""), "country": str_(""), "type": ctx_type(), "key": key(), "remove": remove()}})));
    m.insert("websites".into(), list(
        "Websites. An entry not listed is kept. A plain string adds that address.",
        json!({"type": "object", "properties": {"url": str_(""), "type": ctx_type(), "key": key(), "remove": remove()}})));
    m.insert("dates".into(), list(
        "Birthday and other dates. An entry not listed is kept.",
        json!({"type": "object", "properties": {"date": str_("YYYY-MM-DD, or --MM-DD without a year."),
            "kind": str_("birthday, anniversary, death or other."), "key": key(), "remove": remove()}})));
    m
}

fn card_schema(create: bool) -> Value {
    let mut p = Map::new();
    if create {
        p.insert("addressBook".into(), str_("Address book name or id, optional."));
    } else {
        p.insert("id".into(), str_("Contact id returned by search_contacts."));
    }
    p.insert("name".into(), str_("Full name; split into first and last name. Use the parts below for more control."));
    for part in ["prefix", "firstName", "middleName", "lastName", "suffix", "nickname", "organization", "department", "title", "role", "note"] {
        p.insert(part.into(), str_(if create { "" } else { "Empty text removes it." }));
    }
    p.insert("birthday".into(), str_(if create { "YYYY-MM-DD or --MM-DD." } else { "YYYY-MM-DD or --MM-DD; empty text removes it." }));
    p.extend(entry_schemas());
    p.insert("addCategories".into(), str_list(""));
    if !create { p.insert("removeCategories".into(), str_list("")); }
    p.insert("favourite".into(), bool_(""));
    p.insert("photo".into(), json!({"type": "object", "description": "Set the photo from a picture attached to a message.",
        "properties": {"message": super::mail::ref_schema(), "attachment": str_("Attachment file name, or its part name.")},
        "required": ["message", "attachment"]}));
    if create {
        p.insert("email".into(), str_("One email address (shorthand for emails)."));
        p.insert("phone".into(), str_("One phone number (shorthand for phones)."));
    } else {
        p.insert("removePhoto".into(), bool_(""));
    }
    obj(Value::Object(p), if create { &[] } else { &["id"] })
}

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let id = || str_("Contact id returned by search_contacts.");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, risk: Risk::Read, describe: None,
        details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let change = |name, description, parameters, describe, run| Tool {
        risk: Risk::Change, describe: Some(describe),
        ..read(name, description, parameters, run)
    };
    vec![
        read("list_address_books", "List address books.", obj(json!({}), &[]), list_books),
        read("search_contacts", "Find contacts by name, address or company. Returns ids for get_contact/update_contact.",
            obj(json!({"query": p()}), &["query"]), search),
        read("get_contact", "Get one contact: its fields, each email, phone, address, website and date with its key and type, and its full vCard.",
            obj(json!({"id": id()}), &["id"]), get),
        Tool {
            details: Some(|a| Some(super::json(&a["_set"]["create"]["c"]))),
            ..change("create_contact", "Add a contact. Give a name, an organization or an email address.",
                card_schema(true), describe_create, create)
        },
        Tool {
            details: Some(|a| Some(super::json(&a["_set"]["update"]))),
            ..change("update_contact", "Change a contact. Give only what changes: other fields, entries and their type labels are kept. \
                In emails, phones, addresses, websites and dates, an entry with a key (from get_contact) or the same value is changed, \
                one with remove: true is removed, any other is added. The user is always asked before an entry is removed.",
                card_schema(false), describe_update, update)
        },
        change("move_contact", "Move a contact to another address book of the same account.",
            obj(json!({"id": id(), "addressBook": str_("Destination address book name or id.")}), &["id", "addressBook"]),
            describe_move, moved),
        read("find_duplicate_contacts", "Find contacts that look like duplicates (same name, email or phone), as the Duplicates view does. Returns groups of ids for merge_contacts.",
            obj(json!({}), &[]), duplicates),
        Tool {
            risk: Risk::Confirm, describe: Some(describe_merge),
            details: Some(|a| a["_details"].as_str().map(str::to_owned)),
            confirm_label: Some(|_| Some("Merge contacts".into())),
            ..read("merge_contacts", "Merge duplicate contacts into one card, as the Duplicates view does: every email, phone and other detail is kept on one card and the others are deleted. The user is always asked first and sees the merged card.",
                obj(json!({"ids": str_list("Two or more contact ids from the same account."),
                    "keepNameFrom": str_("When the names differ: the id of the contact whose name to keep.")}), &["ids"]), merge)
        },
        Tool {
            details: Some(|a| a["_details"].as_str().map(str::to_owned)),
            // a file of many contacts is written in several requests
            timeout_ms: Some(120_000),
            ..change("import_vcard", "Import the contacts in a vCard (.vcf) file attached to a message. The user is always asked first and sees how many.",
                obj(json!({"message": super::mail::ref_schema(), "attachment": str_("Attachment file name, or its part name."),
                    "addressBook": str_("Address book name or id, optional."),
                    "skipDuplicates": bool_("Leave out contacts already in your address books (default true).")}), &["message", "attachment"]),
                describe_import, import)
        },
        read("export_contacts", "Contacts as vCard text, for the user to copy or for a message. Give contact ids or an address book. Photos are left out and long notes are cut.",
            obj(json!({"ids": str_list("Contact ids."), "addressBook": str_("Address book name or id: all its contacts.")}), &[]), export),
        Tool {
            risk: Risk::Confirm, describe: Some(describe_delete),
            confirm_label: Some(|_| Some("Delete contact".into())),
            ..read("delete_contact", "Delete a contact. The user is always asked first.", obj(json!({"id": id()}), &["id"]), delete)
        },
    ]
}

fn books(t: &Target, c: &Ctx) -> Result<Vec<Value>, String> {
    t.get(c, "AddressBook/get", json!({"ids": null, "properties": ["id", "name", "isDefault", "myRights"]}))
}

fn read_only(t: &Target, book: &Value) -> bool {
    records::is_read_only(t) || book["myRights"]["mayWrite"] == false
        || (book["myRights"].is_object() && book["myRights"]["mayWrite"] != true)
}

fn list_books(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let mut out = vec![];
    for t in records::targets(ctx, CAP) {
        out.extend(books(&t, ctx)?.into_iter().map(|b| json!({
            "id": records::id(&t, str_arg(&b, "id")), "name": b["name"], "readOnly": read_only(&t, &b), "remote": true
        })));
    }
    Ok(Outcome::ok(pretty(&json!(out))))
}

/// A book by name or id; `writable` leaves out books that cannot take changes.
fn book_choice_in(ctx: &Ctx, spec: Option<&str>, writable: bool) -> Result<(Target, Value), String> {
    let mut found = None;
    for t in records::targets(ctx, CAP) {
        if spec.is_some_and(|id| id.contains('/') && records::local_id(&t, id).is_none()) { continue; }
        let mut list = books(&t, ctx)?;
        list.retain(|b| (!writable || !read_only(&t, b)) && b["id"].is_string());
        let Some(spec) = spec else {
            if let Some(book) = list.iter().find(|b| b["isDefault"] == true).or(list.first()) {
                return Ok((t, book.clone()));
            }
            continue;
        };
        let mut matches = list.into_iter().filter(|b| records::local_id(&t, spec) == b["id"].as_str()
            || (!spec.contains('/') && str_arg(b, "name").eq_ignore_ascii_case(spec)));
        if let Some(book) = matches.next() {
            if found.is_some() || matches.next().is_some() {
                return Err("More than one address book matches. Use its full id from list_address_books.".into());
            }
            found = Some((t, book));
        }
    }
    found.ok_or_else(|| match (spec, writable) {
        (Some(_), true) => "That address book could not be found or is read-only. Use list_address_books to choose a writable book.".into(),
        (Some(_), false) => "That address book could not be found. Use list_address_books.".into(),
        (None, _) => "No address book can take changes.".into(),
    })
}

fn book_choice(ctx: &Ctx, spec: Option<&str>) -> Result<(Target, Value), String> {
    book_choice_in(ctx, spec, true)
}

/// The optional `addressBook` argument: absent, or a name that is not blank.
fn destination(a: &Value) -> Result<Option<&str>, String> {
    let destination = a.get("addressBook").map(|_| read_string(a, "addressBook")).transpose()?.map(str::trim);
    if destination == Some("") { return Err("Give a destination address book or omit the field.".into()); }
    Ok(destination)
}

fn belongs(card: &Value, book: &Value) -> bool {
    card["addressBookIds"][str_arg(book, "id")] == true
}

fn book_name<'a>(books: &'a [Value], card: &Value) -> &'a str {
    books.iter().find(|b| belongs(card, b)).map_or("", |b| str_arg(b, "name"))
}

fn editable(t: &Target, ctx: &Ctx, card: &Value) -> Result<String, String> {
    books(t, ctx)?.into_iter().find(|b| belongs(card, b) && !read_only(t, b))
        .map(|b| str_arg(&b, "name").to_owned())
        .ok_or_else(|| "This card is in an address book that cannot take changes.".into())
}

fn cards(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    records::rows(t, ctx, "ContactCard/query", GET, json!({}))
}

fn values<'a>(card: &'a Value, key: &str, field: &str) -> Vec<&'a str> {
    card[key].as_object().into_iter().flat_map(|m| m.values()).filter_map(|v| v[field].as_str()).collect()
}

fn summary(t: &Target, card: &Value, books: &[Value], short: bool, redactor: &super::super::redact::Redactor) -> Value {
    let note = values(card, "notes", "note").join("\n");
    let note = redactor.outgoing_text(&note);
    let note = if short { super::super::redact::safe_prefix(&note, 300) } else { &note };
    let title = card["titles"].as_object().into_iter().flat_map(|m| m.values())
        .find(|v| v["kind"] != "role").map_or("", |v| str_arg(v, "name"));
    json!({
        "id": records::id(t, str_arg(card, "id")), "name": crate::contacts::display_name(card),
        "emails": values(card, "emails", "address"), "phones": values(card, "phones", "number"),
        "organization": values(card, "organizations", "name").join(", "), "title": title,
        "note": note, "addressBook": book_name(books, card)
    })
}

fn group(c: &Value) -> bool { c["kind"] == "group" || c["members"].is_object() }

fn search(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let redactor = ctx.settings.provider_redactor();
    let words = str_arg(a, "query").trim().to_lowercase();
    let mut results = vec![];
    for t in records::targets(ctx, CAP) {
        let books = books(&t, ctx)?;
        for card in cards(&t, ctx)?.into_iter().filter(|c| !group(c)) {
            let name = crate::contacts::display_name(&card);
            if std::iter::once(name.as_str()).chain(values(&card, "emails", "address"))
                .chain(values(&card, "organizations", "name")).any(|s| s.to_lowercase().contains(&words)) {
                results.push(summary(&t, &card, &books, true, &redactor));
                if results.len() == 50 { return Ok(Outcome::ok(pretty(&json!(results)))); }
            }
        }
    }
    Ok(Outcome::ok(if results.is_empty() { "No contacts found.".into() } else { pretty(&json!(results)) }))
}

fn lookup(ctx: &Ctx, spec: &str) -> Result<(Target, Value, Value), String> {
    let mut found = None;
    for t in records::targets(ctx, CAP) {
        let Some(id) = records::local_id(&t, spec) else { continue };
        let reply = t.request(ctx, GET, json!({"ids": [id]}))?;
        if let Some(v) = reply["list"].as_array().and_then(|list| list.iter().find(|c| c["id"] == id && !group(c))) {
            if found.is_some() { return Err("More than one contact has that id. Use its full id from search_contacts.".into()); }
            found = Some((t, v.clone(), reply["state"].clone()));
        }
    }
    found.ok_or_else(|| format!("No contact with id {spec}. Use search_contacts."))
}

// ---------------------------------------------------------------- entries and their types

const CONTEXT_TYPES: [&str; 3] = ["personal", "work", "other"];
const PHONE_TYPES: [&str; 7] = ["phone", "mobile", "fax", "pager", "text", "video", "main"];
const PHONE_CONTEXTS: [&str; 3] = ["any", "personal", "work"];
const DATE_KINDS: [&str; 4] = ["birthday", "anniversary", "death", "other"];

fn type_index(value: &str, names: &[&str], aliases: &[(&str, usize)], what: &str) -> Result<i32, String> {
    let v = value.trim().to_lowercase();
    names.iter().position(|n| *n == v).or_else(|| aliases.iter().find(|(a, _)| *a == v).map(|(_, i)| *i))
        .map(|i| i as i32)
        .ok_or_else(|| format!("Unknown {what} \"{value}\". Use {}.", names.join(", ")))
}

fn context_kind(v: &str) -> Result<i32, String> {
    type_index(v, &CONTEXT_TYPES, &[("home", 0), ("private", 0)], "type")
}

/// The type the editor shows: its fixed choice, or the entry's own label.
fn shown_type<'a>(f: &'a Field, names: &[&'a str]) -> &'a str {
    match &f.label {
        Some(label) if f.kind as usize == names.len() => label,
        _ => names.get(f.kind as usize).copied().unwrap_or(""),
    }
}

/// The entries `get_contact` lists, with the keys `update_contact` takes.
fn entry_details(card: &Value) -> Value {
    let mut out = Map::new();
    for f in cx::fields_of(card) {
        let key = f.key.clone().unwrap_or_default();
        let (list, entry) = match f.section.as_str() {
            "email" => ("emails", json!({"key": key, "address": f.a, "type": shown_type(&f, &CONTEXT_TYPES)})),
            "phone" => ("phones", json!({"key": key, "number": f.a, "type": shown_type(&f, &PHONE_TYPES),
                "context": PHONE_CONTEXTS.get(f.kind2 as usize).copied().unwrap_or("any")})),
            "address" => ("addresses", json!({"key": key, "street": f.a, "locality": f.b, "region": f.c, "postcode": f.d,
                "country": f.e, "type": shown_type(&f, &CONTEXT_TYPES)})),
            "url" => ("websites", json!({"key": key, "url": f.a, "type": shown_type(&f, &CONTEXT_TYPES)})),
            "date" => ("dates", json!({"key": key, "date": f.a, "kind": DATE_KINDS.get(f.kind as usize).copied().unwrap_or("other")})),
            _ => continue,
        };
        out.entry(list).or_insert_with(|| json!([])).as_array_mut().unwrap().push(entry);
    }
    Value::Object(out)
}

/// One section of the arguments: its list argument, the editor's section and the item's value.
struct Section { arg: &'static str, section: &'static str, value: &'static str, noun: &'static str }

const SECTIONS: [Section; 5] = [
    Section { arg: "emails", section: "email", value: "address", noun: "email address" },
    Section { arg: "phones", section: "phone", value: "number", noun: "phone number" },
    Section { arg: "addresses", section: "address", value: "", noun: "address" },
    Section { arg: "websites", section: "url", value: "url", noun: "website" },
    Section { arg: "dates", section: "date", value: "date", noun: "date" },
];

/// A website as the editor stores it: https:// added when it has no scheme, nothing else changed.
fn web(url: &str) -> String {
    let u = url.trim();
    if u.contains("://") || u.starts_with("mailto:") { u.to_owned() } else { format!("https://{u}") }
}

/// Whether an existing row holds the value an item names (no key given).
fn same_value(s: &Section, f: &Field, value: &str, kind: Option<i32>) -> bool {
    match s.section {
        "email" => f.a.trim().eq_ignore_ascii_case(value),
        // the whole dial string, as merging compares it, never only its last digits
        "phone" => match (crate::contact_merge::normalized_phone(value), crate::contact_merge::normalized_phone(&f.a)) {
            (Some(a), Some(b)) => a == b,
            _ => f.a.trim() == value,
        },
        "url" => web(&f.a) == web(value),
        // a birthday or a date of death is one per card; other dates match on kind and day
        "date" => match kind {
            Some(k @ (0 | 2)) => f.kind == k,
            Some(k) => f.kind == k && f.a.trim() == value,
            None => f.a.trim() == value,
        },
        _ => false,
    }
}

fn item_text<'a>(item: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match item.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(plain(name, s, false)?.trim())),
        Some(_) => Err(format!("Give {name} as text.")),
    }
}

/// Apply the items of one section to the editor's rows. Rows the items do not name stay as they
/// are, so their keys, labels and unknown properties are written back untouched.
fn apply_section(s: &Section, items: &[Value], fields: &mut Vec<Field>, create: bool, removed: &mut Vec<String>) -> Result<(), String> {
    for raw in items {
        let item = match raw {
            Value::String(text) if !s.value.is_empty() => json!({s.value: text}),
            Value::Object(_) => raw.clone(),
            _ => return Err(format!("Give each entry of {} as an object.", s.arg)),
        };
        let key = item_text(&item, "key")?.filter(|k| !k.is_empty());
        let remove = item["remove"] == true;
        if create && (key.is_some() || remove) { return Err("key and remove apply only to update_contact.".into()); }
        let value = if s.value.is_empty() { None } else { item_text(&item, s.value)?.filter(|v| !v.is_empty()) };
        let kind = match s.section {
            "date" => item_text(&item, "kind")?.map(|k| type_index(k, &DATE_KINDS, &[("birth", 0), ("wedding", 1)], "date kind")).transpose()?,
            "phone" => item_text(&item, "type")?.map(|k| type_index(k, &PHONE_TYPES,
                &[("voice", 0), ("landline", 0), ("cell", 1), ("sms", 4), ("main-number", 6)], "phone type")).transpose()?,
            _ => item_text(&item, "type")?.map(context_kind).transpose()?,
        };
        let at = if let Some(key) = key {
            Some(fields.iter().position(|f| f.section == s.section && f.key.as_deref() == Some(key))
                .ok_or_else(|| format!("This contact has no {} with key {key}. Use get_contact.", s.noun))?)
        } else if let Some(value) = value {
            fields.iter().position(|f| f.section == s.section && same_value(s, f, value, kind))
        } else { None };
        if remove {
            let at = at.ok_or_else(|| format!("Give the key or the value of the {} to remove.", s.noun))?;
            let f = fields.remove(at);
            let parts: Vec<&str> = [&f.a, &f.b, &f.c, &f.d, &f.e].into_iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
            let shown = if parts.is_empty() { f.key.clone().unwrap_or_default() } else { parts.join(", ") };
            removed.push(format!("{} {shown}", s.noun));
            continue;
        }
        let mut f = at.map(|i| fields[i].clone()).unwrap_or_else(|| Field {
            section: s.section.into(),
            // a new entry without a type has none (no work/personal context), a phone is a phone
            kind: match s.section { "email" | "address" | "url" => 2, "date" => 3, _ => 0 },
            ..Default::default()
        });
        // a row found by its value keeps the value as stored (an address in other capitals)
        if let Some(value) = value.filter(|_| key.is_some() || at.is_none() || s.section == "date") { f.a = value.to_owned(); }
        if let Some(kind) = kind { f.kind = kind; }
        if s.section == "phone" {
            if let Some(context) = item_text(&item, "context")? {
                f.kind2 = type_index(context, &PHONE_CONTEXTS, &[("home", 1), ("private", 1), ("", 0)], "phone context")?;
            }
        }
        if s.section == "address" {
            for (part, slot) in [("street", &mut f.a), ("locality", &mut f.b), ("region", &mut f.c), ("postcode", &mut f.d), ("country", &mut f.e)] {
                if let Some(text) = item_text(&item, part)? { *slot = text.to_owned(); }
            }
            if [&f.a, &f.b, &f.c, &f.d, &f.e].iter().all(|p| p.trim().is_empty()) {
                return Err("Give at least one part of the address, or remove: true to remove it.".into());
            }
        } else if f.a.trim().is_empty() {
            return Err(format!("Give the {} ({}).", s.noun, s.value));
        }
        match at { Some(i) => fields[i] = f, None => fields.push(f) }
    }
    Ok(())
}

fn read_string<'a>(a: &'a Value, name: &str) -> Result<&'a str, String> {
    plain(name, a[name].as_str().ok_or_else(|| format!("Give {name} as text."))?, false)
}

fn read_note<'a>(a: &'a Value, name: &str) -> Result<&'a str, String> {
    plain(name, a[name].as_str().ok_or_else(|| format!("Give {name} as text."))?, true)
}

fn read_list<'a>(a: &'a Value, name: &str) -> Result<Vec<&'a str>, String> {
    let Some(values) = a.get(name) else { return Ok(vec![]); };
    let list: Vec<&str> = values.as_array().and_then(|v| v.iter().map(Value::as_str).collect())
        .ok_or_else(|| format!("Give {name} as a list of strings."))?;
    list.into_iter().map(|s| plain(name, s, false)).collect()
}

/// The call's arguments applied to the editor's form and rows; the entries removed.
fn apply_args(a: &Value, form: &mut Form, fields: &mut Vec<Field>, create: bool) -> Result<Vec<String>, String> {
    if a.get("name").is_some() {
        let name = read_string(a, "name")?.trim();
        if name.is_empty() { return Err("Give the contact a name.".into()); }
        let (given, surname) = name.rsplit_once(char::is_whitespace).unwrap_or((name, ""));
        form.given = given.trim().to_owned();
        form.surname = surname.trim().to_owned();
        form.middle.clear();
    }
    for (arg, slot) in [("prefix", &mut form.prefix), ("firstName", &mut form.given), ("middleName", &mut form.middle),
        ("lastName", &mut form.surname), ("suffix", &mut form.suffix), ("nickname", &mut form.nickname),
        ("organization", &mut form.org), ("department", &mut form.dept), ("title", &mut form.job_title),
        ("role", &mut form.role), ("note", &mut form.notes)] {
        if a.get(arg).is_some() { *slot = if arg == "note" { read_note(a, arg)? } else { read_string(a, arg)? }.trim().to_owned(); }
    }
    for (arg, on) in [("addCategories", true), ("removeCategories", false)] {
        for name in read_list(a, arg)?.into_iter().map(str::trim).filter(|n| !n.is_empty()) {
            form.category_changes.push((name.to_owned(), on));
        }
    }
    let mut removed = vec![];
    for s in &SECTIONS {
        let mut items = match a.get(s.arg) {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(items)) => items.clone(),
            Some(_) => return Err(format!("Give {} as a list.", s.arg)),
        };
        // the shorthands: one email or phone on create, the birthday everywhere
        let single = match s.arg { "emails" if create => "email", "phones" if create => "phone", _ => "" };
        if !single.is_empty() && a.get(single).is_some() {
            let text = read_string(a, single)?.trim();
            if !text.is_empty() { items.insert(0, json!(text)); }
        }
        if s.arg == "dates" && a.get("birthday").is_some() {
            let date = read_string(a, "birthday")?.trim();
            let existing = fields.iter().any(|f| f.section == "date" && f.kind == 0);
            if !date.is_empty() { items.insert(0, json!({"date": date, "kind": "birthday"})); }
            else if existing { items.insert(0, json!({"kind": "birthday", "remove": true, "date": ""})); }
        }
        if s.arg == "dates" {
            // a birthday to remove is found by its kind
            for item in items.iter_mut().filter(|i| i["remove"] == true && i["key"].is_null() && i["kind"].is_string()
                && i["date"].as_str().is_none_or(str::is_empty)) {
                let kind = type_index(str_arg(item, "kind"), &DATE_KINDS, &[("birth", 0), ("wedding", 1)], "date kind")?;
                if let Some(f) = fields.iter().find(|f| f.section == "date" && f.kind == kind) {
                    item["key"] = json!(f.key);
                }
            }
        }
        apply_section(s, &items, fields, create, &mut removed)?;
    }
    Ok(removed)
}

/// `favourite`: the star on the card, kept apart from the categories.
fn apply_favourite(a: &Value, orig: &Value, card: &mut Map<String, Value>) -> Result<(), String> {
    let Some(on) = a.get("favourite") else { return Ok(()) };
    let on = on.as_bool().ok_or("Give favourite as true or false.")?;
    let current = card.get("keywords").cloned().unwrap_or_else(|| orig["keywords"].clone());
    let base = json!({"keywords": current});
    let star = crate::contacts::FAVOURITE;
    let (set, clear): (&[&str], &[&str]) = if on { (&[star], &[]) } else { (&[], &[star]) };
    card.insert("keywords".into(), crate::contacts::keywords_with(&base, set, clear));
    Ok(())
}

// ---------------------------------------------------------------- photo from an attachment

/// A message's attachment by part id, then name, then part of its name.
fn attachment(ctx: &Ctx, spec: &Value) -> Result<(Target, Value), String> {
    let id = super::mail::one_message(spec, "message")?;
    let name = str_arg(spec, "attachment");
    if name.is_empty() { return Err("Give the attachment's name or part id.".into()); }
    let t = super::mail::resolve(ctx.mail.as_ref(), id.message())?;
    let m = t.mail_content(ctx, json!({"ids": [id.id], "properties": ["id", "attachments", "keywords"]}))?
        .into_iter().find(|m| m["id"] == id.id.as_str()).ok_or_else(|| super::mail::gone(id.message()))?;
    let atts = m["attachments"].as_array().cloned().unwrap_or_default();
    let want = name.to_lowercase();
    let found = atts.iter().find(|x| x["partId"].as_str() == Some(name))
        .or_else(|| atts.iter().find(|x| x["name"].as_str() == Some(name)))
        .or_else(|| atts.iter().find(|x| x["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&want))))
        .cloned();
    match found {
        Some(att) if att["blobId"].is_string() => Ok((t, att)),
        _ => {
            let names: Vec<&str> = atts.iter().map(|x| x["name"].as_str().unwrap_or("")).collect();
            Err(format!("No attachment \"{name}\". It has: {}.", if names.is_empty() { "none".into() } else { names.join(", ") }))
        }
    }
}

/// Read the picture for `photo` and keep it, shrunk as the editor does, for the run.
fn prepare_photo(a: &mut Value, ctx: &Ctx) -> Result<Option<String>, String> {
    use base64::Engine;
    let Some(spec) = a.get("photo").filter(|p| !p.is_null()).cloned() else { return Ok(None) };
    let (t, att) = attachment(ctx, &spec)?;
    let name = plain("The attachment's name", att["name"].as_str().unwrap_or("picture"), false)?.to_owned();
    let mime = att["type"].as_str().unwrap_or("");
    if !mime.to_ascii_lowercase().starts_with("image/") { return Err(format!("{name} is not a picture.")); }
    let blob = str_arg(&att, "blobId");
    let bytes = t.send(ctx, false, || t.client.download_capped(&t.account, blob, mime, crate::vcard::MAX_IMAGE_BYTES))?;
    let (mime, bytes) = cx::shrink_photo(&bytes).map_err(|e| format!("{name} could not be used as a photo: {e}"))?;
    a["_photo"] = json!({"type": mime, "data": base64::engine::general_purpose::STANDARD.encode(bytes)});
    Ok(Some(name))
}

/// The card's media with the photo replaced (`Some`) or taken out (`None`), as a patch through
/// the editor's own differ: a card with no media gets the whole `media` map, never a path under a
/// parent the server does not have (RFC 8620 5.3 refuses that as invalidPatch).
fn media_patch(media: &Value, photo: Option<Value>) -> Map<String, Value> {
    let mut map = media.as_object().cloned().unwrap_or_default();
    let key = map.iter().find(|(_, m)| m["kind"] == "photo").map(|(k, _)| k.clone());
    map.retain(|_, m| m["kind"] != "photo");
    if let Some(photo) = photo {
        let key = key.unwrap_or_else(|| (0..).map(|i| format!("m{i}")).find(|k| !map.contains_key(k)).unwrap());
        map.insert(key, photo);
    }
    let mut card = Map::new();
    card.insert("media".into(), if map.is_empty() { Value::Null } else { Value::Object(map) });
    cx::patch_contact(&json!({"media": media}), &mut card);
    card
}

/// The photo entry to write: a blob where the server takes one, else the picture inline.
fn photo_entry(t: &Target, ctx: &Ctx, photo: &Value, blob: bool) -> Value {
    use base64::Engine;
    let mime = str_arg(photo, "type");
    if blob {
        let bytes = base64::engine::general_purpose::STANDARD.decode(str_arg(photo, "data")).unwrap_or_default();
        if let Ok((id, _)) = t.send(ctx, true, || t.client.upload_to(&t.account, bytes, mime)) {
            return json!({"@type": "Media", "kind": "photo", "blobId": id, "mediaType": mime});
        }
    }
    json!({"@type": "Media", "kind": "photo", "uri": format!("data:{mime};base64,{}", str_arg(photo, "data")), "mediaType": mime})
}

/// Whether a refusal was about the photo (Stalwart 0.16 takes no blob ids in media).
fn media_refused(r: &Value, key: &str) -> bool {
    ["notCreated", "notUpdated"].iter().any(|k| r[k][key]["properties"].as_array()
        .is_some_and(|p| p.iter().any(|x| x.as_str().is_some_and(|s| s.starts_with("media")))))
}

// ---------------------------------------------------------------- get, create, update

fn get(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, v, _) = lookup(ctx, str_arg(a, "id"))?;
    let mut summary = summary(&t, &v, &books(&t, ctx)?, false, &ctx.settings.provider_redactor());
    let form = cx::editor_of(Some(&v)).0;
    for (key, value) in [("prefix", &form.prefix), ("firstName", &form.given), ("middleName", &form.middle),
        ("lastName", &form.surname), ("suffix", &form.suffix), ("nickname", &form.nickname),
        ("department", &form.dept), ("role", &form.role)] {
        if !value.is_empty() { summary[key] = json!(value); }
    }
    let categories = crate::contacts::keywords(&v);
    if !categories.is_empty() { summary["categories"] = json!(categories); }
    if crate::contacts::is_favourite(&v) { summary["favourite"] = json!(true); }
    if cx::photo_entry(&v).is_some() { summary["photo"] = json!(true); }
    summary["entries"] = entry_details(&v);
    Ok(Outcome::ok(format!("{}\n\nvCard (photo left out):\n{}", pretty(&summary), crate::vcard::generate(&[without_photo_data(&v)]))))
}

fn describe_create(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let destination = destination(a)?;
    let mut form = Form::default();
    let mut fields = vec![];
    apply_args(a, &mut form, &mut fields, true)?;
    let mut card = cx::build_card(None, &form, &fields)?;
    apply_favourite(a, &Value::Null, &mut card)?;
    card.retain(|_, v| !v.is_null());
    if !["name", "organizations", "emails"].iter().any(|k| card.contains_key(*k)) {
        return Err("Give the contact a name, an organization or an email address.".into());
    }
    let (t, book) = book_choice(ctx, destination)?;
    let photo = prepare_photo(a, ctx)?;
    card.insert("@type".into(), json!("Card"));
    card.insert("version".into(), json!("1.0"));
    card.insert("uid".into(), json!(cx::new_uid()));
    card.insert("addressBookIds".into(), json!({str_arg(&book, "id"): true}));
    let card = Value::Object(card);
    let shown = crate::contacts::display_name(&card);
    let email = values(&card, "emails", "address").first().map(|e| format!(" <{e}>")).unwrap_or_default();
    let photo = photo.map(|p| format!(", photo from {p}")).unwrap_or_default();
    let account = super::mail::account_name(&t.client, &t.account);
    // an address or number from a message is how a fake colleague would get into autocomplete
    if card.get("emails").is_some() || card.get("phones").is_some() { a["_alwaysAsk"] = json!(true); }
    let description = format!("Add contact {shown}{email} to {} on account {account} ({}){photo}", str_arg(&book, "name"), t.client.username);
    a["_target"] = records::pin(&t);
    a["_book"] = book["name"].clone();
    a["_set"] = json!({"create": {"c": card}});
    Ok(description)
}

/// What the approval card calls a changed property.
fn property_label(path: &str) -> &str {
    match path.split('/').next().unwrap_or(path) {
        "name" => "name", "nicknames" => "nickname", "organizations" => "organization", "titles" => "title or role",
        "notes" => "note", "emails" => "emails", "phones" => "phones", "addresses" => "addresses", "links" => "websites",
        "anniversaries" => "dates", "keywords" => "categories", "media" => "photo", "onlineServices" => "online services",
        other => other,
    }
}

fn describe_update(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, v, state) = lookup(ctx, str_arg(a, "id"))?;
    let book = editable(&t, ctx, &v)?;
    let (mut form, mut fields) = cx::editor_of(Some(&v));
    let mut removed = apply_args(a, &mut form, &mut fields, false)?;
    let remove_photo = match a.get("removePhoto") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or("Give removePhoto as true or false.")?,
    };
    if remove_photo && a.get("photo").is_some_and(|p| !p.is_null()) {
        return Err("Give either photo or removePhoto, not both.".into());
    }
    let mut patch = cx::build_card(Some(&v), &form, &fields)?;
    apply_favourite(a, &v, &mut patch)?;
    cx::patch_contact(&v, &mut patch);
    if remove_photo {
        if cx::photo_entry(&v).is_none() { return Err("This contact has no photo to remove.".into()); }
        patch.extend(media_patch(&v["media"], None));
        removed.push("photo".into());
    }
    let photo = prepare_photo(a, ctx)?;
    let mut changed: Vec<String> = vec![];
    for path in patch.keys() {
        let label = property_label(path).to_owned();
        if !changed.contains(&label) { changed.push(label); }
    }
    if let Some(name) = &photo {
        changed.retain(|c| c != "photo");
        changed.push(format!("photo from {name}"));
    }
    if changed.is_empty() { return Err("Nothing would change: the contact already has these details.".into()); }
    let after = patched(&v, &patch);
    let filled = |k: &str| after[k].as_object().is_some_and(|m| !m.is_empty()) || (k == "name" && !after[k].is_null());
    if !["name", "organizations", "emails"].into_iter().any(filled) {
        return Err("A contact needs a name, an organization or an email address; this would leave it with none.".into());
    }
    let id = str_arg(&v, "id").to_owned();
    let mut set = json!({"update": {&id: patch}});
    if !state.is_null() { set["ifInState"] = state; }
    if !removed.is_empty() { a["_alwaysAsk"] = json!(true); }
    a["_media"] = v["media"].clone();
    a["_set"] = set;
    a["_target"] = records::pin(&t);
    a["_id"] = v["id"].clone();
    let removing = if removed.is_empty() { String::new() } else { format!(" (removes {})", removed.join(", ")) };
    Ok(format!("Update contact {} in {book}{}: {}{removing}", crate::contacts::display_name(&v), on_account(ctx, &t), changed.join(", ")))
}

fn describe_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, v, _) = lookup(ctx, str_arg(a, "id"))?;
    let book = editable(&t, ctx, &v)?;
    a["_target"] = records::pin(&t);
    a["_id"] = v["id"].clone();
    a["_set"] = json!({"destroy": [v["id"]]});
    Ok(format!("Delete contact {} from {book}{}", crate::contacts::display_name(&v), on_account(ctx, &t)))
}

fn set(a: &Value, ctx: &Ctx) -> Result<Value, String> {
    let t = records::approved(ctx, CAP, &a["_target"])?;
    t.request(ctx, SET, a["_set"].clone())
}

/// The approved set, with the photo put in where the call has one: as a blob first, then inline
/// when the server refuses blob ids in media (the editor does the same).
fn set_with_photo(a: &Value, ctx: &Ctx, put: impl Fn(&mut Value, Value)) -> Result<Value, String> {
    if a["_photo"].is_null() { return set(a, ctx); }
    let t = records::approved(ctx, CAP, &a["_target"])?;
    let mut request = a["_set"].clone();
    let blob = photo_entry(&t, ctx, &a["_photo"], true);
    let inline = blob["uri"].is_string();
    put(&mut request, blob);
    let r = t.request(ctx, SET, request)?;
    let key = if a["_id"].is_string() { str_arg(a, "_id") } else { "c" };
    if inline || !media_refused(&r, key) { return Ok(r); }
    let mut request = a["_set"].clone();
    put(&mut request, photo_entry(&t, ctx, &a["_photo"], false));
    t.request(ctx, SET, request)
}

fn create(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let r = set_with_photo(a, ctx, |request, photo| request["create"]["c"]["media"] = json!({"m0": photo}))?;
    crate::jmap::created_id(&r, "c")?;
    Ok(Outcome::ok(format!("Added to {}.", str_arg(a, "_book"))))
}

fn update(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let id = str_arg(a, "_id").to_owned();
    let r = set_with_photo(a, ctx, |request, photo| {
        for (path, value) in media_patch(&a["_media"], Some(photo)) { request["update"][&id][&path] = value; }
    })?;
    check_set(&r, &[id.clone()], false)?;
    Ok(Outcome::ok("Contact updated."))
}

fn delete(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    check_set(&set(a, ctx)?, &[str_arg(a, "_id").to_owned()], true)?;
    Ok(Outcome::ok("Contact deleted."))
}

// ---------------------------------------------------------------- move

fn describe_move(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, v, state) = lookup(ctx, str_arg(a, "id"))?;
    let all = books(&t, ctx)?;
    let from: Vec<&Value> = all.iter().filter(|b| belongs(&v, b) && !read_only(&t, b)).collect();
    if from.is_empty() { return Err("This card is in an address book that cannot take changes.".into()); }
    let spec = read_string(a, "addressBook")?.trim();
    if spec.is_empty() { return Err("Give the destination address book.".into()); }
    let (dest_t, dest) = book_choice(ctx, Some(spec))?;
    if dest_t.login != t.login || dest_t.account != t.account {
        return Err("A contact can only be moved to an address book of its own account.".into());
    }
    let dest_id = str_arg(&dest, "id");
    let leaving: Vec<&&Value> = from.iter().filter(|b| str_arg(b, "id") != dest_id).collect();
    if belongs(&v, &dest) && leaving.is_empty() { return Err(format!("The contact is already in {}.", str_arg(&dest, "name"))); }
    let book_path = |id: &str| format!("addressBookIds/{}", id.replace('~', "~0").replace('/', "~1"));
    let mut patch = Map::new();
    patch.insert(book_path(dest_id), json!(true));
    for b in &leaving { patch.insert(book_path(str_arg(b, "id")), Value::Null); }
    let id = str_arg(&v, "id").to_owned();
    let mut set = json!({"update": {&id: patch}});
    if !state.is_null() { set["ifInState"] = state; }
    let names: Vec<&str> = leaving.iter().map(|b| str_arg(b, "name")).collect();
    a["_set"] = set;
    a["_target"] = records::pin(&t);
    a["_id"] = v["id"].clone();
    a["_book"] = dest["name"].clone();
    Ok(format!("Move contact {} from {} to {}{}", crate::contacts::display_name(&v), names.join(", "), str_arg(&dest, "name"), on_account(ctx, &t)))
}

fn moved(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    check_set(&set(a, ctx)?, &[str_arg(a, "_id").to_owned()], false)?;
    Ok(Outcome::ok(format!("Moved to {}.", str_arg(a, "_book"))))
}

// ---------------------------------------------------------------- duplicates and merge

fn duplicates(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let redactor = ctx.settings.provider_redactor();
    let mut out = vec![];
    'accounts: for t in records::targets(ctx, CAP) {
        let books = books(&t, ctx)?;
        let cards: Vec<Value> = cards(&t, ctx)?.into_iter().filter(|c| !group(c)).collect();
        for found in crate::contact_merge::find_groups(&cards) {
            let members: Vec<Value> = found.iter().map(|&i| cards[i].clone()).collect();
            let evidence = crate::contact_merge::match_evidence(&members);
            let shared: std::collections::BTreeSet<&String> = evidence.iter().flatten().collect();
            out.push(json!({
                "contacts": members.iter().map(|c| summary(&t, c, &books, true, &redactor)).collect::<Vec<_>>(),
                "shared": shared,
                "namesDiffer": crate::contact_merge::conflicting_names(&members),
            }));
            if out.len() == MAX_LISTED { break 'accounts; }
        }
    }
    Ok(Outcome::ok(if out.is_empty() { "No duplicate contacts found.".into() } else { pretty(&json!(out)) }))
}

/// Apply a JMAP patch (JSON Pointer paths) to a card, for showing what a merge keeps.
fn patched(card: &Value, patch: &Map<String, Value>) -> Value {
    let mut card = card.clone();
    for (path, value) in patch {
        let parts: Vec<String> = path.split('/').map(|p| p.replace("~1", "/").replace("~0", "~")).collect();
        let Some((last, parents)) = parts.split_last() else { continue };
        let mut at = &mut card;
        for p in parents {
            if !at[p.as_str()].is_object() { at[p.as_str()] = json!({}); }
            at = &mut at[p.as_str()];
        }
        match at.as_object_mut() {
            Some(o) if value.is_null() => { o.remove(last); }
            Some(o) => { o.insert(last.clone(), value.clone()); }
            None => {}
        }
    }
    card
}

/// The card without its photo and without any inline media (a logo or sound as a data: URI).
fn without_photo_data(card: &Value) -> Value {
    let mut card = card.clone();
    if let Some(media) = card["media"].as_object_mut() {
        media.retain(|_, m| m["kind"] != "photo" && !m["uri"].as_str().is_some_and(|u| u.trim_start().get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"))));
        if media.is_empty() {
            if let Some(o) = card.as_object_mut() { o.remove("media"); }
        }
    }
    card
}

/// Every card of the account, checked complete: each id the query gave came back from get (the
/// Duplicates view's merge inventory check), so no reference to a merged card is missed.
fn inventory(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    let mut ids: Vec<Value> = vec![];
    loop {
        let page = t.request(ctx, "ContactCard/query", json!({"position": ids.len(), "calculateTotal": true, "limit": t.client.max_get()}))?;
        let got = page["ids"].as_array().ok_or("Could not verify contact references.")?;
        if got.is_empty() { break; }
        let before = ids.len();
        for id in got { if !ids.contains(id) { ids.push(id.clone()); } }
        if ids.len() == before { return Err("Could not verify contact references.".into()); }
        if page["total"].as_u64().is_some_and(|total| ids.len() as u64 >= total) { break; }
    }
    let mut out = vec![];
    for chunk in ids.chunks(t.client.max_get()) { out.extend(t.get(ctx, GET, json!({"ids": chunk}))?); }
    if ids.iter().any(|id| !out.iter().any(|c| c["id"] == *id)) { return Err("Could not verify contact references.".into()); }
    Ok(out)
}

fn describe_merge(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let ids = read_list(a, "ids")?;
    let mut unique: Vec<&str> = vec![];
    for id in ids.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) { if !unique.contains(&id) { unique.push(id); } }
    if unique.len() < 2 { return Err("Give at least two different contact ids to merge.".into()); }
    if unique.len() > super::MAX_IDS { return Err("At most 100 contacts per merge.".into()); }
    let mut target: Option<Target> = None;
    let mut raw: Vec<Value> = vec![];
    for spec in &unique {
        let (t, v, _) = lookup(ctx, spec)?;
        if let Some(first) = &target {
            if first.login != t.login || first.account != t.account { return Err("Contacts from different accounts cannot be merged.".into()); }
        } else { target = Some(t); }
        // "c4" and "l1/a/c4" are one card: compare what the ids resolve to, not how they are written
        if !raw.contains(&v["id"]) { raw.push(v["id"].clone()); }
    }
    if raw.len() < 2 { return Err("Give at least two different contacts to merge; these ids name the same card.".into()); }
    let t = target.expect("two contacts were found");
    let name_from = match a.get("keepNameFrom") {
        Some(Value::String(spec)) if !spec.trim().is_empty() => {
            let local = records::local_id(&t, spec.trim()).ok_or("keepNameFrom must be one of the contacts being merged.")?;
            if !raw.iter().any(|id| *id == local) { return Err("keepNameFrom must be one of the contacts being merged.".into()); }
            Some(local.to_owned())
        }
        _ => None,
    };
    // the cards first, under one state, then everything that may refer to them
    let reply = t.request(ctx, GET, json!({"ids": raw}))?;
    let state = reply["state"].clone();
    // without the state every change is unguarded: refuse, as the Duplicates view does
    if !state.is_string() { return Err("Could not verify contact references.".into()); }
    let fresh: Vec<Value> = raw.iter().map(|id| reply["list"].as_array().and_then(|l| l.iter().find(|c| c["id"] == *id && !group(c))).cloned()
        .ok_or_else(|| cx::CONTACT_CHANGED.to_owned())).collect::<Result<_, _>>()?;
    let all = books(&t, ctx)?;
    for card in &fresh {
        if !all.iter().any(|b| belongs(card, b) && !read_only(&t, b)) {
            return Err(format!("{} is in an address book that cannot take changes.", crate::contacts::display_name(card)));
        }
    }
    let inventory = inventory(&t, ctx)?;
    let plan = cx::merge_with_references(&fresh, &inventory, name_from.as_deref())?;
    // a card that only refers to the merged ones is changed too: it must be in a writable book
    for id in plan.update.keys() {
        let card = inventory.iter().find(|c| c["id"] == id.as_str()).ok_or("Could not verify contact references.")?;
        if !all.iter().any(|b| belongs(card, b) && !read_only(&t, b)) {
            return Err(format!("{} refers to these contacts but is in an address book that cannot take changes.", crate::contacts::display_name(card)));
        }
    }
    if plan.destroy.len() > t.client.max_set() { return Err("Too many cards to delete in one request. Merge fewer contacts.".into()); }
    // the kept card is never among those deleted, whatever the planner says
    if plan.destroy.contains(&fresh[plan.keep]["id"]) || plan.update.keys().any(|id| plan.destroy.iter().any(|d| d == id.as_str())) {
        return Err(cx::CONTACT_CHANGED.into());
    }
    let keep = &fresh[plan.keep];
    let keep_id = str_arg(keep, "id");
    let result = plan.update.get(keep_id).and_then(Value::as_object).map_or_else(|| keep.clone(), |p| patched(keep, p));
    let kept_name = crate::contacts::display_name(&result);
    let others: Vec<String> = fresh.iter().enumerate().filter(|(i, _)| *i != plan.keep)
        .map(|(_, c)| format!("{} ({})", crate::contacts::display_name(c), book_name(&all, c))).collect();
    let references = plan.update.keys().filter(|id| *id != keep_id).count();
    let mut details = format!("Kept: {kept_name} ({}), card {}\nDeleted after merging: {}\n",
        book_name(&all, keep), records::id(&t, keep_id), others.join("; "));
    if references > 0 { details.push_str(&format!("Other cards that refer to them are pointed at the kept card: {references}\n")); }
    if cx::photo_entry(&result).is_some() { details.push_str("The kept photo is not shown here.\n"); }
    details.push_str("\nThe merged card:\n");
    details.push_str(&crate::vcard::generate(&[without_photo_data(&result)]));
    a["_details"] = json!(details);
    a["_update"] = json!({"update": plan.update, "ifInState": state});
    let deleted = plan.destroy.len();
    a["_destroy"] = json!(plan.destroy);
    a["_target"] = records::pin(&t);
    Ok(format!("Merge {} contacts into {kept_name} in {}{}: keeps one card with every detail and deletes {deleted}",
        fresh.len(), book_name(&all, keep), on_account(ctx, &t)))
}

fn merge(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = records::approved(ctx, CAP, &a["_target"])?;
    let mut state = a["_update"]["ifInState"].clone();
    let updates: Vec<(String, Value)> = a["_update"]["update"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.clone())).collect();
    // every reference is saved before any old card is deleted (the Duplicates view's order)
    for chunk in updates.chunks(t.client.max_set()) {
        let r = t.request(ctx, SET, json!({"update": chunk.iter().cloned().collect::<Map<_, _>>(), "ifInState": state}))?;
        check_set(&r, &chunk.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), false)?;
        state = r["newState"].clone();
        if !state.is_string() { return Err("Could not verify the saved contact state; the duplicates were not deleted.".into()); }
    }
    let destroy: Vec<String> = a["_destroy"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    if !state.is_string() { return Err("Could not verify contact references.".into()); }
    check_set(&t.request(ctx, SET, json!({"destroy": destroy, "ifInState": state}))?, &destroy, true)?;
    Ok(Outcome::ok(format!("Merged; {} duplicate card{} deleted.", destroy.len(), if destroy.len() == 1 { "" } else { "s" })))
}

// ---------------------------------------------------------------- vCard import and export

fn describe_import(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let destination = destination(a)?;
    let skip = a.get("skipDuplicates").map(|v| v.as_bool().ok_or("Give skipDuplicates as true or false.")).transpose()?.unwrap_or(true);
    let (mail, att) = attachment(ctx, a)?;
    let name = plain("The attachment's name", att["name"].as_str().unwrap_or("the attachment"), false)?.to_owned();
    let mime = att["type"].as_str().unwrap_or("text/vcard");
    let blob = str_arg(&att, "blobId");
    let bytes = mail.send(ctx, false, || mail.client.download_capped(&mail.account, blob, "text/vcard", crate::vcard::MAX_FILE_CHARS * 4))
        .map_err(|e| format!("{name} could not be read: {e}"))?;
    let declared = super::attachment::declared_charset(mime);
    let (text, _) = super::attachment::decode_text(&bytes, att["charset"].as_str().or(declared.as_deref()))
        .map_err(|()| format!("The text of {name} could not be read."))?;
    let (parsed, report) = crate::vcard::parse_report(&text);
    let cards: Vec<Value> = parsed.into_iter().filter(|c| !crate::contacts::is_group(c)).collect();
    if cards.is_empty() {
        let note = report.note();
        return Err(if note.is_empty() { format!("No contacts found in {name}. It must be a vCard (.vcf) file.") } else { note });
    }
    for card in &cards { check_card_text(card)?; }
    let (t, book) = book_choice(ctx, destination)?;
    let existing: Vec<Value> = self::cards(&t, ctx)?.into_iter().filter(|c| !group(c)).collect();
    let dupes = crate::vcard::detect_duplicates(&existing, &cards);
    let batch = cx::import_batch(&cards, &dupes, skip, str_arg(&book, "id"));
    if batch.is_empty() { return Err(format!("Every contact in {name} is already in your address books.")); }
    let n = batch.len();
    if n > MAX_IMPORT {
        return Err(format!("{name} has {n} contacts to import; the assistant imports at most {MAX_IMPORT} at a time so each one can be shown first. Use Import vCard in Contacts for this file."));
    }
    let account = super::mail::account_name(&t.client, &t.account);
    let mut description = format!("Import {n} contact{} from {name} into {} on account {account} ({})",
        if n == 1 { "" } else { "s" }, str_arg(&book, "name"), t.client.username);
    if !dupes.is_empty() {
        let what = if skip { "left out" } else { "imported again" };
        description.push_str(&format!(" ({} already there, {what})", dupes.len()));
    }
    // what a card carries beyond a name and an address can be the point of a hostile file
    let carries = |test: &dyn Fn(&Value) -> bool| batch.iter().filter(|c| test(c)).count();
    let has = |c: &Value, k: &str| c[k].as_object().is_some_and(|m| !m.is_empty());
    let mut extras = vec![];
    for (count, what) in [
        (carries(&|c| has(c, "notes")), "notes"),
        (carries(&|c| has(c, "links") || has(c, "onlineServices") || has(c, "calendars") || has(c, "schedulingAddresses") || has(c, "directories")), "links"),
        (carries(&|c| has(c, "cryptoKeys")), "keys"),
        (carries(&|c| has(c, "media")), "photos or other media"),
    ] {
        if count > 0 { extras.push(format!("{count} with {what}")); }
    }
    if !extras.is_empty() { description.push_str(&format!("; {}", extras.join(", "))); }
    let note = report.note();
    if !note.is_empty() { description.push_str(&format!(". {note}")); }
    // every contact exactly as it is written, as the create and update cards show theirs
    let mut details: Vec<String> = vec![];
    let mut length = 0;
    for (i, card) in batch.iter().enumerate() {
        let block = format!("Contact {} of {n}:\n{}\n", i + 1, import_shown(card).map_err(|()| format!(
            "The contact \"{}\" in {name} has a value longer than {MAX_IMPORT_FIELD} characters, too long to show before importing; nothing was imported. Use Import vCard in Contacts for this file.",
            one_line_name(card)))?);
        length += block.chars().count();
        if length > MAX_IMPORT_DETAILS {
            return Err(format!("The contacts in {name} are too long to show before importing (more than {MAX_IMPORT_DETAILS} characters together); nothing was imported. Use Import vCard in Contacts for this file."));
        }
        details.push(block);
    }
    if skip && !dupes.is_empty() {
        details.push("Left out, already in your address books:".into());
        // a line names a contact that is not written: cut, never refused, and counted in the total
        for line in dupes.iter().take(MAX_LISTED).filter_map(|&i| cards.get(i)).map(import_line) {
            let line = if line.chars().count() > MAX_LEFT_OUT_LINE {
                format!("{}…", super::super::redact::safe_prefix(&line, MAX_LEFT_OUT_LINE))
            } else { line };
            length += line.chars().count();
            details.push(line);
        }
        if dupes.len() > MAX_LISTED { details.push(format!("and {} more left out", dupes.len() - MAX_LISTED)); }
        if length > MAX_IMPORT_DETAILS {
            return Err(format!("The contacts in {name} are too long to show before importing (more than {MAX_IMPORT_DETAILS} characters together); nothing was imported. Use Import vCard in Contacts for this file."));
        }
    }
    a["_details"] = json!(details.join("\n"));
    a["_cards"] = json!(batch);
    a["_book"] = book["name"].clone();
    a["_target"] = records::pin(&t);
    a["_alwaysAsk"] = json!(true);
    Ok(description)
}

/// One imported contact as the card lists it: name, then its addresses, numbers and organization.
fn import_line(card: &Value) -> String {
    let mut parts = vec![crate::contacts::display_name(card)];
    for (map, field) in [("emails", "address"), ("phones", "number"), ("organizations", "name")] {
        let list = values(card, map, field);
        if !list.is_empty() { parts.push(list.join(", ")); }
    }
    parts.join(" · ")
}

/// The longest single value an imported contact may carry: the approval card lays out each one.
const MAX_IMPORT_FIELD: usize = 10_000;
/// The most text the import card shows for all its contacts together.
const MAX_IMPORT_DETAILS: usize = 300_000;
/// The longest line naming a contact left out as already there.
const MAX_LEFT_OUT_LINE: usize = 300;

/// The header of a base64 data: URI ("data:image/png;base64"), or `None` for any other text.
fn base64_data_head(s: &str) -> Option<&str> {
    let s = s.trim_start();
    if !s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) { return None; }
    let head = s.split(',').next().filter(|_| s.contains(','))?;
    head.to_ascii_lowercase().ends_with(";base64").then_some(head)
}

/// An imported card as its approval card shows it: the JSContact that is written, whole, with only
/// a photo's or key's base64 data (media and cryptoKeys URIs, which no row shows as text) replaced
/// by its type and size. Every other value, a data: website or account included, is shown in full.
/// Line breaks are escaped by the JSON (the Unicode separators as well), so no value can fake a
/// line of the card. `Err` when one value is too long to lay out.
fn import_shown(card: &Value) -> Result<String, ()> {
    fn walk(v: &mut Value) -> Result<(), ()> {
        match v {
            Value::String(s) if s.chars().count() > MAX_IMPORT_FIELD => return Err(()),
            Value::Array(a) => for x in a { walk(x)?; },
            Value::Object(o) => for (k, x) in o.iter_mut() {
                if k.chars().count() > MAX_IMPORT_FIELD { return Err(()); }
                walk(x)?;
            },
            _ => {}
        }
        Ok(())
    }
    let mut shown = card.clone();
    for map in ["media", "cryptoKeys"] {
        for entry in shown[map].as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            let Some(uri) = entry.get_mut("uri") else { continue };
            let Some(text) = uri.as_str() else { continue };
            if let Some(head) = base64_data_head(text) {
                let head: String = head.chars().take(100).collect();
                *uri = json!(format!("{head},… ({} characters of inline data, not shown)", text.chars().count()));
            }
        }
    }
    walk(&mut shown)?;
    Ok(pretty(&shown).replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029"))
}

/// The contact's name for a refusal, without what could hide or break it.
fn one_line_name(card: &Value) -> String {
    crate::contacts::display_name(card).chars().filter(|c| !crate::ui::body_menu::is_format_char(*c) && !c.is_control()
        && !matches!(c, '\u{2028}' | '\u{2029}')).collect()
}

/// A card read from a file: no hidden characters anywhere, and no line break in what the card
/// shows on one line (names, numbers, organizations, websites). A note and a postal address (its
/// parts and its full text, as an iPhone writes a two-line street) may run over several lines.
fn check_card_text(card: &Value) -> Result<(), String> {
    fn walk(v: &Value, multiline: bool) -> bool {
        match v {
            Value::String(s) => hidden(s, multiline),
            Value::Array(a) => a.iter().any(|v| walk(v, multiline)),
            Value::Object(o) => o.iter().any(|(k, v)| hidden(k, false) || walk(v, multiline)),
            _ => false,
        }
    }
    /// Each entry of a map, where the fields `multiline` names may hold line breaks.
    fn entries(v: &Value, multiline: &dyn Fn(&str, &Value) -> bool) -> bool {
        v.as_object().into_iter().flatten().any(|(key, entry)| hidden(key, false)
            || entry.as_object().into_iter().flatten().any(|(f, x)| hidden(f, false) || multiline(f, x)))
    }
    fn walk_card(card: &Value) -> bool {
        card.as_object().into_iter().flatten().any(|(k, v)| hidden(k, false) || match k.as_str() {
            "notes" => entries(v, &|f, x| walk(x, f == "note")),
            "addresses" => entries(v, &|f, x| match f {
                "full" => walk(x, true),
                // each part's value; its kind and other fields stay on one line
                "components" => match x.as_array() {
                    Some(parts) => parts.iter().any(|c| match c.as_object() {
                        Some(c) => c.iter().any(|(ck, cv)| hidden(ck, false) || walk(cv, ck == "value")),
                        None => walk(c, false),
                    }),
                    None => walk(x, false),
                },
                _ => walk(x, false),
            }),
            _ => walk(v, false),
        })
    }
    let name = crate::contacts::display_name(card);
    let one_line = std::iter::once(name.as_str()).chain(card["name"]["components"].as_array().into_iter().flatten().filter_map(|c| c["value"].as_str()))
        .chain([("emails", "address"), ("phones", "number"), ("organizations", "name"), ("links", "uri"), ("nicknames", "name"), ("titles", "name")]
            .into_iter().flat_map(|(m, f)| values(card, m, f)))
        .any(|s| hidden(s, false));
    if walk_card(card) || one_line {
        return Err(format!("The contact \"{}\" in this file has hidden or control characters or a line break in its details; it was not imported.",
            one_line_name(card)));
    }
    Ok(())
}

fn import(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = records::approved(ctx, CAP, &a["_target"])?;
    let batch = a["_cards"].as_array().cloned().unwrap_or_default();
    let (mut created, mut refused) = (0, vec![]);
    for chunk in batch.chunks(t.client.max_set().min(100)) {
        let create: Map<String, Value> = chunk.iter().enumerate().map(|(i, c)| (format!("i{i}"), c.clone())).collect();
        let r = t.request(ctx, SET, json!({"create": create}))?;
        created += r["created"].as_object().map_or(0, Map::len);
        refused.extend(r["notCreated"].as_object().into_iter().flat_map(|m| m.values()).map(crate::jmap::set_error));
    }
    let book = str_arg(a, "_book");
    let text = format!("Imported {created} contact{} into {book}.", if created == 1 { "" } else { "s" });
    Ok(if refused.is_empty() { Outcome::ok(text) } else {
        Outcome::ok(format!("{text} {} not imported: {}", refused.len(), refused[0]))
    })
}

fn export(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let ids = read_list(a, "ids")?;
    let book = a.get("addressBook").map(|_| read_string(a, "addressBook")).transpose()?.map(str::trim).filter(|b| !b.is_empty());
    // (login, account, card): the same id in two accounts is two contacts
    let mut chosen: Vec<(String, String, Value)> = vec![];
    if let Some(spec) = book {
        let (t, book) = book_choice_in(ctx, Some(spec), false)?;
        chosen.extend(cards(&t, ctx)?.into_iter().filter(|c| !group(c) && belongs(c, &book)).map(|c| (t.login.clone(), t.account.clone(), c)));
    }
    for id in ids.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) {
        let (t, v, _) = lookup(ctx, id)?;
        if !chosen.iter().any(|(l, acc, c)| *l == t.login && *acc == t.account && c["id"] == v["id"]) { chosen.push((t.login.clone(), t.account.clone(), v)); }
    }
    if chosen.is_empty() {
        return Ok(Outcome::error(if book.is_some() || !ids.is_empty() { "No contacts to export." } else { "Give contact ids or an address book." }));
    }
    let photos = chosen.iter().filter(|(_, _, c)| cx::photo_entry(c).is_some()).count();
    let mut cut = 0;
    let cards: Vec<Value> = chosen.iter().map(|(_, _, c)| {
        let mut c = without_photo_data(c);
        // notes are cut as in search results: a whole book's notes are not handed over at once
        for note in c["notes"].as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            let text = note["note"].as_str().unwrap_or_default();
            if text.chars().count() > EXPORT_NOTE {
                note["note"] = json!(format!("{}…", super::super::redact::safe_prefix(text, EXPORT_NOTE)));
                cut += 1;
            }
        }
        c
    }).collect();
    let n = cards.len();
    let mut head = format!("{n} contact{} as vCard", if n == 1 { "" } else { "s" });
    if photos > 0 { head.push_str(&format!(" ({photos} photo{} left out)", if photos == 1 { "" } else { "s" })); }
    if cut > 0 { head.push_str(&format!(" ({cut} long note{} cut to {EXPORT_NOTE} characters)", if cut == 1 { "" } else { "s" })); }
    Ok(Outcome::ok(format!("{head}:\n{}", crate::vcard::generate(&cards))))
}
