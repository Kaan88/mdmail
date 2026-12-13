//! The window's side of the pages' text boxes (`ui::textin`): their inputs' host timers (a drag
//! held past a box's end scrolls on one, a menu's submenu waits on one), their edit menus drawn
//! over everything, and whether one of those menus has the pointer.
//!
//! Every input has a timer of its own, named `mdmail.field.*` (a single-line box) or
//! `mdmail.area.*` (a text area), so a timer goes to the box that set it and no other.

use crate::ui::tokens as tk;
use super::*;
use crate::ui::composer::Part;
use crate::ui::textin::{self, Fields};
use mdshared_ui::gfx::Face;
use mdshared_ui::textarea::Area;

impl Shell {
    /// A pages' text box timer: true when it was one (it is then taken, whether or not the box
    /// is still there).
    pub(super) fn text_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if !name.starts_with("mdmail.field.") && !name.starts_with("mdmail.area.") { return false; }
        if self.palette_timer(cx, name) { return true; }
        if let Some(s) = self.ov.sheet.as_mut() {
            if textin::timer(cx, s, name) { return true; }
        }
        let scale = cx.scale();
        if let Some(page) = self.cal.page.as_mut() {
            if textin::timer(cx, page, name) { return true; }
            if let Some(ed) = page.editor.as_mut() {
                let area = Area::new(ed.notes_rect, Face::Ui, tk::TEXT, scale);
                if ed.notes.on_timer(cx, area, name).taken() { return true; }
            }
            if let Some(tp) = page.task_panel.as_mut() {
                let area = Area::new(tp.notes_rect, Face::Ui, tk::TEXT, scale);
                if tp.notes.on_timer(cx, area, name).taken() { return true; }
            }
        }
        for page in [self.files.page.as_mut(), self.files.picker.as_mut()].into_iter().flatten() {
            if textin::timer(cx, page, name) { return true; }
        }
        if self.settings_timer(cx, name) { return true; }
        if let Some(page) = self.admin.page.as_mut() {
            if textin::timer(cx, page, name) { return true; }
            if let Some((ta, r, _)) = page.message_area() {
                if ta.on_timer(cx, Area::new(r, Face::Ui, tk::TEXT, scale), name).taken() { return true; }
            }
        }
        let text = self.m.text;
        if let Some(page) = self.contacts.page.as_mut() {
            if page.timer(cx, name, text) { return true; }
        }
        if let Some(k) = self.composer.as_mut() {
            if let Some(r) = k.rect(Part::Find) {
                if let Some((ff, input)) = k.find.as_mut() {
                    if ff.on_timer(cx, input, r, name).taken() { return true; }
                }
            }
            let rects = [k.parts_rect(Part::OverName), k.parts_rect(Part::OverAddr)];
            if let Some(ov) = k.over.as_mut() {
                for (i, (ff, input)) in ov.iter_mut().enumerate() {
                    if ff.on_timer(cx, input, rects[i], name).taken() { return true; }
                }
            }
        }
        // a box that is gone: its timer has nothing left to do
        true
    }

    /// The input method's rectangle for a text box outside the fixed list in `sync_ime` (the
    /// search, the composer, sign-in, the dialogs and the Assistant): the palette's query, the
    /// new-tag card, the shortcuts sheet's filter, and the box with the keyboard on the shown
    /// page (Calendar, Files and its picker, Contacts, Settings, Admin). One rule for all of
    /// them (`textin::ime_rect`, `framed_ime`, `area_ime`): the caret's box, never a secret.
    pub(super) fn page_ime_rect(&mut self, cx: &mut Cx<'_, Msg>) -> Option<Rect> {
        let scale = cx.scale();
        let text = self.m.text;
        if self.ov.pal.is_some() { return self.palette_ime(); }
        if self.rx.tag_new.is_some() { return self.tag_new_ime(cx); }
        if let Some(s) = self.ov.sheet.as_mut() { return textin::ime_rect(s, scale); }
        if let Some(p) = self.sx.panel.as_mut() { return p.ime_rect(); }
        if self.tpl.is_some() { return self.tpl_ime(); }
        let focused = self.focus.focused();
        if self.view == RailItem::Mail {
            if let Some(p) = self.files.picker.as_mut() { return textin::ime_rect(p, scale); }
            if let Some(d) = self.composer.as_ref().and_then(|c| c.dialog.as_ref()) { return d.ime_rect(); }
            return None;
        }
        match self.view {
            RailItem::Calendar if self.cal_on() && (focused == Some(Fid::Calendar) || self.cal.modal()) => {
                let page = self.cal.page.as_mut()?;
                if page.has_ask_pub() { return None; }
                if let Some(ed) = page.editor.as_mut().filter(|e| e.notes_focused() && !e.busy && !e.overlay_open()) {
                    let a = Area::new(ed.notes_rect, Face::Ui, tk::TEXT, scale);
                    return textin::area_ime(cx, &mut ed.notes, a);
                }
                if page.editor.is_none() && page.dlg.is_none() && page.view == crate::ui::calendar_page::View::Tasks {
                    if let Some(tp) = page.task_panel.as_mut().filter(|t| t.notes_focused() && !t.overlay_open()) {
                        let a = Area::new(tp.notes_rect, Face::Ui, tk::TEXT, scale);
                        return textin::area_ime(cx, &mut tp.notes, a);
                    }
                }
                textin::ime_rect(page, scale)
            }
            RailItem::Files if focused == Some(Fid::Files) || self.files.picker.is_some() => {
                if let Some(p) = self.files.picker.as_mut() { return textin::ime_rect(p, scale); }
                textin::ime_rect(self.files.page.as_mut()?, scale)
            }
            RailItem::Contacts if focused == Some(Fid::Contacts) => self.contacts.page.as_mut()?.ime_rect(cx, text),
            RailItem::Settings if focused == Some(Fid::Settings) => {
                let page = self.settings_page.as_mut()?;
                let zoom = page.form_text_scale();
                if page.find_focus { return textin::framed_ime(&page.find, page.find_rect).map(|r| page.window_rect(r)); }
                if let Some(a) = page.lines_area(text / zoom, scale * zoom) {
                    if let Some(l) = page.lines.as_mut().filter(|l| !l.secret()) {
                        return textin::area_ime(cx, &mut l.area, a).map(|r| page.window_rect(r));
                    }
                }
                if !page.ai_form_has_focus() { return None; }
                let id = page.form.focused_text_id()?;
                let rows = page.form.rows();
                let i = rows.iter().position(|r| r.id() == Some(id))?;
                if matches!(rows[i], mdshared_ui::settings::Row::Text { secret: true, .. }) { return None; }
                Some(page.window_rect(page.form.control_rect(i))).filter(|r| r.w > 0.0 && r.h > 0.0)
            }
            _ if self.admin_view() && (matches!(focused, Some(Fid::Admin | Fid::AdminSide)) || self.admin_modal()) => {
                let page = self.admin.page.as_mut()?;
                if let Some((ta, r, true)) = page.message_area() {
                    return textin::area_ime(cx, ta, Area::new(r, Face::Ui, tk::TEXT, scale));
                }
                textin::ime_rect(page, scale)
            }
            _ => None,
        }
    }

    /// The pages' text boxes' edit menus, over everything the window drew (the menus of the
    /// search, the composer and sign-in are drawn where they were).
    pub(super) fn draw_text_menus(&mut self, p: &mut Painter, w: f32, h: f32) {
        let pal = self.col.pal;
        let win = Rect::new(0.0, 0.0, w, h);
        if self.cal_on() {
            if let Some(page) = self.cal.page.as_mut() {
                textin::draw_menus(page, p, &pal, win);
                if let Some(ed) = page.editor.as_mut() { ed.notes.draw_menu(p, &pal, win); }
                if let Some(tp) = page.task_panel.as_mut() { tp.notes.draw_menu(p, &pal, win); }
            }
        }
        if self.view == RailItem::Files {
            if let Some(page) = self.files.page.as_mut() { textin::draw_menus(page, p, &pal, win); }
        }
        if let Some(page) = self.files.picker.as_mut() { textin::draw_menus(page, p, &pal, win); }
        if self.admin_view() {
            if let Some(page) = self.admin.page.as_mut() {
                textin::draw_menus(page, p, &pal, win);
                if let Some((ta, _, _)) = page.message_area() { ta.draw_menu(p, &pal, win); }
            }
        }
        if self.view == RailItem::Settings {
            if let Some(page) = self.settings_page.as_mut() {
                let zoom = page.form_text_scale();
                let area = Rect::new(win.x / zoom, win.y / zoom, win.w / zoom, win.h / zoom);
                let scale = p.scale;
                p.scale *= zoom;
                page.find_input.draw_menu(p, &pal, area);
                if let Some(l) = page.lines.as_mut() { l.area.draw_menu(p, &pal, area); }
                p.scale = scale;
            }
        }
    }

    /// The pointer is over a page's text box that a press would edit (the calendar's task field
    /// and note when no dialog is up): the window's own move shows the I-beam there.
    pub(super) fn text_cursor_at(&mut self, x: f32, y: f32) -> bool {
        self.cal_on() && self.cal.page.as_mut().is_some_and(|p| textin::cursor(p, x, y) == Some(mdshared_ui::cursor::Cursor::Text))
    }

    /// The automation's `textbox`: the text box with the keyboard (the shortcuts sheet's filter,
    /// a page's box, the settings search, the title row's search) as JSON: its text, caret
    /// (anchor, caret), selected text, frame and whether its edit menu is open.
    pub(super) fn textbox_state(&mut self, cx: &Cx<'_, Msg>) -> String {
        fn one<K>(s: &textin::Slot<'_, K>) -> Value {
            let f = match &s.field { textin::Field::Framed(f) => f.field(), textin::Field::Token(t, _) => t.field(), textin::Field::Bare(f, _) => &**f };
            json!({"text": f.text(), "caret": [f.caret().0, f.caret().1], "selected": f.selected_text(), "rect": [s.r.x, s.r.y, s.r.w, s.r.h], "menu": s.input.menu_open()})
        }
        fn focused<F: Fields>(page: &mut F) -> Option<Value> {
            let k = page.text_focus()?;
            page.text_slots().iter().find(|s| s.key == k).map(one)
        }
        let v = if let Some(s) = self.ov.sheet.as_mut() { focused(s) }
            else if self.cal_on() { self.cal.page.as_mut().and_then(focused) }
            else if self.admin_view() { self.admin.page.as_mut().and_then(focused) }
            else if self.view == RailItem::Files { self.files.picker.as_mut().and_then(focused).or_else(|| self.files.page.as_mut().and_then(focused)) }
            else if self.view == RailItem::Settings && self.settings_page.as_ref().is_some_and(|p| p.find_focus) {
                self.settings_page.as_mut().map(|p| { let r = p.find_rect; one(&textin::Slot { key: (), field: textin::Field::Framed(&mut p.find), input: &mut p.find_input, r }) })
            } else if self.focus.is_focused(Fid::Search) {
                let r = self.frame(cx).search.unwrap_or_default();
                Some(one(&textin::Slot { key: (), field: textin::Field::Framed(&mut self.search), input: &mut self.search_input, r }))
            } else { None };
        v.map_or_else(|| "error no text box has the keyboard".into(), |v| v.to_string())
    }

    /// A shown page's text box has its edit menu open: it has the pointer (`popup::Popups`). A
    /// page of a view not shown never counts (its menus are not drawn either).
    pub(super) fn text_menu_open(&self) -> bool {
        (self.cal_on() && self.cal.page.as_ref().is_some_and(|p| p.text_menu_open()))
            || (self.view == RailItem::Files && self.files.page.as_ref().is_some_and(|p| p.text_menu_open()))
            || (self.view == RailItem::Mail && self.files.picker.as_ref().is_some_and(|p| p.text_menu_open()))
            || (self.view == RailItem::Contacts && self.contacts.page.as_ref().is_some_and(|p| p.text_menu_open()))
            || (self.view == RailItem::Settings && self.settings_page.as_ref().is_some_and(|p| p.find_input.menu_open() || p.lines.as_ref().is_some_and(|l| l.area.menu_open())))
            || (self.admin_view() && self.admin.page.as_ref().is_some_and(|p| p.text_menu_open()))
    }

    /// The view changed (the rail, Ctrl+1..4, a notification, a worker): every text box of the
    /// views left ends its drag, closes its edit menu and cancels its timer, so nothing of a view
    /// not shown keeps the pointer (`popups().field_menu`) or wakes the window. Run after every
    /// event and before every frame.
    pub(super) fn text_view_check(&mut self, cx: &mut Cx<'_, Msg>) {
        let (was, now) = (self.text_view, self.view);
        if was == now { return; }
        self.text_view = now;
        let mut any = false;
        // the title row's search (Contacts and Settings have none, its menu would be stranded there)
        any |= self.search_input.cancel();
        let _ = cx.cancel_timer(self.search_input.timer());
        if was == RailItem::Calendar {
            if let Some(page) = self.cal.page.as_mut() {
                any |= textin::cancel(cx, page);
                if let Some(ed) = page.editor.as_mut() { any |= textin::cancel_area(cx, &mut ed.notes); }
                if let Some(tp) = page.task_panel.as_mut() { any |= textin::cancel_area(cx, &mut tp.notes); }
            }
        }
        if was == RailItem::Files {
            if let Some(page) = self.files.page.as_mut() { any |= textin::cancel(cx, page); }
        }
        if was == RailItem::Mail {
            if let Some(page) = self.files.picker.as_mut() { any |= textin::cancel(cx, page); }
            if let Some(k) = self.composer.as_mut() {
                for (_, i) in k.fields.iter_mut() { any |= i.cancel(); let _ = cx.cancel_timer(i.timer()); }
                if let Some((_, i)) = k.find.as_mut() { any |= i.cancel(); let _ = cx.cancel_timer(i.timer()); }
                if let Some(ov) = k.over.as_mut() { for (_, i) in ov.iter_mut() { any |= i.cancel(); let _ = cx.cancel_timer(i.timer()); } }
                any |= textin::cancel_area(cx, &mut k.body);
            }
        }
        if was == RailItem::Contacts {
            if let Some(page) = self.contacts.page.as_mut() { any |= page.text_cancel(cx); }
        }
        if was == RailItem::Settings {
            if let Some(page) = self.settings_page.as_mut() {
                any |= page.find_input.cancel();
                let _ = cx.cancel_timer(page.find_input.timer());
                page.form.cancel_text_pointer();
                let _ = cx.cancel_timer(super::settings_view::SETTINGS_TEXT_TIMER);
                if let Some(l) = page.lines.as_mut() { any |= textin::cancel_area(cx, &mut l.area); }
            }
        }
        if was == RailItem::Admin {
            if let Some(page) = self.admin.page.as_mut() {
                any |= textin::cancel(cx, page);
                if let Some((ta, _, _)) = page.message_area() { any |= textin::cancel_area(cx, ta); }
            }
        }
        if any { cx.request_redraw_all(); }
    }
}
