//! Motion that belongs to Settings and to a theme change: the dropdown menu's fade as it opens
//! and goes, the content cross-fading when the theme changes colours, and the status line's
//! presence. Another Settings page, another contact, Files folder or Calendar date is on screen in
//! the first frame, with no blend (`design/MOTION.md`). The timings and curves are `ui/fx.rs`'s
//! (the same `Slot`s, `THEME_MS`/`POPUP_MS`), the knobs, the segments, the hover fills and the
//! nav indicator are the toolkit's and `settings_page.rs`'s own (`Form::draw_animated`,
//! `fluent::MOVE`). Reduced motion (the animator's policy) begins nothing.
use super::*;
use crate::ui::fx::{self, Slot};

/// The animator group of what Settings draws (the nav, the form, the status line).
pub(super) const SETTINGS_GROUP: &str = "settings";

pub(super) struct SettingsFx {
    /// The page body, while a dropdown's menu opens or goes.
    menu: Slot,
    /// The content region, when the theme's colours change (not the frosted title row, rail and side pane: their Mica key changes with the theme, so a snapshot of them would go black; they follow the backdrop's own switch).
    theme: Slot,
    /// The view shown and how far its pages are scrolled, as of the last frame.
    scroll: Option<(RailItem, bool, f32, f32)>,
    tab: Option<String>,
    menu_open: bool,
    colours: Option<[Rgb; 4]>,
}

impl SettingsFx {
    pub(super) fn new() -> SettingsFx {
        SettingsFx {
            menu: Slot::new("fx-settings-menu", fx::POPUP_MS),
            theme: Slot::new("fx-theme", fx::THEME_MS),
            scroll: None,
            tab: None,
            menu_open: false,
            colours: None,
        }
    }
}

impl Shell {
    /// At the start of a frame (after `motion_begin`): what Settings or the theme changed.
    pub(super) fn settings_motion_begin(&mut self, cx: &mut Cx<'_, Msg>, p: &Painter, f: &Frame) {
        let pal = self.col.pal;
        let colours = [pal.page, pal.accent, pal.text, pal.title];
        let was = self.sfx.colours.replace(colours);
        // the whole window blends from the old colours to the new (a hard flip otherwise)
        if was.is_some_and(|c| c != colours) {
            self.sfx.theme.begin(cx.anim(), p, f.content);
        }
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

    /// The end of the frame, over everything: the theme's blend.
    pub(super) fn settings_motion_end(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        if let Some(r) = self.sfx.theme.finish(cx.anim(), p) { cx.animating(r); }
    }

    /// Settings' own drawing wants frames while something of it moves: the content and the list.
    /// Its values are in the animator's `settings` group (see `settings_group`), so a toast or
    /// anything else moving in the window does not name these panes.
    pub(super) fn settings_animating(&self, cx: &mut Cx<'_, Msg>, f: &Frame) {
        let tag = mdshared_ui::anim::Id::new(SETTINGS_GROUP);
        if cx.anim().group_deadlines().iter().any(|&(g, _)| g == tag) { cx.animating(fx::union(f.side, f.content)); }
    }
}
