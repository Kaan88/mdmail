//! The wide AI page's tab strip and connection list. The details use the Settings form.
use super::{ai, Act, Page, SetHit};
use crate::ui::{icons, kit, metrics::Metrics, tokens as tk};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::settings::Outcome;
use mdshared_ui::theme::Palette;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Hit { Tab(usize), Connection(usize), Add }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Focus { #[default] Start, Tabs, List, Add, Form }

#[derive(Default)]
pub(super) struct Split {
    pub(super) wide: bool,
    pub(super) focus: Focus,
    hits: Vec<(Hit, Rect)>,
    hover: Option<Hit>,
    list: Rect,
    scroll: f32,
    limit: f32,
    reveal: bool,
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
    }

    pub(super) fn reveal_selected(&mut self) { self.reveal = true; }

    pub(super) fn wheel(&mut self, x: f32, y: f32, dy: f32) -> Option<bool> {
        if !self.wide || !self.list.contains(x, y) { return None; }
        let offset = (self.scroll + dy).clamp(0.0, self.limit).round();
        Some(std::mem::replace(&mut self.scroll, offset) != offset)
    }

    fn draw_choice(&self, p: &mut Painter, pal: &Palette, m: &Metrics, hit: Hit, r: Rect, selected: bool, focused: bool, pressed: bool) {
        let ix = kit::Ix::of(self.hover == Some(hit), pressed);
        kit::row_fill(p, pal, kit::key(("ai-settings", hit)), r, selected, ix);
        if focused { mdshared_ui::focus::draw_ring(p, pal, r, m.radius); }
    }
}

pub(super) fn fits(single: bool, width: f32) -> bool {
    !single && width >= tk::AI_CONNECTION_LIST_W + tk::AI_PANE_GAP + tk::AI_CONNECTION_DETAILS_MIN_W
}

fn panes(body: Rect) -> (Rect, Rect) {
    let list = Rect::new(body.x, body.y, tk::AI_CONNECTION_LIST_W, body.h);
    let x = list.right() + tk::AI_PANE_GAP;
    (list, Rect::new(x, body.y, body.right() - x, body.h))
}

impl Page {
    pub(super) fn layout_ai_split(&mut self, width: f32) {
        let wide = self.tab_id() == crate::settings::page::AI && self.query.is_empty() && fits(self.single, width);
        if self.ai_split.wide == wide { return; }
        // Keep text in the AI draft before changing the set of rendered controls.
        self.flush_deferred();
        self.ai_split.wide = wide;
        self.ai_split.focus = if wide && self.form.focus_id().is_some_and(|id| {
            self.form_row_index(id).is_some_and(|i| Self::in_ai_details_form(&self.rows[i]))
        }) { Focus::Form } else { Focus::Start };
        self.ai_split.reveal = true;
        let rows = std::mem::take(&mut self.rows);
        self.set_form_rows(rows);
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
                    self.apply(i as u32, mdshared_ui::settings::Value::Choice(index));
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
        let first = self.form.rows().iter().filter_map(mdshared_ui::settings::Row::id).collect::<Vec<_>>();
        first.into_iter().any(|id| self.form.focus_row(id));
        // The first Tab after moving in from the strip or list shows the toolkit focus ring.
        self.form.key(&KeyName::Tab, Mods::default(), None);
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
        let strip_h = tk::BTN_H * m.text_scale.max(1.0);
        let mut x = body.x + tk::AI_ROW_GAP;
        for (i, (tab, label)) in ai::TABS.iter().enumerate() {
            let w = p.measure(Face::Semibold, m.text, label).ceil() + 2.0 * tk::AI_ROW_INSET;
            let r = Rect::new(x, body.y, w, strip_h);
            let selected = *tab == self.ai_view.tab;
            let hit = Hit::Tab(i);
            self.ai_split.hits.push((hit, r));
            self.ai_split.draw_choice(p, pal, m, hit, r, selected, selected && focused && self.ai_split.focus == Focus::Tabs, self.press.is(&SetHit::AiSplit(hit)));
            p.text_center(Face::Semibold, m.text, r, label, pal.text);
            x = r.right() + tk::AI_ROW_GAP;
        }
        let top = body.y + strip_h + tk::AI_PANE_GAP;
        let below = Rect::new(body.x, top, body.w, (body.bottom() - top).max(0.0));
        if self.ai_view.tab != ai::Tab::Connections { return below; }
        let (list, details) = panes(below);
        self.draw_connection_list(p, pal, list, m, focused);
        details
    }

    fn draw_connection_list(&mut self, p: &mut Painter, pal: &Palette, area: Rect, m: &Metrics, focused: bool) {
        let Some(form) = self.ai_form.as_ref() else { return };
        let selected = self.ai_selected_index();
        let default = form.default_conn().map(|c| c.id.as_str());
        let row_h = tk::AI_CONNECTION_ROW_H * m.text_scale.max(1.0);
        let pitch = row_h + tk::AI_ROW_GAP;
        let full = form.connections.len() as f32 * pitch;
        let inset = tk::AI_ROW_GAP;
        let row_w = area.w - 2.0 * inset;
        let add_h = tk::BTN_H * m.text_scale.max(1.0);
        let height = full.min((area.h - add_h - 2.0 * inset).max(0.0));
        self.ai_split.list = Rect::new(area.x, area.y, area.w, height + inset);
        self.ai_split.limit = (full - height).max(0.0);
        if std::mem::take(&mut self.ai_split.reveal) {
            if let Some(i) = selected {
                let y = i as f32 * pitch;
                self.ai_split.scroll = (y + row_h - height).max(self.ai_split.scroll).min(y);
            }
        }
        self.ai_split.scroll = self.ai_split.scroll.clamp(0.0, self.ai_split.limit);
        // The list's viewport clips both the drawing and the clickable part of each row.
        let clip = p.clip(self.ai_split.list);
        for (i, c) in form.connections.iter().enumerate() {
            let r = Rect::new(area.x + inset, area.y + inset + i as f32 * pitch - self.ai_split.scroll, row_w, row_h);
            let y = r.y.max(area.y);
            let h = r.bottom().min(self.ai_split.list.bottom()) - y;
            if h <= 0.0 { continue; }
            let hit = Hit::Connection(i);
            let is_selected = selected == Some(i);
            self.ai_split.hits.push((hit, Rect::new(r.x, y, r.w, h)));
            self.ai_split.draw_choice(p, pal, m, hit, r, is_selected, is_selected && focused && self.ai_split.focus == Focus::List, self.press.is(&SetHit::AiSplit(hit)));
            let star = default == Some(c.id.as_str());
            let tx = r.x + tk::AI_ROW_INSET;
            let tw = r.w - 2.0 * tk::AI_ROW_INSET;
            let line = m.text * 0.65;
            p.text(Face::Semibold, m.text, tx, r.cy() - line, c.label(), pal.text, tw - if star { m.icon } else { 0.0 });
            p.text(Face::Ui, m.text_small, tx, r.cy() + line, &ai::connection_caption(c), pal.muted, tw);
            if star { p.text(Face::Ui, m.text, tx + tw - m.icon, r.cy() - line, "★", pal.accent, m.icon); }
        }
        p.restore(clip);
        let add = Rect::new(area.x + inset, self.ai_split.list.bottom() + inset, row_w, add_h.min(area.h));
        if add.bottom() <= area.bottom() {
            let hit = Hit::Add;
            self.ai_split.hits.push((hit, add));
            self.ai_split.draw_choice(p, pal, m, hit, add, false, focused && self.ai_split.focus == Focus::Add, self.press.is(&SetHit::AiSplit(hit)));
            p.icon(icons::PLUS, m.icon, add.x + tk::AI_ROW_INSET + m.icon / 2.0, add.cy(), pal.accent);
            let x = add.x + 2.0 * tk::AI_ROW_INSET + m.icon;
            p.text(Face::Semibold, m.text, x, add.cy(), "Add connection", pal.accent, add.right() - x);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::config::{Settings, Kind, CUSTOM};
    use crate::ui_types::SettingTab;
    use mdshared_ui::anim::Animator;
    use mdshared_ui::gfx::Gfx;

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
        let mut bitmap = mdshared_text::Bitmap::new(width, 800);
        let mut gfx = Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        page.single = single;
        page.draw_page(&mut painter, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, width as f32, 800.0),
            &Metrics::DEFAULT, true, &mut Animator::new());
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
        assert!(list.right() < page.body_rect().x && list.y < name.y && hit(&page, Hit::Add).y > name.y);
        assert!(hit(&page, Hit::Tab(2)).bottom() < list.y);
        assert!(page.row_at(list.cx(), list.cy()).is_none());
        let second_hit = hit(&page, Hit::Connection(1));
        page.press(second_hit.cx(), second_hit.cy(), Mods::default(), 1);
        page.release(list.cx(), list.cy());
        assert_eq!(page.ai_selected_index(), Some(0));
        page.press(second_hit.cx(), second_hit.cy(), Mods::default(), 1);
        page.release(second_hit.cx(), second_hit.cy());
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
        press(&mut page, KeyName::Enter);
        assert!(page.ai_form_has_focus());
        assert_eq!(page.form.focus_id(), page.row_by_key("ai", &ai::conn_key(&first, "name")).map(|i| i as u32));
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
        page.form.focus_row(i as u32);
        press(&mut page, KeyName::Down);
        assert_eq!(page.ai_selected_index(), Some(1));
        let Act::Button(key) = press(&mut page, KeyName::Enter) else { panic!("Enter opens the selected row") };
        assert!(page.ai_connection_button(&key));
        assert_eq!(page.form.focus_id(), page.row_by_key("ai", &ai::conn_key(&second, "name")).map(|i| i as u32));
    }
}
