//! The notification centre behind the rail's bell (mockup shell-notification-centre.html,
//! Bulwark components/notifications/notification-center.tsx): a card standing beside the rail with
//! the recent notifications, newest first, grouped by day, filterable (All / Mail / Calendar /
//! System), with an unread mark per entry, "Mark all read", "Clear all", a Do not disturb switch and
//! the way to the notification settings.
//!
//! The list is `notices::Center` (kept on this computer): new mail, reminders and
//! the server's warnings and errors put entries there (`app::record_new_mail`,
//! `deliver_reminders`, `notices::record_kind`). The bell's dot is "any entry unread".

use crate::ui::tokens as tk;
use super::*;
use crate::ui::press::Pressed;
use crate::notify;
use crate::notices::{self, Entry, Kind, Level};
use mdshared_ui::menu::Item as MItem;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CHit {
    Filter(usize),
    MarkAll,
    More,
    Item(String),
    Dismiss(String),
    Dnd,
    Settings,
}

/// The open centre.
pub(super) struct Centre {
    filter: usize,
    scroll: f32,
    bar: crate::ui::kit::scroll::Scroll,
    hits: Vec<(CHit, Rect)>,
    hover: Option<CHit>,
    /// The control a press is on, until the release.
    press: crate::ui::press::Press<CHit>,
    /// The entry the keyboard is on (Tab, arrows; Enter or Space presses it).
    kfocus: Option<CHit>,
    rect: Rect,
    list: Rect,
    content_h: f32,
}

impl Centre {
    fn new() -> Self {
        Self {
            filter: 0, scroll: 0.0, bar: kit::scroll::Scroll::new("centre-bar"),
            hits: vec![], hover: None, press: Default::default(), kfocus: None,
            rect: Rect::default(), list: Rect::default(), content_h: 0.0,
        }
    }

    fn scroll_extent(&self) -> crate::ui::kit::scroll::Extent {
        crate::ui::kit::scroll::Extent::vertical(self.list, self.content_h, self.scroll)
    }

    fn scroll_to(&mut self, offset: f64) {
        self.scroll = offset as f32;
        self.hover = None;
    }
}

/// The centre's menu (its "..." button).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CAct { MarkAll, Clear }

const LABELS: [&str; 4] = ["All", "Mail", "Calendar", "System"];
const W: f32 = 400.0;
const HEAD_H: f32 = 52.0;
const FOOT_H: f32 = 44.0;

/// The kind an index of [`LABELS`] filters (None: all).
fn kind_of(filter: usize) -> Option<Kind> {
    match filter { 1 => Some(Kind::Mail), 2 => Some(Kind::Calendar), 3 => Some(Kind::System), _ => None }
}

/// "Today", "Yesterday", or the day ("Tue 24 Nov") of an entry's time (unix ms) as of `now`.
pub(super) fn day_label(now: chrono::DateTime<chrono::Local>, t: i64) -> String {
    use chrono::TimeZone;
    let Some(at) = chrono::Local.timestamp_millis_opt(t).single() else { return String::new() };
    let days = (now.date_naive() - at.date_naive()).num_days();
    match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => crate::cal_fmt::DateFmt::current().day(at.date_naive()),
    }
}

/// The time at the right of an entry: the clock today, the weekday within a week, else the date.
pub(super) fn time_label(now: chrono::DateTime<chrono::Local>, t: i64) -> String {
    use chrono::TimeZone;
    let Some(at) = chrono::Local.timestamp_millis_opt(t).single() else { return String::new() };
    let days = (now.date_naive() - at.date_naive()).num_days();
    match days {
        0 => crate::cal_fmt::DateFmt::current().time(at.naive_local()),
        1..=6 => at.format("%a").to_string(),
        _ => crate::cal_fmt::DateFmt::current().day_month(at.date_naive()),
    }
}

/// The centre's rows: a day heading, then its entries (the entries as they come, newest first).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row { Day(String), Item(Entry) }

pub(super) fn rows(entries: &[Entry], filter: usize, now: chrono::DateTime<chrono::Local>) -> Vec<Row> {
    let mut out = vec![];
    let mut last = String::new();
    for e in entries.iter().filter(|e| kind_of(filter).is_none_or(|k| e.kind == k)) {
        let d = day_label(now, e.time);
        if d != last { last = d.clone(); out.push(Row::Day(d)); }
        out.push(Row::Item(e.clone()));
    }
    out
}

/// `text` broken at spaces into at most `lines` lines of `width`, the last one elided.
fn wrap(p: &mut Painter, face: Face, size: f32, text: &str, width: f32, lines: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(w) = words.next() {
        let try_ = if cur.is_empty() { w.to_string() } else { format!("{cur} {w}") };
        if p.measure(face, size, &try_) <= width || cur.is_empty() { cur = try_; }
        else {
            out.push(std::mem::take(&mut cur));
            cur = w.to_string();
            if out.len() + 1 == lines {
                // the last line takes the rest and is elided
                let mut rest = cur.clone();
                for w in words.by_ref() { rest.push(' '); rest.push_str(w); }
                out.push(p.elide(face, size, &rest, width));
                return out;
            }
        }
    }
    if !cur.is_empty() { out.push(p.elide(face, size, &cur, width)); }
    out
}

impl Shell {
    /// The bell's dot: an entry is unread.
    pub(super) fn bell_unread(&self) -> usize {
        notices::center(self.centre_login(), |c| c.entries.iter().filter(|e| !e.read).count())
    }

    fn centre_login(&self) -> &str {
        match &self.session { Session::Live { client, .. } => client.login_key(), _ => "" }
    }

    fn centre_mark_all(&mut self) {
        let ids = notices::center(self.centre_login(), |c| c.entries.iter().filter(|e| !e.read).map(|e| e.id.clone()).collect::<Vec<_>>());
        self.centre_interact(&ids, notices::Interaction::MarkAll);
    }

    fn centre_interact(&mut self, ids: &[String], action: notices::Interaction) {
        let save = !matches!(self.session, Session::Demo { .. });
        if let Err(e) = notices::interact(self.centre_login(), ids, action, save) { self.status = format!("Could not save notifications: {e}").as_error(); }
    }

    /// An entry for the centre from the shell (the demo keeps them in memory only).
    pub(super) fn note_centre(&mut self, login: &str, kind: Kind, level: Level, title: &str, body: &str, target: &str) {
        if matches!(self.session, Session::Demo { .. }) {
            notices::center(self.centre_login(), |c| c.add_kind(kind, level, title, body, target, chrono::Utc::now().timestamp_millis()));
        } else {
            notices::record_kind(login, kind, level, title, body, target);
        }
    }

    /// The mockup's notifications in the demo's centre (once: not when it already has entries).
    pub(super) fn seed_centre(&mut self) {
        let now = chrono::Utc::now().timestamp_millis();
        let min = 60_000i64;
        let day = 24 * 60 * min;
        notices::center(self.centre_login(), |c| {
            if !c.entries.is_empty() { return; }
            // oldest first: `add` puts each in front
            let rows: [(Kind, Level, &str, &str, &str, i64, bool); 5] = [
                (Kind::Mail, Level::Info, "Corin Vale", "Re: Hiring plan, second round", "", now - day - 40 * min, true),
                (Kind::System, Level::Info, "7 files uploaded", "To Projects / Offsite", "", now - day - 20 * min, true),
                (Kind::System, Level::Warning, "Sync paused", "mx.example.org could not be reached for 20 minutes. It is working again.", "", now - day, true),
                (Kind::Mail, Level::Info, "Ada Fernwood", "Q3 planning: draft agenda for Thursday", "", now - 5 * min, false),
                (Kind::Calendar, Level::Info, "Q3 planning in 10 minutes", "Thursday 26 Nov, 09:30 \u{b7} Room 2", "calendar", now - 2 * min, false),
            ];
            for (kind, level, title, body, target, time, read) in rows {
                let id = c.add_kind(kind, level, title, body, target, time);
                if read { c.mark_read(&id); }
            }
        });
    }

    /// The bell: opens the centre, or closes it.
    pub(super) fn centre_toggle(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.ov.centre.is_some() { self.ov.centre = None; return cx.request_redraw_all(); }
        if self.signed_out() || self.ov.modal() { return; }
        self.menu = None;
        self.ov.centre = Some(Centre::new());
        cx.request_redraw_all();
    }

    /// The centre's card in a window of `size`: beside the rail, 14 over the window's foot.
    fn centre_rect(&self, size: (f32, f32)) -> Rect {
        let h = 620.0f32.min(size.1 - self.m.title_h - 14.0 - 8.0).max(240.0);
        Rect::new(60.0, size.1 - 14.0 - h, W.min(size.0 - 68.0), h)
    }

    /// The centre's rectangle as last drawn, for the popups' hit rule (empty until the first frame).
    pub(super) fn centre_rect_now(&self) -> Rect { self.ov.centre.as_ref().map(|c| c.rect).unwrap_or_default() }

    /// What a click on an entry opens.
    fn centre_open(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(e) = notices::center(self.centre_login(), |c| c.entries.iter().find(|e| e.id == id).cloned()) else { return };
        self.centre_interact(&[id.to_string()], notices::Interaction::Read);
        if let Some(r) = notify::parse_mail_context(&e.target) {
            self.ov.centre = None;
            self.go_view(cx, RailItem::Mail);
            self.open_from_toast(cx, r);
        } else if notices::is_calendar_target(&e.target) {
            self.ov.centre = None;
            self.go_view(cx, RailItem::Calendar);
        }
    }

    fn centre_menu(&mut self, cx: &mut Cx<'_, Msg>, at: Rect) {
        let items: Vec<MarkedItem<Pick>> = vec![
            MItem::new(Pick::Centre(CAct::MarkAll), "Mark all read").into(),
            MItem::new(Pick::Centre(CAct::Clear), "Clear all").icon(icons::DELETE).into(),
        ];
        let mut m = Menu::new_marked(items, at.right(), at.bottom(), true).around(at).min_width(170.0);
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
    }

    /// A choice of the centre's menu.
    pub(super) fn centre_act(&mut self, cx: &mut Cx<'_, Msg>, a: CAct) {
        match a {
            CAct::MarkAll => self.centre_mark_all(),
            CAct::Clear => {
                let ids = notices::center(self.centre_login(), |c| c.entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>());
                self.centre_interact(&ids, notices::Interaction::Clear);
            }
        }
        cx.request_redraw_all();
    }

    fn centre_dismiss(&mut self, ids: Vec<String>) {
        self.centre_interact(&ids, notices::Interaction::Dismiss);
    }

    /// What a press (or Enter on the focused entry) does.
    fn centre_hit(&mut self, cx: &mut Cx<'_, Msg>, h: CHit) {
        let Some(c) = self.ov.centre.as_mut() else { return };
        match h {
            CHit::Filter(i) => { c.filter = i; c.scroll = 0.0; c.kfocus = Some(CHit::Filter(i)); }
            CHit::MarkAll => self.centre_mark_all(),
            CHit::More => {
                let r = c.hits.iter().find(|(h, _)| *h == CHit::More).map(|(_, r)| *r).unwrap_or_default();
                self.centre_menu(cx, r);
            }
            CHit::Item(id) => self.centre_open(cx, &id),
            CHit::Dismiss(id) => self.centre_dismiss(vec![id]),
            CHit::Dnd => {
                let on = settings::bool_pref("doNotDisturb", false);
                crate::ui::settings_page::Page::set_do_not_disturb(self.settings_page.as_mut(), !on);
            }
            CHit::Settings => {
                self.ov.centre = None;
                self.go_view(cx, RailItem::Settings);
                if let Some(p) = self.settings_page.as_mut() { p.open_id(crate::settings::page::NOTIFICATIONS); }
                self.settings_server_load();
            }
        }
    }

    /// The tab order of the centre's controls: the head, the filter, the entries, the foot.
    fn centre_order(hits: &[(CHit, Rect)]) -> Vec<CHit> {
        let rank = |h: &CHit| match h { CHit::More => 0, CHit::MarkAll => 1, CHit::Filter(_) => 2, CHit::Item(_) | CHit::Dismiss(_) => 3, CHit::Dnd => 4, CHit::Settings => 5 };
        let mut v: Vec<CHit> = hits.iter().map(|(h, _)| h.clone()).collect();
        v.sort_by_key(|h| rank(h));
        v.dedup();
        v
    }

    /// Tab / Down (or Shift+Tab / Up) to the next control; past the last visible entry the list
    /// scrolls first.
    fn centre_step(c: &mut Centre, back: bool) {
        let order = Self::centre_order(&c.hits);
        if order.is_empty() { return; }
        let at = c.kfocus.as_ref().and_then(|f| order.iter().position(|h| h == f));
        let max = (c.content_h - c.list.h).max(0.0);
        let items: Vec<usize> = order.iter().enumerate().filter(|(_, h)| matches!(h, CHit::Item(_) | CHit::Dismiss(_))).map(|(i, _)| i).collect();
        if let (Some(a), Some(&first), Some(&last)) = (at, items.first(), items.last()) {
            if !back && a == last && c.scroll < max { c.scroll = (c.scroll + 40.0).min(max); return; }
            if back && a == first && c.scroll > 0.0 { c.scroll = (c.scroll - 40.0).max(0.0); return; }
        }
        let n = order.len();
        let i = match at { None => if back { n - 1 } else { 0 }, Some(a) => if back { (a + n - 1) % n } else { (a + 1) % n } };
        c.kfocus = Some(order[i].clone());
    }

    /// The centre's events. True: taken.
    pub(super) fn centre_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.modal_open() || self.cal_modal() { return false; }
        let Some(c) = self.ov.centre.as_mut() else { return false };
        let extent = c.scroll_extent();
        let out = c.bar.event(cx, extent, event, c.rect);
        if let Some(offset) = out.offset { c.scroll_to(offset); }
        if out.taken {
            if c.hover.take().is_some() { cx.request_redraw(c.rect); }
            return true;
        }
        let at = |hits: &[(CHit, Rect)], x: f32, y: f32| hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        match event {
            Event::Key(k) => match k.name {
                Some(KeyName::Escape) => { if !c.press.cancel() { self.ov.centre = None; } }
                Some(KeyName::Char('k' | 'K')) if k.mods.ctrl => { self.ov.centre = None; return false; }
                Some(KeyName::Tab | KeyName::Up | KeyName::Down) if !k.mods.ctrl && !k.mods.alt => {
                    let back = matches!(k.name, Some(KeyName::Up)) || (matches!(k.name, Some(KeyName::Tab)) && k.mods.shift);
                    Self::centre_step(c, back);
                }
                Some(KeyName::Enter | KeyName::Space) if !k.mods.ctrl && !k.mods.alt && c.kfocus.is_some() => {
                    if let Some(h) = c.kfocus.clone().filter(|_| !k.repeat) { self.centre_hit(cx, h); }
                }
                Some(KeyName::Delete) => {
                    if let Some(CHit::Item(id) | CHit::Dismiss(id)) = c.kfocus.clone().filter(|_| !k.repeat) {
                        self.centre_dismiss(vec![id]);
                    }
                }
                // the keys of the rest of the window are not the centre's
                _ => return false,
            },
            Event::PointerLeave => { if c.hover.take().is_some() { cx.request_redraw(c.rect); } return false; }
            Event::PointerMove { x, y } => {
                let h = at(&c.hits, *x, *y);
                if h != c.hover { c.hover = h; cx.request_redraw_all(); }
                return c.rect.contains(*x, *y);
            }
            Event::Press { x, y, button: Button::Left, .. } if !c.rect.contains(*x, *y) => {
                    // a press beside the card closes it (as a menu does) and is not the window's
                    self.ov.centre = None;
                    cx.request_redraw_all();
                    return true;
            }
            // a control acts on release over the one the press was on
            Event::Press { .. } | Event::Release { .. } | Event::PressLost { .. } | Event::Focus(false) => {
                let inside = match event { Event::Press { x, y, .. } | Event::Release { x, y, .. } => c.rect.contains(*x, *y), _ => false };
                let (press, hits) = (&mut c.press, &c.hits);
                match press.event_with(event, |x, y| at(hits, x, y), |h| matches!(h, CHit::Dismiss(_))) {
                    Some(Pressed::Armed(hit)) => { c.hover = Some(hit); c.kfocus = None; }
                    Some(Pressed::Fire(h)) => { self.centre_hit(cx, h); }
                    Some(Pressed::Cancelled) => {}
                    None => return inside,
                }
            }
            Event::Wheel { dy, .. } => {
                if !c.rect.contains(self.pointer.0, self.pointer.1) { return false; }
                c.scroll = (c.scroll - *dy).clamp(0.0, (c.content_h - c.list.h).max(0.0));
            }
            _ => return false,
        }
        cx.request_redraw_all();
        true
    }

    pub(super) fn centre_bar_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        let blocked = self.modal_open() || self.cal_modal() || self.menu.is_some();
        let Some(c) = self.ov.centre.as_mut() else { return };
        if blocked { c.bar.block(cx); return; }
        let extent = c.scroll_extent();
        let out = c.bar.timer(cx, extent, name, c.rect);
        if let Some(offset) = out.offset { c.scroll_to(offset); }
    }

    pub(super) fn draw_centre(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        if self.ov.centre.is_none() { return; }
        let size = cx.size();
        let card = self.centre_rect(size);
        let pal = self.col.pal;
        let m = self.m;
        let dnd = settings::bool_pref("doNotDisturb", false);
        let entries: Vec<_> = notices::center(self.centre_login(), |c| c.entries.iter().cloned().collect());
        let unread = entries.iter().filter(|e| !e.read).count();
        let now = chrono::Local::now();
        let Some(c) = self.ov.centre.as_mut() else { return };
        c.rect = card;
        c.hits.clear();
        let hov = |c: &Centre, h: &CHit| c.hover.as_ref() == Some(h);
        let fill = |p: &mut Painter, c: &Centre, hit: &CHit, rect: Rect, radius: f32| {
            kit::fill(p, kit::key(("centre", hit)), rect, radius, pal.hover, pal.press, kit::Ix::of(hov(c, hit), c.press.is(hit)));
        };
        crate::ui::elevation::mid(p, card, 10.0, pal.dark);
        p.frame(card, tk::RADIUS_CHIP, pal.popup, pal.popup_line);
        // the head: title, the unread count, Mark all read, More
        let px = p.px();
        p.fill(Rect::new(card.x + 1.0, card.y + HEAD_H, card.w - 2.0, px), pal.popup_line);
        p.text(Face::Semibold, tk::TEXT_HEAD, card.x + 16.0, card.y + HEAD_H / 2.0, "Notifications", pal.text, 150.0);
        let more = Rect::new(card.right() - 10.0 - 28.0, card.y + (HEAD_H - 28.0) / 2.0, 28.0, 28.0);
        fill(p, c, &CHit::More, more, m.radius);
        p.icon(icons::MORE, m.icon, more.cx(), more.cy(), pal.muted);
        c.hits.push((CHit::More, more));
        let mw = p.measure(Face::Ui, tk::TEXT, "Mark all read") + 20.0;
        let mark = Rect::new(more.x - 4.0 - mw, more.y, mw, 28.0);
        if unread > 0 {
            fill(p, c, &CHit::MarkAll, mark, m.radius);
            p.text_center(Face::Ui, tk::TEXT, mark, "Mark all read", pal.text);
            c.hits.push((CHit::MarkAll, mark));
        }
        let note = if unread > 0 { format!("{unread} unread") } else { String::new() };
        if !note.is_empty() { p.text_right(Face::Ui, m.text_small, mark.x - 8.0, card.y + HEAD_H / 2.0, &note, pal.muted); }
        // the filter: the mock's neutral segments
        let widths: Vec<f32> = LABELS.iter().map(|l| p.measure(Face::Semibold, tk::TEXT, l) + 28.0).collect();
        let seg = Rect::new(card.x + 10.0, card.y + HEAD_H + 8.0, widths.iter().sum(), tk::BTN_H_SMALL);
        p.frame(seg, tk::RADIUS_CARD, pal.popup, pal.popup_line);
        let mut x = seg.x;
        for (i, l) in LABELS.iter().enumerate() {
            let r = Rect::new(x, seg.y, widths[i], seg.h);
            if i == c.filter { p.rbox(r.inset(1.0), tk::RADIUS, pal.on); } else { fill(p, c, &CHit::Filter(i), r.inset(1.0), tk::RADIUS); }
            p.text_center(if i == c.filter { Face::Semibold } else { Face::Ui }, tk::TEXT, r, l, pal.text);
            c.hits.push((CHit::Filter(i), r));
            x += widths[i];
        }
        // the foot
        let foot = Rect::new(card.x + 1.0, card.bottom() - FOOT_H, card.w - 2.0, FOOT_H - 1.0);
        p.fill(Rect::new(foot.x, foot.y, foot.w, px), pal.popup_line);
        use mdshared_ui::toggle::{TOGGLE_H, TOGGLE_W};
        let dr = dnd_rect(p, foot);
        fill(p, c, &CHit::Dnd, dr, m.radius);
        p.text(Face::Ui, tk::TEXT, dr.x + 10.0, dr.cy(), "Do not disturb", pal.text, dr.w);
        let sw = Rect::new(dr.right() - 10.0 - TOGGLE_W, dr.cy() - TOGGLE_H / 2.0, TOGGLE_W, TOGGLE_H);
        kit::toggle(p, &pal, kit::key("centre-dnd"), sw, dnd, kit::Ix::of(hov(c, &CHit::Dnd), c.press.is(&CHit::Dnd)));
        c.hits.push((CHit::Dnd, dr));
        let sl = "Notification settings";
        let sw_ = p.measure(Face::Ui, tk::TEXT, sl) + 20.0 + 22.0;
        let sr = Rect::new(foot.right() - 9.0 - sw_, foot.y + 8.0, sw_, 28.0);
        fill(p, c, &CHit::Settings, sr, m.radius);
        p.icon(icons::GEAR, 14.0, sr.x + 18.0, sr.cy(), pal.muted);
        p.text(Face::Ui, tk::TEXT, sr.x + 32.0, sr.cy(), sl, pal.text, sr.w - 36.0);
        c.hits.push((CHit::Settings, sr));
        // the list
        let list = Rect::new(card.x + 6.0, seg.bottom() + 6.0, card.w - 12.0, (foot.y - seg.bottom() - 12.0).max(0.0));
        c.list = list;
        let rows = rows(&entries, c.filter, now);
        let text_x = 12.0 + 32.0 + 12.0;
        let text_w = list.w - text_x - 12.0 - kit::scroll::GUTTER;
        // each row's height first
        let mut heights: Vec<(f32, Vec<String>)> = vec![];
        for r in &rows {
            match r {
                Row::Day(_) => heights.push((28.0, vec![])),
                Row::Item(e) => {
                    let lines = wrap(p, Face::Ui, m.text_small, &e.body, text_w, 2);
                    let action = if e.target.is_empty() { 0.0 } else { 0.0 };
                    heights.push((10.0 + 18.0 + if lines.is_empty() { 0.0 } else { 2.0 + lines.len() as f32 * 16.0 } + action + 10.0, lines));
                }
            }
        }
        c.content_h = heights.iter().map(|h| h.0).sum::<f32>() + 8.0;
        c.scroll = c.scroll.clamp(0.0, (c.content_h - list.h).max(0.0));
        let old = p.clip(list);
        if rows.is_empty() {
            let t = Rect::new(list.x, list.cy() - 40.0, list.w, 40.0);
            p.icon(icons::BELL, 28.0, list.cx(), t.y, pal.faint);
            p.text_center(Face::Semibold, m.text, Rect::new(list.x, list.cy() - 4.0, list.w, 22.0), if c.filter == 0 { "You are all caught up" } else { "Nothing here" }, pal.text);
            p.text_center(Face::Ui, m.text_small, Rect::new(list.x, list.cy() + 18.0, list.w, 20.0), "New mail, reminders and warnings show up here.", pal.muted);
        }
        let mut y = list.y + 4.0 - c.scroll;
        for (r, (h, lines)) in rows.iter().zip(&heights) {
            if y + h < list.y || y > list.bottom() { y += h; continue; }
            match r {
                Row::Day(d) => { p.text(Face::Semibold, m.text_label, list.x + 8.0, y + 16.0, d, pal.muted, list.w - 16.0); }
                Row::Item(e) => {
                    let ir = Rect::new(list.x, y, list.w - kit::scroll::GUTTER, *h - 2.0);
                    let id = e.id.clone();
                    let hit = CHit::Item(id.clone());
                    let dismiss = CHit::Dismiss(id);
                    let row_hovered = hov(c, &hit) || hov(c, &dismiss);
                    let show_dismiss = row_hovered || c.kfocus.as_ref() == Some(&dismiss);
                    kit::fill(p, kit::key(("centre-item", &e.id)), ir, m.radius, pal.hover, pal.press, kit::Ix::of(row_hovered, c.press.is(&hit)));
                    if !e.read { p.rbox(Rect::new(ir.x + 3.0, ir.y + 15.0, 6.0, 6.0), tk::RADIUS_XS, pal.accent); }
                    // the tile: an avatar for mail, an icon for the rest
                    let t = Rect::new(ir.x + 12.0, ir.y + 10.0, 32.0, 32.0);
                    match e.kind {
                        Kind::Mail => { super::mlist::draw_tile(p, &self.col, t, &e.title, &initials(&e.title)); }
                        _ => {
                            let (ink, fill, line) = match e.level {
                                Level::Error => (mix(pal.danger, pal.text, 0.2), mix(pal.popup, pal.danger, 0.14), mix(pal.popup, pal.danger, 0.4)),
                                Level::Warning => (pal.warn, pal.warn_bg, mix(pal.warn_bg, pal.warn, 0.4)),
                                Level::Info => (if e.kind == Kind::Calendar { pal.accent } else { pal.muted }, pal.pane, pal.line),
                            };
                            p.frame(t, tk::RADIUS_POPUP, fill, line);
                            p.icon(if e.kind == Kind::Calendar { icons::CALENDAR } else if e.level == Level::Info { icons::INFO } else { icons::SPAM }, 16.0, t.cx(), t.cy(), ink);
                        }
                    }
                    let tx = ir.x + text_x;
                    let when = time_label(now, e.time);
                    let ww = p.measure(Face::Ui, tk::TEXT_CAPTION, &when);
                    let close = Rect::new(ir.right() - 30.0, ir.y + 5.0, 26.0, 26.0);
                    let right = if show_dismiss { close.x - 4.0 } else { ir.right() - 12.0 };
                    p.text_right(Face::Ui, tk::TEXT_CAPTION, right, ir.y + 19.0, &when, pal.muted);
                    p.text(Face::Semibold, m.text, tx, ir.y + 19.0, &e.title, pal.text,
                        (right - tx - ww - 8.0).max(0.0));
                    if show_dismiss {
                        kit::fill(p, kit::key(("centre-dismiss", &e.id)), close, m.radius, pal.on, pal.press, kit::Ix::of(hov(c, &dismiss), c.press.is(&dismiss)));
                        p.icon(icons::CROSS, 13.0, close.cx(), close.cy(), pal.muted);
                    }
                    for (li, l) in lines.iter().enumerate() {
                        p.text(Face::Ui, m.text_small, tx, ir.y + 10.0 + 18.0 + 2.0 + 8.0 + li as f32 * 16.0, l, pal.muted, text_w);
                    }
                    // only the part inside the list takes a press: the foot and the filter are
                    // not under a row that is cut off
                    let (top, bot) = (ir.y.max(list.y), ir.bottom().min(list.bottom()));
                    if bot > top { c.hits.push((hit, Rect::new(ir.x, top, ir.w, bot - top))); }
                    let (top, bot) = (close.y.max(list.y), close.bottom().min(list.bottom()));
                    if bot > top { c.hits.push((dismiss, Rect::new(close.x, top, close.w, bot - top))); }
                }
            }
            y += h;
        }
        p.restore(old);
        c.bar.draw(p, &pal, c.scroll_extent(), false);
        if let Some(r) = c.kfocus.as_ref().and_then(|f| c.hits.iter().find(|(h, _)| h == f).map(|(_, r)| *r)) {
            p.outline(r.inset(1.0), m.radius, pal.accent);
        }
    }
}

fn dnd_rect(p: &mut Painter, foot: Rect) -> Rect {
    let width = p.measure(Face::Ui, tk::TEXT, "Do not disturb") + 28.0 + mdshared_ui::toggle::TOGGLE_W;
    Rect::new(foot.x + 9.0, foot.y + 8.0, width, tk::BTN_H_SMALL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r4_1_file_drop_refusal_above_the_centre_preserves_do_not_disturb() {
        let _prefs = settings::CacheScope::new();
        for (width, height) in [(520, 480), (620, 620)] {
            settings::Settings::put("doNotDisturb", Some(json!(false)));
            let mut shell = Shell::new(true);
            shell.ov.centre = Some(Centre::new());
            let mut bitmap = mdshared_text::Bitmap::new(width, height);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
            let (w, h) = (width as f32, height as f32);
            let card = shell.centre_rect((w, h));
            let foot = Rect::new(card.x + 1.0, card.bottom() - FOOT_H, card.w - 2.0, FOOT_H - 1.0);
            let control = dnd_rect(&mut p, foot);
            shell.ov.centre.as_mut().unwrap().rect = card;
            shell.file_drop.refusal = Some("Close the open popover first, then drop the files again.");
            shell.draw_file_drop_refusal(&mut p, w, h);
            let (x, y) = (190.0, h - 33.0);
            assert!(control.contains(x, y) && shell.ov.drop_refusal.unwrap().contains(x, y));
            let mut centre_press = crate::ui::press::Press::new();
            let events = [Event::Press { x, y, button: Button::Left, clicks: 1 }, Event::Release { x, y, button: Button::Left }];
            for event in &events {
                if shell.overlay_pointer(event, None).is_none()
                    && matches!(centre_press.event(event, |x, y| control.contains(x, y).then_some(CHit::Dnd)), Some(Pressed::Fire(CHit::Dnd)))
                {
                    crate::ui::settings_page::Page::set_do_not_disturb(None, true);
                }
            }
            assert!(!settings::bool_pref("doNotDisturb", false), "the covered switch acted at {w}×{h}");
            assert!(shell.ov.centre.is_some());
        }
    }

    #[test]
    fn the_centre_bar_pages_and_drags_inside_the_list() {
        let mut centre = Centre::new();
        centre.rect = Rect::new(48.0, 0.0, 400.0, 400.0);
        centre.list = Rect::new(54.0, 88.0, 388.0, 260.0);
        centre.content_h = 1400.0;
        let extent = centre.scroll_extent();
        let (track, _) = extent.bar().unwrap();
        assert!(track.y >= centre.list.y && track.bottom() <= centre.list.bottom());
        let bottom = kit::scroll::exercise_vertical_bar(&mut centre.bar, extent);
        centre.scroll_to(bottom);
        assert_eq!(f64::from(centre.scroll), bottom);
    }
}
