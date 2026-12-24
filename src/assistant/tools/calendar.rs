//! Assistant calendar and task tools over JSCalendar (5.9).
use super::mail::{check_set, str_arg, Target};
use super::{bool_, json as pretty, obj, records, str_, Ctx, Outcome, Risk, Tool};
use crate::{calendar as cal, recurrence as recur};
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use crate::zone::Tz;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

mod events;
mod manage;
#[cfg(test)]
mod tests;

const GET: &str = "CalendarEvent/get";
const SET: &str = "CalendarEvent/set";
const LIMIT: usize = 300;
const NO_CALENDAR: &str = "There is no calendar that can take this. Turn on or add a calendar in the Calendar tab first.";
const UNCONFIRMED: &str = "The calendar didn't confirm this change. Tell the user briefly to check before repeating it.";

pub(super) const TASKS_OFF: &str = "Calendar Tasks is switched off in Settings.";
/// A task's reminder is relative to its due date, as in the task editor (which offers a reminder
/// only with one): without a due date there is nothing for it to fire from.
pub(super) const TASK_NEEDS_DUE: &str = "A task reminder fires a set time before the task is due, so the task needs a due date first. Give due as well, or ask the user when it is due.";
const MAX_REMINDERS: usize = 10;
/// The longest lead a reminder can have: a year (366 days) in minutes.
const MAX_REMINDER_MINUTES: i64 = 366 * 1440;

const EVENT_REMINDERS: &str = "Reminders as whole minutes before the start, for example [15] or [0, 1440] (0 = at the start, 60 = an hour before, 1440 = a day before). Give [] for none.";
const TASK_REMINDERS: &str = "Reminders as whole minutes before the due time, for example [15] or [0, 1440] (0 = when due, 60 = an hour before, 1440 = a day before). Needs due. Give [] for none.";
const UPDATE_REMINDERS: &str = "Set the item's reminders to these, as whole minutes before an event's start or a task's due time (0 = at that time, 1440 = a day before); [] removes them; leave out to keep them. Reminders listed under otherReminders (a set time, email) stay. A task needs a due date to have a reminder.";
const UPDATE_EVENT_REMINDERS: &str = "Set the event's reminders to these, as whole minutes before its start (0 = at the start, 1440 = a day before); [] removes them; leave out to keep them. Reminders listed under otherReminders (a set time, email) stay.";

const UPDATE_EVENT: &str = "Change an event by id: its fields, reminders, repeat, guests (events you organise) and calendar (moveTo). For a repeating event give occurrence (from list_events) with scope \"this\" to change one occurrence or \"all\" for the whole series; without occurrence the whole series changes. A change to a meeting you organise emails its guests unless notifyGuests is false; the user is then always asked first.";
const DELETE_EVENT: &str = "Delete an event by id. A repeating event needs scope: \"this\" (one occurrence, give occurrence from list_events), \"following\" (that occurrence and the later ones) or \"all\" (the whole series). Deleting a meeting you organise emails its guests a cancellation. The user is always asked first.";
const OCCURRENCE: &str = "Events only: one occurrence of a repeating event (the occurrence value from list_events).";

const LOOKUP_CALENDAR: &str ="Only to find the item: the calendar or task list it is in now. This never moves it; use moveTo for that.";
const MOVE_TO: &str = "Move the item to this calendar or task list (name or id from list_calendars), in the same account.";

fn priority_param() -> Value { json!({"type": "string", "enum": PRIORITIES.map(|(n, _)| n), "description": "Tasks only."}) }
fn status_param() -> Value { json!({"type": "string", "enum": STATUSES.map(|(n, _)| n), "description": "Tasks only."}) }
fn repeat_param() -> Value { json!({"type": "string", "enum": REPEATS, "description": "How it repeats. A task repeats from its due date (it needs due) and never stops; an event can also take repeatOn, repeatMonthlyBy, repeatUntil and repeatCount. never stops it repeating."}) }
fn interval_param() -> Value { json!({"type": "integer", "description": "With repeat: every N days, weeks, months or years (default 1)."}) }
fn steps_param() -> Value {
    json!({"type": "array", "items": obj(json!({"title": str_(""), "done": bool_("")}), &["title"]),
        "description": "Tasks only: the task's checklist, replacing the steps it has; [] removes them."})
}

pub(super) fn task_only_tool(name: &str) -> bool { matches!(name, "list_tasks" | "create_task") }

pub(super) fn describe_event_only(def: &mut crate::assistant::ToolDef) {
    match def.name.as_str() {
        "list_calendars" => def.description = "List event calendars.".into(),
        "update_calendar_item" => {
            def.description = UPDATE_EVENT.into();
            if let Some(properties) = def.parameters["properties"].as_object_mut() {
                for key in TASK_ONLY { properties.remove(key); }
                properties.insert("reminders".into(), reminders_param(UPDATE_EVENT_REMINDERS));
                properties.insert("calendar".into(), str_("Only to find the event: the calendar it is in now. This never moves it; use moveTo for that."));
                properties.insert("moveTo".into(), str_("Move the event to this calendar (name or id from list_calendars), in the same account."));
                properties.insert("start".into(), str_(""));
                for key in EVENT_ONLY { properties.insert(key.into(), if key == "allDay" { bool_("") } else { str_("") }); }
            }
        }
        "delete_calendar_item" => def.description = DELETE_EVENT.into(),
        _ => {}
    }
}

fn require_tasks(ctx: &Ctx, task: bool) -> Result<(), String> {
    if task && !ctx.tasks_enabled() { Err(TASKS_OFF.into()) } else { Ok(()) }
}

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, risk: Risk::Read, describe: None,
        details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let action = |name, description, parameters, risk, describe, run| Tool {
        risk, describe: Some(describe), timeout_ms: Some(15_000),
        ..read(name, description, parameters, run)
    };
    // the event editor's fields, on create_event and update_calendar_item
    let event_params = |mut params: Value, guests: &[(&str, &str)]| {
        if let Some(m) = params["properties"].as_object_mut() {
            m.extend(events::field_params());
            m.extend(events::repeat_params());
            m.insert("repeat".into(), repeat_param());
            m.insert("repeatInterval".into(), interval_param());
            for (key, text) in guests { m.insert((*key).into(), events::guest_list(text)); }
            m.insert("notifyGuests".into(), events::notify_param());
        }
        params
    };
    let mut tools = vec![
        read("list_calendars", "List calendars and whether they take events or tasks.", obj(json!({}), &[]), list),
        read("list_events", "List calendar events between two ISO 8601 dates or times, defaulting to the next 7 days. Each event lists its reminders as minutes before its start; a repeating event lists each occurrence under the series' id with its occurrence value; a meeting lists its organiser, guests and their answers.",
            obj(json!({"from": p(), "to": p(), "calendar": p(), "text": str_("Match title, place or notes.")}), &[]), events),
        read("list_tasks", "List tasks (to-dos) with ids: due date, start, status, priority, repeat, steps, parent task id (for a subtask) and reminders (minutes before the due time). Filter by list, due dates, text or parent task.",
            obj(json!({"includeCompleted": bool_(""), "calendar": str_("Only tasks in this list (name or id)."),
                "from": str_("Only tasks due at or after this ISO 8601 date or time."), "to": str_("Only tasks due before this ISO 8601 date or time."),
                "text": str_("Match title, notes or steps."), "parent": str_("Only the subtasks of this task id.")}), &[]), tasks),
        Tool {
            details: Some(|a| a["description"].as_str().filter(|text| !text.is_empty()).map(events::details_text)),
            ..action("create_event", "Add an event using ISO 8601 local times, or dates with allDay true, optionally with reminders, a repeat rule, guests (they are emailed invitations, and the user is always asked first), a time zone, meeting link, show as, privacy and colour.",
            event_params(obj(json!({"title": p(), "start": p(), "end": p(), "allDay": bool_(""), "location": p(),
                "description": p(), "calendar": p(), "reminders": reminders_param(EVENT_REMINDERS)}), &["title", "start"]),
                &[("guests", "Guests to invite by email address, such as [\"ann@example.com\"] or [\"Ann Lee <ann@example.com>\"]; you organise the meeting.")]),
            Risk::Change, describe_event, create)
        },
        action("create_task", "Add a task, optionally with a due date or time and start in ISO 8601, priority, status, repeat, steps and reminders before it is due, or as a subtask of another task.",
            obj(json!({"title": p(), "due": p(), "start": str_("When work on it starts (ISO 8601)."), "description": p(),
                "calendar": str_("The task list to add it to (name or id)."), "priority": priority_param(), "status": status_param(),
                "repeat": repeat_param(), "repeatInterval": interval_param(), "steps": steps_param(),
                "parent": str_("Make it a subtask of this task id; it goes in the parent's list."),
                "reminders": reminders_param(TASK_REMINDERS)}), &["title"]),
            Risk::Change, describe_task, create),
        Tool { details: Some(update_details as fn(&Value) -> Option<String>), ..action("update_calendar_item", "Change an event or task by id. Fields for one kind only are refused for the other. For a repeating event give occurrence (from list_events) with scope \"this\" to change one occurrence or \"all\" for the whole series; without occurrence the whole series changes. A change to a meeting you organise emails its guests unless notifyGuests is false; the user is then always asked first.",
            event_params(obj(json!({"id": p(), "calendar": str_(LOOKUP_CALENDAR), "moveTo": str_(MOVE_TO), "title": p(),
                "occurrence": str_(OCCURRENCE), "scope": json!({"type": "string", "enum": ["this", "all"], "description": "Events only, with occurrence: change that occurrence only (this) or the whole series (all)."}),
                "start": str_("New start (ISO 8601); for a task, when work on it starts (empty clears)."),
                "end": str_("Events only."), "allDay": bool_("Events only."), "location": str_("Events only."),
                "due": str_("Tasks only (ISO 8601; empty clears)."), "description": p(), "completed": bool_("Tasks only."),
                "status": status_param(), "priority": priority_param(), "repeat": repeat_param(), "repeatInterval": interval_param(),
                "steps": steps_param(), "parent": str_("Tasks only: make it a subtask of this task id (in the same list), or \"\" to make it a top-level task."),
                "reminders": reminders_param(UPDATE_REMINDERS)}), &["id"]),
                &[("addGuests", "Events you organise: invite these people by email address."),
                    ("removeGuests", "Events you organise: take these guests off (by email address).")]),
            Risk::Change, describe_update, update) },
        Tool {
            confirm_label: Some(|_| Some("Delete".into())),
            ..action("delete_calendar_item", "Delete an event or task by id. A repeating event needs scope: \"this\" (one occurrence, give occurrence from list_events), \"following\" (that occurrence and the later ones) or \"all\" (the whole series); a repeating task is deleted whole. Deleting a meeting you organise emails its guests a cancellation. The user is always asked first.",
                obj(json!({"id": p(), "calendar": str_(LOOKUP_CALENDAR), "occurrence": str_(OCCURRENCE),
                    "scope": json!({"type": "string", "enum": ["this", "following", "all"], "description": "Repeating events only: which occurrences go."})}), &["id"]),
                Risk::Confirm, describe_delete, delete)
        },
    ];
    tools.extend(events::tools());
    tools.extend(manage::tools());
    tools
}

fn calendars(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    let mut list = t.get(ctx, "Calendar/get", json!({"ids": null, "properties": cal::CAL_PROPS}))?;
    list.sort_by_key(|c| (c["sortOrder"].as_i64().unwrap_or(0), str_arg(c, "name").to_lowercase()));
    Ok(list)
}

fn disabled(c: &Value) -> bool { c["disabled"] == true || c["isVisible"] == false }

fn supports(c: &Value, task: bool) -> bool {
    if task { c["supportsTasks"] != false && c["isEventsOnly"] != true }
    else { c["supportsEvents"] != false && c["isTasksOnly"] != true }
}

fn writable(t: &Target, c: &Value) -> bool {
    !records::is_read_only(t) && c["readOnly"] != true && crate::cal_editor::writable(c, false)
}

fn matches(t: &Target, c: &Value, spec: &str) -> bool {
    spec.is_empty() || records::local_id(t, spec).is_some_and(|id| c["id"] == id)
        || str_arg(c, "name").eq_ignore_ascii_case(spec)
}

fn list(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let mut list = vec![];
    let tasks = ctx.tasks_enabled();
    for t in records::targets(ctx, cal::CAL) {
        list.extend(calendars(&t, ctx)?.into_iter().filter(|c| tasks || supports(c, false)).map(|c| json!({
            "id": records::id(&t, str_arg(&c, "id")), "name": c["name"], "type": "jmap", "color": c["color"], "isDefault": c["isDefault"] == true,
            "readOnly": !writable(&t, &c), "disabled": disabled(&c),
            "supportsEvents": supports(&c, false), "supportsTasks": tasks && supports(&c, true)
        })));
    }
    Ok(Outcome::ok(pretty(&json!(list))))
}

fn choose(ctx: &Ctx, spec: &str, task: bool) -> Result<(Target, Value), String> {
    let mut choice = None;
    let mut named = false;
    for t in records::targets(ctx, cal::CAL) {
        let list = calendars(&t, ctx)?;
        for c in list.into_iter().filter(|c| matches(&t, c, spec)) {
            named = true;
            if disabled(&c) || !writable(&t, &c) || !supports(&c, task) { continue; }
            if spec.is_empty() {
                return Ok((t, c));
            }
            if choice.is_some() { return Err("More than one calendar matches. Use its id from list_calendars.".into()); }
            choice = Some((records::pin(&t), c));
        }
    }
    if let Some((key, c)) = choice { return Ok((records::approved(ctx, cal::CAL, &key)?, c)); }
    if !spec.is_empty() && !named { return Err(format!("No calendar called {spec}.")); }
    Err(NO_CALENDAR.into())
}

fn wall(s: &str) -> Option<NaiveDateTime> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0))
        .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").ok())
        .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M").ok())
}

fn at(s: &str, zone: Tz) -> Result<NaiveDateTime, String> {
    wall(s.trim()).or_else(|| DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.with_timezone(&zone).naive_local()))
        .ok_or_else(|| format!("Not a valid date: {s}"))
}

fn utc(t: NaiveDateTime, tz: Tz) -> DateTime<Utc> {
    tz.from_local_datetime(&t).earliest()
        .or_else(|| t.checked_add_signed(Duration::hours(1)).and_then(|t| tz.from_local_datetime(&t).earliest()))
        .map(|t| t.with_timezone(&Utc)).unwrap_or_else(|| t.and_utc())
}

fn item_tz(e: &Value, user: Tz) -> Tz {
    str_arg(e, "timeZone").parse().unwrap_or(user)
}

fn date_value(t: NaiveDateTime, all_day: bool, zone: Tz) -> Value {
    if all_day { json!(t.date().to_string()) }
    else { json!(utc(t, zone).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)) }
}

/// A series: rules, or occurrences of its own. A detached occurrence on its own (a recurrenceId
/// without rules) is one event, deleted and changed as such.
fn recurring(e: &Value) -> bool {
    !recur::rules(e).is_empty()
        || e["recurrenceOverrides"].as_object().is_some_and(|v| !v.is_empty())
}

/// A task as the Tasks list shows it: a repeating one as its next open occurrence (that due date
/// and start, the occurrence's own changes), under the series' id. Others as they are.
fn listed(e: &Value) -> Value {
    if cal::is_task(e) { crate::cal_extra::listed_task(e).0 } else { e.clone() }
}

fn item(t: &Target, e: &Value, calendar: &Value, occurrence: Option<&recur::Occurrence>, user: Tz,
    redactor: &super::super::redact::Redactor, me: &dyn Fn() -> Vec<String>) -> Value {
    let task = cal::is_task(e);
    let all_day = e["showWithoutTime"] == true;
    let zone = item_tz(e, user);
    let stamp = |name| e[name].as_str().and_then(wall).map_or(Value::Null, |w| date_value(w, all_day, zone));
    let mut location = cal::location_of(e);
    let mut title = str_arg(e, "title");
    let mut description = str_arg(e, "description");
    if let Some(p) = occurrence.and_then(|o| o.patch.as_ref()) {
        title = p["title"].as_str().unwrap_or(title);
        description = p["description"].as_str().unwrap_or(description);
        if p.get("locations").is_some() || p.get("virtualLocations").is_some() { location = cal::location_of(p); }
    }
    let start = occurrence.map_or_else(|| stamp("start"), |o| date_value(o.start, all_day, zone));
    let end = if task { stamp("due") } else {
        occurrence.map(|o| o.end).or_else(|| e["start"].as_str().and_then(wall)
            .and_then(|s| s.checked_add_signed(recur::event_duration(e))))
            .map_or(Value::Null, |w| date_value(w, all_day, zone))
    };
    let mut row = json!({"id": records::id(t, str_arg(e, "id")),
        "calendarId": records::id(t, str_arg(calendar, "id")), "calendarName": calendar["name"],
        "title": title, "kind": if task { "task" } else { "event" }, "start": start, "end": end});
    if recurring(e) { row["recurring"] = json!(true); }
    if !location.is_empty() { row["location"] = json!(location); }
    if !description.is_empty() {
        let safe = redactor.outgoing_text(description);
        row["description"] = json!(super::super::redact::safe_prefix(&safe, 2000));
    }
    if task {
        if !end.is_null() { row["due"] = end; }
        row["completed"] = json!(e["progress"] == "completed" || e["percentComplete"] == 100);
        row["status"] = json!(status_name(e));
        let level = crate::cal_extra::priority_level(e["priority"].as_i64().unwrap_or(0));
        if level > 0 { row["priority"] = json!(["none", "high", "normal", "low"][level as usize]); }
        if let Some(rule) = recur::rules(e).first().map(recur::Rule::parse) {
            row["repeat"] = json!(if rule.is_simple() { rule.freq.clone() } else { rule.summary() });
        }
        let steps = crate::cal_extra::task_steps(e);
        if !steps.is_empty() { row["steps"] = json!(steps.iter().map(|(t, d)| json!({"title": t, "done": d})).collect::<Vec<_>>()); }
    } else {
        row["allDay"] = json!(all_day);
        // the occurrence as the editor opens it: its own guests, link, colour
        let rid = occurrence.and_then(|o| o.rid.as_deref());
        let view = rid.map_or_else(|| e.clone(), |r| crate::cal_editor::occurrence_event(e, r));
        if let Some(r) = rid { row["occurrence"] = json!(r); }
        if let Some(rule) = recur::rules(e).first() { row["repeat"] = json!(recur::Rule::parse(rule).summary()); }
        if !all_day { if let Some(z) = e["timeZone"].as_str() { row["timeZone"] = json!(z); } }
        let link = crate::cal_editor::meeting_link_of(&view);
        if !link.is_empty() { row["meetingLink"] = json!(events::shown(&link)); }
        if view["freeBusyStatus"] == "free" { row["showAs"] = json!("free"); }
        if let Some(p) = e["privacy"].as_str().filter(|p| *p != "public") { row["privacy"] = json!(p); }
        if let Some(c) = view["color"].as_str() { row["color"] = json!(events::color_name(c)); }
        if view["status"] == "cancelled" { row["cancelled"] = json!(true); }
        if view["participants"].as_object().is_some_and(|p| !p.is_empty()) { events::guest_fields(&mut row, &view, &me()); }
    }
    let (minutes, other) = reminders_of(e, calendar);
    if !minutes.is_empty() { row["reminders"] = json!(minutes); }
    if other > 0 { row["otherReminders"] = json!(other); }
    row
}

// ---------------- task fields (the task editor's) ----------------

/// The task editor's Status choices and the JSCalendar progress each writes.
const STATUSES: [(&str, &str); 4] = [("not started", "needs-action"), ("in progress", "in-process"), ("completed", "completed"), ("cancelled", "cancelled")];
/// The task editor's Priority choices (Low, Normal, High; none) and the value each writes.
const PRIORITIES: [(&str, i64); 4] = [("none", 0), ("high", 1), ("normal", 5), ("low", 9)];
/// The task editor's Repeat choices.
const REPEATS: [&str; 5] = ["never", "daily", "weekly", "monthly", "yearly"];
const MAX_STEPS: usize = 100;
/// Fields only one kind takes: given for the other, the change is refused, not dropped.
const TASK_ONLY: [&str; 6] = ["due", "completed", "status", "priority", "steps", "parent"];
const EVENT_ONLY: [&str; 3] = ["end", "allDay", "location"];

fn status_name(e: &Value) -> &'static str {
    if e["percentComplete"] == 100 { return "completed"; }
    let progress = e["progress"].as_str().unwrap_or("needs-action");
    STATUSES.iter().find(|(_, p)| *p == progress).map_or("not started", |(name, _)| *name)
}

fn given<'a>(a: &'a Value, key: &str) -> Option<&'a Value> { a.get(key).filter(|v| !v.is_null()) }

/// Refuse fields the item's kind does not have, so the card and the write agree.
fn refuse_other_kind(a: &Value, task: bool) -> Result<(), String> {
    let event_only = EVENT_ONLY.iter().chain(&events::EVENT_EXTRAS).chain(&events::SCOPE_ARGS);
    let wrong: Vec<&str> = if task { event_only.copied().filter(|k| given(a, k).is_some()).collect() }
        else { TASK_ONLY.iter().copied().filter(|k| given(a, k).is_some()).collect() };
    if wrong.is_empty() { return Ok(()); }
    let (kind, other) = if task { ("a task", "events") } else { ("an event", "tasks") };
    let (verb, them) = if wrong.len() == 1 { ("applies", "it") } else { ("apply", "them") };
    Err(format!("This is {kind}: {} only {verb} to {other}. Leave {them} out.", wrong.join(", ")))
}

fn choice<'a>(a: &'a Value, key: &str, choices: &[&str]) -> Result<Option<&'a str>, String> {
    let Some(v) = given(a, key) else { return Ok(None) };
    let s = v.as_str().map(|s| s.trim()).unwrap_or("");
    choices.iter().find(|c| c.eq_ignore_ascii_case(s)).map(|_| Some(s))
        .ok_or_else(|| format!("Give {key} as one of: {}.", choices.join(", ")))
}

/// The progress asked for by `status` or `completed` (they must agree).
fn requested_progress(a: &Value) -> Result<Option<&'static str>, String> {
    let names: Vec<&str> = STATUSES.iter().map(|(n, _)| *n).collect();
    let status = choice(a, "status", &names)?.map(|s| STATUSES.iter().find(|(n, _)| n.eq_ignore_ascii_case(s)).unwrap().1);
    let done = match given(a, "completed") { Some(v) => Some(v.as_bool().ok_or("Give completed as true or false.")?), None => None };
    let from_done = done.map(|d| if d { "completed" } else { "needs-action" });
    match (status, from_done) {
        (Some(s), Some(d)) if (s == "completed") != (d == "completed") => Err("status and completed disagree: give only one.".into()),
        (Some(s), _) => Ok(Some(s)),
        (None, d) => Ok(d),
    }
}

/// `steps` as the task editor's checklist: each a title, optionally done.
fn requested_steps(a: &Value) -> Result<Option<Value>, String> {
    let Some(list) = given(a, "steps") else { return Ok(None) };
    let bad = || "Give steps as a list of {\"title\": \"…\", \"done\": false} (or plain titles).".to_string();
    let mut out = vec![];
    for s in list.as_array().ok_or_else(bad)? {
        let (title, done) = match s {
            Value::String(t) => (t.as_str(), false),
            Value::Object(_) => (s["title"].as_str().ok_or_else(bad)?, s["done"].as_bool().unwrap_or(false)),
            _ => return Err(bad()),
        };
        if title.trim().is_empty() { return Err("A step needs a title.".into()); }
        out.push(json!({"title": title.trim(), "done": done}));
    }
    if out.len() > MAX_STEPS { return Err(format!("Give at most {MAX_STEPS} steps.")); }
    Ok(Some(if out.is_empty() { Value::Null } else { Value::Array(out) }))
}

/// The task fields `a` asks for (status, priority, steps, repeat) onto `patch`, for task `old`
/// (None: a new one) that will have the dates of `after`. A repeating task repeats from its start
/// or due date, as in the task editor: one that starts repeating gets its due date as start.
/// Returns what a status change does to one occurrence of a repeating task, for the card.
fn task_extras(a: &Value, old: Option<&Value>, after: &Value, patch: &mut Map<String, Value>) -> Result<Option<String>, String> {
    if let Some(p) = choice(a, "priority", &PRIORITIES.iter().map(|(n, _)| *n).collect::<Vec<_>>())? {
        patch.insert("priority".into(), json!(PRIORITIES.iter().find(|(n, _)| n.eq_ignore_ascii_case(p)).unwrap().1));
    }
    if let Some(steps) = requested_steps(a)? {
        if !(steps.is_null() && old.is_none()) { patch.insert("checklist".into(), steps); }
    }
    let repeat = choice(a, "repeat", &REPEATS)?.map(str::to_lowercase);
    let interval = match given(a, "repeatInterval") {
        Some(v) => Some(v.as_i64().filter(|n| (1..=999).contains(n)).ok_or("Give repeatInterval as a whole number from 1 to 999.")?),
        None => None,
    };
    if interval.is_some() && repeat.as_deref().is_none_or(|r| r == "never") {
        return Err("Give repeat (daily, weekly, monthly or yearly) with repeatInterval.".into());
    }
    let had_rules = old.is_some_and(|e| !recur::rules(e).is_empty());
    // the item's own rule key: the singular one only when that is what it has (cal_editor's rule_key)
    let key = match old {
        Some(e) if e.get("recurrenceRule").is_some_and(|r| !r.is_null()) && e["recurrenceRules"].as_array().is_none_or(Vec::is_empty) => "recurrenceRule",
        _ => "recurrenceRules",
    };
    match repeat.as_deref() {
        Some("never") => if had_rules {
            patch.insert(key.into(), Value::Null);
            patch.insert("recurrenceOverrides".into(), Value::Null);
        },
        Some(freq) => {
            if !after["due"].is_string() && !after["start"].is_string() {
                return Err("A repeating task repeats from its due date: give the task a due date (due) as well.".into());
            }
            let mut rule = recur::Rule::simple(freq);
            rule.interval = interval.unwrap_or(1);
            patch.insert(key.into(), if key == "recurrenceRule" { rule.to_json() } else { json!([rule.to_json()]) });
            if !after["start"].is_string() { patch.insert("start".into(), after["due"].clone()); }
        }
        None => {}
    }
    let mut note = None;
    if let Some(progress) = requested_progress(a)? {
        let mut p = Map::new();
        p.insert("progress".into(), json!(progress));
        // a repeating task: ticking it off completes its next open occurrence, as the Tasks list
        // does, and the series only when none is left; "not started" on a finished series reopens
        // the occurrence ticked off last. Other status changes are the series' own.
        let series = old.filter(|e| !recur::rules(e).is_empty() && !patch.contains_key(key));
        let next = series.filter(|_| progress == "completed").and_then(crate::cal_extra::next_open_occurrence);
        let reopen = series.filter(|e| progress == "needs-action" && e["progress"] == "completed")
            .and_then(crate::cal_extra::last_completed_occurrence);
        match (series, next, reopen) {
            (Some(e), Some(o), _) => {
                let mut done = e.clone();
                cal::apply_event_patch(&mut done, &crate::cal_extra::series_progress_patch(e, p.clone()));
                let all = if crate::cal_extra::next_open_occurrence(&done).is_none() { ", the last one, so the series is done" } else { "; the series goes on" };
                note = Some(format!("ticks off the occurrence due {}{all}", occurrence_date(e, o.due)));
                p = crate::cal_extra::series_progress_patch(e, p);
            }
            (Some(e), None, Some(rid)) => {
                note = Some(format!("reopens the series and its occurrence of {}", rid.split('T').next().unwrap_or(&rid)));
                p = crate::cal_extra::series_progress_patch(e, p);
            }
            _ => {
                p.insert("percentComplete".into(), json!(if progress == "completed" { 100 } else { 0 }));
                p.insert("progressUpdated".into(), if progress == "completed" { json!(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)) } else { Value::Null });
            }
        }
        patch.extend(p);
    }
    Ok(note)
}

fn occurrence_date(e: &Value, t: NaiveDateTime) -> String {
    t.format(if e["showWithoutTime"] == true { "%Y-%m-%d" } else { "%Y-%m-%d %H:%M" }).to_string()
}

/// Steps as the card shows them: "Draft; Send (done)".
fn steps_text(steps: &Value) -> String {
    let list: Vec<String> = steps.as_array().into_iter().flatten().filter_map(|s| {
        let (title, done) = match s { Value::String(t) => (t.as_str(), false), _ => (s["title"].as_str()?, s["done"] == true) };
        Some(if done { format!("{title} (done)") } else { title.to_owned() })
    }).collect();
    if list.is_empty() { "none".into() } else { list.join("; ") }
}

/// How a new task's priority, status, repeat and steps read on the card the user approves.
fn task_summary(a: &Value) -> Vec<String> {
    let mut out = vec![];
    for key in ["priority", "status"] {
        if let Some(v) = given(a, key).and_then(Value::as_str) { out.push(format!("{key} {v}")); }
    }
    if let Some(r) = given(a, "repeat").and_then(Value::as_str).filter(|r| !r.eq_ignore_ascii_case("never")) {
        out.push(match a["repeatInterval"].as_i64().filter(|n| *n > 1) { Some(n) => format!("repeats {r} (every {n})"), None => format!("repeats {r}") });
    }
    if let Some(steps) = given(a, "steps").filter(|s| s.as_array().is_some_and(|s| !s.is_empty())) {
        out.push(format!("steps: {}", steps_text(steps)));
    }
    out
}

// ---------------- reminders ----------------

fn reminders_param(description: &str) -> Value {
    json!({"type": "array", "items": {"type": "integer"},"description": description})
}

/// The minutes before its anchor (an event's start, a task's due time) of a reminder the tools
/// write themselves: a notification at an offset. None for the rest (a set time, an email, one
/// after the anchor, or one from a task's start), which the tools count but don't spell out.
fn reminder_minutes(alert: &Value, e: &Value) -> Option<i64> {
    let trigger = &alert["trigger"];
    if trigger["@type"].as_str().unwrap_or("OffsetTrigger") != "OffsetTrigger" { return None; }
    if alert["action"].as_str().unwrap_or("display") != "display" { return None; }
    // as the task editor reads them: from the due date, or from a start the task does not have
    let anchored = if cal::is_task(e) {
        e["due"].is_string() && (trigger["relativeTo"] == "end" || !e["start"].is_string())
    } else { trigger["relativeTo"] != "end" };
    if !anchored { return None; }
    let ms = crate::reminders::offset_ms(trigger["offset"].as_str()?)?;
    (ms <= 0 && ms % 60_000 == 0).then_some(-ms / 60_000)
}

/// An item's reminders as minutes before (smallest first), and how many others it has. An event
/// that uses its calendar's default reminders shows those, as they are the ones that fire.
fn reminders_of(e: &Value, calendar: &Value) -> (Vec<i64>, usize) {
    let alerts = if cal::is_task(e) { Some(e["alerts"].clone()) } else { crate::reminders::effective_alerts(e, Some(calendar)) };
    let mut minutes = vec![];
    let mut other = 0;
    for a in alerts.as_ref().and_then(Value::as_object).into_iter().flat_map(|m| m.values()) {
        match reminder_minutes(a, e) { Some(m) => minutes.push(m), None => other += 1 }
    }
    minutes.sort_unstable();
    (minutes, other)
}

/// The `reminders` asked for: None when left out, else whole minutes, without repeats.
fn requested_reminders(a: &Value) -> Result<Option<Vec<i64>>, String> {
    let bad = || "Give reminders as a list of whole minutes before, such as [15] or [0, 1440].".to_string();
    let Some(list) = a.get("reminders").filter(|v| !v.is_null()) else { return Ok(None) };
    let mut out = vec![];
    for v in list.as_array().ok_or_else(bad)? {
        let m = v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)).ok_or_else(bad)?;
        if m < 0 { return Err("A reminder can't come after the start or due time: give minutes before (0 or more).".into()); }
        if m > MAX_REMINDER_MINUTES { return Err("A reminder can be at most 366 days (527040 minutes) before.".into()); }
        if !out.contains(&m) { out.push(m); }
    }
    if out.len() > MAX_REMINDERS { return Err(format!("Give at most {MAX_REMINDERS} reminders.")); }
    out.sort_unstable();
    Ok(Some(out))
}

/// How a list of reminders reads in the card the user approves.
fn reminders_text(minutes: &[i64], task: bool) -> String {
    if minutes.is_empty() { return "none".into(); }
    let one = |m: i64| {
        let (n, unit) = if m == 0 { return if task { "when due".to_string() } else { "at the start".to_string() } }
            else if m % 1440 == 0 { (m / 1440, "day") } else if m % 60 == 0 { (m / 60, "hour") } else { (m, "minute") };
        format!("{n} {unit}{} before", if n == 1 { "" } else { "s" })
    };
    minutes.iter().map(|m| one(*m)).collect::<Vec<_>>().join(", ")
}

/// A new reminder as the editors write it: a notification before an event's start (the event
/// editor's units) or before a task's due time (the task editor's `-PT{n}M`, relative to `end`).
fn new_alert(minutes: i64, task: bool) -> Value {
    let offset = if minutes == 0 { "PT0S".to_string() }
        else if task { format!("-PT{minutes}M") }
        else if minutes % 1440 == 0 { format!("-P{}D", minutes / 1440) }
        else if minutes % 60 == 0 { format!("-PT{}H", minutes / 60) }
        else { format!("-PT{minutes}M") };
    json!({"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": offset, "relativeTo": if task { "end" } else { "start" }}, "action": "display"})
}

/// The fields that give item `e` (as it will be after the change; None for a new one) exactly the
/// minute reminders `minutes`, and how many other reminders it keeps. A reminder it already has
/// keeps its alert and id; one the minutes can't express (a set time, an email, after the start,
/// from a task's start) stays as it is, as the editors keep what their rows can't show. New ones
/// get ids that are not in `reserved` (the default-alert ids of its calendars: Stalwart drops
/// alerts under those), and an item that used its calendar's defaults leaves them, as in the editors.
fn alerts_patch(item: Option<(&Value, &Value)>, calendar: Option<&Value>, minutes: &[i64], task: bool, reserved: &[String]) -> (Map<String, Value>, usize) {
    // `item`: the item before the change, and as it will be after it (its new dates)
    let before = item.map(|(b, _)| b);
    let uses_defaults = before.is_some_and(|e| e["useDefaultAlerts"] == true);
    // an event on its calendar's defaults fires those: they are the reminders it has
    let own = match before {
        Some(e) if uses_defaults && !task => crate::reminders::effective_alerts(e, calendar),
        Some(e) => Some(e["alerts"].clone()),
        None => None,
    }.and_then(|a| a.as_object().cloned()).unwrap_or_default();
    // what is a minute reminder is decided on the item as it is now, so a new due date or start
    // never turns one into an "other" reminder that [] can't take off
    let minute = |a: &Value| before.and_then(|e| reminder_minutes(a, e));
    let mut kept: Map<String, Value> = own.iter().filter(|(_, a)| minute(*a).is_none()).map(|(id, a)| (id.clone(), a.clone())).collect();
    let others = kept.len();
    let mut added = vec![];
    for &m in minutes {
        // an alert keeps its id only when it still says the same after the change
        let same = own.iter().find(|(id, a)| !kept.contains_key(id.as_str()) && minute(*a).is_some()
            && item.is_some_and(|(_, after)| reminder_minutes(a, after) == Some(m)));
        match same {
            Some((id, a)) => { kept.insert(id.clone(), a.clone()); }
            None => added.push(new_alert(m, task)),
        }
    }
    let mut taken: Vec<String> = own.keys().cloned().collect();
    taken.extend(reserved.iter().cloned());
    let alerts = if uses_defaults {
        crate::reminders::with_own_ids(kept.into_iter().map(|(_, a)| a).chain(added).collect(), &taken)
    } else {
        let mut m = kept;
        m.extend(crate::reminders::with_own_ids(added, &taken));
        m
    };
    let mut patch = Map::new();
    if item.is_none() || uses_defaults { patch.insert("useDefaultAlerts".into(), json!(false)); }
    if !alerts.is_empty() { patch.insert("alerts".into(), Value::Object(alerts)); }
    else if item.is_some() { patch.insert("alerts".into(), Value::Null); }
    (patch, others)
}

/// What a `reminders` change does, for the card: the minute reminders it sets, and the others kept.
fn reminders_change(minutes: &[i64], task: bool, others: usize, why: &str) -> String {
    let kept = match others {
        0 => String::new(),
        1 => " (keeps 1 other reminder, at a set time, by email or in another form)".into(),
        n => format!(" (keeps {n} other reminders, at a set time, by email or in another form)"),
    };
    format!("reminders → {}{why}{kept}", reminders_text(minutes, task))
}

fn in_calendar(e: &Value, c: &Value) -> bool { e["calendarIds"][str_arg(c, "id")] == true }

fn items(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    records::rows(t, ctx, "CalendarEvent/query", GET, json!({"timeZone": crate::platform::local_tz()}))
}

fn local_midnight(d: NaiveDate) -> NaiveDateTime { d.and_hms_opt(0, 0, 0).unwrap() }

fn events(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let redactor = ctx.settings.provider_redactor();
    let user = crate::vacation::user_tz();
    let from = str_arg(a, "from");
    let to = str_arg(a, "to");
    let f = if from.is_empty() { local_midnight(Utc::now().date_naive()) } else { at(from, user)? };
    let end = if to.is_empty() { f.checked_add_signed(Duration::days(7)).ok_or("Date range is too large.")? } else { at(to, user)? };
    if end <= f { return Err("The end must be after the start.".into()); }
    let absolute = (utc(f, user), utc(end, user));
    let filter = str_arg(a, "text").trim().to_lowercase();
    let spec = str_arg(a, "calendar").trim();
    let mut out = BTreeMap::new();
    let mut seq = 0;
    let mut named = spec.is_empty();
    for t in records::targets(ctx, cal::CAL) {
        let calendars: Vec<_> = calendars(&t, ctx)?.into_iter().filter(|c| matches(&t, c, spec)).collect();
        named |= !calendars.is_empty();
        if calendars.iter().all(disabled) { continue; }
        // the user's addresses are read only for a list with a meeting in it
        let mine = std::cell::OnceCell::new();
        let me = || mine.get_or_init(|| events::my_addresses(&t, ctx)).clone();
        for e in items(&t, ctx)?.into_iter().filter(|e| !cal::is_task(e)) {
            ctx.checkpoint()?;
            let Some(c) = calendars.iter().find(|c| !disabled(c) && in_calendar(&e, c)) else { continue; };
            let all_day = e["showWithoutTime"] == true;
            let zone = item_tz(&e, user);
            let (f, end) = if all_day { (f, end) } else {
                (absolute.0.with_timezone(&zone).naive_local(), absolute.1.with_timezone(&zone).naive_local())
            };
            for occ in recur::occurrences(&e, f, end) {
                let row = item(&t, &e, c, Some(&occ), user, &redactor, &me);
                if !filter.is_empty() && !["title", "location", "description"].iter().any(|k| str_arg(&row, k).to_lowercase().contains(&filter)) { continue; }
                let start = if all_day { utc(occ.start, user) } else { utc(occ.start, zone) };
                out.insert((start, seq), row);
                seq += 1;
                if out.len() > LIMIT { out.pop_last(); }
            }
        }
    }
    if !named { return Err(format!("No calendar called {spec}.")); }
    if out.is_empty() { return Ok(Outcome::ok(format!("No events between {f} and {end}."))); }
    Ok(Outcome::ok(pretty(&json!(out.into_values().collect::<Vec<_>>()))))
}

fn tasks(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let redactor = ctx.settings.provider_redactor();
    let user = crate::vacation::user_tz();
    let bound = |key| -> Result<Option<DateTime<Utc>>, String> {
        let s = str_arg(a, key).trim();
        if s.is_empty() { Ok(None) } else { Ok(Some(utc(at(s, user)?, user))) }
    };
    let (from, to) = (bound("from")?, bound("to")?);
    if let (Some(f), Some(t)) = (from, to) { if t <= f { return Err("The end must be after the start.".into()); } }
    let filter = str_arg(a, "text").trim().to_lowercase();
    let spec = str_arg(a, "calendar").trim();
    let parent = str_arg(a, "parent").trim();
    let mut named = spec.is_empty();
    let mut parent_found = parent.is_empty();
    let mut rows = vec![];
    for t in records::targets(ctx, cal::CAL) {
        let cals = calendars(&t, ctx)?;
        named |= cals.iter().any(|c| matches(&t, c, spec));
        if cals.iter().all(disabled) { continue; }
        let all: Vec<Value> = items(&t, ctx)?.into_iter().filter(cal::is_task).collect();
        // a subtask names its parent by uid, within one account
        let uid_ids: std::collections::HashMap<&str, &str> = all.iter().filter_map(|e| Some((e["uid"].as_str().filter(|u| !u.is_empty())?, e["id"].as_str()?))).collect();
        let parent_uid = match records::local_id(&t, parent).filter(|_| !parent.is_empty()) {
            Some(local) => match all.iter().find(|e| e["id"] == local) {
                Some(p) => { parent_found = true; Some(str_arg(p, "uid").to_owned()) }
                None => continue,
            },
            None if !parent.is_empty() => continue,
            None => None,
        };
        for e in &all {
            let Some(c) = cals.iter().find(|c| !disabled(c) && in_calendar(e, c)) else { continue; };
            let e = &listed(e);
            if !matches(&t, c, spec) { continue; }
            let up = crate::cal_extra::task_parent_uid(e);
            if parent_uid.as_ref().is_some_and(|p| p.is_empty() || *p != up) { continue; }
            if from.is_some() || to.is_some() {
                let all_day = e["showWithoutTime"] == true;
                let Some(due) = e["due"].as_str().and_then(wall).map(|d| utc(d, if all_day { user } else { item_tz(e, user) })) else { continue };
                if from.is_some_and(|f| due < f) || to.is_some_and(|t| due >= t) { continue; }
            }
            let mut row = item(&t, e, c, None, user, &redactor, &Vec::<String>::new);
            if !filter.is_empty() {
                let steps = crate::cal_extra::task_steps(e).into_iter().map(|s| s.0.to_lowercase()).collect::<Vec<_>>();
                if !["title", "description"].iter().any(|k| str_arg(&row, k).to_lowercase().contains(&filter))
                    && !steps.iter().any(|s| s.contains(&filter)) { continue; }
            }
            if let Some(id) = uid_ids.get(up.as_str()) { row["parent"] = json!(records::id(&t, id)); }
            if row["completed"] != true || a["includeCompleted"] == true {
                rows.push(row);
                if rows.len() == LIMIT { return Ok(Outcome::ok(pretty(&json!(rows)))); }
            }
        }
    }
    if !named { return Err(format!("No task list called {spec}.")); }
    if !parent_found { return Err(format!("No task with id {parent}.")); }
    Ok(Outcome::ok(if rows.is_empty() { "No tasks.".into() } else { pretty(&json!(rows)) }))
}

fn location(s: &str) -> Value {
    if s.is_empty() { Value::Null } else { json!({"place": {"@type": "Location", "name": s}}) }
}

fn requested_time(s: &str, user: Tz, zone: Tz, all_day: bool) -> Result<NaiveDateTime, String> {
    let t = at(s, user)?;
    if all_day { return Ok(local_midnight(t.date())); }
    Ok(utc(t, user).with_timezone(&zone).naive_local())
}

fn duration(start: NaiveDateTime, end: Option<NaiveDateTime>, all_day: bool, keep: Option<Duration>) -> Result<Duration, String> {
    let base = end.map(|e| e - start).or(keep).unwrap_or(if all_day { Duration::days(1) } else { Duration::hours(1) });
    if all_day && base < Duration::days(1) { return Ok(Duration::days(1)); }
    if base < Duration::zero() { return Err("The end must be after the start.".into()); }
    Ok(base)
}

fn describe_event(a: &mut Value, ctx: &Ctx) -> Result<String, String> { describe_new(a, ctx, false) }
fn describe_task(a: &mut Value, ctx: &Ctx) -> Result<String, String> { describe_new(a, ctx, true) }

fn describe_new(a: &mut Value, ctx: &Ctx, task: bool) -> Result<String, String> {
    require_tasks(ctx, task)?;
    let user = crate::vacation::user_tz();
    check_types(a)?;
    let title = events::capped("title", str_arg(a, "title").trim())?;
    if title.is_empty() { return Err("Give it a title.".into()); }
    refuse_other_kind(a, task)?;
    if task && given(a, "completed").is_some() {
        return Err("create_task takes status, not completed: give status (for example \"completed\") instead.".into());
    }
    let spec = str_arg(a, "calendar").trim();
    let parent_spec = if task { str_arg(a, "parent").trim() } else { "" };
    // a subtask goes in its parent's list, linked by relatedTo (the task editor's Add subtask)
    let (t, c, parent) = if parent_spec.is_empty() {
        let (t, c) = choose(ctx, spec, task)?;
        (t, c, None)
    } else {
        let (t, p, c, _) = lookup(ctx, parent_spec, "")?;
        if !cal::is_task(&p) { return Err("The parent must be a task, not an event.".into()); }
        if !spec.is_empty() && !matches(&t, &c, spec) {
            return Err(format!("A subtask goes in its parent's list ({}). Leave calendar out.", str_arg(&c, "name")));
        }
        if disabled(&c) || !writable(&t, &c) { return Err("The parent's list does not take changes.".into()); }
        let uid = str_arg(&p, "uid");
        if uid.is_empty() { return Err("That task has no uid to link a subtask to.".into()); }
        let parent = (uid.to_owned(), str_arg(&p, "title").to_owned());
        (t, c, Some(parent))
    };
    // what reaches the card is shown as it is: no hidden, control or bidi characters
    let label = events::shown(str_arg(&c, "name"));
    let shown_title = events::shown(title);
    let mut e = json!({"@type": if task { "Task" } else { "Event" }, "title": title, "uid": cal::new_uid(),
        "calendarIds": {str_arg(&c, "id"): true}});
    if let Some(d) = a["description"].as_str() { e["description"] = json!(d); }
    let reminders = requested_reminders(a)?;
    if task && reminders.as_ref().is_some_and(|r| !r.is_empty()) && str_arg(a, "due").trim().is_empty() {
        return Err(TASK_NEEDS_DUE.into());
    }
    let mut desc = if task {
        e["progress"] = json!("needs-action");
        let mut parts = vec![format!("Add task “{shown_title}” to {label}")];
        if let Some((uid, ptitle)) = &parent {
            e["relatedTo"] = crate::cal_extra::related_with_parent(&Value::Null, "", uid);
            parts.push(format!("as a subtask of “{}”", events::shown(ptitle)));
        }
        let due = str_arg(a, "due").trim();
        for (key, text) in [("due", due), ("start", str_arg(a, "start").trim())] {
            if text.is_empty() { continue; }
            // the task's times show as its due date's do: the start follows that form
            let all_day = if due.is_empty() { is_date(text) } else { is_date(due) };
            e[key] = json!(recur::fmt_local(requested_time(text, user, user, all_day)?));
            if key == "due" || due.is_empty() {
                e["showWithoutTime"] = json!(all_day);
                if !all_day { e["timeZone"] = json!(user.name()); }
            }
            parts.push(format!("{} {text}", if key == "due" { "due" } else { "starts" }));
        }
        let mut extra = Map::new();
        task_extras(a, None, &e, &mut extra)?;
        let follows = extra.contains_key("start") && !e["start"].is_string();
        if let Some(fields) = e.as_object_mut() { fields.extend(extra); }
        parts.extend(task_summary(a));
        if follows { parts.push(format!("starts {due} (repeats from its due date)")); }
        parts.join(", ")
    } else {
        let all_day = a["allDay"] == true;
        // times are read in the event's own zone when one is given (the editor's clock)
        let zone = events::requested_zone(a, all_day)?;
        let read = zone.unwrap_or(user);
        let start = requested_time(str_arg(a, "start"), read, read, all_day)?;
        let end = a["end"].as_str().map(|s| requested_time(s, read, read, all_day)).transpose()?;
        let elapsed = duration(start, end, all_day, None)?;
        e["start"] = json!(recur::fmt_local(start));
        e["duration"] = json!(recur::duration_string(elapsed.num_seconds()));
        e["showWithoutTime"] = json!(all_day);
        if !all_day { e["timeZone"] = json!(read.name()); }
        let place = events::capped("location", str_arg(a, "location"))?;
        if !place.is_empty() { e["locations"] = location(place); }
        let end = start.checked_add_signed(elapsed).ok_or("Date range is too large.")?;
        let place = if place.is_empty() { String::new() } else { format!(" at {}", events::shown(place)) };
        let mut parts = vec![format!("Add event “{shown_title}” in {label} on {start} – {end}{place}")];
        if let Some(z) = zone { parts.push(format!("time zone {}", z.name())); }
        let mut extra = Map::new();
        if let Some(Some(rule)) = events::event_rule(a, start)? {
            parts.push(format!("repeats: {}", events::rule_patch(Some(rule), None, &mut extra)));
        }
        parts.extend(events::editor_fields(a, None, &mut extra)?.into_iter().map(|(k, v)| format!("{k} {v}")));
        if let Some(fields) = e.as_object_mut() { fields.extend(extra); }
        parts.join(", ")
    };
    if let Some(minutes) = reminders {
        let reserved = crate::cal_editor::reserved_alert_ids(std::slice::from_ref(&c), str_arg(&c, "id"), None);
        if let Some(fields) = e.as_object_mut() { fields.extend(alerts_patch(None, None, &minutes, task, &reserved).0); }
        desc.push_str(&format!(", reminders: {}", reminders_text(&minutes, task)));
    }
    // guests last, so the card ends with who is emailed
    if !task {
        if let Some((fields, send, text)) = events::new_guests(a, || events::my_addresses(&t, ctx))? {
            if let Some(o) = e.as_object_mut() { o.extend(fields); }
            desc.push_str(&format!(", and {text}"));
            a["_send"] = json!(send);
            a["_alwaysAsk"] = json!(true);
        }
    }
    if let Some(fields) = e.as_object_mut() { fields.retain(|_, v| !v.is_null()); }
    a["_target"] = records::pin(&t);
    a["_calendar"] = c;
    a["_set"] = json!({"create": {"n": e}});
    Ok(desc)
}

fn lookup(ctx: &Ctx, id: &str, spec: &str) -> Result<(Target, Value, Value, Value), String> {
    let mut found = None;
    for t in records::targets(ctx, cal::CAL) {
        let Some(local) = records::local_id(&t, id) else { continue; };
        let r = t.request(ctx, GET, json!({"ids": [local]}))?;
        let Some(e) = r["list"].as_array().and_then(|l| l.iter().find(|e| e["id"] == local)) else { continue; };
        let cals = calendars(&t, ctx)?;
        let Some(c) = cals.into_iter().find(|c| in_calendar(e, c) && matches(&t, c, spec)) else { continue; };
        if found.is_some() { return Err("More than one calendar item matches. Use its full id from list_events or list_tasks.".into()); }
        found = Some((t, e.clone(), c, r["state"].clone()));
    }
    found.ok_or_else(|| format!("No event or task with id {id}."))
}

/// An update's fields, and what the card must say beyond the arguments given.
struct Edit {
    patch: Map<String, Value>,
    /// Changes the arguments don't name: a start that follows the due date, a ticked occurrence.
    notes: Vec<String>,
    /// A status change that ticks off or reopens one occurrence of a repeating task.
    tick: bool,
    /// Reminders in another form that a `reminders` change (or a cleared due date) keeps.
    others: usize,
    /// A cleared due date took the task's minute reminders off.
    due_reminders_off: bool,
    /// The start as written, when the task's due date gives it another form than the one asked.
    start_text: Option<String>,
}

/// Refuse values of the wrong type, so the card never shows a value the write would skip.
fn check_types(a: &Value) -> Result<(), String> {
    for key in ["title", "start", "end", "due", "location", "description", "calendar", "moveTo", "parent", "status", "priority", "repeat",
        "timeZone", "meetingLink", "showAs", "privacy", "color", "repeatMonthlyBy", "repeatUntil", "occurrence", "scope"] {
        if given(a, key).is_some_and(|v| !v.is_string()) { return Err(format!("Give {key} as text.")); }
    }
    for key in ["allDay", "completed", "notifyGuests"] {
        if given(a, key).is_some_and(|v| !v.is_boolean()) { return Err(format!("Give {key} as true or false.")); }
    }
    Ok(())
}

fn is_date(s: &str) -> bool { NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok() }

fn edit_fields(a: &Value, e: &Value, calendar: &Value, reserved: &[String], user: Tz) -> Result<Edit, String> {
    let mut patch = Map::new();
    let mut notes = vec![];
    let mut start_text = None;
    for key in ["title", "description"] {
        if let Some(text) = given(a, key) {
            let text = text.as_str().ok_or_else(|| format!("Give {key} as text."))?;
            if key == "title" && text.trim().is_empty() { return Err("Give it a title.".into()); }
            patch.insert(key.into(), json!(text));
        }
    }
    let zone = item_tz(e, user);
    if cal::is_task(e) {
        let due_arg = given(a, "due").and_then(Value::as_str);
        let start_arg = given(a, "start").and_then(Value::as_str);
        let mut keeps_due = e["due"].is_string();
        if let Some(s) = due_arg {
            if s.trim().is_empty() {
                patch.insert("due".into(), Value::Null);
                keeps_due = false;
            } else {
                let all_day = is_date(s);
                let due = json!(recur::fmt_local(requested_time(s, user, zone, all_day)?));
                patch.insert("due".into(), due.clone());
                patch.insert("showWithoutTime".into(), json!(all_day));
                patch.insert("timeZone".into(), if all_day { Value::Null } else { json!(zone.name()) });
                keeps_due = true;
                // a repeating task whose start is its due date moves its start along (task editor)
                if start_arg.is_none() && !recur::rules(e).is_empty() && e["start"].is_string() && e["start"] == e["due"] {
                    patch.insert("start".into(), due);
                    notes.push(format!("start moves with it to {}", s.trim()));
                }
            }
        }
        if let Some(s) = start_arg {
            if s.trim().is_empty() {
                patch.insert("start".into(), Value::Null);
            } else {
                // a task shows its times as its due date does: only one without a due date takes
                // the all-day or timed form (and zone) from its start
                let all_day = if keeps_due { patch.get("showWithoutTime").unwrap_or(&e["showWithoutTime"]) == &json!(true) } else { is_date(s) };
                let written = recur::fmt_local(requested_time(s, user, zone, all_day)?);
                if all_day && !is_date(s) { start_text = Some(format!("{} (a date, as the task's due date has no time)", &written[..10])); }
                patch.insert("start".into(), json!(written));
                if !keeps_due {
                    patch.insert("showWithoutTime".into(), json!(all_day));
                    patch.insert("timeZone".into(), if all_day { Value::Null } else { json!(zone.name()) });
                }
            }
        }
    } else {
        if let Some(s) = a["location"].as_str() {
            patch.insert("locations".into(), location(s));
        }
        let old_all_day = e["showWithoutTime"] == true;
        // a new zone: the times given are read in it; without new times the event keeps its
        // clock time in the new zone, as the editor's Time zone field does
        let new_zone = events::requested_zone(a, a["allDay"].as_bool().unwrap_or(old_all_day))?;
        let (read, zone) = new_zone.map_or((user, zone), |z| (z, z));
        if let Some(z) = new_zone.filter(|z| e["timeZone"].as_str() != Some(z.name())) {
            patch.insert("timeZone".into(), json!(z.name()));
        }
        if ["start", "end", "allDay"].iter().any(|key| a.get(key).is_some()) {
            let all_day = a["allDay"].as_bool().unwrap_or(old_all_day);
            let start = match a["start"].as_str() {
                Some(s) => requested_time(s, read, zone, all_day)?,
                None => wall(str_arg(e, "start")).ok_or("The event has no valid start.")?,
            };
            let start = if all_day { local_midnight(start.date()) } else { start };
            let end = a["end"].as_str().map(|s| requested_time(s, read, zone, all_day)).transpose()?;
            let elapsed = duration(start, end, all_day, Some(recur::event_duration(e)))?;
            patch.insert("start".into(), json!(recur::fmt_local(start)));
            patch.insert("duration".into(), json!(recur::duration_string(elapsed.num_seconds())));
            if old_all_day != all_day {
                patch.insert("showWithoutTime".into(), json!(all_day));
                patch.insert("timeZone".into(), if all_day { Value::Null } else { json!(zone.name()) });
            }
        }
    }
    let task = cal::is_task(e);
    let mut after = e.clone();
    cal::apply_event_patch(&mut after, &patch);
    let mut tick = false;
    if task {
        let mut extra = Map::new();
        let note = task_extras(a, Some(e), &after, &mut extra)?;
        if extra.contains_key("start") && patch.get("start").is_some_and(Value::is_null) {
            return Err("A repeating task repeats from its start or due date: leave start out to start it on its due date.".into());
        }
        if extra.contains_key("start") && !patch.contains_key("start") {
            notes.push(format!("starts with its due date ({}) so it can repeat", str_arg(&after, "due").trim_end_matches("T00:00:00")));
        }
        if let Some(note) = note { notes.push(note); tick = true; }
        cal::apply_event_patch(&mut after, &extra);
        patch.extend(extra);
    }
    let mut others = 0;
    let mut due_reminders_off = false;
    match requested_reminders(a)? {
        Some(minutes) => {
            if task && !minutes.is_empty() && !after["due"].is_string() { return Err(TASK_NEEDS_DUE.into()); }
            let (alerts, kept) = alerts_patch(Some((e, &after)), Some(calendar), &minutes, task, reserved);
            others = kept;
            patch.extend(alerts);
        }
        // a cleared due date takes the reminders before it off, as `reminders: []` would: nothing
        // to fire from (the others, at a set time or by email, stay)
        None if task && patch.get("due").is_some_and(Value::is_null) && has_minute_alerts(e) => {
            let (alerts, kept) = alerts_patch(Some((e, &after)), Some(calendar), &[], task, reserved);
            others = kept;
            due_reminders_off = true;
            patch.extend(alerts);
        }
        None => {}
    }
    Ok(Edit { patch, notes, tick, others, due_reminders_off, start_text })
}

fn has_minute_alerts(e: &Value) -> bool {
    e["alerts"].as_object().is_some_and(|m| m.values().any(|a| reminder_minutes(a, e).is_some()))
}

fn describe_update(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, e, c, state) = lookup(ctx, str_arg(a, "id"), str_arg(a, "calendar").trim())?;
    let task = cal::is_task(&e);
    require_tasks(ctx, task)?;
    if !writable(&t, &c) { return Err("This calendar does not take changes.".into()); }
    check_types(a)?;
    refuse_other_kind(a, task)?;
    // the card shows a new title and place whole
    for key in ["title", "location"] { if let Some(v) = given(a, key).and_then(Value::as_str) { events::capped(key, v.trim())?; } }
    // moving is its own argument: `calendar` only finds the item. It is resolved first, so new
    // reminders avoid the default-alert ids of the target as well as of the item's calendars.
    let cals = calendars(&t, ctx)?;
    let to = match given(a, "moveTo").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(spec) => {
            let to = move_target(&t, &cals, spec, task)?;
            if to["id"] == c["id"] { return Err(format!("It is already in {}.", str_arg(&c, "name"))); }
            Some(to)
        }
        None => None,
    };
    let list = to.clone().unwrap_or_else(|| c.clone());
    let reserved = crate::cal_editor::reserved_alert_ids(&cals, str_arg(&list, "id"), Some(&e));
    // one occurrence of a series is changed as the editor opens it, then written in its scope
    let (rid, scope) = if task { (None, None) } else { occurrence_scope(a, &e, false)? };
    let (base, occ_start) = match &rid {
        Some(r) => { let (view, start) = events::occurrence_view(&e, r); (view, Some(start)) }
        None => (e.clone(), None),
    };
    let Edit { mut patch, notes, tick, others, due_reminders_off, start_text } = edit_fields(a, &base, &c, &reserved, crate::vacation::user_tz())?;
    let mut event_changes = vec![];
    let mut me = vec![];
    if !task {
        if let Some(z) = given(a, "timeZone").and_then(Value::as_str) {
            let keeps = if given(a, "start").is_none() { " (the same clock time, now in that zone)" } else { "" };
            event_changes.push(format!("time zone → {}{keeps}", z.trim()));
        }
        let start = patch.get("start").and_then(Value::as_str).or(base["start"].as_str()).and_then(wall).ok_or("The event has no valid start.")?;
        // a rule is the series': it starts from the series' start (moved as the occurrence is)
        let anchor = match occ_start {
            Some(opened) => wall(str_arg(&e, "start")).and_then(|s| s.checked_add_signed(start - opened)).ok_or("The event has no valid start.")?,
            None => start,
        };
        if let Some(rule) = events::event_rule(a, anchor)? {
            event_changes.push(format!("repeat → {}", events::rule_patch(rule, Some(&e), &mut patch)));
        }
        event_changes.extend(events::editor_fields(a, Some(&base), &mut patch)?.into_iter().map(|(k, v)| format!("{k} → {v}")));
        me = events::my_addresses(&t, ctx);
        events::edit_guests(a, &base, &me, &mut patch)?;
    }
    let redactor = ctx.settings.provider_redactor();
    let shown = |k: &str, v: &Value| match (k, v) {
        ("steps", _) => steps_text(v),
        (_, Value::String(s)) if s.trim().is_empty() => "none".to_string(),
        (_, Value::String(s)) => super::cap_publication(&events::shown(s), 200, &redactor),
        _ => super::cap_publication(&v.to_string(), 200, &redactor),
    };
    let mut changes: Vec<_> = ["title", "start", "end", "allDay", "due", "location", "description", "completed", "status", "priority", "repeat", "repeatInterval", "steps"].into_iter()
        // a ticked occurrence is said in its own words, below; an event's repeat as its rule
        .filter(|k| !(tick && matches!(*k, "completed" | "status")) && (task || !matches!(*k, "repeat" | "repeatInterval")))
        .filter_map(|k| given(a, k).map(|v| format!("{k} → {}", match (k, &start_text) { ("start", Some(text)) => text.clone(), _ => shown(k, v) }))).collect();
    changes.extend(notes);
    changes.extend(event_changes);
    if let Some(to) = &to {
        patch.extend(crate::cal_editor::calendar_move_patch(str_arg(&c, "id"), str_arg(to, "id")));
        changes.push(format!("move to {}", events::shown(str_arg(to, "name"))));
    }
    if let Some(spec) = given(a, "parent") {
        let spec = spec.as_str().ok_or("Give parent as a task id, or \"\" for none.")?.trim();
        let old = crate::cal_extra::task_parent_uid(&e);
        let (uid, text) = if spec.is_empty() { (String::new(), "none (a top-level task)".to_string()) } else {
            let p = parent_task(&t, ctx, &e, spec, &list)?;
            (str_arg(&p, "uid").to_owned(), format!("“{}”", events::shown(str_arg(&p, "title"))))
        };
        if uid != old { patch.insert("relatedTo".into(), crate::cal_extra::related_with_parent(&e["relatedTo"], &old, &uid)); }
        changes.push(format!("subtask of → {text}"));
    }
    if let Some(minutes) = requested_reminders(a)? {
        changes.push(reminders_change(&minutes, task, others, ""));
    } else if due_reminders_off {
        changes.push(reminders_change(&[], task, others, ", as they need a due date"));
    }
    if patch.is_empty() { return Err("Give at least one field to change.".into()); }
    const NOTHING: &str = "Nothing would change: the event already has what was asked.";
    // `written`: the event (or the occurrence) as it is and as the write leaves it, for the guests
    let mut written = None;
    let (series, patch) = match (&rid, occ_start) {
        (Some(r), Some(start)) => {
            let when = events::occurrence_label(&e, start);
            if scope == Some("this") {
                if crate::cal_editor::single_edit_refusal(&base, &patch).is_some() { return Err(events::ONE_OCCURRENCE.into()); }
                let entry = crate::cal_editor::occurrence_override(&e, r, &patch);
                let old = recur::override_entry(&e, r).map_or_else(|| json!({}), |(_, v)| v.clone());
                if entry == old { return Err(NOTHING.into()); }
                let mut after = base.clone();
                cal::apply_event_patch(&mut after, &patch);
                written = Some((base.clone(), after));
                (format!(" (only its occurrence of {when})"), crate::cal_editor::override_patch(&e, r, entry))
            } else {
                let moves = if patch.contains_key("start") { "; every occurrence moves as this one does" } else { "" };
                (format!(" (the whole series, from its occurrence of {when}{moves})"), crate::cal_editor::scoped_series_update(&e, r, start, &patch, &me))
            }
        }
        _ => {
            let series_wide = ["title", "start", "end", "allDay", "due", "location", "description", "priority", "repeat", "repeatInterval",
                "steps", "parent", "moveTo", "reminders"].iter().any(|k| given(a, k).is_some()) || !tick;
            (if recurring(&e) && series_wide { " (the whole series)".to_string() } else { String::new() }, patch)
        }
    };
    if patch.is_empty() { return Err(NOTHING.into()); }
    // the guests: of what is written (the series' own after "all"), so the card names exactly
    // who the server emails
    if !task {
        let (before, after) = written.unwrap_or_else(|| {
            let mut after = e.clone();
            cal::apply_event_patch(&mut after, &patch);
            (e.clone(), after)
        });
        let series = scope != Some("this") && recurring(&e);
        let g = events::written_guests(a, &before, &after, series, &me)?;
        // last, so the card ends with who is emailed
        changes.extend(g.card);
        a["_send"] = json!(g.send);
        if g.ask { a["_alwaysAsk"] = json!(true); }
    }
    let desc = format!("Change “{}” in {}{series}: {}", events::shown(str_arg(&e, "title")), events::shown(str_arg(&c, "name")), changes.join(", "));
    let mut set = json!({"update": {str_arg(&e, "id"): patch}});
    if !state.is_null() { set["ifInState"] = state; }
    a["_target"] = records::pin(&t);
    a["_calendar"] = list;
    a["_item"] = e;
    a["_set"] = set;
    a["_me"] = json!(me);
    Ok(desc)
}

/// The details box of a change: a new description whole, as it is written (and emailed to the
/// guests when the card says so), never cut off.
fn update_details(a: &Value) -> Option<String> {
    let text = a["description"].as_str()?;
    let sent = if a["_send"] == true { " (as emailed to the guests)" } else { "" };
    Some(if text.trim().is_empty() { format!("New description{sent}: none") } else { format!("New description{sent}:\n{}", events::details_text(text)) })
}

/// The occurrence and scope `a` names for a repeating event. Without an occurrence a change is
/// to the whole series; a delete of a repeating event must say which (`deleting`).
fn occurrence_scope(a: &Value, e: &Value, deleting: bool) -> Result<(Option<String>, Option<&'static str>), String> {
    let scope = events::requested_scope(a)?;
    let rid = events::requested_occurrence(a, e)?;
    match (&rid, scope) {
        (_, Some("following")) if !deleting => Err(events::FOLLOWING_EDIT.into()),
        (Some(_), None) => Err("Give scope with occurrence: \"this\" for that occurrence only, or \"all\" for the whole series.".into()),
        (None, Some("this" | "following")) => Err("Give occurrence (the occurrence value from list_events) with that scope.".into()),
        (None, None) if deleting && recurring(e) => Err(format!("“{}” repeats. Give scope: \"this\" or \"following\" with occurrence (from list_events), or \"all\" for the whole series.", events::shown(str_arg(e, "title")))),
        (_, Some(_)) if !recurring(e) => Err("This event doesn't repeat: leave scope out.".into()),
        _ => Ok((rid, scope)),
    }
}

/// The calendar or task list `spec` names in the item's own account, that takes this kind.
fn move_target(t: &Target, cals: &[Value], spec: &str, task: bool) -> Result<Value, String> {
    let mut found: Vec<Value> = cals.iter().filter(|c| matches(t, c, spec)).cloned().collect();
    let what = if task { "task list" } else { "calendar" };
    match found.len() {
        0 => Err(format!("No {what} called {spec} in this item's account (items can't move between accounts).")),
        1 => {
            let to = found.remove(0);
            if disabled(&to) || !writable(t, &to) || !supports(&to, task) {
                return Err(format!("{} can't take this {}.", str_arg(&to, "name"), if task { "task" } else { "event" }));
            }
            Ok(to)
        }
        _ => Err(format!("More than one {what} matches {spec}. Use its id from list_calendars.")),
    }
}

/// Task `spec` as the new parent of task `e`: in the same list (after a move), not the task
/// itself nor one of its own subtasks at any depth (the task editor's "Subtask of" choices).
fn parent_task(t: &Target, ctx: &Ctx, e: &Value, spec: &str, list: &Value) -> Result<Value, String> {
    let Some(local) = records::local_id(t, spec) else { return Err("A subtask must be in the same account as its parent.".into()) };
    let all: Vec<Value> = items(t, ctx)?.into_iter().filter(cal::is_task).collect();
    let p = all.iter().find(|x| x["id"] == local).ok_or_else(|| format!("No task with id {spec} in this task's account."))?;
    if p["id"] == e["id"] { return Err("A task can't be its own subtask.".into()); }
    if str_arg(p, "uid").is_empty() { return Err("That task has no uid to link a subtask to.".into()); }
    if !in_calendar(p, list) {
        return Err(format!("A subtask goes in its parent's list: “{}” is not in {}. Move the task there with moveTo too.", str_arg(p, "title"), str_arg(list, "name")));
    }
    let me = str_arg(e, "uid");
    let mut up = str_arg(p, "uid").to_owned();
    for _ in 0..=all.len() {
        if up.is_empty() { break; }
        if up == me { return Err("That task is a subtask of this one: a task can't be under its own subtask.".into()); }
        up = all.iter().find(|x| x["uid"] == up.as_str()).map(crate::cal_extra::task_parent_uid).unwrap_or_default();
    }
    Ok(p.clone())
}

fn describe_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, e, c, state) = lookup(ctx, str_arg(a, "id"), str_arg(a, "calendar").trim())?;
    require_tasks(ctx, cal::is_task(&e))?;
    if !writable(&t, &c) { return Err("This calendar does not take changes.".into()); }
    let task = cal::is_task(&e);
    if task { refuse_other_kind(a, true)?; }
    let kind = if task { "task" } else { "event" };
    let title = events::shown(str_arg(&e, "title"));
    let (rid, scope) = if task { (None, None) } else { occurrence_scope(a, &e, true)? };
    // the calendar's delete: one occurrence is excluded, "this and following" ends the series
    // before it, the rest destroys the event (crate::cal_editor::plan_deletion)
    let label = events::shown(str_arg(&c, "name"));
    // who a cancellation reaches: the occurrence's own guests (`only`), or the series' and those of
    // its occurrences that go (`from` on, or all)
    let (mut desc, mut set, only, from) = match (&rid, scope) {
        (Some(r), Some(s @ ("this" | "following"))) => {
            let choice = if s == "this" { 0 } else { 1 };
            let (view, start) = events::occurrence_view(&e, r);
            let when = events::occurrence_label(&e, start);
            let desc = match crate::cal_editor::plan_deletion(&e, Some(r), choice)? {
                crate::cal_editor::Deletion::Patch(_, patch) => {
                    let desc = if s == "this" { format!("Delete only the occurrence of {when} of “{title}” from {label} (the rest of the series stays)") }
                        else { format!("Delete “{title}” from {label} from its occurrence of {when} on (earlier ones stay)") };
                    let (only, from) = if s == "this" { (Some(view), None) } else { (None, Some(r.clone())) };
                    (desc, json!({"update": {str_arg(&e, "id"): patch}}), only, from)
                }
                // "this and following" from the first occurrence is the whole series
                crate::cal_editor::Deletion::Remove(_) => (format!("Delete event “{title}” from {label} (the whole series: {when} is its first occurrence)"), json!({"destroy": [e["id"]]}), None, None),
            };
            desc
        }
        _ => {
            let series = if recurring(&e) { " (the whole series)" } else { "" };
            let start = str_arg(&e, "start");
            let on = if start.is_empty() { String::new() } else { format!(" on {start}") };
            (format!("Delete {kind} “{title}” from {label}{on}{series}"), json!({"destroy": [e["id"]]}), None, None)
        }
    };
    if !task {
        let me = events::my_addresses(&t, ctx);
        let (send, note) = events::delete_guests(&e, only.as_ref(), from.as_deref(), &me);
        if let Some(note) = note { desc.push_str(&format!("; {note}")); }
        a["_send"] = json!(send);
    }
    if !state.is_null() { set["ifInState"] = state; }
    a["_target"] = records::pin(&t);
    a["_calendar"] = c;
    a["_item"] = e;
    a["_set"] = set;
    Ok(desc)
}

fn set(a: &Value, ctx: &Ctx) -> Result<(Target, Value), String> {
    require_tasks(ctx, cal::is_task(&a["_item"]) || cal::is_task(&a["_set"]["create"]["n"]))?;
    let t = records::approved(ctx, cal::CAL, &a["_target"])?;
    if a["_item"].is_object() { unchanged(&t, ctx, &a["_item"])?; }
    let mut request = a["_set"].clone();
    // the server emails guests only when the card said so (`_send`, set by describe)
    request["sendSchedulingMessages"] = json!(a["_send"] == true);
    let response = t.request(ctx, SET, request)?;
    Ok((t, response))
}

/// The item as the server holds it now must be the one the card was made from: a change made
/// meanwhile (another device, a new invitation update) could change what the write means.
fn unchanged(t: &Target, ctx: &Ctx, pinned: &Value) -> Result<(), String> {
    let r = t.request(ctx, GET, json!({"ids": [pinned["id"]]}))?;
    match r["list"].as_array().and_then(|l| l.iter().find(|e| e["id"] == pinned["id"])) {
        Some(now) if now == pinned => Ok(()),
        Some(_) => Err(format!("“{}” changed after the card was shown, so nothing was changed. Look it up again before trying again.", str_arg(pinned, "title"))),
        None => Err(format!("“{}” is gone, so nothing was changed.", str_arg(pinned, "title"))),
    }
}

fn create(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, r) = set(a, ctx)?;
    if r["created"]["n"].is_null() && r["notCreated"]["n"].is_null() { return Ok(Outcome::error(UNCONFIRMED)); }
    let id = crate::jmap::created_id(&r, "n")?;
    let told = if a["_send"] == true { " The guests are emailed invitations." } else { "" };
    Ok(Outcome::ok(format!("Added to {} (id {}).{told}", str_arg(&a["_calendar"], "name"), records::id(&t, &id))))
}

fn update(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, r) = set(a, ctx)?;
    let mut e = a["_item"].clone();
    let id = str_arg(&e, "id").to_owned();
    check_set(&r, std::slice::from_ref(&id), false)?;
    // the patch's keys are JSON Pointer paths (recurrenceOverrides/<date>, calendarIds/<id>)
    if let Some(patch) = a["_set"]["update"][&id].as_object() { cal::apply_event_patch(&mut e, patch); }
    let me: Vec<String> = serde_json::from_value(a["_me"].clone()).unwrap_or_default();
    let item = item(&t, &listed(&e), &a["_calendar"], None, crate::vacation::user_tz(), &ctx.settings.provider_redactor(), &|| me.clone());
    let told = if a["_send"] == true { " The guests are emailed the change." } else { "" };
    Ok(Outcome::ok(format!("Updated:{told} {}", pretty(&item))))
}

fn delete(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (_, r) = set(a, ctx)?;
    let whole = a["_set"]["destroy"].is_array();
    check_set(&r, &[str_arg(&a["_item"], "id").to_owned()], whole)?;
    let what = if whole { "Deleted" } else { "Deleted the chosen occurrences of" };
    let told = if a["_send"] == true { " The guests are emailed the cancellation." } else { "" };
    Ok(Outcome::ok(format!("{what} “{}” from {}.{told}", str_arg(&a["_item"], "title"), str_arg(&a["_calendar"], "name"))))
}
