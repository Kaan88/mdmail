//! The Tasks view's side panel (mockup `cal-tasks.html`, Bulwark task-modal.tsx): the title, done,
//! due date and time, priority, list, repeat, reminder, status, the steps (a checklist) and the notes of one task.
//! It edits a [`TaskForm`]; what goes to the server is [`cal_extra::task_patch`] of the form
//! against the last one written, so only what changed is sent. Choices write at once; text
//! (title, a step, notes) writes when it is left (Enter, another place pressed, the panel closed).

use crate::ui::textin::UndoPass;
use super::icons;
use super::metrics::Metrics;
use crate::cal_extra::{self, TaskForm, TaskItem};
use crate::recurrence::Rule;
use super::repeat_dialog::{RepeatDialog, RepeatOut, RText};
use chrono::{Datelike, NaiveDate};
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::controls::ChoiceLook;
use super::calendar_dropdown::{self, Drop, Route, Stop};
use mdshared_ui::dropdown::InputOutcome;
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::datepicker::{self, CalendarHit, Date, DatePicker, Labels, Outcome, Time, TimeList};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::segments;
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::theme::Palette;
use super::textin::{self, Field, Slot};
use serde_json::{Map, Value};

const ROW: f32 = 32.0;
const LABEL_W: f32 = 76.0;
const TIME_W_24H: f32 = 76.0;
const TIME_W_12H: f32 = 96.0;
const NOTES_H: f32 = 84.0;
const REPEATS: [&str; 5] = ["Never", "Daily", "Weekly", "Monthly", "Yearly"];
/// The task's progress, by [`TaskForm::progress`] (Bulwark task-modal's Progress).
const STATUSES: [&str; 4] = ["Not started", "In progress", "Completed", "Cancelled"];
const CUSTOM_REMINDER: &str = "Custom reminder";

/// What the panel asks of the page.
#[derive(Clone, Debug, PartialEq)]
pub enum TAct {
    None,
    Redraw,
    Unused,
    /// Save the task edits and let the window continue Tab navigation.
    PatchAndTab(String, Map<String, Value>),
    /// Return to the task list in compact mode (keep the row marked and blink it once).
    Back,
    Close,
    /// Ask to delete the task (its id).
    Delete(String),
    /// Write these changes to the task.
    Patch(String, Map<String, Value>),
    /// Make a subtask of the task (its id) with this title (Bulwark "Add subtask…", #1048).
    NewSubtask(String, String),
    CancelCompletion(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PFoc { None, Title, Due, DueTime, Step, Notes, RetryNotes }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PHit { Back, Close, Delete, Done, Title, Due, Time, Prio(usize), List, Repeat, Reminder, Status, Step(usize), StepRemove(usize), AddStep, AddSubtask, Parent, StepField, Notes, RetryNotes }

#[derive(Clone, Copy, Debug, PartialEq)]
enum DropKind { List, Repeat, Reminder, Status, Parent }

pub struct TaskPanel {
    pub id: String,
    pub(super) tick_target: cal_extra::TaskTickTarget,
    base: TaskForm,
    title: FramedField,
    done: bool,
    pub(super) pending_completion: bool,
    pub(super) saving_completion: bool,
    due: DatePicker,
    priority: i32,
    lists: Vec<(String, String, Rgb)>,
    /// The task's own calendar is read-only: nothing is written.
    locked: bool,
    list: String,
    repeat: i32,
    repeat_text: String,
    /// The custom rule (with `repeat` 5).
    rule: Option<Rule>,
    /// The custom repeat dialog (shared with the event editor), open over the window.
    cust: Option<Box<RepeatDialog>>,
    steps: Vec<(String, bool)>,
    adding: bool,
    /// The step field takes a subtask's title instead of a step (Enter makes the subtask).
    sub_mode: bool,
    /// The uid of the task this one is a subtask of (empty: none), and the tasks it may be one
    /// of (uid, title: its own list, no loop; set by the page).
    parent: String,
    parents: Vec<(String, String)>,
    /// The parent's title when it is not one of `parents` (another list, hidden).
    parent_title: String,
    /// A subtask title typed and left (the field lost the keyboard): made by the page.
    pending_sub: Option<String>,
    step_field: FramedField,
    /// The pointer's editing of the title and the step being added (`ui::textin`).
    title_in: FieldInput,
    step_in: FieldInput,
    pub notes: TextArea,
    pub notes_rect: Rect,
    /// Trimmed rejected notes text waiting for explicit Retry (excluded from automatic flush
    /// until the user clicks Retry or edits the notes text).
    notes_failed: Option<String>,
    /// Set when the user edits a failed note back to the acknowledged text, so the page can clear
    /// its stored failed draft without issuing a server write.
    cleared_failed_notes: bool,
    alert: i32,
    progress: i32,
    focus: PFoc,
    drop: Option<Drop<DropKind>>,
    dismissed_drop: Option<Drop<DropKind>>,
    hits: Vec<(PHit, Rect)>,
    hover: Option<PHit>,
    pressed: Option<PHit>,
    pub ptr: (f32, f32),
    pub rect: Rect,
    body: Rect,
    due_r: Rect,
    scroll: f32,
    pub(super) bar: super::kit::scroll::Scroll,
    content_h: f32,
    today: NaiveDate,
    first_weekday: u8,
    compact: bool,
    /// Values the panel opened with (master form), so unopened/untouched fields never mask
    /// recurring occurrence overrides in the list preview.
    opened_title: String,
    opened_notes: String,
    opened_priority: i32,
}

fn date_of(d: NaiveDate) -> Date { Date::new(d.year(), d.month() as u8, d.day() as u8).unwrap_or_else(|| Date::from_days(0)) }
fn naive(d: Date) -> NaiveDate { NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day() as u32).unwrap_or_default() }

impl TaskPanel {
    #[cfg(test)]
    pub(super) fn done_rect_for_test(&self) -> Rect {
        self.hits.iter().find(|(hit, _)| *hit == PHit::Done).unwrap().1
    }

    /// The panel of a task; `lists` are the lists it may move to (id, name, colour).
    pub fn new(t: &TaskItem, lists: Vec<(String, String, Rgb)>, today: NaiveDate, first_dow: u32) -> TaskPanel {
        let f = &t.form;
        let h12 = crate::settings::h12();
        let mut due = DatePicker::new(NaiveDate::parse_from_str(&f.due_date, "%Y-%m-%d").ok().map(date_of))
            .with_time_list(TimeList::new().with_step(15).with_twelve_hour(h12))
            .with_time_cell_width(if h12 { TIME_W_12H } else { TIME_W_24H });
        if f.has_time {
            let tm = chrono::NaiveTime::parse_from_str(&f.due_time, "%H:%M").ok();
            if let Some(tm) = tm { due.set_time(Time::new(chrono::Timelike::hour(&tm) as u8, chrono::Timelike::minute(&tm) as u8)); }
        }
        let mut title = FramedField::new().with_undo().with_placeholder("Task title").with_face(Face::Semibold);
        title.set_escape_clears(false);
        title.field_mut().set_text(&f.title);
        let mut notes = crate::ui::caret::style(TextArea::new()).tab_key(TabKey::MoveFocus).placeholder("Add notes").menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.task-notes");
        notes.set_text(&f.notes);
        let mut step_field = FramedField::new().with_undo().with_placeholder("Add a step");
        step_field.set_escape_clears(true);
        TaskPanel {
            id: t.id.clone(), tick_target: t.tick_target.clone(), base: f.clone(), title, done: f.progress == 2, pending_completion: false, saving_completion: false,
            due, priority: f.priority, lists, locked: false, list: f.list.clone(), repeat: f.repeat,
            repeat_text: t.repeat_text.clone(), rule: f.rule.clone(), cust: None, steps: f.steps.clone(), adding: false, sub_mode: false, parent: f.parent.clone(), parents: vec![], parent_title: String::new(), pending_sub: None, step_field, title_in: textin::input("mdmail.field.task-title"), step_in: textin::input("mdmail.field.task-step"), notes, notes_rect: Rect::default(), notes_failed: None, cleared_failed_notes: false, alert: f.alert, progress: f.progress,
            focus: PFoc::None, drop: None, dismissed_drop: None, hits: vec![], hover: None, pressed: None, ptr: (0.0, 0.0), rect: Rect::default(), body: Rect::default(), due_r: Rect::default(),
            scroll: 0.0, bar: super::kit::scroll::Scroll::new("task-panel-bar"), content_h: 0.0, today, first_weekday: if first_dow == 0 { 6 } else { 0 }, compact: false,
            opened_title: f.title.clone(), opened_notes: f.notes.clone(), opened_priority: f.priority,
        }
    }

    /// The live title currently typed in the panel (for reflecting edits in the list row).
    pub fn live_title(&self) -> &str { self.title.text() }
    /// The live notes currently typed in the panel (for reflecting edits in the list row).
    pub fn live_notes(&self) -> &str { self.notes.text() }
    /// The live priority currently selected in the panel (1 = High, 2 = Normal, 3 = Low, 0 = None).
    pub fn live_priority(&self) -> i32 { self.priority }
    /// Whether each field has been edited away from what the panel opened with.
    pub fn title_edited(&self) -> bool { self.title.text().trim() != self.opened_title.trim() }
    pub fn notes_edited(&self) -> bool { self.notes.text().trim() != self.opened_notes.trim() }
    pub fn priority_edited(&self) -> bool { self.priority != self.opened_priority }

    /// Advance the panel's baseline and opened_* reference for fields that have been dispatched
    /// or acknowledged, leaving any newer unsaved edits in the fields untouched.
    pub(super) fn advance_baseline(&mut self, title: Option<&str>, notes: Option<&str>, priority: Option<i32>) {
        if let Some(t) = title {
            let t = t.trim().to_string();
            self.base.title = t.clone();
            self.opened_title = t;
        }
        if let Some(n) = notes {
            let n = n.trim().to_string();
            self.base.notes = n.clone();
            self.opened_notes = n;
        }
        if let Some(p) = priority {
            let p = p.clamp(0, 3);
            self.base.priority = p;
            self.opened_priority = p;
        }
    }

    /// Revert a single field after its write failed, touching the visible control ONLY if it
    /// still holds `sent` (the user has not changed it since that write was sent).
    pub(super) fn revert_field_title(&mut self, sent: &str, previous: &str) {
        if self.title.text().trim() == sent.trim() {
            self.title.field_mut().set_text(previous);
        }
        self.base.title = previous.trim().to_string();
        self.opened_title = previous.trim().to_string();
    }

    pub(super) fn revert_field_notes(&mut self, sent: &str, previous: &str) {
        if self.notes_failed.is_none() && self.notes.text().trim() == sent.trim() {
            self.notes.set_text(previous);
        }
        self.base.notes = previous.trim().to_string();
        self.opened_notes = previous.trim().to_string();
    }

    pub(super) fn revert_field_priority(&mut self, sent: i32, previous: i32) {
        let prev = previous.clamp(0, 3);
        if self.priority == sent.clamp(0, 3) {
            self.priority = prev;
        }
        self.base.priority = prev;
        self.opened_priority = prev;
    }

    /// Nothing typed or chosen is waiting to be written (trailing whitespace on title/notes is
    /// normalised to match what JMAP writes).
    pub fn is_clean(&self) -> bool {
        if self.notes_failed.is_some() { return false; }
        let mut cur = self.form();
        let mut base = self.base.clone();
        cur.title = cur.title.trim().to_string();
        cur.notes = cur.notes.trim().to_string();
        base.title = base.title.trim().to_string();
        base.notes = base.notes.trim().to_string();
        cur == base
    }
    /// The state last written.
    pub fn written(&self) -> &TaskForm { &self.base }
    pub(super) fn sync_progress(&mut self, item: &TaskItem) {
        // A completion can land while a title or notes edit still owns the panel.
        if self.tick_target.rid == item.tick_target.rid && self.form_progress() == self.base.progress
            && self.base.progress != item.form.progress
        {
            self.set_progress(item.form.progress);
            self.base.progress = item.form.progress;
            self.tick_target = item.tick_target.clone();
        }
    }
    pub fn set_locked(&mut self, on: bool) { self.locked = on; }
    /// The tasks the "Subtask of" list offers (uid, title).
    pub fn set_parents(&mut self, v: Vec<(String, String)>, parent_title: String) { self.parents = v; self.parent_title = parent_title; }
    /// A subtask title left in the field, to be made (the task's id and the title).
    pub fn take_subtask(&mut self) -> Option<(String, String)> { self.pending_sub.take().map(|t| (self.id.clone(), t)) }
    /// Make the task a subtask of `uid` (empty: none); only a task the list offers.
    pub fn set_parent(&mut self, uid: &str) { if uid.is_empty() || self.parents.iter().any(|p| p.0 == uid) { self.parent = uid.to_string(); } }
    /// Ask for a subtask titled `title` (the automation channel and the tests).
    pub fn add_subtask(&mut self, title: &str) -> TAct {
        let t = title.trim();
        if self.locked || t.is_empty() { return TAct::None; }
        TAct::NewSubtask(self.id.clone(), t.to_string())
    }

    /// The row menu's "Add subtask…": the panel opens its subtask field (Enter makes it).
    pub fn begin_subtask(&mut self) { if !self.locked { self.start_adding(true); } }
    pub(super) fn scroll_extent(&self) -> super::kit::scroll::Extent {
        super::kit::scroll::Extent::vertical(self.body, self.content_h, self.scroll)
    }

    pub fn scroll_pos(&self) -> f32 { self.scroll }
    pub fn set_scroll(&mut self, s: f32) {
        if s != self.scroll && self.due.calendar().is_some() { self.due.close(); }
        self.scroll = s;
    }
    /// The panel has the keyboard or a popup open: keys are its.
    pub fn captures(&self) -> bool { self.focus != PFoc::None || self.drop.is_some() || self.due.is_open() || self.cust.is_some() }
    /// A press is held on one of its buttons.
    pub fn pressing(&self) -> bool { self.pressed.is_some() || self.due.is_open() || self.cust.is_some() }
    /// Something else was pressed: popups close, text in the fields is written.
    pub fn blur(&mut self) -> TAct {
        self.drop = None;
        self.due.close();
        self.pressed = None;
        let was = self.focus;
        self.focus = PFoc::None;
        if matches!(was, PFoc::Title | PFoc::Notes | PFoc::Step) {
            self.commit_step_text();
            let act = self.flush();
            if matches!(act, TAct::None) && self.cleared_failed_notes { return TAct::Redraw; }
            return act;
        }
        TAct::None
    }

    /// Whether typed text goes to the panel.
    pub fn wants_text(&self) -> bool { self.cust.is_some() || matches!(self.focus, PFoc::Title | PFoc::Step | PFoc::Notes | PFoc::Due | PFoc::DueTime) }
    pub fn notes_focused(&self) -> bool { self.focus == PFoc::Notes }
    /// A list or the calendar is open over the notes.
    pub fn overlay_open(&self) -> bool { self.drop.as_ref().is_some_and(Drop::is_open) || self.due.is_open() || self.cust.is_some() }
    /// Close the nonmodal date, time or choice popup when title search takes the keyboard.
    pub(super) fn dismiss_picker(&mut self) -> bool {
        if !self.due.is_open() && !self.drop.as_ref().is_some_and(Drop::is_open) { return false; }
        self.due.close();
        self.drop = None;
        self.pressed = None;
        true
    }
    /// The custom repeat dialog is open.
    pub fn repeat_dialog_open(&self) -> bool { self.cust.is_some() }
    pub fn focus_notes(&mut self) { self.focus = PFoc::Notes; self.drop = None; }
    pub fn has_focus(&self) -> bool { self.focus != PFoc::None }

    /// The form the fields hold.
    pub fn form(&self) -> TaskForm {
        let date = self.due.date().map(naive);
        let time = self.due.time().filter(|_| date.is_some());
        TaskForm {
            title: self.title.text().to_string(), notes: self.notes.text().to_string(), has_description_type: self.base.has_description_type,
            due_date: date.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            has_time: time.is_some(), due_time: time.map(|t| format!("{:02}:{:02}", t.hour(), t.minute())).unwrap_or_else(|| "09:00".into()),
            priority: self.priority, progress: self.form_progress(), repeat: self.repeat, alert: self.alert,
            rule: self.rule.clone().filter(|_| self.repeat == 5), alerts: self.base.alerts.clone(), default_alerts: self.base.default_alerts, start: self.base.start.clone(), due_raw: self.base.due_raw.clone(),
            steps: self.steps.clone(), list: self.list.clone(),
            uid: self.base.uid.clone(), parent: self.parent.clone(), related: self.base.related.clone(),
        }
    }

    /// What the panel holds now, for the automation channel.
    pub fn summary(&self) -> Value {
        let f = self.form();
        serde_json::json!({"id": self.id, "title": f.title, "done": self.status() == 2, "due": f.due_date, "time": f.has_time.then_some(f.due_time.clone()), "priority": f.priority,
            "list": f.list, "parent": f.parent, "repeat": f.repeat, "reminder": f.alert, "progress": self.status(), "steps": f.steps.iter().map(|s| serde_json::json!({"title": s.0, "done": s.1})).collect::<Vec<_>>(), "notes": f.notes, "notes_retry": self.notes_failed.is_some(), "focus": format!("{:?}", self.focus)})
    }

    // ---- the automation channel and tests set the fields as hands would ----
    pub fn set_title(&mut self, t: &str) { self.title.field_mut().set_text(t); }
    pub fn set_notes(&mut self, t: &str) { self.notes.set_text(t); }
    pub fn set_priority(&mut self, level: i32) { self.priority = level.clamp(0, 3); }
    pub fn set_done(&mut self, on: bool) { self.done = on; }
    /// A reminder choice ([`cal_extra::TASK_ALERTS`]).
    pub fn set_alert(&mut self, n: i32) { if (0..cal_extra::TASK_ALERTS.len() as i32).contains(&n) { self.alert = n; } }
    /// A status ([`STATUSES`]): Completed is the done box.
    pub fn set_progress(&mut self, n: i32) { if (0..=3).contains(&n) { self.progress = n; self.done = n == 2; } }
    pub fn set_repeat(&mut self, n: i32) { if (0..=4).contains(&n) { self.repeat = n; self.repeat_text.clear(); self.rule = None; } }
    /// A rule from the custom repeat dialog: a plain one is its preset.
    pub fn set_custom_rule(&mut self, r: Rule) {
        if r.is_simple() {
            self.set_repeat(match r.freq.as_str() { "daily" => 1, "weekly" => 2, "monthly" => 3, _ => 4 });
        } else {
            self.repeat = 5;
            self.repeat_text = r.summary();
            self.rule = Some(r);
        }
    }

    /// Opens the custom repeat dialog on the task's rule, repeating from its due date (its start,
    /// or today, without one), as Bulwark's task modal does.
    pub fn open_custom_repeat(&mut self) {
        if self.locked { return; }
        let due = self.due.date().map(naive).map(|d| d.and_time(self.due.time().and_then(|t| chrono::NaiveTime::from_hms_opt(t.hour() as u32, t.minute() as u32, 0)).unwrap_or_default()));
        let start = due.or_else(|| crate::recurrence::parse_local(&self.base.start)).unwrap_or_else(|| self.today.and_hms_opt(9, 0, 0).unwrap());
        self.cust = Some(Box::new(RepeatDialog::new(self.rule.as_ref().filter(|_| self.repeat == 5), start, self.first_weekday)));
        self.drop = None;
        self.focus = PFoc::None;
    }

    /// The custom rule the open dialog gives (the automation channel and the tests).
    pub fn custom_rule(&self) -> Option<Rule> { self.cust.as_ref().map(|c| c.rule()) }

    /// The dialog's answer: Done writes the rule.
    fn cust_out(&mut self, o: RepeatOut) -> TAct {
        match o {
            RepeatOut::Open => TAct::Redraw,
            RepeatOut::Cancel => { self.cust = None; TAct::Redraw }
            RepeatOut::Done(r) => { self.cust = None; self.set_custom_rule(r); self.flush_idle() }
        }
    }
    pub fn set_due(&mut self, d: Option<NaiveDate>, time: Option<(u8, u8)>) {
        self.due.set_date(d.map(date_of));
        self.due.set_time(time.and_then(|(h, m)| Time::new(h, m)));
    }
    pub fn add_step(&mut self, t: &str) { let t = t.trim(); if !t.is_empty() { self.steps.push((t.to_string(), false)); } }
    pub fn toggle_step(&mut self, i: usize) { if let Some(s) = self.steps.get_mut(i) { s.1 = !s.1; } }
    pub fn remove_step(&mut self, i: usize) { if i < self.steps.len() { self.steps.remove(i); } }
    pub fn set_list(&mut self, id: &str) { if self.lists.iter().any(|l| l.0 == id) { self.list = id.to_string(); } }

    /// The last submitted notes advance the form's comparison point. The page retains
    /// their text until acknowledgement and restores this baseline if the write fails.
    pub(super) fn set_notes_base(&mut self, notes: &str) { self.base.notes = notes.into(); }

    pub(super) fn notes_failed(&mut self, acknowledged: &str, rejected: &str) {
        self.set_notes_base(acknowledged);
        self.notes_failed = Some(rejected.trim().to_owned());
        self.cleared_failed_notes = false;
    }

    pub(super) fn notes_submitted(&mut self) {
        self.notes_failed = None;
        self.cleared_failed_notes = false;
    }

    pub(super) fn take_cleared_failed_notes(&mut self) -> bool {
        std::mem::take(&mut self.cleared_failed_notes)
    }

    pub(super) fn retry_notes(&mut self) -> TAct {
        if self.locked || self.notes_failed.is_none() { return TAct::Redraw; }
        let text = self.notes.text().trim().to_owned();
        self.set_notes_base(&text);
        self.notes_failed = None;
        self.cleared_failed_notes = false;
        self.focus = PFoc::None;
        let mut patch = serde_json::Map::from_iter([("description".into(), serde_json::json!(text))]);
        if self.base.has_description_type { patch.insert("descriptionContentType".into(), serde_json::json!("text/plain")); }
        TAct::Patch(self.id.clone(), patch)
    }

    /// The changes since the last submission. A failed, unchanged note stays out of automatic
    /// flushes until the user clicks Retry or edits the note text; reverting it back to the
    /// acknowledged value clears the failed state without a server write.
    pub fn flush(&mut self) -> TAct {
        if self.locked { return TAct::None; }
        let mut cur = self.form();
        if self.notes_failed.is_some() && cur.notes.trim() == self.base.notes.trim() {
            self.notes_failed = None;
            self.cleared_failed_notes = true;
        } else if self.notes_failed.as_deref().is_some_and(|rejected| cur.notes.trim() == rejected) {
            cur.notes = self.base.notes.clone();
        }
        let patch = cal_extra::task_patch(&self.base, &cur, &crate::platform::local_tz());
        if patch.is_empty() { return TAct::None; }
        if patch.contains_key("description") {
            self.notes_failed = None;
            self.cleared_failed_notes = false;
        }
        self.base = TaskForm {
            title: if cur.title.trim().is_empty() { self.base.title.clone() } else { cur.title.trim().to_string() },
            notes: cur.notes.trim().to_string(),
            ..cur
        };
        // what the server now holds, so a start keeps following the due date
        if let Some(s) = patch.get("start") { self.base.start = s.as_str().unwrap_or("").into(); }
        if let Some(d) = patch.get("due") { self.base.due_raw = d.as_str().unwrap_or("").into(); }
        if let Some(rel) = patch.get("relatedTo") { self.base.related = rel.clone(); }
        TAct::Patch(self.id.clone(), patch)
    }

    /// A write while no text is being typed (a choice, a tick); a text field waits to be left.
    fn flush_idle(&mut self) -> TAct {
        if matches!(self.focus, PFoc::Title | PFoc::Step | PFoc::Notes) { return TAct::Redraw; }
        match self.flush() { TAct::None => TAct::Redraw, a => a }
    }

    // ---------------- input ----------------

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        self.ptr = (x, y);
        if let Some(c) = self.cust.as_mut() { return c.pointer_move(x, y); }
        let h = self.hit_at(x, y);
        let listed = self.due.time_list_pointer(x, y);
        let changed = h != self.hover || self.due.is_open() || listed;
        self.hover = h;
        changed
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<PHit> {
        let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        match h {
            Some(PHit::Back | PHit::Close | PHit::Delete) => h,
            Some(_) if !self.body.contains(x, y) => None,
            h => h,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool { self.cust.is_some() || self.rect.contains(x, y) || self.due.is_open() || self.drop.as_ref().is_some_and(Drop::is_open) }

    pub fn press(&mut self, x: f32, y: f32) -> TAct {
        self.ptr = (x, y);
        if let Some(c) = self.cust.as_mut() { c.press(x, y); return TAct::Redraw; }
        let today = date_of(self.today);
        let labels = self.labels();
        if self.due.is_open() {
            let o = self.due.press(self.due_r, self.rect, x, y, today, &labels);
            if o != Outcome::ClosedOutside { return if o == Outcome::Changed { self.flush_idle() } else { TAct::Redraw }; }
        }
        let h = self.hit_at(x, y);
        self.pressed = h.clone();
        let was = self.focus;
        let new_focus = match &h {
            Some(PHit::Title) => PFoc::Title,
            Some(PHit::Notes) => PFoc::Notes,
            Some(PHit::RetryNotes) => PFoc::RetryNotes,
            Some(PHit::StepField) => PFoc::Step,
            Some(PHit::Due) => if self.due.parts(self.due_r).1.is_some_and(|t| t.contains(x, y)) { PFoc::DueTime } else { PFoc::Due },
            _ => PFoc::None,
        };
        if new_focus != was && was == PFoc::Step && self.step_field.text().trim().is_empty() { self.adding = false; }
        self.focus = new_focus;
        if let Some(PHit::Due) = h {
            let o = self.due.press(self.due_r, self.rect, x, y, today, &labels);
            if o == Outcome::Changed { return self.flush_idle(); }
        }
        // leaving a text field writes what was typed
        if was != new_focus && matches!(was, PFoc::Title | PFoc::Notes | PFoc::Step) && !matches!(h, Some(PHit::Back | PHit::Close | PHit::Delete | PHit::RetryNotes)) {
            self.commit_step_text();
            if let TAct::Patch(i, p) = self.flush() { return TAct::Patch(i, p); }
        }
        TAct::Redraw
    }

    pub fn release(&mut self, x: f32, y: f32) -> TAct {
        self.ptr = (x, y);
        if let Some(c) = self.cust.as_mut() { let o = c.release(x, y); return self.cust_out(o); }
        let o = self.due.release(self.due_r, x, y);
        if o == Outcome::Changed { return self.flush_idle(); }
        let Some(p) = self.pressed.take() else { return TAct::Redraw };
        if self.hit_at(x, y).as_ref() != Some(&p) { return TAct::Redraw; }
        match p {
            PHit::Back => { self.commit_step_text(); return TAct::Back; }
            PHit::Close => { self.commit_step_text(); return TAct::Close; }
            PHit::Delete => return TAct::Delete(self.id.clone()),
            PHit::RetryNotes => return self.retry_notes(),
            PHit::Done if self.saving_completion => return TAct::Redraw,
            PHit::Done if self.pending_completion => return TAct::CancelCompletion(self.tick_target.occurrence_id(&self.id)),
            PHit::Done => self.done = !self.done,
            PHit::Time => {
                if self.due.date().is_some() {
                    if self.due.time().is_some() { self.due.set_time(None); } else { self.due.set_time(Time::new(9, 0)); }
                }
            }
            PHit::Prio(i) => { let level = [3, 2, 1][i.min(2)]; self.priority = if self.priority == level { 0 } else { level }; }
            PHit::Step(i) => self.toggle_step(i),
            PHit::StepRemove(i) => self.remove_step(i),
            PHit::AddStep => { self.start_adding(false); return TAct::Redraw; }
            PHit::AddSubtask => { if !self.locked { self.start_adding(true); } return TAct::Redraw; }
            _ => return TAct::Redraw,
        }
        self.flush_idle()
    }

    pub fn wheel(&mut self, dy: f32) -> bool {
        if self.cust.is_some() { return false; }
        if self.due.time_list_open() {
            return self.due.time_list_wheel(self.ptr.0, self.ptr.1, dy);
        }
        if self.due.flyout().is_some_and(|flyout| flyout.rect().contains(self.ptr.0, self.ptr.1)) {
            return false;
        }
        let max = (self.content_h - self.body.h).max(0.0);
        let s = (self.scroll + dy).clamp(0.0, max);
        let changed = s != self.scroll;
        self.set_scroll(s);
        changed
    }

    /// Opens the field under the steps for a step, or for a subtask's title.
    fn start_adding(&mut self, sub: bool) {
        if self.sub_mode != sub { self.step_field.field_mut().set_text(""); }
        self.sub_mode = sub;
        self.step_field.set_placeholder(if sub { "Subtask title, then Enter" } else { "Add a step" });
        self.adding = true;
        self.focus = PFoc::Step;
    }

    fn labels(&self) -> Labels {
        let mut l = Labels::english();
        l.first_weekday = self.first_weekday;
        for m in l.months.iter_mut() { *m = m.chars().take(3).collect(); }
        l
    }

    fn drop_kind(hit: &PHit) -> Option<DropKind> {
        match hit {
            PHit::List => Some(DropKind::List), PHit::Repeat => Some(DropKind::Repeat),
            PHit::Reminder => Some(DropKind::Reminder), PHit::Status => Some(DropKind::Status), PHit::Parent => Some(DropKind::Parent), _ => None,
        }
    }

    fn dropdown_for(&self, kind: DropKind, anchor: Rect) -> Drop<DropKind> {
        let (items, selected) = match kind {
            DropKind::List => (self.lists.iter().map(|l| (l.1.clone(), Some(l.2))).collect(), self.lists.iter().position(|l| l.0 == self.list).unwrap_or(0)),
            DropKind::Repeat => {
                let mut items: Vec<_> = REPEATS.iter().map(|s| (s.to_string(), None)).collect();
                // a series repeats from its due date or start: without either, no custom rule (Bulwark task-modal)
                if self.repeat == 5 { items.push((format!("Custom: {}", self.repeat_text), None)); }
                else if self.can_repeat_custom() { items.push(("Custom\u{2026}".into(), None)); }
                (items, self.repeat as usize)
            }
            DropKind::Reminder => {
                let mut items: Vec<_> = cal_extra::TASK_ALERTS.iter().map(|s| (s.to_string(), None)).collect();
                if self.alert == cal_extra::TASK_ALERT_CUSTOM { items.push((CUSTOM_REMINDER.to_string(), None)); }
                (items, self.alert.max(0) as usize)
            }
            DropKind::Status => (STATUSES.iter().map(|s| (s.to_string(), None)).collect(), self.status() as usize),
            DropKind::Parent => {
                let mut items = vec![("None".to_string(), None)];
                items.extend(self.parents.iter().map(|p| (if p.1.is_empty() { "(untitled task)".to_string() } else { p.1.clone() }, None)));
                (items, self.parents.iter().position(|p| p.0 == self.parent).map_or(0, |i| i + 1))
            }
        };
        let drop = Drop::new(kind, anchor, items, selected);
        // choosing the selected "Custom: ..." again opens the dialog on that rule
        if kind == DropKind::Repeat { drop.reselect() } else { drop }
    }

    /// The "Subtask of" row: it has a parent, or a task of its list could be one.
    fn shows_parent(&self) -> bool { !self.parent.is_empty() || (!self.locked && !self.parents.is_empty()) }

    /// A custom rule can be made: the panel writes, and the task has a due date or a start.
    fn can_repeat_custom(&self) -> bool { !self.locked && (self.due.date().is_some() || !self.base.start.is_empty()) }

    /// A choice from the Repeat list: a preset, or the custom dialog (its last row).
    fn choose_repeat(&mut self, i: usize) -> TAct {
        if i < REPEATS.len() { self.set_repeat(i as i32); return self.flush_idle(); }
        if self.repeat == 5 || self.can_repeat_custom() { self.open_custom_repeat(); }
        TAct::Redraw
    }

    pub(super) fn observe_dropdown(&mut self, event: &Event) {
        if let Some(c) = self.cust.as_mut() { c.observe_dropdown(event); return; }
        Drop::observe(&mut self.drop, &mut self.dismissed_drop, event);
    }

    pub(super) fn dropdown_event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, keyed: bool, event: &Event) -> Option<TAct> {
        if let Some(c) = self.cust.as_mut() { return c.dropdown_event(cx, keyed, event).then_some(TAct::Redraw); }
        if self.due.is_open() { return None; }
        if self.drop.as_ref().is_some_and(|d| calendar_dropdown::leaves(d, event)) {
            self.drop = None;
            cx.request_redraw_all();
        }
        if self.drop.is_none() {
            let kind = calendar_dropdown::press_point(event)
                .and_then(|(x, y)| self.hit_at(x, y)).as_ref().and_then(Self::drop_kind);
            if let Some(kind) = kind {
                if let Some((_, anchor)) = self.hits.iter().find(|(hit, _)| Self::drop_kind(hit) == Some(kind)) {
                    self.drop = Some(self.dropdown_for(kind, *anchor));
                }
            }
        }
        let (kind, out) = match Drop::route(&mut self.drop, &mut self.dismissed_drop, cx, keyed, event)? {
            Route::Input(kind, out) => (kind, out),
            Route::Traverse(kind, back) => return Some(self.tab_from(Some(kind), back)),
        };
        match out {
            InputOutcome::Focus => {
                self.pressed = None;
                self.commit_step_text();
                self.focus = PFoc::None;
                Some(self.flush_idle())
            }
            InputOutcome::Chosen(i) => {
                match kind {
                    DropKind::List => { if let Some(list) = self.lists.get(i) { self.list.clone_from(&list.0); } }
                    DropKind::Repeat => return Some(self.choose_repeat(i)),
                    DropKind::Reminder => self.set_alert(i as i32),
                    DropKind::Status => {
                        if self.saving_completion || (self.pending_completion && i == 2) { return Some(TAct::Redraw); }
                        self.set_progress(i as i32);
                        if self.pending_completion && self.is_clean() {
                            return Some(TAct::CancelCompletion(self.tick_target.occurrence_id(&self.id)));
                        }
                    }
                    DropKind::Parent => { let uid = if i == 0 { String::new() } else { self.parents.get(i - 1).map(|p| p.0.clone()).unwrap_or_default() }; self.set_parent(&uid); }
                }
                Some(self.flush_idle())
            }
            _ if out.taken() => Some(TAct::Redraw),
            _ => None,
        }
    }

    /// The status the panel shows: the done box decides Completed.
    fn status(&self) -> i32 { if self.pending_completion { 2 } else { self.form_progress() } }

    fn form_progress(&self) -> i32 { if self.done { 2 } else if self.progress == 2 { 0 } else { self.progress } }

    fn commit_step_text(&mut self) {
        // a subtask's title left in the field is made (never a step); the field closes
        if self.sub_mode {
            let t = self.step_field.text().trim().to_string();
            if !t.is_empty() && !self.locked { self.pending_sub = Some(t); }
            if self.focus != PFoc::Step {
                self.step_field.field_mut().set_text("");
                self.sub_mode = false;
                self.adding = false;
            }
            return;
        }
        let t = self.step_field.text().trim().to_string();
        if self.adding && !t.is_empty() { self.steps.push((t, false)); self.step_field.field_mut().set_text(""); }
    }

    fn tab(&mut self, back: bool) -> TAct {
        self.tab_from(self.drop.as_ref().map(|d| d.kind), back)
    }

    fn tab_from(&mut self, from: Option<DropKind>, back: bool) -> TAct {
        use Stop::{Dropdown, Field};
        let mut order = vec![(Field(PFoc::Title), PHit::Title), (Field(PFoc::Due), PHit::Due)];
        if self.due.time().is_some() { order.push((Field(PFoc::DueTime), PHit::Due)); }
        order.extend([(Dropdown(DropKind::List), PHit::List), (Dropdown(DropKind::Repeat), PHit::Repeat)]);
        if self.due.date().is_some() { order.push((Dropdown(DropKind::Reminder), PHit::Reminder)); }
        order.push((Dropdown(DropKind::Status), PHit::Status));
        if self.shows_parent() { order.push((Dropdown(DropKind::Parent), PHit::Parent)); }
        if self.adding { order.push((Field(PFoc::Step), PHit::StepField)); }
        order.push((Field(PFoc::Notes), PHit::Notes));
        if self.notes_failed.is_some() && !self.locked { order.push((Field(PFoc::RetryNotes), PHit::RetryNotes)); }
        let current = from.map_or(Field(self.focus), Dropdown);
        let at = order.iter().position(|(stop, _)| *stop == current);
        let next = match (at, back) {
            (Some(i), true) => i.checked_sub(1),
            (Some(i), false) => Some(i + 1),
            (None, true) => Some(order.len() - 1),
            (None, false) => Some(0),
        };
        let Some((next, hit)) = next.and_then(|i| order.get(i)) else {
            return match self.blur() {
                TAct::Patch(id, patch) => TAct::PatchAndTab(id, patch),
                _ => TAct::Unused,
            };
        };
        let anchor = self.hits.iter().find(|(h, _)| h == hit).map(|(_, r)| *r);
        if let Some(r) = anchor {
            let dy = if r.y < self.body.y { r.y - self.body.y } else { (r.bottom() - self.body.bottom()).max(0.0) };
            self.scroll = (self.scroll + dy).clamp(0.0, (self.content_h - self.body.h).max(0.0));
        }
        match *next {
            Field(focus) => { self.focus = focus; self.drop = None; }
            Dropdown(kind) => { self.focus = PFoc::None; self.drop = anchor.map(|r| self.dropdown_for(kind, r)); }
        }
        if matches!(current, Field(PFoc::Title | PFoc::Notes | PFoc::Step)) && *next != Field(PFoc::RetryNotes) {
            if current == Field(PFoc::Step) && self.step_field.text().trim().is_empty() { self.adding = false; }
            self.commit_step_text();
            return self.flush_idle();
        }
        TAct::Redraw
    }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> TAct {
        let today = self.today;
        if let Some(c) = self.cust.as_mut() { let o = c.key(name, mods, typed, today); return self.cust_out(o); }
        let labels = self.labels();
        let td = date_of(self.today);
        let (r, area) = (self.due_r, self.rect);
        if self.due.is_open() { let o = self.due.key(name, mods, r, area, td, &labels); if o != Outcome::Unused { return if o == Outcome::Changed { self.flush_idle() } else { TAct::Redraw }; } }
        if calendar_dropdown::tab_key(name, mods) { return self.tab(mods.shift); }
        match self.focus {
            PFoc::Title => match name {
                KeyName::Enter | KeyName::Escape => { self.focus = PFoc::None; return match self.flush() { TAct::None => TAct::Redraw, a => a }; }
                _ => { let _ = self.title.key_pass(name, mods, typed); }
            },
            PFoc::Step => match name {
                KeyName::Enter if self.sub_mode => {
                    let t = self.step_field.text().to_string();
                    self.step_field.field_mut().set_text("");
                    return match self.add_subtask(&t) { TAct::None => TAct::Redraw, a => a };
                }
                KeyName::Enter => { self.adding = true; self.commit_step_text(); return match self.flush() { TAct::None => TAct::Redraw, a => a }; }
                KeyName::Escape => { self.adding = false; self.sub_mode = false; self.step_field.field_mut().set_text(""); self.focus = PFoc::None; }
                _ => { let _ = self.step_field.key_pass(name, mods, typed); }
            },
            PFoc::Due => { let o = self.due.key(name, mods, r, area, td, &labels); if o == Outcome::Changed { return self.flush_idle(); } if *name == KeyName::Escape { self.focus = PFoc::None; } }
            PFoc::DueTime => { let o = self.due.time_key_in(name, mods, r); if o == Outcome::Changed { return self.flush_idle(); } if *name == KeyName::Escape { self.focus = PFoc::None; } }
            PFoc::Notes => { if *name == KeyName::Escape { self.focus = PFoc::None; return match self.flush() { TAct::None => TAct::Redraw, a => a }; } }
            PFoc::RetryNotes => match name {
                KeyName::Enter | KeyName::Space if !mods.ctrl && !mods.alt => return self.retry_notes(),
                KeyName::Escape => self.focus = PFoc::None,
                _ => {}
            },
            PFoc::None => { if *name == KeyName::Escape { return if self.compact { TAct::Back } else { TAct::Close }; } return TAct::Unused; }
        }
        TAct::Redraw
    }

    // ---------------- drawing ----------------

    fn dropdown(&mut self, p: &mut Painter, pal: &Palette, r: Rect, label: &str, hit: PHit, dot: Option<Rgb>) {
        let active = self.drop.as_mut().filter(|d| Some(d.kind) == Self::drop_kind(&hit));
        let focused = active.is_some();
        let mut hot = self.hover.as_ref() == Some(&hit);
        if let Some(active) = active {
            active.set_anchor(r);
            hot |= active.is_open();
        }
        calendar_dropdown::draw_field(p, pal, r, label, dot, hot, focused);
        self.hits.push((hit, r));
    }

    fn icon_btn(&mut self, p: &mut Painter, pal: &Palette, r: Rect, icon: &str, hit: PHit) {
        let ix = super::kit::Ix::of(self.hover.as_ref() == Some(&hit), self.pressed.as_ref() == Some(&hit));
        super::kit::fill(p, super::kit::key(("task-panel", &hit)), r, super::tokens::RADIUS_CARD, pal.hover, pal.press, ix);
        p.icon(icon, 14.0, r.cx(), r.cy(), pal.muted);
        self.hits.push((hit, r));
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, r: Rect, m: &Metrics, focused: bool, today: NaiveDate, compact: bool) {
        self.today = today;
        self.compact = compact;
        self.rect = r;
        self.hits.clear();
        let labels = self.labels();
        p.fill(r, pal.page);
        if !compact {
            p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
        }
        // the head stays; the rest scrolls
        let mut right = r.right() - 8.0;
        if compact {
            let back_w = (76.0 * m.text_scale.max(1.0)).max(p.measure(Face::Ui, m.text, "Back") + 40.0);
            let back = Rect::new(r.x + 12.0, r.y + 10.0, back_w, 32.0);
            let ix = super::kit::Ix::of(self.hover == Some(PHit::Back), self.pressed == Some(PHit::Back));
            super::kit::button(p, pal, super::kit::key("task-back"), back, Some(icons::BACK), "Back", super::kit::Role::Subtle, ix);
            self.hits.push((PHit::Back, back));
            let title_x = back.right() + 14.0;
            let title_w = (right - 36.0 - title_x).max(0.0);
            p.text(Face::Semibold, m.text, title_x, back.cy(), "Task", pal.text, title_w);
        } else {
            p.text(Face::Semibold, m.text, r.x + 16.0, r.y + 26.0, "Task", pal.text, 120.0);
            let close = Rect::new(right - 32.0, r.y + 10.0, 32.0, 32.0);
            self.icon_btn(p, pal, close, icons::CROSS, PHit::Close);
            right = close.x - 2.0;
        }
        let del = Rect::new(right - 32.0, r.y + 10.0, 32.0, 32.0);
        self.icon_btn(p, pal, del, icons::DELETE, PHit::Delete);
        self.body = Rect::new(r.x + 1.0, r.y + 52.0, r.w - 1.0, (r.h - 52.0).max(0.0));
        let clip = p.clip(self.body);
        let x0 = r.x + 16.0;
        let iw = r.w - 32.0;
        let top = self.body.y;
        let mut y = top + 4.0 - self.scroll;
        // title
        let tr = Rect::new(x0, y, iw, 40.0);
        crate::ui::fieldstyle::draw_framed(p, pal, tr, &mut self.title, field::Look { focused: self.focus == PFoc::Title, ..Default::default() }, crate::ui::caret::on(self.focus == PFoc::Title && focused, crate::ui::caret::clip(tr, self.body)));
        self.hits.push((PHit::Title, tr));
        y += 40.0 + 8.0;
        // done
        let label = "Completed";
        let dr = checkbox::rect(p, Rect::new(x0, y, iw, 28.0), label);
        checkbox::draw(p, pal, dr, label, if self.status() == 2 { State::Checked } else { State::Unchecked }, ChoiceLook { hovered: self.hover == Some(PHit::Done), ..Default::default() });
        self.hits.push((PHit::Done, dr));
        y += 28.0 + 8.0;
        // due
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Due", pal.muted, LABEL_W);
        let cx = x0 + LABEL_W;
        let timed = self.due.time().is_some();
        // The 12-hour time uses the space after "Due" to keep the same date width as 24-hour time.
        let extra = if timed { self.due.time_cell_width().unwrap_or(TIME_W_24H) - TIME_W_24H } else { 0.0 };
        let w = if timed { iw - LABEL_W + extra } else { (iw - LABEL_W).min(150.0) };
        let due_r = Rect::new(cx - extra, y, w, ROW);
        if self.due_r != due_r && self.due.calendar().is_some() { self.due.close(); }
        self.due_r = due_r;
        datepicker::draw(p, pal, self.due_r, &mut self.due, &labels, datepicker::Look { date_focused: self.focus == PFoc::Due && focused, time_focused: self.focus == PFoc::DueTime && focused, ring: true, ..Default::default() });
        self.hits.push((PHit::Due, self.due_r));
        y += ROW + 4.0;
        if self.due.date().is_some() {
            let txt = if self.due.time().is_some() { "Remove the time" } else { "Add a time" };
            let tw = p.measure(Face::Ui, m.text_small, txt) + 8.0;
            let lr = Rect::new(cx, y, tw, 20.0);
            let hot = self.hover == Some(PHit::Time);
            p.text(Face::Ui, m.text_small, lr.x + 4.0, lr.cy(), txt, if hot { pal.text } else { pal.accent }, lr.w);
            if hot { p.fill(Rect::new(lr.x + 4.0, lr.bottom() - 3.0, tw - 8.0, 1.0), pal.text); }
            self.hits.push((PHit::Time, lr));
            y += 24.0;
        } else { y += 4.0; }
        // priority
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Priority", pal.muted, LABEL_W);
        let sel = match self.priority { 3 => Some(0), 2 => Some(1), 1 => Some(2), _ => None };
        let hov = match &self.hover { Some(PHit::Prio(i)) => Some(*i), _ => None };
        let sr = Rect::new(cx, y, (iw - LABEL_W).min(220.0), ROW);
        let rects = segments::draw_segments(p, pal, sr, &["Low", "Normal", "High"], sel, hov);
        for (i, rr) in rects.iter().enumerate() { self.hits.push((PHit::Prio(i), *rr)); }
        y += ROW + 8.0;
        // list
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "List", pal.muted, LABEL_W);
        let cur = self.lists.iter().find(|l| l.0 == self.list).cloned();
        self.dropdown(p, pal, Rect::new(cx, y, iw - LABEL_W, ROW), cur.as_ref().map_or("", |l| l.1.as_str()), PHit::List, cur.as_ref().map(|l| l.2));
        y += ROW + 8.0;
        // repeat
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Repeat", pal.muted, LABEL_W);
        let rep = if self.repeat == 5 { self.repeat_text.clone() } else { REPEATS[(self.repeat as usize).min(4)].to_string() };
        self.dropdown(p, pal, Rect::new(cx, y, iw - LABEL_W, ROW), &rep, PHit::Repeat, None);
        y += ROW + 8.0;
        // reminder: relative to the due date, so only with one
        if self.due.date().is_some() {
            p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Reminder", pal.muted, LABEL_W);
            let rem = cal_extra::TASK_ALERTS.get(self.alert.max(0) as usize).copied().unwrap_or(CUSTOM_REMINDER);
            self.dropdown(p, pal, Rect::new(cx, y, iw - LABEL_W, ROW), rem, PHit::Reminder, None);
            y += ROW + 8.0;
        }
        // status
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Status", pal.muted, LABEL_W);
        let st = STATUSES[self.status().clamp(0, 3) as usize];
        self.dropdown(p, pal, Rect::new(cx, y, iw - LABEL_W, ROW), st, PHit::Status, None);
        y += ROW + 8.0;
        // subtask of (Bulwark "Subtask of {title}", #1048): a task of the same list
        if self.shows_parent() {
            p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Subtask of", pal.muted, LABEL_W);
            let cur = self.parents.iter().find(|q| q.0 == self.parent).map(|q| q.1.clone()).unwrap_or_else(|| if self.parent.is_empty() { "None".into() } else if self.parent_title.is_empty() { "A task not loaded".into() } else { self.parent_title.clone() });
            self.dropdown(p, pal, Rect::new(cx, y, iw - LABEL_W, ROW), &cur, PHit::Parent, None);
            y += ROW + 8.0;
        }
        y += 8.0;
        // steps
        let done_n = self.steps.iter().filter(|s| s.1).count();
        let head = if self.steps.is_empty() { "Steps".to_string() } else { format!("Steps  \u{b7}  {done_n} of {}", self.steps.len()) };
        p.text(Face::Semibold, m.text_small, x0, y + 10.0, &head, pal.text, iw);
        y += 24.0;
        for i in 0..self.steps.len() {
            let (t, d) = self.steps[i].clone();
            let row = Rect::new(x0 - 4.0, y, iw + 8.0, 30.0);
            let hot = matches!(self.hover, Some(PHit::Step(j) | PHit::StepRemove(j)) if j == i);
            super::kit::fill(p, super::kit::key(("task-step", i)), row, super::tokens::RADIUS_CARD, pal.hover, pal.press,
                super::kit::Ix::of(hot, matches!(self.pressed, Some(PHit::Step(j) | PHit::StepRemove(j)) if j == i)));
            let tick = Rect::new(row.x + 8.0, row.cy() - 8.0, 16.0, 16.0);
            if d { p.rbox(tick, 4.0, pal.accent); p.icon(icons::CHECK, 12.0, tick.cx(), tick.cy(), pal.on_accent); } else { p.frame(tick, 4.0, pal.field, mix(pal.line, pal.text, 0.4)); }
            let xr = Rect::new(row.right() - 28.0, row.y + 1.0, 28.0, 28.0);
            let tx = tick.right() + 10.0;
            let tw = p.text(Face::Ui, m.text, tx, row.cy(), &t, if d { pal.faint } else { pal.text }, xr.x - tx - 4.0);
            if d { p.fill(Rect::new(tx, row.cy(), tw, 1.0), pal.faint); }
            self.hits.push((PHit::Step(i), row));
            if hot { p.icon(icons::CROSS, 11.0, xr.cx(), xr.cy(), pal.muted); self.hits.push((PHit::StepRemove(i), xr)); }
            y += 32.0;
        }
        if self.adding {
            let fr = Rect::new(x0, y, iw, ROW);
            crate::ui::fieldstyle::draw_framed(p, pal, fr, &mut self.step_field, field::Look { focused: self.focus == PFoc::Step, ..Default::default() }, crate::ui::caret::on(self.focus == PFoc::Step && focused, crate::ui::caret::clip(fr, self.body)));
            self.hits.push((PHit::StepField, fr));
            y += ROW + 4.0;
        } else {
            let lr = Rect::new(x0, y, 130.0, 26.0);
            let hot = self.hover == Some(PHit::AddStep);
            p.icon(icons::PLUS, 12.0, lr.x + 8.0, lr.cy(), if hot { pal.text } else { pal.accent });
            p.text(Face::Ui, m.text_small, lr.x + 22.0, lr.cy(), "Add a step", if hot { pal.text } else { pal.accent }, 100.0);
            self.hits.push((PHit::AddStep, lr));
            if !self.locked {
                let sr = Rect::new(lr.right() + 8.0, y, 140.0, 26.0);
                let hot = self.hover == Some(PHit::AddSubtask);
                p.icon(icons::PLUS, 12.0, sr.x + 8.0, sr.cy(), if hot { pal.text } else { pal.accent });
                p.text(Face::Ui, m.text_small, sr.x + 22.0, sr.cy(), "Add subtask\u{2026}", if hot { pal.text } else { pal.accent }, 110.0);
                self.hits.push((PHit::AddSubtask, sr));
            }
            y += 30.0;
        }
        y += 8.0;
        // notes
        if self.notes_failed.is_some() {
            let retry = Rect::new(x0 + iw - 64.0, y, 64.0, 26.0);
            p.text(Face::Ui, m.text_small, x0, retry.cy(), "Notes could not be saved.", pal.danger, (iw - 72.0).max(0.0));
            if !self.locked {
                mdshared_ui::overlay::draw_dialog_button(p, pal, retry, "Retry", false,
                    self.hover == Some(PHit::RetryNotes) || (focused && self.focus == PFoc::RetryNotes), self.pressed == Some(PHit::RetryNotes));
                self.hits.push((PHit::RetryNotes, retry));
            }
            y += 32.0;
        }
        let nr = Rect::new(x0, y, iw, NOTES_H);
        p.frame(nr, 6.0, pal.field, if self.focus == PFoc::Notes && focused { pal.accent } else { mix(pal.line, pal.text, 0.3) });
        self.notes_rect = Rect::new(nr.x + 8.0, nr.y + 4.0, nr.w - 12.0, nr.h - 8.0);
        let colors = AreaColors::from_palette(pal);
        let on = self.focus == PFoc::Notes && focused;
        self.notes.draw_highlighted(p, Area::new(self.notes_rect, Face::Ui, 13.0, p.scale), &colors, crate::ui::selection::highlight(pal, false), on, super::caret::on(on, super::caret::clip(nr, self.body)));
        self.notes.draw_bars(p, pal, Area::new(self.notes_rect, Face::Ui, 13.0, p.scale), false);
        self.hits.push((PHit::Notes, nr));
        y += NOTES_H + 16.0;
        self.content_h = y + self.scroll - top;
        self.set_scroll(self.scroll.clamp(0.0, (self.content_h - self.body.h).max(0.0)));
        p.restore(clip);
        self.bar.draw(p, pal, self.scroll_extent(), false);
        // popups last, over everything
        if self.due.is_open() {
            let td = date_of(today);
            let hov = self.due.calendar_layout().zip(self.due.calendar()).and_then(|(l, c)| l.hit(c, if labels.first_weekday < 7 { labels.first_weekday } else { 0 }, self.ptr.0, self.ptr.1));
            datepicker::draw_popup(p, pal, &self.due, &labels, td, hov.filter(|h| matches!(h, CalendarHit::Day(_) | CalendarHit::Previous | CalendarHit::Next)), false);
        }
        datepicker::draw_time_list(p, pal, &mut self.due, self.rect);
        if let Some(d) = self.drop.as_mut() { d.draw_menu(p, pal, r); }
    }

    /// The custom repeat dialog over the window `win` (drawn after the rest of the page).
    pub fn draw_dialog(&mut self, p: &mut Painter, pal: &Palette, win: Rect, focused: bool) {
        let today = self.today;
        if let Some(c) = self.cust.as_mut() { c.draw(p, pal, win, focused, today); }
    }
}

/// The panel's single-line fields, for the pointer's editing (`ui::textin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey { Title, Step, N, Count }

fn text_key(k: RText) -> TextKey { match k { RText::N => TextKey::N, RText::Count => TextKey::Count } }

impl textin::Fields for TaskPanel {
    type Key = TextKey;

    fn text_at(&self, x: f32, y: f32) -> Option<TextKey> {
        if let Some(c) = self.cust.as_ref() { return c.text_at(x, y).map(text_key); }
        // an open list or calendar takes the press first
        if self.drop.as_ref().is_some_and(Drop::is_open) || self.due.is_open() { return None; }
        match self.hit_at(x, y) {
            Some(PHit::Title) => Some(TextKey::Title),
            Some(PHit::StepField) => Some(TextKey::Step),
            _ => None,
        }
    }

    fn text_focus(&self) -> Option<TextKey> {
        if let Some(c) = self.cust.as_ref() { return c.text_focus().map(text_key); }
        match self.focus { PFoc::Title => Some(TextKey::Title), PFoc::Step => Some(TextKey::Step), _ => None }
    }

    fn text_slots(&mut self) -> Vec<Slot<'_, TextKey>> {
        let at = |h: PHit| self.hits.iter().find(|(k, _)| *k == h).map(|(_, r)| *r).unwrap_or_default();
        let (tr, sr) = (at(PHit::Title), at(PHit::StepField));
        let mut v = vec![
            Slot { key: TextKey::Title, field: Field::Framed(&mut self.title), input: &mut self.title_in, r: tr },
            Slot { key: TextKey::Step, field: Field::Framed(&mut self.step_field), input: &mut self.step_in, r: sr },
        ];
        if let Some(c) = self.cust.as_deref_mut() { v.extend(c.text_slots(text_key)); }
        v
    }

    fn text_edited(&mut self, k: TextKey) {
        let r = match k { TextKey::N => RText::N, TextKey::Count => RText::Count, _ => return };
        if let Some(c) = self.cust.as_deref_mut() { c.text_edited(r); }
    }

    fn text_menu_open(&self) -> bool { self.title_in.menu_open() || self.step_in.menu_open() || self.cust.as_ref().is_some_and(|c| c.text_menu_open()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item() -> TaskItem {
        let t = json!({"id": "t1", "@type": "Task", "title": "Book the lake house", "due": "2026-11-25T17:00:00", "timeZone": "UTC", "showWithoutTime": false, "priority": 5,
            "progress": "needs-action", "calendarIds": {"c1": true}, "description": "Deposit is 30%.",
            "checklist": [{"title": "Check the terms", "done": true}, {"title": "Pay the deposit", "done": false}]});
        TaskItem { id: "t1".into(), title: "Book the lake house".into(), form: cal_extra::task_form(Some(&t)), ..Default::default() }
    }

    fn panel() -> TaskPanel {
        TaskPanel::new(&item(), vec![("c1".into(), "My tasks".into(), [1, 2, 3]), ("c2".into(), "Work".into(), [4, 5, 6])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1)
    }

    #[test]
    fn pr66_15_wheeling_keeps_the_due_picker_attached() {
        let mut panel = panel();
        let mut bitmap = mdshared_text::Bitmap::new(620, 560);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = super::super::metrics::Colours::new(false).pal;
        let today = panel.today;
        let area = Rect::new(104.0, 92.0, 516.0, 468.0);
        panel.draw(&mut painter, &pal, area, &Metrics::DEFAULT, false, today, true);

        let date = panel.form().due_date;
        let date_field = panel.due.parts(panel.due_r).0;
        panel.press(date_field.cx(), date_field.cy());
        panel.release(date_field.cx(), date_field.cy());
        let grid = panel.due.calendar_layout().expect("Due opened its calendar");
        let day = grid.day(10);
        panel.pointer_move(day.cx(), day.cy());
        panel.wheel(180.0);
        assert_eq!(panel.scroll_pos(), 0.0, "wheel over the day grid must stay with the picker");
        assert_eq!(panel.due.calendar_layout(), Some(grid));

        panel.pointer_move(area.right() - 30.0, 400.0);
        assert!(panel.wheel(180.0), "the form can still scroll beside the grid");
        assert!(!panel.due.is_open(), "the picker closes before its field moves");
        panel.draw(&mut painter, &pal, area, &Metrics::DEFAULT, false, today, true);
        panel.press(day.cx(), day.cy());
        panel.release(day.cx(), day.cy());
        assert_eq!(panel.form().due_date, date, "the old grid cannot pick a due date");
    }

    #[test]
    fn tab_leaves_the_task_pane_at_either_end() {
        let mut p = panel();
        assert_eq!(p.tab(false), TAct::Redraw);
        assert_eq!(p.focus, PFoc::Title);
        assert_eq!(p.tab(true), TAct::Unused);
        assert!(!p.captures());
        assert_eq!(p.tab(true), TAct::Redraw);
        assert_eq!(p.focus, PFoc::Notes);
        assert_eq!(p.tab(false), TAct::Unused);
        assert!(!p.captures());
    }

    #[test]
    fn tab_out_preserves_pending_task_edits() {
        let mut p = panel();
        p.focus = PFoc::Notes;
        p.set_notes("Updated notes");
        let TAct::PatchAndTab(id, patch) = p.tab(false) else { panic!("save and release Tab") };
        assert_eq!(id, "t1");
        assert_eq!(patch["description"], "Updated notes");
        assert!(!p.captures());
        assert!(p.is_clean());
    }

    #[test]
    fn an_untouched_panel_writes_nothing() {
        let mut p = panel();
        assert_eq!(p.flush(), TAct::None);
        assert_eq!(p.form(), item().form);
    }

    #[test]
    fn a_cancelled_task_stays_cancelled_untouched() {
        let t = json!({"id": "t1", "@type": "Task", "title": "Old", "progress": "cancelled", "calendarIds": {"c1": true}});
        let it = TaskItem { id: "t1".into(), title: "Old".into(), form: cal_extra::task_form(Some(&t)), ..Default::default() };
        let mut p = TaskPanel::new(&it, vec![("c1".into(), "My tasks".into(), [1, 2, 3])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1);
        assert_eq!(p.flush(), TAct::None);
        assert!(p.is_clean());
    }

    #[test]
    fn a_locked_panel_writes_nothing() {
        let mut p = panel();
        p.set_locked(true);
        p.set_priority(1);
        assert_eq!(p.flush(), TAct::None);
    }

    #[test]
    fn steps_priority_and_done_are_written_as_changes() {
        let mut p = panel();
        p.toggle_step(1);
        p.add_step("  Send the address  ");
        p.set_priority(1);
        p.set_done(true);
        let TAct::Patch(id, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(id, "t1");
        assert_eq!(patch["checklist"][1], json!({"title": "Pay the deposit", "done": true}));
        assert_eq!(patch["checklist"][2]["title"], "Send the address");
        assert_eq!(patch["priority"], 1);
        assert_eq!(patch["progress"], "completed");
        assert!(!patch.contains_key("due") && !patch.contains_key("title"));
        // written once: the next flush has nothing
        assert_eq!(p.flush(), TAct::None);
        p.remove_step(0);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["checklist"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn html_notes_display_as_text_and_retry_writes_text_plain() {
        let t = json!({"id": "t-html", "@type": "Task", "title": "Spec", "calendarIds": {"c1": true},
            "progress": "needs-action", "priority": 5,
            "description": "<p>First line<br>Second <em>line</em></p>", "descriptionContentType": "text/html"});
        let it = TaskItem { id: "t-html".into(), title: "Spec".into(), form: cal_extra::task_form(Some(&t)), ..Default::default() };
        let mut p = TaskPanel::new(&it, vec![("c1".into(), "My tasks".into(), [1, 2, 3])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1);
        assert_eq!(p.notes.text(), "First line\nSecond line");
        assert_eq!(p.flush(), TAct::None);
        p.set_priority(1);
        let TAct::Patch(_, patch) = p.flush() else { panic!("priority patch") };
        assert!(!patch.contains_key("description") && !patch.contains_key("descriptionContentType"));
        p.set_notes("Edited note");
        let TAct::Patch(_, patch) = p.flush() else { panic!("notes patch") };
        assert_eq!(patch["description"], "Edited note");
        assert_eq!(patch["descriptionContentType"], "text/plain");
        // Retrying a failed note edit also sets descriptionContentType to text/plain.
        p.notes_failed("First line\nSecond line", "Edited note");
        let TAct::Patch(_, retry) = p.retry_notes() else { panic!("retry patch") };
        assert_eq!(retry["description"], "Edited note");
        assert_eq!(retry["descriptionContentType"], "text/plain");
    }

    #[test]
    fn a_start_set_by_repeating_follows_later_due_moves() {
        let mut p = panel();
        p.set_repeat(2);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["start"], "2026-11-25T17:00:00");
        p.set_due(NaiveDate::from_ymd_opt(2026, 11, 27), Some((17, 0)));
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["start"], patch["due"]);
    }

    #[test]
    fn reminder_and_status_go_through() {
        let mut p = panel();
        p.set_alert(5);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch.keys().collect::<Vec<_>>(), ["alerts"]);
        assert_eq!(patch["alerts"]["alert1"]["trigger"]["offset"], "-PT60M");
        p.set_progress(1);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["progress"], "in-process");
        assert!(!p.done);
        p.set_progress(2);
        assert!(p.done, "Completed ticks the box");
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["progress"], "completed");
        p.set_progress(3);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["progress"], "cancelled");
        p.set_alert(0);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert!(patch["alerts"].is_null());
        assert_eq!(p.dropdown_for(DropKind::Reminder, Rect::default()).kind, DropKind::Reminder);
    }

    #[test]
    fn due_repeat_list_and_notes_go_through() {
        let mut p = panel();
        p.set_due(NaiveDate::from_ymd_opt(2026, 12, 1), None);
        p.set_repeat(2);
        p.set_list("c2");
        p.set_notes("Call Delia.\nBring the deposit.");
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["due"], "2026-12-01T00:00:00");
        assert_eq!(patch["showWithoutTime"], true);
        assert_eq!(patch["recurrenceRules"][0]["frequency"], "weekly");
        assert_eq!(patch["calendarIds"], json!({"c2": true}));
        assert_eq!(patch["description"], "Call Delia.\nBring the deposit.");
        p.set_due(None, None);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert!(patch["due"].is_null());
    }

    #[test]
    fn custom_in_the_repeat_list_opens_the_shared_dialog_and_done_writes_the_rule() {
        let mut p = panel();
        let items = p.dropdown_for(DropKind::Repeat, Rect::default());
        assert_eq!(items.kind, DropKind::Repeat);
        p.open_custom_repeat();
        assert!(p.repeat_dialog_open() && p.captures() && p.contains(-1.0, -1.0));
        // weekly on the due date's weekday (Wednesday 2026-11-25), every 2 weeks
        let r = p.custom_rule().unwrap();
        assert_eq!((r.freq.as_str(), r.by_day.clone()), ("weekly", vec![(chrono::Weekday::Wed, None)]));
        p.key(&KeyName::Backspace, Mods::default(), None);
        p.key(&KeyName::Char('2'), Mods::default(), Some("2"));
        let TAct::Patch(_, patch) = p.key(&KeyName::Enter, Mods::default(), None) else { panic!("a patch") };
        assert!(!p.repeat_dialog_open());
        assert_eq!(patch["recurrenceRules"][0]["interval"], 2);
        assert_eq!(patch["recurrenceRules"][0]["byDay"][0]["day"], "we");
        assert_eq!(patch["start"], "2026-11-25T17:00:00");
        assert_eq!(p.summary()["repeat"], 5);
        // reopened: the rule; Escape changes nothing
        p.open_custom_repeat();
        assert_eq!(p.custom_rule().unwrap().interval, 2);
        assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), TAct::Redraw);
        assert_eq!(p.flush(), TAct::None);
        // back to every week (still on Wednesday: a custom rule)
        p.open_custom_repeat();
        p.key(&KeyName::Backspace, Mods::default(), None);
        p.key(&KeyName::Char('1'), Mods::default(), Some("1"));
        let TAct::Patch(_, patch) = p.key(&KeyName::Enter, Mods::default(), None) else { panic!("a patch") };
        assert_eq!((p.form().repeat, p.form().rule.unwrap().interval), (5, 1));
        assert_eq!(patch["recurrenceRules"][0]["interval"], 1);
    }

    #[test]
    fn the_selected_custom_row_reopens_its_rule_and_a_dateless_task_has_none() {
        let t = json!({"id": "t1", "@type": "Task", "title": "Report", "due": "2026-11-25T17:00:00", "start": "2026-11-25T17:00:00", "timeZone": "UTC", "calendarIds": {"c1": true},
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly", "interval": 2}]});
        let it = TaskItem { id: "t1".into(), form: cal_extra::task_form(Some(&t)), repeat_text: cal_extra::task_repeat_text(&t), ..Default::default() };
        let mut p = TaskPanel::new(&it, vec![("c1".into(), "My tasks".into(), [1, 2, 3])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1);
        let d = p.dropdown_for(DropKind::Repeat, Rect::default());
        assert_eq!(d.kind, DropKind::Repeat);
        // the selected row chosen again (the list reselects)
        assert_eq!(p.choose_repeat(5), TAct::Redraw);
        assert_eq!(p.custom_rule().unwrap().interval, 2);
        p.key(&KeyName::Escape, Mods::default(), None);
        // locked: no dialog
        p.set_locked(true);
        p.choose_repeat(5);
        assert!(!p.repeat_dialog_open());
        // no due date and no start: no Custom row, no dialog
        let mut q = panel();
        q.set_due(None, None);
        assert!(!q.can_repeat_custom());
        q.choose_repeat(5);
        assert!(!q.repeat_dialog_open());
    }

    #[test]
    fn a_title_waits_for_enter_and_an_empty_one_is_not_written() {
        let mut p = panel();
        p.focus = PFoc::Title;
        p.set_title("Book the cabin");
        assert_eq!(p.flush_idle(), TAct::Redraw, "typing is not written until the field is left");
        let TAct::Patch(_, patch) = p.key(&KeyName::Enter, Mods::default(), None) else { panic!("a patch") };
        assert_eq!(patch["title"], "Book the cabin");
        p.set_title("   ");
        assert_eq!(p.flush(), TAct::None);
    }

    #[test]
    fn the_panel_sets_and_clears_the_parent_and_asks_for_subtasks() {
        let t = serde_json::json!({"@type": "Task", "id": "t1", "uid": "uid-t1", "title": "Child", "calendarIds": {"c1": true}});
        let it = TaskItem { id: "t1".into(), title: "Child".into(), form: cal_extra::task_form(Some(&t)), ..Default::default() };
        let mut p = TaskPanel::new(&it, vec![("c1".into(), "My tasks".into(), [1, 2, 3])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1);
        p.set_parents(vec![("uid-p".into(), "Parent".into())], String::new());
        // only an offered task
        p.set_parent("uid-nope");
        assert_eq!(p.flush(), TAct::None);
        p.set_parent("uid-p");
        let TAct::Patch(id, patch) = p.flush() else { panic!("no write") };
        assert_eq!(id, "t1");
        assert_eq!(patch["relatedTo"], serde_json::json!({"uid-p": {"@type": "Relation", "relation": {"parent": true}}}));
        assert!(p.is_clean());
        p.set_parent("");
        let TAct::Patch(_, patch) = p.flush() else { panic!("no write") };
        assert_eq!(patch["relatedTo"], Value::Null);
        assert_eq!(p.add_subtask("  Book the van "), TAct::NewSubtask("t1".into(), "Book the van".into()));
        assert_eq!(p.add_subtask("  "), TAct::None);
        p.set_locked(true);
        assert_eq!(p.add_subtask("x"), TAct::None);
    }

    fn sub_panel() -> TaskPanel {
        let t = serde_json::json!({"@type": "Task", "id": "t1", "uid": "uid-t1", "title": "Parent", "calendarIds": {"c1": true}});
        let it = TaskItem { id: "t1".into(), title: "Parent".into(), form: cal_extra::task_form(Some(&t)), ..Default::default() };
        TaskPanel::new(&it, vec![("c1".into(), "My tasks".into(), [1, 2, 3])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1)
    }

    #[test]
    fn enter_in_subtask_mode_makes_a_subtask_never_a_step() {
        let mut p = sub_panel();
        p.start_adding(true);
        p.step_field.field_mut().set_text("Book the van");
        assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), TAct::NewSubtask("t1".into(), "Book the van".into()));
        assert!(p.steps.is_empty() && p.step_field.text().is_empty());
        assert_eq!(p.take_subtask(), None);
    }

    #[test]
    fn leaving_a_typed_subtask_title_makes_it() {
        // blur (a press elsewhere, another task picked, the panel closed)
        let mut p = sub_panel();
        p.start_adding(true);
        p.step_field.field_mut().set_text("Pack");
        p.blur();
        assert!(p.steps.is_empty() && !p.sub_mode && !p.adding);
        assert_eq!(p.take_subtask(), Some(("t1".into(), "Pack".into())));
        assert_eq!(p.take_subtask(), None);
        // Tab out of the field
        p.start_adding(true);
        p.step_field.field_mut().set_text("Label boxes");
        p.key(&KeyName::Tab, Mods::default(), None);
        assert!(p.steps.is_empty() && !p.sub_mode);
        assert_eq!(p.take_subtask(), Some(("t1".into(), "Label boxes".into())));
        // Escape drops it
        p.start_adding(true);
        p.step_field.field_mut().set_text("Nope");
        p.key(&KeyName::Escape, Mods::default(), None);
        assert_eq!(p.take_subtask(), None);
        // a read-only list makes none
        p.set_locked(true);
        p.start_adding(true);
        p.step_field.field_mut().set_text("Nope");
        p.blur();
        assert_eq!(p.take_subtask(), None);
    }

    #[test]
    fn switching_between_step_and_subtask_clears_the_field() {
        let mut p = sub_panel();
        p.start_adding(false);
        p.step_field.field_mut().set_text("a step");
        p.start_adding(true);
        assert!(p.step_field.text().is_empty() && p.sub_mode);
        p.step_field.field_mut().set_text("a subtask");
        p.start_adding(false);
        assert!(p.step_field.text().is_empty() && !p.sub_mode);
        p.step_field.field_mut().set_text("a step");
        p.key(&KeyName::Enter, Mods::default(), None);
        assert_eq!(p.steps, vec![("a step".to_string(), false)]);
        assert_eq!(p.take_subtask(), None);
    }
}
