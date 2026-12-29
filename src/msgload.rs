//! Loading a message for the reader (the reader's actions and banners are in reader.rs):
//! - the message on screen (header and body) stays until the next one is ready, then both
//!   change together; `opening_step` decides which rows of the previous message go at once;
//! - bodies and conversations come from an in-memory cache, and the neighbours in the list
//!   are prefetched (further ahead in the direction of travel), so moving through the list is
//!   instant;
//! - `header_of` works out what the reader's header shows for a loaded message.
use crate::*;
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

thread_local! {
    /// The list position of the last message prefetched around, and the way the user is going
    /// (backwards; one row at a time), for the prefetch direction.
    static TRAVEL: Cell<(Option<usize>, bool, bool)> = const { Cell::new((None, false, false)) };
}

/// The prefetches asked for: false while queued, true once the fetch has started. An open
/// waits only for one that has started; a queued one it takes off the queue and fetches itself.
static PREFETCHING: Mutex<Option<HashMap<(String, String), bool>>> = Mutex::new(None);

/// Messages a prefetch refused (large inline images, a winmail.dat), left to the open: not
/// asked for again until the body cache's generation changes (sign-out).
static REFUSED: Mutex<Option<(u64, HashSet<(String, String)>)>> = Mutex::new(None);

/// A prefetch skips (and does not cache) a message whose inline images add up to more.
const PREFETCH_INLINE_MAX: u64 = 4_000_000;

/// One message for the prefetch worker: the row's id, its client, its key, its conversation
/// (from the list), and the body cache's generation when it was asked for.
struct Job { rid: String, c: Arc<jmap::Client>, key: (String, String), tid: Option<String>, want_thread: bool, gen: u64 }

/// A prefetch worker and its queue, newest first, at most `PREFETCH_QUEUED_MAX`: stepping quickly
/// through the list asks the server for one message at a time, the ones near the row reached
/// first. The app has one ([`PREFETCHER`]); a test makes its own, with its own fetch.
struct Prefetcher {
    jobs: Mutex<VecDeque<Job>>,
    ready: std::sync::Condvar,
    worker: std::sync::Once,
    fetch: fn(&Job),
}

static PREFETCHER: Prefetcher = Prefetcher::new(prefetch_fetch);
const PREFETCH_QUEUED_MAX: usize = 8;

/// The reader's settings, read afresh by each stage that needs them: when a message is opened
/// (what shapes the fetch: threading, the read delay), when its body arrives (the page), and
/// when the page is ready (the banners: read receipts, invitations). Nothing is carried from one
/// stage to the next, so a setting changed while a message loads — "never send read receipts"
/// during a slow fetch — is honoured by the stage that follows. Still one snapshot per stage,
/// never one per field.
#[derive(Clone, Copy)]
pub(crate) struct Prefs(fn() -> settings::Snapshot);

impl Prefs {
    /// The app's saved settings.
    pub(crate) fn live() -> Self { Self(settings::snapshot) }

    /// A reader reading `read` instead of the app's settings (a test).
    #[cfg(test)]
    fn probe(read: fn() -> settings::Snapshot) -> Self { Self(read) }

    /// The settings as they are now.
    fn now(&self) -> settings::Snapshot { (self.0)() }
}

/// What opening a message does to the reader's rows now, when its body is not in the cache:
/// nothing on screen may act on, or show, the message it belonged to. A cached message replaces
/// every row at once, and an empty reader has nothing to keep.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Opening {
    /// The rows of the message on screen go now: the To line, the attachments, the thread strip,
    /// the spam verdict, the images bar, the scheduled bar and the banners.
    pub clear: bool,
    /// The row's header takes the selection now.
    pub header: bool,
    /// The old body stays (and fades) until the loading state, 150 ms in.
    pub fade: bool,
}

pub fn opening_step(empty: bool, loading: bool) -> Opening {
    // Rows may be left over from a message that is no longer the one on screen: an empty reader
    // has nothing to keep, and a reader already in the loading state — the fade of the message
    // before, or a page that took over 600 ms to lay out — can still show the rows of the message before
    // last (its To line, attachments and thread strip, or a "Load images" bar). Both go now;
    // only a message still fully on screen keeps its rows, until its body fades.
    if empty || loading { Opening { clear: true, header: true, fade: false } }
    else { Opening { clear: false, header: false, fade: true } }
}

/// The settings the ready stage decides the banners from (read receipts, invitations): read when
/// the page is ready, not when the message was opened, so a setting changed during a slow fetch
/// counts. It takes the handle, so no snapshot taken at the open can be passed here instead.
pub(crate) fn ready_prefs(p: &Prefs) -> settings::Snapshot { p.now() }

pub fn threading(p: &settings::Snapshot) -> bool { !settings::get_bool(p, "disableThreading", false) }

pub fn mark_delay(p: &settings::Snapshot) -> i64 { p.get("markAsReadDelay").and_then(|v| v.as_i64()).unwrap_or(0) }

fn prefetch_key(c: &jmap::Client, id: &str) -> (String, String) {
    (c.account_scope(), unified::real_id(id).into())
}

/// Whether a prefetch of `key` has started (is downloading).
fn prefetching(key: &(String, String)) -> bool {
    PREFETCHING.lock().unwrap().as_ref().is_some_and(|p| p.get(key) == Some(&true))
}

/// Queue a prefetch of `key`; false when one is already queued or under way.
fn queue(key: &(String, String)) -> bool {
    let mut g = PREFETCHING.lock().unwrap();
    let p = g.get_or_insert_with(Default::default);
    if p.contains_key(key) { return false; }
    p.insert(key.clone(), false);
    true
}

/// The prefetch worker reaches `key`: false when an open took it off the queue meanwhile.
fn start(key: &(String, String)) -> bool {
    PREFETCHING.lock().unwrap().as_mut().and_then(|p| p.get_mut(key)).map(|s| *s = true).is_some()
}

fn done(key: &(String, String)) {
    if let Some(p) = PREFETCHING.lock().unwrap().as_mut() { p.remove(key); }
}

/// Marks `key` done when dropped: a fetch that panics leaves no prefetch "under way" for an
/// open to wait on.
struct Done<'a>(&'a (String, String));

impl Drop for Done<'_> {
    fn drop(&mut self) { done(self.0); }
}

/// An open takes a still-queued prefetch of its message off the queue (it fetches it itself).
fn unqueue(key: &(String, String)) {
    let mut g = PREFETCHING.lock().unwrap();
    if let Some(p) = g.as_mut() { if p.get(key) == Some(&false) { p.remove(key); } }
}

fn refused(key: &(String, String), gen: u64) -> bool {
    REFUSED.lock().unwrap().as_ref().is_some_and(|(g, r)| *g == gen && r.contains(key))
}

fn refuse(key: (String, String), gen: u64) {
    let mut g = REFUSED.lock().unwrap();
    if g.as_ref().is_none_or(|(at, _)| *at != gen) { *g = Some((gen, HashSet::new())); }
    if let Some((_, r)) = g.as_mut() { r.insert(key); }
}

/// Whether a message was unread when it was opened, from the list's copy (the freshest) or
/// the cached one. Taken before the reader marks the row read locally, so that the server is
/// told too. None: not known yet (decided from the loaded message).
pub fn was_unseen(list_kw: Option<&Value>, cached_kw: Option<&Value>) -> Option<bool> {
    [list_kw, cached_kw].into_iter().flatten().find(|k| k.is_object()).map(|k| k["$seen"].as_bool() != Some(true))
}

/// Total size of the inline images a message's body refers to.
fn inline_bytes(m: &Value) -> u64 {
    m["attachments"].as_array().map(|a| a.iter()
        .filter(|a| a["cid"].is_string() && a["type"].as_str().is_some_and(|t| t.starts_with("image/")))
        .map(|a| a["size"].as_u64().unwrap_or(0)).sum()).unwrap_or(0)
}

/// Fetch what the reader shows for a listed message: the body (cid images inlined) and,
/// with threading on, its conversation. Both land in the cache (unless the account signed
/// out meanwhile). A prefetch leaves messages with large inline images to the open itself.
pub fn fetch(c: &jmap::Client, id: &str, shared: Option<&String>, want_thread: bool, prefetch: bool) -> Result<(Arc<Value>, Option<Arc<Vec<Value>>>), String> {
    fetch_in(c, id, shared, want_thread, prefetch, None)
}

/// [`fetch`], told the message's conversation from the list's copy (`tid`), so a conversation
/// already cached is not asked for again.
fn fetch_in(c: &jmap::Client, id: &str, shared: Option<&String>, want_thread: bool, prefetch: bool, tid: Option<&str>) -> Result<(Arc<Value>, Option<Arc<Vec<Value>>>), String> {
    let acct = c.account_scope();
    let gen = bodycache::generation();
    let key = prefetch_key(c, id);
    if prefetch && refused(&key, gen) { return Err("left to the open".into()); }
    let cached = bodycache::with(|b| b.get(&acct, id));
    let thread_cached = tid.is_some_and(|t| bodycache::with(|b| b.thread(&acct, t)).is_some());
    // a body not in the cache: its conversation is asked for at the same time (one round trip
    // where there were two in a row); a conversation found cached after all is not used
    let (m, early) = match cached {
        Some(m) => (m, None),
        None => std::thread::scope(|s| {
            let early = (want_thread && !thread_cached).then(|| s.spawn(|| c.thread_emails(unified::real_id(id))));
            let body = (|| {
                let mut m = c.email_body(unified::real_id(id))?;
                if prefetch && inline_bytes(&m) > PREFETCH_INLINE_MAX { refuse(key, gen); return Err("large inline images".to_string()); }
                // a winmail.dat costs a download and a parse: decoded when the message is opened
                if prefetch && crate::tnef::has_tnef(&m) { refuse(key, gen); return Err("winmail.dat".into()); }
                inline_cid_images(c, &mut m);
                crate::tnef::expand_message(c, &mut m);
                crate::smime::expand_message(c, &mut m);
                // the body is prepared (joined once, sanitised) here, off the UI thread, and cached
                // with it, so reopening the message skips the sanitisation
                let prepared = std::sync::Arc::new(crate::prepare_message_body(&m));
                Ok(bodycache::with(|b| {
                    let m = b.put_gen(gen, &acct, id, m);
                    b.put_prepared(&acct, id, prepared);
                    m
                }))
            })();
            let early = early.and_then(|h| h.join().ok()).and_then(Result::ok);
            body.map(|m| (m, early))
        })?,
    };
    if m["keywords"]["$draft"] == true { crate::assistant::draft_origins::warm(); }
    let thread = if want_thread {
        match m["threadId"].as_str().and_then(|t| bodycache::with(|b| b.thread(&acct, t))) {
            Some(t) => Some(t),
            None => early.or_else(|| c.thread_emails(unified::real_id(id)).ok()).map(|mut list| {
                list.sort_by_key(|x| x["receivedAt"].as_str().unwrap_or("").to_string());
                let tid = m["threadId"].as_str().unwrap_or("").to_string();
                bodycache::with(|b| b.put_thread_gen(gen, &acct, &tid, list))
            }),
        }
    } else { None };
    Ok((for_row(m, id, shared.map(String::as_str)), thread))
}

/// Row routing belongs to the view that opened the body, not to the cached server response.
fn for_row(mut m: Arc<Value>, id: &str, shared: Option<&str>) -> Arc<Value> {
    if let Some(account) = shared { Arc::make_mut(&mut m)["__jmap"] = json!(account); }
    if unified::parse_row(id).is_some() { Arc::make_mut(&mut m)["__rowId"] = json!(id); }
    m
}

/// Fetch a message the user opened (blocking: a worker thread). One already on its way
/// (prefetched) is waited for instead of asked for twice.
pub fn fetch_for_open(c: &jmap::Client, id: &str, want_thread: bool) -> Result<(Arc<Value>, Option<Arc<Vec<Value>>>), String> {
    fetch_for_open_in(c, id, want_thread, None)
}

/// [`fetch_for_open`], told the message's conversation from the list's copy (`tid`). A prefetch
/// still queued behind others is taken off the queue: the open does not wait for those.
pub fn fetch_for_open_in(c: &jmap::Client, id: &str, want_thread: bool, tid: Option<String>) -> Result<(Arc<Value>, Option<Arc<Vec<Value>>>), String> {
    let t0 = Instant::now();
    let key = prefetch_key(c, id);
    unqueue(&key);
    while prefetching(&key) && t0.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(8)); }
    fetch_in(c, id, mail::shared_account(id).as_ref(), want_thread, false, tid.as_deref())
}

/// An open of `id` from the cache alone (the UI thread, no request and no wait): the body, its
/// page prepared on the fetch thread, and with `want_thread` its conversation. None when any of
/// them is not cached (the open then goes through [`fetch_for_open_in`]).
pub fn cached_for_open(c: &jmap::Client, id: &str, want_thread: bool) -> Option<(Arc<Value>, Option<Arc<Vec<Value>>>, Arc<crate::Prepared>)> {
    let acct = c.account_scope();
    let (m, prepared) = bodycache::with(|b| Some((b.get(&acct, id)?, b.get_prepared(&acct, id)?)))?;
    let thread = if want_thread {
        Some(m["threadId"].as_str().and_then(|t| bodycache::with(|b| b.thread(&acct, t)))?)
    } else { None };
    if m["keywords"]["$draft"] == true { crate::assistant::draft_origins::warm(); }
    Some((for_row(m, id, mail::shared_account(id).as_deref()), thread, prepared))
}

/// The conversation of a listed message, from the list's copy (the UI thread).
pub fn list_thread(id: &str) -> Option<String> {
    mail::email(id).and_then(|m| m["threadId"].as_str().map(String::from))
}

/// The message for a reader that shows text only (U4b; the HTML view is U5): the cached copy, else
/// the body as the server has it. No inline images are fetched and no HTML is prepared, and
/// nothing half-made goes into the cache for the HTML view to find later (blocking: a worker).
pub fn fetch_plain(c: &jmap::Client, id: &str) -> Result<Arc<Value>, String> {
    let acct = c.account_scope();
    let shared = unified::parse_row(id).and_then(|(_, shared, _)| shared);
    if let Some(m) = bodycache::with(|b| b.get(&acct, id)) { return Ok(for_row(m, id, shared)); }
    c.email_body(unified::real_id(id)).map(|mut m| {
        // the text-only reader reads encrypted messages too: decrypt the body here,
        // the same graceful fallback (no key / not decryptable leaves the raw
        // "no text, smime.p7m attachment" state) as the HTML reader.
        crate::smime::expand_message(c, &mut m);
        for_row(Arc::new(m), id, shared)
    })
}

/// A row of the conversation strip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadMsg {
    pub id: String,
    pub sender: String,
    pub date: String,
    pub preview: String,
    pub current: bool,
    pub unread: bool,
}

/// An attachment chip of the reader: its name, size and index among the shown attachments.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Att {
    pub name: String,
    pub size: String,
    pub index: i32,
}

/// The conversation strip's rows for the open message.
pub fn thread_rows(id: &str, list: &[Value]) -> Vec<ThreadMsg> {
    list.iter().map(|m| ThreadMsg {
        id: unified::same_source(id, m["id"].as_str().unwrap_or("")),
        sender: mail::sender(m),
        date: mail::thread_when(&m["receivedAt"]),
        preview: mail::clean_preview(m["preview"].as_str().unwrap_or("")),
        current: m["id"] == unified::real_id(id),
        unread: m["keywords"]["$seen"].as_bool() != Some(true),
    }).collect()
}

/// Whether a message was unread when it was opened (see [`was_unseen`]): taken before the row is
/// marked read locally, so that the server is told too.
pub fn unseen_at_open(c: &jmap::Client, id: &str) -> Option<bool> {
    let cached = bodycache::with(|b| b.get(&c.account_scope(), id));
    was_unseen(mail::email(id).map(|m| m["keywords"].clone()).as_ref(), cached.as_ref().map(|m| &m["keywords"]))
}

/// The body the reader shows for a message: the copy the fetch thread prepared and cached with
/// it (the normal path: nothing is joined or sanitised on the UI thread), or one prepared here
/// for a message that reached the reader some other way. The flag says the work was done here.
fn body_for(cached: Option<Arc<crate::Prepared>>, m: &Value) -> (Arc<crate::Prepared>, bool) {
    match cached {
        Some(p) => (p, false),
        None => (Arc::new(crate::prepare_message_body(m)), true),
    }
}

/// Bulwark markAsReadDelay (ms): 0 = instantly, N = after N ms if still open, -1 = never. This
/// tells the server `$seen` (blocking: a worker thread).
pub fn mark_seen(c: &jmap::Client, id: &str) -> Result<(), String> {
    c.set_keyword(&[unified::real_id(id).to_string()], "$seen", true).map(|_| ())
}

/// What the reader's header shows for a loaded message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Header {
    pub from: String,
    pub email: String,
    /// "To  ·  Cc: ..." with the user's own addresses as "me".
    pub to: String,
    pub subject: String,
    pub date: String,
    pub flagged: bool,
    /// The attachments shown (inline images left out when the setting hides them).
    pub atts: Vec<Value>,
    pub att_rows: Vec<Att>,
    pub thread_id: Option<String>,
    pub thread: Vec<ThreadMsg>,
}

/// The header of message `m` (row `id`, read with `c`); `thread` is its conversation when
/// threading is on. The list's copy has the current keywords (a cached body may predate a flag).
pub fn header_of(c: &jmap::Client, id: &str, m: &Value, thread: Option<&[Value]>) -> Header {
    let live = mail::email(id);
    let kw = live.as_ref().map(|l| l["keywords"].clone()).filter(|k| !k.is_null()).unwrap_or_else(|| m["keywords"].clone());
    let from = mail::sender(m);
    let email = m["from"][0]["email"].as_str().unwrap_or("").to_string();
    let mut mine = my_addrs_cached();
    mine.extend(crate::other_addresses::for_login(c.login_key()));
    let names = |k: &str| m[k].as_array().map(|a| a.iter().map(|x| {
        let e = x["email"].as_str().unwrap_or("");
        if e.eq_ignore_ascii_case(&c.username) || mine.iter().any(|x| x.eq_ignore_ascii_case(e)) { "me".to_string() } else { x["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(e).to_string() }
    }).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let mut to = names("to");
    let cc = names("cc");
    if !cc.is_empty() { to = format!("{to}  ·  Cc: {cc}"); }
    let hide_inline = settings::bool_pref("hideInlineImageAttachments", true);
    let atts: Vec<Value> = crate::tnef::shown_attachments(m).as_array().cloned().unwrap_or_default().into_iter()
        .filter(|a| !(hide_inline && mail::is_inline_image(a)))
        .collect();
    let att_rows: Vec<Att> = atts.iter().enumerate().map(|(i, a)| Att {
        name: a["name"].as_str().unwrap_or("attachment").into(),
        size: human_size(a["size"].as_u64().unwrap_or(0)),
        index: i as i32,
    }).collect();
    let (thread_id, thread) = match thread {
        Some(t) => (m["threadId"].as_str().map(String::from), thread_rows(id, t)),
        None => (None, vec![]),
    };
    Header {
        from,
        email,
        to,
        subject: m["subject"].as_str().unwrap_or("(no subject)").to_string(),
        date: parse_time(&m["receivedAt"]).map(|t| crate::settings::long_stamp(&t)).unwrap_or_default(),
        flagged: kw["$flagged"].as_bool() == Some(true),
        atts,
        att_rows,
        thread_id,
        thread,
    }
}

/// The prepared body of a loaded message: the copy the fetch thread cached with it, or one
/// prepared here (see [`body_for`]).
pub fn prepared_body(c: &jmap::Client, id: &str, m: &Value) -> crate::Prepared {
    // Keep sanitisation on a miss outside the lock shared with fetch workers.
    let cached = bodycache::with(|b| b.get_prepared(&c.account_scope(), id));
    let (prepared, _) = body_for(cached, m);
    (*prepared).clone()
}

/// Pick only the neighbours we will warm. Borrow the rows so opening a message
/// does not copy an entire folder's ids on the UI thread.
pub(crate) fn prefetch_ids(list: &[mail::Mail], thread: &[ThreadMsg], id: &str) -> Vec<String> {
    let pos = list.iter().position(|r| r.id == id);
    let mut ids: Vec<String> = vec![];
    if let Some(i) = pos {
        let (last, was_back, was_moving) = TRAVEL.with(|t| t.get());
        // the same message again (opened, then shown): keep the direction it was reached in
        let (back, moving) = match last {
            Some(l) if l == i => (was_back, was_moving),
            Some(l) => (l > i, l.abs_diff(i) == 1),
            None => (false, false),
        };
        TRAVEL.with(|t| t.set((Some(i), back, moving)));
        let step = |k: usize| if back { i.checked_sub(k) } else { Some(i + k) };
        let behind = if back { Some(i + 1) } else { i.checked_sub(1) };
        let ahead = if moving { 3 } else { 2 };
        ids.extend((1..=ahead).filter_map(step).chain(behind)
            .filter_map(|j| list.get(j)).map(|r| r.id.clone()));
    }
    // and the messages next to it in its conversation
    if let Some(k) = thread.iter().position(|t| t.current) {
        ids.extend([k.wrapping_sub(1), k + 1].into_iter().filter_map(|k| thread.get(k)).map(|t| t.id.clone()));
    }
    ids.retain(|x| x != id);
    ids
}

/// A list was loaded: warm the cache with its first messages (`list`: the list's ids), so
/// opening the top one (the usual first click) needs no round trip either.
pub fn prefetch_top(list: &[String]) {
    fetch_ahead(list.iter().take(2).cloned().collect(), threading(&settings::snapshot()));
}

/// The pointer rests on a list row: its message is warmed too, so the click that likely follows
/// shows it at once.
pub fn prefetch_one(id: &str) {
    fetch_ahead(vec![id.to_string()], threading(&settings::snapshot()));
}

pub(crate) fn fetch_ahead(ids: Vec<String>, want_thread: bool) {
    let Some(st) = SHARED.with(|s| s.borrow().clone()) else { return };
    let mut jobs = vec![];
    for rid in ids {
        let Some(c) = client_for(&st, &rid) else { continue };
        if bodycache::with(|b| b.contains(&c.account_scope(), &rid)) { continue; }
        let key = prefetch_key(&c, &rid);
        let gen = bodycache::generation();
        // one already under way is not asked for again; one still queued moves to the front
        if refused(&key, gen) || prefetching(&key) { continue; }
        queue(&key);
        let tid = list_thread(&rid);
        jobs.push(Job { rid, c, key, tid, want_thread, gen });
    }
    PREFETCHER.enqueue(jobs);
}

impl Prefetcher {
    const fn new(fetch: fn(&Job)) -> Self {
        Self { jobs: Mutex::new(VecDeque::new()), ready: std::sync::Condvar::new(), worker: std::sync::Once::new(), fetch }
    }

    /// Puts `jobs` at the front of the queue, in their order (the first is the most wanted), and
    /// starts the worker the first time. What falls off the queue's end is taken off
    /// `PREFETCHING`, so it can be asked for again.
    fn enqueue(&'static self, jobs: Vec<Job>) {
        if jobs.is_empty() { return; }
        self.worker.call_once(|| {
            let _ = std::thread::Builder::new().name("mdmail-prefetch".into()).spawn(move || self.work());
        });
        let mut q = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        for job in jobs.into_iter().rev() {
            q.retain(|j| j.key != job.key);
            q.push_front(job);
        }
        while q.len() > PREFETCH_QUEUED_MAX {
            if let Some(j) = q.pop_back() { unqueue(&j.key); }
        }
        drop(q);
        self.ready.notify_one();
    }

    /// The worker: the queue's messages one at a time, for as long as the app runs.
    fn work(&self) {
        loop {
            let job = {
                let mut q = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(j) = q.pop_front() { break j; }
                    q = self.ready.wait(q).unwrap_or_else(|e| e.into_inner());
                }
            };
            // an open took it off the queue: it fetches the message itself
            if !start(&job.key) { continue; }
            // a fetch that panics ends that prefetch only (`Done` marks it done), not the worker
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _done = Done(&job.key);
                (self.fetch)(&job);
            }));
        }
    }
}

/// The app's prefetch: none for a job asked for before a sign-out (another account's message
/// is not cached).
fn prefetch_fetch(job: &Job) {
    if job.gen != bodycache::generation() { return; }
    let shared = mail::shared_account(&job.rid);
    let _ = fetch_in(&job.c, &job.rid, shared.as_ref(), job.want_thread, true, job.tid.as_deref());
}

thread_local! {
    /// The session state, for prefetching (set once at start).
    pub static SHARED: std::cell::RefCell<Option<Shared>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prefetch neither downloads a winmail.dat nor caches the message unexpanded; the open
    /// decodes it and keeps the server's attachment list.
    #[test]
    fn a_prefetch_leaves_winmail_dat_to_the_open() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let downloads = Arc::new(AtomicUsize::new(0));
        let seen = downloads.clone();
        let c = jmap::Client::fake("https://tnef-prefetch.test", "A1", &[], move |req| {
            let call = &req[0];
            if call[0] == "blob/download" { seen.fetch_add(1, Ordering::SeqCst); return Ok(vec![json!(["blob/download", {"text": "not tnef"}, "d"])]); }
            Ok(vec![json!(["Email/get", {"list": [{"id": "T1", "blobId": "BT", "threadId": "th", "textBody": [], "htmlBody": [], "bodyValues": {},
                "attachments": [{"name": "winmail.dat", "type": "application/ms-tnef", "blobId": "BW", "size": 9}]}]}, "g"])])
        });
        assert!(fetch(&c, "T1", None, false, true).is_err());
        assert_eq!(downloads.load(Ordering::SeqCst), 0);
        assert!(!bodycache::with(|b| b.contains(&c.account_scope(), "T1")), "nothing half-made is cached");
        let (m, _) = fetch(&c, "T1", None, false, false).unwrap();
        assert_eq!(downloads.load(Ordering::SeqCst), 1);
        assert_eq!(m["attachments"][0]["blobId"], "BW");
        bodycache::with(|b| b.remove(&c.account_scope(), "T1"));
    }

    #[test]
    fn bare_and_qualified_opens_share_one_fetch_but_keep_their_own_routing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let gets = Arc::new(AtomicUsize::new(0));
        let observed = gets.clone();
        let c = jmap::Client::fake("https://body-alias.test", "shared", &[], move |req| {
            observed.fetch_add(1, Ordering::Relaxed);
            assert_eq!(req[0][1]["ids"], json!(["T1"]));
            Ok(vec![json!(["Email/get", {"list":[{"id":"T1","subject":"cached body"}]}, "g"])])
        });
        let qualified = unified::row_id(c.login_key(), Some("shared"), "T1");
        let (bare, _) = fetch_for_open(&c, "T1", false).unwrap();
        let (routed, _) = fetch_for_open(&c, &qualified, false).unwrap();
        assert_eq!(prefetch_key(&c, "T1"), prefetch_key(&c, &qualified));
        assert_eq!(gets.load(Ordering::Relaxed), 1);
        assert!(bare.get("__rowId").is_none() && bare.get("__jmap").is_none());
        assert_eq!(routed["__rowId"], qualified);
        assert_eq!(routed["__jmap"], "shared");
        let (bare, _) = fetch_for_open(&c, "T1", false).unwrap();
        assert!(bare.get("__rowId").is_none() && bare.get("__jmap").is_none());
        bodycache::with(|b| b.remove(&c.account_scope(), "T1"));
    }

    #[test]
    fn the_messages_around_the_open_one_are_chosen_by_the_way_the_user_goes() {
        let list: Vec<_> = (0..10).map(|i| mail::Mail { id: format!("m{i}"), ..Default::default() }).collect();
        let ids = |v: Vec<String>| v.join(" ");
        // the first open: two ahead (down the list) and the one behind
        assert_eq!(ids(prefetch_ids(&list, &[], "m4")), "m5 m6 m3");
        // the same message again (opened, then landed): the same choice
        assert_eq!(ids(prefetch_ids(&list, &[], "m4")), "m5 m6 m3");
        // one row down: moving, so three ahead and one behind
        assert_eq!(ids(prefetch_ids(&list, &[], "m5")), "m6 m7 m8 m4");
        // one row up: the way back, three ahead upwards and the one below
        assert_eq!(ids(prefetch_ids(&list, &[], "m4")), "m3 m2 m1 m5");
        // a jump (not one row): two ahead in the jump's direction
        assert_eq!(ids(prefetch_ids(&list, &[], "m8")), "m9 m7");
        // at the top going up: nothing past the list's ends
        assert_eq!(ids(prefetch_ids(&list, &[], "m1")), "m0 m2");
        // the conversation's neighbours too, never the open message itself
        let thread = vec![
            ThreadMsg { id: "t1".into(), ..Default::default() },
            ThreadMsg { id: "m2".into(), current: true, ..Default::default() },
            ThreadMsg { id: "t3".into(), ..Default::default() },
        ];
        let got = prefetch_ids(&list, &thread, "m2");
        assert!(got.contains(&"t1".to_string()) && got.contains(&"t3".to_string()), "{got:?}");
        assert!(!got.contains(&"m2".to_string()));
        // a message not in the list (a search hit gone): only its conversation
        assert_eq!(ids(prefetch_ids(&list, &thread, "zz")), "t1 t3");
    }

    /// A body not in the cache asks for its conversation at the same time: both requests are in
    /// flight together (one round trip, not two in a row), and both land in the cache.
    #[test]
    fn an_open_asks_for_the_body_and_its_conversation_together() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Condvar;
        let both = Arc::new((Mutex::new(0usize), Condvar::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let (b, n) = (both.clone(), calls.clone());
        let c = jmap::Client::fake("https://body-thread-together.test", "A1", &[], move |req| {
            n.fetch_add(1, Ordering::SeqCst);
            // each request waits for the other one: in a row, this would never return
            let (lock, cv) = &*b;
            let mut k = lock.lock().unwrap();
            *k += 1;
            cv.notify_all();
            let (k, _) = cv.wait_timeout_while(k, Duration::from_secs(3), |k| *k < 2).unwrap();
            let met = *k >= 2;
            assert!(met, "the body and the conversation are asked for together");
            if req.as_array().map_or(0, Vec::len) == 3 {
                return Ok(vec![json!(["Email/get", {"list": [{"id": "B1", "threadId": "TH"}]}, "a"]),
                    json!(["Thread/get", {"list": [{"id": "TH", "emailIds": ["B0", "B1"]}]}, "b"]),
                    json!(["Email/get", {"list": [{"id": "B1", "receivedAt": "2026-01-02T00:00:00Z"}, {"id": "B0", "receivedAt": "2026-01-01T00:00:00Z"}]}, "c"])]);
            }
            Ok(vec![json!(["Email/get", {"list": [{"id": "B1", "threadId": "TH", "subject": "s", "textBody": [], "htmlBody": [], "bodyValues": {}}]}, "g"])])
        });
        let (m, thread) = fetch(&c, "B1", None, true, false).unwrap();
        assert_eq!(m["subject"], "s");
        let thread = thread.expect("the conversation");
        assert_eq!(thread.iter().map(|t| t["id"].as_str().unwrap()).collect::<Vec<_>>(), ["B0", "B1"], "in date order");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // opened again: both from the cache, no request
        let (_, again) = fetch(&c, "B1", None, true, false).unwrap();
        assert_eq!(again.map(|t| t.len()), Some(2));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        bodycache::with(|b| { b.remove(&c.account_scope(), "B1"); b.drop_thread(&c.account_scope(), "TH"); });
    }

    /// An open does not wait behind prefetches queued before its message (each a download): a
    /// still-queued prefetch of it is taken off the queue, and only one under way is waited for.
    #[test]
    fn an_open_waits_only_for_a_prefetch_under_way() {
        let c = jmap::Client::fake("https://queued-open.test", "A1", &[], |_| {
            Ok(vec![json!(["Email/get", {"list": [{"id": "Q3", "subject": "s", "textBody": [], "htmlBody": [], "bodyValues": {}}]}, "g"])])
        });
        let key = prefetch_key(&c, "Q3");
        assert!(queue(&key) && !queue(&key), "queued once");
        let t0 = Instant::now();
        fetch_for_open(&c, "Q3", false).unwrap();
        assert!(t0.elapsed() < Duration::from_secs(2), "the open did not wait for the queue");
        assert!(!start(&key), "the prefetch worker skips it: the open fetched it");
        // one under way is waited for (not asked for twice)
        assert!(queue(&key) && start(&key));
        let k = key.clone();
        let fin = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(150)); done(&k); });
        let t0 = Instant::now();
        fetch_for_open(&c, "Q3", false).unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(100));
        fin.join().unwrap();
        bodycache::with(|b| b.remove(&c.account_scope(), "Q3"));
    }

    fn job(c: &Arc<jmap::Client>, rid: &str) -> Job {
        let key = prefetch_key(c, rid);
        queue(&key);
        Job { rid: rid.into(), c: c.clone(), key, tid: None, want_thread: false, gen: bodycache::generation() }
    }

    /// A client no request reaches (the tests' prefetchers fetch nothing).
    fn quiet(base: &str) -> Arc<jmap::Client> { Arc::new(jmap::Client::fake(base, "A1", &[], |_| Err("no request".into()))) }

    /// A prefetcher of a test's own (its own queue and worker), with `fetch`.
    fn prefetcher(fetch: fn(&Job)) -> &'static Prefetcher { Box::leak(Box::new(Prefetcher::new(fetch))) }

    fn wait_until(what: impl Fn() -> bool) -> bool {
        let t0 = Instant::now();
        while !what() {
            if t0.elapsed() > Duration::from_secs(20) { return false; }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    /// Stepping quickly through the list: one prefetch at a time, however many batches are
    /// asked for, and the queue stays short; what fell off it can be asked for again.
    #[test]
    fn prefetches_run_one_at_a_time_from_a_bounded_queue() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NOW: AtomicUsize = AtomicUsize::new(0);
        static MOST: AtomicUsize = AtomicUsize::new(0);
        static FETCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        fn fetch(job: &Job) {
            let at = NOW.fetch_add(1, Ordering::SeqCst) + 1;
            MOST.fetch_max(at, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(15));
            NOW.fetch_sub(1, Ordering::SeqCst);
            FETCHED.lock().unwrap().push(job.rid.clone());
        }
        let p = prefetcher(fetch);
        let c = quiet("https://one-worker.test");
        let ids: Vec<String> = (0..60).map(|i| format!("W{i}")).collect();
        for batch in ids.chunks(3) {
            p.enqueue(batch.iter().map(|id| job(&c, id)).collect());
            assert!(p.jobs.lock().unwrap().len() <= PREFETCH_QUEUED_MAX);
        }
        let keys: Vec<_> = ids.iter().map(|id| prefetch_key(&c, id)).collect();
        let free = |k: &(String, String)| PREFETCHING.lock().unwrap().as_ref().is_none_or(|p| !p.contains_key(k));
        assert!(wait_until(|| keys.iter().all(free)), "every prefetch done or dropped");
        assert_eq!(MOST.load(Ordering::SeqCst), 1, "never two prefetches at once");
        let got = FETCHED.lock().unwrap().clone();
        assert!(got.len() >= PREFETCH_QUEUED_MAX && got.len() < ids.len(), "the newest were fetched, the oldest dropped: {got:?}");
        // the newest batch was fetched; one dropped from the queue can be asked for again
        assert!(got.iter().any(|id| id == "W59"), "{got:?}");
        let dropped = ids.iter().find(|id| !got.contains(id)).expect("one was dropped");
        assert!(queue(&prefetch_key(&c, dropped)));
        done(&prefetch_key(&c, dropped));
    }

    /// A prefetch whose fetch panics leaves no prefetch "under way" (an open would wait 5 s for
    /// it), and the worker goes on with the next.
    #[test]
    fn a_panicking_prefetch_is_not_left_under_way() {
        static FETCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        fn fetch(job: &Job) {
            if job.rid == "P1" { panic!("a fetch that panics"); }
            FETCHED.lock().unwrap().push(job.rid.clone());
        }
        let p = prefetcher(fetch);
        let c = quiet("https://panicking-prefetch.test");
        let key = prefetch_key(&c, "P1");
        p.enqueue(vec![job(&c, "P1")]);
        let free = |k: &(String, String)| PREFETCHING.lock().unwrap().as_ref().is_none_or(|p| !p.contains_key(k));
        assert!(wait_until(|| free(&key)), "the panicked prefetch is not under way");
        assert!(!prefetching(&key));
        p.enqueue(vec![job(&c, "P2")]);
        assert!(wait_until(|| FETCHED.lock().unwrap().iter().any(|id| id == "P2")), "the worker goes on");
        assert!(wait_until(|| free(&prefetch_key(&c, "P2"))));
    }

    /// A message a prefetch refused (here a winmail.dat) is not asked for again by the next
    /// prefetch; the open still fetches it.
    #[test]
    fn a_refused_prefetch_is_not_asked_for_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let gets = Arc::new(AtomicUsize::new(0));
        let n = gets.clone();
        let c = jmap::Client::fake("https://refused-prefetch.test", "A1", &[], move |req| {
            if req[0][0] == "blob/download" { return Ok(vec![json!(["blob/download", {"text": "not tnef"}, "d"])]); }
            n.fetch_add(1, Ordering::SeqCst);
            Ok(vec![json!(["Email/get", {"list": [{"id": "R1", "blobId": "BR", "threadId": "th", "textBody": [], "htmlBody": [], "bodyValues": {},
                "attachments": [{"name": "winmail.dat", "type": "application/ms-tnef", "blobId": "BW", "size": 9}]}]}, "g"])])
        });
        assert!(fetch(&c, "R1", None, false, true).is_err());
        assert_eq!(gets.load(Ordering::SeqCst), 1);
        assert!(fetch(&c, "R1", None, false, true).is_err());
        assert_eq!(gets.load(Ordering::SeqCst), 1, "not asked for again");
        let key = prefetch_key(&c, "R1");
        assert!(!refused(&key, bodycache::generation() + 1), "forgotten with the cache's generation");
        fetch(&c, "R1", None, false, false).unwrap();
        bodycache::with(|b| b.remove(&c.account_scope(), "R1"));
    }

    /// A body whose conversation (known from the list) is cached asks for the body only.
    #[test]
    fn a_cached_conversation_is_not_asked_for_with_the_body() {
        let c = jmap::Client::fake("https://thread-cached.test", "A1", &[], |req| {
            assert_eq!(req.as_array().map_or(0, Vec::len), 1, "the body only");
            Ok(vec![json!(["Email/get", {"list": [{"id": "C1", "threadId": "TC", "subject": "s", "textBody": [], "htmlBody": [], "bodyValues": {}}]}, "g"])])
        });
        let acct = c.account_scope();
        bodycache::with(|b| b.put_thread(&acct, "TC", vec![json!({"id": "C0"}), json!({"id": "C1"})]));
        let (_, thread) = fetch_in(&c, "C1", None, true, false, Some("TC")).unwrap();
        assert_eq!(thread.map(|t| t.len()), Some(2));
        bodycache::with(|b| { b.remove(&acct, "C1"); b.drop_thread(&acct, "TC"); });
    }

    /// An open from the cache alone needs the body, its prepared page and (with threading) its
    /// conversation all cached; it asks the server for nothing.
    #[test]
    fn an_open_from_the_cache_alone() {
        let c = jmap::Client::fake("https://cached-open.test", "A1", &[], |_| panic!("no request from the cache"));
        let acct = c.account_scope();
        assert!(cached_for_open(&c, "K1", false).is_none(), "nothing cached");
        bodycache::with(|b| { b.put(&acct, "K1", json!({"id": "K1", "threadId": "TK", "subject": "s"})); });
        assert!(cached_for_open(&c, "K1", false).is_none(), "no prepared page: the fetch thread prepares it");
        let prepared = Arc::new(crate::Prepared { html: Some("<p>k</p>".into()), text: "k".into(), remote: false, sanitized: "<p>k</p>".into() });
        bodycache::with(|b| b.put_prepared(&acct, "K1", prepared.clone()));
        let (m, thread, p) = cached_for_open(&c, "K1", false).expect("all cached");
        assert_eq!(m["subject"], "s");
        assert!(thread.is_none() && Arc::ptr_eq(&p, &prepared));
        assert!(cached_for_open(&c, "K1", true).is_none(), "its conversation is not cached");
        bodycache::with(|b| { b.put_thread(&acct, "TK", vec![json!({"id": "K1"})]); });
        assert_eq!(cached_for_open(&c, "K1", true).and_then(|(_, t, _)| t).map(|t| t.len()), Some(1));
        // the row's own routing, as an open through the fetch has it
        let qualified = unified::row_id(c.login_key(), Some("shared"), "K1");
        assert_eq!(cached_for_open(&c, &qualified, false).unwrap().0["__rowId"], qualified);
        bodycache::with(|b| { b.remove(&acct, "K1"); b.drop_thread(&acct, "TK"); });
        assert!(cached_for_open(&c, "K1", false).is_none(), "gone with the cache");
    }

    #[test]
    fn unread_state_comes_from_the_list_first() {
        let unread = json!({});
        let read = json!({"$seen": true});
        assert_eq!(was_unseen(Some(&unread), Some(&read)), Some(true), "the list's copy wins");
        assert_eq!(was_unseen(Some(&read), Some(&unread)), Some(false));
        assert_eq!(was_unseen(None, Some(&unread)), Some(true), "a sibling not in the list: the cached copy");
        assert_eq!(was_unseen(Some(&Value::Null), Some(&read)), Some(false));
        assert_eq!(was_unseen(None, None), None);
    }

    #[test]
    fn inline_image_size() {
        let m = json!({"attachments": [
            {"cid": "<a>", "type": "image/png", "size": 3_000_000},
            {"cid": "<b>", "type": "image/jpeg", "size": 2_000_000},
            {"type": "application/pdf", "size": 9_000_000}
        ]});
        assert_eq!(inline_bytes(&m), 5_000_000);
    }

    #[test]
    fn the_rows_of_the_previous_message_go_before_the_next_one_is_shown() {
        // an empty reader: nothing of the last message may stay
        assert_eq!(opening_step(true, false), Opening { clear: true, header: true, fade: false });
        // a message still on screen: its rows stay as they are (they go with the body, which
        // fades) and only the row's header follows the selection
        assert_eq!(opening_step(false, false), Opening { clear: false, header: false, fade: true });
        // the loading state is not only the fade: a page that took over 600 ms to lay out sets
        // it too (mailview::slow), before the next message's header runs. The rows on screen then
        // belong to the message before last — its To line, attachments, thread strip, or a
        // "Load images" bar — and must go at once, under the new header
        let slow = opening_step(false, true);
        assert!(slow.clear, "a slow page's rows go at once, not 150 ms later");
        assert!(slow.header && !slow.fade);
        // an empty reader has nothing to fade, whatever the state says
        assert_eq!(opening_step(true, true), slow);
    }

    #[test]
    fn each_stage_reads_the_settings_again() {
        thread_local! {
            static SAVED: std::cell::RefCell<Value> = std::cell::RefCell::new(json!({}));
            static READS: Cell<u32> = const { Cell::new(0) };
        }
        fn read() -> settings::Snapshot {
            READS.with(|c| c.set(c.get() + 1));
            SAVED.with(|v| Arc::new(v.borrow().as_object().cloned().unwrap_or_default()))
        }
        let p = Prefs::probe(read);
        let set = |v: Value| SAVED.with(|s| *s.borrow_mut() = v);
        let reads = || READS.with(|c| c.get());
        set(json!({"readReceiptResponse": "always"}));
        // opening the message: one read, which shapes the fetch
        let opened = p.now();
        assert_eq!(settings::get_str(&opened, "readReceiptResponse", "ask"), "always");
        assert_eq!(reads(), 1);
        // "always send read receipts" turned off while a slow message loads
        set(json!({"readReceiptResponse": "never"}));
        // the page takes its own read when the body arrives
        assert_eq!(settings::get_str(&p.now(), "readReceiptResponse", "ask"), "never");
        assert_eq!(reads(), 2);
        // and the banners theirs when the page is ready (reader::loaded's readReceiptResponse and
        // calendarInvitationParsingEnabled): a copy carried from the open would still say
        // "always" and send the receipt
        assert_eq!(settings::get_str(&ready_prefs(&p), "readReceiptResponse", "ask"), "never");
        assert_eq!(reads(), 3, "no snapshot is kept between stages");
        // and it reads again the next time round: a copy kept from the first ready stage would
        // still say "never" and hold back a receipt the user turned back on
        set(json!({"readReceiptResponse": "always"}));
        assert_eq!(settings::get_str(&ready_prefs(&p), "readReceiptResponse", "ask"), "always");
        assert_eq!(reads(), 4);
        assert_eq!(settings::get_str(&opened, "readReceiptResponse", "ask"), "always", "the open's copy is unchanged");
    }

    #[test]
    fn the_reader_shows_the_prepared_body_without_preparing_it_again() {
        // the fetch thread prepares and caches the body; the reader (on the UI thread) must take
        // that copy, not join and sanitise the parts again
        let m = json!({"htmlBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": "<p>hi</p>"}}});
        let mut cache = bodycache::BodyCache::default();
        cache.put("a", "1", m.clone());
        let cached = Arc::new(crate::Prepared { html: Some("<p>hi</p>".into()), text: "hi".into(), remote: false, sanitized: "<p>prepared on the fetch thread</p>".into() });
        cache.put_prepared("a", "1", cached.clone());
        let (prepared, prepared_here) = body_for(cache.get_prepared("a", "1"), &m);
        assert!(!prepared_here, "nothing is prepared on the reader's thread");
        assert!(Arc::ptr_eq(&prepared, &cached), "the very copy the fetch thread made is used");
        assert_eq!(prepared.sanitized.as_ref(), "<p>prepared on the fetch thread</p>");
        // a message the cache does not hold (it reached the reader another way) is prepared here
        let (fresh, prepared_here) = body_for(cache.get_prepared("a", "2"), &m);
        assert!(prepared_here);
        assert_eq!(fresh.sanitized.as_ref(), mailview::sanitize_mail_html_opts("<p>hi</p>", false));
    }
}
