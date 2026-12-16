//! The command palette (Ctrl+K) and the keyboard shortcuts sheet (`?`): the shell's two modal
//! overlays. The palette is the toolkit's (`mdshared_ui::palette`): one card with a query box and
//! ranked entries; this file gives it the entries (the commands of `crate::palette`, the folders
//! and the contacts) and runs what is chosen. The sheet is drawn here from `crate::shortcuts`'
//! help tables (`help_rows`), the same tables the key handler's tests hold to the real keys.
//!
//! Bulwark: components/command-palette/command-palette.tsx, components/keyboard-shortcuts-modal.tsx;
//! mockups mail-command-palette.html and mail-shortcuts.html.

use crate::ui::tokens as tk;
use super::*;
use crate::contacts;
use crate::gsearch::{self, Hit as SearchHit, Scope};
use crate::palette as cmds;
use crate::shortcuts as keys;
use mdshared_ui::overlay;
use mdshared_ui::palette::{Entry as PEntry, Outcome as PO, Palette as TPalette};
use mdshared_ui::textfield::{FieldColors, FieldHit, FieldInput, TextField};
use crate::ui::textin::{self, Field, Slot};

/// What an entry of the palette does (the toolkit hands back its number).
#[derive(Clone, Debug, PartialEq)]
enum PAct {
    Cmd(String),
    Folder(String),
    Contact(String),
    Hit(SearchHit),
}

/// The host timer of the palette query box's drag (edge scrolling) and its menu's submenu delay.
pub(super) const PALETTE_TIMER: &str = "mdmail.field.palette";
const GLOBAL_SEARCH_TIMER: &str = "mdmail.field.palette.search";

#[derive(Default)]
struct GlobalSearch {
    request: Arc<()>,
    pending: usize,
    failed: usize,
    hits: Vec<SearchHit>,
}

/// The open palette.
pub(super) struct PaletteHost {
    w: TPalette,
    acts: Vec<PAct>,
    /// How many contacts the entries were made from (they fill in when the Contacts load lands).
    contacts_seen: usize,
    mail_target: Option<(bool, Vec<String>)>,
    global: Option<GlobalSearch>,
}

/// Everything the open palette draws: its card with the fade's reach, and the query box's edit menu.
fn palette_bounds(w: &TPalette) -> Rect {
    let card = w.presence_bounds();
    w.edit_menu_bounds().map_or(card, |m| crate::ui::fx::union(card, m))
}

/// What the sheet's pointer can hit.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SheetHit { Tab(usize), Close, Field }

/// The open shortcuts sheet.
pub(super) struct Sheet {
    tab: usize,
    filter: TextField,
    /// The pointer's editing of the filter (`ui::textin`) and where its text was last drawn.
    filter_in: FieldInput,
    filter_hit: FieldHit,
    scroll: f32,
    hits: Vec<(SheetHit, Rect)>,
    hover: Option<SheetHit>,
    /// The tab or Close a press is on, until the release.
    press: crate::ui::press::Press<SheetHit>,
    /// The body's visible rectangle (the wheel's).
    body: Rect,
    /// The card as last drawn (a press outside it closes the sheet).
    card: Rect,
    content_h: f32,
}

/// What the overlays keep: the palette, the sheet, the notification centre.
#[derive(Default)]
pub(super) struct Overlays {
    pub pal: Option<PaletteHost>,
    pub sheet: Option<Sheet>,
    pub centre: Option<super::centre::Centre>,
    pub approval_notice: Option<Rect>,
    pub tooltip: Option<Rect>,
    pub drop_refusal: Option<Rect>,
    overlay_presses: Vec<(Button, Target)>,
    /// The sign-in form is the one "Add account" opened (Escape goes back).
    pub adding: bool,
}

impl Overlays {
    /// A modal overlay is up (it has the keyboard and every press).
    pub fn modal(&self) -> bool { self.pal.is_some() || self.sheet.is_some() }
}

#[cfg(test)]
mod mail_pointer_tests {
    use super::*;

    #[test]
    fn r4_1_refusal_owns_clicks_above_a_context_menu_and_a_page() {
        use crate::ui::window::reading::Cmd;
        use mdshared_ui::submenu::MarkedNode;
        for (width, height) in [(520, 480), (620, 620)] {
            let mut shell = Shell::new(true);
            let mut bmp = mdshared_text::Bitmap::new(width, height);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let (w, h) = (width as f32, height as f32);
            shell.file_drop.refusal = Some("Close the open menu first, then drop the files again.");
            shell.draw_file_drop_refusal(&mut p, w, h);
            let mut menu = winmenu::WinMenu::tree(vec![MarkedNode::submenu(Item::new(Pick::Do(Cmd::Tag), "Tag"), vec![
                MarkedNode::new(Item::new(Pick::Do(Cmd::Mail("archive".into())), "Archive")),
            ])], (160.0, h - 48.0), 180.0, false);
            menu.place(&mut p, Rect::new(0.0, 0.0, w, h), mdshared_ui::menu::Look::ROUNDED, false);
            let row = menu.root().row_rect(0);
            let (x, y) = (row.cx(), row.cy());
            assert!(shell.ov.drop_refusal.unwrap().contains(x, y), "{row:?}");
            shell.menu = Some(menu);
            let press = Event::Press { x, y, button: Button::Left, clicks: 1 };
            let release = Event::Release { x, y, button: Button::Left };
            let armed = shell.overlay_pointer(&press, None);
            shell.file_drop.refusal = None;
            let released = shell.overlay_pointer(&release, None);
            if released.is_none() { shell.menu.as_mut().unwrap().release(x, y); }
            assert_eq!(shell.menu.as_ref().unwrap().depth_open(), 1, "the covered submenu opened at {w}×{h}");
            assert_eq!((armed, released), (Some(None), Some(None)));

            shell.menu = None;
            shell.file_drop.refusal = Some("Close the open menu first, then drop the files again.");
            shell.draw_file_drop_refusal(&mut p, w, h);
            for event in [press, Event::Release { x, y: y - 100.0, button: Button::Left }] {
                assert_eq!(shell.overlay_pointer(&event, None), Some(None));
            }
        }
    }

    #[test]
    fn r3_2_file_drop_refusal_blocks_clicks_over_mail() {
        let mut shell = Shell::new(true);
        shell.file_drop.refusal = Some("Drop files onto an open draft to attach them.");
        let mut bmp = mdshared_text::Bitmap::new(620, 620);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let r = shell.file_drop_refusal_rect(&mut p, 620., 620.).unwrap();
        shell.draw_file_drop_refusal(&mut p, 620., 620.);
        let press = Event::Press { x: r.cx(), y: r.cy(), button: Button::Left, clicks: 1 };
        assert_eq!(shell.overlay_pointer(&press, None), Some(None));
        shell.file_drop.refusal = None;
        let release = Event::Release { x: r.cx(), y: r.cy(), button: Button::Left };
        assert_eq!(shell.overlay_pointer(&release, None), Some(None));
        assert_eq!(shell.overlay_pointer(&press, None), None);
    }

    #[test]
    fn r3_2_transfer_progress_body_blocks_clicks_over_mail() {
        let mut shell = Shell::new(true);
        shell.preview_transfer(super::super::mail_transfer::JobKind::Export);
        let card = Rect::new(256., 64., 340., 66.);
        let cancel = Rect::new(518., 75., 66., 30.);
        let transfer = Some((card, cancel));
        let press = |x, y| Event::Press { x, y, button: Button::Left, clicks: 1 };
        assert_eq!(shell.overlay_pointer(&press(card.cx(), card.cy()), transfer), Some(None));
        assert_eq!(shell.overlay_pointer(&Event::Release { x: 400., y: 500., button: Button::Left }, None), Some(None));
        assert_eq!(shell.overlay_pointer(&press(cancel.cx(), cancel.cy()), transfer), None);
    }
}

impl Shell {
    fn drop_refusal_at(&self, x: f32, y: f32) -> bool {
        self.file_drop.refusal.is_some() && self.ov.drop_refusal.is_some_and(|r| r.contains(x, y))
    }

    pub(super) fn painted_overlay_target(&self, x: f32, y: f32, transfer: Option<(Rect, Rect)>) -> Option<Target> {
        // Front to back, in the reverse order of the shell's paint. The drop refusal is
        // painted after menus, popovers and dialogs. The other notices are beneath them.
        if self.drop_refusal_at(x, y) { return Some(Target::OverlayBody); }
        if self.popups().over(x, y) || self.centre_rect_now().contains(x, y) || self.modal_open() || self.cal_modal() { return None; }
        if self.ov.tooltip.is_some_and(|r| r.contains(x, y)) { return Some(Target::OverlayBody); }
        if let Some((_, cancel)) = transfer.filter(|(card, _)| card.contains(x, y)) {
            return (!cancel.contains(x, y)).then_some(Target::OverlayBody);
        }
        // Calendar's open More menu sits above the toasts (#66)
        if self.cal_on() && self.cal.page.as_ref().is_some_and(|p| p.more_contains(x, y)) { return None; }
        self.toast_at(x, y).or_else(|| self.hidden_approval_hit(x, y).then_some(Target::OverlayBody))
    }

    /// Own the whole button sequence, even when a toast expires or the pointer leaves its card.
    pub(super) fn overlay_pointer(&mut self, event: &Event, transfer: Option<(Rect, Rect)>) -> Option<Option<Target>> {
        match *event {
            Event::Focus(false) => self.ov.overlay_presses.clear(),
            Event::Press { x, y, button, .. } => {
                self.ov.overlay_presses.retain(|(held, _)| *held != button);
                let target = self.painted_overlay_target(x, y, transfer)?;
                self.ov.overlay_presses.push((button, target));
                return Some(None);
            }
            Event::Release { x, y, button } => {
                let hit = self.painted_overlay_target(x, y, transfer);
                let Some(i) = self.ov.overlay_presses.iter().position(|(held, _)| *held == button) else {
                    // The release is over a different element than the press. Neither can
                    // activate: the new overlay never received the press.
                    return hit.map(|_| None);
                };
                let (_, pressed) = self.ov.overlay_presses.swap_remove(i);
                let action = (button == Button::Left && !matches!(pressed, Target::OverlayBody | Target::ToastBody(_))
                    && hit == Some(pressed)).then_some(pressed);
                return Some(action);
            }
            Event::PressLost { button } => {
                let i = self.ov.overlay_presses.iter().position(|(held, _)| *held == button)?;
                self.ov.overlay_presses.swap_remove(i);
                return Some(None);
            }
            Event::PointerMove { .. } if !self.ov.overlay_presses.is_empty() => return Some(None),
            Event::PointerMove { x, y } if self.drop_refusal_at(x, y) => return Some(None),
            Event::Wheel { .. } if self.painted_overlay_target(self.pointer.0, self.pointer.1, transfer).is_some() => return Some(None),
            _ => {}
        }
        None
    }
}

/// The sheet's tab for a rail view (Mail, Calendar, Contacts, Files; the rest show Mail's).
fn tab_of(view: RailItem) -> usize {
    match view { RailItem::Calendar => 1, RailItem::Contacts => 2, RailItem::Files => 3, _ => 0 }
}

/// The palette's app number for a view (`palette::Ctx::app`).
fn app_of(view: RailItem) -> i32 { tab_of(view) as i32 }

impl Shell {
    // ---------------- the palette ----------------

    /// The commands the palette offers where the user is.
    fn palette_ctx(&self) -> cmds::Ctx {
        let from_list = self.mail_commands_use_list();
        let cur = self.targets(from_list);
        let message = super::reading::menu_message(&cur, mail::email, self.rx.msg.as_deref());
        // the labels say what the commands do: the list's first row as a whole (`row_view`), or
        // the reader's scope (a whole group, the ring's card) as its toolbar reads it
        let scope = if from_list { None } else { self.reader_scope() };
        let (flagged, unread) = match &scope {
            Some(scope) => { let (f, u, _) = self.scope_state(scope); (f, u) }
            None => {
                let row = cur.first().and_then(|i| mail::row_view(i));
                (row.as_ref().is_some_and(|m| crate::thread_rows::any_keyword(m, "$flagged")), row.as_ref().is_some_and(crate::thread_rows::unread))
            }
        };
        let role = self.acting_role(&cur);
        let settings_open = self.view == RailItem::Settings && self.settings_page.is_some();
        let settings_tabs: Vec<(String, String)> = self.settings_page.as_ref()
            .map(|p| p.tabs.iter().map(|t| (t.id.clone(), t.label.clone())).collect()).unwrap_or_default();
        let live_has = |cap: &str| match &self.session { Session::Live { client, .. } => client.has(cap), _ => true };
        cmds::Ctx {
            app: app_of(self.view),
            settings_open,
            settings_tab: self.settings_page.as_ref().map(|p| p.tab_id().to_string()).unwrap_or_default(),
            settings_tabs,
            has_mail: message.is_some(),
            mail_many: cur.len() > 1,
            // a whole similar-emails group: the reader's "All N", or a group's row in the list
            mail_group: match &scope {
                Some(scope) => matches!(scope, super::reading::ReaderScope::Group { .. }),
                None => cur.len() == 1 && mail::similar_row_size(&cur[0]).is_some(),
            },
            conversation: self.reader_shown() && self.reader.conv.is_some(),
            mail_unread: unread,
            mail_flagged: flagged,
            in_junk: role == "junk",
            cal_view: self.cal.page.as_ref().map_or(0, |p| p.view as i32),
            tasks_enabled: settings::bool_pref("enableCalendarTasks", true),
            in_trash: self.view == RailItem::Files && self.files.page.as_ref().is_some_and(|p| p.in_trash()),
            calendars: live_has("urn:ietf:params:jmap:calendars"),
            contacts: live_has("urn:ietf:params:jmap:contacts"),
            files: live_has("urn:ietf:params:jmap:filenode"),
            admin: self.admin_on(),
            dark: self.dark(),
            single_keys: settings::bool_pref("singleKeyShortcuts", true),
            accounts: self.accounts.iter().map(|a| (a.login.key.clone(), a.email.clone())).collect(),
            account: self.accounts.get(self.active).map(|a| a.login.key.clone()).unwrap_or_default(),
        }
    }

    /// The entries: the commands in their groups, then the folders, then the contacts.
    fn palette_entries(&self) -> (Vec<PEntry>, Vec<PAct>, Vec<(u8, String)>) {
        let mut entries = vec![];
        let mut acts = vec![];
        let mut groups: Vec<(u8, String)> = vec![];
        let group_of = |name: &str, groups: &mut Vec<(u8, String)>| -> u8 {
            match groups.iter().find(|(_, g)| g == name) {
                Some((n, _)) => *n,
                None => { let n = groups.len() as u8; groups.push((n, name.to_string())); n }
            }
        };
        let from_list = self.mail_commands_use_list();
        let targets = self.targets(from_list);
        let folder = self.mail_action_folder();
        for mut c in cmds::commands(&self.palette_ctx()) {
            if folder == mail::SEARCH && matches!(c.id.as_str(), "mail:archive" | "mail:delete") {
                let action = if c.id == "mail:archive" { super::reading::SLOT } else { "delete" };
                let error = if from_list { self.list_action_error(&targets, action) }
                    else { self.shared_action_error(&targets, action, folder) };
                if error.is_some() { continue; }
                if action == super::reading::SLOT {
                    if let Some((_, label)) = self.archive_slot(&targets, folder, from_list) { c.label = label.into(); }
                }
            }
            let g = group_of(&c.group, &mut groups);
            entries.push(PEntry::new(entries.len() as u32, c.label.clone()).icon(path_of(c.icon)).hint(c.shortcut.clone()).group(g));
            acts.push(PAct::Cmd(c.id));
        }
        if self.has_folders() {
            let g = group_of("Folders", &mut groups);
            for f in mail::folder_rows() {
                entries.push(PEntry::new(entries.len() as u32, f.name.clone()).icon(folder_icon(&f.icon)).hint(if f.unread > 0 { format!("{} unread", f.unread) } else { String::new() }).group(g));
                acts.push(PAct::Folder(f.id));
            }
        }
        let cards = contacts::cards();
        if !cards.is_empty() {
            let g = group_of("Contacts", &mut groups);
            for c in cards.iter().take(500) {
                let name = contacts::display_name(c);
                if name.trim().is_empty() { continue; }
                let email = c["emails"].as_object().and_then(|m| m.values().next()).and_then(|e| e["address"].as_str()).unwrap_or("").to_string();
                entries.push(PEntry::new(entries.len() as u32, name).icon(icons::USER).hint(email).group(g));
                acts.push(PAct::Contact(c["id"].as_str().unwrap_or("").to_string()));
            }
        }
        (entries, acts, groups)
    }

    /// Ctrl+K: opens the palette, or closes it when it is open.
    pub(super) fn palette_toggle(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.ov.pal.is_some() { self.ov.pal = None; return cx.request_redraw_all(); }
        if self.signed_out() || self.modal_open() || self.cal_modal() || self.menu.is_some() { return; }
        self.ov.sheet = None;
        self.ov.centre = None;
        self.contacts_prime();
        let (entries, acts, groups) = self.palette_entries();
        let mut w = TPalette::new();
        w.set_undo(true);
        w.set_placeholder("Type a command or search\u{2026}");
        w.set_groups(groups);
        w.set_entries(entries);
        w.set_footer(None);
        w.open("");
        self.ov.pal = Some(PaletteHost {
            w, acts, contacts_seen: contacts::cards().len(), mail_target: self.palette_mail_target(), global: None,
        });
        cx.request_redraw_all();
    }

    pub(super) fn palette_mail_target(&self) -> Option<(bool, Vec<String>)> {
        (self.view == RailItem::Mail).then(|| {
            let from_list = self.mail_commands_use_list();
            // the exact messages its commands take: a list row's members, the reader's scope (a
            // whole similar-emails group, the ring's card): the palette goes when they change
            let ids = if from_list { mail::action_ids(&self.targets(true)) } else {
                match self.reader_scope() {
                    Some(super::reading::ReaderScope::Group { row, .. }) => mail::action_ids(&[row]),
                    Some(super::reading::ReaderScope::Card(id)) => vec![id],
                    _ => self.targets(false),
                }
            };
            (from_list, ids)
        })
    }

    pub(super) fn dismiss_stale_mail_palette(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        let Some(previous) = self.ov.pal.as_ref().and_then(|p| p.mail_target.as_ref()) else { return false; };
        if self.palette_mail_target().as_ref() == Some(previous) { return false; }
        self.ov.pal = None;
        cx.cancel_timer(PALETTE_TIMER);
        cx.request_redraw_all();
        true
    }

    /// The contacts are read once the palette wants them (the Contacts view loads them as well).
    fn contacts_prime(&mut self) {
        if self.signed_out() || self.contacts.is_loaded() { return; }
        self.contacts_load(false);
    }

    /// The input method's rectangle while the palette is up: its query box.
    pub(super) fn palette_ime(&self) -> Option<Rect> {
        self.ov.pal.as_ref().map(|h| h.w.field_rect()).filter(|r| r.w > 0.0 && r.h > 0.0)
    }

    /// The palette's events. True: taken.
    pub(super) fn palette_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.dismiss_stale_mail_palette(cx) { return true; }
        let Some(h) = self.ov.pal.as_mut() else { return false };
        // the contacts landed after it opened: their entries come in, the query stays
        let have = contacts::cards().len();
        if h.global.is_none() && have != h.contacts_seen {
            let query = h.w.query().to_string();
            let (entries, acts, groups) = self.palette_entries();
            if let Some(h) = self.ov.pal.as_mut() {
                h.w.set_groups(groups);
                h.w.set_entries(entries);
                h.w.set_query(&query);
                h.acts = acts;
                h.contacts_seen = have;
            }
        }
        let (now, mods) = (cx.now(), cx.mods());
        let Some(h) = self.ov.pal.as_mut() else { return false };
        let before = h.w.query().to_string();
        // where the card (and its edit menu) stood before the event
        let was = palette_bounds(&h.w);
        // an edit menu that opens with this event has no bounds before it (and none to name)
        let menu_was = h.w.edit_menu_open();
        // the query box has a field's whole mouse editing and its edit menu (the toolkit's
        // pointer route, measured with the window's own Gfx)
        let Some(gfx) = cx.gfx() else { return true };
        let out = match event {
            Event::Key(k) => {
                let Some(name) = &k.name else { return true };
                if k.mods.ctrl && matches!(name, KeyName::Char('k' | 'K')) && !h.w.edit_menu_open() { PO::Closed }
                else { h.w.key_with_menu(name, k.mods, k.text.as_deref(), gfx) }
            }
            // typed text is dropped while the edit menu is open
            Event::Text(_) if h.w.edit_menu_open() => PO::None,
            Event::Text(t) => {
                let mut o = PO::None;
                for c in t.chars().filter(|c| !c.is_control()) {
                    let s = c.to_string();
                    match h.w.key(&KeyName::Char(c), Mods::default(), Some(&s)) { PO::None => {} x => o = x }
                }
                o
            }
            Event::PointerMove { x, y } => {
                let moved = h.w.pointer_motion((*x, *y), now, gfx);
                cx.set_cursor(h.w.cursor_at((*x, *y)).unwrap_or(Cursor::Default));
                if moved { PO::Redraw } else { PO::None }
            }
            Event::Press { x, y, button: Button::Left, clicks } => h.w.pointer_press((*x, *y), mods, (*clicks).min(255) as u8, now, gfx),
            Event::Press { x, y, button: Button::Right, .. } => h.w.secondary_press((*x, *y), now, gfx),
            Event::Release { x, y, button: Button::Left } => h.w.pointer_release((*x, *y), now, gfx),
            Event::Press { .. } | Event::Release { .. } => PO::None,
            Event::Wheel { dy, .. } => if h.w.wheel(-*dy) { PO::Redraw } else { PO::None },
            // the window lost the keyboard or the pointer: the query box's drag and menu end (the
            // event goes on to the window as well)
            Event::Focus(false) | Event::PressLost { .. } => {
                if h.w.cancel() { cx.request_redraw_all(); }
                cx.cancel_timer(PALETTE_TIMER);
                return false;
            }
            _ => return false,
        };
        // the query box's drag past its ends scrolls on this timer
        match h.w.text_deadline() {
            Some(at) => cx.timer_at(PALETTE_TIMER, at),
            None => { cx.cancel_timer(PALETTE_TIMER); }
        }
        let changed = h.global.is_some() && h.w.query() != before;
        let leaves = matches!(out, PO::Chosen(_) | PO::Closed | PO::Submitted);
        match out {
            PO::Chosen(id) => {
                let act = self.ov.pal.as_ref().and_then(|h| match h.global.as_ref() {
                    Some(search) => {
                        let kind = SEARCH_KINDS.get(id as usize / gsearch::ROWS_PER_KIND)?.0;
                        search.hits.iter().filter(|hit| hit.kind == kind).nth(id as usize % gsearch::ROWS_PER_KIND).cloned().map(PAct::Hit)
                    }
                    None => h.acts.get(id as usize).cloned(),
                });
                self.ov.pal = None;
                if let Some(a) = act { self.palette_run(cx, a); }
            }
            PO::Closed => self.ov.pal = None,
            PO::Submitted | PO::None | PO::Redraw | PO::QueryChanged | PO::Unused => {}
        }
        if changed { self.schedule_global_search(cx); }
        // still open and only itself changed: its card, where it stood and where it stands now
        // (more or fewer rows), is all that is drawn again; the dim over the window is there
        let (w, h) = cx.size();
        let title_h = self.m.title_h;
        let now_menu = self.ov.pal.as_ref().is_some_and(|host| host.w.edit_menu_open());
        let now = self.ov.pal.as_mut().map(|host| {
            host.w.layout(Rect::new(0.0, 0.0, w, h * 0.875), title_h);
            palette_bounds(&host.w)
        });
        match (was, now) {
            (a, Some(b)) if !leaves && (menu_was || !now_menu) => cx.request_redraw(crate::ui::fx::union(a, b)),
            _ => cx.request_redraw_all(),
        }
        true
    }

    /// The palette query box's timer (its drag past the ends, its edit menu's submenu): true when
    /// it was that.
    pub(super) fn palette_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if name == GLOBAL_SEARCH_TIMER { self.run_global_search(cx); return true; }
        if name != PALETTE_TIMER { return false; }
        let now = cx.now();
        let Some(h) = self.ov.pal.as_mut() else { return true };
        if cx.gfx().is_some_and(|g| h.w.tick_text(now, g)) { cx.request_redraw_all(); }
        match h.w.text_deadline() {
            Some(at) => cx.timer_at(PALETTE_TIMER, at),
            None => { cx.cancel_timer(PALETTE_TIMER); }
        }
        true
    }

    /// What a chosen entry does.
    fn palette_run(&mut self, cx: &mut Cx<'_, Msg>, act: PAct) {
        // a palette command run (Enter, a click on its row): a newer gesture than an earlier press
        // in a card's text (`Reader::text_card`)
        self.reader.bump_gesture();
        match act {
            PAct::Folder(id) => {
                self.go_view(cx, RailItem::Mail);
                self.open_folder(cx, &id);
            }
            PAct::Contact(id) => {
                self.open_contacts(cx);
                if let Some(p) = self.contacts.page.as_mut() { p.select(&id); }
            }
            PAct::Hit(hit) => self.open_global_hit(cx, hit),
            PAct::Cmd(id) => self.palette_command(cx, &id),
        }
        cx.request_redraw_all();
    }

    /// The view `i`, as a click on its rail button.
    pub(super) fn go_view(&mut self, cx: &mut Cx<'_, Msg>, i: RailItem) {
        if self.view == i && i != RailItem::Settings { return; }
        self.activate(cx, Target::Rail(i));
    }

    fn palette_command(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        if let Some(tab) = id.strip_prefix("settings:") {
            if let Some(p) = self.settings_page.as_mut() { p.open_id(tab); }
            return self.settings_server_load();
        }
        if let Some(login) = id.strip_prefix("account:") {
            if let Some(i) = self.accounts.iter().position(|a| a.login.key == login) { self.menu_chose(cx, Pick::Acct(Acct::Switch(i))); }
            return;
        }
        let from_list = self.mail_commands_use_list();
        match id {
            "mail:expand-all" | "mail:collapse-all" if self.reader_shown() => self.conv_all(cx, id == "mail:expand-all"),
            "mail:reply" => self.command_compose(cx, crate::ui::actions::Kind::Reply),
            "mail:reply-all" => self.command_compose(cx, crate::ui::actions::Kind::ReplyAll),
            "mail:forward" => self.command_compose(cx, crate::ui::actions::Kind::Forward),
            // the Archive slot, as the reader's button (Restore in Trash, Move to Inbox in Archive)
            "mail:archive" => self.command_mail_action(cx, if !from_list || self.mail_action_folder() == mail::SEARCH { super::reading::SLOT } else { "archive" }),
            "mail:delete" => self.command_mail_action(cx, "delete"),
            "mail:read" => self.command_mail_action(cx, "read!"),
            "mail:unread" => self.command_mail_action(cx, "unread!"),
            "mail:star" => self.command_mail_action(cx, "star"),
            "mail:spam" => {
                let ids = self.targets(from_list);
                let junk = match self.reader_scope().filter(|_| !from_list) {
                    Some(scope) => self.scope_state(&scope).2,
                    None => self.acting_role(&ids) == "junk",
                };
                self.command_mail_action(cx, if junk { "notspam" } else { "spam" });
            }
            "ct:new" => { self.open_contacts(cx); if let Some(p) = self.contacts.page.as_mut() { p.start_new(); } }
            "fl:upload" => { self.open_files(cx); self.files_tool(cx, crate::ui::files_page::Tool::Upload); }
            "fl:upload-folder" => { self.open_files(cx); self.files_upload_folder(cx); cx.request_redraw_all(); }
            "fl:empty-trash" => self.files_tool(cx, crate::ui::files_page::Tool::EmptyTrash),
            "fl:new-folder" => { self.open_files(cx); self.files_tool(cx, crate::ui::files_page::Tool::NewFolder); }
            "fl:trash" => { self.open_files(cx); self.files_tool(cx, crate::ui::files_page::Tool::Trash); }
            "fl:refresh" => self.files_tool(cx, crate::ui::files_page::Tool::Refresh),
            "cal:new" => self.cal_shortcut(cx, keys::Action::NewEvent),
            "cal:task" if self.cal_on() => self.cal_act(cx, crate::ui::calendar_page::Act::NewTaskButton),
            "cal:tasks" => self.cal_shortcut(cx, keys::Action::CalView(4)),
            "cal:today" => self.cal_shortcut(cx, keys::Action::Cal("today")),
            "cal:view0" => self.cal_shortcut(cx, keys::Action::CalView(0)),
            "cal:view1" => self.cal_shortcut(cx, keys::Action::CalView(1)),
            "cal:view2" => self.cal_shortcut(cx, keys::Action::CalView(2)),
            "cal:refresh" => self.cal_key(cx, KeyName::F(5)),
            "cal:search" => { if self.cal_on() { self.focus.focus(Fid::Search); self.focus.key_used(); } }
            "go:mail" => self.go_view(cx, RailItem::Mail),
            "go:calendar" => self.go_view(cx, RailItem::Calendar),
            "go:contacts" => self.go_view(cx, RailItem::Contacts),
            "go:files" => self.go_view(cx, RailItem::Files),
            "go:admin" => self.go_view(cx, RailItem::Admin),
            "go:settings" => self.go_view(cx, RailItem::Settings),
            "compose" => { self.go_view(cx, RailItem::Mail); self.compose_new(cx, "", "", "", "", ""); }
            "search" => { self.go_view(cx, RailItem::Mail); self.focus.focus(Fid::Search); self.focus.key_used(); }
            "search-everything" => {
                let mut w = TPalette::new();
                w.set_undo(true);
                w.set_literal(true);
                w.set_placeholder("Search mail, contacts, calendar and files…");
                w.open("");
                self.ov.pal = Some(PaletteHost { w, acts: vec![], contacts_seen: 0, mail_target: None, global: Some(GlobalSearch::default()) });
                self.draw_global_rows();
            }
            "theme" => {
                let to = if self.dark() { "light" } else { "dark" };
                settings::Settings::put("theme", Some(serde_json::Value::String(to.into())));
                self.theme = to.into();
                self.set_theme(cx);
            }
            "shortcuts" => self.sheet_open(cx),
            "a11y" => {
                self.go_view(cx, RailItem::Settings);
                if let Some(p) = self.settings_page.as_mut() { p.open_id(crate::settings::page::ACCESSIBILITY); }
            }
            "sign-out" => self.menu_chose(cx, Pick::Acct(Acct::SignOut)),
            _ => {}
        }
    }

    fn schedule_global_search(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(host) = self.ov.pal.as_mut().filter(|host| host.global.is_some()) else { return };
        host.global = Some(GlobalSearch::default());
        self.draw_global_rows();
        cx.cancel_timer(GLOBAL_SEARCH_TIMER);
        cx.timer_at(GLOBAL_SEARCH_TIMER, cx.now() + std::time::Duration::from_millis(250));
    }

    fn run_global_search(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(host) = self.ov.pal.as_ref().filter(|h| h.global.is_some()) else { return };
        let query = host.w.query().trim().to_string();
        if query.is_empty() { return; }
        let p = gsearch::parse(&query);
        let kind_has_query = |kind| (p.scope == Scope::All || p.scope == kind) && gsearch::has_remote_query(&p, kind);
        if let Session::Demo { account } = self.session {
            let mut hits = Vec::new();
            if kind_has_query(Scope::Mail) {
                hits.extend(demo::search(account, &self.demo_login(account), &query, self.demo_now, None).into_iter().take(gsearch::REMOTE_LIMIT).map(|(folder, i)| {
                    let m = demo::message(account, &folder, i, self.demo_now);
                    let subtitle = mail::folder_rows().into_iter().find(|f| f.id == folder).map_or(folder.clone(), |f| f.name);
                    SearchHit { kind: Scope::Mail, id: m["id"].as_str().unwrap_or_default().into(), title: m["subject"].as_str().unwrap_or_default().into(),
                        subtitle, date: m["receivedAt"].as_str().unwrap_or_default().into(), place: folder }
                }));
            }
            if kind_has_query(Scope::Contacts) {
                hits.extend(super::contacts_view::demo_contacts(account).into_iter().flat_map(|(_, cards)| cards)
                    .filter_map(|card| {
                        let hit = gsearch::contact_hit(&card)?;
                        gsearch::matches_terms(&p.terms, &[&hit.title, &hit.subtitle]).then_some(hit)
                    }));
            }
            if kind_has_query(Scope::Calendar) {
                hits.extend(super::super::demo_cal::data(account, self.cal_today().0).into_iter().flat_map(|cal| cal.events)
                    .filter_map(|event| {
                        let hit = gsearch::event_hit(&event)?;
                        gsearch::matches_terms(&p.terms, &[&hit.title, &hit.subtitle]).then_some(hit)
                    }));
            }
            if kind_has_query(Scope::Files) { hits.extend(gsearch::filter_files(&demo::files(account).unwrap_or_default(), &p)); }
            if let Some(search) = self.ov.pal.as_mut().and_then(|h| h.global.as_mut()) { search.hits = gsearch::rank(hits, &p); }
            self.draw_global_rows();
            cx.request_redraw_all();
            return;
        }
        let Session::Live { client, .. } = &self.session else { return };
        let client = client.clone();
        let kinds: Vec<_> = [
            (Scope::Mail, "urn:ietf:params:jmap:mail"), (Scope::Contacts, "urn:ietf:params:jmap:contacts"),
            (Scope::Calendar, "urn:ietf:params:jmap:calendars"), (Scope::Files, "urn:ietf:params:jmap:filenode"),
        ].into_iter().filter(|(kind, capability)| kind_has_query(*kind) && client.has(capability)).map(|(kind, _)| kind).collect();
        let roles: std::collections::HashMap<_, _> = ["inbox", "trash", "junk"].into_iter()
            .filter_map(|role| mail::role_folder(role).map(|id| (role.to_string(), id))).collect();
        let names: std::collections::HashMap<_, _> = mail::folder_rows().into_iter().map(|f| (f.id, f.name)).collect();
        let preferred = vec![self.open.clone().unwrap_or_default(), roles.get("inbox").cloned().unwrap_or_default()];
        let Some(search) = self.ov.pal.as_mut().and_then(|h| h.global.as_mut()) else { return };
        search.pending = kinds.len();
        let request = search.request.clone();
        self.draw_global_rows();
        for kind in kinds {
            let (c, p, roles, names, preferred, request) = (client.clone(), p.clone(), roles.clone(), names.clone(), preferred.clone(), request.clone());
            std::thread::spawn(move || {
                let found = match kind {
                    Scope::Mail => gsearch::search_mail(&c, &p, &roles, &preferred, |id| names.get(id).cloned().unwrap_or_default()),
                    Scope::Contacts => gsearch::search_contacts(&c, &p),
                    Scope::Calendar => gsearch::search_events(&c, &p),
                    Scope::Files => gsearch::file_nodes(&c).map(|nodes| gsearch::filter_files(&nodes, &p)),
                    Scope::All => return,
                };
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    let Some(search) = sh.ov.pal.as_mut().and_then(|h| h.global.as_mut()).filter(|s| Arc::ptr_eq(&s.request, &request)) else { return };
                    search.pending -= 1;
                    match found { Ok(hits) => search.hits.extend(gsearch::rank(hits, &p)), Err(_) => search.failed += 1 }
                    sh.draw_global_rows();
                    cx.request_redraw_all();
                });
            });
        }
        cx.request_redraw_all();
    }

    fn draw_global_rows(&mut self) {
        let Some(host) = self.ov.pal.as_mut() else { return };
        let Some(search) = host.global.as_ref() else { return };
        let mut entries = Vec::new();
        host.acts.clear();
        for (group, (kind, title, icon)) in SEARCH_KINDS.into_iter().enumerate() {
            let mut hits = search.hits.iter().filter(|h| h.kind == kind).take(gsearch::ROWS_PER_KIND).peekable();
            if hits.peek().is_none() { continue; }
            entries.push(PEntry::heading(u32::MAX - entries.len() as u32, title));
            for (index, hit) in hits.enumerate() {
                let id = (group * gsearch::ROWS_PER_KIND + index) as u32;
                entries.push(PEntry::new(id, &hit.title).icon(icon).hint(&hit.subtitle));
            }
        }
        let note = if host.w.query().trim().is_empty() { Some("Try a word, from:, subject: or in:files.") }
            else if search.pending > 0 { Some("Searching…") } else if search.failed > 0 { Some("Some sources could not be searched.") }
            else if entries.is_empty() { Some("No results.") } else { None };
        host.w.set_entries(entries);
        host.w.set_message(note.map(String::from));
    }

    fn open_global_hit(&mut self, cx: &mut Cx<'_, Msg>, hit: SearchHit) {
        match hit.kind {
            Scope::Mail => {
                self.go_view(cx, RailItem::Mail);
                if self.composer.is_some() && !self.park(cx) { return; }
                if !hit.place.is_empty() { self.open_folder(cx, &hit.place); }
                if mail::list_loading() { self.desk.open_when_listed = Some(hit.id); } else { self.show_message(cx, &hit.id); }
            }
            Scope::Contacts => self.open_global_contact(cx, &hit.id),
            Scope::Calendar => self.open_global_event(&hit.id, &hit.place),
            Scope::Files => self.open_global_file(cx, hit.id, hit.place),
            Scope::All => {}
        }
    }

    /// A palette command of the Calendar screen: the page's action of the shortcut table (which
    /// acts whatever the single-key setting: the palette is no single key).
    fn cal_shortcut(&mut self, cx: &mut Cx<'_, Msg>, a: keys::Action) {
        if !self.cal_on() { return; }
        let act = match self.cal.page.as_mut() { Some(p) => p.shortcut(a), None => return };
        self.cal_act(cx, act);
    }

    /// A palette command of the Calendar screen: the page's own key, as if typed on it.
    fn cal_key(&mut self, cx: &mut Cx<'_, Msg>, name: KeyName) {
        if !self.cal_on() { return; }
        let act = match self.cal.page.as_mut() { Some(p) => p.key(&name, Mods::default(), None), None => return };
        self.cal_act(cx, act);
    }

    // ---------------- the keys every app shares ----------------

    /// Where the keyboard is, as `shortcuts::resolve` names it.
    pub(super) fn key_place(&self) -> keys::Place {
        if self.view == RailItem::Mail && self.composer_in_main() { return keys::Place::Composer; }
        match self.view {
            RailItem::Calendar => keys::Place::Calendar,
            RailItem::Contacts => keys::Place::Contacts,
            RailItem::Files => keys::Place::Files,
            RailItem::Admin => keys::Place::Admin,
            RailItem::Settings => keys::Place::Settings,
            _ => keys::Place::Mail,
        }
    }

    /// An answer from the palette or a Ctrl chord: the list's row, or the reader's scope's message
    /// (the ring's card), as the reader's own keys answer (`scope_compose`).
    fn command_compose(&mut self, cx: &mut Cx<'_, Msg>, kind: crate::ui::actions::Kind) {
        let from_list = self.mail_commands_use_list();
        match self.reader_scope().filter(|_| !from_list) {
            Some(scope) => self.scope_compose(cx, &scope, kind),
            None => self.compose(cx, kind, from_list),
        }
    }

    fn command_mail_action(&mut self, cx: &mut Cx<'_, Msg>, action: &str) {
        let from_list = self.mail_commands_use_list();
        // from the reader: its scope, as its toolbar and keys (`act_scope`)
        if !from_list {
            if let Some(scope) = self.reader_scope() { self.act_scope(cx, scope, action); return; }
        }
        self.act(cx, self.targets(from_list), action, from_list);
    }

    /// What `shortcuts::resolve` is told about the window: the one context every key of the
    /// window is resolved with (the chords here, the list's and the reader's keys in
    /// `window/reading.rs`), so the single-key setting and the text-field rule apply to all.
    pub(super) fn key_ctx(&self) -> keys::Ctx {
        keys::Ctx {
            has_mail: !self.targets(self.mail_commands_use_list()).is_empty(),
            single_keys: keys::single_keys_on(),
            tasks_enabled: settings::bool_pref("enableCalendarTasks", true),
            // the search box (or the assistant's prompt) has the keyboard
            typing: matches!(self.focus.focused(), Some(Fid::Search | Fid::Assistant)),
            mac: mdshared_ui::keys::MAC,
            ..Default::default()
        }
    }

    /// Chords and the refresh keys, before any field has the key: Ctrl+K, Ctrl+1..4, Ctrl+N,
    /// Alt+Shift+A, F5 and F9 in Mail, and the mail chords (Ctrl+R, Ctrl+Shift+R, Ctrl+F, Ctrl+U,
    /// Ctrl+Q) on the visible mail target. While the search box has the keyboard only the
    /// app-level chords act (`resolve`'s text-field rule). True: taken.
    pub(super) fn chord_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        let Some(name) = &k.name else { return false };
        if self.signed_out() || self.ov.modal() || self.modal_open() || self.cal_modal() || k.repeat { return false; }
        if !(k.mods.ctrl || k.mods.alt || matches!(name, KeyName::F(5 | 9))) { return false; }
        let mail = self.view == RailItem::Mail;
        match keys::resolve_key(self.key_place(), self.key_ctx(), name, k.mods) {
            keys::Action::Palette => { if self.menu.is_none() { self.palette_toggle(cx); } }
            keys::Action::A11y => self.palette_command(cx, "a11y"),
            keys::Action::GoApp(n) => self.go_view(cx, [RailItem::Mail, RailItem::Calendar, RailItem::Contacts, RailItem::Files][n.min(3)]),
            keys::Action::Compose if mail => { self.palette_command(cx, "compose"); }
            keys::Action::NewEvent if self.cal_on() => {
                if let Some(act) = self.cal.page.as_ref().map(|p| p.new_event()) { self.cal_act(cx, act); }
            }
            keys::Action::Refresh if mail => self.head_part(cx, super::list_head::HeadPart::Refresh),
            keys::Action::FocusSearch if mail => { self.focus.focus(Fid::Search); self.focus.key_used(); }
            keys::Action::SearchFilters if mail && self.has_folders() && self.menu.is_none() => {
                if self.sx.panel.is_none() { self.open_filters(cx); }
            }
            // Mark as read / unread: the plain action, never the toggle
            keys::Action::Mail("read!") if mail && k.mods.ctrl => self.palette_command(cx, "mail:read"),
            keys::Action::Mail("unread!") if mail && k.mods.ctrl => self.palette_command(cx, "mail:unread"),
            keys::Action::Mail("reply") if mail && k.mods.ctrl => self.palette_command(cx, "mail:reply"),
            keys::Action::Mail("reply-all") if mail && k.mods.ctrl => self.palette_command(cx, "mail:reply-all"),
            keys::Action::Mail("forward") if mail && k.mods.ctrl => self.palette_command(cx, "mail:forward"),
            _ => return false,
        }
        cx.request_redraw_all();
        true
    }

    /// Keys no field took: `?` opens the sheet (a single key: off with singleKeyShortcuts).
    pub(super) fn late_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        let Some(name) = &k.name else { return false };
        if self.signed_out() || self.ov.modal() || self.modal_open() || self.cal_modal() || k.mods.ctrl || k.mods.alt { return false; }
        if !matches!(name, KeyName::Char(_)) { return false; }
        if keys::resolve_key(self.key_place(), self.key_ctx(), name, k.mods) == keys::Action::Help {
            self.sheet_open(cx);
            return true;
        }
        false
    }

    // ---------------- the shortcuts sheet ----------------

    /// `?`: the sheet of the keys, on the current app's tab.
    pub(super) fn sheet_open(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.signed_out() || self.menu.is_some() { return; }
        self.ov.pal = None;
        self.ov.centre = None;
        self.ov.sheet = Some(Sheet { tab: tab_of(self.view), filter: { let mut f = TextField::new(); f.set_undo(true); f }, filter_in: textin::input("mdmail.field.shortcuts"), filter_hit: FieldHit { area: Rect::default(), face: Face::Ui, size: 13.0, scale: 1.0 }, scroll: 0.0, hits: vec![], hover: None, press: Default::default(), body: Rect::default(), card: Rect::default(), content_h: 0.0 });
        cx.request_redraw_all();
    }

    pub(super) fn sheet_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(s) = self.ov.sheet.as_mut() else { return false };
        // a lost press or focus lets go of a held button before the field hears it
        if matches!(event, Event::PressLost { .. } | Event::Focus(false)) { s.press.cancel(); }
        // the filter's edit menu, its drag and Shift+F10 (`ui::textin`): the filter always has the keyboard
        if textin::before(cx, s, true, event) { cx.request_redraw_all(); return true; }
        let mut close = false;
        // the card as last drawn, when the event cannot change its size: only it is drawn again
        let steady = !s.card.w.is_nan() && s.card.w > 0.0 && match event {
            Event::PointerMove { .. } | Event::Wheel { .. } => true,
            Event::Key(k) => matches!(k.name, Some(KeyName::Up | KeyName::Down | KeyName::PageUp | KeyName::PageDown)),
            _ => false,
        };
        let card = s.card;
        match event {
            Event::Key(k) => {
                let Some(name) = &k.name else { return true };
                match name {
                    KeyName::Escape => { if !s.press.cancel() { close = true; } }
                    KeyName::Char('k' | 'K') if k.mods.ctrl => close = true,
                    KeyName::Char('?') if s.filter.text().is_empty() => close = true,
                    KeyName::Tab => { s.tab = (s.tab + if k.mods.shift { 3 } else { 1 }) % keys::TABS.len(); s.scroll = 0.0; }
                    KeyName::Up | KeyName::Down | KeyName::PageUp | KeyName::PageDown => {
                        let d = match name { KeyName::Up => -40.0, KeyName::Down => 40.0, KeyName::PageUp => -240.0, _ => 240.0 };
                        s.scroll = (s.scroll + d).clamp(0.0, (s.content_h - s.body.h).max(0.0));
                    }
                    _ => {
                        if s.filter.handle_key(name, k.mods, k.text.as_deref(), true) == Some(true) { s.scroll = 0.0; }
                    }
                }
            }
            Event::Text(t) => {
                let t: String = t.chars().filter(|c| !c.is_control()).collect();
                if !t.is_empty() { s.filter.insert(&t); s.scroll = 0.0; }
            }
            Event::PointerMove { x, y } => {
                s.hover = s.hits.iter().find(|(_, r)| r.contains(*x, *y)).map(|(h, _)| *h);
                cx.set_cursor(textin::cursor(s, *x, *y).unwrap_or(Cursor::Default));
            }
            Event::Press { x, y, button: Button::Left, .. } => {
                let on = s.hits.iter().find(|(_, r)| r.contains(*x, *y)).map(|(h, _)| *h);
                match on {
                    // a tab or Close acts on release over the one the press was on
                    Some(SheetHit::Tab(_) | SheetHit::Close) => { s.press.arm(on); }
                    Some(SheetHit::Field) => {}
                    // a press beside the card closes the sheet (Bulwark's backdrop)
                    None => if !s.body.contains(*x, *y) && !s.card.contains(*x, *y) { close = true; }
                }
                // on the filter: the caret goes where the press is
                textin::after_press(cx, s, (on == Some(SheetHit::Field)).then_some(()), true, event);
            }
            Event::Release { x, y, button: Button::Left } => {
                let on = s.hits.iter().find(|(_, r)| r.contains(*x, *y)).map(|(h, _)| *h);
                match s.press.release(on) {
                    Some(SheetHit::Tab(i)) => { s.tab = i; s.scroll = 0.0; }
                    Some(SheetHit::Close) => close = true,
                    _ => {}
                }
            }
            // a right press on the filter: its edit menu
            Event::Press { x, y, button: Button::Right, .. } if s.hits.iter().any(|(h, r)| *h == SheetHit::Field && r.contains(*x, *y)) => {
                textin::after_press(cx, s, Some(()), true, event);
            }
            Event::Wheel { dy, .. } => { s.scroll = (s.scroll - *dy).clamp(0.0, (s.content_h - s.body.h).max(0.0)); }
            Event::Press { .. } | Event::Release { .. } => {}
            _ => return false,
        }
        if close { self.ov.sheet = None; }
        if steady && !close { cx.request_redraw(mdshared_ui::overlay::dialog_bounds(card)); } else { cx.request_redraw_all(); }
        true
    }

    /// The drawing of the open overlays (after the modals, before the menus).
    pub(super) fn draw_overlays(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        let (w, h) = cx.size();
        let pal = self.col.pal;
        if let Some(host) = self.ov.pal.as_mut() {
            overlay::draw_backdrop(p, &pal, w, h);
            // the mockup's card stands at 84 of 800 (the toolkit centres it at 12% of the height it is
            // given): the window's height as it sees it is 87.5% of the real one
            // its query box's caret (the box as last drawn; the window before the first frame)
            let qr = host.w.field_rect();
            let qr = if qr.w > 0.0 && qr.h > 0.0 { qr } else { Rect::new(0.0, 0.0, w, h) };
            host.w.draw(p, &pal, Rect::new(0.0, 0.0, w, h * 0.875), self.m.title_h, crate::ui::caret::on(true, qr));
        }
        if self.ov.sheet.is_some() { self.draw_sheet(cx, p); }
    }

    fn draw_sheet(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        let (w, h) = cx.size();
        let pal = self.col.pal;
        let m = self.m;
        let single_on = settings::bool_pref("singleKeyShortcuts", true);
        let Some(s) = self.ov.sheet.as_mut() else { return };
        let needle = s.filter.text().trim().to_lowercase();
        // the tab's rows by section, filtered
        let mut secs: Vec<(String, Vec<(String, Vec<String>)>)> = vec![];
        for (head, label, alts) in keys::help_rows(s.tab, settings::bool_pref("enableCalendarTasks", true)) {
            if !head.is_empty() { secs.push((head, vec![])); continue; }
            let hay = format!("{label} {}", alts.join(" ")).to_lowercase();
            if !needle.is_empty() && !needle.split_whitespace().all(|n| hay.contains(n)) { continue; }
            if let Some(last) = secs.last_mut() { last.1.push((label, alts)); }
        }
        secs.retain(|(_, rows)| !rows.is_empty());
        // the card's width is known before its height: as many columns as fit at SHEET_COL_MIN,
        // up to three; every row measured and wrapped to its column, so nothing is cut
        let pad = overlay::DIALOG_PAD;
        // the mockup's 860, widening with a large window (fewer rows wrap) up to 1040
        let card_w = (w * 0.62).clamp(860.0, 1040.0).min(w - 32.0).max(200.0).round();
        let body_w = card_w - 2.0 * pad;
        let ncols = sheet_columns(body_w);
        let cw = ((body_w - (ncols - 1) as f32 * SHEET_GAP) / ncols as f32).floor();
        let or_w = p.measure(Face::Ui, tk::TEXT_SMALL, "or") + 12.0;
        let plans: Vec<Vec<RowPlan>> = secs.iter().map(|(_, rows)| rows.iter().map(|(label, alts)| {
            let label_w = p.measure(Face::Ui, m.text, label);
            let alt_w: Vec<f32> = alts.iter().map(|a| alt_width(p, a)).collect();
            let mut plan = plan_row(label_w, &alt_w, or_w, cw);
            // a label wider than the whole column wraps (the paragraph's own height)
            if plan.label_alone && label_w > cw { plan.label_h = p.paragraph_height(Face::Ui, m.text, cw, label).max(SHEET_ROW); }
            plan
        }).collect()).collect();
        // each section into the shortest column
        let mut cols: Vec<Vec<usize>> = vec![vec![]; ncols];
        let mut hs = vec![0.0f32; ncols];
        for (i, rows) in plans.iter().enumerate() {
            let c = (0..ncols).min_by(|a, b| hs[*a].partial_cmp(&hs[*b]).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0);
            cols[c].push(i);
            hs[c] += SHEET_HEAD + rows.iter().map(RowPlan::height).sum::<f32>() + 10.0;
        }
        let content = hs.iter().cloned().fold(0.0f32, f32::max);
        // the tabs go under the title when they would run into the filter field (card-relative:
        // the field is 220 px left of the 28 px close button, 12 px apart)
        let tw = p.measure(Face::Semibold, m.text_title, "Keyboard shortcuts");
        let tab_ws: Vec<f32> = keys::TABS.iter().map(|n| p.measure(Face::Ui, tk::TEXT, n) + 20.0).collect();
        let below = tabs_below(pad + tw + 20.0, &tab_ws, card_w - pad - 28.0 - 12.0 - 220.0 - 8.0);
        let want_h = 24.0 + 32.0 + 16.0 + if below { SHEET_TABS_ROW } else { 0.0 } + content.max(80.0) + 24.0 + overlay::DIALOG_FOOTER;
        let card = overlay::dialog_card(card_w, want_h, w, h);
        s.card = card;
        overlay::draw_backdrop(p, &pal, w, h);
        let footer = crate::ui::elevation::dialog_card(p, &pal, card);
        s.hits.clear();
        // the title row
        let top = card.y + pad;
        p.text(Face::Semibold, m.text_title, card.x + pad, top + 16.0, "Keyboard shortcuts", pal.text, 300.0);
        // the close button, the filter, the tabs
        let close = Rect::new(card.right() - pad - 28.0, top + 2.0, 28.0, 28.0);
        if s.hover == Some(SheetHit::Close) { p.rbox(close, m.radius, if s.press.is(&SheetHit::Close) { pal.press } else { pal.hover }); }
        p.icon(icons::CROSS, 14.0, close.cx(), close.cy(), pal.muted);
        s.hits.push((SheetHit::Close, close));
        let fr = Rect::new(close.x - 12.0 - 220.0, top + 2.0, 220.0, 28.0);
        p.frame(fr, m.radius, pal.field, pal.line);
        p.icon(icons::SEARCH, 14.0, fr.x + 14.0, fr.cy(), pal.muted);
        let ta = Rect::new(fr.x + 28.0, fr.y, fr.w - 36.0, fr.h);
        s.filter.draw_highlighted(p, ta, Face::Ui, m.text, &FieldColors { text: pal.text, placeholder: pal.faint, selection: pal.selection, caret: pal.text }, crate::ui::selection::highlight(&pal, false), "Find a shortcut", true, crate::ui::caret::on(true, fr));
        s.filter_hit = FieldHit { area: ta, face: Face::Ui, size: m.text, scale: 1.0 };
        s.hits.push((SheetHit::Field, fr));
        // tabs after the title; on a narrow card they get a row of their own under it
        let (mut x, ty) = if below { (card.x + pad - 10.0, top + 2.0 + SHEET_TABS_ROW) } else { (card.x + pad + tw + 20.0, top + 2.0) };
        for (i, name) in keys::TABS.iter().enumerate() {
            let lw = tab_ws[i];
            let r = Rect::new(x, ty, lw, 28.0);
            if i == s.tab { p.rbox(r, m.radius, pal.on); } else if s.hover == Some(SheetHit::Tab(i)) { p.rbox(r, m.radius, if s.press.is(&SheetHit::Tab(i)) { pal.press } else { pal.hover }); }
            p.text_center(if i == s.tab { Face::Semibold } else { Face::Ui }, tk::TEXT, r, name, if i == s.tab { pal.text } else { pal.muted });
            s.hits.push((SheetHit::Tab(i), r));
            x += lw + 2.0;
        }
        // the body
        let body_top = top + 48.0 + if below { SHEET_TABS_ROW } else { 0.0 };
        let body = Rect::new(card.x + pad, body_top, card.w - 2.0 * pad, (footer.y - 16.0 - body_top).max(40.0));
        s.body = body;
        s.content_h = content;
        s.scroll = s.scroll.clamp(0.0, (content - body.h).max(0.0));
        let old = p.clip(body);
        if secs.is_empty() {
            p.text_center(Face::Ui, m.text, body, "No shortcut matches", pal.muted);
        }
        for (ci, col) in cols.iter().enumerate() {
            let x0 = body.x + ci as f32 * (cw + SHEET_GAP);
            let mut y = body.y - s.scroll;
            for &si in col {
                let (head, rows) = &secs[si];
                p.text(Face::Semibold, m.text_label, x0, y + SHEET_HEAD / 2.0, &head.to_uppercase(), pal.muted, cw);
                y += SHEET_HEAD;
                for ((label, alts), plan) in rows.iter().zip(&plans[si]) {
                    // single keys grey out while Settings > Accessibility > Single-key shortcuts is off
                    let dim = !single_on && alts.iter().all(|a| keys::is_single_key(a));
                    let ink = if dim { pal.faint } else { pal.text };
                    let first = Rect::new(x0, y, cw, SHEET_ROW);
                    if plan.label_alone && plan.label_h > SHEET_ROW {
                        p.paragraph(Face::Ui, m.text, x0, y + (SHEET_ROW - m.text * 1.4) / 2.0, cw, label, ink);
                    } else {
                        // the plan leaves the label its whole width: nothing is elided
                        p.text(Face::Ui, m.text, first.x, first.cy(), label, ink, cw);
                    }
                    if let Some(r) = plan.lines.first().filter(|r| !r.is_empty()) { draw_caps(p, &pal, first, &alts[r.clone()], dim, false); }
                    // the alternatives that did not fit, right-aligned on lines of their own
                    let mut ly = y + plan.head_h();
                    for r in plan.lines.iter().skip(1) {
                        draw_caps(p, &pal, Rect::new(x0, ly, cw, SHEET_WRAP), &alts[r.clone()], dim, r.start > 0);
                        ly += SHEET_WRAP;
                    }
                    y += plan.height();
                }
                y += 10.0;
            }
        }
        p.restore(old);
        // the footer: what the keys depend on, and Close
        let msg = if single_on { "Single-key shortcuts are on (Settings \u{203a} Accessibility)." } else { "Single-key shortcuts are off (Settings \u{203a} Accessibility)." };
        p.text(Face::Ui, m.text_small, footer.x + pad, footer.cy(), msg, pal.muted, footer.w - 160.0);
        let b = Rect::new(footer.right() - pad - 96.0, footer.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0, 96.0, 32.0);
        let hov = b.contains(self.pointer.0, self.pointer.1);
        overlay::draw_dialog_button(p, &pal, b, "Close", false, hov, hov && s.press.is(&SheetHit::Close));
        s.hits.push((SheetHit::Close, b));
        textin::draw_menus(s, p, &pal, Rect::new(0.0, 0.0, w, h));
    }
}

const SEARCH_KINDS: [(Scope, &str, &str); 4] = [
    (Scope::Mail, "Mail", icons::MAIL), (Scope::Contacts, "Contacts", icons::USER),
    (Scope::Calendar, "Calendar", icons::CALENDAR), (Scope::Files, "Files", icons::FOLDER),
];

impl textin::Fields for Sheet {
    /// One field: the filter.
    type Key = ();

    fn text_at(&self, x: f32, y: f32) -> Option<()> {
        self.hits.iter().any(|(h, r)| *h == SheetHit::Field && r.contains(x, y)).then_some(())
    }

    fn text_focus(&self) -> Option<()> { Some(()) }

    fn text_slots(&mut self) -> Vec<Slot<'_, ()>> {
        let r = self.hits.iter().find(|(h, _)| *h == SheetHit::Field).map(|(_, r)| *r).unwrap_or_default();
        vec![Slot { key: (), field: Field::Bare(&mut self.filter, self.filter_hit), input: &mut self.filter_in, r }]
    }

    /// A paste or a cut changes the list: it starts at its top again.
    fn text_edited(&mut self, _: ()) { self.scroll = 0.0; }

    fn text_menu_open(&self) -> bool { self.filter_in.menu_open() }
}

/// The keycaps of a row: alternatives ("Ctrl + R", "g \u{2192} i") as parts.
fn cap_parts(alt: &str) -> Vec<String> {
    if alt.contains(" \u{2192} ") { return alt.split('\u{2192}').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(); }
    if alt.trim() == "+" { return vec!["+".into()]; }
    alt.split(" + ").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn cap_w(p: &mut Painter, text: &str) -> f32 { (p.measure(Face::Ui, tk::TEXT_SMALL, text) + 14.0).max(24.0).round() }

/// The width one alternative's caps take ("Ctrl + R": two caps and their gaps).
fn alt_width(p: &mut Painter, alt: &str) -> f32 {
    cap_parts(alt).iter().map(|part| cap_w(p, part) + 4.0).sum::<f32>() - 4.0
}

// The sheet's grid: a row is SHEET_ROW high, a wrapped line of keys SHEET_WRAP, a section's
// heading SHEET_HEAD; columns are SHEET_GAP apart and at least SHEET_COL_MIN wide.
const SHEET_ROW: f32 = 30.0;
const SHEET_WRAP: f32 = 26.0;
const SHEET_HEAD: f32 = 28.0;
const SHEET_GAP: f32 = 28.0;
const SHEET_COL_MIN: f32 = 236.0;
/// The space between a label and its keys.
const SHEET_LABEL_GAP: f32 = 12.0;
/// How far the tabs drop when they get a row of their own.
const SHEET_TABS_ROW: f32 = 36.0;

/// How many columns a body `w` wide holds: up to three, none narrower than SHEET_COL_MIN.
fn sheet_columns(w: f32) -> usize {
    (((w + SHEET_GAP) / (SHEET_COL_MIN + SHEET_GAP)).floor() as usize).clamp(1, 3)
}

/// The tabs (widths `tab_ws`, 2 px apart) starting at `x` do not reach `limit`: they go under
/// the title instead of beside it.
fn tabs_below(x: f32, tab_ws: &[f32], limit: f32) -> bool {
    x + tab_ws.iter().map(|w| w + 2.0).sum::<f32>() - 2.0 > limit
}

/// Where one row of the sheet puts its label and keys.
#[derive(Clone, Debug, PartialEq)]
struct RowPlan {
    /// The label has the first line to itself (the first alternative does not fit beside it).
    label_alone: bool,
    /// The label's height when alone (more than a row when it wraps).
    label_h: f32,
    /// The alternatives on each line: the first is the label's line (empty when the label is
    /// alone), each further one a line of keys of its own.
    lines: Vec<std::ops::Range<usize>>,
}

impl RowPlan {
    fn head_h(&self) -> f32 { if self.label_alone { self.label_h } else { SHEET_ROW } }
    fn height(&self) -> f32 { self.head_h() + self.lines.len().saturating_sub(1) as f32 * SHEET_WRAP }
}

/// Lays out a row: a label `label_w` wide and alternatives `alt_w` wide ("or" `or_w` between
/// them) in a column `cw` wide. As many alternatives as fit stay on the label's line; the rest
/// wrap onto lines of their own, right-aligned. Nothing is ever cut: the label keeps its whole
/// width, and only an alternative wider than the column on its own runs past it.
fn plan_row(label_w: f32, alt_w: &[f32], or_w: f32, cw: f32) -> RowPlan {
    let n = alt_w.len();
    // the label's line: label, gap, then alternatives while they fit
    let mut used = label_w + SHEET_LABEL_GAP;
    let mut i = 0;
    while i < n {
        let w = alt_w[i] + if i > 0 { or_w } else { 0.0 };
        if used + w > cw { break; }
        used += w;
        i += 1;
    }
    let label_alone = i == 0 && n > 0;
    let mut lines = vec![0..i];
    // the rest, packed greedily; each wrapped line starts with "or"
    while i < n {
        let start = i;
        let mut used = 0.0;
        while i < n {
            let w = alt_w[i] + if i > 0 { or_w } else { 0.0 };
            if i > start && used + w > cw { break; }
            used += w;
            i += 1;
        }
        lines.push(start..i);
    }
    RowPlan { label_alone, label_h: SHEET_ROW, lines }
}

/// The keycaps, right-aligned in `row` (the toolkit's `draw_keycaps` look, with the `g i` pairs
/// of the go-to keys and without its 12 px inset: the sheet's column ends at the row). `lead_or`:
/// the line continues a row's alternatives and starts with "or".
fn draw_caps(p: &mut Painter, pal: &mdshared_ui::theme::Palette, row: Rect, alts: &[String], dim: bool, lead_or: bool) {
    let mut x = row.right();
    for (ai, alt) in alts.iter().enumerate().rev() {
        for part in cap_parts(alt).iter().rev() {
            let kw = cap_w(p, part);
            x -= kw;
            let cap = Rect::new(x, row.cy() - 10.0, kw, 20.0);
            let fill = mix(pal.popup, pal.text, 0.07);
            p.frame(cap, tk::RADIUS_SM, fill, mix(pal.popup_line, pal.text, 0.08));
            let px = p.px();
            p.fill(Rect::new(cap.x + 3.0, cap.bottom() - 1.0 - px, cap.w - 6.0, px), mix(pal.popup_line, pal.text, 0.12));
            p.text_center(Face::Ui, tk::TEXT_SMALL, cap, part, if dim { pal.faint } else { pal.text });
            x -= 4.0;
        }
        if ai > 0 || lead_or {
            let ow = p.measure(Face::Ui, tk::TEXT_SMALL, "or");
            x -= ow + 4.0;
            p.text(Face::Ui, tk::TEXT_SMALL, x, row.cy(), "or", pal.faint, ow + 2.0);
            x -= 8.0;
        }
    }
}

/// The path data of a palette command's icon (24 px stroke paths in `crate::palette`) is not the
/// shell's 16 px set: the entries show the shell's own icon of the same name.
fn path_of(src: &'static str) -> &'static str {
    use crate::palette as p;
    match src {
        s if s == p::I_MAIL => icons::MAIL,
        s if s == p::I_CAL || s == p::I_TODAY => icons::CALENDAR,
        s if s == p::I_PEOPLE => icons::PEOPLE,
        s if s == p::I_FOLDER || s == p::I_FILE => icons::FOLDER,
        s if s == p::I_SETTINGS || s == p::I_A11Y => icons::GEAR,
        s if s == p::I_COMPOSE => icons::EDIT,
        s if s == p::I_SEARCH => icons::SEARCH,
        s if s == p::I_REPLY => icons::REPLY,
        s if s == p::I_REPLYALL => icons::REPLY_ALL,
        s if s == p::I_FORWARD => icons::FWD,
        s if s == p::I_ARCHIVE => icons::ARCHIVE,
        s if s == p::I_DELETE || s == p::I_TRASH => icons::DELETE,
        s if s == p::I_STAR => icons::STAR,
        s if s == p::I_READ => icons::MAIL,
        s if s == p::I_SPAM => icons::SPAM,
        s if s == p::I_ADD => icons::PLUS,
        s if s == p::I_REFRESH => icons::RELOAD,
        s if s == p::I_UPLOAD => icons::UPLOAD,
        s if s == p::I_USER => icons::USER,
        s if s == p::I_SIGNOUT => icons::SIGN_OUT,
        s if s == p::I_CLOCK => icons::CLOCK,
        s if s == p::I_SUN || s == p::I_MOON => icons::PALETTE,
        s if s == p::I_ADMIN => icons::SHIELD,
        _ => icons::GRID,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_detects_when_compact_mail_changes_its_target() {
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.pane_off = false;
        sh.reader.guard.begin("open");
        sh.mlist.replace(vec![mail::Mail { id: "checked".into(), ..Default::default() }]);
        sh.mlist.select_id("checked");
        sh.responsive = layout::Responsive::at(1280.0);
        assert_eq!(sh.palette_mail_target(), Some((false, vec!["open".into()])));
        let split = sh.palette_mail_target();
        sh.responsive = sh.responsive.resized(700.0);
        assert_eq!(sh.palette_mail_target(), Some((true, vec!["checked".into()])));
        assert_ne!(split, sh.palette_mail_target());
    }

    /// One breakpoint rule for every view: below the fold width the sidebar folds in Calendar,
    /// Contacts, Files, Settings and Admin as it does in Mail.
    #[test]
    fn every_view_folds_its_sidebar_by_the_same_width() {
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        for view in [RailItem::Mail, RailItem::Calendar, RailItem::Contacts, RailItem::Files, RailItem::Settings, RailItem::Admin] {
            sh.view = view;
            sh.responsive = layout::Responsive::at(1280.0);
            assert!(!sh.auto_sidebar() && !sh.folded(), "{view:?} wide");
            sh.responsive = layout::Responsive::at(520.0);
            assert!(sh.auto_sidebar() && sh.folded(), "{view:?} narrow");
            sh.compact_side_open = true;
            assert!(!sh.folded(), "{view:?}: the strip's button opens it");
            sh.compact_side_open = false;
        }
    }

    /// A view that draws its own sidebar has no Mail strip buttons to hit when folded.
    #[test]
    fn a_page_view_owns_its_sidebar_strip() {
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.view = RailItem::Mail;
        assert!(!sh.own_side_drawn(), "Mail's strip is Mail's");
        sh.view = RailItem::Settings;
        assert!(!sh.own_side_drawn(), "no page yet");
        sh.settings_page = Some(crate::ui::settings_page::Page::new(false, crate::settings::Account::default()));
        assert!(sh.own_side_drawn());
        sh.view = RailItem::Calendar;
        sh.cal.page = Some(sh.cal_new_page());
        assert!(sh.own_side_drawn());
    }

    fn total(p: &RowPlan) -> usize { p.lines.iter().map(|r| r.len()).sum() }

    #[test]
    fn a_short_row_stays_on_one_line() {
        let p = plan_row(60.0, &[40.0, 24.0], 26.0, 250.0);
        assert!(!p.label_alone);
        assert_eq!(p.lines, vec![0..2]);
        assert_eq!(p.height(), SHEET_ROW);
    }

    /// The review's "C", "Fc" and "Go": three or four alternatives beside a long label. The label
    /// keeps its width and the keys that do not fit wrap below, so every key is still drawn.
    #[test]
    fn keys_that_do_not_fit_wrap_and_the_label_is_never_squeezed() {
        // "Compose new email": Ctrl+N, Ctrl+Shift+M, c
        let p = plan_row(120.0, &[64.0, 112.0, 24.0], 26.0, 252.0);
        assert!(!p.label_alone);
        assert_eq!(p.lines[0], 0..1, "Ctrl+N beside the label");
        assert_eq!(total(&p), 3, "every alternative is on some line");
        assert!(p.height() > SHEET_ROW);
        // every line fits the column
        for r in &p.lines[1..] {
            let w: f32 = r.clone().map(|i| [64.0, 112.0, 24.0][i] + 26.0).sum();
            assert!(w <= 252.0, "{r:?} is {w}");
        }
        // "Go to Mail, Calendar, Contacts or Files": a label nearly as wide as the column
        let p = plan_row(240.0, &[68.0; 4], 26.0, 252.0);
        assert!(p.label_alone);
        assert!(p.lines[0].is_empty());
        assert_eq!(total(&p), 4);
        assert_eq!(p.lines.len(), 3, "two lines of keys under the label");
    }

    #[test]
    fn an_alternative_wider_than_the_column_still_gets_a_line() {
        let p = plan_row(50.0, &[300.0, 30.0], 26.0, 200.0);
        assert!(p.label_alone);
        assert_eq!(p.lines, vec![0..0, 0..1, 1..2]);
    }

    #[test]
    fn columns_and_tabs_follow_the_width() {
        // the default 860 px card (812 px body): three columns
        assert_eq!(sheet_columns(812.0), 3);
        // the smallest window's card (688 px wide, 640 px body): two
        assert_eq!(sheet_columns(640.0), 2);
        assert_eq!(sheet_columns(300.0), 1);
        assert_eq!(sheet_columns(5000.0), 3);
        // tabs that run into the search field move under the title
        assert!(!tabs_below(200.0, &[50.0, 70.0, 70.0, 50.0], 600.0));
        assert!(tabs_below(200.0, &[50.0, 70.0, 70.0, 50.0], 430.0));
    }
}
