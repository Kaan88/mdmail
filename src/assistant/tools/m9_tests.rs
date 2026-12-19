use super::{fake, run_tool, Ctx};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::Arc;

fn call(ctx: &Ctx, name: &str, args: Value) -> String {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx).unwrap().content
}

fn fail(ctx: &Ctx, name: &str, args: Value) -> String {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx).unwrap_err()
}

fn store() -> fake::Store {
    fake::store()
        .object("a", "Calendar", json!({"id": "personal", "name": "Personal", "sortOrder": 2}))
        .object("a", "Calendar", json!({"id": "read-only", "name": "Holidays", "myRights": {"mayWriteAll": false}}))
        .object("a", "Calendar", json!({"id": "disabled", "name": "Disabled", "isVisible": false}))
        .object("a", "Calendar", json!({"id": "tasks", "name": "Tasks", "isTasksOnly": true, "sortOrder": 3}))
        .object("a", "CalendarEvent", json!({"id": "weekly", "@type": "Event", "calendarIds": {"personal": true},
            "title": "Weekly sync", "description": "Example", "start": "2026-11-20T00:00:00", "duration": "P1D",
            "showWithoutTime": true, "recurrenceRules": [{"frequency": "weekly", "count": 3}]}))
        .object("a", "CalendarEvent", json!({"id": "timed", "@type": "Event", "calendarIds": {"personal": true},
            "title": "UTC event", "timeZone": "UTC", "start": "2026-11-25T12:00:00", "duration": "PT1H"}))
        .object("a", "CalendarEvent", json!({"id": "done", "@type": "Task", "calendarIds": {"tasks": true},
            "title": "Done", "progress": "completed"}))
}

fn context(s: &fake::Store, actions: Actions, yes: bool) -> (Ctx, Arc<fake::TestHost>) {
    let h = Arc::new(fake::TestHost::new(yes));
    let mut settings = Settings::default();
    settings.actions = actions;
    (Ctx::new(&settings, h.clone(), Arc::new(fake::mail(s, vec![])), Cancel::new()), h)
}

#[test]
fn event_and_task_queries_return_occurrences_timestamps_and_completed_flags() {
    let s = store();
    let (c, _) = context(&s, Actions::Off, true);
    let list: Value = serde_json::from_str(&call(&c, "list_calendars", json!({}))).unwrap();
    assert!(list.as_array().unwrap().iter().any(|c| c["name"] == "Holidays" && c["readOnly"] == true));
    assert!(list.as_array().unwrap().iter().any(|c| c["name"] == "Tasks" && c["supportsEvents"] == false));
    let list: Value = serde_json::from_str(&call(&c, "list_events", json!({"from": "2026-11-19", "to": "2026-12-05"}))).unwrap();
    assert_eq!(list[0]["start"], "2026-11-20");
    assert_eq!(list[0]["end"], "2026-11-21");
    assert_eq!(list[0]["recurring"], true);
    assert_eq!(list[1]["start"], "2026-11-25T12:00:00Z");
    assert_eq!(list[2]["id"], "l1/a/weekly");
    assert_eq!(list[2]["start"], "2026-11-27");
    assert_eq!(call(&c, "list_tasks", json!({})), "No tasks.");
    let tasks: Value = serde_json::from_str(&call(&c, "list_tasks", json!({"includeCompleted": true}))).unwrap();
    assert_eq!(tasks[0]["kind"], "task");
    assert_eq!(tasks[0]["completed"], true);
}

#[test]
fn creates_default_durations_and_updates_keep_duration_and_series_scope() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask, true);
    assert!(call(&c, "create_event", json!({"title": "Meeting", "start": "2026-11-30T14:30"})).starts_with("Added to Personal"));
    assert!(call(&c, "create_event", json!({"title": "All day", "start": "2026-11-30", "end": "2026-11-30", "allDay": true})).starts_with("Added"));
    assert!(call(&c, "create_task", json!({"title": "Pay rent", "due": "2026-12-01", "calendar": "Tasks"})).starts_with("Added to Tasks"));
    let writes = s.calls("CalendarEvent/set");
    assert_eq!(writes[0]["create"]["n"]["duration"], "PT1H");
    assert_eq!(writes[1]["create"]["n"]["duration"], "P1D");
    assert_eq!(writes[2]["create"]["n"]["@type"], "Task");
    assert_eq!(writes[2]["create"]["n"]["due"], "2026-12-01T00:00:00");
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/weekly", "start": "2026-12-09"})).starts_with("Updated:"));
    assert_eq!(s.calls("CalendarEvent/set")[3]["update"]["weekly"]["duration"], "P1D");
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/done", "completed": false})).starts_with("Updated:"));
    assert_eq!(s.calls("CalendarEvent/set")[4]["update"]["done"]["percentComplete"], 0);
    assert!(call(&c, "delete_calendar_item", json!({"id": "l1/a/weekly", "scope": "all"})).starts_with("Deleted"));
    assert!(h.asked().last().unwrap().description.contains("the whole series"));
    assert!(s.calls("CalendarEvent/set").iter().all(|r| r["sendSchedulingMessages"] == false));
}

fn reminder_store() -> fake::Store {
    store()
        .object("a", "CalendarEvent", json!({"id": "rent", "@type": "Task", "calendarIds": {"tasks": true}, "title": "Pay rent",
            "progress": "needs-action", "due": "2026-12-01T09:00:00", "timeZone": "UTC", "showWithoutTime": false,
            "alerts": {"alert1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT60M", "relativeTo": "end"}, "action": "display"},
                "set": {"@type": "Alert", "trigger": {"@type": "AbsoluteTrigger", "when": "2026-11-30T08:00:00Z"}, "action": "display"}}}))
        .object("a", "CalendarEvent", json!({"id": "someday", "@type": "Task", "calendarIds": {"tasks": true}, "title": "Someday",
            "progress": "needs-action"}))
}

fn task_row(c: &Ctx, id: &str) -> Value {
    let tasks: Value = serde_json::from_str(&call(c, "list_tasks", json!({}))).unwrap();
    tasks.as_array().unwrap().iter().find(|t| t["id"] == format!("l1/a/{id}")).cloned().unwrap()
}

#[test]
fn task_reminders_read_set_change_and_remove() {
    let s = reminder_store();
    let (c, h) = context(&s, Actions::Ask, true);
    // read: minutes before the due time, and a count of the ones in another form
    let rent = task_row(&c, "rent");
    assert_eq!(rent["reminders"], json!([60]));
    assert_eq!(rent["otherReminders"], 1);
    assert!(task_row(&c, "someday").get("reminders").is_none());
    // set on create, as the task editor writes it: before the due time (`end`)
    let added = call(&c, "create_task", json!({"title": "File taxes", "due": "2026-12-10T12:00", "calendar": "Tasks", "reminders": [1440, 0]}));
    assert!(added.starts_with("Added to Tasks"), "{added}");
    assert!(h.asked().last().unwrap().description.ends_with("reminders: when due, 1 day before"));
    let created = &s.calls("CalendarEvent/set")[0]["create"]["n"];
    let alerts: Vec<_> = created["alerts"].as_object().unwrap().values().map(|a| a["trigger"].clone()).collect();
    assert_eq!(alerts, [json!({"@type": "OffsetTrigger", "offset": "PT0S", "relativeTo": "end"}),
        json!({"@type": "OffsetTrigger", "offset": "-PT1440M", "relativeTo": "end"})]);
    assert_eq!(created["useDefaultAlerts"], false);
    // change: an unchanged reminder keeps its alert and id, a new one is added, and the reminder at
    // a set time (which minutes can't express) stays under its id, as in the editors
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/rent", "reminders": [15, 60]}));
    assert!(out.starts_with("Updated:"), "{out}");
    assert!(h.asked().last().unwrap().description.ends_with(
        "reminders → 15 minutes before, 1 hour before (keeps 1 other reminder, at a set time, by email or in another form)"));
    let patch = s.calls("CalendarEvent/set")[1]["update"]["rent"].clone();
    let alerts = patch["alerts"].as_object().unwrap();
    assert_eq!(alerts.len(), 3);
    assert_eq!(alerts["alert1"]["trigger"]["offset"], "-PT60M");
    assert_eq!(alerts["set"]["trigger"]["@type"], "AbsoluteTrigger");
    assert_eq!(alerts["alert2"]["trigger"], json!({"@type": "OffsetTrigger", "offset": "-PT15M", "relativeTo": "end"}));
    let rent = task_row(&c, "rent");
    assert_eq!((rent["reminders"].clone(), rent["otherReminders"].clone()), (json!([15, 60]), json!(1)));
    assert!(out.contains("\"reminders\""));
    // remove: the minute reminders go, the other one stays, and the card says so
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/rent", "reminders": []})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("reminders → none (keeps 1 other reminder, at a set time, by email or in another form)"));
    let alerts = s.calls("CalendarEvent/set")[2]["update"]["rent"]["alerts"].clone();
    assert_eq!(alerts.as_object().unwrap().keys().collect::<Vec<_>>(), ["set"]);
    let rent = task_row(&c, "rent");
    assert!(rent.get("reminders").is_none());
    assert_eq!(rent["otherReminders"], 1);
}

#[test]
fn reminder_updates_keep_email_and_start_relative_alerts() {
    let s = store()
        .object("a", "CalendarEvent", json!({"id": "call", "@type": "Event", "calendarIds": {"personal": true}, "title": "Call",
            "timeZone": "UTC", "start": "2026-11-26T09:00:00", "duration": "PT30M",
            "alerts": {"mail": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT1H"}, "action": "email"},
                "after": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "PT5M", "relativeTo": "end"}, "action": "display"},
                "a10": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT10M"}, "action": "display"}}}))
        .object("a", "CalendarEvent", json!({"id": "essay", "@type": "Task", "calendarIds": {"tasks": true}, "title": "Essay",
            "progress": "needs-action", "start": "2026-12-01T09:00:00", "due": "2026-12-05T09:00:00", "timeZone": "UTC",
            "alerts": {"s": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT30M", "relativeTo": "start"}, "action": "display"}}}));
    let (c, h) = context(&s, Actions::Ask, true);
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/call", "reminders": [5]})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.contains("(keeps 2 other reminders"));
    let alerts = s.calls("CalendarEvent/set")[0]["update"]["call"]["alerts"].clone();
    let mut keys: Vec<_> = alerts.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["after", "alert1", "mail"]);
    assert_eq!(alerts["alert1"]["trigger"]["offset"], "-PT5M");
    // a task's reminder from its start is not one the minutes before the due time can say: kept
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/essay", "reminders": [60]})).starts_with("Updated:"));
    let alerts = s.calls("CalendarEvent/set")[1]["update"]["essay"]["alerts"].clone();
    assert_eq!(alerts["s"]["trigger"]["relativeTo"], "start");
    assert_eq!(alerts.as_object().unwrap().len(), 2);
}

#[test]
fn task_reminders_need_a_due_date() {
    let s = reminder_store();
    let (c, h) = context(&s, Actions::Ask, true);
    let bad = super::calendar::TASK_NEEDS_DUE;
    assert_eq!(fail(&c, "create_task", json!({"title": "No date", "calendar": "Tasks", "reminders": [10]})), bad);
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/someday", "reminders": [10]})), bad);
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/rent", "due": "", "reminders": [10]})), bad);
    for wrong in [json!([-5]), json!(["soon"]), json!(15), json!([527_041])] {
        assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/rent", "reminders": wrong})).contains("before"));
    }
    assert!(h.asked().is_empty());
    assert!(s.calls("CalendarEvent/set").is_empty());
    // none at all is fine without a due date
    assert!(call(&c, "create_task", json!({"title": "No date", "calendar": "Tasks", "reminders": []})).starts_with("Added"));
    // a due date given in the same change is the anchor
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/someday", "due": "2026-12-05", "reminders": [30]})).starts_with("Updated:"));
    assert_eq!(task_row(&c, "someday")["reminders"], json!([30]));
    // clearing the due date takes the reminders off, as the task editor does
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/rent", "due": ""})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with(
        "reminders → none, as they need a due date (keeps 1 other reminder, at a set time, by email or in another form)"));
    let patch = s.calls("CalendarEvent/set").last().unwrap()["update"]["rent"].clone();
    // the reminder before the due date goes; the one at a set time stays
    assert!(patch["due"].is_null());
    assert_eq!(patch["alerts"].as_object().unwrap().keys().collect::<Vec<_>>(), ["set"]);
}

#[test]
fn event_reminders_use_the_same_minutes() {
    let s = store()
        .object("a", "Calendar", json!({"id": "work", "name": "Work", "sortOrder": 9,
            "defaultAlertsWithTime": {"d1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT10M"}, "action": "display"}}}))
        .object("a", "CalendarEvent", json!({"id": "standup", "@type": "Event", "calendarIds": {"work": true}, "title": "Standup",
            "timeZone": "UTC", "start": "2026-11-26T09:00:00", "duration": "PT15M", "useDefaultAlerts": true}));
    let (c, h) = context(&s, Actions::Ask, true);
    let list: Value = serde_json::from_str(&call(&c, "list_events", json!({"from": "2026-11-25", "to": "2026-11-28"}))).unwrap();
    let standup = list.as_array().unwrap().iter().find(|e| e["title"] == "Standup").unwrap();
    assert_eq!(standup["reminders"], json!([10]));
    assert!(call(&c, "create_event", json!({"title": "Review", "start": "2026-11-30T14:30", "calendar": "Work", "reminders": [90, 2880]})).starts_with("Added"));
    assert!(h.asked().last().unwrap().description.ends_with("reminders: 90 minutes before, 2 days before"));
    let created = &s.calls("CalendarEvent/set")[0]["create"]["n"];
    let offsets: Vec<_> = created["alerts"].as_object().unwrap().iter().map(|(id, a)| {
        assert_ne!(id, "d1");
        assert_eq!(a["trigger"]["relativeTo"], "start");
        a["trigger"]["offset"].clone()
    }).collect();
    assert_eq!(offsets, [json!("-PT90M"), json!("-P2D")]);
    // the calendar's defaults become the event's own reminders, under ids of its own
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/standup", "reminders": [5]})).starts_with("Updated:"));
    let patch = &s.calls("CalendarEvent/set")[1]["update"]["standup"];
    assert_eq!(patch["useDefaultAlerts"], false);
    assert_eq!(patch["alerts"].as_object().unwrap().keys().collect::<Vec<_>>(), ["alert1"]);
    assert_eq!(patch["alerts"]["alert1"]["trigger"]["offset"], "-PT5M");
}

fn task_store() -> fake::Store {
    reminder_store()
        .object("a", "Calendar", json!({"id": "errands", "name": "Errands", "isTasksOnly": true, "sortOrder": 4}))
        .object("a", "CalendarEvent", json!({"id": "trip", "@type": "Task", "uid": "u-trip", "calendarIds": {"tasks": true}, "title": "Plan trip",
            "progress": "in-process", "priority": 1, "due": "2026-12-20T00:00:00", "showWithoutTime": true, "start": "2026-12-10T00:00:00",
            "checklist": [{"title": "Book hotel", "done": true}, {"title": "Buy tickets", "done": false}]}))
        .object("a", "CalendarEvent", json!({"id": "pack", "@type": "Task", "uid": "u-pack", "calendarIds": {"tasks": true}, "title": "Pack bags",
            "progress": "needs-action", "relatedTo": {"u-trip": {"@type": "Relation", "relation": {"parent": true}}}}))
        .object("a", "CalendarEvent", json!({"id": "milk", "@type": "Task", "uid": "u-milk", "calendarIds": {"errands": true}, "title": "Buy milk",
            "progress": "needs-action", "due": "2026-12-02T00:00:00", "showWithoutTime": true, "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 1}]}))
}

fn tasks_of(c: &Ctx, args: Value) -> Vec<Value> {
    let out = call(c, "list_tasks", args);
    if out == "No tasks." { return vec![]; }
    serde_json::from_str::<Value>(&out).unwrap().as_array().unwrap().clone()
}

fn titles(rows: &[Value]) -> Vec<String> { rows.iter().map(|r| r["title"].as_str().unwrap().to_owned()).collect() }

#[test]
fn list_tasks_shows_task_fields_and_filters() {
    let s = task_store();
    let (c, _) = context(&s, Actions::Off, true);
    let trip = task_row(&c, "trip");
    assert_eq!(trip["status"], "in progress");
    assert_eq!(trip["priority"], "high");
    assert_eq!(trip["start"], "2026-12-10");
    assert_eq!(trip["due"], "2026-12-20");
    assert_eq!(trip["steps"], json!([{"title": "Book hotel", "done": true}, {"title": "Buy tickets", "done": false}]));
    assert_eq!(task_row(&c, "pack")["parent"], "l1/a/trip");
    assert_eq!(task_row(&c, "milk")["repeat"], "weekly");
    assert_eq!(task_row(&c, "someday")["status"], "not started");
    assert!(task_row(&c, "someday").get("priority").is_none());
    assert_eq!(titles(&tasks_of(&c, json!({"calendar": "Errands"}))), ["Buy milk"]);
    assert_eq!(titles(&tasks_of(&c, json!({"parent": "l1/a/trip"}))), ["Pack bags"]);
    assert!(tasks_of(&c, json!({"parent": "l1/a/pack"})).is_empty());
    assert_eq!(titles(&tasks_of(&c, json!({"from": "2026-11-30", "to": "2026-12-03"}))), ["Pay rent", "Buy milk"]);
    assert_eq!(titles(&tasks_of(&c, json!({"text": "tickets"}))), ["Plan trip"]);
    assert_eq!(fail(&c, "list_tasks", json!({"calendar": "Nowhere"})), "No task list called Nowhere.");
    assert_eq!(fail(&c, "list_tasks", json!({"parent": "l1/a/missing"})), "No task with id l1/a/missing.");
}

#[test]
fn create_task_takes_start_priority_status_repeat_steps_and_parent() {
    let s = task_store();
    let (c, h) = context(&s, Actions::Ask, true);
    let out = call(&c, "create_task", json!({"title": "Report", "calendar": "Tasks", "due": "2026-12-10", "start": "2026-12-01",
        "priority": "low", "status": "in progress", "repeat": "weekly", "repeatInterval": 2,
        "steps": ["Draft", {"title": "Send", "done": false}]}));
    assert!(out.starts_with("Added to Tasks"), "{out}");
    assert_eq!(h.asked().last().unwrap().description,
        "Add task “Report” to Tasks, due 2026-12-10, starts 2026-12-01, priority low, status in progress, repeats weekly (every 2), steps: Draft; Send");
    let n = s.calls("CalendarEvent/set")[0]["create"]["n"].clone();
    assert_eq!(n["start"], "2026-12-01T00:00:00");
    assert_eq!(n["due"], "2026-12-10T00:00:00");
    assert_eq!(n["priority"], 9);
    assert_eq!(n["progress"], "in-process");
    assert_eq!(n["recurrenceRules"][0]["frequency"], "weekly");
    assert_eq!(n["recurrenceRules"][0]["interval"], 2);
    assert_eq!(n["checklist"], json!([{"title": "Draft", "done": false}, {"title": "Send", "done": false}]));
    assert!(n.as_object().unwrap().values().all(|v| !v.is_null()));
    // a repeating task with only a due date repeats from it (the task editor's rule)
    call(&c, "create_task", json!({"title": "Water plants", "due": "2026-12-03", "repeat": "daily"}));
    assert_eq!(s.calls("CalendarEvent/set")[1]["create"]["n"]["start"], "2026-12-03T00:00:00");
    // a subtask goes in its parent's list, linked to it
    let out = call(&c, "create_task", json!({"title": "Renew passport", "parent": "l1/a/trip"}));
    assert!(out.starts_with("Added to Tasks"), "{out}");
    assert!(h.asked().last().unwrap().description.contains("as a subtask of “Plan trip”"));
    let n = &s.calls("CalendarEvent/set")[2]["create"]["n"];
    assert_eq!(n["calendarIds"], json!({"tasks": true}));
    assert_eq!(n["relatedTo"]["u-trip"]["relation"]["parent"], true);
    let asked = h.asked().len();
    assert_eq!(fail(&c, "create_task", json!({"title": "X", "parent": "l1/a/trip", "calendar": "Errands"})),
        "A subtask goes in its parent's list (Tasks). Leave calendar out.");
    assert_eq!(fail(&c, "create_task", json!({"title": "X", "repeat": "daily"})),
        "A repeating task repeats from its due date: give the task a due date (due) as well.");
    assert!(fail(&c, "create_task", json!({"title": "X", "priority": "urgent"})).starts_with("Give priority as one of: none, high, normal, low"));
    assert!(fail(&c, "create_task", json!({"title": "X", "repeatInterval": 3})).contains("with repeatInterval"));
    assert_eq!(fail(&c, "create_task", json!({"title": "X", "location": "Home"})), "This is a task: location only applies to events. Leave it out.");
    assert_eq!(fail(&c, "create_event", json!({"title": "X", "start": "2026-12-01", "due": "2026-12-02"})), "This is an event: due only applies to tasks. Leave it out.");
    assert_eq!(h.asked().len(), asked);
    assert_eq!(s.calls("CalendarEvent/set").len(), 3);
}

#[test]
fn update_changes_task_fields_and_moves_only_with_move_to() {
    let s = task_store();
    let (c, h) = context(&s, Actions::Ask, true);
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/trip", "priority": "normal", "status": "not started",
        "steps": [{"title": "Book hotel", "done": true}]}));
    assert!(out.starts_with("Updated:"), "{out}");
    let p = s.calls("CalendarEvent/set")[0]["update"]["trip"].clone();
    assert_eq!((p["priority"].clone(), p["progress"].clone(), p["percentComplete"].clone()), (json!(5), json!("needs-action"), json!(0)));
    assert_eq!(p["checklist"], json!([{"title": "Book hotel", "done": true}]));
    assert_eq!(task_row(&c, "trip")["priority"], "normal");
    // `calendar` only finds the item; moveTo moves it, within the account
    call(&c, "update_calendar_item", json!({"id": "l1/a/someday", "calendar": "Tasks", "title": "Someday soon"}));
    assert!(s.calls("CalendarEvent/set")[1]["update"]["someday"].get("calendarIds").is_none());
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/someday", "moveTo": "Errands"})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("move to Errands"));
    // only the membership moves (the editor's calendar_move_patch), other links stay
    assert_eq!(s.calls("CalendarEvent/set")[2]["update"]["someday"], json!({"calendarIds/tasks": null, "calendarIds/errands": true}));
    assert_eq!(task_row(&c, "someday")["calendarName"], "Errands");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/timed", "moveTo": "Personal"})), "It is already in Personal.");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/timed", "moveTo": "Errands"})), "Errands can't take this event.");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/rent", "moveTo": "Tasks"})), "It is already in Tasks.");
    assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/rent", "moveTo": "Nowhere"})).starts_with("No task list called Nowhere"));
    // repeat: never takes the rule (and its occurrences' changes) off
    call(&c, "update_calendar_item", json!({"id": "l1/a/milk", "repeat": "never"}));
    let p = s.calls("CalendarEvent/set").last().unwrap()["update"]["milk"].clone();
    assert!(p["recurrenceRules"].is_null() && p["recurrenceOverrides"].is_null());
    // fields of the other kind are refused, not dropped
    let writes = s.calls("CalendarEvent/set").len();
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/rent", "location": "Bank"})), "This is a task: location only applies to events. Leave it out.");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/timed", "due": "2026-12-01", "completed": true})),
        "This is an event: due, completed only apply to tasks. Leave them out.");
    assert_eq!(s.calls("CalendarEvent/set").len(), writes);
}

#[test]
fn completing_a_repeating_task_ticks_off_one_occurrence() {
    let s = task_store();
    let (c, h) = context(&s, Actions::Ask, true);
    // listed as the Tasks list shows it: the next open occurrence
    assert_eq!(task_row(&c, "milk")["due"], "2026-12-02");
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/milk", "completed": true}));
    assert!(out.starts_with("Updated:"), "{out}");
    assert_eq!(h.asked().last().unwrap().description, "Change “Buy milk” in Errands: ticks off the occurrence due 2026-12-02; the series goes on");
    let p = s.calls("CalendarEvent/set")[0]["update"]["milk"].clone();
    assert!(p.get("progress").is_none(), "{p}");
    assert_eq!(p["recurrenceOverrides"]["2026-12-02T00:00:00"]["progress"], "completed");
    // the returned task is the next occurrence, still open: nothing invites a second tick
    let back: Value = serde_json::from_str(out.trim_start_matches("Updated: ")).unwrap();
    assert_eq!((back["due"].clone(), back["completed"].clone()), (json!("2026-12-09"), json!(false)));
    assert_eq!(task_row(&c, "milk")["due"], "2026-12-09");
    assert_eq!(titles(&tasks_of(&c, json!({"from": "2026-12-08", "to": "2026-12-11"}))), ["Buy milk"]);
    // a second tick goes to the next occurrence, under its own override path
    call(&c, "update_calendar_item", json!({"id": "l1/a/milk", "status": "completed"}));
    assert!(h.asked().last().unwrap().description.contains("ticks off the occurrence due 2026-12-09"));
    let p = s.calls("CalendarEvent/set")[1]["update"]["milk"].clone();
    assert_eq!(p, json!({"recurrenceOverrides/2026-12-09T00:00:00": {"progress": "completed"}}));
    assert_eq!(task_row(&c, "milk")["due"], "2026-12-16");
    // "not started" on an open series is the series' own status, not a reopen
    call(&c, "update_calendar_item", json!({"id": "l1/a/milk", "status": "not started"}));
    let p = s.calls("CalendarEvent/set")[2]["update"]["milk"].clone();
    assert_eq!(p["progress"], "needs-action");
    assert!(p.as_object().unwrap().keys().all(|k| !k.starts_with("recurrenceOverrides")));
    assert!(h.asked().last().unwrap().description.contains("(the whole series)"));
}

#[test]
fn reopening_a_finished_series_reopens_its_last_occurrence() {
    let s = fake::store()
        .object("a", "Calendar", json!({"id": "tasks", "name": "Tasks", "isTasksOnly": true}))
        .object("a", "CalendarEvent", json!({"id": "pills", "@type": "Task", "uid": "u-p", "calendarIds": {"tasks": true}, "title": "Pills",
            "progress": "completed", "due": "2026-12-01T00:00:00", "start": "2026-12-01T00:00:00", "showWithoutTime": true,
            "recurrenceRule": {"@type": "RecurrenceRule", "frequency": "daily", "count": 2},
            "recurrenceOverrides": {"2026-12-01T00:00:00": {"progress": "completed"}, "2026-12-02T00:00:00": {"progress": "completed"}}}));
    let (c, h) = context(&s, Actions::Ask, true);
    // the singular recurrenceRule counts as a rule
    let row = tasks_of(&c, json!({"includeCompleted": true}))[0].clone();
    assert_eq!((row["repeat"].clone(), row["recurring"].clone()), (json!("Daily · 2 occurrences"), json!(true)));
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/pills", "completed": false})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.contains("reopens the series and its occurrence of 2026-12-02"));
    let p = s.calls("CalendarEvent/set")[0]["update"]["pills"].clone();
    assert_eq!(p["progress"], "needs-action");
    assert_eq!(p["recurrenceOverrides/2026-12-02T00:00:00"]["progress"], "needs-action");
    // repeat writes the key the task uses
    call(&c, "update_calendar_item", json!({"id": "l1/a/pills", "repeat": "weekly"}));
    let p = s.calls("CalendarEvent/set")[1]["update"]["pills"].clone();
    assert_eq!(p["recurrenceRule"]["frequency"], "weekly");
    assert!(p.get("recurrenceRules").is_none());
    call(&c, "update_calendar_item", json!({"id": "l1/a/pills", "repeat": "never"}));
    let p = s.calls("CalendarEvent/set")[2]["update"]["pills"].clone();
    assert!(p["recurrenceRule"].is_null() && p.as_object().unwrap().contains_key("recurrenceRule"));
}

#[test]
fn task_dates_keep_the_due_dates_form_and_a_series_start_follows_its_due() {
    let s = task_store()
        .object("a", "CalendarEvent", json!({"id": "call", "@type": "Task", "uid": "u-c", "calendarIds": {"tasks": true}, "title": "Call bank",
            "progress": "needs-action", "due": "2026-12-04T15:00:00", "showWithoutTime": false}));
    let (c, h) = context(&s, Actions::Ask, true);
    // a date-only start on a timed task leaves its due time (showWithoutTime, timeZone) alone
    call(&c, "update_calendar_item", json!({"id": "l1/a/call", "start": "2026-12-02"}));
    let p = s.calls("CalendarEvent/set")[0]["update"]["call"].clone();
    assert_eq!(p, json!({"start": "2026-12-02T00:00:00"}));
    assert!(task_row(&c, "call")["due"].as_str().unwrap().contains('T'));
    // a timed start on an all-day task stays a date
    call(&c, "update_calendar_item", json!({"id": "l1/a/trip", "start": "2026-12-11T09:30"}));
    assert!(h.asked().last().unwrap().description.ends_with("start → 2026-12-11 (a date, as the task's due date has no time)"));
    assert_eq!(s.calls("CalendarEvent/set")[1]["update"]["trip"], json!({"start": "2026-12-11T00:00:00"}));
    // a repeating task whose start is its due date moves both
    call(&c, "update_calendar_item", json!({"id": "l1/a/milk", "start": "2026-12-02"}));
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/milk", "due": "2026-12-03"}));
    assert!(out.starts_with("Updated:"), "{out}");
    assert!(h.asked().last().unwrap().description.contains("start moves with it to 2026-12-03"));
    let p = s.calls("CalendarEvent/set")[3]["update"]["milk"].clone();
    assert_eq!((p["due"].clone(), p["start"].clone()), (json!("2026-12-03T00:00:00"), json!("2026-12-03T00:00:00")));
    // a task that starts repeating gets its due date as start, and the card says so
    call(&c, "update_calendar_item", json!({"id": "l1/a/rent", "repeat": "monthly"}));
    assert!(h.asked().last().unwrap().description.contains("starts with its due date (2026-12-01T09:00:00) so it can repeat"));
    // wrong types are refused rather than printed and skipped; completed is not a create_task field
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/call", "due": 5})), "Give due as text.");
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/call", "completed": "yes"})), "Give completed as true or false.");
    assert!(fail(&c, "create_task", json!({"title": "Done already", "completed": true})).starts_with("create_task takes status"));
    // steps read as steps on the card
    call(&c, "update_calendar_item", json!({"id": "l1/a/call", "steps": [{"title": "Find card", "done": true}, "Dial"]}));
    assert!(h.asked().last().unwrap().description.ends_with("steps → Find card (done); Dial"));
}

#[test]
fn move_to_keeps_other_calendars_and_new_reminders_avoid_both_calendars_default_ids() {
    let s = store()
        .object("a", "Calendar", json!({"id": "work", "name": "Work", "sortOrder": 9,
            "defaultAlertsWithTime": {"alert1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT10M"}, "action": "display"}}}))
        .object("a", "Calendar", json!({"id": "club", "name": "Club", "sortOrder": 10,
            "defaultAlertsWithTime": {"alert2": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT20M"}, "action": "display"}}}))
        .object("a", "CalendarEvent", json!({"id": "both", "@type": "Event", "calendarIds": {"personal": true, "work": true}, "title": "Shared",
            "timeZone": "UTC", "start": "2026-11-26T09:00:00", "duration": "PT1H"}));
    let (c, h) = context(&s, Actions::Ask, true);
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/both", "calendar": "Personal", "moveTo": "Club", "reminders": [30]}));
    assert!(out.starts_with("Updated:"), "{out}");
    assert!(h.asked().last().unwrap().description.contains("move to Club"));
    let p = s.calls("CalendarEvent/set")[0]["update"]["both"].clone();
    assert!(p["calendarIds/personal"].is_null() && p.as_object().unwrap().contains_key("calendarIds/personal"));
    assert_eq!(p["calendarIds/club"], true);
    assert!(p.get("calendarIds").is_none());
    // alert1 (Work's default, a calendar it stays in) and alert2 (Club's) are both taken
    assert_eq!(p["alerts"].as_object().unwrap().keys().collect::<Vec<_>>(), ["alert3"]);
    let back: Value = serde_json::from_str(out.trim_start_matches("Updated: ")).unwrap();
    assert_eq!(back["calendarName"], "Club");
}

#[test]
fn reminders_are_classified_on_the_task_as_it_was() {
    let alert = |offset: &str| json!({"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": offset, "relativeTo": "end"}, "action": "display"});
    let s = reminder_store()
        .object("a", "CalendarEvent", json!({"id": "plain", "@type": "Task", "calendarIds": {"tasks": true}, "title": "Plain",
            "progress": "needs-action", "due": "2026-12-06T10:00:00", "timeZone": "UTC", "alerts": {"a1": alert("-PT30M")}}))
        // an alert without relativeTo on a task without a start fires from its due date (implicit)
        .object("a", "CalendarEvent", json!({"id": "imp", "@type": "Task", "calendarIds": {"tasks": true}, "title": "Implicit",
            "progress": "needs-action", "due": "2026-12-07T10:00:00", "timeZone": "UTC",
            "alerts": {"imp1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT15M"}, "action": "display"}}}));
    let (c, h) = context(&s, Actions::Ask, true);
    // clearing the due date and the reminders together takes the ones before the due date off
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/rent", "due": "", "reminders": []})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("reminders → none (keeps 1 other reminder, at a set time, by email or in another form)"));
    assert_eq!(s.calls("CalendarEvent/set")[0]["update"]["rent"]["alerts"].as_object().unwrap().keys().collect::<Vec<_>>(), ["set"]);
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/plain", "due": "", "reminders": []})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("reminders → none"));
    assert!(s.calls("CalendarEvent/set")[1]["update"]["plain"]["alerts"].is_null());
    assert!(task_row(&c, "plain").get("otherReminders").is_none());
    // a start given with reminders: the implicit alert was a minute reminder, so it is replaced
    // (not kept as an "other" one because the new start would make it fire from the start)
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/imp", "start": "2026-12-01", "reminders": [15]})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("reminders → 15 minutes before"));
    let alerts = s.calls("CalendarEvent/set")[2]["update"]["imp"]["alerts"].clone();
    assert_eq!(alerts, json!({"alert1": alert("-PT15M")}));
    assert_eq!(task_row(&c, "imp")["reminders"], json!([15]));
    // a start can't be cleared while the task starts repeating from it
    assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/plain", "due": "2026-12-08", "start": "", "repeat": "weekly"})).starts_with("A repeating task repeats from its start"));
}

#[test]
fn an_event_on_its_calendars_defaults_keeps_their_other_reminders() {
    let s = store()
        .object("a", "Calendar", json!({"id": "work", "name": "Work", "sortOrder": 9, "defaultAlertsWithTime": {
            "d1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT10M"}, "action": "display"},
            "d2": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT1H"}, "action": "email"}}}))
        .object("a", "CalendarEvent", json!({"id": "standup", "@type": "Event", "calendarIds": {"work": true}, "title": "Standup",
            "timeZone": "UTC", "start": "2026-11-26T09:00:00", "duration": "PT15M", "useDefaultAlerts": true}));
    let (c, h) = context(&s, Actions::Ask, true);
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/standup", "reminders": [5]})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("reminders → 5 minutes before (keeps 1 other reminder, at a set time, by email or in another form)"));
    let p = s.calls("CalendarEvent/set")[0]["update"]["standup"].clone();
    assert_eq!(p["useDefaultAlerts"], false);
    let alerts = p["alerts"].as_object().unwrap();
    assert_eq!(alerts.len(), 2);
    assert!(alerts.keys().all(|k| k != "d1" && k != "d2"));
    assert!(alerts.values().any(|a| a["action"] == "email" && a["trigger"]["offset"] == "-PT1H"));
    assert!(alerts.values().any(|a| a["trigger"]["offset"] == "-PT5M"));
}

#[test]
fn a_parent_without_a_uid_is_refused() {
    let s = task_store()
        .object("a", "CalendarEvent", json!({"id": "nouid", "@type": "Task", "calendarIds": {"tasks": true}, "title": "No uid", "progress": "needs-action"}));
    let (c, h) = context(&s, Actions::Ask, true);
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/pack", "parent": "l1/a/nouid"})), "That task has no uid to link a subtask to.");
    assert_eq!(fail(&c, "create_task", json!({"title": "Sub", "parent": "l1/a/nouid"})), "That task has no uid to link a subtask to.");
    assert!(h.asked().is_empty());
}

#[test]
fn subtasks_link_and_unlink_within_one_list() {
    let s = task_store();
    let (c, h) = context(&s, Actions::Ask, true);
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/someday", "parent": "l1/a/trip"})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.ends_with("subtask of → “Plan trip”"));
    assert_eq!(s.calls("CalendarEvent/set")[0]["update"]["someday"]["relatedTo"]["u-trip"]["relation"]["parent"], true);
    assert_eq!(titles(&tasks_of(&c, json!({"parent": "l1/a/trip"}))), ["Someday", "Pack bags"]);
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/pack", "parent": ""})).starts_with("Updated:"));
    assert!(s.calls("CalendarEvent/set")[1]["update"]["pack"]["relatedTo"].is_null());
    assert!(task_row(&c, "pack").get("parent").is_none());
    // no loops, no other list, not itself
    call(&c, "update_calendar_item", json!({"id": "l1/a/pack", "parent": "l1/a/trip"}));
    assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/trip", "parent": "l1/a/pack"})).contains("can't be under its own subtask"));
    assert_eq!(fail(&c, "update_calendar_item", json!({"id": "l1/a/trip", "parent": "l1/a/trip"})), "A task can't be its own subtask.");
    assert!(fail(&c, "update_calendar_item", json!({"id": "l1/a/milk", "parent": "l1/a/trip"})).starts_with("A subtask goes in its parent's list"));
    // moving into the parent's list in the same change is fine
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/milk", "parent": "l1/a/trip", "moveTo": "Tasks"})).starts_with("Updated:"));
}

#[test]
fn missing_approval_means_no_calendar_writes() {
    for mode in [Actions::Off, Actions::Ask, Actions::Auto] {
        let s = store();
        let (c, h) = context(&s, mode, false);
        call(&c, "delete_calendar_item", json!({"id": "l1/a/weekly", "scope": "all"}));
        if mode != Actions::Auto {
            call(&c, "create_event", json!({"title": "Skipped", "start": "2027-01-01"}));
            call(&c, "create_task", json!({"title": "Skipped"}));
            call(&c, "update_calendar_item", json!({"id": "l1/a/weekly", "title": "Skipped"}));
        }
        assert!(s.calls("CalendarEvent/set").is_empty());
        assert!(h.asked().iter().all(|c| c.always));
    }
}

#[test]
fn tasks_off_hides_tools_and_rejects_calls_from_an_older_tool_list() {
    let s = store();
    let (mut c, host) = context(&s, Actions::Ask, true);
    c.tasks_override = Some(false);
    let defs = super::tools_for_with_tasks(&c.settings, false);
    assert!(defs.iter().all(|def| !matches!(def.name.as_str(), "list_tasks" | "create_task")));
    let edit = defs.iter().find(|def| def.name == "update_calendar_item").unwrap();
    assert!(edit.parameters["properties"].get("due").is_none());
    assert!(edit.parameters["properties"].get("completed").is_none());
    let off = super::calendar::TASKS_OFF;
    assert_eq!(call(&c, "list_tasks", json!({})), off);
    assert_eq!(call(&c, "create_task", json!({"title": "Hidden task"})), off);
    for name in ["update_calendar_item", "delete_calendar_item"] {
        let result = run_tool(&ToolCall { id: "test".into(), name: name.into(), args: json!({"id": "l1/a/done"}), invalid: false }, &c);
        assert_eq!(result.unwrap_err(), off);
    }
    assert!(host.asked().is_empty());
    assert!(s.calls("CalendarEvent/set").is_empty());
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/weekly", "title": "Event still editable"})).starts_with("Updated"));
}
