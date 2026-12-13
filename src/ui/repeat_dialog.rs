//! The "Custom repeat" dialog (Bulwark components/calendar/recurrence-editor.tsx), shared by the
//! event editor and the task panel: every N days, weeks, months or years; the weekdays of a
//! weekly rule; the day of the month or its nth weekday; how it ends (never, on a date, after N
//! times). It holds its own hit targets, dropdowns, number fields and until-date picker; its
//! owner hands it the pointer, the keys and the dropdown events while it is open, and reads
//! [`RepeatOut`] to learn when it was answered.

use crate::recurrence::Rule;
use crate::ui::tokens as tk;
use crate::ui::textin::{self, Field, Slot, UndoPass};
use super::calendar_dropdown::{self, Drop, Route, Stop};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::datepicker::{self, CalendarHit, Date, DatePicker, Labels, Outcome};
use mdshared_ui::dropdown::InputOutcome;
use mdshared_ui::gfx::{mix, Face, Painter, Rect};
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::theme::Palette;

const ROW: f32 = 32.0;
const GAP: f32 = 16.0;
const CUST_W: f32 = 440.0;
const UNITS: [&str; 4] = ["days", "weeks", "months", "years"];
const ENDS: [&str; 3] = ["Never", "On a date", "After"];
const DAY_LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

/// "Custom repeat" over the editor: an ordinary question, Cancel then Done in the accent, under
/// the lighter scrim of a dialog over a dialog.
pub(super) fn custom_repeat_dialog(rows: usize) -> super::dialog::Dialog {
    super::dialog::Dialog::new("Custom repeat", "").width(CUST_W).nested().content(rows as f32 * (ROW + GAP) + 4.0)
        .button(super::dialog::Role::Cancel, "Cancel").button(super::dialog::Role::Primary, "Done")
}

/// What an input did to the dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum RepeatOut {
    /// Still open.
    Open,
    /// Cancel or Escape: nothing changes.
    Cancel,
    /// Done or Enter: the rule its fields give.
    Done(Rule),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum RHit { Backdrop, Card, N, Unit, Day(usize), Month, Ends, Until, Count, Cancel, Done }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RKind { Unit, Month, Ends }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CFoc { None, N, Count, Until }

/// Its two number fields, for the pointer's editing (`ui::textin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RText { N, Count }

// ime: its two number fields are `textin` slots of the owner's `Fields` impl (calendar_editor, task_panel).
pub struct RepeatDialog {
    pub(super) n: FramedField,
    pub(super) unit: usize,
    /// Monday first.
    pub(super) days: [bool; 7],
    /// Monthly: on the nth weekday of the month instead of the day number.
    pub(super) nth: bool,
    pub(super) ends: usize,
    pub(super) until: DatePicker,
    pub(super) count: FramedField,
    /// The pointer's editing of `n` and `count` (`ui::textin`).
    n_in: FieldInput,
    count_in: FieldInput,
    pub(super) focus: CFoc,
    pub(super) start: NaiveDateTime,
    original: Option<Rule>,
    pub(super) drop: Option<Drop<RKind>>,
    dismissed_drop: Option<Drop<RKind>>,
    hits: Vec<(RHit, Rect)>,
    hover: Option<RHit>,
    pressed: Option<RHit>,
    until_r: Rect,
    area: Rect,
    ptr: (f32, f32),
    first_weekday: u8,
    today: NaiveDate,
}

fn plain(label: &str, text: &str) -> FramedField {
    let mut f = FramedField::new().with_undo().with_placeholder(label);
    f.field_mut().set_text(text);
    f
}
fn date_of(d: NaiveDate) -> Date { Date::new(d.year(), d.month() as u8, d.day() as u8).unwrap_or_else(|| Date::from_days(0)) }
fn naive_date(d: Date) -> NaiveDate { NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day() as u32).unwrap_or_default() }
fn weekday_at(i: usize) -> chrono::Weekday { [chrono::Weekday::Mon, chrono::Weekday::Tue, chrono::Weekday::Wed, chrono::Weekday::Thu, chrono::Weekday::Fri, chrono::Weekday::Sat, chrono::Weekday::Sun][i.min(6)] }
fn day_full_name(day: chrono::Weekday) -> &'static str {
    ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"][day.num_days_from_monday() as usize]
}

/// Which of its weekday in the month a date is: 1 to 4, or -1 for the last (the fifth).
fn nth_of(d: NaiveDate) -> i64 { let n = (d.day() as i64 - 1) / 7 + 1; if n >= 5 || d.day() + 7 > days_in_month(d) { -1 } else { n } }
fn days_in_month(d: NaiveDate) -> u32 {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).map(|n| (n - Duration::days(1)).day()).unwrap_or(28)
}
fn nth_name(n: i64) -> String {
    match n { -1 => "last".into(), 1 => "first".into(), 2 => "second".into(), 3 => "third".into(), 4 => "fourth".into(), 5 => "fifth".into(), n => n.to_string() }
}

fn unit_of(rule: &Rule) -> usize {
    match rule.freq.as_str() { "daily" => 0, "monthly" => 2, "yearly" => 3, _ => 1 }
}

fn weekdays_of(rule: &Rule) -> [bool; 7] {
    let mut days = [false; 7];
    for (day, _) in &rule.by_day { days[day.num_days_from_monday() as usize] = true; }
    days
}

impl RepeatDialog {
    /// The dialog over `rule` (None: a new weekly one) of a series starting at `start`.
    /// `first_weekday`: the date picker's (0 Monday, 6 Sunday).
    pub fn new(rule: Option<&Rule>, start: NaiveDateTime, first_weekday: u8) -> RepeatDialog {
        let wd = start.weekday().num_days_from_monday() as usize;
        let mut c = RepeatDialog {
            n: plain("1", "1"), unit: 1, days: [false; 7], nth: false, ends: 0, until: DatePicker::new(Some(date_of(start.date() + Duration::days(30)))),
            count: plain("1", "10"), n_in: textin::input("mdmail.field.cal-repeat-n"), count_in: textin::input("mdmail.field.cal-repeat-count"), focus: CFoc::N, start,
            original: rule.cloned(),
            drop: None, dismissed_drop: None, hits: vec![], hover: None, pressed: None, until_r: Rect::default(), area: Rect::default(), ptr: (0.0, 0.0),
            first_weekday, today: start.date(),
        };
        if let Some(r) = rule {
            c.n.field_mut().set_text(&r.interval.to_string());
            c.unit = unit_of(r);
            c.days = weekdays_of(r);
            c.nth = r.nth_day().is_some();
            if let Some(n) = r.count { c.ends = 2; c.count.field_mut().set_text(&n.to_string()); }
            else if let Some(u) = r.until { c.ends = 1; c.until = DatePicker::new(Some(date_of(u.date()))); }
        } else { c.days[wd] = true; }
        c
    }

    fn number(f: &FramedField, max: i64) -> i64 { f.text().trim().parse::<i64>().unwrap_or(1).clamp(1, max) }

    fn month_day(&self) -> i64 {
        self.original.as_ref().filter(|r| unit_of(r) == 2).and_then(|r| r.by_month_day.first().copied())
            .unwrap_or(self.start.day() as i64)
    }

    fn month_weekday(&self) -> (chrono::Weekday, i64) {
        self.original.as_ref().filter(|r| unit_of(r) == 2).and_then(Rule::nth_day)
            .unwrap_or_else(|| (self.start.weekday(), nth_of(self.start.date())))
    }

    fn month_options(&self) -> [String; 2] {
        let (day, nth) = self.month_weekday();
        [format!("Day {}", self.month_day()), format!("The {} {}", nth_name(nth), day_full_name(day))]
    }

    /// The rule the fields give (Bulwark's custom recurrence editor).
    pub fn rule(&self) -> Rule {
        let unit = ["daily", "weekly", "monthly", "yearly"][self.unit.min(3)];
        let original = self.original.as_ref();
        let same_unit = original.is_some_and(|r| unit_of(r) == self.unit);
        let mut r = if same_unit { original.unwrap().clone() } else { Rule::simple(unit) };
        if let Some(old) = original { r.first_dow = old.first_dow; }
        r.interval = original.filter(|old| self.n.text().trim().parse().ok() == Some(old.interval))
            .map_or_else(|| Self::number(&self.n, 999), |old| old.interval);
        let wd = self.start.weekday();
        match self.unit {
            1 if !same_unit || self.days != weekdays_of(original.unwrap()) => {
                r.by_day.retain(|(day, _)| self.days[day.num_days_from_monday() as usize]);
                for (i, selected) in self.days.iter().copied().enumerate() {
                    let day = weekday_at(i);
                    if selected && !r.by_day.iter().any(|(kept, _)| *kept == day) { r.by_day.push((day, None)); }
                }
                if r.by_day.is_empty() { r.by_day.push((wd, None)); }
            }
            2 if !same_unit || self.nth != original.unwrap().nth_day().is_some() => {
                r.by_day.clear();
                r.by_month_day.clear();
                r.by_set_pos.clear();
                if self.nth {
                    let (day, nth) = self.month_weekday();
                    r.by_day.push((day, Some(nth)));
                } else { r.by_month_day.push(self.month_day()); }
            }
            _ => {}
        }
        let old_end = original.map_or(0, |old| if old.count.is_some() { 2 } else { usize::from(old.until.is_some()) });
        let old_until = original.and_then(|old| old.until);
        let old_count = original.and_then(|old| old.count);
        let until = self.until.date().map(naive_date);
        let unchanged = old_end == self.ends && match self.ends {
            1 => until == old_until.map(|t| t.date()),
            2 => self.count.text().trim().parse().ok() == old_count,
            _ => true,
        };
        if unchanged {
            r.until = old_until;
            r.count = old_count;
        } else {
            r.until = until.filter(|_| self.ends == 1).map(|d| d.and_time(old_until.map_or(self.start.time(), |t| t.time())));
            r.count = (self.ends == 2).then(|| Self::number(&self.count, 9999));
        }
        r
    }

    /// The until date's calendar is open (it takes the pointer and the keys).
    pub fn until_open(&self) -> bool { self.until.is_open() }

    fn labels(&self) -> Labels {
        let mut l = Labels::english();
        l.first_weekday = self.first_weekday;
        for m in l.months.iter_mut() { *m = m.chars().take(3).collect(); }
        l
    }

    fn hit(&self, x: f32, y: f32) -> Option<RHit> { self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h) }

    /// Where `h` was last drawn (nothing when it was not).
    pub(super) fn hit_rect(&self, h: RHit) -> Rect { self.hits.iter().rev().find(|(k, _)| *k == h).map(|(_, r)| *r).unwrap_or_default() }

    // ---------------- input ----------------

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        self.ptr = (x, y);
        let h = self.hit(x, y);
        let changed = h != self.hover || self.until.is_open();
        self.hover = h;
        changed
    }

    pub fn press(&mut self, x: f32, y: f32) {
        self.ptr = (x, y);
        let h = self.hit(x, y);
        let today = date_of(self.today);
        let labels = self.labels();
        let (ur, area) = (self.until_r, self.area);
        if self.until.is_open() {
            let o = self.until.press(ur, area, x, y, today, &labels);
            if o != Outcome::ClosedOutside { return; }
        }
        self.pressed = h;
        match h {
            Some(RHit::N) => self.focus = CFoc::N,
            Some(RHit::Count) => self.focus = CFoc::Count,
            Some(RHit::Until) => { self.focus = CFoc::Until; self.until.press(ur, area, x, y, today, &labels); }
            Some(RHit::Day(i)) => { self.days[i] = !self.days[i]; }
            _ => {}
        }
    }

    pub fn release(&mut self, x: f32, y: f32) -> RepeatOut {
        self.ptr = (x, y);
        self.until.release(self.until_r, x, y);
        let Some(p) = self.pressed.take() else { return RepeatOut::Open };
        if self.hit(x, y) != Some(p) { return RepeatOut::Open; }
        match p {
            RHit::Cancel => RepeatOut::Cancel,
            RHit::Done => RepeatOut::Done(self.rule()),
            _ => RepeatOut::Open,
        }
    }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>, today: NaiveDate) -> RepeatOut {
        self.today = today;
        let labels = self.labels();
        let (ur, area) = (self.until_r, self.area);
        if self.until.is_open() { self.until.key(name, mods, ur, area, date_of(today), &labels); return RepeatOut::Open; }
        match name {
            KeyName::Escape => return RepeatOut::Cancel,
            KeyName::Enter => {
                if self.focus == CFoc::Until { self.until.key(name, mods, ur, area, date_of(today), &labels); return RepeatOut::Open; }
                return RepeatOut::Done(self.rule());
            }
            KeyName::Tab if calendar_dropdown::tab_key(name, mods) => {
                self.tab(self.drop.as_ref().map(|d| d.kind), mods.shift);
                return RepeatOut::Open;
            }
            _ => {}
        }
        let digits = typed.is_none_or(|t| t.chars().all(|ch| ch.is_ascii_digit()));
        match self.focus {
            CFoc::N => { if digits { let _ = self.n.key_pass(name, mods, typed); } }
            CFoc::Count => { if digits { let _ = self.count.key_pass(name, mods, typed); } }
            CFoc::Until => { self.until.key(name, mods, ur, area, date_of(today), &labels); }
            CFoc::None => {}
        }
        RepeatOut::Open
    }

    fn tab(&mut self, from: Option<RKind>, back: bool) {
        let mut order = vec![Stop::Field(CFoc::N), Stop::Dropdown(RKind::Unit)];
        if self.unit == 2 { order.push(Stop::Dropdown(RKind::Month)); }
        order.push(Stop::Dropdown(RKind::Ends));
        match self.ends {
            1 => order.push(Stop::Field(CFoc::Until)),
            2 => order.push(Stop::Field(CFoc::Count)),
            _ => {}
        }
        let current = from.map_or(Stop::Field(self.focus), Stop::Dropdown);
        let kind = match calendar_dropdown::next_stop(&order, current, back) {
            Stop::Field(focus) => { self.focus = focus; None }
            Stop::Dropdown(kind) => { self.focus = CFoc::None; Some(kind) }
        };
        self.drop = kind.and_then(|kind| self.dropdown_stop(kind));
    }

    fn drop_kind(hit: RHit) -> Option<RKind> {
        match hit { RHit::Unit => Some(RKind::Unit), RHit::Month => Some(RKind::Month), RHit::Ends => Some(RKind::Ends), _ => None }
    }

    pub(super) fn dropdown_for(&self, kind: RKind, anchor: Rect) -> Drop<RKind> {
        let (items, sel): (Vec<String>, usize) = match kind {
            RKind::Unit => (UNITS.iter().map(|s| s.to_string()).collect(), self.unit),
            RKind::Ends => (ENDS.iter().map(|s| s.to_string()).collect(), self.ends),
            RKind::Month => (self.month_options().into(), usize::from(self.nth)),
        };
        let drop = Drop::new(kind, anchor, items.into_iter().map(|n| (n, None)).collect(), sel);
        if kind == RKind::Ends { drop.reselect() } else { drop }
    }

    fn dropdown_stop(&self, kind: RKind) -> Option<Drop<RKind>> {
        let (_, anchor) = self.hits.iter().find(|(hit, _)| Self::drop_kind(*hit) == Some(kind))?;
        Some(self.dropdown_for(kind, *anchor))
    }

    /// The dropdown under `x, y`, with where it is drawn.
    pub(super) fn dropdown_at(&self, x: f32, y: f32) -> Option<(RKind, Rect)> {
        let (hit, anchor) = self.hits.iter().rev().find(|(_, r)| r.contains(x, y))?;
        Some((Self::drop_kind(*hit)?, *anchor))
    }

    pub fn observe_dropdown(&mut self, event: &Event) {
        Drop::observe(&mut self.drop, &mut self.dismissed_drop, event);
    }

    /// The dropdowns' share of an event: true when one took it.
    pub fn dropdown_event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, keyed: bool, event: &Event) -> bool {
        if self.until.is_open() { return false; }
        if self.drop.as_ref().is_some_and(|d| calendar_dropdown::leaves(d, event)) {
            self.drop = None;
            cx.request_redraw_all();
        }
        if self.drop.is_none() {
            if let Some((kind, anchor)) = calendar_dropdown::press_point(event).and_then(|(x, y)| self.dropdown_at(x, y)) {
                self.drop = Some(self.dropdown_for(kind, anchor));
            }
        }
        let (kind, out) = match Drop::route(&mut self.drop, &mut self.dismissed_drop, cx, keyed, event) {
            Some(Route::Input(kind, out)) => (kind, out),
            Some(Route::Traverse(kind, back)) => { self.tab(Some(kind), back); return true; }
            None => return false,
        };
        if out == InputOutcome::Focus {
            self.pressed = None;
            self.focus = CFoc::None;
        }
        if let InputOutcome::Chosen(i) = out {
            self.choose(kind, i);
            if let Some(active) = &self.drop { self.drop = Some(self.dropdown_for(kind, active.anchor())); }
        }
        out.taken()
    }

    pub(super) fn choose(&mut self, kind: RKind, i: usize) {
        match kind {
            RKind::Unit => self.unit = i.min(3),
            RKind::Ends => {
                self.ends = i.min(2);
                self.focus = match self.ends { 1 => CFoc::Until, 2 => CFoc::Count, _ => CFoc::N };
                self.drop = None;
            }
            RKind::Month => self.nth = i == 1,
        }
    }

    // ---------------- drawing ----------------

    fn dropdown(&mut self, p: &mut Painter, pal: &Palette, r: Rect, label: &str, hit: RHit) {
        let active = self.drop.as_mut().filter(|d| Some(d.kind) == Self::drop_kind(hit));
        let focused = active.is_some();
        let mut hot = self.hover == Some(hit);
        if let Some(active) = active {
            active.set_anchor(r);
            hot |= active.is_open();
        }
        calendar_dropdown::draw_field(p, pal, r, label, None, hot, focused);
        self.hits.push((hit, r));
    }

    /// The dialog over `win`; `focused`: the window has the keyboard.
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, win: Rect, focused: bool, today: NaiveDate) {
        self.today = today;
        self.area = win;
        self.hits.clear();
        let labels = self.labels();
        let rows = 2 + usize::from(self.unit == 1 || self.unit == 2);
        let dlg = custom_repeat_dialog(rows);
        let at = |a: RHit, b: RHit| if self.hover == Some(a) { Some(0) } else if self.hover == Some(b) { Some(1) } else { None };
        let look = super::dialog::Look { disabled: 0, hover: at(RHit::Cancel, RHit::Done), pressed: if self.pressed == Some(RHit::Cancel) { Some(0) } else if self.pressed == Some(RHit::Done) { Some(1) } else { None }, focus: None };
        let (fr, _) = dlg.frame(p, pal, win, super::metrics::Metrics::DEFAULT.text, look, 1.0, super::kit::key("cal-custom-repeat"));
        self.hits.push((RHit::Backdrop, win));
        self.hits.push((RHit::Card, fr.card));
        let x0 = fr.content.x;
        let mut y = fr.content.y + 4.0;
        // every N unit
        p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "Repeat every", pal.text, 100.0);
        let nr = Rect::new(x0 + 96.0, y, 64.0, ROW);
        crate::ui::fieldstyle::draw_framed(p, pal, nr, &mut self.n, field::Look { focused: self.focus == CFoc::N, ..Default::default() }, crate::ui::caret::on(self.focus == CFoc::N && focused, nr));
        self.hits.push((RHit::N, nr));
        let n = Self::number(&self.n, 999);
        let unit_label = if n == 1 { UNITS[self.unit.min(3)].trim_end_matches('s').to_string() } else { UNITS[self.unit.min(3)].to_string() };
        self.dropdown(p, pal, Rect::new(nr.right() + 8.0, y, 130.0, ROW), &unit_label, RHit::Unit);
        y += ROW + GAP;
        if self.unit == 1 {
            p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "On", pal.text, 90.0);
            for i in 0..7 {
                let r = Rect::new(x0 + 96.0 + i as f32 * 36.0, y, 32.0, ROW);
                let on = self.days[i];
                let hit = RHit::Day(i);
                let ix = super::kit::Ix::of(self.hover == Some(hit), self.pressed == Some(hit));
                if on {
                    p.rbox(r, r.h / 2.0, pal.accent);
                } else {
                    let fill = super::kit::tint(super::kit::key(("custom-repeat", hit)), r, pal.field, pal.hover, pal.press, ix);
                    p.frame(r, r.h / 2.0, fill, mix(pal.line, pal.text, 0.3));
                }
                p.text_center(Face::Semibold, tk::TEXT_SMALL, r, DAY_LETTERS[i], if on { pal.on_accent } else { pal.text });
                self.hits.push((hit, r));
            }
            y += ROW + GAP;
        } else if self.unit == 2 {
            p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "On", pal.text, 90.0);
            let label = self.month_options()[usize::from(self.nth)].clone();
            self.dropdown(p, pal, Rect::new(x0 + 96.0, y, 220.0, ROW), &label, RHit::Month);
            y += ROW + GAP;
        }
        // ends
        p.text(Face::Ui, tk::TEXT, x0, y + ROW / 2.0, "Ends", pal.text, 90.0);
        self.dropdown(p, pal, Rect::new(x0 + 96.0, y, 130.0, ROW), ENDS[self.ends.min(2)], RHit::Ends);
        let ex = x0 + 96.0 + 130.0 + 8.0;
        if self.ends == 1 {
            self.until_r = Rect::new(ex, y, 150.0, ROW);
            datepicker::draw(p, pal, self.until_r, &mut self.until, &labels, datepicker::Look { date_focused: self.focus == CFoc::Until && focused, ring: true, ..Default::default() });
            self.hits.push((RHit::Until, self.until_r));
        } else if self.ends == 2 {
            let count_r = Rect::new(ex, y, 64.0, ROW);
            crate::ui::fieldstyle::draw_framed(p, pal, count_r, &mut self.count, field::Look { focused: self.focus == CFoc::Count, ..Default::default() }, crate::ui::caret::on(self.focus == CFoc::Count && focused, count_r));
            self.hits.push((RHit::Count, count_r));
            let k = Self::number(&self.count, 9999);
            p.text(Face::Ui, tk::TEXT, count_r.right() + 8.0, y + ROW / 2.0, if k == 1 { "time" } else { "times" }, pal.text, 60.0);
        }
        dlg.finish(p, pal, &fr);
        self.hits.push((RHit::Cancel, fr.buttons[0]));
        self.hits.push((RHit::Done, fr.buttons[1]));
        if self.until.is_open() && self.ends == 1 {
            let td = date_of(today);
            let hov = self.until.calendar_layout().zip(self.until.calendar()).and_then(|(l, cc)| l.hit(cc, if labels.first_weekday < 7 { labels.first_weekday } else { 0 }, self.ptr.0, self.ptr.1));
            datepicker::draw_popup(p, pal, &self.until, &labels, td, hov.filter(|h| matches!(h, CalendarHit::Day(_) | CalendarHit::Previous | CalendarHit::Next)), false);
        }
        if let Some(d) = self.drop.as_mut() { d.draw_menu(p, pal, win); }
    }

    // ---------------- the number fields (`ui::textin`) ----------------

    pub fn focus_text(&mut self, k: RText) {
        self.drop = None;
        self.focus = if k == RText::N { CFoc::N } else { CFoc::Count };
    }

    pub fn text_at(&self, x: f32, y: f32) -> Option<RText> {
        if self.until.is_open() || self.drop.as_ref().is_some_and(Drop::is_open) { return None; }
        match self.hit(x, y) { Some(RHit::N) => Some(RText::N), Some(RHit::Count) => Some(RText::Count), _ => None }
    }

    pub fn text_focus(&self) -> Option<RText> {
        match self.focus { CFoc::N => Some(RText::N), CFoc::Count => Some(RText::Count), CFoc::None | CFoc::Until => None }
    }

    /// Its fields as slots of the owner's keys (`key` names each).
    pub fn text_slots<K>(&mut self, key: impl Fn(RText) -> K) -> Vec<Slot<'_, K>> {
        let (nr, cr) = (self.hit_rect(RHit::N), self.hit_rect(RHit::Count));
        let mut v = vec![Slot { key: key(RText::N), field: Field::Framed(&mut self.n), input: &mut self.n_in, r: nr }];
        if self.ends == 2 { v.push(Slot { key: key(RText::Count), field: Field::Framed(&mut self.count), input: &mut self.count_in, r: cr }); }
        v
    }

    /// The numbers take digits only, pasted or typed.
    pub fn text_edited(&mut self, k: RText) {
        let f = if k == RText::N { &mut self.n } else { &mut self.count };
        let digits: String = f.text().chars().filter(|ch| ch.is_ascii_digit()).collect();
        if digits != f.text() { f.field_mut().set_text(&digits); }
    }

    pub fn text_menu_open(&self) -> bool { self.n_in.menu_open() || self.count_in.menu_open() }
}

#[cfg(test)]
#[test]
fn fixloop_custom_repeat_keeps_stored_selectors() {
    let start = "2026-12-10T09:30:00".parse().unwrap();
    let mut rule = Rule::simple("monthly");
    rule.interval = 3;
    rule.by_day = vec![(chrono::Weekday::Thu, Some(-1))];
    rule.by_month = vec![3, 6, 9, 12];
    rule.until = Some("2027-12-31T23:59:59".parse().unwrap());
    let mut dialog = RepeatDialog::new(Some(&rule), start, 0);
    assert_eq!(dialog.rule(), rule);
    dialog.n.field_mut().set_text("4");
    rule.interval = 4;
    assert_eq!(dialog.rule(), rule);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime { crate::recurrence::parse_local(s).unwrap() }

    #[test]
    fn a_rule_round_trips_through_the_dialog() {
        let mut r = Rule::simple("weekly");
        r.interval = 2;
        r.by_day = vec![(chrono::Weekday::Mon, None), (chrono::Weekday::Fri, None)];
        r.count = Some(6);
        let d = RepeatDialog::new(Some(&r), dt("2026-11-27T14:00:00"), 0);
        assert_eq!(d.rule(), r);
        let mut m = Rule::simple("monthly");
        m.by_day = vec![(chrono::Weekday::Fri, Some(-1))];
        m.until = Some(dt("2027-06-30T14:00:00"));
        let d = RepeatDialog::new(Some(&m), dt("2026-11-27T14:00:00"), 0);
        assert_eq!(d.rule(), m);
    }

    #[test]
    fn enter_is_done_and_escape_cancels() {
        let mut d = RepeatDialog::new(None, dt("2026-11-27T14:00:00"), 0);
        let today = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        for ch in ["3"] { d.key(&KeyName::Backspace, Mods::default(), None, today); d.key(&KeyName::Char('3'), Mods::default(), Some(ch), today); }
        d.key(&KeyName::Char('x'), Mods::default(), Some("x"), today);
        let RepeatOut::Done(r) = d.key(&KeyName::Enter, Mods::default(), None, today) else { panic!("done") };
        assert_eq!((r.freq.as_str(), r.interval, r.by_day.clone()), ("weekly", 3, vec![(chrono::Weekday::Fri, None)]));
        assert_eq!(d.key(&KeyName::Escape, Mods::default(), None, today), RepeatOut::Cancel);
    }
}
