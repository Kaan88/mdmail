//! JSCalendar recurrence (RFC 8984 §4.3): expansion of `recurrenceRules` on the event's own
//! wall clock, overrides and exclusions, time-zone conversion to the user's clock, rule
//! building for the custom recurrence editor and Bulwark's English summary
//! (components/calendar/recurrence-editor.tsx `buildRecurrenceSummary`, lib/recurrence-rule.ts).
use chrono::{Datelike, Duration, Local, Months, NaiveDate, NaiveDateTime, Offset, TimeZone, Weekday};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;

pub const DAYS: [&str; 7] = ["mo", "tu", "we", "th", "fr", "sa", "su"];
const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAY_LONG: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

pub(crate) const MAX_RULES: usize = 8;
pub(crate) const MAX_OVERRIDES: usize = 512;
pub(crate) const MAX_SELECTOR_ENTRIES: usize = 366;
pub(crate) const SELECTORS: [&str; 4] = ["byDay", "byMonthDay", "byMonth", "bySetPosition"];
const MAX_STARTS_IN_WINDOW: usize = 4096;

/// JSCalendar 2.0 uses one recurrence rule. Older servers return an array of rules.
pub fn rules(event: &Value) -> &[Value] {
    if let Some(rules) = event["recurrenceRules"].as_array().filter(|a| !a.is_empty()) { return rules; }
    event.get("recurrenceRule").filter(|r| r.is_object()).map(std::slice::from_ref).unwrap_or_default()
}

pub fn weekday_of(s: &str) -> Option<Weekday> {
    DAYS.iter().position(|d| d.eq_ignore_ascii_case(s)).and_then(|i| Weekday::try_from(i as u8).ok())
}

/// A LocalDateTime ("YYYY-MM-DDTHH:MM:SS", maybe with a trailing Z or fraction).
pub fn parse_local(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim().trim_end_matches('Z');
    s.get(..s.len().min(19)).and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
        .or_else(|| s.get(..s.len().min(10)).and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()).and_then(|d| d.and_hms_opt(0, 0, 0)))
}

pub fn fmt_local(t: NaiveDateTime) -> String { t.format("%Y-%m-%dT%H:%M:%S").to_string() }

/// ISO 8601 duration (PnW / PnDTnHnMnS, optional sign) in seconds.
pub fn duration_secs(s: &str) -> Option<i64> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') { Some(r) => (true, r), None => (false, s.strip_prefix('+').unwrap_or(s)) };
    let s = s.strip_prefix('P')?;
    let (mut total, mut num, mut in_time, mut any) = (0i64, String::new(), false, false);
    for ch in s.chars() {
        match ch {
            'T' => in_time = true,
            '0'..='9' => num.push(ch),
            _ => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                any = true;
                let scale = match (ch, in_time) {
                    ('W', false) => 7 * 86400, ('D', false) => 86400, ('H', true) => 3600,
                    ('M', true) => 60, ('S', true) => 1, _ => return None,
                };
                total = total.checked_add(n.checked_mul(scale)?)?;
            }
        }
    }
    if !num.is_empty() || !any { return None; }
    Some(if neg { -total } else { total })
}

/// A duration as JSCalendar writes it: "P1D", "PT1H30M", "P2DT3H", "PT0S".
pub fn duration_string(secs: i64) -> String {
    let secs = secs.max(0);
    let (d, h, m, s) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60, secs % 60);
    let mut out = String::from("P");
    if d > 0 { out += &format!("{d}D"); }
    if h > 0 || m > 0 || s > 0 {
        out.push('T');
        if h > 0 { out += &format!("{h}H"); }
        if m > 0 { out += &format!("{m}M"); }
        if s > 0 { out += &format!("{s}S"); }
    }
    if out == "P" { "PT0S".into() } else { out }
}

/// A timed edit measures elapsed time, including when it lasts more than 24 hours.
pub fn elapsed_duration_string(secs: i64) -> String {
    let secs = secs.max(0);
    let mut out = String::from("PT");
    for (n, unit) in [(secs / 3600, 'H'), (secs % 3600 / 60, 'M'), (secs % 60, 'S')] {
        if n > 0 { out.push_str(&format!("{n}{unit}")); }
    }
    if secs == 0 { out.push_str("0S"); }
    out
}

// ---------------- time zones ----------------

pub fn tz_of(name: &str) -> Option<chrono_tz::Tz> { name.parse::<chrono_tz::Tz>().ok() }

/// Effective time zone of an event: its `timeZone`, or `Etc/UTC` when a timed `start` still
/// carries a trailing `Z` (bulwarkmail/desktop#14). All-day and floating events return `None`.
pub fn event_zone<'a>(start: Option<&str>, time_zone: Option<&'a str>, all_day: bool) -> Option<&'a str> {
    if all_day { return None; }
    match time_zone.filter(|z| !z.is_empty()) {
        Some(z) => Some(z),
        None if start.is_some_and(|s| s.trim().ends_with(['Z', 'z'])) => Some("Etc/UTC"),
        None => None,
    }
}

/// A wall clock in `zone` (None or unknown: floating) as the user's local wall clock.
pub fn zone_to_local(wall: NaiveDateTime, zone: Option<&str>) -> NaiveDateTime {
    let Some(z) = zone.and_then(tz_of) else { return wall };
    let utc = match z.from_local_datetime(&wall) {
        chrono::LocalResult::Single(t) => t.naive_utc(),
        chrono::LocalResult::Ambiguous(a, _) => a.naive_utc(),
        // a time skipped by a DST change: the hour after it
        chrono::LocalResult::None => wall.checked_add_signed(Duration::hours(1)).and_then(|t| z.from_local_datetime(&t).earliest()).map(|t| t.naive_utc()).unwrap_or(wall),
    };
    utc.checked_add_offset(Local.offset_from_utc_datetime(&utc)).unwrap_or(wall)
}

/// A wall clock in `zone` as a UTC instant (milliseconds); floating times are on the local clock.
pub fn zone_to_utc_ms(wall: NaiveDateTime, zone: Option<&str>) -> i64 {
    match zone.and_then(tz_of) {
        Some(z) => z.from_local_datetime(&wall).earliest().or_else(|| wall.checked_add_signed(Duration::hours(1)).and_then(|t| z.from_local_datetime(&t).earliest()))
            .map(|t| t.timestamp_millis()).unwrap_or_else(|| wall.and_utc().timestamp_millis()),
        None => Local.from_local_datetime(&wall).earliest().map(|t| t.timestamp_millis()).unwrap_or_else(|| wall.and_utc().timestamp_millis()),
    }
}

pub fn utc_ms_to_wall(ms: i64, zone: Option<&str>) -> Option<NaiveDateTime> {
    let utc = chrono::DateTime::from_timestamp_millis(ms)?.naive_utc();
    let offset = zone.and_then(tz_of).map_or_else(|| Local.offset_from_utc_datetime(&utc).fix(), |z| z.offset_from_utc_datetime(&utc).fix());
    utc.checked_add_offset(offset)
}

/// The local wall clock as the wall clock of `zone`.
pub fn local_to_zone(local: NaiveDateTime, zone: Option<&str>) -> NaiveDateTime {
    let Some(z) = zone.and_then(tz_of) else { return local };
    match Local.from_local_datetime(&local).earliest() {
        Some(t) => t.naive_utc().checked_add_offset(t.with_timezone(&z).offset().fix()).unwrap_or(local),
        None => local,
    }
}

/// Every IANA zone name, for the editor's time-zone picker.
pub fn all_zones() -> Vec<&'static str> { chrono_tz::TZ_VARIANTS.iter().map(|z| z.name()).collect() }

/// Zones matching a typed query (case-insensitive, "new york" finds America/New_York).
pub fn search_zones(q: &str, max: usize) -> Vec<String> {
    let q = q.trim().to_lowercase().replace(' ', "_");
    if q.is_empty() { return vec![]; }
    let mut hits: Vec<(usize, &str)> = all_zones().into_iter().filter_map(|z| {
        let l = z.to_lowercase();
        let city = l.rsplit('/').next().unwrap_or(&l).to_string();
        if city.starts_with(&q) { Some((0, z)) } else if l.starts_with(&q) { Some((1, z)) } else if l.contains(&q) { Some((2, z)) } else { None }
    }).collect();
    hits.sort();
    hits.into_iter().take(max).map(|(_, z)| z.to_string()).collect()
}

// ---------------- rules ----------------

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub freq: String,
    pub interval: i64,
    /// (weekday, nthOfPeriod)
    pub by_day: Vec<(Weekday, Option<i64>)>,
    pub by_month_day: Vec<i64>,
    pub by_month: Vec<u32>,
    pub by_set_pos: Vec<i64>,
    pub count: Option<i64>,
    pub until: Option<NaiveDateTime>,
    pub first_dow: Weekday,
}

impl Rule {
    pub fn simple(freq: &str) -> Rule {
        Rule { freq: freq.into(), interval: 1, by_day: vec![], by_month_day: vec![], by_month: vec![], by_set_pos: vec![], count: None, until: None, first_dow: Weekday::Mon }
    }

    pub fn parse(r: &Value) -> Rule {
        Rule {
            freq: r["frequency"].as_str().unwrap_or("weekly").to_lowercase(),
            interval: r["interval"].as_i64().unwrap_or(1).max(1),
            by_day: r["byDay"].as_array().map(|a| a.iter().take(MAX_SELECTOR_ENTRIES).filter_map(|d| Some((weekday_of(d["day"].as_str()?)?, d["nthOfPeriod"].as_i64().filter(|n| *n != 0)))).collect()).unwrap_or_default(),
            by_month_day: r["byMonthDay"].as_array().map(|a| a.iter().take(MAX_SELECTOR_ENTRIES).filter_map(|x| x.as_i64()).collect()).unwrap_or_default(),
            // byMonth is a list of strings ("3", "3L" for a leap month)
            by_month: r["byMonth"].as_array().map(|a| a.iter().take(MAX_SELECTOR_ENTRIES).filter_map(|x| x.as_str().map(|s| s.trim_end_matches('L').to_string()).or(x.as_u64().map(|n| n.to_string())).and_then(|s| s.parse().ok())).filter(|m| (1..=12).contains(m)).collect()).unwrap_or_default(),
            by_set_pos: r["bySetPosition"].as_array().map(|a| a.iter().take(MAX_SELECTOR_ENTRIES).filter_map(|x| x.as_i64()).collect()).unwrap_or_default(),
            count: r["count"].as_i64().filter(|c| *c > 0),
            until: r["until"].as_str().and_then(parse_local),
            first_dow: r["firstDayOfWeek"].as_str().and_then(weekday_of).unwrap_or(Weekday::Mon),
        }
    }

    /// The rule as sent to the server: only the parts in use (Bulwark createRecurrenceRule; no
    /// rscale/skip, which made Stalwart write RSCALE=GREGORIAN;SKIP=OMIT that DAVx5 rejects).
    pub fn to_json(&self) -> Value {
        let mut v = json!({"@type": "RecurrenceRule", "frequency": self.freq, "interval": self.interval});
        if !self.by_day.is_empty() {
            v["byDay"] = Value::Array(self.by_day.iter().map(|(d, n)| {
                let mut o = json!({"@type": "NDay", "day": DAYS[d.num_days_from_monday() as usize]});
                if let Some(n) = n { o["nthOfPeriod"] = json!(n); }
                o
            }).collect());
        }
        if !self.by_month_day.is_empty() { v["byMonthDay"] = json!(self.by_month_day); }
        if !self.by_month.is_empty() { v["byMonth"] = Value::Array(self.by_month.iter().map(|m| json!(m.to_string())).collect()); }
        if !self.by_set_pos.is_empty() { v["bySetPosition"] = json!(self.by_set_pos); }
        if let Some(c) = self.count { v["count"] = json!(c); }
        if let Some(u) = self.until { v["until"] = json!(fmt_local(u)); }
        v
    }

    /// What the plain Daily/Weekly/Monthly/Yearly presets write (Bulwark isSimpleRecurrenceRule).
    pub fn is_simple(&self) -> bool {
        ["daily", "weekly", "monthly", "yearly"].contains(&self.freq.as_str()) && self.interval == 1 && self.by_day.is_empty()
            && self.by_month_day.is_empty() && self.by_month.is_empty() && self.by_set_pos.is_empty() && self.count.is_none() && self.until.is_none()
    }

    /// Bulwark buildRecurrenceSummary: "Every 2 weeks on Mon, Wed · 12 occurrences".
    pub fn summary(&self) -> String {
        let n = self.interval;
        let unit = |one: &str, many: &str| if n > 1 { format!("Every {n} {many}") } else { one.to_string() };
        let mut s = match self.freq.as_str() {
            "daily" => unit("Daily", "days"),
            "weekly" => unit("Weekly", "weeks"),
            "monthly" => unit("Monthly", "months"),
            "yearly" => unit("Yearly", "years"),
            "hourly" => unit("Hourly", "hours"),
            "minutely" => unit("Every minute", "minutes"),
            f => f.to_string(),
        };
        if self.freq == "weekly" && !self.by_day.is_empty() {
            let mut d: Vec<usize> = self.by_day.iter().map(|(w, _)| w.num_days_from_monday() as usize).collect();
            d.sort();
            d.dedup();
            s += &format!(" on {}", d.iter().map(|i| DAY_NAMES[*i]).collect::<Vec<_>>().join(", "));
        }
        if self.freq == "monthly" || self.freq == "yearly" {
            if self.freq == "yearly" {
                if let Some(month) = self.by_month.first().and_then(|m| m.checked_sub(1)).and_then(|i| MONTHS.get(i as usize)) { s += &format!(" in {month}"); }
            }
            if let Some((d, nth)) = self.nth_day() {
                s += &format!(" on the {} {}", nth_label(nth), DAY_LONG[d.num_days_from_monday() as usize]);
            } else if let Some(md) = self.by_month_day.first() {
                s += &format!(" on day {md}");
            }
        }
        if let Some(c) = self.count {
            s += &format!(" · {c} occurrence{}", if c == 1 { "" } else { "s" });
        } else if let Some(u) = self.until {
            s += &format!(" · until {}", crate::cal_fmt::DateFmt::current().date(u.date()));
        }
        s
    }

    /// An "nth weekday" pattern: byDay with nthOfPeriod, or one byDay with one bySetPosition.
    pub fn nth_day(&self) -> Option<(Weekday, i64)> {
        if self.by_day.len() != 1 { return None; }
        let (d, n) = self.by_day[0];
        n.map(|n| (d, n)).or_else(|| (self.by_set_pos.len() == 1).then(|| (d, self.by_set_pos[0])))
    }
}

fn nth_label(n: i64) -> String {
    match n { -1 => "last".into(), 1 => "first".into(), 2 => "second".into(), 3 => "third".into(), 4 => "fourth".into(), 5 => "fifth".into(), n => n.to_string() }
}

/// Whether two rule lists describe the same occurrences (Bulwark sameRecurrenceRules): parts left
/// out and parts at their default are the same, by-lists in any order.
pub fn same_rules(a: &Value, b: &Value) -> bool {
    let norm = |v: &Value| -> Vec<String> {
        let rules = if v.is_object() { std::slice::from_ref(v) } else { v.as_array().map(Vec::as_slice).unwrap_or_default() };
        let mut out: Vec<String> = rules.iter().map(|raw| {
            let mut r = Rule::parse(raw);
            r.by_day.sort_by_key(|(d, n)| (d.num_days_from_monday(), *n));
            r.by_month_day.sort();
            r.by_month.sort();
            r.by_set_pos.sort();
            let mut extra = serde_json::Map::new();
            for (key, value) in raw.as_object().into_iter().flatten() {
                if matches!(key.as_str(), "@type" | "frequency" | "interval" | "count" | "until" | "firstDayOfWeek")
                    || (SELECTORS.contains(&key.as_str()) && value.as_array().is_none_or(|a| a.len() <= MAX_SELECTOR_ENTRIES))
                    || value.is_null() || matches!((key.as_str(), value.as_str().map(str::to_ascii_lowercase).as_deref()),
                        ("rscale", Some("gregorian")) | ("skip", Some("omit"))) { continue; }
                let mut value = value.clone();
                if key.starts_with("by") {
                    if let Some(values) = value.as_array_mut() {
                        values.sort_by_cached_key(Value::to_string);
                        if values.is_empty() { continue; }
                    }
                }
                extra.insert(key.clone(), value);
            }
            format!("{r:?} {extra:?}")
        }).collect();
        out.sort();
        out
    };
    norm(a) == norm(b)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    (28..=31).rev().find(|d| NaiveDate::from_ymd_opt(y, m, *d).is_some()).unwrap_or(0)
}

/// Days of month `m` the rule's byDay / byMonthDay give (or the start's day when neither is set).
fn month_days(r: &Rule, y: i32, m: u32, start_day: u32) -> Vec<NaiveDate> {
    let dim = days_in_month(y, m) as i64;
    let date = |d: i64| NaiveDate::from_ymd_opt(y, m, d as u32);
    let mut out: Vec<NaiveDate> = vec![];
    if !r.by_month_day.is_empty() {
        for &md in &r.by_month_day {
            let d = if md < 0 { dim + 1 + md } else { md };
            if (1..=dim).contains(&d) { out.extend(date(d)); }
        }
        if !r.by_day.is_empty() { out.retain(|d| r.by_day.iter().any(|(w, _)| *w == d.weekday())); }
    } else if !r.by_day.is_empty() {
        for &(w, nth) in &r.by_day {
            let all: Vec<NaiveDate> = (1..=dim).filter_map(date).filter(|d| d.weekday() == w).collect();
            match nth {
                Some(n) if n > 0 => out.extend(usize::try_from(n - 1).ok().and_then(|i| all.get(i)).copied()),
                Some(n) if n < 0 => out.extend(usize::try_from(n.unsigned_abs()).ok().and_then(|n| all.len().checked_sub(n)).and_then(|i| all.get(i)).copied()),
                _ => out.extend(all),
            }
        }
    } else if (start_day as i64) <= dim {
        out.extend(date(start_day as i64));
    }
    out.sort();
    out.dedup();
    out
}

fn apply_set_pos(mut v: Vec<NaiveDateTime>, pos: &[i64]) -> Vec<NaiveDateTime> {
    v.sort();
    v.dedup();
    if pos.is_empty() { return v; }
    let n = v.len() as i64;
    let mut out: Vec<NaiveDateTime> = pos.iter().filter_map(|&p| {
        let i = if p > 0 { p - 1 } else { n + p };
        (0..n).contains(&i).then(|| v[i as usize])
    }).collect();
    out.sort();
    out.dedup();
    out
}

/// Occurrence starts (wall clock of the event's zone) of one rule from `start`, up to `to`
/// (exclusive). The start itself is always the first occurrence (RFC 5545 §3.8.5.3; COUNT counts it).
pub fn rule_starts(start: NaiveDateTime, r: &Rule, to: NaiveDateTime, max: usize) -> Vec<NaiveDateTime> {
    rule_starts_in(start, r, start, to, max, true).0
}

pub(crate) fn has_rule_start(start: NaiveDateTime, rule: &Rule, at: NaiveDateTime) -> bool {
    at >= start && at.checked_add_signed(Duration::nanoseconds(1))
        .is_some_and(|end| !rule_starts_in(start, rule, at, end, 1, true).0.is_empty())
}

pub(crate) fn has_exclusion_start(start: NaiveDateTime, rule: &Rule, at: NaiveDateTime) -> bool {
    at >= start && at.checked_add_signed(Duration::nanoseconds(1))
        .is_some_and(|end| !rule_starts_in(start, rule, at, end, 1, false).0.is_empty())
}

fn rule_starts_in(start: NaiveDateTime, r: &Rule, from: NaiveDateTime, to: NaiveDateTime, max: usize, seed: bool) -> (Vec<NaiveDateTime>, bool) {
    bounded_rule_starts(start, r, from, to, max, seed, None)
}

fn bounded_rule_starts(start: NaiveDateTime, r: &Rule, from: NaiveDateTime, to: NaiveDateTime, max: usize, seed: bool, deadline: Option<Instant>) -> (Vec<NaiveDateTime>, bool) {
    let mut out = Vec::new();
    if start >= to || from >= to || max == 0 { return (out, false); }
    if seed && start >= from { out.push(start); }
    if seed && r.count == Some(1) { return (out, false); }
    let t = start.time();
    let mut n = i64::from(seed);
    let interval = r.interval.max(1);
    let past = |d| d >= to || r.until.is_some_and(|u| d > u);
    // COUNT needs the occurrences before the requested window. Other rules can seek to it.
    let age = from.signed_duration_since(start);
    let years = i64::from(from.year()) - i64::from(start.year());
    let elapsed = match r.freq.as_str() {
        "minutely" => age.num_minutes(), "hourly" => age.num_hours(), "daily" => age.num_days(),
        "weekly" => age.num_weeks(), "monthly" => years * 12 + i64::from(from.month()) - i64::from(start.month()),
        "yearly" => years, _ => 0,
    };
    let first = if r.count.is_some() { 0 } else { (elapsed / interval - 1).max(0) };
    'outer: for offset in 0..=20_000 {
        if offset == 20_000 || deadline.is_some_and(|end| Instant::now() >= end) { return (out, true); }
        let Some(period) = first.checked_add(offset) else { break };
        let Some(step) = period.checked_mul(interval) else { break };
        let cands: Vec<NaiveDateTime> = match r.freq.as_str() {
            "daily" => {
                let Some(d) = Duration::try_days(step).and_then(|dt| start.date().checked_add_signed(dt)) else { break };
                if past(d.and_time(t)) { break; }
                let ok = (r.by_day.is_empty() || r.by_day.iter().any(|(w, _)| *w == d.weekday()))
                    && (r.by_month.is_empty() || r.by_month.contains(&d.month()))
                    && (r.by_month_day.is_empty() || r.by_month_day.iter().any(|&md| md == d.day() as i64 || md == d.day() as i64 - days_in_month(d.year(), d.month()) as i64 - 1));
                if ok { vec![d.and_time(t)] } else { vec![] }
            }
            "weekly" => {
                let off = (start.date().weekday().num_days_from_monday() + 7 - r.first_dow.num_days_from_monday()) % 7;
                let base = i64::from(start.date().num_days_from_ce()) - i64::from(off);
                let Some(ws) = step.checked_mul(7).and_then(|n| n.checked_add(base)) else { break };
                if ws > i64::from(to.date().num_days_from_ce()) || r.until.is_some_and(|u| ws > i64::from(u.date().num_days_from_ce())) { break; }
                let days: Vec<Weekday> = if r.by_day.is_empty() { vec![start.weekday()] } else { r.by_day.iter().map(|(w, _)| *w).collect() };
                let v: Vec<NaiveDateTime> = (0..7).filter_map(|i| i32::try_from(ws + i).ok().and_then(NaiveDate::from_num_days_from_ce_opt)).filter(|d| days.contains(&d.weekday()))
                    .filter(|d| r.by_month.is_empty() || r.by_month.contains(&d.month())).map(|d| d.and_time(t)).collect();
                apply_set_pos(v, &r.by_set_pos)
            }
            "monthly" => {
                let Some(month) = u32::try_from(step).ok().and_then(|n| start.date().with_day(1)?.checked_add_months(Months::new(n))) else { break };
                if past(month.and_time(t)) { break; }
                let (y, m) = (month.year(), month.month());
                if !r.by_month.is_empty() && !r.by_month.contains(&m) { vec![] } else {
                    apply_set_pos(month_days(r, y, m, start.day()).into_iter().map(|d| d.and_time(t)).collect(), &r.by_set_pos)
                }
            }
            "yearly" => {
                let Some(year) = i32::try_from(step).ok().and_then(|n| start.year().checked_add(n)).and_then(|y| NaiveDate::from_ymd_opt(y, 1, 1)) else { break };
                if past(year.and_time(t)) { break; }
                let y = year.year();
                let months: Vec<u32> = if r.by_month.is_empty() { vec![start.month()] } else { r.by_month.clone() };
                let mut v: Vec<NaiveDateTime> = vec![];
                if r.by_month.is_empty() && r.by_month_day.is_empty() && r.by_day.iter().any(|(_, n)| n.is_some()) {
                    // nth weekday of the year
                    let all: Vec<NaiveDate> = year.iter_days().take_while(|d| d.year() == y).collect();
                    for &(w, nth) in &r.by_day {
                        let ds: Vec<&NaiveDate> = all.iter().filter(|d| d.weekday() == w).collect();
                        if let Some(n) = nth {
                            let i = if n > 0 { n - 1 } else { ds.len() as i64 + n };
                            if let Some(d) = usize::try_from(i).ok().and_then(|i| ds.get(i)) { v.push(d.and_time(t)); }
                        }
                    }
                } else {
                    for m in months { v.extend(month_days(r, y, m, start.day()).into_iter().map(|d| d.and_time(t))); }
                }
                apply_set_pos(v, &r.by_set_pos)
            }
            "hourly" | "minutely" => {
                let advance = if r.freq == "hourly" { Duration::try_hours(step) } else { Duration::try_minutes(step) };
                let Some(d) = advance.and_then(|dt| start.checked_add_signed(dt)) else { break };
                vec![d]
            }
            _ => break,
        };
        for c in cands {
            if c < start || (seed && c == start) { continue; }
            if past(c) || r.count.is_some_and(|k| n >= k) { break 'outer; }
            n += 1;
            if c >= from {
                if out.len() >= max { return (out, true); }
                out.push(c);
            }
        }
        if r.count.is_some_and(|k| n >= k) { break; }
    }
    (out, false)
}

/// One occurrence of an event: its start and end on the event's own clock, its recurrence id
/// (None for a single event) and the override that changes it, if any.
#[derive(Clone, Debug)]
pub struct Occurrence {
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub rid: Option<String>,
    pub patch: Option<Value>,
    pub all_day: bool,
    /// Exact instants for zoned events, including the repeated hour of a DST fold.
    pub utc_span: Option<(i64, i64)>,
}

/// The event's duration, an all-day event at least one day.
pub fn event_duration(e: &Value) -> Duration {
    let all_day = e["showWithoutTime"] == true;
    let default = if all_day { Duration::days(1) } else { Duration::hours(1) };
    let duration = e["duration"].as_str().and_then(duration_secs).and_then(Duration::try_seconds).unwrap_or(default);
    if all_day && duration <= Duration::zero() { default } else { duration.max(Duration::zero()) }
}

/// Resolve an override by recurrence id even if its edited start is outside the current view.
pub fn occurrence_at(e: &Value, rid: Option<&str>) -> Option<Occurrence> {
    let id = match rid { Some(rid) => Some(parse_local(rid)?), None => None };
    let patch = rid.and_then(|rid| override_entry(e, rid)).map(|(_, value)| value);
    let start = id.or_else(|| e["start"].as_str().and_then(parse_local))?;
    event_occurrence(e, start, id, patch)
}

pub(crate) fn override_entry<'a>(e: &'a Value, rid: &str) -> Option<(&'a String, &'a Value)> {
    let overrides = e["recurrenceOverrides"].as_object()?;
    let parsed = parse_local(rid)?;
    overrides.get_key_value(rid).or_else(|| overrides.iter().find(|(key, _)| parse_local(key) == Some(parsed)))
}

fn event_occurrence(e: &Value, seed: NaiveDateTime, rid: Option<NaiveDateTime>, patch: Option<&Value>) -> Option<Occurrence> {
    let get = |key: &str| patch.and_then(|p| p.get(key)).unwrap_or(&e[key]);
    let start = patch.and_then(|p| p["start"].as_str()).and_then(parse_local).unwrap_or(seed);
    let all_day = get("showWithoutTime").as_bool() == Some(true);
    let raw = get("duration").as_str();
    let default = if all_day { Duration::days(1) } else { Duration::hours(1) };
    let dur = raw.and_then(duration_secs).and_then(Duration::try_seconds).unwrap_or(default);
    let dur = if all_day && dur <= Duration::zero() { default } else { dur.max(Duration::zero()) };
    let raw_start = patch.and_then(|p| p["start"].as_str()).or_else(|| e["start"].as_str());
    let zone = event_zone(raw_start, get("timeZone").as_str(), all_day).filter(|z| tz_of(z).is_some());
    let (end, utc_span) = if let Some(zone) = zone {
        // JSCalendar adds weeks/days on the wall clock and hours/minutes/seconds as elapsed time.
        let days = raw.filter(|s| duration_secs(s).is_some_and(|n| n > 0))
            .and_then(|s| duration_secs(s.split('T').next()?)).unwrap_or(0);
        let wall = start.checked_add_signed(Duration::try_seconds(days)?)?;
        let first = zone_to_utc_ms(start, Some(zone));
        let last = zone_to_utc_ms(wall, Some(zone)).checked_add((dur.num_seconds() - days).checked_mul(1000)?)?;
        (utc_ms_to_wall(last, Some(zone))?, Some((first, last)))
    } else { (start.checked_add_signed(dur)?, None) };
    Some(Occurrence { start, end, rid: rid.map(fmt_local), patch: patch.cloned(), all_day, utc_span })
}

/// The occurrences of `e` whose wall-clock span overlaps [from, to) (wall clock of the event's
/// zone). Excluded overrides are left out, overrides that move an occurrence are applied and
/// override dates no rule gives are added.
pub fn occurrences(e: &Value, from: NaiveDateTime, to: NaiveDateTime) -> Vec<Occurrence> {
    occurrences_with_limit(e, from, to).0
}

pub(crate) fn occurrences_with_limit(e: &Value, from: NaiveDateTime, to: NaiveDateTime) -> (Vec<Occurrence>, bool) {
    collect_occurrences(e, from, to, MAX_STARTS_IN_WINDOW, None, false)
}

pub(crate) fn occurrences_for_view(e: &Value, from: NaiveDateTime, to: NaiveDateTime, remaining: usize, deadline: Instant) -> (Vec<Occurrence>, bool) {
    collect_occurrences(e, from, to, remaining.min(MAX_STARTS_IN_WINDOW), Some(deadline), false)
}

/// Reminder callers need certainty about exclusions, even when inclusion expansion is partial.
/// Read the complete exception map for the series so older exceptions can't mask current ones.
pub(crate) fn occurrences_for_reminders(e: &Value, from: NaiveDateTime, to: NaiveDateTime) -> (Vec<Occurrence>, bool) {
    collect_occurrences(e, from, to, MAX_STARTS_IN_WINDOW, None, true)
}

fn collect_occurrences(e: &Value, from: NaiveDateTime, to: NaiveDateTime, limit: usize, deadline: Option<Instant>, reminders: bool) -> (Vec<Occurrence>, bool) {
    let Some(start) = e["start"].as_str().and_then(parse_local) else { return (vec![], false) };
    let dur = event_duration(e);
    let rules = rules(e);
    let excluded = e["excludedRecurrenceRules"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut limited = rules.len() + excluded.len() > MAX_RULES;
    let mut overrides = HashMap::new();
    if let Some(raw) = e["recurrenceOverrides"].as_object() {
        limited |= !reminders && raw.len() > MAX_OVERRIDES;
        let limit = if reminders { raw.len() } else { MAX_OVERRIDES };
        for (key, value) in raw.iter().take(limit) {
            if let Some(date) = parse_local(key) { overrides.entry(date).or_insert(value); }
        }
    }
    let overlap = |o: &Occurrence| {
        let (s, end) = (o.start.min(o.end), o.start.max(o.end));
        s < to && (end > from || (s == end && s >= from))
    };
    if rules.is_empty() && excluded.is_empty() && overrides.is_empty() {
        return (event_occurrence(e, start, None, None).filter(overlap).into_iter().collect(), limited);
    }
    let pad = if event_zone(e["start"].as_str(), e["timeZone"].as_str(), e["showWithoutTime"] == true).is_some() && dur > Duration::zero() { Duration::days(1) } else { Duration::zero() };
    let lower = from.checked_sub_signed(dur).and_then(|d| d.checked_sub_signed(pad)).unwrap_or(NaiveDateTime::MIN);
    let expand = |rule: &Value, seed| {
        let (starts, bounded) = bounded_rule_starts(start, &Rule::parse(rule), lower, to, limit, seed, deadline);
        let oversized = SELECTORS.iter().any(|key| rule[*key].as_array().is_some_and(|s| s.len() > MAX_SELECTOR_ENTRIES));
        (starts, bounded || oversized)
    };
    let mut starts = BTreeSet::new();
    for rule in rules.iter().take(MAX_RULES) {
        let (generated, bounded) = expand(rule, true);
        starts.extend(generated);
        limited |= bounded;
    }
    if rules.is_empty() { starts.insert(start); }
    let slots = MAX_RULES.saturating_sub(rules.len());
    let mut exclusions_limited = excluded.len() > slots;
    let mut excl = HashSet::new();
    for rule in excluded.iter().take(slots) {
        let (dates, bounded) = expand(rule, false);
        excl.extend(dates);
        exclusions_limited |= bounded;
    }
    if reminders && exclusions_limited { return (vec![], true); }
    limited |= exclusions_limited;
    if !reminders { starts.retain(|s| !excl.contains(s)); }
    // An override can add an occurrence or move one into the window from a distant date.
    starts.extend(overrides.keys().copied());
    let mut out: Vec<_> = starts.into_iter().filter_map(|rid| {
        let patch = overrides.get(&rid).copied();
        if !reminders && patch.is_some_and(|p| p["excluded"] == true) { return None; }
        // Keep confirmed cancellations in the reminder timeline so an absolute alert for one
        // cannot be reassigned to the next event. The displayed calendar omits them as usual.
        let excluded = reminders && patch.is_none() && excl.contains(&rid);
        let excluded_patch = excluded.then(|| json!({"excluded":true}));
        let patch = excluded_patch.as_ref().or(patch);
        event_occurrence(e, rid, Some(rid), patch).filter(overlap)
    }).collect();
    out.sort_by_key(|o| o.start);
    (out, limited)
}

/// How many occurrences of `rule` from `series_start` come before `split` (Bulwark
/// occurrencesBefore), for the COUNT left to a series split off at `split`.
pub fn occurrences_before(series_start: NaiveDateTime, rule: &Rule, split: NaiveDateTime) -> i64 {
    let mut r = rule.clone();
    r.count = None;
    rule_starts(series_start, &r, split, 1_000_000).len() as i64
}

pub(crate) fn exclusions_before(start: NaiveDateTime, rule: &Rule, split: NaiveDateTime) -> i64 {
    rule_starts_in(start, rule, start, split, 1_000_000, false).0.len() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dt(s: &str) -> NaiveDateTime { parse_local(s).unwrap() }

    #[test]
    fn default_recurrence_metadata_does_not_change_editor_or_feed_equality() {
        let saved = json!({"@type":"RecurrenceRule", "frequency":"monthly", "interval":1,
            "firstDayOfWeek":"MO", "rscale":"GREGORIAN", "skip":"OMIT", "bySecond":[]});
        let chosen = json!({"frequency":"monthly"});
        assert!(same_rules(&saved, &chosen));
        assert!(same_rules(&json!([saved.clone()]), &chosen));
        let mut changed = saved;
        changed["skip"] = json!("forward");
        assert!(!same_rules(&changed, &chosen));
    }

    #[test]
    fn empty_periods_and_extreme_interval_end_at_the_requested_bound() {
        let start = dt("2040-02-29T09:00:00");
        for frequency in ["yearly", "monthly", "weekly", "daily", "hourly", "minutely"] {
            let r = Rule::parse(&json!({"frequency": frequency, "interval": i64::MAX, "byMonth": ["2"]}));
            assert_eq!(rule_starts(start, &r, dt("2041-03-01T00:00:00"), 100), [start]);
        }
        let r = Rule::parse(&json!({"frequency": "yearly", "interval": 1000003}));
        assert_eq!(rule_starts(start, &r, dt("2041-03-01T00:00:00"), 100), [start]);
        let never = Rule::parse(&json!({"frequency":"monthly", "byDay":[{"day":"tu", "nthOfPeriod":i64::MIN}]}));
        assert_eq!(rule_starts(start, &never, dt("2040-04-01T00:00:00"), 100), [start]);
        assert!(rule_starts(start, &r, start, 100).is_empty());
        assert!(rule_starts(start, &r, dt("2041-03-01T00:00:00"), 0).is_empty());
        assert!(parse_local("abcdefghijklmnopqrşü").is_none());
        assert!(duration_secs("P9223372036854775807W").is_none());
        assert!(duration_secs("PT9223372036854775807S1S").is_none());
    }

    #[test]
    fn recent_windows_seek_old_series_and_include_moved_overrides_once() {
        let e = json!({"start":"2000-01-01T10:00:00", "duration":"PT1H", "recurrenceRules":[{"frequency":"minutely"}],
            "recurrenceOverrides": {"2040-02-29T10:00:00":{"excluded":true}, "2099-01-01T10:00:00":{"start":"2040-02-29T10:01:00", "title":"Moved"}}});
        let got = occurrences(&e, dt("2040-02-29T10:00:00"), dt("2040-02-29T10:03:00"));
        assert!(got.iter().all(|o| o.rid.as_deref() != Some("2040-02-29T10:00:00")));
        assert_eq!(got.iter().filter(|o| o.patch.as_ref().is_some_and(|p| p["title"] == "Moved")).count(), 1);
        assert!(got.iter().any(|o| o.rid.as_deref() == Some("2040-02-29T10:02:00")));
    }

    #[test]
    fn a_jscalendar_2_rule_expands_in_the_calendar_window() {
        let event = json!({"start":"2040-02-29T00:00:00", "duration":"P1D", "showWithoutTime":true,
            "recurrenceRule":{"frequency":"yearly", "interval":65535}});
        let leap = occurrences(&event, dt("2040-02-27T00:00:00"), dt("2040-03-05T00:00:00"));
        assert_eq!(leap.len(), 1);
        assert_eq!(leap[0].rid.as_deref(), Some("2040-02-29T00:00:00"));
        assert!(occurrences(&event, dt("2041-02-27T00:00:00"), dt("2041-03-05T00:00:00")).is_empty());
    }

    #[test]
    fn minutely_calendar_expansion_reports_a_truncated_window() {
        let event = json!({"id":"dense", "start":"2026-12-01T00:00:00", "duration":"PT1M",
            "recurrenceRule":{"frequency":"minutely"}});
        let start = dt("2026-12-01T00:00:00");
        let (got, limited) = occurrences_with_limit(&event, start, dt("2026-12-02T00:00:00"));
        assert_eq!(got.len(), 1440);
        assert!(!limited);
        let (got, limited) = occurrences_with_limit(&event, start, dt("2026-12-06T00:00:00"));
        assert_eq!(got.len(), MAX_STARTS_IN_WINDOW);
        assert!(limited);
        let cp = crate::calendar::cal_prefs_of(&crate::settings::Settings::with_prefs(Default::default()));
        assert!(crate::calendar::expand_with_limit(&[event], &[], &cp, start.date(), dt("2026-12-06T00:00:00").date()).1);
    }

    #[test]
    fn durations_round_trip() {
        assert_eq!(duration_secs("PT1H30M"), Some(5400));
        assert_eq!(duration_secs("P1D"), Some(86400));
        assert_eq!(duration_secs("-PT15M"), Some(-900));
        assert_eq!(duration_secs("P1W"), Some(604800));
        assert_eq!(duration_secs("P1DT2H"), Some(93600));
        assert_eq!(duration_secs("PT"), None);
        assert_eq!(duration_secs("bogus"), None);
        assert_eq!(duration_string(5400), "PT1H30M");
        assert_eq!(duration_string(86400 * 2), "P2D");
        assert_eq!(duration_string(0), "PT0S");
        assert_eq!(duration_string(93600), "P1DT2H");
    }

    #[test]
    fn weekly_by_day_interval_count() {
        let r = Rule::parse(&json!({"frequency": "weekly", "interval": 2, "byDay": [{"day": "mo"}, {"day": "we"}], "count": 5}));
        let v = rule_starts(dt("2026-11-02T09:00:00"), &r, dt("2027-12-01T00:00:00"), 100);
        let s: Vec<String> = v.iter().map(|d| d.format("%m-%d").to_string()).collect();
        assert_eq!(s, ["11-02", "11-04", "11-16", "11-18", "11-30"]);
    }

    #[test]
    fn until_is_inclusive_and_start_counts() {
        let r = Rule::parse(&json!({"frequency": "daily", "until": "2026-11-05T09:00:00"}));
        assert_eq!(rule_starts(dt("2026-11-01T09:00:00"), &r, dt("2027-01-01T00:00:00"), 100).len(), 5);
        let r = Rule::parse(&json!({"frequency": "daily", "count": 1}));
        assert_eq!(rule_starts(dt("2026-11-01T09:00:00"), &r, dt("2027-01-01T00:00:00"), 100).len(), 1);
    }

    #[test]
    fn monthly_nth_and_last_weekday() {
        let r = Rule::parse(&json!({"frequency": "monthly", "byDay": [{"day": "th", "nthOfPeriod": 3}], "count": 3}));
        let v = rule_starts(dt("2026-11-19T10:00:00"), &r, dt("2028-01-01T00:00:00"), 100);
        let s: Vec<String> = v.iter().map(|d| d.format("%Y-%m-%d").to_string()).collect();
        assert_eq!(s, ["2026-11-19", "2026-12-17", "2027-01-21"]);
        let r = Rule::parse(&json!({"frequency": "monthly", "byDay": [{"day": "fr", "nthOfPeriod": -1}], "count": 2}));
        let v = rule_starts(dt("2026-11-27T10:00:00"), &r, dt("2028-01-01T00:00:00"), 100);
        assert_eq!(v[1].format("%Y-%m-%d").to_string(), "2026-12-25");
        // bySetPosition spelling of the same pattern
        let r = Rule::parse(&json!({"frequency": "monthly", "byDay": [{"day": "fr"}], "bySetPosition": [-1], "count": 2}));
        assert_eq!(rule_starts(dt("2026-11-27T10:00:00"), &r, dt("2028-01-01T00:00:00"), 100)[1].format("%Y-%m-%d").to_string(), "2026-12-25");
    }

    #[test]
    fn monthly_day_31_skips_short_months() {
        let r = Rule::parse(&json!({"frequency": "monthly", "count": 3}));
        let v = rule_starts(dt("2027-01-31T08:00:00"), &r, dt("2028-01-01T00:00:00"), 100);
        let s: Vec<String> = v.iter().map(|d| d.format("%m-%d").to_string()).collect();
        assert_eq!(s, ["01-31", "03-31", "05-31"]);
    }

    #[test]
    fn yearly_in_month_on_day() {
        let r = Rule::parse(&json!({"frequency": "yearly", "byMonth": ["3"], "byMonthDay": [15]}));
        let v = rule_starts(dt("2026-03-15T00:00:00"), &r, dt("2029-01-01T00:00:00"), 100);
        assert_eq!(v.len(), 3);
        assert_eq!(v[2].format("%Y-%m-%d").to_string(), "2028-03-15");
    }

    #[test]
    fn overrides_exclusions_and_moves() {
        let e = json!({"start": "2026-11-02T09:00:00", "duration": "PT1H", "recurrenceRules": [{"frequency": "daily", "count": 4}],
            "recurrenceOverrides": {"2026-11-03T09:00:00": {"excluded": true}, "2026-11-04T09:00:00": {"start": "2026-11-04T15:00:00", "title": "Moved"}}});
        let o = occurrences(&e, dt("2026-11-01T00:00:00"), dt("2026-12-01T00:00:00"));
        assert_eq!(o.len(), 3);
        assert_eq!(o[1].start, dt("2026-11-04T15:00:00"));
        assert_eq!(o[1].rid.as_deref(), Some("2026-11-04T09:00:00"));
        assert_eq!(o[1].patch.as_ref().unwrap()["title"], "Moved");
        // a single event in range, and out of it
        let s = json!({"start": "2026-11-02T09:00:00", "duration": "PT1H"});
        assert_eq!(occurrences(&s, dt("2026-11-02T00:00:00"), dt("2026-11-03T00:00:00")).len(), 1);
        assert!(occurrences(&s, dt("2026-11-03T00:00:00"), dt("2026-11-04T00:00:00")).is_empty());
    }

    #[test]
    fn summaries() {
        assert_eq!(Rule::parse(&json!({"frequency": "weekly", "interval": 2, "byDay": [{"day": "we"}, {"day": "mo"}], "count": 12})).summary(), "Every 2 weeks on Mon, Wed · 12 occurrences");
        assert_eq!(Rule::parse(&json!({"frequency": "monthly", "byDay": [{"day": "th", "nthOfPeriod": 3}]})).summary(), "Monthly on the third Thursday");
        assert_eq!(Rule::parse(&json!({"frequency": "yearly", "byMonth": ["3"], "byMonthDay": [15], "until": "2030-03-15T23:59:59"})).summary(), "Yearly in March on day 15 · until 15 Mar 2030");
        assert!(Rule::parse(&json!({"frequency": "daily"})).is_simple());
        assert!(!Rule::parse(&json!({"frequency": "daily", "count": 3})).is_simple());
    }

    #[test]
    fn rule_json_round_trip_and_sameness() {
        let r = Rule::parse(&json!({"frequency": "weekly", "byDay": [{"day": "mo"}, {"day": "fr"}], "until": "2027-01-01T23:59:59"}));
        assert_eq!(Rule::parse(&r.to_json()), r);
        assert!(same_rules(&json!([{"frequency": "weekly", "interval": 1, "byDay": [{"day": "fr"}, {"day": "mo"}]}]),
            &json!([{"@type": "RecurrenceRule", "frequency": "weekly", "byDay": [{"day": "mo"}, {"day": "fr"}], "firstDayOfWeek": "mo"}])));
        assert!(!same_rules(&json!([{"frequency": "weekly"}]), &json!([{"frequency": "daily"}])));
    }

    #[test]
    fn count_left_after_split() {
        let r = Rule::parse(&json!({"frequency": "daily", "count": 10}));
        assert_eq!(occurrences_before(dt("2026-11-01T09:00:00"), &r, dt("2026-11-04T09:00:00")), 3);
    }

    #[test]
    fn zones_convert_and_search() {
        let wall = dt("2026-07-01T12:00:00");
        // UTC noon is 12:00 UTC whatever the local zone; round trip local -> zone -> local
        let utc = zone_to_utc_ms(wall, Some("UTC"));
        assert_eq!(utc, wall.and_utc().timestamp_millis());
        let local = zone_to_local(wall, Some("America/New_York"));
        assert_eq!(local_to_zone(local, Some("America/New_York")), wall);
        assert_eq!(zone_to_local(wall, None), wall);
        assert!(search_zones("new york", 5).contains(&"America/New_York".to_string()));
        assert_eq!(search_zones("berlin", 5)[0], "Europe/Berlin");
    }

    #[test]
    fn start_ending_in_z_without_time_zone_is_treated_as_utc() {
        let utc_ev = json!({"start": "2026-12-26T00:00:00Z", "duration": "PT1H"});
        let occ = occurrence_at(&utc_ev, None).unwrap();
        let expected_start = dt("2026-12-26T00:00:00").and_utc().timestamp_millis();
        let expected_end = dt("2026-12-26T01:00:00").and_utc().timestamp_millis();
        assert_eq!(occ.utc_span, Some((expected_start, expected_end)));
        // Floating (no Z, no zone) and all-day events stay floating.
        let floating = json!({"start": "2026-12-26T00:00:00", "duration": "PT1H"});
        assert_eq!(occurrence_at(&floating, None).unwrap().utc_span, None);
        let all_day = json!({"start": "2026-12-26T00:00:00Z", "duration": "P1D", "showWithoutTime": true});
        assert_eq!(occurrence_at(&all_day, None).unwrap().utc_span, None);
    }
}
