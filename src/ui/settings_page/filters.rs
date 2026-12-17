use super::{card_fill, draw_card_bottom_edge, draw_card_box, draw_card_top_edge, Act, Page, CARD_RADIUS, SCROLLBAR_LANE};
use crate::filters_x::SummarySpan;
use crate::ui::{icons, press::Press, states::mix, tips::{FILTER_SUMMARY_TIP, FILTER_TIP}, tokens};
use mdshared_ui::{
    anim::{fluent, Animator, Id, Motion},
    controls::button,
    cursor::Cursor,
    gfx::{Face, Painter, Rect, Rgb},
    keys::{KeyName, Mods},
    theme::Palette,
    toggle::{self, Toggle},
    tooltip::Over,
};
use std::{borrow::Cow, sync::Arc};

pub(super) const CODE: &str = "server.sieve.text";
pub(super) const NEW: &str = "server.rule.new";
/// A filter's ⋯ menu press (the window opens it under [`Page::filter_more_anchor`]).
pub(crate) const MORE: &str = "filters.more:";
const DETAILS: &str = "server.rule.details";
const REORDER_HINT: &str = "Drag to change the order";
const GRIP: &str = "M5 4h.1M5 8h.1M5 12h.1M10 4h.1M10 8h.1M10 12h.1";
const REORDER: Motion = fluent::MOVE;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Close, Grip, Toggle, Up, Down, Edit, More, Delete, Above, Card,
}

impl Action {
    fn reorders(self) -> bool { matches!(self, Self::Grip | Self::Up | Self::Down | Self::Above) }

    fn title(self) -> &'static str {
        match self {
            Self::Close => "Close filter editor",
            Self::Grip => "Drag to reorder. Use Alt+Up or Alt+Down to move the focused filter.",
            Self::Toggle => "Enable or skip this filter",
            Self::Up => "Move up",
            Self::Down => "Move down",
            Self::Edit => "Edit (Enter)",
            Self::More => "Move up, move down or delete (Shift+F10)",
            Self::Delete => "Delete (Alt+Delete)",
            Self::Above => "Move above it",
            Self::Card => "",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Hit {
    action: Action,
    row: usize,
}

#[derive(Clone, Copy)]
struct Card {
    row: usize,
    slot: usize,
    number: usize,
    track: Id,
    head: Rect,
    tail: Rect,
    warning_bottom: f32,
    rect: Rect,
    surface: Rect,
    offset: f32,
}

impl Card {
    fn painted(self, mut rect: Rect) -> Rect {
        rect.y += self.offset;
        rect
    }
}

struct Drag {
    row: usize,
    start_y: f32,
    grab_y: f32,
}

impl Drag {
    fn top(&self, y: f32) -> f32 { y - self.grab_y }
}

#[derive(Clone, Copy)]
struct Gap {
    number: usize,
    top: f32,
}

impl Gap {
    fn moved_slot(self, slot: usize, from: usize) -> usize {
        if slot == from { self.number - usize::from(self.number > from) }
        else if (self.number..from).contains(&slot) { slot + 1 }
        else if (from + 1..self.number).contains(&slot) { slot - 1 }
        else { slot }
    }

    fn slot_top(self, from: usize, stride: f32) -> f32 {
        self.top - if self.number > from { stride } else { 0.0 }
    }
}

struct DropPreview {
    key: String,
    gap: usize,
    from: usize,
}

struct Landing {
    track: Id,
    release: Option<f32>,
    drop: Option<DropPreview>,
}

#[derive(Default)]
pub(super) struct FilterList {
    body: Rect,
    cards: Vec<Card>,
    hits: Vec<(Hit, Rect)>,
    press: Press<Hit>,
    pointer: Option<(f32, f32)>,
    drag: Option<Drag>,
    landing: Option<Landing>,
    pending_drop: Option<Arc<()>>,
    lifted: Option<Id>,
    seed: Vec<(Id, f32)>,
    summary_tips: Vec<(usize, &'static str, Rect, String)>,
    /// The top and bottom of the filters' one box, as painted.
    box_ends: Option<(f32, f32)>,
    /// The first filter's slot top when the "Show each filter's conditions" row is right above
    /// it: the form's 1 px line between the two rows is that filter's line.
    under_details: Option<f32>,
    reorder_hint: Option<Rect>,
    /// The spaces each filter's wrapped name takes after its own, by its key (`wrap_form_help`).
    name_rows: Vec<(String, usize)>,
}

impl FilterList {
    /// The spaces filter `key`'s wrapped name takes after its card's own.
    pub(super) fn name_rows(&self, key: &str) -> usize {
        self.name_rows.iter().find(|(k, _)| k == key).map_or(0, |(_, n)| *n)
    }

    #[cfg(test)]
    pub(super) fn card_rects(&self) -> Vec<Rect> {
        self.cards.iter().map(|c| c.rect).collect()
    }

    fn at(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.body.contains(x, y) { return None; }
        let row = self.card_at(x, y).map(|card| card.row);
        self.hits.iter().rev().find(|(hit, rect)| row.is_none_or(|row| hit.row == row) && rect.contains(x, y))
            .map(|(hit, _)| *hit)
    }

    fn card_at(&self, x: f32, y: f32) -> Option<&Card> {
        let contains = |card: &&Card| card.painted(card.surface).contains(x, y);
        self.lifted.and_then(|id| self.cards.iter().find(|c| c.track == id && contains(c)))
            .or_else(|| self.cards.iter().rfind(contains))
    }

    fn press_target(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.body.contains(x, y) { return None; }
        self.at(x, y).or_else(|| self.card_at(x, y)
            .map(|card| Hit { action: Action::Card, row: card.row }))
    }

    // Use the untouched slots for hit testing. Moving a neighbour never moves its drop threshold.
    fn gap(&self, drag: &Drag, x: f32, y: f32) -> Option<Gap> {
        if !self.body.contains(x, y) || (drag.start_y - y).abs() < 4.0 { return None; }
        let first = self.cards.first()?;
        let last = self.cards.last()?;
        if x < first.rect.x || x > first.rect.right() || y < first.rect.y - 10.0 || y > last.rect.bottom() + 10.0 {
            return None;
        }
        let source = self.cards.iter().find(|c| c.row == drag.row)?;
        let gap = self.cards.iter().find(|c| y < c.rect.cy()).map_or_else(
            || Gap { number: last.slot + 1, top: last.surface.bottom() + self.card_spacing() },
            |c| Gap { number: c.slot, top: c.surface.y },
        );
        (gap.number != source.slot && gap.number != source.slot + 1).then_some(gap)
    }

    fn card_spacing(&self) -> f32 {
        self.cards.first().zip(self.cards.get(1)).map_or(0.0, |(a, b)| b.surface.y - a.surface.bottom())
    }

    fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        self.landing = self.cards.iter().find(|c| c.row == drag.row)
            .map(|c| Landing { track: c.track, release: None, drop: None });
        true
    }

    pub(super) fn cancel(&mut self) -> bool {
        let held = self.press.cancel();
        self.cancel_drag() || held
    }

    pub(super) fn invalidate(&mut self, keep_landing: bool) {
        self.press.cancel();
        self.drag = None;
        if !keep_landing { self.landing = None; }
        if self.landing.is_none() { self.seed.clear(); }
        // A structural change supersedes any preview of the old order.
        if let Some(landing) = &mut self.landing { landing.drop = None; }
        self.cards.clear();
        self.hits.clear();
        self.summary_tips.clear();
    }

    fn position_cards(&mut self, anim: &mut Animator) -> (Option<Id>, Option<Rect>) {
        let Some(first) = self.cards.first().copied() else {
            self.landing = None;
            self.seed.clear();
            return (None, None);
        };
        let drag = self.drag.as_ref().and_then(|drag| {
            let (x, y) = self.pointer?;
            let source = *self.cards.iter().find(|c| c.row == drag.row)?;
            Some((source, drag.top(y), self.gap(drag, x, y)))
        });
        let spacing = self.card_spacing();
        let landing = self.landing.as_mut().and_then(|landing| {
            let source = *self.cards.iter().find(|c| c.track == landing.track)?;
            let drop = landing.drop.as_ref().filter(|drop| self.pending_drop.is_some() && source.slot == drop.from);
            // Recompute the preview from the current slots if the form has scrolled.
            let gap = drop.map(|drop| Gap {
                number: drop.gap,
                top: self.cards.iter().find(|c| c.slot == drop.gap)
                    .map_or_else(|| self.cards.last().unwrap().surface.bottom() + spacing, |c| c.surface.y),
            });
            Some((source, landing.release.take(), gap))
        });
        let Some((source, top, gap)) = drag.map(|(source, pos, gap)| (source, Some(pos), gap)).or(landing) else {
            self.landing = None;
            self.seed.clear();
            return (None, None);
        };
        // Move the neighbouring slots by the card and the space that separates it from the next one.
        let stride = source.surface.h + spacing;
        for (track, position) in self.seed.drain(..) { anim.set(track, position); }
        let mut moving = false;
        let mut lifted = drag.is_some();
        for card in &mut self.cards {
            let base = card.surface.y - first.surface.y;
            let is_source = card.track == source.track;
            let start = top.filter(|_| is_source).map(|y| y - first.surface.y);
            if let Some(pos) = start { anim.set(card.track, pos); }
            let position = if let Some(pos) = start.filter(|_| drag.is_some()) {
                pos
            } else {
                let target = gap.map_or(base, |g| {
                    if is_source { g.slot_top(source.slot, stride) - first.surface.y }
                    else { base + (g.moved_slot(card.slot, source.slot) as f32 - card.slot as f32) * stride }
                });
                let pos = anim.value_from(card.track, base, target, REORDER);
                let running = !anim.settled(card.track);
                moving |= running;
                lifted |= is_source && running;
                pos
            };
            card.offset = position - base;
            if drag.is_none() {
                if let Some(gap) = gap { card.number = gap.moved_slot(card.slot, source.slot); }
            }
        }
        if drag.is_none() && !moving && gap.is_none() {
            self.landing = None;
            for card in &self.cards { anim.forget(card.track); }
        }
        let ghost = gap.filter(|_| drag.is_some()).map(|gap| {
            Rect::new(source.rect.x, gap.slot_top(source.slot, stride) + 3.0, source.rect.w, source.rect.h)
        });
        (lifted.then_some(source.track), ghost)
    }
}

impl Page {
    /// A ⋯ menu item that is the page's own step rather than a row's button (a calendar's
    /// reminders, colour and order); `None` for a key the window presses as a button.
    pub(in crate::ui) fn row_menu_key(&mut self, key: &str) -> Option<Act> {
        if key.starts_with(super::calendar::MENU_PREFIX) { return self.calendar_action(key); }
        None
    }

    /// Where filter `id`'s ⋯ button is, in the window's pixels: the menu opens under it.
    pub(in crate::ui) fn filter_more_anchor(&self, id: &str) -> Option<Rect> {
        let row = self.rows.iter().position(|r| r.kind == "rule" && r.key == id)?;
        self.filters.hits.iter().find(|(h, _)| h.row == row && h.action == Action::More).map(|(_, r)| self.window_rect(*r))
    }

    /// Filter `id`'s ⋯ menu: Move up and Move down where it can go, then the red Delete… (the
    /// shared dialog asks first): each item the key it presses.
    pub(in crate::ui) fn filter_menu(&self, id: &str) -> Vec<(String, &'static str, &'static str, bool, bool)> {
        let Some(row) = self.rows.iter().find(|r| r.kind == "rule" && r.key == id) else { return vec![] };
        let (number, count) = (row.index as usize, self.rows.iter().filter(|r| r.kind == "rule").count());
        let pending = self.filter_drop_pending();
        vec![
            (format!("server.rule.up:{id}"), "Move up", icons::UP, number > 0 && !pending, false),
            (format!("server.rule.down:{id}"), "Move down", icons::DOWN, number + 1 < count && !pending, false),
            (format!("server.rule.delete:{id}"), "Delete filter\u{2026}", icons::DELETE, true, true),
        ]
    }

    pub(super) fn filter_size_input(&self, key: &str) -> bool {
        let Some(index) = key.strip_prefix("server.rule.condition.value:") else { return false };
        let field = format!("server.rule.condition.field:{index}");
        self.rows.iter().find(|row| row.key == field).and_then(|row| crate::filters_x::FIELDS.get(row.index as usize))
            .is_some_and(|(field, _)| *field == "size")
    }

    pub(super) fn filter_editor_open(&self) -> bool {
        self.rows.iter().any(|r| r.key == "server.rule.heading")
    }

    pub(super) fn filter_card_list(&self) -> bool {
        self.tab_id() == crate::settings::page::FILTERS && self.query.is_empty() && self.lines.is_none() && !self.in_list()
    }

    pub(in crate::ui) fn filter_reordering(&self) -> bool {
        self.filter_card_list() && (self.filters.drag.is_some() || self.filters.landing.is_some())
    }

    pub(in crate::ui) fn cancel_filter_drag(&mut self) -> bool { self.filters.cancel_drag() }

    pub(in crate::ui) fn filter_pointer_left(&mut self) -> bool {
        let repaint = self.filter_reordering();
        self.filters.pointer = None;
        self.filters.cancel_drag();
        repaint
    }

    pub(in crate::ui) fn filter_drop_started(&mut self, key: &str) -> Option<Arc<()>> {
        self.filters.landing.as_ref()?.drop.as_ref().filter(|drop| drop.key == key)?;
        let token = Arc::new(());
        self.filters.pending_drop = Some(token.clone());
        Some(token)
    }

    pub(in crate::ui) fn filter_drop_finished(&mut self, token: &Arc<()>) {
        if self.filters.pending_drop.as_ref().is_some_and(|pending| Arc::ptr_eq(pending, token)) {
            self.filters.pending_drop = None;
            if let Some(landing) = &mut self.filters.landing { landing.drop = None; }
        }
    }

    pub(in crate::ui) fn filter_drop_pending(&self) -> bool { self.filters.pending_drop.is_some() }

    pub(super) fn filter_press(&mut self, x: f32, y: f32) -> Option<Act> {
        if !self.filter_card_list() || self.dropdown_open() { return None; }
        let Some(hit) = self.filters.press_target(x, y) else {
            if self.filter_reordering() && self.filters.body.contains(x, y)
                && self.filters.cards.iter().any(|card| card.surface.contains(x, y)) {
                // An open space in the preview can expose the old form's hidden controls.
                return Some(Act::Redraw);
            }
            return None;
        };
        if self.filter_drop_pending() && hit.action.reorders() { return Some(Act::Redraw); }
        self.kb = false;
        // the pointer's row takes the focus without scrolling: a scroll before the release
        // would move the pressed button from under the pointer (`focus_in_place`)
        self.focus_in_place(self.control_id(hit.row));
        self.filters.pointer = Some((x, y));
        if hit.action == Action::Grip {
            let card = self.filters.cards.iter().find(|c| c.row == hit.row)?;
            self.filters.drag = Some(Drag { row: hit.row, start_y: y, grab_y: y - card.painted(card.surface).y });
            self.filters.landing = None;
            let origin = self.filters.cards.first()?.surface.y;
            self.filters.seed = self.filters.cards.iter().map(|c| (c.track, c.painted(c.surface).y - origin)).collect();
        } else {
            self.filters.press.arm(Some(hit));
        }
        Some(Act::Redraw)
    }

    pub(super) fn filter_release(&mut self, x: f32, y: f32) -> Option<Act> {
        if !self.filter_card_list() {
            return self.filters.cancel().then_some(Act::Redraw);
        }
        if let Some(drag) = self.filters.drag.take() {
            self.filters.pointer = Some((x, y));
            let Some(card) = self.filters.cards.iter().find(|c| c.row == drag.row) else { return Some(Act::Redraw) };
            let drop = self.filters.gap(&drag, x, y).map(|gap| DropPreview {
                key: format!("server.rule.drop:{}:{}", gap.number, self.rows[drag.row].key),
                gap: gap.number,
                from: card.slot,
            });
            let action = drop.as_ref().map_or(Act::Redraw, |drop| Act::Button(drop.key.clone()));
            self.filters.landing = Some(Landing { track: card.track, release: Some(drag.top(y)), drop });
            return Some(action);
        }
        self.filters.press.armed()?;
        let hit = self.filters.press_target(x, y);
        Some(self.filters.press.release(hit).map_or(Act::Redraw, |hit| self.filter_activate(hit)))
    }

    fn filter_activate(&mut self, hit: Hit) -> Act {
        if self.filter_drop_pending() && hit.action.reorders() { return Act::Redraw; }
        let Some(row) = self.rows.get(hit.row) else { return Act::None };
        match hit.action {
            Action::Grip | Action::Card => Act::Redraw,
            Action::Close => { self.flush_deferred(); Act::Button("server.rule.close".into()) }
            Action::Toggle => Act::Server(format!("server.rule.toggle:{}", row.key), serde_json::json!(!row.on)),
            Action::Up => Act::Button(format!("server.rule.up:{}", row.key)),
            Action::Down => Act::Button(format!("server.rule.down:{}", row.key)),
            Action::Edit => Act::Button(format!("server.rule.edit:{}", row.key)),
            // the row's ⋯ menu (Move up, Move down, a red Delete… last), the window's
            Action::More => Act::Button(format!("{MORE}{}", row.key)),
            // the shared delete dialog asks first, naming the filter (`Page::delete_question`)
            Action::Delete => {
                let key = format!("server.rule.delete:{}", row.key);
                if self.waits_for_key(&key) { return Act::Say(self.wait_text().into()); }
                Act::Button(key)
            }
            Action::Above => Act::Button(format!("server.rule.above:{}", row.key)),
        }
    }

    pub(super) fn filter_key(&mut self, key: &KeyName, mods: Mods, repeat: bool) -> Option<Act> {
        if self.filter_editor_open() && !self.dropdown_open() {
            let action = match key {
                KeyName::Escape => "server.rule.close",
                KeyName::Char('s' | 'S') if mods.ctrl && !mods.alt => "server.rule.save",
                _ => "",
            };
            if !action.is_empty() {
                self.flush_deferred();
                return Some(if repeat { Act::None } else { Act::Button(action.into()) });
            }
        }
        if !self.filter_card_list() { return None; }
        if *key == KeyName::Escape && self.filters.cancel() { return Some(Act::Redraw); }
        if mods.ctrl && mods.shift && !mods.alt && matches!(key, KeyName::Char('e' | 'E')) {
            let row = self.rows.iter().position(|r| r.key == CODE)?;
            return Some(if repeat { Act::None } else { self.open_lines(row) });
        }
        // a focused filter: Enter is its Edit, Shift+F10 its ⋯ menu, as the row's buttons
        if !mods.alt && !mods.ctrl {
            let row = self.form.focus_id().and_then(|id| self.form_row_index(id)).filter(|&r| self.rows[r].kind == "rule");
            let action = match key {
                KeyName::Enter if !mods.shift => Some(Action::Edit),
                KeyName::F(10) if mods.shift => Some(Action::More),
                _ => None,
            };
            if let (Some(row), Some(action)) = (row, action) {
                self.kb = true;
                return Some(if repeat { Act::None } else { self.filter_activate(Hit { action, row }) });
            }
        }
        if !mods.alt || mods.ctrl || mods.shift { return None; }
        let row = self.form.focus_id().and_then(|id| self.form_row_index(id))?;
        if self.rows[row].kind != "rule" { return None; }
        let action = match key {
            KeyName::Up => Action::Up,
            KeyName::Down => Action::Down,
            KeyName::Enter => Action::Edit,
            KeyName::Delete => Action::Delete,
            _ => return None,
        };
        self.kb = true;
        Some(if repeat { Act::None } else { self.filter_activate(Hit { action, row }) })
    }

    pub(super) fn filter_pointer(&mut self, x: f32, y: f32) -> bool {
        if !self.filter_card_list() || self.filters.cards.is_empty() && self.filters.hits.is_empty() { return false; }
        let was = self.filters.pointer.replace((x, y));
        let hover = |pt: (f32, f32)| self.filters.body.contains(pt.0, pt.1)
            && self.filters.cards.iter().any(|card| card.painted(card.rect).contains(pt.0, pt.1));
        self.filters.drag.is_some() || was.is_some_and(|(x, y)| self.filters.at(x, y).is_some() || hover((x, y)))
            || self.filters.at(x, y).is_some() || hover((x, y))
    }

    pub(in crate::ui) fn filter_cursor(&self, x: f32, y: f32) -> Option<Cursor> {
        if !self.filter_card_list() { return None; }
        if self.filters.drag.is_some() { return Some(Cursor::Grabbing); }
        self.filters.at(x, y).map(|hit| if hit.action == Action::Grip { Cursor::Grab } else { Cursor::Hand })
    }

    pub(in crate::ui) fn filter_tip(&self, x: f32, y: f32) -> Option<Over<String>> {
        if !self.filter_card_list() || self.filter_reordering() { return None; }
        if let Some(hit) = self.filters.at(x, y) {
            let anchor = self.filters.hits.iter().find(|(h, _)| *h == hit)?.1;
            return Some(Over { key: format!("{FILTER_TIP}{}-{}", hit.row, hit.action as u8), text: hit.action.title().into(), anchor });
        }
        if !self.filters.body.contains(x, y) { return None; }
        let card = self.filters.card_at(x, y)?;
        let (row, label, anchor, text) = self.filters.summary_tips.iter()
            .find(|(row, _, rect, _)| *row == card.row && rect.contains(x, y))?;
        Some(Over { key: format!("{FILTER_SUMMARY_TIP}{row}-{label}"), text: text.clone(), anchor: *anchor })
    }

    pub(super) fn draw_filters(&mut self, p: &mut Painter, pal: &Palette, text: f32, small: f32, anim: &mut Animator) {
        self.filters.cards.clear();
        self.filters.hits.clear();
        self.filters.summary_tips.clear();
        self.filters.lifted = None;
        self.filters.reorder_hint = None;
        if !self.filter_card_list() { return; }
        let body = self.form.body_rect();
        self.filters.body = body;
        // The lifted shadow belongs to the card layer, clear of the form's scrollbar.
        let content = Rect::new(body.x, body.y, (body.w - SCROLLBAR_LANE).max(0.0), body.h);
        let clip = p.clip(content);
        if let Some(i) = self.rows.iter().position(|r| r.key == "server.rule.heading") {
            if let Some(r) = self.row_rect_of(i) {
                let rect = Rect::new(r.right() - super::registry::CLOSE_ROOM + 4.0, r.y, 28.0, 23.0);
                let hit = Hit { action: Action::Close, row: i };
                if self.filters.pointer.is_some_and(|(x, y)| rect.contains(x, y)) { p.rbox(rect, tokens::RADIUS, pal.hover); }
                p.icon(icons::CROSS, 14.0, rect.cx(), rect.cy(), pal.muted);
                // pressed where it shows: the part of it inside the body
                let y = rect.y.max(content.y);
                let shown = Rect::new(rect.x, y, rect.w, (rect.bottom().min(content.bottom()) - y).max(0.0));
                if shown.h > 0.0 { self.filters.hits.push((hit, shown)); }
            }
            p.restore(clip);
            return;
        }
        // New filter is the first row of the filters' box, a form row as every list page's New
        // (Phase 3, M02); "Your filters" is the section's heading
        let count = self.rows.iter().filter(|r| r.kind == "rule").count();
        let col = self.form.column_rect();
        // the conditions row is the box's second row, a line under New filter (no top of its own)
        let details_joined = self.details_joined();
        if let Some(row) = self.rows.iter().position(|r| r.key == DETAILS) {
            if let Some(rect) = self.row_rect_of(row) {
                let details_card = Rect::new(col.x, rect.y - 1.0, col.w, rect.h + 2.0);
                let fill = card_fill(pal);
                if !details_joined { draw_card_top_edge(p, pal, details_card, fill); }
                // the filters go on in the same box under it
                if !self.rows.iter().any(|r| r.kind == "rule") { draw_card_bottom_edge(p, pal, details_card, fill); }
                let toggle = self.form_index(row).map(|i| self.form.control_rect(i)).unwrap_or_default();
                let label_w = p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &self.rows[row].label);
                let hint_w = p.measure(Face::Ui, small, REORDER_HINT);
                let min_x = rect.x + 14.0 + label_w + 12.0;
                let max_right = toggle.x - 10.0;
                if min_x + hint_w <= max_right {
                    let preferred_x = rect.x + rect.w * 0.59;
                    let x = preferred_x.min(max_right - hint_w).max(min_x);
                    let avail = (max_right - x).max(0.0);
                    p.text(Face::Ui, small, x, rect.cy(), REORDER_HINT, pal.muted, avail);
                    self.filters.reorder_hint = Some(Rect::new(x, rect.cy() - small * 0.6, hint_w, small * 1.2));
                }
            }
        }
        for (i, rule) in self.rows.iter().enumerate().filter(|(_, r)| r.kind == "rule") {
            let Some(head) = self.row_rect_of(i) else { continue };
            let details = rule.filter_summary.is_some();
            let warn = !rule.text.is_empty();
            // a warning too long for one line takes the spaces after its own (`warning_rows`);
            // a narrow card's line for its actions comes last (`filter_actions_below`)
            let actions_line = usize::from(filter_actions_below(col.w));
            // a name too long for its line wraps into spaces of its own too (`filter_name_rows`)
            let warning_row = i + usize::from(details) + usize::from(warn) + self.warning_extra(rule) + self.filter_name_extra(rule);
            let tail = self.row_rect_of(warning_row + actions_line).unwrap_or(head);
            let warning_bottom = self.row_rect_of(warning_row).unwrap_or(head).bottom();
            // the filters sit in one white box, a 1 px line between them (owner, 2026-12-16)
            let rect = Rect::new(col.x, head.y, col.w, (tail.bottom() - head.y).max(0.0));
            let number = rule.index as usize;
            let surface = Rect::new(col.x, head.y, col.w, tail.bottom() - head.y);
            let track = Id::new(("filter-card", rule.key.as_str()));
            self.filters.cards.push(Card { row: i, slot: number, number, track, head, tail, warning_bottom, rect, surface, offset: 0.0 });
        }

        // one box: each filter reaches the next one's top (the form keeps a pixel between rows)
        for k in 1..self.filters.cards.len() {
            let next = self.filters.cards[k].rect.y;
            let card = &mut self.filters.cards[k - 1];
            if next > card.rect.bottom() && next - card.rect.bottom() < 4.0 { card.rect.h = next - card.rect.y; }
        }
        let reordering = self.filter_reordering();
        let (lifted, ghost) = if reordering { self.filters.position_cards(anim) } else { (None, None) };
        self.filters.lifted = lifted;
        if reordering {
            // Clear the original form rows once, before painting cards that may overlap them.
            if let Some((first, last)) = self.filters.cards.first().zip(self.filters.cards.last()) {
                p.fill(Rect::new(first.surface.x, first.surface.y - 1.0, first.surface.w, last.surface.bottom() - first.surface.y + 2.0), pal.page);
            }
        }
        if let Some(ghost) = ghost {
            p.rbox_a(ghost, CARD_RADIUS, pal.accent, 0.16);
        }
        let lifted_card = lifted.and_then(|id| self.filters.cards.iter().copied().find(|card| card.track == id));
        // the box's ends: the topmost and bottommost filters where they are painted (a filter
        // lifted out of the box has its own)
        let placed = self.filters.cards.iter().filter(|c| Some(c.track) != lifted).map(|c| c.painted(c.rect));
        let ends = placed.fold(None, |ends: Option<(f32, f32)>, r| Some(ends.map_or((r.y, r.bottom()), |(t, b)| (t.min(r.y), b.max(r.bottom())))));
        // the box begins with the "Show each filter's conditions" row above the filters
        let details_top = self.rows.iter().position(|r| r.key == DETAILS).and_then(|row| self.row_rect_of(row)).map(|r| r.y);
        self.filters.box_ends = ends.map(|(top, bottom)| (details_top.map_or(top, |d| d.min(top)), bottom));
        self.filters.under_details = details_top.and(self.filters.cards.first().map(|c| c.surface.y));
        for index in 0..self.filters.cards.len() {
            let card = self.filters.cards[index];
            if Some(card.track) != lifted {
                self.draw_filter_card(p, pal, text, small, count, card, false, reordering);
            }
        }
        if let Some(card) = lifted_card {
            self.draw_filter_card(p, pal, text, small, count, card, true, reordering);
        }
        if let Some(row) = self.rows.iter().position(|r| r.key == DETAILS) {
            if let Some(rect) = self.row_rect_of(row) {
                let details_card = Rect::new(col.x, rect.y - 1.0, col.w, rect.h + 1.0);
                let fill = card_fill(pal);
                if !details_joined { draw_card_top_edge(p, pal, details_card, fill); }
                if self.filters.cards.is_empty() { draw_card_bottom_edge(p, pal, details_card, fill); }
            }
        }
        p.restore(clip);
    }

    pub(super) fn draw_filter_preview_link(&self, p: &mut Painter, pal: &Palette) {
        let Some(i) = self.rows.iter().position(|r| r.key == "server.rule.preview" && r.text == "Show") else { return; };
        let Some(link) = self.control_rect_of(i, None) else { return; };
        let clip = p.clip(self.form.body_rect());
        p.fill(link, card_fill(pal));
        let label = &self.rows[i].text;
        let x = link.cx() - p.measure(Face::Ui, 13.0, label) * 0.5;
        p.text(Face::Ui, 13.0, x, link.cy(), label, pal.accent, link.w);
        p.underline_range(Face::Ui, 13.0, x, link.cy(), label, 0..label.len(), pal.accent);
        p.restore(clip);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_filter_card(&mut self, p: &mut Painter, pal: &Palette, text: f32, small: f32, _count: usize, card: Card, lifted: bool, reordering: bool) {
        let Card { row: i, number, .. } = card;
        let rule = &self.rows[i];
        let rect = card.painted(card.rect);
        let head = card.painted(card.head);
        let tail = card.painted(card.tail);
        let body = self.filters.body;
        if rect.bottom() + 8.0 < body.y || rect.y - 8.0 > body.bottom() { return; }
        let hovered = self.filters.pointer.is_some_and(|(x, y)| body.contains(x, y) && rect.contains(x, y));
        let focused = self.kb && !self.find_focus && self.form.focus_id() == Some(self.control_id(i));
        let dragging = self.filters.drag.is_some();
        let pending = self.filter_drop_pending();
        let fill = card_fill(pal);
        let line = if focused || lifted { pal.accent } else if hovered { pal.popup_line } else { pal.line };
        let ink = if rule.on { pal.text } else { pal.muted };
        if !reordering {
            // the form's rows under the filter cleared, not the filter above it in the box
            p.fill(Rect::new(card.surface.x, rect.y, card.surface.w, rect.h.max(card.surface.h)), pal.page);
        }
        if lifted {
            p.shadow(rect, CARD_RADIUS, pal.dark);
            draw_card_box(p, rect, fill, line);
        } else {
            self.draw_filter_box_part(p, pal, rect, fill, hovered, focused);
        }

        let cy = head.cy();
        let grip = Rect::new(rect.x + 6.0, cy - 12.0, 22.0, 24.0);
        p.icon(GRIP, 15.0, grip.cx(), cy, pal.muted);
        if !pending { self.filters.hits.push((Hit { action: Action::Grip, row: i }, grip)); }
        // a visible Edit, the ⋯ menu and the row's switch at its right, as every list row
        // (Phase 3, M03); a narrow card puts the three on a line of their own at its foot
        // (`filter_actions_below`), so its number and name have their line to themselves
        let below = filter_actions_below(rect.w);
        let action_cy = if below { tail.cy().min(rect.bottom() - 19.0) } else { cy };
        let (sw, sh) = (super::registry::metrics::SWITCH_W, super::registry::metrics::SWITCH_H);
        let switch = Rect::new(rect.right() - 14.0 - sw, (action_cy - sh / 2.0).round(), sw, sh);
        toggle::draw_toggle(p, pal, switch, &Toggle::new(rule.on), toggle::Look::default());
        self.filters.hits.push((Hit { action: Action::Toggle, row: i }, switch));
        let nx = grip.right() + 3.0;
        let name_x = nx + 25.0;
        let bh = super::registry::metrics::INLINE_BUTTON_H;
        let more = Rect::new(switch.x - 10.0 - MORE_W, (action_cy - bh / 2.0).round(), MORE_W, bh);
        let edit_w = button::width(p, EDIT_WORD, button::Kind::Secondary);
        let edit = Rect::new(more.x - 6.0 - edit_w, more.y, edit_w, bh);
        for (action, r) in [(Action::More, more), (Action::Edit, edit)] {
            let hit = Hit { action, row: i };
            let hot = !dragging && self.filters.pointer.is_some_and(|(x, y)| r.contains(x, y));
            let look = button::Look { hovered: hot, pressed: self.filters.press.is(&hit), ..Default::default() };
            if action == Action::More {
                button::draw(p, pal, r, "", button::Kind::Subtle, look);
                p.icon(mdshared_ui::glyph::MORE, 16.0, r.cx(), r.cy(), pal.text);
            } else {
                button::draw(p, pal, r, EDIT_WORD, button::Kind::Secondary, look);
            }
            if !dragging { self.filters.hits.push((hit, r)); }
        }
        p.text(Face::Ui, small, nx, cy, &(number + 1).to_string(), pal.muted, 23.0);
        // the name whole: on its line while it fits (`filter_name_room`), else wrapped at its
        // words, the lines under it in its card's spaces, the rest of the card under them
        let room = filter_name_room(p, rect.w);
        let line_h = p.paragraph_height(Face::Semibold, text, f32::INFINITY, &rule.label);
        if p.measure(Face::Semibold, text, &rule.label) <= room {
            p.text(Face::Semibold, text, name_x, cy, &rule.label, ink, room);
        } else {
            p.paragraph(Face::Semibold, text, name_x, cy - line_h / 2.0, room, &rule.label, ink);
        }
        let shift = self.filter_name_extra(rule) as f32 * self.filter_space_pitch();
        let head = Rect::new(head.x, head.y, head.w, head.h + shift);
        if let Some(summary) = &rule.filter_summary {
            let left = (nx - 1.0).min(rect.x + rect.w * 0.23);
            for (label, spans, cy) in [("If", &summary.conditions, head.bottom() + 1.0), ("Then", &summary.actions, head.bottom() + 20.0)] {
                let line = Rect::new(left, cy - 9.0, (rect.right() - 10.0 - left).max(0.0), 18.0);
                if summary_line(p, pal, label, spans, line, small, ink) && !dragging {
                    let full = spans.iter().map(SummarySpan::text).collect::<String>();
                    self.filters.summary_tips.push((i, label, line, format!("{label} {full}")));
                }
            }
        }
        // The shadow analysis describes the committed order. Keep its space in the preview
        // and restore the warning when the server's order is known.
        if !rule.text.is_empty() && !pending {
            let top = if rule.filter_summary.is_some() { head.bottom() + 40.0 } else { head.bottom() + 2.0 };
            let note_w = (rect.w - 20.0).max(0.0);
            let layout = warning_layout(p, &rule.text, note_w, small);
            let note = Rect::new(rect.x + 10.0, top, note_w, (card.warning_bottom + card.offset - top - 8.0).clamp(18.0, layout.height.max(24.0)));
            p.frame(note, tokens::RADIUS, pal.warn_bg, mix(pal.warn, pal.warn_bg, 0.52));
            let text = Action::Above.title();
            if layout.stacked {
                // the whole warning, wrapped, then its fix under it
                let line = p.paragraph_height(Face::Ui, small, f32::INFINITY, &rule.text);
                p.icon(icons::WARN, 14.0, note.x + 12.0, note.y + WARNING_PAD + line / 2.0, pal.warn);
                p.paragraph(Face::Ui, small, note.x + 23.0, note.y + WARNING_PAD, layout.text_w, &rule.text, pal.warn);
                let w = p.measure(Face::Semibold, small, text) + 8.0;
                let fix = Rect::new(note.x + 19.0, note.bottom() - WARNING_PAD - WARNING_FIX_H, w, WARNING_FIX_H);
                p.text(Face::Semibold, small, fix.x + 4.0, fix.cy(), text, pal.accent, (fix.w - 8.0).max(0.0));
                self.filters.hits.push((Hit { action: Action::Above, row: i }, fix));
            } else {
                p.icon(icons::WARN, 14.0, note.x + 12.0, note.cy(), pal.warn);
                let w = (p.measure(Face::Semibold, small, text) + 12.0).min(note.w * 0.5);
                let fix = Rect::new(note.right() - w, note.y, w, note.h);
                p.text(Face::Ui, small, note.x + 23.0, note.cy(), &rule.text, pal.warn, (fix.x - note.x - 29.0).max(0.0));
                p.text(Face::Semibold, small, fix.x + 4.0, note.cy(), text, pal.accent, (fix.w - 8.0).max(0.0));
                self.filters.hits.push((Hit { action: Action::Above, row: i }, fix));
            }
        }
    }
}

impl Page {
    /// Whether the "Show each filter's conditions" row follows New filter in the filters' box
    /// (the box's first row, Phase 3 M02): it is then a row of the box, not the box's top.
    fn details_joined(&self) -> bool {
        let Some(details) = self.rows.iter().position(|r| r.key == DETAILS) else { return false };
        self.rows[..details].iter().rev().find(|r| !r.kind.starts_with("wrapped-")).is_some_and(|r| r.key == NEW)
    }

    /// Filter `rect`'s part of the filters' one white box: its sides, the box's rounded top or
    /// bottom when it is at an end, and the 1 px line above it otherwise; a hovered filter is
    /// tinted, a focused one ringed in the accent inside the box.
    fn draw_filter_box_part(&self, p: &mut Painter, pal: &Palette, rect: Rect, fill: mdshared_ui::gfx::Rgb, hovered: bool, focused: bool) {
        let (top, bottom) = self.filters.box_ends.unwrap_or((rect.y, rect.bottom()));
        let first = (rect.y - top).abs() < 0.5;
        let last = (rect.bottom() - bottom).abs() < 0.5;
        let r = CARD_RADIUS;
        // the box's frame, cut to this filter: rounded only where the box ends
        let above = if first { 0.0 } else { 2.0 * r };
        let below = if last { 0.0 } else { 2.0 * r };
        let frame = Rect::new(rect.x, rect.y - above, rect.w, rect.h + above + below);
        let clip = p.clip(rect);
        p.frame(frame, r, if hovered { mix(fill, pal.text, 0.03) } else { fill }, pal.line);
        p.restore(clip);
        // the 1 px line above each filter; the first's is the form's line under the "Show each
        // filter's" row, a pixel above it (redrawn: a reorder clears the rows under the cards)
        if !first {
            let top_slot = self.filters.under_details.is_some_and(|y| (rect.y - y).abs() < 0.5);
            p.fill(Rect::new(rect.x, rect.y - if top_slot { 1.0 } else { 0.0 }, rect.w, 1.0), pal.line);
        }
        if focused {
            let ring = Rect::new(rect.x + 1.0, rect.y + 1.0, (rect.w - 2.0).max(0.0), (rect.h - 2.0).max(0.0));
            p.outline(ring, tokens::RADIUS, pal.accent);
        }
    }
}

const WARNING_PAD: f32 = 5.0;
const WARNING_FIX_H: f32 = 18.0;

/// A filter's conflict warning in a banner `note_w` wide: on one line beside its fix ("Move
/// above it") while it fits, else wrapped with the fix under it, and the banner's height.
pub(super) struct WarningLayout { pub stacked: bool, pub text_w: f32, pub height: f32 }

pub(super) fn warning_layout(p: &mut Painter, text: &str, note_w: f32, small: f32) -> WarningLayout {
    let fix = p.measure(Face::Semibold, small, Action::Above.title()) + 12.0;
    let beside = note_w - 23.0 - 6.0 - fix.min(note_w * 0.5);
    if p.measure(Face::Ui, small, text).ceil() <= beside {
        return WarningLayout { stacked: false, text_w: beside, height: 24.0 };
    }
    let text_w = (note_w - 23.0 - 10.0).max(1.0);
    let height = WARNING_PAD + p.paragraph_height(Face::Ui, small, text_w, text) + 2.0 + WARNING_FIX_H + WARNING_PAD;
    WarningLayout { stacked: true, text_w, height }
}

impl Page {
    /// The spaces a rule's wrapped warning takes after its own (`wrap_form_help`), 0 for none.
    pub(super) fn warning_extra(&self, rule: &crate::ui_types::SettingRow) -> usize {
        if rule.kind != "rule" { return 0; }
        // (a narrow card's line for its actions is not its warning's: `filter_actions_below`)
        let actions_line = usize::from(filter_actions_below(self.form.column_rect().w));
        self.wrapped_for(&rule.key).map_or(0, |layout| layout.help_rows.saturating_sub(actions_line + self.filter_name_extra(rule)))
    }

    /// The spaces a rule's wrapped name takes after its own (`filter_name_rows`), 0 for none.
    pub(super) fn filter_name_extra(&self, rule: &crate::ui_types::SettingRow) -> usize {
        if rule.kind != "rule" || self.wrapped_for(&rule.key).is_none() { return 0; }
        self.filters.name_rows.iter().find(|(k, _)| *k == rule.key).map_or(0, |(_, n)| *n)
    }

    /// A filter card's space's pitch: its height and the gap the form keeps after a heading row.
    pub(super) fn filter_space_pitch(&self) -> f32 {
        self.rows.iter().position(|r| r.kind == "filter-space")
            .and_then(|i| self.row_rect_of(i)).map_or(41.0, |r| r.h + mdshared_ui::settings::INLINE_GROUP_GAP)
    }

    /// Measures each filter's name on its card `width` wide (`filter_name_rows`), for the
    /// spaces `wrap_form_help` gives it.
    pub(super) fn measure_filter_names(&mut self, p: &mut Painter, width: f32) {
        let space = self.filter_space_pitch();
        let size = crate::ui::metrics::Metrics::DEFAULT.text;
        self.filters.name_rows = self.rows.iter().filter(|r| r.kind == "rule")
            .map(|r| (r.key.clone(), filter_name_rows(p, &r.label, width, size, space))).filter(|(_, n)| *n > 0).collect();
    }

    /// How many spaces after its own a rule's warning needs at column width `width` (with its
    /// card's 10 px insides and its row's spacing `space`).
    pub(super) fn warning_rows(&self, p: &mut Painter, rule: &crate::ui_types::SettingRow, width: f32, space: f32) -> usize {
        if rule.text.is_empty() { return 0; }
        let small = crate::ui::metrics::Metrics::DEFAULT.text_small;
        let layout = warning_layout(p, &rule.text, (width - 20.0).max(0.0), small);
        if !layout.stacked { return 0; }
        // the banner has the warning space's height less 8 px; the extra spaces give the rest
        ((layout.height + 8.0 - space) / space.max(1.0)).ceil().max(1.0) as usize
    }
}

/// Draw a single inline line. Reserve one ellipsis for the complete line if anything is hidden.
fn summary_line(p: &mut Painter, pal: &Palette, label: &str, spans: &[SummarySpan], rect: Rect, size: f32, ink: Rgb) -> bool {
    let readable = |color| mdshared_ui::tokens::legible(color, card_fill(pal), 4.5);
    let (ink, accent, stop) = (readable(ink), readable(pal.accent), readable(pal.warn));
    let label_w = p.measure(Face::Ui, size, "Then") + 9.0;
    p.text(Face::Ui, size, rect.x, rect.cy(), label, readable(pal.muted), rect.w.min(label_w));
    let space = p.measure(Face::Ui, size, "n n") - p.measure(Face::Ui, size, "nn");
    let runs: Vec<_> = spans.iter().map(|span| {
        let text = span.text();
        let trimmed = text.trim();
        let text_on_line = if trimmed.contains(['\r', '\n', '\t']) {
            Cow::Owned(trimmed.replace(['\r', '\n', '\t'], " "))
        } else {
            Cow::Borrowed(trimmed)
        };
        let (face, color) = match span {
            SummarySpan::Plain(_) => (Face::Ui, ink),
            SummarySpan::Accent(_) => (Face::Semibold, accent),
            SummarySpan::Stop => (Face::Ui, stop),
        };
        let before = if text.starts_with(' ') { space } else { 0.0 };
        let after = if text.ends_with(' ') { space } else { 0.0 };
        let width = p.measure(face, size, &text_on_line);
        (text_on_line, face, color, before, width, after)
    }).collect();
    let mut x = rect.x + label_w;
    let right = rect.right();
    let cut = runs.iter().map(|(_, _, _, before, w, after)| before + w + after).sum::<f32>() > right - x;
    let ellipsis = if cut { p.measure(Face::Ui, size, "…").max(p.measure(Face::Semibold, size, "…")) } else { 0.0 };
    let limit = right - ellipsis;
    for (text, face, color, before, width, after) in runs {
        x += before;
        if cut && x + width > limit {
            if x <= limit {
                let shortened = format!("{text}…");
                p.text(face, size, x, rect.cy(), &shortened, color, right - x);
            } else if ellipsis <= right - rect.x - label_w {
                p.text(Face::Ui, size, limit, rect.cy(), "…", ink, ellipsis);
            }
            break;
        }
        p.text(face, size, x, rect.cy(), &text, color, f32::INFINITY);
        x += width + after;
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_settings::{self, Shared};
    use mdshared_ui::anim::Policy;
    use mdshared_ui::settings::Value as FormValue;
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn draw(page: &mut Page) {
        let mut anim = Animator::new();
        anim.set_policy(Policy::Never);
        draw_with(page, &mut anim, 1000.0);
    }

    fn draw_with(page: &mut Page, anim: &mut Animator, width: f32) {
        let mut bitmap = mdshared_text::Bitmap::new(1000, 960);
        let mut gfx = crate::ui::settings_page::test_gfx();
        page.draw_page(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &mdshared_ui::theme::LIGHT,
            Rect::new(0.0, 0.0, width, 960.0), &crate::ui::metrics::Metrics::DEFAULT, false, anim);
    }

    fn tick(page: &mut Page, anim: &mut Animator, now: Instant, ms: u64) -> bool {
        anim.begin_frame(now + Duration::from_millis(ms));
        draw_with(page, anim, 1000.0);
        anim.end_frame().is_some()
    }

    fn demo() -> Shared {
        let shared = Shared::default();
        {
            let mut cache = shared.lock().unwrap();
            cache.demo = true;
            cache.rules = crate::rule_settings::demo_rules();
        }
        shared
    }

    fn card(page: &Page, id: &str) -> Card {
        *page.filters.cards.iter().find(|c| page.rows[c.row].key == id).unwrap()
    }

    fn hit_rect(page: &Page, id: &str, action: Action) -> Rect {
        page.filters.hits.iter().find(|(h, _)| page.rows[h.row].key == id && h.action == action).unwrap().1
    }

    fn run(page: &mut Page, shared: &Shared, action: Act) {
        let Act::Button(key) = action else { panic!("expected a filter action, got {action:?}"); };
        assert!(server_settings::button(&key, shared).is_none(), "demo write is in memory");
        page.load();
    }

    fn page_with_cache(shared: &Shared) -> Page {
        let mut page = Page::new(false, crate::settings::Account::default());
        page.srv = Some(shared.clone());
        page.server_ready = true;
        assert!(page.open_id(crate::settings::page::FILTERS));
        draw(&mut page);
        page
    }

    fn new_editor() -> Shared {
        let shared = Shared::default();
        shared.lock().unwrap().filters_loaded = true;
        server_settings::button(NEW, &shared);
        shared
    }

    fn control(page: &Page, key: &str) -> u32 {
        page.control_id(page.rows.iter().position(|r| r.key == key).unwrap())
    }

    #[test]
    fn narrow_editor_keeps_the_field_and_text_origin_inside_the_clip() {
        let shared = new_editor();
        let mut page = page_with_cache(&shared);
        let mut bitmap = mdshared_text::Bitmap::new(300, 650);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = crate::ui::metrics::Colours::new(false).pal;
        page.draw_page(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &pal,
            Rect::new(0.0, 0.0, 300.0, 650.0), &crate::ui::metrics::Metrics::DEFAULT,
            true, &mut mdshared_ui::anim::Animator::new());
        let body = page.form.body_rect();
        for key in ["server.rule.name", "server.rule.condition.value:0"] {
            let index = page.row_by_key(crate::settings::page::FILTERS, key).unwrap();
            assert!(page.form.focus_row(page.control_id(index)));
            let field = page.form.control_rect(page.form_index(index).unwrap());
            // The pinned painter starts text and the caret 10 px inside the text field.
            assert!(body.contains(field.x + 10.0, field.cy()), "{key}: {field:?} in {body:?}");
            assert!(field.x >= body.x && field.right() <= body.right() - super::super::SCROLLBAR_LANE);
        }
    }

    #[test]
    fn r7_1_filter_size_has_a_readable_unit_at_large_text_sizes() {
        use crate::settings::{self, Settings};
        use crate::ui::metrics::Metrics;

        let shared = new_editor();
        let size = crate::filters_x::FIELDS.iter().position(|(key, _)| *key == "size").unwrap();
        server_settings::edit("server.rule.condition.field:0", &json!(size), &shared);
        let mut page = page_with_cache(&shared);
        let mut bitmap = mdshared_text::Bitmap::new(820, 620);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        for size in ["xx-large", "huge"] {
            let mut metrics = Metrics::DEFAULT;
            metrics.apply_readability(&Settings::with_prefs(json!({"fontSize":size}).as_object().unwrap().clone()));
            for w in [520., 820.] {
                page.single = w == 520.;
                page.draw(&mut painter, &mdshared_ui::theme::LIGHT, Rect::new(104., 40., w - 104., 570.),
                    &metrics, true, &mut Animator::new());
                let row = page.row_by_key(settings::page::FILTERS, "server.rule.condition.value:0").unwrap();
                let control = page.form.control_rect(page.form_index(row).unwrap());
                let caption = "Size (bytes)";
                assert_eq!(page.rows[row].label, caption);
                let column = page.form.column_rect();
                let label_fits = painter.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, caption) <= control.x - column.x - 26.0;
                let stacked = page.rows[..row].iter().rposition(|r| r.kind == "wrapped-label" && r.label == caption)
                    .is_some_and(|i| i + page.rows[i].index as usize == row && page.row_rect_of(i).unwrap().bottom() <= control.y);
                assert!(label_fits || stacked, "{w}px / {size}: the size label overlaps its input");
            }
        }
    }

    #[test]
    fn completed_preview_keeps_pending_name_text_and_caret() {
        let shared = new_editor();
        server_settings::edit("server.rule.condition.value:0", &json!("reports"), &shared);
        let mut page = page_with_cache(&shared);
        let name = control(&page, "server.rule.name");
        assert!(page.form.focus_row(name));
        for c in ['a', 'c'] {
            page.key(&KeyName::Char(c), Mods::default(), Some(&c.to_string()));
        }
        page.key(&KeyName::Left, Mods::default(), None);
        assert_eq!(page.pending.as_ref().unwrap().text, "ac");
        {
            let mut cache = shared.lock().unwrap();
            let token = crate::rule_settings::preview_token(&cache).unwrap();
            assert!(crate::rule_settings::set_preview(&mut cache, &token, Ok(vec![json!({
                "headers": {"from": ["reports@example.test"]}
            })])));
        }
        // The worker has put the sample in the cache and reloads the page.
        page.load();
        draw(&mut page);
        assert!(page.rows.iter().any(|r| r.key == "server.rule.preview" && r.label.starts_with("1 message matches")));
        assert_eq!(page.form.focused_text_id(), Some(name));
        page.key(&KeyName::Char('b'), Mods::default(), Some("b"));
        assert_eq!(page.flush(), Act::Server("server.rule.name".into(), json!("abc")));
    }

    #[test]
    fn correcting_a_failed_save_keeps_focus_through_successive_keystrokes() {
        let shared = new_editor();
        assert!(server_settings::button("server.rule.save", &shared).is_none());
        let mut page = page_with_cache(&shared);
        assert!(page.rows.iter().any(|r| r.key == "server.rule.message" && r.label.contains("Add a value")));
        let key = "server.rule.condition.value:0";
        let id = control(&page, key);
        assert!(page.form.focus_row(id));
        for (c, text) in [('m', "m"), ('a', "ma"), ('i', "mai"), ('l', "mail")] {
            assert_eq!(page.key(&KeyName::Char(c), Mods::default(), Some(&c.to_string())), Act::Server(key.into(), json!(text)));
            server_settings::edit(key, &json!(text), &shared);
            page.load();
            draw(&mut page);
            assert!(!page.rows.iter().any(|r| r.key == "server.rule.message"));
            assert_eq!(page.form.focused_text_id(), Some(id));
        }
    }

    /// Phase 3 (M03): a filter's Edit, ⋯ and switch are drawn without a hover, left to right,
    /// the switch at the card's right; the gaps between them (over the form's row beneath) take
    /// no press and toggle nothing, and the painted switch is the one that toggles.
    #[test]
    fn click_between_card_buttons_does_not_toggle_the_row_beneath() {
        let shared = demo();
        let mut page = page_with_cache(&shared);
        let (i, card) = {
            let card = &page.filters.cards[0];
            (card.row, card.rect)
        };
        // no pointer over the card: its buttons are drawn all the same
        assert!(page.filters.pointer.is_none());
        let action_rect = |page: &Page, action| page.filters.hits.iter().find(|(h, _)| h.row == i && h.action == action).unwrap().1;
        let (edit, more, switch) = (action_rect(&page, Action::Edit), action_rect(&page, Action::More), action_rect(&page, Action::Toggle));
        assert!(edit.right() < more.x && more.right() < switch.x, "Edit {edit:?}, ⋯ {more:?}, switch {switch:?} in order");
        assert!((switch.right() - (card.right() - 14.0)).abs() < 0.5, "the switch {switch:?} at the card's right {card:?}");
        let y = edit.cy();
        for gutter in [(edit.right() + more.x) / 2.0, (more.right() + switch.x) / 2.0] {
            assert!(page.filters.at(gutter, y).is_none(), "the gap at {gutter} is no button");
            assert_eq!(page.press(gutter, y, Mods::default(), 1), Act::Redraw);
            assert_eq!(page.release(gutter, y), Act::Redraw);
            assert!(matches!(page.form.value(page.control_id(i)), Some(FormValue::Bool(true))), "the gap at {gutter} toggled the filter");
        }
        page.press(switch.cx(), switch.cy(), Mods::default(), 1);
        assert_eq!(page.release(switch.cx(), switch.cy()), Act::Server("server.rule.toggle:reviews".into(), json!(false)));
        assert_eq!(page.key(&KeyName::Space, Mods::default(), None),
            Act::Server("server.rule.toggle:reviews".into(), json!(false)));
    }

    #[test]
    fn card_drag_arrows_keyboard_and_shadow_fix_reorder_the_same_list() {
        let shared = demo();
        let mut page = page_with_cache(&shared);
        let grip = hit_rect(&page, "family", Action::Grip);
        let first = page.filters.cards[0].rect;
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        page.pointer_move(grip.cx(), first.y + 4.0);
        let action = page.release(grip.cx(), first.y + 4.0);
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[0]["id"], "family");

        // the ⋯ menu's Move down (Phase 3, M03: the row's other actions are in its menu)
        draw(&mut page);
        let more = hit_rect(&page, "family", Action::More);
        page.press(more.cx(), more.cy(), Mods::default(), 1);
        assert_eq!(page.release(more.cx(), more.cy()), Act::Button(format!("{MORE}family")));
        let (key, label, _, enabled, _) = page.filter_menu("family").into_iter().nth(1).unwrap();
        assert_eq!((key.as_str(), label, enabled), ("server.rule.down:family", "Move down", true));
        assert_eq!(page.row_menu_key(&key), None, "the window presses it as the row's button");
        run(&mut page, &shared, Act::Button(key));
        assert_eq!(shared.lock().unwrap().rules[1]["id"], "family");

        draw(&mut page);
        let fix = hit_rect(&page, "disk", Action::Above);
        page.press(fix.cx(), fix.cy(), Mods::default(), 1);
        let action = page.release(fix.cx(), fix.cy());
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[2]["id"], "disk");

        draw(&mut page);
        let row = page.rows.iter().position(|r| r.key == "disk").unwrap();
        assert!(page.form.focus_row(page.control_id(row)));
        let action = page.key(&KeyName::Up, Mods { alt: true, ..Default::default() }, None);
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[1]["id"], "disk");
        let action = page.key(&KeyName::Down, Mods { alt: true, ..Default::default() }, None);
        assert_eq!(action, Act::Button("server.rule.down:disk".into()));
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[2]["id"], "disk");
        assert!(page.rows.iter().find(|r| r.key == "disk").unwrap().text.is_empty());

        draw(&mut page);
        let more = hit_rect(&page, "family", Action::More);
        page.press(more.cx(), more.cy(), Mods::default(), 1);
        assert_eq!(page.release(more.cx(), more.cy()), Act::Button(format!("{MORE}family")));
        let (key, label, _, enabled, _) = page.filter_menu("family").into_iter().next().unwrap();
        assert_eq!((key.as_str(), label, enabled), ("server.rule.up:family", "Move up", true));
        run(&mut page, &shared, Act::Button(key));
        let cache = shared.lock().unwrap();
        assert_eq!(cache.rules[0]["id"], "family");
        assert_eq!(cache.script_text, crate::sieve::generate(&cache.rules, ""));
    }

    #[test]
    fn drag_lifts_slides_and_settles_without_moving_drop_thresholds() {
        let shared = demo();
        let mut page = page_with_cache(&shared);
        let mut anim = Animator::new();
        anim.set_policy(Policy::Always);
        let now = Instant::now();
        let grip = hit_rect(&page, "family", Action::Grip);
        let source = card(&page, "family");
        let target = card(&page, "reviews");
        assert!(!tick(&mut page, &mut anim, now, 0));
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        assert!(!tick(&mut page, &mut anim, now, 1));
        assert_eq!(page.filters.lifted, Some(source.track));
        assert_eq!(card(&page, "family").offset, 0.0);

        let (x, y) = (grip.cx() + 12.0, target.rect.y + 8.0);
        page.pointer_move(x, y);
        assert!(tick(&mut page, &mut anim, now, 10));
        assert_eq!(card(&page, "family").offset, y - grip.cy());
        assert_eq!(card(&page, "reviews").offset, 0.0);
        assert!(tick(&mut page, &mut anim, now, 60));
        let slide = card(&page, "reviews").offset;
        assert!(slide > 0.0 && slide < source.surface.h);
        assert_eq!(page.filters.gap(page.filters.drag.as_ref().unwrap(), x, y).unwrap().number, 0);

        let action = page.release(x, y);
        assert_eq!(action, Act::Button("server.rule.drop:0:family".into()));
        run(&mut page, &shared, action);
        assert!(tick(&mut page, &mut anim, now, 61));
        assert_eq!(card(&page, "family").number, 0);
        let start = card(&page, "family").offset.abs();
        assert!(start > 0.0);
        assert!(tick(&mut page, &mut anim, now, 111));
        assert!((0.0..start).contains(&card(&page, "family").offset.abs()));
        for ms in [161, 211, 261] { tick(&mut page, &mut anim, now, ms); }
        assert!(!tick(&mut page, &mut anim, now, 311));
        assert!(!page.filter_reordering());
        assert!(page.filters.cards.iter().all(|c| c.offset == 0.0));
    }

    #[test]
    fn reduced_motion_moves_preview_and_drop_in_one_frame() {
        let shared = demo();
        let mut page = page_with_cache(&shared);
        let mut anim = Animator::new();
        anim.set_policy(Policy::Never);
        let now = Instant::now();
        let grip = hit_rect(&page, "family", Action::Grip);
        let source = card(&page, "family");
        let target = card(&page, "reviews");
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        page.pointer_move(grip.cx(), target.rect.y + 8.0);
        assert!(!tick(&mut page, &mut anim, now, 0));
        assert_eq!(card(&page, "reviews").offset, source.surface.y - target.surface.y);
        assert_eq!(card(&page, "family").offset, target.rect.y + 8.0 - grip.cy());
        let action = page.release(grip.cx(), target.rect.y + 8.0);
        run(&mut page, &shared, action);
        assert!(!tick(&mut page, &mut anim, now, 16));
        assert!(!page.filter_reordering());
        assert_eq!(card(&page, "family").offset, 0.0);
        assert_eq!(card(&page, "family").number, 0);
    }

    #[test]
    fn failed_drop_returns_and_a_new_drag_uses_the_painted_grip() {
        let shared = demo();
        let mut page = page_with_cache(&shared);
        let mut anim = Animator::new();
        anim.set_policy(Policy::Always);
        let now = Instant::now();
        let grip = hit_rect(&page, "family", Action::Grip);
        let source = card(&page, "family");
        let target = card(&page, "reviews");
        let y = target.rect.y + 8.0;
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        page.pointer_move(grip.cx(), y);
        tick(&mut page, &mut anim, now, 0);
        let Act::Button(key) = page.release(grip.cx(), y) else { panic!("expected drop"); };
        let token = page.filter_drop_started(&key).unwrap();
        for ms in [1, 51, 101, 151, 201] { tick(&mut page, &mut anim, now, ms); }
        assert_eq!(card(&page, "family").offset, target.surface.y - source.surface.y);
        assert_eq!(card(&page, "family").number, 0);
        assert_eq!(card(&page, "family").slot, 1, "only the preview moved");
        page.filter_drop_finished(&token);
        assert!(tick(&mut page, &mut anim, now, 202));
        assert!(tick(&mut page, &mut anim, now, 252));
        let moving = card(&page, "family");
        assert!((-source.surface.h..0.0).contains(&moving.offset));
        let painted_grip = hit_rect(&page, "family", Action::Grip);
        page.press(painted_grip.cx(), painted_grip.cy(), Mods::default(), 1);
        tick(&mut page, &mut anim, now, 253);
        assert!((card(&page, "family").offset - moving.offset).abs() < 0.01);
        assert_eq!(page.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(!matches!(page.release(grip.cx(), y), Act::Button(_)));
        for ms in [254, 304, 354, 404, 454] { tick(&mut page, &mut anim, now, ms); }
        assert_eq!(card(&page, "family").offset, 0.0);
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        page.pointer_move(grip.cx(), y);
        assert!(page.filter_pointer_left());
        assert!(!matches!(page.release(grip.cx(), y), Act::Button(_)));
        assert_eq!(shared.lock().unwrap().rules[1]["id"], "family");
    }

    #[test]
    fn narrow_summary_exposes_the_full_text_in_a_tooltip() {
        let shared = demo();
        let long = "quarterly billing 📨 ".repeat(14);
        shared.lock().unwrap().rules[0]["conditions"][1]["value"] = json!(long.trim());
        let mut page = page_with_cache(&shared);
        let check = |page: &Page| {
            let row = card(page, "reviews").row;
            let (_, _, anchor, _) = page.filters.summary_tips.iter().find(|(i, label, _, _)| *i == row && *label == "If").unwrap();
            let tip = page.filter_tip(anchor.cx(), anchor.cy()).unwrap();
            assert_eq!(tip.text, format!("If From is the address “notify@code.example.org” and Subject contains “{}”", long.trim()));
        };
        draw_with(&mut page, &mut Animator::new(), 420.0);
        check(&page);
        server_settings::edit(DETAILS, &json!(false), &shared);
        page.load();
        draw(&mut page);
        assert!(page.filters.summary_tips.is_empty());
    }

    #[test]
    fn review_pending_drop_suspends_relative_reordering() {
        let mut page = page_with_cache(&demo());
        let grip = hit_rect(&page, "disk", Action::Grip);
        let target = card(&page, "server").rect.y + 8.0;
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        let Act::Button(key) = page.release(grip.cx(), target) else { panic!("expected drop") };
        let token = page.filter_drop_started(&key).unwrap();
        page.pointer_move(grip.cx(), target);
        draw(&mut page);
        let mods = Mods { alt: true, ..Default::default() };
        for key in [KeyName::Up, KeyName::Down] {
            assert!(!matches!(page.key(&key, mods, None), Act::Button(_)));
        }
        assert!(page.filters.hits.iter().all(|(h, _)| !matches!(h.action, Action::Up | Action::Down | Action::Above | Action::Grip)));
        assert_eq!(card(&page, "disk").number, 2, "the painted number follows the preview");
        assert_eq!(page.rows[card(&page, "disk").row].index, 3, "the saved order is still authoritative");
        page.filter_drop_finished(&token);
        draw(&mut page);
        assert!(page.filters.hits.iter().any(|(h, _)| h.action == Action::Above));
        assert!(matches!(page.key(&KeyName::Up, mods, None), Act::Button(_)));
    }

    #[test]
    fn review_duplicate_ids_disable_structured_editing_but_leave_script_available() {
        let shared = demo();
        {
            let mut cache = shared.lock().unwrap();
            cache.filters_loaded = true;
            cache.rules[1]["id"] = json!("reviews");
            cache.script_text = crate::sieve::generate(&cache.rules, "");
            let parsed = crate::sieve::parse(&cache.script_text);
            assert!(parsed.locked);
            assert_eq!(parsed.metadata["rules"][1]["id"], "reviews");
        }
        assert!(server_settings::delete_prompt("server.rule.delete:reviews", &shared).is_none());
        assert!(server_settings::confirmed_rule_delete("server.rule.delete:reviews", &shared, String::new()).is_none());
        for key in ["server.rule.up:reviews", "server.rule.drop:5:reviews", "server.rule.edit:reviews"] {
            assert!(server_settings::button(key, &shared).is_none());
        }
        assert!(server_settings::edit("server.rule.toggle:reviews", &json!(false), &shared).is_none());
        {
            let cache = shared.lock().unwrap();
            assert!(cache.rule_editor.is_none());
            assert_eq!(cache.rules[0]["enabled"], true);
            assert_eq!(cache.rules[1]["id"], "reviews");
        }
        let mut page = page_with_cache(&shared);
        assert!(page.filters.cards.is_empty());
        assert!(page.rows.iter().any(|r| r.desc.contains("share the same ID")));
        assert_eq!(page.key(&KeyName::Char('e'), Mods { ctrl: true, shift: true, ..Default::default() }, None), Act::Redraw);
        assert!(page.lines.is_some());
    }

    #[test]
    fn review_opening_script_cancels_the_held_drag_before_release() {
        let shared = demo();
        shared.lock().unwrap().filters_loaded = true;
        let mut page = page_with_cache(&shared);
        let grip = hit_rect(&page, "disk", Action::Grip);
        let y = card(&page, "reviews").rect.y + 7.0;
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        page.pointer_move(grip.cx(), y);
        assert_eq!(page.key(&KeyName::Char('e'), Mods { ctrl: true, shift: true, ..Default::default() }, None), Act::Redraw);
        assert!(page.lines.is_some());
        assert!(!matches!(page.release(grip.cx(), y), Act::Button(_)));
        assert!(page.filters.drag.is_none());
    }

    #[test]
    fn review_search_matches_short_words_in_expanded_summary() {
        let mut page = page_with_cache(&demo());
        page.search("disk");
        assert!(page.rows.iter().any(|r| r.kind == "rule" && r.key == "server"));
    }

    #[test]
    fn review_lifted_card_stays_in_the_column() {
        let mut page = page_with_cache(&demo());
        let grip = hit_rect(&page, "disk", Action::Grip);
        let original = card(&page, "disk");
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        page.pointer_move(grip.cx() + 90.0, grip.cy() - 60.0);
        draw(&mut page);
        let lifted = card(&page, "disk");
        assert_eq!(lifted.painted(lifted.rect).x, original.rect.x);
        assert_eq!(lifted.painted(lifted.rect).y, original.rect.y - 60.0);
    }

    #[test]
    fn lifted_filter_shadow_keeps_the_scrollbar_lane_clear() {
        let mut page = page_with_cache(&demo());
        let mut anim = Animator::new();
        draw_with(&mut page, &mut anim, 420.0);
        let grip = hit_rect(&page, "reviews", Action::Grip);
        assert_eq!(page.press(grip.cx(), grip.cy(), Mods::default(), 1), Act::Redraw);
        let mut bitmap = mdshared_text::Bitmap::new(420, 960);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let m = crate::ui::metrics::Metrics::DEFAULT;
        page.draw_filters(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &mdshared_ui::theme::LIGHT,
            m.text, m.text_small, &mut anim);
        let lifted = card(&page, "reviews");
        assert_eq!(page.filters.lifted, Some(lifted.track));
        let y = lifted.rect.cy() as usize;
        let lane = (page.filters.body.right() - SCROLLBAR_LANE).round() as usize;
        let right = page.filters.body.right().round() as usize;
        let row = y * bitmap.width as usize * 4;
        assert!(bitmap.pixels[row + lane * 4..row + right * 4].iter().all(|&byte| byte == 0));
    }

    #[test]
    /// Phase 3 (M02): "Your filters" is the list's heading and New filter the first row of its
    /// box, a form row as every list page's New (it was a primary button in a toolbar beside
    /// the heading); the reorder hint never overlaps the conditions row's label or switch.
    fn new_filter_is_the_first_row_and_the_reorder_hint_never_overlaps() {
        use crate::settings::{self, Settings};
        use crate::ui::metrics::{Colours, Metrics};

        let shared = demo();
        shared.lock().unwrap().filters_loaded = true;
        let mut gfx = crate::ui::settings_page::test_gfx();
        for dark in [false, true] {
            let pal = Colours::new(dark).pal;
            for (scale_label, font_size) in [("100%", "normal"), ("150%", "xx-large"), ("200%", "huge")] {
                let mut metrics = Metrics::DEFAULT;
                metrics.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                let base_small = metrics.text_small / metrics.text_scale;
                for (win_w, win_h) in [(1280_u32, 800_u32), (520_u32, 480_u32)] {
                    let mut page = Page::new(false, settings::Account::default());
                    page.srv = Some(shared.clone());
                    page.server_ready = true;
                    page.single = win_w == 520;
                    assert!(page.open_id(settings::page::FILTERS));
                    let mut bmp = mdshared_text::Bitmap::new(win_w, win_h);
                    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                    let area = Rect::new(104.0, 40.0, win_w as f32 - 104.0, win_h as f32 - 40.0);
                    page.draw(&mut p, &pal, area, &metrics, false, &mut Animator::new());
                    let count = page.rows.iter().filter(|r| r.kind == "rule").count();
                    let heading = page.rows.iter().position(|r| r.kind == "section" && r.key == "server.rule.toolbar").expect("the list's heading");
                    assert_eq!(page.rows[heading].label, format!("Your filters  \u{b7}  {count}"));
                    let new = page.rows.iter().position(|r| r.key == NEW).expect("New filter");
                    assert_eq!((page.rows[new].kind.as_str(), page.rows[new].label.as_str(), page.rows[new].text.as_str()),
                        ("button", "Create a filter", "New filter"));
                    // right after the heading: only its own label, when it stands above its button
                    let stacked = page.wrapped_for(NEW).map_or(0, |l| l.label_rows);
                    assert_eq!(new, heading + 1 + stacked, "{win_w}x{win_h} {scale_label}: New filter is the box's first row");
                    assert!(page.rows[heading + 1..new].iter().all(|r| r.kind == "wrapped-label" && r.label == "Create a filter"),
                        "{win_w}x{win_h} {scale_label}: {:?} between the heading and New filter", &page.rows[heading + 1..new]);
                    let col = page.form.column_rect();
                    let control = page.form.control_rect(page.form_index(new).unwrap());
                    assert!(control.x >= col.x && control.right() <= col.right() + 0.5,
                        "{win_w}x{win_h} {scale_label} dark={dark}: New filter {control:?} outside the column {col:?}");
                    // the conditions row is next in the same box, a line under New filter
                    let details_i = page.rows.iter().position(|r| r.key == DETAILS).expect("details toggle");
                    assert!(page.rows[new + 1..details_i].iter().all(|r| r.kind.starts_with("wrapped-")), "{win_w}x{win_h} {scale_label}: New filter, then the conditions row");
                    assert!(page.details_joined());

                    let details_i = page.rows.iter().position(|r| r.key == DETAILS).expect("details toggle");
                    let details_rect = page.row_rect_of(details_i).expect("details row rect");
                    let toggle_rect = page.form.control_rect(page.form_index(details_i).unwrap());
                    p.scale = metrics.text_scale;
                    let details_label_w = p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &page.rows[details_i].label);
                    let hint_w = p.measure(Face::Ui, base_small, REORDER_HINT);
                    p.scale = 1.0;
                    let label_end = details_rect.x + 14.0 + details_label_w;
                    if let Some(hint) = page.filters.reorder_hint {
                        assert!(hint.x >= label_end + 8.0,
                            "{win_w}x{win_h} {scale_label} dark={dark}: hint {hint:?} overlaps details label ending at {label_end}");
                        assert!(hint.right() <= toggle_rect.x - 8.0,
                            "{win_w}x{win_h} {scale_label} dark={dark}: hint {hint:?} overlaps toggle {toggle_rect:?}");
                        assert!(hint.w >= hint_w - 0.5,
                            "{win_w}x{win_h} {scale_label} dark={dark}: hint width {} < {hint_w}", hint.w);
                    }
                    // shown exactly when it fits between the label (12 px clear) and the switch (10 px)
                    let fits = details_rect.x + 14.0 + details_label_w + 12.0 + hint_w <= toggle_rect.x - 10.0;
                    assert_eq!(page.filters.reorder_hint.is_some(), fits,
                        "{win_w}x{win_h} {scale_label} dark={dark}: the reorder hint shows exactly when space allows");
                }
            }
        }
    }
}

#[cfg(test)]
impl Page {
    /// Where the filter editor's × was drawn (and is pressed), when it was.
    pub(super) fn filter_close_rect(&self) -> Option<Rect> {
        self.filters.hits.iter().find(|(h, _)| h.action == Action::Close).map(|(_, r)| *r)
    }

    /// Where filter card `i`'s warning drew its fix, Move above it (and where it is pressed).
    pub(super) fn filter_fix_rect(&self, i: usize) -> Option<Rect> {
        self.filters.hits.iter().find(|(h, _)| h.row == i && h.action == Action::Above).map(|(_, r)| *r)
    }
}

/// Whether a filter card `w` wide puts its Edit and ⋯ on a line of their own at its foot: its
/// grip and number, Edit, ⋯ and its switch would leave its name less than `FILTER_NAME_MIN` on
/// its line.
pub(super) fn filter_actions_below(w: f32) -> bool {
    // grip, number, then Edit (about its least width), ⋯ and the switch
    let fixed = 6.0 + 22.0 + 3.0 + 25.0 + 4.0 + EDIT_LEAST + 6.0 + MORE_W + 10.0 + super::rd::SWITCH_W + 14.0;
    w - fixed < FILTER_NAME_MIN
}

/// The width a filter's name has on its card `w` wide: from after its grip and number to Edit,
/// ⋯ and the switch, or (a narrow card, `filter_actions_below`: they are on its foot line) to
/// the card's padding.
pub(super) fn filter_name_room(p: &mut Painter, w: f32) -> f32 {
    let lead = 6.0 + 22.0 + 3.0 + 25.0;
    let tail = if filter_actions_below(w) { 14.0 + 4.0 } else {
        14.0 + super::rd::SWITCH_W + 10.0 + MORE_W + 6.0 + button::width(p, EDIT_WORD, button::Kind::Secondary) + 6.0 + 4.0
    };
    (w - lead - tail).max(1.0)
}

/// The spaces (`space` apart) a filter's name `name` takes after its card's own on a card `w`
/// wide in `size`: none while it fits its line, else enough for its wrapped lines.
pub(super) fn filter_name_rows(p: &mut Painter, name: &str, w: f32, size: f32, space: f32) -> usize {
    let room = filter_name_room(p, w);
    if p.measure(Face::Semibold, size, name) <= room { return 0; }
    let line = p.paragraph_height(Face::Semibold, size, f32::INFINITY, name).max(1.0);
    let extra = p.paragraph_height(Face::Semibold, size, room, name) - line;
    if extra <= 0.0 { 0 } else { (extra / space.max(1.0)).ceil() as usize }
}

/// A filter row's ⋯ button, as the form's (`TRAILING_MORE_W`), and its Edit's word and least width.
const MORE_W: f32 = 32.0;
const EDIT_WORD: &str = "Edit";
const EDIT_LEAST: f32 = 60.0;

/// The least room a filter's name keeps on its card's line beside its actions.
const FILTER_NAME_MIN: f32 = 90.0;

#[cfg(test)]
impl Page {
    /// The action buttons drawn on filter card `i`: its ⋯ and its Edit.
    pub(super) fn filter_action_rects(&self, i: usize) -> Vec<Rect> {
        self.filters.hits.iter().filter(|(h, _)| h.row == i && !matches!(h.action, Action::Grip | Action::Toggle | Action::Close | Action::Above))
            .map(|(_, r)| *r).collect()
    }

    /// Filter card `i`'s Edit, ⋯ and switch, where they were drawn.
    pub(super) fn filter_buttons(&self, i: usize) -> Option<(Rect, Rect, Rect)> {
        let find = |action| self.filters.hits.iter().find(|(h, _)| h.row == i && h.action == action).map(|(_, r)| *r);
        Some((find(Action::Edit)?, find(Action::More)?, find(Action::Toggle)?))
    }

    /// Where filter card `i`'s name starts (after its grip and number).
    pub(super) fn filter_name_x(&self, i: usize) -> Option<f32> {
        self.filters.hits.iter().find(|(h, _)| h.row == i && h.action == Action::Grip).map(|(_, r)| r.right() + 3.0 + 25.0)
    }

    /// Where filter card `i` (with its foot line, as one part of the box) was painted.
    pub(super) fn filter_card_rect(&self, i: usize) -> Option<Rect> {
        self.filters.cards.iter().find(|c| c.row == i).map(|c| c.painted(c.rect))
    }
}

impl Page {
    /// Puts the focus on the form's row `id` where it is: a pointer press does not scroll
    /// the rows (the toolkit's focus scrolls its row into view, which suits the keyboard only).
    pub(super) fn focus_in_place(&mut self, id: u32) {
        let before = self.form.scroll();
        self.form.focus_row(id);
        let moved = self.form.scroll() - before;
        if moved != 0.0 {
            let body = self.form.body_rect();
            self.form.wheel(body.cx(), body.cy(), -moved);
        }
    }
}
