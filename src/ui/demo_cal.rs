//! The demo's calendar (`MDMAIL_DEMO=1` and `mockups`): calendars, events (one of them a weekly
//! series), a few with guests, and a task list, in the JMAP shape `calendar::expand` reads. The
//! dates are the mockups' (`docs/mockups/cal-*.html`: November 2026, today Wednesday the 25th);
//! outside `MDMAIL_DEMO=mockups` they are moved by whole weeks so that they fall around the real
//! today. Everything is made up (example.com / example.org).
use chrono::{Duration, NaiveDate};
use serde_json::{json, Value};

/// The day the mockups show as today.
pub fn mock_today() -> NaiveDate { NaiveDate::from_ymd_opt(2026, 11, 25).unwrap() }

/// The mockups' clock on that day (the grid's "now" line).
pub fn mock_now() -> chrono::NaiveDateTime { mock_today().and_hms_opt(10, 42, 0).unwrap() }

/// Whole weeks from the mockups' today to `today`.
pub fn shift_for(today: NaiveDate) -> i64 { ((today - mock_today()).num_days().div_euclid(7)) * 7 }

pub struct Data { pub cals: Vec<Value>, pub events: Vec<Value> }

fn cal(id: &str, name: &str, color: &str, shown: bool, default: bool, sub: bool, tasks: bool) -> Value {
    json!({"id": id, "name": name, "_color": color, "isVisible": shown, "isDefault": default, "_sub": sub, "_tasks": tasks,
        "myRights": {"mayWriteAll": !sub, "mayWriteOwn": !sub, "mayAddItems": !sub, "mayReadItems": true}, "sortOrder": 0})
}

/// The account's calendars and events, `today` being the day the data is built around.
pub fn data(account: usize, today: NaiveDate) -> Option<Data> {
    if account == 2 { return None; }
    let tz = crate::platform::local_tz();
    let shift = shift_for(today);
    let day = |m: u32, d: u32| NaiveDate::from_ymd_opt(2026, m, d).unwrap() + Duration::days(shift);
    let mut n = 0u32;
    let mut id = |p: &str| { n += 1; format!("{p}{n}") };
    let mut ev: Vec<Value> = vec![];
    let timed = |ev: &mut Vec<Value>, id: String, title: &str, d: NaiveDate, h: u32, mi: u32, mins: i64, cal: &str, place: &str| {
        let mut e = json!({"@type": "Event", "id": id, "uid": format!("{id}@demo.example.com"), "title": title, "start": d.and_hms_opt(h, mi, 0).unwrap().format("%Y-%m-%dT%H:%M:%S").to_string(),
            "duration": crate::recurrence::duration_string(mins * 60), "timeZone": tz, "showWithoutTime": false, "calendarIds": {cal: true}, "status": "confirmed",
            "freeBusyStatus": "busy", "privacy": "public", "useDefaultAlerts": true});
        if !place.is_empty() { e["locations"] = json!({"l1": {"@type": "Location", "name": place}}); }
        ev.push(e);
    };
    let allday = |ev: &mut Vec<Value>, id: String, title: &str, d: NaiveDate, days: i64, cal: &str| {
        ev.push(json!({"@type": "Event", "id": id, "uid": format!("{id}@demo.example.com"), "title": title, "start": d.and_hms_opt(0, 0, 0).unwrap().format("%Y-%m-%dT%H:%M:%S").to_string(),
            "duration": format!("P{days}D"), "showWithoutTime": true, "calendarIds": {cal: true}, "status": "confirmed", "freeBusyStatus": "free", "privacy": "public"}));
    };
    let (per, work, fam, bday) = ("c-personal", "c-work", "c-family", "c-birthdays");
    if account == 1 {
        let cals = vec![cal("c-work2", "Calendar", "#498205", true, true, false, false)];
        timed(&mut ev, "w1".into(), "Weekly review", day(11, 25), 15, 0, 45, "c-work2", "Room 4");
        timed(&mut ev, "w2".into(), "Planning", day(11, 26), 10, 0, 60, "c-work2", "");
        return Some(Data { cals, events: ev });
    }
    let cals = vec![
        cal(per, "Personal", "#0f6cbd", true, true, false, false),
        cal(work, "Work", "#498205", true, false, false, false),
        cal(fam, "Family", "#ca5010", true, false, false, false),
        cal(bday, "Birthdays", "#8764b8", true, false, false, false),
        cal("c-holidays", "Holidays", "#038387", false, false, false, false),
        cal("c-team", "Team events (webcal)", "#4f6bed", true, false, true, false),
        cal("c-rail", "Example Rail timetable (webcal)", "#986f0b", false, false, true, false),
        cal("c-tasks", "My tasks", "#0f6cbd", true, false, false, true),
    ];
    // the weekly standup on Mondays, and the other days' by themselves
    let mut standup = json!({"@type": "Event", "id": "s-standup", "uid": "standup@demo.example.com", "title": "Standup", "start": format!("{}T09:00:00", day(11, 2).format("%Y-%m-%d")),
        "duration": "PT30M", "timeZone": tz, "showWithoutTime": false, "calendarIds": {work: true}, "status": "confirmed", "freeBusyStatus": "busy", "privacy": "public",
        "useDefaultAlerts": true, "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 1}]});
    standup["locations"] = json!({"l1": {"@type": "Location", "name": "Video call"}});
    standup["virtualLocations"] = json!({"v1": {"@type": "VirtualLocation", "name": "Standup call", "uri": "https://meet.example.com/standup"}});
    ev.push(standup);
    for d in [day(11, 24), day(11, 25), day(11, 27)] { timed(&mut ev, id("sd"), "Standup", d, 9, 0, 30, work, "Video call"); }
    timed(&mut ev, id("e"), "Planning prep", day(11, 23), 14, 0, 90, work, "Room 2");
    allday(&mut ev, id("e"), "Lena out of office", day(11, 23), 2, work);
    timed(&mut ev, id("e"), "Contract review", day(11, 24), 10, 0, 90, work, "Hana Ito");
    timed(&mut ev, id("e"), "Climbing", day(11, 24), 18, 0, 60, per, "");
    timed(&mut ev, id("e"), "Lunch with Ivo", day(11, 25), 12, 30, 60, per, "Station cafe");
    timed(&mut ev, id("e"), "Hiring sync", day(11, 25), 14, 0, 60, work, "Room 4");
    timed(&mut ev, id("e"), "Call: Example Rail", day(11, 25), 14, 30, 60, per, "");
    timed(&mut ev, id("e"), "Dentist", day(11, 25), 16, 0, 60, per, "Example Dental, Main St 12");
    let mut q3 = json!({"@type": "Event", "id": "e-q3", "uid": "q3@demo.example.com", "title": "Q3 planning", "start": format!("{}T09:30:00", day(11, 26).format("%Y-%m-%d")),
        "duration": "PT1H30M", "timeZone": tz, "showWithoutTime": false, "calendarIds": {work: true}, "status": "confirmed", "freeBusyStatus": "busy", "privacy": "public",
        "useDefaultAlerts": true, "locations": {"l1": {"@type": "Location", "name": "Room 2, third floor"}}, "description": "Budget first, then hiring, the server move and the offsite. Notes in the shared file.",
        "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "monthly", "interval": 3, "byDay": [{"@type": "NDay", "day": "th", "nthOfPeriod": -1}]}]});
    let part = |name: &str, email: &str, status: &str, owner: bool| json!({"@type": "Participant", "name": name, "email": email, "calendarAddress": format!("mailto:{email}"),
        "roles": if owner { json!({"owner": true, "attendee": true}) } else { json!({"attendee": true}) }, "participationStatus": status, "kind": "individual"});
    q3["participants"] = json!({"p1": part("Ada Fernwood", "ada.fernwood@example.com", "accepted", true), "p2": part("Basil Quarry", "basil.quarry@example.com", "accepted", false),
        "p3": part("Delia Marsh", "delia.marsh@example.org", "tentative", false), "p4": part("Lena Sorrel", "lena.sorrel@example.org", "accepted", false),
        "p5": part("Robin Ashgrove", "robin@example.com", "needs-action", false)});
    q3["organizerCalendarAddress"] = json!("mailto:ada.fernwood@example.com");
    ev.push(q3);
    allday(&mut ev, id("e"), "Offsite: reply by noon", day(11, 26), 1, work);
    timed(&mut ev, id("e"), "Server move: DNS", day(11, 26), 15, 0, 60, work, "Lena Sorrel");
    timed(&mut ev, id("e"), "1:1 Delia", day(11, 26), 16, 30, 30, work, "");
    timed(&mut ev, id("e"), "Workshop dry run", day(11, 27), 11, 0, 60, work, "Juno Ashby");
    timed(&mut ev, id("e"), "Drinks", day(11, 27), 17, 30, 90, per, "");
    timed(&mut ev, id("e"), "Market", day(11, 28), 10, 0, 120, fam, "");
    allday(&mut ev, id("e"), "Basil Quarry", day(11, 28), 1, bday);
    timed(&mut ev, id("e"), "Book club", day(11, 29), 15, 0, 120, per, "Gus's place");
    // the rest of the month
    timed(&mut ev, id("e"), "Dentist", day(11, 5), 16, 0, 60, per, "");
    timed(&mut ev, id("e"), "Climbing", day(11, 9), 18, 0, 60, per, "");
    timed(&mut ev, id("e"), "Hana: contract", day(11, 11), 10, 0, 60, work, "");
    allday(&mut ev, id("e"), "Market", day(11, 14), 1, fam);
    timed(&mut ev, id("e"), "Workshop", day(11, 17), 11, 0, 90, work, "");
    timed(&mut ev, id("e"), "Book club", day(11, 17), 15, 0, 120, per, "");
    timed(&mut ev, id("e"), "Call", day(11, 17), 17, 0, 30, per, "");
    timed(&mut ev, id("e"), "Dinner", day(11, 17), 19, 0, 120, per, "");
    allday(&mut ev, id("e"), "Server move", day(11, 19), 1, work);
    timed(&mut ev, id("e"), "Train to the offsite", NaiveDate::from_ymd_opt(2026, 12, 2).unwrap() + Duration::days(shift), 7, 48, 120, per, "");
    allday(&mut ev, id("e"), "Offsite", NaiveDate::from_ymd_opt(2026, 12, 3).unwrap() + Duration::days(shift), 2, work);
    // tasks
    let task = |id: &str, title: &str, due: Option<NaiveDate>, done: bool, list: &str, pr: i64| {
        let mut t = json!({"@type": "Task", "id": id, "uid": format!("{id}@demo.example.com"), "title": title, "progress": if done { "completed" } else { "needs-action" },
            "calendarIds": {list: true}, "priority": pr, "showWithoutTime": true});
        if let Some(d) = due { t["due"] = json!(d.and_hms_opt(0, 0, 0).unwrap().format("%Y-%m-%dT%H:%M:%S").to_string()); }
        t
    };
    let mut lake = task("t2", "Book the lake house", Some(day(11, 25)), false, "c-tasks", 1);
    lake["description"] = json!("Deposit is 30%, the rest on arrival.");
    lake["checklist"] = json!([
        {"title": "Ask Delia for the final head count", "done": true}, {"title": "Check the cancellation terms", "done": true},
        {"title": "Pay the deposit", "done": false}, {"title": "Send the address to everyone", "done": false}]);
    ev.extend([
        task("t1", "Send the signed contract back", Some(day(11, 23)), false, "c-tasks", 1),
        lake,
        task("t3", "Pay the November invoice", Some(day(11, 25)), false, "c-tasks", 0),
        task("t4", "Reply to Hana about clause 4.2", Some(day(11, 25)), false, "c-tasks", 0),
        task("t5", "Finish the workshop slides", Some(day(11, 27)), false, "c-tasks", 0),
        task("t6", "Buy a gift for Basil", Some(day(11, 28)), false, "c-tasks", 0),
        task("t7", "Renew the domain", Some(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap() + Duration::days(shift)), false, "c-tasks", 0),
        task("t8", "Draft the Q3 agenda", None, true, "c-tasks", 0),
        task("t9", "Back up the old server", None, true, "c-tasks", 0),
    ]);
    Some(Data { cals, events: ev })
}

/// Four more all-day events on the mockups' Thursday (26 November), beside the offsite: five
/// that day, so the all-day strip caps at three rows with "+3 more" (`cal demo allday`, the
/// cal-allday mockup).
pub fn allday_cluster(today: NaiveDate) -> Vec<Value> {
    let d = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap() + Duration::days(shift_for(today));
    [("Team offsite", "c-work"), ("Quarter close", "c-work"), ("Ines in Lisbon", "c-family"), ("Board pack due", "c-work")].iter().enumerate().map(|(i, (title, cal))| {
        json!({"@type": "Event", "id": format!("ad{i}"), "uid": format!("ad{i}@demo.example.com"), "title": title, "start": d.and_hms_opt(0, 0, 0).unwrap().format("%Y-%m-%dT%H:%M:%S").to_string(),
            "duration": "P1D", "showWithoutTime": true, "calendarIds": {*cal: true}, "status": "confirmed", "freeBusyStatus": "free", "privacy": "public"})
    }).collect()
}

/// The events of an iCalendar file as the demo reads it, with no server to parse it (the app
/// itself has the server read it: `cal_extra::parse_ics`): each VEVENT's SUMMARY, DTSTART,
/// DURATION or DTEND, and its VALARM triggers, in the JSCalendar shape the import dialog shows.
pub fn read_ics(text: &str) -> Vec<Value> {
    // folded lines (RFC 5545 3.1) are joined first
    let unfolded = text.replace("\r\n ", "").replace("\r\n\t", "").replace("\n ", "").replace("\n\t", "");
    let mut out = vec![];
    let mut cur: Option<serde_json::Map<String, Value>> = None;
    let mut alarm = false;
    let stamp = |v: &str| -> Option<(String, bool)> {
        let v = v.trim().trim_end_matches('Z');
        if v.len() == 8 { return NaiveDate::parse_from_str(v, "%Y%m%d").ok().map(|d| (format!("{}T00:00:00", d.format("%Y-%m-%d")), true)); }
        chrono::NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok().map(|t| (t.format("%Y-%m-%dT%H:%M:%S").to_string(), false))
    };
    for line in unfolded.lines() {
        let (head, value) = line.split_once(':').unwrap_or((line, ""));
        let name = head.split(';').next().unwrap_or("").to_ascii_uppercase();
        match (name.as_str(), value.trim()) {
            ("BEGIN", "VEVENT") => cur = Some(serde_json::Map::new()),
            ("BEGIN", "VALARM") => alarm = true,
            ("END", "VALARM") => alarm = false,
            ("END", "VEVENT") => if let Some(mut e) = cur.take() {
                e.insert("@type".into(), json!("Event"));
                if e.contains_key("start") { out.push(Value::Object(e)); }
            },
            ("TRIGGER", v) if alarm => if let Some(e) = cur.as_mut() {
                let n = e.get("alerts").and_then(|a| a.as_object()).map_or(0, |a| a.len());
                let alerts = e.entry("alerts").or_insert_with(|| json!({}));
                alerts[format!("a{}", n + 1)] = json!({"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": v}, "action": "display"});
            },
            _ if alarm => {}
            ("SUMMARY", v) => if let Some(e) = cur.as_mut() { e.insert("title".into(), json!(v.replace("\\,", ","))); },
            ("UID", v) => if let Some(e) = cur.as_mut() { e.insert("uid".into(), json!(v)); },
            ("DTSTART", v) => if let (Some(e), Some((s, day))) = (cur.as_mut(), stamp(v)) { e.insert("start".into(), json!(s)); e.insert("showWithoutTime".into(), json!(day)); },
            ("DURATION", v) => if let Some(e) = cur.as_mut() { e.insert("duration".into(), json!(v)); },
            ("DTEND", v) => if let Some(e) = cur.as_mut() {
                let start = e.get("start").and_then(|s| s.as_str()).and_then(crate::recurrence::parse_local);
                if let (Some(a), Some((b, _))) = (start, stamp(v)) {
                    if let Some(b) = crate::recurrence::parse_local(&b) { e.insert("duration".into(), json!(crate::recurrence::duration_string((b - a).num_seconds().max(0)))); }
                }
            },
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_shifts_by_whole_weeks() {
        assert_eq!(shift_for(mock_today()), 0);
        let t = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        assert_eq!(shift_for(t), 0, "Tuesday the 1st is the same week as the 25th");
        assert_eq!(shift_for(t + Duration::days(7)), 7);
        assert_eq!(shift_for(mock_today() - Duration::days(8)), -14);
    }

    #[test]
    fn the_demo_expands_like_the_server_data_does() {
        let d = data(0, mock_today()).unwrap();
        let mut cp = crate::calendar::cal_prefs();
        cp.tasks_on_calendar = false;
        cp.birthdays = false;
        let from = NaiveDate::from_ymd_opt(2026, 11, 23).unwrap();
        let occ = crate::calendar::expand(&d.events, &[], &cp, from, from + Duration::days(7));
        let titles: Vec<&str> = occ.iter().map(|o| o.title.as_ref()).collect();
        assert_eq!(titles.iter().filter(|t| **t == "Standup").count(), 4, "Monday's series and the three others: {titles:?}");
        assert!(titles.contains(&"Q3 planning") && titles.contains(&"Lunch with Ivo"));
        assert!(occ.iter().all(|o| o.kind == 0), "tasks stay off the grid when the setting says so");
        assert!(occ.windows(2).all(|w| w[0].start <= w[1].start));
        assert!(data(2, mock_today()).is_none() && data(1, mock_today()).is_some());
    }

    #[test]
    fn the_demo_reads_an_ics_file_with_its_reminders() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a@x\r\nSUMMARY:Offsite\\, day 1\r\nDTSTART;VALUE=DATE:20261203\r\nDTEND;VALUE=DATE:20261204\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nSUMMARY:Review\r\nDTSTART:20261204T100000Z\r\nDTEND:20261204T110000Z\r\nBEGIN:VALARM\r\nTRIGGER:-PT15M\r\nACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let evs = read_ics(ics);
        assert_eq!(evs.len(), 2);
        assert_eq!((evs[0]["title"].as_str(), evs[0]["showWithoutTime"].as_bool(), evs[0]["duration"].as_str()), (Some("Offsite, day 1"), Some(true), Some("P1D")));
        assert_eq!(evs[1]["start"], "2026-12-04T10:00:00");
        assert!(crate::cal_extra::has_alerts(&evs[1]) && !crate::cal_extra::has_alerts(&evs[0]));
        assert_eq!(allday_cluster(mock_today()).len(), 4);
    }
}
