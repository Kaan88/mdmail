use super::{Act, Page};
use crate::ui::{icons, press::Press, states::mix, tokens};
use mdshared_ui::{
    controls::button,
    cursor::Cursor,
    gfx::{Face, Painter, Rect},
    keys::{KeyName, Mods},
    theme::Palette,
    toggle::{self, Toggle},
    tooltip::Over,
};

pub(super) const CODE: &str = "server.sieve.text";
pub(super) const NEW: &str = "server.rule.new";
const DETAILS: &str = "server.rule.details";
const GRIP: &str = "M5 4h.1M5 8h.1M5 12h.1M10 4h.1M10 8h.1M10 12h.1";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    New, Code, Close, Grip, Toggle, Up, Down, Edit, Delete, Above, ConfirmDelete, CancelDelete, Card,
}

impl Action {
    fn title(self) -> &'static str {
        match self {
            Self::New => "New filter",
            Self::Code => "Edit as code (Sieve)",
            Self::Close => "Close filter editor",
            Self::Grip => "Drag to reorder. Use Alt+Up or Alt+Down to move the focused filter.",
            Self::Toggle => "Enable or skip this filter",
            Self::Up => "Move up",
            Self::Down => "Move down",
            Self::Edit => "Edit (Alt+Enter)",
            Self::Delete => "Delete (Alt+Delete)",
            Self::Above => "Move above it",
            Self::ConfirmDelete => "Delete",
            Self::CancelDelete => "Cancel",
            Self::Card => "",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Hit {
    action: Action,
    row: usize,
}

struct Card {
    row: usize,
    number: usize,
    rect: Rect,
    surface: Rect,
}

struct DeleteQuestion {
    key: String,
    epoch: u64,
    state: String,
}

#[derive(Default)]
pub(super) struct FilterList {
    body: Rect,
    cards: Vec<Card>,
    hits: Vec<(Hit, Rect)>,
    press: Press<Hit>,
    pointer: Option<(f32, f32)>,
    drag: Option<(usize, f32)>,
    delete: Option<DeleteQuestion>,
}

impl FilterList {
    fn at(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.body.contains(x, y) { return None; }
        self.hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    fn press_target(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.body.contains(x, y) { return None; }
        self.at(x, y).or_else(|| self.cards.iter().find(|card| card.surface.contains(x, y))
            .map(|card| Hit { action: Action::Card, row: card.row }))
    }

    fn gap(&self, x: f32, y: f32) -> Option<(usize, f32)> {
        if !self.body.contains(x, y) { return None; }
        let first = self.cards.first()?;
        let last = self.cards.last()?;
        if x < first.rect.x || x > first.rect.right() || y < first.rect.y - 10.0 || y > last.rect.bottom() + 10.0 {
            return None;
        }
        for card in &self.cards {
            if y < card.rect.cy() { return Some((card.number, card.rect.y - 3.0)); }
        }
        Some((last.number + 1, last.rect.bottom() + 3.0))
    }

    pub(super) fn cancel(&mut self) -> bool {
        let held = self.press.cancel();
        self.drag.take().is_some() || held
    }

    pub(super) fn invalidate(&mut self) {
        self.cancel();
        self.cards.clear();
        self.hits.clear();
    }

    pub(super) fn confirming(&self, id: &str) -> bool {
        self.delete.as_ref().is_some_and(|question| question.key == format!("server.rule.delete:{id}"))
    }

    pub(super) fn dismiss_delete(&mut self) -> bool { self.delete.take().is_some() }
}

impl Page {
    pub(super) fn filter_editor_open(&self) -> bool {
        self.rows.iter().any(|r| r.key == "server.rule.heading")
    }

    fn filter_card_list(&self) -> bool {
        self.tab_id() == crate::settings::page::FILTERS && self.query.is_empty() && self.lines.is_none() && !self.in_list()
    }

    pub(super) fn filter_press(&mut self, x: f32, y: f32) -> Option<Act> {
        if !self.filter_card_list() || self.dropdown_open() { return None; }
        let hit = self.filters.press_target(x, y)?;
        self.kb = false;
        self.form.focus_row(hit.row as u32);
        self.filters.pointer = Some((x, y));
        if hit.action == Action::Grip {
            self.filters.drag = Some((hit.row, y));
        } else {
            self.filters.press.arm(Some(hit));
        }
        Some(Act::Redraw)
    }

    pub(super) fn filter_release(&mut self, x: f32, y: f32) -> Option<Act> {
        if let Some((row, start)) = self.filters.drag.take() {
            let drop = self.filters.gap(x, y).filter(|_| (start - y).abs() >= 4.0);
            let action = drop.and_then(|(gap, _)| {
                let rule = self.rows.get(row).filter(|r| r.kind == "rule")?;
                let from = rule.index as usize;
                (gap != from && gap != from + 1).then(|| Act::Button(format!("server.rule.drop:{gap}:{}", rule.key)))
            });
            return Some(action.unwrap_or(Act::Redraw));
        }
        self.filters.press.armed()?;
        let hit = self.filters.press_target(x, y);
        Some(self.filters.press.release(hit).map_or(Act::Redraw, |hit| self.filter_activate(hit)))
    }

    fn filter_activate(&mut self, hit: Hit) -> Act {
        let Some(row) = self.rows.get(hit.row) else { return Act::None };
        match hit.action {
            Action::Grip | Action::Card => Act::Redraw,
            Action::New => Act::Button(NEW.into()),
            Action::Code => self.open_lines(hit.row),
            Action::Close => { self.flush_deferred(); Act::Button("server.rule.close".into()) }
            Action::Toggle => Act::Server(format!("server.rule.toggle:{}", row.key), serde_json::json!(!row.on)),
            Action::Up => Act::Button(format!("server.rule.up:{}", row.key)),
            Action::Down => Act::Button(format!("server.rule.down:{}", row.key)),
            Action::Edit => Act::Button(format!("server.rule.edit:{}", row.key)),
            Action::Delete => {
                let key = format!("server.rule.delete:{}", row.key);
                if self.waits_for_key(&key) { return Act::Say(self.wait_text().into()); }
                let Some(cache) = self.srv.as_ref() else { return Act::None };
                if crate::server_settings::delete_prompt(&key, cache).is_none() { return Act::None; }
                let st = cache.lock().unwrap_or_else(|e| e.into_inner());
                let question = crate::server_settings::rule_delete_state(&key, &st)
                    .map(|state| DeleteQuestion { key, epoch: st.sec.epoch, state });
                drop(st);
                self.filters.delete = question;
                self.load();
                Act::Redraw
            }
            Action::Above => Act::Button(format!("server.rule.above:{}", row.key)),
            Action::CancelDelete => {
                self.filters.dismiss_delete();
                self.load();
                Act::Redraw
            }
            Action::ConfirmDelete => {
                if !self.filters.confirming(&row.key) { return Act::None; }
                let question = self.filters.delete.take().unwrap();
                self.load();
                Act::FilterDelete { key: question.key, epoch: question.epoch, state: question.state }
            }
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
        if *key == KeyName::Escape && self.filters.dismiss_delete() {
            self.load();
            return Some(Act::Redraw);
        }
        if mods.ctrl && mods.shift && !mods.alt && matches!(key, KeyName::Char('e' | 'E')) {
            let row = self.rows.iter().position(|r| r.key == CODE)?;
            return Some(if repeat { Act::None } else { self.open_lines(row) });
        }
        if !mods.alt || mods.ctrl || mods.shift { return None; }
        let row = self.form.focus_id().and_then(|id| self.form_row_index(id))?;
        if self.rows[row].kind != "rule" { return None; }
        let action = match key {
            KeyName::Up => Action::Up,
            KeyName::Down => Action::Down,
            KeyName::Enter => Action::Edit,
            KeyName::Delete if self.filters.confirming(&self.rows[row].key) => Action::ConfirmDelete,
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
            && self.filters.cards.iter().any(|card| card.rect.contains(pt.0, pt.1));
        self.filters.drag.is_some() || was.is_some_and(|(x, y)| self.filters.at(x, y).is_some() || hover((x, y)))
            || self.filters.at(x, y).is_some() || hover((x, y))
    }

    pub(in crate::ui) fn filter_cursor(&self, x: f32, y: f32) -> Option<Cursor> {
        if !self.filter_card_list() { return None; }
        if self.filters.drag.is_some() { return Some(Cursor::Grabbing); }
        self.filters.at(x, y).map(|hit| if hit.action == Action::Grip { Cursor::Grab } else { Cursor::Hand })
    }

    pub(in crate::ui) fn filter_tip(&self, x: f32, y: f32) -> Option<Over<String>> {
        if !self.filter_card_list() || self.filters.drag.is_some() { return None; }
        let hit = self.filters.at(x, y)?;
        let anchor = self.filters.hits.iter().find(|(h, _)| *h == hit)?.1;
        Some(Over { key: format!("filter-{}-{}", hit.row, hit.action as u8), text: hit.action.title().into(), anchor })
    }

    pub(super) fn draw_filters(&mut self, p: &mut Painter, pal: &Palette, text: f32, small: f32) {
        self.filters.cards.clear();
        self.filters.hits.clear();
        if !self.filter_card_list() { return; }
        let body = self.form.body_rect();
        self.filters.body = body;
        let clip = p.clip(body);
        if let Some(i) = self.rows.iter().position(|r| r.key == "server.rule.heading") {
            if let Some(r) = self.row_rect_of(i) {
                let rect = Rect::new(r.right() - 32.0, r.y, 28.0, 23.0);
                let hit = Hit { action: Action::Close, row: i };
                if self.filters.pointer.is_some_and(|(x, y)| rect.contains(x, y)) { p.rbox(rect, tokens::RADIUS, pal.hover); }
                p.icon(icons::CROSS, 14.0, rect.cx(), rect.cy(), pal.muted);
                self.filters.hits.push((hit, rect));
            }
            p.restore(clip);
            return;
        }
        let code = self.rows.iter().position(|r| r.key == CODE);
        let new = self.rows.iter().position(|r| r.key == NEW);
        let toolbar = new.or_else(|| self.rows.iter().position(|r| r.key == "server.rule.toolbar"));
        let count = self.rows.iter().filter(|r| r.kind == "rule").count();
        if let Some(bar) = toolbar.and_then(|i| self.row_rect_of(i)) {
            p.fill(bar, pal.page);
            let new_w = if new.is_some() { (p.measure(Face::Semibold, text, "New filter") + 36.0).min(bar.w * 0.33) } else { 0.0 };
            let code_w = if code.is_some() { (p.measure(Face::Ui, text, "Edit as code (Sieve)") + 24.0).min(bar.w * 0.48) } else { 0.0 };
            let buttons = [(new, Action::New, new_w), (code, Action::Code, code_w)];
            let mut right = bar.right() - 4.0;
            for (row, action, width) in buttons {
                let Some(row) = row else { continue };
                let rect = Rect::new(right - width, bar.cy() - 14.0, width, 28.0);
                let hit = Hit { action, row };
                let hovered = self.filters.pointer.is_some_and(|(x, y)| rect.contains(x, y));
                let kind = if action == Action::New { button::Kind::Primary } else { button::Kind::Secondary };
                button::draw(p, pal, rect, action.title(), kind, button::Look { hovered, pressed: self.filters.press.is(&hit), ..Default::default() });
                if self.kb && self.form.focus_id() == Some(row as u32) { mdshared_ui::focus::draw_ring(p, pal, rect, 5.0); }
                self.filters.hits.push((hit, rect));
                right = rect.x - 6.0;
            }
            let title = if new.is_some() { format!("Your filters  {count}") } else { "Your filters".into() };
            p.text(Face::Semibold, text + 1.0, bar.x + 3.0, bar.cy(), &title, pal.text, (right - bar.x - 8.0).max(0.0));
        }
        if let Some(row) = self.rows.iter().position(|r| r.key == DETAILS) {
            if let Some(rect) = self.row_rect_of(row) {
                let toggle = self.form_index(row).map(|i| self.form.control_rect(i)).unwrap_or_default();
                let x = rect.x + (rect.w * 0.59);
                p.text(Face::Ui, small, x, rect.cy(), "Drag to change the order", pal.muted, (toggle.x - x - 8.0).max(0.0));
            }
        }
        for (i, rule) in self.rows.iter().enumerate().filter(|(_, r)| r.kind == "rule") {
            let Some(head) = self.row_rect_of(i) else { continue };
            let details = !rule.options.is_empty();
            let warn = !rule.text.is_empty();
            let confirming = self.filters.confirming(&rule.key);
            let warning_row = i + usize::from(details) + usize::from(warn);
            let tail = self.row_rect_of(warning_row + usize::from(confirming)).unwrap_or(head);
            let rect = Rect::new(head.x + 1.0, head.y + 3.0, (head.w - 2.0).max(0.0), tail.bottom() - head.y - 6.0);
            let number = rule.index as usize;
            let surface = Rect::new(head.x, head.y, head.w, tail.bottom() - head.y);
            self.filters.cards.push(Card { row: i, number, rect, surface });
            if rect.bottom() < body.y || rect.y > body.bottom() { continue; }
            let hovered = self.filters.pointer.is_some_and(|(x, y)| body.contains(x, y) && rect.contains(x, y));
            let focused = self.kb && !self.find_focus && self.form.focus_id() == Some(i as u32);
            let grabbed = self.filters.drag.is_some_and(|(row, _)| row == i);
            let line = if focused { pal.accent } else if hovered { pal.popup_line } else { pal.line };
            let ink = if rule.on && !grabbed { pal.text } else { pal.muted };
            p.fill(surface, pal.page);
            p.frame(rect, tokens::RADIUS_CARD, pal.page, line);

            let cy = head.cy();
            let grip = Rect::new(rect.x + 6.0, cy - 12.0, 22.0, 24.0);
            p.icon(GRIP, 15.0, grip.cx(), cy, pal.muted);
            let switch = Rect::new(grip.right() + 3.0, cy - 10.0, 36.0, 20.0);
            toggle::draw_toggle(p, pal, switch, &Toggle::new(rule.on), toggle::Look::default());
            self.filters.hits.push((Hit { action: Action::Grip, row: i }, grip));
            self.filters.hits.push((Hit { action: Action::Toggle, row: i }, switch));
            let nx = switch.right() + 10.0;
            let name_x = nx + 25.0;
            let mut right = rect.right() - 8.0;
            if (hovered || focused) && !grabbed {
                let actions = [(Action::Delete, icons::DELETE, true), (Action::Edit, icons::EDIT, true),
                    (Action::Down, icons::DOWN, number + 1 < count), (Action::Up, icons::UP, number > 0)];
                for (action, icon, enabled) in actions {
                    let r = Rect::new(right - 25.0, cy - 12.0, 25.0, 24.0);
                    let hot = self.filters.pointer.is_some_and(|(x, y)| r.contains(x, y));
                    if hot && enabled { p.rbox(r, tokens::RADIUS, pal.hover); }
                    p.icon(icon, 14.0, r.cx(), r.cy(), if enabled { pal.text } else { mix(pal.muted, pal.page, 0.55) });
                    if enabled { self.filters.hits.push((Hit { action, row: i }, r)); }
                    right = r.x - 1.0;
                }
            }
            p.text(Face::Ui, small, nx, cy, &(number + 1).to_string(), pal.muted, 23.0);
            p.text(Face::Semibold, text, name_x, cy, &rule.label, ink, (right - name_x - 4.0).max(0.0));
            if details {
                if let Some(divider) = rule.options.iter().position(String::is_empty) {
                    let (conditions, actions) = (&rule.options[..divider], &rule.options[divider + 1..]);
                    let left = (nx - 1.0).min(rect.x + rect.w * 0.23);
                    pill_line(p, pal, "If", conditions, left, rect.right() - 10.0, head.bottom() + 7.0, small, ink);
                    pill_line(p, pal, "Then", actions, left, rect.right() - 10.0, head.bottom() + 29.0, small, ink);
                }
            }
            if warn {
                let warning = self.row_rect_of(warning_row).unwrap_or(head);
                let top = if details { head.bottom() + 42.0 } else { head.bottom() + 2.0 };
                let note = Rect::new(rect.x + 10.0, top, (rect.w - 20.0).max(0.0), (warning.bottom() - top - 8.0).clamp(18.0, 24.0));
                p.frame(note, tokens::RADIUS, pal.warn_bg, mix(pal.warn, pal.warn_bg, 0.52));
                p.icon(icons::WARN, 14.0, note.x + 12.0, note.cy(), pal.warn);
                let text = Action::Above.title();
                let w = (p.measure(Face::Semibold, small, text) + 12.0).min(note.w * 0.5);
                let fix = Rect::new(note.right() - w, note.y, w, note.h);
                p.text(Face::Ui, small, note.x + 23.0, note.cy(), &rule.text, pal.warn, (fix.x - note.x - 29.0).max(0.0));
                p.text(Face::Semibold, small, fix.x + 4.0, note.cy(), text, pal.accent, (fix.w - 8.0).max(0.0));
                self.filters.hits.push((Hit { action: Action::Above, row: i }, fix));
            }
            if confirming {
                let mut right = rect.right() - 10.0;
                let cy = tail.cy().min(rect.bottom() - 16.0);
                for (action, kind) in [(Action::ConfirmDelete, button::Kind::Destructive), (Action::CancelDelete, button::Kind::Secondary)] {
                    let w = (p.measure(Face::Ui, small, action.title()) + 24.0).max(60.0);
                    let r = Rect::new(right - w, cy - 13.0, w, 26.0);
                    let hit = Hit { action, row: i };
                    let hovered = self.filters.pointer.is_some_and(|(x, y)| r.contains(x, y));
                    button::draw(p, pal, r, action.title(), kind, button::Look { hovered, pressed: self.filters.press.is(&hit), ..Default::default() });
                    self.filters.hits.push((hit, r));
                    right = r.x - 6.0;
                }
                let title = format!("Delete “{}”? It will stop acting on incoming mail.", rule.label);
                p.text(Face::Ui, small, rect.x + 12.0, cy, &title, pal.text, (right - rect.x - 16.0).max(0.0));
            }
        }
        if let (Some((row, start)), Some((x, y))) = (self.filters.drag, self.filters.pointer) {
            if let Some((gap, line)) = self.filters.gap(x, y).filter(|_| (y - start).abs() >= 4.0) {
                if let Some(card) = self.filters.cards.iter().find(|c| c.row == row && c.number != gap && c.number + 1 != gap) {
                    p.rbox(Rect::new(card.rect.x, line - 1.0, card.rect.w, 3.0), 1.5, pal.accent);
                }
            }
        }
        p.restore(clip);
    }
}

#[allow(clippy::too_many_arguments)]
fn pill_line(p: &mut Painter, pal: &Palette, label: &str, pills: &[String], left: f32, right: f32, cy: f32, size: f32, ink: mdshared_ui::gfx::Rgb) {
    p.text(Face::Ui, size, left, cy, label, pal.muted, 34.0);
    let mut x = left + 36.0;
    for (i, pill) in pills.iter().enumerate() {
        let join = matches!(pill.as_str(), "and" | "or");
        let pad = if join { 3.0 } else { 7.0 };
        let measured = p.measure(Face::Ui, size, pill) + pad * 2.0;
        let space = (right - x - if i + 1 < pills.len() { 31.0 } else { 0.0 }).max(0.0);
        if space < 30.0 {
            let remaining = pills[i..].iter().filter(|p| !matches!(p.as_str(), "and" | "or")).count();
            if remaining > 0 { p.text(Face::Ui, size, x, cy, &format!("+{remaining}"), pal.muted, (right - x).max(0.0)); }
            break;
        }
        let w = measured.min(space);
        if !join {
            let (fill, edge) = if pill == crate::filters_x::STOP_PILL { (pal.warn_bg, mix(pal.warn, pal.warn_bg, 0.50)) }
                else if label == "Then" { (mix(pal.accent, pal.page, 0.09), mix(pal.accent, pal.line, 0.24)) }
                else { (pal.field, pal.line) };
            p.frame(Rect::new(x, cy - 9.0, w, 18.0), 9.0, fill, edge);
        }
        let color = if pill == crate::filters_x::STOP_PILL { pal.warn } else { ink };
        p.text(Face::Ui, size, x + pad, cy, pill, color, w - 2.0 * pad);
        x += w + 4.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_settings::{self, Shared};
    use mdshared_ui::{anim::Animator, gfx::Gfx};
    use mdshared_ui::settings::Value as FormValue;
    use serde_json::json;

    fn draw(page: &mut Page) {
        let mut bitmap = mdshared_text::Bitmap::new(1000, 960);
        let mut gfx = Gfx::new();
        page.draw_page(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &mdshared_ui::theme::LIGHT,
            Rect::new(0.0, 0.0, 1000.0, 960.0), &crate::ui::metrics::Metrics::DEFAULT, false, &mut Animator::default());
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
        let mut gfx = mdshared_ui::gfx::Gfx::new();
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

    #[test]
    fn click_between_card_actions_does_not_toggle_the_hidden_switch() {
        let shared = Shared::default();
        {
            let mut cache = shared.lock().unwrap();
            cache.demo = true;
            cache.rules = crate::rule_settings::demo_rules();
        }
        let mut page = page_with_cache(&shared);
        let (i, card) = {
            let card = &page.filters.cards[0];
            (card.row, card.rect)
        };
        page.pointer_move(card.cx(), card.y + 10.0);
        draw(&mut page);
        let old_switch = page.control_rect_of(i, None).unwrap();
        let action_rect = |action| page.filters.hits.iter().find(|(h, _)| h.row == i && h.action == action).unwrap().1;
        let gutter = (action_rect(Action::Edit).right() + action_rect(Action::Delete).x) / 2.0;
        let y = old_switch.cy();
        assert!(old_switch.contains(gutter, y), "the hidden switch occupies the gutter");
        assert!(page.filters.at(gutter, y).is_none());
        assert_eq!(page.press(gutter, y, Mods::default(), 1), Act::Redraw);
        assert_eq!(page.release(gutter, y), Act::Redraw);
        assert!(matches!(page.form.value(i as u32), Some(FormValue::Bool(true))));
        assert_eq!(page.key(&KeyName::Space, Mods::default(), None),
            Act::Server("server.rule.toggle:reviews".into(), json!(false)));
    }

    #[test]
    fn card_drag_arrows_keyboard_and_shadow_fix_reorder_the_same_list() {
        let mut page = Page::new(false, crate::settings::Account::default());
        let shared = Shared::default();
        {
            let mut cache = shared.lock().unwrap();
            cache.demo = true;
            cache.rules = crate::rule_settings::demo_rules();
        }
        page.srv = Some(shared.clone());
        page.server_ready = true;
        assert!(page.open_id(crate::settings::page::FILTERS));
        draw(&mut page);

        let rect_of = |page: &Page, id: &str, action: Action| {
            page.filters.hits.iter().find(|(h, _)| page.rows[h.row].key == id && h.action == action).unwrap().1
        };
        let grip = rect_of(&page, "family", Action::Grip);
        let first = page.filters.cards[0].rect;
        page.press(grip.cx(), grip.cy(), Mods::default(), 1);
        page.pointer_move(grip.cx(), first.y + 4.0);
        let action = page.release(grip.cx(), first.y + 4.0);
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[0]["id"], "family");

        draw(&mut page);
        let grip = rect_of(&page, "family", Action::Grip);
        page.pointer_move(grip.cx(), grip.cy());
        draw(&mut page);
        let arrow = rect_of(&page, "family", Action::Down);
        page.press(arrow.cx(), arrow.cy(), Mods::default(), 1);
        let action = page.release(arrow.cx(), arrow.cy());
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[1]["id"], "family");

        draw(&mut page);
        let fix = rect_of(&page, "disk", Action::Above);
        page.press(fix.cx(), fix.cy(), Mods::default(), 1);
        let action = page.release(fix.cx(), fix.cy());
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[2]["id"], "disk");

        draw(&mut page);
        let row = page.rows.iter().position(|r| r.key == "disk").unwrap();
        assert!(page.form.focus_row(row as u32));
        let action = page.key(&KeyName::Up, Mods { alt: true, ..Default::default() }, None);
        run(&mut page, &shared, action);
        assert_eq!(shared.lock().unwrap().rules[1]["id"], "disk");
    }
}
