//! Calendar tools around the grid (Bulwark calendar-agenda-view.tsx, task-list-view.tsx,
//! task-modal.tsx, tasks-sidebar-filters.tsx, ical-import-modal.tsx, ical-subscription-modal.tsx
//! with lib/calendar-subscription-sync.ts, lib/birthday-calendar.ts): the agenda, the tasks
//! view and editor, .ics import, webcal subscriptions and the contact birthday calendar.
use crate::cal_editor::Person;
use crate::calendar::{self, Occ, BIRTHDAY_CAL, CAL};
use crate::jmap::Client;
use crate::recurrence::{self, parse_local, Rule};
use crate::ui_types::Color;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime, Weekday};
use serde_json::{json, Map, Value};
use std::sync::Arc;

thread_local! {
    /// The "show birthday calendar" switch as last seen (see [`birthday_calendar_switched`]).
    static BDAY_ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The birth anniversary cards (name, emails, birthdays, group members) and their revisions.
/// Process-wide, not per thread: a session's start and its sign-out clear them from whichever
/// thread the sign-in or the sign-out runs on, while the calendar reads them on the UI thread.
struct Cards { list: Option<Arc<Vec<Value>>>, next: u64, shown: u64 }
static CARDS: std::sync::Mutex<Cards> = std::sync::Mutex::new(Cards { list: None, next: 0, shown: 0 });

fn cards() -> std::sync::MutexGuard<'static, Cards> { CARDS.lock().unwrap_or_else(|e| e.into_inner()) }

// ---------------- people (contacts) ----------------

pub fn fetch_people(c: &Client) -> Result<Vec<Value>, String> {
    if !c.has("urn:ietf:params:jmap:contacts") { return Ok(vec![]); }
    let acc = c.account_for("urn:ietf:params:jmap:contacts");
    let ids = c.query_all("ContactCard/query", &acc, json!({}))?;
    c.get_all("ContactCard/get", &acc, &ids, Some(&json!(["id", "uid", "kind", "name", "emails", "anniversaries", "members"])))
}

/// The cards' next revision: take it before reading them (see [`set_people_at`]).
pub fn people_read() -> u64 { let mut c = cards(); c.next = c.next.wrapping_add(1); c.next }

/// Put the cards read at revision `rev`: `false` (and nothing changes) when cards at that revision
/// or newer are already on show, so a slow read never overwrites newer cards.
pub fn set_people_at(rev: u64, p: Vec<Value>) -> bool {
    let mut c = cards();
    if rev <= c.shown { return false; }
    c.list = Some(Arc::new(p));
    c.shown = rev;
    true
}

/// The cards are another login's now (sign-out, another account): cleared from any thread. Their
/// revision moves on, so a read still in flight cannot put the previous login's cards back.
pub fn forget_people() { let rev = people_read(); set_people_at(rev, vec![]); }

/// Put cards that are newer than any read in flight (the contacts view's own, or a test).
pub fn set_people(p: Vec<Value>) { let rev = people_read(); set_people_at(rev, p); }

/// The loaded contact cards, shared with the caller (the birthday calendar's worker reads them:
/// a rebuild must not copy every card on the UI thread).
pub fn people() -> Arc<Vec<Value>> { cards().list.clone().unwrap_or_default() }

/// The "show birthday calendar" switch, as the view last saw it: `true` when it was just turned on
/// (turn it on is the moment its cards may be out of date, since a cached calendar visit no longer
/// reads them every time, and the contacts view skipped them while it was off).
pub fn birthday_calendar_switched(on: bool) -> bool {
    let was = BDAY_ON.with(|b| b.replace(Some(on)));
    on && was != Some(true)
}

/// Whether the birthday calendar's cards must be read (with [`fetch_people`] at a revision from
/// [`people_read`], put with [`set_people_at`]): only while the birthday calendar is on, and then
/// when they were never read, or when push cannot keep them fresh (the contacts view was not
/// loaded this session), or always with `force` (the switch was just turned on).
pub fn people_wanted(force: bool) -> bool {
    if !crate::settings::bool_pref("showBirthdayCalendar", false) { return false; }
    force || people().is_empty() || !crate::livesync::followed(crate::livesync::View::Contacts)
}

fn card_name(c: &Value) -> String {
    if let Some(f) = c["name"]["full"].as_str().filter(|s| !s.is_empty()) { return f.to_string(); }
    let comps: Vec<&str> = c["name"]["components"].as_array().map(|a| a.iter().filter_map(|x| x["value"].as_str()).collect()).unwrap_or_default();
    comps.join(" ")
}

fn card_emails(c: &Value) -> Vec<String> {
    c["emails"].as_object().map(|o| o.values().filter_map(|e| e["address"].as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Contacts and groups whose name or address contains `q`, without the addresses in `have`.
pub fn people_matching(q: &str, have: &[String], max: usize) -> Vec<(Person, Vec<Person>)> {
    let cards = people();
    let p: &[Value] = &cards;
    {
        let mut out: Vec<(Person, Vec<Person>)> = vec![];
        for c in p.iter() {
            let name = card_name(c);
            if c["kind"] == "group" {
                if !name.to_lowercase().contains(q) { continue; }
                let uids: Vec<&str> = c["members"].as_object().map(|m| m.keys().map(|k| k.as_str()).collect()).unwrap_or_default();
                let members: Vec<Person> = p.iter().filter(|m| m["uid"].as_str().is_some_and(|u| uids.contains(&u)))
                    .filter_map(|m| card_emails(m).first().map(|e| Person { name: card_name(m), email: e.clone() })).collect();
                if !members.is_empty() { out.push((Person { name, email: format!("{} members", members.len()), }, members)); }
                continue;
            }
            for e in card_emails(c) {
                if have.contains(&e.to_lowercase()) { continue; }
                if name.to_lowercase().contains(q) || e.to_lowercase().contains(q) { out.push((Person { name: name.clone(), email: e }, vec![])); }
            }
            if out.len() >= max * 3 { break; }
        }
        // names that start with the query first
        out.sort_by_key(|(p, _)| (!p.name.to_lowercase().starts_with(q) && !p.email.to_lowercase().starts_with(q), p.name.to_lowercase()));
        out.truncate(max);
        out
    }
}

// ---------------- birthday calendar ----------------

/// (month, day, year) of a JSContact anniversary date: "1990-05-15", "--05-15", a PartialDate or
/// a Timestamp (Bulwark parseBirthdayDate).
pub fn birthday_parts(d: &Value) -> Option<(u32, u32, Option<i32>)> {
    if let Some(s) = d.as_str() {
        if let Some(r) = s.strip_prefix("--") {
            let (m, dd) = r.split_once('-')?;
            return Some((m.parse().ok()?, dd.get(..2)?.parse().ok()?, None));
        }
        let t = NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()?;
        return Some((t.month(), t.day(), Some(t.year())));
    }
    if d["@type"] == "Timestamp" { return birthday_parts(&d["utc"]); }
    Some((d["month"].as_u64()? as u32, d["day"].as_u64()? as u32, d["year"].as_i64().map(|y| y as i32)))
}

/// The birthdays of the contacts in [from, to), one all-day item per year (Feb 29 on Feb 28 in
/// other years), with the age when the year is known (Bulwark generateBirthdayEvents).
pub fn birthdays_in(cards: &[Value], from: NaiveDate, to: NaiveDate) -> Vec<Occ> {
    let mut out = vec![];
    for c in cards {
        let Some(ann) = c["anniversaries"].as_object() else { continue };
        let name = card_name(c);
        if name.is_empty() { continue; }
        for (key, a) in ann {
            if a["kind"] != "birth" { continue; }
            let Some((m, d, y)) = birthday_parts(&a["date"]) else { continue };
            for year in from.year()..=to.year() {
                let date = NaiveDate::from_ymd_opt(year, m, d).or_else(|| if m == 2 && d == 29 { NaiveDate::from_ymd_opt(year, 2, 28) } else { None });
                let Some(date) = date else { continue };
                if date < from || date >= to { continue; }
                let age = y.map(|y| year - y).filter(|a| *a > 0).map(|a| format!(" ({a})")).unwrap_or_default();
                let start = date.and_hms_opt(0, 0, 0).unwrap();
                out.push(Occ {
                    id: format!("bday:{}:{key}:{year}", c["id"].as_str().unwrap_or("")), base: String::new(), rid: None,
                    title: calendar::display_text(&format!("\u{1F382} {name}{age}")), start, end: start + Duration::days(1), all_day: true,
                    calendar: BIRTHDAY_CAL.into(), location: Arc::from(""), kind: 2, done: false,
                });
            }
        }
    }
    out
}

pub fn birthday_occurrences(from: NaiveDate, to: NaiveDate) -> Vec<Occ> { birthdays_in(&people(), from, to) }

/// One birthday by its key ("cardId:anniversaryKey:year").
pub fn birthday(key: &str) -> Option<Occ> {
    let year: i32 = key.rsplit(':').next()?.parse().ok()?;
    let (from, to) = (NaiveDate::from_ymd_opt(year, 1, 1)?, NaiveDate::from_ymd_opt(year + 1, 1, 1)?);
    birthday_occurrences(from, to).into_iter().find(|o| o.id == format!("bday:{key}"))
}

// ---------------- agenda ----------------

/// How a timed event reads on one day of the list (Bulwark agendaDayPart): its range on the day
/// it starts, "until 07:30" on the day an overnight one ends, "All day" on a day it covers.
pub fn agenda_time(o: &Occ, day: NaiveDate, h12: bool) -> String {
    if o.all_day { return if o.kind == 1 { "Due".into() } else { "All day".into() }; }
    let ds = day.and_hms_opt(0, 0, 0).unwrap();
    let fmt = crate::cal_fmt::DateFmt { h12, ..Default::default() };
    if o.start >= ds { return fmt.time_range(o.start, o.end); }
    if o.end >= ds + Duration::days(1) { return "All day".into(); }
    format!("until {}", fmt.time(o.end))
}

/// One line of the agenda: a day's header on its first item (or alone on an empty today), then
/// the item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgendaRow {
    pub header: String,
    pub today: bool,
    pub id: String,
    pub title: Arc<str>,
    pub time: String,
    pub location: Arc<str>,
    pub color: Color,
    /// 0 event, 1 task, 2 read-only (birthday, subscription)
    pub kind: i32,
    pub done: bool,
    pub empty: bool,
}

/// The agenda of [from, to): the `visible` items under each day they cover, all-day first, then
/// by when they show that day; days without items are left out, except today. `subs` are the
/// subscription calendars' ids.
pub fn agenda_rows(visible: &[Occ], from: NaiveDate, to: NaiveDate, cals: &[Value], subs: &[String], f: &crate::cal_fmt::DateFmt, today: NaiveDate) -> Vec<AgendaRow> {
    let mut rows: Vec<AgendaRow> = vec![];
    let indices = calendar::day_indices(visible, from, to);
    let occupied: usize = indices.values().map(Vec::len).sum();
    let mut d = from;
    while d < to {
        let ds = d.and_hms_opt(0, 0, 0).unwrap();
        let mut day: Vec<&Occ> = indices.get(&d).into_iter().flatten().map(|&i| &visible[i]).collect();
        // all-day first, then by when the item shows on this day
        day.sort_by_key(|o| (if o.all_day || o.start < ds { ds } else { o.start }, !o.all_day, o.title.to_lowercase()));
        if !day.is_empty() || (d == today && occupied < calendar::VIEW_ROWS) {
            let header = if d == today { format!("Today, {}", f.long_day(d)) } else if d == today + Duration::days(1) { format!("Tomorrow, {}", f.long_day(d)) } else { f.long_day(d) };
            let mut first = true;
            if day.is_empty() {
                rows.push(AgendaRow { header: header.clone(), today: d == today, empty: true, ..Default::default() });
            }
            for o in day {
                let color = if o.calendar == BIRTHDAY_CAL || cals.iter().any(|c| c["id"] == o.calendar.as_str()) { calendar::color_for(cals, &o.calendar) }
                    else { Color::from_rgb_u8(0x3b, 0x82, 0xf6) };
                rows.push(AgendaRow {
                    header: if first { header.clone() } else { String::new() }, today: d == today,
                    id: o.id.clone(), title: if o.kind == 1 { Arc::from(agenda_task_title(&o.title)) } else { o.title.clone() }, time: agenda_time(o, d, f.h12), location: o.location.clone(),
                    color, kind: if o.kind == 1 { 1 } else if o.kind == 2 || subs.contains(&o.calendar) { 2 } else { 0 }, done: o.done, empty: false,
                });
                first = false;
            }
        }
        d += Duration::days(1);
    }
    rows
}

// ---------------- tasks view ----------------

pub fn priority_level(p: i64) -> i32 { match p { 1..=4 => 1, 5 => 2, 6..=9 => 3, _ => 0 } }

/// Done and cancelled tasks are never overdue; one due today isn't yet (Bulwark isTaskOverdue).
pub fn is_overdue(t: &Value, today: NaiveDate) -> bool {
    if t["progress"] == "completed" || t["progress"] == "cancelled" { return false; }
    t["due"].as_str().and_then(parse_local).is_some_and(|d| d.date() < today)
}

/// "Today", "Tomorrow", "Overdue · 3 Nov", "20 Nov" (+ time; the date as `f` writes it) with a
/// tone (0 dim, 1 today, 2 overdue).
pub fn due_label(t: &Value, today: NaiveDate, f: &crate::cal_fmt::DateFmt) -> (String, i32) {
    let Some(due) = t["due"].as_str().and_then(parse_local) else { return (String::new(), 0) };
    let done = t["progress"] == "completed" || t["progress"] == "cancelled";
    let time = if t["showWithoutTime"] == true || due.time() == NaiveTime::MIN { String::new() } else { format!(" {}", f.time(due)) };
    let date = f.date_near(due.date(), today.year());
    if done { return (format!("{date}{time}"), 0); }
    if due.date() == today { return (format!("Today{time}"), 1); }
    if due.date() == today + Duration::days(1) { return (format!("Tomorrow{time}"), 0); }
    if due.date() < today { return (format!("Overdue · {date}"), 2); }
    (format!("{date}{time}"), 0)
}

// ---------------- repeating tasks (Bulwark lib/calendar-tasks.ts) ----------------

/// One occurrence of a repeating task: its recurrence id (the occurrence's start, as Stalwart
/// and Bulwark key overrides), start, due date and override.
#[derive(Clone, Debug)]
pub struct TaskOcc {
    pub rid: String,
    pub start: chrono::NaiveDateTime,
    pub due: chrono::NaiveDateTime,
    pub patch: Option<Value>,
}

/// The occurrences of a repeating task starting in [from, to). The series repeats from its start
/// (its due date when it has none); each occurrence is due as long after its start as the series
/// is, unless its override moves the due date. `all_overrides` reads every override (reminders,
/// the next open one), not the view's capped number; excluded ones then come back marked.
pub fn task_occurrences(t: &Value, from: chrono::NaiveDateTime, to: chrono::NaiveDateTime, all_overrides: bool) -> Vec<TaskOcc> {
    let due = t["due"].as_str().and_then(parse_local);
    let start = t["start"].as_str().and_then(parse_local);
    let Some(anchor) = start.or(due) else { return vec![] };
    let lead = due.map_or(Duration::zero(), |d| d - anchor);
    let mut s = t.clone();
    s["start"] = json!(recurrence::fmt_local(anchor));
    s["duration"] = json!("PT0S");
    s["showWithoutTime"] = json!(false);
    let occ = if all_overrides { recurrence::occurrences_for_reminders(&s, from, to).0 } else { recurrence::occurrences(&s, from, to) };
    occ.into_iter().filter(|o| o.start >= from).map(|o| {
        let due = o.patch.as_ref().and_then(|p| p["due"].as_str()).and_then(parse_local).unwrap_or(o.start + lead);
        TaskOcc { rid: o.rid.unwrap_or_else(|| recurrence::fmt_local(o.start)), start: o.start, due, patch: o.patch }
    }).collect()
}

fn occ_finished(p: &Option<Value>) -> bool {
    p.as_ref().is_some_and(|p| p["progress"] == "completed" || p["progress"] == "cancelled" || p["excluded"] == true)
}

/// The first occurrence of a repeating task that is neither done, cancelled nor left out (Bulwark
/// nextOpenOccurrence). None for a task that does not repeat or a series that is finished.
pub fn next_open_occurrence(t: &Value) -> Option<TaskOcc> {
    if recurrence::rules(t).is_empty() || t["progress"] == "completed" || t["progress"] == "cancelled" { return None; }
    let anchor = t["start"].as_str().or(t["due"].as_str()).and_then(parse_local)?;
    for year in 0..25 {
        let from = anchor + Duration::days(year * 366);
        if let Some(o) = task_occurrences(t, from, from + Duration::days(366), true).into_iter().find(|o| !occ_finished(&o.patch)) { return Some(o); }
    }
    None
}

/// A task as the list shows it (Bulwark asListedTask): a series as its first open occurrence
/// (that due date, its override's changes), under the series' id. Other tasks as they are.
pub(crate) fn listed_task(t: &Value) -> (Value, TaskTickTarget) {
    let occurrence = next_open_occurrence(t);
    let target = TaskTickTarget::new(t, occurrence.as_ref());
    let Some(o) = occurrence else { return (t.clone(), target) };
    let mut l = t.clone();
    if let Some(p) = o.patch.as_ref().and_then(Value::as_object) {
        for (k, v) in p { if !OVERRIDE_DROP.contains(&k.as_str()) { l[k] = v.clone(); } }
    }
    if t["due"].is_string() { l["due"] = json!(recurrence::fmt_local(o.due)); }
    if t["start"].is_string() { l["start"] = json!(recurrence::fmt_local(o.start)); }
    (l, target)
}

/// The occurrence and progress the Tasks list showed when the user ticked its circle.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TaskTickTarget {
    pub rid: Option<String>,
    pub progress: Option<String>,
    pub override_progress: Option<String>,
}

impl TaskTickTarget {
    pub fn occurrence_id(&self, task: &str) -> String { task_occurrence_id(task, self.rid.as_deref()) }

    fn new(task: &Value, occurrence: Option<&TaskOcc>) -> Self {
        Self {
            rid: occurrence.map(|o| o.rid.clone()),
            progress: task["progress"].as_str().map(String::from),
            override_progress: occurrence.and_then(|o| o.patch.as_ref())
                .and_then(|patch| patch["progress"].as_str()).map(String::from),
        }
    }

    pub fn of(task: &Value) -> Self { Self::new(task, next_open_occurrence(task).as_ref()) }
}

pub fn task_occurrence_id(task: &str, rid: Option<&str>) -> String {
    rid.map_or_else(|| task.to_owned(), |rid| format!("{task}|{rid}"))
}

const OVERRIDE_DROP: [&str; 6] = ["id", "uid", "@type", "calendarIds", "recurrenceRules", "recurrenceOverrides"];

/// The patch setting override `rid` of `master` to `entry`: a path into an existing map, the
/// whole map when there is none yet (Bulwark overridePatch).
fn override_patch(master: &Value, rid: &str, entry: Map<String, Value>, patch: &mut Map<String, Value>) {
    if master["recurrenceOverrides"].as_object().is_some_and(|o| !o.is_empty()) {
        patch.insert(format!("recurrenceOverrides/{rid}"), Value::Object(entry));
    } else {
        patch.insert("recurrenceOverrides".into(), json!({ rid: Value::Object(entry) }));
    }
}

fn override_entry(master: &Value, rid: &str, progress: &str) -> Map<String, Value> {
    let mut entry = master["recurrenceOverrides"].get(rid).and_then(Value::as_object).cloned().unwrap_or_default();
    for k in OVERRIDE_DROP { entry.remove(k); }
    entry.insert("progress".into(), json!(progress));
    entry
}

/// The occurrence a series ticked off last: its latest completed override.
pub fn last_completed_occurrence(master: &Value) -> Option<String> {
    master["recurrenceOverrides"].as_object()?.iter().filter(|(_, p)| p["progress"] == "completed")
        .filter_map(|(k, _)| parse_local(k).map(|d| (d, k.clone()))).max().map(|(_, k)| k)
}

/// Reopen occurrence `rid` of a series (the last one ticked off when None), and the series with
/// it when it was closed: the Undo of a tick and an unticked series.
pub fn task_reopen_patch(master: &Value, rid: Option<&str>) -> Option<Map<String, Value>> {
    let rid = rid.map(String::from).or_else(|| last_completed_occurrence(master))?;
    let mut patch = Map::new();
    override_patch(master, &rid, override_entry(master, &rid, "needs-action"), &mut patch);
    if master["progress"] == "completed" { patch.insert("progress".into(), json!("needs-action")); }
    Some(patch)
}

/// Restore just the progress changed by a tick, keeping changes to other override fields.
pub fn restore_occurrence_progress(master: &Value, rid: &str, progress: Option<&str>, had_override: bool) -> Map<String, Value> {
    let mut entry = master["recurrenceOverrides"][rid].as_object().cloned().unwrap_or_default();
    if let Some(progress) = progress { entry.insert("progress".into(), json!(progress)); }
    else { entry.remove("progress"); }
    let mut patch = Map::new();
    if entry.is_empty() && !had_override {
        patch.insert(format!("recurrenceOverrides/{rid}"), Value::Null);
    } else {
        override_patch(master, rid, entry, &mut patch);
    }
    patch
}

/// A write of `patch` to task `master`: ticking off a series completes its first open
/// occurrence through a recurrence override, and the series only when none is left open
/// (Bulwark task-store toggleTaskComplete); unticking one reopens the occurrence ticked off
/// last. Anything else goes as it is.
pub fn series_progress_patch(master: &Value, mut patch: Map<String, Value>) -> Map<String, Value> {
    if recurrence::rules(master).is_empty() { return patch; }
    if patch.get("progress") == Some(&json!("needs-action")) && !patch.contains_key("recurrenceRules") {
        let Some(reopen) = task_reopen_patch(master, None) else { return patch };
        patch.remove("progress");
        patch.extend(reopen);
        return patch;
    }
    if patch.get("progress") != Some(&json!("completed")) { return patch; }
    let Some(o) = next_open_occurrence(master) else { return patch };
    patch.remove("progress");
    patch.extend(occurrence_progress_patch(master, &o.rid, true));
    patch
}

/// Tick (`done`) or untick occurrence `rid` of series `master`, as the calendar grid's box on
/// that occurrence does: done completes it through its override, and the series when none is
/// left open; undone reopens it (and the series with it).
pub fn occurrence_progress_patch(master: &Value, rid: &str, done: bool) -> Map<String, Value> {
    if !done { return task_reopen_patch(master, Some(rid)).unwrap_or_default(); }
    let mut patch = Map::new();
    let entry = override_entry(master, rid, "completed");
    let mut after = master.clone();
    if !after["recurrenceOverrides"].is_object() { after["recurrenceOverrides"] = json!({}); }
    after["recurrenceOverrides"][rid] = Value::Object(entry.clone());
    override_patch(master, rid, entry, &mut patch);
    if next_open_occurrence(&after).is_none() { patch.insert("progress".into(), json!("completed")); }
    patch
}

/// The occurrence a tick of `master` completes (for its Undo): None when the task does not repeat.
pub fn tick_target(master: &Value) -> Option<String> { next_open_occurrence(master).map(|o| o.rid) }

/// Which tasks a filter lists: 0 all, 1 pending, 2 overdue, 3 completed.
pub fn task_matches(t: &Value, filter: i32, today: NaiveDate) -> bool {
    let finished = t["progress"] == "completed" || t["progress"] == "cancelled";
    match filter { 1 => !finished, 2 => is_overdue(t, today), 3 => t["progress"] == "completed", _ => true }
}

/// The day picked in the mini month while the Tasks view shows (only tasks due that day) after a
/// pick `how` (a date, or "clear"): picking the same day again (or "clear") lifts the filter.
pub fn toggle_task_day(current: Option<NaiveDate>, how: &str) -> Option<NaiveDate> {
    let picked = NaiveDate::parse_from_str(how, "%Y-%m-%d").ok();
    if picked.is_none() || current == picked { None } else { picked }
}

/// Whether a task is due on `day` (the list a mini-month pick shows).
pub fn task_due_on(t: &Value, day: NaiveDate) -> bool {
    t["due"].as_str().and_then(parse_local).is_some_and(|d| d.date() == day)
}

/// The agenda draws its own marker for a task, so the prefix the grid titles carry goes.
pub fn agenda_task_title(title: &str) -> &str {
    title.strip_prefix(['\u{2713}', '\u{25CB}']).map(str::trim_start).unwrap_or(title)
}

/// One task of the Tasks view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskItem {
    pub id: String,
    pub tick_target: TaskTickTarget,
    pub title: String,
    pub notes: String,
    pub due: String,
    /// 0 dim, 1 today (accent), 2 overdue (rose)
    pub due_tone: i32,
    pub done: bool,
    /// Done or cancelled: counted as finished, not open.
    pub finished: bool,
    /// 0 none, 1 high, 2 medium, 3 low
    pub priority: i32,
    pub list: String,
    pub color: Color,
    /// What the panel edits.
    pub form: TaskForm,
    pub repeat_text: String,
    /// 0 for a task at the top level, 1 for its subtasks and so on (Bulwark nestTasks, #1048).
    pub depth: i32,
    /// The title of the task it is listed under (depth > 0).
    pub parent_title: String,
}

/// The Tasks view: the tasks of `events` outside `hidden` calendars that `filter` (see
/// [`task_matches`]) and the picked `day` let through, open first, by due date, priority and
/// title; and how many tasks each of the four filters lists.
#[allow(clippy::too_many_arguments)]
pub fn tasks_view(events: &[Value], cals: &[Value], hidden: &std::collections::HashSet<String>, filter: i32, day: Option<NaiveDate>, today: NaiveDate, f: &crate::cal_fmt::DateFmt) -> (Vec<TaskItem>, Vec<i32>) {
    // a series lists as its first open occurrence; the panel edits the series itself
    let tasks: Vec<_> = events.iter().filter(|e| calendar::is_task(e) && !hidden.contains(&calendar::first_calendar(e)))
        .map(|e| { let (listed, target) = listed_task(e); (e, listed, target) }).collect();
    let counts: Vec<i32> = (0..4).map(|f| tasks.iter().filter(|(_, t, _)| task_matches(t, f, today)).count() as i32).collect();
    let mut list: Vec<_> = tasks.into_iter().filter(|(_, t, _)| task_matches(t, filter, today) && day.is_none_or(|d| task_due_on(t, d))).collect();
    list.sort_by_key(|(_, t, _)| (t["progress"] == "completed" || t["progress"] == "cancelled", t["due"].as_str().unwrap_or("9999").to_string(),
        match t["priority"].as_i64().unwrap_or(0) { 0 => 10, p => p }, t["title"].as_str().unwrap_or("").to_lowercase()));
    let rows = list.into_iter().map(|(master, t, tick_target)| {
        let (due, tone) = due_label(&t, today, f);
        let cal = calendar::first_calendar(&t);
        TaskItem {
            id: t["id"].as_str().unwrap_or("").into(),
            tick_target,
            title: t["title"].as_str().filter(|x| !x.is_empty()).unwrap_or("(untitled task)").into(),
            notes: crate::cal_editor::description_text(&t).lines().next().unwrap_or("").into(),
            due, due_tone: tone,
            done: t["progress"] == "completed",
            finished: t["progress"] == "completed" || t["progress"] == "cancelled",
            priority: priority_level(t["priority"].as_i64().unwrap_or(0)),
            list: cals.iter().find(|c| c["id"] == cal.as_str()).and_then(|c| c["name"].as_str()).unwrap_or("").into(),
            color: calendar::color_for(cals, &cal),
            form: task_form(Some(master)), repeat_text: task_repeat_text(master),
            depth: 0, parent_title: String::new(),
        }
    }).collect();
    (nest_tasks(rows), counts)
}

/// A date at the end of a quick task's title (Bulwark parseTaskDue): "today", "tomorrow", a
/// weekday ("fri", "friday": the next one), "next week", "in 3 days" or 2026-11-20. Returns the
/// title without it and the date.
pub fn parse_task_due(text: &str, today: NaiveDate) -> Option<(String, NaiveDate)> {
    let t = text.trim();
    let lower = t.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    if words.len() < 2 { return None; }
    let keep = |n: usize| -> String {
        let all: Vec<&str> = t.split_whitespace().collect();
        let mut s = all[..all.len() - n].join(" ");
        for w in [" by", " due", " on"] { if s.to_lowercase().ends_with(w) && s.len() > w.len() { s.truncate(s.len() - w.len()); } }
        s.trim().to_string()
    };
    let last = *words.last()?;
    if words.len() >= 3 && words[words.len() - 3] == "in" && (last == "days" || last == "day") {
        let n: i64 = words[words.len() - 2].parse().ok()?;
        return Some((keep(3), today + Duration::days(n)));
    }
    if words.len() >= 3 && words[words.len() - 2] == "next" && last == "week" { return Some((keep(2), today + Duration::days(7))); }
    if let Ok(d) = NaiveDate::parse_from_str(last, "%Y-%m-%d") { return Some((keep(1), d)); }
    match last {
        "today" | "tonight" => return Some((keep(1), today)),
        "tomorrow" => return Some((keep(1), today + Duration::days(1))),
        _ => {}
    }
    let days = [("mon", Weekday::Mon), ("tue", Weekday::Tue), ("wed", Weekday::Wed), ("thu", Weekday::Thu), ("fri", Weekday::Fri), ("sat", Weekday::Sat), ("sun", Weekday::Sun)];
    let full = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    let wd = days.iter().find(|(s, _)| last == *s || last == format!("{s}.") || full.iter().any(|f| f.starts_with(*s) && *f == last)).map(|(_, w)| *w)?;
    let ahead = (wd.num_days_from_monday() as i64 - today.weekday().num_days_from_monday() as i64).rem_euclid(7);
    Some((keep(1), today + Duration::days(if ahead == 0 { 7 } else { ahead })))
}

/// The "Due Fri, Nov 20" hint under the quick-task field (empty without a date).
pub fn quick_due_label(t: &str, today: NaiveDate) -> String {
    parse_task_due(t, today).map(|(_, d)| format!("Due {}", crate::cal_fmt::DateFmt::current().day(d))).unwrap_or_default()
}

/// A quick task's title and due date (YYYY-MM-DD, or empty); `None` for an empty title.
pub fn quick_task(t: &str, today: NaiveDate) -> Option<(String, String)> {
    let (title, due) = match parse_task_due(t, today) { Some((t, d)) => (t, d.format("%Y-%m-%d").to_string()), None => (t.trim().to_string(), String::new()) };
    (!title.is_empty()).then_some((title, due))
}

const TASK_ALERT_MIN: [i64; 7] = [-1, 0, 5, 15, 30, 60, 1440];
/// The reminder choices of the task editor, by [`TaskForm::alert`] (Bulwark task-modal).
pub const TASK_ALERTS: [&str; 7] = ["None", "When due", "5 minutes before", "15 minutes before", "30 minutes before", "1 hour before", "1 day before"];
/// [`TaskForm::alert`] of a first reminder the choices can't show (another offset, a set time):
/// kept as it is until another choice is made.
pub const TASK_ALERT_CUSTOM: i32 = 7;

/// The lists a task can go in: the user's own calendars, not subscriptions (`subs`).
pub fn own_lists<'a>(cals: &'a [Value], subs: &[String]) -> Vec<&'a Value> {
    cals.iter().filter(|c| c["_shared"] != true && !subs.iter().any(|s| c["id"] == s.as_str())).collect()
}

/// What the task editor shows for a task (the inverse of [`task_fields`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskForm {
    pub title: String,
    pub notes: String,
    /// The stored task carries `descriptionContentType` (so editing notes writes `text/plain`).
    pub has_description_type: bool,
    pub due_date: String,
    pub has_time: bool,
    pub due_time: String,
    /// 0 none, 1 high, 2 medium, 3 low
    pub priority: i32,
    /// 0 needs action, 1 in process, 2 completed, 3 cancelled
    pub progress: i32,
    /// 0 none, 1 daily, 2 weekly, 3 monthly, 4 yearly, 5 a custom rule
    pub repeat: i32,
    /// The custom rule (with `repeat` 5): written when it differs from the one read.
    pub rule: Option<Rule>,
    /// index into the reminder choices (0 none), [`TASK_ALERT_CUSTOM`] one they can't show
    pub alert: i32,
    /// The alerts the task carried when read (the editor changes the first one and keeps the
    /// others, Bulwark #504), and whether they were the calendar's defaults.
    pub alerts: Value,
    pub default_alerts: bool,
    /// The task's start and due as read (a series repeats from its start; one anchored at the
    /// due date moves with it).
    pub start: String,
    pub due_raw: String,
    /// The steps (a checklist): title and done.
    pub steps: Vec<(String, bool)>,
    /// The task list (calendar id, namespaced).
    pub list: String,
    /// The task's uid, and the uid of the task it is a subtask of (empty: none), from its
    /// `relatedTo` (Bulwark task-subtasks.ts).
    pub uid: String,
    pub parent: String,
    /// The `relatedTo` as read: a new parent replaces only the parent link, other apps' links stay.
    pub related: Value,
}

/// The uid of a task's parent task (Bulwark taskParentUid, #1048): a relation marked `parent`,
/// or a bare one (RFC 5545 RELATED-TO defaults to PARENT; tasks.org writes it so).
pub fn task_parent_uid(t: &Value) -> String {
    let own = t["uid"].as_str().unwrap_or("");
    t["relatedTo"].as_object().and_then(|m| m.iter().find(|(uid, r)| {
        if uid.is_empty() || uid.as_str() == own { return false; }
        let kinds: Vec<&String> = r["relation"].as_object().map(|k| k.iter().filter(|(_, on)| **on == true).map(|(k, _)| k).collect()).unwrap_or_default();
        kinds.is_empty() || kinds.iter().any(|k| k.as_str() == "parent")
    }).map(|(uid, _)| uid.clone())).unwrap_or_default()
}

/// The `relatedTo` of a task whose parent becomes `parent` (empty: none): the old parent link
/// goes, other links stay (Bulwark subtaskRelatedTo for the new one). Null when nothing is left.
pub fn related_with_parent(related: &Value, old_parent: &str, parent: &str) -> Value {
    let mut m = related.as_object().cloned().unwrap_or_default();
    if !old_parent.is_empty() { m.remove(old_parent); }
    if !parent.is_empty() { m.insert(parent.into(), json!({"@type": "Relation", "relation": {"parent": true}})); }
    if m.is_empty() { Value::Null } else { Value::Object(m) }
}

// A uid names a task within one account (Bulwark familyKey).
fn family_key(list: &str, uid: &str) -> (Option<String>, String) { (calendar::split_ns(list).0, uid.to_string()) }

/// The rows with each subtask right under its parent, siblings in the order they had (Bulwark
/// nestTasks): a subtask whose parent is not listed (filtered out, deleted, another account), or
/// one in a loop of parents, is at the top level.
pub fn nest_tasks(rows: Vec<TaskItem>) -> Vec<TaskItem> {
    use std::collections::HashMap;
    let mut by_uid: HashMap<(Option<String>, String), usize> = HashMap::new();
    for (i, t) in rows.iter().enumerate() { if !t.form.uid.is_empty() { by_uid.entry(family_key(&t.form.list, &t.form.uid)).or_insert(i); } }
    let mut parent_of: Vec<Option<usize>> = rows.iter().enumerate().map(|(i, t)| {
        if t.form.parent.is_empty() { return None; }
        by_uid.get(&family_key(&t.form.list, &t.form.parent)).copied().filter(|p| *p != i)
    }).collect();
    let in_loop = |parent_of: &Vec<Option<usize>>, i: usize| {
        let mut seen = vec![i];
        let mut up = parent_of[i];
        while let Some(u) = up { if seen.contains(&u) { return true; } seen.push(u); up = parent_of[u]; }
        false
    };
    let looped: Vec<usize> = (0..rows.len()).filter(|&i| parent_of[i].is_some() && in_loop(&parent_of, i)).collect();
    for i in looped { parent_of[i] = None; }
    let mut children: Vec<Vec<usize>> = vec![vec![]; rows.len()];
    for (i, p) in parent_of.iter().enumerate() { if let Some(p) = p { children[*p].push(i); } }
    let mut order: Vec<(usize, i32, Option<usize>)> = Vec::with_capacity(rows.len());
    let mut done = vec![false; rows.len()];
    fn visit(i: usize, depth: i32, parent: Option<usize>, children: &[Vec<usize>], done: &mut [bool], order: &mut Vec<(usize, i32, Option<usize>)>) {
        if done[i] { return; }
        done[i] = true;
        order.push((i, depth, parent));
        for &c in &children[i] { visit(c, depth + 1, Some(i), children, done, order); }
    }
    for i in 0..rows.len() { if parent_of[i].is_none() { visit(i, 0, None, &children, &mut done, &mut order); } }
    let titles: Vec<String> = rows.iter().map(|t| t.title.clone()).collect();
    let mut slots: Vec<Option<TaskItem>> = rows.into_iter().map(Some).collect();
    order.into_iter().filter_map(|(i, depth, parent)| {
        let mut t = slots[i].take()?;
        t.depth = depth;
        t.parent_title = parent.map(|p| titles[p].clone()).unwrap_or_default();
        Some(t)
    }).collect()
}

/// One task of every loaded list (hidden or filtered out too), for the parent links: its id,
/// uid, parent uid, list and title.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskLink { pub id: String, pub uid: String, pub parent: String, pub list: String, pub title: String }

/// The links of all tasks in `events`.
pub fn task_links(events: &[Value]) -> Vec<TaskLink> {
    events.iter().filter(|e| calendar::is_task(e)).map(|t| TaskLink {
        id: t["id"].as_str().unwrap_or("").into(), uid: t["uid"].as_str().unwrap_or("").into(), parent: task_parent_uid(t),
        list: calendar::first_calendar(t), title: t["title"].as_str().filter(|x| !x.is_empty()).unwrap_or("(untitled task)").into(),
    }).collect()
}

/// The title of the task `uid` names for a task in `list` (same account), empty if it is not loaded.
pub fn linked_title(links: &[TaskLink], list: &str, uid: &str) -> String {
    if uid.is_empty() { return String::new(); }
    let acc = calendar::split_ns(list).0;
    links.iter().find(|l| l.uid == uid && calendar::split_ns(&l.list).0 == acc).map(|l| l.title.clone()).unwrap_or_default()
}

/// The tasks task `id` can be made a subtask of (uid, title), among all tasks (`links`): those in
/// its own list, not itself and not one of its own subtasks at any depth, wherever they are
/// listed (no loop of parents).
pub fn parent_choices(links: &[TaskLink], id: &str) -> Vec<(String, String)> {
    let Some(me) = links.iter().find(|t| t.id == id) else { return vec![] };
    let acc = calendar::split_ns(&me.list).0;
    let family: Vec<&TaskLink> = links.iter().filter(|t| calendar::split_ns(&t.list).0 == acc).collect();
    let mut below: Vec<String> = vec![me.uid.clone()];
    loop {
        let more: Vec<String> = family.iter().filter(|t| below.contains(&t.parent) && !below.contains(&t.uid)).map(|t| t.uid.clone()).collect();
        if more.is_empty() { break; }
        below.extend(more);
    }
    family.iter().filter(|t| t.list == me.list && !t.uid.is_empty() && !below.contains(&t.uid)).map(|t| (t.uid.clone(), t.title.clone())).collect()
}

/// Where each listed task goes (its group by `group_of`, and the depth it is drawn at): a subtask
/// stays under its parent only in the parent's own group; one in another group (an open subtask
/// of a done task) is at the top level of its own.
pub fn task_groups(items: &[TaskItem], group_of: impl Fn(&TaskItem) -> usize) -> Vec<(usize, i32)> {
    let mut out: Vec<(usize, i32)> = Vec::with_capacity(items.len());
    // the shown (group, depth) of the last row at each nesting depth
    let mut at: Vec<(usize, i32)> = vec![];
    for t in items {
        let g = group_of(t);
        let d = t.depth.max(0) as usize;
        let shown = match d.checked_sub(1).and_then(|p| at.get(p)) {
            Some(&(pg, pd)) if pg == g => (g, pd + 1),
            _ => (g, 0),
        };
        at.truncate(d);
        at.push(shown);
        out.push(shown);
    }
    out
}

/// A new subtask of `parent` (Bulwark task-modal with parentTask): titled `title`, in its parent's
/// list, linked by `relatedTo`. Returns the list and the task.
pub fn new_subtask(parent: &Value, title: &str) -> Result<(String, Value), String> {
    let uid = parent["uid"].as_str().filter(|u| !u.is_empty()).ok_or("That task has no uid to link a subtask to.")?;
    let mut t = calendar::new_task(title, "").ok_or("The subtask has no title.")?;
    t["relatedTo"] = related_with_parent(&Value::Null, "", uid);
    Ok((calendar::first_calendar(parent), t))
}

/// The steps a task carries (`checklist`: title and done each).
pub fn task_steps(t: &Value) -> Vec<(String, bool)> {
    t["checklist"].as_array().map(|a| a.iter().filter_map(|s| Some((s["title"].as_str()?.to_string(), s["done"] == true))).collect()).unwrap_or_default()
}

/// The editor's fields of a task (`None`: a new one).
pub fn task_form(t: Option<&Value>) -> TaskForm {
    let Some(t) = t else { return TaskForm { due_time: "09:00".into(), ..Default::default() } };
    let due = t["due"].as_str().and_then(parse_local);
    let timed = due.is_some() && t["showWithoutTime"] != true && due.is_some_and(|d| d.time() != NaiveTime::MIN || t["showWithoutTime"] == false);
    let first = t["alerts"].as_object().and_then(|m| m.values().next());
    let alert = first.map(|a| {
        // the choices are before the due date: one before a start the task has is another
        let due_relative = a["trigger"]["relativeTo"] == "end" || !t["start"].is_string();
        let ms = (a["trigger"]["@type"] != "AbsoluteTrigger" && due_relative).then(|| a["trigger"]["offset"].as_str().and_then(crate::reminders::offset_ms)).flatten();
        ms.and_then(|ms| TASK_ALERT_MIN.iter().position(|m| *m >= 0 && *m * 60_000 == -ms)).map_or(TASK_ALERT_CUSTOM, |i| i as i32)
    });
    TaskForm {
        title: t["title"].as_str().unwrap_or("").into(),
        notes: crate::cal_editor::description_text(t),
        has_description_type: t["descriptionContentType"].is_string(),
        due_date: due.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
        has_time: timed,
        due_time: due.filter(|_| timed).map(|d| d.format("%H:%M").to_string()).unwrap_or_else(|| "09:00".into()),
        priority: priority_level(t["priority"].as_i64().unwrap_or(0)),
        progress: match t["progress"].as_str() { Some("in-process") => 1, Some("completed") => 2, Some("cancelled") => 3, _ => 0 },
        repeat: match t["recurrenceRules"].as_array().and_then(|a| a.first()).map(Rule::parse) {
            None => 0,
            Some(r) if r.is_simple() => match r.freq.as_str() { "daily" => 1, "weekly" => 2, "monthly" => 3, _ => 4 },
            Some(_) => 5,
        },
        rule: t["recurrenceRules"].as_array().and_then(|a| a.first()).map(Rule::parse).filter(|r| !r.is_simple()),
        alert: alert.unwrap_or(0),
        alerts: t["alerts"].as_object().filter(|m| !m.is_empty()).map_or(Value::Null, |m| Value::Object(m.clone())),
        default_alerts: t["useDefaultAlerts"] == true,
        start: t["start"].as_str().unwrap_or("").into(),
        due_raw: t["due"].as_str().unwrap_or("").into(),
        steps: task_steps(t),
        list: calendar::first_calendar(t),
        uid: t["uid"].as_str().unwrap_or("").into(),
        parent: task_parent_uid(t),
        related: t["relatedTo"].as_object().filter(|m| !m.is_empty()).map_or(Value::Null, |m| Value::Object(m.clone())),
    }
}

/// How a custom repeat of a task reads ("Every 2 weeks on Mon"), empty for none or a plain one.
pub fn task_repeat_text(t: &Value) -> String {
    t["recurrenceRules"].as_array().and_then(|a| a.first()).map(Rule::parse).filter(|r| !r.is_simple()).map(|r| r.summary()).unwrap_or_default()
}

/// What changed between two states of the task editor, as an update: only the fields that differ
/// (a custom repeat the person did not touch stays on the server), the steps as `checklist`, a
/// moved task as `calendarIds` (still namespaced: the writer takes the account off).
pub fn task_patch(old: &TaskForm, new: &TaskForm, tz: &str) -> Map<String, Value> {
    let fields = |f: &TaskForm| task_fields(&f.title, &f.notes, &f.due_date, f.has_time.then_some(f.due_time.as_str()), f.priority, f.progress, f.repeat, f.alert, tz).unwrap_or_default();
    let (a, mut b) = (fields(old), fields(new));
    b.retain(|k, v| a.get(k) != Some(v));
    if b.contains_key("description") && old.has_description_type {
        b.insert("descriptionContentType".into(), json!("text/plain"));
    }
    if new.title.trim().is_empty() { b.remove("title"); }
    if new.steps != old.steps {
        b.insert("checklist".into(), if new.steps.is_empty() { Value::Null } else { Value::Array(new.steps.iter().map(|(t, d)| json!({"title": t, "done": d})).collect()) });
    }
    if new.list != old.list && !new.list.is_empty() { b.insert("calendarIds".into(), json!({ new.list.clone(): true })); }
    if new.parent != old.parent && new.parent != old.uid { b.insert("relatedTo".into(), related_with_parent(&old.related, &old.parent, &new.parent)); }
    // a custom rule made or changed in the dialog (Bulwark task-modal: recurrenceRules = [customRule])
    // (a series repeats from its due date or start: without either nothing is written, Bulwark task-modal)
    if let (5, Some(r), false) = (new.repeat, new.rule.as_ref(), new.due_date.trim().is_empty() && old.start.is_empty()) {
        if old.repeat != 5 || old.rule.as_ref() != Some(r) { b.insert("recurrenceRules".into(), json!([r.to_json()])); }
    }
    // Never takes the occurrences' changes off with the rule
    if b.get("recurrenceRules").is_some_and(Value::is_null) { b.insert("recurrenceOverrides".into(), Value::Null); }
    // a series repeats from its start: a task that becomes one gets its due date as start, and
    // a start at the due date moves with it (Bulwark task-modal)
    let new_due = fields(new).get("due").cloned().filter(Value::is_string);
    if let Some(d) = new_due {
        let now_repeats = new.repeat != 0;
        if (now_repeats && old.repeat == 0 && old.start.is_empty()) || (!old.start.is_empty() && old.start == old.due_raw && b.contains_key("due")) {
            b.insert("start".into(), d);
        }
    }
    if let (Some(edited), Some(had)) = (b.get("alerts").cloned(), old.alerts.as_object()) {
        // the choice changes the first alert (the one shown); the others stay (Bulwark #504);
        // a cleared due date takes them all off (nothing to be relative to)
        let mut merged: Vec<(String, Value)> = had.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        match edited.as_object().and_then(|m| m.values().next()).cloned() {
            Some(a) => merged[0].1 = a,
            None if new.due_date.trim().is_empty() => merged.clear(),
            None => { merged.remove(0); }
        }
        // the calendar's defaults become the task's own, under ids Stalwart does not drop
        if old.default_alerts {
            b.insert("useDefaultAlerts".into(), json!(false));
            for (i, kv) in merged.iter_mut().enumerate() { kv.0 = format!("own-{}", i + 1); }
        }
        b.insert("alerts".into(), if merged.is_empty() { Value::Null } else { Value::Object(merged.into_iter().collect()) });
    } else if old.default_alerts && b.contains_key("alerts") {
        b.insert("useDefaultAlerts".into(), json!(false));
    }
    b
}

/// The task the editor holds, as JSCalendar Task fields (null clears on an edit).
pub fn task_fields(title: &str, notes: &str, due: &str, time: Option<&str>, priority: i32, progress: i32, repeat: i32, alert: i32, tz: &str) -> Result<Map<String, Value>, String> {
    let mut m = Map::new();
    m.insert("title".into(), json!(title.trim()));
    m.insert("description".into(), json!(notes.trim()));
    let due = due.trim();
    if due.is_empty() {
        m.insert("due".into(), Value::Null);
    } else {
        let d = NaiveDate::parse_from_str(due, "%Y-%m-%d").map_err(|_| "Use YYYY-MM-DD for the due date.")?;
        match time {
            Some(t) => {
                let t = NaiveTime::parse_from_str(t.trim(), "%H:%M").map_err(|_| "Use HH:MM for the time.")?;
                m.insert("due".into(), json!(recurrence::fmt_local(d.and_time(t))));
                m.insert("timeZone".into(), json!(tz));
                m.insert("showWithoutTime".into(), json!(false));
            }
            None => {
                m.insert("due".into(), json!(recurrence::fmt_local(d.and_hms_opt(0, 0, 0).unwrap())));
                m.insert("timeZone".into(), Value::Null);
                m.insert("showWithoutTime".into(), json!(true));
            }
        }
    }
    m.insert("priority".into(), json!([0, 1, 5, 9][priority.clamp(0, 3) as usize]));
    m.insert("progress".into(), json!(["needs-action", "in-process", "completed", "cancelled"][progress.clamp(0, 3) as usize]));
    // 5 is a custom rule the editor does not hold: it stays out
    if repeat != 5 { m.insert("recurrenceRules".into(), match repeat { 1..=4 => json!([Rule::simple(["daily", "weekly", "monthly", "yearly"][repeat as usize - 1]).to_json()]), _ => Value::Null }); }
    // a reminder the choices can't show stays as it is
    if alert == TASK_ALERT_CUSTOM && !due.is_empty() { return Ok(m); }
    let mins = TASK_ALERT_MIN[alert.clamp(0, 6) as usize];
    m.insert("alerts".into(), if mins < 0 || due.is_empty() { Value::Null } else {
        json!({"alert1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": if mins == 0 { "PT0S".to_string() } else { format!("-PT{mins}M") }, "relativeTo": "end"}, "action": "display"}})
    });
    Ok(m)
}

/// Save the task editor's `fields` (from [`task_fields`]) into list `list` (namespaced calendar
/// id): a new task when `id` is empty, else an update of task `id`. Blocking.
pub fn save_task(c: &Client, id: &str, list: &str, fields: Map<String, Value>) -> Result<(), String> {
    if id.is_empty() {
        let mut t = Value::Object(fields);
        t["@type"] = json!("Task");
        t["uid"] = json!(calendar::new_uid());
        if t["recurrenceRules"].is_array() && t["due"].is_string() { t["start"] = t["due"].clone(); }
        if let Some(o) = t.as_object_mut() { o.retain(|_, v| !v.is_null()); }
        return calendar::create_in(c, list, t);
    }
    let mut f = fields;
    let (_, raw) = calendar::split_ns(list);
    f.insert("calendarIds".into(), json!({ raw: true }));
    calendar::set_call(c, "CalendarEvent/set", json!({"update": {id: Value::Object(f)}}))
}

// ---------------- import (.ics) ----------------

/// The fields an imported or subscribed event keeps (Bulwark importEventsUnhooked): no ids, the
/// target calendar, a zero duration where the file had none, participants cleaned up.
pub fn sanitize_import(src: &Value, cal: &str) -> Value { import_event(src, cal, true) }

/// Whether an event carries its own alerts (VALARM in the file): in the event or in an override
/// of one occurrence.
pub fn has_alerts(e: &Value) -> bool {
    e["alerts"].as_object().is_some_and(|a| !a.is_empty())
        || e["recurrenceOverrides"].as_object().is_some_and(|o| o.values().any(|p| p.as_object().is_some_and(|p| p.iter().any(|(k, v)| is_alert_key(k) && !is_removal(v)))))
}

/// A null (or empty) alerts value in an override takes reminders away: not a reminder of its own.
fn is_removal(v: &Value) -> bool { v.is_null() || v.as_object().is_some_and(|o| o.is_empty()) }

fn is_alert_key(k: &str) -> bool { k == "alerts" || k.starts_with("alerts/") }

/// The same event without its alerts, nor those of its overrides, and no calendar defaults in
/// their place.
fn drop_alerts(d: &mut Map<String, Value>) {
    d.remove("alerts");
    if let Some(o) = d.get_mut("recurrenceOverrides").and_then(Value::as_object_mut) {
        for p in o.values_mut() { if let Some(p) = p.as_object_mut() { p.retain(|k, _| !is_alert_key(k)); } }
    }
    d.insert("useDefaultAlerts".into(), json!(false));
}

/// `sanitize_import`, keeping the file's alerts or not (the choice of the import dialog; Bulwark
/// `importEventsUnhooked` always keeps them: its dialog has no such choice and keeping is the default here).
pub fn import_event(src: &Value, cal: &str, keep_alerts: bool) -> Value {
    const KEEP: [&str; 25] = ["@type", "uid", "title", "description", "descriptionContentType", "start", "timeZone", "showWithoutTime", "status", "freeBusyStatus",
        "privacy", "color", "keywords", "categories", "locale", "locations", "virtualLocations", "links", "recurrenceRules", "recurrenceOverrides",
        "recurrenceRule", "excludedRecurrenceRules", "alerts", "due", "progress"];
    let mut d = Map::new();
    for k in KEEP { if let Some(v) = src.get(k).filter(|v| !v.is_null()) { d.insert(k.into(), v.clone()); } }
    let all_day = src["showWithoutTime"] == true;
    let dur = src["duration"].as_str().map(String::from);
    if src["@type"] != "Task" {
        d.insert("duration".into(), json!(match (all_day, dur) {
            (true, Some(x)) if recurrence::duration_secs(&x).unwrap_or(0) >= 86400 => x,
            (true, _) => "P1D".into(),
            (false, Some(x)) => x,
            (false, None) => "PT0S".into(),
        }));
    }
    if all_day { d.remove("timeZone"); }
    if let Some(o) = src["organizerCalendarAddress"].as_str().or(src["replyTo"]["imip"].as_str()) { d.insert("organizerCalendarAddress".into(), json!(o)); }
    if let Some(ps) = src["participants"].as_object() {
        const P: [&str; 14] = ["name", "email", "description", "kind", "roles", "participationStatus", "participationComment", "expectReply",
            "scheduleAgent", "scheduleForceSend", "scheduleId", "delegatedTo", "delegatedFrom", "memberOf"];
        let mut out = Map::new();
        for (k, p) in ps {
            let mut q = Map::new();
            q.insert("@type".into(), json!("Participant"));
            for f in P { if let Some(v) = p.get(f).filter(|v| !v.is_null()) { q.insert(f.into(), v.clone()); } }
            if let Some(a) = p["calendarAddress"].as_str().or(p["sendTo"]["imip"].as_str()) { q.insert("calendarAddress".into(), json!(a)); }
            out.insert(k.clone(), Value::Object(q));
        }
        d.insert("participants".into(), Value::Object(out));
    }
    if !d.contains_key("@type") { d.insert("@type".into(), json!("Event")); }
    if !keep_alerts { drop_alerts(&mut d); }
    d.insert("calendarIds".into(), json!({ cal: true }));
    let mut out = Value::Object(d);
    normalize_utc_start(&mut out);
    out
}

fn is_utc_zone(z: &str) -> bool { z.eq_ignore_ascii_case("etc/utc") || z.eq_ignore_ascii_case("utc") }

/// Treat a timed `start` ending in `Z` without a zone as UTC (`LocalDateTime` + `Etc/UTC`),
/// converting into an explicit valid `timeZone` when one is already set (bulwarkmail/desktop#14).
/// Floating times (no `Z`, no zone) and all-day events stay untouched.
pub fn normalize_utc_start(e: &mut Value) {
    if e["showWithoutTime"] == true { return; }
    let Some(raw) = e["start"].as_str().map(str::trim) else { return };
    if !raw.ends_with(['Z', 'z']) { return; }
    let Some(utc_wall) = parse_local(raw) else { return };
    let explicit = e["timeZone"].as_str().map(str::trim).filter(|z| !z.is_empty() && recurrence::tz_of(z).is_some()).map(String::from);
    match explicit {
        Some(z) => {
            let tz = recurrence::tz_of(&z).unwrap();
            let local = chrono::TimeZone::from_utc_datetime(&chrono::Utc, &utc_wall).with_timezone(&tz).naive_local();
            e["start"] = json!(recurrence::fmt_local(local));
        }
        None => {
            e["start"] = json!(recurrence::fmt_local(utc_wall));
            e["timeZone"] = json!("Etc/UTC");
        }
    }
}

/// Parse an RFC 5545 UTC timestamp (`YYYYMMDDTHHMMSSZ`) into `(LocalDateTime, unix_secs)`.
fn parse_ics_utc_stamp(raw: &str) -> Option<(String, i64)> {
    let s = raw.trim();
    if s.len() != 16 || !s.ends_with(['Z', 'z']) || s.as_bytes()[8] != b'T' { return None; }
    let dt = chrono::NaiveDateTime::parse_from_str(&s[..15], "%Y%m%dT%H%M%S").ok()?;
    Some((recurrence::fmt_local(dt), dt.and_utc().timestamp()))
}

fn ics_has_param(params: &str, name: &str, expected: Option<&str>) -> bool {
    if params.is_empty() { return false; }
    let mut parts = Vec::new();
    let (mut start, mut in_quotes) = (0, false);
    for (i, ch) in params.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => { parts.push(&params[start..i]); start = i + 1; }
            _ => {}
        }
    }
    parts.push(&params[start..]);
    parts.into_iter().any(|part| {
        let Some((k, v)) = part.split_once('=') else { return false };
        if !k.trim().eq_ignore_ascii_case(name) { return false; }
        match expected {
            None => true,
            Some(want) => v.trim().trim_matches('"').eq_ignore_ascii_case(want),
        }
    })
}

fn split_ics_line(line: &str) -> Option<(&str, &str, &str)> {
    let mut in_quotes = false;
    let colon = line.char_indices().find_map(|(i, ch)| {
        if ch == '"' { in_quotes = !in_quotes; None } else if ch == ':' && !in_quotes { Some(i) } else { None }
    })?;
    if colon == 0 { return None; }
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let (name, params) = head.split_once(';').unwrap_or((head, ""));
    Some((name.trim(), params, value))
}

/// Reconcile master VEVENTs whose raw `.ics` `DTSTART` used UTC (`...Z`) against what
/// `CalendarEvent/parse` returned, so a server that drops `Z` or tags `X-WR-TIMEZONE` still
/// produces a UTC timed event (bulwarkmail/desktop#14). Named `TZID`, `VALUE=DATE` and floating
/// events stay untouched.
pub fn reconcile_ics_utc_times(events: &mut [Value], ics_text: &str) {
    if events.is_empty() || !ics_text.to_ascii_uppercase().contains("BEGIN:VEVENT") { return; }
    // RFC 5545 §3.1 line unfolding.
    let mut unfolded = Vec::<String>::new();
    for raw in ics_text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = line.strip_prefix([' ', '\t']) {
            if let Some(prev) = unfolded.last_mut() { prev.push_str(rest); continue; }
        }
        unfolded.push(line.to_string());
    }
    let mut by_uid: std::collections::HashMap<String, (String, Option<String>)> = std::collections::HashMap::new();
    let mut ambiguous = std::collections::HashSet::<String>::new();
    let mut total_masters = 0usize;
    let mut single_fallback: Option<(String, Option<String>)> = None;
    let mut stack = Vec::<String>::new();
    let (mut in_master, mut uid, mut has_rid, mut dt_start, mut dt_end) = (false, None::<String>, false, None::<(String, i64)>, None::<(String, i64)>);
    for line in &unfolded {
        let Some((name, params, value)) = split_ics_line(line) else { continue };
        if name.eq_ignore_ascii_case("BEGIN") {
            let comp = value.trim().to_ascii_uppercase();
            stack.push(comp.clone());
            if comp == "VEVENT" && stack.len() == 2 && stack[0] == "VCALENDAR" {
                in_master = true; uid = None; has_rid = false; dt_start = None; dt_end = None;
            }
            continue;
        }
        if name.eq_ignore_ascii_case("END") {
            let comp = value.trim().to_ascii_uppercase();
            if in_master && comp == "VEVENT" && stack.len() == 2 && stack[1] == "VEVENT" {
                if !has_rid {
                    total_masters += 1;
                    if let Some((start_local, start_s)) = dt_start.take() {
                        let dur = dt_end.take().filter(|(_, e)| *e >= start_s)
                            .map(|(_, e)| recurrence::elapsed_duration_string(e - start_s));
                        let timing = (start_local, dur);
                        if let Some(u) = uid.take() {
                            if by_uid.get(&u).is_some_and(|prev| prev != &timing) {
                                ambiguous.insert(u.clone());
                                by_uid.remove(&u);
                            } else if !ambiguous.contains(&u) {
                                by_uid.insert(u, timing);
                            }
                        } else {
                            single_fallback = Some(timing);
                        }
                    }
                }
                in_master = false; uid = None; has_rid = false; dt_start = None; dt_end = None;
            }
            stack.pop();
            continue;
        }
        if !in_master || stack.len() != 2 { continue; }
        if name.eq_ignore_ascii_case("UID") {
            uid = Some(value.replace("\\\\", "\\").replace("\\,", ",").replace("\\;", ";").trim().to_string());
        } else if name.eq_ignore_ascii_case("RECURRENCE-ID") {
            has_rid = true;
        } else if name.eq_ignore_ascii_case("DTSTART") {
            if !ics_has_param(params, "TZID", None) && !ics_has_param(params, "VALUE", Some("DATE")) {
                dt_start = parse_ics_utc_stamp(value);
            }
        } else if name.eq_ignore_ascii_case("DTEND") {
            if !ics_has_param(params, "TZID", None) && !ics_has_param(params, "VALUE", Some("DATE")) {
                dt_end = parse_ics_utc_stamp(value);
            }
        }
    }
    let fallback = (total_masters == 1).then_some(single_fallback).flatten();
    if by_uid.is_empty() && fallback.is_none() { return; }
    let single = events.len() == 1;
    for ev in events.iter_mut() {
        if ev["recurrenceId"].is_string() { continue; }
        let timing = ev["uid"].as_str().and_then(|u| by_uid.get(u))
            .or_else(|| (ev["uid"].as_str().is_none_or(str::is_empty) && single).then_some(fallback.as_ref()).flatten());
        let Some((start, dur)) = timing else { continue };
        ev["start"] = json!(start);
        if !ev["timeZone"].as_str().is_some_and(is_utc_zone) { ev["timeZone"] = json!("Etc/UTC"); }
        if ev["showWithoutTime"] == true { ev["showWithoutTime"] = json!(false); }
        if ev["duration"].as_str().is_none_or(str::is_empty) {
            if let Some(d) = dur { ev["duration"] = json!(d); }
        }
    }
}

/// Upload an iCalendar file and let the server read it (CalendarEvent/parse).
pub fn parse_ics(c: &Client, data: Vec<u8>) -> Result<Vec<Value>, String> {
    let raw = String::from_utf8_lossy(&data).into_owned();
    let acc = c.account_for(CAL);
    let (blob, _) = c.upload_to(&acc, data, "text/calendar")?;
    let r = c.call(json!([["CalendarEvent/parse", {"accountId": acc, "blobIds": [blob]}, "p"]]))?;
    let mut events = parsed_calendar(method_body(&r, "CalendarEvent/parse")?, &blob)?;
    reconcile_ics_utc_times(&mut events, &raw);
    Ok(events)
}

/// Let the server read an iCalendar file it already holds in account `acc` (a mail attachment,
/// a file in Files, a shared account's): its events and tasks, as `parse_ics` returns them. Err
/// when the server did not find or could not read the blob, or returned nothing for it (the
/// caller then shows the file's text); the result may be one object or a list.
pub fn parse_ics_blob(c: &Client, acc: &str, blob: &str) -> Result<Vec<Value>, String> {
    let r = c.call(json!([["CalendarEvent/parse", {"accountId": acc, "blobIds": [blob]}, "p"]]))?;
    parsed_blob(method_body(&r, "CalendarEvent/parse")?, blob)
}

fn parsed_blob(response: &Value, blob: &str) -> Result<Vec<Value>, String> {
    let listed = |key: &str| response[key].as_array().is_some_and(|a| a.iter().any(|x| x == blob));
    if listed("notFound") || listed("notParsable") { return Err("The server could not read this calendar.".into()); }
    let parsed = &response["parsed"][blob];
    let items: Vec<&Value> = match parsed {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![parsed],
        _ => return Err("The server returned no calendar for this file.".into()),
    };
    let list = items.into_iter().flat_map(|e| {
        if e["@type"] == "Group" { e["entries"].as_array().map(Vec::as_slice).unwrap_or_default() } else { std::slice::from_ref(e) }
    }).filter(|e| e["@type"] == "Event" || e["@type"] == "Task" || e["start"].is_string());
    validate_calendar(list).map(|items| items.into_iter().cloned().map(|mut e| { normalize_utc_start(&mut e); e }).collect())
}

fn method_body<'a>(responses: &'a [Value], method: &str) -> Result<&'a Value, String> {
    responses.first().filter(|r| r[0] == method).and_then(|r| r.get(1)).filter(|r| r.is_object())
        .ok_or_else(|| format!("The server did not return a {method} result."))
}

fn parsed_calendar(response: &Value, blob: &str) -> Result<Vec<Value>, String> {
    if response["notParsable"].as_array().is_some_and(|a| !a.is_empty()) { return Err("This file isn't a calendar the server can read.".into()); }
    let items = response["parsed"][blob].as_array().or_else(|| response["parsed"].as_object()?.values().next()?.as_array());
    let list = items.into_iter().flatten().flat_map(|e| {
        if e["@type"] == "Group" { e["entries"].as_array().map(Vec::as_slice).unwrap_or_default() } else { std::slice::from_ref(e) }
    }).filter(|e| e["@type"] == "Event" || e["@type"] == "Task" || e["start"].is_string());
    validate_calendar(list).map(|items| items.into_iter().cloned().map(|mut e| { normalize_utc_start(&mut e); e }).collect())
}

const MAX_IMPORT_ITEMS: usize = 20_000;

/// Reject oversized calendars before cloning parsed data or building the preview.
pub fn validate_calendar<'a>(items: impl IntoIterator<Item = &'a Value>) -> Result<Vec<&'a Value>, String> {
    let mut out = Vec::new();
    for e in items {
        if out.len() == MAX_IMPORT_ITEMS { return Err(format!("The calendar contains more than {MAX_IMPORT_ITEMS} items. Split it into smaller calendars.")); }
        let rules = recurrence::rules(e).iter().chain(e["excludedRecurrenceRules"].as_array().into_iter().flatten());
        let overrides = e["recurrenceOverrides"].as_object().map_or(0, Map::len);
        let count = rules.clone().count();
        if count > recurrence::MAX_RULES || overrides > recurrence::MAX_OVERRIDES || rules.into_iter().any(|r| {
            recurrence::SELECTORS.iter().any(|k| r[*k].as_array().is_some_and(|a| a.len() > recurrence::MAX_SELECTOR_ENTRIES))
        }) {
            return Err("A calendar item has too many recurrence rules, selectors or exceptions.".into());
        }
        out.push(e);
    }
    Ok(out)
}

/// The uids of every event the account holds, with their ids and calendars.
fn existing_uids(c: &Client, acc: &str, query: Value) -> Result<Vec<(String, String, Value)>, String> {
    let targeted = query.get("filter").is_some();
    let ids = c.query_all("CalendarEvent/query", acc, query)?;
    let got = c.get_all("CalendarEvent/get", acc, &ids, Some(&json!(["id", "uid", "calendarIds"])))?;
    let events: Vec<_> = got.into_iter().filter_map(|e| Some((e["uid"].as_str()?.to_string(), e["id"].as_str()?.to_string(), e["calendarIds"].clone()))).collect();
    if targeted && events.len() != ids.len() { return Err("The server did not confirm every event returned by the UID lookup.".into()); }
    Ok(events)
}

pub(crate) fn lookup_uids(c: &Client, acc: &str, uids: &[&str]) -> Result<Vec<(String, String, Value)>, String> {
    let mut events = Vec::new();
    for chunk in uids.chunks(50) {
        let conditions: Vec<_> = chunk.iter().map(|uid| json!({"uid": uid})).collect();
        let filter = if conditions.len() == 1 { conditions[0].clone() } else { json!({"operator": "OR", "conditions": conditions}) };
        events.extend(existing_uids(c, acc, json!({"filter": filter}))?);
    }
    Ok(events)
}

pub struct PendingImport {
    pub row: usize,
    pub target: String,
    pub uid: String,
}

/// A matching UID in the original destination confirms the write. A missing UID leaves the
/// outcome open, since the server may still finish the original request after the client timed out.
pub fn confirm_import_results(c: &Client, pending: &[PendingImport]) -> Result<Vec<usize>, String> {
    let mut accounts = std::collections::HashMap::<_, Vec<_>>::new();
    for item in pending {
        let (acc, cal) = calendar::server_ref(c, &item.target);
        accounts.entry(acc).or_default().push((item, cal));
    }
    let mut confirmed = Vec::new();
    for (acc, items) in accounts {
        let mut uids: Vec<_> = items.iter().map(|(item, _)| item.uid.as_str()).collect();
        uids.sort_unstable();
        uids.dedup();
        let mut destinations = std::collections::HashSet::new();
        for (uid, _, calendars) in lookup_uids(c, &acc, &uids)? {
            if let Some(calendars) = calendars.as_object() {
                destinations.extend(calendars.keys().map(|cal| (uid.clone(), cal.clone())));
            }
        }
        confirmed.extend(items.into_iter().filter_map(|(item, cal)| destinations.contains(&(item.uid.clone(), cal)).then_some(item.row)));
    }
    Ok(confirmed)
}

/// Create events in batches of 50. Keep a result for every submitted item in its input order.
fn create_batch(c: &Client, acc: &str, events: Vec<Value>) -> Vec<Result<(), ImportFailure>> {
    let mut results = Vec::with_capacity(events.len());
    for chunk in events.chunks(50.min(c.max_set())) {
        let create: Map<String, Value> = chunk.iter().enumerate().map(|(i, e)| (format!("i{i}"), e.clone())).collect();
        let reply = c.request(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": false, "create": create}, "s"]]));
        let reply = write_reply(&reply, "Create");
        for i in 0..chunk.len() {
            let id = format!("i{i}");
            results.push(reply.as_ref().map_err(Clone::clone).and_then(|r| {
                write_item(r, "notCreated", &id, "Create", r["created"][&id]["id"].is_string())
            }));
        }
    }
    results
}

#[derive(Clone, Debug)]
pub struct ImportFailure {
    pub message: String,
    pub unconfirmed: bool,
}

impl ImportFailure {
    fn new(action: &str, unconfirmed: bool, reason: &str) -> Self {
        let message = if unconfirmed { format!("Waiting for result ({action} not confirmed): {reason}") }
            else { format!("{action} refused: {reason}") };
        Self { message, unconfirmed }
    }
}

fn write_reply<'a>(reply: &'a Result<Vec<Value>, String>, action: &str) -> Result<&'a Value, ImportFailure> {
    let responses = reply.as_ref().map_err(|e| ImportFailure::new(action, true, e))?;
    if let Some(error) = responses.first().filter(|r| r[0] == "error").and_then(|r| r.get(1)).filter(|r| r["type"].is_string()) {
        let unconfirmed = matches!(error["type"].as_str(), Some("serverFail" | "serverPartialFail" | "serverUnavailable"));
        return Err(ImportFailure::new(action, unconfirmed, &crate::jmap::method_error(error)));
    }
    method_body(responses, "CalendarEvent/set").map_err(|e| ImportFailure::new(action, true, &e))
}

fn write_item(body: &Value, refused: &str, id: &str, action: &str, confirmed: bool) -> Result<(), ImportFailure> {
    if let Some(error) = body[refused].get(id).filter(|v| v["type"].is_string()) {
        return Err(ImportFailure::new(action, false, &crate::jmap::set_error(error)));
    }
    confirmed.then_some(()).ok_or_else(|| ImportFailure::new(action, true, "No result for this event."))
}

/// The line that asks whether to keep the file's reminders; empty when no event in it has any.
pub fn alerts_note(list: &[Value]) -> String {
    match list.iter().filter(|e| has_alerts(e)).count() {
        0 => String::new(),
        1 => "1 event in this file has its own reminders.".into(),
        n => format!("{n} events in this file have their own reminders."),
    }
}

#[derive(Default)]
pub struct Imported {
    pub created: usize,
    pub linked: usize,
    pub skipped: usize,
    /// Index in the submitted selection and the reason it could not be imported.
    pub failed: Vec<(usize, ImportFailure)>,
}

/// Import parsed events into calendar `target` (namespaced id), with or without the file's alerts
/// (asked only when the file has some; the answer defaults to keeping them). A uid is unique across
/// calendars on Stalwart: one already in the target is skipped, one in another calendar is linked
/// to the target too, the rest is created. Blocking.
pub fn import_events(c: &Client, target: &str, list: Vec<Value>, keep_alerts: bool) -> Result<Imported, String> {
    import_selection(c, target, list, keep_alerts, false)
}

pub fn import_events_retry(c: &Client, target: &str, list: Vec<Value>, keep_alerts: bool) -> Result<Imported, String> {
    import_selection(c, target, list, keep_alerts, true)
}

fn import_selection(c: &Client, target: &str, list: Vec<Value>, keep_alerts: bool, retry: bool) -> Result<Imported, String> {
    let (acc, raw) = calendar::server_ref(c, target);
    // A retry is only for a confirmed refusal. Look up its current UID before issuing any write.
    let known = if retry {
        let mut uids: Vec<_> = list.iter().filter_map(|e| e["uid"].as_str()).filter(|uid| !uid.is_empty()).collect();
        uids.sort_unstable();
        uids.dedup();
        lookup_uids(c, &acc, &uids)?
    } else { existing_uids(c, &acc, json!({}))? };
    let mut by_uid = std::collections::HashMap::new();
    for (uid, id, calendars) in known {
        if calendars.get(&raw).is_some() { by_uid.insert(uid, (id, calendars)); }
        else { by_uid.entry(uid).or_insert((id, calendars)); }
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Imported::default();
    let (mut new, mut indexes) = (Vec::new(), Vec::new());
    for (i, e) in list.into_iter().enumerate() {
        let uid = e["uid"].as_str().unwrap_or("").to_string();
        if !uid.is_empty() && !seen.insert(uid.clone()) { out.skipped += 1; continue; }
        match by_uid.get(&uid).filter(|_| !uid.is_empty()) {
            Some((_, cals)) if cals.get(&raw).is_some() => out.skipped += 1,
            Some((id, _)) => {
                let path = crate::cal_editor::calendar_membership_path(&raw);
                let reply = c.request(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": false,
                    "update": {id: {path: true}}}, "u"]]));
                let result = write_reply(&reply, "Link").and_then(|r| write_item(r, "notUpdated", id, "Link", r["updated"].get(id).is_some()));
                match result {
                    Ok(()) => out.linked += 1,
                    Err(e) => out.failed.push((i, e)),
                }
            }
            None => { indexes.push(i); new.push(import_event(&e, &raw, keep_alerts)); }
        }
    }
    for (i, result) in indexes.into_iter().zip(create_batch(c, &acc, new)) {
        match result {
            Ok(()) => out.created += 1,
            Err(e) => out.failed.push((i, e)),
        }
    }
    out.failed.sort_by_key(|(i, _)| *i);
    Ok(out)
}

/// "Imported 3 events, added 1 existing, 2 already there."
pub fn import_summary(r: &Imported) -> String {
    let Imported { created, linked, skipped, failed } = r;
    let mut s = format!("Imported {created} event{}", if *created == 1 { "" } else { "s" });
    if *linked > 0 { s += &format!(", added {linked} existing"); }
    if *skipped > 0 { s += &format!(", {skipped} already there"); }
    let unknown = failed.iter().filter(|(_, failure)| failure.unconfirmed).count();
    if failed.len() > unknown { s += &format!(", {} refused", failed.len() - unknown); }
    if unknown > 0 { s += &format!(", {unknown} waiting for result"); }
    format!("{s}.")
}

// ---------------- webcal subscriptions ----------------

const INTERVALS: [i64; 5] = [15, 30, 60, 360, 1440];

pub(crate) fn owner(c: &Client) -> String { c.login_key().to_owned() }

/// Subscriptions of this login (kept in calendar.json, Bulwark ICalSubscription).
pub fn subscriptions(c: &Client) -> Vec<Value> {
    subs_of(&crate::reminders::load_state(), &owner(c))
}

fn subs_of(st: &Value, owner: &str) -> Vec<Value> {
    st["subscriptions"].as_array().cloned().unwrap_or_default().into_iter().filter(|s| s["owner"] == owner).collect()
}

/// Change this login's subscriptions as calendar.json has them now, under its lock (`f` gets
/// them; the other logins' stay as they are). Never from a copy read before a network round:
/// an unsubscribe or an edit in between would be undone.
/// `gen`: the sign-out generation the job started at (`reminders::run_gen`): after a sign-out
/// nothing is written (Err), so the signed-out login's addresses do not come back.
fn update_subscriptions<R>(c: &Client, gen: u64, f: impl FnOnce(&mut Vec<Value>) -> R) -> Result<R, String> {
    let o = owner(c);
    crate::reminders::update_state_while(gen, |st| {
        let (mut mine, mut rest): (Vec<Value>, Vec<Value>) = st["subscriptions"].as_array().cloned().unwrap_or_default().into_iter().partition(|s| s["owner"] == o.as_str());
        let r = f(&mut mine);
        rest.extend(mine);
        st["subscriptions"] = Value::Array(rest);
        r
    })
}

/// The calendars of these subscriptions.
pub fn subscription_calendars(subs: &[Value]) -> Vec<String> {
    subs.iter().filter_map(|x| x["calendarId"].as_str().map(String::from)).collect()
}

/// webcal(s):// is fetched over https.
pub fn normalize_feed_url(url: &str) -> Option<String> {
    let u = url.trim();
    let lower = u.to_lowercase();
    let u = if lower.starts_with("webcals://") { format!("https://{}", &u[10..]) } else if lower.starts_with("webcal://") { format!("https://{}", &u[9..]) } else { u.to_string() };
    (u.starts_with("https://") || u.starts_with("http://")).then_some(u).filter(|x| x.len() > 10 && !x.contains(char::is_whitespace))
}

/// "Updated Nov 20 14:05" under a subscription (empty before its first refresh).
pub fn sub_info(s: &Value) -> String {
    s["lastRefreshed"].as_i64().and_then(chrono::DateTime::from_timestamp_millis)
        .map(|d| format!("Updated {}", crate::cal_fmt::DateFmt::current().stamp(d.with_timezone(&Local).naive_local(), false, false)))
        .unwrap_or_default()
}

pub fn color_hex(c: Color) -> String { format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue()) }

/// The refresh choices of the subscription dialog, in minutes.
pub const SUB_INTERVALS: [i64; 5] = INTERVALS;

/// The warning under the address field for a plain http address (empty otherwise).
pub fn url_warning(text: &str) -> &'static str {
    let plain = normalize_feed_url(text).is_some_and(|x| crate::feed_guard::is_plain_http(&x));
    if plain { crate::feed_guard::PLAIN_HTTP_WARNING } else { "" }
}

/// The feed's events into the subscription calendar: new ones created, gone ones removed,
/// changed ones updated (Bulwark refreshICalSubscription). Returns how many were created.
pub fn refresh_feed(c: &Client, sub: &Value) -> Result<usize, String> {
    let url = normalize_feed_url(sub["url"].as_str().unwrap_or("")).ok_or("This isn't a calendar address.")?;
    let body = fetch_feed(&url)?;
    refresh_feed_bytes(c, sub, &url, body)
}

fn refresh_feed_bytes(c: &Client, sub: &Value, url: &str, body: Vec<u8>) -> Result<usize, String> {
    let cal = sub["calendarId"].as_str().unwrap_or("").to_string();
    let (acc, raw) = calendar::server_ref(c, &cal);
    let mut feed = parse_ics(c, body)?;
    fill_uids(url, &mut feed);
    let ids = c.query_all("CalendarEvent/query", &acc, json!({"filter": {"inCalendar": raw}}))
        .or_else(|_| c.query_all("CalendarEvent/query", &acc, json!({})))?;
    let have: Vec<Value> = c.get_all("CalendarEvent/get", &acc, &ids, None)?.into_iter().filter(|e| e["calendarIds"].get(&raw).is_some()).collect();
    let feed_uids: std::collections::HashSet<String> = feed.iter().filter_map(|e| e["uid"].as_str().map(String::from)).collect();
    // gone from the feed: removed here (or unlinked when the user also keeps it elsewhere)
    let mut destroy = vec![];
    let mut unlink = vec![];
    for e in &have {
        if e["uid"].as_str().is_some_and(|u| feed_uids.contains(u)) { continue; }
        let others = e["calendarIds"].as_object().map(|o| o.keys().filter(|k| **k != raw).count()).unwrap_or(0);
        if others == 0 { destroy.push(e["id"].clone()); } else {
            let path = crate::cal_editor::calendar_membership_path(&raw);
            unlink.push((e["id"].as_str().unwrap_or("").to_string(), json!({path: null})));
        }
    }
    let mut failed: Vec<String> = vec![];
    for chunk in destroy.chunks(c.max_set()) {
        let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "destroy": chunk}, "d"]]))?;
        if let Some(nd) = method_body(&r, "CalendarEvent/set")?["notDestroyed"].as_object() { failed.extend(nd.keys().map(|k| format!("{k}: not removed"))); }
    }
    if !unlink.is_empty() { failed.extend(c.update("CalendarEvent/set", &acc, unlink)?.1); }
    // still in the feed: take what the feed changed
    let mut changes = vec![];
    for f in &feed {
        let Some(uid) = f["uid"].as_str() else { continue };
        let Some(cur) = have.iter().find(|e| e["uid"] == uid && e["calendarIds"].as_object().is_some_and(|o| o.len() == 1)) else { continue };
        let patch = feed_patch(f, cur, &raw);
        if !patch.is_empty() { changes.push((cur["id"].as_str().unwrap_or("").to_string(), Value::Object(patch))); }
    }
    if !changes.is_empty() { failed.extend(c.update("CalendarEvent/set", &acc, changes)?.1); }
    let have_uids: std::collections::HashSet<&str> = have.iter().filter_map(|e| e["uid"].as_str()).collect();
    let mut seen = std::collections::HashSet::new();
    let new: Vec<Value> = feed.iter().filter(|e| e["uid"].as_str().is_none_or(|u| !have_uids.contains(u) && seen.insert(u.to_string()))) .map(|e| sanitize_feed(e, &raw)).collect();
    let want = new.len();
    let results = create_batch(c, &acc, new);
    let made = results.iter().filter(|r| r.is_ok()).count();
    let err = results.into_iter().find_map(Result::err).map(|e| e.message);
    if made < want { failed.push(err.unwrap_or_else(|| format!("{} events not added", want - made))); }
    if !failed.is_empty() { return Err(refresh_error(&failed)); }
    Ok(made)
}

fn feed_patch(incoming: &Value, current: &Value, cal: &str) -> Map<String, Value> {
    const FIELDS: [&str; 10] = ["title", "description", "start", "duration", "timeZone", "showWithoutTime", "locations", "recurrenceRules", "recurrenceRule", "status"];
    let clean = sanitize_feed(incoming, cal);
    FIELDS.into_iter().filter_map(|key| {
        let (a, b) = (&clean[key], &current[key]);
        let recurrence = matches!(key, "recurrenceRule" | "recurrenceRules");
        let same_utc = key == "timeZone" && a.as_str().zip(b.as_str()).is_some_and(|(x, y)| is_utc_zone(x) && is_utc_zone(y));
        (a != b && !same_utc && !(recurrence && recurrence::same_rules(a, b))).then(|| (key.into(), a.clone()))
    }).collect()
}

const FEED_MAX_BYTES: u64 = 20_000_000;
pub const FEED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
pub const FEED_TIMED_OUT: &str = "The calendar took too long to read. Try again.";

pub struct FeedRead {
    cancelled: std::sync::atomic::AtomicBool,
    deadline: std::time::Instant,
}

impl FeedRead {
    pub fn new(timeout: std::time::Duration) -> Self {
        Self { cancelled: false.into(), deadline: std::time::Instant::now() + timeout }
    }

    pub fn cancel(&self) { self.cancelled.store(true, std::sync::atomic::Ordering::Release); }

    pub fn checkpoint(&self) -> Result<(), String> {
        if self.cancelled.load(std::sync::atomic::Ordering::Acquire) { return Err("Calendar import cancelled.".into()); }
        if std::time::Instant::now() >= self.deadline { return Err(FEED_TIMED_OUT.into()); }
        Ok(())
    }

    pub fn wait<F: std::future::Future>(&self, future: F) -> Result<F::Output, String> {
        static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> = std::sync::OnceLock::new();
        let rt = RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().enable_all()
            .worker_threads(1).max_blocking_threads(4).build().map_err(|e| e.to_string())).as_ref().map_err(Clone::clone)?;
        rt.block_on(async {
            let mut future = std::pin::pin!(future);
            loop {
                self.checkpoint()?;
                let left = self.deadline.saturating_duration_since(std::time::Instant::now());
                if let Ok(value) = tokio::time::timeout(left.min(std::time::Duration::from_millis(20)), future.as_mut()).await {
                    self.checkpoint()?;
                    return Ok(value);
                }
            }
        })
    }
}

/// GET the feed. Every address (the first and each redirect, at most 5) is checked by
/// `feed_guard` before it is requested: not this computer or a local network, and for a name every
/// address it resolves to; the connection is then made to exactly the addresses that were checked
/// (the name is resolved once), so a DNS answer that changes cannot redirect it (G-006). The body
/// is never read past FEED_MAX_BYTES (checked while reading). A system proxy is not used: it
/// would resolve the name itself, beyond the check.
pub fn fetch_feed(url: &str) -> Result<Vec<u8>, String> {
    fetch_feed_while(url, &FeedRead::new(FEED_TIMEOUT))
}

pub fn fetch_feed_while(url: &str, read: &FeedRead) -> Result<Vec<u8>, String> {
    let resolve = |host: &str, port| {
        let host = host.to_owned();
        // The OS resolver itself may keep running after cancellation. The bounded Tokio pool
        // owns it, and a late answer cannot start a request or reach an upload.
        read.wait(async move { tokio::task::spawn_blocking(move || crate::feed_guard::system_resolve(&host, port)).await })
            .map_err(std::io::Error::other)?.map_err(std::io::Error::other)?
    };
    let result = crate::feed_guard::follow(url, &resolve, |hop| read.wait(request_feed(hop))?);
    read.checkpoint()?;
    result
}

async fn request_feed(hop: &crate::feed_guard::Hop) -> Result<crate::feed_guard::Step, String> {
    use crate::feed_guard::Step;
    let mut b = reqwest::Client::builder().user_agent("mdmail calendar")
        .redirect(reqwest::redirect::Policy::none()).no_proxy();
    if let Some(pin) = &hop.pin { b = b.resolve_to_addrs(&hop.host, pin); }
    let http = b.build().map_err(|e| e.to_string())?;
    let mut req = http.get(hop.url.clone());
    if let Some((user, pass)) = &hop.auth { req = req.basic_auth(user, Some(pass)); }
    let mut resp = req.send().await.map_err(|e| format!("Could not fetch the calendar: {}", e.without_url()))?;
    let status = resp.status();
    if crate::redirect::is_redirect(status.as_u16()) {
        return Ok(Step::Redirect(resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).map(String::from)));
    }
    if status == reqwest::StatusCode::NOT_FOUND { return Err("Calendar not found (HTTP 404).".into()); }
    if !status.is_success() { return Err(format!("The calendar address answered {status}.")); }
    if resp.content_length().is_some_and(|n| n > FEED_MAX_BYTES) { return Err("The calendar is too large.".into()); }
    let mut body = vec![];
    while let Some(chunk) = resp.chunk().await.map_err(|_| "Could not read the calendar download.")? {
        if (body.len() + chunk.len()) as u64 > FEED_MAX_BYTES { return Err("The calendar is too large.".into()); }
        body.extend_from_slice(&chunk);
    }
    // Some servers serve .ics as plain text. Check the calendar header in the body itself.
    let head = String::from_utf8_lossy(&body[..body.len().min(4096)]);
    if !head.trim_start_matches('\u{feff}').trim_start().lines().next().is_some_and(|line| line.trim_end().eq_ignore_ascii_case("BEGIN:VCALENDAR")) {
        return Err("This address doesn't return a calendar (.ics).".into());
    }
    Ok(Step::Done(body))
}

#[cfg(test)]
pub(crate) mod url_fixture {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    pub(crate) fn calendar(body: &[u8]) -> Vec<u8> {
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/calendar\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        response.extend_from_slice(body);
        response
    }

    pub(crate) fn fetch(response: Vec<u8>) -> Result<Vec<u8>, String> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut conn = loop {
                match listener.accept() {
                    Ok((conn, _)) => break conn,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                    Err(e) => panic!("Calendar fixture received no connection: {e}"),
                }
            };
            conn.set_nonblocking(false).unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                conn.read_exact(&mut b).unwrap();
                request.push(b[0]);
            }
            assert!(request.starts_with(b"GET /calendar.ics HTTP/1.1\r\n"));
            conn.write_all(&response).unwrap();
        });
        let url = format!("http://calendar.example.org:{}/calendar.ics", addr.port());
        // Simulate a public DNS answer. Route only the already-checked fixture request to the
        // local listener. Production still connects to the addresses approved by the guard.
        let resolve = |host: &str, _: u16| {
            assert_eq!(host, "calendar.example.org");
            Ok(vec!["93.184.216.34".parse().unwrap()])
        };
        let result = crate::feed_guard::follow(&url, &resolve, |hop| {
            assert_eq!(hop.url.as_str(), url);
            let fixture = crate::feed_guard::Hop { url: hop.url.clone(), host: hop.host.clone(), pin: Some(vec![addr]), auth: None };
            FeedRead::new(FEED_TIMEOUT).wait(request_feed(&fixture))?
        });
        server.join().unwrap();
        result
    }

    #[test]
    fn url_download_uses_the_feed_checks() {
        let ics = include_bytes!("../docs/mockups/assets/team-offsite.ics");
        assert_eq!(fetch(calendar(ics)).unwrap(), ics);
        assert!(fetch_feed("http://127.0.0.1:9/calendar.ics").unwrap_err().contains("local network"));
        let redirect = b"HTTP/1.1 302 Found\r\nLocation: http://localhost/calendar.ics\r\nContent-Length: 0\r\n\r\n";
        assert!(fetch(redirect.to_vec()).unwrap_err().contains("redirected to localhost"));
        let oversized = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", FEED_MAX_BYTES + 1);
        assert!(fetch(oversized.into_bytes()).unwrap_err().contains("too large"));
        let html = calendar(b"<html>BEGIN:VCALENDAR is mentioned in an error page</html>");
        assert!(fetch(html).unwrap_err().contains("doesn't return a calendar"));
        assert!(fetch(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()).unwrap_err().contains("not found"));
    }

    #[test]
    fn cancellation_closes_a_stalled_download_before_the_parser_can_start() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let read = Arc::new(FeedRead::new(Duration::from_secs(5)));
        let (connected, ready) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut header = Vec::new();
            let mut b = [0];
            while !header.ends_with(b"\r\n\r\n") { conn.read_exact(&mut b).unwrap(); header.push(b[0]); }
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1024\r\n\r\nBEGIN:VCALENDAR\r\n").unwrap();
            connected.send(()).unwrap();
            match conn.read(&mut b) {
                Ok(0) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted) => {}
                other => panic!("download connection stayed open: {other:?}"),
            }
        });
        let worker_read = read.clone();
        let worker = std::thread::spawn(move || -> Result<(), String> {
            let hop = crate::feed_guard::Hop { url: format!("http://{addr}/calendar.ics").parse().unwrap(), host: addr.ip().to_string(), pin: None, auth: None };
            worker_read.wait(request_feed(&hop))?.map(|_| panic!("cancelled bytes must not reach the parser"))
        });
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        read.cancel();
        assert_eq!(worker.join().unwrap().unwrap_err(), "Calendar import cancelled.");
        server.join().unwrap();

        let deadline = FeedRead::new(Duration::from_millis(35));
        let stuck_lookup = async { tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(600))).await };
        let start = Instant::now();
        assert_eq!(deadline.wait(stuck_lookup).unwrap_err(), FEED_TIMED_OUT);
        assert!(start.elapsed() < Duration::from_millis(500));
    }
}

/// A feed event without a UID gets one from what identifies it in the feed (url, start, title;
/// FNV-1a, stable across builds), so each refresh matches it again instead of recreating it.
pub fn stable_uid(url: &str, e: &Value) -> String {
    let mut f: u64 = 0xcbf29ce484222325;
    for part in [url, e["start"].as_str().unwrap_or(""), e["title"].as_str().unwrap_or("")] {
        for b in part.bytes().chain(std::iter::once(0x1f)) { f = (f ^ b as u64).wrapping_mul(0x100000001b3); }
    }
    // the old app name stays in the prefix: feed events already on the server carry it
    format!("barbican-feed-{f:016x}")
}

pub fn fill_uids(url: &str, feed: &mut [Value]) {
    for e in feed.iter_mut() {
        if e["uid"].as_str().is_none_or(|u| u.trim().is_empty()) { let u = stable_uid(url, e); e["uid"] = json!(u); }
    }
}

/// Subscriptions never carry the feed's own alarms (Bulwark does not fire remote alarms).
pub fn sanitize_feed(src: &Value, cal: &str) -> Value {
    let mut v = import_event(src, cal, false);
    if let Some(o) = v.as_object_mut() { o.insert("useDefaultAlerts".into(), json!(false)); }
    v
}

fn refresh_error(failed: &[String]) -> String {
    let n = failed.len();
    format!("{n} change{} could not be applied ({})", if n == 1 { "" } else { "s" }, failed.iter().take(3).cloned().collect::<Vec<_>>().join("; "))
}

/// Subscribe to a feed (`id` empty) or change subscription `id`: the address, name, colour
/// ("#rrggbb") and refresh interval in minutes. A new subscription gets a calendar of its own,
/// removed again when the first fetch fails. Returns the message to show (with the plain-http
/// warning when the address is not encrypted). Blocking.
pub fn save_subscription(c: &Client, id: &str, url: &str, name: &str, color: &str, interval: i64) -> Result<String, String> {
    let gen = crate::reminders::run_gen();
    let url = normalize_feed_url(url).ok_or("Enter a webcal:// or https:// address.")?;
    // a local address or name is refused at once (the fetch checks the resolved addresses too)
    crate::feed_guard::precheck(&url).map_err(|r| r.message().to_string())?;
    let name = name.trim().to_string();
    if name.is_empty() { return Err("Give the calendar a name.".into()); }
    let plain = crate::feed_guard::is_plain_http(&url);
    let acc = c.account_for(CAL);
    let current = subscriptions(c).into_iter().find(|s| s["id"] == id);
    let msg = match current {
        Some(s) => {
            let url_changed = s["url"] != url.as_str();
            let cal = s["calendarId"].as_str().unwrap_or("").to_string();
            let (cacc, craw) = calendar::server_ref(c, &cal);
            c.call(json!([["Calendar/set", {"accountId": cacc, "update": {craw: {"name": name, "color": color}}}, "u"]]))?;
            let mut next = s.clone();
            next["url"] = json!(url);
            if url_changed { refresh_feed(c, &next)?; }
            let now = chrono::Utc::now().timestamp_millis();
            // written on the record as it is now (a refresh may have run meanwhile)
            let kept = update_subscriptions(c, gen, |subs| match subs.iter_mut().find(|x| x["id"] == id) {
                Some(x) => {
                    x["url"] = json!(url); x["name"] = json!(name); x["color"] = json!(color); x["refreshInterval"] = json!(interval);
                    if url_changed { x["lastRefreshed"] = json!(now); if let Some(o) = x.as_object_mut() { o.remove("error"); } }
                    true
                }
                None => false,
            })?;
            if !kept { return Err("This subscription was removed meanwhile.".into()); }
            "Subscription saved.".to_string()
        }
        None if !id.is_empty() => return Err("This subscription is no longer here.".into()),
        None => {
            let r = c.call(json!([["Calendar/set", {"accountId": acc, "create": {"c": {"name": name, "color": color, "isVisible": true, "isSubscribed": true}}}, "c"]]))?;
            let body = method_body(&r, "Calendar/set")?;
            let cal = body["created"]["c"]["id"].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&body["notCreated"]["c"]))?;
            let sub = json!({"id": calendar::new_uid(), "url": url, "calendarId": cal, "accountId": acc, "owner": owner(c), "name": name, "color": color,
                "refreshInterval": interval, "lastRefreshed": chrono::Utc::now().timestamp_millis()});
            match refresh_feed(c, &sub) {
                Ok(n) => match update_subscriptions(c, gen, |subs| subs.push(sub)) {
                    Ok(()) => format!("Subscribed: {n} event{} added.", if n == 1 { "" } else { "s" }),
                    // not kept (signed out meanwhile, or the state cannot be written): its calendar goes too
                    Err(e) => {
                        let _ = c.call(json!([["Calendar/set", {"accountId": acc, "destroy": [cal], "onDestroyRemoveEvents": true}, "d"]]));
                        return Err(e);
                    }
                },
                Err(e) => {
                    let _ = c.call(json!([["Calendar/set", {"accountId": acc, "destroy": [cal], "onDestroyRemoveEvents": true}, "d"]]));
                    return Err(e);
                }
            }
        }
    };
    // an address that is not encrypted is accepted, with the warning
    Ok(if plain { format!("{msg} Warning: {}", crate::feed_guard::PLAIN_HTTP_WARNING) } else { msg })
}

/// Unsubscribe: the subscription's calendar and its events go. Blocking.
pub fn remove_subscription(c: &Client, id: &str) -> Result<(), String> {
    let gen = crate::reminders::run_gen();
    let Some(s) = subscriptions(c).into_iter().find(|s| s["id"] == id) else { return Ok(()) };
    let (acc, raw) = calendar::server_ref(c, s["calendarId"].as_str().unwrap_or(""));
    let _ = c.call(json!([["Calendar/set", {"accountId": acc, "destroy": [raw], "onDestroyRemoveEvents": true}, "d"]]));
    update_subscriptions(c, gen, |subs| subs.retain(|x| x["id"] != s["id"]))
}

/// The subscriptions to refresh: subscription `id`, or (id empty) every one whose interval has passed.
pub fn due_subscriptions(subs: &[Value], id: &str, now_ms: i64) -> Vec<Value> {
    subs.iter().filter(|s| if id.is_empty() {
        now_ms - s["lastRefreshed"].as_i64().unwrap_or(0) >= s["refreshInterval"].as_i64().unwrap_or(60) * 60_000
    } else { s["id"] == id }).cloned().collect()
}

/// The results of a refresh (id, the address it read, the error) written on the subscriptions as
/// they are now: one removed since is not brought back, one whose address changed since keeps
/// its own state; only `lastRefreshed` and `error` change.
pub fn merge_refreshed(subs: &mut [Value], results: &[(String, String, Option<String>)], now_ms: i64) {
    for (id, url, err) in results {
        let Some(s) = subs.iter_mut().find(|s| s["id"] == id.as_str()) else { continue };
        if s["url"] != url.as_str() { continue; }
        s["lastRefreshed"] = json!(now_ms);
        match err {
            None => { if let Some(o) = s.as_object_mut() { o.remove("error"); } }
            Some(e) => s["error"] = json!(e),
        }
    }
}

/// Refresh subscription `id` now, or (id empty) every one whose interval has passed, recording
/// when and any error. Returns the last one's outcome (Ok("Team refreshed (2 new)"), Err(why it failed)), `None` when
/// nothing was due. Blocking.
pub fn refresh_subscriptions(c: &Client, id: &str) -> Option<Result<String, String>> {
    let gen = crate::reminders::run_gen();
    let now = chrono::Utc::now().timestamp_millis();
    let due = due_subscriptions(&subscriptions(c), id, now);
    if due.is_empty() { return None; }
    let mut msg = Ok(String::new());
    let mut results = vec![];
    for d in due {
        let r = refresh_feed(c, &d);
        msg = match &r { Ok(n) => Ok(format!("{} refreshed ({n} new)", d["name"].as_str().unwrap_or(""))), Err(e) => Err(format!("{}: {e}", d["name"].as_str().unwrap_or(""))) };
        results.push((d["id"].as_str().unwrap_or("").to_string(), d["url"].as_str().unwrap_or("").to_string(), r.err()));
    }
    // after a sign-out the results go nowhere
    if let Err(e) = update_subscriptions(c, gen, |subs| merge_refreshed(subs, &results, now)) { return Some(Err(e)); }
    Some(msg)
}

/// After the calendars loaded: drop subscriptions whose calendar is gone (deleted elsewhere).
pub fn prune_subscriptions(c: &Client, cals: &[Value]) {
    if cals.is_empty() { return; }
    let _ = update_subscriptions(c, crate::reminders::run_gen(), |subs| subs.retain(|s| cals.iter().any(|x| x["id"] == s["calendarId"])));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recurring_calendar_feeds_are_limited_per_item() {
        let overrides = (0..32).map(|i| {
            let day = chrono::NaiveDate::from_ymd_opt(2027, 1, 1).unwrap() + chrono::Duration::days(i);
            (format!("{day}T10:00:00"), json!({"excluded":true}))
        }).collect::<Map<_, _>>();
        let events: Vec<_> = (0..160).map(|i| json!({
            "@type":"Event", "uid":format!("event-{i}"), "start":"2026-12-01T10:00:00",
            "recurrenceRules":[{"frequency":"daily"}], "recurrenceOverrides":overrides
        })).collect();
        let group = json!({"parsed":{"blob":[{"@type":"Group","entries":events}]}});
        assert_eq!(parsed_calendar(&group, "blob").unwrap(), events);
    }

    #[test]
    fn feed_refresh_normalizes_singular_recurrence_rules() {
        let feed = json!({"start":"2026-12-01T10:00:00", "recurrenceRule":{
            "frequency":"weekly", "byDay":[{"day":"mo"},{"day":"we"}]
        }});
        let mut current = sanitize_feed(&feed, "shared");
        current["recurrenceRule"] = json!({
            "@type":"RecurrenceRule","frequency":"weekly","interval":1,"byDay":[{"day":"we"},{"day":"mo"}]
        });
        assert!(feed_patch(&feed, &current, "shared").is_empty());
        current["recurrenceRule"]["interval"] = json!(2);
        assert_eq!(feed_patch(&feed, &current, "shared")["recurrenceRule"], feed["recurrenceRule"]);
    }

    #[test]
    #[ignore = "requires Stalwart on the configured disposable port"]
    fn live_calendar_feed_refresh_is_read_only_on_the_second_refresh() {
        let password = std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("disposable password");
        let c = crate::live_stalwart::connect("alice@barbican.test", &password);
        let acc = c.account_for(crate::calendar::CAL);
        let tag = format!("feed-default-rule-{}", chrono::Utc::now().timestamp_millis());
        let reply = c.call(json!([["Calendar/set", {"accountId":acc,"create":{"fixture":{"name":tag}}}, "c"]])).unwrap();
        let id = reply[0][1]["created"]["fixture"]["id"].as_str().unwrap();
        struct Cleanup<'a>(&'a Client, &'a str, &'a str);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                self.0.call(json!([["Calendar/set", {"accountId":self.1,"destroy":[self.2],"onDestroyRemoveEvents":true}, "d"]])).unwrap();
            }
        }
        let _cleanup = Cleanup(&c, &acc, id);
        let url = "https://calendar.example.test/feed.ics";
        let sub = json!({"calendarId":id,"url":url});
        let feed = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//mdmail//Fixture//EN\r\nBEGIN:VEVENT\r\nUID:{tag}\r\nDTSTAMP:20400501T000000Z\r\nDTSTART:20400507T090000Z\r\nDURATION:PT30M\r\nSUMMARY:Refresh rule fixture\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let state = || c.call(json!([["CalendarEvent/get", {"accountId":acc,"ids":[]}, "state"]])).unwrap()[0][1]["state"].clone();
        assert_eq!(refresh_feed_bytes(&c, &sub, url, feed.clone().into_bytes()).unwrap(), 1);
        let before = state();
        let logfile = std::env::var_os("MDMAIL_JMAP_TRACE").map(std::path::PathBuf::from);
        let read_trace = || logfile.as_ref().map(|p| std::fs::read_to_string(p).unwrap());
        let mark = read_trace().as_ref().map_or(0, String::len);
        let defaults = feed.replace("BYDAY=MO", "BYDAY=MO;RSCALE=GREGORIAN;SKIP=OMIT");
        assert_eq!(refresh_feed_bytes(&c, &sub, url, defaults.into_bytes()).unwrap(), 0);
        assert_eq!(state(), before);
        if let Some(trace) = read_trace() {
            let second = &trace[mark..];
            assert!(second.contains("CalendarEvent/query") && !second.contains("CalendarEvent/set") && !second.contains("Email/set"), "{second}");
        }
    }

    #[test]
    fn feed_refresh_compares_by_hour_and_by_minute_in_singular_rules() {
        let feed = json!({"start":"2026-12-01T10:00:00", "recurrenceRule":{
            "frequency":"daily", "byHour":[10,11], "byMinute":[5,30]
        }});
        let mut current = sanitize_feed(&feed, "shared");
        current["recurrenceRule"]["byHour"] = json!([11,10]);
        assert!(feed_patch(&feed, &current, "shared").is_empty());
        current["recurrenceRule"]["byHour"] = json!([11,12]);
        assert!(feed_patch(&feed, &current, "shared").contains_key("recurrenceRule"));
        current["recurrenceRule"]["byHour"] = json!([10,11]);
        current["recurrenceRule"]["byMinute"] = json!([5,45]);
        assert!(feed_patch(&feed, &current, "shared").contains_key("recurrenceRule"));
    }

    #[test]
    fn calendar_complexity_is_checked_after_flattening_and_missing_replies_are_errors() {
        let event = json!({"@type": "Event", "start": "2026-12-01T10:00:00"});
        assert_eq!(validate_calendar(std::iter::repeat_n(&event, 20_000)).unwrap().len(), 20_000);
        let group = json!({"parsed":{"blob":[{"@type":"Group", "entries":vec![event.clone(); MAX_IMPORT_ITEMS + 1]}]}});
        assert!(parsed_calendar(&group, "blob").unwrap_err().contains("20000"));
        let mut too_many_rules = event.clone();
        too_many_rules["excludedRecurrenceRules"] = json!(vec![json!({"frequency":"yearly"}); recurrence::MAX_RULES + 1]);
        assert!(validate_calendar([&too_many_rules]).unwrap_err().contains("recurrence"));
        let mut too_many_overrides = event.clone();
        too_many_overrides["recurrenceOverrides"] = Value::Object((0..=recurrence::MAX_OVERRIDES).map(|i| (i.to_string(), json!({}))).collect());
        assert!(validate_calendar([&too_many_overrides]).unwrap_err().contains("exceptions"));
        assert!(method_body(&[], "CalendarEvent/parse").unwrap_err().contains("parse result"));
        let empty = Client::fake("https://example.test", "a", &[CAL], |_| Ok(vec![]));
        assert!(import_events(&empty, "target", vec![], true).err().unwrap().contains("no method responses"));
    }

    #[test]
    fn a_held_calendar_is_parsed_in_its_own_account_and_a_missing_one_is_an_error() {
        let ev = json!({"@type": "Event", "title": "Review", "start": "2026-12-17T10:00:00"});
        let answer = |parsed: Value| { move |calls: &Value| -> Result<Vec<Value>, String> {
            assert_eq!(calls[0][0], "CalendarEvent/parse");
            assert_eq!(calls[0][1]["accountId"], "shared-7", "the blob's own account");
            Ok(vec![json!(["CalendarEvent/parse", parsed.clone(), "p"])])
        } };
        let c = Client::fake("https://example.test", "a", &[CAL], answer(json!({"parsed": {"b1": ev.clone()}})));
        assert_eq!(parse_ics_blob(&c, "shared-7", "b1").unwrap(), vec![ev.clone()], "one object");
        let c = Client::fake("https://example.test", "a", &[CAL], answer(json!({"parsed": {"b1": [ev.clone(), {"@type": "Group", "entries": [ev.clone()]}]}})));
        assert_eq!(parse_ics_blob(&c, "shared-7", "b1").unwrap().len(), 2, "a list, groups flattened");
        for missing in [json!({"notFound": ["b1"]}), json!({"notParsable": ["b1"]}), json!({"parsed": {}}), json!({"parsed": {"b1": null}})] {
            let c = Client::fake("https://example.test", "a", &[CAL], answer(missing.clone()));
            assert!(parse_ics_blob(&c, "shared-7", "b1").is_err(), "{missing}");
        }
    }

    #[test]
    fn partial_import_retries_refusals_and_leaves_uncertain_batches_waiting() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let retrying = Arc::new(AtomicBool::new(false));
        let create_calls = Arc::new(AtomicUsize::new(0));
        let (retry, batches) = (retrying.clone(), create_calls.clone());
        let c = Client::fake("https://example.test", "a", &[CAL], move |calls| {
            let request = &calls[0];
            let method = request[0].as_str().unwrap();
            let args = &request[1];
            let result = match method {
                "CalendarEvent/query" => {
                    if retry.load(Ordering::Relaxed) {
                        assert_eq!(args["filter"], json!({"operator":"OR", "conditions":[{"uid":"existing"},{"uid":"new-7"}]}));
                    }
                    json!({"ids":["found"], "total":1})
                }
                "CalendarEvent/get" => json!({"list":[{"id":"found", "uid":"existing", "calendarIds":{"other":true}}]}),
                "CalendarEvent/set" if !args["update"].is_null() => {
                    assert_eq!(args["update"]["found"], json!({"calendarIds/target":true}));
                    assert_eq!(args["sendSchedulingMessages"], false);
                    if retry.load(Ordering::Relaxed) { json!({"updated":{"found":null}}) }
                    else { json!({"notUpdated":{"found":{"type":"forbidden", "description":"Link refused"}}}) }
                }
                "CalendarEvent/set" => {
                    assert_eq!(args["sendSchedulingMessages"], false);
                    let batch = batches.fetch_add(1, Ordering::Relaxed);
                    if batch == 1 { return Err("The second batch failed".into()); }
                    let mut made: Map<String, Value> = args["create"].as_object().unwrap().keys().map(|k| (k.clone(), json!({"id":k}))).collect();
                    if batch == 0 {
                        made.remove("i7");
                        json!({"created":made, "notCreated":{"i7":{"type":"invalidProperties", "properties":["title"], "description":"Invalid event title"}}})
                    } else { json!({"created":made}) }
                }
                other => panic!("unexpected {other}"),
            };
            Ok(vec![json!([method, result, request[2]])])
        });
        let events: Vec<_> = std::iter::once("existing".into()).chain((0..52).map(|i| format!("new-{i}")))
            .map(|uid| json!({"uid":uid, "title":"Event", "start":"2026-12-01T10:00:00"})).collect();
        let result = import_events(&c, "target", events.clone(), true).unwrap();
        assert_eq!((result.created, result.linked, result.skipped), (49, 0, 0));
        assert_eq!(result.failed.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 8, 51, 52]);
        assert!(!result.failed[0].1.unconfirmed && result.failed[0].1.message.contains("permission"));
        assert!(!result.failed[1].1.unconfirmed && result.failed[1].1.message.contains("Invalid event title"));
        assert!(result.failed[2..].iter().all(|(_, e)| e.unconfirmed && e.message.contains("second batch failed")));
        assert!(import_summary(&result).contains("2 refused, 2 waiting for result"));
        retrying.store(true, Ordering::Relaxed);
        let retry = result.failed.iter().filter(|(_, failure)| !failure.unconfirmed).map(|(i, _)| events[*i].clone()).collect();
        let result = import_events_retry(&c, "target", retry, true).unwrap();
        assert_eq!((result.created, result.linked), (1, 1));
        assert!(result.failed.is_empty());
    }

    #[test]
    fn a_timed_out_create_stays_waiting_until_the_uid_is_confirmed_in_its_original_calendar() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let stage = Arc::new(AtomicUsize::new(0));
        let creates = Arc::new(AtomicUsize::new(0));
        let (state, writes) = (stage.clone(), creates.clone());
        let c = Client::fake("https://example.test", "a", &[CAL], move |calls| {
            let request = &calls[0];
            let args = &request[1];
            let method = request[0].as_str().unwrap();
            let response = match method {
                "CalendarEvent/query" if args["filter"]["uid"] == "retry-event" => {
                    if state.load(Ordering::Relaxed) == 0 { json!({"ids":[], "total":0}) }
                    else { json!({"ids":["found"], "total":1}) }
                }
                "CalendarEvent/query" => json!({"ids":[], "total":0}),
                "CalendarEvent/get" => {
                    let cal = if state.load(Ordering::Relaxed) == 2 { "target" } else { "elsewhere" };
                    json!({"list":[{"id":"found", "uid":"retry-event", "calendarIds":{(cal):true}}]})
                }
                "CalendarEvent/set" if args["create"].is_object() => {
                    writes.fetch_add(1, Ordering::Relaxed);
                    return Err("The request timed out.".into());
                }
                other => panic!("unexpected {other}"),
            };
            Ok(vec![json!([method, response, request[2]])])
        });
        let event = json!({"uid":"retry-event", "start":"2026-12-01T09:00:00"});
        let result = import_events(&c, "target", vec![event], true).unwrap();
        assert!(result.failed[0].1.unconfirmed);
        assert!(result.failed[0].1.message.contains("Waiting for result"));
        let pending = [PendingImport { row: 3, target: "target".into(), uid: "retry-event".into() }];
        assert!(confirm_import_results(&c, &pending).unwrap().is_empty());
        stage.store(1, Ordering::Relaxed);
        assert!(confirm_import_results(&c, &pending).unwrap().is_empty(), "an event elsewhere does not confirm this write");
        stage.store(2, Ordering::Relaxed);
        assert_eq!(confirm_import_results(&c, &pending).unwrap(), [3]);
        assert_eq!(creates.load(Ordering::Relaxed), 1);
    }

    /// The cards are process-wide (a session's start clears them from the sign-in's thread), so
    /// the tests that set them take turns.
    static CARDS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn cards_lock() -> std::sync::MutexGuard<'static, ()> { CARDS_LOCK.lock().unwrap_or_else(|e| e.into_inner()) }

    #[test]
    fn a_subscription_read_just_now_is_not_due_again() {
        let subs = vec![json!({"id": "a", "refreshInterval": 60, "lastRefreshed": 1_000_000}), json!({"id": "b", "refreshInterval": 15})];
        let due = |now: i64| due_subscriptions(&subs, "", now).iter().map(|s| s["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(due(1_000_000 + 59 * 60_000), ["b"], "inside its hour");
        assert_eq!(due(1_000_000 + 60 * 60_000), ["a", "b"]);
        assert_eq!(due_subscriptions(&subs, "a", 0).len(), 1, "one asked for by name is read whatever its time");
    }

    #[test]
    fn a_refresh_writes_back_only_its_own_result_on_records_still_there() {
        // as the file is when the refresh ends: "gone" was unsubscribed and "moved" got a new
        // address while the network round ran; "kept" is as it was
        let mut now = vec![
            json!({"id": "kept", "url": "https://a.example/k.ics", "name": "Kept", "lastRefreshed": 1, "error": "old"}),
            json!({"id": "moved", "url": "https://b.example/new.ics", "name": "Moved", "lastRefreshed": 5}),
        ];
        let results = vec![
            ("kept".to_string(), "https://a.example/k.ics".to_string(), None),
            ("moved".to_string(), "https://b.example/old.ics".to_string(), Some("404".to_string())),
            ("gone".to_string(), "https://c.example/g.ics".to_string(), None),
        ];
        merge_refreshed(&mut now, &results, 99);
        assert_eq!(now.len(), 2, "an unsubscribed record is not brought back");
        assert_eq!(now[0]["lastRefreshed"], 99);
        assert!(now[0].get("error").is_none() && now[0]["name"] == "Kept");
        assert_eq!(now[1], json!({"id": "moved", "url": "https://b.example/new.ics", "name": "Moved", "lastRefreshed": 5}), "the old address's result is dropped");
        merge_refreshed(&mut now, &[("kept".into(), "https://a.example/k.ics".into(), Some("timed out".into()))], 120);
        assert_eq!((now[0]["lastRefreshed"].as_i64(), now[0]["error"].as_str()), (Some(120), Some("timed out")));
    }

    #[test]
    fn agenda_titles_lose_marker_and_day_filter_toggles() {
        assert_eq!(agenda_task_title("\u{25CB} Pay rent"), "Pay rent");
        assert_eq!(agenda_task_title("\u{2713} Done thing"), "Done thing");
        assert_eq!(agenda_task_title("Plain"), "Plain");
        let day = toggle_task_day(None, "2026-11-18");
        assert_eq!(day, NaiveDate::from_ymd_opt(2026, 11, 18));
        assert_eq!(toggle_task_day(day, "2026-11-18"), None);
        let day = toggle_task_day(None, "2026-11-19");
        assert_eq!(toggle_task_day(day, "clear"), None);
        let t = json!({"due": "2026-11-18T09:00:00"});
        assert!(task_due_on(&t, NaiveDate::from_ymd_opt(2026, 11, 18).unwrap()));
        assert!(!task_due_on(&t, NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()));
    }
    #[test]
    fn feed_uid_is_stable_and_fills_only_missing() {
        let e = json!({"title": "Standup", "start": "2026-11-20T09:00:00"});
        let a = stable_uid("https://x/a.ics", &e);
        assert_eq!(a, stable_uid("https://x/a.ics", &e));
        assert_ne!(a, stable_uid("https://x/b.ics", &e));
        assert_ne!(a, stable_uid("https://x/a.ics", &json!({"title": "Standup", "start": "2026-11-21T09:00:00"})));
        let mut feed = vec![e.clone(), json!({"uid": "keep", "title": "K"}), json!({"uid": " ", "title": "B"})];
        fill_uids("https://x/a.ics", &mut feed);
        assert_eq!(feed[0]["uid"], a.as_str());
        assert_eq!(feed[1]["uid"], "keep");
        assert!(feed[2]["uid"].as_str().unwrap().starts_with("barbican-feed-"));
    }
    #[test]
    fn feed_events_drop_remote_alerts() {
        let src = json!({"@type": "Event", "uid": "u", "title": "T", "start": "2026-11-20T10:00:00", "alerts": {"a": {"trigger": {"offset": "-PT5M"}}}});
        let f = sanitize_feed(&src, "cal");
        assert!(f.get("alerts").is_none());
        assert_eq!(f["useDefaultAlerts"], false);
        assert!(sanitize_import(&src, "cal")["alerts"].is_object());
        assert_eq!(refresh_error(&["a: x".into()]), "1 change could not be applied (a: x)");
        assert!(refresh_error(&["a".into(), "b".into()]).starts_with("2 changes"));
    }
    #[test]
    fn import_asks_about_alerts_only_when_there_are_some() {
        let with = json!({"@type": "Event", "uid": "a", "title": "T", "start": "2026-11-20T10:00:00", "alerts": {"x": {"trigger": {"offset": "-PT5M"}}}});
        let none = json!({"@type": "Event", "uid": "b", "title": "T", "start": "2026-11-20T10:00:00"});
        let empty = json!({"@type": "Event", "uid": "c", "title": "T", "start": "2026-11-20T10:00:00", "alerts": {}});
        let in_override = json!({"@type": "Event", "uid": "d", "title": "T", "start": "2026-11-20T10:00:00",
            "recurrenceOverrides": {"2026-11-27T10:00:00": {"title": "Moved", "alerts/x/trigger/offset": "-PT1H"}}});
        assert!(has_alerts(&with) && has_alerts(&in_override));
        assert!(!has_alerts(&none) && !has_alerts(&empty));
        // overrides that only remove reminders do not count as having some
        let removal = json!({"@type": "Event", "uid": "r", "title": "T", "start": "2026-11-20T10:00:00",
            "recurrenceOverrides": {"2026-11-27T10:00:00": {"alerts": null, "alerts/x": null}, "2026-12-04T10:00:00": {"alerts": {}}}});
        assert!(!has_alerts(&removal));
        assert_eq!(alerts_note(&[removal]), "");
        assert_eq!(alerts_note(&[none.clone(), empty.clone()]), "");
        assert_eq!(alerts_note(&[with.clone(), none.clone()]), "1 event in this file has its own reminders.");
        assert_eq!(alerts_note(&[with.clone(), in_override.clone(), none]), "2 events in this file have their own reminders.");
    }

    #[test]
    fn import_keeps_alerts_by_default_and_drops_them_on_no() {
        let src = json!({"@type": "Event", "uid": "a", "title": "T", "start": "2026-11-20T10:00:00", "alerts": {"x": {"trigger": {"offset": "-PT5M"}}},
            "recurrenceRules": [{"frequency": "weekly"}],
            "recurrenceOverrides": {"2026-11-27T10:00:00": {"title": "Moved", "alerts": {"y": {"trigger": {"offset": "-PT1H"}}}, "alerts/x/trigger/offset": "-PT2H"}}});
        // the default (and sanitize_import) keeps them
        assert_eq!(sanitize_import(&src, "cal")["alerts"], src["alerts"]);
        assert_eq!(import_event(&src, "cal", true), sanitize_import(&src, "cal"));
        assert!(import_event(&src, "cal", true)["recurrenceOverrides"]["2026-11-27T10:00:00"]["alerts"].is_object());
        // "No": none in the event or in its overrides; the rest of the override stays
        let d = import_event(&src, "cal", false);
        assert!(d.get("alerts").is_none());
        assert_eq!(d["recurrenceOverrides"]["2026-11-27T10:00:00"], json!({"title": "Moved"}));
        assert_eq!(d["useDefaultAlerts"], false);
        assert!(import_event(&src, "cal", true).get("useDefaultAlerts").is_none());
        assert_eq!(d["title"], "T");
        assert_eq!(d["recurrenceRules"], src["recurrenceRules"]);
        assert_eq!(d["calendarIds"], json!({"cal": true}));
        assert!(!has_alerts(&d));
        // a feed never keeps them, nor the calendar's defaults
        let f = sanitize_feed(&src, "cal");
        assert!(f.get("alerts").is_none() && !has_alerts(&f));
        assert_eq!(f["useDefaultAlerts"], false);
    }

    fn d(s: &str) -> NaiveDate { NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap() }

    #[test]
    fn quick_task_dates() {
        let mon = d("2026-11-16");
        assert_eq!(parse_task_due("Buy milk tomorrow", mon), Some(("Buy milk".into(), d("2026-11-17"))));
        assert_eq!(parse_task_due("Report due fri", mon), Some(("Report".into(), d("2026-11-20"))));
        assert_eq!(parse_task_due("Call Ann monday", mon), Some(("Call Ann".into(), d("2026-11-23"))));
        assert_eq!(parse_task_due("Taxes in 3 days", mon), Some(("Taxes".into(), d("2026-11-19"))));
        assert_eq!(parse_task_due("Plan next week", mon), Some(("Plan".into(), d("2026-11-23"))));
        assert_eq!(parse_task_due("Ship by 2026-12-01", mon), Some(("Ship".into(), d("2026-12-01"))));
        assert_eq!(parse_task_due("tomorrow", mon), None);
        assert_eq!(parse_task_due("Read a book", mon), None);
    }

    #[test]
    fn task_labels_and_filters() {
        let today = d("2026-11-16");
        let t = |due: &str, p: &str| json!({"due": due, "progress": p, "showWithoutTime": true});
        let (gb, us) = (crate::cal_fmt::DateFmt::default(), crate::cal_fmt::DateFmt::new(crate::cal_fmt::Region::Us, false));
        assert_eq!(due_label(&t("2026-11-16T00:00:00", "needs-action"), today, &gb), ("Today".into(), 1));
        assert_eq!(due_label(&t("2026-11-17T00:00:00", "needs-action"), today, &gb), ("Tomorrow".into(), 0));
        assert_eq!(due_label(&t("2026-11-03T00:00:00", "needs-action"), today, &gb), ("Overdue · 3 Nov".into(), 2));
        assert_eq!(due_label(&t("2026-11-03T00:00:00", "completed"), today, &us), ("Nov 3".into(), 0));
        assert!(is_overdue(&t("2026-11-15T00:00:00", "in-process"), today));
        assert!(!is_overdue(&t("2026-11-15T00:00:00", "cancelled"), today));
        assert!(task_matches(&t("2026-11-15T00:00:00", "completed"), 3, today));
        assert!(!task_matches(&t("2026-11-15T00:00:00", "completed"), 1, today));
        assert_eq!(priority_level(1), 1);
        assert_eq!(priority_level(5), 2);
        assert_eq!(priority_level(9), 3);
        assert_eq!(priority_level(0), 0);
    }

    #[test]
    fn task_field_mapping() {
        let f = task_fields(" Pay ", "", "2026-11-20", Some("14:30"), 1, 0, 2, 3, "America/New_York").unwrap();
        assert_eq!(f["title"], "Pay");
        assert_eq!(f["due"], "2026-11-20T14:30:00");
        assert_eq!(f["timeZone"], "America/New_York");
        assert_eq!(f["priority"], 1);
        assert_eq!(f["recurrenceRules"][0]["frequency"], "weekly");
        assert_eq!(f["alerts"]["alert1"]["trigger"]["offset"], "-PT15M");
        assert_eq!(f["alerts"]["alert1"]["trigger"]["relativeTo"], "end");
        let f = task_fields("x", "", "", None, 0, 2, 0, 3, "UTC").unwrap();
        assert!(f["due"].is_null() && f["alerts"].is_null());
        assert_eq!(f["progress"], "completed");
        assert!(task_fields("x", "", "20-11", None, 0, 0, 0, 0, "UTC").is_err());
    }

    #[test]
    fn task_reminders_round_trip_and_merge() {
        let base = json!({"id": "t1", "@type": "Task", "title": "Pay rent", "due": "2026-12-01T09:00:00", "timeZone": "UTC", "showWithoutTime": false, "calendarIds": {"c1": true}});
        // every choice reads back as itself
        for i in 1..TASK_ALERTS.len() as i32 {
            let f = task_fields("Pay rent", "", "2026-12-01", Some("09:00"), 0, 0, 0, i, "UTC").unwrap();
            let mut t = base.clone();
            t["alerts"] = f["alerts"].clone();
            assert_eq!(task_form(Some(&t)).alert, i, "choice {i}");
            assert_eq!(f["alerts"]["alert1"]["trigger"]["relativeTo"], "end", "before the due date");
        }
        // hours and days read as the matching choice
        let mut t = base.clone();
        t["alerts"] = json!({"a": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT1H", "relativeTo": "end"}}});
        assert_eq!(task_form(Some(&t)).alert, 5);
        // none set, then one chosen: a new map
        let old = task_form(Some(&base));
        assert_eq!(old.alert, 0);
        let mut f = old.clone();
        f.alert = 3;
        let p = task_patch(&old, &f, "UTC");
        assert_eq!(p.keys().collect::<Vec<_>>(), ["alerts"]);
        assert_eq!(p["alerts"]["alert1"]["trigger"]["offset"], "-PT15M");
        // an offset the choices can't show is kept untouched, and an untouched one sends nothing
        let mut t = base.clone();
        t["alerts"] = json!({"x": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT2H", "relativeTo": "end"}},
            "y": {"@type": "Alert", "trigger": {"@type": "AbsoluteTrigger", "when": "2026-11-30T08:00:00Z"}}});
        let old = task_form(Some(&t));
        assert_eq!(old.alert, TASK_ALERT_CUSTOM);
        let mut f = old.clone();
        f.priority = 1;
        assert!(!task_patch(&old, &f, "UTC").contains_key("alerts"));
        // changing it changes the first alert only; the second stays
        let mut f = old.clone();
        f.alert = 6;
        let p = task_patch(&old, &f, "UTC");
        assert_eq!(p["alerts"]["x"]["trigger"]["offset"], "-PT1440M");
        assert_eq!(p["alerts"]["y"], t["alerts"]["y"]);
        // None takes the first away and keeps the second
        let mut f = old.clone();
        f.alert = 0;
        let p = task_patch(&old, &f, "UTC");
        assert_eq!(p["alerts"].as_object().unwrap().keys().collect::<Vec<_>>(), ["y"]);
        // the due date cleared takes them all off
        let mut f = old.clone();
        f.due_date.clear();
        f.alert = 0;
        assert!(task_patch(&old, &f, "UTC")["alerts"].is_null());
        // the calendar's defaults become the task's own under new ids
        let mut t = base.clone();
        t["useDefaultAlerts"] = json!(true);
        t["alerts"] = json!({"default-1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT5M", "relativeTo": "end"}}});
        let old = task_form(Some(&t));
        assert!(old.default_alerts && old.alert == 2);
        let mut f = old.clone();
        f.alert = 4;
        let p = task_patch(&old, &f, "UTC");
        assert_eq!(p["useDefaultAlerts"], false);
        assert_eq!(p["alerts"]["own-1"]["trigger"]["offset"], "-PT30M");
        assert!(p["alerts"].get("default-1").is_none());
        // a task saved with a reminder fires through the reminders path
        let mut t = base.clone();
        t["id"] = json!("t9");
        t["alerts"] = task_fields("Pay rent", "", "2026-12-01", Some("09:00"), 0, 0, 0, 3, "UTC").unwrap()["alerts"].clone();
        let due = crate::reminders::due_between(&[t], &[], 0, i64::MAX, true);
        assert_eq!(due.len(), 1);
        assert!(due[0].task);
        assert_eq!(due[0].fire_ms, due[0].start_ms.unwrap() - 15 * 60_000);
    }

    fn weekly_task() -> Value {
        json!({"id": "s1", "@type": "Task", "title": "Water plants", "due": "2026-12-01T09:00:00", "start": "2026-12-01T09:00:00", "timeZone": "UTC", "showWithoutTime": false,
            "progress": "needs-action", "calendarIds": {"c1": true}, "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "count": 3}],
            "alerts": {"a": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT15M", "relativeTo": "end"}, "action": "display"}}})
    }

    #[test]
    fn a_repeating_task_reminds_for_each_open_occurrence() {
        let mut t = weekly_task();
        t["recurrenceOverrides"] = json!({"2026-12-08T09:00:00": {"progress": "completed"}});
        let due = crate::reminders::due_between(&[t], &[], 1_793_000_000_000, 1_799_000_000_000, true);
        let fire: Vec<String> = due.iter().map(|d| chrono::DateTime::from_timestamp_millis(d.fire_ms).unwrap().format("%m-%d %H:%M").to_string()).collect();
        assert_eq!(fire, ["12-01 08:45", "12-15 08:45"], "the done occurrence has none");
        assert!(due.iter().all(|d| d.task));
        assert_eq!(due[1].event, "s1|2026-12-15T09:00:00");
    }

    #[test]
    fn ticking_a_series_completes_one_occurrence() {
        let t = weekly_task();
        assert_eq!(next_open_occurrence(&t).unwrap().rid, "2026-12-01T09:00:00");
        let mut done = Map::new();
        done.insert("progress".into(), json!("completed"));
        let p = series_progress_patch(&t, done.clone());
        assert!(!p.contains_key("progress"), "the series stays open");
        assert_eq!(p["recurrenceOverrides"], json!({"2026-12-01T09:00:00": {"progress": "completed"}}));
        // with overrides already there: a path into the map; the last one open finishes the series
        let mut t2 = t.clone();
        t2["recurrenceOverrides"] = json!({"2026-12-01T09:00:00": {"progress": "completed"}, "2026-12-08T09:00:00": {"progress": "completed", "title": "Water ferns"}});
        assert_eq!(listed_task(&t2).0["due"], "2026-12-15T09:00:00");
        let p = series_progress_patch(&t2, done.clone());
        assert_eq!(p["recurrenceOverrides/2026-12-15T09:00:00"], json!({"progress": "completed"}));
        assert_eq!(p["progress"], "completed");
        // the list shows the open occurrence with its override
        let mut t3 = t.clone();
        t3["recurrenceOverrides"] = json!({"2026-12-01T09:00:00": {"progress": "completed"}, "2026-12-08T09:00:00": {"title": "Water ferns"}});
        let (l, _) = listed_task(&t3);
        assert_eq!((l["due"].as_str(), l["title"].as_str()), (Some("2026-12-08T09:00:00"), Some("Water ferns")));
        // a single task and other progress go as they are
        let single = json!({"id": "x", "@type": "Task", "due": "2026-12-01T09:00:00", "progress": "needs-action"});
        assert_eq!(series_progress_patch(&single, done.clone()), done);
        let mut open = Map::new();
        open.insert("progress".into(), json!("in-process"));
        assert_eq!(series_progress_patch(&t, open.clone()), open);
    }

    /// Start a day before the due date; overrides keyed by start (as Bulwark and Stalwart write).
    fn start_keyed_task() -> Value {
        json!({"id": "s2", "@type": "Task", "title": "Report", "start": "2026-12-01T09:00:00", "due": "2026-12-02T17:00:00", "timeZone": "UTC", "showWithoutTime": false,
            "progress": "needs-action", "calendarIds": {"c1": true}, "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "count": 3}],
            "recurrenceOverrides": {"2026-12-01T09:00:00": {"progress": "completed"}},
            "alerts": {"a": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT1H", "relativeTo": "end"}, "action": "display"},
                "b": {"@type": "Alert", "trigger": {"@type": "AbsoluteTrigger", "when": "2026-11-30T08:00:00Z"}, "action": "display"}}})
    }

    #[test]
    fn series_with_a_start_key_occurrences_by_start() {
        let t = start_keyed_task();
        let o = next_open_occurrence(&t).unwrap();
        assert_eq!(o.rid, "2026-12-08T09:00:00", "the start-keyed override marks the first done");
        assert_eq!(recurrence::fmt_local(o.due), "2026-12-09T17:00:00", "due as long after the start as the series");
        let (l, _) = listed_task(&t);
        assert_eq!((l["start"].as_str(), l["due"].as_str()), (Some("2026-12-08T09:00:00"), Some("2026-12-09T17:00:00")));
        let mut done = Map::new();
        done.insert("progress".into(), json!("completed"));
        assert_eq!(series_progress_patch(&t, done)["recurrenceOverrides/2026-12-08T09:00:00"], json!({"progress": "completed"}));
        // reminders: before each open occurrence's due date; the set-time one once
        let due = crate::reminders::due_between(&[t], &[], 1_793_000_000_000, 1_799_000_000_000, true);
        let mut fire: Vec<String> = due.iter().map(|d| chrono::DateTime::from_timestamp_millis(d.fire_ms).unwrap().format("%m-%d %H:%M").to_string()).collect();
        fire.sort();
        assert_eq!(fire, ["11-30 08:00", "12-09 16:00", "12-16 16:00"]);
    }

    #[test]
    fn a_ticked_occurrence_can_be_reopened() {
        let t = weekly_task();
        let mut done = Map::new();
        done.insert("progress".into(), json!("completed"));
        let rid = tick_target(&t).unwrap();
        let mut after = t.clone();
        crate::calendar::apply_event_patch(&mut after, &series_progress_patch(&t, done));
        assert_eq!(listed_task(&after).0["due"], "2026-12-08T09:00:00");
        // the Undo opens that one again
        let p = task_reopen_patch(&after, Some(&rid)).unwrap();
        assert_eq!(p[&format!("recurrenceOverrides/{rid}")]["progress"], "needs-action");
        assert!(!p.contains_key("progress"));
        // unticking reopens the one ticked last, and a closed series with it
        let mut closed = t.clone();
        closed["progress"] = json!("completed");
        closed["recurrenceOverrides"] = json!({"2026-12-01T09:00:00": {"progress": "completed"}, "2026-12-08T09:00:00": {"progress": "completed"}, "2026-12-15T09:00:00": {"progress": "completed"}});
        let mut undone = Map::new();
        undone.insert("progress".into(), json!("needs-action"));
        let p = series_progress_patch(&closed, undone);
        assert_eq!(p["recurrenceOverrides/2026-12-15T09:00:00"]["progress"], "needs-action");
        assert_eq!(p["progress"], "needs-action");
        // Never takes the overrides off with the rule
        let old = task_form(Some(&closed));
        let mut f = old.clone();
        f.repeat = 0;
        let p = task_patch(&old, &f, "UTC");
        assert!(p["recurrenceRules"].is_null() && p["recurrenceOverrides"].is_null() && p.contains_key("recurrenceOverrides"));
    }

    #[test]
    fn ticking_one_occurrence_completes_that_one_and_untick_reopens_it() {
        let t = json!({"id": "t1", "@type": "Task", "title": "Water", "due": "2026-12-07T09:00:00", "start": "2026-12-07T09:00:00", "timeZone": "UTC",
            "progress": "needs-action", "calendarIds": {"c1": true}, "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "daily", "count": 3}]});
        // the third, not the first open one
        let p = occurrence_progress_patch(&t, "2026-12-09T09:00:00", true);
        assert_eq!(p, json!({"recurrenceOverrides": {"2026-12-09T09:00:00": {"progress": "completed"}}}).as_object().unwrap().clone());
        let mut after = t.clone();
        crate::calendar::apply_event_patch(&mut after, &p);
        // the other two ticked: the series is done
        let p2 = occurrence_progress_patch(&after, "2026-12-07T09:00:00", true);
        crate::calendar::apply_event_patch(&mut after, &p2);
        let last = occurrence_progress_patch(&after, "2026-12-08T09:00:00", true);
        assert_eq!(last["progress"], "completed");
        crate::calendar::apply_event_patch(&mut after, &last);
        // unticked: that one opens, and the series with it
        let p = occurrence_progress_patch(&after, "2026-12-09T09:00:00", false);
        assert_eq!(p["recurrenceOverrides/2026-12-09T09:00:00"]["progress"], "needs-action");
        assert_eq!(p["progress"], "needs-action");
    }

    #[test]
    fn a_custom_rule_from_the_dialog_is_written_whole() {
        let t = json!({"id": "t1", "@type": "Task", "title": "Report", "due": "2026-12-07T09:00:00", "timeZone": "UTC", "progress": "needs-action", "calendarIds": {"c1": true}});
        let old = task_form(Some(&t));
        let mut f = old.clone();
        let mut r = Rule::simple("weekly");
        r.interval = 2;
        r.by_day = vec![(chrono::Weekday::Mon, None), (chrono::Weekday::Thu, None)];
        r.count = Some(4);
        f.repeat = 5;
        f.rule = Some(r.clone());
        let p = task_patch(&old, &f, "UTC");
        assert_eq!(p["recurrenceRules"], json!([r.to_json()]));
        assert_eq!(p["start"], "2026-12-07T09:00:00", "a series repeats from its due date");
        // read back, untouched: nothing; changed: the new rule
        let mut t2 = t.clone();
        crate::calendar::apply_event_patch(&mut t2, &p);
        let read = task_form(Some(&t2));
        assert_eq!((read.repeat, read.rule.as_ref()), (5, Some(&r)));
        assert!(task_patch(&read, &read.clone(), "UTC").is_empty());
        let mut g = read.clone();
        g.rule.as_mut().unwrap().interval = 3;
        assert_eq!(task_patch(&read, &g, "UTC")["recurrenceRules"][0]["interval"], 3);
    }

    #[test]
    fn a_task_that_starts_repeating_gets_a_start() {
        let t = json!({"id": "t1", "@type": "Task", "title": "x", "due": "2026-12-01T09:00:00", "timeZone": "UTC", "showWithoutTime": false, "calendarIds": {"c1": true}});
        let old = task_form(Some(&t));
        let mut f = old.clone();
        f.repeat = 2;
        assert_eq!(task_patch(&old, &f, "UTC")["start"], "2026-12-01T09:00:00");
        // a start at the due date moves with it
        let old = task_form(Some(&weekly_task()));
        let mut f = old.clone();
        f.due_date = "2026-12-02".into();
        assert_eq!(task_patch(&old, &f, "UTC")["start"], "2026-12-02T09:00:00");
        let mut f = old.clone();
        f.priority = 1;
        assert!(!task_patch(&old, &f, "UTC").contains_key("start"));
    }

    #[test]
    fn custom_and_start_relative_reminders() {
        // a start-relative reminder on a task with a start reads as custom
        let mut t = weekly_task();
        t["alerts"]["a"]["trigger"]["relativeTo"] = json!("start");
        assert_eq!(task_form(Some(&t)).alert, TASK_ALERT_CUSTOM);
        t.as_object_mut().unwrap().remove("start");
        assert_eq!(task_form(Some(&t)).alert, 3, "without a start it is before the due date");
        // the due date cleared takes a custom reminder off too
        let mut t = weekly_task();
        t["alerts"] = json!({"x": {"@type": "Alert", "trigger": {"@type": "AbsoluteTrigger", "when": "2026-11-30T08:00:00Z"}}});
        let old = task_form(Some(&t));
        let mut f = old.clone();
        f.due_date.clear();
        let p = task_patch(&old, &f, "UTC");
        assert!(p["alerts"].is_null() && p.contains_key("alerts"));
    }

    #[test]
    fn a_cancelled_task_counts_as_finished() {
        let t = json!({"id": "t1", "@type": "Task", "title": "x", "progress": "cancelled", "calendarIds": {"c1": true}});
        let (rows, _) = tasks_view(&[t], &[], &Default::default(), 0, None, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), &crate::cal_fmt::DateFmt::default());
        assert!(rows[0].finished && !rows[0].done);
    }

    #[test]
    fn task_status_round_trips() {
        let t = json!({"id": "t1", "@type": "Task", "title": "x", "progress": "in-process", "calendarIds": {"c1": true}});
        let old = task_form(Some(&t));
        assert_eq!(old.progress, 1);
        for (i, name) in ["needs-action", "completed", "cancelled"].iter().enumerate() {
            let mut f = old.clone();
            f.progress = [0, 2, 3][i];
            assert_eq!(task_patch(&old, &f, "UTC")["progress"], *name);
        }
    }

    #[test]
    fn a_task_edit_sends_only_what_changed() {
        let t = json!({"id": "t1", "@type": "Task", "title": "Book the lake house", "due": "2026-11-25T17:00:00", "timeZone": "Europe/Berlin", "showWithoutTime": false,
            "priority": 5, "progress": "needs-action", "calendarIds": {"c1": true}, "description": "Deposit is 30%.",
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 2}],
            "checklist": [{"title": "Check the terms", "done": true}, {"title": "Pay the deposit", "done": false}]});
        let old = task_form(Some(&t));
        assert_eq!(old.repeat, 5, "a custom repeat is kept as it is");
        assert_eq!(old.steps, vec![("Check the terms".to_string(), true), ("Pay the deposit".to_string(), false)]);
        assert_eq!(old.list, "c1");
        assert_eq!(task_repeat_text(&t), "Every 2 weeks");
        assert!(task_patch(&old, &old, "Europe/Berlin").is_empty(), "nothing changed, nothing sent");
        // a step ticked, a step added: the whole checklist, nothing else (the custom repeat stays)
        let mut f = old.clone();
        f.steps[1].1 = true;
        f.steps.push(("Send the address".into(), false));
        let p = task_patch(&old, &f, "Europe/Berlin");
        assert_eq!(p.keys().collect::<Vec<_>>(), ["checklist"]);
        assert_eq!(p["checklist"][2], json!({"title": "Send the address", "done": false}));
        // the last step removed clears the property
        let mut f = old.clone();
        f.steps.clear();
        assert!(task_patch(&old, &f, "UTC")["checklist"].is_null());
        // priority, the due date without a time, the list, completion and "Never"
        let mut f = old.clone();
        f.priority = 1;
        f.due_date = "2026-11-27".into();
        f.has_time = false;
        f.list = "c2".into();
        f.progress = 2;
        f.repeat = 0;
        f.title = "  ".into();
        let p = task_patch(&old, &f, "Europe/Berlin");
        assert_eq!(p["priority"], 1);
        assert_eq!(p["due"], "2026-11-27T00:00:00");
        assert_eq!(p["showWithoutTime"], true);
        assert_eq!(p["calendarIds"], json!({"c2": true}));
        assert_eq!(p["progress"], "completed");
        assert!(p["recurrenceRules"].is_null() && p.contains_key("recurrenceRules"), "Never takes the custom rule off");
        assert!(!p.contains_key("title"), "an empty title is not written");
        // a time goes in with the zone
        let mut f = old.clone();
        f.due_time = "09:30".into();
        let p = task_patch(&old, &f, "Europe/Berlin");
        assert_eq!(p["due"], "2026-11-25T09:30:00");
    }

    #[test]
    fn birthdays() {
        let cards = vec![
            json!({"id": "c1", "name": {"full": "Ann Lee"}, "anniversaries": {"b": {"kind": "birth", "date": {"@type": "PartialDate", "year": 1990, "month": 11, "day": 20}}}}),
            json!({"id": "c2", "name": {"full": "Leap Kid"}, "anniversaries": {"b": {"kind": "birth", "date": "2004-02-29"}, "w": {"kind": "wedding", "date": "2010-06-01"}}}),
            json!({"id": "c3", "name": {"full": "No Year"}, "anniversaries": {"b": {"kind": "birth", "date": "--12-24"}}}),
        ];
        let o = birthdays_in(&cards, d("2026-11-01"), d("2026-12-31"));
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].title.as_ref(), "\u{1F382} Ann Lee (36)");
        assert_eq!(o[0].id, "bday:c1:b:2026");
        assert_eq!(o[1].title.as_ref(), "\u{1F382} No Year");
        let leap = birthdays_in(&cards, d("2027-02-01"), d("2027-03-01"));
        assert_eq!(leap[0].start.date(), d("2027-02-28"));
        assert_eq!(birthday_parts(&json!({"@type": "Timestamp", "utc": "1985-03-04T00:00:00Z"})), Some((3, 4, Some(1985))));
    }

    #[test]
    fn a_switch_or_sign_out_clears_the_cards() {
        let _g = cards_lock();
        let stale = people_read();
        set_people(vec![json!({"id": "a", "name": {"full": "Ann"}})]);
        forget_people();
        assert!(people().is_empty(), "the previous login's cards are gone");
        // a read taken before the switch cannot put them back
        assert!(!set_people_at(stale, vec![json!({"id": "b", "name": {"full": "Bob"}})]));
        assert!(people().is_empty());
    }

    #[test]
    fn the_cards_are_cleared_from_the_sign_ins_thread_too() {
        // a sign-in runs on a worker thread: its clear must reach the cards the UI thread reads
        // (the store is process-wide, not per thread)
        let _g = cards_lock();
        set_people(vec![json!({"id": "a", "name": {"full": "Ann"}})]);
        std::thread::spawn(forget_people).join().unwrap();
        assert!(people().is_empty(), "the previous login's birthdays are gone");
    }

    #[test]
    fn a_slow_read_of_the_cards_never_overwrites_newer_ones() {
        let _g = cards_lock();
        // the birthday calendar's read was taken before the contacts view set its own cards
        let slow = people_read();
        set_people(vec![json!({"id": "new", "name": {"full": "New Card"}})]);
        assert!(!set_people_at(slow, vec![json!({"id": "old", "name": {"full": "Old Card"}})]), "a read older than the cards on show is dropped");
        assert_eq!(people().len(), 1);
        assert_eq!(people()[0]["id"], "new");
        // a read taken after them applies
        let fresh = people_read();
        assert!(set_people_at(fresh, vec![]));
        assert!(people().is_empty());
    }

    #[test]
    fn the_birthday_switch_is_noticed_only_when_it_turns_on() {
        assert!(birthday_calendar_switched(true), "the first time it is seen on: its cards may be missing");
        assert!(!birthday_calendar_switched(true), "still on: nothing to read");
        assert!(!birthday_calendar_switched(false), "off: nothing to read");
        assert!(birthday_calendar_switched(true), "turned on again: the cards may be stale by now");
    }

    #[test]
    fn the_birthday_cards_are_shared_not_copied() {
        let _g = cards_lock();
        // a calendar rebuild hands the cards to its worker, so it takes an Arc, never a copy
        set_people(vec![
            json!({"id": "c1", "name": {"full": "Ann Lee"}, "anniversaries": {"b": {"kind": "birth", "date": {"@type": "PartialDate", "year": 1990, "month": 11, "day": 20}}}}),
            json!({"id": "c2", "name": {"full": "Bob Annex"}}),
        ]);
        let a = people();
        let b = people();
        assert!(Arc::ptr_eq(&a, &b), "each rebuild shares the cards instead of copying them");
        assert_eq!(a.len(), 2);
        // and the birthday calendar still reads the same list
        let o = birthdays_in(&a, d("2026-11-01"), d("2026-12-01"));
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].title.as_ref(), "\u{1F382} Ann Lee (36)");
        set_people(vec![]);
    }

    #[test]
    fn agenda_parts() {
        let mk = |s: &str, e: &str| Occ { id: "x".into(), base: "x".into(), rid: None, title: "t".into(), start: parse_local(s).unwrap(), end: parse_local(e).unwrap(),
            all_day: false, calendar: "c".into(), location: "".into(), kind: 0, done: false };
        let o = mk("2026-11-16T22:00:00", "2026-11-18T07:30:00");
        assert_eq!(agenda_time(&o, d("2026-11-16"), false), "22:00 – 07:30");
        assert_eq!(agenda_time(&o, d("2026-11-17"), false), "All day");
        assert_eq!(agenda_time(&o, d("2026-11-18"), false), "until 07:30");
    }

    #[test]
    fn imports_are_cleaned() {
        let src = json!({"@type": "Event", "id": "x", "uid": "u", "title": "T", "start": "2026-11-20T10:00:00", "timeZone": "UTC", "calendarIds": {"old": true},
            "replyTo": {"imip": "mailto:org@x.org"}, "participants": {"p": {"name": "A", "sendTo": {"imip": "mailto:a@x.org"}, "foo": 1, "roles": {"attendee": true}}}});
        let c = sanitize_import(&src, "cal");
        assert!(c.get("id").is_none());
        assert_eq!(c["calendarIds"], json!({"cal": true}));
        assert_eq!(c["duration"], "PT0S");
        assert_eq!(c["organizerCalendarAddress"], "mailto:org@x.org");
        assert_eq!(c["participants"]["p"]["calendarAddress"], "mailto:a@x.org");
        assert!(c["participants"]["p"].get("foo").is_none());
        let all_day = sanitize_import(&json!({"start": "2026-11-20T00:00:00", "showWithoutTime": true, "timeZone": "UTC", "duration": "PT0S"}), "c");
        assert_eq!(all_day["duration"], "P1D");
        assert!(all_day.get("timeZone").is_none());
        assert_eq!(normalize_feed_url("webcal://example.com/a.ics").as_deref(), Some("https://example.com/a.ics"));
        assert_eq!(normalize_feed_url("WEBCALS://example.com/a.ics").as_deref(), Some("https://example.com/a.ics"));
        assert_eq!(normalize_feed_url("ftp://x"), None);
    }

    #[test]
    fn people_search() {
        let _g = cards_lock();
        set_people(vec![
            json!({"id": "1", "uid": "u1", "name": {"full": "Ann Lee"}, "emails": {"e": {"address": "ann@x.org"}}}),
            json!({"id": "2", "uid": "u2", "name": {"full": "Bob Annex"}, "emails": {"e": {"address": "bob@x.org"}}}),
            json!({"id": "3", "uid": "g", "kind": "group", "name": {"full": "Annual team"}, "members": {"u1": true, "u2": true}}),
        ]);
        let hits = people_matching("ann", &[], 8);
        assert_eq!(hits[0].0.name, "Ann Lee");
        assert!(hits.iter().any(|(p, m)| p.name == "Annual team" && m.len() == 2));
        assert!(people_matching("ann", &["ann@x.org".into()], 8).iter().all(|(p, _)| p.email != "ann@x.org"));
        set_people(vec![]);
    }

    fn sub_task(id: &str, title: &str, due: Option<&str>, parent: Option<&str>) -> Value {
        let mut t = json!({"@type": "Task", "id": id, "uid": format!("uid-{id}"), "title": title, "progress": "needs-action", "calendarIds": {"a~c1": true}});
        if let Some(d) = due { t["due"] = json!(d); t["showWithoutTime"] = json!(true); }
        if let Some(p) = parent { t["relatedTo"] = json!({ format!("uid-{p}"): {"@type": "Relation", "relation": {"parent": true}} }); }
        t
    }

    fn sub_rows(events: &[Value]) -> Vec<TaskItem> {
        tasks_view(events, &[], &Default::default(), 0, None, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(), &crate::cal_fmt::DateFmt::default()).0
    }

    fn listed(events: &[Value]) -> Vec<(String, i32)> { sub_rows(events).into_iter().map(|t| (t.id, t.depth)).collect() }

    #[test]
    fn subtasks_list_under_their_parent() {
        // due first, so the sort puts it above its parent (Bulwark task-subtasks.test)
        let ev = [sub_task("c", "Book the van", Some("2026-11-20T00:00:00"), Some("p")), sub_task("o", "Call the bank", Some("2026-11-25T00:00:00"), None), sub_task("p", "Move house", None, None),
            sub_task("g", "Find a van firm", None, Some("c"))];
        assert_eq!(listed(&ev), vec![("o".into(), 0), ("p".into(), 0), ("c".into(), 1), ("g".into(), 2)]);
        assert_eq!(sub_rows(&ev)[2].parent_title, "Move house");
        // a parent filtered out or deleted: the subtask is at the top level
        assert_eq!(listed(&ev[..2]), vec![("c".into(), 0), ("o".into(), 0)]);
        // a bare relation is a parent (RFC 5545); a sibling relation is not
        let mut bare = sub_task("c", "x", None, None);
        bare["relatedTo"] = json!({"uid-p": {"@type": "Relation"}});
        assert_eq!(task_parent_uid(&bare), "uid-p");
        bare["relatedTo"] = json!({"uid-p": {"@type": "Relation", "relation": {"sibling": true}}});
        assert_eq!(task_parent_uid(&bare), "");
        // another account's uid is another task
        let mut far = sub_task("c", "x", None, Some("p"));
        far["calendarIds"] = json!({"b~c1": true});
        assert_eq!(listed(&[far, sub_task("p", "y", None, None)]).iter().map(|r| r.1).collect::<Vec<_>>(), vec![0, 0]);
    }

    #[test]
    fn a_loop_of_parents_lists_at_the_top_level() {
        let ev = [sub_task("a", "A", None, Some("b")), sub_task("b", "B", None, Some("a")), sub_task("s", "S", None, Some("s"))];
        assert_eq!(listed(&ev), vec![("a".into(), 0), ("b".into(), 0), ("s".into(), 0)]);
    }

    #[test]
    fn parent_choices_keep_to_the_list_and_never_loop() {
        let mut other = sub_task("x", "Elsewhere", None, None);
        other["calendarIds"] = json!({"a~c2": true});
        let mut ev = vec![sub_task("p", "Parent", None, None), sub_task("c", "Child", None, Some("p")), sub_task("g", "Grandchild", None, Some("c")), sub_task("q", "Other", None, None), other];
        // a done grandchild a Pending filter hides still may not become the parent
        ev[2]["progress"] = json!("completed");
        let links = task_links(&ev);
        let uids = |id: &str| { let mut v: Vec<String> = parent_choices(&links, id).into_iter().map(|c| c.0).collect(); v.sort(); v };
        // not itself, not its subtasks (nor theirs), not another list
        assert_eq!(uids("p"), vec!["uid-q"]);
        assert_eq!(uids("c"), vec!["uid-p", "uid-q"]);
        assert_eq!(uids("g"), vec!["uid-c", "uid-p", "uid-q"]);
        // a parent in another list is named, not dropped
        let mut moved = ev.clone();
        moved[0]["calendarIds"] = json!({"a~c2": true});
        assert_eq!(linked_title(&task_links(&moved), "a~c1", "uid-p"), "Parent");
        assert_eq!(linked_title(&task_links(&moved), "b~c1", "uid-p"), "");
    }

    #[test]
    fn an_open_subtask_of_a_done_task_lists_in_its_own_group() {
        let mut ev = vec![sub_task("p", "Parent", None, None), sub_task("c", "Open child", None, Some("p")), sub_task("d", "Done child", None, Some("p")), sub_task("g", "Grandchild", None, Some("c"))];
        ev[0]["progress"] = json!("completed");
        ev[2]["progress"] = json!("completed");
        let rows = sub_rows(&ev);
        let groups = task_groups(&rows, |t| if t.finished { 3 } else { 2 });
        let got: Vec<(&str, usize, i32)> = rows.iter().zip(&groups).map(|(t, g)| (t.id.as_str(), g.0, g.1)).collect();
        // the open child is not pulled into Done; its own child stays under it
        assert!(got.contains(&("p", 3, 0)) && got.contains(&("d", 3, 1)) && got.contains(&("c", 2, 0)) && got.contains(&("g", 2, 1)), "{got:?}");
    }

    #[test]
    fn a_repeating_task_can_be_a_parent() {
        let mut p = sub_task("p", "Weekly review", Some("2026-11-02T00:00:00"), None);
        p["start"] = json!("2026-11-02T00:00:00");
        p["recurrenceRules"] = json!([{"@type": "RecurrenceRule", "frequency": "weekly"}]);
        let ev = [p, sub_task("c", "Clear the inbox", None, Some("p"))];
        assert_eq!(listed(&ev), vec![("p".into(), 0), ("c".into(), 1)]);
        let (_, t) = new_subtask(&ev[0], "Another").unwrap();
        assert_eq!(task_parent_uid(&t), "uid-p");
    }

    #[test]
    fn subtask_link_round_trips_through_the_editor() {
        let mut t = sub_task("c", "Child", None, Some("p"));
        t["relatedTo"]["uid-other"] = json!({"@type": "Relation", "relation": {"sibling": true}});
        let old = task_form(Some(&t));
        assert_eq!((old.uid.as_str(), old.parent.as_str()), ("uid-c", "uid-p"));
        // an untouched link is not written
        assert!(!task_patch(&old, &old.clone(), "UTC").contains_key("relatedTo"));
        // a new parent replaces the old link; other apps' links stay
        let new = TaskForm { parent: "uid-q".into(), ..old.clone() };
        let p = task_patch(&old, &new, "UTC");
        assert_eq!(p["relatedTo"], json!({"uid-q": {"@type": "Relation", "relation": {"parent": true}}, "uid-other": {"@type": "Relation", "relation": {"sibling": true}}}));
        let mut after = t.clone();
        after["relatedTo"] = p["relatedTo"].clone();
        assert_eq!(task_form(Some(&after)).parent, "uid-q");
        // cleared: only the other link is left; with none left, null
        let none = TaskForm { parent: String::new(), ..old.clone() };
        assert_eq!(task_patch(&old, &none, "UTC")["relatedTo"], json!({"uid-other": {"@type": "Relation", "relation": {"sibling": true}}}));
        let plain = task_form(Some(&sub_task("c", "Child", None, Some("p"))));
        assert_eq!(task_patch(&plain, &TaskForm { parent: String::new(), ..plain.clone() }, "UTC")["relatedTo"], Value::Null);
        // never its own parent
        assert!(!task_patch(&old, &TaskForm { parent: "uid-c".into(), ..old.clone() }, "UTC").contains_key("relatedTo"));
    }

    #[test]
    fn a_new_subtask_goes_in_its_parents_list_linked_to_it() {
        let (list, t) = new_subtask(&sub_task("p", "Move house", None, None), " Book the van ").unwrap();
        assert_eq!(list, "a~c1");
        assert_eq!(t["title"], "Book the van");
        assert_eq!(t["relatedTo"], json!({"uid-p": {"@type": "Relation", "relation": {"parent": true}}}));
        assert_eq!(task_parent_uid(&t), "uid-p");
        assert_eq!(new_subtask(&sub_task("p", "x", None, None), "  ").unwrap_err(), "The subtask has no title.");
        let mut no_uid = sub_task("p", "x", None, None);
        no_uid["uid"] = Value::Null;
        assert!(new_subtask(&no_uid, "y").unwrap_err().contains("no uid"));
    }

    #[test]
    fn completing_or_deleting_a_parent_leaves_its_subtasks() {
        // Bulwark: a tick changes only that task; a deleted parent's subtasks list at the top level
        let ev = vec![sub_task("p", "Parent", None, None), sub_task("c", "Child", None, Some("p"))];
        let patch = series_progress_patch(&ev[0], Map::from_iter([("progress".into(), json!("completed"))]));
        assert_eq!(patch.keys().collect::<Vec<_>>(), vec!["progress"]);
        let mut done = ev.clone();
        done[0]["progress"] = json!("completed");
        assert!(sub_rows(&done).iter().find(|t| t.id == "c").is_some_and(|t| !t.done && t.depth == 1));
        assert_eq!(listed(&ev[1..]), vec![("c".into(), 0)]);
    }

    #[test]
    fn utc_z_starts_are_normalized_on_import_and_subscription_while_floating_and_all_day_stay() {
        // Z-suffixed start with no timeZone -> LocalDateTime + Etc/UTC
        let z_ev = json!({"@type": "Event", "uid": "dinner", "title": "Christmas Dinner",
            "start": "2026-12-26T00:00:00Z", "duration": "PT1H", "showWithoutTime": false});
        let imp = sanitize_import(&z_ev, "cal");
        assert_eq!(imp["start"], "2026-12-26T00:00:00");
        assert_eq!(imp["timeZone"], "Etc/UTC");
        let feed = sanitize_feed(&z_ev, "cal");
        assert_eq!(feed["start"], "2026-12-26T00:00:00");
        assert_eq!(feed["timeZone"], "Etc/UTC");

        // parsed_calendar and parsed_blob also normalize Z-suffixed starts.
        let parsed = parsed_calendar(&json!({"parsed": {"b": [z_ev.clone()]}}), "b").unwrap();
        assert_eq!(parsed[0]["start"], "2026-12-26T00:00:00");
        assert_eq!(parsed[0]["timeZone"], "Etc/UTC");
        let blob = parsed_blob(&json!({"parsed": {"b": z_ev.clone()}}), "b").unwrap();
        assert_eq!(blob[0]["start"], "2026-12-26T00:00:00");
        assert_eq!(blob[0]["timeZone"], "Etc/UTC");

        // Floating time (no Z, no zone) and all-day events stay untouched.
        let floating = sanitize_import(&json!({"@type": "Event", "uid": "f", "start": "2026-12-26T09:00:00", "duration": "PT1H"}), "cal");
        assert_eq!(floating["start"], "2026-12-26T09:00:00");
        assert!(floating.get("timeZone").is_none());
        let all_day = sanitize_import(&json!({"@type": "Event", "uid": "a", "start": "2026-12-25T00:00:00", "duration": "P1D", "showWithoutTime": true}), "cal");
        assert_eq!(all_day["start"], "2026-12-25T00:00:00");
        assert_eq!(all_day["showWithoutTime"], true);
        assert!(all_day.get("timeZone").is_none());

        // Reconciling a raw .ics feed with X-WR-TIMEZONE fixes DTSTART:...Z without touching TZID or VALUE=DATE.
        let ics = [
            "BEGIN:VCALENDAR", "VERSION:2.0", "X-WR-TIMEZONE:America/Toronto",
            "BEGIN:VEVENT", "UID:dinner", "DTSTART:20261226T000000Z", "DTEND:20261226T010000Z", "SUMMARY:Dinner", "END:VEVENT",
            "BEGIN:VEVENT", "UID:zoned", "DTSTART;TZID=America/Toronto:20261221T090000", "DTEND;TZID=America/Toronto:20261221T100000", "SUMMARY:Standup", "END:VEVENT",
            "BEGIN:VEVENT", "UID:day", "DTSTART;VALUE=DATE:20261225", "DTEND;VALUE=DATE:20261226", "SUMMARY:Holiday", "END:VEVENT",
            "BEGIN:VEVENT", "UID:float", "DTSTART:20261227T080000", "DTEND:20261227T090000", "SUMMARY:Float", "END:VEVENT",
            "END:VCALENDAR",
        ].join("\r\n");
        let mut from_server = vec![
            json!({"uid": "dinner", "start": "2026-12-26T00:00:00", "timeZone": "America/Toronto", "duration": "PT1H", "showWithoutTime": false}),
            json!({"uid": "zoned", "start": "2026-12-21T09:00:00", "timeZone": "America/Toronto", "duration": "PT1H", "showWithoutTime": false}),
            json!({"uid": "day", "start": "2026-12-25T00:00:00", "duration": "P1D", "showWithoutTime": true}),
            json!({"uid": "float", "start": "2026-12-27T08:00:00", "duration": "PT1H", "showWithoutTime": false}),
        ];
        reconcile_ics_utc_times(&mut from_server, &ics);
        assert_eq!(from_server[0]["start"], "2026-12-26T00:00:00");
        assert_eq!(from_server[0]["timeZone"], "Etc/UTC");
        assert_eq!(from_server[1]["timeZone"], "America/Toronto");
        assert_eq!(from_server[2]["showWithoutTime"], true);
        assert!(from_server[2].get("timeZone").is_none());
        assert!(from_server[3].get("timeZone").is_none());

        // feed_patch treats UTC and Etc/UTC as the same zone so refresh stays read-only.
        let mut stored_utc = sanitize_feed(&z_ev, "cal");
        stored_utc["timeZone"] = json!("UTC");
        assert!(feed_patch(&z_ev, &stored_utc, "cal").is_empty());
    }

    #[test]
    #[ignore = "requires Stalwart on the configured disposable port"]
    fn live_ics_utc_z_import() {
        let password = std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("MDMAIL_TEST_ALICE_PASSWORD");
        let c = crate::live_stalwart::connect("alice@barbican.test", &password);
        let acc = c.account_for(CAL);
        let tag = format!("ics-utc-z-{}", chrono::Utc::now().timestamp_millis());
        let reply = c.call(json!([["Calendar/set", {"accountId": acc, "create": {"fixture": {"name": &tag}}}, "c"]])).unwrap();
        let cal_id = reply[0][1]["created"]["fixture"]["id"].as_str().expect("fixture calendar id").to_string();
        struct Cleanup<'a>(&'a Client, &'a str, &'a str);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.call(json!([["Calendar/set", {"accountId": self.1, "destroy": [self.2], "onDestroyRemoveEvents": true}, "d"]]));
            }
        }
        let _cleanup = Cleanup(&c, &acc, &cal_id);

        let ics = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//mdmail//UTC Z Fixture//EN\r\nX-WR-TIMEZONE:America/Toronto\r\n\
             BEGIN:VEVENT\r\nUID:{tag}\r\nDTSTAMP:20261201T000000Z\r\nDTSTART:20261226T000000Z\r\nDTEND:20261226T010000Z\r\nSUMMARY:UTC Z Dinner\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        // 1. Inspect raw CalendarEvent/parse output from Stalwart.
        let (blob, _) = c.upload_to(&acc, ics.clone().into_bytes(), "text/calendar").expect("upload .ics");
        let raw_parse = c.call(json!([["CalendarEvent/parse", {"accountId": acc, "blobIds": [blob]}, "p"]])).expect("raw CalendarEvent/parse");
        let raw_ev = &raw_parse[0][1]["parsed"][&blob];
        eprintln!("Stalwart raw CalendarEvent/parse for DTSTART:20261226T000000Z: {raw_ev}");

        // 2. Parse and import through mdmail's own code.
        let parsed = parse_ics(&c, ics.into_bytes()).expect("parse_ics");
        assert_eq!(parsed.len(), 1);
        eprintln!("mdmail parse_ics normalized: start={}, timeZone={}", parsed[0]["start"], parsed[0]["timeZone"]);
        let res = import_events(&c, &cal_id, parsed, true).expect("import_events");
        assert_eq!((res.created, res.failed.len()), (1, 0), "import failed: {}", import_summary(&res));

        // 3. Read back the stored event from Stalwart and check what mdmail displays.
        let ids = c.query_all("CalendarEvent/query", &acc, json!({"filter": {"uid": &tag}})).expect("query imported event");
        let stored = c.get_all("CalendarEvent/get", &acc, &ids, None).expect("get imported event").remove(0);
        eprintln!("Stalwart stored event: start={}, timeZone={}, showWithoutTime={}, utcStart={}",
            stored["start"], stored["timeZone"], stored["showWithoutTime"], stored["utcStart"]);
        assert_eq!(stored["start"], "2026-12-26T00:00:00");
        assert!(stored["timeZone"].as_str().is_some_and(is_utc_zone), "expected UTC timeZone, got {}", stored["timeZone"]);
        assert_ne!(stored["showWithoutTime"], true);

        let from = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let occs = calendar::expand(&[stored], &[], &calendar::cal_prefs(), from, to);
        assert_eq!(occs.len(), 1);
        let expected_local = chrono::TimeZone::with_ymd_and_hms(&chrono::Utc, 2026, 12, 26, 0, 0, 0)
            .single().unwrap().with_timezone(&Local).naive_local();
        eprintln!("mdmail displayed local start={}, expected local start={} (UTC 2026-12-26T00:00:00Z)", occs[0].start, expected_local);
        assert_eq!(occs[0].start, expected_local);
    }

    #[test]
    fn html_task_notes_show_as_text_and_save_plain_only_when_edited() {
        let html_task = json!({
            "id": "t-html", "@type": "Task", "title": "Review spec",
            "description": "<p>Check <b>section 2</b><br/>and sign &amp; return.</p>",
            "descriptionContentType": "text/html",
            "priority": 5, "progress": "needs-action", "calendarIds": {"c1": true}
        });
        let (rows, _) = tasks_view(&[html_task.clone()], &[], &Default::default(), 0, None, d("2026-12-20"), &crate::cal_fmt::DateFmt::default());
        assert_eq!(rows[0].notes, "Check section 2");
        let old = task_form(Some(&html_task));
        assert_eq!(old.notes, "Check section 2\nand sign & return.");
        assert!(old.has_description_type);

        // Editing another field leaves HTML description and its content type untouched.
        let mut other = old.clone();
        other.priority = 1;
        let p = task_patch(&old, &other, "UTC");
        assert_eq!(p.keys().collect::<Vec<_>>(), ["priority"]);
        assert!(!p.contains_key("description") && !p.contains_key("descriptionContentType"));

        // Editing the notes writes plain text and switches descriptionContentType to text/plain.
        let mut edited = old.clone();
        edited.notes = "Check section 3.".into();
        let p = task_patch(&old, &edited, "UTC");
        assert_eq!(p["description"], "Check section 3.");
        assert_eq!(p["descriptionContentType"], "text/plain");

        // Plain task without descriptionContentType does not add one.
        let plain = json!({"id": "t-plain", "@type": "Task", "title": "Plain", "description": "Old", "calendarIds": {"c1": true}});
        let plain_old = task_form(Some(&plain));
        let mut plain_new = plain_old.clone();
        plain_new.notes = "New".into();
        let p = task_patch(&plain_old, &plain_new, "UTC");
        assert_eq!(p["description"], "New");
        assert!(!p.contains_key("descriptionContentType"));
    }
}
