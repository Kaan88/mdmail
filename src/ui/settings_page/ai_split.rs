//! The wide AI page's tab strip and connection list. The details use the Settings form.
use super::{ai, Act, Page, SetHit};
use crate::ui::kit::scroll::{Extent, Scroll};
use crate::ui::{kit, metrics::Metrics, tokens as tk};
use mdshared_ui::controls::button;
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::settings::Outcome;
use mdshared_ui::theme::Palette;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Hit { Tab(usize), Connection(usize), Add }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Focus { #[default] Start, Tabs, List, Add, Form }

pub(super) struct Split {
    pub(super) wide: bool,
    pub(super) focus: Focus,
    hits: Vec<(Hit, Rect)>,
    hover: Option<Hit>,
    list: Rect,
    /// The Connections card: the list's viewport and Add connection, inside its outline.
    pub(super) card: Rect,
    /// Where the Connections heading was painted (its line).
    pub(super) heading: Rect,
    list_content: f32,
    scroll: f32,
    bar: Scroll,
    reveal: bool,
}

const LIST_SCROLL_TIMER: &str = "mdmail.settings.ai-list-scroll";
/// The tab strip: each tab's height, side padding and the room between tabs, and the room
/// between the strip and the tab's sections (the mockup's `.r3-tab` and `.rd-col` gap).
const TAB_H: f32 = 38.0;
const TAB_PAD_X: f32 = 14.0;
const TAB_GAP_X: f32 = 3.0;
const TAB_GAP: f32 = 20.0;
/// The connections card: a connection's row, its side padding, and the room above and below
/// Add connection.
const ROW_H: f32 = 56.0;
const ROW_PAD_X: f32 = mdshared_ui::settings::INLINE_ROW_PAD_X;
const ADD_PAD_Y: f32 = 10.0;
/// The inline form's heading and description lines, so this section matches the details'.
const HEADING_LINE: f32 = 19.0;
const DESCRIPTION_LINE: f32 = 18.0;

impl Default for Split {
    fn default() -> Self {
        Self { wide: false, focus: Focus::Start, hits: vec![], hover: None, list: Rect::default(), card: Rect::default(), heading: Rect::default(),
            list_content: 0.0, scroll: 0.0, bar: Scroll::new(LIST_SCROLL_TIMER), reveal: false }
    }
}

impl Split {
    pub(super) fn at(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.wide { return None; }
        self.hits.iter().find(|(_, r)| r.contains(x, y)).map(|(hit, _)| *hit)
    }

    pub(super) fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let hover = self.at(x, y);
        std::mem::replace(&mut self.hover, hover) != hover
    }

    pub(super) fn clear_rects(&mut self) {
        self.hits.clear();
        self.list = Rect::default();
        self.heading = Rect::default();
        self.card = Rect::default();
        self.list_content = 0.0;
    }

    pub(super) fn reveal_selected(&mut self) { self.reveal = true; }

    pub(super) fn wheel(&mut self, x: f32, y: f32, dy: f32) -> Option<bool> {
        if !self.wide || !self.list.contains(x, y) { return None; }
        let offset = (self.scroll + dy).clamp(0.0, self.max_scroll()).round();
        Some(std::mem::replace(&mut self.scroll, offset) != offset)
    }

    fn max_scroll(&self) -> f32 { (self.list_content - self.list.h).max(0.0) }

    fn extent(&self) -> Extent {
        Extent { area: self.list, content: self.list_content.into(), view: self.list.h.into(), offset: self.scroll.into() }
    }
}

fn fits(single: bool, width: f32, scale: f32) -> bool {
    !single && width >= (tk::AI_CONNECTION_LIST_W + tk::AI_CONNECTION_DETAILS_MIN_W) * scale.max(1.0) + tk::AI_PANE_GAP
}

fn panes(body: Rect, scale: f32) -> (Rect, Rect) {
    let list = Rect::new(body.x, body.y, tk::AI_CONNECTION_LIST_W * scale.max(1.0), body.h);
    let x = list.right() + tk::AI_PANE_GAP;
    (list, Rect::new(x, body.y, (body.right() - x).min(super::COLUMN_W), body.h))
}

impl Page {
    pub(super) fn layout_ai_split(&mut self, width: f32, scale: f32) {
        let wide = self.tab_id() == crate::settings::page::AI && self.query.is_empty() && fits(self.single, width, scale);
        if self.ai_split.wide == wide { return; }
        let old_focus = self.ai_split.focus;
        let focused_row = self.form.focus_id().and_then(|id| self.form_row_index(id)).and_then(|i| self.rows.get(i));
        self.ai_split.focus = if wide {
            match focused_row {
                Some(row) if Self::in_ai_details_form(row) => Focus::Form,
                Some(row) if self.kb && row.key == ai::TAB => Focus::Tabs,
                Some(row) if self.kb && row.key == ai::ADD => Focus::Add,
                Some(row) if self.kb && row.key.starts_with(ai::SELECT) => Focus::List,
                _ => Focus::Start,
            }
        } else { Focus::Start };
        self.ai_split.wide = wide;
        self.ai_split.reveal = true;
        self.reflow_form();
        if !wide {
            let row = self.rows.iter().position(|row| match old_focus {
                Focus::Tabs => row.key == ai::TAB,
                Focus::Add => row.key == ai::ADD,
                Focus::List => row.key.strip_prefix(ai::SELECT).is_some_and(|id| self.ai_view.selected.as_deref() == Some(id)),
                _ => false,
            });
            if let Some(i) = row { self.form.focus_row(self.control_id(i)); }
        }
    }

    pub(super) fn in_ai_details_form(row: &crate::ui_types::SettingRow) -> bool {
        !matches!(row.key.as_str(), ai::TAB | ai::ADD | ai::LIST_HEADING) && !row.key.starts_with(ai::SELECT)
    }

    pub(in crate::ui) fn ai_form_has_focus(&self) -> bool {
        !self.ai_split.wide || self.ai_split.focus == Focus::Form
    }

    fn ai_selected_index(&self) -> Option<usize> {
        let form = self.ai_form.as_ref()?;
        let selected = self.ai_view.selected(form)?;
        form.connections.iter().position(|c| c.id == selected.id)
    }

    fn ai_select_at(&mut self, index: usize) {
        let Some(id) = self.ai_form.as_ref().and_then(|f| f.connections.get(index)).map(|c| c.id.clone()) else { return };
        self.select_ai_connection(&format!("{}{id}", ai::SELECT), false);
        self.ai_split.reveal = true;
    }

    pub(super) fn ai_split_activate(&mut self, hit: Hit) -> Act {
        self.flush_deferred();
        match hit {
            Hit::Tab(index) => {
                self.ai_split.focus = Focus::Tabs;
                if let Some(i) = self.rows.iter().position(|r| r.key == ai::TAB) {
                    self.apply(self.control_id(i), mdshared_ui::settings::Value::Choice(index));
                }
            }
            Hit::Connection(index) => {
                self.ai_split.focus = Focus::List;
                self.ai_select_at(index);
            }
            Hit::Add => { self.ai_split.focus = Focus::Add; return Act::Button(ai::ADD.into()); }
        }
        Act::Redraw
    }

    pub(super) fn focus_first_ai_detail(&mut self) {
        self.ai_split.focus = Focus::Form;
        // A key event enables the toolkit's focus ring. Set the desired row afterwards so
        // its Tab implementation cannot step past Name when the ring is already visible.
        self.form.key(&KeyName::Tab, Mods::default(), None);
        if let Some(connection) = self.ai_form.as_ref().and_then(|form| self.ai_view.selected(form)) {
            if let Some(id) = self.row_by_key(crate::settings::page::AI, &ai::conn_key(&connection.id, "name")) {
                if self.form.focus_row(self.control_id(id)) { return; }
            }
        }
        let first = self.form.rows().iter().filter_map(mdshared_ui::settings::Row::id).collect::<Vec<_>>();
        first.into_iter().any(|id| self.form.focus_row(id));
    }

    pub(in crate::ui) fn ai_list_scroll_event(&mut self, cx: &mut Cx<'_, crate::ui::Msg>, event: &Event) -> bool {
        let ext = self.ai_split.extent();
        let enabled = self.ai_split.wide && !self.dropdown_open() && ext.bar().is_some();
        let escape = self.ai_split.bar.holding() && matches!(event, Event::Key(k) if k.name == Some(KeyName::Escape));
        if !enabled || escape { self.ai_split.bar.cancel(); }
        let ext = if enabled { ext } else { Extent { content: 0.0, ..ext } };
        let outcome = self.ai_split.bar.event(cx, ext, event, ext.area);
        if let Some(offset) = outcome.offset { self.ai_split.scroll = offset as f32; }
        if escape || (outcome.taken && self.ai_split.hover.take().is_some()) { cx.request_redraw(ext.area); }
        outcome.taken || escape
    }

    pub(in crate::ui) fn ai_list_scroll_timer(&mut self, cx: &mut Cx<'_, crate::ui::Msg>, name: &str) -> bool {
        if name != LIST_SCROLL_TIMER { return false; }
        let ext = self.ai_split.extent();
        if !self.ai_split.wide || self.dropdown_open() { self.ai_split.bar.cancel(); }
        let outcome = self.ai_split.bar.timer(cx, ext, name, ext.area);
        if let Some(offset) = outcome.offset { self.ai_split.scroll = offset as f32; }
        true
    }

    pub(super) fn ai_split_key(&mut self, key: &KeyName, mods: Mods, repeat: bool) -> Option<Act> {
        if !self.ai_split.wide || self.dropdown_open() || self.ai_split.focus == Focus::Form {
            return None;
        }
        if mods.ctrl || mods.alt || mods.control { return Some(Act::Unused); }
        let connections = self.ai_view.tab == ai::Tab::Connections;
        let selected = self.ai_selected_index();
        let focus = self.ai_split.focus;
        match (key, focus, mods.shift) {
            (KeyName::Tab, Focus::Start, false) => self.ai_split.focus = Focus::Tabs,
            (KeyName::Tab, Focus::Tabs, true) => { self.ai_split.focus = Focus::Start; return Some(Act::Unused); }
            (KeyName::Tab, Focus::Tabs, false) if connections => self.ai_split.focus = if selected.is_some() { Focus::List } else { Focus::Add },
            (KeyName::Tab, Focus::Tabs | Focus::Add, false) => self.focus_first_ai_detail(),
            (KeyName::Tab, Focus::List, false) => self.ai_split.focus = Focus::Add,
            (KeyName::Tab, Focus::List, true) => self.ai_split.focus = Focus::Tabs,
            (KeyName::Tab, Focus::Add, true) => self.ai_split.focus = if selected.is_some() { Focus::List } else { Focus::Tabs },
            (KeyName::Left | KeyName::Right, Focus::Tabs, false) => {
                let len = ai::TABS.len();
                let current = ai::TABS.iter().position(|(tab, _)| *tab == self.ai_view.tab).unwrap_or(0);
                let step = if *key == KeyName::Left { len - 1 } else { 1 };
                return Some(self.ai_split_activate(Hit::Tab((current + step) % len)));
            }
            (KeyName::Up | KeyName::Down, Focus::List, false) => {
                if let Some(i) = selected {
                    let count = self.ai_form.as_ref().map_or(0, |f| f.connections.len());
                    let next = if *key == KeyName::Up { i.saturating_sub(1) } else { (i + 1).min(count - 1) };
                    if next != i { self.ai_select_at(next); }
                }
            }
            (KeyName::Enter | KeyName::Space, Focus::List, false) if !repeat => self.focus_first_ai_detail(),
            (KeyName::Enter | KeyName::Space, Focus::Add, false) if !repeat => return Some(self.ai_split_activate(Hit::Add)),
            _ => return Some(Act::Unused),
        }
        self.ai_split.reveal |= self.ai_split.focus == Focus::List;
        Some(Act::Redraw)
    }

    pub(super) fn ai_split_tab_boundary(&mut self, outcome: &Outcome, key: &KeyName, mods: Mods) -> bool {
        if !self.ai_split.wide || *outcome != Outcome::Unused || *key != KeyName::Tab { return false; }
        self.ai_split.focus = if !mods.shift { Focus::Start }
            else if self.ai_view.tab == ai::Tab::Connections { Focus::Add } else { Focus::Tabs };
        if let Some((_, r)) = self.ai_split.hits.first() {
            // An off-form press clears the toolkit's visible focus ring without editing a row.
            self.form.press(r.cx(), r.cy(), Mods::default(), 1);
        }
        self.flush_deferred();
        mods.shift
    }

    pub(super) fn draw_ai_split(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics, focused: bool) -> Rect {
        // Round 3 (`docs/mockups/rd-settings-ai-assistant.html`, `.r3-ai-tabs`): text tabs on a
        // hairline that spans the column, the chosen one in the text colour over an accent bar.
        let strip = Rect::new(body.x, body.y, body.w, TAB_H * m.text_scale.max(1.0));
        let top = strip.bottom() + TAB_GAP;
        let below = Rect::new(body.x, top, body.w, (body.bottom() - top).max(0.0));
        let connections = self.ai_view.tab == ai::Tab::Connections;
        let (list, details) = panes(below, m.text_scale);
        let right = if connections { details.right() } else { body.right() } - super::SCROLLBAR_LANE;
        p.fill(Rect::new(strip.x, strip.bottom() - 1.0, (right - strip.x).max(0.0), 1.0), pal.line);
        let mut x = strip.x;
        for (i, (tab, label)) in ai::TABS.iter().enumerate() {
            let w = p.measure(Face::Semibold, m.text, label).ceil() + 2.0 * TAB_PAD_X;
            let r = Rect::new(x, strip.y, w, strip.h);
            let selected = *tab == self.ai_view.tab;
            let hit = Hit::Tab(i);
            self.ai_split.hits.push((hit, r));
            let ix = kit::Ix::of(self.ai_split.hover == Some(hit), self.press.is(&SetHit::AiSplit(hit)));
            kit::row_fill(p, pal, kit::key(("ai-settings", hit)), Rect::new(r.x, r.y + 2.0, r.w, r.h - 6.0), false, ix);
            p.text_center(Face::Semibold, m.text, Rect::new(r.x, r.y, r.w, r.h - 2.0), label, if selected { pal.text } else { pal.muted });
            if selected { p.fill(Rect::new(r.x, r.bottom() - 2.0, r.w, 2.0), pal.accent); }
            if selected && focused && self.ai_split.focus == Focus::Tabs {
                mdshared_ui::focus::draw_ring(p, pal, Rect::new(r.x, r.y + 2.0, r.w, r.h - 4.0), m.radius);
            }
            x = r.right() + TAB_GAP_X;
        }
        if !connections { return below; }
        self.draw_connection_list(p, pal, list, m, focused);
        details
    }

    /// The Connections section: its heading and note above one outlined card that holds the
    /// connections (a hairline between them) and the Add connection button.
    fn draw_connection_list(&mut self, p: &mut Painter, pal: &Palette, area: Rect, m: &Metrics, focused: bool) {
        let Some(form) = self.ai_form.as_ref() else { return };
        let selected = self.ai_selected_index();
        let default = form.default_conn().map(|c| c.id.as_str());
        let scale = m.text_scale.max(1.0);
        // the pages' one heading (its icon, 14 px semibold on a 19 px line), its note 12 px muted under it
        let heading = crate::ui_types::SettingRow { kind: "section".into(), key: ai::LIST_HEADING.into(), label: "Connections".into(), ..Default::default() };
        let icon = self.spec().section_icon(&heading);
        super::registry::paint_heading(p, pal, Rect::new(area.x, area.y, area.w, HEADING_LINE), icon, &heading.label, pal.text, false);
        self.ai_split.heading = Rect::new(area.x, area.y, area.w, HEADING_LINE);
        let note_h = p.paragraph_height(Face::Ui, tk::TEXT_SMALL, area.w, ai::LIST_NOTE).max(DESCRIPTION_LINE);
        p.paragraph(Face::Ui, tk::TEXT_SMALL, area.x, area.y + HEADING_LINE + (DESCRIPTION_LINE - 15.0).max(0.0) / 2.0, area.w, ai::LIST_NOTE, pal.muted);
        let card_y = area.y + HEADING_LINE + note_h + mdshared_ui::settings::INLINE_HEADING_GAP;
        let row_h = ROW_H * scale;
        // the pages' one inline button height (`registry::metrics`)
        let add_h = super::registry::metrics::INLINE_BUTTON_H + 2.0 * ADD_PAD_Y;
        let full = form.connections.len() as f32 * row_h;
        let room = (area.bottom() - card_y - add_h - 2.0).max(0.0);
        let height = full.min(room);
        let card = Rect::new(area.x, card_y, area.w, height + add_h + 2.0);
        super::draw_card_box(p, card, super::card_fill(pal), pal.line);
        self.ai_split.card = card;
        self.ai_split.list = Rect::new(card.x + 1.0, card.y + 1.0, card.w - 2.0, height);
        self.ai_split.list_content = full;
        if std::mem::take(&mut self.ai_split.reveal) {
            if let Some(i) = selected {
                let y = i as f32 * row_h;
                self.ai_split.scroll = (y + row_h - height).max(self.ai_split.scroll).min(y);
            }
        }
        self.ai_split.scroll = self.ai_split.scroll.clamp(0.0, self.ai_split.max_scroll());
        let ext = self.ai_split.extent();
        let view = self.ai_split.list;
        let row_right = ext.bar().map_or(view.right(), |(track, _)| track.x);
        // The list's viewport clips both the drawing and the clickable part of each row.
        let clip = p.clip(view);
        for (i, c) in form.connections.iter().enumerate() {
            let r = Rect::new(view.x, view.y + i as f32 * row_h - self.ai_split.scroll, row_right - view.x, row_h);
            let y = r.y.max(view.y);
            let h = r.bottom().min(view.bottom()) - y;
            if h <= 0.0 { continue; }
            let hit = Hit::Connection(i);
            let is_selected = selected == Some(i);
            let shown = Rect::new(r.x, y, r.w, h);
            self.ai_split.hits.push((hit, shown));
            let pressed = self.press.is(&SetHit::AiSplit(hit));
            let fill = if is_selected { Some(pal.on) } else if pressed && self.ai_split.hover == Some(hit) { Some(pal.press) }
                else if self.ai_split.hover == Some(hit) { Some(pal.hover) } else { None };
            if let Some(fill) = fill { fill_under_corner(p, shown, r.y <= view.y + 0.5, fill); }
            if is_selected { p.fill(Rect::new(r.x, y, 3.0, h), pal.accent); }
            if i + 1 < form.connections.len() { p.fill(Rect::new(view.x, r.bottom() - 1.0, view.w, 1.0), pal.line); }
            let star = default == Some(c.id.as_str());
            let tx = r.x + ROW_PAD_X;
            let tw = (r.w - 2.0 * ROW_PAD_X).max(1.0);
            let line = m.text * 0.68;
            let star_w = if star { p.measure(Face::Ui, m.text, "★").ceil() + 8.0 } else { 0.0 };
            p.text(Face::Semibold, m.text, tx, r.cy() - line, c.label(), pal.text, tw - star_w);
            p.text(Face::Ui, m.text_small, tx, r.cy() + line, &ai::connection_caption(c), pal.muted, tw);
            if star { p.text(Face::Ui, m.text, tx + tw - star_w + 8.0, r.cy() - line, "★", pal.accent, star_w); }
            if is_selected && focused && self.ai_split.focus == Focus::List {
                mdshared_ui::focus::draw_ring(p, pal, shown.inset(2.0), m.radius);
            }
        }
        p.restore(clip);
        self.ai_split.bar.draw(p, pal, ext, false);
        let line_y = view.bottom();
        if !form.connections.is_empty() { p.fill(Rect::new(view.x, line_y - 1.0, view.w, 1.0), pal.line); }
        let label = "Add connection";
        let w = button::width(p, label, button::Kind::Secondary).min((card.w - 2.0 * ROW_PAD_X).max(0.0));
        let add = Rect::new(card.x + ROW_PAD_X, line_y + ADD_PAD_Y, w, super::registry::metrics::INLINE_BUTTON_H);
        if add.bottom() <= area.bottom() {
            let hit = Hit::Add;
            self.ai_split.hits.push((hit, add));
            let ix = kit::Ix::of(self.ai_split.hover == Some(hit), self.press.is(&SetHit::AiSplit(hit)))
                .focused(focused && self.ai_split.focus == Focus::Add);
            kit::button(p, pal, kit::key(("ai-settings", hit)), add, None, label, kit::Role::Secondary, ix);
            if ix.focused { mdshared_ui::focus::draw_ring(p, pal, add, m.radius); }
        }
    }
}

/// Fills a row of the connections card; the row at the card's top follows its rounded corners.
fn fill_under_corner(p: &mut Painter, r: Rect, top: bool, fill: mdshared_ui::gfx::Rgb) {
    let radius = super::CARD_RADIUS - 1.0;
    if !top || r.h <= radius { p.fill(r, fill); return; }
    p.rbox(Rect::new(r.x, r.y, r.w, 2.0 * radius), radius, fill);
    p.fill(Rect::new(r.x, r.y + radius, r.w, r.h - radius), fill);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::config::{Settings, Kind, CUSTOM};
    use crate::ui_types::SettingTab;
    use mdshared_ui::anim::Animator;

    fn page() -> (Page, String, String) {
        let mut page = Page::new(false, crate::settings::Account::default());
        page.store = true;
        page.tabs = vec![SettingTab { id: "ai".into(), label: "AI Assistant".into(), ..Default::default() }];
        page.shown = vec![0];
        page.tab = 0;
        let mut config = Settings::default();
        config.connections.clear();
        let first = config.add_connection(Kind::OpenAi, CUSTOM).unwrap();
        let second = config.add_connection(Kind::OpenAi, CUSTOM).unwrap();
        config.default_connection = first.clone();
        config.conn_mut(&first).unwrap().name = "First service".into();
        config.conn_mut(&second).unwrap().name = "Second service".into();
        page.ai_saved = Some(config.clone());
        page.ai_form = Some(config);
        page.load();
        (page, first, second)
    }

    fn draw(page: &mut Page, width: u32, single: bool) {
        draw_at(page, width, 800, single, &Metrics::DEFAULT);
    }

    fn draw_at(page: &mut Page, width: u32, height: u32, single: bool, metrics: &Metrics) {
        let mut bitmap = mdshared_text::Bitmap::new(width, height);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        page.single = single;
        page.draw_page(&mut painter, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, width as f32, height as f32),
            metrics, true, &mut Animator::new());
    }

    fn hit(page: &Page, hit: Hit) -> Rect {
        page.ai_split.hits.iter().find(|(h, _)| *h == hit).unwrap().1
    }

    #[test]
    fn wide_connections_and_their_details_have_separate_hit_regions() {
        let (mut page, first, second) = page();
        draw(&mut page, 1000, false);
        let list = hit(&page, Hit::Connection(0));
        let name = page.row_rect_for_key(&ai::conn_key(&first, "name")).unwrap();
        assert!((240.0..=280.0).contains(&list.w));
        assert!(list.right() < page.body_rect().x && hit(&page, Hit::Add).y > list.bottom());
        assert!(hit(&page, Hit::Tab(2)).bottom() < list.y);
        assert!(page.row_at(list.cx(), list.cy()).is_none());
        let name_id = page.row_by_key("ai", &ai::conn_key(&first, "name")).unwrap();
        let control = page.control_rect_of(name_id, None).expect("Name is drawn");
        assert!(name.contains(control.cx(), control.cy()));
        let key_id = page.row_by_key("ai", &ai::conn_key(&first, "key")).unwrap();
        let test_slot = page.control_rect_of(key_id, Some(mdshared_ui::settings::Slot::Button)).expect("Test connection is drawn");
        assert!(page.row_rect_of(key_id).unwrap().contains(test_slot.cx(), test_slot.cy()));
        let list_id = page.row_by_key("ai", &format!("{}{first}", ai::SELECT)).unwrap();
        assert!(page.control_rect_of(list_id, None).is_none());
        page.form.focus_row(page.control_id(name_id));
        let second_hit = hit(&page, Hit::Connection(1));
        page.press(second_hit.cx(), second_hit.cy(), Mods::default(), 1);
        page.release(list.cx(), list.cy());
        assert_eq!(page.ai_selected_index(), Some(0));
        page.press(second_hit.cx(), second_hit.cy(), Mods::default(), 1);
        page.release(second_hit.cx(), second_hit.cy());
        assert!(page.form.focus_id().is_none(), "a row id from the old connection must not follow the click");
        draw(&mut page, 1000, false);
        assert!(page.row_rect_for_key(&ai::conn_key(&first, "name")).is_none());
        assert_eq!(page.row_rect_for_key(&ai::conn_key(&second, "name")).unwrap().x, name.x);
        assert!(!page.ai_dirty());
    }

    #[test]
    fn narrow_connections_stack_and_search_still_finds_every_connections_fields() {
        let (mut page, first, second) = page();
        draw(&mut page, 1000, false);
        draw(&mut page, 700, true);
        assert!(page.ai_split.hits.is_empty());
        let list = page.row_rect_for_key(&format!("{}{first}", ai::SELECT)).unwrap();
        let add = page.row_rect_for_key(ai::ADD).unwrap();
        let name = page.row_rect_for_key(&ai::conn_key(&first, "name")).unwrap();
        assert_eq!(list.x, name.x);
        assert!(list.bottom() <= add.y && add.bottom() < name.y);
        for (query, field) in [("API key", "key"), ("Base URL", "base")] {
            page.search(query);
            draw(&mut page, 1000, false);
            assert!(!page.ai_split.wide);
            for id in [&first, &second] {
                assert!(page.row_rect_for_key(&ai::conn_key(id, field)).is_some());
            }
        }
    }

    #[test]
    fn keyboard_selects_and_opens_connections_and_tabs_between_panes() {
        let (mut page, first, second) = page();
        page.back_list = false;
        draw(&mut page, 1000, false);
        let press = |page: &mut Page, key| page.key(&key, Mods::default(), None);
        press(&mut page, KeyName::Tab);
        assert!(page.ai_split.focus == Focus::Tabs);
        press(&mut page, KeyName::Tab);
        assert!(page.ai_split.focus == Focus::List);
        press(&mut page, KeyName::Down);
        assert_eq!(page.ai_selected_index(), Some(1));
        press(&mut page, KeyName::Up);
        assert_eq!(page.ai_selected_index(), Some(0));
        page.form.key(&KeyName::Tab, Mods::default(), None);
        press(&mut page, KeyName::Enter);
        assert!(page.ai_form_has_focus());
        assert_eq!(page.form.focus_id(), page.row_by_key("ai", &ai::conn_key(&first, "name")).map(|i| page.control_id(i)));
        page.key(&KeyName::Char('x'), Mods::default(), Some("x"));
        page.key(&KeyName::Tab, Mods { shift: true, ..Mods::default() }, None);
        assert!(page.ai_split.focus == Focus::Add);
        assert!(page.ai_dirty());
        page.key(&KeyName::Tab, Mods { shift: true, ..Mods::default() }, None);
        assert!(page.ai_split.focus == Focus::List);
        press(&mut page, KeyName::Tab);
        press(&mut page, KeyName::Tab);
        assert!(page.ai_form_has_focus());

        draw(&mut page, 700, true);
        let i = page.row_by_key("ai", &format!("{}{first}", ai::SELECT)).unwrap();
        page.form.focus_row(page.control_id(i));
        press(&mut page, KeyName::Up);
        assert_eq!(page.form.focus_id(), page.row_by_key("ai", ai::TAB).map(|i| page.control_id(i)));
        page.form.focus_row(page.control_id(i));
        press(&mut page, KeyName::Down);
        assert_eq!(page.ai_selected_index(), Some(1));
        press(&mut page, KeyName::Down);
        assert_eq!(page.form.focus_id(), page.row_by_key("ai", ai::ADD).map(|i| page.control_id(i)));
        press(&mut page, KeyName::Up);
        let Act::Button(key) = press(&mut page, KeyName::Enter) else { panic!("Enter opens the selected row") };
        assert!(page.ai_connection_button(&key));
        assert_eq!(page.form.focus_id(), page.row_by_key("ai", &ai::conn_key(&second, "name")).map(|i| page.control_id(i)));
    }

    #[test]
    fn the_split_requires_more_room_and_widens_the_list_with_larger_text() {
        let (mut page, _, _) = page();
        let mut large = Metrics::DEFAULT;
        large.text_scale = 1.2;
        large.text *= large.text_scale;
        large.text_small *= large.text_scale;
        draw(&mut page, 850, false);
        let normal_list = page.ai_split.list.w;
        assert!(page.ai_split.wide);
        draw_at(&mut page, 850, 800, false, &large);
        assert!(!page.ai_split.wide);
        draw_at(&mut page, 1000, 800, false, &large);
        assert!(page.ai_split.wide);
        assert_eq!(page.window_rect(page.ai_split.list).w, normal_list * large.text_scale);
        // This is the page width at 1280 with the Settings navigation in the sidebar.
        draw(&mut page, 995, false);
        assert!(page.body_rect().w >= 680.0);
    }

    #[test]
    fn scrolling_follows_the_pane_under_the_pointer_and_respects_a_popup() {
        let (mut page, first, _) = page();
        for _ in 0..10 { page.ai_form.as_mut().unwrap().add_connection(Kind::OpenAi, CUSTOM).unwrap(); }
        page.load();
        draw_at(&mut page, 1000, 440, false, &Metrics::DEFAULT);
        let list = page.ai_split.list;
        let tab = hit(&page, Hit::Tab(0));
        let details = page.body_rect();
        let ext = page.ai_split.extent();
        let (_, thumb) = ext.bar().expect("an overflowing list has a thumb");
        assert!(page.ai_split.at(thumb.cx(), thumb.cy()).is_none());
        let bar = &mut page.ai_split.bar;
        assert!(bar.press(ext, thumb.cx(), thumb.cy(), std::time::Instant::now()).taken);
        assert!(bar.pointer_move(ext, thumb.cx(), thumb.cy() + 20.0).offset.is_some_and(|offset| offset > 0.0));
        bar.release(ext, thumb.cx(), thumb.cy() + 20.0);
        assert!(!page.wheel(tab.cx(), tab.cy(), 60.0));
        assert!(page.wheel(list.cx(), list.cy(), 60.0));
        assert_eq!(page.form.scroll(), 0.0);
        assert!(page.wheel(details.cx(), details.cy(), 60.0));
        assert_eq!(page.ai_split.scroll, 60.0);
        assert!(page.wheel(details.cx(), details.cy(), -60.0));
        let preset = page.row_by_key("ai", &ai::conn_key(&first, "preset")).unwrap();
        let r = page.control_rect_of(preset, None).unwrap();
        page.press(r.cx(), r.cy(), Mods::default(), 1);
        page.release(r.cx(), r.cy());
        assert!(page.dropdown_open());
        assert!(!page.wheel(list.cx(), list.cy(), 60.0));
        assert_eq!(page.ai_split.scroll, 60.0);
        assert_eq!(page.form.scroll(), 0.0);
    }

    /// A long API address, as an Azure OpenAI deployment has.
    const LONG_ADDRESS: &str = "https://contoso-ai.openai.azure.com/openai/deployments/gpt-4o-mini/v1";

    /// The three sample connections of `docs/mockups/rd-settings-ai-assistant.html`, and a fourth
    /// with a long address.
    fn sample_page() -> Page {
        let mut page = Page::new(true, crate::settings::Account {
            email: "robin@example.test".into(), username: "robin@example.test".into(),
            kind: "Personal".into(), server: "https://mail.example.test".into(), auth: "Password".into(),
        });
        page.login = Some("robin@example.test".into());
        assert!(page.open_id(crate::settings::page::AI));
        let mut config = Settings::default();
        config.add_named("openai", Kind::OpenAi, "openai");
        config.conn_mut("openai").unwrap().name = "OpenAI".into();
        config.add_named("anthropic", Kind::Anthropic, "");
        config.conn_mut("anthropic").unwrap().name = "Anthropic".into();
        config.add_named("claude", Kind::Claude, "");
        config.conn_mut("claude").unwrap().name = "Claude Code".into();
        config.add_named("azure", Kind::OpenAi, CUSTOM);
        config.set_base_url("azure", LONG_ADDRESS);
        let azure = config.conn_mut("azure").unwrap();
        azure.name = "Azure OpenAI".into();
        azure.model = "gpt-4o-mini".into();
        config.instructions = "Keep internal replies concise.".into();
        page.ai_saved = Some(config.clone());
        page.ai_form = Some(config);
        page.load();
        page
    }

    fn render(page: &mut Page, w: u32, h: u32, dark: bool) -> mdshared_text::Bitmap {
        let pal = crate::ui::metrics::Colours::new(dark).pal;
        let mut bitmap = mdshared_text::Bitmap::new(w, h);
        let mut gfx = crate::ui::settings_page::test_gfx();
        page.single = w < 700;
        page.back_list = false;
        page.draw(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32),
            &Metrics::DEFAULT, false, &mut Animator::new());
        bitmap
    }

    #[test]
    fn renders_each_tab_for_review() {
        let Some(out) = std::env::var_os("MDMAIL_AI_RENDER_OUT").map(std::path::PathBuf::from) else { return };
        let _scope = crate::settings::CacheScope::new();
        let shots = [(0, "connections", None), (0, "anthropic", Some("anthropic")), (0, "claude", Some("claude")),
            (1, "assistant", None), (2, "memory", None)];
        for (tab, name, connection) in shots {
            for &(w, h) in &[(1280u32, 800u32), (520, 480), (1280, 1200), (520, 1900)] {
                for (dark, theme) in [(false, "light"), (true, "dark")] {
                    let mut page = sample_page();
                    if let Some(id) = connection { page.ai_view.selected = Some(id.into()); page.load(); }
                    for _ in 0..2 { render(&mut page, w, h, dark); }
                    if tab > 0 {
                        let i = page.rows.iter().position(|r| r.key == ai::TAB).unwrap();
                        page.apply(page.control_id(i), mdshared_ui::settings::Value::Choice(tab));
                    }
                    for _ in 0..2 { render(&mut page, w, h, dark); }
                    let bitmap = render(&mut page, w, h, dark);
                    crate::ui::shot::write_png(&out.join(format!("{name}-{w}x{h}-{theme}.png")), w, h, &bitmap.pixels).unwrap();
                }
            }
        }
    }

    fn ink_in(bmp: &mdshared_text::Bitmap, r: Rect, ink: mdshared_ui::gfx::Rgb, tol: u8) -> bool {
        let (w, h) = (bmp.width as i32, bmp.height as i32);
        let [tr, tg, tb] = ink;
        let (x0, x1) = ((r.x.floor() as i32).clamp(0, w), (r.right().ceil() as i32).clamp(0, w));
        let (y0, y1) = ((r.y.floor() as i32).clamp(0, h), (r.bottom().ceil() as i32).clamp(0, h));
        (y0..y1).any(|y| (x0..x1).any(|x| {
            let i = ((y * w + x) * 4) as usize;
            let px = [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]];
            px[0].abs_diff(tr) <= tol && px[1].abs_diff(tg) <= tol && px[2].abs_diff(tb) <= tol
        }))
    }

    /// No row's help line is cut short: it fits beside the control, or the page wraps it.
    fn assert_help_is_whole(page: &Page, case: &str) {
        let mut bitmap = mdshared_text::Bitmap::new(8, 8);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        for (i, row) in page.rows.iter().enumerate() {
            if row.desc.is_empty() || page.wrapped_for_row(row).is_some()
                || !matches!(row.kind.as_str(), "text" | "password" | "toggle" | "select" | "button") { continue; }
            let Some(fi) = page.form_index(i) else { continue };
            let rect = page.form.rect_of_row(fi);
            let control = page.form.control_rect(fi);
            let room = if control.w > 0.0 { control.x - rect.x } else { rect.w } - mdshared_ui::settings::INLINE_ROW_PAD_X - 12.0;
            let help = page.wrapped_help(row);
            let width = p.measure(Face::Ui, super::super::FORM_HELP_SIZE, &help);
            assert!(width <= room + 1.0, "{case}: the help of {} is {width} px in {room} px", row.key);
        }
    }

    /// Every drop-down is wide enough for its longest choice (the page shares one width).
    fn assert_dropdowns_fit(page: &Page, case: &str) {
        let mut bitmap = mdshared_text::Bitmap::new(8, 8);
        let mut gfx = crate::ui::settings_page::test_gfx();
        // at the page's scale: text is measured and drawn there
        let mut p = Painter::new(&mut bitmap, &mut gfx, page.zoom);
        for (i, row) in page.rows.iter().enumerate() {
            if row.kind != "select" { continue; }
            // a choice too long for the drop-down stands above a Change button, whole
            if page.wrapped_for_row(row).is_some_and(|l| l.wrap_choice) { continue; }
            let Some(fi) = page.form_index(i) else { continue };
            let control = page.form.control_rect(fi);
            if control.w <= 0.0 { continue; }
            for option in &row.options {
                // the drop-down's own chrome: its left inset and chevron
                let need = p.measure(Face::Ui, 13.0, option).ceil() + super::super::DROPDOWN_CHROME;
                assert!(need <= control.w + 1.0, "{case}: {} cuts {option:?} ({need} px in {} px)", row.key, control.w);
            }
        }
    }

    fn show_tab(page: &mut Page, tab: usize) {
        let i = page.rows.iter().position(|r| r.key == ai::TAB).unwrap();
        page.apply(page.control_id(i), mdshared_ui::settings::Value::Choice(tab));
    }

    #[test]
    fn round_three_tabs_sit_on_a_hairline_and_the_connections_share_one_outlined_card() {
        let _scope = crate::settings::CacheScope::new();
        for dark in [false, true] {
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut page = sample_page();
            render(&mut page, 1280, 800, dark);
            let bmp = render(&mut page, 1280, 800, dark);
            assert!(page.ai_split.wide);
            let tabs: Vec<Rect> = (0..3).map(|i| hit(&page, Hit::Tab(i))).collect();
            assert!(tabs.windows(2).all(|t| t[0].y == t[1].y && t[0].right() < t[1].x), "one row of tabs");
            let card = page.ai_split.card;
            // the column is left-aligned: the tabs, the Connections card and the details share its edge
            assert_eq!(tabs[0].x, card.x);
            let under = |r: Rect| Rect::new(r.x + 4.0, r.bottom() - 2.0, r.w - 8.0, 2.0);
            assert!(ink_in(&bmp, under(tabs[0]), pal.accent, 2), "dark={dark}: the chosen tab's bar");
            assert!(!ink_in(&bmp, under(tabs[1]), pal.accent, 2) && !ink_in(&bmp, under(tabs[2]), pal.accent, 2));
            let details = page.form.column_rect();
            let line = Rect::new(details.right() - 40.0, tabs[0].bottom() - 1.0, 30.0, 1.0);
            assert!(ink_in(&bmp, line, pal.line, 2), "dark={dark}: the hairline runs under the details too");
            assert!(details.x > card.right() && page.form.group_rect(0).y < card.y, "details beside the list, headings level");
            let rows: Vec<Rect> = (0..3).map(|i| hit(&page, Hit::Connection(i))).collect();
            let add = hit(&page, Hit::Add);
            for r in rows.iter().chain([&add]) {
                assert!(r.x > card.x && r.right() < card.right() && r.y > card.y && r.bottom() < card.bottom(), "{r:?} in {card:?}");
            }
            assert!(rows.windows(2).all(|r| r[0].bottom() <= r[1].y) && rows[2].bottom() < add.y);
            assert!(ink_in(&bmp, Rect::new(rows[1].right() - 30.0, rows[1].y + 3.0, 10.0, 3.0), super::super::card_fill(&pal), 1),
                "dark={dark}: the card has the section boxes' fill");
            assert!(ink_in(&bmp, Rect::new(rows[0].x + 60.0, rows[0].bottom() - 1.0, 10.0, 1.0), pal.line, 2), "a hairline between connections");
            for x in [card.x + 2.0, card.right() - 8.0] {
                let edge = Rect::new(x, card.y + 6.0, 6.0, card.h - 12.0);
                for ink in [pal.text, pal.muted] { assert!(!ink_in(&bmp, edge, ink, 4), "dark={dark}: text at the card's edge {edge:?}"); }
            }
            assert_help_is_whole(&page, &format!("connections dark={dark}"));
            assert_dropdowns_fit(&page, &format!("connections dark={dark}"));
        }
    }

    #[test]
    fn every_tab_keeps_its_boxes_whole_help_and_drop_downs_at_normal_size_and_520_by_480() {
        let _scope = crate::settings::CacheScope::new();
        for (w, h) in [(1280u32, 800u32), (520, 480)] {
            for tab in 0..3 {
                for connection in ["openai", "anthropic", "claude", "azure"] {
                    if tab > 0 && connection != "openai" { continue; }
                    let mut page = sample_page();
                    page.ai_view.selected = Some(connection.into());
                    page.load();
                    render(&mut page, w, h, false);
                    if tab > 0 { show_tab(&mut page, tab); }
                    render(&mut page, w, h, false);
                    let case = format!("{w}x{h} tab {tab} {connection}");
                    assert_eq!(page.ai_split.wide, w == 1280, "{case}");
                    let column = page.form.column_rect();
                    let headers = page.form.rows().iter().filter(|r| matches!(r, mdshared_ui::settings::Row::Header(_))).count();
                    for group in (0..headers).map(|g| page.form.group_rect(g)).filter(|r| r.w > 0.0) {
                        assert!((group.x - column.x).abs() <= 1.0 && group.right() <= column.right() + 1.0, "{case}: {group:?} in {column:?}");
                    }
                    assert_help_is_whole(&page, &case);
                    assert_dropdowns_fit(&page, &case);
                }
            }
        }
    }

    #[test]
    fn a_long_address_in_the_list_wraps_nothing_into_the_details_column() {
        let _scope = crate::settings::CacheScope::new();
        for (w, selected) in [(1000u32, "openai"), (1280, "openai"), (1000, "azure"), (1280, "azure")] {
            let mut page = sample_page();
            page.ai_view.selected = Some(selected.into());
            page.load();
            render(&mut page, w, 800, false);
            render(&mut page, w, 800, false);
            let case = format!("{w} px, {selected} selected");
            assert!(page.ai_split.wide, "{case}");
            assert!(page.rows.iter().any(|r| r.desc.contains("contoso-ai.openai.azure.com/openai/deployments")), "{case}: the list row keeps the address");
            for layout in &page.wrapped {
                assert!(!layout.key.starts_with(ai::SELECT) && layout.key != ai::LIST_HEADING && layout.key != ai::ADD && layout.key != ai::TAB,
                    "{case}: {} wraps into the details column", layout.key);
            }
            // The details heading is the form's first row, level with the list's Connections heading.
            let label = page.ai_form.as_ref().unwrap().conn(selected).unwrap().label().to_string();
            assert!(matches!(&page.form.rows()[0], mdshared_ui::settings::Row::Header(text) if *text == label), "{case}");
            assert_eq!(page.form.rect_of_row(0).y, hit(&page, Hit::Tab(0)).bottom() + TAB_GAP, "{case}");
            assert!(page.form.group_rect(0).y < page.ai_split.card.y, "{case}: the details card starts first, as in the mockup");
        }
    }

    #[test]
    fn the_api_key_stays_a_secret_field_and_its_help_wraps_instead_of_being_cut() {
        let _scope = crate::settings::CacheScope::new();
        let mut page = sample_page();
        page.ai_form.as_mut().unwrap().set_key("openai", "sk-synthetic-test-value");
        page.load();
        // a window where the details column leaves the help too little room beside the field in
        // any face (at 1280 px the shorter "macOS Keychain" note fits there in a narrow one, and stays)
        render(&mut page, 1100, 800, false);
        render(&mut page, 1100, 800, false);
        assert!(page.ai_split.wide);
        let i = page.row_by_key("ai", &ai::conn_key("openai", "key")).unwrap();
        let fi = page.form_index(i).unwrap();
        assert!(matches!(page.form.rows()[fi], mdshared_ui::settings::Row::Text { secret: true, .. }), "drawn as dots, never copied");
        assert_eq!(page.rows[i + 1].kind, "wrapped-help");
        assert_eq!(page.rows[i + 1].label, page.wrapped_help(&page.rows[i]));
        assert!(page.rows[i + 1].label.contains("Ctrl+Shift+U shows or hides the key."));
        let test = page.control_rect_of(i, Some(mdshared_ui::settings::Slot::Button)).expect("Test connection is drawn");
        assert!(page.row_rect_of(i).unwrap().contains(test.cx(), test.cy()));
    }

    #[test]
    fn the_advanced_switch_hides_nothing_on_the_ai_page() {
        // The approved mockup marks no AI row as advanced.
        let _scope = crate::settings::CacheScope::new();
        for tab in 0..3 {
            let mut page = sample_page();
            show_tab(&mut page, tab);
            let keys = |page: &Page| page.rows.iter().map(|r| (r.kind.clone(), r.key.clone())).collect::<Vec<_>>();
            let shown = keys(&page);
            crate::settings::Settings::put(crate::settings::SHOW_ADVANCED_KEY, Some(serde_json::json!(false)));
            page.load();
            assert!(!page.show_advanced);
            assert_eq!(keys(&page), shown, "tab {tab}");
            crate::settings::Settings::put(crate::settings::SHOW_ADVANCED_KEY, Some(serde_json::json!(true)));
        }
    }

    #[test]
    fn clicking_and_arrowing_the_tabs_switches_what_the_page_shows() {
        let _scope = crate::settings::CacheScope::new();
        let mut page = sample_page();
        render(&mut page, 1280, 800, false);
        render(&mut page, 1280, 800, false);
        let tab = hit(&page, Hit::Tab(1));
        page.press(tab.cx(), tab.cy(), Mods::default(), 1);
        page.release(tab.cx(), tab.cy());
        assert_eq!(page.ai_view.tab, ai::Tab::Assistant);
        assert!(page.rows.iter().any(|r| r.key == "ai.instructions") && !page.rows.iter().any(|r| r.key.starts_with("ai.c.")));
        render(&mut page, 1280, 800, false);
        assert_eq!(page.ai_split.card, Rect::default(), "the Connections card belongs to its tab");
        assert_eq!(hit(&page, Hit::Tab(1)).x, tab.x);
        page.ai_split.focus = Focus::Tabs;
        page.key(&KeyName::Right, Mods::default(), None);
        assert_eq!(page.ai_view.tab, ai::Tab::Memory);
        assert!(page.rows.iter().any(|r| r.key == "ai.memory"));
        page.key(&KeyName::Right, Mods::default(), None);
        assert_eq!(page.ai_view.tab, ai::Tab::Connections);
        page.key(&KeyName::Left, Mods::default(), None);
        assert_eq!(page.ai_view.tab, ai::Tab::Memory);
    }

    #[test]
    fn add_connection_in_the_card_adds_selects_and_lists_the_new_connection() {
        let _scope = crate::settings::CacheScope::new();
        let mut page = sample_page();
        render(&mut page, 1280, 800, false);
        render(&mut page, 1280, 800, false);
        let add = hit(&page, Hit::Add);
        page.press(add.cx(), add.cy(), Mods::default(), 1);
        let act = page.release(add.cx(), add.cy());
        assert_eq!(act, Act::Button(ai::ADD.into()));
        assert!(page.ai_connection_button(ai::ADD));
        render(&mut page, 1280, 800, false);
        assert_eq!(page.ai_selected_index(), Some(4));
        let new = hit(&page, Hit::Connection(4));
        let card = page.ai_split.card;
        assert!(new.bottom() < hit(&page, Hit::Add).y && hit(&page, Hit::Add).bottom() < card.bottom());
        let first = hit(&page, Hit::Connection(0));
        page.press(first.cx(), first.cy(), Mods::default(), 1);
        page.release(first.cx(), first.cy());
        assert_eq!(page.ai_selected_index(), Some(0));
        assert!(page.ai_dirty(), "the added connection waits for Save");
    }

    #[test]
    fn an_open_drop_down_keeps_the_tabs_list_and_headings_drawn() {
        let _scope = crate::settings::CacheScope::new();
        for dark in [false, true] {
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut page = sample_page();
            render(&mut page, 1280, 800, dark);
            render(&mut page, 1280, 800, dark);
            let closed = (page.ai_split.hits.clone(), page.ai_split.card, page.form.group_rect(0));
            let preset = page.row_by_key("ai", &ai::conn_key("openai", "preset")).unwrap();
            let r = page.control_rect_of(preset, None).unwrap();
            page.press(r.cx(), r.cy(), Mods::default(), 1);
            page.release(r.cx(), r.cy());
            assert!(page.dropdown_open());
            let bmp = render(&mut page, 1280, 800, dark);
            assert!(page.dropdown_open());
            assert_eq!((page.ai_split.hits.clone(), page.ai_split.card, page.form.group_rect(0)), closed, "nothing moves under the menu");
            let tab = hit(&page, Hit::Tab(0));
            assert!(ink_in(&bmp, Rect::new(tab.x + 4.0, tab.bottom() - 2.0, tab.w - 8.0, 2.0), pal.accent, 2));
            let heading = page.form.group_rect(0);
            assert!(ink_in(&bmp, Rect::new(heading.x, heading.y - 24.0, 60.0, 20.0), pal.text, 40), "the details heading is still drawn");
            // the Assistant tab's drop-down too
            show_tab(&mut page, 1);
            render(&mut page, 1280, 800, dark);
            let effort = page.row_by_key("ai", "ai.effort").unwrap();
            let r = page.control_rect_of(effort, None).unwrap();
            page.press(r.cx(), r.cy(), Mods::default(), 1);
            page.release(r.cx(), r.cy());
            assert!(page.dropdown_open());
            render(&mut page, 1280, 800, dark);
            assert_eq!(hit(&page, Hit::Tab(1)), closed.0.iter().find(|(h, _)| *h == Hit::Tab(1)).unwrap().1);
        }
    }

    #[test]
    fn making_the_selected_connection_default_keeps_the_keyboard_button_in_view() {
        let (mut page, _, second) = page();
        page.ai_view.selected = Some(second.clone());
        page.load();
        draw_at(&mut page, 1000, 390, false, &Metrics::DEFAULT);
        page.focus_first_ai_detail();
        let key = format!("{}{second}", ai::MAKE_DEFAULT);
        let id = page.control_id(page.row_by_key("ai", &key).unwrap());
        assert!(page.form.focus_row(id));
        assert!(page.form.scroll() > 0.0);
        assert_eq!(page.key(&KeyName::Enter, Mods::default(), None), Act::Button(key.clone()));
        assert!(page.ai_connection_button(&key));
        draw_at(&mut page, 1000, 390, false, &Metrics::DEFAULT);
        let button = page.row_rect_for_key(&key).unwrap();
        assert_eq!(page.form.focus_id(), Some(id));
        assert!(page.form.scroll() > 0.0);
        assert!(button.y >= page.body_rect().y && button.bottom() <= page.body_rect().bottom());
    }
}
