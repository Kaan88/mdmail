//! Calendar invitations in mail (Bulwark lib/calendar-invitation.ts, calendar-rsvp.ts and
//! calendar-invitation-banner.tsx): find the text/calendar part, read it with
//! `CalendarEvent/parse` (JMAP Calendars), work out the iTIP method, summarise the event and
//! answer it. The answer goes through the calendar copy: the stored event with that uid when
//! there is one, else the invitation is added to the default calendar first; the participant's
//! participationStatus is then patched with `sendSchedulingMessages`, so the server sends the
//! iTIP REPLY (as calendar::rsvp does for events already in the calendar).
use serde_json::{json, Value};

pub const CAP: &str = "urn:ietf:params:jmap:calendars";

#[derive(Clone, Debug, PartialEq)]
pub enum Method { Publish, Request, Reply, Add, Cancel, Refresh, Counter, DeclineCounter, Unknown }

impl Method {
    pub fn from(s: &str) -> Method {
        match s.trim().to_ascii_lowercase().as_str() {
            "publish" => Method::Publish, "request" => Method::Request, "reply" => Method::Reply, "add" => Method::Add,
            "cancel" => Method::Cancel, "refresh" => Method::Refresh, "counter" => Method::Counter,
            "declinecounter" => Method::DeclineCounter, _ => Method::Unknown,
        }
    }
}

fn is_calendar_type(t: &str) -> bool {
    let m = t.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    m == "text/calendar" || m == "application/ics" || m == "application/icalendar"
}

fn is_calendar_part(p: &Value) -> bool {
    let name = p["name"].as_str().unwrap_or("").to_lowercase();
    is_calendar_type(p["type"].as_str().unwrap_or("")) || name.ends_with(".ics") || name.ends_with(".ical")
}

/// The message's calendar part: an attachment first, then a body part (Bulwark findCalendarAttachment).
pub fn find_part(m: &Value) -> Option<Value> {
    fn walk(parts: &Value) -> Option<Value> {
        for p in parts.as_array()? {
            if is_calendar_part(p) && p["blobId"].is_string() { return Some(p.clone()); }
            if let Some(n) = walk(&p["subParts"]) { return Some(n); }
        }
        None
    }
    m["attachments"].as_array().and_then(|a| a.iter().find(|p| is_calendar_part(p) && p["blobId"].is_string()).cloned())
        .or_else(|| walk(&m["textBody"])).or_else(|| walk(&m["htmlBody"]))
}

/// METHOD of the raw .ics (JMAP drops the Content-Type parameters, so this is the reliable source).
pub fn method_from_ics(raw: &str) -> Method {
    for line in raw.lines() {
        let l = line.trim_end_matches('\r');
        let Some(rest) = l.get(..6).filter(|p| p.eq_ignore_ascii_case("METHOD")).map(|_| &l[6..]) else { continue };
        let value = match rest.find(':') { Some(i) if rest.starts_with(':') || rest.starts_with(';') => &rest[i + 1..], _ => continue };
        let token: String = value.trim().chars().take_while(|c| c.is_ascii_alphabetic() || *c == '-').collect();
        if !token.is_empty() { return Method::from(&token); }
    }
    Method::Unknown
}

/// An address as it is compared: without mailto:, lowercased. It can be any text an outside
/// organizer wrote, also one with a letter of several bytes where the prefix would end.
pub(crate) fn norm_addr(v: &str) -> String {
    let v = v.trim();
    let v = if v.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("mailto:")) { &v[7..] } else { v };
    v.to_lowercase()
}

/// A participant's address: email, calendarAddress (Stalwart) or a sendTo value.
pub fn participant_email(p: &Value) -> Option<String> {
    if let Some(e) = p["email"].as_str().map(norm_addr).filter(|e| !e.is_empty()) { return Some(e); }
    if let Some(e) = p["calendarAddress"].as_str().map(norm_addr).filter(|e| !e.is_empty()) { return Some(e); }
    p["sendTo"].as_object().and_then(|o| o.values().filter_map(|v| v.as_str()).map(norm_addr).find(|e| !e.is_empty()))
}

/// Whether `p` organises `ev`. A chair can be any guest an outside invitation names, so the role
/// counts only for the organizer's own address, or where nothing else says who organises.
fn is_organizer(ev: &Value, p: &Value) -> bool {
    if p["roles"]["owner"] == true { return true; }
    if p["roles"]["chair"] != true { return false; }
    match ev["organizerCalendarAddress"].as_str().map(norm_addr).filter(|a| !a.is_empty()) {
        Some(org) => participant_email(p) == Some(org),
        None => !ev["participants"].as_object().is_some_and(|o| o.values().any(|p| p["roles"]["owner"] == true)),
    }
}

/// The organizer's address: an owner/chair participant, else organizerCalendarAddress.
pub fn organizer(ev: &Value) -> Option<(String, String)> {
    let ps = ev["participants"].as_object();
    let by_role = ps.and_then(|o| o.values().find(|p| is_organizer(ev, p)));
    let by_addr = ev["organizerCalendarAddress"].as_str().and_then(|a| ps.and_then(|o| o.values().find(|p| p["calendarAddress"].as_str() == Some(a))));
    if let Some(p) = by_role.or(by_addr) {
        let e = participant_email(p).unwrap_or_default();
        return Some((p["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| e.clone()), e));
    }
    ev["organizerCalendarAddress"].as_str().map(norm_addr).map(|e| (e.clone(), e))
}

/// The user's own participant (id, status) unless the user only organises the event.
/// When several of the user's addresses are invited (#1793), the one that answered wins, then the
/// one whose address comes first in `mine`.
pub fn my_participant(ev: &Value, mine: &[String]) -> Option<(String, String)> {
    let ps = ev["participants"].as_object()?;
    let lower: Vec<String> = mine.iter().map(|m| m.trim().to_lowercase()).collect();
    let matches = |p: &Value, addr: &str| {
        p["email"].as_str().is_some_and(|e| norm_addr(e) == addr)
            || p["calendarAddress"].as_str().is_some_and(|e| norm_addr(e) == addr)
            || p["sendTo"].as_object().is_some_and(|o| o.values().any(|v| v.as_str().is_some_and(|e| norm_addr(e) == addr)))
    };
    let mut best: Option<(usize, &String, &str)> = None;
    for (id, p) in ps {
        if is_organizer(ev, p) && p["roles"]["attendee"] != true { continue; }
        let Some(pos) = lower.iter().position(|m| !m.is_empty() && matches(p, m)) else { continue };
        let status = p["participationStatus"].as_str().filter(|s| !s.is_empty()).unwrap_or("needs-action");
        let rank = if status != "needs-action" { 0 } else { lower.len() } + pos;
        if best.is_none_or(|(r, _, _)| rank < r) { best = Some((rank, id, status)); }
    }
    best.map(|(_, id, status)| (id.clone(), status.to_string()))
}

/// Whether the user organises it.
pub fn i_organize(ev: &Value, mine: &[String]) -> bool {
    organizer(ev).is_some_and(|(_, e)| mine.iter().any(|m| m.eq_ignore_ascii_case(&e)))
}

fn looks_like_reply(ev: &Value) -> bool {
    ev["participants"].as_object().is_some_and(|o| o.values().any(|p| p["roles"]["attendee"] == true && !is_organizer(ev, p)
        && (p["participationStatus"].as_str().is_some_and(|s| s != "needs-action") || p["participationComment"].is_string())))
}

/// The iTIP method: the event's own, then the .ics METHOD, then a guess from its contents
/// (Bulwark getInvitationMethod; the MIME method parameter is gone in JMAP).
pub fn method(ev: &Value, raw_ics: Option<&str>) -> Method {
    let m = Method::from(ev["method"].as_str().unwrap_or(""));
    if m != Method::Unknown { return m; }
    if let Some(m) = raw_ics.map(method_from_ics).filter(|m| *m != Method::Unknown) { return m; }
    if ev["status"] == "cancelled" { return Method::Cancel; }
    if looks_like_reply(ev) { return Method::Reply; }
    if ev["participants"].as_object().is_some_and(|o| o.values().any(|p| is_organizer(ev, p))) { return Method::Request; }
    Method::Unknown
}

/// ISO 8601 duration (PnW / PnDTnHnMnS) in seconds; None for one that is malformed or does not
/// fit (an untrusted file can say P999999999999W).
pub fn duration_secs(d: &str) -> Option<i64> {
    let d = d.strip_prefix('-').unwrap_or(d);
    let rest = d.strip_prefix('P')?;
    let (date, time) = match rest.find('T') { Some(i) => (&rest[..i], &rest[i + 1..]), None => (rest, "") };
    let mut total = 0i64;
    let mut num = String::new();
    for c in date.chars() {
        if c.is_ascii_digit() { num.push(c); continue; }
        let n: i64 = num.parse().ok()?;
        num.clear();
        total = total.checked_add(n.checked_mul(match c { 'W' => 604_800, 'D' => 86_400, _ => return None })?)?;
    }
    for c in time.chars() {
        if c.is_ascii_digit() { num.push(c); continue; }
        let n: i64 = num.parse().ok()?;
        num.clear();
        total = total.checked_add(n.checked_mul(match c { 'H' => 3600, 'M' => 60, 'S' => 1, _ => return None })?)?;
    }
    Some(total)
}

/// "Mon 17 Nov 2026, 10:00 – 11:00 (Europe/Berlin)". UTC events show in local time; events in
/// another zone keep their wall clock and name the zone (no tz database here).
pub fn when(ev: &Value, local_zone: &str) -> String {
    use chrono::{Datelike, Duration, NaiveDateTime, TimeZone};
    let Some(start) = ev["start"].as_str().and_then(|s| NaiveDateTime::parse_from_str(s.get(..19).unwrap_or(s), "%Y-%m-%dT%H:%M:%S").ok()) else { return String::new() };
    let dur = ev["duration"].as_str().and_then(duration_secs).unwrap_or(0);
    let all_day = ev["showWithoutTime"] == true;
    let tz = ev["timeZone"].as_str().unwrap_or("");
    let (s, zone) = if tz.eq_ignore_ascii_case("utc") || tz.eq_ignore_ascii_case("etc/utc") || ev["start"].as_str().is_some_and(|x| x.ends_with('Z')) {
        (chrono::Utc.from_utc_datetime(&start).with_timezone(&chrono::Local).naive_local(), String::new())
    } else if tz.is_empty() || tz == local_zone {
        (start, String::new())
    } else { (start, format!(" ({tz})")) };
    // an end past what a date can hold (a hostile file's duration) is no end
    let Some(e) = Duration::try_seconds(dur).and_then(|d| s.checked_add_signed(d)) else { return fmt_start_only(s, &zone, all_day) };
    let fmt = crate::cal_fmt::DateFmt::current();
    let dash = crate::cal_fmt::DASH;
    if all_day {
        let last = if dur >= 86_400 { e.checked_sub_signed(Duration::days(1)).unwrap_or(s) } else { s };
        let day = fmt.date_with_weekday(s.date());
        return if last.date() > s.date() { format!("{day}{dash}{}", fmt.date_with_weekday(last.date())) } else { format!("{day}, all day") };
    }
    let start = fmt.stamp(s, true, true);
    if dur == 0 { return format!("{start}{zone}"); }
    let end = if e.date() == s.date() { fmt.time(e) } else { fmt.stamp(e, e.date().year() != s.date().year(), true) };
    format!("{start}{dash}{end}{zone}")
}

/// `when` for an event whose end cannot be worked out: its start alone.
fn fmt_start_only(s: chrono::NaiveDateTime, zone: &str, all_day: bool) -> String {
    let fmt = crate::cal_fmt::DateFmt::current();
    if all_day { return format!("{}, all day", fmt.date_with_weekday(s.date())); }
    format!("{}{zone}", fmt.stamp(s, true, true))
}

/// The event's place: the first location's name (or its description).
pub fn location(ev: &Value) -> String {
    ev["locations"].as_object().and_then(|o| o.values().find_map(|l| l["name"].as_str().or(l["description"].as_str()).filter(|s| !s.trim().is_empty())))
        .map(|s| s.trim().to_string()).unwrap_or_default()
}

pub fn status_label(s: &str) -> &'static str {
    match s { "accepted" => "Accepted", "tentative" => "Tentative", "declined" => "Declined", "delegated" => "Delegated", _ => "Needs response" }
}

/// The event as CalendarEvent/set creates it: what parse returned without server-set ids.
pub fn importable(ev: &Value, calendar_id: &str) -> Value {
    let mut e = ev.clone();
    if let Some(o) = e.as_object_mut() {
        for k in ["id", "method", "blobId", "baseEventId", "calendarIds", "isOrigin", "utcStart", "utcEnd"] { o.remove(k); }
    }
    e["calendarIds"] = json!({ calendar_id: true });
    e
}

/// The patch that answers as participant `pid`.
pub fn rsvp_patch(pid: &str, status: &str) -> Value {
    let esc = pid.replace('~', "~0").replace('/', "~1");
    let mut p = serde_json::Map::new();
    p.insert(format!("participants/{esc}/participationStatus"), json!(status));
    Value::Object(p)
}

/// Parse the calendar part of a message. Returns the first event and the raw method.
pub fn parse(c: &crate::jmap::Client, blob: &str) -> Result<(Value, Method), String> {
    let acc = c.account_for(CAP);
    let r = c.call(json!([["CalendarEvent/parse", {"accountId": acc, "blobIds": [blob]}, "p"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    if r[0][1]["notParsable"].as_array().is_some_and(|a| a.iter().any(|x| x == blob)) { return Err("Could not read invitation".into()); }
    let parsed = &r[0][1]["parsed"][blob];
    let ev = match parsed { Value::Array(a) => a.first().cloned(), Value::Object(_) => Some(parsed.clone()), _ => None }.ok_or("Could not read invitation")?;
    // the .ics METHOD line (the mail account holds the blob)
    let raw = c.download(blob, "invite.ics", "text/calendar").ok().map(|b| String::from_utf8_lossy(&b).to_string());
    let m = method(&ev, raw.as_deref());
    Ok((ev, m))
}

/// The stored copy of an event with this uid in the user's calendars (id, participants).
pub fn stored(c: &crate::jmap::Client, uid: &str) -> Result<Option<Value>, String> {
    let acc = c.account_for(CAP);
    let r = c.call(json!([
        ["CalendarEvent/query", {"accountId": acc, "filter": {"uid": uid}, "limit": 5}, "q"],
        ["CalendarEvent/get", {"accountId": acc, "#ids": {"resultOf": "q", "name": "CalendarEvent/query", "path": "/ids"}, "properties": ["id", "uid", "participants", "organizerCalendarAddress", "recurrenceId"]}, "g"]
    ]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    let list = r[1][1]["list"].as_array().cloned().unwrap_or_default();
    Ok(list.iter().find(|e| e["recurrenceId"].is_null()).or(list.first()).cloned())
}

/// Answer: on the stored copy, else add the invitation to the default calendar and answer there.
/// Returns the event id answered.
pub fn answer(c: &crate::jmap::Client, ev: &Value, mine: &[String], status: &str) -> Result<String, String> {
    let acc = c.account_for(CAP);
    let uid = ev["uid"].as_str().unwrap_or("");
    let (eid, pid) = match stored(c, uid)? {
        Some(s) => {
            let pid = my_participant(&s, mine).or_else(|| my_participant(ev, mine)).map(|p| p.0).ok_or("You are not among this event's participants.")?;
            (s["id"].as_str().unwrap_or("").to_string(), pid)
        }
        None => {
            let pid = my_participant(ev, mine).map(|p| p.0).ok_or("You are not among this event's participants.")?;
            let cals = c.call(json!([["Calendar/get", {"accountId": acc, "ids": null, "properties": ["id", "isDefault", "myRights"]}, "c"]]))?;
            let list = cals[0][1]["list"].as_array().cloned().unwrap_or_default();
            let cal = list.iter().find(|x| x["isDefault"] == true).or(list.first()).and_then(|x| x["id"].as_str()).ok_or("No calendar to add the event to.")?.to_string();
            // one call: the copy is created with the answer already in it and the server sends the
            // reply, so a failure leaves nothing behind in the calendar
            let mut e = importable(ev, &cal);
            if let Some(p) = e["participants"].get_mut(&pid) { p["participationStatus"] = json!(status); }
            let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "create": {"e": e}, "sendSchedulingMessages": true}, "s"]]))?;
            if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
            return r[0][1]["created"]["e"]["id"].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCreated"]["e"]));
        }
    };
    let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "update": { eid.clone(): rsvp_patch(&pid, status) }, "sendSchedulingMessages": true}, "s"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    if let Some(e) = r[0][1]["notUpdated"].get(&eid) { return Err(crate::jmap::set_error(e)); }
    Ok(eid)
}

// ---------------------------------------------------------------- cancellations (G-002)

/// `b`'s recurrence id as a local date-time in the zone of `a`'s, each read in its own zone
/// (`recurrenceIdTimeZone`, else the event's `timeZone`); without a usable zone on either side
/// it is taken as it is (Bulwark lib/calendar-cancellation.ts:6-16 recurrenceIdInZoneOf).
fn recurrence_id_in_zone_of(a: &Value, b: &Value) -> Option<String> {
    let rid = b["recurrenceId"].as_str()?;
    let local = rid.get(..19).unwrap_or(rid);
    let zone = |e: &Value| e["recurrenceIdTimeZone"].as_str().or(e["timeZone"].as_str()).filter(|z| !z.is_empty()).map(String::from);
    Some(match (zone(a), zone(b)) {
        (Some(za), Some(zb)) => move_local(local, &zb, &za),
        _ => local.to_string(),
    })
}

/// A local date-time moved from one zone's wall clock to another's (Bulwark lib/timezone.ts:196
/// moveLocalDateTime); unusable input or zones leave it as it is.
fn move_local(value: &str, from: &str, to: &str) -> String {
    use chrono::{NaiveDateTime, TimeZone};
    use crate::zone::Tz;
    if from == to { return value.to_string(); }
    let (Ok(f), Ok(t)) = (from.parse::<Tz>(), to.parse::<Tz>()) else { return value.to_string() };
    let Ok(n) = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S") else { return value.to_string() };
    match f.from_local_datetime(&n).earliest() {
        Some(dt) => dt.with_timezone(&t).naive_local().format("%Y-%m-%dT%H:%M:%S").to_string(),
        None => value.to_string(),
    }
}

/// Whether two events name the same occurrence: their recurrence ids at the same moment, each in
/// its own zone (Bulwark sameRecurrenceId, calendar-cancellation.ts:19-23).
pub fn same_recurrence_id(a: &Value, b: &Value) -> bool {
    let (Some(ra), Some(_)) = (a["recurrenceId"].as_str(), b["recurrenceId"].as_str()) else { return false };
    Some(ra.get(..19).unwrap_or(ra).to_string()) == recurrence_id_in_zone_of(a, b)
}

/// What removing a cancelled meeting takes (Bulwark CancellationRemoval).
#[derive(Clone, Debug, PartialEq)]
pub enum Removal {
    /// Destroy these stored events (the series, or an occurrence stored on its own).
    Delete(Vec<String>),
    /// Write `patch` on the series `id`, taking one occurrence out.
    Exclude { id: String, patch: serde_json::Map<String, Value> },
    /// The calendar holds a newer version than the cancellation.
    Outdated,
    /// Nothing in the calendar to remove.
    Nothing,
}

fn sequence(e: &Value) -> i64 { e["sequence"].as_i64().unwrap_or(0) }

/// How to remove what an iTIP CANCEL (RFC 5546 3.2.5) names from `stored`, the events stored
/// with its uid (Bulwark planCancellationRemoval, calendar-cancellation.ts:50-86). Stalwart only
/// marks the event cancelled and keeps it. A cancellation without a recurrence id is for the
/// whole meeting, one with is for that occurrence; one with a lower SEQUENCE than the event it
/// names is older and is not applied.
pub fn plan_cancellation(stored: &[Value], cancel: &Value) -> Removal {
    let Some(uid) = cancel["uid"].as_str().filter(|u| !u.is_empty()) else { return Removal::Nothing };
    let same: Vec<&Value> = stored.iter().filter(|e| e["uid"].as_str() == Some(uid)).collect();
    let cs = sequence(cancel);
    let newer = |e: &Value| sequence(e) > cs;
    let id = |e: &Value| e["id"].as_str().unwrap_or("").to_string();
    if cancel["recurrenceId"].is_null() {
        if same.is_empty() { return Removal::Nothing; }
        if same.iter().any(|e| newer(e)) { return Removal::Outdated; }
        return Removal::Delete(same.iter().map(|e| id(e)).collect());
    }
    if let Some(own) = same.iter().find(|e| same_recurrence_id(e, cancel)) {
        return if newer(own) { Removal::Outdated } else { Removal::Delete(vec![id(own)]) };
    }
    let series = same.iter().find(|e| e["recurrenceId"].is_null() && e["recurrenceRules"].as_array().is_some_and(|r| !r.is_empty()));
    // overrides not read: a whole-map write would drop the ones there are
    let Some(series) = series.filter(|s| s.get("recurrenceOverrides").is_some()) else { return Removal::Nothing };
    let Some(key) = recurrence_id_in_zone_of(series, cancel) else { return Removal::Nothing };
    let ov = &series["recurrenceOverrides"][&key];
    if ov["excluded"] == true { return Removal::Nothing; }
    if ov.is_object() && newer(ov) { return Removal::Outdated; }
    Removal::Exclude { id: id(series), patch: crate::cal_editor::override_patch(series, &key, json!({"excluded": true})) }
}

/// The stored events a removal would delete or change.
pub fn removal_targets(stored: &[Value], r: &Removal) -> Vec<Value> {
    match r {
        Removal::Delete(ids) => stored.iter().filter(|e| e["id"].as_str().is_some_and(|i| ids.iter().any(|x| x == i))).cloned().collect(),
        Removal::Exclude { id, .. } => stored.iter().filter(|e| e["id"].as_str() == Some(id.as_str())).cloned().collect(),
        _ => vec![],
    }
}

/// A stored event's organizer: its ORGANIZER address first, as the server keeps it.
fn stored_organizer(e: &Value) -> Option<String> {
    e["organizerCalendarAddress"].as_str().map(norm_addr).filter(|a| !a.is_empty())
        .or_else(|| organizer(e).map(|o| o.1).filter(|a| !a.is_empty()))
}

/// Whether the sender is the organizer of every one of `events`, the stored copies a
/// cancellation would remove (Bulwark isFromOrganizerOf, calendar-invitation.ts:221): only the
/// organizer cancels a meeting, and the organizer inside the cancellation is the sender's own
/// text, so the stored events decide.
pub fn from_organizer_of(events: &[Value], sender: Option<&str>) -> bool {
    let Some(s) = sender.map(norm_addr).filter(|s| !s.is_empty()) else { return false };
    !events.is_empty() && events.iter().all(|e| stored_organizer(e).as_deref() == Some(s.as_str()))
}

/// What the banner knows about removing a cancelled event.
#[derive(Clone, Debug, PartialEq)]
pub struct CancelPlan {
    pub removal: Removal,
    pub from_organizer: bool,
    /// The stored organizer, for the notice that names both addresses.
    pub organizer: Option<String>,
}

impl CancelPlan {
    pub fn removable(&self) -> bool { matches!(self.removal, Removal::Delete(_) | Removal::Exclude { .. }) }
}

pub fn cancel_plan(stored: &[Value], cancel: &Value, sender: Option<&str>) -> CancelPlan {
    let removal = plan_cancellation(stored, cancel);
    let targets = removal_targets(stored, &removal);
    CancelPlan { from_organizer: from_organizer_of(&targets, sender), organizer: targets.iter().find_map(stored_organizer), removal }
}

/// The notice under a cancellation that may not remove the meeting (Bulwark locales
/// tTrust.cancel_not_organizer / cancel_unverified); None when the removal is offered.
pub fn cancel_notice(p: &CancelPlan, trusted: bool, sender: &str) -> Option<String> {
    if !p.removable() || (p.from_organizer && trusted) { return None; }
    Some(match (&p.organizer, p.from_organizer) {
        (Some(o), false) => format!("This cancellation was sent from {sender}, but the event in your calendar is organised by {o}. Only the organiser can cancel it. Remove it yourself if you trust this message."),
        _ => "This cancellation could not be verified as coming from the organiser. Remove the event yourself if you trust this message.".into(),
    })
}

/// The request for the stored copies of an event. It names no properties: the local Stalwart
/// (v1.2.1 fork) leaves `recurrenceRules` out of a get that names them, so a repeating event
/// would look like a single one to a cancellation or a counter proposal. Reading everything also
/// covers what the parsed message carries and the calendar does not load (content type, links,
/// categories, locale), so a comparison against the stored event does not see them as changed.
pub fn stored_request(acc: &str, uid: &str) -> Value {
    json!([
        ["CalendarEvent/query", {"accountId": acc, "filter": {"uid": uid}, "limit": 50}, "q"],
        ["CalendarEvent/get", {"accountId": acc, "#ids": {"resultOf": "q", "name": "CalendarEvent/query", "path": "/ids"}}, "g"]
    ])
}

/// All events stored with this uid (the series and any occurrence stored on its own).
pub fn stored_all(c: &crate::jmap::Client, uid: &str) -> Result<Vec<Value>, String> {
    let acc = c.account_for(CAP);
    let r = c.call(stored_request(&acc, uid))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    if r[1][0] == "error" { return Err(crate::jmap::method_error(&r[1][1])); }
    Ok(r[1][1]["list"].as_array().cloned().unwrap_or_default())
}

/// The request that removes a cancelled event. No scheduling messages: the organizer cancelled
/// it, there is no one to tell (Bulwark handleRemoveCancelled, banner:994-1003).
pub fn removal_request(acc: &str, r: &Removal) -> Option<Value> {
    let set = match r {
        Removal::Delete(ids) if !ids.is_empty() => json!({"accountId": acc, "sendSchedulingMessages": false, "destroy": ids}),
        Removal::Exclude { id, patch } => json!({"accountId": acc, "sendSchedulingMessages": false, "update": {id: patch}}),
        _ => return None,
    };
    Some(json!([["CalendarEvent/set", set, "s"]]))
}

fn set_failure(r: &[Value]) -> Option<String> {
    for m in r {
        if m[0] == "error" { return Some(crate::jmap::method_error(&m[1])); }
        for k in ["notUpdated", "notDestroyed"] {
            if let Some(e) = m[1][k].as_object().and_then(|o| o.values().next()) { return Some(crate::jmap::set_error(e)); }
        }
    }
    None
}

pub const ERR_OUTDATED: &str = "Your calendar has a newer version of this event than this cancellation.";
pub const ERR_GONE: &str = "The event is no longer in your calendar.";

/// What a failed removal says about the plan the banner holds: when the event is gone or newer
/// the removal is no longer offered (Bulwark setCancelRemoval).
pub fn removal_after_error(e: &str) -> Option<Removal> {
    match e { ERR_OUTDATED => Some(Removal::Outdated), ERR_GONE => Some(Removal::Nothing), _ => None }
}

/// Remove the cancelled event from the calendar. Planned again on the events as they are now:
/// the calendar may have changed since the mail was opened.
pub fn remove_cancelled(c: &crate::jmap::Client, cancel: &Value, sender: Option<&str>) -> Result<String, String> {
    let uid = cancel["uid"].as_str().ok_or("This cancellation names no event.")?;
    let plan = cancel_plan(&stored_all(c, uid)?, cancel, sender);
    match &plan.removal {
        Removal::Outdated => return Err(ERR_OUTDATED.into()),
        Removal::Nothing => return Err(ERR_GONE.into()),
        _ => {}
    }
    if !plan.from_organizer { return Err("This cancellation did not come from the event's organiser.".into()); }
    let req = removal_request(&c.account_for(CAP), &plan.removal).ok_or("Nothing to remove.")?;
    let r = c.call(req)?;
    if let Some(e) = set_failure(&r) { return Err(e); }
    Ok("Removed from your calendar.".into())
}

// ---------------------------------------------------------------- counter proposals (G-001)

/// The event in the calendar a counter proposal is about: one for an occurrence names it by its
/// recurrence id, one for the whole meeting names none (Bulwark counterTarget, banner:258-262).
pub fn counter_target(events: &[Value], proposal: &Value) -> Option<Value> {
    let uid = proposal["uid"].as_str()?;
    let mut same = events.iter().filter(|e| e["uid"].as_str() == Some(uid));
    if proposal["recurrenceId"].is_null() { return same.find(|e| e["recurrenceId"].is_null()).cloned(); }
    same.find(|e| same_recurrence_id(e, proposal)).cloned()
}

/// What the proposal changes against the stored event (Bulwark buildProposalPatch, banner:264-312).
pub fn proposal_patch(cur: &Value, prop: &Value) -> serde_json::Map<String, Value> {
    let mut p = serde_json::Map::new();
    for k in ["title", "description", "descriptionContentType", "start", "duration"] {
        if prop[k].is_string() && prop[k] != cur[k] { p.insert(k.into(), prop[k].clone()); }
    }
    if prop["timeZone"] != cur["timeZone"] { p.insert("timeZone".into(), prop["timeZone"].clone()); }
    if (prop["showWithoutTime"] == true) != (cur["showWithoutTime"] == true) { p.insert("showWithoutTime".into(), json!(prop["showWithoutTime"] == true)); }
    for k in ["locations", "virtualLocations"] {
        if prop[k] != cur[k] { p.insert(k.into(), prop[k].clone()); }
    }
    p
}

/// The first meeting link: a virtual location's uri (or name).
fn meeting_link(ev: &Value) -> String {
    ev["virtualLocations"].as_object().and_then(|o| o.values().find_map(|l| l["uri"].as_str().or(l["name"].as_str()).filter(|s| !s.trim().is_empty())))
        .map(|s| s.trim().to_string()).unwrap_or_default()
}

/// The changes as the banner lists them: (label, before, after) (Bulwark buildInvitationChangeItems).
pub fn proposal_changes(cur: &Value, prop: &Value, zone: &str) -> Vec<(String, String, String)> {
    let mut v = vec![];
    let or_empty = |s: String| if s.is_empty() { "(none)".to_string() } else { s };
    let title = |e: &Value| e["title"].as_str().unwrap_or("").to_string();
    if title(cur) != title(prop) && !title(prop).is_empty() { v.push(("Title".into(), or_empty(title(cur)), title(prop))); }
    if prop["start"].is_string() {
        let (a, b) = (when(cur, zone), when(prop, zone));
        if a != b { v.push(("Time".into(), or_empty(a), b)); }
    }
    let (la, lb) = (location(cur), location(prop));
    if la != lb && !lb.is_empty() { v.push(("Location".into(), or_empty(la), lb)); }
    else if lb.is_empty() && !la.is_empty() && prop["locations"] != cur["locations"] { v.push(("Location".into(), la, "(none)".into())); }
    // a proposal that carries no meeting link removes it (proposal_patch writes null)
    let (ka, kb) = (meeting_link(cur), meeting_link(prop));
    if ka != kb && !kb.is_empty() { v.push(("Meeting link".into(), or_empty(ka), kb)); }
    else if kb.is_empty() && !ka.is_empty() && prop["virtualLocations"] != cur["virtualLocations"] { v.push(("Meeting link".into(), ka, "(none)".into())); }
    let (da, db) = (crate::cal_editor::description_text(cur), crate::cal_editor::description_text(prop));
    if da != db && !db.is_empty() { v.push(("Description".into(), or_empty(da), db)); }
    v
}

/// `participants` with every attendee asked to answer again, the organizer's entries as they are
/// (Bulwark participantsAskedAgain, calendar-participants.ts:303); None when no attendee has answered.
pub fn participants_asked_again(ev: &Value) -> Option<Value> {
    let ps = ev["participants"].as_object()?;
    let org = stored_organizer(ev);
    let mut asked = false;
    let mut out = serde_json::Map::new();
    for (id, p) in ps {
        let is_org = is_organizer(ev, p) || (org.is_some() && participant_email(p) == org);
        let st = p["participationStatus"].as_str().unwrap_or("");
        if is_org || st.is_empty() || st == "needs-action" { out.insert(id.clone(), p.clone()); continue; }
        let mut p = p.clone();
        p["participationStatus"] = json!("needs-action");
        out.insert(id.clone(), p);
        asked = true;
    }
    asked.then(|| Value::Object(out))
}

/// How a proposal for one occurrence of a series, which has no stored event of its own, is
/// written: as the occurrence's entry in the series' `recurrenceOverrides`.
#[derive(Clone, Debug, PartialEq)]
pub struct OccurrenceWrite {
    /// The override's key: the occurrence's recurrence id in the series' zone.
    pub key: String,
    /// The occurrence's entry as stored; None when it has no override yet.
    pub existing: Option<serde_json::Map<String, Value>>,
    /// The series is known to have no overrides at all (the first one goes in as the whole map).
    pub no_overrides: bool,
    /// The occurrence as it is now: the series with its override applied.
    pub view: Value,
}

/// A counter proposal read against the calendar.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    /// The stored event written: the event itself, or the series of an occurrence.
    pub id: String,
    pub patch: serde_json::Map<String, Value>,
    pub changes: Vec<(String, String, String)>,
    /// Other changes the proposal asks for ("Title", "Location"…), shown and not applied.
    pub ignored: Vec<String>,
    /// The sender is one of the stored event's participants.
    pub from_participant: bool,
    pub organizer_me: bool,
    /// Attendees to ask again when the proposal moves the event.
    pub asked: Option<Value>,
    /// Set for an occurrence of a series that has no event of its own.
    pub occurrence: Option<OccurrenceWrite>,
}

impl Proposal {
    /// Applying a proposal sends it to every attendee, so it has to come from one of the meeting's
    /// participants (anyone who learned the uid can write one, naming any attendee) and the
    /// user has to organise the stored event (Bulwark canApplyProposal, banner:947-954).
    pub fn can_apply(&self) -> bool { self.organizer_me && self.from_participant && !self.patch.is_empty() }

    /// The update to write: the patch, and the attendees asked again when it moves the event.
    pub fn update(&self) -> serde_json::Map<String, Value> {
        let mut p = self.patch.clone();
        if ["start", "duration", "timeZone", "showWithoutTime"].iter().any(|k| p.contains_key(*k)) {
            if let Some(a) = &self.asked { p.insert("participants".into(), a.clone()); }
        }
        p
    }

    /// Whether the change to a new override goes out in two steps: Stalwart sends a new override
    /// only to attendees who have not answered, so an attendee who answered and is not asked
    /// again would not hear of it. Bulwark's scope editor does this write (recurrence-scope-edit.ts:1054,
    /// decided by reachesOnlyUnanswered, calendar-store.ts:389); its banner does not (one write,
    /// handleApplyProposal passes no asOrganizer), so this follows the editor, not the banner.
    pub fn two_step(&self) -> bool {
        let Some(w) = &self.occurrence else { return false };
        if w.existing.is_some() { return false; }
        let mut after = w.view.clone();
        if let Some(ps) = self.update().get("participants") { after["participants"] = ps.clone(); }
        has_answered_attendees(&after)
    }
}

/// Whether an attendee other than the organizer has answered with something but a refusal
/// (Bulwark hasAnsweredAttendees, calendar-participants.ts:271).
fn has_answered_attendees(ev: &Value) -> bool {
    let org = stored_organizer(ev);
    ev["participants"].as_object().is_some_and(|o| o.values().any(|p| {
        let is_org = is_organizer(ev, p) || (org.is_some() && participant_email(p) == org);
        !is_org && !matches!(p["participationStatus"].as_str().unwrap_or(""), "" | "needs-action" | "declined")
    }))
}

/// An RFC 6901 token.
fn pointer_token(k: &str) -> String { k.replace('~', "~0").replace('/', "~1") }
fn pointer_untoken(k: &str) -> String { k.replace("~1", "/").replace("~0", "~") }

/// `target` with the member at the JSON pointer `key` set, or removed when `value` is null.
fn set_pointer(target: &mut Value, key: &str, value: &Value) {
    let path: Vec<String> = key.split('/').map(pointer_untoken).collect();
    let mut cur = target;
    for (i, name) in path.iter().enumerate() {
        if !cur.is_object() { *cur = json!({}); }
        let o = cur.as_object_mut().unwrap();
        if i + 1 == path.len() {
            if value.is_null() { o.remove(name); } else { o.insert(name.clone(), value.clone()); }
            return;
        }
        if value.is_null() && !o.get(name).is_some_and(|v| v.is_object()) { return; }
        cur = o.entry(name.clone()).or_insert_with(|| json!({}));
    }
}

/// The occurrence's override applied to the series (an RFC 8984 PatchObject: each key a pointer,
/// null removing). A whole `participants` map is completed from the series' participant with the
/// same id or address: the override decides who takes part, the series fills in the rest
/// (Bulwark applyOverridePatch / mergeOverrideParticipants, recurrence-instances.ts:280-360).
fn apply_override(view: &mut Value, entry: &serde_json::Map<String, Value>) {
    let mut keys: Vec<&String> = entry.keys().filter(|k| !matches!(k.as_str(), "excluded" | "updated")).collect();
    keys.sort_by_key(|k| k.split('/').count());
    for k in keys {
        let v = &entry[k];
        if k == "participants" && v.is_object() {
            let series = view["participants"].as_object().cloned().unwrap_or_default();
            let mut merged = serde_json::Map::new();
            for (id, p) in v.as_object().unwrap() {
                let addr = participant_email(p);
                let found = if series.contains_key(id) { Some(id.clone()) }
                    else { series.iter().find(|(_, sp)| addr.is_some() && participant_email(sp) == addr).map(|(i, _)| i.clone()) };
                let mut m = found.as_ref().and_then(|f| series[f].as_object().cloned()).unwrap_or_default();
                if let Some(po) = p.as_object() { for (pk, pv) in po { if !pv.is_null() { m.insert(pk.clone(), pv.clone()); } } }
                merged.insert(found.unwrap_or_else(|| id.clone()), Value::Object(m));
            }
            view["participants"] = Value::Object(merged);
        } else {
            set_pointer(view, k, v);
        }
    }
}

/// The proposal as the stored event's (or occurrence's) own: the proposed time in the occurrence's zone, so that the
/// same moment in another zone (or UTC) is no change and a time that moves does not move the
/// occurrence's zone with it; a proposal without a zone is read in the occurrence's. All-day
/// occurrences and zones that cannot be read are left as they are.
fn in_occurrence_zone(view: &Value, counter: &Value) -> Value {
    use crate::zone::Tz;
    let mut c = counter.clone();
    if view["showWithoutTime"] == true || c["showWithoutTime"] == true { return c; }
    let Some(vz) = view["timeZone"].as_str().filter(|z| !z.is_empty()) else { return c };
    let Some(start) = c["start"].as_str().map(String::from) else { return c };
    let utc = |z: &str| z.eq_ignore_ascii_case("utc") || z.eq_ignore_ascii_case("etc/utc");
    let cz = match c["timeZone"].as_str().filter(|z| !z.is_empty()) {
        Some(z) if utc(z) => "UTC".to_string(),
        Some(z) => z.to_string(),
        None if start.ends_with('Z') => "UTC".to_string(),
        None => vz.to_string(),
    };
    if cz != vz {
        if cz.parse::<Tz>().is_err() || vz.parse::<Tz>().is_err() { return c; }
        c["start"] = json!(move_local(start.get(..19).unwrap_or(&start), &cz, vz));
    }
    c["timeZone"] = json!(vz);
    c
}

/// The series an occurrence belongs to, when the calendar holds no event of its own for it:
/// (the series, the occurrence's override key, its override entry if it has one). None for an
/// occurrence the series excludes or does not have, a series whose overrides were not read (a
/// whole-map write would drop the ones there are) and one that is not a series (Bulwark's
/// counterTarget finds only occurrences the calendar shows, and an excluded one is not shown).
fn series_occurrence<'a>(events: &'a [Value], counter: &Value) -> Option<(&'a Value, String, Option<serde_json::Map<String, Value>>)> {
    let uid = counter["uid"].as_str()?;
    if counter["recurrenceId"].is_null() { return None; }
    let series = events.iter().find(|e| e["uid"].as_str() == Some(uid) && e["recurrenceId"].is_null()
        && e["recurrenceRules"].as_array().is_some_and(|r| !r.is_empty()))?;
    let overrides = series.get("recurrenceOverrides")?;
    let key = recurrence_id_in_zone_of(series, counter)?;
    let entry = overrides.as_object().and_then(|o| o.get(&key)).and_then(|e| e.as_object()).cloned();
    if entry.as_ref().is_some_and(|e| e.get("excluded") == Some(&json!(true))) { return None; }
    let listed = match &series["excludedRecurrenceIds"] {
        Value::Array(a) => a.iter().any(|v| v.as_str().is_some_and(|v| v.get(..19).unwrap_or(v) == key)),
        Value::Object(o) => o.contains_key(&key),
        _ => false,
    };
    if listed { return None; }
    if entry.is_none() {
        // the rules have to give it
        use crate::recurrence::{occurrences, parse_local};
        let at = parse_local(&key)?;
        let mut bare = series.clone();
        bare.as_object_mut()?.remove("recurrenceOverrides");
        let one = chrono::Duration::seconds(1);
        if !occurrences(&bare, at - one, at + one).iter().any(|o| o.start == at && o.rid.as_deref() == Some(key.as_str())) { return None; }
    }
    Some((series, key, entry))
}

/// The occurrence as it is now: the series' own fields at the occurrence's start, the override on top.
fn occurrence_view(series: &Value, key: &str, entry: Option<&serde_json::Map<String, Value>>) -> Value {
    let mut v = series.clone();
    if let Some(o) = v.as_object_mut() {
        for k in ["recurrenceRules", "excludedRecurrenceRules", "recurrenceOverrides", "excludedRecurrenceIds"] { o.remove(k); }
    }
    v["recurrenceId"] = json!(key);
    v["start"] = json!(key);
    if let Some(e) = entry { apply_override(&mut v, e); }
    v
}

/// What a new override copies from its occurrence unless the change sets it itself: Stalwart
/// stores an override as a VEVENT with only the override's own properties, so without these the
/// occurrence would lose its title, place and attendees for other clients (Bulwark
/// NEW_OVERRIDE_COPIED_KEYS and NEW_OVERRIDE_SERIES_KEYS, recurrence-instances.ts:615-640).
const NEW_OVERRIDE_COPIED: [&str; 15] = ["title", "description", "descriptionContentType", "locations", "virtualLocations", "links", "keywords",
    "categories", "color", "locale", "status", "freeBusyStatus", "alerts", "participants", "sequence"];
/// Series keys and per-event metadata that are not an occurrence's own (Bulwark SERIES_KEYS and
/// EVENT_METADATA_KEYS, recurrence-instances.ts:58-95).
const NOT_PER_OCCURRENCE: [&str; 28] = ["@type", "method", "organizerCalendarAddress", "privacy", "prodId", "recurrenceId", "recurrenceIdTimeZone",
    "sentBy", "uid", "recurrenceOverrides", "recurrenceRule", "recurrenceRules", "excludedRecurrenceRule", "excludedRecurrenceRules",
    "id", "baseEventId", "calendarIds", "isDraft", "isOrigin", "utcStart", "utcEnd", "useDefaultAlerts", "mayInviteSelf", "mayInviteOthers",
    "hideAttendees", "excludedRecurrenceIds", "updated", "excluded"];
const NEW_OVERRIDE_SERIES: [&str; 2] = ["privacy", "organizerCalendarAddress"];

/// The override entry to write: the occurrence's stored entry (or, for a new one, its start,
/// duration and details), and with `patch` the proposed changes on top. `series_keys` leaves out
/// the series' privacy and organizer when false, which Stalwart 1.0 refuses inside an override.
fn override_entry(w: &OccurrenceWrite, patch: Option<&serde_json::Map<String, Value>>, series_keys: bool) -> serde_json::Map<String, Value> {
    let mut e = match &w.existing {
        Some(x) => {
            let mut x = x.clone();
            x.remove("updated");
            if !series_keys {
                // Stalwart 1.0 refuses the series' and the event's own keys inside an override
                // (Bulwark withoutOverrideSeriesKeys / buildOccurrencePatch)
                x.retain(|k, _| {
                    let first = k.split('/').next().unwrap_or("");
                    !NOT_PER_OCCURRENCE.contains(&first) && !(k.starts_with("participants/") && k.ends_with("/calendarAddress"))
                });
            } else if !x.contains_key("organizerCalendarAddress") && !w.view["organizerCalendarAddress"].is_null() {
                // an existing override names the series' organizer (Bulwark withOverrideOrganizer):
                // 0.16.19 refuses an override without one
                x.insert("organizerCalendarAddress".into(), w.view["organizerCalendarAddress"].clone());
            }
            x
        }
        None => {
            let mut x = serde_json::Map::new();
            x.insert("start".into(), w.view["start"].clone());
            if !w.view["duration"].is_null() { x.insert("duration".into(), w.view["duration"].clone()); }
            let series: &[&str] = if series_keys { &NEW_OVERRIDE_SERIES } else { &[] };
            for k in NEW_OVERRIDE_COPIED.iter().chain(series.iter()) {
                if !w.view[*k].is_null() { x.insert((*k).into(), w.view[*k].clone()); }
            }
            x
        }
    };
    for (k, v) in patch.into_iter().flatten() {
        let below = format!("{k}/");
        e.retain(|x, _| !x.starts_with(&below));
        e.insert(k.clone(), v.clone());
    }
    e
}

pub fn proposal(stored: &[Value], counter: &Value, sender: Option<&str>, mine: &[String], zone: &str) -> Option<Proposal> {
    let s = sender.map(norm_addr).filter(|s| !s.is_empty());
    // the sender must be one of the event's attendees: not its organiser (whose address anyone
    // can put in From), and not one of the user's own addresses
    let is_mine = |a: &str| mine.iter().any(|m| norm_addr(m) == a);
    let from = |target: &Value| s.as_ref().is_some_and(|s| !is_mine(s) && stored_organizer(target).as_deref() != Some(s.as_str())
        && target["participants"].as_object().is_some_and(|o| o.values().any(|p| !is_organizer(target, p) && p["roles"]["attendee"] != false && participant_email(p).as_deref() == Some(s.as_str()))));
    if let Some(target) = counter_target(stored, counter) {
        // a proposal without a zone is read in the event's own, as for an occurrence of a series
        let counter = &in_occurrence_zone(&target, counter);
        let (changes, ignored) = split_changes(proposal_changes(&target, counter, zone));
        return Some(Proposal {
            id: target["id"].as_str()?.to_string(),
            patch: time_only(proposal_patch(&target, counter)),
            changes,
            ignored,
            from_participant: from(&target),
            organizer_me: i_organize(&target, mine),
            asked: participants_asked_again(&target),
            occurrence: None,
        });
    }
    // an occurrence of a series that has no event of its own for it
    let (series, key, entry) = series_occurrence(stored, counter)?;
    let view = occurrence_view(series, &key, entry.as_ref());
    let own = in_occurrence_zone(&view, counter);
    let (changes, ignored) = split_changes(proposal_changes(&view, &own, zone));
    Some(Proposal {
        id: series["id"].as_str()?.to_string(),
        patch: time_only(proposal_patch(&view, &own)),
        changes,
        ignored,
        from_participant: from(&view),
        organizer_me: i_organize(&view, mine),
        asked: participants_asked_again(&view),
        occurrence: Some(OccurrenceWrite { no_overrides: series["recurrenceOverrides"].as_object().is_none_or(|o| o.is_empty()), key, existing: entry, view }),
    })
}

/// What a proposal may change: its time (start, length, zone, all day). Bulwark also applies a
/// proposed title, description, place and meeting link; a COUNTER is the attendee's own text and
/// the change goes to every attendee as the organiser's, so mdmail takes the time only and names
/// the rest as not applied.
pub const PROPOSAL_KEYS: [&str; 4] = ["start", "duration", "timeZone", "showWithoutTime"];

fn time_only(mut p: serde_json::Map<String, Value>) -> serde_json::Map<String, Value> {
    p.retain(|k, _| PROPOSAL_KEYS.contains(&k.as_str()));
    p
}

/// The time change (applied) apart from the other proposed changes (named, not applied).
fn split_changes(all: Vec<(String, String, String)>) -> (Vec<(String, String, String)>, Vec<String>) {
    let (time, other): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| c.0 == "Time");
    (time, other.into_iter().map(|c| c.0).collect())
}

/// The `update` of the series: the occurrence's entry under `recurrenceOverrides/<key>`, or the
/// whole map when it is the first (a pointer into a series with no overrides fails).
fn entry_update(w: &OccurrenceWrite, entry: serde_json::Map<String, Value>, whole_map: bool) -> Value {
    if whole_map { json!({"recurrenceOverrides": {w.key.clone(): entry}}) }
    else { json!({format!("recurrenceOverrides/{}", pointer_token(&w.key)): entry}) }
}

/// The request that applies a proposal: scheduling messages go out, so the attendees hear of the
/// change (Bulwark handleApplyProposal, banner:957-978).
pub fn proposal_request(acc: &str, p: &Proposal) -> Value { proposal_request_with(acc, p, true) }

/// [`proposal_request`], with or without the series' privacy and organizer inside a new override.
pub fn proposal_request_with(acc: &str, p: &Proposal, series_keys: bool) -> Value {
    let update = match &p.occurrence {
        None => json!({p.id.clone(): Value::Object(p.update())}),
        Some(w) => {
            let entry = override_entry(w, Some(&p.update()), series_keys);
            // after a first step the entry is there to point at
            let whole_map = w.existing.is_none() && w.no_overrides && !p.two_step();
            json!({p.id.clone(): entry_update(w, entry, whole_map)})
        }
    };
    json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": true, "update": update}, "s"]])
}

/// The first of two writes for a new override that an attendee who answered would not hear of:
/// the occurrence's override as it is now, with no scheduling messages (Bulwark
/// updateNewOverrideForEveryone, calendar-store.ts:436). The change then goes out as a change of
/// that override. None when one write is enough.
pub fn proposal_prepare_request(acc: &str, p: &Proposal, series_keys: bool) -> Option<Value> {
    let w = p.occurrence.as_ref().filter(|_| p.two_step())?;
    let update = json!({p.id.clone(): entry_update(w, override_entry(w, None, series_keys), w.no_overrides)});
    Some(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": false, "update": update}, "p"]]))
}

fn send_proposal(c: &crate::jmap::Client, p: &Proposal, series_keys: bool) -> Result<(), String> {
    let acc = c.account_for(CAP);
    if let Some(first) = proposal_prepare_request(&acc, p, series_keys) {
        let r = c.call(first)?;
        if let Some(e) = set_failure(&r) { return Err(e); }
    }
    let r = c.call(proposal_request_with(&acc, p, series_keys))?;
    match set_failure(&r) { Some(e) => Err(e), None => Ok(()) }
}

/// Apply the proposal to the stored event, read again as it is now.
pub fn apply_proposal(c: &crate::jmap::Client, counter: &Value, sender: Option<&str>, mine: &[String], zone: &str) -> Result<String, String> {
    let uid = counter["uid"].as_str().ok_or("This proposal names no event.")?;
    let p = proposal(&stored_all(c, uid)?, counter, sender, mine, zone).ok_or("The event is not in your calendar.")?;
    if !p.organizer_me { return Err("You do not organise this event.".into()); }
    if !p.from_participant { return Err("This proposal did not come from one of the event's attendees.".into()); }
    if p.patch.is_empty() { return Err("The event already has these changes.".into()); }
    match send_proposal(c, &p, true) {
        // Stalwart 1.0 refuses the series' keys inside an override: once more without them
        Err(e) if p.occurrence.is_some() && e.to_lowercase().contains("cannot be set inside recurrenceoverrides") => send_proposal(c, &p, false)?,
        r => r?,
    }
    Ok("Proposed changes applied.".into())
}

/// How far the message can be trusted to come from who the calendar data names (Bulwark
/// getInvitationTrustAssessment): `Some((warning, text))` for a caution (false) or a warning
/// (true), None when trusted. `from` is the message's From address, `auth` its topmost
/// Authentication-Results, `mine` the account's own addresses (mail between them is internal).
pub fn trust(ev: &Value, method: &Method, from: Option<&str>, auth: &[crate::auth::AuthResult], has_auth: bool, mine: &[String]) -> Option<(bool, String)> {
    let sender = from.map(norm_addr).filter(|s| !s.is_empty());
    let from_attendee = matches!(method, Method::Reply | Method::Counter | Method::Refresh);
    // a COUNTER may carry the whole attendee list with others' answers in it: the sender is
    // expected to be one of its attendees, not the first who answered
    let attendees: Vec<String> = ev["participants"].as_object().map(|o| o.values().filter(|p| !is_organizer(ev, p)).filter_map(participant_email).map(|e| norm_addr(&e)).collect()).unwrap_or_default();
    let expected = if *method == Method::Counter {
        sender.clone().filter(|s| attendees.contains(s)).or_else(|| attendees.first().cloned())
    } else if from_attendee {
        ev["participants"].as_object().and_then(|o| o.values().find(|p| p["roles"]["owner"] != true && p["participationStatus"].as_str().is_some_and(|s| s != "needs-action")).and_then(participant_email))
    } else { organizer(ev).map(|o| o.1).filter(|e| !e.is_empty()) }.map(|e| norm_addr(&e));
    let verified = sender.as_deref().is_some_and(|s| crate::auth::aligned_pass(auth, s));
    let failed = crate::auth::failure(auth, verified);
    let mismatch = matches!((&sender, &expected), (Some(s), Some(e)) if s != e);
    let sd = sender.as_deref().and_then(crate::auth::domain_of);
    let internal = !has_auth && sd.as_ref().is_some_and(|d| mine.iter().any(|m| crate::auth::domain_of(m).as_ref() == Some(d)));
    let (s, e) = (sender.clone().unwrap_or_default(), expected.clone().unwrap_or_default());
    let mismatch_text = if from_attendee { format!("This response was sent from {s}, while the attendee answering in the calendar data is {e}") }
        else { format!("This invitation was sent from {s}, while the organiser listed in the calendar data is {e}") };
    if mismatch && (failed || !verified) { return Some((true, format!("{mismatch_text}, and the message could not be verified."))); }
    if failed { return Some((true, "Mail authentication checks for this invitation failed. Treat calendar actions with caution.".into())); }
    if mismatch { return Some((false, format!("{mismatch_text}."))); }
    if *method != Method::Unknown && !internal && !verified {
        return Some((false, "This invitation does not include verified mail authentication. Confirm the details with the organiser if anything looks unusual.".into()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev() -> Value {
        json!({"@type": "Event", "uid": "u1", "title": "Planning", "start": "2026-11-17T10:00:00", "timeZone": "Europe/Berlin", "duration": "PT1H30M",
            "locations": {"l1": {"name": "Room 4"}},
            "participants": {
                "o": {"name": "Olga", "calendarAddress": "mailto:olga@acme.com", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
                "m": {"calendarAddress": "mailto:Me@x.org", "roles": {"attendee": true}, "participationStatus": "needs-action"}
            }})
    }

    #[test]
    fn finds_the_calendar_part() {
        let m = json!({"attachments": [{"blobId": "b1", "type": "application/pdf", "name": "a.pdf"}, {"blobId": "b2", "type": "text/calendar", "name": "invite.ics"}]});
        assert_eq!(find_part(&m).unwrap()["blobId"], "b2");
        let inline = json!({"attachments": [], "textBody": [{"partId": "1", "blobId": "t", "type": "text/plain"}, {"partId": "2", "blobId": "c", "type": "TEXT/CALENDAR; method=REQUEST"}]});
        assert_eq!(find_part(&inline).unwrap()["blobId"], "c");
        assert_eq!(find_part(&json!({"attachments": [{"blobId": "x", "name": "MEETING.ICS", "type": "application/octet-stream"}]})).unwrap()["blobId"], "x");
        assert!(find_part(&json!({"attachments": []})).is_none());
    }

    #[test]
    fn method_order() {
        assert_eq!(method_from_ics("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT"), Method::Request);
        assert_eq!(method_from_ics("method;x=1:Cancel\n"), Method::Cancel);
        assert_eq!(method_from_ics("METHODICAL:REPLY\nSUMMARY:x"), Method::Unknown);
        assert_eq!(method(&ev(), Some("METHOD:CANCEL")), Method::Cancel);
        assert_eq!(method(&json!({"method": "reply"}), Some("METHOD:REQUEST")), Method::Reply);
        assert_eq!(method(&ev(), None), Method::Request);
        assert_eq!(method(&json!({"status": "cancelled"}), None), Method::Cancel);
        let reply = json!({"participants": {"a": {"roles": {"attendee": true}, "participationStatus": "accepted"}}});
        assert_eq!(method(&reply, None), Method::Reply);
    }

    #[test]
    fn people() {
        let e = ev();
        assert_eq!(organizer(&e), Some(("Olga".into(), "olga@acme.com".into())));
        assert_eq!(my_participant(&e, &["me@x.org".into()]), Some(("m".into(), "needs-action".into())));
        assert!(my_participant(&e, &["olga@acme.com".into()]).is_some(), "an organizer who also attends answers");
        assert!(i_organize(&e, &["OLGA@acme.com".into()]));
        let only_owner = json!({"participants": {"o": {"email": "o@x", "roles": {"owner": true}}}});
        assert!(my_participant(&only_owner, &["o@x".into()]).is_none());
        let stalwart = json!({"organizerCalendarAddress": "mailto:boss@x.org", "participants": {"b": {"calendarAddress": "mailto:boss@x.org", "name": "Boss"}}});
        assert_eq!(organizer(&stalwart), Some(("Boss".into(), "boss@x.org".into())));
    }

    #[test]
    fn a_guest_marked_as_chair_is_not_the_organizer() {
        use crate::auth::parse;
        // ATTENDEE;ROLE=CHAIR as Stalwart 1.3 and 1.4 (through jmap_compat) hand it over; the guest comes first
        let e = json!({"@type": "Event", "uid": "u", "organizerCalendarAddress": "mailto:boss@acme.com", "participants": {
            "a": {"calendarAddress": "mailto:guest@evil.net", "roles": {"chair": true}, "participationStatus": "needs-action"},
            "b": {"calendarAddress": "mailto:boss@acme.com", "roles": {"owner": true}}}});
        let guest = ["guest@evil.net".to_string()];
        assert_eq!(organizer(&e).unwrap().1, "boss@acme.com");
        assert_eq!(my_participant(&e, &guest), Some(("a".into(), "needs-action".into())), "the chair can answer");
        assert!(!i_organize(&e, &guest));
        let warned = |e: &Value| trust(e, &Method::Request, Some("guest@evil.net"), &parse("mx; spf=pass smtp.mailfrom=x@evil.net"), true, &[]).is_some();
        assert!(warned(&e), "a chair who sends it is not the organizer it names");
        // also when the organizer is not among the participants
        let mut alone = e.clone();
        alone["participants"].as_object_mut().unwrap().remove("b");
        assert_eq!(organizer(&alone).unwrap().1, "boss@acme.com");
        assert!(warned(&alone) && my_participant(&alone, &guest).is_some());
        // a chair is all there is to go by
        alone.as_object_mut().unwrap().remove("organizerCalendarAddress");
        assert!(i_organize(&alone, &guest));
    }

    #[test]
    fn several_own_addresses_invited_picks_answered_and_answers_right_participant() {
        let ev = json!({
            "id": "ev1", "uid": "u1",
            "participants": {
                "a_team": {"calendarAddress": "mailto:team@example.com", "roles": {"attendee": true}, "participationStatus": "needs-action"},
                "b_me": {"calendarAddress": "mailto:me@example.com", "roles": {"attendee": true}, "participationStatus": "accepted"}
            }
        });
        assert_eq!(my_participant(&ev, &["team@example.com".into(), "me@example.com".into()]), Some(("b_me".into(), "accepted".into())));
        // Changing an answer on the stored copy patches b_me (the answered participant), not a_team.
        let patched = std::sync::Arc::new(std::sync::Mutex::new(Value::Null));
        let log = patched.clone();
        let ev_stored = ev.clone();
        let c = crate::jmap::Client::fake("https://mx.test", "acc", &[CAP], move |calls| {
            let m = calls[0][0].as_str().unwrap();
            let res = match m {
                "CalendarEvent/query" => vec![
                    json!(["CalendarEvent/query", {"ids": ["ev1"]}, "q"]),
                    json!(["CalendarEvent/get", {"list": [ev_stored]}, "g"]),
                ],
                "CalendarEvent/set" => {
                    *log.lock().unwrap() = calls[0][1]["update"]["ev1"].clone();
                    vec![json!(["CalendarEvent/set", {"updated": {"ev1": null}}, "s"])]
                }
                other => panic!("unexpected {other}"),
            };
            Ok(res)
        });
        answer(&c, &ev, &["team@example.com".into(), "me@example.com".into()], "declined").unwrap();
        assert_eq!(*patched.lock().unwrap(), json!({"participants/b_me/participationStatus": "declined"}));

        // When neither answered, the first address in `mine` is picked and answered.
        let mut open = ev;
        open["participants"]["b_me"]["participationStatus"] = json!("needs-action");
        assert_eq!(my_participant(&open, &["me@example.com".into(), "team@example.com".into()]), Some(("b_me".into(), "needs-action".into())));
        assert_eq!(my_participant(&open, &["team@example.com".into(), "me@example.com".into()]), Some(("a_team".into(), "needs-action".into())));
    }

    #[test]
    fn summary_text() {
        assert_eq!(duration_secs("PT1H30M"), Some(5400));
        assert_eq!(duration_secs("P1DT2H"), Some(93_600));
        assert_eq!(duration_secs("P2W"), Some(1_209_600));
        assert_eq!(duration_secs("1H"), None);
        assert_eq!(when(&ev(), "Europe/Berlin"), "Tue 17 Nov 2026, 10:00 – 11:30");
        assert_eq!(when(&ev(), "America/New_York"), "Tue 17 Nov 2026, 10:00 – 11:30 (Europe/Berlin)");
        let all_day = json!({"start": "2026-11-17T00:00:00", "showWithoutTime": true, "duration": "P1D"});
        assert_eq!(when(&all_day, "X"), "Tue 17 Nov 2026, all day");
        let two = json!({"start": "2026-11-17T00:00:00", "showWithoutTime": true, "duration": "P2D"});
        assert_eq!(when(&two, "X"), "Tue 17 Nov 2026 – Wed 18 Nov 2026");
        assert_eq!(location(&ev()), "Room 4");
        assert_eq!(status_label("tentative"), "Tentative");
    }

    #[test]
    fn trust_assessment() {
        use crate::auth::parse;
        let e = ev();
        let good = parse("mx; dkim=pass header.d=acme.com; dmarc=pass");
        assert_eq!(trust(&e, &Method::Request, Some("olga@acme.com"), &good, true, &[]), None);
        let (warn, t) = trust(&e, &Method::Request, Some("olga@evil.net"), &parse("mx; spf=pass smtp.mailfrom=x@evil.net"), true, &[]).unwrap();
        assert!(!warn, "an aligned pass for a different sender is a caution: {t}");
        assert!(t.contains("olga@evil.net") && t.contains("olga@acme.com"));
        let (warn, t) = trust(&e, &Method::Request, Some("olga@evil.net"), &parse("mx; spf=none"), true, &[]).unwrap();
        assert!(warn && t.ends_with("could not be verified."), "spoofed organizer");
        assert!(trust(&e, &Method::Request, Some("olga@acme.com"), &parse("mx; dmarc=fail"), true, &[]).unwrap().0);
        let (warn, _) = trust(&e, &Method::Request, Some("olga@acme.com"), &[], false, &[]).unwrap();
        assert!(!warn, "no authentication at all is a caution");
        assert_eq!(trust(&e, &Method::Request, Some("olga@acme.com"), &[], false, &["me@acme.com".into()]), None, "internal mail");
    }

    #[test]
    fn a_counter_with_the_whole_attendee_list_is_judged_by_its_sender() {
        use crate::auth::parse;
        // Dan proposes; the COUNTER carries every attendee, Carol's earlier acceptance included
        let mut e = ev();
        e["participants"] = json!({
            "o": {"calendarAddress": "mailto:olga@acme.com", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
            "c": {"calendarAddress": "mailto:carol@acme.com", "roles": {"attendee": true}, "participationStatus": "accepted"},
            "d": {"calendarAddress": "mailto:dan@acme.com", "roles": {"attendee": true}, "participationStatus": "needs-action"}});
        let good = parse("mx; dkim=pass header.d=acme.com; dmarc=pass");
        assert_eq!(trust(&e, &Method::Counter, Some("dan@acme.com"), &good, true, &[]), None, "an attendee of the event, verified");
        // the organiser's address or a stranger is not one of its attendees
        let (_, t) = trust(&e, &Method::Counter, Some("olga@acme.com"), &good, true, &[]).unwrap();
        assert!(t.contains("olga@acme.com"));
        assert!(trust(&e, &Method::Counter, Some("eve@evil.net"), &parse("mx; spf=none"), true, &[]).unwrap().0);
        // unverified: a caution
        assert!(!trust(&e, &Method::Counter, Some("dan@acme.com"), &[], false, &[]).unwrap().0);
        // a REPLY is still judged by its answering attendee
        assert!(trust(&e, &Method::Reply, Some("dan@acme.com"), &good, true, &[]).is_some());
    }

    #[test]
    fn import_and_patch_shapes() {
        let mut e = ev();
        e["id"] = json!("x");
        e["method"] = json!("request");
        let i = importable(&e, "cal1");
        assert!(i.get("id").is_none() && i.get("method").is_none());
        assert_eq!(i["calendarIds"], json!({"cal1": true}));
        assert_eq!(i["uid"], "u1");
        assert_eq!(rsvp_patch("a/b~c", "accepted"), json!({"participants/a~1b~0c/participationStatus": "accepted"}));
    }

    // ---- G-002: cancellations

    fn stored(id: &str, seq: i64) -> Value {
        json!({"id": id, "uid": "u1", "sequence": seq, "organizerCalendarAddress": "mailto:Olga@acme.com", "start": "2026-11-17T10:00:00", "timeZone": "Europe/Berlin",
            "participants": {"o": {"calendarAddress": "mailto:olga@acme.com", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
                "a": {"calendarAddress": "mailto:ann@example.test", "roles": {"attendee": true}, "participationStatus": "accepted"}}})
    }

    #[test]
    fn cancellation_of_the_whole_meeting() {
        let cancel = json!({"uid": "u1", "sequence": 1});
        assert_eq!(plan_cancellation(&[stored("e1", 0)], &cancel), Removal::Delete(vec!["e1".into()]));
        assert_eq!(plan_cancellation(&[stored("e1", 1)], &cancel), Removal::Delete(vec!["e1".into()]), "the same sequence applies");
        assert_eq!(plan_cancellation(&[stored("e1", 2)], &cancel), Removal::Outdated, "a newer stored copy is kept");
        assert_eq!(plan_cancellation(&[], &cancel), Removal::Nothing);
        assert_eq!(plan_cancellation(&[stored("e1", 0)], &json!({"sequence": 1})), Removal::Nothing, "no uid");
        let mut other = stored("e2", 0);
        other["uid"] = json!("u2");
        assert_eq!(plan_cancellation(&[other, stored("e1", 0)], &cancel), Removal::Delete(vec!["e1".into()]));
    }

    #[test]
    fn cancellation_of_one_occurrence() {
        let mut series = stored("s1", 0);
        series["recurrenceRules"] = json!([{"frequency": "weekly"}]);
        series["recurrenceOverrides"] = Value::Null;
        let cancel = json!({"uid": "u1", "recurrenceId": "2026-11-24T10:00:00", "timeZone": "Europe/Berlin", "sequence": 1});
        // no overrides yet: the whole map is written
        match plan_cancellation(&[series.clone()], &cancel) {
            Removal::Exclude { id, patch } => {
                assert_eq!(id, "s1");
                assert_eq!(Value::Object(patch), json!({"recurrenceOverrides": {"2026-11-24T10:00:00": {"excluded": true}}}));
            }
            r => panic!("{r:?}"),
        }
        // overrides there: one pointer into the map
        series["recurrenceOverrides"] = json!({"2026-12-01T10:00:00": {"title": "x"}});
        match plan_cancellation(&[series.clone()], &cancel) {
            Removal::Exclude { patch, .. } => assert_eq!(Value::Object(patch), json!({"recurrenceOverrides/2026-11-24T10:00:00": {"excluded": true}})),
            r => panic!("{r:?}"),
        }
        // the cancellation's id is read in the series' zone
        let utc = json!({"uid": "u1", "recurrenceId": "2026-11-24T09:00:00", "timeZone": "UTC"});
        match plan_cancellation(&[series.clone()], &utc) {
            Removal::Exclude { patch, .. } => assert!(patch.contains_key("recurrenceOverrides/2026-11-24T10:00:00"), "{patch:?}"),
            r => panic!("{r:?}"),
        }
        // already excluded, newer override, overrides unknown
        series["recurrenceOverrides"] = json!({"2026-11-24T10:00:00": {"excluded": true}});
        assert_eq!(plan_cancellation(&[series.clone()], &cancel), Removal::Nothing);
        series["recurrenceOverrides"] = json!({"2026-11-24T10:00:00": {"sequence": 5}});
        assert_eq!(plan_cancellation(&[series.clone()], &cancel), Removal::Outdated);
        series.as_object_mut().unwrap().remove("recurrenceOverrides");
        assert_eq!(plan_cancellation(&[series.clone()], &cancel), Removal::Nothing, "overrides not read");
        // an occurrence stored on its own is deleted, a newer one is kept
        let mut own = stored("o1", 0);
        own["recurrenceId"] = json!("2026-11-24T10:00:00");
        assert_eq!(plan_cancellation(&[own.clone()], &cancel), Removal::Delete(vec!["o1".into()]));
        own["sequence"] = json!(3);
        assert_eq!(plan_cancellation(&[own], &cancel), Removal::Outdated);
        assert!(same_recurrence_id(&json!({"recurrenceId": "2026-11-24T10:00:00", "timeZone": "Europe/Berlin"}), &utc));
        assert!(!same_recurrence_id(&json!({"timeZone": "Europe/Berlin"}), &utc));
    }

    #[test]
    fn only_the_organizer_removes() {
        let e = stored("e1", 0);
        assert!(from_organizer_of(&[e.clone()], Some("OLGA@acme.com")));
        assert!(!from_organizer_of(&[e.clone()], Some("ann@example.test")), "an attendee cannot cancel");
        assert!(!from_organizer_of(&[e.clone()], None));
        assert!(!from_organizer_of(&[], Some("olga@acme.com")));
        let cancel = json!({"uid": "u1", "sequence": 1, "organizerCalendarAddress": "mailto:ann@example.test"});
        let p = cancel_plan(&[e.clone()], &cancel, Some("ann@example.test"));
        assert!(p.removable() && !p.from_organizer, "the organizer written in the cancellation does not count");
        assert!(cancel_notice(&p, true, "ann@example.test").unwrap().contains("organised by olga@acme.com"));
        let p = cancel_plan(&[e], &cancel, Some("olga@acme.com"));
        assert_eq!(cancel_notice(&p, true, "olga@acme.com"), None);
        assert!(cancel_notice(&p, false, "olga@acme.com").unwrap().contains("could not be verified"));
        assert_eq!(cancel_notice(&cancel_plan(&[], &cancel, Some("olga@acme.com")), false, "x"), None, "nothing to remove, nothing to say");
    }

    #[test]
    fn removal_request_shapes() {
        let del = removal_request("acc", &Removal::Delete(vec!["e1".into(), "e2".into()])).unwrap();
        assert_eq!(del[0][0], "CalendarEvent/set");
        assert_eq!(del[0][1]["sendSchedulingMessages"], false, "the organizer cancelled it, nobody to tell");
        assert_eq!(del[0][1]["destroy"], json!(["e1", "e2"]));
        let mut patch = serde_json::Map::new();
        patch.insert("recurrenceOverrides/k".into(), json!({"excluded": true}));
        let ex = removal_request("acc", &Removal::Exclude { id: "s1".into(), patch }).unwrap();
        assert_eq!(ex[0][1]["update"]["s1"]["recurrenceOverrides/k"], json!({"excluded": true}));
        assert_eq!(ex[0][1]["sendSchedulingMessages"], false);
        assert!(removal_request("acc", &Removal::Outdated).is_none() && removal_request("acc", &Removal::Nothing).is_none());
        assert_eq!(set_failure(&[json!(["CalendarEvent/set", {"destroyed": ["e1"]}, "s"])]), None);
        assert!(set_failure(&[json!(["CalendarEvent/set", {"notDestroyed": {"e1": {"type": "forbidden"}}}, "s"])]).is_some());
    }

    // ---- G-001: counter proposals

    fn counter() -> Value {
        json!({"uid": "u1", "title": "Planning", "start": "2026-11-17T14:00:00", "timeZone": "Europe/Berlin", "duration": "PT1H30M",
            "locations": {"l1": {"name": "Room 4"}}})
    }

    #[test]
    fn counter_proposal_patch_and_changes() {
        let cur = ev();
        let prop = counter();
        let patch = proposal_patch(&cur, &prop);
        assert_eq!(Value::Object(patch.clone()), json!({"start": "2026-11-17T14:00:00"}), "only what differs");
        let ch = proposal_changes(&cur, &prop, "Europe/Berlin");
        assert_eq!(ch, vec![("Time".to_string(), "Tue 17 Nov 2026, 10:00 – 11:30".to_string(), "Tue 17 Nov 2026, 14:00 – 15:30".to_string())]);
        assert!(proposal_patch(&cur, &cur).is_empty());
        let mut moved_zone = prop.clone();
        moved_zone["timeZone"] = Value::Null;
        assert_eq!(proposal_patch(&cur, &moved_zone)["timeZone"], Value::Null);
        let mut place = prop.clone();
        place["start"] = cur["start"].clone();
        place["locations"] = json!({"l2": {"name": "Cafe"}});
        place["title"] = json!("Planning II");
        assert!(proposal_patch(&cur, &place).contains_key("locations"));
        let labels: Vec<String> = proposal_changes(&cur, &place, "Europe/Berlin").into_iter().map(|c| c.0).collect();
        assert_eq!(labels, ["Title", "Location"]);
    }

    #[test]
    fn stored_copies_are_read_with_what_the_parsed_message_carries() {
        // all properties, none named: a named get loses recurrenceRules on this Stalwart
        let req = stored_request("a1", "uid-1");
        assert!(req[1][1].get("properties").is_none(), "the get names no properties");
        assert_eq!(req[0][1]["filter"]["uid"], "uid-1");
        // a counter that repeats the stored event, content type included, changes nothing
        let mut cur = ev();
        cur["description"] = json!("Agenda");
        cur["descriptionContentType"] = json!("text/plain");
        let prop = cur.clone();
        assert!(proposal_patch(&cur, &prop).is_empty());
        // and read without the property (the bug) it would have looked like a change
        let mut unread = cur.clone();
        unread.as_object_mut().unwrap().remove("descriptionContentType");
        assert!(proposal_patch(&unread, &prop).contains_key("descriptionContentType"));
    }

    #[test]
    fn a_failed_removal_stops_being_offered_when_the_event_is_gone_or_newer() {
        assert_eq!(removal_after_error(ERR_GONE), Some(Removal::Nothing));
        assert_eq!(removal_after_error(ERR_OUTDATED), Some(Removal::Outdated));
        assert_eq!(removal_after_error("Server unavailable"), None);
    }

    #[test]
    fn counter_target_is_the_named_occurrence() {
        let mut series = ev();
        series["id"] = json!("s1");
        series["recurrenceRules"] = json!([{"frequency": "weekly"}]);
        let mut occ = ev();
        occ["id"] = json!("o1");
        occ["recurrenceId"] = json!("2026-11-24T10:00:00");
        let all = [occ.clone(), series.clone()];
        assert_eq!(counter_target(&all, &counter()).unwrap()["id"], "s1", "a proposal for the whole meeting");
        let mut one = counter();
        one["recurrenceId"] = json!("2026-11-24T10:00:00");
        assert_eq!(counter_target(&all, &one).unwrap()["id"], "o1");
        one["recurrenceId"] = json!("2026-12-01T10:00:00");
        assert!(counter_target(&all, &one).is_none(), "not applied to another occurrence");
        assert!(counter_target(&[occ], &counter()).is_none(), "series not in the calendar");
        assert!(counter_target(&all, &json!({"uid": "zz"})).is_none());
    }

    #[test]
    fn proposal_is_applied_only_by_the_organizer_for_a_participant() {
        let mut target = ev();
        target["id"] = json!("e1");
        target["organizerCalendarAddress"] = json!("mailto:me@x.org");
        target["participants"] = json!({
            "o": {"calendarAddress": "mailto:me@x.org", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
            "a": {"calendarAddress": "mailto:ann@example.test", "roles": {"attendee": true}, "participationStatus": "accepted"},
            "b": {"calendarAddress": "mailto:bob@example.test", "roles": {"attendee": true}, "participationStatus": "needs-action"}});
        let mine = vec!["me@x.org".to_string()];
        let p = proposal(&[target.clone()], &counter(), Some("Ann@example.test"), &mine, "Europe/Berlin").unwrap();
        assert!(p.organizer_me && p.from_participant && p.can_apply());
        assert_eq!(p.id, "e1");
        // a stranger writes a proposal naming any attendee
        let s = proposal(&[target.clone()], &counter(), Some("eve@evil.net"), &mine, "Europe/Berlin").unwrap();
        assert!(!s.from_participant && !s.can_apply());
        // not the organizer: nothing to apply
        let n = proposal(&[target.clone()], &counter(), Some("ann@example.test"), &["ann@example.test".to_string()], "Europe/Berlin").unwrap();
        assert!(!n.can_apply());
        // nothing differs
        let mut same = counter();
        same["start"] = target["start"].clone();
        let z = proposal(&[target.clone()], &same, Some("ann@example.test"), &mine, "Europe/Berlin").unwrap();
        assert!(!z.can_apply());
        // no stored copy
        assert!(proposal(&[], &counter(), Some("ann@example.test"), &mine, "Europe/Berlin").is_none());
        // the request: a move asks the answered attendees again, the organizer and needs-action stay
        let req = proposal_request("acc", &p);
        assert_eq!(req[0][1]["sendSchedulingMessages"], true, "the attendees hear of it");
        let up = &req[0][1]["update"]["e1"];
        assert_eq!(up["start"], "2026-11-17T14:00:00");
        assert_eq!(up["participants"]["a"]["participationStatus"], "needs-action");
        assert_eq!(up["participants"]["o"]["participationStatus"], "accepted");
        assert_eq!(up["participants"]["b"]["participationStatus"], "needs-action");
        // a change that does not move the event keeps the answers
        let mut title = counter();
        title["start"] = target["start"].clone();
        title["title"] = json!("Planning II");
        let t = proposal(&[target.clone()], &title, Some("ann@example.test"), &mine, "Europe/Berlin").unwrap();
        // only the time is taken from a proposal: a new title is named and not applied
        assert!(t.patch.is_empty() && !t.can_apply());
        assert_eq!(t.ignored, ["Title"]);
        let mut both = counter();
        both["title"] = json!("Planning II");
        both["description"] = json!("Bring the contract.");
        let b = proposal(&[target.clone()], &both, Some("ann@example.test"), &mine, "Europe/Berlin").unwrap();
        assert_eq!(Value::Object(b.patch.clone()), json!({"start": "2026-11-17T14:00:00"}));
        assert_eq!(b.ignored, ["Title", "Description"]);
        assert_eq!(proposal_request("acc", &b)[0][1]["update"]["e1"].get("title"), None);
        // the organiser's own address, or one of the user's, is no attendee to take a proposal from
        let o = proposal(&[target.clone()], &counter(), Some("me@x.org"), &["me@x.org".to_string()], "Europe/Berlin").unwrap();
        assert!(!o.from_participant && !o.can_apply(), "From: the user");
        let o = proposal(&[target.clone()], &counter(), Some("me@x.org"), &["other@x.org".to_string()], "Europe/Berlin").unwrap();
        assert!(!o.from_participant, "From: the organiser");
        let o = proposal(&[target], &counter(), Some("ann@example.test"), &["me@x.org".to_string(), "ann@example.test".to_string()], "Europe/Berlin").unwrap();
        assert!(!o.from_participant, "From: an address of the user's own");
    }

    #[test]
    fn asked_again_needs_an_answer_to_ask_for() {
        let mut e = ev();
        e["participants"]["m"]["participationStatus"] = json!("needs-action");
        assert!(participants_asked_again(&e).is_none(), "the organizer's own entry stays and nobody else has answered");
    }

    // ---- G-001: a proposal for one occurrence of a series

    fn series() -> Value {
        let mut s = ev();
        s["id"] = json!("s1");
        s["recurrenceRules"] = json!([{"frequency": "weekly"}]);
        s["recurrenceOverrides"] = Value::Null;
        s["organizerCalendarAddress"] = json!("mailto:me@x.org");
        s["participants"] = json!({
            "o": {"calendarAddress": "mailto:me@x.org", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
            "a": {"calendarAddress": "mailto:ann@example.test", "roles": {"attendee": true}, "participationStatus": "accepted"},
            "b": {"calendarAddress": "mailto:bob@example.test", "roles": {"attendee": true}, "participationStatus": "needs-action"}});
        s
    }

    fn one(rid: &str, start: &str) -> Value {
        json!({"uid": "u1", "title": "Planning", "recurrenceId": rid, "start": start, "timeZone": "Europe/Berlin", "duration": "PT1H30M",
            "locations": {"l1": {"name": "Room 4"}}})
    }

    fn occ_proposal(stored: &[Value], c: &Value) -> Option<Proposal> {
        proposal(stored, c, Some("ann@example.test"), &["me@x.org".to_string()], "Europe/Berlin")
    }

    #[test]
    fn occurrence_of_a_series_gets_an_override_with_the_proposed_time() {
        let c = one("2026-11-24T10:00:00", "2026-11-24T14:00:00");
        let p = occ_proposal(&[series()], &c).unwrap();
        assert_eq!(p.id, "s1");
        assert!(p.can_apply() && p.occurrence.is_some());
        assert_eq!(Value::Object(p.patch.clone()), json!({"start": "2026-11-24T14:00:00"}));
        assert_eq!(p.changes, vec![("Time".to_string(), "Tue 24 Nov 2026, 10:00 – 11:30".to_string(), "Tue 24 Nov 2026, 14:00 – 15:30".to_string())]);
        assert!(!p.two_step(), "a move asks the answered attendees again, so they are reached by the one write");
        assert!(proposal_prepare_request("acc", &p, true).is_none());
        let req = proposal_request("acc", &p);
        assert_eq!(req[0][1]["sendSchedulingMessages"], true);
        let up = req[0][1]["update"].as_object().unwrap();
        assert_eq!(up.len(), 1, "one write on the series");
        assert_eq!(up["s1"].as_object().unwrap().len(), 1, "the series' own fields are not written, no other occurrence either");
        let entry = &up["s1"]["recurrenceOverrides"]["2026-11-24T10:00:00"];
        assert_eq!(entry["start"], "2026-11-24T14:00:00");
        assert_eq!(entry["duration"], "PT1H30M");
        assert_eq!(entry["title"], "Planning", "a new override keeps what the occurrence has");
        assert_eq!(entry["locations"]["l1"]["name"], "Room 4");
        assert_eq!(entry["organizerCalendarAddress"], "mailto:me@x.org");
        assert_eq!(entry["participants"]["a"]["participationStatus"], "needs-action", "asked to answer again");
        assert_eq!(entry["participants"]["o"]["participationStatus"], "accepted");
        assert!(entry.get("recurrenceRules").is_none() && entry.get("timeZone").is_none());
        // Stalwart 1.0 refuses the series keys inside an override
        let bare = proposal_request_with("acc", &p, false);
        assert!(bare[0][1]["update"]["s1"]["recurrenceOverrides"]["2026-11-24T10:00:00"].get("organizerCalendarAddress").is_none());
    }

    #[test]
    fn a_change_that_keeps_the_answers_is_written_in_two_steps() {
        let mut c = one("2026-11-24T10:00:00", "2026-11-24T10:00:00");
        c["title"] = json!("Planning II");
        c["locations"] = json!({"l2": {"name": "Cafe"}});
        let mut s = series();
        s["recurrenceOverrides"] = json!({"2026-12-01T10:00:00": {"excluded": true}});
        let mut p = occ_proposal(&[s], &c).unwrap();
        // a proposal takes only the time: these changes are named, not applied
        assert!(p.patch.is_empty() && !p.can_apply());
        assert_eq!(p.ignored, ["Title", "Location"]);
        // the two-step write itself, for a change that keeps the answers
        p.patch = serde_json::Map::from_iter([("title".to_string(), json!("Planning II")), ("locations".to_string(), json!({"l2": {"name": "Cafe"}}))]);
        p.changes = vec![("Title".into(), String::new(), String::new()), ("Location".into(), String::new(), String::new())];
        assert!(p.two_step(), "Ann answered and is not asked again");
        let first = proposal_prepare_request("acc", &p, true).unwrap();
        assert_eq!(first[0][1]["sendSchedulingMessages"], false);
        let e1 = &first[0][1]["update"]["s1"]["recurrenceOverrides/2026-11-24T10:00:00"];
        assert_eq!(e1["title"], "Planning", "the override as the occurrence is");
        assert_eq!(e1["start"], "2026-11-24T10:00:00");
        assert_eq!(e1["participants"]["a"]["participationStatus"], "accepted");
        let last = proposal_request("acc", &p);
        assert_eq!(last[0][1]["sendSchedulingMessages"], true);
        let e2 = &last[0][1]["update"]["s1"]["recurrenceOverrides/2026-11-24T10:00:00"];
        assert_eq!(e2["title"], "Planning II");
        assert_eq!(e2["locations"]["l2"]["name"], "Cafe");
        assert_eq!(e2["participants"]["a"]["participationStatus"], "accepted", "the answers stay");
        let labels: Vec<String> = p.changes.iter().map(|c| c.0.clone()).collect();
        assert_eq!(labels, ["Title", "Location"]);
        // with no other override yet the first step is the whole map and the second points into it
        let p0 = occ_proposal(&[series()], &c).unwrap();
        assert!(proposal_prepare_request("acc", &p0, true).unwrap()[0][1]["update"]["s1"].get("recurrenceOverrides").is_some());
        assert!(proposal_request("acc", &p0)[0][1]["update"]["s1"].get("recurrenceOverrides/2026-11-24T10:00:00").is_some());
    }

    #[test]
    fn nobody_answered_means_one_write() {
        let mut s = series();
        s["participants"]["a"]["participationStatus"] = json!("declined");
        let mut c = one("2026-11-24T10:00:00", "2026-11-24T10:00:00");
        c["title"] = json!("Planning II");
        let p = occ_proposal(&[s], &c).unwrap();
        assert!(!p.two_step());
    }

    #[test]
    fn the_recurrence_id_and_start_may_come_in_another_zone() {
        // 10:00 in Berlin is 09:00 UTC in November
        let mut c = one("2026-11-24T09:00:00", "2026-11-24T09:00:00");
        c["recurrenceIdTimeZone"] = json!("UTC");
        c["timeZone"] = json!("UTC");
        let none = occ_proposal(&[series()], &c).unwrap();
        assert!(none.patch.is_empty() && none.changes.is_empty() && !none.can_apply(), "the same moment is no change");
        c["start"] = json!("2026-11-24T13:00:00");
        let moved = occ_proposal(&[series()], &c).unwrap();
        assert_eq!(moved.occurrence.as_ref().unwrap().key, "2026-11-24T10:00:00");
        assert_eq!(Value::Object(moved.patch.clone()), json!({"start": "2026-11-24T14:00:00"}), "in the occurrence's zone, which stays");
        // a start with a Z and no zone is UTC; one without a zone is the occurrence's
        let mut z = one("2026-11-24T10:00:00", "2026-11-24T13:00:00Z");
        z.as_object_mut().unwrap().remove("timeZone");
        assert_eq!(occ_proposal(&[series()], &z).unwrap().patch["start"], "2026-11-24T14:00:00");
        let mut f = one("2026-11-24T10:00:00", "2026-11-24T15:00:00");
        f.as_object_mut().unwrap().remove("timeZone");
        let fp = occ_proposal(&[series()], &f).unwrap();
        assert_eq!(Value::Object(fp.patch.clone()), json!({"start": "2026-11-24T15:00:00"}));
    }

    #[test]
    fn all_day_occurrences() {
        let mut s = series();
        s["showWithoutTime"] = json!(true);
        s["start"] = json!("2026-11-17T00:00:00");
        s["duration"] = json!("P1D");
        s.as_object_mut().unwrap().remove("timeZone");
        let c = json!({"uid": "u1", "recurrenceId": "2026-11-24T00:00:00", "start": "2026-11-25T00:00:00", "duration": "P1D", "showWithoutTime": true,
            "locations": {"l1": {"name": "Room 4"}}});
        let p = occ_proposal(&[s.clone()], &c).unwrap();
        assert_eq!(Value::Object(p.patch.clone()), json!({"start": "2026-11-25T00:00:00"}));
        let entry = &proposal_request("acc", &p)[0][1]["update"]["s1"]["recurrenceOverrides"]["2026-11-24T00:00:00"];
        assert_eq!(entry["start"], "2026-11-25T00:00:00");
        assert_eq!(entry["duration"], "P1D");
        assert!(entry.get("showWithoutTime").is_none(), "still all day");
        assert_eq!(p.changes[0].1, "Tue 24 Nov 2026, all day");
        assert_eq!(p.changes[0].2, "Wed 25 Nov 2026, all day");
        // a timed proposal for an all-day occurrence changes that too
        let mut t = c.clone();
        t["showWithoutTime"] = json!(false);
        t["start"] = json!("2026-11-24T09:00:00");
        t["duration"] = json!("PT1H");
        let tp = occ_proposal(&[s], &t).unwrap();
        assert_eq!(tp.patch["showWithoutTime"], false);
        assert_eq!(tp.patch["start"], "2026-11-24T09:00:00");
    }

    #[test]
    fn no_proposal_for_what_the_series_excludes_or_does_not_have() {
        let c = one("2026-11-24T10:00:00", "2026-11-24T14:00:00");
        let mut ex = series();
        ex["recurrenceOverrides"] = json!({"2026-11-24T10:00:00": {"excluded": true}});
        assert!(occ_proposal(&[ex], &c).is_none(), "excluded by an override");
        let mut ids = series();
        ids["excludedRecurrenceIds"] = json!(["2026-11-24T10:00:00"]);
        assert!(occ_proposal(&[ids], &c).is_none(), "excluded by id");
        let mut rule = series();
        rule["excludedRecurrenceRules"] = json!([{"frequency": "weekly"}]);
        assert!(occ_proposal(&[rule], &c).is_none(), "excluded by rule");
        let off = one("2026-11-25T10:00:00", "2026-11-25T14:00:00");
        assert!(occ_proposal(&[series()], &off).is_none(), "the rule gives no such occurrence");
        let before = one("2026-11-10T10:00:00", "2026-11-10T14:00:00");
        assert!(occ_proposal(&[series()], &before).is_none(), "nor one before the series starts");
        let mut unread = series();
        unread.as_object_mut().unwrap().remove("recurrenceOverrides");
        assert!(occ_proposal(&[unread], &c).is_none(), "overrides not read: a whole-map write would drop the ones there are");
        let mut single = series();
        single.as_object_mut().unwrap().remove("recurrenceRules");
        assert!(occ_proposal(&[single], &c).is_none(), "not a series");
        assert!(occ_proposal(&[], &c).is_none());
    }

    #[test]
    fn an_occurrence_with_an_override_gets_the_changes_on_top_of_it() {
        let mut s = series();
        s["recurrenceOverrides"] = json!({
            "2026-11-24T10:00:00": {"start": "2026-11-24T11:00:00", "title": "Planning (moved)", "locations/l1/name": "Room 9", "updated": "2026-11-20T08:00:00Z"},
            "2026-12-01T10:00:00": {"title": "Other week"}});
        // the occurrence is where the override puts it, the proposal is against that
        let mut same = one("2026-11-24T10:00:00", "2026-11-24T11:00:00");
        same["title"] = json!("Planning (moved)");
        same["locations"] = json!({"l1": {"name": "Room 9"}});
        assert!(occ_proposal(&[s.clone()], &same).unwrap().patch.is_empty());
        let mut c = same.clone();
        c["locations"] = json!({"l2": {"name": "Cafe"}});
        let mut p = occ_proposal(&[s], &c).unwrap();
        assert!(p.patch.is_empty() && p.ignored == ["Location"], "a place is not taken from a proposal");
        assert_eq!(p.changes, vec![]);
        // the write on top of an existing override, for a change it carries
        p.patch = serde_json::Map::from_iter([("locations".to_string(), json!({"l2": {"name": "Cafe"}}))]);
        p.changes = vec![("Location".to_string(), "Room 9".to_string(), "Cafe".to_string())];
        assert!(!p.two_step(), "an existing override is changed in one write");
        assert!(proposal_prepare_request("acc", &p, true).is_none());
        let req = proposal_request("acc", &p);
        let up = req[0][1]["update"]["s1"].as_object().unwrap();
        assert_eq!(up.len(), 1);
        let e = &up["recurrenceOverrides/2026-11-24T10:00:00"];
        assert_eq!(e["start"], "2026-11-24T11:00:00");
        assert_eq!(e["title"], "Planning (moved)", "what the override had stays");
        assert_eq!(e["locations"]["l2"]["name"], "Cafe");
        assert!(e.get("locations/l1/name").is_none(), "a pointer below what is set whole goes");
        assert!(e.get("updated").is_none() && e.get("participants").is_none(), "nothing copied into an existing override");
        assert_eq!(p.changes, vec![("Location".to_string(), "Room 9".to_string(), "Cafe".to_string())]);
    }

    #[test]
    fn an_occurrence_proposal_follows_the_same_rules_as_the_others() {
        let c = one("2026-11-24T10:00:00", "2026-11-24T14:00:00");
        let mine = vec!["me@x.org".to_string()];
        // a stranger, or a user who does not organise it
        let s = proposal(&[series()], &c, Some("eve@evil.net"), &mine, "Europe/Berlin").unwrap();
        assert!(!s.from_participant && !s.can_apply());
        let n = proposal(&[series()], &c, Some("ann@example.test"), &["ann@example.test".to_string()], "Europe/Berlin").unwrap();
        assert!(!n.can_apply());
        // an occurrence stored on its own is the target, not the series
        let mut own = series();
        own["id"] = json!("o1");
        own["recurrenceId"] = json!("2026-11-24T10:00:00");
        own.as_object_mut().unwrap().remove("recurrenceRules");
        let p = occ_proposal(&[series(), own], &c).unwrap();
        assert_eq!(p.id, "o1");
        assert!(p.occurrence.is_none());
        // a proposal for the whole meeting still writes the series' own fields
        let whole = proposal(&[series()], &counter(), Some("ann@example.test"), &mine, "Europe/Berlin").unwrap();
        assert!(whole.occurrence.is_none());
        assert_eq!(proposal_request("acc", &whole)[0][1]["update"]["s1"]["start"], "2026-11-17T14:00:00");
    }

    #[test]
    fn override_pointers() {
        assert_eq!(pointer_token("a/b~c"), "a~1b~0c");
        assert_eq!(pointer_untoken("a~1b~0c"), "a/b~c");
        let mut v = json!({"a": {"b": 1, "c": 2}});
        set_pointer(&mut v, "a/b", &Value::Null);
        set_pointer(&mut v, "d/e", &json!(3));
        set_pointer(&mut v, "x/y/z", &Value::Null);
        assert_eq!(v, json!({"a": {"c": 2}, "d": {"e": 3}}));
    }

    #[test]
    fn a_new_override_keeps_links_categories_and_locale() {
        assert!(stored_request("a1", "u")[1][1].get("properties").is_none(), "links, categories and locale are read");
        let mut s = series();
        s["links"] = json!({"k1": {"href": "https://example.test/agenda", "rel": "describedby"}});
        s["categories"] = json!({"work": true});
        s["locale"] = json!("en");
        let c = one("2026-11-24T10:00:00", "2026-11-24T14:00:00");
        let p = occ_proposal(&[s], &c).unwrap();
        let e = &proposal_request("acc", &p)[0][1]["update"]["s1"]["recurrenceOverrides"]["2026-11-24T10:00:00"];
        assert_eq!(e["links"]["k1"]["href"], "https://example.test/agenda");
        assert_eq!(e["categories"]["work"], true);
        assert_eq!(e["locale"], "en");
    }

    #[test]
    fn an_existing_override_is_cleaned_or_given_the_organizer() {
        let mut s = series();
        s["recurrenceOverrides"] = json!({"2026-11-24T10:00:00": {"title": "Moved", "privacy": "private", "participants/a/calendarAddress": "mailto:ann@example.test"}});
        let mut c = one("2026-11-24T10:00:00", "2026-11-24T10:00:00");
        c["title"] = json!("Moved");
        c["locations"] = json!({"l2": {"name": "Cafe"}});
        let mut p = occ_proposal(&[s], &c).unwrap();
        p.patch = serde_json::Map::from_iter([("locations".to_string(), json!({"l2": {"name": "Cafe"}}))]);
        let key = "recurrenceOverrides/2026-11-24T10:00:00";
        let with = &proposal_request_with("acc", &p, true)[0][1]["update"]["s1"][key];
        assert_eq!(with["organizerCalendarAddress"], "mailto:me@x.org", "an override with none names the series' organizer");
        assert_eq!(with["privacy"], "private");
        let without = &proposal_request_with("acc", &p, false)[0][1]["update"]["s1"][key];
        assert!(without.get("organizerCalendarAddress").is_none() && without.get("privacy").is_none());
        assert!(without.get("participants/a/calendarAddress").is_none());
        assert_eq!(without["title"], "Moved");
        assert_eq!(without["locations"]["l2"]["name"], "Cafe");
    }

    #[test]
    fn a_proposal_that_removes_the_place_or_the_link_says_so() {
        let mut cur = ev();
        cur["virtualLocations"] = json!({"v1": {"uri": "https://meet.example.test/x"}});
        let mut prop = counter();
        prop["start"] = cur["start"].clone();
        prop.as_object_mut().unwrap().remove("locations");
        let ch = proposal_changes(&cur, &prop, "Europe/Berlin");
        assert_eq!(ch, vec![
            ("Location".to_string(), "Room 4".to_string(), "(none)".to_string()),
            ("Meeting link".to_string(), "https://meet.example.test/x".to_string(), "(none)".to_string())]);
        // a link that is replaced shows both
        prop["virtualLocations"] = json!({"v2": {"uri": "https://meet.example.test/y"}});
        let ch = proposal_changes(&cur, &prop, "Europe/Berlin");
        assert_eq!(ch[1], ("Meeting link".to_string(), "https://meet.example.test/x".to_string(), "https://meet.example.test/y".to_string()));
        // nothing removed when nothing differs
        assert!(proposal_changes(&cur, &cur, "Europe/Berlin").is_empty());
    }

    #[test]
    fn a_whole_event_proposal_without_a_zone_is_read_in_the_events_zone() {
        let mut target = series();
        target.as_object_mut().unwrap().remove("recurrenceRules");
        target["id"] = json!("e1");
        let mut c = counter();
        c.as_object_mut().unwrap().remove("timeZone");
        c["start"] = json!("2026-11-17T15:00:00");
        let p = occ_proposal(&[target.clone()], &c).unwrap();
        assert_eq!(Value::Object(p.patch.clone()), json!({"start": "2026-11-17T15:00:00"}), "no timeZone: null");
        // the same moment in UTC is no change; a start in UTC is moved into the event's zone
        c["timeZone"] = json!("UTC");
        c["start"] = json!("2026-11-17T09:00:00");
        assert!(occ_proposal(&[target.clone()], &c).unwrap().patch.is_empty());
        c["start"] = json!("2026-11-17T13:00:00");
        assert_eq!(occ_proposal(&[target], &c).unwrap().patch["start"], "2026-11-17T14:00:00");
    }
}
