//! Sender pictures (Bulwark components/ui/avatar.tsx, app/api/favicon, app/api/bimi):
//! a contact photo, BIMI logo, Gravatar photo, or company favicon, falling back to initials.
//! Web sources are off by default: "Sender pictures from the web" (`senderFavicons`:
//! favicons and BIMI logos; Bulwark has it on, mdmail asks first) and "Gravatar photos"
//! (`gravatarAvatars`; a plugin in Bulwark, built in here). In Junk no pictures are shown unless
//! `showAvatarsInJunk` (a logo lends a phishing mail credibility).
//!
//! The profile's `avatars/` cache keeps photos and favicons for two weeks, BIMI for up to
//! one day and definitive misses for one day. Transient failures are retried after a short delay.
use sha2::{Digest, Sha256};
use crate::ui_types::Raster;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
mod disk;

const POSITIVE_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
const NEGATIVE_TTL: Duration = Duration::from_secs(24 * 3600);
const RETRY_TTL: Duration = Duration::from_secs(10 * 60);
const BIMI_TTL: Duration = Duration::from_secs(24 * 3600);
/// Pictures nobody looked at for 60 days are swept from disk.
const IDLE_TTL: Duration = Duration::from_secs(60 * 24 * 3600);
/// Refresh a file's last-used timestamp at most once a day.
const TOUCH_INTERVAL: Duration = Duration::from_secs(24 * 3600);
/// Debounce rewriting `sources.json` while a list scrolls or loads pictures.
const SOURCES_SAVE_INTERVAL: Duration = Duration::from_secs(3);
/// Time budget for reading cached pictures from disk before the first list draws.
const WARM_BUDGET: Duration = Duration::from_millis(12);
/// Icons are a few KB; a larger answer is not one (Bulwark MAX_ICON_BYTES).
const MAX_BYTES: usize = 256 * 1024;
const EDGE: u32 = 64;
const WORKERS: usize = 4;
const MAX_PENDING: usize = 64;
const MAX_SLOTS: usize = 512;

/// Which pictures may be fetched (read once per list build).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Prefs { pub favicons: bool, pub gravatar: bool, pub in_junk: bool }

impl Prefs {
    /// `safe`: the last start crashed, so nothing is fetched from the web this run.
    fn from_settings(p: &serde_json::Map<String, Value>, safe: bool) -> Prefs {
        let flag = |key| crate::settings::get_bool(p, key, false);
        Prefs { favicons: !safe && flag("senderFavicons"), gravatar: !safe && flag("gravatarAvatars"), in_junk: flag("showAvatarsInJunk") }
    }
    pub fn any(&self) -> bool { self.favicons || self.gravatar }
}

/// Settings shared by the list and reader. A one-time "Show images" grant applies to the
/// message body only.
#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    prefs: Prefs,
    policy: crate::trust::ContentPolicy,
    trusted: Vec<String>,
}

type AccessMemo = Option<(crate::settings::Snapshot, u64, bool, Arc<Access>)>;

impl Access {
    pub fn read() -> Arc<Self> {
        static CACHE: Mutex<AccessMemo> = Mutex::new(None);
        let prefs = crate::settings::snapshot();
        let revision = crate::trustbook::view_revision();
        let safe = crate::crashguard::safe_mode();
        Self::memo(&mut CACHE.lock().unwrap_or_else(|e| e.into_inner()), prefs, revision, safe)
    }

    fn memo(cache: &mut AccessMemo, prefs: crate::settings::Snapshot, revision: u64, safe: bool) -> Arc<Self> {
        if let Some((old, rev, was_safe, access)) = cache.as_ref() {
            if Arc::ptr_eq(old, &prefs) && *rev == revision && *was_safe == safe { return access.clone(); }
        }
        let flags = Prefs::from_settings(&prefs, safe);
        let policy = crate::trust::policy(&prefs);
        let access = Arc::new(Self {
            prefs: flags,
            policy,
            trusted: if flags.any() && policy != crate::trust::ContentPolicy::Allow { crate::trustbook::view_list(&prefs) } else { vec![] },
        });
        *cache = Some((prefs, revision, safe, access.clone()));
        access
    }

    pub fn update(self: &Arc<Self>) {
        let changed = LAST_ACCESS.with(|p| p.replace(Some(self.clone())).as_ref()
            .is_some_and(|p| !Arc::ptr_eq(p, self) && p != self));
        if changed { forget_slots(); }
    }

    fn web(&self, email: &str) -> bool {
        self.prefs.any() && crate::trust::loads_on_open(self.policy, crate::trust::is_trusted(&self.trusted, email))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    pub id: String,
    pub email: String,
    pub brand: Option<String>,
    pub failed_dmarc: bool,
    pub pass_hint: bool,
    pub fail_hint: bool,
    pub junk: bool,
}

#[derive(Clone)]
pub struct Pic {
    pub image: Raster,
    pub logo: bool,
    pub brand_tip: Option<String>,
}

enum Slot {
    Pending,
    Answer { pic: Option<Pic>, fresh_until: Instant, hard_end: Option<SystemTime>, renewing: bool },
    Trace(Option<crate::auth::SenderAuth>, Instant),
}

#[derive(Clone)]
pub struct ContactPhoto {
    key: String,
    media: Arc<Value>,
}

impl ContactPhoto {
    pub fn new(scope: &str, media: &Value) -> Self {
        let mut hash = Sha256::new();
        hash.update(scope);
        hash.update([0]);
        // A blob id is immutable on its account; an inline photo's own data versions it.
        hash.update(media["uri"].as_str().filter(|uri| crate::vcard::parse_data_uri(uri).is_some())
            .or(media["blobId"].as_str()).unwrap_or(""));
        Self { key: format!("contact:{}", crate::hex_lower(hash.finalize())), media: Arc::new(media.clone()) }
    }

    pub(crate) fn bytes(&self, client: Option<&crate::jmap::Client>) -> Option<Vec<u8>> {
        crate::contacts_x::photo_media_bytes(client, &self.media)
    }
}

enum Source {
    Contact { photo: ContactPhoto, client: Option<Arc<crate::jmap::Client>>, renew: bool },
    Web { demo: bool, access: Arc<Access>, renew: bool },
    Trace { client: Arc<crate::jmap::Client>, account: String, id: String },
    LoadSources { scope: String },
    SaveSources { scope: String, entries: HashMap<String, (String, i64)> },
}

struct Job { key: String, generation: u64, source: Source }
enum FetchAnswer {
    Fresh { pic: Option<Pic>, ttl: Duration, hard_end: Option<SystemTime> },
    Stale { pic: Pic, hard_end: Option<SystemTime> },
    KeepOld { retry: Duration },
}
enum WorkAnswer {
    Image(FetchAnswer),
    Trace(Option<crate::auth::SenderAuth>),
    Sources(String, HashMap<String, (String, i64)>),
}

#[derive(Default)]
struct ScopeSources {
    entries: HashMap<String, (String, i64)>,
    loaded: bool,
    loading: bool,
    dirty: bool,
    dirty_since: Option<Instant>,
    last_save: Option<Instant>,
}

#[derive(Clone, Copy)]
pub enum Surface { List, Reader }

thread_local! {
    static SLOTS: RefCell<HashMap<String, Slot>> = RefCell::new(HashMap::new());
    static SOURCES: RefCell<HashMap<String, ScopeSources>> = RefCell::new(HashMap::new());
    static LAST_ACCESS: RefCell<Option<Arc<Access>>> = const { RefCell::new(None) };
    static VISIBLE: RefCell<[HashSet<String>; 2]> = RefCell::new([HashSet::new(), HashSet::new()]);
    static PAINTING: std::cell::Cell<Option<Surface>> = const { std::cell::Cell::new(None) };
}
/// The fetch queue (key, generation) and how many workers run, under one lock so a worker
/// that finds the queue empty and stops can never miss a key pushed in the same moment.
static WORK: Mutex<(VecDeque<Job>, usize)> = Mutex::new((VecDeque::new(), 0));
/// Answers the workers fetched, waiting for the UI thread to take them ([`take_arrived`]).
static ARRIVED: Mutex<Vec<(String, u64, WorkAnswer)>> = Mutex::new(Vec::new());
/// Bumped by "Refresh sender icons": answers of an older generation are dropped.
static GEN: AtomicU64 = AtomicU64::new(0);

/// The queue lock; a poisoned lock is still a usable queue.
fn work() -> std::sync::MutexGuard<'static, (VecDeque<Job>, usize)> {
    WORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Mail providers whose favicon is the provider's logo, not the sender's (Bulwark PERSONAL_DOMAINS).
const PERSONAL_DOMAINS: &[&str] = &[
    "gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "msn.com", "yahoo.com", "yahoo.fr",
    "yahoo.co.uk", "yahoo.co.jp", "aol.com", "icloud.com", "me.com", "mac.com", "mail.com", "proton.me",
    "protonmail.com", "pm.me", "tutanota.com", "tuta.com", "zoho.com", "yandex.com", "yandex.ru", "gmx.com",
    "gmx.net", "fastmail.com", "hey.com", "posteo.de", "mailbox.org", "example.com", "example.org",
];

/// The registered domain, keeping bare suffixes and single-label names whole.
pub fn root_domain(domain: &str) -> String {
    let d = domain.trim().trim_end_matches('.').to_lowercase();
    psl::domain_str(&d).unwrap_or(&d).to_owned()
}

/// A domain an icon may be asked for (Bulwark's favicon route isValidDomain: no SSRF to local names).
pub fn valid_domain(d: &str) -> bool {
    let d = d.to_lowercase();
    let label_ok = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    d.len() <= 253 && d.contains('.') && d.split('.').all(label_ok)
        && d != "localhost" && !d.ends_with(".local") && !d.ends_with(".internal") && !d.ends_with(".arpa")
}

/// Gravatar's address hash (SHA-256 of the trimmed, lowercased address).
pub fn gravatar_hash(email: &str) -> String {
    Sha256::digest(email.trim().to_lowercase().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

thread_local! {
    /// [`gravatar_hash`] by normalised address, so a list rebuild re-hashes each sender only once.
    static HASHES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// The most addresses the memo keeps: one list rebuild hashes each of its senders once, so this is
/// far more than one list needs. Past it the memo starts over rather than growing for the session.
const HASH_CACHE_MAX: usize = 1024;

/// [`gravatar_hash`], memoised by the normalised address for the session (bounded, see
/// [`HASH_CACHE_MAX`]).
pub fn gravatar_hash_cached(email: &str) -> String {
    let norm = email.trim().to_lowercase();
    HASHES.with(|h| {
        let mut h = h.borrow_mut();
        // the borrow of `get` must end before the map is cleared (as in `look`)
        let known = h.get(&norm).cloned();
        match known {
            Some(v) => v,
            None => {
                if h.len() >= HASH_CACHE_MAX { h.clear(); }
                let v = gravatar_hash(&norm);
                h.insert(norm, v.clone());
                v
            }
        }
    })
}

/// Forget the memoised hashes: they are the previous account's senders.
fn forget_hashes() { HASHES.with(|h| h.borrow_mut().clear()); }

/// Tests: how many addresses the memo holds.
#[cfg(test)]
pub(crate) fn hash_cache_len() -> usize { HASHES.with(|h| h.borrow().len()) }

/// The cache keys to try for a sender, best first (Bulwark: BIMI logo > Gravatar >
/// company favicon). `brand` is the From domain of a message that passed DMARC.
pub fn candidates(email: &str, brand: Option<&str>, p: &Prefs) -> Vec<String> {
    let Some(domain) = crate::bimi::normalize_domain(&crate::trust::domain_of(email)) else { return vec![] };
    if !crate::trust::is_address(email) { return vec![]; }
    let mut v = vec![];
    if p.favicons && brand.is_some_and(|b| b.eq_ignore_ascii_case(&domain)) { v.push(format!("bimi:{domain}")); }
    if p.gravatar { v.push(format!("grav:{}", gravatar_hash_cached(email))); }
    let root = root_domain(&domain);
    if p.favicons && !PERSONAL_DOMAINS.contains(&root.as_str()) { v.push(format!("fav:{root}")); }
    v
}

fn resolve_sender_scope<'a>(
    sender: &'a Sender, active: Option<&Arc<crate::jmap::Client>>, scope: &str,
) -> Option<(Option<Arc<crate::jmap::Client>>, String, bool, Option<&'a str>)> {
    let source = crate::unified::parse_row(&sender.id);
    let owner = match source {
        Some((user, _, _)) => crate::unified::cached_client(user),
        None => active.cloned(),
    };
    let scope = match (source, owner.as_ref()) {
        (Some(_), None) => return None,
        (Some(_), Some(c)) => account_scope(&c.state_key()),
        (None, _) => scope.to_owned(),
    };
    // A secondary login's rows don't borrow photos from the active login's book.
    let own_book = source.is_none() || active.zip(owner.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b));
    Some((owner, scope, own_book, source.and_then(|(_, a, _)| a)))
}

fn kind_of(key: &str) -> &str { key.split_once(':').map_or(key, |(k, _)| k) }

fn now_unix_secs(now: SystemTime) -> i64 {
    now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn remembered_source(scope: &str, email: &str) -> Option<String> {
    let h = gravatar_hash_cached(email);
    SOURCES.with(|m| m.borrow().get(scope).and_then(|s| s.entries.get(&h)).map(|(src, _)| src.clone()))
}

fn remember_source(scope: &str, email: &str, src: &str, now_s: i64) {
    if !disk::valid_source(src) { return; }
    let h = gravatar_hash_cached(email);
    SOURCES.with(|m| {
        let mut m = m.borrow_mut();
        let state = m.entry(scope.to_owned()).or_default();
        if let Some((old, ts)) = state.entries.get(&h) {
            if old == src && now_s.saturating_sub(*ts) < TOUCH_INTERVAL.as_secs() as i64 { return; }
        }
        state.entries.insert(h, (src.to_owned(), now_s));
        if !state.dirty { state.dirty_since = Some(Instant::now()); }
        state.dirty = true;
    });
}

fn forget_remembered_source(scope: &str, email: &str) {
    let h = gravatar_hash_cached(email);
    SOURCES.with(|m| {
        if let Some(state) = m.borrow_mut().get_mut(scope) {
            if state.entries.remove(&h).is_some() {
                if !state.dirty { state.dirty_since = Some(Instant::now()); }
                state.dirty = true;
            }
        }
    });
}

fn is_meta_source(source: &Source) -> bool {
    matches!(source, Source::LoadSources { .. } | Source::SaveSources { .. })
}

fn should_save_sources(state: &ScopeSources, now: Instant, busy: bool) -> bool {
    if !state.loaded || !state.dirty { return false; }
    if state.last_save.is_some_and(|at| now.saturating_duration_since(at) < SOURCES_SAVE_INTERVAL) {
        return false;
    }
    !busy || state.dirty_since.is_some_and(|at| now.saturating_duration_since(at) >= SOURCES_SAVE_INTERVAL)
}

fn plan_source_sync(scope: &str, now: Instant, allow_save: bool, busy: bool) -> Option<Source> {
    if scope.is_empty() { return None; }
    SOURCES.with(|m| {
        let mut m = m.borrow_mut();
        let state = m.entry(scope.to_owned()).or_default();
        if !state.loaded && !state.loading {
            state.loading = true;
            return Some(Source::LoadSources { scope: scope.to_owned() });
        }
        // Only write once the disk file has been merged, debounced so scrolling does not rewrite it per row.
        if allow_save && should_save_sources(state, now, busy) {
            state.dirty = false;
            state.dirty_since = None;
            state.last_save = Some(now);
            return Some(Source::SaveSources { scope: scope.to_owned(), entries: state.entries.clone() });
        }
        None
    })
}

fn work_has_picture_jobs() -> bool {
    work().0.iter().any(|j| !is_meta_source(&j.source))
}

fn sync_sources(scope: &str) {
    if scope.is_empty() { return; }
    let allow_save = PAINTING.with(|p| p.get().is_none());
    let need_save = allow_save && SOURCES.with(|m| m.borrow().get(scope).is_some_and(|s| s.loaded && s.dirty));
    let busy = need_save && work_has_picture_jobs();
    if let Some(source) = plan_source_sync(scope, Instant::now(), allow_save, busy) {
        enqueue_meta(scope, source);
    }
}

fn final_save_due(state: &ScopeSources) -> bool {
    // A queued snapshot may still be waiting for a worker even after dirty was cleared.
    state.dirty || state.last_save.is_some()
}

pub(crate) fn flush_on_exit() {
    save_before_exit(&crate::account_data_dir().join("avatars"));
}

fn save_before_exit(root: &Path) {
    let sources = SOURCES.with(|m| std::mem::take(&mut *m.borrow_mut()));
    if !sources.values().any(final_save_due) { return; }
    // A worker must not overwrite the final snapshot with an older one. The
    // disk writer serializes commits and checks this generation under its lock.
    let generation = GEN.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
    let now = SystemTime::now();
    for (scope, mut state) in sources {
        if !final_save_due(&state) { continue; }
        if !state.loaded {
            for (k, v) in disk::load_sources(root, &scope, now) {
                state.entries.entry(k).or_insert(v);
            }
        }
        disk::save_sources(root, &scope, generation, &state.entries, now);
    }
}

fn flush_dirty_sources(now: Instant) {
    let scopes: Vec<String> = SOURCES.with(|m| {
        m.borrow().iter()
            .filter(|(k, s)| !k.is_empty() && s.loaded && s.dirty)
            .map(|(k, _)| k.clone())
            .collect()
    });
    if scopes.is_empty() { return; }
    let busy = work_has_picture_jobs();
    for scope in scopes {
        if let Some(source) = plan_source_sync(&scope, now, true, busy) {
            enqueue_meta(&scope, source);
        }
    }
}

/// Read kept pictures from disk for the senders in a list before it is drawn, up to a small
/// millisecond budget. Later paints never read the disk on the UI thread.
pub fn warm<'a>(
    senders: impl IntoIterator<Item = &'a Sender>, junk_folder: bool, access: &Arc<Access>,
    contacts_loading: bool, active: Option<&Arc<crate::jmap::Client>>, scope: &str,
) {
    let _ = guarded(|| {
        let root = crate::account_data_dir().join("avatars");
        warm_in(&root, senders, junk_folder, access, contacts_loading, active, scope, WARM_BUDGET, SystemTime::now());
    });
}

#[allow(clippy::too_many_arguments)]
fn warm_in<'a>(
    root: &Path, senders: impl IntoIterator<Item = &'a Sender>, junk_folder: bool, access: &Arc<Access>,
    contacts_loading: bool, active: Option<&Arc<crate::jmap::Client>>, scope: &str,
    budget: Duration, now: SystemTime,
) {
    if junk_folder && !access.prefs.in_junk { return; }
    let deadline = Instant::now() + budget;
    let mut seen = HashSet::new();
    let now_s = now_unix_secs(now);
    for raw in senders {
        if Instant::now() >= deadline { break; }
        let in_junk;
        let sender = if junk_folder && !raw.junk {
            in_junk = Sender { junk: true, ..raw.clone() };
            &in_junk
        } else { raw };
        if !eligible(sender, access) || sender.failed_dmarc || sender.fail_hint { continue; }
        let Some((owner, scope, own_book, shared)) = resolve_sender_scope(sender, active, scope) else { continue };
        if scope.is_empty() { continue; }
        let need_load = SOURCES.with(|m| !m.borrow().get(&scope).is_some_and(|s| s.loaded));
        if need_load {
            let entries = disk::load_sources(root, &scope, now);
            SOURCES.with(|m| {
                let mut m = m.borrow_mut();
                let state = m.entry(scope.clone()).or_default();
                for (k, v) in entries { state.entries.entry(k).or_insert(v); }
                state.loaded = true;
                state.loading = false;
            });
            if Instant::now() >= deadline { break; }
        }
        let norm = sender.email.trim().to_lowercase();
        if !seen.insert((scope.clone(), norm)) { continue; }
        if own_book {
            if let Some(photo) = sender_contact_photo(owner.as_deref(), shared, &sender.email) {
                if warm_key(root, &scope, &photo.key, now) == Some(true) {
                    remember_source(&scope, &sender.email, &photo.key, now_s);
                }
                continue;
            }
        }
        match remembered_source(&scope, &sender.email) {
            Some(rem) if rem.starts_with("contact:") => {
                if contacts_loading && own_book { let _ = warm_key(root, &scope, &rem, now); }
            }
            Some(rem) => {
                if access.web(&sender.email) {
                    let cands = candidates(&sender.email, sender.brand.as_deref(), &access.prefs);
                    if let Some(cand) = cands.into_iter().find(|c| kind_of(c) == rem) {
                        let _ = warm_key(root, &scope, &cand, now);
                    }
                }
            }
            None => {
                if access.web(&sender.email) {
                    for cand in candidates(&sender.email, sender.brand.as_deref(), &access.prefs) {
                        if Instant::now() >= deadline { break; }
                        match warm_key(root, &scope, &cand, now) {
                            Some(true) => { remember_source(&scope, &sender.email, kind_of(&cand), now_s); break; }
                            Some(false) => {}
                            None => break,
                        }
                    }
                }
            }
        }
    }
}

/// Reads one key from disk into `SLOTS`. Returns `Some(true)` for a positive picture,
/// `Some(false)` for a valid negative miss, or `None` when absent/expired.
fn warm_key(root: &Path, scope: &str, key: &str, now: SystemTime) -> Option<bool> {
    let slot_key = scoped(scope, key);
    let inst = Instant::now();
    let already = SLOTS.with(|s| match s.borrow().get(&slot_key) {
        Some(Slot::Answer { pic: Some(_), hard_end, .. }) if hard_end.is_none_or(|e| e > now) => Some(true),
        Some(Slot::Answer { pic: None, fresh_until, .. }) if *fresh_until > inst => Some(false),
        Some(Slot::Pending) => Some(false),
        _ => None,
    });
    if already.is_some() { return already; }
    if SLOTS.with(|s| s.borrow().len() >= MAX_SLOTS) { return None; }
    let path = disk::path(root, scope, key);
    let hit = cached(&path, key, MAX_BYTES, now)?;
    if hit.pic.is_some() && hit.has_fetched && hit.used_age >= TOUCH_INTERVAL {
        disk::touch(&path, now);
    }
    let positive = hit.pic.is_some();
    let fresh_until = if hit.stale { inst } else { inst + hit.ttl };
    let hard_end = hit.hard_end;
    SLOTS.with(|s| {
        s.borrow_mut().insert(slot_key, Slot::Answer { pic: hit.pic, fresh_until, hard_end, renewing: false });
    });
    Some(positive)
}

#[allow(clippy::too_many_arguments)]
fn resolve_with_hints(
    sender: &Sender, access: &Arc<Access>, contacts_loading: bool, own_book: bool, primary: bool,
    contact: Option<(ContactPhoto, Option<Arc<crate::jmap::Client>>)>,
    trace_fn: impl FnOnce() -> Option<crate::auth::SenderAuth>,
    start: impl Fn(String, Source) -> bool, scope: &str,
) -> Option<Pic> {
    if !eligible(sender, access) { return None; }
    let web = !contacts_loading && access.web(&sender.email);
    let contact_missing = contact.as_ref().is_none_or(|(p, _)| {
        let key = scoped(scope, &p.key);
        SLOTS.with(|s| matches!(s.borrow().get(&key), Some(Slot::Answer { pic: None, fresh_until, .. }) if *fresh_until > Instant::now()))
    });
    // Only trace on a DMARC-fail hint when a picture could actually be shown or fetched.
    let need_fail_trace = sender.fail_hint && (contact.is_some() || web
        || (contacts_loading && kept_ready(scope, sender, None, access, own_book && primary).is_some()));
    let auth = if need_fail_trace {
        Some(trace_fn()?)
    } else if sender.pass_hint && web && access.prefs.favicons && contact_missing {
        match trace_fn() {
            Some(a) => Some(a),
            None => return kept_ready(scope, sender, None, access, false),
        }
    } else { None };
    get_with_book(sender, auth.as_ref(), access, contacts_loading, own_book, primary, || contact, start, scope)
}

/// The picture for a sender if one is ready; starts fetching what is not known yet. None while
/// the best candidate is still on its way (the initials show meanwhile), or when there is none.
/// Never panics: a failure here shows the initials instead of taking the app down.
pub fn get(sender: &Sender, access: &Arc<Access>, contacts_loading: bool,
    active: Option<&Arc<crate::jmap::Client>>, scope: &str) -> Option<Pic> {
    guarded(|| {
        if !eligible(sender, access) { return None; }
        let (owner, scope, own_book, shared) = resolve_sender_scope(sender, active, scope)?;
        let contact = (own_book && !sender.failed_dmarc)
            .then(|| sender_contact_photo(owner.as_deref(), shared, &sender.email)).flatten()
            .map(|p| (p, crate::contacts::client()));
        // a shared account's row has that account's address book: the remembered contact photo is the
        // login's own book's, so only its rows read, write or clear it (else two rows of one sender flip it)
        let pic = resolve_with_hints(sender, access, contacts_loading, own_book, shared.is_none(), contact, || {
            let c = owner?;
            let account = shared.unwrap_or(&c.account).to_owned();
            trace(&scope, c, account, crate::unified::real_id(&sender.id))
        }, enqueue, &scope);
        sync_sources(&scope);
        pic
    }).flatten()
}

pub(crate) fn sender_contact_photo(owner: Option<&crate::jmap::Client>, shared: Option<&str>, email: &str) -> Option<ContactPhoto> {
    let account = match owner {
        Some(c) => c.current_granted_account(crate::contacts::CAP, shared)?,
        None if shared.is_none() => String::new(),
        None => return None,
    };
    crate::contacts::sender_photo(&account, email)
}

/// Runs `f`, turning a panic into None (the avatar code must never end the app).
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// What the in-memory cache knows about a key.
enum Look { Ready(Pic), Pending, Missing }

fn ready_in_memory(key: &str) -> Option<Pic> {
    let now = SystemTime::now();
    SLOTS.with(|s| match s.borrow().get(key) {
        Some(Slot::Answer { pic: Some(pic), hard_end, .. }) if hard_end.is_none_or(|e| e > now) => Some(pic.clone()),
        _ => None,
    })
}

/// The cache entry for a key; an unknown key is marked pending and handed to `start(false)`.
/// An expired kept picture is still returned while `start(true)` renews it in the background.
fn look(key: &str, start: impl FnOnce(bool) -> bool) -> Look {
    enum State { Ready(Pic), Stale(Pic, bool), Pending, Missing, Empty }
    let now = Instant::now();
    // The borrow must end before the key is inserted: a `match` on `s.borrow().get(..)` keeps
    // the Ref alive through its arms, and borrow_mut() there panicked on the first unknown key.
    let state = SLOTS.with(|s| match s.borrow().get(key) {
        Some(Slot::Answer { pic: Some(pic), fresh_until, hard_end, renewing }) => {
            if hard_end.is_some_and(|e| e <= SystemTime::now()) { State::Empty }
            else if *fresh_until > now { State::Ready(pic.clone()) }
            else { State::Stale(pic.clone(), *renewing) }
        }
        Some(Slot::Answer { pic: None, fresh_until, .. }) if *fresh_until > now => State::Missing,
        Some(Slot::Pending) => State::Pending,
        _ => State::Empty,
    });
    match state {
        State::Ready(pic) => Look::Ready(pic),
        State::Stale(pic, renewing) => {
            want(key);
            if !renewing && start(true) {
                SLOTS.with(|s| {
                    if let Some(Slot::Answer { renewing, .. }) = s.borrow_mut().get_mut(key) { *renewing = true; }
                });
            }
            Look::Ready(pic)
        }
        State::Missing => Look::Missing,
        State::Pending => { want(key); Look::Pending }
        State::Empty => {
            want(key);
            if start(false) {
                SLOTS.with(|s| s.borrow_mut().insert(key.to_owned(), Slot::Pending));
            }
            Look::Pending
        }
    }
}

fn eligible(sender: &Sender, access: &Access) -> bool {
    !sender.email.is_empty() && sender.email.len() <= 320 && (!sender.junk || access.prefs.in_junk)
}

fn kept_ready(
    scope: &str, sender: &Sender, auth: Option<&crate::auth::SenderAuth>,
    access: &Access, allow_contact: bool,
) -> Option<Pic> {
    let rem = remembered_source(scope, &sender.email)?;
    if rem.starts_with("contact:") {
        return allow_contact.then(|| ready_in_memory(&scoped(scope, &rem))).flatten();
    }
    if !access.web(&sender.email) { return None; }
    let brand = auth.and_then(|a| a.brand.as_deref()).or(sender.brand.as_deref());
    let cand = candidates(&sender.email, brand, &access.prefs).into_iter().find(|c| kind_of(c) == rem)?;
    ready_in_memory(&scoped(scope, &cand))
}

#[cfg(test)]
fn get_with(
    sender: &Sender, auth: Option<&crate::auth::SenderAuth>, access: &Arc<Access>, contacts_loading: bool,
    contact: impl FnOnce() -> Option<(ContactPhoto, Option<Arc<crate::jmap::Client>>)>,
    start: impl Fn(String, Source) -> bool, scope: &str,
) -> Option<Pic> {
    get_with_book(sender, auth, access, contacts_loading, true, true, contact, start, scope)
}

#[allow(clippy::too_many_arguments)]
fn get_with_book(
    sender: &Sender, auth: Option<&crate::auth::SenderAuth>, access: &Arc<Access>,
    contacts_loading: bool, own_book: bool, primary: bool,
    contact: impl FnOnce() -> Option<(ContactPhoto, Option<Arc<crate::jmap::Client>>)>,
    start: impl Fn(String, Source) -> bool, scope: &str,
) -> Option<Pic> {
    if !eligible(sender, access) || sender.failed_dmarc || auth.is_some_and(|a| a.failed_dmarc) { return None; }
    let now_s = now_unix_secs(SystemTime::now());
    let contact = contact();
    if !contacts_loading && own_book && primary {
        let cur = contact.as_ref().map(|(p, _)| p.key.as_str());
        if remembered_source(scope, &sender.email).is_some_and(|r| r.starts_with("contact:") && Some(r.as_str()) != cur) {
            forget_remembered_source(scope, &sender.email);
        }
    }
    if let Some((photo, client)) = contact {
        let key = scoped(scope, &photo.key);
        match look(&key, |renew| start(key.clone(), Source::Contact { photo: photo.clone(), client: client.clone(), renew })) {
            Look::Ready(pic) => {
                if primary { remember_source(scope, &sender.email, &photo.key, now_s); }
                return Some(pic);
            }
            Look::Pending => return None,
            Look::Missing => {}
        }
    }
    if contacts_loading {
        return kept_ready(scope, sender, auth, access, own_book && primary);
    }
    if !access.web(&sender.email) { return None; }
    let brand = auth.and_then(|a| a.brand.as_deref()).or(sender.brand.as_deref());
    let cands = candidates(&sender.email, brand, &access.prefs);
    if cands.is_empty() { return None; }
    let rem = remembered_source(scope, &sender.email);
    let rem_idx = rem.as_deref().and_then(|kind| cands.iter().position(|c| kind_of(c) == kind));
    let web_src = |renew| Source::Web { demo: crate::ui::demo::enabled(), access: access.clone(), renew };
    if let Some(idx) = rem_idx {
        let rem_key = scoped(scope, &cands[idx]);
        match look(&rem_key, |renew| start(rem_key.clone(), web_src(renew))) {
            Look::Ready(rem_pic) => {
                // Keep showing the remembered picture while checking whether a better source now answers.
                for better in &cands[..idx] {
                    let key = scoped(scope, better);
                    match look(&key, |renew| start(key.clone(), web_src(renew))) {
                        Look::Ready(pic) => {
                            remember_source(scope, &sender.email, kind_of(better), now_s);
                            return Some(pic);
                        }
                        Look::Pending => break,
                        Look::Missing => {}
                    }
                }
                remember_source(scope, &sender.email, kind_of(&cands[idx]), now_s);
                return Some(rem_pic);
            }
            Look::Pending => return None,
            Look::Missing => { forget_remembered_source(scope, &sender.email); }
        }
    }
    for cand in &cands {
        let key = scoped(scope, cand);
        match look(&key, |renew| start(key.clone(), web_src(renew))) {
            Look::Ready(pic) => {
                remember_source(scope, &sender.email, kind_of(cand), now_s);
                return Some(pic);
            }
            Look::Pending => return None,
            Look::Missing => {}
        }
    }
    None
}

fn scoped(scope: &str, key: &str) -> String {
    if scope.is_empty() { key.to_owned() } else { format!("{scope}/{key}") }
}

fn trace(scope: &str, client: Arc<crate::jmap::Client>, account: String, id: &str) -> Option<crate::auth::SenderAuth> {
    let key = format!("{scope}/trace:{}", crate::hex_lower(Sha256::digest(format!("{account}\n{id}").as_bytes())));
    let known = SLOTS.with(|s| match s.borrow().get(&key) {
        Some(Slot::Trace(auth, until)) if *until > Instant::now() => Some(auth.clone()),
        _ => None,
    });
    if let Some(auth) = known { return auth; }
    look(&key, |_| enqueue(key.clone(), Source::Trace { client, account, id: id.into() }));
    None
}

/// Keep queued requests for the most recently painted rows and reader cards.
pub fn paint<R>(surface: Surface, draw: impl FnOnce() -> R) -> R {
    VISIBLE.with(|v| v.borrow_mut()[surface as usize].clear());
    PAINTING.with(|v| v.set(Some(surface)));
    let out = draw();
    PAINTING.with(|v| v.set(None));
    prune_queue();
    flush_dirty_sources(Instant::now());
    out
}

pub fn clear_surface(surface: Surface) {
    let changed = VISIBLE.with(|v| {
        let mut sets = v.borrow_mut();
        !std::mem::take(&mut sets[surface as usize]).is_empty()
    });
    if changed { prune_queue(); }
}

fn want(key: &str) {
    let Some(surface) = PAINTING.with(|v| v.get()) else { return };
    VISIBLE.with(|v| v.borrow_mut()[surface as usize].insert(key.into()));
    let mut w = work();
    if let Some(i) = w.0.iter().position(|job| job.key == key) {
        if let Some(job) = w.0.remove(i) { w.0.push_back(job); }
    }
}

fn cancel_slot(slots: &mut HashMap<String, Slot>, key: &str) {
    match slots.get_mut(key) {
        Some(Slot::Pending) => { slots.remove(key); }
        Some(Slot::Answer { renewing, .. }) => { *renewing = false; }
        _ => {}
    }
}

fn prune_queue() {
    VISIBLE.with(|v| {
        let sets = v.borrow();
        let mut w = work();
        SLOTS.with(|s| {
            let mut slots = s.borrow_mut();
            retain_wanted(&mut w.0, &sets[..], |key| cancel_slot(&mut slots, key));
        });
    });
}

fn retain_wanted(queue: &mut VecDeque<Job>, sets: &[HashSet<String>], mut removed: impl FnMut(&str)) {
    queue.retain(|job| {
        if is_meta_source(&job.source) { return true; }
        let keep = sets.iter().any(|keys| keys.contains(&job.key));
        if !keep { removed(&job.key); }
        keep
    });
}

/// Sign-out: answers still being fetched must not write the cache again.
pub fn cancel_pending() { forget_memory(); }

pub fn account_scope(owner: &str) -> String { disk::account_scope(owner) }

pub fn sweep_startup() {
    let _ = std::thread::Builder::new().name("sender-cache-sweep".into())
        .spawn(|| disk::sweep(&crate::account_data_dir()));
}

pub fn signed_out() {
    cancel_pending();
    disk::sign_out_barrier();
}

/// "Refresh sender icons": forget every answer (memory and disk) so they are fetched again.
pub fn refresh(config: &Path) -> crate::cachedata::Report {
    forget_memory();
    disk::clear(config)
}

/// Drop cached slots and pending work when access settings change (keeps remembered source map).
fn forget_slots() {
    {
        let mut w = work();
        GEN.fetch_add(1, Ordering::SeqCst);
        w.0.clear();
    }
    SLOTS.with(|s| s.borrow_mut().clear());
    // Any queued or in-flight LoadSources/SaveSources was just dropped by the GEN bump.
    SOURCES.with(|m| {
        for state in m.borrow_mut().values_mut() {
            state.loading = false;
            if state.loaded {
                state.dirty = true;
                state.dirty_since = None;
                state.last_save = None;
            }
        }
    });
}

/// Forget this session's pictures (the disk folder is left alone: "Refresh cached data" clears
/// that, src/cachedata.rs). Answers still being fetched are dropped when they arrive.
pub fn forget_memory() {
    forget_slots();
    SOURCES.with(|m| m.borrow_mut().clear());
    forget_hashes();
}

fn spawn_worker_if_needed(work: &mut (VecDeque<Job>, usize)) -> bool {
    if work.1 < WORKERS && std::thread::Builder::new().name("sender-picture".into()).spawn(worker).is_ok() {
        work.1 += 1;
    }
    work.1 > 0
}

fn enqueue_meta(scope: &str, source: Source) {
    let mut work = work();
    if !spawn_worker_if_needed(&mut work) { return; }
    let key = match &source {
        Source::SaveSources { .. } => format!("{scope}/sources:save"),
        Source::LoadSources { .. } => format!("{scope}/sources:load"),
        _ => return,
    };
    if let Some(existing) = work.0.iter_mut().find(|j| j.key == key) {
        existing.generation = GEN.load(Ordering::SeqCst);
        existing.source = source;
        return;
    }
    work.0.push_back(Job { key, generation: GEN.load(Ordering::SeqCst), source });
}

fn enqueue(key: String, source: Source) -> bool {
    let mut work = work();
    if work.0.len() >= MAX_PENDING {
        if let Some(i) = work.0.iter().position(|j| !is_meta_source(&j.source)) {
            if let Some(old) = work.0.remove(i) {
                SLOTS.with(|s| cancel_slot(&mut s.borrow_mut(), &old.key));
            }
        }
    }
    if !spawn_worker_if_needed(&mut work) { return false; }
    work.0.push_back(Job { key, generation: GEN.load(Ordering::SeqCst), source });
    true
}

fn worker() {
    while let Some(job) = next_job() {
        let answer = match &job.source {
            Source::SaveSources { scope, entries } => {
                let _ = guarded(|| {
                    let root = crate::account_data_dir().join("avatars");
                    disk::save_sources(&root, scope, job.generation, entries, SystemTime::now());
                });
                continue;
            }
            Source::LoadSources { scope } => {
                let map = guarded(|| {
                    if job.generation != GEN.load(Ordering::SeqCst) { return HashMap::new(); }
                    let root = crate::account_data_dir().join("avatars");
                    disk::load_sources(&root, scope, SystemTime::now())
                }).unwrap_or_default();
                WorkAnswer::Sources(scope.clone(), map)
            }
            Source::Trace { client, account, id } => {
                let auth = guarded(|| (job.generation == GEN.load(Ordering::SeqCst))
                    .then(|| client.sender_trace(account, id).ok()).flatten()).flatten();
                WorkAnswer::Trace(auth)
            }
            _ => {
                let renew = matches!(job.source, Source::Contact { renew: true, .. } | Source::Web { renew: true, .. });
                let fallback = if renew { FetchAnswer::KeepOld { retry: RETRY_TTL } }
                    else { FetchAnswer::Fresh { pic: None, ttl: RETRY_TTL, hard_end: None } };
                WorkAnswer::Image(guarded(|| fetch(&job)).unwrap_or(fallback))
            }
        };
        let wake = {
            let mut arrived = ARRIVED.lock().unwrap_or_else(|e| e.into_inner());
            let wake = arrived.is_empty();
            arrived.push((job.key, job.generation, answer));
            wake
        };
        if wake { crate::ui::post::post(crate::ui::Msg::SenderPictures); }
    }
}

/// The next key for a worker; when there is none the worker is counted out under the same lock.
fn next_job() -> Option<Job> {
    take_job(&mut work())
}

fn take_job(work: &mut (VecDeque<Job>, usize)) -> Option<Job> {
    let job = work.0.pop_back();
    if job.is_none() { work.1 = work.1.saturating_sub(1); }
    job
}

fn evict_if_full(slots: &mut HashMap<String, Slot>) {
    if slots.len() <= MAX_SLOTS { return; }
    let oldest = slots.iter().filter_map(|(k, v)| match v {
        Slot::Answer { fresh_until, renewing: false, .. } | Slot::Trace(_, fresh_until) => Some((k, fresh_until)),
        Slot::Pending | Slot::Answer { renewing: true, .. } => None,
    }).min_by_key(|(_, end)| *end).map(|(k, _)| k.clone());
    if let Some(oldest) = oldest { slots.remove(&oldest); }
}

fn apply_answer(slots: &mut HashMap<String, Slot>, key: String, answer: WorkAnswer, now: Instant) -> bool {
    match answer {
        WorkAnswer::Image(FetchAnswer::KeepOld { retry }) => {
            if let Some(Slot::Answer { pic: Some(_), fresh_until, hard_end, renewing }) = slots.get_mut(&key) {
                *renewing = false;
                if hard_end.is_some_and(|e| e <= SystemTime::now()) {
                    slots.remove(&key);
                    return true;
                }
                *fresh_until = now + retry;
            }
            false
        }
        WorkAnswer::Image(FetchAnswer::Stale { pic, hard_end }) => {
            evict_if_full(slots);
            slots.insert(key, Slot::Answer {
                pic: Some(pic), fresh_until: now, hard_end, renewing: false,
            });
            true
        }
        WorkAnswer::Image(FetchAnswer::Fresh { pic, ttl, hard_end }) => {
            evict_if_full(slots);
            slots.insert(key, Slot::Answer {
                pic, fresh_until: now + ttl, hard_end, renewing: false,
            });
            true
        }
        WorkAnswer::Trace(a) => {
            evict_if_full(slots);
            let ttl = if a.is_some() { POSITIVE_TTL } else { RETRY_TTL };
            slots.insert(key, Slot::Trace(a, now + ttl));
            true
        }
        WorkAnswer::Sources(..) => false,
    }
}

/// Take the answers the workers have fetched into the cache (UI thread). True when any arrived:
/// a picture arrived, or a missing logo or photo lets the next candidate in, so the rows and the
/// reader look again.
pub fn take_arrived() -> bool {
    let got = std::mem::take(&mut *ARRIVED.lock().unwrap_or_else(|e| e.into_inner()));
    let mut any = false;
    let now = Instant::now();
    for (key, gen, answer) in got {
        if gen != GEN.load(Ordering::SeqCst) { continue; }
        if let WorkAnswer::Sources(scope, entries) = answer {
            let had = !entries.is_empty();
            let dirty = SOURCES.with(|m| {
                let mut m = m.borrow_mut();
                let state = m.entry(scope.clone()).or_default();
                for (k, v) in entries { state.entries.entry(k).or_insert(v); }
                state.loaded = true;
                state.loading = false;
                state.dirty
            });
            if dirty { sync_sources(&scope); }
            any |= had;
            continue;
        }
        any |= SLOTS.with(|s| apply_answer(&mut s.borrow_mut(), key, answer, now));
    }
    flush_dirty_sources(now);
    any
}

/// A bounded subset of SVG Tiny. No nested documents, filters, external resources or
/// expansion via <use>; untrusted SVG is never handed to the WebView or decoded on the UI thread.
pub fn svg_raster(bytes: &[u8]) -> Option<Raster> {
    use resvg::{tiny_skia, usvg};
    if bytes.len() > 64 * 1024 { return None; }
    let text = std::str::from_utf8(bytes).ok()?;
    let doc = usvg::roxmltree::Document::parse_with_options(text, usvg::roxmltree::ParsingOptions {
        nodes_limit: 2048, ..Default::default()
    }).ok()?;
    let mut refs = 0;
    for node in doc.descendants().filter(|n| n.is_element()) {
        let tag = node.tag_name().name();
        if node.ancestors().take(33).count() > 32
            || !matches!(tag, "svg" | "g" | "title" | "desc" | "defs" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "linearGradient" | "radialGradient" | "stop")
        {
            return None;
        }
        for attr in node.attributes().filter(|a| a.name() == "href") {
            refs += 1;
            if refs > 32 || !matches!(tag, "linearGradient" | "radialGradient")
                || !attr.value().strip_prefix('#').is_some_and(|id| !id.is_empty() && !id.contains(char::is_whitespace))
            {
                return None;
            }
        }
    }
    let tree = usvg::Tree::from_xmltree(&doc, &usvg::Options::default()).ok()?;
    // Bound rasterizer work, not just XML input: shorthand and path parsing can
    // expand small inputs. Charge each path for one pass over the tile too.
    fn spend(g: &usvg::Group, budget: &mut usize) -> Option<()> {
        for node in g.children() {
            match node {
                usvg::Node::Group(group) => spend(group, budget)?,
                usvg::Node::Path(path) => *budget = budget.checked_sub(32 + path.data().segments().count())?,
                _ => return None,
            }
        }
        Some(())
    }
    spend(tree.root(), &mut 4096)?;
    let s = tree.size();
    let scale = EDGE as f32 / s.width().max(s.height());
    if !scale.is_finite() { return None; }
    let (w, h) = (((s.width() * scale).ceil() as u32).clamp(1, EDGE), ((s.height() * scale).ceil() as u32).clamp(1, EDGE));
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let rgba: Vec<u8> = pixmap.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
    image::RgbaImage::from_raw(w, h, rgba).map(Arc::new)
}

// ---------------- fetching and the disk cache ----------------

/// The cache holds a bounded JSON metadata line followed by the image, or zero
/// bytes for a definitive miss. A verified mark also expires with its certificate.
#[derive(Default)]
struct Meta { brand_tip: Option<String>, expires: Option<i64>, fetched: Option<i64> }

struct DiskHit {
    pic: Option<Pic>,
    ttl: Duration,
    hard_end: Option<SystemTime>,
    stale: bool,
    has_fetched: bool,
    used_age: Duration,
}

fn parse_meta(line: &[u8]) -> Option<Meta> {
    let raw: Value = serde_json::from_slice(line).ok()?;
    raw.is_object().then(|| Meta {
        brand_tip: raw["tip"].as_str().map(String::from),
        expires: raw["expires"].as_i64(),
        fetched: raw["fetched"].as_i64(),
    })
}

fn cert_end(key: &str, meta: &Meta, now: SystemTime) -> Option<SystemTime> {
    if !key.starts_with("bimi:") { return None; }
    let not_after = meta.expires?;
    let end = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(not_after.max(0) as u64))?;
    (end > now).then_some(end)
}

fn ttl(key: &str, meta: &Meta, age: Duration, now: SystemTime) -> Duration {
    let max = if key.starts_with("bimi:") { BIMI_TTL } else { POSITIVE_TTL };
    let left = max.saturating_sub(age);
    if let Some(not_after) = meta.expires {
        let Some(end) = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(not_after.max(0) as u64)) else {
            return Duration::ZERO;
        };
        return left.min(end.duration_since(now).unwrap_or_default());
    }
    left
}

fn cached(path: &Path, key: &str, max: usize, now: SystemTime) -> Option<DiskHit> {
    let file = std::fs::File::open(path).ok()?;
    let stat = file.metadata().ok()?;
    let used_at = stat.modified().ok()?;
    let used_age = now.duration_since(used_at).unwrap_or_default();
    if stat.len() == 0 {
        let ttl = NEGATIVE_TTL.saturating_sub(used_age);
        return (!ttl.is_zero()).then_some(DiskHit {
            pic: None, ttl, hard_end: None, stale: false, has_fetched: false, used_age,
        });
    }
    let limit = (max + 4096) as u64;
    if used_age >= IDLE_TTL || stat.len() > limit { return None; }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > limit { return None; }
    let newline = data.iter().take(4096).position(|b| *b == b'\n')?;
    let meta = parse_meta(&data[..newline])?;
    let hard_end = if key.starts_with("bimi:") {
        Some(cert_end(key, &meta, now)?)
    } else { None };
    let fetched_at = meta.fetched
        .and_then(|s| u64::try_from(s).ok().and_then(|s| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(s))))
        .unwrap_or(used_at);
    let fetched_age = now.duration_since(fetched_at).unwrap_or_default();
    let ttl = ttl(key, &meta, fetched_age, now);
    let bytes = &data[newline + 1..];
    if bytes.len() > max { return None; }
    Some(DiskHit {
        pic: Some(decode(key, &meta, bytes)?),
        ttl,
        hard_end,
        stale: ttl.is_zero(),
        has_fetched: meta.fetched.is_some(),
        used_age,
    })
}

struct PublicDns;

impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let host = format!("{}.", name.as_str().trim_end_matches('.'));
            let list: Vec<_> = tokio::net::lookup_host((host.as_str(), 0)).await?
                .filter(|addr| public_ip(addr.ip())).collect();
            Ok(Box::new(list.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn public_ip(ip: std::net::IpAddr) -> bool {
    crate::reader::public_ip(ip) && match ip {
        std::net::IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !matches!((a, b, c), (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _))
        }
        // Only global-unicast, excluding transition and documentation ranges.
        std::net::IpAddr::V6(v) => matches!(v.segments(), [0x2000..=0x3fff, _, _, _, _, _, _, _])
            && !matches!(v.segments(), [0x2002 | 0x3fff, ..] | [0x2001, 0..=0x01ff | 0x0db8, ..]),
    }
}

pub(crate) fn http() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .dns_resolver(Arc::new(PublicDns))
        .no_proxy()
        // the icon services answer directly; a redirect would go somewhere nobody approved
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("mdmail")
        .build().ok()
}

/// Why a download gave nothing: a definitive answer (cached as missing) or a passing failure
/// (timeout, offline, server error; not cached, asked again next time).
#[derive(Debug, PartialEq)]
enum Miss { Definitive, Transient }

fn get_capped(url: &str) -> Result<(Vec<u8>, String), Miss> {
    let mut r = http().ok_or(Miss::Transient)?.get(url).send().map_err(|_| Miss::Transient)?;
    let st = r.status();
    if st.is_server_error() || st.as_u16() == 429 || st.as_u16() == 408 { return Err(Miss::Transient); }
    if !st.is_success() { return Err(Miss::Definitive); }
    if r.content_length().is_some_and(|n| n > MAX_BYTES as u64) { return Err(Miss::Definitive); }
    let ct = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    // read at most one byte past the cap, whatever the server streams
    let mut bytes = Vec::new();
    (&mut r).take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| Miss::Transient)?;
    if bytes.len() < 10 || bytes.len() > MAX_BYTES { return Err(Miss::Definitive); }
    Ok((bytes, ct))
}

fn fetch(job: &Job) -> FetchAnswer {
    let current = || job.generation == GEN.load(Ordering::SeqCst)
        && match &job.source {
            Source::Web { access, .. } => access == &Access::read(),
            Source::Contact { .. } => true,
            _ => false,
        };
    let renew = matches!(job.source, Source::Contact { renew: true, .. } | Source::Web { renew: true, .. });
    let retry = || if renew { FetchAnswer::KeepOld { retry: RETRY_TTL } }
        else { FetchAnswer::Fresh { pic: None, ttl: RETRY_TTL, hard_end: None } };
    let Some((scope, key)) = job.key.split_once('/') else { return retry(); };
    let root = crate::account_data_dir().join("avatars");
    fetch_with(&root, scope, key, job.generation, renew, SystemTime::now(), &current, || match &job.source {
        Source::Contact { photo, client, .. } => photo.bytes(client.as_deref())
            .ok_or(Miss::Transient).and_then(|bytes| contact_png(&bytes)).map(|bytes| (Meta::default(), bytes)),
        Source::Web { demo, .. } => download(key, *demo, &current),
        _ => Err(Miss::Transient),
    })
}

#[allow(clippy::too_many_arguments)]
fn fetch_with(
    root: &Path, scope: &str, key: &str, generation: u64, renew: bool, now: SystemTime,
    current: &dyn Fn() -> bool, download_fn: impl FnOnce() -> Result<(Meta, Vec<u8>), Miss>,
) -> FetchAnswer {
    let retry = || if renew { FetchAnswer::KeepOld { retry: RETRY_TTL } }
        else { FetchAnswer::Fresh { pic: None, ttl: RETRY_TTL, hard_end: None } };
    if !current() { return retry(); }
    let path = disk::path(root, scope, key);
    let max = MAX_BYTES;
    if !renew {
        if let Some(hit) = cached(&path, key, max, now) {
            if hit.pic.is_some() && hit.has_fetched && hit.used_age >= TOUCH_INTERVAL {
                disk::touch(&path, now);
            }
            if hit.stale {
                if let Some(pic) = hit.pic { return FetchAnswer::Stale { pic, hard_end: hit.hard_end }; }
            } else {
                return FetchAnswer::Fresh { pic: hit.pic, ttl: hit.ttl, hard_end: hit.hard_end };
            }
        }
    }
    if !current() { return retry(); }
    match download_fn() {
        Ok((mut meta, bytes)) if bytes.len() <= max => {
            if let Some(pic) = decode(key, &meta, &bytes) {
                let ttl = ttl(key, &meta, Duration::ZERO, now);
                let hard_end = cert_end(key, &meta, now);
                if ttl.is_zero() || (key.starts_with("bimi:") && hard_end.is_none()) {
                    return FetchAnswer::Fresh { pic: None, ttl: RETRY_TTL, hard_end: None };
                }
                meta.fetched = Some(now_unix_secs(now));
                if current() { disk::store(root, &path, generation, Some((&meta, &bytes))); }
                return FetchAnswer::Fresh { pic: Some(pic), ttl, hard_end };
            }
        }
        Err(Miss::Transient) => return retry(),
        _ => {}
    }
    if current() { disk::store(root, &path, generation, None); }
    FetchAnswer::Fresh { pic: None, ttl: NEGATIVE_TTL, hard_end: None }
}

/// What a key's picture is fetched from.
fn download(key: &str, demo: bool, current: &dyn Fn() -> bool) -> Result<(Meta, Vec<u8>), Miss> {
    let (kind, v) = key.split_once(':').ok_or(Miss::Definitive)?;
    if demo { return demo_download(kind, v); }
    match kind {
        "fav" => get_capped(&format!("https://icons.duckduckgo.com/ip3/{}.ico", crate::jmap::pct(v)))
            .and_then(|(b, ct)| if ct.contains("svg") || ct.contains("html") { Err(Miss::Definitive) } else { Ok((Meta::default(), b)) }),
        "grav" => gravatar(&format!("https://gravatar.com/avatar/{v}?s=128&d=404")),
        "bimi" => {
            let now = chrono::Utc::now().timestamp().max(0) as u64;
            let start = Instant::now();
            let within_budget = || start.elapsed() < Duration::from_secs(15) && current();
            bimi(&crate::bimi::Live(&within_budget), v, &crate::bimi::roots(), now)
        }
        _ => Err(Miss::Definitive),
    }
}

fn bimi(net: &dyn crate::bimi::Net, domain: &str, roots: &[Vec<u8>], now: u64) -> Result<(Meta, Vec<u8>), Miss> {
    let mark = crate::bimi::indicator(net, domain, roots, now).map_err(|_| Miss::Transient)?.ok_or(Miss::Definitive)?;
    let tip = crate::admin::clean_cell(&crate::bimi::description(domain, &mark));
    Ok((Meta { brand_tip: Some(tip), expires: Some(mark.not_after), fetched: None }, mark.svg.into_bytes()))
}

fn contact_png(bytes: &[u8]) -> Result<Vec<u8>, Miss> {
    let thumb = crate::contacts_x::sender_thumbnail(bytes, EDGE).ok_or(Miss::Definitive)?;
    let mut png = std::io::Cursor::new(Vec::new());
    thumb.write_to(&mut png, image::ImageFormat::Png).map_err(|_| Miss::Definitive)?;
    Ok(png.into_inner())
}

fn gravatar(url: &str) -> Result<(Meta, Vec<u8>), Miss> {
    get_capped(url).map(|(bytes, _)| (Meta::default(), bytes))
}

fn demo_download(kind: &str, key: &str) -> Result<(Meta, Vec<u8>), Miss> {
    use crate::ui::demo_senders as demo;
    match kind {
        "bimi" if key == demo::BRAND => {
            let roots = crate::bimi::split_pem(include_str!("bimi_fixtures/root.crt")).map_err(|_| Miss::Definitive)?;
            // Pin the fixture's verification time so the demo remains deterministic.
            bimi(&demo::Bimi, key, &roots, 1_800_000_000)
        }
        "grav" => gravatar(&demo::serve_gravatar(key).ok_or(Miss::Definitive)?),
        _ => Err(Miss::Definitive),
    }
}

fn decode(key: &str, meta: &Meta, bytes: &[u8]) -> Option<Pic> {
    let domain = key.strip_prefix("bimi:");
    let image = if domain.is_some() { svg_raster(bytes)? } else { raster(bytes)? };
    let brand_tip = domain.and(meta.brand_tip.clone());
    Some(Pic { image, logo: domain.is_some() || key.starts_with("fav:"), brand_tip })
}

/// Decode an icon or photo and fit it in a square (an icon of 1-2 px is the "no icon" answer).
pub fn raster(bytes: &[u8]) -> Option<Raster> {
    let reader = || image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok();
    let (w, h) = reader()?.into_dimensions().ok()?;
    if w <= 2 || h <= 2 || w > 2048 || h > 2048 { return None; }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    let img = crate::picture::decode(bytes, limits).ok()?;
    let t = img.resize_to_fill(EDGE, EDGE, image::imageops::FilterType::Triangle).to_rgba8();
    Some(Raster::new(t))
}

/// The logo URL of a BIMI record ("v=BIMI1; l=https://…/logo.svg; a=…"); https only. The record
/// is read by `bimi::pick_record`, the one parse the sender logo and the verified badge share.
pub fn bimi_logo_url(record: &str) -> Option<String> {
    crate::bimi::pick_record(&[record.to_string()]).and_then(|r| r.logo_url).filter(|u| safe_https_host(u))
}

/// A logo URL named by a sender's DNS may only reach a public host by name: no IP literals,
/// no local or internal names, no other port, no credentials (no probing of the local network).
pub fn safe_https_host(u: &str) -> bool { safe_public_host(u, false) }

/// `safe_https_host`, and with `allow_http` plain http too (a certificate's CRL address is http).
pub fn safe_public_host(u: &str, allow_http: bool) -> bool {
    let Ok(url) = reqwest::Url::parse(u) else { return false };
    let scheme_ok = url.scheme() == "https" || (allow_http && url.scheme() == "http");
    if !scheme_ok || url.port().is_some() || !url.username().is_empty() || url.password().is_some() { return false; }
    // an IP literal (v6 in brackets, or all-numeric v4) is never a brand's logo host
    let Some(d) = url.host_str() else { return false };
    !d.starts_with('[') && d.parse::<std::net::IpAddr>().is_err() && valid_domain(d) && !d.split('.').all(|l| l.chars().all(|c| c.is_ascii_digit()))
}

/// TXT records of a name, through the system resolver.
#[cfg(windows)]
pub(crate) fn txt_records(name: &str) -> Result<Vec<String>, ()> {
    use windows::Win32::NetworkManagement::Dns::*;
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut head: *mut DNS_RECORDA = std::ptr::null_mut();
    let mut out = vec![];
    unsafe {
        let opts = DNS_QUERY_TREAT_AS_FQDN | DNS_QUERY_NO_MULTICAST;
        let status = DnsQuery_W(windows::core::PCWSTR(wide.as_ptr()), DNS_TYPE_TEXT, opts, None, &mut head, None);
        if status.0 != 0 {
            return match status.0 { 9003 | 9501 => Ok(out), _ => Err(()) };
        }
        let mut rec = head as *mut DNS_RECORDW;
        while !rec.is_null() {
            let r = &*rec;
            if r.wType == DNS_TYPE_TEXT.0 {
                let txt = &r.Data.TXT;
                let arr = std::ptr::addr_of!(txt.pStringArray).cast::<windows::core::PWSTR>();
                // a record split in several strings is one value (RFC 7208 §3.3 style)
                let joined: String = (0..txt.dwStringCount as usize).filter_map(|i| (*arr.add(i)).to_string().ok()).collect();
                out.push(joined);
            }
            rec = r.pNext;
        }
        DnsFree(Some(head as *const _), DnsFreeRecordList);
    }
    Ok(out)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn txt_records(name: &str) -> Result<Vec<String>, ()> { crate::platform::dns::txt(name) }

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) fn txt_records(_name: &str) -> Result<Vec<String>, ()> { Ok(vec![]) }

/// The host of the account's JMAP URL.
pub fn host_of(base: &str) -> String { reqwest::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default() }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roots_follow_public_and_private_suffixes() {
        assert_eq!(root_domain("mx.firm.com.pl"), "firm.com.pl");
        assert_eq!(root_domain("www.x.bel.tr"), "x.bel.tr");
        assert_eq!(root_domain("a.gov.vn"), "a.gov.vn");
        assert_eq!(root_domain("mail.me.duckdns.org"), "me.duckdns.org");
    }

    #[test]
    fn root_domains_and_validity() {
        assert_eq!(root_domain("newsletter.example.com"), "example.com");
        assert_eq!(root_domain("mail.shop.example.co.uk"), "example.co.uk");
        assert_eq!(root_domain("Example.COM."), "example.com");
        assert!(valid_domain("mail.example.org"));
        assert!(!valid_domain("localhost") && !valid_domain("printer.local") && !valid_domain("a..b") && !valid_domain("-x.com") && !valid_domain("x_y.com"));
    }

    #[test]
    fn candidate_order_follows_bulwark() {
        let all = Prefs { favicons: true, gravatar: true, in_junk: false };
        let c = candidates("Jane@News.Acme.org", Some("news.acme.org"), &all);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], "bimi:news.acme.org");
        assert!(c[1].starts_with("grav:"));
        assert_eq!(c[2], "fav:acme.org");
        // no logo without a DMARC pass for the From domain itself
        assert_eq!(candidates("a@x.acme.org", Some("acme.org"), &all).len(), 2);
        // personal providers get no favicon; off settings ask for nothing
        assert_eq!(candidates("a@gmail.com", None, &Prefs { favicons: true, ..Default::default() }), Vec::<String>::new());
        assert!(candidates("a@b.com", None, &Prefs::default()).is_empty());
        assert!(candidates("not-an-address", None, &all).is_empty());
    }

    #[test]
    fn fetch_gates_apply_before_contact_or_web_jobs() {
        use crate::trust::ContentPolicy::*;
        let mut sender = Sender { email: "a@b.com".into(), brand: Some("b.com".into()), junk: true, ..Default::default() };
        let mut access = Access { prefs: Prefs { favicons: true, ..Prefs::default() }, policy: Allow, trusted: vec![] };
        let never = |_, _| panic!("a fetch was queued");
        assert!(get_with(&sender, None, &Arc::new(access.clone()), false, || panic!("Junk gate must run first"), never, "").is_none());
        sender.junk = false;
        access.prefs.favicons = false;
        assert!(get_with(&sender, None, &Arc::new(access.clone()), false, || None, never, "").is_none());
        access.prefs.favicons = true;
        for policy in [Ask, Block] {
            access.policy = policy;
            assert!(get_with(&sender, None, &Arc::new(access.clone()), false, || None, never, "").is_none());
        }
        access.trusted.push(sender.email.clone());
        sender.junk = true;
        access.prefs.in_junk = true;
        assert!(get_with(&sender, None, &Arc::new(access.clone()), true, || None, never, "").is_none(), "wait for the address book");
        let started = RefCell::new(vec![]);
        get_with(&sender, None, &Arc::new(access), false, || None, |key, _| { started.borrow_mut().push(key); true }, "");
        assert_eq!(*started.borrow(), vec!["bimi:b.com"]);
    }

    #[test]
    fn contact_photo_is_first_even_when_remote_images_are_blocked() {
        let photo = ContactPhoto::new("account", &json!({"blobId":"photo"}));
        let sender = Sender { email: "a@b.com".into(), ..Default::default() };
        let access = Access { prefs: Prefs::default(), policy: crate::trust::ContentPolicy::Block, trusted: vec![] };
        let started = RefCell::new(vec![]);
        let got = get_with(&sender, None, &Arc::new(access), false, || Some((photo.clone(), None)), |key, src| {
            assert!(matches!(src, Source::Contact { .. }));
            started.borrow_mut().push(key);
            true
        }, "");
        assert!(got.is_none());
        assert_eq!(*started.borrow(), vec![photo.key]);
    }

    #[test]
    fn contacts_with_the_same_sender_address_keep_photos_in_their_source_accounts() {
        crate::contacts::set_client(None);
        let card = |account: &str, name: &str, blob: &str| json!({
            "_acc":account,"id":account,"name":{"full":name},
            "emails":{"e":{"address":"sender@example.test"}},
            "media":{"m":{"kind":"photo","blobId":blob}}
        });
        crate::contacts::install(vec![], vec![card("primary","Zed","primary-photo"), card("shared","Ada","shared-photo")]);
        let primary = crate::contacts::sender_photo("primary", "sender@example.test").unwrap();
        let shared = crate::contacts::sender_photo("shared", "SENDER@example.test").unwrap();
        assert_eq!(primary.media["blobId"], "primary-photo");
        assert_eq!(shared.media["blobId"], "shared-photo");
        assert!(crate::contacts::sender_photo("other", "sender@example.test").is_none());
    }

    #[test]
    fn personal_sender_photos_use_primary_contacts_even_when_mail_has_a_different_id() {
        use crate::contacts;
        contacts::set_client(None);
        let mut c = crate::jmap::Client::fake("https://mail.example.test", "mail", &[contacts::CAP], |_| panic!("local lookup"));
        c.session["primaryAccounts"][contacts::CAP] = json!("contacts");
        c.set_live_session(json!({"primaryAccounts":{(contacts::CAP):"contacts"},"accounts":{
            "contacts":{"accountCapabilities":{(contacts::CAP):{}}}, "shared":{"accountCapabilities":{(contacts::CAP):{}}}
        }}));
        contacts::install(vec![], ["mail", "contacts", "shared"].into_iter().map(|id| json!({
            "id":id, "_acc":id, "emails":{"e":{"address":"sender@example.test"}},
            "media":{"m":{"kind":"photo","blobId":id}}
        })).collect());
        let photo = |source| sender_contact_photo(Some(&c), source, "sender@example.test").unwrap().media["blobId"].clone();
        assert_eq!(photo(None), "contacts");
        assert_eq!(photo(Some("shared")), "shared");
        c.set_live_session(json!({"accounts":{"contacts":{"accountCapabilities":{}}, "shared":{"accountCapabilities":{}}}}));
        assert!(sender_contact_photo(Some(&c), None, "sender@example.test").is_none());
        assert!(sender_contact_photo(Some(&c), Some("shared"), "sender@example.test").is_none());
    }

    #[test]
    fn gravatar_hash_is_sha256_of_the_normalised_address() {
        assert_eq!(gravatar_hash(" Test@Example.com "), gravatar_hash("test@example.com"));
        assert_eq!(gravatar_hash("test@example.com").len(), 64);
    }

    static GEN_LOCK: Mutex<()> = Mutex::new(());

    /// The hash memo keeps a session's senders: it must not grow with every address ever seen, and
    /// signing out must not leave the previous account's senders in memory.
    #[test]
    fn hash_memo_is_bounded_and_forgotten_on_sign_out() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        forget_memory();
        assert_eq!(hash_cache_len(), 0);
        assert_eq!(gravatar_hash_cached(" Alice@Example.test "), gravatar_hash("alice@example.test"));
        assert_eq!(hash_cache_len(), 1);
        // the same address in other case is the same entry
        assert_eq!(gravatar_hash_cached("alice@EXAMPLE.test"), gravatar_hash("alice@example.test"));
        assert_eq!(hash_cache_len(), 1);
        forget_memory();
        assert_eq!(hash_cache_len(), 0);
        // sign-out clears it too (cancel_pending is what main.rs calls)
        gravatar_hash_cached("bob@example.test");
        assert_eq!(hash_cache_len(), 1);
        cancel_pending();
        assert_eq!(hash_cache_len(), 0);
        // past the cap the memo starts over instead of holding every sender of the session
        for i in 0..HASH_CACHE_MAX { gravatar_hash_cached(&format!("s{i}@example.test")); }
        assert_eq!(hash_cache_len(), HASH_CACHE_MAX);
        assert_eq!(gravatar_hash_cached("one-more@example.test"), gravatar_hash("one-more@example.test"));
        assert_eq!(hash_cache_len(), 1);
    }

    #[test]
    fn bimi_records_and_dmarc() {
        assert_eq!(bimi_logo_url("v=BIMI1; l=https://x.com/l.svg; a=https://x.com/c.pem").as_deref(), Some("https://x.com/l.svg"));
        assert_eq!(bimi_logo_url("v=BIMI1; l=http://x.com/l.svg"), None);
        assert_eq!(bimi_logo_url("v=spf1 include:x"), None);
        assert_eq!(host_of("https://mail.mine.org:443/jmap"), "mail.mine.org");
        // logo URLs only to public names
        for bad in ["https://10.0.0.5/l.svg", "https://localhost/l.svg", "https://[::1]/l.svg", "https://x.local/l.svg", "https://a.com:8443/l.svg", "https://u:p@a.com/l.svg", "https://127.0.0.1/x"] {
            assert!(!safe_https_host(bad), "{bad}");
            assert_eq!(bimi_logo_url(&format!("v=BIMI1; l={bad}")), None);
        }
        assert!(safe_https_host("https://brand.example.com/logo.svg"));
    }

    #[test]
    fn idle_worker_is_counted_out_under_the_queue_lock() {
        let mut w = (VecDeque::new(), 1);
        assert!(take_job(&mut w).is_none());
        assert_eq!(w.1, 0);
    }

    #[test]
    fn rasters_fit_a_square_and_reject_pixels() {
        let mut png = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(32, 16, image::Rgba([1, 2, 3, 255])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let b = raster(&png).unwrap();
        assert_eq!((b.width(), b.height()), (EDGE, EDGE));
        let mut dot = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1)).write_to(&mut std::io::Cursor::new(&mut dot), image::ImageFormat::Png).unwrap();
        assert!(raster(&dot).is_none());
    }

    /// A one-shot local HTTP server: answers each connection with the next canned response.
    fn serve(responses: Vec<Vec<u8>>) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for r in responses {
                let Ok((mut c, _)) = l.accept() else { return };
                let mut buf = [0u8; 2048];
                let _ = c.read(&mut buf);
                let _ = c.write_all(&r);
            }
        });
        format!("http://{addr}/avatar")
    }

    fn http_reply(status: &str, ct: &str, body: &[u8]) -> Vec<u8> {
        let head = ["HTTP/1.1 ".to_string() + status, format!("Content-Type: {ct}"), format!("Content-Length: {}", body.len()), "Connection: close".into(), String::new(), String::new()];
        let mut r = head.join("\r\n").into_bytes();
        r.extend_from_slice(body);
        r
    }

    #[test]
    fn an_unknown_key_is_marked_pending_and_started_once() {
        // regression: the first unknown key used to panic with "RefCell already borrowed"
        let started = RefCell::new(vec![]);
        let start = |renew: bool| { assert!(!renew); started.borrow_mut().push("grav:aa".to_string()); true };
        assert!(matches!(look("grav:aa", start), Look::Pending));
        assert!(matches!(look("grav:aa", start), Look::Pending));
        assert_eq!(*started.borrow(), vec!["grav:aa".to_string()]);
        seed("grav:aa", None);
        assert!(matches!(look("grav:aa", |_| panic!("not again")), Look::Missing));
        seed("grav:aa", Some(solid_pic()));
        assert!(matches!(look("grav:aa", |_| panic!("not again")), Look::Ready(_)));
        SLOTS.with(|s| s.borrow_mut().insert("grav:aa".into(), Slot::Answer {
            pic: None, fresh_until: Instant::now(), hard_end: None, renewing: false,
        }));
        assert!(matches!(look("grav:aa", start), Look::Pending));
        assert_eq!(started.borrow().len(), 2);
    }

    fn seed(key: &str, pic: Option<Pic>) {
        SLOTS.with(|s| s.borrow_mut().insert(key.into(), Slot::Answer {
            pic, fresh_until: Instant::now() + NEGATIVE_TTL, hard_end: None, renewing: false,
        }));
    }

    fn solid_pic() -> Pic {
        Pic { image: Arc::new(image::RgbaImage::new(1, 1)), logo: false, brand_tip: None }
    }

    #[test]
    fn gravatar_on_asks_for_the_photo_once_and_falls_back_to_initials() {
        let access = Arc::new(Access { prefs: Prefs { gravatar: true, ..Prefs::default() }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] });
        let sender = Sender { email: "jane@example.test".into(), ..Default::default() };
        let started = RefCell::new(vec![]);
        let go = || get_with(&sender, None, &access, false, || None, |k, _| { started.borrow_mut().push(k); true }, "");
        assert!(go().is_none());
        assert!(go().is_none());
        assert_eq!(*started.borrow(), vec![format!("grav:{}", gravatar_hash("jane@example.test"))]);
        // no photo for this address: no picture, and no other candidate is asked for
        seed(&started.borrow()[0], None);
        assert!(go().is_none());
        assert_eq!(started.borrow().len(), 1);
        // a photo that arrived is returned
        seed(&started.borrow()[0], Some(solid_pic()));
        assert!(go().is_some_and(|pic| !pic.logo));
    }

    #[test]
    fn a_panic_in_avatar_code_is_contained() {
        assert_eq!(guarded(|| 7), Some(7));
        assert!(guarded(|| -> u8 { panic!("boom") }).is_none());
    }

    #[test]
    fn answers_from_the_gravatar_server_are_classified() {
        let mut png = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(128, 128, image::Rgba([9, 8, 7, 255])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let url = serve(vec![
            http_reply("404 Not Found", "text/plain", b"Not Found"),
            http_reply("500 Internal Server Error", "text/plain", b"oops"),
            http_reply("429 Too Many Requests", "text/plain", b"slow down"),
            http_reply("302 Found", "text/plain", b"moved"),
            http_reply("200 OK", "text/html", b"<html>not a picture at all</html>"),
            http_reply("200 OK", "image/png", &vec![0u8; MAX_BYTES + 10]),
            http_reply("200 OK", "image/png", b"x"),
            http_reply("200 OK", "image/png", &png),
        ]);
        let miss = |r: Result<(Vec<u8>, String), Miss>| r.unwrap_err();
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // 404: no photo, cached as missing
        assert_eq!(miss(get_capped(&url)), Miss::Transient);
        assert_eq!(miss(get_capped(&url)), Miss::Transient);
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // redirects are not followed
        // an HTML body comes through the download, and the decoder turns it down
        let (html, _) = get_capped(&url).unwrap();
        assert!(decode("grav:x", &Meta::default(), &html).is_none());
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // over the cap
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // too small to be an image
        let (bytes, ct) = get_capped(&url).unwrap();
        assert_eq!(ct, "image/png");
        assert!(decode("grav:x", &Meta::default(), &bytes).is_some_and(|b| b.image.dimensions() == (EDGE, EDGE)));
        // a refused connection is a passing failure
        assert_eq!(miss(get_capped("http://127.0.0.1:9/avatar")), Miss::Transient);
    }

    #[test]
    fn undecodable_bytes_give_no_picture() {
        assert!(decode("grav:x", &Meta::default(), &[]).is_none());
        assert!(decode("grav:x", &Meta::default(), b"GIF89a-but-not-really").is_none());
        assert!(decode("fav:example.com", &Meta::default(), &[0u8; 64]).is_none());
        // a truncated PNG
        let mut png = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(16, 16)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png.truncate(png.len() / 2);
        assert!(decode("grav:x", &Meta::default(), &png).is_none());
        let mut huge = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(4096, 3)).write_to(&mut std::io::Cursor::new(&mut huge), image::ImageFormat::Png).unwrap();
        assert!(decode("grav:x", &Meta::default(), &huge).is_none());
    }

    #[test]
    fn safe_mode_turns_the_network_pictures_off() {
        let mut m = serde_json::Map::new();
        m.insert("senderFavicons".into(), json!(true));
        m.insert("gravatarAvatars".into(), json!(true));
        m.insert("showAvatarsInJunk".into(), json!(true));
        let on = Prefs::from_settings(&m, false);
        assert!(on.favicons && on.gravatar && on.any());
        let safe = Prefs::from_settings(&m, true);
        assert!(!safe.favicons && !safe.gravatar && !safe.any());
        assert!(safe.in_junk);
    }

    #[test]
    fn an_undecodable_bimi_logo_is_no_logo() {
        let ok = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
        let r = svg_raster(ok).expect("a valid logo draws");
        assert_eq!((r.width(), r.height()), (EDGE, EDGE));
        assert!(svg_raster(b"<html>not a logo</html>").is_none());
        let external = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><image href="file:///photo.png"/></svg>"#;
        assert!(svg_raster(external).is_none());
        let deep = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">{}{}</svg>"#, "<g>".repeat(40), "</g>".repeat(40));
        assert!(svg_raster(deep.as_bytes()).is_none());
    }

    #[test]
    fn svg_gradients_only_link_inside_the_document_and_render_work_is_bounded() {
        let logo = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="64" height="64">
            <defs><linearGradient id="base"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
            <linearGradient id="copy" xlink:href="#base"/></defs>
            <rect width="64" height="64" fill="url(#copy)"/></svg>"##;
        let r = svg_raster(logo).unwrap();
        assert_ne!(r.get_pixel(0, 0), r.get_pixel(63, 0));
        let remote = std::str::from_utf8(logo).unwrap().replace("#base", "https://example.test/paint.svg#base");
        assert!(svg_raster(remote.as_bytes()).is_none());
        let complex = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">{}</svg>"#,
            r#"<circle cx="32" cy="32" r="28"/>"#.repeat(200));
        assert!(svg_raster(complex.as_bytes()).is_none());
    }

    #[test]
    fn large_contact_photos_become_png_thumbnails() {
        let mut raw = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_pixel(2300, 150, image::Rgba([20, 40, 60, 255]))
            .write_to(&mut raw, image::ImageFormat::Png).unwrap();
        assert!(raster(raw.get_ref()).is_none(), "web dimensions still capped");
        let png = contact_png(raw.get_ref()).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().to_rgba8().dimensions(), (64, 64));
        assert!(png.len() < raw.get_ref().len());
    }

    #[test]
    fn dmarc_failure_uses_initials_even_with_a_cached_favicon() {
        let access = Arc::new(Access {
            prefs: Prefs { favicons: true, ..Prefs::default() },
            policy: crate::trust::ContentPolicy::Allow, trusted: vec![],
        });
        let mut sender = Sender { email: "billing@brand.example.test".into(), ..Default::default() };
        let key = "fav:example.test";
        let pic = Pic { image: Arc::new(image::RgbaImage::new(1, 1)), logo: true, brand_tip: None };
        SLOTS.with(|s| s.borrow_mut().insert(key.into(), Slot::Answer {
            pic: Some(pic), fresh_until: Instant::now() + POSITIVE_TTL, hard_end: None, renewing: false,
        }));
        let never = |_, _| panic!("DMARC failed");
        assert!(get_with(&sender, None, &access, false, || None, never, "").is_some());
        sender.failed_dmarc = true;
        let contact = || panic!("contact cannot vouch for a sender with failed DMARC");
        assert!(get_with(&sender, None, &access, false, contact, never, "").is_none());
        sender.failed_dmarc = false;
        let result = crate::auth::SenderAuth { failed_dmarc: true, brand: None };
        assert!(get_with(&sender, Some(&result), &access, false, contact, never, "").is_none());
    }

    #[test]
    fn access_reuses_the_same_snapshot() {
        let prefs = Arc::new(serde_json::Map::new());
        let mut memo = None;
        let a = Access::memo(&mut memo, prefs.clone(), 1, false);
        let b = Access::memo(&mut memo, prefs.clone(), 1, false);
        assert!(Arc::ptr_eq(&a, &b));
        let c = Access::memo(&mut memo, prefs, 2, false);
        assert!(!Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn scrolling_prunes_old_requests_and_takes_newest_first() {
        let access = Access::memo(&mut None, Arc::new(serde_json::Map::new()), 1, false);
        let job = |key: &str| Job {
            key: key.into(), generation: 0, source: Source::Web { demo: true, access: access.clone(), renew: false },
        };
        let mut queue = (VecDeque::from([
            job("scrolled-out"),
            Job { key: "acct/sources:save".into(), generation: 0, source: Source::SaveSources { scope: "acct".into(), entries: HashMap::new() } },
            job("reader"),
            job("next row"),
        ]), 1);
        let visible = ["reader", "next row"].map(|k| HashSet::from([k.into()]));
        let mut dropped = vec![];
        retain_wanted(&mut queue.0, &visible, |key| dropped.push(key.to_owned()));
        assert_eq!(dropped, ["scrolled-out"]);
        assert_eq!(take_job(&mut queue).unwrap().key, "next row");
        assert_eq!(take_job(&mut queue).unwrap().key, "reader");
        assert_eq!(take_job(&mut queue).unwrap().key, "acct/sources:save");
        // Cancelling a pruned renewal keeps the old picture in memory and clears renewing.
        let mut slots = HashMap::from([
            ("pending".into(), Slot::Pending),
            ("kept".into(), Slot::Answer { pic: Some(solid_pic()), fresh_until: Instant::now(), hard_end: None, renewing: true }),
        ]);
        cancel_slot(&mut slots, "pending");
        cancel_slot(&mut slots, "kept");
        assert!(!slots.contains_key("pending"));
        assert!(matches!(slots.get("kept"), Some(Slot::Answer { pic: Some(_), renewing: false, .. })));
    }

    #[test]
    fn disk_entries_expire_and_corruption_is_a_cache_miss() {
        let dir = std::env::temp_dir().join(format!("mdmail-avatar-ttl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("picture");
        let mut png = vec![];
        image::RgbaImage::new(16, 16).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut raw = b"{}\n".to_vec();
        raw.extend_from_slice(&png);
        std::fs::write(&path, raw).unwrap();
        let modified = || std::fs::metadata(&path).unwrap().modified().unwrap();
        let now = modified();
        let fresh = cached(&path, "grav:x", MAX_BYTES, now + POSITIVE_TTL - Duration::from_secs(1)).unwrap();
        assert!(fresh.pic.is_some() && !fresh.stale);
        let stale = cached(&path, "grav:x", MAX_BYTES, now + POSITIVE_TTL).unwrap();
        assert!(stale.pic.is_some() && stale.stale);
        assert!(cached(&path, "grav:x", MAX_BYTES, now + IDLE_TTL).is_none());
        std::fs::write(&path, b"{}\nnot a picture").unwrap();
        assert!(cached(&path, "grav:x", MAX_BYTES, modified()).is_none());
        std::fs::write(&path, []).unwrap();
        let now = modified();
        assert!(cached(&path, "grav:x", MAX_BYTES, now).unwrap().pic.is_none());
        assert!(cached(&path, "grav:x", MAX_BYTES, now + NEGATIVE_TTL).is_none());
        let expires = 1_800_000_000;
        let meta = Meta { brand_tip: Some("Verified".into()), expires: Some(expires), fetched: None };
        let end = SystemTime::UNIX_EPOCH + Duration::from_secs(expires as u64);
        assert_eq!(ttl("bimi:x", &meta, Duration::ZERO, end - Duration::from_secs(1)), Duration::from_secs(1));
        assert_eq!(ttl("bimi:x", &meta, Duration::ZERO, end), Duration::ZERO);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn demo_fixtures_exercise_the_same_decoders() {
        let (meta, svg) = demo_download("bimi", crate::ui::demo_senders::BRAND).unwrap();
        let logo = decode("bimi:brand.example.test", &meta, &svg).unwrap();
        assert!(logo.logo && logo.brand_tip.unwrap().contains("Example Brand"));
        let hash = gravatar_hash(crate::ui::demo_senders::GRAVATAR);
        let (meta, png) = demo_download("grav", &hash).unwrap();
        assert!(!decode("grav:x", &meta, &png).unwrap().logo);
    }

    #[test]
    fn public_resolver_excludes_local_and_transition_addresses() {
        for ip in ["127.0.0.1", "10.0.0.1", "169.254.169.254", "::1", "fe80::1", "::ffff:127.0.0.1", "2002:7f00:1::1"] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700::1111"] { assert!(public_ip(ip.parse().unwrap()), "{ip}"); }
    }

    fn test_png(rgba: [u8; 4]) -> Vec<u8> {
        let mut png = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(16, 16, image::Rgba(rgba)))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    }

    fn test_svg(color: &str) -> Vec<u8> {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" width="10" height="10"><rect width="10" height="10" fill="{color}"/></svg>"#).into_bytes()
    }

    fn write_cached_pic(root: &Path, scope: &str, key: &str, meta: &Meta, bytes: &[u8], mtime: SystemTime) {
        let p = disk::path(root, scope, key);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut raw = serde_json::to_vec(&json!({
            "tip": meta.brand_tip, "expires": meta.expires, "fetched": meta.fetched,
        })).unwrap();
        raw.push(b'\n');
        raw.extend_from_slice(bytes);
        std::fs::write(&p, raw).unwrap();
        std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_modified(mtime).unwrap();
    }

    fn temp_avatar_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mdmail-avatar-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn clear_local_cache() {
        SLOTS.with(|s| s.borrow_mut().clear());
        SOURCES.with(|m| m.borrow_mut().clear());
        forget_hashes();
    }

    #[test]
    fn expired_picture_keeps_showing_while_renewing_and_updates_when_done() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("expired-renew");
        let scope = account_scope("acct-renew");
        let now = SystemTime::now();
        let old_time = now - POSITIVE_TTL - Duration::from_secs(3600);
        let old_meta = Meta { fetched: Some(now_unix_secs(old_time)), ..Default::default() };
        let key = "fav:acme.test";
        write_cached_pic(&root, &scope, key, &old_meta, &test_png([10, 20, 30, 255]), old_time);

        let sender = Sender { email: "news@acme.test".into(), ..Default::default() };
        let access = Arc::new(Access { prefs: Prefs { favicons: true, ..Prefs::default() }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] });
        warm_in(&root, [&sender], false, &access, false, None, &scope, Duration::from_secs(5), now);

        // First paint shows the expired picture and queues exactly one renewal.
        let started = RefCell::new(vec![]);
        let shown = get_with(&sender, None, &access, false, || None, |k, s| {
            started.borrow_mut().push((k, matches!(s, Source::Web { renew: true, .. })));
            true
        }, &scope).expect("expired picture stays visible");
        assert_eq!(shown.image.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(*started.borrow(), vec![(scoped(&scope, key), true)]);

        // A second paint while renewing keeps showing it without starting another request.
        let again = get_with(&sender, None, &access, false, || None, |_, _| panic!("already renewing"), &scope).unwrap();
        assert_eq!(again.image.get_pixel(0, 0).0, [10, 20, 30, 255]);

        // Renewal finishes with a new picture: disk and memory both update.
        let gen = GEN.load(Ordering::SeqCst);
        let ans = fetch_with(&root, &scope, key, gen, true, now, &|| true, || Ok((Meta::default(), test_png([200, 100, 50, 255]))));
        assert!(SLOTS.with(|s| apply_answer(&mut s.borrow_mut(), scoped(&scope, key), WorkAnswer::Image(ans), Instant::now())));
        let updated = get_with(&sender, None, &access, false, || None, |_, _| panic!("now fresh"), &scope).unwrap();
        assert_eq!(updated.image.get_pixel(0, 0).0, [200, 100, 50, 255]);
        let on_disk = cached(&disk::path(&root, &scope, key), key, MAX_BYTES, SystemTime::now()).unwrap();
        assert!(!on_disk.stale && on_disk.pic.unwrap().image.get_pixel(0, 0).0 == [200, 100, 50, 255]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn offline_renewal_keeps_expired_picture_and_waits_retry_ttl() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("offline-keep");
        let scope = account_scope("acct-offline");
        let now = SystemTime::now();
        let old_time = now - POSITIVE_TTL - Duration::from_secs(60);
        let key = "fav:offline.test";
        write_cached_pic(&root, &scope, key, &Meta { fetched: Some(now_unix_secs(old_time)), ..Default::default() }, &test_png([40, 80, 120, 255]), old_time);

        let sender = Sender { email: "hi@offline.test".into(), ..Default::default() };
        let access = Arc::new(Access { prefs: Prefs { favicons: true, ..Prefs::default() }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] });
        warm_in(&root, [&sender], false, &access, false, None, &scope, Duration::from_secs(5), now);

        let starts = RefCell::new(0usize);
        let pic = get_with(&sender, None, &access, false, || None, |_, s| {
            assert!(matches!(s, Source::Web { renew: true, .. }));
            *starts.borrow_mut() += 1;
            true
        }, &scope).unwrap();
        assert_eq!(pic.image.get_pixel(0, 0).0, [40, 80, 120, 255]);
        assert_eq!(*starts.borrow(), 1);

        // Network failure during renewal keeps the file on disk and sets a RETRY_TTL cooldown.
        let gen = GEN.load(Ordering::SeqCst);
        let ans = fetch_with(&root, &scope, key, gen, true, now, &|| true, || Err(Miss::Transient));
        assert!(matches!(ans, FetchAnswer::KeepOld { retry } if retry == RETRY_TTL));
        let redraw = SLOTS.with(|s| apply_answer(&mut s.borrow_mut(), scoped(&scope, key), WorkAnswer::Image(ans), Instant::now()));
        assert!(!redraw, "keeping the same picture needs no redraw");
        assert!(disk::path(&root, &scope, key).metadata().unwrap().len() > 0, "disk file stays intact");

        // Subsequent paints keep showing it and do NOT retry before RETRY_TTL.
        let kept = get_with(&sender, None, &access, false, || None, |_, _| panic!("must wait RETRY_TTL"), &scope).unwrap();
        assert_eq!(kept.image.get_pixel(0, 0).0, [40, 80, 120, 255]);

        // Once RETRY_TTL passes, one more renewal attempt starts while still showing the old picture.
        SLOTS.with(|s| if let Some(Slot::Answer { fresh_until, .. }) = s.borrow_mut().get_mut(&scoped(&scope, key)) {
            *fresh_until = Instant::now();
        });
        let still = get_with(&sender, None, &access, false, || None, |_, s| {
            assert!(matches!(s, Source::Web { renew: true, .. }));
            *starts.borrow_mut() += 1;
            true
        }, &scope).unwrap();
        assert_eq!(still.image.get_pixel(0, 0).0, [40, 80, 120, 255]);
        assert_eq!(*starts.borrow(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn definitive_miss_on_renewal_removes_kept_picture_and_source() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("404-removes");
        let scope = account_scope("acct-404");
        let now = SystemTime::now();
        let old_time = now - POSITIVE_TTL - Duration::from_secs(60);
        let key = "fav:gone.test";
        write_cached_pic(&root, &scope, key, &Meta { fetched: Some(now_unix_secs(old_time)), ..Default::default() }, &test_png([90, 90, 90, 255]), old_time);

        let sender = Sender { email: "info@gone.test".into(), ..Default::default() };
        let access = Arc::new(Access { prefs: Prefs { favicons: true, ..Prefs::default() }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] });
        warm_in(&root, [&sender], false, &access, false, None, &scope, Duration::from_secs(5), now);
        assert_eq!(remembered_source(&scope, &sender.email).as_deref(), Some("fav"));
        assert!(get_with(&sender, None, &access, false, || None, |_, _| true, &scope).is_some());

        // 404 removes the old picture on disk (replaces with 0-byte miss) and hides it in memory.
        let gen = GEN.load(Ordering::SeqCst);
        let ans = fetch_with(&root, &scope, key, gen, true, now, &|| true, || Err(Miss::Definitive));
        assert!(SLOTS.with(|s| apply_answer(&mut s.borrow_mut(), scoped(&scope, key), WorkAnswer::Image(ans), Instant::now())));
        assert_eq!(disk::path(&root, &scope, key).metadata().unwrap().len(), 0);
        assert!(get_with(&sender, None, &access, false, || None, |_, _| panic!("cached as missing"), &scope).is_none());
        assert!(remembered_source(&scope, &sender.email).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bimi_logo_is_never_shown_past_cert_end_or_after_failed_check() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("bimi-limit");
        let scope = account_scope("acct-bimi");
        let now = SystemTime::now();
        let fetched = now - BIMI_TTL - Duration::from_secs(60);
        let cert_end = now + Duration::from_secs(3600);
        let key = "bimi:brand.example.test";
        let meta = Meta {
            brand_tip: Some("Verified".into()),
            expires: Some(now_unix_secs(cert_end)),
            fetched: Some(now_unix_secs(fetched)),
        };
        write_cached_pic(&root, &scope, key, &meta, &test_svg("red"), fetched);

        // Past BIMI_TTL (1 day) but before cert end: stale hit is shown while renewing.
        let hit = cached(&disk::path(&root, &scope, key), key, MAX_BYTES, now).unwrap();
        assert!(hit.stale && hit.pic.is_some() && hit.hard_end.is_some());

        // Past cert end: never read from disk, even though last-used is well under 60 days.
        assert!(cached(&disk::path(&root, &scope, key), key, MAX_BYTES, cert_end).is_none());
        assert!(cached(&disk::path(&root, &scope, key), key, MAX_BYTES, cert_end + Duration::from_secs(10)).is_none());

        // Warmed logo whose in-memory hard_end has passed is never shown either.
        let sender = Sender { email: "pay@brand.example.test".into(), brand: Some("brand.example.test".into()), ..Default::default() };
        let access = Arc::new(Access { prefs: Prefs { favicons: true, ..Prefs::default() }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] });
        warm_in(&root, [&sender], false, &access, false, None, &scope, Duration::from_secs(5), now);
        assert!(get_with(&sender, None, &access, false, || None, |_, _| true, &scope).is_some());
        // A suspend advances wall time while Instant can stand still.
        assert!(warm_key(&root, &scope, key, cert_end).is_none());
        SLOTS.with(|s| if let Some(Slot::Answer { hard_end, .. }) = s.borrow_mut().get_mut(&scoped(&scope, key)) {
            *hard_end = Some(SystemTime::now());
        });
        assert!(get_with(&sender, None, &access, false, || None, |_, _| true, &scope).is_none(), "expired cert hides logo in memory");

        // Failed BIMI check on renewal (Definitive miss) removes the logo from disk.
        let gen = GEN.load(Ordering::SeqCst);
        let ans = fetch_with(&root, &scope, key, gen, true, now, &|| true, || Err(Miss::Definitive));
        assert!(matches!(ans, FetchAnswer::Fresh { pic: None, .. }));
        assert_eq!(disk::path(&root, &scope, key).metadata().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gates_and_contact_priority_decide_before_kept_pictures_on_disk() {
        use crate::trust::ContentPolicy::*;
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("gates-kept");
        let scope = account_scope("acct-gates");
        let now = SystemTime::now();
        let meta = Meta { fetched: Some(now_unix_secs(now)), ..Default::default() };
        let email = "sender@corp.test";
        let fav_key = "fav:corp.test";
        let grav_key = format!("grav:{}", gravatar_hash(email));
        let bimi_key = "bimi:corp.test";
        let bimi_meta = Meta {
            brand_tip: Some("Corp".into()),
            expires: Some(now_unix_secs(now + Duration::from_secs(86400 * 10))),
            fetched: Some(now_unix_secs(now)),
        };
        write_cached_pic(&root, &scope, fav_key, &meta, &test_png([1, 2, 3, 255]), now);
        write_cached_pic(&root, &scope, &grav_key, &meta, &test_png([4, 5, 6, 255]), now);
        write_cached_pic(&root, &scope, bimi_key, &bimi_meta, &test_svg("blue"), now);
        let mut rec = HashMap::new();
        rec.insert(gravatar_hash(email), ("fav".into(), now_unix_secs(now)));
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &rec, now);

        let all_on = Arc::new(Access { prefs: Prefs { favicons: true, gravatar: true, in_junk: false }, policy: Allow, trusted: vec![] });
        let base_sender = Sender { email: email.into(), brand: Some("corp.test".into()), ..Default::default() };
        warm_in(&root, [&base_sender], false, &all_on, false, None, &scope, Duration::from_secs(5), now);
        let never = |_, _| panic!("no fetch when gated");

        // Baseline: kept favicon is ready (contacts_loading=true proves zero fetches and ready from disk).
        assert!(get_with(&base_sender, None, &all_on, true, || None, never, &scope).is_some());

        // 1. Junk decides first.
        let junk = Sender { junk: true, ..base_sender.clone() };
        assert!(get_with(&junk, None, &all_on, false, || panic!("junk before contact"), never, &scope).is_none());

        // 2. Failed DMARC decides first (both row flag and traced auth).
        let bad_dmarc = Sender { failed_dmarc: true, ..base_sender.clone() };
        assert!(get_with(&bad_dmarc, None, &all_on, false, || panic!("dmarc before contact"), never, &scope).is_none());
        let bad_auth = crate::auth::SenderAuth { failed_dmarc: true, brand: None };
        assert!(get_with(&base_sender, Some(&bad_auth), &all_on, false, || panic!("auth dmarc before contact"), never, &scope).is_none());

        // 3. Remote content policy (Ask / Block for untrusted sender) decides first.
        for policy in [Ask, Block] {
            let blocked = Arc::new(Access { prefs: all_on.prefs, policy, trusted: vec![] });
            assert!(get_with(&base_sender, None, &blocked, false, || None, never, &scope).is_none());
            assert!(get_with(&base_sender, None, &blocked, true, || None, never, &scope).is_none());
        }

        // 4. Favicon switch off hides kept favicon and remembered BIMI at once.
        let fav_off = Arc::new(Access { prefs: Prefs { favicons: false, gravatar: false, in_junk: false }, policy: Allow, trusted: vec![] });
        assert!(get_with(&base_sender, None, &fav_off, false, || None, never, &scope).is_none());
        assert!(get_with(&base_sender, None, &fav_off, true, || None, never, &scope).is_none());
        rec.insert(gravatar_hash(email), ("bimi".into(), now_unix_secs(now)));
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &rec, now);
        clear_local_cache();
        warm_in(&root, [&base_sender], false, &all_on, false, None, &scope, Duration::from_secs(5), now);
        assert_eq!(get_with(&base_sender, None, &all_on, true, || None, never, &scope).unwrap().brand_tip.as_deref(), Some("Corp"));
        assert!(get_with(&base_sender, None, &fav_off, false, || None, never, &scope).is_none());
        assert!(get_with(&base_sender, None, &fav_off, true, || None, never, &scope).is_none());

        // 5. Gravatar switch off hides kept Gravatar at once (even when warmed and remembered).
        rec.insert(gravatar_hash(email), ("grav".into(), now_unix_secs(now)));
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &rec, now);
        clear_local_cache();
        let grav_only = Arc::new(Access { prefs: Prefs { favicons: false, gravatar: true, in_junk: false }, policy: Allow, trusted: vec![] });
        warm_in(&root, [&base_sender], false, &grav_only, false, None, &scope, Duration::from_secs(5), now);
        assert!(get_with(&base_sender, None, &grav_only, true, || None, never, &scope).is_some());
        let grav_off = Arc::new(Access { prefs: Prefs { favicons: false, gravatar: false, in_junk: false }, policy: Allow, trusted: vec![] });
        assert!(get_with(&base_sender, None, &grav_off, false, || None, never, &scope).is_none());
        assert!(get_with(&base_sender, None, &grav_off, true, || None, never, &scope).is_none());

        // 6. Contact photo priority decides first, before any kept web picture.
        let photo = ContactPhoto::new("acct", &json!({"blobId": "c1"}));
        let started = RefCell::new(vec![]);
        let got = get_with(&base_sender, None, &grav_only, false, || Some((photo.clone(), None)), |k, s| {
            assert!(matches!(s, Source::Contact { .. }));
            started.borrow_mut().push(k);
            true
        }, &scope);
        assert!(got.is_none(), "must wait for contact photo, not fall back to kept web picture");
        assert_eq!(*started.borrow(), vec![scoped(&scope, &photo.key)]);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn remembered_source_is_read_first_after_restart_and_better_source_still_wins() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("remember-restart");
        let scope_a = account_scope("acct-a");
        let scope_b = account_scope("acct-b");
        let scope_c = account_scope("acct-c");
        let now = SystemTime::now();
        let meta = Meta { fetched: Some(now_unix_secs(now)), ..Default::default() };
        let sender = Sender { email: "news@acme.test".into(), brand: Some("acme.test".into()), ..Default::default() };
        let fav_key = "fav:acme.test";
        let grav_key = format!("grav:{}", gravatar_hash(&sender.email));
        let bimi_key = "bimi:acme.test";
        write_cached_pic(&root, &scope_a, fav_key, &meta, &test_png([11, 22, 33, 255]), now);
        // Account B has its own picture and remembered source on disk for the same sender.
        write_cached_pic(&root, &scope_b, &grav_key, &meta, &test_png([77, 88, 99, 255]), now);
        let mut rec_b = HashMap::new();
        rec_b.insert(gravatar_hash(&sender.email), ("grav".into(), now_unix_secs(now)));
        disk::save_sources(&root, &scope_b, GEN.load(Ordering::SeqCst), &rec_b, now);

        // Save remembered source ("fav") under account A and verify no email/domain leaks on disk.
        let mut rec = HashMap::new();
        rec.insert(gravatar_hash(&sender.email), ("fav".into(), now_unix_secs(now)));
        disk::save_sources(&root, &scope_a, GEN.load(Ordering::SeqCst), &rec, now);
        for entry in std::fs::read_dir(root.join(&scope_a)).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(!name.contains("acme") && !name.contains("news"), "file name leaked sender: {name}");
        }
        let raw_sources = std::fs::read_to_string(disk::sources_path(&root, &scope_a)).unwrap();
        assert!(!raw_sources.contains("acme") && !raw_sources.contains("news"), "sources record leaked sender");

        // Restart 1: zero-budget warm-up reads nothing; get_with reads remembered "fav" FIRST (not bimi/grav).
        clear_local_cache();
        let access = Arc::new(Access { prefs: Prefs { favicons: true, gravatar: true, in_junk: false }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] });
        warm_in(&root, [&sender], false, &access, false, None, &scope_a, Duration::ZERO, now);
        assert!(SLOTS.with(|s| s.borrow().is_empty()), "zero budget reads no picture files");
        // Load sources map (as worker LoadSources would) and check which key is started first.
        let loaded = disk::load_sources(&root, &scope_a, now);
        SOURCES.with(|m| m.borrow_mut().insert(scope_a.clone(), ScopeSources { entries: loaded, loaded: true, ..Default::default() }));
        let started = RefCell::new(vec![]);
        assert!(get_with(&sender, None, &access, false, || None, |k, _| { started.borrow_mut().push(k); true }, &scope_a).is_none());
        assert_eq!(*started.borrow(), vec![scoped(&scope_a, fav_key)], "remembered favicon must be read before bimi/grav");

        // Restart 2: pre-draw warm-up loads each account's own remembered picture before first paint.
        clear_local_cache();
        warm_in(&root, [&sender], false, &access, true, None, &scope_a, Duration::from_secs(5), now);
        warm_in(&root, [&sender], false, &access, true, None, &scope_b, Duration::from_secs(5), now);
        warm_in(&root, [&sender], false, &access, true, None, &scope_c, Duration::from_secs(5), now);
        let first_a = get_with(&sender, None, &access, true, || None, |_, _| panic!("no fetch while contacts load"), &scope_a)
            .expect("account A shows its own remembered favicon");
        assert!(first_a.logo && first_a.image.get_pixel(0, 0).0 == [11, 22, 33, 255]);
        let first_b = get_with(&sender, None, &access, true, || None, |_, _| panic!("no fetch while contacts load"), &scope_b)
            .expect("account B shows its own remembered gravatar");
        assert!(!first_b.logo && first_b.image.get_pixel(0, 0).0 == [77, 88, 99, 255]);
        assert!(get_with(&sender, None, &access, true, || None, |_, _| panic!("no fetch"), &scope_c).is_none());

        // Once contacts finish loading, the remembered favicon keeps showing while better source (BIMI) is probed.
        started.borrow_mut().clear();
        let shown = get_with(&sender, None, &access, false, || None, |k, _| { started.borrow_mut().push(k); true }, &scope_a).unwrap();
        assert_eq!(shown.image.get_pixel(0, 0).0, [11, 22, 33, 255]);
        assert_eq!(*started.borrow(), vec![scoped(&scope_a, bimi_key)]);

        // When BIMI arrives later, the better source wins and updates the remembered source to "bimi".
        let bimi_pic = decode(bimi_key, &Meta { brand_tip: Some("Acme".into()), expires: Some(now_unix_secs(now + Duration::from_secs(3600))), fetched: None }, &test_svg("green")).unwrap();
        SLOTS.with(|s| s.borrow_mut().insert(scoped(&scope_a, bimi_key), Slot::Answer {
            pic: Some(bimi_pic), fresh_until: Instant::now() + BIMI_TTL, hard_end: Some(SystemTime::now() + Duration::from_secs(3600)), renewing: false,
        }));
        let better = get_with(&sender, None, &access, false, || None, |_, _| panic!("bimi already ready"), &scope_a).unwrap();
        assert_eq!(better.brand_tip.as_deref(), Some("Acme"));
        assert_eq!(remembered_source(&scope_a, &sender.email).as_deref(), Some("bimi"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sign_out_and_refresh_remove_remembered_source_record() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = temp_avatar_root("signout-sources");
        let root = config.join("avatars");
        let scope_a = account_scope("user-a\nmail-a");
        let scope_b = account_scope("user-b\nmail-b");
        let now = SystemTime::now();
        let mut rec = HashMap::new();
        rec.insert(gravatar_hash("x@example.test"), ("fav".into(), now_unix_secs(now)));
        let gen = GEN.load(Ordering::SeqCst);
        disk::save_sources(&root, &scope_a, gen, &rec, now);
        disk::save_sources(&root, &scope_b, gen, &rec, now);
        assert!(disk::sources_path(&root, &scope_a).is_file());
        assert!(disk::sources_path(&root, &scope_b).is_file());

        // Single-account sign-out removes account A's sources record and leaves account B's.
        let roots = crate::signout::Roots {
            config: config.clone(),
            temp: config.join("tmp"),
            print: config.join("print"),
            webview: config.join("wv"),
            legacy_webview: None,
            other_profiles: vec![],
        };
        let who = crate::signout::Who {
            user: "user-a".into(),
            owner: None,
            avatar_scope: Some(scope_a.clone()),
            last: false,
            webview_live: false,
        };
        let report = crate::signout::wipe_with(&roots, &who, &crate::signout::remove_any, 1, Duration::ZERO);
        assert!(report.pending.is_empty());
        assert!(!disk::sources_path(&root, &scope_a).exists());
        assert!(disk::sources_path(&root, &scope_b).is_file());

        // A stale pre-sign-out generation cannot recreate the sources record after signed_out().
        signed_out();
        disk::save_sources(&root, &scope_a, gen, &rec, now);
        assert!(!disk::sources_path(&root, &scope_a).exists());

        // "Refresh sender icons" removes the remaining account's sources record too.
        let ref_report = refresh(&config);
        assert!(ref_report.kept.is_empty());
        assert!(!disk::sources_path(&root, &scope_b).exists());
        let _ = std::fs::remove_dir_all(config);
    }

    #[test]
    fn removed_or_changed_contact_photo_clears_remembered_contact_record() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("contact-gone");
        let scope = account_scope("acct-contact");
        let now = SystemTime::now();
        let meta = Meta { fetched: Some(now_unix_secs(now)), ..Default::default() };
        let old_photo = ContactPhoto::new("acct", &json!({"blobId": "old-blob"}));
        let new_photo = ContactPhoto::new("acct", &json!({"blobId": "new-blob"}));
        let sender = Sender { email: "friend@example.test".into(), ..Default::default() };
        write_cached_pic(&root, &scope, &old_photo.key, &meta, &test_png([50, 60, 70, 255]), now);
        let mut rec = HashMap::new();
        rec.insert(gravatar_hash(&sender.email), (old_photo.key.clone(), now_unix_secs(now)));
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &rec, now);

        // Start 1: while contacts load, the remembered contact photo shows (even with web pictures off).
        let web_off = Arc::new(Access { prefs: Prefs::default(), policy: crate::trust::ContentPolicy::Block, trusted: vec![] });
        warm_in(&root, [&sender], false, &web_off, true, None, &scope, Duration::from_secs(5), now);
        assert!(get_with(&sender, None, &web_off, true, || None, |_, _| panic!("no fetch"), &scope).is_some());

        // Contacts finish loading without the photo: remembered contact record is cleared.
        assert!(get_with(&sender, None, &web_off, false, || None, |_, _| panic!("no fetch"), &scope).is_none());
        assert!(remembered_source(&scope, &sender.email).is_none());
        let entries = SOURCES.with(|m| m.borrow().get(&scope).map(|s| s.entries.clone()).unwrap_or_default());
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &entries, now);

        // Next start: nothing flashes while contacts load.
        clear_local_cache();
        warm_in(&root, [&sender], false, &web_off, true, None, &scope, Duration::from_secs(5), now);
        assert!(get_with(&sender, None, &web_off, true, || None, |_, _| panic!("no fetch"), &scope).is_none());

        // A changed contact photo also drops the old remembered key before the new photo arrives.
        rec.insert(gravatar_hash(&sender.email), (old_photo.key.clone(), now_unix_secs(now)));
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &rec, now);
        clear_local_cache();
        warm_in(&root, [&sender], false, &web_off, true, None, &scope, Duration::from_secs(5), now);
        assert!(get_with(&sender, None, &web_off, false, || Some((new_photo.clone(), None)), |_, _| true, &scope).is_none());
        assert!(remembered_source(&scope, &sender.email).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_shared_accounts_row_leaves_the_remembered_contact_photo_alone() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("contact-shared");
        let scope = account_scope("acct-contact-shared");
        let now = SystemTime::now();
        let meta = Meta { fetched: Some(now_unix_secs(now)), ..Default::default() };
        let photo = ContactPhoto::new("acct", &json!({"blobId": "own-blob"}));
        let sender = Sender { email: "friend@example.test".into(), ..Default::default() };
        write_cached_pic(&root, &scope, &photo.key, &meta, &test_png([50, 60, 70, 255]), now);
        let mut rec = HashMap::new();
        rec.insert(gravatar_hash(&sender.email), (photo.key.clone(), now_unix_secs(now)));
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &rec, now);
        let web_off = Arc::new(Access { prefs: Prefs::default(), policy: crate::trust::ContentPolicy::Block, trusted: vec![] });
        warm_in(&root, [&sender], false, &web_off, true, None, &scope, Duration::from_secs(5), now);
        let never = |_: String, _: Source| -> bool { panic!("no fetch") };

        // while contacts load, the own book's row shows it; the shared account's row does not
        assert!(get_with_book(&sender, None, &web_off, true, true, true, || None, never, &scope).is_some());
        assert!(get_with_book(&sender, None, &web_off, true, true, false, || None, never, &scope).is_none());
        // loaded: the shared account has no photo for the sender, which must not clear the own book's record
        assert!(get_with_book(&sender, None, &web_off, false, true, false, || None, never, &scope).is_none());
        assert_eq!(remembered_source(&scope, &sender.email).as_deref(), Some(photo.key.as_str()));
        assert!(get_with_book(&sender, None, &web_off, true, true, true, || None, never, &scope).is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn hints_gate_warmed_kept_pictures_and_avoid_extra_trace_when_web_is_off() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("hint-gates");
        let scope = account_scope("acct-hints");
        let now = SystemTime::now();
        let meta = Meta { fetched: Some(now_unix_secs(now)), ..Default::default() };
        let email = "billing@brand.test";
        let fav_key = "fav:brand.test";
        write_cached_pic(&root, &scope, fav_key, &meta, &test_png([12, 34, 56, 255]), now);
        let mut rec = HashMap::new();
        rec.insert(gravatar_hash(email), ("fav".into(), now_unix_secs(now)));
        disk::save_sources(&root, &scope, GEN.load(Ordering::SeqCst), &rec, now);

        let web_on = Arc::new(Access { prefs: Prefs { favicons: true, ..Prefs::default() }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] });
        let clean = Sender { email: email.into(), ..Default::default() };
        warm_in(&root, [&clean], false, &web_on, true, None, &scope, Duration::from_secs(5), now);

        // fail_hint with a warmed kept picture during contacts_loading: must trace and hide until confirmed clean.
        let fail_row = Sender { email: email.into(), fail_hint: true, ..Default::default() };
        let traced = RefCell::new(0usize);
        let never = |_, _| panic!("no fetch");
        assert!(resolve_with_hints(&fail_row, &web_on, true, true, true, None, || { *traced.borrow_mut() += 1; None }, never, &scope).is_none());
        assert_eq!(*traced.borrow(), 1);
        let dmarc_bad = crate::auth::SenderAuth { failed_dmarc: true, brand: None };
        assert!(resolve_with_hints(&fail_row, &web_on, true, true, true, None, || Some(dmarc_bad.clone()), never, &scope).is_none());
        let dmarc_ok = crate::auth::SenderAuth { failed_dmarc: false, brand: None };
        assert!(resolve_with_hints(&fail_row, &web_on, true, true, true, None, || Some(dmarc_ok.clone()), never, &scope).is_some());

        // fail_hint with web pictures OFF and no kept contact photo: must NOT start a sender_trace during contacts_loading.
        let web_off = Arc::new(Access { prefs: Prefs::default(), policy: crate::trust::ContentPolicy::Ask, trusted: vec![] });
        assert!(resolve_with_hints(&fail_row, &web_off, true, true, true, None, || panic!("no trace when nothing can show"), never, &scope).is_none());

        // pass_hint pending falls back to the warmed kept picture without queuing lower-priority fetches.
        let pass_row = Sender { email: email.into(), pass_hint: true, ..Default::default() };
        let kept = resolve_with_hints(&pass_row, &web_on, false, true, true, None, || None, never, &scope)
            .expect("pass_hint pending keeps showing warmed favicon");
        assert_eq!(kept.image.get_pixel(0, 0).0, [12, 34, 56, 255]);
        // Once pass_hint resolves with brand, BIMI is probed while still showing the kept favicon.
        let started = RefCell::new(vec![]);
        let with_brand = crate::auth::SenderAuth { failed_dmarc: false, brand: Some("brand.test".into()) };
        let shown = resolve_with_hints(&pass_row, &web_on, false, true, true, None, || Some(with_brand.clone()), |k, _| { started.borrow_mut().push(k); true }, &scope).unwrap();
        assert_eq!(shown.image.get_pixel(0, 0).0, [12, 34, 56, 255]);
        assert_eq!(*started.borrow(), vec![scoped(&scope, "bimi:brand.test")]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn forget_slots_recovers_in_flight_source_load_and_save() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let scope_loading = account_scope("acct-loading");
        let scope_saving = account_scope("acct-saving");
        let now = Instant::now();
        SOURCES.with(|m| {
            let mut m = m.borrow_mut();
            m.insert(scope_loading.clone(), ScopeSources { loaded: false, loading: true, ..Default::default() });
            m.insert(scope_saving.clone(), ScopeSources { loaded: true, dirty: false, last_save: Some(now), ..Default::default() });
        });
        assert!(plan_source_sync(&scope_loading, now, true, false).is_none(), "already loading");
        assert!(plan_source_sync(&scope_saving, now, true, false).is_none(), "already saved");

        // Access::update() calls forget_slots(), dropping queued/in-flight LoadSources and SaveSources.
        forget_slots();
        assert!(matches!(plan_source_sync(&scope_loading, now, true, false), Some(Source::LoadSources { .. })));
        assert!(matches!(plan_source_sync(&scope_saving, now, true, false), Some(Source::SaveSources { .. })));
    }

    #[test]
    fn exit_includes_the_last_three_seconds_and_pending_saves() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("final-save");
        let scope = account_scope("final");
        let now = SystemTime::now();
        SOURCES.with(|m| m.borrow_mut().insert(scope.clone(), ScopeSources { loaded: true, ..Default::default() }));
        remember_source(&scope, "one@example.test", "fav", now_unix_secs(now));
        assert!(plan_source_sync(&scope, Instant::now(), true, false).is_some());
        remember_source(&scope, "two@example.test", "fav", now_unix_secs(now));
        assert!(plan_source_sync(&scope, Instant::now(), true, false).is_none());
        save_before_exit(&root);
        assert_eq!(disk::load_sources(&root, &scope, now).len(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn source_saves_are_debounced_during_bursts_and_scrolling() {
        clear_local_cache();
        let scope = account_scope("acct-debounce");
        let t0 = Instant::now();
        SOURCES.with(|m| {
            m.borrow_mut().insert(scope.clone(), ScopeSources { loaded: true, ..Default::default() });
        });
        remember_source(&scope, "a@acme.test", "fav", 1_700_000_000);
        // While picture jobs are queued (burst), do not clone/save right away.
        assert!(plan_source_sync(&scope, t0, true, true).is_none());
        // Once the queue drains, save once.
        assert!(matches!(plan_source_sync(&scope, t0, true, false), Some(Source::SaveSources { .. })));
        // Further edits during scrolling within SOURCES_SAVE_INTERVAL are debounced.
        remember_source(&scope, "b@acme.test", "fav", 1_700_000_001);
        assert!(plan_source_sync(&scope, t0 + SOURCES_SAVE_INTERVAL - Duration::from_millis(100), true, false).is_none());
        // After SOURCES_SAVE_INTERVAL, the debounced changes save in one write.
        assert!(matches!(plan_source_sync(&scope, t0 + SOURCES_SAVE_INTERVAL, true, false), Some(Source::SaveSources { .. })));
    }

    #[test]
    fn touch_updates_mtime_at_most_once_a_day() {
        let _g = GEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_local_cache();
        let root = temp_avatar_root("touch-daily");
        let scope = account_scope("acct-touch");
        let now = SystemTime::now();
        let half_day = Duration::from_secs(12 * 3600);
        let key = "fav:touch.test";
        let path = disk::path(&root, &scope, key);
        let recent = now - half_day;
        write_cached_pic(&root, &scope, key, &Meta { fetched: Some(now_unix_secs(recent)), ..Default::default() }, &test_png([3, 6, 9, 255]), recent);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();

        // Used within 24h: fetch_with reads the hit without touching mtime.
        let gen = GEN.load(Ordering::SeqCst);
        assert!(matches!(fetch_with(&root, &scope, key, gen, false, now, &|| true, || panic!("cache hit")), FetchAnswer::Fresh { pic: Some(_), .. }));
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before, "mtime must not update within 24h");

        // Older than 24h since last use: fetch_with touches mtime once to `now`.
        let old_use = now - TOUCH_INTERVAL - Duration::from_secs(60);
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(old_use).unwrap();
        assert!(matches!(fetch_with(&root, &scope, key, gen, false, now, &|| true, || panic!("cache hit")), FetchAnswer::Fresh { pic: Some(_), .. }));
        let touched = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(now.duration_since(touched).unwrap_or_else(|e| e.duration()) < Duration::from_secs(2), "mtime updated to now");

        // Another read 1h later does not touch mtime again.
        assert!(matches!(fetch_with(&root, &scope, key, gen, false, now + Duration::from_secs(3600), &|| true, || panic!("cache hit")), FetchAnswer::Fresh { pic: Some(_), .. }));
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), touched, "second read within 24h must not touch");
        let _ = std::fs::remove_dir_all(root);
    }
}
