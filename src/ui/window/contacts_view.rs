//! The window's side of the Contacts screen (Bulwark contacts-app): loading the address books and
//! cards (`contacts::fetch`), the workers for save, delete, groups, merge, vCard import and export,
//! "Write email" through the composer's existing call, the demo's contacts, and the `contacts`
//! automation command. The page itself is `ui::contacts_page`; the logic is `contacts`,
//! `contacts_x`, `vcard` and `contact_merge`.

use super::*;
use crate::contacts;
use crate::contacts_x;
use crate::ui::contacts_page::{self as cp, Act, MenuItem, Page};

#[derive(Default)]
pub(super) struct ContactsUi {
    pub page: Option<Page>,
    loaded: bool,
    pub(super) loading: bool,
    /// The server has no contacts: the view says so.
    none: bool,
    error: Option<String>,
    /// A reload was asked while one ran.
    pub(super) again: bool,
}

impl ContactsUi {
    /// Whether the cards were read (the palette asks before it lists contacts).
    pub fn is_loaded(&self) -> bool { self.loaded || self.loading || self.none }
    pub fn sender_photos_loading(&self) -> bool { self.loading && !self.loaded }
}

impl Shell {
    pub(super) fn open_global_contact(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        self.open_contacts(cx);
        if let Some(page) = self.contacts.page.as_mut() {
            if page.editing() { self.status = "Save or close the contact you’re editing first.".as_warning(); }
            else { page.select(id); }
        }
    }

    /// Another session or account: nothing of the last one's contacts is kept.
    pub(super) fn contacts_reset(&mut self) {
        contacts::install(vec![], vec![]);
        contacts::reset_refreshes();
        contacts::set_filter("");
        contacts::search("");
        contacts::set_client(None);
        let view = self.contacts.page.is_some();
        self.contacts = ContactsUi::default();
        if view { self.contacts.page = Some(Page::new()); }
    }

    /// The rail's Contacts.
    pub(super) fn open_contacts(&mut self, cx: &mut Cx<'_, Msg>) {
        let notice = self.leave_settings_notice();
        if self.contacts.page.is_none() { self.contacts.page = Some(Page::new()); }
        self.set_view(cx, RailItem::Contacts);
        self.status.clear();
        self.contacts_load(false);
        if let Some(notice) = notice { self.status = notice; }
        self.focus.focus(Fid::Contacts);
    }

    /// The Contacts view owns the sidebar (as the Files view does): the unfold strip only when folded.
    pub(super) fn contacts_owns_side(&self) -> bool {
        self.view == RailItem::Contacts && self.contacts.page.is_some() && !self.signed_out()
    }

    /// The sidebar's drawing when the Contacts view is open (true: drawn, the caller returns).
    pub(super) fn contacts_side_drawn(&mut self, p: &mut Painter, f: &Frame) -> bool {
        if !self.contacts_owns_side() { return false; }
        if self.folded() {
            let pal = self.col.pal;
            let m = self.m;
            let s = layout::strip_parts(f.side, &m);
            self.button_fill(p, s.unfold, Target::Fold, false);
            p.icon_rotated(icons::CHEV_DOUBLE, m.icon, s.unfold.cx(), s.unfold.cy(), 180.0, if self.hover == Some(Target::Fold) { pal.text } else { pal.muted });
        }
        true
    }

    /// Reads the books and cards (once, or `again`), then shows them.
    pub(super) fn contacts_load(&mut self, again: bool) {
        match &self.session {
            // the demo's artificial delay (`MDMAIL_DEMO_LATENCY_MS`): the cards come after it, as a server's would
            Session::Demo { account } if !self.contacts.loaded && !super::preload::demo_latency().is_zero() => {
                if !self.contacts.loading {
                    self.contacts.loading = true;
                    let (account, lat) = (*account, super::preload::demo_latency());
                    std::thread::spawn(move || {
                        std::thread::sleep(lat);
                        post::hop(move |sh, cx| {
                            if !matches!(sh.session, Session::Demo { account: current } if current == account) { return; }
                            sh.contacts.loading = false;
                            match demo_contacts(account) {
                                Some((books, cards)) => { contacts::install(books, cards); sh.contacts.loaded = true; }
                                None => sh.contacts.none = true,
                            }
                            sh.contacts_refresh();
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            Session::Demo { account } => {
                match demo_contacts(*account) {
                    Some((books, cards)) => {
                        if !self.contacts.loaded { contacts::install(books, cards); }
                        self.contacts.loaded = true;
                    }
                    None => self.contacts.none = true,
                }
            }
            Session::Live { client, .. } => {
                if !client.has("urn:ietf:params:jmap:contacts") { self.contacts.none = true; }
                else if self.contacts.loading { if again { self.contacts.again = true; } }
                else if again || !self.contacts.loaded {
                    self.contacts.loading = true;
                    let c = client.clone();
                    let view = crate::livesync::View::Contacts;
                    let gen = crate::livesync::begin_load(view);
                    let refresh = contacts::begin_refresh();
                    std::thread::spawn(move || {
                        let res = contacts::fetch(&c);
                        post::hop(move |sh, cx| {
                            if !sh.is_live(&c) { return; }
                            sh.contacts.loading = false;
                            match res {
                                Some(Ok(f)) => {
                                    if crate::livesync::loaded(view, &c.state_key(), &f.states, f.complete(), gen) {
                                        sh.pim_reconnect_pending.insert(view);
                                    }
                                    contacts::set_client(Some(c.clone()));
                                    let installed = contacts::install_bulk(f.books, f.cards, refresh);
                                    if let Some(p) = sh.contacts.page.as_mut() { p.confirm_bulk_read(refresh, &installed); }
                                    sh.contacts.loaded = true;
                                    sh.contacts.error = None;
                                }
                                Some(Err(e)) => {
                                    crate::livesync::load_failed(view, &c.state_key(), gen);
                                    sh.contacts.error = Some(e);
                                }
                                None => sh.contacts.none = true,
                            }
                            sh.contacts_refresh();
                            sh.contacts_read_saved();
                            if std::mem::take(&mut sh.contacts.again) { sh.contacts_load(true); }
                            sh.retry_pim_after_load(view);
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            _ => {}
        }
        self.contacts_refresh();
    }

    pub(super) fn apply_contacts_push(&mut self, ds: Vec<crate::livesync::Applied>, generation: u64) {
        contacts::apply_live(ds, generation);
        self.contacts_refresh();
    }

    /// Reads the contacts from the server again when they were read (or are being read) before.
    pub(super) fn contacts_reload_if_open(&mut self) {
        if self.contacts.loaded || self.contacts.loading { self.contacts_load(true); }
    }

    /// The page reads the held contacts again.
    fn contacts_refresh(&mut self) {
        let note = if self.contacts.none {
            Some("This server has no contacts. Contacts needs JMAP for Contacts (Stalwart 0.15 or newer).".to_string())
        } else if let Some(e) = self.contacts.error.clone().filter(|_| !self.contacts.loaded) {
            Some(format!("Could not load the contacts: {e}"))
        } else { None };
        // not loaded and nothing to say: the list shows its skeleton, not words
        let loading = note.is_none() && !self.contacts.loaded;
        let retry = !self.contacts.none && note.is_some();
        if let Some(p) = self.contacts.page.as_mut() { p.note = note; p.note_retry = retry; p.loading = loading; p.refresh(); }
    }

    /// A change went through (or failed): the status, then the contacts read again (the demo's are
    /// already changed).
    fn contacts_done(&mut self, cx: &mut Cx<'_, Msg>, said: String, select: Option<String>) { self.contacts_done_as(cx, said.into(), select) }

    fn contacts_done_as(&mut self, cx: &mut Cx<'_, Msg>, said: Status, select: Option<String>) {
        if let Some(p) = self.contacts.page.as_mut() {
            p.busy = None;
        }
        self.status = said.into();
        if matches!(self.session, Session::Live { .. }) { self.contacts_load(true); } else { self.contacts_refresh(); }
        if let (Some(id), Some(p)) = (select, self.contacts.page.as_mut()) { p.select(&id); }
        cx.request_redraw_all();
    }

    fn contacts_card_written(&mut self, cx: &mut Cx<'_, Msg>, said: String, id: &str, select: bool) {
        self.status = said.into();
        if let Some(p) = self.contacts.page.as_mut() {
            p.busy = None;
            p.await_saved_read(id);
            if select { p.select(id); }
        }
        self.contacts_read_saved();
        cx.request_redraw_all();
    }

    fn contacts_read_saved(&mut self) {
        // A bulk read started before the write must finish before the newer card is installed.
        if self.contacts.loading { return; }
        let Some(c) = self.live() else { return };
        let Some(page) = self.contacts.page.as_mut() else { return };
        for (id, generation) in page.start_saved_reads() {
            let c = c.clone();
            std::thread::spawn(move || {
                let (account, raw) = contacts::server_ref(&c, &id);
                let result = contacts::read_card(&c, &account, &raw).map(|(card, _)| card);
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    let new_book = result.as_ref().ok().and_then(Option::as_ref).is_some_and(|card| {
                        card["addressBookIds"].as_object().is_some_and(|books| books.keys().any(|book| contacts::book_info(book).is_none()))
                    });
                    let installed = sh.contacts.page.as_mut().is_some_and(|p| p.finish_saved_read(&id, generation, result));
                    if installed && new_book { sh.contacts_load(true); }
                    cx.request_redraw_all();
                });
            });
        }
    }

    // ---------------- events ----------------

    /// The Contacts view's events; false for what is not its own.
    pub(super) fn contacts_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.contacts_owns_side() { return false; }
        let f = self.frame(cx);
        let side = if self.folded() { f.content } else { f.side };
        let area = Rect::new(side.x, f.content.y, f.content.right() - side.x, f.content.h);
        let in_side = !self.folded() && f.side.contains(self.pointer.0, self.pointer.1);
        let focused = self.focus.focused();
        let keyed = focused == Some(Fid::Contacts);
        let keyed_side = focused == Some(Fid::ContactsSide);
        let text = self.m.text;
        let folded = self.folded();
        let Some(page) = self.contacts.page.as_mut() else { return false };
        // a press in the pane gives it the keyboard before its text boxes see it
        if let Event::Press { x, y, button: Button::Left, .. } = *event {
            if area.contains(x, y) && page.accepts_pane_press(x, y) {
                self.status.clear();
                let to_side = !folded && f.side.contains(x, y);
                self.focus.focus(if to_side { Fid::ContactsSide } else { Fid::Contacts });
                self.focus.pointer_used();
            }
        }
        let keyed_now = self.focus.focused() == Some(Fid::Contacts);
        let _ = (keyed, in_side);
        if page.route(cx, event, keyed_now, text) { return true; }
        let act = match *event {
            Event::PointerMove { x, y } => {
                { let d = page.pointer_move_redraw(x, y); super::redraw_for(cx, d); }
                return area.contains(x, y);
            }
            Event::Press { x, y, button: Button::Left, .. } if area.contains(x, y) => page.press(x, y),
            Event::Press { x, y, button: Button::Right, .. } if area.contains(x, y) => {
                self.focus.focus(Fid::Contacts);
                self.focus.pointer_used();
                page.context(x, y)
            }
            Event::Press { x, y, .. } if area.contains(x, y) => return true,
            Event::PressLost { .. } | Event::Focus(false) => {
                if page.cancel_press() { cx.request_redraw_all(); }
                return false;
            }
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release(x, y);
                if a == Act::None && !area.contains(x, y) { return false; }
                a
            }
            Event::Wheel { dy, .. } if area.contains(self.pointer.0, self.pointer.1) => {
                if page.wheel(self.pointer.0, self.pointer.1, -dy) { cx.request_redraw_all(); }
                return true;
            }
            Event::Key(ref k) if keyed_side || keyed => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                if name == KeyName::Escape && !self.status.is_empty() { self.status.clear(); cx.request_redraw_all(); return true; }
                if keyed_side { page.side_key(&name, k.mods) } else { page.key(&name, k.mods, k.text.as_deref()) }
            }
            Event::Text(ref t) if keyed => {
                let Some(c) = t.chars().next() else { return true };
                page.key(&KeyName::Char(c), Mods::default(), Some(t))
            }
            _ => return false,
        };
        if act == Act::Unused { return false; }
        self.contacts_act(cx, act);
        true
    }

    /// What the page asked for.
    pub(super) fn contacts_act(&mut self, cx: &mut Cx<'_, Msg>, act: Act) {
        match act {
            Act::None | Act::Unused => {}
            Act::Redraw | Act::Reload => {}
            Act::ClearSearch => { self.search.clear(); }
            Act::Refetch => self.contacts_load(true),
            Act::RetryRead => self.contacts_read_saved(),
            Act::Say(s) => self.status = s.as_warning(),
            Act::Copy(t) => { mail::copy_to_clipboard(&t); self.status = "Copied".into(); }
            Act::Write(to) => {
                if to.is_empty() { self.status = "That contact has no email address.".as_warning(); } else {
                    self.set_view(cx, RailItem::Mail);
                    self.compose_new(cx, &to.join(", "), "", "", "", "");
                }
            }
            Act::Menu(anchor, items) => self.contacts_menu(cx, anchor, items),
            Act::Favourite { id, on } => self.contacts_favourite(cx, id, on),
            Act::PickPhoto => self.contacts_pick_photo(),
            Act::ImportPick => self.contacts_import_pick(),
            Act::ImportRun { skip } => self.contacts_import_run(cx, skip),
            Act::Export(id) => self.contacts_export(cx, id),
            Act::Save(j) => { let j = *j; self.contacts_save(cx, j.id, j.orig, j.form, j.fields, j.photo, j.book) }
            Act::Delete(id) => self.ask_open(super::folder_menu::Ask::Contact(id)),
            Act::Merge(n) => self.contacts_merge_ask(cx, n),
            Act::CloseEditor => self.ask_close_editor(cx, super::folder_menu::EditorKind::Contact),
            Act::NewGroup(_) | Act::RenameGroup(..) | Act::DeleteGroup(_) | Act::Member { .. } => {}
        }
        cx.request_redraw_all();
    }

    fn contacts_menu(&mut self, cx: &mut Cx<'_, Msg>, anchor: Rect, entries: Vec<MenuItem>) {
        if entries.is_empty() { return; }
        if let Some(p) = self.contacts.page.as_mut() { p.take_menu(&entries); }
        let items: Vec<MarkedItem<Pick>> = entries.into_iter().enumerate().map(|(i, e)| {
            let mut it = Item::new(Pick::Contact(i as u32), e.label).checked(e.checked);
            if e.sep { it = it.sep(); }
            if e.danger { it.danger() } else { it.into() }
        }).collect();
        let mut m = Menu::new_marked(items, anchor.x, anchor.bottom(), false).min_width(200.0);
        if anchor.w > 0.0 { m = m.around(anchor); }
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    /// An entry chosen in a menu of the page's.
    pub(super) fn contacts_menu_chose(&mut self, cx: &mut Cx<'_, Msg>, i: u32) {
        let act = match self.contacts.page.as_mut() {
            Some(p) => match p.menu_cmd(i as usize) { Some(c) => p.menu_pick(c), None => return },
            None => return,
        };
        self.contacts_act(cx, act);
    }

    // ---------------- workers ----------------

    fn live(&self) -> Option<Arc<jmap::Client>> {
        match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None }
    }

    fn contacts_job(&mut self, what: &str) { if let Some(p) = self.contacts.page.as_mut() { p.busy = Some(what.into()); } }

    fn contacts_save(&mut self, cx: &mut Cx<'_, Msg>, id: Option<String>, orig: Option<Value>, form: contacts_x::Form, fields: Vec<contacts_x::Field>, photo: contacts_x::PhotoEdit, book: Option<String>) {
        let name = [form.given.as_str(), form.surname.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
        let said = format!("Saved {}", if name.is_empty() { "the contact".to_string() } else { name.clone() });
        match self.live() {
            Some(c) => {
                self.contacts_job("Saving\u{2026}");
                std::thread::spawn(move || {
                    let res = contacts_x::save_contact(&c, orig.as_ref(), &form, &fields, &photo, book);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        match res {
                            Ok(new_id) => {
                                sh.contacts_close_editor();
                                sh.contacts_card_written(cx, said, &new_id, true);
                                sh.editor_save_done(cx, super::folder_menu::EditorKind::Contact, true);
                            }
                            Err(e) => {
                                if let Some(p) = sh.contacts.page.as_mut() { p.busy = None; }
                                sh.status = if e == contacts_x::CONTACT_CHANGED { e.as_warning() } else { format!("Could not save: {e}").as_error() };
                                sh.editor_save_done(cx, super::folder_menu::EditorKind::Contact, false);
                                cx.request_redraw_all();
                            }
                        }
                    });
                });
            }
            None => {
                // the demo: the card is built the same way and kept in memory
                let mut patch = match contacts_x::build_card(orig.as_ref(), &form, &fields) {
                    Ok(p) => p,
                    Err(e) => {
                        self.status = e.as_error();
                        self.editor_save_done(cx, super::folder_menu::EditorKind::Contact, false);
                        return;
                    }
                };
                let new_id = match &id {
                    Some(i) => {
                        if let Some(orig) = &orig { contacts_x::patch_contact(orig, &mut patch); }
                        demo_set(Vec::new(), vec![(i.clone(), Value::Object(patch))], vec![]);
                        i.clone()
                    }
                    None => {
                        let nid = format!("demo-ct-{}", &contacts_x::new_uid()[9..]);
                        let mut card = patch;
                        card.retain(|_, v| !v.is_null());
                        card.insert("@type".into(), json!("Card"));
                        card.insert("version".into(), json!("1.0"));
                        card.insert("uid".into(), json!(contacts_x::new_uid()));
                        card.insert("id".into(), json!(nid));
                        card.insert("addressBookIds".into(), json!({ book.clone().or_else(contacts::default_book).unwrap_or_default(): true }));
                        demo_set(vec![Value::Object(card)], vec![], vec![]);
                        nid
                    }
                };
                self.contacts_close_editor();
                self.contacts_done(cx, said, Some(new_id));
                self.editor_save_done(cx, super::folder_menu::EditorKind::Contact, true);
            }
        }
    }

    pub(super) fn contacts_close_editor(&mut self) { if let Some(p) = self.contacts.page.as_mut() { p.close_editor(); } }

    pub(super) fn contacts_delete(&mut self, cx: &mut Cx<'_, Msg>, id: String) {
        let name = contacts::card(&id).map(|c| contacts::display_name(&c)).unwrap_or_default();
        let said = format!("Deleted {name}");
        match self.live() {
            Some(c) => {
                self.contacts_job("Deleting\u{2026}");
                std::thread::spawn(move || {
                    let res = contacts::delete_card(&c, &id);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        match res {
                            Ok(()) => {
                                sh.contacts_card_written(cx, said, &id, false);
                            }
                            Err(e) => sh.contacts_failed(cx, format!("Could not delete: {e}")),
                        }
                    });
                });
            }
            None => { demo_set(vec![], vec![], vec![id]); self.contacts_done(cx, said, None); }
        }
    }

    fn contacts_failed(&mut self, cx: &mut Cx<'_, Msg>, said: String) {
        if let Some(p) = self.contacts.page.as_mut() { p.busy = None; }
        self.status = said.as_error();
        cx.request_redraw_all();
    }

    /// Merging deletes the extra cards for good: the question comes first.
    fn contacts_merge_ask(&mut self, cx: &mut Cx<'_, Msg>, n: Option<usize>) {
        let Some(page) = &self.contacts.page else { return; };
        if page.busy.is_some() { return; }
        let sets = page.merge_candidates(n);
        if sets.is_empty() { return; }
        let cards: Option<Vec<Vec<_>>> = sets.iter().map(|set| set.ids.iter().map(|id| contacts::card(id)).collect()).collect();
        let Some(cards) = cards else { self.contacts_failed(cx, contacts_x::CONTACT_CHANGED.into()); return; };
        if cards.iter().any(|set| set.iter().any(contacts::in_trusted_senders_book)) {
            self.contacts_failed(cx, contacts_x::TRUSTED_MERGE_BLOCKED.into());
            return;
        }
        if let Some(client) = self.live() {
            self.contacts_job("Checking merge…");
            std::thread::spawn(move || {
                let result = review_merges(Some(&client), &sets, &cards, &[]);
                post::hop(move |sh, cx| {
                    if !sh.is_live(&client) { return; }
                    let Some(page) = sh.contacts.page.as_mut() else { return; };
                    if page.busy.as_deref() != Some("Checking merge…") { return; }
                    page.busy = None;
                    if sh.view != RailItem::Contacts || sh.fm.ask.is_some() || page.merge_candidates(n) != sets {
                        cx.request_redraw_all();
                        return;
                    }
                    sh.contacts_show_merge(cx, sets, cards, result);
                });
            });
            cx.request_redraw_all();
        } else {
            let result = review_merges(None, &sets, &cards, &contacts::cards());
            self.contacts_show_merge(cx, sets, cards, result);
        }
    }

    fn contacts_show_merge(&mut self, cx: &mut Cx<'_, Msg>, selections: Vec<crate::contact_merge::Selection>, cards: Vec<Vec<Value>>, survivors: Vec<Result<usize, String>>) {
        let mut sets = Vec::new();
        let mut skipped = Vec::new();
        let mut blocked = Vec::new();
        for ((selection, cards), survivor) in selections.into_iter().zip(&cards).zip(survivors) {
            match survivor.and_then(|keep| MergeReview::new(selection.clone(), cards, keep)) {
                Ok(review) => sets.push(review),
                Err(reason) => {
                    skipped.push((merge_case_label(cards), reason.clone()));
                    blocked.push((selection, reason));
                }
            }
        }
        if let Some(page) = self.contacts.page.as_mut() { page.set_merge_blocks(blocked); }
        if sets.is_empty() {
            let (lines, status) = merge_feedback(&[], &skipped);
            if let Some(page) = self.contacts.page.as_mut() { page.show_merge_report(lines); }
            self.status = status;
        } else {
            self.ask_open(super::folder_menu::Ask::MergeContacts { sets, skipped });
        }
        cx.request_redraw_all();
    }

    pub(super) fn contacts_merge(&mut self, cx: &mut Cx<'_, Msg>, wanted: Vec<MergeReview>, mut skipped: Vec<(String, String)>) {
        let mut sets = Vec::new();
        for review in wanted {
            let cards: Option<Vec<_>> = review.selection.ids.iter().map(|id| contacts::card(id)).collect();
            let cards = cards.filter(|cards| cards.iter().position(|card| card["id"] == review.books.keep_id)
                .is_some_and(|keep| review.books.agrees(cards, keep)));
            if let Some(cards) = cards {
                if cards.iter().any(contacts::in_trusted_senders_book) {
                    skipped.push((review.label, contacts_x::TRUSTED_MERGE_BLOCKED.into()));
                } else { sets.push((review, cards)); }
            }
            else { skipped.push((review.label, contacts_x::CONTACT_CHANGED.into())); }
        }
        match self.live() {
            Some(c) => {
                self.contacts_job("Merging\u{2026}");
                std::thread::spawn(move || {
                    let results = apply_merge_batch(sets, skipped, |review, cards| {
                        contacts_x::merge_reviewed(&c, cards, review.selection.name_from.as_deref(), Some(&review.books))
                    });
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        sh.contacts_merge_done(cx, results);
                    });
                });
            }
            None => {
                let results = apply_merge_batch(sets, skipped, |review, _| {
                    let cards: Option<Vec<_>> = review.selection.ids.iter().map(|id| contacts::card(id)).collect();
                    let cards = cards.ok_or(contacts_x::CONTACT_CHANGED)?;
                    let plan = contacts_x::merge_with_references(&cards, &contacts::cards(), review.selection.name_from.as_deref())?;
                    if !review.books.agrees(&cards, plan.keep) { return Err(contacts_x::CONTACT_CHANGED.into()); }
                    demo_set(vec![], plan.update.into_iter().collect(), plan.destroy.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect());
                    Ok(())
                });
                self.contacts_merge_done(cx, results);
            }
        }
    }

    fn contacts_merge_done(&mut self, cx: &mut Cx<'_, Msg>, (merged, skipped): MergeResults) {
        let (lines, status) = merge_feedback(&merged, &skipped);
        if let Some(page) = self.contacts.page.as_mut() {
            page.show_merge_report(lines);
        }
        self.contacts_done_as(cx, status, None);
    }

    pub(super) fn contacts_import_pick(&mut self) {
        let Some(files) = crate::automation::pick_files().filter(|f| !f.is_empty()) else { return };
        self.contacts_import_paths(&files);
    }

    pub(super) fn contacts_import_paths(&mut self, files: &[std::path::PathBuf]) {
        match contacts_x::read_import(files) {
            Ok(plan) => { if let Some(p) = self.contacts.page.as_mut() { p.open_import(plan); } }
            Err(e) => self.status = e.as_error(),
        }
    }

    fn contacts_import_run(&mut self, cx: &mut Cx<'_, Msg>, skip: bool) {
        let Some(p) = self.contacts.page.as_mut() else { return };
        let cp::Mode::Import(review) = &p.mode else { return };
        let Some((book, name)) = review.destination().cloned() else { return };
        let cp::Mode::Import(review) = std::mem::replace(&mut p.mode, cp::Mode::View) else { return };
        let plan = review.plan;
        match self.live() {
            Some(c) => {
                self.contacts_job("Importing\u{2026}");
                std::thread::spawn(move || {
                    let res = contacts_x::import_cards(&c, &plan.cards, &plan.dupes, skip, &book);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        sh.contacts_done_as(cx, import_status(&res, &name), None);
                    });
                });
            }
            None => {
                let batch = contacts_x::import_batch(&plan.cards, &plan.dupes, skip, &book);
                let n = batch.len();
                let cards: Vec<Value> = batch.into_iter().enumerate().map(|(i, mut c)| { c["id"] = json!(format!("demo-imp-{i}-{}", contacts::cards().len())); c }).collect();
                demo_set(cards, vec![], vec![]);
                self.contacts_done_as(cx, import_status(&Ok((n, vec![])), &name), None);
            }
        }
    }

    pub(super) fn contacts_export(&mut self, cx: &mut Cx<'_, Msg>, id: Option<String>) {
        let (cards, name) = match &id {
            Some(i) => match contacts::card(i) { Some(c) => { let n = contacts::display_name(&c); (vec![c], contacts_x::export_file_name(&n)) } None => return },
            None => (contacts_x::export_cards(), "contacts.vcf".to_string()),
        };
        let Some(path) = crate::automation::save_file(&name, "vCard", &["vcf"]) else { self.status = "Export cancelled".into(); return };
        match self.live() {
            Some(c) => {
                self.contacts_job("Exporting\u{2026}");
                std::thread::spawn(move || {
                    let res = contacts_x::write_vcards(Some(&c), cards, &path).map(|n| format!("Exported {n} contact{} to {}", if n == 1 { "" } else { "s" }, path.display()));
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.contacts_failed_or_done(cx, res); } });
                });
            }
            None => { let res = contacts_x::write_vcards(None, cards, &path).map(|n| format!("Exported {n} contact{} to {}", if n == 1 { "" } else { "s" }, path.display())); self.contacts_failed_or_done(cx, res); }
        }
    }

    fn contacts_failed_or_done(&mut self, cx: &mut Cx<'_, Msg>, res: Result<String, String>) {
        if let Some(p) = self.contacts.page.as_mut() { p.busy = None; }
        self.status = match res { Ok(said) => Status::success(said), Err(e) => Status::error(e) };
        cx.request_redraw_all();
    }

    fn contacts_pick_photo(&mut self) {
        let Some(files) = crate::automation::pick_files().filter(|f| !f.is_empty()) else { return };
        let Ok(bytes) = std::fs::read(&files[0]) else { self.status = "Could not read that file.".as_error(); return };
        match contacts_x::shrink_photo(&bytes) {
            Ok((mime, jpg)) => { if let Some(p) = self.contacts.page.as_mut() { p.photo_picked(mime, jpg); } }
            Err(e) => self.status = e.as_error(),
        }
    }

    // ---------------- drawing ----------------

    /// The Contacts view: the sidebar and the screen.
    pub(super) fn draw_contacts(&mut self, p: &mut Painter, f: &Frame, focused: bool) {
        let m = self.m;
        let on = focused && self.focus.is_focused(Fid::Contacts);
        let on_side = focused && self.focus.is_focused(Fid::ContactsSide);
        if !self.contacts.loaded && !self.contacts.loading && !self.contacts.none && self.contacts.error.is_none() { self.contacts_load(false); }
        let side = if self.folded() { Rect::default() } else { f.side };
        self.contacts_photo();
        let cols = self.col;
        let single = self.responsive.single;
        if let Some(page) = self.contacts.page.as_mut() { page.single = single; page.draw(p, &cols, side, f.content, &m, on, on_side); }
        if !self.status.is_empty() {
            let pal = self.col.pal;
            let w = (p.measure(Face::Ui, m.text_small, &self.status) + 28.0).min(f.content.w - 24.0);
            let r = Rect::new((f.content.cx() - w / 2.0).round(), f.content.bottom() - 74.0, w, 30.0);
            crate::ui::elevation::low(p, r, 6.0, pal.dark);
            p.frame(r, 6.0, pal.popup, pal.line);
            p.text_center(Face::Ui, m.text_small, r, &self.status, pal.text);
        }
    }

    // ---------------- automation ----------------

    /// `contacts open|state|side|openside N|select N|edit|new|cancel|save|set N TEXT|add SECTION|delete|confirm|search TEXT|merge|export PATH|write`
    pub(super) fn contacts_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (sub, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        if self.signed_out() { return "error signed out".into(); }
        if sub == "open" || self.view != RailItem::Contacts {
            if sub != "open" { return "error the Contacts view is not open (contacts open)".into(); }
            self.open_contacts(cx);
            cx.request_redraw_all();
        }
        if sub == "confirm" {
            if !matches!(self.fm.ask, Some(super::folder_menu::Ask::Contact(_))) {
                return "error no contact confirmation".into();
            }
            self.ask_answer(cx, true);
            return "ok".into();
        }
        let Some(page) = self.contacts.page.as_mut() else { return "error no page".into() };
        let n = arg.split_whitespace().next().and_then(|v| v.parse::<usize>().ok());
        let act = match sub {
            "open" => Act::None,
            "state" => {
                // the editor's fields as typed or filled (a contact started from a message's sender)
                let inputs: Vec<String> = match &page.mode { cp::Mode::Edit(ed) => ed.inputs.iter().map(|i| i.f.text().to_string()).collect(), _ => Vec::new() };
                return format!("filter={:?} rows={} sel={:?} group={:?} editing={} detail={:?} dupes={} note={:?} inputs={inputs:?}", page.filter(), page.rows.len(), page.sel, page.group, page.editing(), page.detail_name(), page.dupe_count(), page.note);
            }
            "import-review" if self.demo => return match &page.mode {
                cp::Mode::Import(review) => format!("{} {}", review.plan.summary, review.destination()
                    .map(|(_, name)| format!("Import into {name}.")).unwrap_or_default()),
                _ => "error no contact import review".into(),
            },
            "side" => return (0..page.side_len()).map(|i| format!("{i}:{}", page.side_label(i))).collect::<Vec<_>>().join("\n"),
            "rows" => return page.rows.iter().enumerate().map(|(i, r)| format!("{i}:{} <{}>", r.name, r.email)).collect::<Vec<_>>().join("\n"),
            "openside" => match n { Some(i) if i < page.side_len() && page.side_is_target(i) => page.open_side_at(i), _ => return "error no such row".into() },
            "select" => match n.and_then(|i| page.rows.get(i).map(|r| r.id.clone())) { Some(id) => { page.select(&id); Act::Redraw } None => return "error no such row".into() },
            "edit" => { page.start_edit(); Act::Redraw }
            "new" => { page.start_new(); Act::Redraw }
            "cancel" => { page.close_editor(); Act::Redraw }
            "save" => page.key(&KeyName::Char('s'), Mods { ctrl: true, ..Default::default() }, None),
            "set" => {
                let (i, text) = arg.split_once(' ').map(|(a, b)| (a, b.to_string())).unwrap_or((arg, String::new()));
                match (i.parse::<usize>().ok(), &mut page.mode) {
                    (Some(i), cp::Mode::Edit(ed)) if i < ed.inputs.len() => { ed.inputs[i].f.field_mut().set_text(&text); Act::Redraw }
                    _ => return "error no such field (contacts edit first)".into(),
                }
            }
            "add" => { if let cp::Mode::Edit(ed) = &mut page.mode { ed.add(arg); } Act::Redraw }
            "delete" => page.key(&KeyName::Delete, Mods::default(), None),
            "search" => {
                page.search.field_mut().set_text(arg);
                contacts::search(arg);
                page.refresh();
                Act::Redraw
            }
            "merge" => Act::Merge(n),
            "write" => match page.detail_name() {
                Some(_) => page.write_contact(page.rect_of(cp::Hit::Email).unwrap_or_default()),
                None => return "error no contact".into(),
            },
            "export" => {
                // the save dialog is the channel's `save` path
                Act::Export(page.sel.clone())
            }
            _ => return format!("error unknown contacts command {sub}"),
        };
        self.contacts_act(cx, act);
        "ok".into()
    }
}

fn review_merges(client: Option<&crate::jmap::Client>, selections: &[crate::contact_merge::Selection], cards: &[Vec<Value>], inventory: &[Value]) -> Vec<Result<usize, String>> {
    let sets: Vec<_> = selections.iter().zip(cards).map(|(selection, cards)| (cards.as_slice(), selection.name_from.as_deref())).collect();
    contacts_x::review_merges(client, &sets, inventory)
}

type MergeResults = (Vec<String>, Vec<(String, String)>);

fn apply_merge_batch(sets: Vec<(MergeReview, Vec<Value>)>, mut skipped: Vec<(String, String)>,
    mut merge: impl FnMut(&MergeReview, &[Value]) -> Result<(), String>) -> MergeResults {
    let mut merged = Vec::new();
    for (review, cards) in sets {
        match merge(&review, &cards) {
            Ok(()) => merged.push(review.label),
            Err(reason) => skipped.push((review.label, reason)),
        }
    }
    (merged, skipped)
}

fn merge_feedback(merged: &[String], skipped: &[(String, String)]) -> (Vec<String>, Status) {
    let mut lines: Vec<_> = merged.iter().map(|label| format!("Merged · {label}")).collect();
    lines.extend(skipped.iter().map(|(label, reason)| format!("Did not merge · {label} · {reason}")));
    let status = match (merged.len(), skipped.len()) {
        (0, _) => Status::error("No duplicates merged"),
        (1, 0) => Status::success("Merged 1 set of duplicates"),
        (count, 0) => Status::success(format!("Merged {count} sets of duplicates")),
        (count, skipped) => Status::warning(format!("Merged {count} · Did not merge {skipped}")),
    };
    (lines, status)
}

fn merge_case_label(cards: &[Value]) -> String {
    let mut names = Vec::new();
    let mut emails = Vec::new();
    for card in cards {
        let name = crate::contact_merge::review_name(card);
        if !names.contains(&name) { names.push(name); }
        for value in card["emails"].as_object().into_iter().flat_map(|map| map.values()) {
            if let Some(address) = value["address"].as_str().filter(|address| !address.is_empty()) {
                if !emails.iter().any(|known: &&str| known.eq_ignore_ascii_case(address)) { emails.push(address); }
            }
        }
    }
    names.join(" / ") + &if emails.is_empty() { String::new() } else { format!(" · {}", emails.join(" / ")) }
}

// ---------------- the demo's contacts ----------------

/// Applies a ContactCard/set to the held contacts (the demo has no server): cards to create,
/// (id, patch) to update (a patch key with a slash is a path, null removes), ids to destroy.
/// How an import ended: all in, some left out (a warning, an error when none went in), or none.
fn import_status(res: &Result<(usize, Vec<String>), String>, book: &str) -> Status {
    let said = contacts_x::import_message(res, book);
    match res {
        Ok((_, bad)) if bad.is_empty() => Status::success(said),
        Ok((0, _)) | Err(_) => Status::error(said),
        Ok(_) => Status::warning(said),
    }
}

fn demo_set(create: Vec<Value>, update: Vec<(String, Value)>, destroy: Vec<String>) {
    let books = contacts::books();
    let mut all = contacts::cards();
    for (id, patch) in update {
        if let Some(card) = all.iter_mut().find(|c| c["id"] == id.as_str()) { apply_patch(card, &patch); }
    }
    all.retain(|c| !destroy.iter().any(|d| c["id"] == d.as_str()));
    all.extend(create);
    contacts::install(books, all);
}

fn apply_patch(card: &mut Value, patch: &Value) {
    let Some(o) = patch.as_object() else { return };
    'patch: for (k, v) in o {
        let mut cur = &mut *card;
        let mut parts = k.split('/').peekable();
        while let Some(part) = parts.next() {
            let key = part.replace("~1", "/").replace("~0", "~");
            if parts.peek().is_none() {
                if let Some(m) = cur.as_object_mut() {
                    if v.is_null() { m.remove(&key); } else { m.insert(key, v.clone()); }
                }
                continue 'patch;
            }
            cur = match cur {
                Value::Object(map) => map.entry(key).or_insert_with(|| json!({})),
                _ => continue 'patch,
            };
        }
    }
}

/// The demo account's address books and cards (the mockups' people, example.com / example.org):
/// two books, a group of six, two more groups. The second account has none, the third has no
/// contacts at all.
pub(super) fn demo_contacts(account: usize) -> Option<(Vec<Value>, Vec<Value>)> {
    if account == 2 { return None; }
    if account == 1 { return Some((vec![json!({"id": "b-personal", "name": "Personal", "isDefault": true})], vec![])); }
    let books = vec![json!({"id": "b-personal", "name": "Personal", "isDefault": true}), json!({"id": "b-work", "name": "Work"})];
    // (name parts, email, mobile, company, title, book, uid)
    let people: [(&str, &str, &str, &str, &str, &str, &str, bool); 16] = [
        ("Ada", "Fernwood", "ada.fernwood@example.com", "+1 555 0147", "Example Co", "Product lead", "b-work", true),
        ("Basil", "Quarry", "basil@example.org", "+1 555 0112", "", "", "b-personal", false),
        ("Corin", "Vale", "corin.vale@example.com", "+1 555 0123", "Vale Studio", "Designer", "b-work", false),
        ("Delia", "Marsh", "delia@example.org", "+1 555 0134", "", "", "b-personal", false),
        ("Elio", "Brandt", "elio.brandt@example.com", "+1 555 0155", "Brandt & Co", "Accountant", "b-work", false),
        ("Fern", "Calloway", "fern@example.org", "+1 555 0166", "", "", "b-personal", false),
        ("Gus", "Halloran", "gus.halloran@example.com", "+1 555 0177", "Halloran Freight", "Dispatcher", "b-work", false),
        ("Hana", "Ito", "hana.ito@example.org", "+1 555 0163", "Example Legal", "Counsel", "b-work", false),
        ("Ivo", "Petrak", "ivo@example.com", "+1 555 0188", "", "", "b-personal", false),
        ("Juno", "Ashby", "juno.ashby@example.org", "+1 555 0199", "", "", "b-personal", false),
        ("Kit", "Morrow", "kit@example.com", "+1 555 0101", "Morrow Labs", "Engineer", "b-work", false),
        ("Lena", "Sorrel", "lena.sorrel@example.org", "+1 555 0102", "", "", "b-personal", true),
        ("Milo", "Tarn", "milo.tarn@example.com", "+1 555 0103", "Tarn Design", "Partner", "b-work", false),
        ("Mira", "Holt", "mira@example.com", "+1 555 0104", "", "", "b-personal", false),
        ("Jamie", "Rowe", "jamie.rowe@example.org", "+1 555 0105", "", "", "b-personal", false),
        // a second card for Ada: the duplicates view has one pair to show
        ("Ada", "Fernwood", "ada.f@example.org", "+1 555 0147", "", "", "b-personal", false),
    ];
    let mut cards: Vec<Value> = vec![];
    for (i, (given, surname, email, phone, org, title, book, first)) in people.iter().enumerate() {
        let full = format!("{given} {surname}");
        let mut c = json!({
            "id": format!("demo-ct-{i}"), "uid": format!("demo-uid-{i}"), "@type": "Card", "version": "1.0", "kind": "individual",
            "name": {"@type": "Name", "full": full, "components": [{"@type": "NameComponent", "kind": "given", "value": given}, {"@type": "NameComponent", "kind": "surname", "value": surname}], "isOrdered": true},
            "emails": {"e1": {"@type": "EmailAddress", "address": email, "contexts": if org.is_empty() { json!({"private": true}) } else { json!({"work": true}) }}},
            "phones": {"p1": {"@type": "Phone", "number": phone, "features": {"mobile": true}}},
            "addressBookIds": {*book: true},
        });
        if !org.is_empty() { c["organizations"] = json!({"o1": {"@type": "Organization", "name": org}}); }
        if !title.is_empty() { c["titles"] = json!({"t1": {"@type": "Title", "name": title, "kind": "title"}}); }
        if *first {
            if i == 0 && demo::mockups() {
                if let Some(uri) = crate::ui::demo_senders::photo_uri() { c["media"] = json!({"p1": {"kind": "photo", "uri": uri}}); }
            }
            c["emails"]["e2"] = json!({"@type": "EmailAddress", "address": "ada.f@example.org", "contexts": {"private": true}});
            c["phones"]["p2"] = json!({"@type": "Phone", "number": "+1 555 0100 ext. 12", "features": {"voice": true}, "contexts": {"work": true}});
            c["addresses"] = json!({"a1": {"@type": "Address", "components": [{"@type": "AddressComponent", "kind": "name", "value": "12 Example Street"}, {"@type": "AddressComponent", "kind": "locality", "value": "Springfield"}, {"@type": "AddressComponent", "kind": "postcode", "value": "01234"}], "isOrdered": false, "contexts": {"work": true}}});
            c["anniversaries"] = json!({"b1": {"@type": "Anniversary", "kind": "birth", "date": {"@type": "PartialDate", "month": 3, "day": 14}}});
            c["links"] = json!({"l1": {"@type": "Link", "uri": "https://fernwood.example.org"}});
            c["notes"] = json!({"n1": {"@type": "Note", "note": "Prefers mail to calls. Vegetarian (for the offsite)."}});
        }
        if *first || i == 4 { c["keywords"] = json!({"$favorite": true}); }
        if demo::mockups() {
            if *book == "b-work" { c["keywords"]["Clients"] = json!(true); }
            if i % 4 == 1 { c["keywords"]["Family"] = json!(true); }
            if i % 5 == 2 { c["keywords"]["Local"] = json!(true); }
        }
        if *first { c["addressBookIds"] = json!({"b-work": true}); }
        if i == 2 {
            c["addressBookIds"]["b-personal"] = json!(true);
            c["relatedTo"] = json!({
                "Lena Sorrel": {"relation": {"colleague": true}},
                "Ada Fernwood": {"relation": {"colleague": true}},
                "Morgan Lane": {"relation": {"friend": true}}
            });
        }
        if i == 15 { c["name"]["full"] = json!("Ada Fernwood"); }
        cards.push(c);
    }
    Some((books, cards))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr68_r8_2_partial_batch_reports_each_result_and_continues_after_failure() {
        let set = |name: &str, ids: [&str; 2]| {
            let cards = ids.map(|id| json!({"id":id,"name":{"full":name}})).to_vec();
            let choice = crate::contact_merge::Selection { ids: ids.map(str::to_owned).to_vec(), name_from: None };
            (MergeReview::new(choice, &cards, 0).unwrap(), cards)
        };
        let sets = vec![set("Dana", ["a", "b"]), set("Alex", ["c", "d"]), set("Robin", ["e", "f"])];
        let blocked = vec![("Zoe".into(), "Conflicting kind values cannot share one card.".into())];
        let (merged, skipped) = apply_merge_batch(sets, blocked, |review, _| {
            if review.label == "Alex" { Err(contacts_x::CONTACT_CHANGED.into()) } else { Ok(()) }
        });
        let (lines, status) = merge_feedback(&merged, &skipped);
        assert_eq!(lines[0..2], ["Merged · Dana", "Merged · Robin"]);
        assert_eq!(lines[2], "Did not merge · Zoe · Conflicting kind values cannot share one card.");
        assert!(lines[3].starts_with("Did not merge · Alex · "));
        assert_eq!(status.text(), "Merged 2 · Did not merge 2");
    }

    #[test]
    fn the_demo_has_two_books_and_one_pair_of_duplicates() {
        let (books, cards) = demo_contacts(0).unwrap();
        assert_eq!(books.len(), 2);
        contacts::install(books, cards);
        assert_eq!(contacts_x::dupe_groups().len(), 1);
        assert!(demo_contacts(1).unwrap().1.is_empty());
        assert!(demo_contacts(2).is_none());
    }

    #[test]
    fn a_demo_change_is_applied_like_a_set_call() {
        let (books, cards) = demo_contacts(0).unwrap();
        contacts::install(books, cards);
        let n = contacts::cards().len();
        demo_set(vec![], vec![("demo-ct-1".into(), json!({"name": {"full": "Basil Q"}}))], vec!["demo-ct-2".into()]);
        assert_eq!(contacts::cards().len(), n - 1);
        assert_eq!(contacts::display_name(&contacts::card("demo-ct-1").unwrap()), "Basil Q");
    }

    /// The live check on the local throwaway Stalwart (alice): create, edit, group, export and delete a
    /// contact, then everything is as it was. `cargo test live_contact -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_contact_round_trip() {
        use contacts_x::{Field, PhotoEdit};
        let c = crate::live_stalwart::connect("alice@barbican.test", "alice-pw-1234");
        let load = |c: &jmap::Client| { let f = contacts::fetch(c).expect("contacts offered").expect("loaded"); let n = f.cards.len(); contacts::install(f.books, f.cards); n };
        let before = load(&c);
        eprintln!("alice has {before} cards");
        // create
        let (mut form, mut fields) = contacts_x::editor_of(None);
        form.given = "Zed".into();
        form.surname = "Probe".into();
        form.org = "Example Probe Co".into();
        fields[0].a = "zed.probe@example.org".into();
        fields[1].a = "+1 555 0000".into();
        fields.push(Field { section: "date".into(), a: "1990-05-06".into(), ..Default::default() });
        let id = contacts_x::save_contact(&c, None, &form, &fields, &PhotoEdit::Unchanged, None).expect("created");
        assert_eq!(load(&c), before + 1);
        let card = contacts::card(&id).expect("the new card is there");
        assert_eq!(contacts::display_name(&card), "Zed Probe");
        let lines = contacts_x::detail_lines(&card, chrono::Local::now().date_naive());
        assert!(lines.iter().any(|l| l.act == "mail" && l.value == "zed.probe@example.org"));
        // edit
        let (mut form, mut fields) = contacts_x::editor_of(Some(&card));
        form.surname = "Edited".into();
        fields.push(Field { section: "email".into(), a: "zed.two@example.org".into(), ..Default::default() });
        contacts_x::save_contact(&c, Some(&card), &form, &fields, &PhotoEdit::Unchanged, None).expect("edited");
        load(&c);
        let card = contacts::card(&id).unwrap();
        assert_eq!(contacts::display_name(&card), "Zed Edited");
        assert_eq!(contacts_x::detail_lines(&card, chrono::Local::now().date_naive()).iter().filter(|l| l.act == "mail").count(), 2);
        // export, then parse it back
        let path = std::env::temp_dir().join("mdmail-live-contact.vcf");
        assert_eq!(contacts_x::write_vcards(Some(&c), vec![contacts::card(&id).unwrap()], &path).unwrap(), 1);
        let back = crate::vcard::parse(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(back.len(), 1);
        let _ = std::fs::remove_file(&path);
        contacts::delete_card(&c, &id).expect("deleted");
        assert_eq!(load(&c), before, "alice has the cards she had");
    }
}

impl Shell {
    /// The title row's search hint for the view that is open.
    pub(super) fn search_hint(&self) -> &'static str {
        match self.view {
            RailItem::Contacts => "Search contacts",
            RailItem::Files => "Search files",
            RailItem::Calendar if self.cal.page.as_ref().is_some_and(|p| p.view == crate::ui::calendar_page::View::Tasks) => "Search tasks",
            RailItem::Calendar => "Search calendar",
            _ => "Search mail",
        }
    }

    /// The title row's search was edited in a view that filters as the user types.
    pub(super) fn title_search_edited(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        match self.view {
            RailItem::Calendar if self.cal_on() => self.cal_search(cx),
            RailItem::Contacts if self.contacts.page.is_some() => {
                self.contacts.page.as_mut().unwrap().set_query(self.search.text());
            }
            RailItem::Files if self.files.page.is_some() => {
                let page = self.files.page.as_mut().unwrap();
                page.query = self.search.text().to_owned();
                page.refresh();
            }
            _ => return false,
        }
        cx.request_redraw_all();
        true
    }
}

impl Shell {
    /// The star: the favourite keyword goes on or off the card.
    fn contacts_favourite(&mut self, cx: &mut Cx<'_, Msg>, id: String, on: bool) {
        let Some(card) = contacts::card(&id) else { return };
        let said = format!("{} {}", if on { "Starred" } else { "Unstarred" }, contacts::display_name(&card));
        match self.live() {
            Some(c) => {
                std::thread::spawn(move || {
                    let res = contacts::set_keyword(&c, &card, contacts::FAVOURITE, on);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        match res { Ok(()) => sh.contacts_done(cx, said, None), Err(e) => sh.contacts_failed(cx, format!("Could not change the favourite: {e}")) }
                    });
                });
            }
            None => {
                let kw = if on { contacts::keywords_with(&card, &[contacts::FAVOURITE], &[]) } else { contacts::keywords_with(&card, &[], &[contacts::FAVOURITE]) };
                demo_set(vec![], vec![(id, json!({"keywords": kw}))], vec![]);
                self.contacts_done(cx, said, None);
            }
        }
    }

    /// A contact's photo kept on the server is fetched off the UI thread, then shown.
    fn contacts_photo(&mut self) {
        let Some((key, card)) = self.contacts.page.as_mut().and_then(|p| p.photo_wanted()) else { return };
        let Some(c) = self.live() else { return };
        std::thread::spawn(move || {
            let r = contacts_x::load_photo(Some(&c), &card);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if let Some(p) = sh.contacts.page.as_mut() { p.photo_loaded(key, r); p.refresh(); }
                cx.request_redraw_all();
            });
        });
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MergeReview {
    pub selection: crate::contact_merge::Selection,
    books: contacts_x::MergeBooks,
    pub summary: String,
    label: String,
}

impl MergeReview {
    pub(super) fn new(selection: crate::contact_merge::Selection, cards: &[Value], keep: usize) -> Result<Self, String> {
        let books = contacts_x::MergeBooks::new(cards, keep)?;
        let labels = contacts_x::duplicate_labels(cards);
        let mut lines = Vec::new();
        if let Some(named) = selection.name_from.as_deref().and_then(|id| cards.iter().position(|card| card["id"] == id)) {
            let name = &labels[named].name;
            let ambiguous = labels.iter().enumerate().any(|(i, label)| i != named && label.name == *name);
            let choice = if ambiguous { labels[named].confirmation_line() } else { name.clone() };
            lines.push(format!("Name to keep: {choice}"));
        }
        lines.push(format!("Keep: {}", labels[keep].confirmation_line()));
        lines.extend(labels.iter().enumerate().filter(|(i, _)| *i != keep)
            .map(|(_, label)| format!("Delete: {}", label.confirmation_line())));
        Ok(Self { selection, books, summary: lines.join("\n"), label: merge_case_label(cards) })
    }
}
