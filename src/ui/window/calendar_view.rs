//! The window's side of the Calendar screen (Bulwark calendar-view): loading the calendars and
//! events (`calendar::fetch_all`, a worker), expanding them into the occurrences of the range on
//! screen (`calendar::expand`), the writes (create, edit, move, delete, with the scope of a
//! series: `cal_editor`, through the write queue `writeq`), the demo's calendar, and the `cal`
//! automation command. The page itself is `ui::calendar_page`, the editor dialog
//! `ui::calendar_editor`.

use super::*;
use crate::ui::calendar_editor::{Editor, Out};
use crate::ui::calendar_page::{self as cp, Act, CalInfo, Details, Group, Page, SaveReq, View};
use crate::ui::demo_cal;
use crate::ui::textin::Fields as _;
use crate::{cal_editor, cal_extra, calendar, recurrence, writeq};
use crate::cal_extra::TaskTickTarget;
use mdshared_ui::textarea::{Area, Outcome as AreaOutcome};
use chrono::{Local, NaiveDate, NaiveDateTime};
use std::time::Instant;

/// The Calendar screen's state: the page, and the data it was built from.
struct BatchNote {
    occurrence: String,
    id: String,
    text: String,
    ticket: u64,
}

#[derive(Default)]
pub(super) struct CalUi {
    pub page: Option<Page>,
    /// Calendars and events as `calendar::fetch_all` (or the demo) hold them.
    pub(super) cals: Vec<Value>,
    events: Arc<Vec<Value>>,
    expansion: Option<Arc<CalExpansion>>,
    next_expansion: Option<Arc<CalExpansion>>,
    displayed_expansion: Option<Arc<CalExpansion>>,
    task_ticks_waiting: HashMap<String, TaskTickTarget>,
    task_ticks_committed: HashSet<String>,
    task_completion_writing: Option<(u64, Vec<String>)>,
    task_undo_after_write: HashSet<u64>,
    task_batch_writes: usize,
    #[cfg(test)]
    task_results: Option<std::sync::mpsc::Sender<TaskBatchCompletion>>,
    task_batch_events: Option<Arc<Vec<Value>>>,
    task_batch_tokens: HashMap<u64, Vec<(String, cp::TaskWriteToken)>>,
    task_write_revision: u64,
    /// The subscription calendars' ids.
    subs: Vec<String>,
    /// Calendars outside `cals` (the birthday calendar) the user hid.
    hidden_extra: HashSet<String>,
    prefs: Option<calendar::CalPrefs>,
    /// Notes writes outlive the page and keep their original login, even when a reply arrives late.
    notes_by_login: std::collections::HashMap<String, std::rc::Rc<std::cell::RefCell<cp::TaskNotes>>>,
    pub(super) loaded: bool,
    pub(super) loading: bool,
    no_calendar: bool,
    error: Option<String>,
    split_review: Vec<cal_editor::SplitNotice>,
    split_review_busy: bool,
    /// A reload was asked for while one ran.
    pub(super) again: bool,
    search_event: Option<String>,
    pending_import: Option<std::path::PathBuf>,
    /// "Create event…" on a message: the event the editor opens on once the calendar is loaded.
    pending_draft: Option<(cal_editor::MailDraft, std::time::Instant)>,
    /// Demo ids of events made by the editor.
    demo_seq: u32,
    /// This login's webcal subscriptions as `cal_extra::subscriptions` keeps them (address,
    /// name, colour, interval, calendar), for their menu and dialog.
    sub_recs: Vec<Value>,
    /// A refresh of the feeds runs (G-006).
    feeds_busy: bool,
}

#[derive(PartialEq)]
struct CalExpansion {
    events: Arc<Vec<Value>>,
    people: Arc<Vec<Value>>,
    prefs: calendar::CalPrefs,
    from: NaiveDate,
    to: NaiveDate,
    hidden: HashSet<String>,
    query: String,
    view: View,
    fmt: crate::cal_fmt::DateFmt,
    today: NaiveDate,
    cals: Vec<Value>,
    subs: Vec<String>,
    tasks_enabled: bool,
    task_list: Option<String>,
}

struct TaskRows {
    tasks: Vec<cal_extra::TaskItem>,
    counts: Vec<i32>,
    lists: Vec<(String, String, [u8; 3], i32)>,
    links: Vec<cal_extra::TaskLink>,
}

struct CalRows {
    occs: Vec<calendar::Occ>,
    limited: bool,
    month_days: Option<Arc<HashMap<NaiveDate, Vec<usize>>>>,
    agenda: Vec<cal_extra::AgendaRow>,
    split_masters: HashMap<String, Value>,
    ev_colors: HashMap<String, [u8; 3]>,
    tasks: Option<TaskRows>,
}

impl CalExpansion {
    fn build(&self) -> CalRows {
        let (mut occs, mut limited) = calendar::expand_visible(&self.events, &self.people, &self.prefs, self.from, self.to, &self.hidden);
        if !self.query.is_empty() {
            occs.retain(|o| o.title.to_lowercase().contains(&self.query) || o.location.to_lowercase().contains(&self.query));
        }
        let month_days = (self.view == View::Month).then(|| {
            let (days, dropped) = calendar::bounded_day_indices(&occs, self.from, self.to);
            limited |= dropped;
            Arc::new(days)
        });
        let agenda = if self.view == View::Agenda {
            cal_extra::agenda_rows(&occs, self.from, self.to, &self.cals, &self.subs, &self.fmt, self.today)
        } else { Vec::new() };
        let shown: HashSet<&str> = occs.iter().map(|o| o.base.as_str()).collect();
        let in_view = |e: &&Value| e["id"].as_str().is_some_and(|id| shown.contains(id));
        let split_masters = self.events.iter().filter(in_view).filter(|e| !recurrence::rules(e).is_empty() || e["recurrenceOverrides"].is_object())
            .filter_map(|e| Some((e["id"].as_str()?.into(), e.clone()))).collect();
        let shown_events: HashMap<_, _> = self.events.iter().filter(in_view).filter_map(|e| e["id"].as_str().map(|id| (id, e))).collect();
        let ev_colors = occs.iter().filter(|o| o.kind != 2).filter_map(|o| {
            let event = shown_events.get(o.base.as_str())?;
            let color = o.rid.as_deref().and_then(|rid| event["recurrenceOverrides"][rid].get("color"))
                .unwrap_or(&event["color"]);
            let color = calendar::hex_color(color.as_str()?)?;
            Some((o.id.clone(), [color.red(), color.green(), color.blue()]))
        }).collect();
        let tasks = self.tasks_enabled.then(|| {
            let (tasks, counts) = cal_extra::tasks_view(&self.events, &self.cals, &self.hidden, 0, None, self.today, &self.fmt);
            let own = cal_extra::own_lists(&self.cals, &self.subs);
            let flagged = own.iter().any(|c| c["_tasks"] == true);
            let mut open = HashMap::new();
            for task in tasks.iter().filter(|t| !t.finished) { *open.entry(task.form.list.as_str()).or_insert(0) += 1; }
            let lists = own.into_iter().filter(|c| c["id"] != calendar::BIRTHDAY_CAL && (!flagged || c["_tasks"] == true)).map(|c| {
                let id = c["id"].as_str().unwrap_or_default();
                (id.to_owned(), cal_editor::calendar_label(c), cp::color_of(&self.cals, id), open.get(id).copied().unwrap_or(0))
            }).collect();
            TaskRows { tasks, counts, lists, links: cal_extra::task_links(&self.events) }
        });
        CalRows { occs, limited, month_days, agenda, split_masters, ev_colors, tasks }
    }
}

impl CalUi {
    /// A dialog of the page (the editor or a question) has the keyboard.
    pub fn modal(&self) -> bool { self.page.as_ref().is_some_and(|p| p.modal()) }

    fn has_events(&self) -> bool { self.loaded }
    pub(super) fn task_revision(&self) -> u64 { self.task_write_revision }

    pub(super) fn delta_outcome(&self, revision: u64, outcome: crate::livesync::Outcome) -> crate::livesync::Outcome {
        use crate::livesync::Outcome;
        // A delta started before a write acknowledgement can carry the old values. Have the
        // ledger request a full snapshot without advancing to the discarded delta's states.
        if revision != self.task_write_revision && matches!(outcome, Outcome::Apply(_)) { Outcome::Full }
        else { outcome }
    }
}

type TaskPatch = serde_json::Map<String, Value>;
static NEXT_TASK_BATCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub(super) const TASK_BATCH_WAIT: Duration = Duration::from_secs(8);

#[derive(Clone, Default)]
pub(super) struct TaskBatchReceipt {
    outcome: Arc<(std::sync::Mutex<Option<writeq::Res>>, std::sync::Condvar)>,
}

impl TaskBatchReceipt {
    fn complete(&self, result: writeq::Res) {
        let (outcome, ready) = &*self.outcome;
        *outcome.lock().unwrap() = Some(result);
        ready.notify_all();
    }

    fn wait_until(&self, deadline: Instant) -> writeq::Res {
        let (outcome, ready) = &*self.outcome;
        let (result, _) = ready.wait_timeout_while(outcome.lock().unwrap(),
            deadline.saturating_duration_since(Instant::now()), |result| result.is_none()).unwrap();
        result.clone().unwrap_or_else(|| Err("The pending task changes are still saving. Try again once they finish.".into()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TaskRestore {
    id: String,
    previous: TaskTickTarget,
    had_override: bool,
    closed_series: bool,
}

enum TaskChange {
    Complete { id: String, expected: TaskTickTarget, edits: TaskPatch },
    Restore(TaskRestore),
}

impl TaskChange {
    fn complete(id: String, expected: TaskTickTarget) -> Self {
        Self::Complete { id, expected, edits: TaskPatch::new() }
    }

    fn id(&self) -> &str {
        match self {
            Self::Complete { id, .. } | Self::Restore(TaskRestore { id, .. }) => id,
        }
    }

    fn occurrence_id(&self) -> String {
        let target = match self {
            Self::Complete { expected, .. } => expected,
            Self::Restore(restore) => &restore.previous,
        };
        target.occurrence_id(self.id())
    }

    fn patch(self, task: &Value) -> Option<(TaskPatch, Option<TaskRestore>)> {
        match self {
            Self::Complete { id, mut expected, mut edits } => {
                if task["progress"] == "completed" || expected != TaskTickTarget::of(task) { return None; }
                if edits.get("recurrenceRules").is_some_and(Value::is_null) { expected.rid = None; }
                let patch = match expected.rid.as_deref() {
                    Some(rid) => cal_extra::occurrence_progress_patch(task, rid, true),
                    None => TaskPatch::from_iter([("progress".into(), json!("completed"))]),
                };
                let had_override = expected.rid.as_ref().is_some_and(|rid|
                    task["recurrenceOverrides"].get(rid).is_some());
                let closed_series = expected.rid.is_some() && patch.contains_key("progress");
                edits.extend(patch);
                Some((edits, Some(TaskRestore { id, previous: expected, had_override, closed_series })))
            }
            Self::Restore(restore) => {
                let previous = restore.previous;
                if task["progress"] == "cancelled" ||
                    (previous.rid.is_some() && !restore.closed_series && task["progress"] == "completed") {
                    return None;
                }
                let progress = json!(previous.progress);
                let patch = match previous.rid.as_deref() {
                    Some(rid) if task["recurrenceOverrides"][rid]["progress"] == "completed" => {
                        let mut patch = cal_extra::restore_occurrence_progress(task, rid,
                            previous.override_progress.as_deref(), restore.had_override);
                        if restore.closed_series && task["progress"] == "completed" {
                            patch.insert("progress".into(), progress);
                        }
                        patch
                    }
                    None if task["progress"] == "completed" =>
                        TaskPatch::from_iter([("progress".into(), progress)]),
                    _ => return None,
                };
                Some((patch, None))
            }
        }
    }
}

#[derive(Default)]
struct TaskBatchResult {
    written: Vec<String>,
    snapshots: HashMap<String, (Value, Value)>,
    restore: Vec<TaskRestore>,
    error: Option<String>,
}

struct TaskBatchCompletion {
    client: Arc<jmap::Client>,
    batch: u64,
    result: TaskBatchResult,
    completing: Vec<String>,
    notes_login: Option<String>,
    notes: Vec<BatchNote>,
}

enum SplitDecision { Keep, Finish(cal_editor::FinishSplit), DemoFinish }

/// What a write does once the server (or the demo) has it.
enum Op {
    Save(Box<Out>, i32),
    Delete { id: String, scope: i32 },
    Move { id: String, to: NaiveDateTime, all_day: bool, scope: i32 },
    /// A new start and end for a timed occurrence (its edge dragged), on the user's clock.
    Resize { id: String, start: NaiveDateTime, end: NaiveDateTime, scope: i32 },
    Visible(String, bool),
    TaskDone(String, bool),
    /// Reopen occurrence (recurrence id) of a repeating task: the Undo of its tick.
    TaskReopen(String, String),
    NewTask(String, String),
    /// A subtask of a task (its id), with this title, in the task's list.
    NewSubtask(String, String),
    /// Changes to a task: its id and the update.
    TaskPatch(String, serde_json::Map<String, Value>),
    /// An answer to an invitation: the master event id and the scoped JMAP update patch.
    Rsvp { id: String, patch: serde_json::Map<String, Value> },
    /// Undo of an invitation reply: re-read the event on the server, validate occurrence/participant
    /// and that the current answer still matches `(expected_status, expected_note)`, build a fresh
    /// reply patch for `status` on `(scope, rid, pid)`, and send with `ifInState`.
    RsvpUndo {
        id: String,
        rid: Option<String>,
        scope: i32,
        pid: String,
        status: String,
        note: Option<String>,
        expected_status: String,
        expected_note: String,
    },
    /// Changes to an event as a whole (another calendar, a colour of its own), no messages sent.
    EventPatch(String, serde_json::Map<String, Value>),
    EventColor(String, Option<String>, i32),
}

/// Shared attendee summary used by both the meeting card (`cal_card_meta`) and Day details (`cal_details`).
struct GuestSummary {
    organiser: Option<(String, bool)>,
    other_guests: Vec<String>,
    guest_count: usize,
    guests_line: String,
}

fn guest_summary(event: &Value, me: &[String]) -> GuestSummary {
    let org_addr = event["organizerCalendarAddress"].as_str().unwrap_or("")
        .trim().strip_prefix("mailto:").unwrap_or_else(|| event["organizerCalendarAddress"].as_str().unwrap_or("").trim());
    let mut organiser: Option<(String, bool)> = None;
    let mut other_guests: Vec<String> = Vec::new();
    let mut counts = [0usize; 4]; // accepted, tentative, declined, waiting
    let mut guest_count = 0usize;
    if let Some(ps) = event["participants"].as_object() {
        for p in ps.values() {
            let email = calendar::participant_email(p);
            let name = p["name"].as_str().filter(|n| !n.trim().is_empty()).map(|s| s.trim().to_string()).unwrap_or_else(|| email.clone());
            let owner = p["roles"]["owner"] == true || (!org_addr.is_empty() && email.eq_ignore_ascii_case(org_addr));
            let is_me = me.iter().any(|m| m.eq_ignore_ascii_case(&email));
            if owner && organiser.is_none() {
                organiser = Some((name, is_me));
                continue;
            }
            match p["participationStatus"].as_str().unwrap_or("needs-action") {
                "accepted" => counts[0] += 1,
                "tentative" => counts[1] += 1,
                "declined" => counts[2] += 1,
                _ => counts[3] += 1,
            }
            guest_count += 1;
            if !name.is_empty() {
                other_guests.push(name);
            }
        }
    }
    if organiser.is_none() && !org_addr.is_empty() {
        let is_me = me.iter().any(|m| m.eq_ignore_ascii_case(org_addr));
        organiser = Some((org_addr.to_string(), is_me));
    }
    let guests_line = if guest_count > 0 {
        let parts: Vec<String> = [(counts[0], "accepted"), (counts[1], "maybe"), (counts[2], "declined"), (counts[3], "waiting")].iter()
            .filter(|(n, _)| *n > 0).map(|(n, w)| format!("{n} {w}")).collect();
        let heading = calendar::guest_count_label(guest_count);
        if parts.is_empty() { heading } else { format!("{heading}: {}", parts.join(", ")) }
    } else {
        String::new()
    };
    GuestSummary { organiser, other_guests, guest_count, guests_line }
}

/// Compact meeting-card metadata extracted from a JMAP CalendarEvent: valid http(s) meeting link,
/// organiser `(name, is_me)`, other guests' names for the avatar stack, and guest status summary.
fn cal_card_meta(event: &Value, me: &[String]) -> cp::CardMeta {
    let meeting_link = reqwest::Url::parse(cal_editor::meeting_link_of(event).trim()).ok()
        .filter(|url| matches!(url.scheme(), "https" | "http") && url.has_host()).map(String::from);
    let summary = guest_summary(event, me);
    let location = calendar::physical_location_of(event);
    cp::CardMeta {
        location,
        meeting_link,
        organiser: summary.organiser,
        other_guests: summary.other_guests,
        guest_count: summary.guest_count,
        guests_line: summary.guests_line,
    }
}

use crate::calendar::apply_event_patch as apply_patch;

/// What a scoped save of an occurrence does, as steps on the events the demo holds (the same
/// steps `cal_editor::save_scoped` takes against a server).
enum Step { Update(String, serde_json::Map<String, Value>), Create(Value) }

fn plan_save(master: &Value, rid: &str, data: &serde_json::Map<String, Value>, scope: i32, occ_start: Option<NaiveDateTime>, me: &[String]) -> (Vec<Step>, usize) {
    plan_save_for(master, rid, data, scope, occ_start, me, None)
}

fn plan_save_for(master: &Value, rid: &str, data: &serde_json::Map<String, Value>, scope: i32, occ_start: Option<NaiveDateTime>, me: &[String], on_behalf: Option<&cal_editor::OrganizerOnBehalf>) -> (Vec<Step>, usize) {
    if data.is_empty() { return (vec![], 0); }
    let mid = master["id"].as_str().unwrap_or("").to_string();
    let old_start = occ_start.unwrap_or_else(|| cal_editor::occurrence_of(master, Some(rid)).0);
    match cal_editor::effective_scope(master, rid, scope) {
        0 => { let ov = cal_editor::occurrence_override(master, rid, data); (vec![Step::Update(mid, cal_editor::override_patch(master, rid, ov))], 0) }
        1 => {
            let trunc = cal_editor::truncate_patch(master, rid);
            let (next, dropped) = cal_editor::following_series_for(master, rid, data, me, on_behalf);
            (vec![Step::Create(Value::Object(next)), Step::Update(mid, trunc)], dropped)
        }
        _ => (vec![Step::Update(mid, cal_editor::scoped_series_update_for(master, rid, old_start, data, me, on_behalf))], 0),
    }
}

/// The save, run against the server (blocking, off the UI thread).
fn run_save(c: &jmap::Client, out: &Out, master: Option<&Value>, scope: i32) -> Result<usize, String> {
    let mut form = out.form.clone();
    // Stalwart only sends invitations when the organizer is an address of the calendar's owner (#2158).
    // Asked here also when the account's name is an address: only the server tells a group, for
    // which nobody is named as the sender.
    if form.organizer && !form.attendees.is_empty() {
        let (acc, _) = calendar::server_ref(c, &form.calendar);
        if acc != c.account_for(calendar::CAL) {
            if let Some(owner) = cal_editor::fetch_account_owner(c, &acc) {
                let mut on_behalf = cal_editor::organizer_on_behalf_of(&owner, &form.me);
                // a meeting already organized under another address of the owner keeps it
                if let (Some(o), Some(now)) = (on_behalf.as_mut(), out.event.as_ref().and_then(cal_editor::event_organizer)) {
                    if owner.emails.iter().any(|e| e.eq_ignore_ascii_case(now.email.trim())) { o.email = now.email; }
                }
                form.organizer_on_behalf = on_behalf;
            } else {
                return Err("Could not verify the shared calendar owner. No invitations were sent. Try saving again.".into());
            }
        }
    }
    match &out.event {
        None => {
            let (mut data, send) = cal_editor::build_data(&form, None, None);
            let (acc, sid) = calendar::server_ref(c, &form.calendar);
            data.insert("calendarIds".into(), json!({ sid: true }));
            cal_editor::create(c, &acc, cal_editor::new_event_data(data), send).map(|_| 0)
        }
        Some(e) => {
            let (data, send) = cal_editor::build_data(&form, Some(e), out.occ.as_ref().map(|o| (o.1, o.2)));
            if data.is_empty() { return Ok(0); }
            match (&out.occ, master) {
                (Some((rid, start, _)), Some(m)) if out.series => cal_editor::save_scoped_for(c, m, rid, &data, send, scope, Some(*start), &form.me, form.organizer_on_behalf.as_ref()),
                _ => cal_editor::update(c, e["id"].as_str().unwrap_or(""), data, send).map(|_| 0),
            }
        }
    }
}

fn save_confirmation(mut message: String, dropped: usize) -> String {
    if dropped > 0 {
        let suffix = if dropped == 1 { "" } else { "s" };
        message += &format!(" {dropped} recurring exception{suffix} dropped.");
    }
    message
}

fn day_text(d: NaiveDate) -> String { d.format("%Y-%m-%d").to_string() }

/// The status while the calendar is read again; the read's end takes it away.
const REREAD: &str = "Reading the calendar again\u{2026}";
/// An edit, a subscription or an unsubscribe asked for while the web calendars are read.
const FEEDS_BUSY: &str = "The web calendars are being read. Try again in a moment.";

/// An .ics file's bytes for the import (a worker): 10 MB at most (Bulwark MAX_FILE_SIZE).
fn import_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    const LIMIT: u64 = 10 * 1024 * 1024;
    let too_large = || "This file is too large to import (10 MB at most).".to_string();
    let failed = |e| format!("Could not read the file: {e}");
    let (file, meta) = crate::local_file::open(path).map_err(failed)?;
    if meta.len() > LIMIT { return Err(too_large()); }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(failed)?;
    if bytes.len() as u64 > LIMIT { return Err(too_large()); }
    Ok(bytes)
}

fn parse_import(live: Option<&jmap::Client>, bytes: Vec<u8>) -> Result<Vec<Value>, String> {
    match live {
        Some(c) => cal_extra::parse_ics(c, bytes),
        None => Ok(demo_cal::read_ics(&String::from_utf8_lossy(&bytes))),
    }
}

fn prepare_import(source: &str, mut events: Vec<Value>, targets: Vec<(String, String, [u8; 3])>, fmt: &crate::cal_fmt::DateFmt) -> Result<crate::ui::cal_dialogs::ImportDlg, String> {
    cal_extra::validate_calendar(&events)?;
    events.retain(|e| !calendar::is_task(e));
    if events.is_empty() { return Err("There are no events to import from this calendar.".into()); }
    for event in &mut events {
        // Keep even a missing UID stable across retries after a lost server response.
        if event["uid"].as_str().is_none_or(str::is_empty) { event["uid"] = json!(calendar::new_uid()); }
    }
    Ok(crate::ui::cal_dialogs::ImportDlg::new(source, events, targets, fmt))
}

impl Shell {
    /// The Calendar screen is the view and has its page (it draws its own sidebar).
    pub(super) fn cal_on(&self) -> bool { self.view == RailItem::Calendar && self.cal.page.is_some() && !self.signed_out() }

    /// The search field's text filters the current calendar or task list.
    pub(super) fn cal_search(&mut self, cx: &mut Cx<'_, Msg>) {
        let q = self.search.text().to_string();
        if let Some(p) = self.cal.page.as_mut() {
            let act = p.set_query(q);
            if p.view == View::Tasks {
                self.cal_act(cx, act);
                return;
            }
        }
        self.cal_expand();
    }

    pub(super) fn cal_submit_search(&mut self, cx: &mut Cx<'_, Msg>) {
        let width = self.frame(cx).content.w;
        let query = self.search.text().to_owned();
        if let Some(page) = self.cal.page.as_mut().filter(|page| page.view == View::Tasks) {
            let act = page.submit_search(query, width);
            self.cal_act(cx, act);
        }
    }

    /// A dialog of the Calendar screen is up.
    pub(super) fn cal_modal(&self) -> bool { self.cal_on() && self.cal.modal() }

    /// Reset the calendar snapshot and keep each login's unacknowledged Notes writes.
    pub(super) fn cal_reset(&mut self) {
        self.cal_flush_task_ticks_now();
        let view = self.cal.page.is_some();
        self.cal = CalUi { notes_by_login: std::mem::take(&mut self.cal.notes_by_login),
            task_write_revision: self.cal.task_write_revision + 1, ..CalUi::default() };
        if view {
            let mut page = self.cal_new_page();
            if self.view == RailItem::Calendar { page.query = self.search.text().to_string(); }
            self.cal.page = Some(page);
        }
    }

    fn cal_notes_login(&self) -> Option<String> {
        match &self.session {
            Session::Live { client, .. } => Some(client.state_key()),
            Session::Demo { account } => Some(format!("demo:{account}")),
            _ => None,
        }
    }

    fn cal_bind_notes(&mut self) {
        let Some(login) = self.cal_notes_login() else { return };
        if let Some(page) = self.cal.page.as_mut() {
            page.task_notes = self.cal.notes_by_login.entry(login).or_default().clone();
        }
    }

    pub(super) fn cal_today(&self) -> (NaiveDate, NaiveDateTime) {
        if demo::mockups() { (demo_cal::mock_today(), demo_cal::mock_now()) } else { let n = Local::now().naive_local(); (n.date(), n) }
    }

    pub(super) fn cal_new_page(&self) -> Page {
        let (today, now) = self.cal_today();
        let mut p = Page::new(today, now);
        p.frozen = demo::mockups();
        p
    }

    /// The rail's Calendar.
    pub(super) fn open_calendar(&mut self) {
        let notice = self.leave_settings_notice();
        if self.cal.page.is_none() { self.cal.page = Some(self.cal_new_page()); }
        self.switch_view(RailItem::Calendar);
        self.status.clear();
        self.cal_load(false);
        // the calendar settings may have changed while away (Settings is a view of its own)
        self.cal_sync();
        if let Some(p) = self.cal.page.as_mut() { p.unpeek(); }
        if let Some(notice) = notice { self.status = notice; }
        self.focus.focus(Fid::Calendar);
    }

    pub(super) fn open_calendar_link(&mut self, feed: Option<&str>, file: Option<std::path::PathBuf>) {
        if self.cal.modal() {
            self.status = "Finish the open calendar editor before opening another link.".as_warning();
            return;
        }
        self.open_calendar();
        if self.cal.no_calendar {
            self.status = "This account has no calendar support.".as_warning();
        } else if let Some(feed) = feed {
            use crate::ui::cal_dialogs::{Dialog, Dlg, SubDlg};
            if let Some(page) = &mut self.cal.page {
                page.menu_close();
                page.dlg = Some(Dlg::new(Dialog::Subscribe(SubDlg::new("", feed, "", None, 60))));
            }
        } else {
            self.cal.pending_import = file;
            self.cal_open_pending_file();
        }
    }

    fn cal_open_pending_file(&mut self) {
        if self.cal.loading { return; }
        if let Some(path) = self.cal.pending_import.take() { self.cal_import_path(path); }
        // a draft older than five minutes is dropped (Bulwark DRAFT_TTL_MS)
        if let Some((draft, at)) = self.cal.pending_draft.take() { if at.elapsed() < std::time::Duration::from_secs(300) { self.cal_open_draft(draft); } }
    }

    /// "Export as .ics" (Bulwark downloadEventICS): the event of occurrence `id`, the whole
    /// series for a repeating one, as an iCalendar file where the user says.
    fn cal_export_ics(&mut self, id: &str) {
        let Some((master, _)) = self.cal_event(id) else { self.status = "That event is gone.".as_warning(); return };
        let (name, text) = calendar::event_ics(&master);
        let Some(path) = crate::automation::save_file(&name, "iCalendar file", &["ics"]) else { return };
        self.status = match std::fs::write(&path, text) {
            Ok(()) => format!("Saved {}", path.display()).into(),
            Err(e) => format!("The event could not be saved: {e}").as_error(),
        };
    }

    /// "Create event…" on the open message (Bulwark 1.22.0 #1579): the calendar opens on a new
    /// event filled in from it; nothing is saved until Save.
    pub(super) fn create_event_from_message(&mut self) {
        let Some(m) = self.rx.msg.as_deref().cloned() else { return };
        self.create_event_from(m);
    }

    /// "Create event…" from message `m` (the open one, or a card of its conversation).
    pub(super) fn create_event_from(&mut self, m: Value) {
        if self.cal.modal() {
            self.status = "Save or close the event you\u{2019}re editing first.".as_warning();
            return;
        }
        let draft = cal_editor::event_draft_from_mail(&m, &self.cal_me());
        self.open_calendar();
        if self.cal.no_calendar {
            self.status = "This account has no calendar support.".as_warning();
            return;
        }
        self.cal.pending_draft = Some((draft, std::time::Instant::now()));
        self.cal_open_pending_file();
    }

    /// The editor of a new event from a message: at the next full hour, for the default length.
    fn cal_open_draft(&mut self, d: cal_editor::MailDraft) {
        let (today, _) = self.cal_today();
        let (start, _) = cal_editor::new_event_times(today, -1, 0);
        let len = self.cal.prefs.as_ref().map_or(60, |p| p.event_length);
        if let Err(e) = self.cal_open_new(start, start + chrono::Duration::minutes(len), false) {
            self.status = e.as_warning();
            return;
        }
        if let Some(ed) = self.cal.page.as_mut().and_then(|p| p.editor.as_mut()) {
            ed.prefill(&d.title, &d.notes, d.guests);
            ed.mark_unsaved();
        }
    }

    pub(super) fn open_global_event(&mut self, id: &str, date: &str) {
        self.open_calendar();
        if let Some(page) = self.cal.page.as_mut() {
            if page.editor.is_some() { self.status = "Save or close the event you’re editing first.".as_warning(); return; }
            if let Ok(day) = NaiveDate::parse_from_str(date, "%Y-%m-%d") {
                page.anchor = day;
                page.set_view(cp::View::Day);
            }
        }
        self.cal.search_event = Some(id.into());
        self.cal_expand();
        self.select_global_event();
    }

    pub(super) fn update_revoked_editor(&mut self) -> bool {
        let Session::Live { client, .. } = &self.session else { return false };
        if client.is_rejected() { return false; } // The rejected-session path suspends the editor.
        self.cal.page.as_mut().is_some_and(|page| {
            page.update_editor_grant(|account| client.cached_account_supports(calendar::CAL, account))
        })
    }

    fn select_global_event(&mut self) {
        if self.view != RailItem::Calendar || !self.cal.loaded || self.cal.expansion.is_some() { return; }
        let Some(id) = self.cal.search_event.take() else { return };
        if !self.select_calendar_occurrence(&id, false) {
            if let Err(error) = self.cal_open_editor(calendar::base_id(&id)) { self.status = error.as_warning(); }
        }
    }

    fn select_calendar_occurrence(&mut self, id: &str, exact: bool) -> bool {
        let occurrence = self.cal.page.as_ref().filter(|p| !p.loading).and_then(|p| p.occs.iter().find(|o| o.id == id || (!exact && o.base == id)).map(|o| o.id.clone()));
        let Some(id) = occurrence else { return false };
        let details = self.cal_details(&id);
        if let Some(page) = self.cal.page.as_mut() { page.sel = Some(id); page.details = details; }
        true
    }

    /// Something outside the Calendar screen changed the calendar (an invitation's banner): the
    /// calendar, if read already, is read again, and so are the reminders.
    pub(super) fn calendar_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.cal.loaded || self.cal.loading { self.cal_load(true); }
        self.fetch_reminders(cx, true);
    }

    /// Reads the calendars and events (once, or `again`), then shows them.
    pub(super) fn cal_load(&mut self, again: bool) {
        match &self.session {
            // the demo's artificial delay (`MDMAIL_DEMO_LATENCY_MS`): the calendar comes after it, as a server's would
            Session::Demo { account } if !self.cal.loaded && !super::preload::demo_latency().is_zero() => {
                if !self.cal.loading {
                    self.cal.loading = true;
                    let (account, lat, today) = (*account, super::preload::demo_latency(), self.cal_today().0);
                    std::thread::spawn(move || {
                        std::thread::sleep(lat);
                        post::hop(move |sh, cx| {
                            sh.cal.loading = false;
                            sh.cal_install_demo(account, today);
                            sh.cal_sync();
                            sh.cal_open_pending_file();
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            Session::Demo { account } => {
                if !self.cal.loaded { let (account, today) = (*account, self.cal_today().0); self.cal_install_demo(account, today); }
            }
            Session::Live { client, .. } => {
                if !client.has(calendar::CAL) { self.cal.no_calendar = true; }
                else if self.cal.loading { if again { self.cal.again = true; } }
                else if again || !self.cal.loaded {
                    self.cal.loading = true;
                    let c = client.clone();
                    let view = crate::livesync::View::Calendar;
                    let gen = crate::livesync::begin_load(view);
                    let task_revision = self.cal.task_write_revision;
                    std::thread::spawn(move || {
                        let split_recovery = cal_editor::pending_splits(&c);
                        let res = calendar::fetch_all(&c);
                        let recs = cal_extra::subscriptions(&c);
                        let subs = cal_extra::subscription_calendars(&recs);
                        post::hop(move |sh, cx| {
                            if !sh.is_live(&c) { return; }
                            sh.cal.loading = false;
                            if task_revision != sh.cal.task_write_revision {
                                crate::livesync::load_failed(view, &c.state_key(), gen);
                                sh.cal.again = false;
                                sh.cal_load(true);
                                return;
                            }
                            match res {
                                Ok(mut l) => {
                                    if crate::livesync::loaded(view, &c.state_key(), &l.states, l.complete, gen) {
                                        sh.pim_reconnect_pending.insert(view);
                                    }
                                    let session = c.session_snapshot();
                                    let primary = c.account_for(calendar::CAL);
                                    l.events.retain(|e| e["_acc"].as_str().is_none_or(|account| account == primary ||
                                        jmap::account_supports(&session, calendar::CAL, account)));
                                    sh.cal.cals = l.cals;
                                    sh.cal.events = Arc::new(l.events);
                                    if let Some(page) = sh.cal.page.as_mut() {
                                        page.reconcile_cached_events(Arc::make_mut(&mut sh.cal.events).as_mut_slice());
                                    }
                                    sh.cal.subs = subs;
                                    sh.cal.sub_recs = recs;
                                    sh.cal.loaded = true;
                                    sh.cal.error = None;
                                }
                                Err(e) => {
                                    crate::livesync::load_failed(view, &c.state_key(), gen);
                                    sh.cal.error = Some(e);
                                }
                            }
                            sh.cal_sync();
                            sh.cal_open_pending_file();
                            if sh.status == REREAD { sh.status.clear(); }
                            sh.cal_split_recovery(split_recovery);
                            if std::mem::take(&mut sh.cal.again) { sh.cal_load(true); }
                            // the feeds whose interval has passed are read again (Bulwark on opening the calendar)
                            else { sh.cal_feeds(None); }
                            sh.retry_pim_after_load(view);
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            _ => {}
        }
        if !self.cal.loaded { self.cal_sync(); }
    }

    pub(super) fn apply_calendar_push(&mut self, cx: &mut Cx<'_, Msg>, c: &jmap::Client, ds: &[crate::livesync::Applied]) {
        let colors = settings::snapshot().get(calendar::SHARED_COLORS).cloned().unwrap_or(Value::Null);
        calendar::apply_deltas(&mut self.cal.cals, Arc::make_mut(&mut self.cal.events), &calendar::calendar_accounts(c),
            &c.account_for(calendar::CAL), c.login_key(), &colors, ds);
        if let Some(page) = self.cal.page.as_mut() {
            page.reconcile_cached_events(Arc::make_mut(&mut self.cal.events).as_mut_slice());
        }
        self.cal_sync();
        if ds.iter().any(|(_, _, _, delta)| !delta.fetched.is_empty() || !delta.destroyed.is_empty()) { self.fetch_reminders(cx, true); }
    }

    /// Puts the demo account's calendars and events in.
    fn cal_install_demo(&mut self, account: usize, today: NaiveDate) {
        match demo_cal::data(account, today) {
            Some(d) => {
                self.cal.subs = d.cals.iter().filter(|c| c["_sub"] == true).filter_map(|c| c["id"].as_str().map(String::from)).collect();
                self.cal.cals = d.cals;
                self.cal.events = Arc::new(d.events);
                self.cal.loaded = true;
            }
            None => self.cal.no_calendar = true,
        }
    }

    /// The page takes the held calendars and events: the sidebar's list and the occurrences.
    pub(super) fn cal_split_recovery(&mut self, result: cal_editor::SplitRecovery) {
        self.cal.split_review = result.review;
        if let Some(page) = self.cal.page.as_mut() { page.split_review.clone_from(&self.cal.split_review); }
        if let Some(error) = result.error { self.status = error.as_error(); }
    }

    pub(super) fn cal_sync(&mut self) {
        self.cal_bind_notes();
        self.update_revoked_editor();
        let note = if self.cal.no_calendar { Some("This server has no calendar. Calendar needs a server with JMAP calendars, such as Stalwart.".to_string()) }
            else if let Some(e) = self.cal.error.clone().filter(|_| !self.cal.loaded) { Some(format!("Could not load the calendar: {e}")) }
            else { None };
        let refresh_error = self.cal.error.as_ref().filter(|_| self.cal.loaded && !self.cal.no_calendar)
            .map(|error| format!("Could not refresh the calendar: {error}"));
        let retry = !self.cal.no_calendar && self.cal.error.is_some();
        let loading = !self.cal.no_calendar && !self.cal.has_events() && self.cal.error.is_none();
        let prefs = calendar::cal_prefs();
        self.cal.prefs = Some(prefs.clone());
        let (today, now) = self.cal_today();
        let mock = demo::mockups();
        let Some(page) = self.cal.page.as_mut() else { return };
        page.note = note;
        page.refresh_error = refresh_error;
        page.note_retry = retry;
        page.split_review.clone_from(&self.cal.split_review);
        if !self.cal.loaded { page.loading = loading; }
        let pending = page.apply_prefs(&prefs, mock);
        page.fmt = crate::cal_fmt::DateFmt::new(crate::cal_fmt::Region::of(&crate::settings::date_locale()), prefs.h12);
        if page.frozen { page.today = today; page.now = now; }
        let mut cals: Vec<CalInfo> = self.cal.cals.iter().map(|c| {
            let id = c["id"].as_str().unwrap_or("").to_string();
            let sub = self.cal.subs.contains(&id);
            CalInfo {
                name: cal_editor::calendar_label(c), color: cp::color_of(&self.cal.cals, &id), shown: c["isVisible"] != false,
                writable: cal_editor::writable(c, sub), group: if sub { Group::Subscribed } else { Group::Mine },
                tasks: c["_tasks"] == true, id,
            }
        }).collect();
        if prefs.birthdays {
            let id = calendar::BIRTHDAY_CAL.to_string();
            cals.push(CalInfo { color: cp::color_of(&[], &id), shown: !self.cal.hidden_extra.contains(&id), name: "Birthdays".into(), writable: false, group: Group::Mine, tasks: false, id });
        }
        page.cals = cals;
        self.cal_expand();
        self.select_global_event();
        if let Act::TaskPatch(id, patch) = pending {
            self.cal_write(Op::TaskPatch(id, patch), String::new());
        }
    }

    /// The occurrences of the range on screen, the agenda and the task list.
    fn cal_expand(&mut self) { self.cal_expand_range(false); }

    fn cal_expand_range(&mut self, extend_agenda: bool) {
        let mut cpf = self.cal.prefs.clone().unwrap_or_else(calendar::cal_prefs);
        // the mockups' grid shows events only
        if demo::mockups() { cpf.tasks_on_calendar = false; }
        let has_events = self.cal.has_events();
        let Some(page) = self.cal.page.as_mut() else { return };
        if !has_events {
            self.cal.expansion = None;
            self.cal.next_expansion = None;
            self.cal.displayed_expansion = None;
            page.agenda_extending = false;
            page.recurrence_limited = false;
            page.occs.clear();
            page.rsvp_of.clear();
            page.rsvp_master_ok.clear();
            page.card_meta.clear();
            page.month_days = None;
            page.agenda.clear();
            page.tasks.clear();
            return;
        }
        let (from, to) = page.range();
        let people = if cpf.birthdays { cal_extra::people() } else { Default::default() };
        let events = self.cal.task_batch_events.as_ref().unwrap_or(&self.cal.events).clone();
        let job = Arc::new(CalExpansion { events, prefs: cpf, from, to, people,
            hidden: page.cals.iter().filter(|c| !c.shown).map(|c| c.id.clone()).collect(),
            query: if page.view == View::Tasks { String::new() } else { page.query.trim().to_lowercase() },
            view: page.view, fmt: page.fmt, today: page.today,
            cals: self.cal.cals.clone(), subs: self.cal.subs.clone(), tasks_enabled: page.tasks_enabled,
            task_list: page.task_list.clone() });
        let latest = self.cal.next_expansion.as_ref().or(self.cal.expansion.as_ref()).or(self.cal.displayed_expansion.as_ref());
        if latest.is_some_and(|previous| previous.as_ref() == job.as_ref()) {
            if self.cal.expansion.is_none() && self.cal.task_batch_writes == 0 {
                for id in self.cal.task_ticks_committed.drain() {
                    page.task_ticks.remove(&id);
                    page.task_ticks_saving.remove(&id);
                }
            }
            return;
        }
        // Keep the old rows usable while an update for the displayed range is built.
        if !extend_agenda && self.cal.displayed_expansion.as_ref().is_none_or(|old|
            (old.view, old.from, old.to) != (job.view, job.from, job.to)) {
            page.begin_expansion();
        }
        if self.demo {
            let result = job.build();
            self.cal_expanded(job, result);
            return;
        }
        if self.cal.expansion.is_some() { self.cal.next_expansion = Some(job); }
        else { self.run_cal_expansion(job); }
    }

    fn run_cal_expansion(&mut self, job: Arc<CalExpansion>) {
        self.cal.expansion = Some(job.clone());
        std::thread::spawn(move || {
            let result = job.build();
            post::hop(move |sh, cx| {
                if !sh.cal.expansion.as_ref().is_some_and(|pending| Arc::ptr_eq(pending, &job)) { return; }
                sh.cal.expansion = None;
                if let Some(next) = sh.cal.next_expansion.take() { sh.run_cal_expansion(next); return; }
                sh.cal_expanded(job, result);
                sh.select_global_event();
                cx.request_redraw_all();
            });
        });
    }

    fn cal_expanded(&mut self, job: Arc<CalExpansion>, result: CalRows) {
        self.cal.displayed_expansion = Some(job);
        let me = self.cal_me();
        let Some(page) = self.cal.page.as_mut() else { return };
        page.loading = false;
        page.agenda_extending = false;
        if self.cal.task_batch_writes == 0 {
            for id in self.cal.task_ticks_committed.drain() {
                page.task_ticks.remove(&id);
                page.task_ticks_saving.remove(&id);
            }
        }
        page.occs = result.occs;
        // Per-occurrence RSVP status and meeting-card metadata (resolved from each merged occurrence
        // so rescheduled links, removed links, and occurrence-specific replies never leak master state).
        page.rsvp_of.clear();
        page.rsvp_master_ok.clear();
        page.card_meta.clear();
        for o in &page.occs {
            if o.kind != 0 { continue; }
            let Some(master) = self.cal.events.iter().find(|e| e["id"] == o.base.as_str()) else { continue };
            page.rsvp_master_ok.entry(o.base.clone())
                .or_insert_with(|| calendar::rsvp_in(master, &self.cal.cals, &self.cal.subs, &me).is_some());
            let merged = Self::cal_merged(master, o.rid.as_deref());
            if let Some((_, st, _)) = calendar::rsvp_in(&merged, &self.cal.cals, &self.cal.subs, &me) {
                page.rsvp_of.insert(o.id.clone(), st);
            }
            page.card_meta.insert(o.id.clone(), cal_card_meta(&merged, &me));
        }
        page.recurrence_limited = result.limited;
        page.month_days = result.month_days;
        page.agenda = result.agenda;
        page.split_masters = result.split_masters;
        page.set_scope_context(self.cal.cals.clone(), me);
        page.ev_colors = result.ev_colors;
        if let Some(TaskRows { tasks, counts, lists, links }) = result.tasks {
            page.task_lists = lists;
            if page.task_list.as_ref().is_some_and(|l| page.task_lists.iter().all(|x| &x.0 != l)) { page.task_list = None; }
            // nested again: a parent in another list is not shown with one list picked
            page.tasks = match page.task_list.as_ref() { Some(l) => cal_extra::nest_tasks(tasks.into_iter().filter(|t| &t.form.list == l).collect()), None => tasks };
            page.task_counts = counts;
            page.task_links = links;
            page.refresh_task_parents();
        }
        // the selection and its details go when what they name went, and follow its changes
        if let Some(id) = page.sel.clone() { if page.occs.iter().all(|o| o.id != id) { page.sel = None; page.details = None; } }
        if let Some(id) = self.cal.page.as_ref().filter(|p| p.details.is_some()).and_then(|p| p.sel.clone()) {
            let d = self.cal_details(&id);
            if let Some(p) = self.cal.page.as_mut() { p.details = d; }
        }
        if let Some(act) = self.cal.page.as_mut().and_then(Page::close_task_outside_results) {
            self.cal_new_subtasks();
            self.cal_task_act(act, Instant::now());
        }
    }

    /// The occurrence `id` of the page: its event (master), the occurrence's times on the event's
    /// own clock and the recurrence id.
    fn cal_event(&self, id: &str) -> Option<(Value, Option<(String, NaiveDateTime, NaiveDateTime)>)> {
        let base = calendar::base_id(id);
        let master = self.cal.events.iter().find(|e| e["id"] == base)?.clone();
        let rid = calendar::rid_of(id).map(String::from);
        let occ = rid.map(|r| { let (s, e, _) = cal_editor::occurrence_of(&master, Some(&r)); (r, s, e) });
        Some((master, occ))
    }

    /// The event with the occurrence's own changes put over it (what the editor shows).
    fn cal_merged(master: &Value, rid: Option<&str>) -> Value {
        rid.map_or_else(|| master.clone(), |rid| cal_editor::occurrence_event(master, rid))
    }

    fn cal_me(&self) -> Vec<String> {
        match &self.session {
            Session::Live { client, .. } => cal_editor::me(client),
            Session::Demo { account } => {
                let mut addrs = self.me();
                if let Some(a) = demo::accounts().get(*account) {
                    if !addrs.iter().any(|x| x.eq_ignore_ascii_case(&a.email)) { addrs.push(a.email.clone()); }
                }
                addrs
            }
            _ => self.me(),
        }
    }

    /// A drag or resize of this event sends its guests the new time: the user organizes it and
    /// it has guests (the save path then asks the server to send scheduling mail).
    fn cal_tells_guests(&self, id: &str) -> bool {
        let base = calendar::base_id(id);
        let me = self.cal_me();
        self.cal.events.iter().find(|e| e["id"] == base).is_some_and(|e| cal_editor::delete_sends(e, &me))
    }

    /// Opens the editor on an occurrence (a plain event: its own times).
    fn cal_open_editor(&mut self, id: &str) -> Result<(), String> {
        if let (Some((account, _)), Some(client)) = (id.split_once('~'), self.cal_live()) {
            if client.current_granted_account(calendar::CAL, Some(account)).is_none() { return Err("That calendar is no longer available.".into()); }
        }
        let (master, occ) = self.cal_event(id).ok_or("That event is gone.")?;
        let cal = calendar::first_calendar(&master);
        if !self.cal.page.as_ref().is_some_and(|p| p.writable(&cal)) { return Err("This calendar is read-only.".into()); }
        if calendar::is_task(&master) { return Err("Tasks are edited in the Tasks view.".into()); }
        let merged = Self::cal_merged(&master, occ.as_ref().map(|o| o.0.as_str()));
        // no webcal subscription to move the event into (a refresh would delete it), except its own
        let own: Vec<Value> = self.cal.cals.iter().filter(|c| c["id"] == cal.as_str() || !self.cal.subs.iter().any(|s| c["id"] == s.as_str())).cloned().collect();
        let mut ed = Editor::edit(merged, id.to_string(), occ, &own, self.cal_me());
        ed.set_week(self.cal.prefs.as_ref().map_or(1, |p| p.first_dow));
        self.cal_overlap_source(&mut ed);
        self.cal_sources(&mut ed);
        if let Some(p) = self.cal.page.as_mut() { p.close_preview(); p.editor = Some(ed); }
        Ok(())
    }

    /// The loaded events an editor warns about overlapping (Bulwark #1685): the occurrences from a
    /// week before the event to two months after it.
    fn cal_overlap_source(&self, ed: &mut Editor) {
        let day = ed.form().start.date();
        let occs = calendar::occurrences_in(&self.cal.events, day - chrono::Duration::days(7), day + chrono::Duration::days(62));
        let h12 = self.cal.prefs.as_ref().is_some_and(|p| p.h12);
        ed.set_others(cal_editor::overlap_candidates(&self.cal.events, &occs, &self.cal.cals, &self.cal_me()), h12);
    }

    /// The guest suggestions of an editor: the contacts and the people written to, read once per
    /// session (the composer's sources); an editor opened before they arrive gets them then.
    fn cal_sources(&mut self, ed: &mut Editor) {
        if self.comp.rcpt.is_none() { self.load_recipients(); }
        if let Some(s) = self.comp.rcpt.clone() { ed.set_sources(s); }
    }

    /// The sources came in: an editor already open takes them.
    pub(super) fn cal_sources_arrived(&mut self, s: &std::rc::Rc<crate::recipients::Sources>) {
        if let Some(ed) = self.cal.page.as_mut().and_then(|p| p.editor.as_mut()) { ed.set_sources(s.clone()); }
    }

    fn cal_duplicate_source(&self, id: &str, saved: Option<&Out>) -> Result<(Value, Option<(String, NaiveDateTime, NaiveDateTime)>), String> {
        if let Some(out) = saved.filter(|out| out.id.as_deref() == Some(id)) {
            let mut event = out.event.clone().ok_or("That event is gone.")?;
            let (data, _) = cal_editor::build_data(&out.form, Some(&event), out.occ.as_ref().map(|o| (o.1, o.2)));
            apply_patch(&mut event, &data);
            let occ = out.occ.as_ref().map(|(rid, start, _)| {
                if !data.contains_key("start") { event["start"] = json!(recurrence::fmt_local(*start)); }
                let (start, end, _) = cal_editor::occurrence_of(&event, None);
                (rid.clone(), start, end)
            });
            return Ok((event, occ));
        }
        let (master, occ) = self.cal_event(id).ok_or("That event is gone.")?;
        Ok((Self::cal_merged(&master, occ.as_ref().map(|o| o.0.as_str())), occ))
    }

    /// Opens the editor on a copy of an occurrence (a new event; nothing is written before Save).
    fn cal_open_duplicate(&mut self, id: &str, saved: Option<&Out>) -> Result<(), String> {
        let (event, occ) = self.cal_duplicate_source(id, saved)?;
        if calendar::is_task(&event) { return Err("Tasks are not copied here.".into()); }
        if !self.cal.cals.iter().any(|c| cal_editor::writable(c, self.cal.subs.contains(&c["id"].as_str().unwrap_or("").to_string()))) { return Err("There is no calendar to add an event to.".into()); }
        let own: Vec<Value> = self.cal.cals.iter().filter(|c| !self.cal.subs.iter().any(|s| c["id"] == s.as_str())).cloned().collect();
        let mut ed = Editor::duplicate(event, occ, &own, self.cal_me());
        ed.set_week(self.cal.prefs.as_ref().map_or(1, |p| p.first_dow));
        self.cal_overlap_source(&mut ed);
        self.cal_sources(&mut ed);
        if let Some(p) = self.cal.page.as_mut() { p.close_preview(); p.editor = Some(ed); }
        Ok(())
    }

    fn cal_open_new(&mut self, start: NaiveDateTime, end: NaiveDateTime, all_day: bool) -> Result<(), String> {
        if !self.cal.cals.iter().any(|c| cal_editor::writable(c, self.cal.subs.contains(&c["id"].as_str().unwrap_or("").to_string()))) { return Err("There is no calendar to add an event to.".into()); }
        let own: Vec<Value> = self.cal.cals.iter().filter(|c| !self.cal.subs.iter().any(|s| c["id"] == s.as_str())).cloned().collect();
        let mut ed = Editor::new_event(start, end, all_day, &own, self.cal_me(), crate::platform::local_tz(), None);
        ed.set_week(self.cal.prefs.as_ref().map_or(1, |p| p.first_dow));
        self.cal_overlap_source(&mut ed);
        self.cal_sources(&mut ed);
        if let Some(p) = self.cal.page.as_mut() { p.close_preview(); p.editor = Some(ed); }
        Ok(())
    }

    /// The details of the selected occurrence (the Day view's panel).
    fn cal_details(&self, id: &str) -> Option<Details> {
        let page = self.cal.page.as_ref().filter(|p| !p.loading)?;
        let o = page.occs.iter().find(|o| o.id == id)?;
        let master = self.cal.events.iter().find(|e| e["id"] == o.base.as_str())?;
        let cal = self.cal.cals.iter().find(|c| c["id"] == o.calendar.as_str());
        let me = self.cal_me();
        let event = Self::cal_merged(master, o.rid.as_deref());
        let meta = cal_card_meta(&event, &me);
        let mut guests = vec![];
        if let Some(ps) = event["participants"].as_object() {
            for p in ps.values() {
                let email = calendar::participant_email(p);
                let name = p["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or(email.clone());
                let (label, tone) = calendar::guest_status(p);
                let owner = p["roles"]["owner"] == true;
                let you = me.iter().any(|m| m.eq_ignore_ascii_case(&email));
                guests.push((if owner { format!("{name} (organiser)") } else if you { format!("{name} (you)") } else { name }, label.to_string(), tone));
            }
        }
        // an organiser does not answer their own event
        let waiting_me = calendar::participation_in(&event, &me).is_some_and(|(_, st)| st == "needs-action");
        let line = meta.guests_line.clone();
        let repeat = recurrence::rules(&master).first().map(|r| recurrence::Rule::parse(r).summary()).unwrap_or_default();
        let mine = if o.kind == 0 { calendar::rsvp_in(&event, &self.cal.cals, &self.cal.subs, &me) } else { None };
        // the Accept, Maybe and Decline buttons answer; without them (a calendar that does not let
        // the user answer) the organiser is reached by email
        let guests_note = if waiting_me && mine.is_none() { "You have not answered this invitation. This calendar does not let you answer here: reply to the organiser by email.".to_string() } else { String::new() };
        let duration = if o.all_day { None } else {
            recurrence::occurrence_at(master, o.rid.as_deref()).and_then(|o| o.utc_span)
                .and_then(|(start, end)| chrono::Duration::try_milliseconds(end - start))
                .or_else(|| event["duration"].as_str().and_then(recurrence::duration_secs).and_then(chrono::Duration::try_seconds))
        };
        let color = calendar::event_color(&event).map(|c| [c.red(), c.green(), c.blue()]).unwrap_or_else(|| page.color_for(&o.calendar));
        let meeting_link = meta.meeting_link;
        let display_location = calendar::location_of(&event);
        let physical = calendar::physical_location_of(&event);
        Some(Details {
            id: id.to_string(), title: o.title.to_string(), when: page.fmt.when(o), repeat,
            location: display_location, physical_location: Some(physical),
            meeting_link, calendar: cal.map(cal_editor::calendar_label).unwrap_or_default(), color, duration,
            organiser: meta.organiser, other_guests: meta.other_guests, guest_count: Some(meta.guest_count),
            guests, guests_line: line, guests_note, notes: cal_editor::description_text(&event), editable: o.kind == 0 && page.writable(&o.calendar),
            rsvp_note: mine.as_ref().map(|m| m.2.clone()).unwrap_or_default(), rsvp: mine.map(|m| m.1),
        })
    }

    /// What the page asked for.
    /// Subtask titles the task panel kept when it was left (closed, another task picked, Tab
    /// out): made as Enter would.
    fn cal_new_subtasks(&mut self) {
        let queued = self.cal.page.as_mut().map(Page::take_new_subtasks).unwrap_or_default();
        for (id, title) in queued { self.cal_write(Op::NewSubtask(id, title), "Subtask added.".into()); }
    }

    pub(super) fn cal_act(&mut self, cx: &mut Cx<'_, Msg>, act: Act) {
        use super::folder_menu::EditorKind;
        self.cal_new_subtasks();
        if self.cal.page.as_ref().is_none_or(|page| !page.has_ask() && page.editor.as_ref().is_none_or(|editor| !editor.busy)) {
            self.editor_save_done(cx, EditorKind::Calendar, false);
        }
        match act {
            Act::None | Act::Redraw | Act::Unused => {}
            Act::Say(t) => self.status = t.as_warning(),
            Act::Range => self.cal_expand(),
            Act::ExtendAgenda => self.cal_expand_range(true),
            Act::Refresh => {
                self.status = REREAD.as_info();
                // Bulwark refreshCalendar: the subscriptions too, every one of them
                if self.cal.error.is_some() || !self.cal_feeds(Some(String::new())) { self.cal_load(true); }
            }
            Act::ImportPick => self.cal_import_pick(),
            Act::ImportUrl(url) => self.cal_import_url(url),
            Act::ImportRun { target, keep_alerts, picked } => self.cal_import_run(cx, target, keep_alerts, picked),
            Act::CheckImportResults => self.cal_check_import_results(cx, false),
            // one subscription job at a time: a refresh writing back what an edit or an
            // unsubscribe changed meanwhile would undo it (`cal_extra::merge_refreshed` keeps the
            // file right; this keeps the calendar's own state right)
            Act::SubscribeRun { .. } if self.cal.feeds_busy => {
                if let Some(g) = self.cal.page.as_mut().and_then(|p| p.dlg.as_mut()) { g.failed(FEEDS_BUSY.into()); }
            }
            Act::SubEdit(_) | Act::Unsubscribe(_) if self.cal.feeds_busy => self.status = FEEDS_BUSY.as_warning(),
            Act::SubscribeRun { id, url, name, color, interval } => self.cal_subscribe_run(id, url, name, color, interval),
            Act::SubRefresh(_) if self.cal.feeds_busy => self.status = "The web calendars are being read already.".as_warning(),
            Act::SubRefresh(cal) => {
                let sub = self.cal.sub_recs.iter().find(|s| s["calendarId"] == cal.as_str()).and_then(|s| s["id"].as_str()).map(String::from);
                match sub {
                    // the line says so only while it runs (`cal_feeds` says how it went)
                    Some(id) => if self.cal_feeds(Some(id)) { self.status = REREAD.as_info(); },
                    None => self.status = if matches!(self.session, Session::Demo { .. }) { "Demo: the web calendar would be read again.".into() } else { "This calendar has no subscription here.".as_warning() },
                }
            }
            Act::SubEdit(cal) => {
                let name = self.cal.page.as_ref().and_then(|p| p.cals.iter().find(|c| c.id == cal).map(|c| c.name.clone())).unwrap_or_default();
                let rec = self.cal.sub_recs.iter().find(|s| s["calendarId"] == cal.as_str()).cloned().unwrap_or(json!({"name": name, "calendarId": cal}));
                let dlg = crate::ui::cal_dialogs::SubDlg::new(rec["id"].as_str().unwrap_or(&format!("demo:{cal}")), rec["url"].as_str().unwrap_or(""), rec["name"].as_str().unwrap_or(&name),
                    rec["color"].as_str(), rec["refreshInterval"].as_i64().unwrap_or(60));
                if let Some(p) = self.cal.page.as_mut() { p.dlg = Some(crate::ui::cal_dialogs::Dlg::new(crate::ui::cal_dialogs::Dialog::Subscribe(dlg))); }
            }
            Act::Unsubscribe(cal) => self.cal_unsubscribe(cal),
            Act::Shown(id, shown) => {
                let pos = self.cal.cals.iter().position(|c| c["id"] == id.as_str());
                match pos {
                    Some(i) => { self.cal.cals[i]["isVisible"] = json!(shown); self.cal_write(Op::Visible(id, shown), String::new()); }
                    None => { if shown { self.cal.hidden_extra.remove(&id); } else { self.cal.hidden_extra.insert(id); } }
                }
                self.cal_expand();
            }
            Act::New(s, e, all_day) => if let Err(t) = self.cal_open_new(s, e, all_day) { self.status = t.as_warning(); },
            Act::Edit(id) => if let Err(t) = self.cal_open_editor(&id) { self.status = t.as_warning(); },
            Act::EditNote(id) => match self.cal_open_editor(&id) {
                Ok(()) => if let Some(ed) = self.cal.page.as_mut().and_then(|p| p.editor.as_mut()) { ed.add_note(); },
                Err(t) => self.status = t.as_warning(),
            },
            Act::PreviewSplit(uid) => self.cal_preview_split(uid),
            Act::ConfirmSplit(uid, plan) => self.cal_resolve_split(&uid, plan.map_or(SplitDecision::DemoFinish, SplitDecision::Finish)),
            Act::KeepOriginalSplit(uid) => self.cal_resolve_split(&uid, SplitDecision::Keep),
            Act::OpenSplitSeries(uid) => {
                if let Some(split) = self.cal.split_review.iter().find(|split| split.uid == uid).cloned() {
                    let date = self.cal_event(&split.id).and_then(|(event, _)| {
                        let start = event["start"].as_str()?.split_once('T')?.0;
                        Some(start.to_string())
                    });
                    self.open_global_event(&split.id, date.as_deref().unwrap_or(&split.cutoff));
                }
            }
            Act::Select(id) => {
                let d = if id.is_empty() { None } else { self.cal_details(&id) };
                if let Some(p) = self.cal.page.as_mut() { p.details = d; }
            }
            Act::Save(req) => {
                self.update_revoked_editor();
                if let Some(editor) = self.cal.page.as_mut().and_then(|page| page.editor.as_mut()).filter(|ed| ed.grant_revoked()) {
                    editor.busy = false;
                    cx.request_redraw_all();
                    return;
                }
                let SaveReq { out, scope } = *req;
                self.capture_duplicate_save(&out);
                let msg = if out.event.is_some() { "Event saved." } else { "Event created." };
                self.cal_write(Op::Save(Box::new(out), scope), msg.into());
                if self.demo {
                    let saved = self.cal.page.as_ref().is_some_and(|page| page.editor.is_none());
                    self.editor_save_done(cx, EditorKind::Calendar, saved);
                }
            }
            Act::Delete(id, scope) => self.cal_write(Op::Delete { id, scope }, "Event deleted.".into()),
            Act::Move(id, to, all_day, scope) => {
                let said = if self.cal_tells_guests(&id) { "Event moved. Guests are told." } else { "Event moved." };
                self.cal_write(Op::Move { id, to, all_day, scope }, said.into())
            }
            Act::Resize(id, start, end, scope) => {
                let said = if self.cal_tells_guests(&id) { "Event changed. Guests are told." } else { "Event changed." };
                self.cal_write(Op::Resize { id, start, end, scope }, said.into())
            }
            Act::NewTask(..) | Act::NewSubtask(..) | Act::NewTaskButton
                if !self.cal.page.as_ref().is_some_and(|p| p.tasks_enabled) => {}
            act @ (Act::TickTask(..) | Act::UntickTask(..) | Act::CompleteTask { .. } | Act::TaskDone(..) | Act::TaskPatch(..) | Act::TaskPatchAndTab(..)) =>
                self.cal_task_act(act, cx.now()),
            Act::Seq(acts) => { for a in acts { self.cal_act(cx, a); } }
            Act::CloseEditor => self.ask_close_editor(cx, super::folder_menu::EditorKind::Calendar),
            Act::NewTask(text) => {
                let today = self.cal.page.as_ref().map_or_else(|| Local::now().date_naive(), |p| p.today);
                match cal_extra::quick_task(&text, today) { Some((t, d)) => self.cal_write(Op::NewTask(t, d), "Task added.".into()), None => {} }
            }
            // the panel of a task in a read-only list offers no Add subtask
            Act::NewSubtask(id, title) => self.cal_write(Op::NewSubtask(id, title), "Subtask added.".into()),
            Act::NewTaskButton => {
                self.focus.focus(Fid::Calendar);
                if let Some(pending) = self.cal.page.as_mut().map(Page::begin_task) { self.cal_act(cx, pending); }
                self.cal_expand();
            }
            Act::Rsvp(id, status, note, scope) => self.cal_apply_rsvp(id, status, note, scope),
            Act::Duplicate(id) => {
                let dirty = self.cal.page.as_ref().and_then(|p| p.editor.as_ref()).is_some_and(Editor::has_unsaved_changes);
                if !dirty || self.guard_editor_change(cx, super::dock::AccountChange::DuplicateEvent(id.clone(), None)) {
                    self.cal_duplicate(&id, None);
                }
            }
            Act::OpenAttachment(url) | Act::OpenMeeting(url) => crate::platform::open_url(&url),
            Act::OpenMap(room) => {
                if crate::platform::open_map(&room) {
                    self.status = Status::info(format!("Searching for \u{201c}{room}\u{201d} in Maps"));
                }
            }
            Act::CopyText { text, said } => {
                self.status = if crate::platform::copy_text(&text) { Status::success(said) } else { Status::error("Could not copy to the clipboard.") };
            }
            Act::ExportIcs(id) => self.cal_export_ics(&id),
            Act::SetCalendar(id, cal) => {
                let id = calendar::base_id(&id);
                if let Some(event) = self.cal.events.iter().find(|event| event["id"] == id) {
                    let patch = cal_editor::calendar_move_patch(&calendar::first_calendar(event), &cal);
                    if !patch.is_empty() {
                        self.cal_write(Op::EventPatch(id.to_string(), patch), "Event moved to another calendar.".into());
                    }
                }
            }
            Act::SetColor(id, color, scope) => self.cal_write(Op::EventColor(id, color, scope), "Colour saved.".into()),
        }
        self.cal_remember_view();
        cx.request_redraw_all();
    }

    pub(super) fn cal_duplicate(&mut self, id: &str, saved: Option<&Out>) {
        if let Err(t) = self.cal_open_duplicate(id, saved) { self.status = t.as_warning(); }
    }

    fn cal_preview_split(&mut self, uid: String) {
        let Some(notice) = self.cal.split_review.iter().find(|split| split.uid == uid
            && split.can_finish && !self.cal.split_review_busy).cloned() else { return };
        if let Some(client) = self.cal_live() {
            self.cal.split_review_busy = true;
            std::thread::spawn(move || {
                let result = cal_editor::review_finish_split(&client, &notice);
                let refresh = result.is_err().then(|| cal_editor::pending_splits(&client));
                post::hop(move |shell, cx| {
                    if !shell.is_live(&client) { return; }
                    shell.cal.split_review_busy = false;
                    match result {
                        Ok(plan) if shell.cal_on() && !shell.cal_modal() => {
                            if let Some(page) = shell.cal.page.as_mut() { page.confirm_split(uid, plan.summary.clone(), Some(plan)); }
                        }
                        Ok(_) => {}
                        Err(error) => {
                            if let Some(refresh) = refresh { shell.cal_split_recovery(refresh); }
                            shell.status = error.as_error();
                        }
                    }
                    cx.request_redraw_all();
                });
            });
        } else if let Session::Demo { .. } = self.session {
            if let Some(page) = self.cal.page.as_mut() {
                page.confirm_split(uid, format!("End “{}” before {} 09:00.\nKeep the new series.", notice.title, notice.cutoff), None);
            }
        }
    }

    fn cal_resolve_split(&mut self, uid: &str, decision: SplitDecision) {
        let Some(notice) = self.cal.split_review.iter().find(|split| split.uid == uid
            && !self.cal.split_review_busy).cloned() else { return };
        if let Some(client) = self.cal_live() {
            if matches!(decision, SplitDecision::DemoFinish) { return; }
            self.cal.split_review_busy = true;
            std::thread::spawn(move || {
                let result = match decision {
                    SplitDecision::Finish(plan) => cal_editor::confirm_finish_split(&client, plan).map(|_| "Split finished.".into()),
                    SplitDecision::Keep => cal_editor::keep_original_split(&client, &notice),
                    SplitDecision::DemoFinish => unreachable!(),
                };
                let recovery = cal_editor::pending_splits(&client);
                post::hop(move |shell, cx| {
                    if !shell.is_live(&client) { return; }
                    shell.cal.split_review_busy = false;
                    shell.status = match result { Ok(message) => Status::success(message), Err(message) => Status::error(message) };
                    shell.cal_split_recovery(recovery);
                    shell.cal_load(true);
                    cx.request_redraw_all();
                });
            });
        } else if let Session::Demo { .. } = self.session {
            self.cal.split_review.retain(|split| split.uid != uid);
            if let Some(page) = self.cal.page.as_mut() { page.split_review.clone_from(&self.cal.split_review); }
            self.status = match decision {
                SplitDecision::Keep if !notice.can_finish => Status::warning("The new series was changed elsewhere. Both series were left as they are."),
                SplitDecision::Keep => Status::success("Original series kept."),
                _ => Status::success("Split finished."),
            };
        }
    }

    /// A view picked on the page is what the calendar opens in next time (Bulwark persists the
    /// one viewMode the Settings row shows). Tasks is not one of the row's choices: it is kept
    /// out of it.
    fn cal_remember_view(&mut self) {
        if let Some(v) = self.cal.page.as_mut().and_then(|p| p.view_to_remember()) { settings::set_pref(calendar::VIEW_MODE_KEY, json!(v)); }
    }

    fn cal_queue_task_tick(&mut self, id: String, target: TaskTickTarget, now: Instant) {
        let Some(page) = self.cal.page.as_mut() else { return };
        let occurrence = target.occurrence_id(&id);
        if page.task_ticks.contains(&occurrence) || !page.task_writable(&id) { return; }
        self.cal.task_ticks_waiting.insert(occurrence.clone(), target);
        page.task_ticks.insert(occurrence);
        self.timers.arm(Timer::TaskTicks, now);
        self.cal_offer_waiting_task_undo();
    }

    fn cal_offer_waiting_task_undo(&mut self) {
        let count = self.cal.task_ticks_waiting.len();
        let message = if count == 1 { "Task marked complete".into() } else { format!("{count} tasks marked complete") };
        self.status = Status::success(message).with_action(self.undo_action(UndoOp::TaskPending));
    }

    pub(super) fn cal_task_undo_op(&self) -> Option<UndoOp> {
        if !self.cal.task_ticks_waiting.is_empty() { return Some(UndoOp::TaskPending); }
        if let Some((batch, _)) = &self.cal.task_completion_writing {
            if !self.cal.task_undo_after_write.contains(batch) { return Some(UndoOp::TaskSaving(*batch)); }
        }
        match self.status.action() {
            Some(StatusAction::Undo { login, op: op @ (UndoOp::TaskBatch(_) | UndoOp::TaskReopen { .. }) })
                if *login == self.retry_login() => Some(op.clone()),
            _ => None,
        }
    }

    pub(super) fn cal_undo_waiting_task_ticks(&mut self) {
        let waiting = std::mem::take(&mut self.cal.task_ticks_waiting);
        if let Some(page) = self.cal.page.as_mut() {
            page.task_ticks.retain(|id| !waiting.contains_key(id));
        }
        self.timers.cancel(Timer::TaskTicks);
        self.status = Status::success("Task completion undone");
    }

    pub(super) fn cal_undo_saving_task_ticks(&mut self, batch: u64) {
        let Some((_, ids)) = self.cal.task_completion_writing.as_ref().filter(|(id, _)| *id == batch) else { return };
        if !self.cal.task_undo_after_write.insert(batch) { return; }
        if let Some(page) = self.cal.page.as_mut() {
            for id in ids { page.task_ticks.remove(id); }
        }
        self.status = Status::info("Undoing task completion…");
    }

    fn cal_task_act(&mut self, act: Act, now: Instant) {
        if !self.cal.page.as_ref().is_some_and(|page| page.tasks_enabled) { return; }
        match act {
            Act::TickTask(id, target) => self.cal_queue_task_tick(id, target, now),
            Act::UntickTask(id) => self.cal_cancel_waiting_task_tick(&id),
            Act::CompleteTask { id, target, mut patch, .. } => {
                let occurrence = target.occurrence_id(&id);
                let Some(page) = self.cal.page.as_ref().filter(|page| page.task_writable(&id)) else { return };
                patch.remove("progress");
                if page.task_ticks_saving.contains(&occurrence) {
                    if !patch.is_empty() { self.cal_write(Op::TaskPatch(id, patch), String::new()); }
                    return;
                }
                self.cal_cancel_waiting_task_tick(&occurrence);
                let change = TaskChange::Complete { id, expected: target, edits: patch };
                self.cal_submit_task_completions(vec![change]);
            }
            Act::TaskDone(id, done) => self.cal_write(Op::TaskDone(id, done), String::new()),
            Act::TaskPatch(id, patch) | Act::TaskPatchAndTab(id, patch) => self.cal_write(Op::TaskPatch(id, patch), String::new()),
            _ => {}
        }
    }

    fn cal_cancel_waiting_task_tick(&mut self, id: &str) {
        if self.cal.task_ticks_waiting.remove(id).is_none() { return; }
        if let Some(page) = self.cal.page.as_mut() { page.task_ticks.remove(id); }
        if self.cal.task_ticks_waiting.is_empty() { self.timers.cancel(Timer::TaskTicks); }
        if matches!(self.status.action(), Some(StatusAction::Undo { op: UndoOp::TaskPending, .. })) {
            if self.cal.task_ticks_waiting.is_empty() { self.status = Status::success("Task completion undone"); }
            else { self.cal_offer_waiting_task_undo(); }
        }
    }

    fn cal_cancel_task_ticks_for(&mut self, id: &str) {
        let occurrences: Vec<_> = self.cal.task_ticks_waiting.keys()
            .filter(|key| calendar::base_id(key) == id).cloned().collect();
        for occurrence in occurrences { self.cal_cancel_waiting_task_tick(&occurrence); }
    }

    pub(super) fn cal_flush_task_ticks(&mut self) {
        if self.cal.task_batch_writes == 0 { self.cal_flush_task_ticks_now(); }
    }

    /// Leaving the session bypasses the delay. The write queue orders the final batch behind
    /// any writes already submitted for this login.
    pub(super) fn cal_flush_task_ticks_now(&mut self) {
        self.timers.cancel(Timer::TaskTicks);
        if self.cal.task_ticks_waiting.is_empty() { return; }
        let waiting = std::mem::take(&mut self.cal.task_ticks_waiting);
        let changes = waiting.into_iter().map(|(id, expected)| TaskChange::complete(calendar::base_id(&id).into(), expected)).collect();
        self.cal_submit_task_completions(changes);
    }

    fn cal_submit_task_completions(&mut self, changes: Vec<TaskChange>) {
        let completing: Vec<_> = changes.iter().map(TaskChange::occurrence_id).collect();
        if let Some(page) = self.cal.page.as_mut() {
            page.task_ticks.extend(completing.iter().cloned());
            page.task_ticks_saving.extend(completing.iter().cloned());
        }
        self.cal_write_task_batch(changes, completing);
    }

    pub(super) fn cal_before_sign_out(&mut self) -> Vec<TaskBatchReceipt> {
        self.cal_flush_task_ticks_now();
        let Some(client) = self.cal_live() else { return vec![] };
        self.cal_task_receipts_for(client.login_key())
    }

    pub(super) fn cal_task_receipts_for(&self, login: &str) -> Vec<TaskBatchReceipt> {
        self.cal_task_receipts.get(login).into_iter().flat_map(|batches| batches.values()).cloned().collect()
    }

    pub(super) fn wait_for_task_batches(receipts: Vec<TaskBatchReceipt>, timeout: Duration) -> writeq::Res {
        let deadline = Instant::now() + timeout;
        let mut result = Ok(());
        for receipt in receipts {
            let wrote = receipt.wait_until(deadline);
            result = result.and(wrote);
        }
        result
    }

    pub(super) fn cal_has_task_undo(&self, login: &str) -> bool {
        matches!(self.status.action(), Some(StatusAction::Undo { login: owner, op: UndoOp::TaskBatch(_) }) if owner == login)
    }

    pub(super) fn cal_account_task_failure(&mut self, login: &str, message: String) {
        self.signing_out = false;
        if self.cal_has_task_undo(login) {
            self.status.append(" ");
            self.status.append(&message);
        } else {
            self.status = message.as_error();
        }
    }

    pub(super) fn cal_undo_task_batch(&mut self, tasks: Vec<TaskRestore>) {
        self.cal_write_task_batch(tasks.into_iter().map(TaskChange::Restore).collect(), vec![]);
    }

    fn cal_write_task_batch(&mut self, changes: Vec<TaskChange>, completing: Vec<String>) {
        self.cal.task_batch_writes += 1;
        let batch = NEXT_TASK_BATCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !completing.is_empty() {
            self.cal.task_completion_writing = Some((batch, completing.clone()));
            if self.cal.task_ticks_waiting.is_empty() {
                self.status = Status::info("Saving task completion…").with_action(self.undo_action(UndoOp::TaskSaving(batch)));
            }
        }
        self.cal_bind_notes();
        let notes_login = self.cal_notes_login();
        let mut batch_notes = Vec::new();
        for change in &changes {
            if let TaskChange::Complete { id, edits, .. } = change {
                if let Some(text) = edits.get("description").and_then(Value::as_str) {
                    let server_note = self.cal.events.iter().find(|event| event["id"] == *id)
                        .map(cal_editor::description_text).unwrap_or_default();
                    if let Some(page) = self.cal.page.as_mut() {
                        let ticket = page.note_submitted(id, text, &server_note);
                        batch_notes.push(BatchNote { occurrence: change.occurrence_id(), id: id.clone(), text: text.to_string(), ticket });
                    }
                }
            }
        }
        let mut batch_tokens = Vec::new();
        for change in &changes {
            if let TaskChange::Complete { id, edits, .. } = change {
                if !edits.is_empty() {
                    if let Some(token) = self.cal_begin_task_write(id, edits) {
                        batch_tokens.push((change.occurrence_id(), token));
                    }
                }
            }
        }
        if !batch_tokens.is_empty() {
            self.cal.task_batch_tokens.insert(batch, batch_tokens);
        }
        let events = self.cal.events.clone();
        self.cal.task_batch_events.get_or_insert_with(|| events.clone());
        if self.cal.task_batch_tokens.contains_key(&batch) && self.cal.expansion.is_some() {
            self.cal_expand();
        }
        let (cals, subs) = (self.cal.cals.clone(), self.cal.subs.clone());
        if let Some(client) = self.cal_live() {
            let receipt = TaskBatchReceipt::default();
            self.cal_task_receipts.entry(client.login_key().into()).or_default().insert(batch, receipt.clone());
            let key = writeq::key(&client);
            let worker_client = client.clone();
            let output = Arc::new(std::sync::Mutex::new(TaskBatchResult::default()));
            #[cfg(test)]
            let test_results = self.cal.task_results.clone();
            let written = output.clone();
            let run = move || {
                let result = Self::cal_run_task_batch(Some(&worker_client), &events, &cals, &subs, changes);
                let error = result.error.clone();
                *written.lock().unwrap() = result;
                error.map_or(Ok(()), Err)
            };
            let done = move |res: writeq::Res| {
                let outcome = res.clone();
                let mut result = std::mem::take(&mut *output.lock().unwrap());
                result.error = result.error.or_else(|| res.err());
                let completion = TaskBatchCompletion { client, batch, result, completing, notes_login, notes: batch_notes };
                #[cfg(test)]
                let completion = match test_results {
                    Some(sink) => {
                        let _ = sink.send(completion);
                        receipt.complete(outcome);
                        return;
                    }
                    None => completion,
                };
                post::hop(move |sh, cx| {
                    if sh.cal_task_batch_landed(completion) { sh.fetch_reminders(cx, true); }
                    cx.request_redraw_all();
                });
                receipt.complete(outcome);
            };
            writeq::global().push(&key, writeq::Write::new(run, done));
        } else {
            let result = Self::cal_run_task_batch(None, &events, &cals, &subs, changes);
            self.cal_finish_batch_notes(notes_login, batch_notes, &result);
            self.cal_finish_task_batch(batch, result, &completing);
        }
    }

    fn cal_finish_batch_notes(&mut self, notes_login: Option<String>, notes: Vec<BatchNote>, result: &TaskBatchResult) {
        let Some(note_login) = notes_login else { return };
        for note in notes {
            let res = if result.written.contains(&note.occurrence) {
                Ok(())
            } else {
                Err(result.error.clone().unwrap_or_else(|| "That task changed before the update could be saved.".into()))
            };
            self.cal_note_finished(&note_login, (note.id, note.text, note.ticket), &res);
        }
    }

    fn cal_task_batch_landed(&mut self, completion: TaskBatchCompletion) -> bool {
        let TaskBatchCompletion { client, batch, result, completing, notes_login, notes } = completion;
        let login = client.login_key();
        let tracked = self.cal_task_receipts.get_mut(login).is_some_and(|batches| batches.remove(&batch).is_some());
        if self.cal_task_receipts.get(login).is_some_and(HashMap::is_empty) { self.cal_task_receipts.remove(login); }
        self.cal_finish_batch_notes(notes_login, notes, &result);
        if !self.is_live(&client) || !tracked {
            self.cal.task_batch_tokens.remove(&batch);
            if let Some(error) = result.error {
                self.status = format!("Could not save task changes for {}: {error}", client.username).as_warning();
            }
            return false;
        }
        self.cal_finish_task_batch(batch, result, &completing);
        true
    }

    fn cal_run_task_batch(client: Option<&jmap::Client>, events: &[Value], cals: &[Value], subs: &[String],
        changes: Vec<TaskChange>) -> TaskBatchResult {
        let mut result = TaskBatchResult::default();
        for change in changes {
            let id = change.id().to_string();
            let occurrence = change.occurrence_id();
            let baseline = events.iter().find(|e| e["id"] == id);
            let write = || {
                let (task, state) = match client {
                    Some(client) => {
                        let (current, state) = cal_editor::read_event_with_state(client, &id)?;
                        let mut task = current.ok_or("That task is gone.")?;
                        let (account, _) = calendar::server_ref(client, &id);
                        calendar::namespace_event(&mut task, &client.account_for(calendar::CAL), &account);
                        (task, Some(state))
                    }
                    None => (result.snapshots.get(&id).map(|(_, current)| current).or(baseline).ok_or("That task is gone.")?.clone(), None),
                };
                if !calendar::is_task(&task) { return Err("That task is gone.".into()); }
                let list = calendar::first_calendar(&task);
                if !cals.iter().any(|cal| cal["id"] == list && cal_editor::writable(cal, subs.contains(&list))) {
                    return Err("This calendar is read-only.".to_string());
                }
                let Some((patch, restore)) = change.patch(&task) else {
                    if state.is_some() {
                        if let Some(previous) = baseline {
                            result.snapshots.insert(id.clone(), (previous.clone(), task));
                        }
                    }
                    return Err("That task changed before the update could be saved.".into());
                };
                if let Some((client, state)) = client.zip(state.as_deref()) {
                    cal_editor::update_task_progress(client, &id, patch.clone(), state)?;
                }
                let mut current = task;
                apply_patch(&mut current, &patch);
                Ok((current, restore))
            };
            match write() {
                Ok((current, restore)) => {
                    result.written.push(occurrence);
                    if let Some(previous) = baseline { result.snapshots.insert(id, (previous.clone(), current)); }
                    result.restore.extend(restore);
                }
                Err(error) => {
                    let unreachable = writeq::unreachable(&error);
                    if unreachable || result.error.is_none() { result.error = Some(error); }
                    if unreachable { break; }
                }
            }
        }
        result
    }

    fn cal_finish_task_batch(&mut self, batch: u64, result: TaskBatchResult, completing: &[String]) {
        self.cal.task_batch_writes = self.cal.task_batch_writes.saturating_sub(1);
        if self.cal.task_completion_writing.as_ref().is_some_and(|(id, _)| *id == batch) {
            self.cal.task_completion_writing = None;
        }
        let undo_requested = self.cal.task_undo_after_write.remove(&batch);
        let count = result.written.len();
        if !completing.is_empty() {
            self.cal.task_ticks_committed.extend(result.written.iter().cloned());
            if let Some(page) = self.cal.page.as_mut() {
                for id in completing {
                    if !self.cal.task_ticks_committed.contains(id) {
                        page.task_ticks.remove(id);
                        page.task_ticks_saving.remove(id);
                    }
                }
            }
        }
        let mut reload = false;
        if count != 0 || !result.snapshots.is_empty() {
            self.cal.task_write_revision += 1;
            let events = Arc::make_mut(&mut self.cal.events);
            // Use the full record we just read and changed. If a push has already replaced
            // the worker's baseline, keep it and reconcile with a newer server snapshot.
            for (id, (previous, current)) in result.snapshots {
                if let Some(task) = events.iter_mut().find(|task| task["id"] == id && **task == previous) {
                    *task = current;
                } else { reload = true; }
            }
        }
        if let Some(tokens) = self.cal.task_batch_tokens.remove(&batch) {
            for (occurrence, token) in tokens {
                let ok = result.written.contains(&occurrence);
                self.cal_finish_task_write(token, ok);
            }
        }
        if undo_requested && !result.restore.is_empty() {
            self.cal_undo_task_batch(result.restore);
            if reload && matches!(self.session, Session::Live { .. }) { self.cal_load(true); }
            return;
        }
        let undo = (!result.restore.is_empty()).then(|| self.undo_action(UndoOp::TaskBatch(result.restore)));
        let message = match (!completing.is_empty(), count) {
            (true, 1) => "Task completed".to_string(),
            (true, _) => format!("{count} tasks completed"),
            (false, 1) => "Task reopened.".to_string(),
            (false, _) => format!("{count} tasks reopened."),
        };
        if let Some(error) = result.error {
            let status = if count == 0 { Status::error(format!("Could not save the task changes: {error}")) }
                else { Status::warning(format!("Saved {count} task changes. Other task changes failed: {error}")) };
            self.status = match undo { Some(action) => status.with_action(action).tied("task-batch", batch), None => status };
            reload = true;
        } else if count != 0 {
            let status = Status::success(message);
            self.status = match undo { Some(action) => status.with_action(action).tied("task-batch", batch), None => status };
        }
        if !self.cal.task_ticks_waiting.is_empty() && !self.status.is_problem() {
            self.cal_offer_waiting_task_undo();
        }
        if reload && matches!(self.session, Session::Live { .. }) { self.cal_load(true); }
        if self.cal.task_batch_writes == 0 {
            self.cal.task_batch_events = None;
            self.cal_sync();
        }
        if !self.timers.is_armed(Timer::TaskTicks) { self.cal_flush_task_ticks(); }
    }

    /// Runs a change: on the server through the write queue, or on the demo's events. The page
    /// shows "Saving..." until it is done; `ok` is the status line after it.
    fn task_tick_undo(&self, id: &str) -> Option<UndoOp> {
        let m = self.cal.events.iter().find(|e| e["id"] == calendar::base_id(id))?;
        cal_extra::tick_target(m).map(|rid| UndoOp::TaskReopen { id: id.to_string(), rid })
    }

    fn cal_write(&mut self, op: Op, ok: String) {
        // a drag that moved an event offers Undo, but not for a series moved whole or from here on: its
        // occurrences take new ids once the start moves, so a move back could not find them
        let undo = match &op {
            Op::Move { id, scope, .. } if move_undoable(id, *scope) => self.cal.page.as_ref().and_then(|p| p.occurrence_start(id))
                .map(|(to, all_day)| UndoOp::CalendarMove { id: id.clone(), to, all_day, scope: *scope }),
            // ticking off a repeating task completes one occurrence: Undo opens it again
            // an occurrence ticked on the grid: Undo opens that one again
            Op::TaskDone(id, true) => match calendar::rid_of(id) {
                Some(rid) => Some(UndoOp::TaskReopen { id: calendar::base_id(id).to_string(), rid: rid.to_string() }),
                None => self.task_tick_undo(id),
            },
            Op::TaskPatch(id, p) if p.get("progress") == Some(&json!("completed")) => self.task_tick_undo(id),
            _ => None,
        };
        let ok = if undo.is_some() && ok.is_empty() { "Occurrence done.".to_string() } else { ok };
        self.cal_write_with(op, ok, undo);
    }

    /// A repeating task as the server holds it now (another device may have ticked off an
    /// occurrence since the list was read; Bulwark task-store reads it first). Others: None.
    fn fresh_series(c: &crate::jmap::Client, local: Option<Value>, id: &str) -> Option<Value> {
        let m = local?;
        if recurrence::rules(&m).is_empty() { return None; }
        Some(cal_editor::read_event(c, id).unwrap_or(m))
    }

    /// The Undo of a ticked occurrence: it is open again (this write offers no Undo itself).
    pub(super) fn cal_undo_task(&mut self, id: String, rid: String) {
        self.cal_write_with(Op::TaskReopen(id, rid), "Task reopened.".into(), None);
    }

    /// Undo of a drag: the occurrence goes back to its old start (this write offers no Undo itself).
    pub(super) fn cal_undo_move(&mut self, id: String, to: NaiveDateTime, all_day: bool, scope: i32) {
        self.cal_write_with(Op::Move { id, to, all_day, scope }, "Move undone.".into(), None);
    }

    /// Applies a scoped RSVP (0 = this occurrence, 2 = whole series / plain event) and prepares Undo.
    fn cal_apply_rsvp(&mut self, id: String, status: String, note: Option<String>, scope: i32) {
        let me = self.cal_me();
        let base = calendar::base_id(&id).to_string();
        let rid = calendar::rid_of(&id).map(String::from);
        let occ_scope = scope == 0 && rid.is_some();
        let resolved = self.cal.events.iter().find(|e| e["id"] == base.as_str()).and_then(|master| {
            // Scope 0 resolves against the merged occurrence; scope 2 ("All events") resolves against MASTER.
            let target = if occ_scope { Self::cal_merged(master, rid.as_deref()) } else { master.clone() };
            let (pid, prev_status, prev_note) = calendar::rsvp_in(&target, &self.cal.cals, &self.cal.subs, &me)?;
            let eff_scope = if occ_scope { 0 } else { 2 };
            let patch = calendar::rsvp_patch_for(master, rid.as_deref(), eff_scope, &pid, &status, note.as_deref());
            Some((pid, prev_status, prev_note, eff_scope, patch))
        });
        match resolved {
            Some((pid, prev_status, prev_note, eff_scope, patch)) => {
                let note_changed = note.as_deref().is_some_and(|n| n.trim() != prev_note.trim());
                if prev_status == status && !note_changed {
                    self.status = "That is your answer already.".as_warning();
                    return;
                }
                if let Some(ev) = Arc::make_mut(&mut self.cal.events).iter_mut().find(|e| e["id"] == base.as_str()) {
                    apply_patch(ev, &patch);
                }
                self.cal_expand();
                let said = match status.as_str() { "accepted" => "You accepted.", "tentative" => "You answered maybe.", _ => "You declined." };
                let expected_note = note.as_deref().map(str::trim).unwrap_or(prev_note.trim()).to_string();
                let undo = Some(UndoOp::CalendarRsvp {
                    id: base.clone(),
                    rid: if eff_scope == 0 { rid } else { None },
                    scope: eff_scope,
                    pid,
                    status: prev_status,
                    note: note_changed.then_some(prev_note),
                    expected_status: status,
                    expected_note,
                });
                self.cal_write_with(Op::Rsvp { id: base, patch }, format!("{said} The organiser is told."), undo);
            }
            None => self.status = if occ_scope {
                "You cannot answer this invitation here (you are not a guest, or the calendar does not let you answer).".into()
            } else {
                "You cannot answer this series here (you are not a guest of the series, or the calendar does not let you answer).".into()
            },
        }
    }

    /// Undo of an invitation reply: send a new RSVP restoring the previous answer for the same
    /// scope (re-reading the event, checking the current answer still matches what this device
    /// submitted, and guarding with `ifInState` on live JMAP; never deleting overrides).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cal_undo_rsvp(
        &mut self,
        id: String,
        rid: Option<String>,
        scope: i32,
        pid: String,
        status: String,
        note: Option<String>,
        expected_status: String,
        expected_note: String,
    ) {
        let base = calendar::base_id(&id).to_string();
        let Some(master) = self.cal.events.iter().find(|e| e["id"] == base.as_str()) else {
            self.status = "This event is no longer loaded; reply could not be undone.".as_warning();
            return;
        };
        let patch = match calendar::plan_rsvp_undo(master, rid.as_deref(), scope, &pid, &status, note.as_deref(), &expected_status, &expected_note) {
            Ok(p) => p,
            Err(why) => {
                self.status = why.as_warning();
                return;
            }
        };
        if let Some(ev) = Arc::make_mut(&mut self.cal.events).iter_mut().find(|e| e["id"] == base.as_str()) {
            apply_patch(ev, &patch);
        }
        self.cal_expand();
        self.cal_write_with(Op::RsvpUndo { id: base, rid, scope, pid, status, note, expected_status, expected_note }, "Reply undone.".into(), None);
    }

    fn cal_write_with(&mut self, op: Op, ok: String, undo: Option<UndoOp>) {
        let undo = undo.map(|u| self.undo_action(u));
        let deletion = match &op {
            Op::Delete { id, scope } => self.cal.events.iter().find(|e| e["id"] == calendar::base_id(id))
                .and_then(|master| cal_editor::plan_deletion(master, calendar::rid_of(id), *scope).ok()),
            _ => None,
        };
        match &op {
            Op::TaskDone(id, _) => self.cal_cancel_waiting_task_tick(id),
            Op::TaskPatch(id, patch) if patch.contains_key("progress") => self.cal_cancel_task_ticks_for(id),
            Op::Delete { id, .. } if calendar::rid_of(id).is_none() => self.cal_cancel_task_ticks_for(id),
            _ => {}
        }
        self.cal_bind_notes();
        let note = match (&op, self.cal.page.as_mut()) {
            (Op::TaskPatch(id, patch), Some(page)) => patch.get("description").and_then(Value::as_str).map(|text| {
                let server_note = self.cal.events.iter().find(|event| event["id"] == *id)
                    .map(cal_editor::description_text).unwrap_or_default();
                (id.clone(), text.to_string(), page.note_submitted(id, text, &server_note))
            }),
            _ => None,
        };
        let pending_patch = match &op {
            Op::TaskPatch(id, patch) => self.cal_begin_task_write(id, patch),
            _ => None,
        };
        if pending_patch.is_some() && self.cal.expansion.is_some() {
            self.cal_expand();
        }
        // Only a save or a matching editor deletion can close the editor after its write.
        let save = matches!(op, Op::Save(..));
        let task_op = matches!(op, Op::TaskPatch(..) | Op::TaskDone(..) | Op::TaskReopen(..) | Op::NewTask(..) | Op::NewSubtask(..));
        let delete_id = match &op { Op::Delete { id, .. } => Some(id.clone()), _ => None };
        let rsvp_undo_sync = match &op {
            Op::RsvpUndo { id, rid, note: Some(restored), expected_note, .. } =>
                Some((id.clone(), rid.clone(), expected_note.clone(), restored.clone())),
            _ => None,
        };
        if let Op::Save(..) | Op::Delete { .. } | Op::Move { .. } | Op::Resize { .. } | Op::NewTask(..) | Op::NewSubtask(..) | Op::Rsvp { .. } | Op::RsvpUndo { .. } | Op::EventPatch(..) | Op::EventColor(..) = op {
            if let Some(p) = self.cal.page.as_mut() { p.busy = Some("Saving\u{2026}".into()); }
        }
        let me = self.cal_me();
        let live = if let Session::Live { client, .. } = &self.session { Some(client.clone()) } else { None };
        match live {
            Some(client) => {
                let (events, cals) = (self.cal.events.clone(), self.cal.cals.clone());
                let c = client.clone();
                let key = writeq::key(&c);
                let c2 = c.clone();
                let (subs, today) = (self.cal.subs.clone(), self.cal.page.as_ref().map_or_else(|| Local::now().date_naive(), |p| p.today));
                let dropped = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let written = dropped.clone();
                let run = move || Self::cal_run_live(&c2, op, &events, &cals, &subs, today, &me)
                    .map(|n| written.store(n, std::sync::atomic::Ordering::Relaxed));
                let done = move |res: writeq::Res| {
                    post::hop(move |sh, cx| {
                        if let Some(note) = note { sh.cal_note_finished(&c.state_key(), note, &res); }
                        if sh.is_live(&c) {
                            if let Some(token) = pending_patch { sh.cal_finish_task_write(token, res.is_ok()); }
                            else if task_op && res.is_ok() { sh.cal.task_write_revision += 1; }
                            let message = save_confirmation(ok, dropped.load(std::sync::atomic::Ordering::Relaxed));
                            let saved = res.is_ok();
                            sh.cal_written(res, message, save, undo, delete_id.as_deref(), deletion.as_ref());
                            if saved {
                                if let (Some(p), Some((base, rid, expected, restored))) = (sh.cal.page.as_mut(), rsvp_undo_sync) {
                                    p.sync_rsvp_note_after_undo(&base, rid.as_deref(), &expected, &restored);
                                }
                            }
                            if save { sh.editor_save_done(cx, super::folder_menu::EditorKind::Calendar, saved); }
                        }
                        cx.request_redraw_all();
                    });
                };
                writeq::global().push(&key, writeq::Write::new(run, done));
            }
            _ => {
                let res = self.cal_run_demo(op, &me);
                let saved = res.is_ok();
                let message = save_confirmation(ok, res.as_ref().copied().unwrap_or_default());
                let res = res.map(|_| ());
                if let (Some(note), Some(login)) = (note, self.cal_notes_login()) { self.cal_note_finished(&login, note, &res); }
                if let Some(token) = pending_patch { self.cal_finish_task_write(token, res.is_ok()); }
                else if task_op && res.is_ok() { self.cal.task_write_revision += 1; }
                self.cal_written(res, message, save, undo, delete_id.as_deref(), deletion.as_ref());
                if saved {
                    if let (Some(p), Some((base, rid, expected, restored))) = (self.cal.page.as_mut(), rsvp_undo_sync) {
                        p.sync_rsvp_note_after_undo(&base, rid.as_deref(), &expected, &restored);
                    }
                }
            }
        }
    }

    /// The status line's tie for task `id`'s notes in `login`: one write, many tries.
    fn note_status_key(login: &str, id: &str) -> String { format!("note:{login}:{id}") }

    fn cal_note_finished(&mut self, login: &str, (id, text, ticket): (String, String, u64), res: &Result<(), String>) {
        let Some(notes) = self.cal.notes_by_login.get(login) else { return };
        let stale = notes.borrow().is_stale(&id, ticket);
        let failed_baseline = notes.borrow_mut().finish(&id, ticket, res.is_ok().then_some(text.as_str()));
        let key = Self::note_status_key(login, &id);
        // a save that went through answers the failure of this note's earlier try, and nothing else
        if res.is_ok() { self.status.clear_answered(&key, ticket); }
        if self.cal_notes_login().as_deref() != Some(login) { return; }
        if let Err(error) = res {
            if let Some(acknowledged) = failed_baseline {
                if let Some(page) = self.cal.page.as_mut() { page.show_note_failure(&id, &acknowledged, &text); }
                if !self.status.answers_newer(&key, ticket) {
                    self.status = Status::error(format!("Could not save task notes: {error}")).tied(key, ticket);
                }
            }
        } else if !stale {
            if let Some(event) = Arc::make_mut(&mut self.cal.events).iter_mut().find(|event| event["id"] == id) {
                let superseded = self.cal.page.as_ref().is_some_and(|p| p.notes_superseded_by_push(&id, &cal_editor::description_text(event)));
                if !superseded {
                    event["description"] = json!(text);
                    if event["descriptionContentType"].is_string() { event["descriptionContentType"] = json!("text/plain"); }
                }
            }
        }
    }

    fn cal_apply_optimistic_patch(&mut self, id: &str, patch: &TaskPatch) {
        let apply = |events: &mut Vec<Value>| {
            if let Some(ev) = events.iter_mut().find(|e| e["id"] == id) {
                for key in ["title", "description", "descriptionContentType", "priority"] {
                    if let Some(val) = patch.get(key) { ev[key] = val.clone(); }
                }
            }
        };
        apply(Arc::make_mut(&mut self.cal.events));
        if let Some(batch_events) = self.cal.task_batch_events.as_mut() {
            apply(Arc::make_mut(batch_events));
        }
    }

    fn cal_revert_cached_task(&mut self, revert: &cp::TaskWriteRevert) {
        if revert.is_empty() { return; }
        let apply = |events: &mut Vec<Value>| {
            let Some(ev) = events.iter_mut().find(|e| e["id"] == revert.id) else { return };
            if let Some((ref sent, ref prev)) = revert.title {
                if ev["title"].as_str().unwrap_or("") == sent {
                    ev["title"] = json!(prev);
                }
            }
            if let Some((ref sent, ref prev)) = revert.notes {
                if ev["description"].as_str().unwrap_or("") == sent {
                    ev["description"] = json!(prev);
                }
            }
            if let Some((sent, prev)) = revert.priority {
                if cal_extra::priority_level(ev["priority"].as_i64().unwrap_or(0)) == sent {
                    ev["priority"] = json!([0, 1, 5, 9][prev.clamp(0, 3) as usize]);
                }
            }
        };
        apply(Arc::make_mut(&mut self.cal.events));
        if let Some(batch_events) = self.cal.task_batch_events.as_mut() {
            apply(Arc::make_mut(batch_events));
        }
    }

    fn cal_begin_task_write(&mut self, id: &str, patch: &TaskPatch) -> Option<cp::TaskWriteToken> {
        let token = self.cal.page.as_mut().and_then(|page| page.begin_task_write(id, patch));
        if token.is_some() {
            self.cal_apply_optimistic_patch(id, patch);
        }
        token
    }

    fn cal_finish_task_write(&mut self, token: cp::TaskWriteToken, ok: bool) {
        if ok { self.cal.task_write_revision += 1; }
        let revert = self.cal.page.as_mut().map(|page| page.finish_task_write(&token, ok));
        if !ok {
            if let Some(revert) = revert.filter(|r| !r.is_empty()) {
                self.cal_revert_cached_task(&revert);
                self.cal_sync();
            }
        }
    }

    /// Notify the editor of its own save or delete, apply a confirmed deletion locally, and refresh.
    fn cal_written(&mut self, res: Result<(), String>, ok: String, save: bool, undo: Option<StatusAction>,
        delete_id: Option<&str>, deletion: Option<&cal_editor::Deletion>) {
        if let Some(p) = self.cal.page.as_mut() {
            p.busy = None;
            if save { p.editor_done(res.clone()); }
            if let Some(id) = delete_id { p.editor_delete_done(id, &res); }
        }
        match &res {
            Ok(()) => { if !ok.is_empty() { self.status = match undo { Some(a) => Status::success(ok).with_action(a), None => Status::success(ok) }; } }
            Err(e) => self.status = format!("Could not save the change: {e}").as_error(),
        }
        if let Some(deletion) = deletion.filter(|_| res.is_ok()) {
            self.cal.task_write_revision += 1;
            deletion.apply(Arc::make_mut(&mut self.cal.events));
            if let Some(snapshot) = self.cal.task_batch_events.as_mut() { deletion.apply(Arc::make_mut(snapshot)); }
            if let (cal_editor::Deletion::Remove(id), Some(page)) = (deletion, self.cal.page.as_mut()) {
                page.tasks.retain(|task| task.id != id.as_str());
                if page.task_sel.as_deref() == Some(id.as_str()) {
                    page.task_sel = None;
                    page.task_panel = None;
                }
            }
            self.cal_sync();
        }
        if matches!(self.session, Session::Live { .. }) {
            self.cal_load(true);
        } else { self.cal_sync(); }
    }

    fn cal_run_live(c: &jmap::Client, op: Op, events: &[Value], cals: &[Value], subs: &[String], today: NaiveDate, me: &[String]) -> Result<usize, String> {
        let find = |id: &str| events.iter().find(|e| e["id"] == calendar::base_id(id)).cloned();
        match op {
            Op::Save(out, scope) => {
                let master = out.id.as_deref().and_then(find);
                return run_save(c, &out, master.as_ref(), scope);
            }
            Op::Delete { id, scope } => {
                let m = find(&id).ok_or("That event is gone.")?;
                let send = cal_editor::delete_sends(&m, me);
                cal_editor::plan_deletion(&m, calendar::rid_of(&id), scope)?.send(c, send)
            }
            Op::Move { id, to, all_day, scope } => {
                let m = find(&id).ok_or("That event is gone.")?;
                let out = Editor::move_occurrence(&m, &id, to, all_day, cals, me);
                return run_save(c, &out, Some(&m), scope);
            }
            Op::Resize { id, start, end, scope } => {
                let m = find(&id).ok_or("That event is gone.")?;
                let out = Editor::resize_occurrence(&m, &id, start, end, cals, me);
                return run_save(c, &out, Some(&m), scope);
            }
            Op::Visible(id, shown) => calendar::set_call(c, "Calendar/set", json!({"update": {id: {"isVisible": shown}}})),
            Op::TaskDone(id, done) => {
                let base = calendar::base_id(&id);
                let patch = match calendar::rid_of(&id) {
                    Some(rid) => cal_extra::occurrence_progress_patch(&Self::fresh_series(c, find(&id), base).ok_or("That task is gone.")?, rid, done),
                    None => {
                        let mut patch = serde_json::Map::new();
                        patch.insert("progress".into(), json!(if done { "completed" } else { "needs-action" }));
                        Self::fresh_series(c, find(&id), base).map_or(patch.clone(), |m| cal_extra::series_progress_patch(&m, patch))
                    }
                };
                cal_editor::update(c, base, patch, false)
            }
            Op::TaskReopen(id, rid) => {
                let m = Self::fresh_series(c, find(&id), &id).ok_or("That task is gone.")?;
                let patch = cal_extra::task_reopen_patch(&m, Some(&rid)).ok_or("That task is gone.")?;
                cal_editor::update(c, &id, patch, false)
            }
            Op::TaskPatch(id, patch) => {
                let patch = Self::fresh_series(c, find(&id), &id).map_or(patch.clone(), |m| cal_extra::series_progress_patch(&m, patch));
                cal_editor::update(c, &id, patch, false)
            }
            Op::NewTask(title, due) => {
                let list = calendar::default_task_list(cals, subs).ok_or("There is no calendar to put the task in.")?;
                let t = calendar::new_task(&title, &due).ok_or("The task has no title.")?;
                let _ = today;
                calendar::create_in(c, &list, t)
            }
            Op::NewSubtask(id, title) => {
                let parent = find(&id).ok_or("That task is gone.")?;
                let (list, t) = cal_extra::new_subtask(&parent, &title)?;
                calendar::create_in(c, &list, t)
            }
            Op::Rsvp { id, patch } => calendar::rsvp_with_patch(c, &id, &patch),
            Op::RsvpUndo { id, rid, scope, pid, status, note, expected_status, expected_note } =>
                calendar::rsvp_undo_live(c, &id, rid.as_deref(), scope, &pid, &status, note.as_deref(), &expected_status, &expected_note),
            Op::EventColor(id, color, scope) => cal_editor::recolor(c, &id, &json!(color), scope),
            Op::EventPatch(id, patch) => cal_editor::update(c, &id, patch, false),
        }.map(|_| 0)
    }

    // ---------------- import and subscriptions (G-004, G-006) ----------------

    /// The calendars an import can go to: the writable event calendars of the session's own
    /// account (no subscription, no task list, not the birthdays), the default one first.
    fn cal_import_targets(&self) -> Vec<(String, String, [u8; 3])> {
        let mut v: Vec<(bool, String, String, [u8; 3])> = self.cal.cals.iter().filter(|c| {
            let id = c["id"].as_str().unwrap_or("");
            let sub = self.cal.subs.iter().any(|s| s == id);
            cal_editor::writable(c, sub) && !sub && c["_tasks"] != true && c["_shared"] != true && id != calendar::BIRTHDAY_CAL
        }).map(|c| {
            let id = c["id"].as_str().unwrap_or("").to_string();
            (c["isDefault"] == true, id.clone(), cal_editor::calendar_label(c), cp::color_of(&self.cal.cals, &id))
        }).collect();
        v.sort_by_key(|t| !t.0);
        v.into_iter().map(|(_, id, name, c)| (id, name, c)).collect()
    }

    /// More > Import…: a .ics file is picked and read (by the server, Bulwark parseCalendarEvents;
    /// the demo reads it here), then the import dialog shows what is in it.
    fn cal_import_pick(&mut self) {
        let Some(files) = crate::automation::pick_files().filter(|f| !f.is_empty()) else { return };
        self.cal_import_path(files[0].clone());
    }

    pub(super) fn cal_import_path(&mut self, path: std::path::PathBuf) {
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Bulwark MAX_FILE_SIZE (10 MB) and its .ics / .ical / .ifb check
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !matches!(ext.as_str(), "ics" | "ical" | "ifb" | "icalendar") { self.status = "Choose an iCalendar file (.ics).".as_warning(); return; }
        let targets = self.cal_import_targets();
        if targets.is_empty() { self.status = "There is no calendar of yours to import into.".as_warning(); return; }
        let Some(fmt) = self.cal.page.as_ref().map(|p| p.fmt.clone()) else { return };
        let live = self.cal_live();
        self.status = "Reading the calendar file\u{2026}".as_info();
        // the file (up to 10 MB) is read on a worker, and the server reads its events there too
        std::thread::spawn(move || {
            let res = import_file(&path).and_then(|bytes| parse_import(live.as_deref(), bytes))
                .and_then(|events| prepare_import(&file, events, targets, &fmt));
            post::hop(move |sh, cx| {
                match &live { Some(c) if !sh.is_live(c) => return, None if !matches!(sh.session, Session::Demo { .. }) => return, _ => {} }
                sh.status.clear();
                match res {
                    Ok(review) => if let Some(p) = sh.cal.page.as_mut().filter(|p| !p.modal()) {
                        p.menu_close();
                        p.show_import(review);
                    },
                    Err(e) => sh.status = e.as_error(),
                }
                cx.request_redraw_all();
            });
        });
    }

    fn cal_import_url(&mut self, url: String) {
        use crate::ui::cal_dialogs::Dialog;
        let targets = self.cal_import_targets();
        let live = self.cal_live();
        let mock = live.is_none() && demo::mockups() && crate::automation::enabled();
        let Some(page) = self.cal.page.as_mut() else { return };
        let Some(Dialog::Url(d)) = page.dlg.as_mut().map(|g| &mut g.d) else { return };
        if d.request.is_some() { return; }
        if targets.is_empty() { d.error = Some("There is no calendar of yours to import into.".into()); return; }
        let fmt = page.fmt.clone();
        let request = Arc::new(cal_extra::FeedRead::new(cal_extra::FEED_TIMEOUT));
        d.request = Some(request.clone());
        d.error = None;
        self.status.clear();
        std::thread::spawn(move || {
            let bytes = match (mock, url.as_str()) {
                (true, "https://calendar.example.org/team-offsite.ics") => Ok(include_bytes!("../../../docs/mockups/assets/team-offsite.ics").to_vec()),
                (true, "https://calendar.example.org/slow.ics") => request.wait(std::future::pending()),
                _ => cal_extra::fetch_feed_while(&url, &request),
            };
            let res = bytes.and_then(|bytes| {
                request.checkpoint()?;
                // Upload and parse have no calendar side effects. Let an in-flight JMAP request
                // finish even when the URL dialog closes, then check which dialog owns its result.
                parse_import(live.as_deref(), bytes)
            }).and_then(|events| prepare_import("the web calendar", events, targets, &fmt));
            post::hop(move |sh, cx| {
                if live.as_ref().is_some_and(|c| !sh.is_live(c)) { return; }
                if sh.cal.page.as_mut().is_some_and(|p| p.finish_url_import(&request, res)) {
                    cx.request_redraw_all();
                }
            });
        });
    }

    /// The import dialog's Import: the ticked events into the calendar, with or without the
    /// file's reminders (`cal_extra::import_events`: a uid already there is skipped or linked).
    fn cal_import_run(&mut self, cx: &mut Cx<'_, Msg>, target: String, keep: bool, picked: Vec<usize>) {
        use crate::ui::cal_dialogs::Dialog;
        let (events, retry) = match self.cal.page.as_ref().and_then(|p| p.dlg.as_ref()).map(|g| &g.d) {
            Some(Dialog::Import(d)) if picked.iter().all(|i| d.can_submit_index(*i)) => (d.events.clone(), d.retrying()),
            _ => return,
        };
        match self.cal_live() {
            Some(c) => {
                std::thread::spawn(move || {
                    let list = picked.iter().map(|i| events[*i].clone()).collect();
                    let res = if retry { cal_extra::import_events_retry(&c, &target, list, keep) }
                        else { cal_extra::import_events(&c, &target, list, keep) };
                    let finished = std::time::Instant::now();
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        let Some(Dialog::Import(d)) = sh.cal.page.as_mut().and_then(|p| p.dlg.as_mut()).map(|g| &mut g.d) else { return };
                        if !Arc::ptr_eq(&d.events, &events) { return; }
                        match res {
                            Ok(r) => {
                                let summary = cal_extra::import_summary(&r);
                                let problem = !r.failed.is_empty();
                                if d.retain_failures(&picked, &target, r, finished) {
                                    sh.cal_arm_import_check(cx, Duration::ZERO);
                                    sh.cal_load(true);
                                    sh.fetch_reminders(cx, true);
                                    cx.request_redraw_all();
                                } else {
                                    sh.cal_dialog_done_with(cx, Ok(summary), problem);
                                }
                            }
                            Err(e) => sh.cal_dialog_done(cx, Err(e)),
                        }
                    });
                });
            }
            None => {
                let n = picked.len();
                for i in picked {
                    let mut ev = cal_extra::import_event(&events[i], &target, keep);
                    self.cal.demo_seq += 1;
                    ev["id"] = json!(format!("demo-imp-{}", self.cal.demo_seq));
                    Arc::make_mut(&mut self.cal.events).push(ev);
                }
                self.cal_dialog_done(cx, Ok(cal_extra::import_summary(&cal_extra::Imported { created: n, ..Default::default() })));
            }
        }
    }

    fn cal_arm_import_check(&mut self, cx: &mut Cx<'_, Msg>, minimum: Duration) {
        use crate::ui::cal_dialogs::Dialog;
        self.timers.cancel(Timer::CalImportResult);
        if let Some(Dialog::Import(d)) = self.cal.page.as_ref().and_then(|p| p.dlg.as_ref()).map(|g| &g.d) {
            if let Some(due) = d.next_result_check() {
                self.timers.arm_in(Timer::CalImportResult, cx.now(), due.saturating_duration_since(cx.now()).max(minimum));
            }
        }
    }

    pub(super) fn cal_check_import_results(&mut self, cx: &mut Cx<'_, Msg>, automatic: bool) {
        use crate::ui::cal_dialogs::Dialog;
        let Some(Dialog::Import(d)) = self.cal.page.as_mut().and_then(|p| p.dlg.as_mut()).map(|g| &mut g.d) else { return };
        if d.busy || d.checking {
            if automatic { self.cal_arm_import_check(cx, Duration::from_secs(1)); }
            return;
        }
        let events = d.events.clone();
        let checked_at = cx.now();
        let pending = d.pending_results(automatic.then_some(checked_at));
        if pending.is_empty() {
            if automatic { self.cal_arm_import_check(cx, Duration::from_secs(1)); }
            else { self.cal_dialog_done(cx, Err("The waiting events have no UID to look up.".into())); }
            return;
        }
        d.checking = true;
        d.error = None;
        cx.request_redraw_all();
        let Some(c) = self.cal_live() else {
            self.cal_import_checked(cx, &events, &pending, checked_at, Ok(vec![]));
            return;
        };
        std::thread::spawn(move || {
            let res = cal_extra::confirm_import_results(&c, &pending);
            post::hop(move |sh, cx| {
                if sh.is_live(&c) { sh.cal_import_checked(cx, &events, &pending, checked_at, res); }
            });
        });
    }

    fn cal_import_checked(&mut self, cx: &mut Cx<'_, Msg>, events: &Arc<Vec<Value>>, pending: &[cal_extra::PendingImport],
        checked_at: std::time::Instant, res: Result<Vec<usize>, String>) {
        use crate::ui::cal_dialogs::{Dialog, IMPORT_RESULT_GRACE};
        let Some(Dialog::Import(d)) = self.cal.page.as_mut().and_then(|p| p.dlg.as_mut()).map(|g| &mut g.d) else { return };
        if !Arc::ptr_eq(&d.events, events) { return; }
        match res {
            Ok(confirmed) if d.finish_check(pending, &confirmed, checked_at) => {
                self.cal_arm_import_check(cx, Duration::ZERO);
                if !confirmed.is_empty() { self.cal_load(true); self.fetch_reminders(cx, true); }
                cx.request_redraw_all();
            }
            Ok(confirmed) => self.cal_dialog_done(cx, Ok(format!("Confirmed {} pending events.", confirmed.len()))),
            Err(e) => {
                self.cal_dialog_done(cx, Err(e));
                self.cal_arm_import_check(cx, IMPORT_RESULT_GRACE);
            }
        }
    }

    /// An import or a subscription finished: done closes the dialog and reads the calendar
    /// again, a failure stays in the dialog.
    fn cal_dialog_done(&mut self, cx: &mut Cx<'_, Msg>, res: Result<String, String>) { self.cal_dialog_done_with(cx, res, false) }

    /// `problem`: something of it was refused, so the line is a warning.
    fn cal_dialog_done_with(&mut self, cx: &mut Cx<'_, Msg>, res: Result<String, String>, problem: bool) {
        match res {
            Ok(msg) => {
                if let Some(p) = self.cal.page.as_mut() { p.dlg = None; }
                self.status = if problem { Status::warning(msg) } else { Status::success(msg) };
                if matches!(self.session, Session::Live { .. }) { self.cal_load(true); self.fetch_reminders(cx, true); } else { self.cal_sync(); }
            }
            Err(e) => { if let Some(g) = self.cal.page.as_mut().and_then(|p| p.dlg.as_mut()) { g.failed(e); } }
        }
        cx.request_redraw_all();
    }

    /// The subscription dialog's Subscribe or Save: the feed is read through `feed_guard` before
    /// its calendar is kept (`cal_extra::save_subscription`). The demo reads no feed.
    fn cal_subscribe_run(&mut self, id: String, url: String, name: String, color: String, interval: i64) {
        match self.cal_live() {
            Some(c) => {
                self.cal.feeds_busy = true;
                std::thread::spawn(move || {
                    let res = cal_extra::save_subscription(&c, &id, &url, &name, &color, interval);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        sh.cal.feeds_busy = false;
                        sh.cal_dialog_done(cx, res);
                    });
                });
            }
            None => {
                let warn = crate::feed_guard::is_plain_http(&cal_extra::normalize_feed_url(&url).unwrap_or_default());
                let cal = id.strip_prefix("demo:").map(String::from);
                match cal.as_ref().and_then(|c| self.cal.cals.iter_mut().find(|x| x["id"] == c.as_str())) {
                    Some(x) => { x["name"] = json!(name); x["_color"] = json!(color); }
                    None => {
                        self.cal.demo_seq += 1;
                        let cid = format!("demo-sub-{}", self.cal.demo_seq);
                        self.cal.cals.push(json!({"id": cid, "name": name, "_color": color, "isVisible": true, "_sub": true, "myRights": {"mayReadItems": true}, "sortOrder": 0}));
                        self.cal.subs.push(cid);
                    }
                }
                let msg = format!("Demo: subscribed to {name} (no feed is read in the demo).{}", if warn { format!(" Warning: {}", crate::feed_guard::PLAIN_HTTP_WARNING) } else { String::new() });
                if let Some(p) = self.cal.page.as_mut() { p.dlg = None; }
                self.status = Status::success(msg);
                self.cal_sync();
            }
        }
    }

    /// Unsubscribe (asked first): the subscription's calendar and its events go.
    fn cal_unsubscribe(&mut self, cal: String) {
        let sub = self.cal.sub_recs.iter().find(|s| s["calendarId"] == cal.as_str()).and_then(|s| s["id"].as_str()).map(String::from);
        match (self.cal_live(), sub) {
            (Some(c), Some(id)) => {
                self.status = "Unsubscribing\u{2026}".as_info();
                self.cal.feeds_busy = true;
                std::thread::spawn(move || {
                    let res = cal_extra::remove_subscription(&c, &id);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        sh.cal.feeds_busy = false;
                        sh.status = match res { Ok(()) => Status::success("Unsubscribed."), Err(e) => Status::error(format!("Could not unsubscribe: {e}")) };
                        sh.cal_load(true);
                        cx.request_redraw_all();
                    });
                });
            }
            (Some(_), None) => self.status = "This calendar has no subscription here.".as_warning(),
            (None, _) => {
                self.cal.cals.retain(|c| c["id"] != cal.as_str());
                self.cal.subs.retain(|s| *s != cal);
                Arc::make_mut(&mut self.cal.events).retain(|e| e["calendarIds"].get(&cal).is_none());
                self.status = "Demo: unsubscribed.".into();
                self.cal_sync();
            }
        }
    }

    /// Reads the webcal feeds again: `None` the ones whose interval has passed (none: nothing
    /// runs), `Some("")` every one, `Some(id)` that one; then the calendar is read again. Every
    /// fetch goes through `feed_guard` (`cal_extra::fetch_feed`). False when nothing ran.
    pub(super) fn cal_feeds(&mut self, which: Option<String>) -> bool {
        let Some(c) = self.cal_live() else { return false };
        if self.cal.feeds_busy { return false; }
        // the subscriptions as the calendar's last read had them (that read runs on a worker): the
        // file is not read on the UI thread at every reminder tick
        let recs = &self.cal.sub_recs;
        let ids: Vec<String> = match &which {
            None => cal_extra::due_subscriptions(recs, "", chrono::Utc::now().timestamp_millis()).iter().filter_map(|s| s["id"].as_str().map(String::from)).collect(),
            Some(id) if id.is_empty() => recs.iter().filter_map(|s| s["id"].as_str().map(String::from)).collect(),
            Some(id) => vec![id.clone()],
        };
        if ids.is_empty() { return false; }
        self.cal.feeds_busy = true;
        let timed = which.is_none();
        std::thread::spawn(move || {
            // a timed run asks the file which are due now (another run may have refreshed them
            // since the calendar's last read); one the user asked for reads each one named
            let msgs: Vec<Result<String, String>> = if timed { cal_extra::refresh_subscriptions(&c, "").into_iter().collect() }
                else { ids.iter().filter_map(|id| cal_extra::refresh_subscriptions(&c, id)).collect() };
            let now = chrono::Utc::now().timestamp_millis();
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.cal.feeds_busy = false;
                // the cached records say they were read, whether or not the calendar's read below
                // goes through, so the next tick does not read them again at once
                for s in sh.cal.sub_recs.iter_mut().filter(|s| s["id"].as_str().is_some_and(|i| ids.iter().any(|x| x == i))) { s["lastRefreshed"] = json!(now); }
                // a refresh the user asked for says how it went; a timed one only when it failed
                let failed: Vec<&String> = msgs.iter().filter_map(|m| m.as_ref().err()).collect();
                if which.is_some() || !failed.is_empty() {
                    let said = if failed.is_empty() { Status::success(msgs.iter().filter_map(|m| m.as_ref().ok().map(String::as_str)).collect::<Vec<_>>().join("; ")) } else { Status::warning(failed.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("; ")) };
                    if !said.is_empty() { sh.status = said; }
                }
                if sh.cal.loaded || sh.cal.loading || which.is_some() { sh.cal_load(true); }
                cx.request_redraw_all();
            });
        });
        true
    }

    /// The session's client when it is a live one.
    fn cal_live(&self) -> Option<Arc<jmap::Client>> {
        match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None }
    }

    fn cal_run_demo(&mut self, op: Op, me: &[String]) -> Result<usize, String> {
        let find = |events: &[Value], id: &str| events.iter().position(|e| e["id"] == calendar::base_id(id));
        match op {
            Op::Save(out, scope) => {
                match &out.event {
                    None => {
                        let (data, _) = cal_editor::build_data(&out.form, None, None);
                        let mut ev = cal_editor::new_event_data(data);
                        self.cal.demo_seq += 1;
                        ev["id"] = json!(format!("demo-new-{}", self.cal.demo_seq));
                        ev["calendarIds"] = json!({ out.form.calendar.clone(): true });
                        Arc::make_mut(&mut self.cal.events).push(ev);
                    }
                    Some(e) => {
                        let (data, _) = cal_editor::build_data(&out.form, Some(e), out.occ.as_ref().map(|o| (o.1, o.2)));
                        let at = find(&self.cal.events, e["id"].as_str().unwrap_or("")).ok_or("That event is gone.")?;
                        let master = self.cal.events[at].clone();
                        if let Some(color) = cal_editor::color_only(&data) {
                            let rid = out.occ.as_ref().map(|(rid, _, _)| rid.as_str());
                            let patch = cal_editor::color_patch(&master, rid, color, scope)?;
                            if !patch.is_empty() { apply_patch(&mut Arc::make_mut(&mut self.cal.events)[at], &patch); }
                            return Ok(0);
                        }
                        let (steps, dropped) = match (&out.occ, out.series) {
                            (Some((rid, start, _)), true) => {
                                if scope == 0 {
                                    if let Some(reason) = cal_editor::single_edit_refusal(e, &data) { return Err(reason.into()); }
                                }
                                if cal_editor::effective_scope(&master, rid, scope) == 1 {
                                    if let Some(reason) = cal_editor::split_edit_refusal(&master, rid, &data) { return Err(reason.into()); }
                                }
                                plan_save_for(&master, rid, &data, scope, Some(*start), me, out.form.organizer_on_behalf.as_ref())
                            },
                            _ => (vec![Step::Update(master["id"].as_str().unwrap_or("").to_string(), data)], 0),
                        };
                        self.cal_steps(steps);
                        return Ok(dropped);
                    }
                }
                Ok(0)
            }
            Op::Delete { id, scope } => {
                let at = find(&self.cal.events, &id).ok_or("That event is gone.")?;
                let deletion = cal_editor::plan_deletion(&self.cal.events[at], calendar::rid_of(&id), scope)?;
                deletion.apply(Arc::make_mut(&mut self.cal.events));
                Ok(0)
            }
            Op::Move { id, to, all_day, scope } => {
                let at = find(&self.cal.events, &id).ok_or("That event is gone.")?;
                let out = Editor::move_occurrence(&self.cal.events[at], &id, to, all_day, &self.cal.cals, me);
                self.cal_run_demo(Op::Save(Box::new(out), scope), me)
            }
            Op::Resize { id, start, end, scope } => {
                let at = find(&self.cal.events, &id).ok_or("That event is gone.")?;
                let out = Editor::resize_occurrence(&self.cal.events[at], &id, start, end, &self.cal.cals, me);
                self.cal_run_demo(Op::Save(Box::new(out), scope), me)
            }
            Op::Visible(..) => Ok(0),
            Op::TaskDone(id, done) => {
                let at = find(&self.cal.events, &id).ok_or("That task is gone.")?;
                let patch = match calendar::rid_of(&id) {
                    Some(rid) => cal_extra::occurrence_progress_patch(&self.cal.events[at], rid, done),
                    None => {
                        let mut patch = serde_json::Map::new();
                        patch.insert("progress".into(), json!(if done { "completed" } else { "needs-action" }));
                        cal_extra::series_progress_patch(&self.cal.events[at], patch)
                    }
                };
                apply_patch(&mut Arc::make_mut(&mut self.cal.events)[at], &patch);
                Ok(0)
            }
            Op::TaskReopen(id, rid) => {
                let at = find(&self.cal.events, &id).ok_or("That task is gone.")?;
                let patch = cal_extra::task_reopen_patch(&self.cal.events[at], Some(&rid)).ok_or("That task is gone.")?;
                apply_patch(&mut Arc::make_mut(&mut self.cal.events)[at], &patch);
                Ok(0)
            }
            Op::TaskPatch(id, patch) => {
                let at = find(&self.cal.events, &id).ok_or("That task is gone.")?;
                let patch = cal_extra::series_progress_patch(&self.cal.events[at], patch);
                apply_patch(&mut Arc::make_mut(&mut self.cal.events)[at], &patch);
                Ok(0)
            }
            Op::NewTask(title, due) => {
                let list = calendar::default_task_list(&self.cal.cals, &self.cal.subs).ok_or("There is no calendar to put the task in.")?;
                let mut t = calendar::new_task(&title, &due).ok_or("The task has no title.")?;
                self.cal.demo_seq += 1;
                t["id"] = json!(format!("demo-task-{}", self.cal.demo_seq));
                t["calendarIds"] = json!({ list: true });
                Arc::make_mut(&mut self.cal.events).push(t);
                Ok(0)
            }
            Op::NewSubtask(id, title) => {
                let at = find(&self.cal.events, &id).ok_or("That task is gone.")?;
                let (list, mut t) = cal_extra::new_subtask(&self.cal.events[at], &title)?;
                self.cal.demo_seq += 1;
                t["id"] = json!(format!("demo-task-{}", self.cal.demo_seq));
                t["calendarIds"] = json!({ list: true });
                Arc::make_mut(&mut self.cal.events).push(t);
                Ok(0)
            }
            // the loaded copy has the answer already (Act::Rsvp)
            Op::Rsvp { id, patch } => {
                if let Some(ev) = Arc::make_mut(&mut self.cal.events).iter_mut().find(|e| e["id"] == id.as_str()) {
                    apply_patch(ev, &patch);
                }
                Ok(0)
            }
            // the loaded copy already validated and applied the undo patch once (cal_undo_rsvp)
            Op::RsvpUndo { .. } => Ok(0),
            Op::EventColor(id, color, scope) => {
                let at = find(&self.cal.events, &id).ok_or("That event is gone.")?;
                let patch = cal_editor::color_patch(&self.cal.events[at], calendar::rid_of(&id), &json!(color), scope)?;
                if !patch.is_empty() { apply_patch(&mut Arc::make_mut(&mut self.cal.events)[at], &patch); }
                Ok(0)
            }
            Op::EventPatch(id, patch) => {
                let at = find(&self.cal.events, &id).ok_or("That event is gone.")?;
                apply_patch(&mut Arc::make_mut(&mut self.cal.events)[at], &patch);
                Ok(0)
            }
        }
    }

    fn cal_steps(&mut self, steps: Vec<Step>) {
        for s in steps {
            match s {
                Step::Update(id, patch) => {
                    if let Some(e) = Arc::make_mut(&mut self.cal.events).iter_mut().find(|e| e["id"] == id.as_str()) { apply_patch(e, &patch); }
                }
                Step::Create(mut ev) => {
                    self.cal.demo_seq += 1;
                    ev["id"] = json!(format!("demo-new-{}", self.cal.demo_seq));
                    if let Some(o) = ev.as_object_mut() { o.retain(|_, v| !v.is_null()); }
                    Arc::make_mut(&mut self.cal.events).push(ev);
                }
            }
        }
    }

    // ---------------- events ----------------

    /// Translates winit's wheel sign (positive = content down) to the Calendar page's sign.
    fn cal_wheel_page(page: &mut Page, dx: f32, dy: f32) -> Act {
        page.wheel(-dx, -dy)
    }

    /// The Calendar screen's events; false for what is not its.
    pub(super) fn calendar_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.cal_on() { return false; }
        if self.update_revoked_editor() { self.cal_sync(); cx.request_redraw_all(); }
        let f = self.frame(cx);
        let side = if self.folded() { f.content } else { f.side };
        let area = Rect::new(side.x, f.content.y, f.content.right() - side.x, f.content.h);
        let keys_here = self.focus.focused() == Some(Fid::Calendar);
        let scale = cx.scale();
        let Some(page) = self.cal.page.as_mut() else { return false };
        // Context menus, including the event preview's actions, keep their background still.
        if page.ctx_open() && matches!(event, Event::Wheel { .. }) { return true; }
        let more_open = page.more_open();
        if !more_open {
            let location = page.preview_location_event(cx, keys_here, event);
            if matches!(location, AreaOutcome::Focus) {
                self.focus.focus(Fid::Calendar);
                self.focus.pointer_used();
                cx.request_redraw_all();
            }
            if location.taken() { return true; }
            // Fields get their edit menus and drags first unless More is over them.
            if crate::ui::textin::before(cx, page, keys_here, event) { cx.request_redraw_all(); return true; }
        }
        if let Some(act) = page.dropdown_event(cx, keys_here, event) {
            if matches!(event, Event::Press { .. }) {
                self.focus.focus(Fid::Calendar);
                self.focus.pointer_used();
            }
            self.cal_act(cx, act);
            return true;
        }
        // An open dropdown takes its outside press before the import list can page.
        if !page.has_ask_pub() && page.dlg.as_mut().is_some_and(|d| d.bar_event(cx, event)) {
            if matches!(event, Event::Press { .. }) {
                self.focus.focus(Fid::Calendar);
                self.focus.pointer_used();
            }
            if matches!(event, Event::PointerMove { .. }) { cx.set_cursor(Cursor::Default); }
            return true;
        }
        // the editor's notes: a text area of the toolkit, given every event first
        let asking = page.has_ask_pub();
        if let Some(ed) = page.editor.as_mut().filter(|e| !asking && !e.overlay_open() && e.notes_event(event, self.pointer)) {
            let area = Area::new(ed.notes_rect, Face::Ui, 13.0, scale);
            let focused = ed.notes_focused() && keys_here;
            match ed.notes.on_event(cx, area, focused, event) {
                AreaOutcome::Focus => { ed.focus_notes(); self.focus.focus(Fid::Calendar); self.focus.pointer_used(); cx.request_redraw_all(); return true; }
                o if o.taken() => { cx.request_redraw_all(); return true; }
                _ => {}
            }
        }
        // the task panel's notes, the same way
        if let Some(page) = self.cal.page.as_mut().filter(|p| p.view == View::Tasks && p.editor.is_none() && !asking && !more_open) {
            if let Some(tp) = page.task_panel.as_mut().filter(|t| !t.overlay_open()) {
                let area = Area::new(tp.notes_rect, Face::Ui, 13.0, scale);
                let focused = tp.notes_focused() && keys_here;
                match tp.notes.on_event(cx, area, focused, event) {
                    AreaOutcome::Focus => { tp.focus_notes(); self.focus.focus(Fid::Calendar); self.focus.pointer_used(); cx.request_redraw_all(); return true; }
                    o if o.taken() => { cx.request_redraw_all(); return true; }
                    _ => {}
                }
            }
        }
        let Some(page) = self.cal.page.as_mut() else { return false };
        let closing_more = page.more_open()
            && matches!(event, Event::Key(k) if matches!(k.name, Some(KeyName::Escape | KeyName::Tab)));
        let act = match *event {
            // The hover card follows the pointer. A clicked preview stays until dismissed.
            Event::PointerLeave | Event::Focus(false) => {
                if page.leave() { cx.request_redraw_all(); }
                return false;
            }
            Event::PointerMove { x, y } => {
                { let d = page.pointer_move_redraw(x, y); super::redraw_for(cx, d); }
                // Event hover preview: the delay runs on a timer (`peek_fire` when it is over)
                if let Some(ms) = page.take_peek_arm() { self.timers.arm_in(Timer::CalPeek, cx.now(), std::time::Duration::from_millis(ms)); }
                let Some(page) = self.cal.page.as_mut() else { return false };
                let mine = (page.modal() || page.ctx_open() || page.more_contains(x, y)) && area.contains(x, y);
                // the I-beam over a text field (the window's own move sets it when the move is not ours)
                if mine { cx.set_cursor(crate::ui::textin::cursor(page, x, y).unwrap_or(Cursor::Default)); }
                return mine;
            }
            // the right-click menu of an event, an empty slot or a day
            // (on a text field: its edit menu, the field taking the keyboard as a left press gives it)
            Event::Press { x, y, button: Button::Right, .. } if area.contains(x, y) => {
                self.focus.focus(Fid::Calendar);
                self.focus.pointer_used();
                let Some(page) = self.cal.page.as_mut() else { return false };
                match page.text_at(x, y) {
                    // the editor's fields take the keyboard without a left press (a guest chip's
                    // remove button is never held by a right press)
                    Some(at @ cp::TextKey::Ed(k)) => {
                        if let Some(ed) = page.editor.as_mut() { ed.focus_text(k); }
                        crate::ui::textin::after_press(cx, page, Some(at), true, event);
                        Act::Redraw
                    }
                    Some(at) => {
                        let a = page.press(x, y, 1);
                        crate::ui::textin::after_press(cx, page, Some(at), true, event);
                        a
                    }
                    None => page.context(x, y),
                }
            }
            Event::Press { x, y, button: Button::Left, clicks } if area.contains(x, y) => {
                if self.cal_task_undo_op().is_none() { self.status.clear(); }
                self.focus.focus(Fid::Calendar);
                self.focus.pointer_used();
                let Some(page) = self.cal.page.as_mut() else { return false };
                // the page decides what the press focuses; a text field it focused then puts its caret there
                let at = page.text_at(x, y);
                let a = page.press(x, y, clicks.min(3) as u8);
                crate::ui::textin::after_press(cx, page, at, true, event);
                a
            }
            Event::Press { x, y, .. } if area.contains(x, y) => return true,
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release(x, y);
                if matches!(a, Act::None) && !area.contains(x, y) { return false; }
                a
            }
            // winit's sign: positive moves the content down or right; the page takes later dates
            // and lower hours as positive
            // (over the views only: the sidebar's mini month and lists do not move the month)
            Event::Wheel { dx, dy, .. } if f.content.contains(self.pointer.0, self.pointer.1) => match Self::cal_wheel_page(page, dx, dy) {
                Act::None => return true,
                a => a,
            },
            Event::Wheel { .. } if area.contains(self.pointer.0, self.pointer.1) => return true,
            Event::Key(ref k) if keys_here || asking => {
                let Some(name) = k.name.clone() else { return false };
                if k.repeat && (matches!(name, KeyName::Enter | KeyName::Space | KeyName::Escape)
                    || asking && matches!(name, KeyName::Char('1' | '2' | '3'))) { return true; }
                if matches!(name, KeyName::F(6)) { return false; }
                if name == KeyName::Escape && !self.status.is_empty() && !page.popup_open() { self.status.clear(); cx.request_redraw_all(); return true; }
                // the import or subscription dialog first: a held Enter never presses it twice
                match page.dlg_key(&name, k.mods, k.text.as_deref(), k.repeat) { Some(a) => a, None => page.key(&name, k.mods, k.text.as_deref()) }
            }
            Event::Text(ref t) if keys_here && page.wants_text() => {
                let Some(c) = t.chars().next() else { return true };
                page.key(&KeyName::Char(c), Mods::default(), Some(t))
            }
            _ => return false,
        };
        self.cal_new_subtasks();
        if matches!(act, Act::Unused) { return self.cal.modal(); }
        let continue_tab = matches!(act, Act::TaskPatchAndTab(..) | Act::CompleteTask { tab: true, .. });
        self.cal_act(cx, act);
        if closing_more {
            self.move_layout_focus(Fid::PageTools);
            self.tips.restore_tool = Some("More".into());
        }
        !continue_tab
    }

    /// The Calendar screen in the content area (and its sidebar).
    pub(super) fn draw_calendar(&mut self, p: &mut Painter, f: &Frame, focused: bool) {
        if self.update_revoked_editor() { self.cal_sync(); }
        let cols = self.col;
        let m = self.m;
        let on = focused && self.focus.is_focused(Fid::Calendar);
        if !self.cal.loaded && !self.cal.loading && !self.cal.no_calendar && self.cal.error.is_none() { self.cal_load(false); }
        let side = if self.folded() { Rect::default() } else { f.side };
        let clock = Local::now().naive_local();
        let Some(page) = self.cal.page.as_mut() else { return };
        // the clock moves the grid's line; the mockups' day stands still
        if !page.frozen {
            let day_changed = page.today != clock.date();
            page.now = clock;
            if day_changed { page.today = clock.date(); }
        }
        let whole = Rect::new(0.0, 0.0, f.content.right(), f.content.bottom());
        page.draw(p, &cols, side, f.content, whole, &m, on);
    }

    /// `cal open|state|events|view V|goto DATE|today|prev|next|new START END TITLE|edit ID|title T|
    /// location T|notes T|guest A|allday on|off|repeat N|calendar NAME|save [SCOPE]|cancel|
    /// delete ID [SCOPE]|move ID START [SCOPE]|answer N|click ID|task TEXT|done ID` for the
    /// automation channel (dates `YYYY-MM-DD`, times `YYYY-MM-DDTHH:MM`).
    pub(super) fn cal_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (sub, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        if self.signed_out() { return "error signed out".into(); }
        if sub == "open" || self.view != RailItem::Calendar {
            if sub != "open" { return "error the Calendar is not open (cal open)".into(); }
            self.open_calendar();
            cx.request_redraw_all();
        }
        let stamp = |s: &str| NaiveDateTime::parse_from_str(&format!("{s}:00"), "%Y-%m-%dT%H:%M:%S").ok().or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok());
        let word = |i: usize| arg.split_whitespace().nth(i).unwrap_or("");
        let id_of = |sh: &Shell, s: &str| -> Option<String> {
            let page = sh.cal.page.as_ref()?;
            match s.parse::<usize>() { Ok(n) if !s.contains('|') && !s.contains(':') && page.occs.iter().all(|o| o.id != s) => page.visible_occs().get(n).map(|o| o.id.clone()), _ => Some(page.occs.iter().find(|o| o.id == s || o.id.starts_with(&format!("{s}|"))).map_or_else(|| s.to_string(), |o| o.id.clone())) }
        };
        if self.cal.page.is_none() { return "error no page".into(); }
        let act = match sub {
            "open" | "state" => {
                let page = self.cal.page.as_ref().unwrap();
                let mut v = page.state_json();
                v["dialog_open"] = json!(page.dlg.is_some());
                v["window_focus"] = json!(self.focus.focused().map(|f| format!("{f:?}")));
                v["status"] = json!(self.status);
                v["events"] = json!(self.cal.events.len());
                return v.to_string();
            }
            "fixture-editor-grant" if self.demo && demo::mockups() && matches!(arg, "revoke" | "restore") => {
                self.cal.page.as_mut().unwrap().set_editor_grant_revoked(arg == "revoke");
                Act::Redraw
            }
            "task-preference" if demo::mockups() && matches!(arg, "on" | "off") => {
                settings::set_pref("enableCalendarTasks", json!(arg == "on"));
                self.cal_sync();
                Act::Redraw
            }
            "events" => {
                let page = self.cal.page.as_ref().unwrap();
                return page.visible_occs().iter().enumerate().map(|(i, o)| format!("{i} {} {} {} {}", o.id, o.start.format("%Y-%m-%dT%H:%M"), if o.all_day { "all-day" } else { "timed" }, o.title)).collect::<Vec<_>>().join(" | ");
            }
            "view" => match View::parse(arg) { Some(v) => { self.cal.page.as_mut().unwrap().set_view(v); Act::Range } None => return "usage: cal view day|week|month|agenda|tasks".into() },
            "goto" => match NaiveDate::parse_from_str(arg, "%Y-%m-%d") { Ok(d) => { self.cal.page.as_mut().unwrap().goto(d); Act::Range } Err(_) => return "usage: cal goto YYYY-MM-DD".into() },
            "today" | "prev" | "next" => self.cal.page.as_mut().unwrap().nav(sub),
            "select" if self.cal.page.as_ref().is_some_and(|p| p.view == View::Tasks) => { self.cal.page.as_mut().unwrap().select_task(Some(arg.to_string())); Act::Redraw }
            "select" => match id_of(self, arg) { Some(id) => { self.cal.page.as_mut().unwrap().sel = Some(id.clone()); Act::Select(id) } None => return "error no such event".into() },
            "click" | "dblclick" => match id_of(self, arg) { Some(id) => self.cal.page.as_mut().unwrap().click_event(&id, if sub == "dblclick" { 2 } else { 1 }), None => return "error no such event".into() },
            "edit" => match id_of(self, arg) { Some(id) => Act::Edit(id), None => return "error no such event".into() },
            "new" => {
                let (Some(s), Some(e)) = (stamp(word(0)), stamp(word(1))) else { return "usage: cal new YYYY-MM-DDTHH:MM YYYY-MM-DDTHH:MM [title]".into() };
                if let Err(t) = self.cal_open_new(s, e, false) { return format!("error {t}"); }
                let title = arg.splitn(3, ' ').nth(2).unwrap_or("");
                if let Some(ed) = self.cal.page.as_mut().and_then(|p| p.editor.as_mut()) { ed.set_title(title); }
                Act::Redraw
            }
            "title" | "location" | "notes" | "guest" | "allday" | "repeat" | "calendar" | "reminder" | "times" => {
                let Some(ed) = self.cal.page.as_mut().and_then(|p| p.editor.as_mut()) else { return "error no editor is open".into() };
                match sub {
                    "title" => ed.set_title(arg),
                    "location" => ed.set_location(arg),
                    "notes" => ed.set_notes(arg),
                    "guest" => if let Err(e) = ed.add_guest_text(arg) { return format!("error {e}"); },
                    "allday" => ed.set_all_day_on(arg != "off"),
                    "repeat" => ed.set_repeat(arg.parse().unwrap_or(0)),
                    "calendar" => if !ed.set_calendar_named(arg) { return "error no such calendar".into(); },
                    "reminder" => ed.set_reminder_minutes(arg.parse().ok()),
                    _ => match (stamp(word(0)), stamp(word(1))) { (Some(s), Some(e)) => ed.set_range(s, e), _ => return "usage: cal times START END".into() },
                }
                Act::Redraw
            }
            "save" => {
                let page = self.cal.page.as_mut().unwrap();
                if page.editor.is_none() { return "error no editor is open".into(); }
                let a = page.press_save();
                match (a, word(0).parse::<i32>()) {
                    (Act::Redraw, Ok(n)) if page.has_ask() => page.answer(n),
                    (a, _) => a,
                }
            }
            "answer" => match arg.parse::<i32>() { Ok(n) => self.cal.page.as_mut().unwrap().answer(n), Err(_) => return "usage: cal answer 0|1|2".into() },
            "cancel" => { let p = self.cal.page.as_mut().unwrap(); p.editor = None; p.cancel_ask(); Act::Redraw }
            "delete" => match id_of(self, word(0)) {
                Some(id) => {
                    let page = self.cal.page.as_mut().unwrap();
                    let a = page.ask_delete(id);
                    match (a, word(1).parse::<i32>()) { (Act::Redraw, Ok(n)) => page.answer(n), (Act::Redraw, Err(_)) if page.has_ask() => page.answer(2), (a, _) => a }
                }
                None => return "error no such event".into(),
            },
            "move" => match (id_of(self, word(0)), stamp(word(1))) {
                (Some(id), Some(to)) => {
                    let all_day = self.cal.page.as_ref().unwrap().occs.iter().find(|o| o.id == id).is_some_and(|o| o.all_day);
                    let page = self.cal.page.as_mut().unwrap();
                    match word(2).parse::<i32>() { Ok(n) => Act::Move(id, to, all_day, n), Err(_) => page.ask_move_pub(id, to, all_day) }
                }
                _ => return "usage: cal move ID YYYY-MM-DDTHH:MM [scope]".into(),
            },
            // the head's More menu; Import… (after `pick PATH`); Subscribe…
            "more" => self.cal.page.as_mut().unwrap().open_more(),
            "import" => Act::ImportPick,
            "import-url" => self.cal.page.as_mut().unwrap().open_import_url(),
            "subscribe" => self.cal.page.as_mut().unwrap().open_subscribe(),
            // the open import or subscription dialog: its state, its fields and buttons
            "dialog" => {
                let (what, val) = arg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
                let page = self.cal.page.as_mut().unwrap();
                let Some(g) = page.dlg.as_mut() else { return "error no calendar dialog is open".into() };
                match what {
                    "" | "state" => return g.state_json().to_string(),
                    "url" | "name" => { if !g.set_field(what, val) { return "error field unavailable".into(); } Act::Redraw }
                    "ok" => { let a = g.press_ok(); page.dialog_act_pub(a) }
                    "cancel" => { page.dlg = None; Act::Redraw }
                    _ => return "usage: cal dialog [state]|url TEXT|name TEXT|ok|cancel".into(),
                }
            }
            // a subscribed calendar's menu rows (its calendar id)
            "subref" => Act::SubRefresh(arg.to_string()),
            "subedit" => Act::SubEdit(arg.to_string()),
            "unsub" => Act::Unsubscribe(arg.to_string()),
            // the demo: five all-day events on the mockups' Thursday (the strip's cap)
            "demo" if arg == "allday" => {
                if !matches!(self.session, Session::Demo { .. }) { return "error the demo only".into(); }
                let today = self.cal_today().0;
                Arc::make_mut(&mut self.cal.events).retain(|e| !e["id"].as_str().is_some_and(|i| i.starts_with("ad")));
                Arc::make_mut(&mut self.cal.events).extend(demo_cal::allday_cluster(today));
                Act::Range
            }
            "demo" if matches!(arg, "dense" | "dense-feed" | "dense-multiday") => {
                if !matches!(self.session, Session::Demo { .. }) { return "error the demo only".into(); }
                let today = self.cal_today().0;
                let events = Arc::make_mut(&mut self.cal.events);
                events.retain(|e| !e["id"].as_str().is_some_and(|id| id.starts_with("demo-dense")));
                let n = if arg == "dense-feed" { 256 } else { 1 };
                let duration = if arg == "dense-multiday" { "P30D" } else { "PT1M" };
                let title = if arg == "dense-multiday" { "Dense multi-day event ".repeat(8_192) } else { "Dense repeating event".into() };
                events.extend((0..n).map(|i| json!({"id":format!("demo-dense-{i}"), "title":title,
                    "start":format!("{today}T00:00:00"), "duration":duration, "recurrenceRule":{"frequency":"minutely"},
                    "calendarIds":{"c-personal":true}})));
                Act::Range
            }
            "demo" if matches!(arg, "split-review" | "split-reviews") => {
                if !matches!(self.session, Session::Demo { .. }) { return "error the demo only".into(); }
                let Some(series) = Arc::make_mut(&mut self.cal.events).iter_mut().find(|event| event["id"] == "s-standup") else {
                    return "error no demo series".into();
                };
                series["recurrenceOverrides"] = json!({"2026-11-25T09:00:00":{}});
                let mut review = vec![cal_editor::SplitNotice {
                    id: "s-standup".into(), uid: "standup-review".into(), title: "Standup".into(),
                    cutoff: "2026-11-25".into(), can_finish: true,
                }];
                if arg == "split-reviews" {
                    let other = json!({"id":"split-other","title":"Project sync","start":"2026-12-01T09:00:00",
                        "duration":"PT1H","recurrenceRule":{"frequency":"weekly"},"calendarIds":series["calendarIds"]});
                    Arc::make_mut(&mut self.cal.events).retain(|event| event["id"] != "split-other");
                    Arc::make_mut(&mut self.cal.events).push(other);
                    review.push(cal_editor::SplitNotice {
                        id: "split-other".into(), uid: "other-review".into(), title: "Project sync".into(),
                        cutoff: "2026-12-08".into(), can_finish: false,
                    });
                }
                self.cal_split_recovery(cal_editor::SplitRecovery { review, error: None });
                Act::Range
            }
            "split-action" if demo::mockups() => {
                let (action, uid) = arg.split_once(' ').unwrap_or((arg, ""));
                let page = self.cal.page.as_mut().unwrap();
                let Some(button) = page.split_review_button(action, uid) else { return "error no review button".into(); };
                page.press(button.cx(), button.cy(), 1);
                page.release(button.cx(), button.cy())
            }
            "demo" if arg == "split-exceptions" => {
                if !matches!(self.session, Session::Demo { .. }) { return "error the demo only".into(); }
                let today = self.cal_today().0;
                let excluded = format!("{}T09:00:00", today + chrono::Duration::weeks(2));
                Arc::make_mut(&mut self.cal.events).push(json!({"id":"demo-split", "title":"Weekly check-in", "start":format!("{today}T09:00:00"),
                    "duration":"PT1H", "recurrenceRule":{"frequency":"weekly"}, "calendarIds":{"c-personal":true},
                    "recurrenceOverrides":{(excluded):{"excluded":true}}}));
                Act::Range
            }
            "demo" if matches!(arg, "large-import" | "waiting-import" | "checked-import") => {
                if !matches!(self.session, Session::Demo { .. }) { return "error the demo only".into(); }
                let targets = self.cal_import_targets();
                let page = self.cal.page.as_mut().unwrap();
                let count = if arg == "large-import" { 20_000 } else { 3 };
                let events = (1..=count).map(|i| json!({"uid":format!("example-event-{i}"), "title":format!("Event {i}"),
                    "start":format!("{}T09:00:00", page.today)})).collect();
                let Ok(mut review) = prepare_import("events.ics", events, targets, &page.fmt) else { return "error no demo review".into() };
                if arg != "large-import" {
                    let waiting = |i| (i, cal_extra::ImportFailure { message: "Waiting for result (Create not confirmed): The request timed out.".into(), unconfirmed: true });
                    let refused = cal_extra::ImportFailure { message: "Create refused: You do not have permission to add this event.".into(), unconfirmed: false };
                    let finished = if arg == "checked-import" { cx.now() - crate::ui::cal_dialogs::IMPORT_RESULT_GRACE } else { cx.now() };
                    review.retain_failures(&[0, 1, 2], "c-personal", cal_extra::Imported { failed: vec![waiting(0), (1, refused), waiting(2)], ..Default::default() }, finished);
                }
                page.show_import(review);
                if arg == "checked-import" { self.cal_arm_import_check(cx, Duration::from_millis(10)); }
                Act::Redraw
            }
            // an edge drag's result: new start and end, a scope for a series
            "resize" => match (id_of(self, word(0)), stamp(word(1)), stamp(word(2))) {
                (Some(id), Some(s), Some(e)) => Act::Resize(id, s, e, word(3).parse().unwrap_or(2)),
                _ => return "usage: cal resize ID START END [scope]".into(),
            },
            "tp" if demo::mockups() && arg.starts_with("fail-note ") => {
                self.cal_bind_notes();
                let text = arg["fail-note ".len()..].to_owned();
                let page = self.cal.page.as_mut().unwrap();
                let Some(panel) = page.task_panel.as_mut() else { return "error no task panel".into(); };
                let id = panel.id.clone();
                let acknowledged = panel.written().notes.clone();
                panel.set_notes(&text);
                let ticket = page.note_submitted(&id, &text, &acknowledged);
                if let Some(login) = self.cal_notes_login() {
                    self.cal_note_finished(&login, (id, text, ticket), &Err("Demo notes write failed.".into()));
                }
                Act::Redraw
            }
            "tp" if arg == "retry" && demo::mockups() => self.cal.page.as_mut().unwrap().retry_note(),
            "tp" => {
                let page = self.cal.page.as_mut().unwrap();
                let (what, val) = arg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
                if what == "state" { return page.panel_summary().map(|v| v.to_string()).unwrap_or_else(|| "error no task panel is open (cal select ID in the Tasks view)".into()); }
                if what == "list" && val.is_empty() { return page.task_lists.iter().map(|l| format!("{} {} {}", l.0, l.1, l.3)).collect::<Vec<_>>().join(" | "); }
                let val = val.to_string();
                let r = page.panel_do(|tp| match what {
                    "title" => tp.set_title(&val),
                    "notes" => tp.set_notes(&val.replace("\\n", "\n")),
                    "prio" => tp.set_priority(val.parse().unwrap_or(0)),
                    "done" => tp.set_done(val != "off"),
                    "repeat" => tp.set_repeat(val.parse().unwrap_or(0)),
                    "step" => tp.add_step(&val),
                    "tick" => tp.toggle_step(val.parse().unwrap_or(usize::MAX)),
                    "unstep" => tp.remove_step(val.parse().unwrap_or(usize::MAX)),
                    "list" => tp.set_list(&val),
                    "due" => {
                        let mut w = val.split_whitespace();
                        let d = w.next().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
                        let t = w.next().and_then(|t| { let (h, m) = t.split_once(':')?; Some((h.parse().ok()?, m.parse().ok()?)) });
                        tp.set_due(d, t);
                    }
                    _ => {}
                });
                match r { Some(a) => a, None => return "error no task panel is open (cal select ID in the Tasks view)".into() }
            }
            // `cal rect ID`: where the event is drawn (x y w h), for hovering it
            "rect" => return match id_of(self, word(0)).and_then(|id| self.cal.page.as_ref().and_then(|p| p.rect_of_event(&id))) {
                Some(r) => format!("{} {} {} {}", r.x, r.y, r.w, r.h),
                None => "error no such event on screen".into(),
            },
            // the right-click menu: `cal ctx ID` (an event) or `cal ctx X Y`; `cal ctxpick LABEL`
            "ctx" => {
                let at = match (word(0).parse::<f32>(), word(1).parse::<f32>()) {
                    (Ok(x), Ok(y)) => Some((x, y)),
                    _ => id_of(self, word(0)).and_then(|id| self.cal.page.as_ref().and_then(|p| p.rect_of_event(&id))).map(|r| (r.cx(), r.cy())),
                };
                let Some((x, y)) = at else { return "error no such event on screen".into() };
                let a = self.cal.page.as_mut().unwrap().context(x, y);
                self.cal_act(cx, a);
                return format!("ok {}", self.cal.page.as_ref().unwrap().ctx_labels().join(" | "));
            }
            "ctxpick" => match self.cal.page.as_mut().unwrap().ctx_pick(arg) {
                Some(a) => a,
                None => return "error no such row in an open menu".into(),
            },
            "ctxclose" => { self.cal.page.as_mut().unwrap().close_ctx(); Act::Redraw }
            // `cal rsvp ID accepted|tentative|declined [note]`: as the details' buttons answer
            "rsvp" => match id_of(self, word(0)) {
                Some(id) => {
                    let st = word(1).to_string();
                    if !["accepted", "tentative", "declined"].contains(&st.as_str()) { return "usage: cal rsvp ID accepted|tentative|declined [note]".into(); }
                    let note = arg.splitn(3, ' ').nth(2).map(String::from);
                    let scope = if calendar::rid_of(&id).is_some() { 0 } else { 2 };
                    Act::Rsvp(id, st, note, scope)
                }
                None => return "error no such event".into(),
            },
            "dup" => match id_of(self, arg) { Some(id) => Act::Duplicate(id), None => return "error no such event".into() },
            "tasklist" => { let page = self.cal.page.as_mut().unwrap(); if let Some(i) = page.task_lists.iter().position(|l| l.0 == arg || l.1 == arg) { page.task_list = Some(page.task_lists[i].0.clone()); } else { page.task_list = None; } Act::Range }
            "task" => Act::NewTask(arg.to_string()),
            "done" => { let done = !self.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == arg).is_some_and(|t| t.done); Act::TaskDone(arg.to_string(), done) }
            _ => return "usage: cal open|state|events|view V|goto D|today|prev|next|select ID|click ID|edit ID|new S E T|title|location|notes|guest|allday|repeat|calendar|reminder|times|save|answer|cancel|delete|move|resize|task|done|more|import|subscribe|dialog|subref|subedit|unsub|demo allday|dense|large-import|waiting-import".into(),
        };
        self.cal_act(cx, act);
        cx.request_redraw_all();
        format!("ok {}", self.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::status::StatusKind;

    #[test]
    fn third_review_moving_hidden_time_preserves_start_clock_and_duration() {
        let calls = Arc::new(std::sync::Mutex::new(vec![]));
        let capture = calls.clone();
        let client = jmap::Client::fake("https://example.test", "primary", &[calendar::CAL], move |calls| {
            capture.lock().unwrap().push(calls[0][1]["update"]["e"].clone());
            Ok(vec![json!(["CalendarEvent/set", {"updated":{"e":null}}, "s"])])
        });
        let start = recurrence::parse_local("2026-12-12T09:30:00").unwrap();
        let to = start.date().succ_opt().unwrap().and_time(chrono::NaiveTime::MIN);
        let cals = [json!({"id":"c", "name":"Calendar"})];
        let event = json!({"id":"e", "title":"Imported", "start":"2026-12-12T09:30:00", "duration":"P1D",
            "showWithoutTime":true, "timeZone":"Europe/Istanbul", "calendarIds":{"c":true}});
        Shell::cal_run_live(&client, Op::Move { id:"e".into(), to, all_day:true, scope:2 }, &[event], &cals, &[], to.date(), &[]).unwrap();
        assert_eq!(*calls.lock().unwrap(), vec![json!({"start":"2026-12-13T09:30:00"})]);
    }

    #[test]
    fn third_review_duplicate_preserves_hidden_clock_zone_and_duration() {
        let calls = Arc::new(std::sync::Mutex::new(vec![]));
        let capture = calls.clone();
        let client = jmap::Client::fake("https://example.test", "primary", &[calendar::CAL], move |calls| {
            capture.lock().unwrap().push(calls[0][1]["create"]["e"].clone());
            Ok(vec![json!(["CalendarEvent/set", {"created":{"e":{"id":"copy"}}}, "s"])])
        });
        let cals = [json!({"id":"c", "name":"Calendar"})];
        for duration in ["P1D", "PT3H", "P1DT2H"] {
            let event = json!({"id":"e", "title":"Imported", "start":"2026-12-12T09:30:00", "duration":duration,
                "showWithoutTime":true, "timeZone":"Europe/Istanbul", "calendarIds":{"c":true}});
            let mut copy = Editor::duplicate(event, None, &cals, vec![]);
            run_save(&client, &copy.save_out().unwrap(), None, 2).unwrap();
            let calls = calls.lock().unwrap();
            let created = calls.last().unwrap();
            assert_eq!(created["duration"], duration);
            assert_eq!(created["start"], "2026-12-12T09:30:00");
            assert_eq!(created["timeZone"], "Europe/Istanbul");
            assert_eq!(created["showWithoutTime"], true);
        }
    }

    #[test]
    fn third_review_queued_recolour_can_revert_to_the_loaded_colour() {
        let event = json!({"id":"e", "start":"2026-12-12T09:00:00", "duration":"PT1H", "color":"#123456"});
        let server = std::sync::Mutex::new(event.clone());
        let writes = Arc::new(std::sync::Mutex::new(vec![]));
        let capture = writes.clone();
        let client = jmap::Client::fake("https://example.test", "primary", &[calendar::CAL], move |calls| {
            let mut server = server.lock().unwrap();
            match calls[0][0].as_str() {
                Some("CalendarEvent/get") => Ok(vec![json!(["CalendarEvent/get", {"list":[*server], "state":"state"}, "g"])]),
                Some("CalendarEvent/set") => {
                    server["color"] = calls[0][1]["update"]["e"]["color"].clone();
                    capture.lock().unwrap().push(server["color"].clone());
                    Ok(vec![json!(["CalendarEvent/set", {"updated":{"e":null}}, "s"])])
                }
                _ => Err("unexpected calendar request".into()),
            }
        });
        let date = recurrence::parse_local("2026-12-12T09:00:00").unwrap().date();
        // Both queued writes hold the same snapshot, before the first colour is acknowledged.
        for color in ["#654321", "#123456"] {
            let op = Op::EventColor("e".into(), Some(color.into()), 2);
            Shell::cal_run_live(&client, op, std::slice::from_ref(&event), &[], &[], date, &[]).unwrap();
        }
        assert_eq!(*writes.lock().unwrap(), vec![json!("#654321"), json!("#123456")]);
    }

    #[test]
    fn rereview_colour_write_skips_equal_values_and_never_splits_a_series() {
        let calls = Arc::new(std::sync::Mutex::new(vec![]));
        let capture = calls.clone();
        let event = json!({"id":"e", "uid":"series", "start":"2026-12-12T09:00:00", "duration":"PT1H", "color":"#123456",
            "recurrenceRules":[{"frequency":"weekly"}]});
        let loaded = event.clone();
        let client = jmap::Client::fake("https://example.test", "primary", &[calendar::CAL], move |calls| {
            match calls[0][0].as_str() {
                Some("CalendarEvent/get") => Ok(vec![json!(["CalendarEvent/get", {"list":[loaded], "state":"state"}, "g"])]),
                Some("CalendarEvent/set") => {
                    capture.lock().unwrap().push(calls.clone());
                    Ok(vec![json!(["CalendarEvent/set", {"updated":{"e":null}}, "s"])])
                }
                _ => Err("unexpected calendar request".into()),
            }
        });
        let date = recurrence::parse_local("2026-12-19T09:00:00").unwrap().date();
        let id = "e|2026-12-19T09:00:00";
        let run = |op| Shell::cal_run_live(&client, op, std::slice::from_ref(&event), &[], &[], date, &[]);
        run(Op::EventColor(id.into(), Some("#123456".into()), 2)).unwrap();
        assert!(calls.lock().unwrap().is_empty(), "equal colour should send no JMAP write");
        run(Op::EventColor(id.into(), Some("#123456".into()), 1)).unwrap();
        assert!(calls.lock().unwrap().is_empty(), "even a stale following action must skip a no-op");
        assert!(run(Op::EventColor(id.into(), Some("#654321".into()), 1)).is_err());
        assert!(calls.lock().unwrap().is_empty(), "a colour action must never start a split");
        run(Op::EventColor(id.into(), Some("#654321".into()), 0)).unwrap();
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][0][1]["update"]["e"], json!({"recurrenceOverrides":{"2026-12-19T09:00:00":{"color":"#654321"}}}));
        assert_eq!(calls[0][0][1]["sendSchedulingMessages"], false);
    }

    #[test]
    fn rereview_calendar_sync_honours_the_disabled_tasks_setting() {
        let _settings = crate::settings::CacheScope::new();
        crate::settings::set_pref("enableCalendarTasks", json!(false));
        let mut shell = Shell::new(true);
        shell.cal.page = Some(shell.cal_new_page());
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        let page = shell.cal.page.as_ref().unwrap();
        assert!(!page.tasks_enabled && page.view != View::Tasks);
        assert!(!shell.cal.prefs.as_ref().unwrap().tasks);
    }

    #[test]
    fn rereview_pointer_move_blocks_the_scope_rejected_by_the_generated_patch() {
        let client = Arc::new(jmap::Client::fake("https://example.test", "primary", &[calendar::CAL], |_| panic!("a blocked scope must send no JMAP request")));
        let me = cal_editor::me(&client);
        let start = recurrence::parse_local("2026-12-19T09:00:00").unwrap();
        let day = start.date();
        let master = json!({"id":"e", "uid":"series", "title":"Review", "start":"2026-12-12T09:00:00",
            "duration":"PT1H", "calendarIds":{"c":true}, "recurrenceRules":[{"frequency":"weekly"}],
            "participants":{"owner":{"email":me[0],"roles":{"owner":true}},
                "guest":{"email":"guest@example.test","roles":{"attendee":true},"participationStatus":"accepted"}}});
        let cals = vec![json!({"id":"c", "name":"Calendar"})];
        let id = "e|2026-12-19T09:00:00";
        let mut shell = Shell::new(true);
        shell.session = Session::Live { client: client.clone() };
        shell.cal.events = Arc::new(vec![master.clone()]);
        shell.cal.cals = cals.clone();
        let mut page = Page::new(day, day.and_hms_opt(10, 0, 0).unwrap());
        page.set_view(View::Day);
        page.cals = vec![CalInfo { id:"c".into(), name:"Calendar".into(), color:[12,34,56], shown:true, writable:true, group:Group::Mine, tasks:false }];
        shell.cal.page = Some(page);
        let job = Arc::new(CalExpansion { events:shell.cal.events.clone(), people:Arc::new(vec![]), prefs:calendar::cal_prefs(),
            from:day, to:day.succ_opt().unwrap(), hidden:HashSet::new(), query:String::new(), view:View::Day, fmt:Default::default(),
            today:day, cals:cals.clone(), subs:vec![], tasks_enabled:false, task_list: None });
        let rows = job.build();
        shell.cal_expanded(job, rows);
        let page = shell.cal.page.as_mut().unwrap();
        let mut bmp = mdshared_text::Bitmap::new(1200, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let cols = crate::ui::metrics::Colours::new(false);
        page.draw(&mut painter, &cols, Rect::new(0.0, 40.0, 260.0, 760.0), Rect::new(260.0, 40.0, 940.0, 760.0),
            Rect::new(0.0, 0.0, 1200.0, 800.0), &crate::ui::metrics::Metrics::DEFAULT, false);
        let block = page.rect_of_event(id).unwrap();
        page.press(block.cx(), block.cy(), 1);
        let y = block.cy() + block.h;
        page.pointer_move(block.cx(), y);
        page.release(block.cx(), y);
        assert!(page.has_ask());
        assert!(matches!(page.answer(0), Act::Redraw), "This event was offered for a series-only scheduling patch");
        let Act::Move(id, to, all_day, 2) = page.answer(2) else { panic!("All events should be available") };
        let problem = Shell::cal_run_live(&client, Op::Move { id, to, all_day, scope:0 }, &[master], &cals, &[], day, &me).unwrap_err();
        assert!(problem.contains("apply to the series"), "{problem}");
    }

    #[test]
    fn pr41_duplicate_after_save_uses_the_submitted_event_before_reload() {
        let mut shell = Shell::new(true);
        let old = json!({"id":"e", "title":"Stale", "start":"2026-12-12T09:00:00", "duration":"PT1H", "calendarIds":{"c":true}});
        let cals = vec![json!({"id":"c", "name":"Calendar"})];
        shell.cal.events = Arc::new(vec![old.clone()]);
        let mut ed = Editor::edit(old, "e".into(), None, &cals, vec![]);
        ed.set_title("Acknowledged");
        ed.set_notes("Saved note");
        let out = ed.save_out().unwrap();
        let from_cache = shell.cal_duplicate_source("e", None).unwrap().0;
        let from_save = shell.cal_duplicate_source("e", Some(&out)).unwrap().0;
        assert_eq!(from_cache["title"], "Stale");
        assert_eq!(from_save["title"], "Acknowledged");
        assert_eq!(from_save["description"], "Saved note");
    }

    #[test]
    fn pr41_occurrence_guests_do_not_leak_into_a_series_edit() {
        let rid = "2026-12-19T09:00:00";
        let master = json!({"id":"e", "uid":"series", "title":"Review", "start":"2026-12-12T09:00:00",
            "duration":"PT1H", "timeZone":"UTC", "calendarIds":{"c":true},
            "recurrenceRules":[{"frequency":"weekly"}], "organizerCalendarAddress":"mailto:me@example.test",
            "participants":{"org":{"email":"me@example.test", "roles":{"owner":true}},
                "guest":{"email":"series@example.test", "roles":{"attendee":true}, "participationStatus":"accepted"}},
            "recurrenceOverrides":{(rid):{"participants/extra":{"email":"once@example.test", "roles":{"attendee":true}}}}});
        let (start, end, _) = cal_editor::occurrence_of(&master, Some(rid));
        let merged = Shell::cal_merged(&master, Some(rid));
        let me = vec!["me@example.test".into()];
        let mut ed = Editor::edit(merged, format!("e|{rid}"), Some((rid.into(), start, end)), &[], me.clone());
        assert!(ed.form().attendees.iter().any(|p| p.email == "once@example.test"));
        ed.set_title("Renamed");
        let out = ed.save_out().unwrap();
        let (data, _) = cal_editor::build_data(&out.form, out.event.as_ref(), Some((start, end)));
        let (steps, _) = plan_save(&master, rid, &data, 2, Some(start), &me);
        let mut saved = master.clone();
        let Step::Update(_, patch) = &steps[0] else { panic!("expected a series update") };
        apply_patch(&mut saved, patch);
        assert_eq!(saved["participants"], master["participants"]);
        assert_eq!(saved["recurrenceOverrides"][rid], master["recurrenceOverrides"][rid]);
        let (split, _) = cal_editor::following_series(&master, rid, &data, &me);
        assert!(cal_editor::attendees_of(&Value::Object(split)).iter().all(|p| p.email != "once@example.test"));

        ed.set_range(start + chrono::Duration::hours(1), end + chrono::Duration::hours(1));
        ed.add_guest_text("new@example.test").unwrap();
        let out = ed.save_out().unwrap();
        let (data, _) = cal_editor::build_data(&out.form, out.event.as_ref(), Some((start, end)));
        let patch = cal_editor::scoped_series_update(&master, rid, start, &data, &me);
        apply_patch(&mut saved, &patch);
        assert_eq!(saved["participants"]["guest"]["participationStatus"], "needs-action");
        let attendees = cal_editor::attendees_of(&saved);
        assert!(attendees.iter().any(|p| p.email == "new@example.test"));
        assert!(attendees.iter().all(|p| p.email != "once@example.test"));
    }

    #[test]
    fn pr41_task_colour_survives_calendar_expansion() {
        let day = recurrence::parse_local("2026-12-12T09:00:00").unwrap().date();
        let task = json!({"@type":"Task", "id":"t", "calendarIds":{"c":true}, "title":"Task",
            "due":"2026-12-12T09:00:00", "color":"#123456"});
        let mut shell = Shell::new(true);
        let cals = vec![json!({"id":"c", "name":"Calendar"})];
        let prefs = calendar::CalPrefs { tasks: true, tasks_on_calendar: true, ..calendar::cal_prefs() };
        shell.cal.events = Arc::new(vec![task]);
        let result = CalExpansion { events: shell.cal.events, people: Arc::new(vec![]), prefs, from: day,
            to: day.succ_opt().unwrap(), hidden: HashSet::new(), query: String::new(), view: View::Day,
            fmt: Default::default(), today: day, cals, subs: vec![], tasks_enabled: true, task_list: None }.build();
        assert_eq!(result.ev_colors.get("task:t"), Some(&[0x12, 0x34, 0x56]));
    }

    fn fixture_client(name: &str, password: &str) -> jmap::Client {
        crate::live_stalwart::connect(name, password)
    }

    #[test]
    #[ignore = "uses the local Stalwart fixture"]
    fn live_calendar_large_import_and_following() {
        use std::fmt::Write;
        let alice = fixture_client("alice@barbican.test", "alice-pw-1234");
        let bob = fixture_client("bob@barbican.test", "bob-pw-1234");
        let counts = |c: &jmap::Client| {
            let calendars = calendar::fetch_all(c).expect("fixture counts");
            (calendars.cals.len(), calendars.events.len())
        };
        let before = (counts(&alice), counts(&bob));
        let tag = format!("calendar-round3-{}", chrono::Utc::now().timestamp_micros());
        let mut ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//example.org//Calendar fixture//EN\r\n".to_string();
        for i in 0..1999 {
            write!(ics, "BEGIN:VEVENT\r\nUID:{tag}-{i}\r\nSUMMARY:Fixture {i}\r\nDTSTAMP:20261204T000000Z\r\nDTSTART:20400105T090000Z\r\nDURATION:PT1H\r\nEND:VEVENT\r\n").unwrap();
        }
        let uid = format!("{tag}-weekly");
        write!(ics, "BEGIN:VEVENT\r\nUID:{uid}\r\nSUMMARY:Weekly fixture\r\nDTSTAMP:20261204T000000Z\r\nDTSTART:20400207T090000Z\r\nDURATION:PT1H\r\nRRULE:FREQ=WEEKLY\r\nEXDATE:20400221T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").unwrap();
        let bytes = cal_extra::url_fixture::fetch(cal_extra::url_fixture::calendar(ics.as_bytes())).expect("fetch the large fixture");
        let list = parse_import(Some(&alice), bytes).expect("parse the 2,000-event file");
        assert_eq!(list.len(), 2000);
        let acc = alice.account_for(calendar::CAL);
        let made = alice.call(json!([["Calendar/set", {"accountId":acc,"create":{"fixture":{"name":tag}}}, "c"]])).expect("create disposable calendar");
        let target = made[0][1]["created"]["fixture"]["id"].as_str().expect("disposable calendar ID");
        let fixture_items = |loaded: &calendar::Loaded| loaded.events.iter().filter(|e| e["calendarIds"][target] == true).count();
        let result = (|| -> Result<_, String> {
            let imported = cal_extra::import_events(&alice, target, list, true)?;
            if imported.created != 2000 || !imported.failed.is_empty() { return Err(cal_extra::import_summary(&imported)); }
            let loaded = calendar::fetch_all(&alice)?;
            let weekly = loaded.events.iter().find(|e| e["uid"] == uid).ok_or("Missing imported weekly event")?;
            let weekly_id = weekly["id"].as_str().ok_or("Missing weekly event ID")?;
            let rid = "2040-02-14T09:00:00";
            let start = recurrence::parse_local(rid).unwrap();
            let end = start + chrono::Duration::hours(1);
            let me = vec!["alice@barbican.test".into()];
            let mut editor = crate::ui::calendar_editor::Editor::edit(weekly.clone(), format!("{weekly_id}|{rid}"),
                Some((rid.into(), start, end)), &loaded.cals, me.clone());
            let repeat = editor.form().repeat;
            editor.set_title("Weekly fixture following");
            let (data, _) = cal_editor::build_data(&editor.form(), Some(weekly), Some((start, end)));
            cal_editor::save_scoped(&alice, weekly, rid, &data, false, 1, Some(start), &me)?;
            let after_split = calendar::fetch_all(&alice)?;
            Ok((repeat, fixture_items(&loaded), after_split))
        })();
        let cleaned = alice.call(json!([["Calendar/set", {"accountId":acc,"destroy":[target],"onDestroyRemoveEvents":true}, "d"]]));
        let after = (counts(&alice), counts(&bob));
        eprintln!("Calendar/event counts (alice, bob): {before:?} before, {after:?} after");
        assert!(cleaned.expect("cleanup reply")[0][1]["destroyed"].as_array().is_some_and(|ids| ids.contains(&json!(target))));
        assert_eq!(after, before);
        let (repeat, imported_count, after_split) = result.expect("import and split through the calendar editor");
        assert_eq!(repeat, 2, "the live editor reads Weekly");
        assert_eq!(imported_count, 2000);
        assert_eq!(fixture_items(&after_split), 2001);
        let former = after_split.events.iter().find(|e| e["uid"] == uid).unwrap();
        let next = after_split.events.iter().find(|e| e["calendarIds"][target] == true && e["title"] == "Weekly fixture following").unwrap();
        assert_eq!(former["recurrenceRule"]["until"], "2040-02-14T08:59:59");
        assert_eq!(next["recurrenceRule"]["frequency"], "weekly");
        assert_eq!(next["start"], "2040-02-14T09:00:00");
        assert!(former["recurrenceOverrides"]["2040-02-21T09:00:00"].is_null());
        assert_eq!(next["recurrenceOverrides"]["2040-02-21T09:00:00"]["excluded"], true);
        let from = recurrence::parse_local("2040-02-14T00:00:00").unwrap();
        let to = recurrence::parse_local("2040-02-29T00:00:00").unwrap();
        let starts: Vec<_> = recurrence::occurrences(next, from, to).into_iter().map(|o| recurrence::fmt_local(o.start)).collect();
        assert_eq!(starts, ["2040-02-14T09:00:00", "2040-02-28T09:00:00"]);
        eprintln!("Imported 2,000 events. This and following carried the future EXDATE into the successor, and that week stayed cancelled.");
    }

    /// Uses the loopback HTTP fixture through the guard, then Stalwart's own parse and import.
    #[test]
    #[ignore = "uses the local Stalwart fixture"]
    fn live_calendar_url_import() {
        let alice = fixture_client("alice@barbican.test", "alice-pw-1234");
        let bob = fixture_client("bob@barbican.test", "bob-pw-1234");
        let counts = |c: &jmap::Client| {
            let calendars = calendar::fetch_all(c).expect("fixture counts");
            (calendars.cals.len(), calendars.events.len())
        };
        let before = (counts(&alice), counts(&bob));
        let subscriptions = cal_extra::subscriptions(&alice);
        let tag = format!("calendar-url-{}", chrono::Utc::now().timestamp_micros());
        let bob_mail = || bob.query_all("Email/query", &bob.account, json!({})).expect("bob's messages");
        let tagged_mail = || bob.query_all("Email/query", &bob.account, json!({"filter":{"subject":tag}})).expect("bob's scheduling messages");
        let bob_before = bob_mail();
        assert!(tagged_mail().is_empty());
        let added = format!("BEGIN:VEVENT\r\nUID:{tag}-attendees\r\nSUMMARY:{tag} attendee import\r\nDTSTAMP:20261204T000000Z\r\nDTSTART:20300612T090000Z\r\nDURATION:PT1H\r\nORGANIZER:mailto:alice@barbican.test\r\nATTENDEE;RSVP=TRUE:mailto:bob@barbican.test\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:{tag}-leap\r\nSUMMARY:Leap-day series\r\nDTSTAMP:20261204T000000Z\r\nDTSTART;VALUE=DATE:20400229\r\nDURATION:P1D\r\nRRULE:FREQ=YEARLY;INTERVAL=65535\r\nEND:VEVENT\r\nEND:VCALENDAR");
        let ics = include_str!("../../../docs/mockups/assets/team-offsite.ics").replace("UID:offsite-", &format!("UID:{tag}-")).replace("END:VCALENDAR", &added);
        let bytes = cal_extra::url_fixture::fetch(cal_extra::url_fixture::calendar(ics.as_bytes())).expect("guarded URL fetch");
        let events = parse_import(Some(&alice), bytes).expect("the server parsed the download");
        assert_eq!(events.len(), 6);

        let acc = alice.account_for(calendar::CAL);
        let made = alice.call(json!([["Calendar/set", {"accountId": acc, "create": {"fixture": {"name": tag}}}, "c"]])).expect("create disposable calendar");
        let target = made[0][1]["created"]["fixture"]["id"].as_str().expect("disposable calendar id");
        let imported = cal_extra::import_events(&alice, target, events, true);
        let after_import = calendar::fetch_all(&alice);
        let cleanup = alice.call(json!([["Calendar/set", {"accountId": acc, "destroy": [target], "onDestroyRemoveEvents": true}, "d"]]));
        std::thread::sleep(std::time::Duration::from_secs(2));
        let unexpected_mail = tagged_mail();
        if !unexpected_mail.is_empty() {
            bob.call(json!([["Email/set", {"accountId": bob.account, "destroy": unexpected_mail}, "cleanup"]])).expect("clean up this run's scheduling mail");
        }
        let bob_after = bob_mail();
        let after = (counts(&alice), counts(&bob));
        eprintln!("Calendar/event counts (alice, bob): {before:?} before, {after:?} after");
        assert!(cleanup.expect("remove disposable calendar")[0][1]["destroyed"].as_array().is_some_and(|ids| ids.contains(&json!(target))));
        assert_eq!(before, after);
        assert_eq!(cal_extra::subscriptions(&alice), subscriptions);
        assert_eq!(bob_before.len(), bob_after.len());
        assert!(unexpected_mail.is_empty(), "Bob received scheduling mail from this import");
        let imported = imported.expect("import into the selected calendar");
        assert_eq!((imported.created, imported.linked, imported.skipped), (6, 0, 0));
        assert!(imported.failed.is_empty());
        let state = after_import.expect("read back before cleanup");
        assert_eq!(state.cals.len(), before.0.0 + 1);
        assert_eq!(state.events.len(), before.0.1 + 6);
        assert!(state.cals.iter().any(|c| c["id"] == target && c["name"] == tag));
        let imported: Vec<_> = state.events.into_iter().filter(|e| e["calendarIds"][target] == true && e["uid"].as_str().is_some_and(|u| u.starts_with(&tag))).collect();
        assert_eq!(imported.len(), 6);
        let meeting = imported.iter().find(|e| e["uid"] == format!("{tag}-attendees")).unwrap();
        assert!(meeting["participants"].to_string().contains("bob@barbican.test"));
        let leap = imported.iter().find(|e| e["uid"] == format!("{tag}-leap")).unwrap();
        assert_eq!(recurrence::rules(leap).first().map(|r| &r["interval"]), Some(&json!(65535)));
        let date = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let mut prefs = calendar::cal_prefs_of(&settings::Settings::with_prefs(Default::default()));
        prefs.view_mode = "week".into();
        let today = date("2040-02-29");
        let mut page = Page::new(today, today.and_hms_opt(10, 0, 0).unwrap());
        page.apply_prefs(&prefs, false);
        let mut image = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut image, &mut gfx, 1.0);
        let colours = crate::ui::metrics::Colours::new(false);
        for (day, count) in [(today, 1), (date("2041-02-28"), 0)] {
            page.goto(day);
            let (from, to) = page.range();
            page.occs = calendar::expand(&imported, &[], &prefs, from, to);
            assert_eq!(page.occs.len(), count);
            page.draw(&mut painter, &colours, Rect::new(0.0, 40.0, 280.0, 760.0), Rect::new(280.0, 40.0, 1000.0, 760.0),
                Rect::new(0.0, 0.0, 1280.0, 800.0), &crate::ui::metrics::Metrics::DEFAULT, false);
        }
        eprintln!("Verified 6 imported events, leap-day expansion and no scheduling mail. Bob mail count: {} before and after.", bob_after.len());
    }

    /// Against the local Stalwart (alice and bob): the paths the calendar hookups call, on events
    /// of its own only (uids `v31cal-<stamp>-…`), all removed at the end. Sends nothing outside
    /// @barbican.test. `cargo test live_calhook -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_calhook() {
        let alice = Arc::new(fixture_client("alice@barbican.test", "alice-pw-1234"));
        let bob = Arc::new(fixture_client("bob@barbican.test", "bob-pw-1234"));
        let stamp = chrono::Utc::now().timestamp_millis();
        let tag = format!("v31cal-{stamp}-");
        let mine = |c: &jmap::Client| -> Vec<Value> { calendar::fetch_all(c).unwrap().events.into_iter().filter(|e| e["uid"].as_str().is_some_and(|u| u.starts_with(&tag))).collect() };
        let clean = |c: &jmap::Client| { for e in mine(c) { let _ = cal_editor::destroy(c, e["id"].as_str().unwrap(), false); } };
        let default_cal = |c: &jmap::Client| { let l = calendar::fetch_all(c).unwrap(); l.cals.iter().find(|x| x["isDefault"] == true).or(l.cals.first()).and_then(|x| x["id"].as_str()).unwrap().to_string() };
        let mut failures: Vec<String> = vec![];
        let mut check = |ok: bool, what: &str| { eprintln!("{} {what}", if ok { "PASS" } else { "FAIL" }); if !ok { failures.push(what.to_string()); } };

        // G-004: import the fixture, the file's reminders kept, then again (all there already),
        // then fresh uids without the reminders
        let ics = include_str!("../../../docs/mockups/assets/team-offsite.ics");
        let target = default_cal(&alice);
        let list = cal_extra::parse_ics(&alice, ics.replace("UID:offsite-", &format!("UID:{tag}a-")).into_bytes()).expect("the server reads the file");
        check(list.len() == 4, &format!("import: the server read {} events", list.len()));
        check(cal_extra::alerts_note(&list) == "2 events in this file have their own reminders.", "import: two events carry reminders");
        let r = cal_extra::import_events(&alice, &target, list.clone(), true).expect("import");
        eprintln!("  {}", cal_extra::import_summary(&r));
        check(r.created == 4 && r.failed.is_empty(), "import: four created");
        let got = mine(&alice);
        check(got.len() == 4 && got.iter().filter(|e| cal_extra::has_alerts(e)).count() == 2, "import: reminders kept on the two");
        let r = cal_extra::import_events(&alice, &target, list, true).expect("import again");
        check(r.created == 0 && r.skipped == 4, &format!("import again: {}", cal_extra::import_summary(&r)));
        clean(&alice);
        let list = cal_extra::parse_ics(&alice, ics.replace("UID:offsite-", &format!("UID:{tag}b-")).into_bytes()).unwrap();
        cal_extra::import_events(&alice, &target, list, false).expect("import without reminders");
        let got = mine(&alice);
        check(got.len() == 4 && got.iter().all(|e| !cal_extra::has_alerts(e)), "import: reminders dropped when unticked");
        clean(&alice);

        // G-102: an edge drag's resize, saved as the editor saves
        let acc = alice.account_for(calendar::CAL);
        let tz = crate::platform::local_tz();
        let id = cal_editor::create(&alice, &acc, json!({"@type": "Event", "uid": format!("{tag}resize"), "title": "Resize probe", "start": "2030-06-11T10:00:00", "duration": "PT1H",
            "timeZone": tz, "calendarIds": {calendar::server_ref(&alice, &target).1: true}}), false).expect("event");
        let l = calendar::fetch_all(&alice).unwrap();
        let ev = l.events.iter().find(|e| e["id"] == id.as_str()).cloned().expect("read back");
        let at = |h: u32, m: u32| chrono::NaiveDate::from_ymd_opt(2030, 6, 11).unwrap().and_hms_opt(h, m, 0).unwrap();
        let out = Editor::resize_occurrence(&ev, ev["id"].as_str().unwrap(), at(10, 0), at(11, 30), &l.cals, &["alice@barbican.test".into()]);
        run_save(&alice, &out, Some(&ev), 2).expect("resized");
        let back = calendar::fetch_all(&alice).unwrap().events.into_iter().find(|e| e["id"] == id.as_str()).unwrap();
        check(back["duration"] == "PT1H30M" && back["start"] == "2030-06-11T10:00:00", &format!("resize: now {} for {}", back["start"], back["duration"]));
        clean(&alice);

        // G-002: a cancellation from the organiser (alice) removes bob's copy, telling nobody
        let bacc = bob.account_for(calendar::CAL);
        let bcal = calendar::server_ref(&bob, &default_cal(&bob)).1;
        let uid = format!("{tag}cancel");
        let people = json!({"a": {"@type": "Participant", "name": "Alice", "email": "alice@barbican.test", "calendarAddress": "mailto:alice@barbican.test", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
            "b": {"@type": "Participant", "name": "Bob", "email": "bob@barbican.test", "calendarAddress": "mailto:bob@barbican.test", "roles": {"attendee": true}, "participationStatus": "needs-action"}});
        let made = cal_editor::create(&bob, &bacc, json!({"@type": "Event", "uid": uid, "title": "Cancel probe", "start": "2030-06-12T10:00:00", "duration": "PT1H", "timeZone": tz,
            "calendarIds": {bcal.clone(): true}, "participants": people, "organizerCalendarAddress": "mailto:alice@barbican.test"}), false);
        eprintln!("  bob's copy: {made:?}");
        let cancel = json!({"uid": uid, "title": "Cancel probe", "start": "2030-06-12T10:00:00", "sequence": 1, "method": "cancel"});
        let wrong = crate::invite::remove_cancelled(&bob, &cancel, Some("mallory@barbican.test"));
        check(wrong.is_err() && !mine(&bob).is_empty(), &format!("cancel: not from the organiser is refused ({wrong:?})"));
        let r = crate::invite::remove_cancelled(&bob, &cancel, Some("alice@barbican.test"));
        check(r.is_ok() && mine(&bob).is_empty(), &format!("cancel: removed from bob's calendar ({r:?})"));
        let again = crate::invite::remove_cancelled(&bob, &cancel, Some("alice@barbican.test"));
        check(again.as_ref().err().map(String::as_str) == Some(crate::invite::ERR_GONE), &format!("cancel: a second removal says it is gone ({again:?})"));
        clean(&bob);

        // G-001: bob proposes another time for alice's meeting; alice applies it
        let uid = format!("{tag}counter");
        cal_editor::create(&alice, &acc, json!({"@type": "Event", "uid": uid, "title": "Counter probe", "start": "2030-06-13T10:00:00", "duration": "PT1H", "timeZone": tz,
            "calendarIds": {calendar::server_ref(&alice, &target).1: true}, "participants": people}), false).expect("alice's meeting");
        // a proposal that also renames the meeting: only its time is taken
        let counter = json!({"uid": uid, "title": "Renamed by the proposal", "start": "2030-06-13T14:00:00", "duration": "PT1H", "timeZone": tz, "participants": people});
        let forged = crate::invite::apply_proposal(&alice, &counter, Some("alice@barbican.test"), &["alice@barbican.test".into()], &tz);
        check(forged.is_err() && mine(&alice).first().is_some_and(|e| e["start"] == "2030-06-13T10:00:00"), &format!("counter: From the organiser's own address is refused ({forged:?})"));
        let r = crate::invite::apply_proposal(&alice, &counter, Some("bob@barbican.test"), &["alice@barbican.test".into()], &tz);
        let back = mine(&alice);
        check(r.is_ok() && back.first().is_some_and(|e| e["start"] == "2030-06-13T14:00:00" && e["title"] == "Counter probe"),
            &format!("counter: the time applied, the title not ({r:?}): {:?} {:?}", back.first().map(|e| e["start"].clone()), back.first().map(|e| e["title"].clone())));
        let r = crate::invite::apply_proposal(&alice, &counter, Some("bob@barbican.test"), &["alice@barbican.test".into()], &tz);
        check(r.is_err(), &format!("counter: applying again has nothing to change ({r:?})"));
        clean(&alice);
        clean(&bob);

        // G-006: local and LAN feeds are refused before anything is made or fetched
        let cals_before = calendar::fetch_all(&alice).unwrap().cals.len();
        let local = format!("{}/feed.ics", alice.base);
        let webcal = local.replacen("http:", "webcal:", 1);
        for feed in [webcal.as_str(), "http://localhost/feed.ics", "https://192.168.1.3/cal.ics", "webcals://printer.local/x.ics"] {
            let r = cal_extra::save_subscription(&alice, "", feed, "Guard probe", "#3b82f6", 60);
            check(r.is_err(), &format!("webcal: {feed} refused ({r:?})"));
        }
        let sub = json!({"url": local, "calendarId": target});
        let r = cal_extra::refresh_feed(&alice, &sub);
        check(r.is_err(), &format!("webcal: a stored local feed is refused on refresh too ({r:?})"));
        check(calendar::fetch_all(&alice).unwrap().cals.len() == cals_before, "webcal: no calendar was made");

        // G-100: bob's reminders ring while alice is the session (bob's own runner)
        let now = chrono::Utc::now().timestamp_millis();
        let start = chrono::Local::now().naive_local() + chrono::Duration::minutes(10);
        cal_editor::create(&bob, &bacc, json!({"@type": "Event", "uid": format!("{tag}remind"), "title": "Reminder probe", "start": start.format("%Y-%m-%dT%H:%M:00").to_string(), "duration": "PT30M",
            "timeZone": tz, "calendarIds": {bcal: true}, "alerts": {"r1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT11M"}, "action": "display"}}}), false).expect("bob's event");
        let mut runner = crate::reminders::Runner::start(&bob).expect("bob has calendars");
        let job = runner.fetch_job(now, true);
        let res = crate::reminders::fetch_events(&bob, job.from, job.now, job.far_due);
        check(runner.fetched(job, res, now), "reminders: bob's events read");
        let tick = runner.tick(chrono::Utc::now().timestamp_millis(), true, true);
        let rang = tick.show.iter().chain(tick.missed.iter()).any(|d| d.title == "Reminder probe");
        check(rang, &format!("reminders: bob's reminder rings ({} shown, {} missed)", tick.show.len(), tick.missed.len()));
        clean(&bob);
        // the applied proposal went to bob (@barbican.test) as an update: Stalwart adds it to his
        // calendar and his Inbox a moment later; both go too
        std::thread::sleep(std::time::Duration::from_secs(3));
        clean(&bob);
        let r = bob.call(json!([["Email/query", {"accountId": bob.account, "filter": {"subject": "Counter probe"}}, "q"]])).unwrap();
        let ids: Vec<Value> = r[0][1]["ids"].as_array().cloned().unwrap_or_default();
        if !ids.is_empty() { let _ = bob.call(json!([["Email/set", {"accountId": bob.account, "destroy": ids}, "d"]])); }
        eprintln!("  removed {} update mail(s) of the test from bob's Inbox", ids.len());
        check(mine(&alice).is_empty() && mine(&bob).is_empty(), "clean: nothing of the test is left");
        assert!(failures.is_empty(), "{failures:?}");
    }

    fn task_tick_shell() -> Shell {
        let mut shell = Shell::new(true);
        shell.cal_reset();
        shell.session = Session::Demo { account: 0 };
        shell.cal.page = Some(shell.cal_new_page());
        shell.cal.cals = vec![json!({"id": "tasks", "name": "Tasks", "_tasks": true,
            "myRights": {"mayWriteAll": true, "mayWriteOwn": true, "mayAddItems": true}})];
        shell.cal.events = Arc::new([("a", "in-process"), ("b", "needs-action"), ("c", "needs-action")]
            .into_iter().map(|(id, progress)| json!({"id": id, "@type": "Task", "title": id,
                "calendarIds": {"tasks": true}, "progress": progress})).collect());
        shell.cal.loaded = true;
        shell.cal_sync();
        shell
    }

    fn review_series() -> Value {
        json!({"id": "a", "@type": "Task", "title": "Series", "calendarIds": {"tasks": true},
            "progress": "needs-action", "start": "2026-12-12T09:00:00", "due": "2026-12-12T09:00:00",
            "recurrenceRules": [{"frequency": "daily", "count": 2}]})
    }

    const FIRST_RID: &str = "2026-12-12T09:00:00";
    const NEXT_RID: &str = "2026-12-13T09:00:00";

    struct TaskServer {
        shell: Shell,
        client: Arc<jmap::Client>,
        remote: Arc<std::sync::Mutex<Vec<Value>>>,
        calls: Arc<std::sync::Mutex<Vec<(String, String, Value)>>>,
        results: std::sync::mpsc::Receiver<TaskBatchCompletion>,
    }

    impl TaskServer {
        fn new(name: &str, refused: Option<&'static str>) -> Self {
            let mut shell = task_tick_shell();
            let mut fixture = shell.cal.events.as_ref().clone();
            fixture[0] = review_series();
            let remote = Arc::new(std::sync::Mutex::new(fixture));
            let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
            let client = Arc::new(jmap::Client::fake(&format!("https://{name}.example.test"), "account", &[calendar::CAL], {
                let (remote, calls) = (remote.clone(), calls.clone());
                move |calls_in| {
                    let call = &calls_in[0];
                    let mut records = remote.lock().unwrap();
                    let body = match call[0].as_str().unwrap() {
                        "CalendarEvent/get" if call[1]["ids"].is_array() => {
                            let id = call[1]["ids"][0].as_str().unwrap();
                            calls.lock().unwrap().push(("get".into(), id.into(), Value::Null));
                            json!({"state":"fixture-state", "list":records.iter().filter(|e| e["id"] == id).collect::<Vec<_>>()})
                        }
                        "CalendarEvent/set" => {
                            let (id, patch) = call[1]["update"].as_object().unwrap().iter().next().unwrap();
                            calls.lock().unwrap().push(("set".into(), id.clone(), patch.clone()));
                            if refused == Some(id) {
                                json!({"notUpdated":{id: {"type":"forbidden"}}})
                            } else {
                                apply_patch(records.iter_mut().find(|e| e["id"] == *id).unwrap(), patch.as_object().unwrap());
                                json!({"updated": {id: null}})
                            }
                        }
                        _ => return Err("No full reload in this fixture.".into()),
                    };
                    Ok(vec![json!([call[0], body, call[2]])])
                }
            }));
            shell.session = Session::Live { client: client.clone() };
            let (sink, results) = std::sync::mpsc::channel();
            shell.cal.task_results = Some(sink);
            shell.cal.events = Arc::new(remote.lock().unwrap().clone());
            shell.cal.page.as_mut().unwrap().goto(chrono::NaiveDate::from_ymd_opt(2026, 12, 12).unwrap());
            shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
            shell.cal_sync();
            Self { shell, client, remote, calls, results }
        }

        fn page(&mut self) -> &mut Page { self.shell.cal.page.as_mut().unwrap() }

        fn press_release(&mut self, rect: Rect) -> Act {
            let (x, y) = (rect.cx(), rect.cy());
            let press = self.page().press(x, y, 1);
            self.dispatch(press);
            self.page().release(x, y)
        }

        fn dispatch(&mut self, act: Act) {
            match act {
                Act::Seq(actions) => { for a in actions { self.dispatch(a); } }
                act => self.shell.cal_task_act(act, Instant::now()),
            }
        }

        fn circle(&mut self, id: &str) {
            self.page().draw_for_test();
            let rect = self.page().task_rect_for_test(id, true);
            let act = self.press_release(rect);
            self.dispatch(act);
        }

        fn panel(&mut self) {
            self.page().draw_for_test();
            let row = self.page().task_rect_for_test("a", false);
            let act = self.press_release(row);
            self.dispatch(act);
            self.page().draw_for_test();
        }

        fn editor_done(&mut self) -> Act {
            let rect = self.page().task_panel.as_ref().unwrap().done_rect_for_test();
            self.press_release(rect)
        }

        fn menu_done(&mut self) -> Act {
            self.page().draw_for_test();
            let row = self.page().task_rect_for_test("a", false);
            self.page().context(row.cx(), row.cy());
            self.page().draw_for_test();
            let item = self.page().task_menu_done_rect_for_test();
            self.press_release(item)
        }

        fn refresh(&mut self) {
            let current = cal_editor::read_event(&self.client, "a").unwrap();
            Arc::make_mut(&mut self.shell.cal.events)[0] = current;
            self.shell.cal_sync();
        }

        fn remote_finishes_first(&self) {
            self.remote.lock().unwrap()[0]["recurrenceOverrides"] = json!({FIRST_RID: {"progress": "completed"}});
        }

        fn fence(&self) {
            let (done, received) = std::sync::mpsc::channel();
            writeq::global().push(&writeq::key(&self.client), writeq::Write::new(|| Ok(()), move |r| { let _ = done.send(r); }));
            received.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        }

        fn block_lane(&self) -> std::sync::mpsc::Sender<()> {
            let (release, gate) = std::sync::mpsc::channel();
            let (entered, started) = std::sync::mpsc::channel();
            writeq::global().push(&writeq::key(&self.client), writeq::Write::new(move || {
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())
            }, |_| {}));
            started.recv_timeout(Duration::from_secs(2)).unwrap();
            release
        }

        fn land(&mut self) {
            let completion = self.results.recv_timeout(Duration::from_secs(5)).unwrap();
            self.shell.cal_task_batch_landed(completion);
        }

        fn counts(&self) -> (usize, usize) {
            let calls = self.calls.lock().unwrap();
            let gets = calls.iter().filter(|(method, _, _)| method == "get").count();
            (gets, calls.len() - gets)
        }
    }

    #[test]
    fn rereview_1_a_grid_tick_preserves_the_other_waiting_occurrence() {
        let mut t = TaskServer::new("grid-occurrence", None);
        t.circle("a");
        t.page().set_view(View::Month);
        t.shell.cal_expand();
        t.circle(&format!("task:a|{NEXT_RID}"));
        t.fence();
        t.shell.cal_flush_task_ticks_now();
        t.fence();
        assert_eq!(t.counts(), (2, 2));
        let calls = t.calls.lock().unwrap();
        assert!(calls[1].2.to_string().contains(NEXT_RID));
        assert!(calls[3].2.to_string().contains(FIRST_RID));
    }

    #[test]
    fn rereview_2_after_refresh_the_next_circle_can_queue_its_own_occurrence() {
        let mut t = TaskServer::new("next-occurrence", None);
        t.circle("a");
        t.remote_finishes_first();
        t.refresh();
        t.circle("a");
        t.shell.cal_flush_task_ticks_now();
        t.fence();
        assert_eq!(t.counts(), (3, 1));
        assert_eq!(t.remote.lock().unwrap()[0]["recurrenceOverrides"][NEXT_RID]["progress"], "completed");
    }

    #[test]
    fn rereview_3_pointer_completion_never_redirects_to_a_newer_occurrence() {
        for editor in [false, true] {
            let mut t = TaskServer::new(if editor { "editor-target" } else { "menu-target" }, None);
            let act = if editor { t.panel(); t.editor_done() } else { t.menu_done() };
            t.remote_finishes_first();
            t.dispatch(act);
            t.fence();
            assert_eq!(t.counts(), (1, 0), "editor={editor}");
        }
    }

    #[test]
    fn rereview_3_editor_completion_does_not_enqueue_a_second_write_while_saving() {
        let mut t = TaskServer::new("editor-in-flight", None);
        t.panel();
        let release = t.block_lane();
        t.circle("a");
        t.shell.cal_flush_task_ticks_now();
        let act = t.editor_done();
        t.dispatch(act);
        release.send(()).unwrap();
        t.fence();
        assert_eq!(t.counts(), (1, 1));
    }

    #[test]
    fn rereview_4_removing_a_previous_login_waits_for_its_real_lane() {
        let mut t = TaskServer::new("remove-previous-login", None);
        let release = t.block_lane();
        t.circle("a");
        t.shell.cal_reset();
        t.shell.session = Session::Demo { account: 1 };
        let receipts = t.shell.cal_task_receipts_for(t.client.login_key());
        let key = writeq::key(&t.client);
        let (removed, observed) = std::sync::mpsc::channel();
        let removal = std::thread::spawn(move || {
            let result = Shell::wait_for_task_batches(receipts, Duration::from_secs(2));
            if result.is_ok() { writeq::global().forget(&key); }
            removed.send(result).unwrap();
        });
        let early = observed.recv_timeout(Duration::from_millis(120)).ok();
        release.send(()).unwrap();
        removal.join().unwrap();
        assert!(early.is_none(), "the old lane was removed before its task could run");
        observed.recv().unwrap().unwrap();
        assert_eq!(t.counts(), (1, 1));
    }

    #[test]
    fn rereview_5_sign_out_deadline_does_not_lose_the_outstanding_receipt() {
        let mut t = TaskServer::new("signout-timeout", None);
        let release = t.block_lane();
        t.circle("a");
        let receipts = t.shell.cal_before_sign_out();
        let (done, observed) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            done.send(Shell::wait_for_task_batches(receipts, Duration::from_millis(25))).unwrap();
        });
        let early = observed.recv_timeout(Duration::from_millis(300)).ok();
        release.send(()).unwrap();
        waiter.join().unwrap();
        assert!(early.is_some_and(|result| result.is_err()));
        let receipts = t.shell.cal_before_sign_out();
        assert_eq!(receipts.len(), 1, "a later sign-out must still wait for this write");
        Shell::wait_for_task_batches(receipts, Duration::from_secs(2)).unwrap();
        assert_eq!(t.counts(), (1, 1));
    }

    #[test]
    fn rereview_6_partial_sign_out_failure_keeps_the_successful_tasks_undo() {
        let mut t = TaskServer::new("partial-signout", Some("b"));
        t.circle("a");
        t.circle("b");
        let receipts = t.shell.cal_before_sign_out();
        let error = Shell::wait_for_task_batches(receipts, Duration::from_secs(2)).unwrap_err();
        t.land();
        assert_eq!(t.counts(), (2, 2));
        assert!(matches!(t.shell.status.action(), Some(StatusAction::Undo { op: UndoOp::TaskBatch(tasks), .. }) if tasks.len() == 1));
        t.shell.cal_account_task_failure(t.client.login_key(), format!("Could not save the pending tasks before signing out: {error}"));
        assert!(matches!(t.shell.status.action(), Some(StatusAction::Undo { op: UndoOp::TaskBatch(tasks), .. }) if tasks.len() == 1));
        assert!(t.shell.status.contains("before signing out"));
    }

    #[test]
    fn rereview_8_success_installs_the_fresh_record_alongside_the_tick() {
        let mut t = TaskServer::new("fresh-after-write", None);
        t.circle("a");
        t.remote.lock().unwrap()[0]["title"] = json!("Renamed from another device");
        t.remote.lock().unwrap()[0]["recurrenceOverrides"] = json!({NEXT_RID: {"title": "Second occurrence"}});
        t.shell.cal_flush_task_ticks_now();
        t.land();
        assert_eq!(t.counts(), (1, 1));
        assert_eq!(t.shell.cal.events[0]["title"], "Renamed from another device");
        assert_eq!(t.shell.cal.events[0]["recurrenceOverrides"][NEXT_RID]["title"], "Second occurrence");
        assert_eq!(t.shell.cal.events[0]["recurrenceOverrides"][FIRST_RID]["progress"], "completed");
    }

    #[test]
    fn rereview_9_undo_cannot_reopen_an_occurrence_under_a_remotely_closed_series() {
        let mut t = TaskServer::new("closed-series-undo", None);
        t.circle("a");
        t.shell.cal_flush_task_ticks_now();
        t.land();
        assert_eq!(t.counts(), (1, 1));
        let Some(StatusAction::Undo { op: UndoOp::TaskBatch(restore), .. }) = t.shell.status.action().cloned() else { panic!("batch Undo") };
        t.remote.lock().unwrap()[0]["progress"] = json!("completed");
        t.shell.cal_undo_task_batch(restore);
        t.land();
        assert_eq!(t.counts(), (2, 1));
        assert!(t.shell.status.is_problem());
        assert_eq!(t.remote.lock().unwrap()[0]["progress"], "completed");
    }

    fn review_complete(task: &Value) -> TaskChange {
        TaskChange::complete(task["id"].as_str().unwrap().into(), TaskTickTarget::of(task))
    }

    fn tick_row(shell: &mut Shell, id: &str, now: Instant) {
        let target = shell.cal.page.as_ref().unwrap().tasks.iter().find(|task| task.id == id).unwrap().tick_target.clone();
        shell.cal_queue_task_tick(id.into(), target, now);
    }

    #[test]
    fn review_1_reset_submits_waiting_ticks_to_the_outgoing_account_even_with_an_active_batch() {
        let mut shell = task_tick_shell();
        let (sent, received) = std::sync::mpsc::channel();
        let original = shell.cal.events[0].clone();
        let client = jmap::Client::fake("https://calendar-review-1.example.test", "outgoing", &[calendar::CAL], move |calls| {
            let call = &calls[0];
            match call[0].as_str().unwrap() {
                "CalendarEvent/get" => Ok(vec![json!([call[0], {"state": "old", "list": [original]}, call[2]])]),
                "CalendarEvent/set" => {
                    sent.send(call[1].clone()).unwrap();
                    Ok(vec![json!([call[0], {"updated": {"a": null}}, call[2]])])
                }
                method => panic!("Unexpected request {method}"),
            }
        });
        shell.session = Session::Live { client: Arc::new(client) };
        shell.cal.task_batch_writes = 1;
        tick_row(&mut shell, "a", Instant::now());
        shell.cal_reset();
        shell.session = Session::Demo { account: 1 };
        let args = received.recv_timeout(Duration::from_secs(2)).expect("the outgoing client must submit the waiting tick");
        assert_eq!(args["accountId"], "outgoing");
        assert_eq!(args["update"]["a"]["progress"], "completed");
    }

    #[test]
    fn review_2_a_new_task_status_edit_supersedes_a_waiting_tick() {
        for progress in ["in-process", "cancelled"] {
            let mut shell = task_tick_shell();
            tick_row(&mut shell, "b", Instant::now());
            shell.cal_write(Op::TaskPatch("b".into(), TaskPatch::from_iter([("progress".into(), json!(progress))])), String::new());
            assert!(shell.cal.task_ticks_waiting.is_empty(), "a newer {progress} edit must drop the waiting tick");
            shell.cal_flush_task_ticks();
            assert_eq!(shell.cal.events[1]["progress"], progress);
        }
    }

    #[test]
    fn review_2_flush_checks_that_the_progress_seen_at_tick_time_still_matches() {
        let mut shell = task_tick_shell();
        tick_row(&mut shell, "b", Instant::now());
        Arc::make_mut(&mut shell.cal.events)[1]["progress"] = json!("in-process");
        shell.cal_flush_task_ticks();
        assert_eq!(shell.cal.events[1]["progress"], "in-process");
    }

    #[test]
    fn review_3_a_tick_cannot_complete_a_newer_occurrence_than_the_displayed_row() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0] = review_series();
        shell.cal_sync();
        let original = "2026-12-12T09:00:00";
        let next = "2026-12-13T09:00:00";
        Arc::make_mut(&mut shell.cal.events)[0]["recurrenceOverrides"] = json!({original: {"progress": "completed"}});
        tick_row(&mut shell, "a", Instant::now());
        shell.cal_flush_task_ticks();
        assert!(shell.cal.events[0]["recurrenceOverrides"].get(next).is_none(), "the next occurrence was never shown");
    }

    #[test]
    fn review_4_a_failed_fresh_read_cannot_fall_back_to_a_cached_write() {
        let shell = task_tick_shell();
        let task = review_series();
        let client = jmap::Client::fake("https://calendar-review-4a.example.test", "acc", &[calendar::CAL], |calls| {
            if calls[0][0] == "CalendarEvent/get" { return Err("Cannot read the current task.".into()); }
            Ok(vec![json!([calls[0][0], {"updated": {"a": null}}, calls[0][2]])])
        });
        let result = Shell::cal_run_task_batch(Some(&client), std::slice::from_ref(&task), &shell.cal.cals, &[], vec![review_complete(&task)]);
        assert!(result.written.is_empty() && result.error.is_some());
    }

    #[test]
    fn review_4_task_updates_are_conditional_on_the_state_of_the_fresh_read() {
        let shell = task_tick_shell();
        let task = review_series();
        let remote = task.clone();
        let client = jmap::Client::fake("https://calendar-review-4b.example.test", "acc", &[calendar::CAL], move |calls| {
            let call = &calls[0];
            let response = match call[0].as_str().unwrap() {
                "CalendarEvent/get" => json!([call[0], {"state": "before-concurrent-edit", "list": [remote]}, call[2]]),
                "CalendarEvent/set" if call[1]["ifInState"] == "before-concurrent-edit" =>
                    json!(["error", {"type": "stateMismatch"}, call[2]]),
                "CalendarEvent/set" => json!([call[0], {"updated": {"a": null}}, call[2]]),
                method => panic!("Unexpected request {method}"),
            };
            Ok(vec![response])
        });
        let result = Shell::cal_run_task_batch(Some(&client), std::slice::from_ref(&task), &shell.cal.cals, &[], vec![review_complete(&task)]);
        assert!(result.written.is_empty() && result.error.is_some(), "a newer server edit must be preserved");
    }

    #[test]
    fn review_5_confirmed_task_deletion_stays_gone_if_refresh_fails() {
        let mut shell = task_tick_shell();
        let deletion = cal_editor::plan_deletion(&shell.cal.events[0], None, 2).unwrap();
        shell.cal_written(Ok(()), String::new(), false, None, Some("a"), Some(&deletion));
        shell.cal.error = Some("Offline".into());
        shell.cal_sync();
        let page = shell.cal.page.as_ref().unwrap();
        assert!(!page.tasks.iter().any(|task| task.id == "a"), "a confirmed deletion must disappear locally");
        assert!(page.tasks.iter().any(|task| task.id == "b"), "the view keeps the remaining tasks");
    }

    #[test]
    fn review_5_refresh_failure_on_a_loaded_page_offers_retry_without_hiding_rows() {
        let mut shell = task_tick_shell();
        shell.cal.error = Some("Offline".into());
        shell.cal_sync();
        let page = shell.cal.page.as_ref().unwrap();
        assert!(page.note_retry && page.note.is_none() && !page.loading && !page.tasks.is_empty());
    }

    #[test]
    fn review_6_a_delta_started_before_a_confirmed_local_write_needs_a_fresh_load() {
        let mut shell = task_tick_shell();
        let revision = shell.cal.task_revision();
        tick_row(&mut shell, "b", Instant::now());
        shell.cal_flush_task_ticks();
        let old = shell.cal.delta_outcome(revision, crate::livesync::Outcome::Apply(vec![]));
        assert!(matches!(old, crate::livesync::Outcome::Full));
        let current = shell.cal.delta_outcome(shell.cal.task_revision(), crate::livesync::Outcome::Apply(vec![]));
        assert!(matches!(current, crate::livesync::Outcome::Apply(_)));
    }

    #[test]
    fn review_8_undo_restores_the_master_and_occurrence_progress_of_the_last_tick() {
        let mut task = review_series();
        let first = "2026-12-12T09:00:00";
        let second = "2026-12-13T09:00:00";
        task["progress"] = json!("in-process");
        task["recurrenceOverrides"] = json!({first: {"progress": "completed"}, second: {"progress": "in-process", "title": "Edited"}});
        let (patch, restore) = review_complete(&task).patch(&task).unwrap();
        apply_patch(&mut task, &patch);
        assert_eq!(task["progress"], "completed");
        let (undo, _) = TaskChange::Restore(restore.unwrap()).patch(&task).unwrap();
        apply_patch(&mut task, &undo);
        assert_eq!(task["progress"], "in-process");
        assert_eq!(task["recurrenceOverrides"][second], json!({"progress": "in-process", "title": "Edited"}));
    }

    #[test]
    fn review_9_a_disagreed_occurrence_surfaces_a_conflict_for_refresh() {
        let mut shell = task_tick_shell();
        let task = review_series();
        Arc::make_mut(&mut shell.cal.events)[0] = task.clone();
        shell.cal_sync();
        let mut remote = task.clone();
        remote["recurrenceOverrides"] = json!({"2026-12-12T09:00:00": {"progress": "completed"}});
        let client = jmap::Client::fake("https://calendar-review-9.example.test", "acc", &[calendar::CAL], move |calls| {
            assert_eq!(calls[0][0], "CalendarEvent/get");
            Ok(vec![json!([calls[0][0], {"state": "new", "list": [remote]}, calls[0][2]])])
        });
        let result = Shell::cal_run_task_batch(Some(&client), &shell.cal.events, &shell.cal.cals, &[], vec![review_complete(&task)]);
        assert!(result.written.is_empty() && result.error.is_some(), "a silent no-op leaves the displayed occurrence stale");
        shell.cal_finish_task_batch(1, result, &["a".into()]);
        let next = &shell.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().tick_target.rid;
        assert_eq!(next.as_deref(), Some("2026-12-13T09:00:00"), "the fresh server row should be visible even before the full reload");
    }

    #[test]
    fn fixloop_calendar_reentry_restores_visible_search() {
        let mut shell = task_tick_shell();
        shell.cal.page.as_mut().unwrap().query = "Dentist".into();
        shell.view = RailItem::Contacts;
        shell.search.clear();
        shell.open_calendar();
        assert_eq!(shell.search.text(), "Dentist");
        assert_eq!(shell.cal.page.as_ref().unwrap().query, "Dentist");
    }

    #[test]
    fn pr66_rail_search_keeps_each_views_query_with_its_results() {
        let mut shell = task_tick_shell();
        shell.view = RailItem::Mail;
        shell.searching = Some(crate::ui::window::ActiveSearch {
            text: "contract".into(), scope: crate::ui::window::SearchScope::Account, date_preset: None,
        });
        shell.search.field_mut().set_text("unsubmitted mail text");
        shell.timers.arm(Timer::Search, Instant::now());

        for calendar_query in ["Dentist", ""] {
            shell.cal.page.as_mut().unwrap().query = calendar_query.into();
            shell.open_calendar();
            assert_eq!(shell.search.text(), calendar_query);
            assert!(!shell.timers.is_armed(Timer::Search));
            shell.switch_view(RailItem::Mail);
            assert_eq!(shell.search.text(), "contract");
            assert_eq!(shell.search_text(), Some("contract"));
        }

        let mut contacts = crate::ui::contacts_page::Page::new();
        contacts.search.field_mut().set_text("Ada");
        shell.contacts.page = Some(contacts);
        shell.switch_view(RailItem::Contacts);
        assert_eq!(shell.search.text(), "Ada");
        shell.switch_view(RailItem::Mail);
        assert_eq!(shell.search.text(), "contract");

        shell.cal.page.as_mut().unwrap().query = "Dentist".into();
        shell.open_calendar();
        shell.switch_view(RailItem::Contacts);
        assert_eq!(shell.search.text(), "Ada");
        shell.open_calendar();
        assert_eq!(shell.search.text(), "Dentist");
    }

    #[test]
    fn pr66_tasks_reentry_flushes_detail_outside_week_search() {
        let mut shell = task_tick_shell();
        let page = shell.cal.page.as_mut().unwrap();
        page.set_view(View::Tasks);
        page.select_task(Some("a".into()));
        page.set_view(View::Week);
        page.set_query("Dentist".into());
        page.task_panel.as_mut().unwrap().set_notes("Keep the task notes");
        page.set_view(View::Tasks);
        shell.cal_expand();

        assert!(shell.cal.page.as_ref().unwrap().task_panel.is_none());
        assert_eq!(shell.cal.events[0]["description"], "Keep the task notes");
    }

    #[test]
    fn pr66_task_refresh_flushes_detail_when_it_stops_matching() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Book the lake house");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        let page = shell.cal.page.as_mut().unwrap();
        page.set_query("lake".into());
        page.select_task(Some("a".into()));
        page.task_panel.as_mut().unwrap().set_notes("Keep the task notes");

        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Call Ivo");
        shell.cal_sync();
        assert!(shell.cal.page.as_ref().unwrap().task_panel.is_none());
        assert_eq!(shell.cal.events[0]["title"], "Call Ivo");
        assert_eq!(shell.cal.events[0]["description"], "Keep the task notes");
    }

    #[test]
    fn fixloop_pending_task_completion_reaches_panel_and_undo() {
        let mut shell = task_tick_shell();
        let page = shell.cal.page.as_mut().unwrap();
        page.set_view(View::Tasks);
        page.select_task(Some("a".into()));
        tick_row(&mut shell, "a", Instant::now());
        let page = shell.cal.page.as_mut().unwrap();
        page.draw_for_test();
        let panel = page.panel_summary().unwrap();
        assert_eq!(panel["done"], true);
        assert!(matches!(shell.cal_task_undo_op(), Some(UndoOp::TaskPending)));
        assert!(matches!(shell.status.action(), Some(StatusAction::Undo { op: UndoOp::TaskPending, .. })));
        shell.cal_undo_waiting_task_ticks();
        let page = shell.cal.page.as_mut().unwrap();
        page.draw_for_test();
        assert_eq!(page.panel_summary().unwrap()["progress"], 1);
        assert!(!shell.timers.is_armed(Timer::TaskTicks));
        tick_row(&mut shell, "a", Instant::now());
        shell.cal_flush_task_ticks();
        let Some(UndoOp::TaskBatch(restore)) = shell.cal_task_undo_op() else { panic!("the committed batch is undoable"); };
        shell.cal_undo_task_batch(restore);
        assert_eq!(shell.cal.events[0]["progress"], "in-process");
    }

    #[test]
    fn task_ticks_keep_rows_in_place_then_complete_and_undo_together() {
        let mut shell = task_tick_shell();
        let now = Instant::now();
        let row = |shell: &Shell, id: &str| shell.cal.page.as_ref().unwrap().tasks.iter()
            .find(|t| t.id == id).unwrap().finished;
        tick_row(&mut shell, "a", now);
        tick_row(&mut shell, "b", now);
        tick_row(&mut shell, "c", now + Duration::from_secs(1));
        shell.cal_cancel_waiting_task_tick("c");
        let pending = &shell.cal.page.as_ref().unwrap().task_ticks;
        assert_eq!(pending, &HashSet::from(["a".into(), "b".into()]));
        assert!(!row(&shell, "a") && !row(&shell, "b"));
        let timer = Timer::TaskTicks;
        assert_eq!(shell.timers.fired(timer.name(), now + Duration::from_secs(4)), None);
        assert_eq!(shell.timers.fired(timer.name(), now + Duration::from_secs(5)), Some(timer));
        shell.cal_flush_task_ticks();
        assert!(row(&shell, "a") && row(&shell, "b") && !row(&shell, "c"));
        assert!(shell.cal.page.as_ref().unwrap().task_ticks.is_empty());
        let Some(StatusAction::Undo { op: UndoOp::TaskBatch(tasks), .. }) = shell.status.action().cloned()
            else { panic!("a completed batch offers Undo") };
        shell.cal_undo_task_batch(tasks);
        assert!(!row(&shell, "a") && !row(&shell, "b"));
        assert_eq!(shell.cal.events[0]["progress"], "in-process");
    }

    #[test]
    fn a_same_range_refresh_keeps_rows_and_skips_duplicate_expansions() {
        let mut shell = task_tick_shell();
        shell.demo = false;
        shell.cal.expansion = shell.cal.displayed_expansion.clone();
        Arc::make_mut(&mut shell.cal.events)[0]["progress"] = json!("completed");
        shell.cal_sync();
        let page = shell.cal.page.as_ref().unwrap();
        assert!(!page.loading);
        assert!(page.tasks.iter().any(|t| t.id == "a" && !t.finished));
        let waiting = shell.cal.next_expansion.clone().unwrap();
        shell.cal_sync();
        assert!(Arc::ptr_eq(shell.cal.next_expansion.as_ref().unwrap(), &waiting));
        shell.cal.expansion = None;
        shell.cal.next_expansion = None;
        let rows = waiting.build();
        shell.cal_expanded(waiting, rows);
        assert!(shell.cal.page.as_ref().unwrap().tasks.iter().any(|t| t.id == "a" && t.finished));
        shell.cal_sync();
        assert!(shell.cal.expansion.is_none());
    }

    #[test]
    fn undo_reopens_the_repeating_occurrence_that_was_completed() {
        let rid = "2026-12-12T09:00:00";
        let mut task = json!({"id": "series", "@type": "Task", "progress": "needs-action",
            "start": rid, "due": rid, "recurrenceRules": [{"frequency": "daily", "count": 2}]});
        let change = review_complete(&task);
        let (complete, restore) = change.patch(&task).unwrap();
        apply_patch(&mut task, &complete);
        assert_eq!(task["recurrenceOverrides"][rid]["progress"], "completed");
        assert_ne!(cal_extra::tick_target(&task).as_deref(), Some(rid));
        let (undo, _) = TaskChange::Restore(restore.unwrap()).patch(&task).unwrap();
        apply_patch(&mut task, &undo);
        assert_eq!(cal_extra::tick_target(&task).as_deref(), Some(rid));
    }

    #[test]
    fn a_patch_with_paths_reaches_into_the_event() {
        let mut e = json!({"id": "a", "title": "T", "recurrenceOverrides": {"2026-11-02T09:00:00": {"title": "x"}}});
        let mut p = serde_json::Map::new();
        p.insert("title".into(), json!("New"));
        p.insert("recurrenceOverrides/2026-11-09T09:00:00".into(), json!({"excluded": true}));
        p.insert("recurrenceOverrides/2026-11-02T09:00:00".into(), Value::Null);
        apply_patch(&mut e, &p);
        assert_eq!(e["title"], "New");
        assert_eq!(e["recurrenceOverrides"]["2026-11-09T09:00:00"]["excluded"], true);
        assert!(e["recurrenceOverrides"].get("2026-11-02T09:00:00").is_none());
    }

    #[test]
    fn a_late_note_failure_restores_the_reopened_logins_acknowledged_text_and_offers_retry() {
        let mut shell = Shell::new(true);
        let install = |shell: &mut Shell, account| {
            shell.cal_reset();
            shell.session = Session::Demo { account };
            if shell.cal.page.is_none() { shell.cal.page = Some(shell.cal_new_page()); }
            shell.cal_bind_notes();
            let page = shell.cal.page.as_mut().unwrap();
            let mut item = cal_extra::TaskItem { id: "same-task-id".into(), ..Default::default() };
            item.form.title = "Task".into();
            item.form.notes = "From server".into();
            page.tasks = vec![item];
            page.select_task(Some("same-task-id".into()));
        };
        install(&mut shell, 0);
        let page = shell.cal.page.as_mut().unwrap();
        let old = page.note_submitted("same-task-id", "First", "From server");
        let latest = page.note_submitted("same-task-id", "Keep Alice's text", "From server");
        install(&mut shell, 1);
        assert_eq!(shell.cal.page.as_ref().unwrap().panel_summary().unwrap()["notes"], "From server");
        shell.cal_note_finished("demo:0", ("same-task-id".into(), "First".into(), old), &Ok(()));
        install(&mut shell, 0);
        assert_eq!(shell.cal.page.as_ref().unwrap().task_panel.as_ref().unwrap().written().notes, "Keep Alice's text");
        // Delivery from the old connection after A → B → A.
        shell.cal_note_finished("demo:0", ("same-task-id".into(), "Keep Alice's text".into(), latest), &Err("offline".into()));
        assert!(shell.status.contains("offline"));
        let page = shell.cal.page.as_mut().unwrap();
        assert_eq!(page.task_panel.as_ref().unwrap().written().notes, "First");
        assert_eq!(page.panel_summary().unwrap()["notes"], "Keep Alice's text");
        assert_eq!(page.panel_summary().unwrap()["notes_retry"], true);
        let Act::TaskPatch(_, patch) = page.retry_note() else { panic!("failed notes should be available to retry") };
        assert_eq!(patch["description"], "Keep Alice's text");
        install(&mut shell, 1);
        shell.cal_note_finished("demo:0", ("same-task-id".into(), "Keep Alice's text".into(), latest), &Ok(()));
        install(&mut shell, 0);
        assert_eq!(shell.cal.page.as_ref().unwrap().panel_summary().unwrap()["notes"], "From server");
    }

    fn note_shell() -> Shell {
        let mut shell = Shell::new(true);
        shell.cal_reset();
        shell.session = Session::Demo { account: 0 };
        shell.cal.page = Some(shell.cal_new_page());
        shell.cal_bind_notes();
        let page = shell.cal.page.as_mut().unwrap();
        let mut item = cal_extra::TaskItem { id: "task".into(), ..Default::default() };
        item.form.title = "Task".into();
        item.form.notes = "From server".into();
        page.tasks = vec![item];
        page.select_task(Some("task".into()));
        shell
    }

    fn submit_note(shell: &mut Shell, text: &str) -> u64 {
        shell.cal.page.as_mut().unwrap().note_submitted("task", text, "From server")
    }

    #[test]
    fn a_note_retry_that_succeeds_clears_the_note_error_and_only_that() {
        let mut shell = note_shell();
        let first = submit_note(&mut shell, "Draft one");
        shell.cal_note_finished("demo:0", ("task".into(), "Draft one".into(), first), &Err("offline".into()));
        assert_eq!(shell.status.kind(), StatusKind::Error);
        assert!(shell.status.contains("Could not save task notes: offline"));
        // the retry is a new try of the same write: its success answers the error
        let retry = submit_note(&mut shell, "Draft one");
        shell.cal_note_finished("demo:0", ("task".into(), "Draft one".into(), retry), &Ok(()));
        assert!(shell.status.is_empty(), "no stale error after a successful retry: {:?}", shell.status.text());
        // an unrelated error said meanwhile stays when a note save goes through
        let second = submit_note(&mut shell, "Draft two");
        shell.cal_note_finished("demo:0", ("task".into(), "Draft two".into(), second), &Err("offline".into()));
        shell.status = Status::error("Could not copy to the clipboard.");
        let third = submit_note(&mut shell, "Draft two");
        shell.cal_note_finished("demo:0", ("task".into(), "Draft two".into(), third), &Ok(()));
        assert_eq!(shell.status.text(), "Could not copy to the clipboard.");
        assert_eq!(shell.status.kind(), StatusKind::Error);
    }

    #[test]
    fn out_of_order_note_completions_keep_the_newest_line() {
        let mut shell = note_shell();
        let old = submit_note(&mut shell, "Old");
        let new = submit_note(&mut shell, "New");
        // the older write finishing late (failed or not) says nothing over the newer one
        shell.cal_note_finished("demo:0", ("task".into(), "Old".into(), old), &Err("slow".into()));
        assert!(shell.status.is_empty());
        shell.cal_note_finished("demo:0", ("task".into(), "New".into(), new), &Err("offline".into()));
        assert!(shell.status.contains("offline"));
        shell.cal_note_finished("demo:0", ("task".into(), "Old".into(), old), &Ok(()));
        assert!(shell.status.contains("offline"), "an older success does not answer a newer failure");
        shell.cal_note_finished("demo:0", ("task".into(), "New".into(), new), &Ok(()));
        assert!(shell.status.is_empty());
    }

    #[test]
    fn a_series_save_in_each_scope_takes_the_steps_the_server_path_takes() {
        let master = json!({"id": "s1", "title": "Standup", "start": "2026-11-02T09:00:00", "duration": "PT30M", "timeZone": "UTC", "calendarIds": {"c1": true},
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 1}]});
        let mut data = serde_json::Map::new();
        data.insert("title".into(), json!("Daily"));
        data.insert("start".into(), json!("2026-11-16T09:00:00"));
        data.insert("duration".into(), json!("PT30M"));
        data.insert("timeZone".into(), json!("UTC"));
        data.insert("showWithoutTime".into(), json!(false));
        let rid = "2026-11-16T09:00:00";
        let this = plan_save(&master, rid, &data, 0, recurrence::parse_local(rid), &[]);
        assert!(matches!(&this.0[..], [Step::Update(id, p)] if id == "s1" && p.contains_key("recurrenceOverrides")));
        let following = plan_save(&master, rid, &data, 1, recurrence::parse_local(rid), &[]);
        assert!(matches!(&following.0[..], [Step::Create(n), Step::Update(..)] if n["title"] == "Daily" && n["start"] == "2026-11-16T09:00:00"));
        let all = plan_save(&master, rid, &data, 2, recurrence::parse_local(rid), &[]);
        assert!(matches!(&all.0[..], [Step::Update(id, p)] if id == "s1" && p["title"] == "Daily"));
        // a series' first occurrence: "this and following" is all of it
        let first = plan_save(&master, "2026-11-02T09:00:00", &data, 1, None, &[]);
        assert!(matches!(&first.0[..], [Step::Update(..)]));
    }

    #[test]
    fn fx_tasks_r2_async_expansion_after_ack_does_not_flicker_back() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Original");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));

        // Dispatch optimistic edit -> both page.tasks and cached events immediately hold "Renamed".
        let patch = TaskPatch::from_iter([("title".into(), json!("Renamed"))]);
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_title("Renamed");
        let token = shell.cal_begin_task_write("a", &patch).expect("title token");

        // Snapshot an async expansion job from the updated cache BEFORE ack, as live mode does.
        let (from, to) = shell.cal.page.as_ref().unwrap().range();
        let job = Arc::new(CalExpansion {
            events: shell.cal.events.clone(),
            prefs: calendar::cal_prefs(),
            from, to,
            people: Default::default(),
            hidden: Default::default(),
            query: String::new(),
            view: View::Tasks,
            fmt: shell.cal.page.as_ref().unwrap().fmt,
            today: shell.cal.page.as_ref().unwrap().today,
            cals: shell.cal.cals.clone(),
            subs: shell.cal.subs.clone(),
            tasks_enabled: true,
            task_list: None,
        });

        // Ack arrives BEFORE async CalExpansion delivers new TaskRows.
        shell.cal_finish_task_write(token, true);
        let task_a = |sh: &Shell| sh.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().clone();
        assert_eq!(task_a(&shell).title, "Renamed", "optimistic page.tasks already holds Renamed");
        assert_eq!(task_a(&shell).form.title, "Renamed");
        assert_eq!(shell.cal.events[0]["title"], "Renamed");

        // Redrawing between ack and async expansion must NOT rebuild the panel back to Original.
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = mdshared_ui::gfx::Painter::new(&mut bmp, &mut gfx, 1.0);
        shell.cal.page.as_mut().unwrap().draw(&mut painter, &crate::ui::metrics::Colours::new(false),
            Rect::new(0.0, 40.0, 52.0, 560.0), Rect::new(52.0, 40.0, 748.0, 560.0),
            Rect::new(0.0, 0.0, 800.0, 600.0), &crate::ui::metrics::Metrics::DEFAULT, false);
        assert_eq!(shell.cal.page.as_ref().unwrap().task_panel.as_ref().unwrap().live_title(), "Renamed");

        // Async expansion finally lands after ack: both list and panel stay Renamed with zero flicker.
        let rows = job.build();
        shell.cal_expanded(job, rows);
        assert_eq!(task_a(&shell).title, "Renamed");
        assert_eq!(shell.cal.page.as_ref().unwrap().task_panel.as_ref().unwrap().live_title(), "Renamed");
    }

    #[test]
    fn fx_tasks_r2_two_field_partial_failure_reverts_only_failed_field() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Original");
        Arc::make_mut(&mut shell.cal.events)[0]["priority"] = json!(5);
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));

        // Independent field writes: priority -> High (1), title -> "Changed".
        let prio_patch = TaskPatch::from_iter([("priority".into(), json!(1))]);
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_priority(1);
        let tok_prio = shell.cal_begin_task_write("a", &prio_patch).expect("prio token");

        let title_patch = TaskPatch::from_iter([("title".into(), json!("Changed"))]);
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_title("Changed");
        let tok_title = shell.cal_begin_task_write("a", &title_patch).expect("title token");

        // Priority succeeds, title fails.
        shell.cal_finish_task_write(tok_prio, true);
        shell.cal_finish_task_write(tok_title, false);

        assert_eq!(shell.cal.events[0]["priority"], 1, "acknowledged priority stays in cache");
        assert_eq!(shell.cal.events[0]["title"], "Original", "failed title reverts in cache");
        let page = shell.cal.page.as_ref().unwrap();
        let ta = page.tasks.iter().find(|t| t.id == "a").unwrap();
        assert_eq!(ta.priority, 1);
        assert_eq!(ta.title, "Original");
        let panel = page.task_panel.as_ref().unwrap();
        assert_eq!(panel.live_priority(), 1);
        assert_eq!(panel.live_title(), "Original");
    }

    #[test]
    fn fx_tasks_r2_completion_with_pending_title_resolves_on_success_and_failure() {
        // Case 1: completion with title edit succeeds -> resolves cleanly, zero stuck in-flight entries.
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Original");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        let target = shell.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().tick_target.clone();
        let patch = TaskPatch::from_iter([("title".into(), json!("Done title")), ("progress".into(), json!("completed"))]);
        shell.cal_task_act(Act::CompleteTask { id: "a".into(), target, patch, tab: false }, Instant::now());
        assert!(shell.cal.task_batch_tokens.is_empty(), "batch tokens drained on success");
        assert!(!shell.cal.page.as_ref().unwrap().has_in_flight_task("a"), "no stuck in-flight entry after completion");
        assert_eq!(shell.cal.events[0]["title"], "Done title");

        // Case 2: completion batch fails/rejects -> resolves cleanly and reverts the title edit.
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Original");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));
        let edits = TaskPatch::from_iter([("title".into(), json!("Rejected title"))]);
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_title("Rejected title");
        let token = shell.cal_begin_task_write("a", &edits).expect("batch edit token");
        shell.cal.task_batch_writes = 1;
        shell.cal.task_batch_tokens.insert(99, vec![("a".into(), token)]);
        assert!(shell.cal.page.as_ref().unwrap().has_in_flight_task("a"));

        let failed = TaskBatchResult { error: Some("That task changed before the update could be saved.".into()), ..Default::default() };
        shell.cal_finish_task_batch(99, failed, &["a".into()]);
        assert!(shell.cal.task_batch_tokens.is_empty());
        assert!(!shell.cal.page.as_ref().unwrap().has_in_flight_task("a"), "failed batch clears in-flight state");
        assert_eq!(shell.cal.events[0]["title"], "Original", "failed completion batch reverts title in cache");
        assert_eq!(shell.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().title, "Original");
        assert_eq!(shell.cal.page.as_ref().unwrap().task_panel.as_ref().unwrap().live_title(), "Original");
    }

    #[test]
    fn fx_tasks_r2_server_push_during_flight_ignores_stale_and_preserves_newer() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("A");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));

        // Dispatch local write A -> B.
        let patch = TaskPatch::from_iter([("title".into(), json!("B"))]);
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_title("B");
        let token = shell.cal_begin_task_write("a", &patch).expect("write token");

        // Stale server push carrying old value "A" arrives during flight: must be ignored.
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("A");
        shell.cal.page.as_mut().unwrap().reconcile_cached_events(Arc::make_mut(&mut shell.cal.events).as_mut_slice());
        shell.cal_sync();
        assert_eq!(shell.cal.events[0]["title"], "B", "stale server push does not revert cache");
        assert_eq!(shell.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().title, "B", "stale server push does not revert list");

        // Newer server push carrying remote edit "C" arrives during flight: preserved in cache.
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("C");
        shell.cal.page.as_mut().unwrap().reconcile_cached_events(Arc::make_mut(&mut shell.cal.events).as_mut_slice());
        shell.cal_sync();
        assert_eq!(shell.cal.events[0]["title"], "C", "newer server push is preserved in cache");

        // Our ack arrives: must NOT overwrite newer server-pushed "C" back to "B".
        shell.cal_finish_task_write(token, true);
        assert_eq!(shell.cal.events[0]["title"], "C", "ack does not overwrite newer server push");

        // Also verify: if our write fails after newer push "C", cache keeps "C" (not stale "A").
        let patch2 = TaskPatch::from_iter([("title".into(), json!("D"))]);
        let tok2 = shell.cal_begin_task_write("a", &patch2).expect("write 2 token");
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("E");
        shell.cal.page.as_mut().unwrap().reconcile_cached_events(Arc::make_mut(&mut shell.cal.events).as_mut_slice());
        shell.cal_finish_task_write(tok2, false);
        assert_eq!(shell.cal.events[0]["title"], "E", "failure after newer push preserves newer server value");
    }

    #[test]
    fn fx_tasks_r3_ordinary_write_advances_revision_against_stale_reload() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Original");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();

        // Capture revision before an ordinary title write (simulating a reload/delta started earlier).
        let before_title = shell.cal.task_revision();
        let patch = TaskPatch::from_iter([("title".into(), json!("Saved title"))]);
        shell.cal_task_act(Act::TaskPatch("a".into(), patch), Instant::now());
        assert!(shell.cal.task_revision() > before_title, "ordinary title write advances task_write_revision");
        assert!(matches!(shell.cal.delta_outcome(before_title, crate::livesync::Outcome::Apply(vec![])), crate::livesync::Outcome::Full),
            "stale delta started before ordinary write upgrades to a full reload");

        // Non-preview ordinary write (e.g. due date) also advances task_write_revision.
        let before_due = shell.cal.task_revision();
        let due_patch = TaskPatch::from_iter([("due".into(), json!("2026-12-20T09:00:00"))]);
        shell.cal_task_act(Act::TaskPatch("a".into(), due_patch), Instant::now());
        assert!(shell.cal.task_revision() > before_due, "non-preview TaskPatch also advances task_write_revision");
    }

    #[test]
    fn fx_tasks_r3_remote_push_reconciles_once_and_survives_expansion_and_later_pushes() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("A");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));

        // Local write A -> B in flight.
        let patch = TaskPatch::from_iter([("title".into(), json!("B"))]);
        let token = shell.cal_begin_task_write("a", &patch).expect("title token");

        // Remote push arrives with newer title "C" and triggers cal_sync() -> cal_expanded().
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("C");
        shell.cal.page.as_mut().unwrap().reconcile_cached_events(Arc::make_mut(&mut shell.cal.events).as_mut_slice());
        shell.cal_sync();
        assert_eq!(shell.cal.events[0]["title"], "C", "remote push stays in cache");
        assert_eq!(shell.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().title, "C",
            "cal_expanded does not undo remote push C back to B");

        // A second push (for an unrelated task "b") triggers another reconciliation while "a" is still in flight.
        Arc::make_mut(&mut shell.cal.events)[1]["title"] = json!("Other updated");
        shell.cal.page.as_mut().unwrap().reconcile_cached_events(Arc::make_mut(&mut shell.cal.events).as_mut_slice());
        shell.cal_sync();
        assert_eq!(shell.cal.events[0]["title"], "C", "later unrelated push does not undo superseded remote C");
        assert_eq!(shell.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().title, "C");

        // Local write B acks: remote C still stands.
        shell.cal_finish_task_write(token, true);
        assert_eq!(shell.cal.events[0]["title"], "C");
        assert_eq!(shell.cal.page.as_ref().unwrap().tasks.iter().find(|t| t.id == "a").unwrap().title, "C");
    }

    #[test]
    fn fx_tasks_r3_older_note_ack_never_overwrites_newer_note() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["description"] = json!("Initial");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal_bind_notes();
        let login = shell.cal_notes_login().unwrap();

        // Save notes twice quickly: "First" (t1), then "Second" (t2).
        let p1 = TaskPatch::from_iter([("description".into(), json!("First"))]);
        let n1 = shell.cal.page.as_mut().unwrap().note_submitted("a", "First", "Initial");
        let tok1 = shell.cal_begin_task_write("a", &p1).expect("tok1");

        let p2 = TaskPatch::from_iter([("description".into(), json!("Second"))]);
        let n2 = shell.cal.page.as_mut().unwrap().note_submitted("a", "Second", "Initial");
        let tok2 = shell.cal_begin_task_write("a", &p2).expect("tok2");
        assert_eq!(shell.cal.events[0]["description"], "Second");

        // Case A: older ack (t1) arrives while t2 is still in flight -> must NOT overwrite "Second".
        shell.cal_note_finished(&login, ("a".into(), "First".into(), n1), &Ok(()));
        shell.cal_finish_task_write(tok1, true);
        assert_eq!(shell.cal.events[0]["description"], "Second", "older ack does not overwrite newer in-flight note");

        // Now t2 acks -> stays "Second".
        shell.cal_note_finished(&login, ("a".into(), "Second".into(), n2), &Ok(()));
        shell.cal_finish_task_write(tok2, true);
        assert_eq!(shell.cal.events[0]["description"], "Second");

        // Case B: two new notes where the newer one (t4) acks FIRST, then older (t3) arrives LATE.
        let p3 = TaskPatch::from_iter([("description".into(), json!("Third"))]);
        let n3 = shell.cal.page.as_mut().unwrap().note_submitted("a", "Third", "Second");
        let tok3 = shell.cal_begin_task_write("a", &p3).expect("tok3");

        let p4 = TaskPatch::from_iter([("description".into(), json!("Fourth"))]);
        let n4 = shell.cal.page.as_mut().unwrap().note_submitted("a", "Fourth", "Second");
        let tok4 = shell.cal_begin_task_write("a", &p4).expect("tok4");

        shell.cal_note_finished(&login, ("a".into(), "Fourth".into(), n4), &Ok(()));
        shell.cal_finish_task_write(tok4, true);
        shell.cal_note_finished(&login, ("a".into(), "Third".into(), n3), &Ok(()));
        shell.cal_finish_task_write(tok3, true);
        assert_eq!(shell.cal.events[0]["description"], "Fourth", "late older ack after newer ack does not overwrite cache");
    }

    #[test]
    fn fx_tasks_r3_failed_completion_batch_notes_enter_retry_draft() {
        let mut t = TaskServer::new("r3-batch-notes-fail", Some("b"));
        let orig_note = t.shell.cal.events.iter().find(|e| e["id"] == "b").unwrap()["description"]
            .as_str().unwrap_or("").to_string();
        t.page().select_task(Some("b".into()));
        let target = t.page().tasks.iter().find(|item| item.id == "b").unwrap().tick_target.clone();
        t.page().task_panel.as_mut().unwrap().set_notes("Keep these notes on failure");

        // Dispatch a real CompleteTask with edited notes through cal_task_act -> cal_write_task_batch -> fake JMAP server.
        let patch = TaskPatch::from_iter([
            ("progress".into(), json!("completed")),
            ("description".into(), json!("Keep these notes on failure")),
        ]);
        t.dispatch(Act::CompleteTask { id: "b".into(), target, patch, tab: false });
        let completion = t.results.recv_timeout(Duration::from_secs(2)).expect("batch completion");
        assert!(completion.result.error.is_some(), "server rejected b");
        t.shell.cal_task_batch_landed(completion);

        // Failed completion batch notes route through the Retry draft path.
        let summary = t.page().panel_summary().expect("panel still open");
        assert_eq!(summary["notes_retry"], true, "failed completion batch notes offer Retry");
        assert_eq!(summary["notes"], "Keep these notes on failure", "failed notes stay in the panel for retry");
        assert!(!t.page().has_in_flight_task("b"), "in-flight state cleared");
        assert_eq!(t.shell.cal.events.iter().find(|e| e["id"] == "b").unwrap()["description"].as_str().unwrap_or(""), orig_note);

        let calls_after_fail = t.calls.lock().unwrap().len();
        // Back, switching tasks, and Close must NOT silently re-flush the failed, unchanged note.
        let back_act = t.page().back_from_task_panel();
        assert!(matches!(back_act, Act::Redraw), "Back must not emit a notes TaskPatch, got {back_act:?}");
        t.dispatch(back_act);

        let reopen = t.page().select_task(Some("b".into()));
        assert!(matches!(reopen, Act::Redraw));
        t.dispatch(reopen);
        assert_eq!(t.page().panel_summary().unwrap()["notes_retry"], true);

        let switch_act = t.page().select_task(Some("a".into()));
        assert!(matches!(switch_act, Act::Redraw), "switching tasks must not emit a notes TaskPatch, got {switch_act:?}");
        t.dispatch(switch_act);

        let reopen2 = t.page().select_task(Some("b".into()));
        t.dispatch(reopen2);
        let close_act = t.page().close_task_panel();
        assert!(matches!(close_act, Act::Redraw), "Close must not emit a notes TaskPatch, got {close_act:?}");
        t.dispatch(close_act);
        assert_eq!(t.calls.lock().unwrap().len(), calls_after_fail, "Back/switch/Close sent zero server writes");

        // Reopening still preserves the Retry draft, and dispatching explicit Retry writes through the shell.
        t.page().select_task(Some("b".into()));
        assert_eq!(t.page().panel_summary().unwrap()["notes_retry"], true);
        assert_eq!(t.page().panel_summary().unwrap()["notes"], "Keep these notes on failure");
        let retry_act = t.page().retry_note();
        assert!(matches!(retry_act, Act::TaskPatch(ref id, ref p) if id == "b" && p["description"] == "Keep these notes on failure"));
        t.dispatch(retry_act);
        assert_eq!(t.page().panel_summary().unwrap()["notes_retry"], false, "dispatching Retry clears retry flag while writing");
        assert_eq!(t.shell.cal.events.iter().find(|e| e["id"] == "b").unwrap()["description"], "Keep these notes on failure",
            "Retry updates cache optimistically");

        // On a writable demo shell, dispatching both Retry and an edited Close clears the failed draft and saves to cache.
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["description"] = json!("Acked");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal_bind_notes();
        let login = shell.cal_notes_login().unwrap();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_notes("Failed once");
        let fail_ticket = shell.cal.page.as_mut().unwrap().note_submitted("a", "Failed once", "Acked");
        shell.cal_note_finished(&login, ("a".into(), "Failed once".into(), fail_ticket), &Err("offline".into()));
        assert_eq!(shell.cal.page.as_ref().unwrap().panel_summary().unwrap()["notes_retry"], true);

        let retry_act = shell.cal.page.as_mut().unwrap().retry_note();
        shell.cal_task_act(retry_act, Instant::now());
        assert_eq!(shell.cal.events[0]["description"], "Failed once", "dispatched Retry persists to cache");
        assert_eq!(shell.cal.page.as_ref().unwrap().panel_summary().unwrap()["notes_retry"], false);

        // Fail another note, edit it to new text, and dispatch Close through the shell.
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_notes("Failed twice");
        let fail_ticket2 = shell.cal.page.as_mut().unwrap().note_submitted("a", "Failed twice", "Failed once");
        shell.cal_note_finished(&login, ("a".into(), "Failed twice".into(), fail_ticket2), &Err("offline".into()));
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_notes("Edited after failure");
        let edited_close = shell.cal.page.as_mut().unwrap().close_task_panel();
        assert!(matches!(edited_close, Act::TaskPatch(ref id, ref p) if id == "a" && p["description"] == "Edited after failure"),
            "editing the failed note re-enables flush on close, got {edited_close:?}");
        shell.cal_task_act(edited_close, Instant::now());
        assert_eq!(shell.cal.events[0]["description"], "Edited after failure", "dispatched edited Close persists to cache");
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));
        assert_eq!(shell.cal.page.as_ref().unwrap().panel_summary().unwrap()["notes_retry"], false, "draft cleared after edited Close succeeds");
        assert_eq!(shell.cal.page.as_ref().unwrap().panel_summary().unwrap()["notes"], "Edited after failure");
    }

    #[test]
    fn fx_tasks_r5_delayed_note_failure_preserves_newer_typing_on_back_and_close() {
        for use_back in [true, false] {
            let mut shell = task_tick_shell();
            Arc::make_mut(&mut shell.cal.events)[0]["description"] = json!("A");
            shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
            shell.cal_sync();
            shell.cal_bind_notes();
            let login = shell.cal_notes_login().unwrap();
            shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));

            // Submit note B, then keep typing C BEFORE the server rejects B.
            shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_notes("B");
            let ticket_b = shell.cal.page.as_mut().unwrap().note_submitted("a", "B", "A");
            let patch_b = TaskPatch::from_iter([("description".into(), json!("B"))]);
            let tok_b = shell.cal_begin_task_write("a", &patch_b).expect("note B token");

            shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_notes("C");

            // Delayed failure for B arrives while editor holds C.
            shell.cal_note_finished(&login, ("a".into(), "B".into(), ticket_b), &Err("offline".into()));
            shell.cal_finish_task_write(tok_b, false);
            assert_eq!(shell.cal.page.as_ref().unwrap().task_panel.as_ref().unwrap().live_notes(), "C",
                "delayed failure of B must not erase newer typing C");

            // Back or Close must flush C (NOT suppress C as if it were the rejected B).
            let act = if use_back {
                shell.cal.page.as_mut().unwrap().back_from_task_panel()
            } else {
                shell.cal.page.as_mut().unwrap().close_task_panel()
            };
            assert!(matches!(act, Act::TaskPatch(ref id, ref p) if id == "a" && p["description"] == "C"),
                "use_back={use_back}: leaving panel must flush newer text C, got {act:?}");
            shell.cal_task_act(act, Instant::now());
            assert_eq!(shell.cal.events[0]["description"], "C", "cache saves C");

            // Reopening restores C (NOT old failed draft B) with no Retry banner.
            shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));
            let summary = shell.cal.page.as_ref().unwrap().panel_summary().unwrap();
            assert_eq!(summary["notes"], "C");
            assert_eq!(summary["notes_retry"], false);
        }
    }

    #[test]
    fn fx_tasks_r5_reverting_failed_note_to_acked_value_clears_retry_without_write() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["description"] = json!("Acked A");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal_bind_notes();
        let login = shell.cal_notes_login().unwrap();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));

        // Submit B and fail it -> failed draft B + Retry shown.
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_notes("Rejected B");
        let ticket_b = shell.cal.page.as_mut().unwrap().note_submitted("a", "Rejected B", "Acked A");
        let patch_b = TaskPatch::from_iter([("description".into(), json!("Rejected B"))]);
        let tok_b = shell.cal_begin_task_write("a", &patch_b).expect("note B token");
        shell.cal_note_finished(&login, ("a".into(), "Rejected B".into(), ticket_b), &Err("offline".into()));
        shell.cal_finish_task_write(tok_b, false);
        assert_eq!(shell.cal.page.as_ref().unwrap().panel_summary().unwrap()["notes_retry"], true);

        // User edits the note BACK to the acked value "Acked A" and closes.
        shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap().set_notes("Acked A");
        let close_act = shell.cal.page.as_mut().unwrap().close_task_panel();
        assert!(matches!(close_act, Act::Redraw), "reverting to acked value emits no server write, got {close_act:?}");
        shell.cal_task_act(close_act, Instant::now());

        // Reopening shows "Acked A" with Retry and failed draft B completely cleared.
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));
        let summary = shell.cal.page.as_ref().unwrap().panel_summary().unwrap();
        assert_eq!(summary["notes"], "Acked A");
        assert_eq!(summary["notes_retry"], false, "failed draft B and Retry cleared on revert to acked A");
        assert_eq!(shell.cal.events[0]["description"], "Acked A");
    }

    #[test]
    fn fx_tasks_r4_account_switch_before_batch_completion_preserves_note_retry() {
        let mut t = TaskServer::new("r4-account-switch-batch-notes", Some("b"));
        t.page().select_task(Some("b".into()));
        let target = t.page().tasks.iter().find(|item| item.id == "b").unwrap().tick_target.clone();
        t.page().task_panel.as_mut().unwrap().set_notes("Draft before switch");

        let patch = TaskPatch::from_iter([
            ("progress".into(), json!("completed")),
            ("description".into(), json!("Draft before switch")),
        ]);
        t.dispatch(Act::CompleteTask { id: "b".into(), target, patch, tab: false });

        // Switch accounts BEFORE the batch callback arrives (cal_reset drops CalUi fields except notes_by_login).
        let saved_events = t.shell.cal.events.clone();
        let saved_cals = t.shell.cal.cals.clone();
        t.shell.cal_reset();
        t.shell.session = Session::Demo { account: 1 };

        let completion = t.results.recv_timeout(Duration::from_secs(2)).expect("batch completion");
        assert!(completion.result.error.is_some());
        t.shell.cal_task_batch_landed(completion);

        // Switch back to the original live account: the failed note draft was NOT stranded and offers Retry.
        t.shell.session = Session::Live { client: t.client.clone() };
        t.shell.cal_reset();
        t.shell.cal.cals = saved_cals;
        t.shell.cal.events = saved_events;
        t.shell.cal.loaded = true;
        t.page().set_view(View::Tasks);
        t.shell.cal_sync();
        t.page().select_task(Some("b".into()));
        let summary = t.page().panel_summary().expect("reopened panel");
        assert_eq!(summary["notes_retry"], true, "failed batch note survives account switch and offers Retry");
        assert_eq!(summary["notes"], "Draft before switch");
    }

    #[test]
    fn fx_tasks_r4_trailing_whitespace_is_clean_after_ack() {
        let mut shell = task_tick_shell();
        Arc::make_mut(&mut shell.cal.events)[0]["title"] = json!("Original");
        Arc::make_mut(&mut shell.cal.events)[0]["description"] = json!("");
        shell.cal.page.as_mut().unwrap().set_view(View::Tasks);
        shell.cal_sync();
        shell.cal.page.as_mut().unwrap().select_task(Some("a".into()));

        // Edit title and notes with trailing whitespace / newline, flush, and dispatch.
        {
            let panel = shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap();
            panel.set_title("Trimmed title  ");
            panel.set_notes("Trimmed notes\n");
        }
        let act = shell.cal.page.as_mut().unwrap().panel_do(|_| {}).unwrap();
        shell.cal_task_act(act, Instant::now());

        let panel = shell.cal.page.as_ref().unwrap().task_panel.as_ref().unwrap();
        assert!(panel.is_clean(), "acked panel with trailing whitespace/newline is clean");
        assert!(!panel.title_edited(), "trailing space on acked title is not treated as edited");
        assert!(!panel.notes_edited(), "trailing newline on acked notes is not treated as edited");
    }

    #[test]
    fn backlog_unresolved_calendar_owner_stops_invitation() {
        let start = NaiveDateTime::parse_from_str("2026-12-28T10:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let cal = json!({"id":"team~cal","_acc":"team","_rid":"cal","_shared":true,"_owner":"Team",
            "name":"Team","myRights":{"mayReadItems":true,"mayWriteAll":true,"mayWriteOwn":true}});
        let mut ed = Editor::new_event(start, start + chrono::Duration::hours(1), false, &[cal],
            vec!["me@example.test".into()], "Etc/UTC".into(), Some("team~cal"));
        ed.set_title("Meeting");
        ed.add_guest_text("guest@example.test").unwrap();
        let fake = jmap::Client::fake("https://mx.test", "me", &[calendar::CAL, "urn:ietf:params:jmap:principals"], |calls| {
            if calls[0][0] == "Principal/get" { return Err("Unavailable".into()); }
            panic!("must not submit the meeting with an unverified organizer")
        });
        let msg = run_save(&fake, &ed.save_out().unwrap(), None, 0).unwrap_err();
        assert!(msg.contains("owner") && msg.contains("invitations"));
    }

    #[test]
    fn shared_calendar_run_save_organizes_as_owner_and_own_calendar_keeps_me() {
        let start = NaiveDateTime::parse_from_str("2026-12-28T10:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let end = NaiveDateTime::parse_from_str("2026-12-28T11:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let rights = json!({"mayReadFreeBusy": true, "mayReadItems": true, "mayWriteAll": true, "mayWriteOwn": true, "mayRSVP": true, "mayDelete": true});
        let own_cal = json!({"id": "c-own", "name": "Personal", "isDefault": true, "myRights": rights});
        let shared_cal = json!({"id": "alice-acc~c-shared", "_acc": "alice-acc", "_rid": "c-shared", "_shared": true, "_owner": "alice", "name": "Alice", "myRights": rights});
        let me = vec!["bob@barbican.test".to_string()];

        // Shared calendar whose _owner is bare "alice" (no @): run_save resolves via Principal/get.
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let log = captured.clone();
        let fake = jmap::Client::fake("https://mx.test", "bob-acc", &[calendar::CAL, "urn:ietf:params:jmap:principals"], move |calls| {
            log.lock().unwrap().push(calls.clone());
            let method = calls[0][0].as_str().unwrap();
            let body = match method {
                "Principal/get" => json!({"list": [{"id": "alice-acc", "type": "individual", "name": "alice", "description": "Alice", "email": "alice@barbican.test"}]}),
                "CalendarEvent/set" => json!({"created": {"e": {"id": "ev1"}}}),
                other => panic!("unexpected JMAP method {other}"),
            };
            Ok(vec![json!([method, body, calls[0][2]])])
        });
        let mut session = fake.session_snapshot();
        session["accounts"] = json!({"bob-acc": {"name": "bob@barbican.test"}, "alice-acc": {"name": "alice"}});
        fake.set_live_session(session);
        let mut ed = Editor::new_event(start, end, false, &[own_cal.clone(), shared_cal.clone()], me.clone(), "Etc/UTC".into(), Some("alice-acc~c-shared"));
        ed.set_title("Shared meeting");
        ed.add_guest_text("carol@barbican.test").unwrap();
        let out = ed.save_out().unwrap();
        run_save(&fake, &out, None, 0).unwrap();
        let calls = captured.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0][0][0], "Principal/get");
        let created = &calls[1][0][1]["create"]["e"];
        assert_eq!(calls[1][0][1]["accountId"], "alice-acc");
        assert_eq!(calls[1][0][1]["sendSchedulingMessages"], true);
        assert_eq!(created["organizerCalendarAddress"], "mailto:alice@barbican.test");
        let org = created["participants"].as_object().unwrap().values().find(|p| p["roles"]["owner"] == true).unwrap();
        assert_eq!(org["email"], "alice@barbican.test");
        assert_eq!(org["sentBy"], "mailto:bob@barbican.test");

        // A group named by its address organizes as itself: no delegate is written.
        let group_captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let group_log = group_captured.clone();
        let group_fake = jmap::Client::fake("https://mx.test", "bob-acc", &[calendar::CAL, "urn:ietf:params:jmap:principals"], move |calls| {
            group_log.lock().unwrap().push(calls.clone());
            let body = if calls[0][0] == "Principal/get" {
                json!({"list": [{"id": "team-acc", "type": "group", "name": "team@barbican.test", "description": "Team", "email": "team@barbican.test"}]})
            } else { json!({"created": {"e": {"id": "ev3"}}}) };
            Ok(vec![json!([calls[0][0], body, calls[0][2]])])
        });
        let team_cal = json!({"id": "team-acc~c-team", "_acc": "team-acc", "_rid": "c-team", "_shared": true, "_owner": "team@barbican.test", "name": "Team", "myRights": rights});
        let mut group_ed = Editor::new_event(start, end, false, &[own_cal.clone(), team_cal], me.clone(), "Etc/UTC".into(), Some("team-acc~c-team"));
        group_ed.set_title("Team meeting");
        group_ed.add_guest_text("carol@barbican.test").unwrap();
        run_save(&group_fake, &group_ed.save_out().unwrap(), None, 0).unwrap();
        let group_calls = group_captured.lock().unwrap();
        let team = &group_calls.last().unwrap()[0][1]["create"]["e"];
        assert_eq!(team["organizerCalendarAddress"], "mailto:team@barbican.test");
        assert!(team["participants"].as_object().unwrap().values().all(|p| p.get("sentBy").is_none()));

        // Own calendar: no Principal/get call, organized by bob with no sentBy.
        let own_captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let own_log = own_captured.clone();
        let own_fake = jmap::Client::fake("https://mx.test", "bob-acc", &[calendar::CAL, "urn:ietf:params:jmap:principals"], move |calls| {
            own_log.lock().unwrap().push(calls.clone());
            assert_eq!(calls[0][0], "CalendarEvent/set", "own calendar must not query Principal/get");
            Ok(vec![json!(["CalendarEvent/set", {"created": {"e": {"id": "ev2"}}}, calls[0][2]])])
        });
        let mut own_ed = Editor::new_event(start, end, false, &[own_cal, shared_cal], me, "Etc/UTC".into(), Some("c-own"));
        own_ed.set_title("Own meeting");
        own_ed.add_guest_text("carol@barbican.test").unwrap();
        let own_out = own_ed.save_out().unwrap();
        run_save(&own_fake, &own_out, None, 0).unwrap();
        let own_created = &own_captured.lock().unwrap()[0][0][1]["create"]["e"];
        assert_eq!(own_created["organizerCalendarAddress"], "mailto:bob@barbican.test");
        let own_org = own_created["participants"].as_object().unwrap().values().find(|p| p["roles"]["owner"] == true).unwrap();
        assert_eq!(own_org["email"], "bob@barbican.test");
        assert!(own_org.get("sentBy").is_none());
    }

    #[test]
    #[ignore = "requires the loopback Stalwart alice/bob test accounts"]
    fn live_shared_calendar_meeting_organizer() {
        let alice_pw = std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("MDMAIL_TEST_ALICE_PASSWORD");
        let bob_pw = std::env::var("MDMAIL_TEST_BOB_PASSWORD").expect("MDMAIL_TEST_BOB_PASSWORD");
        let alice = crate::live_stalwart::connect("alice@barbican.test", &alice_pw);
        let bob = crate::live_stalwart::connect("bob@barbican.test", &bob_pw);
        let alice_acc = alice.account_for(calendar::CAL);
        let bob_acc = bob.account_for(calendar::CAL);
        let tag = format!("shared-org-{}", chrono::Utc::now().timestamp_millis());
        let share_path = format!("shareWith/{bob_acc}");

        let created_cal = alice.call(json!([["Calendar/set", {
            "accountId": alice_acc,
            "create": {"shared": {"name": format!("Shared {tag}"), "isVisible": true}}
        }, "c"]])).expect("Alice creates temporary calendar");
        let cal_id = created_cal[0][1]["created"]["shared"]["id"].as_str()
            .expect("created calendar id").to_string();

        struct Cleanup<'a> {
            alice: &'a jmap::Client,
            bob: &'a jmap::Client,
            alice_acc: String,
            bob_acc: String,
            cal_id: String,
            share_path: String,
            tag: String,
            bob_uids: std::cell::RefCell<Vec<String>>,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                for uid in self.bob_uids.borrow().iter() {
                    if let Ok(ids) = self.bob.query_all("CalendarEvent/query", &self.bob_acc, json!({"filter": {"uid": uid}})) {
                        if !ids.is_empty() {
                            let _ = self.bob.call(json!([["CalendarEvent/set", {
                                "accountId": self.bob_acc, "sendSchedulingMessages": false, "destroy": ids
                            }, "db"]]));
                        }
                    }
                }
                for (client, label) in [(self.bob, "bob"), (self.alice, "alice")] {
                    if let Ok(ids) = client.query_all("Email/query", &client.account, json!({"filter": {"text": self.tag}})) {
                        if !ids.is_empty() {
                            let _ = client.call(json!([["Email/set", {"accountId": client.account, "destroy": ids}, "dm"]]));
                            eprintln!("cleanup: removed {} test email(s) from {label}", ids.len());
                        }
                    }
                }
                if let Ok(r) = self.bob.call(json!([["ShareNotification/query", {"accountId": self.bob.account}, "nq"]])) {
                    if let Some(ids) = r[0][1]["ids"].as_array().filter(|a| !a.is_empty()) {
                        let _ = self.bob.call(json!([["ShareNotification/set", {"accountId": self.bob.account, "destroy": ids}, "nd"]]));
                    }
                }
                let _ = self.alice.call(json!([["Calendar/set", {
                    "accountId": self.alice_acc, "update": {&self.cal_id: {&self.share_path: Value::Null}}
                }, "unshare"]]));
                let _ = self.alice.call(json!([["Calendar/set", {
                    "accountId": self.alice_acc, "destroy": [&self.cal_id], "onDestroyRemoveEvents": true
                }, "dc"]]));
            }
        }
        let cleanup = Cleanup {
            alice: &alice, bob: &bob, alice_acc: alice_acc.clone(), bob_acc: bob_acc.clone(),
            cal_id: cal_id.clone(), share_path: share_path.clone(), tag: tag.clone(),
            bob_uids: std::cell::RefCell::new(Vec::new()),
        };

        let rights = json!({
            "mayReadFreeBusy": true, "mayReadItems": true, "mayWriteAll": true, "mayWriteOwn": true,
            "mayUpdatePrivate": true, "mayRSVP": true, "mayShare": false, "mayDelete": true
        });
        let grant = alice.call(json!([["Calendar/set", {
            "accountId": alice_acc, "update": {&cal_id: {&share_path: rights}}
        }, "share"]])).expect("Alice shares calendar with Bob");
        assert!(grant[0][1]["updated"].get(&cal_id).is_some(), "calendar share failed: {}", grant[0][1]);

        crate::live_stalwart::refresh(&bob).expect("refresh Bob's session after share");
        let bob_session = bob.session_snapshot();
        let owner_from_server = cal_editor::fetch_account_owner(&bob, &alice_acc);
        eprintln!("Bob session entry for Alice ({alice_acc}): {}", bob_session["accounts"][&alice_acc]);
        eprintln!("fetch_account_owner(&bob, &alice_acc) = {owner_from_server:?}");

        let day = chrono::Utc::now().date_naive() + chrono::Duration::days(3);
        let start = day.and_hms_opt(10, 0, 0).unwrap();
        let end = day.and_hms_opt(11, 0, 0).unwrap();

        // 1. Old-organizer probe: Bob creates a meeting in Alice's shared calendar with Bob as
        // organizer and Alice as guest, to settle what Stalwart does with the old organizer.
        let old_uid = format!("old-org-{tag}");
        let old_title = format!("Old organizer probe {tag}");
        let old_ev = json!({
            "@type": "Event", "uid": old_uid, "title": old_title,
            "start": recurrence::fmt_local(start), "duration": "PT1H", "timeZone": "Etc/UTC",
            "calendarIds": {&cal_id: true},
            "organizerCalendarAddress": "mailto:bob@barbican.test",
            "participants": {
                "o": {"@type": "Participant", "email": "bob@barbican.test", "calendarAddress": "mailto:bob@barbican.test",
                    "roles": {"owner": true}, "participationStatus": "accepted", "scheduleAgent": "server", "expectReply": false, "kind": "individual"},
                "a": {"@type": "Participant", "email": "alice@barbican.test", "calendarAddress": "mailto:alice@barbican.test",
                    "roles": {"attendee": true}, "participationStatus": "needs-action", "scheduleAgent": "server", "expectReply": true, "kind": "individual"}
            }
        });
        let old_res = bob.request(json!([["CalendarEvent/set", {
            "accountId": alice_acc, "sendSchedulingMessages": true, "create": {"old": old_ev}
        }, "old"]])).expect("old-organizer CalendarEvent/set request");
        if let Some(old_id) = old_res[0][1]["created"]["old"]["id"].as_str() {
            let stored = alice.get_all("CalendarEvent/get", &alice_acc, &[json!(old_id)], None).unwrap_or_default();
            let stored_info = stored.first().map(|e| json!({
                "organizerCalendarAddress": e["organizerCalendarAddress"], "isOrigin": e["isOrigin"], "participants": e["participants"]
            }));
            std::thread::sleep(std::time::Duration::from_secs(3));
            let alice_mail = alice.query_all("Email/query", &alice.account, json!({"filter": {"text": &old_title}})).unwrap_or_default();
            eprintln!("OLD ORGANIZER (bob in alice's shared cal): created id={old_id}, stored={stored_info:?}, invitation emails delivered to alice={}", alice_mail.len());
        } else {
            eprintln!("OLD ORGANIZER (bob in alice's shared cal): server refused create: {}", old_res[0][1]);
        }

        // 2. Fixed path: Bob creates a meeting in Alice's shared calendar through mdmail's own
        // Editor + run_save, with bob@barbican.test (a real fixture mailbox) as guest.
        let shared_cal_id = calendar::ns(&bob_acc, &alice_acc, &cal_id);
        let owner_name = bob_session["accounts"][&alice_acc]["name"].as_str().unwrap_or("").to_string();
        let mut shared_cal = json!({
            "id": shared_cal_id, "_rid": cal_id, "_acc": alice_acc, "_shared": true, "_owner": owner_name,
            "name": format!("Shared {tag}"), "myRights": rights
        });
        if let Some(owner) = &owner_from_server {
            if let Some(email) = owner.emails.first() { shared_cal["_ownerEmail"] = json!(email); }
        }
        let mut ed = Editor::new_event(start, end, false, &[shared_cal], cal_editor::me(&bob), "Etc/UTC".into(), Some(&shared_cal_id));
        let title = format!("Shared organizer {tag}");
        ed.set_title(&title);
        ed.add_guest_text("bob@barbican.test").expect("delegate can invite themselves when owner organizes");
        let out = ed.save_out().expect("editor produced valid save output");
        assert_eq!(out.form.organizer_on_behalf.as_ref().map(|o| o.email.as_str()), Some("alice@barbican.test"),
            "editor must select Alice as organizer on behalf");
        run_save(&bob, &out, None, 0).expect("run_save creates meeting in Alice's shared calendar");

        let alice_ids = alice.query_all("CalendarEvent/query", &alice_acc, json!({"filter": {"inCalendar": &cal_id}})).expect("query Alice's shared calendar");
        let alice_events = alice.get_all("CalendarEvent/get", &alice_acc, &alice_ids, None).expect("get Alice's shared calendar events");
        let created = alice_events.iter().find(|e| e["title"] == title.as_str())
            .expect("created meeting must exist in Alice's shared calendar");
        let created_uid = created["uid"].as_str().expect("created event uid").to_string();
        cleanup.bob_uids.borrow_mut().push(created_uid.clone());
        eprintln!("NEW ORGANIZER (mdmail run_save): stored in alice's cal: uid={created_uid}, organizerCalendarAddress={}, isOrigin={}, participants={}",
            created["organizerCalendarAddress"], created["isOrigin"], created["participants"]);
        assert_eq!(created["organizerCalendarAddress"].as_str().map(|s| s.to_lowercase()), Some("mailto:alice@barbican.test".into()));
        assert_eq!(created["isOrigin"], true);
        assert!(cal_editor::user_organizes(created, &cal_editor::me(&bob)), "Bob can change it later and tell the guests");

        // Wait for the iTIP invitation email to arrive in Bob's mailbox and check its organizer.
        let mut invite_email: Option<Value> = None;
        for _ in 0..30 {
            let ids = bob.query_all("Email/query", &bob.account, json!({"filter": {"text": &title}})).unwrap_or_default();
            if let Some(id) = ids.first().and_then(Value::as_str) {
                let got = bob.call(json!([["Email/get", {
                    "accountId": bob.account, "ids": [id],
                    "properties": ["id", "from", "to", "subject", "attachments", "textBody", "htmlBody"]
                }, "eg"]])).expect("read invitation email");
                if let Some(msg) = got[0][1]["list"].as_array().and_then(|l| l.first()) {
                    invite_email = Some(msg.clone());
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let bob_cal_ids = bob.query_all("CalendarEvent/query", &bob_acc, json!({"filter": {"uid": &created_uid}})).unwrap_or_default();
        let bob_cal_copy = if !bob_cal_ids.is_empty() {
            bob.get_all("CalendarEvent/get", &bob_acc, &bob_cal_ids, None).ok().and_then(|mut v| v.pop())
        } else { None };
        eprintln!("Bob's calendar copy for uid={created_uid}: {:?}", bob_cal_copy.as_ref().map(|e| json!({
            "organizerCalendarAddress": e["organizerCalendarAddress"], "participants": e["participants"]
        })));
        let msg = invite_email.expect("invitation email must arrive in Bob's mailbox");
        eprintln!("Invitation email in Bob's mailbox: from={}, subject={}", msg["from"], msg["subject"]);
        let part = crate::invite::find_part(&msg).expect("invitation email must contain a calendar part");
        let blob_id = part["blobId"].as_str().expect("calendar part blobId");
        let raw_ics = bob.download(blob_id, "invite.ics", "text/calendar").ok().map(|b| String::from_utf8_lossy(&b).to_string());
        if let Some(ics) = &raw_ics {
            let org_line = ics.lines().find(|l| l.to_ascii_uppercase().starts_with("ORGANIZER")).unwrap_or("(no ORGANIZER line)");
            eprintln!("Received .ics ORGANIZER line: {org_line}");
        }
        let (parsed_ev, method) = crate::invite::parse(&bob, blob_id).expect("parse invitation part");
        let org = crate::invite::organizer(&parsed_ev);
        eprintln!("Parsed invitation: method={method:?}, organizer={org:?}");
        assert_eq!(method, crate::invite::Method::Request);
        assert_eq!(org.map(|(_, email)| email), Some("alice@barbican.test".into()),
            "received invitation must be organized by Alice (the shared calendar's owner)");

        drop(cleanup);
        let remaining = alice.call(json!([["Calendar/get", {"accountId": alice_acc, "ids": [&cal_id]}, "check"]])).unwrap();
        assert!(remaining[0][1]["list"].as_array().is_some_and(Vec::is_empty), "temporary calendar must be cleaned up");
        eprintln!("PASS live_shared_calendar_meeting_organizer: invitation arrived organized by alice@barbican.test and fixture cleaned up");
    }
}

/// Whether a move of occurrence `id` in `scope` (0 this one, 1 this and following, 2 all) can be undone: a
/// series' own occurrences only (a plain event has no occurrences to lose).
fn move_undoable(id: &str, scope: i32) -> bool {
    match calendar::rid_of(id) { Some(_) => scope == 0, None => true }
}

#[cfg(test)]
mod undo_tests {
    use super::move_undoable;

    #[test]
    fn only_a_move_that_can_be_found_again_offers_undo() {
        assert!(move_undoable("e", 2), "a plain event moves back by its id");
        assert!(move_undoable("s|2040-02-07T09:00:00", 0), "one occurrence is an override with the same id");
        assert!(!move_undoable("s|2040-02-07T09:00:00", 2), "a whole series gets new occurrence ids");
        assert!(!move_undoable("s|2040-02-07T09:00:00", 1), "this and following splits the series");
    }

    #[test]
    fn cal_card_meta_excludes_organiser_from_guest_counts_and_avatars() {
        use serde_json::json;
        let me = vec!["robin@example.com".to_string()];
        let part = |name: &str, email: &str, status: &str, owner: bool| json!({
            "name": name, "calendarAddress": format!("mailto:{email}"),
            "roles": if owner { json!({"owner": true, "attendee": true}) } else { json!({"attendee": true}) },
            "participationStatus": status
        });
        // Organiser + 4 attendees => 4 guests (not 5), matching the 4 attendee avatars
        let ev = json!({
            "id": "e1",
            "organizerCalendarAddress": "mailto:ada@example.com",
            "participants": {
                "p1": part("Ada Fernwood", "ada@example.com", "accepted", true),
                "p2": part("Basil Quarry", "basil@example.com", "accepted", false),
                "p3": part("Delia Marsh", "delia@example.com", "tentative", false),
                "p4": part("Lena Sorrel", "lena@example.com", "accepted", false),
                "p5": part("Robin Ashgrove", "robin@example.com", "needs-action", false),
            }
        });
        let m = super::cal_card_meta(&ev, &me);
        assert_eq!(m.organiser, Some(("Ada Fernwood".into(), false)));
        assert_eq!(m.other_guests.len(), 4);
        assert_eq!(m.guests_line, "4 guests: 2 accepted, 1 maybe, 1 waiting");

        // Organiser-only event => no guests, no "1 guest"
        let solo = json!({
            "id": "e2",
            "organizerCalendarAddress": "mailto:robin@example.com",
            "participants": {
                "p1": part("Robin Ashgrove", "robin@example.com", "accepted", true)
            }
        });
        let ms = super::cal_card_meta(&solo, &me);
        assert_eq!(ms.organiser, Some(("Robin Ashgrove".into(), true)));
        assert!(ms.other_guests.is_empty());
        assert!(ms.guests_line.is_empty());
    }

    #[test]
    fn mc1a_all_events_rsvp_resolves_against_master_and_refuses_occurrence_only_attendee() {
        use super::*;
        use crate::ui::window::status::{StatusAction, UndoOp};
        use serde_json::json;

        let mut shell = Shell::new(true);
        shell.cal_reset();
        shell.session = Session::Demo { account: 0 };
        let me = shell.cal_me();
        let me_addr = me[0].clone();
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        let rid = "2026-11-26T09:30:00";

        let series = json!({
            "@type": "Event", "id": "s1", "title": "Weekly sync", "start": "2026-11-19T09:30:00",
            "duration": "PT1H", "calendarIds": {"c1": true},
            "recurrenceRules": [{"frequency": "weekly"}],
            "participants": {
                "o": {"name": "Ada", "calendarAddress": "mailto:ada@example.com", "roles": {"owner": true}},
                "m": {"name": "Me", "calendarAddress": format!("mailto:{me_addr}"), "roles": {"attendee": true}, "participationStatus": "accepted"}
            },
            "recurrenceOverrides": {
                (rid): {"participants/m/participationStatus": "tentative"}
            }
        });
        let occ_only = json!({
            "@type": "Event", "id": "s2", "title": "Guest once", "start": "2026-11-19T11:00:00",
            "duration": "PT1H", "calendarIds": {"c1": true},
            "recurrenceRules": [{"frequency": "weekly"}],
            "participants": {
                "o": {"name": "Ada", "calendarAddress": "mailto:ada@example.com", "roles": {"owner": true}}
            },
            "recurrenceOverrides": {
                (rid): {"participants/extra": {"name": "Me", "calendarAddress": format!("mailto:{me_addr}"), "roles": {"attendee": true}, "participationStatus": "needs-action"}}
            }
        });
        shell.cal.cals = vec![json!({"id": "c1", "name": "Work", "myRights": {"mayWriteAll": true, "mayRSVP": true}})];
        shell.cal.events = Arc::new(vec![series, occ_only]);
        shell.cal.loaded = true;
        let mut page = Page::new(day, day.and_hms_opt(9, 0, 0).unwrap());
        page.set_view(View::Week);
        page.cals = vec![CalInfo { id: "c1".into(), name: "Work".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
        shell.cal.page = Some(page);
        shell.cal_expand();

        // Master permission map: s1 allows All events, s2 (occurrence-only attendee) does NOT
        let p = shell.cal.page.as_ref().unwrap();
        assert_eq!(p.rsvp_master_ok.get("s1"), Some(&true));
        assert_eq!(p.rsvp_master_ok.get("s2"), Some(&false));

        // Decline All events on s1 (master was "accepted", occurrence was "tentative"):
        // master becomes "declined", Undo captures master's "accepted" (NOT occurrence's "tentative")!
        shell.cal_apply_rsvp(format!("s1|{rid}"), "declined".into(), None, 2);
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "declined");
        let undo_op = match shell.status.action() {
            Some(StatusAction::Undo { op, .. }) => op.clone(),
            other => panic!("expected Undo action, got {other:?}"),
        };
        assert!(matches!(&undo_op, UndoOp::CalendarRsvp { id, rid: None, scope: 2, pid, status, note: None, expected_status, expected_note }
            if id == "s1" && pid == "m" && status == "accepted" && expected_status == "declined" && expected_note.is_empty()), "unexpected undo: {undo_op:?}");
        if let UndoOp::CalendarRsvp { id, rid, scope, pid, status, note, expected_status, expected_note } = undo_op {
            shell.cal_undo_rsvp(id, rid, scope, pid, status, note, expected_status, expected_note);
        }
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "accepted", "Undo restored master's accepted, not occurrence's tentative");
        assert_eq!(shell.status.text(), "Reply undone.", "MC-1f: demo Undo must succeed once and show success status");
        assert_eq!(shell.status.kind(), crate::ui::window::status::StatusKind::Success);

        // Scope 2 ("All events") on s2 (occurrence-only attendee) is refused and does not touch master
        let before = shell.cal.events[1].clone();
        shell.cal_apply_rsvp(format!("s2|{rid}"), "declined".into(), None, 2);
        assert_eq!(shell.cal.events[1], before, "occurrence-only attendee must not write invalid master update");
        assert!(shell.status.text().contains("cannot answer this series"));
    }

    #[test]
    fn mc2a_card_meta_and_details_use_physical_location_not_virtual_and_honour_overrides() {
        use super::*;
        use serde_json::json;

        let mut shell = Shell::new(true);
        shell.cal_reset();
        shell.session = Session::Demo { account: 0 };
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        let rid = "2026-11-26T09:30:00";

        let series = json!({
            "@type": "Event", "id": "s1", "title": "Sync", "start": "2026-11-19T09:30:00",
            "duration": "PT1H", "calendarIds": {"c1": true},
            "recurrenceRules": [{"frequency": "weekly"}],
            "locations": {"l1": {"@type": "Location", "name": "Room 2"}},
            "recurrenceOverrides": {(rid): {"locations/l1/name": "Room 9"}}
        });
        let online_only = json!({
            "@type": "Event", "id": "o1", "title": "Remote", "start": "2026-11-26T14:00:00",
            "duration": "PT1H", "calendarIds": {"c1": true},
            "virtualLocations": {"v1": {"@type": "VirtualLocation", "uri": "https://meet.example.com/only"}}
        });
        shell.cal.cals = vec![json!({"id": "c1", "name": "Work", "myRights": {"mayWriteAll": true}})];
        shell.cal.events = Arc::new(vec![series, online_only]);
        shell.cal.loaded = true;
        let mut page = Page::new(day, day.and_hms_opt(9, 0, 0).unwrap());
        page.set_view(View::Week);
        page.cals = vec![CalInfo { id: "c1".into(), name: "Work".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
        shell.cal.page = Some(page);
        shell.cal_expand();

        let p = shell.cal.page.as_ref().unwrap();
        assert_eq!(p.card_meta[&format!("s1|{rid}")].location, "Room 9");
        assert_eq!(p.card_meta["o1"].location, "", "online-only card_meta must have no physical room");
        assert_eq!(p.card_meta["o1"].meeting_link.as_deref(), Some("https://meet.example.com/only"));

        let d_occ = shell.cal_details(&format!("s1|{rid}")).unwrap();
        assert_eq!(d_occ.location, "Room 9");
        assert_eq!(d_occ.physical_location.as_deref(), Some("Room 9"));
        let d_online = shell.cal_details("o1").unwrap();
        assert_eq!(d_online.location, "https://meet.example.com/only", "MC-2b: Day details keeps online meeting address for display");
        assert_eq!(d_online.physical_location.as_deref(), Some(""), "online-only Details physical_location stays empty for card map/address logic");
        assert_eq!(d_online.meeting_link.as_deref(), Some("https://meet.example.com/only"));
    }

    #[test]
    fn mc1c_mc1e_mc4a_undo_conflict_day_details_scope_and_shared_guest_count() {
        use super::*;
        use crate::ui::window::status::{StatusAction, UndoOp};
        use serde_json::json;

        let mut shell = Shell::new(true);
        shell.cal_reset();
        shell.session = Session::Demo { account: 0 };
        let me_addr = shell.cal_me()[0].clone();
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
        let rid = "2026-11-26T09:30:00";

        let part = |name: &str, email: &str, status: &str, owner: bool| json!({
            "name": name, "calendarAddress": format!("mailto:{email}"),
            "roles": if owner { json!({"owner": true, "attendee": true}) } else { json!({"attendee": true}) },
            "participationStatus": status
        });
        // Series master is needs-action, this occurrence is already accepted; organiser + 4 attendees
        let series = json!({
            "@type": "Event", "id": "s1", "title": "Weekly sync", "start": "2026-11-19T09:30:00",
            "duration": "PT1H", "calendarIds": {"c1": true},
            "recurrenceRules": [{"frequency": "weekly"}],
            "organizerCalendarAddress": "mailto:ada@example.com",
            "participants": {
                "o": part("Ada Fernwood", "ada@example.com", "accepted", true),
                "p2": part("Basil Quarry", "basil@example.com", "accepted", false),
                "p3": part("Delia Marsh", "delia@example.com", "tentative", false),
                "p4": part("Lena Sorrel", "lena@example.com", "accepted", false),
                "m": part("Me", &me_addr, "needs-action", false),
            },
            "recurrenceOverrides": {
                (rid): {"participants/m/participationStatus": "accepted"}
            }
        });
        shell.cal.cals = vec![json!({"id": "c1", "name": "Work", "myRights": {"mayWriteAll": true, "mayRSVP": true}})];
        shell.cal.events = Arc::new(vec![series]);
        shell.cal.loaded = true;
        let mut page = Page::new(day, day.and_hms_opt(9, 0, 0).unwrap());
        page.set_view(View::Day);
        page.cals = vec![CalInfo { id: "c1".into(), name: "Work".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
        shell.cal.page = Some(page);
        shell.cal_expand();

        let occ_id = format!("s1|{rid}");
        // MC-4a: Day details and meeting card report the exact same guest count (4, excluding organiser)
        let details = shell.cal_details(&occ_id).unwrap();
        let meta = shell.cal.page.as_ref().unwrap().card_meta[&occ_id].clone();
        assert_eq!(meta.guest_count, 4);
        assert_eq!(details.guest_count(), 4);
        assert_eq!(details.guest_heading(), "4 guests");
        assert!(meta.guests_line.starts_with("4 guests:"));
        assert_eq!(details.guests_line, meta.guests_line);

        // MC-1e: Day details Accept on an already-accepted occurrence opens scope dialog instead of blocking
        shell.cal.page.as_mut().unwrap().details = Some(details);
        let first_act = shell.cal.page.as_mut().unwrap().rsvp_answer_for_test(0);
        assert!(matches!(first_act, Act::Redraw), "recurring occurrence must ask scope before saying unchanged: {first_act:?}");
        assert!(shell.cal.page.as_ref().unwrap().has_ask());
        // Choosing "This event" (0) says already answered and writes nothing
        let act_this = shell.cal.page.as_mut().unwrap().answer(0);
        if let Act::Rsvp(id, st, note, scope) = act_this {
            shell.cal_apply_rsvp(id, st, note, scope);
        } else { panic!("expected Act::Rsvp(.., 0), got {act_this:?}"); }
        assert_eq!(shell.status.text(), "That is your answer already.");
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "needs-action", "master still needs-action");

        // Choosing "All events" (2) succeeds against master!
        let _ = shell.cal.page.as_mut().unwrap().rsvp_answer_for_test(0);
        let act_all = shell.cal.page.as_mut().unwrap().answer(2);
        if let Act::Rsvp(id, st, note, scope) = act_all {
            shell.cal_apply_rsvp(id, st, note, scope);
        } else { panic!("expected Act::Rsvp(.., 2), got {act_all:?}"); }
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "accepted");

        // MC-1c: Another device changes master reply to "tentative" before Undo -> Undo refuses and keeps "tentative"
        let undo_op = match shell.status.action() {
            Some(StatusAction::Undo { op, .. }) => op.clone(),
            other => panic!("expected Undo action, got {other:?}"),
        };
        Arc::make_mut(&mut shell.cal.events)[0]["participants"]["m"]["participationStatus"] = json!("tentative");
        if let UndoOp::CalendarRsvp { id, rid, scope, pid, status, note, expected_status, expected_note } = undo_op {
            shell.cal_undo_rsvp(id, rid, scope, pid, status, note, expected_status, expected_note);
        }
        assert!(shell.status.text().contains("changed elsewhere"), "expected conflict warning, got {:?}", shell.status.text());
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "tentative", "newer reply preserved");
    }

    #[test]
    fn mc3a_window_wheel_scrolls_preview_in_same_direction_as_grid() {
        use super::*;
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        let mut page = Page::new(day, day.and_hms_opt(9, 0, 0).unwrap());
        page.set_view(View::Week);
        page.cals = vec![CalInfo { id: "c1".into(), name: "Work".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
        page.occs = vec![calendar::Occ {
            id: "e".into(), base: "e".into(), rid: None, title: "Design call".into(),
            start: day.and_hms_opt(10, 0, 0).unwrap(), end: day.and_hms_opt(11, 0, 0).unwrap(),
            all_day: false, calendar: "c1".into(), location: "North Building, Level 3, Conference Room 14".into(),
            kind: 0, done: false,
        }];
        page.details = Some(Details {
            id: "e".into(), title: "Design call".into(), calendar: "Work".into(),
            physical_location: Some("North Building, Level 3, Conference Room 14".into()),
            meeting_link: Some("https://meet.example.com/design-call".into()),
            rsvp: Some("needs-action".into()),
            organiser: Some(("Ada Fernwood".into(), false)),
            other_guests: vec!["Basil Quarry".into(), "Delia Marsh".into()],
            guests_line: "2 guests: 1 accepted, 1 waiting".into(),
            notes: "Dry run of the new onboarding flow, then the open questions and follow-up actions.".into(),
            editable: true,
            ..Details::default()
        });
        let draw_narrow = |p: &mut Page| {
            let mut bmp = mdshared_text::Bitmap::new(520, 480);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let mut painter = mdshared_ui::gfx::Painter::new(&mut bmp, &mut gfx, 1.0);
            let mut m = crate::ui::metrics::Metrics::DEFAULT;
            m.text_scale = 1.5; m.text *= 1.5; m.text_small *= 1.5; m.text_caption *= 1.5; m.text_title *= 1.5;
            p.draw(&mut painter, &crate::ui::metrics::Colours::new(false), Rect::new(0.0, 40.0, 0.0, 440.0),
                Rect::new(0.0, 40.0, 520.0, 440.0), Rect::new(0.0, 0.0, 520.0, 480.0), &m, false);
        };
        draw_narrow(&mut page);

        // 1. Winit scroll-down (dy = -48.0) on the calendar grid increases grid scroll
        let grid_before = page.scroll_extent().offset;
        Shell::cal_wheel_page(&mut page, 0.0, -48.0);
        assert!(page.scroll_extent().offset > grid_before, "winit dy=-48 scrolls grid down");

        // 2. Same winit scroll-down (dy = -48.0) over the open preview card increases preview scroll (same direction!)
        page.click_event("e", 1);
        draw_narrow(&mut page);
        let (px, py) = {
            let r = page.preview_rect_for_test().unwrap();
            (r.cx(), r.cy())
        };
        page.pointer_move(px, py);
        let pv_before = page.preview_scroll_for_test().unwrap();
        Shell::cal_wheel_page(&mut page, 0.0, -48.0);
        let pv_after_down = page.preview_scroll_for_test().unwrap();
        assert!(pv_after_down > pv_before, "winit dy=-48 must scroll preview card DOWN ({pv_before} -> {pv_after_down})");

        // 3. Winit scroll-up (dy = +48.0) scrolls preview card back UP
        Shell::cal_wheel_page(&mut page, 0.0, 48.0);
        let pv_after_up = page.preview_scroll_for_test().unwrap();
        assert!(pv_after_up < pv_after_down, "winit dy=+48 must scroll preview card UP ({pv_after_down} -> {pv_after_up})");
    }

    #[test]
    fn mc1f_mc1g_demo_undo_succeeds_and_syncs_rsvp_note_preserving_unsent_edits() {
        use super::*;
        use crate::ui::window::status::{StatusAction, StatusKind, UndoOp};
        use serde_json::json;

        let mut shell = Shell::new(true);
        shell.cal_reset();
        shell.session = Session::Demo { account: 0 };
        let me_addr = shell.cal_me()[0].clone();
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();

        let invite = json!({
            "@type": "Event", "id": "e1", "title": "Design review", "start": "2026-11-26T10:00:00",
            "duration": "PT1H", "calendarIds": {"c1": true},
            "organizerCalendarAddress": "mailto:ada@example.com",
            "participants": {
                "o": {"name": "Ada", "calendarAddress": "mailto:ada@example.com", "roles": {"owner": true}},
                "m": {"name": "Me", "calendarAddress": format!("mailto:{me_addr}"), "roles": {"attendee": true}, "participationStatus": "needs-action"}
            }
        });
        shell.cal.cals = vec![json!({"id": "c1", "name": "Work", "myRights": {"mayWriteAll": true, "mayRSVP": true}})];
        shell.cal.events = Arc::new(vec![invite]);
        shell.cal.loaded = true;
        let page = Page::new(day, day.and_hms_opt(9, 0, 0).unwrap());
        shell.cal.page = Some(page);
        shell.cal_sync();
        shell.cal.page.as_mut().unwrap().set_view(View::Day);
        shell.cal_expand();
        let details = shell.cal_details("e1").unwrap();
        {
            let p = shell.cal.page.as_mut().unwrap();
            p.sel = Some("e1".into());
            p.details = Some(details);
        }

        let draw_day = |sh: &mut Shell| {
            let mut bmp = mdshared_text::Bitmap::new(1200, 700);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let mut painter = mdshared_ui::gfx::Painter::new(&mut bmp, &mut gfx, 1.0);
            let m = crate::ui::metrics::Metrics::DEFAULT;
            sh.cal.page.as_mut().unwrap().draw(&mut painter, &crate::ui::metrics::Colours::new(false),
                Rect::new(0.0, 40.0, 200.0, 660.0), Rect::new(200.0, 40.0, 1000.0, 660.0), Rect::new(0.0, 0.0, 1200.0, 700.0), &m, false);
        };
        draw_day(&mut shell);

        // 1. Reply with a comment ("Late 10m") via Day details
        shell.cal.page.as_mut().unwrap().rsvp_note.field_mut().set_text("Late 10m");
        match shell.cal.page.as_mut().unwrap().rsvp_answer_for_test(0) {
            Act::Rsvp(id, st, note, scope) => {
                assert_eq!(note.as_deref(), Some("Late 10m"));
                shell.cal_apply_rsvp(id, st, note, scope);
            }
            other => panic!("expected Act::Rsvp, got {other:?}"),
        }
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "accepted");
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationComment"], "Late 10m");
        draw_day(&mut shell);

        // 2. Undo in demo mode: must succeed once (MC-1f) and sync the Day details note field back to "" (MC-1g)
        let undo_op = match shell.status.action() {
            Some(StatusAction::Undo { op, .. }) => op.clone(),
            other => panic!("expected Undo action, got {other:?}"),
        };
        if let UndoOp::CalendarRsvp { id, rid, scope, pid, status, note, expected_status, expected_note } = undo_op {
            shell.cal_undo_rsvp(id, rid, scope, pid, status, note, expected_status, expected_note);
        }
        assert_eq!(shell.status.text(), "Reply undone.", "MC-1f: demo Undo must report success, not conflict");
        assert_eq!(shell.status.kind(), StatusKind::Success);
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "needs-action");
        assert!(shell.cal.events[0]["participants"]["m"].get("participationComment").is_none());
        assert_eq!(shell.cal.page.as_ref().unwrap().rsvp_note.text(), "", "MC-1g: undone comment cleared from note field");
        draw_day(&mut shell);

        // 3. Another reply (Maybe) after Undo must NOT resend the undone comment
        match shell.cal.page.as_mut().unwrap().rsvp_answer_for_test(1) {
            Act::Rsvp(id, st, note, scope) => {
                assert_eq!(st, "tentative");
                assert_eq!(note, None, "MC-1g: next reply after Undo must not resend the undone comment");
                shell.cal_apply_rsvp(id, st, note, scope);
            }
            other => panic!("expected Act::Rsvp(tentative), got {other:?}"),
        }
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "tentative");
        assert!(shell.cal.events[0]["participants"]["m"].get("participationComment").is_none());

        // 4. Reply with comment, type a genuinely unsent edit, then Undo -> unsent edit must be preserved!
        shell.cal.page.as_mut().unwrap().rsvp_note.field_mut().set_text("Joining late");
        match shell.cal.page.as_mut().unwrap().rsvp_answer_for_test(0) {
            Act::Rsvp(id, st, note, scope) => shell.cal_apply_rsvp(id, st, note, scope),
            other => panic!("expected Act::Rsvp(accepted), got {other:?}"),
        }
        draw_day(&mut shell);
        shell.cal.page.as_mut().unwrap().rsvp_note.field_mut().set_text("Actually on time");
        let undo_op2 = match shell.status.action() {
            Some(StatusAction::Undo { op, .. }) => op.clone(),
            other => panic!("expected Undo action, got {other:?}"),
        };
        if let UndoOp::CalendarRsvp { id, rid, scope, pid, status, note, expected_status, expected_note } = undo_op2 {
            shell.cal_undo_rsvp(id, rid, scope, pid, status, note, expected_status, expected_note);
        }
        assert_eq!(shell.status.text(), "Reply undone.");
        assert_eq!(shell.status.kind(), StatusKind::Success);
        assert_eq!(shell.cal.events[0]["participants"]["m"]["participationStatus"], "tentative");
        assert!(shell.cal.events[0]["participants"]["m"].get("participationComment").is_none());
        assert_eq!(shell.cal.page.as_ref().unwrap().rsvp_note.text(), "Actually on time", "genuinely unsent edit must be kept");
        draw_day(&mut shell);
        assert_eq!(shell.cal.page.as_ref().unwrap().rsvp_note.text(), "Actually on time", "unsent edit stays kept across redraw");
    }
}
