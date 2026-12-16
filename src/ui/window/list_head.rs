//! The list pane's head (kit `.pane-head`): the folder's name, the tabs All / Unread / Starred,
//! refresh and more; with several messages selected, the selection bar (kit `.selbar`) instead.

use crate::ui::tokens as tk;
use super::*;
use mdshared_ui::controls::{button, checkbox, ChoiceLook};

#[test]
fn opening_virtual_folders_resolves_unified_views_and_exact_ids() {
    let shell = Shell::new(true);
    for (id, expected, unread) in [
        (crate::unified::FOLDER_ID, vec!["a", "b", "c"], vec!["a", "b"]),
        (crate::shared_mail::ALL_MAIL, vec!["a", "b", "c", "d"], vec!["a", "b", "d"]),
        (crate::unified::UNREAD_FOLDER, vec!["a", "b", "d"], vec!["a", "b", "d"]),
        (crate::unified::STARRED_FOLDER, vec!["a", "c"], vec!["a"]),
    ] {
        let filter = shell.folder_list_filter(id);
        let row = |id, folder: &str, unread: bool, starred: bool| json!({"id":id,"mailboxIds":{folder:true},"keywords":{"$seen":!unread,"$flagged":starred}});
        let (source, writes) = crate::unified::scope_tests::fixture("open-fixture", "fixture",
            vec![json!({"id":"inbox","role":"inbox"}), json!({"id":"projects"})],
            vec![row("a","inbox",true,true), row("b","inbox",true,false), row("c","inbox",false,true), row("d","projects",true,false)]);
        let scope = crate::unified::resolved_sources(Default::default(), vec![source.clone()], crate::unified::View::from_filter(&filter));
        let (rows, scope) = if filter["unified"] == true {
            let ((rows, _, _), scope) = crate::unified::page_resolved(scope, &Default::default(), &Default::default(), 50, false);
            (rows, scope)
        } else {
            let (page, _) = mail::fetch_view(&source.client, filter, 50, &[], None, false, Default::default()).unwrap();
            (page.emails, (*page.mail_scope.unwrap()).clone())
        };
        scope.prepare(&Default::default()).unwrap().write();
        let mut listed: Vec<_> = rows.iter().map(|m| crate::unified::real_id(m["id"].as_str().unwrap())).collect();
        listed.sort_unstable();
        assert_eq!(listed, expected, "{id}");
        assert_eq!(*writes.lock().unwrap(), unread.into_iter().map(|id| ("open-fixture".to_owned(), id.to_owned())).collect::<Vec<_>>());
    }
    assert_eq!(shell.folder_list_filter("__scheduled"), json!({"scheduled":true}));
    assert!(shell.folder_list_filter(mail::STARRED).to_string().contains("$flagged"));
}

pub(super) enum PendingRead {
    Live(Option<Arc<crate::mail_scope::ResolvedScope>>, crate::mail_scope::ReadPlan),
    Demo(usize, Vec<(String, usize)>),
}

/// The list's tab: which of the folder's messages it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab { #[default] All, Unread, Starred }

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::All, Tab::Unread, Tab::Starred];
    pub fn label(self) -> &'static str { match self { Tab::All => "All", Tab::Unread => "Unread", Tab::Starred => "Starred" } }
    /// The search predicate (gsearch) the tab adds.
    pub fn predicate(self) -> Option<&'static str> { match self { Tab::All => None, Tab::Unread => Some("is:unread"), Tab::Starred => Some("is:starred") } }
    /// Whether a message (its JMAP keywords) is shown on this tab.
    fn shows(self, m: &Value) -> bool {
        match self {
            Tab::All => true,
            Tab::Unread => m["keywords"]["$seen"] != true,
            Tab::Starred => m["keywords"]["$flagged"] == true,
        }
    }
}

#[test]
fn a_tag_search_with_a_folder_operator_names_both() {
    let mut shell = Shell::new(true);
    mail::install_mailboxes("tags", "test-tags", vec![json!({"id": "tr", "role": "trash"})]);
    shell.tree.sync(&[], &[mail::Tag { id: "blue".into(), name: "Blue".into(), ..Default::default() }], |_| false);
    shell.searching = Some(ActiveSearch { text: "in:trash".into(), scope: SearchScope::Tag("blue".into()), date_preset: None });
    let title = shell.search_scope_title();
    mail::install_mailboxes("tags", "test-tags", vec![]);
    assert_eq!(title, "Trash · Blue");
}

#[test]
fn trash_search_title_keeps_the_unified_starred_or_unread_restriction() {
    let mut shell = Shell::new(true);
    for (id, expected) in [(crate::unified::STARRED_FOLDER, "Trash · Starred"),
                           (crate::unified::UNREAD_FOLDER, "Trash · Unread")] {
        shell.searching = Some(ActiveSearch { text: "in:trash".into(), scope: SearchScope::Folder(id.into()), date_preset: None });
        assert_eq!(shell.search_scope_title(), expected);
    }
}

#[test]
fn local_starred_uses_the_explicit_trash_mailbox_and_names_both() {
    mail::install_mailboxes("starred", "local-starred", vec![json!({"id": "trash", "role": "trash"})]);
    let scope = SearchScope::Folder(mail::STARRED.into());
    let filter = scope.filter("in:trash");
    let tagged = |flagged| json!({"mailboxIds": {"trash": true}, "keywords": {"$flagged": flagged}});
    assert_eq!(crate::thread_rows::matches(&filter, &tagged(true)), Some(true));
    assert_eq!(crate::thread_rows::matches(&filter, &tagged(false)), Some(false));
    let mut shell = Shell::new(true);
    shell.searching = Some(ActiveSearch { text: "in:trash".into(), scope, date_preset: None });
    assert_eq!(shell.search_scope_title(), "Trash · Starred");
}

/// What the selection bar does to the selected messages (the mockup's order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelAct { Archive, Delete, Read, Move, Tag, Spam }

impl SelAct {
    pub(super) const ALL: [SelAct; 6] = [SelAct::Archive, SelAct::Delete, SelAct::Read, SelAct::Move, SelAct::Tag, SelAct::Spam];
    fn icon(self) -> &'static str {
        match self {
            SelAct::Archive => icons::ARCHIVE, SelAct::Delete => icons::DELETE, SelAct::Read => icons::UNREAD,
            SelAct::Move => icons::MOVE_TO, SelAct::Tag => icons::TAG, SelAct::Spam => icons::SPAM,
        }
    }
    pub(super) fn tip_label(self) -> &'static str { self.label() }
    /// The label with what the action will do now: "Mark as unread" when every selected message is read, "Not spam" in Junk.
    pub(super) fn label_for(self, unread: bool, junk: bool) -> &'static str {
        match self {
            SelAct::Read if !unread => "Mark as unread",
            SelAct::Spam if junk => "Not spam",
            _ => self.label(),
        }
    }
    fn label(self) -> &'static str {
        match self {
            SelAct::Archive => "Archive", SelAct::Delete => "Delete", SelAct::Read => "Mark as read",
            SelAct::Move => "Move to", SelAct::Tag => "Tag", SelAct::Spam => "Report spam",
        }
    }
}

/// A part of the list head.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeadPart { Name, Tab(Tab), Refresh, More, Check, Sel(SelAct), SelMore, Clear, Filters, Chip(usize), FilterOverflow, ClearAll, RetentionOn, Retry, ApprovalReview }

impl HeadPart {
    /// The tooltip of an icon button (`window/tips.rs` adds the key).
    pub(super) fn tip_label(self) -> Option<&'static str> {
        Some(match self {
            HeadPart::Refresh => "Refresh",
            HeadPart::More => "More",
            HeadPart::SelMore => "More actions",
            HeadPart::Filters => "Search filters",
            HeadPart::Sel(a) => a.label(),
            _ => return None,
        })
    }
}

const PAD_L: f32 = 14.0;
const PAD_R: f32 = 8.0;
const GAP: f32 = 4.0;
const SEL_GAP: f32 = 2.0;
const BTN: f32 = 32.0;
const SWITCH_H: f32 = 28.0;
const SWITCH_PAD: f32 = 8.0;
const TICK: f32 = 16.0;

impl Shell {
    /// Whether the head is the selection bar: in check mode (an avatar, x, Space) or with several
    /// selected. It takes the head's place at the head's height, so the rows never move.
    pub(super) fn selection_bar(&self) -> bool { self.mlist.checks() }

    /// Whether the open list has tabs (the scheduled view has none).
    pub(super) fn tabs_shown(&self) -> bool { self.open.as_deref() != Some("__scheduled") && self.searching.is_none() }

    /// Where the active tab's underline belongs (x, width), from the last frame's tab places.
    pub(super) fn tab_underline_target(&self) -> Option<(f32, f32)> {
        let r = self.head_geo.iter().find(|(part, _)| *part == HeadPart::Tab(self.tab)).map(|(_, r)| *r)?;
        Some((r.x + SWITCH_PAD, r.w - 2.0 * SWITCH_PAD))
    }

    /// The list filter for folder `id` on the current tab (the scheduled view has no tabs).
    pub(super) fn folder_list_filter(&self, id: &str) -> Value {
        match self.tab.predicate() {
            Some(p) if id != "__scheduled" => mail::folder_filter(id, Some(p)),
            _ => crate::folder_filter_for(Some(id.to_string()), None),
        }
    }

    /// The demo's rows for a list on the current tab: `base` as it is on All, else the hits
    /// whose keywords the tab shows.
    pub(super) fn demo_tabbed(&self, base: DemoList) -> DemoList {
        let Session::Demo { account } = self.session else { return base };
        let base = match base {
            DemoList::Folder(id) if crate::unified::is_folder(&id) => {
                DemoList::Search { account, hits: demo::unified_hits(account, &self.demo_login(account), &id, self.demo_now, None) }
            }
            _ => base,
        };
        if self.tab == Tab::All || !self.tabs_shown() { return base; }
        let (account, hits) = match base {
            DemoList::Folder(id) => (account, (0..demo::total(account, &id)).map(|k| (id.clone(), k)).collect::<Vec<_>>()),
            DemoList::Search { account, hits } => (account, hits),
        };
        let hits = hits.into_iter().filter(|(id, k)| self.tab.shows(&demo::message(account, id, *k, self.demo_now))).collect();
        DemoList::Search { account, hits }
    }

    /// The list shown again from the top (a tab, refresh in the demo).
    pub(super) fn relist(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(search) = self.searching.clone() {
            self.load_search(cx, search);
        } else if let Some(id) = self.open_tag.clone() {
            self.load_tag(cx, &id);
        } else if let Some(id) = self.open.clone() {
            let filter = self.folder_list_filter(&id);
            let demo = self.demo_tabbed(DemoList::Folder(id));
            self.load_list(cx, filter, Some(demo));
        }
    }

    fn mark_all_read_allowed(&self) -> bool {
        if self.conn.down() { return false; }
        if self.search_pending() {
            return matches!(self.session, Session::Live { .. } | Session::Demo { .. });
        }
        if mail::list_loading() || mail::list_scope_reason().is_some() { return false; }
        let filter = mail::list_filter();
        match &self.session {
            Session::Live { client } => mail::list_scope().is_some_and(|scope| scope.can_write()) &&
                filter["__sharedAccount"].as_str().is_none_or(|account| {
                    crate::shared_mail::check_read_filter(client, client.login_key(), account, &filter["filter"]).is_ok()
                }),
            Session::Demo { .. } => self.demo_list.is_some(),
            _ => false,
        }
    }

    pub(super) fn mark_all_read(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.search_pending() {
            self.run_search(cx, false);
            if mail::list_loading() {
                self.fm.mark_read_after_search = Some(mail::list_generation());
                return;
            }
        }
        if !self.mark_all_read_allowed() || self.fm.pending_read.is_some() { return; }
        let generation = mail::list_generation();
        let loaded = self.loaded_mark_read_ids();
        let details = crate::mail_scope::read_scope_text(&self.scope_words(), &mail::list_request().query);
        match &self.session {
            Session::Live { client } => {
                let Some(scope) = mail::list_scope() else { return; };
                let displayed = scope.clone();
                self.prepare_live_mark_read(cx, client.clone(), Some(displayed), details, move || Ok(scope), loaded);
            }
            Session::Demo { account } => {
                let Some(list) = &self.demo_list else { return; };
                let (account, hits) = match list {
                    DemoList::Folder(id) => (*account, (0..demo::total(*account, id)).map(|k| (id.clone(), k)).collect()),
                    DemoList::Search { account, hits } => (*account, hits.clone()),
                };
                self.prepare_demo_mark_read(cx, generation, details, account, hits);
            }
            _ => {}
        }
    }

    fn loaded_mark_read_ids(&self) -> std::collections::HashSet<String> {
        let mut loaded = std::collections::HashSet::new();
        if !mail::list_loading() {
            mail::visit_list_messages(|id, _| { loaded.insert(id.to_owned()); });
        }
        loaded
    }

    pub(super) fn mark_sidebar_read(&mut self, cx: &mut Cx<'_, Msg>, id: &str, tree: bool) {
        if self.fm.pending_read.is_some() || self.conn.down() { return; }
        let title = self.tree.label(&Key::Folder(id.to_owned()));
        let mut details = if tree { format!("{title} and its subfolders") } else { title };
        if let Some(account) = self.accounts.get(self.active) {
            details.push_str(&format!(" · {}", account.email));
        }
        match &self.session {
            Session::Live { client } => {
                let id = id.to_owned();
                let session = client.clone();
                let loaded = self.loaded_mark_read_ids();
                self.prepare_live_mark_read(cx, session.clone(), None, details.clone(), move || {
                    let shared = crate::shared_mail::folder_ref(&id);
                    let (login, account, root) = shared.unwrap_or((session.login_key(), &session.account, &id));
                    if login != session.login_key() { return Err("The folder belongs to another login.".into()); }
                    let scope = crate::mail_scope::ResolvedScope::folder(session.in_account(Some(account)), login.to_owned(),
                        root, tree, shared.is_some(), details)?;
                    Ok(Arc::new(scope))
                }, loaded);
            }
            Session::Demo { account } => {
                let account = *account;
                let folders = if tree { crate::folders::subtree(&mail::mailboxes(), id) } else { vec![id.to_owned()] };
                let hits = folders.into_iter().flat_map(|id| (0..demo::total(account, &id)).map(move |k| (id.clone(), k))).collect();
                self.prepare_demo_mark_read(cx, mail::list_generation(), details, account, hits);
            }
            _ => {}
        }
    }

    fn prepare_live_mark_read(&mut self, cx: &mut Cx<'_, Msg>, client: Arc<jmap::Client>,
                              displayed: Option<Arc<crate::mail_scope::ResolvedScope>>, details: String,
                              resolve: impl FnOnce() -> Result<Arc<crate::mail_scope::ResolvedScope>, String> + Send + 'static,
                              loaded: std::collections::HashSet<String>) {
        let generation = mail::list_generation();
        self.status = "Counting unread messages…".as_info();
        std::thread::spawn(move || {
            let plan = resolve().and_then(|scope| scope.prepare(&loaded));
            post::hop(move |sh, cx| {
                if !sh.is_live(&client) || mail::list_generation() != generation || sh.fm.ask.is_some() { return; }
                if displayed.is_some() && sh.search_pending() {
                    sh.run_search(cx, false);
                    return;
                }
                if displayed.as_ref().is_some_and(|scope| !mail::list_scope().is_some_and(|current| Arc::ptr_eq(&current, scope))) {
                    sh.status = "The list changed. Run Mark all as read again.".as_warning();
                    return cx.request_redraw_all();
                }
                match plan {
                    Ok(plan) => {
                        let details = crate::mail_scope::add_read_accounts(details, plan.account_labels());
                        sh.offer_mark_read(cx, generation, details, plan.count(), plan.beyond_loaded, PendingRead::Live(displayed, plan));
                    }
                    Err(error) => { sh.status = error.as_warning(); cx.request_redraw_all(); }
                }
            });
        });
        cx.request_redraw_all();
    }

    fn prepare_demo_mark_read(&mut self, cx: &mut Cx<'_, Msg>, generation: u64, details: String, account: usize, mut hits: Vec<(String, usize)>) {
        let details = crate::mail_scope::add_read_accounts(details, self.accounts.iter().filter(|row| row.demo_index == Some(account)).map(|row| &row.email));
        let loaded = self.loaded_mark_read_ids();
        hits.retain(|(id, k)| demo::message(account, id, *k, self.demo_now)["keywords"]["$seen"] != true);
        let beyond_loaded = hits.iter().any(|(id, k)| demo::message(account, id, *k, self.demo_now)["id"]
            .as_str().is_some_and(|id| !loaded.contains(id)));
        self.offer_mark_read(cx, generation, details, hits.len(), beyond_loaded, PendingRead::Demo(account, hits));
    }

    fn scope_words(&self) -> String {
        mail::list_scope().map(|scope| scope.request.title.clone())
            .filter(|title| !title.is_empty()).unwrap_or_else(|| {
                let title = mail::list_request().title;
                if title.is_empty() { self.list_title() } else { title }
            })
    }

    fn offer_mark_read(&mut self, cx: &mut Cx<'_, Msg>, generation: u64, title: String, count: usize,
                       beyond_loaded: bool, pending: PendingRead) {
        if count == 0 { self.status = marked_note(0).into(); return cx.request_redraw_all(); }
        self.fm.pending_read = Some((generation, title.clone(), pending));
        if beyond_loaded {
            self.status.clear();
            self.ask_open(super::folder_menu::Ask::MarkRead { scope: title, count });
            cx.request_redraw_all();
        } else { self.answer_mark_read(cx, true); }
    }

    pub(super) fn answer_mark_read(&mut self, cx: &mut Cx<'_, Msg>, yes: bool) {
        let Some((generation, details, pending)) = self.fm.pending_read.take() else { return; };
        if !yes || generation != mail::list_generation() {
            return cx.request_redraw_all();
        }
        if matches!(&pending, PendingRead::Live(Some(_), _) | PendingRead::Demo(..)) && self.search_pending() {
            self.run_search(cx, false);
            return;
        }
        match pending {
            PendingRead::Live(scope, plan) => {
                if scope.as_ref().is_some_and(|scope| !self.mark_all_read_allowed() || !mail::list_scope().is_some_and(|current| Arc::ptr_eq(&current, scope))) {
                    self.status = "The list changed. Run Mark all as read again.".as_warning();
                    return cx.request_redraw_all();
                }
                let Session::Live { client } = &self.session else { return; };
                let client = client.clone();
                self.status = "Marking as read…".as_info();
                std::thread::spawn(move || {
                    let confirmed = plan.count();
                    let outcome = plan.execute();
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&client) { return; }
                        use crate::mail_scope::ReadOutcome;
                        match outcome {
                            ReadOutcome::Reconfirm(plan) if plan.count() > 0 && generation == mail::list_generation()
                                && sh.fm.ask.is_none() => {
                                let count = plan.count();
                                let summary = if count == confirmed { format!("The mailbox scope changed. Confirm these {count} messages again.") }
                                    else { format!("The scope changed from {confirmed} to {count} matching messages.") };
                                let revised = format!("{summary}\n{details}");
                                sh.offer_mark_read(cx, generation, revised, count, true, PendingRead::Live(scope, plan));
                            }
                            ReadOutcome::Reconfirm(plan) => sh.status = format!("{} of {confirmed} confirmed messages still match. No messages changed.", plan.count()).as_warning(),
                            ReadOutcome::Blocked(reason) => {
                                if let Some(scope) = &scope { mail::invalidate_read_scope(scope, &reason); }
                                sh.status = format!("No messages changed. {reason}").as_warning();
                            }
                            ReadOutcome::Applied { confirmed, marked, failures } => {
                                sh.status = if failures.is_empty() { marked_note(marked).into() }
                                    else { format!("Confirmed {confirmed}. Changed {marked}. Skipped {}. {}",
                                        confirmed - marked, crate::unified::source_errors(&failures)).as_warning() };
                                sh.reload_folders_from(false);
                                sh.reload_list();
                            }
                        }
                        cx.request_redraw_all();
                    });
                });
            }
            PendingRead::Demo(account, hits) => {
                let n = demo::mark_hits_read(account, &hits, self.demo_now);
                if matches!(self.session, Session::Demo { account: active } if active == account) {
                    let counts = demo::mailboxes(account);
                    mail::patch_mailboxes(|boxes| {
                        for b in boxes {
                            if let Some(count) = counts.iter().find(|c| c["id"] == b["id"]) {
                                b["unreadEmails"] = count["unreadEmails"].clone();
                                b["unreadThreads"] = count["unreadThreads"].clone();
                            }
                        }
                    });
                } else if let Some(row) = self.accounts.iter_mut().find(|row| row.demo_index == Some(account)) {
                    row.unread = demo::inbox_unread(account);
                }
                crate::listcache::with(|cache| cache.clear());
                self.folders_changed(cx);
                self.relist(cx);
                self.status = marked_note(n).into();
            }
        }
        cx.request_redraw_all();
    }

    /// A press on the head let go over the same part (or Enter on it).
    pub(super) fn head_part(&mut self, cx: &mut Cx<'_, Msg>, part: HeadPart) {
        let rect = self.head_rect(part).unwrap_or_default();
        match part {
            HeadPart::Name => {
                if self.folder_menu_available() {
                    self.open_folder_menu(cx, rect);
                }
            }
            HeadPart::Tab(t) => if t != self.tab { self.tab = t; self.relist(cx); },
            HeadPart::Refresh => self.refresh_mail(cx),
            HeadPart::Retry => self.retry_now(cx),
            HeadPart::ApprovalReview => self.ai_review_pending(cx),
            HeadPart::More => {
                let ids: Vec<String> = self.mlist.rows.iter().map(|r| r.id.clone()).collect();
                let all = if mail::has_more() { "Select all loaded" } else { "Select all" };
                let mut items = Vec::new();
                for part in &self.head_hidden {
                    match part {
                        HeadPart::Tab(t) => {
                            let mut item = Item::new(Pick::Do(reading::Cmd::ListTab(*t)), t.label());
                            if *t == self.tab { item = item.icon(icons::CHECK); }
                            items.push(item);
                        }
                        HeadPart::Refresh => items.push(Item::new(Pick::Do(reading::Cmd::Refresh), "Refresh").icon(icons::RELOAD)),
                        _ => {}
                    }
                }
                items.extend(vec![
                    Item::new(Pick::Do(reading::Cmd::SelectAll), all).icon(icons::CHECK).hint("Ctrl+A"),
                    Item::new(Pick::Do(reading::Cmd::MarkAllRead), "Mark all as read").icon(icons::UNREAD).enabled(self.mark_all_read_allowed()),
                ]);
                self.mail_menu(cx, (rect.right() - 220.0, rect.bottom()), ids, items, true);
                self.head_menu = Some(part);
            }
            HeadPart::SelMore => {
                let ids = self.targets(true);
                let items: Vec<Item<Pick>> = self.sel_hidden.iter().map(|a| {
                    let cmd = self.sel_cmd(*a, &ids);
                    Item::new(Pick::Do(cmd.clone()), self.sel_label(*a, &ids)).icon(a.icon()).enabled(self.selection_action_allowed(&cmd, &ids))
                }).collect();
                self.mail_menu(cx, (rect.right() - 220.0, rect.bottom()), ids, items, true);
                self.head_menu = Some(part);
            }
            HeadPart::Check => {
                if self.mlist.selected_count() >= self.mlist.rows.len() { self.leave_checks(cx); } else {
                    self.mlist.select_all();
                    self.selection_changed(cx);
                }
            }
            HeadPart::Clear => self.leave_checks(cx),
            HeadPart::Filters => { if self.sx.panel.is_some() { self.close_filters(cx); } else { self.open_filters(cx); } }
            HeadPart::Chip(_) | HeadPart::ClearAll => self.chip_removed(cx, part),
            HeadPart::FilterOverflow => self.chip_overflow_menu(cx, rect),
            HeadPart::RetentionOn => self.retention_offer(cx),
            HeadPart::Sel(SelAct::Tag) => self.tag_menu(cx, true, (rect.x, rect.bottom())),
            HeadPart::Sel(a) => {
                let ids = self.targets(true);
                let c = self.sel_cmd(a, &ids);
                self.set_menu_targets(ids, true);
                self.mail_cmd(cx, c);
            }
        }
        cx.request_redraw_all();
    }

    /// The selection bar button's name for `ids`, as it flips with them (see [`SelAct::label_for`]).
    pub(super) fn sel_label(&self, a: SelAct, ids: &[String]) -> &'static str {
        // each row as a whole: a conversation's or a similar-emails group's messages (`row_view`)
        let unread = ids.iter().filter_map(|i| mail::row_view(i)).any(|m| crate::thread_rows::unread(&m));
        let junk = self.acting_role(ids) == "junk";
        if a == SelAct::Archive {
            if let Some((_, label)) = self.archive_slot(ids, self.mail_action_folder(), true) { return label; }
        }
        a.label_for(unread, junk)
    }

    pub(super) fn selection_summary_actions(&self, ids: &[String]) -> [(&'static str, bool); 5] {
        std::array::from_fn(|i| {
            let action = SelAct::ALL[i];
            (self.sel_label(action, ids), self.selection_action_allowed(&self.sel_cmd(action, ids), ids))
        })
    }

    /// The mail command of a selection bar action on `ids`.
    fn sel_cmd(&self, a: SelAct, ids: &[String]) -> reading::Cmd {
        use reading::Cmd;
        match a {
            SelAct::Archive => Cmd::Mail(reading::SLOT.into()),
            SelAct::Delete => Cmd::Mail("delete".into()),
            SelAct::Read => {
                let unread = ids.iter().filter_map(|i| mail::row_view(i)).any(|m| crate::thread_rows::unread(&m));
                Cmd::Mail(if unread { "read!" } else { "unread!" }.into())
            }
            SelAct::Spam => {
                let junk = self.acting_role(ids) == "junk";
                Cmd::Mail(if junk { "notspam" } else { "spam" }.into())
            }
            SelAct::Move => Cmd::Move,
            SelAct::Tag => Cmd::Tag,
        }
    }

    fn selection_action_allowed(&self, cmd: &reading::Cmd, ids: &[String]) -> bool {
        let action = match cmd {
            reading::Cmd::Mail(action) => action.as_str(),
            reading::Cmd::Move => "move",
            reading::Cmd::Tag => "tag",
            _ => return true,
        };
        self.list_action_error(ids, action).is_none()
    }

    /// The head's part under the pointer.
    pub(super) fn head_at(&self, x: f32, y: f32) -> Option<HeadPart> {
        self.head_geo.iter().find(|(_, r)| r.contains(x, y)).map(|(p, _)| *p)
    }

    /// Whether the list title acts as a folded folder-menu trigger (SG-3).
    pub(super) fn folder_menu_available(&self) -> bool {
        self.folded() && self.has_folders() && !self.selection_bar()
            && self.searching.is_none() && self.search.text().trim().is_empty()
    }

    /// The head's keyboard stops, in order (the name is a stop when the folded folder menu is available).
    pub(super) fn head_stops(&self) -> Vec<HeadPart> {
        let folder_btn = self.folder_menu_available();
        self.head_geo.iter().map(|(p, _)| *p)
            .filter(|p| *p != HeadPart::Name || folder_btn)
            .collect()
    }

    pub(super) fn head_rect(&self, part: HeadPart) -> Option<Rect> {
        self.head_geo.iter().find(|(p, _)| *p == part).map(|(_, r)| *r)
    }

    /// Draws the head (or the selection bar) in `head` and records its parts.
    pub(super) fn draw_list_head(&mut self, p: &mut Painter, head: Rect) {
        self.head_geo.clear();
        self.head_hidden.clear();
        if self.menu.is_none() { self.head_menu = None; }
        if self.selection_bar() { return self.draw_selection_bar(p, head); }
        let pal = self.col.pal;
        let m = self.m;
        if self.searching.is_some() || !self.search.text().trim().is_empty() { return self.draw_results_head(p, head); }
        let name = self.list_title();
        let more = Rect::new(head.right() - PAD_R - BTN, (head.cy() - BTN / 2.0).round(), BTN, BTN);
        let tabs = if self.tabs_shown() {
            let mut order = vec![self.tab];
            order.extend(Tab::ALL.into_iter().filter(|t| *t != self.tab));
            order
        } else { Vec::new() };
        let mut actions: Vec<(HeadPart, f32)> = tabs.into_iter().map(|t| (
            HeadPart::Tab(t), p.measure(Face::Semibold, m.text_small, t.label()) + 2.0 * SWITCH_PAD,
        )).collect();
        actions.push((HeadPart::Refresh, BTN));
        let folder_menu_btn = self.folder_menu_available();
        let chev_w = if folder_menu_btn { 18.0 } else { 0.0 };
        let name_min = p.measure(Face::Semibold, m.text_title, &name).min(64.0) + chev_w;
        let room = more.x - GAP - head.x - PAD_L - 8.0 - GAP;
        let widths = actions.iter().map(|(_, w)| w + GAP).collect::<Vec<_>>();
        let shown = layout::toolbar_prefix(room - name_min, &widths, 0.0, false);
        self.head_hidden.extend(actions[shown..].iter().map(|(p, _)| *p));
        let tabs_w: f32 = widths[..shown].iter().sum();
        let room = (room - tabs_w).max(0.0);
        let text_w = p.measure(Face::Semibold, m.text_title, &name).min((room - chev_w).max(0.0));
        let nr = Rect::new(head.x + PAD_L, head.y, text_w + chev_w, head.h);
        let btn = Rect::new((nr.x - 6.0).max(head.x), (head.cy() - SWITCH_H / 2.0).round(), nr.w + 10.0, SWITCH_H);
        if folder_menu_btn {
            self.part_fill(p, btn, HeadPart::Name);
        }
        p.text(Face::Semibold, m.text_title, nr.x, nr.cy(), &name, pal.text, text_w + 1.0);
        if folder_menu_btn {
            p.icon(glyph::DOWN, 12.0, nr.x + text_w + 10.0, nr.cy(), pal.muted);
        }
        self.head_geo.push((HeadPart::Name, if folder_menu_btn { btn } else { nr }));
        let mut x = nr.right() + 8.0 + GAP;
        let y = (head.cy() - SWITCH_H / 2.0).round();
        for t in Tab::ALL {
            let part = HeadPart::Tab(t);
            let Some((_, w)) = actions[..shown].iter().copied().find(|(p, _)| *p == part) else { continue };
            let r = Rect::new(x, y, w, SWITCH_H);
            self.part_fill(p, r, part);
            let lit = t == self.tab;
            p.text(Face::Semibold, m.text_small, r.x + SWITCH_PAD, r.cy(), t.label(), if lit { pal.text } else { pal.muted }, w);
            if lit {
                // the underline glides from tab to tab (`fx.tab_ul`, from the animator), standing where the tab is when nothing moves
                let (ux, uw) = self.fx.tab_ul.unwrap_or((r.x + SWITCH_PAD, w - 2.0 * SWITCH_PAD));
                p.rbox(Rect::new(ux, r.bottom() + 2.0, uw, 2.0), tk::RADIUS_HAIR, pal.accent);
            }
            self.head_geo.push((part, r));
            x += w + GAP;
        }
        // (a list on its way shows its skeleton, not words)
        if !self.head_hidden.contains(&HeadPart::Refresh) {
            let refresh = Rect::new(more.x - GAP - BTN, more.y, BTN, BTN);
            self.icon_button(p, refresh, HeadPart::Refresh, icons::RELOAD);
        }
        self.icon_button(p, more, HeadPart::More, icons::MORE);
    }

    /// The head of a search's results (mockup `mail-search-filters`): "Results", how many were
    /// found and where, and the Filters button.
    fn draw_results_head(&mut self, p: &mut Painter, head: Rect) {
        self.head_hidden.push(HeadPart::Refresh);
        let (pal, m) = (self.col.pal, self.m);
        let tw = p.measure(Face::Semibold, m.text_title, "Results");
        let nr = Rect::new(head.x + PAD_L, head.y, tw, head.h);
        p.text(Face::Semibold, m.text_title, nr.x, nr.cy(), "Results", pal.text, tw + 1.0);
        self.head_geo.push((HeadPart::Name, nr));
        let (total, _) = mail::list_counts();
        let found = if self.search_pending() || mail::list_loading() { "Searching\u{2026}".to_string() }
            else if mail::list_scope().is_some_and(|scope| !scope.failures.is_empty()) { format!("{} found · Partial results", fmt_count(total)) }
            else { format!("{} found in {}", fmt_count(total), self.search_scope_title()) };
        p.text(Face::Ui, m.text_small, nr.right() + 6.0, head.cy(), &found, pal.muted, head.w - tw - 140.0);
        let more = Rect::new(head.right() - PAD_R - BTN, (head.cy() - BTN / 2.0).round(), BTN, BTN);
        self.icon_button(p, more, HeadPart::More, icons::MORE);
        let bw = button::width_with_icon(p, "Filters", button::Kind::Subtle);
        let r = Rect::new(more.x - GAP - bw, (head.cy() - 28.0 / 2.0).round(), bw, 28.0);
        let t = Target::ListHead(HeadPart::Filters);
        let look = button::Look { hovered: self.hover == Some(t), pressed: self.pressed == Some(t), open: self.sx.panel.is_some() || !self.result_chips().is_empty(), ..Default::default() };
        button::draw_with_icon(p, &pal, r, Some(icons::FILTER), "Filters", button::Kind::Subtle, look);
        self.head_geo.push((HeadPart::Filters, r));
    }

    pub(super) fn list_title(&self) -> String {
        if let Some(id) = &self.open_tag {
            return self.tree.label(&Key::Tag(id.clone()));
        }
        self.open.as_deref().and_then(|id| self.tree.folder(id)).map(|f| f.name.clone()).unwrap_or_default()
    }

    fn search_scope_title(&self) -> String {
        let Some(search) = self.searching.as_ref() else { return String::new() };
        let resolved = mail::list_request().title;
        if !resolved.is_empty() { return self.scope_words(); }
        #[cfg(test)]
        { return self.describe_search_scope(&search.scope, &crate::gsearch::parse(&search.text)); }
        #[cfg(not(test))]
        { let _ = search; self.scope_words() }
    }

    pub(super) fn describe_search_scope(&self, scope: &SearchScope, parsed: &crate::gsearch::Parsed) -> String {
        let unified = matches!(scope, SearchScope::Folder(id) if crate::unified::is_folder(id));
        if let Some(role) = parsed.mailbox_role {
            let name = if role == "trash" { "Trash" } else { "Spam" };
            return match scope {
                SearchScope::Tag(id) => format!("{name} · {}", self.tree.label(&Key::Tag(id.clone()))),
                SearchScope::Folder(id) if id == crate::unified::STARRED_FOLDER || id == mail::STARRED => format!("{name} · Starred"),
                SearchScope::Folder(id) if id == crate::unified::UNREAD_FOLDER => format!("{name} · Unread"),
                _ => name.into(),
            };
        }
        match scope {
            SearchScope::Account => "All folders".into(),
            SearchScope::Tag(id) => self.tree.label(&Key::Tag(id.clone())),
            SearchScope::Folder(id) if id == "__scheduled" => "All folders".into(),
            SearchScope::Folder(id) => {
                let name = self.tree.label(&Key::Folder(id.clone()));
                if parsed.include_trash_and_junk && !unified && id != mail::STARRED { format!("{name} or Spam/Trash") }
                else { name }
            }
        }
    }

    fn draw_selection_bar(&mut self, p: &mut Painter, head: Rect) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(head, pal.on);
        p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        let n = self.mlist.selected_count();
        let all = n >= self.mlist.rows.len();
        let state = if all { checkbox::State::Checked } else { checkbox::State::Mixed };
        // the toolkit's mark sits 4 in from its rect and is as tall as the rect
        let tick = Rect::new(head.x + PAD_L, (head.cy() - TICK / 2.0).round(), TICK, TICK);
        checkbox::draw(p, &pal, Rect::new(tick.x - 4.0, tick.y, TICK + 4.0, TICK), "", state, ChoiceLook::default());
        self.head_geo.push((HeadPart::Check, tick.inset(-4.0)));
        // all the loaded rows of a longer list: said so (Select all reaches the loaded ones only)
        let label = if all && mail::has_more() { format!("{n} selected (loaded)") } else { format!("{n} selected") };
        let mut x = tick.right() + SEL_GAP + 10.0;
        let lw = p.measure(Face::Semibold, m.text, &label);
        p.text(Face::Semibold, m.text, x, head.cy(), &label, pal.text, lw + 1.0);
        x += lw + 10.0 + SEL_GAP;
        let cw = p.measure(Face::Ui, m.text, "Clear") + 24.0;
        let clear = Rect::new(head.right() - PAD_R - cw, (head.cy() - SWITCH_H / 2.0).round(), cw, SWITCH_H);
        let by = (head.cy() - BTN / 2.0).round();
        // the buttons that fit; the rest go into a "..." menu at the end
        let room = clear.x - SEL_GAP - x;
        let (shown, show_more) = selection_tools(room, false);
        self.sel_hidden = SelAct::ALL[shown..].to_vec();
        let ids = self.targets(true);
        let has_shared = ids.iter().any(|id| crate::shared_mail::is_shared(id));
        for a in &SelAct::ALL[..shown] {
            let r = Rect::new(x, by, BTN, BTN);
            let part = HeadPart::Sel(*a);
            if !has_shared || self.selection_action_allowed(&self.sel_cmd(*a, &ids), &ids) {
                self.icon_button(p, r, part, a.icon());
            } else {
                p.icon(a.icon(), m.icon, r.cx(), r.cy(), pal.faint);
                self.head_geo.push((part, r));
            }
            x += BTN + SEL_GAP;
        }
        if show_more {
            let more_x = x.min(clear.x - SEL_GAP - BTN);
            self.icon_button(p, Rect::new(more_x, by, BTN, BTN), HeadPart::SelMore, icons::MORE);
        }
        self.part_fill(p, clear, HeadPart::Clear);
        p.text_center(Face::Ui, m.text, clear, "Clear", pal.text);
        self.head_geo.push((HeadPart::Clear, clear));
    }

    fn icon_button(&mut self, p: &mut Painter, r: Rect, part: HeadPart, icon: &str) {
        self.part_fill(p, r, part);
        let ink = if self.hover == Some(Target::ListHead(part)) { self.col.pal.text } else { self.col.pal.muted };
        p.icon(icon, self.m.icon, r.cx(), r.cy(), ink);
        self.head_geo.push((part, r));
    }

    /// Builds the items for the grouped folder menu under the folded list title
    /// (fx-mail-sidebar-groups: scope-aware combined heading, then the active account's folders and tags).
    pub(super) fn build_folder_menu_items(&self, anchor: Rect) -> Vec<MarkedItem<Pick>> {
        use crate::ui::folder_tree::Section;
        let mut items: Vec<MarkedItem<Pick>> = Vec::new();
        let has_combined = self.tree.has_combined();
        if has_combined {
            items.push(Item::new(Pick::NavFolder(String::new()), self.tree.section_label(Section::AcrossAccounts)).heading());
            for key in self.tree.outline.children(Some(&Key::Section(Section::AcrossAccounts))) {
                let Key::Folder(id) = key else { continue };
                let label = menu::escape_access(&self.tree.sidebar_label(key));
                let hint = self.tree.folder(id).map(|f| f.count.clone()).unwrap_or_default();
                let on = self.open.as_deref() == Some(id.as_str()) && self.open_tag.is_none();
                let icon = combined_folder_glyph(id);
                items.push(Item::new(Pick::NavFolder(id.clone()), label).icon(icon).hint(hint).checked(on).into());
            }
        }
        if let Some(a) = self.accounts.get(self.active) {
            let mut acct = Item::new(Pick::OpenAccountMenu(anchor), menu::escape_access(&a.email));
            if has_combined { acct = acct.sep(); }
            items.push(MarkedItem::from(acct).lead(menu::Lead::Tile { text: initials(&a.name), fill: self.col.tile(&a.name) }));
        }
        fn push_folder(sh: &Shell, key: &Key, depth: usize, items: &mut Vec<MarkedItem<Pick>>) {
            let Key::Folder(id) = key else { return };
            let Some(f) = sh.tree.folder(id) else { return };
            let prefix = "  ".repeat(depth);
            let label = format!("{prefix}{}", menu::escape_access(&f.name));
            let on = sh.open.as_deref() == Some(id.as_str()) && sh.open_tag.is_none();
            items.push(Item::new(Pick::NavFolder(id.clone()), label)
                .icon(folder_icon(&f.icon)).hint(f.count.clone()).checked(on).into());
            if sh.tree.outline.is_expanded(key) {
                for child in sh.tree.outline.children(Some(key)) {
                    push_folder(sh, child, depth + 1, items);
                }
            }
        }
        for key in self.tree.outline.children(None) {
            if matches!(key, Key::Folder(_)) {
                push_folder(self, key, 0, &mut items);
            }
        }
        let user_folders = self.tree.outline.children(Some(&Key::Section(Section::Folders)));
        if !user_folders.is_empty() {
            items.push(Item::new(Pick::NavFolder(String::new()), Section::Folders.label()).sep().heading());
            for key in user_folders {
                push_folder(self, key, 0, &mut items);
            }
        }
        let tags = self.tree.outline.children(Some(&Key::Section(Section::Tags)));
        if !tags.is_empty() {
            items.push(Item::new(Pick::NavTag(String::new()), Section::Tags.label()).sep().heading());
            fn push_tag(sh: &Shell, key: &Key, depth: usize, items: &mut Vec<MarkedItem<Pick>>) {
                match key {
                    Key::Tag(id) => {
                        let prefix = "  ".repeat(depth);
                        let label = format!("{prefix}{}", menu::escape_access(&sh.tree.label(key)));
                        let on = sh.open_tag.as_deref() == Some(id.as_str());
                        items.push(Item::new(Pick::NavTag(id.clone()), label).icon(icons::TAG).checked(on).into());
                        if sh.tree.outline.is_expanded(key) {
                            for child in sh.tree.outline.children(Some(key)) {
                                push_tag(sh, child, depth + 1, items);
                            }
                        }
                    }
                    Key::TagGroup(_) => {
                        for child in sh.tree.outline.children(Some(key)) {
                            push_tag(sh, child, depth, items);
                        }
                    }
                    _ => {}
                }
            }
            for key in tags {
                push_tag(self, key, 0, &mut items);
            }
        }
        items
    }

    /// Opens a grouped folder menu under the list title when the sidebar is folded.
    pub(super) fn open_folder_menu(&mut self, cx: &mut Cx<'_, Msg>, anchor: Rect) {
        let items = self.build_folder_menu_items(anchor);
        if items.is_empty() { return; }
        let mut m = Menu::new_marked(items, anchor.x, anchor.bottom() + 2.0, false).around(anchor).min_width(280.0);
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
        self.head_menu = Some(HeadPart::Name);
        self.tip_hide();
    }

    /// A head part's hover or pressed fill; pressed too while the menu it opened is up.
    fn part_fill(&self, p: &mut Painter, r: Rect, part: HeadPart) {
        let t = Target::ListHead(part);
        if self.head_menu == Some(part) && self.menu.is_some() {
            p.rbox(r, self.m.radius, self.col.pal.press);
        } else if self.hover == Some(t) {
            p.rbox(r, self.m.radius, if self.pressed == Some(t) { self.col.pal.press } else { self.col.pal.hover });
        }
    }

}

fn marked_note(n: usize) -> String {
    match n { 0 => "Nothing to mark as read.".into(), 1 => "Marked 1 as read.".into(), n => format!("Marked {} as read.", fmt_count(n)) }
}

fn selection_tools(room: f32, menu_only: bool) -> (usize, bool) {
    let slot = BTN + SEL_GAP;
    let shown = layout::toolbar_prefix(room, &[slot; SelAct::ALL.len()], slot, menu_only);
    (shown, menu_only || shown < SelAct::ALL.len())
}
