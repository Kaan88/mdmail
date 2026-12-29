//! Differences between Stalwart 1.0-1.3 and 1.4 in calendar events and files, handled where
//! requests leave and answers arrive (`Client::post_inner`), so the rest of mdmail knows one shape.
//!
//! Up to 1.3 a participant has `roles` ({"owner", "attendee", "chair", "optional", ...}). From 1.4
//! (JSCalendar draft 25) it has one `role` ("chair", "required", "optional", "informational") and
//! `isOwner`, and `roles` only holds what a client put there. mdmail works with `roles`: answers get
//! it filled in from the new fields, and what mdmail writes carries both. The server does not say
//! which version it is, and each version accepts and keeps the fields of the other.
//!
//! 1.4 also refuses file and folder names that are not in Unicode NFC (macOS hands out others).
use serde_json::{json, Map, Value};

/// The participant's `roles` as the server sent them (null: none), kept next to the ones filled
/// in. A participant written back unchanged goes out as it came: a changed one can count as a
/// change to the meeting.
const SENT_ROLES: &str = "_roles";
const RANKS: [&str; 4] = ["chair", "required", "optional", "informational"];

pub fn nfc(name: &str) -> String {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(name).into_owned()
}

/// Whether [`outgoing`] has anything to do for these calls.
pub fn applies(calls: &Value) -> bool {
    calls.as_array().into_iter().flatten().any(|c| matches!(c[0].as_str(), Some("CalendarEvent/set" | "FileNode/set")))
}

pub fn outgoing(calls: &mut Value) {
    for call in calls.as_array_mut().into_iter().flatten() {
        let method = call[0].as_str().unwrap_or("").to_string();
        if !matches!(method.as_str(), "CalendarEvent/set" | "FileNode/set") { continue; }
        for kind in ["create", "update"] {
            for object in call[1].get_mut(kind).and_then(Value::as_object_mut).into_iter().flat_map(|m| m.values_mut()) {
                if method == "CalendarEvent/set" {
                    each_participant(object, None, &mut |p, _| write_roles(p));
                } else if let Some(name) = object.get_mut("name") {
                    if let Some(composed) = name.as_str().map(nfc) { *name = json!(composed); }
                }
            }
        }
    }
}

pub fn incoming(responses: &mut [Value]) {
    for r in responses {
        match r[0].as_str() {
            Some("CalendarEvent/get") => for event in r[1].get_mut("list").and_then(Value::as_array_mut).into_iter().flatten() { read_event(event); },
            Some("CalendarEvent/parse") => for parsed in r[1].get_mut("parsed").and_then(Value::as_object_mut).into_iter().flat_map(|m| m.values_mut()) {
                match parsed {
                    Value::Array(list) => list.iter_mut().for_each(read_event),
                    one => read_event(one),
                }
            },
            _ => {}
        }
    }
}

/// Participants without the fields that only differ by server version, to compare what mdmail
/// planned with what the server stored.
pub fn comparable(event: &Value) -> Value {
    let mut event = event.clone();
    each_participant(&mut event, None, &mut |p, _| { for k in ["role", "isOwner", SENT_ROLES] { p.remove(k); } });
    event
}

fn read_event(event: &mut Value) {
    if let Some(entries) = event.get_mut("entries").and_then(Value::as_array_mut) { entries.iter_mut().for_each(read_event); }
    each_participant(event, None, &mut read_roles);
}

/// Every whole participant in an event or in a patch of one, also in its overrides, with the
/// organizer's address. Keys can be JSON pointers ("recurrenceOverrides/<date>/participants/<id>").
fn each_participant(event: &mut Value, organizer: Option<&str>, f: &mut dyn FnMut(&mut Map<String, Value>, Option<&str>)) {
    let own = event["organizerCalendarAddress"].as_str().map(crate::invite::norm_addr);
    let organizer = own.as_deref().or(organizer);
    let Some(event) = event.as_object_mut() else { return };
    for (key, value) in event {
        let mut path = key.rsplit('/');
        let (last, parent) = (path.next().unwrap_or(""), path.next().unwrap_or(""));
        match (parent, last) {
            ("participants", _) => if let Some(p) = value.as_object_mut() { f(p, organizer); },
            ("recurrenceOverrides", _) => each_participant(value, organizer, f),
            (_, "participants") => for p in value.as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
                if let Some(p) = p.as_object_mut() { f(p, organizer); }
            },
            (_, "recurrenceOverrides") => for o in value.as_object_mut().into_iter().flat_map(|m| m.values_mut()) { each_participant(o, organizer, f); },
            _ => {}
        }
    }
}

/// `roles` from `role` and `isOwner`. An outside invitation can mark any guest as an owner, so the
/// mark counts only for the address the event names as its organizer, when it names one.
fn read_roles(p: &mut Map<String, Value>, organizer: Option<&str>) {
    let rank = p.get("role").and_then(Value::as_str).filter(|r| RANKS.contains(r)).map(String::from);
    let owner = p.get("isOwner") == Some(&json!(true)) && organizer.is_none_or(|o|
        crate::invite::participant_email(&Value::Object(p.clone())).as_deref() == Some(o));
    let sent = p.get("roles").cloned().unwrap_or(Value::Null);
    let mut roles = sent.as_object().cloned().unwrap_or_default();
    if let Some(rank) = rank {
        for r in RANKS { roles.remove(r); }
        // "required" is the default: said only where nothing else is
        if rank != "required" || roles.is_empty() { roles.insert(rank, json!(true)); }
    }
    if owner { roles.insert("owner".into(), json!(true)); }
    let roles = Value::Object(roles);
    if roles == sent || (sent.is_null() && roles == json!({})) { return; }
    p.insert("roles".into(), roles);
    p.insert(SENT_ROLES.into(), sent);
}

fn write_roles(p: &mut Map<String, Value>) {
    if let Some(sent) = p.remove(SENT_ROLES) {
        if sent.is_null() { p.remove("roles"); } else { p.insert("roles".into(), sent); }
        return;
    }
    let has = |r: &str| p.get("roles").is_some_and(|roles| roles[r] == true);
    let rank = ["chair", "optional", "informational"].into_iter().find(|r| has(r));
    let owner = has("owner");
    if let Some(rank) = rank { p.entry("role").or_insert(json!(rank)); }
    if owner { p.entry("isOwner").or_insert(json!(true)); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jmap::Client;
    use std::sync::{Arc, Mutex};

    const CAL: &str = "urn:ietf:params:jmap:calendars";

    /// The invitation as Stalwart 1.4.0 parses it.
    fn invitation() -> Value {
        json!({"@type": "Event", "uid": "u", "organizerCalendarAddress": "mailto:Boss@example.org", "participants": {
            "o": {"calendarAddress": "mailto:boss@example.org", "role": "chair", "isOwner": true, "participationStatus": "accepted"},
            "m": {"calendarAddress": "mailto:me@example.org", "role": "required"},
            "x": {"calendarAddress": "mailto:opt@example.org", "role": "optional"}}})
    }

    fn read(mut event: Value) -> Value { read_event(&mut event); event }

    fn sent(event: Value) -> Value {
        let mut calls = json!([["CalendarEvent/set", {"accountId": "a", "update": {"e": event}}, "s"]]);
        assert!(applies(&calls));
        outgoing(&mut calls);
        calls[0][1]["update"]["e"].clone()
    }

    #[test]
    fn stalwart_1_4_participants_read_like_older_ones() {
        let e = read(invitation());
        assert_eq!(e["participants"]["o"]["roles"], json!({"chair": true, "owner": true}));
        assert_eq!(e["participants"]["m"]["roles"], json!({"required": true}));
        assert_eq!(e["participants"]["x"]["roles"], json!({"optional": true}));
        assert_eq!(crate::calendar::guest_status(&e["participants"]["o"]).0, "Organiser");
        assert!(crate::calendar::participation_in(&e, &["boss@example.org".into()]).is_none(), "an organiser does not answer");
        // events of older servers, and plain ones, stay as they are
        let old = json!({"participants": {"o": {"email": "a@x", "roles": {"owner": true}}, "b": {"email": "b@x", "roles": {"attendee": true}}, "c": {"email": "c@x"}}});
        assert_eq!(read(old.clone()), old);
    }

    #[test]
    fn an_untouched_participant_goes_back_as_it_came() {
        assert_eq!(sent(read(invitation())), invitation());
        let mut mixed = invitation();
        mixed["participants"]["x"]["roles"] = json!({"attendee": true});
        let e = read(mixed.clone());
        assert_eq!(e["participants"]["x"]["roles"], json!({"attendee": true, "optional": true}));
        assert_eq!(sent(e), mixed);
    }

    #[test]
    fn an_owner_mark_from_outside_does_not_make_a_guest_the_organizer() {
        let mut e = invitation();
        e["participants"]["m"]["isOwner"] = json!(true);
        e["recurrenceOverrides"] = json!({"2027-02-02T10:00:00": {"participants/m": {"calendarAddress": "mailto:me@example.org", "isOwner": true},
            "participants/o": {"calendarAddress": "mailto:boss@example.org", "isOwner": true}}});
        let e = read(e);
        assert_eq!(e["participants"]["m"]["roles"], json!({"required": true}));
        let day = &e["recurrenceOverrides"]["2027-02-02T10:00:00"];
        assert!(day["participants/m"]["roles"].is_null());
        assert_eq!(day["participants/o"]["roles"], json!({"owner": true}));
        // an event that names no organizer has only the mark
        let e = read(json!({"participants": {"m": {"email": "me@example.org", "isOwner": true}}}));
        assert_eq!(e["participants"]["m"]["roles"], json!({"owner": true}));
    }

    #[test]
    fn written_participants_carry_both_forms() {
        let people = json!({"o": {"email": "a@x", "roles": {"owner": true}}, "b": {"email": "b@x", "roles": {"attendee": true}},
            "c": {"email": "c@x", "roles": {"attendee": true, "optional": true}}});
        let both = json!({"o": {"email": "a@x", "roles": {"owner": true}, "isOwner": true}, "b": {"email": "b@x", "roles": {"attendee": true}},
            "c": {"email": "c@x", "roles": {"attendee": true, "optional": true}, "role": "optional"}});
        assert_eq!(sent(json!({"participants": people})), json!({"participants": both}));
        assert_eq!(sent(json!({"recurrenceOverrides/2027-02-02T10:00:00": {"participants": people}})),
            json!({"recurrenceOverrides/2027-02-02T10:00:00": {"participants": both}}));
        assert_eq!(sent(json!({"recurrenceOverrides": {"d": {"participants/c": people["c"]}}})),
            json!({"recurrenceOverrides": {"d": {"participants/c": both["c"]}}}));
        // an answer is a patch below a participant, and stays one
        let rsvp = json!({"participants/m/participationStatus": "accepted"});
        assert_eq!(sent(rsvp.clone()), rsvp);
        assert_eq!(comparable(&json!({"participants": both})), json!({"participants": people}));
    }

    #[test]
    fn changing_the_guest_list_keeps_optional_guests_optional() {
        let e = read(invitation());
        let person = |email: &str| crate::cal_editor::Person { name: String::new(), email: email.into() };
        let fields = crate::cal_editor::participant_fields(Some(&e), &[person("opt@example.org"), person("new@example.org")], &["boss@example.org".into()], false);
        let out = sent(Value::Object(fields));
        assert_eq!(out["participants"]["x"]["role"], "optional");
        assert_eq!(out["participants"]["o"]["isOwner"], true);
        let new = out["participants"].as_object().unwrap().values().find(|p| p["email"] == "new@example.org").unwrap();
        assert!(new.get("role").is_none() && new.get("isOwner").is_none());
    }

    #[test]
    fn the_client_translates_both_ways() {
        let seen = Arc::new(Mutex::new(vec![]));
        let log = seen.clone();
        let c = Client::fake("https://mail.example.test", "A", &[CAL], move |calls| {
            log.lock().unwrap().push(calls.clone());
            Ok(vec![match calls[0][0].as_str() {
                Some("CalendarEvent/get") => json!(["CalendarEvent/get", {"list": [invitation()]}, "g"]),
                Some("CalendarEvent/parse") => json!(["CalendarEvent/parse", {"parsed": {"b": [{"@type": "Group", "entries": [invitation()]}]}}, "p"]),
                m => json!([m, {}, "s"]),
            }])
        });
        let got = c.get_all("CalendarEvent/get", "A", &[json!("e")], None).unwrap();
        assert_eq!(got[0]["participants"]["o"]["roles"]["owner"], true);
        let parsed = c.call(json!([["CalendarEvent/parse", {"accountId": "A", "blobIds": ["b"]}, "p"]])).unwrap();
        assert_eq!(parsed[0][1]["parsed"]["b"][0]["entries"][0]["participants"]["x"]["roles"]["optional"], true);
        c.call(json!([["CalendarEvent/set", {"accountId": "A", "create": {"e": got[0]}}, "s"]])).unwrap();
        c.call(json!([["FileNode/set", {"accountId": "A", "create": {"n": {"name": "u\u{308}ber.txt"}}, "update": {"f": {"name": "e\u{301}"}, "g": {"parentId": null}}}, "s"]])).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[2][0][1]["create"]["e"], invitation());
        assert_eq!(seen[3][0][1], json!({"accountId": "A", "create": {"n": {"name": "\u{fc}ber.txt"}}, "update": {"f": {"name": "\u{e9}"}, "g": {"parentId": null}}}));
    }
}
