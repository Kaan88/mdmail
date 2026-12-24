//! The message list pane: the rows of the open folder or search (`mail::list_rows`, the same
//! rows the server path and the demo fill), grouped under their date headings (Today,
//! Yesterday, a weekday, a month: `Mail::header`) on the toolkit's `sections`, whose headings
//! stick while their group scrolls. The selection is the toolkit's `select::Selection` over the
//! rows' positions (a heading is never selected); `sections` answers the geometry, the keys'
//! moves and the scrollbar.
//!
//! A rebuild (a page appended, a push, a mark) keeps the place: the row at the top of the view
//! and how far into it, and the selection, are held by message id across it. A new list (another
//! folder, a search) starts at the top with nothing selected.
//!
//! The drawing follows the approved mockups (mail-3pane, Regular density): the unread dot, the
//! avatar tile, the sender and time, the subject (both bold while unread) with the conversation's
//! size, the preview, and the attachment, star and tag marks.
use crate::ui::tokens as tk;
use super::metrics::{Colours, Metrics};
use super::icons;
use crate::mail::Mail;
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::Mods;
use mdshared_ui::rows::Nav;
use mdshared_ui::sections::{Entry, Sections};
use mdshared_ui::select::Selection;
use mdshared_ui::theme::Palette;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How close to the end of the loaded rows the view may come before the next page is asked for.
pub const MORE_AHEAD: usize = 15;
const ROW_ACTION_ARM_MS: u64 = 300;
const ROW_ACTION_PENDING_OPACITY: f32 = 0.25;
const DENSE_MARK_OFFSET: f32 = 13.0;

/// A group of rows under one heading (none: a list with no date groups).
#[derive(Clone, Debug, PartialEq)]
struct Group {
    heading: Option<String>,
    first: usize,
    len: usize,
}

/// What a point in the list is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Row(usize),
    Heading(usize),
}

/// The new row of old row `i` across a rebuild: the row with its key, else (a similar-emails group
/// that split or joined, or one that a message joined or left at either end, whose key changed)
/// the row that now shows the message the old row opened, else any of the others it stood for.
fn found_again(old_keys: &[String], old_members: &[Vec<String>], new_of: &HashMap<String, usize>, held: &HashMap<&str, usize>,
    open: Option<&str>, i: usize) -> Option<usize> {
    // the row that stood for the message the reader shows: the row that holds it now (a group
    // that joined and split again leaves the selection where the reader is)
    if let Some(&j) = open.filter(|o| old_members.get(i).is_some_and(|m| m.iter().any(|x| x == o))).and_then(|o| held.get(o)) { return Some(j); }
    if let Some(&j) = old_keys.get(i).and_then(|k| new_of.get(k)) { return Some(j); }
    old_members.get(i)?.iter().find_map(|id| held.get(id.as_str()).copied())
}

/// The key of a gap above the heading of a row's group (`HEAD` + the row's id).
pub const HEAD: &str = "\u{0}head:";

pub struct MessageList {
    pub rows: Vec<Mail>,
    // Row identities change at layout, never on hover, scrolling or a read flag.
    motion_ids: u64,
    sections: Sections,
    groups: Vec<Group>,
    /// Each row's index in `sections`.
    entry_of_row: Vec<usize>,
    pub sel: Selection,
    /// The row whose tick the last hit test landed on (the next click toggles it).
    tick_at: std::cell::Cell<Option<usize>>,
    /// A ticked row pressed on its tick: it leaves the selection on release (`release_tick`).
    untick: Option<usize>,
    /// The row buttons actually drawn, including keyboard-revealed buttons.
    painted_actions: Vec<PaintedAction>,
    row_h: f32,
    row_scale: f32,
    head_h: f32,
    /// Gaps left by rows that were just removed (archive, delete), as the row below the gap and
    /// the gap's height now; they close as the list animates (`set_gaps`).
    gaps: Vec<(String, f32)>,
    /// Set by `replace` (another list was put in); the motion code takes it (`take_replaced`).
    replaced: bool,
    /// `gaps` resolved to entries.
    gap_px: HashMap<usize, f32>,
    /// The heading text of a group that went with its rows, by the `HEAD` gap key it left: drawn as
    /// the sticky heading until that gap has closed (`set_ghosts`).
    ghosts: Vec<(String, String)>,
    /// Check mode (Bulwark's selection mode): entered by a click on an avatar, `x` or Space; the
    /// rows show checks in their avatars even with one row checked, the reader keeps what it shows
    /// and arrows move the cursor without changing the checks. More than one selected is check
    /// mode too (`checks`).
    checking: bool,
    /// The row a context menu is open for when it is not part of the selection (by message id):
    /// drawn as targeted, the menu acts on it alone, and the selection and the reader stay.
    ctx: Option<String>,
    /// The avatar's side in a Regular or Compact row (Metrics::list_avatar; 40 in a Comfortable row).
    avatar: f32,
    /// A slide the motion code animates (`take_slide`): new rows came in above the top of a list
    /// that sat at its top, and the view was kept on the rows it showed; the scroll it starts from.
    slide: Option<f64>,
    /// The motion code is running a slide (`set_sliding`): a rebuild meanwhile counts as at the
    /// top, so a second arrival slides too instead of hiding above the view.
    sliding: bool,
    /// The list came back to (`came_back`, a folder's cached page shown with its refresh behind
    /// it): the refresh's rebuild keeps it at its top, so mail that arrived while it was hidden
    /// shows from the top instead of carrying the view down to the rows it landed on. A
    /// landing (`replace`), a scroll of the user or the refresh being decided
    /// (`end_came_back`) takes it back off.
    keep_top: bool,
    /// The scrollbar: its thumb drags, its track pages (`kit::scroll`).
    pub bar: super::kit::scroll::Scroll,
    /// The message the reader shows (the window keeps it current): across a rebuild the row
    /// that stood for it stays on the row that holds it now, however groups split and join.
    pub open: Option<String>,
}

/// The host timer of the list's scrollbar repeat.
pub const BAR_TIMER: &str = "mdmail.list.bar";

impl MessageList {
    pub fn new(row_h: f32, head_h: f32) -> MessageList {
        MessageList {
            rows: Vec::new(),
            motion_ids: Self::identity(&[]),
            sections: Sections::new(0.0, row_h),
            groups: Vec::new(),
            entry_of_row: Vec::new(),
            sel: Selection::new(),
            tick_at: std::cell::Cell::new(None),
            untick: None,
            painted_actions: Vec::new(),
            row_h,
            row_scale: 1.0,
            head_h,
            gaps: Vec::new(),
            replaced: false,
            gap_px: HashMap::new(),
            ghosts: Vec::new(),
            checking: false,
            ctx: None,
            avatar: 32.0,
            slide: None,
            sliding: false,
            keep_top: false,
            bar: super::kit::scroll::Scroll::new(BAR_TIMER),
            open: None,
        }
    }

    /// The motion code started (true) or ended (false) a slide.
    pub fn set_sliding(&mut self, on: bool) { self.sliding = on; }

    /// The list came back to (another folder or page was open, and its cached page landed with
    /// the refreshed one behind it): the refresh's rebuild keeps it at its top (`rebuild`), so
    /// mail that arrived while it was hidden shows from the top. A landing (`replace`), a
    /// scroll of the user or the refresh being decided (`end_came_back`) takes it off.
    pub fn came_back(&mut self) { self.keep_top = true; }

    /// The refresh behind the cached page is decided (applied, rejected or failed): the return
    /// is over and later arrivals slide as always.
    pub fn end_came_back(&mut self) { self.keep_top = false; }

    /// The avatar's side in a Regular or Compact row (the metrics').
    pub fn set_avatar(&mut self, side: f32) { self.avatar = side; }

    /// Whether the rows show checks: check mode with something checked, or several selected.
    pub fn checks(&self) -> bool { (self.checking && !self.sel.is_empty()) || self.sel.len() > 1 }

    /// Check mode was entered by an avatar, `x` or Space (one checked row keeps it).
    pub fn checking(&self) -> bool { self.checking && !self.sel.is_empty() }

    /// Leaves check mode (the checks stay as a plain selection; the caller clears it).
    pub fn end_checks(&mut self) { self.checking = false; }

    /// `x` or Space: the cursor's row checked or unchecked. Outside check mode it enters it with
    /// that row alone checked. False: no row to act on.
    pub fn toggle_check(&mut self) -> bool {
        let Some(r) = self.sel.cursor().filter(|&r| r < self.rows.len()).or_else(|| self.visible_rows().first().copied()) else { return false };
        if self.checks() { self.sel.toggle(r); } else { self.sel.select_only(r); }
        self.checking = !self.sel.is_empty();
        true
    }

    /// The row a context menu targets outside the selection (none: the selection is the target).
    pub fn set_ctx(&mut self, id: Option<String>) { self.ctx = id; }
    pub fn ctx_row(&self) -> Option<usize> { self.ctx.as_deref().and_then(|id| self.index_of(id)) }

    /// The ids a context menu acts on: the targeted row alone, else the selection.
    pub fn menu_targets(&self) -> Vec<String> {
        match self.ctx_row() {
            Some(r) => self.rows.get(r).map(|m| vec![m.id.clone()]).unwrap_or_default(),
            None => self.sel.iter().filter_map(|i| self.rows.get(i).map(|r| r.id.clone())).collect(),
        }
    }

    /// A right press on row `r`: a row of the selection targets the selection (the cursor goes to
    /// it); any other row is targeted alone and the selection stays as it is (nothing opens).
    pub fn context_press(&mut self, r: usize) {
        if r >= self.rows.len() { return; }
        if self.sel.contains(r) { self.ctx = None; self.sel.set_cursor(r); } else { self.ctx = Some(self.rows[r].id.clone()); }
    }

    /// Shift+F10 or the Menu key on the list: the cursor's row is targeted exactly as a right press
    /// on it ([`context_press`](Self::context_press)): alone when it is not in the selection. The
    /// row, or `None` with no cursor.
    pub fn context_key(&mut self) -> Option<usize> {
        let r = self.sel.cursor().filter(|r| *r < self.rows.len())?;
        self.forget_tick();
        self.context_press(r);
        Some(r)
    }

    /// The slide to animate, once: the scroll it starts from (it ends at the top).
    pub fn take_slide(&mut self) -> Option<f64> { self.slide.take() }

    /// Where the avatar is in row box `r` (none in the one-line densities, which have none).
    fn avatar_rect(&self, r: Rect) -> Option<Rect> {
        let height = r.h / self.row_scale;
        if height < 40.0 { return None; }
        let relaxed = height >= 84.0;
        let pad = if relaxed { 13.0 } else { 9.0 };
        let side = if relaxed { 40.0 } else { self.avatar };
        Some(Rect::new(r.x + 6.0 + 14.0, r.y + pad + 2.0, side, side))
    }

    /// The avatar or, in check mode, the dense check area.
    pub fn on_tick(&self, area: Rect, r: usize, x: f32, y: f32) -> bool {
        let Some(rect) = self.row_rect(area, r) else { return false };
        if let Some(avatar) = self.avatar_rect(rect) { return avatar.inset(-4.0).contains(x, y); }
        self.checks()
            && Rect::new(rect.x + DENSE_MARK_OFFSET - 7.0, rect.cy() - 7.0, 14.0, 14.0).contains(x, y)
    }

    /// Lays out the gaps under the rows they sit above: each gap is extra height on its row's
    /// entry, kept at the top of it (`row_box`), so the rows below sit lower by the gap and
    /// drawing and hit-testing move together.
    pub fn set_gaps(&mut self, gaps: Vec<(String, f32)>) {
        self.gaps = gaps;
        self.apply_gaps();
    }

    /// The headings of groups that went with their rows, by the `HEAD` gap key each left; one is
    /// drawn as the sticky heading while the view's top is inside that gap.
    pub fn set_ghosts(&mut self, ghosts: Vec<(String, String)>) { self.ghosts = ghosts; }

    fn apply_gaps(&mut self) {
        for e in self.gap_px.keys().copied().collect::<Vec<_>>() { if e < self.sections.len() { let base = self.base_h(e); self.sections.set_height(e, base); } }
        self.gap_px.clear();
        for (key, px) in &self.gaps {
            let (id, head) = match key.strip_prefix(HEAD) { Some(id) => (id, true), None => (key.as_str(), false) };
            let Some(r) = self.rows.iter().position(|r| r.id == id) else { continue };
            let mut e = self.entry_of_row[r];
            // above the heading of the row's group, when the row is the first under it
            if head && e > 0 && matches!(self.sections.entry(e - 1), Some(Entry::Heading(_))) { e -= 1; }
            if *px > 0.0 {
                let base = self.base_h(e);
                let total = { let g = self.gap_px.entry(e).or_insert(0.0); *g += *px; *g };
                self.sections.set_height(e, base + total);
            }
        }
    }

    /// An entry's height without a gap: a heading's, or a row's.
    fn base_h(&self, e: usize) -> f32 {
        if matches!(self.sections.entry(e), Some(Entry::Heading(_))) { self.head_h } else { self.row_h }
    }

    /// The date heading each row sits under.
    pub fn row_heads(&self) -> Vec<Option<String>> {
        self.groups.iter().flat_map(|g| std::iter::repeat_n(g.heading.clone(), g.len)).collect()
    }

    pub fn head_h(&self) -> f32 { self.head_h }

    /// Whether a gap is open.
    pub fn has_gaps(&self) -> bool { !self.gaps.is_empty() }

    /// Whether `replace` ran since the last call (another list, not rows taken out of this one).
    pub fn take_replaced(&mut self) -> bool { std::mem::take(&mut self.replaced) }

    /// Entry `e`'s box in `area`: its slot without the gap above it.
    fn row_box(&self, area: Rect, e: usize) -> Rect {
        let r = self.sections.rect(area, e);
        match self.gap_px.get(&e) { Some(&g) => Rect::new(r.x, r.y + g, r.w, (r.h - g).max(0.0)), None => r }
    }

    pub fn row_h(&self) -> f32 { self.row_h }

    /// The list's rows are another list's now (a folder, a search): at the top, nothing
    /// selected.
    pub fn replace(&mut self, rows: Vec<Mail>) {
        self.painted_actions.clear();
        self.replaced = true;
        self.sel.reset();
        self.checking = false;
        self.ctx = None;
        self.slide = None;
        self.sliding = false;
        self.keep_top = false;
        self.sections.scroll = 0.0;
        self.layout(rows);
    }

    /// The same list, rebuilt (a page appended, a reload, a mark): the row at the top and the
    /// selection stay on their messages — a list that came back (`came_back`) stays at its top
    /// until its return ends (`end_came_back`).
    pub fn rebuild(&mut self, rows: Vec<Mail>) {
        // a list that came back keeps no place: its rows landed at the top of it (it ends with
        // the refresh behind the cached page, a landing or a scroll, not with this rebuild)
        let back = self.keep_top;
        // the place: the first row at or below the top of the view, and its distance from it
        let place = if back { None } else {
            self.top_row().map(|r| {
                let e = self.entry_of_row[r];
                (self.rows[r].list_key(), self.sections.clamp_scroll(self.sections.scroll) - self.sections.top(e))
            })
        };
        // at the top, or on the way there (a slide pending or running): new mail slides in
        let at_top = self.sections.clamp_scroll(self.sections.scroll) <= 0.0 || self.slide.is_some() || self.sliding;
        let old_ids: Vec<String> = self.rows.iter().map(Mail::list_key).collect();
        // what each old row stood for (its message, then a similar-emails group's others)
        let old_members: Vec<Vec<String>> = self.rows.iter().map(|r| std::iter::once(r.id.clone()).chain(r.similar.iter().cloned()).collect()).collect();
        self.layout(rows);
        let new_of: HashMap<String, usize> = self.rows.iter().enumerate().map(|(i, r)| (r.list_key(), i)).collect();
        let held: HashMap<&str, usize> = self.rows.iter().enumerate()
            .flat_map(|(j, r)| std::iter::once(r.id.as_str()).chain(r.similar.iter().map(String::as_str)).map(move |id| (id, j))).collect();
        let open = self.open.as_deref();
        let found = |i: usize| found_again(&old_ids, &old_members, &new_of, &held, open, i);
        self.sel.remap(found);
        if self.sel.is_empty() { self.checking = false; }
        if let Some((id, off)) = place {
            let again = new_of.get(id.as_str()).copied()
                .or_else(|| old_ids.iter().position(|k| *k == id).and_then(|i| found_again(&old_ids, &old_members, &new_of, &held, open, i)));
            if let Some(r) = again {
                let to = self.sections.top(self.entry_of_row[r]) + off;
                self.sections.scroll = self.sections.clamp_scroll(to);
                // new mail above a list that sat at its top: the view stays on what it showed for
                // this frame and slides down to the top (`take_slide`), so the new rows come in
                // from above instead of hiding above the view
                // (new rows ahead of the old first row: during a slide the row at the top of the
                // view is not the first one)
                let fresh = old_ids.first().is_some_and(|first| slid_in(&old_ids, &self.rows, first));
                if at_top && self.sections.scroll > 0.0 && fresh { self.slide = Some(self.sections.scroll); }
            }
        }
        if back { self.sections.scroll = 0.0; }
    }

    /// A page was added after the rows there are: `add` appends it to the rows (taken, not
    /// copied). False, with the rows as they were: they were not what `add` expected, and the
    /// caller rebuilds from the whole list. The rows already there keep their places, so the
    /// selection and the scroll need no remapping.
    pub fn append_with(&mut self, add: impl FnOnce(&mut Vec<Mail>) -> bool) -> bool {
        let mut rows = std::mem::take(&mut self.rows);
        let before = rows.len();
        let ok = add(&mut rows);
        if !ok || rows.len() < before { rows.truncate(before); self.rows = rows; return false; }
        self.layout(rows);
        true
    }

    /// A new density's row height (Settings > Appearance): the rows laid out again.
    pub fn set_row_h(&mut self, h: f32) {
        if h == self.row_h { return; }
        self.row_h = h;
        let rows = std::mem::take(&mut self.rows);
        self.layout(rows);
    }

    pub fn set_row_scale(&mut self, scale: f32) { self.row_scale = scale.max(1.0); }

    fn identity(rows: &[Mail]) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        for r in rows { r.list_key().hash(&mut h); }
        h.finish()
    }

    pub(super) fn motion_ids(&self) -> u64 { self.motion_ids }

    /// Groups `rows` under their headings and lays them out (the scroll is kept as a number).
    fn layout(&mut self, rows: Vec<Mail>) {
        let scroll = self.sections.scroll;
        let view = self.sections.view;
        self.groups = group(&rows);
        self.sections = Sections::new(view, self.row_h);
        self.entry_of_row = Vec::with_capacity(rows.len());
        let mut at = 0;
        for g in &self.groups {
            self.sections.add_group(g.len, g.heading.as_ref().map(|_| self.head_h));
            if g.heading.is_some() { at += 1; }
            for _ in 0..g.len { self.entry_of_row.push(at); at += 1; }
        }
        // every row is one height (the density's): measured as such, so nothing moves later
        for &e in &self.entry_of_row { self.sections.set_height(e, self.row_h); }
        self.motion_ids = Self::identity(&rows);
        self.rows = rows;
        self.gap_px.clear();
        self.apply_gaps();
        self.sections.scroll = self.sections.clamp_scroll(scroll);
    }

    /// The viewport's height (every frame and after a resize).
    pub fn set_view(&mut self, h: f32) {
        self.sections.view = h.max(0.0);
        self.sections.scroll = self.sections.clamp_scroll(self.sections.scroll);
    }

    pub fn scroll(&self) -> f64 { self.sections.clamp_scroll(self.sections.scroll) }

    /// Moves the view by `dy` px (a wheel's positive `dy` scrolls up). True when it moved.
    pub fn scroll_by(&mut self, dy: f32) -> bool {
        self.slide = None;
        self.sliding = false;
        self.keep_top = false;
        let before = self.scroll();
        self.sections.scroll = self.sections.clamp_scroll(before - f64::from(dy));
        self.scroll() != before
    }

    /// The scroll goes to `to` (a bar, a key, the slide's end): a scroll of the user takes a
    /// return (`came_back`) off.
    pub fn set_scroll(&mut self, to: f64) {
        self.keep_top = false;
        self.sections.scroll = self.sections.clamp_scroll(to);
    }

    fn row_of_entry(&self, e: usize) -> Option<usize> {
        match self.sections.entry(e)? {
            Entry::Row { group, row } => Some(self.groups.get(group)?.first + row),
            Entry::Heading(_) => None,
        }
    }

    /// The first row at or below the top of the view.
    fn top_row(&self) -> Option<usize> {
        let a = self.sections.anchor()?;
        (a.entry..self.sections.len()).find_map(|e| self.row_of_entry(e))
    }

    /// The sticky heading in `area`: what it shows and its box (`sticky_at`). None when sticking is off.
    fn sticky(&self, area: Rect) -> Option<(Stuck, Rect)> {
        if !self.sections.sticky_headings { return None; }
        let flows: Vec<(usize, f64)> = (0..self.groups.len())
            .filter_map(|g| {
                let e = self.sections.index(Entry::Heading(g))?;
                Some((g, self.sections.top(e) + f64::from(self.gap_px.get(&e).copied().unwrap_or(0.0))))
            })
            .collect();
        // the open gaps of removed headings: from the gap's top to where the heading below it is drawn
        let ghosts: Vec<(f64, f64)> = self.ghosts.iter().map(|(key, _)| {
            let id = key.strip_prefix(HEAD).unwrap_or(key);
            let e = self.rows.iter().position(|r| r.id == id).map(|r| self.entry_of_row[r]).map(|e| if e > 0 && matches!(self.sections.entry(e - 1), Some(Entry::Heading(_))) { e - 1 } else { e });
            match e { Some(e) => { let top = self.sections.top(e); (top, top + f64::from(self.gap_px.get(&e).copied().unwrap_or(0.0))) } None => (0.0, 0.0) }
        }).collect();
        sticky_at(area, self.sections.clamp_scroll(self.sections.scroll), self.head_h, &flows, &ghosts)
    }

    /// What is under `(x, y)` in the list's `area`.
    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        self.tick_at.set(None);
        if !area.contains(x, y) { return None; }
        // what is drawn: the sticky heading, else the entry whose box (without its gap) holds the point
        if let Some((g, r)) = self.sticky(area) {
            if r.contains(x, y) { return match g { Stuck::Group(g) => Some(Hit::Heading(g)), Stuck::Ghost(_) => None }; }
        }
        let e = self.sections.visible().into_iter().find(|&e| self.row_box(area, e).contains(x, y))?;
        match self.sections.entry(e)? {
            Entry::Heading(g) => Some(Hit::Heading(g)),
            Entry::Row { .. } => {
                let r = self.row_of_entry(e)?;
                if self.on_tick(area, r, x, y) { self.tick_at.set(Some(r)); }
                Some(Hit::Row(r))
            }
        }
    }

    /// Where row `r` is drawn in `area` (on screen or not).
    pub fn row_rect(&self, area: Rect, r: usize) -> Option<Rect> {
        self.entry_of_row.get(r).map(|&e| self.row_box(area, e))
    }

    /// The rows the view shows, first to last.
    pub fn visible_rows(&self) -> Vec<usize> {
        self.sections.visible().into_iter().filter_map(|e| self.row_of_entry(e)).collect()
    }

    /// The view has come within `MORE_AHEAD` rows of the end of what is loaded.
    /// All the rows fit in the view (it has a height): nothing to scroll, so a wheel never moves it.
    pub fn fits(&self) -> bool {
        self.sections.view > 0.0 && self.sections.clamp_scroll(f64::MAX) <= 0.0
    }

    pub fn near_end(&self) -> bool {
        let last = self.visible_rows().last().copied();
        !self.rows.is_empty() && last.is_some_and(|l| l + MORE_AHEAD >= self.rows.len())
    }

    /// Scrolls so row `r` shows whole (under its sticky heading). A deliberate scroll: a return
    /// (`came_back`) is over.
    pub fn reveal(&mut self, r: usize) {
        self.keep_top = false;
        if let Some(&e) = self.entry_of_row.get(r) { self.sections.scroll = self.sections.reveal(e); }
    }

    /// Where a key moves the cursor, as a row.
    pub fn nav(&self, nav: Nav) -> Option<usize> {
        let cursor = self.sel.cursor().and_then(|r| self.entry_of_row.get(r).copied());
        self.sections.nav(cursor, nav).and_then(|e| self.row_of_entry(e))
    }

    /// A key moved the cursor: the row is selected (with Shift, the run from the anchor) and
    /// shown. Answers the row.
    pub fn key(&mut self, nav: Nav, extend: bool) -> Option<usize> {
        let r = self.nav(nav)?;
        // a plain move selects that row alone: no longer check mode (Shift extends the checks)
        if !extend { self.checking = false; }
        self.sel.move_to(r, extend);
        self.reveal(r);
        Some(r)
    }

    /// A click on row `r` with these modifiers: alone, Ctrl adds or removes, Shift a run.
    pub fn click(&mut self, r: usize, mods: Mods) {
        self.ctx = None;
        // a plain press on a row's avatar checks it: outside check mode it enters it with that row
        // alone checked (the reader keeps what it shows); inside, it adds the row. On a checked row
        // it waits for the release (`release_tick`), so a drag that starts there keeps the row
        let tick = self.tick_at.take() == Some(r) && !mods.shift && !mods.ctrl;
        if r >= self.rows.len() { return; }
        if tick {
            if self.checks() && self.sel.contains(r) { self.untick = Some(r); return; }
            if self.checks() { self.sel.toggle(r); } else { self.sel.select_only(r); }
            self.checking = true;
            return;
        }
        self.sel.click(r, mods);
        // a plain click on a row leaves check mode (that row opens); Ctrl and Shift keep it
        if !(mods.ctrl || mods.shift) || self.sel.is_empty() { self.checking = false; }
    }

    /// An arrow in check mode: the cursor moves, the checks stay (`x` / Space check its row).
    pub fn key_cursor(&mut self, nav: Nav) -> Option<usize> {
        let r = self.nav(nav)?;
        self.sel.set_cursor(r);
        self.reveal(r);
        Some(r)
    }

    /// The release after a press on a ticked row's tick: still on that tick (no drag away), the row
    /// leaves the selection. True when the selection changed.
    pub fn release_tick(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let Some(r) = self.untick.take() else { return false };
        let on = self.on_tick(area, r, x, y);
        if on && self.sel.contains(r) { self.sel.toggle(r); }
        if self.sel.is_empty() { self.checking = false; }
        on
    }

    /// Whether the press now on row `r` is on its tick (the click acts on the tick, not the row).
    pub fn tick_armed(&self, r: usize) -> bool { self.tick_at.get() == Some(r) }

    /// A cancelled or non-left press cannot change the checks.
    pub fn forget_tick(&mut self) {
        self.tick_at.set(None);
        self.untick = None;
    }

    pub fn action_accepts_press(&self, index: usize, action: RowAction, point: (f32, f32), pointer: (f32, f32), now: Instant) -> bool {
        let Some(row) = self.rows.get(index) else { return false };
        let visible = || self.painted_actions.iter().filter(|part| part.id == row.id && part.action == action);
        let Some(part) = visible().find(|part| part.visible.contains(point.0, point.1)) else { return false };
        visible().any(|p| p.bounds == part.bounds && p.visible.contains(pointer.0, pointer.1))
            && part.pending_elapsed(now).is_none()
    }

    pub fn clear_action_paint(&mut self) { self.painted_actions.clear(); }

    pub fn select_all(&mut self) { self.sel.select_all(self.rows.len()); }

    /// The one selected row's message (what the reader opens).
    pub fn single(&self) -> Option<&Mail> { self.sel.single().and_then(|r| self.rows.get(r)) }

    pub fn selected_count(&self) -> usize { self.sel.len() }

    pub fn index_of(&self, id: &str) -> Option<usize> { self.rows.iter().position(|r| r.id == id) }

    /// The first unread row below the cursor (Bulwark's `n`, as in Thunderbird): from the top
    /// when nothing is selected.
    pub fn next_unread(&self) -> Option<usize> {
        let from = self.sel.cursor().map_or(0, |r| r + 1);
        (from..self.rows.len()).find(|&r| self.rows[r].unread)
    }

    /// Selects the row of message `id` alone and shows it.
    pub fn select_id(&mut self, id: &str) -> bool {
        let Some(r) = self.index_of(id) else { return false };
        self.checking = false;
        self.sel.select_only(r);
        self.reveal(r);
        true
    }

    /// The groups as laid out: the heading (none without date groups) and the rows under it.
    pub fn shape(&self) -> Vec<(Option<String>, usize)> {
        self.groups.iter().map(|g| (g.heading.clone(), g.len)).collect()
    }

    /// The headings as laid out (for the automation channel): text and number of rows.
    pub fn headings(&self) -> Vec<(String, usize)> {
        self.groups.iter().filter_map(|g| g.heading.clone().map(|h| (h, g.len))).collect()
    }

    pub fn thumb(&self, area: Rect) -> Option<(Rect, Rect)> { self.sections.thumb(area) }

    /// The scrollbar's strip and what it scrolls, for the rows drawn in `body`.
    pub fn extent(&self, body: Rect) -> super::kit::scroll::Extent {
        super::kit::scroll::Extent { area: Rect::new(body.right() - 8.0, body.y, 8.0, body.h), content: self.sections.content(), view: f64::from(self.sections.view), offset: self.scroll() }
    }
}

/// Whether the rows above `top` in `rows` are all new (none of `old`): new mail came in above the
/// row that was at the top, rather than rows moving about.
fn slid_in(old: &[String], rows: &[Mail], top: &str) -> bool {
    let Some(at) = rows.iter().position(|r| r.list_key() == top) else { return false };
    at > 0 && rows[..at].iter().all(|r| !old.contains(&r.list_key()))
}

/// The rows' groups: a new group at every row with a heading. Rows before the first heading
/// (none when date groups are off) form one group without one.
fn group(rows: &[Mail]) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if !r.header.is_empty() || out.is_empty() {
            out.push(Group { heading: (!r.header.is_empty()).then(|| r.header.clone()), first: i, len: 0 });
        }
        if let Some(g) = out.last_mut() { g.len += 1; }
    }
    out
}

// ---------------- drawing ----------------

/// How the list is drawn just now, from the window's state.
pub struct Look {
    /// The row under the pointer and whether it is pressed.
    pub hover: Option<usize>,
    pub pressed: bool,
    /// The list has the keyboard (the cursor row gets a ring when the keyboard was used last).
    pub ring: bool,
    /// How far each row's avatar has turned into its check (0 the avatar, 1 the accent check), for
    /// the rows on their way or checked; a row not here is 0 or 1 by the selection (`check_of`).
    pub checks: Vec<(usize, f32)>,
    /// The row whose avatar is under the pointer (it shows the check it would get).
    pub avatar_hot: Option<usize>,
    pub button_hot: Option<RowAction>,
    pub button_focus: Option<usize>,
    pub blocked_buttons: Vec<RowAction>,
    /// A frozen demo clock repaints only when automation asks for a frame.
    pub live_action_clock: bool,
    /// The window's effective motion policy, including the system preference.
    pub animate_actions: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction { More, Delete, Star, Read, Archive, Tag, Spam, CopyCode }

impl RowAction {
    fn needs_dwell(self) -> bool {
        match self {
            Self::Delete | Self::Archive | Self::Spam => true,
            Self::Star | Self::Read | Self::More | Self::Tag | Self::CopyCode => false,
        }
    }

    fn from_pref(key: &str) -> Option<Self> {
        Some(match key {
            "delete" => Self::Delete, "star" => Self::Star, "markRead" => Self::Read,
            "archive" => Self::Archive, "tag" => Self::Tag, "spam" => Self::Spam, _ => return None,
        })
    }

    /// The control's tooltip: on a similar-emails group's row it names the whole group ("Archive
    /// all 3"), as the action takes every message of it.
    pub fn tip(self, row: &Mail) -> String {
        let Some(n) = row.similar_count() else { return self.label(row).into() };
        match self {
            Self::Delete => format!("Delete all {n}"),
            Self::Archive => format!("Archive all {n}"),
            Self::Star if row.flagged => format!("Unstar all {n}"),
            Self::Star => format!("Star all {n}"),
            Self::Read if row.unread => format!("Mark all {n} as read"),
            Self::Read => format!("Mark all {n} as unread"),
            Self::Tag => format!("Tag all {n}"),
            Self::Spam => format!("Report all {n} as spam"),
            Self::More | Self::CopyCode => self.label(row).into(),
        }
    }

    pub fn label(self, row: &Mail) -> &'static str {
        match self {
            Self::More => "Actions", Self::Delete => "Delete", Self::Star if row.flagged => "Unstar",
            Self::Star => "Star", Self::Read if row.unread => "Mark as read", Self::Read => "Mark as unread",
            Self::Archive => "Archive", Self::Tag => "Tag", Self::Spam => "Report spam", Self::CopyCode => "Copy verification code",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::More => icons::MORE, Self::Delete => icons::DELETE, Self::Star => icons::STAR,
            Self::Read => icons::UNREAD, Self::Archive => icons::ARCHIVE, Self::Tag => icons::TAG,
            Self::Spam => icons::SPAM, Self::CopyCode => mdshared_ui::glyph::COPY,
        }
    }
}

pub struct RowControls {
    more: bool,
    floating: bool,
    corner: String,
    actions: Vec<RowAction>,
}

const ACTION_W: f32 = 26.0;
const ACTION_PITCH: f32 = ACTION_W + 2.0;
const LEFT_ACTION_GAP: f32 = 8.0;

#[test]
fn compact_hover_leaves_room_for_the_subject_and_offers_more() {
    let controls = RowControls { more: false, floating: false, corner: "top-right".into(),
        actions: vec![RowAction::Delete, RowAction::Star, RowAction::Read, RowAction::Archive] };
    let row = Rect::new(0.0, 0.0, 382.0, 26.0);
    let metrics = Metrics::default();
    let parts = controls.parts(row, &metrics, true);
    assert_eq!(parts.iter().map(|(a, _)| *a).collect::<Vec<_>>(), [RowAction::More, RowAction::Star, RowAction::Delete]);
    let geo = super::skeleton::row_geo(row, &metrics);
    let end = parts.last().unwrap().1.x - 4.0;
    assert!(end - geo.text_x - compact_sender_width(geo.b.w) - 12.0 >= 120.0);
}

impl RowControls {
    pub fn load() -> Self {
        use crate::settings;
        let s = settings::snapshot();
        Self {
            more: settings::get_bool(&s, "showRowActionButton", false),
            floating: settings::get_str(&s, "hoverActionsMode", "inline") == "floating",
            corner: settings::get_str(&s, "hoverActionsCorner", "top-right"),
            actions: settings::hover_actions_from(s.get("hoverActions")).into_iter().filter_map(RowAction::from_pref).collect(),
        }
    }

    pub fn shows_more(&self) -> bool { self.more }

    fn floats_left(&self) -> bool { self.floating && self.corner.ends_with("left") }

    fn compact_subject_x(&self, geo: &super::skeleton::RowGeo) -> f32 {
        geo.text_x + (compact_sender_width(geo.b.w) + 12.0).min((geo.right - geo.text_x - 80.0).max(0.0))
    }

    fn compact_action_counts(&self, geo: &super::skeleton::RowGeo, m: &Metrics) -> (usize, bool) {
        let sender = self.compact_subject_x(geo) - geo.text_x;
        let scale = m.text_scale.max(1.0);
        let available = if self.floats_left() {
            // Keep enough of the fixed sender column visible beside the revealed buttons.
            let room = sender - 12.0 - 52.0 * scale - LEFT_ACTION_GAP;
            (((room + 2.0) / ACTION_PITCH).floor() as usize).max(usize::from(!self.more))
        } else {
            let gap = if self.more { 6.0 } else { 4.0 };
            let room = geo.right - geo.text_x - sender - 120.0 * scale - gap;
            let slots = (((room + 2.0) / ACTION_PITCH).floor() as usize).max(1);
            slots - usize::from(self.more)
        };
        let overflow = !self.more && self.actions.len() > available;
        (self.actions.len().min(available - usize::from(overflow)), overflow)
    }

    fn compact_text_left(&self, geo: &super::skeleton::RowGeo, m: &Metrics, show_actions: bool) -> f32 {
        if !geo.dense || !self.floats_left() || !show_actions { return geo.text_x; }
        let (actions, overflow) = self.compact_action_counts(geo, m);
        let slots = actions + usize::from(overflow);
        let lane = if slots == 0 { 0.0 } else { slots as f32 * ACTION_PITCH - 2.0 + LEFT_ACTION_GAP };
        geo.text_x + lane
    }

    fn parts(&self, r: Rect, m: &Metrics, hot: bool) -> Vec<(RowAction, Rect)> {
        let geo = super::skeleton::row_geo(r, m);
        let b = geo.b;
        let h = (b.h - 4.0).clamp(14.0, 26.0);
        let w = ACTION_W;
        let top = if geo.dense { b.cy() } else { geo.lines[0] };
        if geo.dense && hot {
            let (count, overflow) = self.compact_action_counts(&geo, m);
            let actions = self.actions.iter().copied().take(count).chain(overflow.then_some(RowAction::More));
            let y = if !self.floating { top - h / 2.0 }
                else if self.corner.starts_with("bottom") { b.bottom() - h - 2.0 }
                else { b.y + 2.0 };
            let mut parts: Vec<_> = if self.floats_left() {
                actions.enumerate().map(|(i, action)| (action, Rect::new(geo.text_x + i as f32 * ACTION_PITCH, y, w, h))).collect()
            } else {
                let right = geo.right - if self.more { w + 4.0 } else { 0.0 };
                actions.rev().enumerate().map(|(i, action)| (action, Rect::new(right - w - i as f32 * ACTION_PITCH, y, w, h))).collect()
            };
            if self.more { parts.push((RowAction::More, Rect::new(geo.right - w, top - h / 2.0, w, h))); }
            return parts;
        }
        let mut right = geo.right;
        let mut parts = Vec::new();
        if self.more {
            right -= w;
            parts.push((RowAction::More, Rect::new(right, top - h / 2.0, w, h)));
            right -= 4.0;
        }
        if hot {
            let room = if self.floats_left() { right - geo.text_x } else { b.w - 90.0 };
            let count = self.actions.len().min((room / ACTION_PITCH) as usize);
            let total = count as f32 * (w + 2.0);
            let left = if self.floats_left() { geo.text_x } else { right - total };
            let y = if self.floating && self.corner.starts_with("bottom") { b.bottom() - h - 3.0 } else { top - h / 2.0 };
            parts.extend(self.actions.iter().take(count).enumerate().map(|(i, a)| (*a, Rect::new(left + i as f32 * (w + 2.0), y, w, h))));
        }
        parts
    }

    fn code_rect(&self, r: Rect, m: &Metrics, row: &Mail) -> Option<Rect> {
        let geo = super::skeleton::row_geo(r, m);
        let right = geo.right - if self.more { 30.0 } else { 0.0 };
        let w = 32.0 + 8.0 * row.code.chars().count() as f32;
        (!row.code.is_empty() && !geo.dense && right - w >= geo.text_x)
            .then(|| Rect::new(right - w, geo.lines[2] - 9.0, w, 18.0))
    }

    pub fn hit(&self, r: Rect, m: &Metrics, row: &Mail, hot: bool, x: f32, y: f32) -> Option<RowAction> {
        self.parts(r, m, hot).iter().find(|(_, part)| part.contains(x, y)).map(|(action, _)| *action)
            .or_else(|| self.code_rect(r, m, row).filter(|part| part.contains(x, y)).map(|_| RowAction::CopyCode))
    }

    pub fn more_rect(&self, r: Rect, m: &Metrics) -> Option<Rect> {
        self.parts(r, m, false).into_iter().find(|(action, _)| *action == RowAction::More).map(|(_, rect)| rect)
    }

    pub fn rect_of(&self, r: Rect, m: &Metrics, row: &Mail, action: RowAction) -> Option<Rect> {
        if action == RowAction::CopyCode { return self.code_rect(r, m, row); }
        self.parts(r, m, true).into_iter().find(|(a, _)| *a == action).map(|(_, rect)| rect)
    }

    pub fn action_menu_anchor(&self, r: Rect, m: &Metrics, row: &Mail, action: RowAction, width: f32) -> (f32, f32) {
        let button = self.rect_of(r, m, row, action).unwrap_or(r);
        ((button.right() - width).max(r.x), button.bottom())
    }
}

impl Look {
    /// Row `i`'s check progress: animated when it is in `checks`, else what the selection says.
    fn check_of(&self, i: usize, checked: bool) -> f32 {
        self.checks.iter().find(|(r, _)| *r == i).map(|(_, t)| *t).unwrap_or(if checked { 1.0 } else { 0.0 })
    }
}

fn col(c: crate::ui_types::Color) -> Rgb { [c.red(), c.green(), c.blue()] }

fn compact_sender_width(row_width: f32) -> f32 { (row_width * 0.32).min(244.0) }

fn compact_columns(controls: &RowControls, geo: &super::skeleton::RowGeo, m: &Metrics, show_actions: bool) -> (f32, f32) {
    (controls.compact_text_left(geo, m, show_actions), controls.compact_subject_x(geo))
}

#[derive(Clone)]
struct PaintedAction {
    id: String,
    action: RowAction,
    bounds: Rect,
    visible: Rect,
    /// First hover paint at these pixels. Keyboard-revealed controls start ready.
    since: Option<Instant>,
}

impl PaintedAction {
    fn pending_elapsed(&self, now: Instant) -> Option<Duration> {
        self.since.filter(|_| self.action.needs_dwell())
            .map(|since| now.saturating_duration_since(since))
            .filter(|&elapsed| elapsed < Duration::from_millis(ROW_ACTION_ARM_MS))
    }

    fn opacity(&self, now: Instant, animate: bool) -> f32 {
        let Some(elapsed) = self.pending_elapsed(now) else { return 1.0 };
        if !animate { return ROW_ACTION_PENDING_OPACITY; }
        let progress = elapsed.as_secs_f32() / Duration::from_millis(ROW_ACTION_ARM_MS).as_secs_f32();
        // Leave a visible last step at the boundary after blending to 8-bit pixels.
        ROW_ACTION_PENDING_OPACITY + 0.73 * progress
    }

    fn redraw_in(&self, now: Instant, animate: bool) -> Option<Duration> {
        let remaining = Duration::from_millis(ROW_ACTION_ARM_MS) - self.pending_elapsed(now)?;
        Some(if animate { remaining.min(Duration::from_millis(16)) } else { remaining })
    }
}

fn outside(r: Rect, damage: Rect) -> impl Iterator<Item = Rect> {
    let pieces = match mdshared_ui::a11y::clip(r, damage) {
        None => [r, Rect::default(), Rect::default(), Rect::default()],
        Some(cut) => [
            Rect::new(r.x, r.y, r.w, cut.y - r.y),
            Rect::new(r.x, cut.bottom(), r.w, r.bottom() - cut.bottom()),
            Rect::new(r.x, cut.y, cut.x - r.x, cut.h),
            Rect::new(cut.right(), cut.y, r.right() - cut.right(), cut.h),
        ],
    };
    pieces.into_iter().filter(|piece| piece.w > 0.0 && piece.h > 0.0)
}

/// Keep the first paint time at pixels that still show the same button. A newly exposed
/// portion starts its own dwell, even if a different part of the button was visible before.
fn record_painted_action(parts: &mut Vec<PaintedAction>, previous: &[PaintedAction], id: &str, action: RowAction, bounds: Rect, visible: Rect, since: Option<Instant>) {
    let mut fresh = vec![visible];
    for old in previous.iter().filter(|old| old.id == id && old.action == action && old.bounds == bounds) {
        if let Some(overlap) = mdshared_ui::a11y::clip(visible, old.visible) {
            parts.push(PaintedAction { visible: overlap, ..old.clone() });
            fresh = fresh.into_iter().flat_map(|rect| outside(rect, overlap)).collect();
        }
    }
    parts.extend(fresh.into_iter().map(|visible| PaintedAction { id: id.to_owned(), action, bounds, visible, since }));
}

/// A rounded avatar tile with the sender's letters, as the mockups draw it.
pub fn draw_tile(p: &mut Painter, cols: &Colours, r: Rect, name: &str, letters: &str) {
    p.rbox(r, (r.w * 0.23).round(), cols.tile(name));
    let size = (r.w * 0.47).round().max(10.0);
    p.text_center(Face::Semibold, size, r, letters, tk::INK_WHITE);
}

/// Draws the rows the view shows in `area`, the sticky heading over them and the scrollbar.
pub fn draw(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, list: &mut MessageList, look: &Look, sender_look: &super::senders::Look, pointer_in: bool, now: Instant) {
    let pal = cols.pal;
    list.set_view(area.h);
    let clip = p.clip(area);
    p.fill(area, pal.page);
    // check mode: the checked rows' avatars are checks and the rows a soft tint, in place
    let checks = list.checks();
    let ctx = list.ctx_row();
    let controls = RowControls::load();
    let list_row = Rect::new(area.x, area.y, area.w, 26.0 * m.text_scale.max(1.0));
    let compact_geo = super::skeleton::row_geo(list_row, m);
    let compact_text = [compact_columns(&controls, &compact_geo, m, false), compact_columns(&controls, &compact_geo, m, true)];
    let (x0, y0, x1, y1) = clip;
    let damage = Rect::new(x0 as f32 / p.scale, y0 as f32 / p.scale, (x1 - x0) as f32 / p.scale, (y1 - y0) as f32 / p.scale);
    let previous = std::mem::take(&mut list.painted_actions);
    list.painted_actions.extend(previous.iter().flat_map(|part| outside(part.visible, damage)
        .map(|visible| PaintedAction { visible, ..part.clone() })));
    let sticky = list.sticky(area);
    let top = sticky.as_ref().map_or(area.y, |(_, r)| area.y.max(r.bottom()));
    let visible = Rect::new(area.x, top, (area.w - 8.0).max(0.0), (area.bottom() - top).max(0.0));
    let paint = mdshared_ui::a11y::clip(damage, visible);
    for e in list.sections.visible() {
        let r = list.row_box(area, e);
        match list.sections.entry(e) {
            Some(Entry::Heading(g)) => draw_heading(p, &pal, m, r, list.groups.get(g).and_then(|g| g.heading.as_deref()).unwrap_or("")),
            Some(Entry::Row { .. }) => {
                let Some(i) = list.row_of_entry(e) else { continue };
                let selected = list.sel.contains(i);
                let hot = look.hover == Some(i);
                let cursor = look.ring && list.sel.cursor() == Some(i);
                let check = look.check_of(i, checks && selected);
                let st = RowState { selected, hot, pressed: hot && look.pressed, cursor, checks, check, ctx: ctx == Some(i), avatar_hot: look.avatar_hot == Some(i) };
                let row = &list.rows[i];
                let keyboard_actions = cursor || look.button_focus == Some(i);
                let show_actions = hot || keyboard_actions;
                let parts = controls.parts(r, m, show_actions);
                let geo = super::skeleton::row_geo(r, m);
                let replace_status = geo.dense && !parts.is_empty() && show_actions;
                let left_actions = geo.dense && controls.floats_left();
                let (left, subject_x) = if geo.dense {
                    compact_text[usize::from(show_actions)]
                } else {
                    let left = parts.iter().filter(|(action, rect)| controls.floats_left() && *action != RowAction::More
                        && rect.y <= geo.lines[0] && rect.bottom() > geo.lines[0])
                        .map(|(_, rect)| rect.right() + 8.0).fold(geo.text_x, f32::max);
                    (left, geo.text_x)
                };
                let right = parts.iter().filter(|(action, _)| {
                    if left_actions { controls.more && *action == RowAction::More }
                    else { geo.dense || *action == RowAction::More || !controls.floating }
                })
                    .map(|(_, rect)| rect.x - 4.0).fold(f32::INFINITY, f32::min);
                let code = controls.code_rect(r, m, row);
                if let (Some(rect), Some(clip)) = (code, paint) {
                    if let Some(hit) = mdshared_ui::a11y::clip(rect, clip) {
                        record_painted_action(&mut list.painted_actions, &previous, &row.id, RowAction::CopyCode, rect, hit, None);
                    }
                }
                super::kit::animate(p, super::kit::key(("list-row", row.list_key())), r, super::kit::Ix::of(hot, look.pressed), |p, h, pr| {
                    draw_row(p, cols, m, r, row, RowState { hot: h, pressed: pr, ..st }, sender_look, (left, subject_x, right), code, controls.more, replace_status);
                });
                for (action, rect) in parts {
                    let Some(hit) = paint.and_then(|clip| mdshared_ui::a11y::clip(rect, clip)) else { continue };
                    let pending_from = hot.then_some(now);
                    let first = list.painted_actions.len();
                    record_painted_action(&mut list.painted_actions, &previous, &row.id, action, rect, hit, pending_from);
                    let blocked = hot && look.blocked_buttons.contains(&action);
                    let pointed = hot && look.button_hot == Some(action);
                    for part in &list.painted_actions[first..] {
                        let clip = p.clip(part.visible);
                        let alpha = part.opacity(now, look.animate_actions);
                        let ground = (alpha < 1.0).then(|| p.snapshot(rect));
                        if !blocked && (pointed || (controls.floating && action != RowAction::More)) {
                            p.rbox(rect, tk::RADIUS_SM, if pointed { pal.press } else { pal.popup });
                        }
                        let ink = if blocked { pal.faint } else if action == RowAction::Star && row.flagged { tk::STAR } else { pal.muted };
                        p.icon(action.icon(), 14.0, rect.cx(), rect.cy(), ink);
                        if let Some(ground) = ground { p.fade(&ground, alpha); }
                        p.restore(clip);

                        if let Some(delay) = part.redraw_in(now, look.animate_actions).filter(|_| look.live_action_clock) {
                            super::kit::redraw_at(rect, now + delay);
                        }
                    }
                    if action == RowAction::More && look.button_focus == Some(i) {
                        mdshared_ui::focus::draw_ring(p, &pal, rect, 4.0);
                    }
                }
            }
            None => {}
        }
    }
    if let Some((g, r)) = sticky {
        let text = match g { Stuck::Group(g) => list.groups.get(g).and_then(|g| g.heading.clone()).unwrap_or_default(), Stuck::Ghost(k) => list.ghosts[k].1.clone() };
        draw_heading(p, &pal, m, r, &text);
    }
    p.restore(clip);
    list.bar.draw(p, &pal, list.extent(area), pointer_in);
}

/// The sticky heading for scroll offset `s`: which group's and where it is drawn, at the heading's
/// own height `head_h`. `flows` are the headings' in-flow tops (after any gap above them) in group
/// order. The group is the last whose heading is above the top; a gap above a heading belongs to the
/// group that lost the row, so while `s` is inside it that group's heading stays. The next heading
/// pushes it up from where that heading is drawn, not from its slot's top.
fn sticky_at(area: Rect, s: f64, head_h: f32, flows: &[(usize, f64)], ghosts: &[(f64, f64)]) -> Option<(Stuck, Rect)> {
    // inside the gap of a heading that went with its rows: that removed heading stays until the gap
    // has closed, pushed up like any heading by the one now drawn below it
    if let Some(k) = ghosts.iter().position(|&(top, flow)| top < s && s < flow) {
        let push = ((ghosts[k].1 - s) as f32 - head_h).min(0.0);
        return Some((Stuck::Ghost(k), Rect::new(area.x, area.y + push, area.w, head_h)));
    }
    let i = flows.iter().rposition(|&(_, top)| top < s)?;
    let push = match flows.get(i + 1) { Some(&(_, next)) => ((next - s) as f32 - head_h).min(0.0), None => 0.0 };
    Some((Stuck::Group(flows[i].0), Rect::new(area.x, area.y + push, area.w, head_h)))
}

/// What the sticky heading shows: a group's heading, or a removed one (`MessageList::ghosts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stuck { Group(usize), Ghost(usize) }

pub(super) fn draw_heading(p: &mut Painter, pal: &Palette, m: &Metrics, r: Rect, text: &str) {
    p.fill(r, pal.page);
    p.text(Face::Semibold, m.text_label, r.x + 16.0, r.cy() - 1.0, text, pal.muted, r.w - 32.0);
}

/// How a row is drawn: selected, under the pointer (pressed), the keyboard's; whether the list is
/// in check mode and how far this row's avatar has turned into its check; the row a context menu
/// targets; the pointer on its avatar.
#[derive(Clone, Copy, Debug, Default)]
struct RowState { selected: bool, hot: bool, pressed: bool, cursor: bool, checks: bool, check: f32, ctx: bool, avatar_hot: bool }

/// A checked row's soft tint (Bulwark's): the selected-row colour, without the open row's bar.
fn check_tint(pal: &Palette) -> Rgb { pal.on }

/// The avatar of a row turning into its check (Bulwark's selection): the same box, the sender's
/// colour cross-fading to the accent, the letters fading out as the white check fades in, with a
/// small dip in size half way (a flip's feel without moving anything). `t` 0 is the avatar, 1 the
/// check. `hot`: the pointer is on an unchecked avatar, which shows the check it would get.
fn draw_avatar_check(p: &mut Painter, cols: &Colours, av: Rect, name: &str, letters: &str, t: f32, hot: bool, pic: Option<&crate::avatars::Pic>) {
    let pal = cols.pal;
    let t = t.clamp(0.0, 1.0);
    let radius = (av.w * 0.23).round();
    if t <= 0.0 && hot {
        // the affordance: the check it would get, outlined on the page
        p.frame(av, radius, mix(pal.page, pal.accent, 0.08), mix(pal.page, pal.accent, 0.55));
        p.icon(icons::CHECK, (av.w * 0.5).round(), av.cx(), av.cy(), mix(pal.page, pal.accent, 0.75));
        return;
    }
    if t <= 0.0 { return super::senders::avatar(p, cols, av, name, letters, pic); }
    let dip = 1.0 - 0.14 * (t * std::f32::consts::PI).sin();
    let side = (av.w * dip).round();
    let r = Rect::new((av.cx() - side / 2.0).round(), (av.cy() - side / 2.0).round(), side, side);
    let fill = mix(cols.tile(name), pal.accent, t);
    p.rbox(r, (r.w * 0.23).round(), fill);
    if t < 0.5 {
        let size = (av.w * 0.47).round().max(10.0);
        p.text_center(Face::Semibold, size, r, letters, mix(tk::INK_WHITE, fill, t * 2.0));
    } else {
        p.icon(icons::CHECK, (av.w * 0.5).round(), r.cx(), r.cy(), mix(fill, pal.on_accent, (t - 0.5) * 2.0));
    }
}

/// A row as the kit's `.mrow`: a box inset 6 at the sides with a 2 px gap under it, padding 9
/// (13 relaxed), a 32 px avatar (40 relaxed) and three 19 px lines; below 40 px the one-line
/// `.mrow.dense` (`.xdense` at 12 px): sender column, subject, preview, marks, time.
fn draw_row(p: &mut Painter, cols: &Colours, m: &Metrics, r: Rect, row: &Mail, st: RowState, sender_look: &super::senders::Look,
    line_one: (f32, f32, f32), code: Option<Rect>, more: bool, replace_status: bool) {
    let pal = cols.pal;
    let geo = super::skeleton::row_geo(r, m);
    let (dense, b) = (geo.dense, geo.b);
    // the open row: the selected fill and the accent bar; in check mode the checked rows get the
    // soft tint (fading in with their check) and no bar, and nothing moves
    let on = st.selected && !st.checks;
    let base = if st.hot { if st.pressed { pal.press } else { pal.hover } }
        else if row.row_tint.alpha() > 0 { mix(pal.page, col(row.row_tint), row.row_tint.alpha() as f32 / 255.0) }
        else { pal.page };
    let fill = if on { pal.on }
        else if st.check > 0.0 { mix(base, if st.hot { mix(check_tint(&pal), pal.hover, 0.35) } else { check_tint(&pal) }, st.check) }
        else if st.ctx { pal.hover }
        else { base };
    // the row a context menu is open for (outside the selection): outlined, the reader untouched
    if st.ctx { p.frame(b, m.radius, fill, super::ctxtarget::mark_color(&pal)); } else if fill != pal.page { p.rbox(b, m.radius, fill); }
    if on {
        let inset = if dense { (b.h / 2.0 - 6.0).max(4.0) } else { 10.0 };
        p.rbox(Rect::new(b.x, b.y + inset, 3.0, b.h - 2.0 * inset), tk::RADIUS_BAR, pal.accent);
    }
    if st.cursor { mdshared_ui::focus::draw_ring(p, &pal, b, m.radius); }
    // the unread dot, left 4 at the middle of the row (the open row keeps it too); a checked
    // one-line row (no avatar to turn) shows a small check there instead
    if dense && st.check > 0.0 {
        p.icon(icons::CHECK, 10.0, r.x + DENSE_MARK_OFFSET, b.cy(), mix(base, pal.accent, st.check));
    } else if dense && st.checks && st.avatar_hot {
        let mark = Rect::new(r.x + DENSE_MARK_OFFSET - 5.0, b.cy() - 5.0, 10.0, 10.0);
        p.outline(mark, tk::RADIUS_TRACK, pal.accent);
        if row.unread { p.rbox(mark.inset(3.0), tk::RADIUS_TRACK, pal.accent); }
    } else if row.unread { p.rbox(Rect::new(b.x + 4.0, b.cy() - 3.0, 6.0, 6.0), tk::RADIUS_XS, pal.accent); }
    let strong = if row.unread { Face::Semibold } else { Face::Ui };
    let sender = if row.draft { format!("Draft \u{b7} {}", row.sender) } else { row.sender.clone() };
    let sender_c = if row.draft { pal.danger } else { pal.text };
    let snippets = crate::search_ui::segments(&row.id);
    let subject = || match_text(&row.subject, snippets.as_ref().map(|s| s.0.as_slice()), true);
    let preview = || match_text(&row.preview, snippets.as_ref().map(|s| s.1.as_slice()), false);
    let (sender_x, sx, right) = line_one;
    let right = geo.right.min(right);
    if dense {
        let size = if r.h < 30.0 * m.text_scale.max(1.0) { m.text_small } else { m.text };
        let y = b.cy();
        let mx = if replace_status { right } else { compact_status(p, &pal, m, row, sx, right, y) };
        sender_and_count(p, &pal, strong, size, sender_x, y, &sender, sender_c, (sx.min(mx) - sender_x - 12.0).max(0.0), row.similar_count());
        let room = (mx - sx).max(0.0);
        if room > 0.0 {
            let (text, hits) = subject();
            let sw = draw_hit_text(p, &pal, strong, size, sx, y, &text, pal.text, room, &hits);
            let px = sx + sw + 12.0;
            if mx - px > 40.0 {
                let (text, hits) = preview();
                draw_hit_text(p, &pal, Face::Ui, size, px, y, &text, pal.muted, mx - px, &hits);
            }
        }
        return;
    }
    let [y1, y2, y3] = geo.lines;
    // The avatar and its check share the same tile beside the text and quick actions.
    let x = geo.text_x;
    // the letters of the first two words, as the reader and the switcher draw them
    let pic = (st.check <= 0.0 && !st.avatar_hot).then(|| sender_look.picture(&row.avatar_sender)).flatten();
    draw_avatar_check(p, cols, geo.avatar, &row.sender, &row.initials, st.check, st.avatar_hot && st.check <= 0.0, pic.as_ref());
    // line 1: sender, the marks, the time
    let tw = p.text_right(Face::Ui, m.text_small, right, y1, &row.time, pal.muted);
    let mx = marks(p, &pal, row, right - tw - 6.0, y1, 19.0);
    sender_and_count(p, &pal, strong, m.text, sender_x, y1, &sender, sender_c, (mx - sender_x - 4.0).max(0.0), row.similar_count());
    let right = geo.right - if more { 30.0 } else { 0.0 };
    // line 2: subject and the conversation's size
    let mut sx = right;
    if row.threads > 1 {
        let n = row.threads.to_string();
        let w = (p.measure(Face::Ui, m.text_label, &n) + 10.0).max(18.0);
        let pill = Rect::new(right - w, y2 - 8.0, w, 16.0);
        p.frame(pill, tk::RADIUS_POPUP, pal.page, pal.line);
        p.text_center(Face::Ui, m.text_label, pill, &n, pal.muted);
        sx = pill.x - 6.0;
    }
    let (text, hits) = subject();
    draw_hit_text(p, &pal, strong, m.text, x, y2, &text, pal.text, sx - x, &hits);
    // line 3: preview and the tags as chips (kit .chip: 20 px, radius 10, a 7 px dot and the name)
    let mut px = right;
    if let Some(chip) = code {
        p.rbox(chip, tk::RADIUS_TILE, pal.on);
        p.text(Face::Semibold, m.text_small, chip.x + 8.0, chip.cy(), &row.code, pal.text, chip.w - 28.0);
        p.icon(RowAction::CopyCode.icon(), 12.0, chip.right() - 11.0, chip.cy(), pal.muted);
        px = chip.x - 6.0;
    }
    for (c, name) in row.tags.iter().zip(&row.tag_names).take(3).rev() {
        let tw = p.measure(Face::Ui, m.text_caption, name).min(90.0);
        let w = 8.0 + 7.0 + 5.0 + tw + 8.0;
        if px - w < x + 60.0 { break; }
        let chip = Rect::new(px - w, y3 - 10.0, w, 20.0);
        p.frame(chip, tk::RADIUS_CHIP, pal.hover, pal.line);
        p.rbox(Rect::new(chip.x + 8.0, chip.cy() - 3.5, 7.0, 7.0), tk::RADIUS_DOT, col(*c));
        p.text(Face::Ui, m.text_caption, chip.x + 20.0, chip.cy(), name, pal.muted, tw);
        px = chip.x - 6.0;
    }
    let (text, hits) = preview();
    draw_hit_text(p, &pal, Face::Ui, m.text_secondary, x, y3, &text, pal.muted, px - x, &hits);
}

/// The sender, and for a similar-emails group the number of its messages after it ("no.reply 3",
/// `crate::similar`): the name is cut with … before the count is.
#[allow(clippy::too_many_arguments)]
fn sender_and_count(p: &mut Painter, pal: &Palette, face: Face, size: f32, x: f32, y: f32, sender: &str, ink: Rgb, room: f32, count: Option<usize>) {
    let Some(n) = count.map(|n| n.to_string()) else {
        p.text(face, size, x, y, sender, ink, room);
        return;
    };
    const GAP: f32 = 5.0;
    let nw = p.measure(Face::Ui, size, &n);
    let used = p.text(face, size, x, y, sender, ink, (room - nw - GAP).max(0.0));
    p.text(Face::Ui, size, x + used + GAP, y, &n, pal.muted, nw.min((room - used - GAP).max(0.0)));
}

fn match_text<'a>(text: &'a str, segments: Option<&[(String, bool)]>, subject: bool)
    -> (std::borrow::Cow<'a, str>, Vec<std::ops::Range<usize>>) {
    if let Some(segments) = segments.filter(|s| !s.is_empty() && !text.is_empty()) {
        let mut shown = String::new();
        let mut ranges = Vec::new();
        for (part, marked) in segments {
            let from = shown.len();
            shown.push_str(&part.replace(['\r', '\n'], " "));
            if *marked { ranges.push(from..shown.len()); }
        }
        return (shown.into(), ranges);
    }
    (text.into(), crate::search_ui::match_ranges(text, subject))
}

/// Keep the single shaped/elided line, overlaying only the matched glyphs in accent ink.
pub(super) fn draw_hit_text(p: &mut Painter, pal: &Palette, face: Face, size: f32, x: f32, y: f32, text: &str, ink: Rgb, width: f32,
                            hits: &[std::ops::Range<usize>]) -> f32 {
    if hits.is_empty() || width <= 0.0 { return p.text(face, size, x, y, text, ink, width); }
    let shown = p.elide(face, size, text, width);
    let used = p.text(face, size, x, y, &shown, ink, width);
    let prefix = if shown == text { shown.as_str() } else { shown.strip_suffix('…').unwrap_or_default() };
    let stops = p.caret_stops(face, size, &shown);
    for hit in hits.iter().take_while(|r| r.start < prefix.len()) {
        let from = prefix[..hit.start].chars().count();
        let to = prefix[..hit.end.min(prefix.len())].chars().count();
        let (Some(&a), Some(&b)) = (stops.get(from), stops.get(to)) else { continue };
        let clip = p.clip(Rect::new(x + a.min(b), y - size, (a - b).abs(), size * 2.0));
        p.text(face, size, x, y, &shown, pal.accent, width);
        p.restore(clip);
    }
    used
}

/// The star and the clip, right to left from `mx`; answers where they end.
fn compact_status(p: &mut Painter, pal: &Palette, m: &Metrics, row: &Mail, subject: f32, right: f32, y: f32) -> f32 {
    const STEP: f32 = 21.0;
    const GAP: f32 = 8.0;
    let mark_width = row_marks(pal, row).count() as f32 * STEP;
    let date_room = (right - subject - mark_width - GAP).max(0.0);
    let time = p.measure(Face::Ui, m.text_small, &row.time).min(date_room);
    let right = if time > 0.0 {
        p.text(Face::Ui, m.text_small, right - time, y, &row.time, pal.muted, time);
        right - time - GAP
    } else { right };
    marks(p, pal, row, right, y, STEP)
}

fn row_marks(pal: &Palette, row: &Mail) -> impl Iterator<Item = (&'static str, Rgb)> {
    [
        (row.pinned, mdshared_ui::glyph::PIN, pal.accent),
        (row.flagged, icons::STAR, tk::STAR),
        (row.attach, icons::CLIP, pal.muted),
        (row.conversation.is_some() && row.answered, icons::REPLY, pal.muted),
        (row.conversation.is_some() && row.forwarded, icons::FWD, pal.muted),
    ].into_iter().filter_map(|(on, icon, ink)| on.then_some((icon, ink)))
}

fn marks(p: &mut Painter, pal: &Palette, row: &Mail, mut mx: f32, y: f32, step: f32) -> f32 {
    for (icon, ink) in row_marks(pal, row) {
        p.icon(icon, 13.0, mx - 6.0, y, ink);
        mx -= step;
    }
    mx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_list_that_fits_its_view_says_so_and_asks_for_more_by_itself() {
        let rows = |n: usize| (0..n).map(|i| Mail { id: format!("m{i}"), ..Default::default() }).collect::<Vec<_>>();
        let mut l = MessageList::new(78.0, 28.0);
        l.replace(rows(3));
        assert!(!l.fits(), "no view height yet: unknown");
        l.set_view(600.0);
        assert!(l.fits(), "three rows in 600 px: the wheel cannot move it (a folded first page)");
        l.replace(rows(40));
        assert!(!l.fits());
    }

    #[test]
    fn pr65_21_hover_action_opacity_tracks_arming_in_every_layout() {
        use RowAction::{Archive, Delete, Spam};
        let mut list = list(&[("", 1)], 200.0);
        let id = list.rows[0].id.clone();
        let metrics = Metrics::default();
        let start = Instant::now();
        for height in [26.0, 32.0, 78.0, 86.0] {
            for corner in [None, Some("top-left"), Some("top-right"), Some("bottom-left"), Some("bottom-right")] {
                for more in [false, true] {
                    let controls = RowControls { more, floating: corner.is_some(), corner: corner.unwrap_or("").into(),
                        actions: vec![Delete, Archive, Spam] };
                    let row = Rect::new(285.0, 193.0, 995.0, height);
                    for action in [Delete, Archive, Spam] {
                        let button = controls.rect_of(row, &metrics, &list.rows[0], action).unwrap();
                        let point = (button.cx(), button.cy());
                        list.painted_actions.clear();
                        record_painted_action(&mut list.painted_actions, &[], &id, action, button, button, Some(start));
                        let mut previous_alpha = 0.0;
                        for ms in [0, 120, 299, 300, 500] {
                            let now = start + Duration::from_millis(ms);
                            let alpha = list.painted_actions[0].opacity(now, true);
                            let armed = list.action_accepts_press(0, action, point, point, now);
                            assert_eq!(alpha == 1.0, armed, "{action:?} at {ms} ms in {height}px, {corner:?}, More={more}");
                            assert_eq!(armed, ms >= 300);
                            if ms <= 300 { assert!(alpha > previous_alpha, "the button should fade in"); }
                            previous_alpha = alpha;
                        }
                        let keyboard = std::mem::take(&mut list.painted_actions);
                        record_painted_action(&mut list.painted_actions, &[], &id, action, button, button, None);
                        assert_eq!(list.painted_actions[0].opacity(start, true), 1.0);
                        assert!(list.action_accepts_press(0, action, point, point, start));
                        list.painted_actions.clear();
                        record_painted_action(&mut list.painted_actions, &keyboard, &id, action, button, button, None);
                        assert!(!list.action_accepts_press(0, action, point, point, start), "changing focus must not skip an active hover dwell");
                    }
                }
            }
        }
    }

    #[test]
    fn pr65_22_clicking_the_same_dense_tick_rechecks_only_that_row() {
        for height in [26.0, 32.0] {
            let mut list = MessageList::new(height, 28.0);
            let area = Rect::new(285.0, 80.0, 382.0, 620.0);
            list.set_view(area.h);
            list.replace(rows(&[("", 50)]));
            list.select_all();
            let row = list.row_rect(area, 2).unwrap();
            let point = (row.x + DENSE_MARK_OFFSET, row.cy());
            for expected in [49, 50] {
                assert_eq!(list.hit(area, point.0, point.1), Some(Hit::Row(2)));
                list.click(2, Mods::default());
                list.release_tick(area, point.0, point.1);
                assert_eq!(list.selected_count(), expected, "check at {height}px");
                assert_eq!(list.sel.iter().collect::<Vec<_>>(), (0..50).filter(|i| *i != 2 || expected == 50).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn pr65_24_star_read_and_menus_are_fully_visible_immediately() {
        let mut list = list(&[("", 1)], 200.0);
        let id = list.rows[0].id.clone();
        let rect = Rect::new(300.0, 50.0, 26.0, 22.0);
        let point = (rect.cx(), rect.cy());
        let start = Instant::now();
        for action in [RowAction::Star, RowAction::Read, RowAction::More, RowAction::Tag] {
            list.painted_actions.clear();
            record_painted_action(&mut list.painted_actions, &[], &id, action, rect, rect, Some(start));
            for ms in [0, 120, 240] {
                let now = start + Duration::from_millis(ms);
                assert!(list.action_accepts_press(0, action, point, point, now), "{action:?} at {ms} ms");
                assert_eq!(list.painted_actions[0].opacity(now, true), 1.0);
                assert_eq!(list.painted_actions[0].redraw_in(now, true), None);
            }
        }
    }

    #[test]
    fn pr65_25_reduce_motion_holds_the_pending_opacity_and_wakes_at_arm_time() {
        let start = Instant::now();
        let action = PaintedAction {
            id: "message".into(), action: RowAction::Delete,
            bounds: Rect::default(), visible: Rect::default(), since: Some(start),
        };
        let pending = action.opacity(start, false);
        assert!(pending > 0.0 && pending < 1.0);
        let mut last_fade = 0.0;
        for ms in [0, 120, 240, 299] {
            let now = start + Duration::from_millis(ms);
            let remaining = Duration::from_millis(300 - ms);
            assert_eq!(action.opacity(now, false), pending, "Reduce motion at {ms} ms");
            assert_eq!(action.redraw_in(now, false), Some(remaining));
            let fade = action.opacity(now, true);
            assert!(fade > last_fade && fade < 1.0);
            assert_eq!(action.redraw_in(now, true), Some(remaining.min(Duration::from_millis(16))));
            last_fade = fade;
        }
        for animate in [false, true] {
            let armed = start + Duration::from_millis(300);
            assert_eq!(action.opacity(armed, animate), 1.0);
            assert_eq!(action.redraw_in(armed, animate), None);
        }
    }

    #[test]
    fn pr65_17_destructive_quick_actions_require_300_ms_of_visible_time() {
        let mut list = list(&[("", 1)], 200.0);
        let id = list.rows[0].id.clone();
        let metrics = Metrics::default();
        let first_frame = Instant::now();
        let mut early = Vec::new();
        for height in [26.0, 32.0, 78.0, 86.0] {
            for corner in [None, Some("top-left"), Some("top-right"), Some("bottom-left"), Some("bottom-right")] {
                for more in [false, true] {
                    let controls = RowControls { more, floating: corner.is_some(), corner: corner.unwrap_or("").into(),
                        actions: vec![RowAction::Delete, RowAction::Archive, RowAction::Spam] };
                    let row = Rect::new(285.0, 193.0, 995.0, height);
                    for action in [RowAction::Delete, RowAction::Archive, RowAction::Spam] {
                        let button = controls.rect_of(row, &metrics, &list.rows[0], action).unwrap();
                        let point = (button.cx(), button.cy());
                        list.painted_actions.clear();
                        record_painted_action(&mut list.painted_actions, &[], &id, action, button, button, Some(first_frame));
                        for ms in [16, 40, 299, 300, 301] {
                            let accepted = list.action_accepts_press(0, action, point, point, first_frame + Duration::from_millis(ms));
                            if accepted != (ms >= 300) { early.push((height, corner, more, action, ms)); }
                        }
                    }
                }
            }
        }
        assert!(early.is_empty(), "{} incorrect decisions. First cases: {:?}", early.len(), &early[..early.len().min(6)]);
    }

    #[test]
    fn pr65_17_repaint_preserves_dwell_only_where_the_same_action_was_visible() {
        let mut list = list(&[("", 2)], 200.0);
        let id = list.rows[0].id.clone();
        let bounds = Rect::new(10.0, 10.0, 26.0, 22.0);
        let upper = Rect::new(10.0, 10.0, 26.0, 11.0);
        let start = Instant::now();
        let later = start + Duration::from_millis(280);
        let now = start + Duration::from_millis(300);
        let first = (20.0, 15.0);
        let exposed = (20.0, 25.0);
        let mut previous = Vec::new();
        record_painted_action(&mut previous, &[], &id, RowAction::Delete, bounds, upper, Some(start));
        record_painted_action(&mut list.painted_actions, &previous, &id, RowAction::Delete, bounds, bounds, Some(later));
        assert!(list.action_accepts_press(0, RowAction::Delete, first, first, now));
        assert!(!list.action_accepts_press(0, RowAction::Delete, exposed, exposed, now));
        assert!(!list.action_accepts_press(0, RowAction::Delete, first, (0.0, 0.0), now));
        assert!(!list.action_accepts_press(1, RowAction::Delete, first, first, now));
        list.clear_action_paint();
        record_painted_action(&mut list.painted_actions, &[], &id, RowAction::Delete, bounds, bounds, Some(later));
        assert!(!list.action_accepts_press(0, RowAction::Delete, first, first, now));

        for action in [RowAction::More, RowAction::Tag] {
            list.clear_action_paint();
            record_painted_action(&mut list.painted_actions, &[], &id, action, bounds, bounds, Some(now));
            assert!(!list.action_accepts_press(0, action, first, (0.0, 0.0), now));
            assert!(list.action_accepts_press(0, action, first, first, now));
        }
    }

    #[test]
    fn pr65_18_pressing_a_dense_tick_keeps_the_other_49_checks() {
        for height in [26.0, 32.0] {
            let mut list = MessageList::new(height, 28.0);
            let area = Rect::new(285.0, 80.0, 382.0, 620.0);
            list.set_view(area.h);
            list.replace(rows(&[("", 50)]));
            list.select_all();
            let row = list.row_rect(area, 2).unwrap();
            let (x, y) = (row.x + 13.0, row.cy());
            assert_eq!(list.hit(area, x, y), Some(Hit::Row(2)));
            list.click(2, Mods::default());
            assert!(list.release_tick(area, x, y), "the painted checkmark must be clickable at {height}px");
            assert_eq!(list.selected_count(), 49);
            assert!(!list.sel.contains(2));
            list.hit(area, row.x + 24.0, y);
            list.click(2, Mods::default());
            assert_eq!(list.sel.single(), Some(2), "the neighbouring sender still opens the row");
        }
    }

    #[test]
    fn pr65_19_compact_status_reserves_all_marks_with_persistent_more() {
        let metrics = Metrics::default();
        let palette = Colours::new(false).pal;
        let mut bmp = mdshared_text::Bitmap::new(400, 55);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let controls = compact_left_controls(true);
        for height in [26.0, 32.0] {
            let rect = Rect::new(0.0, 0.0, 382.0, height);
            let geo = super::super::skeleton::row_geo(rect, &metrics);
            let more = controls.more_rect(rect, &metrics).unwrap();
            let right = more.x - 4.0;
            let marked = Mail { time: "Yesterday".into(), flagged: true, attach: true,
                answered: true, conversation: Some("thread".into()), ..Mail::default() };
            let plain = Mail { time: marked.time.clone(), ..Mail::default() };
            let subject = controls.compact_subject_x(&geo);
            let end = |p: &mut Painter, row: &Mail| compact_status(p, &palette, &metrics, row, subject, right, geo.b.cy());
            let plain_end = end(&mut painter, &plain);
            let marked_end = end(&mut painter, &marked);
            assert_eq!(plain_end - marked_end, 3.0 * 21.0, "reserve a star, paperclip, and reply mark at {height}px");
        }
    }

    #[test]
    fn pr65_20_tag_picker_hangs_from_the_left_floating_tag_button() {
        for more in [false, true] {
            let mut controls = compact_left_controls(more);
            controls.actions.push(RowAction::Tag);
            let metrics = Metrics::default();
            let row = Rect::new(285.0, 193.0, 995.0, 26.0);
            let message = Mail::default();
            let button = controls.rect_of(row, &metrics, &message, RowAction::Tag).unwrap();
            let (x, y) = controls.action_menu_anchor(row, &metrics, &message, RowAction::Tag, 260.0);
            assert_eq!(y, button.bottom());
            assert!((x..x + 260.0).contains(&button.cx()), "the picker belongs below Tag (persistent More={more})");
        }
    }

    fn compact_left_controls(more: bool) -> RowControls {
        RowControls {
            more,
            floating: true,
            corner: "top-left".into(),
            actions: vec![RowAction::Delete, RowAction::Star, RowAction::Read, RowAction::Archive],
        }
    }

    #[test]
    fn compact_left_actions_leave_room_for_the_hovered_sender() {
        let controls = compact_left_controls(false);
        let metrics = Metrics::default();
        let row = Rect::new(285.0, 193.0, 382.0, 26.0);
        let geo = super::super::skeleton::row_geo(row, &metrics);
        let sender_x = controls.compact_text_left(&geo, &metrics, true);
        let parts = controls.parts(row, &metrics, true);
        assert!(controls.parts(row, &metrics, false).is_empty());
        assert!(parts.iter().any(|(action, _)| *action == RowAction::Delete));
        assert!(parts.iter().all(|(_, button)| button.right() < sender_x), "left buttons must end before the hovered sender starts");
        assert_eq!(controls.hit(row, &metrics, &Mail::default(), true, sender_x + 12.0, row.cy()), None);
    }

    #[test]
    fn pr65_14_compact_subject_column_ignores_status_width_and_hover() {
        let metrics = Metrics::default();
        for more in [false, true] {
            let controls = compact_left_controls(more);
            for height in [26.0, 32.0] {
                let row = Rect::new(285.0, 193.0, 382.0, height);
                let geo = super::super::skeleton::row_geo(row, &metrics);
                let other = super::super::skeleton::row_geo(Rect::new(row.x, row.bottom(), row.w, row.h), &metrics);
                let (sender, subject) = compact_columns(&controls, &geo, &metrics, false);
                let (hovered_sender, hovered_subject) = compact_columns(&controls, &geo, &metrics, true);
                assert_eq!(sender, geo.text_x, "the idle sender starts at the usual left inset");
                assert_eq!(subject, hovered_subject, "hover must not move the subject column");
                assert_eq!(subject, compact_columns(&controls, &other, &metrics, false).1, "rows share a subject column");
                assert!(hovered_subject - hovered_sender >= 60.0, "the action lane leaves room for the sender");
            }
        }
    }

    #[test]
    fn pr65_11_persistent_more_keeps_its_idle_rectangle() {
        let controls = compact_left_controls(true);
        let metrics = Metrics::default();
        let row = Rect::new(285.0, 193.0, 995.0, 26.0);
        let message = Mail::default();
        let idle = controls.more_rect(row, &metrics).unwrap();
        let hovered = controls.rect_of(row, &metrics, &message, RowAction::More).unwrap();
        assert_eq!(idle, hovered);
        assert_eq!(controls.hit(row, &metrics, &message, true, idle.cx(), idle.cy()), Some(RowAction::More));
    }

    #[test]
    fn pr65_11_left_overflow_menu_anchors_below_its_button() {
        let controls = compact_left_controls(false);
        let metrics = Metrics::default();
        let row = Rect::new(285.0, 193.0, 382.0, 26.0);
        let message = Mail::default();
        assert!(controls.more_rect(row, &metrics).is_none(), "the overflow button only appears on hover");
        let button = controls.rect_of(row, &metrics, &message, RowAction::More).unwrap();
        let (x, y) = controls.action_menu_anchor(row, &metrics, &message, RowAction::More, 240.0);
        assert_eq!(y, button.bottom());
        assert!((x..x + 240.0).contains(&button.cx()), "the popup should open beneath the clicked button");
    }

    fn rows(spec: &[(&str, usize)]) -> Vec<Mail> {
        let mut out = Vec::new();
        for (h, n) in spec {
            for k in 0..*n {
                out.push(Mail { id: format!("{h}-{k}"), header: if k == 0 { h.to_string() } else { String::new() }, sender: "Ada".into(), ..Default::default() });
            }
        }
        out
    }

    fn list(spec: &[(&str, usize)], view: f32) -> MessageList {
        let mut l = MessageList::new(80.0, 28.0);
        l.set_view(view);
        l.replace(rows(spec));
        l
    }

    #[test]
    fn replace_is_told_apart_from_a_rebuild() {
        let mut l = list(&[("", 3)], 600.0);
        assert!(l.take_replaced());
        assert!(!l.take_replaced());
        l.rebuild(rows(&[("", 2)]));
        assert!(!l.take_replaced());
        l.replace(rows(&[("", 2)]));
        assert!(l.take_replaced());
    }

    #[test]
    fn a_gap_moves_the_rows_below_and_belongs_to_no_row() {
        let area = Rect::new(0.0, 0.0, 300.0, 600.0);
        let mut l = list(&[("", 5)], 600.0);
        l.set_gaps(vec![("-2".into(), 30.0)]);
        // ids are "-k": row 2 is "-2"; the rows above stay, the ones from it down sit 30 lower
        assert_eq!(l.row_rect(area, 1).map(|r| r.y), Some(80.0));
        assert_eq!(l.row_rect(area, 2).map(|r| (r.y, r.h)), Some((190.0, 80.0)));
        assert_eq!(l.row_rect(area, 3).map(|r| r.y), Some(270.0));
        assert_eq!(l.hit(area, 10.0, 170.0), None);
        assert_eq!(l.hit(area, 10.0, 191.0), Some(Hit::Row(2)));
        assert_eq!(l.hit(area, 10.0, 159.0), Some(Hit::Row(1)));
        // closed: as before
        l.set_gaps(Vec::new());
        assert_eq!(l.row_rect(area, 2).map(|r| (r.y, r.h)), Some((160.0, 80.0)));
        assert!(!l.has_gaps());
    }

    #[test]
    fn the_sticky_heading_hands_over_at_its_own_height_despite_a_gap() {
        let area = Rect::new(0.0, 100.0, 300.0, 500.0);
        // headings 0 and 1 in flow at 0 and 400; the second carries a 30 gap, so its slot starts at 370
        let flows = [(0, 0.0), (1, 400.0)];
        // at the top nothing sticks
        assert_eq!(sticky_at(area, 0.0, 28.0, &flows, &[]), None);
        // under the first heading: it sticks at the top at its own height
        let (g, r) = sticky_at(area, 50.0, 28.0, &flows, &[]).unwrap();
        assert_eq!((g, r.y, r.h), (Stuck::Group(0), 100.0, 28.0));
        // inside the gap above heading 1 (slot 370..400, heading 28 under the top) the group that lost the row keeps it
        let (g, r) = sticky_at(area, 372.0, 28.0, &flows, &[]).unwrap();
        assert_eq!((g, r.y), (Stuck::Group(0), 100.0));
        // the next heading 20 under the top: pushed up 8, from the heading's drawn top not its slot's
        let (g, r) = sticky_at(area, 380.0, 28.0, &flows, &[]).unwrap();
        assert_eq!((g, r.y), (Stuck::Group(0), 92.0));
        // once heading 1 is above the top it takes over
        assert_eq!(sticky_at(area, 401.0, 28.0, &flows, &[]).map(|(g, r)| (g, r.y)), Some((Stuck::Group(1), 100.0)));
    }

    #[test]
    fn a_removed_heading_stays_sticky_through_its_gap() {
        let area = Rect::new(0.0, 100.0, 300.0, 500.0);
        // Today (flow 0), then a heading whose slot starts at 200 with a 108 gap (a 28 heading and an 80 row gone)
        let flows = [(0, 0.0), (1, 308.0)];
        let ghosts = [(200.0, 308.0)];
        assert_eq!(sticky_at(area, 150.0, 28.0, &flows, &ghosts).map(|(g, _)| g), Some(Stuck::Group(0)));
        // in the gap the removed heading stays, not Today
        assert_eq!(sticky_at(area, 230.0, 28.0, &flows, &ghosts).map(|(g, r)| (g, r.y)), Some((Stuck::Ghost(0), 100.0)));
        // the heading below nears: it pushes the ghost up
        assert_eq!(sticky_at(area, 290.0, 28.0, &flows, &ghosts).map(|(g, r)| (g, r.y)), Some((Stuck::Ghost(0), 90.0)));
        // gap closed: the heading below takes over
        assert_eq!(sticky_at(area, 310.0, 28.0, &flows, &[(200.0, 200.0)]).map(|(g, _)| g), Some(Stuck::Group(1)));
    }

    #[test]
    fn the_shape_is_the_groups_as_laid_out() {
        let l = list(&[("Today", 3), ("Yesterday", 2)], 400.0);
        assert_eq!(l.shape(), vec![(Some("Today".into()), 3), (Some("Yesterday".into()), 2)]);
    }

    #[test]
    fn rows_fall_under_their_date_headings() {
        let l = list(&[("Today", 3), ("Yesterday", 2), ("Monday", 4)], 400.0);
        assert_eq!(l.headings(), vec![("Today".into(), 3), ("Yesterday".into(), 2), ("Monday".into(), 4)]);
        // headings and rows in one index space, the rows keep their positions
        let area = Rect::new(0.0, 0.0, 300.0, 400.0);
        assert_eq!(l.hit(area, 10.0, 10.0), Some(Hit::Heading(0)));
        assert_eq!(l.hit(area, 10.0, 28.0 + 1.0), Some(Hit::Row(0)));
        assert_eq!(l.hit(area, 10.0, 28.0 + 3.0 * 80.0 + 1.0), Some(Hit::Heading(1)));
        assert_eq!(l.row_rect(area, 3).map(|r| r.y), Some(28.0 * 2.0 + 3.0 * 80.0));
        // no date groups: one group, no heading
        let flat = list(&[("", 5)], 400.0);
        assert!(flat.headings().is_empty());
        assert_eq!(flat.hit(area, 10.0, 1.0), Some(Hit::Row(0)));
    }

    #[test]
    fn the_heading_of_the_group_on_top_sticks() {
        let mut l = list(&[("Today", 10), ("Yesterday", 10)], 300.0);
        l.set_scroll(28.0 + 5.0 * 80.0);
        let area = Rect::new(0.0, 0.0, 300.0, 300.0);
        assert_eq!(l.hit(area, 10.0, 5.0), Some(Hit::Heading(0)), "Today stays on top while its rows scroll");
        // the cursor never stops on a heading
        l.sel.select_only(9);
        assert_eq!(l.nav(Nav::Down), Some(10), "from the last of Today to the first of Yesterday");
    }

    #[test]
    fn keys_move_and_extend_the_selection() {
        let mut l = list(&[("Today", 3), ("Yesterday", 3)], 200.0);
        assert_eq!(l.key(Nav::Down, false), Some(0), "no cursor: Down starts at the first row");
        assert_eq!(l.key(Nav::Down, false), Some(1));
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-1"));
        assert_eq!(l.key(Nav::Down, true), Some(2));
        assert_eq!(l.key(Nav::Down, true), Some(3));
        assert_eq!(l.selected_count(), 3, "Shift runs from the anchor across the heading");
        assert!(l.single().is_none());
        assert_eq!(l.key(Nav::End, false), Some(5));
        assert_eq!(l.selected_count(), 1);
        assert!(l.scroll() > 0.0, "End shows the last row");
        assert_eq!(l.key(Nav::Home, false), Some(0));
        assert_eq!(l.scroll(), 0.0);
        assert_eq!(l.key(Nav::Up, false), Some(0), "at the top Up stays");
        // a page moves by the view
        let r = l.key(Nav::PageDown, false).unwrap();
        assert!(r >= 2, "{r}");
    }

    /// The centre of row `r`'s avatar in `area`.
    fn avatar_at(l: &MessageList, area: Rect, r: usize) -> (f32, f32) {
        let a = l.avatar_rect(l.row_rect(area, r).unwrap()).unwrap();
        (a.cx(), a.cy())
    }

    #[test]
    fn a_click_on_an_avatar_checks_its_row_in_place() {
        let mut l = list(&[("", 6)], 600.0);
        let area = Rect::new(0.0, 0.0, 300.0, 600.0);
        l.click(0, Mods::default());
        assert!(!l.checks(), "one row open is not check mode");
        // the avatar of another row: check mode with that row alone checked (Bulwark), the open
        // row is not added
        let (x, y) = avatar_at(&l, area, 2);
        assert!(matches!(l.hit(area, x, y), Some(Hit::Row(2))));
        l.click(2, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2]);
        assert!(l.checks() && l.checking(), "one checked row keeps check mode");
        // more avatars add their rows
        let (x, y) = avatar_at(&l, area, 4);
        l.hit(area, x, y);
        l.click(4, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2, 4]);
        // a checked avatar: the press keeps it (a drag may start there), the release drops it
        let (x, y) = avatar_at(&l, area, 4);
        l.hit(area, x, y);
        l.click(4, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2, 4]);
        assert!(l.release_tick(area, x, y));
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2]);
        assert!(l.checks(), "still in check mode with one checked");
        // released elsewhere (dragged away): it stays
        let (x, y) = avatar_at(&l, area, 2);
        l.hit(area, x, y);
        l.click(2, Mods::default());
        assert!(!l.release_tick(area, x + 200.0, y + 100.0));
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2]);
        // the last one unchecked leaves check mode
        l.hit(area, x, y);
        l.click(2, Mods::default());
        assert!(l.release_tick(area, x, y));
        assert!(l.sel.is_empty() && !l.checks());
        // a right press on an avatar is a press on the row
        let (x, y) = avatar_at(&l, area, 1);
        l.hit(area, x, y);
        l.forget_tick();
        l.click(1, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1]);
        assert!(!l.checks());
        // in check mode a plain click beside the avatar opens that row alone and leaves check mode
        let (x, y) = avatar_at(&l, area, 3);
        l.hit(area, x, y);
        l.click(3, Mods::default());
        assert!(l.checks());
        let r = l.row_rect(area, 5).unwrap();
        l.hit(area, r.right() - 20.0, r.cy());
        l.click(5, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![5]);
        assert!(!l.checks());
    }

    #[test]
    fn rows_without_an_avatar_have_no_check_target() {
        // the one-line densities: no avatar, so a press anywhere is a press on the row
        let mut l = MessageList::new(32.0, 28.0);
        l.set_view(400.0);
        l.replace(rows(&[("", 5)]));
        let area = Rect::new(0.0, 0.0, 300.0, 400.0);
        let r = l.row_rect(area, 1).unwrap();
        assert!(!l.on_tick(area, 1, r.x + 26.0, r.cy()));
        l.hit(area, r.x + 26.0, r.cy());
        l.click(1, Mods::default());
        assert!(!l.checks());
        // the avatar's place follows the density: 40 px in a Comfortable row
        let mut c = MessageList::new(96.0, 28.0);
        c.set_view(400.0);
        c.replace(rows(&[("", 3)]));
        let a = c.avatar_rect(c.row_rect(area, 0).unwrap()).unwrap();
        assert_eq!((a.x, a.y, a.w), (20.0, 15.0, 40.0));
    }

    #[test]
    fn x_and_space_check_the_cursor_row_and_arrows_keep_the_checks() {
        let mut l = list(&[("Today", 6)], 600.0);
        l.click(1, Mods::default());
        // x on the open row: check mode with it checked
        assert!(l.toggle_check());
        assert!(l.checks());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1]);
        // the arrows move the cursor only; x checks the row it is on
        assert_eq!(l.key_cursor(Nav::Down), Some(2));
        assert_eq!(l.key_cursor(Nav::Down), Some(3));
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1]);
        l.toggle_check();
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1, 3]);
        l.key_cursor(Nav::Up);
        l.key_cursor(Nav::Up);
        l.toggle_check();
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![3]);
        l.key_cursor(Nav::Down);
        l.key_cursor(Nav::Down);
        l.toggle_check();
        assert!(l.sel.is_empty() && !l.checks(), "the last check gone: check mode ends");
        // nothing selected and no cursor: the first row shown
        let mut l = list(&[("Today", 3)], 600.0);
        assert!(l.toggle_check());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![0]);
    }

    /// The keyboard's menu on the list targets the cursor row as a right press does: with A and B
    /// checked and the cursor moved to an unchecked E, the menu acts on E alone, never on A and B.
    #[test]
    fn the_menu_key_targets_the_cursor_row_like_a_right_press() {
        let mut l = list(&[("Today", 6)], 600.0);
        l.click(0, Mods::default());
        assert!(l.toggle_check());
        l.key_cursor(Nav::Down);
        l.toggle_check();
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![0, 1]);
        for _ in 0..3 { l.key_cursor(Nav::Down); }
        assert_eq!(l.context_key(), Some(4));
        assert_eq!(l.ctx_row(), Some(4), "E alone");
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![0, 1], "the checks stay");
        // on a checked row: the selection is the target
        for _ in 0..3 { l.key_cursor(Nav::Up); }
        assert_eq!(l.context_key(), Some(1));
        assert_eq!(l.ctx_row(), None);
    }


    /// The probe of the one right-click rule (`ctxtarget`), the same three steps in each list:
    /// select A, right-click B (B alone is the target, the selection stays), then right-click inside
    /// a two-row selection (the selection is the target).
    #[test]
    fn context_probe_mail_list() {
        let mut l = list(&[("", 6)], 600.0);
        let id = |l: &MessageList, r: usize| l.rows[r].id.clone();
        l.click(0, Mods::default());
        l.context_press(2);
        assert_eq!(l.menu_targets(), vec![id(&l, 2)], "B alone");
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![0], "A stays selected");
        l.click(1, Mods { ctrl: true, ..Mods::default() });
        l.context_press(1);
        assert_eq!(l.menu_targets(), vec![id(&l, 0), id(&l, 1)], "the selection");
    }
    #[test]
    fn a_right_press_targets_its_row_and_leaves_the_selection() {
        let mut l = list(&[("", 6)], 600.0);
        l.click(1, Mods::default());
        // another row: targeted alone, the selection (the open message) stays
        l.context_press(4);
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1]);
        assert_eq!(l.ctx_row(), Some(4));
        // the next right press retargets
        l.context_press(2);
        assert_eq!(l.ctx_row(), Some(2));
        // a row of the selection targets the selection
        l.click(3, Mods { ctrl: true, ..Mods::default() });
        l.context_press(3);
        assert_eq!(l.ctx_row(), None);
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1, 3]);
        assert_eq!(l.sel.cursor(), Some(3));
        // the target follows its message through a rebuild, and goes with a new list
        l.context_press(5);
        let mut fresh = rows(&[("", 6)]);
        fresh.remove(0);
        l.rebuild(fresh);
        assert_eq!(l.ctx_row(), Some(4));
        l.replace(rows(&[("", 2)]));
        assert_eq!(l.ctx_row(), None);
    }

    #[test]
    fn new_mail_above_a_list_at_its_top_slides_in() {
        let mut l = list(&[("Today", 10)], 400.0);
        assert_eq!(l.scroll(), 0.0);
        let mut fresh = rows(&[("Today", 2)]);
        for m in &mut fresh { m.id = format!("new-{}", m.id); }
        let mut more = rows(&[("Today", 10)]);
        more[0].header.clear();
        fresh.extend(more);
        l.rebuild(fresh.clone());
        // this frame still shows the rows it showed; the slide starts there and ends at the top
        assert_eq!(l.scroll(), 160.0);
        assert_eq!(l.take_slide(), Some(160.0));
        assert_eq!(l.take_slide(), None);
        // scrolled away from the top: the view stays on its rows, no slide
        let mut l = list(&[("Today", 30)], 400.0);
        l.set_scroll(300.0);
        let mut fresh2 = rows(&[("Today", 2)]);
        for m in &mut fresh2 { m.id = format!("new-{}", m.id); }
        let mut more = rows(&[("Today", 30)]);
        more[0].header.clear();
        fresh2.extend(more);
        l.rebuild(fresh2);
        assert_eq!(l.scroll(), 460.0);
        assert_eq!(l.take_slide(), None);
        // rows that moved about (not new ones) do not slide
        let mut l = list(&[("Today", 10)], 400.0);
        let mut moved = rows(&[("Today", 10)]);
        moved.swap(0, 3);
        l.rebuild(moved);
        assert_eq!(l.take_slide(), None);
        // two quick arrivals: the second lands while the first slides; it slides too, from where
        // the view is, so no new row is left above the view
        let mut l = list(&[("Today", 10)], 400.0);
        let with_new = |n: usize, base: &[Mail]| { let mut v: Vec<Mail> = (0..n).map(|k| Mail { id: format!("n{}-{k}", base.len()), header: if k == 0 { "Today".into() } else { String::new() }, sender: "Ada".into(), ..Default::default() }).collect(); let mut b = base.to_vec(); b[0].header.clear(); v.extend(b); v };
        let first = with_new(1, &l.rows);
        l.rebuild(first);
        assert_eq!(l.take_slide(), Some(80.0));
        l.set_sliding(true);
        l.set_scroll(30.0);
        let second = with_new(1, &l.rows);
        l.rebuild(second);
        let s = l.take_slide().expect("the second arrival slides");
        assert_eq!(s, l.scroll());
        assert_eq!(s, 110.0, "the view kept: 30 into the slide plus the new row");
        // a wheel during the slide takes it over
        let mut l = list(&[("Today", 10)], 400.0);
        l.rebuild(fresh);
        l.scroll_by(-10.0);
        assert_eq!(l.take_slide(), None);
    }

    #[test]
    fn a_list_that_came_back_stays_at_its_top_until_its_refresh_is_decided() {
        // the rows the refresh brings: new ones above the ones the list landed on
        let fresh = |base: &[Mail]| {
            let mut v: Vec<Mail> = (0..2).map(|k| Mail { id: format!("new{}-{k}", base.len()), header: if k == 0 { "Today".into() } else { String::new() }, sender: "Ada".into(), ..Default::default() }).collect();
            let mut b = base.to_vec();
            b[0].header.clear();
            v.extend(b);
            v
        };
        // the list came back (another folder or page was open) and its refresh brought rows in
        // above the ones it landed on: the view stays at the top, no slide
        let mut l = list(&[("Today", 10)], 400.0);
        l.came_back();
        l.rebuild(fresh(&l.rows));
        assert_eq!(l.scroll(), 0.0, "the refreshed rows did not carry the view down");
        assert_eq!(l.take_slide(), None);
        // another rebuild meanwhile (a sync landing elsewhere) does not end the return either
        l.rebuild(fresh(&l.rows));
        assert_eq!(l.scroll(), 0.0);
        assert_eq!(l.take_slide(), None);
        // the refresh decided (applied, rejected or failed): the return ends, arrivals slide
        l.end_came_back();
        l.rebuild(fresh(&l.rows));
        assert_eq!(l.take_slide(), Some(160.0));
        // a scroll of the user ends the return too: the place is kept as always
        let mut plain = list(&[("Today", 10)], 400.0);
        let mut back = list(&[("Today", 10)], 400.0);
        back.came_back();
        plain.scroll_by(-10.0);
        back.scroll_by(-10.0);
        plain.rebuild(fresh(&plain.rows));
        back.rebuild(fresh(&back.rows));
        assert_eq!(back.scroll(), plain.scroll(), "a scrolled list keeps the place with and without the return");
        assert_eq!(back.take_slide(), plain.take_slide());
        // so does a landing: a fresh list is not a return
        let mut plain = list(&[("Today", 10)], 400.0);
        let mut back = list(&[("Today", 10)], 400.0);
        back.came_back();
        plain.replace(rows(&[("Today", 10)]));
        back.replace(rows(&[("Today", 10)]));
        plain.rebuild(fresh(&plain.rows));
        back.rebuild(fresh(&back.rows));
        assert_eq!(back.scroll(), plain.scroll(), "a landing ends the return");
        assert_eq!(back.take_slide(), plain.take_slide());
    }

    #[test]
    fn clicks_select_one_add_with_ctrl_and_run_with_shift() {
        let mut l = list(&[("Today", 6)], 600.0);
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let shift = Mods { shift: true, ..Mods::default() };
        l.click(1, Mods::default());
        l.click(3, ctrl);
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1, 3]);
        l.click(5, shift);
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![3, 4, 5], "Shift from the last Ctrl click");
        l.click(2, Mods::default());
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-2"));
        l.select_all();
        assert_eq!(l.selected_count(), 6);
        l.click(99, Mods::default());
        assert_eq!(l.selected_count(), 6, "a row that is not there changes nothing");
    }

    #[test]
    fn a_page_appended_keeps_the_place_and_the_selection() {
        let mut l = list(&[("Today", 30)], 400.0);
        l.set_scroll(28.0 + 12.0 * 80.0 + 30.0);
        l.click(14, Mods::default());
        let top_before = l.visible_rows()[0];
        let at = l.scroll();
        // the next page lands: rows of the same day, then an older group
        l.rebuild(rows(&[("Today", 40), ("March", 20)]));
        assert_eq!(l.visible_rows()[0], top_before);
        assert_eq!(l.scroll(), at, "nothing moves on screen");
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-14"));
        // new mail on top (a reload after a push): the same messages stay on screen
        let mut fresh = rows(&[("Today", 2)]);
        for m in &mut fresh { m.id = format!("new-{}", m.id); }
        let mut more = rows(&[("Today", 40), ("March", 20)]);
        more[0].header.clear();
        fresh.extend(more);
        l.rebuild(fresh);
        assert_eq!(l.rows[l.visible_rows()[0]].id, format!("Today-{top_before}"));
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-14"), "the selection follows its message");
        // a message that left the list leaves the selection
        let gone: Vec<Mail> = rows(&[("Today", 10)]);
        l.rebuild(gone);
        assert_eq!(l.selected_count(), 0);
    }

    #[test]
    fn a_page_is_appended_in_place() {
        let mut l = list(&[("Today", 30)], 400.0);
        l.set_scroll(28.0 + 12.0 * 80.0 + 30.0);
        l.click(14, Mods::default());
        let (top, at) = (l.visible_rows()[0], l.scroll());
        let ok = l.append_with(|rows| {
            rows.extend(rows_of_march());
            true
        });
        assert!(ok && l.rows.len() == 50);
        assert_eq!(l.visible_rows()[0], top);
        assert_eq!(l.scroll(), at);
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-14"));
        assert_eq!(l.headings().len(), 2);
        // a refused append leaves the rows as they were
        assert!(!l.append_with(|rows| { rows.push(Mail::default()); false }));
        assert_eq!(l.rows.len(), 50);
    }

    fn rows_of_march() -> Vec<Mail> { rows(&[("March", 20)]) }

    #[test]
    fn the_next_page_is_wanted_near_the_end() {
        let mut l = list(&[("Today", 50)], 400.0);
        assert!(!l.near_end());
        l.set_scroll(f64::MAX);
        assert!(l.near_end());
        // a new list starts at the top with nothing selected
        l.click(3, Mods::default());
        l.replace(rows(&[("Today", 50)]));
        assert_eq!(l.scroll(), 0.0);
        assert_eq!(l.selected_count(), 0);
        assert!(MessageList::new(80.0, 28.0).visible_rows().is_empty());
    }
}
