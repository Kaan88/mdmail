//! The event editor's fields beyond the basics, for the assistant: the repeat rule (its presets
//! and its Custom repeat dialog), guests and invitations, time zone, meeting link, show as,
//! visibility and colour; one occurrence of a series; and answering an invitation as the
//! reader's and calendar's RSVP does.
use super::super::mail::{str_arg, Target};
use super::super::{bool_, obj, records, str_, Ctx, Outcome, Risk, Tool};
use super::{calendars, choice, given, lookup, recurring, wall};
use crate::cal_editor::{self as ce, Person};
use crate::{calendar as cal, recurrence as recur};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Weekday};
use serde_json::{json, Map, Value};

/// Fields only events take, beyond the basic ones: given for a task, they are refused.
pub(super) const EVENT_EXTRAS: [&str; 13] = ["timeZone", "meetingLink", "showAs", "privacy", "color", "repeatOn", "repeatMonthlyBy",
    "repeatUntil", "repeatCount", "guests", "addGuests", "removeGuests", "notifyGuests"];
/// The occurrence arguments: also events only.
pub(super) const SCOPE_ARGS: [&str; 2] = ["occurrence", "scope"];
const REPEAT_OPTIONS: [&str; 4] = ["repeatOn", "repeatMonthlyBy", "repeatUntil", "repeatCount"];
const FREQUENCIES: [&str; 4] = ["daily", "weekly", "monthly", "yearly"];
const DAY_NAMES: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
const MAX_NOTE: usize = 1000;
const MAX_GUEST_NAME: usize = 100;
/// The longest title and place the assistant writes: the card shows them whole.
pub(super) const MAX_TITLE: usize = 200;

/// A title or place the model gives: not over [`MAX_TITLE`] characters, so the card shows all of it.
pub(super) fn capped<'a>(key: &str, s: &'a str) -> Result<&'a str, String> {
    if s.chars().count() > MAX_TITLE { return Err(format!("Keep {key} under {MAX_TITLE} characters.")); }
    Ok(s)
}

/// Text for a card's details box: whole, line by line, with hidden characters shown.
pub(super) fn details_text(s: &str) -> String { s.lines().map(shown).collect::<Vec<_>>().join("\n") }
/// The event editor's colours (its Colour menu), by name.
fn event_colors() -> &'static [(&'static str, &'static str)] { &crate::ui::calendar_page::EVENT_COLORS }

pub(super) const FOLLOWING_EDIT: &str = "Changing this and following occurrences is not something the assistant can do: change one occurrence (scope \"this\") or the whole series (scope \"all\"), or ask the user to use the event editor.";
pub(super) const ONE_OCCURRENCE: &str = "That can't change for one occurrence only: one occurrence takes a new title, times, place, meeting link, description, reminders, colour, show as and guests. Use scope \"all\" for the whole series.";

// ---------------- parameters ----------------

pub(super) fn repeat_params() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("repeatOn".into(), json!({"type": "array", "items": {"type": "string"},
        "description": "Events only, with repeat weekly: the weekdays, such as [\"monday\", \"wednesday\"] (default: the start's weekday)."}));
    m.insert("repeatMonthlyBy".into(), json!({"type": "string", "enum": ["day", "weekday"],
        "description": "Events only, with repeat monthly: on the start's day of the month (day, the default) or on its weekday, such as the second Tuesday (weekday)."}));
    m.insert("repeatUntil".into(), str_("Events only, with repeat: the last date it can repeat on (YYYY-MM-DD)."));
    m.insert("repeatCount".into(), json!({"type": "integer", "description": "Events only, with repeat: how many times it happens in all (1 to 9999)."}));
    m
}

pub(super) fn field_params() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("timeZone".into(), str_("Events only: an IANA time zone such as Europe/Paris. The times given are read in it. Not for all-day events."));
    m.insert("meetingLink".into(), str_("Events only: the video or online meeting link (http or https); \"\" removes it."));
    m.insert("showAs".into(), json!({"type": "string", "enum": ["busy", "free"], "description": "Events only: free/busy."}));
    m.insert("privacy".into(), json!({"type": "string", "enum": ce::PRIVACY, "description": "Events only: who with access to the calendar sees it (public: the details; private: only when; secret: hidden)."}));
    m.insert("color".into(), json!({"type": "string", "enum": color_choices(), "description": "Events only: the event's own colour; \"calendar\" for its calendar's colour."}));
    m
}

fn color_choices() -> Vec<String> {
    std::iter::once("calendar".to_string()).chain(event_colors().iter().map(|(n, _)| n.to_lowercase())).collect()
}

pub(super) fn guest_list(description: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": description})
}

pub(super) fn notify_param() -> Value {
    bool_("Events you organise: email the guests the invitation or change (default true, as the event editor's \"Send invitations to participants\"). The user is always asked first.")
}

// ---------------- text on the card ----------------

/// `s` with characters that draw nothing (zero-width, bidi controls) or control characters shown
/// as U+XXXX, so the card shows what is really there.
pub(super) fn shown(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || crate::code_preview::invisible(c) { format!("U+{:04X}", c as u32) } else { c.to_string() }).collect()
}

fn hidden(s: &str) -> bool { s.chars().any(|c| c.is_control() || crate::code_preview::invisible(c)) }

/// A guest as the card shows them: "Name <address>" or the address, never the name alone.
pub(super) fn who(p: &Person) -> String {
    let name = shown(p.name.trim());
    if name.is_empty() { shown(p.email.trim()) } else { format!("{name} <{}>", shown(p.email.trim())) }
}

pub(super) fn people_text(list: &[Person]) -> String {
    if list.is_empty() { "nobody".into() } else { list.iter().map(who).collect::<Vec<_>>().join(", ") }
}

// ---------------- the user's addresses ----------------

/// The user's own addresses on this login: the login, then its sending identities (the event
/// editor's `me`, which reads the same; the identities are read here as the worker has no cache).
pub(super) fn my_addresses(t: &Target, ctx: &Ctx) -> Vec<String> {
    let mut me: Vec<String> = ce::me(&t.client).into_iter().filter(|m| m.contains('@')).collect();
    if t.client.has("urn:ietf:params:jmap:submission") {
        if let Ok(list) = t.get(ctx, "Identity/get", json!({"ids": null, "properties": ["email"]})) {
            for email in list.iter().filter_map(|i| i["email"].as_str()).map(str::trim).filter(|e| e.contains('@')) {
                if !me.iter().any(|m| m.eq_ignore_ascii_case(email)) { me.push(email.to_owned()); }
            }
        }
    }
    me
}

fn is_me(email: &str, me: &[String]) -> bool { me.iter().any(|m| m.eq_ignore_ascii_case(email.trim())) }

// ---------------- guests ----------------

/// The people `key` lists ("ann@example.com" or "Ann <ann@example.com>"), each address once.
/// Addresses and names with control, bidi or zero-width characters are refused, as is a name
/// that holds an address (a name that looks like someone else's address).
pub(super) fn requested_people(a: &Value, key: &str) -> Result<Option<Vec<Person>>, String> {
    let Some(v) = given(a, key) else { return Ok(None) };
    let bad = || format!("Give {key} as a list of email addresses, such as [\"ann@example.com\"] or [\"Ann Lee <ann@example.com>\"].");
    let mut out: Vec<Person> = vec![];
    for item in v.as_array().ok_or_else(bad)? {
        let s = item.as_str().ok_or_else(bad)?;
        if hidden(s) { return Err(format!("{key}: “{}” has hidden or control characters. Give plain addresses.", shown(s))); }
        let p = ce::parse_person(s).ok_or_else(|| format!("{key}: “{}” is not an email address.", shown(s)))?;
        if p.name.contains(['@', '<', '>']) { return Err(format!("{key}: “{}” has an address in its name. Give the name without one.", shown(s))); }
        if p.name.chars().count() > MAX_GUEST_NAME { return Err(format!("{key}: keep each name under {MAX_GUEST_NAME} characters.")); }
        if !out.iter().any(|o| o.email.eq_ignore_ascii_case(&p.email)) { out.push(p); }
    }
    if out.len() > ce::MAX_PARTICIPANTS { return Err(format!("An event can have at most {} guests.", ce::MAX_PARTICIPANTS)); }
    Ok(Some(out))
}

fn notify_arg(a: &Value) -> Result<Option<bool>, String> {
    given(a, "notifyGuests").map(|v| v.as_bool().ok_or("Give notifyGuests as true or false.".to_string())).transpose()
}

/// A new event's guests: the participants it is written with (the user organises it), whether
/// the invitations go out, and what the card says. None without guests.
pub(super) fn new_guests(a: &Value, me: impl FnOnce() -> Vec<String>) -> Result<Option<(Map<String, Value>, bool, String)>, String> {
    let guests = requested_people(a, "guests")?.unwrap_or_default();
    let notify = notify_arg(a)?;
    if guests.is_empty() {
        if notify.is_some() { return Err("notifyGuests only applies with guests.".into()); }
        return Ok(None);
    }
    let me = me();
    if me.is_empty() { return Err("mdmail can't tell which address is yours on this account, so it can't invite guests.".into()); }
    if let Some(p) = guests.iter().find(|p| is_me(&p.email, &me)) { return Err(format!("{} is your own address: you organise this event. Leave it out.", shown(&p.email))); }
    let fields = ce::participant_fields(None, &guests, &me, false);
    let send = notify.unwrap_or(true);
    let text = if send {
        format!("emails an invitation to {} (organiser {})", people_text(&guests), shown(&me[0]))
    } else {
        format!("with the guests {} (no invitations are sent)", people_text(&guests))
    };
    Ok(Some((fields, send, text)))
}

/// What a change does about the guests, as the card says it.
pub(super) struct Guests {
    /// The server emails the guests (an invitation, update or cancellation).
    pub send: bool,
    /// Asked even in Automatic mode: something goes out to other people, or the guests change.
    pub ask: bool,
    /// What the card says about the guests, after the field changes.
    pub card: Vec<String>,
}

const RESCHEDULE: [&str; 6] = ["start", "duration", "timeZone", "showWithoutTime", "recurrenceRules", "recurrenceRule"];

fn same(a: &Person, b: &Person) -> bool { a.email.trim().eq_ignore_ascii_case(b.email.trim()) }

/// The guest changes `a` asks for (`addGuests`, `removeGuests`) onto `patch` against `base` (the
/// occurrence or event as the editor opens it), as the event editor saves: only the organiser
/// invites; a meeting they move asks its guests to answer again. What the card says comes from
/// what is written, with [`written_guests`].
pub(super) fn edit_guests(a: &Value, base: &Value, me: &[String], patch: &mut Map<String, Value>) -> Result<(), String> {
    let add = requested_people(a, "addGuests")?.unwrap_or_default();
    let remove = requested_people(a, "removeGuests")?.unwrap_or_default();
    let before = ce::attendees_of(base);
    let organizer = ce::event_organizer(base);
    let organizes = ce::user_organizes(base, me);
    if (!add.is_empty() || !remove.is_empty()) && !organizes {
        let by = organizer.as_ref().map_or_else(String::new, |o| format!(" ({} organises it)", shown(&o.email)));
        return Err(format!("Only the organiser can change the guests of this meeting{by}."));
    }
    let mut after = before.clone();
    for r in &remove {
        let i = after.iter().position(|p| same(p, r)).ok_or_else(|| format!("{} is not a guest of this event.", shown(&r.email)))?;
        after.remove(i);
    }
    for p in &add {
        if after.iter().any(|x| same(x, p)) { return Err(format!("{} is a guest already.", shown(&p.email))); }
        if is_me(&p.email, me) || organizer.as_ref().is_some_and(|o| same(o, p)) {
            return Err(format!("{} organises this event. Leave it out.", shown(&p.email)));
        }
        after.push(p.clone());
    }
    if after.len() > ce::MAX_PARTICIPANTS { return Err(format!("An event can have at most {} guests.", ce::MAX_PARTICIPANTS)); }
    let reschedule = RESCHEDULE.iter().any(|k| patch.contains_key(*k));
    if organizes && (reschedule && !after.is_empty() || before != after) {
        if me.is_empty() { return Err("mdmail can't tell which address is yours on this account, so it can't change the guests.".into()); }
        for (k, v) in ce::participant_fields(Some(base), &after, me, reschedule) {
            if base[&k] != v { patch.insert(k, v); }
        }
    }
    Ok(())
}

/// What the card says about the guests of a change that turns `before` into `after` (what the
/// server holds now and will hold, for the part written: the series, or one occurrence), and
/// whether the server emails them: as the event editor, whenever the user organises it and
/// guests remain, unless `notifyGuests` is false. Removed guests are named too.
pub(super) fn written_guests(a: &Value, before: &Value, after: &Value, series: bool, me: &[String]) -> Result<Guests, String> {
    let notify = notify_arg(a)?;
    // a series write reaches its occurrences' own guests too
    let guests = |e: &Value| if series { reached(e, &override_keys(e, None)) } else { ce::attendees_of(e) };
    let (old, new) = (guests(before), guests(after));
    // what was asked must be what is written: a guest of an occurrence of its own stays one when
    // the series changes
    for p in requested_people(a, "removeGuests")?.unwrap_or_default() {
        if new.iter().any(|n| same(n, &p)) {
            return Err(format!("{} stays a guest of an occurrence of its own: take them off that occurrence (scope \"this\").", shown(&p.email)));
        }
    }
    for p in requested_people(a, "addGuests")?.unwrap_or_default() {
        if !new.iter().any(|n| same(n, &p)) { return Err(format!("{} can't be invited this way: change the whole event or that occurrence.", shown(&p.email))); }
    }
    let organizes = ce::user_organizes(before, me);
    let meeting = organizes && (!old.is_empty() || !new.is_empty());
    if notify.is_some() && !meeting { return Err("notifyGuests only applies to a meeting you organise that has guests.".into()); }
    let added: Vec<Person> = new.iter().filter(|p| !old.iter().any(|o| same(o, p))).cloned().collect();
    let removed: Vec<Person> = old.iter().filter(|p| !new.iter().any(|n| same(n, p))).cloned().collect();
    let send = organizes && !new.is_empty() && notify.unwrap_or(true);
    let mut card = vec![];
    if !added.is_empty() { card.push(format!("invite {}", people_text(&added))); }
    if !removed.is_empty() { card.push(format!("remove the guests {}", people_text(&removed))); }
    if send {
        let gone = if removed.is_empty() { String::new() } else { format!(", and tells {} they are no longer invited", people_text(&removed)) };
        card.push(format!("emails the change to the guests: {}{gone}", people_text(&new)));
    } else if meeting && new.is_empty() {
        card.push(format!("no guests are left, so nobody is told (not {})", people_text(&removed)));
    } else if meeting {
        card.push(format!("the guests are NOT told: {}", people_text(&new)));
    } else if !old.is_empty() {
        let by = ce::event_organizer(before).map_or_else(|| "someone else".to_string(), |o| shown(&o.email));
        card.push(format!("you are a guest ({by} organises it): only your calendar changes and nobody is told"));
    }
    let participants_change = before["participants"] != after["participants"];
    Ok(Guests { send, ask: send || !added.is_empty() || !removed.is_empty() || (meeting && participants_change), card })
}

/// Every guest a deletion's cancellation reaches: the event's own and those of its occurrences
/// that go (an override can have guests of its own), each address once.
fn reached(e: &Value, rids: &[String]) -> Vec<Person> {
    let mut out = ce::attendees_of(e);
    for rid in rids {
        for p in ce::attendees_of(&ce::occurrence_event(e, rid)) {
            if !out.iter().any(|o| same(o, &p)) { out.push(p); }
        }
    }
    out
}

/// The occurrences of series `e` with changes of their own (not removed ones), from `from` on.
fn override_keys(e: &Value, from: Option<&str>) -> Vec<String> {
    let after = from.and_then(recur::parse_local);
    e["recurrenceOverrides"].as_object().into_iter().flatten()
        .filter(|(k, v)| v["excluded"] != true && after.is_none_or(|f| recur::parse_local(k).is_some_and(|t| t >= f)))
        .map(|(k, _)| k.clone()).collect()
}

/// What deleting event `e` tells its guests, as the calendar's delete does (a cancellation when
/// the user organises it and it has guests). `only`: one occurrence goes (its own guests);
/// `from`: the occurrences from this recurrence id on go; neither: all of it.
pub(super) fn delete_guests(e: &Value, only: Option<&Value>, from: Option<&str>, me: &[String]) -> (bool, Option<String>) {
    let view = only.unwrap_or(e);
    let guests = match only {
        Some(v) => ce::attendees_of(v),
        None => {
            reached(e, &override_keys(e, from))
        }
    };
    if ce::user_organizes(view, me) && !guests.is_empty() {
        return (true, Some(format!("the guests are emailed that it is cancelled: {}", people_text(&guests))));
    }
    if cal::participation_in(view, me).is_some() {
        let by = ce::event_organizer(view).map_or_else(|| "the organiser".to_string(), |o| shown(&o.email));
        return (false, Some(format!("you are a guest: {by} is not told (to decline, answer the invitation instead)")));
    }
    (false, None)
}

// ---------------- repeat ----------------

fn weekday(s: &str) -> Option<Weekday> {
    let s = s.trim().to_lowercase();
    if s.len() < 2 { return None; }
    let i = DAY_NAMES.iter().position(|d| d.starts_with(&s))?;
    Some([Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun][i])
}

/// Which of its weekday in the month a date is: 1 to 4, or -1 for the last (the Custom repeat
/// dialog's "The second Tuesday").
fn nth_of(d: NaiveDate) -> i64 {
    let next_month = if d.month() == 12 { NaiveDate::from_ymd_opt(d.year() + 1, 1, 1) } else { NaiveDate::from_ymd_opt(d.year(), d.month() + 1, 1) };
    let days = next_month.and_then(|n| n.pred_opt()).map_or(28, |l| l.day());
    let n = (d.day() as i64 - 1) / 7 + 1;
    if n >= 5 || d.day() + 7 > days { -1 } else { n }
}

/// The repeat rule `a` asks for on an event that starts at `start` (its own clock): the event
/// editor's presets (Daily, Weekly, Monthly, Yearly) when only `repeat` is given, else what its
/// Custom repeat dialog writes. None: not asked; Some(None): never.
pub(super) fn event_rule(a: &Value, start: NaiveDateTime) -> Result<Option<Option<recur::Rule>>, String> {
    let freq = given(a, "repeat").map(|v| v.as_str().map(|s| s.trim().to_lowercase()).ok_or("Give repeat as text.")).transpose()?;
    let interval = given(a, "repeatInterval")
        .map(|v| v.as_i64().filter(|n| (1..=999).contains(n)).ok_or("Give repeatInterval as a whole number from 1 to 999."))
        .transpose()?;
    let options: Vec<&str> = REPEAT_OPTIONS.iter().copied().filter(|k| given(a, k).is_some()).collect();
    let mut extra = options.clone();
    if interval.is_some() { extra.insert(0, "repeatInterval"); }
    let Some(freq) = freq else {
        if extra.is_empty() { return Ok(None); }
        return Err(format!("Give repeat (daily, weekly, monthly or yearly) with {}.", extra.join(", ")));
    };
    if freq == "never" {
        if !extra.is_empty() { return Err(format!("repeat never takes no {}. Leave it out.", extra.join(", "))); }
        return Ok(Some(None));
    }
    if !FREQUENCIES.contains(&freq.as_str()) { return Err("Give repeat as one of: never, daily, weekly, monthly, yearly.".into()); }
    if extra.is_empty() { return Ok(Some(Some(recur::Rule::simple(&freq)))); }
    let mut r = recur::Rule::simple(&freq);
    r.interval = interval.unwrap_or(1);
    match given(a, "repeatOn") {
        Some(_) if freq != "weekly" => return Err("repeatOn only applies to weekly repeats.".into()),
        Some(v) => {
            let bad = || "Give repeatOn as a list of weekdays, such as [\"monday\", \"thursday\"].".to_string();
            let mut days = [false; 7];
            for d in v.as_array().ok_or_else(bad)? {
                let day = d.as_str().and_then(weekday).ok_or_else(bad)?;
                days[day.num_days_from_monday() as usize] = true;
            }
            if !days.contains(&true) { return Err(bad()); }
            // Monday first, as the dialog writes them
            for (i, on) in days.iter().enumerate() {
                if *on { r.by_day.push((weekday(DAY_NAMES[i]).unwrap(), None)); }
            }
        }
        None if freq == "weekly" => r.by_day.push((start.weekday(), None)),
        None => {}
    }
    match (freq.as_str(), given(a, "repeatMonthlyBy").map(|v| v.as_str().unwrap_or("").trim().to_lowercase())) {
        ("monthly", None) => r.by_month_day.push(start.day() as i64),
        ("monthly", Some(by)) if by == "day" => r.by_month_day.push(start.day() as i64),
        ("monthly", Some(by)) if by == "weekday" => r.by_day.push((start.weekday(), Some(nth_of(start.date())))),
        ("monthly", Some(_)) => return Err("Give repeatMonthlyBy as day or weekday.".into()),
        (_, Some(_)) => return Err("repeatMonthlyBy only applies to monthly repeats.".into()),
        _ => {}
    }
    if given(a, "repeatUntil").is_some() && given(a, "repeatCount").is_some() { return Err("Give repeatUntil or repeatCount, not both.".into()); }
    if let Some(v) = given(a, "repeatUntil") {
        let day = v.as_str().and_then(|s| wall(s.trim())).map(|t| t.date()).ok_or("Give repeatUntil as a date (YYYY-MM-DD).")?;
        if day < start.date() { return Err("repeatUntil is before the event starts.".into()); }
        r.until = Some(day.and_time(start.time()));
    }
    if let Some(v) = given(a, "repeatCount") {
        r.count = Some(v.as_i64().filter(|n| (1..=9999).contains(n)).ok_or("Give repeatCount as a whole number from 1 to 9999.")?);
    }
    Ok(Some(Some(r)))
}

/// The key an event keeps its rules under (the event editor's: the singular one only when that
/// is what it has).
pub(super) fn rule_key(e: &Value) -> &'static str {
    if e.get("recurrenceRule").is_some_and(|r| !r.is_null()) && e["recurrenceRules"].as_array().is_none_or(Vec::is_empty) { "recurrenceRule" } else { "recurrenceRules" }
}

/// The rule change onto `patch` for event `e` (None: a new one), and the card's words.
pub(super) fn rule_patch(rule: Option<recur::Rule>, e: Option<&Value>, patch: &mut Map<String, Value>) -> String {
    let key = e.map_or("recurrenceRules", rule_key);
    match rule {
        Some(r) => {
            let text = r.summary();
            patch.insert(key.into(), if key == "recurrenceRule" { r.to_json() } else { json!([r.to_json()]) });
            text
        }
        None => {
            if let Some(e) = e.filter(|e| !recur::rules(e).is_empty()) {
                patch.insert(key.into(), Value::Null);
                if e["recurrenceOverrides"].is_object() { patch.insert("recurrenceOverrides".into(), Value::Null); }
                if e["excludedRecurrenceRules"].is_array() { patch.insert("excludedRecurrenceRules".into(), Value::Null); }
            }
            "never".into()
        }
    }
}

// ---------------- the editor's other fields ----------------

/// The time zone `a` asks for. All-day events have none, as in the editor.
pub(super) fn requested_zone(a: &Value, all_day: bool) -> Result<Option<crate::zone::Tz>, String> {
    let Some(v) = given(a, "timeZone") else { return Ok(None) };
    let zone = v.as_str().and_then(|s| recur::tz_of(s.trim())).ok_or("Give timeZone as an IANA time zone such as Europe/Paris.")?;
    if all_day { return Err("An all-day event has no time zone: leave timeZone out.".into()); }
    Ok(Some(zone))
}

/// The Meeting link, Show as, Visibility and Colour `a` asks for, onto `patch` for event `e`
/// (None: a new one), as the editor writes them; each as the card says it ("show as → free").
pub(super) fn editor_fields(a: &Value, e: Option<&Value>, patch: &mut Map<String, Value>) -> Result<Vec<(&'static str, String)>, String> {
    let mut card = vec![];
    if let Some(v) = given(a, "meetingLink") {
        let s = v.as_str().ok_or("Give meetingLink as text.")?.trim();
        if s.is_empty() {
            if e.is_some_and(|e| e["virtualLocations"].as_object().is_some_and(|o| !o.is_empty())) { patch.insert("virtualLocations".into(), Value::Null); }
            card.push(("meeting link", "none".into()));
        } else {
            if hidden(s) { return Err(format!("meetingLink “{}” has hidden or control characters.", shown(s))); }
            let url = ce::attachment_url(s).ok_or("Give meetingLink as an http:// or https:// link.")?;
            patch.insert("virtualLocations".into(), json!({"vl1": {"@type": "VirtualLocation", "uri": url.as_str()}}));
            card.push(("meeting link", url.to_string()));
        }
    }
    if let Some(show) = choice(a, "showAs", &["busy", "free"])? {
        patch.insert("freeBusyStatus".into(), json!(show.to_lowercase()));
        card.push(("show as", show.to_lowercase()));
    }
    if let Some(p) = choice(a, "privacy", &ce::PRIVACY)? {
        patch.insert("privacy".into(), json!(p.to_lowercase()));
        card.push(("privacy", p.to_lowercase()));
    }
    let names = color_choices();
    if let Some(c) = choice(a, "color", &names.iter().map(String::as_str).collect::<Vec<_>>())? {
        match event_colors().iter().find(|(n, _)| n.eq_ignore_ascii_case(c)) {
            Some((name, hex)) => { patch.insert("color".into(), json!(hex)); card.push(("colour", (*name).into())); }
            None => {
                if e.is_some_and(|e| e["color"].is_string()) { patch.insert("color".into(), Value::Null); }
                card.push(("colour", "the calendar's".into()));
            }
        }
    }
    Ok(card)
}

/// An event's colour as the editor names it, else as its hex.
pub(super) fn color_name(hex: &str) -> String {
    event_colors().iter().find(|(_, h)| h.eq_ignore_ascii_case(hex)).map_or_else(|| hex.to_owned(), |(n, _)| n.to_lowercase())
}

// ---------------- one occurrence ----------------

/// The occurrence `a` names (its recurrence id from list_events) when it is one of series `e`:
/// a start a rule gives or an override adds, not one removed from it.
pub(super) fn requested_occurrence(a: &Value, e: &Value) -> Result<Option<String>, String> {
    let Some(v) = given(a, "occurrence") else { return Ok(None) };
    let s = v.as_str().ok_or("Give occurrence as text.")?.trim();
    if !recurring(e) { return Err("This event doesn't repeat: leave occurrence out.".into()); }
    let at = wall(s).ok_or("Give occurrence as the occurrence value list_events gave for it.")?;
    let rid = recur::fmt_local(at);
    let start = e["start"].as_str().and_then(recur::parse_local);
    let excluded = |at| e["excludedRecurrenceRules"].as_array().into_iter().flatten()
        .any(|r| start.is_some_and(|s| recur::has_exclusion_start(s, &recur::Rule::parse(r), at)));
    let real = match recur::override_entry(e, &rid) {
        Some((_, p)) => p["excluded"] != true,
        None => start.is_some_and(|s| recur::rules(e).iter().any(|r| recur::has_rule_start(s, &recur::Rule::parse(r), at))) && !excluded(at),
    };
    if !real { return Err(format!("“{}” has no occurrence {s}. Use the occurrence value list_events gives.", str_arg(e, "title"))); }
    Ok(Some(recur::override_entry(e, &rid).map_or(rid, |(k, _)| k.clone())))
}

/// Occurrence `rid` of series `e` as the editor opens it: its own fields (its override's, length
/// included) at its own start.
pub(super) fn occurrence_view(e: &Value, rid: &str) -> (Value, NaiveDateTime) {
    let (start, _, _) = ce::occurrence_of(e, Some(rid));
    let mut view = ce::occurrence_event(e, rid);
    view["start"] = json!(recur::fmt_local(start));
    (view, start)
}

pub(super) fn occurrence_label(e: &Value, start: NaiveDateTime) -> String {
    start.format(if e["showWithoutTime"] == true { "%Y-%m-%d" } else { "%Y-%m-%d %H:%M" }).to_string()
}

/// The `scope` asked for on a repeating event: this, following or all.
pub(super) fn requested_scope(a: &Value) -> Result<Option<&'static str>, String> {
    let Some(v) = given(a, "scope") else { return Ok(None) };
    let s = v.as_str().map(|s| s.trim().to_lowercase()).unwrap_or_default();
    ["this", "following", "all"].into_iter().find(|c| *c == s).map(Some)
        .ok_or_else(|| "Give scope as this, following or all.".into())
}

// ---------------- answering an invitation ----------------

pub(super) fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "respond_to_invitation",
        description: "Answer a meeting invitation in the user's calendar (accept, decline or maybe), as the calendar's reply buttons do: the organiser is emailed the answer. For one occurrence of a repeating meeting give its occurrence from list_events; without it the answer is for the whole series. The user is always asked first.",
        parameters: obj(json!({"id": str_("The event id from list_events."), "occurrence": str_("Only this occurrence of a repeating meeting (the occurrence value from list_events)."),
            "response": {"type": "string", "enum": ["accept", "decline", "maybe"]},
            "note": str_("An optional note to the organiser.")}), &["id", "response"]),
        risk: Risk::Change, describe: Some(describe_answer), details: Some(|a| a["note"].as_str().filter(|n| !n.trim().is_empty()).map(|n| format!("Note to the organiser:\n{}", shown(n.trim())))),
        confirm_label: Some(|a| Some(match a["_response"].as_str().unwrap_or("") { "accepted" => "Accept", "declined" => "Decline", _ => "Answer maybe" }.into())),
        run: Some(answer), timeout_ms: Some(15_000),
    }]
}

fn describe_answer(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, e, c, state) = lookup(ctx, str_arg(a, "id"), "")?;
    if cal::is_task(&e) { return Err("That is a task, not a meeting invitation.".into()); }
    let (status, word) = match str_arg(a, "response").trim().to_lowercase().as_str() {
        "accept" => ("accepted", "Accept"), "decline" => ("declined", "Decline"), "maybe" => ("tentative", "Maybe"),
        _ => return Err("Give response as accept, decline or maybe.".into()),
    };
    let note = match given(a, "note") {
        Some(v) => {
            let n = v.as_str().ok_or("Give note as text.")?.trim();
            if n.chars().count() > MAX_NOTE { return Err(format!("Keep the note under {MAX_NOTE} characters.")); }
            Some(n.to_owned())
        }
        None => None,
    };
    let rid = requested_occurrence(a, &e)?;
    let me = my_addresses(&t, ctx);
    let target = rid.as_deref().map_or_else(|| e.clone(), |r| occurrence_view(&e, r).0);
    // as the calendar's reply: not in a read-only account, a calendar the user is not
    // subscribed to, or a web calendar subscription (a refresh would undo it, nobody is told)
    if records::is_read_only(&t) || c["isSubscribed"] == false {
        return Err(format!("{} doesn't let you answer invitations from here.", shown(str_arg(&c, "name"))));
    }
    let cals = calendars(&t, ctx)?;
    let subs = crate::cal_extra::subscription_calendars(&crate::cal_extra::subscriptions(&t.client));
    let (pid, before, old_note) = cal::rsvp_in(&target, &cals, &subs, &me)
        .ok_or("You are not a guest of this meeting, or its calendar doesn't let you answer (an event you organise has nothing to answer).")?;
    if before == status && note.as_deref().is_none_or(|n| n == old_note.trim()) { return Err("That is the user's answer already.".into()); }
    let scope = if rid.is_some() { 0 } else { 2 };
    let patch = cal::rsvp_patch_for(&e, rid.as_deref(), scope, &pid, status, note.as_deref());
    let when = match &rid {
        Some(r) => format!(" for the occurrence of {} only", occurrence_label(&e, ce::occurrence_of(&e, Some(r)).0)),
        None if recurring(&e) => " for the whole series".into(),
        None => format!(" on {}", occurrence_label(&e, ce::occurrence_of(&e, None).0)),
    };
    let with_note = if note.as_deref().is_some_and(|n| !n.is_empty()) { " with the note below" } else { "" };
    // the reply goes where the invitation says replies go, which may not be the organiser's address
    let organizer = ce::event_organizer(&target);
    let to = match (reply_address(&target), &organizer) {
        (Some(addr), Some(o)) if !addr.eq_ignore_ascii_case(o.email.trim()) =>
            format!("The answer is emailed to {}, NOT to the organiser's shown address {}", shown(&addr), who(o)),
        (Some(addr), None) => format!("The answer is emailed to {}", shown(&addr)),
        (_, Some(o)) => format!("The organiser {} is emailed the answer", who(o)),
        (None, None) => "The organiser is emailed the answer".into(),
    };
    let desc = format!("Answer “{word}” to “{}” in {}{when}. {to}{with_note}.",
        shown(str_arg(&e, "title")), shown(str_arg(&c, "name")));
    let mut set = json!({"update": {str_arg(&e, "id"): patch}});
    if !state.is_null() { set["ifInState"] = state; }
    a["_target"] = records::pin(&t);
    a["_calendar"] = c;
    a["_item"] = e;
    a["_set"] = set;
    a["_send"] = json!(true);
    a["_alwaysAsk"] = json!(true);
    a["_response"] = json!(status);
    Ok(desc)
}

/// Where a reply to invitation `e` goes: its replyTo's iMIP address, else the organiser
/// participant's sendTo (the server sends the REPLY there, not to the shown address).
fn reply_address(e: &Value) -> Option<String> {
    let bare = |s: &str| s.trim().trim_start_matches("mailto:").trim_start_matches("MAILTO:").to_string();
    e["replyTo"]["imip"].as_str().map(bare).filter(|s| !s.is_empty()).or_else(|| {
        e["participants"].as_object()?.values().find(|p| p["roles"]["owner"] == true)
            .and_then(|p| p["sendTo"]["imip"].as_str()).map(bare).filter(|s| !s.is_empty())
    })
}

fn answer(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (_, r) = super::set(a, ctx)?;
    let id = str_arg(&a["_item"], "id").to_owned();
    super::super::mail::check_set(&r, std::slice::from_ref(&id), false)?;
    let said = match a["_response"].as_str().unwrap_or("") { "accepted" => "Accepted", "declined" => "Declined", _ => "Answered maybe to" };
    Ok(Outcome::ok(format!("{said} “{}”; the answer is emailed.", str_arg(&a["_item"], "title"))))
}

/// The guests and the user's part in event `view`, for list_events.
pub(super) fn guest_fields(row: &mut Value, view: &Value, me: &[String]) {
    let Some(ps) = view["participants"].as_object().filter(|p| !p.is_empty()) else { return };
    let organizer = ce::event_organizer(view);
    if let Some(o) = &organizer { row["organizer"] = json!(who(o)); }
    let guests: Vec<Value> = ps.values().filter(|p| p["roles"]["owner"] != true).filter_map(|p| {
        let email = cal::participant_email(p);
        if email.is_empty() || organizer.as_ref().is_some_and(|o| o.email.eq_ignore_ascii_case(&email)) { return None; }
        let name = p["name"].as_str().unwrap_or("");
        let person = Person { name: name.chars().take(100).collect(), email };
        Some(json!({"guest": who(&person), "response": ce::status_label(p["participationStatus"].as_str()).0}))
    }).collect();
    if !guests.is_empty() { row["guests"] = json!(guests); }
    if ce::user_organizes(view, me) { row["youOrganize"] = json!(true); }
    else if let Some((_, status)) = cal::participation_in(view, me) { row["yourResponse"] = json!(ce::status_label(Some(&status)).0); }
}
