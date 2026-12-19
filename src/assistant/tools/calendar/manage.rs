//! Managing calendars, as Settings › Calendars does: create one (a name and a colour), rename,
//! recolour, show or hide it in the calendar views, and delete one that is not the default, with
//! everything in it.
use super::super::mail::{str_arg, Target};
use super::super::{bool_, obj, records, str_, Ctx, Outcome, Risk, Tool};
use super::events::shown;
use super::{calendars, in_calendar, items, matches};
use crate::calendar as cal;
use crate::server_settings::CAL_COLORS;
use serde_json::{json, Map, Value};

const MAX_NAME: usize = 100;
const CHANGED: &str = "The calendar changed after the card was shown, so nothing was changed. Look at list_calendars again before trying again.";

fn color_param() -> Value {
    str_("A colour name (blue, red, green, amber, violet, pink, teal, orange, cyan, lime, indigo, purple, rose, sky) or an RGB hex value such as #8b5cf6.")
}

pub(super) fn tools() -> Vec<Tool> {
    let tool = |name, description, parameters, risk, describe, run| Tool {
        name, description, parameters, risk, describe: Some(describe), details: None, confirm_label: None, run: Some(run), timeout_ms: Some(15_000),
    };
    vec![
        tool("create_calendar", "Create a calendar, as Settings › Calendars does: a name and optionally a colour.",
            obj(json!({"name": str_(""), "color": color_param(),
                "account": str_("Only with more than one calendar account: the login and account of a calendar from list_calendars (the part of its id before the last /).")}), &["name"]),
            Risk::Change, describe_create, create),
        tool("update_calendar", "Rename or recolour a calendar, or show or hide it in the calendar views (a hidden calendar's events are not listed).",
            obj(json!({"id": str_("The calendar's id or name from list_calendars."), "name": str_("The new name."), "color": color_param(),
                "visible": bool_("Show (true) or hide (false) it in the calendar views.")}), &["id"]),
            Risk::Change, describe_update, update),
        Tool {
            confirm_label: Some(|_| Some("Delete calendar".into())),
            ..tool("delete_calendar", "Delete a calendar and every event and task in it. The default calendar can't be deleted. The user is always asked first.",
                obj(json!({"id": str_("The calendar's id or name from list_calendars.")}), &["id"]), Risk::Confirm, describe_delete, delete)
        },
    ]
}

fn requested_name(a: &Value) -> Result<Option<String>, String> {
    let Some(v) = a.get("name").filter(|v| !v.is_null()) else { return Ok(None) };
    let name = v.as_str().ok_or("Give name as text.")?.trim();
    if name.is_empty() { return Err("Give the calendar a name.".into()); }
    if name.chars().any(|c| c.is_control() || crate::code_preview::invisible(c) && c != ' ') {
        return Err(format!("The name “{}” has hidden or control characters.", shown(name)));
    }
    if name.chars().count() > MAX_NAME { return Err(format!("Keep the name under {MAX_NAME} characters.")); }
    Ok(Some(name.to_owned()))
}

/// A colour as Settings' colour menu or its custom field takes it, and how the card names it.
fn requested_color(a: &Value) -> Result<Option<(String, String)>, String> {
    let Some(v) = a.get("color").filter(|v| !v.is_null()) else { return Ok(None) };
    let s = v.as_str().ok_or("Give color as text.")?.trim();
    if let Some((hex, name)) = CAL_COLORS.iter().find(|(hex, name)| name.eq_ignore_ascii_case(s) || hex.eq_ignore_ascii_case(s)) {
        return Ok(Some((hex.to_string(), format!("{} ({hex})", name.to_lowercase()))));
    }
    let digits = s.strip_prefix('#').ok_or_else(|| format!("{s} is not a colour: give a colour name or a hex value such as #8b5cf6."))?;
    if !matches!(digits.len(), 3 | 6) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{s} is not a colour: give a colour name or a hex value such as #8b5cf6."));
    }
    let hex = s.to_ascii_lowercase();
    Ok(Some((hex.clone(), hex)))
}

fn writable_targets(ctx: &Ctx) -> Vec<Target> {
    records::targets(ctx, cal::CAL).into_iter().filter(|t| !records::is_read_only(t)).collect()
}

fn describe_create(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let name = requested_name(a)?.ok_or("Give the calendar a name.")?;
    let targets = writable_targets(ctx);
    let account = str_arg(a, "account").trim().trim_end_matches('/');
    let t = match targets.len() {
        0 => return Err("No calendar account here takes new calendars.".into()),
        _ if !account.is_empty() => targets.into_iter().find(|t| format!("{}/{}", t.login, t.account) == account)
            .ok_or_else(|| format!("No calendar account {account}."))?,
        1 => targets.into_iter().next().unwrap(),
        _ => return Err(format!("There is more than one calendar account: give account, one of {}.",
            targets.iter().map(|t| format!("{}/{}", t.login, t.account)).collect::<Vec<_>>().join(", "))),
    };
    let existing = calendars(&t, ctx)?;
    // no colour asked: the next one of the palette, as Settings gives a new calendar
    let (hex, color) = requested_color(a)?.unwrap_or_else(|| {
        let (hex, n) = CAL_COLORS[existing.len() % CAL_COLORS.len()];
        (hex.to_string(), format!("{} ({hex})", n.to_lowercase()))
    });
    a["_target"] = records::pin(&t);
    a["_set"] = json!({"create": {"n": crate::server_settings::calendar_create(&name, &hex)}});
    a["_name"] = json!(name);
    Ok(format!("Create calendar “{name}” (colour {color})"))
}

fn create(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = records::approved(ctx, cal::CAL, &a["_target"])?;
    let r = t.request(ctx, "Calendar/set", a["_set"].clone())?;
    let id = crate::jmap::created_id(&r, "n")?;
    Ok(Outcome::ok(format!("Created calendar “{}” (id {}).", str_arg(a, "_name"), records::id(&t, &id))))
}

/// The calendar `spec` (an id or a name) names among the user's own, and its account's state.
fn find(ctx: &Ctx, spec: &str) -> Result<(Target, Value, Value), String> {
    let spec = spec.trim();
    if spec.is_empty() { return Err("Give the calendar's id or name.".into()); }
    let mut found = None;
    for t in records::targets(ctx, cal::CAL) {
        let r = t.request(ctx, "Calendar/get", json!({"ids": null, "properties": cal::CAL_PROPS}))?;
        for c in r["list"].as_array().into_iter().flatten().filter(|c| matches(&t, c, spec)) {
            if found.is_some() { return Err("More than one calendar matches. Use its id from list_calendars.".into()); }
            found = Some((records::pin(&t), c.clone(), r["state"].clone()));
        }
    }
    let (key, c, state) = found.ok_or_else(|| format!("No calendar called {spec}."))?;
    let t = records::approved(ctx, cal::CAL, &key)?;
    if records::is_read_only(&t) || c["myRights"]["mayAdmin"] == false { return Err(format!("{} can't be changed from here.", str_arg(&c, "name"))); }
    Ok((t, c, state))
}

/// The calendar as it is now: the change is refused when it is not the one on the card.
fn unchanged(t: &Target, ctx: &Ctx, pinned: &Value) -> Result<(), String> {
    let r = t.request(ctx, "Calendar/get", json!({"ids": [pinned["id"]], "properties": cal::CAL_PROPS}))?;
    match r["list"].as_array().and_then(|l| l.iter().find(|c| c["id"] == pinned["id"])) {
        Some(now) if now == pinned => Ok(()),
        Some(_) => Err(CHANGED.into()),
        None => Err("The calendar is gone, so nothing was changed.".into()),
    }
}

fn describe_update(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, c, state) = find(ctx, str_arg(a, "id"))?;
    let mut patch = Map::new();
    let mut card = vec![];
    if let Some(name) = requested_name(a)? {
        if name != str_arg(&c, "name") { card.push(format!("name → “{name}”")); patch.insert("name".into(), json!(name)); }
    }
    if let Some((hex, text)) = requested_color(a)? {
        if !c["color"].as_str().is_some_and(|old| old.eq_ignore_ascii_case(&hex)) { card.push(format!("colour → {text}")); patch.insert("color".into(), json!(hex)); }
    }
    if let Some(v) = a.get("visible").filter(|v| !v.is_null()) {
        let on = v.as_bool().ok_or("Give visible as true or false.")?;
        if on != (c["isVisible"] != false) {
            card.push(if on { "shown in the calendar views".into() } else { "hidden from the calendar views (its events are not listed)".into() });
            patch.insert("isVisible".into(), json!(on));
        }
    }
    if patch.is_empty() { return Err("Nothing to change: give a new name, color or visible.".into()); }
    // hiding a calendar takes its events out of sight (and out of the lists): asked even in
    // Automatic mode
    if patch.get("isVisible") == Some(&json!(false)) { a["_alwaysAsk"] = json!(true); }
    let desc = format!("Change calendar “{}”: {}", shown(str_arg(&c, "name")), card.join(", "));
    let mut set = json!({"update": {str_arg(&c, "id"): patch}});
    if !state.is_null() { set["ifInState"] = state; }
    a["_target"] = records::pin(&t);
    a["_calendar"] = c;
    a["_set"] = set;
    Ok(desc)
}

fn update(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = records::approved(ctx, cal::CAL, &a["_target"])?;
    unchanged(&t, ctx, &a["_calendar"])?;
    let r = t.request(ctx, "Calendar/set", a["_set"].clone())?;
    super::super::mail::check_set(&r, &[str_arg(&a["_calendar"], "id").to_owned()], false)?;
    Ok(Outcome::ok(format!("Changed calendar “{}”.", str_arg(&a["_calendar"], "name"))))
}

/// The ids of the events and tasks in calendar `c`, sorted, and how many of each kind.
fn contents(t: &Target, ctx: &Ctx, c: &Value) -> Result<(Vec<String>, usize, usize, usize), String> {
    let mut ids = vec![];
    let (mut events, mut tasks, mut meetings) = (0, 0, 0);
    for e in items(t, ctx)?.into_iter().filter(|e| in_calendar(e, c)) {
        if cal::is_task(&e) { tasks += 1 } else { events += 1 }
        if e["participants"].as_object().is_some_and(|p| p.len() > 1) { meetings += 1; }
        ids.push(str_arg(&e, "id").to_owned());
    }
    ids.sort();
    Ok((ids, events, tasks, meetings))
}

fn count(n: usize, one: &str, many: &str) -> String { if n == 1 { format!("1 {one}") } else { format!("{n} {many}") } }

fn describe_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, c, state) = find(ctx, str_arg(a, "id"))?;
    if c["isDefault"] == true { return Err(format!("“{}” is the default calendar, which can't be deleted.", str_arg(&c, "name"))); }
    let (ids, events, tasks, meetings) = contents(&t, ctx, &c)?;
    let what = match (events, tasks) {
        (0, 0) => "it is empty".to_string(),
        (e, 0) => format!("and the {} in it", count(e, "event", "events")),
        (0, k) => format!("and the {} in it", count(k, "task", "tasks")),
        (e, k) => format!("and the {} and {} in it", count(e, "event", "events"), count(k, "task", "tasks")),
    };
    let what = if events + tasks == 0 { format!("({what})") } else { what };
    let meetings = match meetings {
        0 => String::new(),
        // Calendar/set has no sendSchedulingMessages: the guests get no cancellation
        n => format!("; {} with guests, who are NOT emailed a cancellation", count(n, "of them is a meeting", "of them are meetings")),
    };
    let desc = format!("Delete calendar “{}” {what}{meetings}. This can't be undone.", shown(str_arg(&c, "name")));
    let mut set = json!({"destroy": [c["id"]], "onDestroyRemoveEvents": true});
    if !state.is_null() { set["ifInState"] = state; }
    a["_target"] = records::pin(&t);
    a["_calendar"] = c;
    a["_ids"] = json!(ids);
    a["_set"] = set;
    Ok(desc)
}

fn delete(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = records::approved(ctx, cal::CAL, &a["_target"])?;
    unchanged(&t, ctx, &a["_calendar"])?;
    // what goes with it is what the card counted
    if json!(contents(&t, ctx, &a["_calendar"])?.0) != a["_ids"] {
        return Err("Events were added to or removed from the calendar after the card was shown, so nothing was deleted. Ask again.".into());
    }
    let r = t.request(ctx, "Calendar/set", a["_set"].clone())?;
    super::super::mail::check_set(&r, &[str_arg(&a["_calendar"], "id").to_owned()], true)?;
    Ok(Outcome::ok(format!("Deleted calendar “{}” and everything in it.", str_arg(&a["_calendar"], "name"))))
}
