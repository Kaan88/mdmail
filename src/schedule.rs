//! Schedule send (GAPS P0-2), after Bulwark lib/schedule-presets.ts,
//! components/email/schedule-send-dialog.tsx, lib/scheduled-send-label.ts and the Scheduled
//! view's Reschedule / Cancel and edit / Cancel send (message-actions.ts).
//!
//! The server holds the message with the FUTURERELEASE extension (RFC 4865). Like Bulwark the
//! hold is sent as HOLDFOR (seconds left, worked out right before the request) rather than
//! HOLDUNTIL: servers disagree on the HOLDUNTIL value format, every FUTURERELEASE server takes
//! HOLDFOR (Bulwark client.ts rescheduleEmailSubmission).
use crate::jmap::Client;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Timelike};

/// How far ahead a time for today must be to be offered.
const TODAY_LEAD: i64 = 5 * 60;

fn at(base: DateTime<Local>, days: i64, hour: u32) -> Option<DateTime<Local>> {
    let d = base.date_naive() + Duration::days(days);
    Local.from_local_datetime(&d.and_hms_opt(hour, 0, 0)?).earliest()
}

/// One-click times (Bulwark schedulePresets): today 8:00 and 13:00 while at least five minutes
/// ahead, tomorrow 8:00 and 13:00, and next Monday 8:00 unless that is tomorrow.
pub fn presets(now: DateTime<Local>) -> Vec<(&'static str, DateTime<Local>)> {
    let mut v: Vec<(&'static str, DateTime<Local>)> = [("This morning", at(now, 0, 8)), ("This afternoon", at(now, 0, 13))].into_iter()
        .filter_map(|(k, d)| d.filter(|d| (*d - now).num_seconds() >= TODAY_LEAD).map(|d| (k, d))).collect();
    v.extend([("Tomorrow morning", at(now, 1, 8)), ("Tomorrow afternoon", at(now, 1, 13))].into_iter().filter_map(|(k, d)| d.map(|d| (k, d))));
    let dow = now.weekday().num_days_from_sunday() as i64; // Sunday 0
    let to_monday = match (8 - dow) % 7 { 0 => 7, n => n };
    if to_monday > 1 { if let Some(d) = at(now, to_monday, 8) { v.push(("Monday morning", d)); } }
    v
}

pub fn parse_date(date: &str) -> Option<NaiveDate> {
    let date = date.trim();
    NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
        .or_else(|| NaiveDate::parse_from_str(date, "%d.%m.%Y").ok())
        .or_else(|| NaiveDate::parse_from_str(date, "%d/%m/%Y").ok())
}

/// Parse the dialog's date ("2026-11-17", also "17.11.2026" / "17/11/2026") and time
/// ("08:00", "8:00 pm", "20.15") as local time.
pub fn parse_local(date: &str, time: &str) -> Option<DateTime<Local>> {
    parse_in(&Local, date, time)
}

fn parse_in<T: TimeZone>(zone: &T, date: &str, time: &str) -> Option<DateTime<T>> {
    let d = parse_date(date)?;
    let t = time.trim().to_lowercase().replace('.', ":");
    let (clock, pm, am) = match (t.strip_suffix("pm"), t.strip_suffix("am")) {
        (Some(c), _) => (c.trim().to_string(), true, false),
        (_, Some(c)) => (c.trim().to_string(), false, true),
        _ => (t.clone(), false, false),
    };
    let (h, m) = match clock.split_once(':') { Some((h, m)) => (h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?), None => (clock.trim().parse::<u32>().ok()?, 0) };
    let h = if pm || am {
        if !(1..=12).contains(&h) { return None; }
        (h % 12) + if pm { 12 } else { 0 }
    } else { h };
    let t = NaiveTime::from_hms_opt(h, m, 0)?;
    zone.from_local_datetime(&d.and_time(t)).earliest()
}

/// Bulwark's checks before a time is taken. `max` is maxDelayedSend in seconds (0: no hold).
pub fn validate(when: Option<DateTime<Local>>, now: DateTime<Local>, max: u64, filled: bool) -> Result<DateTime<Local>, &'static str> {
    if max == 0 { return Err("Scheduled send is not supported for this account."); }
    if !filled { return Err("Choose a date and time."); }
    let Some(w) = when else { return Err("Enter a valid date and time.") };
    if w <= now { return Err("Choose a future date and time."); }
    if (w - now).num_seconds() > max as i64 { return Err("This time is later than the server allows."); }
    Ok(w)
}

/// The release time for lists, banners and toasts (Bulwark formatScheduledSendAt): rounded to
/// the minute (the server can land a second early), with the date unless it is today.
pub fn label(when: DateTime<Local>, h12: bool, now: DateTime<Local>) -> String {
    let secs = when.timestamp() + if when.second() >= 30 { 60 } else { 0 };
    let r = Local.timestamp_opt(secs - secs.rem_euclid(60), 0).single().unwrap_or(when);
    let fmt = crate::cal_fmt::DateFmt { h12, ..crate::cal_fmt::DateFmt::current() };
    if r.date_naive() == now.date_naive() { fmt.time(r.naive_local()) } else { fmt.stamp(r.naive_local(), false, true) }
}

pub fn label_rfc3339(s: &str, h12: bool) -> String {
    DateTime::parse_from_rfc3339(s).map(|d| label(d.with_timezone(&Local), h12, Local::now())).unwrap_or_else(|_| s.to_string())
}

fn h12() -> bool { crate::settings::h12() }

/// The dialog's preset rows: (label, when as shown, time).
pub fn preset_rows(now: DateTime<Local>, h12: bool) -> Vec<(&'static str, String, DateTime<Local>)> {
    let fmt = crate::cal_fmt::DateFmt { h12, ..crate::cal_fmt::DateFmt::current() };
    presets(now).into_iter().map(|(k, d)| {
        let when = fmt.stamp(d.naive_local(), false, true);
        (k, when, d)
    }).collect()
}

/// The time the dialog starts with: the current release time when it is still ahead (a
/// reschedule), else tomorrow 8:00.
pub fn dialog_start(initial: Option<DateTime<Local>>, now: DateTime<Local>) -> DateTime<Local> {
    initial.filter(|d| *d > now).or_else(|| at(now, 1, 8)).unwrap_or(now)
}

/// The time chosen in the dialog: a preset, or the typed date and time (`date`, `time`), checked
/// against the account's maxDelayedSend (`max`, seconds).
pub fn chosen(preset: Option<DateTime<Local>>, date: &str, time: &str, max: u64, now: DateTime<Local>) -> Result<DateTime<Local>, &'static str> {
    let (when, filled) = match preset {
        Some(p) => (Some(p), true),
        None => (parse_local(date, time), !date.trim().is_empty() && !time.trim().is_empty()),
    };
    validate(when, now, max, filled)
}

/// The Scheduled view's banner for the open message: "Scheduled for …" (empty when it is not a
/// scheduled message).
pub fn banner_text(m: Option<&serde_json::Value>) -> String {
    m.filter(|m| m["submissionId"].is_string()).and_then(|m| m["receivedAt"].as_str())
        .map(|s| format!("Scheduled for {}", label_rfc3339(s, h12()))).unwrap_or_default()
}

/// What the banner of a scheduled message offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act { Cancel, Edit, Reschedule }

impl Act {
    /// The banner action id.
    pub fn id(self) -> &'static str {
        match self { Act::Cancel => "cancel", Act::Edit => "edit", Act::Reschedule => "reschedule" }
    }
    pub fn from_id(id: &str) -> Option<Act> {
        [Act::Cancel, Act::Edit, Act::Reschedule].into_iter().find(|a| a.id() == id)
    }
    pub fn label(self) -> &'static str {
        match self { Act::Cancel => "Cancel send", Act::Edit => "Edit", Act::Reschedule => "Reschedule" }
    }
}

/// The reader's banner for list row `row` open in folder `folder`: its title and actions (id,
/// label, enabled). None unless the Scheduled view is open on a held send.
pub fn reader_banner(folder: Option<&str>, row: Option<&serde_json::Value>) -> Option<(String, Vec<(String, String, bool)>)> {
    if folder != Some("__scheduled") { return None; }
    let title = banner_text(row);
    if title.is_empty() { return None; }
    Some((title, [Act::Cancel, Act::Edit, Act::Reschedule].into_iter().map(|a| (a.id().to_string(), a.label().to_string(), true)).collect()))
}

/// The submission of scheduled message `id` and its release time.
pub fn submission_of(id: &str) -> Option<(String, Option<DateTime<Local>>)> {
    let m = crate::mail::email(id)?;
    let sub = m["submissionId"].as_str()?.to_string();
    let at = m["receivedAt"].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&Local));
    Some((sub, at))
}

/// "Cancel send" and "Cancel and edit": the server cancels the submission and the message goes
/// back to Drafts. With `edit`, the draft is fetched in full to be opened; None when it could not be.
pub fn cancel(c: &Client, submission: &str, edit: bool) -> Result<Option<serde_json::Value>, String> {
    let res = c.cancel_submission(submission)?;
    Ok(match (res, edit) {
        (Some(draft), true) => c.scoped(&draft.account).email_full(&draft.id, false).ok().map(|mut message| {
            message["__draftAccount"] = serde_json::json!(draft.account);
            message
        }),
        _ => None,
    })
}

/// Move a scheduled message's release to `when`; the toast text when done.
pub fn reschedule(c: &Client, submission: &str, when: DateTime<Local>) -> Result<String, String> {
    c.reschedule_submission(submission, when.timestamp_millis())?;
    Ok(format!("Rescheduled for {}", label(when, h12(), Local::now())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn preset_times() {
        // Monday 2026-11-16 at 07:00: both of today's times, tomorrow's, next Monday
        let p = presets(local(2026, 11, 16, 7, 0));
        let keys: Vec<&str> = p.iter().map(|x| x.0).collect();
        assert_eq!(keys, vec!["This morning", "This afternoon", "Tomorrow morning", "Tomorrow afternoon", "Monday morning"]);
        assert_eq!(p[4].1, local(2026, 11, 23, 8, 0));
        // 07:58: this morning is less than 5 minutes away
        assert_eq!(presets(local(2026, 11, 16, 7, 58))[0].0, "This afternoon");
        // Sunday evening: Monday is tomorrow, so no Monday preset
        let s = presets(local(2026, 11, 22, 20, 0));
        assert_eq!(s.iter().map(|x| x.0).collect::<Vec<_>>(), vec!["Tomorrow morning", "Tomorrow afternoon"]);
        // Saturday: Monday in two days
        assert_eq!(presets(local(2026, 11, 21, 20, 0)).last().unwrap().1, local(2026, 11, 23, 8, 0));
    }

    #[test]
    fn parsing_and_checks() {
        assert_eq!(parse_local("2026-11-17", "08:00"), Some(local(2026, 11, 17, 8, 0)));
        assert_eq!(parse_local("17.11.2026", "8:30 pm"), Some(local(2026, 11, 17, 20, 30)));
        assert_eq!(parse_local("17/11/2026", "12 am"), Some(local(2026, 11, 17, 0, 0)));
        assert_eq!(parse_local("2026-11-17", "20.15"), Some(local(2026, 11, 17, 20, 15)));
        assert_eq!(parse_local("2026-02-30", "08:00"), None);
        assert_eq!(parse_local("2026-11-17", "25:00"), None);
        let now = local(2026, 11, 16, 12, 0);
        assert!(validate(Some(local(2026, 11, 17, 8, 0)), now, 7 * 86400, true).is_ok());
        assert_eq!(validate(None, now, 7 * 86400, false), Err("Choose a date and time."));
        assert_eq!(validate(None, now, 7 * 86400, true), Err("Enter a valid date and time."));
        assert_eq!(validate(Some(local(2026, 11, 16, 11, 0)), now, 7 * 86400, true), Err("Choose a future date and time."));
        assert_eq!(validate(Some(local(2026, 11, 30, 8, 0)), now, 7 * 86400, true), Err("This time is later than the server allows."));
        assert_eq!(validate(Some(local(2026, 11, 17, 8, 0)), now, 0, true), Err("Scheduled send is not supported for this account."));
    }

    #[test]
    fn daylight_saving_rejects_a_gap_and_picks_the_first_repeated_minute() {
        let zone = chrono_tz::America::New_York;
        assert!(parse_in(&zone, "2026-03-08", "02:30").is_none());
        let time = parse_in(&zone, "2026-11-01", "01:30").unwrap();
        assert_eq!(time.with_timezone(&chrono::Utc).format("%H:%M").to_string(), "05:30");
    }

    #[test]
    fn labels() {
        let now = local(2026, 11, 16, 12, 0);
        // a second early rounds up to the minute picked
        let early = local(2026, 11, 17, 8, 0) - Duration::seconds(1);
        assert_eq!(label(early, false, now), "Tue 17 Nov, 08:00");
        assert_eq!(label(local(2026, 11, 16, 13, 0), true, now), "1:00 PM");
    }
}
