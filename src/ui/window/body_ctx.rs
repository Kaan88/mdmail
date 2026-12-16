//! The message body's menu in the window (v29-bodymenu): a right-click (or Shift+F10, the Menu
//! key) in the message opens the app's own menu at the pointer, with what was under it
//! (`ui/body_menu.rs` builds the rows from the page's validated report). With nothing special
//! under the pointer (no link, picture or selection) the message's own actions follow (the
//! message menu's rows, `message_menu_items`), in a page and in a plain-text body alike.
//!
//! It is the window's menu (`Shell.menu`, `Pick::Body`): the same rows, shadow and fade as the
//! other right-click menus, and the page is parked under it with its still, as under any popup.
//! The menu takes the keyboard while it is up; when it goes without a choice, or after a copy,
//! the page gets it back (if it had it).
//!
//! A report counts only for the page on screen now: its show is the latest one asked for and
//! revealed, and the reader still shows the message it was opened on; a command checks that
//! again, so a menu of message A never acts with message B's state.
//!
//! Pages: [`BodyPage::Reader`] is the reader's page (and its text body); [`BodyPage::Card`] is
//! an expanded conversation card's (v29-thread): its own page (`thread_web::card_page`: its slot,
//! its latest show, its links), or its text drawn by the pane. A card's menu acts on that card's
//! message from its own mailbox (`Cmd::CardAnswer`, `Cmd::CardMail`, the card menu's commands:
//! Delete and Archive through the shared question), its labels read from that message, and its
//!
//! Links go the way a click goes (`WebEvent::Link`: `webview::link_action`, nothing while the
//! message's links are off; the rows say so). A remote picture is fetched only when the
//! message's remote content loads (it is on screen already); a blocked one is never fetched.
use super::*;
use super::winmenu::WinMenu;
use mdshared_ui::submenu::MarkedNode;
use crate::ui::actions::Kind;
use crate::ui::body_menu::{self as bm, BodyCmd, BodyPage, Hit, ImgSrc, Link};
use crate::ui::webview::Place;
use super::reading::Cmd;

/// The status while a remote picture is fetched for Copy image or Save image as.
const FETCHING: &str = "Getting the picture\u{2026}";

/// Whether a fetched picture still counts: it is the latest fetch (`n`), of message `of`, and
/// that message is still the one shown (`shown`).
fn fetch_current(pending: Option<&(u64, String)>, n: u64, of: &str, shown: &str) -> bool {
    pending.is_some_and(|(m, id)| *m == n && id == of) && shown == of
}

/// Whether the message the page shows is the reader's open row. `shown_row`: the row it was shown
/// for (`Shell::show_body` keeps it), compared exactly: bob's M7 is not alice's M7. Without one,
/// the fetched message's server id against the row's (a unified row's id carries its login and
/// account in front of the server id; a plain row's is the server id itself).
fn page_is_open(shown_row: Option<&str>, msg_id: Option<&str>, row: Option<&str>) -> bool {
    match (shown_row, msg_id, row) {
        (Some(s), _, Some(r)) => s == r,
        (None, Some(m), Some(r)) => crate::unified::real_id(m) == crate::unified::real_id(r),
        _ => false,
    }
}

/// The address a link row opens (a web link, or a mail link's `mailto:`).
fn link_url(link: Option<&Link>) -> Option<String> {
    match link? { Link::Web(u) => Some(u.clone()), Link::Mail { url, .. } => Some(url.clone()) }
}

/// A card page's show, for a report or for the keyboard going back: its latest show, placed on
/// screen or parked under the menu (the menu parks it), while the card is in the conversation.
fn card_show(page: Option<(Option<u64>, bool, bool)>, here: bool) -> Option<u64> {
    page.filter(|_| here).and_then(|p| p.0)
}

/// A link's text as a contact's name: one to four capitalised words of letters (a mail link's
/// text is often "Write to us", which is no name).
fn name_of(text: &str, address: &str) -> String {
    let t = text.trim();
    let words: Vec<&str> = t.split_whitespace().collect();
    let ok = !t.is_empty() && t.len() <= 80 && !t.eq_ignore_ascii_case(address) && (1..=4).contains(&words.len())
        && words.iter().all(|w| w.chars().next().is_some_and(char::is_uppercase) && w.chars().all(|c| c.is_alphabetic() || matches!(c, '.' | '-' | '\'')));
    if ok { words.join(" ") } else { String::new() }
}

/// Whether a report is of the page on screen now: its show is the latest asked for (`latest`),
/// that show is revealed, and the view agrees (`view`, the view's own latest show).
pub(super) fn report_current(seq: u64, latest: u64, revealed: u64, view: u64) -> bool {
    seq != 0 && seq == latest && revealed == latest && view == latest
}

impl Shell {
    // ---------------- the page a report came from ----------------

    /// Where the page is on screen (window px); None when it is not shown now.
    pub(super) fn body_page_slot(&self, page: &BodyPage) -> Option<Rect> {
        match page {
            BodyPage::Reader => {
                let on = self.view == RailItem::Mail && self.reader_shown() && self.reader.html && self.rx.place == Some(Place::Shown);
                if on { self.reader.web_slot() } else { None }
            }
            // the card's page, placed on screen with its latest show
            BodyPage::Card(id) => {
                let on = self.view == RailItem::Mail && self.reader_shown() && self.card_is_here(id) && self.card_page(id).is_some_and(|p| p.0.is_some() && p.1);
                if on { self.reader.card_slots.iter().find(|s| &s.id == id).map(|s| s.slot) } else { None }
            }
        }
    }

    /// The show on screen in the page, when it is the latest one asked for (None while the next
    /// message's page is loading, or on another page).
    pub(super) fn body_page_show(&self, page: &BodyPage) -> Option<u64> {
        match page {
            BodyPage::Reader => {
                let view = self.web.as_ref().map(|w| w.seq()).unwrap_or(0);
                // the reader shows the message the page is of (not the next one, loading)
                let same = page_is_open(self.rx.shown_row.as_deref(), self.rx.msg.as_ref().and_then(|m| m["id"].as_str()), self.reader.guard.current());
                (same && report_current(self.rx.seq, self.rx.seq, self.rx.revealed, view)).then_some(self.rx.seq)
            }
            // the card page's latest show (not the last revealed: a page being replaced is not it)
            // (placed or parked under the menu: the show is what counts)
            BodyPage::Card(id) => card_show(self.card_page(id), self.card_is_here(id)),
        }
    }

    /// The message the page shows.
    fn body_page_msg(&self, page: &BodyPage) -> Option<Value> {
        match page {
            BodyPage::Reader => self.rx.msg.as_ref().map(|m| m.as_ref().clone()),
            BodyPage::Card(id) => self.card_message(id),
        }
    }

    /// The page's message as the list knows it (its row id: a unified row's carries its login),
    /// for the menu's targets (`rx.menu_for`), its staleness check and the picture fetch: the
    /// reader's open row, or the card's own id. The message actions then take the list's way
    /// (`act`, `act_in`: another login's row is routed or refused there).
    fn body_page_msg_id(&self, page: &BodyPage) -> String {
        match page {
            BodyPage::Reader => self.reader.guard.current().map(String::from)
                .or_else(|| self.rx.msg.as_ref().and_then(|m| m["id"].as_str().map(String::from))).unwrap_or_default(),
            BodyPage::Card(id) => id.clone(),
        }
    }

    /// The message's links are off (reported as phishing).
    fn body_page_links_off(&self, page: &BodyPage) -> bool {
        match page {
            BodyPage::Reader => crate::mailview::links_off(),
            // the card's own state (its page's switch; a card with no page: from its message)
            BodyPage::Card(id) => match self.card_page(id) {
                Some(p) => p.2,
                None => self.card_message(id).is_none_or(|message| crate::ui::actions::links_off_at_open(&message, false)),
            },
        }
    }

    /// The message's remote content loads.
    fn body_page_remote(&self, page: &BodyPage) -> bool {
        match page {
            BodyPage::Reader => crate::current_state().is_some_and(|s| s.2),
            // the card's own: its page shows its remote content unless the card offers Show images
            BodyPage::Card(id) => self.reader.cards.get(id).is_some_and(|b| b.html && !b.images_blocked),
        }
    }

    /// One of the shell's own calls on the page.
    fn body_page_js(&self, page: &BodyPage, js: &str) {
        match page {
            BodyPage::Reader => if let Some(w) = &self.web { w.script(js); },
            BodyPage::Card(id) => if let Some(w) = self.card_page_web(id) { w.script(js); },
        }
    }

    /// The keyboard into the page, or out of it to the window.
    pub(super) fn body_page_focus(&self, page: &BodyPage, into: bool) {
        // a background (automation) window never moves native focus (`ui::background`): WebView2's
        // focus move would bring it to the front, as the reader's own F6 path knows
        if self.background { return; }
        match page {
            BodyPage::Reader => if let Some(w) = &self.web { w.focus(into); },
            BodyPage::Card(id) => if let Some(w) = self.card_page_web(id) { w.focus(into); },
        }
    }

    /// The message's own actions for the menu's rows under Select all: the message menu's for the
    /// reader's message; for a card, the card menu's commands on that card's message (its own
    /// mailbox, its own labels) and Find emails from its sender.
    fn body_message_items(&self, page: &BodyPage, ids: &[String]) -> Option<Vec<MarkedNode<Pick>>> {
        let BodyPage::Card(id) = page else { return self.message_menu_items(ids, false) };
        let m = self.card_message(id)?;
        let unread = m["keywords"]["$seen"].as_bool() != Some(true);
        let flagged = m["keywords"]["$flagged"].as_bool() == Some(true);
        let junk = mail::message_role(id) == "junk";
        let d = |c: Cmd| Pick::Do(c);
        let enabled = |action| self.shared_action_error(std::slice::from_ref(id), action, mail::CONV).is_none();
        let move_item = Item::new(d(Cmd::Move), "&Move to…").icon(icons::MOVE_TO).enabled(enabled("move")).sep();
        let mut items: Vec<MarkedItem<Pick>> = vec![
            Item::new(d(Cmd::CardAnswer(id.clone(), Kind::Reply)), "&Reply").icon(icons::REPLY).hint("R").into(),
            Item::new(d(Cmd::CardAnswer(id.clone(), Kind::ReplyAll)), "Reply &all").icon(icons::REPLY_ALL).hint("Shift+R").into(),
            Item::new(d(Cmd::CardAnswer(id.clone(), Kind::Forward)), "&Forward").icon(icons::FWD).into(),
            Item::new(d(Cmd::CardMail(if unread { "read!" } else { "unread!" }.into())), if unread { "Mark as r&ead" } else { "Mark as &unread" }).icon(icons::UNREAD).enabled(enabled("read")).sep().into(),
            Item::new(d(Cmd::CardMail(if flagged { "unstar" } else { "star" }.into())), if flagged { "Uns&tar" } else { "&Star" }).icon(icons::STAR).enabled(enabled("star")).into(),
        ];
        let move_row = items.len();
        items.push(move_item.clone().into());
        items.extend([
            Item::new(d(Cmd::CardMail("archive".into())), "Arc&hive").icon(icons::ARCHIVE).enabled(enabled("archive")).into(),
            Item::new(d(Cmd::CardMail(if junk { "notspam" } else { "spam" }.into())), if junk { "&Not spam" } else { "Report s&pam" }).icon(icons::SPAM).enabled(enabled(if junk { "notspam" } else { "spam" })).into(),
            Item::new(d(Cmd::CardMail("delete".into())), "&Delete").icon(icons::DELETE).enabled(enabled("delete")).danger(),
        ]);
        // Copy to account opens the accounts beside it, as in the message menu
        let copies = self.copy_rows(ids);
        let copy_row = items.len();
        if !copies.is_empty() {
            items.push(Item::new(d(Cmd::CopyAccount), "Copy to").icon(mdshared_ui::glyph::COPY).sep().into());
        }
        if let Some(addr) = m["from"][0]["email"].as_str() {
            let who = m["from"][0]["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(addr).to_string();
            items.push(Item::new(d(Cmd::Mail(format!("find-from:{addr}"))), menu::escape_access(&format!("Find emails from {who}"))).icon(icons::SEARCH).sep().into());
        }
        Some(items.into_iter().enumerate().map(|(i, it)| {
            if i == move_row { return self.move_picker_node(move_item.clone(), ids); }
            let kids = if i == copy_row { copies.clone() } else { vec![] };
            MarkedNode::submenu(it, kids)
        }).collect())
    }

    /// The menu's page still shows what it was opened on (the same show and message; a text body:
    /// the same message).
    fn body_still(&self, page: &BodyPage) -> bool {
        let Some((seq, id)) = self.body.at.clone() else { return false };
        if self.body_page_msg_id(page) != id { return false; }
        self.body.native || self.body_page_show(page) == Some(seq)
    }

    // ---------------- opening ----------------

    /// A page reported a right-click (or Shift+F10, the Menu key): its menu at the point. A report
    /// of a page that is not the latest one on screen (the next message is loading) opens nothing.
    pub(crate) fn body_hit(&mut self, cx: &mut Cx<'_, Msg>, page: BodyPage, hit: Hit) {
        self.body.seen = Some(hit.clone());
        if self.menu.is_some() || self.modal_open() || self.signed_out() || self.body_page_show(&page) != Some(hit.seq) { return; }
        let Some(slot) = self.body_page_slot(&page) else { return };
        let at = (slot.x + hit.x.min(slot.w), slot.y + hit.y.min(slot.h));
        let ctx = bm::Ctx { remote_allowed: self.body_page_remote(&page), can_answer: self.body_page_msg(&page).is_some(), links_off: self.body_page_links_off(&page) };
        let refocus = self.rx.web_focus;
        let seq = hit.seq;
        self.body_open(cx, page, hit, at, ctx, false, refocus, seq);
    }

    /// The text of a plain-text message (drawn by the reader, not in a page): its menu.
    pub(super) fn body_text_menu(&mut self, cx: &mut Cx<'_, Msg>, at: (f32, f32), keyboard: bool) {
        self.body_text_menu_of(cx, BodyPage::Reader, at, keyboard);
    }

    /// The text of the reader's message or of an expanded card drawn as text: its menu.
    pub(super) fn body_text_menu_of(&mut self, cx: &mut Cx<'_, Msg>, page: BodyPage, at: (f32, f32), keyboard: bool) {
        if self.menu.is_some() { return; }
        let selected = match &page { BodyPage::Reader => self.reader.body.selected_text().to_string(), BodyPage::Card(id) => self.reader.card_selected_text(id) };
        let hit = Hit::text(&selected, keyboard);
        self.body.seen = Some(hit.clone());
        let ctx = bm::Ctx { remote_allowed: false, can_answer: self.body_page_msg(&page).is_some(), links_off: self.body_page_links_off(&page) };
        self.body_open(cx, page, hit, at, ctx, true, false, 0);
    }

    #[allow(clippy::too_many_arguments)]
    fn body_open(&mut self, cx: &mut Cx<'_, Msg>, page: BodyPage, hit: Hit, at: (f32, f32), ctx: bm::Ctx, native: bool, refocus: bool, seq: u64) {
        let rows = bm::entries(&hit, ctx);
        if rows.is_empty() { return; }
        let mut items: Vec<MarkedNode<Pick>> = rows.into_iter().map(|e| {
            let mut it = Item::new(Pick::Body(e.cmd), e.label).icon(e.icon).enabled(e.enabled);
            if !e.hint.is_empty() { it = it.hint(e.hint); }
            if e.sep { it = it.sep(); }
            MarkedNode::new(it)
        }).collect();
        if !hit.selection.trim().is_empty() && self.ai_enabled() {
            use crate::assistant::prompts::PassageAsk;
            let root = Item::new(Pick::Body(BodyCmd::Assistant(PassageAsk::Ask)), "AI assistant").sep();
            let children = [(PassageAsk::Ask, "Ask about this…"), (PassageAsk::Explain, "Explain this"), (PassageAsk::Translate, "Translate this")]
                .into_iter().map(|(action, label)| MarkedNode::new(Item::new(Pick::Body(BodyCmd::Assistant(action)), label)))
                .collect();
            items.push(MarkedNode::submenu(root, children));
        }
        // nothing special under the pointer: the message's own actions under Select all
        let id = self.body_page_msg_id(&page);
        let ids: Vec<String> = if id.is_empty() { Vec::new() } else { vec![id.clone()] };
        let first_msg = items.len();
        if bm::plain(&hit) && !ids.is_empty() {
            if let Some(more) = self.body_message_items(&page, &ids) { items.extend(more); }
        }
        let mut m = WinMenu::tree(items, at, 240.0, cx.high_contrast());
        // the line above the message's own rows (kept when the menu slides up: `winmenu::Refit`)
        if let Some(it) = m.items.get_mut(first_msg) { it.separator_before = true; }
        self.body.rows = m.items.iter().map(|i| (i.label.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&"), i.enabled)).collect();
        self.set_menu_targets(ids, false);
        self.menu = Some(m.into());
        self.body.open = Some((page.clone(), hit));
        self.body.at = Some((seq, id));
        self.body.native = native;
        self.body.refocus = refocus;
        // the menu has the keyboard (its arrows, Enter, Escape), never the page under it; the
        // page gets it back after if it had it
        if !native { self.body_page_focus(&page, false); }
        self.focus.focus(Fid::Reader);
        cx.request_redraw_all();
    }

    /// Shift+F10 (or the Menu key, `Event::MenuKey` made Shift+F10 by the window) with the keyboard
    /// on the message: its menu at the selection (the page's, or the text body's caret). True:
    /// taken. (With the page's own focus the Menu key reaches it as its `contextmenu`.)
    pub(super) fn body_menu_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        // a held key repeats: the menu opens once (consist's key-repeat rule)
        let shift_f10 = super::is_shift_f10(k) && !k.repeat;
        if !shift_f10 || !self.reader_shown() || self.focus.focused() != Some(Fid::Reader) || self.modal_open() { return false; }
        // the key came from a card's page: that page's menu, while the card shows
        if let Some(id) = self.body.key_card.clone().filter(|id| self.reader.card_id_in_view(id)) {
            let page = BodyPage::Card(id);
            if self.body_page_slot(&page).is_none() { return false; }
            self.body_page_js(&page, "window.__bb.menuKey()");
            return true;
        }
        // a press in a card's text that is still the reader's latest gesture, the card expanded
        // and its text in view (`Reader::text_card`): that text's menu at its caret. Only the text
        // menu: a stale or hidden text never opens its card's own menu; it gives way to the ring
        // and then to the reader's scope below, as the toolbar's
        if let Some(id) = self.reader.text_card().map(String::from).filter(|id| self.card_is_here(id)) {
            if let Some(at) = self.reader.card_caret_point(&id) {
                self.body_text_menu_of(cx, BodyPage::Card(id), at, true);
                return true;
            }
        }
        // the ring on a card (in view, `ring_card`): its text's menu at its caret, its page's menu
        if let Some((_, id)) = self.ring_card() {
            if let Some(at) = self.reader.card_caret_point(&id).filter(|_| self.reader.card_text_in_view(&id)) {
                self.body_text_menu_of(cx, BodyPage::Card(id), at, true);
                return true;
            }
            let page = BodyPage::Card(id.clone());
            if self.body_page_slot(&page).is_some() { self.body_page_js(&page, "window.__bb.menuKey()"); return true; }
            // the ring on a card with no text and no page (a collapsed card): that card's own menu,
            // as a right-click on its header opens it; never the open message's
            if let Some(i) = self.reader.conv.as_ref().and_then(|c| c.index_of(&id)) {
                let at = self.reader.card_screen(i).map(|(_, head)| (self.reader.view_rect().x + 40.0, head));
                self.card_menu_at(cx, i, at);
                return true;
            }
        }
        // a similar-emails group's whole scope ("All N", no card ringed): the group's menu, as its
        // toolbar's More, never the open message's
        if let Some(scope @ super::reading::ReaderScope::Group { .. }) = self.reader_scope() {
            let at = self.reader.view_rect();
            self.more_menu(cx, (at.x + 40.0, at.y + 40.0), scope);
            return true;
        }
        if self.reader.html {
            if self.body_page_slot(&BodyPage::Reader).is_none() { return false; }
            self.body_page_js(&BodyPage::Reader, "window.__bb.menuKey()");
            return true;
        }
        match self.reader.text_caret_point() {
            Some(at) if self.reader_shown() => { self.body_text_menu(cx, at, true); true }
            _ => false,
        }
    }

    /// A row of another kind was chosen in the body's menu (one of the message's actions): the
    /// menu is done, and the keyboard goes where that action takes it.
    pub(super) fn body_other_pick(&mut self, a: &Pick) {
        if !matches!(a, Pick::Body(_)) && self.body.open.take().is_some() {
            self.body.refocus = false;
            self.body.native = false;
            self.body.at = None;
        }
    }

    /// After every event: the body's menu went without a choice (Escape, a click beside it): the
    /// page gets the keyboard back; another menu took its place: it is forgotten.
    pub(super) fn body_after(&mut self, _cx: &mut Cx<'_, Msg>) {
        if self.body.open.is_none() { return; }
        if self.menu.as_ref().is_some_and(|m| m.root().items.iter().any(|i| matches!(i.id, Pick::Body(_)))) { return; }
        let Some((page, _)) = self.body.open.take() else { return };
        self.body.at = None;
        let refocus = std::mem::take(&mut self.body.refocus) && !std::mem::take(&mut self.body.native);
        // (the page is parked under the menu, not placed: its show still being on screen is what counts)
        if self.menu.is_none() && refocus && self.body_page_show(&page).is_some() { self.body_page_focus(&page, true); }
    }

    // ---------------- the rows ----------------

    pub(super) fn body_chose(&mut self, cx: &mut Cx<'_, Msg>, c: BodyCmd) {
        let Some((page, hit)) = self.body.open.take() else { return };
        // the page moved on (another message, another show) while the menu was up: nothing acts
        if !self.body_still(&page) {
            self.body.at = None;
            self.body.native = false;
            self.body.refocus = false;
            self.body.last = "stale".into();
            self.status = "The message changed: open the menu again.".as_warning();
            return cx.request_redraw_all();
        }
        self.body.at.take();
        let native = std::mem::take(&mut self.body.native);
        let refocus = std::mem::take(&mut self.body.refocus) && c.stays() && !native;
        let link = hit.link.clone();
        let links_off = self.body_page_links_off(&page);
        match &c {
            BodyCmd::Copy => {
                let note = if hit.cut { Some(format!("Copied the first {} characters of the selection.", bm::MAX_SEL)) } else { None };
                self.body_copy(&hit.raw, note);
            }
            BodyCmd::ReplyQuote => {
                let Some(m) = self.body_page_msg(&page) else { self.status = "Open a message to answer it.".as_info(); return cx.request_redraw_all() };
                crate::compose::quote_only_next(Some(&hit.selection));
                let id = match &page { BodyPage::Reader => self.reader.guard.current().unwrap_or("").to_string(), BodyPage::Card(id) => id.clone() };
                self.compose_answer_in(cx, Kind::Reply, &id, &m, false);
                // a reply that could not start (a draft is saving) does not keep the quote for the next
                crate::compose::quote_only_next(None);
                self.body.last = "Reply quoting the selection".into();
            }
            BodyCmd::Assistant(action) => {
                let row = self.body_page_msg_id(&page);
                let message = match &page {
                    BodyPage::Reader if self.rx.shown_row.as_deref() != Some(row.as_str()) => return,
                    _ => self.body_page_msg(&page),
                };
                self.ai_passage(cx, row, message, &hit.selection, *action);
            }
            BodyCmd::Search => {
                if let Some(q) = bm::search_query(&hit.selection) {
                    self.search.field_mut().set_text(&q);
                    self.run_search(cx, true);
                    self.body.last = format!("search {q}");
                }
            }
            BodyCmd::SelectAll => {
                match (&page, native) {
                    (BodyPage::Reader, true) => self.reader.body.select_all(),
                    (BodyPage::Card(id), true) => self.reader.card_select_all(id),
                    _ => self.body_page_js(&page, "window.__bb.selectAll()"),
                }
                self.body.last = "select all".into();
            }
            // the way a click goes: the browser, the composer, or nothing while links are off
            // the way a click on that page's link goes, with that page's links-off state now (a
            // card's own, not the open message's; read again here, it can change while the menu is up)
            BodyCmd::OpenLink | BodyCmd::ComposeTo => {
                if let Some(u) = link_url(link.as_ref()) {
                    self.body.last = format!("link {u}{}", if links_off { " (links off)" } else { "" });
                    // a web link is asked about as a click on it is (`follow_checked_link`)
                    if matches!(c, BodyCmd::OpenLink) { self.follow_checked_link(cx, &u, &hit.link_text, links_off); }
                    else { self.follow_link_with(cx, &u, links_off); }
                }
            }
            BodyCmd::CopyLink => if let Some(Link::Web(u)) = &link {
                if links_off { self.status = "The links of this message are turned off.".as_warning(); } else { self.body_copy(u, None); }
            },
            BodyCmd::CopyLinkText => self.body_copy(&hit.link_text, None),
            BodyCmd::CopyAddress => if let Some(Link::Mail { address, .. }) = &link { self.body_copy(address, None); },
            BodyCmd::AddContact | BodyCmd::AddContactDiscard => if let Some(Link::Mail { address, .. }) = &link {
                let name = name_of(&hit.link_text, address);
                self.add_sender_contact(cx, name.clone(), address.clone());
                self.body.last = format!("add contact {address} name={name}");
            },
            BodyCmd::CopyImageAddress => if let Some(ImgSrc::Remote(u)) = hit.image.as_ref().map(|i| &i.src) { self.body_copy(u, None); },
            BodyCmd::CopyImage | BodyCmd::SaveImage => self.body_image(&page, &hit, c == BodyCmd::SaveImage),
            BodyCmd::Dismiss => self.body.last = "cancelled".into(),
        }
        if refocus && self.body_page_show(&page).is_some() { self.body_page_focus(&page, true); }
        cx.request_redraw_all();
    }

    fn body_copy(&mut self, text: &str, note: Option<String>) {
        if text.is_empty() { return; }
        let ok = bm::copy_text(text);
        self.body.last = if ok { format!("copied {} chars", text.chars().count()) } else { "copy failed".into() };
        self.status = if ok { note.unwrap_or_else(|| "Copied".into()).into() } else { "Could not copy to the clipboard.".as_error() };
    }

    /// Copy image, Save image as: an inline picture's bytes, or a remote one fetched on a worker
    /// (only when the message's remote content loads: a blocked picture is never fetched). The
    /// type is the bytes' own; the save dialog is asked once the bytes are here, with that type.
    fn body_image(&mut self, page: &BodyPage, hit: &Hit, save: bool) {
        let Some(img) = hit.image.clone() else { return };
        if !bm::image_ready(&img, self.body_page_remote(page)) {
            self.status = "This picture is not loaded: its remote content is blocked.".as_warning();
            self.body.last = "image blocked".into();
            return;
        }
        let src = img.src.clone();
        let done = move |sh: &mut Shell, res: Result<(Vec<u8>, &'static str), String>| {
            sh.body.fetch = None;
            if sh.status == FETCHING { sh.status.clear(); }
            let (bytes, ext) = match res { Ok(b) => b, Err(e) => { sh.body.last = format!("image failed: {e}"); sh.status = format!("Could not get the picture: {e}").as_error(); return; } };
            if save { sh.body_save_image(&src, bytes, ext); } else { sh.body_copy_image(bytes); }
        };
        match &img.src {
            ImgSrc::Data { b64, .. } => { let r = bm::data_bytes(b64); done(self, r); }
            ImgSrc::Remote(u) => {
                let u = u.clone();
                // the save dialog waits for the bytes: say so; moving to another message drops it
                self.body.fetches += 1;
                let n = self.body.fetches;
                let id = self.body_page_msg_id(page);
                self.body.fetch = Some((n, id.clone()));
                self.body.last = "fetching the picture".into();
                self.status = FETCHING.as_info();
                let page = page.clone();
                std::thread::spawn(move || {
                    let r = bm::fetch_image(&u);
                    post::hop(move |sh, cx| {
                        if fetch_current(sh.body.fetch.as_ref(), n, &id, &sh.body_page_msg_id(&page)) { done(sh, r); } else {
                            if sh.body.fetch.as_ref().is_some_and(|f| f.0 == n) { sh.body.fetch = None; }
                            if sh.status == FETCHING { sh.status.clear(); }
                            sh.body.last = "picture dropped: the message changed".into();
                        }
                        cx.request_redraw_all();
                    });
                });
            }
        }
    }

    fn body_save_image(&mut self, src: &ImgSrc, bytes: Vec<u8>, ext: &'static str) {
        let Some(path) = crate::automation::save_file(&bm::image_name(src, ext), "Image", &[ext]) else { self.body.last = "save cancelled".into(); return };
        std::thread::spawn(move || {
            let res = crate::platform::save_from_internet(&path, &bytes).map(|()| format!("Saved {}", path.display())).map_err(|e| e.to_string());
            post::hop(move |sh, cx| {
                match res {
                    Ok(said) => { sh.body.last = said.to_lowercase(); sh.status = said.into(); }
                    Err(e) => { sh.body.last = format!("image failed: {e}"); sh.status = format!("Could not save the picture: {e}").as_error(); }
                }
                cx.request_redraw_all();
            });
        });
    }

    fn body_copy_image(&mut self, bytes: Vec<u8>) {
        std::thread::spawn(move || {
            let res = bm::decode_rgba(&bytes).and_then(|(w, h, px)| bm::copy_image(w, h, px));
            post::hop(move |sh, cx| {
                match res {
                    Ok(()) => { sh.body.last = "image copied".into(); sh.status = "Image copied".into(); }
                    Err(e) => { sh.body.last = format!("image failed: {e}"); sh.status = format!("Could not copy the picture: {e}").as_error(); }
                }
                cx.request_redraw_all();
            });
        });
    }

    // ---------------- the automation channel ----------------

    /// `body`: the probe; `body at X Y` (a right-click in the page at a window point), `body select
    /// TEXT`, `body key` (Shift+F10), `body text X Y` (the text body's menu), `body choose LABEL`.
    pub(super) fn body_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (verb, arg) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
        let nums: Vec<f32> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        match verb {
            "" => self.body_probe().to_string(),
            "at" => {
                let [x, y] = nums[..] else { return "usage: body at X Y".into() };
                let Some(slot) = self.body_page_slot(&BodyPage::Reader) else { return "no page on screen".into() };
                self.body_page_js(&BodyPage::Reader, &format!("window.__bb.ctxAt({},{})", x - slot.x, y - slot.y));
                "ok".into()
            }
            // a conversation card's page: `cardat ID X Y` (a window point), `cardselect ID TEXT`, `cardkey ID`
            "cardat" => {
                let mut it = arg.split_whitespace();
                let (Some(id), Some(x), Some(y)) = (it.next(), it.next().and_then(|v| v.parse::<f32>().ok()), it.next().and_then(|v| v.parse::<f32>().ok())) else { return "usage: body cardat ID X Y".into() };
                let page = BodyPage::Card(id.to_string());
                let Some(slot) = self.body_page_slot(&page) else { return "no page on screen for that card".into() };
                self.body_page_js(&page, &format!("window.__bb.ctxAt({},{})", x - slot.x, y - slot.y));
                "ok".into()
            }
            // the reading pane scrolled by the wheel (`body scroll DY`, wheel steps: negative is down)
            "scroll" => match arg.trim().parse::<f32>() {
                Ok(dy) => { let moved = self.reader.wheel(0.0, dy); cx.request_redraw_all(); format!("ok {moved}") }
                Err(_) => "usage: body scroll DY".into(),
            },
            // the card page's selection collapsed (nothing selected)
            "cardclear" => { self.body_page_js(&BodyPage::Card(arg.trim().to_string()), "window.__bb.selectText('')"); "ok".into() }
            "cardselect" => {
                let Some((id, text)) = arg.split_once(' ') else { return "usage: body cardselect ID TEXT".into() };
                self.body_page_js(&BodyPage::Card(id.to_string()), &format!("window.__bb.selectText({})", Value::from(text)));
                "ok".into()
            }
            "cardkey" => {
                // as Shift+F10 forwarded from that card's page
                let k = KeyPress { name: Some(KeyName::F(10)), mods: Mods { shift: true, ..Mods::default() }, text: None, repeat: false };
                self.focus.focus(Fid::Reader);
                self.body.key_card = Some(arg.trim().to_string());
                let taken = self.body_menu_key(cx, &k);
                // a held key: the menu opens once
                let held = KeyPress { repeat: true, ..k };
                let again = self.menu.is_none() && self.body_menu_key(cx, &held);
                self.body.key_card = None;
                if taken && !again { "ok".into() } else { format!("taken {taken}, repeat taken {again}") }
            }
            "select" if !arg.is_empty() => {
                self.body_page_js(&BodyPage::Reader, &format!("window.__bb.selectText({})", Value::from(arg)));
                "ok".into()
            }
            "key" => {
                let k = KeyPress { name: Some(KeyName::F(10)), mods: Mods { shift: true, ..Mods::default() }, text: None, repeat: false };
                self.focus.focus(Fid::Reader);
                if self.body_menu_key(cx, &k) { "ok".into() } else { "not taken".into() }
            }
            "text" => {
                let [x, y] = nums[..] else { return "usage: body text X Y".into() };
                if !self.reader.on_text(x, y) { return "not on the text body".into(); }
                self.body_text_menu(cx, (x, y), false);
                "ok".into()
            }
            "choose" if !arg.is_empty() => {
                let Some(m) = self.menu.as_ref() else { return "no menu".into() };
                let found = m.items.iter().find(|i| i.label.replace('&', "").starts_with(arg)).map(|i| (i.id.clone(), i.enabled));
                match found {
                    Some((id, true)) => { self.menu_chose(cx, id); format!("ok {}", self.body.last) }
                    Some((_, false)) => "disabled".into(),
                    _ => format!("no row {arg}"),
                }
            }
            _ => "usage: body [at X Y|select TEXT|key|text X Y|choose LABEL]".into(),
        }
    }

    fn body_probe(&self) -> Value {
        let ours = self.menu.as_ref().is_some_and(|m| m.root().items.iter().any(|i| matches!(i.id, Pick::Body(_))));
        let hit = self.body.seen.as_ref().map(|h| json!({
            "seq": h.seq, "x": h.x, "y": h.y, "keyboard": h.keyboard, "selection": h.selection.chars().take(200).collect::<String>(),
            "selection_chars": h.selection.chars().count(), "cut": h.cut, "partial": h.partial,
            "link": h.link.as_ref().map(|l| match l { Link::Web(u) => json!({"web": u}), Link::Mail { url, address, more, .. } => json!({"mail": url, "address": address, "more": more}) }),
            "link_text": h.link_text, "quoted": h.quoted,
            "image": h.image.as_ref().map(|i| json!({"src": match &i.src { ImgSrc::Data { mime, b64 } => format!("data:{mime} ({} chars)", b64.len()), ImgSrc::Remote(u) => u.clone() }, "loaded": i.loaded})),
        }));
        let rows: Vec<Value> = self.menu.as_ref().filter(|_| ours)
            .map(|m| m.items.iter().map(|i| json!({"label": i.label.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&"), "enabled": i.enabled, "hint": i.hint})).collect())
            .unwrap_or_else(|| self.body.rows.iter().map(|(l, on)| json!({"label": l, "enabled": on})).collect());
        json!({
            "open": ours,
            "menu_rect": self.menu.as_ref().filter(|_| ours).map(|m| { let r = m.rect(); [r.x, r.y, r.w, r.h] }),
            "rows": rows,
            "hit": hit,
            "native": self.body.native,
            "refocus": self.body.refocus,
            "last": self.body.last,
            "links": self.rx.links,
            "status": self.status,
            "web_focus": self.rx.web_focus,
            "seq": self.rx.seq,
            "revealed": self.rx.revealed,
            "slot": self.body_page_slot(&BodyPage::Reader).map(|r| [r.x, r.y, r.w, r.h]),
            "page": self.body.open.as_ref().map(|(p, _)| match p { BodyPage::Reader => "reader".to_string(), BodyPage::Card(id) => format!("card {id}") }),
            "menu_for": self.rx.menu_for,
            "cards": self.reader.card_slots.iter().map(|s| json!({"id": s.id, "slot": [s.slot.x, s.slot.y, s.slot.w, s.slot.h],
                "page": self.card_page(&s.id).map(|p| json!({"seq": p.0, "placed": p.1, "links_off": p.2})),
                "on_screen": self.body_page_slot(&BodyPage::Card(s.id.clone())).is_some()})).collect::<Vec<_>>(),
            "focus": self.focus.focused().map(|f| format!("{f:?}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{card_show, fetch_current, link_url, name_of, page_is_open, report_current};

    /// A unified-inbox row's page: the fetched message has the server id, the reader's open row
    /// the row id with its login; it is the same message (before, every report of it was dropped).
    #[test]
    fn a_unified_row_page_is_the_open_message() {
        let row = crate::unified::row_id("ada@example.com", None, "M7");
        assert!(page_is_open(None, Some("M7"), Some(&row)));
        assert!(page_is_open(None, Some("M7"), Some("M7")), "a plain row");
        assert!(!page_is_open(None, Some("M8"), Some(&row)), "the next message loading");
        assert!(!page_is_open(None, Some("M7"), Some(&crate::unified::row_id("ada@example.com", None, "M9"))));
        assert!(!page_is_open(None, None, Some(&row)));
        assert!(!page_is_open(None, Some("M7"), None));
        let shared = crate::unified::row_id("ada@example.com", Some("g1"), "M7");
        assert!(page_is_open(None, Some("M7"), Some(&shared)));
        // the row the page was shown for, exactly: bob's M7 is not alice's M7
        let bob = crate::unified::row_id("bob@example.com", None, "M7");
        assert!(page_is_open(Some(&row), Some("M7"), Some(&row)));
        assert!(!page_is_open(Some(&bob), Some("M7"), Some(&row)), "another account's message of the same id");
        assert!(!page_is_open(Some(&row), Some("M7"), Some("M7")), "the plain row of the account on screen");
    }
    use crate::ui::body_menu::Link;
    use crate::ui::webview::{link_action, LinkAct};

    /// Open link and Compose to go with the page's own links-off state: a card reported as
    /// phishing opens nothing even while the open message's links are on, and the other way round.
    #[test]
    fn a_link_row_follows_its_own_page_links() {
        let web = Link::Web("https://news.example.net/a".into());
        let mail = Link::Mail { url: "mailto:a@b.example".into(), address: "a@b.example".into(), more: 0, subject: false, body: false };
        for l in [&web, &mail] {
            let u = link_url(Some(l)).unwrap();
            assert_eq!(link_action(&u, true), LinkAct::Refuse, "{u}: the card's links are off");
            assert_ne!(link_action(&u, false), LinkAct::Refuse, "{u}: the card's links are on");
        }
        assert_eq!(link_url(None), None);
    }

    /// A card page parked under the open menu still counts (the keyboard goes back to it after).
    #[test]
    fn a_parked_card_page_still_has_its_show() {
        assert_eq!(card_show(Some((Some(3), false, false)), true), Some(3), "parked under the menu");
        assert_eq!(card_show(Some((Some(3), true, false)), true), Some(3));
        assert_eq!(card_show(Some((None, true, false)), true), None, "the view is on another show");
        assert_eq!(card_show(Some((Some(3), true, false)), false), None, "the card left the conversation");
        assert_eq!(card_show(None, true), None);
    }

    /// A picture fetched for message A is dropped once the user moved to B, or a newer fetch began.
    #[test]
    fn a_slow_picture_is_dropped_when_the_message_changed() {
        let pending = (2, "A".to_string());
        assert!(fetch_current(Some(&pending), 2, "A", "A"));
        assert!(!fetch_current(Some(&pending), 2, "A", "B"), "moved to another message");
        assert!(!fetch_current(Some(&pending), 1, "A", "A"), "an older fetch");
        assert!(!fetch_current(None, 2, "A", "A"));
    }

    #[test]
    fn a_link_text_is_a_name_only_when_it_looks_like_one() {
        assert_eq!(name_of("Ada Fernwood", "ada@example.com"), "Ada Fernwood");
        assert_eq!(name_of("Write to the editor", "e@example.net"), "");
        assert_eq!(name_of("e@example.net", "e@example.net"), "");
        assert_eq!(name_of("", "e@example.net"), "");
        assert_eq!(name_of("Click Here Now Please Today", "e@example.net"), "");
        assert_eq!(name_of("Mary-Jane O'Neil", "m@example.net"), "Mary-Jane O'Neil");
    }

    /// While message B's page loads, message A's page (still revealed) takes right-clicks: its
    /// reports are of show 4 while show 5 is asked for, and open nothing.
    #[test]
    fn only_the_latest_revealed_show_opens_a_menu() {
        assert!(report_current(4, 4, 4, 4));
        assert!(!report_current(4, 5, 4, 5), "B asked for, A still revealed");
        assert!(!report_current(5, 5, 4, 5), "B not revealed yet");
        assert!(!report_current(4, 4, 4, 5), "the view has moved on");
        assert!(!report_current(0, 0, 0, 0));
    }
}
