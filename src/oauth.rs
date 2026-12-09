//! OAuth 2.0 / OpenID Connect sign-in for Stalwart (and external SSO providers Stalwart trusts).
//! Authorization code + PKCE with a loopback redirect (RFC 8252), discovery via
//! `/api/discover/<account>` (Stalwart 0.16+) or the RFC 8414 / OIDC well-known documents,
//! dynamic client registration (RFC 7591) when offered, refresh tokens.
use base64::Engine;
use reqwest::Url;
use serde_json::{json, Value};
use sha2::Digest;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const DATA_SCOPE_PREFIX: &str = "urn:ietf:params:oauth:scope:";
const WANTED: [&str; 4] = ["openid", "email", "profile", "offline_access"];
/// Stalwart scopes (v1.0.2+) that gate app passwords, API keys, passkeys, password change (`security`)
/// and account settings and encryption keys (`settings`). `...:full` is never requested.
const STALWART_SCOPES: [&str; 2] = ["urn:stalwart:oauth:scope:security", "urn:stalwart:oauth:scope:settings"];

#[derive(Clone, Debug)]
pub struct Meta {
    pub authorization: String,
    pub token: String,
    pub registration: Option<String>,
    pub revocation: Option<String>,
    pub scope: String,
    #[allow(dead_code)]
    pub external: bool,
}

#[derive(Clone, Debug)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires: Option<Instant>,
    pub token_endpoint: String,
    pub client_id: String,
    /// The scope the server granted (what was asked for when its answer names none); empty for a session saved before this was kept.
    pub scope: String,
    /// The sign-in asked for the Stalwart security and settings scopes because the server's `scopes_supported` offered them.
    pub scopes_offered: bool,
    /// The Stalwart scopes the sign-in asked for (space-separated, empty when none); None for a
    /// session saved before this was kept, which falls back to `scopes_offered`.
    pub scopes_requested: Option<String>,
    /// Remembered account this session belongs to (empty before it is stored).
    pub user: String,
}

fn http() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn origin(base: &str) -> String {
    Url::parse(base).map(|u| u.origin().ascii_serialization()).unwrap_or_else(|_| base.to_string())
}

fn rebase(endpoint: &str, base: &str) -> String {
    if endpoint.starts_with('/') && !endpoint.starts_with("//") {
        return format!("{}{endpoint}", origin(base));
    }
    match (Url::parse(endpoint), Url::parse(base)) {
        // Stalwart may advertise its configured hostname; keep the address the user reaches it under.
        (Ok(e), Ok(_)) => format!("{}{}{}", origin(base), e.path(), e.query().map(|q| format!("?{q}")).unwrap_or_default()),
        _ => endpoint.to_string(),
    }
}

fn pick_scope(supported: &Value) -> String {
    let Some(list) = supported.as_array() else { return "openid email profile offline_access".into() };
    let has = |s: &str| list.iter().any(|x| x == s);
    let data: Vec<&str> = list.iter().filter_map(|x| x.as_str()).filter(|s| s.starts_with(DATA_SCOPE_PREFIX)).collect();
    let mut out: Vec<String> = WANTED.iter().filter(|s| has(s)).map(|s| s.to_string()).collect();
    out.extend(data.iter().map(|s| s.to_string()));
    out.extend(STALWART_SCOPES.iter().filter(|s| has(s)).map(|s| s.to_string()));
    out.dedup();
    out.join(" ")
}

fn meta_from(doc: &Value, base: &str, own: bool) -> Option<Meta> {
    let a = doc["authorization_endpoint"].as_str().filter(|s| !s.is_empty())?;
    let t = doc["token_endpoint"].as_str().filter(|s| !s.is_empty())?;
    let fix = |e: &str| if own { rebase(e, base) } else { e.to_string() };
    let opt = |k: &str| doc[k].as_str().filter(|s| !s.is_empty()).map(fix);
    Some(Meta {
        authorization: fix(a),
        token: fix(t),
        registration: opt("registration_endpoint"),
        revocation: opt("revocation_endpoint"),
        scope: pick_scope(&doc["scopes_supported"]),
        external: !own,
    })
}

/// Find where this account signs in.
pub fn discover(base: &str, account: &str) -> Result<Meta, String> {
    let c = http();
    let mut own_doc: Option<Value> = None;
    for wk in ["/.well-known/oauth-authorization-server", "/.well-known/openid-configuration"] {
        if let Ok(r) = c.get(format!("{base}{wk}")).send() {
            if r.status().is_success() {
                if let Ok(v) = r.json::<Value>() { own_doc = Some(v); break; }
            }
        }
    }
    if !account.trim().is_empty() {
        if let Ok(r) = c.get(format!("{base}/api/discover/{}", urlencode(account.trim()))).send() {
            if r.status().is_success() {
                if let Ok(doc) = r.json::<Value>() {
                    if let Some(a) = doc["authorization_endpoint"].as_str() {
                        let own = a.starts_with('/')
                            || Url::parse(a).ok().map(|u| u.origin().ascii_serialization()) == Some(origin(base))
                            || own_doc.as_ref().and_then(|d| d["authorization_endpoint"].as_str()) == Some(a);
                        if let Some(m) = meta_from(&doc, base, own) { return Ok(m); }
                    }
                }
            }
        }
    }
    own_doc.as_ref().and_then(|d| meta_from(d, base, true)).ok_or_else(|| "This server does not offer OAuth sign-in.".into())
}

fn urlencode(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

fn random(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).expect("rng");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

fn has_stalwart_scope(scope: &str) -> bool { scope.split_whitespace().any(|w| STALWART_SCOPES.contains(&w)) }

/// The Stalwart scopes in `scope`, space-separated.
fn stalwart_scopes(scope: &str) -> String {
    scope.split_whitespace().filter(|w| STALWART_SCOPES.contains(w)).collect::<Vec<_>>().join(" ")
}

/// Whether a browser sign-in asked for a Stalwart scope the server did not grant (signing in again
/// may grant it). A session saved before the requested scopes were kept: it was offered them and
/// lacks one, or no scope was recorded at all.
pub fn lacks_requested_scope(t: &Tokens) -> bool {
    let granted = |n: &str| t.scope.split_whitespace().any(|g| g == n);
    match &t.scopes_requested {
        Some(requested) => requested.split_whitespace().any(|n| STALWART_SCOPES.contains(&n) && !granted(n)),
        None => STALWART_SCOPES.iter().any(|n| !granted(n)) && (t.scope.is_empty() || t.scopes_offered),
    }
}

fn without_stalwart_scopes(scope: &str) -> String {
    scope.split_whitespace().filter(|w| !STALWART_SCOPES.contains(w)).collect::<Vec<_>>().join(" ")
}

/// A client id for this authorization server: a new one registered on every sign-in, else the
/// configured one. Stalwart signs a self-registered id with its OAuth key, so an id kept from an
/// earlier sign-in stops decoding after a reinstall or key change, and the browser then stops at
/// `invalid_client` without coming back. Nothing is kept; `oauth-clients.json` is no longer used.
fn client_id(m: &Meta, redirect: &str, fallback: &str, scope: &str) -> String {
    let Some(reg) = &m.registration else { return fallback.to_string() };
    let body = json!({
        "client_name": "mdmail",
        "redirect_uris": [redirect, "http://127.0.0.1:8791/callback", "http://127.0.0.1/callback"],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "application_type": "native",
        "scope": scope,
    });
    match http().post(reg).json(&body).send().and_then(|r| r.json::<Value>()) {
        Ok(v) => v["client_id"].as_str().map(String::from).unwrap_or_else(|| fallback.to_string()),
        Err(_) => fallback.to_string(),
    }
}

const REDUCED_NOTE: &str = "The server refused the account-security permissions. Continue in your browser to sign in without them.";

pub fn open_browser(url: &str) {
    crate::platform::open_url(url);
}

/// Run the interactive browser sign-in. Blocks until the browser comes back (5 minutes max).
/// `gen`: the session generation the sign-in belongs to (`app::session_gen`); a Cancel or a
/// sign-out bumps it, and the sign-in then stops before the browser opens or while it waits.
pub fn sign_in(base: &str, account: &str, fallback_client: &str, gen: u64, note: &dyn Fn(&str)) -> Result<Tokens, String> {
    let cancelled = || !crate::app::is_attempt(gen);
    if cancelled() { return Err("Sign-in cancelled.".into()); }
    let meta = discover(base, account)?;
    // fixed port so a pre-registered client can list an exact redirect URI
    let listener = TcpListener::bind("127.0.0.1:8791").or_else(|_| TcpListener::bind("127.0.0.1:0")).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let mut scope = meta.scope.clone();
    loop {
        let client = client_id(&meta, &redirect, fallback_client, &scope);
        match authorize(&meta, &listener, &redirect, &client, &scope, account, gen) {
            // this server (or this configured client) refuses the Stalwart scopes: ask without them
            Err(e) if e.contains("invalid_scope") && has_stalwart_scope(&scope) => {
                scope = without_stalwart_scopes(&scope);
                note(REDUCED_NOTE);
            }
            r => return r,
        }
    }
}

fn authorize(meta: &Meta, listener: &TcpListener, redirect: &str, client: &str, scope: &str, account: &str, gen: u64) -> Result<Tokens, String> {
    let cancelled = || !crate::app::is_attempt(gen);
    let verifier = random(48);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    let state = random(16);
    let mut params = vec![
        ("response_type", "code".to_string()),
        ("client_id", client.to_string()),
        ("redirect_uri", redirect.to_string()),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256".into()),
        ("state", state.clone()),
    ];
    if !scope.is_empty() { params.push(("scope", scope.to_string())); }
    if !account.trim().is_empty() { params.push(("login_hint", account.trim().to_string())); }
    let url = Url::parse_with_params(&meta.authorization, &params).map_err(|e| e.to_string())?;
    if cancelled() { return Err("Sign-in cancelled.".into()); }
    open_browser(url.as_str());

    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let (code, got_state) = loop {
        if Instant::now() > deadline { return Err("Sign-in timed out.".into()); }
        if cancelled() { return Err("Sign-in cancelled.".into()); }
        match listener.accept() {
            Ok((mut sock, _)) => {
                let _ = sock.set_nonblocking(false);
                let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 8192];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let Ok(u) = Url::parse(&format!("http://127.0.0.1{path}")) else { continue };
                if u.path() != "/callback" {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                    continue;
                }
                let q: std::collections::HashMap<String, String> = u.query_pairs().into_owned().collect();
                let (title, msg) = if q.contains_key("code") {
                    ("Signed in", "You are signed in to mdmail. You can close this tab.")
                } else {
                    ("Sign-in failed", "mdmail could not sign you in. Return to the app for details.")
                };
                let page = format!("<!doctype html><meta charset=utf-8><title>{title}</title><body style=\"font-family:Segoe UI,sans-serif;background:#111;color:#eee;display:grid;place-items:center;height:90vh\"><div><h2 style=\"color:#dc7b53\">{title}</h2><p>{msg}</p></div>");
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len()).as_bytes());
                if let Some(e) = q.get("error") {
                    return Err(format!("The provider refused the sign-in: {e} {}", q.get("error_description").cloned().unwrap_or_default()));
                }
                match q.get("code") {
                    Some(c) => break (c.clone(), q.get("state").cloned().unwrap_or_default()),
                    None => continue,
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    };
    if got_state != state { return Err("Sign-in state mismatch; try again.".into()); }
    let r = http().post(&meta.token).form(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", redirect),
        ("client_id", client),
        ("code_verifier", &verifier),
    ]).send().map_err(|e| e.to_string())?;
    parse_tokens(r, &meta.token, client, scope, None)
}

/// The JSON of a token response, or the error text for a refused one.
fn token_json(r: reqwest::blocking::Response) -> Result<Value, String> {
    let status = r.status();
    let v: Value = r.json().unwrap_or(json!({}));
    if !status.is_success() || v["access_token"].as_str().is_none() {
        return Err(format!("Token request failed ({status}): {} {}", v["error"].as_str().unwrap_or(""), v["error_description"].as_str().unwrap_or("")));
    }
    Ok(v)
}

fn parse_tokens(r: reqwest::blocking::Response, endpoint: &str, client: &str, requested: &str, old_refresh: Option<&str>) -> Result<Tokens, String> {
    let v = token_json(r)?;
    Ok(Tokens {
        access: v["access_token"].as_str().unwrap().to_string(),
        refresh: v["refresh_token"].as_str().map(String::from).or(old_refresh.map(String::from)),
        expires: v["expires_in"].as_u64().map(|s| Instant::now() + Duration::from_secs(s.saturating_sub(30))),
        token_endpoint: endpoint.to_string(),
        client_id: client.to_string(),
        scope: v["scope"].as_str().map(String::from).unwrap_or_else(|| requested.to_string()),
        scopes_offered: has_stalwart_scope(requested),
        scopes_requested: Some(stalwart_scopes(requested)),
        user: String::new(),
    })
}

/// What to do after a refresh attempt.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Another token is worth a try: one another instance stored, or ours when the stored one
    /// turned out dead (a write that failed after our last rotation leaves the stored one stale).
    Retry(String),
    /// The server rejected every token we have: the user must sign in again.
    NeedsSignIn,
    /// Network or server trouble: keep everything, try again later.
    Transient,
}

/// After a refresh attempt with `tried` (every token used so far, the last one just now): the
/// stored token first, then this session's own, each at most once, so the loop is over after at
/// most three requests and a dead sign-in is never retried.
pub fn next_token(tried: &[String], mine: &str, stored: Option<&str>, rejected: bool) -> Next {
    if !rejected { return Next::Transient; }
    [stored, Some(mine)].into_iter().flatten()
        .find(|c| !c.is_empty() && !tried.iter().any(|t| t == c))
        .map(|c| Next::Retry(c.to_string()))
        .unwrap_or(Next::NeedsSignIn)
}

/// Marker prefix of the error for an account that needs signing in again (never deleted).
pub const NEEDS_SIGN_IN: &str = "Session expired";

fn is_rejection(e: &str) -> bool {
    e.starts_with("Token request failed (4") && ["invalid_grant", "invalid_client", "unauthorized_client"].iter().any(|k| e.contains(k))
}

/// Cross-process lock for refreshing: an operating-system lock on a file in the config folder
/// (per profile). The system releases it when the holder dies, so it never goes stale. After
/// 15 s without it `acquire` gives up and the refresh goes ahead without it (adopting the
/// stored token below still covers a rotation by someone else).
pub(crate) struct RefreshLock(std::fs::File);
impl RefreshLock {
    pub(crate) fn acquire() -> Option<RefreshLock> { RefreshLock::acquire_within(Duration::from_secs(15)) }

    pub(crate) fn save_login(&self, id: &LoginId, entry: &Value) -> Result<LoginId, crate::login_store::Error> {
        let row = login_store().save(id, entry)?;
        ROTATIONS.lock().unwrap().remove(&row.key);
        Ok(row)
    }

    pub(crate) fn activate_login(&self, previous: &LoginId, observed: &LoginId, startup: bool) -> Result<LoginId, crate::login_store::Error> {
        login_store().activate(previous, observed, startup)
    }

    pub(crate) fn flush_saved_tokens(&self, key: &str) -> Option<&'static str> {
        let saved = flush_rotation(&login_store(), key);
        if !saved { retry_pending(key); }
        (!saved).then_some(SAVE_TOKEN_ERROR)
    }
    /// The lock, waiting at most `wait` for another mdmail holding it.
    fn acquire_within(wait: Duration) -> Option<RefreshLock> {
        let dir = crate::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(dir.join("oauth-refresh.lock")).ok()?;
        let start = Instant::now();
        loop {
            if f.try_lock().is_ok() { return Some(RefreshLock(f)); }
            if start.elapsed() > wait { return None; }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
impl Drop for RefreshLock {
    fn drop(&mut self) { let _ = self.0.unlock(); }
}

/// Whether a stored entry is the OAuth account this session belongs to: the same user, and the
/// same token endpoint when both sides know theirs (two servers may share a user name).
trait TokenServer {
    /// Exchange a refresh token: (access token, the new refresh token when the server rotates
    /// it, seconds the access token lives, 0 when not said).
    fn refresh(&self, endpoint: &str, client: &str, refresh_token: &str) -> Result<(String, Option<String>, u64), String>;
}

/// The real token endpoint over HTTP.
struct HttpServer;
impl TokenServer for HttpServer {
    fn refresh(&self, endpoint: &str, client: &str, rt: &str) -> Result<(String, Option<String>, u64), String> {
        let r = http().post(endpoint).form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", rt),
            ("client_id", client),
        ]).send().map_err(|e| e.to_string())?;
        let v = token_json(r)?;
        Ok((v["access_token"].as_str().unwrap_or("").to_string(), v["refresh_token"].as_str().map(String::from), v["expires_in"].as_u64().unwrap_or(0)))
    }
}

fn refresh_with(srv: &dyn TokenServer, t: &Tokens, rt: &str) -> Result<Tokens, String> {
    let (access, new, expires_in) = srv.refresh(&t.token_endpoint, &t.client_id, rt)?;
    Ok(Tokens {
        access,
        refresh: new.or(Some(rt.to_string())),
        expires: (expires_in > 0).then(|| Instant::now() + Duration::from_secs(expires_in.saturating_sub(30))),
        token_endpoint: t.token_endpoint.clone(),
        client_id: t.client_id.clone(),
        scope: t.scope.clone(),
        scopes_offered: t.scopes_offered,
        scopes_requested: t.scopes_requested.clone(),
        user: t.user.clone(),
    })
}

const SAVE_TOKEN_ERROR: &str = "Could not save the renewed sign-in. mdmail is using it for this session and will retry.";

#[derive(Clone)]
struct Rotation {
    previous: String,
    current: String,
    retrying: bool,
}

static ROTATIONS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Rotation>>> =
    std::sync::LazyLock::new(Default::default);

fn persist_rotation(store: &crate::login_store::Store<'_>, key: &str, rotation: &Rotation) -> Result<(), crate::login_store::Error> {
    store.update(key, |v| {
        if v["refresh"] != rotation.previous { return false; }
        v["refresh"] = json!(rotation.current);
        true
    })?;
    Ok(())
}

fn flush_rotation(store: &crate::login_store::Store<'_>, key: &str) -> bool {
    let Some(rotation) = ROTATIONS.lock().unwrap().get(key).cloned() else { return true; };
    let ok = persist_rotation(store, key, &rotation).is_ok();
    if ok { ROTATIONS.lock().unwrap().remove(key); }
    ok
}

pub fn flush_saved_tokens(key: &str) -> Option<&'static str> {
    let pending = ROTATIONS.lock().unwrap().contains_key(key);
    if !pending { return None; }
    let saved = RefreshLock::acquire().is_some_and(|_lock| flush_rotation(&login_store(), key));
    if !saved { retry_pending(key); }
    (!saved).then_some(SAVE_TOKEN_ERROR)
}

pub fn retry_pending(key: &str) {
    {
        let mut pending = ROTATIONS.lock().unwrap();
        let Some(rotation) = pending.get_mut(key) else { return; };
        if rotation.retrying { return; }
        rotation.retrying = true;
    }
    let key = key.to_owned();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(10));
        if !ROTATIONS.lock().unwrap().contains_key(&key) { break; }
        if RefreshLock::acquire().is_some_and(|_lock| flush_rotation(&login_store(), &key)) { break; }
    });
}

pub fn refresh(t: &Tokens) -> Result<Tokens, String> {
    let mine = t.refresh.as_deref().ok_or(format!("{NEEDS_SIGN_IN}; sign in again."))?;
    if t.user.is_empty() { return refresh_with(&HttpServer, t, mine); }
    let Some(_lock) = RefreshLock::acquire() else { return Err("The saved sign-in is busy. Try again.".into()); };
    let result = refresh_saved(&login_store(), &HttpServer, t);
    if matches!(result, Ok((_, false))) {
        let key = t.user.clone();
        retry_pending(&key);
        crate::ui::post::hop(move |sh, cx| sh.oauth_storage_warning(cx, &key, SAVE_TOKEN_ERROR));
    }
    result.map(|(tokens, _)| tokens)
}

fn refresh_saved(store: &crate::login_store::Store<'_>, server: &dyn TokenServer, t: &Tokens)
    -> Result<(Tokens, bool), String> {
    let key = &t.user;
    let expired = || format!("{NEEDS_SIGN_IN}; sign in again.");
    let index = store.read().map_err(|_| "Could not read the saved sign-in. Try again.".to_owned())?.ok_or_else(expired)?;
    let row = index.rows.iter().find(|row| &row.key == key).ok_or_else(expired)?;
    let entry = store.entry(row).map_err(|_| "The saved sign-in needs attention.".to_owned())?;
    if entry["endpoint"].as_str() != Some(&t.token_endpoint) || entry["client"].as_str() != Some(&t.client_id) {
        return Err(expired());
    }
    let disk = entry["refresh"].as_str().ok_or_else(expired)?;
    let pending = ROTATIONS.lock().unwrap().get(key).filter(|r| r.previous == disk || r.current == disk).cloned();
    let mut used = pending.as_ref().map_or(disk, |r| &r.current).to_owned();
    let mine = t.refresh.as_deref().ok_or_else(expired)?;
    let mut tried = Vec::new();
    loop {
        tried.push(used.clone());
        match refresh_with(server, t, &used) {
            Ok(tokens) => {
                let next = tokens.refresh.as_deref().unwrap_or(&used);
                if disk != next {
                    let mut pending = ROTATIONS.lock().unwrap();
                    let retrying = pending.get(key).is_some_and(|rotation| rotation.retrying);
                    pending.insert(key.clone(), Rotation { previous: disk.into(), current: next.into(), retrying });
                }
                return Ok((tokens, flush_rotation(store, key)));
            }
            Err(e) => match next_token(&tried, mine, Some(disk), is_rejection(&e)) {
                Next::Retry(token) => used = token,
                Next::Transient => return Err(e),
                Next::NeedsSignIn => return Err(format!("{NEEDS_SIGN_IN}; sign in again. ({e})")),
            },
        }
    }
}


/// Best-effort token revocation on sign-out (RFC 7009).
pub fn revoke(base: &str, account: &str, t: &Tokens) {
    let Ok(m) = discover(base, account) else { return };
    let Some(ep) = revocation_endpoint(&m, t) else { return };
    for (tok, hint) in [(t.refresh.as_deref(), "refresh_token"), (Some(t.access.as_str()), "access_token")] {
        if let Some(tok) = tok.filter(|tok| !tok.is_empty()) {
            let _ = http().post(ep.as_str()).form(&[("token", tok), ("token_type_hint", hint), ("client_id", &t.client_id)]).send();
        }
    }
}

fn revocation_endpoint(m: &Meta, t: &Tokens) -> Option<Url> {
    let bound = Url::parse(&t.token_endpoint).ok()?;
    let declared = Url::parse(&m.token).ok()?;
    let endpoint = Url::parse(m.revocation.as_deref()?).ok()?;
    (bound == declared && bound.origin() == endpoint.origin() && crate::jmap::secure_or_loopback(&endpoint)
        && endpoint.username().is_empty() && endpoint.password().is_none()).then_some(endpoint)
}

// ---- remembered sessions (secrets.rs: Credential Manager / Secret Service, one set per profile) ----

pub use crate::login_store::LoginId;

fn login_store() -> crate::login_store::Store<'static> {
    crate::login_store::Store::new(crate::secrets::store(), crate::profile::current(), &crate::config_dir())
}

const OLD_SIGNINS: [&str; 2] = ["accounts", "session"];

pub fn has_old_signins() -> bool {
    let backend: &dyn crate::secrets::Backend = crate::secrets::store();
    crate::fresh_start::completed(&crate::config_dir()) && OLD_SIGNINS.into_iter().any(|name| {
        backend.read_checked(&crate::secrets::target(crate::profile::current(), name)).is_ok_and(|entry| entry.is_some())
    })
}

fn remove_old_signins_with(backend: &dyn crate::secrets::Backend, profile: &str) -> bool {
    let mut complete = true;
    for name in OLD_SIGNINS {
        let target = crate::secrets::target(profile, name);
        backend.remove(&target);
        complete &= backend.read_checked(&target).is_ok_and(|entry| entry.is_none());
    }
    complete
}

#[test]
fn old_sign_in_removal_only_erases_the_two_profile_targets() {
    use crate::secrets::{target, testkit::Fake, Backend};
    let backend = Fake::default();
    let expected = [target("fixture", "accounts"), target("fixture", "session")];
    let kept = [target("fixture", "profile-for-v6/accounts-v6/login/fixture"), target("fixture", "admin"), target("other", "session")];
    for key in expected.iter().chain(&kept) { assert!(backend.write(key, "fixture")); }
    assert!(remove_old_signins_with(&backend, "fixture"));
    assert!(expected.iter().all(|key| backend.read(key).is_none()));
    assert!(kept.iter().all(|key| backend.read(key).is_some()));
}

pub fn remove_old_signins() -> bool {
    if !crate::fresh_start::completed(&crate::config_dir()) { return false; }
    let Some(_lock) = RefreshLock::acquire() else { return false; };
    remove_old_signins_with(crate::secrets::store(), crate::profile::current())
}

pub fn open_logins() -> Result<(), crate::login_store::Error> {
    let _lock = RefreshLock::acquire().ok_or(crate::login_store::Error::Read)?;
    let store = login_store();
    for row in store.pending()? { let _ = finish_removal(&store, &row); }
    Ok(())
}
/// Seed the demo's memory-only credential backend from synthetic account fixtures.
pub fn seed_demo_logins() {
    if !crate::ui::demo::enabled() { return; }
    let Ok(text) = std::fs::read_to_string(crate::config_dir().join("demo-logins.json")) else { return; };
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return; };
    let Some(fixtures) = value["accounts"].as_array() else { return; };
    for (i, fixture) in fixtures.iter().enumerate().rev() {
        let mut id = LoginId::from_entry(fixture);
        id.accounts = vec![format!("demo-{i}")];
        let mut secret = fixture.clone();
        let attention = secret["pass"] == "";
        if attention { secret["pass"] = json!("fixture"); }
        if let Ok(row) = save_login(&id, &secret) {
            if attention { change_saved_password(&row.key, "fixture", ""); }
        }
    }
}

pub fn login_keys() -> Vec<String> {
    descriptors().unwrap_or_default().into_iter().map(|r| r.key).collect()
}

pub fn descriptors() -> Result<Vec<LoginId>, crate::login_store::Error> {
    login_store().read()?.map(|index| index.rows).ok_or(crate::login_store::Error::Read)
}

pub fn with_inventory<T>(action: impl FnOnce(&[LoginId]) -> T) -> Result<T, crate::login_store::Error> {
    let _lock = RefreshLock::acquire().ok_or(crate::login_store::Error::Read)?;
    Ok(action(&descriptors()?))
}

fn draft_destination(login: &LoginId, rows: &[LoginId]) -> bool {
    login.verified_descriptor() && rows.iter().any(|row| {
        row.key == login.key && row.verified_descriptor() && row.descriptor_eq(login)
    })
}

pub fn can_restore_drafts(login: &LoginId) -> bool {
    with_inventory(|rows| draft_destination(login, rows)).unwrap_or(false)
}

pub fn login_label(key: &str) -> String {
    login_store().read().ok().flatten().into_iter().flat_map(|i| i.rows)
        .find(|row| row.key == key).map_or_else(|| key.to_owned(), |row| row.user)
}

pub fn checked_entry_by_key(key: &str) -> Result<Option<Value>, crate::login_store::Error> {
    let store = login_store();
    let index = store.read()?;
    index.as_ref().and_then(|index| index.rows.iter().find(|row| row.key == key))
        .map(|row| store.entry(row)).transpose()
}

pub fn entry_by_key(key: &str) -> Option<Value> { checked_entry_by_key(key).ok().flatten() }

pub fn save_login(id: &LoginId, entry: &Value) -> Result<LoginId, crate::login_store::Error> {
    RefreshLock::acquire().ok_or(crate::login_store::Error::Read)?.save_login(id, entry)
}

pub fn activate_login(previous: &LoginId, observed: &LoginId, startup: bool) -> Result<LoginId, crate::login_store::Error> {
    RefreshLock::acquire().ok_or(crate::login_store::Error::Read)?.activate_login(previous, observed, startup)
}

pub fn change_saved_password(key: &str, previous: &str, password: &str) -> bool {
    let Some(_lock) = RefreshLock::acquire() else { return false; };
    login_store().update(key, |secret| {
        if secret["pass"] != previous { return false; }
        secret["pass"] = json!(password);
        true
    }).unwrap_or(false)
}

#[derive(Clone)]
pub struct SavedLogin {
    pub id: LoginId,
    pub needs_attention: bool,
}

pub fn saved_logins() -> Vec<SavedLogin> {
    let store = login_store();
    store.read().ok().flatten().into_iter().flat_map(|i| i.rows).map(|id| {
        let needs_attention = !store.entry(&id).is_ok_and(|v| crate::restore::can_restore(&v));
        SavedLogin { id, needs_attention }
    }).collect()
}

pub fn saved_entry(id: &LoginId) -> Option<Value> {
    entry_by_key(&id.key)
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoginRemoval {
    Complete(Vec<LoginId>),
    InventoryUnavailable,
    Retry,
    Changed,
}

/// Remove the selected login and only its startup copy. Only an inventory read and updated
/// under the same lock can authorize cleanup of profile-wide account data.
pub fn forget_login(id: &LoginId) -> LoginRemoval {
    let Some(_lock) = RefreshLock::acquire() else { return LoginRemoval::InventoryUnavailable; };
    forget_with(&login_store(), id)
}

pub fn forget_login_with_tokens(id: &LoginId) -> (LoginRemoval, Option<Tokens>) {
    let Some(_lock) = RefreshLock::acquire() else { return (LoginRemoval::InventoryUnavailable, None); };
    forget_with_tokens(&login_store(), id)
}

fn forget_with_tokens(store: &crate::login_store::Store<'_>, id: &LoginId) -> (LoginRemoval, Option<Tokens>) {
    let tokens = if id.kind == "oauth" {
        store.entry(id).ok().and_then(|entry| {
            let refresh = entry["refresh"].as_str().filter(|value| !value.is_empty())?.to_owned();
            let rotation = ROTATIONS.lock().unwrap().get(&id.key).filter(|r| r.previous == refresh).map(|r| r.current.clone());
            Some(Tokens { access: String::new(), refresh: Some(rotation.unwrap_or(refresh)), expires: None,
                token_endpoint: entry["endpoint"].as_str()?.into(), client_id: entry["client"].as_str()?.into(), scope: entry["scope"].as_str().unwrap_or("").into(), scopes_offered: entry["scopesOffered"].as_bool().unwrap_or(false), scopes_requested: entry["scopesRequested"].as_str().map(String::from), user: id.key.clone() })
        })
    } else { None };
    let removal = forget_with(store, id);
    let tokens = matches!(removal, LoginRemoval::Complete(_)).then_some(tokens).flatten();
    (removal, tokens)
}

#[test]
fn disconnected_oauth_tokens_are_returned_for_revocation_only_after_erasure() {
    use crate::secrets::testkit::Fake;
    let backend = Fake::default();
    let root = std::env::temp_dir().join(crate::login_store::new_id());
    let store = crate::login_store::Store::new(&backend, "fixture", &root);
    let id = LoginId::from_entry(&json!({"user":"alice@example.test","server":"https://mail.example.test","kind":"oauth","accountIds":["fixture-account"]}));
    let row = store.save(&id, &json!({"refresh":"fixture-token","endpoint":"https://id.example.test/token","client":"fixture"})).unwrap();
    let mut stale = row.clone();
    stale.user = "another@example.test".into();
    let (result, tokens) = forget_with_tokens(&store, &stale);
    assert_eq!(result, LoginRemoval::Changed);
    assert!(tokens.is_none());
    let (result, tokens) = forget_with_tokens(&store, &row);
    assert_eq!(result, LoginRemoval::Complete(vec![]));
    assert!(store.entry(&row).unwrap()["refresh"].is_null());
    let tokens = tokens.unwrap();
    assert_eq!(tokens.refresh.as_deref(), Some("fixture-token"));
    let meta = |endpoint: &str| Meta { authorization: String::new(), token: tokens.token_endpoint.clone(),
        registration: None, revocation: Some(endpoint.into()), scope: String::new(), external: true };
    assert!(revocation_endpoint(&meta("https://id.example.test/revoke"), &tokens).is_some());
    assert!(revocation_endpoint(&meta("https://other.example.test/revoke"), &tokens).is_none());
    let _ = std::fs::remove_dir_all(root);
}

fn forget_with(store: &crate::login_store::Store<'_>, id: &LoginId) -> LoginRemoval {
    match store.remove(id).and_then(|rows| {
        store.erase_login(&id.key)?;
        Ok(rows)
    }) {
        Ok(rows) => LoginRemoval::Complete(rows),
        Err(crate::login_store::Error::Read) => LoginRemoval::InventoryUnavailable,
        Err(crate::login_store::Error::Changed) => LoginRemoval::Changed,
        Err(_) => LoginRemoval::Retry,
    }
}

fn finish_removal(store: &crate::login_store::Store<'_>, id: &LoginId) -> Result<(), crate::login_store::Error> {
    store.finish_delete(&id.key, |removed, inventory| {
        let scoped = crate::signout::wipe_login(removed);
        scoped & (!inventory.is_empty() || crate::signout::wipe_last_locked())
    })?;
    ROTATIONS.lock().unwrap().remove(&id.key);
    Ok(())
}

pub fn cleanup_login(id: &LoginId) -> bool {
    let Some(_lock) = RefreshLock::acquire() else { return false; };
    finish_removal(&login_store(), id).is_ok()
}

/// A delayed shared-data wipe must check the store again when it actually runs.
pub fn with_empty_inventory(action: impl FnOnce()) -> bool {
    let Some(_lock) = RefreshLock::acquire() else { return false; };
    if !login_store().read().ok().flatten().is_some_and(|i| i.fully_removed()) {
        return false;
    }
    action();
    true
}

/// The stored session, told apart: nothing stored, something stored that cannot be read, or the
/// session.
#[derive(Clone, Debug, PartialEq)]
pub enum Remembered {
    Missing,
    Unreadable,
    Some(Value),
}

/// The stored session of this profile, "missing" told apart from "unreadable".
pub fn remembered_status() -> Remembered { remembered_status_with_source().0 }

/// [`remembered_status`], and where the entry came from (for the start-up diagnostic line).
pub fn remembered_status_with_source() -> (Remembered, crate::secrets::Source) {
    let store = login_store();
    let status = match store.read() {
        Ok(Some(i)) => i.startup.map_or(Remembered::Missing, |key| {
            i.rows.iter().find(|row| row.key == key).map(|row| {
                store.entry(row).unwrap_or_else(|_| json!(row))
            })
                .map_or(Remembered::Unreadable, Remembered::Some)
        }),
        Ok(None) => Remembered::Missing,
        Err(_) => Remembered::Unreadable,
    };
    (status, crate::secrets::Source::New)
}

pub fn remembered() -> Option<Value> {
    match remembered_status() { Remembered::Some(v) => Some(v), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A registration endpoint that hands out a new id per request and counts them.
    fn fake_registration() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/register", l.local_addr().unwrap());
        let n = std::sync::Arc::new(AtomicUsize::new(0));
        let count = n.clone();
        std::thread::spawn(move || {
            for sock in l.incoming() {
                let mut sock = sock.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let id = count.fetch_add(1, Ordering::SeqCst) + 1;
                let body = format!("{{\"client_id\":\"dyn-{id}\"}}");
                let _ = sock.write_all(format!("HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (url, n)
    }

    #[test]
    fn a_client_is_registered_on_every_sign_in_and_never_reused() {
        let (url, n) = fake_registration();
        let meta = Meta { authorization: String::new(), token: String::new(), registration: Some(url), revocation: None, scope: String::new(), external: false };
        let a = client_id(&meta, "http://127.0.0.1:1/callback", "mdmail", "openid");
        let b = client_id(&meta, "http://127.0.0.1:1/callback", "mdmail", "openid");
        assert_eq!((a.as_str(), b.as_str()), ("dyn-1", "dyn-2"));
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 2);
        let none = Meta { registration: None, ..meta.clone() };
        assert_eq!(client_id(&none, "http://127.0.0.1:1/callback", "mdmail", "openid"), "mdmail");
        let dead = Meta { registration: Some("http://127.0.0.1:1/register".into()), ..meta };
        assert_eq!(client_id(&dead, "http://127.0.0.1:1/callback", "mdmail", "openid"), "mdmail");
    }

    #[test]
    fn stalwart_scopes_are_told_apart_and_removed_for_the_retry() {
        let full = "openid urn:stalwart:oauth:scope:security urn:ietf:params:oauth:scope:mail";
        assert!(has_stalwart_scope(full) && !has_stalwart_scope("openid mail"));
        assert_eq!(without_stalwart_scopes(full), "openid urn:ietf:params:oauth:scope:mail");
    }

    #[test]
    fn scope_asks_for_security_and_settings_when_offered_and_never_full() {
        let all = json!(["openid","offline_access","urn:ietf:params:oauth:scope:mail","urn:stalwart:oauth:scope:security","urn:stalwart:oauth:scope:settings","urn:stalwart:oauth:scope:full"]);
        let got = pick_scope(&all);
        let l: Vec<&str> = got.split(' ').collect();
        assert!(l.contains(&"urn:stalwart:oauth:scope:security") && l.contains(&"urn:stalwart:oauth:scope:settings"));
        assert!(l.contains(&"urn:ietf:params:oauth:scope:mail") && l.contains(&"openid"));
        assert!(!got.contains(":full"));
        let old = json!(["openid","urn:ietf:params:oauth:scope:mail","urn:stalwart:oauth:scope:full"]);
        let got = pick_scope(&old);
        assert!(!got.contains("stalwart") && got.contains("mail"));
        assert!(!pick_scope(&Value::Null).contains("stalwart"));
    }
    use crate::secrets::testkit::Fake;

    #[test]
    fn draft_restore_requires_a_current_verified_login_with_a_server() {
        let valid = LoginId::from_entry(&json!({"user":"mail","server":"https://mx.test/work","kind":"password","accountIds":["1"]})).new();
        let mut broken = valid.clone();
        broken.server.clear();
        assert!(!draft_destination(&broken, std::slice::from_ref(&broken)));
        assert!(!draft_destination(&valid, &[]));
        assert!(!draft_destination(&valid, std::slice::from_ref(&broken)));
        let other = valid.clone().new();
        assert!(!draft_destination(&other, std::slice::from_ref(&valid)));
        assert!(draft_destination(&valid, std::slice::from_ref(&valid)));
    }

    #[test]
    fn removal_does_not_report_success_before_credential_erasure_is_verified() {
        let backend = Fake::default();
        let dir = std::env::temp_dir().join(crate::login_store::new_id());
        let store = crate::login_store::Store::new(&backend, "fixture", &dir);
        let login = LoginId::from_entry(&json!({"user":"mail","server":"https://mx.test/work","kind":"password","accountIds":["1"]}));
        let row = store.save(&login, &json!({"pass":"fixture"})).unwrap();
        backend.unreadable.set(Some(Box::leak(row.key.clone().into_boxed_str())));
        assert_eq!(forget_with(&store, &row), LoginRemoval::InventoryUnavailable);
        backend.unreadable.set(None);
        assert_eq!(forget_with(&store, &row), LoginRemoval::Complete(vec![]));
        assert!(!crate::restore::can_restore(&store.entry(&row).unwrap()));
        assert_eq!(store.pending().unwrap(), [row]);
        std::fs::remove_dir_all(dir).unwrap();
    }


    fn tried(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn rotated_elsewhere_retries_with_stored() {
        assert_eq!(next_token(&tried(&["old"]), "old", Some("new"), true), Next::Retry("new".into()));
    }

    #[test]
    fn unchanged_rejection_needs_sign_in() {
        assert_eq!(next_token(&tried(&["old"]), "old", Some("old"), true), Next::NeedsSignIn);
        assert_eq!(next_token(&tried(&["old"]), "old", None, true), Next::NeedsSignIn);
        assert_eq!(next_token(&tried(&["old"]), "old", Some(""), true), Next::NeedsSignIn);
    }

    #[test]
    fn stale_stored_token_falls_back_to_our_own() {
        // our last rotation could not be written: the keyring still has the dead token
        assert_eq!(next_token(&tried(&["dead"]), "mine", Some("dead"), true), Next::Retry("mine".into()));
        assert_eq!(next_token(&tried(&["dead"]), "mine", None, true), Next::Retry("mine".into()));
    }

    #[test]
    fn every_token_is_tried_once_then_the_user_signs_in() {
        // stored, then ours, then nothing: a rejected sign-in is never retried in a loop
        let mut t = tried(&["stored"]);
        assert_eq!(next_token(&t, "mine", Some("stored"), true), Next::Retry("mine".into()));
        t.push("mine".into());
        assert_eq!(next_token(&t, "mine", Some("stored"), true), Next::NeedsSignIn);
        // a third token appearing meanwhile (a third instance) is tried too, and then it ends
        assert_eq!(next_token(&t, "mine", Some("third"), true), Next::Retry("third".into()));
        t.push("third".into());
        assert_eq!(next_token(&t, "mine", Some("third"), true), Next::NeedsSignIn);
    }

    #[test]
    fn network_error_keeps_and_retries_later() {
        assert_eq!(next_token(&tried(&["old"]), "old", Some("new"), false), Next::Transient);
        assert_eq!(next_token(&tried(&["old"]), "old", Some("old"), false), Next::Transient);
        assert!(!is_rejection("error sending request"));
        assert!(is_rejection("Token request failed (400 Bad Request): invalid_grant "));
        assert!(!is_rejection("Token request failed (503 Service Unavailable):  "));
        assert!(!is_rejection("error sending request: timed out"));
    }

    const EP: &str = "https://one.example.test/token";

    #[test]
    fn the_refresh_lock_excludes_a_second_holder_until_released() {
        let dir = std::env::temp_dir().join(format!("mdmail-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(dir.join("l.lock")).unwrap();
        let (a, b) = (open(), open());
        assert!(a.try_lock().is_ok());
        assert!(b.try_lock().is_err());
        a.unlock().unwrap();
        assert!(b.try_lock().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- the 0.1.0 -> 0.1.1 upgrade, against a fake secret store and a fake token endpoint ----

    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;

    /// A token endpoint: a refresh token in `dead` is refused with invalid_grant; a rotating one
    /// kills the token it was given and issues a new one, a stateless one issues none.
    struct FakeServer { dead: RefCell<HashSet<String>>, rotate: bool, issued: Cell<u32> }
    impl FakeServer {
        fn new(rotate: bool, dead: &[&str]) -> FakeServer {
            FakeServer { dead: RefCell::new(dead.iter().map(|s| s.to_string()).collect()), rotate, issued: Cell::new(0) }
        }
    }
    impl TokenServer for FakeServer {
        fn refresh(&self, _: &str, _: &str, rt: &str) -> Result<(String, Option<String>, u64), String> {
            if self.dead.borrow().contains(rt) { return Err("Token request failed (400 Bad Request): invalid_grant ".into()); }
            if !self.rotate { return Ok(("access".into(), None, 3600)); }
            self.issued.set(self.issued.get() + 1);
            self.dead.borrow_mut().insert(rt.to_string());
            Ok(("access".into(), Some(format!("r_new{}", self.issued.get())), 3600))
        }
    }

    #[test]
    fn a_rotated_token_survives_a_failed_save_and_is_used_for_the_next_refresh() {
        let b = Fake::default();
        let dir = std::env::temp_dir().join(format!("mdmail-rotation-{}", crate::login_store::new_id()));
        let store = crate::login_store::Store::new(&b, "fixture", &dir);
        let saved = json!({"kind":"oauth","server":"https://mail.example.test","user":"fixture","accountIds":["one"],"refresh":"current","endpoint":EP,"client":"c"});
        let login = store.save(&LoginId::from_entry(&saved), &saved).unwrap();
        let t = Tokens { access: String::new(), refresh: Some("current".into()), expires: None,
            token_endpoint: EP.into(), client_id: "c".into(), scope: String::new(), scopes_offered: false, scopes_requested: None, user: login.key.clone() };
        let server = FakeServer::new(true, &[]);
        // A failed save retains the newest refresh token in memory.
        b.fail_writes.set(true);
        let (first, _) = refresh_saved(&store, &server, &t).unwrap();
        assert_eq!(first.user, login.key);
        assert_eq!(store.entry(&login).unwrap()["refresh"], "current");
        b.fail_writes.set(true);
        assert!(!flush_rotation(&store, &login.key));
        let (second, saved) = refresh_saved(&store, &server, &t).unwrap();
        assert!(!saved);
        assert_eq!(second.refresh.as_deref(), Some("r_new2"));
        assert_eq!(store.entry(&login).unwrap()["refresh"], "current");
        b.fail_writes.set(false);
        assert!(flush_rotation(&store, &login.key));
        assert_eq!(store.entry(&login).unwrap()["refresh"], "r_new2");
        assert!(!ROTATIONS.lock().unwrap().contains_key(&login.key));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn killing_restore_during_discovery_keeps_the_rotated_token() {
        use crate::secrets::Backend;
        use std::{io::{BufRead, BufReader, Write}, path::PathBuf};

        // A fixture vault that survives the test worker being killed. Neither process uses the OS vault.
        struct DiskVault(PathBuf);
        impl DiskVault {
            fn file(&self, key: &str) -> PathBuf { self.0.join(key.replace('/', "_")) }
        }
        impl Backend for DiskVault {
            fn read(&self, key: &str) -> Option<String> { std::fs::read_to_string(self.file(key)).ok() }
            fn write(&self, key: &str, value: &str) -> bool { crate::settings::write_text(&self.file(key), value).is_ok() }
            fn remove(&self, key: &str) { let _ = std::fs::remove_file(self.file(key)); }
            fn read_legacy(&self, _: &str) -> Option<String> { None }
            fn remove_legacy(&self, _: &str) {}
        }

        const CHILD: &str = "MDMAIL_FIXTURE_KILL_DISCOVERY";
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = PathBuf::from(dir);
            let vault = DiskVault(dir.join("vault"));
            let store = crate::login_store::Store::new(&vault, "fixture", &dir);
            let row = store.read().unwrap().unwrap().rows.remove(0);
            let entry = store.entry(&row).unwrap();
            let tokens = Tokens { access: String::new(), refresh: entry["refresh"].as_str().map(str::to_owned), expires: None,
                token_endpoint: entry["endpoint"].as_str().unwrap().into(), client_id: "c".into(), scope: String::new(), scopes_offered: false, scopes_requested: None, user: row.key };
            let _ = crate::jmap::Client::connect_oauth_with(&row.server, tokens, |tokens| {
                refresh_saved(&store, &HttpServer, tokens).map(|(tokens, _)| tokens)
            });
            panic!("worker should have been stopped during the session request");
        }

        let dir = std::env::temp_dir().join(format!("mdmail-kill-restore-{}", crate::login_store::new_id()));
        let vault = DiskVault(dir.join("vault"));
        let store = crate::login_store::Store::new(&vault, "fixture", &dir);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let saved = json!({"kind":"oauth","server":server,"user":"hint","accountIds":["one"],"refresh":"before", "endpoint":format!("{server}/token"),"client":"c"});
        let row = store.save(&LoginId::from_entry(&saved), &saved).unwrap();
        let (hit, wait) = std::sync::mpsc::channel();
        let (finish, hold) = std::sync::mpsc::channel();
        let fixture = std::thread::spawn(move || {
            let exchange = |prefix: &str| {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
                let mut headers = BufReader::new(&mut stream).lines();
                assert!(headers.next().unwrap().unwrap().starts_with(prefix));
                for line in headers { if line.unwrap().is_empty() { break; } }
                stream
            };
            let mut token = exchange("POST /token ");
            let body = r#"{"access_token":"bearer-fixture","refresh_token":"after","expires_in":3600}"#;
            write!(token, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            drop(token);
            let _request = exchange("GET /.well-known/jmap ");
            hit.send(()).unwrap();
            let _ = hold.recv_timeout(Duration::from_secs(12));
        });
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "oauth::tests::killing_restore_during_discovery_keeps_the_rotated_token"])
            .env(CHILD, &dir).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        { use std::os::windows::process::CommandExt; command.creation_flags(0x0800_0000); }
        let mut worker = command.spawn().unwrap();
        let discovery = wait.recv_timeout(Duration::from_secs(12));
        let _ = worker.kill();
        let _ = worker.wait();
        let _ = finish.send(());
        assert!(discovery.is_ok());
        fixture.join().unwrap();
        assert_eq!(store.entry(&row).unwrap()["refresh"], "after");
        let _ = std::fs::remove_dir_all(dir);
    }

}
