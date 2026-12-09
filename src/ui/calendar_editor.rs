//! The event editor dialog (mockup `cal-event-editor.html`, Bulwark components/calendar/
//! event-modal.tsx): title and calendar, all day, start and end (the toolkit's date picker with
//! its time field), repeat, reminders, location, guests, notes, and the footer (Delete, Show as,
//! Cancel, Save). It builds a `cal_editor::Form`; what a save writes is `cal_editor`'s
//! (`build_data`, `save_scoped`), run by the window (`window/calendar_view.rs`).
//!
//! The custom repeat has its own small dialog over this one (every N units, the weekdays, the
//! day of the month or the nth weekday, how it ends). The guests are the toolkit's `TokenField`
//! (chips inside the field's frame) with suggestions from the contacts and the people written to
//! (`recipients::suggest`).
//!
//! Not here: the time zone picker (the mockup cuts it: a new event is in the local zone; an event in another zone keeps it and the editor says so, with "Your time") and "Add
//! video call" (the mockup draws it, but nothing in the app or the server says what link it
//! would add, so it would do nothing).

use crate::ui::tokens as tk;
use crate::ui::textin::UndoPass;
use super::calendar_page::Act;
use super::icons;
use super::metrics::Metrics;
use crate::cal_editor::{self as ce, Form, Person};
use crate::recurrence::Rule;
use crate::recipients::{Sources, Suggestion};
use crate::reminders::{self, EdRow, Row};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};
use mdshared_ui::controls::button;
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::ChoiceLook;
use mdshared_ui::controls::field::{self, FramedField};
use super::calendar_dropdown::{self, Drop, Route, Stop};
use mdshared_ui::dropdown::InputOutcome;
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::datepicker::{self, CalendarHit, Date, DatePicker, Labels, Outcome, Time, TimeList};
use mdshared_ui::focus::draw_ring;
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::overlay;
use mdshared_ui::theme::Palette;
use mdshared_ui::tokenfield::{self, TokenField};
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::textfield::FieldInput;
use crate::ui::textin::{self, Field, Slot};
use mdshared_ui::toggle::{self, Toggle};
use serde_json::{Map, Value};
use std::rc::Rc;

/// The list of times under a start or end time: every quarter of an hour (a 15 minute step), on
/// the 24-hour clock the field shows.
fn time_list() -> TimeList { TimeList::new().with_step(15) }

const W: f32 = 760.0;
const ROW: f32 = 32.0;
const GAP: f32 = 16.0;
const NOTES_H: f32 = 56.0;
const CUST_W: f32 = 440.0;

const REPEATS: [&str; 5] = ["Does not repeat", "Daily", "Weekly", "Monthly", "Yearly"];
const UNITS: [&str; 4] = ["days", "weeks", "months", "years"];
const ENDS: [&str; 3] = ["Never", "On a date", "After"];
const DAY_LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
/// The reminder choices: (amount, unit) as `reminders::Row` reads them.
const PRESETS: [(i64, i32); 10] = [(0, 0), (5, 1), (10, 1), (15, 1), (30, 1), (1, 2), (2, 2), (1, 3), (2, 3), (1, 4)];

/// What a save hands the window: the form, the event it edits and the occurrence it was opened on.
#[derive(Clone, Debug)]
pub struct Out {
    pub form: Form,
    /// The event as the window holds it (None: a new event).
    pub event: Option<Value>,
    /// The occurrence opened: (recurrence id, start, end) on the event's own clock.
    pub occ: Option<(String, NaiveDateTime, NaiveDateTime)>,
    /// The occurrence's id as the views name it.
    pub id: Option<String>,
    /// The event repeats: a save asks which occurrences.
    pub series: bool,
}

/// What the editor asks of the page.
#[derive(Clone, Debug, PartialEq)]
pub enum EdAct {
    None,
    Redraw,
    Close,
    Save,
    /// Delete the event (its occurrence id).
    Delete(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Foc { None, Title, StartDate, StartTime, EndDate, EndTime, Location, Guests, Notes }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EHit {
    Title, Cal, AllDay, Start, End, Repeat, Reminder(usize), RemoveReminder(usize), AddReminder, AddReminderButton, Location, Guests, Notes, Send,
    Delete, FreeBusy, Cancel, Save, Backdrop, Sugg(usize),
    // the custom repeat dialog
    CustBackdrop, CustCard, CN, CUnit, CDay(usize), CMonth, CEnds, CUntil, CCount, CCancel, CDone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DropKind { Calendar, Repeat, Reminder(Option<usize>), AddReminderButton, FreeBusy, CUnit, CMonth, CEnds }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CFoc { None, N, Count, Until }

/// The custom repeat dialog's fields (what `Rule` holds, as the person sets it).
struct Cust {
    n: FramedField,
    unit: usize,
    /// Monday first.
    days: [bool; 7],
    /// Monthly: on the nth weekday of the month instead of the day number.
    nth: bool,
    ends: usize,
    until: DatePicker,
    count: FramedField,
    /// The pointer's editing of `n` and `count` (`ui::textin`).
    n_in: FieldInput,
    count_in: FieldInput,
    focus: CFoc,
    start: NaiveDateTime,
}

impl Cust {
    fn new(rule: Option<&Rule>, start: NaiveDateTime) -> Cust {
        let wd = start.weekday().num_days_from_monday() as usize;
        let mut days = [false; 7];
        let mut c = Cust {
            n: plain("1", "1"), unit: 1, days, nth: false, ends: 0, until: DatePicker::new(Some(date_of(start.date() + Duration::days(30)))),
            count: plain("1", "10"), n_in: textin::input("mdmail.field.cal-repeat-n"), count_in: textin::input("mdmail.field.cal-repeat-count"), focus: CFoc::N, start,
        };
        if let Some(r) = rule {
            c.n.field_mut().set_text(&r.interval.to_string());
            c.unit = match r.freq.as_str() { "daily" => 0, "weekly" => 1, "monthly" => 2, "yearly" => 3, _ => 1 };
            for (d, _) in &r.by_day { days[d.num_days_from_monday() as usize] = true; }
            c.nth = r.nth_day().is_some();
            if let Some(n) = r.count { c.ends = 2; c.count.field_mut().set_text(&n.to_string()); }
            else if let Some(u) = r.until { c.ends = 1; c.until = DatePicker::new(Some(date_of(u.date()))); }
        }
        if c.unit == 1 && !days.iter().any(|d| *d) { days[wd] = true; }
        c.days = days;
        c
    }

    fn number(f: &FramedField, max: i64) -> i64 { f.text().trim().parse::<i64>().unwrap_or(1).clamp(1, max) }

    /// The rule the fields give (Bulwark's custom recurrence editor).
    fn rule(&self) -> Rule {
        let mut r = Rule::simple(["daily", "weekly", "monthly", "yearly"][self.unit.min(3)]);
        r.interval = Self::number(&self.n, 999);
        let wd = self.start.weekday();
        match self.unit {
            1 => {
                let mut d: Vec<(chrono::Weekday, Option<i64>)> = (0..7).filter(|i| self.days[*i]).map(|i| (weekday_at(i), None)).collect();
                if d.is_empty() { d.push((wd, None)); }
                r.by_day = d;
            }
            2 => {
                if self.nth { r.by_day = vec![(wd, Some(nth_of(self.start.date())))]; } else { r.by_month_day = vec![self.start.day() as i64]; }
            }
            _ => {}
        }
        match self.ends {
            1 => { r.until = self.until.date().map(|d| naive_date(d).and_time(self.start.time())); }
            2 => r.count = Some(Self::number(&self.count, 9999)),
            _ => {}
        }
        r
    }
}

fn weekday_at(i: usize) -> chrono::Weekday { [chrono::Weekday::Mon, chrono::Weekday::Tue, chrono::Weekday::Wed, chrono::Weekday::Thu, chrono::Weekday::Fri, chrono::Weekday::Sat, chrono::Weekday::Sun][i.min(6)] }

/// Which of its weekday in the month a date is: 1 to 4, or -1 for the last (the fifth).
fn nth_of(d: NaiveDate) -> i64 { let n = (d.day() as i64 - 1) / 7 + 1; if n >= 5 || d.day() + 7 > days_in_month(d) { -1 } else { n } }
fn days_in_month(d: NaiveDate) -> u32 {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).map(|n| (n - Duration::days(1)).day()).unwrap_or(28)
}
fn nth_name(n: i64) -> &'static str { match n { -1 => "last", 1 => "first", 2 => "second", 3 => "third", _ => "fourth" } }

pub(super) const GRANT_REVOKED: &str = "You no longer have access to this shared calendar. Your edits are still here.";

/// "Custom repeat" over the editor: an ordinary question, Cancel then Done in the accent, under
/// the lighter scrim of a dialog over a dialog.
pub(super) fn custom_repeat_dialog(rows: usize) -> super::dialog::Dialog {
    super::dialog::Dialog::new("Custom repeat", "").width(CUST_W).nested().content(rows as f32 * (ROW + GAP) + 4.0)
        .button(super::dialog::Role::Cancel, "Cancel").button(super::dialog::Role::Primary, "Done")
}

/// The event editor: no title of its own (its first row is the title field), Cancel then Save in
/// the accent; Delete, Show as busy and the rest of the footer are the editor's own, at its left.
pub(super) fn event_dialog(content_h: f32, label: &str) -> super::dialog::Dialog {
    super::dialog::Dialog::new("", "").width(W).content(content_h)
        .button(super::dialog::Role::Cancel, "Cancel").button(super::dialog::Role::Primary, label)
}

pub struct Editor {
    initial: Option<Form>,
    event: Option<Value>,
    occ: Option<(String, NaiveDateTime, NaiveDateTime)>,
    occ_id: Option<String>,
    series: bool,
    title: FramedField,
    location: FramedField,
    pub notes: TextArea,
    pub notes_rect: Rect,
    send: bool,
    guest_tf: TokenField,
    guest_layout: tokenfield::Layout,
    guest_frame: Rect,
    /// The pointer's editing of the title, the place and the guests' text (`ui::textin`).
    title_in: FieldInput,
    location_in: FieldInput,
    guest_in: FieldInput,
    guests: Vec<Person>,
    sources: Option<Rc<Sources>>,
    sug: Vec<Suggestion>,
    sug_at: usize,
    sug_for: String,
    cust: Option<Box<Cust>>,
    organizer: bool,
    organizer_email: String,
    cals: Vec<(String, String, Rgb)>,
    cal: usize,
    all_day: Toggle,
    start: DatePicker,
    end: DatePicker,
    tz: Option<String>,
    repeat: i32,
    custom: Option<Rule>,
    rows: Vec<EdRow>,
    kept: Map<String, Value>,
    reserved: Vec<String>,
    use_default: bool,
    default_alerts: Option<Value>,
    freebusy: i32,
    privacy: Option<i32>,
    me: Vec<String>,
    first_weekday: u8,
    focus: Foc,
    drop: Option<Drop<DropKind>>,
    dismissed_drop: Option<Drop<DropKind>>,
    hits: Vec<(EHit, Rect)>,
    hover: Option<EHit>,
    pressed: Option<EHit>,
    start_r: Rect,
    end_r: Rect,
    until_r: Rect,
    area: Rect,
    ptr: (f32, f32),
    pub error: Option<String>,
    pub busy: bool,
    grant_revoked: bool,
    /// The save waits for the answer of which occurrences.
    pending: Option<Out>,
    today: NaiveDate,
    act: EdAct,
}

fn date_of(d: NaiveDate) -> Date { Date::new(d.year(), d.month() as u8, d.day() as u8).unwrap_or_else(|| Date::from_days(0)) }
fn naive_date(d: Date) -> NaiveDate { NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day() as u32).unwrap_or_default() }
fn time_of(t: NaiveDateTime) -> Time { Time::new(t.hour() as u8, t.minute() as u8).unwrap_or_else(|| Time::new(9, 0).unwrap()) }

fn plain(label: &str, text: &str) -> FramedField {
    let mut f = FramedField::new().with_undo().with_placeholder(label);
    f.field_mut().set_text(text);
    f
}

impl Editor {
    pub fn event_id(&self) -> Option<&str> { self.event.as_ref()?.get("id")?.as_str() }

    pub(super) fn set_grant_revoked(&mut self, revoked: bool) -> bool {
        if self.grant_revoked == revoked { return false; }
        self.grant_revoked = revoked;
        if revoked { self.pending = None; }
        true
    }

    pub(super) fn grant_revoked(&self) -> bool { self.grant_revoked }
    fn can_save(&self) -> bool { !self.busy && !self.grant_revoked }

    fn base(cals: &[Value], me: Vec<String>) -> Editor {
        let list: Vec<(String, String, Rgb)> = cals.iter().filter(|c| ce::writable(c, false) && c["_shared"] != true || (c["_shared"] == true && ce::writable(c, false)))
            .map(|c| (c["id"].as_str().unwrap_or("").to_string(), ce::calendar_label(c), super::calendar_page::color_of(cals, c["id"].as_str().unwrap_or("")))).collect();
        Editor {
            initial: None,
            event: None, occ: None, occ_id: None, series: false,
            title: { let mut t = FramedField::new().with_undo().with_placeholder("Add a title").with_face(Face::Semibold); t.set_escape_clears(false); t },
            location: plain("Add a place or a link", ""), notes: crate::ui::caret::style(TextArea::new()).tab_key(TabKey::MoveFocus).placeholder("Add notes").menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.cal-notes"), notes_rect: Rect::default(), send: true,
            guest_tf: TokenField::new().removable().with_placeholder("Add guests by email"), guest_layout: tokenfield::Layout::default(), guest_frame: Rect::default(),
            title_in: textin::input("mdmail.field.cal-title"), location_in: textin::input("mdmail.field.cal-location"), guest_in: textin::input("mdmail.field.cal-guests"),
            guests: vec![], sources: None, sug: vec![], sug_at: 0, sug_for: String::new(), cust: None, organizer: true, organizer_email: me.first().cloned().unwrap_or_default(),
            cals: list, cal: 0, all_day: Toggle::new(false),
            start: DatePicker::new(None).with_time(Time::new(9, 0).unwrap()).with_time_list(time_list()), end: DatePicker::new(None).with_time(Time::new(10, 0).unwrap()).with_time_list(time_list()),
            tz: None, repeat: 0, custom: None, rows: vec![], kept: Map::new(), reserved: vec![], use_default: true, default_alerts: None, freebusy: 0, privacy: None,
            me, first_weekday: 0, focus: Foc::Title, drop: None, dismissed_drop: None, hits: vec![], hover: None, pressed: None, start_r: Rect::default(), end_r: Rect::default(), until_r: Rect::default(),
            area: Rect::default(), ptr: (0.0, 0.0), error: None, busy: false, grant_revoked: false, pending: None,
            today: NaiveDate::default(), act: EdAct::None,
        }
    }

    /// The editor of a new event at `start`..`end` (all day: the days).
    pub fn new_event(start: NaiveDateTime, end: NaiveDateTime, all_day: bool, cals: &[Value], me: Vec<String>, tz: String, default_cal: Option<&str>) -> Editor {
        let mut e = Editor::base(cals, me);
        e.cal = default_cal.and_then(|d| e.cals.iter().position(|c| c.0 == d))
            .or_else(|| cals.iter().find(|c| c["isDefault"] == true).and_then(|c| e.cals.iter().position(|x| Some(x.0.as_str()) == c["id"].as_str())))
            .unwrap_or(0);
        e.tz = Some(tz);
        e.set_times(start, if all_day { start } else { end }, all_day);
        let id = e.cals.get(e.cal).map(|c| c.0.clone()).unwrap_or_default();
        let c = cals.iter().find(|c| c["id"] == id.as_str());
        e.default_alerts = ce::editor_defaults(None, c, &id, all_day);
        e.reserved = ce::reserved_alert_ids(cals, &id, None);
        e.initial = Some(e.form());
        e
    }

    /// The editor of an event. `event` is the event with the occurrence's own changes put over it;
    /// `occ`: the occurrence's recurrence id and its start and end on the event's own clock.
    pub fn edit(event: Value, occ_id: String, occ: Option<(String, NaiveDateTime, NaiveDateTime)>, cals: &[Value], me: Vec<String>) -> Editor {
        let mut e = Editor::base(cals, me);
        let cal_id = crate::calendar::first_calendar(&event);
        // an event stays in its own account (ids are per account; another account's id would land in the wrong calendar)
        let acct = crate::calendar::split_ns(&cal_id).0;
        e.cals.retain(|c| c.0 == cal_id || crate::calendar::split_ns(&c.0).0 == acct);
        e.cal = match e.cals.iter().position(|c| c.0 == cal_id) {
            Some(i) => i,
            None => { // a calendar the user cannot add to still names the event's place
                let name = cals.iter().find(|c| c["id"] == cal_id.as_str()).map(ce::calendar_label).unwrap_or_else(|| "Calendar".into());
                e.cals.push((cal_id.clone(), name, super::calendar_page::color_of(cals, &cal_id)));
                e.cals.len() - 1
            }
        };
        let all_day = event["showWithoutTime"] == true;
        let (start, end, _) = ce::occurrence_of(&event, occ.as_ref().map(|o| o.0.as_str()));
        let (start, end) = occ.as_ref().map(|o| (o.1, o.2)).unwrap_or((start, end));
        e.title.field_mut().set_text(event["title"].as_str().unwrap_or(""));
        e.location.field_mut().set_text(&crate::calendar::location_of(&event));
        let notes = ce::description_text(&event);
        e.notes.set_text(&notes);
        e.tz = event["timeZone"].as_str().filter(|z| !z.is_empty() && !all_day).map(String::from);
        e.set_times(start, if all_day && end > start { end - Duration::days(1) } else { end }, all_day);
        let (rep, custom) = ce::repeat_choice(&event);
        e.repeat = rep;
        e.custom = custom;
        e.series = !crate::recurrence::rules(&event).is_empty() || occ.as_ref().is_some_and(|o| !o.0.is_empty());
        // an event with no organizer at all is the user's (Bulwark event-modal.tsx); one with a
        // foreign organizer (an imported booking) keeps its organizer and guests untouched
        e.organizer = ce::user_organizes(&event, &e.me);
        e.guests = ce::attendees_of(&event);
        e.sync_tokens();
        e.organizer_email = ce::event_organizer(&event).map(|p| p.email).unwrap_or_else(|| e.me.first().cloned().unwrap_or_default());
        let c = cals.iter().find(|c| c["id"] == cal_id.as_str());
        e.default_alerts = ce::editor_defaults(Some(&event), c, &cal_id, all_day);
        e.use_default = event["useDefaultAlerts"] == true;
        if !e.use_default {
            let (rows, kept) = reminders::rows_of(event.get("alerts"));
            e.rows = rows;
            e.kept = kept;
        }
        e.reserved = ce::reserved_alert_ids(cals, &cal_id, Some(&event));
        e.freebusy = if event["freeBusyStatus"] == "free" { 1 } else { 0 };
        e.privacy = match event["privacy"].as_str() { Some("private") => Some(1), Some("secret") => Some(2), Some("public") => Some(0), _ => None };
        e.occ_id = Some(occ_id);
        e.occ = occ;
        e.event = Some(event);
        e.initial = Some(e.form());
        e
    }

    /// The editor of a new event copying `event` (the occurrence's own changes put over it): its
    /// title, place, notes, guests, reminders and times. A copy of one occurrence of a series does
    /// not repeat. The copy is the user's to organize: it may go to any calendar they can add to
    /// (of any account), the event's own when they can add to it, else their default one; a copy
    /// of someone else's meeting starts without its guests (no invitations sent from it by
    /// surprise), and the user's own addresses are never among the guests.
    pub fn duplicate(event: Value, occ: Option<(String, NaiveDateTime, NaiveDateTime)>, cals: &[Value], me: Vec<String>) -> Editor {
        let one = occ.as_ref().is_some_and(|o| !o.0.is_empty());
        let organizes = ce::user_organizes(&event, &me);
        let cal_id = crate::calendar::first_calendar(&event);
        let mut e = Editor::edit(event, String::new(), occ, cals, me);
        // Editor::edit keeps the event's account only and names a read-only calendar; a new event
        // takes the writable ones of every account
        e.cals = Editor::base(cals, e.me.clone()).cals;
        e.cal = e.cals.iter().position(|c| c.0 == cal_id)
            .or_else(|| cals.iter().find(|c| c["isDefault"] == true).and_then(|c| e.cals.iter().position(|x| Some(x.0.as_str()) == c["id"].as_str())))
            .unwrap_or(0);
        if organizes { let me = e.me.clone(); e.guests.retain(|g| !me.iter().any(|m| m.eq_ignore_ascii_case(g.email.trim()))); } else { e.guests.clear(); }
        e.sync_tokens();
        e.event = None;
        e.occ = None;
        e.occ_id = None;
        e.series = false;
        if one { e.repeat = 0; e.custom = None; }
        e.organizer = true;
        e.organizer_email = e.me.first().cloned().unwrap_or_default();
        // The copy is unsaved even before another field changes.
        e.initial = None;
        e
    }

    /// Whether this editor makes a new event (a new one or a copy) rather than changing one.
    pub fn is_new(&self) -> bool { self.event.is_none() }

    pub fn has_unsaved_changes(&self) -> bool {
        !self.guest_tf.text().trim().is_empty() || self.cust.is_some() || self.initial.as_ref() != Some(&self.form())
    }

    /// The calendars the editor's list offers (tests).
    #[cfg(test)]
    pub fn calendar_ids(&self) -> Vec<String> { self.cals.iter().map(|c| c.0.clone()).collect() }

    pub fn focus_notes(&mut self) { self.focus = Foc::Notes; self.drop = None; }
    pub fn notes_focused(&self) -> bool { self.focus == Foc::Notes }
    /// A list, a calendar or the custom dialog is open over the notes: they must not take its presses.
    pub fn overlay_open(&self) -> bool { !self.sug.is_empty() || self.drop.as_ref().is_some_and(Drop::is_open) || self.cust.is_some() || self.start.is_open() || self.end.is_open() }
    /// What the editor holds, for the automation channel.
    pub fn summary(&self) -> Value {
        let f = self.form();
        serde_json::json!({"title": f.title, "start": f.start.to_string(), "end": f.end.to_string(), "repeat": f.repeat, "calendar": f.calendar, "guests": f.attendees.len(), "reminders": f.rows.len(), "grant_revoked": self.grant_revoked})
    }

    pub fn request_save(&mut self) { self.act = EdAct::Save; }
    pub fn set_title(&mut self, t: &str) { self.title.field_mut().set_text(t); }
    pub fn set_location(&mut self, t: &str) { self.location.field_mut().set_text(t); }
    pub fn set_notes(&mut self, t: &str) { self.notes.set_text(t); }
    /// Where the guest suggestions come from (the contacts and the people written to).
    pub fn set_sources(&mut self, s: Rc<Sources>) { self.sources = Some(s); }
    pub fn add_guest_text(&mut self, t: &str) -> Result<(), String> {
        self.guest_tf.field_mut().set_text(t);
        if self.add_guest() { Ok(()) } else { Err(format!("{t} is not an email address")) }
    }
    pub fn set_all_day_on(&mut self, on: bool) { self.set_all_day(on); }
    pub fn set_repeat(&mut self, n: i32) { if (0..=4).contains(&n) { self.repeat = n; } }
    pub fn set_calendar_named(&mut self, name: &str) -> bool {
        match self.cals.iter().position(|c| c.1.eq_ignore_ascii_case(name) || c.0 == name) { Some(i) => { self.cal = i; true } None => false }
    }
    /// A reminder of `min` minutes before (None: none, the calendar's own no longer stand in).
    pub fn set_reminder_minutes(&mut self, min: Option<i64>) {
        self.touch_reminders();
        self.rows.clear();
        if let Some(m) = min { self.rows.push(EdRow { row: Row { value: m, unit: 1, action: 0 }, source: None }); }
    }
    pub fn set_range(&mut self, start: NaiveDateTime, end: NaiveDateTime) {
        let all = self.all_day.on();
        self.set_times(start, end, all);
    }

    /// The save of the occurrence moved to `start` (the event's own clock), its length kept.
    pub fn moved(&self, start: NaiveDateTime) -> Out {
        let mut f = self.form();
        let len = f.end - f.start;
        f.start = start;
        f.end = start + len;
        Out { form: f, event: self.event.clone(), occ: self.occ.clone(), id: self.occ_id.clone(), series: self.series }
    }

    /// The event with a new start and end (a drag of an edge in the time grid), on the event's
    /// own clock, as the editor would save it.
    pub fn resized(&self, start: NaiveDateTime, end: NaiveDateTime) -> Out {
        let mut f = self.form();
        f.start = start;
        f.end = end;
        Out { form: f, event: self.event.clone(), occ: self.occ.clone(), id: self.occ_id.clone(), series: self.series }
    }

    pub fn set_week(&mut self, first_dow: u32) { self.first_weekday = if first_dow == 0 { 6 } else { 0 }; }

    fn set_times(&mut self, start: NaiveDateTime, end: NaiveDateTime, all_day: bool) {
        self.all_day = Toggle::new(all_day);
        self.start = DatePicker::new(Some(date_of(start.date()))).with_time_list(time_list());
        self.end = DatePicker::new(Some(date_of(end.date()))).with_time_list(time_list());
        if !all_day {
            self.start.set_time(Some(time_of(start)));
            self.end.set_time(Some(time_of(end)));
        }
    }

    fn start_dt(&self) -> NaiveDateTime {
        let d = self.start.date().map(naive_date).unwrap_or_default();
        let t = self.start.time().filter(|_| !self.all_day.on());
        d.and_hms_opt(t.map_or(0, |t| t.hour() as u32), t.map_or(0, |t| t.minute() as u32), 0).unwrap()
    }

    fn end_dt(&self) -> NaiveDateTime {
        let d = self.end.date().map(naive_date).unwrap_or_default();
        let t = self.end.time().filter(|_| !self.all_day.on());
        d.and_hms_opt(t.map_or(0, |t| t.hour() as u32), t.map_or(0, |t| t.minute() as u32), 0).unwrap()
    }

    /// The form the fields hold.
    pub fn form(&self) -> Form {
        let description = self.notes.text().to_string();
        Form {
            title: self.title.text().to_string(), description, location: self.location.text().to_string(),
            start: self.start_dt(), end: self.end_dt(), all_day: self.all_day.on(), tz: if self.all_day.on() { None } else { self.tz.clone() },
            calendar: self.cals.get(self.cal).map(|c| c.0.clone()).unwrap_or_default(), repeat: self.repeat, custom: self.custom.clone(),
            use_default_alerts: self.use_default, default_alerts: self.default_alerts.clone(), rows: self.rows.clone(), kept: self.kept.clone(),
            reserved_alert_ids: self.reserved.clone(), attendees: self.guests.clone(), send: self.send, organizer: self.organizer,
            freebusy: self.freebusy, privacy: self.privacy, me: self.me.clone(),
        }
    }

    fn out(&self) -> Out {
        Out { form: self.form(), event: self.event.clone(), occ: self.occ.clone(), id: self.occ_id.clone(), series: self.series }
    }

    /// The save the window runs: None while an address is still being typed wrong.
    pub fn save_out(&mut self) -> Option<Out> {
        if !self.can_save() || (!self.guest_tf.text().trim().is_empty() && !self.add_guest()) { return None; }
        self.error = None;
        Some(self.out())
    }

    pub fn keep_pending(&mut self, out: Out) { self.pending = Some(out); }
    pub fn take_pending(&mut self) -> Option<Out> { self.pending.take() }

    /// The tokens are the guests, one each.
    fn sync_tokens(&mut self) {
        while self.guest_tf.remove(0).is_some() {}
        for g in &self.guests { self.guest_tf.push(&if g.name.is_empty() { g.email.clone() } else { g.name.clone() }); }
    }

    fn add_guest(&mut self) -> bool {
        let t = self.guest_tf.text().to_string();
        let mut added = 0;
        for part in t.split([',', ';']) {
            let part = part.trim();
            if part.is_empty() { continue; }
            match ce::parse_person(part) {
                Some(p) => { ce::add_attendees(&mut self.guests, vec![p], Some(self.organizer_email.as_str()), self.organizer, &self.me); added += 1; }
                None => { self.error = Some(format!("\u{201c}{part}\u{201d} is not an email address.")); return false; }
            }
        }
        if added > 0 || t.trim().is_empty() { self.error = None; self.guest_tf.field_mut().clear(); self.sync_tokens(); self.sug.clear(); self.sug_for.clear(); }
        true
    }

    /// The suggestions for what is typed in the guest field.
    fn refresh_suggestions(&mut self) {
        let q = if self.focus == Foc::Guests { self.guest_tf.text().trim().to_string() } else { String::new() };
        if q == self.sug_for { return; }
        self.sug_for = q.clone();
        self.sug_at = 0;
        self.sug = match &self.sources {
            Some(s) if !q.is_empty() => {
                let on = self.guests.iter().map(|g| g.email.clone()).collect::<Vec<_>>().join(", ");
                crate::chips::suggestions(s, &on, &q).into_iter().take(5).collect()
            }
            _ => vec![],
        };
    }

    fn pick_suggestion(&mut self, i: usize) {
        let Some(s) = self.sug.get(i).cloned() else { return };
        let people: Vec<Person> = match (&s.group, &self.sources) {
            (Some((id, _)), Some(src)) => src.groups.iter().find(|g| &g.0 == id).map(|g| g.2.iter().map(|m| Person { name: m.name.clone(), email: m.email.clone() }).collect()).unwrap_or_default(),
            _ => vec![Person { name: s.name.clone(), email: s.email.clone() }],
        };
        ce::add_attendees(&mut self.guests, people, Some(self.organizer_email.as_str()), self.organizer, &self.me);
        self.guest_tf.field_mut().clear();
        self.sync_tokens();
        self.sug.clear();
        self.sug_for.clear();
        self.focus = Foc::Guests;
    }

    fn guest_key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) {
        if !self.sug.is_empty() {
            match name {
                KeyName::Down => { self.sug_at = (self.sug_at + 1).min(self.sug.len() - 1); return; }
                KeyName::Up => { self.sug_at = self.sug_at.saturating_sub(1); return; }
                KeyName::Enter => { self.pick_suggestion(self.sug_at); return; }
                _ => {}
            }
        }
        match self.guest_tf.key(name, mods, typed, true) {
            tokenfield::Outcome::Submit => { self.add_guest(); }
            tokenfield::Outcome::Removed(i, _) => { if i < self.guests.len() { self.guests.remove(i); } }
            tokenfield::Outcome::Edited(true) => {
                self.error = None;
                if self.guest_tf.text().trim_end().ends_with([',', ';']) { self.add_guest(); }
            }
            _ => {}
        }
        self.refresh_suggestions();
    }

    // ---------------- the custom repeat dialog ----------------

    fn open_cust(&mut self) {
        self.focus = Foc::None;
        let start = self.start_dt();
        self.cust = Some(Box::new(Cust::new(self.custom.as_ref(), start)));
        self.drop = None;
    }

    fn close_cust(&mut self, keep: bool) {
        if let (true, Some(c)) = (keep, self.cust.as_ref()) {
            let r = c.rule();
            let (rep, custom) = if r.is_simple() { (match r.freq.as_str() { "daily" => 1, "weekly" => 2, "monthly" => 3, _ => 4 }, None) } else { (5, Some(r)) };
            self.repeat = rep;
            self.custom = custom;
        }
        self.cust = None;
        self.drop = None;
    }

    /// The rule the open dialog gives (for the automation channel and the tests).
    pub fn custom_rule(&self) -> Option<Rule> { self.cust.as_ref().map(|c| c.rule()) }

    fn cust_press(&mut self, x: f32, y: f32) -> Act {
        let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        let today = Self::today_date(self.area_today());
        let labels = self.labels();
        let (ur, area) = (self.until_r, self.area);
        let Some(c) = self.cust.as_mut() else { return Act::Redraw };
        if c.until.is_open() {
            let o = c.until.press(ur, area, x, y, today, &labels);
            if o != Outcome::ClosedOutside { return Act::Redraw; }
        }
        self.pressed = h.clone();
        match h {
            Some(EHit::CN) => c.focus = CFoc::N,
            Some(EHit::CCount) => c.focus = CFoc::Count,
            Some(EHit::CUntil) => { c.focus = CFoc::Until; c.until.press(ur, area, x, y, today, &labels); }
            Some(EHit::CDay(i)) => { c.days[i] = !c.days[i]; }
            _ => {}
        }
        Act::Redraw
    }

    fn cust_release(&mut self, x: f32, y: f32) -> Act {
        let ur = self.until_r;
        if let Some(c) = self.cust.as_mut() { c.until.release(ur, x, y); }
        let Some(p) = self.pressed.take() else { return Act::Redraw };
        let over = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        if over.as_ref() != Some(&p) { return Act::Redraw; }
        match p {
            EHit::CCancel => self.close_cust(false),
            EHit::CDone => self.close_cust(true),
            _ => {}
        }
        Act::Redraw
    }

    fn cust_key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>, today: NaiveDate) -> Act {
        let labels = self.labels();
        let (ur, area) = (self.until_r, self.area);
        let Some(c) = self.cust.as_mut() else { return Act::Redraw };
        if c.until.is_open() { c.until.key(name, mods, ur, area, date_of(today), &labels); return Act::Redraw; }
        match name {
            KeyName::Escape => { self.close_cust(false); return Act::Redraw; }
            KeyName::Enter => { if c.focus == CFoc::Until { c.until.key(name, mods, ur, area, date_of(today), &labels); } else { self.close_cust(true); } return Act::Redraw; }
            KeyName::Tab if calendar_dropdown::tab_key(name, mods) => {
                self.cust_tab(self.drop.as_ref().map(|d| d.kind), mods.shift);
                return Act::Redraw;
            }
            _ => {}
        }
        let digits = typed.is_none_or(|t| t.chars().all(|ch| ch.is_ascii_digit()));
        match c.focus {
            CFoc::N => { if digits { let _ = c.n.key_pass(name, mods, typed); } }
            CFoc::Count => { if digits { let _ = c.count.key_pass(name, mods, typed); } }
            CFoc::Until => { c.until.key(name, mods, ur, area, date_of(today), &labels); }
            CFoc::None => {}
        }
        Act::Redraw
    }

    fn cust_tab(&mut self, from: Option<DropKind>, back: bool) {
        let Some(c) = self.cust.as_mut() else { return };
        let mut order = vec![Stop::Field(CFoc::N), Stop::Dropdown(DropKind::CUnit)];
        if c.unit == 2 { order.push(Stop::Dropdown(DropKind::CMonth)); }
        order.push(Stop::Dropdown(DropKind::CEnds));
        match c.ends {
            1 => order.push(Stop::Field(CFoc::Until)),
            2 => order.push(Stop::Field(CFoc::Count)),
            _ => {}
        }
        let current = from.map_or(Stop::Field(c.focus), Stop::Dropdown);
        let kind = match calendar_dropdown::next_stop(&order, current, back) {
            Stop::Field(focus) => { c.focus = focus; None }
            Stop::Dropdown(kind) => { c.focus = CFoc::None; Some(kind) }
        };
        self.drop = kind.and_then(|kind| self.dropdown_stop(kind));
    }

    /// The custom dialog, over the editor.
    fn draw_cust(&mut self, p: &mut Painter, pal: &Palette, win: Rect, focused: bool) {
        let labels = self.labels();
        let Some(mut c) = self.cust.take() else { return };
        let rows = 2 + usize::from(c.unit == 1 || c.unit == 2);
        let dlg = custom_repeat_dialog(rows);
        let at = |a: EHit, b: EHit| if self.hover == Some(a) { Some(0) } else if self.hover == Some(b) { Some(1) } else { None };
        let look = super::dialog::Look { disabled: 0, hover: at(EHit::CCancel, EHit::CDone), pressed: if self.pressed == Some(EHit::CCancel) { Some(0) } else if self.pressed == Some(EHit::CDone) { Some(1) } else { None }, focus: None };
        let (fr, _) = dlg.frame(p, pal, win, super::metrics::Metrics::DEFAULT.text, look, 1.0, super::kit::key("cal-custom-repeat"));
        let card = fr.card;
        self.hits.push((EHit::CustBackdrop, win));
        self.hits.push((EHit::CustCard, card));
        let x0 = fr.content.x;
        let mut y = fr.content.y + 4.0;
        // every N unit
        p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "Repeat every", pal.text, 100.0);
        let nr = Rect::new(x0 + 96.0, y, 64.0, ROW);
        crate::ui::fieldstyle::draw_framed(p, pal, nr, &mut c.n, field::Look { focused: c.focus == CFoc::N, ..Default::default() }, crate::ui::caret::on(c.focus == CFoc::N && focused, nr));
        self.hits.push((EHit::CN, nr));
        let n = Cust::number(&c.n, 999);
        let unit_label = if n == 1 { UNITS[c.unit.min(3)].trim_end_matches('s').to_string() } else { UNITS[c.unit.min(3)].to_string() };
        self.dropdown(p, pal, Rect::new(nr.right() + 8.0, y, 130.0, ROW), &unit_label, EHit::CUnit, None);
        y += ROW + GAP;
        if c.unit == 1 {
            p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "On", pal.text, 90.0);
            for i in 0..7 {
                let r = Rect::new(x0 + 96.0 + i as f32 * 36.0, y, 32.0, ROW);
                let on = c.days[i];
                let hit = EHit::CDay(i);
                let ix = super::kit::Ix::of(self.hover == Some(hit), self.pressed == Some(hit));
                if on {
                    p.rbox(r, r.h / 2.0, pal.accent);
                } else {
                    let fill = super::kit::tint(super::kit::key(("event-editor", hit)), r, pal.field, pal.hover, pal.press, ix);
                    p.frame(r, r.h / 2.0, fill, mix(pal.line, pal.text, 0.3));
                }
                p.text_center(Face::Semibold, tk::TEXT_SMALL, r, DAY_LETTERS[i], if on { pal.on_accent } else { pal.text });
                self.hits.push((EHit::CDay(i), r));
            }
            y += ROW + GAP;
        } else if c.unit == 2 {
            p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "On", pal.text, 90.0);
            let d = c.start.date();
            let label = if c.nth { format!("The {} {}", nth_name(nth_of(d)), d.format("%A")) } else { format!("Day {}", d.day()) };
            self.dropdown(p, pal, Rect::new(x0 + 96.0, y, 220.0, ROW), &label, EHit::CMonth, None);
            y += ROW + GAP;
        }
        // ends
        p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "Ends", pal.text, 90.0);
        self.dropdown(p, pal, Rect::new(x0 + 96.0, y, 130.0, ROW), ENDS[c.ends.min(2)], EHit::CEnds, None);
        let ex = x0 + 96.0 + 130.0 + 8.0;
        if c.ends == 1 {
            self.until_r = Rect::new(ex, y, 150.0, ROW);
            datepicker::draw(p, pal, self.until_r, &mut c.until, &labels, datepicker::Look { date_focused: c.focus == CFoc::Until && focused, ring: true, ..Default::default() });
            self.hits.push((EHit::CUntil, self.until_r));
        } else if c.ends == 2 {
            let count_r = Rect::new(ex, y, 64.0, ROW);
            crate::ui::fieldstyle::draw_framed(p, pal, count_r, &mut c.count, field::Look { focused: c.focus == CFoc::Count, ..Default::default() }, crate::ui::caret::on(c.focus == CFoc::Count && focused, count_r));
            self.hits.push((EHit::CCount, count_r));
            let k = Cust::number(&c.count, 9999);
            p.text(Face::Ui, tk::TEXT, count_r.right() + 8.0, y + ROW / 2.0, if k == 1 { "time" } else { "times" }, pal.text, 60.0);
        }
        dlg.finish(p, pal, &fr);
        let (cancel, save) = (fr.buttons[0], fr.buttons[1]);
        self.hits.push((EHit::CCancel, cancel));
        self.hits.push((EHit::CDone, save));
        if c.until.is_open() && c.ends == 1 {
            let td = date_of(self.today);
            let hov = c.until.calendar_layout().zip(c.until.calendar()).and_then(|(l, cc)| l.hit(cc, if labels.first_weekday < 7 { labels.first_weekday } else { 0 }, self.ptr.0, self.ptr.1));
            datepicker::draw_popup(p, pal, &c.until, &labels, td, hov.filter(|h| matches!(h, CalendarHit::Day(_) | CalendarHit::Previous | CalendarHit::Next)), false);
        }
        self.cust = Some(c);
    }

    fn deletable(&self) -> bool { self.event.is_some() && !self.grant_revoked }

    fn send_label(&self) -> &'static str { if self.organizer && !self.guests.is_empty() { "Save and send" } else { "Save" } }

    // ---------------- input ----------------

    /// The wheel over an open time list scrolls it. True: it moved.
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) -> bool { self.start.time_list_wheel(x, y, dy) | self.end.time_list_wheel(x, y, dy) }

    /// Where the pointer last was.
    pub fn pointer(&self) -> (f32, f32) { self.ptr }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        self.ptr = (x, y);
        let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        let open = self.start.is_open() || self.end.is_open();
        let listed = self.start.time_list_pointer(x, y) | self.end.time_list_pointer(x, y);
        let changed = h != self.hover || open || listed;
        self.hover = h;
        changed
    }

    fn labels(&self) -> Labels {
        let mut l = Labels::english();
        l.first_weekday = self.first_weekday;
        for m in l.months.iter_mut() { *m = m.chars().take(3).collect(); }
        l
    }

    fn today_date(today: NaiveDate) -> Date { date_of(today) }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        let _ = clicks;
        self.ptr = (x, y);
        if self.cust.is_some() { return self.cust_press(x, y); }
        if let Some(EHit::Sugg(i)) = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone()) {
            self.pick_suggestion(i);
            return Act::Redraw;
        }
        // an open calendar takes the press first
        let today = Self::today_date(self.area_today());
        let labels = self.labels();
        let before_start = self.start_dt();
        for which in 0..2 {
            let (pk, r) = if which == 0 { (&mut self.start, self.start_r) } else { (&mut self.end, self.end_r) };
            if pk.is_open() {
                let before = pk.date();
                let o = pk.press(r, self.area, x, y, today, &labels);
                // a day from the calendar, or a time from the time list (the end keeps its distance)
                if o == Outcome::Changed && which == 0 { if self.start.date() != before { self.after_start(before); } else { self.after_start_time(before_start); } }
                if o != Outcome::ClosedOutside { return Act::Redraw; }
            }
        }
        let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        self.pressed = h.clone();
        match h {
            Some(EHit::Start) => {
                self.focus = if self.start.parts(self.start_r).1.is_some_and(|t| t.contains(x, y)) { Foc::StartTime } else { Foc::StartDate };
                let before = self.start.date();
                let o = self.start.press(self.start_r, self.area, x, y, today, &labels);
                if o == Outcome::Changed && self.start.date() != before { self.after_start(before); }
            }
            Some(EHit::End) => {
                self.focus = if self.end.parts(self.end_r).1.is_some_and(|t| t.contains(x, y)) { Foc::EndTime } else { Foc::EndDate };
                self.end.press(self.end_r, self.area, x, y, today, &labels);
            }
            Some(EHit::Title) => { self.focus = Foc::Title; }
            Some(EHit::Location) => { self.focus = Foc::Location; }
            Some(EHit::Guests) => { self.focus = Foc::Guests; let (l, f) = (self.guest_layout.clone(), self.guest_frame); self.guest_tf.press(&l, f, x, y); }
            Some(EHit::Notes) => { self.focus = Foc::Notes; }
            _ => {}
        }
        Act::Redraw
    }

    /// Today as the page told the editor (set on every draw).
    fn area_today(&self) -> NaiveDate { self.today }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        self.ptr = (x, y);
        if self.cust.is_some() { return self.cust_release(x, y); }
        self.start.release(self.start_r, x, y);
        self.end.release(self.end_r, x, y);
        let l = self.guest_layout.clone();
        if let tokenfield::Outcome::Removed(i, _) = self.guest_tf.release(&l, x, y) { if i < self.guests.len() { self.guests.remove(i); } }
        let Some(p) = self.pressed.take() else { return Act::Redraw };
        let over = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        if over.as_ref() != Some(&p) { return Act::Redraw; }
        match p {
            EHit::Cancel => return self.finish(EdAct::Close),
            EHit::Save => return self.finish(EdAct::Save),
            EHit::Delete => { if let Some(id) = self.occ_id.clone().filter(|_| self.deletable()) { return self.finish(EdAct::Delete(id)); } }
            EHit::Send => self.send = !self.send,
            EHit::AllDay => { let on = !self.all_day.on(); self.set_all_day(on); }
            EHit::RemoveReminder(i) => { self.touch_reminders(); if i < self.rows.len() { self.rows.remove(i); } }
            _ => {}
        }
        Act::Redraw
    }

    fn set_all_day(&mut self, on: bool) {
        if self.all_day.on() == on { return; }
        let (s, e) = (self.start_dt(), self.end_dt());
        self.all_day = Toggle::new(on);
        if on {
            self.start.set_time(None);
            self.end.set_time(None);
        } else {
            let st = s.date().and_hms_opt(9, 0, 0).unwrap();
            self.start.set_time(Some(time_of(st)));
            self.end.set_time(Some(time_of(st + Duration::hours(1))));
            if e.date() < s.date() { self.end.set_date(Some(date_of(s.date()))); }
            // a timed event needs a zone; without one it would save as floating time
            if self.tz.is_none() { self.tz = Some(crate::platform::local_tz().to_string()); }
        }
        if self.focus == Foc::StartTime { self.focus = Foc::StartDate; }
        if self.focus == Foc::EndTime { self.focus = Foc::EndDate; }
    }

    /// The reminders the user touches are theirs: the calendar's defaults no longer stand in.
    fn touch_reminders(&mut self) {
        if self.use_default {
            self.use_default = false;
            let (rows, kept) = reminders::rows_of(self.default_alerts.as_ref());
            // defaults are copied as new alerts, not as the calendar's own ones
            self.rows = rows.into_iter().map(|r| EdRow { row: r.row, source: None }).collect();
            if self.kept.is_empty() { self.kept = Map::new(); }
            let _ = kept;
        }
    }

    fn drop_kind(hit: &EHit) -> Option<DropKind> {
        Some(match *hit {
            EHit::Cal => DropKind::Calendar,
            EHit::Repeat => DropKind::Repeat,
            EHit::FreeBusy => DropKind::FreeBusy,
            EHit::Reminder(i) => DropKind::Reminder(Some(i)),
            EHit::AddReminder => DropKind::Reminder(None),
            EHit::AddReminderButton => DropKind::AddReminderButton,
            EHit::CUnit => DropKind::CUnit,
            EHit::CMonth => DropKind::CMonth,
            EHit::CEnds => DropKind::CEnds,
            _ => return None,
        })
    }

    fn dropdown_for(&self, kind: DropKind, anchor: Rect) -> Drop<DropKind> {
        let (items, sel): (Vec<String>, usize) = match kind {
            DropKind::Calendar => (self.cals.iter().map(|c| c.1.clone()).collect(), self.cal),
            DropKind::Repeat => {
                let mut v: Vec<String> = REPEATS.iter().map(|s| s.to_string()).collect();
                v.push(match &self.custom { Some(r) => format!("Custom: {}", r.summary()), None => "Custom…".into() });
                (v, self.repeat as usize)
            }
            DropKind::FreeBusy => (vec!["Show as busy".into(), "Show as free".into()], self.freebusy as usize),
            DropKind::CUnit => (UNITS.iter().map(|s| s.to_string()).collect(), self.cust.as_ref().map_or(0, |c| c.unit)),
            DropKind::CEnds => (ENDS.iter().map(|s| s.to_string()).collect(), self.cust.as_ref().map_or(0, |c| c.ends)),
            DropKind::CMonth => {
                let d = self.cust.as_ref().map_or(self.start_dt().date(), |c| c.start.date());
                (vec![format!("Day {}", d.day()), format!("The {} {}", nth_name(nth_of(d)), d.format("%A"))], usize::from(self.cust.as_ref().is_some_and(|c| c.nth)))
            }
            DropKind::Reminder(None) | DropKind::AddReminderButton => (
                PRESETS.iter().map(|&(value, unit)| reminders::row_label(&Row { value, unit, action: 0 })).collect(), 0,
            ),
            DropKind::Reminder(Some(at)) => {
                let mut v: Vec<String> = PRESETS.iter().map(|&(value, unit)| reminders::row_label(&Row { value, unit, action: 0 })).collect();
                v.insert(0, "No reminder".into());
                let selected = self.rows.get(at).map_or(0, |row| {
                    if let Some(i) = PRESETS.iter().position(|&(value, unit)| row.row.value == value && row.row.unit == unit) {
                        i + 1
                    } else {
                        v.push(reminders::row_label(&row.row));
                        v.len() - 1
                    }
                });
                (v, selected)
            }
        };
        let options = items.into_iter().enumerate().map(|(i, name)| {
            let dot = if kind == DropKind::Calendar { self.cals.get(i).map(|c| c.2) } else { None };
            (name, dot)
        }).collect();
        let drop = Drop::new(kind, anchor, options, sel);
        match kind {
            DropKind::Reminder(None) | DropKind::AddReminderButton => drop.reselect().with_placeholder(self.reminder_placeholder()),
            DropKind::Repeat | DropKind::Reminder(Some(_)) | DropKind::CEnds => drop.reselect(),
            _ => drop,
        }
    }

    fn reminder_placeholder(&self) -> String {
        if self.use_default { format!("Default: {}", reminders::alerts_label(self.default_alerts.as_ref())) }
        else if self.rows.is_empty() { "No reminder".into() }
        else { "Add reminder…".into() }
    }

    fn dropdown_stop(&self, kind: DropKind) -> Option<Drop<DropKind>> {
        let (_, anchor) = self.hits.iter().find(|(hit, _)| Self::drop_kind(hit) == Some(kind))?;
        Some(self.dropdown_for(kind, *anchor))
    }

    fn dropdown_at(&self, x: f32, y: f32) -> Option<(DropKind, Rect)> {
        let (hit, anchor) = self.hits.iter().rev().find(|(_, r)| r.contains(x, y))?;
        let kind = Self::drop_kind(hit)?;
        let custom = matches!(kind, DropKind::CUnit | DropKind::CMonth | DropKind::CEnds);
        (self.cust.is_some() == custom).then_some((kind, *anchor))
    }

    pub(super) fn observe_dropdown(&mut self, event: &Event) {
        Drop::observe(&mut self.drop, &mut self.dismissed_drop, event);
    }

    pub(super) fn dropdown_event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, keyed: bool, event: &Event) -> bool {
        if self.busy || self.start.is_open() || self.end.is_open() || self.cust.as_ref().is_some_and(|c| c.until.is_open()) {
            return false;
        }
        if self.drop.as_ref().is_some_and(|d| calendar_dropdown::leaves(d, event)) {
            self.drop = None;
            cx.request_redraw_all();
        }
        if self.drop.is_none() {
            if let Some((kind, anchor)) = calendar_dropdown::press_point(event).and_then(|(x, y)| self.dropdown_at(x, y)) {
                self.drop = Some(self.dropdown_for(kind, anchor));
                self.sug.clear();
            }
        }
        let (kind, out) = match Drop::route(&mut self.drop, &mut self.dismissed_drop, cx, keyed, event) {
            Some(Route::Input(kind, out)) => (kind, out),
            Some(Route::Traverse(kind, back)) => {
                if self.cust.is_some() { self.cust_tab(Some(kind), back); }
                else { self.tab_from(Some(kind), back); }
                return true;
            }
            None => return false,
        };
        if out == InputOutcome::Focus {
            self.pressed = None;
            if let Some(cust) = self.cust.as_mut() { cust.focus = CFoc::None; }
            else { self.focus = Foc::None; }
        }
        if let InputOutcome::Chosen(i) = out {
            self.dropdown_choice(kind, i);
        }
        out.taken()
    }

    fn dropdown_choice(&mut self, kind: DropKind, i: usize) {
        self.choose(kind, i);
        let Some(active) = &self.drop else { return };
        let next = match kind {
            DropKind::Reminder(None) if !self.rows.is_empty() => DropKind::AddReminderButton,
            DropKind::Reminder(Some(at)) if at >= self.rows.len() => {
                if self.rows.is_empty() { DropKind::Reminder(None) } else { DropKind::AddReminderButton }
            }
            _ => kind,
        };
        // The next draw places the focused control. Rebuild its choices now that the form has
        // changed, including when adding or removing a reminder replaces the dropdown itself.
        self.drop = Some(self.dropdown_for(next, active.anchor()));
    }

    fn choose(&mut self, kind: DropKind, i: usize) {
        match kind {
            DropKind::Calendar => {
                if i < self.cals.len() { self.cal = i; }
            }
            DropKind::Repeat => { if i < 5 { self.repeat = i as i32; self.custom = None; } else { self.open_cust(); } }
            DropKind::CUnit => { if let Some(c) = self.cust.as_mut() { c.unit = i.min(3); if i == 1 && !c.days.iter().any(|d| *d) { c.days[c.start.weekday().num_days_from_monday() as usize] = true; } } }
            DropKind::CEnds => {
                if let Some(c) = self.cust.as_mut() {
                    c.ends = i.min(2);
                    c.focus = match c.ends { 1 => CFoc::Until, 2 => CFoc::Count, _ => CFoc::N };
                    self.drop = None;
                }
            }
            DropKind::CMonth => { if let Some(c) = self.cust.as_mut() { c.nth = i == 1; } }
            DropKind::FreeBusy => self.freebusy = i as i32,
            DropKind::Reminder(None) | DropKind::AddReminderButton => {
                if let Some(&(value, unit)) = PRESETS.get(i) {
                    self.touch_reminders();
                    self.rows.push(EdRow { row: Row { value, unit, action: 0 }, source: None });
                }
            }
            DropKind::Reminder(Some(at)) => {
                let Some(row) = self.rows.get(at) else { return };
                if i == 0 {
                    self.touch_reminders();
                    self.rows.remove(at);
                } else if let Some(&(value, unit)) = PRESETS.get(i - 1) {
                    if (value, unit) == (row.row.value, row.row.unit) { return; }
                    self.touch_reminders();
                    let row = &mut self.rows[at].row;
                    let action = row.action;
                    *row = Row { value, unit, action };
                }
            }
        }
    }

    fn after_start(&mut self, before: Option<Date>) {
        // the end keeps its distance from the start (Bulwark shiftedEnd)
        let Some(b) = before else { return };
        let prev_start = naive_date(b).and_time(self.start.time().map(|t| chrono::NaiveTime::from_hms_opt(t.hour() as u32, t.minute() as u32, 0).unwrap()).unwrap_or_default());
        let end_before = self.end_dt();
        if let Some(e) = ce::shifted_end(prev_start, end_before, self.start_dt()) {
            self.end.set_date(Some(date_of(e.date())));
            if !self.all_day.on() { self.end.set_time(Some(time_of(e))); }
        }
    }

    fn finish(&mut self, a: EdAct) -> Act {
        // the page reads this through `take_act`
        self.act = a;
        Act::Redraw
    }

    pub fn take_act(&mut self) -> EdAct { std::mem::replace(&mut self.act, EdAct::None) }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>, today: NaiveDate) -> Act {
        self.today = today;
        if self.busy { return Act::None; }
        if self.cust.is_some() { return self.cust_key(name, mods, typed, today); }
        let labels = self.labels();
        let td = date_of(today);
        // a calendar open takes the keys
        if self.start.is_open() {
            let (b, bt) = (self.start.date(), self.start_dt());
            let o = self.start.key(name, mods, self.start_r, self.area, td, &labels);
            if o == Outcome::Changed { if self.start.date() != b { self.after_start(b); } else { self.after_start_time(bt); } }
            if o != Outcome::Unused { return Act::Redraw; }
        }
        if self.end.is_open() { let o = self.end.key(name, mods, self.end_r, self.area, td, &labels); if o != Outcome::Unused { return Act::Redraw; } }
        if *name == KeyName::Escape && self.focus == Foc::Guests && !self.sug.is_empty() { self.sug.clear(); return Act::Redraw; }
        if *name == KeyName::Escape { return self.finish(EdAct::Close); }
        if *name == KeyName::Enter && mods.ctrl { return self.finish(EdAct::Save); }
        if calendar_dropdown::tab_key(name, mods) { self.tab(mods.shift); return Act::Redraw; }
        match self.focus {
            Foc::None if *name == KeyName::Enter => return self.finish(EdAct::Save),
            Foc::None => {}
            Foc::StartDate => { let b = self.start.date(); let o = self.start.key(name, mods, self.start_r, self.area, td, &labels); if o == Outcome::Changed { self.after_start(b); } }
            // Enter, Space or Alt+Down open the time list (typing and the arrows as before)
            Foc::StartTime => { let before = self.start_dt(); let o = self.start.time_key_in(name, mods, self.start_r); if o == Outcome::Changed { self.after_start_time(before); } }
            Foc::EndDate => { self.end.key(name, mods, self.end_r, self.area, td, &labels); }
            Foc::EndTime => { self.end.time_key_in(name, mods, self.end_r); }
            Foc::Title => { if *name == KeyName::Enter { self.focus = Foc::StartDate; } else { self.text_key(Foc::Title, name, mods, typed); } }
            Foc::Location => { if *name == KeyName::Enter { self.tab(false); } else { self.text_key(Foc::Location, name, mods, typed); } }
            Foc::Notes => { self.text_key(Foc::Notes, name, mods, typed); }
            Foc::Guests => self.guest_key(name, mods, typed),
        }
        Act::Redraw
    }

    fn after_start_time(&mut self, before: NaiveDateTime) {
        // moving the start time moves the end with it, by the step just made
        if let Some(e) = ce::shifted_end(before, self.end_dt(), self.start_dt()) { self.end.set_date(Some(date_of(e.date()))); self.end.set_time(Some(time_of(e))); }
    }

    fn text_key(&mut self, f: Foc, name: &KeyName, mods: Mods, typed: Option<&str>) {
        if f == Foc::Notes { return; }
        let fld = match f { Foc::Title => &mut self.title, _ => &mut self.location };
        let _ = fld.key_pass(name, mods, typed);
    }

    fn stops(&self) -> Vec<Stop<Foc, DropKind>> {
        use Stop::{Dropdown, Field};
        let mut v = vec![Field(Foc::Title), Dropdown(DropKind::Calendar), Field(Foc::StartDate)];
        if !self.all_day.on() { v.push(Field(Foc::StartTime)); }
        v.push(Field(Foc::EndDate));
        if !self.all_day.on() { v.push(Field(Foc::EndTime)); }
        v.push(Dropdown(DropKind::Repeat));
        v.extend((0..self.rows.len()).map(|i| Dropdown(DropKind::Reminder(Some(i)))));
        v.push(Dropdown(if self.rows.is_empty() { DropKind::Reminder(None) } else { DropKind::AddReminderButton }));
        v.extend([Field(Foc::Location), Field(Foc::Guests), Field(Foc::Notes), Dropdown(DropKind::FreeBusy)]);
        v
    }

    fn tab(&mut self, back: bool) {
        self.tab_from(self.drop.as_ref().map(|d| d.kind), back);
    }

    fn tab_from(&mut self, from: Option<DropKind>, back: bool) {
        if self.focus == Foc::Guests && !self.guest_tf.text().trim().is_empty() { self.add_guest(); }
        let current = from.map_or(Stop::Field(self.focus), Stop::Dropdown);
        match calendar_dropdown::next_stop(&self.stops(), current, back) {
            Stop::Field(focus) => { self.focus = focus; self.drop = None; }
            Stop::Dropdown(kind) => { self.focus = Foc::None; self.drop = self.dropdown_stop(kind); }
        }
        self.guest_tf.focus_text();
        self.refresh_suggestions();
    }

    // ---------------- drawing ----------------

    fn icon_row(&self, p: &mut Painter, pal: &Palette, x: f32, y: f32, icon: &str) {
        p.icon(icon, 16.0, x + 8.0, y + ROW / 2.0, pal.muted);
    }

    fn dropdown(&mut self, p: &mut Painter, pal: &Palette, r: Rect, label: &str, hit: EHit, dot: Option<Rgb>) {
        let active = self.drop.as_mut().filter(|d| Some(d.kind) == Self::drop_kind(&hit));
        let focused = active.is_some();
        let mut hot = self.hover.as_ref() == Some(&hit);
        if let Some(active) = active {
            active.set_anchor(r);
            hot |= active.is_open();
        }
        if hit == EHit::AddReminder {
            calendar_dropdown::draw_placeholder(p, pal, r, label, hot, focused);
        } else {
            calendar_dropdown::draw_field(p, pal, r, label, dot, hot, focused);
        }
        self.hits.push((hit, r));
    }

    fn draw_add_reminder(&mut self, p: &mut Painter, pal: &Palette, r: Rect) {
        let active = self.drop.as_mut().filter(|d| d.kind == DropKind::AddReminderButton);
        let focused = active.is_some();
        let open = active.is_some_and(|drop| { drop.set_anchor(r); drop.is_open() });
        let hit = EHit::AddReminderButton;
        let ix = super::kit::Ix::of(self.hover == Some(hit), self.pressed == Some(hit));
        super::kit::animate(p, super::kit::key(("event-editor", hit)), r.inset(-tk::RADIUS), ix, |p, hovered, pressed| {
            button::draw_with_icon(p, pal, r, Some(icons::PLUS), "Add", button::Kind::Subtle, button::Look { hovered, pressed, focused, open, ..Default::default() });
        });
        self.hits.push((EHit::AddReminderButton, r));
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, win: Rect, m: &Metrics, focused: bool, today: NaiveDate) {
        self.today = today;
        self.hits.clear();
        self.area = win;
        let labels = self.labels();
        let td = date_of(today);
        let n_rows = self.rows.len().max(1);
        // the rows under the (absent) title: the title field, when, repeat and reminders, where, guests, notes
        // the guest field is as high as its chips need at the card's width
        let card_w = W.min(win.w - 32.0).max(200.0);
        let guest_lay = self.guest_tf.layout(p, Rect::new(0.0, 0.0, card_w - 2.0 * overlay::DIALOG_PAD - 32.0, ROW));
        let guest_h = guest_lay.height.max(ROW);
        let content_h = 40.0 + GAP + ROW + GAP + ROW + (n_rows.saturating_sub(1)) as f32 * (ROW + 8.0) + GAP + ROW + GAP + guest_h + GAP + NOTES_H
            + if self.organizer && !self.guests.is_empty() { 30.0 } else { 0.0 }
            + if self.grant_revoked || self.error.is_some() { 24.0 } else { 0.0 };
        let can_save = self.can_save();
        let label = if !can_save && self.busy { "Saving\u{2026}" } else { self.send_label() };
        let dlg = event_dialog(content_h, label);
        let at = |a: EHit, b: EHit| if self.hover == Some(a) { Some(0) } else if self.hover == Some(b) { Some(1) } else { None };
        let look = super::dialog::Look { disabled: 0, hover: at(EHit::Cancel, EHit::Save), pressed: if self.pressed == Some(EHit::Cancel) { Some(0) } else if self.pressed == Some(EHit::Save) { Some(1) } else { None }, focus: None };
        let look = super::dialog::Look { disabled: u32::from(!can_save) << 1, ..look };
        let (fr, _) = dlg.frame(p, pal, win, m.text, look, 1.0, super::kit::key("cal-event-editor"));
        let (card, foot) = (fr.card, fr.foot);
        let x0 = fr.content.x;
        let iw = fr.content.w;
        let mut y = fr.content.y;
        let ring = true;
        // title and calendar
        let cal_w = 170.0;
        let tr = Rect::new(x0, y, iw - cal_w - GAP, 40.0);
        crate::ui::fieldstyle::draw_framed(p, pal, tr, &mut self.title, field::Look { focused: self.focus == Foc::Title, ..Default::default() }, crate::ui::caret::on(self.focus == Foc::Title && focused, tr));
        self.hits.push((EHit::Title, tr));
        let cal = self.cals.get(self.cal).cloned().unwrap_or_default();
        self.dropdown(p, pal, Rect::new(tr.right() + GAP, y + 4.0, cal_w, 32.0), &cal.1, EHit::Cal, Some(cal.2));
        y += 40.0 + GAP;
        // when
        self.icon_row(p, pal, x0, y, icons::CLOCK);
        let mut x = x0 + 32.0;
        let pick_w = if self.all_day.on() { 150.0 } else { 150.0 + datepicker::TIME_GAP + datepicker::TIME_LIST_W };
        self.start_r = Rect::new(x, y, pick_w, ROW);
        datepicker::draw(p, pal, self.start_r, &mut self.start, &labels, datepicker::Look { date_focused: self.focus == Foc::StartDate && focused, time_focused: self.focus == Foc::StartTime && focused, ring, ..Default::default() });
        self.hits.push((EHit::Start, self.start_r));
        x = self.start_r.right() + 10.0;
        p.text(Face::Ui, tk::TEXT, x, y + ROW / 2.0, "to", pal.muted, 20.0);
        x += 26.0;
        self.end_r = Rect::new(x, y, pick_w, ROW);
        datepicker::draw(p, pal, self.end_r, &mut self.end, &labels, datepicker::Look { date_focused: self.focus == Foc::EndDate && focused, time_focused: self.focus == Foc::EndTime && focused, ring, ..Default::default() });
        self.hits.push((EHit::End, self.end_r));
        // all day: right-aligned when it fits, else under
        let tg = Rect::new((card.right() - overlay::DIALOG_PAD - 40.0 - 66.0).max(self.end_r.right() + 12.0), y + 6.0, toggle::TOGGLE_W, toggle::TOGGLE_H);
        toggle::draw_toggle(p, pal, tg, &self.all_day, toggle::Look { hovered: self.hover == Some(EHit::AllDay), ..Default::default() });
        p.text(Face::Ui, tk::TEXT, tg.right() + 8.0, y + ROW / 2.0, "All day", pal.text, 60.0);
        self.hits.push((EHit::AllDay, Rect::new(tg.x, y, tg.w + 70.0, ROW)));
        let hint = if self.all_day.on() { String::new() } else { match &self.tz { Some(z) if z.as_str() != crate::platform::local_tz() => format!("{z} · {}", ce::your_time(self.start_dt(), self.end_dt(), false, z)), _ => String::new() } };
        if !hint.is_empty() { p.text(Face::Ui, tk::TEXT_SMALL, x0 + 32.0, y + ROW + 8.0, &hint, pal.muted, 520.0); }
        y += ROW + GAP;
        // repeat and reminders
        self.icon_row(p, pal, x0, y, icons::RELOAD);
        let rep = match self.repeat { 5 => self.custom.as_ref().map(|r| r.summary()).unwrap_or_else(|| "Custom".into()), i => REPEATS[(i as usize).min(4)].to_string() };
        self.dropdown(p, pal, Rect::new(x0 + 32.0, y, 260.0, ROW), &rep, EHit::Repeat, None);
        let bx = x0 + 32.0 + 260.0 + 24.0;
        p.icon(icons::BELL, 16.0, bx + 8.0, y + ROW / 2.0, pal.muted);
        let mut ry = y;
        if self.rows.is_empty() {
            self.dropdown(p, pal, Rect::new(bx + 32.0, ry, 220.0, ROW), &self.reminder_placeholder(), EHit::AddReminder, None);
        } else {
            for i in 0..self.rows.len() {
                let label = reminders::row_label(&self.rows[i].row);
                self.dropdown(p, pal, Rect::new(bx + 32.0, ry, 220.0, ROW), &label, EHit::Reminder(i), None);
                let xr = Rect::new(bx + 32.0 + 224.0, ry, 28.0, ROW);
                let hit = EHit::RemoveReminder(i);
                super::kit::fill(p, super::kit::key(("event-editor", hit)), xr.inset(2.0), tk::RADIUS, pal.hover, pal.press,
                    super::kit::Ix::of(self.hover == Some(hit), self.pressed == Some(hit)));
                p.icon(icons::CROSS, 12.0, xr.cx(), xr.cy(), pal.muted);
                self.hits.push((EHit::RemoveReminder(i), xr));
                if i == 0 {
                    let w = button::width_with_icon(p, "Add", button::Kind::Subtle);
                    let ar = Rect::new(xr.right() + 4.0, ry, w, ROW);
                    self.draw_add_reminder(p, pal, ar);
                }
                ry += ROW + 8.0;
            }
        }
        if self.rows.is_empty() {
            let w = button::width_with_icon(p, "Add", button::Kind::Subtle);
            let ar = Rect::new(bx + 32.0 + 224.0, y, w, ROW);
            self.draw_add_reminder(p, pal, ar);
        }
        y = ry.max(y + ROW) + if self.rows.len() > 1 { 0.0 } else { 0.0 } + GAP - if self.rows.len() > 1 { 8.0 } else { 0.0 };
        // where
        self.icon_row(p, pal, x0, y, icons::INFO);
        let lr = Rect::new(x0 + 32.0, y, iw - 32.0, ROW);
        crate::ui::fieldstyle::draw_framed(p, pal, lr, &mut self.location, field::Look { focused: self.focus == Foc::Location, ..Default::default() }, crate::ui::caret::on(self.focus == Foc::Location && focused, lr));
        self.hits.push((EHit::Location, lr));
        y += ROW + GAP;
        // guests
        self.icon_row(p, pal, x0, y, icons::PEOPLE);
        let gr = Rect::new(x0 + 32.0, y, iw - 32.0, ROW);
        // the chips stand inside the field's frame (the toolkit's token field), wrapping when they do not fit
        let lay = self.guest_tf.layout(p, gr);
        let gf = Rect::new(gr.x, gr.y, gr.w, lay.height.max(ROW));
        let hov_rm = match lay.hit(&self.guest_tf, gf, self.ptr.0, self.ptr.1) { tokenfield::Hit::Remove(i) => Some(i), _ => None };
        tokenfield::draw(p, pal, gf, &mut self.guest_tf, &lay, tokenfield::Look { focused: self.focus == Foc::Guests && focused, hovered_remove: hov_rm, ..Default::default() }, crate::ui::caret::on(self.focus == Foc::Guests && focused, gf));
        self.hits.push((EHit::Guests, gf));
        self.guest_frame = gf;
        self.guest_layout = lay;
        y = gf.bottom() + GAP;
        if self.organizer && !self.guests.is_empty() {
            let rr = checkbox::rect(p, Rect::new(x0 + 28.0, y - 4.0, iw - 28.0, 28.0), "Send invitations to participants");
            let cl = ChoiceLook { hovered: self.hover == Some(EHit::Send), ..Default::default() };
            checkbox::draw(p, pal, rr, "Send invitations to participants", if self.send { State::Checked } else { State::Unchecked }, cl);
            self.hits.push((EHit::Send, rr));
            y += 30.0;
        }
        // notes
        self.icon_row(p, pal, x0, y, icons::DOC);
        let nr = Rect::new(x0 + 32.0, y, iw - 32.0, NOTES_H);
        p.frame(nr, tk::RADIUS_CARD, pal.field, if self.focus == Foc::Notes && focused { pal.accent } else { mix(pal.line, pal.text, 0.3) });
        self.notes_rect = Rect::new(nr.x + 8.0, nr.y + 4.0, nr.w - 12.0, nr.h - 8.0);
        let colors = AreaColors::from_palette(pal);
        let on = self.focus == Foc::Notes && focused;
        self.notes.draw_highlighted(p, Area::new(self.notes_rect, Face::Ui, tk::TEXT, p.scale), &colors, crate::ui::selection::highlight(pal, false), on, super::caret::on(on, nr));
        self.notes.draw_bars(p, pal, Area::new(self.notes_rect, Face::Ui, tk::TEXT, p.scale), false);
        self.hits.push((EHit::Notes, nr));
        y = nr.bottom() + GAP;
        let error = if self.grant_revoked { Some(GRANT_REVOKED) } else { self.error.as_deref() };
        if let Some(e) = error {
            p.text(Face::Ui, m.text_small, x0, y + 8.0, e, tk::danger_ink(pal), iw);
        }
        // the footer
        let by = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
        let mut fx = foot.x + overlay::DIALOG_PAD;
        if self.deletable() {
            let w = button::width_with_icon(p, "Delete", button::Kind::Subtle);
            let dr = Rect::new(fx, by, w, 32.0);
            super::kit::button(p, pal, super::kit::key(("event-editor", EHit::Delete)), dr, Some(icons::DELETE), "Delete",
                super::kit::Role::Subtle, super::kit::Ix::of(self.hover == Some(EHit::Delete), self.pressed == Some(EHit::Delete)));
            self.hits.push((EHit::Delete, dr));
            fx = dr.right() + 8.0;
        }
        let fb = if self.freebusy == 1 { "Show as free" } else { "Show as busy" };
        self.dropdown(p, pal, Rect::new(fx, by + 2.0, 140.0, 28.0), fb, EHit::FreeBusy, None);
        let (cancel, save) = (fr.buttons[0], fr.buttons[1]);
        dlg.finish(p, pal, &fr);
        if can_save { self.hits.push((EHit::Save, save)); }
        self.hits.push((EHit::Cancel, cancel));
        // popups last
        for pk in [&self.start, &self.end] {
            if pk.is_open() && self.cust.is_none() {
                let hov = pk.calendar_layout().zip(pk.calendar()).and_then(|(l, c)| l.hit(c, if labels.first_weekday < 7 { labels.first_weekday } else { 0 }, self.ptr.0, self.ptr.1));
                datepicker::draw_popup(p, pal, pk, &labels, td, hov.filter(|h| matches!(h, CalendarHit::Day(_) | CalendarHit::Previous | CalendarHit::Next)), false);
            }
        }
        // the time list of a start or end time (toolkit #186), placed and drawn by the toolkit
        if self.cust.is_none() {
            let now = chrono::Local::now().time();
            let now = Time::new(chrono::Timelike::hour(&now) as u8, chrono::Timelike::minute(&now) as u8).unwrap_or(Time::new(9, 0).unwrap());
            for pk in [&mut self.start, &mut self.end] {
                pk.set_now(now);
                datepicker::draw_time_list(p, pal, pk, self.area);
            }
        }
        if !self.sug.is_empty() && self.cust.is_none() {
            let rows = self.sug.len();
            let fr = self.guest_frame;
            let h = rows as f32 * 40.0 + 8.0;
            let mut r = Rect::new(fr.x, fr.bottom() + 2.0, fr.w.min(380.0), h);
            if r.bottom() > self.area.bottom() - 8.0 { r.y = (fr.y - h - 2.0).max(8.0); }
            crate::ui::elevation::mid(p, r, 8.0, pal.dark);
            p.frame(r, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
            for (i, s) in self.sug.clone().iter().enumerate() {
                let row = Rect::new(r.x + 4.0, r.y + 4.0 + i as f32 * 40.0, r.w - 8.0, 40.0);
                if self.hover == Some(EHit::Sugg(i)) || i == self.sug_at { p.rbox(row, tk::RADIUS, pal.hover); }
                let sr = crate::chips::suggestion_row(s);
                let av = Rect::new(row.x + 8.0, row.cy() - 14.0, 28.0, 28.0);
                p.rbox(av, tk::RADIUS_PILL, mix(pal.on, pal.accent, 0.3));
                p.text_center(Face::Semibold, tk::TEXT_LABEL, av, &sr.initials, pal.text);
                if sr.detail.is_empty() { p.text(Face::Ui, tk::TEXT, av.right() + 10.0, row.cy(), &sr.name, pal.text, row.right() - av.right() - 18.0); }
                else {
                    p.text(Face::Ui, tk::TEXT, av.right() + 10.0, row.cy() - 8.0, &sr.name, pal.text, row.right() - av.right() - 18.0);
                    p.text(Face::Ui, tk::TEXT_CAPTION, av.right() + 10.0, row.cy() + 9.0, &sr.detail, pal.muted, row.right() - av.right() - 18.0);
                }
                self.hits.push((EHit::Sugg(i), row));
            }
        }
        if self.cust.is_some() { self.draw_cust(p, pal, win, focused); }
        if let Some(d) = self.drop.as_mut() { d.draw_menu(p, pal, self.area); }
        if self.focus == Foc::Notes || self.focus == Foc::Location { let _ = draw_ring; }
    }
}

/// The editor's single-line fields, for the pointer's editing (`ui::textin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey { Title, Location, Guests, N, Count }

impl Editor {
    /// Field `k` takes the keyboard, as a left press on it would, but nothing else of a press
    /// happens (a right press: it never holds a guest chip's remove button).
    pub fn focus_text(&mut self, k: TextKey) {
        self.drop = None;
        match k {
            TextKey::Title => self.focus = Foc::Title,
            TextKey::Location => self.focus = Foc::Location,
            TextKey::Guests => { self.focus = Foc::Guests; self.guest_tf.focus_text(); }
            TextKey::N | TextKey::Count => if let Some(c) = self.cust.as_deref_mut() { c.focus = if k == TextKey::N { CFoc::N } else { CFoc::Count }; },
        }
    }

    /// Where `h` was last drawn (nothing when it was not).
    fn hit_rect(&self, h: &EHit) -> Rect { self.hits.iter().rev().find(|(k, _)| k == h).map(|(_, r)| *r).unwrap_or_default() }
}

impl textin::Fields for Editor {
    type Key = TextKey;

    fn text_at(&self, x: f32, y: f32) -> Option<TextKey> {
        // a list, a calendar or the custom dialog's until date open takes the press first
        if self.busy || self.drop.as_ref().is_some_and(Drop::is_open) || self.start.is_open() || self.end.is_open() { return None; }
        let top = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h);
        match (self.cust.as_ref(), top) {
            (Some(c), _) if c.until.is_open() => None,
            (Some(_), Some(EHit::CN)) => Some(TextKey::N),
            (Some(_), Some(EHit::CCount)) => Some(TextKey::Count),
            (Some(_), _) => None,
            (None, Some(EHit::Title)) => Some(TextKey::Title),
            (None, Some(EHit::Location)) => Some(TextKey::Location),
            (None, Some(EHit::Guests)) => Some(TextKey::Guests),
            _ => None,
        }
    }

    fn text_focus(&self) -> Option<TextKey> {
        // while it saves, nothing edits (a menu's Paste included)
        if self.busy { return None; }
        if let Some(c) = self.cust.as_ref() {
            return match c.focus { CFoc::N => Some(TextKey::N), CFoc::Count => Some(TextKey::Count), CFoc::None | CFoc::Until => None };
        }
        match self.focus {
            Foc::Title => Some(TextKey::Title),
            Foc::Location => Some(TextKey::Location),
            Foc::Guests if self.guest_tf.focused_token().is_none() => Some(TextKey::Guests),
            _ => None,
        }
    }

    fn text_slots(&mut self) -> Vec<Slot<'_, TextKey>> {
        let (tr, lr, nr, cr) = (self.hit_rect(&EHit::Title), self.hit_rect(&EHit::Location), self.hit_rect(&EHit::CN), self.hit_rect(&EHit::CCount));
        let mut v = vec![
            Slot { key: TextKey::Title, field: Field::Framed(&mut self.title), input: &mut self.title_in, r: tr },
            Slot { key: TextKey::Location, field: Field::Framed(&mut self.location), input: &mut self.location_in, r: lr },
            Slot { key: TextKey::Guests, field: Field::Token(&mut self.guest_tf, self.guest_layout.clone()), input: &mut self.guest_in, r: self.guest_frame },
        ];
        if let Some(c) = self.cust.as_deref_mut() {
            v.push(Slot { key: TextKey::N, field: Field::Framed(&mut c.n), input: &mut c.n_in, r: nr });
            if c.ends == 2 { v.push(Slot { key: TextKey::Count, field: Field::Framed(&mut c.count), input: &mut c.count_in, r: cr }); }
        }
        v
    }

    fn text_edited(&mut self, k: TextKey) {
        match k {
            TextKey::Guests => {
                self.error = None;
                if self.guest_tf.text().trim_end().ends_with([',', ';']) { self.add_guest(); }
                self.refresh_suggestions();
            }
            // the repeat's numbers take digits only, pasted or typed
            TextKey::N | TextKey::Count => {
                if let Some(c) = self.cust.as_deref_mut() {
                    let f = if k == TextKey::N { &mut c.n } else { &mut c.count };
                    let digits: String = f.text().chars().filter(|ch| ch.is_ascii_digit()).collect();
                    if digits != f.text() { f.field_mut().set_text(&digits); }
                }
            }
            TextKey::Title | TextKey::Location => {}
        }
    }

    fn text_menu_open(&self) -> bool {
        self.title_in.menu_open() || self.location_in.menu_open() || self.guest_in.menu_open()
            || self.cust.as_ref().is_some_and(|c| c.n_in.menu_open() || c.count_in.menu_open())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cals() -> Vec<Value> {
        vec![json!({"id": "c1", "name": "Personal", "isDefault": true, "myRights": {"mayWriteAll": true}}),
             json!({"id": "c2", "name": "Holidays", "myRights": {"mayWriteAll": false, "mayWriteOwn": false, "mayAddItems": false}})]
    }

    fn dt(s: &str) -> NaiveDateTime { crate::recurrence::parse_local(s).unwrap() }

    /// The editor drawn once at 1280 x 800 (its fields' rectangles are known after a draw).
    fn drawn(e: &mut Editor, gfx: &mut mdshared_ui::gfx::Gfx) {
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut p = Painter::new(&mut bmp, gfx, 1.0);
        e.draw(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, 1280.0, 800.0), &crate::ui::metrics::Metrics::DEFAULT, true, NaiveDate::from_ymd_opt(2026, 11, 27).unwrap());
    }

    /// Where the title's text has `prefix` before it (half a pixel past that stop).
    fn title_x(gfx: &mut mdshared_ui::gfx::Gfx, r: Rect, prefix: &str) -> f32 {
        let mut bmp = mdshared_text::Bitmap::new(4, 4);
        let mut p = Painter::new(&mut bmp, gfx, 1.0);
        r.x + field::PAD + p.measure(Face::Semibold, field::TEXT, prefix) + 0.5
    }

    /// A press and release of the title's input at `x` (the route `FramedField::on_event` takes for
    /// a press on the text): what it answered, the caret and the selected text.
    fn press_title(e: &mut Editor, gfx: &mut mdshared_ui::gfx::Gfx, r: Rect, x: f32, mods: Mods, at: std::time::Instant) -> (mdshared_ui::textfield::FieldOutcome, (usize, usize), String) {
        use crate::ui::textin::Fields;
        let y = r.cy();
        let mut slots = e.text_slots();
        let s = slots.iter_mut().find(|s| s.key == TextKey::Title).unwrap();
        assert_eq!(s.r, r, "the slot is where the title was drawn");
        let Field::Framed(f) = &mut s.field else { panic!("a framed field") };
        let area = f.input_area(s.r, 1.0);
        let o = s.input.press(f.field_mut(), gfx, area, (x, y), mods, at);
        s.input.release(f.field_mut(), gfx, area, (x, y), at);
        (o, f.field().caret(), f.field().selected_text().to_string())
    }

    #[test]
    fn the_custom_repeat_dialog_owns_the_card_and_backdrop() {
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        drawn(&mut e, &mut gfx);
        let editor = e.hit_rect(&EHit::Cal);
        assert_eq!(e.dropdown_at(editor.cx(), editor.cy()).map(|d| d.0), Some(DropKind::Calendar));
        e.open_cust();
        assert!(e.dropdown_at(editor.cx(), editor.cy()).is_none(), "one frame behind the new dialog");
        drawn(&mut e, &mut gfx);
        let unit = e.hit_rect(&EHit::CUnit);
        let card = e.hit_rect(&EHit::CustCard);
        let backdrop = e.hit_rect(&EHit::CustBackdrop);
        assert!(backdrop.contains(editor.cx(), editor.cy()));
        assert!(card.contains(unit.cx(), unit.cy()));
        assert_eq!(e.dropdown_at(unit.cx(), unit.cy()).map(|d| d.0), Some(DropKind::CUnit));
        assert!(e.dropdown_at(editor.cx(), editor.cy()).is_none());
        assert!(e.dropdown_at(card.x + 3.0, card.y + 3.0).is_none());
        e.press(editor.cx(), editor.cy(), 1);
        e.release(editor.cx(), editor.cy());
        assert!(e.custom_rule().is_some());
        assert!(e.drop.is_none());
    }

    #[test]
    fn enter_from_the_dropdowns_default_focus_uses_save_or_done() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        let today = e.today;
        e.title.field_mut().set_text("Meeting");
        e.focus = Foc::None;
        e.key(&KeyName::Backspace, Mods::default(), None, today);
        assert_eq!(e.title.text(), "Meeting");
        e.key(&KeyName::Enter, Mods::default(), None, today);
        assert!(matches!(e.take_act(), EdAct::Save));
        e.open_cust();
        let cust = e.cust.as_mut().unwrap();
        cust.focus = CFoc::None;
        cust.unit = 0;
        e.key(&KeyName::Enter, Mods::default(), None, today);
        assert!(e.custom_rule().is_none());
        assert_eq!(e.repeat, 1);
    }

    #[test]
    fn the_title_takes_the_pointer_where_it_lands() {
        use crate::ui::textin::Fields;
        use mdshared_ui::textfield::FieldOutcome;
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.set_title("Quarterly planning review");
        drawn(&mut e, &mut gfx);
        let r = e.hit_rect(&EHit::Title);
        assert!(r.w > 100.0, "the title was drawn: {r:?}");
        let x = title_x(&mut gfx, r, "Quarterly pl");
        // the page puts a press there on the title, which has the keyboard
        assert_eq!(e.text_at(x, r.cy()), Some(TextKey::Title));
        assert_eq!(e.text_focus(), Some(TextKey::Title));
        let t0 = std::time::Instant::now();
        let ms = |n: u64| t0 + std::time::Duration::from_millis(n);
        let none = Mods::default();
        // a click in the middle of "planning": the caret there (the field had it at the end)
        assert_eq!(press_title(&mut e, &mut gfx, r, x, none, ms(0)), (FieldOutcome::Focus, (12, 12), String::new()));
        // Shift+click later in the text extends the selection from there
        let x2 = title_x(&mut gfx, r, "Quarterly planning re");
        assert_eq!(press_title(&mut e, &mut gfx, r, x2, Mods { shift: true, ..none }, ms(2000)).2, "anning re");
        // a double click selects the word, a third click everything
        assert_eq!(press_title(&mut e, &mut gfx, r, x, none, ms(4000)).2, "");
        assert_eq!(press_title(&mut e, &mut gfx, r, x, none, ms(4100)).2, "planning");
        assert_eq!(press_title(&mut e, &mut gfx, r, x, none, ms(4200)).2, "Quarterly planning review");
    }

    #[test]
    fn a_right_press_on_a_guest_chip_holds_nothing_and_a_saving_editor_edits_nothing() {
        use crate::ui::textin::Fields;
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec!["me@example.com".into()], "UTC".into(), None);
        e.add_guest_text("ada@example.org").unwrap();
        drawn(&mut e, &mut gfx);
        let (f, lay) = (e.guest_frame, e.guest_layout.clone());
        // a point on the chip's remove button
        let at = (0..f.w as i32).flat_map(|i| (0..f.h as i32).map(move |j| (f.x + i as f32, f.y + j as f32)))
            .find(|&(x, y)| matches!(lay.hit(&e.guest_tf, f, x, y), tokenfield::Hit::Remove(0))).expect("the chip's remove button");
        assert_eq!(e.text_at(at.0, at.1), Some(TextKey::Guests));
        // a right press only gives the guests the keyboard: the later release removes nothing
        e.focus_text(TextKey::Guests);
        e.release(at.0, at.1);
        assert_eq!(e.guests.len(), 1, "a right press holds no remove button");
        assert_eq!(e.text_focus(), Some(TextKey::Guests));
        // (a left press there does remove it on release, as before)
        e.press(at.0, at.1, 1);
        e.release(at.0, at.1);
        assert!(e.guests.is_empty());
        // while it saves, no field has the keyboard (Shift+F10 and a menu's Paste reach nothing)
        e.busy = true;
        assert_eq!(e.text_focus(), None);
    }

    #[test]
    fn leaving_the_page_closes_a_fields_edit_menu() {
        use crate::ui::textin::{self, Field, Fields};
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.set_title("Quarterly planning review");
        drawn(&mut e, &mut gfx);
        let r = e.hit_rect(&EHit::Title);
        {
            let mut slots = e.text_slots();
            let s = slots.iter_mut().find(|s| s.key == TextKey::Title).unwrap();
            let Field::Framed(f) = &mut s.field else { panic!("a framed field") };
            let area = f.input_area(s.r, 1.0);
            s.input.secondary_press(f.field_mut(), &mut gfx, area, (r.cx(), r.cy()), std::time::Instant::now());
        }
        assert!(e.text_menu_open(), "a right press opened the title's menu");
        assert!(textin::cancel_inputs(&mut e), "the menu was closed");
        assert!(!e.text_menu_open());
    }

    #[test]
    fn a_dialog_over_the_editor_keeps_the_pointer_off_its_fields() {
        use crate::ui::textin::Fields;
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        drawn(&mut e, &mut gfx);
        let r = e.hit_rect(&EHit::Title);
        assert_eq!(e.text_at(r.cx(), r.cy()), Some(TextKey::Title));
        // the custom repeat dialog: its "every N" box has the keyboard, the title is under it
        e.open_cust();
        drawn(&mut e, &mut gfx);
        assert_eq!(e.text_at(r.cx(), r.cy()), None);
        assert_eq!(e.text_focus(), Some(TextKey::N));
        let n = e.hit_rect(&EHit::CN);
        assert_eq!(e.text_at(n.cx(), n.cy()), Some(TextKey::N));
        // a pasted word in a number box leaves its digits
        if let Some(c) = e.cust.as_deref_mut() { c.n.field_mut().set_text("1x2"); }
        e.text_edited(TextKey::N);
        assert_eq!(e.cust.as_ref().unwrap().n.text(), "12");
        // every box has a timer of its own
        let names: Vec<&str> = e.text_slots().iter().map(|s| s.input.timer()).collect();
        let mut uniq = names.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), names.len(), "{names:?}");
        assert!(!names.contains(&mdshared_ui::textfield::INPUT_TIMER));
    }

    #[test]
    fn an_all_day_event_made_timed_gets_the_local_zone() {
        let ev = json!({"@type": "Event", "title": "Day", "start": "2026-06-10T00:00:00", "duration": "P1D", "showWithoutTime": true, "calendarIds": {"c1": true}});
        let mut e = Editor::edit(ev, String::new(), None, &cals(), vec![]);
        e.set_all_day_on(false);
        assert_eq!(e.form().tz.as_deref(), Some(crate::platform::local_tz().as_str()));
    }

    #[test]
    fn an_event_in_another_zone_says_so_and_shows_your_time() {
        let ev = json!({"@type": "Event", "title": "NY", "start": "2026-06-10T09:00:00", "duration": "PT1H", "timeZone": "America/New_York", "calendarIds": {"c1": true}});
        let e = Editor::edit(ev, String::new(), None, &cals(), vec![]);
        assert_eq!(e.tz.as_deref(), Some("America/New_York"));
        let hint = ce::your_time(e.start_dt(), e.end_dt(), false, "America/New_York");
        if crate::platform::local_tz() == "America/New_York" { assert!(hint.is_empty()); } else { assert!(hint.starts_with("Your time: "), "{hint}"); }
    }

    /// Against the local Stalwart (alice): an event in another zone opens on its own clock with
    /// the zone and "Your time"; an edited task (steps, priority, repeat) persists. Cleans up.
    /// `cargo test live_cal_editor -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_cal_editor() {
        use crate::cal_extra as cx;
        let c = crate::live_stalwart::connect("alice@barbican.test", "alice-pw-1234");
        let acc = c.account_for("urn:ietf:params:jmap:calendars");
        let l = crate::calendar::fetch_all(&c).expect("loaded");
        let sid = l.cals.iter().find(|c| c["isDefault"] == true).or(l.cals.first()).and_then(|c| c["id"].as_str()).expect("a calendar").to_string();
        let local = crate::platform::local_tz();
        let zone = if local == "America/New_York" { "Asia/Tokyo" } else { "America/New_York" };
        let id = ce::create(&c, &acc, json!({"@type": "Event", "title": "Zone probe", "start": "2030-06-10T09:00:00", "duration": "PT1H", "timeZone": zone, "calendarIds": {sid.clone(): true}}), false).expect("event created");
        let tid = ce::create(&c, &acc, json!({"@type": "Task", "title": "Task probe", "calendarIds": {sid.clone(): true}}), false).expect("task created");
        let l = crate::calendar::fetch_all(&c).unwrap();
        let ev = l.events.iter().find(|e| e["title"] == "Zone probe").cloned().expect("event read back");
        let e = Editor::edit(ev, String::new(), None, &l.cals, vec![]);
        let hint = ce::your_time(e.start_dt(), e.end_dt(), false, e.tz.as_deref().unwrap());
        eprintln!("zone {zone}, local {local}: editor shows {} with hint {hint:?}", e.start_dt());
        assert_eq!(e.tz.as_deref(), Some(zone));
        assert_eq!(e.start_dt().time().hour(), 9);
        assert!(hint.starts_with("Your time: "));
        let task = l.events.iter().find(|e| e["title"] == "Task probe").cloned().expect("task read back");
        let old = cx::task_form(Some(&task));
        let mut new = old.clone();
        new.priority = 1; new.repeat = 2; new.steps = vec![("one".into(), true), ("two".into(), false)];
        let patch = cx::task_patch(&old, &new, &local);
        ce::update(&c, task["id"].as_str().unwrap(), patch, false).expect("task updated");
        let l = crate::calendar::fetch_all(&c).unwrap();
        let task = l.events.iter().find(|e| e["title"] == "Task probe").cloned().unwrap();
        let back = cx::task_form(Some(&task));
        eprintln!("task read back: priority {} repeat {} steps {:?}", back.priority, back.repeat, back.steps);
        let ok = back.priority == 1 && back.repeat == 2 && back.steps == new.steps;
        for i in [id, tid] { let _ = ce::destroy(&c, &i, false); }
        let l = crate::calendar::fetch_all(&c).unwrap();
        eprintln!("left over: {}", l.events.iter().filter(|e| e["title"] == "Zone probe" || e["title"] == "Task probe").count());
        assert!(ok);
    }

    #[test]
    fn a_new_event_is_built_from_the_fields() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec!["me@example.com".into()], "Europe/Berlin".into(), None);
        e.title.field_mut().set_text("  Review  ");
        e.location.field_mut().set_text("Room 2");
        e.guest_tf.field_mut().set_text("bob@example.org");
        assert!(e.save_out().is_some());
        let out = e.out();
        assert_eq!(out.form.calendar, "c1", "the default calendar, not the read-only one");
        assert_eq!(e.cals.len(), 1);
        let (d, send) = ce::build_data(&out.form, None, None);
        assert_eq!(d["title"], "Review");
        assert_eq!(d["start"], "2026-11-27T14:00:00");
        assert_eq!(d["duration"], "PT1H");
        assert_eq!(d["timeZone"], "Europe/Berlin");
        assert_eq!(d["locations"]["l1"]["name"], "Room 2");
        assert!(send, "an organizer with a guest sends the invitation");
        assert!(d["participants"].is_object());
        assert_eq!(e.send_label(), "Save and send");
    }

    #[test]
    fn all_day_is_one_day_and_back_to_a_time() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.set_all_day(true);
        let f = e.form();
        assert!(f.all_day && f.tz.is_none());
        assert_eq!(ce::build_data(&f, None, None).0["duration"], "P1D");
        e.end.set_date(Some(date_of(NaiveDate::from_ymd_opt(2026, 11, 29).unwrap())));
        assert_eq!(ce::build_data(&e.form(), None, None).0["duration"], "P3D");
        e.set_all_day(false);
        assert_eq!(e.start_dt(), dt("2026-11-27T09:00:00"));
        assert_eq!(e.end_dt(), dt("2026-11-29T10:00:00"));
    }

    #[test]
    fn moving_the_start_date_moves_the_end() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:30:00"), false, &cals(), vec![], "UTC".into(), None);
        let before = e.start.date();
        e.start.set_date(Some(date_of(NaiveDate::from_ymd_opt(2026, 12, 2).unwrap())));
        e.after_start(before);
        assert_eq!(e.end_dt(), dt("2026-12-02T15:30:00"));
    }

    #[test]
    fn an_untouched_edit_writes_nothing_new() {
        let ev = json!({"id": "e1", "title": "Q3 planning", "start": "2026-11-26T09:30:00", "duration": "PT1H30M", "timeZone": "Europe/Berlin", "showWithoutTime": false,
            "calendarIds": {"c1": true}, "description": "Line one\nLine two", "useDefaultAlerts": false,
            "alerts": {"a1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT15M", "relativeTo": "start"}, "action": "display"}},
            "locations": {"l1": {"@type": "Location", "name": "Room 2"}}});
        let e = Editor::edit(ev.clone(), "e1".into(), None, &cals(), vec!["me@example.com".into()]);
        let f = e.form();
        assert_eq!(f.title, "Q3 planning");
        assert_eq!(f.description, "Line one\nLine two", "a note with line breaks is kept whole until it is edited");
        assert_eq!(e.start_dt(), dt("2026-11-26T09:30:00"));
        assert_eq!(e.end_dt(), dt("2026-11-26T11:00:00"));
        let (d, _) = ce::build_data(&f, Some(&ev), None);
        assert!(d.get("description").is_none() && d.get("locations").is_none(), "unchanged fields stay out of the patch");
        assert!(d.get("alerts").is_none(), "the reminder row left as it was keeps its alert");
        // edited: the new text goes
        let mut e = e;
        e.notes.set_text("New notes");
        assert_eq!(e.form().description, "New notes");
    }

    #[test]
    fn a_booking_with_only_a_foreign_organizer_keeps_it_on_save_and_move() {
        // an imported booking .ics: its organizer is someone else and it lists nobody else
        let ev = json!({"id": "b1", "title": "Haircut", "start": "2026-11-26T09:30:00", "duration": "PT30M", "timeZone": "Europe/Berlin",
            "calendarIds": {"c1": true}, "organizerCalendarAddress": "mailto:bookings@salon.example",
            "participants": {"o": {"@type": "Participant", "email": "bookings@salon.example", "roles": {"owner": true}}}});
        let me = vec!["me@example.com".to_string()];
        let e = Editor::edit(ev.clone(), "b1".into(), None, &cals(), me.clone());
        assert!(!e.organizer, "a foreign organizer is not the user");
        let (d, send) = ce::build_data(&e.form(), Some(&ev), None);
        assert!(!send);
        assert!(d.get("participants").is_none() && d.get("organizerCalendarAddress").is_none(), "save keeps the organizer: {d:?}");
        let out = e.moved(dt("2026-11-27T10:00:00"));
        let (d, send) = ce::build_data(&out.form, out.event.as_ref(), None);
        assert!(!send);
        assert_eq!(d["start"], "2026-11-27T10:00:00");
        assert!(d.get("participants").is_none() && d.get("organizerCalendarAddress").is_none(), "a move keeps the organizer: {d:?}");
        // with no organizer at all the event is the user's
        let mine = json!({"id": "m1", "title": "Focus", "start": "2026-11-26T09:30:00", "duration": "PT30M", "calendarIds": {"c1": true}});
        assert!(Editor::edit(mine, "m1".into(), None, &cals(), me).organizer);
    }

    #[test]
    fn an_invited_guest_saving_sends_nothing_and_writes_no_participants() {
        let ev = json!({"id": "i1", "title": "Review", "start": "2026-11-26T09:30:00", "duration": "PT1H", "timeZone": "Europe/Berlin",
            "calendarIds": {"c1": true}, "organizerCalendarAddress": "mailto:boss@y.org",
            "participants": {"o": {"email": "boss@y.org", "roles": {"owner": true}}, "a": {"email": "me@example.com", "roles": {"attendee": true}},
                "b": {"email": "ann@y.org", "roles": {"attendee": true}}}});
        let e = Editor::edit(ev.clone(), "i1".into(), None, &cals(), vec!["me@example.com".into()]);
        let out = e.moved(dt("2026-11-26T11:00:00"));
        let (d, send) = ce::build_data(&out.form, out.event.as_ref(), None);
        assert!(!send, "only the organizer sends");
        assert!(d.get("participants").is_none() && d.get("organizerCalendarAddress").is_none(), "{d:?}");
    }

    #[test]
    fn reminders_are_rows_and_touching_them_leaves_the_defaults() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        assert!(e.form().use_default_alerts);
        e.choose(DropKind::Reminder(None), 3);
        let f = e.form();
        assert!(!f.use_default_alerts);
        assert_eq!(f.rows.len(), 1);
        assert_eq!(reminders::row_label(&f.rows[0].row), "15 minutes before");
        e.choose(DropKind::Reminder(Some(0)), 0);
        assert!(e.form().rows.is_empty(), "No reminder removes the row");
    }

    #[test]
    fn a_keyboard_repeat_pick_keeps_its_tab_position_and_allows_explicit_save() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        let r = Rect::new(0.0, 0.0, 220.0, 32.0);
        e.hits.extend([(EHit::Repeat, r), (EHit::AddReminder, r)]);
        e.focus = Foc::None;
        e.drop = e.dropdown_stop(DropKind::Repeat);
        e.dropdown_choice(DropKind::Repeat, 1);
        assert_eq!(e.form().repeat, 1);
        assert_eq!(e.drop.as_ref().map(|d| d.kind), Some(DropKind::Repeat));
        e.key(&KeyName::Tab, Mods::default(), None, today);
        assert_eq!(e.drop.as_ref().map(|d| d.kind), Some(DropKind::Reminder(None)));
        e.key(&KeyName::Enter, Mods { ctrl: true, ..Mods::default() }, None, today);
        assert_eq!(e.take_act(), EdAct::Save);
    }

    #[test]
    fn adding_and_removing_reminders_keep_focus_on_a_visible_field() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        let r = Rect::new(0.0, 0.0, 220.0, 32.0);
        e.drop = Some(e.dropdown_for(DropKind::Reminder(None), r));
        e.dropdown_choice(DropKind::Reminder(None), 2);
        assert_eq!(e.drop.as_ref().map(|d| d.kind), Some(DropKind::AddReminderButton));
        e.drop = Some(e.dropdown_for(DropKind::Reminder(Some(0)), r));
        e.dropdown_choice(DropKind::Reminder(Some(0)), 0);
        assert_eq!(e.drop.as_ref().map(|d| d.kind), Some(DropKind::Reminder(None)));
    }

    #[test]
    fn a_series_occurrence_asks_which_ones() {
        let ev = json!({"id": "s1", "title": "Standup", "start": "2026-11-02T09:00:00", "duration": "PT30M", "timeZone": "UTC", "calendarIds": {"c1": true},
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly"}]});
        let e = Editor::edit(ev, "s1|2026-11-09T09:00:00".into(), Some(("2026-11-09T09:00:00".into(), dt("2026-11-09T09:00:00"), dt("2026-11-09T09:30:00"))), &cals(), vec![]);
        assert!(e.out().series);
        assert_eq!(e.repeat, 2);
        assert_eq!(e.start_dt(), dt("2026-11-09T09:00:00"));
    }

    #[test]
    fn an_edited_event_offers_only_calendars_of_its_own_account() {
        let mut cs = cals();
        cs.push(json!({"id": "acc2~c9", "name": "Other", "myRights": {"mayWriteAll": true}}));
        cs.push(json!({"id": "c1", "name": "Dup", "myRights": {"mayWriteAll": true}}));
        let ev = json!({"id": "e1", "title": "Lunch", "start": "2026-11-09T09:00:00", "duration": "PT30M", "calendarIds": {"c1": true}});
        let mut e = Editor::edit(ev, "e1".into(), None, &cs, vec![]);
        assert!(!e.set_calendar_named("acc2~c9"));
        assert!(!e.set_calendar_named("Other"));
    }

    #[test]
    fn a_chosen_repeat_reaches_the_data() {
        let mut e = Editor::new_event(dt("2026-12-07T09:00:00"), dt("2026-12-07T10:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.set_repeat(2);
        let f = e.save_out().unwrap().form;
        assert_eq!(f.repeat, 2);
        let (d, _) = ce::build_data(&f, None, None);
        assert_eq!(d["recurrenceRules"][0]["frequency"], "weekly");
    }

    /// The start time's list (toolkit #186): Enter opens it on the time, Down and Enter pick the
    /// next quarter, and the end keeps its hour after the start; Escape closes it.
    #[test]
    fn the_start_time_list_picks_a_quarter_and_moves_the_end() {
        let mut e = Editor::new_event(dt("2026-12-07T09:00:00"), dt("2026-12-07T10:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.area = Rect::new(0.0, 0.0, 1280.0, 800.0);
        e.start_r = Rect::new(100.0, 200.0, 150.0 + datepicker::TIME_GAP + datepicker::TIME_LIST_W, 32.0);
        e.end_r = Rect::new(100.0, 240.0, 150.0 + datepicker::TIME_GAP + datepicker::TIME_LIST_W, 32.0);
        e.focus = Foc::StartTime;
        let k = |e: &mut Editor, n: KeyName| { e.key(&n, Mods::default(), None, NaiveDate::default()); };
        k(&mut e, KeyName::Enter);
        assert!(e.start.time_list_open(), "Enter opens the list");
        k(&mut e, KeyName::Down);
        k(&mut e, KeyName::Enter);
        assert!(!e.start.time_list_open());
        assert_eq!(e.start_dt(), dt("2026-12-07T09:15:00"));
        assert_eq!(e.end_dt(), dt("2026-12-07T10:15:00"), "the end keeps its distance");
        k(&mut e, KeyName::Enter);
        assert!(e.start.time_list_open());
        k(&mut e, KeyName::Escape);
        assert!(!e.start.time_list_open(), "Escape closes the list, not the editor");
        // the time changing under an open list closes it (toolkit #194: no stale pick)
        k(&mut e, KeyName::Enter);
        assert!(e.start.time_list_open());
        e.start.set_time(Some(Time::new(11, 0).unwrap()));
        assert!(!e.start.time_list_open(), "a new time closes the list");
        // and the all-day switch (the time goes) closes the end's list
        e.focus = Foc::EndTime;
        k(&mut e, KeyName::Enter);
        assert!(e.end.time_list_open());
        e.end.set_time(None);
        assert!(!e.end.time_list_open());
    }

    fn people() -> Rc<Sources> {
        Rc::new(Sources {
            contacts: vec![("Ada Fernwood".into(), "ada@example.org".into()), ("Basil Quarry".into(), "basil@example.org".into())],
            groups: vec![("g1".into(), "Project team".into(), vec![crate::recipients::Recipient { name: "Ada Fernwood".into(), email: "ada@example.org".into(), group: None },
                crate::recipients::Recipient { name: "Basil Quarry".into(), email: "basil@example.org".into(), group: None }])],
            recent: vec![],
        })
    }

    #[test]
    fn typing_a_guest_suggests_contacts_and_picking_makes_a_chip() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec!["me@example.com".into()], "UTC".into(), None);
        e.set_sources(people());
        e.focus = Foc::Guests;
        for ch in "ad".chars() { e.key(&KeyName::Char(ch), Mods::default(), Some(&ch.to_string()), NaiveDate::default()); }
        assert!(e.sug.iter().any(|s| s.email == "ada@example.org"), "{:?}", e.sug);
        e.key(&KeyName::Enter, Mods::default(), None, NaiveDate::default());
        assert_eq!(e.guests.len(), 1);
        assert_eq!(e.guest_tf.tokens().collect::<Vec<_>>(), ["Ada Fernwood"]);
        assert!(e.guest_tf.text().is_empty() && e.sug.is_empty());
        // someone already a guest is not suggested again; a group adds its members
        for ch in "ada".chars() { e.key(&KeyName::Char(ch), Mods::default(), Some(&ch.to_string()), NaiveDate::default()); }
        assert_eq!(e.sug.iter().filter(|s| s.email == "ada@example.org").count(), 0);
        e.sug = vec![Suggestion { name: "Project team".into(), email: String::new(), group: Some(("g1".into(), 2)) }];
        e.pick_suggestion(0);
        assert_eq!(e.guests.len(), 2, "Ada was there already");
        // Backspace on an empty text takes the last chip into the keyboard, the next removes it
        e.key(&KeyName::Backspace, Mods::default(), None, NaiveDate::default());
        e.key(&KeyName::Backspace, Mods::default(), None, NaiveDate::default());
        assert_eq!(e.guests.len(), 1);
        assert_eq!(e.guest_tf.tokens().len(), 1);
    }

    #[test]
    fn a_comma_turns_the_typed_address_into_a_chip() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec!["me@example.com".into()], "UTC".into(), None);
        e.focus = Foc::Guests;
        for ch in "zed@example.org,".chars() { e.key(&KeyName::Char(ch), Mods::default(), Some(&ch.to_string()), NaiveDate::default()); }
        assert_eq!(e.guests.len(), 1);
        assert_eq!(e.guests[0].email, "zed@example.org");
    }

    #[test]
    fn the_custom_repeat_dialog_writes_its_rule() {
        // Friday 2026-11-27 is the fourth Friday and the last one of the month
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.choose(DropKind::Repeat, 5);
        assert!(e.cust.is_some());
        let r = e.custom_rule().unwrap();
        assert_eq!((r.freq.as_str(), r.interval), ("weekly", 1));
        assert_eq!(r.by_day, vec![(chrono::Weekday::Fri, None)], "the start's weekday");
        {
            let c = e.cust.as_mut().unwrap();
            c.n.field_mut().set_text("2");
            c.days[0] = true;
            c.ends = 2;
            c.count.field_mut().set_text("6");
        }
        e.close_cust(true);
        let f = e.form();
        assert_eq!(f.repeat, 5);
        let rule = f.custom.clone().unwrap();
        assert_eq!(rule.summary(), "Every 2 weeks on Mon, Fri \u{b7} 6 occurrences");
        let (d, _) = ce::build_data(&f, None, None);
        assert_eq!(d["recurrenceRules"][0]["interval"], 2);
        assert_eq!(d["recurrenceRules"][0]["count"], 6);
        // reopened, the dialog shows what was set
        e.choose(DropKind::Repeat, 5);
        let c = e.cust.as_ref().unwrap();
        assert_eq!((c.unit, c.ends, c.days), (1, 2, [true, false, false, false, true, false, false]));
        e.close_cust(false);
        assert_eq!(e.repeat, 5, "cancel keeps the rule");
        // monthly on the nth weekday, until a date
        e.choose(DropKind::Repeat, 5);
        {
            let c = e.cust.as_mut().unwrap();
            c.unit = 2;
            c.nth = true;
            c.ends = 1;
            c.until.set_date(Some(date_of(NaiveDate::from_ymd_opt(2027, 6, 30).unwrap())));
        }
        let r = e.custom_rule().unwrap();
        assert_eq!(r.by_day, vec![(chrono::Weekday::Fri, Some(-1))]);
        assert_eq!(r.until, Some(dt("2027-06-30T14:00:00")));
        assert!(r.summary().contains("last Friday"), "{}", r.summary());
        // a plain preset takes the custom rule away
        e.close_cust(false);
        e.choose(DropKind::Repeat, 2);
        assert_eq!((e.repeat, e.custom.is_none()), (2, true));
    }

    #[test]
    fn a_bad_address_stays_in_the_field() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec!["me@example.com".into()], "UTC".into(), None);
        e.guest_tf.field_mut().set_text("not an address");
        assert!(e.save_out().is_none());
        assert!(e.error.is_some());
        e.guest_tf.field_mut().set_text("a@example.org, b@example.org");
        assert!(e.save_out().is_some());
        assert_eq!(e.guests.len(), 2);
    }

    #[test]
    fn stepping_the_start_time_keeps_the_length() {
        let mut e = Editor::new_event(dt("2026-11-27T09:00:00"), dt("2026-11-27T10:00:00"), false, &cals(), vec![], "UTC".into(), None);
        let today = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        e.focus = Foc::StartTime;
        for _ in 0..2 {
            e.key(&KeyName::Up, Mods::default(), None, today);
            assert_eq!(e.end_dt() - e.start_dt(), chrono::Duration::hours(1));
        }
        assert!(e.start_dt() > dt("2026-11-27T09:00:00"));
    }
}
