use base64::Engine;
use crate::mail_operations::{Operation, Phase, RecoveredSend, DRAFT_UNKNOWN, SEND_UNCONFIRMED, SEND_UNKNOWN};
use serde_json::{json, Value};
use serde_json::Map;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RETIRED_DRAFT_TTL: Duration = Duration::from_secs(3 * 60);
const DRAFT_VERSION_PROPERTIES: &[&str] = &["id", "mailboxIds", "keywords", "blobId"];
const MULTIPLE_OPERATION_EMAILS: &str = "The server returned multiple copies of this mail operation.";
type RetiredDrafts = HashMap<String, HashMap<String, (Instant, Value)>>;
pub(crate) type ProtectedDrafts = std::sync::Mutex<HashSet<String>>;

/// Every live window's protected drafts (the drafts open in a composer), so a save that does
/// not come from a window (the assistant's) does not retire one of them either.
static PROTECTED_SETS: std::sync::Mutex<Vec<std::sync::Weak<ProtectedDrafts>>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn watch_protected(set: &Arc<ProtectedDrafts>) {
    let mut sets = PROTECTED_SETS.lock().unwrap_or_else(|e| e.into_inner());
    sets.retain(|weak| weak.strong_count() > 0);
    if !sets.iter().any(|weak| std::ptr::eq(weak.as_ptr(), Arc::as_ptr(set))) { sets.push(Arc::downgrade(set)); }
}

/// The drafts every live window protects now.
pub(crate) fn protected_now() -> ProtectedDrafts {
    let sets = PROTECTED_SETS.lock().unwrap_or_else(|e| e.into_inner());
    std::sync::Mutex::new(sets.iter().filter_map(std::sync::Weak::upgrade)
        .flat_map(|set| set.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect::<Vec<_>>()).collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DeleteReason {
    Empty(String),
    FolderRole(String),
    Setting,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeleteConfirmation {
    reason: DeleteReason,
    mailboxes: Vec<String>,
}

impl DeleteConfirmation {
    pub(crate) fn new(message: &Value, reason: DeleteReason) -> Option<Self> {
        let mailboxes = message["mailboxIds"].as_object()?.iter()
            .filter(|(_, present)| **present == true).map(|(id, _)| id.clone()).collect();
        Self::from_mailboxes(mailboxes, reason)
    }

    pub(crate) fn from_mailboxes(mut mailboxes: Vec<String>, reason: DeleteReason) -> Option<Self> {
        mailboxes.sort_unstable();
        mailboxes.dedup();
        (!mailboxes.is_empty()).then_some(Self { reason, mailboxes })
    }

    pub(crate) fn mailboxes(&self) -> &[String] { &self.mailboxes }

    pub(crate) fn matches_membership(&self, message: &Value) -> bool {
        Self::new(message, self.reason.clone()).as_ref() == Some(self)
    }

    fn allows(&self, message: &Value, roles: &HashMap<&str, &str>) -> bool {
        if !self.matches_membership(message) { return false; }
        let role = |folder: &str| roles.get(folder).copied();
        let disposable = || self.mailboxes.iter().all(|folder| matches!(role(folder), Some("trash" | "junk")));
        match &self.reason {
            DeleteReason::Setting => true,
            DeleteReason::Empty(folder) => self.mailboxes.contains(folder) && disposable(),
            DeleteReason::FolderRole(expected) => disposable() && self.mailboxes.iter().any(|folder| role(folder) == Some(expected)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftLocation {
    pub account: String,
    pub id: String,
}

pub struct Client {
    http: reqwest::blocking::Client,
    auth: Arc<std::sync::Mutex<String>>,
    oauth: Option<Arc<std::sync::Mutex<crate::oauth::Tokens>>>,
    pub base: String,
    pub account: String,
    pub username: String,
    pub app_password: bool,
    pub login: Option<crate::oauth::LoginId>,
    local_id: String,
    pub caps: Vec<String>,
    /// The session as first fetched (RFC 8620 §2).
    pub session: Value,
    /// The current session: re-fetched when a response's `sessionState` differs (RFC 8620 §3.4).
    live: std::sync::RwLock<Value>,
    /// maxConcurrentRequests / maxConcurrentUpload (RFC 8620 §2).
    /// Shared with `scoped` clients of the same login.
    requests: Arc<Gate>,
    uploads: Arc<Gate>,
    /// The server turned the sign-in down (a 401 that renewing did not cure, or a refresh token
    /// it rejected): no further request goes out with these credentials, so nothing loops on
    /// them. Shared with `scoped` clients; a new sign-in makes a new `Client`.
    rejected: Arc<std::sync::atomic::AtomicBool>,
    /// Mailbox role -> id, refreshed by every Mailbox/get of the whole tree.
    roles: std::sync::Mutex<Option<(std::time::Instant, HashMap<String, String>)>>,
    /// The server's clock as its last answer's HTTP Date said (unix seconds) and when that was
    /// here, shared with `scoped` clients (`server_now`).
    clock: Arc<std::sync::Mutex<Option<(i64, std::time::Instant)>>>,
    search_hits: Arc<std::sync::Mutex<SearchHitCache>>,
    // The SMTP submission policy can enforce a smaller limit than JMAP advertises.
    hold_limit: Arc<std::sync::atomic::AtomicU64>,
    // Replaced drafts and rejected send copies still awaiting server cleanup, by account.
    retired_drafts: Arc<std::sync::Mutex<RetiredDrafts>>,
    /// Tests: answers the method calls instead of the server (see [`Client::fake`]).
    #[cfg(test)]
    fake: Option<Arc<FakeServer>>,
}

#[cfg(test)]
pub type FakeServer = dyn Fn(&Value) -> R<Vec<Value>> + Send + Sync;

type R<T> = Result<T, String>;

/// The automation's `net off`: every request fails as an unreachable server would, on the real
/// load path (T1's demo of the connection state). Never set by the app itself.
#[cfg(not(test))]
static OFFLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// (per test thread, so a test's `net off` never reaches the others running beside it)
#[cfg(test)]
thread_local!(static OFFLINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// What a request says while the network is simulated off (an unreachable server's words).
pub const SIMULATED_OFFLINE: &str = "Could not connect to the server (network off by the automation command `net off`).";

#[cfg(not(test))]
pub fn simulate_offline(on: bool) { OFFLINE.store(on, std::sync::atomic::Ordering::SeqCst); }
#[cfg(not(test))]
pub fn offline_simulated() -> bool { OFFLINE.load(std::sync::atomic::Ordering::SeqCst) }
#[cfg(test)]
pub fn simulate_offline(on: bool) { OFFLINE.with(|o| o.set(on)); }
#[cfg(test)]
pub fn offline_simulated() -> bool { OFFLINE.with(|o| o.get()) }

struct SearchHits {
    ids: std::collections::HashSet<String>,
    complete: bool,
}

type SearchHitCache = std::collections::VecDeque<((String, String, String), Arc<SearchHits>)>;


fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

/// A counting semaphore (the server's concurrency limits).
struct Gate { n: std::sync::Mutex<usize>, cv: std::sync::Condvar, max: usize }

struct Permit<'a>(&'a Gate);

impl Gate {
    fn new(max: usize) -> Gate { Gate { n: std::sync::Mutex::new(0), cv: std::sync::Condvar::new(), max: max.max(1) } }
    fn enter(&self) -> Permit<'_> {
        let mut n = self.n.lock().unwrap();
        while *n >= self.max { n = self.cv.wait(n).unwrap(); }
        *n += 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.n.lock().unwrap() -= 1;
        self.0.cv.notify_one();
    }
}

pub fn normalize_base(server: &str) -> String {
    let mut base = server.trim().trim_end_matches('/').to_string();
    if let Some(i) = base.find("/.well-known/jmap") { base.truncate(i); }
    // anything that is not exactly http:// or https:// (any case) is a host: https:// goes before it
    let lower = base.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        base = format!("https://{base}");
    }
    base
}

/// https, or http to this computer (a test server): the only addresses credentials go to.
pub fn secure_or_loopback(u: &reqwest::Url) -> bool {
    let host = u.host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']');
    match u.scheme() {
        "https" => !host.is_empty(),
        "http" => host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback()),
        _ => false,
    }
}

/// Whether a URL the session names (`apiUrl`, upload, download, event source) may be sent the
/// Authorization header: the base's own scheme (https, or http on loopback), host and port.
pub fn api_url_ok(base: &str, api: &str) -> Result<(), String> {
    let (Ok(b), Ok(a)) = (reqwest::Url::parse(base), reqwest::Url::parse(api)) else { return Err("The server's API address is not valid.".into()) };
    if !secure_or_loopback(&a) { return Err("The server's API address is not https; the request was not sent.".into()); }
    // exactly the base's scheme, host and port: a suffix rule would leak the header to another
    // customer of co.uk, github.io or herokuapp.com
    let same = a.scheme() == b.scheme() && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default();
    if same { Ok(()) } else {
        Err(format!("The server's API address is not the server's own ({}); the request was not sent.", a.host_str().unwrap_or("")))
    }
}

/// A session URL may be relative to the server (Stalwart answers absolute ones).
fn absolute(base: &str, u: &str) -> String {
    if u.starts_with('/') {
        let origin: String = base.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
        format!("{origin}{u}")
    } else { u.to_string() }
}

/// Message of every request made after the server turned the sign-in down.
pub const SESSION_EXPIRED: &str = "Session expired; sign in again.";

/// A sign-in the server turned down (wrong or revoked credentials), as opposed to a network
/// or server error that may pass: only the first kind is final and never retried.
pub fn auth_rejected(e: &str) -> bool {
    e.starts_with("The server did not accept the sign-in token") || e.starts_with("Wrong username or password") || e.starts_with(MFA_REQUIRED)
        || e.starts_with("Session expired")
        || (e.starts_with("Token request failed (4") && ["invalid_grant", "invalid_client", "unauthorized_client"].iter().any(|k| e.contains(k)))
}

/// The client every JMAP request uses. It never follows redirects itself: `redirect::send` does
/// (same origin only, never https to http, capped), so credentials cannot be passed along.
/// How long a connection may take to open (a request's whole timeout is longer).
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

fn http_client(timeout: Option<std::time::Duration>) -> R<reqwest::blocking::Client> {
    let mut b = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none());
    // a server that cannot be reached at all fails within the connect timeout, not the whole
    // request's (its error then says so: `redirect::NO_CONNECTION`)
    if let Some(t) = timeout { b = b.timeout(t).connect_timeout(t.min(CONNECT_TIMEOUT)); }
    b.build().map_err(e)
}

/// Session discovery (RFC 8620 §2.2): GET /.well-known/jmap, following same-origin redirects.
fn fetch_session(http: &reqwest::blocking::Client, base: &str, auth: &str) -> Result<(u16, Value), String> {
    let resp = crate::redirect::send(&format!("{base}/.well-known/jmap"), true,
        |u| http.get(u).header("Authorization", auth).header("Accept", "application/json"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() { return Ok((status, Value::Null)); }
    Ok((status, resp.json().map_err(e)?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeEvidence { Session, Challenge }

fn probe_verdict(path: &str, status: u16, www_authenticate: Option<&str>, body: Option<&Value>) -> Option<ProbeEvidence> {
    let session = body.is_some_and(|b| b["capabilities"]["urn:ietf:params:jmap:core"].is_object());
    let challenge = www_authenticate.is_some_and(probe_auth_challenge);
    match (status, path) {
        (200, _) if session => Some(ProbeEvidence::Session),
        (401, "/.well-known/jmap") if session => Some(ProbeEvidence::Session),
        // The probe follows same-origin redirects only. Accept known JMAP session paths as
        // evidence, but an auth wall on an unrelated redirect target says nothing about JMAP.
        (401, "/jmap/session" | "/jmap/session/") if challenge || session => Some(ProbeEvidence::Session),
        (401, "/.well-known/jmap") if challenge => Some(ProbeEvidence::Challenge),
        _ => None,
    }
}

fn probe_auth_challenge(header: &str) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    header.split(|c| {
        if escaped { escaped = false; return false; }
        match c {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => return true,
            _ => {}
        }
        false
    }).any(|part| {
        let part = part.trim();
        let end = part.find(|c: char| c.is_ascii_whitespace() || c == '=').unwrap_or(part.len());
        let (scheme, rest) = part.split_at(end);
        !rest.trim_start().starts_with('=') && (scheme.eq_ignore_ascii_case("Basic") || scheme.eq_ignore_ascii_case("Bearer"))
    })
}

fn probe_request(http: &reqwest::blocking::Client, url: &str, remaining: std::time::Duration) -> reqwest::blocking::RequestBuilder {
    http.get(url).header("Accept", "application/json").timeout(remaining)
}

/// Probe a discovered HTTPS authority without credentials, with one deadline across redirects.
pub fn probe(server: &str) -> R<ProbeEvidence> {
    let base = format!("https://{server}");
    let timeout = std::time::Duration::from_secs(2);
    let http = http_client(Some(timeout))?;
    let deadline = std::time::Instant::now() + timeout;
    let resp = crate::redirect::send(&format!("{base}/.well-known/jmap"), true,
        |u| probe_request(&http, u, deadline.saturating_duration_since(std::time::Instant::now())))?;
    let status = resp.status().as_u16();
    let path = resp.url().path().to_owned();
    let www = resp.headers().get_all(reqwest::header::WWW_AUTHENTICATE).iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(", ");
    use std::io::Read;
    let body: Option<Value> = if matches!(status, 200 | 401) { serde_json::from_reader(resp.take(256 * 1024)).ok() } else { None };
    probe_verdict(&path, status, Some(&www), body.as_ref()).ok_or_else(|| format!("No JMAP session found at {server}."))
}

/// With MDMAIL_JMAP_TRACE=<file>, append each request's method names and the response
/// method names (no arguments, no data) for diagnosing sync behaviour.
fn trace(calls: &Value, resp: &Value) {
    let Ok(path) = std::env::var("MDMAIL_JMAP_TRACE") else { return };
    let names = |a: &Value| a.as_array().map(|a| a.iter().filter_map(|c| {
        let n = c[0].as_str()?;
        Some(match c[1]["limit"].as_u64() { Some(l) => format!("{n}(limit={l})"), None => n.to_string() })
    }).collect::<Vec<_>>().join(",")).unwrap_or_default();
    let errs: Vec<String> = resp["methodResponses"].as_array().into_iter().flatten().filter(|r| r[0] == "error").map(|r| r[1]["type"].to_string()).collect();
    let t = chrono::Local::now().format("%H:%M:%S%.3f");
    let line = format!("{t} {} -> {}{}
", names(calls), names(&resp["methodResponses"]), if errs.is_empty() { String::new() } else { format!(" errors={}", errs.join(",")) });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) { use std::io::Write; let _ = f.write_all(line.as_bytes()); }
}

/// Methods that change nothing and can be sent again safely after a 429/503.
fn read_only(calls: &Value) -> bool {
    calls.as_array().is_some_and(|a| a.iter().all(|c| c[0].as_str().is_some_and(|m|
        ["/get", "/query", "/changes", "/queryChanges", "/parse", "/validate"].iter().any(|s| m.ends_with(s)) || m == "Core/echo")))
}

/// Split method calls into requests of at most `max` calls (maxCallsInRequest). Calls that use a
/// back-reference (`#arg`, RFC 8620 §3.7) or a creation id (`#cid`, §5.3) stay together: both
/// resolve only inside their own request.
pub fn split_calls(calls: &[Value], max: usize) -> Vec<Vec<Value>> {
    let linked = calls.iter().any(|c| c[1].as_object().is_some_and(|o| o.keys().any(|k| k.starts_with('#')))
        || c[1].to_string().contains("\"#"));
    if calls.len() <= max.max(1) || linked { return vec![calls.to_vec()]; }
    calls.chunks(max.max(1)).map(|c| c.to_vec()).collect()
}

/// A request-level error (RFC 8620 §3.6.1, RFC 7807 problem details) in words.
pub fn problem_message(status: u16, v: &Value) -> String {
    let t = v["type"].as_str().unwrap_or("");
    let detail = v["detail"].as_str().unwrap_or("");
    match t.rsplit(':').next().unwrap_or("") {
        "limit" => format!("The request is over the server's {} limit.", v["limit"].as_str().unwrap_or("size")),
        "unknownCapability" => format!("The server does not support a capability this needs{}.", if detail.is_empty() { String::new() } else { format!(" ({detail})") }),
        "notJSON" | "notRequest" => format!("The server could not read the request ({status})."),
        _ => format!("Request failed ({status}){}", if detail.is_empty() { String::new() } else { format!(": {detail}") }),
    }
}

/// The rejection for a remembered password sign-in whose password was cleared (two-step sign-in
/// was turned on): no network call is made, so no failed login is counted on the server.
/// `None` for anything that can be tried.
pub fn cleared_password_rejection(v: &Value) -> Option<String> {
    (v["kind"] != "oauth" && v["pass"].as_str().unwrap_or("").is_empty()).then(|| CLEARED_PASSWORD.to_string())
}

/// The text of [`cleared_password_rejection`]: it starts like the server's own rejection (so
/// `auth_rejected` treats it as one), then says the server was not asked and what to do. It does
/// not name a cause: turning two-step sign-in on and a password change that ended the session
/// both clear the saved password.
/// What the server's 402 "MFA code required" says: the password was right, but it cannot sign in
/// on its own (Stalwart does not take `password$code`). Final, like a rejection: nothing to retry.
pub const MFA_REQUIRED: &str = "This account uses two-step sign-in. Choose browser sign-in, password and authenticator code, or an app password.";

/// What a rejected password sign-in says: also the way out for an account with 2FA.
pub const PASSWORD_REJECTED: &str = "Wrong username or password. If this account uses two-step sign-in, choose password and authenticator code, single sign-on in your browser, or an app password.";

pub const CLEARED_PASSWORD: &str = "Wrong username or password: the saved password was cleared because it can no longer sign in on its own. For two-step sign-in, use your browser, your password and authenticator code, or an app password.";

/// A 401 for a request sent with `sent` is worth one more try when the session's header has changed
/// since (a password change switched it while the request was in flight).
pub fn retry_after_401(sent: &str, current: &str) -> bool { sent != current }

/// The user and password inside a `Basic` Authorization header.
fn basic_credentials(header: &str) -> Option<(String, String)> {
    let raw = base64::engine::general_purpose::STANDARD.decode(header.strip_prefix("Basic ")?).ok()?;
    let (u, p) = String::from_utf8(raw).ok()?.split_once(':').map(|(u, p)| (u.to_string(), p.to_string()))?;
    Some((u, p))
}

const STALWART_CAP: &str = "urn:stalwart:jmap";

/// Whether a session resource shows Stalwart's own capability anywhere: session level, any
/// account's `accountCapabilities` or `primaryAccounts`. Note: an OAuth token without Stalwart's
/// scopes gets the capability removed everywhere (session.rs capability_scopes), so such a
/// session reads as not Stalwart.
pub fn session_is_stalwart(session: &Value) -> bool {
    session["capabilities"].get(STALWART_CAP).is_some()
        || session["primaryAccounts"].get(STALWART_CAP).is_some()
        || session["accounts"].as_object().is_some_and(|a| a.values().any(|r| r["accountCapabilities"].get(STALWART_CAP).is_some()))
}

/// Account-level grants, with the primary mapping for servers that omit accountCapabilities.
pub fn account_supports(session: &Value, cap: &str, account: &str) -> bool {
    if account.is_empty() { return false; }
    if let Some(accounts) = session["accounts"].as_object() {
        let Some(record) = accounts.get(account) else { return false };
        if let Some(caps) = record["accountCapabilities"].as_object() { return caps.contains_key(cap); }
    }
    session["primaryAccounts"][cap] == account
}

#[cfg(test)]
#[test]
fn account_stores_separate_login_ids_and_preserve_them_for_shared_accounts() {
    let first = Client::fake("https://mx.test/work", "primary", &[], |_| Ok(Vec::new()));
    let mut password = first.login_descriptor(&first.base, "mail").new();
    let mut oauth = password.clone().new();
    oauth.kind = "oauth".into();
    let mut work = first.scoped("primary");
    work.bind_login(password.clone(), false);
    let mut other = first.scoped("primary");
    other.bind_login(oauth, false);
    let shared = work.scoped("shared");
    assert_eq!(crate::cal_extra::owner(&work), crate::cal_extra::owner(&shared));
    assert_ne!(crate::cal_extra::owner(&work), crate::cal_extra::owner(&other));
    assert_ne!(work.account_scope(), other.account_scope());
    assert_ne!(work.account_scope(), shared.account_scope());
    assert_ne!(crate::mail_operations::journal_path(&work, "send", "id"), crate::mail_operations::journal_path(&other, "send", "id"));
    assert_ne!(crate::cal_editor::split_journal(&work, "event"), crate::cal_editor::split_journal(&other, "event"));
    assert_eq!(crate::login_data_dir(work.login_key()), crate::login_data_dir(shared.login_key()));
    password.server = "https://mx.test/home".into();
    assert!(!work.login.as_ref().unwrap().descriptor_eq(&password));
}

#[cfg(test)]
fn fake_login_id(base: &str, account: &str) -> String {
    use sha2::{Digest, Sha256};
    let hex = crate::hex_lower(Sha256::digest(format!("{base}\n{account}")));
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

pub(crate) const DEFAULT_MAX_UPLOAD: usize = 50_000_000;

impl Client {
    /// Basic sign-in with a password or app password. Stalwart takes an authenticator code
    /// through its structured login endpoint, which produces OAuth tokens.
    pub fn connect(server: &str, user: &str, pass: &str) -> R<Client> {
        let auth = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}")));
        Self::open(&normalize_base(server), auth, None, user)
    }

    pub fn connect_oauth(server: &str, tokens: crate::oauth::Tokens) -> R<Client> {
        Self::connect_oauth_with(server, tokens, crate::oauth::refresh)
    }

    pub(crate) fn connect_oauth_with(server: &str, tokens: crate::oauth::Tokens,
        refresh: impl FnOnce(&crate::oauth::Tokens) -> R<crate::oauth::Tokens>) -> R<Client> {
        let mut t = tokens;
        if t.expires.is_some_and(|x| x <= std::time::Instant::now()) || t.access.is_empty() {
            t = refresh(&t)?;
        }
        Self::open(&normalize_base(server), format!("Bearer {}", t.access), Some(t), "")
    }

    fn open(base: &str, auth: String, oauth: Option<crate::oauth::Tokens>, user: &str) -> R<Client> {
        let http = http_client(Some(std::time::Duration::from_secs(30)))?;
        let (status, s) = fetch_session(&http, base, &auth)?;
        if status == 401 {
            return Err(if oauth.is_some() { "The server did not accept the sign-in token.".into() } else { PASSWORD_REJECTED.into() });
        }
        if status == 402 && oauth.is_none() { return Err(MFA_REQUIRED.into()); }
        if s.is_null() {
            return Err(format!("Server returned {status}"));
        }
        let api = s["apiUrl"].as_str().ok_or("No apiUrl in session")?;
        api_url_ok(base, &absolute(base, api))?;
        let account = s["primaryAccounts"]["urn:ietf:params:jmap:mail"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Account has no mail capability")?
            .to_string();
        let username = s["username"].as_str().unwrap_or(user).to_string();
        let caps = s["capabilities"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
        let core = &s["capabilities"]["urn:ietf:params:jmap:core"];
        let gate = |k: &str, d: u64| Arc::new(Gate::new(core[k].as_u64().unwrap_or(d) as usize));
        Ok(Client {
            http, auth: Arc::new(std::sync::Mutex::new(auth)), oauth: oauth.map(|t| Arc::new(std::sync::Mutex::new(t))),
            base: base.to_string(), account, username, caps, login: None, local_id: crate::login_store::new_id(), app_password: false,
            requests: gate("maxConcurrentRequests", 4), uploads: gate("maxConcurrentUpload", 4),
            rejected: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            live: std::sync::RwLock::new(s.clone()), session: s,
            roles: std::sync::Mutex::new(None),
            clock: Default::default(),
            search_hits: Default::default(),
            hold_limit: Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)),
            retired_drafts: Default::default(),
            #[cfg(test)]
            fake: None,
        })
    }

    /// The same login addressing another JMAP account it can reach (a shared/group mail
    /// account): every method then reads and writes that account. Auth (and OAuth renewal)
    /// is shared with `self`.
    pub fn scoped(&self, account: &str) -> Client {
        Client {
            http: self.http.clone(), auth: self.auth.clone(), oauth: self.oauth.clone(),
            base: self.base.clone(), account: account.to_string(), username: self.username.clone(), login: self.login.clone(), local_id: self.local_id.clone(),
            caps: self.caps.clone(), session: self.session.clone(), app_password: self.app_password,
            live: std::sync::RwLock::new(self.live.read().unwrap().clone()),
            requests: self.requests.clone(), uploads: self.uploads.clone(),
            rejected: self.rejected.clone(),
            // the role map is per account
            roles: std::sync::Mutex::new(None),
            clock: self.clock.clone(),
            search_hits: self.search_hits.clone(),
            hold_limit: self.hold_limit.clone(),
            retired_drafts: self.retired_drafts.clone(),
            #[cfg(test)]
            fake: self.fake.clone(),
        }
    }

    pub(crate) fn in_account(self: &Arc<Self>, account: Option<&str>) -> Arc<Self> {
        match account.filter(|id| *id != self.account) {
            Some(id) => Arc::new(self.scoped(id)),
            None => self.clone(),
        }
    }

    /// Tests: a client of `base` / `account` with the capabilities `caps` whose requests never
    /// leave the process: `answer` gets each request's method calls and returns the responses.
    #[cfg(test)]
    pub fn fake(base: &str, account: &str, caps: &[&str], answer: impl Fn(&Value) -> R<Vec<Value>> + Send + Sync + 'static) -> Client {
        let s = json!({"apiUrl": format!("{base}/jmap/"), "username": "ann@example.test", "state": "s0",
            "primaryAccounts": {"urn:ietf:params:jmap:mail": account}, "capabilities": {}});
        Client {
            http: http_client(None).expect("http client"), auth: Arc::new(std::sync::Mutex::new(String::new())), oauth: None,
            base: base.to_string(), account: account.to_string(), username: "ann@example.test".into(), login: None, local_id: fake_login_id(base, account),
            caps: caps.iter().map(|c| c.to_string()).collect(), app_password: false,
            requests: Arc::new(Gate::new(4)), uploads: Arc::new(Gate::new(4)),
            rejected: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            live: std::sync::RwLock::new(s.clone()), session: s,
            roles: std::sync::Mutex::new(None),
            clock: Default::default(),
            search_hits: Default::default(),
            hold_limit: Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)),
            retired_drafts: Default::default(),
            fake: Some(Arc::new(answer)),
        }
    }

    /// Current OAuth tokens (for remembering the session).
    pub fn tokens(&self) -> Option<crate::oauth::Tokens> {
        self.oauth.as_ref().map(|m| m.lock().unwrap().clone())
    }

    /// Tie the OAuth session to its remembered account so rotated tokens are written back.
    pub fn set_token_user(&self, user: &str) {
        if let Some(m) = &self.oauth { m.lock().unwrap().user = user.to_string(); }
    }

    pub fn login_descriptor(&self, server: &str, _typed: &str) -> crate::oauth::LoginId {
        let oauth = self.oauth.is_some();
        let principal = self.session["username"].as_str().unwrap_or("");
        let mut accounts = vec![self.account.clone()];
        accounts.extend(self.session["accounts"].as_object().into_iter().flat_map(|map| map.keys().cloned()));
        accounts.extend(self.session["primaryAccounts"].as_object().into_iter().flat_map(|map| map.values().filter_map(Value::as_str).map(str::to_owned)));
        accounts.sort();
        accounts.dedup();
        crate::oauth::LoginId {
            key: String::new(), user: principal.to_owned(),
            principal: self.session["principalId"].as_str().unwrap_or("").to_owned(),
            server: crate::login_store::canonical_server(server),
            kind: if oauth { "oauth".into() } else { "password".into() }, accounts,
            sign_again: false,
        }
    }

    pub fn bind_login(&mut self, id: crate::oauth::LoginId, remembered: bool) {
        self.set_token_user(if remembered { &id.key } else { "" });
        self.login = Some(id);
    }

    #[cfg(test)]
    pub fn match_test_login(&mut self, other: &Self) {
        self.login.clone_from(&other.login);
        self.local_id.clone_from(&other.local_id);
    }

    pub fn login_key(&self) -> &str {
        self.login.as_ref().map_or(self.local_id.as_str(), |id| id.key.as_str())
    }

    pub(crate) fn sync_login(&self) -> Option<&crate::oauth::LoginId> { self.login.as_ref() }

    pub fn account_scope(&self) -> String {
        crate::login_store::account_scope(self.login_key(), &self.account)
    }

    /// The server's time now (unix seconds), from the HTTP Date of its last answer; None before
    /// one came or when it sends none.
    pub fn server_now(&self) -> Option<i64> {
        self.clock.lock().unwrap_or_else(|e| e.into_inner()).map(|(t, at)| t + at.elapsed().as_secs() as i64)
    }

    /// Tests: the server's clock as an answer would have set it.
    #[cfg(test)]
    pub fn set_server_now(&self, t: Option<i64>) { *self.clock.lock().unwrap() = t.map(|t| (t, std::time::Instant::now())); }

    /// Whether the server turned this sign-in down (see `rejected`).
    pub fn is_rejected(&self) -> bool { self.rejected.load(std::sync::atomic::Ordering::SeqCst) }

    /// Every request starts here: after a rejection nothing more is sent.
    fn guard(&self) -> R<()> {
        if self.is_rejected() { Err(SESSION_EXPIRED.into()) } else { Ok(()) }
    }

    /// The server answered 401 to credentials that were already renewed (or cannot be): final.
    fn reject(&self) -> String {
        self.rejected.store(true, std::sync::atomic::Ordering::SeqCst);
        SESSION_EXPIRED.into()
    }

    fn renew(&self) -> R<()> {
        self.guard()?;
        let Some(m) = &self.oauth else { return Err("Not an OAuth session".into()) };
        let mut t = m.lock().unwrap();
        match crate::oauth::refresh(&t) {
            Ok(n) => *t = n,
            Err(err) => {
                if auth_rejected(&err) { self.rejected.store(true, std::sync::atomic::Ordering::SeqCst); }
                return Err(err);
            }
        }
        *self.auth.lock().unwrap() = format!("Bearer {}", t.access);
        Ok(())
    }

    /// Renew an expiring token. A network or server hiccup is ignored (the request may still
    /// work); a rejection is final and returned.
    fn renew_if_due(&self) -> R<()> {
        self.guard()?;
        if let Some(m) = &self.oauth {
            let t = m.lock().unwrap();
            let due = t.expires.is_some_and(|x| x <= std::time::Instant::now());
            crate::oauth::retry_pending(&t.user);
            drop(t);
            if due {
                if let Err(err) = self.renew() { if auth_rejected(&err) { return Err(err); } }
            }
        }
        Ok(())
    }

    fn auth_header(&self) -> String { self.auth.lock().unwrap().clone() }

    /// The user name of a password (Basic) sign-in, as the server was given it.
    pub fn basic_user(&self) -> Option<String> {
        basic_credentials(&self.auth_header()).map(|(u, _)| u)
    }

    /// The password of a Basic sign-in (typed password, `password$code`, or an app password).
    pub fn basic_password(&self) -> Option<String> {
        basic_credentials(&self.auth_header()).map(|(_, p)| p)
    }

    /// The server no longer accepts this sign-in (the password was changed and the session cannot
    /// follow): no further request goes out, and the app asks to sign in again.
    pub fn end_session(&self) { self.reject(); }

    /// After a password change: sign the following requests with the new password. `false` (and
    /// nothing changed) for a single-sign-on session, which has no password.
    pub fn set_basic_password(&self, pass: &str) -> bool {
        if self.oauth.is_some() { return false; }
        let mut h = self.auth.lock().unwrap();
        let Some((user, _)) = basic_credentials(&h) else { return false };
        *h = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}")));
        true
    }

    pub fn has(&self, cap: &str) -> bool {
        self.caps.iter().any(|c| c == cap)
    }

    /// Re-fetch the session resource (RFC 8620 §3.4: when `sessionState` changes).
    pub fn refresh_session(&self) -> R<()> { self.refresh_session_as(true) }

    /// `latch`: a 401 ends the session. The refresh a request answer triggers (`post`) does not
    /// latch: the answer may be that of a password change, whose new header is not set yet, and a
    /// real expiry is found by the next request anyway.
    fn refresh_session_as(&self, latch: bool) -> R<()> {
        self.guard()?;
        self.renew_if_due()?;
        let sent = self.auth_header();
        let (mut status, mut s) = fetch_session(&self.http, &self.base, &sent)?;
        if status == 401 && self.oauth.is_some() {
            self.renew()?;
            (status, s) = fetch_session(&self.http, &self.base, &self.auth_header())?;
        } else if status == 401 && retry_after_401(&sent, &self.auth_header()) {
            // a password change swapped the header while this ran
            (status, s) = fetch_session(&self.http, &self.base, &self.auth_header())?;
        }
        if status == 401 { return Err(if latch { self.reject() } else { SESSION_EXPIRED.into() }); }
        if s["apiUrl"].is_string() { *self.live.write().unwrap() = s; }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Core request (RFC 8620 §3)
    // ------------------------------------------------------------------

    /// One POST to the API endpoint: maxSizeRequest, maxConcurrentRequests, OAuth renewal, one
    /// retry of read-only calls after 429/503, request-level errors, and the sessionState check.
    fn post(&self, using: &Value, calls: &Value) -> R<Vec<Value>> {
        self.post_inner(using, calls, &mut None)
    }

    /// `post`, telling the HTTP status of a request the server turned down (`status`).
    fn post_inner(&self, using: &Value, calls: &Value, status: &mut Option<u16>) -> R<Vec<Value>> {
        // one shape of calendar events and file names for every Stalwart version
        let translated = crate::jmap_compat::applies(calls).then(|| { let mut c = calls.clone(); crate::jmap_compat::outgoing(&mut c); c });
        let mut result = self.post_full(using, translated.as_ref().unwrap_or(calls), status)?;
        let Value::Array(mut responses) = result["methodResponses"].take() else { return Err("Bad JMAP response".into()) };
        crate::jmap_compat::incoming(&mut responses);
        Ok(responses)
    }

    fn post_full(&self, using: &Value, calls: &Value, status: &mut Option<u16>) -> R<Value> {
        self.post_full_tracked(using, calls, status, &mut false)
    }

    fn post_full_tracked(&self, using: &Value, calls: &Value, status: &mut Option<u16>, attempted: &mut bool) -> R<Value> {
        let result = self.post_transport(using, calls, status, attempted).inspect_err(|error| {
            crate::assistant::tools::mail_observer::problem(self, &Value::String(error.clone()));
        })?;
        crate::assistant::tools::mail_observer::received(self, calls, &result["methodResponses"]);
        if !crate::assistant::tools::mail_observer::active(self) {
            crate::assistant::draft_origins::observe_missing(self, calls, &result["methodResponses"]);
        }
        let known = self.live.read().unwrap()["state"].as_str().map(String::from);
        if let (Some(now), Some(known)) = (result["sessionState"].as_str(), known) {
            if now != known { let _ = self.refresh_session_as(false); }
        }
        Ok(result)
    }

    fn post_transport(&self, using: &Value, calls: &Value, status: &mut Option<u16>, attempted: &mut bool) -> R<Value> {
        let body = serde_json::to_vec(&json!({ "using": using, "methodCalls": calls })).map_err(e)?;
        let max = self.limit("maxSizeRequest", 10_000_000);
        if body.len() > max {
            return Err(format!("The request is larger than the server accepts ({} KB).", max / 1000));
        }
        if offline_simulated() { return Err(SIMULATED_OFFLINE.into()); }
        #[cfg(test)]
        if let Some(f) = &self.fake {
            *attempted = true;
            // "HTTP 429 {problem}" / "HTTP 503 {problem}": the server answered with that status
            return f(calls).map(|r| json!({"methodResponses": r})).map_err(|error| {
                let busy = error.strip_prefix("HTTP ").and_then(|rest| rest.split_once(' '))
                    .and_then(|(code, body)| Some((code.parse::<u16>().ok().filter(|c| matches!(c, 429 | 503))?, body)));
                match busy {
                    Some((code, body)) => busy_problem(code, &serde_json::from_str(body).unwrap_or(Value::Null), status),
                    None => error,
                }
            });
        }
        self.renew_if_due()?;
        let api = absolute(&self.base, self.live.read().unwrap()["apiUrl"].as_str().unwrap_or(""));
        api_url_ok(&self.base, &api)?;
        // the header this request goes out with: a password change may swap it while we wait
        let send_with = |auth: String, attempted: &mut bool| {
            let _p = self.requests.enter();
            crate::redirect::send_tracked(&api, false, attempted, |u| self.http.post(u).header("Authorization", auth.clone())
                .header("Content-Type", "application/json").header("Accept", "application/json").body(body.clone()))
        };
        let sent = self.auth_header();
        let mut resp = send_with(sent.clone(), attempted)?;
        if resp.status() == 401 && self.oauth.is_some() {
            *attempted = false;
            self.renew()?;
            resp = send_with(self.auth_header(), attempted)?;
        } else if resp.status() == 401 && retry_after_401(&sent, &self.auth_header()) {
            // answered 401 for the old password while the new one was being set: not a dead session
            *attempted = false;
            resp = send_with(self.auth_header(), attempted)?;
        }
        if matches!(resp.status().as_u16(), 429 | 503) && read_only(calls) {
            let wait = resp.headers().get("Retry-After").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(2).min(10);
            std::thread::sleep(std::time::Duration::from_secs(wait));
            resp = send_with(self.auth_header(), attempted)?;
        }
        match resp.status().as_u16() {
            401 => { *status = Some(401); return Err(self.reject()); }
            s @ (429 | 503) => {
                let text = resp.text().map_err(e)?;
                let value = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
                if value["methodResponses"].is_array() { return Ok(value); }
                crate::assistant::tools::mail_observer::problem(self, &value);
                return Err(busy_problem(s, &value, status));
            }
            s if s >= 400 => {
                *status = Some(s);
                let v: Value = resp.json().unwrap_or(json!({}));
                crate::assistant::tools::mail_observer::problem(self, &v);
                return Err(problem_message(s, &v));
            }
            _ => {}
        }
        if let Some(t) = resp.headers().get("Date").and_then(|v| v.to_str().ok()).and_then(http_date) {
            *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = Some((t, std::time::Instant::now()));
        }
        let v: Value = resp.json().map_err(e)?;
        trace(calls, &v);
        if !v["methodResponses"].is_array() { return Err("Bad JMAP response".into()); }
        Ok(v)
    }

    /// One request with result references resolved by the server, keeping its createdIds.
    pub(crate) fn assistant_request(&self, using: &[String], calls: &Value) -> R<Value> {
        let mut status = None;
        self.post_full(&json!(using), calls, &mut status).map_err(|e| {
            if status == Some(401) { format!("{e} (Open this account in mdmail and sign in, then try again.)") }
            else { e }
        })
    }

    /// Send method calls; returns the raw `methodResponses`. Method-level
    /// `error` responses are returned to the caller, not raised (see [`call`]).
    /// More calls than maxCallsInRequest go out as several requests when they are independent.
    pub fn request(&self, calls: Value) -> R<Vec<Value>> {
        let using = json!(self.caps);
        let list = calls.as_array().cloned().unwrap_or_default();
        let mut out = vec![];
        for chunk in split_calls(&list, self.max_calls()) {
            out.extend(self.post(&using, &Value::Array(chunk))?);
        }
        Ok(out)
    }

    /// Request with an explicit `using` list (e.g. Stalwart's own `urn:stalwart:jmap` objects).
    pub fn request_using(&self, using: &[&str], calls: Value) -> R<Vec<Value>> {
        self.post(&json!(using), &calls)
    }

    /// `request_using`, with the HTTP status (when there was one) of a request that failed.
    pub fn request_using_status(&self, using: &[&str], calls: Value) -> Result<Vec<Value>, (Option<u16>, String)> {
        let mut status = None;
        self.post_inner(&json!(using), &calls, &mut status).map_err(|e| (status, e))
    }

    /// Like [`request`] but fails on the first method error.
    pub fn call(&self, calls: Value) -> R<Vec<Value>> {
        let expected = calls.as_array().is_some_and(|a| !a.is_empty());
        let out = self.request(calls)?;
        if expected && out.is_empty() { return Err("The server returned no method responses.".into()); }
        for r in &out {
            if r[0] == "error" {
                return Err(method_error(&r[1]));
            }
        }
        Ok(out)
    }

    /// The primary account for a capability (RFC 8620 §2 primaryAccounts), else the mail account.
    pub fn account_for(&self, cap: &str) -> String {
        self.session["primaryAccounts"][cap].as_str().map(String::from).unwrap_or_else(|| self.account.clone())
    }

    pub fn current_granted_account(&self, cap: &str, source: Option<&str>) -> Option<String> {
        if self.is_rejected() { return None; }
        let session = self.live.read().unwrap_or_else(|e| e.into_inner());
        let account = source.or_else(|| session["primaryAccounts"][cap].as_str())
            .unwrap_or_else(|| self.session["primaryAccounts"][cap].as_str().unwrap_or(&self.account));
        account_supports(&session, cap, account).then(|| account.to_owned())
    }

    /// A capability's account-level object (RFC 8620 §2 accountCapabilities), falling back to the
    /// session-level one. RFC 8621 puts the mail and submission limits (maxDelayedSend,
    /// submissionExtensions, maxMailboxesPerEmail, ...) at the account level.
    pub fn account_cap(&self, cap: &str) -> Value {
        let s = self.live.read().unwrap();
        let acc = self.account_for(cap);
        let v = &s["accounts"][&acc]["accountCapabilities"][cap];
        if v.is_object() { v.clone() } else { s["capabilities"][cap].clone() }
    }

    /// Whether one account lists `cap` among its own capabilities (Bulwark hasAccountCapability:
    /// mail:share is granted per account, the session-wide list says nothing about it).
    pub fn account_has(&self, cap: &str, account: &str) -> bool {
        self.live.read().unwrap_or_else(|e| e.into_inner())["accounts"][account]["accountCapabilities"].get(cap).is_some()
    }

    pub fn account_read_only(&self, account: &str) -> Option<bool> {
        let session = self.live.read().unwrap_or_else(|e| e.into_inner());
        session["accounts"].get(account).map(|a| a["isReadOnly"] == true)
    }

    /// The primary account for a capability, excluding explicitly delegated accounts.
    pub fn personal_account_for(&self, cap: &str) -> Option<String> {
        let account = self.account_for(cap);
        (self.session_snapshot()["accounts"][&account]["isPersonal"] != false).then_some(account)
    }

    pub fn session_snapshot(&self) -> Value { self.live.read().unwrap_or_else(|e| e.into_inner()).clone() }

    pub fn cached_account_supports(&self, cap: &str, account: &str) -> bool {
        let session = self.live.read().unwrap_or_else(|e| e.into_inner());
        account_supports(&session, cap, account)
    }

    /// Tests: the session resource as the server would have sent it.
    #[cfg(test)]
    pub fn set_live_session(&self, s: Value) { *self.live.write().unwrap_or_else(|e| e.into_inner()) = s; }

    fn limit(&self, name: &str, default: u64) -> usize {
        self.live.read().unwrap()["capabilities"]["urn:ietf:params:jmap:core"][name].as_u64().unwrap_or(default) as usize
    }

    pub fn max_get(&self) -> usize { self.limit("maxObjectsInGet", 500).max(1) }
    pub fn max_set(&self) -> usize { self.limit("maxObjectsInSet", 500).max(1) }
    pub fn max_calls(&self) -> usize { self.limit("maxCallsInRequest", 16).max(1) }
    pub fn max_upload(&self) -> usize { self.limit("maxSizeUpload", DEFAULT_MAX_UPLOAD as u64) }

    fn url_template(&self, key: &str) -> Option<String> {
        let u = self.live.read().unwrap()[key].as_str()?.to_string();
        let url = absolute(&self.base, &u);
        api_url_ok(&self.base, &url).ok()?;
        Some(url)
    }

    /// Whether the server is Stalwart (its `urn:stalwart:jmap` capability). Stalwart 1.2.4 lists it
    /// only per account (`accountCapabilities` and `primaryAccounts`, jmap/src/api/session.rs), never
    /// in the session-level `capabilities`, so the current session's accounts are read first; the
    /// session-level list stays as a fallback for servers that put it there.
    pub fn is_stalwart(&self) -> bool {
        self.has(STALWART_CAP) || session_is_stalwart(&self.live.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// Who owns cached sync states: server, user and account. Account ids alone repeat across
    /// servers (Stalwart's are short sequential ids), and a state must never cross accounts.
    pub fn state_key(&self) -> String { self.key_for(&self.account) }

    /// [`state_key`](Self::state_key) for another account this login reaches (the account a
    /// capability's objects live in): per-account state is kept under it, never the bare id.
    pub fn key_for(&self, account: &str) -> String {
        format!("{}\n{account}", self.login_key())
    }

    /// `X/set` with `update`, split by maxObjectsInSet; returns (updated, failed descriptions).
    pub fn update(&self, method: &str, account: &str, patches: Vec<(String, Value)>) -> R<(usize, Vec<String>)> {
        let mut ok = 0;
        let mut bad = vec![];
        for chunk in patches.chunks(self.max_set()) {
            let upd: Map<String, Value> = chunk.iter().cloned().collect();
            let r = self.call(json!([[method, {"accountId": account, "update": upd}, "u"]]))?;
            ok += r[0][1]["updated"].as_object().map(|o| o.len()).unwrap_or(0);
            if let Some(nu) = r[0][1]["notUpdated"].as_object() {
                bad.extend(nu.iter().map(|(id, err)| format!("{id}: {}", set_error(err))));
            }
        }
        Ok((ok, bad))
    }

    /// Every id a `X/query` matches, paged by position (the server may cap `limit`, RFC 8620 §5.5).
    pub fn query_all(&self, method: &str, account: &str, args: Value) -> R<Vec<Value>> {
        let mut ids: Vec<Value> = vec![];
        loop {
            let mut a = args.clone();
            a["accountId"] = json!(account);
            a["position"] = json!(ids.len());
            a["calculateTotal"] = json!(true);
            if a.get("limit").is_none() { a["limit"] = json!(5000); }
            let r = self.call(json!([[method, a, "q"]]))?;
            let response = r.first().filter(|r| r[0] == method).ok_or("The server did not return a query result.")?;
            let page = response[1]["ids"].as_array().cloned().ok_or("The server did not return query IDs.")?;
            let total = response[1]["total"].as_u64().map(|t| t as usize);
            if page.is_empty() { break; }
            ids.extend(page);
            if total.is_none_or(|t| ids.len() >= t) || ids.len() > 1_000_000 { break; }
        }
        Ok(ids)
    }

    /// `X/get` for many ids: chunks of maxObjectsInGet, several chunks per request (maxCallsInRequest).
    pub fn get_all(&self, method: &str, account: &str, ids: &[Value], properties: Option<&Value>) -> R<Vec<Value>> {
        let chunks: Vec<&[Value]> = ids.chunks(self.max_get()).collect();
        let mut out = vec![];
        for group in chunks.chunks(self.max_calls()) {
            let calls: Vec<Value> = group.iter().enumerate().map(|(i, ch)| {
                let mut a = json!({"accountId": account, "ids": ch});
                if let Some(p) = properties { a["properties"] = p.clone(); }
                json!([method, a, format!("g{i}")])
            }).collect();
            for r in self.call(Value::Array(calls))? {
                out.extend(r[1]["list"].as_array().cloned().unwrap_or_default());
            }
        }
        Ok(out)
    }

    pub(crate) fn get_email_exact(&self, account: &str, ids: &[Value], properties: &Value) -> R<Vec<Value>> {
        let rows = self.get_all("Email/get", account, ids, Some(properties))?;
        validate_email_ids(ids, &rows)?;
        Ok(rows)
    }

    /// `X/changes` (RFC 8620 §5.2). `Ok(None)` when the server can't compute a delta from `since`
    /// (cannotCalculateChanges, any method error, or a Stalwart state that went backwards):
    /// the caller then re-fetches in full.
    pub fn changes(&self, ty: &str, account: &str, since: &str, max: Option<usize>) -> R<Option<Changes>> {
        let mut a = json!({"accountId": account, "sinceState": since});
        if let Some(m) = max { a["maxChanges"] = json!(m); }
        let r = self.request(json!([[format!("{ty}/changes"), a, "c"]]))?;
        Ok(r.first().and_then(|x| parse_changes(x, since, self.is_stalwart())))
    }

    // ------------------------------------------------------------------
    // Mailboxes (RFC 8621 §2)
    // ------------------------------------------------------------------

    pub fn mailboxes(&self) -> R<Vec<Value>> {
        Ok(self.mailboxes_with_state()?.0)
    }

    /// The whole folder tree and its Mailbox `state` (RFC 8620 §5.1), for a later Mailbox/changes.
    pub fn mailboxes_with_state(&self) -> R<(Vec<Value>, Option<String>)> {
        let r = self.call(json!([["Mailbox/get", {"accountId": self.account, "ids": null, "properties": MAILBOX_PROPERTIES}, "0"]]))?;
        let mut list = r.first().filter(|reply| reply[0] == "Mailbox/get")
            .and_then(|reply| reply[1]["list"].as_array()).cloned()
            .ok_or("The server did not return a mailbox list.")?;
        let mut state = r[0][1]["state"].as_str().map(String::from);
        // Stalwart may cut ids:null at maxObjectsInGet: page through Mailbox/query then.
        if list.len() >= self.max_get() {
            // the state first: a delta from it can only repeat, never miss, what the pages read
            let r = self.call(json!([["Mailbox/get", {"accountId": self.account, "ids": [], "properties": ["id"]}, "s"]]))?;
            state = r[0][1]["state"].as_str().map(String::from);
            let ids = self.query_all("Mailbox/query", &self.account, json!({}))?;
            list = self.get_all("Mailbox/get", &self.account, &ids, Some(&json!(MAILBOX_PROPERTIES)))?;
        }
        self.remember_roles(&list);
        Ok((list, state))
    }

    fn remember_roles(&self, list: &[Value]) {
        let roles = list.iter().filter_map(|m| Some((m["role"].as_str()?.to_string(), m["id"].as_str()?.to_string()))).collect();
        *self.roles.lock().unwrap() = Some((std::time::Instant::now(), roles));
    }

    /// Role -> mailbox id (inbox, drafts, sent, ...). Cached for a few minutes: every send, move
    /// and push used to fetch the whole folder tree just for this.
    pub fn role_ids(&self) -> R<HashMap<String, String>> {
        if let Some((at, r)) = self.roles.lock().unwrap().as_ref() {
            if at.elapsed() < std::time::Duration::from_secs(300) { return Ok(r.clone()); }
        }
        let list = self.mailboxes()?;
        Ok(list.iter().filter_map(|m| Some((m["role"].as_str()?.to_string(), m["id"].as_str()?.to_string()))).collect())
    }

    /// Bring a folder list up to date with Mailbox/changes (RFC 8621 §2.2) instead of re-reading
    /// the tree. `Ok(None)`: the server can't give a delta from `since`; re-fetch in full.
    /// When only counts changed (`updatedProperties`), only those properties are fetched.
    pub fn mailbox_delta(&self, since: &str, have: &[Value]) -> R<Option<(Vec<Value>, String)>> {
        let (mut created, mut updated, mut destroyed) = (vec![], vec![], vec![]);
        let mut props: Option<Vec<String>> = Some(vec![]);
        let mut state = since.to_string();
        for _ in 0..20 {
            let Some(ch) = self.changes("Mailbox", &self.account, &state, None)? else { return Ok(None) };
            created.extend(ch.created);
            updated.extend(ch.updated);
            destroyed.extend(ch.destroyed);
            props = match (props, ch.updated_properties) {
                (Some(mut a), Some(b)) => { a.extend(b); Some(a) }
                _ => None,
            };
            state = ch.new_state;
            if !ch.has_more {
                let gone: std::collections::HashSet<&String> = destroyed.iter().collect();
                let fetch_full: Vec<Value> = created.iter().filter(|i| !gone.contains(i)).map(|i| json!(i)).collect();
                let partial = props.as_ref().filter(|p| !p.is_empty() && p.iter().all(|x| MAILBOX_PROPERTIES.contains(&x.as_str())));
                let upd: Vec<&String> = updated.iter().filter(|i| !gone.contains(i) && !created.contains(i)).collect();
                // a counts-only fetch is merged into a cached folder; one the cache lacks is
                // fetched whole, or it would join the tree with no name, parent or role
                let (fetch_upd, missing) = split_known(&upd, have, partial.is_some());
                let fetch_full: Vec<Value> = fetch_full.into_iter().chain(missing).collect();
                let mut fetched = self.get_all("Mailbox/get", &self.account, &fetch_full, Some(&json!(MAILBOX_PROPERTIES)))?;
                let upd_props = match partial {
                    Some(p) => { let mut p = p.clone(); p.push("id".into()); json!(p) }
                    None => json!(MAILBOX_PROPERTIES),
                };
                fetched.extend(self.get_all("Mailbox/get", &self.account, &fetch_upd, Some(&upd_props))?);
                let list = apply_object_delta(have, &destroyed, &fetched);
                self.remember_roles(&list);
                return Ok(Some((list, state)));
            }
        }
        Ok(None)
    }

    pub fn create_mailbox(&self, name: &str, parent: Option<&str>) -> R<String> {
        let r = self.call(json!([["Mailbox/set", {"accountId": self.account, "create": {"n": {"name": name, "parentId": parent, "isSubscribed": true}}}, "m"]]))?;
        created_id(&r[0][1], "n")
    }

    pub fn rename_mailbox(&self, id: &str, name: &str) -> R<()> {
        let (_, bad) = self.update("Mailbox/set", &self.account, vec![(id.into(), json!({"name": name}))])?;
        if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) }
    }

    pub fn delete_mailbox(&self, id: &str) -> R<()> {
        let r = self.call(json!([["Mailbox/set", {"accountId": self.account, "destroy": [id], "onDestroyRemoveEmails": false}, "d"]]))?;
        self.roles.lock().unwrap().take();
        match r[0][1]["notDestroyed"][id].as_object() {
            Some(err) => Err(set_error(&Value::Object(err.clone()))),
            None => Ok(()),
        }
    }

    /// Move a folder under another (None: to the top level).
    pub fn move_mailbox(&self, id: &str, parent: Option<&str>) -> R<()> {
        let (_, bad) = self.update("Mailbox/set", &self.account, vec![(id.into(), json!({"parentId": parent}))])?;
        self.roles.lock().unwrap().take();
        if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) }
    }

    /// Delete folder `id` and its subfolders without destroying a message: those only in them go
    /// to Trash, the others just leave them (`folders::delete_plan`); then the folders, deepest
    /// first. Returns how many messages went to Trash.
    pub fn delete_folder_tree(&self, list: &[Value], id: &str) -> R<usize> {
        // never a system folder (Inbox, Sent, Archive...), here or nested inside
        if crate::folders::subtree_has_role(list, id) { return Err("It holds a system folder (Inbox, Sent, Archive...), which is not deleted.".into()); }
        let trash = self.role_ids()?.get("trash").cloned().ok_or("This account has no Trash folder.")?;
        let mut emails: Vec<(String, Value)> = vec![];
        for f in crate::folders::subtree(list, id) {
            let ids = self.query_all("Email/query", &self.account, json!({"filter": {"inMailbox": f}}))?;
            let got = self.get_all("Email/get", &self.account, &ids, Some(&json!(["id", "mailboxIds"])))?;
            for m in got {
                let Some(eid) = m["id"].as_str() else { continue };
                if emails.iter().any(|(e, _)| e == eid) { continue; }
                emails.push((eid.to_string(), m["mailboxIds"].clone()));
            }
        }
        let (updates, order) = crate::folders::delete_plan(list, id, &emails, &trash);
        let to_trash = updates.iter().filter(|(_, p)| p["mailboxIds"].get(&trash).is_some()).count();
        let (_, bad) = self.update("Email/set", &self.account, updates)?;
        if !bad.is_empty() { return Err(bad.join("; ")); }
        for f in order { self.delete_mailbox(&f)?; }
        Ok(to_trash)
    }

    /// Subscribe or unsubscribe a folder (Mailbox isSubscribed, RFC 8621 2).
    pub fn set_mailbox_subscribed(&self, id: &str, on: bool) -> R<()> {
        let (updated, bad) = self.update("Mailbox/set", &self.account, vec![(id.into(), json!({"isSubscribed": on}))])?;
        if !bad.is_empty() { return Err(bad.join("; ")); }
        if updated == 1 { Ok(()) } else { Err("The server did not confirm the subscription change.".into()) }
    }

    /// Give a folder a standard role (None removes its role), taking the role off the folder that
    /// held it first: one request per update, in order (Bulwark setMailboxRole).
    pub fn set_mailbox_role(&self, list: &[Value], id: &str, role: Option<&str>) -> R<()> {
        let retention = crate::folders::changed_retention_roles(list, id, role);
        crate::retention::change_roles(&self.account_scope(), &retention, || self.write_mailbox_role(list, id, role))
    }

    fn write_mailbox_role(&self, list: &[Value], id: &str, role: Option<&str>) -> Result<(), crate::retention::RoleWriteError> {
        use crate::retention::RoleWriteError::{MayHaveApplied, NotApplied};
        let mut cleared: Vec<String> = vec![];
        let mut result = Ok(());
        for (i, (name, patch)) in crate::folders::role_patches(list, id, role).into_iter().enumerate() {
            let r = self.call(json!([["Mailbox/set", {"accountId": self.account, "update": {&name: patch}}, "u"]]))
                .map_err(MayHaveApplied).and_then(|rows| {
                let missing = || MayHaveApplied("The server did not confirm the role change.".into());
                let body = &rows.first().filter(|r| r[0] == "Mailbox/set").ok_or_else(missing)?[1];
                let updated = &body["updated"];
                if let Some(err) = body["notUpdated"].get(&name).filter(|e| e.is_object()) {
                    let reason = format!("{name}: {}", set_error(err));
                    let none_updated = updated.is_null() || updated.as_object().is_some_and(Map::is_empty);
                    return Err(if i == 0 && none_updated { NotApplied(reason) } else { MayHaveApplied(reason) });
                }
                if updated.get(&name).is_some() { Ok(()) } else { Err(missing()) }
            });
            match r {
                Ok(()) => if name != id { cleared.push(name) },
                Err(e) => { result = Err(e); break }
            }
        }
        if result.is_err() {
            // the new holder could not be set: the old one gets its role back
            for h in cleared { let _ = self.update("Mailbox/set", &self.account, vec![(h, json!({"role": role}))]); }
        }
        self.roles.lock().unwrap().take();
        result
    }

    /// Freeze the IDs before showing the Empty Trash or Junk confirmation.
    pub(crate) fn empty_mailbox_snapshot(&self, folder: &str) -> R<Vec<(String, DeleteConfirmation)>> {
        let ids = self.query_all("Email/query", &self.account, json!({"filter": {"inMailbox": folder}}))?;
        let requested = ids.iter().map(|id| id.as_str().ok_or("The server returned an invalid message ID."))
            .collect::<Result<HashSet<_>, _>>()?;
        let messages = self.get_all("Email/get", &self.account, &ids, Some(&json!(["id", "mailboxIds"])))?;
        let mut seen = HashSet::new();
        Ok(messages.into_iter().filter_map(|message| {
            let id = message["id"].as_str()?;
            if !requested.contains(id) || !seen.insert(id.to_string()) { return None; }
            let confirmation = DeleteConfirmation::new(&message, DeleteReason::Empty(folder.into()))?;
            confirmation.mailboxes.iter().any(|mailbox| mailbox == folder).then(|| (id.into(), confirmation))
        }).collect())
    }

    /// Read the exact Email state corresponding to a single batch of objects.
    pub(crate) fn email_snapshot(&self, ids: &[String], properties: &[&str]) -> R<(String, Vec<Value>)> {
        let replies = self.call(json!([["Email/get", {
            "accountId": self.account, "ids": ids, "properties": properties
        }, "g"]]))?;
        let reply = &replies[0];
        if reply[0] != "Email/get" || reply[2] != "g" { return Err("The server did not confirm the message read.".into()); }
        let state = reply[1]["state"].as_str().ok_or("The server did not return the message state.")?;
        let list = reply[1]["list"].as_array().ok_or("The server did not return the messages.")?;
        Ok((state.into(), list.clone()))
    }

    /// The final scope check reads the mailbox selection and Email state in the same request.
    pub(crate) fn read_scope_snapshot(&self) -> R<(Vec<Value>, String)> {
        let reply = self.call(json!([
            ["Mailbox/get", {"accountId": self.account, "ids": null, "properties": MAILBOX_PROPERTIES}, "m"],
            ["Email/get", {"accountId": self.account, "ids": [], "properties": ["id"]}, "e"],
        ]))?;
        let boxes = reply.iter().find(|r| r[0] == "Mailbox/get" && r[2] == "m")
            .and_then(|r| r[1]["list"].as_array()).ok_or("The server did not confirm the mailbox selection.")?;
        if boxes.len() >= self.max_get() {
            // A capped Mailbox/get needs a paged read. Check its state again together
            // with Email state so an intervening mailbox change invalidates the result.
            let (boxes, mailbox_state) = self.mailboxes_with_state()?;
            let reply = self.call(json!([
                ["Mailbox/get", {"accountId": self.account, "ids": [], "properties": ["id"]}, "m"],
                ["Email/get", {"accountId": self.account, "ids": [], "properties": ["id"]}, "e"],
            ]))?;
            let state = reply.iter().find(|r| r[0] == "Mailbox/get" && r[2] == "m").and_then(|r| r[1]["state"].as_str());
            if state.is_none() || state != mailbox_state.as_deref() {
                return Err("The mailboxes changed during verification. Run Mark all as read again.".into());
            }
            return Ok((boxes, read_state_at(&reply, "e")?));
        }
        Ok((boxes.clone(), read_state_at(&reply, "e")?))
    }

    /// None is an explicit stateMismatch. The caller must re-read before another attempt.
    pub(crate) fn email_set_in_state(&self, state: &str, mut args: Value) -> R<Option<Value>> {
        args["accountId"] = json!(self.account);
        args["ifInState"] = json!(state);
        let replies = self.request(json!([["Email/set", args, "set"]]))?;
        let reply = replies.first().filter(|r| r[2] == "set").ok_or("The server did not answer the message change.")?;
        match reply[0].as_str() {
            Some("Email/set") => Ok(Some(reply[1].clone())),
            Some("error") if reply[1]["type"] == "stateMismatch" => Ok(None),
            Some("error") => Err(method_error(&reply[1])),
            _ => Err("The server did not confirm the message change.".into()),
        }
    }

    /// Delete only the confirmed versions of the messages' mailbox memberships.
    pub(crate) fn destroy_confirmed(&self, targets: &[(String, DeleteConfirmation)]) -> Vec<(String, String)> {
        let mut failures = Vec::new();
        for batch in targets.chunks(self.max_get().min(self.max_set())) {
            match self.destroy_confirmed_batch(batch, &|_| Ok(())) {
                Ok(bad) => failures.extend(bad),
                Err(error) => failures.extend(batch.iter().map(|(id, _)| (id.clone(), error.clone()))),
            }
        }
        failures
    }

    /// The shared guarded delete for one batch. The caller checks permission before each read or write.
    pub(crate) fn destroy_confirmed_batch(&self, targets: &[(String, DeleteConfirmation)],
        before: &dyn Fn(bool) -> R<()>) -> R<Vec<(String, String)>> {
        if targets.is_empty() { return Ok(Vec::new()); }
        let ids = targets.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        for _ in 0..4 {
            before(false)?;
            let (state, messages) = self.email_snapshot(&ids, &["id", "mailboxIds"])?;
            let folders = if targets.iter().any(|(_, target)| target.reason != DeleteReason::Setting) {
                before(false)?;
                self.mailboxes()?
            } else { Vec::new() };
            let roles = folders.iter().filter_map(|m| Some((m["id"].as_str()?, m["role"].as_str()?))).collect::<HashMap<_, _>>();
            let by_id = messages.iter().filter_map(|m| Some((m["id"].as_str()?, m))).collect::<HashMap<_, _>>();
            let mut eligible = Vec::new();
            let mut skipped = Vec::new();
            for (id, expected) in targets {
                let Some(message) = by_id.get(id.as_str()) else { continue };
                if expected.allows(message, &roles) { eligible.push(id); }
                else { skipped.push((id.clone(), "The message’s folders changed since confirmation.".into())); }
            }
            if eligible.is_empty() { return Ok(skipped); }
            before(true)?;
            let Some(reply) = self.email_set_in_state(&state, json!({"destroy": eligible}))? else { continue };
            for id in eligible {
                if let Some(error) = reply["notDestroyed"].get(id) {
                    if error["type"] != "notFound" { skipped.push((id.clone(), set_error(error))); }
                } else if !reply["destroyed"].as_array().is_some_and(|gone| gone.iter().any(|value| value == id.as_str())) {
                    skipped.push((id.clone(), "The server did not confirm the deletion.".into()));
                }
            }
            return Ok(skipped);
        }
        Err("The mailbox kept changing. Confirm the deletion again.".into())
    }
    // ------------------------------------------------------------------
    // Email list / read (RFC 8621 §4)
    // ------------------------------------------------------------------

    /// One page of a list. Returns (emails, total, thread sizes by thread id).
    pub fn list(&self, filter: Value, position: usize, limit: usize) -> R<(Vec<Value>, usize, HashMap<String, usize>)> {
        let p = self.list_page(filter, position, None, limit, false)?;
        Ok((p.emails, p.total, p.threads))
    }

    /// One page of a list with the states needed to keep it current (Email/queryChanges,
    /// Email/changes, Thread/changes). With `anchor` the page starts right after that message
    /// (RFC 8620 §5.5 anchor/anchorOffset), so mail arriving meanwhile can't shift the page;
    /// an anchor the server no longer finds falls back to `position`.
    pub fn list_page(&self, filter: Value, position: usize, anchor: Option<&str>, limit: usize, collapse: bool) -> R<ListPage> {
        self.list_page_sorted(filter, position, anchor, limit, self.folder_list_sort(collapse), collapse)
    }

    pub(crate) fn list_page_recent(&self, filter: Value, position: usize, anchor: Option<&str>, limit: usize, collapse: bool) -> R<ListPage> {
        self.list_page_sorted(filter, position, anchor, limit, list_sort(), collapse)
    }

    fn folder_list_sort(&self, collapse: bool) -> Value {
        let mut sort = list_sort();
        // For a collapsed query the pin ranks the thread, leaving the newest
        // message first among its own replies.
        let property = if collapse { "someInThreadHaveKeyword" } else { "hasKeyword" };
        let account = &self.session["accounts"][&self.account]["accountCapabilities"]["urn:ietf:params:jmap:mail"];
        let server = &self.session["capabilities"]["urn:ietf:params:jmap:mail"];
        let supported = [account, server].iter().any(|cap| cap["emailQuerySortOptions"].as_array().is_some_and(|opts| opts.iter().any(|v| v == property)));
        if supported {
            sort.as_array_mut().unwrap().insert(0, json!({"property": property, "keyword": "$pinned", "isAscending": false}));
        }
        sort
    }

    fn list_page_sorted(&self, filter: Value, position: usize, anchor: Option<&str>, limit: usize, sort: Value, collapse: bool) -> R<ListPage> {
        let mut q = json!({
            "accountId": self.account, "filter": filter.clone(), "sort": sort,
            "position": position, "limit": limit, "calculateTotal": true
        });
        if collapse { q["collapseThreads"] = json!(true); }
        if let Some(a) = anchor {
            q["anchor"] = json!(a);
            q["anchorOffset"] = json!(1);
            q.as_object_mut().unwrap().remove("position");
        }
        let props = email_list_properties();
        if limit > self.max_get() {
            // the ids would not fit one Email/get (maxObjectsInGet): fetch them in chunks
            // the states come from the same request as the ids, so a later delta misses nothing
            let r = self.request(json!([["Email/query", q, "0"],
                ["Email/get", {"accountId": self.account, "ids": [], "properties": ["id"]}, "e"],
                ["Thread/get", {"accountId": self.account, "ids": []}, "t"]]))?;
            if r.is_empty() { return Err("The server returned an incomplete list page.".into()); }
            if r[0][0] == "error" {
                if anchor.is_some() && r[0][1]["type"] == "anchorNotFound" { return self.list_page_sorted(filter, position, None, limit, sort, collapse); }
                if sort[0]["property"] != "receivedAt" && r[0][1]["type"] == "unsupportedSort" {
                    return self.list_without_pin_sort(filter, position, anchor, limit, collapse);
                }
                return Err(method_error(&r[0][1]));
            }
            if r.len() != 3 { return Err("The server returned an incomplete list page.".into()); }
            let states = &r[1..];
            let ids = list_page_ids(&r[0][1], position, limit, anchor)?;
            let mut emails = self.get_email_exact(&self.account, ids, &props)?;
            for m in &mut emails { self.annotate_sender(m, false); }
            let order: HashMap<&str, usize> = ids.iter().enumerate().filter_map(|(i, v)| Some((v.as_str()?, i))).collect();
            emails.sort_by_key(|m| order.get(m["id"].as_str().unwrap_or("")).copied().unwrap_or(usize::MAX));
            let tids: Vec<Value> = emails.iter().filter_map(|m| m["threadId"].as_str().map(String::from)).collect::<std::collections::BTreeSet<_>>().into_iter().map(Value::from).collect();
            let thread_list = self.get_all("Thread/get", &self.account, &tids, None)?;
            let threads = thread_sizes(&thread_list);
            if collapse { self.fill_conversations(&self.account, &filter, &mut emails, &thread_list, r[0][1]["queryState"].as_str())?; }
            return Ok(ListPage {
                emails, total: r[0][1]["total"].as_u64().unwrap_or(0) as usize, threads,
                query_state: r[0][1]["queryState"].as_str().map(String::from),
                email_state: states[0][1]["state"].as_str().map(String::from),
                thread_state: states[1][1]["state"].as_str().map(String::from),
                can_calculate_changes: r[0][1]["canCalculateChanges"].as_bool().unwrap_or(false),
                mail_scope: None,
            });
        }
        let r = self.request(json!([
            ["Email/query", q, "0"],
            ["Email/get", {
                "accountId": self.account,
                "#ids": {"resultOf": "0", "name": "Email/query", "path": "/ids"},
                "properties": props
            }, "1"],
            ["Thread/get", {
                "accountId": self.account,
                "#ids": {"resultOf": "1", "name": "Email/get", "path": "/list/*/threadId"}
            }, "2"]
        ]))?;
        if r.is_empty() { return Err("The server returned an incomplete list page.".into()); }
        if r[0][0] == "error" && anchor.is_some() && r[0][1]["type"] == "anchorNotFound" {
            return self.list_page_sorted(filter, position, None, limit, sort, collapse);
        }
        if r[0][0] == "error" && r[0][1]["type"] == "unsupportedSort" && sort[0]["property"] != "receivedAt" {
            return self.list_without_pin_sort(filter, position, anchor, limit, collapse);
        }
        if let Some(err) = r.iter().find(|x| x[0] == "error") { return Err(method_error(&err[1])); }
        if r.len() != 3 { return Err("The server returned an incomplete list page.".into()); }
        let mut emails = r[1][1]["list"].as_array().cloned().ok_or("The server returned an incomplete list page.")?;
        let ids = list_page_ids(&r[0][1], position, limit, anchor)?;
        validate_email_ids(ids, &emails)?;
        let order: HashMap<_, _> = ids.iter().enumerate().filter_map(|(i, id)| Some((id.as_str()?, i))).collect();
        emails.sort_by_key(|m| order.get(m["id"].as_str().unwrap_or("")).copied().unwrap_or(usize::MAX));
        for m in &mut emails { self.annotate_sender(m, false); }
        let threads = r[2][1]["list"].as_array().map(Vec::as_slice).unwrap_or_default();
        if collapse { self.fill_conversations(&self.account, &filter, &mut emails, threads, r[0][1]["queryState"].as_str())?; }
        Ok(ListPage {
            total: r[0][1]["total"].as_u64().unwrap_or(0) as usize,
            emails,
            threads: thread_sizes(threads),
            query_state: r[0][1]["queryState"].as_str().map(String::from),
            email_state: r[1][1]["state"].as_str().map(String::from),
            thread_state: r[2][1]["state"].as_str().map(String::from),
            can_calculate_changes: r[0][1]["canCalculateChanges"].as_bool().unwrap_or(false),
            mail_scope: None,
        })
    }

    fn list_without_pin_sort(&self, filter: Value, pos: usize, anchor: Option<&str>, limit: usize, collapse: bool) -> R<ListPage> {
        let mut page = self.list_page_sorted(filter, pos, anchor, limit, list_sort(), collapse)?;
        // This state belongs to the fallback sort, so don't feed it to the
        // preferred sort's queryChanges.
        page.can_calculate_changes = false;
        Ok(page)
    }

    /// Fetch the other messages of the returned threads, then intersect them with
    /// the view's filter. Bodies and search snippets still belong to the representative.
    /// Fetch a bounded set of recent members. Full membership is resolved on demand
    /// before a conversation-wide action. Thread/get still supplies the full count.
    pub fn fill_conversations(&self, account: &str, filter: &Value, rows: &mut [Value], threads: &[Value], state: Option<&str>) -> R<()> {
        const RECENT: usize = crate::thread_rows::HYDRATION_LIMIT;
        let leads: std::collections::HashSet<_> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
        let mut ids = std::collections::BTreeSet::new();
        let mut partial = std::collections::HashSet::new();
        for thread in threads {
            let Some(all) = thread["emailIds"].as_array() else { continue };
            let others = all.iter().rev().filter_map(Value::as_str).filter(|id| !leads.contains(id));
            ids.extend(others.take(RECENT - 1));
            if all.len() > RECENT {
                if let Some(key) = thread["id"].as_str() { partial.insert(key.to_string()); }
            }
        }
        let ids: Vec<_> = ids.into_iter().map(Value::from).collect();
        let props = email_list_properties();
        let others = self.get_email_exact(account, &ids, &props)?;
        let hits = if others.iter().any(|m| crate::thread_rows::matches(filter, m).is_none()) {
            Some(self.conversation_hits(account, filter, state)?)
        } else { None };
        let mut groups = HashMap::<String, Vec<Value>>::new();
        for m in others {
            let Some(t) = m["threadId"].as_str() else { continue; };
            let includes = crate::thread_rows::matches(filter, &m).unwrap_or_else(|| {
                let h = hits.as_ref().unwrap();
                let matches = m["id"].as_str().is_some_and(|id| h.ids.contains(id));
                if !matches && !h.complete { partial.insert(t.to_string()); }
                matches
            });
            if includes { groups.entry(t.to_string()).or_default().push(m); }
        }
        let me = self.session["username"].as_str().unwrap_or(&self.username);
        for row in rows {
            let key = row["threadId"].as_str().unwrap_or("").to_string();
            let members = groups.remove(&key).unwrap_or_default();
            crate::thread_rows::attach(row, members, me);
            if partial.contains(&key) { row["__threadPartial"] = json!(true); }
            else if let Some(obj) = row.as_object_mut() { obj.remove("__threadPartial"); }
        }
        Ok(())
    }

    fn conversation_hits(&self, account: &str, filter: &Value, state: Option<&str>) -> R<Arc<SearchHits>> {
        const LIMIT: usize = 4096;
        const CACHE_SIZE: usize = 8;
        if state.is_none() { return self.bounded_hits(account, filter, LIMIT).map(Arc::new); }
        let key = (self.key_for(account), filter.to_string(), state.unwrap_or("").to_string());
        // Serialize a cache miss so prefetch, push and paging cannot all scan the
        // same result for the same account and state.
        let mut cache = self.search_hits.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = cache.iter().position(|(k, _)| k == &key) {
            let entry = cache.remove(i).unwrap();
            let value = entry.1.clone();
            cache.push_front(entry);
            return Ok(value);
        }
        let value = Arc::new(self.bounded_hits(account, filter, LIMIT)?);
        cache.push_front((key, value.clone()));
        cache.truncate(CACHE_SIZE);
        Ok(value)
    }

    fn bounded_hits(&self, account: &str, filter: &Value, cap: usize) -> R<SearchHits> {
        let mut ids = std::collections::HashSet::new();
        let mut position = 0;
        let mut state = None;
        while position < cap {
            let r = self.call(json!([["Email/query", {"accountId": account, "filter": filter,
                "sort": list_sort(), "position": position, "limit": (cap - position).min(1024), "calculateTotal": true}, "hits"]]))?;
            let p = r.first().map(|r| &r[1]).ok_or("The server did not return search results.")?;
            let now = p["queryState"].as_str().unwrap_or("");
            if state.as_deref().is_some_and(|old| old != now) { return Ok(SearchHits { ids, complete: false }); }
            state = Some(now.to_string());
            let page = p["ids"].as_array().ok_or("The server did not return search ids.")?;
            position += page.len();
            ids.extend(page.iter().filter_map(Value::as_str).map(String::from));
            if page.is_empty() || p["total"].as_u64().is_some_and(|n| position as u64 >= n) {
                return Ok(SearchHits { ids, complete: true });
            }
        }
        Ok(SearchHits { ids, complete: false })
    }

    /// Resolve an incomplete row on user action. Stalwart can scope full-text to
    /// the thread. Other servers use Thread/get and the ordinary search cap.
    pub fn complete_conversation(&self, filter: &Value, thread: &str) -> R<Vec<Value>> {
        const ACTION_LIMIT: usize = 16_384;
        let real_ids = if self.is_stalwart() {
            let scoped = json!({"operator": "AND", "conditions": [filter, {"inThread": thread}]});
            match self.bounded_hits(&self.account, &scoped, ACTION_LIMIT) {
                Ok(hits) if hits.complete => Some(hits.ids.into_iter().map(Value::from).collect::<Vec<_>>()),
                Ok(_) => return Err("This conversation has too many matching messages for one action.".into()),
                Err(_) => None,
            }
        } else { None };
        let exact = real_ids.is_some();
        let ids = match real_ids {
            Some(ids) => ids,
            None => {
                let threads = self.get_all("Thread/get", &self.account, &[json!(thread)], None)?;
                threads.first().and_then(|t| t["emailIds"].as_array().cloned()).unwrap_or_default()
            }
        };
        if ids.len() > ACTION_LIMIT { return Err("This conversation has too many messages for one action.".into()); }
        let rows = self.get_all("Email/get", &self.account, &ids, Some(&email_list_properties()))?;
        if exact { return Ok(rows.into_iter().filter(|m| m["threadId"] == thread).collect()); }
        let hits = if rows.iter().any(|m| crate::thread_rows::matches(filter, m).is_none()) {
            let hits = self.bounded_hits(&self.account, filter, ACTION_LIMIT)?;
            if !hits.complete { return Err("This search is too broad to resolve all conversation members. Narrow the search first.".into()); }
            Some(hits.ids)
        } else { None };
        Ok(rows.into_iter().filter(|m| crate::thread_rows::matches(filter, m).unwrap_or_else(|| {
            m["id"].as_str().is_some_and(|id| hits.as_ref().is_some_and(|h| h.contains(id)))
        })).collect())
    }

    /// What changed in a list since its states, in one request (RFC 8620 §5.2/§5.6):
    /// Email/changes (messages updated in place), Email/queryChanges (membership and position),
    /// Thread/changes (conversation sizes), and the Email/get / Thread/get of what moved.
    /// `Ok(None)`: no delta possible (cannotCalculateChanges, tooManyChanges, a state that went
    /// backwards, too many changes): re-query the list instead.
    pub fn list_delta(&self, filter: &Value, query_state: &str, email_state: &str, thread_state: &str, collapse: bool, loaded: &[Value]) -> R<Option<ListDelta>> {
        const MAX: usize = 256;
        if self.max_calls() < 7 { return Ok(None); }
        let max = MAX.min(self.max_get());
        let acc = &self.account;
        let props = email_list_properties();
        let mut query = json!({"accountId": acc, "filter": filter, "sort": self.folder_list_sort(collapse),
            "sinceQueryState": query_state, "calculateTotal": true});
        if collapse { query["collapseThreads"] = json!(true); }
        let r = self.request(json!([
            ["Email/changes", {"accountId": acc, "sinceState": email_state, "maxChanges": max}, "c"],
            ["Email/queryChanges", query, "q"],
            ["Email/get", {"accountId": acc, "#ids": {"resultOf": "q", "name": "Email/queryChanges", "path": "/added/*/id"}, "properties": props}, "a"],
            ["Email/get", {"accountId": acc, "#ids": {"resultOf": "c", "name": "Email/changes", "path": "/updated"}, "properties": props}, "u"],
            ["Thread/changes", {"accountId": acc, "sinceState": thread_state, "maxChanges": max}, "tc"],
            ["Thread/get", {"accountId": acc, "#ids": {"resultOf": "tc", "name": "Thread/changes", "path": "/updated"}}, "tu"],
            ["Thread/get", {"accountId": acc, "#ids": {"resultOf": "tc", "name": "Thread/changes", "path": "/created"}}, "tn"],
        ]))?;
        if r.len() < 7 || r.iter().any(|x| x[0] == "error") { return Ok(None); }
        let stalwart = self.is_stalwart();
        let Some(ec) = parse_changes(&r[0], email_state, stalwart) else { return Ok(None) };
        let Some(tc) = parse_changes(&r[4], thread_state, stalwart) else { return Ok(None) };
        if ec.has_more || tc.has_more { return Ok(None); }
        let qc = &r[1][1];
        let Some(new_query_state) = qc["newQueryState"].as_str() else { return Ok(None) };
        if stalwart && went_back(query_state, new_query_state) { return Ok(None); }
        let mut emails: HashMap<String, Value> = HashMap::new();
        for m in r[2][1]["list"].as_array().into_iter().flatten().chain(r[3][1]["list"].as_array().into_iter().flatten()) {
            if let Some(id) = m["id"].as_str() {
                let mut message = m.clone();
                self.annotate_sender(&mut message, false);
                emails.insert(id.to_string(), message);
            }
        }
        let mut threads = thread_sizes(r[5][1]["list"].as_array().map(|v| v.as_slice()).unwrap_or(&[]));
        threads.extend(thread_sizes(r[6][1]["list"].as_array().map(|v| v.as_slice()).unwrap_or(&[])));
        let mut delta = ListDelta {
            removed: qc["removed"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            added: qc["added"].as_array().map(|a| a.iter().filter_map(|x| Some((x["id"].as_str()?.to_string(), x["index"].as_u64()? as usize))).collect()).unwrap_or_default(),
            emails,
            destroyed_threads: tc.destroyed,
            threads,
            total: qc["total"].as_u64().map(|t| t as usize),
            query_state: new_query_state.to_string(),
            email_state: ec.new_state,
            thread_state: tc.new_state,
        };
        if collapse {
            let mut rows = loaded.to_vec();
            let mut total = loaded.len();
            apply_list_delta(&mut rows, &mut total, &mut HashMap::new(), &delta);
            if rows.len() < loaded.len().min(total) { return Ok(None); }
            // A keyword or mailbox change to an older reply may leave the query id
            // unchanged. Refresh those threads too, and leave unrelated cached rows alone.
            let created: Vec<_> = ec.created.iter().filter(|id| !delta.emails.contains_key(*id)).cloned().map(Value::from).collect();
            let created = self.get_all("Email/get", acc, &created, Some(&json!(["id", "threadId"])))?;
            let touched: std::collections::HashSet<_> = delta.emails.values().chain(&created).filter_map(crate::thread_rows::key)
                .chain(delta.threads.keys().map(String::as_str)).collect();
            let destroyed: std::collections::HashSet<_> = ec.destroyed.iter().map(String::as_str).collect();
            rows.retain(|m| !crate::thread_rows::is_conversation(m)
                || crate::thread_rows::key(m).is_some_and(|t| touched.contains(t))
                || crate::thread_rows::members(m).any(|m| m["id"].as_str().is_some_and(|id| destroyed.contains(id))));
            let ids: Vec<_> = rows.iter().filter_map(|m| m["threadId"].as_str()).collect::<std::collections::BTreeSet<_>>()
                .into_iter().map(Value::from).collect();
            let threads = self.get_all("Thread/get", acc, &ids, None)?;
            self.fill_conversations(acc, filter, &mut rows, &threads, Some(new_query_state))?;
            delta.threads.extend(thread_sizes(&threads));
            for row in rows {
                if let Some(id) = row["id"].as_str() { delta.emails.insert(id.to_string(), row); }
            }
        }
        Ok(Some(delta))
    }

    /// Legacy helper: first page of a folder or a text search.
    pub fn emails(&self, mailbox: Option<&str>, text: Option<&str>) -> R<Vec<Value>> {
        let mut f = Map::new();
        if let Some(m) = mailbox { f.insert("inMailbox".into(), json!(m)); }
        if let Some(t) = text { f.insert("text".into(), json!(t)); }
        Ok(self.list(Value::Object(f), 0, 100)?.0)
    }

    /// A full message for the reader, and mark it read.
    pub fn email_body(&self, id: &str) -> R<Value> {
        self.email_full(id, false)
    }

    pub fn email_full(&self, id: &str, mark_seen: bool) -> R<Value> {
        let mut calls = vec![json!(["Email/get", {
            "accountId": self.account, "ids": [id],
            "properties": EMAIL_FULL_PROPERTIES,
            "bodyProperties": BODY_PROPERTIES,
            // only the text and HTML body parts are shown (RFC 8621 §4.2 fetchTextBodyValues /
            // fetchHTMLBodyValues); attachments are downloaded as blobs
            "fetchTextBodyValues": true, "fetchHTMLBodyValues": true, "maxBodyValueBytes": OPEN_BODY_MAX_BYTES
        }, "g"])];
        if mark_seen {
            calls.push(json!(["Email/set", {"accountId": self.account, "update": { id: {"keywords/$seen": true} }}, "s"]));
        }
        let r = self.request(Value::Array(calls))?;
        if r[0][0] == "error" { return Err(method_error(&r[0][1])); }
        let mut m = r[0][1]["list"][0].clone();
        if m.is_null() { return Err("Message not found.".into()); }
        m["__bodyLimit"] = json!(OPEN_BODY_MAX_BYTES);
        // The reader can display part of a message. Composition needs every text section.
        if text_body_values(&m).any(|body| body["isTruncated"] == true) {
            match self.refetch_body_values(id) {
                Ok((values, keywords)) => apply_refetched_bodies(&mut m, values, keywords),
                Err(error) => m["__bodyRefetchError"] = json!(error),
            }
        }
        self.annotate_sender(&mut m, true);
        Ok(m)
    }

    pub fn annotate_sender(&self, m: &mut Value, full_body: bool) {
        let present: Vec<String> = {
            let roles = self.roles.lock().unwrap_or_else(|e| e.into_inner());
            roles.as_ref().into_iter().flat_map(|(_, r)| r)
                .filter(|(_, id)| m["mailboxIds"][id.as_str()] == true)
                .map(|(role, _)| role.clone()).collect()
        };
        crate::auth::prepare_sender_row(m, &crate::avatars::host_of(&self.base), &present, full_body);
    }

    /// The ordered trace for one visible row whose lightweight headers suggested DMARC.
    pub fn sender_trace(&self, account: &str, id: &str) -> R<crate::auth::SenderAuth> {
        let r = self.call(json!([["Email/get", {"accountId": account, "ids": [id],
            "properties": ["from", "headers", "mailboxIds", "keywords"]}, "sender"]]))?;
        if r[0][0] == "error" { return Err(method_error(&r[0][1])); }
        let mut m = r[0][1]["list"][0].clone();
        if !m.is_object() { return Err("Message not found.".into()); }
        self.annotate_sender(&mut m, true);
        Ok(crate::auth::SenderAuth {
            brand: m["__senderAuth"]["brand"].as_str().map(String::from),
            failed_dmarc: m["__senderAuth"]["failed"] == true,
        })
    }

    /// The body values of a message again, up to TRUNCATED_BODY_REFETCH_MAX_BYTES (Bulwark
    /// refetchTruncatedBodyValues), with the keyword policy observed alongside those values.
    pub fn refetch_body_values(&self, id: &str) -> R<(Map<String, Value>, Value)> {
        let r = self.call(refetch_body_request(&self.account, id))?;
        if r[0][0] == "error" { return Err(method_error(&r[0][1])); }
        let message = &r[0][1]["list"][0];
        let values = message["bodyValues"].as_object().cloned().ok_or_else(|| "Message not found.".to_string())?;
        if message["id"] != id || r[0][1]["accountId"].as_str().is_some_and(|account| account != self.account) {
            return Err("The server returned another message for the full body.".into());
        }
        let keywords = message["keywords"].clone();
        Ok((values, keywords))
    }

    /// Folders a message is in now; Ok(None) when the server no longer has it.
    pub fn email_mailboxes(&self, email_id: &str) -> R<Option<Vec<String>>> {
        let r = self.call(json!([["Email/get", {"accountId": self.account, "ids": [email_id], "properties": ["mailboxIds"]}, "a"]]))?;
        let m = &r[0][1]["list"][0];
        Ok(m["mailboxIds"].as_object().map(|o| o.iter().filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect()))
    }

    /// Do not issue a Mailbox/get just to decorate the reader.
    pub(crate) fn cached_sent_folder(&self) -> Option<String> {
        self.roles.lock().ok()?.as_ref()?.1.get("sent").cloned()
    }

    /// One bounded request, no message bodies. Header filters match substrings,
    /// so the reader verifies the parsed ids before offering a link.
    pub(crate) fn possible_replies(&self, sent: &str, original: &str) -> R<Vec<Value>> {
        let result = self.call(json!([
            ["Email/query", {"accountId": self.account, "limit": 10, "filter": {
                "operator": "AND", "conditions": [{"inMailbox":sent,"notKeyword":"$draft"},
                {"operator":"OR","conditions":[{"header":["In-Reply-To", original]}, {"header":["References", original]}]}]
            }}, "query"],
            ["Email/get", {"accountId": self.account, "#ids":{"resultOf":"query","name":"Email/query","path":"/ids"},
                "properties":["id","mailboxIds","keywords","sentAt","inReplyTo","references"]}, "replies"]
        ]))?;
        Ok(result.get(1).and_then(|r| r[1]["list"].as_array()).cloned().unwrap_or_default())
    }

    pub fn thread_emails(&self, email_id: &str) -> R<Vec<Value>> {
        let mut properties = email_list_properties();
        if let Some(fields) = properties.as_array_mut() {
            fields.extend([json!("inReplyTo"), json!("references")]);
        }
        let r = self.call(json!([
            ["Email/get", {"accountId": self.account, "ids": [email_id], "properties": ["threadId"]}, "a"],
            ["Thread/get", {"accountId": self.account, "#ids": {"resultOf": "a", "name": "Email/get", "path": "/list/*/threadId"}}, "b"],
            ["Email/get", {"accountId": self.account, "#ids": {"resultOf": "b", "name": "Thread/get", "path": "/list/*/emailIds"},
                "properties": properties}, "c"]
        ]))?;
        let mut emails = r[2][1]["list"].as_array().cloned().unwrap_or_default();
        for m in &mut emails { self.annotate_sender(m, false); }
        Ok(emails)
    }

    // ------------------------------------------------------------------
    // Flags, moving, deleting
    // ------------------------------------------------------------------

    pub fn set_keyword(&self, ids: &[String], keyword: &str, on: bool) -> R<(usize, Vec<String>)> {
        let v = if on { json!(true) } else { Value::Null };
        if !valid_keyword(keyword) { return Err(format!("\"{keyword}\" is not a valid keyword.")); }
        let key = keyword_path(keyword);
        self.update("Email/set", &self.account, ids.iter().map(|i| (i.clone(), json!({ key.clone(): v.clone() }))).collect())
    }

    /// Write independent messages in bounded batches and retain each refusal.
    pub fn email_set_report(&self, updates: &[(String, Value)], destroys: &[String]) -> Vec<(String, String)> {
        let mut failure = Vec::new();
        let work: Vec<_> = updates.iter().map(|(id, value)| (id, Some(value))).chain(destroys.iter().map(|id| (id, None))).collect();
        for batch in work.chunks(self.max_set()) {
            match self.email_set_batch(batch) {
                Ok(refused) => failure.extend(refused),
                Err(error) => failure.extend(batch.iter().map(|(id, _)| ((*id).clone(), error.clone()))),
            }
        }
        failure
    }

    /// Send one bounded batch, keeping a request failure distinct from individual refusals.
    pub(crate) fn email_update_batch(&self, updates: &[(String, Value)]) -> R<Vec<(String, String)>> {
        let batch: Vec<_> = updates.iter().map(|(id, patch)| (id, Some(patch))).collect();
        self.email_set_batch(&batch)
    }

    fn email_set_batch(&self, batch: &[(&String, Option<&Value>)]) -> R<Vec<(String, String)>> {
        let update: Map<String, Value> = batch.iter().filter_map(|(id, patch)| Some(((*id).clone(), (*patch)?.clone()))).collect();
        let destroy: Vec<_> = batch.iter().filter_map(|(id, patch)| patch.is_none().then_some(*id)).collect();
        let response = self.call(json!([["Email/set", {"accountId": self.account, "update": update, "destroy": destroy}, "set"]]))?;
        let reply = &response[0][1];
        let mut failures = Vec::new();
        for (id, patch) in batch {
            let bad = if patch.is_some() { "notUpdated" } else { "notDestroyed" };
            let ok = if patch.is_some() { reply["updated"].get(id.as_str()).is_some() }
                else { reply["destroyed"].as_array().is_some_and(|ids| ids.iter().any(|value| value == id.as_str())) };
            if let Some(err) = reply[bad].get(id.as_str()) { failures.push(((*id).clone(), set_error(err))); }
            else if !ok { failures.push(((*id).clone(), "The server did not confirm the change.".into())); }
        }
        Ok(failures)
    }

    /// Move: replace all mailboxes with `target`.
    pub fn move_to(&self, ids: &[String], target: &str) -> R<(usize, Vec<String>)> {
        self.update("Email/set", &self.account, ids.iter().map(|i| (i.clone(), json!({"mailboxIds": { target: true }}))).collect())
    }

    pub fn move_to_role(&self, ids: &[String], role: &str) -> R<(usize, Vec<String>)> {
        let t = self.move_destination(role)?;
        self.move_to(ids, &t)
    }

    pub fn move_destination(&self, role: &str) -> R<String> {
        let roles = self.role_ids()?;
        let t = match roles.get(role) {
            Some(t) => t.clone(),
            // Bulwark creates the Archive folder the first time it is needed
            None if role == "archive" => {
                let r = self.call(json!([["Mailbox/set", {"accountId": self.account,
                    "create": {"a": {"name": "Archive", "role": "archive", "parentId": null, "isSubscribed": true}}}, "m"]]))?;
                self.roles.lock().unwrap().take();
                created_id(&r[0][1], "a")?
            }
            None => return Err(format!("This account has no {role} folder.")),
        };
        Ok(t)
    }

    /// Longest server-side hold in seconds: the submission account capability `maxDelayedSend`
    /// (RFC 8621 §1.3.2; account level, not session level) with the FUTURERELEASE (RFC 4865)
    /// submission extension. Stalwart advertises 30 days while its MTA refuses holds past its
    /// futureRelease limit (7 days by default), as Bulwark notes.
    pub fn max_delayed_send(&self) -> u64 {
        delayed_send_limit(&self.account_cap("urn:ietf:params:jmap:submission"), self.is_stalwart())
            .min(self.hold_limit.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Whether the submission account offers DSN (Bulwark `supportsSubmissionExtension("DSN")`).
    pub fn offers_dsn(&self) -> bool {
        submission_extension_offered(&self.account_cap("urn:ietf:params:jmap:submission")["submissionExtensions"], "DSN")
    }

    pub fn supports_delayed_send(&self) -> bool {
        self.max_delayed_send() > 0
    }

    /// Messages whose submission is still pending (scheduled / held sends).
    pub fn scheduled(&self) -> R<Vec<Value>> {
        let acc = self.account_for("urn:ietf:params:jmap:submission");
        let r = self.call(json!([
            ["EmailSubmission/query", {"accountId": acc, "filter": {"undoStatus": "pending"}}, "q"],
            ["EmailSubmission/get", {"accountId": acc, "#ids": {"resultOf": "q", "name": "EmailSubmission/query", "path": "/ids"}}, "g"]
        ]))?;
        let subs = r[1][1]["list"].as_array().cloned().unwrap_or_default();
        let ids: Vec<Value> = subs.iter().filter_map(|s| s["emailId"].as_str().map(|x| json!(x))).collect();
        if ids.is_empty() { return Ok(vec![]); }
        let mut emails = self.get_all("Email/get", &self.account, &ids, Some(&email_list_properties()))?;
        for e in emails.iter_mut() {
            self.annotate_sender(e, false);
            if let Some(s) = subs.iter().find(|s| s["emailId"] == e["id"]) {
                e["receivedAt"] = s["sendAt"].clone();
                e["submissionId"] = s["id"].clone();
            }
        }
        Ok(emails)
    }

    pub fn trash(&self, id: &str) -> R<()> {
        self.move_to_role(&[id.to_string()], "trash").map(|_| ())
    }

    pub fn mark_spam(&self, ids: &[String], spam: bool) -> R<()> {
        let roles = self.role_ids()?;
        let target = if spam { roles.get("junk") } else { roles.get("inbox") }.ok_or("Missing Junk or Inbox folder.")?;
        let patch = if spam { json!({"mailboxIds": { target: true }, "keywords/$junk": true, "keywords/$notjunk": null}) }
                    else { json!({"mailboxIds": { target: true }, "keywords/$notjunk": true, "keywords/$junk": null}) };
        let (_, bad) = self.update("Email/set", &self.account, ids.iter().map(|i| (i.clone(), patch.clone())).collect())?;
        if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) }
    }

    /// Destroys `ids` for good, in chunks. A chunk that fails after others went says how many
    /// did go (the caller reads the list again either way).
    pub fn destroy(&self, ids: &[String]) -> R<usize> {
        self.destroy_counts(ids).map(|(gone, _)| gone)
    }

    /// Returns (confirmed gone, actually destroyed), counting notFound only in the first.
    fn destroy_counts(&self, ids: &[String]) -> R<(usize, usize)> {
        let mut n = 0;
        let mut deleted = 0;
        for chunk in ids.chunks(self.max_set()) {
            let r = match self.call(json!([["Email/set", {"accountId": self.account, "destroy": chunk}, "d"]])) {
                Ok(r) => r,
                Err(e) if n > 0 => return Err(format!("{n} of {} were deleted, then: {e}", ids.len())),
                Err(e) => return Err(e),
            };
            let result = r.first().filter(|reply| reply[0] == "Email/set" && reply[2] == "d")
                .map(|reply| &reply[1]).unwrap_or(&Value::Null);
            let destroyed = result["destroyed"].as_array();
            let refused = &result["notDestroyed"];
            let missing = chunk.iter().filter(|id| refused[id.as_str()]["type"] == "notFound").count();
            let removed = chunk.iter().filter(|id| refused[id.as_str()]["type"] != "notFound"
                && destroyed.is_some_and(|ids| ids.iter().any(|v| v == id.as_str()))).count();
            let confirmed = missing + removed;
            n += confirmed;
            deleted += removed;
            let refused: Vec<_> = refused.as_object().into_iter().flat_map(|errors| errors.values())
                .filter(|error| error["type"] != "notFound").map(set_error).collect();
            if confirmed != chunk.len() || !refused.is_empty() {
                let reason = if refused.is_empty() { "The server did not confirm every deletion.".into() } else { refused.join("; ") };
                return Err(format!("{n} of {} were deleted. {reason}", ids.len()));
            }
        }
        Ok((n, deleted))
    }

    // ------------------------------------------------------------------
    // Blobs (RFC 8620 §6)
    // ------------------------------------------------------------------

    pub fn download(&self, blob_id: &str, name: &str, mime: &str) -> R<Vec<u8>> {
        let acc = self.account.clone();
        self.download_from(&acc, blob_id, name, mime)
    }

    /// Download a blob of a given account (a shared account's files).
    pub fn download_from(&self, account: &str, blob_id: &str, name: &str, mime: &str) -> R<Vec<u8>> {
        #[cfg(test)]
        if let Some(f) = &self.fake {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            let r = f(&json!([["blob/download", {"accountId": account, "blobId": blob_id}, "d"]]))?;
            let payload = r.first().map(|x| &x[1]).ok_or("Download failed (404)")?;
            if let Some(bytes) = payload["base64"].as_str() { return STANDARD.decode(bytes).map_err(e); }
            return payload["text"].as_str().map(|text| text.as_bytes().to_vec()).ok_or_else(|| "Download failed (404)".into());
        }
        Ok(self.download_response(account, blob_id, name, mime)?.bytes().map_err(e)?.to_vec())
    }

    /// Download a blob straight into `out` (a zip being written), never holding it whole in
    /// memory; returns the bytes written. A write error (a cancel) stops the download.
    pub fn download_to(&self, account: &str, blob_id: &str, name: &str, mime: &str, out: &mut dyn std::io::Write) -> R<u64> {
        self.download_to_with_type(account, blob_id, name, mime, out).map(|(size, _)| size)
    }

    pub(crate) fn download_to_with_type(&self, account: &str, blob_id: &str, name: &str, mime: &str, out: &mut dyn std::io::Write) -> R<(u64, String)> {
        #[cfg(test)]
        if self.fake.is_some() {
            let b = self.download_from(account, blob_id, name, mime)?;
            out.write_all(&b).map_err(|x| x.to_string())?;
            return Ok((b.len() as u64, mime.to_owned()));
        }
        let mut resp = self.download_response(account, blob_id, name, mime)?;
        let mime = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or(mime).to_owned();
        std::io::copy(&mut resp, out).map(|size| (size, mime)).map_err(e)
    }

    /// Read only the part shown by a file preview, plus a byte to distinguish truncation.
    pub fn download_prefix(&self, account: &str, blob_id: &str, mime: &str, max: usize) -> R<Vec<u8>> {
        use std::io::Read;
        #[cfg(test)]
        if self.fake.is_some() {
            let mut bytes = self.download_from(account, blob_id, "file", mime)?;
            bytes.truncate(max.saturating_add(1));
            return Ok(bytes);
        }
        let mut bytes = Vec::new();
        self.download_response(account, blob_id, "file", mime)?
            .take((max as u64).saturating_add(1)).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    /// Stop reading a blob as soon as its size cap is exceeded.
    pub fn download_capped(&self, account: &str, blob_id: &str, mime: &str, max: usize) -> R<Vec<u8>> {
        use std::io::Read;
        let essence = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let (name, too_large) = match essence.as_str() {
            "message/rfc822" => ("message.eml", "Message is too large to export."),
            "application/pdf" => ("document.pdf", "PDF is too large to preview."),
            "text/html" | "application/xhtml+xml" => ("document.html", "HTML file is too large to preview."),
            s if s.starts_with("text/") => ("document.txt", "Text file is too large to preview."),
            s if s.starts_with("image/") => ("photo", "Photo is too large."),
            _ => ("file", "File is too large."),
        };
        #[cfg(test)]
        if self.fake.is_some() {
            let bytes = self.download_from(account, blob_id, name, mime)?;
            return if bytes.len() <= max { Ok(bytes) } else { Err(too_large.into()) };
        }
        let resp = self.download_response(account, blob_id, name, mime)?;
        if resp.content_length().is_some_and(|n| n > max as u64) { return Err(too_large.into()); }
        let mut bytes = Vec::new();
        resp.take(max as u64 + 1).read_to_end(&mut bytes).map_err(|err| err.to_string())?;
        if bytes.len() > max { return Err(too_large.into()); }
        Ok(bytes)
    }

    fn download_response(&self, account: &str, blob_id: &str, name: &str, mime: &str) -> R<reqwest::blocking::Response> {
        let t = self.url_template("downloadUrl").ok_or("The server has no download URL.")?;
        let enc = pct;
        let url = t.replace("{accountId}", &enc(account)).replace("{blobId}", &enc(blob_id))
            .replace("{name}", &enc(if name.is_empty() { "file" } else { name }))
            .replace("{type}", &enc(if mime.is_empty() { "application/octet-stream" } else { mime }));
        self.renew_if_due()?;
        // no per-request timeout: in reqwest it is a total deadline that also covers reading the
        // body, which a big attachment on a slow link overruns. The client's blocking timeout
        // bounds each wait (headers, every body read) with no overall cap.
        let get = |auth: String| crate::redirect::send(&url, true, |u| self.http.get(u).header("Authorization", auth.clone()));
        let sent = self.auth_header();
        let mut resp = get(sent.clone())?;
        if resp.status() == 401 && self.oauth.is_some() {
            self.renew()?;
            resp = get(self.auth_header())?;
        } else if resp.status() == 401 && retry_after_401(&sent, &self.auth_header()) {
            resp = get(self.auth_header())?;
        }
        if resp.status() == 401 { return Err(self.reject()); }
        if !resp.status().is_success() { return Err(format!("Download failed ({})", resp.status())); }
        Ok(resp)
    }

    pub fn upload(&self, data: Vec<u8>, mime: &str) -> R<(String, usize)> {
        let acc = self.account.clone();
        self.upload_to(&acc, data, mime)
    }

    /// Upload a blob into a given account.
    pub fn upload_to(&self, account: &str, data: Vec<u8>, mime: &str) -> R<(String, usize)> {
        if data.len() > self.max_upload() {
            return Err(format!("The file is larger than the server allows ({} MB).", self.max_upload() / 1_000_000));
        }
        // The fake server can inspect the UTF-8 script sent for validation and activation.
        #[cfg(test)]
        if let Some(f) = &self.fake {
            let len = data.len();
            let text = String::from_utf8_lossy(&data).into_owned();
            let r = f(&json!([["blob/upload", {"accountId": account, "type": mime, "text": text}, "u"]]))?;
            let blob = r.first().and_then(|x| x[1]["blobId"].as_str()).ok_or("Upload failed")?;
            return Ok((blob.to_string(), len));
        }
        let t = self.url_template("uploadUrl").ok_or("The server has no upload URL.")?;
        let url = t.replace("{accountId}", &pct(account));
        let len = data.len();
        let mime = if mime.is_empty() { "application/octet-stream" } else { mime };
        self.renew_if_due()?;
        // RFC 8620 §6.1 maxConcurrentUpload
        let _p = self.uploads.enter();
        // a request timeout is a total deadline covering the body; scale it with the size
        // (at least 5 min, allowing ~32 KB/s) so slow links can still upload big files
        let limit = std::time::Duration::from_secs(300u64.max(len as u64 / 32_000));
        let send = |data: Vec<u8>, auth: String| crate::redirect::send(&url, false, |u| self.http.post(u).header("Authorization", auth.clone())
            .header("Content-Type", mime).timeout(limit).body(data.clone()));
        let sent = self.auth_header();
        let mut resp = send(data.clone(), sent.clone())?;
        if resp.status() == 401 && self.oauth.is_some() {
            self.renew()?;
            resp = send(data, self.auth_header())?;
        } else if resp.status() == 401 && retry_after_401(&sent, &self.auth_header()) {
            resp = send(data, self.auth_header())?;
        }
        if resp.status() == 401 { return Err(self.reject()); }
        if !resp.status().is_success() {
            let s = resp.status().as_u16();
            let v: Value = resp.json().unwrap_or(json!({}));
            return Err(if s == 413 { format!("The file is larger than the server allows ({} MB).", self.max_upload() / 1_000_000) } else { format!("Upload failed: {}", problem_message(s, &v)) });
        }
        let v: Value = resp.json().map_err(e)?;
        Ok((v["blobId"].as_str().ok_or("No blobId in upload response")?.to_string(), v["size"].as_u64().map(|s| s as usize).unwrap_or(len)))
    }

    /// Upload a file on disk into a given account, streamed from the file as it is sent (never
    /// read whole into memory; Files uploads of any size).
    pub fn upload_file_to(&self, account: &str, path: &std::path::Path, mime: &str) -> R<(String, usize)> {
        use std::io::Seek;
        let (file, meta) = crate::local_file::open(path).map_err(|x| x.to_string())?;
        let len = meta.len();
        if len > self.max_upload() as u64 {
            return Err(format!("The file is larger than the server allows ({} MB).", self.max_upload() / 1_000_000));
        }
        #[cfg(test)]
        if self.fake.is_some() {
            use std::io::Read;
            let mut data = Vec::new();
            file.take(len.saturating_add(1)).read_to_end(&mut data).map_err(e)?;
            return self.upload_to(account, data, mime);
        }
        let t = self.url_template("uploadUrl").ok_or("The server has no upload URL.")?;
        let url = t.replace("{accountId}", &pct(account));
        let mime = if mime.is_empty() { "application/octet-stream" } else { mime };
        self.renew_if_due()?;
        // RFC 8620 §6.1 maxConcurrentUpload
        let _p = self.uploads.enter();
        let limit = std::time::Duration::from_secs(300u64.max(len / 32_000));
        // each attempt (a redirect, a retry after 401) sends the file from its start
        // a file that cannot be read again from its start fails the upload (never an empty body)
        let failed: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        let body = || -> reqwest::blocking::Body {
            match file.try_clone().and_then(|mut f| f.rewind().map(|_| f)) {
                Ok(f) => reqwest::blocking::Body::sized(f, len),
                Err(x) => { *failed.borrow_mut() = Some(format!("Could not read the file: {x}")); reqwest::blocking::Body::from(Vec::new()) }
            }
        };
        let send = |auth: String| -> R<reqwest::blocking::Response> {
            let r = crate::redirect::send(&url, false, |u| self.http.post(u).header("Authorization", auth.clone())
                .header("Content-Type", mime).timeout(limit).body(body()));
            if let Some(x) = failed.borrow_mut().take() { return Err(x); }
            r
        };
        let sent = self.auth_header();
        let mut resp = send(sent.clone())?;
        if resp.status() == 401 && self.oauth.is_some() {
            self.renew()?;
            resp = send(self.auth_header())?;
        } else if resp.status() == 401 && retry_after_401(&sent, &self.auth_header()) {
            resp = send(self.auth_header())?;
        }
        if resp.status() == 401 { return Err(self.reject()); }
        if !resp.status().is_success() {
            let s = resp.status().as_u16();
            let v: Value = resp.json().unwrap_or(json!({}));
            return Err(if s == 413 { format!("The file is larger than the server allows ({} MB).", self.max_upload() / 1_000_000) } else { format!("Upload failed: {}", problem_message(s, &v)) });
        }
        let v: Value = resp.json().map_err(e)?;
        Ok((v["blobId"].as_str().ok_or("No blobId in upload response")?.to_string(), v["size"].as_u64().map(|s| s as usize).unwrap_or(len as usize)))
    }

    /// The headline storage quota for Files (Bulwark files-app: the files quota, else the mail
    /// one): an octets quota that counts FileNode (Stalwart's account quota lists Email,
    /// SieveScript, FileNode, CalendarEvent, ContactCard), else [`Client::quota`]'s. None: the
    /// server reports no quota.
    pub fn files_quota(&self) -> R<Option<((u64, u64), bool)>> {
        let list = self.quotas()?;
        let files = list.iter().filter(|q| q["resourceType"] == "octets" && q["types"].as_array().is_some_and(|t| t.iter().any(|x| x == "FileNode")))
            .min_by_key(|q| q["scope"] != "account");
        let mail = crate::quota::pick(&list);
        Ok(files.or(mail).map(|q| {
            let separate = !mail.is_some_and(|m| std::ptr::eq(m, q));
            ((q["used"].as_u64().unwrap_or(0), crate::quota::effective_limit(q)), separate)
        }))
    }

    // ------------------------------------------------------------------
    // Identities and sending (RFC 8621 §6, §7)
    // ------------------------------------------------------------------

    pub fn identities(&self) -> R<Vec<Value>> {
        let acc = self.account_for("urn:ietf:params:jmap:submission");
        let r = self.call(json!([["Identity/get", {"accountId": acc, "ids": null}, "i"]]))?;
        Ok(r[0][1]["list"].as_array().cloned().unwrap_or_default())
    }

    /// Simple text send (assistant / quick paths).
    pub fn send(&self, to: &str, subject: &str, body: &str, in_reply_to: Option<&str>) -> R<()> {
        let mut out = Outgoing { to: to.into(), subject: subject.into(), text: body.into(), ..Default::default() };
        if let Some(m) = in_reply_to { out.in_reply_to = vec![m.into()]; out.references = vec![m.into()]; }
        self.send_message(&out).map(|_| ())
    }

    /// Build the Email/set create object for a message.
    fn build_email(&self, o: &Outgoing, ident: &Value, mailbox: &str, draft: bool) -> R<Value> {
        let Some(id) = o.replaces_draft.as_deref().filter(|_| !o.inline.is_empty() && !o.reviewed_blobs) else {
            return build_email_object(o, ident, mailbox, draft, &self.username);
        };
        // An extracted MIME blob can be tied to the email that held it. The
        // composer, especially a restored slot, can still carry the blob ID of
        // an earlier draft that a successful save has since retired.
        let saved = self.get_all("Email/get", &self.account, &[json!(id)], Some(&json!(["attachments"])))?;
        let mut outgoing = o.clone();
        let parts = saved.first().and_then(|m| m["attachments"].as_array()).map(Vec::as_slice).unwrap_or(&[]);
        for (cid, image) in &mut outgoing.inline {
            if let Some(blob) = parts.iter().find_map(|part| {
                let stored_cid = crate::rte::html::content_id(part["cid"].as_str()?);
                let stored_blob = part["blobId"].as_str().filter(|blob| !blob.is_empty())?;
                (stored_cid == cid && part["type"].as_str() == Some(image.mime.as_str())
                    && (image.size == 0 || part["size"].as_u64() == Some(image.size as u64))).then_some(stored_blob)
            }) {
                image.blob_id = blob.to_string();
            }
        }
        build_email_object(&outgoing, ident, mailbox, draft, &self.username)
    }

    /// The identity a message goes out through. With a From override (Bulwark
    /// sendEmail): an identity whose address is the override itself, else the composer's
    /// identity `from`, else one covering the override as a wildcard (`*@domain`, RFC 8621 §6).
    fn pick_identity_for(&self, from: &str, from_override: Option<&str>, identity_id: Option<&str>) -> R<Value> {
        let ids = self.identities()?;
        choose_identity_by(&ids, identity_id, from, from_override).cloned().ok_or_else(|| match from_override.filter(|o| o.contains('@')) {
            Some(o) => format!("No identity of this account may send as {}.", o.trim()),
            None => "No sending identity on this account.".into(),
        })
    }

    fn retire_draft(&self, id: &str, expected: &Value) {
        if !self.try_retire_draft(id, expected, || false) {
            self.queue_retirement(id, Instant::now(), expected.clone());
        }
    }

    fn draft_version(&self, id: &str) -> R<(String, Option<Value>)> {
        let (state, messages) = self.email_snapshot(&[id.into()], DRAFT_VERSION_PROPERTIES)?;
        Ok((state, messages.into_iter().find(|m| m["id"] == id && m["keywords"]["$draft"] == true)))
    }

    fn destroy_draft_in_state(&self, id: &str, state: &str) -> bool {
        self.email_set_in_state(state, json!({"destroy": [id]})).is_ok_and(|response| response.is_some_and(|reply|
            reply["destroyed"].as_array().is_some_and(|ids| ids.iter().any(|value| value == id))
                || reply["notDestroyed"][id]["type"] == "notFound"))
    }

    fn try_retire_draft(&self, id: &str, expected: &Value, protected: impl Fn() -> bool) -> bool {
        if protected() { return false; }
        let Ok((state, current)) = self.draft_version(id) else { return false };
        // If another client edited, moved, or sent the older draft, leave its version alone.
        if current.as_ref() != Some(expected) { return true; }
        !protected() && self.destroy_draft_in_state(id, &state)
    }

    #[cfg(test)]
    pub(crate) fn defer_retirement(&self, id: &str, queued: Instant) {
        if let Ok((_, Some(expected))) = self.draft_version(id) { self.queue_retirement(id, queued, expected); }
    }

    fn queue_retirement(&self, id: &str, queued: Instant, expected: Value) {
        let mut drafts = self.retired_drafts.lock().unwrap_or_else(|e| e.into_inner());
        let pending = drafts.entry(self.account.clone()).or_default();
        pending.retain(|_, (at, _)| at.elapsed() < RETIRED_DRAFT_TTL);
        if queued.elapsed() < RETIRED_DRAFT_TTL {
            pending.entry(id.to_string()).or_insert((queued, expected));
        }
    }

    fn retry_retired_drafts(&self, current: &str, protected: &ProtectedDrafts) {
        let pending = self.retired_drafts.lock().unwrap_or_else(|e| e.into_inner())
            .remove(&self.account).unwrap_or_default();
        for (id, (at, expected)) in pending {
            if at.elapsed() >= RETIRED_DRAFT_TTL || id == current { continue; }
            if !self.try_retire_draft(&id, &expected, || protected.lock().unwrap_or_else(|e| e.into_inner()).contains(&id)) {
                self.queue_retirement(&id, at, expected);
            }
        }
    }
    /// The message a reopened reply draft answers: the one in this account whose Message-ID is
    /// `message_id` (the draft's In-Reply-To) and that is not itself a draft; None when there is
    /// none or more than one could be meant.
    pub fn answered_original(&self, message_id: &str) -> R<Option<String>> {
        let id = message_id.trim().trim_start_matches('<').trim_end_matches('>');
        if id.is_empty() { return Ok(None); }
        let r = self.call(json!([
            ["Email/query", {"accountId": self.account, "filter": {"header": ["Message-ID", id]}, "limit": 10}, "q"],
            ["Email/get", {"accountId": self.account, "#ids": {"resultOf": "q", "name": "Email/query", "path": "/ids"},
                "properties": ["id", "messageId", "keywords"]}, "g"]]))?;
        let found: Vec<String> = r[1][1]["list"].as_array().into_iter().flatten()
            .filter(|m| m["keywords"]["$draft"] != true
                && m["messageId"].as_array().is_some_and(|ids| ids.iter().any(|x| x == id)))
            .filter_map(|m| m["id"].as_str().map(String::from)).collect();
        Ok(if found.len() == 1 { found.into_iter().next() } else { None })
    }

    pub(crate) fn operation_email(&self, message_id: &str) -> R<Option<String>> {
        self.operation_email_lookup(message_id, false)
    }

    fn operation_email_lookup(&self, message_id: &str, draft_only: bool) -> R<Option<String>> {
        let index = json!({"header": ["Message-ID", message_id]});
        let indexed = self.operation_email_matching(message_id, index);
        if matches!(indexed, Ok(Some(_))) || indexed.as_ref().is_err_and(|err| err == MULTIPLE_OPERATION_EMAILS) {
            return indexed;
        }
        // Stalwart's search index can lag a just-created message.
        // The draft keyword is in the live mailbox store.
        match self.operation_email_matching(message_id, json!({"hasKeyword": "$draft"}))? {
            Some(id) => Ok(Some(id)),
            None if draft_only => Ok(None),
            None => indexed,
        }
    }

    fn operation_email_matching(&self, message_id: &str, filter: Value) -> R<Option<String>> {
        let ids = self.query_all("Email/query", &self.account, json!({"filter": filter}))?;
        let messages = self.get_all("Email/get", &self.account, &ids, Some(&json!(["id", "messageId"])))?;
        if messages.len() != ids.len() || messages.iter().any(|message|
            !ids.contains(&message["id"]) || message.get("messageId").is_none()) {
            return Err("The server did not confirm the messages in the operation lookup.".into());
        }
        let mut exact = messages.iter().filter(|m| m["messageId"].as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == message_id)));
        let found = exact.next().and_then(|m| m["id"].as_str()).map(String::from);
        if exact.next().is_some() { return Err(MULTIPLE_OPERATION_EMAILS.into()); }
        Ok(found)
    }

    /// An error before dispatch or a definite HTTP rejection can safely end a journal entry.
    /// A transport or reply failure after dispatch needs reconciliation.
    fn operation_request(&self, calls: Value) -> Result<Option<Vec<Value>>, String> {
        let (mut status, mut attempted) = (None, false);
        match self.post_full_tracked(&json!(self.caps), &calls, &mut status, &mut attempted) {
            Ok(reply) => Ok(reply["methodResponses"].as_array().cloned()),
            Err(error) if !attempted || matches!(status, Some(401 | 403 | 413 | 429 | 503)) => Err(error),
            Err(_) => Ok(None),
        }
    }

    fn operation_state(&self, method: &str, account: &str) -> R<String> {
        let replies = self.call(json!([[method, {"accountId": account, "ids": [], "properties": ["id"]}, "state"]]))?;
        replies.first().filter(|r| r[0] == method && r[2] == "state").and_then(|r| r[1]["state"].as_str())
            .map(String::from).ok_or_else(|| "The server did not return the operation state.".into())
    }

    fn resolve_create(&self, op: &mut Operation, unknown: &str, replay: bool) -> R<Option<String>> {
        let state = self.operation_state("Email/get", &self.account).ok();
        if let Some(id) = self.operation_email_lookup(&op.message_id, true).map_err(|_| unknown)? {
            self.bind_operation_origins(op, &id);
            return Ok(Some(id));
        }
        // Never substitute a later observation for the create's actual write condition.
        let Some((baseline, now)) = op.dispatch_state.as_ref().zip(state.as_ref()) else { return Err(unknown.into()); };
        if baseline != now {
            op.clear_checked().map_err(|_| unknown)?;
            return Ok(None);
        }
        if replay {
            if let Some(email) = &op.create_payload {
                match self.request_email_create(email, baseline) {
                    Ok(CreateReply::Created(id, _)) => {
                        self.bind_operation_origins(op, &id);
                        return Ok(Some(id));
                    }
                    Ok(CreateReply::StateMismatch) => {
                        if let Some(id) = self.operation_email_lookup(&op.message_id, true).map_err(|_| unknown)? {
                            self.bind_operation_origins(op, &id);
                            return Ok(Some(id));
                        }
                    }
                    // A replay refusal describes this request only. The first is still uncertain.
                    _ => {}
                }
            }
        }
        Err(unknown.into())
    }

    fn operation_submission(&self, account: &str, emails: &[String]) -> R<SubmissionRecord> {
        let ids = self.query_all("EmailSubmission/query", account, json!({"filter": {"emailIds": emails}}))?;
        if ids.is_empty() { return Ok(SubmissionRecord::Absent); }
        let matches = self.get_all("EmailSubmission/get", account, &ids,
            Some(&json!(["id", "emailId", "undoStatus", "deliveryStatus"])))?;
        if matches.iter().any(|s| !s["id"].is_string() || !ids.contains(&s["id"])
            || !s["emailId"].as_str().is_some_and(|email| emails.iter().any(|id| id == email))) {
            return Err(SEND_UNKNOWN.into());
        }
        if let Some(id) = matches.iter().find(|s| {
            matches!(s["undoStatus"].as_str(), Some("pending" | "final"))
                || s["deliveryStatus"].as_object().is_some_and(|deliveries|
                    deliveries.values().any(|recipient| recipient["delivered"] == "yes"))
        }).and_then(|s| s["id"].as_str()) {
            return Ok(SubmissionRecord::Accepted(id.into()));
        }
        let returned = matches.iter().map(|s| &s["id"]).collect::<HashSet<_>>();
        if returned.len() == ids.len() && matches.iter().all(|s| s["undoStatus"] == "canceled") {
            return Ok(SubmissionRecord::Canceled);
        }
        Err(SEND_UNKNOWN.into())
    }

    fn confirmed_cancellation(&self, email: &str, status: &str) -> R<Option<String>> {
        if self.draft_version(email).map_err(|_| status)?.1.is_some() { return Ok(None); }
        Err(SEND_UNCONFIRMED.into())
    }

    fn resolve_submission(&self, op: &mut Operation, account: &str, email: &str, scope: Option<&str>) -> R<Option<String>> {
        let status = op.submission_check(email)?;
        let submission_state = self.operation_state("EmailSubmission/get", account).ok();
        let original_id = [email.to_string()];
        let record = self.operation_submission(account, &original_id).map_err(|_| status)?;
        if let SubmissionRecord::Accepted(id) = record { return Ok(Some(id)); }
        let advanced = op.dispatch_state.as_ref().zip(submission_state.as_ref()).is_some_and(|(a, b)| a != b);
        if matches!(record, SubmissionRecord::Absent) && !advanced && status == SEND_UNKNOWN { return Err(status.into()); }
        let mut ids = original_id.to_vec();
        if let Some(other) = self.operation_email(&op.message_id).map_err(|_| status)?.filter(|id| id != email) {
            ids.push(other);
        }
        if ids.len() > 1 {
            match self.operation_submission(account, &ids).map_err(|_| status)? {
                SubmissionRecord::Accepted(id) => return Ok(Some(id)),
                SubmissionRecord::Canceled => return self.confirmed_cancellation(email, status),
                SubmissionRecord::Absent => {}
            }
        } else if matches!(record, SubmissionRecord::Canceled) { return self.confirmed_cancellation(email, status); }

        let (_, items) = self.email_snapshot(&original_id, DRAFT_VERSION_PROPERTIES).map_err(|_| status)?;
        let copy = items.iter().find(|item| item["id"] == email);
        if copy.is_none() && advanced {
            return Err(SEND_UNCONFIRMED.into());
        }
        if status == SEND_UNKNOWN { return Err(status.into()); }
        if !op.unconfirmed && copy.is_some_and(|item| item["keywords"]["$draft"] == true && Some(item) == op.copy.as_ref()) {
            if let Some(backup) = op.send_recovery(self, scope) {
                // Keep a durable server draft before touching the send copy. A late success can
                // lose its Sent copy if it races deletion, and local blob references can expire.
                let id = self.save_draft(&backup, None, &Default::default()).map_err(|_| status)?;
                let (_, version) = self.draft_version(&id).map_err(|_| status)?;
                let Some(version) = version else { return Err(status.into()); };
                op.backup = Some(version);
                op.record(Phase::Submit(email.into())).map_err(|_| status)?;
                match self.operation_submission(account, &ids).map_err(|_| status)? {
                    SubmissionRecord::Accepted(id) => return Ok(Some(id)),
                    SubmissionRecord::Canceled => return self.confirmed_cancellation(email, status),
                    SubmissionRecord::Absent => {}
                }
                if let Ok((state, Some(current))) = self.draft_version(email) {
                    if Some(&current) == op.copy.as_ref() { let _ = self.destroy_draft_in_state(email, &state); }
                }
                match self.operation_submission(account, &ids).map_err(|_| status)? {
                    SubmissionRecord::Accepted(id) => return Ok(Some(id)),
                    SubmissionRecord::Canceled => return self.confirmed_cancellation(email, status),
                    SubmissionRecord::Absent => {}
                }
            }
        }
        // Stalwart can read the Email and queue SMTP before it writes the submission record.
        // Removing a draft stops later reads but cannot undo a request already past that point.
        Err(SEND_UNCONFIRMED.into())
    }

    fn submission_backup(&self, op: &Operation, scope: &str) -> R<Option<Value>> {
        if let Some(expected) = &op.backup {
            let id = expected["id"].as_str().ok_or(SEND_UNCONFIRMED)?;
            return self.draft_version(id).map(|(_, copy)| copy.filter(|copy| copy == expected));
        }
        // Older journals kept the backup ID only in the child draft operation.
        let outgoing = Outgoing { operation_scope: Some(format!("{scope}-submit-recovery")), ..Default::default() };
        let backup = Operation::open(self, "draft", &outgoing, None)?;
        if let Some(Phase::Saved(id)) = &backup.phase { return self.draft_version(id).map(|(_, copy)| copy); }
        Ok(None)
    }

    fn unconfirmed_submission(&self, op: &mut Operation, email: &str, scope: Option<&str>) -> R<Option<String>> {
        let Some(scope) = scope else {
            op.clear_checked().map_err(|_| SEND_UNCONFIRMED)?;
            return Ok(None);
        };
        op.unconfirmed = true;
        op.record(Phase::Submit(email.into())).map_err(|_| SEND_UNCONFIRMED)?;
        // Keep the earlier version separately when the current editor has newer content.
        // Draft saving also remains available if the backup cannot be read.
        let backup = op.same_draft.then(|| self.submission_backup(op, scope).ok().flatten()).flatten();
        let id = backup.and_then(|draft| draft["id"].as_str().map(String::from));
        if let Some(id) = &id {
            crate::mail_operations::remember_unconfirmed_draft(self, scope, id).map_err(|_| SEND_UNCONFIRMED)?;
        }
        Ok(id)
    }

    fn retire_unused_submission_backup(&self, outgoing: &Outgoing, replaced: &str) {
        let Some(scope) = outgoing.operation_scope.as_deref() else { return; };
        if crate::mail_operations::unconfirmed_draft_scope(self, replaced).as_deref() != Some(scope) { return; }
        if let Ok(op) = Operation::open(self, "send", outgoing, Some(replaced)) {
            if let Some(backup) = op.backup.as_ref().filter(|backup| op.same_draft && backup["id"] == replaced) {
                self.retire_draft(replaced, backup);
            }
        }
    }

    fn recover_canceled_submission(&self, op: &mut Operation, email: &str, outgoing: &Outgoing) -> R<Option<String>> {
        crate::schedule::clear_filing(self, &self.account_for("urn:ietf:params:jmap:submission"), email, "");
        let scope = outgoing.operation_scope.as_deref();
        let backup = scope.and_then(|scope| self.submission_backup(op, scope).ok().flatten());
        let adopted = self.refused_send_copy(op, email, outgoing)?;
        let separate = backup.as_ref().and_then(|backup| backup["id"].as_str());
        if let (Some(adopted), Some(id), Some(expected)) = (&adopted, separate, &op.backup) {
            if adopted != id && expected["id"] == id { self.retire_draft(id, expected); }
        }
        if let Some(scope) = scope {
            self.acknowledge_mail_operation("draft", &format!("{scope}-submit-recovery"));
        }
        Ok(adopted.or_else(|| separate.map(String::from)))
    }

    fn finish_submission_backup(&self, op: &Operation, email: &str, scope: Option<&str>) {
        let Some(scope) = scope else { return; };
        // If the successful submission raced the fence, the recovery draft may be the only copy.
        if let Some(backup) = &op.backup {
            if let Some(id) = backup["id"].as_str().filter(|id| *id != email) {
                if self.email_snapshot(&[email.into()], &["id", "keywords"]).is_ok_and(|(_, messages)|
                    messages.iter().any(|message| message["id"] == email && message["keywords"]["$draft"] != true)) {
                    self.retire_draft(id, backup);
                }
            }
        }
        self.acknowledge_mail_operation("draft", &format!("{scope}-submit-recovery"));
    }

    fn refused_send_copy(&self, op: &mut Operation, id: &str, o: &Outgoing) -> R<Option<String>> {
        op.record(Phase::Saved(id.into())).map_err(|_| SEND_UNKNOWN)?;
        let scoped = o.operation_scope.is_some();
        let initial = self.draft_version(id);
        let (state, current) = match initial {
            Ok((state, Some(current))) => (state, current),
            Ok((_, None)) => {
                op.clear_checked().map_err(|_| SEND_UNKNOWN)?;
                return Ok(None);
            }
            Err(_) => {
                if !scoped {
                    if let Some(copy) = &op.copy { self.queue_retirement(id, Instant::now(), copy.clone()); }
                    op.clear_checked().map_err(|_| SEND_UNKNOWN)?;
                }
                return Ok(None);
            }
        };
        if scoped {
            let Some(original) = o.replaces_draft.as_deref().filter(|old| *old != id && op.original.is_some()) else {
                return Ok(Some(id.into()));
            };
            match self.draft_version(original) {
                Ok((_, None)) => return Ok(Some(id.into())),
                Ok((now, Some(_))) if now == state => {}
                _ => return Ok(None), // Keep the cleanup journal until both reads agree.
            }
        }
        if op.copy.as_ref() == Some(&current) && !self.destroy_draft_in_state(id, &state) {
            if scoped { return Ok(None); }
            self.queue_retirement(id, Instant::now(), current);
        }
        op.clear_checked().map_err(|_| SEND_UNKNOWN)?;
        Ok(None)
    }

    fn request_email_create(&self, email: &Value, baseline: &str) -> R<CreateReply> {
        let args = json!({"accountId": self.account, "create": {"d": email}, "ifInState": baseline});
        let replies = self.operation_request(json!([["Email/set", args, "e"]]))?;
        let Some(replies) = replies else { return Ok(CreateReply::Unknown); };
        let Some(reply) = replies.first().filter(|r| r[2] == "e") else { return Ok(CreateReply::Unknown); };
        if reply[0] == "error" && definite_write_refusal(&reply[1]) {
            if reply[1]["type"] == "stateMismatch" { return Ok(CreateReply::StateMismatch); }
            return Err(method_error(&reply[1]));
        }
        if reply[0] == "Email/set" {
            if let Some(id) = reply[1]["created"]["d"]["id"].as_str() {
                return Ok(CreateReply::Created(id.into(), reply[1]["newState"].as_str().map(String::from)));
            }
            if let Some(error) = reply[1]["notCreated"].get("d").filter(|error| definite_write_refusal(error)) {
                return Err(set_error(error));
            }
        }
        Ok(CreateReply::Unknown)
    }

    /// None is an explicit state mismatch. A missing reply is looked up by Message-ID.
    fn create_operation_email(&self, op: &mut Operation, mut email: Value, state: Option<&str>, unknown: &str,
        origins: &[crate::assistant::tools::mail::MessageId])
        -> R<Option<(String, Option<String>)>>
    {
        email["messageId"] = json!([op.message_id]);
        let baseline = match state {
            Some(state) => state.to_string(),
            None => self.operation_state("Email/get", &self.account)?,
        };
        op.create_payload = Some(email.clone());
        op.begin(Phase::Create, Some(baseline.clone()))?;
        crate::assistant::draft_origins::prepare(self.login_key(), &self.account, &op.message_id, "d", origins);
        match self.request_email_create(&email, &baseline) {
            Ok(CreateReply::Created(id, state)) => {
                self.bind_operation_origins(op, &id);
                Ok(Some((id, state)))
            }
            Ok(CreateReply::StateMismatch) => { op.clear(); Ok(None) }
            Ok(CreateReply::Unknown) => self.resolve_create(op, unknown, false)?
                .map(|id| Some((id, None))).ok_or_else(|| "The server did not create the draft. Try again.".into()),
            Err(error) => { op.clear(); Err(error) }
        }
    }

    fn retire_journaled_draft(&self, op: &Operation, replacement: &str) {
        if let Some(old) = &op.original {
            if let Some(id) = old["id"].as_str().filter(|id| *id != replacement) { self.retire_draft(id, old); }
        }
    }

    /// Save or replace a draft. The original metadata and the create share one Email state.
    pub fn save_draft(&self, o: &Outgoing, replace: Option<&str>, protected: &ProtectedDrafts) -> R<String> {
        let mut op = Operation::open(self, "draft", o, replace)?;
        let mut previous_operation = None;
        let was_pending = op.phase.is_some();
        let found = match op.phase.clone() {
            Some(Phase::Saved(id)) => Some(id),
            Some(Phase::Create) => self.resolve_create(&mut op, DRAFT_UNKNOWN, true)?,
            Some(_) => return Err(DRAFT_UNKNOWN.into()),
            None => None,
        };
        let reconciled = if let Some(id) = found {
            let (_, list) = self.email_snapshot(std::slice::from_ref(&id), &["id", "keywords"])?;
            let still_draft = list.iter().any(|m| m["id"] == id && m["keywords"]["$draft"] == true);
            if !still_draft && matches!(op.phase, Some(Phase::Create)) {
                return Err("The server copy changed while the draft save was being confirmed.".into());
            }
            if still_draft && op.same_content {
                self.retire_journaled_draft(&op, &id);
                self.retry_retired_drafts(&id, protected);
                self.record_saved_draft(&mut op, o, &id)?;
                // Parking may reuse an acknowledged autosave instead of the separate backup.
                // In that case retire the extra copy only while it matches its saved version.
                if let Some(replaced) = replace.filter(|replaced| *replaced != id) {
                    self.retire_unused_submission_backup(o, replaced);
                }
                return Ok(id);
            }
            previous_operation = still_draft.then(|| op.original.clone()).flatten();
            op.clear();
            // The editor changed during the uncertainty. Save the current content over the
            // confirmed copy; the original is kept if its state could not be verified.
            Some(id)
        } else { None };
        let ident = self.pick_identity_for(&o.from, o.from_override.as_ref().map(|f| f.1.as_str()), o.identity_id.as_deref())?;
        let roles = self.role_ids()?;
        let drafts = roles.get("drafts").ok_or("No Drafts folder.")?;
        let mut op = if was_pending {
            drop(op);
            Operation::open(self, "draft", o, replace)?
        } else { op };
        let replace = reconciled.as_deref().or(replace);
        let updated = reconciled.as_ref().map(|id| Outgoing { replaces_draft: Some(id.clone()), ..o.clone() });
        let o = updated.as_ref().unwrap_or(o);
        for _ in 0..4 {
            let mut state = None;
            let mut old_draft = None;
            let mut email = self.build_email(o, &ident, drafts, true)?;
            if let Some(old) = replace {
                let (read_state, previous) = self.draft_version(old)?;
                if let Some(previous) = previous {
                    let boxes = previous["mailboxIds"].as_object().filter(|boxes| !boxes.is_empty())
                        .ok_or("The server did not return the original draft folders.")?;
                    let mut keywords = previous["keywords"].as_object().cloned().ok_or("The server did not return the original draft keywords.")?;
                    for keyword in o.keywords.iter().filter(|k| valid_keyword(k)) { keywords.insert(keyword.to_lowercase(), Value::Bool(true)); }
                    email["mailboxIds"] = json!(boxes);
                    email["keywords"] = Value::Object(keywords);
                    old_draft = Some((old, previous));
                }
                state = Some(read_state);
            }
            if !o.missing_files.is_empty() {
                let files = serde_json::to_vec(&o.missing_files).map_err(e)?;
                // ASCII chunks can be folded by the server without changing the decoded names.
                let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(files);
                let chunks = encoded.as_bytes().chunks(60).map(|part| std::str::from_utf8(part).unwrap()).collect::<Vec<_>>();
                email[format!("header:{MISSING_HEADER}:asText")] = json!(format!("v1:{}", chunks.join(" ")));
            } else if o.missing_attachments.is_some() {
                email[format!("header:{MISSING_HEADER}:asText")] = json!("1");
            }
            op.original = old_draft.as_ref().map(|(_, version)| version.clone());
            let origins = crate::assistant::draft_origins::outgoing(self.login_key(), &self.account, replace, &o.assistant_origins);
            let Some((id, created_state)) = self.create_operation_email(&mut op, email, state.as_deref(), DRAFT_UNKNOWN, &origins)? else { continue };
            self.record_saved_draft(&mut op, o, &id)?;
            if let (Some((old, expected)), Some(state)) = (old_draft.filter(|(old, _)| *old != id), created_state) {
                if !self.destroy_draft_in_state(old, &state) { self.queue_retirement(old, Instant::now(), expected); }
            } else {
                self.retire_journaled_draft(&op, &id);
            }
            if let Some(previous) = &previous_operation {
                if let Some(old) = previous["id"].as_str().filter(|old| *old != id) { self.retire_draft(old, previous); }
            }
            self.retry_retired_drafts(&id, protected);
            return Ok(id);
        }
        Err("The original draft kept changing. Try saving again.".into())
    }
    fn bind_operation_origins(&self, op: &Operation, id: &str) {
        crate::assistant::draft_origins::bind(self.login_key(), &self.account, &op.message_id, "d", id);
    }

    fn record_saved_draft(&self, op: &mut Operation, o: &Outgoing, id: &str) -> R<()> {
        self.bind_operation_origins(op, id);
        if let Some(scope) = o.operation_scope.as_deref() {
            op.record(Phase::Saved(id.into()))?;
            crate::mail_operations::remember_unconfirmed_draft(self, scope, id)?;
        } else { op.clear(); }
        Ok(())
    }

    pub(crate) fn save_recovered_edit(&self, outgoing: &Outgoing, protected: &ProtectedDrafts) -> R<String> {
        let mut draft = outgoing.clone();
        draft.replaces_draft = None;
        draft.operation_scope = outgoing.operation_scope.as_ref().map(|id| format!("{id}-after-send"));
        let id = self.save_draft(&draft, None, protected)?;
        if let Ok(op) = Operation::open(self, "send", outgoing, outgoing.replaces_draft.as_deref()) {
            if matches!(op.phase, Some(Phase::Sent(_))) { self.retire_journaled_draft(&op, &id); }
        }
        Ok(id)
    }

    /// Before restoring a local recovery entry, check whether its send was accepted.
    pub(crate) fn recovered_send(&self, o: &Outgoing) -> R<RecoveredSend> {
        if o.operation_scope.is_none() { return Ok(RecoveredSend::None); }
        let mut op = Operation::open(self, "send", o, o.replaces_draft.as_deref())?;
        match op.phase.clone() {
            None => Ok(RecoveredSend::None),
            Some(Phase::Create) => {
                // Submission was never attempted. Recover its server draft before saving.
                let Some(id) = self.resolve_create(&mut op, SEND_UNKNOWN, true)? else { return Ok(RecoveredSend::None); };
                if op.original.is_some() {
                    let (_, copy) = self.draft_version(&id).map_err(|_| SEND_UNKNOWN)?;
                    let drafts = self.role_ids().map_err(|_| SEND_UNKNOWN)?.remove("drafts");
                    op.copy = copy.filter(|draft| drafts.as_ref().is_some_and(|folder|
                        draft["mailboxIds"] == json!({folder.as_str(): true})));
                }
                Ok(match self.refused_send_copy(&mut op, &id, o)? {
                    Some(id) => RecoveredSend::Draft(id),
                    None => RecoveredSend::None,
                })
            }
            Some(Phase::Sent(_)) => Ok(RecoveredSend::Sent { same_content: op.same_draft }),
            Some(Phase::Saved(id)) => {
                Ok(match self.refused_send_copy(&mut op, &id, o)? {
                    Some(id) => RecoveredSend::Draft(id),
                    None => RecoveredSend::None,
                })
            }
            Some(Phase::Submit(email)) => {
                let account = self.account_for("urn:ietf:params:jmap:submission");
                let scope = o.operation_scope.as_deref();
                let sid = match self.resolve_submission(&mut op, &account, &email, scope) {
                    Ok(Some(sid)) => sid,
                    Ok(None) => return Ok(self.recover_canceled_submission(&mut op, &email, o)?
                        .map_or(RecoveredSend::None, RecoveredSend::Draft)),
                    Err(error) if error == SEND_UNCONFIRMED => {
                        return Ok(self.unconfirmed_submission(&mut op, &email, scope)?
                            .map_or(RecoveredSend::None, RecoveredSend::Draft));
                    }
                    Err(error) => return Err(error),
                };
                if op.same_draft { self.retire_journaled_draft(&op, &email); }
                self.finish_submission_backup(&op, &email, scope);
                let _ = op.record(Phase::Sent(sid));
                Ok(RecoveredSend::Sent { same_content: op.same_draft })
            }
        }
    }

    pub(crate) fn finish_recovered_send(&self, scope: &str, remove: impl FnOnce(&str) -> std::io::Result<()>) -> std::io::Result<()> {
        remove(scope)?;
        self.acknowledge_mail_operation("send", scope);
        self.acknowledge_mail_operation("draft", &format!("{scope}-after-send"));
        Ok(())
    }

    pub(crate) fn acknowledge_mail_operation(&self, kind: &str, scope: &str) {
        let outgoing = Outgoing { operation_scope: Some(scope.into()), ..Default::default() };
        if let Ok(mut op) = Operation::open(self, kind, &outgoing, None) {
            if matches!(op.phase, Some(Phase::Saved(_) | Phase::Sent(_))) { op.clear(); }
        }
    }

    /// Send: create in Drafts, submit (with HOLDFOR for delayed/undo send), then move to Sent.
    /// Returns the submission id (for undo) when the server holds it.
    pub fn send_message(&self, o: &Outgoing) -> R<Option<String>> {
        self.send_message_with_draft(o, &mut None)
    }

    pub(crate) fn send_message_with_draft(&self, o: &Outgoing, adopted: &mut Option<String>) -> R<Option<String>> {
        self.send_message_reviewed(o, adopted, None, &mut None)
    }

    pub(crate) fn send_message_reviewed(&self, o: &Outgoing, adopted: &mut Option<String>,
        approved: Option<&str>, prompt: &mut Option<String>) -> R<Option<String>>
    {
        let mut op = Operation::open(self, "send", o, o.replaces_draft.as_deref())?;
        if approved.is_some_and(|message_id|
            !matches!(op.phase, Some(Phase::Submit(_))) || !op.unconfirmed || op.message_id != message_id) {
            return Err(SEND_UNCONFIRMED.into());
        }
        let sub_acc = self.account_for("urn:ietf:params:jmap:submission");
        let confirmed_submission = match op.phase.clone() {
            Some(Phase::Sent(id)) => Some(id),
            Some(Phase::Submit(email)) => match self.resolve_submission(&mut op, &sub_acc, &email, o.operation_scope.as_deref()) {
                Ok(Some(id)) => {
                    self.finish_submission_backup(&op, &email, o.operation_scope.as_deref());
                    Some(id)
                }
                Ok(None) => {
                    *adopted = self.recover_canceled_submission(&mut op, &email, o)?;
                    return Err("The server confirmed that the submission was canceled. Try Send again.".into());
                }
                Err(error) if error == SEND_UNCONFIRMED => {
                    let previously_reported = op.unconfirmed;
                    let scope = o.operation_scope.as_deref();
                    let resend = previously_reported && scope.is_some() && approved == Some(op.message_id.as_str());
                    // Stalwart checks `ifInState` on EmailSubmission/set only from 1.2.0 and an answer can be lost: before sending another
                    // copy, make sure the first submit did not land late
                    let late = if !resend { Ok(None) } else {
                        self.settle_unconfirmed_submission(&sub_acc, &email, &op.message_id, op.missing_since)
                    };
                    if let Ok(Some(found)) = late {
                        self.finish_submission_backup(&op, &email, scope);
                        return match found {
                            LateSend::Submission(id) => self.finish_confirmed_send(op, o, id, true, adopted),
                            // no submission to undo: the copy already went out
                            LateSend::Delivered(copy) => self.finish_confirmed_send(op, o, copy, false, adopted),
                        };
                    }
                    *adopted = self.unconfirmed_submission(&mut op, &email, scope)?;
                    if late.is_err() { return Err(SEND_RECHECK_FAILED.into()); }
                    if let Some(scope) = scope.filter(|_| previously_reported) {
                        if resend {
                            op.clear_checked().map_err(|_| SEND_UNCONFIRMED)?;
                            self.acknowledge_mail_operation("draft", &format!("{scope}-submit-recovery"));
                            drop(op);
                            let next = Outgoing { replaces_draft: adopted.clone().or_else(|| o.replaces_draft.clone()), ..o.clone() };
                            return self.send_message_reviewed(&next, adopted, None, prompt);
                        }
                        *prompt = Some(op.message_id.clone());
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            },
            _ => None,
        };
        if let Some(sid) = confirmed_submission { return self.finish_confirmed_send(op, o, sid, true, adopted); }
        if let Some(Phase::Saved(id)) = op.phase.clone() {
            let explicit_original = o.replaces_draft.as_deref();
            if explicit_original != Some(id.as_str()) && (explicit_original.is_some() || o.operation_scope.is_none()) {
                *adopted = self.refused_send_copy(&mut op, &id, o)?;
                if op.phase.is_some() {
                    let error = if adopted.is_some() { "The previous send copy is now your draft. Try Send again." }
                        else { "Could not finish checking the previous draft copy. Try Send again." };
                    return Err(error.into());
                }
            } else if explicit_original == Some(id.as_str()) || self.draft_version(&id)?.1.is_none() {
                op.clear_checked().map_err(|_| SEND_UNKNOWN)?;
            }
            if op.phase.is_none() {
                drop(op);
                op = Operation::open(self, "send", o, o.replaces_draft.as_deref())?;
            }
        }
        let recovered = match op.phase.clone() {
            Some(Phase::Saved(id)) => Some(id),
            Some(Phase::Create) => Some(self.resolve_create(&mut op, SEND_UNKNOWN, true)?
                .ok_or("The server did not create the send copy. Try Send again.")?),
            _ => None,
        };
        if let Some(id) = recovered.as_ref().filter(|_| !op.same_content) {
            *adopted = self.refused_send_copy(&mut op, id, o)?;
            return Err("The earlier version was found in Drafts. Review your changes before sending again.".into());
        }
        if parse_addresses(&o.to).is_empty() && parse_addresses(&o.cc).is_empty() && parse_addresses(&o.bcc).is_empty() {
            return Err("Add at least one recipient.".into());
        }
        let ident = self.pick_identity_for(&o.from, o.from_override.as_ref().map(|f| f.1.as_str()), o.identity_id.as_deref())?;
        let ident_id = ident["id"].as_str().unwrap_or("").to_string();
        // the identity's own Bcc goes with the send only (Bulwark): as envelope recipients, never
        // in the message, so the copy in Drafts (kept when the submission fails, brought back by
        // an undone send) does not carry it
        let extra = crate::identities::identity_bcc_extra(&o.to, &o.cc, &o.bcc, &ident);
        let roles = self.role_ids()?;
        let drafts = roles.get("drafts").ok_or("No Drafts folder.")?.clone();
        let sent = roles.get("sent").ok_or("No Sent folder.")?.clone();
        let email = self.build_email(o, &ident, &drafts, true)?;
        let rcpts: Vec<String> = parse_addresses(&format!("{},{},{}", o.to, o.cc, o.bcc)).iter().filter_map(|a| a["email"].as_str().map(String::from)).collect();
        // HOLDFOR: a scheduled time (Schedule send), else the undo-send delay (RFC 4865 FUTURERELEASE)
        let max = self.max_delayed_send();
        let hold: Option<u64> = match o.send_at {
            Some(at) => Some(scheduled_hold(at, chrono::Utc::now().timestamp_millis(), max)?),
            None => (o.hold_seconds > 0 && max > 0).then(|| o.hold_seconds.min(max)),
        };
        // the MAIL FROM the server derives from the identity, and the one asked for: the From
        // override, so the Return-Path does not give the identity's address away (Bulwark #1009)
        let identity_mail_from = header_from(&Outgoing { from_override: None, sub_address: None, ..o.clone() }, &ident, &self.username)["email"].as_str().unwrap_or("").to_string();
        let mail_from = o.from_override.as_ref().map(|f| f.1.trim().to_string()).filter(|e| e.contains('@')).unwrap_or_else(|| identity_mail_from.clone());
        let submission = |email_id: &str, mail_from: &str| -> Value {
            let mut sub = json!({"emailId": email_id, "identityId": ident_id});
            let env = send_envelope(mail_from, &identity_mail_from, hold, &rcpts, &extra);
            if let Some(env) = with_dsn(env, mail_from, &rcpts, &extra, o.request_dsn && self.offers_dsn()) { sub["envelope"] = env; }
            sub
        };
        let on_success = json!({"#s": {
            format!("mailboxIds/{drafts}"): null,
            format!("mailboxIds/{sent}"): true,
            "keywords/$draft": null
        }});
        if recovered.is_none() {
            op.original = match o.replaces_draft.as_deref() {
                Some(id) => self.draft_version(id)?.1,
                None => None,
            };
        }
        let draft_copy = match recovered {
            Some(id) => id,
            None => {
                // Retry definite state conflicts only, using the fresh state for each create.
                let mut created = None;
                for _ in 0..4 {
                    let origins = crate::assistant::draft_origins::outgoing(self.login_key(), &self.account,
                        o.replaces_draft.as_deref(), &o.assistant_origins);
                    created = self.create_operation_email(&mut op, email.clone(), None, SEND_UNKNOWN, &origins)?;
                    if created.is_some() { break; }
                }
                created.ok_or("The mail kept changing before creating the send copy.")?.0
            }
        };
        let (_, current_copy) = self.draft_version(&draft_copy)?;
        let Some(copy) = current_copy else {
            op.clear_checked().map_err(|_| SEND_UNKNOWN)?;
            return Err("The send copy is no longer a draft. Try Send again.".into());
        };
        if copy["mailboxIds"] != json!({drafts.as_str(): true}) {
            op.clear_checked().map_err(|_| SEND_UNKNOWN)?;
            return Err("The send copy changed folders. Try Send again.".into());
        }
        op.copy = Some(copy);
        let sub_state = match self.operation_state("EmailSubmission/get", &sub_acc) {
            Ok(state) => state,
            Err(error) => {
                *adopted = self.refused_send_copy(&mut op, &draft_copy, o)?;
                return Err(error);
            }
        };
        if let (Some(at), Some(filing)) = (o.send_at, &o.scheduled_filing) {
            // The Email ID already exists. Saving the plan now lets a restart find its
            // submission even if the server accepted it after the send window closed.
            if let Err(error) = crate::schedule::remember_filing(self, "", &draft_copy, at, filing.clone()) {
                *adopted = self.refused_send_copy(&mut op, &draft_copy, o)?;
                return Err(format!("Could not save the scheduled filing choice: {error}"));
            }
        }
        // On servers that check it, the state precondition also stops a delayed request from
        // being accepted after a reconciliation read saw a later submission state. Stalwart checks
        // `ifInState` on EmailSubmission/set since 1.2.0 (crates/jmap/src/submission/set.rs), but older
        // servers do not and an answer can be lost, so an approved re-send first looks for a late
        // submission (`settle_unconfirmed_submission`).
        if let Err(error) = op.begin(Phase::Submit(draft_copy.clone()), Some(sub_state.clone())) {
            if o.scheduled_filing.is_some() { crate::schedule::clear_filing(self, &sub_acc, &draft_copy, ""); }
            return Err(error);
        }
        let submit = |sender: &str| -> R<Option<Value>> {
            let replies = self.operation_request(json!([["EmailSubmission/set", {
                "accountId": sub_acc, "ifInState": sub_state,
                "create": {"s": submission(&draft_copy, sender)},
                "onSuccessUpdateEmail": on_success
            }, "s"]]));
            let reply = replies?.and_then(|replies| replies.into_iter().find(|r| r[2] == "s"));
            match reply {
                Some(r) if r[0] == "error" && definite_write_refusal(&r[1]) => Err(method_error(&r[1])),
                Some(r) if r[0] == "EmailSubmission/set" &&
                    (r[1]["created"]["s"]["id"].is_string() || r[1]["notCreated"].get("s").is_some_and(|error|
                        definite_write_refusal(error))) => Ok(Some(r[1].clone())),
                _ => Ok(None),
            }
        };
        let mut response = submit(&mail_from);
        if response.as_ref().ok().and_then(Option::as_ref).is_some_and(|reply| mail_from_refused(&reply["notCreated"]["s"]))
            && !mail_from.eq_ignore_ascii_case(&identity_mail_from)
        {
            // the in-flight window (`settle_unconfirmed_submission`) counts from the last submit
            op.missing_since = Some(chrono::Utc::now().timestamp());
            let _ = op.record(Phase::Submit(draft_copy.clone()));
            response = submit(&identity_mail_from);
        }
        if matches!(response, Ok(None)) {
            // a lost answer: the request may have gone out again after a 401 renewal
            // (`post_transport`), so the window starts no earlier than now
            op.missing_since = Some(chrono::Utc::now().timestamp());
            let _ = op.record(Phase::Submit(draft_copy.clone()));
        }
        let created_reply = response.as_ref().ok().and_then(Option::as_ref).map(|r| r["created"]["s"].clone());
        let submission = match response {
            Ok(None) => match self.resolve_submission(&mut op, &sub_acc, &draft_copy, o.operation_scope.as_deref()) {
                Ok(Some(id)) => {
                    self.finish_submission_backup(&op, &draft_copy, o.operation_scope.as_deref());
                    Ok(id)
                }
                Ok(None) => Err("The server confirmed that the submission was canceled. Try Send again.".into()),
                Err(error) if error == SEND_UNCONFIRMED => {
                    *adopted = self.unconfirmed_submission(&mut op, &draft_copy, o.operation_scope.as_deref())?;
                    return Err(error);
                }
                Err(error) => return Err(error),
            },
            Ok(Some(reply)) => {
                if let Some(limit) = rejected_hold_limit(&reply["notCreated"]["s"]) {
                    self.hold_limit.fetch_min(limit, std::sync::atomic::Ordering::Relaxed);
                    Err(hold_limit_error(limit))
                } else { created_id(&reply, "s") }
            }
            Err(error) => Err(error),
        };
        let sid = match submission {
            Ok(id) => id,
            Err(error) => {
                if o.scheduled_filing.is_some() { crate::schedule::clear_filing(self, &sub_acc, &draft_copy, ""); }
                *adopted = self.refused_send_copy(&mut op, &draft_copy, o)?;
                return Err(error);
            }
        };
        // Stalwart refuses recipients at RCPT yet still creates a final submission whose
        // deliveryStatus says `delivered: "no"` (F11): read it rather than report a plain send.
        self.check_refused(&mut op, o, &sub_acc, &sid, Some(&draft_copy), created_reply.as_ref().unwrap_or(&Value::Null), adopted)?;
        if let Some(at) = o.send_at.filter(|_| o.scheduled_filing.is_some()) {
            crate::schedule::reschedule_filing(self, &sub_acc, &draft_copy, "", Some((&sid, at)));
        }
        self.retire_journaled_draft(&op, &draft_copy);
        if o.operation_scope.is_some() { let _ = op.record(Phase::Sent(sid.clone())); }
        else { op.clear(); }
        SENT_EMAIL.with(|w| *w.borrow_mut() = Some(draft_copy.clone()));
        if let Some(orig) = &o.answering {
            let _ = self.call(json!([["Email/set", {"accountId": self.account, "update": { orig: answered_patch(o.forwarding, mark_read_on_reply()) }}, "a"]]));
        }
        Ok(hold.is_some_and(|h| h > 0).then_some(sid))
    }

    /// After an accepted submit `sid`: when every recipient was refused at RCPT, nothing went
    /// out, so the copy `email` (if known) goes back to Drafts, the record is destroyed once it
    /// is back, and the send is an error naming them; when some were, a warning
    /// ([`take_send_warning`]).
    #[allow(clippy::too_many_arguments)]
    fn check_refused(&self, op: &mut Operation, o: &Outgoing, sub_acc: &str, sid: &str, email: Option<&str>,
        created: &Value, adopted: &mut Option<String>) -> R<()>
    {
        match self.refused_recipients(sub_acc, sid, created) {
            Some((list, true)) => {
                let refused = format!("the server refused every recipient: {}.", refused_list(&list));
                let Some(email) = email else {
                    op.clear();
                    return Err(format!("{refused} The message is in Sent."));
                };
                if o.scheduled_filing.is_some() { crate::schedule::clear_filing(self, sub_acc, email, sid); }
                if self.restore_draft_in(&self.account, email) {
                    let _ = self.call(json!([["EmailSubmission/set", {"accountId": sub_acc, "destroy": [sid]}, "d"]]));
                }
                *adopted = self.refused_send_copy(op, email, o)?;
                Err(refused)
            }
            Some((list, false)) => {
                SEND_WARNING.with(|w| *w.borrow_mut() = Some(format!("Not delivered to {}.", refused_list(&list))));
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// The recipients a submission's `deliveryStatus` marks `delivered: "no"` (refused at RCPT),
    /// each with the server's SMTP reply, and whether that is every recipient. Reads the status
    /// from the create answer `created`, else from EmailSubmission/get; `None` when nothing was
    /// refused or the status cannot be read.
    fn refused_recipients(&self, acc: &str, sid: &str, created: &Value) -> Option<(Vec<(String, String)>, bool)> {
        let status = if created["deliveryStatus"].is_object() { created["deliveryStatus"].clone() } else {
            let r = self.call(json!([["EmailSubmission/get", {"accountId": acc, "ids": [sid],
                "properties": ["id", "deliveryStatus"]}, "ds"]])).ok()?;
            r[0][1]["list"].as_array()?.iter().find(|s| s["id"] == sid)?["deliveryStatus"].clone()
        };
        refused_in(&status)
    }

    /// The journaled submit `sid` turned out to be accepted: the send is done. `undo`: `sid` is a
    /// submission that a held send can still cancel.
    fn finish_confirmed_send(&self, mut op: Operation, o: &Outgoing, sid: String, undo: bool,
        adopted: &mut Option<String>) -> R<Option<String>>
    {
        if undo {
            let email = match &op.phase { Some(Phase::Submit(email)) => Some(email.clone()), _ => None };
            let sub_acc = self.account_for("urn:ietf:params:jmap:submission");
            self.check_refused(&mut op, o, &sub_acc, &sid, email.as_deref(), &Value::Null, adopted)?;
            if let (Some(email), Some(at)) = (email, o.send_at.filter(|_| o.scheduled_filing.is_some())) {
                crate::schedule::reschedule_filing(self, &sub_acc, &email, "", Some((&sid, at)));
            }
        }
        if let Some(Phase::Submit(email)) = &op.phase { self.retire_journaled_draft(&op, email); }
        if !op.same_content { return Err("The earlier version was sent. Review your changes before sending again.".into()); }
        if o.operation_scope.is_some() { let _ = op.record(Phase::Sent(sid.clone())); }
        else { op.clear(); }
        Ok((undo && (o.hold_seconds > 0 || o.send_at.is_some())).then_some(sid))
    }

    /// Before an approved re-send of a message whose submit was never confirmed: whether it
    /// went out after all. Its copies are the journaled send copy `email` and every message with
    /// its `message_id` (a message to yourself also lands in Inbox): one that is no longer a
    /// draft went out ([`LateSend::Delivered`]); else a held or sent submission of any of them
    /// ([`LateSend::Submission`]). Stalwart checks `ifInState` on EmailSubmission/set since 1.2.0, but
    /// older servers do not and an answer can be lost, so a create it was still working on can land after a look that found nothing: this looks,
    /// waits (`recheck_delay`: `RESEND_RECHECK_WAIT`, or until `SUBMIT_IN_FLIGHT` has passed
    /// since `dispatched`, Unix seconds), and looks again. Err when a look fails: then nothing
    /// may be sent again.
    fn settle_unconfirmed_submission(&self, acc: &str, email: &str, message_id: &str, dispatched: Option<i64>)
        -> R<Option<LateSend>>
    {
        for look in 0..2 {
            if look > 0 {
                recheck_pause(recheck_delay(chrono::Utc::now().timestamp(), dispatched, RESEND_RECHECK_WAIT, SUBMIT_IN_FLIGHT));
            }
            let copies = self.operation_copies(email, message_id)?;
            if let Some((id, _)) = copies.iter().find(|(_, draft)| !draft) { return Ok(Some(LateSend::Delivered(id.clone()))); }
            // the send copy may be gone (the recovery fence), its submission not
            let ids = std::iter::once(email).chain(copies.iter().map(|(id, _)| id.as_str()).filter(|id| *id != email));
            for id in ids {
                if let Some((sid, _)) = self.live_submission_of(acc, id, "")? { return Ok(Some(LateSend::Submission(sid))); }
            }
        }
        Ok(None)
    }

    /// The send copy `email` (when it still exists) and every message with `message_id`, each
    /// with whether it is still a draft. Err when the server's answers do not add up.
    fn operation_copies(&self, email: &str, message_id: &str) -> R<Vec<(String, bool)>> {
        let mut ids = self.query_all("Email/query", &self.account, json!({"filter": {"header": ["Message-ID", message_id]}}))?;
        if !ids.iter().any(|id| id == email) { ids.push(json!(email)); }
        let list = self.get_all("Email/get", &self.account, &ids, Some(&json!(["id", "messageId", "keywords"])))?;
        if list.iter().any(|m| !ids.contains(&m["id"]))
            || ids.iter().any(|id| id != email && !list.iter().any(|m| &m["id"] == id)) {
            return Err("The server did not confirm the messages in the operation lookup.".into());
        }
        Ok(list.iter().filter(|m| m["id"] == email
            || m["messageId"].as_array().is_some_and(|ids| ids.iter().any(|id| id == message_id)))
            .filter_map(|m| Some((m["id"].as_str()?.to_string(), m["keywords"]["$draft"] == true))).collect())
    }

    /// Move a scheduled submission to another time (Bulwark rescheduleEmailSubmission): cancel
    /// the original first (servers may allow one active submission per message), then submit
    /// the same message again with HOLDFOR for the new time and the original envelope. When
    /// that fails the original is put back at its old time; when even that fails the message
    /// goes back to Drafts so it does not sit in Sent looking sent. Only a clear refusal leads
    /// to those fallbacks: a create whose answer was lost may still have been made, so the
    /// server is asked first, and when it cannot say, nothing more is done ([`RESCHEDULE_UNKNOWN`]).
    pub fn reschedule_submission(&self, id: &str, at_ms: i64) -> R<String> {
        let acc = self.account_for("urn:ietf:params:jmap:submission");
        let max = self.max_delayed_send();
        scheduled_hold(at_ms, chrono::Utc::now().timestamp_millis(), max)?;
        let r = self.call(json!([["EmailSubmission/get", {"accountId": acc, "ids": [id], "properties": ["emailId", "identityId", "envelope", "sendAt", "undoStatus"]}, "g"]]))?;
        let orig = r[0][1]["list"][0].clone();
        if orig.is_null() { return Err("This message is no longer scheduled.".into()); }
        if orig["undoStatus"].as_str() != Some("pending") {
            return Err(if orig["undoStatus"] == "final" { "This message was already sent." } else { "This message is no longer scheduled." }.into());
        }
        let email_id = orig["emailId"].as_str().ok_or("This message is no longer scheduled.")?.to_string();
        let ident_id = orig["identityId"].as_str().unwrap_or("").to_string();
        let old_at = orig["sendAt"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp_millis());
        // the envelope it had, else one from the recipients of the message
        let (from, rcpt) = match orig["envelope"]["rcptTo"].as_array().filter(|a| !a.is_empty()) {
            Some(rc) => (orig["envelope"]["mailFrom"]["email"].as_str().unwrap_or("").to_string(), rc.iter().map(|x| json!({"email": x["email"]})).collect::<Vec<_>>()),
            None => {
                let e = self.call(json!([["Email/get", {"accountId": acc, "ids": [email_id], "properties": ["from", "to", "cc", "bcc"]}, "e"]]))?;
                let m = &e[0][1]["list"][0];
                let rc: Vec<Value> = ["to", "cc", "bcc"].iter().flat_map(|k| m[*k].as_array().cloned().unwrap_or_default()).map(|x| json!({"email": x["email"]})).collect();
                (m["from"][0]["email"].as_str().unwrap_or("").to_string(), rc)
            }
        };
        let from = if from.is_empty() { self.username.clone() } else { from };
        let roles = self.role_ids()?;
        let sent = roles.get("sent").cloned();
        let after_cancel = match self.call(json!([["EmailSubmission/set", {"accountId": acc, "update": { id: {"undoStatus": "canceled"} }}, "c"]])) {
            Ok(c) => {
                if let Some(err) = c[0][1]["notUpdated"].get(id) { return Err(set_error(err)); }
                // every create below names the state after the cancel, so at most one of them can land
                // where the server checks it (Stalwart does since 1.2.0, older ones do not, and a lost answer is not covered: see `settle_lost_submission`)
                c[0][1]["newState"].as_str().map(String::from)
            }
            // the answer may have been lost after the server applied the cancel: read the
            // submission again before deciding, or the message would sit cancelled in Sent
            Err(e) => {
                let Ok(r) = self.call(json!([["EmailSubmission/get", {"accountId": acc, "ids": [id], "properties": ["undoStatus"]}, "r"]])) else {
                    return Err(CANCEL_UNKNOWN.into());
                };
                match r[0][1]["list"][0]["undoStatus"].as_str() {
                    // the state the read was made at: the creates name it, as after a cancel that was answered
                    Some("canceled") => r[0][1]["state"].as_str().map(String::from),
                    Some("pending") => return Err(format!("Nothing was changed: {e}. The message is still scheduled.")),
                    Some("final") => return Err("This message was already sent.".into()),
                    _ => return Err("This message is no longer scheduled.".into()),
                }
            }
        };
        crate::schedule::reschedule_filing(self, &acc, &email_id, id, None);
        let create = |until: Option<i64>| -> Resubmit {
            let mut mail_from = json!({"email": from});
            if let Some(t) = until {
                let secs = ((t - chrono::Utc::now().timestamp_millis()) as f64 / 1000.0).ceil().max(1.0) as u64;
                mail_from["parameters"] = json!({"HOLDFOR": secs.to_string()});
            }
            let mut args = json!({"accountId": acc, "create": {"n": {"emailId": email_id, "identityId": ident_id, "envelope": {"mailFrom": mail_from, "rcptTo": rcpt}}}});
            if let Some(state) = &after_cancel { args["ifInState"] = json!(state); }
            if let Some(sent) = &sent {
                args["onSuccessUpdateEmail"] = json!({"#n": {"mailboxIds": { sent.as_str(): true }, "keywords/$draft": null}});
            }
            let result = match resubmit_reply(self.operation_request(json!([["EmailSubmission/set", args, "s"]]))) {
                // the answer was lost: the server says whether it made one
                Resubmit::Lost => self.settle_lost_submission(&acc, &email_id, id, RECHECK_WAIT),
                // something changed since the cancel: an earlier create of this reschedule may
                // have landed late, so it is looked for before anything else
                Resubmit::Mismatch => match self.live_submission_of(&acc, &email_id, id) {
                    Ok(Some((n, at))) => Resubmit::Found(n, at),
                    Ok(None) => Resubmit::Refused("someone else changed the scheduled sends at the same time".into()),
                    Err(_) => Resubmit::Lost,
                },
                made => made,
            };
            let replacement = match &result {
                Resubmit::Made(new) => until.map(|at| (new.as_str(), at)),
                Resubmit::Found(new, at) => at.or(until).map(|at| (new.as_str(), at)),
                _ => None,
            };
            if let Some(replacement) = replacement {
                crate::schedule::reschedule_filing(self, &acc, &email_id, id, Some(replacement));
            }
            result
        };
        let mut keep_record = false;
        let res = match create(Some(at_ms)) {
            Resubmit::Made(n) | Resubmit::Found(n, _) => Ok(n),
            // it may be scheduled at the new time: a fallback could send it twice
            Resubmit::Lost | Resubmit::Mismatch => return Err(RESCHEDULE_UNKNOWN.into()),
            Resubmit::Refused(e) => {
                let mut out = Err(format!("Reschedule failed and the message is no longer scheduled: {e}"));
                for step in reschedule_fallbacks(old_at, chrono::Utc::now().timestamp_millis()) {
                    match step {
                        RescheduleFallback::Recreate(t) => match create(Some(t)) {
                            Resubmit::Made(_) => {
                                out = Err(format!("Nothing was changed: {e}. The message is still scheduled."));
                                break;
                            }
                            // one is there: the first create landed late, or this one did
                            Resubmit::Found(n, found_at) => {
                                out = if nearer_new_time(found_at, at_ms, t) { Ok(n) }
                                    else { Err(format!("Nothing was changed: {e}. The message is still scheduled.")) };
                                break;
                            }
                            Resubmit::Lost => return Err(RESCHEDULE_UNKNOWN.into()),
                            Resubmit::Refused(_) | Resubmit::Mismatch => {}
                        },
                        RescheduleFallback::RestoreDraft => {
                            crate::schedule::clear_filing(self, &acc, &email_id, id);
                            // the message lives in the submission's account (RFC 8621 §7)
                            if self.restore_draft_in(&acc, &email_id) {
                                out = Err(format!("Reschedule failed: {e}. The message is back in Drafts."));
                            } else {
                                // cancelled, in Sent, not moved back: the record stays for Retry
                                keep_record = true;
                                out = Err(DRAFTS_RESTORE_FAILED.into());
                            }
                        }
                    }
                }
                out
            }
        };
        // the canceled record is housekeeping only (counts against the submission limit)
        if !keep_record { let _ = self.call(json!([["EmailSubmission/set", {"accountId": acc, "destroy": [id]}, "d"]])); }
        res
    }

    /// A reschedule create whose answer was lost: whether the server made it. Stalwart honours
    /// `ifInState` on EmailSubmission/set only from 1.2.0 on (and the answer can be lost), so a create it is still working on could land after
    /// one look; when the first finds none it looks again after `wait`. Made, Refused (none
    /// there either time) or Lost (it could not be checked).
    fn settle_lost_submission(&self, acc: &str, email: &str, except: &str, wait: std::time::Duration) -> Resubmit {
        for look in 0..2 {
            if look > 0 { std::thread::sleep(wait); }
            match self.live_submission_of(acc, email, except) {
                Ok(Some((n, at))) => return Resubmit::Found(n, at),
                Ok(None) => {}
                Err(_) => return Resubmit::Lost,
            }
        }
        Resubmit::Refused("the server did not confirm it".into())
    }

    /// The server's `undoStatus` of submission `id` (None when it is gone): after [`CANCEL_UNKNOWN`].
    pub fn submission_undo_status(&self, id: &str) -> R<Option<String>> {
        let acc = self.account_for("urn:ietf:params:jmap:submission");
        let r = self.call(json!([["EmailSubmission/get", {"accountId": acc, "ids": [id], "properties": ["undoStatus"]}, "u"]]))?;
        Ok(r[0][1]["list"][0]["undoStatus"].as_str().map(String::from))
    }

    /// Whether the server has a held or sent submission of scheduled message `email` other than
    /// `except` (the one a reschedule canceled): after [`RESCHEDULE_UNKNOWN`].
    pub fn rescheduled_submission(&self, email: &str, except: &str) -> R<Option<String>> {
        Ok(self.live_submission_of(&self.account_for("urn:ietf:params:jmap:submission"), email, except)?.map(|(id, _)| id))
    }

    /// A submission of `email` other than `except` that is still held or already went out
    /// (what a create whose answer was lost may have made); None when there is none. Err when
    /// the server's answers do not add up (a record it listed but did not return).
    /// With it, its release time (Unix ms) when the server gives one.
    pub(crate) fn live_submission_of(&self, acc: &str, email: &str, except: &str) -> R<Option<(String, Option<i64>)>> {
        let ids = self.query_all("EmailSubmission/query", acc, json!({"filter": {"emailIds": [email]}}))?;
        let ids: Vec<Value> = ids.into_iter().filter(|s| s != except).collect();
        if ids.is_empty() { return Ok(None); }
        let list = self.get_all("EmailSubmission/get", acc, &ids, Some(&json!(["id", "emailId", "undoStatus", "deliveryStatus", "sendAt"])))?;
        let returned = list.iter().filter(|s| ids.contains(&s["id"])).map(|s| &s["id"]).collect::<HashSet<_>>();
        if returned.len() != ids.len() || list.iter().any(|s| s["emailId"] != email) {
            return Err("The server's list of scheduled sends did not add up.".into());
        }
        Ok(list.iter().find(|s| s["id"] != except && s["emailId"] == email && (
            matches!(s["undoStatus"].as_str(), Some("pending" | "final"))
                || s["deliveryStatus"].as_object().is_some_and(|d| d.values().any(|r| r["delivered"] == "yes"))
        )).and_then(|s| Some((s["id"].as_str()?.to_string(),
            s["sendAt"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d| d.timestamp_millis())))))
    }

    /// Return a canceled message to Drafts while preserving any other memberships.
    fn restore_draft_in(&self, acc: &str, eid: &str) -> bool {
        let scoped = (acc != self.account).then(|| self.scoped(acc));
        scoped.as_ref().unwrap_or(self).restore_draft(eid)
    }

    /// Undo a held submission. Keep the canceled record for Retry until the server
    /// acknowledges that the same Email is back in Drafts.
    pub fn cancel_submission(&self, id: &str) -> R<Option<DraftLocation>> {
        let acc = self.account_for("urn:ietf:params:jmap:submission");
        let cancel = self.request(json!([["EmailSubmission/set", {
            "accountId": acc, "update": { id: {"undoStatus": "canceled"} }
        }, "c"]]));
        let replies = self.call(json!([["EmailSubmission/get", {
            "accountId": acc, "ids": [id], "properties": ["id", "emailId", "undoStatus"]
        }, "g"]]))?;
        let submission = replies[0][1]["list"].as_array().into_iter().flatten().find(|s| s["id"] == id)
            .ok_or("The server could not confirm the cancellation.")?;
        if submission["undoStatus"] == "final" { return Err("The message has already been sent.".into()); }
        if submission["undoStatus"] != "canceled" {
            let replies = cancel?;
            if let Some(refusal) = replies.first().and_then(|r| r[1]["notUpdated"].get(id)) {
                return Err(set_error(refusal));
            }
            return Err("The server could not confirm the cancellation.".into());
        }
        self.restore_canceled(&acc, submission)
    }

    /// Retry of a cancel whose move back to Drafts failed ([`DRAFTS_RESTORE_FAILED`]): only the
    /// move, for submission `id` that the server says is canceled; nothing is canceled again.
    pub fn restore_canceled_submission(&self, id: &str) -> R<Option<DraftLocation>> {
        let acc = self.account_for("urn:ietf:params:jmap:submission");
        let replies = self.call(json!([["EmailSubmission/get", {
            "accountId": acc, "ids": [id], "properties": ["id", "emailId", "undoStatus"]
        }, "g"]]))?;
        let submission = replies[0][1]["list"].as_array().into_iter().flatten().find(|s| s["id"] == id)
            .ok_or(CANCELED_SEND_GONE)?;
        if submission["undoStatus"] == "final" { return Err(ALREADY_SENT.into()); }
        if submission["undoStatus"] != "canceled" { return Err(SEND_NOT_CANCELLED.into()); }
        self.restore_canceled(&acc, submission)
    }

    /// The canceled `submission`'s message back to Drafts; its record goes only once it is there.
    fn restore_canceled(&self, acc: &str, submission: &Value) -> R<Option<DraftLocation>> {
        let id = submission["id"].as_str().unwrap_or_default();
        let eid = submission["emailId"].as_str().ok_or("The server did not identify the canceled message.")?;
        crate::schedule::clear_filing(self, acc, eid, id);
        if !self.restore_draft_in(acc, eid) { return Err(DRAFTS_RESTORE_FAILED.into()); }
        let _ = self.call(json!([["EmailSubmission/set", {"accountId": acc, "destroy": [id]}, "d"]]));
        Ok(Some(DraftLocation { account: acc.into(), id: eid.into() }))
    }

    /// Move a message back to Drafts with `$draft`; retry once with fresh folder roles.
    pub(crate) fn restore_draft(&self, eid: &str) -> bool {
        for fresh in [false, true] {
            if fresh { self.roles.lock().unwrap().take(); }
            let Ok(roles) = self.role_ids() else { continue };
            let Some(drafts) = roles.get("drafts") else { continue };
            let mut patch = json!({mailbox_path(drafts): true, "keywords/$draft": true});
            if let Some(sent) = roles.get("sent").filter(|sent| *sent != drafts) {
                patch[mailbox_path(sent)] = Value::Null;
            }
            let replies = self.call(json!([["Email/set", {"accountId": self.account, "update": {eid: patch}}, "u"]]));
            if replies.is_ok_and(|r| r[0][0] == "Email/set" && r[0][1]["updated"].get(eid).is_some()) { return true; }
        }
        false
    }
    // ------------------------------------------------------------------
    // Push (RFC 8620 §7.3 EventSource)
    // ------------------------------------------------------------------

    /// Blocks reading the event stream (RFC 8620 §7.3) for the given data types, calling
    /// `on_event` with each event (pings included, so a stopped caller notices within 30 s);
    /// it returns `false` to stop. `ping` asks the server for a
    /// keep-alive every 30 s (Stalwart's minimum) and a read that stays silent for 75 s counts as a
    /// dead connection, so the caller can reconnect. OAuth tokens are renewed on 401.
    pub fn watch(&self, types: &[&str], on_event: &mut dyn FnMut(PushEvent) -> bool) -> R<()> {
        let t = self.url_template("eventSourceUrl").ok_or("No push support.")?;
        if offline_simulated() { return Err(SIMULATED_OFFLINE.into()); }
        let types = if types.is_empty() { "*".to_string() } else { types.join(",") };
        let url = t.replace("{types}", &pct(&types).replace("%2C", ",")).replace("{closeafter}", "no").replace("{ping}", "30");
        // reqwest's blocking timeout bounds each read, not the whole stream
        let client = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(75))
            .redirect(reqwest::redirect::Policy::none())
            .tcp_keepalive(std::time::Duration::from_secs(30)).build().map_err(e)?;
        self.renew_if_due()?;
        let open = |auth: String| crate::redirect::send(&url, true, |u| client.get(u).header("Authorization", auth.clone())
            .header("Accept", "text/event-stream").header("Cache-Control", "no-cache"));
        let sent = self.auth_header();
        let mut resp = open(sent.clone())?;
        if resp.status() == 401 && self.oauth.is_some() {
            self.renew()?;
            resp = open(self.auth_header())?;
        } else if resp.status() == 401 && retry_after_401(&sent, &self.auth_header()) {
            resp = open(self.auth_header())?;
        }
        if resp.status() == 401 { return Err(self.reject()); }
        if !resp.status().is_success() { return Err(format!("Push failed ({})", resp.status())); }
        if !on_event(PushEvent::Open) { return Ok(()); }
        let mut reader = std::io::BufReader::new(resp);
        let mut parser = SseParser::default();
        let mut line = String::new();
        while read_push_line(&mut reader, &mut line).map_err(e)? {
            let event = parser.line(&line);
            if parser.oversized { return Err("Push event too large.".into()); }
            if let Some(ev) = event {
                if let Ok(path) = std::env::var("MDMAIL_JMAP_TRACE") {
                    let what = match &ev { PushEvent::State(v) => format!("state {}", v["changed"]), PushEvent::Ping => "ping".into(), e => format!("{e:?}") };
                    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                        use std::io::Write; let _ = writeln!(f, "{} PUSH {what}", chrono::Local::now().format("%H:%M:%S%.3f"));
                    }
                }
                if !on_event(ev) { return Ok(()); }
            }
        }
        Err("Push stream closed.".into())
    }

    // ------------------------------------------------------------------
    // Vacation, quota
    // ------------------------------------------------------------------

    /// Every Quota object of the account (RFC 9425 Quota/get, `ids` null), for the Account page.
    /// Empty when the server has no quota capability (Stalwart sends none for an unlimited account).
    pub fn quotas(&self) -> R<Vec<Value>> {
        if !self.has("urn:ietf:params:jmap:quota") { return Ok(vec![]); }
        let acc = self.account_for("urn:ietf:params:jmap:quota");
        let r = self.call(json!([["Quota/get", {"accountId": acc, "ids": null}, "q"]]))?;
        Ok(r[0][1]["list"].as_array().cloned().unwrap_or_default())
    }

    /// Used and total of the mail storage quota (Bulwark getQuota): the soft limit counts as the
    /// total when the server sets one below the hard limit. Total 0: no limit.
    pub fn quota(&self) -> R<Option<(u64, u64)>> {
        let list = self.quotas()?;
        Ok(crate::quota::pick(&list).map(|q| (q["used"].as_u64().unwrap_or(0), crate::quota::effective_limit(q))))
    }
}

#[test]
fn an_oauth_login_descriptor_uses_the_jmap_username_instead_of_the_hint() {
    let mut bob = Client::fake("https://mx.example.test", "b1", &[], |_| unreachable!());
    bob.username = "bob".into();
    bob.session["username"] = json!("bob");
    bob.oauth = Some(Arc::new(std::sync::Mutex::new(crate::oauth::Tokens {
        access: "fixture".into(), refresh: Some("fixture".into()), expires: None,
        token_endpoint: "https://mx.example.test/token".into(), client_id: "fixture".into(), client_secret: None, password_code: false, scope: String::new(), scopes_offered: false, scopes_requested: None, user: String::new(),
    })));
    let id = bob.login_descriptor("https://mx.example.test/Case", "alice");
    assert_eq!((&*id.user, &*id.kind, &*id.server), ("bob", "oauth", "https://mx.example.test/Case"));
    assert_eq!(id.accounts, ["b1"]);
}

#[test]
fn a_password_login_uses_the_reported_principal_and_keeps_the_authentication_alias() {
    let mut c = Client::fake("https://mx.example.test", "personal", &[], |_| unreachable!());
    c.session["username"] = json!("Principal");
    let id = c.login_descriptor(&c.base, "alias@example.test");
    assert_eq!(id.user, "Principal");
    c.session["accounts"] = json!({"shared":{}});
    let granted = c.login_descriptor(&c.base, "alias@example.test");
    assert!(id.descriptor_eq(&granted));
    assert_ne!(id.accounts, granted.accounts);
    c.session["username"] = Value::Null;
    assert!(c.login_descriptor(&c.base, "alias@example.test").user.is_empty());
}

/// Body value limit when a message is opened (what the first Email/get asks for).
pub const OPEN_BODY_MAX_BYTES: u64 = 2_000_000;
/// Body value limit of the refetch for a cut body. Bulwark TRUNCATED_BODY_REFETCH_MAX_BYTES
/// (lib/jmap/client.ts:71). RFC 8621 §4.2 wants a positive maxBodyValueBytes, so there is no
/// "unlimited"; a body past this stays cut and the notice points at the source.
pub const TRUNCATED_BODY_REFETCH_MAX_BYTES: u64 = 8_000_000;

pub(crate) fn is_text_body_part(part: &Value) -> bool {
    // Full Email/get includes type. Older local messages can omit it for a text part.
    part["type"].as_str().is_none_or(|mime| mime.split_once('/')
        .is_some_and(|(kind, _)| kind.eq_ignore_ascii_case("text")))
}

pub(crate) fn text_body_values(message: &Value) -> impl Iterator<Item = &Value> {
    ["textBody", "htmlBody"].into_iter()
        .flat_map(|key| message[key].as_array().into_iter().flatten())
        .filter(|part| is_text_body_part(part))
        .filter_map(|part| part["partId"].as_str())
        .map(|id| &message["bodyValues"][id])
}

/// The Email/get that fetches the body values of one message again with the larger limit.
pub fn refetch_body_request(account: &str, id: &str) -> Value {
    json!([["Email/get", {"accountId": account, "ids": [id], "properties": ["id", "bodyValues", "keywords"],
        "fetchTextBodyValues": true, "fetchHTMLBodyValues": true, "maxBodyValueBytes": TRUNCATED_BODY_REFETCH_MAX_BYTES}, "g"]])
}

/// Replace a message's body values with the refetched ones and note the limit they were fetched at.
pub fn apply_refetched_bodies(m: &mut Value, values: Map<String, Value>, keywords: Value) {
    if let Some(message) = m.as_object_mut() {
        message.remove("__bodyLinksOff");
        message.remove("__unknownBodyPolicy");
        message.remove("__bodyRefetchError");
    }
    if let Some(fresh) = keywords.as_object().filter(|map| map.get("$phishing").is_none_or(Value::is_boolean)) {
        let mut merged = m["keywords"].as_object().cloned().unwrap_or_default();
        let flagged = merged.get("$phishing").is_some_and(|flag| *flag == true);
        merged.extend(fresh.clone());
        if flagged { merged.insert("$phishing".into(), json!(true)); }
        m["keywords"] = Value::Object(merged);
    } else {
        m["__unknownBodyPolicy"] = json!(true);
    }
    m["bodyValues"] = Value::Object(values);
    m["__bodyLimit"] = json!(TRUNCATED_BODY_REFETCH_MAX_BYTES);
}

// ----------------------------------------------------------------------
#[cfg(test)]
#[test]
fn destroy_reports_refused_and_unconfirmed_ids() {
    let c = Client::fake("https://destroy.example.test", "a", &[], |calls| {
        let args = &calls[0][1];
        assert_eq!(args["accountId"], "a");
        assert_eq!(args["destroy"], json!(["ok", "denied", "missing"]));
        Ok(vec![json!(["Email/set", {"destroyed": ["ok"], "notDestroyed": {
            "denied": {"type": "forbidden", "description": "no right"}}}, "d"])])
    });
    let err = c.destroy(&["ok".into(), "denied".into(), "missing".into()]).unwrap_err();
    assert!(err.contains("1 of 3") && err.contains("permission"), "{err}");
    let c = Client::fake("https://destroy.example.test", "a", &[], |_| Ok(vec![
        json!(["Email/set", {"destroyed": ["unrequested"]}, "d"])
    ]));
    assert!(c.destroy(&["requested".into()]).is_err());
    assert_eq!(c.destroy(&[]), Ok(0));
    let c = Client::fake("https://destroy.example.test", "a", &[], |_| Ok(vec![]));
    assert!(c.destroy(&["requested".into()]).is_err());
}

#[test]
fn discard_draft_that_was_already_deleted_succeeds() {
    let c = Client::fake("https://draft.example.test", "a", &[], |calls| {
        assert_eq!(calls[0][1]["destroy"], json!(["draft"]));
        Ok(vec![json!(["Email/set", {"notDestroyed": {"draft": {"type": "notFound"}}}, "d"])])
    });
    assert_eq!(c.destroy(&["draft".into()]), Ok(1));
}

#[test]
fn empty_trash_uses_only_the_snapshot_and_rechecks_after_a_state_mismatch() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let queries = AtomicUsize::new(0);
    let reads = AtomicUsize::new(0);
    let c = Client::fake("https://trash.example.test", "a", &[], move |calls| {
        let args = &calls[0][1];
        let tag = &calls[0][2];
        Ok(vec![match calls[0][0].as_str().unwrap() {
            "Email/query" => {
                assert_eq!(queries.fetch_add(1, Ordering::Relaxed), 0, "no query after confirmation");
                json!(["Email/query", {"ids": ["moved", "left", "gone"]}, tag])
            }
            "Mailbox/get" => json!(["Mailbox/get", {"list": [{"id": "t", "role": "trash"}]}, tag]),
            "Email/get" => {
                assert!(args["ids"].as_array().unwrap().iter().all(|id| ["moved", "left", "gone"].iter().any(|item| id == *item)));
                let first = reads.fetch_add(1, Ordering::Relaxed) < 2;
                json!(["Email/get", {"state": if first { "s1" } else { "s2" }, "list": [
                    {"id": "moved", "mailboxIds": { if first { "t" } else { "inbox" }: true }},
                    {"id": "left", "mailboxIds": {"t": true}}
                ]}, tag])
            }
            "Email/set" if args["ifInState"] == "s1" => {
                assert_eq!(args["destroy"], json!(["moved", "left"]));
                json!(["error", {"type": "stateMismatch"}, tag])
            }
            "Email/set" => {
                assert_eq!(args["ifInState"], "s2");
                assert_eq!(args["destroy"], json!(["left"]));
                json!(["Email/set", {"destroyed": ["left"]}, tag])
            }
            other => panic!("Unexpected method {other}"),
        }])
    });
    let snapshot = c.empty_mailbox_snapshot("t").unwrap();
    let failures = c.destroy_confirmed(&snapshot);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].0, "moved");
}
// Helpers and constants
// ----------------------------------------------------------------------

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub blob_id: String,
    pub name: String,
    pub mime: String,
    pub size: usize,
}

#[derive(Default, Clone)]
pub struct Outgoing {
    /// The CID semantics used to build this draft, including recovered drafts.
    pub rich_compose: Option<bool>,
    /// Related parts that also have an explicit attachment row in this draft.
    pub forward_cid_attachments: Vec<String>,
    pub(crate) body_origins: Vec<crate::rte::model::OriginSpan>,
    /// The recovery entry that identifies this edit across retries and restarts.
    pub operation_scope: Option<String>,
    /// The mail account holding this draft and its attachment blobs, if scoped.
    pub mail_account: Option<String>,
    pub from: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
    /// Inline images referenced from the HTML part as `cid:` (content id, blob).
    pub inline: Vec<(String, Attachment)>,
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    pub answering: Option<String>,
    pub forwarding: bool,
    pub replaces_draft: Option<String>,
    pub hold_seconds: u64,
    /// Scheduled send: release time (Unix ms). The hold is worked out right before the request.
    pub send_at: Option<i64>,
    pub(crate) scheduled_filing: Option<crate::schedule::Filing>,
    pub read_receipt: bool,
    /// Delivery notification (DSN, Bulwark `requestDsn`): NOTIFY on each recipient, only sent when the server offers DSN.
    pub request_dsn: bool,
    /// Importance (G-077): 1 high, -1 low, 0 normal (no header at all, as Bulwark).
    pub priority: i8,
    pub classification: Option<crate::classification::Label>,
    /// Extra keywords (tags) to set on the message.
    pub keywords: Vec<String>,
    pub(crate) assistant_origins: Vec<crate::assistant::tools::mail::MessageId>,
    /// Bulwark's From override ("Edit sender…", or the catch-all reply rewrite): the header
    /// From as (name, email), sent through the identity `from`. Also asked for as MAIL FROM.
    pub from_override: Option<(String, String)>,
    /// Bulwark's sub-address (`user+tag@domain` of the identity): the header From only, sent
    /// through the identity; the server derives MAIL FROM from the identity as usual.
    pub sub_address: Option<String>,
    /// The chosen identity's id: two identities may share one address ("Alice Test" and "Alice
    /// Sales"), and the address alone would always pick the first.
    pub identity_id: Option<String>,
    /// The answered message's attachments could not be copied in (`Composer::missing`): why.
    /// Kept with a saved draft only (`MISSING_HEADER`), never in what is sent.
    pub missing_attachments: Option<String>,
    /// Names and sizes of unavailable parts in a saved draft. Foreign blob IDs and local
    /// diagnostics stay local. A sent message never carries this metadata.
    pub missing_files: Vec<(String, usize)>,
    /// Signature lines in a saved draft, carried only in the draft header.
    pub draft_signature: Option<(usize, usize)>,
    /// The assistant's reviewed message: its blob ids are the ones the user approved, so
    /// `build_email` never swaps an inline image for a saved draft's part.
    pub(crate) reviewed_blobs: bool,
    /// `replaces_draft` is a draft an assistant revision replaces, not this composer's own
    /// draft: crash recovery does not adopt it (`recovery::Entry::from_outgoing`).
    pub(crate) assistant_revision: bool,
}

/// One MIME part per CID, even if multiple body images refer to it.
pub(crate) fn unique_inline(parts: impl Iterator<Item = (String, Attachment)>) -> Vec<(String, Attachment)> {
    let mut seen = std::collections::HashSet::new();
    parts.filter(|(cid, _)| seen.insert(cid.clone())).collect()
}

/// The private header a saved draft keeps its missing-attachments mark in (`save_draft`; read
/// back by `compose::missing_mark`). Only drafts get it: a send builds its message afresh.
pub const MISSING_HEADER: &str = "X-Mdmail-Missing-Attachments";
pub(crate) const SIGNATURE_HEADER: &str = "X-Mdmail-Draft-Signature";
pub(crate) const RICH_DRAFT_HEADER: &str = "X-Mdmail-Rich-Draft";

pub(crate) fn rich_draft_attachments(message: &Value) -> Option<Vec<String>> {
    let header = message[format!("header:{RICH_DRAFT_HEADER}:asText")].as_str().map(str::to_owned)
        .or_else(|| crate::reader::header(message["headers"].as_array()?, RICH_DRAFT_HEADER))?;
    let encoded: String = header.trim().strip_prefix("v1:")?.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The Email/set create object for a message (a draft or a message to send).
pub(crate) fn build_email_object(o: &Outgoing, ident: &Value, mailbox: &str, draft: bool, username: &str) -> R<Value> {
    let addrs = |s: &str| -> Vec<Value> { parse_addresses(s) };
    let mut kw = json!({"$seen": true});
    if draft { kw["$draft"] = json!(true); }
    for k in o.keywords.iter().filter(|k| valid_keyword(k)) { kw[k.to_lowercase().as_str()] = json!(true); }
    let from = header_from(o, ident, username);
    let mut email = json!({
        "mailboxIds": { mailbox: true },
        "keywords": kw,
        "from": [from.clone()],
        "to": addrs(&o.to), "subject": o.subject,
    });
    if !o.cc.trim().is_empty() { email["cc"] = json!(addrs(&o.cc)); }
    if !o.bcc.trim().is_empty() { email["bcc"] = json!(addrs(&o.bcc)); }
    if let Some(rt) = ident["replyTo"].as_array().filter(|a| !a.is_empty()) { email["replyTo"] = json!(rt); }
    if !o.in_reply_to.is_empty() { email["inReplyTo"] = json!(o.in_reply_to); }
    if !o.references.is_empty() { email["references"] = json!(o.references); }
    if draft {
        if o.rich_compose == Some(true) {
            let bytes = serde_json::to_vec(&o.forward_cid_attachments).map_err(|err| err.to_string())?;
            let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
            let chunks = encoded.as_bytes().chunks(60).map(|chunk| std::str::from_utf8(chunk).unwrap()).collect::<Vec<_>>();
            email[format!("header:{RICH_DRAFT_HEADER}:asText")] = json!(format!("v1:{}", chunks.join(" ")));
        }
        if let Some((start, end)) = o.draft_signature {
            email[format!("header:{SIGNATURE_HEADER}:asText")] = json!(format!("{start}-{end}"));
        }
        if let Some(value) = crate::rte::origin::draft_header(&o.text, &o.body_origins) {
            email[format!("header:{}:asText", crate::rte::origin::DRAFT_HEADER)] = json!(value);
        }
    }
    if o.read_receipt { email["header:Disposition-Notification-To:asAddresses"] = json!([{"email": from["email"]}]); }
    // both headers, as Bulwark: Outlook reads Importance (RFC 4021), most others X-Priority
    match o.priority { 1.. => { email["header:X-Priority:asText"] = json!("1 (Highest)"); email["header:Importance:asText"] = json!("high"); } ..=-1 => { email["header:X-Priority:asText"] = json!("5 (Lowest)"); email["header:Importance:asText"] = json!("low"); } 0 => {} }
    if let Some(label) = o.classification { label.write(&mut email); }
    let mut values = json!({"t": {"value": o.text}});
    let text_part = json!({"partId": "t", "type": "text/plain"});
    let body = if let Some(html) = &o.html {
        values["h"] = json!({"value": html});
        let html_part = json!({"partId": "h", "type": "text/html"});
        let refs = {
            let _mode = o.rich_compose.map(crate::compose::RichEditorScope::for_mode);
            crate::rte::html::cid_references(html)
        };
        let used: Vec<&(String, Attachment)> = o.inline.iter().filter(|(cid, _)| refs.contains(cid)).collect();
        let html_part = if used.is_empty() { html_part } else {
            let mut parts = vec![html_part];
            for (cid, a) in used {
                parts.push(json!({"blobId": a.blob_id, "type": a.mime, "name": a.name, "disposition": "inline", "cid": cid}));
            }
            json!({"type": "multipart/related", "subParts": parts})
        };
        json!({"type": "multipart/alternative", "subParts": [text_part, html_part]})
    } else { text_part };
    email["bodyValues"] = values;
    if o.attachments.is_empty() {
        email["bodyStructure"] = body;
    } else {
        let mut parts = vec![body];
        for a in &o.attachments {
            parts.push(json!({"blobId": a.blob_id, "type": a.mime, "name": a.name, "disposition": "attachment"}));
        }
        email["bodyStructure"] = json!({"type": "multipart/mixed", "subParts": parts});
    }
    Ok(email)
}

/// The header From of a message: the override when there is one, else the identity
/// (a wildcard identity names no address: the login stands in, as in Bulwark).
pub fn header_from(o: &Outgoing, ident: &Value, username: &str) -> Value {
    if let Some((name, email)) = o.from_override.as_ref().filter(|f| f.1.trim().contains('@')) {
        let name = name.trim();
        return if name.is_empty() { json!({"email": email.trim()}) } else { json!({"name": name, "email": email.trim()}) };
    }
    let e = ident["email"].as_str().unwrap_or("");
    let email = if e.contains('*') || !e.contains('@') { username } else { o.sub_address.as_deref().map(str::trim).filter(|a| a.contains('@')).unwrap_or(e) };
    match ident["name"].as_str().filter(|n| !n.trim().is_empty()) {
        Some(n) => json!({"name": n, "email": email}),
        None => json!({"email": email}),
    }
}

/// Whether identity address `pattern` is a wildcard covering `addr` (`*@example.com`).
pub fn wildcard_covers(pattern: &str, addr: &str) -> bool {
    let (p, a) = (pattern.trim().to_lowercase(), addr.trim().to_lowercase());
    match (p.split_once('@'), a.split_once('@')) {
        (Some(("*", pd)), Some((al, ad))) => !al.is_empty() && pd == ad,
        _ => false,
    }
}

/// Bulwark's identity choice for a send: the override's own identity, the composer's
/// (by address or id), one covering the override as a wildcard, else the first; with an
/// override nothing matches, none (the override must not go out under an unrelated identity).
pub fn choose_identity<'a>(ids: &'a [Value], from: &str, from_override: Option<&str>) -> Option<&'a Value> {
    let eq = |i: &&Value, a: &str| { let a = a.trim(); !a.is_empty() && i["email"].as_str().is_some_and(|e| e.trim().eq_ignore_ascii_case(a)) };
    from_override.and_then(|o| ids.iter().find(|i| eq(i, o)))
        .or_else(|| ids.iter().find(|i| eq(i, from)))
        .or_else(|| ids.iter().find(|i| i["id"].as_str() == Some(from)))
        .or_else(|| from_override.and_then(|o| ids.iter().find(|i| i["email"].as_str().is_some_and(|e| wildcard_covers(e, o)))))
        .or_else(|| if from_override.is_some_and(|o| o.contains('@')) { None } else { ids.first() })
}

/// `choose_identity`, but the identity the user chose by its id (`identity_id`) first, while it
/// still has the address being sent from and no typed sender asks for another: of two
/// identities on one address, the chosen one, not the first.
pub fn choose_identity_by<'a>(ids: &'a [Value], identity_id: Option<&str>, from: &str, from_override: Option<&str>) -> Option<&'a Value> {
    let same = |i: &&Value| i["email"].as_str().is_some_and(|e| e.trim().eq_ignore_ascii_case(from.trim()));
    identity_id.filter(|id| !id.is_empty() && from_override.is_none())
        .and_then(|id| ids.iter().find(|i| i["id"].as_str() == Some(id)).filter(same))
        .or_else(|| choose_identity(ids, from, from_override))
}

/// The submission envelope (RFC 8621 §7): only when MAIL FROM differs from the identity's
/// address or carries HOLDFOR; otherwise the server derives it.
pub fn submission_envelope(mail_from: &str, identity_mail_from: &str, hold: Option<u64>, rcpts: &[String]) -> Option<Value> {
    if hold.is_none() && mail_from.eq_ignore_ascii_case(identity_mail_from) { return None; }
    let mut from = json!({"email": mail_from});
    if let Some(h) = hold { from["parameters"] = json!({"HOLDFOR": h.to_string()}); }
    Some(json!({"mailFrom": from, "rcptTo": rcpts.iter().map(|r| json!({"email": r})).collect::<Vec<_>>()}))
}

/// The envelope of a send: as [`submission_envelope`], and always when the identity adds
/// recipients of its own (`extra`, its Bcc), which then go to RCPT TO only.
pub fn send_envelope(mail_from: &str, identity_mail_from: &str, hold: Option<u64>, rcpts: &[String], extra: &[String]) -> Option<Value> {
    if extra.is_empty() { return submission_envelope(mail_from, identity_mail_from, hold, rcpts); }
    let all: Vec<String> = rcpts.iter().chain(extra).cloned().collect();
    // "" never equals a MAIL FROM, so the envelope is always made
    submission_envelope(mail_from, "", hold, &all)
}

/// The envelope with a delivery notification asked for (Bulwark `submissionEnvelopeParameters`,
/// RFC 3461): MAIL FROM gets RET=HDRS and every RCPT TO NOTIFY=SUCCESS,FAILURE,DELAY. An envelope
/// is made when there is none yet. Without `dsn` the envelope is returned as it is.
pub fn with_dsn(env: Option<Value>, mail_from: &str, rcpts: &[String], extra: &[String], dsn: bool) -> Option<Value> {
    if !dsn { return env; }
    let mut env = env.unwrap_or_else(|| json!({
        "mailFrom": {"email": mail_from},
        "rcptTo": rcpts.iter().chain(extra).map(|r| json!({"email": r})).collect::<Vec<_>>(),
    }));
    if !env["mailFrom"]["parameters"].is_object() { env["mailFrom"]["parameters"] = json!({}); }
    env["mailFrom"]["parameters"]["RET"] = json!("HDRS");
    for r in env["rcptTo"].as_array_mut().into_iter().flatten() {
        if !r["parameters"].is_object() { r["parameters"] = json!({}); }
        r["parameters"]["NOTIFY"] = json!("SUCCESS,FAILURE,DELAY");
    }
    Some(env)
}

/// Whether a submission extension (RFC 8621 §1.3 `submissionExtensions`, an object of names or a
/// list) is offered, as Bulwark `hasSubmissionExtension`: names compare without case, and a
/// `false` or null value is not an offer.
pub fn submission_extension_offered(extensions: &Value, name: &str) -> bool {
    match extensions {
        Value::Array(a) => a.iter().any(|v| v.as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))),
        Value::Object(o) => o.iter().any(|(k, v)| k.eq_ignore_ascii_case(name) && !v.is_null() && *v != json!(false)),
        _ => false,
    }
}

/// A submission refused for its MAIL FROM (forbiddenMailFrom, or Stalwart's forbiddenFrom).
pub fn mail_from_refused(err: &Value) -> bool {
    matches!(err["type"].as_str(), Some("forbiddenMailFrom" | "forbiddenFrom"))
}

/// "Name <a@b>, c@d" -> [{name, email}]
pub fn parse_addresses(s: &str) -> Vec<Value> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut angle = false;
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        match ch {
            // a quoted-pair inside a display name (`"Doo, \"J\"" <j@d.o>`)
            '\\' if quoted => { cur.push(ch); if let Some(n) = chars.next() { cur.push(n); } }
            '"' => { quoted = !quoted; cur.push(ch); }
            '<' => { angle = true; cur.push(ch); }
            '>' => { angle = false; cur.push(ch); }
            ',' | ';' if !quoted && !angle => { out.push(std::mem::take(&mut cur)); }
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out.into_iter().filter_map(|p| {
        let p = p.trim();
        if p.is_empty() { return None; }
        if let (Some(a), Some(b)) = (p.rfind('<'), p.rfind('>')) {
            let email = p[a + 1..b].trim();
            let raw = p[..a].trim();
            let name = match raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                Some(q) => { let mut o = String::new(); let mut it = q.chars(); while let Some(c) = it.next() { o.push(if c == '\\' { it.next().unwrap_or(c) } else { c }); } o }
                None => raw.to_string(),
            };
            let name = name.trim();
            if email.contains('@') {
                return Some(if name.is_empty() { json!({"email": email}) } else { json!({"name": name, "email": email}) });
            }
        }
        p.contains('@').then(|| json!({"email": p.trim_matches(['<', '>'])}))
    }).collect()
}

enum CreateReply {
    Created(String, Option<String>),
    StateMismatch,
    Unknown,
}

enum SubmissionRecord {
    Absent,
    Accepted(String),
    Canceled,
}

pub(crate) fn definite_write_refusal(error: &Value) -> bool {
    matches!(error["type"].as_str(), Some("stateMismatch" | "invalidArguments" | "invalidProperties"
        | "unknownMethod" | "accountNotFound" | "accountNotSupportedByMethod" | "accountReadOnly"
        | "forbidden" | "forbiddenToSend" | "invalidEmail" | "tooManyRecipients" | "noRecipients"
        | "notFound" | "blobNotFound" | "overQuota" | "tooLarge" | "requestTooLarge" | "unknownCapability"
        | "invalidRecipients" | "rateLimit" | "forbiddenFrom" | "forbiddenMailFrom"
        | "tooManyKeywords" | "tooManyMailboxes" | "singleton" | "alreadyExists" | "willDestroy" | "invalidPatch"))
}

/// A 429 or 503 answer without method responses: its message, and `status` set when the server
/// said it did nothing (rate limited, over a limit, unavailable).
fn busy_problem(s: u16, value: &Value, status: &mut Option<u16>) -> String {
    let problem = value["type"].as_str().and_then(|ty| ty.strip_prefix("urn:ietf:params:jmap:error:"));
    if s == 429 || matches!(problem, Some("limit" | "rateLimit" | "serverUnavailable")) {
        *status = Some(s);
    }
    if s == 429 { "The server is rate limiting requests; try again shortly.".into() } else { problem_message(s, value) }
}

/// The message for a JMAP `forbidden` method error.
pub const NO_PERMISSION: &str = "You do not have permission to do that.";

pub fn method_error(err: &Value) -> String {
    let t = err["type"].as_str().unwrap_or("error");
    let d = err["description"].as_str().unwrap_or("");
    match t {
        "unknownMethod" | "unknownCapability" => format!("The server does not support this ({t})."),
        "forbidden" => NO_PERMISSION.into(),
        "accountReadOnly" => "This account is read-only.".into(),
        "accountNotFound" | "accountNotSupportedByMethod" => "This account does not support that.".into(),
        "requestTooLarge" => "Too many items in one request.".into(),
        "cannotCalculateChanges" => "The list changed too much; reload.".into(),
        "tooManyChanges" => "Too many changes at once; reload.".into(),
        "stateMismatch" => "Someone else changed this at the same time; try again.".into(),
        "anchorNotFound" => "The list changed; reload.".into(),
        "serverUnavailable" | "serverFail" | "serverPartialFail" => format!("The server had a problem ({t}){}; try again.", if d.is_empty() { String::new() } else { format!(": {d}") }),
        "unsupportedSort" | "unsupportedFilter" => format!("The server can't sort or search like that{}.", if d.is_empty() { String::new() } else { format!(": {d}") }),
        _ => if d.is_empty() { format!("Server error: {t}") } else { format!("{t}: {d}") },
    }
}

fn rejected_hold_limit(err: &Value) -> Option<u64> {
    if err["type"] != "forbiddenMailFrom" { return None; }
    let (_, limit) = err["description"].as_str()?.split_once("Requested hold time exceeds maximum of ")?;
    limit.strip_suffix(" seconds.")?.parse().ok()
}

fn hold_limit_error(seconds: u64) -> String {
    format!("The selected time is later than the server allows ({seconds} seconds ahead).")
}

pub fn set_error(err: &Value) -> String {
    if let Some(limit) = rejected_hold_limit(err) { return hold_limit_error(limit); }
    let t = err["type"].as_str().unwrap_or("error");
    let d = err["description"].as_str().unwrap_or("");
    let props = err["properties"].as_array().map(|a| a.iter().filter_map(|p| p.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let with = |s: &str| format!("{s}{}.", if d.is_empty() { String::new() } else { format!(": {d}") });
    match t {
        "overQuota" => "Your mailbox is full.".into(),
        "tooLarge" => "The message is too large.".into(),
        "rateLimit" => "Too many messages sent recently; try again later.".into(),
        "forbiddenFrom" => "You may not send from that address.".into(),
        "forbiddenMailFrom" => "The server refused the sender address.".into(),
        "forbiddenToSend" => "This account may not send mail.".into(),
        "invalidEmail" => with("The message is invalid"),
        "tooManyRecipients" => "Too many recipients.".into(),
        "noRecipients" => "Add at least one recipient.".into(),
        "invalidRecipients" => with("Some recipients are invalid"),
        "cannotUnsend" => "The message has already been sent.".into(),
        "mailboxHasChild" => "Delete or move its subfolders first.".into(),
        "mailboxHasEmail" => "The folder is not empty.".into(),
        "tooManyKeywords" => "The message has too many tags.".into(),
        "tooManyMailboxes" => "The message is in too many folders.".into(),
        "blobNotFound" => "An attachment is no longer on the server; attach it again.".into(),
        "notFound" => "It no longer exists.".into(),
        "forbidden" => "You do not have permission to do that.".into(),
        "singleton" => "This object can't be created or deleted.".into(),
        "alreadyExists" => "That already exists.".into(),
        "willDestroy" => "It is being deleted.".into(),
        "invalidPatch" => with("The change is invalid"),
        "invalidProperties" => format!("Invalid {props}{}", if d.is_empty() { String::new() } else { format!(": {d}") }),
        _ => if d.is_empty() { t.to_string() } else { format!("{t}: {d}") },
    }
}

thread_local! {
    static SEND_WARNING: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The warning the last send on this thread left (some recipients refused), taken once.
pub(crate) fn take_send_warning() -> Option<String> { SEND_WARNING.with(|w| w.borrow_mut().take()) }

thread_local! {
    static SENT_EMAIL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The sent copy (its Email id) the last send on this thread made, taken once: "File in folder"
/// files it with the message it answers.
pub(crate) fn take_sent_email() -> Option<String> { SENT_EMAIL.with(|w| w.borrow_mut().take()) }

/// Settings > Reading > "Mark as read after replying or forwarding" (Bulwark 1.22.2
/// `markReadOnReply`, on by default).
pub(crate) const MARK_READ_ON_REPLY: &str = "markReadOnReply";

pub(crate) fn mark_read_on_reply() -> bool { crate::settings::bool_pref(MARK_READ_ON_REPLY, true) }

fn earlier_unread(mail: &[Value], parent: &str, boxes: Option<&[Value]>) -> Vec<String> {
    let received = |m: &Value| chrono::DateTime::parse_from_rfc3339(m["receivedAt"].as_str()?).ok();
    let Some(original) = mail.iter().find(|m| m["id"] == parent) else { return vec![] };
    let Some(thread) = original["threadId"].as_str().filter(|s| !s.is_empty()) else { return vec![] };
    let Some(end) = received(original) else { return vec![] };
    mail.iter().filter_map(|m| {
        let id = m["id"].as_str()?;
        let flags = m["keywords"].as_object()?;
        if id.is_empty() || id == parent || m["threadId"] != thread || received(m)? >= end
            || flags.contains_key("$draft") || flags.contains_key("$seen") { return None; }
        if let Some(boxes) = boxes {
            let folders = m["mailboxIds"].as_object()?;
            if folders.is_empty() || !folders.iter().all(|(id, present)| present == true && boxes.iter()
                .any(|b| b["id"] == id.as_str() && b["myRights"]["maySetSeen"] == true)) { return None; }
        }
        Some(id.to_owned())
    }).collect()
}

impl Client {
    /// Keep the mailbox membership for unread counts, even for thread
    /// members outside the loaded list. Never reflect a refused write.
    pub(crate) fn read_earlier(&self, parent: &str, boxes: Option<&[Value]>) -> R<Vec<Value>> {
        let mail = self.thread_emails(parent)?;
        let mut accepted: std::collections::HashSet<_> = earlier_unread(&mail, parent, boxes).into_iter().collect();
        let updates: Vec<_> = accepted.iter().map(|id| (id.clone(), json!({"keywords/$seen":true}))).collect();
        for (id, _) in self.email_set_report(&updates, &[]) { accepted.remove(&id); }
        Ok(mail.into_iter().filter(|m| m["id"].as_str().is_some_and(|id| accepted.remove(id))).collect())
    }
}

/// The patch a sent reply or forward makes on the message it answers: `$answered` or
/// `$forwarded`, and `$seen` with `read` (Bulwark markEmailKeyword: one Email/set).
pub(crate) fn answered_patch(forwarding: bool, read: bool) -> Value {
    let kw = if forwarding { "$forwarded" } else { "$answered" };
    let mut patch = json!({ format!("keywords/{kw}"): true });
    if read { patch["keywords/$seen"] = json!(true); }
    patch
}

/// Refused recipients in a `deliveryStatus` map, and whether every recipient was refused.
fn refused_in(status: &Value) -> Option<(Vec<(String, String)>, bool)> {
    let map = status.as_object().filter(|m| !m.is_empty())?;
    let mut refused: Vec<(String, String)> = map.iter().filter(|(_, d)| d["delivered"] == "no")
        .map(|(a, d)| (a.clone(), d["smtpReply"].as_str().unwrap_or("").trim().to_string())).collect();
    if refused.is_empty() { return None; }
    refused.sort();
    let all = refused.len() == map.len();
    Some((refused, all))
}

fn refused_list(list: &[(String, String)]) -> String {
    list.iter().map(|(a, reply)| if reply.is_empty() { a.clone() } else { format!("{a} ({reply})") })
        .collect::<Vec<_>>().join(", ")
}

pub(crate) fn created_id(resp: &Value, key: &str) -> R<String> {
    if let Some(id) = resp["created"][key]["id"].as_str() { return Ok(id.to_string()); }
    match resp["notCreated"].get(key) {
        Some(err) => Err(set_error(err)),
        None => Err("The server did not create it.".into()),
    }
}

// ----------------------------------------------------------------------
// Sync: /changes, /queryChanges and push (RFC 8620 §5.2, §5.6, §7)
// ----------------------------------------------------------------------

/// The message list order (Email/query and Email/queryChanges must use the same sort).
pub fn list_sort() -> Value { json!([{"property": "receivedAt", "isAscending": false}]) }

pub(crate) fn validate_email_ids(ids: &[Value], rows: &[Value]) -> R<()> {
    let bad = "The server returned missing, unexpected, or duplicate message IDs.";
    let mut expected = HashSet::new();
    for id in ids {
        if !expected.insert(id.as_str().filter(|id| !id.is_empty()).ok_or(bad)?) { return Err(bad.into()); }
    }
    for row in rows {
        if !expected.remove(row["id"].as_str().ok_or(bad)?) { return Err(bad.into()); }
    }
    if !expected.is_empty() { return Err(bad.into()); }
    Ok(())
}

fn read_state_at(replies: &[Value], call_id: &str) -> R<String> {
    replies.iter().find(|r| r[0] == "Email/get" && r[2] == call_id)
        .and_then(|r| r[1]["state"].as_str()).map(str::to_owned)
        .ok_or_else(|| "The server did not return the message state.".into())
}

pub(crate) const LIST_PAGE_STALLED: &str = "The anchored mail page did not advance.";

fn list_page_ids<'a>(query: &'a Value, position: usize, limit: usize, anchor: Option<&str>) -> R<&'a [Value]> {
    if anchor.is_some() && limit > 0 && query["ids"].as_array().is_some_and(Vec::is_empty)
        && query["total"].as_u64().is_some_and(|total| query["position"].as_u64().unwrap_or(position as u64) < total)
    {
        return Err(LIST_PAGE_STALLED.into());
    }
    list_query_ids(query, anchor.is_none().then_some(position), limit)
}

pub(crate) fn list_query_ids(query: &Value, position: Option<usize>, limit: usize) -> R<&[Value]> {
    let bad = "The server returned an incomplete list page.";
    let ids = query["ids"].as_array().ok_or(bad)?;
    let total = query["total"].as_u64().ok_or(bad)? as usize;
    let position = query["position"].as_u64().map(|n| n as usize).or(position);
    if let Some(pos) = position {
        let remaining = total.saturating_sub(pos);
        if ids.len() > remaining.min(limit) || (ids.is_empty() && remaining > 0 && limit > 0) { return Err(bad.into()); }
    } else if ids.len() > total.min(limit) { return Err(bad.into()); }
    Ok(ids)
}

/// A `Foo/changes` response (RFC 8620 §5.2).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Changes {
    pub old_state: String,
    pub new_state: String,
    pub has_more: bool,
    pub created: Vec<String>,
    pub updated: Vec<String>,
    pub destroyed: Vec<String>,
    /// Mailbox/changes: only these properties changed (RFC 8621 §2.2), e.g. the counts.
    pub updated_properties: Option<Vec<String>>,
}

/// Read a `[name, args, id]` /changes response; `None` for a method error
/// (cannotCalculateChanges and the like) or a Stalwart state that went backwards.
pub fn parse_changes(resp: &Value, since: &str, stalwart: bool) -> Option<Changes> {
    if !resp[0].as_str().is_some_and(|m| m.ends_with("/changes")) { return None; }
    let r = &resp[1];
    let new_state = r["newState"].as_str()?.to_string();
    if stalwart && went_back(since, &new_state) { return None; }
    let ids = |k: &str| r[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    Some(Changes {
        old_state: r["oldState"].as_str().unwrap_or(since).to_string(),
        new_state,
        has_more: r["hasMoreChanges"] == true,
        created: ids("created"),
        updated: ids("updated"),
        destroyed: ids("destroyed"),
        updated_properties: r["updatedProperties"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()),
    })
}

const STALWART_BASE32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz792013";

/// The change id inside a Stalwart state string (`s` + base32(LEB128(id))), or `None` for an
/// initial / intermediate state or another server's format (Bulwark lib/jmap/stalwart-state.ts,
/// Stalwart jmap-proto types/state.rs).
pub fn stalwart_change_id(state: &str) -> Option<u64> {
    let body = state.strip_prefix('s')?;
    if body.is_empty() { return None; }
    let (mut buf, mut bits, mut bytes) = (0u32, 0u32, vec![]);
    for ch in body.bytes() {
        let v = STALWART_BASE32.iter().position(|c| *c == ch)? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push(((buf >> bits) & 0xff) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    let mut id: u64 = 0;
    for (i, b) in bytes.iter().enumerate().take(10) {
        id |= ((b & 0x7f) as u64).checked_shl(7 * i as u32).unwrap_or(0);
        if b & 0x80 == 0 { return (stalwart_state(id) == state).then_some(id); }
    }
    None
}

/// The Stalwart state string of a change id (the inverse of [`stalwart_change_id`]).
pub fn stalwart_state(mut id: u64) -> String {
    let mut bytes = vec![];
    loop {
        let b = (id & 0x7f) as u8;
        id >>= 7;
        if id == 0 { bytes.push(b); break; }
        bytes.push(b | 0x80);
    }
    let (mut out, mut buf, mut bits) = (String::from("s"), 0u32, 0u32);
    for b in bytes {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(STALWART_BASE32[((buf >> bits) & 31) as usize] as char);
        }
        buf &= (1 << bits) - 1;
    }
    if bits > 0 { out.push(STALWART_BASE32[((buf << (5 - bits)) & 31) as usize] as char); }
    out
}

/// An HTTP Date header ("Wed, 02 Dec 2026 12:00:00 GMT") as unix seconds.
pub fn http_date(v: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc2822(v.trim()).ok().map(|d| d.timestamp())
}

/// Stalwart change ids only grow: a new state below the old one means its counters went back
/// (a restore), and it would then answer with an empty delta. Re-fetch in full instead.
pub fn went_back(since: &str, new: &str) -> bool {
    matches!((stalwart_change_id(since), stalwart_change_id(new)), (Some(a), Some(b)) if b < a)
}

/// A cancel that went through whose message could not be moved back to Drafts: the canceled
/// record stays so the move can be tried again ([`Client::restore_canceled_submission`]).
pub const DRAFTS_RESTORE_FAILED: &str = "Drafts restore failed. The server kept the message.";

/// [`Client::restore_canceled_submission`]'s answers that settle it: trying again changes nothing.
pub const CANCELED_SEND_GONE: &str = "The canceled send is no longer on the server. Look for the message in Sent.";
pub const ALREADY_SENT: &str = "The message has already been sent.";
pub const SEND_NOT_CANCELLED: &str = "This send is not cancelled.";

/// Whether a failed move back to Drafts is settled (the server said so) rather than worth a Retry.
pub fn restore_retry_settled(error: &str) -> bool {
    [CANCELED_SEND_GONE, ALREADY_SENT, SEND_NOT_CANCELLED].contains(&error)
}

/// A reschedule whose new submission may or may not exist: nothing more was changed.
pub const CANCEL_UNKNOWN: &str = "The server did not answer, and mdmail could not check whether the send was cancelled. Nothing else was changed. Refresh to check.";
pub const RESCHEDULE_UNKNOWN: &str = "The server did not answer, and mdmail could not check whether the message is still scheduled. Nothing else was changed. Refresh to check before you try again.";

/// How long a reschedule waits before it looks again for a create whose answer was lost.
#[cfg(not(test))]
const RECHECK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
#[cfg(test)]
const RECHECK_WAIT: std::time::Duration = std::time::Duration::ZERO;

/// How long a submit may still be on its way after it was sent: the request timeout.
const SUBMIT_IN_FLIGHT: std::time::Duration = std::time::Duration::from_secs(30);
/// How long an approved re-send waits at least before it looks again for the earlier send.
const RESEND_RECHECK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// An approved re-send of an unconfirmed send whose check for a late submission failed.
pub const SEND_RECHECK_FAILED: &str = "Could not check whether the earlier send went out, so no second copy was sent. Try again when the server can be reached.";

/// What an approved re-send's check found of the earlier send.
#[derive(Debug, PartialEq)]
enum LateSend {
    /// A held or sent submission of one of its copies.
    Submission(String),
    /// A copy that is no longer a draft (in Sent, or a copy to yourself).
    Delivered(String),
}

#[cfg(test)]
thread_local! {
    /// The waits `recheck_pause` would have slept, in tests.
    static RECHECK_PAUSES: std::cell::RefCell<Vec<std::time::Duration>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Sleeps `wait` before the second look (tests record it instead).
fn recheck_pause(wait: std::time::Duration) {
    #[cfg(test)]
    RECHECK_PAUSES.with(|pauses| pauses.borrow_mut().push(wait));
    #[cfg(not(test))]
    std::thread::sleep(wait);
}

/// How long to wait before looking again for a late submission: `wait`, or longer while a
/// submit sent at `dispatched` (Unix seconds) could still be on its way (`in_flight`).
fn recheck_delay(now: i64, dispatched: Option<i64>, wait: std::time::Duration, in_flight: std::time::Duration) -> std::time::Duration {
    let window = in_flight.as_secs() as i64;
    let left = dispatched.map_or(0, |at| (at + window - now).clamp(0, window));
    wait.max(std::time::Duration::from_secs(left as u64))
}

/// What became of one submission create in `reschedule_submission`.
#[derive(Debug, PartialEq)]
enum Resubmit {
    Made(String),
    /// The server said no (a SetError or a refused request): nothing was made.
    Refused(String),
    /// The state changed since the cancel (`ifInState`): nothing was made by this create.
    Mismatch,
    /// After a lost answer or a mismatch: a held or sent submission the server has, with its
    /// release time (Unix ms) when it gave one.
    Found(String, Option<i64>),
    /// No clear answer: it may have been made.
    Lost,
}

/// Reads the answer to a reschedule's `EmailSubmission/set` (create `n`, call tag `s`).
fn resubmit_reply(replies: Result<Option<Vec<Value>>, String>) -> Resubmit {
    let replies = match replies {
        Err(e) => return Resubmit::Refused(e),
        Ok(None) => return Resubmit::Lost,
        Ok(Some(replies)) => replies,
    };
    let Some(r) = replies.iter().find(|r| r[2] == "s") else { return Resubmit::Lost };
    if r[0] == "error" {
        if r[1]["type"] == "stateMismatch" { return Resubmit::Mismatch; }
        return if definite_write_refusal(&r[1]) { Resubmit::Refused(method_error(&r[1])) } else { Resubmit::Lost };
    }
    if r[0] != "EmailSubmission/set" { return Resubmit::Lost; }
    if let Some(id) = r[1]["created"]["n"]["id"].as_str() { return Resubmit::Made(id.into()); }
    // a SetError says it was not created
    match r[1]["notCreated"].get("n") {
        Some(err) => Resubmit::Refused(set_error(err)),
        None => Resubmit::Lost,
    }
}

/// A submission found after the fallback's re-create (for the old time `old`) lost its answer:
/// whether it is the reschedule's (for `new`) rather than the re-create's. Without a time it
/// counts as the reschedule's.
fn nearer_new_time(found: Option<i64>, new: i64, old: i64) -> bool {
    found.is_none_or(|at| (at - new).abs() <= (at - old).abs())
}

/// What `reschedule_submission` tries when the new submission cannot be created, in order.
#[derive(Debug, PartialEq)]
pub enum RescheduleFallback { Recreate(i64), RestoreDraft }

/// Fallback order (pure, for tests): put it back at its old time while that is still ahead
/// (a time already past would send it at once, which nobody asked for), else back to Drafts
/// so the message never stays in Sent looking sent.
pub fn reschedule_fallbacks(old_at: Option<i64>, now: i64) -> Vec<RescheduleFallback> {
    let mut v = vec![];
    if let Some(t) = old_at.filter(|t| *t > now + 1000) { v.push(RescheduleFallback::Recreate(t)); }
    v.push(RescheduleFallback::RestoreDraft);
    v
}

/// Apply a /changes result to a cached object list: drop `destroyed`, then merge each fetched
/// object into the one with its id (a partial fetch updates only its properties) or append it.
/// HOLDFOR seconds for a release at `at_ms` (Unix ms), checked against the server's
/// maxDelayedSend `max` (0: the server cannot hold messages).
pub fn scheduled_hold(at_ms: i64, now_ms: i64, max: u64) -> R<u64> {
    if max == 0 { return Err("Scheduled send is not supported for this account.".into()); }
    let secs = ((at_ms - now_ms) as f64 / 1000.0).ceil() as i64;
    if secs <= 0 { return Err("Choose a future date and time.".into()); }
    if secs as u64 > max { return Err("This time is later than the server allows.".into()); }
    Ok(secs as u64)
}

/// `maxDelayedSend` of a submission capability, or 0 unless FUTURERELEASE is listed in
/// `submissionExtensions` (as Bulwark's hasDelayedSend: a missing list means no extension).
fn delayed_send_limit(cap: &Value, stalwart: bool) -> u64 {
    let max = cap["maxDelayedSend"].as_u64().unwrap_or(0);
    let has = |k: &str| k.eq_ignore_ascii_case("FUTURERELEASE");
    let future = match &cap["submissionExtensions"] {
        Value::Object(o) => o.keys().any(|k| has(k)),
        Value::Array(a) => a.iter().any(|k| k.as_str().is_some_and(has)),
        _ => false,
    };
    if !future { return 0; }
    if stalwart && max == 30 * 86400 { 7 * 86400 } else { max }
}

/// Updated ids to fetch with the changed properties only (`partial`) and those to fetch whole:
/// an id missing from `have` always needs every property.
fn split_known(ids: &[&String], have: &[Value], partial: bool) -> (Vec<Value>, Vec<Value>) {
    let (known, missing): (Vec<&&String>, Vec<&&String>) = ids.iter().partition(|i| !partial || have.iter().any(|m| m["id"] == i.as_str()));
    (known.into_iter().map(|i| json!(i)).collect(), missing.into_iter().map(|i| json!(i)).collect())
}

pub fn apply_object_delta(have: &[Value], destroyed: &[String], fetched: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = have.iter().filter(|m| !destroyed.iter().any(|d| m["id"] == d.as_str())).cloned().collect();
    for f in fetched {
        match out.iter_mut().find(|m| m["id"] == f["id"]) {
            Some(m) => if let (Some(m), Some(f)) = (m.as_object_mut(), f.as_object()) {
                for (k, v) in f { m.insert(k.clone(), v.clone()); }
            },
            None => out.push(f.clone()),
        }
    }
    out
}

/// A page of a message list with what is needed to keep it current.
#[derive(Debug, Default, Clone)]
pub struct ListPage {
    pub emails: Vec<Value>,
    pub total: usize,
    pub threads: HashMap<String, usize>,
    pub query_state: Option<String>,
    pub email_state: Option<String>,
    pub thread_state: Option<String>,
    /// Email/query `canCalculateChanges` (RFC 8620 §5.5).
    pub can_calculate_changes: bool,
    pub mail_scope: Option<std::sync::Arc<crate::mail_scope::ResolvedScope>>,
}

/// What changed in a list (see [`Client::list_delta`]).
#[derive(Debug, Default, Clone)]
pub struct ListDelta {
    /// Email/queryChanges `removed` (may include ids that are re-added, RFC 8620 §5.6).
    pub removed: Vec<String>,
    /// Email/queryChanges `added`: (id, index in the new list), ascending.
    pub added: Vec<(String, usize)>,
    /// Fresh copies of the added and the updated messages.
    pub emails: HashMap<String, Value>,
    pub threads: HashMap<String, usize>,
    pub destroyed_threads: Vec<String>,
    pub total: Option<usize>,
    pub query_state: String,
    pub email_state: String,
    pub thread_state: String,
}

/// Apply a delta to the loaded part of a list (RFC 8620 §5.6: remove every `removed` id, then
/// insert the `added` ones by ascending index). Additions past the loaded rows are left to paging.
/// Messages updated in place (keywords) are replaced by their fresh copy.
pub fn apply_list_delta(emails: &mut Vec<Value>, total: &mut usize, threads: &mut HashMap<String, usize>, d: &ListDelta) {
    let had = emails.len();
    emails.retain(|m| !d.removed.iter().any(|r| m["id"] == r.as_str()));
    let mut added = d.added.clone();
    added.sort_by_key(|a| a.1);
    for (id, index) in added {
        let Some(m) = d.emails.get(&id) else { continue };
        // already present (a server may report an unmoved message as added)
        if let Some(pos) = emails.iter().position(|x| x["id"] == id.as_str()) { emails.remove(pos); }
        // what is loaded is a prefix of the new list: an index past it is left to paging
        if index <= emails.len() { emails.insert(index, m.clone()); }
    }
    for m in emails.iter_mut() {
        if let Some(f) = m["id"].as_str().and_then(|id| d.emails.get(id)) {
            let account = m["__account"].clone();
            *m = f.clone();
            if !account.is_null() { m["__account"] = account; }
        }
    }
    for t in &d.destroyed_threads { threads.remove(t); }
    threads.extend(d.threads.iter().map(|(k, v)| (k.clone(), *v)));
    *total = d.total.unwrap_or_else(|| (*total + emails.len()).saturating_sub(had));
}

pub fn thread_sizes(list: &[Value]) -> HashMap<String, usize> {
    list.iter().filter_map(|t| Some((t["id"].as_str()?.to_string(), t["emailIds"].as_array()?.len()))).collect()
}

/// An event of the push stream.
#[derive(Debug, Clone, PartialEq)]
pub enum PushEvent {
    /// The stream is connected.
    Open,
    /// A keep-alive (`event: ping`).
    Ping,
    /// A StateChange object (RFC 8620 §7.1).
    State(Value),
    /// Any other event (Stalwart's `calendarAlert`, ...).
    Other(String, Value),
}

// JMAP sends state tokens and alerts, not mail bodies. One MiB leaves ample
// room for many accounts, even when a peer never terminates a line or event.
const PUSH_LIMIT: usize = 1024 * 1024;

fn read_push_line(reader: &mut impl std::io::BufRead, line: &mut String) -> std::io::Result<bool> {
    use std::io::{BufRead, Read};
    line.clear();
    let n = reader.take(PUSH_LIMIT as u64 + 1).read_line(line)?;
    if n > PUSH_LIMIT {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Push line too large."));
    }
    if line.ends_with('\n') { line.pop(); }
    Ok(n != 0)
}

/// Line-by-line text/event-stream parser (WHATWG server-sent events; RFC 8620 §7.3).
#[derive(Default)]
pub struct SseParser { event: String, data: String, bytes: usize, oversized: bool }

impl SseParser {
    pub fn line(&mut self, line: &str) -> Option<PushEvent> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            self.bytes = 0;
            if std::mem::take(&mut self.oversized) { return None; }
            let (event, data) = (std::mem::take(&mut self.event), std::mem::take(&mut self.data));
            if event.is_empty() && data.is_empty() { return None; }
            let v: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
            return Some(match event.as_str() {
                "ping" => PushEvent::Ping,
                "state" => PushEvent::State(v),
                "" if v["@type"] == "StateChange" => PushEvent::State(v),
                _ => PushEvent::Other(if event.is_empty() { "message".into() } else { event }, v),
            });
        }
        self.bytes = self.bytes.saturating_add(line.len()).saturating_add(1);
        if self.bytes > PUSH_LIMIT {
            self.oversized = true;
            self.data.clear();
            self.event.clear();
            return None;
        }
        if line.starts_with(':') { return None; }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => { if !self.data.is_empty() { self.data.push('\n'); } self.data.push_str(value); }
            _ => {}
        }
        None
    }
}

/// The types (with their new state) a StateChange reports for one account.
pub fn changed_types(change: &Value, account: &str) -> HashMap<String, String> {
    change["changed"][account].as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default()
}

#[cfg(test)]
#[test]
fn answered_original_finds_the_one_non_draft_with_that_message_id() {
    let c = Client::fake("https://answered-original.example.test", "acc", &[], |calls| {
        assert_eq!(calls[0][1]["filter"]["header"], json!(["Message-ID", "m1@x"]));
        assert_eq!(calls[0][1]["accountId"], "acc");
        Ok(vec![json!(["Email/query", {"ids": ["o1", "d1"]}, "q"]),
            json!(["Email/get", {"list": [
                {"id": "o1", "messageId": ["m1@x"], "keywords": {"$seen": true}},
                {"id": "d1", "messageId": ["m1@x"], "keywords": {"$draft": true}}]}, "g"])])
    });
    assert_eq!(c.answered_original("<m1@x>").unwrap().as_deref(), Some("o1"));
    assert_eq!(c.answered_original("  ").unwrap(), None);
    let two = Client::fake("https://answered-original2.example.test", "acc", &[], |_| {
        Ok(vec![json!(["Email/query", {"ids": ["a", "b"]}, "q"]),
            json!(["Email/get", {"list": [{"id": "a", "messageId": ["m@x"]}, {"id": "b", "messageId": ["m@x"]}]}, "g"])])
    });
    assert_eq!(two.answered_original("m@x").unwrap(), None);
}

#[cfg(test)]
#[test]
fn list_query_and_changes_use_the_same_collapse_sort_and_filter() {
    for collapse in [false, true] {
        let filter = json!({"inMailbox": "inbox", "notKeyword": "$seen"});
        let filter_in = filter.clone();
        let c = Client::fake("https://example.test", "a", &[], move |args| {
            Ok(args.as_array().unwrap().iter().map(|call| {
                let method = call[0].as_str().unwrap();
                let args = &call[1];
                let response = match method {
                    "Email/query" | "Email/queryChanges" => {
                        assert_eq!(args["filter"], filter_in);
                        assert_eq!(args["sort"], list_sort());
                        assert_eq!(args["collapseThreads"].as_bool().unwrap_or(false), collapse);
                        if method == "Email/query" {
                            assert_eq!(args["anchor"], "last");
                            assert_eq!(args["anchorOffset"], 1);
                            assert!(args.get("position").is_none());
                            json!({"ids": [], "total": 0, "queryState": "q", "canCalculateChanges": true})
                        } else {
                            assert_eq!(args["sinceQueryState"], "q");
                            json!({"removed": [], "added": [], "total": 0, "newQueryState": "q"})
                        }
                    }
                    "Email/changes" | "Thread/changes" => json!({"oldState": args["sinceState"], "newState": args["sinceState"],
                        "created": [], "updated": [], "destroyed": [], "hasMoreChanges": false}),
                    _ => json!({"list": [], "state": "s"}),
                };
                json!([method, response, call[2]])
            }).collect())
        });
        let page = c.list_page(filter.clone(), 1, Some("last"), 50, collapse).unwrap();
        assert_eq!(page.query_state.as_deref(), Some("q"));
        assert!(c.list_delta(&filter, "q", "s", "s", collapse, &[]).unwrap().is_some());
    }
}

/// Percent-encode a URI template value (RFC 6570 level 1, as RFC 8620 §6.2 asks).
pub fn pct(s: &str) -> String {
    const ESCAPE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    percent_encoding::utf8_percent_encode(s, ESCAPE).to_string()
}

/// A keyword as RFC 8621 §4.1.1 allows it: 1-255 of %x21-7E without `( ) { ] % * " \`.
pub fn valid_keyword(k: &str) -> bool {
    !k.is_empty() && k.len() <= 255 && k.bytes().all(|b| (0x21..=0x7e).contains(&b) && !b"(){]%*\"\\".contains(&b))
}

/// The patch path of a keyword (RFC 8620 §5.3: a JSON Pointer, `~` and `/` escaped); keywords
/// are case-insensitive and sent lower-case.
pub fn mailbox_path(id: &str) -> String {
    format!("mailboxIds/{}", id.replace('~', "~0").replace('/', "~1"))
}

pub fn keyword_path(k: &str) -> String {
    format!("keywords/{}", k.to_lowercase().replace('~', "~0").replace('/', "~1"))
}

pub const MAILBOX_PROPERTIES: [&str; 11] = ["id", "name", "parentId", "role", "sortOrder", "totalEmails", "unreadEmails",
    "totalThreads", "unreadThreads", "myRights", "isSubscribed"];

const EMAIL_LIST_PROPERTIES: [&str; 16] = ["id", "threadId", "mailboxIds", "keywords", "size", "receivedAt", "sentAt", "attachments",
    "from", "to", "cc", "subject", "preview", "hasAttachment", "blobId", "header:Authentication-Results:all"];

pub fn email_list_properties() -> Value {
    list_properties(crate::settings::bool_pref("senderFavicons", false) && !crate::crashguard::safe_mode())
}

fn list_properties(logos: bool) -> Value {
    let mut props = EMAIL_LIST_PROPERTIES;
    // BIMI needs Received and Authentication-Results in their original relative order.
    if logos { props[15] = "headers"; }
    json!(props)
}

#[test]
fn list_only_requests_ordered_headers_with_web_logos_on() {
    for (logos, last) in [(false, "header:Authentication-Results:all"), (true, "headers")] {
        let props = list_properties(logos);
        let props = props.as_array().unwrap();
        assert_eq!(props.len(), EMAIL_LIST_PROPERTIES.len());
        assert_eq!(props.last().unwrap(), last);
    }
}

pub const SPAM_AI_TEXT: &str = "header:X-Spam-AI:asText";
pub const EMAIL_FULL_PROPERTIES: [&str; 27] = ["id", "threadId", "mailboxIds", "keywords", "size", "receivedAt", "sentAt",
    "from", "to", "cc", "bcc", "replyTo", "sender", "subject", "messageId", "inReplyTo", "references",
    "textBody", "htmlBody", "bodyStructure", "attachments", "bodyValues", "hasAttachment", "preview", "headers", "blobId", SPAM_AI_TEXT];

pub const BODY_PROPERTIES: [&str; 9] = ["partId", "blobId", "size", "name", "type", "charset", "cid", "disposition", "language"];

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;


    #[test]
    fn reply_reads_only_earlier_unread_in_the_same_thread() {
        let row = |id: &str, time: &str| json!({"threadId":"t","id":id,"receivedAt":time,"keywords":{}});
        let old = |id| row(id, "2026-12-01T01:00:00Z");
        let mut mail = vec![old("early"), row("parent","2026-12-01T02:00:00Z"), old("draft"),
            old("seen"), old("other"), row("later","2026-12-01T02:00:01Z"),
            row("tie","2026-12-01T02:00:00Z"), row("unknown","")];
        mail[2]["keywords"]["$draft"] = json!(true);
        mail[3]["keywords"]["$seen"] = json!(true);
        mail[4]["threadId"] = json!("other");
        assert_eq!(earlier_unread(&mail, "parent", None), ["early"]);
        assert!(earlier_unread(&mail, "missing", None).is_empty());
        let boxes = [json!({"id":"a","myRights":{"maySetSeen":true}})];
        assert!(earlier_unread(&mail, "parent", Some(&boxes)).is_empty());
        mail[0]["mailboxIds"] = json!({"a":true});
        assert_eq!(earlier_unread(&mail, "parent", Some(&boxes)), ["early"]);
        mail[0]["mailboxIds"]["b"] = json!(true);
        assert!(earlier_unread(&mail, "parent", Some(&boxes)).is_empty());
    }

    fn composition_reply(method: &str, tag: &Value) -> Option<Value> {
        if tag == "state" && matches!(method, "Email/get" | "EmailSubmission/get") {
            return Some(json!([method, {"state": "initial", "list": []}, tag]));
        }
        match method {
            "Mailbox/get" => Some(json!([method, {"list": [
                {"id": "drafts", "role": "drafts"}, {"id": "sent", "role": "sent"}
            ]}, tag])),
            "Identity/get" => Some(json!([method, {"list": [{"id": "identity", "email": "ann@example.test"}]}, tag])),
            // the delivery status read after a create (F11): nothing refused
            "EmailSubmission/get" if tag == "ds" => Some(json!([method, {"state": "initial", "list": []}, tag])),
            _ => None,
        }
    }

    /// A Stalwart 1.2.4 session resource: `urn:stalwart:jmap` only per account and in
    /// primaryAccounts, never at session level (jmap/src/api/session.rs).
    fn stalwart_session() -> Value {
        json!({
            "capabilities": {"urn:ietf:params:jmap:core": {"maxSizeUpload": 50000000}, "urn:ietf:params:jmap:mail": {},
                "urn:ietf:params:jmap:submission": {}, "urn:ietf:params:jmap:websocket": {"url": "wss://mx.test/jmap/ws"}},
            "accounts": {"d": {"name": "ann@example.test", "isPersonal": true, "isReadOnly": false, "accountCapabilities": {
                "urn:ietf:params:jmap:mail": {"maxMailboxesPerEmail": null},
                "urn:ietf:params:jmap:submission": {"maxDelayedSend": 2592000, "submissionExtensions": {"FUTURERELEASE": [], "SIZE": []}},
                "urn:stalwart:jmap": {}}}},
            "primaryAccounts": {"urn:ietf:params:jmap:mail": "d", "urn:ietf:params:jmap:submission": "d", "urn:stalwart:jmap": "d"},
            "username": "ann@example.test", "apiUrl": "https://mx.test/jmap/", "state": "s0"})
    }

    fn not_stalwart(mut s: Value) -> Value {
        s["accounts"]["d"]["accountCapabilities"].as_object_mut().unwrap().remove("urn:stalwart:jmap");
        s["primaryAccounts"].as_object_mut().unwrap().remove("urn:stalwart:jmap");
        s
    }

    fn client_with(session: Value, answer: impl Fn(&Value) -> R<Vec<Value>> + Send + Sync + 'static) -> Client {
        let caps: Vec<String> = session["capabilities"].as_object().unwrap().keys().cloned().collect();
        let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
        let c = Client::fake("https://mx.test", "d", &caps, answer);
        *c.live.write().unwrap() = session;
        c
    }

    #[test]
    fn the_full_message_get_requests_the_ai_header_with_the_ordered_headers() {
        let client = client_with(stalwart_session(), |calls| {
            assert_eq!(calls.as_array().unwrap().len(), 1);
            assert_eq!(calls[0][0], "Email/get");
            let props = calls[0][1]["properties"].as_array().unwrap();
            assert!(props.contains(&json!("headers")) && props.contains(&json!("header:X-Spam-AI:asText")));
            Ok(vec![json!(["Email/get", {"list": [{"id": "e", "header:X-Spam-AI:asText": "transactional; tier=1"}]}, "g"])])
        });
        let email = client.email_body("e").unwrap();
        assert_eq!(email[SPAM_AI_TEXT], "transactional; tier=1");
    }

    #[test]
    fn round3_full_fetch_retries_secondary_text_and_explains_failure_or_size_limit() {
        for result in ["whole", "too large", "offline"] {
            let client = client_with(stalwart_session(), move |calls| {
                assert_eq!(calls[0][1]["accountId"], "d");
                let mut message = json!({"id":"e", "keywords":{},
                    "textBody":[{"partId":"first","type":"text/plain"},{"partId":"end","type":"text/plain"}],
                    "htmlBody":[{"partId":"html","type":"text/html"}],
                    "bodyValues":{"first":{"value":"First section"}, "html":{"value":"<p>HTML</p>"},
                        "end":{"value":"Incomplete","isTruncated":true}}});
                if calls[0][1]["maxBodyValueBytes"] == TRUNCATED_BODY_REFETCH_MAX_BYTES {
                    if result == "offline" { return Err("Connection reset.".into()); }
                    if result == "whole" { message["bodyValues"]["end"] = json!({"value":"Final instruction"}); }
                } else {
                    assert_eq!(calls[0][1]["maxBodyValueBytes"], OPEN_BODY_MAX_BYTES);
                }
                Ok(vec![json!(["Email/get", {"list":[message]}, "g"])])
            });
            let message = client.email_full("e", false).unwrap();
            match result {
                "whole" => {
                    assert_eq!(message["bodyValues"]["end"]["value"], "Final instruction");
                    assert!(crate::compose::require_complete_body(&message).is_ok());
                }
                "too large" => assert!(crate::compose::require_complete_body(&message).unwrap_err().contains("8 MB")),
                _ => assert!(crate::compose::require_complete_body(&message).unwrap_err().contains("Connection reset")),
            }
        }
    }

    #[test]
    fn is_stalwart_reads_account_capabilities() {
        assert!(client_with(stalwart_session(), |_| Ok(vec![])).is_stalwart());
        assert!(!client_with(not_stalwart(stalwart_session()), |_| Ok(vec![])).is_stalwart());
        let mut s = not_stalwart(stalwart_session());
        s["primaryAccounts"]["urn:stalwart:jmap"] = json!("d");
        assert!(session_is_stalwart(&s));
        assert!(session_is_stalwart(&json!({"capabilities": {"urn:stalwart:jmap": {}}, "accounts": {}})));
    }

    #[test]
    fn stalwart_delayed_send_is_seven_days() {
        // Stalwart advertises 30 days; its futureRelease default is 7d (registry default, smtp/inbound/mail.rs).
        assert_eq!(client_with(stalwart_session(), |_| Ok(vec![])).max_delayed_send(), 7 * 86400);
        assert_eq!(client_with(not_stalwart(stalwart_session()), |_| Ok(vec![])).max_delayed_send(), 30 * 86400);
    }

    #[test]
    fn stalwart_changes_rejects_a_state_that_went_back() {
        let answer = |_: &Value| Ok(vec![json!(["Mailbox/changes", {"accountId": "d", "oldState": stalwart_state(500),
            "newState": stalwart_state(20), "hasMoreChanges": false, "created": [], "updated": [], "destroyed": []}, "c"])]);
        let since = stalwart_state(500);
        assert!(client_with(stalwart_session(), answer).changes("Mailbox", "d", &since, None).unwrap().is_none());
        assert!(client_with(not_stalwart(stalwart_session()), answer).changes("Mailbox", "d", &since, None).unwrap().is_some());
    }

    fn thread_answer(seen: Arc<std::sync::Mutex<Vec<String>>>, scoped: bool) -> impl Fn(&Value) -> R<Vec<Value>> + Send + Sync + 'static {
        move |calls: &Value| {
            let mut out = vec![];
            for call in calls.as_array().unwrap() {
                let m = call[0].as_str().unwrap().to_string();
                seen.lock().unwrap().push(m.clone());
                out.push(match m.as_str() {
                    "Email/query" => {
                        assert_eq!(call[1]["filter"].to_string().contains(r#"{"inThread":"T1"}"#), scoped, "{call}");
                        json!(["Email/query", {"ids": ["m1"], "total": 1, "queryState": "q"}, call[2]])
                    }
                    "Thread/get" => json!(["Thread/get", {"list": [{"id": "T1", "emailIds": ["m1", "m2"]}]}, call[2]]),
                    "Email/get" => json!(["Email/get", {"list": call[1]["ids"].as_array().unwrap().iter()
                        .map(|id| json!({"id": id, "threadId": "T1"})).collect::<Vec<_>>()}, call[2]]),
                    _ => json!(["error", {"type": "unknownMethod"}, call[2]]),
                });
            }
            Ok(out)
        }
    }

    #[test]
    fn stalwart_complete_conversation_scopes_search_to_the_thread() {
        let filter = json!({"text": "invoice"});
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let rows = client_with(stalwart_session(), thread_answer(seen.clone(), true)).complete_conversation(&filter, "T1").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(seen.lock().unwrap().first().map(String::as_str), Some("Email/query"));
        assert!(!seen.lock().unwrap().iter().any(|m| m == "Thread/get"));
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let _ = client_with(not_stalwart(stalwart_session()), thread_answer(seen.clone(), false)).complete_conversation(&filter, "T1");
        assert_eq!(seen.lock().unwrap().first().map(String::as_str), Some("Thread/get"));
    }

    #[test]
    fn refused_in_reads_rcpt_refusals_from_delivery_status() {
        assert_eq!(refused_in(&json!({})), None);
        assert_eq!(refused_in(&json!({"a@x.test": {"delivered": "unknown"}})), None);
        let (list, all) = refused_in(&json!({
            "a@x.test": {"delivered": "unknown", "smtpReply": "250 2.1.5 OK"},
            "b@x.test": {"delivered": "no", "smtpReply": "550 5.1.1 Mailbox does not exist"}})).unwrap();
        assert!(!all);
        assert_eq!(refused_list(&list), "b@x.test (550 5.1.1 Mailbox does not exist)");
        assert!(refused_in(&json!({"b@x.test": {"delivered": "no"}})).unwrap().1);
    }

    /// F11: Stalwart creates a final submission even when RCPT refuses everyone.
    fn send_with_delivery(status: Value, in_create: bool, hold: u64) -> (R<Option<String>>, Option<String>, Vec<Value>) {
        let calls_seen = Arc::new(Mutex::new(Vec::new()));
        let seen = calls_seen.clone();
        let refused = status.as_object().map_or(0, |m| m.values().filter(|d| d["delivered"] == "no").count());
        let account = format!("f11-{in_create}-{hold}-{refused}");
        let c = Client::fake("https://rcpt-refused.example.test", &account, &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            seen.lock().unwrap().push(calls[0].clone());
            Ok(vec![match method {
                "Email/set" if args["create"].is_object() => json!([method, {"created":{"d":{"id":"send-copy"}}}, tag]),
                "Email/set" if args["update"].is_object() => json!([method, {"updated": {"send-copy": null}}, tag]),
                "Email/set" => json!([method, {"destroyed": args["destroy"]}, tag]),
                "Email/get" if tag != "state" => json!([method, {"state":"fresh","list":[
                    {"id":"send-copy","mailboxIds":{"drafts":true},"keywords":{"$draft":true}}
                ]}, tag]),
                "EmailSubmission/set" if args["create"].is_object() => {
                    let mut created = json!({"id": "submitted", "undoStatus": "final"});
                    if in_create { created["deliveryStatus"] = status.clone(); }
                    json!([method, {"created":{"s": created}}, tag])
                }
                "EmailSubmission/set" => json!([method, {"destroyed": args["destroy"]}, tag]),
                "EmailSubmission/get" if tag == "ds" => json!([method, {"list":[{"id":"submitted","deliveryStatus": status}]}, tag]),
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let o = Outgoing { to: "typo@example.test, bob@example.test".into(), hold_seconds: hold, ..Default::default() };
        let _ = take_send_warning();
        let result = c.send_message(&o);
        let calls = calls_seen.lock().unwrap().clone();
        (result, take_send_warning(), calls)
    }

    #[test]
    fn a_send_refused_for_every_recipient_is_not_reported_sent_and_goes_back_to_drafts() {
        let status = json!({
            "typo@example.test": {"delivered": "no", "smtpReply": "550 5.1.1 Mailbox does not exist"},
            "bob@example.test": {"delivered": "no", "smtpReply": "550 5.1.1 Mailbox does not exist"}});
        for in_create in [true, false] {
            for hold in [0, 10] {
                let (result, warning, calls) = send_with_delivery(status.clone(), in_create, hold);
                let error = result.unwrap_err();
                assert!(error.contains("refused every recipient") && error.contains("typo@example.test (550 5.1.1"), "{error}");
                assert_eq!(warning, None);
                assert!(calls.iter().any(|c| c[0] == "Email/set" && c[1]["update"]["send-copy"]["mailboxIds/drafts"] == true
                    && c[1]["update"]["send-copy"]["keywords/$draft"] == true), "the copy goes back to Drafts");
                assert!(calls.iter().any(|c| c[0] == "EmailSubmission/set" && c[1]["destroy"] == json!(["submitted"])));
                assert_eq!(calls.iter().any(|c| c[0] == "EmailSubmission/get" && c[2] == "ds"), !in_create);
            }
        }
    }

    #[test]
    fn a_send_refused_for_some_recipients_warns_with_their_names() {
        let status = json!({
            "typo@example.test": {"delivered": "no", "smtpReply": "550 5.1.1 Mailbox does not exist"},
            "bob@example.test": {"delivered": "queued", "smtpReply": "250 2.1.5 Queued"}});
        let (result, warning, calls) = send_with_delivery(status, true, 0);
        assert_eq!(result.unwrap(), None, "the send itself succeeds");
        assert_eq!(warning.unwrap(), "Not delivered to typo@example.test (550 5.1.1 Mailbox does not exist).");
        assert!(!calls.iter().any(|c| c[0] == "EmailSubmission/set" && c[1]["destroy"].is_array()));
        let (result, warning, _) = send_with_delivery(json!({"bob@example.test": {"delivered": "yes"}}), false, 0);
        assert_eq!(result.unwrap(), None);
        assert_eq!(warning, None);
    }

    fn submitted_email(o: &Outgoing) -> Value {
        let created = Arc::new(Mutex::new(Value::Null));
        let capture = created.clone();
        let c = Client::fake("https://submitted-subject.example.test", "a", &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            Ok(vec![match method {
                "Email/set" => {
                    *capture.lock().unwrap() = args["create"]["d"].clone();
                    json!([method, {"created":{"d":{"id":"send-copy"}}}, tag])
                }
                "Email/get" if tag != "state" => json!([method, {"state":"fresh","list":[
                    {"id":"send-copy","mailboxIds":{"drafts":true},"keywords":{"$draft":true}}
                ]}, tag]),
                "EmailSubmission/set" => json!([method, {"created":{"s":{"id":"submitted"}}}, tag]),
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        c.send_message(o).unwrap();
        let email = created.lock().unwrap().clone();
        assert_eq!(email["subject"], o.subject);
        email
    }

    #[test]
    fn sending_new_mail_keeps_the_typed_subject_with_or_without_a_tag() {
        for subject in ["[Confidential] Project", "  [Strictly confidential] Project  ", "Project without a tag"] {
            for classification in [None, Some(crate::classification::Label::Confidential)] {
                let email = submitted_email(&Outgoing { subject: subject.into(), to: "bob@example.test".into(),
                    classification, ..Default::default() });
                assert_eq!(email["header:SIO-Label:asText"].is_string(), classification.is_some());
            }
        }
    }

    #[test]
    fn sending_a_reply_preserves_the_composer_subject_and_existing_draft_tag() {
        let subject = crate::compose::reply_subject("[Confidential] Project");
        assert_eq!(subject, "Re: [Confidential] Project");
        let draft = json!({"headers":[{"name":"SIO-Label","value":"marking=CONFIDENTIAL"}]});
        let email = submitted_email(&Outgoing { subject, to: "bob@example.test".into(),
            in_reply_to: vec!["project@example.test".into()], classification: crate::classification::Label::from_draft(&draft),
            ..Default::default() });
        assert_eq!(email["header:Sensitivity:asText"], "Company-Confidential");
    }

    #[test]
    fn sending_a_recovered_forward_preserves_the_composer_subject_and_existing_tag() {
        let subject = crate::compose::forward_subject("[Strictly confidential] Project");
        assert_eq!(subject, "Fwd: [Strictly confidential] Project");
        for rich_origin in [false, true] {
            let original = Outgoing { subject: subject.clone(), to: "bob@example.test".into(), forwarding: true,
                rich_compose: Some(rich_origin), classification: Some(crate::classification::Label::StrictlyConfidential),
                ..Default::default() };
            let mut recovered = crate::recovery::Entry::from_outgoing("forward", "fixture", "Forward", "", 0, &original).to_outgoing();
            recovered.operation_scope = None;
            let email = submitted_email(&recovered);
            assert_eq!(email["subject"], subject);
            assert_eq!(email["header:SIO-Label:asText"], "marking=\"STRICTLY CONFIDENTIAL\"; fgcolor=#000000; bgcolor=#dc2626");
        }
    }

    #[test]
    fn canceled_send_stays_on_server_until_a_retry_can_restore_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let writable = Arc::new(AtomicBool::new(false));
        let can_restore = writable.clone();
        let c = Client::fake("https://cancel.example.test", "a", &[], move |calls| {
            let call = &calls[0];
            let method = call[0].as_str().unwrap();
            let tag = &call[2];
            let args = &call[1];
            let result = match method {
                "EmailSubmission/set" if args["destroy"].is_array() => {
                    assert!(can_restore.load(Ordering::Relaxed), "leave the cancellation receipt for Retry");
                    json!({"destroyed": ["sub"]})
                }
                "EmailSubmission/set" => json!({"notUpdated": {"sub": {"type": "cannotUnsend"}}}),
                "EmailSubmission/get" => json!({"list": [{"id": "sub", "emailId": "only-copy", "undoStatus": "canceled"}]}),
                "Email/set" => {
                    assert!(args.get("destroy").is_none(), "the canceled message is the only copy");
                    assert_eq!(args["update"]["only-copy"], json!({"mailboxIds/drafts": true, "mailboxIds/sent": null, "keywords/$draft": true}));
                    if can_restore.load(Ordering::Relaxed) { json!({"updated": {"only-copy": null}}) }
                    else { json!({"notUpdated": {"only-copy": {"type": "forbidden"}}}) }
                }
                _ => return Ok(vec![composition_reply(method, tag).unwrap()]),
            };
            Ok(vec![json!([method, result, tag])])
        });
        assert!(c.cancel_submission("sub").unwrap_err().contains("server kept the message"));
        writable.store(true, Ordering::Relaxed);
        assert_eq!(c.cancel_submission("sub").unwrap(), Some(DraftLocation { account: "a".into(), id: "only-copy".into() }));
    }

    #[test]
    fn draft_replacement_copies_fresh_memberships_and_keywords_after_a_conflict() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let reads = AtomicUsize::new(0);
        let client = Client::fake("https://draft-conflict.example.test", "a", &[], move |calls| {
            let call = &calls[0];
            let method = call[0].as_str().unwrap();
            let tag = &call[2];
            let args = &call[1];
            Ok(vec![match method {
                "Email/get" => {
                    let first = reads.fetch_add(1, Ordering::Relaxed) == 0;
                    let labels = if first { json!({"drafts": true}) } else { json!({"drafts": true, "custom": true}) };
                    json!([method, {"state": if first { "s1" } else { "s2" }, "list": [{
                        "id": "old", "mailboxIds": labels,
                        "keywords": {"$draft": true, if first { "$seen" } else { "$flagged" }: true, "webmail": true}
                    }]}, tag])
                }
                "Email/set" if args["ifInState"] == "s1" => json!(["error", {"type": "stateMismatch"}, tag]),
                "Email/set" if args["ifInState"] == "s2" => {
                    let email = &args["create"]["d"];
                    assert_eq!(email["mailboxIds"], json!({"drafts": true, "custom": true}));
                    assert_eq!(email["keywords"], json!({"$draft": true, "$flagged": true, "webmail": true, "editor": true}));
                    json!([method, {"created": {"d": {"id": "new"}}, "newState": "s3"}, tag])
                }
                "Email/set" => {
                    assert_eq!(args["ifInState"], "s3");
                    assert_eq!(args["destroy"], json!(["old"]));
                    json!([method, {"destroyed": ["old"]}, tag])
                }
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let outgoing = Outgoing { subject: "Edited draft".into(), keywords: vec!["editor".into()], ..Default::default() };
        assert_eq!(client.save_draft(&outgoing, Some("old"), &Default::default()).unwrap(), "new");
    }

    #[test]
    fn a_lost_draft_reply_reconciles_the_persisted_message_id_before_creating_again() {
        let message_id = Arc::new(std::sync::Mutex::new(String::new()));
        let written = message_id.clone();
        let client = Client::fake("https://draft-lost-reply.example.test", "a", &[], move |calls| {
            let call = &calls[0];
            let method = call[0].as_str().unwrap();
            let tag = &call[2];
            let args = &call[1];
            if let Some(reply) = composition_reply(method, tag) { return Ok(vec![reply]); }
            match method {
                "Email/set" => {
                    let mut id = written.lock().unwrap();
                    assert!(id.is_empty(), "create must never be sent twice");
                    *id = args["create"]["d"]["messageId"][0].as_str().unwrap().into();
                    Err("Connection lost after create".into())
                }
                "Email/query" => {
                    if args["filter"].get("header").is_some() {
                        assert_eq!(args["filter"]["header"], json!(["Message-ID", *written.lock().unwrap()]));
                    } else { assert_eq!(args["filter"], json!({"hasKeyword": "$draft"})); }
                    Err("Lookup also disconnected".into())
                }
                _ => panic!("unexpected {method}"),
            }
        });
        let outgoing = Outgoing { subject: "Lost save acknowledgement".into(), ..Default::default() };
        assert_eq!(client.save_draft(&outgoing, None, &Default::default()).unwrap_err(), DRAFT_UNKNOWN);
        drop(client);
        let recovered = Client::fake("https://draft-lost-reply.example.test", "a", &[], move |calls| {
            let call = &calls[0];
            let tag = &call[2];
            Ok(vec![match call[0].as_str().unwrap() {
                "Email/query" => {
                    assert_eq!(call[1]["filter"]["header"][1], *message_id.lock().unwrap());
                    json!(["Email/query", {"ids": ["already-created"]}, tag])
                }
                "Email/get" => json!(["Email/get", {"state": "s", "list": [{
                    "id": "already-created", "messageId": [*message_id.lock().unwrap()], "keywords": {"$draft": true}
                }]}, tag]),
                other => panic!("reconciliation must only read, got {other}"),
            }])
        });
        assert_eq!(recovered.save_draft(&outgoing, None, &Default::default()).unwrap(), "already-created");
    }

    #[test]
    fn operation_http_replies_distinguish_non_dispatch_from_bad_gateway() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        for (status, headers, body, definite) in [
            (None, "", "", true),
            (Some(429), "", "", true),
            (Some(503), "", "", false),
            (Some(503), "Retry-After: 1\r\n", "", false),
            (Some(503), "Content-Type: application/problem+json\r\n",
                r#"{"type":"urn:ietf:params:jmap:error:limit"}"#, true),
            (Some(502), "", "", false),
            (Some(504), "", "", false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let mut client = Client::fake(&base, "a", &[], |_| unreachable!());
            client.fake = None;
            let server = if let Some(status) = status {
                Some(std::thread::spawn(move || {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = [0; 4096];
                    assert!(stream.read(&mut request).unwrap() > 0);
                    write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n{body}", body.len()).unwrap();
                }))
            } else {
                drop(listener);
                None
            };
            let result = client.operation_request(json!([["Email/set", {}, "d"]]));
            if status.is_none() {
                assert!(result.unwrap_err().starts_with(crate::redirect::NO_CONNECTION));
            } else if definite {
                assert!(result.is_err(), "{status:?} refused before processing");
            } else {
                assert_eq!(result.unwrap(), None, "{status:?} is ambiguous");
            }
            if let Some(server) = server { server.join().unwrap(); }
        }
    }

    #[test]
    fn an_empty_create_lookup_replays_the_exact_create_at_the_same_state() {
        use std::sync::atomic::{AtomicBool, Ordering};
        for first_accepted in [false, true] {
            let creates = Arc::new(Mutex::new(Vec::<Value>::new()));
            let server_creates = creates.clone();
            let visible = Arc::new(AtomicBool::new(false));
            let server_visible = visible.clone();
            let client = Client::fake("https://replay-draft.example.test", if first_accepted { "earlier" } else { "replay" }, &[], move |calls| {
                let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
                let mut requests = server_creates.lock().unwrap();
                let visible = server_visible.load(Ordering::Relaxed);
                Ok(vec![match method {
                    "Email/get" => {
                        let items = if visible && tag != "state" { json!([{
                            "id": "saved", "keywords": {"$draft": true},
                            "messageId": requests[0][1]["create"]["d"]["messageId"]
                        }]) } else { json!([]) };
                        json!([method, {"state": if visible { "1" } else { "0" }, "list": items}, tag])
                    }
                    "Email/query" if args["filter"].get("header").is_some() =>
                        json!(["error", {"type": "unsupportedFilter"}, tag]),
                    "Email/query" => json!([method, {"ids": if visible { json!(["saved"]) } else { json!([]) }}, tag]),
                    "Email/set" => {
                        requests.push(calls[0].clone());
                        assert_eq!(args["ifInState"], "0");
                        if requests.len() == 1 { return Err("The request timed out.".into()); }
                        assert_eq!(requests.len(), 2);
                        assert_eq!(requests[0], requests[1]);
                        server_visible.store(true, Ordering::Relaxed);
                        if first_accepted { json!(["error", {"type": "stateMismatch"}, tag]) }
                        else { json!([method, {"created": {"d": {"id": "saved"}}}, tag]) }
                    }
                    _ => composition_reply(method, tag).unwrap(),
                }])
            });
            let outgoing = Outgoing { operation_scope: Some("quiet-create".into()), text: "Keep the exact request".into(), ..Default::default() };
            assert_eq!(client.save_draft(&outgoing, None, &Default::default()).unwrap_err(), DRAFT_UNKNOWN);
            let original_id = Operation::open(&client, "draft", &outgoing, None).unwrap().message_id.clone();
            assert_eq!(client.save_draft(&outgoing, None, &Default::default()).unwrap(), "saved");
            let saved = Operation::open(&client, "draft", &outgoing, None).unwrap();
            assert_eq!(saved.message_id, original_id);
            assert!(saved.create_payload.is_none(), "remove the request after acknowledgement");
            assert_eq!(creates.lock().unwrap().len(), 2);
        }
    }

    #[test]
    fn a_legacy_create_without_a_write_condition_stays_lookup_only() {
        let client = Client::fake("https://legacy-create.example.test", "a", &[], |calls| {
            let (method, tag) = (calls[0][0].as_str().unwrap(), &calls[0][2]);
            Ok(vec![match method {
                "Email/query" => json!([method, {"ids": []}, tag]),
                _ => composition_reply(method, tag).expect("never replay without a write condition"),
            }])
        });
        let outgoing = Outgoing { operation_scope: Some("legacy".into()), ..Default::default() };
        let mut recovery = Operation::open(&client, "send", &outgoing, None).unwrap();
        recovery.begin(Phase::Create, None).unwrap();
        drop(recovery);
        assert_eq!(client.recovered_send(&outgoing).err().as_deref(), Some(SEND_UNKNOWN));
    }

    #[test]
    fn a_create_is_not_dispatched_without_an_email_state() {
        let client = Client::fake("https://no-create-state.example.test", "a", &[], |calls| {
            let (method, tag) = (calls[0][0].as_str().unwrap(), &calls[0][2]);
            if method == "Email/get" { return Err("state unavailable".into()); }
            Ok(vec![composition_reply(method, tag).expect("no write was dispatched")])
        });
        let outgoing = Outgoing { operation_scope: Some("no-state".into()), ..Default::default() };
        assert_eq!(client.save_draft(&outgoing, None, &Default::default()).unwrap_err(), "state unavailable");
        assert!(Operation::open(&client, "draft", &outgoing, None).unwrap().phase.is_none());
    }

    #[test]
    fn a_submission_past_the_deadline_checks_again_after_fencing_the_copy() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for mode in ["missing", "fenced", "late-accepted", "conflict", "no-recovery"] {
            let checks = Arc::new(AtomicUsize::new(0));
            let checked = checks.clone();
            let destroys = Arc::new(AtomicUsize::new(0));
            let destroyed = destroys.clone();
            let copy = json!({"id": "copy", "mailboxIds": {"drafts": true}, "keywords": {"$draft": true}, "blobId": "copy"});
            let expected = copy.clone();
            let client = Client::fake("https://submit-fence.example.test", mode, &[], move |calls| {
                let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
                Ok(vec![match method {
                    "EmailSubmission/get" if tag == "state" =>
                        json!([method, {"state": if mode == "missing" { "changed" } else { "initial" }, "list":[]}, tag]),
                    "EmailSubmission/get" => json!([method, {"list": [{"id":"accepted","emailId":"copy","undoStatus":"final"}]}, tag]),
                    "EmailSubmission/query" => {
                        assert_eq!(args["filter"]["emailIds"], json!(["copy"]));
                        checked.fetch_add(1, Ordering::Relaxed);
                        let ids = if mode == "late-accepted" && destroyed.load(Ordering::Relaxed) != 0 {
                            json!(["accepted"])
                        } else { json!([]) };
                        json!([method, {"ids": ids}, tag])
                    }
                    "Email/query" => json!([method, {"ids":[]}, tag]),
                    "Email/get" => {
                        let items = if args["ids"] == json!(["backup"]) { json!([{
                            "id": "backup", "mailboxIds": {"drafts": true}, "keywords": {"$draft": true}, "blobId": "backup"
                        }]) } else if mode == "missing" || tag == "state"
                            || (mode == "late-accepted" && destroyed.load(Ordering::Relaxed) != 0) { json!([]) }
                        else { json!([expected]) };
                        json!([method, {"state":"fresh","list":items}, tag])
                    }
                    "Email/set" if args["create"].is_object() => {
                        assert_eq!(args["create"]["d"]["bodyValues"]["t"]["value"], "Keep these words");
                        assert_eq!(destroyed.load(Ordering::Relaxed), 0, "acknowledge the backup before deleting");
                        json!([method, {"created":{"d":{"id":"backup"}}}, tag])
                    }
                    "Email/set" => {
                        assert_eq!(args["ifInState"], "fresh");
                        assert_eq!(args["destroy"], json!(["copy"]));
                        assert_eq!(checked.load(Ordering::Relaxed), 2, "check again after saving the backup");
                        destroyed.fetch_add(1, Ordering::Relaxed);
                        if mode == "conflict" { json!(["error", {"type":"stateMismatch"}, tag]) }
                        else { json!([method, {"destroyed":["copy"]}, tag]) }
                    }
                    _ => composition_reply(method, tag).expect("no attempt may be resubmitted"),
                }])
            });
            let scope = format!("submit-fence-{mode}");
            let outgoing = Outgoing { operation_scope: Some(scope.clone()), text: "Keep these words".into(), ..Default::default() };
            if mode != "no-recovery" {
                let entry = crate::recovery::Entry::from_outgoing(&scope, client.login_key(), "Draft", "", 0, &outgoing);
                crate::recovery::put(entry).unwrap();
            }
            let mut op = Operation::open(&client, "send", &outgoing, None).unwrap();
            op.copy = Some(copy);
            op.begin(Phase::Submit("copy".into()), Some("initial".into())).unwrap();
            op.missing_since = Some(chrono::Utc::now().timestamp() - 121);
            op.record(Phase::Submit("copy".into())).unwrap();
            drop(op);
            let result = client.recovered_send(&outgoing);
            if mode == "late-accepted" {
                assert!(matches!(result.unwrap(), RecoveredSend::Sent { same_content: true }));
            } else {
                match mode {
                    "fenced" | "conflict" => {
                        assert!(matches!(result.unwrap(), RecoveredSend::Draft(id) if id == "backup"));
                        assert_eq!(crate::mail_operations::unconfirmed_draft_scope(&client, "backup").as_deref(), Some(scope.as_str()));
                    }
                    _ => assert!(matches!(result.unwrap(), RecoveredSend::None)),
                }
                let reopened = Operation::open(&client, "send", &outgoing, None).unwrap();
                assert!(matches!(reopened.phase, Some(Phase::Submit(_))) && reopened.unconfirmed,
                    "preserve ambiguity across restart");
            }
            let fenced = usize::from(!matches!(mode, "missing" | "no-recovery"));
            assert_eq!(destroys.load(Ordering::Relaxed), fenced);
            assert_eq!(checks.load(Ordering::Relaxed), 1 + 2 * fenced);
            if mode == "fenced" {
                let edited = Outgoing { text: "Newer edits".into(), ..outgoing.clone() };
                assert!(matches!(client.recovered_send(&edited).unwrap(), RecoveredSend::None),
                    "newer edits must save separately from the earlier backup");
                assert_eq!(destroys.load(Ordering::Relaxed), 1);
            }
            crate::recovery::remove_checked(&scope).unwrap();
        }
    }

    #[test]
    fn an_unconfirmed_submission_can_park_and_requires_explicit_approval_to_resend() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for scoped in [true, false] {
            let account = if scoped { "scoped" } else { "unscoped" };
            let sent = Arc::new(AtomicUsize::new(0));
            let submitted = sent.clone();
            let new_checks = AtomicUsize::new(0);
            let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
            let creates = requests.clone();
            let client = Client::fake("https://unconfirmed-resend.example.test", account, &[], move |calls| {
                let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
                Ok(vec![match method {
                    "EmailSubmission/query" if args["filter"]["emailIds"] == json!(["new-copy"]) => {
                        let ids = if new_checks.fetch_add(1, Ordering::Relaxed) == 0 { json!([]) } else { json!(["delivered"]) };
                        json!([method, {"ids": ids}, tag])
                    }
                    "EmailSubmission/get" if tag != "state" =>
                        json!([method, {"list": [{"id": "delivered", "emailId": "new-copy", "undoStatus": "final"}]}, tag]),
                    "EmailSubmission/query" | "Email/query" => json!([method, {"ids": []}, tag]),
                    "Email/get" if tag != "state" => {
                        let ids = args["ids"].as_array().unwrap();
                        let list = ids.iter().filter(|id| *id == "new-copy" || *id == "parked").map(|id|
                            json!({"id": id, "mailboxIds": {"drafts": true}, "keywords": {"$draft": true}})).collect::<Vec<_>>();
                        json!([method, {"state": "initial", "list": list}, tag])
                    }
                    "Email/set" if args["create"].is_object() => {
                        let mut creates = creates.lock().unwrap();
                        let id = if scoped && creates.is_empty() { "parked" } else { "new-copy" };
                        creates.push(args["create"]["d"]["messageId"][0].clone());
                        json!([method, {"created": {"d": {"id": id}}}, tag])
                    }
                    "Email/set" => json!([method, {"destroyed": ["parked"]}, tag]),
                    "EmailSubmission/set" => {
                        assert_eq!(args["create"]["s"]["emailId"], "new-copy");
                        submitted.fetch_add(1, Ordering::Relaxed);
                        if scoped { return Err("The request timed out after accepting another copy.".into()); }
                        json!([method, {"created": {"s": {"id": "delivered"}}}, tag])
                    }
                    _ => composition_reply(method, tag).unwrap(),
                }])
            });
            let mut draft = Outgoing { operation_scope: scoped.then(|| "unconfirmed-park".into()),
                to: "recipient@example.test".into(), text: "Keep this draft".into(), ..Default::default() };
            let mut op = Operation::open(&client, "send", &draft, None).unwrap();
            let previous = op.message_id.clone();
            op.missing_since = Some(chrono::Utc::now().timestamp() - 121);
            op.record(Phase::Submit("lost-copy".into())).unwrap();
            drop(op);
            let mut adopted = None;
            let mut prompt = None;
            assert_eq!(client.send_message_reviewed(&draft, &mut adopted, None, &mut prompt).unwrap_err(), SEND_UNCONFIRMED);
            assert_eq!(prompt, None);
            assert_eq!(sent.load(Ordering::Relaxed), 0);
            if scoped {
                assert!(matches!(client.recovered_send(&draft).unwrap(), RecoveredSend::None));
                let park = client.save_draft(&draft, None, &Default::default()).unwrap();
                assert_eq!(park, "parked");
                draft.operation_scope = crate::mail_operations::unconfirmed_draft_scope(&client, &park);
                assert_eq!(draft.operation_scope.as_deref(), Some("unconfirmed-park"));
                draft.replaces_draft = Some(park);
                assert_eq!(client.send_message_reviewed(&draft, &mut adopted, None, &mut prompt).unwrap_err(), SEND_UNCONFIRMED);
                assert_eq!(prompt.as_deref(), Some(previous.as_str()));
                assert_eq!(client.send_message_reviewed(&draft, &mut adopted, Some("another-operation"), &mut None).unwrap_err(), SEND_UNCONFIRMED);
                assert_eq!(sent.load(Ordering::Relaxed), 0);
                assert_eq!(client.send_message_reviewed(&draft, &mut adopted, prompt.as_deref(), &mut None).unwrap_err(), SEND_UNKNOWN);
                client.send_message_reviewed(&draft, &mut adopted, None, &mut None).unwrap();
                assert_eq!(client.send_message_reviewed(&draft, &mut adopted, prompt.as_deref(), &mut None).unwrap_err(), SEND_UNCONFIRMED);
            } else {
                assert!(Operation::open(&client, "send", &draft, None).unwrap().phase.is_none());
                client.send_message(&draft).unwrap();
            }
            assert_eq!(sent.load(Ordering::Relaxed), 1);
            assert!(requests.lock().unwrap().iter().all(|id| id != &previous));
        }
    }

    #[test]
    fn an_approved_resend_first_looks_again_for_a_late_submission() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        // late: the lost submit shows up on the re-check; broken: the re-check fails;
        // none: nothing on either look, so another copy is sent
        for mode in ["late", "broken", "none"] {
            let looks = Arc::new(AtomicUsize::new(0));
            let looked = looks.clone();
            let creates = Arc::new(AtomicUsize::new(0));
            let created = creates.clone();
            let client = Client::fake("https://send-guard.example.test", mode, &[], move |calls| {
                let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
                Ok(vec![match method {
                    "EmailSubmission/query" if args["filter"]["emailIds"] == json!(["lost-copy"]) => {
                        // the first query is the reconciliation, the next two are the re-check
                        let n = looked.fetch_add(1, Ordering::Relaxed);
                        match mode {
                            "late" if n == 2 => json!([method, {"ids": ["late"]}, tag]),
                            "broken" if n >= 1 => return Err("HTTP 503".into()),
                            _ => json!([method, {"ids": []}, tag]),
                        }
                    }
                    "EmailSubmission/get" if tag != "state" =>
                        json!([method, {"list": [{"id": "late", "emailId": "lost-copy", "undoStatus": "final"}]}, tag]),
                    "EmailSubmission/query" | "Email/query" => json!([method, {"ids": []}, tag]),
                    "Email/get" if tag != "state" => {
                        let list = args["ids"].as_array().unwrap().iter().filter(|id| *id == "new-copy").map(|id|
                            json!({"id": id, "mailboxIds": {"drafts": true}, "keywords": {"$draft": true}})).collect::<Vec<_>>();
                        json!([method, {"state": "initial", "list": list}, tag])
                    }
                    "Email/set" if args["create"].is_object() => json!([method, {"created": {"d": {"id": "new-copy"}}}, tag]),
                    "Email/set" => json!([method, {}, tag]),
                    "EmailSubmission/set" => {
                        assert_eq!(mode, "none", "no second submission while the first may still land");
                        assert_eq!(args["create"]["s"]["emailId"], "new-copy");
                        created.fetch_add(1, Ordering::Relaxed);
                        json!([method, {"created": {"s": {"id": "again"}}}, tag])
                    }
                    _ => composition_reply(method, tag).unwrap(),
                }])
            });
            let draft = Outgoing { operation_scope: Some(format!("send-guard-{mode}")),
                to: "recipient@example.test".into(), text: "Only once".into(), ..Default::default() };
            let mut op = Operation::open(&client, "send", &draft, None).unwrap();
            let previous = op.message_id.clone();
            op.unconfirmed = true;
            op.missing_since = Some(chrono::Utc::now().timestamp() - 121);
            op.record(Phase::Submit("lost-copy".into())).unwrap();
            drop(op);
            let mut adopted = None;
            let result = client.send_message_reviewed(&draft, &mut adopted, Some(&previous), &mut None);
            let reopened = Operation::open(&client, "send", &draft, None).unwrap();
            match mode {
                "late" => {
                    assert_eq!(result.unwrap(), None, "the late submission counts as the send");
                    assert!(matches!(&reopened.phase, Some(Phase::Sent(id)) if id == "late"));
                }
                "broken" => {
                    assert_eq!(result.unwrap_err(), SEND_RECHECK_FAILED);
                    assert!(matches!(&reopened.phase, Some(Phase::Submit(id)) if id == "lost-copy") && reopened.unconfirmed,
                        "stays unconfirmed");
                    assert_eq!(reopened.message_id, previous);
                }
                _ => {
                    result.unwrap();
                    assert_eq!(looks.load(Ordering::Relaxed), 3, "the reconciliation and two looks");
                    assert!(matches!(&reopened.phase, Some(Phase::Sent(id)) if id == "again"));
                }
            }
            assert_eq!(creates.load(Ordering::Relaxed), usize::from(mode == "none"));
            let mut reopened = reopened;
            reopened.clear();
        }
    }

    /// The approved re-send of an unconfirmed send journaled for "lost-copy", against a server
    /// that `answer`s every call but the composition ones: its result, the journal after it,
    /// how many submissions were created and the waits before a second look.
    fn approved_resend(scope: &str, dispatched_ago: i64,
        answer: impl Fn(&str, &Value, &str) -> Option<R<Value>> + Send + Sync + 'static)
        -> (R<Option<String>>, (Option<Phase>, bool), usize, Vec<std::time::Duration>)
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let creates = Arc::new(AtomicUsize::new(0));
        let created = creates.clone();
        let message_id = Arc::new(Mutex::new(String::new()));
        let mid = message_id.clone();
        let client = Client::fake("https://send-guard-copies.example.test", scope, &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            let mid = mid.lock().unwrap().clone();
            if let Some(reply) = answer(method, args, &mid) { return reply.map(|r| vec![json!([method, r, tag])]); }
            Ok(vec![match method {
                "EmailSubmission/query" | "Email/query" => json!([method, {"ids": []}, tag]),
                "Email/get" if tag != "state" => {
                    let list = args["ids"].as_array().unwrap().iter().filter(|id| *id == "new-copy").map(|id| json!({"id": id,
                        "messageId": ["new"], "mailboxIds": {"drafts": true}, "keywords": {"$draft": true}})).collect::<Vec<_>>();
                    json!([method, {"state": "initial", "list": list}, tag])
                }
                "Email/set" if args["create"].is_object() => json!([method, {"created": {"d": {"id": "new-copy"}}}, tag]),
                "Email/set" => json!([method, {}, tag]),
                "EmailSubmission/set" => {
                    created.fetch_add(1, Ordering::Relaxed);
                    json!([method, {"created": {"s": {"id": "again"}}}, tag])
                }
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let draft = Outgoing { operation_scope: Some(scope.into()),
            to: "recipient@example.test".into(), text: "Only once".into(), ..Default::default() };
        let mut op = Operation::open(&client, "send", &draft, None).unwrap();
        let previous = op.message_id.clone();
        *message_id.lock().unwrap() = previous.clone();
        op.unconfirmed = true;
        op.missing_since = Some(chrono::Utc::now().timestamp() - dispatched_ago);
        op.record(Phase::Submit("lost-copy".into())).unwrap();
        drop(op);
        RECHECK_PAUSES.with(|pauses| pauses.borrow_mut().clear());
        let result = client.send_message_reviewed(&draft, &mut None, Some(&previous), &mut None);
        let mut reopened = Operation::open(&client, "send", &draft, None).unwrap();
        let journal = (reopened.phase.clone(), reopened.unconfirmed);
        reopened.clear();
        (result, journal, creates.load(Ordering::Relaxed), RECHECK_PAUSES.with(|pauses| pauses.borrow().clone()))
    }

    #[test]
    fn a_copy_to_yourself_counts_as_the_earlier_send() {
        // Sent and Inbox share the Message-ID, so the single-copy lookup refuses them
        let (result, journal, creates, pauses) = approved_resend("send-guard-self", 121, |method, args, mid| match method {
            "Email/query" if args["filter"]["header"].is_array() => Some(Ok(json!({"ids": ["sent-copy", "inbox-copy"]}))),
            "Email/get" if args["ids"].as_array().unwrap().iter().any(|id| id == "sent-copy") => {
                let list: Vec<Value> = ["sent-copy", "inbox-copy"].iter()
                    .map(|id| json!({"id": id, "messageId": [mid], "keywords": {"$seen": true}})).collect();
                Some(Ok(json!({"state": "initial", "list": list})))
            }
            _ => None,
        });
        assert_eq!(result.unwrap(), None, "no undo for a copy that went out");
        assert!(matches!(&journal.0, Some(Phase::Sent(id)) if id == "sent-copy"));
        assert_eq!(creates, 0);
        assert!(pauses.is_empty(), "found on the first look");
    }

    #[test]
    fn the_recheck_looks_at_every_copy_and_waits_before_its_second_look() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        let late = |method: &str, args: &Value, email: &str, id: &str, on_look: usize, looks: &AtomicUsize| -> Option<R<Value>> {
            match method {
                // the reconciliation asks with both ids at once; the re-check one id at a time
                "EmailSubmission/query" if args["filter"]["emailIds"] == json!([email]) => {
                    let look = looks.fetch_add(1, Ordering::Relaxed);
                    Some(Ok(json!({"ids": if look == on_look { json!([id]) } else { json!([]) }})))
                }
                "EmailSubmission/get" => Some(Ok(json!({"list": [{"id": id, "emailId": email, "undoStatus": "pending"}]}))),
                _ => None,
            }
        };
        // a submission of the other copy with the Message-ID, on the second look
        let looks = AtomicUsize::new(0);
        let (result, journal, creates, pauses) = approved_resend("send-guard-other", 121, move |method, args, mid| match method {
            "Email/query" if args["filter"]["header"].is_array() => Some(Ok(json!({"ids": ["other"]}))),
            "Email/get" if args["ids"].as_array().unwrap().iter().any(|id| id == "other") => Some(Ok(json!({"state": "initial",
                "list": [{"id": "other", "messageId": [mid], "keywords": {"$draft": true}}]}))),
            _ => late(method, args, "other", "late-other", 1, &looks),
        });
        assert_eq!(result.unwrap(), None);
        assert!(matches!(&journal.0, Some(Phase::Sent(id)) if id == "late-other"));
        assert_eq!((creates, pauses), (0, vec![RESEND_RECHECK_WAIT]));

        // found on the first look: no wait
        let looks = AtomicUsize::new(0);
        let (result, journal, creates, pauses) = approved_resend("send-guard-first", 121, move |method, args, _| {
            // call 0 is the reconciliation's own query
            late(method, args, "lost-copy", "late", 1, &looks)
        });
        assert_eq!(result.unwrap(), None);
        assert!(matches!(&journal.0, Some(Phase::Sent(id)) if id == "late"));
        assert_eq!((creates, pauses), (0, vec![]));

        // the Message-ID lookup fails: nothing is sent and the send stays unconfirmed
        let (result, journal, creates, pauses) = approved_resend("send-guard-lookup", 121, |method, args, _| {
            (method == "Email/query" && args["filter"]["header"].is_array()).then(|| Err("The server is unavailable.".into()))
        });
        assert_eq!(result.unwrap_err(), SEND_RECHECK_FAILED);
        assert!(matches!(&journal.0, Some(Phase::Submit(id)) if id == "lost-copy") && journal.1);
        assert_eq!((creates, pauses), (0, vec![]));

        // nothing either time: the re-send goes ahead after the wait, which lasts until the
        // request timeout has passed since the submit when that is longer
        for (ago, at_least) in [(121, RESEND_RECHECK_WAIT), (10, SUBMIT_IN_FLIGHT - Duration::from_secs(11))] {
            let (result, journal, creates, pauses) = approved_resend(&format!("send-guard-none-{ago}"), ago, |_, _, _| None);
            result.unwrap();
            assert!(matches!(&journal.0, Some(Phase::Sent(id)) if id == "again"));
            assert_eq!((creates, pauses.len()), (1, 1));
            assert!(pauses[0] >= at_least && pauses[0] <= SUBMIT_IN_FLIGHT, "{pauses:?}");
        }
    }

    #[test]
    fn a_recheck_waits_out_a_submit_that_may_still_be_on_its_way() {
        use std::time::Duration;
        let (wait, window) = (Duration::from_secs(5), Duration::from_secs(30));
        assert_eq!(recheck_delay(100, None, wait, window), wait);
        assert_eq!(recheck_delay(100, Some(90), wait, window), Duration::from_secs(20));
        assert_eq!(recheck_delay(100, Some(40), wait, window), wait, "long gone");
        assert_eq!(recheck_delay(100, Some(1_000), wait, window), window, "a clock that went back waits one window at most");
    }

    #[test]
    fn a_late_receipt_retires_only_an_unmodified_backup_with_a_surviving_sent_copy() {
        for (account, sent_exists, edited_backup) in [
            ("sent-exists", true, false), ("lost-sent", false, false), ("edited-backup", true, true)
        ] {
            let backup = json!({"id": "backup", "mailboxIds": {"drafts": true}, "keywords": {"$draft": true}, "blobId": "old"});
            let mut current = backup.clone();
            if edited_backup { current["blobId"] = json!("new"); }
            let destroyed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let removed = destroyed.clone();
            let client = Client::fake("https://unconfirmed-backup.example.test", account, &[], move |calls| {
                let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
                Ok(vec![match method {
                    "EmailSubmission/query" => json!([method, {"ids": ["late"]}, tag]),
                    "EmailSubmission/get" if tag != "state" =>
                        json!([method, {"list": [{"id": "late", "emailId": "copy", "undoStatus": "final"}]}, tag]),
                    "Email/get" if args["ids"] == json!(["backup"]) =>
                        json!([method, {"state": "fresh", "list": [current]}, tag]),
                    "Email/get" if args["ids"] == json!(["copy"]) => json!([method, {"state": "fresh",
                        "list": if sent_exists { json!([{"id": "copy", "keywords": {}}]) } else { json!([]) }
                    }, tag]),
                    "Email/set" => {
                        assert_eq!(args["ifInState"], "fresh");
                        assert_eq!(args["destroy"], json!(["backup"]));
                        removed.store(true, std::sync::atomic::Ordering::Relaxed);
                        json!([method, {"destroyed": ["backup"]}, tag])
                    }
                    _ => composition_reply(method, tag).unwrap(),
                }])
            });
            let outgoing = Outgoing { operation_scope: Some("backup-cleanup".into()), ..Default::default() };
            let mut op = Operation::open(&client, "send", &outgoing, None).unwrap();
            op.backup = Some(backup);
            op.unconfirmed = true;
            op.begin(Phase::Submit("copy".into()), Some("initial".into())).unwrap();
            drop(op);
            assert!(matches!(client.recovered_send(&outgoing).unwrap(), RecoveredSend::Sent { same_content: true }));
            assert_eq!(destroyed.load(std::sync::atomic::Ordering::Relaxed), sent_exists && !edited_backup);
        }
    }

    #[test]
    fn a_canceled_submission_releases_the_check_and_adopts_the_draft() {
        let client = Client::fake("https://submit-canceled.example.test", "a", &[], |calls| {
            let (method, tag) = (calls[0][0].as_str().unwrap(), &calls[0][2]);
            Ok(vec![match method {
                "EmailSubmission/get" if tag == "state" => json!([method, {"state":"initial","list":[]}, tag]),
                "EmailSubmission/query" => json!([method, {"ids":["sub"]}, tag]),
                "EmailSubmission/get" => json!([method, {"list":[{"id":"sub","emailId":"copy","undoStatus":"canceled"}]}, tag]),
                "Email/query" => json!([method, {"ids":[]}, tag]),
                "Email/get" => json!([method, {"state":"fresh","list":[{"id":"copy","keywords":{"$draft":true}}]}, tag]),
                _ => panic!("a canceled submission never retries automatically: {method}"),
            }])
        });
        let outgoing = Outgoing { operation_scope: Some("canceled-submit".into()), ..Default::default() };
        let mut op = Operation::open(&client, "send", &outgoing, None).unwrap();
        op.begin(Phase::Submit("copy".into()), Some("initial".into())).unwrap();
        drop(op);
        let mut adopted = None;
        assert!(client.send_message_with_draft(&outgoing, &mut adopted).unwrap_err().contains("confirmed that the submission was canceled"));
        assert_eq!(adopted.as_deref(), Some("copy"));
        assert!(matches!(client.recovered_send(&outgoing).unwrap(), RecoveredSend::Draft(id) if id == "copy"));
    }

    #[test]
    fn canceling_remaining_delivery_does_not_erase_an_acknowledged_recipient() {
        let client = Client::fake("https://partial-delivery.example.test", "mail", &[], |calls| {
            let (method, tag) = (calls[0][0].as_str().unwrap(), &calls[0][2]);
            Ok(vec![match method {
                "EmailSubmission/query" => json!([method, {"ids":["sub"]}, tag]),
                "EmailSubmission/get" => json!([method, {"list":[{"id":"sub","emailId":"copy","undoStatus":"canceled",
                    "deliveryStatus":{"recipient@example.test":{"delivered":"yes"}}}]}, tag]),
                _ => panic!("unexpected lookup {method}"),
            }])
        });
        assert!(matches!(client.operation_submission("mail", &["copy".into()]).unwrap(),
            SubmissionRecord::Accepted(id) if id == "sub"));
    }

    #[test]
    fn an_oversized_local_create_leaves_the_next_save_free_to_create() {
        let client = Client::fake("https://local-rejection.example.test", "a", &[], |calls| {
            let call = &calls[0];
            let method = call[0].as_str().unwrap();
            let tag = &call[2];
            if method == "Email/set" {
                assert_eq!(call[1]["create"]["d"]["bodyValues"]["t"]["value"], "Short");
                return Ok(vec![json!([method, {"created": {"d": {"id": "small-draft"}}}, tag])]);
            }
            Ok(vec![composition_reply(method, tag).unwrap()])
        });
        let mut session = client.session_snapshot();
        session["capabilities"]["urn:ietf:params:jmap:core"]["maxSizeRequest"] = json!(1600);
        client.set_live_session(session);
        let mut outgoing = Outgoing { operation_scope: Some("oversize-test".into()), text: "x".repeat(4000), ..Default::default() };
        assert!(client.save_draft(&outgoing, None, &Default::default()).unwrap_err().contains("larger"));
        outgoing.text = "Short".into();
        assert_eq!(client.save_draft(&outgoing, None, &Default::default()).unwrap(), "small-draft");
    }

    #[test]
    fn a_reconciled_create_retires_only_the_journaled_original_version() {
        for changed in [false, true] {
            let destroyed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let removal = destroyed.clone();
            let account = if changed { "changed" } else { "same" };
            let client = Client::fake("https://retirement-journal.example.test", account, &[], move |calls| {
                let args = &calls[0][1];
                let tag = &calls[0][2];
                Ok(vec![match calls[0][0].as_str().unwrap() {
                    "Email/query" => json!(["Email/query", {"ids": ["new"]}, tag]),
                    "Email/get" if args["ids"] == json!(["new"]) => json!(["Email/get", {"state": "fresh", "list": [
                        {"id": "new", "messageId": ["reconciled@example.test"], "keywords": {"$draft": true}}
                    ]}, tag]),
                    "Email/get" => json!(["Email/get", {"state": "fresh", "list": [
                        {"id": "original", "keywords": {"$draft": true}, "mailboxIds": {"drafts": true},
                            "blobId": if changed { "external-edit" } else { "old-blob" }}
                    ]}, tag]),
                    "Email/set" => {
                        assert!(!changed);
                        assert_eq!(args["ifInState"], "fresh");
                        assert_eq!(args["destroy"], json!(["original"]));
                        removal.store(true, std::sync::atomic::Ordering::Relaxed);
                        json!(["Email/set", {"destroyed": ["original"]}, tag])
                    }
                    other => panic!("unexpected {other}"),
                }])
            });
            let outgoing = Outgoing { subject: "Recovered draft".into(), ..Default::default() };
            let mut op = Operation::open(&client, "draft", &outgoing, Some("original")).unwrap();
            op.original = Some(json!({"id": "original", "keywords": {"$draft": true},
                "mailboxIds": {"drafts": true}, "blobId": "old-blob"}));
            op.message_id = "reconciled@example.test".into();
            op.record(Phase::Create).unwrap();
            drop(op);
            assert_eq!(client.save_draft(&outgoing, Some("original"), &Default::default()).unwrap(), "new");
            assert_eq!(destroyed.load(std::sync::atomic::Ordering::Relaxed), !changed);
        }
    }

    #[test]
    fn a_definite_refusal_cleans_up_only_the_unchanged_temporary_copy() {
        for (kind, message) in [
            ("forbidden", "permission"),
            ("invalidRecipients", "recipients are invalid"),
            ("rateLimit", "Too many messages"),
            ("forbiddenFrom", "may not send from"),
            ("tooLarge", "too large"),
        ] {
            assert_submission_refusal(kind, message, false);
        }
        assert_submission_refusal("invalidRecipients", "recipients are invalid", true);
    }

    fn assert_submission_refusal(kind: &'static str, message: &str, modified_copy: bool) {
        let requests = std::sync::atomic::AtomicUsize::new(0);
        let copy_destroys = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destroys = copy_destroys.clone();
        let account = format!("{kind}-{modified_copy}");
        let client = Client::fake("https://send-refused.example.test", &account, &[], move |calls| {
            let call = &calls[0];
            let method = call[0].as_str().unwrap();
            let tag = &call[2];
            let args = &call[1];
            Ok(vec![match method {
                "Email/get" if tag != "state" => {
                    let id = args["ids"][0].as_str().unwrap();
                    let state = if requests.load(std::sync::atomic::Ordering::Relaxed) > 0 { "s3" }
                        else if id == "temporary" { "mail-arrived-after-create" } else { "s2" };
                    let blob = if modified_copy && id == "temporary" && state == "s3" { "edited" } else { id };
                    json!([method, {"state": state, "list": [{"id": id, "keywords": {"$draft": true},
                        "mailboxIds": {"drafts": true}, "blobId": blob}]}, tag])
                }
                "Email/set" if args["create"].is_object() => json!([method, {"newState": "s2", "created": {"d": {"id": "temporary"}}}, tag]),
                "EmailSubmission/set" if requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 =>
                    json!([method, {"notCreated": {"s": {"type": kind}}}, tag]),
                "EmailSubmission/set" => json!([method, {"created": {"s": {"id": "submitted"}}}, tag]),
                "Email/set" => {
                    assert_eq!(args["ifInState"], "s3", "the write uses the fresh state");
                    let destroyed = if requests.load(std::sync::atomic::Ordering::Relaxed) == 1 { "temporary" } else { "original" };
                    assert_eq!(args["destroy"], json!([destroyed]));
                    if destroyed == "temporary" { destroys.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
                    json!([method, {"destroyed": [destroyed]}, tag])
                }
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let outgoing = Outgoing { to: "bob@example.test".into(), replaces_draft: Some("original".into()),
            subject: "Explicitly refused".into(), ..Default::default() };
        assert!(client.send_message(&outgoing).unwrap_err().contains(message));
        assert_eq!(copy_destroys.load(std::sync::atomic::Ordering::Relaxed), usize::from(!modified_copy));
        assert_eq!(client.send_message(&outgoing).unwrap(), None);
    }

    #[test]
    fn an_unscoped_send_drops_a_deleted_saved_copy_and_clears_a_refusal() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let sent = Arc::new(AtomicUsize::new(0));
        let submissions = sent.clone();
        let created = AtomicUsize::new(0);
        let origin = crate::assistant::tools::mail::MessageId { login:"assistant-origin".into(), account:"a".into(), id:"quoted".into() };
        let observed = origin.clone();
        let client = Client::fake("https://refused-unscoped.example.test", "a", &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            Ok(vec![match method {
                "Email/get" if args["ids"] == json!(["deleted"]) => json!([method, {"state":"fresh","list":[]}, tag]),
                "Email/get" if tag != "state" => {
                    let id = args["ids"][0].as_str().unwrap();
                    json!([method, {"state":"fresh","list":[{"id":id,"mailboxIds":{"drafts":true},"keywords":{"$draft":true}}]}, tag])
                }
                "Email/set" if args["create"].is_object() => {
                    let request = args["create"]["d"]["messageId"][0].as_str().unwrap();
                    assert!(crate::assistant::draft_origins::pending_origin(request, &observed));
                    let id = format!("copy-{}", created.fetch_add(1, Ordering::Relaxed));
                    json!([method, {"created":{"d":{"id":id}}}, tag])
                }
                "Email/set" => json!([method, {"destroyed":args["destroy"]}, tag]),
                "EmailSubmission/set" => {
                    let attempt = submissions.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(args["create"]["s"]["emailId"], format!("copy-{attempt}"));
                    if attempt == 0 { json!([method, {"notCreated":{"s":{"type":"rateLimit"}}}, tag]) }
                    else { json!([method, {"created":{"s":{"id":"submitted"}}}, tag]) }
                }
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let outgoing = Outgoing { to: "list@example.test".into(), subject: "unsubscribe".into(), assistant_origins: vec![origin.clone()], ..Default::default() };
        let mut op = Operation::open(&client, "send", &outgoing, None).unwrap();
        op.record(Phase::Saved("deleted".into())).unwrap();
        drop(op);
        assert!(client.send_message(&outgoing).is_err());
        assert!(Operation::open(&client, "send", &outgoing, None).unwrap().phase.is_none());
        assert_eq!(crate::assistant::draft_origins::with_write_fault(|| client.send_message(&outgoing)).unwrap(), None);
        assert_eq!(sent.load(Ordering::Relaxed), 2);
        let sent = crate::assistant::tools::mail::MessageId { login:client.login_key().into(), account:"a".into(), id:"copy-1".into() };
        assert_eq!(crate::assistant::draft_origins::cached(&sent), vec![origin]);
    }

    #[test]
    fn recovery_after_a_lost_send_copy_reply_cleans_the_temporary_draft() {
        let original = json!({"id":"original","mailboxIds":{"drafts":true},"keywords":{"$draft":true}});
        let server_original = original.clone();
        let client = Client::fake("https://recover-temporary.example.test", "a", &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            Ok(vec![match method {
                "Email/query" => json!([method, {"ids":["temporary"]}, tag]),
                "Email/get" if args["ids"] == json!(["temporary"]) => json!([method, {"state":"fresh","list":[
                    {"id":"temporary","mailboxIds":{"drafts":true},"keywords":{"$draft":true},
                     "messageId":["lost-create@example.test"],"blobId":"temporary"}
                ]}, tag]),
                "Email/get" if args["ids"] == json!(["original"]) =>
                    json!([method, {"state":"fresh","list":[server_original]}, tag]),
                "Email/set" => {
                    assert_eq!(args["ifInState"], "fresh");
                    assert_eq!(args["destroy"], json!(["temporary"]));
                    json!([method, {"destroyed":["temporary"]}, tag])
                }
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let outgoing = Outgoing { replaces_draft: Some("original".into()),
            operation_scope: Some("recover-send-copy".into()), ..Default::default() };
        let mut op = Operation::open(&client, "send", &outgoing, Some("original")).unwrap();
        op.original = Some(original);
        op.message_id = "lost-create@example.test".into();
        op.begin(Phase::Create, Some("before-create".into())).unwrap();
        drop(op);
        assert!(matches!(client.recovered_send(&outgoing).unwrap(), RecoveredSend::None));
        assert!(Operation::open(&client, "send", &outgoing, Some("original")).unwrap().phase.is_none());
    }

    #[test]
    fn refused_send_retries_cleanup_before_creating_a_replacement_copy() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let writes = Arc::new(AtomicUsize::new(0));
        let creates = writes.clone();
        let submits = AtomicUsize::new(0);
        let copy_reads = AtomicUsize::new(0);
        let copy_deletes = AtomicUsize::new(0);
        let client = Client::fake("https://retry-send-cleanup.example.test", "a", &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            Ok(vec![match method {
                "Email/get" if tag != "state" => {
                    let id = args["ids"][0].as_str().unwrap();
                    if id == "copy-0" && copy_reads.fetch_add(1, Ordering::Relaxed) == 1 {
                        return Err("Could not read after refusal".into());
                    }
                    json!([method, {"state":"fresh","list":[{"id":id,"mailboxIds":{"drafts":true},
                        "keywords":{"$draft":true},"blobId":id}]}, tag])
                }
                "Email/set" if args["create"].is_object() => {
                    let id = format!("copy-{}", creates.fetch_add(1, Ordering::Relaxed));
                    json!([method, {"newState":"previous","created":{"d":{"id":id}}}, tag])
                }
                "Email/set" if args["destroy"] == json!(["copy-0"]) => {
                    assert_eq!(args["ifInState"], "fresh");
                    assert_eq!(creates.load(Ordering::Relaxed), 1);
                    if copy_deletes.fetch_add(1, Ordering::Relaxed) == 0 { json!(["error", {"type":"stateMismatch"}, tag]) }
                    else { json!([method, {"destroyed":["copy-0"]}, tag]) }
                }
                "Email/set" => json!([method, {"destroyed":args["destroy"]}, tag]),
                "EmailSubmission/set" if submits.fetch_add(1, Ordering::Relaxed) == 0 =>
                    json!([method, {"notCreated":{"s":{"type":"invalidRecipients"}}}, tag]),
                "EmailSubmission/set" => json!([method, {"created":{"s":{"id":"submitted"}}}, tag]),
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let outgoing = Outgoing { to: "bob@example.test".into(), replaces_draft: Some("original".into()),
            operation_scope: Some("cleanup-retry".into()), ..Default::default() };
        assert!(client.send_message(&outgoing).unwrap_err().contains("recipients are invalid"));
        {
            let op = Operation::open(&client, "send", &outgoing, Some("original")).unwrap();
            assert!(matches!(op.phase.as_ref(), Some(Phase::Saved(id)) if id == "copy-0"));
            assert_eq!(op.copy.as_ref().unwrap()["id"], "copy-0");
        }
        assert!(client.send_message(&outgoing).unwrap_err().contains("finish checking"));
        assert_eq!(writes.load(Ordering::Relaxed), 1, "a failed cleanup must not create another copy");
        assert_eq!(client.send_message(&outgoing).unwrap(), None);
        assert_eq!(writes.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_failed_recovery_removal_keeps_the_send_and_separate_draft_journals_for_retry() {
        let created = std::sync::atomic::AtomicBool::new(false);
        let client = Client::fake("https://recovered-cleanup.example.test", "a", &[], move |calls| {
            let (method, tag) = (calls[0][0].as_str().unwrap(), &calls[0][2]);
            Ok(vec![match method {
                "Email/set" => {
                    assert!(!created.swap(true, std::sync::atomic::Ordering::Relaxed));
                    json!([method, {"created": {"d": {"id": "separate"}}}, tag])
                }
                "Email/get" => json!([method, {"state": "saved", "list": [
                    {"id": "separate", "keywords": {"$draft": true}}]}, tag]),
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        let sent = Outgoing { operation_scope: Some("cleanup-test".into()), text: "Earlier".into(), ..Default::default() };
        let edited = Outgoing { text: "Edited".into(), ..sent.clone() };
        let mut operation = Operation::open(&client, "send", &sent, None).unwrap();
        operation.record(Phase::Sent("submitted".into())).unwrap();
        drop(operation);
        assert_eq!(client.save_recovered_edit(&edited, &Default::default()).unwrap(), "separate");
        assert!(client.finish_recovered_send("cleanup-test", |_| Err(std::io::Error::other("file locked"))).is_err());
        assert!(matches!(client.recovered_send(&edited).unwrap(), RecoveredSend::Sent { same_content: false }));
        assert_eq!(client.save_recovered_edit(&edited, &Default::default()).unwrap(), "separate");
        client.finish_recovered_send("cleanup-test", |id| { assert_eq!(id, "cleanup-test"); Ok(()) }).unwrap();
        assert!(matches!(client.recovered_send(&edited).unwrap(), RecoveredSend::None));
    }

    #[test]
    fn a_lost_submission_reply_is_unknown_until_the_email_id_is_reconciled() {
        reconcile_uncertain_submission(None);
    }

    #[test]
    fn ambiguous_submission_errors_keep_the_journal_and_preserve_edited_recovery() {
        reconcile_uncertain_submission(Some("serverPartialFail"));
        reconcile_uncertain_submission(Some("serverFail"));
    }

    fn reconcile_uncertain_submission(method_error: Option<&'static str>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let queries = AtomicUsize::new(0);
        let account = method_error.unwrap_or("transport");
        let client = Client::fake("https://send-lost-reply.example.test", account, &[], move |calls| {
            let call = &calls[0];
            let method = call[0].as_str().unwrap();
            let args = &call[1];
            let tag = &call[2];
            if let Some(reply) = composition_reply(method, tag) { return Ok(vec![reply]); }
            match method {
                "Email/set" if queries.load(Ordering::Relaxed) > 0 => {
                    assert!(args["destroy"].is_null());
                    assert_eq!(args["create"]["d"]["subject"], "Newer text");
                    Ok(vec![json!([method, {"created": {"d": {"id": "separate-draft"}}}, tag])])
                }
                "Email/set" => {
                    assert!(args["create"]["d"]["messageId"][0].is_string());
                    Ok(vec![json!([method, {"created": {"d": {"id": "copy"}}}, tag])])
                }
                "Email/get" => Ok(vec![json!([method, {"state":"new","list":[
                    {"id":"copy","mailboxIds":{"drafts":true},"keywords":{"$draft":true},"blobId":"copy"}
                ]}, tag])]),
                "EmailSubmission/set" => {
                    assert_eq!(queries.load(Ordering::Relaxed), 0, "no repeat submission");
                    assert_eq!(args["create"]["s"]["emailId"], "copy");
                    match method_error {
                        Some(kind) => Ok(vec![json!(["error", {"type": kind}, tag])]),
                        None => Err("The request timed out.".into()),
                    }
                }
                "EmailSubmission/query" => {
                    assert_eq!(args["filter"], json!({"emailIds": ["copy"]}));
                    let ids = if queries.fetch_add(1, Ordering::Relaxed) == 0 { json!([]) } else { json!(["sub"]) };
                    Ok(vec![json!([method, {"ids": ids}, tag])])
                }
                "EmailSubmission/get" => Ok(vec![json!([method, {"list": [{"id": "sub", "emailId": "copy", "undoStatus": "final"}]}, tag])]),
                _ => panic!("unexpected {method}"),
            }
        });
        let outgoing = Outgoing { to: "bob@example.test".into(), subject: "Lost send acknowledgement".into(),
            operation_scope: Some("test-lost-submission".into()), ..Default::default() };
        assert_eq!(client.send_message(&outgoing).unwrap_err(), SEND_UNKNOWN);
        if method_error.is_some() {
            let edited = Outgoing { subject: "Newer text".into(), ..outgoing.clone() };
            assert!(matches!(client.recovered_send(&edited).unwrap(), RecoveredSend::Sent { same_content: false }));
            assert_eq!(client.save_recovered_edit(&edited, &Default::default()).unwrap(), "separate-draft");
            assert!(matches!(client.recovered_send(&edited).unwrap(), RecoveredSend::Sent { same_content: false }));
        } else {
            assert_eq!(client.send_message(&outgoing).unwrap(), None);
        }
        assert!(matches!(client.recovered_send(&outgoing).unwrap(), RecoveredSend::Sent { same_content: true }));
        client.acknowledge_mail_operation("send", "test-lost-submission");
    }

    #[test]
    fn draft_cleanup_retries_per_id_failures_and_keeps_the_current_copy() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let attempts = Arc::new(AtomicUsize::new(0));
        let server = attempts.clone();
        let client = Client::fake("http://example.test", "a", &[], move |calls| {
            let call = &calls[0];
            match call[0].as_str().unwrap() {
                "Email/get" => {
                    assert_eq!(call[1]["ids"], json!(["retired"]));
                    Ok(vec![json!(["Email/get", {"state": "s1", "list": [{"id": "retired", "keywords": {"$draft": true}}]}, "g"])])
                }
                "Email/set" => {
                    assert_eq!(call[1]["destroy"], json!(["retired"]));
                    let body = if server.fetch_add(1, Ordering::Relaxed) == 0 {
                        json!({"notDestroyed": {"retired": {"type": "serverFail"}}})
                    } else {
                        json!({"destroyed": ["retired"]})
                    };
                    Ok(vec![json!(["Email/set", body, call[2]])])
                }
                other => panic!("unexpected test call {other}"),
            }
        });
        client.retire_draft("retired", &json!({"id": "retired", "keywords": {"$draft": true}}));
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
        let queued = Instant::now() - RETIRED_DRAFT_TTL;
        client.retired_drafts.lock().unwrap().get_mut("a").unwrap().insert("expired".into(), (queued, Value::Null));
        client.retry_retired_drafts("new", &ProtectedDrafts::new(HashSet::from(["retired".into()])));
        assert!(client.retired_drafts.lock().unwrap()["a"].contains_key("retired"));
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
        client.retry_retired_drafts("new", &ProtectedDrafts::default());
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
        client.retry_retired_drafts("newer", &ProtectedDrafts::default());
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_queued_retirement_for_this_save_retries_after_its_replacement_is_acknowledged() {
        let client = Client::fake("https://retry-replaced.example.test", "a", &[], |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            Ok(vec![match method {
                "Email/get" => json!([method, {"state": "fresh", "list": [
                    {"id": "replaced", "mailboxIds": {"drafts": true}, "keywords": {"$draft": true}, "blobId": "old"}
                ]}, tag]),
                "Email/set" if args["create"].is_object() => json!([method, {"newState": "created",
                    "created": {"d": {"id": "replacement"}}}, tag]),
                "Email/set" if args["ifInState"] == "created" => json!(["error", {"type": "stateMismatch"}, tag]),
                "Email/set" => {
                    assert_eq!(args["ifInState"], "fresh");
                    assert_eq!(args["destroy"], json!(["replaced"]));
                    json!([method, {"destroyed": ["replaced"]}, tag])
                }
                _ => composition_reply(method, tag).unwrap(),
            }])
        });
        client.defer_retirement("replaced", Instant::now());
        assert_eq!(client.save_draft(&Outgoing::default(), Some("replaced"), &Default::default()).unwrap(), "replacement");
        assert!(!client.retired_drafts.lock().unwrap().contains_key("a"));
    }

    #[test]
    fn a_draft_opened_during_the_retry_read_is_not_destroyed() {
        let protected = Arc::new(ProtectedDrafts::default());
        let opened = protected.clone();
        let c = Client::fake("http://example.test", "a", &[], move |calls| {
            assert_eq!(calls[0][0], "Email/get", "the newly protected draft must survive");
            opened.lock().unwrap().insert("opened".into());
            Ok(vec![json!(["Email/get", {"state": "s1", "list": [{"id": "opened", "keywords": {"$draft": true}}]}, "g"])])
        });
        c.queue_retirement("opened", Instant::now(), json!({"id": "opened", "keywords": {"$draft": true}}));
        c.retry_retired_drafts("new", &protected);
        assert!(c.retired_drafts.lock().unwrap()["a"].contains_key("opened"));
    }

    #[test]
    fn a_probe_without_credentials_accepts_a_jmap_server_only() {
        let session = json!({"capabilities": {"urn:ietf:params:jmap:core": {}}});
        use ProbeEvidence::{Challenge, Session};
        let path = "/.well-known/jmap";
        assert_eq!(probe_verdict(path, 401, Some("Basic realm=\"x\""), None), Some(Challenge));
        assert_eq!(probe_verdict(path, 401, Some("bearer"), None), Some(Challenge));
        assert_eq!(probe_verdict(path, 401, None, None), None);
        assert_eq!(probe_verdict(path, 401, Some("Negotiate"), None), None);
        assert_eq!(probe_verdict(path, 401, Some("Digest realm=\"test, Basic\""), None), None);
        assert_eq!(probe_verdict(path, 401, Some("Basicity"), None), None);
        assert_eq!(probe_verdict(path, 401, Some("Negotiate, bEaReR realm=\"jmap\""), None), Some(Challenge));
        assert_eq!(probe_verdict(path, 200, None, Some(&session)), Some(Session));
        assert_eq!(probe_verdict(path, 401, None, Some(&session)), Some(Session));
        assert_eq!(probe_verdict("/jmap/session", 401, Some("Basic"), None), Some(Session));
        assert_eq!(probe_verdict("/login", 401, Some("Basic"), None), None);
        assert_eq!(probe_verdict(path, 200, None, Some(&json!({"hello": 1}))), None);
        assert_eq!(probe_verdict(path, 404, Some("Basic"), None), None);
    }

    #[test]
    fn discovery_request_has_no_credentials() {
        let http = http_client(Some(std::time::Duration::from_secs(2))).unwrap();
        let request = probe_request(&http, "https://mail.example.com:8443/.well-known/jmap", std::time::Duration::from_secs(1)).build().unwrap();
        assert_eq!(request.method(), reqwest::Method::GET);
        assert_eq!(request.url().port(), Some(8443));
        assert_eq!(request.headers().len(), 1);
        assert_eq!(request.headers()[reqwest::header::ACCEPT], "application/json");
        assert!(request.body().is_none());
        assert!(request.url().username().is_empty() && request.url().password().is_none());
    }

    #[test]
    fn credentials_go_only_to_an_https_api_on_the_servers_own_domain() {
        let b = "https://mail.example.com";
        assert!(api_url_ok(b, "https://mail.example.com/jmap/").is_ok());
        assert!(api_url_ok(b, "https://jmap.example.com/api").is_err(), "another host, same domain");
        assert!(api_url_ok(b, "https://mail.example.com:8443/api").is_err(), "another port");
        assert!(api_url_ok(b, "https://mail.example.com:443/api").is_ok(), "the default port spelled out");
        assert!(api_url_ok("https://mail.example.co.uk", "https://evil.co.uk/api").is_err());
        assert!(api_url_ok("https://alice.github.io", "https://bob.github.io/api").is_err());
        assert!(api_url_ok(b, "http://mail.example.com/jmap/").unwrap_err().contains("not https"));
        assert!(api_url_ok(b, "https://evil.test/jmap/").unwrap_err().contains("not the server's own"));
        assert!(api_url_ok(b, "https://example.com.evil.test/x").is_err());
        assert!(api_url_ok("http://127.0.0.1:8080", "http://127.0.0.1:8080/api").is_ok(), "a test server on this computer");
        assert!(api_url_ok("http://127.0.0.1:8080", "http://10.0.0.5/api").is_err());
    }

    #[test]
    fn a_host_is_https_unless_it_says_http_exactly() {
        assert_eq!(normalize_base("example.com/"), "https://example.com");
        assert_eq!(normalize_base("HTTP://localhost:8080"), "HTTP://localhost:8080");
        assert_eq!(normalize_base("http:mail.example.com"), "https://http:mail.example.com");
        assert_eq!(normalize_base("httpbin.example.com"), "https://httpbin.example.com");
    }

    #[test]
    fn a_cleared_password_is_rejected_without_a_request() {
        let e = cleared_password_rejection(&json!({"kind": "password", "user": "a", "pass": ""})).unwrap();
        assert!(auth_rejected(&e));
        assert!(e.starts_with("Wrong username or password"), "{e}");
        assert!(e.contains("can no longer sign in on its own") && e.contains("app password"), "{e}");
        assert!(!e.contains("when two-step sign-in was turned on"), "the cause is not named: {e}");
        assert!(cleared_password_rejection(&json!({"kind": "password", "pass": "x"})).is_none());
        assert!(cleared_password_rejection(&json!({"kind": "oauth", "refresh": "r"})).is_none());
    }

    #[test]
    fn a_401_is_retried_only_when_the_header_changed() {
        assert!(retry_after_401("Basic old", "Basic new"));
        assert!(!retry_after_401("Basic same", "Basic same"));
    }

    #[test]
    fn basic_header_is_read_back() {
        let h = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("ann@example.test:pa:ss$123456"));
        assert_eq!(basic_credentials(&h), Some(("ann@example.test".into(), "pa:ss$123456".into())));
        assert_eq!(basic_credentials("Bearer abc"), None);
        assert_eq!(basic_credentials("Basic !!!"), None);
    }

    /// v31-xacct round 4: a reply whose answered message's attachments were not copied in keeps
    /// that mark in its saved draft (a private header, read back when the draft is opened again);
    /// what a send builds never carries it.
    #[test]
    fn a_drafts_missing_attachments_mark_is_kept_and_never_sent() {
        let seen: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
        let s2 = seen.clone();
        let c = Client::fake("https://mail.example.test", "A", &[], move |calls| {
            let mut out = vec![];
            for call in calls.as_array().cloned().unwrap_or_default() {
                s2.lock().unwrap().push(call.clone());
                out.push(match call[0].as_str().unwrap_or("") {
                    "Identity/get" => json!(["Identity/get", {"list": [{"id": "i1", "email": "ann@example.test", "name": "Ann"}]}, call[2]]),
                    "Mailbox/get" => json!(["Mailbox/get", {"list": [{"id": "dr", "role": "drafts", "name": "Drafts"}], "state": "s"}, call[2]]),
                    "Email/get" => json!(["Email/get", {"state":"s","list":[]}, call[2]]),
                    _ => json!([call[0], {"created": {"d": {"id": "D1"}}}, call[2]]),
                });
            }
            Ok(out)
        });
        let o = Outgoing { from: "ann@example.test".into(), to: "bob@example.test".into(), subject: "Re: plan".into(), text: "Here.".into(),
            missing_attachments: Some("plan.pdf: no\r\nanswer".into()), ..Default::default() };
        assert_eq!(c.save_draft(&o, None, &Default::default()).unwrap(), "D1");
        let calls = seen.lock().unwrap().clone();
        let set = calls.iter().find(|x| x[0] == "Email/set").expect("the draft written");
        let email = &set[1]["create"]["d"];
        assert_eq!(email[format!("header:{MISSING_HEADER}:asText")], "1", "only that it is there: the reason stays here");
        assert!(!email.to_string().contains("plan.pdf"), "no file name leaves the machine");
        // what reading the draft back gives
        let back = json!({"headers": [{"name": "Subject", "value": "Re: plan"}, {"name": MISSING_HEADER, "value": " 1"}]});
        assert_eq!(crate::compose::missing_mark(&back).as_deref(), Some(crate::compose::MISSING_AGAIN));
        assert_eq!(crate::compose::missing_mark(&json!({"headers": [{"name": "Subject", "value": "x"}]})), None);
        // a send's message: no mark
        let sent = build_email_object(&o, &json!({"id": "i1", "email": "ann@example.test"}), "dr", true, "ann@example.test").unwrap();
        assert!(sent.as_object().unwrap().keys().all(|k| !k.contains(MISSING_HEADER)), "{sent}");
    }

    #[test]
    fn reschedule_fallback_order() {
        use RescheduleFallback::*;
        assert_eq!(reschedule_fallbacks(Some(10_000), 0), vec![Recreate(10_000), RestoreDraft]);
        // the old time has passed (or is about to): straight back to Drafts
        assert_eq!(reschedule_fallbacks(Some(10_000), 10_000), vec![RestoreDraft]);
        assert_eq!(reschedule_fallbacks(None, 0), vec![RestoreDraft]);
    }

    #[test]
    fn a_cancel_whose_drafts_move_fails_keeps_the_record_and_retry_only_moves() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        let move_fails = Arc::new(AtomicBool::new(true));
        let fails = move_fails.clone();
        let c = Client::fake("https://cancel-move.example.test", "a", &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            if let Some(r) = composition_reply(method, tag) { return Ok(vec![r]); }
            let kind = match method {
                "EmailSubmission/set" if args["destroy"].is_array() => "destroy",
                "EmailSubmission/set" => "cancel",
                "EmailSubmission/get" => "get",
                "Email/set" => "move",
                _ => panic!("unexpected {method}"),
            };
            log.lock().unwrap().push(kind.into());
            Ok(vec![match kind {
                "cancel" => json!([method, {"updated": {"sub": null}}, tag]),
                "get" => json!([method, {"list": [{"id": "sub", "emailId": "mail", "undoStatus": "canceled"}]}, tag]),
                "move" if fails.load(Ordering::Relaxed) => json!([method, {"notUpdated": {"mail": {"type": "forbidden"}}}, tag]),
                "move" => json!([method, {"updated": {"mail": null}}, tag]),
                _ => json!([method, {"destroyed": ["sub"]}, tag]),
            }])
        });
        assert_eq!(c.cancel_submission("sub").unwrap_err(), DRAFTS_RESTORE_FAILED);
        assert!(!seen.lock().unwrap().contains(&"destroy".to_string()), "the canceled record stays for Retry");
        seen.lock().unwrap().clear();
        move_fails.store(false, Ordering::Relaxed);
        let back = c.restore_canceled_submission("sub").unwrap().unwrap();
        assert_eq!((back.account.as_str(), back.id.as_str()), ("a", "mail"));
        assert_eq!(*seen.lock().unwrap(), ["get", "move", "destroy"], "Retry does not cancel again");
    }

    /// How the fake server answers each create of a reschedule, in order (the last repeats).
    #[derive(Clone, Copy, Debug)]
    enum CreateAnswer { Made, Lost, Refused, ServerFail, Mismatch, Unavailable }
    /// How it answers each check for a live submission, in order (the last repeats).
    #[derive(Clone, Copy, Debug)]
    enum CheckAnswer { Pending, None, OnlyCanceled, Fails, Short }

    /// Reschedules held submission `sub` of email `mail` (held for two hours) to five hours
    /// ahead against a fake server; the result and the calls made, by kind.
    fn reschedule_against(creates: &[CreateAnswer], checks: &[CheckAnswer]) -> (R<String>, Vec<String>) {
        reschedule_world(creates, checks, CancelAnswer::Applied, true)
    }

    /// How the fake server answers the cancel: applied; reply lost after it applied (re-reads
    /// as canceled); reply lost without applying (re-reads as pending); reply lost and the re-read fails.
    #[derive(Clone, Copy)]
    enum CancelAnswer { Applied, LostApplied, LostNotApplied, LostUnreadable }

    fn reschedule_world(creates: &[CreateAnswer], checks: &[CheckAnswer], cancel: CancelAnswer, restore_ok: bool) -> (R<String>, Vec<String>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cancel_done = AtomicUsize::new(0);
        let calls_seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = calls_seen.clone();
        let (creates, checks) = (creates.to_vec(), checks.to_vec());
        let (made, looked) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let new_at = chrono::Utc::now() + chrono::Duration::hours(5);
        let c = Client::fake("https://reschedule.example.test", "a", &[], move |calls| {
            let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
            if let Some(r) = composition_reply(method, tag) { return Ok(vec![r]); }
            let kind = match method {
                "EmailSubmission/set" if args["create"].is_object() => "create",
                "EmailSubmission/set" if args["destroy"].is_array() => "destroy",
                "EmailSubmission/set" => "cancel",
                "EmailSubmission/get" if args["ids"] == json!(["sub"]) => "get",
                "EmailSubmission/get" => "check-get",
                "EmailSubmission/query" => "check",
                "Email/set" => "restore",
                _ => panic!("unexpected {method}"),
            };
            seen.lock().unwrap().push(kind.into());
            fn nth<T: Copy>(list: &[T], n: usize) -> T { list[n.min(list.len() - 1)] }
            Ok(vec![match kind {
                "get" if cancel_done.load(Ordering::Relaxed) == 2 && matches!(cancel, CancelAnswer::LostUnreadable) => return Err("Connection lost.".into()),
                "get" if cancel_done.load(Ordering::Relaxed) == 2 => json!([method, {"state": "reread", "list": [{"id": "sub", "emailId": "mail",
                    "undoStatus": if matches!(cancel, CancelAnswer::LostApplied) { "canceled" } else { "pending" }}]}, tag]),
                "get" => json!([method, {"list": [{"id": "sub", "emailId": "mail", "identityId": "identity",
                    "undoStatus": "pending", "sendAt": (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339(),
                    "envelope": {"mailFrom": {"email": "ann@example.test"}, "rcptTo": [{"email": "bob@example.test"}]}}]}, tag]),
                "cancel" if !matches!(cancel, CancelAnswer::Applied) => { cancel_done.store(2, Ordering::Relaxed); return Err("The request timed out.".into()) }
                "cancel" => json!([method, {"updated": {"sub": null}, "newState": "after-cancel"}, tag]),
                "create" => {
                    let state_ok = cancel_done.load(Ordering::Relaxed) == 2;
                    assert_eq!(args["ifInState"], if state_ok { "reread" } else { "after-cancel" }, "every create names the state after the cancel");
                    match nth(&creates, made.fetch_add(1, Ordering::Relaxed)) {
                        CreateAnswer::Made => json!([method, {"created": {"n": {"id": "again"}}}, tag]),
                        CreateAnswer::Lost => return Err("The request timed out.".into()),
                        CreateAnswer::Refused => json!([method, {"notCreated": {"n": {"type": "forbiddenToSend"}}}, tag]),
                        CreateAnswer::ServerFail => json!(["error", {"type": "serverFail"}, tag]),
                        CreateAnswer::Mismatch => json!(["error", {"type": "stateMismatch"}, tag]),
                        CreateAnswer::Unavailable => return Err(r#"HTTP 503 {"type":"urn:ietf:params:jmap:error:serverUnavailable","status":503}"#.into()),
                    }
                }
                "check" => {
                    assert_eq!(args["filter"], json!({"emailIds": ["mail"]}));
                    let ids = match nth(&checks, looked.load(Ordering::Relaxed)) {
                        CheckAnswer::Pending | CheckAnswer::Short => json!(["sub", "made"]),
                        CheckAnswer::None => json!(["sub"]),
                        CheckAnswer::OnlyCanceled => json!(["sub", "older"]),
                        CheckAnswer::Fails => { looked.fetch_add(1, Ordering::Relaxed); return Err("Connection lost.".into()) }
                    };
                    if ids == json!(["sub"]) { looked.fetch_add(1, Ordering::Relaxed); }
                    json!([method, {"ids": ids, "total": ids.as_array().unwrap().len()}, tag])
                }
                "check-get" => {
                    let list = match nth(&checks, looked.fetch_add(1, Ordering::Relaxed)) {
                        CheckAnswer::Pending => json!([{"id": "made", "emailId": "mail", "undoStatus": "pending", "sendAt": new_at.to_rfc3339()}]),
                        CheckAnswer::OnlyCanceled => json!([{"id": "older", "emailId": "mail", "undoStatus": "canceled"}]),
                        _ => json!([]),
                    };
                    json!([method, {"list": list}, tag])
                }
                "destroy" => json!([method, {"destroyed": ["sub"]}, tag]),
                _ if !restore_ok => json!([method, {"notUpdated": {"mail": {"type": "forbidden"}}}, tag]),
                _ => json!([method, {"updated": {"mail": null}}, tag]),
            }])
        });
        c.set_live_session(json!({"apiUrl": "https://reschedule.example.test/jmap/", "state": "s0",
            "primaryAccounts": {"urn:ietf:params:jmap:mail": "a"},
            "capabilities": {"urn:ietf:params:jmap:submission": {"maxDelayedSend": 86400, "submissionExtensions": {"FUTURERELEASE": []}}}}));
        let res = c.reschedule_submission("sub", new_at.timestamp_millis());
        let calls = calls_seen.lock().unwrap().clone();
        (res, calls)
    }

    use CreateAnswer as Create;
    use CheckAnswer as Check;

    #[test]
    fn a_lost_cancel_reply_is_re_read_before_anything_else() {
        // applied: carry on and reschedule
        let (res, calls) = reschedule_world(&[Create::Made], &[Check::None], CancelAnswer::LostApplied, true);
        assert_eq!(res.unwrap(), "again");
        assert_eq!(calls, ["get", "cancel", "get", "create", "destroy"]);
        // not applied: still scheduled, nothing created or moved
        let (res, calls) = reschedule_world(&[Create::Made], &[Check::None], CancelAnswer::LostNotApplied, true);
        assert!(res.unwrap_err().ends_with("The message is still scheduled."));
        assert_eq!(calls, ["get", "cancel", "get"]);
        // cannot be read: unknown, nothing else changed
        let (res, calls) = reschedule_world(&[Create::Made], &[Check::None], CancelAnswer::LostUnreadable, true);
        assert_eq!(res.unwrap_err(), CANCEL_UNKNOWN);
        assert_eq!(calls, ["get", "cancel", "get"]);
        // applied, then refused and Drafts works: never stranded
        let (res, calls) = reschedule_world(&[Create::Refused], &[Check::None], CancelAnswer::LostApplied, true);
        assert!(res.unwrap_err().ends_with("back in Drafts."));
        assert!(calls.contains(&"restore".to_string()));
    }

    #[test]
    fn the_check_after_an_unanswered_cancel_reports_the_old_sends_status() {
        for (answer, want) in [(json!([{"id": "sub", "undoStatus": "pending"}]), Some("pending")),
                               (json!([{"id": "sub", "undoStatus": "canceled"}]), Some("canceled")),
                               (json!([{"id": "sub", "undoStatus": "final"}]), Some("final")),
                               (json!([]), None)] {
            let c = Client::fake("https://cancelcheck.example.test", "a", &[], move |calls| {
                assert_eq!(calls[0][1]["ids"], json!(["sub"]));
                Ok(vec![json!([calls[0][0], {"list": answer}, calls[0][2]])])
            });
            assert_eq!(c.submission_undo_status("sub").unwrap().as_deref(), want);
        }
    }

    #[test]
    fn a_reschedule_whose_every_fallback_failed_keeps_the_canceled_record_for_retry() {
        let (res, calls) = reschedule_world(&[Create::Refused], &[Check::None], CancelAnswer::Applied, false);
        assert_eq!(res.unwrap_err(), DRAFTS_RESTORE_FAILED);
        assert!(!calls.contains(&"destroy".to_string()), "{calls:?}");
    }

    #[test]
    fn a_lost_reschedule_reply_that_the_server_made_counts_as_done() {
        let (res, calls) = reschedule_against(&[Create::Lost], &[Check::Pending]);
        assert_eq!(res.unwrap(), "made");
        assert_eq!(calls, ["get", "cancel", "create", "check", "check-get", "destroy"], "no second create, no Drafts");
        // a method error that is not a clear refusal is checked the same way
        let (res, calls) = reschedule_against(&[Create::ServerFail], &[Check::Pending]);
        assert_eq!(res.unwrap(), "made");
        assert_eq!(calls.iter().filter(|c| *c == "create").count(), 1);
        // a create that lands after the first look is found by the second
        let (res, calls) = reschedule_against(&[Create::Lost], &[Check::None, Check::Pending]);
        assert_eq!(res.unwrap(), "made");
        assert_eq!(calls, ["get", "cancel", "create", "check", "check", "check-get", "destroy"]);
    }

    #[test]
    fn a_lost_reschedule_reply_that_cannot_be_checked_changes_nothing() {
        let (res, calls) = reschedule_against(&[Create::Lost], &[Check::Fails]);
        assert_eq!(res.unwrap_err(), RESCHEDULE_UNKNOWN);
        assert_eq!(calls, ["get", "cancel", "create", "check"], "no fallback and no clean-up");
        // listed but not returned does not add up: unknown, not "none"
        let (res, calls) = reschedule_against(&[Create::Lost], &[Check::Short]);
        assert_eq!(res.unwrap_err(), RESCHEDULE_UNKNOWN);
        assert_eq!(calls, ["get", "cancel", "create", "check", "check-get"]);
    }

    #[test]
    fn a_lost_reschedule_reply_with_nothing_made_falls_back_and_a_refusal_goes_straight_there() {
        let (res, calls) = reschedule_against(&[Create::Lost, Create::Made], &[Check::None]);
        assert!(res.unwrap_err().ends_with("The message is still scheduled."));
        assert_eq!(calls, ["get", "cancel", "create", "check", "check", "create", "destroy"]);
        let (res, calls) = reschedule_against(&[Create::Refused, Create::Made], &[Check::Fails]);
        assert!(res.unwrap_err().contains("This account may not send mail."));
        assert_eq!(calls, ["get", "cancel", "create", "create", "destroy"], "a SetError needs no check");
    }

    #[test]
    fn the_check_ignores_a_canceled_submission_of_the_same_message() {
        let (res, calls) = reschedule_against(&[Create::Lost, Create::Made], &[Check::OnlyCanceled]);
        assert!(res.unwrap_err().ends_with("The message is still scheduled."));
        assert_eq!(calls, ["get", "cancel", "create", "check", "check-get", "check", "check-get", "create", "destroy"]);
    }

    #[test]
    fn an_unavailable_server_is_a_refusal_not_a_lost_answer() {
        let (res, calls) = reschedule_against(&[Create::Unavailable, Create::Made], &[Check::Fails]);
        assert!(res.unwrap_err().ends_with("The message is still scheduled."));
        assert_eq!(calls, ["get", "cancel", "create", "create", "destroy"], "a 503 serverUnavailable did nothing: no check");
    }

    #[test]
    fn a_lost_answer_to_the_fallback_re_create_is_checked_too() {
        // the check fails: nothing more, not Drafts
        let (res, calls) = reschedule_against(&[Create::Refused, Create::Lost], &[Check::Fails]);
        assert_eq!(res.unwrap_err(), RESCHEDULE_UNKNOWN);
        assert_eq!(calls, ["get", "cancel", "create", "create", "check"]);
        // none there twice: on to Drafts
        let (res, calls) = reschedule_against(&[Create::Refused, Create::Lost], &[Check::None]);
        assert!(res.unwrap_err().ends_with("The message is back in Drafts."));
        assert_eq!(calls, ["get", "cancel", "create", "create", "check", "check", "restore", "destroy"]);
    }

    #[test]
    fn a_state_mismatch_on_the_fallback_finds_the_late_reschedule_before_drafts() {
        // the first answer is lost and both looks find nothing; then it lands, so the fallback's
        // re-create meets another state: the check finds the reschedule, at the new time
        let (res, calls) = reschedule_against(&[Create::Lost, Create::Mismatch], &[Check::None, Check::None, Check::Pending]);
        assert_eq!(res.unwrap(), "made");
        assert_eq!(calls, ["get", "cancel", "create", "check", "check", "create", "check", "check-get", "destroy"]);
        assert!(!calls.contains(&"restore".to_string()));
        assert!(nearer_new_time(Some(1_000), 1_100, 5_000) && !nearer_new_time(Some(4_900), 1_100, 5_000) && nearer_new_time(None, 0, 1));
    }

    /// Bulwark `submissionEnvelopeParameters`: a delivery notification is RET=HDRS on MAIL FROM and
    /// NOTIFY=SUCCESS,FAILURE,DELAY on every RCPT TO; nothing at all without it.
    #[test]
    fn a_delivery_notification_adds_ret_and_notify_to_the_envelope() {
        let rcpts = vec!["bob@example.test".to_string(), "cy@example.test".to_string()];
        // off: the envelope is as it was (none when MAIL FROM is the identity's own)
        let plain = send_envelope("ann@example.test", "ann@example.test", None, &rcpts, &[]);
        assert!(plain.is_none() && with_dsn(plain, "ann@example.test", &rcpts, &[], false).is_none());
        // on, with no envelope yet: made from every recipient, each with NOTIFY
        let env = with_dsn(None, "ann@example.test", &rcpts, &[], true).unwrap();
        assert_eq!(env, json!({
            "mailFrom": {"email": "ann@example.test", "parameters": {"RET": "HDRS"}},
            "rcptTo": [
                {"email": "bob@example.test", "parameters": {"NOTIFY": "SUCCESS,FAILURE,DELAY"}},
                {"email": "cy@example.test", "parameters": {"NOTIFY": "SUCCESS,FAILURE,DELAY"}},
            ]}));
        // with a hold (undo send) and an identity Bcc: both stay, the Bcc address is asked too
        let extra = vec!["archive@example.test".to_string()];
        let held = send_envelope("ann@example.test", "ann@example.test", Some(30), &rcpts, &extra);
        let env = with_dsn(held, "ann@example.test", &rcpts, &extra, true).unwrap();
        assert_eq!(env["mailFrom"]["parameters"], json!({"HOLDFOR": "30", "RET": "HDRS"}));
        let to = env["rcptTo"].as_array().unwrap();
        assert_eq!(to.len(), 3);
        assert!(to.iter().all(|r| r["parameters"]["NOTIFY"] == "SUCCESS,FAILURE,DELAY"));
        // with a different MAIL FROM (From override) it is the one asked for
        let other = send_envelope("me@alias.test", "ann@example.test", None, &rcpts, &[]);
        let env = with_dsn(other, "me@alias.test", &rcpts, &[], true).unwrap();
        assert_eq!((env["mailFrom"]["email"].as_str(), env["mailFrom"]["parameters"]["RET"].as_str()), (Some("me@alias.test"), Some("HDRS")));
    }

    /// The composer's request is sent only where the submission account lists DSN (RFC 8621 §1.3,
    /// as Bulwark `supportsSubmissionExtension("DSN")`): names without case, an object or a list.
    #[test]
    fn a_delivery_notification_needs_the_server_to_offer_dsn() {
        assert!(submission_extension_offered(&json!({"DSN": [], "SIZE": []}), "DSN"));
        assert!(submission_extension_offered(&json!({"dsn": []}), "DSN"));
        assert!(submission_extension_offered(&json!(["FUTURERELEASE", "dsn"]), "DSN"));
        assert!(!submission_extension_offered(&json!({"DSN": false}), "DSN"));
        assert!(!submission_extension_offered(&json!({"DSN": null}), "DSN"));
        assert!(!submission_extension_offered(&json!({"FUTURERELEASE": [], "SIZE": []}), "DSN"));
        assert!(!submission_extension_offered(&json!(null), "DSN"));
        assert!(!submission_extension_offered(&json!("DSN"), "DSN"));
        let with = |ext: Value| {
            let c = Client::fake("https://dsn.example.test", "a", &[], |_| unreachable!());
            *c.live.write().unwrap() = json!({"primaryAccounts": {"urn:ietf:params:jmap:submission": "a"},
                "accounts": {"a": {"accountCapabilities": {"urn:ietf:params:jmap:submission": {"maxDelayedSend": 600, "submissionExtensions": ext}}}}});
            c.offers_dsn()
        };
        assert!(with(json!({"FUTURERELEASE": [], "DSN": []})));
        assert!(!with(json!({"FUTURERELEASE": []})));
    }

    #[test]
    fn the_identity_bcc_goes_to_the_envelope_only() {
        let ident = json!({"id": "1", "email": "ann@example.test", "bcc": [{"email": "archive@example.test"}]});
        let o = Outgoing { from: "ann@example.test".into(), to: "bob@example.test".into(), subject: "Hi".into(), ..Default::default() };
        // the message (the copy in Drafts) has no Bcc
        let e = build_email_object(&o, &ident, "D", true, "ann@example.test").unwrap();
        assert!(e.get("bcc").is_none(), "{e}");
        let extra = crate::identities::identity_bcc_extra(&o.to, &o.cc, &o.bcc, &ident);
        let rcpts = vec!["bob@example.test".to_string()];
        // an envelope is asked for although MAIL FROM is the identity's own
        let env = send_envelope("ann@example.test", "ann@example.test", None, &rcpts, &extra).unwrap();
        assert_eq!(env, json!({"mailFrom": {"email": "ann@example.test"}, "rcptTo": [{"email": "bob@example.test"}, {"email": "archive@example.test"}]}));
        let held = send_envelope("ann@example.test", "ann@example.test", Some(30), &rcpts, &extra).unwrap();
        assert_eq!(held["mailFrom"]["parameters"]["HOLDFOR"], "30");
        // no identity Bcc: as before
        assert!(send_envelope("ann@example.test", "ann@example.test", None, &rcpts, &[]).is_none());
    }

    #[test]
    fn a_sub_address_changes_the_header_from_only() {
        let ident = json!({"id": "1", "email": "ann@example.test", "name": "Ann"});
        let o = Outgoing { from: "ann@example.test".into(), sub_address: Some("ann+shop@example.test".into()), ..Default::default() };
        assert_eq!(header_from(&o, &ident, "ann@example.test"), json!({"name": "Ann", "email": "ann+shop@example.test"}));
        // a typed sender wins; a wildcard identity still sends as the login
        let o2 = Outgoing { from_override: Some(("".into(), "x@example.test".into())), ..o.clone() };
        assert_eq!(header_from(&o2, &ident, "ann@example.test")["email"], "x@example.test");
        assert_eq!(header_from(&o, &json!({"email": "*@example.test"}), "ann@example.test")["email"], "ann@example.test");
        // the identity's own MAIL FROM is what the server derives: no envelope is asked for
        let mail_from = header_from(&Outgoing { from_override: None, sub_address: None, ..o.clone() }, &ident, "ann@example.test")["email"].as_str().unwrap().to_string();
        assert_eq!(mail_from, "ann@example.test");
        assert!(submission_envelope(&mail_from, &mail_from, None, &["b@example.test".into()]).is_none());
    }

    #[test]
    fn from_override_header_identity_and_envelope() {
        let ident = json!({"id": "i1", "name": "Me", "email": "me@a.com"});
        let o = Outgoing { from: "me@a.com".into(), ..Default::default() };
        assert_eq!(header_from(&o, &ident, "me@a.com"), json!({"name": "Me", "email": "me@a.com"}));
        let o2 = Outgoing { from_override: Some(("Sales".into(), " sales@a.com ".into())), ..o.clone() };
        assert_eq!(header_from(&o2, &ident, "me@a.com"), json!({"name": "Sales", "email": "sales@a.com"}));
        let o3 = Outgoing { from_override: Some(("".into(), "sales@a.com".into())), ..o.clone() };
        assert_eq!(header_from(&o3, &ident, "me@a.com"), json!({"email": "sales@a.com"}));
        // an override without an address is ignored; a wildcard identity falls back to the login
        let o4 = Outgoing { from_override: Some(("X".into(), "nope".into())), ..o.clone() };
        assert_eq!(header_from(&o4, &ident, "me@a.com")["email"], "me@a.com");
        assert_eq!(header_from(&o, &json!({"email": "*@a.com"}), "login@a.com"), json!({"email": "login@a.com"}));

        assert!(wildcard_covers("*@A.com", "x@a.com"));
        assert!(!wildcard_covers("*@a.com", "x@b.com"));
        assert!(!wildcard_covers("me@a.com", "x@a.com"));
        let ids = vec![json!({"id": "1", "email": "me@a.com"}), json!({"id": "2", "email": "*@b.org"}), json!({"id": "3", "email": "info@a.com"})];
        assert_eq!(choose_identity(&ids, "me@a.com", Some("info@a.com")).unwrap()["id"], "3");
        assert_eq!(choose_identity(&ids, "me@a.com", Some("sales@a.com")).unwrap()["id"], "1");
        assert_eq!(choose_identity(&ids, "", Some("x@b.org")).unwrap()["id"], "2");
        assert_eq!(choose_identity(&ids, "3", None).unwrap()["id"], "3");
        // two identities on one address: the chosen one by its id, not the first
        let shared = vec![json!({"id": "b", "email": "alice@x", "name": "Alice Test"}), json!({"id": "c", "email": "alice@x", "name": "Alice Sales"})];
        assert_eq!(choose_identity_by(&shared, Some("c"), "alice@x", None).unwrap()["id"], "c");
        assert_eq!(choose_identity_by(&shared, None, "alice@x", None).unwrap()["id"], "b");
        // an id that no longer has this address (or is gone) falls back to the address
        assert_eq!(choose_identity_by(&shared, Some("c"), "other@x", None).map(|i| i["id"].clone()), choose_identity(&shared, "other@x", None).map(|i| i["id"].clone()));
        assert_eq!(choose_identity_by(&shared, Some("zz"), "alice@x", None).unwrap()["id"], "b");
        assert_eq!(choose_identity(&ids, "", None).unwrap()["id"], "1");
        // an override no identity covers, with no composer identity: refused, not the first
        assert!(choose_identity(&ids, "", Some("x@other.net")).is_none());
        assert!(choose_identity(&ids, "gone@a.com", Some("x@other.net")).is_none());
        // an override without an address is ignored
        assert_eq!(choose_identity(&ids, "", Some("nope")).unwrap()["id"], "1");

        let r = vec!["t@x.y".to_string()];
        assert_eq!(submission_envelope("me@a.com", "ME@a.com", None, &r), None);
        let e = submission_envelope("sales@a.com", "me@a.com", None, &r).unwrap();
        assert_eq!(e["mailFrom"], json!({"email": "sales@a.com"}));
        assert_eq!(e["rcptTo"], json!([{"email": "t@x.y"}]));
        let h = submission_envelope("me@a.com", "me@a.com", Some(5), &r).unwrap();
        assert_eq!(h["mailFrom"]["parameters"]["HOLDFOR"], "5");
        assert!(mail_from_refused(&json!({"type": "forbiddenFrom"})));
        assert!(mail_from_refused(&json!({"type": "forbiddenMailFrom"})));
        assert!(!mail_from_refused(&json!({"type": "overQuota"})));
    }

    fn ids(v: &[Value]) -> Vec<&str> { v.iter().map(|m| m["id"].as_str().unwrap()).collect() }
    fn em(id: &str) -> Value { json!({"id": id, "threadId": format!("t{id}"), "keywords": {}}) }

    #[test]
    fn stalwart_state_round_trip() {
        for id in [0u64, 1, 31, 127, 128, 300, 16_383, 16_384, 1 << 40, u64::MAX] {
            let s = stalwart_state(id);
            assert!(s.starts_with('s'));
            assert_eq!(stalwart_change_id(&s), Some(id), "{s}");
        }
        // vectors captured from Stalwart (Bulwark lib/__tests__/stalwart-state.test.ts)
        for (s, id) in [("sae", 1u64), ("sai", 2), ("saa", 0), ("sd2", 31), ("sp2", 127), ("sqaaq", 128), ("svqba", 300),
                        ("s303q", 16383), ("sqcaac", 16384), ("syccd7", 1_000_000), ("sz9bpcbi", 12_345_678), ("s33333333333333yb", u64::MAX)] {
            assert_eq!(stalwart_change_id(s), Some(id), "{s}");
            assert_eq!(stalwart_state(id), s);
        }
        assert_eq!(stalwart_change_id("n"), None);
        assert_eq!(stalwart_change_id("rabc"), None);
        assert_eq!(stalwart_change_id("s"), None);
        assert_eq!(stalwart_change_id("sXYZ"), None);
        // a non-canonical encoding is not a state Stalwart wrote
        assert_eq!(stalwart_change_id(&format!("{}a", stalwart_state(5))), None);
    }

    #[test]
    fn http_dates_read() {
        assert_eq!(http_date("Wed, 02 Dec 2026 12:00:00 GMT"), Some(1_796_212_800));
        assert_eq!(http_date("yesterday"), None);
    }

    #[test]
    fn went_back_only_for_lower_stalwart_ids() {
        assert!(went_back(&stalwart_state(500), &stalwart_state(20)));
        assert!(!went_back(&stalwart_state(20), &stalwart_state(500)));
        assert!(!went_back(&stalwart_state(20), &stalwart_state(20)));
        assert!(!went_back("opaque-1", "opaque-0"));
    }

    #[test]
    fn parse_changes_reads_response() {
        let r = json!(["Mailbox/changes", {"accountId": "a", "oldState": "1", "newState": "2", "hasMoreChanges": false,
            "created": ["x"], "updated": ["y"], "destroyed": ["z"], "updatedProperties": ["totalEmails", "unreadEmails"]}, "c"]);
        let c = parse_changes(&r, "1", false).unwrap();
        assert_eq!((c.created, c.updated, c.destroyed), (vec!["x".to_string()], vec!["y".to_string()], vec!["z".to_string()]));
        assert_eq!(c.new_state, "2");
        assert_eq!(c.updated_properties.unwrap().len(), 2);
        // cannotCalculateChanges and friends: no delta
        assert!(parse_changes(&json!(["error", {"type": "cannotCalculateChanges"}, "c"]), "1", false).is_none());
        // a Stalwart state that went backwards: no delta
        let back = json!(["Email/changes", {"oldState": stalwart_state(9), "newState": stalwart_state(3)}, "c"]);
        assert!(parse_changes(&back, &stalwart_state(9), true).is_none());
        assert!(parse_changes(&back, &stalwart_state(9), false).is_some());
    }

    #[test]
    fn object_delta_merges_partial_updates() {
        let have = vec![json!({"id": "a", "name": "Inbox", "unreadEmails": 1}), json!({"id": "b", "name": "Old"})];
        let out = apply_object_delta(&have, &["b".into()], &[json!({"id": "a", "unreadEmails": 5}), json!({"id": "c", "name": "New"})]);
        assert_eq!(ids(&out), ["a", "c"]);
        assert_eq!(out[0]["name"], "Inbox");
        assert_eq!(out[0]["unreadEmails"], 5);
    }

    #[test]
    fn list_delta_inserts_removes_and_updates() {
        let mut emails = vec![em("1"), em("2"), em("3"), em("4")];
        let (mut total, mut threads) = (10usize, HashMap::from([("t2".to_string(), 2usize)]));
        let mut fresh3 = em("3");
        fresh3["keywords"] = json!({"$seen": true});
        let d = ListDelta {
            // 2 left the list; 3 was updated (re-added at the same place); n is new at the top
            removed: vec!["2".into(), "3".into()],
            added: vec![("3".into(), 2), ("n".into(), 0)],
            emails: HashMap::from([("n".to_string(), em("n")), ("3".to_string(), fresh3)]),
            threads: HashMap::from([("tn".to_string(), 1usize)]),
            destroyed_threads: vec!["t2".into()],
            total: Some(10),
            ..Default::default()
        };
        apply_list_delta(&mut emails, &mut total, &mut threads, &d);
        assert_eq!(ids(&emails), ["n", "1", "3", "4"]);
        assert_eq!(emails[2]["keywords"]["$seen"], true);
        assert_eq!(total, 10);
        assert!(!threads.contains_key("t2") && threads["tn"] == 1);
    }

    #[test]
    fn list_delta_leaves_far_additions_to_paging() {
        let mut emails = vec![em("1"), em("2")];
        let (mut total, mut threads) = (50usize, HashMap::new());
        let d = ListDelta {
            added: vec![("x".into(), 2), ("y".into(), 40)],
            emails: HashMap::from([("x".to_string(), em("x")), ("y".to_string(), em("y"))]),
            total: Some(52),
            ..Default::default()
        };
        apply_list_delta(&mut emails, &mut total, &mut threads, &d);
        assert_eq!(ids(&emails), ["1", "2", "x"]);
        assert_eq!(total, 52);
    }

    #[test]
    fn list_delta_refreshes_rows_updated_in_place() {
        // immutable filters: queryChanges reports nothing, Email/changes the keyword change
        let mut emails = vec![em("1")];
        let mut fresh = em("1");
        fresh["keywords"] = json!({"$flagged": true});
        let d = ListDelta { emails: HashMap::from([("1".to_string(), fresh)]), ..Default::default() };
        let (mut total, mut threads) = (1usize, HashMap::new());
        apply_list_delta(&mut emails, &mut total, &mut threads, &d);
        assert_eq!(emails[0]["keywords"]["$flagged"], true);
        assert_eq!(total, 1);
    }

    #[test]
    fn calls_split_by_limit_unless_linked() {
        let c = |m: &str| json!([m, {"accountId": "a"}, "x"]);
        let calls: Vec<Value> = (0..5).map(|_| c("Email/query")).collect();
        assert_eq!(split_calls(&calls, 2).iter().map(|x| x.len()).collect::<Vec<_>>(), [2, 2, 1]);
        assert_eq!(split_calls(&calls, 16).len(), 1);
        let mut linked = calls.clone();
        linked.push(json!(["Email/get", {"#ids": {"resultOf": "x", "name": "Email/query", "path": "/ids"}}, "y"]));
        assert_eq!(split_calls(&linked, 2).len(), 1);
        let mut created = calls.clone();
        created.push(json!(["EmailSubmission/set", {"create": {"s": {"emailId": "#d"}}}, "s"]));
        assert_eq!(split_calls(&created, 2).len(), 1);
    }

    #[test]
    fn read_only_calls() {
        assert!(read_only(&json!([["Email/get", {}, "a"], ["Email/queryChanges", {}, "b"]])));
        assert!(!read_only(&json!([["Email/get", {}, "a"], ["Email/set", {}, "b"]])));
    }

    #[test]
    fn problem_details() {
        let m = problem_message(400, &json!({"type": "urn:ietf:params:jmap:error:limit", "limit": "maxCallsInRequest", "status": 400}));
        assert!(m.contains("maxCallsInRequest"));
        assert!(problem_message(400, &json!({"type": "urn:ietf:params:jmap:error:unknownCapability"})).contains("capability"));
        assert!(problem_message(500, &json!({})).contains("500"));
    }

    #[test]
    fn push_refuses_oversized_events_and_recovers_at_blank_line() {
        let mut p = SseParser::default();
        p.line("event: state");
        let chunk = format!("data: {}", "a".repeat(64 * 1024));
        for _ in 0..64 {
            assert!(p.line(&chunk).is_none());
            assert!(p.data.len() <= 1024 * 1024);
        }
        assert!(p.line("").is_none());
        p.line("event: ping");
        assert_eq!(p.line(""), Some(PushEvent::Ping));
    }

    #[test]
    fn push_bounds_an_unterminated_line_before_buffering_it() {
        let mut input = std::io::BufReader::new(std::io::repeat(b'x'));
        let mut line = String::new();
        assert!(read_push_line(&mut input, &mut line).is_err());
        assert_eq!(line.len(), PUSH_LIMIT + 1);
    }

    #[test]
    fn sse_parser_events() {
        let mut p = SseParser::default();
        let mut out = vec![];
        for l in ["event: state", "data: {\"@type\":\"StateChange\",", "data: \"changed\":{\"a\":{\"Email\":\"s1\"}}}", "",
                  ": comment", "event: ping", "data: {\"interval\": 30000}", "", "", "event: calendarAlert", "data: {}", "",
                  "data: {\"@type\":\"StateChange\",\"changed\":{}}", "\r"] {
            if let Some(e) = p.line(l) { out.push(e); }
        }
        assert_eq!(out.len(), 4);
        match &out[0] { PushEvent::State(v) => assert_eq!(changed_types(v, "a")["Email"], "s1"), e => panic!("{e:?}") }
        assert_eq!(out[1], PushEvent::Ping);
        assert!(matches!(&out[2], PushEvent::Other(n, _) if n == "calendarAlert"));
        assert!(matches!(&out[3], PushEvent::State(_)));
        assert!(changed_types(&json!({"changed": {"b": {"Email": "x"}}}), "a").is_empty());
    }

    #[test]
    fn keywords() {
        assert!(valid_keyword("$label:red") && valid_keyword("$seen"));
        assert!(!valid_keyword("") && !valid_keyword("a b") && !valid_keyword("a(b") && !valid_keyword("ü") && !valid_keyword("a]"));
        assert_eq!(keyword_path("A/b~c"), "keywords/a~1b~0c");
        assert_eq!(pct("a b/ü"), "a%20b%2F%C3%BC");
    }

    #[test]
    fn truncated_body_refetch_asks_for_the_larger_limit() {
        let r = refetch_body_request("a1", "e9");
        let g = &r[0][1];
        assert_eq!(r[0][0], "Email/get");
        assert_eq!(g["ids"], json!(["e9"]));
        assert_eq!(g["properties"], json!(["id", "bodyValues", "keywords"]));
        assert_eq!(g["maxBodyValueBytes"], 8_000_000);
        assert!(g["maxBodyValueBytes"].as_u64().unwrap() > OPEN_BODY_MAX_BYTES);
        assert_eq!(g["fetchTextBodyValues"], true);
        assert_eq!(g["fetchHTMLBodyValues"], true);
        // RFC 8621 4.2: the limit must be positive, so never 0 for "everything"
        assert!(g["maxBodyValueBytes"].as_u64().unwrap() > 0);
    }

    #[test]
    fn refetched_bodies_replace_the_cut_ones_and_note_the_limit() {
        let mut m = json!({"htmlBody": [{"partId": "1"}], "__bodyLimit": OPEN_BODY_MAX_BYTES,
            "bodyValues": {"1": {"value": "<p>cut", "isTruncated": true, "isEncodingProblem": false}}});
        assert!(crate::reader::displayed_truncated(&m));
        let whole = json!({"1": {"value": "<p>cut and the rest</p>", "isTruncated": false, "isEncodingProblem": false}});
        apply_refetched_bodies(&mut m, whole.as_object().unwrap().clone(), json!({}));
        assert!(!crate::reader::displayed_truncated(&m));
        assert_eq!(m["bodyValues"]["1"]["value"], "<p>cut and the rest</p>");
        assert_eq!(m["__bodyLimit"], TRUNCATED_BODY_REFETCH_MAX_BYTES);
    }

    #[test]
    fn addresses() {
        let a = parse_addresses("\"Doe, Jane\" <jane@x.org>; bob@y.org, <c@z.org>, nobody");
        assert_eq!(a.len(), 3);
        assert_eq!(a[0]["name"], "Doe, Jane");
        assert_eq!(a[2]["email"], "c@z.org");
    }

    #[test]
    fn delayed_send_needs_futurerelease() {
        assert_eq!(delayed_send_limit(&json!({"maxDelayedSend": 600}), false), 0);
        assert_eq!(delayed_send_limit(&json!({"maxDelayedSend": 600, "submissionExtensions": {}}), false), 0);
        assert_eq!(delayed_send_limit(&json!({"maxDelayedSend": 600, "submissionExtensions": {"FUTURERELEASE": []}}), false), 600);
        // scheduled send: seconds left, rounded up, within the limit
        assert_eq!(scheduled_hold(10_500, 0, 600), Ok(11));
        assert!(scheduled_hold(0, 10, 600).is_err());
        assert!(scheduled_hold(700_000, 0, 600).is_err());
        assert!(scheduled_hold(10_000, 0, 0).is_err());
        assert_eq!(delayed_send_limit(&json!({"maxDelayedSend": 600, "submissionExtensions": ["futurerelease"]}), false), 600);
        assert_eq!(delayed_send_limit(&json!({"maxDelayedSend": 2592000, "submissionExtensions": {"FUTURERELEASE": []}}), true), 7 * 86400);
    }

    #[test]
    fn counts_only_update_of_unknown_folder_fetches_it_whole() {
        let have = vec![json!({"id": "a", "name": "Inbox"})];
        let (a, b) = (String::from("a"), String::from("z"));
        let (part, full) = split_known(&[&a, &b], &have, true);
        assert_eq!(part, vec![json!("a")]);
        assert_eq!(full, vec![json!("z")]);
        let (part, full) = split_known(&[&a, &b], &have, false);
        assert_eq!(part.len(), 2);
        assert!(full.is_empty());
    }

    #[test]
    fn rejection_messages_are_final() {
        assert!(auth_rejected("Session expired; sign in again."));
        assert!(auth_rejected("Session expired; sign in again. (Token request failed (400 Bad Request): invalid_grant )"));
        assert!(auth_rejected(PASSWORD_REJECTED) && auth_rejected("Wrong username or password"));
        assert!(auth_rejected("The server did not accept the sign-in token."));
        assert!(auth_rejected("Token request failed (401 Unauthorized): invalid_client "));
        // trouble that may pass is not final
        assert!(!auth_rejected("Token request failed (503 Service Unavailable):  "));
        assert!(!auth_rejected("error sending request"));
        assert!(!auth_rejected("The request timed out."));
        assert!(!auth_rejected("Request failed (500)"));
    }

    /// A server that follows /.well-known/jmap to the session and answers every API call 401:
    /// the sign-in is tried once, never again.
    #[test]
    fn a_401_after_sign_in_is_not_retried_in_a_loop() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (gets, posts) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (g2, p2) = (gets.clone(), posts.clone());
        std::thread::spawn(move || {
            for mut sock in l.incoming().flatten() {
                let mut buf = [0u8; 8192];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let mut it = req.split_whitespace();
                let (method, path) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                let session = r#"{"apiUrl":"/api","primaryAccounts":{"urn:ietf:params:jmap:mail":"a1"},"username":"u@example.test","capabilities":{"urn:ietf:params:jmap:core":{}},"accounts":{},"state":"s1"}"#;
                let reply = match (method, path) {
                    ("GET", "/.well-known/jmap") => { g2.fetch_add(1, Ordering::SeqCst); "HTTP/1.1 302 Found\r\nLocation: /jmap/session\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string() }
                    ("GET", "/jmap/session") => { g2.fetch_add(1, Ordering::SeqCst); format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{session}", session.len()) }
                    ("POST", _) => { p2.fetch_add(1, Ordering::SeqCst); "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string() }
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                };
                let _ = sock.write_all(reply.as_bytes());
            }
        });
        let c = Client::connect(&format!("http://127.0.0.1:{port}"), "u@example.test", "pw").unwrap();
        assert_eq!(gets.load(Ordering::SeqCst), 2, "the session came through the redirect");
        assert!(!c.is_rejected());
        let e1 = c.request(json!([["Core/echo", {}, "0"]])).unwrap_err();
        assert!(auth_rejected(&e1), "{e1}");
        assert_eq!(posts.load(Ordering::SeqCst), 1);
        assert!(c.is_rejected());
        for _ in 0..3 {
            assert!(auth_rejected(&c.request(json!([["Core/echo", {}, "0"]])).unwrap_err()));
            assert!(c.refresh_session().is_err());
        }
        assert_eq!(posts.load(Ordering::SeqCst), 1, "no request goes out after the rejection");
        assert_eq!(gets.load(Ordering::SeqCst), 2);
        // a shared account of the same login is just as dead
        assert!(c.scoped("a2").is_rejected());
    }

    /// A 401 on the session refetch of an OAuth session (token just expired) renews once and
    /// retries; it does not kill the client.
    #[test]
    fn a_401_on_the_session_refetch_renews_the_token_once() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (gets, tokens) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (g2, t2) = (gets.clone(), tokens.clone());
        std::thread::spawn(move || {
            for sock in l.incoming() {
                let Ok(mut sock) = sock else { break };
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("").to_string();
                let fresh = req.contains("Bearer fresh-access");
                let json = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let reply = if first.starts_with("POST /token") {
                    t2.fetch_add(1, Ordering::SeqCst);
                    json(r#"{"access_token":"fresh-access","refresh_token":"r2","expires_in":3600}"#)
                } else if first.starts_with("GET /.well-known/jmap") {
                    let nth = g2.fetch_add(1, Ordering::SeqCst);
                    // the sign-in call is accepted, the old token is dead by the refetch
                    if nth == 0 || fresh {
                        json(r#"{"apiUrl":"/api","primaryAccounts":{"urn:ietf:params:jmap:mail":"a1"},"username":"u@example.test","capabilities":{"urn:ietf:params:jmap:core":{}},"accounts":{},"state":"s2"}"#)
                    } else {
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    }
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                };
                let _ = sock.write_all(reply.as_bytes());
            }
        });
        let tokens_in = crate::oauth::Tokens {
            access: "old-access".into(), refresh: Some("r1".into()), expires: None,
            token_endpoint: format!("http://127.0.0.1:{port}/token"), client_id: "mdmail-test".into(), client_secret: None, password_code: false, scope: String::new(), scopes_offered: false, scopes_requested: None, user: String::new(),
        };
        let c = Client::connect_oauth(&format!("http://127.0.0.1:{port}"), tokens_in).unwrap();
        assert_eq!(tokens.load(Ordering::SeqCst), 0);
        c.refresh_session().unwrap();
        assert!(!c.is_rejected());
        assert_eq!(tokens.load(Ordering::SeqCst), 1, "renewed once");
        assert_eq!(gets.load(Ordering::SeqCst), 3, "sign-in, the 401, the retry");
    }
}

#[cfg(test)]
#[test]
fn a_reply_marks_its_original_answered_and_read_unless_turned_off() {
    assert_eq!(answered_patch(false, true), json!({"keywords/$answered": true, "keywords/$seen": true}));
    assert_eq!(answered_patch(true, true), json!({"keywords/$forwarded": true, "keywords/$seen": true}));
    assert_eq!(answered_patch(false, false), json!({"keywords/$answered": true}));
    let _prefs = crate::settings::CacheScope::new();
    assert!(mark_read_on_reply(), "Bulwark's default is on");
    assert!(crate::settings::default_bool(MARK_READ_ON_REPLY));
    crate::settings::set_pref(MARK_READ_ON_REPLY, json!(false));
    assert!(!mark_read_on_reply());
}

#[test]
fn reply_lookup_combines_a_bounded_sent_query_and_header_projection() {
    let client = Client::fake("https://reply.test", "account", &[], |calls| {
        assert_eq!(calls.as_array().unwrap().len(), 2);
        assert_eq!(calls[0][1]["filter"]["conditions"][0]["inMailbox"], "sent");
        assert_eq!(calls[0][1]["limit"], 10);
        assert_eq!(calls[1][1]["#ids"]["resultOf"], "query");
        assert!(!calls[1][1]["properties"].as_array().unwrap().iter().any(|v| v == "bodyValues"));
        Ok(vec![json!(["Email/query",{"ids":["r"]},"query"]), json!(["Email/get",{"list":[{"id":"r"}]},"replies"])])
    });
    assert_eq!(client.possible_replies("sent", "source").unwrap()[0]["id"], "r");
}
