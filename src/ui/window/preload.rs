//! The preload: the first page of a folder's list is kept in `listcache`, so opening it shows
//! its rows at once (the server's answer refreshes them behind, keeping the place) and the
//! skeleton only ever shows for a list nothing was known of.
//!
//! What is prefetched, always one request at a time on a low-priority worker and never ahead of
//! the list the user asked for: at sign-in the Inbox, the folders with unread mail and the pinned
//! ones (`STARTUP_MAX` of them); a folder the pointer rests on in the tree for `HOVER_MS`; and a
//! list that is left is stored as it stands, so coming back to it is instant too. The next and
//! previous message of the reader are prefetched by `msgload` (the body cache).
//!
//! `MDMAIL_DEMO_LATENCY_MS` (demo mode only, for the shots and the tests) makes the demo's
//! pages take that long, as a server would, so the skeleton, the cache and the transitions can
//! be seen and measured with no server.
use super::*;
use crate::listcache;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// A hover prefetch is on its way (one at a time), and the newest folder hovered meanwhile.
static HOVER_BUSY: AtomicBool = AtomicBool::new(false);
static HOVER_NEXT: Mutex<Option<String>> = Mutex::new(None);

/// How many folders the start-up preload fetches.
const STARTUP_MAX: usize = 6;
/// A folder the pointer rests on this long is fetched (the `Timer::Prefetch` debounce).
pub(super) const HOVER_MS: u64 = 250;

/// The demo's artificial page delay (`MDMAIL_DEMO_LATENCY_MS`, only with the demo data source).
pub(super) fn demo_latency() -> Duration {
    static MS: OnceLock<u64> = OnceLock::new();
    let ms = *MS.get_or_init(|| std::env::var("MDMAIL_DEMO_LATENCY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    if ms > 0 && demo::enabled() { Duration::from_millis(ms.min(10_000)) } else { Duration::ZERO }
}

/// `MDMAIL_DEMO_PREP_DELAY_MS` (demo only, tests): a page made out of view reports itself laid
/// out this much later, so a test can act while an open waits for it; and no page is made ahead
/// (`prep_ahead`), so only the test's own opens decide which pages are laid out.
pub(super) fn demo_prep_delay() -> Option<Duration> {
    static MS: OnceLock<u64> = OnceLock::new();
    let ms = *MS.get_or_init(|| std::env::var("MDMAIL_DEMO_PREP_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    (ms > 0 && demo::enabled()).then(|| Duration::from_millis(ms.min(10_000)))
}

/// The demo's stand-in for the body prefetch: with `MDMAIL_DEMO_LATENCY_MS`, messages not opened
/// yet are "fetched" one after the other, each after the delay, as a server's would be, and then
/// open at once (`open_message_in`). Without it every demo message opens at once anyway.
fn demo_warm(ids: Vec<String>) {
    let lat = demo_latency();
    if lat.is_zero() { return; }
    let todo: Vec<String> = ids.into_iter().filter(|i| demo_opened().lock().is_ok_and(|s| !s.contains(i))).collect();
    if todo.is_empty() { return; }
    std::thread::spawn(move || {
        for id in todo {
            std::thread::sleep(lat);
            if let Ok(mut s) = demo_opened().lock() { s.insert(id); }
        }
    });
}

fn demo_key(account: usize, filter: &Value, collapse: bool) -> String { listcache::key(&format!("demo{account}"), filter, None, collapse) }

impl Shell {
    /// The list left is stored as it stands (marks and syncs applied) under its key, before
    /// `mail::start_list` takes the state for the next one.
    pub(super) fn store_left_list(&mut self) {
        let Session::Live { client, .. } = &self.session else { return };
        let Some((filter, unread_first, page, section)) = mail::first_page_snapshot() else { return };
        if filter["__sharedAccount"].is_string() { return; }
        let key = listcache::key(&client.account_scope(), &filter, unread_first, mail::list_collapsed());
        listcache::with(|c| c.put(key, page, section));
    }

    /// The first page of a list just started (`mail::start_list`): from the cache at once when
    /// it is known, else from the demo or the server; a cached page is refreshed behind.
    pub(super) fn land_first_page(&mut self, cx: &mut Cx<'_, Msg>, load: mail::ListLoad, demo_list: Option<DemoList>) {
        let cacheable = self.searching.is_none() && !load.filter["__sharedAccount"].is_string() && load.filter["text"].is_null() && load.filter["scheduled"] != true;
        match &self.session {
            Session::Demo { account } => {
                let account = *account;
                let now = self.demo_now;
                let n = load.page;
                let make = {
                    let src = demo_list.clone();
                    move || match &src {
                        Some(DemoList::Search { account, hits }) => demo::search_page(*account, hits, 0, n, now, load.collapse),
                        Some(DemoList::Folder(id)) => demo::page(account, id, 0, n, now, load.collapse),
                        None => demo::page(account, "", 0, 0, now, load.collapse),
                    }
                };
                self.demo_list = demo_list;
                let lat = demo_latency();
                let key = demo_key(account, &load.filter, load.collapse);
                if crate::jmap::offline_simulated() {
                    // the automation's `net off`: the demo's load fails as the server's would
                    if mail::list_failed_local(load.generation) {
                        self.conn_failed(cx, crate::jmap::SIMULATED_OFFLINE, true);
                        self.list_landed(cx);
                    }
                } else if lat.is_zero() {
                    mail::list_landed_local(load.generation, make());
                    self.conn_answered(cx, true);
                    self.list_landed(cx);
                } else if let Some((page, _)) = cacheable.then(|| listcache::with(|c| c.get(&key))).flatten() {
                    mail::list_landed_local(load.generation, page);
                    self.conn_answered(cx, true);
                    self.list_landed(cx);
                } else {
                    let gen = load.generation;
                    let epoch = listcache::with(|c| c.epoch());
                    std::thread::spawn(move || {
                        std::thread::sleep(lat);
                        let page = make();
                        if cacheable { listcache::with(|c| c.put_if(epoch, key, page.clone(), 0)); }
                        post::hop(move |sh, cx| { if mail::list_landed_local(gen, page).is_some() { sh.conn_answered(cx, true); sh.list_landed(cx); } });
                    });
                }
            }
            Session::Live { client, .. } => {
                let request = mail::list_request();
                if load.filter["unified"] == true && crate::unified::cross_account() {
                    crate::unified::warm_up(Some(Arc::new(|| {
                        post::hop(|sh, cx| {
                            sh.push_types.insert("UnifiedRefresh".into());
                            sh.timers.arm(Timer::Push, cx.now());
                        });
                    })));
                }
                let c = client.clone();
                let epoch = listcache::with(|l| l.epoch());
                let key = listcache::key(&c.account_scope(), &load.filter, load.unread_first, load.collapse);
                let cached = cacheable.then(|| listcache::with(|l| l.get(&key))).flatten();
                let shown = cached.is_some();
                if let Some((page, section)) = cached {
                    if mail::list_loaded(&c, load.generation, Ok((page, section))).is_some() {
                        mail::note_cached_shown(load.generation);
                        self.list_landed(cx);
                        // the folder came back to its cached page and the refresh behind it:
                        // the refresh must not carry the list from its top down to the rows
                        // it showed (`came_back`), so mail that arrived while it was hidden
                        // shows — from the top, that is: a message the landing was asked to
                        // open has the view on its row already
                        if self.mlist.scroll() == 0.0 { self.mlist.came_back(); }
                    }
                }
                std::thread::spawn(move || {
                    let res = mail::fetch_view(&c, load.filter.clone(), load.page, &[], load.unread_first, load.collapse, request);
                    if cacheable { if let Ok((p, s)) = &res {
                        let mut cached = p.clone();
                        cached.mail_scope = None;
                        listcache::with(|l| l.put_if(epoch, key, cached, *s));
                    } }
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        // the window's connection state: a cached page behind a failed refresh
                        // stays, marked stale; a first page that failed shows the error pane
                        // (only for the list still open: a late answer for one left says nothing of it)
                        if mail::list_generation() == load.generation {
                            match &res { Ok(_) => sh.conn_answered(cx, true), Err(e) => sh.conn_failed(cx, e, true) }
                        }
                        if shown && mail::list_generation() == load.generation {
                            // the refresh is decided for the list still open: applied — its
                            // rebuild kept the returned list at its top (`came_back`);
                            // rejected or failed (rows paged in, an action since, a failed
                            // read) — either way the return ends and arrivals slide as
                            // always. An answer for a list since replaced is none of this
                            // one's business: its landing cleared the latch already.
                            if mail::list_refreshed(&c, load.generation, res) { sh.list_changed(cx); }
                            sh.mlist.end_came_back();
                        } else if mail::list_loaded(&c, load.generation, res).is_some() {
                            sh.list_landed(cx);
                        }
                    });
                });
            }
            _ => {}
        }
    }

    /// Fetches the first page of folder `id` into the cache unless it is there or on its way.
    pub(super) fn prefetch_folder(&mut self, id: &str) {
        if crate::shared_mail::is_shared(id) || (self.open.as_deref() == Some(id) && self.searching.is_none()) { return; }
        // (a full cache drops its least recently used page: `ListCache::put` evicts)
        // one request at a time: the newest folder hovered while one is fetched waits its turn
        if HOVER_BUSY.swap(true, Ordering::SeqCst) { if let Ok(mut n) = HOVER_NEXT.lock() { *n = Some(id.to_string()); } return; }
        self.prefetch_all(vec![id.to_string()], Duration::ZERO, true);
    }

    /// Fetches the first pages of `ids`, one after the other, `wait` before the first.
    fn prefetch_all(&mut self, ids: Vec<String>, wait: Duration, hover: bool) {
        // the filter open_folder will use (another folder opens on the All tab), and the unread-first
        // size, which only the UI thread can read
        // (the hover's busy flag is released, and the folder hovered meanwhile started, when the worker ends)
        let release = move || {
            if !hover { return; }
            HOVER_BUSY.store(false, Ordering::SeqCst);
            let next = HOVER_NEXT.lock().ok().and_then(|mut n| n.take());
            if let Some(id) = next { post::hop(move |sh, _| sh.prefetch_folder(&id)); }
        };
        let jobs: Vec<_> = ids.iter().map(|id| {
            let f = crate::folder_filter_for(Some(id.to_string()), None);
            let unread = mail::unread_first_size(&f);
            let collapse = mail::collapse_threads(&f);
            (f, unread, collapse)
        }).collect();
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let page_n = mail::page_size();
                std::thread::spawn(move || {
                    std::thread::sleep(wait);
                    for (filter, unread_first, collapse) in jobs {
                        let key = listcache::key(&c.account_scope(), &filter, unread_first, collapse);
                        let Some(epoch) = listcache::with(|l| l.want(&key).then(|| l.epoch())) else { continue };
                        if let Ok((p, s)) = mail::fetch_list(&c, filter, page_n, &[], unread_first, collapse) { listcache::with(|l| l.put_if(epoch, key.clone(), p, s)); }
                        listcache::with(|l| l.done(&key));
                        std::thread::sleep(Duration::from_millis(120));
                    }
                    release();
                });
            }
            Session::Demo { account } if !demo_latency().is_zero() => {
                let (account, now, lat, n) = (*account, self.demo_now, demo_latency(), mail::page_size());
                let list: Vec<_> = jobs.into_iter().zip(ids).map(|((f, _, collapse), id)| (f, id, collapse)).collect();
                let epoch = listcache::with(|l| l.epoch());
                std::thread::spawn(move || {
                    std::thread::sleep(wait);
                    for (filter, id, collapse) in list {
                        let key = demo_key(account, &filter, collapse);
                        if !listcache::with(|l| l.want(&key)) { continue; }
                        std::thread::sleep(lat);
                        listcache::with(|l| { l.put_if(epoch, key.clone(), demo::page(account, &id, 0, n, now, collapse), 0); l.done(&key); });
                    }
                    release();
                });
            }
            _ => release(),
        }
    }

    /// The folders of a session came up: the Inbox, the folders with unread mail and the pinned
    /// ones are prefetched shortly after, once per session.
    pub(super) fn prefetch_startup(&mut self) {
        let key = match &self.session { Session::Live { client, .. } => client.state_key(), Session::Demo { account } => format!("demo{account}"), _ => return };
        if self.preload_for == key { return; }
        let mut rows: Vec<(String, i32, bool)> = mail::folder_rows().into_iter().filter(|f| !f.id.starts_with("__")).map(|f| (f.id.clone(), f.unread, mail::mailbox_role(&f.id) == "inbox")).collect();
        if rows.is_empty() { return; }
        self.preload_for = key;
        let pinned = crate::folders::decode_pinned(crate::settings::Settings::load().prefs.get(crate::folders::KEY_PINNED));
        rows.sort_by_key(|(_, unread, inbox)| (!*inbox, -*unread));
        let mut ids: Vec<String> = Vec::new();
        for (id, unread, inbox) in &rows {
            if (*inbox || *unread > 0) && ids.len() < STARTUP_MAX { ids.push(id.clone()); }
        }
        for id in rows.iter().map(|r| &r.0).filter(|id| pinned.iter().any(|p| p.ends_with(&format!("/{id}")))) {
            if ids.len() < STARTUP_MAX && !ids.contains(id) { ids.push(id.clone()); }
        }
        let open = self.open.clone();
        ids.retain(|id| open.as_deref() != Some(id.as_str()));
        self.prefetch_all(ids, Duration::from_millis(600), false);
    }

    /// The pointer came to rest on a folder of the tree (`Timer::Prefetch`): its list is fetched;
    /// on a message of the list: its body.
    pub(super) fn prefetch_hovered(&mut self) {
        match self.hover {
            Some(Target::TreeRow(i)) => {
                if let Some(Key::Folder(id)) = self.tree.outline.visible().get(i).map(|r| r.id.clone()) { self.prefetch_folder(&id); }
            }
            Some(Target::ListRow(r) | Target::RowControl(r, _)) => {
                let Some(id) = self.mlist.rows.get(r).map(|row| row.id.clone()) else { return };
                if self.reader.guard.is_open(&id) { return; }
                match &self.session {
                    Session::Live { .. } => crate::msgload::prefetch_one(&id),
                    Session::Demo { .. } => demo_warm(vec![id]),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// The messages around the open one (`id`) are warmed in the body cache (`msgload::prefetch`):
    /// the next ones in the direction of travel, the one behind and its conversation neighbours
    /// (`thread`), so moving through the list with the arrows or the mouse shows each at once.
    pub(super) fn prefetch_bodies(&mut self, id: &str, thread: &[crate::msgload::ThreadMsg]) {
        if !matches!(self.session, Session::Live { .. } | Session::Demo { .. }) { return; }
        let list: Vec<String> = self.mlist.rows.iter().map(|r| r.id.clone()).collect();
        match &self.session {
            Session::Live { .. } => crate::msgload::prefetch(&list, thread, id, crate::msgload::threading(&settings::snapshot())),
            _ => demo_warm(crate::msgload::prefetch_ids(&list, thread, id)),
        }
    }

    /// What the preload holds, for the automation channel and the report.
    pub(super) fn preload_report() -> String {
        listcache::with(|c| { let (h, m) = c.stats(); format!("lists {} bytes {} hits {h} misses {m}", c.len(), c.bytes()) })
    }
}
