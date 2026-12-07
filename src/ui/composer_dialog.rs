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

use super::{caret, fieldstyle, icons, textin};

const MONDAY: u8 = 0;

struct Schedule {
    calendar: Calendar,
    today: Date,
    presets: Vec<(&'static str, String, DateTime<Local>)>,
    selected: Option<usize>,
    max: u64,
    clock: Box<DatePicker>,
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
    Field(usize),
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
}

pub struct Dialog {
    schedule: Schedule,
    fields: Vec<Input>,
    error: String,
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
    super::dialog::Dialog::new(title, "").width(560.0f32.min(window_w - 20.0))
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
            schedule, fields, error: String::new(), focus, keyboard: false,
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
        }, vec![Input::new("Date", &initial.format("%Y-%m-%d").to_string(), "mdmail.field.schedule-date")], Control::Cancel)
    }

    /// The same picker for a message already scheduled: it moves the release.
    pub fn reschedule(current: Option<DateTime<Local>>, now: DateTime<Local>, max: u64) -> Self {
        let mut d = Self::schedule_from(current, now, max);
        d.title = "Reschedule send";
        d
    }

    pub fn title(&self) -> &'static str { self.title }

    pub fn time_list_open(&self) -> bool {
        self.schedule.clock.time_list_open()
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

    fn act(&mut self, control: Control) -> Action {
        match control {
            Control::Cancel => Action::Cancel,
            Control::Preset(i) => {
                self.schedule.selected = Some(i);
                self.error.clear();
                Action::Stay
            }
            Control::Custom => {
                self.schedule.selected = None;
                self.focus = Control::Calendar;
                self.error.clear();
                Action::Stay
            }
            Control::CalendarHit(hit) => {
                if let CalendarOutcome::Picked(date) = self.schedule.calendar.click(hit) { self.select_date(date); }
                self.focus = Control::Calendar;
                Action::Stay
            }
            Control::Confirm => {
                let preset = self.schedule.selected.and_then(|i| self.schedule.presets.get(i).map(|p| p.2));
                let time = self.custom_time().unwrap_or_default();
                match crate::schedule::chosen(preset, self.fields[0].field.text(), &time, self.schedule.max, Local::now()) {
                    Ok(when) => Action::SendAt(when.timestamp_millis()),
                    Err(error) => { self.error = error.into(); Action::Stay }
                }
            }
            Control::Field(_) | Control::Calendar | Control::Time => Action::Stay,
        }
    }

    fn time_event(&mut self, event: &Event) -> bool {
        let Schedule { clock, today, selected, .. } = &mut self.schedule;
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
            Event::Press { x, y, button: Button::Left, clicks, .. } if open || time_rect.contains(*x, *y) => {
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

    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, event: &Event) -> Action {
        if let Event::PointerMove { x, y } = event { self.pointer = (*x, *y); }
        if self.time_event(event) { return Action::Stay; }
        for (i, f) in self.fields.iter_mut().enumerate().filter(|(_, f)| f.rect.w > 0.0) {
            match f.field.on_event(cx, &mut f.input, f.rect, self.focus == Control::Field(i), event) {
                FieldOutcome::Focus => { self.focus = Control::Field(i); self.keyboard = false; return Action::Stay; }
                FieldOutcome::Edited => {
                    self.error.clear();
                    self.schedule.selected = None;
                    if let Some(date) = crate::schedule::parse_date(f.field.text()) {
                        if let Some(date) = Date::new(date.year(), date.month() as u8, date.day() as u8) {
                            self.schedule.calendar.click(CalendarHit::Day(date));
                        }
                    }
                    return Action::Stay;
                }
                out if out.taken() => return Action::Stay,
                _ => {}
            }
        }
        let hit = |x, y| self.parts.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(c, _)| *c);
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
                    return Action::Stay;
                }
                if self.focus == Control::Calendar {
                    if key.repeat && matches!(k, KeyName::Enter | KeyName::Space) { return Action::Stay; }
                    if let CalendarOutcome::Picked(date) = self.schedule.calendar.key(k, key.mods, MONDAY) { self.select_date(date); }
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
        let dlg = schedule_dialog(self.title(), window.w);
        let at = |c: Option<Control>| match c { Some(Control::Cancel) => Some(0), Some(Control::Confirm) => Some(1), _ => None };
        let look = super::dialog::Look { disabled: 0, hover: at(self.hover), pressed: at(self.pressed), focus: at(self.keyboard.then_some(self.focus)) };
        let (frame, _) = dlg.frame(p, pal, window, super::metrics::Metrics::DEFAULT.text, look, 1.0, super::kit::key("schedule-dialog"));
        let foot = frame.foot;
        let x = frame.content.x;
        let w = frame.content.w;
        let y = frame.content.y + 4.0;
        self.parts.clear();
        self.stops.clear();
        for f in &mut self.fields { f.rect = Rect::default(); }
        let Schedule { calendar, today, presets, selected, .. } = &self.schedule;
        let (calendar, today, presets, selected) = (*calendar, *today, presets.clone(), *selected);
        let left_w = (w - 22.0) * 0.537;
        p.text(Face::Ui, tk::TEXT, x, y + 6.0, "Pick when to send it.", pal.text, left_w);
        for (i, (name, time, _)) in presets.iter().enumerate() {
            let r = Rect::new(x, y + 27.0 + i as f32 * 42.0, left_w, 40.0);
            self.row(p, pal, r, Control::Preset(i), name, time, selected == Some(i));
        }
        let custom = Rect::new(x, y + 27.0 + presets.len() as f32 * 42.0, left_w, 40.0);
        let date = self.fields[0].field.text();
        let time = self.custom_time().unwrap_or_default();
        let detail = crate::schedule::parse_local(date, &time).map(|at|
            crate::cal_fmt::DateFmt::current().stamp(at.naive_local(), false, true)
        ).unwrap_or_default();
        self.row(p, pal, custom, Control::Custom, "Custom", &detail, selected.is_none());
        let cx = x + left_w + 20.0;
        let right_w = w - left_w - 20.0;
        self.month(p, pal, Rect::new(cx, y + 29.0, right_w, 230.0), calendar, today, hc);
        self.schedule_fields(p, pal, Rect::new(cx, y + 284.0, right_w, 32.0), hc);
        let zone = if cfg!(windows) { "Windows" } else { "system" };
        p.text(Face::Ui, tk::TEXT_LABEL, cx, y + 329.0, &format!("In the {zone} time zone"), pal.muted, right_w);
        if !self.error.is_empty() {
            p.text(Face::Ui, tk::TEXT_SMALL, x, foot.y - 13.0, &self.error, pal.danger, w);
        }
        self.register(Control::Confirm, frame.buttons[1], true);
        self.register(Control::Cancel, frame.buttons[0], true);
        dlg.finish(p, pal, &frame);
        for f in self.fields.iter_mut().filter(|f| f.rect.w > 0.0) {
            f.input.draw_menu(p, pal, window);
        }
        datepicker::draw_time_list(p, pal, &mut self.schedule.clock, window);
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
    use mdshared_ui::{host::KeyPress, keys::Mods};

    fn key(dialog: &mut Dialog, name: KeyName, repeat: bool) -> bool {
        dialog.time_event(&Event::Key(KeyPress { name: Some(name), mods: Mods::default(), text: None, repeat }))
    }

    #[test]
    fn schedule_time_list_picks_a_quarter_or_accepts_an_arbitrary_minute() {
        let mut dialog = Dialog::schedule(Local::now(), 7 * 86400);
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
