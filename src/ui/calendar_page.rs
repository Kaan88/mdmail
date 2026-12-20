//! The Calendar screen (Bulwark calendar-view, calendar-sidebar, mini-calendar, agenda and task
//! views; mockups `docs/mockups/cal-*.html`): one page that draws the sidebar (New event, the
//! mini month, the calendar list) and the content (Day, Week, Month, Agenda or Tasks) from the
//! occurrences `crate::calendar` expanded. The window's side (loading, the server, the demo) is
//! `window/calendar_view.rs`; this module only draws, hit-tests and turns presses, drags and keys
//! into [`Act`]s. The event editor dialog is `calendar_editor`.
//!
//! An occurrence is an [`Occ`]. The page keeps recurrence fields for the scope dialog, and the
//! glue looks up the full event when the page asks for [`Act::Edit`].

use super::kit;
use crate::ui::tokens as tk;
use crate::ui::textin::UndoPass;
use super::calendar_editor::{self as ced, EdAct, Editor};
use super::icons;
use super::layout;
use super::metrics::Metrics;
use super::task_panel::{TAct, TaskPanel};
use crate::cal_extra::{AgendaRow, TaskItem, TaskTickTarget};
use crate::cal_fmt::DateFmt;
use crate::calendar::{CalPrefs, Occ};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::textarea::{Area, AreaColors, TextArea};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::menu::{Item, Lead, MarkedItem, Menu};
use mdshared_ui::overlay;
use std::collections::{HashMap, HashSet};
use mdshared_ui::segments;
use mdshared_ui::theme::Palette;
use mdshared_ui::textfield::FieldInput;
use super::textin::{self, Fields, Slot};

pub const HEAD_H: f32 = 52.0;
pub const GUTTER: f32 = 56.0;
pub const HOUR: f32 = 48.0;
const DAYS_H: f32 = 64.0;
const ALLDAY_MIN: f32 = 28.0;
const CHIP_H: f32 = 20.0;
const MONTH_HEAD: f32 = 28.0;
const DETAILS_W: f32 = 320.0;
const TASKS_DETAILS_W: f32 = 340.0;
const TASK_LIST_MIN_W: f32 = 324.0;
const TASK_STACK_W: f32 = 440.0;
const TASK_TITLE_MIN_W: f32 = 120.0;
const TASK_TITLE_ALLOWANCE: f32 = 220.0;
const TASK_FLASH_SECS: f32 = 1.6;

fn compact_task_pane(content_width: f32) -> bool {
    content_width < TASKS_DETAILS_W + TASK_LIST_MIN_W
}

fn stack_task_rows(list_width: f32, text_scale: f32) -> bool {
    list_width < TASK_STACK_W * text_scale.max(1.0)
}

fn rect_intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}
/// The first hour the time grid shows at the top (the mockups' 07:00).
pub const FIRST_HOUR: i32 = 7;
/// What a free scroll moves per step: a wheel's notch (`mdshared_ui::host::WHEEL_LINE`).
const FREE_STEP: f32 = 48.0;
/// The strip above or below limited hours that holds the days' markers of what lies outside.
const MARK_H: f32 = 24.0;
/// Where an agenda row's title and second line start, from the row's left edge.
const AGENDA_TEXT_X: f32 = 12.0 + 92.0 + 14.0 + 10.0 + 14.0;
const SNAP_MIN: i64 = 15;
const DRAG_PX: f32 = 4.0;

fn preview_rect(bounds: Rect, anchor: Rect, w: f32, h: f32) -> Rect {
    let gap = 8.0;
    let x = anchor.x.clamp(bounds.x, bounds.right() - w);
    let y = anchor.y.clamp(bounds.y, bounds.bottom() - h);
    for at in [anchor.right() + gap, anchor.x - gap - w] {
        if at >= bounds.x && at + w <= bounds.right() { return Rect::new(at, y, w, h); }
    }
    for at in [anchor.bottom() + gap, anchor.y - gap - h] {
        if at >= bounds.y && at + h <= bounds.bottom() { return Rect::new(x, at, w, h); }
    }
    // A tall block can span the viewport. Keep the card at the farthest horizontal edge.
    let x = if anchor.cx() < bounds.cx() { bounds.right() - w } else { bounds.x };
    Rect::new(x, y, w, h)
}

/// Which view the content shows. The numbers are `calendar::range_of`'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View { Day = 0, Week = 1, Month = 2, Agenda = 3, Tasks = 4 }

impl View {
    pub fn parse(s: &str) -> Option<View> {
        match s.to_ascii_lowercase().as_str() { "day" => Some(View::Day), "week" => Some(View::Week), "month" => Some(View::Month), "agenda" => Some(View::Agenda), "tasks" => Some(View::Tasks), _ => None }
    }
    pub fn name(self) -> &'static str { ["day", "week", "month", "agenda", "tasks"][self as usize] }
}

/// Where a calendar is listed in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group { Mine, Subscribed }

/// One calendar of the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct CalInfo {
    pub id: String,
    pub name: String,
    pub color: Rgb,
    pub shown: bool,
    pub writable: bool,
    pub group: Group,
    /// Holds tasks (the Tasks view's lists).
    pub tasks: bool,
}

/// Compact meeting-card metadata for each occurrence (keyed by occurrence id): used by both the
/// hover card and the click card before/alongside `Details`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardMeta {
    /// Physical room/address from `locations` only (never `virtualLocations`).
    pub location: String,
    pub meeting_link: Option<String>,
    /// Organiser `(display_name, is_me)`.
    pub organiser: Option<(String, bool)>,
    /// Other guests' display names (for the overlapping avatar stack).
    pub other_guests: Vec<String>,
    /// Attendee count excluding the organiser (shared with Day details).
    pub guest_count: usize,
    /// Summary line, e.g. `"4 guests: 2 accepted, 1 maybe, 1 waiting"`.
    pub guests_line: String,
}

/// The selected event's details (the Day view's right panel).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub id: String,
    pub title: String,
    pub when: String,
    pub duration: Option<Duration>,
    pub repeat: String,
    pub location: String,
    /// Authoritative physical room/address from `locations` only (Some("") means no physical room).
    pub physical_location: Option<String>,
    pub meeting_link: Option<String>,
    pub calendar: String,
    pub color: Rgb,
    /// Organiser `(display_name, is_me)` when the event has one.
    pub organiser: Option<(String, bool)>,
    /// Other guests' display names (excluding the organiser) for the card's avatar stack.
    pub other_guests: Vec<String>,
    /// Attendee count excluding the organiser (from the same helper as `CardMeta`).
    pub guest_count: Option<usize>,
    /// (name, status label, tone: 1 accepted, 2 waiting, 0 other)
    pub guests: Vec<(String, String, i32)>,
    pub guests_line: String,
    /// Shown under the guest line: why the user's own "waiting" has no buttons (answering is by email for now).
    pub guests_note: String,
    pub notes: String,
    pub editable: bool,
    /// The user's answer when they are a guest of the event ("needs-action", "accepted",
    /// "tentative", "declined"); None when they are not one, or organize it.
    pub rsvp: Option<String>,
    /// The note they sent with their answer.
    pub rsvp_note: String,
}

impl Details {
    /// Guest count excluding the organiser, matching the meeting card.
    pub fn guest_count(&self) -> usize {
        self.guest_count.unwrap_or_else(|| {
            if !self.other_guests.is_empty() || self.organiser.is_some() {
                self.other_guests.len()
            } else {
                self.guests.iter().filter(|(n, _, _)| !n.ends_with(" (organiser)")).count()
            }
        })
    }

    /// Day details guest section heading, using the same counting helper as the meeting card.
    pub fn guest_heading(&self) -> String {
        crate::calendar::guest_count_label(self.guest_count())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PreviewAction {
    More, Close,
    Join, CopyLink, OpenMap, CopyRoom,
    Rsvp(usize),
    Edit, Duplicate, Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PeekAction { Join, CopyLink, OpenMap, CopyRoom }

struct EventPreview {
    id: String,
    clicked: (f32, f32),
    rect: Rect,
    focus: Option<PreviewAction>,
    location: TextArea,
    location_area: Option<Area>,
    location_focused: bool,
    scroll: f32,
    scroll_bar: crate::ui::kit::scroll::Scroll,
    body_area: Rect,
    body_height: f32,
    /// Unclipped vertical spans `(action, top, bottom)` relative to the scrollable body top.
    focus_spans: Vec<(PreviewAction, f32, f32)>,
}

impl EventPreview {
    fn extent(&self) -> super::kit::scroll::Extent {
        super::kit::scroll::Extent::vertical(self.body_area, self.body_height, self.scroll)
    }

    fn scroll_into_view(&mut self, action: PreviewAction) {
        let Some(&(_, top, bottom)) = self.focus_spans.iter().find(|(a, _, _)| *a == action) else { return };
        let view_h = self.body_area.h;
        if view_h <= 0.0 { return; }
        let max = (self.body_height - view_h).max(0.0);
        if top < self.scroll {
            self.scroll = top.clamp(0.0, max);
        } else if bottom > self.scroll + view_h {
            self.scroll = (bottom - view_h).clamp(0.0, max);
        }
    }
}

/// The three answers to an invitation, as the details panel and the context menu offer them
/// (the mail banner's words): (label, participationStatus).
pub const ANSWERS: [(&str, &str); 3] = [("Accept", "accepted"), ("Maybe", "tentative"), ("Decline", "declined")];

/// The colours an event can be given of its own (the calendar palette's), by name.
pub const EVENT_COLORS: [(&str, &str); 8] = [("Blue", "#3b82f6"), ("Green", "#22c55e"), ("Orange", "#f97316"), ("Purple", "#a855f7"),
    ("Pink", "#ec4899"), ("Teal", "#14b8a6"), ("Yellow", "#eab308"), ("Red", "#ef4444")];

/// What an event editor or a drag hands the window to write.
#[derive(Clone, Debug)]
pub struct SaveReq {
    pub out: ced::Out,
    /// Which occurrences of a series: 0 this one, 1 this and following, 2 all (ignored for a
    /// plain event).
    pub scope: i32,
}

/// What a press, a drag or a key asks of the window.
#[derive(Clone, Debug)]
pub enum Act {
    None,
    Redraw,
    /// A key the page does not use.
    Unused,
    /// A line for the status.
    Say(String),
    /// The anchor or the view changed: expand the occurrences again.
    Range,
    /// Extend the current agenda while its loaded rows stay visible.
    ExtendAgenda,
    /// Read the server again.
    Refresh,
    /// A calendar was shown or hidden (the page already flipped it): keep it, expand again.
    Shown(String, bool),
    /// Open the editor for a new event at these times.
    New(NaiveDateTime, NaiveDateTime, bool),
    /// Open the editor for an occurrence (its id).
    Edit(String),
    EditNote(String),
    /// Esc or Cancel on the event editor with unsaved changes: the window asks Save, Discard or Cancel.
    CloseEditor,
    PreviewSplit(String),
    ConfirmSplit(String, Option<crate::cal_editor::FinishSplit>),
    KeepOriginalSplit(String),
    OpenSplitSeries(String),
    /// An occurrence was picked (its id; empty: nothing): the details follow it.
    Select(String),
    Save(Box<SaveReq>),
    /// Delete an occurrence (id); the scope is for a series.
    Delete(String, i32),
    /// Move an occurrence (id) to a new start (the end follows), in a scope.
    Move(String, NaiveDateTime, bool, i32),
    /// Give a timed occurrence (id) a new start and end (a drag of an edge), in a scope.
    Resize(String, NaiveDateTime, NaiveDateTime, i32),
    TaskDone(String, bool),
    /// Toggle a completion that is still waiting in the Tasks list.
    TickTask(String, TaskTickTarget),
    /// Complete the occurrence displayed by the menu or task panel.
    CompleteTask { id: String, target: TaskTickTarget, patch: serde_json::Map<String, serde_json::Value>, tab: bool },
    UntickTask(String),
    /// Write these changes to a task (its id).
    TaskPatch(String, serde_json::Map<String, serde_json::Value>),
    /// Write the task edits and keep routing the Tab key in the window.
    TaskPatchAndTab(String, serde_json::Map<String, serde_json::Value>),
    /// Several, in order.
    Seq(Vec<Act>),
    NewTask(String),
    /// Make a subtask of a task (its id) with this title.
    NewSubtask(String, String),
    /// A task's calendar list id was picked (Tasks view's New task).
    NewTaskButton,
    /// Answer an invitation: the occurrence, the participationStatus, the note to the
    /// organizer (`Some("")` takes an old one away, `None` leaves it as it is), and scope
    /// (`0` this occurrence only, `2` all events / plain event).
    Rsvp(String, String, Option<String>, i32),
    /// Open the editor on a copy of an occurrence.
    Duplicate(String),
    OpenAttachment(String),
    OpenMeeting(String),
    /// Open the local map app to search for a room/address string.
    OpenMap(String),
    /// Copy plain text to the clipboard and show `said` in the toast.
    CopyText { text: String, said: String },
    /// Save the event of an occurrence as an .ics file (Bulwark "Export as .ics").
    ExportIcs(String),
    /// Move an event to another calendar (the occurrence, the calendar id).
    SetCalendar(String, String),
    /// Give an event a colour of its own (`None`: its calendar's again).
    SetColor(String, Option<String>, i32),
    /// More > Import…: pick a .ics file (the window reads it and opens the import dialog).
    ImportPick,
    ImportUrl(String),
    /// The import dialog's Import: the ticked events (indexes) into calendar `target`.
    ImportRun { target: String, keep_alerts: bool, picked: Vec<usize> },
    CheckImportResults,
    /// The subscription dialog's Subscribe or Save (`id` empty: a new subscription).
    SubscribeRun { id: String, url: String, name: String, color: String, interval: i64 },
    /// A subscribed calendar's menu (its calendar id): read the feed now, edit, unsubscribe.
    SubRefresh(String),
    SubEdit(String),
    Unsubscribe(String),
}

/// What a row of the right-click menu does.
#[derive(Clone, Debug, PartialEq)]
pub enum CtxAct {
    Open(String),
    Edit(String),
    EditNote(String),
    Duplicate(String),
    ExportIcs(String),
    Delete(String),
    Rsvp(String, &'static str),
    /// The calendars the event can move to (a second menu in the same place).
    MoveMenu(String),
    MoveTo(String, String),
    ColorMenu(String),
    Color(String, Option<String>),
    /// A new event at this time; all day.
    New(NaiveDateTime, bool),
    /// A subscribed calendar (its id): refresh, edit, unsubscribe.
    SubRefresh(String),
    SubEdit(String),
    SubRemove(String),
    /// A task row's menu (Bulwark task-row menu): open, mark it (not) complete, a subtask, the
    /// due date (its own menu) and delete.
    TaskOpen(String),
    TaskDone(String, bool, TaskTickTarget),
    TaskSubtask(String),
    DueMenu(String),
    /// A due-date row's choice (None: no due date).
    TaskDue(String, Option<NaiveDate>),
    TaskDelete(String),
}

impl CtxAct {
    fn task_write_id(&self) -> Option<&str> {
        match self {
            Self::TaskDone(id, ..) | Self::TaskSubtask(id) | Self::DueMenu(id) |
                Self::TaskDue(id, _) | Self::TaskDelete(id) => Some(id),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Hit {
    New, Today, Prev, Next, Seg(usize), More, MiniPrev, MiniNext, MiniDay(NaiveDate),
    Cal(usize), Sec(u8), TaskList(usize),
    Event(String), Slot(NaiveDateTime), Cell(NaiveDate), More1(NaiveDate), DayHead(NaiveDate),
    Row(String), TaskBox(String, TaskTickTarget), TaskRow(String, TaskTickTarget), TaskAdd, TaskClose,
    /// The box of a task on the calendar grid (its occurrence id): ticks that occurrence.
    TaskTick(String),
    DetailsEdit, DetailsMore, Preview(Option<PreviewAction>), Peek(Option<PeekAction>), PreviewSplit(String), KeepOriginalSplit(String), OpenSplitSeries(String), Rsvp(usize), RsvpNote,
    ScopeOpt(i32), ScopeCancel, ConfirmYes, ConfirmNo,
    Menu(usize),
    /// The failed load's "Try again".
    Retry,
    /// A day's marker of the events above (true) or below the shown hours; the gutter's switch
    /// between the set hours and the whole day.
    Hidden(NaiveDate, bool), AllHours,
    /// The all-day strip's switch between three rows and all of them; a day's "+N more" (opens it).
    AllDayToggle, AllDayMore(NaiveDate),
    /// A timed event's top (true) or bottom edge: a drag there changes its length.
    Resize(String, bool),
}

/// A question the page asks before it acts on a series or deletes.
#[derive(Clone, Debug)]
enum Ask {
    /// This one, this and following, or all: for a move or a delete of an occurrence of a series.
    Scope(ScopeFor),
    /// Delete a plain event: sure?
    Delete(String),
    /// The editor's save of a series: which occurrences.
    SaveScope,
    /// Unsubscribe from a webcal calendar (its id): sure?
    Unsubscribe(String),
    FinishSplit { uid: String, summary: String, plan: Option<crate::cal_editor::FinishSplit> },
}

#[derive(Clone, Debug)]
enum ScopeFor { Delete(String), Move(String, NaiveDateTime, bool), Resize(String, NaiveDateTime, NaiveDateTime), Color(String, Option<String>), Rsvp(String, String, Option<String>) }

/// A drag of a timed event's top or bottom edge in the Day or Week grid (G-102, Bulwark
/// use-time-grid-interactions computeResize): the other edge stays, the length moves by the
/// distance dragged in quarter hours, never under 15 minutes, never past the day or the shown
/// hours' edge (unless the event already lies past it).
#[derive(Clone, Debug)]
struct Resize {
    id: String,
    top: bool,
    start: NaiveDateTime,
    end: NaiveDateTime,
    from: (f32, f32),
    moved: bool,
    /// The new start and end, as last drawn.
    to: (NaiveDateTime, NaiveDateTime),
}

/// The minutes a drag of `dy` px stands for at `hour_h` px an hour: in quarter hours, 0 for a
/// nudge under [`DRAG_PX`] (Bulwark draggedMinutes).
fn dragged_minutes(dy: f32, hour_h: f32) -> i64 {
    if dy.abs() < DRAG_PX || hour_h <= 0.0 { return 0; }
    ((dy / hour_h * 60.0 / SNAP_MIN as f32).round() as i64) * SNAP_MIN
}

/// Where a resize of `r` lands after `mins` minutes of drag, inside the shown hours `(h0, h1)`.
fn resized(r: &Resize, mins: i64, hours: (i32, i32)) -> (NaiveDateTime, NaiveDateTime) {
    if mins == 0 { return (r.start, r.end); }
    let day = r.start.date().and_hms_opt(0, 0, 0).unwrap_or(r.start);
    let (g0, g1) = (day + Duration::hours(hours.0 as i64), day + Duration::hours(hours.1 as i64));
    let q = Duration::minutes(SNAP_MIN);
    if r.top {
        let lo = g0.min(r.start).max(day);
        let s = (r.start + Duration::minutes(mins)).max(lo).min(r.end - q);
        (s, r.end)
    } else {
        // the shown hours' end, never past midnight, but an event already ending later keeps its end
        let hi = g1.min(day + Duration::days(1)).max(r.end);
        let e = (r.end + Duration::minutes(mins)).min(hi).max(r.start + q);
        (r.start, e)
    }
}

/// A drag of an event: from its pick-up to where it is let go.
#[derive(Clone, Debug)]
struct Drag {
    id: String,
    start: NaiveDateTime,
    dur: Duration,
    all_day: bool,
    /// How far under the event's top the pointer took it (px), and its start day offset.
    grab_dy: f32,
    from: (f32, f32),
    moved: bool,
    to: Option<NaiveDateTime>,
}

#[derive(Clone, Debug)]
struct MenuState { anchor: Rect, rect: Rect, items: Vec<(String, MenuAct)>, at: usize }

#[derive(Clone, Copy, Debug, PartialEq)]
enum MenuAct { Refresh, GoToday, Prev, Next, View(View), Import, ImportUrl, Subscribe }

struct TaskNoteDraft {
    ticket: u64,
    text: String,
    acknowledged: (u64, String),
    failed: bool,
}

#[derive(Default)]
pub(super) struct TaskNotes {
    drafts: std::collections::HashMap<String, TaskNoteDraft>,
    latest: std::collections::HashMap<String, u64>,
    sequence: u64,
}

impl TaskNotes {
    /// True when a newer notes write has been submitted for `id` after `ticket`.
    pub(super) fn is_stale(&self, id: &str, ticket: u64) -> bool {
        self.latest.get(id).is_some_and(|&latest| ticket < latest)
    }

    /// On a failed current write, return the last text the server acknowledged.
    pub(super) fn finish(&mut self, id: &str, ticket: u64, saved: Option<&str>) -> Option<String> {
        let draft = self.drafts.get_mut(id)?;
        if let Some(text) = saved {
            if draft.ticket == ticket { self.drafts.remove(id); }
            else if ticket > draft.acknowledged.0 { draft.acknowledged = (ticket, text.into()); }
        } else if draft.ticket == ticket {
            draft.failed = true;
            return Some(draft.acknowledged.1.clone());
        }
        None
    }
}

#[derive(Default)]
struct EventMotion(HashSet<u64>);

impl Drop for EventMotion {
    fn drop(&mut self) {
        for &key in &self.0 { kit::forget_interaction(key); }
    }
}

/// One field of a task that has a write in flight.
#[derive(Clone, Debug)]
struct InFlightField<T> {
    ticket: u64,
    sent: T,
    /// Last server-acknowledged value to restore if this write fails.
    revert_to: T,
    /// True once a genuinely newer remote push/load replaced this field in the cache while our
    /// write was still in flight, so later reconciliations never undo the remote value.
    superseded: bool,
}

/// Per-field in-flight edits for a single task (independent fields reconcile independently).
#[derive(Clone, Debug, Default)]
struct InFlightTaskFields {
    title: Option<InFlightField<String>>,
    notes: Option<InFlightField<String>>,
    priority: Option<InFlightField<i32>>,
}

impl InFlightTaskFields {
    fn is_empty(&self) -> bool {
        self.title.is_none() && self.notes.is_none() && self.priority.is_none()
    }
}

/// Handle returned when a task write is dispatched; resolved on success, failure, or rejection.
#[derive(Clone, Debug)]
pub(super) struct TaskWriteToken {
    pub id: String,
    pub ticket: u64,
    pub title: Option<String>,
    pub notes: Option<String>,
    pub priority: Option<i32>,
}

/// Fields reverted after a failed write (each `(sent, revert_to)` pair) so the caller can
/// conditionally restore the cached event only if it still holds `sent`.
#[derive(Clone, Debug, Default)]
pub(super) struct TaskWriteRevert {
    pub id: String,
    pub title: Option<(String, String)>,
    pub notes: Option<(String, String)>,
    pub priority: Option<(i32, i32)>,
}

impl TaskWriteRevert {
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.notes.is_none() && self.priority.is_none()
    }
}

fn apply_item_title(t: &mut TaskItem, new_title: &str) {
    let matched_master = t.title == t.form.title
        || (t.form.title.is_empty() && t.title == "(untitled task)");
    t.form.title = new_title.to_string();
    if matched_master {
        t.title = if new_title.is_empty() { "(untitled task)".into() } else { new_title.to_string() };
    }
}

fn apply_item_notes(t: &mut TaskItem, new_notes: &str) {
    let matched_master = t.notes == t.form.notes.lines().next().unwrap_or("");
    t.form.notes = new_notes.to_string();
    if matched_master {
        t.notes = new_notes.lines().next().unwrap_or("").to_string();
    }
}

fn apply_item_priority(t: &mut TaskItem, new_priority: i32) {
    let matched_master = t.priority == t.form.priority;
    t.form.priority = new_priority;
    if matched_master {
        t.priority = new_priority;
    }
}

pub struct Page {
    pub view: View,
    pub anchor: NaiveDate,
    pub today: NaiveDate,
    pub now: NaiveDateTime,
    /// 0 Sunday, 1 Monday, 6 Saturday (the setting's numbers).
    pub first_dow: u32,
    pub h12: bool,
    pub week_numbers: bool,
    /// Timed events in the month grid show their time.
    pub month_time: bool,
    pub cals: Vec<CalInfo>,
    pub occs: Vec<Occ>,
    pub agenda: Vec<AgendaRow>,
    pub tasks: Vec<TaskItem>,
    /// Completion feedback drawn over the existing rows until the batch settles.
    pub(super) task_ticks: HashSet<String>,
    pub(super) task_ticks_saving: HashSet<String>,
    /// Every loaded task's parent link (hidden lists and filters too), for "Subtask of".
    pub task_links: Vec<crate::cal_extra::TaskLink>,
    pub task_counts: Vec<i32>,
    /// Shown instead of the content: loading, a failed load, nothing to show.
    pub note: Option<String>,
    /// A refresh failed while an earlier snapshot is still available.
    pub(super) refresh_error: Option<String>,
    /// The note is a failed load: a "Try again" button under it (the window's retry).
    pub note_retry: bool,
    pub recurrence_limited: bool,
    pub month_days: Option<std::sync::Arc<std::collections::HashMap<NaiveDate, Vec<usize>>>>,
    pub(super) split_review: Vec<crate::cal_editor::SplitNotice>,
    pub split_masters: std::collections::HashMap<String, serde_json::Value>,
    scope_calendars: Vec<serde_json::Value>,
    scope_me: Vec<String>,
    pending_editor_delete: Option<String>,
    following_refusal: Option<&'static str>,
    single_refusal: Option<&'static str>,
    /// The calendars are on their way (no note): the page keeps its frame, and shows its
    /// skeleton once `skel` (the pulse's phase) says it is due.
    pub loading: bool,
    pub skel: Option<f32>,
    /// A running write ("Saving...").
    pub busy: Option<String>,
    pub sel: Option<String>,
    pub details: Option<Details>,
    preview: Option<EventPreview>,
    pub editor: Option<Editor>,
    /// Import calendar or Subscribe to a calendar (`cal_dialogs`).
    pub dlg: Option<super::cal_dialogs::Dlg>,
    /// The sidebar's mini month: its first day (follows the anchor).
    pub mini: NaiveDate,
    scroll: f32,
    pub(super) bar: crate::ui::kit::scroll::Scroll,
    scroll_area: Rect,
    scroll_height: f32,
    event_motion: EventMotion,
    scroll_set: bool,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    hits: Vec<(Hit, Rect)>,
    /// Day columns / cells as last drawn, for dropping an event on one.
    cols: Vec<(NaiveDate, Rect)>,
    grid_body: Rect,
    /// The top of the time grid with the markers' strip above limited hours (`grid_body` starts
    /// under it).
    grid_top: f32,
    content: Rect,
    ask: Option<Ask>,
    confirm_focus: super::confirm::Choice,
    drag: Option<Drag>,
    resize: Option<Resize>,
    menu: Option<MenuState>,
    sections_open: [bool; 4],
    pub task_field: FramedField,
    /// Subtasks to make (parent id, title): titles the panel kept when it was left.
    new_subtasks: Vec<(String, String)>,
    pub task_focus: bool,
    pub tasks_enabled: bool,
    /// The title row's search: only the events (and tasks) that match are shown.
    pub query: String,
        /// The task whose panel is open (or marked after Back in compact mode) in the Tasks view.
    pub task_sel: Option<String>,
    /// True after pressing Back in compact mode: the list is shown while `task_sel` stays marked.
    task_compact_list: bool,
    /// One-shot accent flash on the row we returned to via Back in compact mode.
    task_flash: Option<(String, std::time::Instant)>,
    /// Per-field in-flight writes (by task id) to ignore stale pushes and revert only failed fields.
    in_flight_tasks: HashMap<String, InFlightTaskFields>,
    in_flight_seq: u64,
    #[cfg(test)]
    task_flags_drawn: Vec<(String, Rect)>,
    /// The panel of that task (its fields).
    pub task_panel: Option<TaskPanel>,
    pub(super) task_notes: std::rc::Rc<std::cell::RefCell<TaskNotes>>,
    /// The task list the Tasks view is narrowed to (a calendar id).
    pub task_list: Option<String>,
    /// The task lists of the sidebar: id, name, colour, open tasks.
    pub task_lists: Vec<(String, String, Rgb, i32)>,
    win: Rect,
    /// The mockups' fixed "now": no clock line moves.
    pub frozen: bool,
    /// How dates and times are written (General > Date format region, the time format).
    pub fmt: DateFmt,
    /// The user's answer to each invitation they are a guest of (occurrence id: participationStatus).
    pub rsvp_of: HashMap<String, String>,
    /// Whether the user may answer the master event (series) for each base event id.
    pub rsvp_master_ok: HashMap<String, bool>,
    /// Meeting-card metadata for each occurrence (occurrence id: physical room, meeting link, organiser, guest summary).
    pub card_meta: HashMap<String, CardMeta>,
    /// Events with a colour of their own (event id: colour).
    pub ev_colors: HashMap<String, Rgb>,
    /// The right-click menu over an event or an empty slot.
    ctx: Option<Menu<CtxAct>>,
    toolbar_hidden: Vec<(String, MenuAct)>,
    /// The event that menu is open for: outlined while the menu is up; the selection and the
    /// details stay as they are.
    ctx_for: Option<String>,
    /// The note sent with an answer (the details panel), and whether it has the keyboard.
    pub rsvp_note: FramedField,
    pub rsvp_focus: bool,
    /// The pointer's editing of the task field and the note (`ui::textin`).
    task_in: FieldInput,
    rsvp_in: FieldInput,
    /// The event the note field was filled for, and the last synced server/details note for it.
    rsvp_for: String,
    rsvp_synced: String,
    // ---- Settings > Calendar > Views (`apply_prefs`) ----
    /// The hours the Day and Week grids draw (Limit visible hours, Day starts at, Day ends at);
    /// 0..24 when not limited.
    pub hour_from: i32,
    pub hour_to: i32,
    /// Day starts at: a whole-day grid opens an hour above it.
    pub day_start: i32,
    /// The whole day shown over a limited range (the gutter's switch, a day's marker).
    pub all_hours: bool,
    /// The all-day strip shows every row, not three (its gutter switch, a day's "+N more").
    pub allday_open: bool,
    /// Calendar opens in, as last applied or remembered (`apply_prefs`, `view_to_remember`).
    pub view_pref: String,
    /// The drawn height of an hour row: rows grow to fill a pane taller than the hours.
    hour_h: f32,
    /// The weekdays (0 Sunday) the Week view keeps (Hide non-working days); None: all seven.
    pub shown_days: Option<Vec<u32>>,
    /// Working days: the others are shaded in the Week view.
    pub working: Vec<u32>,
    /// Light event colours: a tint and a bar; off: solid blocks.
    pub tinted: bool,
    /// Timed events in month view: 0 bar, 1 coloured text, 2 dot and text.
    pub month_style: i32,
    /// Free scrolling: the wheel moves the month a week at a time, a sideways scroll the Day and
    /// Week views a day at a time, and the agenda grows at its end.
    pub free_scroll: bool,
    /// The first day of the Month or Week grid a free scroll moved it to.
    free_start: Option<NaiveDate>,
    /// Wheel movement not yet turned into a step.
    wheel_acc: f32,
    /// How many days the agenda holds (free scrolling adds to it).
    agenda_days: i64,
    pub(super) agenda_extending: bool,
    agenda_row_scale: f32,
    /// Event hover preview: the delay in ms, 0 at once, -1 off.
    pub hover_delay: i32,
    /// Settings > Calendar > Default event length, in minutes.
    pub event_len: i64,
    /// The event the pointer rests on while the delay runs; the event previewed; whether the
    /// window has a timer to arm for the delay.
    peek_wait: Option<String>,
    pub peek: Option<String>,
    /// A delay for the window's timer: the preview's wait, or the grace after the pointer left.
    peek_arm: Option<u64>,
    /// The preview's card as last drawn (the pointer may move onto it), and whether the pointer
    /// has left the event and the card waits out its grace.
    peek_rect: Option<Rect>,
    peek_anchor: Option<Rect>,
    peek_leave: bool,
    /// The card's event and where it was pressed (a double click on the card opens it).
    card_press: Option<(String, (f32, f32))>,
    /// The pointer as last seen.
    ptr: (f32, f32),
}

/// How long the preview stays after the pointer leaves its event, so it can reach the card
/// (Bulwark handleHoverLeave, calendar-app.tsx:1038: 300 ms).
pub const PEEK_GRACE_MS: u64 = 300;

/// The view switcher's segments, in `View` order.
const SEGMENTS: [&str; 5] = ["Day", "Week", "Month", "Agenda", "Tasks"];
const VIEWS: [View; 5] = [View::Day, View::Week, View::Month, View::Agenda, View::Tasks];

fn week_start(d: NaiveDate, first_dow: u32) -> NaiveDate {
    let dow = d.weekday().num_days_from_sunday();
    d - Duration::days(((dow + 7 - first_dow) % 7) as i64)
}

fn rgb_of(c: crate::ui_types::Color) -> Rgb { [c.red(), c.green(), c.blue()] }

/// A calendar's colour as the page draws it.
pub fn color_of(cals: &[serde_json::Value], id: &str) -> Rgb { rgb_of(crate::calendar::color_for(cals, id)) }

fn on_color(c: Rgb) -> Rgb {
    let l = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
    if l > 160.0 { tk::INK_DARK } else { tk::INK_WHITE }
}

/// An hour as the grid writes it; the end of the day is 24:00 on the 24-hour clock (Bulwark
/// formatDisplayHour, calendar-display-range.ts:31), 12 AM on the 12-hour one.
fn fmt_hour(h: i32, h12: bool) -> String {
    if h12 { let (n, s) = (if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 || h == 24 { "AM" } else { "PM" }); format!("{n} {s}") }
    else if h == 24 { "24:00".into() } else { format!("{:02}:00", h % 24) }
}

/// Whether the week shades the days outside `working`: only for a real choice (none chosen or
/// all seven has nothing to tell apart, as Bulwark resolveWorkingDays).
fn shades_days_off(working: &[u32]) -> bool {
    let mut w: Vec<u32> = working.iter().copied().filter(|d| *d < 7).collect();
    w.sort_unstable();
    w.dedup();
    !w.is_empty() && w.len() < 7
}

/// WCAG relative luminance of a colour.
fn luminance(c: Rgb) -> f32 {
    let f = |v: u8| { let s = v as f32 / 255.0; if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) } };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

/// WCAG contrast ratio of two colours (1 to 21).
pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Text in an event's colour that still reads: Bulwark's mix (55 % colour into the ink,
/// eventTextColor), moved further towards the ink until it reaches 4.5:1 on every one of `bgs`.
pub fn readable_tint(c: Rgb, ink: Rgb, bgs: &[Rgb]) -> Rgb {
    let mut t = 0.55f32;
    loop {
        let out = mix(ink, c, t);
        if t <= 0.0 || bgs.iter().all(|b| contrast(out, *b) >= 4.5) { return out; }
        t = (t - 0.05).max(0.0);
    }
}

fn upper(s: &str) -> String { s.to_uppercase() }

/// What the details say the user answered.
fn rsvp_said(st: &str) -> &'static str {
    match st { "accepted" => "You are going", "tentative" => "You might go", "declined" => "You are not going", "delegated" => "You delegated it", _ => "Are you going?" }
}

/// What the meeting card says the user answered (matching the mockup's REPLY labels).
fn rsvp_card_label(st: &str) -> &'static str {
    match st { "accepted" => "Accepted", "tentative" => "Maybe", "declined" => "Declined", "delegated" => "Delegated", _ => "No reply yet" }
}

/// Semantic ink colour for a meeting-card RSVP status label/chip.
fn rsvp_card_ink(st: &str, pal: &Palette) -> Rgb {
    match st {
        "accepted" => tk::SUCCESS,
        "declined" => pal.danger,
        _ => pal.warn,
    }
}

/// Where an event of the time grid sits across its day column (x, width): the whole width when it
/// overlaps nothing, else its columns of its overlap group, a 2 px gap between neighbours.
fn lane_rect(x: f32, w: f32, l: crate::calendar::Lane) -> (f32, f32) {
    let inner = w - 4.0;
    if l.cols <= 1 { return (x + 2.0, inner - 2.0); }
    let cw = inner / l.cols as f32;
    (x + 2.0 + l.col as f32 * cw, cw * l.span as f32 - 2.0)
}

/// The time grid's geometry as last drawn, for a drop: its body, scroll, hour height, hours.
#[derive(Clone, Copy)]
struct Geo { body: Rect, scroll: f32, hour_h: f32, hours: (i32, i32), top: f32 }

/// The height of an hour row: `min`, or more when the hours would leave the pane's bottom empty
/// (Bulwark fillHourHeight, hooks/use-display-hours.ts:30). Whole pixels.
fn fill_hour(min: f32, avail: f32, hours: i32) -> f32 {
    if hours <= 0 || avail <= 0.0 { return min; }
    let fit = (avail / hours as f32).floor();
    if fit >= (min * 0.9).ceil() { fit } else { min }
}

/// A timed event the grid draws in day `d`'s column (it starts that day, under a day long).
fn timed_on(o: &Occ, d: NaiveDate) -> bool { !o.all_day && o.end - o.start < Duration::days(1) && o.start.date() == d }

/// An occurrence's start and end in minutes from its day's midnight (a zero-length one takes
/// its minute).
fn span_mins(o: &Occ) -> (i64, i64) {
    let s = (o.start.hour() * 60 + o.start.minute()) as i64;
    (s, (s + (o.end - o.start).num_minutes()).max(s + 1))
}

fn control_key(hit: &Hit) -> u64 {
    kit::key(("calendar", hit))
}

impl Page {
    fn ix(&self, hit: &Hit) -> kit::Ix {
        kit::Ix::of(self.hover.as_ref() == Some(hit), self.pressed.as_ref() == Some(hit))
    }

    pub fn new(today: NaiveDate, now: NaiveDateTime) -> Page {
        let mut task_field = FramedField::new().with_undo().with_icon(icons::PLUS).with_placeholder("Add a task, e.g. \u{201c}Call the venue tomorrow 10:00\u{201d}");
        task_field.set_escape_clears(true);
        Page {
            view: View::Week, anchor: today, today, now, first_dow: 1, h12: false, week_numbers: false, month_time: false,
            cals: vec![], occs: vec![], agenda: vec![], tasks: vec![], task_ticks: HashSet::new(), task_ticks_saving: HashSet::new(), task_counts: vec![],
            note: None, refresh_error: None, note_retry: false, recurrence_limited: false, month_days: None, split_review: vec![], split_masters: Default::default(),
            following_refusal: None, single_refusal: None, loading: false, skel: None, busy: None, sel: None, details: None, preview: None, editor: None, dlg: None,
            scope_calendars: vec![], scope_me: vec![], pending_editor_delete: None,
            mini: today.with_day(1).unwrap_or(today), scroll: FIRST_HOUR as f32 * HOUR, bar: crate::ui::kit::scroll::Scroll::new("calendar-bar"), scroll_area: Rect::default(), scroll_height: 0.0, event_motion: EventMotion::default(), scroll_set: false, hover: None, pressed: None, hits: vec![], cols: vec![],
            grid_body: Rect::default(), grid_top: 0.0, content: Rect::default(), ask: None, confirm_focus: Default::default(), drag: None, resize: None, menu: None, sections_open: [true, true, true, true],
            task_field, task_focus: false, tasks_enabled: true, query: String::new(), task_sel: None, task_compact_list: false, task_flash: None, in_flight_tasks: HashMap::new(), in_flight_seq: 0, #[cfg(test)] task_flags_drawn: Vec::new(), task_links: vec![], new_subtasks: vec![], task_panel: None, task_notes: Default::default(), task_list: None, task_lists: vec![], win: Rect::default(), frozen: false,
            fmt: DateFmt::default(), rsvp_of: HashMap::new(), rsvp_master_ok: HashMap::new(), card_meta: HashMap::new(), ev_colors: HashMap::new(), ctx: None, toolbar_hidden: Vec::new(), ctx_for: None,
            rsvp_note: { let mut f = FramedField::new().with_undo().with_placeholder("Add a note for the organiser (optional)"); f.set_escape_clears(true); f }, rsvp_focus: false, rsvp_for: String::new(), rsvp_synced: String::new(), task_in: textin::input("mdmail.field.cal-task"), rsvp_in: textin::input("mdmail.field.cal-rsvp"),
            hour_from: 0, hour_to: 24, day_start: FIRST_HOUR + 1, all_hours: false, allday_open: false, view_pref: String::new(), hour_h: HOUR, shown_days: None, working: vec![1, 2, 3, 4, 5],
            tinted: true, month_style: 0, free_scroll: true, free_start: None, wheel_acc: 0.0, agenda_days: crate::calendar::AGENDA_DAYS, agenda_extending: false, agenda_row_scale: 1.0,
            hover_delay: 500, event_len: 60, peek_wait: None, peek: None, peek_arm: None, peek_rect: None, peek_anchor: None, peek_leave: false, card_press: None, ptr: (-1.0, -1.0),
        }
    }

    /// Takes the calendar settings (`calendar::cal_prefs`); `mock`: the mockups' demo, whose
    /// month shows the times. A change of the hours opens the grid where the new hours say.
    pub fn apply_prefs(&mut self, cp: &CalPrefs, mock: bool) -> Act {
        let mut pending = Act::None;
        self.first_dow = cp.first_dow;
        self.h12 = cp.h12;
        self.week_numbers = cp.week_numbers;
        self.month_time = cp.time_in_month || mock;
        let hours = (cp.hour_from, cp.hour_to, cp.day_start);
        if hours != (self.hour_from, self.hour_to, self.day_start) {
            (self.hour_from, self.hour_to, self.day_start) = hours;
            self.all_hours = false;
            self.scroll_reset();
        }
        self.shown_days = cp.shown_weekdays();
        self.working = cp.working.clone();
        self.tinted = cp.tinted;
        self.month_style = cp.month_timed;
        if self.free_scroll != cp.free_scroll {
            self.free_scroll = cp.free_scroll;
            self.free_start = None;
            self.agenda_days = crate::calendar::AGENDA_DAYS;
        }
        self.hover_delay = cp.hover_delay;
        self.event_len = cp.event_length;
        if self.hover_delay < 0 { self.unpeek(); }
        if self.tasks_enabled && !cp.tasks {
            pending = self.select_task(None);
            self.task_focus = false;
            self.task_sel = None;
            self.task_compact_list = false;
            self.task_flash = None;
            self.in_flight_tasks.clear();
            self.task_panel = None;
            self.task_list = None;
            self.task_in = textin::input("mdmail.field.cal-task");
            self.tasks.clear();
            self.task_counts.clear();
            self.task_lists.clear();
            self.hover = None;
            self.pressed = None;
        }
        self.tasks_enabled = cp.tasks;
        // Apply the opening view when it changes, or return there when its Tasks alternative closes.
        if cp.view_mode != self.view_pref || (!cp.tasks && self.view == View::Tasks) {
            self.view_pref = cp.view_mode.clone();
            let saved = View::parse(&cp.view_mode).filter(|v| *v != View::Tasks).unwrap_or(View::Month);
            self.set_view(saved);
        }
        pending
    }

    /// The view picked here is what the calendar opens in next time (Bulwark persists one
    /// viewMode, the one the Settings row shows): the setting's new value, or None when it is
    /// that already (Tasks is not one of the row's choices and leaves it).
    pub fn view_to_remember(&mut self) -> Option<&'static str> {
        if self.view == View::Tasks || self.view_pref == self.view.name() { return None; }
        self.view_pref = self.view.name().to_string();
        Some(self.view.name())
    }

    /// Whether the Week view leaves day `d` out (Hide non-working days; never today).
    fn hides(&self, d: NaiveDate) -> bool {
        d != self.today && self.shown_days.as_ref().is_some_and(|k| !k.contains(&d.weekday().num_days_from_sunday()))
    }

    /// A day the view shows for a new event: `d`, or in the Week view with `d` hidden the next
    /// shown day of the week (the first when none follows).
    fn shown_day(&self, d: NaiveDate) -> NaiveDate {
        if self.view != View::Week || !self.hides(d) { return d; }
        let days = self.grid_days();
        days.iter().copied().find(|x| *x > d).or_else(|| days.first().copied()).unwrap_or(d)
    }

    /// The Week view's note beside the title when days are hidden: "Weekends hidden", or the
    /// hidden days ("Fri, Sat, Sun hidden").
    pub fn hidden_hint(&self) -> Option<String> {
        if self.view != View::Week { return None; }
        let keep = self.shown_days.as_ref()?;
        let gone: Vec<u32> = (0..7).map(|i| (self.first_dow + i) % 7).filter(|d| !keep.contains(d)).collect();
        if gone.is_empty() { return None; }
        // today on a day off stays on show: the hint says so
        let (from, to) = self.range();
        let except = if self.today >= from && self.today < to && gone.contains(&self.today.weekday().num_days_from_sunday()) { " except today" } else { "" };
        if { let mut g = gone.clone(); g.sort_unstable(); g == [0, 6] } { return Some(format!("Weekends hidden{except}")); }
        let names = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        Some(format!("{} hidden{except}", gone.iter().map(|d| names[*d as usize]).collect::<Vec<_>>().join(", ")))
    }

    /// The hours the time grid draws: the set range, or the whole day.
    pub fn grid_hours(&self) -> (i32, i32) { if self.all_hours { (0, 24) } else { (self.hour_from, self.hour_to) } }

    /// The visible hours are limited to a part of the day.
    fn limited(&self) -> bool { (self.hour_from, self.hour_to) != (0, 24) }

    /// The day columns of the Day and Week grids: the range's days, the Week view without the
    /// hidden non-working days (Bulwark calendar-week-view.tsx:147).
    pub fn grid_days(&self) -> Vec<NaiveDate> {
        let (from, to) = self.range();
        let all = (0..(to - from).num_days()).map(|i| from + Duration::days(i));
        match (&self.shown_days, self.view) {
            // today stays, even on a day off: the now line and Today have somewhere to go
            (Some(keep), View::Week) => all.filter(|d| *d == self.today || keep.contains(&d.weekday().num_days_from_sunday())).collect(),
            _ => all.collect(),
        }
    }

    // ---------------- ranges and navigation ----------------

    pub(super) fn begin_expansion(&mut self) {
        self.close_preview();
        self.agenda_extending = false;
        self.loading = true;
        self.occs.clear();
        self.month_days = None;
        self.agenda.clear();
    }

    /// The dates [from, to) the occurrences must cover for the view on screen.
    pub fn range(&self) -> (NaiveDate, NaiveDate) {
        let a = self.anchor;
        match self.view {
            View::Day => (a, a + Duration::days(1)),
            View::Week => { let s = self.free_start.unwrap_or_else(|| week_start(a, self.first_dow)); (s, s + Duration::days(7)) }
            View::Agenda => (a, a + Duration::days(self.agenda_days)),
            View::Month | View::Tasks => {
                let s = self.free_start.filter(|_| self.view == View::Month).unwrap_or_else(|| week_start(a.with_day(1).unwrap_or(a), self.first_dow));
                (s, s + Duration::days(42))
            }
        }
    }

    /// The title of the head, as the date region writes it: "23–29 November 2026", "November
    /// 2026", "Thursday 26 November 2026".
    pub fn title(&self) -> String {
        let (from, to) = self.range();
        match self.view {
            View::Day => self.fmt.long_day_year(self.anchor),
            View::Week => {
                let days = self.grid_days();
                self.fmt.day_range(days.first().copied().unwrap_or(from), days.last().copied().unwrap_or(to - Duration::days(1)))
            }
            View::Month => self.fmt.month_year(self.anchor),
            View::Agenda => "Agenda: from today".to_string().replace("today", if self.anchor == self.today { "today" } else { "here" }),
            View::Tasks => self.tasks_title(),
        }
    }

    pub fn goto(&mut self, d: NaiveDate) {
        self.close_preview();
        self.anchor = d;
        self.mini = d.with_day(1).unwrap_or(d);
        self.free_start = None;
        self.wheel_acc = 0.0;
        self.agenda_days = crate::calendar::AGENDA_DAYS;
        self.scroll_reset();
    }

    pub fn set_view(&mut self, v: View) {
        if self.view == v || (v == View::Tasks && !self.tasks_enabled) { return; }
        self.close_preview();
        self.view = v;
        self.sel = None;
        self.details = None;
        self.drag = None;
        self.resize = None;
        self.ask = None;
        self.ctx = None;
        self.menu = None;
        self.rsvp_focus = false;
        self.free_start = None;
        self.wheel_acc = 0.0;
        self.agenda_days = crate::calendar::AGENDA_DAYS;
        self.unpeek();
        self.scroll_reset();
    }

    pub fn begin_task(&mut self) -> Act {
        if !self.tasks_enabled { return Act::None; }
        self.set_view(View::Tasks);
        let pending = self.select_task(None);
        self.task_focus = true;
        pending
    }

    pub(super) fn scroll_extent(&self) -> super::kit::scroll::Extent {
        super::kit::scroll::Extent::vertical(self.scroll_area, self.scroll_height, self.scroll)
    }

    pub(super) fn scroll_to(&mut self, offset: f64) -> Act {
        self.close_preview();
        let before = self.scroll;
        self.scroll = offset as f32;
        self.scroll_set = true;
        self.hover = None;
        self.unpeek();
        let extent = self.scroll_extent();
        if self.scroll > before && extent.offset >= extent.content - extent.view - 0.5 && self.extend_agenda() {
            return Act::ExtendAgenda;
        }
        Act::Redraw
    }

    pub(super) fn clear_hover(&mut self) -> bool {
        let hovered = self.hover.take().is_some();
        self.unpeek() || hovered
    }

    fn extend_agenda(&mut self) -> bool {
        if self.loading || self.agenda_extending || !self.free_scroll || self.view != View::Agenda || self.agenda_days >= 366 { return false; }
        self.agenda_days += crate::calendar::AGENDA_DAYS;
        self.agenda_extending = true;
        true
    }

    /// How far the grid or list is scrolled (a scroll cancels a running blend).
    pub fn scroll_key(&self) -> f32 { self.scroll }

    /// The grid opens at the top of limited hours, else an hour above Day starts at (07:00 for
    /// the default 08:00, as the mockups); the lists at their top.
    fn scroll_reset(&mut self) {
        self.bar.cancel();
        self.agenda_extending = false;
        self.scroll = match self.view {
            View::Day | View::Week if self.limited() && !self.all_hours => 0.0,
            View::Day | View::Week => (self.day_start - 1).max(0) as f32 * HOUR,
            _ => 0.0,
        };
        self.scroll_set = false;
    }

    fn step(&mut self, dir: i64) {
        let a = self.anchor;
        let next = match self.view {
            View::Day => a + Duration::days(dir),
            View::Week => a + Duration::days(7 * dir),
            View::Agenda => a + Duration::days(crate::calendar::AGENDA_DAYS * dir),
            View::Month | View::Tasks => {
                let first = a.with_day(1).unwrap_or(a);
                if dir < 0 { (first - Duration::days(1)).with_day(1).unwrap_or(first) } else { (first + Duration::days(32)).with_day(1).unwrap_or(first) }
            }
        };
        self.goto(next);
    }

    /// Today, Previous, Next as keys and buttons do them.
    pub fn nav(&mut self, how: &str) -> Act {
        match how {
            "today" => self.goto(self.today),
            "prev" => self.step(-1),
            "next" => self.step(1),
            _ => return Act::None,
        }
        self.sel = None;
        Act::Range
    }

    fn mini_step(&mut self, dir: i32) {
        let m = self.mini;
        self.mini = if dir < 0 { (m - Duration::days(1)).with_day(1).unwrap_or(m) } else { (m + Duration::days(32)).with_day(1).unwrap_or(m) };
    }

    /// The occurrences the views draw: calendars shown, in start order.
    fn visible(&self) -> Vec<&Occ> {
        let q = self.query.trim().to_lowercase();
        self.occs.iter().filter(|o| self.cals.iter().find(|c| c.id == o.calendar).is_none_or(|c| c.shown))
            .filter(|o| q.is_empty() || o.title.to_lowercase().contains(&q) || o.location.to_lowercase().contains(&q)).collect()
    }

    /// The occurrences the views show (owned, for the agenda and the automation channel).
    /// The Tasks view's title: the list it is narrowed to, or "My tasks".
    fn tasks_title(&self) -> String {
        self.task_list.as_ref().and_then(|id| self.task_lists.iter().find(|l| &l.0 == id)).map_or_else(|| "My tasks".to_string(), |l| l.1.clone())
    }

    fn task_matches(task: &TaskItem, query: &str) -> bool {
        query.is_empty() || task.title.to_lowercase().contains(query) || task.notes.to_lowercase().contains(query)
    }

    pub(super) fn set_query(&mut self, query: String) -> Act {
        if self.modal() || self.query == query { return Act::None; }
        self.query = query;
        if self.view != View::Tasks { return Act::None; }
        self.scroll = 0.0;
        self.close_task_outside_results().unwrap_or(Act::Redraw)
    }

    /// Once the active list and its query are known, keep the detail only if its row is visible.
    pub(super) fn close_task_outside_results(&mut self) -> Option<Act> {
        if self.view != View::Tasks || self.modal() { return None; }
        let id = self.task_sel.as_deref()?;
        let query = self.query.trim().to_lowercase();
        let found = self.tasks.iter().any(|task| task.id == id && Self::task_matches(task, &query));
        (!found).then(|| self.close_task_panel())
    }

    pub(super) fn submit_search(&mut self, query: String, content_width: f32) -> Act {
        if self.modal() { return Act::None; }
        let act = self.set_query(query);
        if self.view == View::Tasks && self.task_panel.is_some() && compact_task_pane(content_width) {
            return self.close_task_panel();
        }
        act
    }

    fn task_pending(&self, task: &TaskItem) -> bool {
        self.task_ticks.contains(&task.tick_target.occurrence_id(&task.id))
    }

    fn clear_reverted_note_draft(&mut self) {
        if let Some(panel) = self.task_panel.as_mut() {
            if panel.take_cleared_failed_notes() {
                let mut notes = self.task_notes.borrow_mut();
                if notes.drafts.get(&panel.id).is_some_and(|d| d.failed) {
                    notes.drafts.remove(&panel.id);
                }
            }
        }
    }

    /// Opens (or closes, `None`) a task's panel; what the panel held that was not written yet goes first.
    pub fn select_task(&mut self, id: Option<String>) -> Act {
        let out = if let Some(panel) = self.task_panel.as_mut().filter(|p| id.as_deref() != Some(p.id.as_str())) {
            let act = panel.blur();
            let act = if matches!(act, TAct::None) { panel.flush() } else { act };
            self.new_subtasks.extend(panel.take_subtask());
            self.panel_act(act)
        } else { Act::None };
        self.clear_reverted_note_draft();
        if self.task_sel != id { self.task_panel = None; }
        self.task_sel = id;
        self.task_compact_list = false;
        self.task_flash = None;
        self.sync_panel();
        match out { Act::None => Act::Redraw, a => a }
    }

    /// Returns to the task list from a compact detail view: flushes edits, closes the panel, keeps
    /// the row marked and blinks it once so the user can see where they were.
    pub fn back_from_task_panel(&mut self) -> Act {
        let out = if let Some(panel) = self.task_panel.as_mut() {
            let act = panel.blur();
            let act = if matches!(act, TAct::None) { panel.flush() } else { act };
            self.new_subtasks.extend(panel.take_subtask());
            self.panel_act(act)
        } else { Act::None };
        self.clear_reverted_note_draft();
        self.task_panel = None;
        self.task_compact_list = self.task_sel.is_some();
        self.task_flash = self.task_sel.clone().map(|id| (id, std::time::Instant::now()));
        match out { Act::None => Act::Redraw, a => a }
    }

    /// The panel of the selected task: made when there is none, and brought up to date with what
    /// the server holds while nothing in it is being edited.
    fn sync_panel(&mut self) {
        let Some(id) = self.task_sel.clone() else { self.task_panel = None; return };
        let Some(item) = self.tasks.iter().find(|t| t.id == id).cloned() else { self.task_panel = None; self.task_sel = None; return };
        let flagged = self.cals.iter().any(|c| c.tasks);
        // only the task's own account takes it: a calendar id means nothing in another one
        let acc = crate::calendar::split_ns(&item.form.list).0;
        let lists: Vec<(String, String, Rgb)> = self.cals.iter().filter(|c| c.id == item.form.list || (c.writable && c.id != crate::calendar::BIRTHDAY_CAL && (!flagged || c.tasks) && crate::calendar::split_ns(&c.id).0 == acc))
            .map(|c| (c.id.clone(), c.name.clone(), c.color)).collect();
        let locked = !self.cals.iter().find(|c| c.id == item.form.list).is_none_or(|c| c.writable);
        let has_in_flight = self.in_flight_tasks.contains_key(&id);
        let stale = !has_in_flight && self.task_panel.as_ref().is_some_and(|tp| tp.id == id && !tp.captures() && tp.is_clean()
            && (tp.written() != &item.form || tp.tick_target != item.tick_target));
        if self.task_panel.as_ref().is_none_or(|tp| tp.id != id) || stale {
            let scroll = self.task_panel.as_ref().map(|tp| tp.scroll_pos());
            let mut tp = TaskPanel::new(&item, lists, self.today, self.first_dow);
            if let Some(s) = scroll { tp.set_scroll(s); }
            tp.set_locked(locked);
            if let Some(draft) = self.task_notes.borrow().drafts.get(&id) {
                tp.set_notes(&draft.text);
                if draft.failed { tp.notes_failed(&draft.acknowledged.1, &draft.text); }
                else { tp.set_notes_base(&draft.text); }
            }
            self.task_panel = Some(tp);
            self.refresh_task_parents();
        }
        if let Some(panel) = self.task_panel.as_mut() {
            let occurrence = panel.tick_target.occurrence_id(&panel.id);
            panel.pending_completion = self.task_ticks.contains(&occurrence);
            panel.saving_completion = self.task_ticks_saving.contains(&occurrence);
            panel.sync_progress(&item);
        }
    }

    /// The open panel's "Subtask of" choices and parent title, from all loaded tasks.
    pub fn refresh_task_parents(&mut self) {
        let Some(tp) = self.task_panel.as_mut() else { return };
        let me = self.task_links.iter().find(|l| l.id == tp.id).cloned().unwrap_or_default();
        tp.set_parents(crate::cal_extra::parent_choices(&self.task_links, &tp.id), crate::cal_extra::linked_title(&self.task_links, &me.list, &me.parent));
    }

    /// The subtask titles the panel kept when it was left, to be made.
    pub fn take_new_subtasks(&mut self) -> Vec<(String, String)> {
        let mut out = std::mem::take(&mut self.new_subtasks);
        if let Some(t) = self.task_panel.as_mut().and_then(TaskPanel::take_subtask) { out.push(t); }
        out
    }

    /// Keep the submitted note available even when Tasks hides or replaces its panel.
    pub(super) fn note_submitted(&mut self, id: &str, note: &str, server_note: &str) -> u64 {
        let mut notes = self.task_notes.borrow_mut();
        notes.sequence += 1;
        let ticket = notes.sequence;
        let acknowledged = notes.drafts.get(id).map_or_else(|| (0, server_note.into()), |draft| draft.acknowledged.clone());
        notes.latest.insert(id.into(), ticket);
        notes.drafts.insert(id.into(), TaskNoteDraft { ticket, text: note.into(), acknowledged, failed: false });
        if let Some(panel) = self.task_panel.as_mut().filter(|panel| panel.id == id) { panel.notes_submitted(); }
        ticket
    }

    pub(super) fn show_note_failure(&mut self, id: &str, acknowledged: &str, rejected: &str) {
        if let Some(panel) = self.task_panel.as_mut().filter(|panel| panel.id == id) { panel.notes_failed(acknowledged, rejected); }
    }

    pub(super) fn retry_note(&mut self) -> Act {
        let Some(panel) = self.task_panel.as_mut() else { return Act::None };
        let act = panel.retry_notes();
        self.panel_act(act)
    }

    /// Optimistically apply a dispatched task patch to `self.tasks` and record per-field
    /// in-flight values so stale server pushes are ignored and failures revert only their fields.
    pub(super) fn begin_task_write(&mut self, id: &str, patch: &serde_json::Map<String, serde_json::Value>) -> Option<TaskWriteToken> {
        let title = patch.get("title").and_then(serde_json::Value::as_str).map(String::from);
        let notes = patch.get("description").and_then(serde_json::Value::as_str).map(String::from);
        let priority = patch.get("priority").and_then(serde_json::Value::as_i64).map(crate::cal_extra::priority_level);
        if title.is_none() && notes.is_none() && priority.is_none() { return None; }
        self.in_flight_seq += 1;
        let ticket = self.in_flight_seq;
        let prev = self.tasks.iter().find(|t| t.id == id)
            .map(|t| (t.form.title.clone(), t.form.notes.clone(), t.form.priority));
        let entry = self.in_flight_tasks.entry(id.into()).or_default();
        if let Some(ref t) = title {
            let revert_to = entry.title.as_ref().map(|f| f.revert_to.clone())
                .unwrap_or_else(|| prev.as_ref().map_or_else(String::new, |p| p.0.clone()));
            entry.title = Some(InFlightField { ticket, sent: t.clone(), revert_to, superseded: false });
        }
        if let Some(ref n) = notes {
            let revert_to = entry.notes.as_ref().map(|f| f.revert_to.clone())
                .unwrap_or_else(|| prev.as_ref().map_or_else(String::new, |p| p.1.clone()));
            entry.notes = Some(InFlightField { ticket, sent: n.clone(), revert_to, superseded: false });
        }
        if let Some(p) = priority {
            let revert_to = entry.priority.as_ref().map(|f| f.revert_to)
                .unwrap_or_else(|| prev.as_ref().map_or(0, |x| x.2));
            entry.priority = Some(InFlightField { ticket, sent: p, revert_to, superseded: false });
        }
        if let Some(item) = self.tasks.iter_mut().find(|t| t.id == id) {
            if let Some(ref t) = title { apply_item_title(item, t); }
            if let Some(ref n) = notes { apply_item_notes(item, n); }
            if let Some(p) = priority { apply_item_priority(item, p); }
        }
        if let Some(panel) = self.task_panel.as_mut().filter(|p| p.id == id) {
            panel.advance_baseline(title.as_deref(), notes.as_deref(), priority);
        }
        Some(TaskWriteToken { id: id.into(), ticket, title, notes, priority })
    }

    #[cfg(test)]
    pub(super) fn has_in_flight_task(&self, id: &str) -> bool { self.in_flight_tasks.contains_key(id) }

    /// True when a newer remote server push replaced cached notes while a local write was in flight.
    pub(super) fn notes_superseded_by_push(&self, id: &str, cached: &str) -> bool {
        self.in_flight_tasks.get(id).and_then(|f| f.notes.as_ref())
            .is_some_and(|f| f.superseded || (cached != f.sent && cached == f.revert_to))
    }

    /// Reconcile cached server events ONCE after a push or full load against any in-flight field
    /// writes: stale server values (matching `revert_to` while not yet superseded) keep `sent` in
    /// the cache, while genuinely newer remote values are preserved and mark the field superseded
    /// so later reconciliations never undo them.
    pub(super) fn reconcile_cached_events(&mut self, events: &mut [serde_json::Value]) {
        if self.in_flight_tasks.is_empty() { return; }
        for (id, fields) in &mut self.in_flight_tasks {
            let Some(ev) = events.iter_mut().find(|e| e["id"] == *id) else { continue };
            if let Some(ref mut f) = fields.title {
                let incoming = ev["title"].as_str().unwrap_or("");
                if f.superseded {
                    f.revert_to = incoming.to_string();
                } else if incoming == f.revert_to {
                    ev["title"] = serde_json::json!(f.sent);
                } else if incoming != f.sent {
                    f.revert_to = incoming.to_string();
                    f.superseded = true;
                }
            }
            if let Some(ref mut f) = fields.notes {
                let incoming = crate::cal_editor::description_text(ev);
                if f.superseded {
                    f.revert_to = incoming;
                } else if incoming == f.revert_to {
                    ev["description"] = serde_json::json!(f.sent);
                    if ev["descriptionContentType"].is_string() { ev["descriptionContentType"] = serde_json::json!("text/plain"); }
                } else if incoming != f.sent {
                    f.revert_to = incoming;
                    f.superseded = true;
                }
            }
            if let Some(ref mut f) = fields.priority {
                let incoming = crate::cal_extra::priority_level(ev["priority"].as_i64().unwrap_or(0));
                if f.superseded {
                    f.revert_to = incoming;
                } else if incoming == f.revert_to {
                    ev["priority"] = serde_json::json!([0, 1, 5, 9][f.sent.clamp(0, 3) as usize]);
                } else if incoming != f.sent {
                    f.revert_to = incoming;
                    f.superseded = true;
                }
            }
        }
    }

    /// Resolve a dispatched task write on ack (`ok == true`) or failure/rejection (`ok == false`).
    /// Reconciles each field independently and returns the fields that reverted (if any).
    pub(super) fn finish_task_write(&mut self, token: &TaskWriteToken, ok: bool) -> TaskWriteRevert {
        let mut revert = TaskWriteRevert { id: token.id.clone(), ..Default::default() };
        let Some(entry) = self.in_flight_tasks.get_mut(&token.id) else { return revert };
        if let Some(ref sent) = token.title {
            if let Some(f) = entry.title.as_mut() {
                if f.ticket == token.ticket {
                    let f = entry.title.take().unwrap();
                    if ok {
                        if !f.superseded {
                            if let Some(panel) = self.task_panel.as_mut().filter(|p| p.id == token.id) {
                                panel.advance_baseline(Some(&f.sent), None, None);
                            }
                        }
                    } else {
                        if let Some(item) = self.tasks.iter_mut().find(|t| t.id == token.id) {
                            if item.form.title == f.sent { apply_item_title(item, &f.revert_to); }
                        }
                        if let Some(panel) = self.task_panel.as_mut().filter(|p| p.id == token.id) {
                            panel.revert_field_title(&f.sent, &f.revert_to);
                        }
                        revert.title = Some((f.sent, f.revert_to));
                    }
                } else if ok && !f.superseded {
                    f.revert_to = sent.clone();
                }
            }
        }
        if let Some(ref sent) = token.notes {
            if let Some(f) = entry.notes.as_mut() {
                if f.ticket == token.ticket {
                    let f = entry.notes.take().unwrap();
                    if ok {
                        if !f.superseded {
                            if let Some(panel) = self.task_panel.as_mut().filter(|p| p.id == token.id) {
                                panel.advance_baseline(None, Some(&f.sent), None);
                            }
                        }
                    } else {
                        if let Some(item) = self.tasks.iter_mut().find(|t| t.id == token.id) {
                            if item.form.notes == f.sent { apply_item_notes(item, &f.revert_to); }
                        }
                        if let Some(panel) = self.task_panel.as_mut().filter(|p| p.id == token.id) {
                            panel.revert_field_notes(&f.sent, &f.revert_to);
                        }
                        revert.notes = Some((f.sent, f.revert_to));
                    }
                } else if ok && !f.superseded {
                    f.revert_to = sent.clone();
                }
            }
        }
        if let Some(sent) = token.priority {
            if let Some(f) = entry.priority.as_mut() {
                if f.ticket == token.ticket {
                    let f = entry.priority.take().unwrap();
                    if ok {
                        if !f.superseded {
                            if let Some(panel) = self.task_panel.as_mut().filter(|p| p.id == token.id) {
                                panel.advance_baseline(None, None, Some(f.sent));
                            }
                        }
                    } else {
                        if let Some(item) = self.tasks.iter_mut().find(|t| t.id == token.id) {
                            if item.form.priority == f.sent { apply_item_priority(item, f.revert_to); }
                        }
                        if let Some(panel) = self.task_panel.as_mut().filter(|p| p.id == token.id) {
                            panel.revert_field_priority(f.sent, f.revert_to);
                        }
                        revert.priority = Some((f.sent, f.revert_to));
                    }
                } else if ok && !f.superseded {
                    f.revert_to = sent;
                }
            }
        }
        if entry.is_empty() {
            self.in_flight_tasks.remove(&token.id);
        }
        revert
    }

    /// What the task panel asked for.
    fn panel_act(&mut self, a: TAct) -> Act {
        // a subtask title left in the field is made, also when the panel goes
        if let Some(t) = self.task_panel.as_mut().and_then(TaskPanel::take_subtask) { self.new_subtasks.push(t); }
        self.clear_reverted_note_draft();
        match a {
            TAct::None => Act::None,
            TAct::Redraw => Act::Redraw,
            TAct::Unused => Act::Unused,
            TAct::PatchAndTab(id, patch) => self.task_panel_patch(id, patch, true),
            TAct::Back => self.back_from_task_panel(),
            TAct::Close => self.close_task_panel(),
            TAct::Delete(id) => {
                if !self.task_writable(&id) { return Act::Say("This calendar is read-only.".into()); }
                self.confirm_focus = super::confirm::Choice::Cancel;
                self.open_question(Ask::Delete(id));
                Act::Redraw
            }
            TAct::Patch(id, patch) => self.task_panel_patch(id, patch, false),
            TAct::NewSubtask(id, title) => Act::NewSubtask(id, title),
            TAct::CancelCompletion(occurrence) => Act::UntickTask(occurrence),
        }
    }

    fn task_panel_patch(&self, id: String, patch: serde_json::Map<String, serde_json::Value>, tab: bool) -> Act {
        if patch.get("progress").and_then(serde_json::Value::as_str) == Some("completed") {
            if let Some(panel) = self.task_panel.as_ref().filter(|panel| panel.id == id) {
                return Act::CompleteTask { id, target: panel.tick_target.clone(), patch, tab };
            }
        }
        if tab { Act::TaskPatchAndTab(id, patch) } else { Act::TaskPatch(id, patch) }
    }

    /// The panel set through the automation channel, then written (`None`: no panel is open).
    pub fn panel_do(&mut self, f: impl FnOnce(&mut TaskPanel)) -> Option<Act> {
        let tp = self.task_panel.as_mut()?;
        f(tp);
        let a = tp.flush();
        Some(match self.panel_act(a) { Act::None => Act::Redraw, a => a })
    }

    /// What the open panel holds.
    pub fn panel_summary(&self) -> Option<serde_json::Value> { self.task_panel.as_ref().map(|t| t.summary()) }

    /// The panel's changes are written and the panel closes.
    pub fn close_task_panel(&mut self) -> Act { self.select_task(None) }

    pub fn visible_occs(&self) -> Vec<Occ> { self.visible().into_iter().cloned().collect() }

    /// Typed text goes to the page (the editor's fields or the task field).
    pub fn wants_text(&self) -> bool { self.dlg.as_ref().is_some_and(|g| g.wants_text()) || self.editor.is_some() || (self.task_focus && self.view == View::Tasks) || (self.view == View::Tasks && self.task_panel.as_ref().is_some_and(|p| p.wants_text())) || (self.rsvp_focus && self.details.is_some()) }

    /// The editor's Save, as a press on its button would ask it.
    pub fn press_save(&mut self) -> Act {
        if let Some(ed) = self.editor.as_mut() { ed.request_save(); }
        self.editor_act(Act::Redraw)
    }

    /// An answer (0 this, 1 this and following, 2 all) to the scope question.
    pub fn answer(&mut self, n: i32) -> Act { self.answer_scope(n) }

    pub fn cancel_ask(&mut self) { self.ask = None; if let Some(ed) = self.editor.as_mut() { ed.take_pending(); } }

    fn open_question(&mut self, ask: Ask) {
        self.drag = None;
        self.resize = None;
        self.pressed = None;
        self.card_press = None;
        self.hover = None;
        self.ctx = None;
        self.menu = None;
        self.unpeek();
        self.close_preview();
        self.ask = Some(ask);
    }

    pub(super) fn set_scope_context(&mut self, calendars: Vec<serde_json::Value>, me: Vec<String>) {
        self.scope_calendars = calendars;
        self.scope_me = me;
    }

    pub fn ask_move_pub(&mut self, id: String, to: NaiveDateTime, all_day: bool) -> Act { self.ask_move(id, to, all_day) }

    pub fn color_for(&self, cal: &str) -> Rgb {
        self.cals.iter().find(|c| c.id == cal).map(|c| c.color).unwrap_or(tk::CAL_DEFAULT)
    }

    fn occ(&self, id: &str) -> Option<&Occ> { self.occs.iter().find(|o| o.id == id) }

    /// Where occurrence `id` starts as shown, and whether it is all-day: what a drag's Undo puts it back to.
    pub fn occurrence_start(&self, id: &str) -> Option<(NaiveDateTime, bool)> { self.occ(id).map(|o| (o.start, o.all_day)) }

    /// Whether the list of task `id` takes changes.
    pub(super) fn task_writable(&self, id: &str) -> bool {
        self.tasks.iter().find(|t| t.id == id).is_some_and(|t| self.writable(&t.form.list))
    }

    pub fn writable(&self, cal: &str) -> bool { self.cals.iter().any(|c| c.id == cal && c.writable) }

    pub(super) fn update_editor_grant(&mut self, supports: impl FnOnce(&str) -> bool) -> bool {
        let Some((account, _)) = self.editor.as_ref().and_then(Editor::event_id).and_then(|id| id.split_once('~')) else { return false };
        self.set_editor_grant_revoked(!supports(account))
    }

    pub(super) fn set_editor_grant_revoked(&mut self, revoked: bool) -> bool {
        let Some(editor) = self.editor.as_mut() else { return false };
        let changed = editor.set_grant_revoked(revoked);
        if revoked && matches!(self.ask, Some(Ask::SaveScope)) { self.ask = None; }
        changed
    }

    /// Whether a dialog (the editor or a question) has the keyboard and the pointer.
    pub fn modal(&self) -> bool { self.editor.is_some() || self.ask.is_some() || self.dlg.is_some() || self.task_panel.as_ref().is_some_and(|t| t.repeat_dialog_open()) }

    /// Something of the page's own is open over it and has the keyboard: the editor (and its
    /// pickers and suggestions), a question, the head's More menu, the task panel's dropdown or
    /// date picker, the right-click menu, or a drag in progress. The window's page-tools stop then leaves the keys alone.
    pub fn popup_open(&self) -> bool {
        self.modal() || self.preview.is_some() || self.menu.is_some() || self.ctx.is_some() || self.drag.is_some() || self.resize.is_some()
            || self.task_panel.as_ref().is_some_and(|t| t.overlay_open())
    }

    pub(super) fn file_drop_refusal(&self) -> Option<&'static str> {
        if self.editor.is_some() || self.busy.is_some() {
            Some("Finish editing the calendar first, then drop the files again.")
        } else if self.menu.is_some() || self.ctx.is_some() {
            Some("Close the open menu first, then drop the files again.")
        } else if self.drag.is_some() || self.resize.is_some() {
            Some("Finish the calendar drag first, then drop the files again.")
        } else if self.popup_open() {
            Some("Close the calendar overlay first, then drop the files again.")
        } else {
            None
        }
    }

    /// The right-click menu is open.
    pub fn ctx_open(&self) -> bool { self.ctx.is_some() }

    pub(super) fn close_preview(&mut self) -> bool {
        if self.preview.take().is_none() { return false; }
        self.hits.retain(|(h, _)| !matches!(h, Hit::Preview(_)));
        self.card_press = None;
        true
    }

    pub(super) fn preview_contains(&self, x: f32, y: f32) -> bool {
        self.preview.as_ref().is_some_and(|p| p.rect.contains(x, y))
    }

    /// Hides or shows a calendar (the sidebar's tick).
    pub fn toggle_cal(&mut self, i: usize) -> Act {
        let Some(c) = self.cals.get_mut(i) else { return Act::None };
        c.shown = !c.shown;
        Act::Shown(c.id.clone(), c.shown)
    }

    // ---------------- pointer ----------------

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(h, r)| r.contains(x, y) && (self.ask.is_none()
            || matches!(h, Hit::ScopeOpt(_) | Hit::ScopeCancel | Hit::ConfirmYes | Hit::ConfirmNo))).map(|(h, _)| h.clone())
    }

    #[cfg(test)]
    pub(super) fn draw_for_test(&mut self) {
        let mut bitmap = mdshared_text::Bitmap::new(1200, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        self.draw(&mut painter, &super::metrics::Colours::new(false), Rect::new(0.0, 40.0, 260.0, 760.0),
            Rect::new(260.0, 40.0, 940.0, 760.0), Rect::new(0.0, 0.0, 1200.0, 800.0), &Metrics::DEFAULT, false);
    }

    #[cfg(test)]
    pub(super) fn task_rect_for_test(&self, id: &str, box_only: bool) -> Rect {
        self.hits.iter().find(|(hit, _)| match hit {
            Hit::TaskBox(task, _) | Hit::TaskTick(task) if box_only => task == id,
            Hit::TaskRow(task, _) if !box_only => task == id,
            _ => false,
        }).unwrap().1
    }

    #[cfg(test)]
    pub(super) fn task_menu_done_rect_for_test(&self) -> Rect {
        self.ctx.as_ref().unwrap().row_rect(1)
    }

    #[cfg(test)]
    pub(super) fn preview_rect_for_test(&self) -> Option<Rect> {
        self.preview.as_ref().map(|p| p.rect)
    }

    #[cfg(test)]
    pub(super) fn preview_scroll_for_test(&self) -> Option<f32> {
        self.preview.as_ref().map(|p| p.scroll)
    }

    #[cfg(test)]
    pub(super) fn rsvp_answer_for_test(&mut self, i: usize) -> Act {
        self.rsvp_answer(i)
    }

    /// The tooltip of the icon-only button at `x, y` (`ui::tips`): a key naming it, its text and
    /// its place. None over everything else, and while a dialog or the menu is up.
    pub fn tip_at(&self, x: f32, y: f32) -> Option<(String, String, Rect)> {
        if let Some(editor) = self.editor.as_ref().filter(|_| self.ask.is_none()) { return editor.tip_at(x, y); }
        let (h, r) = self.hits.iter().rev().find(|(_, r)| r.contains(x, y))?;
        if let Hit::ScopeOpt(n) = h {
            if let Some(reason) = self.scope_refusal(*n) {
                return Some((if *n == 1 { "following-disabled" } else { "single-disabled" }.into(), reason.into(), *r));
            }
        }
        self.tip_for(h, *r)
    }

    pub fn split_review_button(&self, action: &str, uid: &str) -> Option<Rect> {
        self.hits.iter().find_map(|(hit, rect)| match (action, hit) {
            ("finish", Hit::PreviewSplit(key)) | ("keep", Hit::KeepOriginalSplit(key)) | ("open", Hit::OpenSplitSeries(key))
                if uid.is_empty() || key == uid => Some(*rect),
            _ => None,
        })
    }

    pub(super) fn confirm_split(&mut self, uid: String, summary: String, plan: Option<crate::cal_editor::FinishSplit>) {
        self.confirm_focus = super::confirm::Choice::Cancel;
        self.open_question(Ask::FinishSplit { uid, summary, plan });
    }

    /// Every icon-only button on screen with its tip, in reading order: the keyboard's stops of
    /// the page's buttons (the window's page-tools stop walks them with the arrows).
    pub fn tip_targets(&self) -> Vec<(String, String, Rect)> {
        let mut v: Vec<(String, String, Rect)> = self.hits.iter().filter_map(|(h, r)| self.tip_for(h, *r)).collect();
        v.sort_by(|a, b| ((a.2.cy() / 24.0).round(), a.2.x).partial_cmp(&((b.2.cy() / 24.0).round(), b.2.x)).unwrap_or(std::cmp::Ordering::Equal));
        v.dedup_by(|a, b| a.0 == b.0);
        v
    }

    fn tip_for(&self, h: &Hit, r: Rect) -> Option<(String, String, Rect)> {
        use crate::ui::tips::{self as tip, Cmd};
        if self.editor.is_some() || self.ask.is_some() || self.menu.is_some() || self.ctx.is_some() { return None; }
        let text = match h {
            Hit::PreviewSplit(_) => "Finish split".into(),
            Hit::KeepOriginalSplit(_) => "Keep original".into(),
            Hit::OpenSplitSeries(_) => "Open series".into(),
            Hit::Prev => tip::keyed(match self.view { View::Day => "Previous day", View::Month => "Previous month", _ => "Previous week" }, Cmd::CalPrev),
            Hit::Next => tip::keyed(match self.view { View::Day => "Next day", View::Month => "Next month", _ => "Next week" }, Cmd::CalNext),
            Hit::Today => tip::keyed("Go to today", Cmd::CalToday),
            // the view segments name their key (d / w / m / a / l)
            Hit::Seg(i) => tip::keyed(["Day view", "Week view", "Month view", "Agenda", "Tasks"][(*i).min(4)], Cmd::CalView(*i)),
            Hit::More => "More actions".into(),
            Hit::MiniPrev => "Previous month".into(),
            Hit::MiniNext => "Next month".into(),
            Hit::DetailsEdit => "Edit the event".into(),
            Hit::DetailsMore => "Delete the event".into(),
            Hit::Preview(Some(PreviewAction::Edit)) => "Edit event".into(),
            Hit::Preview(Some(PreviewAction::Duplicate)) => "Duplicate event".into(),
            Hit::Preview(Some(PreviewAction::Delete)) => "Delete event".into(),
            Hit::Preview(Some(PreviewAction::More)) => "More actions".into(),
            Hit::Preview(Some(PreviewAction::Close)) => "Close preview".into(),
            Hit::Preview(Some(PreviewAction::Join)) | Hit::Peek(Some(PeekAction::Join)) => "Open the meeting in your browser".into(),
            Hit::Preview(Some(PreviewAction::CopyLink)) | Hit::Peek(Some(PeekAction::CopyLink)) => "Copy the meeting link".into(),
            Hit::Preview(Some(PreviewAction::OpenMap)) | Hit::Peek(Some(PeekAction::OpenMap)) => "Open in a map".into(),
            Hit::Preview(Some(PreviewAction::CopyRoom)) | Hit::Peek(Some(PeekAction::CopyRoom)) => "Copy the address".into(),
            Hit::TaskClose => "Close".into(),
            // Bulwark AllHoursToggle and HiddenEventsIndicator (display-hours-controls.tsx)
            Hit::AllHours if self.all_hours => format!("Show {}\u{2013}{} only", fmt_hour(self.hour_from, self.h12), fmt_hour(self.hour_to, self.h12)),
            Hit::AllHours => "Show all hours".into(),
            Hit::AllDayToggle if self.allday_open => "Show fewer all-day events".into(),
            Hit::AllDayToggle => "Show all all-day events".into(),
            Hit::Hidden(d, before) => {
                let n = self.hidden_of(*d, *before).0;
                format!("{n} {} {}", if n == 1 { "event" } else { "events" }, if *before { "earlier" } else { "later" })
            }
            _ => return None,
        };
        Some((format!("{h:?}"), text, r))
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        if self.ask.is_some() {
            let hover = self.hit(x, y);
            return std::mem::replace(&mut self.hover, hover.clone()) != hover;
        }
        if self.ask.is_none() { if let Some(g) = self.dlg.as_mut() { return g.pointer_move(x, y); } }
        if self.ask.is_none() && self.dlg.is_none() && self.editor.is_none() && self.ctx.is_none() && !self.more_open() {
            if let Some(preview) = self.preview.as_mut() {
                let extent = preview.extent();
                if preview.scroll_bar.holding() || extent.bar().is_some() {
                    let mv = preview.scroll_bar.pointer_move(extent, x, y);
                    if let Some(off) = mv.offset {
                        preview.scroll = off as f32;
                        self.ptr = (x, y);
                        return true;
                    }
                    if mv.taken {
                        self.ptr = (x, y);
                        return true;
                    }
                }
            }
        }
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { return ed.pointer_move(x, y); } }
        if let Some(m) = self.ctx.as_mut() { return m.route_pointer(x, y).changed; }
        if self.more_open() {
            self.ptr = (x, y);
            let Some(row) = self.more_row_at(x, y) else { return false };
            let menu = self.menu.as_mut().unwrap();
            return std::mem::replace(&mut menu.at, row) != row;
        }
        if self.ask.is_none() && self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut() {
                let inside = tp.contains(x, y);
                let c = tp.pointer_move(x, y);
                if inside { let was = self.hover.take().is_some(); return c || was; }
            }
        }
        let shown_hours = if self.limited() && !self.all_hours { (self.hour_from, self.hour_to) } else { (0, 24) };
        if let Some(r) = self.resize.as_mut() {
            if !r.moved && ((x - r.from.0).abs() > DRAG_PX || (y - r.from.1).abs() > DRAG_PX) { r.moved = true; }
            if !r.moved { return false; }
            let to = resized(r, dragged_minutes(y - r.from.1, self.hour_h), shown_hours);
            let changed = to != r.to;
            r.to = to;
            self.unpeek();
            return changed;
        }
        let geo = Geo { body: self.grid_body, scroll: self.scroll, hour_h: self.hour_h, hours: self.grid_hours(), top: self.grid_top };
        if let Some(d) = self.drag.as_mut() {
            if !d.moved && ((x - d.from.0).abs() > DRAG_PX || (y - d.from.1).abs() > DRAG_PX) { d.moved = true; }
            if d.moved {
                self.ptr = (x, y);
                let target = Self::drop_at(&self.view, &self.cols, geo, d, x, y);
                d.to = target;
                self.unpeek();
                return true;
            }
            return false;
        }
        self.ptr = (x, y);
        let h = self.hit(x, y);
        let changed = h != self.hover;
        self.hover = h;
        let peeked = self.peek_follow();
        changed || peeked
    }

    /// [`pointer_move`](Self::pointer_move), saying what it changed on screen: the controls the
    /// hover left and entered when the plain hover (no dialog, menu, drag or preview) is all it
    /// changed. Anything else is the whole window.
    pub fn pointer_move_redraw(&mut self, x: f32, y: f32) -> crate::ui::fx::Redraw {
        use crate::ui::fx::{hover_redraw, union, Redraw};
        let plain = self.ask.is_none() && self.dlg.is_none() && self.editor.is_none() && self.ctx.is_none() && self.menu.is_none()
            && self.resize.is_none() && self.drag.is_none() && self.preview.is_none() && self.task_panel.is_none() && self.view != View::Tasks;
        let (old, peek, card) = (self.hover.clone(), self.peek.clone(), self.peek_rect);
        if !self.pointer_move(x, y) { return Redraw::Nothing; }
        // something changed that is neither the hover nor the card: not known
        if !plain || (self.hover == old && self.peek == peek) { return Redraw::Whole; }
        let peeked = if self.peek != peek { self.peek_redraw(card) } else { Redraw::Nothing };
        let hovered = if self.hover != old { hover_redraw(old.as_ref(), self.hover.as_ref(), |h| self.hover_reach(h)) } else { Redraw::Nothing };
        match (peeked, hovered) {
            (Redraw::Whole, _) | (_, Redraw::Whole) => Redraw::Whole,
            (Redraw::Nothing, r) | (r, Redraw::Nothing) => r,
            (Redraw::Rect(a), Redraw::Rect(b)) => Redraw::Rect(union(a, b)),
        }
    }

    /// What the preview card asks to be drawn after it came, went or moved to another event:
    /// where it stood (`was`) and the places it can stand now. The whole window when that is not
    /// known without drawing (an agenda row's card is placed by its text).
    pub fn peek_redraw(&self, was: Option<Rect>) -> crate::ui::fx::Redraw {
        use crate::ui::fx::{union, Redraw};
        let now = match self.peek.as_deref() {
            Some(_) => match self.peek_zone() { Some(z) => Some(z), None => return Redraw::Whole },
            None => None,
        };
        // the card's shadow reaches past it
        let was = was.map(|r| r.inset(-24.0));
        match (was, now) {
            (Some(a), Some(b)) => Redraw::Rect(union(a, b)),
            (Some(r), None) | (None, Some(r)) => Redraw::Rect(r),
            (None, None) => Redraw::Nothing,
        }
    }

    /// Everywhere the preview card of event `id` can be drawn, shadow included: beside the
    /// event's block, on either side, at any height a card of two to four lines has there. None
    /// for an agenda row, which places it by its text.
    fn peek_zone(&self) -> Option<Rect> {
        const W: f32 = 280.0;
        let at = self.peek_anchor?;
        if at.w > 400.0 { return None; }
        let area = self.content;
        let (top, hmin, hmax) = (area.y + HEAD_H, 62.0f32, (area.h - HEAD_H - 16.0).clamp(102.0, 340.0));
        let y_for = |h: f32| at.y.clamp(top, (area.bottom() - h - 8.0).max(top));
        let (y0, y1) = (y_for(hmin).min(y_for(hmax)), y_for(hmin).max(y_for(hmax)) + hmax);
        // right of the block when it fits, else left of it: both, clipped to the area
        let (x0, x1) = ((at.x - 8.0 - W).max(area.x + 8.0), (at.right() + 8.0 + W).min(area.right()));
        (x1 > x0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0).inset(-24.0))
    }

    /// Where a hover on `h` changes what is drawn: `Ok(None)` for what looks the same hovered (a
    /// time slot, a day's cell), `Err` for what is not known to stay inside its hit rectangles.
    fn hover_reach(&self, h: &Hit) -> Result<Option<Rect>, ()> {
        let same = |a: &Hit, b: &Hit| match (a, b) {
            // an event's every part lights together (`Hit::Resize` is its edge)
            (Hit::Event(x) | Hit::Resize(x, _), Hit::Event(y) | Hit::Resize(y, _)) => x == y,
            _ => a == b,
        };
        match h {
            Hit::Slot(_) | Hit::Cell(_) | Hit::DayHead(_) => Ok(None),
            Hit::Event(_) | Hit::Resize(..) | Hit::Today | Hit::New | Hit::MiniDay(_) | Hit::Cal(_) | Hit::Sec(_) | Hit::TaskList(_) | Hit::Row(_)
            | Hit::TaskRow(..) | Hit::AllDayToggle | Hit::AllDayMore(_) | Hit::More1(_) | Hit::Hidden(..) | Hit::Seg(_) => {
                let mut all: Option<Rect> = None;
                for (_, r) in self.hits.iter().filter(|(x, _)| same(x, h)) {
                    all = Some(all.map_or(*r, |a| crate::ui::fx::union(a, *r)));
                }
                all.map(Some).ok_or(())
            }
            _ => Err(()),
        }
    }

    /// The pointer left the window or the window lost the keyboard: no hover, no preview. True
    /// when something drawn changed.
    pub fn leave(&mut self) -> bool {
        self.ptr = (-1.0, -1.0);
        let had = self.hover.take().is_some();
        self.unpeek() || had
    }

    // ---------------- the hover preview (Event hover preview) ----------------

    /// The preview follows the pointer (Bulwark calendar-app.tsx:1016 handleHoverEvent): off
    /// shows none; Instant shows the event under the pointer at once; a delay waits for the
    /// window's timer (`take_peek_arm`, `peek_fire`). None over a dialog, a menu or a drag, nor for
    /// the event whose details are open. True when the drawn preview changed.
    fn peek_follow(&mut self) -> bool {
        if self.peek_quiet() { return self.unpeek(); }
        let ev = self.peek_target();
        if ev.is_some() && ev == self.peek {
            let anchor = ev.as_deref().and_then(|id| self.hover_anchor(id));
            self.peek_wait = None;
            self.peek_leave = false;
            return std::mem::replace(&mut self.peek_anchor, anchor) != anchor;
        }
        // The card stays while the pointer reads it, including over other events behind it.
        if self.peek.is_some() && self.on_card() {
            self.peek_leave = false;
            self.peek_wait = None;
            return false;
        }
        if ev.is_none() {
            // left its event: the card waits a moment for the pointer to reach it
            if self.peek.is_some() {
                if !self.peek_leave { self.peek_leave = true; self.peek_arm = Some(PEEK_GRACE_MS); }
                self.peek_wait = None;
                return false;
            }
            return self.unpeek();
        }
        self.peek_leave = false;
        if self.hover_delay == 0 {
            self.peek_anchor = ev.as_deref().and_then(|id| self.hover_anchor(id));
            self.peek = ev;
            self.peek_wait = None;
            return true;
        }
        if self.peek_wait != ev { self.peek_wait = ev; self.peek_arm = Some(self.hover_delay as u64); }
        self.peek.take().is_some()
    }

    /// No preview now: off, a dialog, a menu or a drag.
    fn peek_quiet(&self) -> bool {
        self.hover_delay < 0 || self.preview.is_some() || self.modal() || self.ctx.is_some() || self.menu.is_some() || self.drag.as_ref().is_some_and(|d| d.moved)
    }

    /// The event (a grid block, a chip, an agenda row) under the pointer that may be previewed:
    /// not the one whose details are open.
    fn peek_target(&self) -> Option<String> {
        match &self.hover { Some(Hit::Event(id)) | Some(Hit::Row(id)) => Some(id.clone()), _ => None }
            .filter(|id| !(self.details.is_some() && self.sel.as_deref() == Some(id.as_str())))
    }

    fn on_card(&self) -> bool { self.peek_rect.is_some_and(|r| r.contains(self.ptr.0, self.ptr.1)) }

    fn hover_anchor(&self, id: &str) -> Option<Rect> {
        self.hits.iter().rev().find(|(h, r)| {
            matches!(h, Hit::Event(i) | Hit::Row(i) if i == id) && r.contains(self.ptr.0, self.ptr.1)
        }).map(|(_, r)| *r)
    }

    /// Where the preview card was last drawn.
    pub fn peek_rect(&self) -> Option<Rect> { self.peek_rect }

    /// No preview, and none waiting. True when one was drawn.
    pub fn unpeek(&mut self) -> bool {
        self.peek_wait = None;
        self.peek_arm = None;
        self.peek_leave = false;
        self.peek_rect = None;
        self.peek_anchor = None;
        self.hits.retain(|(h, _)| !matches!(h, Hit::Peek(_)));
        self.peek.take().is_some()
    }

    /// A delay for the window's timer (the preview's wait, or the grace after the pointer left),
    /// once each: the window arms `Timer::CalPeek` with it and calls [`Page::peek_fire`].
    pub fn take_peek_arm(&mut self) -> Option<u64> { self.peek_arm.take() }

    /// The timer ran out: the event the pointer still rests on is previewed, or after the grace
    /// the card goes unless the pointer reached it or came back. True when the drawing changed.
    pub fn peek_fire(&mut self) -> bool {
        if self.peek_quiet() { return self.unpeek(); }
        if self.peek_leave {
            self.peek_leave = false;
            if self.on_card() || (self.peek.is_some() && self.peek_target() == self.peek) { return false; }
            let had = self.unpeek();
            // resting on another event now: its own wait starts
            self.peek_follow();
            return had;
        }
        let Some(id) = self.peek_wait.take() else { return false };
        if self.peek_target().as_deref() != Some(id.as_str()) { return false; }
        self.peek_anchor = self.hover_anchor(&id);
        self.peek = Some(id);
        true
    }

    /// Where an event dragged to the pointer lands: its new start, snapped.
    fn drop_at(view: &View, cols: &[(NaiveDate, Rect)], g: Geo, d: &Drag, x: f32, y: f32) -> Option<NaiveDateTime> {
        let col = cols.iter().find(|(_, r)| x >= r.x && x < r.right())?;
        match view {
            View::Month => Some(col.0.and_time(d.start.time())),
            _ if d.all_day => Some(col.0.and_hms_opt(0, 0, 0)?),
            // a timed event dropped on the all-day strip keeps its time (the markers' strip above
            // limited hours is not the all-day strip: it counts as their first hour)
            _ if y < g.top => Some(col.0.and_time(d.start.time())),
            _ => {
                // the pointer's time, inside the shown hours, less the grab (measured from the
                // event's real start, so one that begins above limited hours keeps its minutes
                // when moved sideways)
                let (h0, h1) = (g.hours.0 as f32 * 60.0, g.hours.1 as f32 * 60.0);
                let at = ((y - g.body.y + g.scroll) / g.hour_h * 60.0 + h0).clamp(h0, h1 - SNAP_MIN as f32);
                // on the markers' strip above the hours: their first hour
                let mins = if y < g.body.y { h0 as i64 } else { ((at - d.grab_dy / g.hour_h * 60.0).round() as i64).clamp(0, 24 * 60 - SNAP_MIN) };
                let mins = (mins / SNAP_MIN) * SNAP_MIN;
                Some(col.0.and_hms_opt(0, 0, 0)? + Duration::minutes(mins))
            }
        }
    }

    /// The timed events of day `d` wholly above (`before`) or below the shown hours: how many,
    /// and the start (minutes) of the earliest (Bulwark partitionByDisplayHours,
    /// lib/calendar-display-range.ts:65).
    fn hidden_of(&self, d: NaiveDate, before: bool) -> (usize, Option<i64>) {
        if !self.limited() || self.all_hours { return (0, None); }
        let (m0, m1) = (self.hour_from as i64 * 60, self.hour_to as i64 * 60);
        let mut n = 0;
        let mut first: Option<i64> = None;
        for o in self.visible().into_iter().filter(|o| timed_on(o, d)) {
            let (s, e) = span_mins(o);
            if (before && e <= m0) || (!before && s >= m1) {
                n += 1;
                first = Some(first.map_or(s, |f| f.min(s)));
            }
        }
        (n, first)
    }

    /// Shows the whole day and scrolls to `mins` (Bulwark revealMinutes).
    fn reveal(&mut self, mins: i64) {
        self.all_hours = true;
        self.scroll = ((mins as f32 / 60.0 - 0.5) * HOUR).max(0.0);
        self.scroll_set = true;
    }

    /// The gutter's switch: the whole day or the set hours, the time at the top kept in place.
    fn toggle_all_hours(&mut self) {
        let (h0, _) = self.grid_hours();
        let top = h0 as f32 * 60.0 + self.scroll / self.hour_h.max(1.0) * 60.0;
        self.all_hours = !self.all_hours;
        let (n0, _) = self.grid_hours();
        self.scroll = ((top - n0 as f32 * 60.0) / 60.0 * HOUR).max(0.0);
        self.scroll_set = true;
    }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        if self.ask.is_some() {
            self.hover = self.hit(x, y);
            self.pressed = self.hover.clone();
            return Act::Redraw;
        }
        if self.ask.is_none() { if let Some(g) = self.dlg.as_mut() { let a = g.press(x, y); return self.dlg_act(a); } }
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { let a = ed.press(x, y, clicks); return self.editor_act(a); } }
        // a press outside the right-click menu only closes it; one on it waits for the release
        if let Some(m) = self.ctx.as_ref() {
            if m.contains(x, y) { return Act::None; }
            self.ctx = None;
            if !self.preview_contains(x, y) { self.close_preview(); }
            return Act::Redraw;
        }
        if self.more_open() {
            let row = self.more_row_at(x, y);
            self.pressed = row.map(Hit::Menu);
            if let Some(row) = row { self.menu.as_mut().unwrap().at = row; }
            return Act::Redraw;
        }
        // the task panel takes the presses on it; a press elsewhere leaves it, and what it held goes first
        let mut before = Act::None;
        if self.ask.is_none() && self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut() {
                if tp.contains(x, y) {
                    self.task_focus = false;
                    self.pressed = None;
                    let a = tp.press(x, y);
                    return self.panel_act(a);
                }
                let a = tp.blur();
                before = self.panel_act(a);
            }
        }
        let after = self.press_page(x, y, clicks);
        match before { Act::None | Act::Redraw => after, b => Act::Seq(vec![b, after]) }
    }

    fn press_page(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        if let Some((id, at)) = self.card_press.take() {
            if clicks >= 2 && (x - at.0).abs() <= DRAG_PX && (y - at.1).abs() <= DRAG_PX {
                self.close_preview();
                self.pressed = None;
                return Act::Edit(id);
            }
        }
        if self.preview_contains(x, y) {
            let preview = self.preview.as_mut().unwrap();
            let extent = preview.extent();
            let res = preview.scroll_bar.press(extent, x, y, std::time::Instant::now());
            if let Some(off) = res.offset { preview.scroll = off as f32; }
            if res.taken {
                self.pressed = None;
                return Act::Redraw;
            }
            preview.focus = None;
            self.pressed = self.hit(x, y);
            return Act::Redraw;
        }
        let closed_preview = self.close_preview();
        // the card: clicking a button on the hover card runs it; clicking elsewhere opens the
        // persistent card (and double-clicking opens the event's editor)
        if let Some(id) = self.peek.clone().filter(|_| self.peek_rect.is_some_and(|r| r.contains(x, y))) {
            let h = self.hit(x, y);
            if matches!(h, Some(Hit::Peek(Some(_)))) {
                self.hover = h.clone();
                self.pressed = h;
                return Act::Redraw;
            }
            self.unpeek();
            self.pressed = None;
            self.card_press = Some((id.clone(), (x, y)));
            self.sel = Some(id.clone());
            if clicks >= 2 { return Act::Edit(id); }
            self.preview_event(id.clone(), x, y);
            return Act::Select(id);
        }
        self.unpeek();
        let h = self.hit(x, y);
        self.hover = h.clone();
        self.pressed = h.clone();
        self.task_focus = matches!(h, Some(Hit::TaskAdd));
        self.rsvp_focus = matches!(h, Some(Hit::RsvpNote));
        match h {
            Some(Hit::Retry) => Act::Redraw,
            Some(Hit::Resize(id, top)) => {
                self.sel = Some(id.clone());
                if clicks >= 2 { self.pressed = None; return Act::Edit(id); }
                if let Some(o) = self.occ(&id).cloned() {
                    self.resize = Some(Resize { id: id.clone(), top, start: o.start, end: o.end, from: (x, y), moved: false, to: (o.start, o.end) });
                }
                Act::Select(id)
            }
            Some(Hit::Event(id)) => {
                let moved_ok = self.occ(&id).is_some_and(|o| o.kind == 0 && self.writable(&o.calendar));
                self.sel = Some(id.clone());
                if clicks >= 2 { self.pressed = None; return Act::Edit(id); }
                if let Some(o) = self.occ(&id).cloned().filter(|_| moved_ok) {
                    let top = self.grab_top(&o).unwrap_or(y);
                    self.drag = Some(Drag { id: id.clone(), start: o.start, dur: o.end - o.start, all_day: o.all_day, grab_dy: (y - top).max(0.0), from: (x, y), moved: false, to: None });
                }
                Act::Select(id)
            }
            Some(Hit::Row(id)) => {
                self.sel = Some(id.clone());
                if clicks >= 2 { self.pressed = None; return Act::Edit(id); }
                Act::Select(id)
            }
            Some(Hit::TaskRow(id, _)) => {
                let already_open = self.task_panel.as_ref().is_some_and(|tp| tp.id == id);
                if already_open { self.close_task_panel() } else { self.select_task(Some(id)) }
            }
            // a task's box on the grid selects its task too (the tick is on release)
            Some(Hit::TaskTick(id)) => { self.sel = Some(id.clone()); Act::Select(id) }
            Some(Hit::TaskBox(..)) | Some(Hit::TaskAdd) | Some(Hit::RsvpNote) => Act::Redraw,
            Some(Hit::Slot(t)) if clicks >= 2 => { self.pressed = None; self.new_at(t) }
            Some(Hit::Cell(d)) if clicks >= 2 => { self.pressed = None; let t = d.and_hms_opt(9, 0, 0).unwrap(); self.new_at(t) }
            Some(Hit::Slot(_)) | Some(Hit::Cell(_)) => { self.sel = None; Act::Select(String::new()) }
            Some(_) => Act::Redraw,
            None if closed_preview => Act::Redraw,
            None => Act::None,
        }
    }

    /// A new event at `t`, on the hour; a day cell starts at 09:00.
    fn new_at(&self, t: NaiveDateTime) -> Act {
        let all_day = matches!(self.view, View::Month) && false;
        Act::New(t, t + self.length(), all_day)
    }

    /// How long a new event lasts (Settings > Calendar > Default event length).
    fn length(&self) -> Duration { Duration::minutes(if self.event_len > 0 { self.event_len } else { 60 }) }

    /// The top of an occurrence's block as last drawn (to take a drag at the right place).
    fn event_top(&self, o: &Occ) -> Option<f32> {
        self.hits.iter().find(|(h, _)| matches!(h, Hit::Event(id) if *id == o.id)).map(|(_, r)| r.y)
    }

    /// Where a drag measures its grab from: in the time grid the y of the event's real start,
    /// even when limited hours draw it clipped (it may lie above the grid), so a drop keeps the
    /// minutes the pointer did not move; elsewhere the drawn top.
    fn grab_top(&self, o: &Occ) -> Option<f32> {
        if matches!(self.view, View::Day | View::Week) && timed_on(o, o.start.date()) {
            let (s, _) = span_mins(o);
            return Some(self.grid_body.y + (s - self.grid_hours().0 as i64 * 60) as f32 / 60.0 * self.hour_h - self.scroll);
        }
        self.event_top(o)
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        if self.ask.is_some() {
            let hit = self.pressed.take();
            if hit != self.hit(x, y) { return Act::Redraw; }
            return match hit {
                Some(Hit::ScopeOpt(n)) => self.answer_scope(n),
                Some(Hit::ScopeCancel | Hit::ConfirmNo) => { self.cancel_ask(); Act::Redraw }
                Some(Hit::ConfirmYes) => self.confirm_action(),
                _ => Act::Redraw,
            };
        }
        if self.ask.is_none() { if let Some(g) = self.dlg.as_mut() { let a = g.release(x, y); return self.dlg_act(a); } }
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { let a = ed.release(x, y); return self.editor_act(a); } }
        if let Some(preview) = self.preview.as_mut().filter(|pv| pv.scroll_bar.holding()) {
            let extent = preview.extent();
            let res = preview.scroll_bar.release(extent, x, y);
            if let Some(off) = res.offset { preview.scroll = off as f32; }
            return Act::Redraw;
        }
        self.refresh_task_menu_permissions();
        if let Some(m) = self.ctx.as_mut() {
            if !m.contains(x, y) { return Act::None; }
            m.pointer(x, y);
            return match m.activate() { Some((a, _)) => { self.ctx = None; self.ctx_chose(a) } None => Act::None };
        }
        if self.more_open() {
            let pressed = self.pressed.take();
            if let Some(Hit::Menu(row)) = pressed {
                if self.more_row_at(x, y) == Some(row) { return self.choose_more(row); }
            }
            if !self.more_contains(x, y) { self.menu_close(); }
            return Act::Redraw;
        }
        if self.ask.is_none() && self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut().filter(|tp| tp.pressing() || tp.contains(x, y)) { let a = tp.release(x, y); return self.panel_act(a); }
        }
        if let Some(r) = self.resize.take() {
            self.pressed = None;
            if !r.moved {
                return if (x - r.from.0).abs() <= DRAG_PX && (y - r.from.1).abs() <= DRAG_PX && self.rect_of_event(&r.id).is_some_and(|rect| rect.contains(x, y)) {
                    self.preview_event(r.id, x, y)
                } else { Act::Redraw };
            }
            if r.to == (r.start, r.end) { return Act::Redraw; }
            let series = self.occ(&r.id).is_some_and(|o| o.rid.is_some());
            if series {
                self.set_scope(ScopeFor::Resize(r.id, r.to.0, r.to.1));
                return Act::Redraw;
            }
            return Act::Resize(r.id, r.to.0, r.to.1, 2);
        }
        if let Some(d) = self.drag.take() {
            self.pressed = None;
            if d.moved {
                let Some(to) = d.to.filter(|t| *t != d.start) else { return Act::Redraw };
                return self.ask_move(d.id, to, d.all_day);
            }
            return if (x - d.from.0).abs() <= DRAG_PX && (y - d.from.1).abs() <= DRAG_PX {
                self.preview_event(d.id, x, y)
            } else { Act::Redraw };
        }
        let Some(p) = self.pressed.take() else { return Act::None };
        if self.hit(x, y).as_ref() != Some(&p) { return Act::Redraw; }
        match p {
            Hit::Retry => Act::Refresh,
            Hit::New if self.view == View::Tasks => Act::NewTaskButton,
            Hit::New => {
                let t = if self.anchor == self.today { (self.now + Duration::hours(1)).date().and_hms_opt((self.now.hour() + 1).min(23), 0, 0).unwrap_or(self.now) } else { self.shown_day(self.anchor).and_hms_opt(9, 0, 0).unwrap() };
                Act::New(t, t + self.length(), false)
            }
            Hit::Today => self.nav("today"),
            Hit::Prev => self.nav("prev"),
            Hit::Next => self.nav("next"),
            Hit::Seg(i) => { self.set_view(VIEWS[i.min(VIEWS.len() - 1)]); Act::Range }
            Hit::TaskClose => self.close_task_panel(),
            Hit::More => self.open_more(),
            Hit::Event(id) | Hit::Row(id) => self.preview_event(id, x, y),
            Hit::Preview(Some(action)) => self.preview_action(action),
            Hit::Peek(Some(action)) => self.peek_action(action),
            Hit::Rsvp(i) => self.rsvp_answer(i),
            Hit::AllHours => { self.toggle_all_hours(); Act::Redraw }
            Hit::AllDayToggle => { self.allday_open = !self.allday_open; Act::Redraw }
            Hit::AllDayMore(_) => { self.allday_open = true; Act::Redraw }
            Hit::Hidden(d, before) => {
                let first = self.hidden_of(d, before).1.unwrap_or(if before { 0 } else { self.hour_to as i64 * 60 });
                self.reveal(first);
                Act::Redraw
            }
            Hit::MiniPrev => { self.mini_step(-1); Act::Redraw }
            Hit::MiniNext => { self.mini_step(1); Act::Redraw }
            Hit::MiniDay(d) => {
                // a day the Week view hides (or the month's) opens as a Day
                let hidden = self.view == View::Week && self.hides(d);
                self.goto(d);
                if self.view == View::Month || hidden { self.view = View::Day; }
                Act::Range
            }
            Hit::Cal(i) => self.toggle_cal(i),
            Hit::TaskList(i) => {
                let id = self.task_lists.get(i).map(|l| l.0.clone());
                self.task_list = if self.task_list == id { None } else { id };
                Act::Range
            }
            Hit::Sec(k) => { if let Some(o) = self.sections_open.get_mut(k as usize) { *o = !*o; } Act::Redraw }
            Hit::DayHead(d) => { self.goto(d); self.set_view(View::Day); Act::Range }
            Hit::More1(d) => { self.goto(d); self.set_view(View::Day); Act::Range }
            Hit::TaskTick(id) => match self.occ(&id) {
                Some(o) if !self.writable(&o.calendar) => Act::Say("This calendar is read-only.".into()),
                Some(o) => {
                    let occurrence = crate::cal_extra::task_occurrence_id(&o.base, o.rid.as_deref());
                    if self.task_ticks_saving.contains(&occurrence) { Act::Redraw }
                    else { Act::TaskDone(occurrence, !o.done) }
                }
                None => Act::Redraw,
            },
            Hit::TaskBox(id, target) => {
                let occurrence = target.occurrence_id(&id);
                if self.task_ticks_saving.contains(&occurrence) { return Act::Redraw; }
                if !self.task_writable(&id) { return Act::Say("This calendar is read-only.".into()); }
                if self.task_ticks.contains(&occurrence) {
                    Act::UntickTask(occurrence)
                } else if target.progress.as_deref() == Some("completed") {
                    Act::TaskDone(id, false)
                } else {
                    Act::TickTask(id, target)
                }
            }
            Hit::DetailsEdit => match self.details.as_ref().map(|d| d.id.clone()) { Some(id) => Act::Edit(id), None => Act::None },
            Hit::DetailsMore => match self.sel.clone() { Some(id) => self.ask_delete(id), None => Act::None },
            Hit::PreviewSplit(uid) => Act::PreviewSplit(uid),
            Hit::KeepOriginalSplit(uid) => Act::KeepOriginalSplit(uid),
            Hit::OpenSplitSeries(uid) => Act::OpenSplitSeries(uid),
            _ => Act::Redraw,
        }
    }

    /// Delete the occurrence: a plain event asks "sure?", a series asks which ones.
    pub fn ask_delete(&mut self, id: String) -> Act {
        self.close_preview();
        let Some(o) = self.occ(&id).cloned() else { return Act::None };
        if o.kind != 0 { return Act::Say("Delete it from its own view.".into()); }
        if !self.writable(&o.calendar) { return Act::Say("This calendar is read-only.".into()); }
        self.confirm_focus = super::confirm::Choice::Cancel;
        if o.rid.is_some() { self.set_scope(ScopeFor::Delete(id)); }
        else { self.open_question(Ask::Delete(id)); }
        Act::Redraw
    }

    fn ask_move(&mut self, id: String, to: NaiveDateTime, all_day: bool) -> Act {
        let series = self.occ(&id).is_some_and(|o| o.rid.is_some());
        if series {
            self.set_scope(ScopeFor::Move(id, to, all_day));
            Act::Redraw
        } else { Act::Move(id, to, all_day, 2) }
    }

    fn set_scope(&mut self, scope: ScopeFor) {
        use crate::{cal_editor as ce, calendar};
        let id = match &scope { ScopeFor::Delete(id) | ScopeFor::Move(id, ..) | ScopeFor::Resize(id, ..) | ScopeFor::Color(id, ..) | ScopeFor::Rsvp(id, ..) => id };
        self.single_refusal = None;
        self.following_refusal = None;
        if let (Some(master), Some(rid)) = (self.split_masters.get(calendar::base_id(id)), calendar::rid_of(id)) {
            let out = match &scope {
                ScopeFor::Move(id, to, all_day) => Some(Editor::move_occurrence(master, id, *to, *all_day, &self.scope_calendars, &self.scope_me)),
                ScopeFor::Resize(id, start, end) => Some(Editor::resize_occurrence(master, id, *start, *end, &self.scope_calendars, &self.scope_me)),
                _ => None,
            };
            if let Some(out) = out {
                let (data, _) = ce::build_data(&out.form, out.event.as_ref(), out.occ.as_ref().map(|(_, s, e)| (*s, *e)));
                self.single_refusal = out.event.as_ref().and_then(|event| ce::single_edit_refusal(event, &data));
                self.following_refusal = ce::split_edit_refusal(master, rid, &data);
            } else if matches!(scope, ScopeFor::Delete(_)) {
                self.following_refusal = ce::split_date_refusal(master, rid);
            }
        }
        self.open_question(Ask::Scope(scope));
    }

    fn answer_scope(&mut self, n: i32) -> Act {
        if self.scope_refusal(n).is_some() {
            return Act::Redraw;
        }
        match self.ask.take() {
            Some(Ask::Scope(ScopeFor::Delete(id))) => self.confirm_delete(id, n),
            Some(Ask::Delete(id)) => self.confirm_delete(id, 2),
            Some(Ask::Scope(ScopeFor::Move(id, to, all_day))) => Act::Move(id, to, all_day, n),
            Some(Ask::Scope(ScopeFor::Resize(id, s, e))) => Act::Resize(id, s, e, n),
            Some(Ask::Scope(ScopeFor::Color(id, color))) => Act::SetColor(id, color, n),
            Some(Ask::Scope(ScopeFor::Rsvp(id, status, note))) => Act::Rsvp(id, status, note, n),
            Some(Ask::SaveScope) => match self.editor.as_mut().and_then(|e| e.take_pending().map(|o| (e, o))) {
                Some((ed, out)) => { ed.busy = true; ed.error = None; Act::Save(Box::new(SaveReq { out, scope: n })) }
                None => Act::Redraw,
            },
            _ => Act::Redraw,
        }
    }

    fn confirm_delete(&mut self, id: String, scope: i32) -> Act {
        if let Some(ed) = self.editor.as_mut().filter(|ed| ed.event_id() == Some(crate::calendar::base_id(&id))) {
            ed.busy = true;
            ed.error = None;
            self.pending_editor_delete = Some(id.clone());
        }
        Act::Delete(id, scope)
    }

    pub(super) fn editor_delete_done(&mut self, id: &str, result: &Result<(), String>) {
        if self.pending_editor_delete.as_deref() != Some(id) { return; }
        self.pending_editor_delete = None;
        if self.editor.as_ref().and_then(Editor::event_id) == Some(crate::calendar::base_id(id)) {
            self.editor_done(result.clone());
        }
    }

    fn confirm_action(&mut self) -> Act {
        match self.ask.take() {
            Some(Ask::Delete(id)) => self.confirm_delete(id, 2),
            Some(Ask::Unsubscribe(id)) => Act::Unsubscribe(id),
            Some(Ask::FinishSplit { uid, plan, .. }) => Act::ConfirmSplit(uid, plan),
            _ => Act::Redraw,
        }
    }

    fn scope_refusal(&self, n: i32) -> Option<&'static str> {
        match (&self.ask, n) {
            (Some(Ask::SaveScope | Ask::Scope(ScopeFor::Move(..) | ScopeFor::Resize(..))), 0) => self.single_refusal,
            (Some(Ask::Scope(ScopeFor::Color(..) | ScopeFor::Rsvp(..))), 1) => Some(crate::cal_editor::COLOR_SCOPE_REFUSAL),
            (Some(Ask::Scope(ScopeFor::Rsvp(id, ..))), 2)
                if self.rsvp_master_ok.get(crate::calendar::base_id(id)) == Some(&false) =>
                Some("You can only reply to this occurrence."),
            (Some(Ask::Scope(_) | Ask::SaveScope), 1) => self.following_refusal,
            _ => None,
        }
    }

    /// What the editor asked for with its last press or key: close, delete, save (a series asks
    /// which occurrences first).
    fn editor_act(&mut self, a: Act) -> Act {
        let Some(ed) = self.editor.as_mut() else { return a };
        match ed.take_act() {
            EdAct::None | EdAct::Redraw => a,
            EdAct::Close if ed.has_unsaved_changes() => Act::CloseEditor,
            EdAct::Close => { self.editor = None; Act::Redraw }
            EdAct::Delete(id) => self.ask_delete(id),
            EdAct::Duplicate(id) => Act::Duplicate(id),
            EdAct::OpenAttachment(url) => Act::OpenAttachment(url),
            EdAct::Save => match ed.save_out() {
                None => Act::Redraw,
                Some(out) if out.series => {
                    let times = out.occ.as_ref().map(|(_, start, end)| (*start, *end));
                    let (data, _) = crate::cal_editor::build_data(&out.form, out.event.as_ref(), times);
                    self.single_refusal = out.event.as_ref().and_then(|event| crate::cal_editor::single_edit_refusal(event, &data));
                    self.following_refusal = out.id.as_deref().and_then(|id| self.split_masters.get(crate::calendar::base_id(id)))
                        .zip(out.occ.as_ref()).and_then(|(master, (rid, _, _))| crate::cal_editor::split_edit_refusal(master, rid, &data));
                    ed.keep_pending(out);
                    self.open_question(Ask::SaveScope);
                    Act::Redraw
                }
                Some(out) => { ed.busy = true; ed.error = None; Act::Save(Box::new(SaveReq { out, scope: 2 })) }
            },
        }
    }

    /// The write the editor's save started has landed: the editor closes, or shows why not.
    pub fn editor_done(&mut self, res: Result<(), String>) {
        match res {
            Ok(()) => self.editor = None,
            Err(e) => if let Some(ed) = self.editor.as_mut() { ed.busy = false; ed.error = Some(e); },
        }
    }

    pub(super) fn dropdown_event<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>, keyed: bool, event: &mdshared_ui::host::Event) -> Option<Act> {
        if self.ask.is_some() || self.ctx.is_some() || self.more_open() { return None; }
        if let Some(dialog) = self.dlg.as_mut() {
            return dialog.dropdown_event(cx, keyed, event).then_some(Act::Redraw);
        }
        if let Some(editor) = self.editor.as_mut() {
            return editor.dropdown_event(cx, keyed, event).then_some(Act::Redraw);
        }
        if self.view == View::Tasks {
            let action = self.task_panel.as_mut()?.dropdown_event(cx, keyed, event)?;
            return Some(self.panel_act(action));
        }
        None
    }

    /// The wheel or a touchpad: `dy` down, `dx` forward (later dates), px. The lists and the
    /// hours scroll; with Free scrolling on (Bulwark calendarFreeScroll, calendar-app.tsx:525) the
    /// month moves a week at a time, a sideways scroll moves the Day and Week views a day at a
    /// time, and the agenda grows by 30 days at its end. Off, they move only with the arrows.
    pub fn wheel(&mut self, dx: f32, dy: f32) -> Act {
        if let Some(g) = self.dlg.as_mut().filter(|_| self.ask.is_none()) { return if g.wheel(dy) { Act::Redraw } else { Act::None }; }
        // an open time list in the editor scrolls under the wheel (the pointer's place)
        if let Some(ed) = self.editor.as_mut().filter(|_| self.ask.is_none() && self.dlg.is_none()) { let (x, y) = ed.pointer(); return if ed.wheel(x, y, dy) { Act::Redraw } else { Act::None }; }
        if self.editor.is_some() || self.ask.is_some() || self.dlg.is_some() || self.more_open() || self.ctx_open() { return Act::None; }
        if let Some(preview) = self.preview.as_mut().filter(|pv| pv.rect.contains(self.ptr.0, self.ptr.1)) {
            let max = (preview.body_height - preview.body_area.h).max(0.0);
            if max > 0.0 {
                preview.scroll = (preview.scroll + dy).clamp(0.0, max);
            }
            return Act::Redraw;
        }
        let peeked = self.unpeek() | self.close_preview();
        if self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut() {
                let compact = compact_task_pane(self.content.w);
                if compact || tp.contains(self.ptr.0, self.ptr.1) || tp.contains(tp.ptr.0, tp.ptr.1) {
                    return if tp.wheel(dy) { Act::Redraw } else { Act::None };
                }
            }
        }
        let sideways = dx.abs() > dy.abs();
        if self.free_scroll && (self.view == View::Month && !sideways || matches!(self.view, View::Day | View::Week) && sideways) {
            self.wheel_acc += if sideways { dx } else { dy };
            let steps = (self.wheel_acc / FREE_STEP).trunc() as i64;
            if steps == 0 { return if peeked { Act::Redraw } else { Act::None }; }
            self.wheel_acc -= steps as f32 * FREE_STEP;
            self.free_step(steps);
            return Act::Range;
        }
        if sideways { return if peeked { Act::Redraw } else { Act::None }; }
        let max = match self.view {
            View::Day | View::Week => { let (h0, h1) = self.grid_hours(); (h1 - h0) as f32 * self.hour_h - self.grid_body.h.max(0.0) }
            View::Agenda => self.agenda_max(),
            View::Tasks => (self.scroll_height - self.scroll_area.h).max(0.0),
            View::Month => 0.0,
        };
        // the agenda's end: free scrolling reads the next 30 days
        if dy > 0.0 && self.scroll >= max.max(0.0) - 0.5 && self.extend_agenda() {
            return Act::ExtendAgenda;
        }
        let s = (self.scroll + dy).clamp(0.0, max.max(0.0));
        let changed = s != self.scroll;
        self.scroll = s;
        self.scroll_set = true;
        if changed || peeked { Act::Redraw } else { Act::None }
    }

    /// A free scroll of `n` steps: a week of the month grid, a day of the Day or Week view.
    fn free_step(&mut self, n: i64) {
        match self.view {
            View::Month => {
                let s = self.range().0 + Duration::days(7 * n);
                self.free_start = Some(s);
                // the month the grid mostly shows: its third row
                self.anchor = s + Duration::days(17);
                self.mini = self.anchor.with_day(1).unwrap_or(self.anchor);
            }
            View::Week => {
                // a day at a time over the shown days: the first column is always one of them
                let mut s = self.range().0;
                for _ in 0..n.abs() {
                    s += Duration::days(n.signum());
                    for _ in 0..7 { if self.hides(s) { s += Duration::days(n.signum()); } else { break; } }
                }
                self.free_start = Some(s);
                self.anchor = s;
                self.mini = s.with_day(1).unwrap_or(s);
            }
            _ => {
                let d = self.anchor + Duration::days(n);
                self.anchor = d;
                self.mini = d.with_day(1).unwrap_or(d);
            }
        }
        self.sel = None;
        self.details = None;
    }

    // ---------------- keys ----------------

    /// The head's More menu. Import and Subscribe are available in the event views.
    pub fn open_more(&mut self) -> Act {
        let anchor = self.hits.iter().find(|(h, _)| *h == Hit::More).map(|(_, r)| *r).unwrap_or_default();
        let mut items = self.toolbar_hidden.clone();
        items.retain(|(_, action)| self.tasks_enabled || *action != MenuAct::View(View::Tasks));
        if self.view != View::Tasks {
            items.push(("Import…".into(), MenuAct::Import));
            items.push(("Import from URL…".into(), MenuAct::ImportUrl));
            items.push(("Subscribe to a calendar…".into(), MenuAct::Subscribe));
        }
        items.push(("Refresh".into(), MenuAct::Refresh));
        if !items.iter().any(|(_, a)| *a == MenuAct::GoToday) {
            items.push(("Go to today".into(), MenuAct::GoToday));
        }
        self.pressed = None;
        self.hover = None;
        self.menu = Some(MenuState { anchor, rect: Rect::default(), items, at: 0 });
        Act::Redraw
    }

    fn choose_more(&mut self, i: usize) -> Act {
        let Some(m) = self.menu.take() else { return Act::None };
        self.pressed = None;
        match m.items.get(i).map(|x| x.1) {
            Some(MenuAct::Refresh) => Act::Refresh,
            Some(MenuAct::GoToday) => self.nav("today"),
            Some(MenuAct::Prev) => self.nav("prev"),
            Some(MenuAct::Next) => self.nav("next"),
            Some(MenuAct::View(view)) => { self.set_view(view); Act::Range }
            Some(MenuAct::Import) => Act::ImportPick,
            Some(MenuAct::ImportUrl) => self.open_import_url(),
            Some(MenuAct::Subscribe) => self.open_subscribe(),
            None => Act::Redraw,
        }
    }

    /// The head's More menu closes (a dialog takes its place).
    pub fn menu_close(&mut self) {
        if self.menu.take().is_some() { self.pressed = None; }
    }

    /// Whether the search shortcut has a page surface to dismiss before taking focus.
    pub(super) fn search_popup_open(&self) -> bool {
        self.popup_open() || self.text_menu_open()
            || self.view == View::Tasks && self.task_panel.as_ref().is_some_and(|p| p.notes.menu_open())
    }

    /// Close the topmost transient before search. Dialogs keep ownership of their drafts.
    pub(super) fn dismiss_search_popup(&mut self) -> bool {
        if self.modal() { return false; }
        let closed = if self.text_menu_open() {
            textin::cancel_inputs(self)
        } else if let Some(panel) = self.task_panel.as_mut().filter(|p| self.view == View::Tasks && p.notes.menu_open()) {
            panel.notes.cancel()
        } else if self.ctx.is_some() {
            self.close_ctx();
            true
        } else if let Some(preview) = self.preview.as_mut().filter(|p| p.location.menu_open()) {
            preview.location.cancel()
        } else if self.more_open() {
            self.menu_close();
            true
        } else {
            self.close_preview()
                || self.view == View::Tasks && self.task_panel.as_mut().is_some_and(|panel| panel.dismiss_picker())
                || (self.drag.take().is_some() | self.resize.take().is_some())
        };
        if closed { self.pressed = None; }
        closed
    }

    pub(super) fn more_open(&self) -> bool { self.menu.is_some() }

    pub(super) fn more_contains(&self, x: f32, y: f32) -> bool {
        self.menu.as_ref().is_some_and(|menu| menu.rect.contains(x, y))
    }

    fn more_row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.more_contains(x, y) { return None; }
        self.hits.iter().rev().find_map(|(hit, rect)| match hit {
            Hit::Menu(row) if rect.contains(x, y) => Some(*row),
            _ => None,
        })
    }

    pub fn open_subscribe(&mut self) -> Act {
        self.menu = None;
        self.dlg = Some(super::cal_dialogs::Dlg::new(super::cal_dialogs::Dialog::Subscribe(super::cal_dialogs::SubDlg::new("", "", "", None, 60))));
        Act::Redraw
    }

    pub fn open_import_url(&mut self) -> Act {
        use super::cal_dialogs::{Dialog, Dlg, UrlDlg};
        self.menu_close();
        self.dlg = Some(Dlg::new(Dialog::Url(UrlDlg::new())));
        Act::Redraw
    }

    pub fn show_import(&mut self, review: super::cal_dialogs::ImportDlg) {
        self.dlg = Some(super::cal_dialogs::Dlg::new(super::cal_dialogs::Dialog::Import(review)));
    }

    pub fn finish_url_import(&mut self, request: &std::sync::Arc<crate::cal_extra::FeedRead>, result: Result<super::cal_dialogs::ImportDlg, String>) -> bool {
        use super::cal_dialogs::Dialog;
        let Some(dlg) = self.dlg.as_mut() else { return false };
        if !matches!(&dlg.d, Dialog::Url(d) if d.request.as_ref().is_some_and(|r| std::sync::Arc::ptr_eq(r, request))) {
            return false;
        }
        match result {
            Ok(review) => self.show_import(review),
            Err(e) => dlg.failed(e),
        }
        true
    }

    pub fn leave_task_field(&mut self) -> Act {
        let Some(panel) = self.task_panel.as_mut() else { return Act::None };
        let act = panel.blur();
        self.panel_act(act)
    }

    pub fn new_event(&self) -> Act {
        // a day the view shows (the Week view may hide the anchor's)
        let start = self.shown_day(self.anchor).and_hms_opt(9, 0, 0).unwrap();
        Act::New(start, start + self.length(), false)
    }

    /// A key for the open import or subscription dialog (`repeat`: held, never a second Import
    /// or Subscribe). None when no dialog has the keyboard.
    pub fn dlg_key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>, repeat: bool) -> Option<Act> {
        if self.ask.is_some() { return None; }
        let a = self.dlg.as_mut()?.key(name, mods, typed, repeat);
        Some(self.dlg_act(a))
    }

    /// [`dlg_act`](Self::dlg_act) for the automation's `cal dialog ok`.
    pub fn dialog_act_pub(&mut self, a: super::cal_dialogs::DAct) -> Act { self.dlg_act(a) }

    /// What a dialog asked, as the page's act.
    fn dlg_act(&mut self, a: super::cal_dialogs::DAct) -> Act {
        use super::cal_dialogs::DAct;
        match a {
            DAct::None => Act::None,
            DAct::Redraw => Act::Redraw,
            DAct::Unused => Act::None,
            DAct::Close => { self.dlg = None; Act::Redraw }
            DAct::FetchUrl(url) => Act::ImportUrl(url),
            DAct::Import { target, keep_alerts, picked } => {
                if let Some(super::cal_dialogs::Dialog::Import(d)) = self.dlg.as_mut().map(|g| &mut g.d) { d.busy = true; d.error = None; }
                Act::ImportRun { target, keep_alerts, picked }
            }
            DAct::CheckImportResults => Act::CheckImportResults,
            DAct::Subscribe { id, url, name, color, interval } => {
                if let Some(super::cal_dialogs::Dialog::Subscribe(s)) = self.dlg.as_mut().map(|g| &mut g.d) { s.busy = true; s.error = None; }
                Act::SubscribeRun { id, url, name, color, interval }
            }
        }
    }

    /// A Calendar action of the shortcut table (a key resolved by `shortcuts::resolve`, or the
    /// palette's command of the same name).
    pub fn shortcut(&mut self, a: crate::shortcuts::Action) -> Act {
        use crate::shortcuts::Action;
        match a {
            Action::Cal(to) => self.nav(to),
            Action::CalView(0) => { self.set_view(View::Day); Act::Range }
            Action::CalView(1) => { self.set_view(View::Week); Act::Range }
            Action::CalView(2) => { self.set_view(View::Month); Act::Range }
            Action::CalView(3) => { self.set_view(View::Agenda); Act::Range }
            Action::CalView(4) if self.tasks_enabled => { self.set_view(View::Tasks); Act::Range }
            Action::NewEvent => self.new_event(),
            _ => Act::Unused,
        }
    }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        if let Some(a) = self.dlg_key(name, mods, typed, false) { return a; }
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { let a = ed.key(name, mods, typed, self.today); return self.editor_act(a); } }
        self.refresh_task_menu_permissions();
        if let Some(m) = self.ctx.as_mut() {
            return match name {
                KeyName::Escape | KeyName::Tab => { self.ctx = None; Act::Redraw }
                KeyName::Down => { m.step(true); Act::Redraw }
                KeyName::Up => { m.step(false); Act::Redraw }
                KeyName::Enter | KeyName::Space => match m.activate() { Some((a, _)) => { self.ctx = None; self.ctx_chose(a) } None => Act::Redraw },
                KeyName::Char(c) => match m.access_key(*c) { Some(a) => { self.ctx = None; self.ctx_chose(a) } None => Act::None },
                _ => Act::None,
            };
        }
        if self.preview.is_some() && self.ask.is_none() {
            if *name == KeyName::Escape { self.close_preview(); return Act::Redraw; }
            if matches!(name, KeyName::Enter | KeyName::Space) && !mods.ctrl && !mods.alt {
                if let Some(action) = self.preview.as_ref().and_then(|p| p.focus) { return self.preview_action(action); }
            }
            if super::calendar_dropdown::tab_key(name, mods) {
                use super::calendar_dropdown::next_stop;
                let body_actions = &self.preview.as_ref().unwrap().focus_spans;
                let stops: Vec<_> = [
                    PreviewAction::More, PreviewAction::Close,
                    PreviewAction::Join, PreviewAction::CopyLink, PreviewAction::OpenMap, PreviewAction::CopyRoom,
                    PreviewAction::Rsvp(0), PreviewAction::Rsvp(1), PreviewAction::Rsvp(2),
                    PreviewAction::Edit, PreviewAction::Duplicate, PreviewAction::Delete,
                ].into_iter()
                    .filter(|action| {
                        self.hits.iter().any(|(hit, _)| *hit == Hit::Preview(Some(*action)))
                            || body_actions.iter().any(|(a, _, _)| a == action)
                    }).map(Some).collect();
                if !stops.is_empty() {
                    let preview = self.preview.as_mut().unwrap();
                    preview.location_focused = false;
                    preview.focus = next_stop(&stops, preview.focus, mods.shift);
                    if let Some(action) = preview.focus { preview.scroll_into_view(action); }
                }
                return Act::Redraw;
            }
        }
        if let Some(a) = &self.ask {
            let scope = matches!(a, Ask::Scope(_) | Ask::SaveScope);
            if !scope {
                use super::confirm::{Choice, Key};
                return match self.confirm_focus.on_key(name, false) {
                    Some(Key::Move(choice)) => { self.confirm_focus = choice; Act::Redraw }
                    Some(Key::Answer(Choice::Cancel)) => { self.cancel_ask(); Act::Redraw }
                    Some(Key::Answer(Choice::Action)) => self.confirm_action(),
                    None => Act::None,
                };
            }
            return match name {
                // Cancel is the dialog's only button: Escape, Enter and Space answer it
                KeyName::Escape | KeyName::Enter | KeyName::Space => { self.ask = None; if let Some(ed) = self.editor.as_mut() { ed.take_pending(); } Act::Redraw }
                KeyName::Char('1') => self.answer_scope(0),
                KeyName::Char('2') => self.answer_scope(1),
                KeyName::Char('3') => self.answer_scope(2),
                _ => Act::None,
            };
        }
        if let Some(menu) = self.menu.as_mut() {
            let last = menu.items.len().saturating_sub(1);
            match name {
                KeyName::Escape | KeyName::Tab => self.menu_close(),
                KeyName::Down => menu.at = if menu.at == last { 0 } else { menu.at + 1 },
                KeyName::Up => menu.at = if menu.at == 0 { last } else { menu.at - 1 },
                KeyName::Home => menu.at = 0,
                KeyName::End => menu.at = last,
                KeyName::Enter | KeyName::Space => {
                    let at = menu.at;
                    return self.choose_more(at);
                }
                _ => {}
            }
            return Act::Redraw;
        }
        if self.view == View::Tasks {
            let tab_into_panel = super::calendar_dropdown::tab_key(name, mods) && !self.task_focus;
            let escape_panel = *name == KeyName::Escape && !mods.ctrl && !mods.alt && !self.task_focus;
            if let Some(tp) = self.task_panel.as_mut().filter(|tp| tp.captures() || tab_into_panel || escape_panel) { let a = tp.key(name, mods, typed); return self.panel_act(a); }
        }
        if self.task_focus && self.view == View::Tasks {
            match name {
                KeyName::Escape if self.task_field.is_empty() => { self.task_focus = false; return Act::Redraw; }
                KeyName::Enter => {
                    let t = self.task_field.text().trim().to_string();
                    if t.is_empty() { return Act::None; }
                    self.task_field.field_mut().set_text("");
                    return Act::NewTask(t);
                }
                _ => return match self.task_field.key_pass(name, mods, typed) { field::Outcome::Unused => Act::Unused, _ => Act::Redraw },
            }
        }
        if self.rsvp_focus && self.details.as_ref().is_some_and(|d| d.rsvp.is_some()) {
            match name {
                KeyName::Escape if self.rsvp_note.is_empty() => { self.rsvp_focus = false; return Act::Redraw; }
                KeyName::Tab => { self.rsvp_focus = false; return Act::Redraw; }
                // Enter sends the note with the answer already given
                KeyName::Enter => {
                    let cur = self.details.as_ref().and_then(|d| d.rsvp.clone()).and_then(|s| ANSWERS.iter().position(|a| a.1 == s));
                    return match cur { Some(i) => self.rsvp_answer(i), None => Act::Say("Choose Accept, Maybe or Decline to send the note with it.".into()) };
                }
                _ => return match self.rsvp_note.key_pass(name, mods, typed) { field::Outcome::Unused => Act::Unused, _ => Act::Redraw },
            }
        }
        if mods.ctrl || mods.alt { return Act::Unused; }
        match name {
            // the page's single keys, as the shortcut table resolves them (nothing while
            // single-key shortcuts are off)
            KeyName::Char(_) => {
                use crate::shortcuts as keys;
                let ctx = keys::Ctx { single_keys: keys::single_keys_on(), tasks_enabled: self.tasks_enabled, mac: mdshared_ui::keys::MAC, ..Default::default() };
                self.shortcut(keys::resolve_key(keys::Place::Calendar, ctx, name, mods))
            }
            KeyName::Enter => match self.sel.clone() { Some(id) => Act::Edit(id), None => Act::Unused },
            KeyName::Delete => match self.sel.clone() { Some(id) => self.ask_delete(id), None => Act::Unused },
            KeyName::F(10) if crate::shortcuts::resolve_key(crate::shortcuts::Place::Calendar, Default::default(), name, mods) == crate::shortcuts::Action::ContextMenu => self.context_key(),
            KeyName::F(5) => Act::Refresh,
            KeyName::Left | KeyName::PageUp if self.view != View::Tasks => self.nav("prev"),
            KeyName::Right | KeyName::PageDown if self.view != View::Tasks => self.nav("next"),
            KeyName::Escape if self.sel.is_some() => { self.sel = None; self.details = None; self.rsvp_focus = false; Act::Select(String::new()) }
            _ => Act::Unused,
        }
    }

    // ---------------- drawing ----------------

    fn split_notice_height(&self) -> f32 {
        if self.content.w < 800.0 { 64.0 } else { 40.0 }
    }

    fn split_review_height(&self) -> f32 {
        self.split_notice_height() * self.split_review.len() as f32
    }

    fn recurrence_notice_height(&self) -> f32 {
        if self.recurrence_limited && self.view != View::Tasks { 30.0 } else { 0.0 }
    }

    /// Draws the sidebar in `side` and the page in `r` (the content area). `win`: the whole
    /// window, for the dialogs.
    pub fn draw(&mut self, p: &mut Painter, cols: &super::metrics::Colours, side: Rect, r: Rect, win: Rect, m: &Metrics, focused: bool) {
        let pal = &cols.pal;
        let mut old_events = std::mem::take(&mut self.event_motion);
        self.agenda_row_scale = m.data_row_scale;
        self.hits.clear();
        self.cols.clear();
        self.scroll_area = Rect::default();
        self.scroll_height = 0.0;
        self.win = win;
        self.draw_side(p, pal, side, m);
        p.fill(r, pal.page);
        self.content = r;
        self.draw_head(p, pal, r, m);
        let mut body = Rect::new(r.x, r.y + HEAD_H, r.w, (r.h - HEAD_H).max(0.0));
        if let Some(error) = &self.refresh_error {
            let notice = Rect::new(body.x, body.y, body.w, body.h.min(40.0));
            let clip = p.clip(notice);
            let width = overlay::dialog_button_w(p, "Try again");
            let retry = Rect::new(notice.right() - width - 12.0, notice.cy() - tk::BTN_H_SMALL / 2.0, width, tk::BTN_H_SMALL);
            p.fill(notice, mix(pal.warn, pal.page, 0.9));
            p.text(Face::Ui, m.text_small, notice.x + 16.0, notice.cy(), error, pal.text, (retry.x - notice.x - 24.0).max(0.0));
            let hit = Hit::Retry;
            kit::animate(p, control_key(&hit), retry, self.ix(&hit), |p, h, pr| overlay::draw_dialog_button(p, pal, retry, "Try again", false, h, pr));
            self.hits.push((hit, retry));
            p.restore(clip);
            body.y += notice.h;
            body.h -= notice.h;
        }
        let h = self.split_notice_height();
        for split in &self.split_review {
            if body.h < h { break; }
            let notice = Rect::new(body.x, body.y, body.w, h);
            p.fill(notice, mix(pal.warn, pal.page, 0.9));
            let mut right = notice.right() - 12.0;
            for (label, hit) in [("Finish split", Hit::PreviewSplit(split.uid.clone())),
                ("Keep original", Hit::KeepOriginalSplit(split.uid.clone())), ("Open series", Hit::OpenSplitSeries(split.uid.clone()))] {
                if matches!(hit, Hit::PreviewSplit(_)) && !split.can_finish { continue; }
                let width = overlay::dialog_button_w(p, label);
                let button = Rect::new(right - width, notice.bottom() - 7.0 - tk::BTN_H_SMALL, width, tk::BTN_H_SMALL);
                kit::animate(p, control_key(&hit), button, self.ix(&hit), |p, h, pr| overlay::draw_dialog_button(p, pal, button, label, false, h, pr));
                self.hits.push((hit, button));
                right = button.x - 8.0;
            }
            let text_width = if h > 40.0 { notice.w - 24.0 } else { right - notice.x - 12.0 };
            let text = format!("Interrupted split for “{}” on {}", split.title, split.cutoff);
            p.text(Face::Ui, m.text_small, notice.x + 12.0, notice.y + 18.0, &text, pal.text, text_width.max(0.0));
            p.fill(Rect::new(notice.x, notice.bottom() - 1.0, notice.w, 1.0), pal.line);
            body.y += h;
            body.h -= h;
        }
        if self.loading {
            let clip = p.clip(body);
            self.draw_loading(p, pal, body);
            p.restore(clip);
        } else if let Some(n) = self.note.clone() {
            if self.note_retry {
                let r = crate::ui::states::load_error(p, pal, m.text, body, &n, control_key(&Hit::Retry), self.ix(&Hit::Retry));
                self.hits.push((Hit::Retry, r));
            } else {
                p.text_center(Face::Ui, m.text, Rect::new(body.x, body.y, body.w, body.h.min(160.0)), &n, pal.muted);
            }
        } else {
            let clip = p.clip(body);
            let notice_h = self.recurrence_notice_height().min(body.h);
            if notice_h > 0.0 {
                let notice = Rect::new(body.x, body.y, body.w, notice_h);
                p.fill(notice, mix(pal.warn, pal.page, 0.9));
                p.text(Face::Ui, m.text_small, notice.x + 16.0, notice.cy(),
                    crate::calendar::LIMITED_NOTICE, pal.text, (notice.w - 32.0).max(0.0));
                body.y += notice.h;
                body.h = (body.h - notice.h).max(0.0);
            }
            match self.view {
                View::Day | View::Week => self.draw_grid(p, cols, body, m, focused),
                View::Month => self.draw_month(p, pal, body, m),
                View::Agenda => self.draw_agenda(p, pal, body, m),
                View::Tasks => self.draw_tasks(p, pal, body, m, focused),
            }
            p.restore(clip);
        }
        self.bar.draw(p, pal, self.scroll_extent(), false);
        if let Some(b) = &self.busy {
            let w = (p.measure(Face::Ui, m.text_small, b) + 28.0).min(r.w - 24.0);
            let br = Rect::new((r.cx() - w / 2.0).round(), r.bottom() - 46.0, w, tk::BTN_H_SMALL);
            crate::ui::elevation::mid(p, br, tk::RADIUS_POPUP, pal.dark);
            p.frame(br, tk::RADIUS_POPUP, pal.popup, pal.line);
            p.text_center(Face::Ui, m.text_small, br, b, pal.text);
        }
        self.draw_peek(p, cols, m);
        self.draw_menu(p, pal, m);
        self.draw_event_preview(p, cols, m);
        self.refresh_task_menu_permissions();
        if let Some(menu) = self.ctx.as_mut() { menu.draw_in(p, pal, win); }
        if self.view == View::Tasks { if let Some(tp) = self.task_panel.as_mut() { tp.draw_dialog(p, pal, win, focused && self.ask.is_none()); } }
        if let Some(ed) = self.editor.as_mut() { ed.draw(p, pal, win, r, m, focused, self.today); }
        if let Some(g) = self.dlg.as_mut() { g.draw(p, pal, win, m, focused && self.ask.is_none()); }
        self.draw_ask(p, pal, m);
        // Only interactions that disappeared in this redraw are retired.
        old_events.0.retain(|key| !self.event_motion.0.contains(key));
    }

    fn preview_event(&mut self, id: String, x: f32, y: f32) -> Act {
        if self.occ(&id).is_some_and(|o| o.kind == 0) {
            self.unpeek();
            self.card_press = Some((id.clone(), (x, y)));
            self.preview = Some(EventPreview {
                id, clicked: (x, y), rect: Rect::default(), focus: None,
                location: TextArea::new().read_only(true).timer_name("mdmail.area.cal-location").menu_look(super::elevation::menu_look()),
                location_area: None, location_focused: false,
                scroll: 0.0,
                scroll_bar: crate::ui::kit::scroll::Scroll::new("calendar-preview-bar"),
                body_area: Rect::default(),
                body_height: 0.0,
                focus_spans: Vec::new(),
            });
        }
        Act::Redraw
    }

    pub(super) fn preview_location_event<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>,
        keyed: bool, event: &mdshared_ui::host::Event) -> mdshared_ui::textarea::Outcome {
        use mdshared_ui::{host::Event, textarea::Outcome};
        if self.modal() || self.ctx_open() { return Outcome::Unused; }
        let Some(preview) = self.preview.as_mut() else { return Outcome::Unused };
        let Some(area) = preview.location_area else { return Outcome::Unused };
        let outcome = preview.location.on_event(cx, area, keyed && preview.location_focused, event);
        if matches!(outcome, Outcome::Focus) {
            preview.location_focused = true;
            preview.focus = None;
        } else if matches!(event, Event::Press { x, y, .. } if !area.rect.contains(*x, *y)) && !outcome.taken() {
            preview.location_focused = false;
        }
        outcome
    }

    fn rsvp_for_occ(&self, o: &Occ) -> Option<&str> {
        self.rsvp_of.get(&o.id).or_else(|| self.rsvp_of.get(&o.base)).map(String::as_str)
    }

    fn card_meta_for(&self, o: &Occ) -> Option<&CardMeta> {
        self.card_meta.get(&o.id)
    }

    fn room_for(&self, id: &str) -> String {
        if let Some(d) = self.details.as_ref().filter(|d| d.id == id) {
            if let Some(loc) = d.physical_location.as_deref() { return loc.to_string(); }
            if !d.location.is_empty() { return d.location.clone(); }
            if let Some(m) = self.card_meta.get(id) { return m.location.clone(); }
            return self.occ(id).map(|o| o.location.to_string()).unwrap_or_default();
        }
        if let Some(m) = self.card_meta.get(id) { return m.location.clone(); }
        self.occ(id).map(|o| o.location.to_string()).unwrap_or_default()
    }

    fn meeting_link_for(&self, id: &str) -> Option<String> {
        if let Some(d) = self.details.as_ref().filter(|d| d.id == id) {
            return d.meeting_link.clone();
        }
        self.card_meta.get(id).and_then(|m| m.meeting_link.clone())
    }

    fn push_clipped_hit(&mut self, hit: Hit, rect: Rect, clip: Rect) {
        let x0 = rect.x.max(clip.x);
        let y0 = rect.y.max(clip.y);
        let x1 = rect.right().min(clip.right());
        let y1 = rect.bottom().min(clip.bottom());
        if x1 > x0 && y1 > y0 {
            self.hits.push((hit, Rect::new(x0, y0, x1 - x0, y1 - y0)));
        }
    }

    fn preview_action(&mut self, action: PreviewAction) -> Act {
        let Some(preview) = self.preview.as_ref() else { return Act::None };
        let id = preview.id.clone();
        match action {
            PreviewAction::Join => self.meeting_link_for(&id).map_or(Act::Redraw, Act::OpenMeeting),
            PreviewAction::CopyLink => self.meeting_link_for(&id).map_or(Act::Redraw, |text| Act::CopyText { text, said: "Meeting link copied".into() }),
            PreviewAction::OpenMap => {
                let room = self.room_for(&id);
                if room.trim().is_empty() { Act::Redraw } else { Act::OpenMap(room) }
            }
            PreviewAction::CopyRoom => {
                let room = self.room_for(&id);
                if room.trim().is_empty() { Act::Redraw } else { Act::CopyText { text: room, said: "Address copied".into() } }
            }
            PreviewAction::Rsvp(i) => {
                let Some((_, st)) = ANSWERS.get(i) else { return Act::None };
                self.begin_rsvp(id, (*st).to_string(), None)
            }
            PreviewAction::More => {
                let anchor = self.hits.iter().find(|(h, _)| *h == Hit::Preview(Some(action))).map_or(preview.rect, |(_, r)| *r);
                let items = self.event_menu(&id);
                self.ctx_for = Some(id);
                self.ctx = Some(Menu::new_marked(items, anchor.x, anchor.bottom(), false).access_keys(true).min_width(220.0));
                Act::Redraw
            }
            PreviewAction::Edit => { self.close_preview(); Act::Edit(id) }
            PreviewAction::Duplicate => { self.close_preview(); Act::Duplicate(id) }
            PreviewAction::Delete => { self.close_preview(); self.ask_delete(id) }
            PreviewAction::Close => { self.close_preview(); Act::Redraw }
        }
    }

    fn peek_action(&mut self, action: PeekAction) -> Act {
        let Some(id) = self.peek.clone() else { return Act::None };
        match action {
            PeekAction::Join => self.meeting_link_for(&id).map_or(Act::Redraw, Act::OpenMeeting),
            PeekAction::CopyLink => self.meeting_link_for(&id).map_or(Act::Redraw, |text| Act::CopyText { text, said: "Meeting link copied".into() }),
            PeekAction::OpenMap => {
                let room = self.room_for(&id);
                if room.trim().is_empty() { Act::Redraw } else { Act::OpenMap(room) }
            }
            PeekAction::CopyRoom => {
                let room = self.room_for(&id);
                if room.trim().is_empty() { Act::Redraw } else { Act::CopyText { text: room, said: "Address copied".into() } }
            }
        }
    }

    /// Draws the subtle footer button with an optional danger-hover tint (used for Delete).
    #[allow(clippy::too_many_arguments)]
    fn draw_card_foot_btn(&mut self, p: &mut Painter, pal: &Palette, r: Rect, icon: &str, label: &str, hit: Hit, danger_hover: bool, focused: bool, m: &Metrics) {
        let ix = self.ix(&hit);
        if danger_hover && (ix.hovered || ix.pressed) {
            let fill = mix(pal.popup, pal.danger, if ix.pressed { 0.2 } else { 0.12 });
            p.rbox(r, tk::RADIUS, fill);
            p.icon(icon, 14.0, r.x + 14.0, r.cy(), pal.danger);
            p.text(Face::Ui, m.text_small, r.x + 26.0, r.cy(), label, pal.danger, (r.w - 32.0).max(0.0));
        } else {
            kit::button(p, pal, control_key(&hit), r, Some(icon), label, kit::Role::Subtle, ix);
        }
        if focused { mdshared_ui::focus::draw_ring(p, pal, r, tk::RADIUS); }
        self.hits.push((hit, r));
    }

    fn draw_event_preview(&mut self, p: &mut Painter, cols: &super::metrics::Colours, m: &Metrics) {
        use mdshared_ui::gfx::Wrap;
        let pal = &cols.pal;
        let Some(preview) = self.preview.as_ref() else { return };
        let focus = preview.focus;
        let Some(o) = self.occ(&preview.id).cloned() else { self.close_preview(); return };
        let point = preview.clicked;
        // The same multi-day event can have more than one chip. Use the nearest drawn instance.
        let anchor = self.hits.iter().filter(|(h, _)| matches!(h, Hit::Event(id) | Hit::Row(id) if *id == o.id))
            .map(|(_, r)| *r).min_by(|a, b| {
                let distance = |r: Rect| (point.0 - point.0.clamp(r.x, r.right())).powi(2) + (point.1 - point.1.clamp(r.y, r.bottom())).powi(2);
                distance(*a).total_cmp(&distance(*b))
            });
        let Some(anchor) = anchor else { self.close_preview(); return };
        let details = self.details.as_ref().filter(|d| d.id == o.id);
        let meta = self.card_meta_for(&o);
        let color = details.map_or_else(|| self.color_of_occ(&o), |d| d.color);
        let duration = details.and_then(|d| d.duration).unwrap_or(o.end - o.start);
        let when = format!("{} \u{00b7} {}", self.fmt.when(&o), crate::cal_fmt::event_duration(duration, o.all_day));
        let location = self.room_for(&o.id);
        let has_room = !location.trim().is_empty();
        // Merged Details for this occurrence are authoritative (including an absent link).
        let has_meeting = if let Some(d) = details {
            d.meeting_link.is_some()
        } else {
            meta.is_some_and(|m| m.meeting_link.is_some())
        };
        let rsvp = if let Some(d) = details {
            d.rsvp.clone()
        } else {
            self.rsvp_for_occ(&o).map(String::from)
        };
        let organiser = if let Some(d) = details {
            d.organiser.clone()
        } else {
            meta.and_then(|m| m.organiser.clone())
        };
        let other_guests = if let Some(d) = details {
            d.other_guests.clone()
        } else {
            meta.map(|m| m.other_guests.clone()).unwrap_or_default()
        };
        let guests_line = if let Some(d) = details {
            d.guests_line.clone()
        } else {
            meta.map(|m| m.guests_line.clone()).unwrap_or_default()
        };
        let guests_note = details.map(|d| d.guests_note.clone()).unwrap_or_default();
        let title = if o.title.is_empty() { "Untitled event" } else { &o.title }.to_string();
        let calendar = details.map(|d| d.calendar.as_str()).filter(|n| !n.is_empty())
            .or_else(|| self.cals.iter().find(|c| c.id == o.calendar).map(|c| c.name.as_str())).unwrap_or("Calendar").to_string();
        let notes = details.map_or("", |d| d.notes.trim()).to_string();
        let editable = self.writable(&o.calendar);

        let bounds = self.content.inset(8.0);
        let w = bounds.w.min(360.0);
        if w < 140.0 || bounds.h < 100.0 { self.close_preview(); return; }

        let scale = m.text_scale.max(1.0);
        let btn_h = tk::BTN_H_SMALL;
        let join_h = tk::BTN_H;
        let pad = 16.0;
        let line_x_off = 38.0;
        let head_h = btn_h.max(28.0);
        let foot_h = 12.0 + 8.0 + btn_h + 6.0;
        let chrome_h = 10.0 + head_h + foot_h;
        let max_body_view = (bounds.h - chrome_h).max(0.0);

        let measure_body = |p: &mut Painter, right_pad: f32| -> (f32, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32) {
            let text_w = (w - line_x_off - right_pad).max(40.0);
            let when_h = p.paragraph_height_wrapped(Face::Ui, m.text_small, text_w, &when, Wrap::Anywhere).max(16.0 * scale);
            let box_w = (w - pad - right_pad).max(60.0);
            let box_inner_w = (box_w - 12.0).max(40.0);
            let link_row_h = if has_meeting { join_h } else { 0.0 };
            let room_text_w = (box_inner_w - 22.0 - 2.0 * btn_h - 6.0).max(36.0);
            let room_row_h = if has_room {
                (p.paragraph_height(Face::Ui, m.text_small, (room_text_w - 8.0).max(20.0), &location) + 10.0)
                    .clamp(btn_h.max(32.0), (64.0 * scale).round())
            } else { 0.0 };
            let place_gap = if has_meeting && has_room { 6.0 } else { 0.0 };
            let place_h = if has_meeting || has_room { 10.0 + 12.0 + link_row_h + place_gap + room_row_h } else { 0.0 };
            let rsvp_head_h = (18.0 * scale).round();
            let rsvp_h = if rsvp.is_some() { 12.0 + rsvp_head_h + 6.0 + btn_h } else { 0.0 };
            let has_people = organiser.is_some() || !guests_line.is_empty();
            let org_row_h = if organiser.is_some() { (30.0 * scale).round().max(28.0) } else { 0.0 };
            let gline_x_off = if organiser.is_some() { 50.0 } else { pad };
            let gline_w = (w - gline_x_off - right_pad).max(40.0);
            let gline_h = if guests_line.is_empty() { 0.0 } else {
                p.paragraph_height_wrapped(Face::Ui, m.text_small, gline_w, &guests_line, Wrap::Anywhere) + 4.0
            };
            let gnote_h = if guests_note.is_empty() { 0.0 } else {
                p.paragraph_height_wrapped(Face::Ui, m.text_small, gline_w, &guests_note, Wrap::Anywhere) + 4.0
            };
            let people_h = if has_people { 12.0 + org_row_h + gline_h + gnote_h } else { 0.0 };
            let cal_h = 10.0 + (20.0 * scale).round();
            let notes_h = if notes.is_empty() { 0.0 } else {
                10.0 + p.paragraph_height_wrapped(Face::Ui, m.text, text_w, &notes, Wrap::Anywhere).min((88.0 * scale).round())
            };
            let body_h = 8.0 + when_h + place_h + rsvp_h + people_h + cal_h + notes_h + 8.0;
            (body_h, text_w, when_h, box_w, link_row_h, room_row_h, place_gap, rsvp_head_h, org_row_h, gline_w, gline_h, notes_h)
        };

        let first = measure_body(p, pad);
        let scrollable = first.0 > max_body_view + 0.5;
        let right_pad = if scrollable { pad + 10.0 } else { pad };
        let (body_h, text_w, when_h, box_w, link_row_h, room_row_h, place_gap, rsvp_head_h, org_row_h, gline_w, gline_h, notes_h) =
            if scrollable { measure_body(p, right_pad) } else { first };
        let has_people = organiser.is_some() || !guests_line.is_empty();
        let gline_x_off = if organiser.is_some() { 50.0 } else { pad };
        let gnote_h = if guests_note.is_empty() { 0.0 } else {
            p.paragraph_height_wrapped(Face::Ui, m.text_small, gline_w, &guests_note, Wrap::Anywhere) + 4.0
        };

        let total_h = chrome_h + body_h;
        let h = total_h.min(bounds.h);
        let r = preview_rect(bounds, anchor, w, h);

        let head_y = r.y + 10.0;
        let foot_top = (r.bottom() - foot_h + 12.0).max(head_y + head_h + 4.0);
        let body_area = Rect::new(r.x, head_y + head_h, r.w, (foot_top - (head_y + head_h)).max(0.0));
        let max_scroll = (body_h - body_area.h).max(0.0);
        let scroll = {
            let preview = self.preview.as_mut().unwrap();
            preview.rect = r;
            preview.body_area = body_area;
            preview.body_height = body_h;
            preview.scroll = preview.scroll.clamp(0.0, max_scroll);
            preview.focus_spans.clear();
            preview.scroll
        };

        crate::ui::elevation::mid(p, r, tk::RADIUS_POPUP, pal.dark);
        p.frame(r, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        let clip = p.clip(r);
        self.hits.push((Hit::Preview(None), r));

        // 1. Header: colour dot + title + More + Close
        let close_r = Rect::new(r.right() - 10.0 - btn_h, head_y, btn_h, btn_h);
        let more_r = Rect::new(close_r.x - 4.0 - btn_h, head_y, btn_h, btn_h);
        for (action, icon, br) in [(PreviewAction::Close, icons::CROSS, close_r), (PreviewAction::More, icons::MORE, more_r)] {
            self.icon_btn(p, pal, br, icon, Hit::Preview(Some(action)), action == PreviewAction::More && self.ctx_for.as_deref() == Some(o.id.as_str()) && self.ctx.is_some());
            if focus == Some(action) { mdshared_ui::focus::draw_ring(p, pal, br, tk::RADIUS); }
        }
        let head_cy = head_y + head_h / 2.0;
        p.rbox(Rect::new(r.x + pad, (head_cy - 5.0).round(), 10.0, 10.0), tk::RADIUS_SM, color);
        let title_x = r.x + pad + 18.0;
        let title_w = (more_r.x - 8.0 - title_x).max(20.0);
        p.text(Face::Semibold, m.text + 3.0, title_x, head_cy, &title, pal.text, title_w);

        // Clip scrollable body above footer so narrow/short windows never overlap footer buttons
        let body_clip = p.clip(body_area);
        let body_origin_y = body_area.y;

        // 2. Time and length
        let mut y = body_origin_y + 8.0 - scroll;
        let x = r.x + line_x_off;
        p.icon(icons::CLOCK, 14.0, r.x + pad + 7.0, y + 8.0 * scale, pal.muted);
        p.paragraph_wrapped(Face::Ui, m.text_small, x, y, text_w, &when, pal.text, Wrap::Anywhere);
        y += when_h;

        // 3. The next-action box: Join meeting and/or Room
        self.preview.as_mut().unwrap().location_area = None;
        if has_meeting || has_room {
            y += 10.0;
            let box_rect = Rect::new(r.x + pad, y, box_w, 12.0 + link_row_h + place_gap + room_row_h);
            p.frame(box_rect, tk::RADIUS, pal.bar, pal.line);
            let mut by = box_rect.y + 6.0;
            let bx = box_rect.x + 6.0;
            if has_meeting {
                let copy_r = Rect::new(box_rect.right() - 6.0 - btn_h, by + (join_h - btn_h) / 2.0, btn_h, btn_h);
                let join_r = Rect::new(bx, by, (copy_r.x - 6.0 - bx).max(40.0), join_h);
                let join_hit = Hit::Preview(Some(PreviewAction::Join));
                kit::button(p, pal, control_key(&join_hit), join_r, Some(icons::VIDEO), "Join meeting", kit::Role::Primary, self.ix(&join_hit));
                if focus == Some(PreviewAction::Join) { mdshared_ui::focus::draw_ring(p, pal, join_r, tk::RADIUS); }
                self.push_clipped_hit(join_hit, join_r, body_area);
                let rel_top = join_r.y - body_origin_y + scroll;
                self.preview.as_mut().unwrap().focus_spans.push((PreviewAction::Join, rel_top, rel_top + join_r.h));
                let copy_hit = Hit::Preview(Some(PreviewAction::CopyLink));
                kit::button(p, pal, control_key(&copy_hit), copy_r, Some(icons::COPY), "", kit::Role::Subtle, self.ix(&copy_hit));
                if focus == Some(PreviewAction::CopyLink) { mdshared_ui::focus::draw_ring(p, pal, copy_r, tk::RADIUS); }
                self.push_clipped_hit(copy_hit, copy_r, body_area);
                let c_top = copy_r.y - body_origin_y + scroll;
                self.preview.as_mut().unwrap().focus_spans.push((PreviewAction::CopyLink, c_top, c_top + copy_r.h));
                by += link_row_h + place_gap;
            }
            if has_room {
                let copy_r = Rect::new(box_rect.right() - 6.0 - btn_h, by + (room_row_h - btn_h) / 2.0, btn_h, btn_h);
                let map_r = Rect::new(copy_r.x - 2.0 - btn_h, copy_r.y, btn_h, btn_h);
                p.icon(icons::PIN_MAP, 14.0, bx + 11.0, by + room_row_h / 2.0, pal.muted);
                let loc_x = bx + 22.0;
                let loc_w = (map_r.x - 4.0 - loc_x).max(20.0);
                let text_h = p.paragraph_height(Face::Ui, m.text_small, (loc_w - 8.0).max(20.0), &location);
                let loc_y = by + ((room_row_h - text_h) / 2.0 - 4.0).max(0.0);
                let loc_bottom = (by + room_row_h).min(body_area.bottom());
                let vis_top = loc_y.max(body_area.y);
                let vis_h = (loc_bottom - vis_top).max(0.0);
                if vis_h > 4.0 {
                    let area = Area::new(Rect::new(loc_x, loc_y, loc_w, (by + room_row_h - loc_y).max(0.0)), Face::Ui, m.text_small, p.scale);
                    let preview = self.preview.as_mut().unwrap();
                    if preview.location.text() != &*location { preview.location.set_text(&location); }
                    preview.location.draw(p, area, &AreaColors::from_palette(pal), preview.location_focused, false);
                    preview.location_area = Some(Area::new(Rect::new(loc_x, vis_top, loc_w, vis_h), Face::Ui, m.text_small, p.scale));
                }
                let map_hit = Hit::Preview(Some(PreviewAction::OpenMap));
                kit::button(p, pal, control_key(&map_hit), map_r, Some(icons::EXTERNAL), "", kit::Role::Subtle, self.ix(&map_hit));
                if focus == Some(PreviewAction::OpenMap) { mdshared_ui::focus::draw_ring(p, pal, map_r, tk::RADIUS); }
                self.push_clipped_hit(map_hit, map_r, body_area);
                let m_top = map_r.y - body_origin_y + scroll;
                self.preview.as_mut().unwrap().focus_spans.push((PreviewAction::OpenMap, m_top, m_top + map_r.h));
                let copy_hit = Hit::Preview(Some(PreviewAction::CopyRoom));
                kit::button(p, pal, control_key(&copy_hit), copy_r, Some(icons::COPY), "", kit::Role::Subtle, self.ix(&copy_hit));
                if focus == Some(PreviewAction::CopyRoom) { mdshared_ui::focus::draw_ring(p, pal, copy_r, tk::RADIUS); }
                self.push_clipped_hit(copy_hit, copy_r, body_area);
                let c_top = copy_r.y - body_origin_y + scroll;
                self.preview.as_mut().unwrap().focus_spans.push((PreviewAction::CopyRoom, c_top, c_top + copy_r.h));
            }
            y = box_rect.bottom();
        }

        // 4. Your reply (invitations)
        if let Some(st) = rsvp.as_deref() {
            y += 12.0;
            let state_label = rsvp_card_label(st);
            let state_w = p.measure(Face::Semibold, m.text_small, state_label);
            let head_mid = y + rsvp_head_h / 2.0;
            p.text(Face::Ui, m.text_small, r.x + pad, head_mid, "Your reply", pal.muted, (box_w - state_w - 8.0).max(20.0));
            p.text(Face::Semibold, m.text_small, r.x + pad + box_w - state_w, head_mid, state_label, rsvp_card_ink(st, pal), state_w + 2.0);
            y += rsvp_head_h + 6.0;
            let gap = 6.0;
            let bw = ((box_w - 2.0 * gap) / 3.0).floor().max(24.0);
            for (i, (label, status)) in ANSWERS.iter().enumerate() {
                let br = Rect::new(r.x + pad + i as f32 * (bw + gap), y, bw, tk::BTN_H_SMALL);
                let hit = Hit::Preview(Some(PreviewAction::Rsvp(i)));
                let role = if st == *status { kit::Role::Primary } else { kit::Role::Secondary };
                kit::button(p, pal, control_key(&hit), br, None, label, role, self.ix(&hit));
                if focus == Some(PreviewAction::Rsvp(i)) { mdshared_ui::focus::draw_ring(p, pal, br, tk::RADIUS); }
                self.push_clipped_hit(hit, br, body_area);
                let b_top = br.y - body_origin_y + scroll;
                self.preview.as_mut().unwrap().focus_spans.push((PreviewAction::Rsvp(i), b_top, b_top + br.h));
            }
            y += btn_h;
        }

        // 5. Organiser and guests
        if has_people {
            y += 12.0;
            if let Some((org_name, is_me)) = organiser.as_ref() {
                let av = Rect::new(r.x + pad, y + (org_row_h - 24.0) / 2.0, 24.0, 24.0);
                super::list::draw_tile(p, cols, av, org_name, &crate::app::initials(org_name));
                // Right-aligned overlapping avatar stack of other guests
                let stack_n = if other_guests.len() > 4 { 4 } else { other_guests.len() };
                let stack_w = if stack_n == 0 { 0.0 } else { 24.0 + (stack_n - 1) as f32 * 19.0 };
                let stack_x = r.x + pad + box_w - stack_w;
                if stack_n > 0 && stack_x > av.right() + 60.0 {
                    let show_names = if other_guests.len() > 4 { 3 } else { other_guests.len() };
                    for (idx, gname) in other_guests.iter().take(show_names).enumerate() {
                        let gx = stack_x + idx as f32 * 19.0;
                        let gr = Rect::new(gx, av.y, 24.0, 24.0);
                        p.rbox(gr.inset(-2.0), tk::RADIUS_POPUP, pal.popup);
                        super::list::draw_tile(p, cols, gr, gname, &crate::app::initials(gname));
                    }
                    if other_guests.len() > 4 {
                        let gx = stack_x + 3.0 * 19.0;
                        let gr = Rect::new(gx, av.y, 24.0, 24.0);
                        p.rbox(gr.inset(-2.0), tk::RADIUS_POPUP, pal.popup);
                        p.rbox(gr, tk::RADIUS, pal.hover);
                        let more_lbl = format!("+{}", other_guests.len() - 3);
                        p.text_center(Face::Semibold, tk::TEXT_CAPTION, gr, &more_lbl, pal.muted);
                    }
                }
                let who_x = av.right() + 10.0;
                let who_w = (if stack_n > 0 && stack_x > av.right() + 60.0 { stack_x - 8.0 } else { r.x + pad + box_w } - who_x).max(24.0);
                let display_org = if *is_me { "You" } else { org_name.as_str() };
                let sub = if *is_me { "organise this" } else { "invited you" };
                p.text(Face::Semibold, m.text_small, who_x, y + org_row_h * 0.28, display_org, pal.text, who_w);
                p.text(Face::Ui, m.text_small, who_x, y + org_row_h * 0.76, sub, pal.muted, who_w);
                y += org_row_h;
            }
            if !guests_line.is_empty() {
                y += 4.0;
                p.paragraph_wrapped(Face::Ui, m.text_small, r.x + gline_x_off, y, gline_w, &guests_line, pal.muted, Wrap::Anywhere);
                y += gline_h - 4.0;
            }
            if !guests_note.is_empty() {
                y += 4.0;
                p.paragraph_wrapped(Face::Ui, m.text_small, r.x + gline_x_off, y, gline_w, &guests_note, pal.muted, Wrap::Anywhere);
                y += gnote_h - 4.0;
            }
        }

        // 6. Calendar
        y += 10.0;
        let cal_mid = y + 10.0 * scale;
        p.icon(icons::CALENDAR, 14.0, r.x + pad + 7.0, cal_mid, pal.muted);
        p.text(Face::Ui, m.text_small, x, cal_mid, &calendar, pal.text, text_w);
        y += (20.0 * scale).round();

        // 7. Notes
        if notes_h > 0.0 {
            y += 10.0;
            let notes_box_h = notes_h - 10.0;
            p.icon(icons::NOTE, 14.0, r.x + pad + 7.0, y + 9.0 * scale, pal.muted);
            let nclip = p.clip(Rect::new(x, y, text_w, notes_box_h));
            p.paragraph_wrapped(Face::Ui, m.text, x, y, text_w, &notes, pal.text, Wrap::Anywhere);
            p.restore(nclip);
        }
        p.restore(body_clip);

        // Scrollbar for the body when content exceeds available height
        if let Some(preview) = self.preview.as_mut() {
            let extent = preview.extent();
            preview.scroll_bar.draw(p, pal, extent, false);
        }

        // 8. Quiet footer row: Edit, Duplicate, Delete (events you cannot change offer Duplicate only)
        p.fill(Rect::new(r.x + 8.0, foot_top, r.w - 16.0, 1.0), pal.popup_line);
        let fy = foot_top + 7.0;
        let items: Vec<(PreviewAction, &str, &str, bool)> = if editable {
            vec![
                (PreviewAction::Edit, icons::EDIT, "Edit", false),
                (PreviewAction::Duplicate, icons::DUPLICATE_LINE, "Duplicate", false),
                (PreviewAction::Delete, icons::DELETE, "Delete", true),
            ]
        } else {
            vec![(PreviewAction::Duplicate, icons::DUPLICATE_LINE, "Duplicate", false)]
        };
        let avail_foot = (r.w - 16.0).max(40.0);
        let gap = 4.0;
        let desired: Vec<f32> = items.iter().map(|(_, _, lbl, _)| (p.measure(Face::Ui, m.text_small, lbl) + 34.0).round()).collect();
        let sum: f32 = desired.iter().sum::<f32>() + gap * (items.len().saturating_sub(1)) as f32;
        let shrink = if sum > avail_foot && sum > 0.0 { avail_foot / sum } else { 1.0 };
        let mut fx = r.x + 8.0;
        for ((action, icon, label, danger), dw) in items.into_iter().zip(desired) {
            let bw = (dw * shrink).floor().max(28.0);
            let br = Rect::new(fx, fy, bw, tk::BTN_H_SMALL);
            let hit = Hit::Preview(Some(action));
            self.draw_card_foot_btn(p, pal, br, icon, label, hit, danger, focus == Some(action), m);
            fx += bw + gap;
        }

        p.restore(clip);
        if let Some(preview) = self.preview.as_mut() { preview.location.draw_menu(p, pal, self.win); }
    }

    /// The hover preview of an event (Event hover preview): a card beside it with its title,
    /// time, next-action box (Join / Room), reply chip, organiser/guests and calendar.
    fn draw_peek(&mut self, p: &mut Painter, cols: &super::metrics::Colours, m: &Metrics) {
        use mdshared_ui::gfx::Wrap;
        let pal = &cols.pal;
        let Some(id) = self.peek.clone() else { self.peek_rect = None; return };
        let at = self.peek_anchor;
        let (Some(o), Some(at)) = (self.occ(&id).cloned(), at) else { self.unpeek(); return };
        let details = self.details.as_ref().filter(|d| d.id == o.id);
        let meta = self.card_meta_for(&o);
        let cal = details.map(|d| d.calendar.clone()).filter(|n| !n.is_empty())
            .or_else(|| self.cals.iter().find(|c| c.id == o.calendar).map(|c| c.name.clone())).unwrap_or_default();
        let duration = details.and_then(|d| d.duration).unwrap_or(o.end - o.start);
        let when = format!("{} \u{00b7} {}", self.fmt.when(&o), crate::cal_fmt::event_duration(duration, o.all_day));
        let location = self.room_for(&o.id);
        let has_room = !location.trim().is_empty();
        let has_meeting = if let Some(d) = details {
            d.meeting_link.is_some()
        } else {
            meta.is_some_and(|m| m.meeting_link.is_some())
        };
        let rsvp = if let Some(d) = details {
            d.rsvp.clone()
        } else {
            self.rsvp_for_occ(&o).map(String::from)
        };
        let organiser = if let Some(d) = details {
            d.organiser.clone()
        } else {
            meta.and_then(|m| m.organiser.clone())
        };
        let guests_line = if let Some(d) = details {
            d.guests_line.clone()
        } else {
            meta.map(|m| m.guests_line.clone()).unwrap_or_default()
        };

        let area = self.content;
        let w = (area.w - 16.0).clamp(160.0, 280.0);
        let scale = m.text_scale.max(1.0);
        let btn_h = tk::BTN_H_SMALL;
        let join_h = tk::BTN_H;
        let pad_x = 14.0;
        let pad_top = 12.0;
        let title_h = (20.0 * scale).round();
        let indent_w = (w - pad_x - 18.0 - pad_x).max(40.0);
        let when_h = p.paragraph_height_wrapped(Face::Ui, m.text_small, indent_w, &when, Wrap::Anywhere).max(16.0 * scale);

        let box_w = (w - 2.0 * pad_x).max(60.0);
        let box_inner_w = (box_w - 12.0).max(40.0);
        let link_row_h = if has_meeting { join_h } else { 0.0 };
        let room_text_w = (box_inner_w - 22.0 - 2.0 * btn_h - 6.0).max(32.0);
        let room_row_h = if has_room {
            (p.paragraph_height_wrapped(Face::Ui, m.text_small, room_text_w, &location, Wrap::Anywhere) + 8.0)
                .clamp(btn_h.max(30.0), (56.0 * scale).round())
        } else { 0.0 };
        let place_gap = if has_meeting && has_room { 6.0 } else { 0.0 };
        let place_h = if has_meeting || has_room { 10.0 + 12.0 + link_row_h + place_gap + room_row_h } else { 0.0 };

        let rsvp_h = if rsvp.is_some() { 10.0 + (22.0 * scale).round() } else { 0.0 };
        let org_line = organiser.as_ref().map(|(n, me)| if *me { "You organise this".to_string() } else { format!("{n} invited you") });
        let people_h = if org_line.is_some() || !guests_line.is_empty() {
            let mut ph = 10.0;
            if let Some(ol) = &org_line { ph += p.paragraph_height_wrapped(Face::Ui, m.text_small, indent_w, ol, Wrap::Anywhere); }
            if !guests_line.is_empty() {
                if org_line.is_some() { ph += 2.0; }
                ph += p.paragraph_height_wrapped(Face::Ui, m.text_small, indent_w, &guests_line, Wrap::Anywhere);
            }
            ph
        } else { 0.0 };
        let cal_h = if cal.is_empty() { 0.0 } else { 10.0 + (18.0 * scale).round() };
        let max_h = (area.h - HEAD_H - 16.0).max(80.0);
        let h = (pad_top + title_h + 6.0 + when_h + place_h + rsvp_h + people_h + cal_h + 12.0).min(max_h);

        let (x, y) = if at.w > 400.0 {
            let sub = if o.location.is_empty() { cal.as_str() } else { o.location.as_ref() };
            let text_end = at.x + AGENDA_TEXT_X + p.measure(Face::Semibold, m.text, &o.title).max(p.measure(Face::Ui, m.text_small, sub)) + 24.0;
            let x = text_end.max(at.right() - w - 8.0);
            if x + w <= area.right() - 8.0 {
                (x, at.y.clamp(area.y + HEAD_H, (area.bottom() - h - 8.0).max(area.y + HEAD_H)))
            } else {
                let x = (at.x + AGENDA_TEXT_X).min(area.right() - w - 8.0);
                (x, if at.y - 4.0 - h >= area.y + HEAD_H { at.y - 4.0 - h } else { at.bottom() + 4.0 })
            }
        } else {
            let x = if at.right() + 8.0 + w <= area.right() - 8.0 { at.right() + 8.0 } else { (at.x - 8.0 - w).max(area.x + 8.0) };
            (x, at.y.clamp(area.y + HEAD_H, (area.bottom() - h - 8.0).max(area.y + HEAD_H)))
        };
        let r = Rect::new(x.round(), y.round(), w, h);
        self.peek_rect = Some(r);
        crate::ui::elevation::mid(p, r, tk::RADIUS_POPUP, pal.dark);
        p.frame(r, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        let clip = p.clip(r);
        self.hits.push((Hit::Peek(None), r));

        // Header: dot + title
        let c = self.color_of_occ(&o);
        let head_cy = r.y + pad_top + title_h / 2.0;
        p.rbox(Rect::new(r.x + pad_x, (head_cy - 5.0).round(), 10.0, 10.0), tk::RADIUS_SM, c);
        let tx = r.x + pad_x + 18.0;
        let tw = (r.right() - tx - pad_x).max(20.0);
        p.text(Face::Semibold, m.text, tx, head_cy, &o.title, pal.text, tw);

        // When
        let mut cy = r.y + pad_top + title_h + 6.0;
        p.paragraph_wrapped(Face::Ui, m.text_small, tx, cy, tw, &when, pal.muted, Wrap::Anywhere);
        cy += when_h;

        // Next-action box
        if has_meeting || has_room {
            cy += 10.0;
            let box_rect = Rect::new(r.x + pad_x, cy, box_w, 12.0 + link_row_h + place_gap + room_row_h);
            p.frame(box_rect, tk::RADIUS, pal.bar, pal.line);
            let mut by = box_rect.y + 6.0;
            let bx = box_rect.x + 6.0;
            if has_meeting {
                let copy_r = Rect::new(box_rect.right() - 6.0 - btn_h, by + (join_h - btn_h) / 2.0, btn_h, btn_h);
                let join_r = Rect::new(bx, by, (copy_r.x - 6.0 - bx).max(40.0), join_h);
                let join_hit = Hit::Peek(Some(PeekAction::Join));
                kit::button(p, pal, control_key(&join_hit), join_r, Some(icons::VIDEO), "Join meeting", kit::Role::Primary, self.ix(&join_hit));
                self.hits.push((join_hit, join_r));
                let copy_hit = Hit::Peek(Some(PeekAction::CopyLink));
                self.icon_btn(p, pal, copy_r, icons::COPY, copy_hit, false);
                by += link_row_h + place_gap;
            }
            if has_room {
                let copy_r = Rect::new(box_rect.right() - 6.0 - btn_h, by + (room_row_h - btn_h) / 2.0, btn_h, btn_h);
                let map_r = Rect::new(copy_r.x - 2.0 - btn_h, copy_r.y, btn_h, btn_h);
                p.icon(icons::PIN_MAP, 14.0, bx + 11.0, by + room_row_h / 2.0, pal.muted);
                let loc_x = bx + 22.0;
                let loc_w = (map_r.x - 4.0 - loc_x).max(20.0);
                let lh = p.paragraph_height_wrapped(Face::Ui, m.text_small, loc_w, &location, Wrap::Anywhere);
                let ly = by + ((room_row_h - lh) / 2.0).max(2.0);
                let lclip = p.clip(Rect::new(loc_x, by, loc_w, room_row_h));
                p.paragraph_wrapped(Face::Ui, m.text_small, loc_x, ly, loc_w, &location, pal.text, Wrap::Anywhere);
                p.restore(lclip);
                self.icon_btn(p, pal, map_r, icons::EXTERNAL, Hit::Peek(Some(PeekAction::OpenMap)), false);
                self.icon_btn(p, pal, copy_r, icons::COPY, Hit::Peek(Some(PeekAction::CopyRoom)), false);
            }
            cy = box_rect.bottom();
        }

        // Your reply chip
        if let Some(st) = rsvp.as_deref() {
            cy += 10.0;
            let row_h = (22.0 * scale).round();
            let mid = cy + row_h / 2.0;
            let lbl = "Your reply";
            let lw = p.measure(Face::Ui, m.text_small, lbl);
            p.text(Face::Ui, m.text_small, tx, mid, lbl, pal.text, lw + 2.0);
            let chip_lbl = rsvp_card_label(st);
            let cw = p.measure(Face::Ui, tk::TEXT_CAPTION * scale, chip_lbl) + 14.0;
            let ch = (20.0 * scale).round();
            let chip = Rect::new(tx + lw + 8.0, (mid - ch / 2.0).round(), cw.min((r.right() - pad_x - tx - lw - 8.0).max(20.0)), ch);
            let ink = rsvp_card_ink(st, pal);
            p.frame(chip, tk::RADIUS_CHIP, mix(pal.popup, ink, 0.12), mix(pal.popup, ink, 0.3));
            p.text_center(Face::Ui, tk::TEXT_CAPTION * scale, chip, chip_lbl, ink);
            cy += row_h;
        }

        // Organiser & guests
        if org_line.is_some() || !guests_line.is_empty() {
            cy += 10.0;
            if let Some(ol) = &org_line {
                let oh = p.paragraph_height_wrapped(Face::Ui, m.text_small, tw, ol, Wrap::Anywhere);
                p.paragraph_wrapped(Face::Ui, m.text_small, tx, cy, tw, ol, pal.muted, Wrap::Anywhere);
                cy += oh;
                if !guests_line.is_empty() { cy += 2.0; }
            }
            if !guests_line.is_empty() {
                let gh = p.paragraph_height_wrapped(Face::Ui, m.text_small, tw, &guests_line, Wrap::Anywhere);
                p.paragraph_wrapped(Face::Ui, m.text_small, tx, cy, tw, &guests_line, pal.muted, Wrap::Anywhere);
                cy += gh;
            }
        }

        // Calendar
        if !cal.is_empty() {
            cy += 10.0;
            p.text(Face::Ui, m.text_small, tx, cy + 8.0 * scale, &cal, pal.muted, tw);
        }
        p.restore(clip);
    }

    fn icon_btn(&mut self, p: &mut Painter, pal: &Palette, r: Rect, icon: &str, hit: Hit, on: bool) {
        if on { p.rbox(r, tk::RADIUS, pal.on); }
        kit::button(p, pal, control_key(&hit), r, Some(icon), "", kit::Role::Subtle, self.ix(&hit));
        self.hits.push((hit, r));
    }

    fn draw_head(&mut self, p: &mut Painter, pal: &Palette, r: Rect, m: &Metrics) {
        let head = Rect::new(r.x, r.y, r.w, HEAD_H);
        let cy = head.cy();
        // the right side, from the end (padding 12, gap 8): More, then the view switcher, which
        // stays in every view (Tasks is its fifth segment)
        let more = Rect::new(head.right() - 12.0 - 32.0, cy - 16.0, 32.0, 32.0);
        self.icon_btn(p, pal, more, icons::MORE, Hit::More, self.menu.is_some());
        self.toolbar_hidden.clear();
        let labels = if self.tasks_enabled { &SEGMENTS[..] } else { &SEGMENTS[..View::Tasks as usize] };
        let sw = segments::bar_width(p, labels);
        let today_w = button::width(p, "Today", button::Kind::Secondary);
        let nav_w = if self.view == View::Tasks { 0.0 } else { today_w + 72.0 };
        let title_size = tk::TEXT_PAGE_TITLE * m.text_scale;
        let tasks_heading = (self.view == View::Tasks).then(|| {
            let title = self.tasks_title();
            let count = self.tasks_count();
            let count_w = p.measure(Face::Ui, m.text_small, &count) + 2.0;
            (title, count, count_w)
        });
        let mut end = more.x - 8.0;
        let show_views = head.w >= sw + nav_w + 170.0
            && tasks_heading.as_ref().is_none_or(|(title, _, count_w)| {
                let heading_w = p.measure(Face::Semibold, title_size, title) + count_w + 8.0;
                heading_w <= end - sw - (head.x + 16.0) - 6.0
            });
        if show_views {
            let seg = Rect::new(end - sw, cy - 14.0, sw, tk::BTN_H_SMALL);
            let hover = match self.hover { Some(Hit::Seg(i)) => Some(i), _ => None };
            let rects = kit::segments(p, pal, kit::key("calendar-views"), seg, labels, Some(self.view as usize), hover);
            for (i, rr) in rects.into_iter().enumerate() { self.hits.push((Hit::Seg(i), rr)); }
            end = seg.x;
        }
        if let Some((title, count, count_w)) = tasks_heading {
            let tx = head.x + 16.0;
            let available = (end - tx - 6.0).max(0.0);
            let count_w = count_w.min(available);
            let tw = p.text(Face::Semibold, title_size, tx, cy, &title, pal.text, (available - count_w - 8.0).max(0.0));
            p.text(Face::Ui, m.text_small, tx + tw + 8.0, cy + 1.0, &count, pal.muted, count_w);
        } else {
            // Keep date navigation and a readable heading before the view selector.
            let mut x = head.x + 16.0;
            let shown = super::layout::toolbar_prefix(end - x - 96.0, &[36.0, 36.0, today_w + 8.0], 0.0, false);
            if shown == 3 {
                let today = Rect::new(x, cy - 14.0, today_w, tk::BTN_H_SMALL);
                kit::button(p, pal, control_key(&Hit::Today), today, None, "Today", kit::Role::Secondary, self.ix(&Hit::Today));
                self.hits.push((Hit::Today, today));
                x = today.right() + 8.0;
            }
            for (i, (hit, glyph, label, action)) in [
                (Hit::Prev, icons::CHEV_LEFT, "Previous period", MenuAct::Prev),
                (Hit::Next, icons::CHEV_RIGHT, "Next period", MenuAct::Next),
            ].into_iter().enumerate() {
                if i < shown {
                    self.icon_btn(p, pal, Rect::new(x, cy - 14.0, 28.0, 28.0), glyph, hit, false);
                    x += 36.0;
                } else {
                    self.toolbar_hidden.push((label.into(), action));
                }
            }
            if shown < 3 { self.toolbar_hidden.push(("Go to today".into(), MenuAct::GoToday)); }
            let title = self.title();
            let tx = x + 8.0;
            let tw = p.text(Face::Semibold, tk::TEXT_PAGE_TITLE * m.text_scale, tx, cy, &title, pal.text, (end - 8.0 - tx).max(0.0));
            if let Some(h) = self.hidden_hint() {
                let hx = tx + tw + 12.0;
                if hx < end - 40.0 { p.text(Face::Ui, m.text_small, hx, cy + 1.0, &h, pal.muted, end - 16.0 - hx); }
            }
        }
        if !show_views {
            self.toolbar_hidden.extend(["Day view", "Week view", "Month view", "Agenda", "Tasks"]
                .into_iter().zip(VIEWS).take(labels.len()).map(|(label, view)| (label.into(), MenuAct::View(view))));
        }
    }

    fn draw_menu(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics) {
        const CHECK_ROOM: f32 = 22.0;
        let Some(menu) = self.menu.as_mut() else { return };
        // under the More button as drawn this frame (a menu opened before a draw, or a resize since)
        if let Some(r) = self.hits.iter().find(|(h, _)| *h == Hit::More).map(|(_, r)| *r) { menu.anchor = r; }
        let check_room = |act: &MenuAct| if matches!(act, MenuAct::View(_)) { CHECK_ROOM } else { 0.0 };
        let w = menu.items.iter().map(|(label, act)| p.measure(Face::Ui, tk::TEXT_MENU, label) + check_room(act)).fold(120.0f32, f32::max) + 32.0;
        let h = menu.items.len() as f32 * 32.0 + 8.0;
        let x = (menu.anchor.right() - w).max(8.0);
        let r = Rect::new(x, menu.anchor.bottom() + 4.0, w, h);
        menu.rect = r;
        crate::ui::elevation::mid(p, r, 8.0, pal.dark);
        p.frame(r, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        for (i, (label, act)) in menu.items.iter().enumerate() {
            let row = Rect::new(r.x + 4.0, r.y + 4.0 + i as f32 * 32.0, r.w - 8.0, 32.0);
            if menu.at == i {
                let fill = if self.pressed == Some(Hit::Menu(i)) { pal.press } else { pal.hover };
                p.rbox(row, tk::RADIUS, fill);
            }
            p.text(Face::Ui, tk::TEXT_MENU, row.x + 12.0, row.cy(), label, pal.text, row.w - 24.0 - check_room(act));
            if *act == MenuAct::View(self.view) {
                p.icon(icons::CHECK, 14.0, row.right() - 18.0, row.cy(), pal.accent);
            }
            self.hits.push((Hit::Menu(i), row));
        }
        let _ = m;
    }

    /// The question over the page: which occurrences, or are you sure.
    fn draw_ask(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics) {
        let Some(ask) = self.ask.clone() else { return };
        let (title, text, opts): (&str, &str, Vec<(&str, i32)>) = match &ask {
            Ask::Scope(ScopeFor::Delete(_)) => ("Delete a repeating event", "Which events do you want to delete?", vec![("This event", 0), ("This and following events", 1), ("All events", 2)]),
            Ask::Scope(ScopeFor::Move(..)) => ("Move a repeating event", "Which events do you want to move?", vec![("This event", 0), ("This and following events", 1), ("All events", 2)]),
            Ask::Scope(ScopeFor::Resize(..)) => ("Change a repeating event", "Which events do you want to change?", vec![("This event", 0), ("This and following events", 1), ("All events", 2)]),
            Ask::Scope(ScopeFor::Color(..)) => ("Recolour a repeating event", "Which events do you want to recolour?", vec![("This event", 0), ("All events", 2)]),
            Ask::Scope(ScopeFor::Rsvp(id, ..)) => {
                let mut opts = vec![("This event", 0)];
                if self.rsvp_master_ok.get(crate::calendar::base_id(id)) != Some(&false) {
                    opts.push(("All events", 2));
                }
                ("Reply to a repeating event", "Which events do you want to reply to?", opts)
            }
            Ask::SaveScope => ("Change a repeating event", "Which events do you want to change?", vec![("This event", 0), ("This and following events", 1), ("All events", 2)]),
            Ask::Delete(id) if self.tasks.iter().any(|t| &t.id == id) => ("Delete this task?", "It is removed from its list.", vec![]),
            Ask::Delete(_) => ("Delete this event?", "If you organise it, guests are told.\nThe event is removed from the calendar.", vec![]),
            Ask::Unsubscribe(_) => ("Unsubscribe from this calendar?", "The calendar and its events leave mdmail.\nThe web calendar itself is not changed.", vec![]),
            Ask::FinishSplit { summary, .. } => ("Finish this split?", summary, vec![]),
        };
        let w = self.win;
        if opts.is_empty() {
            let title = if let Ask::Delete(id) = &ask {
                self.occ(id).map(|o| o.title.as_ref()).or_else(|| self.tasks.iter().find(|t| &t.id == id).map(|t| t.title.as_str()))
                    .filter(|name| !name.trim().is_empty()).map(|name| format!("Delete “{name}”?")).unwrap_or_else(|| title.into())
            } else { title.into() };
            let title = if let Ask::Unsubscribe(id) = &ask { self.cals.iter().find(|c| &c.id == id).map(|c| format!("Unsubscribe from \u{201c}{}\u{201d}?", c.name)).unwrap_or(title) } else { title };
            let action = match ask { Ask::Unsubscribe(_) => "Unsubscribe", Ask::FinishSplit { .. } => "Finish split", _ => "Delete" };
            let hover = match self.hover { Some(Hit::ConfirmYes) => Some(true), Some(Hit::ConfirmNo) => Some(false), _ => None };
            // deleting and unsubscribing are red; finishing a split is careful (Cancel the default)
            let tone = match ask { Ask::FinishSplit { .. } => super::confirm::Tone::Careful, _ => super::confirm::Tone::Destructive };
            let (cancel, del) = super::confirm::draw(p, pal, w, m.text, &title, text, action, tone, hover, match self.pressed { Some(Hit::ConfirmYes) => Some(true), Some(Hit::ConfirmNo) => Some(false), _ => None }, self.confirm_focus);
            self.hits.push((Hit::ConfirmYes, del));
            self.hits.push((Hit::ConfirmNo, cancel));
            return;
        }
        // which occurrences: a line, one row per answer, and Cancel (the only button, so the default)
        let dlg = scope_dialog(title, opts.len());
        let look = super::dialog::Look { disabled: 0, hover: (self.hover == Some(Hit::ScopeCancel)).then_some(0), pressed: None, focus: Some(dlg.default_focus()) };
        let (frame, _) = dlg.frame(p, pal, w, m.text, look, 1.0, super::kit::key("cal-scope"));
        let c = frame.content;
        p.text(Face::Ui, m.text, c.x, c.y + 10.0, text, pal.muted, c.w);
        let mut y = c.y + 28.0;
        for (label, n) in &opts {
            let r = Rect::new(c.x, y, c.w, 32.0);
            let disabled = self.scope_refusal(*n).is_some();
            let hot = !disabled && self.hover == Some(Hit::ScopeOpt(*n));
            p.frame(r, tk::RADIUS, if hot { pal.hover } else { mix(pal.popup, pal.text, 0.04) }, pal.popup_line);
            p.text(Face::Ui, m.text, r.x + 14.0, r.cy(), label, if disabled { pal.faint } else { pal.text }, r.w - 28.0);
            if !disabled { p.text_right(Face::Ui, m.text_small, r.right() - 12.0, r.cy(), &format!("{}", n + 1), pal.faint); }
            self.hits.push((Hit::ScopeOpt(*n), r));
            y += 36.0;
        }
        dlg.finish(p, pal, &frame);
        self.hits.push((Hit::ScopeCancel, frame.buttons[0]));
    }

    // ---------------- sidebar ----------------

    fn draw_side(&mut self, p: &mut Painter, pal: &Palette, side: Rect, m: &Metrics) {
        // folded away (the window narrow, or by hand): no sidebar, and nothing of it drawn at the corner
        if side.w <= 0.0 {  return; }
        let s = layout::side_parts(side, m, false, false);
        let label = if self.view == View::Tasks { "New task" } else { "New event" };
        let bw = button::width_with_icon(p, label, button::Kind::Primary) + 10.0;
        let nb = Rect::new(s.compose.x, s.compose.y, bw.max(s.compose.w.min(bw)), s.compose.h);
        kit::button(p, pal, control_key(&Hit::New), nb, Some(icons::PLUS), label, kit::Role::Primary, self.ix(&Hit::New));
        self.hits.push((Hit::New, nb));
        let area = s.tree;
        let clip = p.clip(Rect::new(side.x, nb.bottom(), side.w, side.bottom() - nb.bottom()));
        // the month head: its name bold, two small arrows
        let hy = nb.bottom() + 10.0;
        let head = Rect::new(area.x, hy, area.w, 28.0);
        p.text(Face::Semibold, m.text, head.x + 12.0, head.cy(), &self.fmt.month_year(self.mini), pal.text, head.w - 80.0);
        let nx = Rect::new(head.right() - 28.0, head.y, 28.0, 28.0);
        let pv = Rect::new(nx.x - 28.0, head.y, 28.0, 28.0);
        self.icon_btn(p, pal, pv, icons::CHEV_LEFT, Hit::MiniPrev, false);
        self.icon_btn(p, pal, nx, icons::CHEV_RIGHT, Hit::MiniNext, false);
        // the mini month: weekday letters, six weeks; Show week numbers adds a narrow column of
        // them before the days (Bulwark mini-calendar.tsx:232)
        let full = Rect::new(area.x + 8.0, head.bottom() + 4.0, (area.w - 16.0).max(0.0), 0.0);
        let wn_w = if self.week_numbers { 22.0 } else { 0.0 };
        let grid = Rect::new(full.x + wn_w, full.y, (full.w - wn_w).max(0.0), 0.0);
        let cw = grid.w / 7.0;
        if self.week_numbers {
            let first = week_start(self.mini, self.first_dow);
            for row in 0..6 {
                // the ISO week the row's Thursday-side days belong to
                let wk = (first + Duration::days(row * 7 + 3)).iso_week().week();
                p.text_center(Face::Ui, tk::TEXT_TINY, Rect::new(full.x, grid.y + 24.0 + row as f32 * 30.0, wn_w, 28.0), &wk.to_string(), pal.faint);
            }
        }
        let letters = ["S", "M", "T", "W", "T", "F", "S"];
        for c in 0..7 {
            let l = letters[((self.first_dow as usize) + c) % 7];
            p.text_center(Face::Ui, m.text_label, Rect::new(grid.x + c as f32 * cw, grid.y, cw, 22.0), l, pal.faint);
        }
        let first = week_start(self.mini, self.first_dow);
        let (rf, rt) = self.range();
        let week_shows = self.grid_days();
        for i in 0..42 {
            let d = first + Duration::days(i);
            let (col, row) = ((i % 7) as f32, (i / 7) as f32);
            let cell = Rect::new(grid.x + col * cw + 2.0, grid.y + 24.0 + row * 30.0, (cw - 4.0).max(0.0), 28.0);
            let out = d.month() != self.mini.month();
            let today = d == self.today;
            // the days on screen (the Week view's hidden days are not)
            let in_range = self.view != View::Month && self.view != View::Tasks && d >= rf && d < rt && (self.view != View::Week || week_shows.contains(&d)) || (self.view == View::Month && d == self.anchor);
            if today { p.rbox(cell, tk::RADIUS_PILL, pal.accent); } else if in_range { p.rbox(cell, tk::RADIUS_PILL, pal.on); } else { kit::fill(p, control_key(&Hit::MiniDay(d)), cell, tk::RADIUS_PILL, pal.hover, pal.press, self.ix(&Hit::MiniDay(d))); }
            let ink = if today { pal.on_accent } else if out { pal.faint } else { pal.text };
            p.text_center(if today { Face::Semibold } else { Face::Ui }, m.text_small, cell, &d.day().to_string(), ink);
            self.hits.push((Hit::MiniDay(d), cell));
        }
        let mut y = grid.y + 24.0 + 6.0 * 30.0 + 6.0;
        // the calendar lists
        let groups: [(Group, &str); 2] = [(Group::Mine, "My calendars"), (Group::Subscribed, "Subscribed")];
        let tasks_view = self.view == View::Tasks;
        if tasks_view && !self.task_lists.is_empty() {
            // the lists the tasks live in, with what is open in each
            let hr = Rect::new(area.x, y, area.w, 32.0);
            let open = self.sections_open[3];
            kit::fill(p, control_key(&Hit::Sec(3)), hr, tk::RADIUS_CARD, pal.hover, pal.press, self.ix(&Hit::Sec(3)));
            p.icon(if open { icons::DOWN } else { icons::CHEV_RIGHT }, 12.0, hr.x + 16.0, hr.cy(), pal.muted);
            p.text(Face::Ui, m.text, hr.x + 32.0, hr.cy(), "Task lists", pal.text, hr.w - 48.0);
            self.hits.push((Hit::Sec(3), hr));
            y = hr.bottom();
            if open {
                for i in 0..self.task_lists.len() {
                    let row = Rect::new(area.x, y, area.w, m.row_h);
                    y += m.row_pitch;
                    if row.bottom() > side.bottom() { break; }
                    let (id, name, _color, n) = self.task_lists[i].clone();
                    let pending = self.task_ticks.iter().filter(|key| {
                        let task = crate::calendar::base_id(key);
                        self.task_links.iter().any(|link| link.id == task && link.list == id)
                    }).count() as i32;
                    let n = (n - pending).max(0);
                    let on = self.task_list.as_deref() == Some(id.as_str());
                    kit::row_fill(p, pal, control_key(&Hit::TaskList(i)), row, on, self.ix(&Hit::TaskList(i)));
                    p.icon(icons::CHECK_CIRCLE, 16.0, row.x + 20.0, row.cy(), if on { pal.accent } else { pal.muted });
                    let cw = if n > 0 { p.measure(Face::Ui, m.text_small, &n.to_string()) + 8.0 } else { 0.0 };
                    p.text(Face::Ui, m.text, row.x + 36.0, row.cy() - 1.0, &name, pal.text, row.w - 36.0 - cw - 16.0);
                    if n > 0 { p.text_right(Face::Ui, m.text_small, row.right() - 12.0, row.cy(), &n.to_string(), pal.muted); }
                    self.hits.push((Hit::TaskList(i), row));
                }
                y += 6.0;
            }
        }
        for (gi, (g, title)) in groups.iter().enumerate() {
            let members: Vec<usize> = (0..self.cals.len()).filter(|&i| {
                self.cals[i].group == *g && (self.tasks_enabled || !self.cals[i].tasks)
            }).collect();
            if members.is_empty() { continue; }
            let hr = Rect::new(area.x, y, area.w, 32.0);
            let open = self.sections_open[gi];
            kit::fill(p, control_key(&Hit::Sec(gi as u8)), hr, tk::RADIUS_CARD, pal.hover, pal.press, self.ix(&Hit::Sec(gi as u8)));
            p.icon(if open { icons::DOWN } else { icons::CHEV_RIGHT }, 12.0, hr.x + 16.0, hr.cy(), pal.muted);
            p.text(Face::Ui, m.text, hr.x + 32.0, hr.cy(), title, pal.text, hr.w - 48.0);
            self.hits.push((Hit::Sec(gi as u8), hr));
            y = hr.bottom();
            if !open { continue; }
            for i in members {
                let row = Rect::new(area.x, y, area.w, m.row_h);
                y += m.row_pitch;
                if row.bottom() > side.bottom() { break; }
                let c = self.cals[i].clone();
                kit::row_fill(p, pal, control_key(&Hit::Cal(i)), row, false, self.ix(&Hit::Cal(i)));
                let tick = Rect::new(row.x + 12.0, row.cy() - 8.0, 16.0, 16.0);
                if c.shown { p.rbox(tick, tk::RADIUS_SM, c.color); p.icon(icons::CHECK, 12.0, tick.cx(), tick.cy(), on_color(c.color)); } else { p.frame(tick, tk::RADIUS_SM, pal.field, c.color); }
                p.text(Face::Ui, m.text, tick.right() + 8.0, row.cy() - 1.0, &c.name, pal.text, row.right() - tick.right() - 16.0);
                self.hits.push((Hit::Cal(i), row));
            }
            y += 6.0;
        }
        p.restore(clip);
    }

    // ---------------- the time grid (Day and Week) ----------------

    fn draw_grid(&mut self, p: &mut Painter, cols: &super::metrics::Colours, body: Rect, m: &Metrics, keyed: bool) {
        let pal = &cols.pal;
        let days = self.grid_days();
        let n = days.len().max(1);
        let det_w = if self.view == View::Day && self.details.is_some() && body.w > 820.0 { DETAILS_W } else { 0.0 };
        let main = Rect::new(body.x, body.y, body.w - det_w, body.h);
        let columns_w = (main.w - GUTTER - kit::scroll::GUTTER).max(0.0);
        let colw = (columns_w / n as f32).floor();
        let x0 = main.x + GUTTER;
        let vis: Vec<Occ> = self.visible().into_iter().cloned().collect();
        // day heads
        let head = Rect::new(main.x, main.y, main.w, DAYS_H);
        p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        for (i, d) in days.iter().enumerate() {
            let cell = Rect::new(x0 + i as f32 * colw, head.y, colw, DAYS_H);
            p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
            let today = *d == self.today;
            let wd = upper(&d.format("%a").to_string());
            p.text(Face::Semibold, m.text_label, cell.x + 8.0, cell.y + 14.0, &wd, if today { pal.accent } else { pal.muted }, cell.w - 12.0);
            let dd = Rect::new(cell.x + 4.0, cell.y + 22.0, 34.0, 34.0);
            if today { p.rbox(dd, dd.h / 2.0, pal.accent); }
            p.text_center(if today { Face::Semibold } else { Face::Ui }, tk::TEXT_DATE_NUM, dd, &d.day().to_string(), if today { pal.on_accent } else { pal.text });
            self.hits.push((Hit::DayHead(*d), Rect::new(cell.x, cell.y, cell.w, cell.h)));
        }
        // limited hours: the gutter's switch between them and the whole day (Bulwark AllHoursToggle)
        if self.limited() {
            let b = Rect::new(main.x + ((GUTTER - 28.0) / 2.0).floor(), head.bottom() - 34.0, 28.0, 28.0);
            self.icon_btn(p, pal, b, if self.all_hours { icons::FOLD_V } else { icons::UNFOLD_V }, Hit::AllHours, self.all_hours);
        }
        // the all-day row: chips stacked per day, at most three rows high; a day with more shows
        // two and "+N more", and the gutter's switch opens the whole strip (G-003, `allday`)
        let in_strip = |o: &&Occ, d: NaiveDate| (o.all_day || o.end - o.start >= Duration::days(1)) && o.start.date() <= d && crate::calendar::covers_last(o) >= d;
        let counts: Vec<usize> = days.iter().map(|d| vis.iter().filter(|o| in_strip(o, *d)).count()).collect();
        let lay = crate::allday::layout(&counts, self.allday_open);
        let ad_h = (lay.rows as f32 * (CHIP_H + 2.0) + 6.0).max(ALLDAY_MIN);
        let ad = Rect::new(main.x, head.bottom(), main.w, ad_h);
        p.fill(Rect::new(ad.x, ad.bottom() - 1.0, ad.w, 1.0), pal.line);
        if lay.expandable {
            // the label at the top, the switch under it (Bulwark: "+N" and a chevron, or one up)
            p.text_right(Face::Ui, tk::TEXT_TINY, ad.x + GUTTER - 8.0, ad.y + 12.0, "all day", pal.muted);
            let label = if self.allday_open { String::new() } else { format!("+{}", lay.extra_rows) };
            let w = if label.is_empty() { 22.0 } else { p.measure(Face::Semibold, tk::TEXT_TINY, &label) + 24.0 };
            let r = Rect::new(ad.x + GUTTER - 6.0 - w, ad.bottom() - 26.0, w, 20.0);
            let hot = self.hover == Some(Hit::AllDayToggle);
            kit::fill(p, control_key(&Hit::AllDayToggle), r, tk::RADIUS_SM, pal.hover, pal.press, self.ix(&Hit::AllDayToggle));
            let ink = if hot { pal.text } else { pal.muted };
            if !label.is_empty() { p.text(Face::Semibold, tk::TEXT_TINY, r.x + 5.0, r.cy(), &label, ink, r.w); }
            p.icon(if self.allday_open { icons::UP } else { icons::DOWN }, 11.0, r.right() - 10.0, r.cy(), ink);
            self.hits.push((Hit::AllDayToggle, r));
        } else {
            p.text_right(Face::Ui, tk::TEXT_TINY, ad.x + GUTTER - 8.0, ad.bottom() - 10.0, "all day", pal.muted);
        }
        for (i, d) in days.iter().enumerate() {
            let cell = Rect::new(x0 + i as f32 * colw, ad.y, colw, ad.h);
            p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
            self.cols.push((*d, cell));
            let mut y = cell.y + 3.0;
            let shown = lay.shown.get(i).copied().unwrap_or(usize::MAX);
            for o in vis.iter().filter(|o| in_strip(o, *d)).take(shown) {
                let r = Rect::new(cell.x + 4.0, y, cell.w - 8.0, CHIP_H);
                self.draw_chip(p, pal, r, o, m, *d, false);
                y += CHIP_H + 2.0;
            }
            let more = lay.more.get(i).copied().unwrap_or(0);
            if more > 0 {
                let r = Rect::new(cell.x + 4.0, y, cell.w - 8.0, CHIP_H);
                kit::fill(p, control_key(&Hit::AllDayMore(*d)), r, tk::RADIUS_SM, pal.hover, pal.press, self.ix(&Hit::AllDayMore(*d)));
                p.text(Face::Ui, tk::TEXT_CAPTION, r.x + 6.0, r.cy(), &crate::allday::more_label(more), pal.muted, r.w - 8.0);
                self.hits.push((Hit::AllDayMore(*d), r));
            }
        }
        // the hours: the set range (or the whole day), rows grown to fill a taller pane
        let outer = Rect::new(main.x, ad.bottom(), main.w, (main.bottom() - ad.bottom()).max(0.0));
        // limited hours: the days' markers of events above or below them sit in strips of their
        // own, never over an event (a press on an event is the event's)
        let cut = self.limited() && !self.all_hours;
        let strip = |before: bool| if cut && days.iter().any(|d| self.hidden_of(*d, before).0 > 0) { MARK_H } else { 0.0 };
        let (pad_t, pad_b) = (strip(true), strip(false));
        let grid = Rect::new(outer.x, outer.y + pad_t, outer.w, (outer.h - pad_t - pad_b).max(0.0));
        self.grid_body = grid;
        self.scroll_area = grid;
        self.grid_top = outer.y;
        let (h0, h1) = self.grid_hours();
        let hh = fill_hour(HOUR, grid.h, h1 - h0);
        self.hour_h = hh;
        let (m0, m1) = (h0 as i64 * 60, h1 as i64 * 60);
        self.scroll_height = (h1 - h0) as f32 * hh;
        let max = (self.scroll_height - grid.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
        let scroll = self.scroll;
        let y_at = |mins: i64| grid.y + (mins - m0) as f32 / 60.0 * hh - scroll;
        let clip = p.clip(outer);
        if pad_t > 0.0 { p.fill(Rect::new(x0, grid.y, columns_w, 1.0), pal.line); }
        for h in h0..h1 {
            let y = y_at(h as i64 * 60);
            if y < grid.y - 0.5 || y > grid.bottom() { continue; }
            p.fill(Rect::new(x0, y, columns_w, 1.0), pal.line);
            if h > h0 && y > grid.y + 4.0 { p.text_right(Face::Ui, m.text_label, x0 - 8.0, y, &fmt_hour(h, self.h12), pal.faint); }
            // limited hours: their first hour is named under its line, so the grid says where it starts
            else if h == h0 && h0 > 0 && (y - grid.y).abs() < 1.0 { p.text_right(Face::Ui, m.text_label, x0 - 8.0, y + 9.0, &fmt_hour(h, self.h12), pal.faint); }
        }
        let end_y = y_at(m1);
        if h1 < 24 && end_y <= grid.bottom() + 0.5 { p.fill(Rect::new(x0, end_y.min(grid.bottom()), columns_w, 1.0), pal.line); }
        let working = self.working.clone();
        // none chosen or all seven: nothing to tell apart (as resolveWorkingDays)
        let shade = shades_days_off(&working);
        for (i, d) in days.iter().enumerate() {
            let col = Rect::new(x0 + i as f32 * colw, outer.y, colw, outer.h);
            p.fill(Rect::new(col.x, col.y, 1.0, col.h), pal.line);
            // the days outside Working days are shaded (the week; one day has nothing to tell apart)
            let dow = d.weekday().num_days_from_sunday();
            if shade && !working.contains(&dow) && n > 1 { p.fill_a(col, pal.text, 0.025); }
            self.cols.push((*d, Rect::new(col.x, grid.y, col.w, grid.h)));
            // empty slots take a double click (a new event on that hour)
            let slot_hits = (h0..h1).map(|h| (Hit::Slot(d.and_hms_opt(h as u32, 0, 0).unwrap()), Rect::new(col.x, y_at(h as i64 * 60), col.w, hh))).collect::<Vec<_>>();
            for (h, r) in slot_hits { if r.bottom() > grid.y && r.y < grid.bottom() { self.hits.push((h, r)); } }
            // timed events: side by side only inside a group of events that overlap; with limited
            // hours what lies wholly outside them is counted by a marker, the rest clipped
            let day: Vec<&Occ> = vis.iter().filter(|o| timed_on(o, *d))
                .filter(|o| { let (s, e) = span_mins(o); !cut || (e > m0 && s < m1) }).collect();
            let lanes = crate::calendar::overlap_layout(&day);
            let inner = p.clip(grid);
            for (k, o) in day.iter().enumerate() {
                // an edge being dragged: the event drawn as it will be
                let live: Option<Occ> = self.resize.as_ref().filter(|r| r.moved && r.id == o.id).map(|r| { let mut x = (*o).clone(); x.start = r.to.0; x.end = r.to.1; x });
                let o: &Occ = live.as_ref().unwrap_or(*o);
                let (s, _) = span_mins(o);
                let e = s + ((o.end - o.start).num_minutes()).max(15);
                let (cs, ce) = if cut { (s.max(m0), e.min(m1)) } else { (s, e) };
                let top = y_at(cs);
                let h = (((ce - cs).max(15)) as f32 / 60.0 * hh - 2.0).max(18.0);
                let (lx, lw) = lane_rect(col.x, col.w, lanes[k]);
                let r = Rect::new(lx, top, lw, h);
                if r.bottom() < grid.y || r.y > grid.bottom() { continue; }
                self.draw_block(p, pal, r, o, m);
                // its edges take a drag (an edge the shown hours cut off has none: it is not
                // where the event ends)
                if self.resizable(o) {
                    let (s0, e0) = span_mins(o);
                    if !(cut && s0 < m0) && r.h >= 24.0 { self.hits.push((Hit::Resize(o.id.clone(), true), Rect::new(r.x, r.y - 1.0, r.w, 6.0))); }
                    // an event that ends after midnight is drawn cut at the day's end: no bottom edge there
                    if !(cut && e0 > m1) && e0 <= 24 * 60 {
                        self.hits.push((Hit::Resize(o.id.clone(), false), Rect::new(r.x, r.bottom() - 5.0, r.w, 7.0)));
                        // the grip under the pointer, and while dragged (Bulwark's handle on hover)
                        let hot = live.is_some() || matches!(&self.hover, Some(Hit::Event(i)) | Some(Hit::Resize(i, _)) if *i == o.id);
                        if hot && r.h >= 24.0 {
                            let ink = if self.tinted { pal.muted } else { self.event_ink(pal, self.color_of_occ(o)).1 };
                            p.rbox(Rect::new((r.cx() - 8.0).round(), r.bottom() - 5.0, 16.0, 2.0), tk::RADIUS_HAIR, ink);
                        }
                    }
                }
            }
            p.restore(inner);
            for before in [true, false] {
                let (count, _) = self.hidden_of(*d, before);
                if count == 0 { continue; }
                let label = count.to_string();
                let w = (p.measure(Face::Semibold, tk::TEXT_TINY, &label) + 26.0).min(col.w - 6.0);
                let y = if before { outer.y + (MARK_H - 18.0) / 2.0 } else { grid.bottom() + (MARK_H - 18.0) / 2.0 };
                let r = Rect::new((col.cx() - w / 2.0).round(), y, w, 18.0);
                let hot = self.hover == Some(Hit::Hidden(*d, before));
                let hit = Hit::Hidden(*d, before);
                let bg = kit::tint(control_key(&hit), r, mix(pal.page, pal.text, 0.08), pal.hover, pal.press, self.ix(&hit));
                p.rbox(r, tk::RADIUS_TILE, bg);
                p.icon(if before { icons::UP } else { icons::DOWN }, 12.0, r.x + 12.0, r.cy(), if hot { pal.text } else { pal.muted });
                p.text(Face::Semibold, tk::TEXT_TINY, r.x + 20.0, r.cy(), &label, if hot { pal.text } else { pal.muted }, r.right() - r.x - 22.0);
                self.hits.push((Hit::Hidden(*d, before), r));
            }
            if *d == self.today {
                let nm = (self.now.hour() * 60 + self.now.minute()) as i64;
                if nm >= m0 && nm <= m1 {
                    let y = y_at(nm);
                    p.fill(Rect::new(col.x, y - 1.0, col.w, 2.0), pal.danger);
                    p.rbox(Rect::new(col.x - 5.0, y - 5.0, 10.0, 10.0), tk::RADIUS, pal.danger);
                }
            }
        }
        // a drag's landing
        if let Some((d, to, col)) = self.drag.as_ref().filter(|d| d.moved).and_then(|d| {
            let to = d.to?;
            let (_, col) = self.cols.iter().find(|(day, _)| *day == to.date())?;
            Some((d, to, col))
        }) {
            let mins = (to.hour() * 60 + to.minute()) as i64;
            let s = mins.max(m0);
            let e = (mins + d.dur.num_minutes()).min(m1).max(s);
            let lane = if d.all_day { ad } else { grid };
            let y = if d.all_day { ad.y + 3.0 } else { y_at(s) };
            let h = if d.all_day { CHIP_H } else { ((e - s) as f32 / 60.0 * hh - 2.0).max(18.0) };
            let x = if d.all_day { col.x + 4.0 } else { col.x + 2.0 };
            let w = if d.all_day { col.w - 8.0 } else { col.w - 6.0 };
            let r = Rect::new(x, y.max(lane.y), w, ((y + h).min(lane.bottom()) - y.max(lane.y)).max(0.0));
            let title = self.occ(&d.id).map_or("", |o| o.title.as_ref());
            let time = self.fmt.time_range(to, to + d.dur);
            let title_line = (m.text_small * 1.3).ceil();
            let time_line = (m.text_caption * 1.3).ceil();
            let time_fits = r.h >= title_line + time_line + 6.0 && p.measure(Face::Ui, m.text_caption, &time) <= r.w - 12.0;
            if r.h > 0.0 && r.w > 0.0 {
                p.frame(r, tk::RADIUS_SM, mix(pal.page, pal.accent, 0.25), pal.accent);
                let inner = p.clip(r);
                p.text(Face::Semibold, m.text_small, r.x + 6.0, r.y + (3.0 + title_line / 2.0).min(r.h / 2.0), title, pal.text, (r.w - 12.0).max(0.0));
                if !d.all_day && time_fits {
                    p.text(Face::Ui, m.text_caption, r.x + 6.0, r.y + 3.0 + title_line + time_line / 2.0, &time, pal.text, r.w - 12.0);
                }
                p.restore(inner);
            }
            if !d.all_day && !time_fits {
                let w = (p.measure(Face::Semibold, m.text_caption, &time) + 18.0).min(main.w);
                let x = if self.ptr.0 + 12.0 + w <= main.right() { self.ptr.0 + 12.0 } else { self.ptr.0 - 12.0 - w };
                let x = x.clamp(main.x, main.right() - w);
                let y = (self.ptr.1 + 12.0).clamp(body.y, (body.bottom() - 22.0).max(body.y));
                let label = Rect::new(x, y, w, 22.0);
                p.frame(label, tk::RADIUS_SM, pal.popup, pal.accent);
                p.text_center(Face::Semibold, m.text_caption, label, &time, pal.text);
            }
        }
        p.restore(clip);
        if det_w > 0.0 { self.draw_details(p, cols, Rect::new(body.right() - det_w, body.y, det_w, body.h), m, keyed); }
    }

    /// An event's fill and its bar or text ink: the tint and the calendar colour (Light event
    /// colors, the mockups' `.ev`), or the colour itself with readable text on it (`.ev.solid`;
    /// Bulwark eventFillStyle, event-card.tsx:93).
    fn event_ink(&self, pal: &Palette, c: Rgb) -> (Rgb, Rgb) {
        if self.tinted { (mix(pal.page, c, 0.16), c) } else { (c, on_color(c)) }
    }

    /// Whether a timed occurrence can be lengthened or shortened by its edges here: an event of a
    /// calendar the user may write, in the Day or Week grid.
    fn resizable(&self, o: &Occ) -> bool {
        matches!(self.view, View::Day | View::Week) && o.kind == 0 && !o.all_day && self.writable(&o.calendar)
    }

    /// The pointer is on an event's edge that a drag resizes, or such a drag runs: the window
    /// shows the up-and-down cursor.
    pub fn resize_cursor(&self, x: f32, y: f32) -> bool {
        if self.resize.as_ref().is_some_and(|r| r.moved) { return true; }
        self.ask.is_none() && self.editor.is_none() && self.ctx.is_none() && self.menu.is_none() && matches!(self.hit(x, y), Some(Hit::Resize(..)))
    }

    /// Whether event `id` is a right-click menu's target just now.
    fn ctx_target(&self, id: &str) -> bool { self.ctx.is_some() && self.ctx_for.as_deref() == Some(id) }

    /// An event of the time grid: tinted, a bar on its left, its title and time (solid when
    /// Light event colors is off: no bar, the text on the colour).
    fn draw_block(&mut self, p: &mut Painter, pal: &Palette, r: Rect, o: &Occ, m: &Metrics) {
        let c = self.color_of_occ(o);
        let sel = self.sel.as_deref() == Some(o.id.as_str());
        let ctx = self.ctx_target(&o.id);
        let dragging = self.drag.as_ref().is_some_and(|d| d.moved && d.id == o.id);
        let (bg, ink) = self.event_ink(pal, c);
        let event = Hit::Event(o.id.clone());
        let hot = matches!(&self.hover, Some(Hit::Event(id) | Hit::Resize(id, _)) if id == &o.id);
        let key = kit::key(("calendar-block", &o.id));
        self.event_motion.0.insert(key);
        let bg = kit::tint(key, r, bg, mix(bg, pal.text, 0.06), mix(bg, pal.text, 0.12), kit::Ix::of(hot, self.pressed.as_ref() == Some(&event)));
        if sel { crate::ui::elevation::mid(p, r, 4.0, pal.dark); }
        p.rbox(r, tk::RADIUS_SM, if dragging { mix(pal.page, c, 0.06) } else { bg });
        if self.tinted {
            p.rbox(Rect::new(r.x, r.y, 3.0, r.h), tk::RADIUS_BAR, ink);
            if sel { p.frame(r, tk::RADIUS_SM, bg, c); p.rbox(Rect::new(r.x, r.y, 3.0, r.h), tk::RADIUS_BAR, ink); }
        } else if sel {
            p.frame(r, tk::RADIUS_SM, bg, mix(c, pal.text, 0.45));
        }
        let (title_ink, sub_ink) = if self.tinted || dragging { (pal.text, pal.muted) } else { (ink, mix(c, ink, 0.85)) };
        let clip = p.clip(r);
        let tx = r.x + 8.0;
        let title_size = m.text_small.min((r.h - 2.0) / 1.3);
        let title_line = (title_size * 1.3).ceil();
        let caption_line = (m.text_caption * 1.3).ceil();
        // Short events keep one complete title line. Larger events can fit the time too.
        let ty = r.y + (3.0 + title_line / 2.0).min(r.h / 2.0);
        let w = r.w - 12.0;
        p.text(Face::Semibold, title_size, tx, ty, &o.title, title_ink, w);
        if r.h >= 3.0 + title_line + caption_line + 3.0 {
            let range = self.fmt.time_range(o.start, o.end);
            let sub = if o.location.is_empty() { range } else { format!("{range} \u{b7} {}", o.location) };
            p.text(Face::Ui, m.text_caption, tx, r.y + 3.0 + title_line + caption_line / 2.0, &sub, sub_ink, w);
        }
        p.restore(clip);
        if ctx { super::ctxtarget::mark(p, pal, r, 4.0); }
        self.hits.push((Hit::Event(o.id.clone()), r));
    }

    fn color_of_occ(&self, o: &Occ) -> Rgb {
        if o.kind == 2 { return rgb_of(crate::calendar::color_for(&[], crate::calendar::BIRTHDAY_CAL)); }
        if let Some(c) = self.ev_colors.get(&o.id) { return *c; }
        self.color_for(&o.calendar)
    }

    /// A chip of the month grid or the all-day row: the calendar's colour at the tint the timed
    /// blocks use, the text in the page's ink (readable in light and dark). An all-day event
    /// carries the blocks' bar on its left, a timed one a dot (and its time). Light event colors
    /// off: the colour itself, the text on it. `month`: a chip of the month grid, where Timed
    /// events in month view may draw a one-day timed event as coloured text or a dot and text,
    /// with no fill (Bulwark EventCard "span", event-card.tsx:363).
    fn draw_chip(&mut self, p: &mut Painter, pal: &Palette, r: Rect, o: &Occ, m: &Metrics, day: NaiveDate, month: bool) {
        let caption = m.text_caption.min((r.h - 2.0) / 1.38);
        let c = self.color_of_occ(o);
        let sel = self.sel.as_deref() == Some(o.id.as_str());
        let ctx = self.ctx_target(&o.id);
        let one_day_timed = !o.all_day && o.kind == 0 && o.end - o.start < Duration::days(1) && (o.end - Duration::seconds(1)).date() <= o.start.date();
        let style = if month && one_day_timed { self.month_style } else { 0 };
        if style != 0 {
            // no fill: the hover's, the selection's ring
            if sel { p.frame(r, tk::RADIUS_SM, pal.page, c); }
            else {
                let key = kit::key(("calendar-chip", &o.id, day));
                self.event_motion.0.insert(key);
                kit::fill(p, key, r, tk::RADIUS_SM, pal.hover, pal.press, self.ix(&Hit::Event(o.id.clone())));
            }
            let mut x = r.x + 6.0;
            if style == 2 { p.rbox(Rect::new(x, r.cy() - 4.0, 8.0, 8.0), tk::RADIUS_SM, c); x += 13.0; }
            // the time where there is room for it (Bulwark @min-[5.5rem])
            if r.w >= 88.0 {
                let t = self.fmt.time(o.start);
                x += p.text(Face::Ui, caption, x, r.cy(), &t, pal.muted, r.right() - x) + 5.0;
            }
            let ink = if style == 1 { readable_tint(c, pal.text, &[pal.page, mix(pal.page, pal.text, 0.03), pal.hover]) } else { pal.text };
            p.text(Face::Semibold, caption, x, r.cy(), &o.title, ink, (r.right() - x - 4.0).max(0.0));
        if ctx { super::ctxtarget::mark(p, pal, r, 4.0); }
            self.hits.push((Hit::Event(o.id.clone()), r));
            return;
        }
        let (bg, ink) = self.event_ink(pal, c);
        let text_ink = if self.tinted { pal.text } else { ink };
        p.rbox(r, tk::RADIUS_SM, bg);
        if sel { p.frame(r, tk::RADIUS_SM, bg, if self.tinted { c } else { mix(c, pal.text, 0.45) }); }
        let mut x = r.x + 6.0;
        if o.all_day {
            if self.tinted { p.rbox(Rect::new(r.x, r.y, 3.0, r.h), tk::RADIUS_BAR, ink); }
            x = r.x + 9.0;
            if o.kind == 2 {
                p.icon(icons::USER, 12.0, x + 6.0, r.cy(), if self.tinted { c } else { ink });
                x += 18.0;
            }
        } else {
            if self.tinted { p.rbox(Rect::new(x, r.cy() - 3.5, 7.0, 7.0), tk::RADIUS_BAR, c); x += 12.0; }
            if self.month_time {
                let t = self.fmt.time(o.start);
                x += p.text(Face::Ui, caption, x, r.cy(), &t, if self.tinted { pal.muted } else { mix(c, ink, 0.85) }, r.right() - x) + 5.0;
            }
        }
        p.text(Face::Ui, caption, x, r.cy(), &o.title, text_ink, (r.right() - x - 4.0).max(0.0));
        if ctx { super::ctxtarget::mark(p, pal, r, 4.0); }
        self.hits.push((Hit::Event(o.id.clone()), r));
        // a task's mark (open or ticked) is its box: a press there ticks that occurrence
        if o.kind == 1 { self.hits.push((Hit::TaskTick(o.id.clone()), Rect::new(r.x, r.y, (x + 14.0 - r.x).min(r.w), r.h))); }
    }

    // ---------------- month ----------------

    /// The page's frame while the calendars load, in the real layout's places: the day heads and
    /// hour lines, the month's cells, the agenda's rows or the task list; the shapes (events,
    /// day numbers) come in once `skel` is due.
    fn draw_loading(&mut self, p: &mut Painter, pal: &Palette, body: Rect) {
        use super::skeleton::{bar, fill};
        let c = self.skel.map(|ph| fill(pal, ph));
        let shape = |p: &mut Painter, r: Rect| if let Some(c) = c { p.rbox(r, tk::RADIUS_SM, c); };
        let lbar = |p: &mut Painter, x: f32, cy: f32, w: f32, h: f32| if let Some(c) = c { bar(p, c, x, cy, w, h); };
        match self.view {
            View::Day | View::Week => {
                let n = self.grid_days().len().max(1);
                let colw = ((body.w - GUTTER) / n as f32).floor().max(40.0);
                let x0 = body.x + GUTTER;
                p.fill(Rect::new(body.x, body.y + DAYS_H - 1.0, body.w, 1.0), pal.line);
                let grid = Rect::new(body.x, body.y + DAYS_H + ALLDAY_MIN, body.w, (body.h - DAYS_H - ALLDAY_MIN).max(0.0));
                p.fill(Rect::new(body.x, grid.y - 1.0, body.w, 1.0), pal.line);
                for i in 0..n {
                    let col = Rect::new(x0 + i as f32 * colw, body.y, colw, body.h);
                    p.fill(Rect::new(col.x, col.y, 1.0, col.h), pal.line);
                    lbar(p, col.x + 8.0, body.y + 14.0, 28.0, 9.0);
                    if let Some(c) = c { p.rbox(Rect::new(col.x + 4.0, body.y + 22.0, 34.0, 34.0), tk::RADIUS_ROUND_34, c); }
                    let k = (i * 5 + 1) % 3;
                    for j in 0..=k {
                        let y = grid.y + 20.0 + (((i * 3 + j * 5) % 7) as f32) * 54.0 + j as f32 * 70.0;
                        if y + 80.0 < grid.bottom() { shape(p, Rect::new(col.x + 4.0, y, colw - 8.0, 44.0 + ((i + j) % 3) as f32 * 16.0)); }
                    }
                }
                let mut y = grid.y;
                while y < grid.bottom() { p.fill(Rect::new(x0, y, body.w - GUTTER, 1.0), pal.line); y += HOUR; }
            }
            View::Month => {
                p.fill(Rect::new(body.x, body.y, body.w, 1.0), pal.line);
                let colw = (body.w / 7.0).floor();
                let cell_h = ((body.h - MONTH_HEAD) / 6.0).floor().max(40.0);
                for col in 0..7 {
                    let x = body.x + col as f32 * colw;
                    p.fill(Rect::new(x, body.y + 1.0, 1.0, MONTH_HEAD), pal.line);
                    lbar(p, x + 8.0, body.y + 1.0 + MONTH_HEAD / 2.0, 26.0, 8.0);
                    for row in 0..6 {
                        let cell = Rect::new(x, body.y + 1.0 + MONTH_HEAD + row as f32 * cell_h, colw, cell_h);
                        p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
                        p.fill(Rect::new(cell.x, cell.bottom() - 1.0, cell.w, 1.0), pal.line);
                        lbar(p, cell.x + 10.0, cell.y + 15.0, 12.0, 8.0);
                        if (col + row * 3) % 3 == 0 { shape(p, Rect::new(cell.x + 4.0, cell.y + 28.0, cell.w - 8.0, CHIP_H)); }
                        if (col * 2 + row) % 5 == 0 { shape(p, Rect::new(cell.x + 4.0, cell.y + 50.0, (cell.w - 8.0) * 0.7, CHIP_H)); }
                    }
                }
            }
            View::Agenda => {
                let w = body.w.min(860.0);
                let mut y = body.y;
                let mut i = 0;
                while y < body.bottom() {
                    lbar(p, body.x + 20.0, y + 18.0, 120.0, 10.0);
                    y += 36.0;
                    for _ in 0..(1 + i % 2) {
                        let row = Rect::new(body.x + 8.0, y, w - 16.0, 52.0);
                        lbar(p, row.x + 12.0, row.y + 16.0, 70.0, 9.0);
                        if let Some(c) = c { p.rbox(Rect::new(row.x + 12.0 + 92.0 + 14.0, row.y + 12.0, 10.0, 10.0), tk::RADIUS, c); }
                        lbar(p, row.x + 150.0, row.y + 16.0, (row.w - 190.0) * [0.6, 0.45, 0.75][i % 3], 11.0);
                        lbar(p, row.x + 150.0, row.y + 36.0, (row.w - 190.0) * 0.3, 9.0);
                        y += 54.0;
                    }
                    i += 1;
                }
            }
            View::Tasks => {
                let fr = Rect::new(body.x + 16.0, body.y, (body.w - 32.0).max(0.0), 36.0);
                p.frame(fr, tk::RADIUS_CARD, pal.page, pal.line);
                let mut y = body.y + 36.0 + 8.0;
                let mut i = 0;
                while y < body.bottom() {
                    lbar(p, body.x + 20.0, y + 16.0, 60.0, 9.0);
                    y += 32.0;
                    for _ in 0..3 {
                        let row = Rect::new(body.x + 8.0, y, body.w - 16.0, 44.0);
                        if let Some(c) = c { p.rbox(Rect::new(row.x + 12.0, row.cy() - 8.0, 16.0, 16.0), tk::RADIUS_POPUP, c); }
                        lbar(p, row.x + 40.0, row.cy(), (row.w - 120.0) * [0.55, 0.4, 0.7][i % 3], 11.0);
                        y += 46.0;
                        i += 1;
                    }
                }
            }
        }
    }

    fn draw_month(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics) {
        let (from, _) = self.range();
        p.fill(Rect::new(body.x, body.y, body.w, 1.0), pal.line);
        let colw = (body.w / 7.0).floor();
        let rows = 6.0;
        let cell_h = ((body.h - MONTH_HEAD) / rows).floor().max(40.0);
        for c in 0..7 {
            let d = from + Duration::days(c);
            let r = Rect::new(body.x + c as f32 * colw, body.y + 1.0, colw, MONTH_HEAD);
            p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
            p.text(Face::Semibold, m.text_label, r.x + 8.0, r.cy(), &upper(&d.format("%a").to_string()), pal.muted, r.w - 12.0);
        }
        #[cfg(not(test))]
        let by_day = self.month_days.clone().unwrap_or_default();
        #[cfg(test)]
        let by_day = self.month_days.clone().unwrap_or_else(|| std::sync::Arc::new(crate::calendar::day_indices(&self.occs, from, from + Duration::days(42))));
        for i in 0..42 {
            let d = from + Duration::days(i);
            let (col, row) = (i % 7, i / 7);
            let cell = Rect::new(body.x + col as f32 * colw, body.y + 1.0 + MONTH_HEAD + row as f32 * cell_h, colw, cell_h);
            let out = d.month() != self.anchor.month();
            if out { p.fill_a(cell, pal.text, 0.025); }
            p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
            p.fill(Rect::new(cell.x, cell.bottom() - 1.0, cell.w, 1.0), pal.line);
            self.cols.push((d, cell));
            self.hits.push((Hit::Cell(d), cell));
            let label = if d.day() == 1 { self.fmt.day_month(d) } else { d.day().to_string() };
            let lw = (p.measure(Face::Ui, m.text_small, &label) + 8.0).max(22.0);
            let dr = Rect::new(cell.x + 4.0, cell.y + 4.0, lw, 22.0);
            let today = d == self.today;
            if today { p.rbox(dr, dr.h / 2.0, pal.accent); }
            p.text_center(if today { Face::Semibold } else { Face::Ui }, m.text_small, dr, &label, if today { pal.on_accent } else if out { pal.faint } else { pal.text });
            let day = by_day.get(&d).map(Vec::as_slice).unwrap_or_default();
            let avail = cell.h - 8.0 - 24.0;
            let fit_all = day.len() as f32 * (CHIP_H + 2.0) <= avail + 2.0;
            let k = if fit_all { day.len() } else { (((avail - 12.0) / (CHIP_H + 2.0)).floor().max(0.0)) as usize };
            let mut y = cell.y + 4.0 + 24.0;
            for &index in day.iter().take(k) {
                let Some(o) = self.occs.get(index).cloned() else { continue };
                let r = Rect::new(cell.x + 4.0, y, cell.w - 8.0, CHIP_H);
                self.draw_chip(p, pal, r, &o, m, d, true);
                y += CHIP_H + 2.0;
            }
            if day.len() > k {
                let r = Rect::new(cell.x + 4.0, y, cell.w - 8.0, 16.0);
                let more = format!("{} more", day.len() - k);
                kit::fill(p, control_key(&Hit::More1(d)), r, tk::RADIUS_SM, pal.hover, pal.press, self.ix(&Hit::More1(d)));
                p.text(Face::Ui, tk::TEXT_CAPTION, r.x + 6.0, r.cy(), &more, pal.muted, r.w - 8.0);
                self.hits.push((Hit::More1(d), r));
            }
        }
    }

    // ---------------- agenda ----------------

    /// The agenda's drawn height: a 36 px heading per day, a 54 px pitch per event.
    fn agenda_height(&self) -> f32 {
        self.agenda.iter().map(|r| (if r.header.is_empty() { 0.0 } else { 36.0 }) + if r.empty { 0.0 } else { 54.0 }).sum::<f32>() * self.agenda_row_scale
    }

    /// How far the agenda scrolls: its height and a margin past the content under the head.
    fn agenda_max(&self) -> f32 {
        (self.scroll_height - self.scroll_area.h).max(0.0)
    }

    fn draw_agenda(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics) {
        let w = (body.w - kit::scroll::GUTTER).clamp(0.0, 860.0);
        let area = Rect::new(body.x, body.y, w, body.h);
        self.scroll_area = body;
        self.scroll_height = self.agenda_height() + 8.0;
        self.scroll = self.scroll.clamp(0.0, (self.scroll_height - area.h).max(0.0));
        if self.agenda.is_empty() {
            let t = format!("Nothing planned in the next {} days.", self.agenda_days);
            p.text_center(Face::Ui, m.text, Rect::new(area.x, area.y, area.w, 120.0), &t, pal.muted);
            return;
        }
        let mut y = area.y - self.scroll;
        let scale = self.agenda_row_scale;
        let agenda = std::mem::take(&mut self.agenda);
        for r in &agenda {
            if y > area.bottom() { break; }
            if !r.header.is_empty() {
                let h = Rect::new(area.x, y, area.w, 36.0 * scale);
                if h.bottom() > area.y && h.y < area.bottom() {
                    p.text(Face::Semibold, m.text_label, h.x + 16.0, h.cy(), &r.header, if r.today { pal.accent } else { pal.muted }, h.w - 32.0);
                }
                y += 36.0 * scale;
            }
            if r.empty { continue; }
            let row = Rect::new(area.x + 8.0, y, area.w - 16.0, 52.0 * scale);
            y += 54.0 * scale;
            if row.bottom() < area.y || row.y > area.bottom() { continue; }
            let sel = self.sel.as_deref() == Some(r.id.as_str());
            let hit = Hit::Row(r.id.clone());
            if sel { p.rbox(row, tk::RADIUS, pal.on); }
            else {
                let key = control_key(&hit);
                self.event_motion.0.insert(key);
                kit::fill(p, key, row, tk::RADIUS, pal.hover, pal.press, self.ix(&hit));
            }
            if self.ctx_target(&r.id) { super::ctxtarget::mark(p, pal, row, tk::RADIUS); }
            p.text(Face::Ui, m.text_small, row.x + 12.0, row.y + 16.0 * scale, &r.time, pal.muted, 92.0);
            let c = self.ev_colors.get(&r.id).copied().unwrap_or([r.color.red(), r.color.green(), r.color.blue()]);
            p.rbox(Rect::new(row.x + 12.0 + 92.0 + 14.0, row.y + 17.0 * scale - 5.0, 10.0, 10.0), tk::RADIUS, c);
            let tx = row.x + AGENDA_TEXT_X;
            p.text(Face::Semibold, m.text, tx, row.y + 17.0 * scale, &r.title, pal.text, row.right() - tx - 12.0);
            let cal;
            let sub = if r.location.is_empty() { cal = self.cal_name_of(&r.id); &cal } else { r.location.as_ref() };
            p.text(Face::Ui, m.text_small, tx, row.y + 35.0 * scale, sub, pal.muted, row.right() - tx - 12.0);
            let visible = crate::ui::caret::clip(row, area);
            if visible.w > 0.0 && visible.h > 0.0 { self.hits.push((hit, visible)); }
        }
        self.agenda = agenda;
    }

    fn cal_name_of(&self, id: &str) -> String {
        self.occ(id).and_then(|o| self.cals.iter().find(|c| c.id == o.calendar)).map(|c| c.name.clone()).unwrap_or_default()
    }

    // ---------------- tasks ----------------

    fn tasks_count(&self) -> String {
        let query = self.query.trim().to_lowercase();
        if query.is_empty() {
            let open = self.tasks.iter().filter(|t| !t.finished && !self.task_pending(t)).count();
            format!("{open} open")
        } else {
            let matches = self.tasks.iter().filter(|task| Self::task_matches(task, &query)).count();
            if matches == 1 { "1 match".into() } else { format!("{matches} matches") }
        }
    }

    fn draw_tasks(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics, focused: bool) {
        #[cfg(test)]
        self.task_flags_drawn.clear();
        let compact = compact_task_pane(body.w);
        if !compact {
            self.task_compact_list = false;
            self.sync_panel();
        } else if self.task_compact_list {
            self.task_panel = None;
            if let Some(id) = self.task_sel.as_deref() {
                if !self.tasks.iter().any(|t| t.id == id) {
                    self.task_sel = None;
                    self.task_compact_list = false;
                    self.task_flash = None;
                }
            } else {
                self.task_compact_list = false;
            }
        } else {
            self.sync_panel();
            if let Some(panel) = self.task_panel.as_mut() {
                panel.draw(p, pal, body, m, focused, self.today, true);
                return;
            }
        }
        let scale = m.text_scale.max(1.0);
        let add_h = (36.0 * scale).round();
        let head_h = (32.0 * scale).round();
        let row_h = (44.0 * scale).round();
        let row_pitch = row_h + 2.0;
        let chip_h = (m.text_small + 10.0).round().max(22.0);
        let w = body.w - if self.task_panel.is_some() { TASKS_DETAILS_W } else { 0.0 };
        let fr = Rect::new(body.x + 16.0, body.y, (w - 32.0).max(0.0), add_h);
        crate::ui::fieldstyle::draw_framed(p, pal, fr, &mut self.task_field, field::Look { focused: self.task_focus, ..Default::default() }, crate::ui::caret::on(self.task_focus && focused, fr));
        self.hits.push((Hit::TaskAdd, fr));
        let list = Rect::new(body.x, fr.bottom() + 8.0, w, (body.bottom() - fr.bottom() - 8.0).max(0.0));
        let stacked = stack_task_rows(list.w, scale);
        let live = self.task_panel.as_ref().map(|tp| (
            tp.id.clone(),
            tp.title_edited().then(|| tp.live_title().to_string()),
            tp.notes_edited().then(|| tp.live_notes().lines().next().unwrap_or("").trim().to_string()),
            tp.priority_edited().then(|| tp.live_priority()),
        ));
        let tone_of = |t: &TaskItem| if t.finished { 3 } else if t.due_tone == 2 { 0 } else if t.due_tone == 1 { 1 } else { 2 };
        // a subtask is listed right under its parent (Bulwark nestTasks) when both are in one group
        let query = self.query.trim().to_lowercase();
        let tasks = if query.is_empty() {
            std::borrow::Cow::Borrowed(self.tasks.as_slice())
        } else {
            std::borrow::Cow::Owned(self.tasks.iter().filter(|t| Self::task_matches(t, &query)).cloned().collect::<Vec<_>>())
        };
        let placed = crate::cal_extra::task_groups(&tasks, tone_of);
        let sections: Vec<usize> = placed.iter().map(|g| g.0).collect();
        let titles = ["Overdue", "Today", "Later", "Done"];
        let groups = (0..titles.len()).filter(|&i| sections.contains(&i)).count();
        self.scroll_area = list;
        self.scroll_height = groups as f32 * head_h + tasks.len() as f32 * row_pitch;
        self.scroll = self.scroll.clamp(0.0, (self.scroll_height - list.h).max(0.0));
        let mut y = list.y - self.scroll;
        let clip = p.clip(list);
        for (s, title) in titles.iter().enumerate() {
            if !sections.contains(&s) { continue; }
            let h = Rect::new(list.x + 16.0, y, list.w - 32.0, head_h);
            p.text(Face::Semibold, m.text_small, h.x + 4.0, h.cy(), title, if s == 0 { pal.danger } else { pal.muted }, h.w);
            y += head_h;
            for (t, &(_, depth)) in tasks.iter().zip(&placed).filter(|(_, g)| g.0 == s) {
                let row = Rect::new(list.x + 8.0, y, (list.w - 16.0).max(0.0), row_h);
                y += row_pitch;
                if row.bottom() < list.y || row.y > list.bottom() { continue; }
                let hit = Hit::TaskRow(t.id.clone(), t.tick_target.clone());
                let selected = self.task_sel.as_deref() == Some(t.id.as_str());
                if selected {
                    let ix = self.ix(&hit);
                    let mut bg = if ix.pressed { pal.press } else if ix.hovered { mix(pal.on, pal.hover, 0.35) } else { pal.on };
                    if let Some((flash_id, started)) = self.task_flash.as_ref() {
                        if flash_id == &t.id {
                            if !kit::animates() {
                                self.task_flash = None;
                            } else {
                                let elapsed = started.elapsed().as_secs_f32();
                                if elapsed < TASK_FLASH_SECS {
                                    let progress = elapsed / TASK_FLASH_SECS;
                                    let strength = if progress <= 0.4 { 1.0 } else {
                                        let u = (progress - 0.4) / 0.6;
                                        (1.0 - u) * (1.0 - u)
                                    };
                                    bg = mix(bg, mix(pal.page, pal.accent, 0.26), strength);
                                    kit::redraw_at(row, std::time::Instant::now() + std::time::Duration::from_millis(16));
                                } else {
                                    self.task_flash = None;
                                }
                            }
                        }
                    }
                    p.rbox(row, tk::RADIUS, bg);
                    let bar_inset = (10.0 * scale).min((row.h / 2.0 - 4.0).max(2.0));
                    p.rbox(Rect::new(row.x, row.y + bar_inset, 3.0, row.h - 2.0 * bar_inset), tk::RADIUS_BAR, pal.accent);
                } else {
                    kit::fill(p, control_key(&hit), row, tk::RADIUS, pal.hover, pal.press, self.ix(&hit));
                }
                let live_for = live.as_ref().filter(|(id, ..)| id == &t.id);
                let row_title = live_for.and_then(|(_, lt, _, _)| lt.as_deref())
                    .map(|s| if s.is_empty() { "Untitled task" } else { s })
                    .unwrap_or(t.title.as_str());
                let row_notes = live_for.and_then(|(_, _, ln, _)| ln.as_deref())
                    .unwrap_or(t.notes.as_str());
                let priority = live_for.and_then(|(_, _, _, lp)| *lp)
                    .unwrap_or(t.priority);
                let high_prio = priority == 1;
                // a subtask starts further in, one step per level, up to four (Bulwark DEPTH_INDENT),
                // clamped so the title keeps its 220 px allowance even at 324 px list width
                let side_w = if stacked {
                    0.0
                } else {
                    let flag_w = if high_prio { 22.0 } else { 0.0 };
                    let due_w = if t.due.is_empty() { 0.0 } else { p.measure(Face::Ui, m.text_small, &t.due) + 32.0 };
                    flag_w + due_w
                };
                let indent = (depth.clamp(0, 4) as f32 * 24.0).min((row.w - 52.0 - TASK_TITLE_ALLOWANCE - side_w).max(0.0));
                let rad = Rect::new(row.x + 12.0 + indent, row.cy() - 8.0, 16.0, 16.0);
                let tick = Hit::TaskBox(t.id.clone(), t.tick_target.clone());
                let occurrence = t.tick_target.occurrence_id(&t.id);
                let saving = self.task_ticks_saving.contains(&occurrence);
                let checked = t.done || self.task_pending(t);
                if !saving && self.hover.as_ref() == Some(&tick) && self.task_writable(&t.id) {
                    let outline = Rect::new(rad.x - 2.0, rad.y - 2.0, rad.w + 4.0, rad.h + 4.0);
                    p.frame(outline, outline.w / 2.0, pal.page, pal.accent);
                }
                if checked {
                    p.rbox(rad, rad.w / 2.0, if saving { mix(pal.accent, pal.page, 0.4) } else { pal.accent });
                    p.icon(icons::CHECK, 11.0, rad.cx(), rad.cy(), pal.on_accent);
                } else {
                    p.frame(rad, rad.w / 2.0, pal.field, mix(pal.line, pal.text, 0.35));
                }
                let tx = rad.right() + 12.0;
                let ink = if checked { pal.faint } else { pal.text };
                let title_face = if selected { Face::Semibold } else { Face::Ui };
                let draw_due_chip = |p: &mut Painter, chip: Rect| {
                    let tone = match t.due_tone { 2 => pal.danger, 1 => pal.warn, _ => pal.muted };
                    p.frame(chip, chip.h / 2.0, mix(pal.page, tone, 0.12), mix(pal.page, tone, 0.35));
                    let cink = if t.due_tone == 0 { pal.muted } else { tone };
                    if p.measure(Face::Ui, m.text_small, &t.due) <= chip.w - 24.0 {
                        p.text_center(Face::Ui, m.text_small, chip, &t.due, cink);
                    } else {
                        p.text(Face::Ui, m.text_small, chip.x + 8.0, chip.cy(), &t.due, cink, (chip.w - 16.0).max(0.0));
                    }
                };
                if stacked {
                    let right = row.right() - 12.0;
                    let has_second = !t.due.is_empty() || high_prio || !row_notes.is_empty();
                    let ty = if has_second { row.y + (11.0 * scale).round() } else { row.cy() };
                    let tw = p.text(title_face, m.text, tx, ty, row_title, ink, (right - tx).max(0.0));
                    if checked { p.fill(Rect::new(tx, ty, tw, 1.0), pal.faint); }
                    if has_second {
                        let y2 = row.bottom() - chip_h / 2.0 - 1.0;
                        let mut x = tx;
                        if !t.due.is_empty() {
                            let reserve = if high_prio { 22.0 } else { 0.0 };
                            let cw = (p.measure(Face::Ui, m.text_small, &t.due) + 24.0).min((right - x - reserve).max(0.0));
                            if cw >= 40.0 {
                                let chip = Rect::new(x, y2 - chip_h / 2.0, cw, chip_h);
                                draw_due_chip(p, chip);
                                x = chip.right() + 8.0;
                            }
                        }
                        if high_prio && x + 14.0 <= right {
                            p.icon(icons::FLAG, 14.0, x + 7.0, y2, pal.accent);
                            #[cfg(test)]
                            self.task_flags_drawn.push((t.id.clone(), Rect::new(x, y2 - 7.0, 14.0, 14.0)));
                            x += 22.0;
                        }
                        if !row_notes.is_empty() && right - x >= 24.0 {
                            p.text(Face::Ui, m.text_caption, x, y2, row_notes, pal.muted, (right - x).max(0.0));
                        }
                    }
                } else {
                    let mut right = row.right() - 12.0;
                    if high_prio && right - tx - TASK_TITLE_MIN_W >= 22.0 {
                        p.icon(icons::FLAG, 14.0, right - 7.0, row.cy(), pal.accent);
                        #[cfg(test)]
                        self.task_flags_drawn.push((t.id.clone(), Rect::new(right - 14.0, row.cy() - 7.0, 14.0, 14.0)));
                        right -= 22.0;
                    }
                    let cw = (p.measure(Face::Ui, m.text_small, &t.due) + 24.0).min(right - tx - TASK_TITLE_MIN_W - 8.0);
                    if !t.due.is_empty() && cw >= 40.0 {
                        let chip = Rect::new(right - cw, row.cy() - chip_h / 2.0, cw, chip_h);
                        draw_due_chip(p, chip);
                        right = chip.x - 8.0;
                    }
                    let ty = if row_notes.is_empty() { row.cy() } else { row.cy() - 8.0 * scale };
                    let tw = p.text(title_face, m.text, tx, ty, row_title, ink, (right - tx).max(0.0));
                    if checked { p.fill(Rect::new(tx, ty, tw, 1.0), pal.faint); }
                    if !row_notes.is_empty() { p.text(Face::Ui, m.text_caption, tx, row.cy() + 9.0 * scale, row_notes, pal.muted, (right - tx).max(0.0)); }
                }
                if let Some(vis_row) = rect_intersect(row, list) {
                    self.hits.push((hit, vis_row));
                }
                // the circle's hit last: hit() takes the last rectangle drawn, so a click on it
                // ticks the task (Hit::TaskBox) and one on the rest of the row selects it
                if let Some(vis_tick) = rect_intersect(Rect::new(rad.x - 6.0, row.y, 28.0, row.h), list) {
                    self.hits.push((tick, vis_tick));
                }
            }
        }
        if tasks.is_empty() {
            let message = if query.is_empty() { "No tasks. Type one above and press Enter." } else { "No tasks match your search." };
            p.text_center(Face::Ui, m.text, Rect::new(list.x, list.y, list.w, 100.0), message, pal.muted);
        }
        p.restore(clip);
        if let Some(tp) = self.task_panel.as_mut() {
            let r = Rect::new(body.right() - TASKS_DETAILS_W, body.y - 1.0, TASKS_DETAILS_W, body.h + 1.0);
            tp.draw(p, pal, r, m, focused, self.today, false);
        }
    }

    // ---------------- details ----------------

    fn draw_details(&mut self, p: &mut Painter, cols: &super::metrics::Colours, r: Rect, m: &Metrics, keyed: bool) {
        let pal = &cols.pal;
        let Some(d) = self.details.clone() else { return };
        p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
        p.fill(r, pal.page);
        p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
        let head = Rect::new(r.x, r.y, r.w, 48.0);
        let mut right = head.right() - 8.0;
        if d.editable {
            let more = Rect::new(right - 28.0, head.cy() - 14.0, 28.0, 28.0);
            self.icon_btn(p, pal, more, icons::DELETE, Hit::DetailsMore, false);
            let edit = Rect::new(more.x - 4.0 - 28.0, more.y, 28.0, 28.0);
            self.icon_btn(p, pal, edit, icons::EDIT, Hit::DetailsEdit, false);
            right = edit.x - 8.0;
        }
        p.text(Face::Semibold, m.text_title, head.x + 16.0, head.cy(), &d.title, pal.text, right - head.x - 24.0);
        let mut y = head.bottom() + 8.0;
        let line = |p: &mut Painter, icon: &str, text: &str, y: &mut f32| {
            if text.is_empty() { return; }
            p.icon(icon, 16.0, r.x + 24.0, *y + 10.0, pal.muted);
            let h = p.paragraph_height(Face::Ui, m.text, r.w - 64.0, text).max(20.0);
            p.paragraph(Face::Ui, m.text, r.x + 44.0, *y, r.w - 64.0, text, pal.text);
            *y += h + 12.0;
        };
        line(p, icons::CLOCK, &d.when, &mut y);
        line(p, icons::RELOAD, &d.repeat, &mut y);
        line(p, icons::INFO, &d.location, &mut y);
        p.rbox(Rect::new(r.x + 20.0, y + 6.0, 8.0, 8.0), tk::RADIUS_SM, d.color);
        p.text(Face::Ui, m.text, r.x + 44.0, y + 10.0, &d.calendar, pal.text, r.w - 64.0);
        y += 32.0;
        if let Some(st) = d.rsvp.clone() {
            y = self.draw_rsvp(p, pal, r, y, &d, &st, m, keyed);
        }
        if !d.guests.is_empty() {
            p.fill(Rect::new(r.x + 16.0, y, r.w - 32.0, 1.0), pal.line);
            y += 12.0;
            p.text(Face::Semibold, m.text, r.x + 16.0, y + 8.0, &d.guest_heading(), pal.text, r.w - 32.0);
            y += 20.0;
            p.text(Face::Ui, m.text_small, r.x + 16.0, y + 8.0, &d.guests_line, pal.muted, r.w - 32.0);
            y += 24.0;
            if !d.guests_note.is_empty() {
                let h = p.paragraph_height(Face::Ui, m.text_small, r.w - 32.0, &d.guests_note);
                p.paragraph(Face::Ui, m.text_small, r.x + 16.0, y, r.w - 32.0, &d.guests_note, pal.muted);
                y += h + 8.0;
            }
            for (name, status, tone) in &d.guests {
                if y + 24.0 > r.bottom() { break; }
                let person = name.strip_suffix(" (you)").or_else(|| name.strip_suffix(" (organiser)")).unwrap_or(name);
                super::list::draw_tile(p, cols, Rect::new(r.x + 16.0, y, 24.0, 24.0), person, &crate::app::initials(person));
                let sw = p.measure(Face::Ui, tk::TEXT_CAPTION, status) + 16.0;
                p.text(Face::Ui, m.text, r.x + 48.0, y + 12.0, name, pal.text, r.w - 48.0 - sw - 24.0);
                let chip = Rect::new(r.right() - 16.0 - sw, y + 2.0, sw, 20.0);
                let ink = match tone { 1 => tk::SUCCESS, 2 => pal.muted, _ => pal.muted };
                p.frame(chip, tk::RADIUS_CHIP, mix(pal.page, ink, 0.12), mix(pal.page, ink, 0.3));
                p.text_center(Face::Ui, tk::TEXT_CAPTION, chip, status, ink);
                y += 32.0;
            }
        }
        if !d.notes.is_empty() && y + 40.0 < r.bottom() {
            p.fill(Rect::new(r.x + 16.0, y, r.w - 32.0, 1.0), pal.line);
            y += 12.0;
            p.paragraph(Face::Ui, m.text_small, r.x + 16.0, y, r.w - 32.0, &d.notes, pal.muted);
        }
    }

    /// The details' answer to an invitation: what the user said, Accept / Maybe / Decline (the
    /// one given filled), and a note for the organizer that goes with the next answer. Returns
    /// where the panel goes on.
    #[allow(clippy::too_many_arguments)]
    fn draw_rsvp(&mut self, p: &mut Painter, pal: &Palette, r: Rect, mut y: f32, d: &Details, st: &str, m: &Metrics, keyed: bool) -> f32 {
        if self.rsvp_for != d.id {
            self.rsvp_note.field_mut().set_text(&d.rsvp_note);
            self.rsvp_for = d.id.clone();
            self.rsvp_synced = d.rsvp_note.clone();
        } else if self.rsvp_synced != d.rsvp_note {
            if self.rsvp_note.text().trim() == self.rsvp_synced.trim() {
                self.rsvp_note.field_mut().set_text(&d.rsvp_note);
            }
            self.rsvp_synced = d.rsvp_note.clone();
        }
        p.fill(Rect::new(r.x + 16.0, y, r.w - 32.0, 1.0), pal.line);
        y += 12.0;
        p.text(Face::Semibold, m.text, r.x + 16.0, y + 8.0, rsvp_said(st), pal.text, r.w - 32.0);
        y += 22.0;
        let gap = 8.0;
        let bw = ((r.w - 32.0 - 2.0 * gap) / 3.0).floor();
        for (i, (label, status)) in ANSWERS.iter().enumerate() {
            let b = Rect::new(r.x + 16.0 + i as f32 * (bw + gap), y, bw, 30.0);
            let on = *status == st;
            kit::button(p, pal, control_key(&Hit::Rsvp(i)), b, None, label, if on { kit::Role::Primary } else { kit::Role::Secondary }, self.ix(&Hit::Rsvp(i)));
            self.hits.push((Hit::Rsvp(i), b));
        }
        y += 30.0 + 10.0;
        let fr = Rect::new(r.x + 16.0, y, r.w - 32.0, 32.0);
        let focused = self.rsvp_focus;
        crate::ui::fieldstyle::draw_framed(p, pal, fr, &mut self.rsvp_note, field::Look { focused, ..Default::default() }, crate::ui::caret::on(focused && keyed, fr));
        self.hits.push((Hit::RsvpNote, fr));
        y + 32.0 + 16.0
    }

    /// Synchronizes the Day details RSVP note field after a successful Undo of an RSVP comment,
    /// restoring the previous comment while keeping any genuinely unsent user edits.
    pub fn sync_rsvp_note_after_undo(&mut self, base: &str, rid: Option<&str>, expected_note: &str, restored_note: &str) {
        let cur_id = if !self.rsvp_for.is_empty() {
            self.rsvp_for.as_str()
        } else if let Some(d) = self.details.as_ref() {
            d.id.as_str()
        } else {
            return;
        };
        let matches = match rid {
            Some(r) => cur_id == format!("{base}|{r}"),
            None => crate::calendar::base_id(cur_id) == base
                && self.details.as_ref().is_none_or(|d| d.id != cur_id || d.rsvp_note.trim() == restored_note.trim()),
        };
        if !matches { return; }
        if self.rsvp_for.is_empty() { self.rsvp_for = cur_id.to_string(); }
        if self.rsvp_note.text().trim() == expected_note.trim() {
            self.rsvp_note.field_mut().set_text(restored_note);
        }
        self.rsvp_synced = restored_note.to_string();
    }

    /// An answer pressed (or Enter in the note): the status, and the note when it changed. The
    /// answer already given with the same note sends nothing.
    fn rsvp_answer(&mut self, i: usize) -> Act {
        let Some(d) = self.details.as_ref() else { return Act::None };
        let Some((_, st)) = ANSWERS.get(i) else { return Act::None };
        let typed = self.rsvp_note.text().trim().to_string();
        let note = (typed != d.rsvp_note.trim()).then_some(typed);
        let recurring = self.occ(&d.id).is_some_and(|o| o.rid.is_some());
        if !recurring && note.is_none() && d.rsvp.as_deref() == Some(*st) {
            return Act::Say("That is your answer already.".into());
        }
        self.rsvp_focus = false;
        self.begin_rsvp(d.id.clone(), (*st).to_string(), note)
    }

    fn begin_rsvp(&mut self, id: String, status: String, note: Option<String>) -> Act {
        if self.occ(&id).is_some_and(|o| o.rid.is_some()) {
            self.set_scope(ScopeFor::Rsvp(id, status, note));
            Act::Redraw
        } else {
            Act::Rsvp(id, status, note, 2)
        }
    }

    // ---------------- the right-click menu ----------------

    /// A right click at `x`, `y`: the menu of the event there or of the empty slot or day there.
    /// The event is outlined as the menu's target (`ctx_for`); the selection and the details stay
    /// as they are (a right click opens nothing).
    pub fn context(&mut self, x: f32, y: f32) -> Act { self.context_for(None, x, y) }

    /// Shift+F10 or the Menu key: the selected event's menu beside it, targeted as a right click
    /// on it (the event outlined while the menu is open; the selection stays).
    pub fn context_key(&mut self) -> Act {
        if self.modal() { return Act::None; }
        let Some(id) = self.sel.clone() else { return Act::None };
        let r = self.rect_of_event(&id).unwrap_or(self.content);
        self.context_for(Some(Hit::Event(id)), r.x + (r.w / 2.0).min(80.0), r.cy())
    }

    fn context_for(&mut self, forced: Option<Hit>, x: f32, y: f32) -> Act {
        if self.modal() { return Act::None; }
        if self.more_open() {
            if !self.more_contains(x, y) { self.menu_close(); }
            return Act::Redraw;
        }
        // a right click on the preview's card is one on its event
        let on_card = self.preview.as_ref().filter(|p| p.rect.contains(x, y)).map(|p| p.id.clone())
            .or_else(|| self.peek.clone().filter(|_| self.peek_rect.is_some_and(|r| r.contains(x, y))));
        self.close_preview();
        self.unpeek();
        self.menu = None;
        self.ctx = None;
        self.ctx_for = None;
        let target = match (forced, on_card) { (Some(h), _) => Some(h), (None, Some(id)) => Some(Hit::Event(id)), (None, None) => self.hit(x, y) };
        let task_row = matches!(target, Some(Hit::TaskRow(..) | Hit::TaskBox(..)));
        let (items, act): (Vec<MarkedItem<CtxAct>>, Act) = match target {
            Some(Hit::Event(id)) | Some(Hit::Row(id)) | Some(Hit::TaskTick(id)) => {
                self.ctx_for = Some(id.clone());
                (self.event_menu(&id), Act::Redraw)
            }
            Some(Hit::Slot(t)) => (vec![Item::new(CtxAct::New(t, false), "&New event here").icon(icons::PLUS).hint("C").into(),
                Item::new(CtxAct::New(t.date().and_hms_opt(0, 0, 0).unwrap_or(t), true), "New &all-day event").icon(icons::CALENDAR).into()], Act::Redraw),
            Some(Hit::Cell(d)) => (vec![Item::new(CtxAct::New(d.and_hms_opt(9, 0, 0).unwrap_or_default(), false), "&New event").icon(icons::PLUS).hint("C").into(),
                Item::new(CtxAct::New(d.and_hms_opt(0, 0, 0).unwrap_or_default(), true), "New &all-day event").icon(icons::CALENDAR).into()], Act::Redraw),
            // a subscribed calendar in the sidebar (Bulwark calendar-sidebar-panel: Edit, Refresh, Unsubscribe)
            Some(Hit::Cal(i)) => match self.cals.get(i).filter(|c| c.group == Group::Subscribed) {
                Some(c) => (vec![Item::new(CtxAct::SubRefresh(c.id.clone()), "&Refresh now").icon(icons::RELOAD).into(),
                    Item::new(CtxAct::SubEdit(c.id.clone()), "&Edit subscription\u{2026}").icon(icons::EDIT).into(),
                    Item::new(CtxAct::SubRemove(c.id.clone()), "&Unsubscribe\u{2026}").icon(icons::DELETE).sep().danger()], Act::Redraw),
                None => return Act::None,
            },
            // a task row of the Tasks view (Bulwark's task-row menu); its circle as well
            Some(Hit::TaskRow(id, target)) | Some(Hit::TaskBox(id, target)) => {
                self.ctx_for = Some(id.clone());
                (self.task_menu(&id, target), Act::Redraw)
            }
            _ => return Act::None,
        };
        if items.is_empty() { return act; }
        let menu = Menu::new_marked(items, x, y, false).access_keys(true).min_width(220.0);
        // the task menu's "Due date" row opens its own menu: it draws the arrow
        self.ctx = Some(if task_row { menu.submenu_rows([3]) } else { menu });
        act
    }

    /// The rows of an event's menu: open, edit, duplicate; the answer when the user is a guest;
    /// another calendar and a colour; delete (a series asks which ones).
    fn event_menu(&self, id: &str) -> Vec<MarkedItem<CtxAct>> {
        let Some(o) = self.occ(id) else { return vec![] };
        let id = id.to_string();
        let event = o.kind == 0;
        let mine = event && self.writable(&o.calendar);
        let mut v: Vec<MarkedItem<CtxAct>> = vec![Item::new(CtxAct::Open(id.clone()), "&Open").icon(icons::FOLDER_OPEN).into()];
        if !event { return v; }
        if mine { v.push(Item::new(CtxAct::Edit(id.clone()), "&Edit\u{2026}").icon(icons::EDIT).hint("Enter").into()); }
        v.push(Item::new(CtxAct::Duplicate(id.clone()), "D&uplicate\u{2026}").icon(icons::DUPLICATE_LINE).into());
        v.push(Item::new(CtxAct::ExportIcs(id.clone()), "E&xport as .ics").icon(icons::DOWNLOAD).into());
        if let Some(st) = self.rsvp_for_occ(o) {
            for (k, (label, status)) in ANSWERS.iter().enumerate() {
                let mut it = Item::new(CtxAct::Rsvp(id.clone(), status), *label);
                if k == 0 { it = it.sep(); }
                v.push(it.radio(st == *status));
            }
        }
        if mine {
            let others = self.move_targets(&o.calendar);
            v.push(Item::new(CtxAct::EditNote(id.clone()), "&Add a note\u{2026}").icon(icons::PLUS).sep().into());
            v.push(Item::new(CtxAct::MoveMenu(id.clone()), "&Move to calendar\u{2026}").icon(icons::MOVE_TO).enabled(!others.is_empty()).into());
            v.push(Item::new(CtxAct::ColorMenu(id.clone()), "Co&lour\u{2026}").icon(icons::PALETTE).into());
            v.push(Item::new(CtxAct::Delete(id), "&Delete\u{2026}").icon(icons::DELETE).hint("Del").sep().danger());
        }
        v
    }

    /// The calendars an event of `cal` can move to: the other writable ones of its account.
    fn move_targets(&self, cal: &str) -> Vec<&CalInfo> {
        let acc = crate::calendar::split_ns(cal).0;
        self.cals.iter().filter(|c| c.id != cal && c.writable && !c.tasks && c.group != Group::Subscribed && c.id != crate::calendar::BIRTHDAY_CAL && crate::calendar::split_ns(&c.id).0 == acc).collect()
    }

    /// The rows of a task row's menu (Bulwark task-row menu): open, mark it complete or not, a
    /// subtask, the due date and delete. The changes wait for a list that takes them.
    fn task_menu(&self, id: &str, target: TaskTickTarget) -> Vec<MarkedItem<CtxAct>> {
        if !self.tasks.iter().any(|t| t.id == id) { return vec![]; }
        let id = id.to_string();
        let checked = target.progress.as_deref() == Some("completed") || self.task_ticks.contains(&target.occurrence_id(&id));
        let mut v: Vec<MarkedItem<CtxAct>> = vec![
            Item::new(CtxAct::TaskOpen(id.clone()), "&Open").icon(icons::FOLDER_OPEN).hint("Enter").into(),
            Item::new(CtxAct::TaskDone(id.clone(), !checked, target), if checked { "Mark as &not complete" } else { "Mark as &complete" }).icon(icons::CHECK).into(),
            Item::new(CtxAct::TaskSubtask(id.clone()), "&Add subtask\u{2026}").icon(icons::PLUS).into(),
            Item::new(CtxAct::DueMenu(id.clone()), "&Due date\u{2026}").icon(icons::CALENDAR).sep().into(),
        ];
        v.push(Item::new(CtxAct::TaskDelete(id), "&Delete").icon(icons::DELETE).hint("Del").sep().danger());
        v
    }

    fn refresh_task_menu_permissions(&mut self) {
        let Some(menu) = self.ctx.as_ref() else { return };
        let Some(id) = menu.items.iter().find_map(|item| item.id.task_write_id()) else { return };
        let writable = self.task_writable(id);
        let saving = &self.task_ticks_saving;
        if let Some(menu) = self.ctx.as_mut() {
            for item in &mut menu.items {
                if item.id.task_write_id().is_some() {
                    item.enabled = writable && !matches!(&item.id, CtxAct::TaskDone(id, _, target) if saving.contains(&target.occurrence_id(id)));
                }
            }
        }
    }

    /// A row of the right-click menu was chosen.
    pub fn ctx_chose(&mut self, a: CtxAct) -> Act {
        if a.task_write_id().is_some_and(|id| !self.task_writable(id)) {
            return Act::Say("This calendar is read-only.".into());
        }
        let anchor = self.ctx_anchor();
        match a {
            CtxAct::Open(id) => {
                let Some(day) = self.occ(&id).map(|o| o.start.date()) else { return Act::None };
                if self.view != View::Day || self.anchor != day { self.goto(day); self.set_view(View::Day); }
                self.sel = Some(id.clone());
                Act::Seq(vec![Act::Range, Act::Select(id)])
            }
            CtxAct::Edit(id) => Act::Edit(id),
            CtxAct::EditNote(id) => { self.close_preview(); Act::EditNote(id) }
            CtxAct::Duplicate(id) => Act::Duplicate(id),
            CtxAct::ExportIcs(id) => Act::ExportIcs(id),
            CtxAct::Delete(id) => self.ask_delete(id),
            CtxAct::Rsvp(id, st) => self.begin_rsvp(id, st.to_string(), None),
            CtxAct::MoveTo(id, cal) => Act::SetCalendar(id, cal),
            CtxAct::Color(id, color) => {
                if self.occ(&id).is_some_and(|o| o.rid.is_some()) {
                    self.close_preview();
                    self.set_scope(ScopeFor::Color(id, color));
                    Act::Redraw
                } else { Act::SetColor(id, color, 2) }
            }
            CtxAct::New(t, all_day) => Act::New(t, t + self.length(), all_day),
            CtxAct::SubRefresh(id) => Act::SubRefresh(id),
            CtxAct::SubEdit(id) => Act::SubEdit(id),
            CtxAct::SubRemove(id) => { self.confirm_focus = super::confirm::Choice::Cancel; self.open_question(Ask::Unsubscribe(id)); Act::Redraw }
            CtxAct::TaskOpen(id) => self.select_task(Some(id)),
            CtxAct::TaskDone(id, done, target) => {
                let occurrence = target.occurrence_id(&id);
                if self.task_ticks_saving.contains(&occurrence) { Act::Redraw }
                else if self.task_ticks.contains(&occurrence) { Act::UntickTask(occurrence) }
                else if done { Act::CompleteTask { id, target, patch: Default::default(), tab: false } }
                else { Act::TaskDone(id, false) }
            }
            CtxAct::TaskSubtask(id) => {
                let a = self.select_task(Some(id));
                if let Some(tp) = self.task_panel.as_mut() { tp.begin_subtask(); }
                a
            }
            CtxAct::TaskDue(id, d) => {
                let Some(t) = self.tasks.iter().find(|t| t.id == id).cloned() else { return Act::None };
                let mut new = t.form.clone();
                new.due_date = d.map(|day| day.format("%Y-%m-%d").to_string()).unwrap_or_default();
                let patch = crate::cal_extra::task_patch(&t.form, &new, &crate::platform::local_tz());
                if patch.is_empty() { return Act::None; }
                Act::TaskPatch(id, patch)
            }
            CtxAct::TaskDelete(id) => {
                self.confirm_focus = super::confirm::Choice::Cancel;
                self.open_question(Ask::Delete(id));
                Act::Redraw
            }
            CtxAct::DueMenu(id) => {
                let items: Vec<MarkedItem<CtxAct>> = [
                    ("Today", Some(self.today)),
                    ("Tomorrow", Some(self.today + Duration::days(1))),
                    ("Next week", Some(self.today + Duration::days(7))),
                    ("No due date", None),
                ].into_iter().map(|(label, d)| Item::new(CtxAct::TaskDue(id.clone(), d), label).into()).collect();
                self.ctx = Some(Menu::new_marked(items, anchor.0, anchor.1, false).min_width(200.0));
                Act::Redraw
            }
            CtxAct::MoveMenu(id) => {
                let Some(cal) = self.occ(&id).map(|o| o.calendar.clone()) else { return Act::None };
                let items: Vec<MarkedItem<CtxAct>> = self.move_targets(&cal).into_iter()
                    .map(|c| Item::new(CtxAct::MoveTo(id.clone(), c.id.clone()), c.name.clone()).two_line("").lead(Lead::Round { text: String::new(), fill: c.color })).collect();
                self.ctx = Some(Menu::new_marked(items, anchor.0, anchor.1, false).min_width(220.0));
                Act::Redraw
            }
            CtxAct::ColorMenu(id) => {
                let Some(o) = self.occ(&id).cloned() else { return Act::None };
                let own = self.ev_colors.get(&o.id).copied();
                let cal = self.color_for(&o.calendar);
                let mut items: Vec<MarkedItem<CtxAct>> = vec![Item::new(CtxAct::Color(id.clone(), None), "Calendar colour").two_line(self.cals.iter().find(|c| c.id == o.calendar).map(|c| c.name.clone()).unwrap_or_default()).lead(Lead::Round { text: String::new(), fill: cal })];
                for (name, hex) in EVENT_COLORS {
                    let fill = crate::calendar::hex_color(hex).map(rgb_of).unwrap_or(cal);
                    let label = if own == Some(fill) { format!("{name} (now)") } else { name.to_string() };
                    items.push(Item::new(CtxAct::Color(id.clone(), Some(hex.to_string())), label).two_line("").lead(Lead::Round { text: String::new(), fill }));
                }
                self.ctx = Some(Menu::new_marked(items, anchor.0, anchor.1, false).min_width(220.0));
                Act::Redraw
            }
        }
    }

    /// Where the open right-click menu hangs (a second menu opens in its place).
    fn ctx_anchor(&self) -> (f32, f32) { self.ctx.as_ref().map(|m| { let r = m.rect(); (r.x, r.y) }).unwrap_or((self.win.cx(), self.win.cy())) }

    /// The right-click menu's rows (labels, for the automation channel and tests).
    pub fn ctx_labels(&self) -> Vec<String> { self.ctx.as_ref().map(|m| m.items.iter().map(|i| i.label.replace('&', "")).collect()).unwrap_or_default() }

    /// Chooses the row of the open right-click menu whose label starts with `label`.
    pub fn ctx_pick(&mut self, label: &str) -> Option<Act> {
        self.refresh_task_menu_permissions();
        let m = self.ctx.as_ref()?;
        let want = label.to_lowercase();
        let i = m.items.iter().position(|it| it.enabled && it.label.replace('&', "").to_lowercase().starts_with(&want))?;
        let a = m.items[i].id.clone();
        self.ctx = None;
        Some(self.ctx_chose(a))
    }

    pub fn close_ctx(&mut self) { self.ctx = None; }

    // ---------------- queries for the automation channel and tests ----------------

    pub fn rect_of_event(&self, id: &str) -> Option<Rect> {
        self.hits.iter().find(|(h, _)| matches!(h, Hit::Event(i) | Hit::Row(i) if i == id)).map(|(_, r)| *r)
    }

    /// The pointer press and release of a drawn event's centre, as a click would do.
    pub fn click_event(&mut self, id: &str, clicks: u8) -> Act {
        let Some(r) = self.rect_of_event(id) else { return Act::None };
        let a = self.press(r.cx(), r.cy(), clicks);
        let b = self.release(r.cx(), r.cy());
        if matches!(a, Act::Edit(_)) { a } else if matches!(b, Act::None | Act::Redraw) { a } else { b }
    }

    pub fn has_ask(&self) -> bool { self.ask.is_some() }
    pub(crate) fn has_scope_question(&self) -> bool { matches!(self.ask, Some(Ask::Scope(_) | Ask::SaveScope)) }
    pub fn has_ask_pub(&self) -> bool { self.ask.is_some() }

    pub fn state_json(&self) -> serde_json::Value {
        let (from, to) = self.range();
        serde_json::json!({
            "view": self.view.name(), "anchor": self.anchor.to_string(), "title": self.title(), "range": [from.to_string(), to.to_string()],
            "occurrences": self.occs.len(), "recurrence_limited": self.recurrence_limited, "visible": self.visible().len(), "selected": self.sel,
            "calendars": self.cals.iter().map(|c| serde_json::json!({"id": c.id, "name": c.name, "shown": c.shown, "writable": c.writable})).collect::<Vec<_>>(),
            "tasks": self.tasks.len(), "tasks_enabled": self.tasks_enabled, "task_focus": self.task_focus,
            "ask": self.ask.is_some(), "following_refusal": self.following_refusal.filter(|_| self.ask.is_some()),
            "split_review": !self.split_review.is_empty(), "split_notices": self.split_review.iter()
                .map(|split| serde_json::json!({"title":split.title, "cutoff":split.cutoff, "can_finish":split.can_finish})).collect::<Vec<_>>(),
            "split_preview": match &self.ask { Some(Ask::FinishSplit { summary, .. }) => Some(summary), _ => None }, "editor": self.editor.is_some(), "editor_form": self.editor.as_ref().map(|e| e.summary()), "note": self.note, "busy": self.busy,
            "hours": [self.grid_hours().0, self.grid_hours().1], "all_hours": self.all_hours, "days": self.grid_days().iter().map(|d| d.to_string()).collect::<Vec<_>>(),
            "tinted": self.tinted, "month_style": self.month_style, "free_scroll": self.free_scroll, "hover_delay": self.hover_delay, "peek": self.peek,
            "preview": self.preview.as_ref().map(|p| &p.id),
            "scroll": self.scroll,
        })
    }
}

/// The screen's single-line fields, for the pointer's editing (`ui::textin`): the editor's, the
/// task panel's, the task field and the answer's note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey { Ed(ced::TextKey), Panel(super::task_panel::TextKey), Task, Rsvp, Dlg(u8) }

impl Page {
    /// The task panel when it is the Tasks view's and nothing is asked over it.
    fn panel_shown(&self) -> bool { self.ask.is_none() && self.editor.is_none() && self.view == View::Tasks && self.task_panel.is_some() }
}

impl Fields for Page {
    type Key = TextKey;

    fn text_at(&self, x: f32, y: f32) -> Option<TextKey> {
        if self.ask.is_some() { return None; }
        if let Some(g) = self.dlg.as_ref() { return g.text_at(x, y).map(TextKey::Dlg); }
        if let Some(ed) = self.editor.as_ref() { return ed.text_at(x, y).map(TextKey::Ed); }
        // the right-click menu and a dropdown close on a press, and take it
        if self.ctx.is_some() || self.menu.is_some() { return None; }
        if self.panel_shown() {
            let tp = self.task_panel.as_ref().unwrap();
            if tp.contains(x, y) { return tp.text_at(x, y).map(TextKey::Panel); }
        }
        match self.hit(x, y) {
            Some(Hit::TaskAdd) if self.view == View::Tasks => Some(TextKey::Task),
            Some(Hit::RsvpNote) if self.details.is_some() => Some(TextKey::Rsvp),
            _ => None,
        }
    }

    fn text_focus(&self) -> Option<TextKey> {
        if let Some(g) = self.dlg.as_ref() { return if self.ask.is_none() { g.text_focus().map(TextKey::Dlg) } else { None }; }
        if let Some(ed) = self.editor.as_ref() { return if self.ask.is_none() { ed.text_focus().map(TextKey::Ed) } else { None }; }
        if self.panel_shown() {
            if let Some(k) = self.task_panel.as_ref().and_then(|t| t.text_focus()) { return Some(TextKey::Panel(k)); }
        }
        if self.task_focus && self.view == View::Tasks { return Some(TextKey::Task); }
        if self.rsvp_focus && self.details.is_some() { return Some(TextKey::Rsvp); }
        None
    }

    fn text_slots(&mut self) -> Vec<Slot<'_, TextKey>> {
        let at = |h: Hit| self.hits.iter().rev().find(|(k, _)| *k == h).map(|(_, r)| *r).unwrap_or_default();
        let (task_r, rsvp_r) = (at(Hit::TaskAdd), at(Hit::RsvpNote));
        let mut v: Vec<Slot<'_, TextKey>> = vec![];
        if let Some(ed) = self.editor.as_mut() {
            v.extend(ed.text_slots().into_iter().map(|s| Slot { key: TextKey::Ed(s.key), field: s.field, input: s.input, r: s.r }));
        }
        if let Some(g) = self.dlg.as_mut() {
            v.extend(g.text_slots().into_iter().map(|(k, s)| Slot { key: TextKey::Dlg(k), field: s.field, input: s.input, r: s.r }));
        }
        if let Some(tp) = self.task_panel.as_mut() {
            v.extend(tp.text_slots().into_iter().map(|s| Slot { key: TextKey::Panel(s.key), field: s.field, input: s.input, r: s.r }));
        }
        if self.view == View::Tasks {
            v.push(Slot { key: TextKey::Task, field: textin::Field::Framed(&mut self.task_field), input: &mut self.task_in, r: task_r });
        }
        v.push(Slot { key: TextKey::Rsvp, field: textin::Field::Framed(&mut self.rsvp_note), input: &mut self.rsvp_in, r: rsvp_r });
        v
    }

    fn text_edited(&mut self, k: TextKey) {
        match k {
            TextKey::Ed(k) => if let Some(ed) = self.editor.as_mut() { ed.text_edited(k) },
            TextKey::Panel(k) => if let Some(tp) = self.task_panel.as_mut() { tp.text_edited(k) },
            TextKey::Task | TextKey::Rsvp => {}
            TextKey::Dlg(k) => if let Some(g) = self.dlg.as_mut() { g.focus_text(k) },
        }
    }

    fn text_menu_open(&self) -> bool {
        (self.view == View::Tasks && self.task_in.menu_open()) || self.rsvp_in.menu_open()
            || self.dlg.as_ref().is_some_and(|g| g.text_menu_open())
            || self.editor.as_ref().is_some_and(|e| e.text_menu_open())
            || self.task_panel.as_ref().is_some_and(|t| t.text_menu_open())
    }
}

/// The "which events" question as a dialog of the builder: a line and `n` answer rows of its
/// own, and Cancel alone (Escape and Enter answer it).
pub(super) fn scope_dialog(title: &str, n: usize) -> super::dialog::Dialog {
    super::dialog::Dialog::new(title, "").content(28.0 + n as f32 * 36.0).button(super::dialog::Role::Cancel, "Cancel")
}

#[cfg(test)]
mod tests {
    #[test]
    fn overflowed_calendar_view_is_selectable_by_keyboard() {
        use super::*;
        let day = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        let mut page = Page::new(day, day.and_hms_opt(9, 0, 0).unwrap());
        page.toolbar_hidden = vec![
            ("Previous period".into(), MenuAct::Prev),
            ("Month view".into(), MenuAct::View(View::Month)),
        ];
        page.open_more();
        page.key(&KeyName::Down, Mods::default(), None);
        assert!(matches!(page.key(&KeyName::Enter, Mods::default(), None), Act::Range));
        assert_eq!(page.view, View::Month);
        assert!(page.menu.is_none());
    }
    use super::*;

    #[test]
    fn compact_more_keeps_url_import_and_omits_disabled_tasks() {
        let mut page = page();
        page.tasks_enabled = false;
        page.toolbar_hidden = vec![
            ("Month view".into(), MenuAct::View(View::Month)),
            ("Tasks".into(), MenuAct::View(View::Tasks)),
        ];
        page.open_more();
        let items = &page.menu.as_ref().unwrap().items;
        assert_eq!(items[0].1, MenuAct::View(View::Month));
        assert!(!items.iter().any(|(_, action)| *action == MenuAct::View(View::Tasks)));
        let url = items.iter().position(|(_, action)| *action == MenuAct::ImportUrl).unwrap();
        assert!(matches!(page.choose_more(url), Act::Redraw));
        assert!(matches!(page.dlg.as_ref().map(|d| &d.d), Some(super::super::cal_dialogs::Dialog::Url(_))));
    }

    #[test]
    fn a_hover_in_the_calendar_draws_the_controls_it_moves_between_and_a_dialog_the_window() {
        let _prefs = crate::settings::CacheScope::new();
        use crate::ui::fx::Redraw;
        let mut page = page();
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let cols = crate::ui::metrics::Colours::new(false);
        page.draw(&mut painter, &cols, Rect::new(60.0, 40.0, 240.0, 760.0), Rect::new(300.0, 40.0, 980.0, 760.0), Rect::new(0.0, 0.0, 1280.0, 800.0), &Metrics::DEFAULT, true);
        let today = page.hits.iter().find(|(h, _)| *h == Hit::Today).map(|x| x.1).expect("the Today button");
        let new = page.hits.iter().find(|(h, _)| *h == Hit::New).map(|x| x.1).expect("the New button");
        let _ = page.pointer_move_redraw(today.cx(), today.cy());
        let Redraw::Rect(r) = page.pointer_move_redraw(new.cx(), new.cy()) else { panic!("the two buttons") };
        assert!(r.x <= today.x.min(new.x) && r.right() >= today.right().max(new.right()));
        assert!(r.w * r.h < 0.5 * 1280.0 * 800.0, "{r:?}");
        // leaving every control and moving again over a plain slot: nothing to draw
        assert_eq!(page.pointer_move_redraw(new.cx() + 1.0, new.cy()), Redraw::Nothing);
        // the preview card: its zone is a strip beside the event, not the window
        let event = page.hits.iter().find_map(|(h, r)| match h { Hit::Event(id) if r.w < 400.0 => Some((id.clone(), *r)), _ => None });
        if let Some((id, anchor)) = event {
            page.peek_anchor = Some(anchor);
            let zone = page.peek_zone().expect("a zone beside a block");
            assert!(zone.w * zone.h < 0.2 * 1280.0 * 800.0, "{zone:?}");
            page.peek = Some(id);
            assert!(matches!(page.peek_redraw(None), Redraw::Rect(r) if r == zone));
        }
        // The question owns hover, leaving the underlying controls untouched.
        page.ask = Some(Ask::SaveScope);
        page.draw(&mut painter, &cols, Rect::new(60.0, 40.0, 240.0, 760.0), Rect::new(300.0, 40.0, 980.0, 760.0), Rect::new(0.0, 0.0, 1280.0, 800.0), &Metrics::DEFAULT, true);
        let _ = page.pointer_move_redraw(today.cx(), today.cy());
        assert_eq!(page.pointer_move_redraw(new.cx(), new.cy()), Redraw::Nothing);
        let answer = page.hits.iter().find(|(h, _)| *h == Hit::ScopeOpt(0)).unwrap().1;
        assert_eq!(page.pointer_move_redraw(answer.cx(), answer.cy()), Redraw::Whole);
    }

    fn page() -> Page {
        let today = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        Page::new(today, today.and_hms_opt(11, 42, 0).unwrap())
    }

    #[test]
    fn split_review_buttons_act_on_their_own_journal() {
        let mut page = page();
        let first = Rect::new(100.0, 100.0, 100.0, 26.0);
        let second = Rect::new(100.0, 140.0, 100.0, 26.0);
        page.hits = vec![(Hit::KeepOriginalSplit("first".into()), first), (Hit::KeepOriginalSplit("second".into()), second)];
        page.press(second.cx(), second.cy(), 1);
        assert!(matches!(page.release(second.cx(), second.cy()), Act::KeepOriginalSplit(uid) if uid == "second"));
        page.press(first.cx(), first.cy(), 1);
        assert!(matches!(page.release(first.cx(), first.cy()), Act::KeepOriginalSplit(uid) if uid == "first"));
    }

    #[test]
    fn the_ranges_follow_the_view() {
        let mut p = page();
        p.view = View::Week;
        assert_eq!(p.range(), (NaiveDate::from_ymd_opt(2026, 11, 23).unwrap(), NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()));
        assert_eq!(p.title(), "23\u{2013}29 November 2026");
        p.view = View::Month;
        let (f, t) = p.range();
        assert_eq!((f, t - f), (NaiveDate::from_ymd_opt(2026, 10, 26).unwrap(), Duration::days(42)));
        p.view = View::Day;
        assert_eq!(p.title(), "Wednesday 25 November 2026");
        p.fmt = DateFmt::new(crate::cal_fmt::Region::Us, false);
        assert_eq!(p.title(), "Wednesday, November 25, 2026");
        p.fmt = DateFmt::default();
        p.first_dow = 0;
        p.view = View::Week;
        assert_eq!(p.range().0, NaiveDate::from_ymd_opt(2026, 11, 22).unwrap());
    }

    #[test]
    fn previous_and_next_step_by_the_view() {
        let mut p = page();
        p.view = View::Month;
        p.nav("next");
        assert_eq!(p.anchor, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        p.nav("prev");
        p.nav("prev");
        assert_eq!(p.anchor, NaiveDate::from_ymd_opt(2026, 10, 1).unwrap());
        p.set_view(View::Week);
        p.nav("today");
        p.nav("next");
        assert_eq!(p.anchor, NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
        assert_eq!(p.mini, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
    }

    #[test]
    fn a_hidden_calendar_leaves_the_views() {
        let mut p = page();
        p.cals = vec![
            CalInfo { id: "a".into(), name: "A".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false },
            CalInfo { id: "b".into(), name: "B".into(), color: [4, 5, 6], shown: true, writable: false, group: Group::Mine, tasks: false },
        ];
        let o = |id: &str, cal: &str| Occ { id: id.into(), base: id.into(), rid: None, title: id.into(), start: p.now, end: p.now + Duration::hours(1), all_day: false, calendar: cal.into(), location: "".into(), kind: 0, done: false };
        p.occs = vec![o("1", "a"), o("2", "b")];
        assert_eq!(p.visible().len(), 2);
        assert!(matches!(p.toggle_cal(1), Act::Shown(id, false) if id == "b"));
        assert_eq!(p.visible().len(), 1);
        assert!(!p.writable("b") && p.writable("a"));
    }

    #[test]
    fn a_bonus_occurrence_has_two_working_options_and_a_disabled_following_tooltip() {
        let mut p = page();
        let rid = "2026-11-25T09:00:00";
        let id = format!("series|{rid}");
        p.split_masters.insert("series".into(), serde_json::json!({"start":"2026-11-23T09:00:00",
            "recurrenceRule":{"frequency":"weekly"},"recurrenceOverrides":{rid:{}}}));
        let from = crate::recurrence::parse_local(rid).unwrap();
        p.set_scope(ScopeFor::Move(id.clone(), from, false));
        drawn(&mut p);
        let rect = p.hits.iter().find(|(hit, _)| *hit == Hit::ScopeOpt(1)).unwrap().1;
        assert_eq!(p.tip_at(rect.cx(), rect.cy()).unwrap().1, "This occurrence is outside the main repeat rule.");
        p.press(rect.cx(), rect.cy(), 1);
        assert!(matches!(p.release(rect.cx(), rect.cy()), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Char('2'), Mods::default(), None), Act::Redraw));
        assert!(p.has_ask());
        assert!(matches!(p.key(&KeyName::Char('1'), Mods::default(), None), Act::Move(_, _, _, 0)));
        p.set_scope(ScopeFor::Move(id, from, false));
        assert!(matches!(p.key(&KeyName::Char('3'), Mods::default(), None), Act::Move(_, _, _, 2)));
    }

    #[test]
    fn a_series_asks_which_occurrences_before_a_delete_or_a_move() {
        let mut p = page();
        p.cals = vec![CalInfo { id: "a".into(), name: "A".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
        let mk = |id: &str, rid: Option<&str>| Occ { id: id.into(), base: "e".into(), rid: rid.map(String::from), title: "T".into(), start: p.now, end: p.now + Duration::hours(1), all_day: false, calendar: "a".into(), location: "".into(), kind: 0, done: false };
        p.occs = vec![mk("e", None), mk("s|2026-11-25T11:42:00", Some("2026-11-25T11:42:00"))];
        // A plain event defaults to Cancel. Moving to Delete confirms the one event.
        assert!(matches!(p.ask_delete("e".into()), Act::Redraw));
        assert!(p.has_ask());
        assert!(matches!(p.key(&KeyName::Enter, Mods::default(), None), Act::Redraw));
        assert!(!p.has_ask());
        assert!(matches!(p.ask_delete("e".into()), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Right, Mods::default(), None), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Enter, Mods::default(), None), Act::Delete(id, 2) if id == "e"));
        // a series: three answers
        assert!(matches!(p.ask_delete("s|2026-11-25T11:42:00".into()), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Char('2'), Mods::default(), None), Act::Delete(_, 1)));
        let to = p.now + Duration::days(1);
        assert!(matches!(p.ask_move("s|2026-11-25T11:42:00".into(), to, false), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Char('1'), Mods::default(), None), Act::Move(_, t, false, 0) if t == to));
        assert!(matches!(p.ask_move("e".into(), to, false), Act::Move(_, _, false, 2)));
        // read-only calendars do not delete
        p.cals[0].writable = false;
        assert!(matches!(p.ask_delete("e".into()), Act::Say(_)));
    }

    #[test]
    fn keys_navigate() {
        let mut p = page();
        assert!(matches!(p.key(&KeyName::Char('m'), Mods::default(), None), Act::Range));
        assert_eq!(p.view, View::Month);
        assert!(matches!(p.key(&KeyName::Char('j'), Mods::default(), None), Act::Range));
        assert_eq!(p.anchor.month(), 12);
        assert!(matches!(p.key(&KeyName::Char('c'), Mods::default(), None), Act::New(..)));
        assert!(matches!(p.key(&KeyName::Char('x'), Mods::default(), None), Act::Unused));
    }

    #[test]
    fn a_drop_lands_on_the_quarter_hour_of_the_column() {
        let body = Rect::new(0.0, 100.0, 800.0, 500.0);
        let day = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
        let cols = vec![(day, Rect::new(56.0, 100.0, 100.0, 500.0))];
        let d = Drag { id: "e".into(), start: day.and_hms_opt(9, 0, 0).unwrap(), dur: Duration::hours(1), all_day: false, grab_dy: 0.0, from: (0.0, 0.0), moved: true, to: None };
        // 10:07 at the pointer with the grid scrolled to 07:00: (y - 100 + 336) / 48 h
        let y = 100.0 + 3.0 * HOUR + 3.5 * 4.0 - FIRST_HOUR as f32 * HOUR + FIRST_HOUR as f32 * HOUR;
        let geo = |scroll: f32| Geo { body, scroll, hour_h: HOUR, hours: (0, 24), top: body.y };
        let t = Page::drop_at(&View::Week, &cols, geo(FIRST_HOUR as f32 * HOUR), &d, 80.0, y).unwrap();
        assert_eq!(t.date(), day);
        assert_eq!(t.minute() % 15, 0);
        assert!(Page::drop_at(&View::Week, &cols, geo(0.0), &d, 20.0, y).is_none(), "off the columns");
        // limited hours 08-20 in 50 px rows: the grid's top is 08:00, and a drop stays inside them
        let lim = Geo { body, scroll: 0.0, hour_h: 50.0, hours: (8, 20), top: body.y };
        assert_eq!(Page::drop_at(&View::Week, &cols, lim, &d, 80.0, 100.0 + 2.0 * 50.0).unwrap(), day.and_hms_opt(10, 0, 0).unwrap());
        assert_eq!(Page::drop_at(&View::Week, &cols, lim, &d, 80.0, 99.0 + 40.0 * 50.0).unwrap(), day.and_hms_opt(19, 45, 0).unwrap());
    }

    #[test]
    fn a_timed_drop_on_the_all_day_strip_keeps_its_time() {
        let body = Rect::new(0.0, 100.0, 800.0, 500.0);
        let day = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
        let cols = vec![(day, Rect::new(56.0, 100.0, 100.0, 500.0))];
        let d = Drag { id: "e".into(), start: day.and_hms_opt(9, 30, 0).unwrap(), dur: Duration::hours(1), all_day: false, grab_dy: 0.0, from: (0.0, 0.0), moved: true, to: None };
        let t = Page::drop_at(&View::Week, &cols, Geo { body, scroll: 0.0, hour_h: HOUR, hours: (0, 24), top: body.y }, &d, 80.0, 90.0).unwrap();
        assert_eq!(t, day.and_hms_opt(9, 30, 0).unwrap());
    }

    fn with_event(rsvp: Option<&str>) -> Page {
        let mut p = page();
        let cal = |id: &str, g: Group, w: bool| CalInfo { id: id.into(), name: id.to_uppercase(), color: [1, 2, 3], shown: true, writable: w, group: g, tasks: false };
        p.cals = vec![cal("a", Group::Mine, true), cal("b", Group::Mine, true), cal("s", Group::Subscribed, false)];
        p.occs = vec![Occ { id: "e".into(), base: "e".into(), rid: None, title: "Q3".into(), start: p.now, end: p.now + Duration::hours(1), all_day: false, calendar: "a".into(), location: "".into(), kind: 0, done: false }];
        if let Some(st) = rsvp { p.rsvp_of.insert("e".into(), st.into()); }
        p.sel = Some("e".into());
        p.details = Some(Details { id: "e".into(), rsvp: rsvp.map(String::from), ..Default::default() });
        p
    }

    #[test]
    fn pr41_a_confirmation_blocks_underlying_calendar_hits() {
        let mut p = with_event(None);
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(9, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        p.ask_delete("e".into());
        drawn(&mut p);
        let event = p.rect_of_event("e").unwrap();
        assert!(!matches!(p.press(event.cx(), event.cy(), 2), Act::Edit(_)));
        p.release(event.cx(), event.cy());
        assert!(p.has_ask() && p.preview.is_none());
    }

    #[test]
    fn pr41_cancel_delete_keeps_the_editors_dirty_draft() {
        let mut p = with_event(None);
        let event = serde_json::json!({"id":"e", "title":"Old", "start":"2026-12-12T09:00:00", "calendarIds":{"a":true}});
        let mut ed = Editor::edit(event, "e".into(), None, &[], vec![]);
        ed.set_title("Draft");
        p.editor = Some(ed);
        drawn(&mut p);
        let r = p.editor.as_ref().unwrap().summary();
        assert_eq!(r["title"], "Draft");
        p.editor.as_mut().unwrap().request_delete();
        p.editor_act(Act::Redraw);
        p.key(&KeyName::Escape, Mods::default(), None);
        assert_eq!(p.editor.as_ref().unwrap().form().title, "Draft");
    }

    #[test]
    fn pr41_colour_menu_asks_which_occurrences_to_recolour() {
        let mut p = with_event(None);
        p.occs[0].rid = Some("2026-12-12T09:00:00".into());
        let a = p.ctx_chose(CtxAct::Color("e".into(), Some("#123456".into())));
        assert!(matches!(a, Act::Redraw) && p.has_ask());
    }

    #[test]
    fn pr41_moving_horizontally_on_a_resize_edge_does_not_open_a_preview() {
        let mut p = with_event(None);
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(9, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        drawn(&mut p);
        let r = p.hits.iter().find(|(h, _)| matches!(h, Hit::Resize(id, _) if id == "e")).unwrap().1;
        p.press(r.cx(), r.cy(), 1);
        assert!(p.resize.is_some());
        p.pointer_move(r.cx() + 20.0, r.cy());
        p.release(r.cx() + 20.0, r.cy());
        assert!(p.preview.is_none());
    }

    #[test]
    fn rereview_horizontal_edge_motion_does_not_resize_a_short_event() {
        let mut p = with_event(None);
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(9, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::minutes(10);
        drawn(&mut p);
        let edge = p.hits.iter().find(|(h, _)| *h == Hit::Resize("e".into(), false)).unwrap().1;
        p.press(edge.cx(), edge.cy(), 1);
        p.pointer_move(edge.cx() + 20.0, edge.cy());
        assert!(matches!(p.release(edge.cx() + 20.0, edge.cy()), Act::Redraw));
        assert!(p.preview.is_none());
    }

    #[test]
    fn rereview_a_confirmation_cancels_drags_and_resizes_before_the_next_release() {
        for resizing in [false, true] {
            let mut p = with_event(None);
            p.set_view(View::Week);
            p.occs[0].start = p.today.and_hms_opt(9, 0, 0).unwrap();
            p.occs[0].end = p.occs[0].start + Duration::hours(1);
            drawn(&mut p);
            let r = if resizing { p.hits.iter().find(|(h, _)| *h == Hit::Resize("e".into(), false)).unwrap().1 }
                else { p.rect_of_event("e").unwrap() };
            let (x, y) = (r.cx(), r.cy());
            p.press(x, y, 1);
            p.pointer_move(x, y + p.hour_h);
            assert!(matches!(p.key(&KeyName::Delete, Mods::default(), None), Act::Redraw) && p.has_ask());
            p.key(&KeyName::Escape, Mods::default(), None);
            let result = p.release(x, y + p.hour_h);
            assert!(!matches!(result, Act::Move(..) | Act::Resize(..)), "{result:?}");
            assert!(!p.has_ask());
        }
    }

    #[test]
    fn rereview_confirmed_delete_keeps_the_editor_until_the_write_succeeds() {
        let mut p = with_event(None);
        let event = serde_json::json!({"id":"e", "title":"Old", "start":"2026-12-12T09:00:00", "calendarIds":{"a":true}});
        let mut ed = Editor::edit(event, "e".into(), None, &[], vec![]);
        ed.set_title("Draft");
        p.editor = Some(ed);
        drawn(&mut p);
        let r = p.editor.as_ref().unwrap().delete_rect();
        p.press(r.cx(), r.cy(), 1);
        p.release(r.cx(), r.cy());
        assert!(p.has_ask());
        drawn(&mut p);
        let r = p.hits.iter().find(|(hit, _)| *hit == Hit::ConfirmYes).unwrap().1;
        p.press(r.cx(), r.cy(), 1);
        assert!(matches!(p.release(r.cx(), r.cy()), Act::Delete(id, 2) if id == "e"));
        assert_eq!(p.editor.as_ref().map(|ed| ed.form().title), Some("Draft".into()));
        assert!(p.editor.as_ref().unwrap().busy);
        p.editor_delete_done("e", &Err("Server refused deletion".into()));
        let ed = p.editor.as_ref().unwrap();
        assert_eq!(ed.form().title, "Draft");
        assert_eq!(ed.error.as_deref(), Some("Server refused deletion"));
        assert!(!ed.busy);
        drawn(&mut p);
        let r = p.editor.as_ref().unwrap().delete_rect();
        p.press(r.cx(), r.cy(), 1);
        p.release(r.cx(), r.cy());
        drawn(&mut p);
        let r = p.hits.iter().find(|(hit, _)| *hit == Hit::ConfirmYes).unwrap().1;
        p.press(r.cx(), r.cy(), 1);
        assert!(matches!(p.release(r.cx(), r.cy()), Act::Delete(id, 2) if id == "e"));
        p.editor_delete_done("e", &Ok(()));
        assert!(p.editor.is_none());
    }

    #[test]
    fn clicking_an_event_opens_a_persistent_preview_and_double_click_edits_it() {
        let mut p = with_event(None);
        p.hover_delay = -1;
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(3);
        drawn(&mut p);
        let event = p.rect_of_event("e").unwrap();
        assert!(matches!(p.press(event.cx(), event.cy(), 1), Act::Select(ref id) if id == "e"));
        assert!(p.preview.is_none(), "a press can still become a drag");
        p.release(event.cx(), event.cy());
        drawn(&mut p);
        let card = p.preview.as_ref().unwrap().rect;
        assert!(!overlaps(card, event));
        assert_eq!(p.hit(card.cx(), card.cy()), Some(Hit::Preview(None)));
        p.pointer_move(2.0, 2.0);
        p.leave();
        assert!(p.preview.is_some());
        assert!(matches!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw));
        assert!(p.preview.is_none());
        assert_eq!(p.sel.as_deref(), Some("e"));

        p.click_event("e", 1);
        drawn(&mut p);
        assert!(matches!(p.click_event("e", 2), Act::Edit(ref id) if id == "e"));
        assert!(p.preview.is_none());
    }

    #[test]
    fn preview_controls_take_the_click_ahead_of_the_calendar_grid() {
        let mut p = with_event(None);
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        let click = |p: &mut Page, action| {
            let r = p.hits.iter().find(|(hit, _)| *hit == Hit::Preview(Some(action))).unwrap().1;
            p.press(r.cx(), r.cy(), 1);
            p.release(r.cx(), r.cy())
        };
        drawn(&mut p);
        p.click_event("e", 1);
        drawn(&mut p);
        assert!(matches!(click(&mut p, PreviewAction::More), Act::Redraw));
        assert!(p.ctx_open());
        assert!(matches!(p.ctx_pick("Add a note…"), Some(Act::EditNote(id)) if id == "e"));
        assert!(p.preview.is_none());

        p.click_event("e", 1);
        drawn(&mut p);
        assert!(matches!(click(&mut p, PreviewAction::Duplicate), Act::Duplicate(id) if id == "e"));
        assert!(p.preview.is_none());

        p.click_event("e", 1);
        drawn(&mut p);
        p.press(5.0, 5.0, 1);
        assert!(p.preview.is_none());
        p.click_event("e", 1);
        drawn(&mut p);
        assert!(matches!(click(&mut p, PreviewAction::Edit), Act::Edit(id) if id == "e"));
        p.click_event("e", 1);
        drawn(&mut p);
        assert!(matches!(click(&mut p, PreviewAction::Delete), Act::Redraw));
        assert!(p.has_ask());
    }

    #[test]
    fn preview_placement_stays_in_the_viewport_and_flips_at_its_edges() {
        let bounds = Rect::new(260.0, 40.0, 940.0, 750.0);
        let right = Rect::new(1070.0, 740.0, 120.0, 40.0);
        let r = preview_rect(bounds, right, 360.0, 180.0);
        assert!(r.right() < right.x && r.bottom() <= bounds.bottom());
        let agenda = Rect::new(268.0, 200.0, 924.0, 52.0);
        let r = preview_rect(bounds, agenda, 360.0, 180.0);
        assert!(r.y > agenda.bottom() && r.bottom() <= bounds.bottom());
    }

    #[test]
    fn tasks_is_a_view_of_the_switcher_with_its_own_key() {
        let mut p = page();
        assert_eq!(SEGMENTS.len(), VIEWS.len());
        assert!(VIEWS.iter().enumerate().all(|(i, v)| *v as usize == i && v.name().eq_ignore_ascii_case(SEGMENTS[i])));
        assert!(matches!(p.key(&KeyName::Char('l'), Mods::default(), None), Act::Range));
        assert_eq!(p.view, View::Tasks);
        // the head keeps its switcher in Tasks: d goes back
        assert!(matches!(p.key(&KeyName::Char('d'), Mods::default(), None), Act::Range));
        assert_eq!(p.view, View::Day);
    }

    #[test]
    fn a_tasks_preference_refresh_flushes_focused_notes_and_reopens_a_refused_draft() {
        let mut page = page();
        let mut preferences = prefs();
        preferences.tasks = true;
        page.apply_prefs(&preferences, false);
        page.set_view(View::Tasks);
        let mut item = TaskItem { id: "task".into(), ..Default::default() };
        item.form.title = "A task".into();
        item.form.notes = "Server notes".into();
        page.tasks.push(item.clone());
        page.select_task(Some("task".into()));
        let panel = page.task_panel.as_mut().unwrap();
        panel.focus_notes();
        panel.set_notes("Unsaved text");

        preferences.tasks = false;
        let Act::TaskPatch(id, patch) = page.apply_prefs(&preferences, false) else { panic!("expected a write") };
        assert_eq!(patch["description"], "Unsaved text");
        assert!(page.task_panel.is_none() && !page.tasks_enabled);
        let first = page.note_submitted(&id, "Unsaved text", "Server notes");
        assert_eq!(page.task_notes.borrow_mut().finish(&id, first, None).as_deref(), Some("Server notes"));
        assert_eq!(page.task_notes.borrow().drafts[&id].text, "Unsaved text");

        preferences.tasks = true;
        page.apply_prefs(&preferences, false);
        page.tasks.push(item);
        page.select_task(Some(id.clone()));
        assert_eq!(page.panel_summary().unwrap()["notes"], "Unsaved text");
        assert_eq!(page.panel_summary().unwrap()["notes_retry"], true);
        let Act::TaskPatch(_, retry) = page.retry_note() else { panic!("expected the retained note to be retried") };
        assert_eq!(retry["description"], "Unsaved text");
        let second = page.note_submitted(&id, "Unsaved text", "Server notes");
        page.task_notes.borrow_mut().finish(&id, first, Some("Unsaved text"));
        assert!(page.task_notes.borrow().drafts.contains_key(&id));
        page.task_notes.borrow_mut().finish(&id, second, Some("Unsaved text"));
        assert!(!page.task_notes.borrow().drafts.contains_key(&id));
    }

    #[test]
    fn turning_off_tasks_removes_the_controls_and_returns_keyboard_focus_to_the_calendar() {
        let mut p = page();
        let mut prefs = prefs();
        prefs.view_mode = "week".into();
        prefs.tasks = true;
        p.apply_prefs(&prefs, false);
        let anchor = p.anchor;
        p.begin_task();
        drawn(&mut p);
        assert_eq!(p.view, View::Tasks);
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Seg(4)));
        assert_eq!(p.text_focus(), Some(TextKey::Task));

        prefs.tasks = false;
        p.apply_prefs(&prefs, false);
        drawn(&mut p);
        assert_eq!(p.view, View::Week);
        assert_eq!(p.anchor, anchor);
        assert_eq!(p.text_focus(), None);
        assert!(!p.wants_text());
        assert!(p.hits.iter().all(|(h, _)| !matches!(h, Hit::Seg(4) | Hit::TaskAdd | Hit::TaskList(_))));
        let l = KeyName::Char('l');
        assert!(matches!(p.key(&l, Mods::default(), None), Act::Unused));
        p.begin_task();
        assert_eq!(p.view, View::Week);
        assert!(matches!(p.key(&KeyName::Char('c'), Mods::default(), None), Act::New(..)));

        prefs.tasks = true;
        p.apply_prefs(&prefs, false);
        drawn(&mut p);
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Seg(4)));
        assert!(matches!(p.key(&l, Mods::default(), None), Act::Range));
        assert_eq!(p.view, View::Tasks);
        assert_eq!(p.text_focus(), None);
    }

    #[test]
    fn a_late_url_parse_result_cannot_reopen_or_replace_a_review() {
        use crate::cal_extra::{FeedRead, FEED_TIMEOUT};
        use super::super::cal_dialogs::{Dialog, ImportDlg};
        use std::sync::Arc;
        let mut p = page();
        let make_review = |fmt: &DateFmt| ImportDlg::new("old download", vec![serde_json::json!({"title":"Event from cancelled request"})],
            vec![("target".into(), "Personal".into(), [1, 2, 3])], fmt);
        let old = Arc::new(FeedRead::new(FEED_TIMEOUT));
        p.open_import_url();
        if let Dialog::Url(d) = &mut p.dlg.as_mut().unwrap().d { d.request = Some(old.clone()); }
        p.key(&KeyName::Escape, Mods::default(), None);
        assert!(p.dlg.is_none());
        assert!(!p.finish_url_import(&old, Ok(make_review(&p.fmt))));
        assert!(p.dlg.is_none() && p.occs.is_empty());
        p.open_import_url();
        let current = Arc::new(FeedRead::new(FEED_TIMEOUT));
        if let Dialog::Url(d) = &mut p.dlg.as_mut().unwrap().d { d.request = Some(current.clone()); }
        assert!(!p.finish_url_import(&old, Ok(make_review(&p.fmt))));
        assert!(matches!(p.dlg.as_ref().unwrap().d, Dialog::Url(_)));
        assert!(p.finish_url_import(&current, Ok(make_review(&p.fmt))));
        assert!(matches!(p.dlg.as_ref().unwrap().d, Dialog::Import(_)));
        assert!(p.occs.is_empty(), "a download only opens review");
    }

    #[test]
    fn an_answer_sends_its_status_and_a_changed_note_only() {
        let mut p = with_event(Some("needs-action"));
        assert!(matches!(p.rsvp_answer(0), Act::Rsvp(id, st, None, 2) if id == "e" && st == "accepted"));
        // a note typed goes with the answer; the same answer with the same note sends nothing
        p.details.as_mut().unwrap().rsvp = Some("accepted".into());
        assert!(matches!(p.rsvp_answer(0), Act::Say(_)));
        p.rsvp_note.field_mut().set_text("Late by ten minutes");
        assert!(matches!(p.rsvp_answer(0), Act::Rsvp(_, st, Some(n), 2) if st == "accepted" && n == "Late by ten minutes"));
        // a note taken away is sent as empty (the server drops it)
        p.details.as_mut().unwrap().rsvp_note = "Late by ten minutes".into();
        p.rsvp_note.field_mut().set_text("");
        assert!(matches!(p.rsvp_answer(2), Act::Rsvp(_, st, Some(n), 2) if st == "declined" && n.is_empty()));
        // Enter in the note field sends it with the answer given
        p.rsvp_focus = true;
        p.rsvp_note.field_mut().set_text("Sorry");
        assert!(matches!(p.key(&KeyName::Enter, Mods::default(), None), Act::Rsvp(_, st, Some(n), 2) if st == "accepted" && n == "Sorry"));
        assert_eq!(rsvp_said("tentative"), "You might go");
        assert_eq!(rsvp_said("needs-action"), "Are you going?");
    }

    #[test]
    fn the_right_click_menu_of_an_event_offers_what_it_may_do() {
        let p = with_event(Some("tentative"));
        let menu = Menu::new_marked(p.event_menu("e"), 0.0, 0.0, false);
        let labels: Vec<String> = menu.items.iter().map(|i| i.label.replace('&', "")).collect();
        assert_eq!(labels, ["Open", "Edit\u{2026}", "Duplicate\u{2026}", "Export as .ics", "Accept", "Maybe", "Decline", "Add a note\u{2026}", "Move to calendar\u{2026}", "Colour\u{2026}", "Delete\u{2026}"]);
        assert!(menu.is_radio(5) && menu.items[5].checked && !menu.items[4].checked, "the answer given is marked");
        // no two rows share an access key
        let keys: Vec<char> = menu.items.iter().filter_map(|i| mdshared_ui::menu::access_key_of(&i.label)).map(|c| c.to_ascii_lowercase()).collect();
        assert!(keys.iter().enumerate().all(|(i, k)| !keys[..i].contains(k)), "{keys:?}");
        // only the other writable calendars of the event's own account
        let to: Vec<&str> = p.move_targets("a").iter().map(|c| c.id.as_str()).collect();
        assert_eq!(to, ["b"]);
        // a read-only calendar's event: open, copy and export only; no answers without an invitation
        let mut q = with_event(None);
        q.occs[0].calendar = "s".into();
        let labels: Vec<String> = Menu::new_marked(q.event_menu("e"), 0.0, 0.0, false).items.iter().map(|i| i.label.replace('&', "")).collect();
        assert_eq!(labels, ["Open", "Duplicate\u{2026}", "Export as .ics"]);
    }


    /// The probe of the one right-click rule: select A, right-click B (the menu is B's, the
    /// selection stays A), right-click A (A's menu); Shift+F10 opens A's menu beside it.
    #[test]
    fn context_probe_calendar() {
        let mut p = with_event(None);
        let mut b = p.occs[0].clone();
        b.id = "f".into();
        b.base = "f".into();
        p.occs.push(b);
        p.hits = vec![(Hit::Event("e".into()), Rect::new(10.0, 10.0, 100.0, 40.0)), (Hit::Event("f".into()), Rect::new(10.0, 60.0, 100.0, 40.0))];
        assert!(matches!(p.context(50.0, 80.0), Act::Redraw));
        assert!(p.ctx_target("f") && !p.ctx_target("e"));
        assert_eq!(p.sel.as_deref(), Some("e"), "A stays selected");


        let Some(Act::Edit(id)) = p.ctx_pick("Edit") else { panic!("edit") };
        assert_eq!(id, "f", "B alone");
        p.close_ctx();
        p.context(50.0, 30.0);
        assert!(p.ctx_target("e"));
        let Some(Act::Edit(id)) = p.ctx_pick("Edit") else { panic!("edit") };
        assert_eq!(id, "e");
        p.close_ctx();
        let shift = Mods { shift: true, ..Mods::default() };
        p.key(&KeyName::F(10), shift, None);
        assert!(p.ctx_open() && p.ctx_target("e"));
    }
    #[test]
    fn a_right_click_targets_the_event_and_opens_nothing() {
        let mut p = with_event(Some("needs-action"));
        p.sel = None;
        p.details = None;
        // the event as the last frame drew it
        p.hits = vec![(Hit::Event("e".into()), Rect::new(10.0, 10.0, 100.0, 40.0))];
        assert!(matches!(p.context(50.0, 30.0), Act::Redraw), "no Select: the details do not follow");
        assert!(p.sel.is_none() && p.details.is_none(), "a right click selects nothing");
        assert!(p.ctx_open() && p.ctx_target("e"));
        // the menu gone: no target
        p.close_ctx();
        assert!(!p.ctx_target("e"));
        // a right click on another place while the menu is up retargets (an empty spot: no target)
        p.context(50.0, 30.0);
        p.hits.push((Hit::Cell(p.today), Rect::new(200.0, 10.0, 100.0, 40.0)));
        p.context(250.0, 30.0);
        assert!(!p.ctx_target("e") && p.ctx_open());
    }

    #[test]
    fn menu_rows_turn_into_acts() {
        let mut p = with_event(Some("needs-action"));
        p.view = View::Week;
        assert!(matches!(p.ctx_chose(CtxAct::Rsvp("e".into(), "declined")), Act::Rsvp(_, st, None, 2) if st == "declined"));
        assert!(matches!(p.ctx_chose(CtxAct::Duplicate("e".into())), Act::Duplicate(_)));
        assert!(matches!(p.ctx_chose(CtxAct::Color("e".into(), None)), Act::SetColor(_, None, 2)));
        assert!(matches!(p.ctx_chose(CtxAct::MoveMenu("e".into())), Act::Redraw));
        assert_eq!(p.ctx_labels(), ["B"], "the second menu lists the calendars");
        assert!(matches!(p.ctx_pick("b"), Some(Act::SetCalendar(_, c)) if c == "b"));
        assert!(!p.ctx_open());
        // Open: the day of the event, its details
        assert!(matches!(p.ctx_chose(CtxAct::Open("e".into())), Act::Seq(_)));
        assert_eq!((p.view, p.anchor), (View::Day, p.today));
        assert!(matches!(p.ctx_chose(CtxAct::Delete("e".into())), Act::Redraw) && p.has_ask());
        p.cancel_ask();
        let t = p.now;
        assert!(matches!(p.ctx_chose(CtxAct::New(t, false)), Act::New(s, e, false) if s == t && e == t + Duration::hours(1)));
    }

    /// The Tasks view's two rows: an open one due today and a done one.
    fn with_tasks() -> Page {
        let mut p = page();
        p.cals = cal_a();
        let task = |id: &str, title: &str, due: &str, done: bool| {
            let mut t = serde_json::json!({"id": id, "@type": "Task", "title": title, "calendarIds": {"a": true},
                "progress": if done { "completed" } else { "needs-action" }});
            if !due.is_empty() { t["due"] = serde_json::json!(format!("{due}T00:00:00")); t["timeZone"] = serde_json::json!("UTC"); t["showWithoutTime"] = serde_json::json!(true); }
            let mut it = TaskItem { id: id.into(), title: title.into(), due: due.into(), done, finished: done, ..Default::default() };
            it.form = crate::cal_extra::task_form(Some(&t));
            it.tick_target = TaskTickTarget::of(&t);
            it
        };
        p.tasks = vec![task("t1", "Water the plants", "2026-11-25", false), task("t2", "Filed", "", true)];
        p
    }

    fn task_row(p: &Page, id: &str) -> Rect {
        p.hits.iter().find(|(h, _)| matches!(h, Hit::TaskRow(i, _) if i == id)).map(|(_, r)| *r).expect("the row")
    }

    #[test]
    fn fixloop_tasks_searches_titles_and_notes() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        p.tasks[1].notes = "Bring WATER".into();
        p.query = "  water ".into();
        drawn(&mut p);
        assert!(p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(id, _) if id == "t1")));
        assert!(p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(id, _) if id == "t2")));
        p.query = "Filed".into();
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(id, _) if id == "t1")));
        p.query = "no match".into();
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(..))));
    }

    fn fixloop_draw(p: &mut Page, w: usize, h: usize, side: f32) -> mdshared_text::Bitmap {
        let mut bitmap = mdshared_text::Bitmap::new(w as _, h as _);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        p.draw(&mut painter, &crate::ui::metrics::Colours::new(false), Rect::new(0.0, 40.0, side, h as f32 - 40.0),
            Rect::new(side, 40.0, w as f32 - side, h as f32 - 40.0), Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false);
        bitmap
    }

    #[test]
    fn fixloop_compact_task_detail_restores_list() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        p.select_task(Some("t1".into()));
        fixloop_draw(&mut p, 620, 560, 104.0);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(..))));
        assert!(p.task_panel.is_some());
        p.close_task_panel();
        fixloop_draw(&mut p, 620, 560, 104.0);
        assert!(task_row(&p, "t1").w > 320.0);
    }

    #[test]
    fn pr66_compact_search_shows_matches_and_saves_the_detail() {
        let mut page = with_tasks();
        page.set_view(View::Tasks);
        page.select_task(Some("t1".into()));
        page.task_panel.as_mut().unwrap().set_notes("Keep the notes");
        page.set_query("plants".into());
        fixloop_draw(&mut page, 620, 560, 104.0);

        let act = page.submit_search("plants".into(), 516.0);
        assert!(matches!(act, Act::TaskPatch(id, patch) if id == "t1" && patch["description"] == "Keep the notes"));
        assert!(page.task_panel.is_none());
        fixloop_draw(&mut page, 620, 560, 104.0);
        assert!(task_row(&page, "t1").w > 320.0);
        assert!(!page.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(id, _) if id == "t2")));

        page.select_task(Some("t1".into()));
        page.submit_search("plants".into(), 995.0);
        assert!(page.task_panel.is_some(), "wide results already have their own pane");
    }

    #[test]
    fn pr66_7_more_rows_own_clicks_over_compact_task_detail() {
        for (index, view) in [(0, View::Day), (1, View::Week)] {
            let mut page = with_tasks();
            page.set_view(View::Tasks);
            let task = page.tasks[0].clone();
            page.tasks.extend((0..6).map(|i| TaskItem { id: format!("other-{i}"), ..task.clone() }));
            page.select_task(Some("t1".into()));
            page.set_query("plants".into());
            fixloop_draw(&mut page, 620, 560, 104.0);
            page.open_more();
            fixloop_draw(&mut page, 620, 560, 104.0);
            assert_eq!(page.menu.as_ref().unwrap().items[index].1, MenuAct::View(view));
            let row = page.hits.iter().find(|(hit, _)| *hit == Hit::Menu(index)).unwrap().1;
            let (x, y) = (row.right() - 16.0, if index == 0 { row.cy() } else { row.bottom() - 2.0 });
            assert!(page.task_panel.as_ref().unwrap().contains(x, y));
            if index == 1 {
                assert!(page.task_panel.as_ref().unwrap().text_at(x, y).is_some(), "Week overlaps the task title");
            }
            page.pointer_move(x, y);
            page.press(x, y, 1);
            assert!(!page.task_panel.as_ref().unwrap().has_focus(), "a More press cannot focus the task's title");
            let action = page.release(x, y);
            assert!(!page.has_ask(), "a More click cannot reach Delete");
            assert!(matches!(action, Act::Range));
            assert_eq!(page.view, view);
            assert!(!page.more_open());
        }

        let mut page = with_tasks();
        page.set_view(View::Tasks);
        page.select_task(Some("t1".into()));
        fixloop_draw(&mut page, 620, 560, 104.0);
        page.open_more();
        fixloop_draw(&mut page, 620, 560, 104.0);
        page.press(155.0, 119.0, 1);
        page.release(155.0, 119.0);
        assert!(!page.more_open());
        assert!(page.task_panel.is_some(), "dismissing More does not press Back");
    }

    #[test]
    fn pr66_12_more_pointer_and_keyboard_share_the_active_row() {
        let mut page = with_tasks();
        page.set_view(View::Tasks);
        let task = page.tasks[0].clone();
        page.tasks.extend((0..6).map(|i| TaskItem { id: format!("other-{i}"), ..task.clone() }));
        page.set_query("plants".into());
        fixloop_draw(&mut page, 620, 560, 104.0);
        page.open_more();
        let initial = fixloop_draw(&mut page, 620, 560, 104.0);
        assert_eq!(page.menu.as_ref().unwrap().items[1].1, MenuAct::View(View::Week));
        let day = page.hits.iter().find(|(hit, _)| *hit == Hit::Menu(0)).unwrap().1;
        let week = page.hits.iter().find(|(hit, _)| *hit == Hit::Menu(1)).unwrap().1;

        page.pointer_move(week.cx(), week.cy());
        assert_eq!(page.menu.as_ref().unwrap().at, 1);
        let moved = fixloop_draw(&mut page, 620, 560, 104.0);
        let color = |image: &mdshared_text::Bitmap, row: Rect| {
            let at = (row.cy() as usize * 620 + row.right() as usize - 16) * 4;
            <[u8; 4]>::try_from(&image.pixels[at..at + 4]).unwrap()
        };
        assert_ne!(color(&initial, day), color(&initial, week));
        assert_eq!(color(&moved, week), color(&initial, day));
        assert_eq!(color(&moved, day), color(&initial, week));
        assert!(matches!(page.key(&KeyName::Enter, Mods::default(), None), Act::Range));
        assert_eq!(page.view, View::Week);
    }

    #[test]
    fn pr66_18_more_marks_the_current_view_independently_of_the_active_row() {
        let mut page = page();
        page.set_view(View::Month);
        fixloop_draw(&mut page, 440, 560, 104.0);
        page.open_more();
        assert_eq!(page.menu.as_ref().unwrap().items[2].1, MenuAct::View(View::Month));
        assert_eq!(page.menu.as_ref().unwrap().items[3].1, MenuAct::View(View::Agenda));
        page.menu.as_mut().unwrap().at = 1; // Week is the action that Enter will take.

        let draw_menu = |page: &mut Page| {
            let mut bitmap = mdshared_text::Bitmap::new(440, 560);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
            page.draw_menu(&mut painter, &crate::ui::metrics::Colours::new(false).pal, &Metrics::DEFAULT);
            bitmap
        };
        let month = draw_menu(&mut page);
        page.view = View::Agenda;
        let agenda = draw_menu(&mut page);
        for (row, marked) in [(1, false), (2, true), (3, true)] {
            let r = page.hits.iter().find(|(hit, _)| *hit == Hit::Menu(row)).unwrap().1;
            let different = (r.cy() as usize - 8..r.cy() as usize + 8).any(|y| {
                let end = (y * 440 + r.right() as usize - 8) * 4;
                month.pixels[end - 80..end] != agenda.pixels[end - 80..end]
            });
            assert_eq!(different, marked, "current-view marker in row {row}");
        }
        assert!(matches!(page.key(&KeyName::Enter, Mods::default(), None), Act::Range));
        assert_eq!(page.view, View::Week);
    }

    #[test]
    fn pr66_21_context_menus_hold_scroll_and_keep_their_target() {
        let mut tasks = with_tasks();
        tasks.set_view(View::Tasks);
        let task = tasks.tasks[0].clone();
        tasks.tasks.extend((0..20).map(|i| TaskItem { id: format!("other-{i}"), ..task.clone() }));
        fixloop_draw(&mut tasks, 620, 560, 104.0);
        let row = task_row(&tasks, "t1");
        tasks.context(row.cx(), row.cy());
        fixloop_draw(&mut tasks, 620, 560, 104.0);
        let menu = tasks.ctx.as_ref().unwrap().rect();
        tasks.pointer_move(menu.cx(), menu.cy());
        let scroll = tasks.scroll;
        tasks.wheel(0.0, 175.0);
        assert_eq!(tasks.scroll, scroll, "a task context menu holds the list still");
        tasks.ctx_pick("Open").unwrap();
        assert_eq!(tasks.task_sel.as_deref(), Some("t1"));

        let mut event = with_event(None);
        event.set_view(View::Week);
        event.occs[0].start = event.today.and_hms_opt(10, 0, 0).unwrap();
        event.occs[0].end = event.occs[0].start + Duration::hours(2);
        fixloop_draw(&mut event, 1280, 800, 285.0);
        event.click_event("e", 1);
        assert!(event.preview.is_some());
        fixloop_draw(&mut event, 1280, 800, 285.0);
        event.preview_action(PreviewAction::More);
        fixloop_draw(&mut event, 1280, 800, 285.0);
        let menu = event.ctx.as_ref().unwrap().rect();
        event.pointer_move(menu.cx(), menu.cy());
        let scroll = event.scroll;
        event.wheel(0.0, 144.0);
        assert_eq!(event.scroll, scroll, "preview actions hold the grid still");
        assert_eq!(event.preview.as_ref().map(|preview| preview.id.as_str()), Some("e"));
        assert!(matches!(event.ctx_pick("Edit"), Some(Act::Edit(id)) if id == "e"));
    }

    #[test]
    fn pr66_22_task_due_submenu_displays_plain_labels() {
        let mut page = with_tasks();
        page.set_view(View::Tasks);
        page.ctx_chose(CtxAct::DueMenu("t1".into()));
        let menu = page.ctx.as_ref().unwrap();
        let labels: Vec<_> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["Today", "Tomorrow", "Next week", "No due date"]);
        page.key(&KeyName::Down, Mods::default(), None);
        page.key(&KeyName::Down, Mods::default(), None);
        assert!(matches!(page.key(&KeyName::Enter, Mods::default(), None), Act::TaskPatch(id, _) if id == "t1"));
    }

    #[test]
    fn pr66_compact_tasks_header_reserves_room_for_title_and_matches() {
        let mut page = with_tasks();
        page.set_view(View::Tasks);
        let task = page.tasks[0].clone();
        page.tasks = (0..7).map(|i| TaskItem { id: format!("task-{i}"), ..task.clone() }).collect();
        page.set_query("plants".into());

        fixloop_draw(&mut page, 620, 560, 104.0);
        assert!(!page.hits.iter().any(|(h, _)| matches!(h, Hit::Seg(..))));
        assert!(page.toolbar_hidden.iter().any(|(_, action)| matches!(action, MenuAct::View(View::Tasks))));
        fixloop_draw(&mut page, 1280, 800, 285.0);
        assert!(page.hits.iter().any(|(h, _)| matches!(h, Hit::Seg(..))));
    }

    #[test]
    fn fixloop_clicked_preview_draws_location() {
        let mut p = page();
        p.cals = cal_a();
        p.occs = vec![ev("e", p.today, 9, 0, 60)];
        drawn(&mut p);
        let r = p.rect_of_event("e").unwrap();
        p.preview_event("e".into(), r.cx(), r.cy());
        drawn(&mut p);
        let initial = p.preview.as_ref().unwrap().rect.h;
        p.occs[0].location = "Room 2, third floor".into();
        p.details = Some(Details { id: "e".into(), meeting_link: Some("https://meet.example.test/planning".into()), ..Details::default() });
        drawn(&mut p);
        let preview = p.preview.as_ref().unwrap();
        assert!(preview.rect.h > initial);
        assert!(preview.location.is_read_only() && preview.location_area.is_some());
        assert_eq!(preview.location.text(), "Room 2, third floor");
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::Join))));
        assert!(matches!(p.preview_action(PreviewAction::Join), Act::OpenMeeting(url) if url == "https://meet.example.test/planning"));
    }

    #[test]
    fn fixloop_drag_draws_title_at_destination() {
        let mut p = page();
        p.cals = cal_a();
        p.set_view(View::Week);
        p.occs = vec![ev("e", p.today, 9, 0, 60)];
        drawn(&mut p);
        let r = p.rect_of_event("e").unwrap();
        let col = p.cols.iter().find(|(date, _)| *date == p.today + Duration::days(1)).unwrap().1;
        p.press(r.cx(), r.y + 10.0, 1);
        p.pointer_move(col.cx(), r.y + 10.0);
        let before = fixloop_draw(&mut p, 1200, 800, 260.0);
        p.occs[0].title = "Lunch with Ivo".into();
        let after = fixloop_draw(&mut p, 1200, 800, 260.0);
        assert!((r.y as usize..(r.y + r.h) as usize).any(|y| {
            let start = (y * 1200 + col.x as usize + 4) * 4;
            let end = (y * 1200 + col.right() as usize - 5) * 4;
            before.pixels[start..end] != after.pixels[start..end]
        }), "the title changes pixels inside the landing block");
    }

    #[test]
    fn fixloop_multiday_hover_anchors_to_the_chip_under_the_pointer() {
        let mut p = page();
        p.cals = cal_a();
        p.set_view(View::Week);
        p.hover_delay = 0;
        let mut event = allday("e", p.today - Duration::days(2));
        event.end += Duration::days(1);
        p.occs = vec![event];
        drawn(&mut p);
        let chips: Vec<_> = p.hits.iter().filter_map(|(h, r)| matches!(h, Hit::Event(id) if id == "e").then_some(*r)).collect();
        assert_eq!(chips.len(), 2);
        p.pointer_move(chips[1].cx(), chips[1].cy());
        drawn(&mut p);
        assert!(p.peek_rect.unwrap().x >= chips[1].right());
    }

    #[test]
    fn a_task_row_right_clicks_to_its_menu() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        drawn(&mut p);
        let row = task_row(&p, "t1");
        assert!(matches!(p.context(row.cx(), row.cy()), Act::Redraw));
        assert!(p.ctx_target("t1"));
        assert_eq!(p.ctx_labels(), ["Open", "Mark as complete", "Add subtask\u{2026}", "Due date\u{2026}", "Delete"]);
        // Open opens the task's edit pane
        assert!(matches!(p.ctx_pick("Open"), Some(Act::Redraw)));
        assert_eq!(p.task_sel.as_deref(), Some("t1"));
    }

    #[test]
    fn the_task_circle_menu_has_a_due_date_submenu_and_checks_current_rights() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        drawn(&mut p);
        let circle = p.hits.iter().find_map(|(hit, rect)| match hit {
            Hit::TaskBox(id, _) if id == "t1" => Some(*rect),
            _ => None,
        }).unwrap();
        p.cals[0].writable = false;
        p.context(circle.cx(), circle.cy());
        assert!(p.ctx.as_ref().unwrap().opens_submenu(3));
        assert!(p.ctx_pick("Due date").is_none());
        p.cals[0].writable = true;
        assert!(matches!(p.ctx_pick("Due date"), Some(Act::Redraw)));
        p.cals[0].writable = false;
        assert!(p.ctx_pick("Tomorrow").is_none());
        p.cals[0].writable = true;
        assert!(matches!(p.ctx_pick("Tomorrow"), Some(Act::TaskPatch(..))));
    }

    #[test]
    fn the_task_menu_marks_it_complete_and_back() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        drawn(&mut p);
        let row = task_row(&p, "t1");
        p.context(row.cx(), row.cy());
        assert!(matches!(p.ctx_pick("Mark as complete"), Some(Act::CompleteTask { id, .. }) if id == "t1"));
        let row = task_row(&p, "t2");
        p.context(row.cx(), row.cy());
        assert_eq!(p.ctx_labels()[1], "Mark as not complete");
        assert!(matches!(p.ctx_pick("Mark as not complete"), Some(Act::TaskDone(id, false)) if id == "t2"));
    }

    #[test]
    fn the_task_menus_due_date_rows_patch_the_task() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        drawn(&mut p);
        let tomorrow = format!("{}T00:00:00", (p.today + Duration::days(1)).format("%Y-%m-%d"));
        let week = format!("{}T00:00:00", (p.today + Duration::days(7)).format("%Y-%m-%d"));
        let row = task_row(&p, "t1");
        p.context(row.cx(), row.cy());
        assert!(matches!(p.ctx_pick("Due date"), Some(Act::Redraw)), "the second menu opens");
        assert_eq!(p.ctx_labels(), ["Today", "Tomorrow", "Next week", "No due date"]);
        assert!(matches!(p.ctx_pick("Tomorrow"), Some(Act::TaskPatch(id, patch)) if id == "t1" && patch["due"] == serde_json::json!(tomorrow)));
        p.context(row.cx(), row.cy());
        p.ctx_pick("Due date");
        assert!(matches!(p.ctx_pick("Next week"), Some(Act::TaskPatch(_, patch)) if patch["due"] == serde_json::json!(week)));
        p.context(row.cx(), row.cy());
        p.ctx_pick("Due date");
        assert!(matches!(p.ctx_pick("No due date"), Some(Act::TaskPatch(_, patch)) if patch["due"] == serde_json::Value::Null));
    }

    #[test]
    fn the_task_menu_adds_a_subtask_in_the_pane_and_asks_before_delete() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        drawn(&mut p);
        let row = task_row(&p, "t1");
        p.context(row.cx(), row.cy());
        assert!(matches!(p.ctx_pick("Add subtask"), Some(Act::Redraw)));
        assert_eq!(p.task_sel.as_deref(), Some("t1"), "the pane opened");
        let panel = p.task_panel.as_ref().unwrap();
        assert!(panel.captures(), "the subtask field has the keyboard");
        assert_eq!(p.panel_summary().unwrap()["focus"], serde_json::json!("Step"));
        p.close_task_panel();
        p.context(row.cx(), row.cy());
        assert!(matches!(p.ctx_pick("Delete"), Some(Act::Redraw)) && p.has_ask());
    }

    #[test]
    fn a_read_only_tasks_rows_menu_only_opens() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        p.cals[0].writable = false;
        drawn(&mut p);
        let row = task_row(&p, "t1");
        p.context(row.cx(), row.cy());
        assert!(p.ctx_pick("Mark as complete").is_none(), "the writes are off");
        assert!(p.ctx_pick("Delete").is_none());
        assert!(matches!(p.ctx_pick("Open"), Some(Act::Redraw)));
        assert_eq!(p.task_sel.as_deref(), Some("t1"));
    }

    #[test]
    fn review_7_the_saving_circle_and_menu_do_not_offer_an_untick() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        p.task_ticks.insert("t1".into());
        p.task_ticks_saving.insert("t1".into());
        drawn(&mut p);
        let row = task_row(&p, "t1");
        p.press(row.x + 20.0, row.cy(), 1);
        assert!(!matches!(p.release(row.x + 20.0, row.cy()), Act::TickTask(..) | Act::UntickTask(..)));
        p.context(row.x + 20.0, row.cy());
        assert!(p.ctx_pick("Mark as not complete").is_none());
    }

    #[test]
    fn clicking_a_drawn_task_row_tick_toggles_it() {
        let mut p = with_tasks();
        p.view = View::Tasks;
        drawn(&mut p);
        let tick = p.hits.iter().find(|(h, _)| matches!(h, Hit::TaskBox(i, _) if i == "t1")).map(|(_, r)| *r).expect("the circle");
        p.press(tick.cx(), tick.cy(), 1);
        assert!(matches!(p.release(tick.cx(), tick.cy()), Act::TickTask(id, _) if id == "t1"), "the circle queues a completion");
        assert!(p.task_sel.is_none(), "the circle toggles, it does not select");
        // the rest of the row still selects
        let row = task_row(&p, "t1");
        p.press(row.right() - 30.0, row.cy(), 1);
        assert_eq!(p.task_sel.as_deref(), Some("t1"));
    }

    #[test]
    fn a_week_event_that_overlaps_nothing_is_drawn_full_width() {
        let col = (100.0, 134.0);
        let full = lane_rect(col.0, col.1, crate::calendar::Lane { col: 0, span: 1, cols: 1 });
        assert_eq!(full, (102.0, 128.0));
        let left = lane_rect(col.0, col.1, crate::calendar::Lane { col: 0, span: 1, cols: 2 });
        let right = lane_rect(col.0, col.1, crate::calendar::Lane { col: 1, span: 1, cols: 2 });
        assert_eq!(left.0, full.0);
        assert!((right.0 + right.1 - (full.0 + full.1)).abs() < 0.01, "the last column ends where a lone event does");
        assert!(left.0 + left.1 < right.0, "a gap between neighbours");
        let wide = lane_rect(col.0, col.1, crate::calendar::Lane { col: 0, span: 2, cols: 2 });
        assert_eq!(wide, full);
    }

    #[test]
    fn a_copy_is_a_new_event_and_one_occurrence_does_not_repeat() {
        let cals = vec![serde_json::json!({"id": "a", "name": "A", "isDefault": true, "myRights": {"mayWriteAll": true, "mayWriteOwn": true, "mayAddItems": true}}),
            serde_json::json!({"id": "s", "name": "Sub", "myRights": {"mayReadItems": true}})];
        let ev = serde_json::json!({"id": "x", "title": "Standup", "start": "2026-11-02T09:00:00", "duration": "PT30M", "calendarIds": {"s": true},
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly"}]});
        let at = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let ed = ced::Editor::duplicate(ev, Some(("2026-11-16T09:00:00".into(), at, at + Duration::minutes(30))), &cals, vec!["me@x.org".into()]);
        assert!(ed.is_new());
        let f = ed.form();
        assert_eq!((f.title.as_str(), f.start, f.repeat), ("Standup", at, 0));
        assert_eq!(f.calendar, "a", "a read-only calendar's event is copied into one the user can add to");
        // someone else's meeting: no guests on the copy; the user's own: its guests stay
        let theirs = serde_json::json!({"id": "m", "title": "Q3", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"a": true}, "participants": {
            "o": {"calendarAddress": "mailto:ada@x.org", "roles": {"owner": true, "attendee": true}},
            "g": {"calendarAddress": "mailto:basil@x.org", "roles": {"attendee": true}},
            "m": {"calendarAddress": "mailto:me@x.org", "roles": {"attendee": true}}}});
        assert!(ced::Editor::duplicate(theirs.clone(), None, &cals, vec!["me@x.org".into()]).form().attendees.is_empty());
        let own = ced::Editor::duplicate(theirs, None, &cals, vec!["ada@x.org".into()]).form();
        assert_eq!(own.attendees.iter().map(|p| p.email.as_str()).collect::<Vec<_>>(), ["basil@x.org", "me@x.org"]);
        assert!(own.organizer);
        // my own event that lists me (by an identity) as a guest: the copy does not invite me
        let mine = serde_json::json!({"id": "n", "title": "Mine", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"a": true}, "participants": {
            "o": {"calendarAddress": "mailto:me@x.org", "roles": {"owner": true, "attendee": true}},
            "g": {"calendarAddress": "mailto:basil@x.org", "roles": {"attendee": true}},
            "i": {"calendarAddress": "mailto:Me.Work@x.org", "roles": {"attendee": true}}}});
        let f = ced::Editor::duplicate(mine, None, &cals, vec!["me@x.org".into(), "me.work@x.org".into()]).form();
        assert_eq!(f.attendees.iter().map(|p| p.email.as_str()).collect::<Vec<_>>(), ["basil@x.org"]);
    }

    #[test]
    fn a_new_calendar_range_keeps_selection_intent_without_showing_old_rows() {
        let now = crate::recurrence::parse_local("2040-05-01T12:00:00").unwrap();
        let mut page = Page::new(now.date(), now);
        page.agenda = vec![AgendaRow { id: "old".into(), ..Default::default() }];
        page.sel = Some("old".into());
        page.begin_expansion();
        assert!(page.loading && page.occs.is_empty() && page.agenda.is_empty());
        assert_eq!(page.sel.as_deref(), Some("old"));
    }

    #[test]
    fn a_personal_calendar_editor_does_not_read_the_session_grants() {
        let start = "2026-12-01T10:00:00";
        let now = crate::recurrence::parse_local(start).unwrap();
        let mut page = Page::new(now.date(), now);
        let event = serde_json::json!({"id":"own", "start":start});
        page.editor = Some(Editor::edit(event, "own".into(), None, &[], Vec::new()));
        assert!(!page.update_editor_grant(|_| panic!("personal event must not consult grants")));
        assert!(!page.editor.as_ref().unwrap().grant_revoked());
    }

    #[test]
    fn revoking_a_shared_calendar_grant_keeps_unsaved_editor_text_and_blocks_save() {
        let start = "2026-12-01T10:00:00";
        let event = serde_json::json!({"id":"peer~event", "start":start, "title":"Original",
            "calendarIds":{"peer~work":true},"recurrenceRule":{"frequency":"daily"}});
        let now = crate::recurrence::parse_local(start).unwrap();
        let mut page = Page::new(now.date(), now);
        let mut editor = Editor::edit(event, "peer~event".into(), None, &[], Vec::new());
        editor.set_title("Unsaved title");
        editor.set_notes("Unsaved notes");
        page.editor = Some(editor);
        assert!(matches!(page.press_save(), Act::Redraw));
        assert!(page.has_scope_question());
        assert!(page.update_editor_grant(|_| false));
        assert!(!page.has_scope_question());
        assert!(matches!(page.press_save(), Act::Redraw));
        assert!(matches!(page.answer(2), Act::Redraw));
        let editor = page.editor.as_ref().unwrap();
        assert!(editor.grant_revoked());
        assert_eq!(editor.form().title, "Unsaved title");
        assert_eq!(editor.notes.text(), "Unsaved notes");
        assert!(page.update_editor_grant(|account| account == "peer"));
        assert!(!page.editor.as_ref().unwrap().grant_revoked());
        assert!(matches!(page.press_save(), Act::Redraw));
        assert!(page.has_scope_question());
    }

    #[test]
    fn a_copy_from_a_read_only_shared_calendar_goes_to_a_writable_one_of_any_account() {
        let rights = |w: bool| serde_json::json!({"mayReadItems": true, "mayWriteAll": w, "mayWriteOwn": w, "mayAddItems": w});
        let cals = vec![
            serde_json::json!({"id": "a", "name": "Mine", "isDefault": true, "myRights": rights(true)}),
            serde_json::json!({"id": "X~r", "name": "Team", "_shared": true, "myRights": rights(false)}),
            serde_json::json!({"id": "X~w", "name": "Team rw", "_shared": true, "myRights": rights(true)}),
        ];
        let ev = serde_json::json!({"id": "X~e", "title": "Read only", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"X~r": true}});
        let ed = ced::Editor::duplicate(ev, None, &cals, vec!["me@x.org".into()]);
        assert_eq!(ed.form().calendar, "a", "the default calendar, not the read-only one");
        assert_eq!(ed.calendar_ids(), ["a", "X~w"], "every writable calendar, of any account; not the read-only one");
        // the event's own calendar when it is writable, even in another account
        let ev = serde_json::json!({"id": "X~f", "title": "Shared rw", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"X~w": true}});
        assert_eq!(ced::Editor::duplicate(ev, None, &cals, vec!["me@x.org".into()]).form().calendar, "X~w");
    }

    // ---------------- Settings > Calendar on the page ----------------

    fn ev(id: &str, day: NaiveDate, h: u32, m: u32, mins: i64) -> Occ {
        let start = day.and_hms_opt(h, m, 0).unwrap();
        Occ { id: id.into(), base: id.into(), rid: None, title: id.into(), start, end: start + Duration::minutes(mins), all_day: false, calendar: "a".into(), location: "".into(), kind: 0, done: false }
    }

    #[test]
    fn a_new_event_lasts_the_default_event_length() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let mut p = Page::new(today, today.and_hms_opt(10, 0, 0).unwrap());
        assert!(matches!(p.new_event(), Act::New(s, e, false) if e - s == Duration::hours(1)));
        p.apply_prefs(&CalPrefs { event_length: 30, ..prefs() }, false);
        assert!(matches!(p.new_event(), Act::New(s, e, false) if e - s == Duration::minutes(30)));
        assert_eq!(crate::calendar::event_length_of(Some(&serde_json::json!(90))), 90);
        assert_eq!(crate::calendar::event_length_of(Some(&serde_json::json!(20))), 60, "a length the setting doesn't offer is an hour");
    }

    fn prefs() -> CalPrefs {
        CalPrefs { first_dow: 1, week_numbers: false, hour_from: 0, hour_to: 24, day_start: 8, hide_non_working: false, working: vec![1, 2, 3, 4, 5],
            time_in_month: false, tinted: true, h12: false, month_timed: 0, free_scroll: true, hover_delay: 500, narrow_all_days: false,
            tasks: true, tasks_on_calendar: true, birthdays: false, view_mode: String::new(), event_length: 60 }
    }

    /// Draws the page as the window would (1200 x 800, a 260 px sidebar): its hits are current.
    fn drawn(p: &mut Page) {
        p.draw_for_test();
    }

    #[test]
    fn limited_hours_count_what_lies_outside_and_a_marker_shows_the_whole_day() {
        let mut p = page();
        let day = p.today;
        p.occs = vec![ev("early", day, 6, 0, 60), ev("dawn", day, 5, 30, 30), ev("work", day, 9, 0, 60), ev("edge", day, 19, 30, 60), ev("late", day, 21, 0, 30)];
        p.cals = vec![CalInfo { id: "a".into(), name: "A".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
        p.apply_prefs(&CalPrefs { hour_from: 8, hour_to: 20, ..prefs() }, false);
        assert_eq!(p.grid_hours(), (8, 20));
        // Bulwark partitionByDisplayHours: wholly before or after is counted, an overlap is drawn
        assert_eq!(p.hidden_of(day, true), (2, Some(5 * 60 + 30)));
        assert_eq!(p.hidden_of(day, false), (1, Some(21 * 60)));
        drawn(&mut p);
        assert!(p.rect_of_event("work").is_some() && p.rect_of_event("edge").is_some(), "inside or reaching into the hours: drawn");
        assert!(p.rect_of_event("early").is_none() && p.rect_of_event("late").is_none(), "outside: only counted");
        // 12 hours fill the pane between the markers' strips: no scrolling
        assert!(p.hour_h >= (HOUR * 0.9).ceil());
        assert!((12.0 * p.hour_h - p.grid_body.h).abs() < 12.0, "{} rows of {} in {}", 12, p.hour_h, p.grid_body.h);
        assert_eq!(p.scroll, 0.0);
        // the marker above: the whole day, scrolled to the earliest hidden event
        let r = p.hits.iter().find(|(h, _)| *h == Hit::Hidden(day, true)).map(|(_, r)| *r).expect("a marker above");
        assert!(matches!(p.press(r.cx(), r.cy(), 1), Act::Redraw));
        p.release(r.cx(), r.cy());
        assert!(p.all_hours);
        assert_eq!(p.grid_hours(), (0, 24));
        assert_eq!(p.scroll, 5.0 * HOUR);
        drawn(&mut p);
        assert!(p.rect_of_event("early").is_some());
        // the gutter's switch goes back to the set hours
        let b = p.hits.iter().find(|(h, _)| *h == Hit::AllHours).map(|(_, r)| *r).expect("the switch");
        p.press(b.cx(), b.cy(), 1);
        p.release(b.cx(), b.cy());
        assert!(!p.all_hours);
        // not limited: no switch, no markers, and the grid opens an hour above Day starts at
        let mut q = page();
        q.apply_prefs(&CalPrefs { day_start: 10, ..prefs() }, false);
        assert_eq!(q.scroll, 9.0 * HOUR);
        q.occs = p.occs.clone();
        q.cals = p.cals.clone();
        drawn(&mut q);
        assert!(!q.hits.iter().any(|(h, _)| matches!(h, Hit::AllHours | Hit::Hidden(..))));
    }

    #[test]
    fn hidden_non_working_days_leave_the_week_and_only_the_week() {
        let mut p = page();
        p.apply_prefs(&CalPrefs { hide_non_working: true, working: vec![1, 2, 3], ..prefs() }, false);
        let days: Vec<u32> = p.grid_days().iter().map(|d| d.weekday().num_days_from_sunday()).collect();
        assert_eq!(days, vec![1, 2, 3]);
        assert_eq!(p.title(), p.fmt.day_range(NaiveDate::from_ymd_opt(2026, 11, 23).unwrap(), NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()));
        assert_eq!(p.range().1 - p.range().0, Duration::days(7), "the week's events are still read");
        p.set_view(View::Day);
        assert_eq!(p.grid_days().len(), 1);
        // Bulwark resolveWorkingDays: none chosen, or all seven, keeps every day
        assert_eq!(CalPrefs { hide_non_working: true, working: vec![], ..prefs() }.shown_weekdays(), None);
        assert_eq!(CalPrefs { hide_non_working: true, working: (0..7).collect(), ..prefs() }.shown_weekdays(), None);
        assert_eq!(CalPrefs { hide_non_working: false, working: vec![1], ..prefs() }.shown_weekdays(), None);
    }

    #[test]
    fn free_scrolling_moves_the_month_by_weeks_and_the_week_by_days() {
        let mut p = page();
        p.apply_prefs(&prefs(), false);
        p.set_view(View::Month);
        let (from, _) = p.range();
        assert!(matches!(p.wheel(0.0, FREE_STEP), Act::Range));
        assert_eq!(p.range().0, from + Duration::days(7));
        // two notches up: a week before where it began
        p.wheel(0.0, -2.0 * FREE_STEP);
        assert_eq!(p.range().0, from - Duration::days(7));
        assert_eq!(p.title(), p.fmt.month_year(p.anchor));
        // the arrows snap back to whole months
        p.nav("today");
        assert_eq!(p.range().0, from);
        // the week: a sideways scroll moves a day; the wheel still scrolls the hours
        p.set_view(View::Week);
        let (wf, _) = p.range();
        assert!(matches!(p.wheel(FREE_STEP, 0.0), Act::Range));
        assert_eq!(p.range().0, wf + Duration::days(1));
        assert!(!matches!(p.wheel(0.0, 10.0), Act::Range));
        // the agenda reads 30 more days at its end
        p.set_view(View::Agenda);
        drawn(&mut p);
        let (a0, a1) = p.range();
        assert!(matches!(p.wheel(0.0, 10.0), Act::ExtendAgenda));
        assert_eq!(p.range(), (a0, a1 + Duration::days(crate::calendar::AGENDA_DAYS)));
        // off: none of it
        let mut q = page();
        q.apply_prefs(&CalPrefs { free_scroll: false, ..prefs() }, false);
        q.set_view(View::Month);
        let r = q.range();
        assert!(matches!(q.wheel(0.0, FREE_STEP), Act::None));
        assert_eq!(q.range(), r);
        q.set_view(View::Week);
        let r = q.range();
        assert!(matches!(q.wheel(FREE_STEP, 0.0), Act::None));
        assert_eq!(q.range(), r);
        q.set_view(View::Agenda);
        drawn(&mut q);
        let r = q.range();
        q.wheel(0.0, 10.0);
        assert_eq!(q.range(), r);
    }

    #[test]
    fn the_hover_preview_waits_its_delay_shows_at_once_or_never() {
        let setup = |delay: i32| {
            let mut p = page();
            p.cals = vec![CalInfo { id: "a".into(), name: "A".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
            p.occs = vec![ev("e", p.today, 9, 0, 60)];
            p.apply_prefs(&CalPrefs { hover_delay: delay, ..prefs() }, false);
            drawn(&mut p);
            let r = p.rect_of_event("e").unwrap();
            (p, r)
        };
        // delay-2s: the window's timer gets 2 s, then the preview shows
        let (mut p, r) = setup(2000);
        p.pointer_move(r.cx(), r.cy());
        assert_eq!(p.peek, None);
        assert_eq!(p.take_peek_arm(), Some(2000));
        assert_eq!(p.take_peek_arm(), None, "armed once per rest");
        assert!(p.peek_fire());
        assert_eq!(p.peek.as_deref(), Some("e"));
        // leaving the event: the card waits out its grace, then goes; a late timer shows nothing
        p.pointer_move(5.0, 5.0);
        assert_eq!(p.peek.as_deref(), Some("e"));
        assert_eq!(p.take_peek_arm(), Some(PEEK_GRACE_MS));
        assert!(p.peek_fire());
        assert_eq!(p.peek, None);
        assert!(!p.peek_fire());
        // Instant: at once, no timer
        let (mut p, r) = setup(0);
        p.pointer_move(r.cx(), r.cy());
        assert_eq!(p.peek.as_deref(), Some("e"));
        assert_eq!(p.take_peek_arm(), None);
        // a press takes it away
        p.press(r.cx(), r.cy(), 1);
        assert_eq!(p.peek, None);
        // Disabled: never
        let (mut p, r) = setup(-1);
        p.pointer_move(r.cx(), r.cy());
        assert_eq!(p.take_peek_arm(), None);
        assert!(!p.peek_fire());
        assert_eq!(p.peek, None);
    }

    #[test]
    fn light_colours_tint_and_solid_colours_fill() {
        let pal = crate::ui::metrics::Colours::new(false).pal;
        let mut p = page();
        let c = [0x1d, 0x4e, 0xd8];
        assert_eq!(p.event_ink(&pal, c), (mix(pal.page, c, 0.16), c));
        p.apply_prefs(&CalPrefs { tinted: false, ..prefs() }, false);
        assert_eq!(p.event_ink(&pal, c), (c, [255, 255, 255]));
        assert_eq!(p.event_ink(&pal, [0xfa, 0xe0, 0x60]).1, [20, 20, 20], "dark text on a light colour");
    }

    // ---------------- the v30-calset review ----------------

    fn overlaps(a: Rect, b: Rect) -> bool { a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom() }

    fn cal_a() -> Vec<CalInfo> { vec![CalInfo { id: "a".into(), name: "A".into(), color: [0x1d, 0x4e, 0xd8], shown: true, writable: true, group: Group::Mine, tasks: false }] }

    /// The grid column of day `d` as last drawn (not its all-day cell).
    fn grid_col(p: &Page, d: NaiveDate) -> Rect {
        p.cols.iter().find(|(day, r)| *day == d && r.y >= p.grid_body.y - 1.0).map(|(_, r)| *r).expect("the day's column")
    }

    #[test]
    fn a_calendar_context_menu_drag_or_task_popup_refuses_external_drops() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        p.view = View::Day;
        p.occs = vec![ev("talk", day, 10, 0, 60)];
        drawn(&mut p);
        let r = p.rect_of_event("talk").unwrap();
        assert!(p.file_drop_refusal().is_none());
        p.context(r.cx(), r.cy());
        assert!(p.file_drop_refusal().unwrap().contains("open menu"));
        p.close_ctx();
        p.press(r.cx(), r.cy(), 1);
        p.pointer_move(r.cx(), r.cy() + 30.0);
        assert!(p.file_drop_refusal().unwrap().contains("calendar drag"));
        p.tasks_enabled = true;
        p.set_view(View::Tasks);
        let mut item = TaskItem { id: "task".into(), ..Default::default() };
        item.form.title = "A task".into();
        p.tasks.push(item);
        p.select_task(Some("task".into()));
        drawn(&mut p);
        let panel = p.task_panel.as_mut().unwrap();
        panel.key(&KeyName::Tab, Mods::default(), None);
        panel.key(&KeyName::Tab, Mods::default(), None);
        panel.key(&KeyName::Enter, Mods::default(), None);
        assert!(p.file_drop_refusal().unwrap().contains("calendar overlay"));
    }

    /// Presses event `id` near its top, moves to (x, y) and lets go: the move the page asks for.
    fn drag_to(p: &mut Page, id: &str, x: f32, y: f32) -> Act {
        drawn(p);
        let r = p.rect_of_event(id).unwrap();
        p.press(r.cx(), r.y + 6.0, 1);
        p.pointer_move(x, y);
        p.release(x, y)
    }

    fn allday(id: &str, day: NaiveDate) -> Occ {
        let start = day.and_hms_opt(0, 0, 0).unwrap();
        Occ { all_day: true, end: start + Duration::days(1), ..ev(id, day, 0, 0, 0) }
    }

    #[test]
    fn a_task_box_on_the_grid_ticks_its_occurrence() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        p.view = View::Week;
        let rid = format!("{}T09:00:00", day.format("%Y-%m-%d"));
        let task = Occ { id: format!("task:t1|{rid}"), base: "t1".into(), rid: Some(rid.clone()), title: "\u{25CB} Water the plants".into(), kind: 1, ..allday("x", day) };
        let done = Occ { id: "task:t2".into(), base: "t2".into(), title: "\u{2713} Done".into(), kind: 1, done: true, ..allday("y", day) };
        p.occs = vec![task, done];
        drawn(&mut p);
        let tick = |p: &Page, id: &str| p.hits.iter().find(|(h, _)| matches!(h, Hit::TaskTick(i) if i == id)).map(|(_, r)| *r).expect("a box");
        let b = tick(&p, &format!("task:t1|{rid}"));
        p.press(b.cx(), b.cy(), 1);
        match p.release(b.cx(), b.cy()) { Act::TaskDone(id, true) => assert_eq!(id, format!("t1|{rid}")), a => panic!("{a:?}") }
        let b = tick(&p, "task:t2");
        p.press(b.cx(), b.cy(), 1);
        assert!(matches!(p.release(b.cx(), b.cy()), Act::TaskDone(id, false) if id == "t2"));
    }

    #[test]
    fn the_all_day_strip_caps_at_three_rows_and_opens_with_its_switch() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        p.view = View::Week;
        p.occs = (0..5).map(|i| allday(&format!("a{i}"), day)).chain([allday("other", day + Duration::days(1))]).collect();
        drawn(&mut p);
        let shown = |p: &Page| p.hits.iter().filter(|(h, _)| matches!(h, Hit::Event(i) if i.starts_with('a'))).count();
        assert_eq!(shown(&p), 2, "two chips and a +3 more row");
        let more = p.hits.iter().find(|(h, _)| *h == Hit::AllDayMore(day)).map(|(_, r)| *r).expect("+N more");
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::AllDayToggle), "the gutter's switch");
        let capped = p.grid_body.y;
        // a day's "+3 more" opens the strip: every chip, and the hours start lower
        assert!(matches!(p.press(more.cx(), more.cy(), 1), Act::Redraw | Act::None));
        p.release(more.cx(), more.cy());
        drawn(&mut p);
        assert!(p.allday_open);
        assert_eq!(shown(&p), 5);
        assert!(p.grid_body.y > capped + 40.0);
        // the switch closes it again
        let sw = p.hits.iter().find(|(h, _)| *h == Hit::AllDayToggle).map(|(_, r)| *r).unwrap();
        p.press(sw.cx(), sw.cy(), 1);
        p.release(sw.cx(), sw.cy());
        drawn(&mut p);
        assert!(!p.allday_open && shown(&p) == 2);
        // three or fewer: no cap, no switch
        p.occs.truncate(3);
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::AllDayToggle | Hit::AllDayMore(_))));
    }

    #[test]
    fn resizing_moves_one_edge_in_quarter_hours_and_never_under_fifteen_minutes() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        let at = |h: u32, m: u32| day.and_hms_opt(h, m, 0).unwrap();
        let r = |top: bool| Resize { id: "x".into(), top, start: at(10, 0), end: at(11, 0), from: (0.0, 0.0), moved: true, to: (at(10, 0), at(11, 0)) };
        assert_eq!(dragged_minutes(3.0, 48.0), 0, "a nudge");
        assert_eq!(dragged_minutes(24.0, 48.0), 30);
        assert_eq!(dragged_minutes(-13.0, 48.0), -15);
        assert_eq!(resized(&r(false), 30, (0, 24)), (at(10, 0), at(11, 30)));
        assert_eq!(resized(&r(false), -120, (0, 24)), (at(10, 0), at(10, 15)), "at least 15 minutes");
        assert_eq!(resized(&r(true), -45, (0, 24)), (at(9, 15), at(11, 0)));
        assert_eq!(resized(&r(true), 120, (0, 24)), (at(10, 45), at(11, 0)));
        // the shown hours hold the edge (Bulwark clamps to the grid), the day too
        assert_eq!(resized(&r(false), 600, (8, 20)), (at(10, 0), at(20, 0)));
        assert_eq!(resized(&r(true), -600, (8, 20)), (at(8, 0), at(11, 0)));
        assert_eq!(resized(&r(false), 2000, (0, 24)), (at(10, 0), day.succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap()));
        // an event that already ends after midnight is not cut back to it
        let late = Resize { start: at(23, 0), end: at(23, 0) + Duration::hours(2), ..r(false) };
        assert_eq!(resized(&late, 0, (0, 24)).1, late.end);
        assert_eq!(resized(&late, 30, (8, 20)).1, late.end, "nor moved past its end");
        assert_eq!(resized(&late, -45, (0, 24)).1, at(23, 0) + Duration::minutes(75));
    }

    #[test]
    fn a_drag_of_an_events_bottom_edge_resizes_it_and_a_series_asks_which() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        p.view = View::Day;
        p.occs = vec![ev("talk", day, 10, 0, 60)];
        drawn(&mut p);
        let r = p.rect_of_event("talk").unwrap();
        let edge = p.hits.iter().find(|(h, _)| *h == Hit::Resize("talk".into(), false)).map(|(_, r)| *r).expect("a bottom edge");
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Resize("talk".into(), true)), "and a top edge");
        assert!(p.resize_cursor(edge.cx(), edge.cy()) && !p.resize_cursor(r.cx(), r.cy()));
        let y0 = edge.cy();
        p.press(edge.cx(), y0, 1);
        p.pointer_move(edge.cx(), y0 + p.hour_h / 2.0);
        match p.release(edge.cx(), y0 + p.hour_h / 2.0) {
            Act::Resize(id, s, e, 2) => { assert_eq!(id, "talk"); assert_eq!((s, e), (day.and_hms_opt(10, 0, 0).unwrap(), day.and_hms_opt(11, 30, 0).unwrap())); }
            a => panic!("not a resize: {a:?}"),
        }
        // a press and release without a drag changes nothing
        p.press(edge.cx(), y0, 1);
        assert!(matches!(p.release(edge.cx(), y0), Act::Redraw));
        // an occurrence of a series asks which ones
        p.occs[0].rid = Some("2026-11-25T10:00:00".into());
        drawn(&mut p);
        p.press(edge.cx(), y0, 1);
        p.pointer_move(edge.cx(), y0 + p.hour_h);
        assert!(matches!(p.release(edge.cx(), y0 + p.hour_h), Act::Redraw) && p.has_ask());
        assert!(matches!(p.answer(0), Act::Resize(_, _, _, 0)));
        // a press on an edge, then another view: the resize is gone, nothing lands
        p.occs[0].rid = None;
        drawn(&mut p);
        p.press(edge.cx(), y0, 1);
        p.pointer_move(edge.cx(), y0 + p.hour_h);
        p.set_view(View::Week);
        assert!(p.resize.is_none());
        assert!(!matches!(p.release(edge.cx(), y0 + p.hour_h), Act::Resize(..)));
        p.set_view(View::Day);
        // an event past midnight has a top edge and no bottom one
        p.occs.push(ev("late", day, 23, 0, 120));
        p.scroll = 10_000.0;
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| *h == Hit::Resize("late".into(), false)));
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Resize("late".into(), true)));
        p.occs.pop();
        // a read-only calendar's event and the month have no edges
        p.cals[0].writable = false;
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::Resize(..))));
    }

    #[test]
    fn the_calendar_opens_in_the_set_view_and_keeps_the_one_picked() {
        let mut p = page();
        p.apply_prefs(&CalPrefs { view_mode: "agenda".into(), ..prefs() }, false);
        assert_eq!(p.view, View::Agenda);
        assert_eq!(p.view_to_remember(), None, "it is the setting already");
        p.set_view(View::Day);
        assert_eq!(p.view_to_remember(), Some("day"));
        // the setting read again says day: the page stays
        p.apply_prefs(&CalPrefs { view_mode: "day".into(), ..prefs() }, false);
        assert_eq!(p.view, View::Day);
        // Tasks is not one of the setting's choices
        p.set_view(View::Tasks);
        assert_eq!(p.view_to_remember(), None);
        // the setting changed elsewhere (Settings): the page follows it
        p.apply_prefs(&CalPrefs { view_mode: "month".into(), ..prefs() }, false);
        assert_eq!(p.view, View::Month);
    }

    #[test]
    fn a_drag_of_an_event_that_starts_above_limited_hours_keeps_its_start() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        p.occs = vec![ev("early", day, 7, 30, 90)];
        p.apply_prefs(&CalPrefs { hour_from: 8, hour_to: 20, ..prefs() }, false);
        drawn(&mut p);
        let r = p.rect_of_event("early").unwrap();
        assert!((r.y - p.grid_body.y).abs() < 1.0, "drawn clipped at 08:00");
        // sideways to the next day at the same height: still 07:30
        let next = grid_col(&p, day + Duration::days(1));
        match drag_to(&mut p, "early", next.cx(), r.y + 6.0) {
            Act::Move(id, to, false, _) => { assert_eq!(id, "early"); assert_eq!(to, (day + Duration::days(1)).and_hms_opt(7, 30, 0).unwrap()); }
            a => panic!("not a move: {a:?}"),
        }
        // and a quarter of an hour lower: 07:45
        let q = p.hour_h / 4.0;
        match drag_to(&mut p, "early", next.cx(), r.y + 6.0 + q) {
            Act::Move(_, to, false, _) => assert_eq!(to, (day + Duration::days(1)).and_hms_opt(7, 45, 0).unwrap()),
            a => panic!("not a move: {a:?}"),
        }
    }

    #[test]
    fn the_hidden_events_markers_never_take_a_press_meant_for_an_event() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        // one event wholly above the hours, one at their very top; one wholly below, one ending at their end
        p.occs = vec![ev("dawn", day, 6, 0, 30), ev("first", day, 8, 0, 60), ev("night", day, 21, 0, 30), ev("last", day, 19, 0, 60)];
        p.apply_prefs(&CalPrefs { hour_from: 8, hour_to: 20, ..prefs() }, false);
        drawn(&mut p);
        let first = p.rect_of_event("first").unwrap();
        let last = p.rect_of_event("last").unwrap();
        let up = p.hits.iter().find(|(h, _)| *h == Hit::Hidden(day, true)).map(|(_, r)| *r).expect("a marker above");
        let down = p.hits.iter().find(|(h, _)| *h == Hit::Hidden(day, false)).map(|(_, r)| *r).expect("a marker below");
        // the markers sit in their own strips, outside the hours and the events
        assert!(up.bottom() <= p.grid_body.y && down.y >= p.grid_body.bottom(), "markers {up:?} {down:?} grid {:?}", p.grid_body);
        assert!(!overlaps(up, first) && !overlaps(down, last));
        // a press at the top of the first event and the bottom of the last one is theirs
        assert!(matches!(p.press(first.cx(), first.y + 2.0, 1), Act::Select(id) if id == "first"));
        p.release(first.cx(), first.y + 2.0);
        assert!(matches!(p.press(last.cx(), last.bottom() - 2.0, 1), Act::Select(id) if id == "last"));
        p.release(last.cx(), last.bottom() - 2.0);
        // no strips when nothing lies outside
        p.occs = vec![ev("first", day, 8, 0, 60)];
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::Hidden(..))));
        assert_eq!(p.rect_of_event("first").unwrap().y.round(), p.grid_body.y.round() + 0.0);
    }

    #[test]
    fn the_agenda_thumb_loads_more_dates_when_dragged_to_the_end() {
        let mut page = page();
        page.apply_prefs(&prefs(), false);
        page.set_view(View::Agenda);
        page.agenda = agenda_rows(20);
        drawn(&mut page);
        let extent = page.scroll_extent();
        let (track, thumb) = extent.bar().unwrap();
        assert_eq!(track.right(), page.content.right());
        assert!(page.bar.press(extent, thumb.cx(), thumb.cy(), std::time::Instant::now()).taken);
        let bottom = page.bar.pointer_move(extent, thumb.cx(), track.bottom()).offset.unwrap();
        let days = page.agenda_days;
        assert!(matches!(page.scroll_to(bottom), Act::ExtendAgenda));
        assert_eq!(page.agenda_days, days + crate::calendar::AGENDA_DAYS);
        assert!(matches!(page.wheel(0.0, 10.0), Act::None));

        // The worker hasn't returned. A move after repaint still belongs to the same thumb.
        drawn(&mut page);
        let pending = page.scroll_extent();
        assert_eq!(pending.area, extent.area);
        assert_eq!(pending.content, extent.content);
        let moved = page.bar.pointer_move(pending, thumb.cx(), track.cy());
        assert!(moved.taken && moved.offset.is_some_and(|offset| offset < bottom));
        assert!(page.bar.holding());

        // The extended range arrives while that same press is still down.
        page.agenda = agenda_rows(40);
        page.agenda_extending = false;
        drawn(&mut page);
        let extended = page.scroll_extent();
        assert!(extended.content > pending.content);
        assert!(page.bar.pointer_move(extended, thumb.cx(), track.bottom()).offset.is_some_and(|offset| offset > bottom));
        assert!(page.bar.release(extended, thumb.cx(), track.bottom()).taken);
    }

    #[test]
    fn the_day_and_week_bars_leave_event_resize_handles_clear() {
        for view in [View::Day, View::Week] {
            let mut page = page();
            page.apply_prefs(&prefs(), false);
            page.set_view(view);
            page.cals = cal_a();
            let last = *page.grid_days().last().unwrap();
            page.occs = vec![ev("last-column", last, 10, 0, 60)];
            drawn(&mut page);
            let extent = page.scroll_extent();
            let (track, _) = extent.bar().unwrap();
            assert!(page.cols.iter().all(|(_, col)| col.right() <= track.x));
            let event = page.rect_of_event("last-column").expect("event in the last column");
            assert!(event.right() <= track.x);
            assert!(page.hits.iter().any(|(hit, rect)| matches!(hit, Hit::Resize(id, _) if id == "last-column") && rect.right() <= track.x));
            let bottom = kit::scroll::exercise_vertical_bar(&mut page.bar, extent);
            assert!(matches!(page.scroll_to(bottom), Act::Redraw));
            assert_eq!(f64::from(page.scroll), bottom);
        }
    }

    #[test]
    fn an_event_keeps_its_animation_when_repositioned_and_loses_it_when_removed() {
        use std::time::{Duration as Step, Instant};
        let mut page = page();
        page.set_view(View::Day);
        page.occs = vec![ev("event", page.anchor, 10, 0, 60)];
        let hit = Hit::Event("event".into());
        let key = kit::key(("calendar-block", "event"));
        let now = Instant::now();
        page.hover = Some(hit);
        kit::begin_frame(now, true, false);
        kit::snap();
        drawn(&mut page);
        kit::end_frame();
        assert!(page.event_motion.0.contains(&key));
        let first = page.rect_of_event("event").unwrap();

        page.cals = cal_a();
        page.occs.push(ev("overlap", page.anchor, 10, 30, 30));
        kit::begin_frame(now + Step::from_millis(16), true, false);
        drawn(&mut page);
        let moved = page.rect_of_event("event").unwrap();
        assert_ne!(moved.w, first.w);
        assert_eq!(kit::hover_press(key, moved, kit::Ix::hover(true)).0, 1.0);
        kit::end_frame();

        page.occs.clear();
        kit::begin_frame(now + Step::from_millis(32), true, false);
        drawn(&mut page);
        kit::end_frame();
        assert!(page.event_motion.0.is_empty());
        kit::begin_frame(now + Step::from_millis(48), true, false);
        assert_eq!(kit::hover_press(key, moved, kit::Ix::hover(true)).0, 0.0);
        kit::end_frame();
    }

    fn agenda_rows(days: usize) -> Vec<AgendaRow> {
        (0..days).flat_map(|i| [
            AgendaRow { header: format!("Day {i}"), id: format!("h{i}"), title: format!("E{i}").into(), ..Default::default() },
            AgendaRow { id: format!("x{i}"), title: format!("X{i}").into(), ..Default::default() },
        ]).collect()
    }

    #[test]
    fn rereview_10_retry_wins_over_clipped_agenda_rows() {
        let mut p = page();
        p.apply_prefs(&prefs(), false);
        p.set_view(View::Agenda);
        p.agenda = agenda_rows(20);
        p.refresh_error = Some("Offline".into());
        drawn(&mut p);
        p.wheel(0.0, 64.0);
        drawn(&mut p);
        let retry = p.hits.iter().find(|(hit, _)| *hit == Hit::Retry).unwrap().1;
        let x = retry.x + 1.0;
        p.press(x, retry.cy(), 1);
        assert!(matches!(p.release(x, retry.cy()), Act::Refresh));
    }

    #[test]
    fn rereview_10_wheel_reaches_the_drawn_end_below_the_refresh_notice() {
        let mut p = page();
        p.apply_prefs(&prefs(), false);
        p.set_view(View::Agenda);
        p.agenda = agenda_rows(20);
        p.refresh_error = Some("Offline".into());
        drawn(&mut p);
        assert!(matches!(p.wheel(0.0, 100_000.0), Act::Redraw));
        drawn(&mut p);
        let expected = p.scroll_height - p.scroll_area.h;
        assert_eq!(p.scroll, expected);
        assert!(matches!(p.wheel(0.0, 10.0), Act::ExtendAgenda));
    }

    #[test]
    fn the_agenda_scrolls_to_its_drawn_end_and_reads_on_only_there() {
        let mut p = page();
        p.apply_prefs(&prefs(), false);
        p.set_view(View::Agenda);
        // 20 days of two events, the first under its day's heading: 20 x (36 + 2 x 54)
        p.agenda = agenda_rows(20);
        drawn(&mut p);
        let drawn_h = 20.0 * (36.0 + 2.0 * 54.0);
        let max = drawn_h + 8.0 - (p.content.h - HEAD_H);
        assert!((p.agenda_max() - max).abs() < 0.5, "{} vs {max}", p.agenda_max());
        // the wheel stops at the drawn end (the headings counted) ...
        assert!(matches!(p.wheel(0.0, 100_000.0), Act::Redraw));
        assert!((p.scroll - max).abs() < 0.5);
        // ... and only there free scrolling reads the next 30 days
        assert!(matches!(p.wheel(0.0, 10.0), Act::ExtendAgenda));
        assert_eq!(p.range().1 - p.range().0, Duration::days(2 * crate::calendar::AGENDA_DAYS));
        // a short list: at its end at once
        let mut q = page();
        q.apply_prefs(&prefs(), false);
        q.set_view(View::Agenda);
        q.agenda = agenda_rows(1);
        drawn(&mut q);
        assert_eq!(q.agenda_max(), 0.0);
    }

    #[test]
    fn the_recurrence_notice_leaves_the_last_agenda_row_fully_visible_at_the_end() {
        let mut p = page();
        p.apply_prefs(&prefs(), false);
        p.set_view(View::Agenda);
        p.agenda = agenda_rows(20);
        drawn(&mut p);
        let full_height_max = p.agenda_max();
        p.recurrence_limited = true;
        drawn(&mut p);
        assert_eq!(p.agenda_max(), full_height_max + p.recurrence_notice_height());
        assert!(matches!(p.wheel(0.0, 100_000.0), Act::Redraw));
        drawn(&mut p);
        let (_, row) = p.hits.iter().find(|(hit, _)| *hit == Hit::Row("x19".into())).unwrap();
        assert!(row.bottom() <= p.content.bottom());
    }

    #[test]
    fn the_preview_goes_with_the_pointer_and_waits_a_moment_for_it() {
        let setup = || {
            let mut p = page();
            p.cals = cal_a();
            p.occs = vec![ev("e", p.today, 9, 0, 60), ev("f", p.today, 14, 0, 60)];
            p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
            drawn(&mut p);
            p
        };
        // leaving the window or losing the keyboard (the window calls leave for both)
        let mut p = setup();
        let r = p.rect_of_event("e").unwrap();
        p.pointer_move(r.cx(), r.cy());
        assert_eq!(p.peek.as_deref(), Some("e"));
        assert!(p.leave());
        assert_eq!(p.peek, None);
        // a right-click
        p.pointer_move(r.cx(), r.cy());
        assert!(p.peek.is_some());
        p.context(r.cx(), r.cy());
        assert_eq!(p.peek, None);
        p.close_ctx();
        // off the event: the card stays for the grace, and stays while the pointer is on it
        let mut p = setup();
        p.pointer_move(r.cx(), r.cy());
        drawn(&mut p);
        let card = p.peek_rect.expect("the card");
        let gap = (r.right() + card.x) / 2.0;
        p.pointer_move(gap, card.cy());
        assert_eq!(p.peek.as_deref(), Some("e"), "kept while the pointer crosses to the card");
        assert_eq!(p.take_peek_arm(), Some(PEEK_GRACE_MS));
        p.pointer_move(card.cx(), card.cy());
        assert!(!p.peek_fire(), "on the card when the grace ends: it stays");
        assert_eq!(p.peek.as_deref(), Some("e"));
        // a press on the card selects its event
        assert!(matches!(p.press(card.cx(), card.cy(), 1), Act::Select(id) if id == "e"));
        assert_eq!(p.peek, None);
        // off the card and away: gone when the grace ends
        let mut p = setup();
        p.pointer_move(r.cx(), r.cy());
        drawn(&mut p);
        p.pointer_move(5.0, 5.0);
        assert_eq!(p.take_peek_arm(), Some(PEEK_GRACE_MS));
        assert!(p.peek_fire());
        assert_eq!(p.peek, None);
        // agenda rows have the preview too
        let mut p = page();
        p.cals = cal_a();
        p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
        p.set_view(View::Agenda);
        p.occs = vec![ev("e", p.today, 9, 0, 60)];
        p.agenda = vec![AgendaRow { header: "Today".into(), id: "e".into(), title: "e".into(), ..Default::default() }];
        drawn(&mut p);
        let row = p.hits.iter().find(|(h, _)| *h == Hit::Row("e".into())).map(|(_, r)| *r).unwrap();
        p.pointer_move(row.cx(), row.cy());
        assert_eq!(p.peek.as_deref(), Some("e"));
        drawn(&mut p);
        let card = p.peek_rect.unwrap();
        assert!(card.x >= row.x + AGENDA_TEXT_X + 24.0, "the card is right of the row's text, not over it");
    }

    #[test]
    fn hidden_days_never_hide_today_new_events_or_the_mini_months_choice() {
        // Monday, Tuesday and Friday are working days; today (Wednesday 25 November) is on show anyway
        let mut p = page();
        p.cals = cal_a();
        p.apply_prefs(&CalPrefs { hide_non_working: true, working: vec![1, 2, 5], ..prefs() }, false);
        let wd: Vec<u32> = p.grid_days().iter().map(|d| d.weekday().num_days_from_sunday()).collect();
        assert_eq!(wd, vec![1, 2, 3, 5], "today's Wednesday stays");
        assert_eq!(p.hidden_hint().as_deref(), Some("Wed, Thu, Sat, Sun hidden except today"));
        let mut w = page();
        w.apply_prefs(&CalPrefs { hide_non_working: true, ..prefs() }, false);
        assert_eq!(w.hidden_hint().as_deref(), Some("Weekends hidden"));
        // New on a hidden anchor: the next shown day, or the first when none follows
        let day = |d: u32| NaiveDate::from_ymd_opt(2026, 11, d).unwrap();
        let sat = day(28);
        p.anchor = day(26);
        assert!(matches!(p.key(&KeyName::Char('c'), Mods::default(), Some("c")), Act::New(t, _, _) if t.date() == day(27)));
        p.anchor = sat;
        assert!(matches!(p.key(&KeyName::Char('c'), Mods::default(), Some("c")), Act::New(t, _, _) if t.date() == day(23)));
        p.anchor = p.today;
        // the mini month: hidden days are not marked, and a click on one opens it as a Day
        drawn(&mut p);
        let cell = p.hits.iter().find(|(h, _)| *h == Hit::MiniDay(sat)).map(|(_, r)| *r).unwrap();
        p.press(cell.cx(), cell.cy(), 1);
        p.release(cell.cx(), cell.cy());
        assert_eq!((p.view, p.anchor), (View::Day, sat));
        // Shift+wheel steps over hidden days: the first column is always a shown one
        let mut q = page();
        q.apply_prefs(&CalPrefs { hide_non_working: true, ..prefs() }, false);
        let mon = q.range().0;
        q.wheel(FREE_STEP * 4.0, 0.0);
        assert_eq!(q.range().0, mon + Duration::days(4), "Friday");
        q.wheel(FREE_STEP, 0.0);
        assert_eq!(q.range().0, mon + Duration::days(7), "over the weekend to Monday");
        q.wheel(-FREE_STEP, 0.0);
        assert_eq!(q.range().0, mon + Duration::days(4), "back over it to Friday");
    }

    #[test]
    fn working_days_shade_only_a_real_choice_and_the_end_of_the_day_is_24_00() {
        assert!(shades_days_off(&[1, 2, 3, 4, 5]));
        assert!(!shades_days_off(&[]), "none chosen: no column shaded");
        assert!(!shades_days_off(&[0, 1, 2, 3, 4, 5, 6]));
        assert_eq!(fmt_hour(24, false), "24:00");
        assert_eq!(fmt_hour(0, false), "00:00");
        assert_eq!(fmt_hour(24, true), "12 AM");
        let mut p = page();
        p.apply_prefs(&CalPrefs { hour_from: 8, hour_to: 24, ..prefs() }, false);
        p.all_hours = true;
        drawn(&mut p);
        let b = p.hits.iter().find(|(h, _)| *h == Hit::AllHours).map(|(_, r)| *r).unwrap();
        assert_eq!(p.tip_at(b.cx(), b.cy()).unwrap().1, "Show 08:00\u{2013}24:00 only");
    }

    #[test]
    fn coloured_text_reads_at_4_5_to_1_in_both_themes() {
        let colours: Vec<Rgb> = EVENT_COLORS.iter().filter_map(|(_, h)| crate::calendar::hex_color(h)).map(rgb_of)
            .chain([[0xea, 0xb3, 0x08], [0x22, 0xc5, 0x5e], [0xff, 0xff, 0x00], [0x00, 0x00, 0x80]]).collect();
        for dark in [false, true] {
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let bgs = [pal.page, mix(pal.page, pal.text, 0.03), pal.hover];
            for c in &colours {
                let t = readable_tint(*c, pal.text, &bgs);
                for b in bgs { assert!(contrast(t, b) >= 4.5, "dark {dark}: {c:?} as {t:?} on {b:?} is {}", contrast(t, b)); }
            }
        }
    }

    // ---------------- the v30-calset recheck ----------------

    #[test]
    fn a_double_click_or_a_right_click_on_the_card_is_on_its_event() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        p.occs = vec![ev("e", day, 9, 0, 60)];
        p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
        drawn(&mut p);
        let r = p.rect_of_event("e").unwrap();
        p.pointer_move(r.cx(), r.cy());
        drawn(&mut p);
        let card = p.peek_rect.expect("the card");
        // "f" lies under the card's middle (the day whose column holds it)
        let under = p.cols.iter().find(|(_, c)| c.y >= p.grid_body.y - 1.0 && card.cx() >= c.x && card.cx() < c.right()).map(|(d, _)| *d).unwrap();
        p.occs.push(ev("f", under, 9, 0, 180));
        drawn(&mut p);
        assert!(p.rect_of_event("f").is_some_and(|f| f.contains(card.cx(), card.cy())), "f is under the card's middle");
        // a double click: select, then the editor of e (not of f under it)
        p.pointer_move(card.cx(), card.cy());
        assert!(matches!(p.press(card.cx(), card.cy(), 1), Act::Select(id) if id == "e"));
        p.release(card.cx(), card.cy());
        drawn(&mut p);
        assert!(matches!(p.press(card.cx(), card.cy(), 2), Act::Edit(id) if id == "e"));
        p.release(card.cx(), card.cy());
        // a right click: the menu of e
        p.sel = None;
        p.pointer_move(r.cx(), r.cy());
        drawn(&mut p);
        let card = p.peek_rect.expect("the card again");
        p.pointer_move(card.cx(), card.cy());
        p.context(card.cx(), card.cy());
        assert!(p.ctx_open());
        assert_eq!(p.ctx_for.as_deref(), Some("e"));
        p.close_ctx();
    }

    #[test]
    fn the_agenda_card_leaves_the_next_rows_title_alone() {
        let mut p = page();
        p.cals = cal_a();
        p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
        p.set_view(View::Agenda);
        p.occs = vec![ev("e", p.today, 9, 0, 60), ev("n", p.today, 11, 0, 60)];
        p.agenda = vec![
            AgendaRow { header: "Today".into(), id: "e".into(), title: "Standup".into(), ..Default::default() },
            AgendaRow { id: "n".into(), title: "A rather long title for the next row".into(), ..Default::default() },
        ];
        drawn(&mut p);
        let row = p.hits.iter().find(|(h, _)| *h == Hit::Row("e".into())).map(|(_, r)| *r).unwrap();
        let next = p.hits.iter().find(|(h, _)| *h == Hit::Row("n".into())).map(|(_, r)| *r).unwrap();
        p.pointer_move(row.cx(), row.cy());
        drawn(&mut p);
        let card = p.peek_rect.unwrap();
        // the next row's title (about 260 px from its text start) is not under the card
        let title = Rect::new(next.x + AGENDA_TEXT_X, next.y + 6.0, 260.0, 22.0);
        assert!(!overlaps(card, title), "card {card:?} over the next title {title:?}");
        assert!(card.x >= row.x + AGENDA_TEXT_X + 24.0);
    }

    #[test]
    fn the_hint_says_when_today_is_a_kept_day_off() {
        let sat = NaiveDate::from_ymd_opt(2026, 11, 28).unwrap();
        let mut p = Page::new(sat, sat.and_hms_opt(10, 0, 0).unwrap());
        p.apply_prefs(&CalPrefs { hide_non_working: true, ..prefs() }, false);
        assert!(p.grid_days().contains(&sat));
        assert_eq!(p.hidden_hint().as_deref(), Some("Weekends hidden except today"));
        // another week: plain
        p.nav("next");
        assert_eq!(p.hidden_hint().as_deref(), Some("Weekends hidden"));
    }

    #[test]
    fn a_drop_on_the_markers_strip_lands_on_the_first_shown_hour() {
        let mut p = page();
        let day = p.today;
        p.cals = cal_a();
        // "dawn" lies above 08:00, so the strip is there
        p.occs = vec![ev("dawn", day, 6, 0, 30), ev("work", day, 10, 0, 60)];
        p.apply_prefs(&CalPrefs { hour_from: 8, hour_to: 20, ..prefs() }, false);
        drawn(&mut p);
        assert!(p.grid_top < p.grid_body.y, "a strip above the hours");
        let next = grid_col(&p, day + Duration::days(1));
        let y = (p.grid_top + p.grid_body.y) / 2.0;
        match drag_to(&mut p, "work", next.cx(), y) {
            Act::Move(_, to, false, _) => assert_eq!(to, (day + Duration::days(1)).and_hms_opt(8, 0, 0).unwrap()),
            a => panic!("not a timed move: {a:?}"),
        }
    }

    fn fixloop_draw_metrics(p: &mut Page, w: usize, h: usize, side: f32, m: &Metrics) -> mdshared_text::Bitmap {
        let mut bitmap = mdshared_text::Bitmap::new(w as _, h as _);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        p.draw(&mut painter, &crate::ui::metrics::Colours::new(false), Rect::new(0.0, 40.0, side, h as f32 - 40.0),
            Rect::new(side, 40.0, w as f32 - side, h as f32 - 40.0), Rect::new(0.0, 0.0, w as f32, h as f32), m, false);
        bitmap
    }

    fn has_color_in(bmp: &mdshared_text::Bitmap, r: Rect, target: Rgb, tol: i16) -> bool {
        let x0 = (r.x.max(0.0) as u32).min(bmp.width);
        let x1 = (r.right().max(0.0) as u32).min(bmp.width);
        let y0 = (r.y.max(0.0) as u32).min(bmp.height);
        let y1 = (r.bottom().max(0.0) as u32).min(bmp.height);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * bmp.width + x) * 4) as usize;
                let (b, g, r_ch) = (bmp.pixels[i] as i16, bmp.pixels[i + 1] as i16, bmp.pixels[i + 2] as i16);
                if (r_ch - target[0] as i16).abs() <= tol
                    && (g - target[1] as i16).abs() <= tol
                    && (b - target[2] as i16).abs() <= tol
                {
                    return true;
                }
            }
        }
        false
    }

    fn many_tasks() -> Page {
        let mut p = with_tasks();
        p.set_view(View::Tasks);
        let base = p.tasks[0].clone();
        p.tasks = (1..=14).map(|i| {
            let mut t = base.clone();
            t.id = format!("t{i}");
            t.title = format!("Send the signed contract back #{i}");
            t.due = "Overdue \u{00b7} 7 Dec".into();
            t.due_tone = 2;
            t.priority = if i <= 2 { 1 } else { 2 };
            t.form.title = t.title.clone();
            t.form.priority = t.priority;
            t
        }).collect();
        p
    }

    #[test]
    fn fx_tasks_responsive_back_keeps_mark_scroll_and_reopens_in_one_click() {
        let mut p = many_tasks();
        fixloop_draw(&mut p, 620, 560, 52.0);
        p.scroll_to(120.0);
        fixloop_draw(&mut p, 620, 560, 52.0);
        let saved_scroll = p.scroll;
        assert!(saved_scroll > 0.0);

        let row = task_row(&p, "t6");
        p.press(row.cx(), row.cy(), 1);
        p.release(row.cx(), row.cy());
        fixloop_draw(&mut p, 620, 560, 52.0);
        assert!(p.task_panel.is_some());
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(..))), "compact detail replaces the list");

        // Click the Back button in the compact detail header.
        let panel_rect = p.task_panel.as_ref().unwrap().rect;
        let (bx, by) = (panel_rect.x + 36.0, panel_rect.y + 26.0);
        p.press(bx, by, 1);
        p.release(bx, by);
        assert!(p.task_panel.is_none());
        assert_eq!(p.task_sel.as_deref(), Some("t6"), "Back keeps the task marked");
        assert!(p.task_compact_list);
        assert!(p.task_flash.as_ref().is_some_and(|(id, _)| id == "t6"), "Back triggers a one-shot flash");

        let bmp = fixloop_draw(&mut p, 620, 560, 52.0);
        assert_eq!(p.scroll, saved_scroll, "Back restores the list scroll position");
        let marked = task_row(&p, "t6");
        let pal = crate::ui::metrics::Colours::new(false).pal;
        let bar_probe = Rect::new(marked.x, marked.y + 10.0, 4.0, marked.h - 20.0);
        assert!(has_color_in(&bmp, bar_probe, pal.accent, 18), "marked row draws the left accent bar");

        // Clicking the marked row once reopens the detail.
        p.press(marked.cx(), marked.cy(), 1);
        p.release(marked.cx(), marked.cy());
        fixloop_draw(&mut p, 620, 560, 52.0);
        assert!(p.task_panel.is_some(), "one click on the marked row reopens it");
        assert!(!p.task_compact_list);
    }

    #[test]
    fn fx_tasks_responsive_resize_keeps_open_task_and_stacks_narrow_list() {
        let mut p = many_tasks();
        p.select_task(Some("t1".into()));

        // 800 px with folded rail (52 px): body.w = 748 >= 664 -> two panes; list.w = 408 < 440 -> stacked.
        let bmp800 = fixloop_draw(&mut p, 800, 600, 52.0);
        assert!(p.task_panel.is_some());
        assert!(stack_task_rows(p.scroll_area.w, 1.0), "800 px list ({}) stacks due date and flag", p.scroll_area.w);
        let row800 = task_row(&p, "t1");
        let pal = crate::ui::metrics::Colours::new(false).pal;
        assert!(has_color_in(&bmp800, Rect::new(row800.x, row800.y + 10.0, 4.0, row800.h - 20.0), pal.accent, 18));

        // Unfolding the sidebar at 800 px (side = 284 -> body.w = 516 < 664): open task stays open as single view.
        fixloop_draw(&mut p, 800, 600, 284.0);
        assert!(p.task_panel.is_some());
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(..))), "open task stays open when two panes no longer fit");

        // Widening to 1280 px with sidebar (284 px): body.w = 996 >= 664, list.w = 656 >= 440 -> one line per row.
        fixloop_draw(&mut p, 1280, 800, 284.0);
        assert!(p.task_panel.is_some());
        assert!(!stack_task_rows(p.scroll_area.w, 1.0), "1280 px list ({}) uses one line per row", p.scroll_area.w);

        // Close (x) in two-pane mode clears both the panel and the mark.
        p.close_task_panel();
        fixloop_draw(&mut p, 1280, 800, 284.0);
        assert!(p.task_panel.is_none());
        assert!(p.task_sel.is_none());
    }

    #[test]
    fn fx_tasks_responsive_smallest_window_and_150_text() {
        let mut m150 = Metrics::DEFAULT;
        m150.text_scale = 1.5;
        m150.text *= 1.5;
        m150.text_small *= 1.5;
        m150.text_caption *= 1.5;

        for (label, m) in [("100%", Metrics::DEFAULT), ("150%", m150)] {
            let mut p = many_tasks();
            fixloop_draw_metrics(&mut p, 520, 480, 52.0, &m);
            let row = task_row(&p, "t1");
            assert!(row.x >= p.scroll_area.x && row.right() <= p.scroll_area.right(), "{label}: row fits in 520 px");
            assert_eq!(row.h, (44.0 * m.text_scale).round(), "{label}: row height scales with text");
            if m.text_scale > 1.0 {
                assert!(stack_task_rows(p.scroll_area.w, m.text_scale), "150% text stacks at 520 px");
            }
            // Opening a task at 520 x 480 uses compact detail with Back.
            p.select_task(Some("t1".into()));
            fixloop_draw_metrics(&mut p, 520, 480, 52.0, &m);
            let panel = p.task_panel.as_ref().expect("compact panel opens at 520 x 480");
            assert_eq!(panel.rect.w, 468.0);
            assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::TaskRow(..))));
        }
    }

    fn task_flag_rect(p: &Page, id: &str) -> Option<Rect> {
        p.task_flags_drawn.iter().find(|(i, _)| i == id).map(|(_, r)| *r)
    }

    #[test]
    fn fx_tasks_responsive_high_priority_flag_in_wide_and_stacked_rows() {
        let mut p = many_tasks();
        let pal = crate::ui::metrics::Colours::new(false).pal;

        // Wide (1280 px, one line): High-priority t1 draws accent flag on the right; Normal-priority t3 does not.
        let wide = fixloop_draw(&mut p, 1280, 800, 284.0);
        let r1 = task_row(&p, "t1");
        let f1 = task_flag_rect(&p, "t1").expect("wide High-priority row lays out the flag");
        assert!(f1.x > r1.cx() && (f1.cy() - r1.cy()).abs() <= 1.0, "wide flag sits centered on the right");
        assert!(has_color_in(&wide, f1, pal.accent, 24), "wide High-priority flag paints in accent ink");
        assert!(task_flag_rect(&p, "t3").is_none(), "wide Normal-priority row has no flag");

        // Stacked (800 px with t4 open so neither t1 nor t3 is selected): flag sits on the second line of t1.
        p.select_task(Some("t4".into()));
        let stacked = fixloop_draw(&mut p, 800, 600, 52.0);
        let s1 = task_row(&p, "t1");
        let sf1 = task_flag_rect(&p, "t1").expect("stacked High-priority row lays out the flag on line 2");
        assert!(sf1.y >= s1.cy() - 2.0 && sf1.bottom() <= s1.bottom(), "stacked flag sits on the second line");
        assert!(has_color_in(&stacked, sf1, pal.accent, 24), "stacked High-priority flag paints in accent ink");
        assert!(task_flag_rect(&p, "t3").is_none(), "stacked Normal-priority row has no flag");
    }

    #[test]
    fn fx_tasks_responsive_live_title_edit_updates_list_row_and_keeps_mark() {
        let mut p = many_tasks();
        p.select_task(Some("t1".into()));
        let before = fixloop_draw(&mut p, 800, 600, 52.0);
        let row = task_row(&p, "t1");

        // Focus the title field in the detail panel and type without pressing Enter.
        let panel_rect = p.task_panel.as_ref().unwrap().rect;
        p.press(panel_rect.x + 80.0, panel_rect.y + 72.0, 1);
        p.release(panel_rect.x + 80.0, panel_rect.y + 72.0);
        p.key(&KeyName::Char('!'), Mods::default(), Some("!"));
        p.key(&KeyName::Char('!'), Mods::default(), Some("!"));
        assert!(p.task_panel.as_ref().unwrap().live_title().ends_with("!!"));

        let after = fixloop_draw(&mut p, 800, 600, 52.0);
        let pal = crate::ui::metrics::Colours::new(false).pal;
        assert!(has_color_in(&after, Rect::new(row.x, row.y + 10.0, 4.0, row.h - 20.0), pal.accent, 18), "mark stays while typing");
        // Verify row pixels updated on the title line.
        let mut diff = 0usize;
        for y in (row.y as u32)..((row.cy()) as u32) {
            for x in ((row.x + 40.0) as u32)..((row.right() - 12.0) as u32) {
                let i = ((y * before.width + x) * 4) as usize;
                if before.pixels[i..i + 3] != after.pixels[i..i + 3] { diff += 1; }
            }
        }
        assert!(diff > 0, "typing in the detail title updates the list row immediately");
    }

    #[test]
    fn fx_tasks_responsive_pending_writes_survive_redraw_reopen_and_revert_on_failure() {
        let mut p = many_tasks();
        let orig_title = p.tasks.iter().find(|t| t.id == "t3").unwrap().title.clone();
        p.select_task(Some("t3".into()));
        fixloop_draw(&mut p, 800, 600, 52.0);

        // Change priority to High (1) and dispatch write 1 -> optimistically updates page.tasks + panel baseline.
        let act = p.panel_do(|tp| tp.set_priority(1)).unwrap();
        let (id, patch1) = match act {
            Act::TaskPatch(id, patch) => (id, patch),
            other => panic!("expected TaskPatch, got {other:?}"),
        };
        assert_eq!(id, "t3");
        let tok1 = p.begin_task_write(&id, &patch1).expect("priority token");

        // Redraw before server ack: sync_panel must NOT revert the panel to the stale TaskItem.
        fixloop_draw(&mut p, 800, 600, 52.0);
        assert_eq!(p.task_panel.as_ref().unwrap().live_priority(), 1, "pending priority survives redraw");

        // Back + immediate reopen at 620 px before server ack: reopened panel keeps pending priority.
        fixloop_draw(&mut p, 620, 560, 52.0);
        p.back_from_task_panel();
        fixloop_draw(&mut p, 620, 560, 52.0);
        p.select_task(Some("t3".into()));
        fixloop_draw(&mut p, 620, 560, 52.0);
        assert_eq!(p.task_panel.as_ref().unwrap().live_priority(), 1, "reopened panel keeps pending priority");

        // Dispatch a second independent write for title while write 1 (priority) is still in flight.
        let mut patch2 = serde_json::Map::new();
        patch2.insert("title".into(), serde_json::json!("Updated contract title"));
        p.task_panel.as_mut().unwrap().set_title("Updated contract title");
        let tok2 = p.begin_task_write("t3", &patch2).expect("title token");

        // Priority write succeeds; title write fails -> priority STAYS 1, ONLY title reverts.
        p.finish_task_write(&tok1, true);
        assert!(p.in_flight_tasks.contains_key("t3"), "title write is still in flight");
        let revert = p.finish_task_write(&tok2, false);
        assert!(!p.in_flight_tasks.contains_key("t3"));
        assert!(revert.priority.is_none(), "acknowledged priority is never reverted");
        assert_eq!(revert.title, Some(("Updated contract title".to_string(), orig_title.clone())));
        assert_eq!(p.task_panel.as_ref().unwrap().live_priority(), 1, "acknowledged priority stays High");
        assert_eq!(p.tasks.iter().find(|t| t.id == "t3").unwrap().priority, 1);
        assert_eq!(p.task_panel.as_ref().unwrap().live_title(), orig_title, "failed title reverts");
        assert_eq!(p.tasks.iter().find(|t| t.id == "t3").unwrap().title, orig_title);

        // If the user edits title again before a failure arrives, failure must NOT clobber the newer text.
        let mut patch3 = serde_json::Map::new();
        patch3.insert("title".into(), serde_json::json!("Attempt 3"));
        p.task_panel.as_mut().unwrap().set_title("Attempt 3");
        let tok3 = p.begin_task_write("t3", &patch3).expect("attempt 3 token");
        p.task_panel.as_mut().unwrap().set_title("User kept typing");
        p.finish_task_write(&tok3, false);
        assert_eq!(p.task_panel.as_ref().unwrap().live_title(), "User kept typing", "failure does not overwrite newer user typing");
        assert!(p.task_panel.as_ref().unwrap().title_edited(), "newer typing stays marked dirty");
    }

    #[test]
    fn fx_tasks_responsive_edit_back_to_original_after_save() {
        let mut p = many_tasks();
        let orig = p.tasks.iter().find(|t| t.id == "t1").unwrap().title.clone();
        p.select_task(Some("t1".into()));
        let bmp_a = fixloop_draw(&mut p, 800, 600, 52.0);
        let row = task_row(&p, "t1");

        // Edit A -> B, dispatch and ack.
        p.task_panel.as_mut().unwrap().set_title("Completely different title");
        let mut patch = serde_json::Map::new();
        patch.insert("title".into(), serde_json::json!("Completely different title"));
        let tok = p.begin_task_write("t1", &patch).expect("title token");
        p.finish_task_write(&tok, true);
        let bmp_b = fixloop_draw(&mut p, 800, 600, 52.0);
        assert!(!p.task_panel.as_ref().unwrap().title_edited(), "after ack, opened_title matches saved B");

        // Now edit BACK to the original value A without pressing Enter: row must show A, not B.
        p.task_panel.as_mut().unwrap().set_title(&orig);
        assert!(p.task_panel.as_ref().unwrap().title_edited(), "editing back to A after saving B is detected as an edit");
        let bmp_back = fixloop_draw(&mut p, 800, 600, 52.0);
        let mut diff_from_b = 0usize;
        let mut diff_from_a = 0usize;
        for y in (row.y as u32)..(row.cy() as u32) {
            for x in ((row.x + 40.0) as u32)..((row.right() - 12.0) as u32) {
                let i = ((y * bmp_b.width + x) * 4) as usize;
                if bmp_back.pixels[i..i + 3] != bmp_b.pixels[i..i + 3] { diff_from_b += 1; }
                if bmp_back.pixels[i..i + 3] != bmp_a.pixels[i..i + 3] { diff_from_a += 1; }
            }
        }
        assert!(diff_from_b > 0, "editing back to original A changes the row away from saved B");
        assert_eq!(diff_from_a, 0, "editing back to original A matches the original A row pixels");
    }

    #[test]
    fn fx_tasks_responsive_compact_escape_returns_to_list_with_mark() {
        let mut p = many_tasks();
        p.select_task(Some("t1".into()));
        fixloop_draw(&mut p, 620, 560, 52.0);
        assert!(p.task_panel.is_some());

        // Escape with no field focused in compact mode triggers Back (keeps mark + flash).
        p.key(&KeyName::Escape, Mods::default(), None);
        assert!(p.task_panel.is_none(), "Escape in compact detail returns to list");
        assert_eq!(p.task_sel.as_deref(), Some("t1"), "Escape-Back keeps the row marked");
        assert!(p.task_compact_list);
        assert!(p.task_flash.as_ref().is_some_and(|(id, _)| id == "t1"));

        // Reopen, focus the title field, press Escape once to blur, then a second Escape for Back.
        p.select_task(Some("t1".into()));
        fixloop_draw(&mut p, 620, 560, 52.0);
        let pr = p.task_panel.as_ref().unwrap().rect;
        p.press(pr.x + 80.0, pr.y + 72.0, 1);
        p.release(pr.x + 80.0, pr.y + 72.0);
        assert!(p.task_panel.as_ref().unwrap().has_focus());

        p.key(&KeyName::Escape, Mods::default(), None);
        assert!(p.task_panel.is_some(), "first Escape only leaves the title field");
        assert!(!p.task_panel.as_ref().unwrap().has_focus());

        p.key(&KeyName::Escape, Mods::default(), None);
        assert!(p.task_panel.is_none(), "second Escape reaches Back");
        assert_eq!(p.task_sel.as_deref(), Some("t1"));
    }

    #[test]
    fn fx_tasks_responsive_scrolled_rows_never_intercept_quick_add() {
        let mut m150 = Metrics::DEFAULT;
        m150.text_scale = 1.5;
        m150.text *= 1.5;
        m150.text_small *= 1.5;
        m150.text_caption *= 1.5;

        for (label, m) in [("100%", Metrics::DEFAULT), ("150%", m150)] {
            let mut p = many_tasks();
            fixloop_draw_metrics(&mut p, 620, 560, 52.0, &m);
            // Scroll partway past the Overdue header + first row so row 1 straddles list.y.
            p.scroll_to(((32.0 * m.text_scale).round() + 20.0) as f64);
            fixloop_draw_metrics(&mut p, 620, 560, 52.0, &m);

            let add = p.hits.iter().find(|(h, _)| *h == Hit::TaskAdd).unwrap().1;
            for (h, r) in &p.hits {
                if matches!(h, Hit::TaskRow(..) | Hit::TaskBox(..)) {
                    assert!(r.y >= p.scroll_area.y - 0.01, "{label}: hit {h:?} leaked above list viewport");
                    assert!(r.bottom() <= p.scroll_area.bottom() + 0.01, "{label}: hit {h:?} leaked below list viewport");
                }
            }
            // Clicking the bottom half of the quick-add field must focus quick-add, not select/tick a task.
            p.press(add.x + 20.0, add.bottom() - 4.0, 1);
            p.release(add.x + 20.0, add.bottom() - 4.0);
            assert!(p.task_focus, "{label}: clicking quick-add focuses it");
            assert!(p.task_sel.is_none(), "{label}: clicking quick-add must not open a scrolled task");
        }
    }

    #[test]
    fn fx_tasks_responsive_recurring_occurrence_overrides_preserved_until_edited() {
        let mut p = many_tasks();
        // t3 has master priority Normal (2) and master title, but next occurrence overrides priority to High (1).
        let t3 = p.tasks.iter_mut().find(|t| t.id == "t3").unwrap();
        t3.title = "Standup (Room B)".into();
        t3.priority = 1;
        t3.form.title = "Standup".into();
        t3.form.priority = 2;

        p.select_task(Some("t3".into()));
        let bmp = fixloop_draw(&mut p, 800, 600, 52.0);
        let tp = p.task_panel.as_ref().unwrap();
        assert!(!tp.title_edited() && !tp.notes_edited() && !tp.priority_edited(), "opening does not mark fields edited");
        let pal = crate::ui::metrics::Colours::new(false).pal;
        let flag_box = task_flag_rect(&p, "t3").expect("occurrence High-priority flag is preserved on open");
        assert!(has_color_in(&bmp, flag_box, pal.accent, 24), "occurrence High-priority flag paints in accent ink");

        // Explicitly changing priority in the panel overrides the preview and removes the flag.
        p.task_panel.as_mut().unwrap().set_priority(3);
        assert!(p.task_panel.as_ref().unwrap().priority_edited());
        let after = fixloop_draw(&mut p, 800, 600, 52.0);
        assert!(task_flag_rect(&p, "t3").is_none(), "explicit priority edit removes the High-priority flag");
        assert!(!has_color_in(&after, flag_box, pal.accent, 24), "explicit priority edit clears the flag pixels");
    }

    #[test]
    fn fx_tasks_responsive_two_pane_row_click_toggles_closed() {
        let mut p = many_tasks();
        fixloop_draw(&mut p, 1280, 800, 284.0);
        let r1 = task_row(&p, "t1");
        p.press(r1.cx(), r1.cy(), 1);
        p.release(r1.cx(), r1.cy());
        fixloop_draw(&mut p, 1280, 800, 284.0);
        assert!(p.task_panel.is_some());

        let r1_open = task_row(&p, "t1");
        p.press(r1_open.cx(), r1_open.cy(), 1);
        p.release(r1_open.cx(), r1_open.cy());
        fixloop_draw(&mut p, 1280, 800, 284.0);
        assert!(p.task_panel.is_none(), "clicking the already-open row in two-pane mode closes it");
        assert!(p.task_sel.is_none());
    }

    #[test]
    fn fx_tasks_responsive_compact_detail_wheel_preserves_list_scroll() {
        let mut p = many_tasks();
        fixloop_draw(&mut p, 620, 560, 52.0);
        p.scroll_to(140.0);
        fixloop_draw(&mut p, 620, 560, 52.0);
        let saved = p.scroll;
        assert!(saved > 0.0);

        p.select_task(Some("t6".into()));
        fixloop_draw(&mut p, 620, 560, 52.0);
        // Wheel before moving pointer over the detail panel (tp.ptr is still (0, 0)): must NOT reset p.scroll.
        p.wheel(0.0, 48.0);
        assert_eq!(p.scroll, saved, "wheeling in compact detail never clobbers saved list scroll");

        p.back_from_task_panel();
        fixloop_draw(&mut p, 620, 560, 52.0);
        assert_eq!(p.scroll, saved, "Back restores the exact saved list scroll");
    }

    #[test]
    fn fx_tasks_responsive_deep_nesting_keeps_220px_title_allowance() {
        let mut p = with_tasks();
        p.set_view(View::Tasks);
        let base = p.tasks[0].clone();
        let flat: Vec<TaskItem> = (0..5).map(|d| {
            let mut t = base.clone();
            t.id = format!("n{d}");
            t.title = format!("A very long deeply nested task title at depth {d} that must stay readable");
            t.due = "Overdue \u{00b7} 7 Dec".into();
            t.due_tone = 2;
            t.priority = 1;
            t.form.uid = format!("u{d}");
            t.form.parent = if d == 0 { String::new() } else { format!("u{}", d - 1) };
            t.form.title = t.title.clone();
            t.form.priority = 1;
            t
        }).collect();
        p.tasks = crate::cal_extra::nest_tasks(flat);
        assert_eq!(p.tasks.iter().find(|t| t.id == "n4").unwrap().depth, 4, "nest_tasks assigns depth 4");
        // Exact minimum two-pane content width: 664 px (324 px list + 340 px detail) with side = 52 px.
        p.select_task(Some("n0".into()));
        fixloop_draw(&mut p, 716, 600, 52.0);
        assert_eq!(p.scroll_area.w, 324.0);
        let r0 = task_row(&p, "n0");
        let r4 = task_row(&p, "n4");
        let tick0 = p.hits.iter().find(|(h, _)| matches!(h, Hit::TaskBox(id, _) if id == "n0")).unwrap().1;
        let tick4 = p.hits.iter().find(|(h, _)| matches!(h, Hit::TaskBox(id, _) if id == "n4")).unwrap().1;
        assert!(tick4.x > tick0.x, "depth-4 row is actually indented relative to depth-0 ({} vs {})", tick4.x, tick0.x);
        // Circle right edge is tick4.x + 6 + 16 = tick4.x + 22; title starts 12 px after that; right pad is 12 px.
        let title_x = tick4.x + 22.0 + 12.0;
        let title_w = (r4.right() - 12.0) - title_x;
        assert!(title_w >= 220.0 - 0.5, "depth-4 task at 324 px list keeps >= 220 px for title (got {title_w})");
        assert!(r0.w > 0.0);
    }

    #[test]
    fn fx_tasks_responsive_thresholds_dark_mode_and_flash_lifecycle() {
        // Exact threshold boundaries.
        assert!(compact_task_pane(663.0));
        assert!(!compact_task_pane(664.0));
        assert!(stack_task_rows(439.0, 1.0));
        assert!(!stack_task_rows(440.0, 1.0));
        assert!(stack_task_rows(659.0, 1.5));
        assert!(!stack_task_rows(660.0, 1.5));

        // Dark mode: accent bar and High-priority flag draw with dark brand accent (#dc7b53).
        let mut p = many_tasks();
        p.select_task(Some("t1".into()));
        let dark_cols = crate::ui::metrics::Colours::new(true);
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        p.draw(&mut painter, &dark_cols, Rect::new(0.0, 40.0, 52.0, 560.0),
            Rect::new(52.0, 40.0, 748.0, 560.0), Rect::new(0.0, 0.0, 800.0, 600.0), &Metrics::DEFAULT, false);
        let r1 = task_row(&p, "t1");
        assert!(has_color_in(&bmp, Rect::new(r1.x, r1.y + 10.0, 4.0, r1.h - 20.0), dark_cols.pal.accent, 18), "dark mode draws accent bar");
        let dark_flag = task_flag_rect(&p, "t1").expect("dark mode lays out High-priority flag");
        assert!(has_color_in(&bmp, dark_flag, dark_cols.pal.accent, 24), "dark mode draws High-priority flag");

        // Flash expiry: once elapsed >= 1.6 s, drawing clears task_flash.
        p.back_from_task_panel();
        p.task_flash = Some(("t1".into(), std::time::Instant::now() - std::time::Duration::from_secs(2)));
        fixloop_draw(&mut p, 620, 560, 52.0);
        assert!(p.task_flash.is_none(), "expired flash clears itself on draw");

        // Reduced motion: inside a non-animating frame, flash clears immediately and schedules no redraw.
        p.select_task(Some("t1".into()));
        fixloop_draw(&mut p, 620, 560, 52.0);
        p.back_from_task_panel();
        assert!(p.task_flash.is_some());
        crate::ui::kit::begin_frame(std::time::Instant::now(), false, false);
        fixloop_draw(&mut p, 620, 560, 52.0);
        let next = crate::ui::kit::end_frame();
        assert!(p.task_flash.is_none(), "reduced motion clears flash immediately");
        assert!(next.is_none(), "reduced motion schedules no animation frame");
    }

    fn drawn_at(p: &mut Page, w: u32, h: u32, text_scale: f32, dark: bool) {
        let mut bitmap = mdshared_text::Bitmap::new(w, h);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let mut m = Metrics::DEFAULT;
        m.text_scale = text_scale;
        m.text *= text_scale;
        m.text_small *= text_scale;
        m.text_caption *= text_scale;
        m.text_title *= text_scale;
        let side_w = if w <= 640 { 0.0 } else { 260.0 };
        let content = Rect::new(side_w, 40.0, w as f32 - side_w, h as f32 - 40.0);
        p.draw(&mut painter, &crate::ui::metrics::Colours::new(dark), Rect::new(0.0, 40.0, side_w, h as f32 - 40.0),
            content, Rect::new(0.0, 0.0, w as f32, h as f32), &m, false);
    }

    #[test]
    fn meeting_card_in_person_room_actions_and_no_join() {
        let mut p = with_event(None);
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::minutes(90);
        p.occs[0].location = "Room 2, third floor".into();
        drawn(&mut p);
        p.click_event("e", 1);
        drawn(&mut p);
        assert!(p.preview.as_ref().unwrap().location_area.is_some(), "room text is selectable");
        assert!(!p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::Join))));
        assert!(!p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::CopyLink))));
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::OpenMap))));
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::CopyRoom))));
        assert!(matches!(p.preview_action(PreviewAction::OpenMap), Act::OpenMap(r) if r == "Room 2, third floor"));
        assert!(matches!(p.preview_action(PreviewAction::CopyRoom), Act::CopyText { text, said } if text == "Room 2, third floor" && said == "Address copied"));
    }

    #[test]
    fn meeting_card_online_invitation_rsvp_and_join_stays_after_decline() {
        let mut p = with_event(Some("needs-action"));
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        p.details = Some(Details {
            id: "e".into(), title: "Portfolio review".into(), calendar: "Work".into(),
            meeting_link: Some("https://meet.example.com/portfolio-review".into()),
            rsvp: Some("needs-action".into()),
            organiser: Some(("Ada Fernwood".into(), false)),
            other_guests: vec!["Basil Quarry".into(), "Delia Marsh".into(), "Lena Sorrel".into(), "Juno Ashby".into(), "Ivo Reed".into()],
            guests_line: "5 guests: 3 accepted, 1 maybe, 1 waiting".into(),
            editable: true,
            ..Details::default()
        });
        drawn(&mut p);
        p.click_event("e", 1);
        drawn(&mut p);
        for action in [PreviewAction::Join, PreviewAction::CopyLink, PreviewAction::Rsvp(0), PreviewAction::Rsvp(1), PreviewAction::Rsvp(2), PreviewAction::Edit, PreviewAction::Duplicate, PreviewAction::Delete] {
            assert!(p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(action))), "missing {action:?}");
        }
        assert!(matches!(p.preview_action(PreviewAction::CopyLink), Act::CopyText { text, said } if text == "https://meet.example.com/portfolio-review" && said == "Meeting link copied"));
        assert!(matches!(p.preview_action(PreviewAction::Rsvp(2)), Act::Rsvp(id, st, None, 2) if id == "e" && st == "declined"));
        assert!(p.preview.is_some(), "answering keeps the card open so the new status shows");
        // After declining, Join stays available
        p.details.as_mut().unwrap().rsvp = Some("declined".into());
        p.rsvp_of.insert("e".into(), "declined".into());
        drawn(&mut p);
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::Join))));
    }

    #[test]
    fn meeting_card_hybrid_puts_join_above_room_and_plain_event_has_no_box() {
        let mut p = with_event(None);
        p.details = None;
        p.set_view(View::Week);
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        p.occs[0].location = "North Building, Level 3, Conference Room 14".into();
        p.card_meta.insert("e".into(), CardMeta {
            location: "North Building, Level 3, Conference Room 14".into(),
            meeting_link: Some("https://meet.example.com/design-call".into()),
            organiser: Some(("Robin Ashgrove".into(), true)),
            other_guests: vec!["Ada Fernwood".into(), "Basil Quarry".into()],
            guest_count: 2,
            guests_line: "2 guests: 1 accepted, 1 waiting".into(),
        });
        drawn(&mut p);
        p.click_event("e", 1);
        drawn(&mut p);
        let join_r = p.hits.iter().find(|(h, _)| *h == Hit::Preview(Some(PreviewAction::Join))).unwrap().1;
        let loc_r = p.preview.as_ref().unwrap().location_area.unwrap().rect;
        assert!(join_r.bottom() <= loc_r.y, "Join ({join_r:?}) should sit above the room ({loc_r:?})");
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::Preview(Some(PreviewAction::Rsvp(_))))), "organiser sees no reply buttons");

        // Plain event without room or link has no next-action box
        p.close_preview();
        p.occs[0].location = "".into();
        p.card_meta.clear();
        p.details = None;
        drawn(&mut p);
        p.click_event("e", 1);
        drawn(&mut p);
        for absent in [PreviewAction::Join, PreviewAction::CopyLink, PreviewAction::OpenMap, PreviewAction::CopyRoom] {
            assert!(!p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(absent))), "unexpected {absent:?}");
        }
    }

    #[test]
    fn meeting_card_read_only_hides_edit_delete_and_add_note() {
        let mut p = with_event(None);
        p.set_view(View::Week);
        p.cals[0].writable = false;
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        drawn(&mut p);
        p.click_event("e", 1);
        drawn(&mut p);
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::Duplicate))));
        assert!(!p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::Edit))));
        assert!(!p.hits.iter().any(|(h, _)| *h == Hit::Preview(Some(PreviewAction::Delete))));
        p.preview_action(PreviewAction::More);
        let labels = p.ctx_labels();
        assert!(!labels.iter().any(|l| l.contains("Add a note")));
        assert!(!labels.iter().any(|l| l.starts_with("Edit")));
        assert!(!labels.iter().any(|l| l.starts_with("Delete")));
    }

    #[test]
    fn hover_card_runs_next_actions_and_promotes_on_body_click() {
        let mut p = with_event(Some("needs-action"));
        p.sel = None;
        p.details = None;
        p.set_view(View::Week);
        p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        p.occs[0].location = "Room 2, third floor".into();
        p.card_meta.insert("e".into(), CardMeta {
            location: "Room 2, third floor".into(),
            meeting_link: Some("https://meet.example.com/standup".into()),
            organiser: Some(("Ada Fernwood".into(), false)),
            other_guests: vec!["Basil Quarry".into()],
            guest_count: 1,
            guests_line: "1 guest: 1 accepted".into(),
        });
        drawn(&mut p);
        let ev_r = p.hits.iter().find(|(h, _)| *h == Hit::Event("e".into())).unwrap().1;
        p.pointer_move(ev_r.cx(), ev_r.cy());
        drawn(&mut p);
        let card = p.peek_rect.expect("hover card drawn");
        let join_r = p.hits.iter().find(|(h, _)| *h == Hit::Peek(Some(PeekAction::Join))).unwrap().1;
        assert!(card.contains(join_r.cx(), join_r.cy()));
        p.press(join_r.cx(), join_r.cy(), 1);
        assert!(matches!(p.release(join_r.cx(), join_r.cy()), Act::OpenMeeting(url) if url == "https://meet.example.com/standup"));
        let copy_r = p.hits.iter().find(|(h, _)| *h == Hit::Peek(Some(PeekAction::CopyRoom))).unwrap().1;
        p.press(copy_r.cx(), copy_r.cy(), 1);
        assert!(matches!(p.release(copy_r.cx(), copy_r.cy()), Act::CopyText { text, .. } if text == "Room 2, third floor"));
        let map_r = p.hits.iter().find(|(h, _)| *h == Hit::Peek(Some(PeekAction::OpenMap))).unwrap().1;
        p.press(map_r.cx(), map_r.cy(), 1);
        assert!(matches!(p.release(map_r.cx(), map_r.cy()), Act::OpenMap(room) if room == "Room 2, third floor"));

        // Clicking the hover card body (top-left title area, not a button) opens the persistent click card
        p.press(card.x + 20.0, card.y + 18.0, 1);
        assert!(p.preview.is_some());
        assert!(p.peek.is_none());
    }

    #[test]
    fn meeting_card_rsvp_asks_scope_for_recurring_occurrence() {
        let mut p = with_event(Some("needs-action"));
        p.set_view(View::Week);
        p.occs[0].id = "e|2026-11-25T10:00:00".into();
        p.occs[0].base = "e".into();
        p.occs[0].rid = Some("2026-11-25T10:00:00".into());
        p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
        p.occs[0].end = p.occs[0].start + Duration::hours(1);
        p.rsvp_of.insert("e|2026-11-25T10:00:00".into(), "needs-action".into());
        p.details = None;
        drawn(&mut p);
        p.click_event("e|2026-11-25T10:00:00", 1);
        drawn(&mut p);
        assert!(matches!(p.preview_action(PreviewAction::Rsvp(2)), Act::Redraw));
        assert!(p.has_ask(), "recurring occurrence RSVP asks This event vs All events");
        assert!(p.scope_refusal(1).is_some(), "following scope is refused for RSVP");
        assert!(matches!(p.answer_scope(0), Act::Rsvp(id, st, None, 0) if id == "e|2026-11-25T10:00:00" && st == "declined"));
        // All events scope when master allows RSVP
        p.click_event("e|2026-11-25T10:00:00", 1);
        drawn(&mut p);
        assert!(matches!(p.preview_action(PreviewAction::Rsvp(0)), Act::Redraw));
        assert!(matches!(p.answer_scope(2), Act::Rsvp(id, st, None, 2) if id == "e|2026-11-25T10:00:00" && st == "accepted"));

        // When user cannot answer the master (occurrence-only attendee), "All events" is hidden and refused
        p.rsvp_master_ok.insert("e".into(), false);
        p.click_event("e|2026-11-25T10:00:00", 1);
        drawn(&mut p);
        assert!(matches!(p.preview_action(PreviewAction::Rsvp(2)), Act::Redraw));
        drawn(&mut p);
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::ScopeOpt(0)), "This event option shown");
        assert!(!p.hits.iter().any(|(h, _)| *h == Hit::ScopeOpt(2)), "All events hidden when master cannot be answered");
        assert!(p.scope_refusal(2).is_some(), "All events refused");
    }

    #[test]
    fn meeting_card_online_only_has_no_room_row_and_override_room_updates_both_cards() {
        let mut p = with_event(None);
        p.sel = None;
        p.details = None;
        p.set_view(View::Week);
        p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
        let d0 = p.today;
        let d1 = d0 + Duration::days(1);
        // Online-only event whose Occ.location fell back to virtual URI: cards must NOT show a room/map row
        let mut online = ev("o1", d0, 10, 0, 60);
        online.location = "https://meet.example.com/only".into();
        // Rescheduled occurrence with overridden physical room "Room 9" (Occ.location still stale "Room 2")
        let mut occ = ev("s|occ1", d1, 10, 0, 60);
        occ.base = "s".into();
        occ.rid = Some("occ1".into());
        occ.location = "Room 2".into();
        p.occs = vec![online, occ];
        p.card_meta.insert("o1".into(), CardMeta {
            location: String::new(),
            meeting_link: Some("https://meet.example.com/only".into()),
            ..Default::default()
        });
        p.card_meta.insert("s|occ1".into(), CardMeta {
            location: "Room 9".into(),
            ..Default::default()
        });
        drawn(&mut p);

        // Online-only hover card: Join + CopyLink, NO room / map / copy-address
        let r_on = p.hits.iter().find(|(h, _)| *h == Hit::Event("o1".into())).unwrap().1;
        p.pointer_move(r_on.cx(), r_on.cy());
        drawn(&mut p);
        assert!(p.hits.iter().any(|(h, _)| *h == Hit::Peek(Some(PeekAction::Join))));
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::Peek(Some(PeekAction::OpenMap | PeekAction::CopyRoom)))));

        // Online-only click card: authoritative physical_location = Some("") suppresses room row
        p.unpeek();
        p.details = Some(Details {
            id: "o1".into(), title: "Remote".into(),
            physical_location: Some(String::new()),
            meeting_link: Some("https://meet.example.com/only".into()),
            editable: true,
            ..Details::default()
        });
        p.click_event("o1", 1);
        drawn(&mut p);
        assert!(p.preview.as_ref().unwrap().location_area.is_none(), "online-only meeting has no room text area");
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::Preview(Some(PreviewAction::OpenMap | PreviewAction::CopyRoom)))));

        // Override room "Room 9": hover and click cards both copy & map "Room 9"
        p.close_preview();
        p.details = None;
        drawn(&mut p);
        let r_occ = p.hits.iter().find(|(h, _)| *h == Hit::Event("s|occ1".into())).unwrap().1;
        p.pointer_move(r_occ.cx(), r_occ.cy());
        drawn(&mut p);
        assert!(matches!(p.peek_action(PeekAction::CopyRoom), Act::CopyText { text, .. } if text == "Room 9"));
        assert!(matches!(p.peek_action(PeekAction::OpenMap), Act::OpenMap(r) if r == "Room 9"));

        p.unpeek();
        p.details = Some(Details {
            id: "s|occ1".into(), title: "Sync".into(),
            location: "Room 9".into(), physical_location: Some("Room 9".into()),
            editable: true,
            ..Details::default()
        });
        p.click_event("s|occ1", 1);
        drawn(&mut p);
        assert_eq!(p.preview.as_ref().unwrap().location.text(), "Room 9");
        assert!(matches!(p.preview_action(PreviewAction::CopyRoom), Act::CopyText { text, .. } if text == "Room 9"));
        assert!(matches!(p.preview_action(PreviewAction::OpenMap), Act::OpenMap(r) if r == "Room 9"));
    }

    #[test]
    fn meeting_card_per_occurrence_links_replaced_and_removed_on_both_cards() {
        let mut p = with_event(None);
        p.sel = None;
        p.details = None;
        p.set_view(View::Week);
        p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
        let d0 = p.today;
        let d1 = d0 + Duration::days(1);
        let d2 = d0 + Duration::days(2);
        let mut o1 = ev("s|occ1", d0, 10, 0, 60); o1.base = "s".into(); o1.rid = Some("occ1".into());
        let mut o2 = ev("s|occ2", d1, 10, 0, 60); o2.base = "s".into(); o2.rid = Some("occ2".into());
        let mut o3 = ev("s|occ3", d2, 10, 0, 60); o3.base = "s".into(); o3.rid = Some("occ3".into());
        p.occs = vec![o1, o2, o3];
        p.card_meta.insert("s".into(), CardMeta { meeting_link: Some("https://meet.example.com/master".into()), ..Default::default() });
        p.card_meta.insert("s|occ1".into(), CardMeta { meeting_link: Some("https://meet.example.com/orig".into()), ..Default::default() });
        p.card_meta.insert("s|occ2".into(), CardMeta { meeting_link: Some("https://meet.example.com/rescheduled".into()), ..Default::default() });
        p.card_meta.insert("s|occ3".into(), CardMeta { meeting_link: None, ..Default::default() });

        drawn(&mut p);
        // Hover on occ2 uses its replaced link, not master or occ1
        let r2 = p.hits.iter().find(|(h, _)| *h == Hit::Event("s|occ2".into())).unwrap().1;
        p.pointer_move(r2.cx(), r2.cy());
        drawn(&mut p);
        assert!(matches!(p.peek_action(PeekAction::Join), Act::OpenMeeting(u) if u == "https://meet.example.com/rescheduled"));
        assert!(matches!(p.peek_action(PeekAction::CopyLink), Act::CopyText { text, .. } if text == "https://meet.example.com/rescheduled"));

        // Hover on occ3 (removed link) shows NO Join or CopyLink button
        p.unpeek();
        let r3 = p.hits.iter().find(|(h, _)| *h == Hit::Event("s|occ3".into())).unwrap().1;
        p.pointer_move(r3.cx(), r3.cy());
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::Peek(Some(PeekAction::Join | PeekAction::CopyLink)))));

        // Click card on occ3 with merged Details { meeting_link: None } is authoritative (no fallback to master)
        p.unpeek();
        p.details = Some(Details { id: "s|occ3".into(), title: "Standup".into(), meeting_link: None, editable: true, ..Details::default() });
        p.click_event("s|occ3", 1);
        drawn(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| matches!(h, Hit::Preview(Some(PreviewAction::Join | PreviewAction::CopyLink)))));
        assert!(matches!(p.preview_action(PreviewAction::Join), Act::Redraw));
    }

    #[test]
    fn meeting_card_fits_smallest_window_and_150_percent_text() {
        for dark in [false, true] {
            for (w, h, scale) in [(520, 480, 1.0), (520, 480, 1.5), (1200, 800, 1.5)] {
                let mut p = with_event(Some("needs-action"));
                p.set_view(View::Week);
                p.apply_prefs(&CalPrefs { hover_delay: 0, ..prefs() }, false);
                p.occs[0].start = p.today.and_hms_opt(10, 0, 0).unwrap();
                p.occs[0].end = p.occs[0].start + Duration::hours(1);
                p.occs[0].location = "North Building, Level 3, Conference Room 14, West Wing".into();
                p.details = Some(Details {
                    id: "e".into(), title: "Design call with a long title".into(), calendar: "Work".into(),
                    meeting_link: Some("https://meet.example.com/design-call".into()),
                    rsvp: Some("needs-action".into()),
                    organiser: Some(("Ada Fernwood".into(), false)),
                    other_guests: vec!["Basil Quarry".into(), "Delia Marsh".into(), "Lena Sorrel".into()],
                    guests_line: "3 guests: 1 accepted, 1 maybe, 1 waiting".into(),
                    notes: "Dry run of the new onboarding flow, then the open questions and follow-up actions.".into(),
                    editable: true,
                    ..Details::default()
                });
                p.card_meta.insert("e".into(), CardMeta {
                    location: "North Building, Level 3, Conference Room 14, West Wing".into(),
                    meeting_link: Some("https://meet.example.com/design-call".into()),
                    organiser: Some(("Ada Fernwood".into(), false)),
                    other_guests: vec!["Basil Quarry".into(), "Delia Marsh".into(), "Lena Sorrel".into()],
                    guest_count: 3,
                    guests_line: "3 guests: 1 accepted, 1 maybe, 1 waiting".into(),
                });

                // Hover card stays in bounds
                p.sel = None;
                let saved_details = p.details.take();
                drawn_at(&mut p, w, h, scale, dark);
                let ev_r = p.hits.iter().find(|(h, _)| *h == Hit::Event("e".into())).unwrap().1;
                p.pointer_move(ev_r.cx(), ev_r.cy());
                drawn_at(&mut p, w, h, scale, dark);
                let peek = p.peek_rect.expect("hover card");
                assert!(peek.x >= p.content.x && peek.right() <= p.content.right() + 0.5, "dark={dark} {w}x{h} @{scale}: peek {peek:?} outside {:?}", p.content);
                assert!(peek.y >= p.content.y && peek.bottom() <= p.content.bottom() + 0.5, "dark={dark} {w}x{h} @{scale}: peek {peek:?} outside {:?}", p.content);

                // Click card stays in bounds and footer buttons fit without overlapping
                p.unpeek();
                p.details = saved_details;
                p.click_event("e", 1);
                drawn_at(&mut p, w, h, scale, dark);
                let (card, body_area, body_height) = {
                    let pv = p.preview.as_ref().unwrap();
                    (pv.rect, pv.body_area, pv.body_height)
                };
                let bounds = p.content.inset(8.0);
                assert!(card.x >= bounds.x - 0.5 && card.right() <= bounds.right() + 0.5, "dark={dark} {w}x{h} @{scale}: card {card:?} outside {bounds:?}");
                assert!(card.y >= bounds.y - 0.5 && card.bottom() <= bounds.bottom() + 0.5, "dark={dark} {w}x{h} @{scale}: card {card:?} outside {bounds:?}");
                let foot: Vec<Rect> = [PreviewAction::Edit, PreviewAction::Duplicate, PreviewAction::Delete].into_iter()
                    .map(|a| p.hits.iter().find(|(hit, _)| *hit == Hit::Preview(Some(a))).unwrap().1).collect();
                for r in &foot {
                    assert!(r.x >= card.x && r.right() <= card.right() + 0.5 && r.bottom() <= card.bottom() + 0.5, "dark={dark} {w}x{h} @{scale}: foot btn {r:?} outside {card:?}");
                }
                assert!(foot[0].right() <= foot[1].x + 0.5 && foot[1].right() <= foot[2].x + 0.5, "dark={dark} {w}x{h} @{scale}: foot buttons overlap: {foot:?}");

                // Every body hit rectangle is constrained strictly inside the visible body_area
                for (hit, r) in &p.hits {
                    if matches!(hit, Hit::Preview(Some(PreviewAction::Join | PreviewAction::CopyLink | PreviewAction::OpenMap | PreviewAction::CopyRoom | PreviewAction::Rsvp(_)))) {
                        assert!(r.y >= body_area.y - 0.5 && r.bottom() <= body_area.bottom() + 0.5,
                            "dark={dark} {w}x{h} @{scale}: body hit {hit:?} {r:?} escapes {body_area:?}");
                    }
                }

                // At 520x480 @ 150%, body overflows -> wheel scrolls instead of closing preview, and Tab keeps focus visible
                if w == 520 && h == 480 && scale > 1.2 {
                    assert!(body_height > body_area.h, "dark={dark}: expected tall card body ({body_height}) > view ({})", body_area.h);
                    p.pointer_move(card.cx(), body_area.cy());
                    assert!(matches!(p.wheel(0.0, 60.0), Act::Redraw));
                    assert!(p.preview.is_some(), "wheel over scrollable preview must scroll, not close");
                    assert!(p.preview.as_ref().unwrap().scroll > 0.0, "preview body scrolled down");
                    // Tab to a body button scrolled out of view brings it back into view
                    p.preview.as_mut().unwrap().scroll = body_height;
                    drawn_at(&mut p, w, h, scale, dark);
                    let scrolled_bottom = p.preview.as_ref().unwrap().scroll;
                    let join_top = p.preview.as_ref().unwrap().focus_spans.iter().find(|(a, _, _)| *a == PreviewAction::Join).unwrap().1;
                    p.preview.as_mut().unwrap().focus = Some(PreviewAction::Close);
                    p.key(&KeyName::Tab, Mods::default(), None);
                    assert_eq!(p.preview.as_ref().unwrap().focus, Some(PreviewAction::Join));
                    assert!(p.preview.as_ref().unwrap().scroll < scrolled_bottom && p.preview.as_ref().unwrap().scroll <= join_top + 0.5,
                        "Tab scrolled focused Join control back into view (scroll={}, join_top={join_top})", p.preview.as_ref().unwrap().scroll);
                }
            }
        }
    }
}
