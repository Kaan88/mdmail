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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

/// What to file after a reply or forward is released.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct Filing {
    pub original: String,
    pub file_in: Option<String>,
    pub archive: bool,
}

impl Filing {
    pub fn plan(original: Option<String>, file_in: Option<String>, archive_setting: bool) -> Option<Self> {
        let original = original?;
        let archive = file_in.is_none() && archive_setting;
        (file_in.is_some() || archive).then_some(Self { original, file_in, archive })
    }

    pub fn patches(&self, sent: Option<&str>, inbox: Option<&str>, archive: Option<&str>, in_inbox: bool) -> Vec<(String, Value)> {
        let mut patches = Vec::new();
        if let Some(folder) = &self.file_in {
            if let Some(sent) = sent { patches.push((sent.into(), json!({ crate::jmap::mailbox_path(folder): true }))); }
            patches.push((self.original.clone(), json!({"mailboxIds": { folder: true }})));
        } else if let (true, Some(inbox), Some(archive)) = (self.archive && in_inbox, inbox, archive) {
            patches.push((self.original.clone(), json!({crate::jmap::mailbox_path(inbox): null, crate::jmap::mailbox_path(archive): true})));
        }
        patches
    }

    pub fn apply(&self, client: &Client, sent: Option<&str>) -> Result<(), String> {
        let roles = if self.archive { client.role_ids()? } else { Default::default() };
        let inbox = roles.get("inbox").map(String::as_str);
        let in_inbox = match inbox.filter(|_| self.archive) {
            Some(inbox) => client.email_mailboxes(&self.original)?.is_some_and(|ids| ids.iter().any(|id| id == inbox)),
            None => false,
        };
        let archive = if in_inbox { Some(client.move_destination("archive")?) } else { None };
        let patches = self.patches(sent, inbox, archive.as_deref(), in_inbox);
        if patches.is_empty() { return Ok(()); }
        let expected = patches.len();
        let (updated, failed) = client.update("Email/set", &client.account, patches)?;
        if !failed.is_empty() { return Err(failed.join("; ")); }
        if updated != expected { return Err("The server did not confirm all filing updates.".into()); }
        Ok(())
    }
}

const SUBMISSION: &str = "urn:ietf:params:jmap:submission";

#[derive(Debug, Deserialize, Serialize)]
struct PendingFiling {
    submission_account: String,
    mail_account: String,
    submission: String,
    email: String,
    at: i64,
    filing: Filing,
    #[serde(default)]
    replacing: bool,
}

fn filing_dir(c: &Client) -> PathBuf {
    crate::account_data_dir().join("scheduled-filing").join(c.login_key())
}

fn filing_path(c: &Client, account: &str, email: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    let key = crate::hex_lower(Sha256::digest(json!([account, email]).to_string()));
    filing_dir(c).join(format!("{key}.json"))
}

fn save_filing(path: &std::path::Path, record: &PendingFiling) -> Result<(), String> {
    crate::settings::write_text(path, &serde_json::to_string(record).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn read_filing(path: &std::path::Path) -> Option<PendingFiling> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(crate) fn remember_filing(c: &Client, submission: &str, email: &str, at: i64, filing: Filing) -> Result<(), String> {
    let submission_account = c.account_for(SUBMISSION);
    let path = filing_path(c, &submission_account, email);
    save_filing(&path, &PendingFiling {
        submission_account, mail_account: c.account.clone(), submission: submission.into(), email: email.into(), at, filing, replacing: false,
    })
}

/// A successfully canceled submission may still need its draft restored.
pub(crate) fn clear_filing(c: &Client, account: &str, email: &str, submission: &str) {
    let path = filing_path(c, account, email);
    if read_filing(&path).is_some_and(|record| record.submission == submission || record.submission.is_empty()) {
        let _ = std::fs::remove_file(path);
    }
}

pub(crate) fn reschedule_filing(c: &Client, account: &str, email: &str, old: &str, replacement: Option<(&str, i64)>) {
    let path = filing_path(c, account, email);
    let Some(mut record) = read_filing(&path).filter(|record| record.submission == old) else { return };
    record.replacing = replacement.is_none();
    if let Some((id, at)) = replacement {
        record.submission = id.into();
        record.at = at;
    }
    let _ = save_filing(&path, &record);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Release { Waiting, Canceled, Final }

fn confirmed_release(record: &PendingFiling, submission: &Value) -> Release {
    if submission["id"] != record.submission || submission["emailId"] != record.email {
        return Release::Waiting;
    }
    match submission["undoStatus"].as_str() {
        Some("final") if submission["deliveryStatus"].as_object().is_some_and(|values| {
            !values.is_empty() && values.values().all(|receipt| receipt["delivered"] == "no")
        }) => Release::Canceled,
        Some("final") => Release::Final,
        Some("canceled") => Release::Canceled,
        _ => Release::Waiting,
    }
}

/// Check the persisted submissions when due. Advancing the clock alone never files a message.
pub(crate) fn reconcile_filing(client: &Client, now: i64) -> (bool, Option<String>) {
    let mut changed = false;
    let mut error = None;
    for file in std::fs::read_dir(filing_dir(client)).into_iter().flatten().flatten() {
        let path = file.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") { continue; }
        let Some(mut record) = read_filing(&path).filter(|record| record.at <= now) else { continue };
        let account = &record.submission_account;
        if record.submission.is_empty() {
            if let Ok(Some((id, at))) = client.live_submission_of(account, &record.email, "") {
                reschedule_filing(client, account, &record.email, "", Some((&id, at.unwrap_or(now))));
            }
            continue;
        }
        let read = client.call(json!([["EmailSubmission/get", {
            "accountId": account, "ids": [record.submission], "properties": ["id", "emailId", "undoStatus", "deliveryStatus"]
        }, "g"]]));
        let Ok(read) = read else { continue };
        match confirmed_release(&record, &read[0][1]["list"][0]) {
            Release::Final => {
                let owner = client.scoped(&record.mail_account);
                match record.filing.apply(&owner, Some(&record.email)) {
                    Ok(()) => { changed = true; let _ = std::fs::remove_file(path); }
                    Err(e) => error = Some(e),
                }
            }
            Release::Waiting | Release::Canceled if record.replacing => {
                if let Ok(Some((id, at))) = client.live_submission_of(account, &record.email, &record.submission) {
                    record.submission = id;
                    record.at = at.unwrap_or(now);
                    record.replacing = false;
                    let _ = save_filing(&path, &record);
                }
            }
            Release::Canceled => { let _ = std::fs::remove_file(path); }
            Release::Waiting => {}
        }
    }
    (changed, error)
}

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

    #[test]
    fn scheduled_filing_waits_for_release_and_is_cleared_on_cancel() {
        use std::sync::{Arc, Mutex};
        let state = Arc::new(Mutex::new(("pending", 0)));
        let server = state.clone();
        let c = Client::fake(&format!("https://scheduled-filing-{}.test", crate::recovery::new_id()), "mail", &[], move |calls| {
            let mut state = server.lock().unwrap();
            let arg = &calls[0][1];
            Ok(vec![match calls[0][0].as_str().unwrap() {
                "EmailSubmission/query" => json!(["EmailSubmission/query", {"ids": ["recovered"], "position":0,"total":1}, "q"]),
                "EmailSubmission/get" => json!(["EmailSubmission/get", {"list": [{"id": arg["ids"][0], "emailId": "reply", "undoStatus": state.0}]}, calls[0][2]]),
                "Mailbox/get" => json!(["Mailbox/get", {"list": []}, "b"]),
                "Email/set" => {
                    state.1 += 1;
                    assert_eq!(arg["update"], json!({"reply": {"mailboxIds/project": true}, "original": {"mailboxIds": {"project": true}}}));
                    json!(["Email/set", {"updated":{"reply":null,"original":null}}, "u"])
                }
                other => panic!("unexpected request {other}"),
            }])
        });
        let plan = Filing::plan(Some("original".into()), Some("project".into()), true).unwrap();
        let account = c.account_for(SUBMISSION);
        remember_filing(&c, "first", "reply", 1000, plan.clone()).unwrap();
        assert_eq!(reconcile_filing(&c, 999), (false, None));
        assert_eq!(reconcile_filing(&c, 1000), (false, None));
        assert_eq!(state.lock().unwrap().1, 0);
        reschedule_filing(&c, &account, "reply", "first", Some(("rescheduled", 2000)));
        state.lock().unwrap().0 = "final";
        assert_eq!(reconcile_filing(&c, 1999), (false, None));
        assert_eq!(reconcile_filing(&c, 2000), (true, None));
        assert_eq!(reconcile_filing(&c, 3000), (false, None));
        assert_eq!(state.lock().unwrap().1, 1);

        remember_filing(&c, "second", "reply", 4000, plan.clone()).unwrap();
        state.lock().unwrap().0 = "canceled";
        assert_eq!(reconcile_filing(&c, 4000), (false, None));
        assert!(read_filing(&filing_path(&c, &account, "reply")).is_none());
        remember_filing(&c, "third", "reply", 5000, plan.clone()).unwrap();
        clear_filing(&c, &account, "reply", "third");
        assert!(read_filing(&filing_path(&c, &account, "reply")).is_none());
        assert_eq!(state.lock().unwrap().1, 1);

        remember_filing(&c, "", "reply", 6000, plan).unwrap();
        state.lock().unwrap().0 = "final";
        assert_eq!(reconcile_filing(&c, 6000), (false, None), "find a submission after losing its create response");
        assert_eq!(reconcile_filing(&c, 6000), (true, None));
        assert_eq!(state.lock().unwrap().1, 2);
    }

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
        let zone = "America/New_York".parse::<crate::zone::Tz>().unwrap();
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
