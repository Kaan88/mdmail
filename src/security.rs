//! Account security (Settings > Password & sign-in), after Bulwark's stores/account-security-store.ts
//! and components/settings/account-security-settings.tsx: change password, two-step sign-in (TOTP),
//! app passwords, API keys and encryption at rest, all through Stalwart's registry objects
//! (`x:AccountPassword`, `x:AppPassword`, `x:ApiKey`, `x:PublicKey`, `x:AccountSettings`).
//!
//! The page is only offered when the account has the `urn:stalwart:jmap` (or
//! `urn:inbuxa:jmap:registry`) capability (Bulwark lib/stalwart/management-capability.ts).
//! Request building and response parsing are pure functions (tested without a server); the jobs at
//! the end run them. No password, TOTP secret, app password or API key is ever logged, written to
//! disk or put in an error text: they live in [`State`] (memory only) until the page is left, and
//! `State` has no `Debug` on purpose.
use crate::jmap::Client;
use crate::server_settings::Shared;
use crate::ui_types::SettingRow;
use serde_json::{json, Map, Value};

/// Account capabilities that carry the management objects, in Bulwark's order.
pub const CAPABILITIES: [&str; 2] = ["urn:stalwart:jmap", "urn:inbuxa:jmap:registry"];

/// The management capability of `account` (its own account capabilities, never the server-wide
/// list: Bulwark management-capability.ts).
pub fn management_capability(session: &Value, account: &str) -> Option<&'static str> {
    let caps = &session["accounts"][account]["accountCapabilities"];
    CAPABILITIES.iter().copied().find(|c| caps.get(*c).is_some_and(|v| !v.is_null()))
}

fn using(cap: &str) -> [&str; 2] { ["urn:ietf:params:jmap:core", cap] }

// ---------------------------------------------------------------- data

#[derive(Clone, Debug, PartialEq)]
pub struct Credential {
    pub id: String,
    pub description: String,
    pub created_at: Option<String>,
    pub expires_at: Option<String>,
    pub allowed_ips: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PublicKey {
    pub id: String,
    pub description: String,
    pub expires_at: Option<String>,
    pub emails: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Encryption {
    /// The `@type` of `encryptionAtRest`: Disabled, Enabled, or a legacy AES algorithm.
    pub kind: String,
    pub public_key: Option<String>,
    pub encrypt_on_append: bool,
    pub allow_spam_training: bool,
}

impl Encryption {
    pub fn enabled(&self) -> bool { !self.kind.is_empty() && self.kind != "Disabled" }
}

/// App passwords and API keys share their shape and differ in the object name.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { AppPassword, ApiKey }

impl Kind {
    pub fn set_method(self) -> &'static str { match self { Kind::AppPassword => "x:AppPassword/set", Kind::ApiKey => "x:ApiKey/set" } }
    fn noun(self) -> &'static str { match self { Kind::AppPassword => "app password", Kind::ApiKey => "API key" } }
}

// ---------------------------------------------------------------- request building

/// Password, app password and API key lists in one request (Bulwark fetchAuthInfo).
pub fn auth_info_calls(account: &str) -> Value {
    json!([
        ["x:AccountPassword/get", {"accountId": account, "ids": ["singleton"]}, "0"],
        ["x:AppPassword/query", {"accountId": account}, "1"],
        ["x:ApiKey/query", {"accountId": account}, "2"],
    ])
}

/// The credentials behind the ids the queries returned.
pub fn credentials_calls(account: &str, app_ids: &[String], key_ids: &[String]) -> Value {
    let mut calls = vec![];
    if !app_ids.is_empty() { calls.push(json!(["x:AppPassword/get", {"accountId": account, "ids": app_ids}, "app"])); }
    if !key_ids.is_empty() { calls.push(json!(["x:ApiKey/get", {"accountId": account, "ids": key_ids}, "key"])); }
    Value::Array(calls)
}

/// Encryption settings and the list of public keys (Bulwark fetchCryptoInfo and fetchPublicKeys).
pub fn crypto_calls(account: &str) -> Value {
    json!([
        ["x:AccountSettings/get", {"accountId": account, "ids": ["singleton"]}, "0"],
        ["x:PublicKey/query", {"accountId": account}, "1"],
    ])
}

pub fn public_keys_get_calls(account: &str, ids: &[String]) -> Value {
    json!([["x:PublicKey/get", {"accountId": account, "ids": ids}, "0"]])
}

/// With two-step sign-in on, Stalwart wants the current code for a password change. Only
/// `otpAuth/otpCode` is patched: sending a whole `otpAuth` object would reset `otpUrl` and turn
/// the second step off (Bulwark otpCodePatch).
pub fn change_password_calls(account: &str, current: &str, new: &str, otp_code: Option<&str>) -> Value {
    let mut patch = json!({"currentSecret": current, "secret": new});
    if let Some(code) = otp_code.map(str::trim).filter(|c| !c.is_empty()) { patch["otpAuth/otpCode"] = json!(code); }
    json!([["x:AccountPassword/set", {"accountId": account, "update": {"singleton": patch}}, "0"]])
}

pub fn enable_totp_calls(account: &str, current: &str, otp_url: &str, code: &str) -> Value {
    json!([["x:AccountPassword/set", {"accountId": account,
        "update": {"singleton": {"currentSecret": current, "otpAuth": {"otpUrl": otp_url, "otpCode": code}}}}, "0"]])
}

pub fn disable_totp_calls(account: &str, current: &str, code: Option<&str>) -> Value {
    let mut otp = json!({"otpUrl": null});
    if let Some(c) = code.map(str::trim).filter(|c| !c.is_empty()) { otp["otpCode"] = json!(c); }
    json!([["x:AccountPassword/set", {"accountId": account,
        "update": {"singleton": {"currentSecret": current, "otpAuth": otp}}}, "0"]])
}

pub struct CredentialInput { pub description: String, pub expires_at: Option<String>, pub allowed_ips: Vec<String> }

fn ip_map(ips: &[String]) -> Option<Value> {
    if ips.is_empty() { None } else { Some(Value::Object(ips.iter().map(|i| (i.clone(), json!(true))).collect::<Map<_, _>>())) }
}

pub fn create_credential_calls(account: &str, kind: Kind, input: &CredentialInput) -> Value {
    let mut body = json!({"description": input.description});
    if let Some(e) = input.expires_at.as_deref().filter(|e| !e.is_empty()) { body["expiresAt"] = json!(e); }
    if let Some(m) = ip_map(&input.allowed_ips) { body["allowedIps"] = m; }
    json!([[kind.set_method(), {"accountId": account, "create": {"new": body}}, "0"]])
}

pub fn destroy_calls(account: &str, method: &str, id: &str) -> Value {
    json!([[method, {"accountId": account, "destroy": [id]}, "0"]])
}

pub fn create_public_key_calls(account: &str, description: &str, key: &str) -> Value {
    // Stalwart extracts the email addresses and expiry from the key.
    json!([["x:PublicKey/set", {"accountId": account, "create": {"new1": {"description": description, "key": key}}}, "0"]])
}

/// Turn encryption at rest on with a key (server default or a legacy AES algorithm), or off.
pub fn update_encryption_calls(account: &str, kind: &str, public_key: Option<&str>, on_append: bool, spam_training: bool) -> Result<Value, String> {
    let payload = if kind == "Disabled" {
        json!({"@type": "Disabled"})
    } else {
        if !matches!(kind, "Enabled" | "Aes128" | "Aes256") { return Err("Pick an encryption algorithm.".into()); }
        let key = public_key.filter(|k| !k.is_empty()).ok_or("A public key is required to turn encryption on.")?;
        json!({"@type": kind, "publicKey": key, "encryptOnAppend": on_append, "allowSpamTraining": spam_training})
    };
    Ok(json!([["x:AccountSettings/set", {"accountId": account, "update": {"singleton": {"encryptionAtRest": payload}}}, "0"]]))
}

// ---------------------------------------------------------------- response parsing

/// Stalwart answers `forbidden` both for a token without the security or settings scope and for a
/// role without the permission. Only the first is cured by signing in again, so the hint is added
/// (to the `forbidden` message only, not to `accountReadOnly` or others) for a browser sign-in that
/// asked for one of the two and was not granted it (`oauth::lacks_requested_scope`; a scope the
/// server never offered was not asked for).
fn explain(err: String, tokens: Option<&crate::oauth::Tokens>) -> String {
    let curable = tokens.is_some_and(crate::oauth::lacks_requested_scope);
    if curable && err == crate::jmap::NO_PERMISSION { format!("{err} If you signed in with your browser, sign in again to allow this.") } else { err }
}

/// The arguments of the first `method` response; else the server's method error; else a note.
pub fn result_of<'a>(responses: &'a [Value], method: &str) -> Result<&'a Value, String> {
    if let Some(r) = responses.iter().find(|r| r[0] == method) { return Ok(&r[1]); }
    if let Some(e) = responses.iter().find(|r| r[0] == "error") { return Err(crate::jmap::method_error(&e[1])); }
    Err(format!("The server's answer had no {method} part."))
}

fn set_failure(e: &Value, fallback: &str) -> String {
    e["description"].as_str().filter(|d| !d.is_empty()).or(e["type"].as_str()).unwrap_or(fallback).to_string()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// What `auth_info_calls` returned.
#[derive(Debug, PartialEq)]
pub struct AuthInfo { pub otp_enabled: bool, pub app_ids: Vec<String>, pub key_ids: Vec<String>, pub api_keys_available: bool }

pub fn parse_auth_info(responses: &[Value]) -> Result<AuthInfo, String> {
    let pw = result_of(responses, "x:AccountPassword/get")?;
    let otp_enabled = pw["list"][0]["otpAuth"]["otpUrl"].as_str().is_some_and(|u| !u.is_empty());
    let app_ids = strings(&result_of(responses, "x:AppPassword/query")?["ids"]);
    // A server that keeps API keys from this user answers with an error: the list is hidden, the
    // rest of the page keeps working.
    let (key_ids, api_keys_available) = match result_of(responses, "x:ApiKey/query") {
        Ok(r) => (strings(&r["ids"]), true),
        Err(_) => (vec![], false),
    };
    Ok(AuthInfo { otp_enabled, app_ids, key_ids, api_keys_available })
}

fn map_keys(v: &Value) -> Vec<String> {
    match v { Value::Object(o) => o.keys().cloned().collect(), Value::Array(a) => a.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect(), _ => vec![] }
}

fn opt_str(v: &Value) -> Option<String> { v.as_str().map(String::from) }

pub fn parse_credentials(list: &Value) -> Vec<Credential> {
    list.as_array().map(|a| a.iter().map(|raw| Credential {
        id: raw["id"].as_str().unwrap_or("").to_string(),
        description: raw["description"].as_str().unwrap_or("").to_string(),
        created_at: opt_str(&raw["createdAt"]),
        expires_at: opt_str(&raw["expiresAt"]),
        allowed_ips: map_keys(&raw["allowedIps"]),
    }).collect()).unwrap_or_default()
}

pub fn parse_encryption(responses: &[Value]) -> Result<Encryption, String> {
    let enc = &result_of(responses, "x:AccountSettings/get")?["list"][0]["encryptionAtRest"];
    Ok(Encryption {
        kind: enc["@type"].as_str().unwrap_or("Disabled").to_string(),
        public_key: enc["publicKey"].as_str().map(String::from),
        encrypt_on_append: enc["encryptOnAppend"] == true,
        allow_spam_training: enc["allowSpamTraining"] == true,
    })
}

pub fn parse_public_keys(list: &Value) -> Vec<PublicKey> {
    list.as_array().map(|a| a.iter().map(|raw| PublicKey {
        id: raw["id"].as_str().unwrap_or("").to_string(),
        description: raw["description"].as_str().unwrap_or("").to_string(),
        expires_at: opt_str(&raw["expiresAt"]),
        emails: map_keys(&raw["emailAddresses"]),
    }).collect()).unwrap_or_default()
}

/// A `/set` of the `singleton` object (password, account settings): the server's own message when
/// it refused (wrong current password, weak password, wrong code, ...). It comes back with HTTP 200.
pub fn check_singleton_set(responses: &[Value], method: &str, fallback: &str) -> Result<(), String> {
    let r = result_of(responses, method)?;
    match r["notUpdated"].get("singleton") { Some(e) => Err(set_failure(e, fallback)), None => Ok(()) }
}

/// A created app password or API key: its id and the secret, which the server shows once.
pub fn parse_created_credential(responses: &[Value], kind: Kind) -> Result<(String, String), String> {
    if let Some(description) = responses.iter().find(|r| r[0] == "error").and_then(|r| r[1]["description"].as_str()) {
        if cannot_grant(description) { return Err(credential_creation_error(description.into())); }
    }
    let r = result_of(responses, kind.set_method()).map_err(credential_creation_error)?;
    if let Some(e) = r["notCreated"].get("new") {
        return Err(credential_creation_error(set_failure(e, &format!("The {} was not created.", kind.noun()))));
    }
    let c = &r["created"]["new"];
    match (c["id"].as_str(), c["secret"].as_str()) {
        (Some(id), Some(s)) if !id.is_empty() && !s.is_empty() => Ok((id.to_string(), s.to_string())),
        _ => Err("The server did not return the new credential.".into()),
    }
}

fn credential_creation_error(error: String) -> String {
    if cannot_grant(&error) {
        "Your current sign-in cannot grant all the permissions for this credential. In Password & sign-in, set up Your own sign-in client with full access and sign in again.".into()
    } else {
        error
    }
}

fn cannot_grant(error: &str) -> bool { error.to_ascii_lowercase().contains("not authorized to grant permissions") }

pub fn check_created_public_key(responses: &[Value]) -> Result<String, String> {
    let r = result_of(responses, "x:PublicKey/set")?;
    if let Some(e) = r["notCreated"].get("new1") { return Err(set_failure(e, "The public key was not added.")); }
    r["created"]["new1"]["id"].as_str().filter(|i| !i.is_empty()).map(String::from).ok_or_else(|| "The server did not return the new public key.".into())
}

pub fn check_destroyed(responses: &[Value], method: &str, id: &str) -> Result<(), String> {
    let r = result_of(responses, method)?;
    if let Some(e) = r["notDestroyed"].get(id) { return Err(set_failure(e, "The server did not delete it.")); }
    Ok(())
}

// ---------------------------------------------------------------- form input

/// Addresses separated by commas or white space (Bulwark parseIpList).
pub fn parse_ip_list(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace()).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// "YYYY-MM-DD" as the UTC midnight JMAP wants; empty is no expiry; anything else is an error.
pub fn expiry_from_date(raw: &str) -> Result<Option<String>, String> {
    let r = raw.trim();
    if r.is_empty() { return Ok(None); }
    chrono::NaiveDate::parse_from_str(r, "%Y-%m-%d").map(|d| Some(format!("{d}T00:00:00Z"))).map_err(|_| "Write the expiry date as YYYY-MM-DD.".to_string())
}

/// The rules of Bulwark's password form.
pub fn check_new_password(new: &str, confirm: &str) -> Result<(), String> {
    if new.chars().count() < 8 { return Err("Password must be at least 8 characters".into()); }
    if new != confirm { return Err("New passwords do not match".into()); }
    Ok(())
}

// ---------------------------------------------------------------- TOTP

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding (what authenticator apps read).
pub fn base32(data: &[u8]) -> String {
    let (mut out, mut buf, mut bits) = (String::new(), 0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 { bits -= 5; out.push(B32[((buf >> bits) & 31) as usize] as char); }
    }
    if bits > 0 { out.push(B32[((buf << (5 - bits)) & 31) as usize] as char); }
    out
}

use crate::jmap::pct;

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key);
    ring::hmac::sign(&key, msg).as_ref().try_into().expect("SHA-1 tag length")
}

/// The 6-digit code of RFC 6238 (SHA-1, 30 s) for `unix` seconds.
pub fn totp_code(secret: &[u8], unix: u64) -> String {
    let h = hmac_sha1(secret, &(unix / 30).to_be_bytes());
    let o = (h[19] & 15) as usize;
    let n = u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]);
    format!("{:06}", n % 1_000_000)
}

/// Whether `code` is the code for `unix` or one step either side (Bulwark: `validate({window: 1})`).
pub fn totp_valid(secret: &[u8], code: &str, unix: u64) -> bool {
    let code = code.trim();
    [unix.saturating_sub(30), unix, unix + 30].iter().any(|t| totp_code(secret, *t) == code)
}

/// A fresh 20-byte secret and the `otpauth://` link that carries it (Bulwark generateTotp).
pub struct Totp { pub secret: Vec<u8>, pub uri: String }

impl Totp {
    pub fn generate(label: &str, issuer: &str) -> Result<Totp, String> {
        let mut secret = vec![0u8; 20];
        getrandom::fill(&mut secret).map_err(|_| "Could not get random numbers for the secret.".to_string())?;
        let uri = Self::uri(&secret, label, issuer);
        Ok(Totp { secret, uri })
    }

    pub fn uri(secret: &[u8], label: &str, issuer: &str) -> String {
        let label = if label.is_empty() { "account" } else { label };
        format!("otpauth://totp/{}:{}?issuer={}&secret={}&algorithm=SHA1&digits=6&period=30", pct(issuer), pct(label), pct(issuer), base32(secret))
    }

    /// The secret in groups of four letters, for typing it into an authenticator by hand.
    pub fn grouped(&self) -> String {
        base32(&self.secret).as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join(" ")
    }
}

// ---------------------------------------------------------------- remembered sign-in

/// What a sign-in on the form stores, once it worked.
#[derive(Debug, PartialEq)]
pub enum FormEntry {
    /// Remember the sign-in (it becomes the startup session).
    Remember(Value),
    Nothing,
}

/// Persist a successful password sign-in when Remember is selected and the password works on its
/// own (not one with a code stuck to its end).
pub fn form_sign_in_entry(server: &str, user: &str, pass: &str, remember: bool) -> FormEntry {
    if !remember || pass.is_empty() || ends_with_code(pass) { return FormEntry::Nothing; }
    FormEntry::Remember(json!({"kind": "password", "server": server, "user": user, "pass": pass}))
}

/// Whether `pass` ends in `$` and a 6 to 8 digit code (a code pasted onto a password: Stalwart does
/// not split it, so such a password is never remembered).
pub fn ends_with_code(pass: &str) -> bool {
    pass.rsplit_once('$').is_some_and(|(_, code)| (6..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit()))
}

/// What the authenticator app lists the entry under (Bulwark totp-issuer.ts: a stock install names
/// the account's server).
pub const TOTP_ISSUER: &str = "Stalwart";

/// The settings row that opens the two-step setup QR code (its text is the otpauth link).
pub const QR_KEY: &str = "server.sec.totp.qr";
/// The two-step sign-in setup's secret and link rows: read-only text to select or copy.
pub const TOTP_SECRET_KEY: &str = "server.sec.totp.secret";
pub const TOTP_URI_KEY: &str = "server.sec.totp.uri";

/// The modules of a QR code for `text`, row by row (`true` is dark), and its side in modules.
/// `None` when the text is too long for a code.
pub fn qr_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let n = code.width();
    Some((n, code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect()))
}

// ---------------------------------------------------------------- page state

/// A secret shown once, right after it was created.
pub struct Shown { pub label: String, pub secret: String, pub kind: Kind }

#[derive(Default)]
struct CredentialForm {
    open: bool,
    more: bool,
}

#[derive(Default)]
enum OwnClientState {
    #[default]
    Unavailable,
    Reading,
    ReadFailed(String),
    Ready,
    Saving,
}

#[derive(Default)]
pub struct State {
    /// The page has been loaded for this account at least once.
    pub checked: bool,
    /// Page session: bumped by `reset`. `owner` is the account's `state_key`.
    pub epoch: u64,
    pub owner: String,
    /// A server job is running (one at a time).
    pub busy: bool,
    pub confirm_at: Option<std::time::Instant>,
    pub cap: Option<&'static str>,
    /// The account's name as the server reports it (the label of the authenticator entry).
    pub account: String,
    /// Password sessions only: a single-sign-on or token session has no password to change.
    pub password_session: bool,
    sign_in_method: &'static str,
    own_client: OwnClientState,
    client_status: String,
    client_id: String,
    saved_client_id: String,
    client_secret: zeroize::Zeroizing<String>,
    client_has_secret: bool,
    client_remove_secret: bool,
    pub otp_enabled: bool,
    otp_checked: bool,
    full_access_warning: bool,
    password_form: bool,
    totp_manage: bool,
    app_form: CredentialForm,
    key_form: CredentialForm,
    pub app_passwords: Vec<Credential>,
    pub api_keys: Vec<Credential>,
    pub api_keys_available: bool,
    pub encryption: Encryption,
    pub public_keys: Vec<PublicKey>,
    pub crypto_available: bool,
    pub status: String,
    /// The server's names for other mail apps (`mail_apps`), once read; `None` until then or when it has none.
    pub mail_apps: Option<crate::mail_apps::MailApps>,
    pub mail_apps_read: bool,
    pub pw_cur: String, pub pw_new: String, pub pw_confirm: String, pub pw_otp: String,
    pub totp: Option<Totp>,
    pub totp_pw: String, pub totp_code: String,
    pub app_desc: String, pub app_expires: String, pub app_ips: String,
    pub key_desc: String, pub key_expires: String, pub key_ips: String,
    pub shown: Option<Shown>,
    pub confirm: String,
    pub pk_desc: String, pub pk_key: String,
    pub enc_pick: Option<String>,
    pub enc_append: bool, pub enc_spam: bool,
    /// S/MIME key import form (Settings > Password & sign-in): the two files' paths and the
    /// optional passphrase, kept in memory only until the import runs or the form closes
    /// (stored in the keystore as plain PEM, see src/smime.rs).
    pub smime_form: bool,
    pub smime_cert: String,
    pub smime_key: String,
    pub smime_pass: String,
}

impl State {
    pub fn own_client_ready(&self) -> bool { matches!(self.own_client, OwnClientState::Ready) }

    pub fn own_client_dirty(&self) -> bool {
        self.own_client_ready() && (self.client_id != self.saved_client_id || !self.client_secret.is_empty() || self.client_remove_secret)
    }

    pub fn discard_own_client(&mut self) {
        if self.own_client_ready() {
            self.client_id.clone_from(&self.saved_client_id);
            self.client_secret = Default::default();
            self.client_remove_secret = false;
            self.client_status.clear();
        }
    }

    fn attach(&mut self, c: &Client, key: &str) {
        if !self.owner.is_empty() && self.owner != key { self.reset(); }
        let tokens = c.tokens();
        self.password_session = tokens.is_none();
        self.full_access_warning = tokens.as_ref().is_some_and(|t| {
            !t.scope.split_whitespace().any(|scope| scope == crate::oauth::FULL_SCOPE)
        });
        self.sign_in_method = match tokens {
            Some(t) if t.password_code => "Password and authenticator code",
            Some(_) => "Single sign-on",
            None if c.app_password => "App password",
            None => "Password or app password",
        };
        self.account.clone_from(&c.username);
        self.owner = key.into();
    }

    /// Drop everything typed or shown: passwords, codes, the new secret, the TOTP secret.
    /// Everything of this page session goes: the account it was for, what was typed, the secrets and
    /// the lists. The epoch moves on, so a job or load still running for the old page cannot write
    /// into the new one.
    pub fn reset(&mut self) {
        let epoch = self.epoch + 1;
        *self = State::default();
        self.epoch = epoch;
    }

    pub fn forget_secrets(&mut self) {
        self.pw_cur.clear(); self.pw_new.clear(); self.pw_confirm.clear(); self.pw_otp.clear();
        self.totp = None; self.totp_pw.clear(); self.totp_code.clear();
        self.shown = None;
        self.pk_key.clear();
        self.confirm.clear();
        // the S/MIME import form's chosen file paths are dropped with the page's other input
        self.smime_form = false;
        self.smime_cert.clear(); self.smime_key.clear(); self.smime_pass.clear();
        self.enc_pick = None;
        self.client_secret = Default::default();
        self.client_remove_secret = false;
        self.password_form = false;
        self.totp_manage = false;
    }
}

fn s(v: &str) -> String { String::from(v) }
fn row(kind: &str, key: &str, label: &str, desc: &str, text: &str, on: bool) -> SettingRow {
    SettingRow { kind: s(kind), key: s(key), label: s(label), desc: s(desc), on, text: s(text), ..Default::default() }
}

fn credential_desc(c: &Credential) -> String {
    let date = |d: &str| d.get(..10).unwrap_or(d).to_string();
    let mut parts = vec![];
    if let Some(d) = &c.created_at { parts.push(format!("Created {}", date(d))); }
    parts.push(c.expires_at.as_deref().map_or_else(|| "never expires".into(), |d| format!("expires {}", date(d))));
    if !c.allowed_ips.is_empty() { parts.push(format!("only from {}", c.allowed_ips.join(", "))); }
    parts.join(" · ")
}

/// How the page names the encryption a server reports. Stalwart v1.2.4 (the release mdmail tracks)
/// takes only `Disabled` or `Enabled` and chooses the algorithm itself
/// (`crates/registry/src/schema/structs.rs`, `EncryptionAtRest`), so mdmail only ever asks for
/// `Enabled`; the AES names are for an older server that reports one.
pub const ALGOS: [(&str, &str); 3] = [("Enabled", "Server default"), ("Aes256", "AES-256"), ("Aes128", "AES-128")];

fn credential_rows(out: &mut Vec<SettingRow>, st: &State, kind: Kind) {
    let (p, list, form, desc, exp, ips, title, blurb, none, new_label, hint) = match kind {
        Kind::AppPassword => ("app", &st.app_passwords, &st.app_form, &st.app_desc, &st.app_expires, &st.app_ips, "App passwords",
            "Extra passwords for mail apps that can’t ask for a second code.", "No app passwords yet.", "App name", "e.g. Thunderbird, iPhone Mail"),
        Kind::ApiKey => ("key", &st.api_keys, &st.key_form, &st.key_desc, &st.key_expires, &st.key_ips, "API keys",
            "Keys for programs and scripts that work with your mailbox, for example a backup.", "No API keys yet.", "Key name", "e.g. Backup script, CI runner"),
    };
    out.push(row("section", "", title, blurb, "", false));
    if !form.open && st.shown.is_none() {
        out.push(row("button", &format!("server.sec.{p}.new"), "", "", &format!("New {}", kind.noun()), false));
    }
    if form.open {
        out.push(row("text", &format!("server.sec.{p}.desc"), new_label, hint, desc, false));
        out.push(row("button", &format!("server.sec.{p}.more"), "", "", if form.more { "Fewer options" } else { "More options" }, false));
        if form.more {
            out.push(row("text", &format!("server.sec.{p}.expires"), "Expires (optional)", "YYYY-MM-DD. Empty for never.", exp, false));
            out.push(row("text", &format!("server.sec.{p}.ips"), "Allowed IP addresses (optional)", "Comma- or space-separated, e.g. 10.0.0.5, 192.168.1.0/24. Empty allows any address.", ips, false));
        }
        if st.full_access_warning {
            out.push(row("value", "server.sec.permission-warning", "This sign-in may limit AI and archive permissions.",
                "For full access, set up your own sign-in client above and sign in again.", "", false));
        }
        // one press creates, as a folder's Create does (no second, timed press)
        out.push(row("button", &format!("server.sec.{p}.create"), "", "", "Create", false));
        out.push(row("button", &format!("server.sec.{p}.cancel"), "", "", "Cancel", false));
    }
    if let Some(sh) = st.shown.as_ref().filter(|x| x.kind == kind) {
        out.push(row("details", "server.sec.shown", &format!("“{}” is ready", sh.label),
            &format!("Copy this {} now. You won’t see it again.", kind.noun()), &sh.secret, false));
        out.push(row("button", "server.sec.secret.copy", "", "", "Copy", false));
        out.push(row("button", "server.sec.secret.done", "", "", "Done", false));
    }
    if list.is_empty() { out.push(row("value", "", none, "", "", false)); }
    for c in list.iter() {
        let key = format!("server.sec.revoke.{p}:{}", c.id);
        let name = if c.description.is_empty() { &c.id } else { &c.description };
        // Delete asks with the shared dialog (`delete_prompt`)
        out.push(row("button", &key, name, &credential_desc(c), "Delete\u{2026}", false));
    }
}

/// The page's rows; `None` when the account has no management capability (the page keeps only what
/// it had before: the section is hidden, as in Bulwark).
pub fn rows(st: &State) -> Option<Vec<SettingRow>> {
    let show_own_client = !matches!(st.own_client, OwnClientState::Unavailable);
    if st.cap.is_none() && !show_own_client { return None; }
    let mut out = vec![];
    if !st.status.is_empty() { out.push(row("value", "", &st.status, "", "", false)); }
    if !st.sign_in_method.is_empty() {
        out.push(row("section", "", "Sign-in", &format!("How mdmail signs in to {}.", st.account), "", false));
        let help = match st.sign_in_method {
            "Single sign-on" => "Sign in through your browser.",
            "Password and authenticator code" => "Your authenticator app supplies a code after your password.",
            "App password" => "This app uses a separate password for mail.",
            _ => "You entered a password to connect this app.",
        };
        let mut again = row("button", "server.sec.client.again", "How you sign in", help, "Sign in again…", false);
        again.options.push(st.sign_in_method.into());
        out.push(again);
    }
    if st.cap.is_some() && st.password_session {
        let mut totp = row("button", if st.otp_enabled { "server.sec.totp.manage" } else { "server.sec.totp.start" },
            "Two-step sign-in", "Use a code from your authenticator app after your password.",
            if st.otp_enabled { "Manage…" } else { "Set up two-step sign-in" }, st.otp_enabled);
        totp.options.push(if st.otp_enabled { "On" } else { "Off" }.into());
        out.push(totp);
        out.push(row("button", "server.sec.pw.open", "Password", "Change the password for your mail account.", "Change password…", false));
        if st.totp.is_some() || st.totp_manage { totp_rows(st, &mut out); }
        if st.password_form { password_rows(st, &mut out); }
    } else if st.otp_checked {
        out.push(row("value", "", "Two-step sign-in", "", if st.otp_enabled { "On" } else { "Off" }, false));
    }
    if show_own_client {
        out.push(row("section", "", "Your own sign-in client", "Use a client registered in Stalwart with full access to grant AI and archive permissions to app passwords and API keys.", "", false));
        out.push(row("value", "", "Redirect address: http://127.0.0.1:8791/callback", "", "", false));
        if !st.client_status.is_empty() { out.push(row("value", "", &st.client_status, "", "", false)); }
        match &st.own_client {
            OwnClientState::Reading => out.push(row("value", "", "Reading the sign-in client…", "", "", false)),
            OwnClientState::ReadFailed(error) => {
                out.push(row("value", "", error, "", "", false));
                out.push(row("button", "server.sec.client.reload", "", "", "Retry reading sign-in client", false));
            }
            OwnClientState::Saving => out.push(row("value", "", "Saving the sign-in client…", "", "", false)),
            OwnClientState::Ready => own_client_rows(st, &mut out),
            OwnClientState::Unavailable => {}
        }
    }
    if st.cap.is_none() { return Some(out); }
    out.extend(crate::mail_apps::rows(&st.mail_apps, &st.account, !st.mail_apps_read));
    credential_rows(&mut out, st, Kind::AppPassword);
    // Bulwark keeps these two behind "Show advanced settings"; mdmail has no advanced mode (every
    // setting is on its page), so they show whenever the server offers them
    if st.api_keys_available { credential_rows(&mut out, st, Kind::ApiKey); }
    if st.crypto_available { crypto_rows(&mut out, st); }
    smime_rows(st, &mut out);
    Some(out)
}

fn password_rows(st: &State, out: &mut Vec<SettingRow>) {
    out.push(row("section", "", "Change password", "Other apps and devices that use this password will need the new one.", "", false));
    out.push(row("password", "server.sec.pw.cur", "Current password", "", &st.pw_cur, false));
    out.push(row("password", "server.sec.pw.new", "New password", "At least 8 characters.", &st.pw_new, false));
    out.push(row("password", "server.sec.pw.confirm", "Confirm new password", "", &st.pw_confirm, false));
    if st.otp_enabled { out.push(row("text", "server.sec.pw.otp", "Verification code", "The code from your authenticator app.", &st.pw_otp, false)); }
    out.push(row("button", "server.sec.pw.change", "", "", "Change password", false));
    out.push(row("button", "server.sec.pw.cancel", "", "", "Cancel", false));
}

fn totp_rows(st: &State, out: &mut Vec<SettingRow>) {
    let setup = st.totp.is_some();
    out.push(row("section", "", "Two-step sign-in", if setup { "Scan the QR code or enter the secret key in your authenticator app." }
        else { "Enter your password and a code to turn it off." }, "", false));
    if let Some(t) = &st.totp {
        out.push(row("details", TOTP_SECRET_KEY, "Secret key", "Enter this in your authenticator app.", &t.grouped(), false));
        out.push(row("details", QR_KEY, "QR code", "Scan it with your authenticator app.", &t.uri, false));
        out.push(row("details", TOTP_URI_KEY, "Setup link", "", &t.uri, false));
        out.push(row("button", "server.sec.totp.copy", "", "", "Copy link", false));
    }
    out.push(row("password", "server.sec.totp.pw", "Current password", "", &st.totp_pw, false));
    out.push(row("text", "server.sec.totp.code", "Verification code", "The 6-digit code your app shows now.", &st.totp_code, false));
    out.push(if setup { row("button", "server.sec.totp.confirm", "", "", "Turn on", false) }
        else { row("button", "server.sec.totp.disable", "", "", "Turn off", false) });
    out.push(row("button", "server.sec.totp.cancel", "", "", "Cancel", false));
}

fn own_client_rows(st: &State, out: &mut Vec<SettingRow>) {
    out.push(row("text", "server.sec.client.id", "Client ID", "Leave blank to use mdmail’s client.", &st.client_id, false));
    let hint = if st.client_has_secret { "A secret is saved. Leave blank to keep it for this client ID." }
        else { "Optional. Enter it if the Stalwart client requires one." };
    out.push(row("password", "server.sec.client.secret", "Client secret", hint, &st.client_secret, false));
    if st.client_has_secret {
        out.push(row("toggle", "server.sec.client.remove-secret", "Clear the saved secret", "", "", st.client_remove_secret));
    }
    out.push(row("button", "server.sec.client.save", "", "", "Save sign-in client", false));
}

fn crypto_rows(out: &mut Vec<SettingRow>, st: &State) {
    out.push(row("section", "", "Encryption at rest", "Encrypt the mail the server stores for you with your public key (S/MIME or PGP). Keep the private key safe: without it the encrypted mail cannot be read.", "", false));
    let enc = &st.encryption;
    let algo = ALGOS.iter().find(|a| a.0 == enc.kind).map(|a| a.1).unwrap_or(&enc.kind);
    out.push(row("value", "", if enc.enabled() { "Encryption is on" } else { "Encryption is off" }, "", if enc.enabled() { algo } else { "Disabled" }, false));
    if enc.enabled() {
        // asked with the window's careful question (`confirm_prompt`)
        out.push(row("button", "server.sec.enc.disable", "", "New mail is stored without encryption from then on.", "Turn off encryption\u{2026}", false));
    }
    out.push(row("section", "", "Public keys", "", "", false));
    if st.public_keys.is_empty() { out.push(row("value", "", "No public keys yet.", "", "", false)); }
    for k in &st.public_keys {
        let used = enc.enabled() && enc.public_key.as_deref() == Some(&k.id);
        let mut d = vec![];
        if used { d.push(format!("{} encryption in use", algo)); }
        if !k.emails.is_empty() { d.push(k.emails.join(", ")); }
        if let Some(e) = &k.expires_at { d.push(format!("expires {}", e.get(..10).unwrap_or(e))); }
        let label = if k.description.is_empty() { &k.id } else { &k.description };
        if !used && st.enc_pick.as_deref() != Some(&k.id) {
            out.push(row("button", &format!("server.sec.enc.pick:{}", k.id), label, &d.join(" · "), "Use for encryption", false));
        } else {
            out.push(row("value", "", label, &d.join(" · "), if used { "In use" } else { "Selected" }, false));
        }
        let del = format!("server.sec.pk.remove:{}", k.id);
        out.push(row("button", &del, "", if used { "Deleting this key turns encryption off first." } else { "" }, "Delete key\u{2026}", false));
    }
    if st.enc_pick.is_some() {
        out.push(row("section", "", "Turn on encryption with this key", "", "", false));
        out.push(row("toggle", "server.sec.enc.append", "Encrypt new emails on upload", "", "", st.enc_append));
        out.push(row("toggle", "server.sec.enc.spam", "Allow spam training before encrypting emails", "", "", st.enc_spam));
        out.push(row("button", "server.sec.enc.enable", "", "", "Turn on\u{2026}", false));
        out.push(row("button", "server.sec.enc.cancel", "", "", "Cancel", false));
    }
    out.push(row("text", "server.sec.pk.desc", "Public key name", "e.g. My Key", &st.pk_desc, false));
    out.push(row("textarea", "server.sec.pk.key", "Public key (S/MIME or PGP, ASCII-armored)", "Paste the public key here.", &st.pk_key, false));
    out.push(row("button", "server.sec.pk.add", "", "", "Add public key", false));
}

/// The reader's S/MIME key (encryption at rest): imported from the UI into the system keystore,
/// kept on this computer only, never on the server. Shows what is configured and the import form.
fn smime_rows(st: &State, out: &mut Vec<SettingRow>) {
    out.push(row("section", "", "S/MIME key", "Your S/MIME certificate and private key, kept in this computer's keychain, to read mail the server stores encrypted.", "", false));
    match crate::smime::info() {
        Some(info) => {
            // the subject is what an S/MIME sender sees; the expiry is its notAfter (UTC)
            let mut text = format!("{} · expires {}", info.subject, info.not_after);
            if info.expired { text.push_str(" · expired"); }
            out.push(row("value", "server.sec.smime.status", "S/MIME key", "", &text, false));
        }
        None => {
            out.push(row("value", "server.sec.smime.status", "S/MIME key", "Import your certificate and private key to read mail the server stores encrypted.", "Not imported", false));
        }
    }
    // the Remove row is offered whenever a key is stored, even one that no longer parses
    if crate::smime::stored() {
        out.push(row("button", "server.sec.smime.remove", "", "Forget this key: mail stored encrypted can no longer be read here.", "Remove S/MIME key\u{2026}", false));
    }
    if st.smime_form { smime_form_rows(st, out) }
    else {
        out.push(row("button", "server.sec.smime.new", "", "Import your S/MIME certificate and private key (PEM files).", "Import S/MIME key\u{2026}", false));
    }
}

/// The import form: the two files are picked with the system dialog (the window handles those
/// buttons), the passphrase is typed here (only needed for an encrypted PKCS#8 key), and Import
/// reads them and stores the pair.
fn smime_form_rows(st: &State, out: &mut Vec<SettingRow>) {
    let cert = if st.smime_cert.is_empty() { "Choose certificate file\u{2026}" } else { st.smime_cert.as_str() };
    let key = if st.smime_key.is_empty() { "Choose private key file\u{2026}" } else { st.smime_key.as_str() };
    out.push(row("button", "server.sec.smime.cert", "Certificate file", "Your S/MIME certificate (PEM or DER).", cert, false));
    out.push(row("button", "server.sec.smime.key", "Private key file", "The private key for this certificate (PKCS#8 or PKCS#1 PEM).", key, false));
    out.push(row("password", "server.sec.smime.pass", "Key passphrase", "Only for a passphrase-protected key; leave empty otherwise.", &st.smime_pass, false));
    out.push(row("button", "server.sec.smime.import", "", "Import the certificate and private key into this computer's keychain.", "Import", false));
    out.push(row("button", "server.sec.smime.cancel", "", "", "Cancel", false));
}

// ---------------------------------------------------------------- edits and buttons

/// Typing in a field of the page. Nothing is sent.
pub fn edit(st: &mut State, field: &str, value: &Value) {
    let text = || value.as_str().unwrap_or("").to_string();
    if field.starts_with("client.") {
        if st.own_client_ready() {
            match field {
                "client.id" => st.client_id = text(),
                "client.secret" => st.client_secret = zeroize::Zeroizing::new(text()),
                "client.remove-secret" => st.client_remove_secret = value.as_bool().unwrap_or(false),
                _ => {}
            }
        }
        return;
    }
    st.confirm.clear();
    st.confirm_at = None;
    match field {
        "pw.cur" => st.pw_cur = text(),
        "pw.new" => st.pw_new = text(),
        "pw.confirm" => st.pw_confirm = text(),
        "pw.otp" => st.pw_otp = text(),
        "totp.pw" => st.totp_pw = text(),
        "totp.code" => st.totp_code = text(),
        "app.desc" => st.app_desc = text(),
        "app.expires" => st.app_expires = text(),
        "app.ips" => st.app_ips = text(),
        "key.desc" => st.key_desc = text(),
        "key.expires" => st.key_expires = text(),
        "key.ips" => st.key_ips = text(),
        "pk.desc" => st.pk_desc = text(),
        "pk.key" => st.pk_key = text(),
        "smime.pass" => st.smime_pass = text(),
        "enc.append" => st.enc_append = value.as_bool().unwrap_or(false),
        "enc.spam" => st.enc_spam = value.as_bool().unwrap_or(false),
        // read-only text (the secret and link being shown): ignore edits
        _ => {}
    }
}

pub type Job = Box<dyn FnOnce(&Client, &Shared) -> Result<(), String> + Send>;

pub fn read_own_client(c: &Client, cache: &Shared) -> Option<Job> {
    read_own_client_with(c, cache, |login| crate::oauth::own_client(&login.server, &login.user))
}

pub(crate) fn read_own_client_with(c: &Client, cache: &Shared, read: impl FnOnce(&crate::oauth::LoginId) -> Result<Option<crate::oauth::OwnClient>, String> + Send + 'static) -> Option<Job> {
    let login = c.sync_login()?.clone();
    let owner = c.state_key();
    let epoch = {
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        g.sec.attach(c, &owner);
        if g.sec.own_client_dirty() || matches!(g.sec.own_client, OwnClientState::Reading | OwnClientState::Saving) { return None; }
        g.sec.own_client = OwnClientState::Reading;
        g.sec.client_status.clear();
        g.sec.epoch
    };
    Some(Box::new(move |c, cache| {
        let own = read(&login);
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        if !owns(&g.sec, epoch, &owner, &c.state_key()) { return Ok(()); }
        g.sec.own_client = match own {
            Ok(own) => {
                g.sec.client_has_secret = own.as_ref().is_some_and(|c| c.secret.is_some());
                g.sec.client_id = own.map_or_else(String::new, |c| c.id);
                g.sec.saved_client_id = g.sec.client_id.clone();
                OwnClientState::Ready
            }
            Err(error) => OwnClientState::ReadFailed(error),
        };
        Ok(())
    }))
}

pub fn save_own_client_job(st: &mut State) -> Option<Job> {
    if !st.own_client_ready() { return None; }
    let id = st.client_id.trim().to_owned();
    let secret = std::mem::take(&mut st.client_secret);
    let remove_secret = st.client_remove_secret;
    if id.len() > 256 || id.chars().any(char::is_control) || secret.len() > 1024 {
        st.client_status = "Check the length and characters of the client ID and secret.".into();
        return None;
    }
    if id.is_empty() && !secret.is_empty() {
        st.client_status = "Enter the client ID for this secret.".into();
        return None;
    }
    st.own_client = OwnClientState::Saving;
    st.client_status.clear();
    let (epoch, owner) = (st.epoch, st.owner.clone());
    Some(Box::new(move |c, cache| {
        let key = c.state_key();
        if !owns(&cache.lock().unwrap_or_else(|e| e.into_inner()).sec, epoch, &owner, &key) { return Ok(()); }
        let saved = c.sync_login().ok_or_else(|| "Open Password & sign-in from a signed-in account.".to_owned())
            .and_then(|login| crate::oauth::save_own_client(login, &id, &secret, remove_secret));
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        if !owns(&g.sec, epoch, &owner, &key) { return Ok(()); }
        g.sec.own_client = OwnClientState::Ready;
        match saved {
            Ok(has_secret) => {
                g.sec.client_id = id;
                g.sec.saved_client_id = g.sec.client_id.clone();
                g.sec.client_has_secret = has_secret;
                g.sec.client_remove_secret = false;
                g.sec.client_status = "Sign-in client saved. Sign in again to use it.".into();
            }
            Err(error) => {
                g.sec.client_status.clone_from(&error);
                return Err(error);
            }
        }
        Ok(())
    }))
}

/// What a finished job changes on the page; dropped when the page was reset while it ran.
type Update = Box<dyn FnOnce(&mut State) + Send>;

/// A confirming press counts only this long after the first one, so a double click is not a confirm.
const CONFIRM_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

fn noop() -> Option<Job> { Some(Box::new(|_, _| Ok(()))) }
fn refuse(st: &mut State, msg: &str) -> Option<Job> {
    st.status = msg.to_string();
    let error = st.status.clone();
    Some(Box::new(move |_, _| Err(error)))
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Run `calls` against the account's management capability; a failed request is its message.
fn send(c: &Client, calls: Value) -> Result<Vec<Value>, String> {
    let cap = management_capability(&c.session, &c.account).ok_or("This server has no account security settings.")?;
    c.request_using(&using(cap), calls)
}

/// Turn encryption at rest on with the server's own algorithm (`Enabled`, all Stalwart v1.2.4
/// accepts). An older server that refuses that `@type` is asked for AES-256 instead.
fn enable_encryption(c: &Client, key: &str, append: bool, spam: bool) -> Result<(), String> {
    const METHOD: &str = "x:AccountSettings/set";
    const FAILURE: &str = "Failed to update encryption settings";
    let request = |kind| send(c, update_encryption_calls(&c.account, kind, Some(key), append, spam)?);
    let response = request("Enabled")?;
    let error = &result_of(&response, METHOD)?["notUpdated"]["singleton"];
    if error["type"] == "invalidProperties" && error["description"].as_str().is_some_and(|s| s.contains("invalid '@type'")) {
        return check_singleton_set(&request("Aes256")?, METHOD, FAILURE);
    }
    check_singleton_set(&response, METHOD, FAILURE)
}

/// Server work of the page: one job at a time (a second press while one runs is refused, so a
/// double click cannot create two credentials or race a password switch), and only for the account
/// and page session it was started on. Its update of the page is applied only if that page session
/// is still the current one (a reset by closing Settings, signing out or switching accounts bumps
/// the epoch), so a late answer never writes a secret into another account's page.
fn run(st: &mut State, work: impl FnOnce(&Client) -> Result<Update, String> + Send + 'static) -> Option<Job> {
    if st.busy { return refuse(st, "Wait for the previous action to finish."); }
    st.busy = true;
    let (epoch, owner) = (st.epoch, st.owner.clone());
    Some(Box::new(move |c: &Client, k: &Shared| {
        let _busy = BusyGuard { cache: k, epoch };
        if !owns(&k.lock().unwrap_or_else(|e| e.into_inner()).sec, epoch, &owner, &c.state_key()) {
            return Err("The account changed. Open the page again.".into());
        }
        let r = work(c).map_err(|e| explain(e, c.tokens().as_ref()));
        let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
        if g.sec.epoch != epoch { return r.map(|_| ()); }
        match r { Ok(update) => { update(&mut g.sec); Ok(()) } Err(e) => Err(e) }
    }))
}

/// The key of a Settings button that signs the account out and opens the sign-in form again (the
/// saved browser login is forgotten, the server and user stay filled in), for a page that needs a
/// password or app-password sign-in. The window handles it (`Window::sign_in_again`); any page
/// may use it as `row("button", SIGN_IN_AGAIN_KEY, ...)`.
pub const SIGN_IN_AGAIN_KEY: &str = "server.sign-in-again";

/// How the app signs out on the event loop (set by main): the password change ended this session,
/// and the user is asked to sign in again with the message shown on the sign-in page. The hook is
/// given the `state_key` of the account whose session ended and the message.
type SignOutHook = Box<dyn Fn(String, String) + Send>;
static SIGN_OUT: std::sync::Mutex<Option<SignOutHook>> = std::sync::Mutex::new(None);

pub fn set_sign_out_hook(f: SignOutHook) { *SIGN_OUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(f); }

/// Run the app's sign-out of the account `key` (its `state_key`) with `msg`; false when no hook is set.
pub fn sign_out(key: &str, msg: &str) -> bool {
    match SIGN_OUT.lock().unwrap_or_else(|e| e.into_inner()).as_ref() { Some(f) => { f(key.to_string(), msg.to_string()); true } None => false }
}

/// Whether a sign-out may take the session in use (`current`, its `state_key`). `only`: the
/// account the hook signs out (whose session ended); `None` for the user's own Sign out, which
/// always applies. After a switch to another account in the meantime the hook's sign-out does
/// nothing, so that account's session and saved sign-in stay as they are. Main checks this and
/// takes the session under one lock of the session state.
pub fn sign_out_applies(current: Option<&str>, only: Option<&str>) -> bool {
    match only { None => true, Some(key) => !key.is_empty() && current == Some(key) }
}

/// Clears `busy` when a job ends in any way, a panic included (only for the page session it started in).
struct BusyGuard<'a> { cache: &'a Shared, epoch: u64 }
impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        let mut g = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if g.sec.epoch == self.epoch { g.sec.busy = false; }
    }
}

/// Whether the page state still belongs to the page session and account a job started on.
fn owns(st: &State, epoch: u64, owner: &str, key: &str) -> bool { st.epoch == epoch && !owner.is_empty() && st.owner == owner && owner == key }

/// What to do with the running session after the password changed (`header_pass` is the password
/// the session signs in with: the typed one, `typed$code` (an old session from before the code field
/// was removed), or something else, such as an app password or a browser token).
#[derive(Debug, PartialEq)]
pub enum Followup { Switch, EndSession, Keep }

pub fn classify_session(header_pass: &str, typed_current: &str, otp_on: bool) -> Followup {
    if header_pass == typed_current { return if otp_on { Followup::EndSession } else { Followup::Switch }; }
    // an old session signed in with "password$code": there is no code to send with the new password
    if header_pass.strip_prefix(typed_current).is_some_and(|rest| rest.starts_with('$')) { return Followup::EndSession; }
    Followup::Keep
}

/// The message when the key was in use: encryption is already off, the key is still there.
pub fn key_not_deleted(err: &str) -> String { format!("Encryption was turned off, but the key was not deleted: {err}") }

const ENCRYPT_WARNING: &str = "You will lose access to the contents of new encrypted mail without your private key. mdmail cannot decrypt message content. Keep your key to read that mail in a compatible app. Turning this off does not decrypt mail already stored.";

/// Buttons that only change which part of the page is open.
pub fn disclosure(st: &mut State, action: &str) -> bool {
    match action {
        "pw.open" => st.password_form = true,
        "pw.cancel" => {
            st.password_form = false;
            st.pw_cur.clear(); st.pw_new.clear(); st.pw_confirm.clear(); st.pw_otp.clear();
        }
        "totp.manage" => st.totp_manage = st.otp_enabled,
        "revoke.keep" => {},
        "smime.new" => st.smime_form = true,
        "smime.cancel" => {
            st.smime_form = false;
            st.smime_cert.clear(); st.smime_key.clear(); st.smime_pass.clear();
        }
        "app.new" | "app.more" | "app.cancel" | "key.new" | "key.more" | "key.cancel" => {
            let (name, verb) = action.split_once('.').unwrap();
            let (form, desc, expires, ips) = if name == "app" {
                (&mut st.app_form, &mut st.app_desc, &mut st.app_expires, &mut st.app_ips)
            } else {
                (&mut st.key_form, &mut st.key_desc, &mut st.key_expires, &mut st.key_ips)
            };
            match verb {
                "new" if st.shown.is_none() => form.open = true,
                "more" => form.more = !form.more,
                "cancel" if !st.busy => {
                    *form = CredentialForm::default();
                    desc.clear(); expires.clear(); ips.clear();
                }
                _ => return true,
            }
        }
        _ => return false,
    }
    st.confirm.clear();
    st.confirm_at = None;
    true
}

/// A button on the page (`what` is the key after `server.sec.`). Validation problems are written to
/// the page's status line right away; the job does the server work on a background thread.
pub fn button(st: &mut State, what: &str) -> Option<Job> { button_at(st, what, std::time::Instant::now(), false) }

/// The item a delete press names, for the shared delete dialog: its noun, its name and what
/// deleting it does. `None` for a press that deletes nothing, or an item no longer listed.
pub fn delete_prompt(st: &State, what: &str) -> Option<(&'static str, String, &'static str)> {
    let name = |id: &str, description: &str| if description.is_empty() { id.to_string() } else { description.to_string() };
    if let Some(id) = what.strip_prefix("revoke.app:") {
        let c = st.app_passwords.iter().find(|c| c.id == id)?;
        return Some((Kind::AppPassword.noun(), name(&c.id, &c.description), "Apps using this app password will lose access."));
    }
    if let Some(id) = what.strip_prefix("revoke.key:") {
        let c = st.api_keys.iter().find(|c| c.id == id)?;
        return Some((Kind::ApiKey.noun(), name(&c.id, &c.description), "Programs using this key will lose access."));
    }
    let id = what.strip_prefix("pk.remove:")?;
    let k = st.public_keys.iter().find(|k| k.id == id)?;
    let used = st.encryption.enabled() && st.encryption.public_key.as_deref() == Some(id);
    Some(("public key", name(&k.id, &k.description),
        if used { "Encryption at rest is turned off first: new mail is stored without encryption." } else { "Mail already stored stays as it is." }))
}

/// The Save of security form `form` (named by its Save: a Create, Change password, Turn on)
/// as it is now, what Ctrl+S presses in it: `None` while that form is closed.
pub fn form_save(st: &State, form: &'static str) -> Option<&'static str> {
    match form {
        "server.sec.app.create" => st.app_form.open.then_some(form),
        "server.sec.key.create" => st.key_form.open.then_some(form),
        "server.sec.pw.change" => st.password_form.then_some(form),
        // setting it up turns it on; managing it turns it off
        "server.sec.totp.confirm" => if st.totp.is_some() { Some(form) } else { st.totp_manage.then_some("server.sec.totp.disable") },
        "server.sec.client.save" => st.own_client_ready().then_some(form),
        "server.sec.enc.enable" => st.enc_pick.is_some().then_some(form),
        _ => Some(form),
    }
}

/// The security forms open now (a new app password or API key, the password change, two-step
/// sign-in, turning on encryption at rest with a picked key), each by its Save.
pub fn open_forms(st: &State) -> Vec<&'static str> {
    [(st.app_form.open, "server.sec.app.create"), (st.key_form.open, "server.sec.key.create"),
        (st.password_form, "server.sec.pw.change"), (st.totp.is_some() || st.totp_manage, "server.sec.totp.confirm"),
        (st.enc_pick.is_some(), "server.sec.enc.enable")]
        .into_iter().filter(|(open, _)| *open).filter_map(|(_, form)| form_save(st, form)).collect()
}

/// The New app password (`AppPassword`) or New API key form is open with something typed in it
/// (a name, an expiry, allowed addresses) and no job of the page is on its way: its Cancel asks
/// Save / Discard / Cancel first, as the New masked address's does.
pub fn credential_changed(st: &State, kind: Kind) -> bool {
    let (form, desc, expires, ips) = match kind {
        Kind::AppPassword => (&st.app_form, &st.app_desc, &st.app_expires, &st.app_ips),
        Kind::ApiKey => (&st.key_form, &st.key_desc, &st.key_expires, &st.key_ips),
    };
    form.open && !st.busy && [desc, expires, ips].iter().any(|t| !t.is_empty())
}

/// The asked Discard of a New app password or New API key: the form closes, its fields cleared.
pub fn discard_credential(st: &mut State, kind: Kind) {
    if st.busy { return; }
    disclosure(st, if kind == Kind::AppPassword { "app.cancel" } else { "key.cancel" });
}

/// The forms a generic Save must never commit (it would change the password, turn two-step
/// sign-in on or off, or turn on encryption at rest): closing one that is changed asks
/// Discard / Keep editing only, never Save. Each by its commit, as `form_of_row` names it.
pub const DISCARD_ONLY: [&str; 3] = ["server.sec.pw.change", "server.sec.totp.confirm", "server.sec.enc.enable"];

/// What leaving Settings, quitting or changing accounts asks Discard / Keep editing about, one
/// at a time, never Save: the [`DISCARD_ONLY`] forms, then a typed New app password and New
/// API key (a Save there would create one whose secret is shown once, on a page being left).
/// Their own Cancel still asks Save / Discard / Cancel, the secret then shown where the user is.
pub const LEAVE_DISCARD_ONLY: [&str; 5] = ["server.sec.pw.change", "server.sec.totp.confirm", "server.sec.enc.enable",
    "server.sec.app.create", "server.sec.key.create"];

/// Discard-only form `form` is open and changed: a password or code typed, an encryption
/// choice switched on (the key picked alone is no change). Not while a job of the page is on
/// its way (its answer clears the form).
pub fn discard_only_changed(st: &State, form: &str) -> bool {
    if st.busy { return false; }
    match form {
        "server.sec.pw.change" => st.password_form && [&st.pw_cur, &st.pw_new, &st.pw_confirm, &st.pw_otp].iter().any(|t| !t.is_empty()),
        "server.sec.totp.confirm" => (st.totp.is_some() || st.totp_manage) && (!st.totp_pw.is_empty() || !st.totp_code.is_empty()),
        "server.sec.enc.enable" => st.enc_pick.is_some() && (st.enc_append || st.enc_spam),
        "server.sec.app.create" => credential_changed(st, Kind::AppPassword),
        "server.sec.key.create" => credential_changed(st, Kind::ApiKey),
        _ => false,
    }
}

/// The question's words for discard-only form `form`: its title, what discarding it keeps,
/// and the field the keyboard goes back to on Keep editing.
pub fn discard_only_words(st: &State, form: &str) -> (&'static str, &'static str, &'static str) {
    match form {
        "server.sec.pw.change" => ("Discard the password change?",
            "The passwords you typed are cleared. Your password stays as it is.", "server.sec.pw.cur"),
        "server.sec.totp.confirm" if st.totp.is_none() => ("Discard turning off two-step sign-in?",
            "What you typed is cleared. Two-step sign-in stays on.", "server.sec.totp.pw"),
        "server.sec.totp.confirm" => ("Discard the two-step sign-in setup?",
            "What you typed is cleared. Two-step sign-in stays off.", "server.sec.totp.pw"),
        "server.sec.app.create" => ("Discard the new app password?",
            "What you typed is cleared. No app password is created.", "server.sec.app.desc"),
        "server.sec.key.create" => ("Discard the new API key?",
            "What you typed is cleared. No API key is created.", "server.sec.key.desc"),
        _ => ("Discard turning on encryption at rest?",
            "Your choices are cleared. Encryption at rest stays as it is.", "server.sec.enc.append"),
    }
}

/// The asked Discard of discard-only form `form`: it closes, what was typed cleared (as its
/// Cancel does).
pub fn discard_only(st: &mut State, form: &str) {
    match form {
        "server.sec.pw.change" => { disclosure(st, "pw.cancel"); }
        "server.sec.totp.confirm" => { st.totp = None; st.totp_manage = false; st.totp_pw.clear(); st.totp_code.clear(); }
        "server.sec.enc.enable" => { st.enc_pick = None; st.enc_append = false; st.enc_spam = false; }
        "server.sec.app.create" => discard_credential(st, Kind::AppPassword),
        "server.sec.key.create" => discard_credential(st, Kind::ApiKey),
        _ => {}
    }
}

/// The careful question (Cancel first and focused, as Troubleshooting's Reset) a press that is
/// not a delete but needs consent asks first: title, what it does, the action's words.
pub fn confirm_prompt(st: &State, what: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match what {
        "enc.enable" if st.enc_pick.is_some() => Some(("Turn on encryption at rest?", ENCRYPT_WARNING, "Turn on")),
        "enc.disable" if st.encryption.enabled() => Some(("Turn off encryption at rest?",
            "New mail is stored without encryption from then on. Mail already stored stays encrypted.", "Turn off")),
        "smime.remove" if crate::smime::stored() => Some(("Remove the S/MIME key?",
            "Mail the server stores encrypted can no longer be read here until you import the key again.", "Remove")),
        _ => None,
    }
}

/// A delete or a careful press the window's dialog has asked about: its answer is the
/// confirmation, so the press runs at once (no second press).
pub fn confirmed_button(st: &mut State, what: &str) -> Option<Job> {
    if delete_prompt(st, what).is_none() && confirm_prompt(st, what).is_none() { return None; }
    button_at(st, what, std::time::Instant::now(), true)
}

/// A press at `now`. `asked`: the window's dialog has asked about it (its answer is the
/// confirmation); otherwise a press that needs one is armed and a second, later press confirms.
fn button_at(st: &mut State, what: &str, now: std::time::Instant, asked: bool) -> Option<Job> {
    if st.busy && matches!(what, "app.create" | "key.create" | "pk.add") {
        return refuse(st, "Wait for the previous action to finish.");
    }
    // a second press confirms, but not within a double click; any other press cancels the wait
    let key = format!("server.sec.{what}");
    let pending = std::mem::take(&mut st.confirm);
    let armed = st.confirm_at.take();
    let confirmed = asked || (pending == key && armed.is_some_and(|t| now.saturating_duration_since(t) >= CONFIRM_DELAY));
    if pending == key && !confirmed { st.confirm = pending; st.confirm_at = armed; return noop(); }
    let arm = |st: &mut State| { st.confirm = key.clone(); st.confirm_at = Some(now); };
    st.status.clear();
    let epoch = st.epoch;
    match what {
        "pw.change" => {
            if st.pw_cur.is_empty() { return refuse(st, "Enter your current password."); }
            if let Err(e) = check_new_password(&st.pw_new, &st.pw_confirm) { return refuse(st, &e); }
            if st.otp_enabled && st.pw_otp.trim().is_empty() { return refuse(st, "Enter a verification code."); }
            let (cur, new, otp, otp_on) = (st.pw_cur.clone(), st.pw_new.clone(), st.pw_otp.clone(), st.otp_enabled);
            run(st, move |c| {
                let r = send(c, change_password_calls(&c.account, &cur, &new, otp_on.then_some(otp.as_str())))?;
                check_singleton_set(&r, "x:AccountPassword/set", "Failed to change password")?;
                let follow = c.basic_password().map_or(Followup::Keep, |p| classify_session(&p, &cur, otp_on));
                let note = match follow {
                    Followup::Switch => {
                        c.set_basic_password(&new);
                        // a remembered sign-in is rewritten only when it holds the password just replaced
                        crate::oauth::change_saved_password(c.login_key(), &cur, &new);
                        "Password changed.".to_string()
                    }
                    Followup::EndSession => {
                        // the session cannot follow the new password: sign out (the app's own flow,
                        // which also forgets the remembered sign-in) and ask for the new password
                        let msg = "Password changed. Sign in again with your new password.".to_string();
                        // a remembered password that is the one just replaced is stale; any other
                        // (an app password) still works and is kept
                        clear_remembered_password(c, &cur);
                        c.end_session();
                        sign_out(&c.state_key(), &msg);
                        msg
                    }
                    Followup::Keep => "Password changed. This session signs in with something else (an app password), which still works.".to_string(),
                };
                Ok(Box::new(move |s: &mut State| {
                    s.pw_cur.clear(); s.pw_new.clear(); s.pw_confirm.clear(); s.pw_otp.clear();
                    s.password_form = false;
                    s.status = note;
                }) as Update)
            })
        }
        // what only opens, closes or picks on the page is no server job (no Saving… and
        // Saved.: review N4); the page reads the state again after every press
        "totp.start" => {
            st.totp_pw.clear(); st.totp_code.clear();
            match Totp::generate(&st.account, TOTP_ISSUER) {
                Ok(t) => { st.totp = Some(t); None }
                Err(e) => refuse(st, &e),
            }
        }
        "totp.cancel" => { st.totp = None; st.totp_manage = false; st.totp_pw.clear(); st.totp_code.clear(); None }
        "totp.copy" => {
            let uri = st.totp.as_ref()?.uri.clone();
            Some(Box::new(move |_, k: &Shared| {
                let ok = crate::platform::copy_secret(&uri);
                let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
                if g.sec.epoch == epoch { g.sec.status = if ok { "Link copied.".into() } else { "Could not copy the link.".into() }; }
                Ok(())
            }))
        }
        "totp.confirm" => {
            let t = st.totp.as_ref()?;
            if st.totp_pw.is_empty() { return refuse(st, "Password is required"); }
            if st.totp_code.trim().is_empty() { return refuse(st, "Verification code is required"); }
            if !totp_valid(&t.secret, &st.totp_code, now_unix()) { return refuse(st, "Invalid verification code. Check your authenticator app and try again."); }
            let (pw, code, url) = (st.totp_pw.clone(), st.totp_code.trim().to_string(), t.uri.clone());
            run(st, move |c| {
                let r = send(c, enable_totp_calls(&c.account, &pw, &url, &code))?;
                check_singleton_set(&r, "x:AccountPassword/set", "Failed to enable 2FA")?;
                // a remembered password cannot sign in once 2FA is on (402): every start would fail and count as a bad login
                let forgot = clear_remembered_password(c, &pw);
                Ok(Box::new(move |s: &mut State| {
                    s.totp = None; s.totp_pw.clear(); s.totp_code.clear(); s.otp_enabled = true;
                    s.status = if forgot { "Two-step sign-in is on. Your remembered password was cleared. Next time, use your browser, your password and authenticator code, or an app password.".into() }
                        else { "Two-step sign-in is on.".into() };
                }) as Update)
            })
        }
        "totp.disable" => {
            if st.totp_pw.is_empty() { return refuse(st, "Password is required"); }
            if st.totp_code.trim().is_empty() { return refuse(st, "Verification code is required"); }
            let (pw, code) = (st.totp_pw.clone(), st.totp_code.clone());
            run(st, move |c| {
                let r = send(c, disable_totp_calls(&c.account, &pw, Some(&code)))?;
                check_singleton_set(&r, "x:AccountPassword/set", "Failed to disable 2FA")?;
                Ok(Box::new(|s: &mut State| {
                    s.totp_pw.clear(); s.totp_code.clear(); s.otp_enabled = false;
                    s.totp_manage = false;
                    s.status = "Two-step sign-in is off.".into();
                }) as Update)
            })
        }
        "app.create" | "key.create" => {
            if st.shown.is_some() { return refuse(st, "Copy the new credential and choose Done first."); }
            let kind = if what == "app.create" { Kind::AppPassword } else { Kind::ApiKey };
            let (desc, exp, ips) = if kind == Kind::AppPassword { (&st.app_desc, &st.app_expires, &st.app_ips) } else { (&st.key_desc, &st.key_expires, &st.key_ips) };
            if desc.trim().is_empty() { return refuse(st, &format!("Give the {} a name.", kind.noun())); }
            let expires_at = match expiry_from_date(exp) { Ok(e) => e, Err(e) => return refuse(st, &e) };
            let input = CredentialInput { description: desc.trim().to_string(), expires_at, allowed_ips: parse_ip_list(ips) };
            if kind == Kind::ApiKey && !st.api_keys_available { return None; }
            run(st, move |c| {
                let r = send(c, create_credential_calls(&c.account, kind, &input)).map_err(credential_creation_error)?;
                let (_id, secret) = parse_created_credential(&r, kind)?;
                Ok(Box::new(move |s: &mut State| {
                    if kind == Kind::AppPassword {
                        s.app_form = CredentialForm::default();
                        s.app_desc.clear(); s.app_expires.clear(); s.app_ips.clear();
                    } else {
                        s.key_form = CredentialForm::default();
                        s.key_desc.clear(); s.key_expires.clear(); s.key_ips.clear();
                    }
                    s.shown = Some(Shown { label: input.description.clone(), secret, kind });
                    s.status = format!("The {} was created.", kind.noun());
                }) as Update)
            })
        }
        "secret.copy" => {
            let secret = st.shown.as_ref()?.secret.clone();
            Some(Box::new(move |_, k: &Shared| {
                let ok = crate::platform::copy_secret(&secret);
                let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
                if g.sec.epoch == epoch { g.sec.status = if ok { "Copied.".into() } else { "Could not copy.".into() }; }
                Ok(())
            }))
        }
        "secret.done" => { st.shown = None; None }
        w if w.starts_with("mailapp.copy:") => {
            let n: usize = w["mailapp.copy:".len()..].parse().ok()?;
            let (label, _, text) = crate::mail_apps::copy_list(&st.mail_apps, &st.account).into_iter().nth(n)?;
            let what = label.split(':').next().unwrap_or("Text").to_string();
            Some(Box::new(move |_, k: &Shared| {
                let ok = crate::platform::copy_text(&text);
                let mut g = k.lock().unwrap_or_else(|e| e.into_inner());
                if g.sec.epoch == epoch { g.sec.status = if ok { format!("{what} copied.") } else { "Could not copy.".into() }; }
                Ok(())
            }))
        }
        w if w.starts_with("revoke.app:") || w.starts_with("revoke.key:") => {
            if !confirmed { arm(st); return noop(); }
            let kind = if w.starts_with("revoke.app:") { Kind::AppPassword } else { Kind::ApiKey };
            let id = w.split_once(':')?.1.to_string();
            run(st, move |c| {
                let r = send(c, destroy_calls(&c.account, kind.set_method(), &id))?;
                check_destroyed(&r, kind.set_method(), &id)?;
                Ok(Box::new(move |s: &mut State| s.status = format!("The {} was deleted.", kind.noun())) as Update)
            })
        }
        "pk.add" => {
            if st.pk_key.to_ascii_uppercase().contains("PRIVATE KEY") {
                return refuse(st, "This text contains a private key. Paste only your public key.");
            }
            if st.pk_desc.trim().is_empty() || st.pk_key.trim().is_empty() { return refuse(st, "Give the key a name and paste the public key."); }
            let (d, key) = (st.pk_desc.trim().to_string(), st.pk_key.trim().to_string());
            run(st, move |c| {
                let r = send(c, create_public_key_calls(&c.account, &d, &key))?;
                check_created_public_key(&r)?;
                Ok(Box::new(|s: &mut State| { s.pk_desc.clear(); s.pk_key.clear(); s.status = "Public key added.".into(); }) as Update)
            })
        }
        w if w.starts_with("pk.remove:") => {
            if !confirmed { arm(st); return noop(); }
            let id = w.split_once(':')?.1.to_string();
            // a key that encrypts the mail is not pulled out from under it: encryption goes off first
            let in_use = st.encryption.enabled() && st.encryption.public_key.as_deref() == Some(&id);
            run(st, move |c| {
                if in_use {
                    let off = update_encryption_calls(&c.account, "Disabled", None, false, false)?;
                    check_singleton_set(&send(c, off)?, "x:AccountSettings/set", "Failed to update encryption settings")?;
                }
                let deleted = send(c, destroy_calls(&c.account, "x:PublicKey/set", &id)).and_then(|r| check_destroyed(&r, "x:PublicKey/set", &id));
                if let Err(e) = deleted { return Err(if in_use { key_not_deleted(&e) } else { e }); }
                Ok(Box::new(move |s: &mut State| {
                    // a key picked for encryption and then deleted is no longer the pick
                    if s.enc_pick.as_deref() == Some(id.as_str()) { s.enc_pick = None; }
                    s.status = "Public key deleted.".into();
                }) as Update)
            })
        }
        w if w.starts_with("enc.pick:") => { st.enc_pick = Some(w.split_once(':')?.1.to_string()); st.enc_append = false; st.enc_spam = false; None }
        "enc.cancel" => { st.enc_pick = None; None }
        "enc.enable" => {
            let key = st.enc_pick.clone()?;
            if !confirmed { arm(st); return noop(); }
            let (a, sp) = (st.enc_append, st.enc_spam);
            run(st, move |c| {
                enable_encryption(c, &key, a, sp)?;
                Ok(Box::new(|s: &mut State| { s.enc_pick = None; s.status = "Encryption at rest is on.".into(); }) as Update)
            })
        }
        "enc.disable" => {
            if !confirmed { arm(st); return noop(); }
            run(st, move |c| {
                let calls = update_encryption_calls(&c.account, "Disabled", None, false, false)?;
                check_singleton_set(&send(c, calls)?, "x:AccountSettings/set", "Failed to update encryption settings")?;
                Ok(Box::new(|s: &mut State| s.status = "Encryption at rest is off.".into()) as Update)
            })
        }
        "smime.remove" => {
            if !crate::smime::stored() { return None; }
            if !confirmed { arm(st); return noop(); }
            // local only: forget the keychain entries and stop decrypting at once (no server call)
            run(st, move |_c| {
                crate::smime::clear_key();
                Ok(Box::new(move |s: &mut State| s.status = "S/MIME key removed.".into()) as Update)
            })
        }
        _ => None,
    }
}

/// Clear the remembered password of this account when it is the one typed in the two-step form
/// (the account stays in the switcher; only the stale secret goes).
fn clear_remembered_password(c: &Client, typed: &str) -> bool {
    c.basic_user().is_some() && !typed.is_empty() && crate::oauth::change_saved_password(c.login_key(), typed, "")
}

/// The sign-out's status line with the reason for it after it (a keychain warning stays in front).
pub fn append_status(current: &str, msg: &str) -> String {
    let c = current.trim();
    if c.is_empty() { msg.to_string() } else { format!("{c} {msg}") }
}

// ---------------------------------------------------------------- loading

/// Read what the page shows. Runs on a background thread; the error, if any, is the page's.
/// Its result is dropped when the page was reset (another account, Settings closed) while it ran.
pub fn load(c: &Client, cache: &Shared) -> Result<(), String> {
    load_page(c, cache).map_err(|e| explain(e, c.tokens().as_ref()))
}

/// Keeps what the server said about other mail apps (`None`: nothing) and marks it read, unless
/// the page was reset since the load began.
fn store_mail_apps(cache: &Shared, epoch: u64, apps: Option<crate::mail_apps::MailApps>) {
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.sec.epoch != epoch { return; }
    g.sec.mail_apps = apps;
    g.sec.mail_apps_read = true;
}

fn load_page(c: &Client, cache: &Shared) -> Result<(), String> {
    let cap = management_capability(&c.session, &c.account);
    let key = c.state_key();
    let epoch = {
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        g.sec.attach(c, &key);
        g.sec.checked = true;
        g.sec.cap = cap;
        g.sec.epoch
    };
    let Some(cap) = cap else {
        store_mail_apps(cache, epoch, None);
        return Ok(());
    };
    let u = using(cap);
    // the server's names for other mail apps: a courtesy, never an error of the page
    let address = if c.username.contains('@') { c.username.clone() } else {
        c.identities().ok().and_then(|l| l.iter().find_map(|i| i["email"].as_str().map(String::from))).unwrap_or_default() };
    // read beside the security data, never in front of it: a slow endpoint delays nothing, and
    // the panel's line stops saying "Reading" whatever happens to the rest of the load
    let base = c.base.clone();
    let shared = cache.clone();
    std::thread::spawn(move || store_mail_apps(&shared, epoch, crate::mail_apps::fetch(&base, &address)));
    let r = c.request_using(&u, auth_info_calls(&c.account))?;
    let info = parse_auth_info(&r)?;
    let mut apps = vec![];
    let mut keys = vec![];
    let follow = credentials_calls(&c.account, &info.app_ids, &info.key_ids);
    if follow.as_array().is_some_and(|a| !a.is_empty()) {
        let r = c.request_using(&u, follow)?;
        if !info.app_ids.is_empty() { apps = parse_credentials(&result_of(&r, "x:AppPassword/get")?["list"]); }
        if !info.key_ids.is_empty() { keys = parse_credentials(&result_of(&r, "x:ApiKey/get")?["list"]); }
    }
    // encryption at rest is a courtesy: a server that refuses it hides that section only
    let crypto = (|| -> Result<(Encryption, Vec<PublicKey>), String> {
        let r = c.request_using(&u, crypto_calls(&c.account))?;
        let enc = parse_encryption(&r)?;
        let ids = strings(&result_of(&r, "x:PublicKey/query")?["ids"]);
        let list = if ids.is_empty() { vec![] } else {
            let g = c.request_using(&u, public_keys_get_calls(&c.account, &ids))?;
            parse_public_keys(&result_of(&g, "x:PublicKey/get")?["list"])
        };
        Ok((enc, list))
    })();
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.sec.epoch != epoch { return Ok(()); }
    g.sec.otp_enabled = info.otp_enabled;
    g.sec.otp_checked = true;
    g.sec.app_passwords = apps;
    g.sec.api_keys = keys;
    g.sec.api_keys_available = info.api_keys_available;
    match crypto {
        Ok((enc, list)) => { g.sec.encryption = enc; g.sec.public_keys = list; g.sec.crypto_available = true; }
        Err(_) => { g.sec.crypto_available = false; }
    }
    drop_gone_pick(&mut g.sec);
    Ok(())
}

/// The key picked to turn encryption on with is gone from a fresh read (deleted elsewhere, or the
/// section is hidden now): its form closes, so its Turn on… never names a key that is not there.
fn drop_gone_pick(st: &mut State) {
    let gone = st.enc_pick.as_ref().is_some_and(|id| !st.crypto_available || !st.public_keys.iter().any(|k| k.id == *id));
    if gone { st.enc_pick = None; }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_again_is_said_only_for_a_forbidden_browser_sign_in_missing_an_offered_scope() {
        let plain = crate::jmap::method_error(&json!({"type": "forbidden"}));
        let tok = |scope: &str, offered: bool| crate::oauth::Tokens { access: String::new(), refresh: None, expires: None, token_endpoint: String::new(), client_id: String::new(), client_secret: None, password_code: false, scope: scope.into(), scopes_offered: offered, scopes_requested: None, user: String::new() };
        let all = "openid urn:stalwart:oauth:scope:security urn:stalwart:oauth:scope:settings";
        assert!(explain(plain.clone(), Some(&tok("openid", true))).contains("sign in again"));
        assert!(explain(plain.clone(), Some(&tok("", false))).contains("sign in again"), "a session from before the scopes were recorded");
        assert_eq!(explain(plain.clone(), Some(&tok("openid", false))), plain, "the server never offered them");
        assert_eq!(explain(plain.clone(), Some(&tok(all, true))), plain);
        assert_eq!(explain(plain.clone(), None), plain);
        let ro = crate::jmap::method_error(&json!({"type": "accountReadOnly"}));
        assert_ne!(ro, plain);
        assert_eq!(explain(ro.clone(), Some(&tok("", false))), ro);
        // a server that offered only the security scope: settings was never asked for
        let security = "urn:stalwart:oauth:scope:security";
        let asked = |scope: &str, requested: &str| crate::oauth::Tokens { scopes_requested: Some(requested.into()), ..tok(scope, true) };
        assert_eq!(explain(plain.clone(), Some(&asked(&format!("openid {security}"), security))), plain);
        assert!(explain(plain.clone(), Some(&asked("openid", security))).contains("sign in again"), "asked, not granted");
        assert_eq!(explain(plain.clone(), Some(&asked("openid", ""))), plain, "asked for neither");
        // a session saved before the requested scopes were kept still reads as before
        assert!(explain(plain.clone(), Some(&tok(&format!("openid {security}"), true))).contains("sign in again"));
    }

    fn session(cap: Option<&str>) -> Value {
        let caps = match cap { Some(c) => json!({"urn:ietf:params:jmap:mail": {}, c: {}}), None => json!({"urn:ietf:params:jmap:mail": {}}) };
        json!({"capabilities": {"urn:stalwart:jmap": {}}, "accounts": {"a1": {"accountCapabilities": caps}}})
    }

    #[test]
    fn capability_comes_from_the_account_not_the_server() {
        assert_eq!(management_capability(&session(Some("urn:stalwart:jmap")), "a1"), Some("urn:stalwart:jmap"));
        assert_eq!(management_capability(&session(Some("urn:inbuxa:jmap:registry")), "a1"), Some("urn:inbuxa:jmap:registry"));
        // the server-wide list names it, the account does not
        assert_eq!(management_capability(&session(None), "a1"), None);
        assert_eq!(management_capability(&session(Some("urn:stalwart:jmap")), "other"), None);
    }

    #[test]
    fn page_is_hidden_without_the_capability() {
        assert!(rows(&State::default()).is_none());
    }

    #[test]
    fn password_request_matches_bulwark() {
        let c = change_password_calls("a1", "old", "new-secret", None);
        assert_eq!(c, json!([["x:AccountPassword/set", {"accountId": "a1", "update": {"singleton": {"currentSecret": "old", "secret": "new-secret"}}}, "0"]]));
        let c = change_password_calls("a1", "old", "new-secret", Some(" 123456 "));
        assert_eq!(c[0][1]["update"]["singleton"]["otpAuth/otpCode"], "123456");
        assert!(c[0][1]["update"]["singleton"].get("otpAuth").is_none(), "a whole otpAuth object would reset the url");
        assert!(change_password_calls("a1", "o", "n", Some("  "))[0][1]["update"]["singleton"].get("otpAuth/otpCode").is_none());
    }

    #[test]
    fn totp_requests_match_bulwark() {
        let on = enable_totp_calls("a1", "pw", "otpauth://x", "123456");
        assert_eq!(on[0][1]["update"]["singleton"], json!({"currentSecret": "pw", "otpAuth": {"otpUrl": "otpauth://x", "otpCode": "123456"}}));
        let off = disable_totp_calls("a1", "pw", Some(" 654321 "));
        assert_eq!(off[0][1]["update"]["singleton"], json!({"currentSecret": "pw", "otpAuth": {"otpUrl": null, "otpCode": "654321"}}));
        assert_eq!(disable_totp_calls("a1", "pw", None)[0][1]["update"]["singleton"]["otpAuth"], json!({"otpUrl": null}));
    }

    #[test]
    fn credential_requests() {
        let input = CredentialInput { description: "Phone".into(), expires_at: Some("2027-01-31T00:00:00Z".into()), allowed_ips: vec!["10.0.0.5".into()] };
        let c = create_credential_calls("a1", Kind::AppPassword, &input);
        assert_eq!(c, json!([["x:AppPassword/set", {"accountId": "a1", "create": {"new": {"description": "Phone", "expiresAt": "2027-01-31T00:00:00Z", "allowedIps": {"10.0.0.5": true}}}}, "0"]]));
        let bare = CredentialInput { description: "CI".into(), expires_at: None, allowed_ips: vec![] };
        assert_eq!(create_credential_calls("a1", Kind::ApiKey, &bare), json!([["x:ApiKey/set", {"accountId": "a1", "create": {"new": {"description": "CI"}}}, "0"]]));
        assert_eq!(destroy_calls("a1", "x:ApiKey/set", "k1"), json!([["x:ApiKey/set", {"accountId": "a1", "destroy": ["k1"]}, "0"]]));
        assert_eq!(credentials_calls("a1", &["p".into()], &[]), json!([["x:AppPassword/get", {"accountId": "a1", "ids": ["p"]}, "app"]]));
        assert_eq!(credentials_calls("a1", &[], &[]), json!([]));
    }

    #[test]
    fn encryption_requests() {
        let on = update_encryption_calls("a1", "Aes256", Some("k1"), true, false).unwrap();
        assert_eq!(on[0][1]["update"]["singleton"]["encryptionAtRest"], json!({"@type": "Aes256", "publicKey": "k1", "encryptOnAppend": true, "allowSpamTraining": false}));
        let default = update_encryption_calls("a1", "Enabled", Some("k1"), false, false).unwrap();
        assert_eq!(default[0][1]["update"]["singleton"]["encryptionAtRest"]["@type"], "Enabled");
        let off = update_encryption_calls("a1", "Disabled", Some("k1"), true, true).unwrap();
        assert_eq!(off[0][1]["update"]["singleton"]["encryptionAtRest"], json!({"@type": "Disabled"}));
        assert!(update_encryption_calls("a1", "Aes128", None, false, false).is_err());
        assert!(update_encryption_calls("a1", "Rot13", Some("k"), false, false).is_err());
        let k = create_public_key_calls("a1", "Mine", "public key");
        assert_eq!(k[0][1]["create"]["new1"], json!({"description": "Mine", "key": "public key"}));
    }

    #[test]
    fn auth_info_parses_and_hides_api_keys_the_server_refuses() {
        let r = vec![
            json!(["x:AccountPassword/get", {"list": [{"otpAuth": {"otpUrl": "otpauth://totp/x"}}]}, "0"]),
            json!(["x:AppPassword/query", {"ids": ["p1", "p2"]}, "1"]),
            json!(["x:ApiKey/query", {"ids": ["k1"]}, "2"]),
        ];
        assert_eq!(parse_auth_info(&r).unwrap(), AuthInfo { otp_enabled: true, app_ids: vec!["p1".into(), "p2".into()], key_ids: vec!["k1".into()], api_keys_available: true });
        let r = vec![
            json!(["x:AccountPassword/get", {"list": [{"otpAuth": null}]}, "0"]),
            json!(["x:AppPassword/query", {"ids": []}, "1"]),
            json!(["error", {"type": "forbidden"}, "2"]),
        ];
        let i = parse_auth_info(&r).unwrap();
        assert!(!i.otp_enabled && i.app_ids.is_empty() && !i.api_keys_available);
        // the password object itself failing is an error of the page
        assert!(parse_auth_info(&[json!(["error", {"type": "forbidden"}, "0"])]).unwrap_err().contains("permission"));
    }

    #[test]
    fn credentials_and_keys_parse() {
        let l = json!([{"id": "p1", "description": "Phone", "createdAt": "2026-11-01T10:00:00Z", "expiresAt": null, "allowedIps": {"10.0.0.5": true, "192.168.1.0/24": true}}, {"id": "p2"}]);
        let c = parse_credentials(&l);
        assert_eq!(c[0], Credential { id: "p1".into(), description: "Phone".into(), created_at: Some("2026-11-01T10:00:00Z".into()), expires_at: None, allowed_ips: vec!["10.0.0.5".into(), "192.168.1.0/24".into()] });
        assert_eq!(c[1].description, "");
        assert_eq!(credential_desc(&c[0]), "Created 2026-11-01 · never expires · only from 10.0.0.5, 192.168.1.0/24");
        let k = parse_public_keys(&json!([{"id": "k1", "description": "Mine", "key": "x", "emailAddresses": {"ann@example.test": true}}, {"id": "k2", "emailAddresses": ["bob@example.test"]}]));
        assert_eq!(k[0].emails, vec!["ann@example.test"]);
        assert_eq!(k[1].emails, vec!["bob@example.test"]);
        let e = parse_encryption(&[json!(["x:AccountSettings/get", {"list": [{"encryptionAtRest": {"@type": "Aes128", "publicKey": "k1", "encryptOnAppend": true}}]}, "0"])]).unwrap();
        assert_eq!(e, Encryption { kind: "Aes128".into(), public_key: Some("k1".into()), encrypt_on_append: true, allow_spam_training: false });
        assert!(e.enabled());
        let none = parse_encryption(&[json!(["x:AccountSettings/get", {"list": [{}]}, "0"])]).unwrap();
        assert!(!none.enabled());
    }

    #[test]
    fn set_answers_surface_the_server_message() {
        let bad = [json!(["x:AccountPassword/set", {"notUpdated": {"singleton": {"type": "invalidProperties", "description": "Current password is wrong"}}}, "0"])];
        assert_eq!(check_singleton_set(&bad, "x:AccountPassword/set", "Failed").unwrap_err(), "Current password is wrong");
        let typed = [json!(["x:AccountPassword/set", {"notUpdated": {"singleton": {"type": "forbidden"}}}, "0"])];
        assert_eq!(check_singleton_set(&typed, "x:AccountPassword/set", "Failed").unwrap_err(), "forbidden");
        assert!(check_singleton_set(&[json!(["x:AccountPassword/set", {"updated": {"singleton": null}}, "0"])], "x:AccountPassword/set", "F").is_ok());
        assert!(check_singleton_set(&[json!(["error", {"type": "forbidden"}, "0"])], "x:AccountPassword/set", "F").is_err());
    }

    #[test]
    fn created_secret_is_read_and_failures_are_errors() {
        let ok = [json!(["x:AppPassword/set", {"created": {"new": {"id": "p9", "secret": "abc-def"}}}, "0"])];
        assert_eq!(parse_created_credential(&ok, Kind::AppPassword).unwrap(), ("p9".to_string(), "abc-def".to_string()));
        let nosecret = [json!(["x:ApiKey/set", {"created": {"new": {"id": "k9"}}}, "0"])];
        assert!(parse_created_credential(&nosecret, Kind::ApiKey).is_err());
        let refused = [json!(["x:ApiKey/set", {"notCreated": {"new": {"type": "forbidden", "description": "Not allowed"}}}, "0"])];
        assert_eq!(parse_created_credential(&refused, Kind::ApiKey).unwrap_err(), "Not allowed");
        assert_eq!(check_created_public_key(&[json!(["x:PublicKey/set", {"created": {"new1": {"id": "k1"}}}, "0"])]).unwrap(), "k1");
        assert!(check_created_public_key(&[json!(["x:PublicKey/set", {"notCreated": {"new1": {"type": "invalidProperties"}}}, "0"])]).is_err());
        assert!(check_destroyed(&[json!(["x:ApiKey/set", {"destroyed": ["k1"]}, "0"])], "x:ApiKey/set", "k1").is_ok());
        assert!(check_destroyed(&[json!(["x:ApiKey/set", {"notDestroyed": {"k1": {"type": "notFound"}}}, "0"])], "x:ApiKey/set", "k1").is_err());
    }

    #[test]
    fn form_input() {
        assert_eq!(parse_ip_list("10.0.0.5, 192.168.1.0/24  ::1\n"), vec!["10.0.0.5", "192.168.1.0/24", "::1"]);
        assert!(parse_ip_list("  ,, ").is_empty());
        assert_eq!(expiry_from_date("2027-01-31").unwrap().as_deref(), Some("2027-01-31T00:00:00Z"));
        assert_eq!(expiry_from_date(" ").unwrap(), None);
        assert!(expiry_from_date("31/01/2027").is_err());
        assert!(check_new_password("short", "short").is_err());
        assert!(check_new_password("long-enough", "different1").is_err());
        assert!(check_new_password("long-enough", "long-enough").is_ok());
    }

    #[test]
    fn url_components_keep_only_unreserved_bytes() {
        let value = "a-Z_0.~ !*'()/+%?ş";
        let encoded = "a-Z_0.~%20%21%2A%27%28%29%2F%2B%25%3F%C5%9F";
        assert_eq!(pct(value), encoded);
        assert_eq!(crate::jmap::pct(value), encoded);
        assert!(crate::mail_apps::config_url("https://example.test", value).ends_with(encoded));
    }

    #[test]
    fn rfc_6238_codes() {
        let secret = b"12345678901234567890";
        assert_eq!(totp_code(secret, 59), "287082");
        assert_eq!(totp_code(secret, 1111111109), "081804");
        assert_eq!(totp_code(secret, 1234567890), "005924");
        assert!(totp_valid(secret, "287082", 59 + 30));
        assert!(totp_valid(secret, " 287082 ", 59 - 30 + 29));
        assert!(!totp_valid(secret, "287082", 59 + 120));
        assert!(!totp_valid(secret, "", 59));
    }

    #[test]
    fn base32_and_link() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "MY");
        assert_eq!(base32(b"fooba"), "MZXW6YTB");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        let uri = Totp::uri(b"foobar", "ann@example.test", "mdmail");
        assert_eq!(uri, "otpauth://totp/mdmail:ann%40example.test?issuer=mdmail&secret=MZXW6YTBOI&algorithm=SHA1&digits=6&period=30");
        let t = Totp::generate("ann@example.test", TOTP_ISSUER).unwrap();
        assert_eq!(t.secret.len(), 20);
        assert!(t.uri.contains(&format!("secret={}", base32(&t.secret))));
        assert_eq!(t.grouped().replace(' ', ""), base32(&t.secret));
        assert!(t.grouped().split(' ').all(|g| g.len() <= 4));
    }

    #[test]
    fn session_follows_a_password_change_only_when_it_used_that_password() {
        assert_eq!(classify_session("old-pass", "old-pass", false), Followup::Switch);
        // two-step sign-in is on: the new password has no code to go with it
        assert_eq!(classify_session("old-pass", "old-pass", true), Followup::EndSession);
        assert_eq!(classify_session("old-pass$123456", "old-pass", true), Followup::EndSession);
        assert_eq!(classify_session("old-pass$123456", "old-pass", false), Followup::EndSession);
        // an app password session keeps its own secret
        assert_eq!(classify_session("app-secret", "old-pass", false), Followup::Keep);
        assert_eq!(classify_session("old-passX", "old-pass", false), Followup::Keep);
    }

    #[test]
    fn a_panicking_job_does_not_leave_the_page_busy() {
        let k: Shared = Default::default();
        { let mut g = k.lock().unwrap_or_else(|e| e.into_inner()); g.sec.busy = true; g.sec.epoch = 3; }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let _b = BusyGuard { cache: &k, epoch: 3 }; panic!("job failed"); }));
        assert!(r.is_err());
        assert!(!k.lock().unwrap_or_else(|e| e.into_inner()).sec.busy);
        // a job of an earlier page session leaves the new page's flag alone
        { let mut g = k.lock().unwrap_or_else(|e| e.into_inner()); g.sec.busy = true; g.sec.epoch = 4; }
        drop(BusyGuard { cache: &k, epoch: 3 });
        assert!(k.lock().unwrap_or_else(|e| e.into_inner()).sec.busy);
    }

    #[test]
    fn ending_the_session_signs_the_app_out_with_the_message() {
        let seen: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>> = Default::default();
        let s2 = seen.clone();
        set_sign_out_hook(Box::new(move |k, m| s2.lock().unwrap_or_else(|e| e.into_inner()).push((k, m))));
        assert!(sign_out("ann-key", "Password changed. Sign in again with your new password."));
        assert_eq!(seen.lock().unwrap_or_else(|e| e.into_inner()).as_slice(), [("ann-key".to_string(), "Password changed. Sign in again with your new password.".to_string())]);
    }

    #[test]
    fn a_form_password_is_only_stored_when_remembered_and_reusable() {
        let base = "https://mail.example.test";
        let user = "ann@example.test";
        assert_eq!(form_sign_in_entry(base, user, "pw", true),
            FormEntry::Remember(json!({"kind": "password", "server": base, "user": user, "pass": "pw"})));
        assert_eq!(form_sign_in_entry(base, user, "pw", false), FormEntry::Nothing);
        for p in ["pw$123456", "pw$1234567", "pw$12345678"] {
            assert_eq!(form_sign_in_entry(base, user, p, true), FormEntry::Nothing);
        }
    }

    #[test]
    fn a_code_after_the_password_is_recognised() {
        for p in ["pw$123456", "a$b$12345678", "$1234567"] { assert!(ends_with_code(p), "{p}"); }
        for p in ["pw", "pw$12345", "pw$123456789", "pw$12a456", "pw$", "pw123456", "pw$123456 "] { assert!(!ends_with_code(p), "{p}"); }
    }

    #[test]
    fn the_sign_out_applies_only_to_the_account_still_in_use() {
        assert!(sign_out_applies(Some("ann-key"), Some("ann-key")));
        // switched to another account meanwhile: that one is not signed out
        assert!(!sign_out_applies(Some("bob-key"), Some("ann-key")));
        // already signed out, or no account named
        assert!(!sign_out_applies(None, Some("ann-key")));
        assert!(!sign_out_applies(Some(""), Some("")));
        // the user's own Sign out always applies
        assert!(sign_out_applies(Some("bob-key"), None));
        assert!(sign_out_applies(None, None));
    }

    #[test]
    fn the_reason_follows_the_sign_out_line() {
        assert_eq!(append_status("Signed out.", "Sign in again."), "Signed out. Sign in again.");
        assert_eq!(append_status("", "Sign in again."), "Sign in again.");
        assert!(append_status("Signed out here, but your saved sign-in could not be removed.", "Sign in again.").starts_with("Signed out here"));
    }

    #[test]
    fn issuer_is_the_servers_name_like_bulwark() {
        assert_eq!(TOTP_ISSUER, "Stalwart");
        assert!(key_not_deleted("forbidden").starts_with("Encryption was turned off, but the key was not deleted: forbidden"));
    }

    #[test]
    fn a_reset_page_belongs_to_nobody() {
        let mut st = page();
        st.owner = "acct-a".into();
        st.shown = Some(Shown { label: "Phone".into(), secret: "s3cret".into(), kind: Kind::AppPassword });
        st.busy = true;
        let epoch = st.epoch;
        assert!(owns(&st, epoch, "acct-a", "acct-a"));
        assert!(!owns(&st, epoch, "acct-a", "acct-b"), "the client is another account's");
        st.reset();
        assert!(st.shown.is_none() && !st.busy && st.owner.is_empty() && st.cap.is_none() && st.totp.is_none());
        assert_eq!(st.epoch, epoch + 1);
        assert!(!owns(&st, epoch, "acct-a", "acct-a"), "a job of the old page may not write into the new one");
        assert!(rows(&st).is_none());
    }

    #[test]
    fn one_server_job_at_a_time() {
        let mut st = page();
        edit(&mut st, "app.desc", &json!("Phone"));
        // one press creates (M17: no second, timed press, as a folder's Create)
        assert_eq!(rows(&st).unwrap().iter().find(|x| x.key == "server.sec.app.create").map(|x| x.text.as_str()), None);
        st.app_form.open = true;
        assert_eq!(rows(&st).unwrap().iter().find(|x| x.key == "server.sec.app.create").unwrap().text.as_str(), "Create");
        assert!(button(&mut st, "app.create").is_some());
        assert!(st.busy);
        // a double click: the second press only says to wait
        assert!(button(&mut st, "app.create").is_some());
        assert_eq!(st.status, "Wait for the previous action to finish.");
        assert!(st.shown.is_none());
    }

    #[test]
    fn confirming_press_is_refused_inside_a_double_click() {
        let mut st = page();
        let t0 = std::time::Instant::now();
        let key = "revoke.app:p1";
        assert!(button_at(&mut st, key, t0, false).is_some());
        assert_eq!(st.confirm, "server.sec.revoke.app:p1");
        // 100 ms later: still waiting, nothing started
        assert!(button_at(&mut st, key, t0 + std::time::Duration::from_millis(100), false).is_some());
        assert!(!st.busy);
        assert_eq!(st.confirm, "server.sec.revoke.app:p1");
        // a real second click starts the job
        assert!(button_at(&mut st, key, t0 + std::time::Duration::from_millis(600), false).is_some());
        assert!(st.busy && st.confirm.is_empty());
    }

    #[test]
    fn encryption_offers_only_what_the_server_accepts() {
        let mut st = page();
        st.enc_pick = Some("k1".into());
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.enc.enable"));
        assert!(!r.iter().any(|x| x.key == "server.sec.enc.algo"), "Stalwart v1.2.4 chooses the algorithm itself");
        // asked for Enabled; only a server that refuses that type is asked for AES-256, and any
        // other refusal is an error with no second try
        let refusal = |t: &str, d: &str| Some(json!({"type": t, "description": d}));
        for (refuse_enabled, ok, want) in [
            (None, true, vec!["Enabled"]),
            (refusal("invalidProperties", "invalid '@type'"), true, vec!["Enabled", "Aes256"]),
            (refusal("invalidProperties", "invalid 'encryptionAtRest'"), false, vec!["Enabled"]),
            (refusal("forbidden", "invalid '@type'"), false, vec!["Enabled"]),
        ] {
            let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = sent.clone();
            let mut c = Client::fake("https://mail.example.test", "test", &[], move |calls| {
                let call = &calls[0];
                let kind = call[1]["update"]["singleton"]["encryptionAtRest"]["@type"].as_str().unwrap().to_string();
                let refused = refuse_enabled.clone().filter(|_| kind == "Enabled");
                seen.lock().unwrap().push(kind);
                let answer = match refused {
                    Some(e) => json!({"notUpdated": {"singleton": e}}),
                    None => json!({"updated": {"singleton": null}}),
                };
                Ok(vec![json!([call[0], answer, call[2]])])
            });
            c.session["accounts"]["test"]["accountCapabilities"]["urn:stalwart:jmap"] = json!({});
            assert_eq!(enable_encryption(&c, "k1", false, false).is_ok(), ok, "{want:?}");
            assert_eq!(*sent.lock().unwrap(), want);
        }
    }

    #[test]
    fn turning_encryption_on_is_asked_by_the_careful_question() {
        let mut st = page();
        st.enc_pick = Some("k1".into());
        // the row opens the question (an ellipsis); the question warns, Cancel first
        let r = rows(&st).unwrap();
        assert_eq!(r.iter().find(|x| x.key == "server.sec.enc.enable").unwrap().text.as_str(), "Turn on\u{2026}");
        let (title, body, action) = confirm_prompt(&st, "enc.enable").unwrap();
        assert_eq!((title, action), ("Turn on encryption at rest?", "Turn on"));
        assert!(body.contains("private key") && body.contains("cannot decrypt message content"));
        assert!(!body.contains("again"), "no second press is asked for");
        assert!(confirm_prompt(&st, "enc.disable").is_none(), "off already: nothing to turn off");
        // a direct press still never starts it alone; the question's answer does, once
        assert!(button(&mut st, "enc.enable").is_some());
        assert!(!st.busy);
        assert!(confirmed_button(&mut st, "enc.enable").is_some());
        assert!(st.busy);
    }

    fn page() -> State {
        State { cap: Some("urn:stalwart:jmap"), password_session: true, api_keys_available: true, crypto_available: true, ..Default::default() }
    }

    /// Review L1 and N7: a key picked for encryption and then deleted is no longer the pick; and
    /// the dialog's answer runs the delete at once, by its own flag (it used to backdate the
    /// press with `Instant::checked_sub`, which fails soon after the computer starts).
    #[test]
    fn a_deleted_public_key_is_no_longer_the_encryption_pick() {
        let mut c = Client::fake("https://mail.example.test", "test", &[], |calls| {
            Ok(calls.as_array().unwrap().iter().map(|call| json!([call[0], {"destroyed": [call[1]["destroy"][0]]}, call[2]])).collect())
        });
        c.session["accounts"]["test"]["accountCapabilities"]["urn:stalwart:jmap"] = json!({});
        let mut st = page();
        st.owner = c.state_key();
        st.public_keys = vec![PublicKey { id: "k1".into(), description: "Laptop".into(), expires_at: None, emails: vec![] }];
        st.enc_pick = Some("k1".into());
        let r = rows(&st).unwrap();
        assert_eq!(r.iter().find(|x| x.key == "server.sec.pk.remove:k1").map(|x| x.text.as_str()), Some("Delete key\u{2026}"));
        assert!(button(&mut st, "pk.remove:k1").is_some() && !st.busy, "a press alone deletes nothing");
        let job = confirmed_button(&mut st, "pk.remove:k1").expect("the dialog's answer deletes at once");
        assert!(st.busy);
        let shared: Shared = std::sync::Arc::new(std::sync::Mutex::new(crate::server_settings::Cache::default()));
        shared.lock().unwrap().sec = st;
        job(&c, &shared).expect("deleted");
        let k = shared.lock().unwrap();
        assert_eq!(k.sec.enc_pick, None, "the deleted key is not the pick");
        assert_eq!(k.sec.status, "Public key deleted.");
        assert!(!include_str!("security.rs").split("fn confirmed_button").nth(1).unwrap().split("\n}").next().unwrap().contains("checked_sub"));
    }

    /// Review: a public key deleted elsewhere is not left as the pick after a fresh read (its
    /// Turn on… named a key the server no longer has).
    #[test]
    fn a_public_key_gone_from_a_fresh_read_is_no_longer_the_pick() {
        let mut st = page();
        st.crypto_available = true;
        st.public_keys = vec![PublicKey { id: "k2".into(), description: "Desk".into(), expires_at: None, emails: vec![] }];
        st.enc_pick = Some("k2".into());
        drop_gone_pick(&mut st);
        assert_eq!(st.enc_pick.as_deref(), Some("k2"), "still there: kept");
        st.public_keys.clear();
        drop_gone_pick(&mut st);
        assert_eq!(st.enc_pick, None, "gone: its form closes");
        assert!(!rows(&st).unwrap().iter().any(|r| r.key == "server.sec.enc.enable"));
        st.public_keys = vec![PublicKey { id: "k2".into(), description: "Desk".into(), expires_at: None, emails: vec![] }];
        st.enc_pick = Some("k2".into());
        st.crypto_available = false;
        drop_gone_pick(&mut st);
        assert_eq!(st.enc_pick, None, "the section hidden: no pick");
        let load = include_str!("security.rs").split("fn load_page(").nth(1).unwrap().split("\n}").next().unwrap();
        assert!(load.contains("drop_gone_pick(&mut g.sec)"), "a fresh read checks the pick");
    }

    #[test]
    fn the_setup_shows_a_qr_code_of_the_link_besides_the_secret() {
        let mut st = page();
        st.totp = Some(Totp::generate("ann@example.test", TOTP_ISSUER).unwrap());
        let uri = st.totp.as_ref().unwrap().uri.clone();
        let r = rows(&st).unwrap();
        let qr = r.iter().find(|x| x.key == QR_KEY).expect("the QR row");
        assert_eq!((qr.kind.as_str(), qr.text.as_str()), ("details", uri.as_str()));
        assert!(r.iter().any(|x| x.key == "server.sec.totp.secret"), "the secret stays for typing in");
        // the secret and the link are read-only text (no editor whose edits are thrown away)
        for key in [TOTP_SECRET_KEY, TOTP_URI_KEY] {
            assert_eq!(r.iter().find(|x| x.key == key).map(|x| x.kind.as_str()), Some("details"), "{key}");
        }
        assert_eq!(r.iter().find(|x| x.key == TOTP_URI_KEY).unwrap().text, uri);
        // the modules are a square, with the three finder squares in the corners
        let (n, m) = qr_modules(&uri).unwrap();
        assert_eq!(m.len(), n * n);
        assert!(n >= 21 && (n - 21) % 4 == 0);
        for (x, y) in [(0, 0), (n - 7, 0), (0, n - 7)] {
            assert!(m[y * n + x] && m[(y + 6) * n + x + 6] && !m[(y + 1) * n + x + 1] && m[(y + 3) * n + x + 3]);
        }
        assert!(qr_modules(&"x".repeat(8000)).is_none());
        st.totp = None;
        assert!(!rows(&st).unwrap().iter().any(|x| x.key == QR_KEY));
    }

    #[test]
    fn the_mail_apps_line_stops_reading_whatever_happens_to_the_rest_of_the_load() {
        let cache: Shared = Default::default();
        let epoch = cache.lock().unwrap().sec.epoch;
        assert!(!cache.lock().unwrap().sec.mail_apps_read);
        store_mail_apps(&cache, epoch, None);
        assert!(cache.lock().unwrap().sec.mail_apps_read);
        // a load that began before a reset does not write into the new page
        cache.lock().unwrap().sec.reset();
        store_mail_apps(&cache, epoch, None);
        assert!(!cache.lock().unwrap().sec.mail_apps_read);
    }

    #[test]
    fn the_mail_apps_panel_sits_before_app_passwords_and_copies_by_number() {
        let mut st = page();
        st.account = "ann@example.test".into();
        let at = |r: &[SettingRow], key: &str| r.iter().position(|x| x.key == key || x.label == key).unwrap();
        st.mail_apps_read = true;
        let r = rows(&st).unwrap();
        assert!(at(&r, "Use your mail in other apps") < at(&r, "App passwords"));
        assert!(r.iter().any(|x| x.label.contains("didn't share")), "no document: the line says so");
        st.mail_apps = crate::mail_apps::parse("<clientConfig><emailProvider><incomingServer type=\"imap\"><hostname>mail.example.test</hostname><port>993</port><socketType>SSL</socketType></incomingServer></emailProvider></clientConfig>", "ann@example.test");
        st.mail_apps_read = true;
        let r = rows(&st).unwrap();
        let imap = r.iter().find(|x| x.key == "server.sec.mailapp.copy:1").expect("the IMAP copy button");
        assert_eq!((imap.label.as_str(), imap.desc.as_str()), ("Incoming mail (IMAP): mail.example.test", "Port 993, SSL/TLS"));
        assert!(button(&mut st, "mailapp.copy:1").is_some());
        assert!(button(&mut st, "mailapp.copy:9").is_none());
    }

    #[test]
    fn page_rows_follow_the_state() {
        let mut st = page();
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.pw.open"));
        assert!(!r.iter().any(|x| x.key == "server.sec.pw.change"));
        assert!(r.iter().any(|x| x.key == "server.sec.app.new"));
        assert!(!r.iter().any(|x| x.key == "server.sec.app.create"));
        disclosure(&mut st, "pw.open");
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.pw.change"));
        assert!(!r.iter().any(|x| x.key == "server.sec.pw.otp"), "no code field while two-step sign-in is off");
        assert!(r.iter().any(|x| x.key == "server.sec.totp.start"));
        st.otp_enabled = true;
        disclosure(&mut st, "totp.manage");
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.pw.otp") && r.iter().any(|x| x.key == "server.sec.totp.disable"));
        // an SSO session has no password and no second step
        st.password_session = false;
        disclosure(&mut st, "app.new");
        let r = rows(&st).unwrap();
        assert!(!r.iter().any(|x| x.key.starts_with("server.sec.pw.") || x.key.starts_with("server.sec.totp.")));
        assert!(r.iter().any(|x| x.key == "server.sec.app.create"));
        // API keys and encryption at rest follow the server's answer
        st.api_keys_available = true; st.crypto_available = true;
        disclosure(&mut st, "key.new");
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.key.create") && r.iter().any(|x| x.key == "server.sec.pk.add"));
        st.api_keys_available = false; st.crypto_available = false;
        let r = rows(&st).unwrap();
        assert!(!r.iter().any(|x| x.key == "server.sec.key.create" || x.key == "server.sec.pk.add"));
    }

    #[test]
    fn credential_options_keep_the_draft_until_cancel() {
        let mut st = page();
        assert!(disclosure(&mut st, "app.new"));
        assert!(disclosure(&mut st, "app.more"));
        edit(&mut st, "app.desc", &json!("Mail app"));
        edit(&mut st, "app.expires", &json!("2027-02-01"));
        assert!(rows(&st).unwrap().iter().any(|row| row.key == "server.sec.app.expires" && row.text == "2027-02-01"));
        assert!(disclosure(&mut st, "app.more"));
        assert!(!rows(&st).unwrap().iter().any(|row| row.key == "server.sec.app.expires"));
        assert_eq!(st.app_expires, "2027-02-01");
        assert!(disclosure(&mut st, "app.cancel"));
        assert!(disclosure(&mut st, "app.new"));
        assert!(st.app_desc.is_empty() && st.app_expires.is_empty() && !st.app_form.more);
    }

    #[test]
    fn own_client_draft_survives_reload_and_is_reported_until_discarded() {
        let mut client = Client::fake("http://127.0.0.1:1", "a", &[], |_| unreachable!());
        client.bind_login(client.login_descriptor(&client.base, &client.username).new(), false);
        let cache = Shared::default();
        let read = read_own_client_with(&client, &cache, |_| Ok(Some(crate::oauth::OwnClient {
            id: "stored".into(), secret: None,
        }))).unwrap();
        read(&client, &cache).unwrap();
        crate::server_settings::edit("server.sec.client.id", &json!("half typed"), &cache);
        assert!(read_own_client_with(&client, &cache, |_| panic!("must keep the draft")).is_none());
        let r = rows(&cache.lock().unwrap().sec).unwrap();
        assert_eq!(r.iter().find(|r| r.key == "server.sec.client.id").unwrap().text, "half typed");
        assert_eq!(crate::server_settings::unsaved_forms(&cache)[0].save, "server.sec.client.save");
        crate::server_settings::discard_unsaved(&cache);
        assert!(!crate::server_settings::unsaved(&cache));
        assert_eq!(cache.lock().unwrap().sec.client_id, "stored");
        assert!(read_own_client_with(&client, &cache, |_| Ok(None)).is_some());
    }

    #[test]
    fn creation_permission_errors_point_to_the_own_client_setting() {
        for kind in [Kind::AppPassword, Kind::ApiKey] {
            let description = "You are not authorized to grant permissions: interactAi, sysArchivedItemQuery";
            for responses in [
                vec![json!([kind.set_method(), {"notCreated": {"new": {"type": "forbidden", "description": description}}}, "0"])],
                vec![json!(["error", {"type": "forbidden", "description": description}, "0"])],
            ] {
                let error = parse_created_credential(&responses, kind).unwrap_err();
                assert!(error.contains("Password & sign-in") && error.contains("Your own sign-in client"));
                assert!(!error.contains("interactAi"));
            }
        }
        assert_eq!(credential_creation_error("Other server refusal.".into()), "Other server refusal.");
    }

    #[test]
    fn revoking_is_asked_by_the_shared_dialog_and_shows_the_secret_once() {
        let mut st = page();
        st.app_passwords = vec![Credential { id: "p1".into(), description: "Phone".into(), created_at: None, expires_at: None, allowed_ips: vec![] }];
        let key = "revoke.app:p1";
        // the row keeps its name and its Delete: no inline question, no Keep button
        let r = rows(&st).unwrap();
        let row = r.iter().find(|x| x.key == "server.sec.revoke.app:p1").unwrap();
        assert_eq!((row.label.as_str(), row.text.as_str()), ("Phone", "Delete\u{2026}"), "its dialog asks first (the ellipsis)");
        assert!(!r.iter().any(|x| x.key == "server.sec.revoke.keep"));
        // the dialog names it; its Delete deletes at once (no second press)
        assert_eq!(delete_prompt(&st, key), Some(("app password", "Phone".to_string(), "Apps using this app password will lose access.")));
        assert_eq!(delete_prompt(&st, "revoke.app:gone"), None);
        assert!(confirmed_button(&mut st, key).is_some());
        assert!(st.busy && st.confirm.is_empty(), "the job started on the dialog's Delete");
        st.busy = false;
        st.shown = Some(Shown { label: "Phone".into(), secret: "s3cret".into(), kind: Kind::AppPassword });
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.shown" && x.text.as_str() == "s3cret"));
        button(&mut st, "secret.done");
        assert!(rows(&st).unwrap().iter().all(|x| x.text.as_str() != "s3cret"));
    }

    #[test]
    fn password_form_is_checked_before_anything_is_sent() {
        let mut st = page();
        let refused = button(&mut st, "pw.change").unwrap();
        let c = Client::fake("https://mail.example.test", "test", &[], |_| panic!("refusal sent a request"));
        assert_eq!(refused(&c, &Shared::default()), Err("Enter your current password.".into()));
        assert_eq!(st.status, "Enter your current password.");
        st.pw_cur = "old".into(); st.pw_new = "short".into(); st.pw_confirm = "short".into();
        button(&mut st, "pw.change");
        assert_eq!(st.status, "Password must be at least 8 characters");
        st.pw_new = "long-enough".into(); st.pw_confirm = "long-enough".into(); st.otp_enabled = true;
        button(&mut st, "pw.change");
        assert_eq!(st.status, "Enter a verification code.");
        st.pw_otp = "123456".into();
        st.status.clear();
        assert!(button(&mut st, "pw.change").is_some());
        assert!(st.status.is_empty());
        st.forget_secrets();
        assert!(st.pw_cur.is_empty() && st.pw_new.is_empty() && st.pw_otp.is_empty());
    }

    #[test]
    fn totp_setup_checks_the_code_locally() {
        let mut st = page();
        button(&mut st, "totp.start");
        assert!(st.totp.is_some());
        st.totp_pw = "pw".into(); st.totp_code = "000000".into();
        // a code that is not the current one never reaches the server (1 in a million: retry once)
        let secret = st.totp.as_ref().unwrap().secret.clone();
        if totp_valid(&secret, "000000", now_unix()) { st.totp_code = "000001".into(); }
        let _ = button(&mut st, "totp.confirm");
        assert!(st.status.starts_with("Invalid verification code"));
        st.totp_code = totp_code(&secret, now_unix());
        assert!(button(&mut st, "totp.confirm").is_some());
        assert!(st.status.is_empty());
        button(&mut st, "totp.cancel");
        assert!(st.totp.is_none() && st.totp_pw.is_empty());
    }

    #[test]
    fn credential_form_is_checked() {
        let mut st = page();
        button(&mut st, "app.create");
        assert_eq!(st.status, "Give the app password a name.");
        edit(&mut st, "app.desc", &json!("Phone"));
        edit(&mut st, "app.expires", &json!("soon"));
        button(&mut st, "app.create");
        assert_eq!(st.status, "Write the expiry date as YYYY-MM-DD.");
        edit(&mut st, "app.expires", &json!("2027-02-03"));
        assert!(button(&mut st, "app.create").is_some());
        assert!(st.status.is_empty());
    }

    /// The reader's S/MIME key (encryption at rest) section: its status, the import form and the
    /// confirmed removal. The key is in the process keystore (`crate::smime`), so the test starts
    /// from a clean slate and skips itself when an env override is in force (it would win over the
    /// in-memory store under cfg(test)).
    #[test]
    fn smime_key_section_lists_imports_and_removes_the_key() {
        let _store = crate::smime::test_store_lock();
        crate::smime::clear_key();
        let env = std::env::var_os(crate::smime::CERT_ENV).is_some() || std::env::var_os(crate::smime::KEY_ENV).is_some();
        if env { return; }
        let mut st = page();
        // no key: the section, its "not imported" status and the Import button; no Remove
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.kind == "section" && x.label == "S/MIME key"));
        assert_eq!(r.iter().find(|x| x.key == "server.sec.smime.status").map(|x| x.text.as_str()), Some("Not imported"));
        assert!(r.iter().any(|x| x.key == "server.sec.smime.new"));
        assert!(!r.iter().any(|x| x.key == "server.sec.smime.remove"), "no Remove without a key");
        assert!(confirm_prompt(&st, "smime.remove").is_none(), "no question without a key");
        // the import form opens, shows the two file rows and its Import/Cancel, and closes cleanly
        assert!(disclosure(&mut st, "smime.new"));
        st.smime_cert = "/tmp/cert.pem".into(); st.smime_key = "/tmp/key.pem".into();
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.smime.cert"));
        assert!(r.iter().any(|x| x.key == "server.sec.smime.key"));
        assert!(r.iter().any(|x| x.key == "server.sec.smime.import"));
        assert!(r.iter().any(|x| x.key == "server.sec.smime.cancel"));
        assert!(disclosure(&mut st, "smime.cancel"));
        assert!(!st.smime_form && st.smime_cert.is_empty() && st.smime_key.is_empty());
        // import the fixture key: the status shows it, Remove is offered and confirms
        crate::smime::import_pem(
            include_bytes!("../tests/fixtures/smime/cert.pem"),
            include_bytes!("../tests/fixtures/smime/key.pem"),
            None,
        ).unwrap();
        assert!(crate::smime::stored());
        let r = rows(&st).unwrap();
        assert!(r.iter().any(|x| x.key == "server.sec.smime.remove"));
        assert!(r.iter().find(|x| x.key == "server.sec.smime.status").map(|x| x.text.as_str()).unwrap_or("").contains("expires"));
        let (_, _, action) = confirm_prompt(&st, "smime.remove").expect("the question");
        assert_eq!(action, "Remove");
        // the dialog's answer runs the removal at once, with no server request
        let c = Client::fake("https://mail.example.test", "test", &[], |_| unreachable!("removal makes no request"));
        st.owner = c.state_key();
        let job = confirmed_button(&mut st, "smime.remove").expect("the job");
        assert!(st.busy);
        let shared: Shared = std::sync::Arc::new(std::sync::Mutex::new(crate::server_settings::Cache::default()));
        shared.lock().unwrap().sec = st;
        job(&c, &shared).expect("removed");
        assert!(!crate::smime::stored(), "clear_key ran");
        assert!(crate::smime::info().is_none());
    }
}
