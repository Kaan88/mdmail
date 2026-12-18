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
    assert!(call(&c, "delete_calendar_item", json!({"id": "l1/a/weekly"})).starts_with("Deleted"));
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
    // change: an unchanged reminder keeps its alert and id, the rest is replaced
    let out = call(&c, "update_calendar_item", json!({"id": "l1/a/rent", "reminders": [15, 60]}));
    assert!(out.starts_with("Updated:"), "{out}");
    assert!(h.asked().last().unwrap().description.contains("reminders → 15 minutes before, 1 hour before"));
    let patch = &s.calls("CalendarEvent/set")[1]["update"]["rent"];
    let alerts = patch["alerts"].as_object().unwrap();
    assert_eq!(alerts.len(), 2);
    assert_eq!(alerts["alert1"]["trigger"]["offset"], "-PT60M");
    assert!(alerts.values().any(|a| a["trigger"] == json!({"@type": "OffsetTrigger", "offset": "-PT15M", "relativeTo": "end"})));
    assert!(alerts.keys().all(|k| k != "set"));
    assert_eq!(task_row(&c, "rent")["reminders"], json!([15, 60]));
    assert!(out.contains("\"reminders\""));
    // remove
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/rent", "reminders": []})).starts_with("Updated:"));
    assert!(h.asked().last().unwrap().description.contains("reminders → none"));
    assert!(s.calls("CalendarEvent/set")[2]["update"]["rent"]["alerts"].is_null());
    let rent = task_row(&c, "rent");
    assert!(rent.get("reminders").is_none() && rent.get("otherReminders").is_none());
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
    assert!(h.asked().last().unwrap().description.contains("reminders → none (they need a due date)"));
    let patch = &s.calls("CalendarEvent/set").last().unwrap()["update"]["rent"];
    assert!(patch["due"].is_null() && patch["alerts"].is_null());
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

#[test]
fn missing_approval_means_no_calendar_writes() {
    for mode in [Actions::Off, Actions::Ask, Actions::Auto] {
        let s = store();
        let (c, h) = context(&s, mode, false);
        call(&c, "delete_calendar_item", json!({"id": "l1/a/weekly"}));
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
