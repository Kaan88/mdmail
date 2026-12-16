//! Bulwark's unified mailbox ("All inboxes"): a pool of connected clients for every
//! remembered account, and a merged Inbox query across them.
//! Clients connect lazily on background threads; the active session's client is reused.
//!
//! Scope follows Bulwark's settings: `unifiedCrossAccount` (default off) spans every
//! remembered login, otherwise only the active one. Paging is per source: the
//! next page asks each source for the messages after the ones of it already loaded
//! (Bulwark's positionsByAccount), and the merged list is ordered by parsed timestamps.
use crate::jmap::Client;
use serde_json::{json, Value};
use crate::mail_scope::{Request, ResolvedScope};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub const FOLDER_ID: &str = "__unified";
pub const UNREAD_FOLDER: &str = "__unified_unread";
pub const STARRED_FOLDER: &str = "__unified_starred";
pub const UNREAD_PREF: &str = "showUnifiedUnread";
pub const STARRED_PREF: &str = "showUnifiedStarred";

pub fn is_folder(id: &str) -> bool {
    matches!(id, FOLDER_ID | UNREAD_FOLDER | STARRED_FOLDER | crate::shared_mail::ALL_MAIL)
}

#[derive(Clone, Copy)]
pub enum View { Inboxes, AllMail, Unread, Starred }

impl View {
    pub fn from_filter(filter: &Value) -> Self {
        match filter["unifiedView"].as_str() {
            Some("unread") => Self::Unread,
            Some("starred") => Self::Starred,
            _ if filter["allMail"] == true => Self::AllMail,
            _ => Self::Inboxes,
        }
    }

    fn keyword(self) -> Option<Value> {
        match self {
            Self::Unread => Some(json!({"notKeyword": "$seen"})),
            Self::Starred => Some(json!({"hasKeyword": "$flagged"})),
            _ => None,
        }
    }
}

#[test]
fn unified_sidebar_views_keep_their_keyword_when_loading_more() {
    for (id, expected) in [
        (UNREAD_FOLDER, Some(json!({"notKeyword": "$seen"}))),
        (STARRED_FOLDER, Some(json!({"hasKeyword": "$flagged"}))),
        (crate::shared_mail::ALL_MAIL, None),
        (FOLDER_ID, None),
    ] {
        let filter = crate::mail::folder_filter(id, Some("invoice"));
        assert_eq!(filter["unified"], true);
        assert_eq!(filter["text"], "invoice");
        assert_eq!(View::from_filter(&filter).keyword(), expected);
    }
}

/// Called (on a worker thread) when something a watcher or refresh learned should be shown. The
/// workers here read shared statics only; the callback must hop to the UI thread before it reads
/// view state (thread-local there, empty on the worker), as the old UI build did with
/// invoke_from_event_loop.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// Connected clients keyed by LoginId.
static POOL: Mutex<Option<HashMap<String, Arc<Client>>>> = Mutex::new(None);
/// Remembered user of the active session.
static ACTIVE: Mutex<String> = Mutex::new(String::new());
/// Inbox unread count per source key, from the last fetch or count refresh.
static UNREAD: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);
/// Users whose push stream is being watched for the unified view (other than the active one),
/// with the token of the watcher thread that owns it (an older thread for the same user stops).
static WATCHING: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
static WATCH_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Logins whose connect failed recently (not retried on every call).
static FAILED: Mutex<Option<HashMap<String, std::time::Instant>>> = Mutex::new(None);
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

/// Logins the server turned down. Unlike a timeout (retried after `RETRY_AFTER`), a rejected
/// sign-in is not tried again until the user signs in to that login again, and the user is told
/// once.
#[derive(Default)]
pub struct Rejections { users: HashMap<String, bool> }

impl Rejections {
    /// Remember that `user` was turned down.
    pub fn reject(&mut self, user: &str) { self.users.entry(user.to_string()).or_insert(false); }
    pub fn is_rejected(&self, user: &str) -> bool { self.users.contains_key(user) }
    /// True the first time it is asked for a rejected login: the caller shows the notice.
    pub fn take_notice(&mut self, user: &str) -> bool {
        match self.users.get_mut(user) { Some(n) if !*n => { *n = true; true } _ => false }
    }
    /// The user signed in again.
    pub fn clear(&mut self, user: &str) { self.users.remove(user); }
}

static REJECTED: Mutex<Option<Rejections>> = Mutex::new(None);

fn with_rejections<T>(f: impl FnOnce(&mut Rejections) -> T) -> T {
    f(REJECTED.lock().unwrap().get_or_insert_with(Rejections::default))
}

// ---------------- row ids ----------------
// Several sources share short JMAP ids ("b", "c", …), so a unified row is keyed by its
// login, the shared JMAP account it was read from (empty for the login's own) and its id.
const ROW_ACCT: char = '\u{1c}';
const ROW_ID: char = '\u{1d}';

/// The list id of a unified row.
pub fn row_id(user: &str, shared: Option<&str>, id: &str) -> String {
    format!("{user}{ROW_ACCT}{}{ROW_ID}{id}", shared.unwrap_or(""))
}

/// (login, shared JMAP account, server id) of a unified row id; None for a plain id.
pub fn parse_row(id: &str) -> Option<(&str, Option<&str>, &str)> {
    let (prefix, real) = id.rsplit_once(ROW_ID)?;
    let (user, acct) = prefix.split_once(ROW_ACCT)?;
    Some((user, Some(acct).filter(|a| !a.is_empty()), real))
}

/// The server id of a list id (unified rows carry their source in front).
pub fn real_id(id: &str) -> &str { parse_row(id).map(|r| r.2).unwrap_or(id) }

/// Another message of the same source as the row `like` (thread members).
pub fn same_source(like: &str, id: &str) -> String {
    match parse_row(like) { Some((u, a, _)) => row_id(u, a, id), None => id.to_string() }
}
/// Bumped on sign-out so old watch threads stop.
static WATCH_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Connect a client from a remembered account Value (server/user/kind/pass or refresh/endpoint/client).
pub fn connect(v: &Value) -> Result<Client, String> {
    let mut client = crate::restore::connect(v)?;
    let id = crate::oauth::LoginId::from_entry(v);
    if !id.key.is_empty() {
        let observed = client.login_descriptor(&id.server, &id.user);
        let id = crate::oauth::activate_login(&id, &observed, false)
            .map_err(|_| "The saved sign-in returned a different principal or was changed. Sign in again.".to_owned())?;
        client.bind_login(id, true);
    }
    Ok(client)
}

/// Register the active session under the LoginId bound to its client.
pub fn set_active(c: Arc<Client>) {
    let user = c.login_key().to_owned();
    let user = user.as_str();
    *ACTIVE.lock().unwrap() = user.to_string();
    // the badge's other accounts change with the active one
    OTHER_AT.lock().unwrap().take();
    // a login that is active signed in just now
    with_rejections(|r| r.clear(user));
    POOL.lock().unwrap().get_or_insert_with(HashMap::new).insert(user.to_string(), c);
    // the previous active login now needs its own watcher; the new one has main's
    if let Some(w) = WATCHING.lock().unwrap().as_mut() { w.remove(user); }
}

/// Register an already-connected secondary client in the pool without changing `ACTIVE`.
pub(crate) fn add_pooled(c: Arc<Client>) {
    let user = c.login_key().to_owned();
    if user.is_empty() { return; }
    with_rejections(|r| r.clear(&user));
    POOL.lock().unwrap().get_or_insert_with(HashMap::new).insert(user, c);
}

pub fn active_user() -> String { ACTIVE.lock().unwrap().clone() }

/// The server turned this remembered login down (it must sign in again): marked so, or its
/// pooled session says so.
pub fn login_rejected(user: &str) -> bool {
    with_rejections(|r| r.is_rejected(user)) || cached_client(user).is_some_and(|c| c.is_rejected())
}

/// The LoginId carried by both primary and JMAP-account-scoped clients.
pub fn login_of(c: &Client) -> String { c.login_key().to_owned() }

/// How many signed-in sessions other than `c` this run holds (remembered or not).
pub fn sessions_besides(c: &Client) -> usize {
    POOL.lock().unwrap().as_ref().map_or(0, |p| p.values().filter(|x| !std::ptr::eq(x.as_ref(), c)).count())
}

pub fn is_active(c: &Client) -> bool {
    let a = active_user();
    POOL.lock().unwrap().as_ref().and_then(|p| p.get(&a)).is_some_and(|x| std::ptr::eq(x.as_ref(), c))
}

/// A session already in the pool. Safe to use for row metadata on the UI thread.
pub fn cached_client(user: &str) -> Option<Arc<Client>> {
    POOL.lock().unwrap().as_ref().and_then(|p| p.get(user).cloned())
}

/// Already-signed-in sessions for the assistant. This never connects a remembered login.
pub(crate) fn connected_clients() -> Vec<(String, Arc<Client>)> {
    let mut clients: Vec<_> = POOL.lock().unwrap().as_ref().into_iter().flatten()
        .filter(|(_, c)| !c.is_rejected()).map(|(user, c)| (user.clone(), c.clone())).collect();
    clients.sort_by(|a, b| a.0.cmp(&b.0));
    clients
}

/// Client for a remembered user, connecting it (blocking) if needed.
pub fn client(user: &str) -> Option<Arc<Client>> {
    if let Some(c) = cached_client(user) {
        // a secondary login the server turned down while it was watched: drop it and mark it, so
        // the user hears about it once (the active login's rejection is shown by the main window)
        if c.is_rejected() && user != active_user() {
            if let Some(p) = POOL.lock().unwrap().as_mut() { p.remove(user); }
            with_rejections(|r| r.reject(user));
            return None;
        }
        return Some(c);
    }
    // a login the server turned down waits for the user to sign in again
    if with_rejections(|r| r.is_rejected(user)) { return None; }
    // a login that just failed is not retried on every refresh (each try waits for the timeout)
    if FAILED.lock().unwrap().as_ref().and_then(|f| f.get(user)).is_some_and(|t| t.elapsed() < RETRY_AFTER) { return None; }
    let v = crate::oauth::entry_by_key(user).filter(crate::restore::can_restore)?;
    let c = match connect(&v) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            if crate::jmap::auth_rejected(&e) {
                with_rejections(|r| r.reject(user));
            } else {
                FAILED.lock().unwrap().get_or_insert_with(HashMap::new).insert(user.to_string(), std::time::Instant::now());
            }
            return None;
        }
    };
    if let Some(f) = FAILED.lock().unwrap().as_mut() { f.remove(user); }
    let mut pool = POOL.lock().unwrap();
    // A Remove action may have finished while this connection was in flight.
    crate::oauth::saved_entry(&crate::oauth::LoginId::from_entry(&v))?;
    Some(pool.get_or_insert_with(HashMap::new).entry(user.to_string()).or_insert(c).clone())
}

pub fn forget_login(id: &crate::oauth::LoginId) -> Option<Arc<Client>> {
    let mut pool = POOL.lock().unwrap();
    let pool = pool.as_mut()?;
    let user = id.key.clone();
    if let Some(watches) = WATCHING.lock().unwrap().as_mut() { watches.remove(&user); }
    if let Some(counts) = OTHER_UNREAD.lock().unwrap().as_mut() { counts.remove(&user); }
    pool.remove(&user)
}

/// Client for a remembered user only if already connected (never blocks).
pub fn cached(user: &str) -> Option<Arc<Client>> {
    POOL.lock().unwrap().as_ref().and_then(|p| p.get(user).cloned())
}

/// Sessions already connected, including logins that were not remembered.
pub fn connected() -> Vec<(String, Arc<Client>)> {
    POOL.lock().unwrap().as_ref().into_iter().flat_map(|p| p.iter())
        .filter(|(_, c)| !c.is_rejected()).map(|(login, c)| (login.clone(), c.clone())).collect()
}

/// Connect every remembered account in background threads; with `on_change`, also watch
/// each one's push stream so the unified list and its count follow every account. A login
/// whose sign-in was rejected keeps its notice ("needs to sign in again") for the caller.
pub fn warm_up(on_change: Option<Notify>) {
    for user in crate::oauth::login_keys() {
        let on_change = on_change.clone();
        std::thread::spawn(move || {
            if client(&user).is_some() {
                if let Some(n) = on_change { watch(&user, n); }
            }
        });
    }
}

/// "USER needs to sign in again." once per rejected login (None when already said).
pub fn rejection_notice(user: &str) -> Option<String> {
    with_rejections(|r| r.take_notice(user)).then(|| format!("{} needs to sign in again.", crate::oauth::login_label(user)))
}

/// Inbox unread of every other remembered login (own accounts, not shared ones), from the last
/// refresh: what Bulwark's useOtherAccountsUnread adds to the badge with unreadBadgeAllAccounts.
static OTHER_UNREAD: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);
static OTHER_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const OTHER_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Sum of the other logins' inbox unread counts (`counts` by login), leaving out `active`.
pub fn sum_other_logins(counts: &HashMap<String, i64>, active: &str) -> i64 {
    counts.iter().filter(|(u, _)| u.as_str() != active).map(|(_, n)| (*n).max(0)).sum()
}

/// Unread in the inboxes of the signed-in accounts that are not on screen (last refresh).
pub fn other_logins_unread() -> i64 {
    let active = active_user();
    OTHER_UNREAD.lock().unwrap().as_ref().map(|m| sum_other_logins(m, &active)).unwrap_or(0)
}

/// Re-read the other logins' inbox counts in the background (at most once a minute unless
/// `force`), then call `done` (the badge is drawn again). Read-only: one Mailbox/get per login.
pub fn refresh_other_logins(done: Notify, force: bool) {
    if !several_accounts() || !crate::settings::bool_pref("unreadBadgeAllAccounts", true) { return; }
    {
        let mut at = OTHER_AT.lock().unwrap();
        if !force && at.is_some_and(|t| t.elapsed() < OTHER_EVERY) { return; }
        *at = Some(std::time::Instant::now());
    }
    let gen = WATCH_GEN.load(std::sync::atomic::Ordering::SeqCst);
    std::thread::spawn(move || {
        let active = active_user();
        let users: Vec<String> = crate::oauth::login_keys().into_iter().filter(|u| *u != active).collect();
        let handles: Vec<_> = users.into_iter().map(|user| std::thread::spawn(move || {
            let n = client(&user).and_then(|c| mailboxes_of(&c, &c.account).ok()).and_then(|b| inbox_of(&b).map(|i| i["unreadEmails"].as_i64().unwrap_or(0)));
            (user, n)
        })).collect();
        let mut m = HashMap::new();
        for h in handles {
            if let Ok((u, Some(n))) = h.join() { m.insert(u, n); }
        }
        // signed out meanwhile: the counts belong to nobody
        if WATCH_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen { return; }
        *OTHER_UNREAD.lock().unwrap() = Some(m);
        done();
    });
}

/// Drop every pooled client (sign-out).
pub fn clear() {
    *POOL.lock().unwrap() = None;
    OTHER_UNREAD.lock().unwrap().take();
    OTHER_AT.lock().unwrap().take();
    ACTIVE.lock().unwrap().clear();
    UNREAD.lock().unwrap().take();
    WATCHING.lock().unwrap().take();
    FAILED.lock().unwrap().take();
    REJECTED.lock().unwrap().take();
    SOURCE_BOXES.lock().unwrap().take();
    WATCH_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Each source's folders (id, name, role, parentId, myRights), as the last read of it found them,
/// keyed by [`source_key`]. A unified row's mailbox ids are its own account's: the active
/// account's folder list says nothing about them (Stalwart reuses short ids, so it may even
/// name the wrong folder).
static SOURCE_BOXES: Mutex<Option<HashMap<String, Vec<Value>>>> = Mutex::new(None);

/// Remember source `key`'s folders.
pub fn remember_boxes(key: &str, list: Vec<Value>) {
    SOURCE_BOXES.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.to_string(), list);
}

pub fn forget_boxes(key: &str) {
    if let Some(map) = SOURCE_BOXES.lock().unwrap().as_mut() { map.remove(key); }
}

/// The source key of unified row `id` (None: a plain id of the account on screen).
pub fn row_source_key(id: &str) -> Option<String> {
    parse_row(id).map(|(user, shared, _)| source_key(user, shared))
}

/// The folders of the account unified row `id` came from, when read (None: not a unified row, or
/// its source was not read in this run).
pub fn row_boxes(id: &str) -> Option<Vec<Value>> {
    let key = row_source_key(id)?;
    SOURCE_BOXES.lock().unwrap().as_ref().and_then(|m| m.get(&key).cloned())
}

/// The roles of the folders `m` is in. An uncached membership still counts as a folder.
pub fn roles_in(boxes: &[Value], m: &Value) -> Vec<String> {
    let mut roles: Vec<_> = boxes.iter().filter_map(|b| {
        let id = b["id"].as_str()?;
        (m["mailboxIds"][id] == true).then(|| b["role"].as_str().unwrap_or("").to_owned())
    }).collect();
    let unknown = m["mailboxIds"].as_object().into_iter().flatten()
        .filter(|(id, member)| **member == true && !boxes.iter().any(|b| b["id"].as_str() == Some(id)))
        .count();
    roles.resize(roles.len() + unknown, String::new());
    roles
}

/// Whether the "All inboxes" folder is shown (Settings > Appearance > Unified mailbox).
pub fn enabled() -> bool { crate::settings::bool_pref("enableUnifiedMailbox", false) }

/// Bulwark unifiedCrossAccount (default off): merge every login, not only the active one.
pub fn cross_account() -> bool { crate::settings::bool_pref("unifiedCrossAccount", false) }

/// Stable colour for an account (Bulwark's account dot): by sorted position, so it does
/// not change when the most recently used account moves to the front.
pub fn account_color(user: &str) -> u32 {
    const C: [u32; 8] = [0x3b82f6, 0x22c55e, 0xf97316, 0xa855f7, 0xec4899, 0x14b8a6, 0xeab308, 0xef4444];
    let mut users: Vec<String> = crate::oauth::login_keys();
    users.sort();
    let i = users.iter().position(|a| a == user).unwrap_or_else(|| user.bytes().map(|b| b as usize).sum());
    C[i % C.len()]
}

/// Bulwark shows the account dot only once two or more accounts are signed in.
pub fn several_accounts() -> bool { crate::oauth::login_keys().len() > 1 }

/// One mailbox owner the unified view reads: a login's own account or a shared one it reaches.
#[derive(Clone)]
pub struct Source {
    pub user: String,
    pub client: Arc<Client>,
    /// JMAP account id read (the login's primary one, or the shared owner's).
    pub account: String,
    pub shared: bool,
}

impl Source {
    pub fn key(&self) -> String { source_key(&self.user, if self.shared { Some(&self.account) } else { None }) }

}

/// Key used for paging and counts: the user, plus the JMAP id for a shared account.
pub fn source_key(user: &str, shared_account: Option<&str>) -> String {
    match shared_account { Some(a) => format!("{user}#{a}"), None => user.to_string() }
}

/// Shared/group mail accounts a login can reach (session accounts other than its own).
pub fn shared_accounts(session: &Value, own: &str) -> Vec<String> {
    let mut out: Vec<String> = session["accounts"].as_object().map(|o| o.iter().filter(|(id, a)| {
        id.as_str() != own && a["isPersonal"].as_bool() != Some(true)
            && a["accountCapabilities"].get("urn:ietf:params:jmap:mail").is_some()
    }).map(|(id, _)| id.clone()).collect()).unwrap_or_default();
    out.sort();
    out
}

/// Users the unified view spans (Bulwark: every connected login with unifiedCrossAccount,
/// else only the active one).
pub(crate) fn users() -> Vec<String> {
    let active = active_user();
    if !cross_account() { return if active.is_empty() { vec![] } else { vec![active] }; }
    let mut all: Vec<String> = crate::oauth::login_keys();
    if crate::automation::enabled() {
        let mut pooled: Vec<String> = POOL.lock().unwrap().as_ref().into_iter().flatten()
            .filter(|(_, c)| !c.is_rejected())
            .map(|(k, _)| k.clone())
            .collect();
        pooled.sort();
        for key in pooled {
            if !all.contains(&key) { all.push(key); }
        }
    }
    if !active.is_empty() {
        all.retain(|user| user != &active);
        all.insert(0, active);
    }
    all
}

/// Resolve an explicit account against the complete profile before intersecting it with
/// the participating logins. An unknown or ambiguous name cannot grant write access.
#[cfg(test)]
fn qualified_users(mut users: Vec<String>, account: &str, profiles: &[crate::oauth::LoginId]) -> Vec<String> {
    let mut matching = profiles.iter().filter(|login| login.matches_qualifier(account));
    let unique = matching.next().filter(|_| matching.next().is_none());
    users.retain(|user| unique.is_some_and(|login| login.key == *user));
    users
}

/// Every source of the unified view (connects logins that are not yet pooled).
pub fn sources() -> Vec<Source> {
    discover_sources(users(), client, crate::oauth::login_label).0
}

pub(crate) fn discover_sources(users: Vec<String>, connect: fn(&str) -> Option<Arc<Client>>, label: fn(&str) -> String) -> (Vec<Source>, SourceFailures) {
    let handles: Vec<_> = users.into_iter().map(|user| {
        let lookup = user.clone();
        (user, std::thread::spawn(move || connect(&lookup).filter(|c| !c.is_rejected())))
    }).collect();
    let (mut sources, mut failures) = (Vec::new(), HashMap::new());
    for (user, handle) in handles {
        if let Ok(Some(c)) = handle.join() {
            sources.push(Source { user, account: c.account.clone(), client: c, shared: false });
        } else {
            let error = format!("{}: Could not connect to this account.", label(&user));
            failures.insert(user, error);
        }
    }
    (sources, failures)
}

/// Bulwark dedupeUnifiedAccounts, per account: a JMAP account reachable through several
/// logins (a group shared with two of them, or a login's own account shared with another)
/// is read once. Accounts are identified by server and JMAP id (Stalwart reuses short ids
/// on every server); a login's own account always wins, then the first login reaching it.
fn dedupe(srcs: Vec<Source>) -> Vec<Source> {
    let key = |s: &Source| (s.client.login.as_ref().map(|l| l.server.clone()).unwrap_or_else(|| crate::login_store::canonical_server(&s.client.base)), s.account.clone());
    dedupe_by(srcs, |s| s.shared, key)
}

fn dedupe_by<T, K: std::hash::Hash + Eq>(items: Vec<T>, shared: impl Fn(&T) -> bool, key: impl Fn(&T) -> K) -> Vec<T> {
    let own: HashSet<K> = items.iter().filter(|s| !shared(s)).map(&key).collect();
    let mut seen = HashSet::new();
    items.into_iter().filter(|s| {
        let key = key(s);
        (!shared(s) || !own.contains(&key)) && seen.insert(key)
    }).collect()
}

/// Mailboxes of a JMAP account through a login's client.
pub fn mailboxes_of(c: &Client, account: &str) -> Result<Vec<Value>, String> {
    if account == c.account { c.mailboxes() } else { c.scoped(account).mailboxes() }
}

/// A source's inbox (by role, else a folder named Inbox).
fn inbox_of(list: &[Value]) -> Option<&Value> {
    list.iter().find(|m| m["role"] == "inbox")
        .or_else(|| list.iter().find(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case("inbox"))))
}

#[cfg(test)]
type SourcePage = (Vec<Value>, usize, HashMap<String, usize>, i64);

pub(crate) fn all_mail_scope(boxes: &[Value], configured: Option<Vec<String>>) -> Option<Value> {
    let selected = configured.unwrap_or_else(|| crate::shared_mail::default_all_folders(boxes));
    let mut ids: Vec<_> = boxes.iter().filter_map(|b| b["id"].as_str())
        .filter(|id| selected.iter().any(|s| s == id)).collect();
    ids.sort_unstable();
    let conditions: Vec<_> = ids.into_iter().map(|id| json!({"inMailbox": id})).collect();
    (!conditions.is_empty()).then(|| json!({"operator": "OR", "conditions": conditions}))
}

fn configured_all_folders(prefs: &crate::settings::Settings, src: &Source) -> Option<Vec<String>> {
    if src.shared { return None; }
    crate::shared_mail::all_folder_ids(prefs, &src.client.account_scope(), Some(&src.client))
}

/// A source's mailbox selection and query terms, resolved together for reads and writes.
fn source_binding(src: &Source, request: &Request, view: View) -> Result<crate::mail_scope::Binding, String> {
    use crate::mail_scope::{Binding, UnifiedSelection};
    let query = &request.query;
    let mut conditions: Vec<_> = view.keyword().into_iter().collect();
    conditions.extend(crate::gsearch::mail_conditions_with(query, &[]));
    conditions.extend(request.tag_conditions(&src.user)?);
    let selection = if let Some(role) = query.mailbox_role {
        UnifiedSelection::Role(role)
    } else if !matches!(view, View::Inboxes) {
        let mut prefs = crate::settings::Settings::load();
        if crate::shared_mail::migrate_all_folders(&mut prefs.prefs, Some(&src.client)) {
            crate::settings::with_live(|s| {
                if crate::shared_mail::migrate_all_folders(&mut s.prefs, Some(&src.client)) { s.save(); }
            });
        }
        UnifiedSelection::AllMail(configured_all_folders(&prefs, src))
    } else {
        UnifiedSelection::Inbox
    };
    Ok(Binding::Unified { selection, conditions })
}

#[cfg(test)]
fn source_filter(src: &Source, boxes: &[Value], request: &Request, view: View) -> Result<Option<Value>, String> {
    let filter = source_binding(src, request, view)?.resolve(boxes, &Value::Null)?;
    Ok((!crate::gsearch::empty_mail_scope(&filter)).then_some(filter))
}

pub fn resolved_sources(mut scope: ResolvedScope, sources: Vec<Source>, view: View) -> ResolvedScope {
    if scope.request.reason.is_some() { return scope; }
    if scope.request.account.is_some() && sources.is_empty() && scope.failures.is_empty() {
        scope.request.reason = Some("The requested account is outside this view.".into());
        return scope;
    }
    for src in dedupe(sources.into_iter().filter(|s| scope.request.includes(&s.user)).collect()) {
        let boxes = match mailboxes_of(&src.client, &src.account) {
            Ok(boxes) => boxes,
            Err(error) => { scope.failures.insert(src.key(), error); continue; }
        };
        if let Some(unread) = inbox_of(&boxes).and_then(|m| m["unreadEmails"].as_i64()) {
            UNREAD.lock().unwrap().get_or_insert_with(HashMap::new).insert(src.key(), unread);
        }
        match source_binding(&src, &scope.request, view).and_then(|binding| {
            let filter = binding.resolve(&boxes, &Value::Null)?;
            Ok((binding, filter))
        }) {
            Ok((binding, filter)) => {
                scope.sources.push(crate::mail_scope::Source {
                    route: src, boxes, filter, no_tags: scope.request.query.mail.untagged, routed_ids: true, binding,
                    display_candidates: None, cursor: None,
                });
            }
            Err(reason) => {
                scope.request.reason = Some(reason);
                scope.sources.clear();
                break;
            }
        }
    }
    scope
}

pub fn resolve_view(request: Request, view: View) -> ResolvedScope {
    if request.reason.is_some() { return ResolvedScope { request, ..Default::default() }; }
    let eligible = users().into_iter().filter(|user| request.includes(user)).collect();
    let (sources, failures) = discover_sources(eligible, client, crate::oauth::login_label);
    resolved_sources(ResolvedScope { request, failures, ..Default::default() }, sources, view)
}

pub fn page_resolved(scope: ResolvedScope, pos: &HashMap<String, usize>, limits: &HashMap<String, usize>, limit: usize, collapse: bool)
    -> (Page, ResolvedScope)
{
    page_resolved_with(scope, pos, limits, limit, collapse, Arc::default())
}

#[derive(Clone)]
pub(crate) struct SourceCursor {
    anchor: String,
    state: Option<String>,
    loaded: usize,
    total: usize,
}

pub(crate) fn page_resolved_with(mut scope: ResolvedScope, pos: &HashMap<String, usize>, limits: &HashMap<String, usize>, limit: usize, collapse: bool,
    loaded: Arc<HashSet<String>>) -> (Page, ResolvedScope)
{
    scope.restarted.clear();
    let handles: Vec<_> = std::mem::take(&mut scope.sources).into_iter().map(|mut src| {
        let key = src.route.key();
        let p = pos.get(&key).copied().unwrap_or(0);
        let l = limits.get(&key).copied().unwrap_or(limit).max(1);
        let loaded = loaded.clone();
        let job = std::thread::spawn(move || {
            let ((mut rows, count, threads), restarted) = if crate::gsearch::empty_mail_scope(&src.filter) {
                (Page::default(), false)
            } else if src.no_tags {
                let (page, _, restarted) = src.filtered_page(p, l, collapse, None)?;
                (page, restarted)
            } else { source_query_page(&mut src, p, l, collapse, &loaded)? };
            let route = &src.route;
            decorate_source_rows(&mut rows, &route.client, &route.user, route.shared.then_some(route.account.as_str()), &src.boxes, &src.filter, collapse);
            remember_boxes(&route.key(), src.boxes.clone());
            let threads: HashMap<_, _> = threads.into_iter().map(|(id, n)| (src.row_id(&id), n)).collect();
            Ok::<_, String>((src, (rows, count, threads), restarted))
        });
        (key, job)
    }).collect();
    let (mut emails, mut total, mut threads) = (Vec::new(), 0, HashMap::new());
    for (key, job) in handles {
        match job.join().unwrap_or_else(|_| Err("Could not read mail.".into())) {
            Ok((src, (rows, count, sizes), restarted)) => {
                if restarted { scope.restarted.insert(key); }
                scope.sources.push(src); emails.extend(rows); total += count; threads.extend(sizes);
            }
            Err(error) => { scope.failures.insert(key, error); }
        }
    }
    merge_sorted(&mut emails);
    ((emails, total, threads), scope)
}

fn source_query_page(src: &mut crate::mail_scope::Source, pos: usize, limit: usize, collapse: bool, loaded: &HashSet<String>)
    -> Result<(Page, bool), String>
{
    let c = &src.route.client;
    let prior = src.cursor.as_ref().filter(|_| pos > 0);
    let offset = prior.map_or(pos, |cursor| cursor.loaded);
    let next = c.list_page_recent(src.filter.clone(), offset, prior.map(|cursor| cursor.anchor.as_str()), limit, collapse);
    let restarted = pos > 0 && match &next {
        Err(error) => error == crate::jmap::LIST_PAGE_STALLED,
        Ok(page) => page.emails.iter().any(|m| m["id"].as_str().is_some_and(|id| loaded.contains(&src.row_id(id))))
            || (page.emails.is_empty() && offset < page.total)
            || prior.is_some_and(|cursor| cursor.state != page.query_state || cursor.total != page.total),
    };
    let page = if restarted {
        c.list_page_recent(src.filter.clone(), 0, None, offset.saturating_add(limit), collapse)?
    } else { next? };
    let start = if restarted { 0 } else { offset };
    if let Some(anchor) = page.emails.last().and_then(|m| m["id"].as_str()) {
        src.cursor = Some(SourceCursor { anchor: anchor.into(), state: page.query_state, loaded: start + page.emails.len(), total: page.total });
    } else if restarted { src.cursor = None; }
    Ok(((page.emails, page.total, page.threads), restarted))
}

/// One page of a source's inbox (optionally narrowed by a text search).
#[cfg(test)]
fn source_page(src: &Source, text: Option<&str>, position: usize, limit: usize, collapse: bool, view: View) -> Result<SourcePage, String> {
    let boxes = mailboxes_of(&src.client, &src.account)?;
    let unread = inbox_of(&boxes).and_then(|i| i["unreadEmails"].as_i64()).unwrap_or(0);
    let scope = test_scope(src, text, view);
    let positions = HashMap::from([(src.key(), position)]);
    let ((emails, total, threads), _) = page_resolved(scope, &positions, &HashMap::new(), limit, collapse);
    Ok((emails, total, threads, unread))
}

pub fn fetch_shared(c: &Client, login: &str, account: &str, filter: &Value, position: usize, anchor: Option<&str>, limit: usize, collapse: bool)
    -> Result<crate::jmap::ListPage, String>
{
    if !c.account_has("urn:ietf:params:jmap:mail", account) {
        return Err("This mailbox is no longer shared with the active login.".into());
    }
    let client = c.scoped(account);
    let boxes = client.mailboxes()?;
    let mut page = client.list_page(filter.clone(), position, anchor.map(real_id), limit, collapse)?;
    decorate_source_rows(&mut page.emails, &client, login, Some(account), &boxes, filter, collapse);
    remember_boxes(&source_key(login, Some(account)), boxes);
    page.threads = page.threads.into_iter().map(|(id, n)| (row_id(login, Some(account), &id), n)).collect();
    Ok(page)
}

fn decorate_source_rows(emails: &mut [Value], c: &Client, login: &str, shared: Option<&str>, boxes: &[Value], filter: &Value, collapse: bool) {
    let key = source_key(login, shared);
    let host = crate::avatars::host_of(&c.base);
    for m in emails {
        let roles = roles_in(boxes, m);
        crate::auth::prepare_sender_row(m, &host, &roles, false);
        tag_row(m, login, shared, &key);
        if collapse { m["__conversationFilter"] = filter.clone(); }
        let mailbox = crate::thread_rows::filter_mailbox(filter);
        if let Some(id) = mailbox { m["__viewMailbox"] = json!(id); }
        if let Some(others) = m["__threadMembers"].as_array_mut() {
            for other in others {
                tag_row(other, login, shared, &key);
                if let Some(id) = mailbox { other["__viewMailbox"] = json!(id); }
            }
        }
    }
}

/// Give a fetched message its unified row id (the server id stays in `__id`) and source.
pub fn tag_row(m: &mut Value, user: &str, shared: Option<&str>, key: &str) {
    let real = m["id"].as_str().unwrap_or("").to_string();
    m["__id"] = json!(real);
    m["id"] = json!(row_id(user, shared, &real));
    if let Some(t) = m["threadId"].as_str().map(|t| row_id(user, shared, t)) { m["__tkey"] = json!(t); }
    m["__account"] = json!(user);
    m["__src"] = json!(key);
    if let Some(a) = shared { m["__jmap"] = json!(a); }
}

fn ts(m: &Value) -> i64 {
    m["receivedAt"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp_millis()).unwrap_or(i64::MIN)
}

/// Order a merged list newest first by parsed receivedAt (offsets differ between servers,
/// so the strings alone do not sort), dropping repeats of the same source+id.
pub fn merge_sorted(list: &mut Vec<Value>) {
    let mut seen = HashSet::new();
    list.retain(|m| seen.insert((m["__src"].as_str().unwrap_or("").to_string(), m["id"].as_str().unwrap_or("").to_string())));
    list.sort_by_key(|m| (!crate::thread_rows::any_keyword(m, "$pinned"), std::cmp::Reverse(ts(m))));
}

/// Per-source counts of loaded rows: the position of each source's next page.
pub fn positions(emails: &[Value]) -> HashMap<String, usize> {
    let mut p = HashMap::new();
    for m in emails {
        if let Some(k) = m["__src"].as_str() { *p.entry(k.to_string()).or_insert(0) += 1; }
    }
    p
}

pub type Page = (Vec<Value>, usize, HashMap<String, usize>);

/// One merged page: each source from `pos[key]` (0 when absent), `limit[key]` messages
/// (`default_limit` when absent). Returns (emails, summed total, thread sizes).
#[cfg(test)]
pub fn fetch(text: Option<String>, pos: &HashMap<String, usize>, limit: &HashMap<String, usize>, default_limit: usize, collapse: bool, view: View) -> Result<Page, String> {
    let profiles = crate::oauth::descriptors().unwrap_or_default();
    let request = Request::search(crate::gsearch::parse(text.as_deref().unwrap_or_default()), String::new(), &profiles);
    let (page, scope) = page_resolved(resolve_view(request, view), pos, limit, default_limit, collapse);
    if page.0.is_empty() && !scope.failures.is_empty() { Err(source_errors(&scope.failures)) } else { Ok(page) }
}

/// The paging caller needs to distinguish a source that failed from one that returned no rows.
pub type SourceFailures = HashMap<String, String>;

pub fn source_errors(failures: &SourceFailures) -> String {
    let mut messages: Vec<_> = failures.values().map(String::as_str).collect();
    messages.sort_unstable();
    messages.join("; ")
}

#[cfg(test)]
fn test_scope(source: &Source, text: Option<&str>, view: View) -> ResolvedScope {
    let login = crate::oauth::LoginId::from_entry(&json!({"loginId": source.user, "user": source.client.username}));
    let request = Request::search(crate::gsearch::parse(text.unwrap_or_default()), String::new(), &[login]);
    resolved_sources(ResolvedScope { request, ..Default::default() }, vec![source.clone()], view)
}

#[cfg(test)]
fn mark_source_read(source: &Source, _: &Client, text: Option<&str>, view: View) -> Result<(usize, Option<String>), String> {
    let scope = test_scope(source, text, view);
    let (marked, failures) = match scope.prepare(&HashSet::new()) {
        Ok(plan) => plan.write(),
        Err(_) => return Ok((0, None)),
    };
    Ok((marked, failures.into_values().next()))
}

#[cfg(test)]
fn mark_matching_read(c: &Client, filter: Value) -> Result<(usize, Option<String>), String> {
    let filter = json!({"operator": "AND", "conditions": [filter, {"notKeyword": "$seen"}]});
    // Collect the IDs before writing so changing the unread set cannot shift later query pages.
    // An OR across the account's mailboxes already returns each message once.
    let ids = c.query_all("Email/query", &c.account, json!({"filter": filter}))?;
    let mut seen = HashSet::new();
    let updates: Vec<_> = ids.iter().filter_map(Value::as_str).filter(|id| seen.insert(*id))
        .map(|id| (id.to_string(), json!({"keywords/$seen": true}))).collect();
    let refused = c.email_set_report(&updates, &[]);
    let error = refused.first().map(|(_, reason)| {
        format!("Could not mark {} as read ({reason}).", refused.len())
    });
    Ok((updates.len().saturating_sub(refused.len()), error))
}

#[cfg(test)]
pub(crate) mod scope_tests {
    use super::*;

    type Writes = Arc<Mutex<Vec<(String, String)>>>;
    #[derive(Default)]
    struct Changes {
        broken_get: u8,
        role_moved: bool,
        already_read: Option<String>,
        boxes: Option<Vec<Value>>,
        arrival: Option<Value>,
        on_query: Option<Box<dyn Fn() + Send>>,
        keyword_reads: usize,
        anchors: Vec<String>,
        stall_next_anchor: bool,
    }

    pub(crate) fn fixture(account: &str, login: &str, boxes: Vec<Value>, messages: Vec<Value>) -> (Source, Writes) {
        fixture_with_failure(account, login, boxes, messages, Arc::default())
    }

    fn fixture_with_failure(account: &str, login: &str, boxes: Vec<Value>, messages: Vec<Value>, offline: Arc<std::sync::atomic::AtomicBool>) -> (Source, Writes) {
        controlled(account, login, boxes, messages, offline, Arc::default())
    }

    fn controlled(account: &str, login: &str, boxes: Vec<Value>, messages: Vec<Value>, offline: Arc<std::sync::atomic::AtomicBool>, change: Arc<Mutex<Changes>>) -> (Source, Writes) {
        let account = account.to_owned();
        let writes: Writes = Arc::default();
        let recorded = writes.clone();
        let expected = account.clone();
        let messages = Mutex::new(messages);
        let c = Client::fake("https://scope.example.test", &account, &[], move |request| {
            let mut messages = messages.lock().unwrap();
            let mut change = change.lock().unwrap();
            if let Some(new) = &change.arrival {
                if !messages.iter().any(|m| m["id"] == new["id"]) { messages.insert(0, new.clone()); }
            }
            if let Some(m) = messages.iter_mut().find(|m| m["id"].as_str() == change.already_read.as_deref()) {
                m["keywords"]["$seen"] = json!(true);
            }
            let mut found = Vec::new();
            let mut replies = Vec::new();
            for call in request.as_array().unwrap() {
                let args = &call[1];
                assert_eq!(args["accountId"], expected);
                let response = match call[0].as_str().unwrap() {
                    "Mailbox/get" if change.boxes.is_some() => json!({"list": change.boxes}),
                    "Mailbox/get" if change.role_moved => json!({"list": [{"id":"new-spam","role":"junk"},{"id":"inbox","role":"inbox"}]}),
                    "Mailbox/get" => json!({"list": boxes}),
                    "Email/query" => {
                        if offline.load(std::sync::atomic::Ordering::Relaxed) { return Err("Fixture list temporarily unavailable.".into()); }
                        if let Some(run) = &change.on_query { run(); }
                        let hits: Vec<_> = messages.iter().filter(|m| fixture_match(&args["filter"], m)).cloned().collect();
                        let total = hits.len();
                        let position = if let Some(anchor) = args["anchor"].as_str() {
                            change.anchors.push(anchor.into());
                            hits.iter().position(|m| m["id"] == anchor).unwrap() + args["anchorOffset"].as_u64().unwrap_or(0) as usize
                        } else { args["position"].as_u64().unwrap_or(0) as usize };
                        found = hits.into_iter().skip(position)
                            .take(args["limit"].as_u64().unwrap_or(5000) as usize).collect();
                        if args["anchor"].is_string() && std::mem::take(&mut change.stall_next_anchor) { found.clear(); }
                        json!({"ids": found.iter().map(|m| &m["id"]).collect::<Vec<_>>(), "total": total,
                            "position":position, "queryState":if change.arrival.is_some() { "with-arrival" } else { "initial" }})
                    }
                    "Email/get" => { let mut rows: Vec<Value> = args["ids"].as_array().map_or_else(|| found.clone(), |ids| {
                        ids.iter().filter_map(|id| messages.iter().find(|m| &m["id"] == id).cloned()).collect()
                    }); if args["properties"] == json!(["id", "keywords", "threadId"]) { change.keyword_reads += rows.len(); }
                        if change.broken_get == 1 { rows.clear(); }
                        if change.broken_get == 2 && rows.len() > 1 { rows[1] = rows[0].clone(); }
                        json!({"state": "fixture-state", "list": rows}) },
                    "Thread/get" => json!({"list": []}),
                    "Email/set" => {
                        if let Some(state) = args["ifInState"].as_str() { assert_eq!(state, "fixture-state"); }
                        let mut updated = serde_json::Map::new();
                        for (id, patch) in args["update"].as_object().unwrap() {
                            assert_eq!(patch, &json!({"keywords/$seen": true}));
                            recorded.lock().unwrap().push((args["accountId"].as_str().unwrap().to_owned(), id.clone()));
                            let message = messages.iter_mut().find(|m| m["id"] == id.as_str()).unwrap();
                            message["keywords"]["$seen"] = json!(true);
                            updated.insert(id.clone(), Value::Null);
                        }
                        json!({"updated": updated, "newState": "fixture-state"})
                    }
                    name => panic!("unexpected method {name}"),
                };
                replies.push(json!([call[0], response, call[2]]));
            }
            Ok(replies)
        });
        (Source { user: login.into(), client: Arc::new(c), account, shared: false }, writes)
    }

    fn fixture_match(filter: &Value, message: &Value) -> bool {
        if let Some(parts) = filter["conditions"].as_array() {
            return if filter["operator"] == "AND" { parts.iter().all(|f| fixture_match(f, message)) }
                else { parts.iter().any(|f| fixture_match(f, message)) };
        }
        if let Some(subject) = filter["subject"].as_str() {
            let actual = message["subject"].as_str().unwrap_or_default();
            return if let Some(phrase) = subject.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                actual.contains(&phrase.replace("\\\"", "\"").replace("\\\\", "\\"))
            }
                else { subject.split_whitespace().all(|word| actual.contains(word)) };
        }
        if let Some(term) = filter["text"].as_str() {
            return ["subject", "body"].iter().any(|field| message[field].as_str().is_some_and(|s| s.contains(term.trim_matches('"'))));
        }
        crate::thread_rows::matches(filter, message).expect("fixture filter must be evaluable")
    }

    #[test]
    fn role_change_in_another_accounts_preflight_blocks_every_write() {
        let inbox = json!({"id":"inbox","role":"inbox"});
        let project = json!({"id":"project"});
        let msg = |id, folder: &str| json!({"id":id,"mailboxIds":{folder:true},"keywords":{}});
        let personal_change = Arc::new(Mutex::new(Changes::default()));
        let work_change = Arc::new(Mutex::new(Changes::default()));
        let (personal, personal_writes) = controlled("personal-r7", "personal", vec![inbox.clone(), project], vec![
            msg("P1","inbox"), msg("P2","project")], Arc::default(), personal_change.clone());
        let (work, work_writes) = controlled("work-r7", "work", vec![inbox.clone()], vec![msg("W1","inbox")], Arc::default(), work_change.clone());
        let (_, scope) = displayed(vec![personal, work], "", View::AllMail, 50);
        let plan = scope.prepare(&HashSet::from([scope.sources[0].row_id("P1"), scope.sources[1].row_id("W1")])).unwrap();
        assert_eq!(plan.count(), 3);
        work_change.lock().unwrap().on_query = Some(Box::new(move || personal_change.lock().unwrap().boxes =
            Some(vec![inbox.clone(), json!({"id":"project","role":"archive"})])));
        let outcome = plan.execute();
        assert_eq!(*personal_writes.lock().unwrap(), []);
        assert_eq!(*work_writes.lock().unwrap(), []);
        assert!(matches!(outcome, crate::mail_scope::ReadOutcome::Blocked(_)));
    }

    #[test]
    fn paged_cache_acquires_a_verified_scope_at_the_loaded_depth() {
        use crate::mail;
        let _settings = crate::settings::CacheScope::new();
        crate::settings::with_live(|s| { s.prefs.insert("disableThreading".into(), json!(true)); s.save(); });
        let messages = (0..130).map(|i| json!({"id":format!("m{i:03}"),"mailboxIds":{"inbox":true},"keywords":{}})).collect();
        let (src, writes) = fixture("cached-r7", "fixture", vec![json!({"id":"inbox","role":"inbox"})], messages);
        let load = mail::start_view(json!({"inMailbox":"inbox"}), Default::default());
        let first = mail::fetch_view(&src.client, load.filter.clone(), 50, &[], None, false, Default::default()).unwrap();
        let mut cached = first.clone();
        cached.0.mail_scope = None;
        mail::list_loaded(&src.client, load.generation, Ok(cached)).unwrap().unwrap();
        mail::note_cached_shown(load.generation);
        let next = mail::start_more().unwrap();
        mail::more_loaded(&next, mail::fetch_more(&src.client, &next));
        mail::list_refreshed(&src.client, load.generation, Ok(first));
        assert_eq!(mail::list_ids(), (0..100).map(|i| format!("m{i:03}")).collect::<Vec<_>>());
        assert_eq!(mail::list_counts(), (130, 100));
        assert_eq!(*writes.lock().unwrap(), []);
        mail::list_scope().expect("writable scope").prepare(&HashSet::new()).unwrap().write();
        assert_eq!(*writes.lock().unwrap(), (0..130).map(|i| ("cached-r7".into(), format!("m{i:03}"))).collect::<Vec<_>>());
    }

    #[test]
    fn no_tags_reuses_validated_membership_for_display_but_checks_writes_again() {
        use crate::mail;
        let _settings = crate::settings::CacheScope::new();
        crate::settings::with_live(|s| { s.prefs.insert("disableThreading".into(), json!(true)); s.save(); });
        for unified in [false, true] {
            let change = Arc::new(Mutex::new(Changes::default()));
            let messages = (0..120).map(|i| json!({"id":format!("m{i:03}"),"mailboxIds":{"inbox":true},
                "keywords":if i % 6 == 0 {json!({"$color:blue":true})} else {json!({})}})).collect();
            let (src, writes) = controlled("untagged-r7","fixture",vec![json!({"id":"inbox","role":"inbox"})],messages,Arc::default(),change.clone());
            let req = Request { query: crate::gsearch::parse("is:untagged"), ..Default::default() };
            let filter = if unified { json!({"unified":true}) } else { json!({"inMailbox":"inbox"}) };
            let load = mail::start_view(filter.clone(), req.clone());
            let first = if unified {
                let ((emails,total,threads), scope) = displayed(vec![src.clone()], "is:untagged", View::Inboxes, 50);
                (crate::jmap::ListPage { emails,total,threads,mail_scope:Some(Arc::new(scope)),..Default::default() }, 0)
            } else { mail::fetch_view(&src.client, filter, 50, &[], None, false, req).unwrap() };
            mail::list_loaded(&src.client,load.generation,Ok(first)).unwrap().unwrap();
            let next = mail::start_more().unwrap();
            mail::more_loaded(&next, mail::fetch_more(&src.client,&next));
            assert_eq!(change.lock().unwrap().keyword_reads, 120, "unified={unified}");
            let expected: Vec<_> = (0..120).filter(|i| i % 6 != 0).map(|i| format!("m{i:03}")).collect();
            let mut listed: Vec<_> = mail::list_ids().iter().map(|id| real_id(id).to_owned()).collect();
            listed.sort_unstable();
            assert_eq!(listed, expected);
            mail::list_scope().unwrap().prepare(&HashSet::new()).unwrap().write();
            assert_eq!(change.lock().unwrap().keyword_reads, 360);
            assert_eq!(*writes.lock().unwrap(), expected.into_iter().map(|id| ("untagged-r7".into(),id)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn unified_paging_reconciles_an_arrival_and_reaches_every_exact_id() {
        use crate::mail;
        let _settings = crate::settings::CacheScope::new();
        crate::settings::with_live(|s| { s.prefs.insert("disableThreading".into(), json!(true)); s.save(); });
        for view in [View::Inboxes, View::AllMail, View::Unread, View::Starred] {
            let changes = Arc::new(Mutex::new(Changes::default()));
            let msg = |id, received| json!({"id":id,"receivedAt":received,"mailboxIds":{"inbox":true},"keywords":{"$flagged":true}});
            let messages = (0..80).map(|i| msg(format!("m{i:03}"), "2025-01-01T00:00:00Z")).collect();
            let (src, writes) = controlled("paging-r7", "fixture", vec![json!({"id":"inbox","role":"inbox"})], messages, Arc::default(), changes.clone());
            let load = mail::start_view(json!({"unified":true}), Default::default());
            let ((emails,total,threads), scope) = displayed(vec![src.clone()], "", view, 50);
            let first = crate::jmap::ListPage { emails,total,threads,mail_scope:Some(Arc::new(scope)),..Default::default() };
            mail::list_loaded(&src.client,load.generation,Ok((first,0))).unwrap().unwrap();
            {
                let mut change = changes.lock().unwrap();
                change.arrival = Some(msg("NEW".into(), "2026-01-01T00:00:00Z"));
                change.stall_next_anchor = matches!(view, View::Unread | View::Starred);
            }
            let next = mail::start_more().unwrap();
            mail::more_loaded(&next, mail::fetch_more(&src.client,&next));
            assert_eq!(mail::list_counts(), (81,81));
            assert!(mail::start_more().is_none());
            assert_eq!(changes.lock().unwrap().anchors, ["m049"]);
            let expected: Vec<_> = std::iter::once("NEW".into()).chain((0..80).map(|i| format!("m{i:03}"))).collect();
            assert_eq!(mail::list_ids().iter().map(|id| real_id(id).to_owned()).collect::<Vec<_>>(), expected);
            mail::list_scope().unwrap().prepare(&HashSet::new()).unwrap().write();
            assert_eq!(*writes.lock().unwrap(), expected.into_iter().map(|id| ("paging-r7".into(),id)).collect::<Vec<_>>());
        }
    }

    fn review_source(change: Arc<Mutex<Changes>>, offline: Arc<std::sync::atomic::AtomicBool>) -> (Source, Writes) {
        let boxes = vec![json!({"id":"spam","role":"junk"}), json!({"id":"inbox","role":"inbox"})];
        let msg = |id: &str, subject, date| json!({"id":id,"threadId":id,"subject":subject,"receivedAt":date,"mailboxIds":{"spam":true},"keywords":{}});
        controlled("review-account", "review", boxes, vec![msg("a", "invoice project", "1999-01-01T12:00:00Z"),
            msg("b", "invoice", "2021-01-01T12:00:00Z")], offline, change)
    }

    #[test]
    fn quoted_subject_uses_order_and_adjacency_in_list_and_write() {
        let inbox = vec![json!({"id":"inbox","role":"inbox"})];
        let message = |id, subject, seen| json!({"id":id,"subject":subject,"mailboxIds":{"inbox":true},"keywords":{"$seen":seen}});
        let (src, writes) = fixture("phrase-account", "phrase", inbox, vec![message("a","budget review",false),
            message("b","review latest budget",false), message("c","budget latest review",false), message("d","budget review",true)]);
        let ((rows, count, _), scope) = displayed(vec![src], "subject:\"budget review\"", View::Inboxes, 50);
        scope.prepare(&HashSet::new()).unwrap().write();
        assert_eq!(*writes.lock().unwrap(), [("phrase-account".into(),"a".into())]);
        assert_eq!(count, 2);
        assert_eq!(real_ids(&rows), ["a", "d"]);
    }

    fn real_ids(messages: &[Value]) -> Vec<&str> {
        let mut ids: Vec<_> = messages.iter().map(|m| real_id(m["id"].as_str().unwrap())).collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn default_all_mail_rechecks_archive_and_sent_roles_before_writing() {
        let _settings = crate::settings::CacheScope::new();
        for (role, explicit) in [("archive", false), ("sent", false), ("archive", true)] {
            let initial = vec![json!({"id":"inbox","role":"inbox"}), json!({"id":"projects"})];
            let change = Arc::new(Mutex::new(Changes::default()));
            let message = |id, mailbox: &str| json!({"id":id,"mailboxIds":{mailbox:true},"keywords":{}});
            let (source, writes) = controlled("all-role-account", "fixture", initial.clone(), vec![message("a","inbox"), message("b","projects")], Arc::default(), change.clone());
            if explicit {
                let account = source.client.account_scope();
                crate::settings::with_live(|s| {
                    s.prefs.insert(crate::shared_mail::ALL_FOLDERS.into(), json!({account: ["inbox", "projects"]}));
                    s.save();
                });
            }
            let ((rows, _, _), scope) = displayed(vec![source], "", View::AllMail, 50);
            assert_eq!(real_ids(&rows), ["a", "b"]);
            let plan = scope.prepare(&HashSet::new()).unwrap();
            let mut new = initial;
            new[1]["role"] = json!(role);
            change.lock().unwrap().boxes = Some(new);
            let outcome = plan.execute();
            use crate::mail_scope::ReadOutcome;
            if explicit {
                assert!(matches!(outcome, ReadOutcome::Applied { marked: 2, .. }));
                assert_eq!(*writes.lock().unwrap(), [("all-role-account".into(),"a".into()), ("all-role-account".into(),"b".into())]);
            } else {
                assert_eq!(*writes.lock().unwrap(), []);
                let ReadOutcome::Reconfirm(revised) = outcome else { panic!("expected a revised confirmation"); };
                assert_eq!(revised.count(), 1);
                assert!(matches!(revised.execute(), ReadOutcome::Applied { marked: 1, .. }));
                assert_eq!(*writes.lock().unwrap(), [("all-role-account".into(),"a".into())]);
            }
        }
    }

    #[test]
    fn local_search_builds_exclusions_from_the_same_snapshot_as_preflight() {
        use crate::mail_scope::{LocalView, ReadOutcome};
        let cached = vec![json!({"id":"inbox","role":"inbox"}),json!({"id":"old","role":"junk"}),json!({"id":"new"})];
        crate::mail::install_mailboxes("fixture", "fixture", cached.clone());
        let fresh = vec![cached[0].clone(),json!({"id":"old"}),json!({"id":"new","role":"junk"})];
        let message = |id, mailbox: &str| json!({"id":id,"mailboxIds":{mailbox:true},"keywords":{"$color:blue":true,"$flagged":true}});
        for local in [LocalView::Account, LocalView::Starred, LocalView::Tag("blue".into()), LocalView::Folder("inbox".into())] {
            let changes = Arc::new(Mutex::new(Changes::default()));
            let (src, writes) = controlled("local-role-account", "fixture", fresh.clone(), vec![message("a","inbox"),
                message("b","old"), message("c","new")], Arc::default(), changes.clone());
            let folder = matches!(local, LocalView::Folder(_));
            let query = crate::gsearch::parse(if folder { "is:unread is:anything" } else { "is:unread" });
            let filter = if folder { crate::gsearch::mailbox_search_filter(&query.raw, Some("inbox"), crate::mail::role_id) }
                else { crate::gsearch::global_mail_filter(&query, crate::mail::role_id) };
            let request = Request { query, local: Some(local), ..Default::default() };
            let (page, _) = crate::mail::fetch_view(&src.client, filter, 50, &[], None, false, request).unwrap();
            let scope = page.mail_scope.unwrap();
            assert_eq!(real_ids(&page.emails), if folder { ["a", "c"] } else { ["a", "b"] });
            let plan = scope.prepare(&HashSet::new()).unwrap();
            assert_eq!(plan.count(), 2);
            changes.lock().unwrap().boxes = Some(cached.clone());
            let outcome = plan.execute();
            assert_eq!(*writes.lock().unwrap(), []);
            let ReadOutcome::Reconfirm(revised) = outcome else { panic!("expected a revised confirmation"); };
            assert_eq!(revised.count(), 1);
            assert!(matches!(revised.execute(), ReadOutcome::Applied { marked: 1, .. }));
            assert_eq!(*writes.lock().unwrap(), [("local-role-account".into(),"a".into())]);
        }
    }

    #[test]
    fn unthreaded_unread_first_lists_and_pages_every_confirmed_id() {
        let _settings = crate::settings::CacheScope::new();
        crate::settings::with_live(|s| {
            s.prefs.insert("mvInboxType".into(), json!("unread-first"));
            s.prefs.insert("mvUnreadSectionSize".into(), json!(5));
            s.prefs.insert("disableThreading".into(), json!(true));
            s.save();
        });
        let boxes = vec![json!({"id":"inbox","role":"inbox"})];
        crate::mail::install_mailboxes("fixture", "fixture", boxes.clone());
        let messages = (0..12).map(|i| json!({"id":format!("u{i:02}"),"mailboxIds":{"inbox":true},"keywords":{}})).collect();
        let (src, writes) = fixture("unread-first-account", "fixture", boxes, messages);
        let filter = json!({"inMailbox":"inbox"});
        let load = crate::mail::start_view(filter.clone(), Default::default());
        assert!(!load.collapse);
        let (page, section) = crate::mail::fetch_view(&src.client, filter, 3, &[], load.unread_first, load.collapse, Default::default()).unwrap();
        assert_eq!(page.total, 12);
        assert_eq!(section, 5);
        let first = crate::mail::list_loaded(&src.client, load.generation, Ok((page, section))).unwrap().unwrap();
        assert_eq!(first, (0..8).map(|i| format!("u{i:02}")).collect::<Vec<_>>());
        let next = crate::mail::start_more().unwrap();
        let (all, _) = crate::mail::fetch_more(&src.client, &next).unwrap();
        assert_eq!(all.total, 12);
        assert_eq!(real_ids(&all.emails), (0..12).map(|i| format!("u{i:02}")).collect::<Vec<_>>());
        assert_eq!(all.emails.iter().filter(|m| m["__unreadSection"] == true).count(), 5);
        crate::mail::more_loaded(&next, Ok((all, Default::default())));
        assert!(crate::mail::start_more().is_none());
        let loaded = first.into_iter().collect();
        let plan = crate::mail::list_scope().unwrap().prepare(&loaded).unwrap();
        assert!(plan.beyond_loaded);
        plan.write();
        assert_eq!(*writes.lock().unwrap(), (0..12).map(|i| ("unread-first-account".into(), format!("u{i:02}"))).collect::<Vec<_>>());
    }

    #[test]
    fn sidebar_and_typed_tags_find_count_and_write_both_keyword_spellings() {
        for typed in [false, true] {
            let boxes = vec![json!({"id":"inbox","role":"inbox"})];
            let m = |id, keyword: &str| json!({"id":id,"mailboxIds":{"inbox":true},"keywords":{keyword:true}});
            let (src, writes) = fixture("tag-prefix-account", "fixture", boxes, vec![m("a","$label:blue"),m("b","$color:blue"),m("c","$color:red")]);
            assert_eq!(crate::mail::tag_counts(&src.client).get("blue"), Some(&2));
            let filter = if typed {
                let request = Request { query: crate::gsearch::parse("tag:Blue"), ..Default::default() };
                crate::gsearch::and_all(request.tag_conditions("fixture").unwrap())
            } else { crate::mail::tag_filter("blue") };
            let (page, _) = crate::mail::fetch_view(&src.client, filter, 50, &[], None, false, Default::default()).unwrap();
            page.mail_scope.unwrap().prepare(&HashSet::new()).unwrap().write();
            assert_eq!(*writes.lock().unwrap(), [("tag-prefix-account".into(),"a".into()),("tag-prefix-account".into(),"b".into())]);
            assert_eq!(page.total, 2);
            assert_eq!(real_ids(&page.emails), ["a", "b"]);
        }
    }

    #[test]
    fn repeated_restrictions_intersect_before_listing_or_writing() {
        for (query, wanted) in [("in:spam is:read is:unread", vec![]), ("in:spam subject:project subject:invoice", vec!["a"]),
            ("in:spam before:2000-01-01 before:2029-01-01", vec!["a"])] {
            let (src, writes) = review_source(Arc::default(), Arc::default());
            let ((rows, _, _), scope) = displayed(vec![src], query, View::Inboxes, 50);
            if let Ok(plan) = scope.prepare(&HashSet::new()) { plan.write(); }
            assert_eq!(*writes.lock().unwrap(), wanted.iter().map(|id| ("review-account".into(), (*id).into())).collect::<Vec<(String,String)>>());
            assert_eq!(rows.iter().map(|m| real_id(m["id"].as_str().unwrap())).collect::<Vec<_>>(), wanted);
        }
    }

    #[test]
    fn incomplete_or_duplicate_pages_never_authorize_bulk_writes() {
        for (collapse, broken_get) in [(true, 1), (false, 2)] {
            let changes = Arc::new(Mutex::new(Changes { broken_get, ..Default::default() }));
            let (src, writes) = review_source(changes.clone(), Arc::default());
            let request = Request { query: crate::gsearch::parse("in:spam"), ..Default::default() };
            let local_request = Request { local: Some(crate::mail_scope::LocalView::Account), ..request.clone() };
            let local = crate::mail::fetch_view(&src.client, json!({}), 50, &[], None, collapse, local_request);
            assert!(local.is_err());
            let scope = resolved_sources(ResolvedScope { request, ..Default::default() }, vec![src], View::Inboxes);
            let (_, scope) = page_resolved(scope, &HashMap::new(), &HashMap::new(), 50, collapse);
            changes.lock().unwrap().broken_get = 0;
            if let Ok(plan) = scope.prepare(&HashSet::new()) { plan.write(); }
            assert_eq!(*writes.lock().unwrap(), []);
            assert!(!scope.can_write());
        }
    }

    #[test]
    fn preflight_count_change_or_failed_account_aborts_every_write() {
        for unavailable in [true, false] {
            let changes = Arc::new(Mutex::new(Changes::default()));
            let offline = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (work, work_writes) = review_source(changes.clone(), offline.clone());
            let (personal, personal_writes) = spam("personal-account", "personal", "$label:blue");
            let (_, scope) = displayed(vec![personal, work], "in:spam", View::Inboxes, 50);
            let plan = scope.prepare(&HashSet::new()).unwrap();
            assert_eq!(plan.count(), 4);
            if unavailable { offline.store(true, std::sync::atomic::Ordering::Relaxed); }
            else { changes.lock().unwrap().already_read = Some("b".into()); }
            let outcome = plan.execute();
            assert_eq!(*personal_writes.lock().unwrap(), []);
            assert_eq!(*work_writes.lock().unwrap(), []);
            if unavailable {
                assert!(matches!(outcome, crate::mail_scope::ReadOutcome::Blocked(reason) if reason.contains("unavailable")));
            } else {
                let crate::mail_scope::ReadOutcome::Reconfirm(revised) = outcome else { panic!("expected a revised confirmation"); };
                assert_eq!(revised.count(), 3);
                assert!(matches!(revised.execute(), crate::mail_scope::ReadOutcome::Applied { confirmed: 3, marked: 3, .. }));
                assert_eq!(*personal_writes.lock().unwrap(), [("personal-account".into(), "personal-account-plain".into()), ("personal-account".into(), "personal-account-tagged".into())]);
                assert_eq!(*work_writes.lock().unwrap(), [("review-account".into(), "a".into())]);
            }
        }
    }

    #[test]
    fn reassigned_role_blocks_confirmed_ids_from_old_mailbox() {
        let changes = Arc::new(Mutex::new(Changes::default()));
        let (src, writes) = review_source(changes.clone(), Arc::default());
        let (_, scope) = displayed(vec![src], "in:spam", View::Inboxes, 50);
        let plan = scope.prepare(&HashSet::new()).unwrap();
        changes.lock().unwrap().role_moved = true;
        assert!(matches!(plan.execute(), crate::mail_scope::ReadOutcome::Blocked(reason) if reason.contains("role changed")));
        assert_eq!(*writes.lock().unwrap(), []);
    }

    #[test]
    fn sidebar_folder_tree_counts_before_writing_only_its_ids() {
        let boxes = vec![json!({"id":"inbox"}), json!({"id":"child","parentId":"inbox"}), json!({"id":"spam"})];
        let message = |id, folder: &str| json!({"id":id,"mailboxIds":{folder:true}, "keywords":{}});
        for tree in [false, true] {
            let (src, writes) = fixture("sidebar-account", "login", boxes.clone(), vec![message("a", "inbox"), message("b", "child"), message("c", "spam")]);
            let scope = ResolvedScope::folder(src.client.clone(), src.user, "inbox", tree, false, "Inbox".into()).unwrap();
            let plan = scope.prepare(&HashSet::from(["a".into()])).unwrap();
            assert_eq!(plan.count(), if tree { 2 } else { 1 });
            assert_eq!(plan.beyond_loaded, tree);
            assert_eq!(*writes.lock().unwrap(), []);
            let count = plan.count();
            assert!(matches!(plan.execute(), crate::mail_scope::ReadOutcome::Applied { confirmed, marked, .. } if confirmed == count && marked == count));
            let expected: Vec<_> = ["a", "b"].into_iter().take(count).map(|id| ("sidebar-account".into(), id.into())).collect();
            assert_eq!(*writes.lock().unwrap(), expected);
        }
    }

    #[test]
    fn unread_first_next_page_keeps_no_tags_and_its_section() {
        let _settings = crate::settings::CacheScope::new();
        crate::settings::with_live(|settings| { settings.prefs.insert("mvInboxType".into(), json!("unread-first")); settings.save(); });
        crate::mail::install_mailboxes("test", "test", vec![json!({"id":"inbox","role":"inbox"})]);
        let boxes = vec![json!({"id":"inbox","role":"inbox"})];
        let messages = (0..120).map(|i| json!({"id":format!("m{i:03}"),"threadId":format!("t{i:03}"),"mailboxIds":{"inbox":true},
            "keywords":if i % 4 == 0 { json!({"$label:imported":true}) } else { json!({}) }})).collect();
        let (src, writes) = fixture("paged", "test", boxes, messages);
        let filter = json!({"inMailbox":"inbox"});
        let request = Request { query: crate::gsearch::parse("is:untagged"), ..Default::default() };
        let load = crate::mail::start_view(filter.clone(), request.clone());
        assert!(load.unread_first.is_some());
        let page = crate::mail::fetch_view(&src.client, filter, load.page, &[], load.unread_first, true, request);
        crate::mail::list_loaded(&src.client, load.generation, page).unwrap().unwrap();
        let more = crate::mail::start_more().unwrap();
        let page = crate::mail::fetch_more(&src.client, &more).unwrap().0;
        assert_eq!(page.total, 90);
        assert_eq!(page.emails.iter().filter(|m| m["__unreadSection"] == true).count(), 25);
        assert!(page.emails.iter().all(|m| !crate::tags::has_any(m)));
        crate::mail::list_scope().unwrap().prepare(&HashSet::new()).unwrap().write();
        assert_eq!(*writes.lock().unwrap(), (0..120).filter(|i| i%4!=0).map(|i| ("paged".into(),format!("m{i:03}"))).collect::<Vec<_>>());
    }

    fn spam(account: &str, login: &str, tag: &str) -> (Source, Writes) {
        spam_with_failure(account, login, tag, Arc::default())
    }

    fn spam_with_failure(account: &str, login: &str, tag: &str, offline: Arc<std::sync::atomic::AtomicBool>) -> (Source, Writes) {
        let box_id = format!("{account}-spam");
        fixture_with_failure(account, login, vec![json!({"id": box_id, "role": "junk"}), json!({"id": "inbox", "role": "inbox"})], vec![
            json!({"id": format!("{account}-plain"), "mailboxIds": {box_id.clone(): true}, "keywords": {}}),
            json!({"id": format!("{account}-tagged"), "mailboxIds": {box_id: true}, "keywords": {tag: true}}),
            json!({"id": format!("{account}-outside"), "mailboxIds": {"inbox": true}, "keywords": {}}),
        ], offline)
    }

    fn displayed(sources: Vec<Source>, query: &str, view: View, limit: usize) -> (Page, ResolvedScope) {
        let logins: Vec<_> = sources.iter().map(|source| crate::oauth::LoginId::from_entry(&json!({
            "loginId": source.user, "user": format!("{}@example.test", source.user)
        }))).collect();
        let request = Request::search(crate::gsearch::parse(query), "Spam".into(), &logins);
        let scope = resolved_sources(ResolvedScope { request, ..Default::default() }, sources, view);
        page_resolved(scope, &HashMap::new(), &HashMap::new(), limit, false)
    }

    fn listed(src: &Source, text: &str) -> Vec<String> {
        source_page(src, Some(text), 0, 10, false, View::Inboxes).unwrap().0.iter()
            .map(|m| real_id(m["id"].as_str().unwrap()).to_owned()).collect()
    }

    #[test]
    fn account_qualifier_limits_unified_lists_and_exact_writes() {
        let (personal, personal_writes) = spam("private-jmap", "personal", "$label:home");
        let (work, work_writes) = spam("office-jmap", "work", "$label:project");
        let work_query = "account:work in:spam is:unread";
        let profiles = [crate::oauth::LoginId::from_entry(&json!({"loginId": "personal", "user": "personal@example.test"})),
                        crate::oauth::LoginId::from_entry(&json!({"loginId": "work", "user": "work@example.test"}))];
        assert_eq!(qualified_users(vec!["personal".into(), "work".into()], "work@example.test", &profiles), ["work"]);
        for qualifier in ["unknown", "work"] {
            for user in qualified_users(vec!["personal".into()], qualifier, &profiles) {
                let source = [&personal, &work].into_iter().find(|source| source.user == user).unwrap();
                mark_source_read(source, &source.client, Some(work_query), View::Inboxes).unwrap();
            }
        }
        assert_eq!(*personal_writes.lock().unwrap(), []);
        assert_eq!(*work_writes.lock().unwrap(), []);
        for (src, query) in [(&personal, work_query), (&personal, "account:unknown in:spam is:unread"),
                              (&work, "account:unknown in:spam is:unread")] {
            mark_source_read(src, &src.client, Some(query), View::Inboxes).unwrap();
        }
        assert_eq!(*personal_writes.lock().unwrap(), []);
        assert_eq!(*work_writes.lock().unwrap(), []);
        assert_eq!(listed(&work, work_query), ["office-jmap-plain", "office-jmap-tagged"]);
        assert_eq!(mark_source_read(&work, &work.client, Some(work_query), View::Inboxes).unwrap(), (2, None));
        assert_eq!(*work_writes.lock().unwrap(), vec![
            ("office-jmap".into(), "office-jmap-plain".into()), ("office-jmap".into(), "office-jmap-tagged".into()),
        ]);
        assert!(listed(&personal, work_query).is_empty());
        assert!(listed(&personal, "account:unknown in:spam").is_empty());
        assert_eq!(listed(&work, "account:work in:spam"), ["office-jmap-plain", "office-jmap-tagged"]);
    }

    #[test]
    fn no_tags_excludes_each_sources_custom_tags_from_exact_writes() {
        let _settings = crate::settings::CacheScope::new();
        let accounts = [("private-jmap", "personal", "house", "$label:"), ("office-jmap", "work", "projects/client", "$color:")];
        for (_, login, tag, _) in accounts {
            crate::tags::save_for(login, &[crate::tags::TagDef { id: tag.into(), label: tag.into(), color: "blue".into() }]);
        }
        for (account, login, tag, prefix) in accounts {
            let (source, written) = spam(account, login, &format!("{prefix}{tag}"));
            let query = "in:spam is:untagged is:unread";
            let visible = listed(&source, query);
            assert_eq!(mark_source_read(&source, &source.client, Some(query), View::Inboxes).unwrap(), (1, None));
            assert_eq!(*written.lock().unwrap(), vec![(account.into(), format!("{account}-plain"))]);
            assert_eq!(visible, [format!("{account}-plain")]);
        }
    }

    #[test]
    fn non_mail_requests_never_list_or_write_mail() {
        for view in [View::Inboxes, View::AllMail, View::Unread, View::Starred] {
            for kind in ["calendar", "contacts", "files"] {
                let (personal, writes) = spam("personal-jmap", "personal", "$label:home");
                let (work, work_writes) = spam("work-jmap", "work", "$label:office");
                let query = format!("in:{kind} in:spam is:unread");
                let ((rows, count, _), scope) = displayed(vec![personal, work], &query, view, 50);
                assert_eq!(count, 0);
                assert!(rows.is_empty());
                assert!(scope.prepare(&HashSet::new()).err().unwrap().contains(kind));
                assert_eq!(*writes.lock().unwrap(), []);
                assert_eq!(*work_writes.lock().unwrap(), []);
            }
        }
    }

    #[test]
    fn unlisted_recovered_account_receives_no_bulk_writes() {
        let (personal, personal_writes) = spam("personal-jmap", "personal", "$label:home");
        let offline = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (work, work_writes) = spam_with_failure("work-jmap", "work", "$label:project", offline.clone());
        let query = "in:spam is:unread";
        let sources = vec![personal, work];
        let ((visible, total, _), scope) = displayed(sources.clone(), query, View::Inboxes, 50);
        assert_eq!(visible.len(), 2);
        assert_eq!(total, 2);
        assert!(scope.failures.contains_key("work"));
        assert!(scope.sources.iter().all(|source| source.route.account == "personal-jmap"));
        offline.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(scope.prepare(&HashSet::new()).is_err());
        assert_eq!(*personal_writes.lock().unwrap(), []);
        assert_eq!(*work_writes.lock().unwrap(), []);
        let ((_, total, _), scope) = displayed(sources, query, View::Inboxes, 50);
        assert_eq!(total, 4);
        assert_eq!(scope.prepare(&HashSet::new()).unwrap().write().0, 4);
        assert_eq!(*personal_writes.lock().unwrap(), [("personal-jmap".into(), "personal-jmap-plain".into()), ("personal-jmap".into(), "personal-jmap-tagged".into())]);
        assert_eq!(*work_writes.lock().unwrap(), [("work-jmap".into(), "work-jmap-plain".into()), ("work-jmap".into(), "work-jmap-tagged".into())]);
    }

    #[test]
    fn no_tags_checks_imported_label_and_color_keywords_on_the_message() {
        let _settings = crate::settings::CacheScope::new();
        for (account, tag) in [("personal-jmap", "$label:imported-review"), ("work-jmap", "$color:legacy") ] {
            let (src, writes) = spam(account, account, tag);
            let query = "in:spam is:unread has:notag";
            let ((rows, total, _), scope) = displayed(vec![src], query, View::Inboxes, 1);
            assert_eq!(total, 1);
            assert_eq!(scope.prepare(&HashSet::new()).unwrap().write().0, 1);
            assert_eq!(*writes.lock().unwrap(), [(account.into(), format!("{account}-plain"))]);
            assert_eq!(real_id(rows[0]["id"].as_str().unwrap()), format!("{account}-plain"));
        }
    }

    #[test]
    fn unresolved_or_conflicting_account_terms_produce_zero_writes() {
        let (personal, personal_writes) = spam("personal-jmap", "personal", "$label:home");
        let (work, writes) = spam("work-jmap", "work", "$label:project");
        for query in ["account:unknown account:work in:spam", "account:personal account:work in:spam", "tag:does-not-exist in:spam"] {
            let ((rows, total, _), scope) = displayed(vec![personal.clone(), work.clone()], query, View::Inboxes, 50);
            assert!(scope.prepare(&HashSet::new()).is_err());
            assert_eq!(*writes.lock().unwrap(), []);
            assert_eq!(*personal_writes.lock().unwrap(), []);
            assert!(rows.is_empty());
            assert_eq!(total, 0);
        }
        let ((_, total, _), scope) = displayed(vec![personal, work], "account:work account:work@example.test in:spam", View::Inboxes, 50);
        assert_eq!(total, 2);
        assert_eq!(scope.prepare(&HashSet::new()).unwrap().write().0, 2);
        assert_eq!(*personal_writes.lock().unwrap(), []);
        assert_eq!(*writes.lock().unwrap(), [("work-jmap".into(), "work-jmap-plain".into()), ("work-jmap".into(), "work-jmap-tagged".into())]);
    }

    #[test]
    fn bulk_mark_beyond_loaded_rows_waits_for_exact_count_confirmation() {
        let (work, writes) = spam("work-jmap", "work", "$label:project");
        let query = "in:spam is:unread";
        let ((rows, total, _), scope) = displayed(vec![work.clone()], query, View::Inboxes, 1);
        assert_eq!(total, 2);
        let loaded = rows.iter().map(|row| row["id"].as_str().unwrap().to_owned()).collect();
        let plan = scope.prepare(&loaded).unwrap();
        assert!(plan.beyond_loaded);
        assert_eq!(plan.count(), 2);
        assert_eq!(*writes.lock().unwrap(), [], "the user has not confirmed the two-message write");
        let ((rows, _, _), scope) = displayed(vec![work], query, View::Inboxes, 50);
        let loaded = rows.iter().map(|row| row["id"].as_str().unwrap().to_owned()).collect();
        assert!(!scope.prepare(&loaded).unwrap().beyond_loaded);
        assert_eq!(plan.write().0, 2);
        assert_eq!(*writes.lock().unwrap(), [("work-jmap".into(), "work-jmap-plain".into()), ("work-jmap".into(), "work-jmap-tagged".into())]);
    }
}

/// Refresh the inbox unread count of every source (for the folder badge).
pub fn refresh_counts() {
    let handles: Vec<_> = sources().into_iter().map(|s| std::thread::spawn(move || {
        let n = mailboxes_of(&s.client, &s.account).ok().and_then(|b| inbox_of(&b).map(|i| i["unreadEmails"].as_i64().unwrap_or(0)));
        (s.key(), n)
    })).collect();
    let mut m = HashMap::new();
    for h in handles {
        if let Ok((k, Some(n))) = h.join() { m.insert(k, n); }
    }
    *UNREAD.lock().unwrap() = Some(m);
}

/// Unread across the unified inboxes. The active login's own inbox count is passed in
/// (it is fresher, from the sidebar's mailbox list); other sources come from the last refresh.
pub fn unread_total(active_inbox_unread: i64) -> i64 {
    let active = active_user();
    let others: i64 = if cross_account() {
        UNREAD.lock().unwrap().as_ref().map(|m| m.iter()
            .filter(|(key, _)| key.as_str() != active && !key.contains('#'))
            .map(|(_, n)| *n).sum()).unwrap_or(0)
    } else { 0 };
    active_inbox_unread + others
}

/// Watch a pooled login's push stream (not the active one: main's start_push has it) and
/// refresh the unified counts, then call `on_change`, on changes.
pub fn watch(user: &str, on_change: Notify) {
    if user == active_user() { return; }
    let token = WATCH_TOKEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    {
        let mut g = WATCHING.lock().unwrap();
        let g = g.get_or_insert_with(HashMap::new);
        if g.contains_key(user) { return; }
        g.insert(user.to_string(), token);
    }
    let gen = WATCH_GEN.load(std::sync::atomic::Ordering::SeqCst);
    let user = user.to_string();
    std::thread::spawn(move || { loop {
        // this thread owns the watch only while its token is the registered one: after sign-out,
        // the login becoming active, or a newer watcher, it stops
        let live = || WATCH_GEN.load(std::sync::atomic::Ordering::SeqCst) == gen
            && WATCHING.lock().unwrap().as_ref().and_then(|s| s.get(&user)) == Some(&token)
            && enabled() && cross_account();
        let Some(c) = cached(&user) else { break };
        if !live() { break; }
        let n2 = on_change.clone();
        // every event is seen (a ping every 30 s), so a stopped watcher closes its connection
        // within half a minute
        let res = c.watch(&["Email", "Thread", "Mailbox"], &mut |ev| {
            if !live() { return false; }
            if let crate::jmap::PushEvent::State(v) = &ev {
                // its folders changed: the copy and move pickers load them again
                if crate::jmap::changed_types(v, &c.account).contains_key("Mailbox") { crate::ctxmenu::folders_changed(&user); }
                let n3 = n2.clone();
                std::thread::spawn(move || {
                    refresh_counts();
                    n3();
                });
            }
            true
        });
        if !live() { break; }
        // a rejected sign-in is final: stop watching, the login waits for the user
        if res.as_ref().err().is_some_and(|e| crate::jmap::auth_rejected(e)) {
            with_rejections(|r| r.reject(&user));
            break;
        }
        if res.is_err() { std::thread::sleep(std::time::Duration::from_secs(20)); }
    }
        // free the slot (unless a newer watcher holds it) so the login can be watched again
        if let Some(g) = WATCHING.lock().unwrap().as_mut() { if g.get(&user) == Some(&token) { g.remove(&user); } }
    });
}

/// Resolve a destination in another account by the folder the user picked in the active
/// one: the same role, else the same name (case-insensitive).
pub fn match_mailbox(list: &[Value], role: &str, name: &str) -> Option<String> {
    let by_role = if role.is_empty() { None } else { list.iter().find(|m| m["role"] == role) };
    by_role.or_else(|| list.iter().find(|m| m["name"].as_str().is_some_and(|n| !name.is_empty() && n.eq_ignore_ascii_case(name))))
        .and_then(|m| m["id"].as_str().map(String::from))
}

/// Encode a "move to the matching folder" action (role, name) for mail::apply.
pub fn moveto_action(role: &str, name: &str) -> String { format!("moveto:{role}\u{1f}{name}") }

/// The destination of a `moveto:` action in the account `c` reaches as `account`.
pub fn resolve_moveto(c: &Client, account: &str, spec: &str) -> Result<String, String> {
    let (role, name) = spec.split_once('\u{1f}').unwrap_or(("", spec));
    match_mailbox(&mailboxes_of(c, account)?, role, name)
        .ok_or_else(|| format!("No folder \"{name}\" in that account."))
}

/// Mail actions on rows of a shared account (the login's client methods address its own
/// account, so these go out with the shared account id).
pub fn shared_apply(c: &Client, account: &str, ids: &[String], action: &str) -> Result<(), String> {
    let set = |patch: Value| -> Result<(), String> {
        let update: serde_json::Map<String, Value> = ids.iter().map(|i| (i.clone(), patch.clone())).collect();
        let r = c.call(json!([["Email/set", {"accountId": account, "update": update}, "s"]]))?;
        // a refused call (no rights in that account, an unknown account) is no success
        if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
        match r[0][1]["notUpdated"].as_object() {
            Some(o) if !o.is_empty() => Err(o.values().map(crate::jmap::set_error).collect::<Vec<_>>().join("; ")),
            _ => Ok(()),
        }
    };
    let role_target = |role: &str| -> Result<String, String> {
        match_mailbox(&mailboxes_of(c, account)?, role, "").ok_or_else(|| format!("The shared account has no {role} folder."))
    };
    match action {
        "read" => set(json!({"keywords/$seen": true})),
        "unread" => set(json!({"keywords/$seen": null})),
        "star" => set(json!({"keywords/$flagged": true})),
        "unstar" => set(json!({"keywords/$flagged": null})),
        "pin" => set(json!({"keywords/$pinned": true})),
        "unpin" => set(json!({"keywords/$pinned": null})),
        "destroy" => c.scoped(account).destroy(ids).map(|_| ()),
        "trash-read" => { let t = role_target("trash")?; set(json!({"mailboxIds": {t: true}, "keywords/$seen": true})) }
        "spam" | "notspam" => c.scoped(account).mark_spam(ids, action == "spam"),
        "delete" | "archive" => {
            let role = if action == "delete" { "trash" } else { "archive" };
            let t = role_target(role)?;
            set(json!({"mailboxIds": {t: true}}))
        }
        a if a.starts_with("move:") => set(json!({"mailboxIds": {&a[5..]: true}})),
        a if a.starts_with("moveto:") => { let t = resolve_moveto(c, account, &a[7..])?; set(json!({"mailboxIds": {t: true}})) }
        a => Err(format!("Unknown action {a}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_review_foreign_roles_account_for_uncached_mailbox_memberships() {
        let boxes = vec![json!({"id": "trash", "role": "trash"})];
        let message = json!({"mailboxIds": {"trash": true, "uncached": true, "not-a-member": false}});
        assert_eq!(roles_in(&boxes, &message), vec!["trash".to_string(), String::new()]);
    }

    #[test]
    fn all_mail_queries_use_the_folder_settings_scope() {
        let c = Arc::new(Client::fake("https://mail.example.test", "own", &[], |_| unreachable!()));
        let mut settings = crate::settings::Settings::with_prefs(Default::default());
        settings.prefs.insert(crate::shared_mail::ALL_FOLDERS.into(), json!({(c.account_scope()): ["archive"]}));
        let src = Source { user: c.login_key().into(), client: c, account: "own".into(), shared: false };
        let boxes = [json!({"id":"inbox","role":"inbox"}), json!({"id":"archive","role":"archive"})];
        assert_eq!(all_mail_scope(&boxes, configured_all_folders(&settings, &src)),
            Some(json!({"operator":"OR","conditions":[{"inMailbox":"archive"}]})));
        let src = Source { shared: true, ..src };
        assert_eq!(all_mail_scope(&boxes, configured_all_folders(&settings, &src)),
            Some(json!({"operator":"OR","conditions":[{"inMailbox":"inbox"}]})));
    }

    #[test]
    fn historical_server_keys_migrate_to_the_login_uuid_in_live_prefs_and_backups() {
        let _scope = crate::settings::CacheScope::new();
        let c = Arc::new(Client::fake("https://mail.test/path", "own", &[], |_| unreachable!()));
        let key = crate::shared_mail::ALL_FOLDERS;
        let legacy = format!("{}\n{}\n{}", c.base, c.username, c.account);
        let old = [format!("account:{legacy}"), legacy, "account:https://mail.test\nown".into()];
        let owner = c.account_scope();
        let src = Source { user: c.login_key().into(), client: c.clone(), account: c.account.clone(), shared: false };
        for alias in old {
            let map = json!({(key):{(alias.clone()):["archive"]}});
            let mut prefs = crate::settings::Settings::with_prefs(map.as_object().unwrap().clone());
            assert_eq!(configured_all_folders(&prefs, &src), Some(vec!["archive".into()]));
            assert!(crate::shared_mail::migrate_all_folders(&mut prefs.prefs, Some(&c)));
            assert_eq!(prefs.prefs[key][&owner], json!(["archive"]));
            assert!(prefs.prefs[key].get(&alias).is_none());
            let mut dst = crate::settings::Settings::with_prefs(Default::default());
            dst.import_backup_for(&json!({"app":"mdmail","settings":map}), Some(&c)).unwrap();
            assert_eq!(dst.prefs[key][&owner], json!(["archive"]));
            assert!(dst.prefs[key].get(&alias).is_none());
        }
    }

    #[test]
    fn legacy_all_mail_scope_survives_disk_load_and_backup_import() {
        let scope = crate::settings::CacheScope::new();
        let c = Arc::new(Client::fake("https://mail.test", "own", &[], |_| unreachable!()));
        let old = c.state_key();
        let new = c.account_scope();
        let key = crate::shared_mail::ALL_FOLDERS;
        let src = Source { user: c.login_key().into(), client: c, account: "own".into(), shared: false };
        let legacy = json!({(key): {(old.clone()): ["archive"]}});
        assert_eq!(configured_all_folders(&crate::settings::Settings::with_prefs(legacy.as_object().unwrap().clone()), &src), Some(vec!["archive".into()]));
        std::fs::write(scope.file(), legacy.to_string()).unwrap();
        let mut prefs = crate::settings::Settings::load();
        assert_eq!(configured_all_folders(&prefs, &src), Some(vec!["archive".into()]));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let saved = loop {
            let value: Value = serde_json::from_slice(&std::fs::read(scope.file()).unwrap()).unwrap();
            if value[key].get(&new).is_some() { break value; }
            assert!(std::time::Instant::now() < deadline, "migration must schedule its own save");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(saved[key][&new], json!(["archive"]));
        assert!(saved[key].get(&old).is_none());
        let backup = json!({"app":"mdmail", "settings":{(key):{(old):[]}}});
        assert_eq!(prefs.import(&backup).unwrap(), 0);
        assert_eq!(configured_all_folders(&prefs, &src), Some(vec![]));
        assert_eq!(prefs.prefs[key][&new], json!([]));
    }

    #[test]
    fn a_shared_folder_stamps_every_action_member_of_an_anchored_conversation() {
        let row = |id: &str, day: usize| json!({"id": id, "threadId": "thread",
            "mailboxIds": {"box": true}, "receivedAt": format!("2026-12-{day:02}T10:00:00Z")});
        let mut c = Client::fake("https://mail.example.test", "own", &[], move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|call| {
                let args = &call[1];
                assert_eq!(args["accountId"], "shared");
                let result = match call[0].as_str().unwrap() {
                    "Mailbox/get" => json!({"list": [{"id": "box", "role": "inbox"}]}),
                    "Email/query" => {
                        assert_eq!(args["collapseThreads"], true);
                        assert_eq!(args["anchor"], "prev");
                        assert_eq!(args["filter"], json!({"inMailbox": "box"}));
                        json!({"ids": ["new"], "position": 1, "total": 2})
                    }
                    "Email/get" if args.get("#ids").is_some() => json!({"list": [row("new", 2)]}),
                    "Email/get" => {
                        assert_eq!(args["ids"], json!(["old"]));
                        json!({"list": [row("old", 1)]})
                    }
                    "Thread/get" => json!({"list": [{"id": "thread", "emailIds": ["old", "new"]}]}),
                    other => panic!("Unexpected call {other}"),
                };
                json!([call[0], result, call[2]])
            }).collect())
        });
        c.session["accounts"]["shared"]["accountCapabilities"]["urn:ietf:params:jmap:mail"] = json!({});
        c.set_live_session(c.session.clone());
        let login = c.login_key().to_owned();
        let page = fetch_shared(&c, &login, "shared", &json!({"inMailbox":"box"}), 1, Some("prev"), 50, true).unwrap();
        let rep = row_id(&login, Some("shared"), "new");
        let old = row_id(&login, Some("shared"), "old");
        assert_eq!(page.total, 2);
        assert_eq!(page.emails.len(), 1);
        assert_eq!(page.emails[0]["id"], rep);
        assert_eq!(page.threads[&row_id(&login, Some("shared"), "thread")], 2);
        assert_eq!(crate::thread_rows::action_ids(&page.emails, std::slice::from_ref(&rep)), [rep.clone(), old]);
    }

    #[test]
    fn a_rejected_login_waits_for_a_new_sign_in_and_is_announced_once() {
        let mut r = Rejections::default();
        assert!(!r.is_rejected("a@example.test"));
        assert!(!r.take_notice("a@example.test"));
        r.reject("a@example.test");
        r.reject("a@example.test");
        assert!(r.is_rejected("a@example.test"));
        assert!(!r.is_rejected("b@example.test"));
        assert!(r.take_notice("a@example.test"));
        assert!(!r.take_notice("a@example.test"));
        // still rejected after the notice
        assert!(r.is_rejected("a@example.test"));
        // signing in again clears it, and a later rejection is announced again
        r.clear("a@example.test");
        assert!(!r.is_rejected("a@example.test"));
        r.reject("a@example.test");
        assert!(r.take_notice("a@example.test"));
    }

    #[test]
    fn other_logins_badge_sum() {
        let m: HashMap<String, i64> = [("a@x".to_string(), 3), ("b@y".to_string(), 4), ("c@z".to_string(), -1)].into_iter().collect();
        assert_eq!(sum_other_logins(&m, "a@x"), 4);
        assert_eq!(sum_other_logins(&m, "nobody"), 7);
        assert_eq!(sum_other_logins(&HashMap::new(), "a@x"), 0);
    }

    #[test]
    fn merge_orders_by_parsed_time_and_dedupes() {
        let mut v = vec![
            json!({"id": "a", "__src": "x", "receivedAt": "2024-05-01T10:00:00Z"}),
            // 11:30+02:00 is 09:30Z: older than "a" though its string sorts higher
            json!({"id": "b", "__src": "y", "receivedAt": "2024-05-01T11:30:00+02:00"}),
            json!({"id": "c", "__src": "y", "receivedAt": "2024-05-02T00:00:00Z"}),
            json!({"id": "a", "__src": "x", "receivedAt": "2024-05-01T10:00:00Z"}),
            json!({"id": "a", "__src": "y", "receivedAt": "2023-01-01T00:00:00Z"}),
        ];
        merge_sorted(&mut v);
        let ids: Vec<String> = v.iter().map(|m| format!("{}{}", m["__src"].as_str().unwrap(), m["id"].as_str().unwrap())).collect();
        assert_eq!(ids, ["yc", "xa", "yb", "ya"]);
    }

    #[test]
    fn row_ids_keep_sources_apart() {
        let own = row_id("me@x", None, "b");
        let grp = row_id("me@x", Some("g1"), "b");
        assert_ne!(own, grp);
        assert_eq!(parse_row(&own), Some(("me@x", None, "b")));
        assert_eq!(parse_row(&grp), Some(("me@x", Some("g1"), "b")));
        assert_eq!(real_id(&grp), "b");
        assert_eq!(real_id("plain"), "plain");
        assert_eq!(parse_row("plain"), None);
        assert_eq!(same_source(&grp, "c"), row_id("me@x", Some("g1"), "c"));
        assert_eq!(same_source("plain", "c"), "c");
        // the same id from two sources stays two rows
        let mut a = json!({"id": "b", "threadId": "t"});
        let mut g = json!({"id": "b", "threadId": "t"});
        tag_row(&mut a, "me@x", None, "me@x");
        tag_row(&mut g, "me@x", Some("g1"), "me@x#g1");
        assert_ne!(a["id"], g["id"]);
        assert_ne!(a["__tkey"], g["__tkey"]);
        assert_eq!(g["__id"], "b");
        assert_eq!(g["__jmap"], "g1");
    }

    #[test]
    fn dedupe_reads_each_account_once() {
        // (login, server, account, shared)
        let v = vec![
            ("b", "s1", "G", true),   // group via login b
            ("a", "s1", "A", false),  // a's own
            ("b", "s1", "B", false),  // b's own
            ("b", "s1", "A", true),   // a's account shared with b: a's own wins
            ("d", "s1", "A", false),  // second login for the same account
            ("a", "s1", "G", true),   // the same group via login a: dropped
            ("c", "s2", "G", true),   // same id on another server: kept
        ];
        let out = dedupe_by(v, |x| x.3, |x| (x.1, x.2));
        let got: Vec<(&str, &str)> = out.iter().map(|x| (x.0, x.2)).collect();
        assert_eq!(got, vec![("b", "G"), ("a", "A"), ("b", "B"), ("c", "G")]);
    }

    #[test]
    fn explicit_trash_scope_marks_only_unread_trash_ids() {
        for account in ["one", "two"] {
            let inbox = format!("{account}-inbox");
            let trash = format!("{account}-trash");
            let boxes = vec![json!({"id": inbox, "role": "inbox"}), json!({"id": trash, "role": "trash"})];
            let written = Arc::new(Mutex::new(Vec::new()));
            let writes = written.clone();
            let expected = format!("{account}-unread-trash");
            let c = Arc::new(Client::fake("https://fixture.test", account, &[], move |request| {
                let call = &request[0];
                let args = &call[1];
                assert_eq!(args["accountId"], account);
                match call[0].as_str().unwrap() {
                    "Email/query" => {
                        let filter = &args["filter"];
                        let ids: Vec<_> = [
                            (format!("{account}-unread-inbox"), &inbox, false),
                            (format!("{account}-unread-trash"), &trash, false),
                            (format!("{account}-read-trash"), &trash, true),
                        ].into_iter().filter(|(_, folder, seen)| {
                            crate::thread_rows::matches(filter, &json!({
                                "mailboxIds": {folder.as_str(): true}, "keywords": {"$seen": seen},
                            })) == Some(true)
                        }).map(|(id, _, _)| id).collect();
                        Ok(vec![json!(["Email/query", {"ids": ids, "total": ids.len()}, call[2]])])
                    }
                    "Email/set" => {
                        let updates = args["update"].as_object().unwrap();
                        writes.lock().unwrap().extend(updates.keys().cloned());
                        let updated: serde_json::Map<_, _> = updates.keys().map(|id| (id.clone(), Value::Null)).collect();
                        Ok(vec![json!(["Email/set", {"updated": updated}, call[2]])])
                    }
                    _ => panic!("unexpected call {call}"),
                }
            }));
            let src = Source { user: account.into(), account: account.into(), client: c.clone(), shared: false };
            let filter = source_filter(&src, &boxes, &Request { query: crate::gsearch::parse("in:trash"), ..Default::default() }, View::Inboxes).unwrap().unwrap();
            assert_eq!(mark_matching_read(&c, filter).unwrap(), (1, None));
            assert_eq!(*written.lock().unwrap(), vec![expected]);
            assert!(source_filter(&src, &boxes[..1], &Request { query: crate::gsearch::parse("in:trash"), ..Default::default() }, View::Inboxes).is_err());
        }
    }

    #[test]
    fn mark_read_pages_before_writing_and_reports_partial_refusals() {
        let queries = Arc::new(Mutex::new(Vec::new()));
        let calls = queries.clone();
        let c = Client::fake("https://fixture.test", "a", &[], move |request| {
            let call = &request[0];
            let args = &call[1];
            assert_eq!(args["accountId"], "a");
            if call[0] == "Email/query" {
                assert_eq!(args["filter"], json!({"operator": "AND", "conditions": [
                    {"inMailbox": "inbox"}, {"notKeyword": "$seen"},
                ]}));
                let pos = args["position"].as_u64().unwrap();
                calls.lock().unwrap().push(pos);
                let ids = if pos == 0 { json!(["first", "duplicate"]) } else { json!(["duplicate", "last"]) };
                Ok(vec![json!(["Email/query", {"ids": ids, "total": 4}, call[2]])])
            } else {
                assert_eq!(call[0], "Email/set");
                assert_eq!(*calls.lock().unwrap(), vec![0, 2]);
                assert_eq!(args["update"], json!({
                    "first": {"keywords/$seen": true}, "duplicate": {"keywords/$seen": true},
                    "last": {"keywords/$seen": true},
                }));
                Ok(vec![json!(["Email/set", {"updated": {"first": null, "duplicate": null},
                    "notUpdated": {"last": {"type": "forbidden"}}}, call[2]])])
            }
        });
        let (marked, warning) = mark_matching_read(&c, json!({"inMailbox": "inbox"})).unwrap();
        assert_eq!(marked, 2);
        assert!(warning.unwrap().contains("Could not mark 1 as read"));
    }

    #[test]
    fn positions_count_per_source() {
        let v = vec![json!({"__src": "a"}), json!({"__src": "b"}), json!({"__src": "a"}), json!({})];
        let p = positions(&v);
        assert_eq!(p.get("a"), Some(&2));
        assert_eq!(p.get("b"), Some(&1));
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn shared_accounts_from_session() {
        let s = json!({"accounts": {
            "own": {"isPersonal": true, "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}},
            "grp": {"isPersonal": false, "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}},
            "cal": {"isPersonal": false, "accountCapabilities": {"urn:ietf:params:jmap:calendars": {}}},
            "other": {"isPersonal": true, "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}}
        }});
        assert_eq!(shared_accounts(&s, "own"), vec!["grp".to_string()]);
        assert_eq!(source_key("u", Some("grp")), "u#grp");
        assert_eq!(source_key("u", None), "u");
    }

    #[test]
    fn all_mail_defaults_exclude_special_folders_for_any_source() {
        let boxes = vec![json!({"id": "in", "role": "inbox"}), json!({"id": "custom", "role": null}),
            json!({"id": "trash", "role": "trash"}), json!({"id": "junk", "role": "junk"}),
            json!({"id": "drafts", "role": "drafts"}), json!({"id": "sent", "role": "sent"})];
        assert_eq!(all_mail_scope(&boxes, None), Some(json!({"operator": "OR", "conditions": [
            {"inMailbox": "custom"}, {"inMailbox": "in"}]})));
        assert_eq!(all_mail_scope(&boxes, Some(vec![])), None);
        assert_eq!(all_mail_scope(&boxes, Some(vec!["sent".into()])), Some(json!({"operator": "OR", "conditions": [
            {"inMailbox": "sent"}]})));
    }

    #[test]
    fn match_by_role_then_name() {
        let l = vec![json!({"id": "1", "role": "inbox", "name": "Inbox"}), json!({"id": "2", "name": "Receipts"}), json!({"id": "3", "role": "archive", "name": "Old"})];
        assert_eq!(match_mailbox(&l, "archive", "Archive").as_deref(), Some("3"));
        assert_eq!(match_mailbox(&l, "", "receipts").as_deref(), Some("2"));
        assert_eq!(match_mailbox(&l, "junk", "Spam"), None);
        let a = moveto_action("", "Receipts");
        assert_eq!(a.strip_prefix("moveto:").unwrap().split_once('\u{1f}'), Some(("", "Receipts")));
    }
}
