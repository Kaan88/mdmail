//! Assistant calendar and task tools over JSCalendar (5.9).
use super::mail::{check_set, str_arg, Target};
use super::{bool_, json as pretty, obj, records, str_, Ctx, Outcome, Risk, Tool};
use crate::{calendar as cal, recurrence as recur};
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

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
const UPDATE_REMINDERS: &str = "Replace all reminders of the item with these, as whole minutes before an event's start or a task's due time (0 = at that time, 1440 = a day before); [] removes them all; leave out to keep them. A task needs a due date to have a reminder.";
const UPDATE_EVENT_REMINDERS: &str = "Replace all reminders of the event with these, as whole minutes before its start (0 = at the start, 1440 = a day before); [] removes them all; leave out to keep them.";

pub(super) fn task_only_tool(name: &str) -> bool { matches!(name, "list_tasks" | "create_task") }

pub(super) fn describe_event_only(def: &mut crate::assistant::ToolDef) {
    match def.name.as_str() {
        "list_calendars" => def.description = "List event calendars.".into(),
        "update_calendar_item" => {
            def.description = "Change an event by id, including its reminders. Changes to a recurring event affect the entire series.".into();
            if let Some(properties) = def.parameters["properties"].as_object_mut() {
                properties.remove("due");
                properties.remove("completed");
                properties.insert("reminders".into(), reminders_param(UPDATE_EVENT_REMINDERS));
            }
        }
        "delete_calendar_item" => def.description = "Delete an event by id. A recurring event deletes the whole series. The user is always asked first.".into(),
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
    vec![
        read("list_calendars", "List calendars and whether they take events or tasks.", obj(json!({}), &[]), list),
        read("list_events", "List calendar events between two ISO 8601 dates or times, defaulting to the next 7 days. Each event lists its reminders as minutes before its start.",
            obj(json!({"from": p(), "to": p(), "calendar": p(), "text": str_("Match title, place or notes.")}), &[]), events),
        read("list_tasks", "List tasks (to-dos) with ids. Each task lists its reminders as minutes before its due time.",
            obj(json!({"includeCompleted": bool_("")}), &[]), tasks),
        Tool {
            details: Some(|a| a["description"].as_str().filter(|text| !text.is_empty()).map(str::to_owned)),
            ..action("create_event", "Add an event using ISO 8601 local times, or dates with allDay true, optionally with reminders.",
            obj(json!({"title": p(), "start": p(), "end": p(), "allDay": bool_(""), "location": p(),
                "description": p(), "calendar": p(), "reminders": reminders_param(EVENT_REMINDERS)}), &["title", "start"]), Risk::Change, describe_event, create)
        },
        action("create_task", "Add a task, optionally with a due date or time in ISO 8601 and reminders before it is due.",
            obj(json!({"title": p(), "due": p(), "description": p(), "calendar": p(), "reminders": reminders_param(TASK_REMINDERS)}), &["title"]),
            Risk::Change, describe_task, create),
        action("update_calendar_item", "Change an event or task by id, including its reminders. Changes to a recurring event affect the entire series.",
            obj(json!({"id": p(), "calendar": p(), "title": p(), "start": p(), "end": p(), "allDay": bool_(""),
                "due": p(), "location": p(), "description": p(), "completed": bool_(""),
                "reminders": reminders_param(UPDATE_REMINDERS)}), &["id"]),
            Risk::Change, describe_update, update),
        Tool {
            confirm_label: Some(|_| Some("Delete".into())),
            ..action("delete_calendar_item", "Delete an event or task by id. A recurring event deletes the whole series. The user is always asked first.",
                obj(json!({"id": p(), "calendar": p()}), &["id"]), Risk::Confirm, describe_delete, delete)
        },
    ]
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
            "id": records::id(&t, str_arg(&c, "id")), "name": c["name"], "type": "jmap",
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

fn recurring(e: &Value) -> bool {
    e["recurrenceRules"].as_array().is_some_and(|v| !v.is_empty())
        || e["recurrenceOverrides"].as_object().is_some_and(|v| !v.is_empty())
        || e["recurrenceId"].is_string()
}

fn item(t: &Target, e: &Value, calendar: &Value, occurrence: Option<&recur::Occurrence>, user: Tz,
    redactor: &super::super::redact::Redactor) -> Value {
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
    } else {
        row["allDay"] = json!(all_day);
    }
    let (minutes, other) = reminders_of(e, calendar);
    if !minutes.is_empty() { row["reminders"] = json!(minutes); }
    if other > 0 { row["otherReminders"] = json!(other); }
    row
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
/// reminders `minutes`. A reminder it already has keeps its alert and id; new ones get ids that are
/// not the calendar's default-alert ids (Stalwart drops alerts under those), and an item that used
/// its calendar's defaults leaves them, as in the editors.
fn alerts_patch(e: Option<&Value>, minutes: &[i64], task: bool, calendar: &Value) -> Map<String, Value> {
    let own = e.and_then(|e| e["alerts"].as_object()).cloned().unwrap_or_default();
    let uses_defaults = e.is_some_and(|e| e["useDefaultAlerts"] == true);
    let mut kept = Map::new();
    let mut added = vec![];
    for &m in minutes {
        let same = own.iter().find(|(id, a)| !kept.contains_key(id.as_str()) && e.is_some_and(|e| reminder_minutes(a, e) == Some(m)));
        match same {
            Some((id, a)) => { kept.insert(id.clone(), a.clone()); }
            None => added.push(new_alert(m, task)),
        }
    }
    let mut taken: Vec<String> = own.keys().cloned().collect();
    taken.extend(crate::cal_editor::reserved_alert_ids(std::slice::from_ref(calendar), str_arg(calendar, "id"), None));
    let alerts = if uses_defaults {
        crate::reminders::with_own_ids(kept.into_iter().map(|(_, a)| a).chain(added).collect(), &taken)
    } else {
        let mut m = kept;
        m.extend(crate::reminders::with_own_ids(added, &taken));
        m
    };
    let mut patch = Map::new();
    if e.is_none() || uses_defaults { patch.insert("useDefaultAlerts".into(), json!(false)); }
    if !alerts.is_empty() { patch.insert("alerts".into(), Value::Object(alerts)); }
    else if e.is_some() { patch.insert("alerts".into(), Value::Null); }
    patch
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
        for e in items(&t, ctx)?.into_iter().filter(|e| !cal::is_task(e)) {
            ctx.checkpoint()?;
            let Some(c) = calendars.iter().find(|c| !disabled(c) && in_calendar(&e, c)) else { continue; };
            let all_day = e["showWithoutTime"] == true;
            let zone = item_tz(&e, user);
            let (f, end) = if all_day { (f, end) } else {
                (absolute.0.with_timezone(&zone).naive_local(), absolute.1.with_timezone(&zone).naive_local())
            };
            for occ in recur::occurrences(&e, f, end) {
                let row = item(&t, &e, c, Some(&occ), user, &redactor);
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
    let mut rows = vec![];
    for t in records::targets(ctx, cal::CAL) {
        let cals = calendars(&t, ctx)?;
        if cals.iter().all(disabled) { continue; }
        for e in items(&t, ctx)?.into_iter().filter(cal::is_task) {
            let Some(c) = cals.iter().find(|c| !disabled(c) && in_calendar(&e, c)) else { continue; };
            let row = item(&t, &e, c, None, user, &redactor);
            if row["completed"] != true || a["includeCompleted"] == true {
                rows.push(row);
                if rows.len() == LIMIT { return Ok(Outcome::ok(pretty(&json!(rows)))); }
            }
        }
    }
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
    let title = str_arg(a, "title").trim();
    if title.is_empty() { return Err("Give it a title.".into()); }
    let (t, c) = choose(ctx, str_arg(a, "calendar").trim(), task)?;
    let label = str_arg(&c, "name");
    let mut e = json!({"@type": if task { "Task" } else { "Event" }, "title": title, "uid": cal::new_uid(),
        "calendarIds": {str_arg(&c, "id"): true}});
    if let Some(d) = a["description"].as_str() { e["description"] = json!(d); }
    let reminders = requested_reminders(a)?;
    if task && reminders.as_ref().is_some_and(|r| !r.is_empty()) && str_arg(a, "due").trim().is_empty() {
        return Err(TASK_NEEDS_DUE.into());
    }
    let mut desc = if task {
        let due = str_arg(a, "due");
        e["progress"] = json!("needs-action");
        if !due.is_empty() {
            let all_day = NaiveDate::parse_from_str(due.trim(), "%Y-%m-%d").is_ok();
            e["due"] = json!(recur::fmt_local(requested_time(due, user, user, all_day)?));
            e["showWithoutTime"] = json!(all_day);
            if !all_day { e["timeZone"] = json!(user.name()); }
            format!("Add task “{title}” to {label}, due {due}")
        } else { format!("Add task “{title}” to {label}") }
    } else {
        let all_day = a["allDay"] == true;
        let start = requested_time(str_arg(a, "start"), user, user, all_day)?;
        let end = a["end"].as_str().map(|s| requested_time(s, user, user, all_day)).transpose()?;
        let elapsed = duration(start, end, all_day, None)?;
        e["start"] = json!(recur::fmt_local(start));
        e["duration"] = json!(recur::duration_string(elapsed.num_seconds()));
        e["showWithoutTime"] = json!(all_day);
        if !all_day { e["timeZone"] = json!(user.name()); }
        let place = str_arg(a, "location");
        if !place.is_empty() { e["locations"] = location(place); }
        let end = start.checked_add_signed(elapsed).ok_or("Date range is too large.")?;
        let place = if place.is_empty() { String::new() } else { format!(" at {place}") };
        format!("Add event “{title}” in {label} on {start} – {end}{place}")
    };
    if let Some(minutes) = reminders {
        if let Some(fields) = e.as_object_mut() { fields.extend(alerts_patch(None, &minutes, task, &c)); }
        desc.push_str(&format!(", reminders: {}", reminders_text(&minutes, task)));
    }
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

fn edit_fields(a: &Value, e: &Value, calendar: &Value, user: Tz) -> Result<Map<String, Value>, String> {
    let mut patch = Map::new();
    for key in ["title", "description"] {
        if let Some(text) = a.get(key) {
            let text = text.as_str().ok_or_else(|| format!("Give {key} as text."))?;
            if key == "title" && text.trim().is_empty() { return Err("Give it a title.".into()); }
            patch.insert(key.into(), json!(text));
        }
    }
    let zone = item_tz(e, user);
    if cal::is_task(e) {
        if let Some(done) = a["completed"].as_bool() {
            patch.insert("progress".into(), json!(if done { "completed" } else { "needs-action" }));
            patch.insert("percentComplete".into(), json!(if done { 100 } else { 0 }));
            patch.insert("progressUpdated".into(), if done { json!(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)) } else { Value::Null });
        }
        for key in ["start", "due"] {
            if let Some(s) = a[key].as_str() {
                if s.is_empty() {
                    patch.insert(key.into(), Value::Null);
                } else {
                    let all_day = NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok();
                    patch.insert(key.into(), json!(recur::fmt_local(requested_time(s, user, zone, all_day)?)));
                    if key == "due" || a.get("due").is_none() {
                        patch.insert("showWithoutTime".into(), json!(all_day));
                        patch.insert("timeZone".into(), if all_day { Value::Null } else { json!(zone.name()) });
                    }
                }
            }
        }
    } else {
        if let Some(s) = a["location"].as_str() {
            patch.insert("locations".into(), location(s));
        }
        if ["start", "end", "allDay"].iter().any(|key| a.get(key).is_some()) {
            let old_all_day = e["showWithoutTime"] == true;
            let all_day = a["allDay"].as_bool().unwrap_or(old_all_day);
            let start = match a["start"].as_str() {
                Some(s) => requested_time(s, user, zone, all_day)?,
                None => wall(str_arg(e, "start")).ok_or("The event has no valid start.")?,
            };
            let start = if all_day { local_midnight(start.date()) } else { start };
            let end = a["end"].as_str().map(|s| requested_time(s, user, zone, all_day)).transpose()?;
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
    for (key, v) in &patch { after[key] = v.clone(); }
    match requested_reminders(a)? {
        Some(minutes) => {
            if task && !minutes.is_empty() && !after["due"].is_string() { return Err(TASK_NEEDS_DUE.into()); }
            patch.extend(alerts_patch(Some(&after), &minutes, task, calendar));
        }
        // the task editor takes a task's reminders off with its due date: nothing to fire from
        None if task && patch.get("due").is_some_and(Value::is_null) && has_own_alerts(e) => {
            patch.insert("alerts".into(), Value::Null);
            if e["useDefaultAlerts"] == true { patch.insert("useDefaultAlerts".into(), json!(false)); }
        }
        None => {}
    }
    if patch.is_empty() { return Err("Give at least one field to change.".into()); }
    Ok(patch)
}

fn has_own_alerts(e: &Value) -> bool { e["alerts"].as_object().is_some_and(|m| !m.is_empty()) }

fn describe_update(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, e, c, state) = lookup(ctx, str_arg(a, "id"), str_arg(a, "calendar").trim())?;
    require_tasks(ctx, cal::is_task(&e))?;
    if !writable(&t, &c) { return Err("This calendar does not take changes.".into()); }
    let patch = edit_fields(a, &e, &c, crate::vacation::user_tz())?;
    let redactor = ctx.settings.provider_redactor();
    let mut changes: Vec<_> = ["title", "start", "end", "allDay", "due", "location", "description", "completed"].into_iter()
        .filter_map(|k| a.get(k).map(|v| format!("{k} → {}", super::cap_publication(&v.to_string(), 200, &redactor)))).collect();
    let task = cal::is_task(&e);
    if let Some(minutes) = requested_reminders(a)? {
        changes.push(format!("reminders → {}", reminders_text(&minutes, task)));
    } else if task && patch.contains_key("alerts") {
        changes.push("reminders → none (they need a due date)".into());
    }
    let series = if recurring(&e) { " (the whole series)" } else { "" };
    let desc = format!("Change “{}” in {}{series}: {}", str_arg(&e, "title"), str_arg(&c, "name"), changes.join(", "));
    let mut set = json!({"update": {str_arg(&e, "id"): patch}});
    if !state.is_null() { set["ifInState"] = state; }
    a["_target"] = records::pin(&t);
    a["_calendar"] = c;
    a["_item"] = e;
    a["_set"] = set;
    Ok(desc)
}

fn describe_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, e, c, state) = lookup(ctx, str_arg(a, "id"), str_arg(a, "calendar").trim())?;
    require_tasks(ctx, cal::is_task(&e))?;
    if !writable(&t, &c) { return Err("This calendar does not take changes.".into()); }
    let kind = if cal::is_task(&e) { "task" } else { "event" };
    let series = if recurring(&e) { " (the whole series)" } else { "" };
    let start = str_arg(&e, "start");
    let on = if start.is_empty() { String::new() } else { format!(" on {start}") };
    let desc = format!("Delete {kind} “{}” from {}{on}{series}", str_arg(&e, "title"), str_arg(&c, "name"));
    let mut set = json!({"destroy": [e["id"]]});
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
    let mut request = a["_set"].clone();
    request["sendSchedulingMessages"] = json!(false);
    let response = t.request(ctx, SET, request)?;
    Ok((t, response))
}

fn create(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, r) = set(a, ctx)?;
    if r["created"]["n"].is_null() && r["notCreated"]["n"].is_null() { return Ok(Outcome::error(UNCONFIRMED)); }
    let id = crate::jmap::created_id(&r, "n")?;
    Ok(Outcome::ok(format!("Added to {} (id {}).", str_arg(&a["_calendar"], "name"), records::id(&t, &id))))
}

fn update(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, r) = set(a, ctx)?;
    let mut e = a["_item"].clone();
    let id = str_arg(&e, "id").to_owned();
    check_set(&r, std::slice::from_ref(&id), false)?;
    for (key, v) in a["_set"]["update"][&id].as_object().into_iter().flatten() { e[key] = v.clone(); }
    let item = item(&t, &e, &a["_calendar"], None, crate::vacation::user_tz(), &ctx.settings.provider_redactor());
    Ok(Outcome::ok(format!("Updated: {}", pretty(&item))))
}

fn delete(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (_, r) = set(a, ctx)?;
    check_set(&r, &[str_arg(&a["_item"], "id").to_owned()], true)?;
    Ok(Outcome::ok(format!("Deleted “{}” from {}.", str_arg(&a["_item"], "title"), str_arg(&a["_calendar"], "name"))))
}
