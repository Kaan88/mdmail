//! The event editor (Bulwark components/calendar/event-modal.tsx and its parts): title, start
//! and end with an end date, all day, time zone, repeat with the custom recurrence editor
//! (recurrence-editor.tsx), calendar, show as (free/busy), visibility, location, guests with
//! suggestions from contacts (participant-input.tsx), reminders (alert-list-editor.tsx),
//! description. Saving an occurrence of a series writes the part of it the user picked
//! (recurrence-scope-dialog.tsx, lib/recurrence-scope-edit.ts). Also the quick create popover
//! (quick-create-popover.tsx). This is the editor's logic: what a save writes, not the form.
use crate::calendar::{self, server_ref};
use crate::jmap::Client;
use crate::recurrence::{self, duration_secs, duration_string, fmt_local, parse_local, Rule};
use crate::reminders::{self, EdRow};
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, Timelike};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person { pub name: String, pub email: String }

/// The owner of a shared account (Bulwark lib/calendar-delegate.ts `AccountOwner`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountOwner {
    pub name: String,
    /// Lower-case addresses the owner's participant may carry.
    pub emails: Vec<String>,
    pub is_group: bool,
}

/// Who organizes a meeting for someone else: a shared calendar's owner, with the delegate's
/// address in `sent_by` (Bulwark `OrganizerOnBehalf`, #2158).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrganizerOnBehalf {
    pub name: String,
    pub email: String,
    /// The plain address (Stalwart 1.4 refuses a mailto: one; the server adds it in the .ics); None for a group account or when no delegate address is known.
    pub sent_by: Option<String>,
}

const EMAIL_OK: fn(&str) -> bool = |s: &str| {
    let s = s.trim();
    let Some((a, d)) = s.split_once('@') else { return false };
    !a.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !s.contains(char::is_whitespace) && s.matches('@').count() == 1
};

/// The owner from `Principal/get`, else from the session's account name (Bulwark `accountOwnerOf`).
/// Returns `None` when no real email address is known; never guesses one.
pub fn account_owner_of(principal: Option<&Value>, account_name: Option<&str>) -> Option<AccountOwner> {
    let mut emails = Vec::new();
    let mut push = |raw: Option<&str>| {
        let Some(s) = raw.map(str::trim).filter(|s| EMAIL_OK(s)) else { return };
        let lower = s.to_lowercase();
        if !emails.contains(&lower) { emails.push(lower); }
    };
    push(principal.and_then(|p| p["email"].as_str()));
    push(account_name);
    if emails.is_empty() { return None; }
    let name = principal.and_then(|p| p["description"].as_str().map(str::trim).filter(|s| !s.is_empty()))
        .or_else(|| principal.and_then(|p| p["name"].as_str().map(str::trim).filter(|s| !s.is_empty())))
        .or_else(|| account_name.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or(&emails[0]).to_string();
    Some(AccountOwner { name, emails, is_group: principal.is_some_and(|p| p["type"] == "group") })
}

/// The organizer to write on behalf of `owner` when `me` saves in their shared calendar.
/// None when the calendar belongs to one of `me`'s own addresses (unless it is a group).
pub fn organizer_on_behalf_of(owner: &AccountOwner, me: &[String]) -> Option<OrganizerOnBehalf> {
    if !owner.is_group && owner.emails.iter().any(|e| is_me(e, me)) { return None; }
    let email = owner.emails.first()?.clone();
    let sent_by = (!owner.is_group).then(|| me.first().map(|m| m.trim()).filter(|m| !m.is_empty()).map(String::from)).flatten();
    // Avoid duplicating a bare email address as the participant's display name.
    let name = if owner.name.eq_ignore_ascii_case(&email) { String::new() } else { owner.name.clone() };
    Some(OrganizerOnBehalf { name, email, sent_by })
}

/// The owner of a shared calendar record when the user has write-all access and the owner's
/// email is known on the calendar (`_ownerEmail` or `_owner`).
pub fn calendar_owner(cal: &Value) -> Option<AccountOwner> {
    if cal["_shared"] != true { return None; }
    if cal["myRights"].is_object() && cal["myRights"]["mayWriteAll"] != true { return None; }
    let account_name = cal["_owner"].as_str();
    let owner_email = cal["_ownerEmail"].as_str();
    let is_group = cal["_ownerGroup"] == true;
    let principal = (owner_email.is_some() || is_group).then(|| json!({
        "email": owner_email, "name": account_name, "type": if is_group { "group" } else { "individual" }
    }));
    account_owner_of(principal.as_ref(), account_name)
}

/// Resolve the owner of another JMAP account (`acc`) from `Principal/get` (when supported) and
/// the session's account name. Never guesses an address when neither provides one.
pub fn fetch_account_owner(c: &Client, acc: &str) -> Option<AccountOwner> {
    let session = c.session_snapshot();
    let account_name = session["accounts"][acc]["name"].as_str();
    let principal = if c.has("urn:ietf:params:jmap:principals") {
        let p_acc = c.account_for("urn:ietf:params:jmap:principals");
        c.request_using(
            &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:principals"],
            json!([["Principal/get", {"accountId": p_acc, "ids": [acc], "properties": ["id", "type", "name", "description", "email"]}, "p"]]),
        ).ok().and_then(|r| {
            (r.first()?[0] == "Principal/get").then(|| r[0][1]["list"].as_array()?.iter().find(|p| p["id"] == acc).cloned()).flatten()
        })
    } else {
        None
    };
    account_owner_of(principal.as_ref(), account_name)
}

pub fn initials(name: &str, email: &str) -> String {
    let src = if name.trim().is_empty() { email.split('@').next().unwrap_or("") } else { name };
    let parts: Vec<&str> = src.split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-').filter(|p| !p.is_empty()).collect();
    let s: String = match parts.len() { 0 => "?".into(), 1 => parts[0].chars().take(2).collect(), _ => parts.iter().take(2).filter_map(|p| p.chars().next()).collect() };
    s.to_uppercase()
}

/// The user's addresses: the login first (the organizer of new invitations), then identities.
pub fn me(c: &Client) -> Vec<String> {
    let mut v = vec![];
    if c.username.contains('@') { v.push(c.username.clone()); }
    for a in crate::my_addrs_cached() { if !v.iter().any(|x: &String| x.eq_ignore_ascii_case(&a)) { v.push(a); } }
    if v.is_empty() { v.push(c.username.clone()); }
    v
}

fn is_me(email: &str, me: &[String]) -> bool { me.iter().any(|m| m.eq_ignore_ascii_case(email.trim())) }

// ---------------- participants (Bulwark lib/calendar-participants.ts) ----------------

/// The event's own organizer: the owner participant, else organizerCalendarAddress / replyTo.
pub fn event_organizer(e: &Value) -> Option<Person> {
    if let Some(ps) = e["participants"].as_object() {
        let org_addr = e["organizerCalendarAddress"].as_str().map(|a| a.trim_start_matches("mailto:").to_lowercase());
        for p in ps.values() {
            let email = calendar::participant_email(p);
            if email.is_empty() { continue; }
            if p["roles"]["owner"] == true || org_addr.as_deref() == Some(email.to_lowercase().as_str()) {
                return Some(Person { name: p["name"].as_str().unwrap_or("").to_string(), email });
            }
        }
    }
    let addr = e["organizerCalendarAddress"].as_str().or(e["replyTo"]["imip"].as_str())?;
    let email = addr.trim().trim_start_matches("mailto:").to_string();
    (!email.is_empty()).then_some(Person { name: String::new(), email })
}

/// Whether the user writes the event as its organizer (Bulwark userOrganizes).
pub fn user_organizes(e: &Value, me: &[String]) -> bool {
    match event_organizer(e) { None => true, Some(o) => is_me(&o.email, me) || e["isOrigin"] == true }
}

/// The attendees as the editor lists them: each address once, without the organizer.
pub fn attendees_of(e: &Value) -> Vec<Person> {
    let org = event_organizer(e).map(|o| o.email.to_lowercase());
    let mut seen: Vec<String> = org.iter().cloned().collect();
    let mut out = vec![];
    if let Some(ps) = e["participants"].as_object() {
        for p in ps.values() {
            let email = calendar::participant_email(p);
            let key = email.to_lowercase();
            if key.is_empty() || seen.contains(&key) || p["roles"]["owner"] == true { continue; }
            seen.push(key);
            out.push(Person { name: p["name"].as_str().unwrap_or("").to_string(), email });
        }
    }
    out
}

/// The participants a save writes (Bulwark buildParticipantMap): the organizer, then each
/// attendee once. Known addresses keep their participant id and answer, unless the user as the
/// organizer moved the event (`ask_again`): then attendees answer anew, but the user's own stays.
pub fn build_participant_map(organizer: &Person, attendees: &[Person], existing: Option<&Value>, ask_again: bool, me: &[String]) -> Map<String, Value> {
    build_participant_map_with_sent_by(organizer, None, attendees, existing, ask_again, me)
}

fn build_participant_map_with_sent_by(organizer: &Person, sent_by: Option<&str>, attendees: &[Person], existing: Option<&Value>, ask_again: bool, me: &[String]) -> Map<String, Value> {
    let mut known: HashMap<String, (String, Option<String>, Value)> = HashMap::new();
    if let Some(ps) = existing.and_then(|v| v.as_object()) {
        for (id, p) in ps {
            let key = calendar::participant_email(p).to_lowercase();
            if key.is_empty() { continue; }
            let st = p["participationStatus"].as_str().map(String::from);
            match known.get_mut(&key) {
                None => { known.insert(key, (id.clone(), st, p.clone())); }
                Some(seen) => if seen.1.as_deref().is_none_or(|s| s == "needs-action") && st.is_some() { seen.1 = st; },
            }
        }
    }
    let mut out = Map::new();
    let id_for = |key: &str, out: &Map<String, Value>| -> String {
        match known.get(key).map(|k| k.0.clone()) { Some(id) if !out.contains_key(&id) => id, _ => calendar::new_uid() }
    };
    let named = |p: &mut Value, n: &str| if !n.trim().is_empty() { p["name"] = json!(n.trim()); };
    let ok = organizer.email.trim().to_lowercase();
    let ostatus = known.get(&ok).and_then(|k| k.1.clone()).filter(|s| s != "needs-action").unwrap_or_else(|| "accepted".into());
    let oid = id_for(&ok, &out);
    let mut o = json!({"@type": "Participant", "email": organizer.email.trim(), "calendarAddress": format!("mailto:{}", organizer.email.trim()),
        "roles": {"owner": true}, "participationStatus": ostatus, "scheduleAgent": "server", "expectReply": false, "kind": "individual"});
    if let Some(sb) = sent_by.filter(|s| !s.is_empty()) { o["sentBy"] = json!(sb); }
    named(&mut o, &organizer.name);
    out.insert(oid, o);
    let mut seen = vec![ok];
    for a in attendees {
        let email = a.email.trim();
        let key = email.to_lowercase();
        if key.is_empty() || seen.contains(&key) { continue; }
        seen.push(key.clone());
        let status = if ask_again && !is_me(email, me) { None } else { known.get(&key).and_then(|k| k.1.clone()) }.unwrap_or_else(|| "needs-action".into());
        let id = id_for(&key, &out);
        let mut p = json!({"@type": "Participant", "email": email, "calendarAddress": format!("mailto:{email}"), "roles": {"attendee": true},
            "participationStatus": status, "scheduleAgent": "server", "expectReply": true, "kind": "individual"});
        named(&mut p, &a.name);
        // what the attendee already had stays: an optional role, a room or group, their note
        if let Some(old) = known.get(&key).map(|k| &k.2) {
            if old["roles"].as_object().is_some_and(|r| !r.is_empty() && r.get("owner") != Some(&json!(true))) { p["roles"] = old["roles"].clone(); }
            if let Some(kind) = old["kind"].as_str() { p["kind"] = json!(kind); }
            if old["participationComment"].is_string() { p["participationComment"] = old["participationComment"].clone(); }
        }
        out.insert(id, p);
    }
    out
}

/// The participant fields of a save (Bulwark participantFieldsToSave).
pub fn participant_fields(event: Option<&Value>, attendees: &[Person], me: &[String], rescheduled: bool) -> Map<String, Value> {
    participant_fields_for(event, attendees, me, rescheduled, None)
}

/// `participant_fields`, optionally organizing on behalf of a shared calendar's owner (#2158).
pub fn participant_fields_for(event: Option<&Value>, attendees: &[Person], me: &[String], rescheduled: bool, on_behalf: Option<&OrganizerOnBehalf>) -> Map<String, Value> {
    let mut f = Map::new();
    if !attendees.is_empty() && !me.is_empty() {
        let organizer = event.and_then(event_organizer).unwrap_or_else(|| match on_behalf {
            Some(o) => Person { name: o.name.clone(), email: o.email.clone() },
            None => Person { name: String::new(), email: me[0].clone() },
        });
        let sent_by = on_behalf.and_then(|o| o.sent_by.as_deref().filter(|_| o.email.trim().eq_ignore_ascii_case(organizer.email.trim())));
        let ask = rescheduled && event.is_none_or(|e| user_organizes(e, me));
        f.insert("participants".into(), Value::Object(build_participant_map_with_sent_by(&organizer, sent_by, attendees, event.map(|e| &e["participants"]), ask, me)));
        if event.is_none_or(|e| !e["organizerCalendarAddress"].is_string()) {
            f.insert("organizerCalendarAddress".into(), json!(format!("mailto:{}", organizer.email)));
        }
    } else if attendees.is_empty() && event.is_some_and(|e| e["participants"].as_object().is_some_and(|p| !p.is_empty())) {
        let e = event.unwrap();
        f.insert("participants".into(), Value::Null);
        if !e["replyTo"].is_null() && e.get("replyTo").is_some() { f.insert("replyTo".into(), Value::Null); }
        if e["organizerCalendarAddress"].is_string() { f.insert("organizerCalendarAddress".into(), Value::Null); }
    }
    f
}

/// Participants with every attendee asked to answer again (Bulwark participantsAskedAgain).
pub fn asked_again(participants: &Value, me: &[String]) -> Value {
    let Some(ps) = participants.as_object() else { return participants.clone() };
    let mut out = Map::new();
    for (id, p) in ps {
        let mut p = p.clone();
        let email = calendar::participant_email(&p);
        if p["roles"]["owner"] != true && !is_me(&email, me) && p["participationStatus"].as_str().is_some_and(|s| s != "needs-action") {
            p["participationStatus"] = json!("needs-action");
        }
        out.insert(id.clone(), p);
    }
    Value::Object(out)
}

// ---------------- the form ----------------

/// What the editor holds, as plain values (for building the save).
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub title: String,
    pub description: String,
    pub location: String,
    /// The meeting link (Bulwark's "Meeting link": the event's virtual location).
    pub link: String,
    pub start: NaiveDateTime,
    /// all day: the last day; timed: the end, both on the form's clock
    pub end: NaiveDateTime,
    pub all_day: bool,
    pub tz: Option<String>,
    pub copied_hidden_timing: Option<HiddenTiming>,
    pub calendar: String,
    pub repeat: i32,
    pub custom: Option<Rule>,
    pub use_default_alerts: bool,
    pub default_alerts: Option<Value>,
    pub rows: Vec<EdRow>,
    pub kept: Map<String, Value>,
    pub reserved_alert_ids: Vec<String>,
    pub attendees: Vec<Person>,
    pub send: bool,
    pub organizer: bool,
    pub freebusy: i32,
    pub privacy: Option<i32>,
    pub color: Option<String>,
    /// The whole JSCalendar link map, including links with roles other than attachments.
    pub links: Map<String, Value>,
    /// Status: 0 confirmed, 1 tentative, 2 cancelled (Bulwark 1.22.1 #1909; the organizer's).
    pub status: i32,
    pub me: Vec<String>,
    /// Shared calendar owner organizing on behalf of the delegate (Bulwark #2158).
    pub organizer_on_behalf: Option<OrganizerOnBehalf>,
}

/// Timing that the date pickers cannot show for a `showWithoutTime` event.
#[derive(Clone, Debug, PartialEq)]
pub struct HiddenTiming {
    start: NaiveDateTime,
    last: NaiveDate,
    duration: String,
    zone: Option<String>,
}

impl HiddenTiming {
    pub fn from_event(event: &Value, times: Option<(NaiveDateTime, NaiveDateTime)>) -> Option<Self> {
        if event["showWithoutTime"] != true { return None; }
        let (start, end) = times.unwrap_or_else(|| { let (s, e, _) = occurrence_of(event, None); (s, e) });
        Some(Self {
            start, last: all_day_last_date(start, end),
            duration: event["duration"].as_str().unwrap_or("P1D").into(),
            zone: event["timeZone"].as_str().map(String::from),
        })
    }
}

/// The statuses the editor offers, in its order (JSCalendar `status`).
pub const STATUSES: [&str; 3] = ["confirmed", "tentative", "cancelled"];
/// Their labels.
pub const STATUS_LABELS: [&str; 3] = ["Confirmed", "Tentative", "Cancelled"];

/// The editor's status choice of an event (a missing or unknown status is confirmed).
pub fn status_choice(e: &Value) -> i32 {
    STATUSES.iter().position(|s| e["status"].as_str() == Some(*s)).unwrap_or(0) as i32
}

pub const PRIVACY: [&str; 3] = ["public", "private", "secret"];
pub const PRIVACY_LABELS: [&str; 3] = ["Public", "Private", "Secret"];
pub const PRIVACY_HINTS: [&str; 3] = ["People with calendar access can see event details.",
    "People with calendar access can see when the event occurs.", "The event is hidden from people with shared calendar access."];

pub fn privacy_choice(e: &Value) -> Option<i32> {
    PRIVACY.iter().position(|p| e["privacy"].as_str() == Some(*p)).map(|i| i as i32)
}

pub fn attachment_url(text: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(text.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()
        && url.username().is_empty() && url.password().is_none()).then_some(url)
}

pub fn add_link_attachment(links: &mut Map<String, Value>, text: &str) -> Result<(), &'static str> {
    let url = attachment_url(text).ok_or("Enter an http:// or https:// attachment link.")?;
    if links.values().any(|v| v["rel"] == "enclosure" && v["href"] == url.as_str()) { return Ok(()); }
    let id = (1..).map(|n| format!("attachment{n}")).find(|id| !links.contains_key(id)).unwrap();
    links.insert(id, json!({"@type": "Link", "rel": "enclosure", "href": url.as_str()}));
    Ok(())
}

/// The repeat rules the form gives.
pub fn form_rules(f: &Form) -> Value {
    match f.repeat {
        1 => json!([Rule::simple("daily").to_json()]),
        2 => json!([Rule::simple("weekly").to_json()]),
        3 => json!([Rule::simple("monthly").to_json()]),
        4 => json!([Rule::simple("yearly").to_json()]),
        5 => f.custom.as_ref().map(|r| json!([r.to_json()])).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

const RULE_KEYS: [&str; 2] = ["recurrenceRules", "recurrenceRule"];

fn rule_key(event: &Value) -> &'static str {
    if event.get(RULE_KEYS[1]).is_some() && event[RULE_KEYS[0]].as_array().is_none_or(Vec::is_empty) {
        RULE_KEYS[1]
    } else {
        RULE_KEYS[0]
    }
}

fn rule_value(key: &str, rules: Value) -> Value {
    if key == RULE_KEYS[1] && rules.is_array() { rules[0].clone() }
    else if key == RULE_KEYS[0] && rules.is_object() { json!([rules]) }
    else { rules }
}

fn rule_edit<'a>(data: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    data.get(key).or_else(|| RULE_KEYS.iter().find_map(|other| data.get(*other)))
}

/// Create data for a new event, or a patch against the occurrence as opened.
pub fn build_data(f: &Form, event: Option<&Value>, occ: Option<(NaiveDateTime, NaiveDateTime)>) -> (Map<String, Value>, bool) {
    let mut d = Map::new();
    if event.is_none_or(|e| e["title"].as_str().unwrap_or("").trim() != f.title.trim()) {
        d.insert("title".into(), json!(f.title.trim()));
    }
    let start = if f.all_day { f.start.date().and_hms_opt(0, 0, 0).unwrap() } else { f.start };
    let old_times = event.map(|e| occ.unwrap_or_else(|| { let (s, en, _) = occurrence_of(e, None); (s, en) }));
    let loaded_hidden = event.and_then(|e| HiddenTiming::from_event(e, old_times));
    let keep_hidden = loaded_hidden.as_ref().or(f.copied_hidden_timing.as_ref()).filter(|timing| {
        f.all_day && timing.last - timing.start.date() == f.end.date() - f.start.date()
    });
    let type_changed = event.is_none_or(|e| (e["showWithoutTime"] == true) != f.all_day);
    let same_picker_time = |opened: NaiveDateTime, edited: NaiveDateTime| {
        opened == edited || edited.second() == 0 && opened.with_second(0) == Some(edited)
    };
    let start_changed = type_changed || old_times.is_none_or(|(s, _)| if f.all_day { s.date() != start.date() } else { !same_picker_time(s, start) });
    let end_changed = type_changed || old_times.is_none_or(|(s, en)| if f.all_day {
        all_day_last_date(s, en) != f.end.date()
    } else { !same_picker_time(en, f.end) });
    let old_zone = event.and_then(|e| e["timeZone"].as_str()).map(str::trim).filter(|zone| !zone.is_empty());
    let tz_changed = type_changed || !f.all_day && old_zone != f.tz.as_deref();
    if start_changed {
        let actual = keep_hidden.map_or(start, |timing| start.date().and_time(timing.start.time()));
        d.insert("start".into(), json!(fmt_local(actual)));
    }
    if type_changed { d.insert("showWithoutTime".into(), json!(f.all_day)); }
    if tz_changed {
        let zone = if f.all_day { keep_hidden.and_then(|timing| timing.zone.as_ref()) } else { f.tz.as_ref() };
        d.insert("timeZone".into(), json!(zone));
    }
    if start_changed || end_changed || tz_changed {
        let duration = if let Some(timing) = keep_hidden {
            timing.duration.clone()
        } else if f.all_day {
            let last = f.end.date().max(start.date());
            format!("P{}D", (last - start.date()).num_days() + 1)
        } else {
            let lasted_no_time = event.is_some_and(|e| e["showWithoutTime"] != true && duration_secs(e["duration"].as_str().unwrap_or("PT1H")) == Some(0));
            let actual_start = if start_changed { start } else { old_times.unwrap().0 };
            let mut end = if end_changed { f.end } else { old_times.unwrap().1 };
            if end < actual_start || (end == actual_start && !lasted_no_time) { end = actual_start + Duration::hours(1); }
            let zone = f.tz.as_deref();
            let seconds = if zone.and_then(recurrence::tz_of).is_some() {
                (recurrence::zone_to_utc_ms(end, zone) - recurrence::zone_to_utc_ms(actual_start, zone)) / 1000
            } else { (end - actual_start).num_seconds() };
            recurrence::elapsed_duration_string(seconds)
        };
        if event.and_then(|e| e["duration"].as_str()) != Some(duration.as_str()) {
            d.insert("duration".into(), json!(duration));
        }
    }
    if let Some(e) = event {
        d.extend(calendar_move_patch(&calendar::first_calendar(e), &f.calendar));
    } else {
        d.insert("calendarIds".into(), json!({ f.calendar.clone(): true }));
    }
    // status, free/busy, privacy (Bulwark savedStatusFields)
    let fb = if f.freebusy == 1 { "free" } else { "busy" };
    match event {
        None => {
            d.insert("status".into(), json!(STATUSES[f.status.clamp(0, 2) as usize]));
            d.insert("freeBusyStatus".into(), json!(fb));
            d.insert("privacy".into(), json!(f.privacy.map(|p| PRIVACY[p.clamp(0, 2) as usize]).unwrap_or("public")));
            d.insert("uid".into(), json!(calendar::new_uid()));
        }
        Some(e) => {
            let st = STATUSES[f.status.clamp(0, 2) as usize];
            if f.organizer && f.status != status_choice(e) { d.insert("status".into(), json!(st)); }
            if (fb == "free") != (e["freeBusyStatus"] == "free") { d.insert("freeBusyStatus".into(), json!(fb)); }
            if let Some(p) = f.privacy.map(|p| PRIVACY[p.clamp(0, 2) as usize]) {
                if p != e["privacy"].as_str().unwrap_or("public") { d.insert("privacy".into(), json!(p)); }
            }
        }
    }
    if event.and_then(|e| e["color"].as_str()) != f.color.as_deref() {
        d.insert("color".into(), json!(f.color));
    }
    d.extend(link_patch(event.and_then(|e| e["links"].as_object()), &f.links));
    let desc = f.description.trim();
    match event {
        None if !desc.is_empty() => { d.insert("description".into(), json!(desc)); }
        Some(e) if desc != description_text(e).trim() => {
            d.insert("description".into(), json!(desc));
            if e["descriptionContentType"].is_string() { d.insert("descriptionContentType".into(), json!("text/plain")); }
        }
        _ => {}
    }
    // where (Bulwark: Location is a place, Meeting link the virtual location)
    let loc = f.location.trim();
    let link = f.link.trim();
    let had_loc = event.is_some_and(|e| e["locations"].as_object().is_some_and(|o| !o.is_empty()));
    let had_virtual = event.is_some_and(|e| e["virtualLocations"].as_object().is_some_and(|o| !o.is_empty()));
    if event.is_none_or(|e| place_of(e).trim() != loc) {
        if !loc.is_empty() {
            // the place keeps its id (and any coordinates) when it had one
            let (lid, mut l) = event.and_then(|e| e["locations"].as_object()).and_then(|o| o.iter().next().map(|(k, v)| (k.clone(), v.clone())))
                .unwrap_or_else(|| ("l1".into(), json!({"@type": "Location"})));
            l["name"] = json!(loc);
            d.insert("locations".into(), json!({ lid: l }));
        } else if had_loc {
            d.insert("locations".into(), Value::Null);
        }
    }
    if event.is_none_or(|e| meeting_link_of(e).trim() != link) {
        if !link.is_empty() {
            d.insert("virtualLocations".into(), json!({"vl1": {"@type": "VirtualLocation", "uri": link}}));
        } else if had_virtual {
            d.insert("virtualLocations".into(), Value::Null);
        }
    }
    // repeat
    let rules = form_rules(f);
    let key = event.map_or(RULE_KEYS[0], rule_key);
    let rule_changed = event.is_none_or(|e| repeat_choice(e) != (f.repeat, f.custom.clone()) && !recurrence::same_rules(&e[key], &rules));
    if rule_changed && !rules.is_null() {
        d.insert(key.into(), rule_value(key, rules.clone()));
    } else if let Some(e) = event.filter(|e| rule_changed && !recurrence::rules(e).is_empty()) {
        d.insert(key.into(), Value::Null);
        if e["recurrenceOverrides"].is_object() { d.insert("recurrenceOverrides".into(), Value::Null); }
        if e["excludedRecurrenceRules"].is_array() { d.insert("excludedRecurrenceRules".into(), Value::Null); }
    }
    // reminders
    if f.use_default_alerts {
        if event.is_none_or(|e| e["useDefaultAlerts"] != true) { d.insert("useDefaultAlerts".into(), json!(true)); }
        if let Some(e) = event.filter(|e| e["useDefaultAlerts"] != true || type_changed || calendar::first_calendar(e) != f.calendar) {
            let alerts = f.default_alerts.clone().unwrap_or(Value::Null);
            if alerts != e["alerts"] { d.insert("alerts".into(), alerts); }
        }
    } else {
        d.extend(reminders::build_alerts_patch(event, &f.rows, &f.kept, &f.reserved_alert_ids));
    }
    // guests: only the organizer invites
    let reschedule = start_changed || d.contains_key("duration") || tz_changed || rule_changed;
    if f.organizer && (reschedule && !f.attendees.is_empty() || event.is_none_or(|e| attendees_of(e) != f.attendees)) {
        for (key, value) in participant_fields_for(event, &f.attendees, &f.me, event.is_some() && reschedule, f.organizer_on_behalf.as_ref()) {
            if event.is_none_or(|e| e[&key] != value) { d.insert(key, value); }
        }
    }
    let send = f.organizer && !f.attendees.is_empty() && f.send;
    (d, send)
}

fn link_patch(old: Option<&Map<String, Value>>, new: &Map<String, Value>) -> Map<String, Value> {
    let mut patch = Map::new();
    let Some(old) = old else {
        if !new.is_empty() { patch.insert("links".into(), Value::Object(new.clone())); }
        return patch;
    };
    for (id, value) in new {
        if old.get(id) != Some(value) { patch.insert(link_path(id), value.clone()); }
    }
    for id in old.keys().filter(|id| !new.contains_key(*id)) { patch.insert(link_path(id), Value::Null); }
    patch
}

fn link_path(id: &str) -> String { format!("links/{}", id.replace('~', "~0").replace('/', "~1")) }

const CALENDAR_PATH: &str = "calendarIds/";

pub(crate) fn calendar_membership_path(id: &str) -> String {
    format!("{CALENDAR_PATH}{}", id.replace('~', "~0").replace('/', "~1"))
}

/// Move the selected membership and preserve every other calendar link.
pub(crate) fn calendar_move_patch(from: &str, to: &str) -> Map<String, Value> {
    let mut patch = Map::new();
    if !to.is_empty() && to != from {
        if !from.is_empty() { patch.insert(calendar_membership_path(from), Value::Null); }
        patch.insert(calendar_membership_path(to), json!(true));
    }
    patch
}

/// An event's place as the Location field shows it (the name of its first named location).
pub fn place_of(e: &Value) -> String {
    e["locations"].as_object().and_then(|o| o.values().find_map(|l| l["name"].as_str().filter(|n| !n.is_empty()))).unwrap_or("").to_string()
}

/// An event's meeting link as the Meeting link field shows it (its first virtual location).
pub fn meeting_link_of(e: &Value) -> String {
    e["virtualLocations"].as_object().and_then(|o| o.values().find_map(|l| l["uri"].as_str().filter(|u| !u.is_empty()))).unwrap_or("").to_string()
}

/// An event's or task's description as the editor shows it: HTML as its text, links with their
/// address, since an edit saves this text in its place. A description that says it is plain is never
/// read as HTML, nor a task's that does not say; an event's is when it looks like HTML (calendars
/// import Google's that way).
pub fn description_text(e: &Value) -> String {
    let d = e["description"].as_str().unwrap_or("");
    let html = match e["descriptionContentType"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_ascii_lowercase().contains("html"),
        None => !calendar::is_task(e) && d.contains("</") && d.contains('>'),
    };
    if html { crate::rte::html::reader_text(d) } else { d.to_string() }
}

// ---------------- series edits (Bulwark lib/recurrence-scope-edit.ts) ----------------

const OVERRIDE_KEYS: [&str; 13] = ["title", "description", "descriptionContentType", "locations", "virtualLocations",
    "freeBusyStatus", "participants", "alerts", "useDefaultAlerts", "color", "status", "showWithoutTime", "timeZone"];

pub(crate) const COLOR_SCOPE_REFUSAL: &str = "Choose this event or all events to change the colour.";

pub(crate) fn color_only(data: &Map<String, Value>) -> Option<&Value> {
    data.get("color").filter(|_| data.len() == 1)
}

/// Recolouring never creates a successor series or writes an unchanged colour.
pub(crate) fn color_patch(master: &Value, rid: Option<&str>, color: &Value, scope: i32) -> Result<Map<String, Value>, &'static str> {
    let original = if let Some(rid) = rid.filter(|_| scope != 2) {
        recurrence::override_entry(master, rid).and_then(|(_, p)| p.get("color")).unwrap_or(&master["color"])
    } else { &master["color"] };
    let same_color = original == color || original.as_str().zip(color.as_str()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
    if same_color { return Ok(Map::new()); }
    let data = Map::from_iter([("color".into(), color.clone())]);
    match (rid, scope) {
        (Some(rid), 0) => Ok(override_patch(master, rid, occurrence_override(master, rid, &data))),
        (Some(_), 1) => Err(COLOR_SCOPE_REFUSAL),
        _ => Ok(data),
    }
}

pub fn single_edit_refusal(event: &Value, data: &Map<String, Value>) -> Option<&'static str> {
    if data.contains_key("privacy") { return Some("Visibility applies to a series. Choose this and following events or all events."); }
    if data.keys().any(|k| k.starts_with(CALENDAR_PATH) || k == "calendarIds" || RULE_KEYS.contains(&k.as_str())) {
        return Some("Choose this and following events or all events to change the calendar or repeat rule.");
    }
    if event["showWithoutTime"] != true && data.get("showWithoutTime") != Some(&json!(true))
        && data.get("timeZone").is_some_and(|z| z != &event["timeZone"]) {
        return Some("Choose this and following events or all events to change the time zone.");
    }
    if data.keys().any(|key| !OVERRIDE_KEYS.contains(&key.as_str())
        && !matches!(key.as_str(), "start" | "duration" | "links") && !key.starts_with("links/")) {
        return Some("Choose this and following events or all events to save changes that apply to the series.");
    }
    None
}

/// The override one occurrence gets: what the editor changed against the series, its new start
/// and length on the series' clock, merged into an override it already had.
pub fn occurrence_override(master: &Value, rid: &str, data: &Map<String, Value>) -> Value {
    let mut o = recurrence::override_entry(master, rid).and_then(|(_, value)| value.as_object()).cloned().unwrap_or_default();
    for k in OVERRIDE_KEYS {
        if let Some(v) = data.get(k) {
            o.retain(|key, _| key != k && key.split_once('/').is_none_or(|(parent, _)| parent != k));
            if &master[k] != v { o.insert(k.into(), v.clone()); }
        }
    }
    if data.keys().any(|k| k == "links" || k.starts_with("links/")) {
        let mut occurrence = occurrence_event(master, rid);
        let links: Map<_, _> = data.iter().filter(|(k, _)| *k == "links" || k.starts_with("links/"))
            .map(|(k, v)| (k.clone(), v.clone())).collect();
        calendar::apply_event_patch(&mut occurrence, &links);
        o.retain(|k, _| k != "links" && !k.starts_with("links/"));
        o.extend(link_patch(master["links"].as_object(), &occurrence["links"].as_object().cloned().unwrap_or_default()));
    }
    if let Some(new_start) = data.get("start").and_then(Value::as_str).and_then(parse_local) {
        if Some(new_start) != parse_local(rid) { o.insert("start".into(), json!(fmt_local(new_start))); } else { o.remove("start"); }
    }
    if let Some(dur) = data.get("duration") {
        if master.get("duration") != Some(dur) { o.insert("duration".into(), dur.clone()); } else { o.remove("duration"); }
    }
    o.remove("excluded");
    Value::Object(o)
}

/// An occurrence's effective editable data. Its original recurrence id is still the key in the series.
pub fn occurrence_event(master: &Value, rid: &str) -> Value {
    let mut event = master.clone();
    if let (_, _, Some(Value::Object(mut patch))) = occurrence_of(master, Some(rid)) {
        patch.remove("recurrenceId");
        calendar::apply_event_patch(&mut event, &patch);
    }
    event
}

fn series_changes(master: &Value, rid: &str, data: &Map<String, Value>, me: &[String], splitting: bool, on_behalf: Option<&OrganizerOnBehalf>) -> Map<String, Value> {
    let mut writes = data.clone();
    let changed = |root: &str| data.keys().any(|k| k == root || k.split_once('/').is_some_and(|(parent, _)| parent == root));
    let rescheduled = ["start", "duration", "timeZone", "showWithoutTime"].iter().any(|key| data.contains_key(*key))
        || RULE_KEYS.iter().any(|key| data.contains_key(*key));
    if changed("links") || changed("participants") || rescheduled {
        let opened = occurrence_event(master, rid);
        let mut edited = opened.clone();
        calendar::apply_event_patch(&mut edited, data);
        if changed("links") {
            let before = opened["links"].as_object().cloned().unwrap_or_default();
            let after = edited["links"].as_object().cloned().unwrap_or_default();
            let mut target = master["links"].as_object().cloned().unwrap_or_default();
            for id in before.keys().filter(|id| !after.contains_key(*id)) { target.remove(id); }
            for (id, link) in after { if before.get(&id) != Some(&link) { target.insert(id, link); } }
            writes.retain(|k, _| k != "links" && !k.starts_with("links/"));
            writes.extend(link_patch(master["links"].as_object(), &target));
        }
        let before = attendees_of(&opened);
        let after = attendees_of(&edited);
        writes.retain(|k, _| !matches!(k.as_str(), "participants" | "organizerCalendarAddress" | "replyTo"));
        if user_organizes(master, me) && (before != after || rescheduled && !splitting) {
            let mut target = attendees_of(master);
            let same_email = |a: &Person, b: &Person| a.email.eq_ignore_ascii_case(&b.email);
            target.retain(|p| !before.iter().any(|b| same_email(p, b)) || after.iter().any(|a| same_email(p, a)));
            for person in after.into_iter().filter(|p| !before.contains(p)) {
                if let Some(existing) = target.iter_mut().find(|p| same_email(p, &person)) { *existing = person; }
                else { target.push(person); }
            }
            if !target.is_empty() || !attendees_of(master).is_empty() {
                writes.extend(participant_fields_for(Some(master), &target, me, rescheduled && !splitting, on_behalf));
            }
        }
    }
    writes
}

/// The update that writes one override (a pointer into the map, or the whole map when the
/// series has none: a pointer into a missing map fails).
pub fn override_patch(master: &Value, rid: &str, value: Value) -> Map<String, Value> {
    let mut p = Map::new();
    if master["recurrenceOverrides"].as_object().is_some_and(|m| !m.is_empty()) {
        let rid = recurrence::override_entry(master, rid).map_or(rid, |(key, _)| key);
        p.insert(format!("recurrenceOverrides/{rid}"), value);
    } else {
        p.insert("recurrenceOverrides".into(), json!({ rid: value }));
    }
    p
}

/// End the series just before `rid` (Bulwark truncateSeries): its rules get an UNTIL a second
/// before, and the overrides from `rid` on go.
pub fn truncate_patch(master: &Value, rid: &str) -> Map<String, Value> {
    let split = parse_local(rid).unwrap_or_default();
    let until = fmt_local(split.checked_sub_signed(Duration::seconds(1)).unwrap_or(split));
    let key = rule_key(master);
    let start = master["start"].as_str().and_then(parse_local).unwrap_or_default();
    let rules: Vec<Value> = recurrence::rules(master).iter().filter_map(|r| {
        let mut rule = r.as_object()?.clone();
        if rule.get("until").and_then(Value::as_str).and_then(parse_local).is_some_and(|end| end < split)
            || rule.get("count").and_then(Value::as_i64).is_some_and(|count| recurrence::occurrences_before(start, &Rule::parse(r), split) >= count) {
            return Some(Value::Object(rule));
        }
        rule.insert("until".into(), json!(until));
        rule.remove("count");
        Some(Value::Object(rule))
    }).collect();
    let mut patch = Map::new();
    if !rules.is_empty() { patch.insert(key.into(), rule_value(key, Value::Array(rules))); }
    if let Some(m) = master["recurrenceOverrides"].as_object() {
        for k in m.keys() {
            if parse_local(k).is_some_and(|t| t >= split) { patch.insert(format!("recurrenceOverrides/{k}"), Value::Null); }
        }
    }
    patch
}

/// The new series "this and following" becomes (Bulwark followingSeriesData): the old one's
/// details with the editor's changes, from the occurrence on, with what is left of its COUNT
/// (or the editor's new rule), a UID of its own and every attendee asked again. Also returns
/// the number of future exceptions left out of the successor.
pub fn following_series(master: &Value, rid: &str, data: &Map<String, Value>, me: &[String]) -> (Map<String, Value>, usize) {
    following_series_for(master, rid, data, me, None)
}

pub fn following_series_for(master: &Value, rid: &str, data: &Map<String, Value>, me: &[String], on_behalf: Option<&OrganizerOnBehalf>) -> (Map<String, Value>, usize) {
    const KEEP: [&str; 18] = ["title", "description", "descriptionContentType", "locations", "virtualLocations", "links", "keywords", "categories", "color",
        "locale", "status", "freeBusyStatus", "privacy", "calendarIds", "useDefaultAlerts", "duration", "timeZone", "showWithoutTime"];
    let mut n = Map::new();
    for k in KEEP { if let Some(v) = master.get(k).filter(|v| !v.is_null()) { n.insert(k.into(), v.clone()); } }
    if master["useDefaultAlerts"] != true && master["alerts"].is_object() { n.insert("alerts".into(), master["alerts"].clone()); }
    if master["participants"].is_object() { n.insert("participants".into(), master["participants"].clone()); }
    if master["organizerCalendarAddress"].is_string() { n.insert("organizerCalendarAddress".into(), master["organizerCalendarAddress"].clone()); }
    let key = rule_key(master);
    let changed_rule = rule_edit(data, key).filter(|r| !recurrence::same_rules(r, &master[key]));
    let rebased = series_changes(master, rid, data, me, true, on_behalf);
    let data = &rebased;
    let mut link_changes = Map::new();
    for (k, v) in data {
        if let Some(id) = k.strip_prefix(CALENDAR_PATH) {
            let calendars = n.entry("calendarIds").or_insert_with(|| json!({})).as_object_mut().expect("calendar IDs map");
            let id = id.replace("~1", "/").replace("~0", "~");
            if v.is_null() { calendars.remove(&id); } else { calendars.insert(id, v.clone()); }
            continue;
        }
        if k.starts_with("links/") {
            link_changes.insert(k.clone(), v.clone());
            continue;
        }
        if RULE_KEYS.contains(&k.as_str()) || k == "recurrenceOverrides" || k == "excludedRecurrenceRules" { continue; }
        if v.is_null() { n.remove(k); } else { n.insert(k.clone(), v.clone()); }
    }
    if !link_changes.is_empty() {
        let mut event = Value::Object(n);
        calendar::apply_event_patch(&mut event, &link_changes);
        let Value::Object(updated) = event else { unreachable!("a link patch keeps the event an object") };
        n = updated;
    }
    let split = parse_local(rid).unwrap_or_default();
    let next_start = n.get("start").and_then(Value::as_str).and_then(parse_local).unwrap_or(split);
    let start = master["start"].as_str().and_then(parse_local).unwrap_or_default();
    let same_schedule = changed_rule.is_none() && next_start == split
        && n.get("timeZone").and_then(Value::as_str) == master["timeZone"].as_str()
        && n.get("showWithoutTime").is_some_and(|v| *v == true) == (master["showWithoutTime"] == true);
    if same_schedule {
        if let Some(exclusions) = master["excludedRecurrenceRules"].as_array() {
            let remaining: Vec<_> = exclusions.iter().filter_map(|rule| {
                let mut rule = rule.clone();
                if let Some(count) = rule["count"].as_i64() {
                    let left = count - recurrence::exclusions_before(start, &Rule::parse(&rule), split);
                    if left <= 0 { return None; }
                    rule["count"] = json!(left);
                }
                Some(rule)
            }).collect();
            if !remaining.is_empty() { n.insert("excludedRecurrenceRules".into(), json!(remaining)); }
        }
    }
    let rules = if let Some(rule) = changed_rule { rule.clone() } else {
        Value::Array(recurrence::rules(master).iter().cloned().map(|mut r| {
            if let Some(c) = r["count"].as_i64() {
                r["count"] = json!((c - recurrence::occurrences_before(start, &Rule::parse(&r), split)).max(1));
            }
            r
        }).collect())
    };
    let rules = rule_value(key, rules);
    let mut dropped = 0;
    if let Some(overrides) = master["recurrenceOverrides"].as_object() {
        let rule_values = if rules.is_object() { std::slice::from_ref(&rules) } else { rules.as_array().map(Vec::as_slice).unwrap_or_default() };
        let rules: Vec<_> = rule_values.iter().take(recurrence::MAX_RULES).map(Rule::parse).collect();
        let clock_shift = next_start.time() - split.time();
        let mut future = Map::new();
        if let Some(patch) = overrides.iter().find(|(key, _)| parse_local(key) == Some(split))
            .and_then(|(_, value)| value.as_object())
        {
            let within = |path: &str, parent: &str| path.strip_prefix(parent).is_some_and(|tail| tail.starts_with('/'));
            let carry: Map<_, _> = patch.iter().filter(|(path, _)| {
                !data.keys().any(|edited| *path == edited || within(path, edited) || within(edited, path))
            }).map(|(path, value)| (path.clone(), value.clone())).collect();
            if !carry.is_empty() { future.insert(fmt_local(next_start), Value::Object(carry)); }
        }
        for (key, value) in overrides {
            let Some(original) = parse_local(key).filter(|date| *date > split) else { continue };
            // Keep the original date, even when the new DTSTART is on a different weekday.
            let candidate = original.date().and_time(original.time().overflowing_add_signed(clock_shift).0);
            if same_schedule || (changed_rule.is_none() && rules.iter().any(|rule| recurrence::has_rule_start(next_start, rule, candidate))) {
                let key = if candidate == original { key.clone() } else { fmt_local(candidate) };
                match future.entry(key) {
                    serde_json::map::Entry::Occupied(_) => dropped += 1,
                    serde_json::map::Entry::Vacant(slot) => { slot.insert(value.clone()); }
                }
            } else { dropped += 1; }
        }
        if !future.is_empty() { n.insert("recurrenceOverrides".into(), Value::Object(future)); }
    }
    if !rules.is_null() { n.insert(key.into(), rules); }
    if !n.contains_key("start") { n.insert("start".into(), json!(rid)); }
    n.insert("uid".into(), json!(calendar::new_uid()));
    n.insert("@type".into(), json!("Event"));
    if let Some(p) = n.get("participants").cloned() { n.insert("participants".into(), asked_again(&p, me)); }
    (n, dropped)
}

/// The series update of "all events" (Bulwark seriesUpdatesFromOccurrence): the series moves by
/// as much as the occurrence did; a repeat the user left alone stays as it is.
pub fn series_update(master: &Value, occ_start: NaiveDateTime, data: &Map<String, Value>) -> Map<String, Value> {
    let mut d = data.clone();
    let new_start = d.get("start").and_then(|v| v.as_str()).and_then(parse_local);
    let mstart = master["start"].as_str().and_then(parse_local);
    match (new_start, mstart) {
        (Some(ns), Some(ms)) if ns != occ_start => { d.insert("start".into(), json!(fmt_local(ms + (ns - occ_start)))); }
        _ => { d.remove("start"); }
    }
    let key = rule_key(master);
    let change = rule_edit(&d, key).filter(|r| !recurrence::same_rules(r, &master[key])).cloned();
    for k in RULE_KEYS { d.remove(k); }
    if let Some(change) = change { d.insert(key.into(), rule_value(key, change)); }
    d
}

pub(crate) fn scoped_series_update(master: &Value, rid: &str, occ_start: NaiveDateTime, data: &Map<String, Value>, me: &[String]) -> Map<String, Value> {
    scoped_series_update_for(master, rid, occ_start, data, me, None)
}

pub(crate) fn scoped_series_update_for(master: &Value, rid: &str, occ_start: NaiveDateTime, data: &Map<String, Value>, me: &[String], on_behalf: Option<&OrganizerOnBehalf>) -> Map<String, Value> {
    series_update(master, occ_start, &series_changes(master, rid, data, me, false, on_behalf))
}

// ---------------- opening ----------------

/// Whether the user can write events into a calendar (`subscription`: it is a webcal
/// subscription, whose events come from its address).
pub fn writable(cal: &Value, subscription: bool) -> bool {
    if subscription { return false; }
    let r = &cal["myRights"];
    !r.is_object() || r["mayWriteAll"] == true || r["mayWriteOwn"] == true || r["mayAddItems"] == true
}

/// How a calendar is named in the editor's list: "Team (Bob)" for one shared by Bob.
pub fn calendar_label(c: &Value) -> String {
    let n = c["name"].as_str().unwrap_or("Calendar");
    match c["_owner"].as_str() { Some(o) if !o.is_empty() => format!("{n} ({o})"), _ => n.to_string() }
}

/// A new event's start: `date` at `hour:minute`, the next full hour when `hour` < 0; it lasts an hour.
pub fn new_event_times(date: NaiveDate, hour: i32, minute: i32) -> (NaiveDateTime, NaiveDateTime) {
    let h = if hour >= 0 { hour } else { (Local::now().hour() as i32 + 1).min(23) };
    let start = date.and_hms_opt(h as u32, minute.clamp(0, 59) as u32, 0).unwrap();
    (start, start + Duration::hours(1))
}

/// The occurrence an id ("id|recurrenceId", or the event's own id) opens: its start and end on the
/// event's own clock, and the override patch it carries.
pub fn occurrence_of(e: &Value, rid: Option<&str>) -> (NaiveDateTime, NaiveDateTime, Option<Value>) {
    if let Some(o) = recurrence::occurrence_at(e, rid) { return (o.start, o.end, o.patch); }
    let start = e["start"].as_str().and_then(parse_local).unwrap_or_else(|| Local::now().naive_local());
    (start, start.checked_add_signed(recurrence::event_duration(e)).unwrap_or(start), None)
}

/// The editor shows an inclusive end date for an event with an exclusive end time.
pub fn all_day_last_date(start: NaiveDateTime, end: NaiveDateTime) -> NaiveDate {
    if end > start { (end - Duration::nanoseconds(1)).date() } else { start.date() }
}

/// The editor's repeat choice for an event's first rule: 0 none, 1 daily, 2 weekly, 3 monthly,
/// 4 yearly, 5 custom (with the rule).
pub fn repeat_choice(e: &Value) -> (i32, Option<Rule>) {
    match recurrence::rules(e).first().map(Rule::parse) {
        None => (0, None),
        Some(r) if r.is_simple() => (match r.freq.as_str() { "daily" => 1, "weekly" => 2, "monthly" => 3, _ => 4 }, None),
        Some(r) => (5, Some(r)),
    }
}

/// How the organizer is named in the editor: empty when the user organizes it themselves.
pub fn organizer_label(organizer: Option<&Person>, is_org: bool, me: &[String]) -> String {
    match organizer {
        Some(o) if !is_org || !is_me(&o.email, me) => if o.name.is_empty() { o.email.clone() } else { format!("{} <{}>", o.name, o.email) },
        _ => String::new(),
    }
}

// ---------------- people ----------------

/// A guest's answer as the editor lists it, with its tone.
pub fn status_label(s: Option<&str>) -> (&'static str, i32) {
    match s { Some("accepted") => ("Accepted", 1), Some("tentative") => ("Maybe", 2), Some("declined") => ("Declined", 3), Some("delegated") => ("Delegated", 4), _ => ("No reply", 0) }
}

/// Add `people` to the guests: valid addresses not yet listed, never the organizer (listed on its
/// own), nor the user when they organize an event without one.
pub fn add_attendees(have: &mut Vec<Person>, people: Vec<Person>, organizer: Option<&str>, is_organizer: bool, mine: &[String]) {
    let org = organizer.map(|o| o.to_lowercase());
    for p in people {
        let key = p.email.trim().to_lowercase();
        if !EMAIL_OK(&key) || have.iter().any(|a| a.email.eq_ignore_ascii_case(&key)) { continue; }
        if org.as_deref() == Some(key.as_str()) || (is_organizer && is_me(&key, mine) && org.is_none()) { continue; }
        have.push(Person { name: p.name.trim().to_string(), email: p.email.trim().to_string() });
    }
}

/// "Name <a@b.c>" or a bare address.
pub fn parse_person(t: &str) -> Option<Person> {
    let t = t.trim();
    if let (Some(l), Some(r)) = (t.rfind('<'), t.rfind('>')) {
        // "a>b<c": the brackets are the wrong way round, so there is no address between them
        if r < l { return None; }
        let email = t[l + 1..r].trim();
        return EMAIL_OK(email).then(|| Person { name: t[..l].trim().trim_matches('"').to_string(), email: email.to_string() });
    }
    EMAIL_OK(t).then(|| Person { name: String::new(), email: t.to_string() })
}

// ---------------- reminders ----------------

/// Show the selected calendar's current defaults. Its stored event copy is a fallback if the
/// calendar record is unavailable and the event still uses the same calendar and display mode.
pub fn editor_defaults(event: Option<&Value>, cal: Option<&Value>, cal_id: &str, all_day: bool) -> Option<Value> {
    if cal.is_some() { return reminders::calendar_defaults(cal, all_day); }
    if let Some(e) = event.filter(|e| e["useDefaultAlerts"] == true && e["alerts"].as_object().is_some_and(|m| !m.is_empty())
        && calendar::first_calendar(e) == cal_id && (e["showWithoutTime"] == true) == all_day) {
        return Some(e["alerts"].clone());
    }
    None
}

/// Alert ids a save must not reuse: the default alert ids of the target calendar and of the
/// calendars the event is in (Stalwart drops alerts under default-alert ids).
pub fn reserved_alert_ids(cals: &[Value], cal_id: &str, event: Option<&Value>) -> Vec<String> {
    cals.iter().filter(|c| c["id"] == cal_id || event.is_some_and(|e| e["calendarIds"].get(c["id"].as_str().unwrap_or("")).is_some()))
        .flat_map(|c| [c["defaultAlertsWithTime"].as_object(), c["defaultAlertsWithoutTime"].as_object()].into_iter().flatten().flat_map(|m| m.keys().cloned()).collect::<Vec<_>>()).collect()
}

// ---------------- times and zones ----------------

/// A moved start moves the end along, keeping the length (Bulwark shiftedEnd): the new end, or
/// `None` when nothing moves.
pub fn shifted_end(prev_start: NaiveDateTime, prev_end: NaiveDateTime, new_start: NaiveDateTime) -> Option<NaiveDateTime> {
    (prev_end >= prev_start && new_start != prev_start).then(|| new_start + (prev_end - prev_start))
}

/// The time range on the local clock when the form's zone differs from the user's.
pub fn your_time(s: NaiveDateTime, e: NaiveDateTime, all_day: bool, tz: &str) -> String {
    let local = crate::platform::local_tz();
    if all_day || tz.is_empty() || tz == local { return String::new(); }
    let (ls, le) = (recurrence::zone_to_local(s, Some(tz)), recurrence::zone_to_local(e, Some(tz)));
    let fmt = crate::cal_fmt::DateFmt::current();
    let range = if ls.date() != le.date() {
        format!("{}{dash}{}", fmt.stamp(ls, false, true), fmt.stamp(le, false, true), dash = crate::cal_fmt::DASH)
    } else if ls.date() != s.date() {
        format!("{} · {}", fmt.day(ls.date()), fmt.time_range(ls, le))
    } else { fmt.time_range(ls, le) };
    format!("Your time: {range}")
}

// ---------------- saving ----------------

/// The data a new event is created with: no override fields, no nulls.
pub fn new_event_data(mut data: Map<String, Value>) -> Value {
    data.insert("@type".into(), json!("Event"));
    for k in ["recurrenceOverrides", "excludedRecurrenceRules", "replyTo"] { data.remove(k); }
    data.retain(|_, v| !v.is_null());
    Value::Object(data)
}

/// Create an event in account `acc`; its server id.
pub fn create(c: &Client, acc: &str, ev: Value, send: bool) -> Result<String, String> {
    let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": send, "create": {"e": ev}}, "s"]]))?;
    r[0][1]["created"]["e"]["id"].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCreated"]["e"]))
}

/// Update an event (namespaced id) with a patch; calendarIds are written as server ids.
pub fn update(c: &Client, id: &str, patch: Map<String, Value>, send: bool) -> Result<(), String> {
    update_event(c, id, patch, send, None)
}

pub fn update_with_state(c: &Client, id: &str, patch: Map<String, Value>, send: bool, state: &str) -> Result<(), String> {
    update_event(c, id, patch, send, Some(state))
}

fn update_event(c: &Client, id: &str, mut patch: Map<String, Value>, send: bool, state: Option<&str>) -> Result<(), String> {
    let (acc, sid) = server_ref(c, id);
    if let Some(ci) = patch.get("calendarIds").cloned() { patch.insert("calendarIds".into(), calendar::server_calendar_ids(&ci)); }
    let link_paths: Vec<_> = patch.keys().filter_map(|k| k.strip_prefix(CALENDAR_PATH).map(|id| (k.clone(), id.replace("~1", "/").replace("~0", "~")))).collect();
    for (path, namespaced) in link_paths {
        let (account, raw) = server_ref(c, &namespaced);
        if account != acc { return Err("The calendar belongs to a different account.".into()); }
        let value = patch.remove(&path).unwrap();
        patch.insert(calendar_membership_path(&raw), value);
    }
    update_in_state(c, &acc, &sid, patch, send, state)
}

fn update_in_state(c: &Client, acc: &str, sid: &str, patch: Map<String, Value>, send: bool, state: Option<&str>) -> Result<(), String> {
    let mut args = json!({"accountId": acc, "sendSchedulingMessages": send, "update": {sid: patch}});
    if let Some(state) = state { args["ifInState"] = json!(state); }
    let r = c.call(json!([["CalendarEvent/set", args, "s"]]))?;
    let body = &r[0][1];
    if body["notUpdated"][sid].is_object() { return Err(crate::jmap::set_error(&body["notUpdated"][sid])); }
    if body["updated"].get(sid).is_some() { Ok(()) } else { Err("The server did not confirm the event update.".into()) }
}

pub fn destroy(c: &Client, id: &str, send: bool) -> Result<(), String> {
    let (acc, sid) = server_ref(c, id);
    let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": send, "destroy": [sid.clone()]}, "s"]]))?;
    if r[0][1]["notDestroyed"][&sid].is_object() { return Err(crate::jmap::set_error(&r[0][1]["notDestroyed"][&sid])); }
    if r[0][1]["destroyed"].as_array().is_some_and(|ids| ids.iter().any(|id| id == &sid)) { Ok(()) }
    else { Err("The server did not confirm the deletion.".into()) }
}


static SPLIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn split_journals(c: &Client) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    let owner = crate::hex_lower(Sha256::digest(c.key_for(&c.account_for(calendar::CAL))));
    crate::account_data_dir().join("calendar-splits").join(c.login_key()).join(format!("{owner}"))
}

pub(crate) fn split_journal(c: &Client, id: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    split_journals(c).join(format!("{}.json", crate::hex_lower(Sha256::digest(id))))
}

pub(crate) fn split_schedule(event: &Value) -> Value {
    let mut schedule = Map::new();
    for key in ["uid", "start", "timeZone", "showWithoutTime", "recurrenceRule", "recurrenceRules",
        "excludedRecurrenceRules", "recurrenceOverrides", "calendarIds"] {
        if let Some(value) = event.get(key).filter(|value| !value.is_null()) {
            let value = if key == "calendarIds" { calendar::server_calendar_ids(value) } else { value.clone() };
            if key != "recurrenceOverrides" || value.as_object().is_none_or(|entries| !entries.is_empty()) {
                schedule.insert(key.into(), value);
            }
        }
    }
    Value::Object(schedule)
}

fn read_split(path: &std::path::Path) -> Result<Option<Value>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("Could not read the pending calendar split: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Could not read the pending calendar split: {e}")),
    }
}

fn write_split(path: &std::path::Path, pending: &Value) -> Result<(), String> {
    crate::settings::write_text(path, &pending.to_string())
        .map_err(|e| format!("Could not record the calendar split: {e}"))
}

/// An event or task as the server holds it now (`id` as the app holds it).
pub fn read_event(c: &Client, id: &str) -> Option<Value> {
    read_event_with_state(c, id).ok()?.0
}

pub fn read_event_with_state(c: &Client, id: &str) -> Result<(Option<Value>, String), String> {
    let (acc, sid) = server_ref(c, id);
    read_split_original(c, &acc, &sid)
}

/// A task progress patch made from the event snapshot at `state`.
pub fn update_task_progress(c: &Client, id: &str, patch: Map<String, Value>, state: &str) -> Result<(), String> {
    update_event(c, id, patch, false, Some(state))
}

/// The write lane has finished earlier colour commands before this read runs.
pub(crate) fn recolor(c: &Client, id: &str, color: &Value, scope: i32) -> Result<(), String> {
    let base = calendar::base_id(id);
    let (account, server_id) = server_ref(c, base);
    let (event, _) = read_split_original(c, &account, &server_id)?;
    let event = event.ok_or("That event is gone.")?;
    let patch = color_patch(&event, calendar::rid_of(id), color, scope)?;
    if patch.is_empty() { return Ok(()); }
    update(c, base, patch, false)
}

fn read_split_original(c: &Client, account: &str, id: &str) -> Result<(Option<Value>, String), String> {
    let r = c.call(json!([["CalendarEvent/get", {"accountId": account, "ids": [id]}, "g"]]))?;
    let body = &r[0][1];
    let state = body["state"].as_str().ok_or("The server did not return the calendar state.")?;
    let events = body["list"].as_array().ok_or("The server did not return the original calendar series.")?;
    Ok((events.iter().find(|event| event["id"] == id).cloned(), state.into()))
}

pub(crate) const SPLIT_REVIEW_NOTICE: &str = "This and following was interrupted — review the series";

fn same_successor_schedule(actual: &Value, planned: &Value) -> bool {
    fn rules(values: &[Value]) -> Vec<Value> {
        values.iter().cloned().map(|mut rule| {
            if let Some(rule) = rule.as_object_mut() {
                rule.remove("@type");
                if rule.get("interval").is_some_and(|interval| *interval == 1) { rule.remove("interval"); }
                if let Some(days) = rule.get_mut("byDay").and_then(Value::as_array_mut) {
                    for day in days { if let Some(day) = day.as_object_mut() { day.remove("@type"); } }
                }
            }
            rule
        }).collect()
    }
    let exclusions = |event: &Value| rules(event["excludedRecurrenceRules"].as_array().map_or(&[], Vec::as_slice));
    let a = split_schedule(actual);
    let b = split_schedule(planned);
    (actual["showWithoutTime"] == true) == (planned["showWithoutTime"] == true)
        && ["start", "timeZone", "recurrenceOverrides", "calendarIds"].iter().all(|&key| a[key] == b[key])
        && rules(recurrence::rules(actual)) == rules(recurrence::rules(planned))
        && exclusions(actual) == exclusions(planned)
}


fn split_patch(pending: &Value) -> Result<&Map<String, Value>, String> {
    pending["truncate"].as_object().ok_or_else(|| "The pending split has no truncation patch.".into())
}

fn clear_split(path: &std::path::Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| format!("Could not clear the pending calendar split: {e}"))
}

fn lock_splits() -> std::sync::MutexGuard<'static, ()> {
    SPLIT_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start a new split once. Any unconfirmed step leaves the journal for an explicit choice.
fn save_split(c: &Client, path: &std::path::Path, mut pending: Value, state: &str) -> Result<usize, String> {
    let _lock = lock_splits();
    if read_split(path)?.is_some() { return Err(SPLIT_REVIEW_NOTICE.into()); }
    write_split(path, &pending)?;
    let account = pending["account"].as_str().ok_or("The split has no account.")?;
    let replies = c.request(json!([["CalendarEvent/set", {"accountId": account, "ifInState": state,
        "sendSchedulingMessages": pending["send"].as_bool().unwrap_or(false), "create": {"e": pending["next"]}}, "s"]]))?;
    let reply = replies.first().filter(|r| r[2] == "s").ok_or(SPLIT_REVIEW_NOTICE)?;
    let body = &reply[1];
    if reply[0] == "error" {
        if crate::jmap::definite_write_refusal(body) { clear_split(path)?; }
        return Err(crate::jmap::method_error(body));
    }
    if reply[0] != "CalendarEvent/set" { return Err(SPLIT_REVIEW_NOTICE.into()); }
    if let Some(error) = body["notCreated"].get("e") {
        if crate::jmap::definite_write_refusal(error) { clear_split(path)?; }
        return Err(crate::jmap::set_error(error));
    }
    let successor_id = body["created"]["e"]["id"].as_str().ok_or(SPLIT_REVIEW_NOTICE)?;
    let (successor, state) = read_split_original(c, account, successor_id)?;
    let successor = successor.filter(|event| event["uid"] == pending["next"]["uid"]
        && same_successor_schedule(event, &pending["next"])).ok_or(SPLIT_REVIEW_NOTICE)?;
    // Only record the exact created object when the read is at the create's acknowledged state.
    if body["newState"].as_str() != Some(&state) { return Err(SPLIT_REVIEW_NOTICE.into()); }
    pending["confirmed"] = successor;
    write_split(path, &pending)?;
    truncate_split(c, &pending, &state)?;
    clear_split(path)?;
    Ok(pending["dropped"].as_u64().unwrap_or(0) as usize)
}

fn truncate_split(c: &Client, pending: &Value, state: &str) -> Result<(), String> {
    update_in_state(c, pending["account"].as_str().ok_or("The split has no account.")?,
        pending["id"].as_str().ok_or("The split has no original event ID.")?,
        split_patch(pending)?.clone(), pending["send"] == true, Some(state))
}

#[derive(Clone, Debug)]
pub(crate) struct SplitNotice {
    pub id: String,
    pub uid: String,
    pub title: String,
    pub cutoff: String,
    pub can_finish: bool,
}

#[derive(Default)]
pub(crate) struct SplitRecovery {
    pub review: Vec<SplitNotice>,
    pub error: Option<String>,
}

fn split_title(event: &Value) -> String {
    event["title"].as_str().filter(|title| !title.trim().is_empty()).unwrap_or("Untitled event")
        .chars().filter(|ch| !ch.is_control()).take(55).collect()
}

/// Discovery reads journals and their events. Server writes require a review action.
pub(crate) fn pending_splits(c: &Client) -> SplitRecovery {
    pending_splits_at(c, &split_journals(c))
}

fn pending_splits_at(c: &Client, dir: &std::path::Path) -> SplitRecovery {
    let primary = c.account_for(calendar::CAL);
    let mut result = SplitRecovery::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return result,
        Err(error) => {
            result.error = Some(format!("Could not find pending calendar splits: {error}"));
            return result;
        }
    };
    let _lock = lock_splits();
    for entry in entries {
        match entry {
            Ok(entry) if entry.path().extension().is_some_and(|ext| ext == "json") => match read_split(&entry.path()) {
                Ok(Some(pending)) => {
                    let (Some(account), Some(id), Some(uid)) = (pending["account"].as_str(),
                        pending["id"].as_str(), pending["next"]["uid"].as_str()) else {
                        result.error = Some("The pending calendar split has no event ID.".into());
                        continue;
                    };
                    let snapshot = read_split_events(c, &pending);
                    let (original, can_finish) = match &snapshot {
                        Ok(snapshot) => (snapshot.original.as_ref(), snapshot.successor.as_ref()
                            .is_some_and(|event| successor_matches(&pending, event))),
                        Err(error) => {
                            result.error = Some(error.clone());
                            (None, false)
                        }
                    };
                    let title = match original {
                        Some(event) => split_title(event),
                        None => split_title(if pending["title"].is_string() { &pending } else { &pending["next"] }),
                    };
                    let cutoff = pending["rid"].as_str().and_then(parse_local)
                        .map(|at| at.format("%Y-%m-%d").to_string()).unwrap_or_else(|| "Unknown date".into());
                    result.review.push(SplitNotice { id: calendar::ns(&primary, account, id), uid: uid.into(), title, cutoff, can_finish });
                },
                Err(error) => result.error = Some(error),
                Ok(None) => {}
            },
            Err(error) => result.error = Some(format!("Could not read a pending calendar split: {error}")),
            _ => {}
        }
    }
    result.review.sort_by(|a, b| (&a.cutoff, &a.id).cmp(&(&b.cutoff, &b.id)));
    result
}

struct SplitSnapshot {
    original: Option<Value>,
    successor: Option<Value>,
    state: String,
}

fn read_split_events(c: &Client, pending: &Value) -> Result<SplitSnapshot, String> {
    let account = pending["account"].as_str().ok_or("The split has no account.")?;
    let id = pending["id"].as_str().ok_or("The split has no original event ID.")?;
    let uid = pending["next"]["uid"].as_str().ok_or("The split has no successor UID.")?;
    let (original, state) = read_split_original(c, account, id)?;
    let ids = c.query_all("CalendarEvent/query", account, json!({"filter":{"uid":uid}}))?;
    let successor = match ids.as_slice() {
        [] => None,
        [value] => {
            let id = value.as_str().ok_or("The server returned an invalid successor ID.")?;
            let (event, now) = read_split_original(c, account, id)?;
            if now != state { return Err("The calendar changed during review. Try again.".into()); }
            Some(event.filter(|e| e["uid"] == uid).ok_or("The successor could not be confirmed.")?)
        }
        _ => return Err("More than one event has the successor UID. Review the series in Calendar.".into()),
    };
    Ok(SplitSnapshot { original, successor, state })
}

fn successor_matches(pending: &Value, successor: &Value) -> bool {
    if let Some(confirmed) = pending.get("confirmed") { return confirmed == successor; }
    let planned = &pending["next"];
    let participants = |event: &Value| event["participants"].as_object().into_iter()
        .flat_map(|people| people.keys().cloned()).collect::<std::collections::BTreeSet<_>>();
    let normalized = ["start", "timeZone", "showWithoutTime", "recurrenceRule", "recurrenceRules",
        "excludedRecurrenceRules", "recurrenceOverrides", "calendarIds", "participants"];
    same_successor_schedule(successor, planned)
        && participants(successor) == participants(planned)
        && successor["uid"] == planned["uid"]
        && planned.as_object().is_some_and(|properties| properties.iter().all(|(key, value)|
            normalized.contains(&key.as_str()) || successor[key] == *value))
}

// Removing a successor requires proof that no server-side content was added.
fn successor_removable(pending: &Value, successor: &Value) -> bool {
    if let Some(confirmed) = pending.get("confirmed") { return confirmed == successor; }
    let planned = &pending["next"];
    let Some(event) = successor.as_object() else { return false; };
    // Allow Stalwart's generated values and empty defaults. An actual change to
    // metadata, attendee options or participants is still a reason to keep the event.
    let defaults = |key: &str, value: &Value| match key {
        "id" | "created" | "updated" | "blobId" | "version" | "isOrigin" => true,
        "isDraft" | "mayInviteSelf" | "mayInviteOthers" | "hideAttendees" => *value == false,
        "metadata" | "privateMetadata" => value.is_null() || value.as_object().is_some_and(Map::is_empty),
        _ => false,
    };
    let comparable = Value::Object(event.iter().filter(|(key, value)|
        planned.get(*key).is_some() || !defaults(key, value)).map(|(key, value)| (key.clone(), value.clone())).collect());
    crate::jmap_compat::comparable(&comparable) == crate::jmap_compat::comparable(planned)
}

fn read_review(path: &std::path::Path, uid: Option<&str>) -> Result<Value, String> {
    read_split(path)?.filter(|pending| uid.is_none_or(|uid| pending["next"]["uid"] == uid))
        .ok_or_else(|| "This split is no longer pending.".into())
}

/// The explicit confirmation carries the server state read before it was shown.
#[derive(Clone, Debug)]
pub(crate) struct FinishSplit {
    path: std::path::PathBuf,
    pending: Value,
    state: String,
    truncate: bool,
    pub summary: String,
}

pub(crate) fn review_finish_split(c: &Client, notice: &SplitNotice) -> Result<FinishSplit, String> {
    review_finish_at(c, &split_journal(c, &notice.id), Some(&notice.uid))
}

fn review_finish_at(c: &Client, path: &std::path::Path, uid: Option<&str>) -> Result<FinishSplit, String> {
    let _lock = lock_splits();
    let pending = read_review(path, uid)?;
    let snapshot = read_split_events(c, &pending)?;
    let original = snapshot.original.ok_or("The original series no longer exists.")?;
    let successor = snapshot.successor.ok_or("The new series no longer exists. Choose Keep original to clear the review.")?;
    if !successor_matches(&pending, &successor) {
        return Err("The new series was changed elsewhere. Choose Keep original to clear the review.".into());
    }

    let mut after = pending["before"].clone();
    calendar::apply_event_patch(&mut after, split_patch(&pending)?);
    let current = split_schedule(&original);
    let truncate = if current == split_schedule(&after) { false }
        else if current == pending["before"] { true }
        else { return Err("The original series changed elsewhere. Its end was left unchanged.".into()); };
    let date = pending["rid"].as_str().and_then(parse_local)
        .map(|at| at.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
    let effect = if truncate { format!("End “{}” before {date}.", split_title(&original)) }
        else { format!("“{}” already ends before {date}.", split_title(&original)) };
    let summary = format!("{effect}\nKeep the new series “{}”.", split_title(&successor));
    Ok(FinishSplit { path: path.into(), pending, state: snapshot.state, truncate, summary })
}

pub(crate) fn confirm_finish_split(c: &Client, review: FinishSplit) -> Result<(), String> {
    let _lock = lock_splits();
    if read_split(&review.path)?.as_ref() != Some(&review.pending) {
        return Err("This split review changed. Open it again.".into());
    }
    if review.truncate {
        truncate_split(c, &review.pending, &review.state)?;
    } else {
        let snapshot = read_split_events(c, &review.pending)?;
        if snapshot.successor.is_none() || snapshot.state != review.state {
            return Err("The calendar changed during review. Open the split review again.".into());
        }
    }
    clear_split(&review.path)
}

pub(crate) fn keep_original_split(c: &Client, notice: &SplitNotice) -> Result<String, String> {
    keep_original_at(c, &split_journal(c, &notice.id), Some(&notice.uid))
}

fn keep_original_at(c: &Client, path: &std::path::Path, uid: Option<&str>) -> Result<String, String> {
    let _lock = lock_splits();
    let pending = read_review(path, uid)?;
    let snapshot = read_split_events(c, &pending)?;
    let mut message = "Split review cleared. The original series was left as it is.";
    if let Some(successor) = snapshot.successor {
        if !successor_removable(&pending, &successor) {
            message = "The new series was changed elsewhere. Both series were left as they are.";
        } else if snapshot.original.as_ref().is_some_and(|original| split_schedule(original) == pending["before"]) {
            let id = successor["id"].as_str().ok_or("The server did not return the successor ID.")?;
            let r = c.call(json!([["CalendarEvent/set", {"accountId":pending["account"], "ifInState":snapshot.state,
                "sendSchedulingMessages":pending["send"], "destroy":[id]}, "s"]]))?;
            if let Some(error) = r[0][1]["notDestroyed"].get(id) { return Err(crate::jmap::set_error(error)); }
            if !r[0][1]["destroyed"].as_array().is_some_and(|ids| ids.iter().any(|value| value == id)) {
                return Err("The server did not confirm removal of the new series.".into());
            }
            message = "Original series kept. The new series was removed.";
        } else {
            message = "The original series changed elsewhere. The new series was kept.";
        }
    }
    clear_split(path)?;
    Ok(message.into())
}

fn split_plan(c: &Client, master: &Value, rid: &str, data: &Map<String, Value>, send: bool, me: &[String]) -> Value {
    split_plan_for(c, master, rid, data, send, me, None)
}

fn split_plan_for(c: &Client, master: &Value, rid: &str, data: &Map<String, Value>, send: bool, me: &[String], on_behalf: Option<&OrganizerOnBehalf>) -> Value {
    let (mut next, dropped) = following_series_for(master, rid, data, me, on_behalf);
    if let Some(ci) = next.get("calendarIds").cloned() { next.insert("calendarIds".into(), calendar::server_calendar_ids(&ci)); }
    let (account, id) = server_ref(c, master["id"].as_str().unwrap_or(""));
    json!({"account": account, "id": id, "rid": rid, "title": master["title"], "before": split_schedule(master),
        "truncate": truncate_patch(master, rid), "next": next, "send": send, "dropped": dropped})
}

const SPLIT_EXTRA: &str = "This occurrence is outside the main repeat rule.";
pub(crate) const SPLIT_EXCLUSION: &str = "Splitting here would change the exclusion rules.";
const SPLIT_COMPLEX: &str = "This and following supports only simple repeat rules.";

fn simple_split_rule(rule: &Value) -> bool {
    let Some(fields) = rule.as_object() else { return false };
    let frequency = rule["frequency"].as_str();
    matches!(frequency, Some("daily" | "weekly" | "monthly" | "yearly"))
        && fields.keys().all(|key| matches!(key.as_str(), "@type" | "frequency" | "interval" | "byDay" | "count" | "until"))
        && fields.get("byDay").is_none_or(|days| days.as_array().is_some_and(|days| {
            // Yearly expansion bounds a plain byDay to DTSTART's month.
            (frequency != Some("yearly") || days.is_empty()) && days.iter().all(|day| {
                day.as_object().is_some_and(|day| day.keys().all(|key| matches!(key.as_str(), "@type" | "day")))
                    && day["day"].as_str().and_then(recurrence::weekday_of).is_some()
            })
        }))
}

pub(crate) fn split_date_refusal(master: &Value, rid: &str) -> Option<&'static str> {
    let Some(at) = parse_local(rid) else { return Some(SPLIT_EXTRA) };
    let Some(start) = master["start"].as_str().and_then(parse_local) else { return Some(SPLIT_EXTRA) };
    let rules = recurrence::rules(master);
    let exclusions = master["excludedRecurrenceRules"].as_array().map_or(&[][..], Vec::as_slice);
    if rules.iter().chain(exclusions).any(|rule| !simple_split_rule(rule)) { return Some(SPLIT_COMPLEX); }
    if !rules.first().is_some_and(|rule| recurrence::has_rule_start(start, &Rule::parse(rule), at)) {
        return Some(SPLIT_EXTRA);
    }
    if master["recurrenceOverrides"][rid]["excluded"] == true
        || exclusions.iter().any(|rule| recurrence::has_exclusion_start(start, &Rule::parse(rule), at)) {
        return Some("This occurrence is excluded from the series.");
    }
    None
}

pub(crate) fn has_exclusion_rules(master: &Value) -> bool {
    master["excludedRecurrenceRules"].as_array().is_some_and(|rules| !rules.is_empty())
}

pub(crate) fn split_edit_refusal(master: &Value, rid: &str, data: &Map<String, Value>) -> Option<&'static str> {
    if color_only(data).is_some() { return Some(COLOR_SCOPE_REFUSAL); }
    if let Some(reason) = split_date_refusal(master, rid) { return Some(reason); }
    let key = rule_key(master);
    let desired = rule_edit(data, key);
    if let Some(rule) = desired.filter(|rule| !rule.is_null()) {
        let simple = if let Some(rules) = rule.as_array() { rules.iter().all(simple_split_rule) } else { simple_split_rule(rule) };
        if !simple { return Some(SPLIT_COMPLEX); }
    }
    if !has_exclusion_rules(master) { return None; }
    if desired.is_some_and(|rule| !recurrence::same_rules(rule, &master[key])) {
        return Some(SPLIT_EXCLUSION);
    }
    split_alignment_refusal(master, rid, data.get("start").and_then(Value::as_str).unwrap_or(rid),
        data.get("timeZone").unwrap_or(&master["timeZone"]).as_str(),
        data.get("showWithoutTime").unwrap_or(&master["showWithoutTime"]) == &json!(true))
}

/// Check the implicit calendar and clock fields an EXRULE takes from DTSTART.
fn split_alignment_refusal(master: &Value, rid: &str, next: &str, zone: Option<&str>, all_day: bool) -> Option<&'static str> {
    use chrono::Datelike;
    if !has_exclusion_rules(master) { return None; }
    let start = master["start"].as_str().and_then(parse_local)?;
    let next_at = parse_local(next)?;
    if next != rid || master["timeZone"].as_str() != zone || (master["showWithoutTime"] == true) != all_day {
        return Some(SPLIT_EXCLUSION);
    }
    let unsafe_anchor = master["excludedRecurrenceRules"].as_array().into_iter().flatten().any(|raw| {
        let rule = Rule::parse(raw);
        if rule.interval > 1 || start.time() != next_at.time() { return true; }
        match rule.freq.as_str() {
            "daily" => false,
            "weekly" => rule.by_day.is_empty() && start.weekday() != next_at.weekday(),
            "monthly" => rule.by_day.is_empty() && start.day() != next_at.day(),
            "yearly" => start.month() != next_at.month() || (rule.by_day.is_empty() && start.day() != next_at.day()),
            _ => true,
        }
    });
    unsafe_anchor.then_some(SPLIT_EXCLUSION)
}

fn fresh_split_source(c: &Client, master: &Value) -> Result<(Value, String), String> {
    let id = master["id"].as_str().ok_or("The original series has no ID.")?;
    let (account, raw_id) = server_ref(c, id);
    let (original, state) = read_split_original(c, &account, &raw_id)?;
    let mut original = original.ok_or("The original series no longer exists.")?;
    original["id"] = json!(id);
    if let Some(ids) = original["calendarIds"].as_object_mut() {
        let primary = c.account_for(calendar::CAL);
        *ids = std::mem::take(ids).into_iter().map(|(id, value)| (calendar::ns(&primary, &account, &id), value)).collect();
    }
    Ok((original, state))
}

/// The scope of a series edit or delete: 0 this occurrence, 1 this and following, 2 all. "This
/// and following" from the first occurrence is all of them.
pub fn effective_scope(master: &Value, rid: &str, choice: i32) -> i32 {
    let first = master["start"].as_str().and_then(parse_local) == parse_local(rid);
    if choice == 1 && first { 2 } else { choice }
}

/// Save an edit of occurrence `rid` of series `master` in `choice`'s scope (blocking). `data` is
/// what the editor built, `occ_start` the occurrence's start as opened.
#[allow(clippy::too_many_arguments)]
pub fn save_scoped(c: &Client, master: &Value, rid: &str, data: &Map<String, Value>, send: bool, choice: i32, occ_start: Option<NaiveDateTime>, me: &[String]) -> Result<usize, String> {
    save_scoped_for(c, master, rid, data, send, choice, occ_start, me, None)
}

#[allow(clippy::too_many_arguments)]
pub fn save_scoped_for(c: &Client, master: &Value, rid: &str, data: &Map<String, Value>, send: bool, choice: i32, occ_start: Option<NaiveDateTime>, me: &[String], on_behalf: Option<&OrganizerOnBehalf>) -> Result<usize, String> {
    if data.is_empty() { return Ok(0); }
    let mid = master["id"].as_str().unwrap_or("").to_string();
    if let Some(color) = color_only(data) {
        let patch = color_patch(master, Some(rid), color, choice)?;
        if !patch.is_empty() { update(c, &mid, patch, false)?; }
        return Ok(0);
    }
    let old_start = occ_start.unwrap_or_else(|| occurrence_of(master, Some(rid)).0);
    let split_source = if choice == 1 {
        if let Some(reason) = split_edit_refusal(master, rid, data) { return Err(reason.into()); }
        let (original, state) = fresh_split_source(c, master)?;
        if let Some(reason) = split_edit_refusal(&original, rid, data) { return Err(reason.into()); }
        if split_schedule(&original) != split_schedule(master) {
            return Err("The original series changed elsewhere. Reopen it before splitting.".into());
        }
        Some((original, state))
    } else { None };
    match effective_scope(master, rid, choice) {
        0 => {
            if let Some(reason) = single_edit_refusal(&occurrence_event(master, rid), data) { return Err(reason.into()); }
            let ov = occurrence_override(master, rid, data);
            update(c, &mid, override_patch(master, rid, ov), send).map(|_| 0)
        }
        1 => {
            let (original, state) = split_source.ok_or("The split has no current series.")?;
            save_split(c, &split_journal(c, &mid), split_plan_for(c, &original, rid, data, send && user_organizes(&original, me), me, on_behalf), &state)
        }
        _ => update(c, &mid, scoped_series_update_for(master, rid, old_start, data, me, on_behalf), send && user_organizes(master, me)).map(|_| 0),
    }
}

/// The same deletion is sent to the server and applied to the displayed snapshot on success.
pub enum Deletion {
    Remove(String),
    Patch(String, Map<String, Value>),
}

impl Deletion {
    pub fn send(self, c: &Client, guests: bool) -> Result<(), String> {
        match self {
            Self::Remove(id) => destroy(c, &id, guests),
            Self::Patch(id, patch) => update(c, &id, patch, guests),
        }
    }

    pub fn apply(&self, events: &mut Vec<Value>) {
        match self {
            Self::Remove(id) => events.retain(|event| event["id"] != *id),
            Self::Patch(id, patch) => {
                if let Some(event) = events.iter_mut().find(|event| event["id"] == *id) {
                    calendar::apply_event_patch(event, patch);
                }
            }
        }
    }
}

pub fn plan_deletion(master: &Value, rid: Option<&str>, choice: i32) -> Result<Deletion, String> {
    let mid = master["id"].as_str().unwrap_or("").to_string();
    let Some(rid) = rid else { return Ok(Deletion::Remove(mid)) };
    if choice == 1 {
        if let Some(reason) = split_date_refusal(master, rid) { return Err(reason.into()); }
    }
    Ok(match effective_scope(master, rid, choice) {
        0 => Deletion::Patch(mid, override_patch(master, rid, json!({"excluded": true}))),
        1 => Deletion::Patch(mid, truncate_patch(master, rid)),
        _ => Deletion::Remove(mid),
    })
}

/// Whether deleting an event tells its guests: the user organizes it and it has guests.
pub fn delete_sends(e: &Value, me: &[String]) -> bool {
    user_organizes(e, me) && e["participants"].as_object().is_some_and(|p| p.len() > 1)
}

// ---------------- quick create ----------------

/// The quick-create popover's line: "Friday, November 20 · 10:00 – 11:00" or "... · All day".
pub fn quick_label(date: NaiveDate, start: NaiveDateTime, end: NaiveDateTime, all_day: bool) -> String {
    let fmt = crate::cal_fmt::DateFmt::current();
    let time = if all_day { "All day".into() } else { fmt.time_range(start, end) };
    format!("{} · {time}", fmt.long_day(date))
}

/// The event the quick-create popover saves.
pub fn quick_event(title: &str, start: NaiveDateTime, end: NaiveDateTime, all_day: bool) -> Value {
    let mut ev = json!({"@type": "Event", "uid": calendar::new_uid(), "title": title.trim(), "start": fmt_local(start),
        "duration": if all_day { "P1D".to_string() } else { duration_string((end - start).num_seconds()) }, "showWithoutTime": all_day,
        "status": "confirmed", "freeBusyStatus": if all_day { "free" } else { "busy" }, "privacy": "public", "useDefaultAlerts": true});
    if !all_day { ev["timeZone"] = json!(crate::platform::local_tz()); }
    ev
}

// ---------------- overlaps (Bulwark 1.21.3 #1685, lib/calendar-overlaps.ts) ----------------

/// A loaded occurrence that takes time, as the overlap warning compares it (local clock).
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub uid: String,
    pub title: String,
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub all_day: bool,
    pub calendar: String,
}

/// The occurrences that can overlap an edited event: events only, without those shown as free,
/// cancelled, or declined by the user (Bulwark findOverlappingEvents).
pub fn overlap_candidates(events: &[Value], occs: &[calendar::Occ], cals: &[Value], me: &[String]) -> Vec<Other> {
    let by_id: HashMap<&str, &Value> = events.iter().filter_map(|e| Some((e["id"].as_str()?, e))).collect();
    occs.iter().filter(|o| o.kind == 0).filter_map(|o| {
        let e = by_id.get(o.base.as_str())?;
        if e["freeBusyStatus"] == "free" || e["status"] == "cancelled" { return None; }
        if calendar::my_rsvp(e, me).is_some_and(|(_, st, _)| st == "declined") { return None; }
        let calendar = cals.iter().find(|c| c["id"] == o.calendar.as_str()).map(calendar_label).unwrap_or_default();
        Some(Other { uid: e["uid"].as_str().unwrap_or("").to_string(), title: o.title.to_string(), start: o.start, end: o.end, all_day: o.all_day, calendar })
    }).collect()
}

/// The form's time on the local clock (an event in another zone is converted).
fn local_wall(t: NaiveDateTime, tz: Option<&str>) -> NaiveDateTime {
    match tz {
        Some(z) if z != crate::platform::local_tz() => {
            let ms = recurrence::zone_to_utc_ms(t, Some(z));
            chrono::DateTime::from_timestamp_millis(ms).map(|u| u.with_timezone(&Local).naive_local()).unwrap_or(t)
        }
        _ => t,
    }
}

/// The occurrences of `others` that share time with the form, first one first. All-day events
/// are compared with all-day events only; ones that only touch don't overlap; the event's own
/// series (`exclude_uid`) never does. A free event overlaps nothing.
pub fn overlaps<'a>(others: &'a [Other], f: &Form, exclude_uid: Option<&str>) -> Vec<&'a Other> {
    if f.freebusy == 1 { return vec![]; }
    let (from, to) = if f.all_day {
        let last = if f.end.date() < f.start.date() { f.start.date() } else { f.end.date() };
        (f.start.date().and_hms_opt(0, 0, 0).unwrap(), (last + Duration::days(1)).and_hms_opt(0, 0, 0).unwrap())
    } else {
        let s = local_wall(f.start, f.tz.as_deref());
        let e = local_wall(f.end, f.tz.as_deref());
        (s, if e < s { s + Duration::hours(1) } else { e })
    };
    let mut found: Vec<&Other> = others.iter().filter(|o| {
        if exclude_uid.is_some_and(|u| !u.is_empty() && o.uid == u) || o.all_day != f.all_day { return false; }
        let until = o.end.max(o.start + Duration::milliseconds(1));
        if from == to { o.start <= from && from < until } else { o.start < to && from < until }
    }).collect();
    found.sort_by_key(|o| o.start);
    found
}

/// The warning's lines: up to three ("Overlaps with Standup (Tue 09:00–09:30, Work)") and
/// "And N more" (Bulwark form.overlap, overlap_plain, overlap_more).
pub fn overlap_lines(found: &[&Other], form_day: NaiveDate, h12: bool) -> Vec<String> {
    let fmt = crate::cal_fmt::DateFmt { h12, ..Default::default() };
    let mut v: Vec<String> = found.iter().take(3).map(|o| {
        let mut details = vec![];
        if !o.all_day {
            let day = if o.start.date() == form_day { String::new() } else { format!("{} ", o.start.format("%a")) };
            details.push(format!("{day}{}\u{2013}{}", fmt.time(o.start), fmt.time(o.end)));
        }
        if !o.calendar.is_empty() { details.push(o.calendar.clone()); }
        let title = if o.title.trim().is_empty() { "(No title)" } else { o.title.as_str() };
        if details.is_empty() { format!("Overlaps with {title}") } else { format!("Overlaps with {title} ({})", details.join(", ")) }
    }).collect();
    if found.len() > 3 { v.push(format!("And {} more", found.len() - 3)); }
    v
}

// ---------------- an event from a message (Bulwark 1.22.0 #1579, lib/event-from-mail.ts) ----------------

/// The message's text in the notes is cut here (Bulwark MAX_DESCRIPTION_CHARS).
pub const MAX_DESCRIPTION_CHARS: usize = 4000;
/// Most guests the event starts with (Bulwark MAX_PARTICIPANTS).
pub const MAX_PARTICIPANTS: usize = 50;

/// What "Create event…" fills in: the title, the notes and the guests. The editor picks the
/// times (the next full hour, the default length) and the calendar; nothing is saved until Save.
#[derive(Clone, Debug, PartialEq)]
pub struct MailDraft {
    pub title: String,
    pub notes: String,
    pub guests: Vec<Person>,
}

/// The message's text: its plain-text body, else its HTML as text, else the preview.
pub fn mail_text(m: &Value) -> String {
    let values = &m["bodyValues"];
    let part_text = |key: &str, want: Option<&str>| -> String {
        m[key].as_array().map(|parts| parts.iter()
            .filter(|p| want.is_none_or(|w| p["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(w))))
            .filter_map(|p| values[p["partId"].as_str()?]["value"].as_str())
            .collect::<Vec<_>>().join("\n")).unwrap_or_default()
    };
    let text = part_text("textBody", Some("text/plain"));
    if !text.trim().is_empty() { return text.trim().to_string(); }
    let html = part_text("htmlBody", None);
    let from_html = if html.is_empty() { String::new() } else { crate::html_to_text(&html).trim().to_string() };
    if !from_html.is_empty() { from_html } else { m["preview"].as_str().unwrap_or("").trim().to_string() }
}

/// The new event of message `m` (Bulwark eventDraftFromEmail): the subject without Re:, Fwd: and
/// the like as its title; the message's text (cut at [`MAX_DESCRIPTION_CHARS`]) and a line that
/// names the message as its notes; the sender and the other recipients, except the user's own
/// addresses `own`, as guests. Bulwark's line links back to the mail in the web app; a desktop
/// app has no such address, so the line gives the message's Message-ID as a `mid:` link
/// (RFC 2392), which mail apps can find the message by, and is left out without one.
pub fn event_draft_from_mail(m: &Value, own: &[String]) -> MailDraft {
    let mut seen: Vec<String> = vec![];
    let mut guests = vec![];
    for key in ["from", "to", "cc"] {
        for person in m[key].as_array().into_iter().flatten() {
            let Some(address) = person["email"].as_str().map(str::trim).filter(|a| !a.is_empty()) else { continue };
            let k = address.to_lowercase();
            if own.iter().any(|o| o.eq_ignore_ascii_case(&k)) || seen.contains(&k) { continue; }
            if seen.len() >= MAX_PARTICIPANTS { break; }
            seen.push(k);
            let name = person["name"].as_str().map(str::trim).filter(|n| !n.is_empty() && *n != address).unwrap_or("");
            guests.push(Person { name: name.to_string(), email: address.to_string() });
        }
    }
    let text = mail_text(m);
    let excerpt = if text.chars().count() > MAX_DESCRIPTION_CHARS {
        format!("{}\u{2026}", text.chars().take(MAX_DESCRIPTION_CHARS).collect::<String>().trim_end())
    } else { text };
    let link = m["messageId"][0].as_str().map(|id| id.trim().trim_start_matches('<').trim_end_matches('>')).filter(|id| !id.is_empty())
        .map(|id| format!("Email: mid:{id}"));
    let notes = [Some(excerpt), link].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    MailDraft { title: crate::reader::strip_subject_prefixes(m["subject"].as_str().unwrap_or("")).trim().to_string(), notes, guests }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: &str, e: &str) -> Person { Person { name: n.into(), email: e.into() } }
    fn dt(s: &str) -> NaiveDateTime { parse_local(s).unwrap() }


    #[test]
    fn ordinary_edit_omits_membership_and_a_move_writes_only_the_two_keys() {
        let mut form = form();
        let event = json!({"id":"X~event","calendarIds":{"X~a":true,"X~keep":true}});
        form.calendar = "X~a".into();
        let (data, _) = build_data(&form, Some(&event), None);
        assert!(!data.keys().any(|k| k.starts_with("calendarIds")));
        form.calendar = "X~new".into();
        let (data, _) = build_data(&form, Some(&event), None);
        let c = Client::fake("https://example.test", "primary", &[calendar::CAL], |calls| {
            let args = &calls[0][1];
            assert_eq!(args["accountId"], "X");
            let patch = args["update"]["event"].as_object().unwrap();
            let ids: Map<_, _> = patch.iter().filter(|(key, _)| key.starts_with("calendarIds"))
                .map(|(key, value)| (key.clone(), value.clone())).collect();
            assert_eq!(Value::Object(ids), json!({"calendarIds/a":null,"calendarIds/new":true}));
            Ok(vec![json!(["CalendarEvent/set",{"updated":{"event":null}},"s"])])
        });
        update(&c, "X~event", data, false).unwrap();
    }

    #[test]
    fn unchanged_split_retains_exclusion_rules_and_explicit_future_dates() {
        let master = json!({"id":"series","uid":"original","start":"2040-02-07T09:00:00","timeZone":"Etc/UTC",
            "recurrenceRule":{"frequency":"weekly"},
            "excludedRecurrenceRules":[{"frequency":"monthly","byDay":[{"day":"mo","nthOfPeriod":1}]}],
            "recurrenceOverrides":{"2040-02-20T09:00:00":{},"2040-02-23T09:00:00":{"duration":"PT2H"}}});
        let rid = "2040-02-14T09:00:00";
        let data = json!({"title":"edited","start":rid,"timeZone":"Etc/UTC"});
        let (next, dropped) = following_series(&master, rid, data.as_object().unwrap(), &[]);
        assert_eq!(dropped, 0);
        assert_eq!(next["excludedRecurrenceRules"], master["excludedRecurrenceRules"]);
        assert_eq!(next["recurrenceOverrides"], master["recurrenceOverrides"]);
        let patch = truncate_patch(&master, rid);
        assert_eq!(patch["recurrenceOverrides/2040-02-20T09:00:00"], Value::Null);
    }

    #[test]
    fn a_lost_create_reply_leaves_a_read_only_review_until_finish_is_confirmed() {
        use std::sync::{Arc, Mutex};
        let master = json!({"id":"original","uid":"first","title":"Original","start":"2040-02-07T09:00:00",
            "calendarIds":{"calendar":true},"recurrenceRule":{"frequency":"weekly"}});
        let dir = std::env::temp_dir().join(format!("mdmail-split-{}", calendar::new_uid()));
        let path = dir.join("split.json");
        let server = Arc::new(Mutex::new((master.clone(), None::<Value>, 0)));
        let shared = server.clone();
        let client = Client::fake("https://example.test", "alice", &[calendar::CAL], move |calls| {
            let mut server = shared.lock().unwrap();
            let call = &calls[0];
            let args = &call[1];
            let body = match call[0].as_str().unwrap() {
                "CalendarEvent/get" if args["ids"][0] == "original" =>
                    json!({"state":server.2.to_string(), "list":[server.0]}),
                "CalendarEvent/get" => json!({"state":server.2.to_string(), "list":[server.1.as_ref().unwrap()]}),
                "CalendarEvent/query" => json!({"ids": if server.1.is_some() {vec!["successor"]} else {vec![]}}),
                "CalendarEvent/set" if !args["create"].is_null() => {
                    assert_eq!(server.2, 0, "the successor is created once");
                    let mut event = args["create"]["e"].clone();
                    event["id"] = json!("successor");
                    event["created"] = json!("2040-01-01T00:00:00Z");
                    event["sequence"] = json!(0);
                    event["links"] = json!({});
                    event["recurrenceRule"]["interval"] = json!(1);
                    server.1 = Some(event);
                    server.2 = 1;
                    return Err("lost create reply".into());
                }
                "CalendarEvent/set" => {
                    assert_eq!(args["ifInState"], "1");
                    assert!(server.1.is_some());
                    calendar::apply_event_patch(&mut server.0, args["update"]["original"].as_object().unwrap());
                    server.2 = 2;
                    json!({"updated":{"original":null}})
                }
                method => panic!("unexpected {method}"),
            };
            Ok(vec![json!([call[0], body, call[2]])])
        });
        let rid = "2040-02-14T09:00:00";
        let data = json!({"start":rid,"title":"Following"});
        let pending = split_plan(&client, &master, rid, data.as_object().unwrap(), false, &[]);
        assert!(save_split(&client, &path, pending, "0").is_err());
        let notices = pending_splits_at(&client, &dir).review;
        assert_eq!(notices.len(), 1);
        assert_eq!((&*notices[0].id, &*notices[0].title, &*notices[0].cutoff), ("original", "Original", "2040-02-14"));
        assert!(notices[0].can_finish);
        assert_eq!(server.lock().unwrap().0, master);
        let review = review_finish_at(&client, &path, Some(&notices[0].uid)).unwrap();
        assert!(review.summary.contains("End “Original” before 2040-02-14 09:00"));
        assert!(review.summary.contains("Keep the new series “Following”"));
        assert_eq!(server.lock().unwrap().0, master);
        confirm_finish_split(&client, review).unwrap();
        assert!(!path.exists());
        let server = server.lock().unwrap();
        assert_eq!(server.2, 2);
        assert_eq!(server.0["recurrenceRule"]["until"], "2040-02-14T08:59:59");
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn keep_original_ignores_stalwart_defaults_but_preserves_added_event_data() {
        let planned = json!({"uid":"next","title":"Following","duration":"PT1H"});
        let pending = json!({"next":planned});
        let mut actual = planned;
        actual["id"] = json!("server-id");
        actual["version"] = json!(1);
        actual["isOrigin"] = json!(true);
        actual["isDraft"] = json!(false);
        actual["mayInviteSelf"] = json!(false);
        actual["hideAttendees"] = json!(false);
        actual["metadata"] = json!({});
        actual["privateMetadata"] = Value::Null;
        assert!(successor_removable(&pending, &actual));
        for (property, value) in [("metadata", json!({"custom":"keep"})),
            ("description", json!("Edited elsewhere")), ("hideAttendees", json!(true))] {
            let mut changed = actual.clone();
            changed[property] = value;
            assert!(!successor_removable(&pending, &changed), "{property}");
        }
    }

    #[test]
    fn a_lost_split_reply_checks_duration_participants_and_overrides() {
        let next = json!({"uid":"next","title":"Following","duration":"PT1H","calendarIds":{"a":true},
            "participants":{"guest":{"email":"guest@example.test"}},
            "recurrenceOverrides":{"2040-02-21T09:00:00":{"excluded":true}}});
        let pending = json!({"next":next});
        let mut actual = next;
        actual["participants"]["guest"]["participationStatus"] = json!("needs-action");
        assert!(successor_matches(&pending, &actual));
        for (key, changed) in [("duration", json!("PT2H")), ("participants", json!({})),
            ("recurrenceOverrides", json!({}))] {
            let mut changed_event = actual.clone();
            changed_event[key] = changed;
            assert!(!successor_matches(&pending, &changed_event), "{key}");
        }
    }

    #[test]
    fn calendar_split_preserves_bytes_and_does_not_reuse_a_temp_file() {
        let dir = std::env::temp_dir().join(format!("mdmail-journal-{}", calendar::new_uid()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("split.json");
        let fixed = path.with_extension("tmp");
        std::fs::write(&fixed, b"busy").unwrap();
        let text = r#"{"v":1,"pending":["ş",true]}"#;
        write_split(&path, &serde_json::from_str(text).unwrap()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
        assert_eq!(std::fs::read(&fixed).ok().as_deref(), Some(b"busy".as_slice()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_definite_split_create_refusal_clears_the_journal() {
        for (kind, clears) in [("stateMismatch", true), ("invalidProperties", true), ("serverPartialFail", false)] {
            let client = Client::fake("https://example.test", "alice", &[calendar::CAL], move |calls| {
                let reply = if kind == "stateMismatch" { json!(["error", {"type": kind}, calls[0][2]]) }
                    else { json!(["CalendarEvent/set", {"notCreated": {"e": {"type": kind}}}, calls[0][2]]) };
                Ok(vec![reply])
            });
            let dir = std::env::temp_dir().join(format!("mdmail-split-{}", calendar::new_uid()));
            let path = dir.join("split.json");
            assert!(save_split(&client, &path, json!({"account": "alice", "next": {"uid": "next"}}), "0").is_err());
            assert_eq!(path.exists(), !clears, "{kind}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn keep_original_only_removes_an_unchanged_successor_and_finish_never_recreates() {
        let original = json!({"id":"first","uid":"original","title":"Series","start":"2040-02-07T09:00:00",
            "recurrenceRule":{"frequency":"weekly"},"calendarIds":{"cal":true}});
        let rid = "2040-02-14T09:00:00";
        let planner = Client::fake("https://example.test", "alice", &[calendar::CAL], |_| panic!("only planning"));
        let data = json!({"start":rid,"title":"Following"});
        for case in ["unchanged", "edited title", "edited rule", "edited exclusions", "edited overrides", "edited calendars", "deleted", "already truncated"] {
            let mut pending = split_plan(&planner, &original, rid, data.as_object().unwrap(), false, &[]);
            let mut successor = pending["next"].clone();
            successor["id"] = json!("next");
            pending["confirmed"] = successor.clone();
            let mut master = original.clone();
            match case {
                "edited title" => successor["title"] = json!("Edited elsewhere"),
                "edited rule" => successor["recurrenceRule"]["interval"] = json!(2),
                "edited exclusions" => successor["excludedRecurrenceRules"] = json!([{"frequency":"weekly"}]),
                "edited overrides" => successor["recurrenceOverrides"] = json!({"2040-02-21T09:00:00":{"excluded":true}}),
                "edited calendars" => successor["calendarIds"]["shared"] = json!(true),
                _ => {}
            }
            if matches!(case, "deleted" | "already truncated") {
                calendar::apply_event_patch(&mut master, pending["truncate"].as_object().unwrap());
            }
            let writes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = writes.clone();
            let client = Client::fake("https://example.test", "alice", &[calendar::CAL], move |calls| {
                let call = &calls[0];
                let args = &call[1];
                let payload = match call[0].as_str().unwrap() {
                    "CalendarEvent/query" => json!({"ids":if case == "deleted" {vec![]} else {vec!["next"]}}),
                    "CalendarEvent/get" if args["ids"][0] == "first" => json!({"state":"s2","list":[master]}),
                    "CalendarEvent/get" => json!({"state":"s2","list":[successor]}),
                    "CalendarEvent/set" => {
                        assert_eq!(case, "unchanged");
                        assert_eq!(args["ifInState"], "s2");
                        assert_eq!(args["destroy"], json!(["next"]));
                        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        json!({"destroyed":["next"]})
                    }
                    method => panic!("unexpected call: {method}"),
                };
                Ok(vec![json!([call[0], payload, call[2]])])
            });
            let dir = std::env::temp_dir().join(format!("mdmail-split-{}", calendar::new_uid()));
            let path = dir.join("split.json");
            write_split(&path, &pending).unwrap();
            let notices = pending_splits_at(&client, &dir).review;
            let notice = &notices[0];
            assert_eq!(notice.can_finish, matches!(case, "unchanged" | "already truncated"), "{case}");
            if !notice.can_finish {
                let expected = if case == "deleted" { "new series no longer exists" } else { "new series was changed elsewhere" };
                assert!(review_finish_at(&client, &path, Some(&notice.uid)).unwrap_err().contains(expected));
            }
            assert!(keep_original_at(&client, &path, Some("a-stale-journal-uid")).is_err());
            assert_eq!(read_split(&path).unwrap(), Some(pending));
            let message = keep_original_at(&client, &path, Some(&notice.uid)).unwrap();
            if case.starts_with("edited") { assert!(message.contains("new series was changed elsewhere")); }
            assert!(!path.exists());
            assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), usize::from(case == "unchanged"));
            std::fs::remove_dir(&dir).unwrap();
        }
    }

    #[test]
    fn rebuilding_participants_keeps_an_attendees_own_fields() {
        let me = vec!["me@example.com".to_string()];
        let existing = json!({"o": {"email": "me@example.com", "roles": {"owner": true}},
            "r": {"email": "room@y.org", "roles": {"attendee": true, "optional": true}, "kind": "resource",
                "participationStatus": "accepted", "participationComment": "Projector booked"}});
        let organizer = Person { name: String::new(), email: "me@example.com".into() };
        let guests = [Person { name: String::new(), email: "room@y.org".into() }, Person { name: String::new(), email: "new@y.org".into() }];
        let map = build_participant_map(&organizer, &guests, Some(&existing), false, &me);
        let room = &map["r"];
        assert_eq!(room["roles"], json!({"attendee": true, "optional": true}));
        assert_eq!(room["kind"], "resource");
        assert_eq!(room["participationComment"], "Projector booked");
        assert_eq!(room["participationStatus"], "accepted");
        let new = map.values().find(|p| p["email"] == "new@y.org").unwrap();
        assert_eq!(new["roles"], json!({"attendee": true}));
        assert_eq!(new["kind"], "individual");
    }

    #[test]
    fn subdaily_rules_cannot_split() {
        for frequency in ["hourly", "minutely", "secondly"] {
            let master = json!({"start":"2040-02-07T09:00:00", "recurrenceRule":{"frequency":frequency}});
            assert_eq!(split_date_refusal(&master, "2040-02-07T10:00:00"), Some(SPLIT_COMPLEX));
        }
        for frequency in ["daily", "weekly", "monthly", "yearly"] {
            assert!(simple_split_rule(&json!({"frequency":frequency,"interval":2,"count":6})));
            let by_day = json!({"frequency":frequency,"byDay":[{"day":"tu"}]});
            assert_eq!(simple_split_rule(&by_day), frequency != "yearly");
        }
    }

    #[test]
    fn complex_rules_and_new_exclusions_cannot_create_a_successor() {
        let rid = "2040-02-14T09:00:00";
        let master = json!({"id":"original","uid":"first","start":"2040-02-07T09:00:00",
            "calendarIds":{"calendar":true},"recurrenceRule":{"frequency":"weekly","byDay":[{"day":"tu"}]}});
        let data = json!({"start":rid});
        let data = data.as_object().unwrap();
        assert!(split_edit_refusal(&master, rid, data).is_none());
        for key in ["byHour", "byMinute", "bySetPosition", "byMonthDay", "byYearDay", "byWeekNo", "byMonth"] {
            let mut complex = master.clone();
            complex["recurrenceRule"][key] = json!([1]);
            assert_eq!(split_edit_refusal(&complex, rid, data), Some(SPLIT_COMPLEX), "{key}");
        }
        let mut complex = master.clone();
        complex["recurrenceRule"]["byDay"][0]["nthOfPeriod"] = json!(1);
        assert_eq!(split_edit_refusal(&complex, rid, data), Some(SPLIT_COMPLEX));
        for by_rule in [false, true] {
            let mut changed = master.clone();
            if by_rule { changed["excludedRecurrenceRules"] = json!([{"frequency":"weekly","byDay":[{"day":"tu"}]}]); }
            else { changed["recurrenceOverrides"] = json!({rid:{"excluded":true}}); }
            let c = Client::fake("https://example.test", "alice", &[calendar::CAL], move |calls| {
                assert_eq!(calls[0][0], "CalendarEvent/get", "the excluded split cannot write");
                Ok(vec![json!(["CalendarEvent/get",{"state":"s1","list":[changed]},"g"])])
            });
            assert!(save_scoped(&c, &master, rid, data, false, 1, None, &[]).unwrap_err().contains("excluded"));
        }
    }

    #[test]
    fn bonus_occurrences_and_reanchored_exclusions_refuse_splits_before_writing() {
        let mut master = json!({"id":"series","uid":"original","start":"2040-02-06T09:00:00",
            "recurrenceRule":{"frequency":"weekly"},"recurrenceOverrides":{"2040-02-08T09:00:00":{}}});
        let c = Client::fake("https://example.test", "alice", &[calendar::CAL], |_| panic!("a refused split cannot send a request"));
        let refused = |master: &Value, rid| {
            let data = json!({"start":rid});
            save_scoped(&c, master, rid, data.as_object().unwrap(), false, 1, None, &[]).unwrap_err()
        };
        assert_eq!(refused(&master, "2040-02-08T09:00:00"), SPLIT_EXTRA);
        master["excludedRecurrenceRules"] = json!([{"frequency":"daily","interval":2}]);
        assert_eq!(refused(&master, "2040-02-13T09:00:00"), SPLIT_EXCLUSION);
        master["excludedRecurrenceRules"] = json!([{"frequency":"monthly"}]);
        assert_eq!(refused(&master, "2040-02-13T09:00:00"), SPLIT_EXCLUSION);
        master["excludedRecurrenceRules"] = json!([{"frequency":"monthly","byDay":[{"day":"fr"}]}]);
        assert!(split_edit_refusal(&master, "2040-02-13T09:00:00", &Map::new()).is_none());
    }

    #[test]
    #[ignore = "uses the local Stalwart fixture"]
    fn live_calendar_datasafe_restores_alice_and_bob() {
        let alice = std::sync::Arc::new(crate::live_stalwart::connect("alice@barbican.test", "alice-pw-1234"));
        let bob = crate::live_stalwart::connect("bob@barbican.test", "bob-pw-1234");
        let account = alice.account_for(calendar::CAL);
        let snapshot = |c: &Client| {
            let all = calendar::fetch_all(c).unwrap();
            let ids = |items: Vec<Value>| items.iter().filter_map(|item| item["id"].as_str().map(String::from))
                .collect::<std::collections::BTreeSet<_>>();
            (ids(all.cals), ids(all.events))
        };
        let before = (snapshot(&alice), snapshot(&bob));
        let tag = calendar::new_uid();
        let dir = std::env::temp_dir().join(format!("mdmail-live-split-{tag}"));
        let path = dir.join("finish.json");
        let keep_path = dir.join("keep.json");
        let catalog = alice.call(json!([["Calendar/set", {"accountId":account, "create":{
            "a":{"name":format!("Data safety A {tag}")}, "b":{"name":format!("Data safety B {tag}")}
        }}, "c"]])).unwrap();
        let made = &catalog[0][1]["created"];
        let calendars: Vec<_> = ["a", "b"].iter().filter_map(|id| made[*id]["id"].as_str()).collect();
        let check = (|| -> Result<(Value, Value, Value), String> {
            let [a, b] = calendars.as_slice() else { return Err("The server did not create both fixture calendars.".into()); };
            let rid = "2040-02-14T09:00:00";
            let event = json!({"@type":"Event","uid":tag,"title":"Original","start":"2040-02-07T09:00:00",
                "timeZone":"Etc/UTC","duration":"PT1H","calendarIds":{(*a):true},"recurrenceRule":{"frequency":"weekly"},
                "recurrenceOverrides":{"2040-02-16T09:00:00":{},"2040-02-21T09:00:00":{"excluded":true}},
                "excludedRecurrenceRules":[{"frequency":"weekly","byDay":[{"day":"mo"}]}]});
            let original = create(&alice, &account, event.clone(), false)?;
            let read = |id: &str| read_split_original(&alice, &account, id)?.0.ok_or("Fixture event is missing.".to_string());
            let opened = read(&original)?;
            let linked = crate::cal_extra::import_events(&alice, b, vec![event.clone()], true)?;
            if linked.linked != 1 { return Err(crate::cal_extra::import_summary(&linked)); }

            // The editor opened against one calendar. A second link made before Save survives.
            let data = {
                let mut form = form();
                form.calendar = a.to_string();
                form.title = "Edited after linking".into();
                form.start = dt("2040-02-07T09:00:00");
                form.end = dt("2040-02-07T10:00:00");
                form.tz = Some("Etc/UTC".into());
                form.repeat = 2;
                build_data(&form, Some(&opened), None).0
            };
            update(&alice, &original, data, false)?;
            let master = read(&original)?;
            if master["calendarIds"] != json!({(*a):true,(*b):true}) || master["title"] != "Edited after linking" {
                return Err("The ordinary event edit lost a calendar link.".into());
            }

            let data = json!({"start":rid,"title":"Following","timeZone":"Etc/UTC"});
            let source = alice.clone();
            let lost_create = Client::fake(&crate::live_stalwart::url(), &account, &[calendar::CAL], move |calls| {
                let result = source.request(calls.clone())?;
                if calls[0][0] == "CalendarEvent/set" && calls[0][1].get("create").is_some()
                    && result[0][1]["created"]["e"]["id"].is_string() {
                    return Err("simulated loss of the create reply".into());
                }
                Ok(result)
            });
            let interrupt = |original: &str, path: &std::path::Path| -> Result<Value, String> {
                let (master, state) = read_split_original(&alice, &account, original)?;
                let master = master.ok_or("Missing original fixture.")?;
                let pending = split_plan(&alice, &master, rid, data.as_object().unwrap(), false, &[]);
                let result = save_split(&lost_create, path, pending, &state);
                if result != Err("simulated loss of the create reply".into()) {
                    return Err(format!("Expected the fake client to interrupt a confirmed create: {result:?}"));
                }
                let journal = read_split(path)?.ok_or("The interrupted split lost its journal.")?;
                assert!(journal.get("confirmed").is_none());
                let successor = read_split_events(&alice, &journal)?.successor.ok_or("The successor was not found.")?;
                let added = successor.as_object().unwrap().keys()
                    .filter(|key| journal["next"].get(*key).is_none()).collect::<Vec<_>>();
                eprintln!("Stalwart added calendar successor properties: {added:?}");
                if !pending_splits_at(&alice, &dir).review.iter().any(|notice| notice.id == original && notice.can_finish) || read(original)? != master {
                    return Err("The original changed or the intended successor could not be confirmed.".into());
                }
                Ok(successor)
            };

            let next = interrupt(&original, &path)?;
            let plan = review_finish_at(&alice, &path, None)?;
            if !plan.summary.contains("before 2040-02-14 09:00") || read(&original)? != master {
                return Err("The confirmation did not describe the original end without changing it.".into());
            }
            confirm_finish_split(&alice, plan)?;
            let next_id = next["id"].as_str().ok_or("Missing successor ID.")?;
            let successors = crate::cal_extra::lookup_uids(&alice, &account, &[next["uid"].as_str().unwrap()])?;
            if successors.len() != 1 || successors[0].1 != next_id {
                return Err("Finish split did not retain exactly one successor.".into());
            }

            let mut keep_event = event.clone();
            keep_event["uid"] = json!(format!("{tag}-keep"));
            let keep = create(&alice, &account, keep_event, false)?;
            let intact = read(&keep)?;
            let removed = interrupt(&keep, &keep_path)?;
            let message = keep_original_at(&alice, &keep_path, None)?;
            if !message.contains("new series was removed") || read(&keep)? != intact
                || !crate::cal_extra::lookup_uids(&alice, &account, &[removed["uid"].as_str().unwrap()])?.is_empty() {
                return Err("Keep original did not retain the original and remove its unchanged successor.".into());
            }
            Ok((read(&original)?, read(next_id)?, event["excludedRecurrenceRules"].clone()))
        })();
        let cleanup = alice.call(json!([["Calendar/set", {"accountId":account, "destroy":calendars,"onDestroyRemoveEvents":true}, "d"]]));
        for file in [&path, &keep_path] {
            if file.exists() { std::fs::remove_file(file).unwrap(); }
        }
        if dir.exists() { std::fs::remove_dir(&dir).unwrap(); }
        assert_eq!((snapshot(&alice), snapshot(&bob)), before, "both accounts restored to their original calendar and event IDs");
        assert_eq!(cleanup.unwrap()[0][1]["destroyed"].as_array().map(Vec::len), Some(2));
        let (original, next, exclusions) = check.unwrap();
        assert_eq!(original["recurrenceRule"]["until"], "2040-02-14T08:59:59");
        assert_eq!(next["calendarIds"].as_object().unwrap().len(), 2);
        assert!(next["recurrenceOverrides"]["2040-02-16T09:00:00"].is_object());
        assert_eq!(next["recurrenceOverrides"]["2040-02-21T09:00:00"]["excluded"], true);
        assert_eq!(next["excludedRecurrenceRules"], exclusions);
        eprintln!("Alice Finish split and Keep original passed after fake client interruptions. Alice and Bob fixture IDs restored.");
    }

    fn form() -> Form {
        Form { title: " Review ".into(), description: "".into(), location: "".into(), link: "".into(), start: dt("2026-11-20T10:00:00"), end: dt("2026-11-20T11:30:00"),
            all_day: false, tz: Some("Europe/Berlin".into()), copied_hidden_timing: None, calendar: "a".into(), repeat: 0, custom: None, use_default_alerts: true, default_alerts: None,
            rows: vec![], kept: Map::new(), reserved_alert_ids: vec![], attendees: vec![], send: true, organizer: true, freebusy: 0, privacy: Some(0), color: None, links: Map::new(), status: 0,
            me: vec!["me@x.org".into()], organizer_on_behalf: None }
    }

    #[test]
    fn new_event_data() {
        let (d, send) = build_data(&form(), None, None);
        assert_eq!(d["title"], "Review");
        assert_eq!(d["start"], "2026-11-20T10:00:00");
        assert_eq!(d["duration"], "PT1H30M");
        assert_eq!(d["timeZone"], "Europe/Berlin");
        assert_eq!(d["status"], "confirmed");
        assert_eq!(d["useDefaultAlerts"], true);
        assert!(d.get("alerts").is_none() && d.get("participants").is_none() && d.get("description").is_none());
        assert!(d["uid"].as_str().unwrap().len() >= 32);
        assert!(!send);
        // an end before the start becomes an hour
        let mut f = form();
        f.end = dt("2026-11-20T09:00:00");
        assert_eq!(build_data(&f, None, None).0["duration"], "PT1H");
        // all day over three days
        let mut f = form();
        f.all_day = true;
        f.end = dt("2026-11-22T00:00:00");
        let (d, _) = build_data(&f, None, None);
        assert_eq!(d["duration"], "P3D");
        assert_eq!(d["start"], "2026-11-20T00:00:00");
        assert!(d["timeZone"].is_null());
    }

    #[test]
    fn dst_aware_duration() {
        // Europe/Berlin leaves DST on 2026-10-25 at 03:00: 01:00 -> 04:00 wall is 4 real hours
        let mut f = form();
        f.start = dt("2026-10-25T01:00:00");
        f.end = dt("2026-10-25T04:00:00");
        assert_eq!(build_data(&f, None, None).0["duration"], "PT4H");
    }

    #[test]
    fn pr41_reopening_an_event_across_a_dst_fold_displays_the_actual_end() {
        let event = json!({"id":"e", "start":"2026-10-25T01:00:00", "duration":"PT4H", "timeZone":"Europe/Berlin"});
        let (start, end, _) = occurrence_of(&event, None);
        assert_eq!(end, dt("2026-10-25T04:00:00"));
        let (occ, _) = recurrence::occurrences_for_reminders(&event, start, end + Duration::hours(1));
        assert_eq!(occ[0].end, end);
        let mut f = form();
        f.start = start;
        f.end = end;
        assert_eq!(build_data(&f, None, None).0["duration"], "PT4H");

        let ambiguous = json!({"id":"e", "start":"2026-10-25T01:45:00", "duration":"PT1H30M", "timeZone":"Europe/Berlin"});
        let occurrence = recurrence::occurrence_at(&ambiguous, None).unwrap();
        assert_eq!(occurrence.end, dt("2026-10-25T02:15:00"));
        let (first, last) = occurrence.utc_span.unwrap();
        assert_eq!(last - first, 90 * 60_000);
        let mut ed = crate::ui::calendar_editor::Editor::edit(ambiguous.clone(), "e".into(), None, &[], vec![]);
        ed.set_title("New title");
        assert_eq!(Value::Object(build_data(&ed.form(), Some(&ambiguous), None).0), json!({"title":"New title"}));
    }

    #[test]
    fn pr41_an_exception_moved_by_months_keeps_its_effective_fields() {
        let rid = "2026-10-25T09:00:00";
        let event = json!({"start":rid, "duration":"PT1H", "timeZone":"UTC", "recurrenceRules":[{"frequency":"weekly"}],
            "recurrenceOverrides":{(rid):{"start":"2027-03-01T11:00:00", "duration":"PT3H", "title":"Moved"}}});
        let (start, end, patch) = occurrence_of(&event, Some(rid));
        assert_eq!((start, end), (dt("2027-03-01T11:00:00"), dt("2027-03-01T14:00:00")));
        assert_eq!(patch.unwrap()["title"], "Moved");
    }

    #[test]
    fn pr41_on_an_unrelated_edit_no_baseline_fields_are_rewritten() {
        let e = json!({"id":"e", "title":"Review", "description":"Before", "calendarIds":{"a":true},
            "start":"2026-11-20T10:00:17", "duration":"PT1H30M", "timeZone":"Europe/Berlin",
            "recurrenceRules":[{"frequency":"weekly"},{"frequency":"monthly"}],"useDefaultAlerts":true,
            "organizerCalendarAddress":"mailto:me@example.test", "participants":{"o":{"email":"me@example.test","roles":{"owner":true}},"a":{"email":"a@example.test","roles":{"attendee":true}}}});
        let mut ed = crate::ui::calendar_editor::Editor::edit(e.clone(), "e".into(), None, &[], vec!["me@example.test".into()]);
        ed.set_notes("After");
        let (data, _) = build_data(&ed.form(), Some(&e), None);
        assert_eq!(Value::Object(data), json!({"description":"After"}));
    }

    #[test]
    fn pr41_occurrence_scope_refuses_series_only_calendar_and_repeat_changes() {
        let e = json!({"calendarIds":{"a":true}});
        for patch in [calendar_move_patch("a", "b"), json!({"recurrenceRules":null}).as_object().unwrap().clone(),
            json!({"organizerCalendarAddress":"mailto:me@example.test"}).as_object().unwrap().clone()] {
            assert!(single_edit_refusal(&e, &patch).is_some());
        }
    }

    #[test]
    fn pr41_links_patch_changes_only_edited_ids() {
        let e = json!({"title":"Review", "start":"2026-11-20T10:00:00", "duration":"PT1H30M", "timeZone":"Europe/Berlin",
            "links":{"a/~":{"href":"https://example.test/old","rel":"enclosure"},"icon":{"href":"https://example.test/icon","rel":"icon"}}});
        let mut f = form();
        f.links = e["links"].as_object().unwrap().clone();
        f.links.remove("a/~");
        add_link_attachment(&mut f.links, "https://example.test/new").unwrap();
        let (data, _) = build_data(&f, Some(&e), None);
        assert_eq!(data.get("links/a~1~0"), Some(&Value::Null));
        assert!(data.contains_key("links/attachment1") && !data.contains_key("links"));
        let mut live = e;
        live["links"]["added-elsewhere"] = json!({"href":"https://example.test/other"});
        calendar::apply_event_patch(&mut live, &data);
        assert!(live["links"]["added-elsewhere"].is_object() && live["links"]["icon"].is_object());
    }

    #[test]
    fn pr41_editor_shows_the_current_default_reminders() {
        let e = json!({"calendarIds":{"a":true},"useDefaultAlerts":true,"alerts":{"old":{"x":1}}});
        let c = json!({"id":"a","defaultAlertsWithTime":{"current":{"x":2}}});
        assert_eq!(editor_defaults(Some(&e), Some(&c), "a", false), Some(c["defaultAlertsWithTime"].clone()));
    }

    #[test]
    fn guests_rules_alerts_location() {
        let mut f = form();
        f.attendees = vec![p("Ann", "ann@x.org"), p("", "ANN@x.org"), p("", "bob@y.org")];
        f.repeat = 5;
        f.custom = Some(Rule::parse(&json!({"frequency": "weekly", "interval": 2, "byDay": [{"day": "fr"}]})));
        f.use_default_alerts = false;
        f.rows = vec![EdRow { row: reminders::Row { value: 15, unit: 1, action: 0 }, source: None }];
        f.link = "https://meet.example/abc".into();
        f.description = "Agenda".into();
        let (d, send) = build_data(&f, None, None);
        assert!(send);
        let ps = d["participants"].as_object().unwrap();
        assert_eq!(ps.len(), 3);
        let org = ps.values().find(|p| p["roles"]["owner"] == true).unwrap();
        assert_eq!(org["email"], "me@x.org");
        assert_eq!(org["participationStatus"], "accepted");
        assert!(org.get("name").is_none());
        assert_eq!(d["organizerCalendarAddress"], "mailto:me@x.org");
        assert_eq!(d["recurrenceRules"][0]["interval"], 2);
        assert_eq!(d["useDefaultAlerts"], false);
        assert_eq!(d["alerts"].as_object().unwrap().values().next().unwrap()["trigger"]["offset"], "-PT15M");
        assert_eq!(d["virtualLocations"]["vl1"]["uri"], "https://meet.example/abc");
        assert_eq!(d["description"], "Agenda");
    }

    #[test]
    fn edits_keep_ids_answers_and_unchanged_fields() {
        let ev = json!({"id": "e", "title": "Review", "start": "2026-11-20T10:00:00", "duration": "PT1H30M", "timeZone": "Europe/Berlin",
            "freeBusyStatus": "busy", "privacy": "public", "organizerCalendarAddress": "mailto:me@x.org", "useDefaultAlerts": true,
            "locations": {"loc": {"@type": "Location", "name": "Room 1", "coordinates": "geo:1,2"}},
            "participants": {"o": {"email": "me@x.org", "roles": {"owner": true}, "participationStatus": "accepted"},
                "p1": {"email": "ann@x.org", "roles": {"attendee": true}, "participationStatus": "accepted"}}});
        let mut f = form();
        f.attendees = vec![p("", "ann@x.org")];
        f.location = "Room 2".into();
        let (d, _) = build_data(&f, Some(&ev), None);
        // An unrelated edit leaves the server's participants, ids and replies untouched.
        assert!(!d.contains_key("participants"));
        assert_eq!(d["locations"]["loc"]["name"], "Room 2");
        assert_eq!(d["locations"]["loc"]["coordinates"], "geo:1,2");
        assert!(d.get("freeBusyStatus").is_none() && d.get("status").is_none() && d.get("uid").is_none());
        assert!(d.get("organizerCalendarAddress").is_none());
        // moved by the organizer: asked again
        let mut f2 = f.clone();
        f2.start = dt("2026-11-21T10:00:00");
        f2.end = dt("2026-11-21T11:30:00");
        let (d, _) = build_data(&f2, Some(&ev), None);
        assert_eq!(d["participants"]["p1"]["participationStatus"], "needs-action");
        // guests all removed: participants and organizer cleared
        let mut f3 = form();
        f3.location = "Room 1".into();
        let (d, _) = build_data(&f3, Some(&ev), None);
        assert!(d["participants"].is_null() && d["organizerCalendarAddress"].is_null());
        assert!(d.get("locations").is_none());
        // a repeat removed takes the overrides along
        let mut series = ev.clone();
        series["recurrenceRules"] = json!([{"frequency": "daily"}]);
        series["recurrenceOverrides"] = json!({"2026-11-21T10:00:00": {"excluded": true}});
        let (d, _) = build_data(&f3, Some(&series), None);
        assert!(d["recurrenceRules"].is_null() && d["recurrenceOverrides"].is_null());
    }

    #[test]
    fn organizer_detection() {
        let me = vec!["me@x.org".to_string()];
        assert!(user_organizes(&json!({}), &me));
        assert!(user_organizes(&json!({"participants": {"a": {"email": "ME@x.org", "roles": {"owner": true}}}}), &me));
        assert!(!user_organizes(&json!({"organizerCalendarAddress": "mailto:boss@y.org"}), &me));
        assert!(user_organizes(&json!({"organizerCalendarAddress": "mailto:boss@y.org", "isOrigin": true}), &me));
        let e = json!({"participants": {"a": {"calendarAddress": "mailto:boss@y.org", "roles": {"owner": true}, "name": "Boss"}, "b": {"email": "ann@x.org"}, "c": {"email": "ANN@x.org"}}});
        assert_eq!(event_organizer(&e), Some(p("Boss", "boss@y.org")));
        assert_eq!(attendees_of(&e), vec![p("", "ann@x.org")]);
        let again = asked_again(&json!({"o": {"email": "boss@y.org", "roles": {"owner": true}, "participationStatus": "accepted"},
            "m": {"email": "me@x.org", "participationStatus": "accepted"}, "a": {"email": "ann@x.org", "participationStatus": "declined"}}), &me);
        assert_eq!(again["o"]["participationStatus"], "accepted");
        assert_eq!(again["m"]["participationStatus"], "accepted");
        assert_eq!(again["a"]["participationStatus"], "needs-action");
    }

    #[test]
    fn scope_patches() {
        let master = json!({"id": "s", "title": "Stand-up", "start": "2026-11-02T09:00:00", "duration": "PT15M", "timeZone": "UTC",
            "recurrenceRules": [{"frequency": "daily", "count": 10}], "uid": "u1",
            "participants": {"o": {"email": "me@x.org", "roles": {"owner": true}, "participationStatus": "accepted"}, "a": {"email": "ann@x.org", "participationStatus": "accepted"}}});
        let mut data = Map::new();
        data.insert("title".into(), json!("Stand-up (moved)"));
        data.insert("duration".into(), json!("PT15M"));
        // this occurrence: an override under its recurrence id, the whole map when there is none
        let mut moved = data.clone();
        moved.insert("start".into(), json!("2026-11-04T10:00:00"));
        let ov = occurrence_override(&master, "2026-11-04T09:00:00", &moved);
        assert_eq!(ov["title"], "Stand-up (moved)");
        assert_eq!(ov["start"], "2026-11-04T10:00:00");
        assert!(ov.get("duration").is_none());
        let p = override_patch(&master, "2026-11-04T09:00:00", ov.clone());
        assert!(p["recurrenceOverrides"]["2026-11-04T09:00:00"].is_object());
        let mut with = master.clone();
        with["recurrenceOverrides"] = json!({"2026-11-03T09:00:00": {"excluded": true}});
        assert!(override_patch(&with, "2026-11-04T09:00:00", ov).contains_key("recurrenceOverrides/2026-11-04T09:00:00"));
        // following: the series ends a second before, overrides from there on go
        let mut with2 = master.clone();
        with2["recurrenceOverrides"] = json!({"2026-11-03T09:00:00": {"title": "x"}, "2026-11-06T09:00:00": {"excluded": true}});
        let t = truncate_patch(&with2, "2026-11-05T09:00:00");
        assert_eq!(t["recurrenceRules"][0]["until"], "2026-11-05T08:59:59");
        assert!(t["recurrenceRules"][0].get("count").is_none());
        assert!(t.contains_key("recurrenceOverrides/2026-11-06T09:00:00") && !t.contains_key("recurrenceOverrides/2026-11-03T09:00:00"));
        let (n, _) = following_series(&master, "2026-11-05T09:00:00", &data, &["me@x.org".into()]);
        assert_eq!(n["recurrenceRules"][0]["count"], 7);
        assert_eq!(n["title"], "Stand-up (moved)");
        assert_ne!(n["uid"], "u1");
        assert_eq!(n["participants"]["a"]["participationStatus"], "needs-action");
        assert_eq!(n["start"], "2026-11-05T09:00:00");
        // all: the series moves as far as the occurrence did; an untouched repeat stays out
        let mut d2 = data.clone();
        d2.insert("start".into(), json!("2026-11-04T09:30:00"));
        d2.insert("recurrenceRules".into(), json!([{"frequency": "daily", "count": 10, "interval": 1}]));
        let s = series_update(&master, dt("2026-11-04T09:00:00"), &d2);
        assert_eq!(s["start"], "2026-11-02T09:30:00");
        assert!(s.get("recurrenceRules").is_none());
    }

    #[test]
    fn jscalendar_2_editor_and_split_preserve_the_singular_rule() {
        let simple = json!({"recurrenceRule":{"frequency":"weekly"}});
        assert_eq!(repeat_choice(&simple).0, 2);
        let master = json!({"id":"e", "title":"Weekly", "start":"2026-12-01T09:00:00", "duration":"PT1H",
            "recurrenceRule":{"frequency":"weekly", "count":4}});
        let (repeat, rule) = repeat_choice(&master);
        assert_eq!(repeat, 5);
        assert_eq!(rule.as_ref().unwrap().count, Some(4));
        let split = "2026-12-08T09:00:00";
        let truncated = truncate_patch(&master, split);
        assert_eq!(truncated["recurrenceRule"]["until"], "2026-12-08T08:59:59");
        assert!(truncated.get("recurrenceRules").is_none());
        let mut edit = form();
        edit.repeat = repeat;
        edit.custom = rule;
        let (data, _) = build_data(&edit, Some(&master), None);
        assert!(data.get("recurrenceRule").is_none() && data.get("recurrenceRules").is_none());
        let (following, _) = following_series(&master, split, &data, &[]);
        assert_eq!(following["recurrenceRule"]["count"], 3);
        assert!(following.get("recurrenceRules").is_none());
        edit.repeat = 0;
        let (data, _) = build_data(&edit, Some(&master), None);
        assert!(data["recurrenceRule"].is_null());
    }

    #[test]
    fn a_split_keeps_future_cancellations_and_overrides_when_the_rule_is_unchanged() {
        let master = json!({"start":"2026-12-01T09:00:00", "duration":"PT1H", "recurrenceRule":{"frequency":"weekly"},
            "recurrenceOverrides": {
                "2026-12-08T09:00:00":{"excluded":true},
                "2026-12-15T09:00:00":{"title":"Split instance"},
                "2026-12-22T09:00:00":{"excluded":true},
                "2026-12-29T09:00:00":{"title":"Future override"}
            }});
        let split = "2026-12-15T09:00:00";
        let patch = truncate_patch(&master, split);
        assert!(!patch.contains_key("recurrenceOverrides/2026-12-08T09:00:00"));
        for date in [split, "2026-12-22T09:00:00", "2026-12-29T09:00:00"] {
            assert_eq!(patch.get(&format!("recurrenceOverrides/{date}")), Some(&Value::Null));
        }
        let mut edit = json!({"title":"Edited successor", "start":"2026-12-15T10:00:00", "recurrenceRule":{"frequency":"weekly"}});
        let (next, dropped) = following_series(&master, split, edit.as_object().unwrap(), &[]);
        let next = Value::Object(next);
        assert_eq!(dropped, 0);
        assert_eq!(next["title"], "Edited successor");
        assert_eq!(next["recurrenceOverrides"], json!({
            "2026-12-22T10:00:00":{"excluded":true}, "2026-12-29T10:00:00":{"title":"Future override"}
        }));
        let from = parse_local("2026-12-15T00:00:00").unwrap();
        let to = parse_local("2027-01-01T00:00:00").unwrap();
        let occurrences = recurrence::occurrences(&next, from, to);
        assert_eq!(occurrences.iter().map(|o| fmt_local(o.start)).collect::<Vec<_>>(), ["2026-12-15T10:00:00", "2026-12-29T10:00:00"]);
        edit["recurrenceRule"]["frequency"] = json!("daily");
        let (next, dropped) = following_series(&master, split, edit.as_object().unwrap(), &[]);
        assert!(!next.contains_key("recurrenceOverrides"));
        assert_eq!(next["title"], "Edited successor");
        assert_eq!(dropped, 2);
    }

    #[test]
    fn weekly_split_keeps_the_extra_guest_on_the_split_occurrence_only() {
        let split = "2026-12-15T09:00:00";
        let first = "2026-12-15T10:00:00";
        let extra = json!({"@type":"Participant","email":"guest@example.test","participationStatus":"accepted"});
        let override_ = json!({"participants/extra": extra,"description":"Exception notes","duration":"PT2H"});
        let master = json!({"start":"2026-12-01T09:00:00","duration":"PT1H","recurrenceRule":{"frequency":"weekly"},
            "participants":{"regular":{"email":"regular@example.test"}},
            "recurrenceOverrides":{split: override_,"2026-12-22T09:00:00":{"title":"Future exception"}}});
        let data = json!({"start":first,"duration":"PT45M","description":"New series notes","recurrenceRule":{"frequency":"weekly"}});
        let (next, dropped) = following_series(&master, split, data.as_object().unwrap(), &[]);
        assert_eq!(dropped, 0);
        assert_eq!(next["recurrenceOverrides"][first], json!({"participants/extra": extra}));
        assert_eq!(next["duration"], "PT45M");
        assert_eq!(next["description"], "New series notes");
        assert_eq!(next["recurrenceOverrides"]["2026-12-22T10:00:00"]["title"], "Future exception");
        assert_eq!(next["participants"], master["participants"]);
        assert_eq!(truncate_patch(&master, split)[&format!("recurrenceOverrides/{split}")], Value::Null);

        let data = json!({"start":first,"duration":"PT45M","description":"New series notes","recurrenceRule":{"frequency":"daily"}});
        let (next, dropped) = following_series(&master, split, data.as_object().unwrap(), &[]);
        assert_eq!(dropped, 1);
        assert_eq!(next["recurrenceOverrides"], json!({first:{"participants/extra":extra}}));
    }

    #[test]
    fn the_edited_title_and_start_replace_the_split_occurrences_old_override() {
        let split = "2026-12-15T09:00:00";
        let master = json!({"title":"Old series","start":"2026-12-01T09:00:00","duration":"PT1H",
            "recurrenceRule":{"frequency":"weekly"},"recurrenceOverrides":{
                split: {"title":"Old override","start":"2026-12-15T11:00:00","duration":"PT4H"},
                "2026-12-22T09:00:00":{"title":"Other override"}
            }});
        let edit = json!({"title":"New series","start":"2026-12-15T10:00:00","duration":"PT30M"});
        let (next, _) = following_series(&master, split, edit.as_object().unwrap(), &[]);
        assert_eq!(next["title"], "New series");
        assert_eq!(next["start"], "2026-12-15T10:00:00");
        assert_eq!(next["duration"], "PT30M");
        assert_eq!(next["recurrenceOverrides"], json!({"2026-12-22T10:00:00":{"title":"Other override"}}));
    }

    #[test]
    fn moving_a_split_keeps_matching_exception_dates_and_counts_lost_dates() {
        let mut master = json!({"start":"2026-12-07T09:00:00", "duration":"PT1H",
            "recurrenceRule":{"frequency":"weekly", "byDay":[{"day":"mo"}]},
            "recurrenceOverrides": {
                "2026-12-21T09:00:00":{"excluded":true},
                "2026-12-28T09:00:00":{"title":"Monday override"},
                "2026-12-29T09:00:00":{"title":"Extra date"}
            }});
        let data = json!({"start":"2026-12-15T10:00:00"});
        let split = "2026-12-14T09:00:00";
        let (next, lost) = following_series(&master, split, data.as_object().unwrap(), &[]);
        assert_eq!(lost, 1);
        let next = Value::Object(next);
        assert_eq!(next["recurrenceOverrides"], json!({
            "2026-12-21T10:00:00":{"excluded":true}, "2026-12-28T10:00:00":{"title":"Monday override"}
        }));
        let from = parse_local("2026-12-21T00:00:00").unwrap();
        let to = parse_local("2026-12-30T00:00:00").unwrap();
        assert_eq!(recurrence::occurrences(&next, from, to).iter().map(|o| fmt_local(o.start)).collect::<Vec<_>>(), ["2026-12-28T10:00:00"]);
        master["recurrenceRule"] = json!({"frequency":"weekly"});
        let (implicit, lost) = following_series(&master, split, data.as_object().unwrap(), &[]);
        assert_eq!(lost, 2);
        assert_eq!(implicit["recurrenceOverrides"], json!({"2026-12-29T10:00:00":{"title":"Extra date"}}));
    }

    #[test]
    fn people_parsing() {
        assert_eq!(parse_person("Ann Lee <ann@x.org>"), Some(p("Ann Lee", "ann@x.org")));
        assert_eq!(parse_person(" bob@y.org "), Some(p("", "bob@y.org")));
        assert_eq!(parse_person("not an address"), None);
        assert_eq!(parse_person("a@b"), None);
        assert_eq!(initials("Ann Lee", "x"), "AL");
        assert_eq!(initials("", "bob.smith@y.org"), "BS");
    }
}

#[cfg(test)]
mod wave3_tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime { parse_local(s).unwrap() }

    fn form() -> Form {
        Form { title: "Review".into(), description: "".into(), location: "".into(), link: "".into(), start: dt("2026-11-20T10:00:00"), end: dt("2026-11-20T11:00:00"),
            all_day: false, tz: None, copied_hidden_timing: None, calendar: "c1".into(), repeat: 0, custom: None, use_default_alerts: true, default_alerts: None,
            rows: vec![], kept: Map::new(), reserved_alert_ids: vec![], attendees: vec![], send: true, organizer: true, freebusy: 0, privacy: Some(0), color: None, links: Map::new(), status: 0,
            me: vec!["me@x.org".into()], organizer_on_behalf: None }
    }

    #[test]
    fn a_new_event_saves_the_status_picked_and_an_edit_only_a_changed_one() {
        let mut f = form();
        f.status = 1;
        let (d, _) = build_data(&f, None, None);
        assert_eq!(d["status"], "tentative");
        let e = json!({"id": "e", "title": "Review", "start": "2026-11-20T10:00:00", "duration": "PT1H", "calendarIds": {"c1": true}});
        f.status = 0;
        let (d, _) = build_data(&f, Some(&e), None);
        assert!(!d.contains_key("status"), "confirmed is what an event without a status already is");
        f.status = 2;
        let (d, _) = build_data(&f, Some(&e), None);
        assert_eq!(d["status"], "cancelled");
        // an attendee's save never writes the organizer's status
        f.organizer = false;
        let (d, _) = build_data(&f, Some(&e), None);
        assert!(!d.contains_key("status"));
        assert_eq!(status_choice(&json!({"status": "tentative"})), 1);
        assert_eq!(status_choice(&json!({})), 0);
    }

    #[test]
    fn location_and_meeting_link_are_separate_fields() {
        let mut f = form();
        f.location = "Room B".into();
        f.link = "https://meet.example.com/abc".into();
        let (d, _) = build_data(&f, None, None);
        assert_eq!(d["locations"]["l1"]["name"], "Room B");
        assert_eq!(d["virtualLocations"]["vl1"]["uri"], "https://meet.example.com/abc");
        let e = json!({"id": "e", "start": "2026-11-20T10:00:00", "duration": "PT1H", "calendarIds": {"c1": true},
            "locations": {"x": {"@type": "Location", "name": "Room B"}}, "virtualLocations": {"v": {"@type": "VirtualLocation", "uri": "https://meet.example.com/abc"}}});
        assert_eq!(place_of(&e), "Room B");
        assert_eq!(meeting_link_of(&e), "https://meet.example.com/abc");
        let (d, _) = build_data(&f, Some(&e), None);
        assert!(!d.contains_key("locations") && !d.contains_key("virtualLocations"), "unchanged fields write nothing");
        f.link.clear();
        let (d, _) = build_data(&f, Some(&e), None);
        assert_eq!(d["virtualLocations"], Value::Null);
        assert!(!d.contains_key("locations"), "clearing the link keeps the place");
        // a link typed as the place stays a place, as in Bulwark
        let mut g = form();
        g.location = "https://example.com/room".into();
        let (d, _) = build_data(&g, None, None);
        assert_eq!(d["locations"]["l1"]["name"], "https://example.com/room");
        assert!(!d.contains_key("virtualLocations"));
    }

    fn other(uid: &str, s: &str, e: &str, all_day: bool) -> Other {
        Other { uid: uid.into(), title: uid.into(), start: dt(s), end: dt(e), all_day, calendar: "Work".into() }
    }

    #[test]
    fn overlaps_follow_bulwark() {
        let others = vec![
            other("a", "2026-11-20T09:30:00", "2026-11-20T10:30:00", false),
            other("touch", "2026-11-20T11:00:00", "2026-11-20T12:00:00", false),
            other("self", "2026-11-20T10:00:00", "2026-11-20T11:00:00", false),
            other("holiday", "2026-11-20T00:00:00", "2026-11-21T00:00:00", true),
            other("b", "2026-11-20T10:45:00", "2026-11-20T10:45:00", false),
        ];
        let f = form();
        let found: Vec<&str> = overlaps(&others, &f, Some("self")).iter().map(|o| o.uid.as_str()).collect();
        assert_eq!(found, ["a", "b"], "touching, all-day and the event's own series don't count");
        let mut free = form();
        free.freebusy = 1;
        assert!(overlaps(&others, &free, None).is_empty(), "a free event overlaps nothing");
        let mut day = form();
        day.all_day = true;
        assert_eq!(overlaps(&others, &day, None).iter().map(|o| o.uid.as_str()).collect::<Vec<_>>(), ["holiday"]);
        let lines = overlap_lines(&overlaps(&others, &f, Some("self")), f.start.date(), false);
        assert_eq!(lines[0], "Overlaps with a (09:30\u{2013}10:30, Work)");
        let many: Vec<Other> = (0..5).map(|i| other(&format!("m{i}"), "2026-11-20T10:00:00", "2026-11-20T10:30:00", false)).collect();
        let lines = overlap_lines(&overlaps(&many, &f, None), f.start.date(), false);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[3], "And 2 more");
    }

    #[test]
    fn overlap_candidates_leave_out_free_cancelled_and_declined_events() {
        let events = vec![
            json!({"id": "busy", "uid": "u1", "title": "Busy", "start": "2026-11-20T10:00:00", "duration": "PT1H", "calendarIds": {"c": true}}),
            json!({"id": "free", "uid": "u2", "freeBusyStatus": "free", "start": "2026-11-20T10:00:00", "duration": "PT1H", "calendarIds": {"c": true}}),
            json!({"id": "gone", "uid": "u3", "status": "cancelled", "start": "2026-11-20T10:00:00", "duration": "PT1H", "calendarIds": {"c": true}}),
            json!({"id": "no", "uid": "u4", "start": "2026-11-20T10:00:00", "duration": "PT1H", "calendarIds": {"c": true},
                "participants": {"o": {"email": "boss@x.org", "roles": {"owner": true}}, "m": {"email": "me@x.org", "roles": {"attendee": true}, "participationStatus": "declined"}}}),
        ];
        let occ = |id: &str| calendar::Occ { id: id.into(), base: id.into(), rid: None, title: id.into(), start: dt("2026-11-20T10:00:00"), end: dt("2026-11-20T11:00:00"),
            all_day: false, calendar: "c".into(), location: "".into(), kind: 0, done: false };
        let occs: Vec<_> = ["busy", "free", "gone", "no"].iter().map(|i| occ(i)).collect();
        let cals = vec![json!({"id": "c", "name": "Work"})];
        let got = overlap_candidates(&events, &occs, &cals, &["me@x.org".into()]);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].uid.as_str(), got[0].calendar.as_str()), ("u1", "Work"));
    }

    #[test]
    fn an_event_from_a_message_takes_its_subject_text_and_people() {
        let m = json!({
            "subject": "Re: Fwd: Budget review",
            "from": [{"name": "Liam", "email": "liam@x.org"}],
            "to": [{"name": "Me", "email": "ME@x.org"}, {"name": "ann@x.org", "email": "ann@x.org"}],
            "cc": [{"email": "liam@x.org"}, {"email": "bo@x.org"}],
            "messageId": ["abc@x.org"],
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "  Thursday at 14:00.  "}},
        });
        let d = event_draft_from_mail(&m, &["me@x.org".into()]);
        assert_eq!(d.title, "Budget review");
        assert_eq!(d.notes, "Thursday at 14:00.\n\nEmail: mid:abc@x.org");
        let people: Vec<(&str, &str)> = d.guests.iter().map(|p| (p.name.as_str(), p.email.as_str())).collect();
        assert_eq!(people, [("Liam", "liam@x.org"), ("", "ann@x.org"), ("", "bo@x.org")], "own address, repeats and a name that is the address are left out");
        // HTML only, then the preview; a long text is cut
        let html = json!({"subject": "Hi", "htmlBody": [{"partId": "h", "type": "text/html"}], "bodyValues": {"h": {"value": "<p>Lunch?</p>"}}});
        assert_eq!(event_draft_from_mail(&html, &[]).notes, "Lunch?");
        let pre = json!({"subject": "Hi", "preview": "See you"});
        assert_eq!(event_draft_from_mail(&pre, &[]).notes, "See you");
        let long = json!({"textBody": [{"partId": "1", "type": "text/plain"}], "bodyValues": {"1": {"value": "x".repeat(5000)}}});
        let n = event_draft_from_mail(&long, &[]).notes;
        assert_eq!(n.chars().count(), MAX_DESCRIPTION_CHARS + 1);
        assert!(n.ends_with('\u{2026}'));
    }

    #[test]
    fn shared_calendar_meeting_is_organized_by_owner_and_existing_events_keep_theirs() {
        let me = vec!["bob@example.org".to_string()];
        // Account owner from Principal/get, session account name, or unknown (never guessed).
        let alice = account_owner_of(None, Some("Alice@Example.org")).unwrap();
        assert_eq!(alice.emails, vec!["alice@example.org"]);
        assert!(!alice.is_group);
        assert!(account_owner_of(None, Some("shared-calendar")).is_none(), "non-email name must not be guessed");
        let team = account_owner_of(Some(&json!({"type": "group", "name": "Team", "email": "team@example.org"})), None).unwrap();
        assert!(team.is_group);
        let team_org = organizer_on_behalf_of(&team, &me).unwrap();
        assert_eq!(team_org.email, "team@example.org");
        assert!(team_org.sent_by.is_none(), "group organizer omits sentBy");

        // Own shared calendar (not a group) returns None.
        let self_owner = account_owner_of(None, Some("bob@example.org")).unwrap();
        assert!(organizer_on_behalf_of(&self_owner, &me).is_none());

        let alice_org = organizer_on_behalf_of(&alice, &me).unwrap();
        assert_eq!(alice_org.email, "alice@example.org");
        assert_eq!(alice_org.sent_by.as_deref(), Some("bob@example.org"));

        // New meeting in Alice's shared calendar: Alice organizes with sentBy Bob, and Bob can be a guest.
        let guests = vec![Person { name: String::new(), email: "guest@example.net".into() }, Person { name: String::new(), email: "bob@example.org".into() }];
        let f = participant_fields_for(None, &guests, &me, false, Some(&alice_org));
        assert_eq!(f["organizerCalendarAddress"], "mailto:alice@example.org");
        let ps = f["participants"].as_object().unwrap();
        let org = ps.values().find(|p| p["roles"]["owner"] == true).unwrap();
        assert_eq!(org["email"], "alice@example.org");
        assert_eq!(org["sentBy"], "bob@example.org");
        assert!(ps.values().any(|p| p["email"] == "bob@example.org" && p["roles"]["attendee"] == true));
        assert!(ps.values().any(|p| p["email"] == "guest@example.net" && p["roles"]["attendee"] == true));

        // Existing event organized by Alice keeps organizerCalendarAddress and writes sentBy.
        let existing_alice = json!({"id": "e1", "organizerCalendarAddress": "mailto:Alice@Example.org", "isOrigin": true,
            "participants": {
                "o": {"email": "Alice@Example.org", "roles": {"owner": true}, "participationStatus": "accepted"},
                "g": {"email": "guest@example.net", "roles": {"attendee": true}, "participationStatus": "accepted"}
            }});
        let f = participant_fields_for(Some(&existing_alice), &guests[..1], &me, false, Some(&alice_org));
        assert!(!f.contains_key("organizerCalendarAddress"));
        assert_eq!(f["participants"]["o"]["sentBy"], "bob@example.org");

        // Existing event with another organizer keeps that organizer and does not write sentBy.
        let existing_carol = json!({"id": "e2", "organizerCalendarAddress": "mailto:carol@example.org",
            "participants": {"o": {"email": "carol@example.org", "roles": {"owner": true}}}});
        let f = participant_fields_for(Some(&existing_carol), &guests[..1], &me, false, Some(&alice_org));
        assert_eq!(f["participants"]["o"]["email"], "carol@example.org");
        assert!(f["participants"]["o"].get("sentBy").is_none());

        // Series edit on an event without an organizer yet in Alice's shared calendar uses Alice as organizer.
        let series = json!({"id": "a~s1", "title": "Weekly", "start": "2026-12-01T09:00:00", "duration": "PT1H",
            "recurrenceRule": {"frequency": "weekly"}, "calendarIds": {"a~c1": true}});
        let mut form = form();
        form.calendar = "a~c1".into();
        form.me = me.clone();
        form.attendees = vec![Person { name: String::new(), email: "guest@example.net".into() }];
        form.organizer_on_behalf = Some(alice_org.clone());
        let (data, send) = build_data(&form, Some(&series), None);
        assert!(send);
        let all_patch = scoped_series_update_for(&series, "2026-12-08T09:00:00", dt("2026-12-08T09:00:00"), &data, &me, Some(&alice_org));
        assert_eq!(all_patch["organizerCalendarAddress"], "mailto:alice@example.org");
        let all_org = all_patch["participants"].as_object().unwrap().values().find(|p| p["roles"]["owner"] == true).unwrap();
        assert_eq!(all_org["sentBy"], "bob@example.org");
        let (next, _) = following_series_for(&series, "2026-12-08T09:00:00", &data, &me, Some(&alice_org));
        assert_eq!(next["organizerCalendarAddress"], "mailto:alice@example.org");

        // Editor switches cleanly between Alice's shared calendar and Bob's own calendar.
        let rights = json!({"mayReadItems": true, "mayWriteAll": true, "mayWriteOwn": true, "mayRSVP": true});
        let cals = vec![
            json!({"id": "own", "name": "Personal", "isDefault": true, "myRights": rights}),
            json!({"id": "a~c1", "_shared": true, "_owner": "alice@example.org", "name": "Alice", "myRights": rights}),
            json!({"id": "a~ro", "_shared": true, "_owner": "alice@example.org", "name": "Read-only", "myRights": {"mayReadItems": true, "mayWriteAll": false}}),
            json!({"id": "a~anon", "_shared": true, "_owner": "Team Calendar", "name": "Unknown", "myRights": rights}),
        ];
        assert!(calendar_owner(&cals[0]).is_none());
        assert!(calendar_owner(&cals[1]).is_some());
        assert!(calendar_owner(&cals[2]).is_none(), "read-only shared calendar has no delegate organizer");
        assert!(calendar_owner(&cals[3]).is_none(), "shared calendar without email owner keeps today's behaviour");
        let mut ed = crate::ui::calendar_editor::Editor::new_event(
            dt("2026-12-28T10:00:00"), dt("2026-12-28T11:00:00"), false, &cals, me.clone(), "Etc/UTC".into(), Some("a~c1"),
        );
        assert_eq!(ed.form().organizer_on_behalf.as_ref().map(|o| o.email.as_str()), Some("alice@example.org"));
        ed.add_guest_text("bob@example.org").unwrap();
        assert_eq!(ed.form().attendees.len(), 1, "delegate can be invited when owner organizes");
        assert!(ed.set_calendar_named("own"));
        assert!(ed.form().organizer_on_behalf.is_none(), "switching back to own calendar clears delegate organizer");
        let (own_data, _) = build_data(&ed.form(), None, None);
        assert!(own_data.get("participants").is_none() || own_data["organizerCalendarAddress"] == "mailto:bob@example.org");
    }
}
