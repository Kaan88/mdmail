//! The window's side of the Stalwart admin view (the Slint app's admin area, back): whether it
//! is shown (an admin API key kept for this server and account, `crate::admin::key`; in the demo
//! `MDMAIL_DEMO_ADMIN=1` or the automation's `admin open`), the loads (`admin::fetch_section`,
//! `dashboard::load_tab` off the UI thread; the demo's `ui::demo_admin` and
//! `dashboard::demo_tab`), the two writes the Slint version had (deleting a queued message,
//! running an x:Action), the range menu, the events, and the `admin` automation command. The
//! page itself is `ui::admin_page`.
//!
//! The admin key never leaves the server and account it was entered for (`admin::key_for`); the
//! demo reaches no server at all.

use super::*;
use crate::ui::admin_page::{Act, Nav, Page};
use crate::ui::demo_admin;
use mdshared_ui::textarea::{Area, Outcome as AreaOutcome};

/// The view's state in the window.
#[derive(Default)]
pub(super) struct AdminUi {
    pub page: Option<Page>,
    /// An admin key is kept for the live session (read at its start and when Settings closes).
    pub key: bool,
    /// The demo's admin is on (`MDMAIL_DEMO_ADMIN=1`, or the automation's `admin open`).
    pub demo_on: bool,
    /// Bumped by every load: an answer for an older one is dropped.
    gen: u64,
    /// The automation holds the page in its skeleton (`admin skeleton`).
    hold: bool,
}

/// A held Enter, Space or Delete (a key repeat): the admin view takes it and does nothing.
fn held_answer(name: Option<&KeyName>, repeat: bool) -> bool {
    repeat && matches!(name, Some(KeyName::Enter | KeyName::Delete | KeyName::Space))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_never_answer() {
        assert!(held_answer(Some(&KeyName::Enter), true));
        assert!(held_answer(Some(&KeyName::Delete), true));
        assert!(!held_answer(Some(&KeyName::Enter), false), "the first press answers");
        assert!(!held_answer(Some(&KeyName::Down), true), "a held arrow still moves");
        assert!(!held_answer(None, true));
    }
}

/// What a load brought.
enum Loaded { Dash(Vec<crate::dashboard::DashRow>, String), Table(crate::admin::AdminPage) }

impl Shell {
    /// The rail shows Admin: a live session with an admin key, or the demo's admin.
    pub(super) fn admin_on(&self) -> bool {
        match &self.session {
            Session::Live { .. } => self.admin.key,
            Session::Demo { .. } => self.admin.demo_on || std::env::var("MDMAIL_DEMO_ADMIN").is_ok_and(|v| v == "1"),
            _ => false,
        }
    }

    /// The admin view is the screen.
    pub(super) fn admin_view(&self) -> bool { self.view == RailItem::Admin && self.admin.page.is_some() && !self.signed_out() }

    /// Reads again whether an admin key is kept (a session came up, Settings closed). Without
    /// one the view and the rail's button go.
    pub(super) fn admin_recheck(&mut self) {
        // the key for this session's own server and account, as every request reads it
        self.admin.key = match &self.session { Session::Live { client, .. } => !crate::admin::key_for(client).is_empty(), _ => false };
        if !self.admin_on() {
            self.admin.page = None;
            if self.view == RailItem::Admin { self.view = RailItem::Mail; }
        }
    }

    /// Another session or account: nothing of the last one's server is kept.
    pub(super) fn admin_reset(&mut self) {
        self.admin.page = None;
        self.admin.gen += 1;
        self.admin.key = false;
        self.admin.hold = false;
        demo_admin::reset();
        if self.view == RailItem::Admin { self.view = RailItem::Mail; }
    }

    /// The rail's Admin.
    pub(super) fn open_admin(&mut self, cx: &mut Cx<'_, Msg>) {
        // leaving Settings reads the key again: it may have just been removed there
        let notice = self.leave_settings_notice();
        if !self.admin_on() {
            if let Some(notice) = notice { self.status = notice; }
            return;
        }
        self.set_view(cx, RailItem::Admin);
        self.search.clear();
        self.status.clear();
        if self.admin.page.is_none() {
            let mut p = Page::new();
            p.host = self.admin_host();
            if matches!(self.session, Session::Demo { .. }) { p.queue_n = Some(demo_admin::queue_len()); }
            self.admin.page = Some(p);
            self.admin_load();
        }
        if let Some(notice) = notice { self.status = notice; }
        self.focus.focus(Fid::Admin);
    }

    fn admin_host(&self) -> String {
        match &self.session {
            Session::Live { client, .. } => client.base.split("://").last().unwrap_or("").split('/').next().unwrap_or("").to_string(),
            Session::Demo { .. } => demo_admin::HOST.to_string(),
            _ => String::new(),
        }
    }

    /// Reads the page shown, off the UI thread (the demo's after its artificial delay, if any).
    pub(super) fn admin_load(&mut self) {
        let Some(p) = self.admin.page.as_mut() else { return };
        p.begin_load();
        self.admin.gen += 1;
        let gen = self.admin.gen;
        let (nav, sub, range) = (p.nav, p.sub.clone(), p.range);
        let h12 = crate::settings::h12();
        if self.admin.hold { return; }
        match &self.session {
            Session::Demo { .. } => {
                let now = if self.demo_now > 0 { self.demo_now } else { chrono::Utc::now().timestamp() };
                let get = move || match nav {
                    Nav::Dash(t) => Loaded::Dash(crate::dashboard::demo_tab(t, range, h12, now), String::new()),
                    _ => Loaded::Table(demo_admin::section(nav.section(), &sub)),
                };
                let lat = super::preload::demo_latency();
                if lat.is_zero() {
                    let l = get();
                    self.admin_landed(Ok(l));
                } else {
                    std::thread::spawn(move || {
                        std::thread::sleep(lat);
                        let l = get();
                        post::hop(move |sh, cx| { if sh.admin.gen == gen { sh.admin_landed(Ok(l)); cx.request_redraw_all(); } });
                    });
                }
            }
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = match nav {
                        Nav::Dash(t) => { let (rows, info) = crate::dashboard::load_tab(&c, t, range, h12); Ok(Loaded::Dash(rows, info)) }
                        _ => crate::admin::fetch_section(&c, nav.section(), &sub).map(Loaded::Table),
                    };
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) || sh.admin.gen != gen { return; }
                        sh.admin_landed(res);
                        cx.request_redraw_all();
                    });
                });
            }
            _ => {}
        }
    }

    fn admin_landed(&mut self, res: Result<Loaded, String>) {
        let Some(p) = self.admin.page.as_mut() else { return };
        match res {
            Ok(Loaded::Dash(rows, info)) => {
                // the dashboard's status line: no metrics, or why there are none (the layout stays)
                let failed = !info.is_empty() && !info.starts_with("No metrics");
                p.set_dash(rows, if failed { String::new() } else { info.clone() });
                if failed { p.set_error(info); }
            }
            Ok(Loaded::Table(t)) => p.set_table(t),
            Err(e) => p.set_error(e),
        }
    }

    /// The page's ask.
    fn admin_act(&mut self, cx: &mut Cx<'_, Msg>, act: Act) {
        match act {
            Act::None | Act::Unused => {}
            Act::Redraw => {}
            Act::Load => self.admin_load(),
            Act::Say(s) => self.status = s.as_warning(),
            Act::RangeMenu(r) => {
                let now = self.admin.page.as_ref().map_or(1, |p| p.range);
                let items: Vec<MarkedItem<Pick>> = crate::dashboard::RANGES.iter().enumerate()
                    .map(|(i, l)| Item::new(Pick::Admin(i as u8), *l).checked(i == now).into()).collect();
                let mut m = Menu::new_marked(items, r.x, r.bottom(), false).min_width(r.w.max(170.0)).around(r);
                m.set_high_contrast(cx.high_contrast());
                self.menu = Some(m.into());
            }
            Act::Delete(id) => self.admin_delete(id),
            Act::Run(id, values) => self.admin_run(id, values),
            Act::Details(id) => self.admin_details(id),
            Act::Copy(text) => {
                self.status = if crate::platform::copy_text(&text) { Status::success("Copied") } else { "Could not copy to the clipboard.".as_warning() };
            }
            // the admin key's one home: Settings > Password & sign-in > Stalwart admin
            Act::KeySettings => { self.open_settings_at(cx, Some(crate::settings::page::SECURITY)); return; }
        }
        cx.request_redraw_all();
    }

    /// A range picked in the range menu.
    pub(super) fn admin_range(&mut self, cx: &mut Cx<'_, Msg>, i: u8) {
        if let Some(p) = self.admin.page.as_mut() { p.range = (i as usize).min(3); }
        self.admin_load();
        cx.request_redraw_all();
    }

    /// Deletes a queued message (cancels its delivery), then reads the queue again.
    fn admin_delete(&mut self, id: String) {
        match &self.session {
            Session::Demo { .. } => {
                self.status = if demo_admin::delete_queued(&id) { "Message deleted from the queue".into() } else { "That message is no longer in the queue.".as_warning() };
                if let Some(p) = self.admin.page.as_mut() { p.queue_n = Some(demo_admin::queue_len()); p.sel = None; }
                self.admin_load();
            }
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = crate::admin::delete_queued(&c, &id);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        sh.status = match res { Ok(()) => Status::success("Message deleted from the queue"), Err(e) => Status::error(format!("Could not delete the message: {e}")) };
                        // the queue is read again even when the view was left meanwhile, so a
                        // deleted row never stays on it
                        if let Some(p) = sh.admin.page.as_mut() { p.sel = None; }
                        if sh.admin.page.is_some() { sh.admin_load(); }
                        cx.request_redraw_all();
                    });
                });
            }
            _ => {}
        }
    }

    /// Reads a row's details (a domain's DNS records, a queued message's delivery) into its dialog.
    fn admin_details(&mut self, id: String) {
        match &self.session {
            Session::Demo { .. } => {
                let res = demo_admin::details(&id);
                if let Some(p) = self.admin.page.as_mut() { p.action_done(&id, res); }
            }
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = crate::admin::fetch_details(&c, &id);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        if let Some(p) = sh.admin.page.as_mut() { p.action_done(&id, res); }
                        cx.request_redraw_all();
                    });
                });
            }
            _ => {}
        }
    }

    /// Runs an action (asked first by the page), then shows what it answered.
    fn admin_run(&mut self, id: String, values: std::collections::HashMap<String, String>) {
        match &self.session {
            Session::Demo { .. } => {
                // the demo runs nothing: a moment of "Running", then its made-up answer
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(400));
                    let res = demo_admin::run_action(&id);
                    post::hop(move |sh, cx| { if let Some(p) = sh.admin.page.as_mut() { p.action_done(&id, res); } cx.request_redraw_all(); });
                });
            }
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = crate::admin::execute_action(&c, &id, &values);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        if let Some(p) = sh.admin.page.as_mut() { p.action_done(&id, res); }
                        cx.request_redraw_all();
                    });
                });
            }
            _ => {}
        }
    }

    /// The admin dialog is up (modal over the window).
    pub(super) fn admin_modal(&self) -> bool { self.admin_view() && self.admin.page.as_ref().is_some_and(|p| p.popup_open()) }

    /// The admin view's events; false for what is not its.
    pub(super) fn admin_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.admin_view() { return false; }
        let f = self.frame(cx);
        let side = if self.folded() { f.content } else { f.side };
        let area = Rect::new(side.x, f.content.y, f.content.right() - side.x, f.content.h);
        let scale = cx.scale();
        let modal = self.admin_modal();
        // the dialog's message box: the toolkit's text area, given its events first (after the
        // fields' edit menus, drags and Shift+F10, `ui::textin`)
        if modal {
            let Some(page) = self.admin.page.as_mut() else { return false };
            if crate::ui::textin::before(cx, page, true, event) { cx.request_redraw_all(); return true; }
            if let Some((ta, r, on)) = page.message_area() {
                match ta.on_event(cx, Area::new(r, Face::Ui, 13.0, scale), on, event) {
                    AreaOutcome::Focus => { page.focus_message(); cx.request_redraw_all(); return true; }
                    o if o.taken() => { cx.request_redraw_all(); return true; }
                    _ => {}
                }
            }
        }
        let keys_here = self.focus.focused() == Some(Fid::Admin);
        let side_keys = self.focus.focused() == Some(Fid::AdminSide);
        let folded = self.folded();
        let Some(page) = self.admin.page.as_mut() else { return false };
        // the sidebar's search box: its menu, drags and Shift+F10 (`ui::textin`), then its typing
        if !modal && !folded {
            let keyed = side_keys && page.search_focus;
            if crate::ui::textin::before(cx, page, keyed, event) { cx.request_redraw_all(); return true; }
            if keyed && matches!(event, Event::Key(_) | Event::Text(_)) {
                let r = page.search_rect;
                match page.search.on_event_pass(cx, &mut page.search_in, r, true, event) {
                    FieldOutcome::Edited => { page.search_changed(); cx.request_redraw_all(); return true; }
                    o if o.taken() => { cx.request_redraw_all(); return true; }
                    _ => {}
                }
                if let Event::Key(ref k) = *event {
                    if let Some(name) = k.name.clone().filter(|n| !matches!(n, KeyName::F(_))) {
                        let act = page.search_key(&name, k.mods);
                        if act != Act::Unused {
                            if !page.search_focus { self.focus.focus(Fid::AdminSide); }
                            self.admin_act(cx, act);
                            return true;
                        }
                    }
                }
            }
        }
        let Some(page) = self.admin.page.as_mut() else { return false };
        let act = match *event {
            Event::PointerMove { x, y } => {
                if page.pointer_move(x, y) { cx.request_redraw_all(); }
                let mine = modal || area.contains(x, y);
                // the I-beam over the action form's fields
                if mine { cx.set_cursor(crate::ui::textin::cursor(page, x, y).unwrap_or(Cursor::Default)); }
                return mine;
            }
            // Escape, a lost press or focus let go of a held button without acting
            Event::Key(ref k) if k.name == Some(KeyName::Escape) && page.cancel_press() => { cx.request_redraw_all(); return true; }
            Event::PressLost { .. } | Event::Focus(false) => {
                if page.cancel_press() { cx.request_redraw_all(); return true; }
                return false;
            }
            Event::Press { x, y, button: Button::Left, clicks } if modal || area.contains(x, y) => {
                self.status.clear();
                if !modal {
                    let to_side = !folded && f.side.contains(x, y);
                    self.focus.focus(if to_side { Fid::AdminSide } else { Fid::Admin });
                    self.focus.pointer_used();
                }
                // a press on an action form's field: the caret goes where it lands
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                let a = page.press(x, y, clicks.min(3) as u8);
                crate::ui::textin::after_press(cx, page, at, true, event);
                a
            }
            // a right press on an action form's field: its edit menu
            Event::Press { x, y, button: Button::Right, .. } if (modal || !folded) && crate::ui::textin::Fields::text_at(&*page, x, y).is_some() => {
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                // the search box's edit menu: the box takes the keyboard first
                if !modal { self.focus.focus(Fid::AdminSide); self.focus.pointer_used(); }
                let a = page.press(x, y, 1);
                crate::ui::textin::after_press(cx, page, at, true, event);
                a
            }
            Event::Press { .. } if modal => return true,
            Event::Press { x, y, .. } if area.contains(x, y) => return true,
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release(x, y);
                if a == Act::None && !modal && !area.contains(x, y) { return false; }
                a
            }
            Event::Wheel { dy, .. } if modal => { let _ = dy; return true; }
            Event::Wheel { dy, .. } if area.contains(self.pointer.0, self.pointer.1) => {
                if page.wheel(-dy) { cx.request_redraw_all(); }
                return true;
            }
            // a held Enter or Delete repeats: never a second answer (it would run an action or
            // delete a queued message), as the other dialogs and chord keys have it
            Event::Key(ref k) if (modal || keys_here || side_keys) && held_answer(k.name.as_ref(), k.repeat) => return true,
            Event::Key(ref k) if modal => {
                let Some(name) = k.name.clone() else { return true };
                page.dialog_key(&name, k.mods, k.text.as_deref())
            }
            Event::Text(ref t) if modal => {
                let Some(c) = t.chars().next() else { return true };
                page.dialog_key(&KeyName::Char(c), Mods::default(), Some(t))
            }
            Event::Key(ref k) if side_keys => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                page.side_on = true;
                let a = page.side_key(&name);
                // Up from the first page: the keyboard goes to the search box
                if page.search_focus { page.side_on = false; }
                a
            }
            Event::Key(ref k) if keys_here => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                if name == KeyName::Escape && !self.status.is_empty() { self.status.clear(); cx.request_redraw_all(); return true; }
                page.key(&name, k.mods)
            }
            Event::Text(_) if modal => return true,
            _ => return modal && matches!(event, Event::Key(_) | Event::Text(_)),
        };
        if act == Act::Unused { return false; }
        self.admin_act(cx, act);
        true
    }

    /// The admin view in the content area (and its sidebar).
    pub(super) fn draw_admin(&mut self, p: &mut Painter, f: &Frame, focused: bool) {
        let m = self.m;
        let side = if self.folded() { Rect::default() } else { f.side };
        let side_on = focused && self.focus.is_focused(Fid::AdminSide);
        let col = self.col;
        if let Some(page) = self.admin.page.as_mut() {
            // the sidebar lost the keyboard (F6, Shift+Tab, the rail, the page): its row mark and the search box's go
            if !side_on { page.side_left(); }
            page.draw(p, &col, side, f.content, &m, side_on);
        }
    }

    /// The action dialog, over everything.
    pub(super) fn draw_admin_dialog(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        if !self.admin_view() { return; }
        let (w, h) = cx.size();
        let pal = self.col.pal;
        let m = self.m;
        if let Some(page) = self.admin.page.as_mut() { page.draw_dialog(p, &pal, &m, w, h, cx.focused()); }
    }

    /// `admin open [PAGE [SUB]]|go PAGE [SUB]|range N|select N|delete|run ACTION|ok|cancel|skeleton|state|off`
    /// (automation): the admin view for the shots and the tests. In the demo `open` turns the
    /// demo's admin on; a live session needs its key.
    pub(super) fn admin_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let mut it = rest.split_whitespace();
        let sub = it.next().unwrap_or("state");
        let a1 = it.next().unwrap_or("");
        let a2 = it.next().unwrap_or("");
        if sub == "open" || sub == "go" {
            if matches!(self.session, Session::Demo { .. }) { self.admin.demo_on = true; }
            if !self.admin_on() { return "no admin key for this session".into(); }
            if self.view != RailItem::Admin { self.open_admin(cx); }
            if !a1.is_empty() {
                let Some(n) = Nav::parse(a1) else { return format!("no admin page {a1}") };
                if let Some(p) = self.admin.page.as_mut() { p.go(n, a2); }
                self.admin_load();
            }
            cx.request_redraw_all();
            return self.admin_state();
        }
        if sub == "off" && matches!(self.session, Session::Demo { .. }) {
            self.admin.demo_on = false;
            self.admin_recheck();
            cx.request_redraw_all();
            return "ok".into();
        }
        if !self.admin_view() { return "no admin view (admin open)".into(); }
        let act = {
            let page = self.admin.page.as_mut().unwrap();
            match sub {
                "state" => return self.admin_state(),
                "range" => match a1.parse::<usize>() { Ok(i) if i < 4 => { page.range = i; Act::Load } _ => return "usage: admin range 0..3".into() },
                "select" => match a1.parse::<usize>() { Ok(i) if i < page.table.rows.len() => { page.sel = Some(i); Act::Redraw } _ => return "usage: admin select N (a row)".into() },
                "delete" => page.delete_selected(),
                "run" => match page.table.rows.iter().position(|r| r.id == a1) { Some(i) => { page.sel = Some(i); page.open_action(i) } None => return format!("no action {a1}") },
                "ok" => page.dialog_key(&KeyName::Enter, Mods::default(), None),
                "cancel" => page.dialog_key(&KeyName::Escape, Mods::default(), None),
                "type" => { for c in rest.splitn(2, ' ').nth(1).unwrap_or("").chars() { page.dialog_key(&KeyName::Char(c), Mods::default(), Some(&c.to_string())); } Act::Redraw }
                "tab" => page.dialog_key(&KeyName::Tab, Mods::default(), None),
                "tls" => page.press_hit(crate::ui::admin_page::Hit::Tls),
                // `\n` in the text is a line break (the channel is one line)
                "message" => page.set_message(rest.splitn(2, ' ').nth(1).unwrap_or("").replace("\\n", "\n").as_str()),
                "hover" => match (a1.parse::<f32>(), a2.parse::<f32>()) { (Ok(x), Ok(y)) => { page.pointer_move(x, y); Act::Redraw } _ => return "usage: admin hover X Y".into() },
                "skeleton" => {
                    // the page held in its skeleton (the loading shots), until `admin refresh`
                    self.admin.hold = true;
                    page.begin_load();
                    page.dash.clear();
                    page.table.rows.clear();
                    Act::Redraw
                }
                "refresh" => { self.admin.hold = false; Act::Load }
                _ => return "usage: admin open [PAGE [SUB]]|go PAGE [SUB]|range N|select N|delete|run ACTION|ok|cancel|type TEXT|tab|tls|message TEXT|hover X Y|skeleton|refresh|state|off".into(),
            }
        };
        self.admin_act(cx, act);
        self.admin_state()
    }

    fn admin_state(&self) -> String {
        let Some(p) = self.admin.page.as_ref() else { return json!({"admin": false}).to_string() };
        json!({
            "view": self.view == RailItem::Admin,
            "page": p.nav.id(),
            "sub": p.sub,
            "range": p.range,
            "loading": p.loading,
            "error": p.error,
            "rows": p.table.rows.len(),
            "panels": p.dash.iter().map(|r| r.cols.iter().map(|c| c.panels.len()).sum::<usize>()).sum::<usize>(),
            "selected": p.sel,
            "confirm": p.confirm,
            "dialog": p.dialog.as_ref().map(|d| d.stage()),
            "status": self.status,
        }).to_string()
    }
}
