//! Motion that belongs to Settings: the dropdown menu's fade as it opens and goes, and the
//! status line's presence. A theme change is one frame (window and pages together, R3). Another Settings page, another contact, Files folder or Calendar date is on screen in
//! the first frame, with no blend (`design/MOTION.md`). The timings and curves are `ui/fx.rs`'s
//! (the same `Slot`s, `POPUP_MS`), the knobs, the segments, the hover fills and the
//! nav indicator are the toolkit's and `settings_page.rs`'s own (`Form::draw_animated`,
//! `fluent::MOVE`). Reduced motion (the animator's policy) begins nothing.
use super::*;
use crate::ui::fx::{self, Slot};
use std::time::Instant;
use mdshared_ui::settings as sp_row;
use crate::ui::settings_page::Page;

/// The animator group of what Settings draws (the nav, the form, the status line).
pub(super) const SETTINGS_GROUP: &str = "settings";

pub(super) struct SettingsFx {
    /// The page body, while a dropdown's menu opens or goes.
    menu: Slot,
    /// The view shown and how far its pages are scrolled, as of the last frame.
    scroll: Option<(RailItem, bool, f32, f32)>,
    tab: Option<String>,
    menu_open: bool,
    /// What the pointer and the keyboard touched lately: the rows (and the list) whose motion
    /// the next frames draw, instead of the whole view.
    pub(super) hot: Hot,
    /// The form's rows just before the last press or release, to find which one it changed.
    rows_before: Option<(Vec<sp_row::Row>, (Option<u32>, bool, bool, bool))>,
}

/// How long after the last input the view's motion is taken to be its (a hover fade is 90 ms, a
/// knob or segment slides in well under this).
const HOT_MS: u64 = 600;

/// The parts of the Settings view an input touched, for the frames of the motion it starts.
/// Anything not recognised sets `full`, which names the whole view as before.
#[derive(Default)]
pub(super) struct Hot {
    rows: Vec<usize>,
    /// The page list at the side has a hover fade.
    side: bool,
    full: bool,
    /// The form row the pointer was last over, and whether it was on the scrollbar's strip.
    ptr_row: Option<usize>,
    ptr_bar: bool,
    ptr_side: bool,
    at: Option<Instant>,
    /// The page and its scroll when the input came: another page or a scroll is new pixels.
    key: Option<(String, (f32, f32))>,
}

impl Hot {
    fn active(&self, now: Instant) -> bool {
        self.at.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(HOT_MS))
    }
    fn touch(&mut self, now: Instant) {
        if !self.active(now) { self.rows.clear(); self.side = false; self.full = false; }
        self.at = Some(now);
    }
}

/// The scrollbar's strip at the body's right edge (its width and fade are a motion of their own).
const BAR_STRIP: f32 = 18.0;

impl SettingsFx {
    pub(super) fn new() -> SettingsFx {
        SettingsFx {
            menu: Slot::new("fx-settings-menu", fx::POPUP_MS),
            scroll: None,
            tab: None,
            menu_open: false,
            hot: Hot::default(),
            rows_before: None,
        }
    }
}

impl Shell {
    /// At the start of a frame (after `motion_begin`): what Settings or the theme changed.
    pub(super) fn settings_motion_begin(&mut self, cx: &mut Cx<'_, Msg>, p: &Painter, f: &Frame) {
        // a theme change is one frame: the window and its pages change together (R3), so no
        // blend of the old bitmap lingers over a page already in the new colours
        let on = self.view == RailItem::Settings && self.settings_page.is_some() && !self.signed_out();
        if on {
            let hc = cx.high_contrast();
            if self.settings_page.as_mut().is_some_and(|page| page.set_high_contrast(hc)) { cx.request_redraw(f.content); }
        }
        // a view change or a scroll makes new pixels: a running blend would ghost the old ones over them
        let now = (self.view, on, self.view_scroll());
        let was = self.sfx.scroll.replace((now.0, now.1, now.2.0, now.2.1));
        let scrolled = was.is_some_and(|w| (w.0, w.1) != (now.0, now.1) || (w.2, w.3) != now.2);
        if scrolled {
            let anim = cx.anim();
            self.sfx.menu.cancel(anim);
        }
        let (tab, open) = match self.settings_page.as_ref().filter(|_| on) {
            Some(page) => (Some(page.tab_id().to_string()), page.dropdown_open()),
            None => (None, false),
        };
        let was_tab = std::mem::replace(&mut self.sfx.tab, tab.clone());
        let was_open = std::mem::replace(&mut self.sfx.menu_open, open);
        let anim = cx.anim();
        // a page replacing a page closes its dropdown with it: the new page swaps in, no menu fade
        let page_changed = was_tab.is_some() && tab.is_some() && was_tab != tab;
        if on && was_open != open && !scrolled && !page_changed {
            self.sfx.menu.begin(anim, p, f.content);
        } else if page_changed {
            self.sfx.menu.cancel(anim);
        }
    }

    /// How far the page in view is scrolled (the lists, the grid, the settings page and its list).
    fn view_scroll(&self) -> (f32, f32) {
        let side = self.settings_side();
        match self.view {
            RailItem::Settings => self.settings_page.as_ref().map_or((0.0, 0.0), |p| p.scroll_key(side)),
            RailItem::Contacts => (self.contacts.page.as_ref().map_or(0.0, |c| c.scroll_key()), 0.0),
            RailItem::Files => (self.files.page.as_ref().map_or(0.0, |c| c.scroll_key()), 0.0),
            RailItem::Calendar => (self.cal.page.as_ref().map_or(0.0, |c| c.scroll_key()), 0.0),
            _ => (0.0, 0.0),
        }
    }

    /// After the content (with the other blends): the dropdown menu's.
    pub(super) fn settings_motion_content(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        if let Some(r) = self.sfx.menu.finish(cx.anim(), p) { cx.animating(r); }
    }

    /// An input event for the Settings view, before the page takes it: notes which rows it can
    /// start a motion in (a hover fade on the row the pointer left and the one it entered, a
    /// knob or a segment on the row pressed). Every other event names the whole view.
    pub(super) fn settings_note_input(&mut self, f: &Frame, event: &Event) {
        let Some(page) = self.settings_page.as_ref() else { return };
        let now = Instant::now();
        let split = self.settings_side();
        let hot = &mut self.sfx.hot;
        hot.touch(now);
        // a press or release can change a row's value: keep the rows as they stand, to see which did
        if matches!(event, Event::Press { button: Button::Left, .. } | Event::Release { button: Button::Left, .. }) {
            if matches!(event, Event::Press { .. }) { self.sfx.rows_before = Some((page.form_rows(), page.click_state())); }
        } else {
            // only the click that made the act is compared: a key's act draws the content
            self.sfx.rows_before = None;
        }
        let hot = &mut self.sfx.hot;
        if page.filter_reordering() { hot.full = true; }
        let key = (page.tab_id().to_string(), page.scroll_key(split));
        if hot.key.as_ref().is_some_and(|k| *k != key) { hot.full = true; }
        hot.key = Some(key);
        match *event {
            Event::PointerMove { x, y } | Event::Press { x, y, button: Button::Left, .. } | Event::Release { x, y, button: Button::Left } => {
                let body = page.body_rect();
                let bar = body.contains(x, y) && x >= body.right() - BAR_STRIP;
                let row = page.row_at(x, y);
                // the scrollbar's strip widens and fades in under the pointer, and out when it leaves
                if bar || hot.ptr_bar { hot.full = true; }
                hot.ptr_bar = bar;
                // the page list at the side fades its hover fills
                let in_side = split && f.side.contains(x, y);
                if in_side || hot.ptr_side { hot.side = true; }
                hot.ptr_side = in_side;
                // the content outside the form's body (the title, the list of a folded layout): not a row
                if row.is_none() && !in_side && f.content.contains(x, y) && !body.contains(x, y) { hot.full = true; }
                for r in [hot.ptr_row, row].into_iter().flatten() { if !hot.rows.contains(&r) { hot.rows.push(r); } }
                hot.ptr_row = row;
            }
            _ => hot.full = true,
        }
    }

    /// The rows the last press or release changed, when that is all it changed: their rectangles.
    pub(super) fn settings_changed_rows(&mut self) -> Option<Rect> {
        let (before, state) = self.sfx.rows_before.take()?;
        let page = self.settings_page.as_ref()?;
        // a popup, the multi-line editor or the focus ring involved: not only rows
        if page.click_state() != state || state.2 || state.3 { return None; }
        let at = value_changes(&before, page.form_rows_ref())?;
        if at.is_empty() || at.iter().any(|&i| page.changes_dependents(i)) { return None; }
        let rects: Vec<Rect> = at.into_iter().map(|i| page.row_rect(i)).collect();
        hot_rect(&rects)
    }

    /// Settings' own drawing wants frames while something of it moves. Its values are in the
    /// animator's `settings` group (see `settings_group`), so a toast or anything else moving in
    /// the window does not name these panes. The motion an input started names the rows that
    /// input touched (and the page list when its hover fades), not the whole view; a motion
    /// nothing noted (the page's own change, a dropdown open, a scroll) names the content and
    /// the list.
    pub(super) fn settings_animating(&mut self, cx: &mut Cx<'_, Msg>, f: &Frame) {
        let tag = mdshared_ui::anim::Id::new(SETTINGS_GROUP);
        let moving = cx.anim().group_deadlines().iter().any(|&(g, _)| g == tag);
        if let Some(page) = self.settings_page.as_ref() {
            if moving && page.filter_reordering() { cx.animating(f.content); return; }
            if let Some(r) = hot_damage(&self.sfx.hot, page, self.settings_side(), f.side, Instant::now()) { cx.animating(r); return; }
        }
        if moving { cx.animating(fx::union(f.side, f.content)); }
    }
}

/// What the Settings view's motion, or an input that only moves a hover or a value, draws again
/// when the input is known to have touched rows alone: their rectangles (and the page list at the
/// side while its hover fades). None when anything else may move, and the content is drawn.
pub(super) fn hot_damage(hot: &Hot, page: &Page, split: bool, side: Rect, now: Instant) -> Option<Rect> {
    if !hot.active(now) || hot.full || page.dropdown_open() || page.lines.is_some() { return None; }
    if hot.key.as_ref() != Some(&(page.tab_id().to_string(), page.scroll_key(split))) { return None; }
    let body = page.body_rect();
    let mut rects: Vec<Rect> = hot.rows.iter().map(|&i| page.row_rect(i)).filter(|r| r.w > 0.0 && r.h > 0.0 && meets(*r, body)).collect();
    if hot.side && split { rects.push(side); }
    hot_rect(&rects)
}

/// Whether `after` differs from `before` only in the value of toggles and choices, which keep
/// their size, and in which rows. None when anything else differs (a row came or went, a label
/// or help line changed, a text or a number moved).
pub(super) fn value_changes(before: &[sp_row::Row], after: &[sp_row::Row]) -> Option<Vec<usize>> {
    use sp_row::Row;
    if before.len() != after.len() { return None; }
    let mut at = Vec::new();
    for (i, (a, b)) in before.iter().zip(after).enumerate() {
        if a == b { continue; }
        let same = match (a, b) {
            (Row::Toggle { id: x, label: l, help: h, .. }, Row::Toggle { id: y, label: m, help: g, .. }) => x == y && l == m && h == g,
            (Row::Choice { id: x, label: l, help: h, options: o, .. }, Row::Choice { id: y, label: m, help: g, options: p, .. }) => x == y && l == m && h == g && o == p,
            _ => false,
        };
        if !same { return None; }
        at.push(i);
    }
    Some(at)
}

/// The rectangle to draw again for the rows `rows` (as laid out now): their union, grown for the
/// card's rounding and the focus ring.
pub(super) fn hot_rect(rows: &[Rect]) -> Option<Rect> {
    let mut all: Option<Rect> = None;
    for r in rows { all = Some(all.map_or(*r, |a| fx::union(a, *r))); }
    all.map(|a| a.inset(-2.0))
}
