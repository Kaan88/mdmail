//! The account session and the work that used to sit in the window's callbacks, without a window:
//! signing in (form and single sign-on), restoring a remembered session, signing out, the push
//! stream, new-mail notifications, and the settings page rows.
//!
//! Each operation returns what a view needs to show (a status line, rows, a client); the new UI
//! (docs/UI-TOOLKIT-EVAL.md, U2-U4) calls these and draws the result. The session generation
//! (`SESSION_GEN`) makes work started for one session drop its result once another sign-in or a
//! sign-out has happened.
use crate::{admin, ai, bodycache, folders, gsearch, jmap, livesync, mail, notices, notify, oauth, reminders, restore, secrets, security, server_settings, settings, settings_sync, trustbook, unified, Shared};
use jmap::auth_rejected;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static SESSION_GEN: AtomicU64 = AtomicU64::new(0);
static ATTEMPT_GATE: Mutex<()> = Mutex::new(());
// Low bit seals an attempt's credential commit. Cancel remains lock-free while the worker
// waits for the vault, and loses only once the worker has permission to write.
static ATTEMPT_GEN: AtomicU64 = AtomicU64::new(0);

/// The generation the session work about to start belongs to.
pub fn session_gen() -> u64 { SESSION_GEN.load(Ordering::SeqCst) }

/// No sign-in or sign-out happened since `gen` was taken.
pub fn is_current(gen: u64) -> bool { session_gen() == gen }
pub fn attempt_generation() -> u64 { ATTEMPT_GEN.load(Ordering::SeqCst) >> 1 }
pub fn is_attempt(gen: u64) -> bool { attempt_generation() == gen }

fn seal_attempt(state: &AtomicU64, gen: u64) -> bool {
    state.compare_exchange(gen << 1, (gen << 1) | 1, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

fn cancel_attempt(state: &AtomicU64) -> bool {
    state.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| (v & 1 == 0).then_some(v.wrapping_add(2))).is_ok()
}

#[test]
fn cancellation_between_network_and_vault_commit_prevents_the_commit() {
    let state = AtomicU64::new(4); // attempt 2, waiting for the vault
    assert!(cancel_attempt(&state));
    assert!(!seal_attempt(&state, 2));
    assert!(seal_attempt(&state, 3));
    assert!(!cancel_attempt(&state));
    assert_eq!(state.load(Ordering::SeqCst) >> 1, 3);
}

/// Set while the account security page ends a session: the sign-out then keeps the saved sign-in
/// (an app password still works), and the form is shown.
pub static KEEP_SAVED_SIGN_IN: AtomicBool = AtomicBool::new(false);

/// Set while the account security page ends a session: the `state_key` of that account. The
/// sign-out applies only while it is the session in use (checked and taken under the session's
/// lock), and clears this when it does.
pub static SIGN_OUT_ONLY: Mutex<Option<String>> = Mutex::new(None);

/// The stored session a start-up restore could not use for lack of a network: "Try again" runs it again.
static RESTORE_PENDING: Mutex<Option<Value>> = Mutex::new(None);

/// An avatar uses the initials of the first two words, or two letters of a single name.
pub fn initials(s: &str) -> String {
    let mut words = s.split_whitespace().filter_map(|word| word.chars().find(|c| c.is_alphanumeric()));
    if let (Some(first), Some(second)) = (words.next(), words.next()) {
        return [first, second].into_iter().flat_map(char::to_uppercase).collect();
    }
    let letters: String = s.chars().filter(|c| c.is_alphanumeric()).take(2).collect();
    if letters.is_empty() { "?".into() } else { letters.to_uppercase() }
}

// ---------------- sign-in ----------------

/// A sign-in from the form (blocking: run it off the UI thread). Returns the connection and what
/// to remember of it; a saved sign-in whose password was cleared gets back one that worked on its own.
pub fn sign_in_form(server: &str, user: &str, pass: &str, remember: bool) -> Result<(jmap::Client, security::FormEntry), String> {
    restore::check_login(server, user)?;
    let client = jmap::Client::connect(server, user, pass)?;
    let entry = security::form_sign_in_entry(server, user, pass, remember);
    Ok((client, entry))
}

/// Single sign-on in the browser (blocking). `client_id` empty: mdmail's own.
pub fn sign_in_sso(server: &str, user: &str, client_id: &str, remember: bool, gen: u64, update: &dyn Fn(oauth::BrowserUpdate<'_>)) -> Result<(jmap::Client, security::FormEntry), String> {
    if user.is_empty() { restore::check_server(server)?; } else { restore::check_login(server, user)?; }
    let client = if client_id.trim().is_empty() { "mdmail" } else { client_id.trim() };
    let base = jmap::normalize_base(server);
    let own = oauth::own_client(server, user)?;
    let tokens = oauth::sign_in(&base, user, client, own.as_ref(), gen, update)?;
    finish_oauth_sign_in(server, &base, tokens, remember)
}

fn check_sign_in(gen: u64) -> Result<(), String> {
    if is_attempt(gen) { Ok(()) } else { Err("Sign-in cancelled.".into()) }
}

pub fn prepare_password_code(server: &str, user: &str, gen: u64) -> Result<oauth::PreparedPasswordCode, String> {
    check_sign_in(gen)?;
    let base = jmap::normalize_base(server);
    oauth::check_password_code_transport(&base)?;
    restore::check_login(server, user)?;
    let own = oauth::own_client(server, user)?;
    oauth::prepare_password_code(&base, user, own, &|| check_sign_in(gen))
}

pub fn sign_in_password_code(prepared: &oauth::PreparedPasswordCode, password: zeroize::Zeroizing<String>, code: zeroize::Zeroizing<String>, remember: bool, gen: u64) -> Result<(jmap::Client, security::FormEntry), String> {
    let tokens = oauth::sign_in_password_code(prepared, password, code, &|| check_sign_in(gen))?;
    check_sign_in(gen)?;
    finish_oauth_sign_in(&prepared.base, &prepared.base, tokens, remember)
}

fn finish_oauth_sign_in(server: &str, base: &str, tokens: oauth::Tokens, remember: bool) -> Result<(jmap::Client, security::FormEntry), String> {
    let client = jmap::Client::connect_oauth(base, tokens)?;
    let resolved_user = &client.username;
    restore::check_login(server, resolved_user)?;
    let entry = if remember { security::FormEntry::Remember(json!({"kind": "oauth"})) } else { security::FormEntry::Nothing };
    Ok((client, entry))
}

pub struct Session {
    pub client: Arc<jmap::Client>,
    pub login: oauth::LoginId,
    pub host: String,
    pub notice: Option<String>,
}

/// Seal credential writes and publication of the session against replacement or cancellation.
pub fn begin_session(c: jmap::Client, server: &str, user: &str,
                     entry: security::FormEntry, restored: Option<&Value>, gen: u64) -> Result<Session, String> {
    begin_session_for(c, server, user, entry, restored, gen, None)
}

pub fn begin_session_for(mut c: jmap::Client, server: &str, user: &str,
                         entry: security::FormEntry, restored: Option<&Value>, gen: u64,
                         repair: Option<&str>) -> Result<Session, String> {
    let _attempt = ATTEMPT_GATE.lock().unwrap();
    if !is_attempt(gen) { return Err("Sign-in cancelled.".into()); }
    let mut descriptor = c.login_descriptor(server, user);
    if !restore::valid_username(&descriptor.user) { return Err("The JMAP session did not identify the signed-in principal.".into()); }
    let failed = |_| "The saved sign-in could not be updated. Check Manage accounts and try again.".to_owned();
    let lock = oauth::RefreshLock::acquire().ok_or_else(|| failed(crate::login_store::Error::Read))?;
    if !seal_attempt(&ATTEMPT_GEN, gen) { return Err("Sign-in cancelled.".into()); }
    let login = if let Some(previous) = restored {
        let id = oauth::LoginId::from_entry(previous);
        lock.activate_login(&id, &descriptor, true).map_err(failed)?
    } else {
        descriptor.key = repair.unwrap_or("").to_owned();
        let mut value = match entry {
            security::FormEntry::Nothing => json!({}),
            security::FormEntry::Remember(value) => {
                let mut value = value;
                if let Some(tokens) = c.tokens() {
                    value["refresh"] = json!(tokens.refresh);
                    value["endpoint"] = json!(tokens.token_endpoint);
                    value["client"] = json!(tokens.client_id);
                    if let Some(secret) = &tokens.client_secret { value["clientSecret"] = json!(secret.as_str()); }
                    if tokens.password_code { value["passwordCode"] = json!(true); }
                    value["scope"] = json!(tokens.scope);
                    value["scopesOffered"] = json!(tokens.scopes_offered);
                    if let Some(requested) = &tokens.scopes_requested {
                        value["scopesRequested"] = json!(requested);
                    }
                } else {
                    value["authUser"] = json!(user);
                    if c.app_password { value["appPassword"] = json!(true); }
                }
                value
            }
        };
        if descriptor.kind == "password" && value["pass"].is_null() { value["authUser"] = Value::Null; }
        lock.save_login(&descriptor, &value).map_err(failed)?
    };
    let mut notice = (login.kind == "oauth" && !user.is_empty() && user != login.user).then(|| {
        if c.tokens().is_some_and(|t| t.password_code) { format!("Signed in as {}.", login.user) }
        else { format!("The browser signed in as {}.", login.user) }
    });
    if restored.is_some() {
        if let Some(warning) = lock.flush_saved_tokens(&login.key) {
            notice = Some(notice.map_or_else(|| warning.into(), |msg| format!("{msg} {warning}")));
        }
    }
    c.bind_login(login.clone(), !login.sign_again);
    Ok(Session { client: Arc::new(c), host: restore::server_host(&login.server), login, notice })
}

/// Install the authenticated account when the UI publishes its view.
pub fn install_session(st: &Shared, session: &Session) {
    let c = &session.client;
    let login = &session.login;
    *RESTORE_PENDING.lock().unwrap() = None;
    SESSION_GEN.fetch_add(1, Ordering::SeqCst);
    *st.lock().unwrap() = Some(c.clone());
    admin::bind_session(Some(c));
    livesync::start_session(c.clone());
    crate::cal_extra::forget_people();
    trustbook::begin(c);
    let p = crate::config_path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let _ = std::fs::write(&p, format!("{}\n{}\n{}\n", login.server, login.user, login.key));
}
/// What start-up finds in the secret store.
pub enum Startup {
    /// A remembered session: restore it with [`restore_connect`] (show "Signing in…").
    Restore(Value, secrets::Source),
    /// Kept as it is (only a new sign-in replaces it); the form shows this line.
    Unreadable(String),
    /// The startup entry is listed for repair or removal without opening a connection.
    NeedsAttention,
    /// Nothing remembered: the form.
    Form,
}

pub fn startup() -> Startup {
    if oauth::open_logins().is_err() {
        return Startup::Unreadable("Saved sign-ins could not be loaded. Try again, or sign in.".into());
    }
    match oauth::remembered_status_with_source() {
        (oauth::Remembered::Some(v), source) if restore::can_restore(&v) => Startup::Restore(v, source),
        (oauth::Remembered::Some(_), source) => {
            restore::log(&restore::line(source.label(), "unknown", false, "unreadable"));
            Startup::NeedsAttention
        }
        (oauth::Remembered::Unreadable, source) => {
            restore::log(&restore::line(source.label(), "unknown", false, "unreadable"));
            Startup::Unreadable("Your saved sign-in could not be read. Try again, or sign in.".into())
        }
        (oauth::Remembered::Missing, source) => {
            restore::log(&restore::line(source.label(), "none", false, "none"));
            Startup::Form
        }
    }
}

pub struct RestoreFailure {
    pub message: String,
    pub attention: bool,
    pub retry: bool,
}

impl RestoreFailure {
    pub fn retry(message: String) -> Self { Self { message, attention: false, retry: true } }
}

enum RestoreIssue {
    Read,
    Missing,
    Attention,
    Network(String),
}

fn retry_startup<T>(
    mut run: impl FnMut() -> Result<T, RestoreIssue>,
    mut wait: impl FnMut(std::time::Duration) -> bool,
    user: &str,
    server: &str,
) -> Option<Result<T, RestoreFailure>> {
    let mut attempt = 0;
    loop {
        let delay = match run() {
            Ok(client) => return Some(Ok(client)),
            Err(RestoreIssue::Read) => match restore::retry_delay(attempt) {
                Some(delay) => delay,
                None => return Some(Err(RestoreFailure::retry(
                    "Could not read the saved sign-in from the keystore. Try again, or sign in.".into(),
                ))),
            },
            Err(RestoreIssue::Missing) => return Some(Err(RestoreFailure {
                message: "This saved sign-in is no longer on this computer.".into(), attention: false, retry: false,
            })),
            Err(RestoreIssue::Attention) => return Some(Err(RestoreFailure {
                message: "This saved account needs attention. Sign in again from Manage accounts.".into(), attention: true, retry: false,
            })),
            Err(RestoreIssue::Network(error)) => match restore::restore_outcome(&error, attempt, user, server) {
                restore::RestoreOutcome::Retry(delay) => delay,
                restore::RestoreOutcome::ShowForm(message) => {
                    let attention = auth_rejected(&error);
                    return Some(Err(RestoreFailure { message, attention, retry: !attention }));
                }
            },
        };
        if !wait(delay) { return None; }
        attempt += 1;
    }
}

/// Connect on a worker. Startup always rereads the same UUID before authenticating, so a
/// rotated token is never replaced by the stale one captured before backoff. Only cancellation
/// returns without a result to show.
pub fn restore_connect(mut v: Value, switching: bool, source: Option<secrets::Source>, gen: u64)
    -> Option<(Result<jmap::Client, RestoreFailure>, Value)>
{
    if !is_attempt(gen) { return None; }
    let server = v["server"].as_str().unwrap_or("").to_owned();
    let user = v["user"].as_str().unwrap_or("").to_owned();
    let kind = v["kind"].as_str().unwrap_or("").to_owned();
    let login = v["loginId"].as_str().unwrap_or("").to_owned();
    let res = if switching {
        if restore::can_restore(&v) {
            restore::connect(&v).map_err(|message| RestoreFailure { attention: auth_rejected(&message), message, retry: false })
        } else {
            Err(RestoreFailure { message: "This saved account needs attention. Sign in again from Manage accounts.".into(), attention: true, retry: false })
        }
    } else {
        retry_startup(|| {
            v = oauth::checked_entry_by_key(&login).map_err(|_| RestoreIssue::Read)?.ok_or(RestoreIssue::Missing)?;
            if !restore::can_restore(&v) { return Err(RestoreIssue::Attention); }
            restore::connect(&v).map_err(RestoreIssue::Network)
        }, |delay| {
            std::thread::sleep(delay);
            is_attempt(gen)
        }, &user, &server)?
    };
    if let Some(source) = source {
        let outcome = match &res { Ok(_) => "ok", Err(err) if err.attention => "rejected", Err(_) => "transient" };
        restore::log(&restore::line(source.label(), &kind, user.is_empty(), outcome));
    }
    Some((res.map_err(|mut failure| {
        let _guard = ATTEMPT_GATE.lock().unwrap();
        if is_attempt(gen) {
            if let Some(warning) = oauth::flush_saved_tokens(&login) {
                failure.message = format!("{} {warning}", failure.message);
            }
        }
        failure
    }), v))
}

/// The failed login to retry. The worker checks its credentials again, even if the store
/// is still busy when the user presses Retry.
pub fn retry_value() -> Option<Value> { RESTORE_PENDING.lock().unwrap().clone() }

pub fn restore_retry_for(entry: Value) {
    *RESTORE_PENDING.lock().unwrap() = Some(entry);
}

/// Before an account switch: settings changed in the last seconds go to the account being left.
/// The current session stays until the new one is up ([`restore_connect`] with `switching`).
pub fn before_switch() {
    settings_sync::flush();
}

/// Sign-in or switch work in flight (the browser wait of single sign-on among it) is let go: its
/// result is dropped (`is_current`) and the single sign-on's wait ends.
pub fn cancel_pending() -> bool { cancel_attempt(&ATTEMPT_GEN) }

pub fn new_attempt() -> u64 {
    let previous = ATTEMPT_GEN.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| Some((v | 1).wrapping_add(1))).unwrap();
    (previous >> 1).wrapping_add(1)
}

/// The session ended without a sign-out: the server turned its sign-in down. What it left on
/// this computer stays (the user signs in again and keeps it); everything that runs for the
/// session stops. The caller drops the client it holds (`Shared`).
pub fn end_session_keep_data() {
    new_attempt();
    SESSION_GEN.fetch_add(1, Ordering::SeqCst);
    stop_session_services();
}

/// What runs for a session stops, without a new generation: a session nobody got to use (a
/// cancelled sign-in's) must not end the one that is signing in next.
pub fn stop_session_services() {
    admin::bind_session(None);
    livesync::forget_all();
    crate::device_sync::active(None);
    settings_sync::stop();
    unified::clear();
}

/// Forget a secondary login locally, then revoke its OAuth grant on a worker.
pub fn remove_saved_login(id: &oauth::LoginId) -> Result<(), String> {
    let (result, saved) = oauth::forget_login_with_tokens(id);
    if let Some(issue) = removal_issue(&result) { return Err(issue.into()); }
    let client = unified::forget_login(id);
    if let Some(c) = &client { crate::writeq::global().forget(&crate::writeq::key(c)); }
    if id.kind == "oauth" {
        let mut tokens = client.as_ref().and_then(|c| c.tokens());
        if let (Some(live), Some(saved)) = (&mut tokens, &saved) { live.refresh.clone_from(&saved.refresh); }
        if let Some(tokens) = tokens.or(saved) {
            let base = jmap::normalize_base(&id.server);
            let user = id.user.clone();
            std::thread::spawn(move || oauth::revoke(&base, &user, &tokens));
        }
    }
    oauth::cleanup_login(id).then_some(()).ok_or_else(|| removal_issue(&oauth::LoginRemoval::Retry).unwrap().into())
}

fn removal_issue(result: &oauth::LoginRemoval) -> Option<&'static str> {
    match result {
        oauth::LoginRemoval::Complete(_) => None,
        oauth::LoginRemoval::InventoryUnavailable => Some("Could not verify all saved sign-ins. Your local data was kept. Try Remove again in Manage accounts."),
        oauth::LoginRemoval::Retry => Some("Could not remove the saved sign-in. Try Remove again in Manage accounts."),
        oauth::LoginRemoval::Changed => Some("This account changed; reopen Manage accounts."),
    }
}

/// Sign out of the session in use (`account`: the name shown for it). Wipes what the account left
/// on this computer, forgets its saved sign-in (unless the account security page keeps it) and
/// revokes its tokens. `None`: the sign-out does not apply (the security page ended another
/// account's session meanwhile).
pub fn sign_out(st: &Shared, srv: &server_settings::Shared, expected: Option<&oauth::LoginId>) -> Option<String> {
    let _attempt = ATTEMPT_GATE.lock().unwrap();
    // the check and the take under one lock: a switch that finishes on its worker thread
    // cannot put another account in between
    let keep = KEEP_SAVED_SIGN_IN.load(Ordering::SeqCst);
    let (client, removal) = {
        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
        let mut only = SIGN_OUT_ONLY.lock().unwrap_or_else(|e| e.into_inner());
        if expected.is_some_and(|expected| g.as_ref().and_then(|client| client.login.as_ref()) != Some(expected)) {
            return None;
        }
        if !security::sign_out_applies(g.as_ref().map(|c| c.state_key()).as_deref(), only.as_deref()) { return None; }
        let removal = if keep { None } else {
            let id = g.as_ref()?.login.as_ref()?;
            let result = oauth::forget_login(id);
            if let Some(issue) = removal_issue(&result) { return Some(issue.into()); }
            Some(result)
        };
        let client = g.take()?;
        *only = None;
        // under the session's lock: a sign-in finishing now sees the new generation and drops
        new_attempt();
        SESSION_GEN.fetch_add(1, Ordering::SeqCst);
        admin::bind_session(None);
        (client, removal)
    };
    server_settings::reset(srv);
    // nothing of this account's out-of-office page stays to be shown or written elsewhere
    server_settings::set_account(srv, "");
    crate::device_sync::active(None);
    *RESTORE_PENDING.lock().unwrap() = None;
    crate::writeq::global().forget(&crate::writeq::key(&client));
    let id = client.login.clone()?;
    unified::forget_login(&id);
    unified::clear();
    // the reminder runners would write their state again after the wipe
    reminders::stop();
    if keep { settings_sync::leave(); } else { settings_sync::stop(); }
    if let Some(t) = client.tokens().filter(|_| removal.as_ref().is_none_or(|out| matches!(out, oauth::LoginRemoval::Complete(_)))) {
        let (base, user) = (client.base.clone(), client.username.clone());
        std::thread::spawn(move || {
            settings_sync::wait_flushes(std::time::Duration::from_secs(8));
            oauth::revoke(&base, &user, &t);
        });
    }
    crate::avatars::signed_out();
    // a chat answer still coming must not write the account's file again
    bodycache::with(|b| b.clear());
    crate::listcache::with(|l| l.clear());
    crate::smart_compose::forget_session();
    // what was read from the account's address book; the book itself stays on the server
    trustbook::clear();
    livesync::forget_all();
    let mut cleanup_failed = false;
    if removal.is_some() { cleanup_failed = !oauth::cleanup_login(&id); }
    // the list's own state goes too: a page still loading must not append rows of this account
    mail::forget_list();
    // a credential that stayed in the keychain is not "signed out"
    let issue = if cleanup_failed { removal_issue(&oauth::LoginRemoval::Retry) } else { removal.as_ref().and_then(removal_issue) };
    Some(issue.unwrap_or("Signed out.").into())
}

/// The account security page ended the session of account `key` (its `state_key`; a password
/// change): sign out through [`sign_out`], keeping the saved sign-in unless the change cleared it
/// (security.rs decided), and only while that account is the one in use. Returns the form's status
/// line with `msg` after the sign-out's own (so a keychain warning stays visible); `None` when
/// the sign-out did not apply (another account is in use now). The UI registers this with
/// `security::set_sign_out_hook`, hopping to its own thread.
pub fn session_ended(st: &Shared, srv: &server_settings::Shared, _account: &str, key: String, msg: &str) -> Option<String> {
    *SIGN_OUT_ONLY.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
    KEEP_SAVED_SIGN_IN.store(true, Ordering::SeqCst);
    let out = sign_out(st, srv, None);
    KEEP_SAVED_SIGN_IN.store(false, Ordering::SeqCst);
    // still set: the sign-out did not apply
    SIGN_OUT_ONLY.lock().unwrap_or_else(|e| e.into_inner()).take();
    out.map(|status| security::append_status(&status, msg))
}

// ---------------- push and notifications ----------------

/// A stream opening checks all supported sources. Each view can use its own saved
/// state to catch up without transferring the collection again.
fn reconnect_types(c: &jmap::Client) -> std::collections::HashSet<String> {
    livesync::push_types(c, true).into_iter().chain(["Reconnect"])
        .map(String::from).collect()
}

#[test]
fn every_reconnect_checks_mail_and_supported_pim_types() {
    let c = jmap::Client::fake("https://reconnect.example.test", "a",
        &[crate::calendar::CAL, "urn:ietf:params:jmap:contacts", "urn:ietf:params:jmap:submission",
          "urn:ietf:params:jmap:principals", crate::files::CAP], |_| unreachable!());
    let types = reconnect_types(&c);
    for ty in ["Reconnect", "Mailbox", "Identity", "AddressBook", "CalendarEvent", "FileNode"] {
        assert!(types.contains(ty), "{ty}");
    }
}

/// What the push stream tells the window's connection state (`ui::conn`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// The stream opened: the reconnect loads it brings settle the state.
    Open,
    /// A ping or a change while down: the server answers; a retry issues its own loads.
    Alive,
    /// The stream dropped with this error.
    Lost(String),
}

/// The window is down (`ui::conn`): only then do pings reach it.
pub static LINK_DOWN: AtomicBool = AtomicBool::new(false);

/// Live updates: listen to the JMAP event stream and hand `on_change` the data types a
/// StateChange names. The stream is re-opened with exponential backoff (2 s .. 5 min, with
/// jitter) after it drops or goes silent. A rejected sign-in is final: `on_rejected` runs once
/// (tell the user to sign in again) and the watcher ends. A new session ends it too. `on_link`
/// hears the stream open (None) and drop with an error (the window's connection state).
pub fn watch_push(c: Arc<jmap::Client>, on_change: impl Fn(std::collections::HashSet<String>) + Send + 'static, on_rejected: impl FnOnce() + Send + 'static, on_link: impl Fn(Link) + Send + 'static) {
    let gen = SESSION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let live = move || is_current(gen);
    std::thread::spawn(move || {
        let mut backoff = 2u64;
        let mut more = true;
        loop {
            if !live() { return; }
            let started = std::time::Instant::now();
            let types_wanted = livesync::push_types(&c, more);
            let mut opened = false;
            let res = c.watch(&types_wanted, &mut |ev| {
                if !live() { return false; }
                if ev == jmap::PushEvent::Open { opened = true; on_link(Link::Open); }
                // while the window is down, the stream that outlived a blip says the server answers
                else if LINK_DOWN.load(Ordering::SeqCst) && matches!(ev, jmap::PushEvent::Ping | jmap::PushEvent::State(_)) {
                    on_link(Link::Alive);
                }
                match &ev {
                    jmap::PushEvent::Open => crate::device_sync::push(&c, None),
                    jmap::PushEvent::State(state) => crate::device_sync::push(&c, Some(state)),
                    _ => {}
                }
                let (types, reconnect) = match ev {
                    jmap::PushEvent::Open => (reconnect_types(&c), true),
                    jmap::PushEvent::State(v) => (livesync::pushed_types(&v, &c.account), false),
                    _ => return true,
                };
                if !types.is_empty() {
                    if reconnect { let _ = c.refresh_session(); }
                    on_change(types);
                }
                true
            });
            if !live() { return; }
            if res.as_ref().err().is_some_and(|e| auth_rejected(e)) { on_rejected(); return; }
            // a server that does not know the newer types may refuse or drop the stream: again without them
            if livesync::retry_without_more(more, opened, res.as_ref().err().map(|e| e.as_str())) {
                // the files view can no longer be kept fresh by push: the next visit loads it
                livesync::unfollow(livesync::View::Files);
                more = false;
                continue;
            }
            // the window's connection state hears of a stream lost for want of an answer
            if let Err(e) = &res { on_link(Link::Lost(e.clone())); }
            if started.elapsed() > std::time::Duration::from_secs(120) { backoff = 2; }
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as u64).unwrap_or(0);
            let wait = backoff * 1000 + nanos % (backoff * 500);
            std::thread::sleep(std::time::Duration::from_millis(wait));
            backoff = (backoff * 2).min(300);
        }
    });
}

/// The unread mail already seen, per account (`state_key`): only what is new after the first
/// look at an account is told about.
static NOTIFIED: Mutex<Option<std::collections::HashMap<String, std::collections::HashSet<String>>>> = Mutex::new(None);

/// The settings a new-mail notification goes by.
pub struct NewMailPrefs {
    /// emailNotificationsEnabled (default on).
    pub enabled: bool,
    /// Bulwark: Do not disturb keeps every notification quiet.
    pub dnd: bool,
    /// emailNotificationSound (default on).
    pub sound: bool,
    /// notificationSoundChoice (lib/notification-sound.ts).
    pub tone: notify::Tone,
    /// desktop.notificationPreview (default on): the sender, subject and preview in the toast.
    pub preview: bool,
}

impl NewMailPrefs {
    pub fn of(p: &settings::Settings) -> NewMailPrefs {
        NewMailPrefs {
            enabled: p.bool("emailNotificationsEnabled", true),
            dnd: p.bool("doNotDisturb", false),
            sound: p.bool("emailNotificationSound", true),
            tone: notify::chosen_tone(p),
            preview: p.bool(notify::PREVIEW_KEY, true),
        }
    }
}

/// The notification for mail that arrived together; None when notifications are off, under Do
/// not disturb, or with nothing new. `archive`: the account has an Archive folder.
pub fn new_mail_note(p: &NewMailPrefs, batch: &[notify::NewMail], login: &str, archive: bool) -> Option<notify::Note> {
    if !p.enabled || p.dnd { return None; }
    let mut n = notify::mail_note(batch, login, p.sound, archive)?;
    n.tone = p.tone;
    Some(if p.preview { n } else { notify::without_content(n, batch.len()) })
}

/// New mail into the notification centre (the bell): one entry per message, whatever Do not
/// disturb says (it keeps the toast and the sound quiet, not the list).
pub fn record_new_mail(batch: &[notify::NewMail], account: &str) {
    for m in batch.iter().take(10) {
        let who = if m.sender.is_empty() { "New message" } else { m.sender.as_str() };
        notices::record_kind(account, notices::Kind::Mail, notices::Level::Info, who, &m.subject, &notify::mail_context(&m.id, &m.mailbox, account));
    }
}

/// Desktop notification for newly arrived unread inbox mail (Bulwark: emailNotificationsEnabled,
/// lib/desktop/mail-notifications.ts): mail that arrives together is told about once, one
/// message with Archive / Mark as read / Delete, several as a count that opens the Inbox.
/// The first call of a run only records what is there. Runs on its own thread.
pub fn check_new_mail(c: Arc<jmap::Client>) {
    let prefs = settings::Settings::load();
    let how = NewMailPrefs::of(&prefs);
    if !how.enabled { return; }
    let gen = session_gen();
    // Bulwark pushNotifyInboxOnly (default off: every folder except Junk, Trash, Sent and Drafts)
    let inbox_only = prefs.bool("pushNotifyInboxOnly", false);
    let prefs_mutes = prefs.prefs.get(folders::KEY_MUTES).cloned();
    std::thread::spawn(move || {
        let Ok(roles) = c.role_ids() else { return };
        let Some(inbox) = roles.get("inbox") else { return };
        let skip: Vec<String> = ["junk", "trash", "sent", "drafts", "archive"].iter().filter_map(|r| roles.get(*r).cloned()).collect();
        let place = if inbox_only { json!({"inMailbox": inbox}) } else { json!({"inMailboxOtherThan": skip}) };
        let Ok((list, _, _)) = c.list(json!({"operator": "AND", "conditions": [place, {"notKeyword": "$seen"}]}), 0, 10) else { return };
        let mut guard = NOTIFIED.lock().unwrap();
        let known = guard.get_or_insert_with(Default::default);
        let first_run = !known.contains_key(&c.state_key());
        let seen = known.entry(c.state_key()).or_default();
        let mut batch = vec![];
        // per-folder notification mutes (Bulwark notificationMutes, lib/desktop/new-mail.ts:42-47)
        let mutes = folders::Mutes::decode(prefs_mutes.as_ref());
        for m in list.iter().rev() {
            let id = m["id"].as_str().unwrap_or("").to_string();
            // a muted message is still marked as told about: unmuting later must not replay it
            let counted = folders::counted_mailboxes(&folders::mailbox_ids(m), inbox_only, inbox, &skip);
            if seen.insert(id.clone()) && !first_run && !folders::silenced(&mutes, &c.account_scope(), &counted) {
                batch.push(notify::NewMail {
                    id,
                    mailbox: gsearch::hit_folder(m, std::slice::from_ref(inbox)),
                    sender: mail::sender(m),
                    subject: m["subject"].as_str().unwrap_or("").to_string(),
                    preview: mail::clean_preview(m["preview"].as_str().unwrap_or("")),
                });
            }
        }
        drop(guard);
        batch.reverse();
        // signed out or switched meanwhile: nothing to tell
        if !is_current(gen) { return; }
        record_new_mail(&batch, c.login_key());
        if let Some(n) = new_mail_note(&how, &batch, &unified::login_of(&c), roles.contains_key("archive")) { notify::show(n); }
    });
}

/// Legacy chat file name, retained for the sign-out cleanup.
pub fn chat_file(user: &str) -> String {
    let safe: String = user.chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '@' || c == '-' { c } else { '_' }).collect();
    if safe.is_empty() { "chat.json".to_string() } else { format!("chat-{safe}.json") }
}

// ---------------- settings ----------------

/// The account the settings pages describe.
pub fn account_info(st: &Shared) -> settings::Account {
    let c = st.lock().unwrap().clone();
    settings::Account::from_client(c.as_deref())
}

/// A settings page as shown: its tabs, title and rows. `query` non-empty: search results across
/// the pages. The server-backed pages (`server_settings`) are bound to the signed-in account
/// first, so another account's out-of-office data, identities and masked addresses never show.
pub fn settings_page(p: &settings::Settings, conf: &ai::Config, st: &Shared, srv: &server_settings::Shared, tab: &str, query: &str) -> (Vec<crate::ui_types::SettingTab>, String, Vec<crate::ui_types::SettingRow>) {
    let client = st.lock().unwrap().clone();
    server_settings::set_account(srv, &client.as_ref().map(|c| c.state_key()).unwrap_or_default());
    if let Some(c) = &client { server_settings::claim_client(srv, c); }
    let acc = account_info(st);
    let tabs = p.tab_models();
    if !query.trim().is_empty() {
        return (tabs, format!("Search: {query}"), p.search(query.trim(), conf, &acc));
    }
    let rows = p.rows_with(tab, conf, &acc, &mut |part, rows| with_server_rows(p, srv, part, rows));
    (tabs, p.title(tab), rows)
}

/// A page's rows with what the server-backed pages add (`server_settings::rows`): the account's
/// quota, identities, out of office, filters, recovery, account security.
pub fn with_server_rows(p: &settings::Settings, srv: &server_settings::Shared, tab: &str, mut rows: Vec<crate::ui_types::SettingRow>) -> Vec<crate::ui_types::SettingRow> {
    if let Some(extra) = server_settings::rows(tab, srv, p) {
        if tab == "account" {
            // the storage meter sits in the account's card above the server, as the mockup has it
            // (settings-accounts: Storage usage, then JMAP server)
            let (meters, rest): (Vec<_>, Vec<_>) = extra.into_iter().partition(|r| r.kind == "meter");
            let at = rows.iter().position(|r| r.key == settings::account_detail::SERVER).unwrap_or(rows.len());
            rows.splice(at..at, meters);
            rows.extend(rest);
        } else if tab == "composing" || tab == "addresses" {
            // addresses: the identities stand above Sub-addressing, at the part's top
            let mut at = 0;
            if tab == "composing" {
                // the server's template manager has its own heading and stands where the
                // schema's empty one was (between Signatures and Proofreading)
                if let Some(i) = rows.iter().position(|r| r.kind == "section" && r.label == "Email templates") {
                    rows.remove(i);
                    at = i;
                }
            }
            rows.splice(at..at, extra);
        }
        else if tab == "organize" {
            // the server describes the folders; the tags are mdmail's own rows (Bulwark's Email
            // tags section, which holds Show tags as a tree) and stand at the page's top, where
            // they are found above a long folder list
            let mut keep = own_rows(tab, rows);
            // Hide unsubscribed folders stands under the server's Your folders heading (Bulwark folder-settings)
            let mut extra = extra;
            if let (Some(t), Some(at)) = (keep.iter().position(|r| r.key == crate::folders::KEY_HIDE_UNSUBSCRIBED),
                                          extra.iter().position(|r| r.kind == "section" && r.label == "Your folders")) {
                extra.insert(at + 1, keep.remove(t));
            }
            keep.extend(extra);
            rows = keep;
        }
        else if tab == "security" {
            // the server's account security (and masked addresses) replaces the schema's empty headings it covers
            rows.retain(|r| !(r.kind == "section" && matches!(r.label.as_str(), "Account security" | "Encryption")));
            rows.splice(0..0, extra);
        } else { rows = extra; }
    }
    if tab == "security" { rows = settings::security_or_note(rows, server_settings::security_answered_empty(srv)); }
    rows
}

/// A server-backed part with no server (the demo, signed out): its note that the rows are on the
/// server, under the page's own rows (the tags), which need none.
pub fn with_offline_rows(tab: &str, rows: Vec<crate::ui_types::SettingRow>) -> Vec<crate::ui_types::SettingRow> {
    match server_settings::offline_rows(tab) {
        Some(note) => {
            let mut out = own_rows(tab, rows);
            out.extend(note);
            out
        }
        // a part with no note of its own keeps the rows it came with
        None => rows,
    }
}

/// The rows of a server-backed page that are mdmail's own rather than the server's: the tags
/// (Bulwark's Email tags section). Kept whatever comes back for the rest of the page.
fn own_rows(tab: &str, rows: Vec<crate::ui_types::SettingRow>) -> Vec<crate::ui_types::SettingRow> {
    if tab == "addresses" { return rows; }
    if tab != "organize" { return vec![]; }
    rows.into_iter().filter(|r| r.key == "nestedTags" || r.key == crate::folders::KEY_HIDE_UNSUBSCRIBED || (r.kind == "section" && r.label == "Email tags")).collect()
}

/// Load a server-backed settings page for the signed-in account (blocking); then rebuild it with
/// [`settings_page`].
pub fn load_settings_page(st: &Shared, srv: &server_settings::Shared, tab: &str) {
    let Some(c) = st.lock().unwrap().clone() else { return };
    // the pages are for this account now: another one's data is dropped, and is not written back
    server_settings::set_account(srv, &c.state_key());
    server_settings::load(tab, &c, srv);
}

#[cfg(test)]
mod tests {
    use super::*;
    static TEST_ATTEMPTS: Mutex<()> = Mutex::new(());

    #[test]
    fn a_cancelled_or_superseded_attempt_cannot_install_its_client() {
        let _serial = TEST_ATTEMPTS.lock().unwrap();
        let shared: Shared = Arc::new(Mutex::new(None));
        let stale = new_attempt();
        let latest = new_attempt();
        assert!(!is_attempt(stale));
        assert!(is_attempt(latest));
        cancel_pending();
        for attempt in [stale, latest] {
            let client = jmap::Client::fake("https://mx.example.test", "a1", &[], |_| unreachable!());
            let result = begin_session(client, "https://mx.example.test", "mail",
                security::FormEntry::Remember(json!({"pass":"fixture"})), None, attempt);
            assert!(matches!(result, Err(ref e) if e == "Sign-in cancelled."));
            assert!(shared.lock().unwrap().is_none());
        }
    }

    #[test]
    fn a_bare_login_only_yields_credentials_after_authentication_and_jmap_discovery() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let complete = r#"{"apiUrl":"/api","primaryAccounts":{"urn:ietf:params:jmap:mail":"a1"},"username":"mail"}"#;
        for (status, body, expected_error) in [
            ("401 Unauthorized", "{}", Some(jmap::PASSWORD_REJECTED)),
            ("402 Payment Required", "{}", Some(jmap::MFA_REQUIRED)),
            ("200 OK", r#"{"apiUrl":"/api","username":"mail"}"#, Some("Account has no mail capability")),
            ("200 OK", r#"{"apiUrl":"","primaryAccounts":{"urn:ietf:params:jmap:mail":"a1"}}"#, Some("The server's API address is not valid.")),
            ("200 OK", complete, None),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut request = BufReader::new(&stream).lines().map(|l| l.unwrap());
                assert!(request.next().unwrap().starts_with("GET /.well-known/jmap "));
                assert!(request.take_while(|l| !l.is_empty()).any(|l| l.eq_ignore_ascii_case("authorization: Basic bWFpbDpmaXh0dXJl")));
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let result = sign_in_form(&base, "mail", "fixture", true);
            server.join().unwrap();
            match (result, expected_error) {
                (Err(actual), Some(expected)) => assert_eq!(actual, expected),
                (Ok((client, security::FormEntry::Remember(v))), None) => {
                    assert_eq!(client.username, "mail");
                    assert!(restore::can_restore(&v));
                }
                _ => panic!("unexpected JMAP sign-in result"),
            }
        }
    }

    #[test]
    fn do_not_disturb_and_the_setting_keep_new_mail_quiet() {
        let batch = [notify::NewMail { id: "e1".into(), mailbox: "mb".into(), sender: "Ada".into(), subject: "Plans".into(), preview: String::new() }];
        let of = |pairs: &[(&str, bool)]| NewMailPrefs::of(&settings::Settings::with_prefs(pairs.iter().map(|(k, v)| (k.to_string(), json!(v))).collect()));
        let n = new_mail_note(&of(&[]), &batch, "me@example.org", true).unwrap();
        assert_eq!(n.context, "mail:e1@mb@me@example.org");
        assert!(n.sound);
        assert!(new_mail_note(&of(&[("doNotDisturb", true)]), &batch, "me", true).is_none());
        assert!(new_mail_note(&of(&[("emailNotificationsEnabled", false)]), &batch, "me", true).is_none());
        assert!(!new_mail_note(&of(&[("emailNotificationSound", false)]), &batch, "me", true).unwrap().sound);
        assert!(new_mail_note(&of(&[]), &[], "me", true).is_none());
    }

    #[test]
    fn hidden_preview_keeps_the_message_out_of_the_toast() {
        let m = |id: &str| notify::NewMail { id: id.into(), mailbox: "mb".into(), sender: "Ada".into(), subject: "Plans".into(), preview: "secret".into() };
        let of = |on: bool| NewMailPrefs::of(&settings::Settings::with_prefs([(notify::PREVIEW_KEY.to_string(), json!(on))].into_iter().collect()));
        let shown = new_mail_note(&of(true), &[m("e1")], "me", true).unwrap();
        assert!(shown.body.contains("Plans") && shown.title == "Ada");
        let one = new_mail_note(&of(false), &[m("e1")], "me", true).unwrap();
        assert_eq!((one.title.as_str(), one.body.as_str()), ("New mail", ""));
        // the click and the buttons still work
        assert_eq!(one.context, shown.context);
        assert_eq!(one.actions, shown.actions);
        let two = new_mail_note(&of(false), &[m("e2"), m("e1")], "me", true).unwrap();
        assert_eq!((two.title.as_str(), two.body.as_str()), ("2 new messages", ""));
        assert!(NewMailPrefs::of(&settings::Settings::with_prefs(Default::default())).preview);
    }

    #[test]
    fn chat_file_names_are_safe() {
        assert_eq!(chat_file(""), "chat.json");
        assert_eq!(chat_file("a b/c@x.org"), "chat-a_b_c@x.org.json");
    }

    #[test]
    fn initials_take_two_letters() {
        assert_eq!(initials("jane.doe@x"), "JA");
        assert_eq!(initials("--"), "?");
    }


    #[test]
    fn startup_retries_a_transient_keystore_error_during_backoff() {
        use std::time::Duration;
        let mut steps = [
            Err(RestoreIssue::Network("fixture timed out".into())),
            Err(RestoreIssue::Read),
            Err(RestoreIssue::Read),
            Ok("latest credential"),
        ].into_iter();
        let mut waited = Vec::new();
        let outcome = retry_startup(|| steps.next().expect("bounded attempts"), |delay| {
            waited.push(delay);
            true
        }, "mail", "https://mx.example.test");
        assert!(matches!(outcome, Some(Ok("latest credential"))));
        assert_eq!(waited, [2, 5, 15].map(Duration::from_secs));
    }

    #[test]
    fn an_unreadable_keystore_finishes_startup_with_a_retryable_error() {
        use std::time::Duration;
        let mut waited = Vec::new();
        let result = retry_startup::<()>(|| Err(RestoreIssue::Read), |delay| {
            waited.push(delay);
            true
        }, "mail", "https://mx.example.test");
        let Some(Err(error)) = result else { panic!("the restore screen needs a result"); };
        assert!(error.retry && !error.attention);
        assert!(error.message.contains("keystore"));
        assert_eq!(waited, [2, 5, 15, 30].map(Duration::from_secs));
        assert!(retry_startup::<()>(|| Err(RestoreIssue::Read), |_| false, "mail", "https://mx.example.test").is_none());
    }

    #[test]
    fn loading_the_next_accounts_folders_keeps_admin_edits_bound_to_the_visible_login() {
        let _serial = TEST_ATTEMPTS.lock().unwrap();
        let mut a = jmap::Client::fake("https://mx.test/work", "a", &[], |_| Ok(vec![]));
        let row = a.login_descriptor(&a.base, &a.username).new();
        a.bind_login(row, false);
        let mut b = jmap::Client::fake("https://mx.test/home", "b", &[], |_| Ok(vec![]));
        let row = b.login_descriptor(&b.base, &b.username);
        let row = oauth::save_login(&row, &json!({"pass":"fixture"})).unwrap();
        b.bind_login(row, true);
        admin::bind_session(Some(&a));
        admin::set_key("work");
        admin::bind_session(Some(&b));
        admin::set_key("home");
        admin::bind_session(Some(&a));
        let candidate = jmap::Client::fake("https://mx.test/home", "b", &[], |_| Ok(vec![]));
        let _ = mail::fetch_mailboxes(&candidate, None);
        let saved = serde_json::to_value(b.login.as_ref().unwrap()).unwrap();
        let accepted = begin_session(candidate, &b.base, &b.username, security::FormEntry::Nothing, Some(&saved), new_attempt()).unwrap();
        admin::set_key("changed while folders load");
        assert_eq!(admin::key_for(&a), "changed while folders load");
        assert_eq!(admin::key_for(&accepted.client), "home");
        admin::clear_saved_key(a.login_key());
        admin::clear_saved_key(b.login_key());
        admin::bind_session(None);
    }

    #[test]
    fn removing_the_visible_login_never_signs_out_a_newly_connected_login() {
        let mut newer = jmap::Client::fake("https://mx.test/new", "account", &[], |_| Ok(vec![]));
        let installed = newer.login_descriptor(&newer.base, "mail").new();
        newer.bind_login(installed.clone(), false);
        let mut visible = installed.clone().new();
        visible.server = "https://mx.test/old".into();
        let shared = Arc::new(Mutex::new(Some(Arc::new(newer))));
        assert_eq!(sign_out(&shared, &Default::default(), Some(&visible)), None);
        assert_eq!(shared.lock().unwrap().as_ref().unwrap().login.as_ref(), Some(&installed));
    }

    #[test]
    fn an_ended_session_of_another_account_does_not_sign_out() {
        let st: Shared = Arc::new(Mutex::new(None));
        assert_eq!(session_ended(&st, &Default::default(), "a@x", "other-key".into(), "Password changed."), None);
        assert!(SIGN_OUT_ONLY.lock().unwrap().is_none(), "the marker does not outlive the attempt");
        assert!(!KEEP_SAVED_SIGN_IN.load(Ordering::SeqCst));
    }

}
