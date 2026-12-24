//! Finding what changed between two frames and moving the parts of it that are a control's own
//! motion: rows closing their gap, the tab underline, the avatar-to-check turn, new mail sliding
//! in, the list head swapping to the selection bar, popups and dialogs coming and going, hover
//! states, and the skeleton's gate and pulse. The motions are in `ui/fx.rs`; the toolkit's
//! animator does the timing and keeps the window asleep when nothing moves.
//!
//! Content does not move: another folder, another message, another view or layout (sidebar,
//! panes, composer) is on screen in the first frame after the input, as with Reduce motion. No
//! region is blended from the last frame's pixels over it (`design/MOTION.md`).
//!
//! Changes are found at the start of a frame by comparing a few cheap keys with the last frame's
//! (no event handler knows about any of this); for a hover, a popup and the list head the
//! region's old pixels are saved, the frame draws the new state as always, and `finish` blends.
//! A scroll is never animated (the rows moved but are the same ones), and a window whose motion
//! is off or reduced begins nothing.
use super::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use crate::ui::fx::{self, Slot};
use crate::ui::skeleton;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// What the last frame showed, as far as motion cares.
#[derive(Clone, Debug, PartialEq)]
struct Keys {
    view: RailItem,
    layout: (bool, bool, bool, bool),
    /// The Calendar's own view (Day, Week, ...), while it is the screen.
    cal_view: Option<u8>,
    /// The admin view's page and sub-page, while it is the screen.
    admin_page: Option<u16>,
    list: u8,
    ids: u64,
    scroll: u64,
    reader: (u8, Option<String>),
    /// A dialog, a text box's edit menu, another light popup (the search's, the centre). The
    /// window's menu is the kit's (`kit::menu`), and the sidebar's question is the dialog
    /// builder's (`ui::dialog`): both come and go with their own presence.
    overlay: (bool, bool, bool),
    /// The list head is the selection bar (check mode).
    selbar: bool,
    /// What the list's head names (the folder or the search): another one swaps with the rows
    /// and does not fade (the head's own blend is only the selection bar coming and going).
    head_of: (Option<String>, Option<String>, Option<ActiveSearch>),
}

pub(super) struct Fx {
    /// The list's head (the selection bar coming and going).
    head: Slot,
    /// A dialog or a text box's edit menu coming or going (the whole window). The window's menu
    /// is not here: it comes and goes with the kit's own motion (`kit::menu`).
    popup: Slot,
    last: Option<Keys>,
    list_since: Option<Instant>,
    reader_since: Option<Instant>,
    /// The message the reader's skeleton wait is for (`reader_gate`).
    reader_for: Option<String>,
    /// The light popup's rectangle last frame (the search's, the centre).
    last_menu: Option<Rect>,
    /// Which window menu was drawn last frame (`WinMenu::identity`): another one enters afresh.
    pub(super) menu_at: Option<usize>,
    /// The window's menu levels as last drawn: what plays its exit once it closed.
    pub(super) menu_leaving: Option<crate::ui::kit::menu::Leaving<super::reading::Pick>>,
    /// The skeletons' phase while they show (the list's, the reader's).
    pub(super) list_skel: Option<f32>,
    pub(super) reader_skel: Option<f32>,
    /// The tab underline's place while it glides (x, width); None: where its tab is.
    pub(super) tab_ul: Option<(f32, f32)>,
    tab_last: Option<Tab>,
    page_since: Option<Instant>,
    /// The Contacts and Files pages' skeleton phase while it shows.
    page_skel: Option<f32>,
    /// The groups of the list the skeleton stands for (headings and row counts: the folder's last
    /// known page, else the real grouping rule's guess), read once as a load starts.
    pub(super) list_shape: Vec<(Option<String>, usize)>,
    /// The groups of each folder's list as last shown, by `Shell::shape_key`.
    shapes: HashMap<String, Vec<(Option<String>, usize)>>,
    /// When the skeletons' pulse began (it ticks at `skeleton::PULSE_MS`, not every frame).
    skel_t0: Option<Instant>,
    /// The ids of the list rows as of the last change, and the one at the top of the view.
    ids: Vec<String>,
    /// The date heading of each of those rows.
    heads: Vec<Option<String>>,
    top: Option<String>,
    /// The gaps closing under removed rows (the row below, the gap's height when it began).
    gaps: Vec<(String, f32)>,
    /// The heading text of a group that went with its rows, by the gap key it left.
    ghosts: Vec<(String, String)>,
    /// The list's scroll as of the last frame (a removal that moved it is not a gap).
    scroll_px: f64,
    /// The check progress of the visible rows that are checked or on their way (check mode), for
    /// the list's drawing (`list::Look::checks`), and whether any is still on its way.
    pub(super) row_checks: Vec<(usize, f32)>,
    checks_moving: bool,
    /// New mail sliding in: the scroll the slide set last frame (a wheel since takes it over).
    slide_at: Option<f64>,
}

impl Fx {
    pub(super) fn new() -> Fx {
        Fx {
            head: Slot::new("fx-head", fx::HEAD_MS),
            popup: Slot::new("fx-popup", fx::POPUP_MS),
            last: None,
            list_since: None,
            reader_since: None,
            reader_for: None,
            last_menu: None,
            menu_at: None,
            menu_leaving: None,
            list_skel: None,
            reader_skel: None,
            tab_ul: None,
            tab_last: None,
            page_since: None,
            page_skel: None,
            list_shape: Vec::new(),
            shapes: HashMap::new(),
            skel_t0: None,
            ids: Vec::new(),
            heads: Vec::new(),
            top: None,
            gaps: Vec::new(),
            ghosts: Vec::new(),
            scroll_px: 0.0,
            row_checks: Vec::new(),
            checks_moving: false,
            slide_at: None,
        }
    }
}

/// Where a slide of new mail is this frame: the scroll the animator gives, or the end (none:
/// it is over, or the user's wheel moved the list since the last frame and took it over).
fn slide_step(set_last: f64, now: f64, value: f64, settled: bool) -> Option<f64> {
    if (now - set_last).abs() > 0.5 { return None; }
    if settled { return None; }
    Some(value.max(0.0))
}

/// The key a list's remembered shape is kept under: the list (folder and tab), whatever changes
/// its grouping (the date groups, unread first) and the day (headings are relative to it).
fn shape_key_of(list: &str, grouped: bool, unread_first: bool, day: chrono::NaiveDate) -> String {
    format!("{list}|{grouped}|{unread_first}|{day}")
}

use crate::ui::list::HEAD;

/// Whether `new` is `old` with rows taken out (and nothing else changed), and the gaps that
/// leaves: each run of removed rows becomes a gap of `row_h` per row above the row that follows
/// it. Where the run ends a group (a heading sat between it and that row), the rows of the
/// earlier groups, and the headings of the groups that went with them (`head_h`), make a gap
/// above that row's heading (key `HEAD` + id), so the heading does not jump. Runs above the top
/// of the view and runs at the end of the list leave none. `old_heads` are the headings of the
/// old rows, `new_heads` those of the new. None: the rows changed otherwise (added, moved,
/// replaced).
fn removal_gaps(old: &[String], new: &[String], old_heads: &[Option<String>], new_heads: &[Option<String>], top: Option<&str>, row_h: f32, head_h: f32) -> Option<Vec<(String, f32)>> {
    removal_plan(old, new, old_heads, new_heads, top, row_h, head_h).map(|(gaps, _)| gaps)
}

/// `removal_gaps` and, for each gap above a heading, the text of the first heading that went with
/// the rows (the one the list showed at the top of the view), kept as the sticky heading while the
/// gap closes.
fn removal_plan(old: &[String], new: &[String], old_heads: &[Option<String>], new_heads: &[Option<String>], top: Option<&str>, row_h: f32, head_h: f32) -> Option<(Vec<(String, f32)>, Vec<(String, String)>)> {
    if new.len() >= old.len() { return None; }
    let first = top.and_then(|t| old.iter().position(|i| i == t)).unwrap_or(0);
    let mut out: Vec<(String, f32)> = Vec::new();
    let mut ghosts: Vec<(String, String)> = Vec::new();
    let (mut j, mut from, mut run) = (0, 0usize, 0usize);
    for (i, id) in old.iter().enumerate() {
        if new.get(j) == Some(id) {
            if run > 0 && from >= first {
                let own = old_heads.get(i);
                let (mut own_n, mut early_n) = (0usize, 0usize);
                let mut gone: Vec<&String> = Vec::new();
                for k in from..i {
                    let h = old_heads.get(k);
                    if h == own { own_n += 1; } else {
                        early_n += 1;
                        if let Some(Some(h)) = h { if !new_heads.iter().any(|n| n.as_ref() == Some(h)) && !gone.contains(&h) { gone.push(h); } }
                    }
                }
                let early = early_n as f32 * row_h + gone.len() as f32 * head_h;
                if early > 0.0 {
                    out.push((format!("{HEAD}{id}"), early));
                    if let Some(h) = gone.first().filter(|h| old_heads.get(from).and_then(|o| o.as_ref()) == Some(**h)) { ghosts.push((format!("{HEAD}{id}"), (*h).clone())); }
                }
                if own_n > 0 { out.push((id.clone(), own_n as f32 * row_h)); }
            }
            run = 0;
            j += 1;
        } else {
            if run == 0 { from = i; }
            run += 1;
        }
    }
    (j == new.len()).then_some((out, ghosts))
}

/// The gaps still open (`open`, as heights now) and the ones just made, as one list over the rows
/// `ids` have: a gap under a row that is gone moves to the next row of `old` that is still there
/// (none left: the list ended, the gap with it), two under one row add up.
fn merge_gaps(open: Vec<(String, f32)>, fresh: Vec<(String, f32)>, old: &[String], old_heads: &[Option<String>], ids: &[String], new_heads: &[Option<String>]) -> Vec<(String, f32)> {
    let mut out: Vec<(String, f32)> = Vec::new();
    let open = open.into_iter().filter_map(|(key, px)| {
        let (pre, id) = match key.strip_prefix(HEAD) { Some(id) => (HEAD, id), None => ("", key.as_str()) };
        if ids.iter().any(|i| i == id) { return Some((key, px)); }
        let at = old.iter().position(|i| i == id)?;
        let n = old[at + 1..].iter().find(|i| ids.contains(i))?;
        // a plain gap moving into another group goes above
        // that heading, so the heading does not jump
        let pre = if pre.is_empty() {
            let pos = ids.iter().position(|i| i == n)?;
            if old_heads.get(at) != new_heads.get(pos) { HEAD } else { "" }
        } else { pre };
        Some((format!("{pre}{n}"), px))
    });
    for (key, px) in open.chain(fresh) {
        let id = key.strip_prefix(HEAD).unwrap_or(&key);
        if px <= 0.0 || !ids.iter().any(|i| i == id) { continue; }
        match out.iter_mut().find(|(i, _)| *i == key) { Some(g) => g.1 += px, None => out.push((key, px)) }
    }
    out
}

/// Whether two rectangles share any area.
/// When the wait for the reader's skeleton began (`SHOW_AFTER` from then): kept while the same
/// message's body (or page) is on its way, begun again at `now` when another message is opened,
/// none while nothing is on its way. `open` is the message open now; `for_` the one the wait is for.
fn reader_gate(since: Option<Instant>, for_: &mut Option<String>, on: bool, open: Option<String>, now: Instant) -> Option<Instant> {
    if !on { *for_ = None; return None; }
    if *for_ != open { *for_ = open; return Some(now); }
    Some(since.unwrap_or(now))
}

fn meets(a: Rect, b: Rect) -> bool { a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom() }

fn inflate(r: Rect, by: f32) -> Rect { Rect::new(r.x - by, r.y - by, r.w + 2.0 * by, r.h + 2.0 * by) }

impl Shell {
    /// Whether the list is empty (its empty state shows) and whether it is loading (a first page
    /// not landed: a skeleton, once it is due).
    pub(super) fn list_flags(&self) -> (bool, bool) {
        let loading = self.forced == states::Forced::Loading || (self.mlist.rows.is_empty() && mail::list_loading());
        // a failed load is not an empty folder: the error pane shows (`window/connection.rs`)
        let failed = self.forced == states::Forced::Off && self.conn.down();
        let empty = !loading && ((self.mlist.rows.is_empty() && !failed) || self.forced == states::Forced::Empty);
        (empty, loading)
    }

    fn motion_keys(&self) -> Keys {
        let (empty, loading) = self.list_flags();
        let due = self.fx.list_skel.is_some();
        let list = if loading { if due { 1 } else { 0 } } else if empty { 3 } else { 2 };
        let mut s = DefaultHasher::new();
        self.mlist.scroll().to_bits().hash(&mut s);
        self.tree_scroll.to_bits().hash(&mut s);
        let pops = self.popups();
        Keys {
            view: self.view,
            layout: (self.folded(), self.list_only(), self.reading, self.composer.is_some()),
            cal_view: (self.view == RailItem::Calendar).then(|| self.cal.page.as_ref().map(|c| c.view as u8)).flatten(),
            admin_page: (self.view == RailItem::Admin).then(|| self.admin.page.as_ref().map(|p| p.motion_key())).flatten(),
            list,
            ids: self.mlist.motion_ids(),
            scroll: s.finish(),
            reader: (match self.reader.shown { rp::Shown::Empty => 0, rp::Shown::Loading => 1, rp::Shown::Ready => 2, rp::Shown::Failed(_) => 3, rp::Shown::Many(_) => 4 }, self.reader.guard.current().map(String::from)),
            overlay: (self.slot_modal() || self.cal_modal(), pops.field_menu, pops.menu.is_some() && self.menu.is_none()),
            selbar: self.list_shown() && self.selection_bar(),
            head_of: (self.open.clone(), self.open_tag.clone(), self.searching.clone()),
        }
    }

    /// The checks of the visible rows this frame (check mode): each row's progress from its
    /// avatar to its check, on the animator (instant with motion reduced).
    fn motion_checks(&mut self, cx: &mut Cx<'_, Msg>) {
        self.fx.row_checks.clear();
        self.fx.checks_moving = false;
        if !self.list_shown() { return; }
        let checks = self.mlist.checks();
        let anim = cx.anim();
        let motion = mdshared_ui::anim::Motion::tween_ms(fx::CHECK_MS, fx::EASE_OUT);
        for r in self.mlist.visible_rows() {
            let Some(row) = self.mlist.rows.get(r) else { continue };
            let key = ("row-check", row.id.as_str());
            let on = checks && self.mlist.sel.contains(r);
            let v = anim.value(key, if on { 1.0f32 } else { 0.0 }, motion);
            let moving = !anim.settled(key);
            self.fx.checks_moving |= moving;
            if v > 0.0 || moving { self.fx.row_checks.push((r, v)); }
        }
    }

    /// New mail above a list at its top: the view slides from the rows it showed to the top.
    fn motion_slide(&mut self, cx: &mut Cx<'_, Msg>) {
        let anim = cx.anim();
        let motion = mdshared_ui::anim::Motion::tween_ms(fx::SLIDE_MS, fx::EASE_OUT);
        // a slide asked for (also mid-run: a second arrival restarts it from where the view is)
        if let Some(from) = self.mlist.take_slide() {
            if anim.animates() && self.list_shown() {
                anim.set("list-slide", from as f32);
                self.fx.slide_at = Some(from);
                self.mlist.set_sliding(true);
            } else {
                self.mlist.set_scroll(0.0);
                self.fx.slide_at = None;
                self.mlist.set_sliding(false);
            }
        }
        let Some(last) = self.fx.slide_at else { return };
        let v = f64::from(anim.value("list-slide", 0.0f32, motion));
        match slide_step(last, self.mlist.scroll(), v, anim.settled("list-slide")) {
            Some(s) => { self.mlist.set_scroll(s); self.fx.slide_at = Some(self.mlist.scroll()); }
            None => {
                // arrived: at the top; taken over by the wheel: where the user put it
                if (self.mlist.scroll() - last).abs() <= 0.5 { self.mlist.set_scroll(0.0); }
                self.fx.slide_at = None;
                self.mlist.set_sliding(false);
                anim.forget("list-slide");
            }
        }
    }

    /// Which list a skeleton stands for: the folder and the tab (a search has none of its own).
    fn shape_key(&self) -> String {
        let grouped = crate::settings::flag_pref("groupListByDate");
        shape_key_of(&format!("{:?}|{:?}", self.tree.selected_folder(), self.tab), grouped, mail::list_unread_first().is_some(), chrono::Local::now().date_naive())
    }

    /// The start of a frame, before anything is drawn: the skeletons' gate and pulse, and the
    /// regions that changed since the last frame are saved to blend from.
    pub(super) fn motion_begin(&mut self, cx: &mut Cx<'_, Msg>, p: &Painter, f: &Frame) {
        if self.signed_out() { self.fx.last = None; self.fx.list_skel = None; self.fx.reader_skel = None; self.fx.shapes.clear(); return; }
        let now = cx.now();
        // the skeletons: a load shows one once it has run `SHOW_AFTER`, so a fast one never does
        let (_, loading) = self.list_flags();
        let list_on = loading && self.list_shown();
        // (the body on its way, or its page laying out out of view: `page_held`)
        let reader_on = self.reader_shown() && (self.reader.shown == rp::Shown::Loading || (self.reader.shown == rp::Shown::Ready && self.page_held()));
        // (an unread-first Inbox always has its heading on the first row)
        if list_on && self.fx.list_since.is_none() {
            let known = if self.searching.is_none() { self.fx.shapes.get(&self.shape_key()).cloned() } else { None };
            let unread_first = mail::list_unread_first().is_some();
            self.fx.list_shape = known.unwrap_or_else(|| mail::default_shape(crate::settings::flag_pref("groupListByDate"), unread_first));
            // a list that showed rows a moment ago (another folder) gets its skeleton at once, so
            // no blank page sits where the old rows were; only a list that was empty to begin
            // with (the first load) waits for `SHOW_AFTER`
            if self.fx.last.as_ref().is_some_and(|l| l.list >= 2) { self.fx.list_since = now.checked_sub(skeleton::SHOW_AFTER); }
        }
        // the reader's skeleton waits `SHOW_AFTER` from the open of the message it stands for, as
        // a first list load does: a body that comes quickly (cached, prefetched) is never seen as
        // a skeleton, the reader's plain ground shows until then (the message before went at the
        // click: nothing of it stays). Another message opened meanwhile starts the wait again.
        let open = self.reader.guard.current().map(String::from);
        self.fx.reader_since = reader_gate(self.fx.reader_since.take(), &mut self.fx.reader_for, reader_on, open, now);
        let forced = self.forced == states::Forced::Loading;
        let due = |since: &mut Option<Instant>, on: bool, anim: &mut mdshared_ui::anim::Animator| -> bool {
            if !on { *since = None; return false; }
            let t0 = *since.get_or_insert(now);
            if forced || now.duration_since(t0) >= skeleton::SHOW_AFTER { return true; }
            anim.wake_at(t0 + skeleton::SHOW_AFTER);
            false
        };
        let list_due = due(&mut self.fx.list_since, list_on, cx.anim());
        let reader_due = due(&mut self.fx.reader_since, reader_on, cx.anim());
        // (the composer's Files picker loads over any view)
        let picker_on = self.files.picker.as_ref().is_some_and(|c| c.loading);
        let page_on = picker_on || match self.view {
            RailItem::Contacts => self.contacts.page.as_ref().is_some_and(|c| c.loading),
            RailItem::Files => self.files.page.as_ref().is_some_and(|c| c.loading),
            RailItem::Calendar => self.cal.page.as_ref().is_some_and(|c| c.loading),
            RailItem::Admin => self.admin.page.as_ref().is_some_and(|c| c.loading),
            _ => false,
        };
        let page_due = due(&mut self.fx.page_since, page_on, cx.anim());
        let phase = if list_due || reader_due || page_due { self.skeleton_phase(cx) } else { self.fx.skel_t0 = None; 0.5 };
        self.fx.page_skel = page_due.then_some(phase);
        if let Some(c) = self.contacts.page.as_mut() { c.skel = self.fx.page_skel.filter(|_| self.view == RailItem::Contacts); }
        if let Some(c) = self.files.page.as_mut() { c.skel = self.fx.page_skel.filter(|_| self.view == RailItem::Files); }
        if let Some(c) = self.cal.page.as_mut() { c.skel = self.fx.page_skel.filter(|_| self.view == RailItem::Calendar); }
        if let Some(c) = self.admin.page.as_mut() { c.skel = self.fx.page_skel.filter(|_| self.view == RailItem::Admin); }
        if let Some(c) = self.files.picker.as_mut() { c.skel = self.fx.page_skel; }
        self.fx.list_skel = list_due.then_some(phase);
        self.fx.reader_skel = reader_due.then_some(phase);
        self.reader.skeleton = self.fx.reader_skel;
        // (and the ground under a held page: the coming page's colour, `held_ground`)
        self.reader.web_ground = self.reader_ground();

        // the tab underline glides to the tab that was picked
        self.fx.tab_ul = None;
        if self.list_shown() && self.searching.is_none() {
            if let Some((x, w)) = self.tab_underline_target() {
                let anim = cx.anim();
                let m = mdshared_ui::anim::fluent::MOVE;
                // only a picked tab glides: a resized pane moves the underline with its tab
                if self.fx.tab_last != Some(self.tab) { self.fx.tab_last = Some(self.tab); } else if anim.settled("tab-ul-x") && anim.settled("tab-ul-w") { anim.set("tab-ul-x", x); anim.set("tab-ul-w", w); }
                let (ux, uw) = (anim.value("tab-ul-x", x, m), anim.value("tab-ul-w", w, m));
                if !anim.settled("tab-ul-x") || !anim.settled("tab-ul-w") { self.fx.tab_ul = Some((ux, uw)); }
            }
        }
        self.motion_slide(cx);
        self.motion_checks(cx);
        let keys = self.motion_keys();
        // the list as shown is what its skeleton will stand for next time
        if keys.list == 2 && self.searching.is_none() && self.fx.last.as_ref().map(|l| l.ids) != Some(keys.ids) {
            if self.fx.shapes.len() >= 32 { self.fx.shapes.clear(); }
            let (k, s) = (self.shape_key(), self.mlist.shape());
            self.fx.shapes.insert(k, s);
        }
        // rows taken out of a list that showed rows (archive, delete): the gap they leave closes
        // as a layout animation, the rows below sliding up
        let mut removal = false;
        let replaced = self.mlist.take_replaced();
        if self.fx.last.as_ref().is_none_or(|l| l.ids != keys.ids) {
            let ids: Vec<String> = self.mlist.rows.iter().map(|r| r.list_key()).collect();
            let heads = self.mlist.row_heads();
            let was_rows = self.fx.last.as_ref().is_some_and(|l| l.list == 2) && keys.list == 2;
            let plan = if was_rows && !replaced && self.list_shown() { removal_plan(&self.fx.ids, &ids, &self.fx.heads, &heads, self.fx.top.as_deref(), self.mlist.row_h(), self.mlist.head_h()) } else { None };
            let (fresh, fresh_ghosts) = match plan { Some((g, h)) => (Some(g), h), None => (None, Vec::new()) };
            let fresh_none = fresh.is_none();
            if let Some(fresh) = fresh {
                removal = true;
                let anim = cx.anim();
                if anim.animates() {
                    let frac = if self.fx.gaps.is_empty() { 0.0 } else { anim.value("row-gap", 0.0, mdshared_ui::anim::fluent::MOVE) };
                    let open = self.fx.gaps.drain(..).map(|(i, px)| (i, px * frac)).collect();
                    self.fx.gaps = merge_gaps(open, fresh, &self.fx.ids, &self.fx.heads, &ids, &heads);
                    self.fx.ghosts = fresh_ghosts;
                    if !self.fx.gaps.is_empty() { anim.set("row-gap", 1.0f32); }
                }
            }
            if fresh_none && !self.fx.gaps.is_empty() { self.fx.gaps.clear(); self.mlist.set_gaps(Vec::new()); }
            // a removal that moved the scroll (the list was at the bottom and got shorter) moved
            // every row above it: no gap can show that, the rows swap in one frame
            if removal && self.mlist.scroll() != self.fx.scroll_px {
                self.fx.gaps.clear();
                self.mlist.set_gaps(Vec::new());
            }
            self.fx.ids = ids;
            self.fx.heads = heads;
        }
        self.fx.scroll_px = self.mlist.scroll();
        // the gaps close; once they have, they are gone
        if !self.fx.gaps.is_empty() {
            let anim = cx.anim();
            let frac = anim.value("row-gap", 0.0f32, mdshared_ui::anim::fluent::MOVE);
            if anim.settled("row-gap") || !anim.animates() { self.fx.gaps.clear(); self.fx.ghosts.clear(); self.mlist.set_gaps(Vec::new()); self.mlist.set_ghosts(Vec::new()); }
            else {
                self.mlist.set_gaps(self.fx.gaps.iter().map(|(i, px)| (i.clone(), px * frac)).collect());
                self.mlist.set_ghosts(self.fx.ghosts.iter().filter(|(k, _)| self.fx.gaps.iter().any(|(g, _)| g == k)).cloned().collect());
            }
        } else if self.mlist.has_gaps() { self.mlist.set_gaps(Vec::new()); self.mlist.set_ghosts(Vec::new()); }
        self.fx.top = self.mlist.visible_rows().first().and_then(|&r| self.mlist.rows.get(r)).map(|r| r.list_key());
        let Some(last) = self.fx.last.replace(keys.clone()) else { return };
        // the admin dashboard's tip going to another bar, chart or card (or away) fades as the
        // shell's popups do; inside one chart it follows the pointer without a fade
        if self.view == RailItem::Admin {
            if let Some(r) = self.admin.page.as_mut().and_then(|pg| pg.tip_fade()) { self.fx.popup.begin(cx.anim(), p, r); }
        }
        let menu_now = self.popups().menu.filter(|_| self.menu.is_none());
        let menu_before = std::mem::replace(&mut self.fx.last_menu, menu_now);
        if last == keys { return; }
        let (list_shown, reader_shown) = (self.list_shown(), self.reader_shown());
        let (w, h) = cx.size();
        // content swaps in this frame (another view or layout, folder, rows, message): nothing
        // is blended over it, and a hover blend or the head's would ghost the old pixels
        let moved = last.view != keys.view || last.layout != keys.layout || last.cal_view != keys.cal_view || last.admin_page != keys.admin_page;
        let scrolled = last.scroll != keys.scroll;
        let swapped = moved
            || (list_shown && (last.list != keys.list || (last.ids != keys.ids && !scrolled)))
            || (reader_shown && last.reader != keys.reader);
        if swapped { self.fx.popup.cancel(cx.anim()); }
        // a popup or dialog coming or going: a menu's own rectangle, or the whole window (not in
        // the frame its action swaps the content, a palette pick or a search submit: the dialog
        // leaves with the old content and would fade over the new one)
        if last.overlay != keys.overlay && !swapped {
            let menu_only = !keys.overlay.0 && !last.overlay.0 && !keys.overlay.1 && !last.overlay.1;
            let r = match (menu_only, menu_now.or(menu_before)) {
                (true, Some(m)) => inflate(fx::union(m, menu_before.unwrap_or(m)), 14.0),
                _ => Rect::new(0.0, 0.0, w, h),
            };
            // the page of an HTML message is WebView2's, not in the bitmap: a fade from the last
            // frame's pixels would start from a blank reader, so over a live page there is none (a
            // popup opening over it). A popup closing over the page fades: the page was parked
            // under its still and stays so until the fade is done (`web_before_draw`)
            let over_page = self.over_live_page(r) || self.over_card_page(r);
            if over_page { self.fx.popup.cancel(cx.anim()); } else { self.fx.popup.begin(cx.anim(), p, r); }
        }
        if swapped || scrolled {
            // the content moved under the pointer: its hovers change at once, as it did
            crate::ui::kit::snap();
        }
        if moved || last.head_of != keys.head_of {
            // another folder or search names its head with its rows, in one frame
            self.fx.head.cancel(cx.anim());
        }
        if moved { return; }
        // the head swaps to the selection bar (and back) in place, at its own height
        if list_shown && last.selbar != keys.selbar && last.head_of == keys.head_of {
            self.fx.head.begin(cx.anim(), p, Rect::new(f.list.x, f.list.y, f.list.w, self.m.pane_head));
        }
    }

    /// Whether `r` meets a conversation card's page that was live in the last frame (WebView2's,
    /// not in the bitmap: a fade from the last frame's pixels over it would start from a blank
    /// card). A page parked under its still in the last frame is in the bitmap (v32-flicker).
    /// A page shown as a layer (Windows) is under the frame's pixels, with the frame's own alpha
    /// over it: a fade there fades over the live page, so it is no reason to skip one.
    fn over_card_page(&self, r: Rect) -> bool {
        !crate::ui::webview::layers_active() && self.reader_shown() && self.view == RailItem::Mail && self.live_card_page_meets(r)
    }

    /// Whether `r` meets the open message's page, or the Files preview's, while it was live in
    /// the last frame (see [`Self::over_card_page`]).
    fn over_live_page(&self, r: Rect) -> bool {
        if crate::ui::webview::layers_active() { return false; }
        self.reader.html && self.reader_shown() && self.view == RailItem::Mail
            && self.rx.place == Some(crate::ui::webview::Place::Shown)
            && self.reader.web_slot().is_some_and(|wr| meets(r, wr))
            || self.live_files_page_meets(r)
    }

    /// A popup's fade (in or out) is running (`web_before_draw` keeps the pages parked under it).
    pub(super) fn popup_fading(&self) -> bool { self.fx.popup.running() || self.fx.menu_leaving.is_some() || self.ask_leaving() }

    /// The skeletons' phase: the pulse sampled every `PULSE_MS` (about 20 frames a second, a slow
    /// breath needs no more), the next sample asked for as a wake-up, not as a continuous
    /// animation. Still at the middle when motion is reduced.
    fn skeleton_phase(&mut self, cx: &mut Cx<'_, Msg>) -> f32 {
        if !cx.anim().animates() { return 0.5; }
        let now = cx.now();
        let t0 = *self.fx.skel_t0.get_or_insert(now);
        let step = skeleton::PULSE_MS;
        let tick = now.duration_since(t0).as_millis() as u64 / step;
        cx.anim().wake_at(t0 + Duration::from_millis((tick + 1) * step));
        skeleton::PULSE.at(Duration::from_millis(tick * step))
    }

    /// After the content is drawn (and before anything over it): the list head's blend.
    pub(super) fn motion_content(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        if let Some(r) = self.fx.head.finish(cx.anim(), p) { cx.animating(r); }
    }

    /// The end of the frame, popups and toasts drawn: the popup blend, and what keeps the skeleton
    /// breathing.
    pub(super) fn motion_end(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) -> Option<Rect> {
        let popup = self.fx.popup.finish(cx.anim(), p);
        if let Some(r) = popup { cx.animating(r); }
        if self.fx.list_skel.is_some() || !self.fx.gaps.is_empty() || self.fx.checks_moving || self.fx.slide_at.is_some() { cx.animating(self.list_body(f)); }
        if self.fx.reader_skel.is_some() { cx.animating(f.reader); }
        if self.fx.page_skel.is_some() {
            // the picker's dialog can sit outside the content area: the whole window then
            let picker = self.files.picker.as_ref().is_some_and(|c| c.skel.is_some());
            cx.animating(if picker { crate::ui::fx::union(f.title, f.content) } else { f.content });
        }
        if self.fx.tab_ul.is_some() { cx.animating(Rect::new(f.list.x, f.list.y, f.list.w, self.m.pane_head)); }
        popup
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(s: &str) -> Vec<String> { s.split_whitespace().map(String::from).collect() }

    #[test]
    fn unchanged_frames_do_not_rebuild_row_keys() {
        let mut shell = Shell::new(true);
        let row = |i: usize| crate::mail::Mail { id: i.to_string(), ..Default::default() };
        shell.mlist.replace((0..1000).map(row).collect());
        let first = shell.motion_keys().ids;
        crate::mail::ROW_KEY_CALLS.set(0);
        for _ in 0..5 { assert_eq!(shell.motion_keys().ids, first); }
        assert_eq!(crate::mail::ROW_KEY_CALLS.get(), 0);
        shell.mlist.rebuild((0..1000).rev().map(row).collect());
        let reversed = shell.motion_keys().ids;
        assert_ne!(first, reversed);
        assert!(shell.mlist.append_with(|rows| { rows.push(row(1000)); true }));
        assert_ne!(reversed, shell.motion_keys().ids);
    }

    #[test]
    fn the_reader_skeleton_waits_from_the_open_of_its_own_message() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut for_ = None;
        // nothing on its way: no wait
        assert_eq!(reader_gate(None, &mut for_, false, Some("a".into()), t0), None);
        // A opened: the wait begins now, not `SHOW_AFTER` ago (no skeleton at once for a message
        // that follows one on screen: a quick body is never seen as a skeleton)
        let since = reader_gate(None, &mut for_, true, Some("a".into()), ms(0));
        assert_eq!(since, Some(ms(0)));
        // A's body still on its way (or its page laying out): the same wait goes on
        assert_eq!(reader_gate(since, &mut for_, true, Some("a".into()), ms(100)), Some(ms(0)));
        // B opened before A came: B waits its own `SHOW_AFTER` from its click
        let since = reader_gate(since, &mut for_, true, Some("b".into()), ms(120));
        assert_eq!(since, Some(ms(120)));
        assert!(ms(200).duration_since(since.unwrap()) < skeleton::SHOW_AFTER, "80 ms into B: no skeleton yet");
        // B ready: the wait ends, and the next open of B again waits afresh
        assert_eq!(reader_gate(since, &mut for_, false, Some("b".into()), ms(210)), None);
        assert_eq!(reader_gate(None, &mut for_, true, Some("b".into()), ms(500)), Some(ms(500)));
    }
    fn nh(n: usize) -> Vec<Option<String>> { vec![None; n] }
    fn hs(s: &str) -> Vec<Option<String>> { s.split_whitespace().map(|h| Some(h.to_string())).collect() }

    #[test]
    fn the_last_row_of_a_group_leaves_its_gap_above_the_next_heading() {
        // Today: a b, Yesterday: c d. b goes: the Yesterday heading must not jump up
        let g = removal_gaps(&ids("a b c d"), &ids("a c d"), &hs("T T Y Y"), &hs("T Y Y"), None, 60.0, 28.0).unwrap();
        assert_eq!(g, vec![(format!("{HEAD}c"), 60.0)]);
        // a group that goes with its rows takes its heading's height along
        let g = removal_gaps(&ids("a b c d"), &ids("a d"), &hs("T Y Y Z"), &hs("T Z"), None, 60.0, 28.0).unwrap();
        assert_eq!(g, vec![(format!("{HEAD}d"), 148.0)]);
        // rows of the earlier group and of the survivor's own group
        let g = removal_gaps(&ids("a b c d"), &ids("a d"), &hs("T T Y Y"), &hs("T Y"), None, 60.0, 28.0).unwrap();
        assert_eq!(g, vec![(format!("{HEAD}d"), 60.0), ("d".to_string(), 60.0)]);
    }

    #[test]
    fn a_group_that_goes_with_its_rows_names_its_heading_for_the_sticky() {
        let (g, h) = removal_plan(&ids("a b c d"), &ids("a d"), &hs("T Y Y Z"), &hs("T Z"), None, 60.0, 28.0).unwrap();
        assert_eq!(g, vec![(format!("{HEAD}d"), 148.0)]);
        assert_eq!(h, vec![(format!("{HEAD}d"), "Y".to_string())]);
        // a row of the same group: no heading went
        let (_, h) = removal_plan(&ids("a b c d"), &ids("a c d"), &hs("T T Y Y"), &hs("T Y Y"), None, 60.0, 28.0).unwrap();
        assert!(h.is_empty());
    }

    #[test]
    fn a_run_starting_in_a_surviving_group_keeps_that_groups_heading() {
        // T: a b, Y: c d, Z: e. b, c and d go: the run starts in T, which survives, so T's heading stays
        let (_, h) = removal_plan(&ids("a b c d e"), &ids("a e"), &hs("T T Y Y Z"), &hs("T Z"), None, 60.0, 28.0).unwrap();
        assert!(h.is_empty());
    }

    #[test]
    fn a_removed_row_leaves_a_gap_above_the_row_below() {
        let g = removal_gaps(&ids("a b c d"), &ids("a c d"), &nh(4), &nh(3), None, 60.0, 28.0).unwrap();
        assert_eq!(g, vec![("c".to_string(), 60.0)]);
    }

    #[test]
    fn a_run_and_separate_removals_make_gaps_in_their_places() {
        let g = removal_gaps(&ids("a b c d e f"), &ids("a d f"), &nh(6), &nh(3), None, 50.0, 28.0).unwrap();
        assert_eq!(g, vec![("d".to_string(), 100.0), ("f".to_string(), 50.0)]);
    }

    #[test]
    fn rows_above_the_view_and_at_the_end_leave_no_gap() {
        assert_eq!(removal_gaps(&ids("a b c d"), &ids("b c d"), &nh(4), &nh(3), Some("c"), 50.0, 28.0).unwrap(), vec![]);
        assert_eq!(removal_gaps(&ids("a b c d"), &ids("a b c"), &nh(4), &nh(3), None, 50.0, 28.0).unwrap(), vec![]);
    }

    #[test]
    fn other_changes_are_not_removals() {
        assert!(removal_gaps(&ids("a b"), &ids("a b c"), &nh(2), &nh(3), None, 50.0, 28.0).is_none());
        assert!(removal_gaps(&ids("a b c"), &ids("a x"), &nh(3), &nh(2), None, 50.0, 28.0).is_none());
        assert!(removal_gaps(&ids("a b c"), &ids("c a"), &nh(3), &nh(2), None, 50.0, 28.0).is_none());
    }

    #[test]
    fn a_second_removal_keeps_the_open_gap_carries_a_dropped_one_on_and_adds_to_one_under_the_same_row() {
        let now = ids("a c d");
        let old = ids("a b c d");
        let g = merge_gaps(vec![("c".into(), 20.0), ("b".into(), 9.0)], vec![("c".into(), 60.0), ("d".into(), 60.0)], &old, &nh(4), &now, &nh(3));
        // b is gone: its 9 px go to c, the next row still there
        assert_eq!(g, vec![("c".to_string(), 89.0), ("d".to_string(), 60.0)]);
        // a gap under the last row, gone, has nowhere to go
        assert!(merge_gaps(vec![("d".into(), 9.0)], vec![], &old, &nh(4), &ids("a b c"), &nh(3)).is_empty());
        // c2 goes, then c3, with d under the next heading: the open gap follows into Z above its heading
        let g = merge_gaps(vec![("c3".into(), 60.0)], vec![], &ids("c c3 d"), &hs("Y Y Z"), &ids("c d"), &hs("Y Z"));
        assert_eq!(g, vec![(format!("{HEAD}d"), 60.0)]);
        // inside the same group it stays a plain gap
        let g = merge_gaps(vec![("c3".into(), 60.0)], vec![], &ids("c c3 c4"), &hs("Y Y Y"), &ids("c c4"), &hs("Y Y"));
        assert_eq!(g, vec![("c4".to_string(), 60.0)]);
        // the first row under a heading is archived while its gap is open: the gap stays under the heading
        let g = merge_gaps(vec![("b".into(), 60.0)], vec![("c".into(), 78.0)], &ids("b c d"), &hs("Y Y Y"), &ids("c d"), &hs("Y Y"));
        assert_eq!(g, vec![("c".to_string(), 138.0)]);
        // the old row was first under Y and the survivor is first under Z: above Z's heading
        let g = merge_gaps(vec![("b".into(), 60.0)], vec![], &ids("b c"), &hs("Y Z"), &ids("c"), &hs("Z"));
        assert_eq!(g, vec![(format!("{HEAD}c"), 60.0)]);
    }

    #[test]
    fn a_slide_runs_to_the_top_and_gives_way_to_the_wheel() {
        // on its way: the animator's value (never above the top)
        assert_eq!(slide_step(160.0, 160.0, 120.0, false), Some(120.0));
        assert_eq!(slide_step(10.0, 10.0, -2.0, false), Some(0.0));
        // arrived
        assert_eq!(slide_step(4.0, 4.0, 0.0, true), None);
        // the wheel moved the list since the last frame: the slide stops where the user put it
        assert_eq!(slide_step(120.0, 180.0, 90.0, false), None);
    }

    #[test]
    fn the_shape_key_follows_the_grouping_and_the_day() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let k = shape_key_of("inbox", true, false, d);
        assert_ne!(k, shape_key_of("inbox", false, false, d));
        assert_ne!(k, shape_key_of("inbox", true, true, d));
        assert_ne!(k, shape_key_of("inbox", true, false, d.succ_opt().unwrap()));
        assert_eq!(k, shape_key_of("inbox", true, false, d));
    }

    #[test]
    fn a_popup_meets_the_page_only_where_they_overlap() {
        let web = Rect::new(100.0, 50.0, 400.0, 300.0);
        assert!(meets(Rect::new(0.0, 0.0, 1000.0, 700.0), web));
        assert!(meets(Rect::new(450.0, 300.0, 100.0, 100.0), web));
        assert!(!meets(Rect::new(0.0, 0.0, 100.0, 700.0), web));
        assert!(!meets(Rect::new(100.0, 350.0, 50.0, 50.0), web));
    }
}
