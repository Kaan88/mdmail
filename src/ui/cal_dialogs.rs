//! The Calendar screen's import and subscription dialogs, opened from the More menu.
//!
//! - **Import calendar** (G-004, G-106): the events the server read from a local or fetched
//!   .ics file, each with a tick, the calendar they go to, and, when the file carries reminders of
//!   its own, whether to keep them (D-M4-09: kept, as Bulwark does, unless unticked);
//! - **Subscribe to a calendar** (G-006, Bulwark ical-subscription-modal): the web address, a
//!   name, a colour and how often it is read again. A plain http:// address is taken with a
//!   warning under the field; an address of this computer or the local network is refused at
//!   once (`feed_guard::precheck`), and every fetch checks again (`cal_extra::fetch_feed`).
//!
//! Drawing, hit-testing and keys only; the window runs what [`DAct`] asks.
// ime: reported through the calendar page's `textin::Fields` (`TextKey::Dlg`, `Shell::page_ime_rect`)

use crate::ui::tokens as tk;
use super::icons;
use super::metrics::Metrics;
use super::textin::{self, Slot};
use crate::cal_fmt::DateFmt;
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::controls::ChoiceLook;
use super::calendar_dropdown::{self, Drop, Route};
use mdshared_ui::dropdown::InputOutcome;
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::overlay;
use mdshared_ui::{scroll::{self, BarOutcome, BarPointer, Bars}, viewport::Viewport};

pub(super) const IMPORT_BAR_TIMER: &str = "mdmail.calendar.import-bar";
use mdshared_ui::theme::Palette;
use mdshared_ui::textfield::FieldInput;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A row of the import's event list, and the height of a field or dropdown.
const ROW: f32 = 32.0;
/// Rows of the event list before it scrolls.
const LIST_ROWS: usize = 6;
const FAILURE_ROWS: usize = 3;
pub const IMPORT_RESULT_GRACE: Duration = Duration::from_secs(10);
const IMPORT_W: f32 = 520.0;
const SUB_W: f32 = 460.0;
/// The refresh choices' labels, in `cal_extra::SUB_INTERVALS` order (Bulwark interval_*).
const INTERVALS: [&str; 5] = ["Every 15 minutes", "Every 30 minutes", "Every hour", "Every 6 hours", "Every day"];

#[derive(Clone, Debug, PartialEq)]
pub enum DHit { Row(usize), All, Target, Keep, Url, Name, Swatch(usize), Interval, Cancel, CheckResults, Ok, Card }

/// What a dialog asks of the page and the window.
#[derive(Clone, Debug, PartialEq)]
pub enum DAct {
    None,
    Redraw,
    /// A key the dialog does not use.
    Unused,
    Close,
    /// Fetch a calendar once, then show the import review.
    FetchUrl(String),
    /// Import the ticked events (their indexes) into calendar `target`.
    Import { target: String, keep_alerts: bool, picked: Vec<usize> },
    CheckImportResults,
    /// Subscribe (`id` empty) or change subscription `id`; `interval` in minutes.
    Subscribe { id: String, url: String, name: String, color: String, interval: i64 },
}

/// The import: what the server read from the file, and the user's choices.
pub struct ImportDlg {
    pub file: String,
    pub events: Arc<Vec<Value>>,
    /// Each event's title and when, as the list shows them.
    rows: Vec<(String, String)>,
    visible: Vec<usize>,
    failures: HashMap<usize, crate::cal_extra::ImportFailure>,
    waiting: HashMap<usize, (String, Instant)>,
    result: Option<String>,
    pub picked: Vec<bool>,
    /// The calendars it can go to: id, name, colour.
    pub targets: Vec<(String, String, Rgb)>,
    pub target: usize,
    /// "2 events in this file have their own reminders." (empty: none has).
    alerts: String,
    preview_limited: bool,
    pub keep_alerts: bool,
    pub busy: bool,
    pub checking: bool,
    pub error: Option<String>,
    first: usize,
    list: Rect,
    bar: BarPointer,
}

pub struct UrlDlg {
    url: FramedField,
    input: FieldInput,
    pub request: Option<Arc<crate::cal_extra::FeedRead>>,
    pub error: Option<String>,
}

impl std::ops::Drop for UrlDlg {
    fn drop(&mut self) {
        if let Some(read) = &self.request { read.cancel(); }
    }
}

impl UrlDlg {
    pub fn new() -> Self {
        Self {
            url: FramedField::new().with_undo().with_placeholder("https://example.com/calendar.ics"),
            input: textin::input("mdmail.field.cal-import-url"),
            request: None,
            error: None,
        }
    }

    fn ready(&self) -> bool { self.request.is_none() && !self.url.text().trim().is_empty() }

    fn submit(&mut self) -> DAct {
        if !self.ready() { return DAct::None; }
        match checked_address(self.url.text()) {
            Ok(url) => DAct::FetchUrl(url),
            Err(e) => { self.error = Some(e); DAct::Redraw }
        }
    }
}

fn checked_address(raw: &str) -> Result<String, String> {
    let url = crate::cal_extra::normalize_feed_url(raw).ok_or("Enter an HTTPS, webcal or HTTP address.")?;
    crate::feed_guard::precheck(&url).map_err(|r| r.message())?;
    Ok(url)
}

fn import_preview_limited(events: &[Value]) -> bool {
    let from = events.iter().filter_map(|e| e["start"].as_str().and_then(crate::recurrence::parse_local))
        .map(|dt| dt.date()).min();
    let Some(from) = from else { return false; };
    let Some(to) = from.checked_add_days(chrono::Days::new(42)) else { return false; };
    crate::calendar::expand_with_limit(events, &[], &crate::calendar::cal_prefs(), from, to).1
}

impl ImportDlg {
    /// `targets`: the writable event calendars, the one to preselect first.
    pub fn new(file: &str, events: Vec<Value>, targets: Vec<(String, String, Rgb)>, fmt: &DateFmt) -> ImportDlg {
        let rows = events.iter().map(|e| (event_title(e), event_when(e, fmt))).collect();
        let alerts = crate::cal_extra::alerts_note(&events);
        let preview_limited = import_preview_limited(&events);
        let visible = (0..events.len()).collect();
        ImportDlg { file: file.to_string(), picked: vec![true; events.len()], rows, visible, failures: HashMap::new(), waiting: HashMap::new(), result: None,
            events: Arc::new(events), targets, target: 0, alerts, preview_limited, keep_alerts: true, busy: false, checking: false, error: None,
            first: 0, list: Rect::default(), bar: BarPointer::new().timer_name(IMPORT_BAR_TIMER) }
    }

    fn count(&self) -> usize { self.picked.iter().filter(|p| **p).count() }

    fn page_rows(&self) -> usize { if self.result.is_some() { FAILURE_ROWS } else { LIST_ROWS } }

    fn max_first(&self) -> usize { self.visible.len().saturating_sub(self.page_rows()) }

    fn scrollbar(&self) -> Option<(Rect, Rect)> {
        scroll::scrollbar(self.list, self.visible.len() as f32, self.page_rows() as f32, self.first as f32)
    }

    fn with_bar(&mut self, apply: impl FnOnce(&mut BarPointer, &mut Viewport, Bars) -> BarOutcome) -> BarOutcome {
        let mut vp = Viewport::new((0.0, self.visible.len() as f64), (0.0, self.page_rows() as f64));
        vp.offset.1 = self.first as f64;
        let bars = (self.scrollbar(), None);
        let out = apply(&mut self.bar, &mut vp, bars);
        if out.scrolled { self.scroll_to(vp.offset.1.round() as usize); }
        out
    }

    fn scroll_to(&mut self, first: usize) -> bool {
        let first = first.min(self.max_first());
        first != std::mem::replace(&mut self.first, first)
    }

    pub fn retrying(&self) -> bool { self.result.is_some() }

    fn ok_label(&self) -> String {
        let action = if self.retrying() { "Retry" } else { "Import" };
        let n = self.count();
        format!("{action} {n} event{}", if n == 1 { "" } else { "s" })
    }

    pub fn retain_failures(&mut self, submitted: &[usize], target: &str, outcome: crate::cal_extra::Imported, finished: Instant) -> bool {
        let mut summary = crate::cal_extra::import_summary(&outcome);
        for &i in submitted { self.failures.remove(&i); }
        let pending = self.failures.len();
        for (i, reason) in outcome.failed {
            if let Some(&row) = submitted.get(i) {
                if reason.unconfirmed { self.waiting.insert(row, (target.to_owned(), finished + IMPORT_RESULT_GRACE)); }
                self.failures.insert(row, reason);
            }
        }
        if pending > 0 { summary += &format!(" {pending} still pending from earlier attempts."); }
        self.result = Some(summary);
        self.visible.retain(|i| self.failures.contains_key(i));
        for (i, checked) in self.picked.iter_mut().enumerate() { *checked &= self.failures.contains_key(&i) && !self.waiting.contains_key(&i); }
        self.busy = false;
        self.error = None;
        self.first = 0;
        !self.failures.is_empty()
    }

    pub fn next_result_check(&self) -> Option<Instant> { self.waiting.values().map(|(_, due)| *due).min() }

    pub fn pending_results(&self, due_by: Option<Instant>) -> Vec<crate::cal_extra::PendingImport> {
        self.waiting.iter().filter_map(|(&row, (target, due))| {
            if due_by.is_some_and(|now| *due > now) { return None; }
            let uid = self.events[row]["uid"].as_str().filter(|uid| !uid.is_empty())?;
            Some(crate::cal_extra::PendingImport { row, target: target.clone(), uid: uid.to_owned() })
        }).collect()
    }

    pub fn finish_check(&mut self, checked: &[crate::cal_extra::PendingImport], confirmed: &[usize], checked_at: Instant) -> bool {
        let confirmed: std::collections::HashSet<_> = confirmed.iter().copied().collect();
        let mut missing = 0;
        for item in checked {
            let row = item.row;
            if confirmed.contains(&row) {
                self.waiting.remove(&row);
                self.failures.remove(&row);
            } else if self.waiting.get(&row).is_some_and(|(_, due)| *due <= checked_at) {
                self.waiting.remove(&row);
                self.failures.insert(row, crate::cal_extra::ImportFailure { message: "Not created".into(), unconfirmed: false });
                self.picked[row] = true;
                missing += 1;
            }
        }
        self.visible.retain(|i| self.failures.contains_key(i));
        self.scroll_to(self.first);
        self.checking = false;
        let mut summary = format!("{} confirmed", confirmed.len());
        if missing > 0 { summary += &format!(", {missing} not created"); }
        if !self.waiting.is_empty() { summary += &format!(", {} still waiting for result", self.waiting.len()); }
        self.result = Some(format!("{summary}."));
        !self.failures.is_empty()
    }

    pub fn can_submit_index(&self, index: usize) -> bool {
        self.picked.get(index) == Some(&true) && !self.waiting.contains_key(&index)
    }

    fn toggle_all(&mut self) {
        let select = self.count() < self.visible.len() - self.waiting.len();
        for &i in &self.visible { self.picked[i] = select && !self.waiting.contains_key(&i); }
    }

    fn submit(&mut self) -> DAct {
        if self.busy || self.checking { return DAct::None; }
        let picked: Vec<_> = (0..self.picked.len()).filter(|i| self.can_submit_index(*i)).collect();
        if picked.is_empty() { return DAct::None; }
        let Some((target, _, _)) = self.targets.get(self.target) else { self.error = Some("There is no calendar to import into.".into()); return DAct::Redraw };
        DAct::Import { target: target.clone(), keep_alerts: self.keep_alerts || self.alerts.is_empty(), picked }
    }
}

/// The subscription's form.
pub struct SubDlg {
    /// The subscription changed (empty: a new one).
    pub id: String,
    pub url: FramedField,
    pub name: FramedField,
    url_in: FieldInput,
    name_in: FieldInput,
    /// 0 the address, 1 the name, 2 neither.
    pub focus: u8,
    pub color: usize,
    pub interval: usize,
    pub busy: bool,
    pub error: Option<String>,
}

impl SubDlg {
    /// A new subscription; `url` and `name` filled when known (an edit, a link).
    pub fn new(id: &str, url: &str, name: &str, color: Option<&str>, interval: i64) -> SubDlg {
        let mut u = FramedField::new().with_undo().with_placeholder("webcal://example.com/calendar.ics");
        u.field_mut().set_text(url);
        let mut n = FramedField::new().with_undo().with_placeholder("e.g. Team events");
        n.field_mut().set_text(name);
        let color = color.and_then(|c| super::calendar_page::EVENT_COLORS.iter().position(|(_, h)| h.eq_ignore_ascii_case(c))).unwrap_or(0);
        let interval = crate::cal_extra::SUB_INTERVALS.iter().position(|m| *m == interval).unwrap_or(2);
        SubDlg { id: id.to_string(), url: u, name: n, url_in: textin::input("mdmail.field.cal-sub-url"), name_in: textin::input("mdmail.field.cal-sub-name"),
            focus: if url.is_empty() { 0 } else { 1 }, color, interval, busy: false, error: None }
    }

    fn ready(&self) -> bool { !self.url.text().trim().is_empty() && !self.name.text().trim().is_empty() && !self.busy }

    fn submit(&mut self) -> DAct {
        if !self.ready() { return DAct::None; }
        let raw = self.url.text().trim().to_string();
        if let Err(e) = checked_address(&raw) { self.error = Some(e); return DAct::Redraw; }
        self.error = None;
        DAct::Subscribe { id: self.id.clone(), url: raw, name: self.name.text().trim().to_string(),
            color: super::calendar_page::EVENT_COLORS[self.color.min(7)].1.to_string(), interval: crate::cal_extra::SUB_INTERVALS[self.interval.min(4)] }
    }
}

pub enum Dialog { Import(ImportDlg), Url(UrlDlg), Subscribe(SubDlg) }

/// A dialog over the Calendar screen, with what the pointer does on it.
pub struct Dlg {
    pub d: Dialog,
    hits: Vec<(DHit, Rect)>,
    pub hover: Option<DHit>,
    pressed: Option<DHit>,
    drop: Option<Drop<DHit>>,
    dismissed_drop: Option<Drop<DHit>>,
    card: Rect,
    /// The builder's dialog and frame of this draw, whose buttons are drawn last.
    pending: Option<(super::dialog::Dialog, super::dialog::Frame)>,
    /// When it came up (an ordinary question takes no Enter for a moment).
    opened: std::time::Instant,
}

fn event_title(e: &Value) -> String {
    e["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("(untitled event)").chars().take(180).collect()
}

/// "Thu 26 Nov 09:30" or, for an all-day event, "Thu 26 Nov".
fn event_when(e: &Value, f: &DateFmt) -> String {
    let Some(t) = e["start"].as_str().and_then(crate::recurrence::parse_local) else { return String::new() };
    if e["showWithoutTime"] == true { return f.day(t.date()); }
    let local = crate::recurrence::zone_to_local(t, e["timeZone"].as_str());
    format!("{} {}", f.day(local.date()), f.time(local))
}

/// `text` in lines no wider than `w` (whole words).
fn wrap(p: &mut Painter, size: f32, text: &str, w: f32) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut line = String::new();
    for word in text.split_whitespace() {
        let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if !line.is_empty() && p.measure(Face::Ui, size, &next) > w { out.push(std::mem::replace(&mut line, word.to_string())); } else { line = next; }
    }
    if !line.is_empty() { out.push(line); }
    out
}

fn swatch(hex: &str) -> Rgb { crate::calendar::hex_color(hex).map(|c| [c.red(), c.green(), c.blue()]).unwrap_or(tk::CAL_DEFAULT) }

/// A calendar import, URL import or subscription dialog of the builder: an ordinary question,
/// Cancel (or Dismiss remaining), a calendar import's Check results, then the action in the
/// accent. The card keeps the height the old layout had: the title's 56 and the 20 above the
/// footer are the builder's.
pub(super) fn built(title: &str, w: f32, body_h: f32, close: &str, check: bool, label: &str) -> super::dialog::Dialog {
    use super::dialog::{Dialog as Built, Role};
    let mut dlg = Built::new(title, "").width(w).content((body_h - 56.0 - 20.0).max(1.0))
        .button(Role::Cancel, close).button(Role::Primary, label);
    if check { dlg = dlg.button(Role::Secondary, "Check results"); }
    dlg
}

impl Dlg {
    pub fn new(d: Dialog) -> Dlg { Dlg { d, hits: vec![], hover: None, pressed: None, drop: None, dismissed_drop: None, card: Rect::default(), pending: None, opened: std::time::Instant::now() } }

    fn hit(&self, x: f32, y: f32) -> Option<DHit> { self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone()) }

    fn busy(&self) -> bool {
        match &self.d { Dialog::Import(i) => i.busy || i.checking, Dialog::Url(u) => u.request.is_some(), Dialog::Subscribe(s) => s.busy }
    }

    fn can_cancel(&self) -> bool { !self.busy() || matches!(self.d, Dialog::Url(_)) }

    /// The window asked a running import or subscription to show its result: an error keeps the
    /// dialog with it, done closes it (the caller drops the dialog).
    pub fn failed(&mut self, e: String) {
        match &mut self.d {
            Dialog::Import(i) => { i.busy = false; i.checking = false; i.error = Some(e); }
            Dialog::Url(u) => { if let Some(read) = u.request.take() { read.cancel(); } u.error = Some(e); }
            Dialog::Subscribe(s) => { s.busy = false; s.error = Some(e); }
        }
    }

    /// The text field under the pointer: 0 the address, 1 the name.
    pub fn text_at(&self, x: f32, y: f32) -> Option<u8> {
        if self.busy() || self.drop.as_ref().is_some_and(Drop::is_open) { return None; }
        match self.hit(x, y) { Some(DHit::Url) => Some(0), Some(DHit::Name) => Some(1), _ => None }
    }

    pub fn text_focus(&self) -> Option<u8> {
        match &self.d {
            Dialog::Url(u) if u.request.is_none() => Some(0),
            Dialog::Subscribe(s) if s.focus < 2 && !s.busy => Some(s.focus),
            _ => None,
        }
    }

    pub fn wants_text(&self) -> bool { self.text_focus().is_some() }

    pub fn text_slots(&mut self) -> Vec<(u8, Slot<'_, u8>)> {
        if self.busy() { return vec![]; }
        let at = |h: DHit| self.hits.iter().rev().find(|(k, _)| *k == h).map(|(_, r)| *r).unwrap_or_default();
        let (ur, nr) = (at(DHit::Url), at(DHit::Name));
        match &mut self.d {
            Dialog::Url(u) => vec![(0, Slot { key: 0, field: textin::Field::Framed(&mut u.url), input: &mut u.input, r: ur })],
            Dialog::Subscribe(s) => vec![
                (0, Slot { key: 0, field: textin::Field::Framed(&mut s.url), input: &mut s.url_in, r: ur }),
                (1, Slot { key: 1, field: textin::Field::Framed(&mut s.name), input: &mut s.name_in, r: nr }),
            ],
            Dialog::Import(_) => vec![],
        }
    }

    pub fn text_menu_open(&self) -> bool {
        match &self.d {
            Dialog::Url(u) => u.input.menu_open(),
            Dialog::Subscribe(s) => s.url_in.menu_open() || s.name_in.menu_open(),
            Dialog::Import(_) => false,
        }
    }

    /// Field `k` takes the keyboard (a press on it).
    pub fn focus_text(&mut self, k: u8) {
        self.drop = None;
        if let Dialog::Subscribe(s) = &mut self.d { s.focus = k; }
    }

    pub fn bar_event<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>, event: &mdshared_ui::host::Event) -> bool {
        use mdshared_ui::host::{Button, Event};
        let Dialog::Import(d) = &mut self.d else { return false };
        let out = d.with_bar(|bar, vp, bars| bar.input_event(cx, vp, bars, event));
        if out.over {
            if matches!(event, Event::Press { button: Button::Left, .. }) { self.pressed = None; }
            if self.hover.take().is_some() { cx.request_redraw_all(); }
        }
        out.taken()
    }

    pub fn bar_timer<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>) {
        if let Dialog::Import(d) = &mut self.d {
            let _ = d.with_bar(|bar, vp, bars| bar.on_timer(cx, vp, bars, IMPORT_BAR_TIMER));
        }
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let h = self.hit(x, y);
        let changed = h != self.hover;
        self.hover = h;
        changed
    }

    pub fn cancel_bar(&mut self) -> bool {
        let Dialog::Import(d) = &mut self.d else { return false };
        if !d.bar.cancel() { return false; }
        self.pressed = None;
        self.hover = None;
        true
    }

    pub fn press(&mut self, x: f32, y: f32) -> DAct {
        let h = self.hit(x, y);
        self.pressed = h.clone();
        if let (Some(DHit::Url | DHit::Name), Dialog::Subscribe(s)) = (&h, &mut self.d) { s.focus = if h == Some(DHit::Url) { 0 } else { 1 }; }
        DAct::Redraw
    }

    pub fn release(&mut self, x: f32, y: f32) -> DAct {
        let Some(p) = self.pressed.take() else { return DAct::None };
        if self.hit(x, y).as_ref() != Some(&p) { return DAct::Redraw; }
        let busy = self.busy();
        match p {
            DHit::Cancel if self.can_cancel() => DAct::Close,
            DHit::Ok => self.submit(),
            _ if busy => DAct::Redraw,
            DHit::CheckResults => DAct::CheckImportResults,
            DHit::Row(i) => { if let Dialog::Import(d) = &mut self.d { if let Some(t) = d.picked.get_mut(i) { *t = !*t; } } DAct::Redraw }
            DHit::All => {
                if let Dialog::Import(d) = &mut self.d { d.toggle_all(); }
                DAct::Redraw
            }
            DHit::Keep => { if let Dialog::Import(d) = &mut self.d { d.keep_alerts = !d.keep_alerts; } DAct::Redraw }
            DHit::Swatch(i) => { if let Dialog::Subscribe(s) = &mut self.d { s.color = i; } DAct::Redraw }
            _ => DAct::Redraw,
        }
    }

    fn dropdown_for(&self, hit: &DHit, anchor: Rect) -> Option<Drop<DHit>> {
        let (items, selected) = match (&self.d, hit) {
            (Dialog::Import(d), DHit::Target) => (d.targets.iter().map(|(_, label, dot)| (label.clone(), Some(*dot))).collect(), d.target),
            (Dialog::Subscribe(s), DHit::Interval) => (INTERVALS.iter().map(|label| (label.to_string(), None)).collect(), s.interval),
            _ => return None,
        };
        Some(Drop::new(hit.clone(), anchor, items, selected))
    }

    fn focus_dropdown(&mut self, hit: DHit) {
        self.drop = self.hits.iter().find(|(h, _)| *h == hit)
            .and_then(|(_, r)| self.dropdown_for(&hit, *r));
    }

    pub(super) fn observe_dropdown(&mut self, event: &Event) {
        Drop::observe(&mut self.drop, &mut self.dismissed_drop, event);
    }

    pub(super) fn dropdown_event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, keyed: bool, event: &Event) -> bool {
        if self.busy() { return false; }
        if self.drop.as_ref().is_some_and(|d| calendar_dropdown::leaves(d, event)) {
            self.drop = None;
            cx.request_redraw_all();
        }
        if self.drop.is_none() {
            if let Some((kind, anchor)) = calendar_dropdown::press_point(event)
                .and_then(|(x, y)| self.hits.iter().rev().find(|(_, r)| r.contains(x, y)))
            {
                self.drop = self.dropdown_for(kind, *anchor);
            }
        }
        let (kind, out) = match Drop::route(&mut self.drop, &mut self.dismissed_drop, cx, keyed, event) {
            Some(Route::Input(kind, out)) => (kind, out),
            Some(Route::Traverse(_, back)) => { self.tab(true, back); return true; }
            None => return false,
        };
        if out == InputOutcome::Focus {
            self.pressed = None;
            if let Dialog::Subscribe(s) = &mut self.d { s.focus = 2; }
        }
        if let InputOutcome::Chosen(i) = out {
            match (&mut self.d, kind) {
                (Dialog::Import(d), DHit::Target) => d.target = i,
                (Dialog::Subscribe(s), DHit::Interval) => s.interval = i,
                _ => {}
            }
        }
        out.taken()
    }

    fn submit(&mut self) -> DAct {
        match &mut self.d { Dialog::Import(d) => d.submit(), Dialog::Url(u) => u.submit(), Dialog::Subscribe(s) => s.submit() }
    }

    fn tab(&mut self, from_dropdown: bool, back: bool) {
        match &mut self.d {
            Dialog::Subscribe(s) => {
                s.focus = (s.focus + if back { 2 } else { 1 }) % 3;
                if s.focus == 2 { self.focus_dropdown(DHit::Interval); } else { self.drop = None; }
            }
            Dialog::Import(_) if from_dropdown => self.drop = None,
            Dialog::Import(_) => self.focus_dropdown(DHit::Target),
            Dialog::Url(_) => {}
        }
    }

    /// A key. `repeat`: a held key, which never presses Import or Subscribe a second time.
    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>, repeat: bool) -> DAct {
        let busy = self.busy();
        if *name == KeyName::Escape && !repeat {
            // a field with text keeps its own Escape (it clears); then the dialog closes
            if let Dialog::Subscribe(s) = &mut self.d {
                let f = match s.focus { 0 => Some(&mut s.url), 1 => Some(&mut s.name), _ => None };
                if let Some(f) = f { if !f.is_empty() && !busy { f.field_mut().set_text(""); return DAct::Redraw; } }
            }
            return if self.can_cancel() { DAct::Close } else { DAct::None };
        }
        if *name == KeyName::Enter {
            if repeat || self.opened.elapsed() < super::dialog::SETTLE { return DAct::None; }
            if !busy && matches!(&self.d, Dialog::Import(d) if d.count() == 0 && !d.waiting.is_empty()) { return DAct::CheckImportResults; }
            return self.submit();
        }
        if calendar_dropdown::tab_key(name, mods) && !busy {
            self.tab(self.drop.is_some(), mods.shift);
            return DAct::Redraw;
        }
        match &mut self.d {
            Dialog::Url(u) if !busy => Self::field_key(&mut u.url, &mut u.error, name, mods, typed, repeat),
            Dialog::Subscribe(s) if !busy => {
                let f = match s.focus { 0 => &mut s.url, 1 => &mut s.name, _ => return DAct::Unused };
                Self::field_key(f, &mut s.error, name, mods, typed, repeat)
            }
            Dialog::Import(d) if !busy => match name {
                KeyName::Char(' ') if !repeat => { d.toggle_all(); DAct::Redraw }
                KeyName::Down => { d.scroll_to(d.first + 1); DAct::Redraw }
                KeyName::Up => { d.scroll_to(d.first.saturating_sub(1)); DAct::Redraw }
                KeyName::PageDown => { d.scroll_to(d.first + d.page_rows()); DAct::Redraw }
                KeyName::PageUp => { d.scroll_to(d.first.saturating_sub(d.page_rows())); DAct::Redraw }
                KeyName::Home => { d.scroll_to(0); DAct::Redraw }
                KeyName::End => { d.scroll_to(d.max_first()); DAct::Redraw }
                _ => DAct::Unused,
            },
            _ => DAct::None,
        }
    }

    fn field_key(f: &mut FramedField, error: &mut Option<String>, name: &KeyName, mods: Mods, typed: Option<&str>, repeat: bool) -> DAct {
        match f.key(name, mods, typed, true, repeat) {
            field::Outcome::Unused => DAct::Unused,
            _ => { *error = None; DAct::Redraw }
        }
    }

    /// The wheel over the import's list scrolls it.
    pub fn wheel(&mut self, dy: f32) -> bool {
        let Dialog::Import(d) = &mut self.d else { return false };
        if dy == 0.0 { return false; }
        d.scroll_to(if dy < 0.0 { d.first + 1 } else { d.first.saturating_sub(1) })
    }

    pub fn contains(&self, x: f32, y: f32) -> bool { self.card.contains(x, y) }

    // ---------------- drawing ----------------

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, win: Rect, m: &Metrics, focused: bool) {
        self.hits.clear();
        self.pending = None;
        match &self.d {
            Dialog::Import(_) => self.draw_import(p, pal, win, m),
            Dialog::Url(_) => self.draw_url(p, pal, win, m, focused),
            Dialog::Subscribe(_) => self.draw_subscribe(p, pal, win, m, focused),
        }
        if let Some((dlg, fr)) = self.pending.take() { dlg.finish(p, pal, &fr); }
        if let Some(d) = self.drop.as_mut() { d.draw_menu(p, pal, win); }
    }

    /// The dialog's chrome through the builder: the card (as high as `body_h` and the footer say),
    /// the title and the buttons. Cancel, a calendar import's Check results, then the action in
    /// the accent (an ordinary question: it only adds events or a subscription). A button that
    /// cannot be pressed is drawn dimmed and has no hit.
    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, p: &mut Painter, pal: &Palette, win: Rect, w: f32, body_h: f32, title: &str, ok: &str, ok_on: bool, busy: Option<&str>) -> Rect {
        use super::dialog::Look;
        let label = busy.unwrap_or(ok);
        let close = if matches!(&self.d, Dialog::Import(d) if d.result.is_some()) { "Dismiss remaining" } else { "Cancel" };
        let check = matches!(&self.d, Dialog::Import(d) if !d.waiting.is_empty());
        let dlg = built(title, w.min(win.w - 32.0), body_h, close, check, label);
        let mut hits = vec![DHit::Cancel];
        if check { hits.push(DHit::CheckResults); }
        hits.push(DHit::Ok);
        let at = |h: &Option<DHit>| h.as_ref().and_then(|h| hits.iter().position(|x| x == h));
        let can_cancel = self.can_cancel();
        let off = |h: &DHit| match h { DHit::Cancel => !can_cancel, DHit::Ok => busy.is_some() || !ok_on, _ => busy.is_some() };
        let disabled = hits.iter().enumerate().fold(0u32, |m, (i, h)| m | u32::from(off(h)) << i);
        let look = Look { disabled, hover: at(&self.hover), pressed: at(&self.pressed), focus: None };
        let (fr, _) = dlg.frame(p, pal, win, super::metrics::Metrics::DEFAULT.text, look, 1.0, super::kit::key("cal-dialog"));
        self.card = fr.card;
        self.hits.push((DHit::Card, fr.card));
        for (h, r) in hits.iter().zip(&fr.buttons) {
            if !off(h) { self.hits.push((h.clone(), *r)); }
        }
        let card = fr.card;
        self.pending = Some((dlg, fr));
        card
    }

    fn label(p: &mut Painter, pal: &Palette, x: f32, y: f32, w: f32, text: &str) {
        p.text(Face::Semibold, tk::TEXT_SMALL, x, y, text, pal.muted, w);
    }

    fn dropdown(&mut self, p: &mut Painter, pal: &Palette, r: Rect, text: &str, dot: Option<Rgb>, hit: DHit) {
        let active = self.drop.as_mut().filter(|d| d.kind == hit);
        let focused = active.is_some();
        let mut hot = self.hover.as_ref() == Some(&hit);
        if let Some(active) = active {
            active.set_anchor(r);
            hot |= active.is_open();
        }
        calendar_dropdown::draw_field(p, pal, r, text, dot, hot, focused);
        self.hits.push((hit, r));
    }

    /// A refusal or failure, in at most two lines under the form.
    fn error_line(p: &mut Painter, pal: &Palette, x: f32, y: f32, w: f32, e: &str, m: &Metrics) {
        let ink = tk::danger_ink(pal);
        for (i, l) in wrap(p, m.text_small, e, w).iter().take(2).enumerate() { p.text(Face::Ui, m.text_small, x, y + i as f32 * 17.0, l, ink, w); }
    }

    const WARNING_H: f32 = 60.0;

    fn address_warning(p: &mut Painter, pal: &Palette, x: f32, y: f32, w: f32, warning: &str, m: &Metrics) {
        let wr = Rect::new(x, y + 8.0, w, Self::WARNING_H - 8.0);
        let fill = tk::warn_fill(pal.dark);
        p.frame(wr, tk::RADIUS_CARD, fill, mix(pal.warn, fill, 0.45));
        p.icon(icons::WARN, 16.0, wr.x + 18.0, wr.y + 17.0, pal.warn);
        for (i, line) in wrap(p, m.text_small, warning, wr.w - 46.0).iter().take(2).enumerate() {
            p.text(Face::Ui, m.text_small, wr.x + 34.0, wr.y + 17.0 + i as f32 * 17.0, line, pal.text, wr.w - 42.0);
        }
    }

    fn draw_url(&mut self, p: &mut Painter, pal: &Palette, win: Rect, m: &Metrics, focused: bool) {
        let Dialog::Url(u) = &self.d else { return };
        let warning = crate::cal_extra::url_warning(u.url.text());
        let warn_h = if warning.is_empty() { 0.0 } else { Self::WARNING_H };
        let error_h = if u.error.is_some() { 42.0 } else { 0.0 };
        let busy_now = u.request.is_some();
        let ready = u.ready();
        let card = self.card(p, pal, win, SUB_W, 74.0 + ROW + warn_h + error_h + 20.0, "Import from URL", "Review events", ready, busy_now.then_some("Reading calendar\u{2026}"));
        let x = card.x + overlay::DIALOG_PAD;
        let w = card.w - 2.0 * overlay::DIALOG_PAD;
        Self::label(p, pal, x, card.y + 62.0, w, "Web address");
        let ur = Rect::new(x, card.y + 74.0, w, ROW);
        let Dialog::Url(u) = &mut self.d else { return };
        let busy = u.request.is_some();
        crate::ui::fieldstyle::draw_framed(p, pal, ur, &mut u.url, field::Look { focused: !busy, ..Default::default() }, crate::ui::caret::on(focused && !busy, ur));
        if !warning.is_empty() { Self::address_warning(p, pal, x, ur.bottom(), w, warning, m); }
        if let Some(e) = &u.error { Self::error_line(p, pal, x, ur.bottom() + warn_h + 16.0, w, e, m); }
        self.hits.push((DHit::Url, ur));
    }

    fn draw_import(&mut self, p: &mut Painter, pal: &Palette, win: Rect, m: &Metrics) {
        let Dialog::Import(d) = &self.d else { return };
        let page_rows = d.page_rows();
        let shown = d.visible.len().clamp(1, page_rows);
        let row_h = if d.result.is_some() { 72.0 } else { ROW };
        let list_h = shown as f32 * row_h + 2.0;
        let alerts = !d.alerts.is_empty();
        let warn_h = if d.preview_limited && !d.retrying() { Self::WARNING_H } else { 0.0 };
        let body_h = 76.0 + list_h + warn_h + 18.0 + 18.0 + ROW + if alerts { 18.0 + 28.0 + 18.0 } else { 0.0 } + if d.error.is_some() { 42.0 } else { 0.0 } + 20.0;
        // with no calendar to import into the button still answers, and says why it cannot
        let (ok_label, ok_on) = (d.ok_label(), d.count() > 0);
        let busy_label = if d.checking { Some("Checking results\u{2026}") } else { (d.busy || d.checking).then_some("Importing\u{2026}") };
        let card = self.card(p, pal, win, IMPORT_W, body_h, "Import calendar", &ok_label, ok_on, busy_label);
        let Dialog::Import(d) = &mut self.d else { return };
        let x = card.x + overlay::DIALOG_PAD;
        let w = card.w - 2.0 * overlay::DIALOG_PAD;
        let n = d.visible.len();
        let sub = d.result.clone().unwrap_or_else(|| format!("{} in {}", if n == 1 { "1 event".to_string() } else { format!("{n} events") }, d.file));
        let selectable = n - d.waiting.len();
        let all_label = if d.count() == selectable { "Deselect all" } else { "Select all" };
        let aw = if selectable > 0 { p.measure(Face::Ui, tk::TEXT, all_label) + 12.0 } else { 0.0 };
        p.text(Face::Ui, tk::TEXT, x, card.y + 62.0, &sub, pal.muted, w - aw - 12.0);
        let ar = Rect::new(card.right() - overlay::DIALOG_PAD - aw, card.y + 50.0, aw, 24.0);
        let mut hits = Vec::new();
        if selectable > 0 {
            if self.hover == Some(DHit::All) { p.rbox(ar, tk::RADIUS_SM, pal.hover); }
            p.text(Face::Ui, tk::TEXT, ar.x + 6.0, ar.cy(), all_label, pal.accent, aw);
            hits.push((DHit::All, ar));
        }
        // the events, each with its tick
        if warn_h > 0.0 {
            Self::address_warning(p, pal, x, card.y + 74.0, w,
                "Some occurrences are not shown in the calendar preview. You can still import these events.", m);
        }
        let lr = Rect::new(x, card.y + 76.0 + warn_h, w, list_h);
        d.list = lr;
        let bar = d.scrollbar();
        p.frame(lr, tk::RADIUS_CARD, pal.field, pal.line);
        let first = d.first;
        let busy = d.busy || d.checking;
        for (offset, &k) in d.visible.iter().skip(first).take(page_rows).enumerate() {
            let (title, when) = &d.rows[k];
            let row = Rect::new(lr.x + 1.0, lr.y + 1.0 + offset as f32 * row_h, lr.w - bar.map_or(2.0, |(track, _)| track.w), row_h);
            if offset > 0 { p.fill(Rect::new(row.x + 10.0, row.y, row.w - 20.0, 1.0), pal.line); }
            if self.hover == Some(DHit::Row(k)) && !busy { p.rbox(row, tk::RADIUS, pal.hover); }
            let tick = checkbox::rect(p, Rect::new(row.x + 10.0, row.y + 2.0, 22.0, ROW - 4.0), "");
            let waiting = d.waiting.contains_key(&k);
            checkbox::draw(p, pal, tick, "", if d.picked[k] { State::Checked } else { State::Unchecked }, ChoiceLook { disabled: waiting, ..Default::default() });
            let ww = p.measure(Face::Ui, tk::TEXT_SMALL, when);
            let y = row.y + ROW / 2.0;
            p.text(Face::Ui, tk::TEXT, row.x + 40.0, y, title, pal.text, row.w - 60.0 - ww);
            p.text_right(Face::Ui, tk::TEXT_SMALL, row.right() - 12.0, y, when, pal.muted);
            if let Some(reason) = d.failures.get(&k) {
                Self::error_line(p, pal, row.x + 40.0, y + 18.0, row.w - 56.0, &reason.message, m);
            }
            if !waiting { hits.push((DHit::Row(k), row)); }
        }
        if let Some((track, thumb)) = bar {
            scroll::draw_scrollbar(p, pal, track, thumb, d.bar.active().0);
        }
        self.hits.extend(hits);
        let mut y = lr.bottom() + 18.0;
        Self::label(p, pal, x, y, w, "Import to calendar");
        y += 12.0;
        let Dialog::Import(d) = &self.d else { return };
        let (name, color) = d.targets.get(d.target).map(|t| (t.1.clone(), Some(t.2))).unwrap_or_else(|| ("No calendar".into(), None));
        let (alerts_text, keep, error) = (d.alerts.clone(), d.keep_alerts, d.error.clone());
        self.dropdown(p, pal, Rect::new(x, y, w.min(300.0), ROW), &name, color, DHit::Target);
        y += ROW;
        if alerts {
            y += 18.0;
            let rr = checkbox::rect(p, Rect::new(x - 4.0, y, w, 28.0), "Keep the reminders in the file");
            checkbox::draw(p, pal, rr, "Keep the reminders in the file", if keep { State::Checked } else { State::Unchecked }, ChoiceLook { hovered: self.hover == Some(DHit::Keep), ..Default::default() });
            self.hits.push((DHit::Keep, rr));
            y += 28.0;
            p.text(Face::Ui, m.text_small, x + 28.0, y + 6.0, &alerts_text, pal.muted, w - 28.0);
            y += 18.0;
        }
        if let Some(e) = &error { Self::error_line(p, pal, x, y + 16.0, w, e, m); }
    }

    fn draw_subscribe(&mut self, p: &mut Painter, pal: &Palette, win: Rect, m: &Metrics, focused: bool) {
        let Dialog::Subscribe(s) = &self.d else { return };
        let warn = crate::cal_extra::url_warning(s.url.text());
        let warn_h = if warn.is_empty() { 0.0 } else { Self::WARNING_H };
        let body_h = 92.0 + 18.0 + ROW + warn_h + 16.0 + 18.0 + ROW + 16.0 + 18.0 + 28.0 + 16.0 + 18.0 + ROW + if s.error.is_some() { 42.0 } else { 0.0 } + 20.0;
        let edit = !s.id.is_empty();
        let (ready, busy_now) = (s.ready(), s.busy);
        let ok = if edit { "Save" } else { "Subscribe" };
        let card = self.card(p, pal, win, SUB_W, body_h, if edit { "Edit subscription" } else { "Subscribe to a calendar" }, ok, ready, busy_now.then_some(if edit { "Saving\u{2026}" } else { "Subscribing\u{2026}" }));
        let x = card.x + overlay::DIALOG_PAD;
        let w = card.w - 2.0 * overlay::DIALOG_PAD;
        p.text(Face::Ui, tk::TEXT, x, card.y + 62.0, "Its events show in a calendar of their own and follow the web calendar.", pal.muted, w);
        let mut y = card.y + 92.0;
        Self::label(p, pal, x, y, w, "Web address");
        y += 12.0;
        let ur = Rect::new(x, y, w, ROW);
        let Dialog::Subscribe(s) = &mut self.d else { return };
        let busy = s.busy;
        let on = focused && s.focus == 0 && !busy;
        crate::ui::fieldstyle::draw_framed(p, pal, ur, &mut s.url, field::Look { focused: on, ..Default::default() }, crate::ui::caret::on(on, ur));
        y += ROW;
        if !warn.is_empty() {
            Self::address_warning(p, pal, x, y, w, warn, m);
            y += warn_h;
        }
        y += 16.0;
        Self::label(p, pal, x, y, w, "Name");
        y += 12.0;
        let nr = Rect::new(x, y, w, ROW);
        let on = focused && s.focus == 1 && !busy;
        crate::ui::fieldstyle::draw_framed(p, pal, nr, &mut s.name, field::Look { focused: on, ..Default::default() }, crate::ui::caret::on(on, nr));
        let (color, interval, error) = (s.color, s.interval, s.error.clone());
        self.hits.push((DHit::Url, ur));
        self.hits.push((DHit::Name, nr));
        y += ROW + 16.0;
        Self::label(p, pal, x, y, w, "Colour");
        y += 12.0;
        for (i, (name, hex)) in super::calendar_page::EVENT_COLORS.iter().enumerate() {
            let r = Rect::new(x + i as f32 * 32.0, y, 28.0, 28.0);
            let c = swatch(hex);
            if i == color { p.rbox(r, tk::RADIUS_PILL, mix(pal.popup, pal.text, 0.55)); p.rbox(r.inset(2.0), r.inset(2.0).h / 2.0, pal.popup); }
            else if self.hover == Some(DHit::Swatch(i)) { p.rbox(r, tk::RADIUS_PILL, pal.hover); }
            p.rbox(r.inset(5.0), tk::RADIUS_TILE, c);
            let _ = name;
            self.hits.push((DHit::Swatch(i), r));
        }
        y += 28.0 + 16.0;
        Self::label(p, pal, x, y, w, "Refresh");
        y += 12.0;
        self.dropdown(p, pal, Rect::new(x, y, 220.0, ROW), INTERVALS[interval.min(4)], None, DHit::Interval);
        y += ROW;
        if let Some(e) = &error { Self::error_line(p, pal, x, y + 16.0, w, e, m); }
    }

    /// What the automation's `cal dialog` reads.
    pub fn state_json(&self) -> Value {
        match &self.d {
            Dialog::Import(d) => serde_json::json!({"kind": "import", "file": d.file, "events": d.rows.len(), "picked": d.count(), "target": d.targets.get(d.target).map(|t| t.1.clone()),
                "alerts": d.alerts, "keep_alerts": d.keep_alerts, "busy": d.busy || d.checking, "error": d.error, "first": d.first, "waiting": d.waiting.len(),
                "destination_menu": self.drop.as_ref().is_some_and(Drop::is_open)}),
            Dialog::Url(u) => serde_json::json!({"kind": "import-url", "warning": crate::cal_extra::url_warning(u.url.text()), "busy": u.request.is_some(), "error": u.error}),
            Dialog::Subscribe(s) => serde_json::json!({"kind": "subscribe", "id": s.id, "url": s.url.text(), "name": s.name.text(), "color": super::calendar_page::EVENT_COLORS[s.color.min(7)].1,
                "interval": crate::cal_extra::SUB_INTERVALS[s.interval.min(4)], "warning": crate::cal_extra::url_warning(s.url.text()), "busy": s.busy, "error": s.error}),
        }
    }

    /// The automation's typing into the subscription's fields (`cal sub url|name TEXT`).
    pub fn set_field(&mut self, which: &str, text: &str) -> bool {
        if self.busy() { return false; }
        let (f, e) = match (&mut self.d, which) {
            (Dialog::Url(u), "url") => (&mut u.url, &mut u.error),
            (Dialog::Subscribe(s), "url") => (&mut s.url, &mut s.error),
            (Dialog::Subscribe(s), "name") => (&mut s.name, &mut s.error),
            _ => return false,
        };
        f.field_mut().set_text(text);
        *e = None;
        true
    }

    /// The automation's "press OK".
    pub fn press_ok(&mut self) -> DAct { self.submit() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn url_import_checks_the_address_and_requests_a_single_fetch() {
        let mut g = Dlg::new(Dialog::Url(UrlDlg::new()));
        assert_eq!(g.text_focus(), Some(0));
        assert_eq!(g.press_ok(), DAct::None);
        assert!(g.set_field("url", "http://localhost/team.ics"));
        assert_eq!(g.press_ok(), DAct::Redraw);
        assert!(g.state_json()["error"].as_str().unwrap().contains("local network"));
        assert!(g.set_field("url", "webcal://example.com/team.ics"));
        assert_eq!(g.press_ok(), DAct::FetchUrl("https://example.com/team.ics".into()));
        if let Dialog::Url(u) = &mut g.d { u.request = Some(Arc::new(crate::cal_extra::FeedRead::new(crate::cal_extra::FEED_TIMEOUT))); }
        assert_eq!(g.press_ok(), DAct::None);
        g.failed("Calendar not found (HTTP 404).".into());
        assert_eq!(g.text_focus(), Some(0));
        assert!(g.set_field("url", "http://example.com/team.ics"));
        assert!(g.state_json()["warning"].as_str().unwrap().contains("not encrypted"));
        assert_eq!(g.press_ok(), DAct::FetchUrl("http://example.com/team.ics".into()));
    }

    #[test]
    fn escape_and_cancel_close_a_busy_url_dialog_and_stop_the_read() {
        use crate::cal_extra::{FeedRead, FEED_TIMEOUT};
        for mouse in [true, false] {
            let mut g = Dlg::new(Dialog::Url(UrlDlg::new()));
            let read = Arc::new(FeedRead::new(FEED_TIMEOUT));
            if let Dialog::Url(u) = &mut g.d { u.request = Some(read.clone()); }
            g.hits.push((DHit::Cancel, Rect::new(1.0, 1.0, 20.0, 20.0)));
            let action = if mouse { g.press(5.0, 5.0); g.release(5.0, 5.0) }
                else { g.key(&KeyName::Escape, Mods::default(), None, false) };
            assert_eq!(action, DAct::Close);
            drop(g);
            assert!(read.checkpoint().is_err());
        }
    }

    #[test]
    fn import_preview_warns_about_limited_series_and_keeps_all_events_selected() {
        let event = serde_json::json!({"id":"frequency", "start":"2040-05-01T00:00:00", "duration":"PT1M",
            "recurrenceRule":{"frequency":"minutely"}});
        let dlg = ImportDlg::new("fixture.ics", vec![event; 20], Vec::new(), &DateFmt::default());
        assert!(dlg.preview_limited);
        assert_eq!(dlg.count(), 20);
        assert_eq!(dlg.visible.len(), 20);
    }

    #[test]
    fn preview_converts_timed_events_to_the_grid_clock_and_leaves_all_day_dates() {
        let f = DateFmt::default();
        let start = "2026-12-03T23:00:00";
        let wall = crate::recurrence::parse_local(start).unwrap();
        for zone in ["Pacific/Kiritimati", "America/New_York"] {
            let local = crate::recurrence::zone_to_local(wall, Some(zone));
            assert_eq!(event_when(&json!({"start":start, "timeZone":zone}), &f), format!("{} {}", f.day(local.date()), f.time(local)));
            assert_eq!(event_when(&json!({"start":start, "timeZone":zone, "showWithoutTime":true}), &f), f.day(wall.date()));
        }
    }

    #[test]
    fn partial_results_offer_only_the_refused_events_on_retry() {
        let mut d = import();
        let refused = |i| (i, crate::cal_extra::ImportFailure { message: "Could not link: refused".into(), unconfirmed: false });
        d.retain_failures(&[0, 1], "c1", crate::cal_extra::Imported { created: 1, failed: vec![refused(1)], ..Default::default() }, Instant::now());
        assert_eq!(d.visible, [1]);
        assert_eq!(d.failures[&1].message, "Could not link: refused");
        assert_eq!(d.ok_label(), "Retry 1 event");
        assert_eq!(d.submit(), DAct::Import { target: "c1".into(), keep_alerts: true, picked: vec![1] });
    }

    #[test]
    fn selective_retries_keep_unsubmitted_failures_and_close_after_the_last_success() {
        let mut d = import();
        let failure = |i, message: &str| (i, crate::cal_extra::ImportFailure { message: message.into(), unconfirmed: false });
        assert!(d.retain_failures(&[0, 1], "c1", crate::cal_extra::Imported { failed: vec![failure(0, "A"), failure(1, "B")], ..Default::default() }, Instant::now()));
        d.picked[1] = false;
        assert!(d.retain_failures(&[0], "c1", crate::cal_extra::Imported { failed: vec![failure(0, "A again")], ..Default::default() }, Instant::now()));
        assert_eq!(d.failures[&0].message, "A again");
        assert_eq!(d.failures[&1].message, "B");
        assert!(d.retain_failures(&[0], "c1", crate::cal_extra::Imported { created: 1, ..Default::default() }, Instant::now()));
        assert_eq!(d.visible, [1]);
        assert_eq!(d.submit(), DAct::None, "B remains unchecked until chosen");
        d.toggle_all();
        assert_eq!(d.submit(), DAct::Import { target: "c1".into(), keep_alerts: true, picked: vec![1] });
        assert!(!d.retain_failures(&[1], "c1", crate::cal_extra::Imported { created: 1, ..Default::default() }, Instant::now()));
    }

    #[test]
    fn a_waiting_row_cannot_be_selected_for_retry_even_when_the_uid_is_still_missing() {
        let mut d = import();
        let waiting = crate::cal_extra::ImportFailure { message: "Waiting for result".into(), unconfirmed: true };
        let refused = crate::cal_extra::ImportFailure { message: "Refused".into(), unconfirmed: false };
        assert!(d.retain_failures(&[0, 1], "original", crate::cal_extra::Imported { failed: vec![(0, waiting), (1, refused)], ..Default::default() }, Instant::now()));
        assert_eq!(d.pending_results(None)[0].target, "original");
        assert_eq!(d.pending_results(None)[0].uid, "offsite");
        d.toggle_all();
        d.toggle_all();
        assert_eq!(d.submit(), DAct::Import { target: "c1".into(), keep_alerts: true, picked: vec![1] });
        assert!(d.retain_failures(&[1], "c1", crate::cal_extra::Imported { created: 1, ..Default::default() }, Instant::now()));
        let pending = d.pending_results(None);
        assert!(d.finish_check(&pending, &[], Instant::now()));
        assert_eq!(d.submit(), DAct::None);
        let mut dlg = Dlg::new(Dialog::Import(d));
        dlg.opened = std::time::Instant::now().checked_sub(crate::ui::dialog::SETTLE).unwrap();
        assert_eq!(dlg.key(&KeyName::Enter, Mods::default(), None, false), DAct::CheckImportResults);
        let Dialog::Import(d) = &mut dlg.d else { unreachable!() };
        assert!(!d.finish_check(&pending, &[0], Instant::now()));
    }

    #[test]
    fn the_automatic_check_only_releases_missing_rows_after_the_grace_period() {
        let mut d = import();
        let now = Instant::now();
        let due = now + IMPORT_RESULT_GRACE;
        let failure = crate::cal_extra::ImportFailure { message: "Waiting for result".into(), unconfirmed: true };
        d.retain_failures(&[0], "c1", crate::cal_extra::Imported { failed: vec![(0, failure)], ..Default::default() }, now);
        assert_eq!(d.next_result_check(), Some(due));
        assert!(d.pending_results(Some(due - Duration::from_millis(1))).is_empty());
        let pending = d.pending_results(Some(due));
        assert_eq!(pending.len(), 1);
        assert!(d.finish_check(&pending, &[], due));
        assert_eq!(d.next_result_check(), None);
        assert_eq!(d.failures[&0].message, "Not created");
        assert_eq!(d.submit(), DAct::Import { target: "c1".into(), keep_alerts: true, picked: vec![0] });
    }

    #[test]
    fn a_large_review_list_pages_and_drags_to_its_last_row() {
        let d = ImportDlg::new("large.ics", vec![json!({"title":"Event"}); 20_000], vec![], &DateFmt::default());
        let mut g = Dlg::new(Dialog::Import(d));
        let first = |g: &Dlg| g.state_json()["first"].as_u64().unwrap();
        for (key, expected) in [(KeyName::PageDown, 6), (KeyName::PageDown, 12), (KeyName::PageUp, 6), (KeyName::End, 19_994), (KeyName::Home, 0)] {
            assert_eq!(g.key(&key, Mods::default(), None, false), DAct::Redraw);
            assert_eq!(first(&g), expected);
        }
        let mut bmp = mdshared_text::Bitmap::new(1200, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let colours = super::super::metrics::Colours::new(false);
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let win = Rect::new(0.0, 0.0, 1200.0, 800.0);
        g.draw(&mut painter, &colours.pal, win, &Metrics::DEFAULT, false);
        let Dialog::Import(state) = &mut g.d else { unreachable!() };
        let (track, thumb) = state.scrollbar().unwrap();
        let now = Instant::now();
        assert!(state.with_bar(|bar, vp, bars| bar.press(vp, bars, thumb.cx(), track.bottom() - 1.0, now)).scrolled);
        assert_eq!(state.first, 6, "a track press pages once");
        assert!(state.with_bar(|bar, vp, bars| bar.tick(vp, bars, now + scroll::REPEAT_DELAY)).scrolled);
        assert_eq!(state.first, 12, "a held track repeats the page");
        state.bar.cancel();
        state.scroll_to(0);
        assert!(state.with_bar(|bar, vp, bars| bar.press(vp, bars, thumb.cx(), thumb.cy(), now)).taken());
        assert!(state.bar.cancel());
        assert!(!state.with_bar(|bar, vp, bars| bar.pointer_move(vp, bars, thumb.cx(), track.bottom())).scrolled);
        assert_eq!(state.first, 0, "movement after focus or capture loss does not drag the thumb");
        assert!(state.with_bar(|bar, vp, bars| bar.press(vp, bars, thumb.cx(), thumb.cy(), now)).taken());
        assert!(state.with_bar(|bar, vp, bars| bar.pointer_move(vp, bars, thumb.cx(), track.bottom())).scrolled);
        assert!(state.with_bar(|bar, _, bars| bar.release(bars, thumb.cx(), track.bottom())).taken());
        assert_eq!(state.first, 19_994);
        assert!(state.bar.held().is_none());
        g.draw(&mut painter, &colours.pal, win, &Metrics::DEFAULT, false);
        assert!(g.hits.iter().any(|(h, _)| *h == DHit::Row(19_999)));
    }

    /// The subscription dialog's address and name undo and redo as every one-line field does.
    #[test]
    fn the_subscription_fields_have_undo() {
        let d = SubDlg::new("", "webcal://example.com/a.ics", "Team", None, 60);
        assert!(d.url.field().has_undo() && d.name.field().has_undo());
    }

    fn import() -> ImportDlg {
        let evs = vec![json!({"title": "Offsite", "uid": "offsite", "start": "2026-12-03T00:00:00", "showWithoutTime": true}),
            json!({"title": "Review", "start": "2026-12-04T10:00:00", "alerts": {"a": {"trigger": {"offset": "-PT15M"}}}})];
        ImportDlg::new("team.ics", evs, vec![("c1".into(), "Work".into(), [1, 2, 3])], &DateFmt::default())
    }

    #[test]
    fn an_import_takes_every_event_and_keeps_the_files_reminders_by_default() {
        let mut d = import();
        assert_eq!(d.alerts, "1 event in this file has its own reminders.");
        assert_eq!(d.submit(), DAct::Import { target: "c1".into(), keep_alerts: true, picked: vec![0, 1] });
        d.picked[0] = false;
        d.keep_alerts = false;
        assert_eq!(d.submit(), DAct::Import { target: "c1".into(), keep_alerts: false, picked: vec![1] });
        assert_eq!(d.ok_label(), "Import 1 event");
        d.picked[1] = false;
        assert_eq!(d.submit(), DAct::None, "nothing ticked: nothing to import");
    }

    #[test]
    fn a_held_enter_never_imports_twice() {
        let mut g = Dlg::new(Dialog::Import(import()));
        // a plain question takes no Enter until it has settled
        assert_eq!(g.key(&KeyName::Enter, Mods::default(), None, false), DAct::None);
        g.opened = std::time::Instant::now().checked_sub(crate::ui::dialog::SETTLE).unwrap();
        assert!(matches!(g.key(&KeyName::Enter, Mods::default(), None, false), DAct::Import { .. }));
        assert_eq!(g.key(&KeyName::Enter, Mods::default(), None, true), DAct::None);
    }

    #[test]
    fn a_subscription_refuses_a_local_address_and_takes_plain_http_with_its_warning() {
        let mut s = SubDlg::new("", "", "", None, 60);
        assert_eq!(s.submit(), DAct::None, "no address, no name: not ready");
        s.url.field_mut().set_text("webcal://127.0.0.1:8080/cal.ics");
        s.name.field_mut().set_text("Mine");
        assert_eq!(s.submit(), DAct::Redraw);
        assert!(s.error.is_some(), "a local address is refused before anything is sent");
        s.url.field_mut().set_text("http://calendar.example.com/team.ics");
        assert!(!crate::cal_extra::url_warning(s.url.text()).is_empty(), "plain http shows the warning");
        assert_eq!(s.submit(), DAct::Subscribe { id: String::new(), url: "http://calendar.example.com/team.ics".into(), name: "Mine".into(), color: "#3b82f6".into(), interval: 60 });
        assert!(s.error.is_none());
    }

    #[test]
    fn an_edit_starts_from_the_subscription() {
        let s = SubDlg::new("s1", "https://x.example/c.ics", "Rail", Some("#22C55E"), 360);
        assert_eq!((s.color, s.interval, s.focus), (1, 3, 1));
    }
}
