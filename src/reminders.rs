//! Calendar reminders (Bulwark lib/calendar-alerts.ts, hooks/use-calendar-alerts.ts,
//! missed-reminders-dialog.tsx): the alert rows of the event editor, which alerts an event
//! fires (its own, or its calendar's defaults while useDefaultAlerts is on), when, the reads
//! of the events that can fire, and what a check shows now, lists as missed (what came due while
//! the app was closed) and posts as a desktop notification (calendarNotificationsEnabled,
//! calendarNotificationSound).
use crate::calendar::{self, CAL};
use crate::jmap::Client;
use crate::recurrence::{self, parse_local};
use chrono::{Local, NaiveDateTime, TimeZone};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// Reminders older than this when first seen are stale, not shown (Bulwark STALE_THRESHOLD_MS).
pub const STALE_MS: i64 = 10 * 60 * 1000;
/// How far back the missed-reminders dialog looks.
pub const MISSED_WINDOW_MS: i64 = 7 * 24 * 3600 * 1000;
/// How far ahead events are read every refetch: at least 8 days, and as far as the longest
/// calendar default alert reaches. An event's own alert can reach further (an event a month out
/// that reminds 14 days before): those events are found by the far scan, see `needs_far`.
const FETCH_AHEAD_MS: i64 = 8 * 86_400_000;
/// How often the far scan (events starting beyond the read-ahead window) runs: one light query a
/// login every half hour instead of every refetch, and at once when a calendar changes.
const FAR_REFETCH_SECS: u64 = 1800;
/// The least time between two far scans, also when calendar changes keep coming.
const FAR_MIN_GAP_SECS: u64 = 60;

/// The read-ahead window for these calendars: FETCH_AHEAD_MS, or the longest default alert plus a day.
pub fn fetch_ahead(cals: &[Value]) -> i64 {
    let longest = cals.iter().flat_map(|c| ["defaultAlertsWithTime", "defaultAlertsWithoutTime"].into_iter().filter_map(move |k| c[k].as_object()))
        .flat_map(|m| m.values()).filter_map(|a| a["trigger"]["offset"].as_str().and_then(offset_ms)).map(|x| x.abs()).max().unwrap_or(0);
    FETCH_AHEAD_MS.max(longest + 86_400_000)
}
/// How often the events are read again (the far scan has its own schedule, see `FarState`).
pub const REFETCH_SECS: u64 = 300;

fn fmt_utc(ms: i64) -> String {
    chrono::Utc.timestamp_millis_opt(ms).single().map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default()
}

/// The query for the events that can fire soon or came due since the last check: those
/// overlapping [from, now + ahead].
pub fn window_filter(from_ms: i64, now_ms: i64, ahead_ms: i64) -> Value {
    json!({"filter": {"after": fmt_utc(from_ms), "before": fmt_utc(now_ms + ahead_ms)}})
}

/// The far scan's query: every event ending after the read-ahead window, however far out
/// (JMAP Calendars lets a filter leave `before` out; the scan retries with a horizon when a
/// server insists on one, see `far_filter_bounded`). There is no server filter on alerts.
pub fn far_filter(now_ms: i64, ahead_ms: i64) -> Value {
    json!({"filter": {"after": fmt_utc(now_ms + ahead_ms)}})
}

/// `far_filter` with an end `years` out, for a server that refuses an open range.
pub fn far_filter_bounded(now_ms: i64, ahead_ms: i64, years: i64) -> Value {
    json!({"filter": {"after": fmt_utc(now_ms + ahead_ms), "before": fmt_utc(now_ms + ahead_ms + years * 366 * 86_400_000)}})
}

/// Whether an event starting beyond the read-ahead window must still be kept for reminders: it
/// has a display alert that is absolute, or that fires `ahead_ms` (less a day of slack) or more
/// before its start, so the alert comes due before the refetch window reaches the event.
/// Events with only short alerts (and the copies of calendar default alerts, which
/// `fetch_ahead` covers) are found by the normal window when their time comes.
pub fn needs_far(e: &Value, ahead_ms: i64) -> bool {
    let far = |a: &Value| {
        if a["action"].as_str().unwrap_or("display") != "display" || a["acknowledged"].is_string() { return false; }
        let t = &a["trigger"];
        if t["@type"] == "AbsoluteTrigger" { return t["when"].is_string(); }
        t["offset"].as_str().and_then(offset_ms).is_some_and(|off| -off >= ahead_ms - 86_400_000)
    };
    e["alerts"].as_object().is_some_and(|alerts| alerts.values().any(far))
        || (!calendar::is_task(e) && e["recurrenceOverrides"].as_object().into_iter().flatten().any(|(_, override_)| {
            override_["excluded"] != true && override_alerts(e, override_, None)
                .and_then(|alerts| alerts.as_object().map(|alerts| alerts.values().any(far))).unwrap_or(false)
        }))
}

/// The window's events with the far ones that are not among them (an event in both is the
/// window's copy).
pub fn merge_events(window: Vec<Value>, far: &[Value]) -> Vec<Value> {
    let have: std::collections::HashSet<String> = window.iter().filter_map(|e| e["id"].as_str().map(String::from)).collect();
    let mut out = window;
    out.extend(far.iter().filter(|e| e["id"].as_str().is_none_or(|i| !have.contains(i))).cloned());
    out
}

/// How soon a far scan is tried again when an account failed (its last result is kept meanwhile).
const FAR_FAIL_RETRY_SECS: u64 = 600;

/// The far scan's schedule and results, kept per account: an account that fails keeps its last
/// far events and is tried again later, it never hides another account's far events, and it never
/// makes the others scan again every tick.
#[derive(Default)]
pub struct FarState {
    by_account: HashMap<String, Vec<Value>>,
    /// when the last scan finished (ms), and when the next one is due even without a change
    scanned_at: Option<i64>,
    next_at: i64,
    /// a calendar changed: scan again as soon as the minimum gap allows
    dirty: bool,
}

impl FarState {
    /// Whether a far scan runs now. `force` is a calendar change (push, save); a change inside
    /// the minimum gap waits (stays dirty) for the next fetch.
    pub fn due(&mut self, now_ms: i64, force: bool) -> bool {
        self.dirty |= force;
        let gap_ok = self.scanned_at.is_none_or(|t| now_ms - t >= FAR_MIN_GAP_SECS as i64 * 1000);
        let due = self.scanned_at.is_none() || now_ms >= self.next_at || (self.dirty && gap_ok);
        if due { self.dirty = false; }
        due
    }

    /// The scan's outcome per account: `Some` replaces that account's far events, `None` (it
    /// failed) keeps its last ones. Accounts not listed any more are dropped. The next scan is the
    /// usual half hour out, or sooner (ten minutes) when an account failed.
    pub fn apply(&mut self, now_ms: i64, results: Vec<(String, Option<Vec<Value>>)>) {
        let mut next: HashMap<String, Vec<Value>> = HashMap::new();
        let mut failed = false;
        for (acc, far) in results {
            match far {
                Some(f) => { next.insert(acc, f); }
                None => { failed = true; if let Some(old) = self.by_account.remove(&acc) { next.insert(acc, old); } }
            }
        }
        self.by_account = next;
        self.scanned_at = Some(now_ms);
        let wait = if failed { FAR_FAIL_RETRY_SECS } else { FAR_REFETCH_SECS };
        self.next_at = now_ms + wait as i64 * 1000;
    }

    /// The scan did not run (nothing could be read): try at the next fetch.
    pub fn failed(&mut self) { self.dirty = true; }

    pub fn events(&self) -> Vec<Value> { self.by_account.values().flatten().cloned().collect() }
}

/// One editable reminder: an amount and unit before the start, and how it fires.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub value: i64,
    /// 0 at time of event, 1 minutes, 2 hours, 3 days, 4 weeks
    pub unit: i32,
    /// 0 display (notification), 1 email
    pub action: i32,
}

/// An editor row and the event alert it was read from (id and row as read): a row left as it
/// was keeps that alert, under its id.
#[derive(Clone, Debug, PartialEq)]
pub struct EdRow { pub row: Row, pub source: Option<(String, Row)> }

pub fn offset_ms(s: &str) -> Option<i64> { recurrence::duration_secs(s).map(|x| x * 1000) }

/// Bulwark offsetToAlertUnit: offsets at or before the start as an amount and unit; offsets
/// after it and compound ones (-P1DT2H) can't be rows.
pub fn offset_to_unit(offset: &str) -> Option<(i64, i32)> {
    let o = offset.trim();
    let zero = o.trim_start_matches('-');
    if ["PT0S", "PT0M", "PT0H", "P0D", "P0W", "PT0D"].contains(&zero) { return Some((0, 0)); }
    let rest = o.strip_prefix('-')?;
    let num = |s: &str| s.parse::<i64>().ok();
    if let Some(w) = rest.strip_prefix('P').and_then(|r| r.strip_suffix('W')).and_then(num) { return Some((w, 4)); }
    if let Some(d) = rest.strip_prefix('P').and_then(|r| r.strip_suffix('D')).and_then(num) { return Some((d, 3)); }
    if let Some(h) = rest.strip_prefix("PT").and_then(|r| r.strip_suffix('H')).and_then(num) { return Some((h, 2)); }
    if let Some(m) = rest.strip_prefix("PT").and_then(|r| r.strip_suffix('M')).and_then(num) {
        if m > 0 && m % 1440 == 0 { return Some((m / 1440, 3)); }
        if m > 0 && m % 60 == 0 { return Some((m / 60, 2)); }
        return Some((m, 1));
    }
    None
}

/// An alert as a row, or None when the rows can't show it (absolute triggers, relative to the
/// end, after the start, or actions other than display/email).
pub fn describe(alert: &Value) -> Option<Row> {
    if alert["trigger"]["@type"].as_str().unwrap_or("OffsetTrigger") != "OffsetTrigger" { return None; }
    if alert["trigger"]["relativeTo"] == "end" { return None; }
    let action = match alert["action"].as_str().unwrap_or("display") { "display" => 0, "email" => 1, _ => return None };
    let (value, unit) = offset_to_unit(alert["trigger"]["offset"].as_str()?)?;
    Some(Row { value, unit, action })
}

pub fn row_offset(r: &Row) -> Option<String> {
    if r.unit == 0 { return Some("PT0S".into()); }
    let v = r.value;
    if v <= 0 { return None; }
    Some(match r.unit { 1 => format!("-PT{v}M"), 2 => format!("-PT{v}H"), 3 => format!("-P{v}D"), _ => format!("-P{v}W") })
}

/// "15 minutes before", "At time of event", "... by email".
pub fn row_label(r: &Row) -> String {
    let plural = |n: i64, w: &str| format!("{n} {w}{} before", if n == 1 { "" } else { "s" });
    let l = match r.unit { 0 => "At time of event".into(), 1 => plural(r.value, "minute"), 2 => plural(r.value, "hour"), 3 => plural(r.value, "day"), _ => plural(r.value, "week") };
    if r.action == 1 { format!("{l} by email") } else { l }
}

/// One line for an alert map (Bulwark AlertSummary / formatEventAlertsLabel).
pub fn alerts_label(alerts: Option<&Value>) -> String {
    let Some(m) = alerts.and_then(|a| a.as_object()).filter(|m| !m.is_empty()) else { return "No reminders".into() };
    let mut labels = vec![];
    let mut other = 0;
    for a in m.values() { match describe(a) { Some(r) => labels.push(row_label(&r)), None => other += 1 } }
    if other > 0 { labels.push(format!("{other} other")); }
    labels.join(", ")
}

/// The calendar's default alerts for a timed or an all-day event (Bulwark getCalendarDefaultAlerts).
pub fn calendar_defaults(cal: Option<&Value>, all_day: bool) -> Option<Value> {
    let a = cal?[if all_day { "defaultAlertsWithoutTime" } else { "defaultAlertsWithTime" }].clone();
    if a.as_object().is_some_and(|m| !m.is_empty()) { Some(a) } else { None }
}

/// The alerts an event fires: the calendar's defaults while it uses them, its own otherwise;
/// Stalwart copies the defaults into the event when it is created, and that copy wins
/// (Bulwark getEffectiveAlerts).
pub fn effective_alerts(e: &Value, cal: Option<&Value>) -> Option<Value> {
    let own = e["alerts"].as_object().filter(|m| !m.is_empty()).map(|_| e["alerts"].clone());
    if e["useDefaultAlerts"] != true { return own; }
    own.or_else(|| calendar_defaults(cal, e["showWithoutTime"] == true))
}

/// The alert map after applying only the reminder-related fields from a recurrence override.
fn override_alerts(event: &Value, override_: &Value, cal: Option<&Value>) -> Option<Value> {
    let mut effective = json!({"alerts": event["alerts"], "useDefaultAlerts": event["useDefaultAlerts"], "showWithoutTime": event["showWithoutTime"]});
    let mut copy = Map::new();
    if let Some(fields) = override_.as_object() {
        for (key, value) in fields {
            if matches!(key.as_str(), "alerts" | "useDefaultAlerts" | "showWithoutTime") || key.starts_with("alerts/") {
                copy.insert(key.clone(), value.clone());
            }
        }
    }
    if (copy.contains_key("showWithoutTime") || copy.get("useDefaultAlerts") == Some(&Value::Bool(true)))
        && !copy.keys().any(|k| k == "alerts" || k.starts_with("alerts/")) {
        if event["useDefaultAlerts"] == true || copy.get("useDefaultAlerts") == Some(&Value::Bool(true)) { effective["alerts"] = Value::Null; }
    }
    calendar::apply_event_patch(&mut effective, &copy);
    effective_alerts(&effective, cal)
}

/// The rows of an alert map, and the alerts the rows can't show (kept as they are on save).
pub fn rows_of(alerts: Option<&Value>) -> (Vec<EdRow>, Map<String, Value>) {
    let mut rows = vec![];
    let mut kept = Map::new();
    if let Some(m) = alerts.and_then(|a| a.as_object()) {
        for (id, a) in m {
            match describe(a) {
                Some(r) => rows.push(EdRow { row: r.clone(), source: Some((id.clone(), r)) }),
                None => { kept.insert(id.clone(), a.clone()); }
            }
        }
    }
    (rows, kept)
}

/// `alerts` under new ids alert1, alert2, ... none of them in `taken` (Bulwark withOwnAlertIds).
pub fn with_own_ids(alerts: Vec<Value>, taken: &[String]) -> Map<String, Value> {
    let mut out = Map::new();
    let mut n = 0;
    for a in alerts {
        let id = loop {
            n += 1;
            let id = format!("alert{n}");
            if !taken.contains(&id) { break id; }
        };
        out.insert(id, a);
    }
    out
}

fn new_alert(offset: &str, action: i32) -> Value {
    json!({"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": offset, "relativeTo": "start"}, "action": if action == 1 { "email" } else { "display" }})
}

/// What a save sends for the reminders the user set themselves (Bulwark buildAlertsPatch):
/// nothing when they are as the event had them; unchanged rows keep their alert and id, new and
/// changed rows become new alerts. An event that used its calendar's defaults leaves them, and
/// its alerts get ids of their own (Stalwart 1.0 drops alerts under default-alert ids).
pub fn build_alerts_patch(event: Option<&Value>, rows: &[EdRow], preserved: &Map<String, Value>, reserved: &[String]) -> Map<String, Value> {
    let original = event.and_then(|e| e["alerts"].as_object()).cloned().unwrap_or_default();
    let mut kept = preserved.clone();
    let mut added = vec![];
    for r in rows {
        let Some(offset) = row_offset(&r.row) else { continue };
        if let Some((id, was)) = &r.source {
            if *was == r.row && original.contains_key(id) { kept.insert(id.clone(), original[id].clone()); continue; }
        }
        added.push(new_alert(&offset, r.row.action));
    }
    let uses_defaults = event.is_some_and(|e| e["useDefaultAlerts"] == true);
    let leaves_defaults = event.is_none() || uses_defaults;
    let kept_all = original.keys().all(|k| kept.contains_key(k));
    let mut patch = Map::new();
    if !leaves_defaults && added.is_empty() && kept_all { return patch; }
    let mut taken: Vec<String> = original.keys().cloned().collect();
    taken.extend(reserved.iter().cloned());
    let alerts = if uses_defaults {
        with_own_ids(kept.values().cloned().chain(added).collect(), &taken)
    } else {
        let mut m = kept.clone();
        m.extend(with_own_ids(added, &taken));
        m
    };
    if leaves_defaults { patch.insert("useDefaultAlerts".into(), json!(false)); }
    if !alerts.is_empty() { patch.insert("alerts".into(), Value::Object(alerts)); } else if event.is_some() { patch.insert("alerts".into(), Value::Null); }
    patch
}

// ---------------- when alerts fire ----------------

/// A reminder that comes due.
#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    pub key: String,
    pub event: String,
    pub alert: String,
    pub fire_ms: i64,
    pub start_ms: Option<i64>,
    pub title: String,
    pub calendar: String,
    pub task: bool,
}

pub fn alert_key(event: &str, alert: &str, fire_ms: i64) -> String { format!("{event}:{alert}:{fire_ms}") }

fn trigger_time(trigger: &Value, start_ms: Option<i64>, end_ms: Option<i64>) -> Option<i64> {
    if trigger["@type"] == "AbsoluteTrigger" {
        return chrono::DateTime::parse_from_rfc3339(trigger["when"].as_str()?).ok().map(|t| t.timestamp_millis());
    }
    let off = offset_ms(trigger["offset"].as_str()?)?;
    let base = if trigger["relativeTo"] == "end" { end_ms } else { start_ms }?;
    Some(base + off)
}

/// The instant of a wall clock of `e` (its zone, or the user's for floating and all-day times).
fn instant(e: &Value, wall: NaiveDateTime) -> i64 {
    let zone = if e["showWithoutTime"] == true { None } else { e["timeZone"].as_str().filter(|z| !z.is_empty()) };
    recurrence::zone_to_utc_ms(wall, zone)
}

/// The wall clock of `e` (its zone, or the user's) at instant `ms`.
fn wall_of(e: &Value, ms: i64) -> NaiveDateTime {
    let zone = if e["showWithoutTime"] == true { None } else { e["timeZone"].as_str().filter(|z| !z.is_empty()) };
    let utc = chrono::Utc.timestamp_millis_opt(ms).single().map(|t| t.naive_utc()).unwrap_or_default();
    recurrence::local_to_zone(Local.from_utc_datetime(&utc).naive_local(), zone)
}

/// The reminders of a repeating task in [from_ms, to_ms): each occurrence's relative alerts
/// (from its start, or its due date; `cal_extra::task_occurrences`); an occurrence done,
/// cancelled or left out has none. An alert at a set time fires once, as for a single task.
#[allow(clippy::too_many_arguments)]
fn task_series_due(e: &Value, alerts: &serde_json::Map<String, Value>, id: &str, title: &str, cal_name: &str, from_ms: i64, to_ms: i64, wf: NaiveDateTime, wt: NaiveDateTime) -> Vec<Due> {
    let mut out = vec![];
    let shown = |a: &Value| a["action"].as_str().unwrap_or("display") == "display" && !a["acknowledged"].is_string();
    let due0 = e["due"].as_str().and_then(parse_local).map(|d| instant(e, d));
    for (aid, a) in alerts.iter().filter(|(_, a)| shown(a) && a["trigger"]["@type"] == "AbsoluteTrigger") {
        if let Some(fire) = trigger_time(&a["trigger"], due0, due0).filter(|f| *f >= from_ms && *f < to_ms) {
            out.push(Due { key: alert_key(id, aid, fire), event: id.to_string(), alert: aid.clone(), fire_ms: fire, start_ms: due0, title: title.to_string(), calendar: cal_name.to_string(), task: true });
        }
    }
    let has_start = e["start"].is_string();
    let longest = alerts.values().filter_map(|a| a["trigger"]["offset"].as_str().and_then(offset_ms)).map(|x| x.abs()).max().unwrap_or(0);
    let margin = chrono::Duration::milliseconds(longest + 2 * 86_400_000);
    // occurrences are found by start, which can lie long before the due date
    let lead = match (e["start"].as_str().and_then(parse_local), e["due"].as_str().and_then(parse_local)) { (Some(s), Some(d)) => (d - s).abs(), _ => chrono::Duration::zero() };
    for o in crate::cal_extra::task_occurrences(e, wf - margin - lead, wt + margin, true) {
        let p = o.patch.as_ref();
        if p.is_some_and(|p| p["excluded"] == true || p["progress"] == "completed" || p["progress"] == "cancelled") { continue; }
        let d = instant(e, o.due);
        let st = has_start.then(|| instant(e, o.start));
        let alerts = p.and_then(|p| p["alerts"].as_object()).unwrap_or(alerts);
        for (aid, a) in alerts {
            if !shown(a) || a["trigger"]["@type"] == "AbsoluteTrigger" { continue; }
            let base = if a["trigger"]["relativeTo"] != "end" && st.is_some() { st } else { Some(d) };
            let Some(fire) = trigger_time(&a["trigger"], base, Some(d)) else { continue };
            if fire >= from_ms && fire < to_ms {
                let eid = format!("{id}|{}", o.rid);
                let t = p.and_then(|p| p["title"].as_str()).unwrap_or(title).to_string();
                out.push(Due { key: alert_key(&eid, aid, fire), event: eid, alert: aid.clone(), fire_ms: fire, start_ms: Some(d), title: t, calendar: cal_name.to_string(), task: true });
            }
        }
    }
    out
}

/// Whether an event repeats (rules or per-occurrence overrides), so its occurrences must be
/// expanded within a window.
fn is_series(e: &Value) -> bool {
    !recurrence::rules(e).is_empty() || e["recurrenceOverrides"].as_object().is_some_and(|o| !o.is_empty())
}

/// Every display alert of `events` (and tasks) that fires in [from_ms, to_ms).
pub fn due_between(events: &[Value], cals: &[Value], from_ms: i64, to_ms: i64, tasks: bool) -> Vec<Due> {
    let mut out = vec![];
    for e in events {
        if e["status"] == "cancelled" { continue; }
        let cal_id = calendar::first_calendar(e);
        let cal = cals.iter().find(|c| c["id"] == cal_id.as_str());
        let cal_name = cal.and_then(|c| c["name"].as_str()).unwrap_or("").to_string();
        let id = e["id"].as_str().unwrap_or("").to_string();
        let title = e["title"].as_str().unwrap_or("").to_string();
        if calendar::is_task(e) {
            if !tasks || e["progress"] == "completed" || e["progress"] == "cancelled" { continue; }
            let Some(alerts) = e["alerts"].as_object() else { continue };
            if is_series(e) {
                out.extend(task_series_due(e, alerts, &id, &title, &cal_name, from_ms, to_ms, wall_of(e, from_ms), wall_of(e, to_ms)));
                continue;
            }
            let due = e["due"].as_str().and_then(parse_local).map(|d| instant(e, d));
            let start = e["start"].as_str().and_then(parse_local).map(|d| instant(e, d));
            for (aid, a) in alerts {
                if a["action"].as_str().unwrap_or("display") != "display" || a["acknowledged"].is_string() { continue; }
                // RFC 8984: relativeTo start is a task's start, end its due; no start: its due
                let base = if a["trigger"]["relativeTo"] != "end" && start.is_some() { start } else { due };
                let Some(fire) = trigger_time(&a["trigger"], base, due) else { continue };
                if fire >= from_ms && fire < to_ms {
                    out.push(Due { key: alert_key(&id, aid, fire), event: id.clone(), alert: aid.clone(), fire_ms: fire, start_ms: due, title: title.clone(), calendar: cal_name.clone(), task: true });
                }
            }
            continue;
        }
        let stored = effective_alerts(e, cal);
        let empty = Map::new();
        let alerts = stored.as_ref().and_then(Value::as_object).unwrap_or(&empty);
        let zone = if e["showWithoutTime"] == true { None } else { e["timeZone"].as_str().filter(|z| !z.is_empty()) };
        let wall = |ms: i64| recurrence::utc_ms_to_wall(ms, zone).unwrap_or_default();
        let series = is_series(e);
        let shown = |a: &Value| a["action"].as_str().unwrap_or("display") == "display" && !a["acknowledged"].is_string();
        let cancelled = |occurrence: &recurrence::Occurrence| occurrence.patch.as_ref()
            .is_some_and(|patch| patch["excluded"] == true || patch["status"] == "cancelled");
        let times = |o: &recurrence::Occurrence| o.utc_span.unwrap_or_else(|| (recurrence::zone_to_utc_ms(o.start, None), recurrence::zone_to_utc_ms(o.end, None)));
        // `o` None: an absolute alert whose event has no occurrence left to name
        let mut push = |o: Option<&recurrence::Occurrence>, aid: &str, fire: i64| {
            let occ_title = o.and_then(|o| o.patch.as_ref()).and_then(|p| p["title"].as_str()).map(String::from).unwrap_or_else(|| title.clone());
            let eid = match o.and_then(|o| o.rid.as_ref()) { Some(r) => format!("{id}|{r}"), None => id.clone() };
            out.push(Due { key: alert_key(&eid, aid, fire), event: eid, alert: aid.to_string(), fire_ms: fire, start_ms: o.map(|o| times(o).0), title: occ_title, calendar: cal_name.clone(), task: false });
        };
        // Relative alerts: the occurrences whose start lies within a margin of the window (an
        // alert can fire weeks before its start). A single event is not limited to the margin, so
        // an alert set however far ahead is found.
        let longest = alerts.values().filter(|a| shown(a)).filter_map(|a| a["trigger"]["offset"].as_str().and_then(offset_ms)).map(|x| x.abs()).max().unwrap_or(0);
        if alerts.values().any(|a| shown(a) && a["trigger"]["@type"] != "AbsoluteTrigger") {
            let (zf, zt) = if series {
                let margin = longest + 2 * 86_400_000;
                (wall(from_ms - margin), wall(to_ms + margin))
            } else { (NaiveDateTime::MIN, NaiveDateTime::MAX) };
            let (occurrences, _) = recurrence::occurrences_for_reminders(e, zf, zt);
            for o in occurrences.into_iter().filter(|o| o.patch.is_none()) {
                let (s, en) = times(&o);
                for (aid, a) in alerts {
                    if !shown(a) || a["trigger"]["@type"] == "AbsoluteTrigger" { continue; }
                    let Some(fire) = trigger_time(&a["trigger"], Some(s), Some(en)) else { continue };
                    if fire >= from_ms && fire < to_ms { push(Some(&o), aid, fire); }
                }
            }
        }
        // Overrides can move events far from the rule or carry longer offsets than the master.
        // Resolve them directly so neither the relative margin nor an expansion cap hides them.
        if let Some(overrides) = e["recurrenceOverrides"].as_object() {
            for (rid, patch) in overrides {
                let Some(o) = recurrence::occurrence_at(e, Some(rid)).filter(|o| !cancelled(o)) else { continue };
                let Some(effective) = override_alerts(e, patch, cal) else { continue };
                let (s, en) = times(&o);
                for (aid, alert) in effective.as_object().into_iter().flatten() {
                    if !shown(alert) || alert["trigger"]["@type"] == "AbsoluteTrigger" && alerts.get(aid) == Some(alert) { continue; }
                    let Some(fire) = trigger_time(&alert["trigger"], Some(s), Some(en)) else { continue };
                    if fire >= from_ms && fire < to_ms { push(Some(&o), aid, fire); }
                }
            }
        }
        // Absolute alerts fire once, at their instant: for the first occurrence that has not ended
        // by then (the event itself when it does not repeat), however far its start is.
        for (aid, a) in alerts {
            if !shown(a) || a["trigger"]["@type"] != "AbsoluteTrigger" { continue; }
            let Some(fire) = trigger_time(&a["trigger"], None, None) else { continue };
            if fire < from_ms || fire >= to_ms { continue; }
            let (zf, zt) = if series { (wall(fire - 2 * 86_400_000), wall(fire + 400 * 86_400_000)) } else { (NaiveDateTime::MIN, NaiveDateTime::MAX) };
            let (occ, limited) = recurrence::occurrences_for_reminders(e, zf, zt);
            let next = occ.iter().find(|o| times(o).1 > fire);
            if limited && next.is_none() { continue; }
            if next.is_some_and(cancelled) { continue; }
            if let Some(patch) = next.and_then(|o| o.patch.as_ref()) {
                if override_alerts(e, patch, cal).as_ref().and_then(|v| v.get(aid)) != Some(a) { continue; }
            }
            push(next, aid, fire);
        }
    }
    out.sort_by_key(|d| d.fire_ms);
    out
}

/// "Now", "In 10 minutes", "Due" (Bulwark alert_now / alert_in_minutes / task_due).
pub fn when_label(d: &Due, now_ms: i64) -> String {
    if d.task { return "Task due".into(); }
    let Some(s) = d.start_ms else { return "Now".into() };
    let mins = ((s - now_ms) as f64 / 60000.0).round() as i64;
    if mins <= 0 { "Now".into() } else if mins == 1 { "In 1 minute".into() } else if mins < 120 { format!("In {mins} minutes") } else {
        Local.timestamp_millis_opt(s).single().map(|t| format!("At {}", calendar::fmt_time(t.naive_local(), calendar::h12()))).unwrap_or_default()
    }
}

// ---------------- what was shown / acknowledged (kept in calendar.json) ----------------

/// File name of the state in the config folder.
pub const STATE_FILE: &str = "calendar.json";
/// The copy of the last state written whole; read when `calendar.json` is torn (webcal
/// subscriptions and reminder state survive a bad file). Removed with it at sign-out.
pub const STATE_BACKUP: &str = "calendar.json.bak";

fn state_path() -> std::path::PathBuf {
    #[cfg(test)]
    if let Some(p) = TEST_STATE.with(|t| t.borrow().clone()) { return p; }
    crate::account_data_dir().join(STATE_FILE)
}

#[cfg(test)]
thread_local! {
    /// A test's own state file (the process's throwaway one is shared by every test).
    static TEST_STATE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Every read-modify-write of calendar.json takes this lock: the reminder runners (one per
/// signed-in login) and the webcal refreshes write it from several threads.
static STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn state_lock() -> std::sync::MutexGuard<'static, ()> { STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner()) }

/// The lock for a writer of calendar.json outside this module (the sign-out's wipe).
pub fn state_guard() -> std::sync::MutexGuard<'static, ()> { state_lock() }

/// The state as the file has it (the lock held). No file is an empty state; a file that is there
/// but not readable JSON is moved aside (calendar.json.bad) and the backup of the last good write
/// (calendar.json.bak) is read instead, an empty state only when that is missing or bad too;
/// a file that cannot be read now (locked, no access) is an error, and nothing is written.
fn read_state() -> Result<Value, String> {
    let path = state_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(format!("The calendar state ({}) could not be read: {e}", path.display())),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(v) if v.is_object() => Ok(v),
        _ => {
            let _ = std::fs::rename(&path, path.with_extension("json.bad"));
            let backup = std::fs::read_to_string(backup_path()).ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(|v| v.is_object());
            // the file is made whole again now: the next read must not find nothing and start empty
            if let Some(b) = &backup {
                if let Err(e) = crate::settings::write_text(&path, &b.to_string()) { eprintln!("The calendar state could not be restored from its backup: {e}"); }
            }
            Ok(backup.unwrap_or_else(|| json!({})))
        }
    }
}

fn backup_path() -> std::path::PathBuf { state_path().with_extension("json.bak") }

/// Writes the whole state at once (the lock held). The backup comes first, whole (a synced
/// temporary file renamed over the old one), then the file the same way, so a reader never sees
/// half of either. A rename the system keeps refusing (a virus scanner or the indexer holding
/// calendar.json) falls back to writing the file directly: a crash in that write leaves a torn
/// file, and [`read_state`] then reads the backup, which already holds this very state.
fn write_state(v: &Value) -> Result<(), String> {
    let path = state_path();
    let text = v.to_string();
    if let Err(e) = crate::settings::write_text(&backup_path(), &text) { eprintln!("The calendar state backup could not be written: {e}"); }
    if crate::settings::write_text(&path, &text).is_ok() { return Ok(()); }
    std::fs::write(&path, &text).map_err(|e| format!("The calendar state ({}) could not be written: {e}", path.display()))
}

/// What a write from before a sign-out answers: the account's files are gone, nothing is kept.
pub const SIGNED_OUT: &str = "Signed out meanwhile: nothing was kept.";

/// The sign-out generation now ([`stop`] bumps it). A job that started at one writes the state
/// only while it is still that one ([`update_state_while`]).
pub fn run_gen() -> u64 { RUN_GEN.load(std::sync::atomic::Ordering::SeqCst) }

fn update_inner<R>(gen: Option<u64>, f: impl FnOnce(&mut Value) -> R) -> Result<R, String> {
    let _g = state_lock();
    if gen.is_some_and(|g| g != run_gen()) { return Err(SIGNED_OUT.into()); }
    let mut v = read_state().inspect_err(|e| eprintln!("{e}"))?;
    let r = f(&mut v);
    write_state(&v).inspect_err(|e| eprintln!("{e}"))?;
    Ok(r)
}

/// Change the state: read, `f`, written back, under the one lock. Err (and nothing written) when
/// the file could not be read or written.
pub fn update_state<R>(f: impl FnOnce(&mut Value) -> R) -> Result<R, String> { update_inner(None, f) }

/// [`update_state`] for a job that started at sign-out generation `gen`: after a sign-out it
/// writes nothing (the wipe removed the file; this would bring the account's state back).
pub fn update_state_while<R>(gen: u64, f: impl FnOnce(&mut Value) -> R) -> Result<R, String> { update_inner(Some(gen), f) }

/// The state for reading (an unreadable file reads as empty; nothing is written from it).
pub fn load_state() -> Value {
    let _g = state_lock();
    read_state().unwrap_or_else(|e| { eprintln!("{e}"); json!({}) })
}

/// Mark reminders as dealt with (shown, dismissed or listed as missed); entries older than the
/// missed window are dropped.
pub fn acknowledge(owner: &str, keys: &[(String, i64)], now_ms: i64) { acknowledge_at(None, owner, keys, now_ms); }

fn acknowledge_in(gen: u64, owner: &str, keys: &[(String, i64)], now_ms: i64) { acknowledge_at(Some(gen), owner, keys, now_ms); }

/// `gen`: a runner's sign-out generation (nothing written after a sign-out), None: always.
fn acknowledge_at(gen: Option<u64>, owner: &str, keys: &[(String, i64)], now_ms: i64) {
    let _ = update_inner(gen, |st| {
        let mut acked = st["acked"][owner].as_object().cloned().unwrap_or_default();
        for (k, fire) in keys { acked.insert(k.clone(), json!(fire)); }
        acked.retain(|_, v| v.as_i64().is_some_and(|f| f > now_ms - MISSED_WINDOW_MS - 86_400_000));
        st["acked"][owner] = Value::Object(acked);
    });
}

pub fn acked(owner: &str) -> std::collections::HashSet<String> {
    load_state()["acked"][owner].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

pub fn set_last_check(owner: &str, ms: i64) { let _ = update_state(|st| st["lastCheck"][owner] = json!(ms)); }

fn set_last_check_in(gen: u64, owner: &str, ms: i64) {
    let _ = update_state_while(gen, |st| st["lastCheck"][owner] = json!(ms));
}

pub fn last_check(owner: &str) -> Option<i64> { load_state()["lastCheck"][owner].as_i64() }

/// The reminders the missed dialog lists: due after the last check (at most a week back) and
/// before the stale threshold, not dealt with yet.
pub fn missed(due: &[Due], acked: &std::collections::HashSet<String>, last: Option<i64>, now_ms: i64) -> Vec<Due> {
    let Some(last) = last else { return vec![] };
    let from = last.max(now_ms - MISSED_WINDOW_MS);
    due.iter().filter(|d| d.fire_ms >= from && d.fire_ms <= now_ms - STALE_MS && !acked.contains(&d.key)).cloned().collect()
}

// ---------------- reading and checking ----------------

// The events are read with all their properties: the local Stalwart (v1.2.1 fork) leaves
// recurrenceRules out of a get that names its properties, and a repeating event would never ring.

/// Where a fetch for `owner` starts reading: the last check (at most a week back), or the stale
/// threshold on a first run, less a day.
pub fn fetch_from(owner: &str, now: i64) -> i64 {
    last_check(owner).map(|l| l.max(now - MISSED_WINDOW_MS)).unwrap_or(now - STALE_MS) - 86_400_000
}

/// What a fetch read: the calendars, the window's events and, when the far scan ran, its result
/// per account (`None`: that account failed, see [`FarState::apply`]).
pub type Fetched = (Vec<Value>, Vec<Value>, Option<Vec<(String, Option<Vec<Value>>)>>);

/// Read the events whose reminders can come due soon (or came due since `from`) in every account
/// with calendars, and with `far_due` the far ones whose own alert reaches back before the window
/// (the far scan). A shared account that fails does not hide the user's own reminders; only a
/// failure of the primary account is an error. Blocking: call off the UI thread.
pub fn fetch_events(c: &Client, from: i64, now: i64, far_due: bool) -> Result<Fetched, String> {
    let primary = c.account_for(CAL);
    let (mut all_cals, mut all_events) = (vec![], vec![]);
    let mut far_results: Vec<(String, Option<Vec<Value>>)> = vec![];
    // every account with calendars: the user's own and the ones shared with them
    for (acc, _, is_primary) in calendar::calendar_accounts(c) {
        let one: Result<(), String> = (|| {
            let r = c.call(json!([["Calendar/get", {"accountId": acc, "ids": null, "properties": ["id", "name", "color", "defaultAlertsWithTime", "defaultAlertsWithoutTime"]}, "c"]]))?;
            let mut cals = r[0][1]["list"].as_array().cloned().unwrap_or_default();
            let ahead = fetch_ahead(&cals);
            let ids = c.query_all("CalendarEvent/query", &acc, window_filter(from, now, ahead))?;
            let mut events = c.get_all("CalendarEvent/get", &acc, &ids, None)?;
            for k in cals.iter_mut() { let id = calendar::ns(&primary, &acc, k["id"].as_str().unwrap_or("")); k["id"] = json!(id); }
            for e in events.iter_mut() { calendar::namespace_event(e, &primary, &acc); }
            all_cals.extend(cals); all_events.extend(events);
            if far_due {
                // a failed far scan keeps this account's last one, it never hides the window's reminders
                let far: Result<Vec<Value>, String> = (|| {
                    let ids = c.query_all("CalendarEvent/query", &acc, far_filter(now, ahead))
                        .or_else(|_| c.query_all("CalendarEvent/query", &acc, far_filter_bounded(now, ahead, 10)))?;
                    c.get_all("CalendarEvent/get", &acc, &ids, None)
                })();
                far_results.push((acc.clone(), far.ok().map(|mut far| {
                    far.retain(|e| needs_far(e, ahead));
                    for e in far.iter_mut() { calendar::namespace_event(e, &primary, &acc); }
                    far
                })));
            }
            Ok(())
        })();
        // a shared account that fails must not hide the user's own reminders
        if one.is_err() {
            // the account could not be read at all: its far events are kept as they were
            if far_due && !far_results.iter().any(|(a, _)| *a == acc) { far_results.push((acc.clone(), None)); }
            if is_primary { one?; }
        }
    }
    Ok((all_cals, all_events, far_due.then_some(far_results)))
}

/// What one check finds: reminders missed while the app was closed (only on the first check of
/// a run), the ones to show now, and when the next one fires within the hour.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckPlan { pub missed: Vec<Due>, pub fresh: Vec<Due>, pub next_fire: Option<i64> }

/// Plan a check of `events` at `now`: `acked` and `shown` (keys on screen) are not shown again,
/// `last` is the previous check, `first` lists what was missed since it.
#[allow(clippy::too_many_arguments)]
pub fn plan_check(events: &[Value], cals: &[Value], acked: &std::collections::HashSet<String>, shown: impl Fn(&str) -> bool,
    last: Option<i64>, first: bool, now: i64, tasks: bool) -> CheckPlan {
    let window_from = if first { last.map(|l| l.max(now - MISSED_WINDOW_MS)).unwrap_or(now - STALE_MS) } else { now - STALE_MS };
    let due = due_between(events, cals, window_from.min(now - STALE_MS), now + 1, tasks);
    let missed = if first { missed(&due, acked, last, now) } else { vec![] };
    let fresh = due.iter().filter(|d| d.fire_ms > now - STALE_MS && d.fire_ms <= now && !acked.contains(&d.key) && !shown(d.key.as_str())).cloned().collect();
    let next_fire = due_between(events, cals, now + 1, now + 3_600_000, tasks).first().map(|d| d.fire_ms);
    CheckPlan { missed, fresh, next_fire }
}

/// A missed reminder's line in the dialog: title and "Mon Nov 16, 9:45 · Work".
pub fn missed_row(d: &Due) -> (String, String) {
    let title = if d.title.is_empty() { "(no title)".to_string() } else { d.title.clone() };
    let when = format!("{}{}", Local.timestamp_millis_opt(d.start_ms.unwrap_or(d.fire_ms)).single()
        .map(|t| crate::cal_fmt::DateFmt::current().stamp(t.naive_local(), false, true)).unwrap_or_default(),
        if d.calendar.is_empty() { String::new() } else { format!(" · {}", d.calendar) });
    (title, when)
}

// ---------------- the runner ----------------

/// A reminder two signed-in logins both see (a calendar shared between them) rings once: the
/// runner (`owner`) that rang it first keeps it, its own snoozes come back, the other's copy is
/// left out. `rang`: ring key -> (owner, fire time), forgotten two days after.
pub fn ring_once(rang: &mut HashMap<String, (String, i64)>, owner: &str, items: Vec<(String, Due)>, now_ms: i64) -> Vec<Due> {
    rang.retain(|_, (_, fire)| *fire > now_ms - 2 * 86_400_000);
    items.into_iter().filter_map(|(k, d)| match rang.get(&k) {
        Some((o, _)) if o != owner => None,
        _ => { rang.insert(k, (owner.to_string(), d.fire_ms)); Some(d) }
    }).collect()
}

/// Bumped by [`stop`] (sign-out): a runner of an older generation does nothing more, so it never
/// writes its state again after the account's files were wiped.
static RUN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Stop every reminder runner (sign-out, before the wipe).
pub fn stop() { RUN_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }

/// What a fetch reads, decided when it starts ([`Runner::fetch_job`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchJob { pub from: i64, pub now: i64, pub far_due: bool, gen: u64 }

/// What one [`Runner::tick`] asks the UI to do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tick {
    /// Missed while the app was closed: the dialog lists these (once per run).
    pub missed: Vec<Due>,
    /// Show now (on screen and as a notification, `ui::desk`); snoozed ones come back here too.
    pub show: Vec<Due>,
    /// When to tick again (ms from now): at the next reminder, at most a minute away.
    pub wake_ms: i64,
}

/// One login's reminder runner, owned by the UI (Bulwark useCalendarAlerts): fetch with
/// [`fetch_job`](Runner::fetch_job) / [`fetch_events`] / [`fetched`](Runner::fetched) every
/// [`REFETCH_SECS`] and after a calendar change (`force_far`), and [`tick`](Runner::tick) when
/// [`Tick::wake_ms`] says. A tick records what it showed or listed (acknowledged) and the last
/// check in the profile's calendar state, so a restart neither repeats nor loses one.
#[derive(Default)]
pub struct Runner {
    pub owner: String,
    /// The login's server and its own calendar account: what a reminder of a shared calendar is
    /// known by whichever login reads it ([`Runner::ring_key`]).
    base: String,
    primary: String,
    gen: u64,
    events: Vec<Value>,
    cals: Vec<Value>,
    fetched: bool,
    /// on screen now: key -> the reminder (snooze brings it back)
    shown: HashMap<String, Due>,
    /// snoozed: key -> show again at (ms)
    snoozed: HashMap<String, i64>,
    checked_missed: bool,
    far: FarState,
}

impl Runner {
    /// A runner for this login; None when it has no calendars.
    pub fn start(c: &Client) -> Option<Runner> {
        c.has(CAL).then(|| Runner { owner: c.login_key().to_owned(), base: c.base.trim_end_matches('/').to_lowercase(), primary: c.account_for(CAL),
            gen: RUN_GEN.load(std::sync::atomic::Ordering::SeqCst), ..Default::default() })
    }

    /// Stopped by a sign-out since it started.
    pub fn stopped(&self) -> bool { self.gen != RUN_GEN.load(std::sync::atomic::Ordering::SeqCst) }

    /// The next fetch: from where, and whether the far scan runs (`force_far`: a calendar changed).
    pub fn fetch_job(&mut self, now: i64, force_far: bool) -> FetchJob {
        FetchJob { from: fetch_from(&self.owner, now), now, far_due: self.far.due(now, force_far), gen: self.gen }
    }

    /// A fetch ended (UI thread). False when nothing changed (it failed, or the runner stopped).
    pub fn fetched(&mut self, job: FetchJob, res: Result<Fetched, String>, now: i64) -> bool {
        if self.stopped() || job.gen != self.gen { return false; }
        let Ok((cals, events, far)) = res else {
            // nothing was read: scan again at the next fetch
            if job.far_due { self.far.failed(); }
            return false;
        };
        if let Some(f) = far { self.far.apply(now, f); }
        self.events = merge_events(events, &self.far.events());
        self.cals = cals;
        self.fetched = true;
        true
    }

    /// Check at `now`: what is due is shown, what was missed is listed (the first check of a
    /// run), and both are acknowledged; the last check is recorded. `enabled`:
    /// calendarNotificationsEnabled; `tasks`: enableCalendarTasks.
    pub fn tick(&mut self, now: i64, enabled: bool, tasks: bool) -> Tick {
        if self.stopped() || self.owner.is_empty() || !self.fetched { return Tick { wake_ms: 60_000, ..Default::default() }; }
        let mut out = Tick::default();
        if enabled {
            let acked = acked(&self.owner);
            let shown = &self.shown;
            let plan = plan_check(&self.events, &self.cals, &acked, |k| shown.contains_key(k), last_check(&self.owner), !self.checked_missed, now, tasks);
            if !plan.missed.is_empty() {
                acknowledge_in(self.gen, &self.owner, &plan.missed.iter().map(|d| (d.key.clone(), d.fire_ms)).collect::<Vec<_>>(), now);
                out.missed = plan.missed;
            }
            // snoozed ones whose time has come back
            let allowed = |key: &str| self.shown.get(key).is_some_and(|d| tasks || !d.task);
            let (back, snooze_next) = {
                let mut eligible = self.snoozed.iter().filter(|(k, _)| allowed(k));
                let mut due = Vec::new();
                let mut next = None;
                for (key, &at) in &mut eligible {
                    if at <= now { due.push(key.clone()); }
                    else { next = Some(next.map_or(at, |t: i64| t.min(at))); }
                }
                (due, next)
            };
            for k in back {
                self.snoozed.remove(&k);
                if let Some(d) = self.shown.get(&k) { out.show.push(d.clone()); }
            }
            if !plan.fresh.is_empty() {
                acknowledge_in(self.gen, &self.owner, &plan.fresh.iter().map(|d| (d.key.clone(), d.fire_ms)).collect::<Vec<_>>(), now);
                for d in plan.fresh { self.shown.insert(d.key.clone(), d.clone()); out.show.push(d); }
            }
            out.wake_ms = [plan.next_fire, snooze_next].into_iter().flatten().min().map(|t| (t - now).clamp(500, 60_000)).unwrap_or(60_000);
        } else {
            out.wake_ms = 60_000;
        }
        self.checked_missed = true;
        set_last_check_in(self.gen, &self.owner, now);
        out
    }

    /// What a reminder is whichever signed-in login reads it: the server, the account the event
    /// is in (a shared one's own, not this login's name for it), the event, the alert, the time.
    pub fn ring_key(&self, d: &Due) -> String {
        let (acc, raw) = calendar::split_ns(&d.event);
        format!("{}|{}|{raw}|{}|{}", self.base, acc.unwrap_or_else(|| self.primary.clone()), d.alert, d.fire_ms)
    }

    /// "Snooze N minutes" on a reminder on screen.
    pub fn snooze(&mut self, key: &str, mins: i64, now: i64) { self.snoozed.insert(key.to_string(), now + mins * 60_000); }

    /// "Dismiss" or "Open": the reminder leaves the screen; returns it (Open goes to its day).
    pub fn dismiss(&mut self, key: &str) -> Option<Due> { self.snoozed.remove(key); self.shown.remove(key) }

    /// The calendar an event of the last fetch is in (for the reminder's colour).
    pub fn calendar_of(&self, d: &Due) -> Option<String> {
        self.events.iter().find(|e| e["id"] == calendar::base_id(&d.event)).map(calendar::first_calendar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test's own calendar.json, for as long as the guard lives.
    pub(crate) struct OwnState(std::path::PathBuf);
    impl OwnState {
        pub(crate) fn new(name: &str) -> OwnState {
            let dir = crate::account_data_dir().join("state-tests");
            let _ = std::fs::create_dir_all(&dir);
            let p = dir.join(format!("{name}-{}.json", std::process::id()));
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(p.with_extension("json.bad"));
            let _ = std::fs::remove_file(p.with_extension("json.bak"));
            TEST_STATE.with(|t| *t.borrow_mut() = Some(p.clone()));
            OwnState(p)
        }
    }
    impl Drop for OwnState { fn drop(&mut self) { TEST_STATE.with(|t| *t.borrow_mut() = None); } }

    #[test]
    fn a_shared_calendars_reminder_rings_once_for_two_logins() {
        let due = |event: &str| Due { key: format!("{event}:a1:100"), event: event.into(), alert: "a1".into(), fire_ms: 100, start_ms: None, title: "Standup".into(), calendar: String::new(), task: false };
        let bob = Runner { owner: "s|bob".into(), base: "https://s".into(), primary: "B".into(), ..Default::default() };
        let alice = Runner { owner: "s|alice".into(), base: "https://s".into(), primary: "A".into(), ..Default::default() };
        // bob reads his own event by its id, alice reads it in bob's account shared with her
        let (b, a) = (due("e1"), due(&calendar::ns("A", "B", "e1")));
        assert_eq!(bob.ring_key(&b), alice.ring_key(&a));
        let mut rang = HashMap::new();
        assert_eq!(ring_once(&mut rang, &bob.owner, vec![(bob.ring_key(&b), b.clone())], 100).len(), 1);
        assert!(ring_once(&mut rang, &alice.owner, vec![(alice.ring_key(&a), a.clone())], 100).is_empty(), "alice's copy stays quiet");
        assert_eq!(ring_once(&mut rang, &bob.owner, vec![(bob.ring_key(&b), b.clone())], 200).len(), 1, "bob's snooze comes back");
        // alice's own event of the same id in her own account is another reminder
        let own = due("e1");
        assert_eq!(ring_once(&mut rang, &alice.owner, vec![(alice.ring_key(&own), own)], 100).len(), 1);
        // forgotten two days later
        assert_eq!(ring_once(&mut rang, &alice.owner, vec![(alice.ring_key(&a), a)], 100 + 2 * 86_400_000 + 1).len(), 1);
    }

    #[test]
    fn the_state_is_written_whole_and_nothing_is_lost_between_threads() {
        let own = OwnState::new("threads");
        let path = own.0.clone();
        // eight writers at once, each its own keys: every one is there at the end
        let hs: Vec<_> = (0..8).map(|t| { let path = path.clone(); std::thread::spawn(move || {
            TEST_STATE.with(|s| *s.borrow_mut() = Some(path));
            for i in 0..20 { acknowledge("o", &[(format!("k{t}-{i}"), 4_000_000_000_000)], 4_000_000_000_000); set_last_check(&format!("o{t}"), i); }
        }) }).collect();
        for h in hs { h.join().unwrap(); }
        assert_eq!(acked("o").len(), 160);
        assert!((0..8).all(|t| last_check(&format!("o{t}")) == Some(19)));
        assert!(!path.with_extension("json.tmp").exists(), "no temporary file left");
    }

    #[test]
    fn a_torn_state_file_comes_back_from_the_backup() {
        let own = OwnState::new("torn");
        update_state(|st| st["subscriptions"] = json!([{"owner": "o", "url": "webcal://x"}])).unwrap();
        update_state(|st| st["lastCheck"]["o"] = json!(7)).unwrap();
        assert!(own.0.with_extension("json.bak").exists());
        std::fs::write(&own.0, "{\"subscriptions\": [{\"own").unwrap();
        update_state(|st| st["lastCheck"]["o"] = json!(8)).unwrap();
        assert_eq!(last_check("o"), Some(8));
        assert_eq!(load_state()["subscriptions"][0]["url"], "webcal://x", "the subscriptions survived");
        assert!(own.0.with_extension("json.bad").exists(), "the torn file is kept aside");
        // a read first (the runtime reads before it writes) restores the file, and a later update keeps it
        std::fs::write(&own.0, "{torn").unwrap();
        assert_eq!(load_state()["lastCheck"]["o"], 8);
        assert_eq!(last_check("o"), Some(8));
        assert!(own.0.exists(), "calendar.json is back");
        update_state(|st| st["lastCheck"]["o"] = json!(9)).unwrap();
        assert_eq!(load_state()["subscriptions"][0]["url"], "webcal://x");
        let _ = std::fs::remove_file(own.0.with_extension("json.bak"));
    }

    #[test]
    fn a_state_file_that_cannot_be_read_is_not_written_over() {
        let own = OwnState::new("unreadable");
        // a path that is there and cannot be read as a file (a folder stands in for a locked file)
        std::fs::create_dir_all(&own.0).unwrap();
        std::fs::write(own.0.join("keep"), "x").unwrap();
        assert!(update_state(|st| st["lastCheck"]["o"] = json!(1)).is_err(), "the error is returned");
        assert!(own.0.join("keep").exists(), "nothing written over it");
        assert_eq!(load_state(), json!({}), "a reader sees an empty state");
        std::fs::remove_dir_all(&own.0).unwrap();
        // no file at all is an empty state, written
        assert!(update_state(|st| st["lastCheck"]["o"] = json!(2)).is_ok());
        assert_eq!(last_check("o"), Some(2));
    }

    #[cfg(windows)]
    #[test]
    fn a_state_file_held_against_renaming_is_written_directly() {
        use std::os::windows::fs::OpenOptionsExt;
        let own = OwnState::new("held");
        set_last_check("o", 1);
        // open the way a scanner does: others may read and write, not rename or delete
        let held = std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(&own.0).unwrap();
        let t0 = std::time::Instant::now();
        set_last_check("o", 2);
        // the retries sleep (READ_TRIES - 1) * READ_PAUSE in all (checked below); the rest of the time is
        // the disk (each write syncs its file), which a slow CI runner can stretch to seconds, so the
        // wall-clock limit only has to tell "a few tries" from "never gives up"
        assert!(crate::settings::READ_PAUSE * (crate::settings::READ_TRIES - 1) <= std::time::Duration::from_millis(500), "a short retry budget");
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "tried a few times, briefly");
        drop(held);
        assert_eq!(last_check("o"), Some(2), "the update is not lost");
        assert!(!own.0.with_extension("json.tmp").exists());
    }

    #[test]
    fn a_job_from_before_a_sign_out_writes_nothing() {
        let _own = OwnState::new("gen");
        set_last_check("o", 7);
        let old = run_gen().wrapping_sub(1);
        assert_eq!(update_state_while(old, |st| st["lastCheck"]["o"] = json!(8)), Err(SIGNED_OUT.to_string()));
        assert_eq!(last_check("o"), Some(7));
        // (another test may sign out meanwhile: a fresh generation is taken again then)
        assert!((0..5).any(|_| update_state_while(run_gen(), |st| st["lastCheck"]["o"] = json!(9)).is_ok()));
        assert_eq!(last_check("o"), Some(9));
    }

    #[test]
    fn a_damaged_state_file_is_moved_aside_not_written_over() {
        let own = OwnState::new("damaged");
        std::fs::write(&own.0, "{\"acked\": {\"o\": {\"k\": 1").unwrap();
        assert_eq!(load_state(), json!({}));
        let bad = own.0.with_extension("json.bad");
        assert!(std::fs::read_to_string(&bad).unwrap().starts_with("{\"acked\""), "kept for whoever looks");
        set_last_check("o", 5);
        assert_eq!(last_check("o"), Some(5));
    }

    #[test]
    fn fetch_ahead_covers_long_default_alerts() {
        assert_eq!(fetch_ahead(&[]), 8 * 86_400_000);
        let cals = [json!({"defaultAlertsWithoutTime": {"a": {"trigger": {"offset": "-P14D"}}}})];
        assert_eq!(fetch_ahead(&cals), 15 * 86_400_000);
        // a 2-days-before alert on an event 3 days out is inside the window
        assert!(fetch_ahead(&[]) > 3 * 86_400_000);
    }

    fn ms(s: &str) -> i64 { recurrence::zone_to_utc_ms(parse_local(s).unwrap(), Some("UTC")) }

    #[test]
    fn offsets_and_rows() {
        assert_eq!(offset_ms("-PT15M"), Some(-900_000));
        assert_eq!(offset_to_unit("-PT15M"), Some((15, 1)));
        assert_eq!(offset_to_unit("-PT120M"), Some((2, 2)));
        assert_eq!(offset_to_unit("-PT1440M"), Some((1, 3)));
        assert_eq!(offset_to_unit("-P1W"), Some((1, 4)));
        assert_eq!(offset_to_unit("PT0S"), Some((0, 0)));
        assert_eq!(offset_to_unit("PT15M"), None);
        assert_eq!(offset_to_unit("-P1DT2H"), None);
        assert_eq!(row_offset(&Row { value: 2, unit: 2, action: 0 }).as_deref(), Some("-PT2H"));
        assert_eq!(row_offset(&Row { value: 0, unit: 1, action: 0 }), None);
        assert_eq!(row_label(&Row { value: 1, unit: 3, action: 1 }), "1 day before by email");
        let a = json!({"trigger": {"@type": "OffsetTrigger", "offset": "-PT10M"}, "action": "display"});
        assert_eq!(describe(&a), Some(Row { value: 10, unit: 1, action: 0 }));
        assert_eq!(describe(&json!({"trigger": {"@type": "AbsoluteTrigger", "when": "2026-01-01T00:00:00Z"}})), None);
        assert_eq!(alerts_label(Some(&json!({"a": a}))), "10 minutes before");
    }

    #[test]
    fn effective_alerts_prefer_the_event_copy() {
        let cal = json!({"defaultAlertsWithTime": {"d1": {"trigger": {"offset": "-PT30M"}}}, "defaultAlertsWithoutTime": {}});
        let e = json!({"useDefaultAlerts": true});
        assert_eq!(effective_alerts(&e, Some(&cal)).unwrap()["d1"]["trigger"]["offset"], "-PT30M");
        let e = json!({"useDefaultAlerts": true, "alerts": {"x": {"trigger": {"offset": "-PT5M"}}}});
        assert!(effective_alerts(&e, Some(&cal)).unwrap().get("x").is_some());
        let e = json!({"useDefaultAlerts": false});
        assert!(effective_alerts(&e, Some(&cal)).is_none());
        assert!(effective_alerts(&json!({"useDefaultAlerts": true, "showWithoutTime": true}), Some(&cal)).is_none());
    }

    #[test]
    fn alerts_patch_keeps_unchanged_and_leaves_defaults() {
        let ev = json!({"alerts": {"a1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT10M"}, "action": "display"}}});
        let (rows, kept) = rows_of(Some(&ev["alerts"]));
        // unchanged: nothing to send
        assert!(build_alerts_patch(Some(&ev), &rows, &kept, &[]).is_empty());
        // one more row: the old alert keeps its id, the new one gets its own
        let mut more = rows.clone();
        more.push(EdRow { row: Row { value: 1, unit: 3, action: 1 }, source: None });
        let p = build_alerts_patch(Some(&ev), &more, &kept, &[]);
        let a = p["alerts"].as_object().unwrap();
        assert!(a.contains_key("a1") && a.contains_key("alert1"));
        assert_eq!(a["alert1"]["trigger"]["offset"], "-P1D");
        assert_eq!(a["alert1"]["action"], "email");
        // all rows removed: alerts cleared
        assert_eq!(build_alerts_patch(Some(&ev), &[], &Map::new(), &[])["alerts"], Value::Null);
        // a new event says it leaves the defaults, and sends no empty map
        let p = build_alerts_patch(None, &[], &Map::new(), &[]);
        assert_eq!(p["useDefaultAlerts"], false);
        assert!(p.get("alerts").is_none());
        // an event on defaults gets ids away from the default ids
        let ev = json!({"useDefaultAlerts": true, "alerts": {"alert1": {"trigger": {"offset": "-PT10M"}}}});
        let rows = vec![EdRow { row: Row { value: 5, unit: 1, action: 0 }, source: None }];
        let p = build_alerts_patch(Some(&ev), &rows, &Map::new(), &["alert2".to_string()]);
        assert!(p["alerts"].as_object().unwrap().contains_key("alert3"));
        assert_eq!(p["useDefaultAlerts"], false);
    }

    #[test]
    fn an_hourly_series_keeps_its_known_absolute_alert_before_the_next_occurrence() {
        let mut e = ev_with(json!({"absolute":abs("2026-12-14T09:55:00Z")}));
        e["duration"] = json!("PT5M");
        e["recurrenceRule"] = json!({"frequency":"hourly"});
        let fire = ms("2026-12-14T09:55:00");
        let next = "2026-12-14T10:00:00";
        let due = due_between(&[e.clone()], &[], fire, fire + 1, true);
        assert_eq!(due.len(), 1);
        assert!(due[0].event.ends_with(next));
        e["recurrenceOverrides"] = json!({(next):{"excluded":true}});
        assert!(due_between(&[e], &[], fire, fire + 1, true).is_empty());
    }

    #[test]
    fn truncated_overrides_cannot_ring_relative_or_absolute_alerts_for_cancellations() {
        let start = "2026-12-14T09:00:00";
        let mut e = ev_with(json!({"relative": off("PT0S"), "absolute": abs("2026-12-14T09:00:00Z")}));
        e["recurrenceRules"] = json!([{"frequency":"daily"}]);
        let due = |event| due_between(&[event], &[], ms(start) - 1, ms(start) + 1, true);
        assert_eq!(due(e.clone()).len(), 2);
        let mut overrides = serde_json::Map::new();
        let day = chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        for i in 0..recurrence::MAX_OVERRIDES {
            let date = day + chrono::Duration::days(i as i64);
            overrides.insert(format!("{date}T09:00:00"), json!({"excluded":true}));
        }
        overrides.insert(start.into(), json!({"excluded":true}));
        e["recurrenceOverrides"] = Value::Object(overrides);
        assert!(due(e.clone()).is_empty());
        let later = "2026-12-15T09:00:00";
        e["alerts"]["absolute"] = abs("2026-12-15T09:00:00Z");
        let known = due_between(&[e.clone()], &[], ms(later) - 1, ms(later) + 1, true);
        assert_eq!(known.len(), 2);
        assert!(known.iter().all(|alert| alert.event.ends_with(later)));
        let before = "2026-12-15T08:55:00";
        e["alerts"]["absolute"] = abs("2026-12-15T08:55:00Z");
        let early = due_between(&[e], &[], ms(before) - 1, ms(before) + 1, true);
        assert_eq!(early.len(), 1);
        assert!(early[0].event.ends_with(later));
    }

    #[test]
    fn due_alerts_of_series_and_tasks() {
        let cals = vec![json!({"id": "c", "name": "Work", "defaultAlertsWithTime": {"d": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT15M"}, "action": "display"}}})];
        let ev = json!({"id": "e", "title": "Stand-up", "start": "2026-11-16T10:00:00", "timeZone": "UTC", "duration": "PT15M", "calendarIds": {"c": true},
            "useDefaultAlerts": true, "recurrenceRules": [{"frequency": "daily"}]});
        let d = due_between(&[ev.clone()], &cals, ms("2026-11-17T00:00:00"), ms("2026-11-18T00:00:00"), true);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].fire_ms, ms("2026-11-17T09:45:00"));
        assert_eq!(d[0].event, "e|2026-11-17T10:00:00");
        assert_eq!(d[0].calendar, "Work");
        assert_eq!(when_label(&d[0], ms("2026-11-17T09:45:00")), "In 15 minutes");
        // cancelled and email-only events don't fire
        let mut c2 = ev.clone();
        c2["status"] = json!("cancelled");
        assert!(due_between(&[c2], &cals, ms("2026-11-17T00:00:00"), ms("2026-11-18T00:00:00"), true).is_empty());
        let task = json!({"id": "t", "@type": "Task", "title": "Pay", "due": "2026-11-20T12:00:00", "timeZone": "UTC", "calendarIds": {"c": true},
            "alerts": {"a": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT1H", "relativeTo": "end"}, "action": "display"}}});
        let d = due_between(&[task.clone()], &cals, ms("2026-11-20T00:00:00"), ms("2026-11-21T00:00:00"), true);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].fire_ms, ms("2026-11-20T11:00:00"));
        assert!(d[0].task);
        assert!(due_between(&[task], &cals, ms("2026-11-20T00:00:00"), ms("2026-11-21T00:00:00"), false).is_empty());
    }

    #[test]
    fn pr41_occurrence_alerts_replace_remove_and_add_individual_alerts() {
        let alert = |offset: &str| json!({"action":"display", "trigger":{"@type":"OffsetTrigger", "offset":offset}});
        let e = json!({"id":"e", "start":"2026-12-12T09:00:00", "timeZone":"UTC", "duration":"PT1H",
            "recurrenceRules":[{"frequency":"daily", "count":3}],"alerts":{"base":alert("-PT10M")},
            "recurrenceOverrides":{"2026-12-12T09:00:00":{"alerts":null},
                "2026-12-13T09:00:00":{"alerts/base":null,"alerts/only":alert("-PT30M")},
                "2026-12-14T09:00:00":{"alerts":{"far":alert("-P10D"),
                    "once":{"action":"display","trigger":{"@type":"AbsoluteTrigger","when":"2026-12-14T05:00:00Z"}}}}}});
        let ms = |s| recurrence::zone_to_utc_ms(parse_local(s).unwrap(), Some("UTC"));
        let due = due_between(&[e.clone()], &[], ms("2026-12-01T00:00:00"), ms("2026-12-15T00:00:00"), false);
        assert_eq!(due.iter().map(|d| d.alert.as_str()).collect::<Vec<_>>(), ["far", "only", "once"]);
        assert!(needs_far(&e, FETCH_AHEAD_MS));
    }

    #[test]
    fn missed_window() {
        let mk = |k: &str, f: i64| Due { key: k.into(), event: "e".into(), alert: "a".into(), fire_ms: f, start_ms: None, title: "t".into(), calendar: String::new(), task: false };
        let now = 10 * 86_400_000;
        let due = vec![mk("old", now - 8 * 86_400_000), mk("a", now - 3_600_000), mk("b", now - 60_000), mk("acked", now - 7_200_000)];
        let acked: std::collections::HashSet<String> = ["acked".to_string()].into();
        let m = missed(&due, &acked, Some(now - 9 * 86_400_000), now);
        assert_eq!(m.iter().map(|d| d.key.as_str()).collect::<Vec<_>>(), ["a"]);
        assert!(missed(&due, &acked, None, now).is_empty());
    }

    // ---- far alerts (G-005 / D-M4-07) ----

    const DAY: i64 = 86_400_000;
    fn ev_with(alerts: Value) -> Value {
        json!({"id": "e", "title": "Offsite", "start": "2026-12-14T09:00:00", "timeZone": "UTC", "duration": "PT1H", "calendarIds": {"c": true}, "alerts": alerts})
    }
    fn off(o: &str) -> Value { json!({"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": o, "relativeTo": "start"}, "action": "display"}) }
    fn abs(w: &str) -> Value { json!({"@type": "Alert", "trigger": {"@type": "AbsoluteTrigger", "when": w}, "action": "display"}) }
    const NOW: &str = "2026-11-24T08:00:00";

    #[test]
    fn query_shapes() {
        let now = ms(NOW);
        let w = window_filter(now - DAY, now, 8 * DAY);
        assert_eq!(w["filter"]["after"], "2026-11-23T08:00:00Z");
        assert_eq!(w["filter"]["before"], "2026-12-02T08:00:00Z");
        // the far scan starts where the window ends and has no end of its own
        let f = far_filter(now, 8 * DAY);
        assert_eq!(f["filter"]["after"], "2026-12-02T08:00:00Z");
        assert!(f["filter"].get("before").is_none());
        let b = far_filter_bounded(now, 8 * DAY, 10);
        assert_eq!(b["filter"]["after"], "2026-12-02T08:00:00Z");
        assert!(b["filter"]["before"].as_str().unwrap() > "2036-12-01");
    }

    #[test]
    fn far_events_are_the_ones_with_an_early_alert() {
        let ahead = 8 * DAY;
        assert!(needs_far(&ev_with(json!({"a": off("-P14D")})), ahead));
        assert!(needs_far(&ev_with(json!({"a": off("-P1W")})), ahead));
        // a day of slack: -P7D is kept with an 8-day window, -PT15M and "at time" are not
        assert!(needs_far(&ev_with(json!({"a": off("-P7D")})), ahead));
        assert!(!needs_far(&ev_with(json!({"a": off("-PT15M")})), ahead));
        assert!(!needs_far(&ev_with(json!({"a": off("-P1D")})), ahead));
        assert!(!needs_far(&ev_with(json!({"a": off("PT0S")})), ahead));
        // an absolute alert can be anywhere
        assert!(needs_far(&ev_with(json!({"a": abs("2026-12-01T00:00:00Z")})), ahead));
        // email-only, acknowledged and alert-less events are not kept
        let mut email = off("-P14D");
        email["action"] = json!("email");
        assert!(!needs_far(&ev_with(json!({"a": email})), ahead));
        let mut acked = off("-P14D");
        acked["acknowledged"] = json!("2026-11-01T00:00:00Z");
        assert!(!needs_far(&ev_with(json!({"a": acked})), ahead));
        assert!(!needs_far(&json!({"id": "x", "useDefaultAlerts": true}), ahead));
        // a longer window (a 14-day calendar default) moves the bar
        assert!(!needs_far(&ev_with(json!({"a": off("-P14D")})), 30 * DAY));
    }

    #[test]
    fn merge_keeps_the_window_copy() {
        let a = json!({"id": "a", "title": "window"});
        let far = [json!({"id": "a", "title": "far"}), json!({"id": "b"})];
        let m = merge_events(vec![a], &far);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0]["title"], "window");
        assert_eq!(m[1]["id"], "b");
    }

    #[test]
    fn own_alert_weeks_ahead_fires_with_no_calendar_defaults() {
        // the event is 20 days out, its alert 14 days before: it fires in 6 days, outside any
        // margin that depends on the calendar's defaults
        let cals = vec![json!({"id": "c", "name": "Work"})];
        let e = ev_with(json!({"a": off("-P14D")}));
        let fire = ms("2026-11-30T09:00:00");
        let d = due_between(&[e.clone()], &cals, fire - 60_000, fire + 60_000, true);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].fire_ms, fire);
        assert_eq!(d[0].start_ms, Some(ms("2026-12-14T09:00:00")));
        assert_eq!(d[0].calendar, "Work");
        // and nothing before or after
        assert!(due_between(&[e.clone()], &cals, fire - DAY, fire - 60_000, true).is_empty());
        assert!(due_between(&[e], &cals, fire + 60_000, fire + DAY, true).is_empty());
        // 8 weeks ahead as well
        let mut far = ev_with(json!({"a": off("-P8W")}));
        far["start"] = json!("2027-03-01T09:00:00");
        let fire = ms("2027-01-04T09:00:00");
        assert_eq!(due_between(&[far], &cals, fire, fire + 1, true).len(), 1);
    }

    #[test]
    fn far_alert_survives_the_ack_state() {
        let cals = vec![];
        let e = ev_with(json!({"a": off("-P14D")}));
        let fire = ms("2026-11-30T09:00:00");
        let now = fire + 30_000;
        let d = due_between(&[e.clone()], &cals, now - STALE_MS, now + 1, true);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].key, alert_key("e", "a", fire));
        // acknowledged: the missed dialog skips it
        let acked: std::collections::HashSet<String> = [d[0].key.clone()].into();
        assert!(missed(&d, &acked, Some(fire - 3_600_000), fire + STALE_MS + 1).is_empty());
        // not acknowledged and past the stale threshold: listed as missed once
        assert_eq!(missed(&d, &Default::default(), Some(fire - 3_600_000), fire + STALE_MS + 1).len(), 1);
        // an alert the server marks acknowledged does not fire
        let mut done = off("-P14D");
        done["acknowledged"] = json!("2026-11-30T09:00:10Z");
        assert!(due_between(&[ev_with(json!({"a": done}))], &cals, now - STALE_MS, now + 1, true).is_empty());
    }

    #[test]
    fn absolute_triggers() {
        let cals = vec![];
        // an absolute alert 20 days before the event, written with an offset (+02:00 = 07:00Z)
        let e = ev_with(json!({"a": abs("2026-11-24T09:00:00+02:00")}));
        let fire = ms("2026-11-24T07:00:00");
        let d = due_between(&[e.clone()], &cals, fire - 1000, fire + 1000, true);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].fire_ms, fire);
        assert_eq!(d[0].start_ms, Some(ms("2026-12-14T09:00:00")));
        assert!(due_between(&[e.clone()], &cals, fire + 1000, fire + 2000, true).is_empty());
        // an unparsable instant is ignored
        assert!(due_between(&[ev_with(json!({"a": abs("soon")}))], &cals, 0, i64::MAX / 2, true).is_empty());
        // an absolute alert fires once for a series, for the first occurrence that has not ended
        let mut series = e;
        series["recurrenceRules"] = json!([{"frequency": "weekly"}]);
        series["start"] = json!("2026-11-02T09:00:00");
        let d = due_between(&[series], &cals, fire - 1000, fire + 1000, true);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].start_ms, Some(ms("2026-11-30T09:00:00")));
    }

    #[test]
    fn recurring_event_with_own_far_alert() {
        // a monthly series started long ago: only the master is read, the alert reaches 10 days
        // back from an occurrence that is 3 weeks out
        let cals = vec![json!({"id": "c", "name": "Home"})];
        let mut e = ev_with(json!({"a": off("-P10D")}));
        e["start"] = json!("2025-01-15T18:00:00");
        e["recurrenceRules"] = json!([{"frequency": "monthly"}]);
        let fire = ms("2026-12-05T18:00:00");
        let d = due_between(&[e.clone()], &cals, fire - 1000, fire + 1000, true);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].start_ms, Some(ms("2026-12-15T18:00:00")));
        assert_eq!(d[0].event, "e|2026-12-15T18:00:00");
        // a wider window lists each occurrence's alert
        let d = due_between(&[e], &cals, ms("2026-11-01T00:00:00"), ms("2027-01-10T00:00:00"), true);
        assert_eq!(d.iter().map(|x| x.fire_ms).collect::<Vec<_>>(), [ms("2026-11-05T18:00:00"), ms("2026-12-05T18:00:00"), ms("2027-01-05T18:00:00")]);
    }

    #[test]
    fn time_zones_decide_the_instant() {
        let cals = vec![];
        // New York is UTC-5 in December: 09:00 there is 14:00Z, so -P14D is 14:00Z on the 30th
        let mut e = ev_with(json!({"a": off("-P14D")}));
        e["timeZone"] = json!("America/New_York");
        let d = due_between(&[e], &cals, ms("2026-11-30T00:00:00"), ms("2026-12-01T00:00:00"), true);
        assert_eq!(d[0].fire_ms, ms("2026-11-30T14:00:00"));
        // Auckland is UTC+13 in December (summer time): 09:00 there is 20:00Z the day before
        let mut e = ev_with(json!({"a": off("-P14D")}));
        e["timeZone"] = json!("Pacific/Auckland");
        let d = due_between(&[e], &cals, ms("2026-11-29T00:00:00"), ms("2026-12-01T00:00:00"), true);
        assert_eq!(d[0].fire_ms, ms("2026-11-29T20:00:00"));
        // a day offset is 24 hours: Berlin 09:00 on 2027-03-29 is 07:00Z (summer time began on
        // the 28th), two days before is 07:00Z on the 27th
        let mut e = ev_with(json!({"a": off("-P2D")}));
        e["timeZone"] = json!("Europe/Berlin");
        e["start"] = json!("2027-03-29T09:00:00");
        let d = due_between(&[e], &cals, ms("2027-03-27T00:00:00"), ms("2027-03-28T00:00:00"), true);
        assert_eq!(d[0].fire_ms, ms("2027-03-27T07:00:00"));
        // end-relative alerts count from the end in that zone
        let mut e = ev_with(json!({"a": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "PT10M", "relativeTo": "end"}, "action": "display"}}));
        e["timeZone"] = json!("America/New_York");
        let d = due_between(&[e], &cals, ms("2026-12-14T00:00:00"), ms("2026-12-15T00:00:00"), true);
        assert_eq!(d[0].fire_ms, ms("2026-12-14T15:10:00"));
    }

    #[test]
    fn short_alerts_still_fire_for_near_events() {
        // the old path: a 15-minute default on a daily series still works
        let cals = vec![json!({"id": "c", "name": "W", "defaultAlertsWithTime": {"d": off("-PT15M")}})];
        let mut e = ev_with(json!({}));
        e["alerts"] = Value::Null;
        e["useDefaultAlerts"] = json!(true);
        e["start"] = json!("2026-11-01T10:00:00");
        e["recurrenceRules"] = json!([{"frequency": "daily"}]);
        let fire = ms("2026-11-25T09:45:00");
        assert_eq!(due_between(&[e], &cals, fire, fire + 1, true).len(), 1);
    }

    // ---- far scan schedule and per-account results ----

    fn far_ev(id: &str) -> Value { json!({"id": id}) }
    fn ids(s: &FarState) -> Vec<String> { let mut v: Vec<String> = s.events().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect(); v.sort(); v }
    const MIN: i64 = 60_000;

    #[test]
    fn far_scan_runs_first_then_every_half_hour() {
        let mut s = FarState::default();
        assert!(s.due(0, false));
        s.apply(0, vec![("a".into(), Some(vec![]))]);
        // the 5-minute refetches in between do not scan
        for m in [5, 10, 15, 20, 25, 29] { assert!(!s.due(m * MIN, false), "minute {m}"); }
        assert!(s.due(30 * MIN, false));
    }

    #[test]
    fn far_scan_after_a_change_waits_the_minimum_gap_then_runs_once() {
        let mut s = FarState::default();
        assert!(s.due(0, false));
        s.apply(0, vec![("a".into(), Some(vec![]))]);
        // a change 30 s after the scan stays pending, the next fetch picks it up
        assert!(!s.due(30_000, true));
        assert!(s.due(5 * MIN, false));
        s.apply(5 * MIN, vec![("a".into(), Some(vec![]))]);
        // and it is not asked for again
        assert!(!s.due(10 * MIN, false));
        // a change long after the scan runs at once
        assert!(s.due(20 * MIN, true));
    }

    #[test]
    fn a_failing_share_keeps_the_own_far_events_and_does_not_rescan_every_tick() {
        let mut s = FarState::default();
        assert!(s.due(0, false));
        // the user's own account answers, the share keeps failing
        s.apply(0, vec![("own".into(), Some(vec![far_ev("o1")])), ("share".into(), None)]);
        assert_eq!(ids(&s), ["o1"]);
        // no scan at the next 5-minute fetch, one at the retry after ten minutes
        assert!(!s.due(5 * MIN, false));
        assert!(s.due(10 * MIN, false));
        s.apply(10 * MIN, vec![("own".into(), Some(vec![far_ev("o1"), far_ev("o2")])), ("share".into(), None)]);
        assert_eq!(ids(&s), ["o1", "o2"]);
        assert!(!s.due(15 * MIN, false));
    }

    #[test]
    fn a_failed_account_keeps_its_last_far_events_and_a_recovered_one_replaces_them() {
        let mut s = FarState::default();
        s.apply(0, vec![("own".into(), Some(vec![far_ev("o1")])), ("share".into(), Some(vec![far_ev("s1")]))]);
        s.apply(MIN, vec![("own".into(), None), ("share".into(), Some(vec![far_ev("s2")]))]);
        assert_eq!(ids(&s), ["o1", "s2"]);
        // an account that is gone (share removed) is dropped, even if it failed
        s.apply(2 * MIN, vec![("own".into(), Some(vec![]))]);
        assert!(ids(&s).is_empty());
    }

    #[test]
    fn a_scan_that_read_nothing_is_tried_at_the_next_fetch() {
        let mut s = FarState::default();
        assert!(s.due(0, false));
        s.failed();
        assert!(s.due(5 * MIN, false));
        s.apply(5 * MIN, vec![("a".into(), Some(vec![]))]);
        s.failed();
        // dirty, but only after the minimum gap
        assert!(!s.due(5 * MIN + 30_000, false));
        assert!(s.due(7 * MIN, false));
    }
}

#[cfg(test)]
mod runner_tests {
    use super::*;

    #[test]
    fn a_snoozed_task_waits_while_tasks_are_off() {
        let owner = format!("snoozed-task-test-{}", std::process::id());
        let now = chrono::Utc::now().timestamp_millis();
        let mut r = Runner { owner, gen: run_gen(), fetched: true, ..Default::default() };
        for (id, task) in [("task", true), ("event", false)] {
            r.shown.insert(id.into(), Due { key: id.into(), event: id.into(), alert: "a".into(), fire_ms: now,
                start_ms: Some(now), title: id.into(), calendar: "Personal".into(), task });
            r.snooze(id, 1, now);
        }
        let due = r.tick(now + 60_000, true, false);
        assert_eq!(due.show.iter().map(|d| d.event.as_str()).collect::<Vec<_>>(), ["event"]);
        assert_eq!(due.wake_ms, 60_000, "a disabled task cannot keep the timer awake");
        let due = r.tick(now + 61_000, true, true);
        assert_eq!(due.show.iter().map(|d| d.event.as_str()).collect::<Vec<_>>(), ["task"]);
    }

    #[test]
    fn a_tick_shows_once_records_it_and_a_stopped_runner_writes_nothing() {
        let owner = format!("runner-test-{}", std::process::id());
        let mut r = Runner { owner: owner.clone(), gen: RUN_GEN.load(std::sync::atomic::Ordering::SeqCst), ..Default::default() };
        let now = chrono::Utc::now().timestamp_millis();
        let start = chrono::DateTime::from_timestamp_millis(now + 60_000).unwrap().naive_utc().format("%Y-%m-%dT%H:%M:%S").to_string();
        let ev = json!({"id": "e1", "@type": "Event", "title": "Standup", "start": start, "timeZone": "UTC", "duration": "PT15M",
            "alerts": {"a1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT5M"}}}});
        let job = r.fetch_job(now, false);
        assert!(r.fetched(job, Ok((vec![], vec![ev], None)), now));
        let t = r.tick(now, true, true);
        assert_eq!(t.show.len(), 1, "due four minutes ago, not stale");
        assert_eq!(last_check(&owner), Some(now), "the check is recorded");
        assert!(acked(&owner).contains(&t.show[0].key), "and the reminder acknowledged");
        assert!(r.tick(now + 1000, true, true).show.is_empty(), "shown once");
        // snooze brings it back
        let key = t.show[0].key.clone();
        r.snooze(&key, 1, now);
        assert_eq!(r.tick(now + 61_000, true, true).show.len(), 1);
        assert!(r.dismiss(&key).is_some());
        // a sign-out stops it: no more writes
        stop();
        r.tick(now + 120_000, true, true);
        assert_eq!(last_check(&owner), Some(now + 61_000), "a stopped runner leaves the state alone");
        let job = r.fetch_job(now, false);
        assert!(!r.fetched(job, Ok((vec![], vec![], None)), now));
    }
}
