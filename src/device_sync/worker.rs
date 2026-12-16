use super::{
    crypto, local, merge_items, remote, value_digest, Blocks, Checkpoint, Device, Items, Stamp,
    Values, ACCOUNT, ENABLED,
};
use crate::{
    assistant::config,
    jmap::{Client, PushEvent},
    secrets,
    settings::{self, Settings},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const DEBOUNCE: Duration = Duration::from_secs(2);
const HEARTBEAT_MS: i64 = 15 * 60 * 1000;
const KEY_BLOCK: &str = "keys";

type Callback = Box<dyn Fn(Vec<String>) + Send + Sync>;
static SENDER: OnceLock<mpsc::Sender<Request>> = OnceLock::new();
static ACTIVE: Mutex<Option<Arc<Client>>> = Mutex::new(None);
/// The last sync found its previously synced document gone (F21); Settings offers a re-upload.
static MISSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const MISSING_NOTE: &str = "The previously synced Files document is missing. Use “Upload again” to recreate it from this device’s settings.";
const KEYS_OVERRIDE: &str =
    "Turn off the AI API keys ‘this device only’ override before entering a passphrase.";
const SIGN_IN_FIRST: &str = "Enable sync and sign in to the sync account first.";
const CHAT_NOTE: &str = "Only recent AI chats sync (about 1 MiB); older chats stay on each device.";
static STATUS: Mutex<Status> = Mutex::new(Status {
    note: String::new(),
    devices: Vec::new(),
    keys_locked: false,
    keys_ready: false,
});

#[derive(Clone, Default)]
pub(crate) struct Status {
    pub(crate) note: String,
    pub(crate) devices: Vec<(String, i64)>,
    pub(crate) keys_locked: bool,
    /// The last sync opened the key envelope (or made one), so API keys do sync. False until a
    /// passphrase exists on this device, and while sync is off.
    pub(crate) keys_ready: bool,
}

enum Request {
    Edit,
    Pull,
    Passphrase(Passphrase),
    Flush(mpsc::SyncSender<()>),
    /// The user confirmed uploading this device's settings again after the document went missing.
    Reupload,
}

#[derive(Clone)]
enum Passphrase {
    Enter(Zeroizing<String>),
    Change(Zeroizing<String>),
}

fn send(request: Request) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.send(request);
    }
}

pub(crate) fn status() -> Status {
    #[cfg(test)]
    if let Some(view) = TEST_VIEW.with(|view| view.borrow().clone()) {
        return view.status;
    }
    STATUS.lock().unwrap().clone()
}

/// Tests: what Settings reads of device sync on this thread (the status, the account choices and
/// whether the synced document is missing), without the process-wide state other tests share.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct TestView {
    pub(crate) status: Status,
    pub(crate) choices: Vec<(String, String)>,
    pub(crate) missing: bool,
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_VIEW: std::cell::RefCell<Option<TestView>> = const { std::cell::RefCell::new(None) };
}

/// API keys can sync on this device: the last sync used the key envelope, or (before the first
/// sync, or offline) the selected account's passphrase is already stored here.
pub(crate) fn keys_ready() -> bool {
    let stored = || {
        let active = ACTIVE.lock().unwrap().clone()?;
        let slot = format!("device-sync-passphrase/{}", selected(&active));
        checked_secret(&slot).ok().flatten()
    };
    keys_look_ready(status().keys_ready, || stored().is_some())
}

fn keys_look_ready(synced: bool, stored: impl FnOnce() -> bool) -> bool {
    synced || stored()
}

#[test]
fn keys_count_as_ready_from_a_stored_passphrase_before_any_sync() {
    assert!(!keys_look_ready(false, || false));
    assert!(keys_look_ready(false, || true), "startup or offline, passphrase stored");
    assert!(keys_look_ready(true, || unreachable!("no keystore read once a sync opened the keys")));
}

pub(crate) fn account_choices() -> Vec<(String, String)> {
    #[cfg(test)]
    if let Some(view) = TEST_VIEW.with(|view| view.borrow().clone()) {
        return view.choices;
    }
    let active = ACTIVE.lock().unwrap().clone();
    let rows = if let Some(client) = active {
        local::logins(&client)
    } else {
        crate::oauth::descriptors()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| id.verified_descriptor())
            .collect()
    };
    rows.into_iter()
        .map(|id| {
            (
                id.key,
                format!("{} · {}", id.user, crate::restore::server_host(&id.server)),
            )
        })
        .collect()
}

pub(crate) fn init(on_update: Callback) {
    if crate::automation::enabled() || crate::ui::demo::enabled() {
        return;
    }
    SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(rx, on_update));
        tx
    });
}

pub(crate) fn changed() {
    if SENDER.get().is_some() {
        send(Request::Edit);
    }
}
pub(crate) fn refresh() {
    send(Request::Pull);
}

pub(crate) fn forget_login(login: &str) {
    secrets::delete(&format!("device-sync-passphrase/{login}"));
    secrets::delete(&format!("device-sync-key-fingerprints/{login}"));
    // signing out of the pinned account turns sync off rather than letting it fall back to
    // another login; turning it on again pins the account then shown (M2)
    if settings::str_pref(ACCOUNT, "") == login {
        Settings::put(ACCOUNT, None);
        Settings::put(ENABLED, Some(json!(false)));
    }
}

pub(crate) fn active(client: Option<Arc<Client>>) {
    if SENDER.get().is_none() {
        return;
    }
    *ACTIVE.lock().unwrap() = client;
    send(Request::Pull);
}

fn selected(active: &Client) -> String {
    let stored = settings::str_pref(ACCOUNT, "");
    if !stored.is_empty() {
        return stored;
    }
    crate::oauth::descriptors()
        .ok()
        .and_then(|rows| rows.into_iter().find(|id| id.verified_descriptor()))
        .map_or_else(|| active.login_key().into(), |id| id.key)
}

pub(crate) fn is_selected(client: &Client) -> bool {
    if settings::unsaved_session() || !settings::bool_pref(ENABLED, false) {
        return false;
    }
    ACTIVE
        .lock()
        .unwrap()
        .clone()
        .is_some_and(|visible| selected(&visible) == client.login_key())
}

pub(crate) fn push(client: &Client, state: Option<&Value>) {
    if SENDER.get().is_none() || !is_selected(client) {
        return;
    }
    if state.is_none_or(|state| {
        remote::account(client).is_ok_and(|id| state["changed"][id].get("FileNode").is_some())
    }) {
        send(Request::Pull);
    }
}

pub(crate) fn submit_passphrase(passphrase: String) {
    send(Request::Passphrase(Passphrase::Enter(Zeroizing::new(
        passphrase,
    ))));
}
pub(crate) fn change_passphrase(passphrase: String) {
    send(Request::Passphrase(Passphrase::Change(Zeroizing::new(
        passphrase,
    ))));
}

/// The synced document is missing and Settings should offer to upload it again.
pub(crate) fn document_missing() -> bool {
    #[cfg(test)]
    if let Some(view) = TEST_VIEW.with(|view| view.borrow().clone()) {
        return view.missing;
    }
    MISSING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Upload this device's settings as a new document, after the user confirmed (F21).
pub(crate) fn reupload() {
    send(Request::Reupload);
}

pub(crate) fn flush(timeout: Duration) {
    if SENDER.get().is_none() || !settings::bool_pref(ENABLED, false) {
        return;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    send(Request::Flush(tx));
    let _ = rx.recv_timeout(timeout);
}

struct Background {
    client: Arc<Client>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Background {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn connection(background: &mut Option<Background>) -> Result<Option<Arc<Client>>, String> {
    use std::sync::atomic::Ordering;
    let active = ACTIVE.lock().unwrap().clone();
    let Some(visible) =
        active.filter(|_| !settings::unsaved_session() && settings::bool_pref(ENABLED, false))
    else {
        *background = None;
        return Ok(None);
    };
    let key = selected(&visible);
    // pin the account sync runs against, so removing or reordering logins cannot move it (F21)
    if settings::str_pref(ACCOUNT, "").is_empty() {
        Settings::put(ACCOUNT, Some(json!(key)));
    }
    if key == visible.login_key() {
        *background = None;
        return Ok(Some(visible));
    }
    if let Some(existing) = background
        .as_ref()
        .filter(|b| b.client.login_key() == key && !b.cancel.load(Ordering::Relaxed))
    {
        return Ok(Some(existing.client.clone()));
    }
    *background = None;
    let login = crate::oauth::descriptors()
        .ok()
        .and_then(|ids| {
            ids.into_iter()
                .find(|id| id.key == key && id.verified_descriptor())
        })
        .ok_or("Choose a signed-in account for device sync.")?;
    let entry = crate::oauth::saved_entry(&login)
        .filter(crate::restore::can_restore)
        .ok_or("Sign in to the selected sync account again.")?;
    let mut client = crate::restore::connect(&entry)?;
    client.bind_login(login, true);
    let client = Arc::new(client);
    remote::account(&client)?;
    let watcher = client.clone();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = cancel.clone();
    std::thread::spawn(move || {
        let still_running = || !stopped.load(Ordering::Relaxed) && is_selected(&watcher);
        let mut backoff = 2;
        while still_running() {
            let start = Instant::now();
            let result = watcher.watch(&["FileNode"], &mut |event| {
                if !still_running() {
                    return false;
                }
                match event {
                    PushEvent::Open => push(&watcher, None),
                    PushEvent::State(state) => push(&watcher, Some(&state)),
                    _ => {}
                }
                true
            });
            if result
                .as_ref()
                .is_err_and(|error| crate::jmap::auth_rejected(error))
            {
                stopped.store(true, Ordering::Relaxed);
                send(Request::Pull);
                return;
            }
            if start.elapsed() > Duration::from_secs(120) {
                backoff = 2;
            }
            std::thread::sleep(Duration::from_secs(backoff));
            backoff = (backoff * 2).min(120);
        }
    });
    *background = Some(Background {
        client: client.clone(),
        cancel,
    });
    Ok(Some(client))
}

fn run(rx: mpsc::Receiver<Request>, on_update: Callback) {
    let mut background = None;
    let mut deadline = None::<Instant>;
    // a passphrase whose sync failed is retried on the next sync, not lost (H6)
    // with the sync account it was entered for: a switch drops it (L11)
    let mut held: Option<(Passphrase, Option<String>)> = None;
    loop {
        let request = if let Some(at) = deadline {
            match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(request) => Some(request),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(request) => Some(request),
                Err(_) => break,
            }
        };
        if matches!(request, Some(Request::Edit)) {
            deadline = Some(Instant::now() + DEBOUNCE);
            continue;
        }
        deadline = None;
        if let Some(Request::Passphrase(operation)) = &request {
            held = Some((operation.clone(), None));
        }
        let reupload = matches!(request, Some(Request::Reupload));
        let client = connection(&mut background);
        if let (Ok(Some(client)), Some((_, owner))) = (&client, &mut held) {
            match owner {
                Some(key) if key != client.login_key() => held = None,
                Some(_) => {}
                None => *owner = Some(client.login_key().to_string()),
            }
        }
        let passphrase = held.as_ref().map(|(pass, _)| pass);
        let result = client.and_then(|client| match client {
            Some(client) => sync(&client, passphrase, reupload).map(Some),
            None if passphrase.is_some() => Err(SIGN_IN_FIRST.into()),
            None => Ok(None),
        });
        // keep a passphrase only across failures that can pass on their own (M1)
        if result
            .as_ref()
            .map_or_else(|note| note == SIGN_IN_FIRST || note == KEYS_OVERRIDE, |_| true)
        {
            held = None;
        }
        if !matches!(&result, Err(note) if note == MISSING_NOTE) {
            MISSING.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        let (status, changes) = match result {
            Ok(Some(value)) => value,
            Ok(None) => (
                Status {
                    note: String::new(),
                    devices: Vec::new(),
                    keys_locked: false,
                    keys_ready: false,
                },
                Vec::new(),
            ),
            Err(note) => (Status { note, ..status() }, Vec::new()),
        };
        let mut previous = STATUS.lock().unwrap();
        let refresh = previous.note != status.note
            || previous.devices != status.devices
            || previous.keys_locked != status.keys_locked
            || previous.keys_ready != status.keys_ready
            || !changes.is_empty();
        *previous = status;
        drop(previous);
        if refresh {
            on_update(changes);
        }
        if let Some(Request::Flush(done)) = request {
            let _ = done.send(());
        }
    }
}

fn now() -> i64 {
    let real = chrono::Utc::now().timestamp_millis();
    #[cfg(test)]
    if let Some(clock) = TEST_CLOCK.get() {
        return clock(real);
    }
    real
}

#[cfg(test)]
thread_local! {
    /// Tests: this thread's wall clock, from the real one (a skewed or a fixed clock).
    static TEST_CLOCK: std::cell::Cell<Option<fn(i64) -> i64>> = const { std::cell::Cell::new(None) };
}

fn read_checkpoint(path: &Path) -> Result<Checkpoint, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| "The local device sync checkpoint could not be read.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Checkpoint::default()),
        Err(error) => Err(error.to_string()),
    }
}

fn write_checkpoint(path: &Path, checkpoint: &Checkpoint) -> Result<(), String> {
    settings::write_text(
        path,
        &serde_json::to_string(checkpoint).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

/// Where this installation's device sync ID is kept.
fn device_id_path() -> std::path::PathBuf {
    #[cfg(windows)]
    return crate::platform::data_dir()
        .join("device-sync")
        .join(crate::profile::current())
        .join("id");
    #[cfg(not(windows))]
    crate::account_data_dir().join("device-sync-id")
}

fn device_id() -> Result<String, String> {
    let path = device_id_path();
    match std::fs::read_to_string(&path) {
        Ok(id) if crate::login_store::valid_id(&id) => Ok(id),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let id = crate::login_store::new_id();
            settings::write_text(&path, &id).map_err(|e| e.to_string())?;
            Ok(id)
        }
        _ => Err("The local device sync ID could not be read.".into()),
    }
}

fn device_label() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|host| !host.is_empty())
        .map(|host| host.chars().take(80).collect())
        .unwrap_or_else(|| std::env::consts::OS.to_owned())
}

fn checked_secret(slot: &str) -> Result<Option<String>, String> {
    secrets::load_checked(secrets::store(), crate::profile::current(), slot)
        .map_err(|_| "The OS secret store is unavailable.".into())
}


/// The key entries a sync looks at: the connections' in the file, and every connection key entry
/// named by the envelope, the last applied baseline or a snapshot (a connection another device
/// added, or one removed here), so a key is never seen as missing only because the file does not
/// name it. The second set holds the entries of connections the synced list has removed
/// (`connections`, the merged per-connection records, when Assistant sync is on here): those keys
/// count as removed, so the removal syncs and no key outlives its connection. A removal read from
/// an older build's whole list is not one of them (see `local::removes_key`).
fn key_slot_set<'a>(
    extra: impl Iterator<Item = &'a String>,
    connections: Option<&Items>,
) -> (Vec<String>, BTreeSet<String>) {
    let mut slots = config::key_slots();
    for slot in extra {
        if config::is_key_slot(slot) && !slots.contains(slot) { slots.push(slot.clone()); }
    }
    let removed = slots
        .iter()
        .filter(|slot| {
            local::key_connection(slot)
                .and_then(|id| connections?.get(&id))
                .is_some_and(local::removes_key)
        })
        .cloned()
        .collect();
    (slots, removed)
}

fn key_snapshot(slots: &[String], removed: &BTreeSet<String>) -> Result<Values, String> {
    let mut keys = Values::new();
    for slot in slots {
        if removed.contains(slot) {
            continue;
        }
        let slot = slot.as_str();
        if let Some(raw) = checked_secret(slot)? {
            keys.insert(slot.into(), json!(raw));
        }
    }
    Ok(keys)
}

fn persist_keys(
    before: &Values,
    items: &Items,
    baseline: &mut std::collections::BTreeMap<String, String>,
    hash: &dyn Fn(&Value) -> String,
    connections: Option<&Items>,
) -> Result<bool, String> {
    let _guard = config::SYNC_SETTINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // only connection key entries: never another secret
    let (slots, mut removed) = key_slot_set(
        items.keys().chain(before.keys()).chain(baseline.keys()),
        connections,
    );
    // a connection still in the file was edited here during the sync: its edit goes out next,
    // so its key stays
    let named = config::named_key_slots();
    removed.retain(|slot| !named.contains(slot));
    let mut current = key_snapshot(&slots, &removed)?;
    let mut changed = false;
    for slot in &slots {
        let slot = slot.as_str();
        if removed.contains(slot) {
            // the connection is gone: its key goes with it, whatever the envelope holds
            if checked_secret(slot)?.is_some() {
                secrets::delete(slot);
                if checked_secret(slot)?.is_some() {
                    return Err("Could not delete an AI API key from the OS secret store.".into());
                }
                changed = true;
            }
            baseline.remove(slot);
            continue;
        }
        if current.get(slot) != before.get(slot) {
            continue;
        }
        match items.get(slot).map(|r| &r.value) {
            Some(Some(value)) if current.get(slot) != Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or("The encrypted API key entry is invalid.")?;
                if !secrets::set(slot, raw) {
                    return Err("Could not write an AI API key to the OS secret store.".into());
                }
                current.insert(slot.into(), value.clone());
                changed = true;
            }
            Some(None) if current.contains_key(slot) => {
                secrets::delete(slot);
                if checked_secret(slot)?.is_some() {
                    return Err("Could not delete an AI API key from the OS secret store.".into());
                }
                current.remove(slot);
                changed = true;
            }
            _ => {}
        }
        if let Some(value) = current.get(slot) {
            baseline.insert(slot.into(), hash(value));
        } else {
            baseline.remove(slot);
        }
    }
    Ok(changed)
}

fn legacy(client: &Client, snapshot: &local::Snapshot) -> Result<Blocks<super::Record>, String> {
    use crate::settings_sync::Remote;
    let mail_account = &client.session_snapshot()["accounts"][&client.account];
    if !crate::settings_sync::supported(client) || mail_account["isPersonal"] != true {
        return Ok(Blocks::new());
    }
    match crate::settings_sync::fetch(client)?.remote {
        Remote::Nothing => Ok(Blocks::new()),
        Remote::Blob { settings, .. } => Ok(snapshot.migration(client, settings)),
        Remote::NotReady | Remote::Newer => {
            Err("The previous Inbox settings are incomplete or use a newer format.".into())
        }
    }
}

struct KeyPlan<'a> {
    envelope: crypto::Envelope,
    before: Values,
    items: Items,
    marker: String,
    remember: Option<&'a str>,
}

fn plan_keys<'a>(
    existing: Option<&crypto::Envelope>,
    operation: Option<&'a Passphrase>,
    stored: Option<&'a str>,
    login: &str,
    checkpoint: &mut Checkpoint,
    stamp: &Stamp,
    connections: Option<&Items>,
    revived: &BTreeSet<String>,
) -> Result<Option<KeyPlan<'a>>, String> {
    let pass = match operation {
        Some(Passphrase::Enter(pass)) => Some(pass.as_str()),
        _ => stored,
    };
    let Some(pass) = pass else {
        if operation.is_some() {
            return Err("Enter the current sync passphrase first.".into());
        }
        return Ok(None);
    };
    let mut items = match existing {
        Some(envelope) => envelope.open(pass)?,
        None => Items::new(),
    };
    let next = match operation {
        Some(Passphrase::Change(next)) => next.as_str(),
        _ => pass,
    };
    let rotate = matches!(operation, Some(Passphrase::Change(_)));
    if next.len() > 512 || ((existing.is_none() || rotate) && next.chars().count() < 12) {
        return Err("Use a passphrase of at least 12 characters and at most 512 bytes.".into());
    }
    let marker_slot = format!("device-sync-key-fingerprints/{login}");
    let marker = match checked_secret(&marker_slot)? {
        Some(value) => value,
        None => {
            let value = URL_SAFE_NO_PAD.encode(crypto::random::<32>()?);
            if !secrets::set(&marker_slot, &value) {
                return Err(
                    "The OS secret store could not save the sync key fingerprint seed.".into(),
                );
            }
            value
        }
    };
    let before = {
        let _guard = config::SYNC_SETTINGS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (slots, removed) = key_slot_set(
            items.keys().chain(checkpoint.applied.get(KEY_BLOCK).into_iter().flat_map(|b| b.keys())),
            connections,
        );
        key_snapshot(&slots, &removed)?
    };
    let old = items.clone();
    let edits = checkpoint.edits(KEY_BLOCK, &before, stamp, &|value| {
        secret_digest(&marker, value)
    });
    let first_contact = checkpoint.applied.get(KEY_BLOCK).is_none();
    merge_items(&mut items, &edits);
    keep_revived_keys(&mut items, &old, &before, revived, stamp);
    keep_keys_of_unremoved(&mut items, &old, &edits, connections, &config::named_key_slots());
    keep_live_connection_keys(&mut items, &before, connections, stamp);
    if first_contact {
        keep_local_keys_on_first_contact(&mut items, &before, stamp);
    }
    let envelope = match existing {
        Some(existing) if !rotate && items == old => existing.clone(),
        _ => crypto::Envelope::seal(&items, next)?,
    };
    Ok(Some(KeyPlan {
        envelope,
        before,
        items,
        marker,
        remember: operation.map(|_| next),
    }))
}

/// On first contact a connection that still exists here is not removed by a tombstone this device
/// never saw (another install removed the same migrated id before the devices met): the local
/// record is re-stamped so it wins and goes out, like its key (`keep_local_keys_on_first_contact`).
fn keep_local_connections_on_first_contact(records: &mut Items, local: &Items, stamp: &Stamp) {
    for (id, edit) in local {
        if edit.value.is_some() && records.get(id).is_some_and(|record| record.value.is_none()) {
            records.insert(
                id.clone(),
                super::Record { stamp: stamp.clone(), value: edit.value.clone() },
            );
        }
    }
}

/// On first contact this device never agreed to the envelope's key tombstones: a removal made
/// elsewhere before the devices met (two installs migrated to the same fixed connection ids) must
/// not delete a key held here. The local key goes out instead. A connection removed here or
/// elsewhere still loses its key through the connection block (`persist_keys`).
fn keep_local_keys_on_first_contact(items: &mut Items, before: &Values, stamp: &Stamp) {
    for (slot, value) in before {
        if items.get(slot).is_some_and(|record| record.value.is_none()) {
            items.insert(
                slot.clone(),
                super::Record { stamp: stamp.clone(), value: Some(value.clone()) },
            );
        }
    }
}

/// A connection whose removal lost to an edit (see `local::revived_connections`) keeps its key:
/// the removal's key tombstone gives way to the envelope's live key, or to this device's.
fn keep_revived_keys(
    items: &mut Items,
    old: &Items,
    before: &Values,
    revived: &BTreeSet<String>,
    stamp: &Stamp,
) {
    let slots: BTreeSet<String> = old.keys().chain(before.keys()).cloned().collect();
    for slot in slots {
        if !local::key_connection(&slot).is_some_and(|id| revived.contains(&id))
            || items.get(&slot).is_some_and(|record| record.value.is_some())
        {
            continue;
        }
        if let Some(record) = old.get(&slot).filter(|record| record.value.is_some()) {
            items.insert(slot, record.clone());
        } else if let Some(value) = before.get(&slot) {
            items.insert(
                slot,
                super::Record {
                    stamp: stamp.clone(),
                    value: Some(value.clone()),
                },
            );
        }
    }
}

/// This device's key tombstone for a connection it no longer names (it removed it) gives way
/// when the connection is live after this sync: the removal did not happen everywhere, so the key
/// stays. A key cleared on a connection still named here is a real key removal and goes out.
fn keep_keys_of_unremoved(
    items: &mut Items,
    old: &Items,
    edits: &Items,
    connections: Option<&Items>,
    named: &[String],
) {
    for (slot, edit) in edits {
        let live = local::key_connection(slot)
            .and_then(|id| connections?.get(&id))
            .is_some_and(|record| record.value.is_some());
        if edit.value.is_some() || !live || named.contains(slot) {
            continue;
        }
        match old.get(slot) {
            Some(record) => items.insert(slot.clone(), record.clone()),
            None => items.remove(slot),
        };
    }
}

/// A key tombstone older than its connection's live record does not apply (the connection was
/// edited after the removal that sent it, also when keys were locked here at the time): this
/// device's key goes out instead.
fn keep_live_connection_keys(
    items: &mut Items,
    before: &Values,
    connections: Option<&Items>,
    stamp: &Stamp,
) {
    for (slot, value) in before {
        let Some(tombstone) = items.get(slot).filter(|record| record.value.is_none()) else {
            continue;
        };
        let live = local::key_connection(slot)
            .and_then(|id| connections?.get(&id))
            .is_some_and(|record| record.value.is_some() && record.stamp > tombstone.stamp);
        if live {
            items.insert(
                slot.clone(),
                super::Record {
                    stamp: stamp.clone(),
                    value: Some(value.clone()),
                },
            );
        }
    }
}

fn sync(
    client: &Client,
    operation: Option<&Passphrase>,
    reupload: bool,
) -> Result<(Status, Vec<String>), String> {
    let result = sync_inner(client, operation, reupload);
    MISSING.store(
        matches!(&result, Err(note) if note == MISSING_NOTE),
        std::sync::atomic::Ordering::Relaxed,
    );
    result
}

fn sync_inner(
    client: &Client,
    operation: Option<&Passphrase>,
    reupload: bool,
) -> Result<(Status, Vec<String>), String> {
    if !is_selected(client) {
        return Err("The sync account changed.".into());
    }
    let handoff = (!crate::settings_sync::migrated())
        .then(crate::settings_sync::begin_handoff)
        .transpose()?;
    let dir = crate::login_data_dir(client.login_key())
        .ok_or("The sync account has no local data folder.")?;
    let path = dir.join("device-sync-checkpoint.json");
    if reupload && remote::read(client)?.is_some_and(|copy| copy.document.is_none()) {
        // confirmed: start over as a first contact, so every local value is uploaded
        let _ = std::fs::remove_file(&path);
    }
    let mut checkpoint = read_checkpoint(&path)?;
    let device = device_id()?;
    let stamp = Stamp(
        now().max(checkpoint.clock.saturating_add(1)),
        device.clone(),
    );
    let prefs = Settings::load();
    let keys_allowed = !local::blocked(&prefs, KEY_BLOCK);
    if keys_allowed || !local::blocked(&prefs, "assistant") {
        config::ensure_sync_v2()?;
    }
    let snapshot = local::Snapshot::read(client)?;
    // without its baseline the connections' edits wait for the document (see the loop)
    let mut carry = snapshot.needs_connection_baseline(&checkpoint.applied);
    let pending_inbox = handoff
        .as_ref()
        .map_or_else(Vec::new, |handoff| handoff.pending_local(client));
    let mut migration_warnings: Vec<String> = handoff
        .as_ref()
        .and_then(|handoff| handoff.flush_error.clone())
        .into_iter()
        .collect();
    let mut chat_note = false;
    let mut edits = Blocks::new();
    let connections_first_contact = !checkpoint.applied.contains_key(local::CONNECTION_ITEMS);
    for (block, values) in &snapshot.values {
        if carry && block == local::CONNECTION_ITEMS {
            continue;
        }
        let edited = match snapshot.search_order(block) {
            Some(order) => checkpoint.search_edits(block, values, &order, &stamp),
            None => checkpoint.edits(block, values, &stamp, &value_digest),
        };
        if !edited.is_empty() {
            edits.insert(block.clone(), edited);
        }
    }
    checkpoint.clock = edits
        .values()
        .flat_map(|items| items.values())
        .map(|record| record.stamp.0)
        .fold(stamp.0, i64::max);
    write_checkpoint(&path, &checkpoint)?;
    if !keys_allowed && operation.is_some() {
        return Err(KEYS_OVERRIDE.into());
    }
    let pass_slot = format!("device-sync-passphrase/{}", client.login_key());
    let stored = keys_allowed
        .then(|| checked_secret(&pass_slot).ok().flatten())
        .flatten()
        .map(Zeroizing::new);
    let mut imported = None;
    for _ in 0..5 {
        let Some(copy) = remote::read(client)? else {
            continue;
        };
        let mut merged = copy.document.clone().unwrap_or_default();
        if copy.document.is_none() {
            if !checkpoint.applied.is_empty() {
                return Err(MISSING_NOTE.into());
            }
            if imported.is_none() {
                imported = Some(match &handoff {
                    Some(handoff) if handoff.uses_inbox() => {
                        if !handoff.still_current() {
                            return Err("Inbox settings changed during Files migration.".into());
                        }
                        match legacy(client, &snapshot) {
                            Err(error) if handoff.flush_error.is_some() || !pending_inbox.is_empty() => {
                                let message = format!(
                                    "Could not read Inbox settings during migration: {error}"
                                );
                                crate::settings_sync::log_handoff_error(&message);
                                migration_warnings.push(message);
                                Blocks::new()
                            }
                            result => result?,
                        }
                    }
                    _ => Blocks::new(),
                });
            }
            merged.items = imported.clone().unwrap_or_default();
        }
        if std::mem::take(&mut carry) {
            snapshot.carry_connection_baseline(
                &mut checkpoint.applied,
                &merged.items,
                merged.devices.get(&device).map(|entry| entry.last_sync),
            );
            let edited = checkpoint.edits(
                local::CONNECTION_ITEMS,
                &snapshot.values[local::CONNECTION_ITEMS],
                &stamp,
                &value_digest,
            );
            if !edited.is_empty() {
                edits.insert(local::CONNECTION_ITEMS.into(), edited);
            }
        }
        snapshot.reconcile_connections(&mut merged.items);
        let remote_connections = merged.items.get(local::CONNECTION_ITEMS).cloned();
        for (name, items) in &edits {
            merge_items(merged.items.entry(name.clone()).or_default(), items);
        }
        if connections_first_contact {
            if let (Some(local), Some(records)) = (
                edits.get(local::CONNECTION_ITEMS),
                merged.items.get_mut(local::CONNECTION_ITEMS),
            ) {
                keep_local_connections_on_first_contact(records, local, &stamp);
            }
        }
        snapshot.merge_pending_inbox(&pending_inbox, &mut merged.items, &stamp);
        snapshot.compact(&mut merged.items);
        if local::cap_chat(&mut merged.items) > 0 && !chat_note {
            chat_note = true;
            migration_warnings.push(CHAT_NOTE.into());
        }
        snapshot.publish_connections(&mut merged.items);
        let revived = local::revived_connections(
            remote_connections.as_ref(),
            edits.get(local::CONNECTION_ITEMS),
            &merged.items,
        );
        let assistant_synced = !local::blocked(&prefs, "assistant");
        let connections = assistant_synced
            .then(|| merged.items.get(local::CONNECTION_ITEMS))
            .flatten();

        let planned = if keys_allowed {
            plan_keys(
                merged.keys.as_ref(),
                operation,
                stored.as_ref().map(|pass| pass.as_str()),
                client.login_key(),
                &mut checkpoint,
                &stamp,
                connections,
                &revived,
            )
        } else {
            Ok(None)
        };
        let (key_plan, mut key_error) = match planned {
            Ok(plan) => (plan, None),
            Err(error) => (None, Some(error)),
        };
        if let Some(plan) = &key_plan {
            merged.keys = Some(plan.envelope.clone());
        }
        // Reject any public block containing a configured credential, including text copied into
        // a synced preference, saved prompt or history. Provider keys travel only in the envelope.
        let keys = config::configured_keys();
        let redactor = crate::assistant::redact::Redactor::new(keys.iter().map(String::as_str));
        if merged.items.iter().any(|(block, items)| {
            redactor.contains_key(block)
                || items.iter().any(|(item, record)| {
                    redactor.contains_key(item)
                        || record
                            .value
                            .as_ref()
                            .is_some_and(|value| redactor.contains_in_json(value))
                })
        }) {
            return Err("A synced field contains an AI API key. Remove that key from the field before syncing.".into());
        }

        let content_changed = copy
            .document
            .as_ref()
            .is_none_or(|remote| remote.items != merged.items || remote.keys != merged.keys);
        let elapsed = merged
            .devices
            .get(&device)
            .is_none_or(|entry| now().saturating_sub(entry.last_sync) >= HEARTBEAT_MS);
        if content_changed || elapsed {
            merged.devices.insert(
                device.clone(),
                Device {
                    label: device_label(),
                    last_sync: now(),
                },
            );
        }
        write_checkpoint(&path, &checkpoint)?;
        let current = || {
            let current = Settings::load();
            is_selected(client)
                && handoff
                    .as_ref()
                    .is_none_or(|handoff| handoff.still_current())
                && super::SECTIONS.iter().all(|(section, _)| {
                    local::blocked(&current, section) == local::blocked(&prefs, section)
                })
        };
        if !current() {
            return Err("The sync account or section selection changed.".into());
        }
        if (content_changed || elapsed) && !remote::write(client, &copy, &merged, current)? {
            continue;
        }
        // An edit made while the first copy was being uploaded is newer than the snapshot.
        // If local apply skips that block, its next diff still has a baseline to compare with.
        snapshot.record_first_contact(&mut checkpoint.applied);
        checkpoint.landing.extend(snapshot.landing(&merged.items));
        if let Some(plan) = &key_plan {
            let hashes = plan
                .items
                .iter()
                .filter_map(|(slot, item)| {
                    Some((
                        slot.clone(),
                        secret_digest(&plan.marker, item.value.as_ref()?),
                    ))
                })
                .collect();
            checkpoint.landing.insert(KEY_BLOCK.into(), hashes);
        }
        write_checkpoint(&path, &checkpoint)?;
        if let Some(handoff) = &handoff {
            if !handoff.complete() {
                return Err("Could not save the Inbox sync migration locally.".into());
            }
        }
        if let Some(pass) = key_plan.as_ref().and_then(|plan| plan.remember) {
            if !secrets::set(&pass_slot, pass) {
                key_error =
                    Some("Could not remember the passphrase in the OS secret store.".into());
            }
        }
        let (applied, mut changes) = snapshot.apply(client, &merged.items)?;
        for (block, values) in applied {
            checkpoint.pending.remove(&block);
            checkpoint.landing.remove(&block);
            checkpoint.applied.insert(block, values);
        }
        let locked = merged.keys.is_some() && key_plan.is_none();
        let keys_ready = key_plan.is_some();
        if let Some(KeyPlan {
            before,
            items,
            marker,
            ..
        }) = key_plan
        {
            let baseline = checkpoint.applied.entry(KEY_BLOCK.into()).or_default();
            let connections = assistant_synced
                .then(|| merged.items.get(local::CONNECTION_ITEMS))
                .flatten();
            match persist_keys(&before, &items, baseline, &|value| {
                secret_digest(&marker, value)
            }, connections) {
                Ok(changed) => {
                    checkpoint.pending.remove(KEY_BLOCK);
                    checkpoint.landing.remove(KEY_BLOCK);
                    checkpoint.clock = checkpoint
                        .clock
                        .max(items.values().map(|r| r.stamp.0).max().unwrap_or_default());
                    if operation.is_some() || changed {
                        changes.push("deviceSync.keys".into());
                    }
                }
                Err(error) => key_error = Some(error),
            }
        }
        checkpoint.clock = checkpoint.clock.max(
            merged
                .items
                .values()
                .flat_map(|items| items.values())
                .map(|r| r.stamp.0)
                .max()
                .unwrap_or_default(),
        );
        write_checkpoint(&path, &checkpoint)?;
        let devices = merged
            .devices
            .values()
            .map(|device| (device.label.clone(), device.last_sync))
            .collect();
        let keys_locked = locked || key_error.is_some();
        let keys_ready = keys_ready && key_error.is_none();
        let mut note = match key_error {
            Some(error) => {
                format!("Preferences synced. AI API keys are locked or unavailable. {error}")
            }
            None if locked => "Preferences synced. AI API keys are locked.".into(),
            None => "Synced with your Files.".into(),
        };
        for warning in migration_warnings {
            note.push('\n');
            note.push_str(&warning);
        }
        return Ok((
            Status {
                note,
                devices,
                keys_locked,
                keys_ready,
            },
            changes,
        ));
    }
    Err("Files changed during sync. Your edits are queued for the next sync.".into())
}

fn secret_digest(marker: &str, value: &Value) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, marker.as_bytes());
    URL_SAFE_NO_PAD.encode(ring::hmac::sign(&key, value.to_string().as_bytes()).as_ref())
}

#[test]
fn inbox_handoff_carries_pending_edits_when_disabled_or_rejected() {
    use super::{Document, Record};
    use crate::{files::CAP, settings_sync};

    let _files = settings::TEST_FILES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for (disabled, existing) in [(true, false), (true, true), (false, false), (false, true)] {
        let _scope = settings::CacheScope::new();
        let mut prefs = Settings::with_prefs(
            json!({
                "settingsSyncDisabled": disabled, "deviceSync.enabled": true,
                "deviceSync.only.keys": true, "deviceSync.only.assistant": true,
                "theme": "dark", "density": "compact",
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        let stored = Arc::new(Mutex::new(None::<Document>));
        let capture = stored.clone();
        let mut cloud = Document::default();
        let future = now() + 60_000;
        for (key, value) in [
            ("theme", "dark"),
            ("density", "compact"),
            ("fontSize", "large"),
        ] {
            cloud
                .items
                .entry(format!("preferences/{key}"))
                .or_default()
                .insert(
                    String::new(),
                    Record {
                        stamp: Stamp(future, "another-device".into()),
                        value: Some(json!(value)),
                    },
                );
        }
        let bytes = String::from_utf8(cloud.encode().unwrap()).unwrap();
        let inbox_copy = |theme, time, generation| {
            let prefs = json!({"theme":theme, "density":"compact", "fontSize":"large"});
            let (parts, manifest) = settings_sync::encode(prefs.as_object().unwrap(), time, generation).unwrap();
            let mut metadata: serde_json::Map<_, _> = parts.into_iter().collect();
            metadata.insert("org.barbican.settings.manifest".into(), manifest);
            metadata
        };
        let initial = inbox_copy("dark", "2026-11-25T10:00:00.000Z", "aaa");
        // A newer Inbox edit can replace the local value during legacy push preparation.
        let future_inbox = chrono::DateTime::from_timestamp_millis(future).unwrap().to_rfc3339();
        let changed = inbox_copy("system", &future_inbox, "bbb");
        let inbox_changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let changed_for_server = inbox_changed.clone();
        let mut client = Client::fake(
            "https://files.example.test",
            "personal",
            &[CAP, "urn:ietf:params:jmap:metadata"],
            move |calls| {
                Ok(calls.as_array().unwrap().iter().map(|call| {
                let method = call[0].as_str().unwrap();
                let answer = match method {
                    "Mailbox/get" if !disabled => {
                        let metadata = if changed_for_server.load(std::sync::atomic::Ordering::Relaxed) { &changed } else { &initial };
                        json!({"state":"mail", "list":[{"id":"inbox", "role":"inbox", "metadata":metadata}]})
                    }
                    "Mailbox/set" if !disabled => {
                        assert_eq!(Settings::load().prefs["theme"], "light", "Inbox preparation must leave the local edit intact");
                        json!({"notUpdated":{"inbox":{
                            "type":"invalidProperties", "description":"Namespace values must be objects."
                        }}})
                    }
                    "FileNode/get" => {
                        let list = if existing && call[1]["ids"] == json!(["sync"]) {
                            json!([{"id":"sync", "name":remote::NAME, "parentId":null, "@type":"File", "blobId":"old", "size":bytes.len()}])
                        } else { json!([]) };
                        json!({"accountId":"personal", "state":"current", "list":list})
                    }
                    "FileNode/query" if existing => json!({"ids":["sync"], "total":1}),
                    "FileNode/query" => json!({"ids":[], "total":0}),
                    "blob/download" if existing => json!({"text":bytes}),
                    "blob/upload" => {
                        let text = call[1]["text"].as_str().unwrap();
                        *capture.lock().unwrap() = Some(Document::decode(text.as_bytes()).unwrap());
                        json!({"blobId":"uploaded"})
                    }
                    "FileNode/set" => {
                        assert_eq!(call[1]["ifInState"], "current");
                        if existing {
                            assert_eq!(call[1]["update"]["sync"]["blobId"], "uploaded");
                            json!({"updated":{"sync":null}})
                        } else {
                            assert_eq!(call[1]["create"]["sync"]["blobId"], "uploaded");
                            json!({"created":{"sync":{"id":"sync"}}})
                        }
                    }
                    _ => panic!("Unexpected {method} request with Inbox sync disabled"),
                };
                json!([method, answer, call[2]])
            }).collect())
            },
        );
        client.bind_login(
            client
                .login_descriptor("https://files.example.test", "")
                .new(),
            false,
        );
        let mut session = client.session_snapshot();
        session["primaryAccounts"][CAP] = json!("personal");
        session["accounts"]["personal"] = json!({"isPersonal":true, "isReadOnly":false,
            "accountCapabilities":{CAP:{"supportedNodeTypes":["File"]}}});
        client.set_live_session(session);
        let client = Arc::new(client);
        prefs.remember(ACCOUNT, json!(client.login_key()));
        let prior = ACTIVE.lock().unwrap().replace(client.clone());
        settings_sync::begin_for_migration_test(client.clone());
        prefs = Settings::load();
        prefs.prefs.remove("density");
        prefs.remember("theme", json!("light"));
        settings::sync_saved(&prefs.prefs);
        inbox_changed.store(true, std::sync::atomic::Ordering::Relaxed);

        let (status, _) = sync(&client, None, false).unwrap_or_else(|error| panic!("Files migration failed: {error}"));
        assert_eq!(status.note.contains("Namespace values must be objects."), !disabled);
        let document = stored
            .lock()
            .unwrap()
            .take()
            .expect("Files sync wrote the local edits");
        let theme = &document.items["preferences/theme"][""];
        assert_eq!(theme.value, Some(json!("light")));
        assert!(document.items["preferences/density"][""].value.is_none());
        if existing {
            assert!(theme.stamp.0 > future);
        }
        if existing || !disabled {
            assert_eq!(
                document.items["preferences/fontSize"][""].value,
                Some(json!("large"))
            );
        }
        assert!(settings_sync::migrated());
        assert_eq!(Settings::load().prefs["theme"], "light");
        assert!(!Settings::load().prefs.contains_key("density"));
        settings_sync::stop();
        *ACTIVE.lock().unwrap() = prior;
    }
}

#[cfg(test)]
mod connection_key_tests {
    use super::*;
    use crate::device_sync::{Checkpoint, Record};

    fn record(value: Option<&str>) -> Record {
        Record { stamp: Stamp(1, "other-device".into()), value: value.map(|v| json!(v)) }
    }

    #[test]
    fn first_contact_keeps_a_local_connection_and_key_another_install_removed() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_file(crate::config_dir().join("settings.json"));
        let slot = "ai-cfirst1-key";
        let id = local::key_connection(slot).unwrap();
        let hash = |v: &Value| v.to_string();
        let key = json!(r#"{"key":"sk-stored-first","origin":"https://x.test"}"#);
        assert!(secrets::set(slot, key.as_str().unwrap()));
        let stamp = Stamp(50, "here".into());
        // the document: the other install removed the connection and its key
        let mut conns = Items::from([(id.clone(), record(None))]);
        let envelope = Items::from([(slot.to_string(), record(None))]);
        // first contact: this device's connection edit carries the default stamp and loses
        let local_edit = Items::from([(id.clone(), Record { stamp: Stamp::default(), value: Some(json!({"id": "x"})) })]);
        merge_items(&mut conns, &local_edit);
        assert_eq!(conns[&id].value, None, "without the guard the tombstone wins");
        keep_local_connections_on_first_contact(&mut conns, &local_edit, &stamp);
        assert_eq!(conns[&id], Record { stamp: stamp.clone(), value: Some(json!({"id": "x"})) });
        // the key plan: no baseline, the local key is read and wins over the key tombstone
        let mut checkpoint = Checkpoint::default();
        let (slots, removed) = key_slot_set(envelope.keys(), Some(&conns));
        assert!(!removed.contains(slot), "the connection is live");
        let before = key_snapshot(&slots, &removed).unwrap();
        assert_eq!(before.get(slot), Some(&key));
        let mut items = envelope.clone();
        merge_items(&mut items, &checkpoint.edits(KEY_BLOCK, &before, &stamp, &hash));
        keep_local_keys_on_first_contact(&mut items, &before, &stamp);
        assert_eq!(items[slot].value, Some(key.clone()));
        let mut baseline = std::collections::BTreeMap::new();
        persist_keys(&before, &items, &mut baseline, &hash, Some(&conns)).unwrap();
        assert_eq!(secrets::get(slot).map(|v| json!(v)), Some(key), "the local key survives");
        secrets::delete(slot);
    }

    #[test]
    fn first_contact_tombstone_does_not_delete_a_local_key() {
        let slot = "ai-openai-key";
        let stamp = Stamp(5, "here".into());
        let mut items = Items::from([
            (slot.to_string(), record(None)),
            ("ai-gone-key".to_string(), record(None)),
        ]);
        let before = Values::from_iter([(slot.to_string(), json!("local"))]);
        keep_local_keys_on_first_contact(&mut items, &before, &stamp);
        assert_eq!(items[slot].value, Some(json!("local")), "the local key wins over the tombstone");
        assert_eq!(items[slot].stamp, stamp);
        assert_eq!(items["ai-gone-key"].value, None, "a tombstone with no local key stays");
    }

    #[test]
    fn keys_of_connections_the_file_does_not_name_are_written_kept_and_deleted() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_file(crate::config_dir().join("settings.json"));
        let (added, removed) = ("ai-c0a1b2c3d-key", "ai-c4e5f6a7b-key");
        secrets::delete(added);
        assert!(secrets::set(removed, r#"{"key":"sk-stored-removed","origin":"https://x.test"}"#));
        let hash = |v: &Value| v.to_string();
        // the last sync applied both; this device has only the removed one
        let mut baseline = std::collections::BTreeMap::from([(removed.to_string(), "old".to_string())]);
        let (slots, removed_slots) = key_slot_set(baseline.keys(), None);
        let before = key_snapshot(&slots, &removed_slots).unwrap();
        assert!(before.contains_key(removed), "a baseline entry is read though the file does not name it");
        // another device added one connection (M3) and removed another (M2); neither is in the file
        let items = Items::from([
            (added.to_string(), record(Some(r#"{"key":"sk-stored-added","origin":"https://y.test"}"#))),
            (removed.to_string(), record(None)),
            ("admin-key".to_string(), record(Some("not a connection key"))),
        ]);
        assert!(persist_keys(&before, &items, &mut baseline, &hash, None).unwrap());
        assert!(secrets::get(added).is_some(), "a synced connection's key is written");
        assert_eq!(secrets::get(removed), None, "a connection removed elsewhere loses its key here");
        assert_eq!(secrets::get("admin-key"), None, "only connection key entries are written");
        assert!(baseline.contains_key(added) && !baseline.contains_key(removed));
        // the next snapshot still sees the received key, so it is not synced back as deleted
        let (slots, removed_slots) = key_slot_set(baseline.keys(), None);
        let next = key_snapshot(&slots, &removed_slots).unwrap();
        assert!(next.contains_key(added));
        secrets::delete(added);
    }

    /// The per-connection records: `kept` live, `gone` removed.
    fn connections(kept: &str, gone: &str) -> Items {
        let id = |slot: &str| local::key_connection(slot).unwrap();
        Items::from([
            (id(kept), Record { stamp: Stamp(30, "b".into()), value: Some(json!({"id": "x"})) }),
            (id(gone), Record { stamp: Stamp(30, "a".into()), value: None }),
        ])
    }

    #[test]
    fn a_key_tombstone_from_a_removal_here_spares_a_connection_live_after_the_sync() {
        let (kept, gone) = ("ai-ckept1-key", "ai-cgone1-key");
        let conns = connections(kept, gone);
        let live = record(Some("envelope key"));
        let old = Items::from([(kept.to_string(), live.clone())]);
        let tombstone = |slot: &str| Items::from([(slot.to_string(), Record { stamp: Stamp(40, "here".into()), value: None })]);
        // removed here, live after the sync: the envelope's key stays
        let mut items = tombstone(kept);
        keep_keys_of_unremoved(&mut items, &old, &tombstone(kept), Some(&conns), &[]);
        assert_eq!(items[kept], live);
        // a key cleared on a connection still named here goes out
        let mut items = tombstone(kept);
        keep_keys_of_unremoved(&mut items, &old, &tombstone(kept), Some(&conns), &[kept.to_string()]);
        assert_eq!(items[kept].value, None);
        // the connection is removed too: the key goes with it
        let mut items = tombstone(gone);
        keep_keys_of_unremoved(&mut items, &Items::new(), &tombstone(gone), Some(&conns), &[]);
        assert_eq!(items[gone].value, None);
    }

    #[test]
    fn a_synced_key_follows_its_connection() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_file(crate::config_dir().join("settings.json"));
        let (kept, gone) = ("ai-ckept1-key", "ai-cgone1-key");
        let conns = connections(kept, gone);
        let hash = |v: &Value| v.to_string();
        let key = |k: &str| json!(format!(r#"{{"key":"{k}","origin":"https://x.test"}}"#));

        // A connection removed in the synced list: its key here counts as removed, so the next
        // edit is a tombstone, and the key is deleted though the envelope still holds it.
        assert!(secrets::set(gone, key("sk-stored-gone").as_str().unwrap()));
        let mut checkpoint = Checkpoint::default();
        checkpoint.applied.insert(KEY_BLOCK.into(), [(gone.to_string(), "old".to_string())].into());
        let (slots, removed) = key_slot_set(checkpoint.applied[KEY_BLOCK].keys(), Some(&conns));
        assert!(removed.contains(gone) && !removed.contains(kept));
        let before = key_snapshot(&slots, &removed).unwrap();
        assert!(!before.contains_key(gone));
        let edits = checkpoint.edits(KEY_BLOCK, &before, &Stamp(40, "here".into()), &hash);
        assert_eq!(edits[gone].value, None, "the removal syncs");
        let envelope = Items::from([(gone.to_string(), record(Some(key("sk-stored-gone").as_str().unwrap())))]);
        let mut baseline = checkpoint.applied[KEY_BLOCK].clone();
        assert!(persist_keys(&before, &envelope, &mut baseline, &hash, Some(&conns)).unwrap());
        assert_eq!(secrets::get(gone), None, "no key outlives its connection");
        assert!(!baseline.contains_key(gone));

        // A removal that lost to an edit (see `local::revived_connections`): the key stays.
        let revived = BTreeSet::from([local::key_connection(kept).unwrap()]);
        let stamp = Stamp(50, "here".into());
        // here the edit won over the document's removal: this device's key goes out again
        let old = Items::from([(kept.to_string(), Record { stamp: Stamp(20, "a".into()), value: None })]);
        let mut items = old.clone();
        let here = Values::from([(kept.to_string(), key("sk-stored-kept"))]);
        keep_revived_keys(&mut items, &old, &here, &revived, &stamp);
        assert_eq!(items[kept], Record { stamp: stamp.clone(), value: Some(key("sk-stored-kept")) });
        // here the removal lost: its key tombstone gives way to the envelope's key, which lands
        let old = Items::from([(kept.to_string(), record(Some(key("sk-stored-kept").as_str().unwrap())))]);
        let mut items = Items::from([(kept.to_string(), Record { stamp: Stamp(25, "here".into()), value: None })]);
        keep_revived_keys(&mut items, &old, &Values::new(), &revived, &stamp);
        assert_eq!(items[kept], old[kept]);
        secrets::delete(kept);
        let mut baseline = std::collections::BTreeMap::from([(kept.to_string(), "old".to_string())]);
        assert!(persist_keys(&Values::new(), &items, &mut baseline, &hash, Some(&conns)).unwrap());
        assert!(secrets::get(kept).is_some(), "the kept connection has its key");
        // a removal that did not lose is left alone
        let mut items = Items::from([(gone.to_string(), Record { stamp: Stamp(25, "here".into()), value: None })]);
        keep_revived_keys(&mut items, &envelope, &Values::new(), &revived, &stamp);
        assert_eq!(items[gone].value, None);
        secrets::delete(kept);
    }
}

/// Two or three installations of this build taking turns against one fake Files account, each
/// with its own settings.json, connection keys, checkpoint and device ID: `sync` end to end.
#[cfg(test)]
mod real_sync_tests {
    use super::*;
    use crate::{device_sync::Document, files::CAP};

    const SLOTS: [&str; 4] = ["ai-ca-key", "ai-cb-key", "ai-cc-key", "ai-cd-key"];
    const SECTIONS_OFF: [&str; 6] = ["preferences", "mail", "calendar", "history", "search", "compose"];

    #[derive(Default)]
    struct Cloud {
        state: u64,
        text: Option<String>,
        upload: Option<String>,
        /// Runs once when the next write arrives: an edit made during a sync.
        during_write: Option<Box<dyn FnOnce() + Send>>,
        /// The next write is refused with a method-level `stateMismatch`, as Stalwart does when
        /// another Files write landed first (H6).
        refuse_next: bool,
    }

    pub(super) struct World {
        pub(super) client: Arc<Client>,
        cloud: Arc<Mutex<Cloud>>,
        prior: Option<Arc<Client>>,
        _scope: settings::CacheScope,
    }

    impl World {
        pub(super) fn new() -> World {
            let scope = settings::CacheScope::new();
            let cloud = Arc::new(Mutex::new(Cloud::default()));
            let files = cloud.clone();
            let mut client = Client::fake("https://files.example.test", "personal", &[CAP], move |calls| {
                let mut cloud = files.lock().unwrap();
                Ok(calls.as_array().unwrap().iter().map(|call| {
                    let method = call[0].as_str().unwrap();
                    let exists = cloud.text.is_some();
                    let answer = match method {
                        "FileNode/get" => {
                            let list = match &cloud.text {
                                Some(text) if call[1]["ids"] == json!(["sync"]) => json!([{"id": "sync", "name": remote::NAME,
                                    "parentId": null, "@type": "File", "blobId": "current", "size": text.len()}]),
                                _ => json!([]),
                            };
                            json!({"accountId": "personal", "state": format!("s{}", cloud.state), "list": list})
                        }
                        "FileNode/query" if exists => json!({"ids": ["sync"], "total": 1}),
                        "FileNode/query" => json!({"ids": [], "total": 0}),
                        "blob/download" => json!({"text": cloud.text.clone().unwrap()}),
                        "blob/upload" => {
                            cloud.upload = Some(call[1]["text"].as_str().unwrap().into());
                            json!({"blobId": "uploaded"})
                        }
                        "FileNode/set" if cloud.refuse_next => {
                            cloud.refuse_next = false;
                            cloud.state += 1;
                            return json!(["error", {"type": "stateMismatch"}, call[2]]);
                        }
                        "FileNode/set" => {
                            if let Some(edit) = cloud.during_write.take() {
                                edit();
                            }
                            assert_eq!(call[1]["ifInState"], format!("s{}", cloud.state));
                            cloud.text = cloud.upload.take();
                            cloud.state += 1;
                            if exists { json!({"updated": {"sync": null}}) } else { json!({"created": {"sync": {"id": "sync"}}}) }
                        }
                        _ => panic!("unexpected {method}"),
                    };
                    json!([method, answer, call[2]])
                }).collect())
            });
            client.bind_login(client.login_descriptor("https://files.example.test", "").new(), false);
            let mut session = client.session_snapshot();
            session["primaryAccounts"][CAP] = json!("personal");
            session["accounts"]["personal"] = json!({"isPersonal": true, "isReadOnly": false,
                "accountCapabilities": {CAP: {"supportedNodeTypes": ["File"]}}});
            client.set_live_session(session);
            let client = Arc::new(client);
            let mut prefs = json!({"deviceSync.enabled": true, "deviceSync.migrated": true, (ACCOUNT): client.login_key()});
            for section in SECTIONS_OFF {
                prefs[format!("deviceSync.only.{section}")] = json!(true);
            }
            let prefs = Settings::with_prefs(prefs.as_object().unwrap().clone());
            prefs.save();
            assert!(secrets::set(&format!("device-sync-passphrase/{}", client.login_key()), "a long test passphrase"));
            let prior = ACTIVE.lock().unwrap().replace(client.clone());
            World { client, cloud, prior, _scope: scope }
        }

        /// `edit` runs while the next sync's write is on its way.
        pub(super) fn during_next_write(&self, edit: impl FnOnce() + Send + 'static) {
            self.cloud.lock().unwrap().during_write = Some(Box::new(edit));
        }

        pub(super) fn document(&self) -> Document {
            Document::decode(self.cloud.lock().unwrap().text.as_ref().unwrap().as_bytes()).unwrap()
        }

        pub(super) fn set_document(&self, document: &Document) {
            let mut cloud = self.cloud.lock().unwrap();
            cloud.text = Some(String::from_utf8(document.encode().unwrap()).unwrap());
            cloud.state += 1;
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            *ACTIVE.lock().unwrap() = self.prior.take();
            secrets::delete(&format!("device-sync-passphrase/{}", self.client.login_key()));
            secrets::delete(&format!("device-sync-key-fingerprints/{}", self.client.login_key()));
            for slot in SLOTS {
                secrets::delete(slot);
            }
        }
    }

    pub(super) fn conn(id: &str, name: &str) -> Value {
        json!({"id": id, "type": "openai", "name": name, "model": "m", "enabled": true,
            "preset": "custom", "baseUrl": "https://ai.example.test/v1"})
    }

    pub(super) fn key(id: &str) -> String {
        json!({"key": format!("sk-test-{id}-0123456789abcdef"), "origin": "https://ai.example.test"}).to_string()
    }

    /// One installation: what it keeps on disk and in its keystore between turns.
    pub(super) struct Device {
        id: String,
        settings: Value,
        checkpoint: Option<String>,
        keys: BTreeMap<String, String>,
        /// This installation's wall clock, from the real one; None: the real one.
        clock: Option<fn(i64) -> i64>,
    }

    use std::collections::BTreeMap;

    impl Device {
        /// An installation with these connections and a key for each.
        pub(super) fn new(connections: &[Value]) -> Device {
            let keys = connections
                .iter()
                .map(|c| { let id = c["id"].as_str().unwrap(); (config::secret_name(id), key(id)) })
                .collect();
            Device {
                id: crate::login_store::new_id(),
                settings: json!({"assistant": {"version": 3, "connections": connections}}),
                checkpoint: None,
                keys,
                clock: None,
            }
        }

        fn checkpoint_path(world: &World) -> std::path::PathBuf {
            crate::login_data_dir(world.client.login_key()).unwrap().join("device-sync-checkpoint.json")
        }

        /// Runs `f` as this installation, then keeps what it changed.
        pub(super) fn with<T>(&mut self, world: &World, f: impl FnOnce() -> T) -> T {
            let settings_path = crate::config_dir().join("settings.json");
            std::fs::write(&settings_path, self.settings.to_string()).unwrap();
            let checkpoint = Self::checkpoint_path(world);
            std::fs::create_dir_all(checkpoint.parent().unwrap()).unwrap();
            match &self.checkpoint {
                Some(text) => std::fs::write(&checkpoint, text).unwrap(),
                None => { let _ = std::fs::remove_file(&checkpoint); }
            }
            // the ID's own path: on Windows it is not under the account data folder
            let id_path = device_id_path();
            std::fs::create_dir_all(id_path.parent().unwrap()).unwrap();
            std::fs::write(&id_path, &self.id).unwrap();
            for slot in SLOTS {
                secrets::delete(slot);
            }
            for (slot, raw) in &self.keys {
                assert!(secrets::set(slot, raw));
            }
            let previous = TEST_CLOCK.replace(self.clock);
            let result = f();
            TEST_CLOCK.set(previous);
            self.settings = serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
            self.checkpoint = std::fs::read_to_string(&checkpoint).ok();
            self.keys = SLOTS.iter().filter_map(|slot| Some((slot.to_string(), secrets::get(slot)?))).collect();
            result
        }

        pub(super) fn sync(&mut self, world: &World) -> Status {
            let client = world.client.clone();
            self.with(world, || sync(&client, None, false)).unwrap_or_else(|e| panic!("sync failed: {e}")).0
        }

        /// The connections' ids and names, sorted.
        pub(super) fn names(&self) -> Vec<(String, String)> {
            let mut names: Vec<_> = self.settings["assistant"]["connections"].as_array().unwrap().iter()
                .map(|c| (c["id"].as_str().unwrap().to_string(), c["name"].as_str().unwrap().to_string()))
                .collect();
            names.sort();
            names
        }

        /// Adds a connection and its key, as if typed here.
        pub(super) fn add(&mut self, connection: Value) {
            let id = connection["id"].as_str().unwrap().to_string();
            self.settings["assistant"]["connections"].as_array_mut().unwrap().push(connection);
            self.keys.insert(config::secret_name(&id), key(&id));
        }

        pub(super) fn has_key(&self, id: &str) -> bool {
            self.keys.contains_key(&config::secret_name(id))
        }

        /// Edits the connections as the settings page does (a removal deletes the key).
        pub(super) fn edit(&mut self, world: &World, f: impl FnOnce(&mut config::Settings)) {
            self.with(world, || {
                let mut settings = config::Settings::load();
                f(&mut settings);
                settings.save().unwrap();
            });
        }

        pub(super) fn edit_checkpoint(&mut self, f: impl FnOnce(&mut Checkpoint)) {
            let mut checkpoint: Checkpoint = serde_json::from_str(self.checkpoint.as_ref().unwrap()).unwrap();
            f(&mut checkpoint);
            self.checkpoint = Some(serde_json::to_string(&checkpoint).unwrap());
        }
    }

    pub(super) fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(id, name)| (id.to_string(), name.to_string())).collect()
    }

    fn rename(id: &'static str, name: &'static str) -> impl FnOnce(&mut config::Settings) {
        move |settings| settings.conn_mut(id).unwrap().name = name.into()
    }

    #[test]
    fn rereview_42_03_real_sync_migrates_literal_name_records_and_bounds_the_merge() {
        let _serial = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let mut prefs = Settings::load();
        prefs.prefs.remove("deviceSync.only.preferences");
        prefs.prefs.insert(crate::rte::spell::LEARNED_NAMES.into(), json!({"niamh": 3}));
        prefs.save();
        sync(&world.client, None, false).unwrap();
        let mut document = world.document();
        let key = "preferences/spellingLearnedNames";
        let remote = document.items.entry(key.into()).or_default();
        for index in 0..1050 {
            let letters: String = [index / 676, index / 26 % 26, index % 26].into_iter().map(|n| char::from(b'a' + n as u8)).collect();
            remote.insert(json!([format!("zname{letters}")]).to_string(), crate::device_sync::Record {
                stamp: crate::device_sync::Stamp(1, "old-device".into()), value: Some(json!(3)),
            });
        }
        world.set_document(&document);
        sync(&world.client, None, false).unwrap();
        let document = world.document();
        let records = &document.items[key];
        assert_eq!(records.values().filter(|r| r.value.is_some()).count(), 1024);
        assert!(records.keys().all(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())));
        let names = Settings::load().prefs[crate::rte::spell::LEARNED_NAMES].clone();
        assert_eq!(names["niamh"], 3);
        assert_eq!(names.as_object().unwrap().len(), 1024);
    }

    #[test]
    fn a_device_only_switch_keeps_its_pages_settings_when_a_newer_record_arrives() {
        let _serial = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let cases = [("calendar", "showWeekNumbers", json!(true), json!(false)), ("mail", "markAsReadDelay", json!(5000), json!(0))];
        for (section, key, here, there) in cases {
            let world = World::new();
            let mut prefs = Settings::load();
            for off in ["preferences", "mail", "calendar"] {
                prefs.prefs.remove(&format!("deviceSync.only.{off}"));
            }
            prefs.prefs.insert(format!("deviceSync.only.{section}"), json!(true));
            prefs.prefs.insert(key.into(), here.clone());
            prefs.prefs.insert("density".into(), json!("compact"));
            prefs.save();
            sync(&world.client, None, false).unwrap();
            // another device, on an earlier build, wrote both under Preferences later
            let mut document = world.document();
            for (name, value) in [(key, there), ("density", json!("regular"))] {
                document.items.entry(format!("preferences/{name}")).or_default().insert(String::new(), crate::device_sync::Record {
                    stamp: crate::device_sync::Stamp(i64::MAX / 2, "old-device".into()), value: Some(value),
                });
            }
            world.set_document(&document);
            sync(&world.client, None, false).unwrap();
            let prefs = Settings::load().prefs;
            assert_eq!(prefs[key], here, "{section}: {key} stays as this device has it");
            assert_eq!(prefs["density"], "regular", "{section}: a Preferences setting still syncs");
        }
    }

    #[test]
    fn files_sync_reports_changed_all_mail_and_unified_settings() {
        let _serial = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let folders = crate::shared_mail::ALL_FOLDERS;
        let view = crate::shared_mail::ALL_VIEW;
        let switches = [view, "enableUnifiedMailbox", "unifiedCrossAccount"];
        let scope = world.client.account_scope();
        let mut prefs = Settings::load();
        prefs.prefs.remove("deviceSync.only.preferences");
        prefs.prefs.remove("deviceSync.only.mail");
        for key in switches { prefs.prefs.insert(key.into(), json!(false)); }
        prefs.prefs.insert(folders.into(), json!({(&scope): ["inbox"]}));
        prefs.save();
        sync(&world.client, None, false).unwrap();

        let mut document = world.document();
        let record = |value| crate::device_sync::Record {
            stamp: crate::device_sync::Stamp(i64::MAX / 2, "other-device".into()),
            value: Some(value),
        };
        for key in switches {
            document.items.get_mut(&format!("preferences/{key}")).unwrap()
                .insert(String::new(), record(json!(true)));
        }
        let prefix = format!("mail/{folders}/");
        let (_, accounts) = document.items.iter_mut().find(|(name, _)| name.starts_with(&prefix)).unwrap();
        accounts.insert(world.client.account.clone(), record(json!(["archive"])));
        world.set_document(&document);

        let (_, changes) = sync(&world.client, None, false).unwrap();
        for key in switches.into_iter().chain([folders]) {
            assert!(changes.iter().any(|changed| changed == key), "{key}");
        }
        assert_eq!(Settings::load().prefs[folders][scope], json!(["archive"]));
    }

    #[test]
    fn sync_ignores_legacy_mcp_blocks_without_touching_the_profile_file_or_reuploading() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        Settings::put("deviceSync.only.preferences", None);
        Settings::put("deviceSync.only.assistant", Some(json!(true)));
        Settings::put("deviceSync.only.keys", Some(json!(true)));
        let path = crate::config_dir().join("mcp.json");
        let block = "mcp/mcp.json";
        let record = |value| super::super::Record {
            stamp: Stamp(1, "old-device".into()),
            value: Some(value),
        };
        let legacy_items = Items::from([("example".into(), record(json!({"enabled": true})))]);
        let mut document = Document::default();
        document.items.insert(block.into(), legacy_items.clone());
        document.items.insert(
            "preferences/density".into(),
            Items::from([(String::new(), record(json!("compact")))]),
        );
        assert!(!Document::decode(&document.encode().unwrap()).unwrap().items.contains_key(block));
        world.set_document(&document);
        assert!(!path.exists());
        assert_eq!(sync(&world.client, None, false).unwrap().0.note, "Synced with your Files.");
        assert_eq!(Settings::load().prefs["density"], "compact");
        assert!(!path.exists());
        let published = world.cloud.lock().unwrap().text.clone().unwrap();
        assert!(serde_json::from_str::<Value>(&published).unwrap()["items"].get(block).is_none());

        let original = r#"{"mcpServers":{"example":{"enabled":false}}}"#;
        std::fs::write(&path, original).unwrap();
        let mut document = world.document();
        document.items.insert(block.into(), legacy_items);
        world.set_document(&document);
        let state = world.cloud.lock().unwrap().state;
        sync(&world.client, None, false).unwrap();
        sync(&world.client, None, false).unwrap();
        assert_eq!(world.cloud.lock().unwrap().state, state);
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[test]
    fn a_refused_write_reads_and_merges_again() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        world.cloud.lock().unwrap().refuse_next = true;
        let mut a = Device::new(&[conn("ca", "A")]);
        let status = a.sync(&world);
        assert_eq!(status.note, "Synced with your Files.");
        assert!(world.document().items.contains_key(local::CONNECTION_ITEMS));
    }

    #[test]
    fn a_missing_document_is_uploaded_again_once_confirmed() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let mut a = Device::new(&[conn("ca", "A")]);
        a.sync(&world);
        world.cloud.lock().unwrap().text = None;
        let client = world.client.clone();
        let refused = a.with(&world, || sync(&client, None, false));
        assert_eq!(refused.err().as_deref(), Some(MISSING_NOTE));
        assert!(document_missing());
        let status = a.with(&world, || sync(&client, None, true)).unwrap().0;
        assert_eq!(status.note, "Synced with your Files.");
        assert!(!document_missing());
        assert!(world.document().items.contains_key(local::CONNECTION_ITEMS));
    }

    #[test]
    fn the_retired_clean_spam_switch_no_longer_syncs() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let mut a = Device::new(&[conn("ca", "A")]);
        a.settings["showCleanSpam"] = json!(false);
        a.sync(&world);
        let items = world.document().items;
        assert!(items.contains_key(local::CONNECTION_ITEMS), "the sync ran");
        assert!(!items.keys().any(|k| k.contains("showCleanSpam")), "{:?}", items.keys().collect::<Vec<_>>());
        // an older device's record is neither applied here nor removed for it
        let key = "preferences/showCleanSpam";
        let record = crate::device_sync::Record { stamp: crate::device_sync::Stamp(1, "old-device".into()), value: Some(json!(true)) };
        let mut document = world.document();
        document.items.entry(key.into()).or_default().insert(String::new(), record.clone());
        world.set_document(&document);
        a.sync(&world);
        assert_eq!(a.settings["showCleanSpam"], json!(false), "not applied");
        assert_eq!(world.document().items[key].get(""), Some(&record), "not tombstoned");
    }

    /// Two installations that synced `ca` and `cb`, keys included.
    pub(super) fn pair(world: &World) -> (Device, Device) {
        let mut a = Device::new(&[conn("ca", "A"), conn("cb", "B")]);
        let mut b = Device::new(&[]);
        assert!(a.sync(world).keys_ready);
        b.sync(world);
        assert_eq!(b.names(), pairs(&[("ca", "A"), ("cb", "B")]));
        assert!(b.has_key("ca") && b.has_key("cb"));
        (a, b)
    }

    #[test]
    fn devices_merge_connection_edits_through_sync() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        a.edit(&world, rename("ca", "A on a"));
        b.edit(&world, rename("cb", "B on b"));
        a.sync(&world);
        b.sync(&world);
        a.sync(&world);
        let both = pairs(&[("ca", "A on a"), ("cb", "B on b")]);
        assert_eq!((a.names(), b.names()), (both.clone(), both));
        let document = world.document();
        let whole = document.items[local::CONNECTIONS][""].value.clone().unwrap();
        assert_eq!(whole.as_array().unwrap().len(), 2);
    }

    /// Assistant sync paused on `b` ("this device only"), a connection removed there, the profile
    /// upgraded from a build that synced the list whole, sync resumed: the removal goes out as a
    /// removal, and the connection and its key stay gone everywhere.
    #[test]
    fn an_upgraded_profile_edited_while_paused_merges_by_connection() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        // b's checkpoint as the older build left it: the list as one value, the document's
        let whole = world.document().items[local::CONNECTIONS][""].value.clone().unwrap();
        b.edit_checkpoint(|checkpoint| {
            checkpoint.applied.remove(local::CONNECTION_ITEMS);
            checkpoint.applied.insert(local::CONNECTIONS.into(), [(String::new(), value_digest(&whole))].into());
        });
        Settings::put("deviceSync.only.assistant", Some(json!(true)));
        b.edit(&world, |settings| settings.remove_connection("cb"));
        assert!(!b.has_key("cb"));
        Settings::put("deviceSync.only.assistant", None);
        b.sync(&world);
        a.sync(&world);
        b.sync(&world);
        for device in [&a, &b] {
            assert_eq!(device.names(), pairs(&[("ca", "A")]));
            assert!(device.has_key("ca") && !device.has_key("cb"));
        }
    }

    /// An older build's write of a stale list (made before it saw a removal and an addition):
    /// the removed connection does not come back, the one it lacks is removed (as before), and
    /// that connection's key is not deleted on any device or in the envelope.
    #[test]
    fn a_stale_older_build_list_after_a_removal() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        let stale = world.document().items[local::CONNECTIONS][""].value.clone().unwrap();
        a.add(conn("cc", "C"));
        a.edit(&world, |settings| settings.remove_connection("cb"));
        a.sync(&world);
        b.sync(&world);
        assert_eq!(b.names(), pairs(&[("ca", "A"), ("cc", "C")]));
        assert!(b.has_key("cc") && !b.has_key("cb"));
        let mut document = world.document();
        let newest = document.items.values().flat_map(|items| items.values()).map(|r| r.stamp.0).max().unwrap();
        document.items.get_mut(local::CONNECTIONS).unwrap().insert(String::new(), crate::device_sync::Record {
            stamp: Stamp(newest + 1, "older-build".into()),
            value: Some(stale),
        });
        world.set_document(&document);
        a.sync(&world);
        b.sync(&world);
        a.sync(&world);
        for device in [&a, &b] {
            assert_eq!(device.names(), pairs(&[("ca", "A")]), "cb stays removed");
            assert!(device.has_key("cc"), "the stale list does not delete cc's key");
            assert!(!device.has_key("cb"));
        }
    }

    /// An edit made here during a sync, to a connection another device removed: the edit is
    /// kept (local differs from what the sync read), its key is not deleted, and the next sync
    /// sends both, so the connection comes back with its key on the other device.
    #[test]
    fn a_connection_edited_during_the_sync_that_removes_it_keeps_its_key() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        a.edit(&world, |settings| settings.remove_connection("cb"));
        a.sync(&world);
        world.during_next_write(|| {
            config::update_v2_settings(|settings| settings.conn_mut("cb").unwrap().name = "B during".into()).unwrap();
        });
        b.sync(&world);
        assert_eq!(b.names(), pairs(&[("ca", "A"), ("cb", "B during")]), "the edit is kept");
        assert!(b.has_key("cb"), "its key is not deleted");
        b.sync(&world);
        a.sync(&world);
        for device in [&a, &b] {
            assert_eq!(device.names(), pairs(&[("ca", "A"), ("cb", "B during")]));
            assert!(device.has_key("cb"), "the key follows its connection");
        }
    }

    /// A connection removed on `a` and edited on `b` while `b`'s keys were locked: the edit is
    /// newer and wins; once the keys open on `b`, its key goes out and `a` has it again.
    #[test]
    fn a_key_follows_its_connection_when_keys_were_locked_during_the_edit() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        a.edit(&world, |settings| settings.remove_connection("cb"));
        a.sync(&world);
        b.edit(&world, rename("cb", "B on b"));
        let pass = format!("device-sync-passphrase/{}", world.client.login_key());
        let phrase = secrets::get(&pass).unwrap();
        secrets::delete(&pass);
        assert!(b.sync(&world).keys_locked);
        assert!(secrets::set(&pass, &phrase));
        b.sync(&world);
        a.sync(&world);
        for device in [&a, &b] {
            assert_eq!(device.names(), pairs(&[("ca", "A"), ("cb", "B on b")]));
            assert!(device.has_key("cb"), "the key follows its connection");
        }
    }

    /// The whole-list baseline is the saved list in its own order (not the id-sorted applied
    /// one), so a downgraded build sends no whole-list edit, and the carry after an upgrade back
    /// finds the list unchanged and sends nothing.
    #[test]
    fn the_whole_list_baseline_is_the_saved_list_in_its_order() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let mut a = Device::new(&[conn("cb", "B"), conn("ca", "A")]);
        let mut b = Device::new(&[conn("cd", "D"), conn("cc", "C")]);
        a.sync(&world);
        b.sync(&world);
        a.sync(&world);
        for device in [&mut a, &mut b] {
            let saved = device.with(&world, || config::sync_settings().unwrap()["connections"].clone());
            assert_ne!(saved[0]["id"], "ca", "not in id order");
            let checkpoint: Checkpoint = serde_json::from_str(device.checkpoint.as_ref().unwrap()).unwrap();
            assert_eq!(checkpoint.applied[local::CONNECTIONS][""], value_digest(&saved));
        }
        // an older build ran here (it keeps only the whole baseline), then this build again
        b.edit_checkpoint(|checkpoint| { checkpoint.applied.remove(local::CONNECTION_ITEMS); });
        let before = world.document().items;
        b.sync(&world);
        assert_eq!(world.document().items, before, "nothing counts as edited");
    }

    /// Both sides changed before the upgrade: `b` (Assistant sync paused) removed `cb`, `a`
    /// renamed `ca` afterwards. When `b` resumes, `a`'s rename is kept. The older build kept only
    /// a hash of what `b` applied, so `b` cannot tell its removal from a connection it never had:
    /// `cb` comes back, with its key on both (never lost).
    #[test]
    fn an_upgraded_profile_with_changes_on_both_sides_merges_by_connection() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        let whole = world.document().items[local::CONNECTIONS][""].value.clone().unwrap();
        b.edit_checkpoint(|checkpoint| {
            checkpoint.applied.remove(local::CONNECTION_ITEMS);
            checkpoint.applied.insert(local::CONNECTIONS.into(), [(String::new(), value_digest(&whole))].into());
        });
        Settings::put("deviceSync.only.assistant", Some(json!(true)));
        b.edit(&world, |settings| settings.remove_connection("cb"));
        Settings::put("deviceSync.only.assistant", None);
        std::thread::sleep(Duration::from_millis(5));
        a.edit(&world, rename("ca", "A on a"));
        a.sync(&world);
        b.sync(&world);
        a.sync(&world);
        b.sync(&world);
        for device in [&a, &b] {
            assert_eq!(device.names(), pairs(&[("ca", "A on a"), ("cb", "B")]));
            assert!(device.has_key("ca") && device.has_key("cb"));
        }
    }

    /// `a` adds `cc` while Assistant sync is paused on `b`, `b` checks in during the pause (and
    /// edits `cb`), then resumes: `cc` survives with its key, for a profile of this build and
    /// for one an older build synced.
    #[test]
    fn a_connection_added_during_a_pause_survives_the_resume() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        for upgraded in [false, true] {
            let world = World::new();
            let (mut a, mut b) = pair(&world);
            if upgraded {
                let whole = world.document().items[local::CONNECTIONS][""].value.clone().unwrap();
                b.edit_checkpoint(|checkpoint| {
                    checkpoint.applied.remove(local::CONNECTION_ITEMS);
                    checkpoint.applied.insert(local::CONNECTIONS.into(), [(String::new(), value_digest(&whole))].into());
                });
            }
            std::thread::sleep(Duration::from_millis(5));
            a.add(conn("cc", "C"));
            a.sync(&world);
            Settings::put("deviceSync.only.assistant", Some(json!(true)));
            b.edit(&world, rename("cb", "B paused"));
            // an old check-in, so the paused sync records a new one after cc was added
            let mut document = world.document();
            document.devices.get_mut(&b.id).unwrap().last_sync = 0;
            world.set_document(&document);
            b.sync(&world);
            assert!(world.document().devices[&b.id].last_sync > 0);
            Settings::put("deviceSync.only.assistant", None);
            b.sync(&world);
            a.sync(&world);
            for device in [&a, &b] {
                assert_eq!(device.names(), pairs(&[("ca", "A"), ("cb", "B paused"), ("cc", "C")]), "{upgraded}");
                assert!(device.has_key("cc"), "{upgraded}");
            }
        }
    }

    const HOUR: i64 = 60 * 60 * 1000;

    /// An older build's whole-list write, stamped as that build does: its clock, but never
    /// before the newest record it saw at its last sync.
    fn older_build_write(world: &World, seen: i64, clock: i64, list: Value) {
        let mut document = world.document();
        let stamp = Stamp(clock.max(seen + 1), "older-build".into());
        let record = crate::device_sync::Record { stamp, value: Some(list) };
        merge_items(
            document.items.get_mut(local::CONNECTIONS).unwrap(),
            &Items::from([(String::new(), record)]),
        );
        world.set_document(&document);
    }

    fn newest(world: &World) -> i64 {
        world.document().items.values().flat_map(|items| items.values()).map(|r| r.stamp.0).max().unwrap()
    }

    /// An older build whose clock is an hour behind edits and removes connections after a normal
    /// sync: its stamp is still above every record it saw, so its write is the newest and lands
    /// per connection. (Against a record written after its last sync it loses, as before R11.)
    #[test]
    fn a_clock_behind_on_an_older_build_still_lands_per_connection() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        let seen = newest(&world);
        older_build_write(&world, seen, now() - HOUR, json!([conn("ca", "A on older"), conn("cc", "C")]));
        a.sync(&world);
        b.sync(&world);
        for device in [&a, &b] {
            // (cb's key goes by the older build's own key tombstone, not simulated here)
            assert_eq!(device.names(), pairs(&[("ca", "A on older"), ("cc", "C")]));
        }
    }

    /// A device whose clock is an hour ahead stamps its edits an hour ahead. Another device's
    /// edit of the same connection loses to it only when made before that device synced the
    /// skewed record; after one sync its clock is past it (`checkpoint.clock + 1`), so a later
    /// edit wins. Other connections are not affected at all.
    #[test]
    fn a_clock_ahead_blocks_no_edit_made_after_seeing_it() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let world = World::new();
        let (mut a, mut b) = pair(&world);
        b.clock = Some(|real| real + HOUR);
        a.edit(&world, rename("ca", "A before seeing"));
        a.edit(&world, rename("cb", "B on a"));
        b.edit(&world, rename("ca", "A ahead"));
        b.sync(&world);
        a.sync(&world);
        assert_eq!(a.names(), pairs(&[("ca", "A ahead"), ("cb", "B on a")]), "the earlier edit of ca loses");
        a.edit(&world, rename("ca", "A after seeing"));
        a.sync(&world);
        b.sync(&world);
        for device in [&a, &b] {
            assert_eq!(device.names(), pairs(&[("ca", "A after seeing"), ("cb", "B on a")]));
        }
    }

    /// Two devices with the same clock reading: equal times are ordered by installation ID, so
    /// the outcome does not depend on which syncs first, and edits of other connections stay.
    #[test]
    fn the_same_clock_reading_orders_by_installation() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        for a_first in [true, false] {
            let world = World::new();
            let (mut a, mut b) = pair(&world);
            let fixed: fn(i64) -> i64 = |real| (real / HOUR + 2) * HOUR;
            a.clock = Some(fixed);
            b.clock = Some(fixed);
            a.edit(&world, rename("ca", "A on a"));
            b.edit(&world, rename("ca", "A on b"));
            a.edit(&world, rename("cb", "B on a"));
            if a_first {
                a.sync(&world);
                b.sync(&world);
            } else {
                b.sync(&world);
                a.sync(&world);
            }
            a.sync(&world);
            b.sync(&world);
            assert_eq!(a.names(), b.names());
            let winner = if a.id > b.id { "A on a" } else { "A on b" };
            assert_eq!(a.names(), pairs(&[("ca", winner), ("cb", "B on a")]), "{a_first}");
        }
    }
}

