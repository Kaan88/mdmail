//! Modal forms owned by the open composer.
use crate::ui::tokens as tk;
use chrono::{DateTime, Datelike, Local, NaiveDate, Timelike};
use mdshared_ui::{
    controls::field::{self, FramedField},
    datepicker::{self, Calendar, CalendarHit, CalendarOutcome, Date, DatePicker, Labels, Outcome, Time, TimeList},
    gfx::{mix, Face, Painter, Rect},
    host::{Button, Cx, Event},
    keys::KeyName,
    overlay,
    textfield::{FieldInput, FieldOutcome},
    theme::Palette,
};
use serde_json::Value;
use std::collections::HashMap;

use super::{caret, fieldstyle, icons, textin};

const FILL_PAGE: usize = 4;
const PICK_PAGE: usize = 6;
const MONDAY: u8 = 0;
const SCHEDULE_W: f32 = 560.0;

/// What the dialog asks. Only `Schedule` uses the picker; the others carry a stand-in one.
enum Kind {
    Schedule,
    Templates(Option<Result<Vec<Value>, String>>),
    Fill(Value),
    Save,
}

struct Schedule {
    calendar: Calendar,
    today: Date,
    presets: Vec<(&'static str, String, DateTime<Local>)>,
    selected: Option<usize>,
    max: u64,
    clock: Box<DatePicker>,
    zone: String,
    scroll: f32,
    scroll_max: f32,
    viewport: Rect,
}

struct Input {
    label: String,
    field: FramedField,
    input: FieldInput,
    rect: Rect,
}

impl Input {
    fn new(label: &str, text: &str, timer: &'static str) -> Self {
        let mut field = FramedField::new().with_undo();
        field.field_mut().set_text(text);
        Self { label: label.into(), field, input: textin::input(timer), rect: Rect::default() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Cancel,
    Confirm,
    AsWritten,
    Save,
    Field(usize),
    Template(usize),
    Page(bool),
    Preset(usize),
    Custom,
    Calendar,
    Time,
    CalendarHit(CalendarHit),
}

pub enum Action {
    Stay,
    Cancel,
    SendAt(i64),
    PickTemplate(Value),
    Insert(Value, HashMap<String, String>),
    /// Save the draft as a template with this name (an empty name asks for one first).
    Save(String),
}

pub struct Dialog {
    kind: Kind,
    schedule: Schedule,
    fields: Vec<Input>,
    error: String,
    page: usize,
    focus: Control,
    keyboard: bool,
    pressed: Option<Control>,
    hover: Option<Control>,
    parts: Vec<(Control, Rect)>,
    stops: Vec<Control>,
    picker_rect: Rect,
    window: Rect,
    pointer: (f32, f32),
    title: &'static str,
    /// When it came up (an ordinary question takes no Enter for a moment).
    opened: std::time::Instant,
}

/// The scheduling question as a dialog of the builder: an ordinary one, Cancel then the action in
/// the accent (the keyboard starts on Cancel until a time is picked).
pub(super) fn schedule_dialog(title: &str, window_w: f32) -> super::dialog::Dialog {
    super::dialog::Dialog::new(title, "").width(SCHEDULE_W.min(window_w - 20.0))
        .content(482.0 - 56.0 - 20.0 - overlay::DIALOG_FOOTER)
        .button(super::dialog::Role::Cancel, "Cancel").button(super::dialog::Role::Primary, title)
}

fn toolkit_date(date: NaiveDate) -> Date { Date::new(date.year(), date.month() as u8, date.day() as u8).unwrap() }

impl Dialog {
    /// The input method's rectangle: the box with the dialog's keyboard (`textin::framed_ime`).
    pub fn ime_rect(&self) -> Option<Rect> {
        let Control::Field(i) = self.focus else { return None };
        let f = self.fields.get(i)?;
        textin::framed_ime(&f.field, f.rect)
    }

    fn new(schedule: Schedule, fields: Vec<Input>, focus: Control) -> Self {
        Self {
            kind: Kind::Schedule, schedule, fields, error: String::new(), page: 0, focus, keyboard: false,
            pressed: None, hover: None, parts: Vec::new(), stops: Vec::new(),
            picker_rect: Rect::default(), window: Rect::default(), pointer: (0.0, 0.0),
            title: "Schedule send",
            opened: std::time::Instant::now(),
        }
    }

    pub fn schedule(now: DateTime<Local>, max: u64) -> Self { Self::schedule_from(None, now, max) }

    fn schedule_from(initial: Option<DateTime<Local>>, now: DateTime<Local>, max: u64) -> Self {
        let initial = crate::schedule::dialog_start(initial, now);
        let today = toolkit_date(now.date_naive());
        let calendar = Calendar::new(Some(toolkit_date(initial.date_naive())), today);
        let h12 = crate::settings::h12();
        let clock = DatePicker::new(None)
            .with_time(Time::new(initial.hour() as u8, initial.minute() as u8).unwrap())
            .with_time_list(TimeList::new().with_twelve_hour(h12));
        Self::new(Schedule {
            calendar, today, presets: crate::schedule::preset_rows(now, h12), selected: None, max,
            clock: Box::new(clock),
            zone: iana_time_zone::get_timezone().unwrap_or_else(|_| format!("UTC{}", now.offset())),
            scroll: 0.0, scroll_max: 0.0, viewport: Rect::default(),
        }, vec![Input::new("Date", &initial.format("%Y-%m-%d").to_string(), "mdmail.field.schedule-date")], Control::Cancel)
    }

    /// The same picker for a message already scheduled: it moves the release.
    pub fn reschedule(current: Option<DateTime<Local>>, now: DateTime<Local>, max: u64) -> Self {
        let mut d = Self::schedule_from(current, now, max);
        d.title = "Reschedule send";
        d
    }

    fn other(kind: Kind, title: &'static str, fields: Vec<Input>, focus: Control) -> Self {
        let mut d = Self::schedule_from(None, Local::now(), 0);
        d.kind = kind;
        d.title = title;
        d.fields = fields;
        d.focus = focus;
        d
    }

    pub fn templates() -> Self { Self::other(Kind::Templates(None), "Templates", Vec::new(), Control::Cancel) }

    pub fn templates_loaded(&mut self, result: Result<Vec<Value>, String>) {
        if let Kind::Templates(list) = &mut self.kind { *list = Some(result); }
    }

    pub fn fill(template: Value, names: Vec<String>, values: HashMap<String, String>) -> Self {
        let fields = names.into_iter().enumerate().map(|(i, name)| {
            let timer = ["mdmail.field.template-value-1", "mdmail.field.template-value-2",
                "mdmail.field.template-value-3", "mdmail.field.template-value-4"][i % FILL_PAGE];
            Input::new(&name, values.get(&name).map_or("", String::as_str), timer)
        }).collect();
        Self::other(Kind::Fill(template), "Fill in template", fields, Control::Field(0))
    }

    pub fn save(subject: &str) -> Self {
        let name: String = subject.trim().chars().take(60).collect();
        Self::other(Kind::Save, "Save as template",
            vec![Input::new("Template name", &name, "mdmail.field.template-name")], Control::Field(0))
    }

    pub fn failed(&mut self, error: String) { self.error = error; }

    pub fn title(&self) -> &'static str { self.title }

    fn is_schedule(&self) -> bool { matches!(self.kind, Kind::Schedule) }

    fn values(&self) -> HashMap<String, String> {
        self.fields.iter().map(|f| (f.label.clone(), f.field.text().to_string())).collect()
    }

    pub fn time_list_open(&self) -> bool {
        self.is_schedule() && self.schedule.clock.time_list_open()
    }

    pub fn custom_time(&self) -> Option<String> {
        let time = self.schedule.clock.time()?;
        Some(format!("{:02}:{:02}", time.hour(), time.minute()))
    }

    pub fn close_time_list(&mut self) {
        self.schedule.clock.close();
    }

    fn select_date(&mut self, date: Date) {
        self.schedule.selected = None;
        self.fields[0].field.field_mut().set_text(&format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day()));
        self.error.clear();
    }

    fn confirm_schedule(&mut self, now: DateTime<Local>) -> Action {
        let time = self.custom_time().unwrap_or_default();
        match crate::schedule::chosen(None, self.fields[0].field.text(), &time, self.schedule.max, now) {
            Ok(when) => Action::SendAt(when.timestamp_millis()),
            Err(error) => { self.error = error.into(); Action::Stay }
        }
    }

    fn act(&mut self, control: Control) -> Action {
        match control {
            Control::Cancel => Action::Cancel,
            Control::Save => Action::Save(String::new()),
            Control::Template(i) => match &self.kind {
                Kind::Templates(Some(Ok(rows))) if i < rows.len() => Action::PickTemplate(rows[i].clone()),
                _ => Action::Stay,
            },
            Control::Page(forward) => {
                self.page = if forward { self.page + 1 } else { self.page.saturating_sub(1) };
                self.focus = match &self.kind {
                    Kind::Fill(_) => Control::Field(self.page * FILL_PAGE),
                    _ => Control::Template(self.page * PICK_PAGE),
                };
                Action::Stay
            }
            Control::AsWritten => match &self.kind {
                Kind::Fill(t) => Action::Insert(t.clone(), HashMap::new()),
                _ => Action::Stay,
            },
            Control::Preset(i) => {
                if let Some(&(_, _, at)) = self.schedule.presets.get(i) {
                    let date = toolkit_date(at.date_naive());
                    self.schedule.calendar = Calendar::new(Some(date), self.schedule.today);
                    self.select_date(date);
                    self.schedule.clock.set_time(Time::new(at.hour() as u8, at.minute() as u8));
                    self.schedule.selected = Some(i);
                }
                Action::Stay
            }
            Control::Custom => {
                self.schedule.selected = None;
                self.focus = if self.window.w < SCHEDULE_W { Control::Field(0) } else { Control::Calendar };
                self.reveal_schedule_focus();
                self.error.clear();
                Action::Stay
            }
            Control::CalendarHit(hit) => {
                if let CalendarOutcome::Picked(date) = self.schedule.calendar.click(hit) { self.select_date(date); }
                self.focus = Control::Calendar;
                Action::Stay
            }
            Control::Confirm if !self.is_schedule() => match &self.kind {
                Kind::Fill(t) => Action::Insert(t.clone(), self.values()),
                Kind::Save => {
                    let name = self.fields[0].field.text().trim();
                    if let Some(error) = crate::templates::validate_name(name) { self.error = error.into(); Action::Stay }
                    else { Action::Save(name.to_string()) }
                }
                _ => Action::Stay,
            },
            Control::Confirm => self.confirm_schedule(Local::now()),
            Control::Field(_) | Control::Calendar | Control::Time => Action::Stay,
        }
    }

    fn time_event(&mut self, event: &Event) -> bool {
        if !self.is_schedule() { return false; }
        let Schedule { clock, today, selected, viewport, .. } = &mut self.schedule;
        let open = clock.time_list_open();
        let time_rect = clock.parts(self.picker_rect).1.unwrap_or_default();
        let out = match event {
            Event::PointerMove { x, y } if open => {
                clock.time_list_pointer(*x, *y);
                return true;
            }
            Event::Wheel { dy, .. } if open => {
                clock.time_list_wheel(self.pointer.0, self.pointer.1, -*dy);
                return true;
            }
            Event::Press { x, y, button: Button::Left, clicks, .. }
                if open || (viewport.contains(*x, *y) && time_rect.contains(*x, *y)) => {
                if *clicks != 1 { return true; }
                self.focus = Control::Time;
                self.keyboard = false;
                clock.press(self.picker_rect, self.window, *x, *y, *today, &Labels::english())
            }
            Event::Key(key) if open || self.focus == Control::Time => {
                let Some(k) = key.name.as_ref() else { return open };
                if key.repeat && matches!(k, KeyName::Enter | KeyName::Space | KeyName::Escape) { return true; }
                self.keyboard = true;
                let out = clock.time_key_in(k, key.mods, self.picker_rect);
                if open && *k != KeyName::Tab && out == Outcome::Unused { return true; }
                out
            }
            _ => return false,
        };
        if out == Outcome::Changed {
            *selected = None;
            self.error.clear();
        }
        out != Outcome::Unused
    }

    fn reveal_schedule_focus(&mut self) {
        if !self.is_schedule() || self.schedule.scroll_max <= 0.0 { return; }
        let focus = if self.focus == Control::Calendar {
            Control::CalendarHit(CalendarHit::Day(self.schedule.calendar.cursor()))
        } else { self.focus };
        if matches!(focus, Control::Cancel | Control::Confirm) { return; }
        if let Some((_, r)) = self.parts.iter().find(|(c, _)| *c == focus) {
            let view = self.schedule.viewport;
            let delta = if r.bottom() > view.bottom() { r.bottom() - view.bottom() + 4.0 }
                else { (r.y - 14.0 - view.y).min(0.0) };
            self.schedule.scroll = (self.schedule.scroll + delta).clamp(0.0, self.schedule.scroll_max);
        }
    }

    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, event: &Event) -> Action {
        if let Event::PointerMove { x, y } = event { self.pointer = (*x, *y); }
        if self.time_event(event) { return Action::Stay; }
        let schedule = self.is_schedule();
        let view = self.schedule.viewport;
        if let Event::Wheel { dy, .. } = *event {
            if schedule && view.contains(self.pointer.0, self.pointer.1) {
                self.schedule.scroll = (self.schedule.scroll - dy).clamp(0.0, self.schedule.scroll_max);
                self.hover = None;
                self.pressed = None;
                return Action::Stay;
            }
        }
        let field_pointer = !schedule || !matches!(event, Event::Press { x, y, .. } if !view.contains(*x, *y));
        for (i, f) in self.fields.iter_mut().enumerate().filter(|(_, f)| f.rect.w > 0.0 && field_pointer) {
            match f.field.on_event(cx, &mut f.input, f.rect, self.focus == Control::Field(i), event) {
                FieldOutcome::Focus => { self.focus = Control::Field(i); self.keyboard = false; return Action::Stay; }
                FieldOutcome::Edited => {
                    self.error.clear();
                    if matches!(self.kind, Kind::Schedule) {
                        self.schedule.selected = None;
                        if let Some(date) = crate::schedule::parse_date(f.field.text()) {
                            if let Some(date) = Date::new(date.year(), date.month() as u8, date.day() as u8) {
                                self.schedule.calendar.click(CalendarHit::Day(date));
                            }
                        }
                    }
                    return Action::Stay;
                }
                out if out.taken() => return Action::Stay,
                _ => {}
            }
        }
        let hit = |x, y| self.parts.iter().rev().find(|(c, r)| r.contains(x, y)
            && (!schedule || matches!(c, Control::Cancel | Control::Confirm) || view.contains(x, y))).map(|(c, _)| *c);
        match event {
            Event::PointerMove { x, y } => self.hover = hit(*x, *y),
            Event::Press { x, y, button: Button::Left, clicks, .. } => {
                self.keyboard = false;
                self.pressed = (*clicks == 1).then(|| hit(*x, *y)).flatten();
                if let Some(c) = self.pressed { self.focus = c; }
            }
            Event::Release { x, y, button: Button::Left } => {
                let at = hit(*x, *y);
                if let Some(c) = self.pressed.take().filter(|c| Some(*c) == at) { return self.act(c); }
            }
            Event::Key(key) => {
                self.keyboard = true;
                let Some(k) = key.name.as_ref() else { return Action::Stay };
                if *k == KeyName::Escape && !key.repeat { return Action::Cancel; }
                if *k == KeyName::Tab && !self.stops.is_empty() {
                    let i = self.stops.iter().position(|c| *c == self.focus).unwrap_or(0);
                    let count = self.stops.len();
                    self.focus = self.stops[(i + if key.mods.shift { count - 1 } else { 1 }) % count];
                    self.reveal_schedule_focus();
                    return Action::Stay;
                }
                if self.focus == Control::Calendar && self.is_schedule() {
                    if key.repeat && matches!(k, KeyName::Enter | KeyName::Space) { return Action::Stay; }
                    if let CalendarOutcome::Picked(date) = self.schedule.calendar.key(k, key.mods, MONDAY) { self.select_date(date); }
                    self.reveal_schedule_focus();
                    return Action::Stay;
                }
                if !key.repeat && matches!(k, KeyName::Enter | KeyName::Space) && !matches!(self.focus, Control::Field(_)) && self.opened.elapsed() >= super::dialog::SETTLE {
                    return self.act(self.focus);
                }
            }
            _ => {}
        }
        Action::Stay
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, window: Rect, hc: bool) {
        self.window = window;
        let (dlg, controls) = self.builder(window.w);
        let at = |c: Option<Control>| c.and_then(|c| controls.iter().position(|k| *k == c));
        let look = super::dialog::Look { disabled: 0, hover: at(self.hover), pressed: at(self.pressed), focus: at(self.keyboard.then_some(self.focus)) };
        let (frame, _) = dlg.frame(p, pal, window, super::metrics::Metrics::DEFAULT.text, look, 1.0, super::kit::key("schedule-dialog"));
        let foot = frame.foot;
        let x = frame.content.x;
        let w = frame.content.w;
        let y = frame.content.y + 4.0;
        self.parts.clear();
        self.stops.clear();
        for f in &mut self.fields { f.rect = Rect::default(); }
        match &self.kind {
            Kind::Schedule => self.draw_schedule(p, pal, frame.content, hc),
            Kind::Templates(list) => {
                match list {
                    None => { p.text(Face::Ui, tk::TEXT, x, y + 16.0, "Loading templates…", pal.muted, w); }
                    Some(Err(error)) => { p.paragraph(Face::Ui, tk::TEXT, x, y + 8.0, w, error, pal.danger); }
                    Some(Ok(rows)) => {
                        let start = self.page * PICK_PAGE;
                        let total = rows.len();
                        let rows: Vec<_> = rows.iter().skip(start).take(PICK_PAGE).map(|r| (
                            r["name"].as_str().unwrap_or("Template").to_string(),
                            r["subject"].as_str().unwrap_or("").to_string(),
                        )).collect();
                        if rows.is_empty() { p.text(Face::Ui, tk::TEXT, x, y + 16.0, "No saved templates", pal.muted, w); }
                        for (i, (name, subject)) in rows.iter().enumerate() {
                            let r = Rect::new(x, y + i as f32 * 33.0, w, 32.0);
                            self.row(p, pal, r, Control::Template(start + i), name, subject, false);
                        }
                        self.page_buttons(p, pal, x, y + 207.0, total, PICK_PAGE);
                    }
                }
            }
            Kind::Fill(template) => {
                let preview = crate::tplflow::preview(template, &self.values());
                let start = self.page * FILL_PAGE;
                for (line, i) in (start..self.fields.len().min(start + FILL_PAGE)).enumerate() {
                    self.draw_field(p, pal, i, Rect::new(x, y + 17.0 + line as f32 * 53.0, w, 32.0), hc);
                }
                let (rows, navigation) = self.fill_height();
                self.page_buttons(p, pal, x, y + rows + 4.0, self.fields.len(), FILL_PAGE);
                let preview_y = y + rows + navigation + 14.0;
                p.text(Face::Ui, tk::TEXT_SMALL, x, preview_y, "Preview", pal.muted, w);
                let clip = p.clip(Rect::new(x, preview_y + 12.0, w, 36.0));
                p.paragraph(Face::Ui, tk::TEXT, x, preview_y + 12.0, w,
                    &preview.split_whitespace().collect::<Vec<_>>().join(" "), pal.text);
                p.restore(clip);
            }
            Kind::Save => self.draw_field(p, pal, 0, Rect::new(x, y + 17.0, w, 32.0), hc),
        }
        if !self.error.is_empty() {
            p.text(Face::Ui, tk::TEXT_SMALL, x, foot.y - 13.0, &self.error, pal.danger, w);
        }
        for (control, r) in controls.iter().zip(&frame.buttons).rev() { self.register(*control, *r, true); }
        dlg.finish(p, pal, &frame);
        for f in self.fields.iter_mut().filter(|f| f.rect.w > 0.0) {
            f.input.draw_menu(p, pal, window);
        }
        if self.is_schedule() { datepicker::draw_time_list(p, pal, &mut self.schedule.clock, window); }
    }

    /// The dialog's chrome and the control each of its buttons answers, left to right.
    fn builder(&self, window_w: f32) -> (super::dialog::Dialog, Vec<Control>) {
        use super::dialog::Role;
        let head = 56.0 + 20.0 + overlay::DIALOG_FOOTER;
        let (content, buttons): (f32, Vec<(Role, &str, Control)>) = match &self.kind {
            Kind::Schedule => return (schedule_dialog(self.title(), window_w), vec![Control::Cancel, Control::Confirm]),
            Kind::Templates(list) => (360.0 - head, if matches!(list, Some(Ok(_))) {
                vec![(Role::Cancel, "Cancel", Control::Cancel), (Role::Secondary, "Save as template…", Control::Save)]
            } else { vec![(Role::Cancel, "Cancel", Control::Cancel)] }),
            Kind::Fill(_) => {
                let (rows, navigation) = self.fill_height();
                (60.0 + rows + navigation + 84.0 + overlay::DIALOG_FOOTER - head, vec![
                    (Role::Cancel, "Cancel", Control::Cancel), (Role::Secondary, "Insert as written", Control::AsWritten),
                    (Role::Primary, "Insert", Control::Confirm)])
            }
            Kind::Save => (190.0 - head, vec![(Role::Cancel, "Cancel", Control::Cancel), (Role::Primary, "Save", Control::Confirm)]),
        };
        let mut dlg = super::dialog::Dialog::new(self.title(), "").width(560.0f32.min(window_w - 20.0)).content(content.max(40.0));
        for (role, label, _) in &buttons { dlg = dlg.button(*role, *label); }
        (dlg, buttons.into_iter().map(|b| b.2).collect())
    }

    fn fill_height(&self) -> (f32, f32) {
        let rows = self.fields.len().min(FILL_PAGE) as f32 * 53.0;
        let navigation = if self.fields.len() > FILL_PAGE { 42.0 } else { 0.0 };
        (rows, navigation)
    }

    fn draw_schedule(&mut self, p: &mut Painter, pal: &Palette, mut view: Rect, hc: bool) {
        let Schedule { calendar, today, presets, selected, .. } = &self.schedule;
        let (calendar, today, presets, selected) = (*calendar, *today, presets.clone(), *selected);
        let narrow = self.window.w < SCHEDULE_W;
        if !self.error.is_empty() { view.h = (view.h - 20.0).max(0.0); }
        // Leave room for Date and Time at minimum height with five presets and a validation message.
        let row_h = if narrow { 32.0 } else { 42.0 };
        let custom_y = 27.0 + presets.len() as f32 * row_h;
        let field_y = if narrow { custom_y + row_h + 18.0 } else { 284.0 };
        let calendar_y = if narrow { field_y + 64.0 } else { 29.0 };
        let content_h = if narrow { calendar_y + 244.0 } else { 341.0 };
        self.schedule.viewport = view;
        self.schedule.scroll_max = (content_h - view.h).max(0.0);
        self.schedule.scroll = self.schedule.scroll.min(self.schedule.scroll_max);
        let (x, y, w) = (view.x, view.y + 4.0 - self.schedule.scroll, view.w);
        let left_w = if narrow { w } else { (w - 22.0) * 0.537 };
        let (cx, right_w) = if narrow { (x, w) } else { (x + left_w + 20.0, w - left_w - 20.0) };
        let clip = p.clip(view);
        p.text(Face::Ui, tk::TEXT, x, y + 6.0, "Pick when to send it.", pal.text, left_w);
        for (i, (name, time, _)) in presets.iter().enumerate() {
            let r = Rect::new(x, y + 27.0 + i as f32 * row_h, left_w, row_h - 2.0);
            self.row(p, pal, r, Control::Preset(i), name, time, selected == Some(i));
        }
        let custom = Rect::new(x, y + custom_y, left_w, row_h - 2.0);
        self.row(p, pal, custom, Control::Custom, "Custom", "", selected.is_none());
        if !narrow { self.month(p, pal, Rect::new(cx, y + calendar_y, right_w, 230.0), calendar, today, hc); }
        self.schedule_fields(p, pal, Rect::new(cx, y + field_y, right_w, 32.0), hc);
        p.text(Face::Ui, tk::TEXT_LABEL, cx, y + field_y + 45.0, &self.schedule.zone, pal.muted, right_w);
        if narrow { self.month(p, pal, Rect::new(cx, y + calendar_y, right_w, 230.0), calendar, today, hc); }
        p.restore(clip);
        if self.schedule.scroll_max > 0.0 {
            let h = (view.h * view.h / content_h).max(16.0).min(view.h);
            let y = view.y + (view.h - h) * self.schedule.scroll / self.schedule.scroll_max;
            p.rbox(Rect::new(view.right() + 6.0, y, 2.0, h), tk::RADIUS_HAIR, pal.faint);
        }
    }

    fn page_buttons(&mut self, p: &mut Painter, pal: &Palette, x: f32, y: f32, count: usize, size: usize) {
        if count <= size { return; }
        let mut right = x + 200.0;
        if (self.page + 1) * size < count { self.small_button(p, pal, &mut right, y, Control::Page(true), "Next"); }
        if self.page > 0 { self.small_button(p, pal, &mut right, y, Control::Page(false), "Previous"); }
    }

    fn small_button(&mut self, p: &mut Painter, pal: &Palette, right: &mut f32, y: f32, c: Control, label: &str) {
        let w = overlay::dialog_button_w(p, label);
        let r = Rect::new(*right - w, y, w, tk::BTN_H);
        let ix = super::kit::Ix::of(self.hover == Some(c), self.pressed == Some(c));
        super::kit::button(p, pal, super::kit::key(("template-page", label)), r, None, label, super::kit::Role::Secondary, ix);
        self.ring(p, pal, c, r);
        self.register(c, r, true);
        *right -= w + 8.0;
    }

    fn schedule_fields(&mut self, p: &mut Painter, pal: &Palette, r: Rect, hc: bool) {
        self.picker_rect = r;
        let clock = &mut self.schedule.clock;
        let (date_r, Some(time_r)) = clock.parts(r) else { return };
        p.text(Face::Ui, tk::TEXT_SMALL, time_r.x, time_r.y - 8.0, "Time", pal.muted, time_r.w);
        let clip = p.clip(time_r);
        datepicker::draw(p, pal, r, clock, &Labels::english(), datepicker::Look {
            time_focused: self.focus == Control::Time, ring: self.keyboard, high_contrast: hc,
            ..Default::default()
        });
        p.restore(clip);
        self.draw_field(p, pal, 0, date_r, hc);
        self.register(Control::Time, time_r, true);
    }

    fn draw_field(&mut self, p: &mut Painter, pal: &Palette, i: usize, r: Rect, hc: bool) {
        let f = &mut self.fields[i];
        f.rect = r;
        let focused = self.focus == Control::Field(i);
        p.text(Face::Ui, tk::TEXT_SMALL, r.x, r.y - 8.0, &f.label, pal.muted, r.w);
        fieldstyle::draw(p, pal, r, &mut f.field, field::Look { focused, high_contrast: hc, ..Default::default() },
            self.keyboard, caret::on(focused, r));
        self.register(Control::Field(i), r, true);
    }

    fn register(&mut self, control: Control, r: Rect, tab: bool) {
        self.parts.push((control, r));
        if tab { self.stops.push(control); }
    }

    fn row(&mut self, p: &mut Painter, pal: &Palette, r: Rect, c: Control, name: &str, detail: &str, selected: bool) {
        if selected || self.hover == Some(c) {
            p.rbox(r, tk::RADIUS_CARD, if selected { mix(pal.popup, pal.accent, 0.18) } else { pal.hover });
            if selected { p.rbox(Rect::new(r.x, r.y + 7.0, 3.0, r.h - 14.0), tk::RADIUS_BAR, pal.accent); }
        }
        let clock = matches!(c, Control::Preset(_) | Control::Custom);
        let left = if clock {
            p.icon(icons::CLOCK, 14.0, r.x + 15.0, r.cy(), pal.muted);
            r.x + 28.0
        } else { r.x + 8.0 };
        let usable = (r.right() - left - 8.0).max(0.0);
        let dw = p.measure(Face::Ui, tk::TEXT_LABEL, detail).min(usable * 0.5);
        p.text(Face::Ui, tk::TEXT, left, r.cy(), name, pal.text, (usable - dw - 4.0).max(0.0));
        p.text(Face::Ui, tk::TEXT_LABEL, r.right() - 8.0 - dw, r.cy(), detail, pal.muted, dw);
        self.ring(p, pal, c, r);
        self.register(c, r, true);
    }

    fn month(&mut self, p: &mut Painter, pal: &Palette, grid: Rect, cal: Calendar, today: Date, hc: bool) {
        let cell = grid.w / 7.0;
        let title = mdshared_ui::datepicker::Labels::english().month_title(cal.shown().year(), cal.shown().month());
        let header = Rect::new(grid.x, grid.y, grid.w - 64.0, 28.0);
        p.text(Face::Semibold, tk::TEXT, header.x, header.cy(), &title, pal.text, header.w);
        for (hit, r, glyph) in [
            (CalendarHit::Previous, Rect::new(grid.right() - 56.0, grid.y, 28.0, 28.0), "M10 3L5 8l5 5"),
            (CalendarHit::Next, Rect::new(grid.right() - 28.0, grid.y, 28.0, 28.0), "M6 3l5 5-5 5"),
        ] {
            let c = Control::CalendarHit(hit);
            if self.hover == Some(c) { p.rbox(r, tk::RADIUS, pal.hover); }
            p.icon(glyph, 12.0, r.cx(), r.cy(), pal.text);
            self.register(c, r, false);
        }
        for (i, day) in ["M", "T", "W", "T", "F", "S", "S"].into_iter().enumerate() {
            p.text_center(Face::Ui, tk::TEXT_LABEL, Rect::new(grid.x + i as f32 * cell, grid.y + 35.0, cell, 22.0), day, pal.muted);
        }
        self.stops.push(Control::Calendar);
        for (i, day) in cal.days(MONDAY).into_iter().enumerate() {
            let r = Rect::new(grid.x + (i % 7) as f32 * cell, grid.y + 60.0 + (i / 7) as f32 * 30.0, cell, 28.0);
            let c = Control::CalendarHit(CalendarHit::Day(day));
            let selected = cal.selected() == Some(day);
            let inactive = day < today || day.month() != cal.shown().month();
            if selected || self.hover == Some(c) || day == today {
                let fill = if day == today { pal.accent } else if selected { mix(pal.popup, pal.accent, 0.20) } else { pal.hover };
                p.rbox(Rect::new(r.cx() - 14.0, r.y, 28.0, 28.0), tk::RADIUS_PILL, fill);
            }
            let ink = if day == today { pal.on_accent } else if inactive { pal.muted } else { pal.text };
            p.text_center(Face::Ui, tk::TEXT_SMALL, r, &day.day().to_string(), ink);
            if self.focus == Control::Calendar && day == cal.cursor() && (hc || self.keyboard) {
                mdshared_ui::focus::draw_ring(p, pal, r, 5.0);
            }
            self.register(c, r, false);
        }
    }

    fn ring(&self, p: &mut Painter, pal: &Palette, c: Control, r: Rect) {
        if self.keyboard && self.focus == c { mdshared_ui::focus::draw_ring(p, pal, r, 5.0); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use mdshared_ui::{host::KeyPress, keys::Mods};

    fn local(month: u32, day: u32, hour: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, month, day, hour, 0, 0).unwrap()
    }

    fn key(dialog: &mut Dialog, name: KeyName, repeat: bool) -> bool {
        dialog.time_event(&Event::Key(KeyPress { name: Some(name), mods: Mods::default(), text: None, repeat }))
    }

    #[test]
    fn comp13_preset_syncs_both_fields_and_editing_selects_custom() {
        let now = local(12, 14, 7);
        let mut dialog = Dialog::schedule(now, 7 * 86400);
        let i = dialog.schedule.presets.iter().position(|p| p.0 == "Tomorrow afternoon").unwrap();
        let expected = dialog.schedule.presets[i].2;
        dialog.act(Control::Preset(i));
        assert_eq!(dialog.fields[0].field.text(), expected.format("%Y-%m-%d").to_string());
        assert_eq!(dialog.custom_time().as_deref(), Some("13:00"));
        assert!(matches!(dialog.confirm_schedule(now), Action::SendAt(ms) if ms == expected.timestamp_millis()));
        assert!(matches!(dialog.confirm_schedule(expected), Action::Stay));
        assert_eq!(dialog.error, "Choose a future date and time.");
        dialog.select_date(toolkit_date(expected.date_naive()));
        assert!(dialog.schedule.selected.is_none());
        assert_eq!(dialog.custom_time().as_deref(), Some("13:00"));
    }

    #[test]
    fn comp13_minimum_dialog_stacks_the_fields_and_scrolls_above_its_footer() {
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut bitmap = mdshared_text::Bitmap::new(520, 480);
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = &crate::ui::metrics::Colours::new(false).pal;
        let window = Rect::new(0.0, 0.0, 520.0, 480.0);
        // Sunday and Monday cover all preset counts. July ends in a six-week August grid,
        // and New Year's Eve opens the next year's calendar.
        let cases = [
            (local(12, 14, 7), 5),
            (local(12, 14, 14), 3),
            (local(12, 13, 7), 4),
            (local(12, 13, 19), 2),
            (local(7, 31, 7), 5),
            (local(12, 31, 10), 4),
        ];
        let part = |dialog: &Dialog, control| dialog.parts.iter().find(|(c, _)| *c == control).unwrap().1;
        let visible = |r: Rect, view: Rect| r.x >= view.x && r.right() <= view.right()
            && r.y >= view.y && r.bottom() <= view.bottom();
        for (now, presets) in cases {
            let mut dialog = Dialog::schedule(now, 7 * 86400);
            assert_eq!(dialog.schedule.presets.len(), presets, "{now}");
            for error in ["", "Choose a future date and time."] {
                dialog.failed(error.into());
                dialog.schedule.scroll = 0.0;
                dialog.draw(&mut p, pal, window, false);
                let viewport = dialog.schedule.viewport;
                let date = part(&dialog, Control::Field(0));
                let time = part(&dialog, Control::Time);
                let footer = [part(&dialog, Control::Cancel), part(&dialog, Control::Confirm)];
                assert_eq!(date.x, viewport.x);
                assert_eq!(date.y, time.y);
                assert!(date.right() < time.x);
                assert!(visible(date, viewport) && visible(time, viewport), "{now} {error}: Date {date:?}, Time {time:?}, viewport {viewport:?}");
                assert!(viewport.bottom() < footer[0].y && viewport.bottom() < footer[1].y);
                for i in 0..presets { assert!(visible(part(&dialog, Control::Preset(i)), viewport), "{now} preset {i}"); }
                assert!(visible(part(&dialog, Control::Custom), viewport), "{now} Custom");
                assert!(dialog.schedule.scroll_max > 0.0);
                dialog.focus = Control::Calendar;
                dialog.reveal_schedule_focus();
                dialog.draw(&mut p, pal, window, false);
                let cursor = Control::CalendarHit(CalendarHit::Day(dialog.schedule.calendar.cursor()));
                assert!(visible(part(&dialog, cursor), viewport), "{now} keyboard calendar focus");
                dialog.schedule.scroll = dialog.schedule.scroll_max;
                dialog.draw(&mut p, pal, window, false);
                assert_eq!([part(&dialog, Control::Cancel), part(&dialog, Control::Confirm)], footer);
                let calendar = dialog.parts.iter().filter(|(c, _)| matches!(c, Control::CalendarHit(_)));
                assert_eq!(calendar.clone().count(), 44, "{now} all six weeks and month arrows");
                assert!(calendar.clone().all(|(_, r)| visible(*r, viewport)), "{now} {error}: calendar must fit after scrolling");
            }
        }
    }

    #[test]
    fn the_save_dialog_starts_from_the_subject_and_asks_for_a_name() {
        let mut d = Dialog::save("  Weekly report  ");
        assert_eq!(d.title(), "Save as template");
        assert!(!d.time_list_open());
        assert!(matches!(d.act(Control::Confirm), Action::Save(n) if n == "Weekly report"));
        d.fields[0].field.field_mut().set_text("   ");
        assert!(matches!(d.act(Control::Confirm), Action::Stay) && !d.error.is_empty());
        assert!(matches!(d.act(Control::Cancel), Action::Cancel));
        // the templates list hands a picked row back; the fill dialog inserts it as written
        let t = serde_json::json!({"name": "A", "subject": "s", "body": "b"});
        let mut list = Dialog::templates();
        list.templates_loaded(Ok(vec![t.clone()]));
        assert!(matches!(list.act(Control::Template(0)), Action::PickTemplate(v) if v == t));
        let mut fill = Dialog::fill(t, vec!["name".into()], HashMap::new());
        assert!(matches!(fill.act(Control::AsWritten), Action::Insert(_, v) if v.is_empty()));
    }

    #[test]
    fn schedule_time_list_picks_a_quarter_or_accepts_an_arbitrary_minute() {
        let mut dialog = Dialog::schedule(local(12, 14, 7), 7 * 86400);
        dialog.focus = Control::Time;
        dialog.picker_rect = Rect::new(620.0, 490.0, 225.0, 32.0);
        dialog.window = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let starting_time = dialog.custom_time();
        assert!(key(&mut dialog, KeyName::Enter, false));
        assert!(dialog.time_list_open());
        assert!(key(&mut dialog, KeyName::Enter, true));
        assert!(dialog.time_list_open());
        key(&mut dialog, KeyName::Down, false);
        key(&mut dialog, KeyName::Enter, false);
        assert!(!dialog.time_list_open());
        assert_ne!(dialog.custom_time(), starting_time);
        assert!(dialog.custom_time().unwrap().ends_with(":15"));

        key(&mut dialog, KeyName::Left, false);
        for digit in ['1', '1', '2', '3'] { key(&mut dialog, KeyName::Char(digit), false); }
        assert_eq!(dialog.custom_time().as_deref(), Some("11:23"));
        key(&mut dialog, KeyName::Enter, false);
        assert!(key(&mut dialog, KeyName::Escape, false));
        assert!(!dialog.time_list_open());
        assert_eq!(dialog.custom_time().as_deref(), Some("11:23"));
    }
}
