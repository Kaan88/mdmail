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
use zeroize::Zeroizing;

const DATA_SCOPE_PREFIX: &str = "urn:ietf:params:oauth:scope:";
const WANTED: [&str; 4] = ["openid", "email", "profile", "offline_access"];
/// Stalwart scopes (v1.0.2+) that gate app passwords, API keys, passkeys, password change (`security`)
/// and account settings and encryption keys (`settings`).
const STALWART_SCOPES: [&str; 2] = ["urn:stalwart:oauth:scope:security", "urn:stalwart:oauth:scope:settings"];
pub const FULL_SCOPE: &str = "urn:stalwart:oauth:scope:full";
pub const REDIRECT: &str = "http://127.0.0.1:8791/callback";

pub struct OwnClient {
    pub id: String,
    pub secret: Option<Zeroizing<String>>,
}

impl OwnClient {
    fn from_value(v: &Value) -> Option<Self> {
        Some(Self {
            id: v["id"].as_str().filter(|s| !s.is_empty())?.into(),
            secret: saved_client_secret(v, "secret"),
        })
    }
}

pub fn saved_client_secret(v: &Value, key: &str) -> Option<Zeroizing<String>> {
    v[key].as_str().filter(|s| !s.is_empty()).map(|s| Zeroizing::new(s.to_owned()))
}

pub fn own_client(server: &str, account: &str) -> Result<Option<OwnClient>, String> {
    if account.is_empty() { return Ok(None); }
    login_store().own_client(server, account).map(|v| v.as_ref().and_then(OwnClient::from_value))
        .map_err(|_| "Couldn't read Your own sign-in client from this device's credential store.".into())
}

pub fn save_own_client(login: &LoginId, id: &str, secret: &str, remove_secret: bool) -> Result<bool, String> {
    let fail = || "Couldn't save Your own sign-in client in this device's credential store.".to_owned();
    let _lock = RefreshLock::acquire().ok_or_else(fail)?;
    let store = login_store();
    let previous = own_client(&login.server, &login.user)?;
    let secret = if id.is_empty() || remove_secret { None }
        else if !secret.is_empty() { Some(Zeroizing::new(secret.to_owned())) }
        else { previous.filter(|c| c.id == id).and_then(|c| c.secret) };
    store.save_own_client(login, &json!({"id": id, "secret": secret.as_deref()})).map_err(|_| fail())?;
    Ok(secret.is_some())
}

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

#[derive(Clone)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires: Option<Instant>,
    pub token_endpoint: String,
    pub client_id: String,
    /// Bound to this grant so edits to the client setting do not change refresh or revocation.
    pub client_secret: Option<Zeroizing<String>>,
    pub password_code: bool,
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

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens").field("expires", &self.expires).finish_non_exhaustive()
    }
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
    discover_for(base, account, false)
}

fn discover_for(base: &str, account: &str, local: bool) -> Result<Meta, String> {
    discover_checked(base, account, local, &|| Ok(()))
}

fn discover_checked(base: &str, account: &str, local: bool, check: &dyn Fn() -> Result<(), String>) -> Result<Meta, String> {
    let c = http();
    let mut own_doc: Option<Value> = None;
    for wk in ["/.well-known/oauth-authorization-server", "/.well-known/openid-configuration"] {
        check()?;
        if let Ok(r) = c.get(format!("{base}{wk}")).send() {
            if r.status().is_success() {
                if let Ok(v) = r.json::<Value>() { own_doc = Some(v); break; }
            }
        }
    }
    if !account.trim().is_empty() {
        check()?;
        if let Ok(r) = c.get(format!("{base}/api/discover/{}", urlencode(account.trim()))).send() {
            if r.status().is_success() {
                if let Ok(doc) = r.json::<Value>() {
                    if let Some(a) = doc["authorization_endpoint"].as_str() {
                        let own = a.starts_with('/')
                            || Url::parse(a).ok().map(|u| u.origin().ascii_serialization()) == Some(origin(base))
                            || own_doc.as_ref().and_then(|d| d["authorization_endpoint"].as_str()) == Some(a);
                        if own || !local {
                            if let Some(m) = meta_from(&doc, base, own) { return Ok(m); }
                        }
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
    getrandom::fill(&mut buf).expect("rng");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

fn requested_scope(scope: &str, own: bool) -> String {
    scope.split_whitespace().filter(|s| *s != FULL_SCOPE)
        .chain(own.then_some(FULL_SCOPE)).collect::<Vec<_>>().join(" ")
}

fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
}

fn has_stalwart_scope(scope: &str) -> bool { scope.split_whitespace().any(|w| STALWART_SCOPES.contains(&w)) }

/// The Stalwart scopes in `scope`, space-separated.
fn stalwart_scopes(scope: &str) -> String {
    scope.split_whitespace().filter(|w| STALWART_SCOPES.contains(w) || *w == FULL_SCOPE).collect::<Vec<_>>().join(" ")
}

/// Whether a browser sign-in asked for a Stalwart scope the server did not grant (signing in again
/// may grant it). A session saved before the requested scopes were kept: it was offered them and
/// lacks one, or no scope was recorded at all.
pub fn lacks_requested_scope(t: &Tokens) -> bool {
    let granted = |n: &str| t.scope.split_whitespace().any(|g| g == n);
    if granted(FULL_SCOPE) { return false; }
    match &t.scopes_requested {
        Some(requested) => requested.split_whitespace().any(|n| (STALWART_SCOPES.contains(&n) || n == FULL_SCOPE) && !granted(n)),
        None => STALWART_SCOPES.iter().any(|n| !granted(n)) && (t.scope.is_empty() || t.scopes_offered),
    }
}

fn without_stalwart_scopes(scope: &str) -> String {
    scope.split_whitespace().filter(|w| !STALWART_SCOPES.contains(w)).collect::<Vec<_>>().join(" ")
}

/// Use the account's configured client, or register a public client for this sign-in.
/// Stalwart signs a self-registered id with its OAuth key, so an id kept from an
/// earlier sign-in stops decoding after a reinstall or key change, and the browser then stops at
/// `invalid_client` without coming back. Nothing is kept; `oauth-clients.json` is no longer used.
fn client_id(m: &Meta, redirect: &str, fallback: &str, scope: &str, own: Option<&OwnClient>) -> String {
    if let Some(client) = own { return client.id.clone(); }
    let Some(reg) = m.registration.as_ref().filter(|r| check_endpoint(r).is_ok()) else { return fallback.to_string() };
    let body = json!({
        "client_name": "mdmail",
        "redirect_uris": [redirect, REDIRECT, "http://127.0.0.1/callback"],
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

pub enum BrowserUpdate<'a> { Opened(&'a str), Note(&'a str) }

/// Run the interactive browser sign-in. Blocks until the browser comes back (5 minutes max).
/// `gen`: the session generation the sign-in belongs to (`app::session_gen`); a Cancel or a
/// sign-out bumps it, and the sign-in then stops before the browser opens or while it waits.
pub fn sign_in(base: &str, account: &str, fallback_client: &str, own: Option<&OwnClient>, gen: u64, update: &dyn Fn(BrowserUpdate<'_>)) -> Result<Tokens, String> {
    let cancelled = || !crate::app::is_attempt(gen);
    if cancelled() { return Err("Sign-in cancelled.".into()); }
    let meta = discover_for(base, account, own.is_some())?;
    check_endpoint(&meta.authorization)?;
    check_endpoint(&meta.token)?;
    // fixed port so a pre-registered client can list an exact redirect URI
    let listener = TcpListener::bind("127.0.0.1:8791").or_else(|e| {
        if own.is_some() { Err(e) } else { TcpListener::bind("127.0.0.1:0") }
    }).map_err(|_| "Could not open the browser sign-in callback. Close any other sign-in and try again.".to_owned())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let mut scope = requested_scope(&meta.scope, own.is_some());
    loop {
        let client = client_id(&meta, &redirect, fallback_client, &scope, own);
        let secret = own.and_then(|c| c.secret.as_ref());
        match authorize(&meta, &listener, &redirect, &client, secret, &scope, account, gen, update) {
            // this server (or this configured client) refuses the Stalwart scopes: ask without them
            Err(e) if own.is_none() && e.contains("invalid_scope") && has_stalwart_scope(&scope) => {
                scope = without_stalwart_scopes(&scope);
                update(BrowserUpdate::Note(REDUCED_NOTE));
            }
            Err(e) if own.is_some() && e.contains("invalid_scope") => return Err(login_refusal("invalid_scope", true)),
            Err(e) if own.is_some() && e.contains("invalid_request") => return Err(login_refusal("invalid_request", true)),
            r => return r,
        }
    }
}

fn authorize(meta: &Meta, listener: &TcpListener, redirect: &str, client: &str, secret: Option<&Zeroizing<String>>, scope: &str, account: &str, gen: u64, update: &dyn Fn(BrowserUpdate<'_>)) -> Result<Tokens, String> {
    let cancelled = || !crate::app::is_attempt(gen);
    let verifier = random(48);
    let challenge = pkce_challenge(&verifier);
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
    update(BrowserUpdate::Opened(url.as_str()));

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
    if cancelled() { return Err("Sign-in cancelled.".into()); }
    exchange_code(&meta.token, client, secret, &code, redirect, &verifier, scope)
}

/// Codes, tokens and client secrets go only to https, or to this computer: the server's own
/// document can name a sign-in service elsewhere.
fn check_endpoint(endpoint: &str) -> Result<(), String> {
    if Url::parse(endpoint).is_ok_and(|u| crate::jmap::secure_or_loopback(&u)) { Ok(()) }
    else { Err("The server's sign-in address is not https, so nothing was sent. Ask your administrator to correct it.".into()) }
}

fn token_post(endpoint: &str, secret: Option<&Zeroizing<String>>, params: &[(&str, &str)]) -> Result<reqwest::blocking::Response, String> {
    check_endpoint(endpoint)?;
    let mut form = params.to_vec();
    if let Some(secret) = secret { form.push(("client_secret", secret)); }
    http().post(endpoint).form(&form).send().map_err(|e| e.to_string())
}

fn exchange_code(endpoint: &str, client: &str, secret: Option<&Zeroizing<String>>, code: &str, redirect: &str, verifier: &str, scope: &str) -> Result<Tokens, String> {
    let r = token_post(endpoint, secret, &[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect),
        ("client_id", client),
        ("code_verifier", verifier),
    ])?;
    let mut tokens = parse_tokens(r, endpoint, client, scope)?;
    tokens.client_secret = secret.cloned();
    Ok(tokens)
}

pub const WRONG_CODE: &str = "That code didn't work. Codes change every 30 seconds. Use the one showing now.";
pub const PASSWORD_OR_CODE: &str = "The server didn't accept the password or authenticator code. Check your password and use the current code.";
const LOGIN_SCOPE: &str = "openid offline_access urn:ietf:params:oauth:scope:mail urn:ietf:params:oauth:scope:contacts urn:ietf:params:oauth:scope:calendars urn:ietf:params:oauth:scope:files";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PasswordLogin<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    account_name: &'a str,
    account_secret: &'a str,
    mfa_token: &'a str,
    // Stalwart 0.16 reads the individual parameters.
    client_id: &'a str,
    redirect_uri: &'static str,
    code_challenge: &'a str,
    code_challenge_method: &'static str,
    scope: &'a str,
    // Stalwart 1.0 reads the authorization query. The sign-in form supplies consent.
    query: String,
    consent: bool,
}

impl<'a> PasswordLogin<'a> {
    fn new(account: &'a str, password: &'a str, otp: &'a str, client: &'a str, challenge: &'a str, scope: &'a str, state: &str) -> Self {
        let query = Url::parse_with_params(REDIRECT, &[
            ("response_type", "code"), ("client_id", client), ("redirect_uri", REDIRECT),
            ("state", state), ("scope", scope), ("code_challenge", challenge), ("code_challenge_method", "S256"),
        ]).expect("valid loopback URL");
        Self { kind: "authCode", account_name: account, account_secret: password, mfa_token: otp,
            client_id: client, redirect_uri: REDIRECT, code_challenge: challenge, code_challenge_method: "S256", scope,
            query: query.query().unwrap_or_default().into(), consent: true }
    }
}

enum LoginAnswer { Code(Zeroizing<String>), Refused(String) }

fn password_login_answer(v: &Value, state: &str) -> LoginAnswer {
    let location = || v["location"].as_str().and_then(|s| Url::parse(s).ok())
        .filter(|u| u.origin().ascii_serialization() == origin(REDIRECT) && u.path() == "/callback")
        .map(|u| u.query_pairs().into_owned().collect::<std::collections::HashMap<_, _>>());
    let error = match v["type"].as_str() {
        Some("authenticated") => {
            if let Some(code) = v["client_code"].as_str().or_else(|| v["clientCode"].as_str()).filter(|s| !s.is_empty()) {
                return LoginAnswer::Code(Zeroizing::new(code.into()));
            }
            if let Some(mut params) = location() {
                if params.get("state").map(String::as_str) != Some(state) {
                    return LoginAnswer::Refused("state_mismatch".into());
                }
                if let Some(code) = params.remove("code").filter(|s| !s.is_empty()) {
                    return LoginAnswer::Code(Zeroizing::new(code));
                }
            }
            "missing_code"
        }
        Some("mfaRequired") => "mfa_required",
        Some("failure" | "denied") => "invalid_credentials",
        Some("expired") => "expired",
        Some("invalid") => v["error"].as_str().unwrap_or("invalid_request"),
        Some("redirect") => return LoginAnswer::Refused(location().and_then(|mut p| p.remove("error")).unwrap_or_default()),
        _ => "invalid_request",
    };
    LoginAnswer::Refused(error.into())
}

fn login_refusal(error: &str, own: bool) -> String {
    match error {
        "mfa_required" => WRONG_CODE,
        "invalid_credentials" => PASSWORD_OR_CODE,
        "invalid_request" if own => return format!("Check that the redirect URI for Your own sign-in client in Stalwart is exactly {REDIRECT}."),
        "invalid_client" | "invalid_scope" if own =>
            "Stalwart refused your sign-in client. Check its client ID, redirect address and allowed scopes in Stalwart, then check Your own sign-in client in Password & sign-in.",
        "invalid_client" => "Stalwart didn't accept mdmail's sign-in client. Check whether OAuth client registration is enabled, or use browser sign-in.",
        "expired" => "Your password has expired. Open your server's sign-in page to change it.",
        "state_mismatch" => "Sign-in state mismatch. Start sign-in again.",
        "endpoint_missing" => "This server doesn't offer password and authenticator code sign-in here. Use your browser or an app password.",
        "unreachable" => "Couldn't reach the server to check your password and code. Try again.",
        "insecure_transport" => PASSWORD_CODE_HTTPS,
        "rate_limited" => "Too many sign-in attempts. Wait a moment and try again.",
        _ => "The server couldn't complete password and authenticator code sign-in. Try again or sign in with your browser.",
    }.into()
}

pub const PASSWORD_CODE_HTTPS: &str = "Password and authenticator code sign-in requires HTTPS. HTTP is allowed only on this computer. Enter an HTTPS server address and try again.";

pub fn check_password_code_transport(base: &str) -> Result<(), String> {
    let url = Url::parse(base).map_err(|_| "Enter a valid mail server address.".to_owned())?;
    if crate::jmap::secure_or_loopback(&url) { Ok(()) } else { Err(PASSWORD_CODE_HTTPS.into()) }
}

struct LoginBody(Zeroizing<Vec<u8>>);
impl AsRef<[u8]> for LoginBody {
    fn as_ref(&self) -> &[u8] { &self.0 }
}

fn request_password_code(base: &str, login: &PasswordLogin<'_>, state: &str) -> LoginAnswer {
    if check_password_code_transport(base).is_err() {
        return LoginAnswer::Refused("insecure_transport".into());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    if serde_json::to_writer(&mut *bytes, login).is_err() {
        return LoginAnswer::Refused("invalid_request".into());
    }
    let len = bytes.len() as u64;
    let response = http().post(format!("{base}/api/auth"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(reqwest::blocking::Body::sized(std::io::Cursor::new(LoginBody(bytes)), len))
        .send();
    let Ok(response) = response else { return LoginAnswer::Refused("unreachable".into()) };
    match response.status().as_u16() {
        200 => password_login_answer(&response.json().unwrap_or(Value::Null), state),
        401 => LoginAnswer::Refused("invalid_credentials".into()),
        402 => LoginAnswer::Refused("mfa_required".into()),
        404 => LoginAnswer::Refused("endpoint_missing".into()),
        429 => LoginAnswer::Refused("rate_limited".into()),
        _ => LoginAnswer::Refused("invalid_request".into()),
    }
}

struct PasswordCodeGrant {
    client: String,
    scope: String,
}

/// Server and client information resolved before showing the authenticator-code field.
pub struct PreparedPasswordCode {
    pub base: String,
    account: String,
    token: String,
    own: Option<OwnClient>,
    grant: PasswordCodeGrant,
    reduced: Option<PasswordCodeGrant>,
    use_reduced: std::sync::atomic::AtomicBool,
}

impl PreparedPasswordCode {
    fn new(base: &str, account: &str, token: String, own: Option<OwnClient>, grant: PasswordCodeGrant, reduced: Option<PasswordCodeGrant>) -> Self {
        Self { base: base.into(), account: account.into(), token, own, grant, reduced, use_reduced: false.into() }
    }

    pub fn demo() -> Self {
        Self::new("https://example.test", "", String::new(), None,
            PasswordCodeGrant { client: String::new(), scope: String::new() }, None)
    }
}

pub fn prepare_password_code(base: &str, account: &str, own: Option<OwnClient>, check: &dyn Fn() -> Result<(), String>) -> Result<PreparedPasswordCode, String> {
    check()?;
    check_password_code_transport(base)?;
    let discovered = discover_checked(base, account, true, check);
    check()?;
    let mut meta = discovered.unwrap_or_else(|_| Meta {
        authorization: String::new(), token: format!("{base}/auth/token"),
        registration: None, revocation: None, scope: LOGIN_SCOPE.into(), external: false,
    });
    meta.registration.get_or_insert_with(|| format!("{base}/auth/register"));
    let scope = requested_scope(if meta.scope.is_empty() { LOGIN_SCOPE } else { &meta.scope }, own.is_some());
    let client = client_id(&meta, REDIRECT, "mdmail", &scope, own.as_ref());
    check()?;
    // A registration with broader scopes also allows fewer. If registration failed, prepare
    // a second registration without the optional Stalwart scopes while the user has no code yet.
    let reduced = if own.is_none() && has_stalwart_scope(&scope) {
        let scope = without_stalwart_scopes(&scope);
        let alternate = if client == "mdmail" { client_id(&meta, REDIRECT, "mdmail", &scope, None) } else { client.clone() };
        Some(PasswordCodeGrant { client: alternate, scope })
    } else { None };
    check()?;
    Ok(PreparedPasswordCode::new(base, account, meta.token, own, PasswordCodeGrant { client, scope }, reduced))
}

/// The structured login uses the prepared grant. Only credentials and fresh PKCE material
/// change on retry.
pub fn sign_in_password_code(prepared: &PreparedPasswordCode, password: Zeroizing<String>, otp: Zeroizing<String>, check: &dyn Fn() -> Result<(), String>) -> Result<Tokens, String> {
    use std::sync::atomic::Ordering::Relaxed;
    check()?;
    let own = prepared.own.as_ref();
    let verifier = Zeroizing::new(random(48));
    let challenge = pkce_challenge(&verifier);
    let state = random(16);
    let mut grant = &prepared.grant;
    let mut reduced = prepared.reduced.as_ref();
    if prepared.use_reduced.load(Relaxed) {
        if let Some(known) = reduced.take() { grant = known; }
    }
    let code = loop {
        check()?;
        let login = PasswordLogin::new(&prepared.account, &password, &otp, &grant.client, &challenge, &grant.scope, &state);
        match request_password_code(&prepared.base, &login, &state) {
            LoginAnswer::Code(code) => break code,
            // Stalwart 1.0 checks the client before it checks the credentials.
            LoginAnswer::Refused(e) => {
                let alternate = reduced.take().filter(|alternate| {
                    e == "invalid_scope" || (e == "invalid_client" && grant.client == "mdmail" && alternate.client != grant.client)
                });
                let Some(alternate) = alternate else { return Err(login_refusal(&e, own.is_some())); };
                grant = alternate;
                prepared.use_reduced.store(true, Relaxed);
            }
        }
    };
    drop(password);
    drop(otp);
    check()?;
    let secret = own.and_then(|c| c.secret.as_ref());
    let mut tokens = exchange_code(&prepared.token, &grant.client, secret, &code, REDIRECT, &verifier, &grant.scope)
        .map_err(|e| {
            if e.contains("invalid_client") { login_refusal("invalid_client", own.is_some()) }
            else if own.is_some() && e.contains("invalid_request") { login_refusal("invalid_request", true) }
            else { "The server couldn't finish signing you in. Enter your password and a fresh code to try again.".into() }
        })?;
    if tokens.refresh.as_deref().is_none_or(str::is_empty) {
        return Err("The server didn't issue a renewable sign-in. Check that your sign-in client allows refresh tokens, or use browser sign-in.".into());
    }
    tokens.password_code = true;
    Ok(tokens)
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

fn parse_tokens(r: reqwest::blocking::Response, endpoint: &str, client: &str, requested: &str) -> Result<Tokens, String> {
    let v = token_json(r)?;
    Ok(Tokens {
        access: v["access_token"].as_str().unwrap().to_string(),
        refresh: v["refresh_token"].as_str().map(String::from),
        expires: v["expires_in"].as_u64().map(|s| Instant::now() + Duration::from_secs(s.saturating_sub(30))),
        token_endpoint: endpoint.to_string(),
        client_id: client.to_string(),
        client_secret: None,
        password_code: false,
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
    fn refresh(&self, tokens: &Tokens, refresh_token: &str) -> Result<(String, Option<String>, u64), String>;
}

/// The real token endpoint over HTTP.
struct HttpServer;
impl TokenServer for HttpServer {
    fn refresh(&self, tokens: &Tokens, rt: &str) -> Result<(String, Option<String>, u64), String> {
        let r = token_post(&tokens.token_endpoint, tokens.client_secret.as_ref(), &[
            ("grant_type", "refresh_token"),
            ("refresh_token", rt),
            ("client_id", &tokens.client_id),
        ])?;
        let v = token_json(r)?;
        Ok((v["access_token"].as_str().unwrap_or("").to_string(), v["refresh_token"].as_str().map(String::from), v["expires_in"].as_u64().unwrap_or(0)))
    }
}

fn refresh_with(srv: &dyn TokenServer, t: &Tokens, rt: &str) -> Result<Tokens, String> {
    let (access, new, expires_in) = srv.refresh(t, rt)?;
    Ok(Tokens {
        access,
        refresh: new.or(Some(rt.to_string())),
        expires: (expires_in > 0).then(|| Instant::now() + Duration::from_secs(expires_in.saturating_sub(30))),
        token_endpoint: t.token_endpoint.clone(),
        client_id: t.client_id.clone(),
        client_secret: t.client_secret.clone(),
        password_code: t.password_code,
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
    let local = t.password_code || t.scope.split_whitespace().any(|s| s == FULL_SCOPE) || t.client_secret.is_some();
    let ep = discover_for(base, account, local).ok().and_then(|m| revocation_endpoint(&m, t));
    let Some(ep) = ep else { return };
    for (tok, hint) in [(t.refresh.as_deref(), "refresh_token"), (Some(t.access.as_str()), "access_token")] {
        if let Some(tok) = tok.filter(|tok| !tok.is_empty()) {
            let _ = token_post(ep.as_str(), t.client_secret.as_ref(), &[("token", tok), ("token_type_hint", hint), ("client_id", &t.client_id)]);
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
        if id.sign_again {
            let _ = save_login(&id, &Value::Null);
            continue;
        }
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
                token_endpoint: entry["endpoint"].as_str()?.into(), client_id: entry["client"].as_str()?.into(),
                client_secret: saved_client_secret(&entry, "clientSecret"), password_code: entry["passwordCode"] == true,
                scope: entry["scope"].as_str().unwrap_or("").into(), scopes_offered: entry["scopesOffered"].as_bool().unwrap_or(false), scopes_requested: entry["scopesRequested"].as_str().map(String::from), user: id.key.clone() })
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
        if !inventory.iter().any(|row| row.matches(&removed.user, &removed.server))
            && store.erase_own_client(&removed.server, &removed.user).is_err() { return false; }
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

    fn read_fixture_request(sock: &mut std::net::TcpStream) -> (String, Vec<u8>) {
        use std::io::{BufRead, BufReader};
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut request = BufReader::new(sock);
        let mut header = String::new();
        request.read_line(&mut header).unwrap();
        let mut length = 0;
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(request.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" { break; }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse::<usize>().unwrap();
            }
        }
        let mut bytes = vec![0; length];
        request.read_exact(&mut bytes).unwrap();
        (header, bytes)
    }

    fn fixture_reply(sock: &mut std::net::TcpStream, status: &str, body: &str) {
        write!(sock, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    }

    #[test]
    fn password_code_retries_reuse_discovery_and_registration() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (i, (target, status, body)) in [
                ("GET /.well-known/oauth-authorization-server", "200 OK",
                 r#"{"authorization_endpoint":"/login","token_endpoint":"/auth/token","registration_endpoint":"/auth/register","scopes_supported":["openid","urn:stalwart:oauth:scope:security"]}"#),
                ("GET /api/discover/fixture", "404 Not Found", "{}"),
                ("POST /auth/register", "201 Created", r#"{"client_id":"registered"}"#),
                ("POST /api/auth", "200 OK", r#"{"type":"invalid","error":"invalid_scope"}"#),
                ("POST /api/auth", "200 OK", r#"{"type":"mfaRequired"}"#),
                ("POST /api/auth", "200 OK", r#"{"type":"mfaRequired"}"#),
            ].into_iter().enumerate() {
                let (mut sock, _) = listener.accept().unwrap();
                let (request, data) = read_fixture_request(&mut sock);
                assert_eq!(request, format!("{target} HTTP/1.1\r\n"));
                if i >= 3 {
                    let login: Value = serde_json::from_slice(&data).unwrap();
                    assert_eq!(login["clientId"], "registered");
                    assert_eq!(login["scope"].as_str().unwrap().contains(STALWART_SCOPES[0]), i == 3);
                    assert_eq!(login["mfaToken"], if i == 5 { "123457" } else { "123456" });
                }
                fixture_reply(&mut sock, status, body);
            }
        });
        let cancelled = std::cell::Cell::new(false);
        let check = || if cancelled.get() { Err("Sign-in cancelled.".to_owned()) } else { Ok(()) };
        let prepared = prepare_password_code(&base, "fixture", None, &check).unwrap();
        let submit = |otp: &str| sign_in_password_code(&prepared, Zeroizing::new("fixture".into()), Zeroizing::new(otp.into()), &check);
        cancelled.set(true);
        assert_eq!(submit("000000").unwrap_err(), "Sign-in cancelled.");
        cancelled.set(false);
        assert_eq!(submit("123456").unwrap_err(), WRONG_CODE);
        assert_eq!(submit("123457").unwrap_err(), WRONG_CODE);
        server.join().unwrap();
    }

    #[test]
    fn codes_and_tokens_go_only_to_https_or_this_computer() {
        for ok in ["https://id.example.test/token", "http://127.0.0.1:8080/token", "http://localhost/token", "http://[::1]/token"] {
            assert!(check_endpoint(ok).is_ok(), "{ok}");
        }
        for bad in ["http://id.example.test/token", "http://192.168.1.2/token", "/token", "ftp://localhost/token", ""] {
            assert!(check_endpoint(bad).is_err(), "{bad}");
            assert!(token_post(bad, None, &[("code", "fixture")]).unwrap_err().contains("nothing was sent"), "{bad}");
        }
    }

    /// The account's discovery document can name a sign-in service elsewhere: one without https
    /// stops the sign-in before the browser opens, and is never asked for a client id.
    #[test]
    fn a_sign_in_service_without_https_is_refused_before_the_browser_opens() {
        for doc in [
            r#"{"authorization_endpoint":"http://id.example.test/login","token_endpoint":"https://id.example.test/token"}"#,
            r#"{"authorization_endpoint":"https://id.example.test/login","token_endpoint":"http://id.example.test/token"}"#,
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                for (status, body) in [("404 Not Found", "{}"), ("404 Not Found", "{}"), ("200 OK", doc)] {
                    let (mut sock, _) = listener.accept().unwrap();
                    read_fixture_request(&mut sock);
                    fixture_reply(&mut sock, status, body);
                }
            });
            let refused = sign_in(&base, "fixture", "mdmail", None, crate::app::attempt_generation(), &|_| panic!("the browser opened"));
            assert!(refused.unwrap_err().contains("nothing was sent"), "{doc}");
            server.join().unwrap();
        }
        // 0.0.0.0 reaches this computer on Linux, so a request would be counted
        let (url, n) = fake_registration();
        let meta = Meta { authorization: String::new(), token: String::new(), registration: Some(url.replace("127.0.0.1", "0.0.0.0")), revocation: None, scope: String::new(), external: true };
        assert_eq!(client_id(&meta, REDIRECT, "mdmail", "openid", None), "mdmail");
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn password_code_transport_refuses_cleartext_except_on_loopback() {
        for base in ["https://mail.example.test", "http://127.0.0.1", "http://127.77.6.5:8080", "http://[::1]", "http://localhost:9090"] {
            assert!(check_password_code_transport(base).is_ok(), "{base}");
        }
        let login = PasswordLogin::new("fixture", "fixture", "012345", "mdmail", "challenge", "openid", "state");
        for base in ["http://mail.example.test", "http://localhost.example.test", "http://192.168.1.2", "http://[::2]", "ftp://localhost"] {
            assert_eq!(check_password_code_transport(base).unwrap_err(), PASSWORD_CODE_HTTPS);
            assert!(matches!(request_password_code(base, &login, "state"), LoginAnswer::Refused(reason) if reason == "insecure_transport"));
        }
    }

    #[test]
    fn invalid_request_for_an_own_client_names_the_exact_redirect_uri() {
        let body = json!({"type": "invalid", "error": "invalid_request", "description": "Redirect URI does not match the client registration."});
        let LoginAnswer::Refused(error) = password_login_answer(&body, "fixture") else { panic!("expected a refusal") };
        let advice = login_refusal(&error, true);
        assert!(advice.contains("Your own sign-in client") && advice.contains(REDIRECT));
        assert!(!login_refusal(&error, false).contains(REDIRECT));
    }

    #[test]
    fn structured_login_request_serves_both_stalwart_versions() {
        let request = PasswordLogin::new("a@example.test", "pass$word", "012345", "client & id", "challenge", LOGIN_SCOPE, "expected");
        let body = serde_json::to_value(request).unwrap();
        assert_eq!(body["type"], "authCode");
        assert_eq!(body["accountName"], "a@example.test");
        assert_eq!(body["accountSecret"], "pass$word");
        assert_eq!(body["mfaToken"], "012345");
        assert_eq!(body["clientId"], "client & id");
        assert_eq!(body["redirectUri"], REDIRECT);
        assert_eq!(body["codeChallenge"], "challenge");
        assert_eq!(body["codeChallengeMethod"], "S256");
        assert_eq!(body["scope"], LOGIN_SCOPE);
        assert_eq!(body["consent"], true);
        let params: std::collections::HashMap<_, _> = reqwest::Url::parse(
            &format!("{REDIRECT}?{}", body["query"].as_str().unwrap())
        ).unwrap().query_pairs().into_owned().collect();
        assert_eq!(params["response_type"], "code");
        assert_eq!(params["client_id"], "client & id");
        assert_eq!(params["redirect_uri"], REDIRECT);
        assert_eq!(params["code_challenge"], "challenge");
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["scope"], LOGIN_SCOPE);
        assert_eq!(params["state"], "expected");
    }

    #[test]
    fn structured_login_reads_both_code_shapes_and_checks_the_callback() {
        for body in [
            json!({"type": "authenticated", "client_code": "auth+code"}),
            json!({"type": "authenticated", "location": format!("{REDIRECT}?code=auth%2Bcode&state=expected")}),
        ] {
            assert!(matches!(password_login_answer(&body, "expected"), LoginAnswer::Code(code) if *code == "auth+code"));
        }
        for (body, expected) in [
            (json!({"type": "authenticated", "location": format!("{REDIRECT}?code=x&state=other")}), "state_mismatch"),
            (json!({"type": "authenticated", "location": "https://wrong.example.test/callback?code=x&state=expected"}), "missing_code"),
            (json!({"type": "redirect", "location": format!("{REDIRECT}?error=invalid_scope")}), "invalid_scope"),
            (json!({"type": "invalid", "error": "invalid_client"}), "invalid_client"),
            (json!({"type": "mfaRequired"}), "mfa_required"),
            (json!({"type": "failure"}), "invalid_credentials"),
        ] {
            assert!(matches!(password_login_answer(&body, "expected"), LoginAnswer::Refused(err) if err == expected));
        }
    }

    #[test]
    fn structured_login_refusals_are_readable_and_hide_server_details() {
        assert_eq!(login_refusal("mfa_required", false), WRONG_CODE);
        assert_eq!(login_refusal("invalid_credentials", false), PASSWORD_OR_CODE);
        assert!(login_refusal("invalid_scope", true).contains("Your own sign-in client"));
        assert!(login_refusal("endpoint_missing", false).contains("app password"));
        assert!(!login_refusal("an echoed credential", true).contains("an echoed credential"));
    }

    #[test]
    fn only_an_own_client_requests_full_alongside_existing_scopes() {
        let supported = json!(["openid", "offline_access", "urn:ietf:params:oauth:scope:mail",
            STALWART_SCOPES[0], STALWART_SCOPES[1], FULL_SCOPE]);
        let scope = pick_scope(&supported);
        assert_eq!(requested_scope(&scope, false), scope);
        assert!(!scope.contains(FULL_SCOPE));
        assert_eq!(requested_scope(&scope, true), format!("{scope} {FULL_SCOPE}"));
        assert_eq!(requested_scope(FULL_SCOPE, false), "");
        assert_eq!(requested_scope(FULL_SCOPE, true), FULL_SCOPE);
        assert_eq!(requested_scope(&pick_scope(&Value::Null), true), format!("openid email profile offline_access {FULL_SCOPE}"));
    }

    #[test]
    fn structured_login_exchanges_the_code_and_refreshes_with_the_same_client() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (path, grant, body) in [
                ("/api/auth", "", r#"{"type":"authenticated","client_code":"auth+code"}"#),
                ("/api/auth", "", r#"{"type":"authenticated","location":"http://127.0.0.1:8791/callback?code=auth%2Bcode&state=fixture"}"#),
                ("/token", "authorization_code", r#"{"access_token":"access","refresh_token":"refresh","expires_in":1800}"#),
                ("/token", "refresh_token", r#"{"access_token":"renewed","refresh_token":"rotated","expires_in":1800}"#),
            ] {
                let (mut sock, _) = listener.accept().unwrap();
                let (request, bytes) = read_fixture_request(&mut sock);
                assert_eq!(request, format!("POST {path} HTTP/1.1\r\n"));
                if path == "/api/auth" {
                    let login: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(login["accountSecret"], "fixture password");
                    assert_eq!(login["mfaToken"], "012345");
                    assert_eq!(login["clientId"], "owned");
                    assert_eq!(login["scope"], FULL_SCOPE);
                } else {
                    let u = Url::parse(&format!("{REDIRECT}?{}", String::from_utf8(bytes).unwrap())).unwrap();
                    let form: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
                    assert_eq!(form["grant_type"], grant);
                    assert_eq!(form["client_id"], "owned");
                    assert_eq!(form["client_secret"], "fixture & secret");
                    if grant == "authorization_code" {
                        assert_eq!(form["redirect_uri"], REDIRECT);
                        assert_eq!(form["code_verifier"], "verifier");
                        assert_eq!(form["code"], "auth+code");
                    } else {
                        assert_eq!(form["refresh_token"], "refresh");
                    }
                }
                fixture_reply(&mut sock, "200 OK", body);
            }
        });
        let challenge = pkce_challenge("verifier");
        let login = PasswordLogin::new("fixture", "fixture password", "012345", "owned", &challenge, FULL_SCOPE, "fixture");
        let LoginAnswer::Code(legacy) = request_password_code(&base, &login, "fixture") else { panic!("0.16 login code missing") };
        let LoginAnswer::Code(code) = request_password_code(&base, &login, "fixture") else { panic!("1.0 login code missing") };
        assert_eq!(legacy.as_str(), code.as_str());
        let secret = Zeroizing::new("fixture & secret".into());
        let tokens = exchange_code(&format!("{base}/token"), "owned", Some(&secret), &code, REDIRECT, "verifier", FULL_SCOPE).unwrap();
        assert_eq!(tokens.access, "access");
        assert_eq!(tokens.refresh.as_deref(), Some("refresh"));
        assert_eq!(tokens.client_id, "owned");
        assert_eq!(tokens.scope, FULL_SCOPE);
        let renewed = refresh_with(&HttpServer, &tokens, "refresh").unwrap();
        assert_eq!(renewed.access, "renewed");
        assert_eq!(renewed.refresh.as_deref(), Some("rotated"));
        server.join().unwrap();
    }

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
        let own = OwnClient { id: "owned".into(), secret: None };
        assert_eq!(client_id(&meta, REDIRECT, "mdmail", FULL_SCOPE, Some(&own)), "owned");
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 0);
        let a = client_id(&meta, "http://127.0.0.1:1/callback", "mdmail", "openid", None);
        let b = client_id(&meta, "http://127.0.0.1:1/callback", "mdmail", "openid", None);
        assert_eq!((a.as_str(), b.as_str()), ("dyn-1", "dyn-2"));
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 2);
        let none = Meta { registration: None, ..meta.clone() };
        assert_eq!(client_id(&none, "http://127.0.0.1:1/callback", "mdmail", "openid", None), "mdmail");
        let dead = Meta { registration: Some("http://127.0.0.1:1/register".into()), ..meta };
        assert_eq!(client_id(&dead, "http://127.0.0.1:1/callback", "mdmail", "openid", None), "mdmail");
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
        fn refresh(&self, _: &Tokens, rt: &str) -> Result<(String, Option<String>, u64), String> {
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
            token_endpoint: EP.into(), client_id: "c".into(), client_secret: None, password_code: false, scope: String::new(), scopes_offered: false, scopes_requested: None, user: login.key.clone() };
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
                token_endpoint: entry["endpoint"].as_str().unwrap().into(), client_id: "c".into(), client_secret: None, password_code: false, scope: String::new(), scopes_offered: false, scopes_requested: None, user: row.key };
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
