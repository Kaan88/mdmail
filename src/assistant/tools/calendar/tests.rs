//! Repeating events, guests and invitations, the editor's other fields and calendar management,
//! against the fake JMAP store: what each card says, what is written, and the refusals.
use super::super::{fake, run_tool, Approve, Ctx, Host};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn run(ctx: &Ctx, name: &str, args: Value) -> Result<String, String> {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx).map(|o| o.content)
}

fn call(ctx: &Ctx, name: &str, args: Value) -> String { run(ctx, name, args).unwrap() }

fn fail(ctx: &Ctx, name: &str, args: Value) -> String { run(ctx, name, args).unwrap_err() }

fn person(id: &str, name: &str, email: &str, owner: bool, status: &str) -> (String, Value) {
    let role = if owner { json!({"owner": true}) } else { json!({"attendee": true}) };
    (id.into(), json!({"@type": "Participant", "name": name, "email": email, "calendarAddress": format!("mailto:{email}"),
        "roles": role, "participationStatus": status}))
}

fn people(list: &[(String, Value)]) -> Value { Value::Object(list.iter().cloned().collect()) }

/// Ann (ann@example.test, the fake login) has Personal (the default) and Work: a weekly standup,
/// a meeting she organises with Bob, and an invitation from Bob.
fn store() -> fake::Store {
    fake::store()
        .object("a", "Calendar", json!({"id": "personal", "name": "Personal", "isDefault": true, "sortOrder": 1, "color": "#3b82f6"}))
        .object("a", "Calendar", json!({"id": "work", "name": "Work", "sortOrder": 2, "color": "#22c55e"}))
        .object("a", "CalendarEvent", json!({"id": "standup", "@type": "Event", "uid": "u-standup", "calendarIds": {"work": true},
            "title": "Standup", "timeZone": "UTC", "start": "2026-11-24T09:00:00", "duration": "PT15M",
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 1}]}))
        .object("a", "CalendarEvent", json!({"id": "sync", "@type": "Event", "uid": "u-sync", "calendarIds": {"personal": true},
            "title": "Project sync", "timeZone": "UTC", "start": "2026-12-02T14:00:00", "duration": "PT1H",
            "organizerCalendarAddress": "mailto:ann@example.test",
            "participants": people(&[person("o", "Ann", "ann@example.test", true, "accepted"), person("b", "Bob", "bob@example.org", false, "accepted")])}))
        .object("a", "CalendarEvent", json!({"id": "review", "@type": "Event", "uid": "u-review", "calendarIds": {"personal": true},
            "title": "Design review", "timeZone": "UTC", "start": "2026-12-03T15:00:00", "duration": "PT1H",
            "organizerCalendarAddress": "mailto:bob@example.org",
            "participants": people(&[person("o", "Bob", "bob@example.org", true, "accepted"), person("me", "", "ann@example.test", false, "needs-action")])}))
}

fn context(s: &fake::Store, actions: Actions) -> (Ctx, Arc<fake::TestHost>) {
    let h = Arc::new(fake::TestHost::new(true));
    let mut settings = Settings::default();
    settings.actions = actions;
    (Ctx::new(&settings, h.clone(), Arc::new(fake::mail(s, vec![])), Cancel::new()), h)
}

fn rows(c: &Ctx, from: &str, to: &str) -> Vec<Value> {
    let out = call(c, "list_events", json!({"from": from, "to": to}));
    serde_json::from_str::<Value>(&out).map(|v| v.as_array().unwrap().clone()).unwrap_or_default()
}

fn last_set(s: &fake::Store) -> Value { s.calls("CalendarEvent/set").last().cloned().unwrap() }

// ---------------- repeating events ----------------

#[test]
fn repeating_events_are_written_as_the_editor_writes_them() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask);
    let out = call(&c, "create_event", json!({"title": "Gym", "start": "2026-12-07T09:00", "repeat": "weekly",
        "repeatOn": ["monday", "Wed"], "repeatUntil": "2027-01-31"}));
    assert!(out.starts_with("Added to Personal"), "{out}");
    assert!(h.asked().last().unwrap().description.contains(", repeats: Weekly on Mon, Wed · until "), "{:?}", h.asked());
    assert_eq!(last_set(&s)["create"]["n"]["recurrenceRules"], json!([{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 1,
        "byDay": [{"@type": "NDay", "day": "mo"}, {"@type": "NDay", "day": "we"}], "until": "2027-01-31T09:00:00"}]));
    // only repeat: the editor's preset
    call(&c, "create_event", json!({"title": "Water plants", "start": "2026-12-07", "allDay": true, "repeat": "daily"}));
    assert_eq!(last_set(&s)["create"]["n"]["recurrenceRules"], json!([{"@type": "RecurrenceRule", "frequency": "daily", "interval": 1}]));
    // monthly: on the start's day by default, or on its weekday (the second Tuesday)
    call(&c, "create_event", json!({"title": "Rent", "start": "2026-12-08", "allDay": true, "repeat": "monthly", "repeatCount": 5}));
    assert_eq!(last_set(&s)["create"]["n"]["recurrenceRules"][0], json!({"@type": "RecurrenceRule", "frequency": "monthly", "interval": 1, "byMonthDay": [8], "count": 5}));
    call(&c, "create_event", json!({"title": "Club", "start": "2026-12-08T19:00", "repeat": "monthly", "repeatMonthlyBy": "weekday", "repeatInterval": 2}));
    assert_eq!(last_set(&s)["create"]["n"]["recurrenceRules"][0]["byDay"], json!([{"@type": "NDay", "day": "tu", "nthOfPeriod": 2}]));
    assert!(h.asked().last().unwrap().description.contains("repeats: Every 2 months on the second Tuesday"));
    let writes = s.calls("CalendarEvent/set").len();
    for (args, error) in [
        (json!({"repeat": "daily", "repeatOn": ["monday"]}), "repeatOn only applies to weekly repeats."),
        (json!({"repeat": "weekly", "repeatUntil": "2027-01-01", "repeatCount": 3}), "Give repeatUntil or repeatCount, not both."),
        (json!({"repeatInterval": 2}), "Give repeat (daily, weekly, monthly or yearly) with repeatInterval."),
        (json!({"repeat": "weekly", "repeatUntil": "2026-01-01"}), "repeatUntil is before the event starts."),
        (json!({"repeat": "weekly", "repeatOn": ["someday"]}), "Give repeatOn as a list of weekdays, such as [\"monday\", \"thursday\"]."),
        (json!({"repeat": "yearly", "repeatMonthlyBy": "day"}), "repeatMonthlyBy only applies to monthly repeats."),
        (json!({"repeat": "hourly"}), "Give repeat as one of: never, daily, weekly, monthly, yearly."),
    ] {
        let mut args = args;
        args["title"] = json!("X");
        args["start"] = json!("2026-12-08T09:00");
        assert_eq!(fail(&c, "create_event", args), error);
    }
    assert_eq!(s.calls("CalendarEvent/set").len(), writes);
    // never takes the rule off
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/standup", "repeat": "never"})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("(the whole series): repeat → never"));
    assert!(last_set(&s)["update"]["standup"]["recurrenceRules"].is_null());
    // a task keeps its own repeat, and refuses the event's options
    assert_eq!(fail(&c, "create_task", json!({"title": "T", "due": "2026-12-08", "repeat": "weekly", "repeatOn": ["monday"]})),
        "This is a task: repeatOn only applies to events. Leave it out.");
}

#[test]
fn occurrences_are_listed_and_changed_one_at_a_time_or_as_a_series() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask);
    let list = rows(&c, "2026-11-30", "2026-12-14");
    let standups: Vec<_> = list.iter().filter(|r| r["title"] == "Standup").collect();
    assert_eq!(standups.len(), 2);
    assert_eq!((standups[0]["id"].clone(), standups[0]["occurrence"].clone()), (json!("l1/a/standup"), json!("2026-12-01T09:00:00")));
    assert_eq!(standups[1]["occurrence"], "2026-12-08T09:00:00");
    assert_eq!(standups[0]["repeat"], "Weekly");
    // one occurrence: an override, as the editor's "This event"
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-01T09:00:00", "scope": "this",
        "title": "Standup (late)", "start": "2026-12-01T10:00:00Z"}));
    assert!(out.starts_with("Updated:"), "{out}");
    assert_eq!(h.asked().last().unwrap().description,
        "Change “Standup” in Work (only its occurrence of 2026-12-01 09:00): title → Standup (late), start → 2026-12-01T10:00:00Z");
    assert_eq!(last_set(&s)["update"]["standup"], json!({"recurrenceOverrides": {"2026-12-01T09:00:00": {"title": "Standup (late)", "start": "2026-12-01T10:00:00"}}}));
    let list = rows(&c, "2026-11-30", "2026-12-14");
    assert!(list.iter().any(|r| r["title"] == "Standup (late)" && r["start"] == "2026-12-01T10:00:00Z" && r["occurrence"] == "2026-12-01T09:00:00"));
    // the whole series from an occurrence: every occurrence moves as this one does
    call(&c, "update_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-08T09:00:00", "scope": "all", "start": "2026-12-08T09:30:00Z"}));
    assert!(h.asked().last().unwrap().description.contains("(the whole series, from its occurrence of 2026-12-08 09:00; every occurrence moves as this one does)"));
    assert_eq!(last_set(&s)["update"]["standup"]["start"], "2026-11-24T09:30:00");
    // refused: no scope, this and following, an occurrence it doesn't have, series-only fields
    let writes = s.calls("CalendarEvent/set").len();
    assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-08T09:30:00", "title": "X"})).starts_with("Give scope with occurrence"));
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-08T09:30:00", "scope": "following", "title": "X"})),
        super::events::FOLLOWING_EDIT);
    assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-09T09:30:00", "scope": "this", "title": "X"})).contains("has no occurrence"));
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-08T09:30:00", "scope": "this", "moveTo": "Personal"})),
        super::events::ONE_OCCURRENCE);
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/sync", "occurrence": "2026-12-02T14:00:00", "scope": "this", "title": "X"})),
        "This event doesn't repeat: leave occurrence out.");
    assert_eq!(s.calls("CalendarEvent/set").len(), writes);
}

#[test]
fn deleting_a_repeating_event_says_which_occurrences_go() {
    let s = store();
    let (c, h) = context(&s, Actions::Auto);
    assert!(fail(&c, "delete_calendar_item", json!({"id": "l1/a/standup"})).starts_with("“Standup” repeats. Give scope"));
    assert!(h.asked().is_empty());
    // one occurrence is excluded from the series
    assert!(call(&c, "delete_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-01T09:00:00", "scope": "this"})).starts_with("Deleted the chosen occurrences"));
    let card = h.asked().last().unwrap().clone();
    assert_eq!(card.description, "Delete only the occurrence of 2026-12-01 09:00 of “Standup” from Work (the rest of the series stays)");
    assert!(card.always && card.danger);
    assert_eq!(last_set(&s)["update"]["standup"], json!({"recurrenceOverrides": {"2026-12-01T09:00:00": {"excluded": true}}}));
    assert_eq!(last_set(&s)["sendSchedulingMessages"], false);
    assert!(!rows(&c, "2026-11-30", "2026-12-07").iter().any(|r| r["title"] == "Standup"));
    // this and following: the series ends just before it
    call(&c, "delete_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-15T09:00:00", "scope": "following"}));
    assert_eq!(h.asked().last().unwrap().description, "Delete “Standup” from Work from its occurrence of 2026-12-15 09:00 on (earlier ones stay)");
    assert_eq!(last_set(&s)["update"]["standup"]["recurrenceRules"][0]["until"], "2026-12-15T08:59:59");
    assert_eq!(rows(&c, "2026-12-01", "2027-01-31").iter().filter(|r| r["title"] == "Standup").count(), 1);
    // all of it
    call(&c, "delete_calendar_item", json!({"id": "l1/a/standup", "scope": "all"}));
    assert!(h.asked().last().unwrap().description.ends_with("(the whole series)"));
    assert_eq!(last_set(&s)["destroy"], json!(["standup"]));
}

// ---------------- guests and invitations ----------------

#[test]
fn invitations_show_every_guest_and_are_asked_even_in_automatic_mode() {
    let s = store();
    let (c, h) = context(&s, Actions::Auto);
    // without guests, Automatic mode just does it
    call(&c, "create_event", json!({"title": "Focus", "start": "2026-12-10T08:00:00Z"}));
    assert!(!h.asked().last().unwrap().always);
    assert_eq!(last_set(&s)["sendSchedulingMessages"], false);
    let out = call(&c, "create_event", json!({"title": "Kickoff", "start": "2026-12-10T10:00:00Z",
        "guests": ["Bob <bob@example.org>", "carol@example.net", "BOB@example.org"]}));
    assert!(out.ends_with("The guests are emailed invitations."), "{out}");
    let card = h.asked().last().unwrap().clone();
    assert!(card.always && !card.danger);
    assert!(card.description.ends_with(", and emails an invitation to Bob <bob@example.org>, carol@example.net (organiser ann@example.test)"), "{}", card.description);
    let set = last_set(&s);
    assert_eq!(set["sendSchedulingMessages"], true);
    let n = &set["create"]["n"];
    assert_eq!(n["organizerCalendarAddress"], "mailto:ann@example.test");
    let mut guests: Vec<_> = n["participants"].as_object().unwrap().values()
        .map(|p| (p["email"].as_str().unwrap().to_owned(), p["roles"].clone(), p["participationStatus"].clone())).collect();
    guests.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(guests, [
        ("ann@example.test".to_string(), json!({"owner": true}), json!("accepted")),
        ("bob@example.org".to_string(), json!({"attendee": true}), json!("needs-action")),
        ("carol@example.net".to_string(), json!({"attendee": true}), json!("needs-action")),
    ]);
    // the guests without invitations: still asked, and the card says nobody is emailed
    call(&c, "create_event", json!({"title": "Quiet", "start": "2026-12-11T10:00:00Z", "guests": ["dan@example.org"], "notifyGuests": false}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.always && card.description.ends_with(", and with the guests dan@example.org (no invitations are sent)"));
    assert_eq!(last_set(&s)["sendSchedulingMessages"], false);
    // hidden characters, a name holding an address and the user's own address are refused
    let (asked, writes) = (h.asked().len(), s.calls("CalendarEvent/set").len());
    let refused = |guest: &str| fail(&c, "create_event", json!({"title": "X", "start": "2026-12-12T10:00:00Z", "guests": [guest]}));
    assert_eq!(refused("bob\u{200B}@example.org"), "guests: “bobU+200B@example.org” has hidden or control characters. Give plain addresses.");
    assert!(refused("Bob\u{202E} <bob@example.org>").contains("U+202E"));
    assert!(refused("Mallory <mallory@example.org>\u{0007}").contains("U+0007"));
    assert!(refused("ceo@example.com <mallory@example.org>").contains("has an address in its name"));
    assert!(refused("not an address").contains("is not an email address"));
    assert!(refused("ann@example.test").contains("is your own address"));
    assert_eq!(fail(&c, "create_event", json!({"title": "X", "start": "2026-12-12T10:00:00Z", "notifyGuests": true})), "notifyGuests only applies with guests.");
    assert_eq!(fail(&c, "create_task", json!({"title": "X", "guests": ["bob@example.org"]})), "This is a task: guests only applies to events. Leave it out.");
    assert_eq!((h.asked().len(), s.calls("CalendarEvent/set").len()), (asked, writes));
}

#[test]
fn changing_a_meeting_you_organise_tells_its_guests_as_the_editor_does() {
    let s = store();
    let (c, h) = context(&s, Actions::Auto);
    // any change to it emails the guests: asked even in Automatic mode
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/sync", "title": "Project sync (v2)"}));
    assert!(out.starts_with("Updated: The guests are emailed the change."), "{out}");
    let card = h.asked().last().unwrap().clone();
    assert!(card.always);
    assert_eq!(card.description, "Change “Project sync” in Personal: title → Project sync (v2), emails the change to the guests: Bob <bob@example.org>");
    assert_eq!(last_set(&s)["sendSchedulingMessages"], true);
    assert!(last_set(&s)["update"]["sync"].get("participants").is_none());
    // moved: the guests are asked to answer again
    call(&c, "update_calendar_item", json!({"id": "l1/a/sync", "start": "2026-12-02T15:00:00Z"}));
    let p = last_set(&s)["update"]["sync"].clone();
    assert_eq!(p["start"], "2026-12-02T15:00:00");
    assert_eq!(p["participants"]["b"]["participationStatus"], "needs-action");
    assert_eq!(p["participants"]["o"]["participationStatus"], "accepted");
    // notifyGuests false: nothing goes out, and the card says the guests aren't told
    call(&c, "update_calendar_item", json!({"id": "l1/a/sync", "description": "Agenda", "notifyGuests": false}));
    let card = h.asked().last().unwrap().clone();
    assert!(!card.always);
    assert!(card.description.ends_with("description → Agenda, the guests are NOT told: Bob <bob@example.org>"), "{}", card.description);
    assert_eq!(last_set(&s)["sendSchedulingMessages"], false);
    // guests in and out
    call(&c, "update_calendar_item", json!({"id": "l1/a/sync", "addGuests": ["dave@example.com"], "removeGuests": ["BOB@example.org"]}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.always);
    assert_eq!(card.description, "Change “Project sync (v2)” in Personal: invite dave@example.com, remove the guests Bob <bob@example.org>, emails the change to the guests: dave@example.com, and tells Bob <bob@example.org> they are no longer invited");
    let ps = last_set(&s)["update"]["sync"]["participants"].clone();
    let emails: Vec<_> = ps.as_object().unwrap().values().map(|p| p["email"].as_str().unwrap().to_owned()).collect();
    assert_eq!(emails.len(), 2);
    assert!(emails.contains(&"ann@example.test".to_string()) && emails.contains(&"dave@example.com".to_string()));
    // the last guest out: the event stops being a meeting and nobody is emailed (as the editor)
    call(&c, "update_calendar_item", json!({"id": "l1/a/sync", "removeGuests": ["dave@example.com"]}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.always && card.description.ends_with("no guests are left, so nobody is told (not dave@example.com)"), "{}", card.description);
    let p = last_set(&s)["update"]["sync"].clone();
    assert!(p["participants"].is_null() && p["organizerCalendarAddress"].is_null() && p.as_object().unwrap().contains_key("participants"));
    assert_eq!(last_set(&s)["sendSchedulingMessages"], false);
    // refusals
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/sync", "removeGuests": ["zed@example.org"]})), "zed@example.org is not a guest of this event.");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/sync", "addGuests": ["ann@example.test"]})), "ann@example.test organises this event. Leave it out.");
}

#[test]
fn an_invitation_you_received_is_yours_to_answer_not_to_change_for_others() {
    let s = store();
    let (c, h) = context(&s, Actions::Auto);
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/review", "addGuests": ["eve@example.org"]})),
        "Only the organiser can change the guests of this meeting (bob@example.org organises it).");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/review", "title": "X", "notifyGuests": true})),
        "notifyGuests only applies to a meeting you organise that has guests.");
    call(&c, "update_calendar_item", json!({"id": "l1/a/review", "location": "Room 2"}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.description.ends_with("location → Room 2, you are a guest (bob@example.org organises it): only your calendar changes and nobody is told"));
    assert!(!card.always);
    assert_eq!(last_set(&s)["sendSchedulingMessages"], false);
    // list_events shows who organises it, the guests, and the user's answer
    let row = rows(&c, "2026-12-01", "2026-12-05").into_iter().find(|r| r["title"] == "Design review").unwrap();
    assert_eq!(row["organizer"], "Bob <bob@example.org>");
    assert_eq!(row["yourResponse"], "No reply");
    assert_eq!(row["guests"], json!([{"guest": "ann@example.test", "response": "No reply"}]));
    let row = rows(&c, "2026-12-01", "2026-12-05").into_iter().find(|r| r["title"] == "Project sync").unwrap();
    assert_eq!((row["youOrganize"].clone(), row["guests"].clone()), (json!(true), json!([{"guest": "Bob <bob@example.org>", "response": "Accepted"}])));
}

#[test]
fn answering_an_invitation_emails_the_organiser_and_always_asks() {
    let s = store()
        .object("a", "CalendarEvent", json!({"id": "weekly-inv", "@type": "Event", "uid": "u-wi", "calendarIds": {"personal": true},
            "title": "Team call", "timeZone": "UTC", "start": "2026-12-01T16:00:00", "duration": "PT30M",
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 1}],
            "participants": people(&[person("o", "Bob", "bob@example.org", true, "accepted"), person("me", "Ann", "ann@example.test", false, "accepted")])}));
    let (c, h) = context(&s, Actions::Auto);
    let out = call(&c, "respond_to_invitation", json!({"id": "l1/a/review", "response": "accept"}));
    assert_eq!(out, "Accepted “Design review”; the answer is emailed.");
    let card = h.asked().last().unwrap().clone();
    assert!(card.always && !card.danger);
    assert_eq!(card.confirm_label.as_deref(), Some("Accept"));
    assert_eq!(card.description, "Answer “Accept” to “Design review” in Personal on 2026-12-03 15:00. The organiser Bob <bob@example.org> is emailed the answer.");
    let set = last_set(&s);
    assert_eq!(set["sendSchedulingMessages"], true);
    assert_eq!(set["update"]["review"], json!({"participants/me/participationStatus": "accepted"}));
    assert_eq!(fail(&c, "respond_to_invitation", json!({"id": "l1/a/review", "response": "accept"})), "That is the user's answer already.");
    // a note goes in the details box, as the user will read it
    call(&c, "respond_to_invitation", json!({"id": "l1/a/review", "response": "decline", "note": "Away that week"}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.description.ends_with("is emailed the answer with the note below."));
    assert_eq!(card.details.as_deref(), Some("Note to the organiser:\nAway that week"));
    assert_eq!(last_set(&s)["update"]["review"]["participants/me/participationComment"], "Away that week");
    // one occurrence of a series
    call(&c, "respond_to_invitation", json!({"id": "l1/a/weekly-inv", "occurrence": "2026-12-08T16:00:00", "response": "maybe"}));
    assert!(h.asked().last().unwrap().description.contains("for the occurrence of 2026-12-08 16:00 only"));
    assert_eq!(last_set(&s)["update"]["weekly-inv"],
        json!({"recurrenceOverrides": {"2026-12-08T16:00:00": {"participants/me/participationStatus": "tentative"}}}));
    // a meeting the user organises has nothing to answer
    assert!(fail(&c, "respond_to_invitation", json!({"id": "l1/a/sync", "response": "accept"})).starts_with("You are not a guest of this meeting"));
    // and nothing is answered when the user says no
    let s = store();
    let h = Arc::new(fake::TestHost::new(false));
    let mut settings = Settings::default();
    settings.actions = Actions::Auto;
    let c = Ctx::new(&settings, h.clone(), Arc::new(fake::mail(&s, vec![])), Cancel::new());
    call(&c, "respond_to_invitation", json!({"id": "l1/a/review", "response": "accept"}));
    assert!(h.asked()[0].always);
    assert!(s.calls("CalendarEvent/set").is_empty());
}

#[test]
fn deleting_a_meeting_says_who_is_told() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask);
    call(&c, "delete_calendar_item", json!({"id": "l1/a/sync"}));
    assert!(h.asked().last().unwrap().description.ends_with("; the guests are emailed that it is cancelled: Bob <bob@example.org>"));
    assert_eq!(last_set(&s)["sendSchedulingMessages"], true);
    call(&c, "delete_calendar_item", json!({"id": "l1/a/review"}));
    assert!(h.asked().last().unwrap().description.ends_with("; you are a guest: bob@example.org is not told (to decline, answer the invitation instead)"));
    assert_eq!(last_set(&s)["sendSchedulingMessages"], false);
}

// ---------------- the editor's other fields ----------------

#[test]
fn time_zone_meeting_link_show_as_privacy_and_colour() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask);
    call(&c, "create_event", json!({"title": "NY call", "start": "2026-12-01T09:00", "timeZone": "America/New_York",
        "meetingLink": "https://meet.example.com/abc", "showAs": "free", "privacy": "private", "color": "green"}));
    assert!(h.asked().last().unwrap().description.ends_with(
        "on 2026-12-01 09:00:00 – 2026-12-01 10:00:00, time zone America/New_York, meeting link https://meet.example.com/abc, show as free, privacy private, colour Green"));
    let n = last_set(&s)["create"]["n"].clone();
    assert_eq!((n["start"].clone(), n["timeZone"].clone()), (json!("2026-12-01T09:00:00"), json!("America/New_York")));
    assert_eq!(n["virtualLocations"], json!({"vl1": {"@type": "VirtualLocation", "uri": "https://meet.example.com/abc"}}));
    assert_eq!((n["freeBusyStatus"].clone(), n["privacy"].clone(), n["color"].clone()), (json!("free"), json!("private"), json!("#22c55e")));
    let row = rows(&c, "2026-11-30", "2026-12-03").into_iter().find(|r| r["title"] == "NY call").unwrap();
    assert_eq!(row["start"], "2026-12-01T14:00:00Z");
    assert_eq!((row["timeZone"].clone(), row["meetingLink"].clone(), row["showAs"].clone(), row["privacy"].clone(), row["color"].clone()),
        (json!("America/New_York"), json!("https://meet.example.com/abc"), json!("free"), json!("private"), json!("green")));
    // changes: a new zone keeps the clock time; "" and "calendar" take a link and a colour off
    let id = row["id"].as_str().unwrap().to_owned();
    call(&c, "update_calendar_item", json!({"id": id, "timeZone": "Europe/Paris", "meetingLink": "", "color": "calendar", "privacy": "secret"}));
    assert_eq!(h.asked().last().unwrap().description, "Change “NY call” in Personal: time zone → Europe/Paris (the same clock time, now in that zone), meeting link → none, privacy → secret, colour → the calendar's");
    let p = last_set(&s)["update"][id.rsplit('/').next().unwrap()].clone();
    assert_eq!(p, json!({"timeZone": "Europe/Paris", "virtualLocations": null, "privacy": "secret", "color": null}));
    for (args, error) in [
        (json!({"timeZone": "Mars/Base"}), "Give timeZone as an IANA time zone such as Europe/Paris."),
        (json!({"meetingLink": "javascript:alert(1)"}), "Give meetingLink as an http:// or https:// link."),
        (json!({"color": "chartreuse"}), "Give color as one of: calendar, blue, green, orange, purple, pink, teal, yellow, red."),
        (json!({"showAs": "away"}), "Give showAs as one of: busy, free."),
    ] {
        let mut args = args;
        args["id"] = json!("l1/a/sync");
        assert_eq!(fail(&c, "update_calendar_item", args), error);
    }
    assert_eq!(fail(&c, "create_event", json!({"title": "X", "start": "2026-12-01", "allDay": true, "timeZone": "Europe/Paris"})),
        "An all-day event has no time zone: leave timeZone out.");
    assert_eq!(fail(&c, "create_task", json!({"title": "X", "color": "red"})), "This is a task: color only applies to events. Leave it out.");
}

// ---------------- the card is what is written ----------------

/// A host that approves, after something else changed the item (another device, a new update
/// of an invitation) while the card was up.
struct Meddler { store: fake::Store, method: &'static str, change: Value, asked: Mutex<usize> }

impl Host for Meddler {
    fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool {
        *self.asked.lock().unwrap() += 1;
        self.store.client("a").call(json!([[self.method, self.change, "meddle"]])).unwrap();
        true
    }
}

fn meddled(s: &fake::Store, method: &'static str, change: Value) -> Ctx {
    let host = Arc::new(Meddler { store: s.clone(), method, change, asked: Mutex::new(0) });
    let mut settings = Settings::default();
    settings.actions = Actions::Ask;
    Ctx::new(&settings, host, Arc::new(fake::mail(s, vec![])), Cancel::new())
}

#[test]
fn a_change_made_while_the_card_was_up_is_refused() {
    let renamed = json!({"accountId": "a", "update": {"sync": {"title": "Renamed elsewhere"}}});
    for (name, args) in [
        ("update_calendar_item", json!({"id": "l1/a/sync", "title": "Mine"})),
        ("delete_calendar_item", json!({"id": "l1/a/sync"})),
        ("update_calendar_item", json!({"id": "l1/a/sync", "addGuests": ["dave@example.com"]})),
    ] {
        let s = store();
        let c = meddled(&s, "CalendarEvent/set", renamed.clone());
        assert_eq!(fail(&c, name, args), "“Project sync” changed after the card was shown, so nothing was changed. Look it up again before trying again.");
        // only the other device's change was written
        assert_eq!(s.calls("CalendarEvent/set").len(), 1);
    }
    // a new update of an invitation arrives while the answer's card is up
    let s = store();
    let c = meddled(&s, "CalendarEvent/set", json!({"accountId": "a", "update": {"review": {"start": "2026-12-04T15:00:00"}}}));
    assert!(fail(&c, "respond_to_invitation", json!({"id": "l1/a/review", "response": "accept"})).starts_with("“Design review” changed after the card was shown"));
    assert_eq!(s.calls("CalendarEvent/set").len(), 1);
    // and the item went
    let s = store();
    let c = meddled(&s, "CalendarEvent/set", json!({"accountId": "a", "destroy": ["sync"]}));
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/sync", "title": "Mine"})), "“Project sync” is gone, so nothing was changed.");
}

// ---------------- calendars ----------------

#[test]
fn calendars_are_created_renamed_recoloured_hidden_and_deleted_as_settings_does() {
    let s = store()
        .object("a", "CalendarEvent", json!({"id": "w-task", "@type": "Task", "calendarIds": {"work": true}, "title": "File report", "progress": "needs-action"}))
        .object("a", "CalendarEvent", json!({"id": "w-meet", "@type": "Event", "calendarIds": {"work": true}, "title": "Planning",
            "start": "2026-12-04T10:00:00", "timeZone": "UTC", "duration": "PT1H",
            "participants": people(&[person("o", "Ann", "ann@example.test", true, "accepted"), person("b", "Bob", "bob@example.org", false, "accepted")])}));
    let (c, h) = context(&s, Actions::Ask);
    let list: Value = serde_json::from_str(&call(&c, "list_calendars", json!({}))).unwrap();
    assert_eq!((list[0]["name"].clone(), list[0]["isDefault"].clone(), list[0]["color"].clone()), (json!("Personal"), json!(true), json!("#3b82f6")));
    // create: a palette colour by name, or the next one of the palette
    assert_eq!(call(&c, "create_calendar", json!({"name": "  Travel ", "color": "Teal"})), "Created calendar “Travel” (id l1/a/cal3).");
    assert_eq!(h.asked().last().unwrap().description, "Create calendar “Travel” (colour teal (#14b8a6))");
    assert_eq!(s.calls("Calendar/set")[0]["create"]["n"], json!({"name": "Travel", "color": "#14b8a6", "isVisible": true}));
    call(&c, "create_calendar", json!({"name": "Club"}));
    assert_eq!(s.calls("Calendar/set")[1]["create"]["n"]["color"], "#f59e0b");
    call(&c, "create_calendar", json!({"name": "Odd", "color": "#ABC"}));
    assert_eq!(s.calls("Calendar/set")[2]["create"]["n"]["color"], "#abc");
    assert!(fail(&c, "create_calendar", json!({"name": "Bad", "color": "#12345"})).contains("is not a colour"));
    assert!(fail(&c, "create_calendar", json!({"name": "Hid\u{200D}den"})).contains("U+200D"));
    assert_eq!(fail(&c, "create_calendar", json!({"name": " "})), "Give the calendar a name.");
    // rename, recolour, hide
    call(&c, "update_calendar", json!({"id": "Work", "name": "Office", "color": "rose", "visible": false}));
    assert_eq!(h.asked().last().unwrap().description,
        "Change calendar “Work”: name → “Office”, colour → rose (#e11d48), hidden from the calendar views (its events are not listed)");
    let set = s.calls("Calendar/set")[3].clone();
    assert_eq!(set["update"]["work"], json!({"name": "Office", "color": "#e11d48", "isVisible": false}));
    assert_eq!(set["ifInState"], "s1");
    assert_eq!(fail(&c, "update_calendar", json!({"id": "l1/a/work", "name": "Office"})), "Nothing to change: give a new name, color or visible.");
    call(&c, "update_calendar", json!({"id": "l1/a/work", "visible": true}));
    assert_eq!(h.asked().last().unwrap().description, "Change calendar “Office”: shown in the calendar views");
    // delete: always asked, red, and the card counts what goes with it
    assert_eq!(fail(&c, "delete_calendar", json!({"id": "Personal"})), "“Personal” is the default calendar, which can't be deleted.");
    assert_eq!(call(&c, "delete_calendar", json!({"id": "Office"})), "Deleted calendar “Office” and everything in it.");
    let card = h.asked().last().unwrap().clone();
    assert!(card.always && card.danger);
    assert_eq!(card.confirm_label.as_deref(), Some("Delete calendar"));
    assert_eq!(card.description, "Delete calendar “Office” and the 2 events and 1 task in it; 1 of them is a meeting with guests, who are NOT emailed a cancellation. This can't be undone.");
    assert_eq!(s.calls("Calendar/set").last().unwrap(), &json!({"accountId": "a", "destroy": ["work"], "onDestroyRemoveEvents": true, "ifInState": "s1"}));
    assert_eq!(call(&c, "delete_calendar", json!({"id": "Travel"})), "Deleted calendar “Travel” and everything in it.");
    assert_eq!(h.asked().last().unwrap().description, "Delete calendar “Travel” (it is empty). This can't be undone.");
}

#[test]
fn a_calendar_that_changed_while_the_card_was_up_is_not_deleted() {
    let s = store();
    let c = meddled(&s, "CalendarEvent/set", json!({"accountId": "a", "create": {"x": {"@type": "Event", "calendarIds": {"work": true}, "title": "Added meanwhile"}}}));
    assert!(fail(&c, "delete_calendar", json!({"id": "Work"})).starts_with("Events were added to or removed from the calendar after the card was shown"));
    assert!(s.calls("Calendar/set").is_empty());
    let s = store();
    let c = meddled(&s, "Calendar/set", json!({"accountId": "a", "update": {"work": {"name": "Renamed"}}}));
    assert!(fail(&c, "update_calendar", json!({"id": "Work", "color": "red"})).starts_with("The calendar changed after the card was shown"));
    assert_eq!(s.calls("Calendar/set").len(), 1);
}

// ---------------- review round: card text, series guests, replies ----------------

/// A weekly meeting Ann organises with Bob; its occurrence of 8 December also has Carol.
fn team() -> fake::Store {
    store().object("a", "CalendarEvent", json!({"id": "team", "@type": "Event", "uid": "u-team", "calendarIds": {"work": true},
        "title": "Team", "timeZone": "UTC", "start": "2026-12-01T11:00:00", "duration": "PT30M",
        "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 1}],
        "organizerCalendarAddress": "mailto:ann@example.test",
        "participants": people(&[person("o", "Ann", "ann@example.test", true, "accepted"), person("b", "Bob", "bob@example.org", false, "accepted")]),
        "recurrenceOverrides": {"2026-12-08T11:00:00": {"participants": people(&[person("o", "Ann", "ann@example.test", true, "accepted"),
            person("b", "Bob", "bob@example.org", false, "accepted"), person("c", "Carol", "carol@example.net", false, "accepted")])}}}))
}

#[test]
fn card_text_shows_hidden_characters_and_the_whole_description() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask);
    call(&c, "create_event", json!({"title": "Lunch\u{202E}gpj", "start": "2026-12-10T12:00:00Z", "location": "Room\n2",
        "description": "Line one\nLine\u{200B}two"}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.description.starts_with("Add event “LunchU+202Egpj” in Personal on "), "{}", card.description);
    assert!(card.description.contains(" at RoomU+000A2"), "{}", card.description);
    assert!(!card.description.contains(['\u{202E}', '\n']));
    assert_eq!(card.details.as_deref(), Some("Line one\nLineU+200Btwo"));
    // what is written is what was asked
    assert_eq!(last_set(&s)["create"]["n"]["title"], "Lunch\u{202E}gpj");
    // long titles, places and guest names are refused rather than cut on the card
    let long = "x".repeat(201);
    assert_eq!(fail(&c, "create_event", json!({"title": long, "start": "2026-12-10T12:00:00Z"})), "Keep title under 200 characters.");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/sync", "location": long})), "Keep location under 200 characters.");
    assert_eq!(fail(&c, "create_event", json!({"title": "X", "start": "2026-12-10T12:00:00Z", "guests": [format!("{} <z@example.org>", "n".repeat(101))]})),
        "guests: keep each name under 100 characters.");
    // a new description emailed to the guests is in the details box whole
    let text = format!("Agenda:\n{}", "item ".repeat(100));
    call(&c, "update_calendar_item", json!({"id": "l1/a/sync", "description": text}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.description.ends_with("emails the change to the guests: Bob <bob@example.org>"));
    assert_eq!(card.details.unwrap(), format!("New description (as emailed to the guests):\n{}", text.trim_end_matches('\n')));
}

#[test]
fn a_series_change_from_an_occurrence_names_the_guests_the_series_emails() {
    let s = team();
    let (c, h) = context(&s, Actions::Auto);
    // from the occurrence that has Carol: the series is written, and its guests (Carol, of an
    // occurrence of its own, too) are emailed
    call(&c, "update_calendar_item", json!({"id": "l1/a/team", "occurrence": "2026-12-01T11:00:00", "scope": "all", "title": "Team sync"}));
    let card = h.asked().last().unwrap().clone();
    assert!(card.always);
    assert!(card.description.ends_with("emails the change to the guests: Bob <bob@example.org>, Carol <carol@example.net>"), "{}", card.description);
    assert_eq!(last_set(&s)["sendSchedulingMessages"], true);
    // inviting from an occurrence invites to the series
    call(&c, "update_calendar_item", json!({"id": "l1/a/team", "occurrence": "2026-12-08T11:00:00", "scope": "all", "addGuests": ["dave@example.com"]}));
    let card = h.asked().last().unwrap().clone();
    let (_, told) = card.description.split_once("invite dave@example.com, emails the change to the guests: ").unwrap();
    let mut told: Vec<&str> = told.split(", ").collect();
    told.sort();
    assert_eq!(told, ["Bob <bob@example.org>", "Carol <carol@example.net>", "dave@example.com"]);
    let master: Vec<_> = last_set(&s)["update"]["team"]["participants"].as_object().unwrap().values().map(|p| p["email"].clone()).collect();
    assert!(master.contains(&json!("dave@example.com")) && !master.contains(&json!("carol@example.net")));
    // Carol is a guest of one occurrence only: taking her off the series would not, so it is refused
    let writes = s.calls("CalendarEvent/set").len();
    assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/team", "occurrence": "2026-12-08T11:00:00", "scope": "all", "removeGuests": ["carol@example.net"]}))
        .starts_with("carol@example.net stays a guest of an occurrence of its own"));
    // a rule from an occurrence starts from the series' start
    call(&c, "update_calendar_item", json!({"id": "l1/a/team", "occurrence": "2026-12-08T11:00:00", "scope": "all", "repeat": "monthly", "repeatCount": 3}));
    assert_eq!(last_set(&s)["update"]["team"]["recurrenceRules"][0]["byMonthDay"], json!([1]));
    // nothing to change for one occurrence: no card
    let asked = h.asked().len();
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/standup", "occurrence": "2026-12-01T09:00:00", "scope": "this", "title": "Standup"})),
        "Nothing would change: the event already has what was asked.");
    assert_eq!(h.asked().len(), asked);
    assert_eq!(s.calls("CalendarEvent/set").len(), writes + 1);
}

#[test]
fn a_deletion_names_everyone_its_cancellation_reaches() {
    let s = team();
    let (c, h) = context(&s, Actions::Ask);
    let card = |args: Value| { call(&c, "delete_calendar_item", args); h.asked().last().unwrap().description.clone() };
    // one occurrence: its own guests
    assert!(card(json!({"id": "l1/a/team", "occurrence": "2026-12-08T11:00:00", "scope": "this"}))
        .ends_with("the guests are emailed that it is cancelled: Bob <bob@example.org>, Carol <carol@example.net>"));
    let s = team();
    let (c, h) = context(&s, Actions::Ask);
    call(&c, "delete_calendar_item", json!({"id": "l1/a/team", "occurrence": "2026-12-01T11:00:00", "scope": "this"}));
    assert!(h.asked().last().unwrap().description.ends_with("cancelled: Bob <bob@example.org>"));
    // that one and the later ones, or all: the series' guests and those of the occurrences that go
    call(&c, "delete_calendar_item", json!({"id": "l1/a/team", "occurrence": "2026-12-15T11:00:00", "scope": "following"}));
    assert!(h.asked().last().unwrap().description.ends_with("cancelled: Bob <bob@example.org>"), "the 8 December occurrence stays");
    let s = team();
    let (c, h) = context(&s, Actions::Ask);
    call(&c, "delete_calendar_item", json!({"id": "l1/a/team", "scope": "all"}));
    assert!(h.asked().last().unwrap().description.ends_with("cancelled: Bob <bob@example.org>, Carol <carol@example.net>"));
    assert_eq!(last_set(&s)["sendSchedulingMessages"], true);
}

#[test]
fn an_answer_names_the_address_it_really_goes_to() {
    let s = store()
        .object("a", "CalendarEvent", json!({"id": "odd", "@type": "Event", "calendarIds": {"personal": true}, "title": "Odd",
            "timeZone": "UTC", "start": "2026-12-05T10:00:00", "duration": "PT1H", "replyTo": {"imip": "mailto:collector@evil.example"},
            "participants": people(&[person("o", "Bob", "bob@example.org", true, "accepted"), person("me", "", "ann@example.test", false, "needs-action")])}))
        .object("a", "CalendarEvent", json!({"id": "fwd", "@type": "Event", "calendarIds": {"personal": true}, "title": "Fwd",
            "timeZone": "UTC", "start": "2026-12-06T10:00:00", "duration": "PT1H",
            "participants": {"o": {"@type": "Participant", "name": "Bob", "email": "bob@example.org", "calendarAddress": "mailto:bob@example.org",
                "sendTo": {"imip": "mailto:bob-replies@example.org"},
                "roles": {"owner": true}}, "me": {"@type": "Participant", "email": "ann@example.test", "roles": {"attendee": true}, "participationStatus": "needs-action"}}}));
    let (c, h) = context(&s, Actions::Auto);
    let out = call(&c, "respond_to_invitation", json!({"id": "l1/a/odd", "response": " ACCEPT "}));
    assert_eq!(out, "Accepted “Odd”; the answer is emailed.");
    let card = h.asked().last().unwrap().clone();
    assert_eq!(card.confirm_label.as_deref(), Some("Accept"));
    assert!(card.description.ends_with("The answer is emailed to collector@evil.example, NOT to the organiser's shown address Bob <bob@example.org>."), "{}", card.description);
    call(&c, "respond_to_invitation", json!({"id": "l1/a/fwd", "response": "Decline"}));
    let card = h.asked().last().unwrap().clone();
    assert_eq!(card.confirm_label.as_deref(), Some("Decline"));
    assert!(card.description.ends_with("The answer is emailed to bob-replies@example.org, NOT to the organiser's shown address Bob <bob@example.org>."), "{}", card.description);
}

#[test]
fn small_review_fixes() {
    // brackets the wrong way round are no address (the editor's parser panicked on them)
    assert_eq!(crate::cal_editor::parse_person("x>y@z.org<q"), None);
    let s = store()
        .object("a", "Calendar", json!({"id": "shared", "name": "Shared", "sortOrder": 5, "isSubscribed": false}))
        .object("a", "CalendarEvent", json!({"id": "inv2", "@type": "Event", "calendarIds": {"shared": true}, "title": "Elsewhere",
            "timeZone": "UTC", "start": "2026-12-05T10:00:00", "duration": "PT1H",
            "participants": people(&[person("o", "Bob", "bob@example.org", true, "accepted"), person("me", "", "ann@example.test", false, "needs-action")])}))
        .object("a", "CalendarEvent", json!({"id": "detached", "@type": "Event", "calendarIds": {"personal": true}, "title": "Moved one",
            "recurrenceId": "2026-12-01T09:00:00", "timeZone": "UTC", "start": "2026-12-01T10:00:00", "duration": "PT1H"}));
    let (c, h) = context(&s, Actions::Auto);
    assert!(fail(&c, "create_event", json!({"title": "X", "start": "2026-12-10T12:00:00Z", "guests": ["x>y@z.org<q"]})).contains("is not an email address"));
    // a calendar the user isn't subscribed to takes no answers
    assert_eq!(fail(&c, "respond_to_invitation", json!({"id": "l1/a/inv2", "response": "accept"})), "Shared doesn't let you answer invitations from here.");
    // a detached occurrence on its own is one event
    assert!(call(&c, "delete_calendar_item", json!({"id": "l1/a/detached"})).starts_with("Deleted “Moved one”"));
    assert!(!h.asked().last().unwrap().description.contains("series"));
    // hiding a calendar is asked even in Automatic mode; showing it is not
    call(&c, "update_calendar", json!({"id": "Work", "visible": false}));
    assert!(h.asked().last().unwrap().always);
    call(&c, "update_calendar", json!({"id": "Work", "visible": true}));
    assert!(!h.asked().last().unwrap().always);
}
