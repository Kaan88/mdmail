//! Calendar logic: JMAP for Calendars (CalendarEvent / Calendar), the ranges and layout of the
//! Day / Week / Month / Agenda / Tasks views, client-side recurrence expansion on each
//! event's own clock (recurrence.rs, like Bulwark's expansion fallback), calendars shared with
//! the user from other accounts (with per-viewer colours, Bulwark sharedCalendarColors), the
//! contact birthday calendar and task chips. The editor lives in cal_editor.rs, reminders in
//! reminders.rs, agenda / tasks / import / subscriptions in cal_extra.rs.
use crate::jmap::Client;
use crate::recurrence::{self, parse_local};
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, Timelike};
use serde_json::{json, Value};
use crate::ui_types::Color;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const HOUR_PX: f32 = 56.0;
pub const CAL: &str = "urn:ietf:params:jmap:calendars";
pub const BIRTHDAY_CAL: &str = "__birthday-calendar__";

/// One thing on the grid: an occurrence of an event, a task's due date or a birthday.
#[derive(Clone, Debug, PartialEq)]
pub struct Occ {
    /// What the views hand back: the event id, "id|recurrenceId" for an occurrence of a series,
    /// "task:ID" or "bday:KEY".
    pub id: String,
    /// the event it comes from, and the occurrence's recurrence id
    #[allow(dead_code)]
    pub base: String,
    #[allow(dead_code)]
    pub rid: Option<String>,
    pub title: Arc<str>,
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub all_day: bool,
    pub calendar: String,
    pub location: Arc<str>,
    /// 0 event, 1 task, 2 birthday
    pub kind: u8,
    pub done: bool,
}

/// Which range expansions may still be drawn. Each ask takes a number; a result is drawn only
/// while no newer ask has started (the user left that range), and an expansion invalidated by a
/// local change is never drawn (a new one follows it). The glance tile reads the drawn
/// occurrences, so it is refreshed exactly when a result is drawn.
#[derive(Default, Debug)]
pub struct Landings { newest: u64, drawn: u64, glance_due: bool }

impl Landings {
    /// A new expansion starts: only its result may be drawn.
    pub fn begin(&mut self) -> u64 { self.newest = self.newest.wrapping_add(1); self.newest }

    /// The events changed under the running expansion (a local move): drop its result, a new
    /// expansion follows.
    pub fn invalidate(&mut self) { self.newest = self.newest.wrapping_add(1); }

    /// A result lands: `true` (and the glance is now behind) when it is still the newest ask.
    pub fn land(&mut self, gen: u64) -> bool {
        if gen != self.newest { return false; }
        self.drawn = self.drawn.wrapping_add(1);
        self.glance_due = true;
        true
    }

    /// What was drawn reached the glance tile.
    pub fn glance_refreshed(&mut self) { self.glance_due = false; }
}

const PALETTE: [u32; 8] = [0x3b82f6, 0x22c55e, 0xf97316, 0xa855f7, 0xec4899, 0x14b8a6, 0xeab308, 0xef4444];

/// Calendar colours drawn as the design's meaning tints: reds and pinks become rose, oranges and
/// yellows amber, greens and teals mint, blues sky (Theme.tint-bg/fg map these four exactly).
/// Purples, greys and anything else keep their own colour and get the generic tint treatment.
fn snap(c: Color) -> Color {
    let (r, g, b) = (c.red() as f32 / 255.0, c.green() as f32 / 255.0, c.blue() as f32 / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    if mx - mn < 0.15 { return c; }
    let d = mx - mn;
    let h = if mx == r { 60.0 * (((g - b) / d).rem_euclid(6.0)) } else if mx == g { 60.0 * ((b - r) / d + 2.0) } else { 60.0 * ((r - g) / d + 4.0) };
    let hex = match h as i32 {
        // rose beside the terracotta brand (the old crimson #f0577a is gone from the palette)
        0..=14 | 320..=360 => 0xe5677c,
        15..=69 => 0xfbbf24,
        70..=189 => 0x34d399,
        190..=254 => 0x60a5fa,
        _ => return c,
    };
    Color::from_argb_encoded(0xff000000 | hex)
}

pub fn hex_color(s: &str) -> Option<Color> {
    let s = s.trim().trim_start_matches('#');
    let s = if s.len() == 3 { s.chars().flat_map(|c| [c, c]).collect::<String>() } else { s.to_string() };
    (s.len() == 6).then(|| u32::from_str_radix(&s, 16).ok()).flatten().map(|v| Color::from_argb_encoded(0xff000000 | v))
}

/// An event's colour of its own (JSCalendar `color`, as `#rrggbb`), drawn as the user picked it
/// (not snapped to the meaning tints, which would make several picks look the same); None: its
/// calendar's colour.
pub fn event_color(e: &Value) -> Option<Color> { e["color"].as_str().and_then(hex_color) }

/// Bulwark sharedCalendarColorKey: `${localAccount}|${account}|${id}`.
pub const SHARED_COLORS: &str = "sharedCalendarColors";

pub fn shared_color_key(login: &str, account: &str, id: &str) -> String { format!("{login}|{account}|{id}") }

pub fn login_colors(value: Option<&Value>, login: &str) -> Value {
    let prefix = format!("{login}|");
    Value::Object(value.and_then(Value::as_object).into_iter().flatten().filter_map(|(key, color)| {
        Some((key.strip_prefix(&prefix)?.to_owned(), color.clone()))
    }).collect())
}

pub fn checked_colors(value: &Value) -> Option<Value> {
    if value.is_null() { return Some(json!({})); }
    let map = value.as_object()?;
    let valid: serde_json::Map<_, _> = map.iter().filter(|(key, color)| {
        key.split_once('|').is_some_and(|(account, id)| !account.is_empty() && !id.is_empty() && !id.contains('|'))
            && color.as_str().and_then(hex_color).is_some()
    }).map(|(key, color)| (key.clone(), color.clone())).collect();
    (map.is_empty() || !valid.is_empty()).then_some(Value::Object(valid))
}

pub fn with_login_colors(value: Option<&Value>, login: &str, replacement: &Value) -> Value {
    let mut all = value.and_then(Value::as_object).cloned().unwrap_or_default();
    let prefix = format!("{login}|");
    all.retain(|key, _| !key.starts_with(&prefix));
    if let Some(colors) = replacement.as_object() {
        all.extend(colors.iter().map(|(key, color)| (format!("{prefix}{key}"), color.clone())));
    }
    Value::Object(all)
}

/// The colour a calendar is drawn in: the per-viewer colour of a shared one, else its own
/// (snapped to the meaning tints), else one of the palette by position.
pub fn color_for(cals: &[Value], id: &str) -> Color {
    if id == BIRTHDAY_CAL {
        return hex_color(&crate::settings::str_pref("birthdayCalendarColor", "#eab308")).unwrap_or(Color::from_rgb_u8(0xea, 0xb3, 0x08));
    }
    let i = cals.iter().position(|c| c["id"] == id).unwrap_or(0);
    let c = cals.get(i);
    if let Some(over) = c.and_then(|c| c["_color"].as_str()).and_then(hex_color) { return over; }
    snap(c.and_then(|c| c["color"].as_str()).and_then(hex_color).unwrap_or_else(|| Color::from_argb_encoded(0xff000000 | PALETTE[i % PALETTE.len()])))
}

/// Calendar display prefs (Bulwark keys: firstDayOfWeek, showWeekNumbers, calendarLimitHours,
/// calendarDayStartHour/EndHour, calendarHideNonWorkingDays + calendarWorkingDays,
/// showTimeInMonthView, calendarTintedEvents).
#[derive(Clone, Debug, PartialEq)]
pub struct CalPrefs {
    pub first_dow: u32, // 0 = Sunday, 1 = Monday, 6 = Saturday (Date.getDay numbering)
    pub week_numbers: bool,
    /// The hours the day and week grids draw: calendarDayStartHour..calendarDayEndHour while
    /// calendarLimitHours is on (and the range is a valid part of the day), else 0..24.
    pub hour_from: i32,
    pub hour_to: i32,
    /// calendarDayStartHour as set: the first hour of a limited grid, and where a whole-day grid
    /// opens (an hour above it).
    pub day_start: i32,
    pub hide_non_working: bool,
    pub working: Vec<u32>,
    pub time_in_month: bool,
    pub tinted: bool,
    pub h12: bool,
    /// calendarMonthTimedEvents: 0 bar, 1 coloured text, 2 dot and text
    pub month_timed: i32,
    /// calendarFreeScroll
    pub free_scroll: bool,
    /// calendarHoverPreview delay in ms; -1 = off
    pub hover_delay: i32,
    /// calendarNarrowWeekAllDays
    pub narrow_all_days: bool,
    /// enableCalendarTasks, showTasksOnCalendar, showBirthdayCalendar
    pub tasks: bool,
    pub tasks_on_calendar: bool,
    pub birthdays: bool,
    /// Calendar opens in (Bulwark's persisted viewMode): "month", "week", "day" or "agenda".
    pub view_mode: String,
    /// defaultEventLength: how long a new event lasts, in minutes (one of [`EVENT_LENGTHS`]).
    pub event_length: i64,
}

/// The lengths "Default event length" offers, in minutes (Bulwark EVENT_LENGTHS).
pub const EVENT_LENGTHS: [i64; 6] = [15, 30, 45, 60, 90, 120];

/// A length the setting offers, else an hour (Bulwark eventLengthMs).
pub fn event_length_of(v: Option<&serde_json::Value>) -> i64 {
    v.and_then(|v| v.as_i64()).filter(|m| EVENT_LENGTHS.contains(m)).unwrap_or(60)
}

/// The setting's choice as Bulwark words it ("30 minutes", "1 hour", "1.5 hours").
pub fn event_length_label(m: i64) -> &'static str {
    match m { 15 => "15 minutes", 30 => "30 minutes", 45 => "45 minutes", 90 => "1.5 hours", 120 => "2 hours", _ => "1 hour" }
}

impl CalPrefs {
    /// The weekdays (0 = Sunday) the week view keeps, or None for all seven (Bulwark
    /// `resolveWorkingDays`, lib/calendar-display-range.ts:41): only while non-working days are
    /// hidden, and an empty or full selection keeps every day.
    pub fn shown_weekdays(&self) -> Option<Vec<u32>> {
        if !self.hide_non_working { return None; }
        let mut d: Vec<u32> = self.working.iter().copied().filter(|d| *d < 7).collect();
        d.sort_unstable();
        d.dedup();
        if d.is_empty() || d.len() == 7 { None } else { Some(d) }
    }
}

/// Days the week view shows: all seven, or three at a time in a narrow pane (under 1000px wide;
/// Bulwark, like Google Calendar) unless calendarNarrowWeekAllDays.
pub fn week_days_shown(narrow: bool) -> i64 {
    if narrow && !cal_prefs().narrow_all_days { 3 } else { 7 }
}

/// The setting Calendar opens in: the view the Calendar screen opens in, which is also the
/// last of Month, Week, Day and Agenda picked there (Bulwark keeps one viewMode for both, on the
/// device: never synced).
pub const VIEW_MODE_KEY: &str = "calendarViewMode";

/// A stored viewMode, or Month (Bulwark getSafeCalendarViewMode).
pub fn view_mode(v: &str) -> &'static str {
    match v { "week" => "week", "day" => "day", "agenda" => "agenda", _ => "month" }
}

/// Bulwark calendarHoverPreview values.
fn hover_delay(v: &str) -> i32 {
    match v { "off" => -1, "instant" => 0, "delay-1s" => 1000, "delay-2s" => 2000, _ => 500 }
}

/// Bulwark calendarMonthTimedEvents values.
fn month_timed(v: &str) -> i32 {
    match v { "text" => 1, "dot" => 2, _ => 0 }
}

pub fn cal_prefs() -> CalPrefs { cal_prefs_of(&crate::settings::Settings::load()) }

/// [`cal_prefs`] of the settings `p` (the page's test hands its own).
pub fn cal_prefs_of(p: &crate::settings::Settings) -> CalPrefs {
    let limit = p.bool("calendarLimitHours", crate::settings::default_bool("calendarLimitHours"));
    let start = p.int("calendarDayStartHour", 8).clamp(0, 23) as i32;
    let end = p.int("calendarDayEndHour", 20).clamp(1, 24) as i32;
    // Bulwark resolveDisplayHours (lib/calendar-display-range.ts:21): an end not after the start
    // shows the whole day
    let (hour_from, hour_to) = if limit && end > start { (start, end) } else { (0, 24) };
    let working: Vec<u32> = p.prefs.get("calendarWorkingDays").and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|d| d.as_u64()).map(|d| d as u32 % 7).collect())
        .unwrap_or_else(|| vec![1, 2, 3, 4, 5]);
    CalPrefs {
        first_dow: match p.int("firstDayOfWeek", 1) { 0 => 0, 6 => 6, _ => 1 },
        week_numbers: p.bool("showWeekNumbers", false),
        hour_from, hour_to, day_start: start,
        hide_non_working: p.bool("calendarHideNonWorkingDays", false),
        working,
        time_in_month: p.bool("showTimeInMonthView", false),
        tinted: p.bool("calendarTintedEvents", true),
        h12: p.str("timeFormat", "24h") == "12h",
        month_timed: month_timed(&p.str("calendarMonthTimedEvents", "bar")),
        free_scroll: p.bool("calendarFreeScroll", true),
        hover_delay: hover_delay(&p.str("calendarHoverPreview", "delay-500ms")),
        narrow_all_days: p.bool("calendarNarrowWeekAllDays", false),
        tasks: p.bool("enableCalendarTasks", true),
        tasks_on_calendar: p.bool("showTasksOnCalendar", true),
        birthdays: p.bool("showBirthdayCalendar", false),
        view_mode: view_mode(&p.str(VIEW_MODE_KEY, "month")).to_string(),
        event_length: event_length_of(p.prefs.get("defaultEventLength")),
    }
}

/// The first day of the week `d` is in (firstDayOfWeek).
pub fn week_start(d: NaiveDate) -> NaiveDate {
    let first = cal_prefs().first_dow;
    let dow = d.weekday().num_days_from_sunday();
    d - Duration::days(((dow + 7 - first) % 7) as i64)
}

pub fn fmt_time(t: NaiveDateTime, h12: bool) -> String {
    crate::cal_fmt::DateFmt { h12, ..Default::default() }.time(t)
}

pub fn h12() -> bool { crate::settings::h12() }

/// The day columns of the Day / Week view: every date of the range [from, to).
pub fn day_columns(from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    (0..(to - from).num_days().max(1)).map(|i| from + Duration::days(i)).collect()
}

pub const AGENDA_DAYS: i64 = 30;

/// The dates [from, to) a view (0 day, 1 week, 2 month, 3 agenda, 4 tasks) shows around `a`;
/// `narrow`: the pane is under 1000px wide.
pub fn range_of(a: NaiveDate, view: i32, narrow: bool) -> (NaiveDate, NaiveDate) {
    match view {
        0 => (a, a + Duration::days(1)),
        1 if week_days_shown(narrow) < 7 => (a, a + Duration::days(week_days_shown(narrow))),
        1 => { let s = week_start(a); (s, s + Duration::days(7)) }
        3 => (a, a + Duration::days(AGENDA_DAYS)),
        _ => {
            let first = a.with_day(1).unwrap();
            let s = week_start(first);
            (s, s + Duration::days(42))
        }
    }
}

/// Where a navigation `how` ("today", "prev", "next", "mini-prev", "mini-next", "rerender" or a
/// date) moves the anchor `a` of `view`.
pub fn nav_anchor(a: NaiveDate, view: i32, how: &str, narrow: bool) -> NaiveDate {
    match how {
        "today" => Local::now().date_naive(),
        "prev" => match view { 0 => a - Duration::days(1), 1 => a - Duration::days(week_days_shown(narrow)), 3 => a - Duration::days(AGENDA_DAYS), _ => (a.with_day(1).unwrap() - Duration::days(1)).with_day(1).unwrap() },
        "next" => match view { 0 => a + Duration::days(1), 1 => a + Duration::days(week_days_shown(narrow)), 3 => a + Duration::days(AGENDA_DAYS), _ => (a.with_day(28).unwrap() + Duration::days(7)).with_day(1).unwrap() },
        // the pane changed width: same dates, drawn again
        "rerender" => a,
        "mini-prev" => (a.with_day(1).unwrap() - Duration::days(1)).with_day(1).unwrap(),
        "mini-next" => (a.with_day(28).unwrap() + Duration::days(7)).with_day(1).unwrap(),
        d => NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap_or(a),
    }
}

/// The header title of a view's range: "Monday 16 November", "16 – 22 November",
/// "Nov 16 – Dec 15, 2026", "Tasks", "November 2026".
pub fn range_title(view: i32, a: NaiveDate, from: NaiveDate, to: NaiveDate, week_numbers: bool) -> String {
    match view {
        0 => {
            let t = a.format("%A %-d %B").to_string();
            if week_numbers { format!("{t}  ·  Week {}", a.iso_week().week()) } else { t }
        }
        // design: "16 – 22 November", "30 November – 6 December"
        1 => {
            let last = to - Duration::days(1);
            if from.month() == last.month() { format!("{} – {}", from.day(), last.format("%-d %B")) }
            else { format!("{} – {}", from.format("%-d %B"), last.format("%-d %B")) }
        }
        3 => format!("{} – {}", from.format("%b %-d"), (to - Duration::days(1)).format("%b %-d, %Y")),
        4 => "Tasks".to_string(),
        _ => a.format("%B %Y").to_string(),
    }
}

// ---------------- ids across accounts ----------------

/// Ids of other accounts (calendars shared with the user) carry their account: "ACC~id".
pub fn ns(primary: &str, acc: &str, id: &str) -> String {
    if acc == primary || acc.is_empty() { id.to_string() } else { format!("{acc}~{id}") }
}

/// (account, server id) of a namespaced id; the primary account for a plain one.
pub fn split_ns(id: &str) -> (Option<String>, String) {
    match id.split_once('~') { Some((a, i)) => (Some(a.to_string()), i.to_string()), None => (None, id.to_string()) }
}

/// The server account and id of an event or calendar id as the app holds it.
pub fn server_ref(c: &Client, id: &str) -> (String, String) {
    let (a, i) = split_ns(id);
    (a.unwrap_or_else(|| c.account_for(CAL)), i)
}

/// An event's calendarIds with the namespace taken off (for writing to its account).
pub fn server_calendar_ids(ids: &Value) -> Value {
    let m: serde_json::Map<String, Value> = ids.as_object().map(|o| o.iter().map(|(k, v)| (split_ns(k).1, v.clone())).collect()).unwrap_or_default();
    Value::Object(m)
}

/// The base event id of an id the views hand back ("id|recurrenceId" for an occurrence).
pub fn base_id(id: &str) -> &str { id.split('|').next().unwrap_or(id) }

/// The recurrence id in an id the views hand back.
pub fn rid_of(id: &str) -> Option<&str> { id.split_once('|').map(|(_, r)| r) }

/// The login’s own calendar account.
pub fn calendar_accounts(c: &Client) -> Vec<(String, String, bool)> {
    c.personal_account_for(CAL).map(|account| (account, String::new(), true)).into_iter().collect()
}

// ---------------- loading ----------------

/// What a full load read: the calendars and events of every calendar account (ids namespaced),
/// the (type, account, state) each read was taken at, and whether every account was read and gave
/// its states (push can only keep the data fresh when it was).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded { pub cals: Vec<Value>, pub events: Vec<Value>, pub states: Vec<(String, String, String)>, pub complete: bool }

/// Read every calendar and event of every calendar account (blocking: call off the UI thread).
/// Reads and retains live states only for the login’s own calendar account.
pub fn fetch_all(c: &Client) -> Result<Loaded, String> {
    let tz = crate::platform::local_tz();
    let primary = c.account_for(CAL);
    let mut states: Vec<(String, String, String)> = vec![];
    let mut complete = true;
    let mut cals = vec![];
    let mut events = vec![];
    let colors = crate::settings::snapshot().get(SHARED_COLORS).cloned().unwrap_or(json!({}));
    for (acc, name, is_primary) in calendar_accounts(c) {
        let r = c.request(json!([["Calendar/get", {"accountId": acc, "ids": null, "properties": CAL_PROPS}, "c"]]))?;
        if r.first().is_none_or(|x| x[0] == "error") {
            if is_primary { return Err(crate::jmap::method_error(&r.first().map(|x| x[1].clone()).unwrap_or(json!({})))); }
            complete = false;
            continue;
        }
        let mut list = r[0][1]["list"].as_array().cloned().unwrap_or_default();
        list.sort_by_key(|x| (x["sortOrder"].as_i64().unwrap_or(0), x["name"].as_str().unwrap_or("").to_lowercase()));
        for cal in list { cals.push(prepare_calendar(cal, c.login_key(), &primary, &acc, (!is_primary).then_some(name.as_str()), &colors)); }
        // live updates (livesync): the states the data is read at, the events' taken before
        // their read; kept only once this account's read went through
        let ev_state = crate::livesync::state_of(c, "CalendarEvent", &acc);
        let cal_state = r[0][1]["state"].as_str().map(String::from);
        // every id (paged), then the events in maxObjectsInGet chunks: one back-referenced
        // CalendarEvent/get of 5000 ids is over Stalwart's limit (requestTooLarge)
        let ids = match c.query_all("CalendarEvent/query", &acc, json!({"timeZone": tz})) {
            Ok(ids) => ids,
            Err(e) if is_primary => return Err(e),
            Err(_) => { complete = false; continue; }
        };
        // all properties: the local Stalwart (v1.2.1 fork) leaves recurrenceRules out of a get that
        // names its properties, so every repeating event would show once
        let got = match c.get_all("CalendarEvent/get", &acc, &ids, None) {
            Ok(v) => v,
            Err(e) if is_primary => return Err(e),
            Err(_) => { complete = false; continue; }
        };
        for mut e in got {
            namespace_event(&mut e, &primary, &acc);
            events.push(e);
        }
        if let (Some(cs), Some(es)) = (cal_state, ev_state) {
            states.push(("Calendar".to_string(), acc.clone(), cs));
            states.push(("CalendarEvent".to_string(), acc.clone(), es));
        } else {
            complete = false;
        }
    }
    Ok(Loaded { cals, events, states, complete })
}

/// The calendar properties the view loads (and a live delta fetches).
pub const CAL_PROPS: [&str; 11] = ["id", "name", "color", "isDefault", "isVisible", "sortOrder", "myRights",
    "defaultAlertsWithTime", "defaultAlertsWithoutTime", "isSubscribed", "includeInAvailability"];

/// A calendar of `acc` as the view holds it: namespaced id, its account, and for a shared one
/// (`owner` is the account's name) the per-viewer colour.
fn prepare_calendar(mut cal: Value, login: &str, primary: &str, acc: &str, owner: Option<&str>, colors: &Value) -> Value {
    let raw = cal["id"].as_str().unwrap_or("").to_string();
    cal["_rid"] = json!(raw);
    cal["_acc"] = json!(acc);
    cal["id"] = json!(ns(primary, acc, &raw));
    if let Some(name) = owner {
        cal["_shared"] = json!(true);
        cal["_owner"] = json!(name);
        if let Some(col) = colors[shared_color_key(login, acc, &raw)].as_str() { cal["_color"] = json!(col); }
    }
    cal
}

/// Apply Calendar and CalendarEvent deltas of each account to calendars and events as the view
/// holds them. Calendars keep their account order (`accounts`, as [`calendar_accounts`]) and are
/// sorted in it as the full load sorts them.
pub fn apply_deltas(cals: &mut Vec<Value>, events: &mut Vec<Value>, accounts: &[(String, String, bool)], primary: &str, login: &str,
                    colors: &Value, ds: &[crate::livesync::Applied]) {
    let ident = |x: &Value| (x["_acc"].as_str().unwrap_or("").to_string(), x["_rid"].as_str().unwrap_or("").to_string());
    for (ty, acc, _, d) in ds {
        if ty == "Calendar" {
            let owner = accounts.iter().find(|a| a.0 == *acc && !a.2).map(|a| a.1.clone());
            crate::livesync::apply(cals, acc, d, ident, |v| prepare_calendar(v, login, primary, acc, owner.as_deref(), colors));
            cals.sort_by_key(|x| (accounts.iter().position(|a| x["_acc"] == a.0.as_str()).unwrap_or(usize::MAX),
                x["sortOrder"].as_i64().unwrap_or(0), x["name"].as_str().unwrap_or("").to_lowercase()));
        } else {
            crate::livesync::apply(events, acc, d, ident, |mut e| { namespace_event(&mut e, primary, acc); e });
        }
    }
}

/// Give an event of another account namespaced ids (its own and its calendars').
pub fn namespace_event(e: &mut Value, primary: &str, acc: &str) {
    let raw = e["id"].as_str().unwrap_or("").to_string();
    e["_rid"] = json!(raw);
    e["_acc"] = json!(acc);
    e["id"] = json!(ns(primary, acc, &raw));
    if acc != primary {
        if let Some(o) = e["calendarIds"].as_object() {
            let m: serde_json::Map<String, Value> = o.iter().map(|(k, v)| (ns(primary, acc, k), v.clone())).collect();
            e["calendarIds"] = Value::Object(m);
        }
    }
}

/// Every event (not task / birthday) occurrence between `f` and `t`, sorted by start: the summary
/// tiles and the context panel read a year of these, so it is built on a worker rather than
/// expanded on the UI thread.
pub fn events_between(events: &[Value], people: &[Value], cp: &CalPrefs, f: NaiveDateTime, t: NaiveDateTime) -> Vec<Occ> {
    let end = if t.time() == chrono::NaiveTime::MIN { t.date() } else { t.date() + Duration::days(1) };
    let mut occ: Vec<Occ> = expand(events, people, cp, f.date(), end).into_iter().filter(|o| o.kind == 0).collect();
    occ.retain(|o| o.end > f && o.start < t);
    occ
}

pub fn first_calendar(e: &Value) -> String {
    e["calendarIds"].as_object().and_then(|o| o.iter().find(|(_, v)| **v == true).map(|(k, _)| k.clone()).or_else(|| o.keys().next().cloned())).unwrap_or_default()
}

/// The physical room/address of `e` (`locations`), never falling back to `virtualLocations`.
pub fn physical_location_of(e: &Value) -> String {
    e["locations"].as_object()
        .and_then(|o| o.values().find_map(|l| l["name"].as_str().filter(|n| !n.trim().is_empty())))
        .unwrap_or("")
        .to_string()
}

pub fn location_of(e: &Value) -> String {
    let room = physical_location_of(e);
    if !room.is_empty() { return room; }
    e["virtualLocations"].as_object().and_then(|o| o.values().find_map(|l| l["uri"].as_str()))
        .unwrap_or("").to_string()
}

/// The occurrences of every loaded event, task and birthday in [from, to) on the local clock.
pub fn occurrences_in(events: &[Value], from: NaiveDate, to: NaiveDate) -> Vec<Occ> {
    let cp = cal_prefs();
    let people = if cp.birthdays { crate::cal_extra::people() } else { Default::default() };
    expand(events, &people[..], &cp, from, to)
}

/// [`occurrences_in`] without reading any shared state: `people` are the birthday cards and
/// `cp` the calendar prefs, both read by the caller, so a worker can run this and the recurrence
/// results (RRULE, EXDATE, overrides, time zones) stay identical.
pub fn expand(events: &[Value], people: &[Value], cp: &CalPrefs, from: NaiveDate, to: NaiveDate) -> Vec<Occ> {
    expand_with_limit(events, people, cp, from, to).0
}

pub fn expand_with_limit(events: &[Value], people: &[Value], cp: &CalPrefs, from: NaiveDate, to: NaiveDate) -> (Vec<Occ>, bool) {
    expand_visible(events, people, cp, from, to, &HashSet::new())
}

/// The days a task shows on in [f, t) (the user's clock): its due date, or each occurrence's of
/// a repeating one (Bulwark expands a series in the calendar views; overrides kept, left-out ones
/// gone). Each: recurrence id (a series'), the day, whether it is finished, its title.
fn task_days(e: &Value, f: NaiveDateTime, t: NaiveDateTime) -> Vec<(Option<String>, NaiveDateTime, bool, String)> {
    let floating = e["showWithoutTime"] == true;
    let zone = e["timeZone"].as_str();
    let local = |d: NaiveDateTime| if floating { d } else { recurrence::zone_to_local(d, zone) };
    let finished = |v: &Value| v["progress"] == "completed" || v["progress"] == "cancelled";
    let title = |v: &Value| v["title"].as_str().filter(|x| !x.is_empty()).map(String::from);
    let master_title = title(e).unwrap_or_else(|| "(untitled task)".into());
    let in_view = |d: NaiveDateTime| { let day = local(d).date().and_hms_opt(0, 0, 0).unwrap(); (day >= f && day < t).then_some(day) };
    if recurrence::rules(e).is_empty() {
        let Some(due) = e["due"].as_str().and_then(parse_local) else { return vec![] };
        return in_view(due).map(|day| (None, day, finished(e), master_title)).into_iter().collect();
    }
    // a series without a due date is not on the grid (Bulwark)
    let Some(due) = e["due"].as_str().and_then(parse_local) else { return vec![] };
    let due = Some(due);
    let start = e["start"].as_str().and_then(parse_local);
    let lead = match (start, due) { (Some(s), Some(d)) => (d - s).max(Duration::zero()), _ => Duration::zero() };
    // the window on the task's own clock, a day wider, and back by the time a start leads its due
    let (zf, zt) = if floating { (f, t) } else { (recurrence::local_to_zone(f, zone) - Duration::days(1), recurrence::local_to_zone(t, zone) + Duration::days(1)) };
    let series_done = finished(e);
    crate::cal_extra::task_occurrences(e, zf - lead - Duration::days(1), zt, false).into_iter().filter_map(|o| {
        let day = in_view(o.due)?;
        let p = o.patch.as_ref();
        let done = series_done || p.is_some_and(finished);
        Some((Some(o.rid), day, done, p.and_then(title).unwrap_or_else(|| master_title.clone())))
    }).collect()
}

pub(crate) const VIEW_ROWS: usize = 12_000;
pub(crate) const LIMITED_NOTICE: &str = "Some events are not shown. Try a shorter date range.";
const SERIES_ROWS: usize = 4096;

pub(crate) fn display_text(value: &str) -> Arc<str> {
    if value.len() <= 512 { return Arc::from(value); }
    let cut = value.floor_char_boundary(509);
    Arc::from(format!("{}…", &value[..cut]))
}

pub(crate) fn expand_visible(events: &[Value], people: &[Value], cp: &CalPrefs, from: NaiveDate, to: NaiveDate, hidden: &HashSet<String>) -> (Vec<Occ>, bool) {
    expand_in_budget(events, people, cp, from, to, hidden, VIEW_ROWS, std::time::Duration::from_millis(400))
}

fn expand_in_budget(events: &[Value], people: &[Value], cp: &CalPrefs, from: NaiveDate, to: NaiveDate, cap_hidden: &HashSet<String>, cap: usize, duration: std::time::Duration) -> (Vec<Occ>, bool) {
    let (f, t) = (from.and_hms_opt(0, 0, 0).unwrap(), to.and_hms_opt(0, 0, 0).unwrap());
    let mut occ = vec![];
    let mut limited = false;
    let mut rows = 0;
    let repeats = |e: &Value| !recurrence::rules(e).is_empty() || e["recurrenceOverrides"].is_object()
        || e["excludedRecurrenceRules"].as_array().is_some_and(|rules| !rules.is_empty());
    let mut deadline = None;
    for e in events.iter().filter(|e| !repeats(e)).chain(events.iter().filter(|e| repeats(e))) {
        let calendar = first_calendar(e);
        if cap_hidden.contains(&calendar) { continue; }
        let recurring = repeats(e);
        let end = if recurring { *deadline.get_or_insert_with(|| std::time::Instant::now() + duration) }
            else { std::time::Instant::now() + std::time::Duration::from_secs(1) };
        if recurring && std::time::Instant::now() >= end { limited = true; break; }
        if is_task(e) {
            if !(cp.tasks && cp.tasks_on_calendar) { continue; }
            for (rid, day, done, title) in task_days(e, f, t) {
                if rows == cap { limited = true; break; }
                rows += 1;
                let base: String = e["id"].as_str().unwrap_or("").into();
                occ.push(Occ {
                    id: match &rid { Some(r) => format!("task:{base}|{r}"), None => format!("task:{base}") }, base, rid,
                    title: display_text(&format!("{} {}", if done { "\u{2713}" } else { "\u{25CB}" }, title)),
                    start: day, end: day + Duration::days(1), all_day: true, calendar: calendar.clone(), location: Arc::from(""), kind: 1, done,
                });
            }
            continue;
        }
        let all_day = e["showWithoutTime"] == true;
        let zone = if all_day { None } else { e["timeZone"].as_str().filter(|z| !z.is_empty()) };
        // the window on the event's own clock, a day wider for zones far from the user's
        let (zf, zt) = (recurrence::local_to_zone(f, zone) - Duration::days(1), recurrence::local_to_zone(t, zone) + Duration::days(1));
        let id = e["id"].as_str().unwrap_or("").to_string();
        let title = display_text(e["title"].as_str().filter(|x| !x.is_empty()).unwrap_or("(no title)"));
        let location = display_text(&location_of(e));
        let (occurrences, bounded) = recurrence::occurrences_for_view(e, zf, zt, (cap - rows).clamp(1, SERIES_ROWS), end);
        let mut series_rows = 0;
        limited |= bounded;
        for o in occurrences {
            let (s, en) = o.utc_span.and_then(|(s, en)| Some((recurrence::utc_ms_to_wall(s, None)?, recurrence::utc_ms_to_wall(en, None)?)))
                .unwrap_or((o.start, o.end));
            if !(s < t && en > f) && !(s == en && s >= f && s < t) { continue; }
            let last = if en > s { (en - Duration::seconds(1)).date() } else { s.date() };
            let span = ((last.min(to - Duration::days(1)) - s.date().max(from)).num_days() + 1).max(1) as usize;
            if rows + span > cap || series_rows + span > SERIES_ROWS {
                limited = true;
                continue;
            }
            rows += span;
            series_rows += span;
            let p = o.patch.as_ref();
            let occ_location = match p.and_then(Value::as_object) {
                Some(map) if map.keys().any(|k| k == "locations" || k.starts_with("locations/") || k == "virtualLocations" || k.starts_with("virtualLocations/")) => {
                    let mut loc_ev = json!({"locations": e["locations"], "virtualLocations": e["virtualLocations"]});
                    apply_event_patch(&mut loc_ev, map);
                    display_text(&location_of(&loc_ev))
                }
                _ => location.clone(),
            };
            occ.push(Occ {
                id: match &o.rid { Some(r) => format!("{id}|{r}"), None => id.clone() },
                base: id.clone(), rid: o.rid.clone(),
                title: p.and_then(|p| p["title"].as_str()).filter(|x| !x.is_empty()).map(display_text).unwrap_or_else(|| title.clone()),
                start: s, end: en, all_day: o.all_day,
                calendar: calendar.clone(),
                location: occ_location,
                kind: 0, done: false,
            });
        }
    }
    if cp.birthdays && !cap_hidden.contains(BIRTHDAY_CAL) {
        let birthdays = crate::cal_extra::birthdays_in(people, from, to);
        limited |= birthdays.len() > cap - rows;
        occ.extend(birthdays.into_iter().take(cap - rows));
    }
    occ.sort_by_key(|o| (o.start, !o.all_day));
    (occ, limited)
}

#[test]
fn a_frequent_feed_shares_one_budget_across_series_and_ordinary_feeds_fit() {
    let day = NaiveDate::from_ymd_opt(2040, 5, 4).unwrap();
    let next = day.succ_opt().unwrap();
    let feed: Vec<_> = (0..512).map(|id| serde_json::json!({
        "@type":"Event", "id":id.to_string(), "start":"2040-05-04T00:00:00",
        "duration":"PT1M", "recurrenceRule":{"frequency":"minutely"}
    })).collect();
    assert_eq!(crate::cal_extra::validate_calendar(&feed).unwrap().len(), 512);
    let prefs = cal_prefs();
    let (dense, limited) = expand_in_budget(&feed, &[], &prefs, day, next, &HashSet::new(), 5000, std::time::Duration::from_secs(30));
    assert!(limited && !dense.is_empty() && dense.len() <= 5000);
    let mut normal = feed;
    for event in &mut normal { event["recurrenceRule"]["frequency"] = serde_json::json!("weekly"); }
    let (regular, limited) = expand_in_budget(&normal, &[], &prefs, day, next, &HashSet::new(), 5000, std::time::Duration::from_secs(30));
    assert!(!limited);
    assert_eq!(regular.len(), 512);
    let (none, limited) = expand_in_budget(&normal, &[], &prefs, day, next, &HashSet::new(), 5000, std::time::Duration::ZERO);
    assert!(none.is_empty() && limited);
}

#[test]
fn invisible_recurrences_and_recurring_time_limits_cannot_displace_one_off_events() {
    let day = NaiveDate::from_ymd_opt(2040, 5, 4).unwrap();
    let prefs = cal_prefs();
    let recurring = |id: &str, cal: &str| json!({"id":id, "calendarIds":{(cal):true}, "start":"2040-05-04T00:00:00", "duration":"PT1M", "recurrenceRule":{"frequency":"minutely"}});
    let one = json!({"id":"one-off", "start":"2040-05-04T18:00:00", "duration":"PT1H"});
    let (events, limited) = expand_in_budget(&[recurring("hidden","hide"), one.clone()], &[], &prefs,
        day, day.succ_opt().unwrap(), &HashSet::from(["hide".into()]), 20, std::time::Duration::ZERO);
    assert!(!limited && events.len() == 1 && events[0].id == "one-off");
    let (events, limited) = expand_in_budget(&[recurring("dense","visible"), one], &[], &prefs,
        day, day.succ_opt().unwrap(), &HashSet::new(), 20, std::time::Duration::ZERO);
    assert!(limited && events.len() == 1 && events[0].id == "one-off");
}

#[test]
fn month_buckets_cap_multiday_rows_and_share_large_occurrence_text() {
    let from = NaiveDate::from_ymd_opt(2040, 5, 1).unwrap();
    let to = from + Duration::days(42);
    let start = from.and_hms_opt(0,0,0).unwrap();
    let text = display_text(&"large field ".repeat(50_000));
    let location = display_text(&"large location ".repeat(50_000));
    let source = Occ { id:"e".into(), base:"e".into(), rid:None, title:text.clone(), location:location.clone(),
        start, end: start + Duration::days(30), all_day:true, calendar:"a".into(), kind:0, done:false };
    let occurrences = vec![source; 12_000];
    let job = std::thread::spawn(move || bounded_day_indices(&occurrences, from, to));
    let (days, limited) = job.join().unwrap();
    let rows: usize = days.values().map(Vec::len).sum();
    assert_eq!(rows, VIEW_ROWS);
    assert!(limited && days.len() <= 42);
    let bytes = days.values().map(|rows| rows.capacity() * std::mem::size_of::<usize>()).sum::<usize>() + text.len() + location.len();
    assert!(bytes < 256 * 1024, "month index and shared text retained {bytes} bytes");
    assert!(Arc::strong_count(&text) == 1 && Arc::strong_count(&location) == 1);
}

/// The last day an occurrence shows on (its start day when it ends where it starts).
pub fn covers_last(o: &Occ) -> NaiveDate {
    if o.end > o.start { (o.end - Duration::seconds(1)).date() } else { o.start.date() }
}

// Whether an occurrence shows on day `d` (an all-day or multi-day one on each day it covers).
// Test helper: the cells read their day's bucket instead, so this only asserts the buckets.
#[cfg(test)]
fn covers(o: &Occ, d: NaiveDate) -> bool {
    o.start.date() <= d && covers_last(o) >= d
}

/// The occurrences of each day of [from, to), in start order: an all-day or multi-day occurrence
/// appears under every day it covers (its last covered day is [`covers_last`]), a timed one under
/// its start day. The cells read their own day's bucket instead of scanning every occurrence.
#[cfg(test)]
pub fn bucket_by_day(occ: &[Occ], from: NaiveDate, to: NaiveDate) -> HashMap<NaiveDate, Vec<Occ>> {
    day_indices(occ, from, to).into_iter().map(|(d, indices)| (d, indices.into_iter().map(|i| occ[i].clone()).collect())).collect()
}

pub(crate) fn day_indices(occ: &[Occ], from: NaiveDate, to: NaiveDate) -> HashMap<NaiveDate, Vec<usize>> {
    bounded_day_indices(occ, from, to).0
}

pub(crate) fn bounded_day_indices(occ: &[Occ], from: NaiveDate, to: NaiveDate) -> (HashMap<NaiveDate, Vec<usize>>, bool) {
    let mut m: HashMap<NaiveDate, Vec<usize>> = HashMap::new();
    let mut remaining = VIEW_ROWS;
    let last_day = to - Duration::days(1);
    for (i, o) in occ.iter().enumerate() {
        let first = o.start.date().max(from);
        let last = covers_last(o).min(last_day);
        let mut d = first;
        while d <= last {
            if remaining == 0 { return (m, true); }
            remaining -= 1;
            m.entry(d).or_default().push(i);
            d += Duration::days(1);
        }
    }
    (m, false)
}

/// Where one timed occurrence sits across its day column: its column, how many columns it spans
/// (to the right, where nothing it overlaps stands) and how many columns its overlap group has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane { pub col: usize, pub span: usize, pub cols: usize }

/// The shortest an event is drawn (the grid's least block height), so two short events drawn on
/// top of each other count as overlapping.
const LANE_MIN: i64 = 23;

/// The columns of one day's timed occurrences, in the order given. Only events that overlap share
/// the width: each group of events that overlap one another (directly or through others) gets as
/// many columns as it needs at its busiest, and an event that overlaps nothing keeps the whole
/// width. Inside a group an event takes the first free column and then widens into the columns
/// to its right while nothing it overlaps stands there.
pub fn overlap_layout(day: &[&Occ]) -> Vec<Lane> {
    let end_of = |o: &Occ| o.end.max(o.start + Duration::minutes(LANE_MIN));
    let mut order: Vec<usize> = (0..day.len()).collect();
    order.sort_by_key(|&i| (day[i].start, std::cmp::Reverse(end_of(day[i]))));
    let mut out = vec![Lane { col: 0, span: 1, cols: 1 }; day.len()];
    let mut group: Vec<usize> = vec![];
    let mut group_end: Option<NaiveDateTime> = None;
    let mut col_ends: Vec<NaiveDateTime> = vec![];
    let close = |group: &mut Vec<usize>, col_ends: &mut Vec<NaiveDateTime>, out: &mut Vec<Lane>| {
        let cols = col_ends.len().max(1);
        for &i in group.iter() {
            let (s, e) = (day[i].start, end_of(day[i]));
            let mut span = 1;
            while out[i].col + span < cols && !group.iter().any(|&j| j != i && out[j].col == out[i].col + span && day[j].start < e && end_of(day[j]) > s) { span += 1; }
            out[i].span = span;
            out[i].cols = cols;
        }
        group.clear();
        col_ends.clear();
    };
    for i in order {
        let (s, e) = (day[i].start, end_of(day[i]));
        if group_end.is_some_and(|g| s >= g) { close(&mut group, &mut col_ends, &mut out); group_end = None; }
        let col = match col_ends.iter().position(|end| *end <= s) {
            Some(c) => { col_ends[c] = e; c }
            None => { col_ends.push(e); col_ends.len() - 1 }
        };
        out[i].col = col;
        group.push(i);
        group_end = Some(group_end.map_or(e, |g| g.max(e)));
    }
    close(&mut group, &mut col_ends, &mut out);
    out
}

/// Where a timed occurrence sits in the day grid: (top, height) in pixels, the day starting at
/// `hour_from`.
pub fn grid_place(o: &Occ, hour_from: i32) -> (f32, f32) {
    let top = (o.start.time().num_seconds_from_midnight() as f32 / 3600.0) * HOUR_PX - hour_from as f32 * HOUR_PX;
    let h = ((o.end - o.start).num_minutes().max(20) as f32 / 60.0) * HOUR_PX;
    (top, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr41_an_all_day_exception_uses_its_own_display_mode() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let event = serde_json::json!({"id":"e", "start":"2026-12-12T09:00:00", "duration":"PT1H", "timeZone":"UTC",
            "recurrenceRules":[{"frequency":"daily", "count":2}],
            "recurrenceOverrides":{"2026-12-13T09:00:00":{"start":"2026-12-13T00:00:00", "showWithoutTime":true,"duration":"P1D"}}});
        let rows = expand(&[event], &[], &cal_prefs(), day, day + Duration::days(3));
        let exception = rows.iter().find(|o| o.rid.as_deref() == Some("2026-12-13T09:00:00")).unwrap();
        assert!(exception.all_day);
        assert_eq!(exception.start, day.succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap());
    }

    #[test]
    fn live_deltas_update_calendars_and_events_of_their_account_only() {
        use crate::livesync::Delta;
        let accounts = vec![("A".to_string(), "Me".to_string(), true), ("B".to_string(), "Bob".to_string(), false)];
        let colors = json!({"ann|B|c3":"#112233","another-login|B|c3":"#556677"});
        let mut cals = vec![prepare_calendar(json!({"id": "c1", "name": "Work", "sortOrder": 2}), "ann", "A", "A", None, &colors),
            prepare_calendar(json!({"id": "c1", "name": "Bob's", "sortOrder": 0}), "ann", "A", "B", Some("Bob"), &colors)];
        let mut events = vec![];
        for (acc, id) in [("A", "e1"), ("A", "e2"), ("B", "e1")] { let mut e = json!({"id": id, "title": format!("{acc}{id}"), "calendarIds": {"c1": true}}); namespace_event(&mut e, "A", acc); events.push(e); }
        let ds = vec![
            ("Calendar".to_string(), "A".to_string(), "c0".to_string(), Delta { destroyed: vec![], fetched: vec![json!({"id": "c2", "name": "Home", "sortOrder": 1})], state: "c9".into() }),
            ("Calendar".to_string(), "B".to_string(), "d0".to_string(), Delta { destroyed: vec![], fetched: vec![json!({"id": "c3", "name": "Team", "sortOrder": 0})], state: "d9".into() }),
            ("CalendarEvent".to_string(), "B".to_string(), "e0".to_string(), Delta { destroyed: vec!["e1".into()], fetched: vec![json!({"id": "e7", "title": "new", "calendarIds": {"c3": true}})], state: "e9".into() }),
            ("CalendarEvent".to_string(), "A".to_string(), "f0".to_string(), Delta { destroyed: vec![], fetched: vec![json!({"id": "e2", "title": "renamed", "calendarIds": {"c1": true}})], state: "f9".into() }),
        ];
        apply_deltas(&mut cals, &mut events, &accounts, "A", "ann", &colors, &ds);
        // the primary account's calendars first, sorted; a shared one keeps its owner and namespaced id
        let names: Vec<&str> = cals.iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Home", "Work", "Bob's", "Team"]);
        assert_eq!(cals[3]["_owner"], "Bob");
        assert_eq!(cals[3]["_color"], "#112233");
        assert_eq!(cals[3]["id"], json!(ns("A", "B", "c3")));
        let titles: Vec<&str> = events.iter().map(|e| e["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Ae1", "renamed", "new"], "B's e1 went, A's e1 has the same id and stays");
        assert_eq!(events[2]["_acc"], "B");
        assert!(events[2]["calendarIds"].get(ns("A", "B", "c3").as_str()).is_some());
    }

    #[test]
    fn sidebar_tasks_capped_and_overdue() {
        let open: Vec<Value> = (0..9).map(|_| json!({"progress": "needs-action"})).chain([json!({"progress": "completed"})]).collect();
        assert_eq!(sidebar_tasks(&open), (SIDEBAR_TASKS, 3));
        assert_eq!(sidebar_tasks(&open[..2]), (2, 0));
        assert!(task_overdue("2026-11-09", false, "2026-11-16"));
        assert!(!task_overdue("2026-11-16", false, "2026-11-16"));
        assert!(!task_overdue("2026-11-09", true, "2026-11-16"));
        assert!(!task_overdue("", false, "2026-11-16"));
    }
    #[test]
    fn day_columns_follow_range() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        assert_eq!(day_columns(d, d + Duration::days(3)).len(), 3);
        assert_eq!(day_columns(d, d + Duration::days(7)).last(), Some(&(d + Duration::days(6))));
        assert_eq!(day_columns(d, d + Duration::days(1)), vec![d]);
    }
    #[test]
    fn occurrences_carry_recurrence_ids_and_skip_tasks() {
        let evs = vec![
            json!({"id": "e1", "@type": "Event", "title": "Weekly", "start": "2026-11-03T10:00:00", "duration": "PT1H30M", "recurrenceRules": [{"frequency": "weekly", "count": 3}], "calendarIds": {"a": true}}),
            json!({"id": "e2", "@type": "Event", "title": "", "start": "2026-11-05T00:00:00", "duration": "P2D", "showWithoutTime": true, "calendarIds": {"a": true}}),
        ];
        let f = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let o = occurrences_in(&evs, f, f + Duration::days(60));
        let weekly: Vec<&Occ> = o.iter().filter(|x| x.base == "e1").collect();
        assert_eq!(weekly.len(), 3);
        assert_eq!(weekly[2].id, "e1|2026-11-17T10:00:00");
        assert_eq!((weekly[0].end - weekly[0].start).num_minutes(), 90);
        let allday = o.iter().find(|x| x.base == "e2").unwrap();
        assert_eq!(allday.title.as_ref(), "(no title)");
        assert!(covers(allday, NaiveDate::from_ymd_opt(2026, 11, 6).unwrap()));
        assert!(!covers(allday, NaiveDate::from_ymd_opt(2026, 11, 7).unwrap()));
    }
    #[test]
    fn a_repeating_task_shows_on_every_occurrence_in_view() {
        // daily from Monday 2026-11-02, five times: the second done, the third left out, the fourth renamed
        let t = json!({"id": "t1", "@type": "Task", "title": "Stretch", "start": "2026-11-02T00:00:00", "due": "2026-11-02T00:00:00", "showWithoutTime": true,
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "daily", "count": 5}], "calendarIds": {"a": true}, "progress": "needs-action",
            "recurrenceOverrides": {"2026-11-03T00:00:00": {"progress": "completed"}, "2026-11-04T00:00:00": {"excluded": true}, "2026-11-05T00:00:00": {"title": "Stretch more"}}});
        let cp = CalPrefs { tasks: true, tasks_on_calendar: true, ..cal_prefs() };
        let d = |n| NaiveDate::from_ymd_opt(2026, 11, n).unwrap();
        let occ = expand(&[t.clone()], &[], &cp, d(1), d(30));
        let got: Vec<_> = occ.iter().map(|o| (o.id.clone(), o.start.date(), o.done, o.title.to_string())).collect();
        assert_eq!(got, vec![
            ("task:t1|2026-11-02T00:00:00".to_string(), d(2), false, "\u{25CB} Stretch".to_string()),
            ("task:t1|2026-11-03T00:00:00".to_string(), d(3), true, "\u{2713} Stretch".to_string()),
            ("task:t1|2026-11-05T00:00:00".to_string(), d(5), false, "\u{25CB} Stretch more".to_string()),
            ("task:t1|2026-11-06T00:00:00".to_string(), d(6), false, "\u{25CB} Stretch".to_string()),
        ]);
        assert!(occ.iter().all(|o| o.kind == 1 && o.base == "t1" && o.rid.is_some()));
        // only the range asked for
        let part = expand(&[t], &[], &cp, d(5), d(6));
        assert_eq!(part.len(), 1);
        assert_eq!(part[0].rid.as_deref(), Some("2026-11-05T00:00:00"));
    }

    #[test]
    fn namespaced_ids() {
        assert_eq!(ns("p", "p", "a"), "a");
        assert_eq!(ns("p", "x", "a"), "x~a");
        assert_eq!(split_ns("x~a"), (Some("x".into()), "a".into()));
        assert_eq!(split_ns("a"), (None, "a".into()));
        let mut e = json!({"id": "e", "calendarIds": {"c": true}});
        namespace_event(&mut e, "p", "x");
        assert_eq!(e["id"], "x~e");
        assert_eq!(e["calendarIds"]["x~c"], true);
        assert_eq!(server_calendar_ids(&e["calendarIds"]), json!({"c": true}));
        assert_eq!(base_id("e|2026-01-01T00:00:00"), "e");
        assert_eq!(rid_of("e|2026-01-01T00:00:00"), Some("2026-01-01T00:00:00"));
        assert_eq!(hex_color("#fff"), Some(Color::from_rgb_u8(255, 255, 255)));
    }
    #[test]
    fn the_worker_expansion_matches_the_old_full_computation() {
        // the pure worker form (expand) and the UI-thread form (occurrences_in, which reads the
        // prefs and the cards itself) give the same list, and that list is written out by hand
        // rather than one form checked against itself
        let evs = vec![
            json!({"id": "e1", "@type": "Event", "title": "Weekly", "start": "2026-11-03T10:00:00", "duration": "PT1H30M", "recurrenceRules": [{"frequency": "weekly", "count": 3}], "calendarIds": {"a": true}}),
            json!({"id": "e2", "@type": "Event", "title": "", "start": "2026-11-05T00:00:00", "duration": "P2D", "showWithoutTime": true, "calendarIds": {"a": true}}),
            json!({"id": "t1", "@type": "Task", "title": "File taxes", "due": "2026-11-06T00:00:00", "showWithoutTime": true, "calendarIds": {"a": true}}),
        ];
        let f = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let to = f + Duration::days(60);
        let cp = cal_prefs();
        let worker = expand(&evs, &[], &cp, f, to);
        assert_eq!(worker, occurrences_in(&evs, f, to));
        let events: Vec<(String, String, String)> = worker.iter().filter(|o| o.kind != 1)
            .map(|o| (o.title.to_string(), o.start.to_string(), o.end.to_string())).collect();
        assert_eq!(events, vec![
            ("Weekly".to_string(), "2026-11-03 10:00:00".to_string(), "2026-11-03 11:30:00".to_string()),
            ("(no title)".to_string(), "2026-11-05 00:00:00".to_string(), "2026-11-07 00:00:00".to_string()),
            ("Weekly".to_string(), "2026-11-10 10:00:00".to_string(), "2026-11-10 11:30:00".to_string()),
            ("Weekly".to_string(), "2026-11-17 10:00:00".to_string(), "2026-11-17 11:30:00".to_string()),
        ]);
        // the task shows on its due date when the settings say so (the default does)
        if cp.tasks && cp.tasks_on_calendar {
            assert!(worker.iter().any(|o| o.kind == 1 && o.base == "t1" && o.start.date() == NaiveDate::from_ymd_opt(2026, 11, 6).unwrap()));
        }
    }
    #[test]
    fn the_year_the_summary_reads_holds_the_events_only() {
        // the worker builds the year the tile counts and "next up" read; it carries events only,
        // and drops what ends before the window starts
        let evs = vec![
            json!({"id": "next", "@type": "Event", "title": "Stand-up", "start": "2026-11-20T09:00:00", "duration": "PT15M", "calendarIds": {"a": true}}),
            json!({"id": "past", "@type": "Event", "title": "Old", "start": "2026-01-05T09:00:00", "duration": "PT15M", "calendarIds": {"a": true}}),
            json!({"id": "t1", "@type": "Task", "title": "File taxes", "due": "2026-11-20T00:00:00", "showWithoutTime": true, "calendarIds": {"a": true}}),
        ];
        let cp = cal_prefs();
        let f = NaiveDateTime::parse_from_str("2026-11-19T00:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let t = f + Duration::days(366);
        let ahead = events_between(&evs, &[], &cp, f, t);
        assert_eq!(ahead.len(), 1, "got {ahead:?}");
        assert_eq!(ahead[0].title.as_ref(), "Stand-up");
        assert!(ahead.iter().all(|o| o.kind == 0), "no tasks or birthdays");
        assert!(events_between(&evs, &[], &cp, f, f + Duration::days(1)).is_empty(), "a window that misses it holds nothing");
    }
    #[test]
    fn bucket_by_day_matches_the_full_scan_across_dst_and_all_day() {
        // a weekly event on America/New_York's own clock across the 2026-03-08 US DST change, a
        // two-day all-day event, and a one-off timed event
        let evs = vec![
            json!({"id": "dst", "@type": "Event", "title": "DST weekly", "start": "2026-03-02T09:30:00", "duration": "PT1H", "timeZone": "America/New_York", "recurrenceRules": [{"frequency": "weekly", "count": 3}], "calendarIds": {"a": true}}),
            json!({"id": "allday", "@type": "Event", "title": "Trip", "start": "2026-03-06T00:00:00", "duration": "P2D", "showWithoutTime": true, "calendarIds": {"a": true}}),
            json!({"id": "once", "@type": "Event", "title": "Once", "start": "2026-03-10T15:00:00", "duration": "PT30M", "calendarIds": {"a": true}}),
        ];
        let from = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 3, 20).unwrap();
        let occ = occurrences_in(&evs, from, to);
        let bucket = bucket_by_day(&occ, from, to);
        // each day's bucket equals the old full scan of that day
        let mut d = from;
        while d < to {
            let old: Vec<Occ> = occ.iter().filter(|o| covers(o, d)).cloned().collect();
            assert_eq!(bucket.get(&d).cloned().unwrap_or_default(), old, "day {d}");
            d += Duration::days(1);
        }
        // the weekly event keeps its 09:30 wall clock in its own zone across the DST change and
        // lasts one real hour each time
        let weekly: Vec<&Occ> = occ.iter().filter(|o| o.base == "dst").collect();
        assert_eq!(weekly.len(), 3);
        for o in &weekly {
            let wall = recurrence::local_to_zone(o.start, Some("America/New_York"));
            assert_eq!(wall.format("%H:%M").to_string(), "09:30");
            assert_eq!((o.end - o.start).num_minutes(), 60);
        }
        // the all-day event covers exactly Mar 6 and Mar 7, and is bucketed once under each
        let trip = occ.iter().find(|o| o.base == "allday").unwrap();
        assert!(covers(trip, NaiveDate::from_ymd_opt(2026, 3, 6).unwrap()));
        assert!(covers(trip, NaiveDate::from_ymd_opt(2026, 3, 7).unwrap()));
        assert!(!covers(trip, NaiveDate::from_ymd_opt(2026, 3, 8).unwrap()));
        for day in [6u32, 7] {
            let day = NaiveDate::from_ymd_opt(2026, 3, day).unwrap();
            assert_eq!(bucket.get(&day).unwrap().iter().filter(|o| o.base == "allday").count(), 1);
        }
        assert!(!bucket.get(&NaiveDate::from_ymd_opt(2026, 3, 8).unwrap()).map(|v| v.iter().any(|o| o.base == "allday")).unwrap_or(false));
    }
    #[test]
    fn bucketing_clips_to_the_range_and_keeps_start_order() {
        // a week-long all-day event started before the window (it shows on each visible day it
        // covers, and on no day outside the window), plus two timed events of the same day
        let evs = vec![
            json!({"id": "week", "@type": "Event", "title": "Week", "start": "2026-03-01T00:00:00", "duration": "P7D", "showWithoutTime": true, "calendarIds": {"a": true}}),
            json!({"id": "late", "@type": "Event", "title": "Late", "start": "2026-03-06T11:00:00", "duration": "PT1H", "calendarIds": {"a": true}}),
            json!({"id": "early", "@type": "Event", "title": "Early", "start": "2026-03-06T08:00:00", "duration": "PT1H", "calendarIds": {"a": true}}),
        ];
        let from = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
        let occ = occurrences_in(&evs, from, to);
        let b = bucket_by_day(&occ, from, to);
        assert!(b.keys().all(|d| *d >= from && *d < to), "no day outside the window is bucketed");
        assert_eq!(b.len(), 3);
        let day = NaiveDate::from_ymd_opt(2026, 3, 6).unwrap();
        let ids: Vec<&str> = b[&day].iter().map(|o| o.base.as_str()).collect();
        assert_eq!(ids, ["week", "early", "late"], "in start order, as the full scan gave");
    }
    #[test]
    fn only_the_newest_expansion_is_drawn_and_the_glance_follows_it() {
        let mut l = Landings::default();
        let first = l.begin();
        assert!(l.land(first), "the only ask: drawn");
        assert!(l.glance_due, "a landing updates the mail tile with what was drawn");
        l.glance_refreshed();
        assert!(!l.glance_due);
        // the user leaves the range while it expands: its answer is dropped and touches nothing
        let left = l.begin();
        let now = l.begin();
        assert!(!l.land(left), "a worker's answer for a range the user already left is dropped");
        assert!(!l.glance_due, "a dropped answer does not update the tile");
        assert_eq!(l.drawn, 1);
        assert!(l.land(now));
        assert_eq!(l.drawn, 2);
        assert!(l.glance_due);
    }

    #[test]
    fn the_range_summary_counts_events_only() {
        // a timed event, an all-day event, a task's due date and a birthday in the same window: the
        // tile counts the two events and only the timed one's minutes (a due date and a birthday
        // are not events)
        let mk = |kind: u8, all_day: bool, s: &str, e: &str, cal: &str| Occ {
            id: format!("o{kind}{s}"), base: String::new(), rid: None, title: "t".into(),
            start: parse_local(s).unwrap(), end: parse_local(e).unwrap(), all_day,
            calendar: cal.into(), location: "".into(), kind, done: false,
        };
        let evs = vec![
            mk(0, false, "2026-11-02T09:00:00", "2026-11-02T10:30:00", "a"),
            mk(0, true, "2026-11-03T00:00:00", "2026-11-04T00:00:00", "a"),
            mk(1, true, "2026-11-02T00:00:00", "2026-11-03T00:00:00", "a"),
            mk(2, true, "2026-11-02T00:00:00", "2026-11-03T00:00:00", "bday"),
        ];
        let f = parse_local("2026-11-01T00:00:00").unwrap();
        let t = parse_local("2026-11-08T00:00:00").unwrap();
        assert_eq!(range_summary(&evs, &HashSet::new(), f, t), (2, 90), "two events, the timed one's 90 minutes");
        // a hidden calendar's events are left out
        let hidden: HashSet<String> = ["a".to_string()].into();
        assert_eq!(range_summary(&evs, &hidden, f, t), (0, 0));
        // and a window that holds none
        assert_eq!(range_summary(&evs, &HashSet::new(), t, t + Duration::days(7)), (0, 0));
    }

    #[test]
    fn a_move_during_an_expansion_drops_it_and_the_rebuild_draws() {
        // patch_local: the events change under the running expansion, so its answer must not draw
        // (it would put the event back where it was), and the rebuild patch_local starts replaces it
        let mut l = Landings::default();
        let running = l.begin();
        l.invalidate();
        let after_move = l.begin();
        assert!(!l.land(running), "the expansion from before the move is dropped");
        assert!(!l.glance_due);
        assert!(l.land(after_move));
        assert_eq!(l.drawn, 1);
        assert!(l.glance_due);
    }
}


// ---------------- tasks (JSCalendar Task via CalendarEvent, like Bulwark) ----------------

/// Bulwark's isTaskObject: @type Task, or task-only fields on a CalDAV VTODO.
pub fn is_task(e: &Value) -> bool {
    e["@type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("task"))
        || (e["@type"] != "Event" && (e["progress"].is_string() || !e["due"].is_null() || e.get("percentComplete").is_some()))
}

/// How many tasks the sidebar lists (Bulwark shows a few and links to the Tasks view).
pub const SIDEBAR_TASKS: usize = 6;

/// (rows to show, open tasks left out) for tasks sorted open-first.
pub fn sidebar_tasks(sorted: &[Value]) -> (usize, usize) {
    let open = sorted.iter().filter(|t| t["progress"] != "completed").count();
    let shown = open.min(SIDEBAR_TASKS);
    (shown, open - shown)
}

/// A due date (YYYY-MM-DD) before today on a task not yet done.
pub fn task_overdue(due: &str, done: bool, today: &str) -> bool { !done && !due.is_empty() && due < today }

pub fn new_uid() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Where a new task goes (Bulwark defaultTaskList): the default calendar of the user's own
/// account, else its first one (subscription calendars, `subs`, are never a task list).
pub fn default_task_list(cals: &[Value], subs: &[String]) -> Option<String> {
    let own: Vec<&Value> = cals.iter().filter(|c| c["_shared"] != true && !subs.iter().any(|s| c["id"] == s.as_str())).collect();
    own.iter().find(|c| c["isDefault"] == true).or(own.first()).and_then(|c| c["id"].as_str().map(String::from))
}

/// A quick task: its title and, for a YYYY-MM-DD `due`, an all-day due date. `None` for an empty title.
pub fn new_task(title: &str, due: &str) -> Option<Value> {
    let title = title.trim();
    if title.is_empty() { return None; }
    let mut task = json!({"@type": "Task", "uid": new_uid(), "title": title, "progress": "needs-action"});
    let due = due.trim();
    if due.len() == 10 { task["due"] = json!(format!("{due}T00:00:00")); task["showWithoutTime"] = json!(true); }
    Some(task)
}

/// Create one CalendarEvent (event or task) in calendar `cal` (namespaced id). Blocking.
pub fn create_in(c: &Client, cal: &str, mut obj: Value) -> Result<(), String> {
    let (acc, raw_cal) = server_ref(c, cal);
    obj["calendarIds"] = json!({ raw_cal: true });
    c.call(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": false, "create": {"t": obj}}, "s"]]))
        .and_then(|r| if r[0][1]["created"]["t"].is_object() { Ok(()) } else { Err(crate::jmap::set_error(&r[0][1]["notCreated"]["t"])) })
}

// ---------------- writes ----------------

/// A calendar's colour: on the server for the user's own calendars; for one shared with the
/// user only for them (Bulwark sharedCalendarColors, keyed by login, account and calendar).
/// Blocking for an own calendar.
pub fn set_color(c: &Client, cal: &Value, color: &str) -> Result<(), String> {
    if cal["_shared"] == true {
        let key = shared_color_key(c.login_key(), cal["_acc"].as_str().unwrap_or(""), cal["_rid"].as_str().unwrap_or(""));
        crate::settings::update_pref(SHARED_COLORS, |v| {
            let mut map = v.cloned().filter(|m| m.is_object()).unwrap_or(json!({}));
            map[key] = json!(color);
            map
        });
        return Ok(());
    }
    let id = cal["id"].as_str().unwrap_or("");
    set_call(c, "Calendar/set", json!({"update": {id: {"color": color}}}))
}

/// Run a CalendarEvent/Calendar set call (blocking). Ids in update/destroy may be namespaced:
/// the call goes to their account.
pub fn set_call(c: &Client, method: &str, args: Value) -> Result<(), String> {
    let mut a = args;
    // the account of the first id named, and server ids for all of them
    let first = a["update"].as_object().and_then(|o| o.keys().next().cloned())
        .or_else(|| a["destroy"].as_array().and_then(|d| d.first()).and_then(|x| x.as_str().map(String::from)));
    let acc = first.as_deref().map(|f| server_ref(c, f).0).unwrap_or_else(|| c.account_for(CAL));
    if let Some(o) = a["update"].as_object() {
        let m: serde_json::Map<String, Value> = o.iter().map(|(k, v)| (split_ns(k).1, v.clone())).collect();
        a["update"] = Value::Object(m);
    }
    if let Some(d) = a["destroy"].as_array() {
        a["destroy"] = Value::Array(d.iter().filter_map(|x| x.as_str()).map(|x| json!(split_ns(x).1)).collect());
    }
    a["accountId"] = json!(acc);
    c.call(json!([[method, a, "s"]])).and_then(|r| {
        let o = &r[0][1];
        for k in ["notCreated", "notUpdated", "notDestroyed"] {
            if let Some(m) = o[k].as_object() { if let Some(e) = m.values().next() { return Err(crate::jmap::set_error(e)); } }
        }
        Ok(())
    })
}

// ---------------- invitations & export ----------------

/// The user's own participant in an event and its answer (Bulwark `matchingParticipant`, #1793):
/// when several of the user's addresses are invited (e.g. a group alias next to the user), the
/// one that answered wins, then the one whose address comes first in `mine`.
pub fn participation_in(e: &Value, mine: &[String]) -> Option<(String, String)> {
    let ps = e["participants"].as_object()?;
    let lower: Vec<String> = mine.iter().map(|m| m.trim().to_lowercase()).collect();
    let strip = crate::invite::norm_addr;
    let matches = |p: &Value, addr: &str| {
        p["email"].as_str().is_some_and(|e| strip(e) == addr)
            || p["calendarAddress"].as_str().is_some_and(|e| strip(e) == addr)
            || p["sendTo"].as_object().is_some_and(|o| o.values().any(|v| v.as_str().is_some_and(|e| strip(e) == addr)))
    };
    let mut best: Option<(usize, &String, &str)> = None;
    for (pid, p) in ps {
        // organizers don't answer their own events
        if p["roles"]["owner"] == true { continue; }
        let Some(pos) = lower.iter().position(|m| !m.is_empty() && matches(p, m)) else { continue };
        let status = p["participationStatus"].as_str().filter(|s| !s.is_empty()).unwrap_or("needs-action");
        let rank = if status != "needs-action" { 0 } else { lower.len() } + pos;
        if best.is_none_or(|(r, _, _)| rank < r) { best = Some((rank, pid, status)); }
    }
    best.map(|(_, pid, status)| (pid.clone(), status.to_string()))
}

/// A participant's address (calendarAddress, the retired sendTo.imip, or email), without mailto:.
pub fn participant_email(p: &Value) -> String {
    p["calendarAddress"].as_str().or(p["sendTo"]["imip"].as_str()).or(p["email"].as_str())
        .map(|a| a.trim().trim_start_matches("mailto:").trim_start_matches("MAILTO:").to_string()).unwrap_or_default()
}

/// Applies CalendarEvent/set or JSCalendar recurrence-override patch paths.
pub fn apply_event_patch(target: &mut Value, patch: &serde_json::Map<String, Value>) {
    for (key, value) in patch {
        let mut parts = key.split('/').peekable();
        let mut current = &mut *target;
        while let Some(part) = parts.next() {
            let part = part.replace("~1", "/").replace("~0", "~");
            if parts.peek().is_some() {
                if !current[&part].is_object() { current[&part] = json!({}); }
                current = &mut current[&part];
            } else if value.is_null() {
                if let Some(object) = current.as_object_mut() { object.remove(&part); }
            } else {
                current[&part] = value.clone();
            }
        }
    }
}

/// Answer an invitation in the loaded copy of the events (`events`, the view's raw events), so
/// the answer shows at once; then send it with [`rsvp`]. False when the event is not loaded.
pub fn rsvp_local(events: &mut [Value], id: &str, pid: &str, status: &str, comment: Option<&str>) -> bool {
    let id = base_id(id);
    match events.iter_mut().find(|e| e["id"] == id) {
        Some(e) => {
            let p = &mut e["participants"][pid];
            p["participationStatus"] = json!(status);
            match comment.map(str::trim) {
                Some("") => { if let Some(o) = p.as_object_mut() { o.remove("participationComment"); } }
                Some(c) => p["participationComment"] = json!(c),
                None => {}
            }
            true
        }
        None => false,
    }
}

/// The update that answers as participant `pid`: its participationStatus, and its note to the
/// organizer (`Some("")` takes an old note away, `None` leaves it as it is).
pub fn rsvp_update(pid: &str, status: &str, comment: Option<&str>) -> Value {
    let mut p = crate::invite::rsvp_patch(pid, status);
    if let (Some(c), Some(o)) = (comment.map(str::trim), p.as_object_mut()) {
        let esc = pid.replace('~', "~0").replace('/', "~1");
        o.insert(format!("participants/{esc}/participationComment"), if c.is_empty() { Value::Null } else { json!(c) });
    }
    p
}

/// Whether the user may answer invitations in calendar `cal`: not a webcal subscription (a
/// refresh would undo it, and nobody is told), and the calendar grants `mayRSVP` or writing.
/// An unknown calendar may not.
pub fn may_rsvp(cal: Option<&Value>, subscription: bool) -> bool {
    !subscription && cal.is_some_and(|c| c["myRights"]["mayRSVP"] == true || crate::cal_editor::writable(c, false))
}

/// The user's answer to an invitation in `e`, when they may give one there ([`may_rsvp`] of the
/// event's calendar, `subs` the subscription calendars' ids): (participant id, status, note).
pub fn rsvp_in(e: &Value, cals: &[Value], subs: &[String], mine: &[String]) -> Option<(String, String, String)> {
    let cal = first_calendar(e);
    if !may_rsvp(cals.iter().find(|c| c["id"] == cal.as_str()), subs.contains(&cal)) { return None; }
    my_rsvp(e, mine)
}

/// The user's answer to an invitation as the event holds it: (participant id, status, note).
/// None when the user is not a guest of it (or only organizes it).
pub fn my_rsvp(e: &Value, mine: &[String]) -> Option<(String, String, String)> {
    let (pid, st) = participation_in(e, mine)?;
    let note = e["participants"][&pid]["participationComment"].as_str().unwrap_or("").to_string();
    Some((pid, st, note))
}

/// Build the JMAP `CalendarEvent/set` update patch for an RSVP on `master`.
/// - `scope == 0` with `Some(rid)`: patches only that occurrence via `recurrenceOverrides`,
///   avoiding RFC 8984 §1.4.9 prefix-conflicting paths when the participant object itself lives
///   in the override (`participants` or `participants/<pid>`).
/// - `scope == 2` (or `None`): patches the master event (whole series / plain event).
pub fn rsvp_patch_for(
    master: &Value,
    rid: Option<&str>,
    scope: i32,
    pid: &str,
    status: &str,
    comment: Option<&str>,
) -> serde_json::Map<String, Value> {
    if scope == 0 {
        if let Some(rid) = rid {
            let esc = pid.replace('~', "~0").replace('/', "~1");
            let part_key = format!("participants/{esc}");
            let status_key = format!("participants/{esc}/participationStatus");
            let comment_key = format!("participants/{esc}/participationComment");
            let mut ov = crate::recurrence::override_entry(master, rid)
                .and_then(|(_, v)| v.as_object())
                .cloned()
                .unwrap_or_default();
            let set_on_obj = |p: &mut Value| {
                if !p.is_object() { *p = json!({}); }
                p["participationStatus"] = json!(status);
                match comment.map(str::trim) {
                    Some("") => { if let Some(obj) = p.as_object_mut() { obj.remove("participationComment"); } }
                    Some(c) => p["participationComment"] = json!(c),
                    None => {}
                }
            };
            if ov.get("participants").is_some_and(Value::is_object) {
                // Whole participants map lives in the override: patch inside it and strip pointer siblings
                ov.remove(&part_key);
                ov.remove(&status_key);
                ov.remove(&comment_key);
                set_on_obj(&mut ov["participants"][pid]);
            } else if ov.get(&part_key).is_some_and(Value::is_object) {
                // Occurrence-only participant object lives at `participants/<esc>`: patch inside it (no prefix conflict)
                ov.remove(&status_key);
                ov.remove(&comment_key);
                set_on_obj(ov.get_mut(&part_key).unwrap());
            } else {
                ov.insert(status_key, json!(status));
                if let Some(c) = comment.map(str::trim) {
                    ov.insert(
                        comment_key,
                        if c.is_empty() { Value::Null } else { json!(c) },
                    );
                }
            }
            return crate::cal_editor::override_patch(master, rid, Value::Object(ov));
        }
    }
    rsvp_update(pid, status, comment).as_object().cloned().unwrap_or_default()
}

/// Shared guest count wording used by both the meeting card and Day details.
pub fn guest_count_label(n: usize) -> String {
    if n == 1 { "1 guest".to_string() } else { format!("{n} guests") }
}

/// Validate and build the JMAP update patch that undoes an RSVP as a NEW scheduling reply with
/// `prev_status` for the same `(scope, rid, pid)`. Never deletes an override, never restores
/// a raw saved override blob, and refuses if another device changed the reply since
/// `(expected_status, expected_note)` was submitted.
#[allow(clippy::too_many_arguments)]
pub fn plan_rsvp_undo(
    master: &Value,
    rid: Option<&str>,
    scope: i32,
    pid: &str,
    prev_status: &str,
    prev_note: Option<&str>,
    expected_status: &str,
    expected_note: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    if master["status"].as_str() == Some("cancelled") {
        return Err("This event was cancelled; reply could not be undone.".into());
    }
    let check_participant = |target: &Value, scope_word: &str| -> Result<(), String> {
        let Some(p) = target["participants"].as_object().and_then(|ps| ps.get(pid)).filter(|p| p.is_object()) else {
            return Err(format!("You are no longer a guest of this {scope_word}; reply could not be undone."));
        };
        if p["roles"]["owner"] == true {
            return Err(format!("You organise this {scope_word}; reply could not be undone."));
        }
        let cur_status = p["participationStatus"].as_str().unwrap_or("needs-action");
        let cur_note = p["participationComment"].as_str().unwrap_or("").trim();
        if cur_status != expected_status || cur_note != expected_note.trim() {
            return Err("Your reply changed elsewhere; reply could not be undone.".into());
        }
        Ok(())
    };
    if scope == 0 {
        if let Some(rid) = rid {
            if crate::recurrence::override_entry(master, rid).is_some_and(|(_, v)| v["excluded"] == true) {
                return Err("This occurrence was removed; reply could not be undone.".into());
            }
            let merged = crate::cal_editor::occurrence_event(master, rid);
            if merged["status"].as_str() == Some("cancelled") {
                return Err("This occurrence was cancelled; reply could not be undone.".into());
            }
            check_participant(&merged, "occurrence")?;
            return Ok(rsvp_patch_for(master, Some(rid), 0, pid, prev_status, prev_note));
        }
    }
    check_participant(master, "event")?;
    Ok(rsvp_patch_for(master, None, 2, pid, prev_status, prev_note))
}

/// Live JMAP Undo for an RSVP: re-read the event and its state, verify the occurrence/participant
/// still exists and still holds `(expected_status, expected_note)`, build a fresh reply patch
/// against the current server state, and send with `ifInState`.
#[allow(clippy::too_many_arguments)]
pub fn rsvp_undo_live(
    c: &Client,
    id: &str,
    rid: Option<&str>,
    scope: i32,
    pid: &str,
    prev_status: &str,
    prev_note: Option<&str>,
    expected_status: &str,
    expected_note: &str,
) -> Result<(), String> {
    let base = base_id(id);
    let (fresh, state) = crate::cal_editor::read_event_with_state(c, base)?;
    let fresh = fresh.ok_or_else(|| "This event is no longer on the server; reply could not be undone.".to_string())?;
    let patch = plan_rsvp_undo(&fresh, rid, scope, pid, prev_status, prev_note, expected_status, expected_note)?;
    crate::cal_editor::update_with_state(c, base, patch, true, &state)
}

/// Answer an invitation using a prebuilt JMAP update patch and let the server send the iTIP REPLY.
pub fn rsvp_with_patch(c: &Client, id: &str, patch: &serde_json::Map<String, Value>) -> Result<(), String> {
    let id = base_id(id).to_string();
    set_call(c, "CalendarEvent/set", json!({"update": {id: patch}, "sendSchedulingMessages": true}))
}

/// Answer an invitation: patch the participant's participationStatus and let the server send the
/// iTIP REPLY (blocking). The loaded copy is patched first with [`rsvp_local`].
pub fn rsvp(c: &Client, id: &str, pid: &str, status: &str, comment: Option<&str>) -> Result<(), String> {
    let id = base_id(id).to_string();
    set_call(c, "CalendarEvent/set", json!({"update": {id: rsvp_update(pid, status, comment)}, "sendSchedulingMessages": true}))
}

fn ics_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace('\n', "\\n")
}

/// Fold content lines at 75 octets (RFC 5545 3.1).
fn ics_fold(line: &str) -> String {
    let mut out = String::new();
    let mut n = 0;
    for ch in line.chars() {
        let l = ch.len_utf8();
        if n + l > 75 { out.push_str("\r\n "); n = 1; }
        out.push(ch);
        n += l;
    }
    out.push_str("\r\n");
    out
}

fn ics_local(s: &str) -> String { s.replace(['-', ':'], "").chars().take(15).collect() }

/// One event as an iCalendar file (Bulwark downloadEventICS): (file name, text).
pub fn event_ics(e: &Value) -> (String, String) {
    let id = e["id"].as_str().unwrap_or("");
    let mut l: Vec<String> = vec!["BEGIN:VCALENDAR".into(), "VERSION:2.0".into(), "PRODID:-//mdmail//EN".into(), "CALSCALE:GREGORIAN".into(), "BEGIN:VEVENT".into()];
    l.push(format!("UID:{}", e["uid"].as_str().unwrap_or(id)));
    l.push(format!("DTSTAMP:{}", chrono::Utc::now().format("%Y%m%dT%H%M%SZ")));
    let start = e["start"].as_str().unwrap_or("");
    let all_day = e["showWithoutTime"] == true;
    let tz = e["timeZone"].as_str().filter(|t| !t.is_empty());
    if all_day {
        l.push(format!("DTSTART;VALUE=DATE:{}", ics_local(start).chars().take(8).collect::<String>()));
        if let Some(st) = parse_local(start) {
            let d = recurrence::event_duration(e);
            let end = (st + if d.num_days() < 1 { Duration::days(1) } else { d }).date();
            l.push(format!("DTEND;VALUE=DATE:{}", end.format("%Y%m%d")));
        }
    } else {
        match tz {
            Some("Etc/UTC") | Some("UTC") => l.push(format!("DTSTART:{}Z", ics_local(start))),
            Some(tz) => l.push(format!("DTSTART;TZID={tz}:{}", ics_local(start))),
            None => l.push(format!("DTSTART:{}", ics_local(start))),
        }
        if let Some(d) = e["duration"].as_str() { l.push(format!("DURATION:{d}")); }
    }
    l.push(format!("SUMMARY:{}", ics_escape(e["title"].as_str().unwrap_or(""))));
    if let Some(d) = e["description"].as_str().filter(|d| !d.is_empty()) { l.push(format!("DESCRIPTION:{}", ics_escape(d))); }
    if let Some(loc) = e["locations"].as_object().and_then(|o| o.values().next()).and_then(|x| x["name"].as_str()) { l.push(format!("LOCATION:{}", ics_escape(loc))); }
    if let Some(s) = e["status"].as_str() { l.push(format!("STATUS:{}", s.to_uppercase())); }
    // the meeting link (Bulwark calendar-ics-export: URL)
    if let Some(u) = e["virtualLocations"].as_object().and_then(|o| o.values().find_map(|v| v["uri"].as_str().filter(|u| !u.is_empty()))) { l.push(format!("URL:{u}")); }
    // Stalwart writes one `recurrenceRule`, JSCalendar 2.0 a `recurrenceRules` list
    let rules = recurrence::rules(e);
    {
        for r in rules {
            let mut parts = vec![format!("FREQ={}", r["frequency"].as_str().unwrap_or("daily").to_uppercase())];
            if let Some(i) = r["interval"].as_u64().filter(|i| *i > 1) { parts.push(format!("INTERVAL={i}")); }
            if let Some(n) = r["count"].as_u64() { parts.push(format!("COUNT={n}")); }
            if let Some(u) = r["until"].as_str() { parts.push(format!("UNTIL={}", ics_local(u))); }
            if let Some(days) = r["byDay"].as_array() {
                let d: Vec<String> = days.iter().filter_map(|d| d["day"].as_str().map(|x| format!("{}{}", d["nthOfPeriod"].as_i64().map(|n| n.to_string()).unwrap_or_default(), x.to_uppercase()))).collect();
                if !d.is_empty() { parts.push(format!("BYDAY={}", d.join(","))); }
            }
            if let Some(md) = r["byMonthDay"].as_array() { parts.push(format!("BYMONTHDAY={}", md.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(","))); }
            if let Some(m) = r["byMonth"].as_array() { parts.push(format!("BYMONTH={}", m.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(","))); }
            l.push(format!("RRULE:{}", parts.join(";")));
        }
        // removed occurrences, in DTSTART's own form
        if !rules.is_empty() {
            if let Some(o) = e["recurrenceOverrides"].as_object() {
                for (rid, v) in o.iter().filter(|(_, v)| v["excluded"] == true) {
                    let x = ics_local(rid);
                    l.push(if all_day { format!("EXDATE;VALUE=DATE:{}", x.chars().take(8).collect::<String>()) } else {
                        match tz { Some("Etc/UTC") | Some("UTC") => format!("EXDATE:{x}Z"), Some(tz) => format!("EXDATE;TZID={tz}:{x}"), None => format!("EXDATE:{x}") }
                    });
                    let _ = v;
                }
            }
        }
    }
    if let Some(ps) = e["participants"].as_object() {
        for p in ps.values() {
            let addr = participant_email(p);
            if addr.is_empty() { continue; }
            let addr = format!("mailto:{addr}");
            let cn = p["name"].as_str().filter(|n| !n.is_empty()).map(|n| format!(";CN=\"{}\"", n.replace('"', ""))).unwrap_or_default();
            if p["roles"]["owner"] == true { l.push(format!("ORGANIZER{cn}:{addr}")); }
            if p["roles"]["attendee"] == true || p["roles"]["owner"] != true {
                let ps = p["participationStatus"].as_str().unwrap_or("needs-action").to_uppercase();
                l.push(format!("ATTENDEE{cn};PARTSTAT={ps}:{addr}"));
            }
        }
    }
    l.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
    let title = e["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("event");
    // a raw value (UID, TZID, a name, a rule part) carries no line break or other control into
    // the file: it cannot add lines of its own (Z52); text values are already escaped
    (format!("{}.ics", crate::sanitize_name(title)), l.iter().map(|x| ics_fold(&x.chars().filter(|c| !c.is_control()).collect::<String>())).collect())
}

#[cfg(test)]
#[test]
fn a_stalwart_repeating_event_exports_its_rule_removed_dates_and_link() {
    let e = serde_json::json!({"id": "e", "uid": "u", "title": "Standup", "start": "2026-11-02T09:00:00", "duration": "PT15M", "timeZone": "Europe/Berlin",
        "recurrenceRule": {"@type": "RecurrenceRule", "frequency": "weekly", "byDay": [{"day": "mo"}]},
        "recurrenceOverrides": {"2026-11-09T09:00:00": {"excluded": true}, "2026-11-16T09:00:00": {"title": "Moved"}},
        "virtualLocations": {"v": {"uri": "https://meet.example.com/x"}}});
    let (_, t) = event_ics(&e);
    assert!(t.contains("RRULE:FREQ=WEEKLY;BYDAY=MO\r\n"), "{t}");
    assert!(t.contains("EXDATE;TZID=Europe/Berlin:20261109T090000\r\n"), "{t}");
    assert!(!t.contains("20261116T090000"));
    assert!(t.contains("URL:https://meet.example.com/x\r\n"));
}

#[cfg(test)]
#[test]
fn an_exported_event_value_cannot_add_lines() {
    let e = serde_json::json!({"id": "e1", "uid": "u1\r\nATTACH:http://x.example/", "title": "T", "start": "2026-01-01T10:00:00",
        "timeZone": "Europe/Berlin\nX-INJ:1", "participants": {"p": {"email": "a@b.example", "name": "A\r\nX-CN:1", "roles": {"attendee": true}}}});
    let (_, text) = event_ics(&e);
    for bad in ["\r\nATTACH:", "\r\nX-INJ:", "\nX-INJ", "\r\nX-CN:"] { assert!(!text.contains(bad), "{bad}"); }
    assert!(text.contains("UID:u1ATTACH:http://x.example/"));
}

// ---------------- mail glance (summary tiles, sender panel) ----------------

/// Today's events for the mail summary tile: how many of `occ` (expanded over `range`, the drawn
/// range [from, to)) are on today outside `hidden` calendars, and the next one still to come
/// ("Stand-up 10:30"). None (no tile) when no calendar is loaded or the range misses today.
pub fn glance_today(occ: &[Occ], hidden: &HashSet<String>, range: (NaiveDate, NaiveDate), calendars_loaded: bool, now: NaiveDateTime, h12: bool) -> Option<(usize, String)> {
    let today = now.date();
    if !calendars_loaded || today < range.0 || today >= range.1 { return None; }
    let on: Vec<&Occ> = occ.iter()
        .filter(|o| !hidden.contains(&o.calendar))
        .filter(|o| o.start.date() <= today && (o.end.date() > today || o.start.date() == today))
        .collect();
    let next = on.iter().find(|o| o.end > now && !o.all_day).or(on.iter().find(|o| o.all_day))
        .map(|o| if o.all_day { o.title.to_string() } else { format!("{} {}", o.title, fmt_time(o.start, h12)) })
        .unwrap_or_default();
    Some((on.len(), next))
}

/// Open tasks for the summary tile: how many, and the first by due date ("Title · Fri 20 Nov").
/// None (no tile) when no calendar is loaded.
pub fn glance_tasks(events: &[Value], calendars_loaded: bool) -> Option<(usize, String)> {
    if !calendars_loaded { return None; }
    let mut open: Vec<&Value> = events.iter().filter(|e| is_task(e) && e["progress"] != "completed").collect();
    open.sort_by_key(|t| t["due"].as_str().unwrap_or("9999").to_string());
    let next = open.first().map(|t| {
        let title = t["title"].as_str().filter(|x| !x.is_empty()).unwrap_or("(untitled task)");
        match t["due"].as_str().and_then(|d| NaiveDate::parse_from_str(&d[..10.min(d.len())], "%Y-%m-%d").ok()) {
            Some(d) => format!("{title} · {}", d.format("%a %-d %b")),
            None => title.to_string(),
        }
    }).unwrap_or_default();
    Some((open.len(), next))
}

/// The next event of `occ` (from `now`) with this address among its participants (looked up in
/// `events`): ("Thu 14:00", title).
pub fn next_with(events: &[Value], occ: &[Occ], email: &str, now: NaiveDateTime, h12: bool) -> Option<(String, String)> {
    if email.is_empty() { return None; }
    let e = email.to_lowercase();
    let with: HashSet<String> = events.iter().filter(|ev| {
        ev["participants"].as_object().is_some_and(|ps| ps.values().any(|p| {
            p["email"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(&e))
                || p["sendTo"]["imip"].as_str().is_some_and(|x| x.to_lowercase().trim_start_matches("mailto:") == e)
        }))
    }).filter_map(|ev| ev["id"].as_str().map(String::from)).collect();
    if with.is_empty() { return None; }
    occ.iter().filter(|o| o.end > now && with.contains(&o.id)).min_by_key(|o| o.start)
        .map(|o| (format!("{} {}", o.start.format("%a"), if o.all_day { "all day".to_string() } else { fmt_time(o.start, h12) }), o.title.to_string()))
}

// ---------------- summary tiles, the event context panel ----------------

/// Events with an invitation the user (`mine`: their addresses) has not answered.
pub fn pending_ids(events: &[Value], mine: &[String]) -> HashSet<String> {
    if mine.is_empty() { return HashSet::new(); }
    events.iter()
        .filter(|e| participation_in(e, mine).is_some_and(|(_, st)| st == "needs-action"))
        .filter_map(|e| e["id"].as_str().map(String::from)).collect()
}

pub fn dur_text(mins: i64) -> String {
    match (mins / 60, mins % 60) { (0, m) => format!("{m} m"), (h, 0) => format!("{h} h"), (h, m) => format!("{h} h {m} m") }
}

pub fn plural(n: usize, one: &str, many: &str) -> String { if n == 1 { format!("1 {one}") } else { format!("{n} {many}") } }

/// The range summary the tiles and the Nordic line show: how many events (not tasks or birthdays —
/// a due date or a birthday is not an event) are visible in the range, and how many minutes of them
/// are timed. Pure, so the counting is tested directly.
pub fn range_summary(events: &[Occ], hidden: &HashSet<String>, f: NaiveDateTime, t: NaiveDateTime) -> (usize, i64) {
    let inr: Vec<&Occ> = events.iter()
        .filter(|o| o.kind == 0 && !hidden.contains(&o.calendar) && o.start < t && o.end > f)
        .collect();
    let mins: i64 = inr.iter().filter(|o| !o.all_day).map(|o| (o.end.min(t) - o.start.max(f)).num_minutes().max(0)).sum();
    (inr.len(), mins)
}

/// A guest's answer as shown, with its tone (0 neutral, 1 accepted, 2 no reply yet).
pub fn guest_status(p: &Value) -> (&'static str, i32) {
    if p["roles"]["owner"] == true { return ("Organiser", 0); }
    match p["participationStatus"].as_str().unwrap_or("needs-action") {
        "accepted" => ("Accepted", 1),
        "declined" => ("Declined", 0),
        "tentative" => ("Maybe", 0),
        "delegated" => ("Delegated", 0),
        _ => ("No reply", 2),
    }
}

// ---------------- drag and drop ----------------

/// An event's length (all-day events without one last a day).
pub fn duration_of(e: &Value) -> Duration { crate::recurrence::event_duration(e) }

#[cfg(test)]
mod glance_tests {
    use super::*;

    #[test]
    fn no_tile_without_calendars_or_outside_the_range_and_rsvp_shows_at_once() {
        let now = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let wk = (NaiveDate::from_ymd_opt(2026, 11, 16).unwrap(), NaiveDate::from_ymd_opt(2026, 11, 23).unwrap());
        let hidden = HashSet::new();
        assert_eq!(glance_today(&[], &hidden, wk, false, now, false), None);
        assert_eq!(glance_today(&[], &hidden, (wk.1, wk.1 + Duration::days(7)), true, now, false), None);
        assert_eq!(glance_today(&[], &hidden, wk, true, now, false), Some((0, String::new())));
        assert_eq!(glance_tasks(&[], false), None);
        assert_eq!(glance_tasks(&[], true), Some((0, String::new())));
        let mut evs = vec![json!({"id": "e1", "participants": {"p1": {"participationStatus": "needs-action"}}})];
        assert!(rsvp_local(&mut evs, "e1|2026-11-20", "p1", "accepted", None));
        assert_eq!(evs[0]["participants"]["p1"]["participationStatus"], "accepted");
        assert!(!rsvp_local(&mut evs, "e2", "p1", "accepted", None));
    }

    fn occ(h: u32, m: u32, mins: i64) -> Occ {
        let s = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap().and_hms_opt(h, m, 0).unwrap();
        Occ { id: format!("{h}:{m}"), base: String::new(), rid: None, title: "".into(), start: s, end: s + Duration::minutes(mins), all_day: false, calendar: String::new(), location: "".into(), kind: 0, done: false }
    }

    fn lanes(list: &[Occ]) -> Vec<(usize, usize, usize)> {
        let refs: Vec<&Occ> = list.iter().collect();
        overlap_layout(&refs).into_iter().map(|l| (l.col, l.span, l.cols)).collect()
    }

    #[test]
    fn events_that_overlap_nothing_keep_the_whole_width() {
        // the review's Wednesday: Lunch 12:30, Hiring 14:00, Call 14:30, Dentist 16:00
        let day = [occ(12, 30, 60), occ(14, 0, 60), occ(14, 30, 60), occ(16, 0, 60)];
        assert_eq!(lanes(&day), [(0, 1, 1), (0, 1, 2), (1, 1, 2), (0, 1, 1)]);
        // back to back is not an overlap
        assert_eq!(lanes(&[occ(9, 0, 60), occ(10, 0, 60)]), [(0, 1, 1), (0, 1, 1)]);
        assert!(overlap_layout(&[]).is_empty());
    }

    #[test]
    fn a_group_takes_the_columns_of_its_busiest_moment_and_free_columns_are_taken_up() {
        // A 9-12 under B 9-10 and C 9-10, then D 10-11: three columns; D has B's and C's columns
        let day = [occ(9, 0, 180), occ(9, 0, 60), occ(9, 0, 60), occ(10, 0, 60)];
        assert_eq!(lanes(&day), [(0, 1, 3), (1, 1, 3), (2, 1, 3), (1, 2, 3)]);
        // a chain: A 9-10, B 9:30-10:30, C 10-11 (C reuses A's column) is one group of two
        assert_eq!(lanes(&[occ(9, 0, 60), occ(9, 30, 60), occ(10, 0, 60)]), [(0, 1, 2), (1, 1, 2), (0, 1, 2)]);
        // given out of order: the answer follows the input's order
        assert_eq!(lanes(&[occ(14, 30, 60), occ(14, 0, 60)]), [(1, 1, 2), (0, 1, 2)]);
    }

    #[test]
    fn short_events_drawn_over_each_other_count_as_overlapping() {
        // 10 minutes each, 15 minutes apart: drawn 23 minutes tall, so side by side
        assert_eq!(lanes(&[occ(9, 0, 10), occ(9, 15, 10)]), [(0, 1, 2), (1, 1, 2)]);
        assert_eq!(lanes(&[occ(9, 0, 10), occ(9, 30, 10)]), [(0, 1, 1), (0, 1, 1)]);
    }

    #[test]
    fn an_answer_carries_its_note_and_a_cleared_note_goes() {
        let u = rsvp_update("p/1", "tentative", Some(" Late by 10 "));
        assert_eq!(u["participants/p~11/participationStatus"], "tentative");
        assert_eq!(u["participants/p~11/participationComment"], "Late by 10");
        assert!(rsvp_update("p1", "accepted", Some("")).as_object().unwrap()["participants/p1/participationComment"].is_null());
        assert!(rsvp_update("p1", "accepted", None).get("participants/p1/participationComment").is_none());
        let mine = vec!["me@x.org".to_string()];
        let mut evs = vec![json!({"id": "e1", "participants": {
            "o": {"calendarAddress": "mailto:org@x.org", "roles": {"owner": true}, "participationStatus": "accepted"},
            "m": {"calendarAddress": "mailto:Me@x.org", "roles": {"attendee": true}, "participationStatus": "needs-action"}}})];
        assert_eq!(my_rsvp(&evs[0], &mine), Some(("m".into(), "needs-action".into(), String::new())));
        assert!(rsvp_local(&mut evs, "e1", "m", "declined", Some("Away")));
        assert_eq!(my_rsvp(&evs[0], &mine), Some(("m".into(), "declined".into(), "Away".into())));
        assert!(rsvp_local(&mut evs, "e1", "m", "accepted", Some("")));
        assert_eq!(my_rsvp(&evs[0], &mine), Some(("m".into(), "accepted".into(), String::new())));
        // the organizer has no answer to give
        assert_eq!(my_rsvp(&evs[0], &["org@x.org".to_string()]), None);
    }

    #[test]
    fn several_own_addresses_invited_prefers_answered_then_first_address() {
        // Group alias listed first and unanswered; user's own address answered (#1793).
        let ev = json!({"id": "e1", "participants": {
            "a_team": {"calendarAddress": "mailto:team@example.com", "roles": {"attendee": true}, "participationStatus": "needs-action"},
            "b_me": {"calendarAddress": "mailto:me@example.com", "roles": {"attendee": true}, "participationStatus": "accepted", "participationComment": "On site"},
            "o": {"calendarAddress": "mailto:org@example.com", "roles": {"owner": true}}
        }});
        let mine = vec!["team@example.com".into(), "me@example.com".into()];
        assert_eq!(participation_in(&ev, &mine), Some(("b_me".into(), "accepted".into())));
        assert_eq!(my_rsvp(&ev, &mine), Some(("b_me".into(), "accepted".into(), "On site".into())));

        // Declined on the second address also beats needs-action on the first.
        let mut declined = ev.clone();
        declined["participants"]["b_me"]["participationStatus"] = json!("declined");
        assert_eq!(participation_in(&declined, &mine), Some(("b_me".into(), "declined".into())));

        // When none answered, the address earlier in `mine` wins (even if listed later in the map).
        let mut open = ev;
        open["participants"]["b_me"]["participationStatus"] = json!("needs-action");
        // an address whose seventh byte is inside a letter (it crashed here), with and without mailto:
        for address in ["info@müller.example", "MAILTO:info@müller.example"] {
            let guest = json!({"participants": {"g": {"email": address, "roles": {"attendee": true}}}});
            assert_eq!(participation_in(&guest, &mine), None);
            assert_eq!(participation_in(&guest, &["info@müller.example".into()]), Some(("g".into(), "needs-action".into())));
            assert_eq!(crate::invite::my_participant(&guest, &["info@müller.example".into()]), Some(("g".into(), "needs-action".into())));
        }
        assert_eq!(participation_in(&open, &["me@example.com".into(), "team@example.com".into()]), Some(("b_me".into(), "needs-action".into())));
        assert_eq!(participation_in(&open, &["team@example.com".into(), "me@example.com".into()]), Some(("a_team".into(), "needs-action".into())));
    }

    #[test]
    fn no_answers_in_subscriptions_or_calendars_without_the_right() {
        let mine = vec!["me@x.org".to_string()];
        let cals = vec![
            json!({"id": "own", "myRights": {"mayWriteAll": true}}),
            json!({"id": "B~ro", "myRights": {"mayReadItems": true}}),
            json!({"id": "B~rsvp", "myRights": {"mayReadItems": true, "mayRSVP": true}}),
            json!({"id": "sub", "myRights": {"mayWriteAll": true}}),
        ];
        let subs = vec!["sub".to_string()];
        let ev = |cal: &str| json!({"id": "e", "calendarIds": {cal: true}, "participants": {
            "o": {"calendarAddress": "mailto:org@x.org", "roles": {"owner": true}},
            "m": {"calendarAddress": "mailto:me@x.org", "roles": {"attendee": true}, "participationStatus": "needs-action"}}});
        assert!(rsvp_in(&ev("own"), &cals, &subs, &mine).is_some());
        assert!(rsvp_in(&ev("B~rsvp"), &cals, &subs, &mine).is_some(), "mayRSVP is enough");
        assert!(rsvp_in(&ev("B~ro"), &cals, &subs, &mine).is_none(), "read-only");
        assert!(rsvp_in(&ev("sub"), &cals, &subs, &mine).is_none(), "a webcal subscription");
        assert!(rsvp_in(&ev("gone"), &cals, &subs, &mine).is_none(), "an unknown calendar");
    }

    #[test]
    fn rsvp_patch_for_occurrence_vs_series_and_undo_preserves_override() {
        let rid = "2026-11-26T09:30:00";
        let master = json!({
            "id": "s1",
            "start": "2026-11-19T09:30:00",
            "recurrenceRules": [{"frequency": "weekly"}],
            "participants": {
                "o": {"calendarAddress": "mailto:org@x.org", "roles": {"owner": true}},
                "m": {"calendarAddress": "mailto:me@x.org", "roles": {"attendee": true}, "participationStatus": "needs-action"}
            },
            "recurrenceOverrides": {
                "2026-11-26T09:30:00": {"title": "Special session", "participants/m/participationStatus": "tentative"}
            }
        });
        let mine = vec!["me@x.org".to_string()];

        // Scope 0: updates only the occurrence override, leaving master intact and preserving other override fields
        let p0 = rsvp_patch_for(&master, Some(rid), 0, "m", "declined", None);
        assert!(p0.contains_key(&format!("recurrenceOverrides/{rid}")), "occurrence patch targets recurrenceOverrides: {p0:?}");
        assert!(!p0.contains_key("participants/m/participationStatus"), "occurrence patch must not touch master");
        let mut ev = master.clone();
        apply_event_patch(&mut ev, &p0);
        assert_eq!(ev["participants"]["m"]["participationStatus"], "needs-action", "master status untouched");
        let merged = crate::cal_editor::occurrence_event(&ev, rid);
        assert_eq!(merged["title"], "Special session", "existing override field preserved");
        assert_eq!(my_rsvp(&merged, &mine).unwrap().1, "declined");

        // Concurrent server edit (room change + reschedule) before Undo: Undo sends a NEW RSVP with previous status
        // and preserves the concurrent changes without overwriting or deleting the override.
        ev["recurrenceOverrides"][rid]["locations/l1/name"] = json!("Room 9");
        ev["recurrenceOverrides"][rid]["start"] = json!("2026-11-26T11:00:00");
        let u0 = plan_rsvp_undo(&ev, Some(rid), 0, "m", "tentative", None, "declined", "").unwrap();
        assert!(!u0.values().any(Value::is_null), "Undo must never delete an override: {u0:?}");
        apply_event_patch(&mut ev, &u0);
        let restored = crate::cal_editor::occurrence_event(&ev, rid);
        assert_eq!(restored["title"], "Special session");
        assert_eq!(physical_location_of(&restored), "Room 9", "concurrent room change preserved");
        assert_eq!(restored["start"], "2026-11-26T11:00:00", "concurrent reschedule preserved");
        assert_eq!(my_rsvp(&restored, &mine).unwrap().1, "tentative");

        // Scope 0 on an occurrence with NO prior override: Undo sends a NEW RSVP ("needs-action"), NEVER deleting the override
        let rid2 = "2026-12-03T09:30:00";
        let p_new = rsvp_patch_for(&ev, Some(rid2), 0, "m", "accepted", None);
        apply_event_patch(&mut ev, &p_new);
        assert_eq!(my_rsvp(&crate::cal_editor::occurrence_event(&ev, rid2), &mine).unwrap().1, "accepted");
        let u_new = plan_rsvp_undo(&ev, Some(rid2), 0, "m", "needs-action", None, "accepted", "").unwrap();
        assert!(!u_new[&format!("recurrenceOverrides/{rid2}")].is_null(), "Undo must not delete override (would look like Decline)");
        apply_event_patch(&mut ev, &u_new);
        assert!(ev["recurrenceOverrides"].get(rid2).is_some_and(Value::is_object));
        assert_eq!(my_rsvp(&crate::cal_editor::occurrence_event(&ev, rid2), &mine).unwrap().1, "needs-action");

        // Occurrence-only attendee (`participants/extra` object in override): no prefix-conflicting keys (RFC 8984 §1.4.9)
        let rid3 = "2026-12-10T09:30:00";
        let extra_master = json!({
            "id": "s2",
            "start": "2026-11-19T09:30:00",
            "recurrenceRules": [{"frequency": "weekly"}],
            "participants": {
                "o": {"calendarAddress": "mailto:org@x.org", "roles": {"owner": true}}
            },
            "recurrenceOverrides": {
                (rid3): {"participants/extra": {"email": "once@example.test", "roles": {"attendee": true}}}
            }
        });
        let p_extra = rsvp_patch_for(&extra_master, Some(rid3), 0, "extra", "accepted", Some("In person"));
        let ov_obj = p_extra[&format!("recurrenceOverrides/{rid3}")].as_object().unwrap();
        // Verify no key is a path prefix of another key in the override patch
        for a in ov_obj.keys() {
            for b in ov_obj.keys() {
                assert!(!b.starts_with(&format!("{a}/")), "conflicting RFC 8984 patch paths: {a} and {b} in {ov_obj:?}");
            }
        }
        assert_eq!(ov_obj["participants/extra"]["participationStatus"], "accepted");
        assert_eq!(ov_obj["participants/extra"]["participationComment"], "In person");
        let mut ev_extra = extra_master.clone();
        apply_event_patch(&mut ev_extra, &p_extra);
        assert_eq!(my_rsvp(&crate::cal_editor::occurrence_event(&ev_extra, rid3), &["once@example.test".into()]),
            Some(("extra".into(), "accepted".into(), "In person".into())));

        // Refusals: excluded occurrence or removed participant refuses Undo
        let mut excluded = ev.clone();
        excluded["recurrenceOverrides"][rid]["excluded"] = json!(true);
        assert!(plan_rsvp_undo(&excluded, Some(rid), 0, "m", "tentative", None, "tentative", "").is_err());
        let mut removed = extra_master.clone();
        removed["recurrenceOverrides"][rid3] = json!({});
        assert!(plan_rsvp_undo(&removed, Some(rid3), 0, "extra", "needs-action", None, "accepted", "").is_err());

        // Scope 2: updates master directly and Undo restores master
        let p2 = rsvp_patch_for(&master, Some(rid), 2, "m", "accepted", Some("See you"));
        assert_eq!(p2.get("participants/m/participationStatus"), Some(&json!("accepted")));
        let mut ev2 = master.clone();
        apply_event_patch(&mut ev2, &p2);
        assert_eq!(my_rsvp(&ev2, &mine), Some(("m".into(), "accepted".into(), "See you".into())));
        let u2 = plan_rsvp_undo(&ev2, None, 2, "m", "needs-action", Some(""), "accepted", "See you").unwrap();
        apply_event_patch(&mut ev2, &u2);
        assert_eq!(my_rsvp(&ev2, &mine), Some(("m".into(), "needs-action".into(), String::new())));
    }

    #[test]
    fn rsvp_undo_live_sends_if_in_state_and_refuses_stale_or_excluded() {
        use std::sync::{Arc, Mutex};
        let rid = "2026-11-26T09:30:00";
        let server_event = json!({
            "id": "s1",
            "start": "2026-11-19T09:30:00",
            "recurrenceRules": [{"frequency": "weekly"}],
            "participants": {
                "o": {"calendarAddress": "mailto:org@x.org", "roles": {"owner": true}},
                "m": {"calendarAddress": "mailto:me@x.org", "roles": {"attendee": true}, "participationStatus": "needs-action"}
            },
            "recurrenceOverrides": {
                (rid): {"locations/l1/name": "Room 9", "participants/m/participationStatus": "accepted"}
            }
        });

        // 1. Success path: re-reads state "st-7", sends ifInState="st-7", sendSchedulingMessages=true, keeps Room 9
        let state = Arc::new(Mutex::new((server_event.clone(), "st-7".to_string(), false)));
        let s1 = state.clone();
        let c1 = Client::fake("https://example.test", "alice", &[CAL], move |calls| {
            let mut st = s1.lock().unwrap();
            let call = &calls[0];
            let args = &call[1];
            let body = match call[0].as_str().unwrap() {
                "CalendarEvent/get" => json!({"state": st.1, "list": [st.0]}),
                "CalendarEvent/set" => {
                    assert_eq!(args["ifInState"], "st-7");
                    assert_eq!(args["sendSchedulingMessages"], true);
                    let patch = args["update"]["s1"].as_object().unwrap();
                    let ov = &patch[&format!("recurrenceOverrides/{rid}")];
                    assert!(!ov.is_null(), "never delete override");
                    assert_eq!(ov["locations/l1/name"], "Room 9", "preserves concurrent room change");
                    assert_eq!(ov["participants/m/participationStatus"], "needs-action");
                    apply_event_patch(&mut st.0, patch);
                    st.2 = true;
                    json!({"updated": {"s1": null}})
                }
                m => panic!("unexpected {m}"),
            };
            Ok(vec![json!([call[0], body, call[2]])])
        });
        rsvp_undo_live(&c1, "s1", Some(rid), 0, "m", "needs-action", None, "accepted", "").unwrap();
        assert!(state.lock().unwrap().2);

        // 2. stateMismatch refusal from server
        let ev2 = server_event.clone();
        let c2 = Client::fake("https://example.test", "alice", &[CAL], move |calls| {
            let call = &calls[0];
            let body = match call[0].as_str().unwrap() {
                "CalendarEvent/get" => json!({"state": "st-8", "list": [ev2]}),
                "CalendarEvent/set" => {
                    assert_eq!(call[1]["ifInState"], "st-8");
                    json!({"notUpdated": {"s1": {"type": "stateMismatch"}}})
                }
                m => panic!("unexpected {m}"),
            };
            Ok(vec![json!([call[0], body, call[2]])])
        });
        assert!(rsvp_undo_live(&c2, "s1", Some(rid), 0, "m", "needs-action", None, "accepted", "").is_err());

        // 3. Excluded occurrence on server refuses before CalendarEvent/set is ever called
        let mut ev3 = server_event.clone();
        ev3["recurrenceOverrides"][rid]["excluded"] = json!(true);
        let c3 = Client::fake("https://example.test", "alice", &[CAL], move |calls| {
            let call = &calls[0];
            match call[0].as_str().unwrap() {
                "CalendarEvent/get" => Ok(vec![json!(["CalendarEvent/get", {"state": "st-9", "list": [ev3]}, call[2]])]),
                m => panic!("CalendarEvent/set must not be called for excluded occurrence: {m}"),
            }
        });
        let err = rsvp_undo_live(&c3, "s1", Some(rid), 0, "m", "needs-action", None, "accepted", "").unwrap_err();
        assert!(err.contains("removed"), "unexpected err: {err}");

        // 4. MC-1c: another device changed the reply in between -> refuses before CalendarEvent/set
        let mut ev4 = server_event.clone();
        ev4["recurrenceOverrides"][rid]["participants/m/participationStatus"] = json!("declined");
        let c4 = Client::fake("https://example.test", "alice", &[CAL], move |calls| {
            let call = &calls[0];
            match call[0].as_str().unwrap() {
                "CalendarEvent/get" => Ok(vec![json!(["CalendarEvent/get", {"state": "st-10", "list": [ev4]}, call[2]])]),
                m => panic!("CalendarEvent/set must not overwrite newer reply: {m}"),
            }
        });
        let err = rsvp_undo_live(&c4, "s1", Some(rid), 0, "m", "needs-action", None, "accepted", "").unwrap_err();
        assert!(err.contains("changed elsewhere"), "unexpected err: {err}");
    }

    #[test]
    fn override_physical_location_and_online_only_event() {
        let day = NaiveDate::from_ymd_opt(2040, 5, 4).unwrap();
        let rid = "2040-05-11T09:00:00";
        let series = json!({
            "@type": "Event", "id": "s1", "title": "Sync", "start": "2040-05-04T09:00:00",
            "duration": "PT1H", "calendarIds": {"c": true},
            "recurrenceRules": [{"frequency": "weekly"}],
            "locations": {"l1": {"@type": "Location", "name": "Room 2"}},
            "recurrenceOverrides": {
                (rid): {"locations/l1/name": "Room 9"}
            }
        });
        let online_only = json!({
            "@type": "Event", "id": "o1", "title": "Remote", "start": "2040-05-05T10:00:00",
            "duration": "PT1H", "calendarIds": {"c": true},
            "virtualLocations": {"v1": {"@type": "VirtualLocation", "uri": "https://meet.example.com/only"}}
        });
        assert_eq!(physical_location_of(&series), "Room 2");
        assert_eq!(physical_location_of(&crate::cal_editor::occurrence_event(&series, rid)), "Room 9");
        assert_eq!(physical_location_of(&online_only), "", "virtualLocations must never be treated as a physical room");

        let (occs, _) = expand_in_budget(&[series], &[], &cal_prefs(), day, day + Duration::days(14), &HashSet::new(), 100, std::time::Duration::from_secs(5));
        let first = occs.iter().find(|o| o.rid.as_deref() == Some("2040-05-04T09:00:00")).unwrap();
        let second = occs.iter().find(|o| o.rid.as_deref() == Some(rid)).unwrap();
        assert_eq!(first.location.as_ref(), "Room 2");
        assert_eq!(second.location.as_ref(), "Room 9", "pointer override locations/l1/name applied during expansion");
    }
}
