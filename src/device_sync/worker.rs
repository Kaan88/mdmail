use super::{crypto, local, merge_items, remote, value_digest, Blocks, Checkpoint, Device, Items, Stamp, Values, ACCOUNT, ENABLED};
use crate::{assistant::config, jmap::{Client, PushEvent}, secrets, settings::{self, Settings}};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use std::{path::Path, sync::{mpsc, Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use zeroize::Zeroizing;

const DEBOUNCE: Duration = Duration::from_secs(2);
const HEARTBEAT_MS: i64 = 15 * 60 * 1000;
const KEY_BLOCK: &str = "keys";

type Callback = Box<dyn Fn(Vec<String>) + Send + Sync>;
static SENDER: OnceLock<mpsc::Sender<Request>> = OnceLock::new();
static ACTIVE: Mutex<Option<Arc<Client>>> = Mutex::new(None);
static STATUS: Mutex<Status> = Mutex::new(Status { note: String::new(), devices: Vec::new() });

#[derive(Clone)]
pub(crate) struct Status {
    pub(crate) note: String,
    pub(crate) devices: Vec<(String, i64)>,
}

enum Request {
    Edit,
    Pull,
    Passphrase(Passphrase),
    Flush(mpsc::SyncSender<()>),
}

enum Passphrase {
    Enter(Zeroizing<String>),
    Change(Zeroizing<String>),
}

fn send(request: Request) { if let Some(tx) = SENDER.get() { let _ = tx.send(request); } }

pub(crate) fn status() -> Status { STATUS.lock().unwrap().clone() }

pub(crate) fn account_choices() -> Vec<(String, String)> {
    let active = ACTIVE.lock().unwrap().clone();
    let rows = if let Some(client) = active { local::logins(&client) }
        else { crate::oauth::descriptors().unwrap_or_default().into_iter().filter(|id| id.verified_descriptor()).collect() };
    rows.into_iter().map(|id| (id.key, format!("{} · {}", id.user, crate::restore::server_host(&id.server)))).collect()
}

pub(crate) fn init(on_update: Callback) {
    if crate::automation::enabled() || crate::ui::demo::enabled() { return; }
    SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(rx, on_update));
        tx
    });
}

pub(crate) fn changed() { if SENDER.get().is_some() { send(Request::Edit); } }
pub(crate) fn refresh() { send(Request::Pull); }

pub(crate) fn forget_login(login: &str) {
    secrets::delete(&format!("device-sync-passphrase/{login}"));
    secrets::delete(&format!("device-sync-key-fingerprints/{login}"));
}

pub(crate) fn active(client: Option<Arc<Client>>) {
    if SENDER.get().is_none() { return; }
    *ACTIVE.lock().unwrap() = client;
    send(Request::Pull);
}

fn selected(active: &Client) -> String {
    let stored = settings::str_pref(ACCOUNT, "");
    if !stored.is_empty() { return stored; }
    crate::oauth::descriptors().ok().and_then(|rows| rows.into_iter().find(|id| id.verified_descriptor())).map_or_else(|| active.login_key().into(), |id| id.key)
}

pub(crate) fn is_selected(client: &Client) -> bool {
    if settings::unsaved_session() || !settings::bool_pref(ENABLED, false) { return false; }
    ACTIVE.lock().unwrap().clone().is_some_and(|visible| selected(&visible) == client.login_key())
}

pub(crate) fn push(client: &Client, state: Option<&Value>) {
    if SENDER.get().is_none() || !is_selected(client) { return; }
    if state.is_none_or(|state| remote::account(client).is_ok_and(|id| state["changed"][id].get("FileNode").is_some())) {
        send(Request::Pull);
    }
}

pub(crate) fn submit_passphrase(passphrase: String) { send(Request::Passphrase(Passphrase::Enter(Zeroizing::new(passphrase)))); }
pub(crate) fn change_passphrase(passphrase: String) { send(Request::Passphrase(Passphrase::Change(Zeroizing::new(passphrase)))); }

pub(crate) fn flush(timeout: Duration) {
    if SENDER.get().is_none() || !settings::bool_pref(ENABLED, false) { return; }
    let (tx, rx) = mpsc::sync_channel(1);
    send(Request::Flush(tx));
    let _ = rx.recv_timeout(timeout);
}

struct Background { client: Arc<Client>, cancel: Arc<std::sync::atomic::AtomicBool> }

impl Drop for Background {
    fn drop(&mut self) { self.cancel.store(true, std::sync::atomic::Ordering::Relaxed); }
}

fn connection(background: &mut Option<Background>) -> Result<Option<Arc<Client>>, String> {
    use std::sync::atomic::Ordering;
    let active = ACTIVE.lock().unwrap().clone();
    let Some(visible) = active.filter(|_| !settings::unsaved_session() && settings::bool_pref(ENABLED, false)) else {
        *background = None;
        return Ok(None);
    };
    let key = selected(&visible);
    if key == visible.login_key() { *background = None; return Ok(Some(visible)); }
    if let Some(existing) = background.as_ref().filter(|b| b.client.login_key() == key && !b.cancel.load(Ordering::Relaxed)) {
        return Ok(Some(existing.client.clone()));
    }
    *background = None;
    let login = crate::oauth::descriptors().ok().and_then(|ids| ids.into_iter().find(|id| id.key == key && id.verified_descriptor()))
        .ok_or("Choose a signed-in account for device sync.")?;
    let entry = crate::oauth::saved_entry(&login).filter(crate::restore::can_restore)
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
                if !still_running() { return false; }
                match event { PushEvent::Open => push(&watcher, None), PushEvent::State(state) => push(&watcher, Some(&state)), _ => {} }
                true
            });
            if result.as_ref().is_err_and(|error| crate::jmap::auth_rejected(error)) {
                stopped.store(true, Ordering::Relaxed);
                send(Request::Pull);
                return;
            }
            if start.elapsed() > Duration::from_secs(120) { backoff = 2; }
            std::thread::sleep(Duration::from_secs(backoff));
            backoff = (backoff * 2).min(120);
        }
    });
    *background = Some(Background { client: client.clone(), cancel });
    Ok(Some(client))
}

fn run(rx: mpsc::Receiver<Request>, on_update: Callback) {
    let mut background = None;
    let mut deadline = None::<Instant>;
    loop {
        let request = if let Some(at) = deadline {
            match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(request) => Some(request),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else { match rx.recv() { Ok(request) => Some(request), Err(_) => break } };
        if matches!(request, Some(Request::Edit)) {
            deadline = Some(Instant::now() + DEBOUNCE);
            continue;
        }
        deadline = None;
        let passphrase = match &request { Some(Request::Passphrase(operation)) => Some(operation), _ => None };
        let result = connection(&mut background).and_then(|client| match client {
            Some(client) => sync(&client, passphrase).map(Some),
            None if passphrase.is_some() => Err("Enable sync and sign in to the sync account first.".into()),
            None => Ok(None),
        });
        let (status, changes) = match result {
            Ok(Some(value)) => value,
            Ok(None) => (Status { note: String::new(), devices: Vec::new() }, Vec::new()),
            Err(note) => (Status { note, devices: status().devices }, Vec::new()),
        };
        let mut previous = STATUS.lock().unwrap();
        let refresh = previous.note != status.note || previous.devices != status.devices || !changes.is_empty();
        *previous = status;
        drop(previous);
        if refresh { on_update(changes); }
        if let Some(Request::Flush(done)) = request { let _ = done.send(()); }
    }
}

fn now() -> i64 { chrono::Utc::now().timestamp_millis() }

fn read_checkpoint(path: &Path) -> Result<Checkpoint, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "The local device sync checkpoint could not be read.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Checkpoint::default()),
        Err(error) => Err(error.to_string()),
    }
}

fn write_checkpoint(path: &Path, checkpoint: &Checkpoint) -> Result<(), String> {
    settings::write_text(path, &serde_json::to_string(checkpoint).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn device_id() -> Result<String, String> {
    let path = crate::account_data_dir().join("device-sync-id");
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
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"))
        .ok().filter(|host| !host.is_empty()).map(|host| host.chars().take(80).collect())
        .unwrap_or_else(|| std::env::consts::OS.to_owned())
}

fn checked_secret(slot: &str) -> Result<Option<String>, String> {
    secrets::load_checked(secrets::store(), crate::profile::current(), slot).map_err(|_| "The OS secret store is unavailable.".into())
}

const KEY_SLOTS: [&str; 2] = [config::OPENAI_SECRET, config::ANTHROPIC_SECRET];

fn key_snapshot() -> Result<Values, String> {
    let mut keys = Values::new();
    for slot in KEY_SLOTS {
        if let Some(raw) = checked_secret(slot)? { keys.insert(slot.into(), json!(raw)); }
    }
    Ok(keys)
}

fn persist_keys(before: &Values, items: &Items, hash: &dyn Fn(&Value) -> String) -> Result<std::collections::BTreeMap<String, String>, String> {
    let _guard = config::SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let mut current = key_snapshot()?;
    for slot in KEY_SLOTS {
        if current.get(slot) != before.get(slot) { continue; }
        let Some(record) = items.get(slot) else { continue; };
        match &record.value {
            Some(value) if current.get(slot) != Some(value) => {
                let raw = value.as_str().ok_or("The encrypted API key entry is invalid.")?;
                if !secrets::set(slot, raw) { return Err("Could not write an AI API key to the OS secret store.".into()); }
                current.insert(slot.into(), value.clone());
            }
            None if current.contains_key(slot) => {
                secrets::delete(slot);
                if checked_secret(slot)?.is_some() { return Err("Could not delete an AI API key from the OS secret store.".into()); }
                current.remove(slot);
            }
            _ => {}
        }
    }
    // A concurrently edited slot remains pending for the next worker pass.
    Ok(current.iter().filter(|(slot, value)| items.get(*slot).and_then(|item| item.value.as_ref()) == Some(*value))
        .map(|(slot, value)| (slot.clone(), hash(value))).collect())
}

fn legacy(client: &Client, snapshot: &local::Snapshot) -> Result<Blocks<super::Record>, String> {
    use crate::settings_sync::Remote;
    let mail_account = &client.session_snapshot()["accounts"][&client.account];
    if !crate::settings_sync::supported(client) || mail_account["isPersonal"] != true { return Ok(Blocks::new()); }
    match crate::settings_sync::fetch(client)?.remote {
        Remote::Nothing => Ok(Blocks::new()),
        Remote::Blob { settings, .. } => Ok(snapshot.migration(client, settings)),
        Remote::NotReady | Remote::Newer => Err("The previous Inbox settings are incomplete or use a newer format.".into()),
    }
}

fn sync(client: &Client, operation: Option<&Passphrase>) -> Result<(Status, Vec<String>), String> {
    if !is_selected(client) { return Err("The sync account changed.".into()); }
    let dir = crate::login_data_dir(client.login_key()).ok_or("The sync account has no local data folder.")?;
    let path = dir.join("device-sync-checkpoint.json");
    let mut checkpoint = read_checkpoint(&path)?;
    let device = device_id()?;
    let stamp = Stamp(now().max(checkpoint.clock.saturating_add(1)), device.clone());
    let prefs = Settings::load();
    let keys_allowed = !local::blocked(&prefs, KEY_BLOCK);
    if keys_allowed || !local::blocked(&prefs, "assistant") { config::ensure_sync_v2()?; }
    let snapshot = local::Snapshot::read(client)?;
    let mut edits = Blocks::new();
    for (block, values) in &snapshot.values {
        let edited = checkpoint.edits(block, values, &stamp, &value_digest);
        if !edited.is_empty() { edits.insert(block.clone(), edited); }
    }
    checkpoint.clock = stamp.0;
    if !keys_allowed && operation.is_some() { return Err("Turn off the AI API keys ‘this device only’ override before entering a passphrase.".into()); }
    let pass_slot = format!("device-sync-passphrase/{}", client.login_key());
    let stored = keys_allowed.then(|| checked_secret(&pass_slot).ok().flatten()).flatten().map(Zeroizing::new);
    let mut imported = None;
    let mut pass_error = None;
    for _ in 0..5 {
        let Some(copy) = remote::read(client)? else { continue; };
        let mut merged = copy.document.clone().unwrap_or_default();
        if copy.document.is_none() {
            if !checkpoint.applied.is_empty() { return Err("The previously synced Files document is missing.".into()); }
            if imported.is_none() { imported = Some(legacy(client, &snapshot)?); }
            merged.items = imported.clone().unwrap_or_default();
        }
        for (name, items) in &edits { merge_items(merged.items.entry(name.clone()).or_default(), items); }

        let mut materialize_keys = None;
        let mut save_passphrase = None;
        if keys_allowed {
            let pass = match operation { Some(Passphrase::Enter(pass)) => Some(pass), _ => stored.as_ref() };
            let unlocked = match (&merged.keys, pass) {
                (Some(keys), Some(pass)) => keys.open(pass).ok(),
                (None, Some(_)) => Some(Items::new()),
                _ => None,
            };
            if let (Some(mut items), Some(pass)) = (unlocked, pass) {
                let next_pass = match operation { Some(Passphrase::Change(next)) => next, _ => pass };
                let valid_new = next_pass.chars().count() >= 12 && next_pass.len() <= 512;
                if operation.is_some() && (merged.keys.is_none() || matches!(operation, Some(Passphrase::Change(_)))) && !valid_new {
                    return Err("Use a passphrase of at least 12 characters and at most 512 bytes.".into());
                }
                let marker_slot = format!("device-sync-key-fingerprints/{}", client.login_key());
                let marker = match checked_secret(&marker_slot)? {
                    Some(value) => value,
                    None => {
                        let value = URL_SAFE_NO_PAD.encode(crypto::random::<32>()?);
                        if !secrets::set(&marker_slot, &value) { return Err("The OS secret store could not save the sync key fingerprint seed.".into()); }
                        value
                    }
                };
                let hash = |value: &Value| secret_digest(&marker, value);
                let before = { let _guard = config::SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner()); key_snapshot()? };
                let old = items.clone();
                merge_items(&mut items, &checkpoint.edits(KEY_BLOCK, &before, &stamp, &hash));
                if merged.keys.is_none() || items != old || matches!(operation, Some(Passphrase::Change(_))) {
                    merged.keys = Some(crypto::Envelope::seal(&items, next_pass)?);
                }
                if operation.is_some() { save_passphrase = Some(next_pass); }
                materialize_keys = Some((before, items, marker));
                pass_error = None;
            } else if operation.is_some() {
                pass_error = Some("The passphrase did not unlock the API keys. Enter the current passphrase first.");
            }
        }
        // Reject any public block containing a configured credential, including text copied into
        // a synced preference, saved prompt or history. Provider keys travel only in the envelope.
        let keys = config::configured_keys();
        let redactor = crate::assistant::redact::Redactor::new(keys.iter().map(String::as_str));
        if merged.items.iter().any(|(block, items)| redactor.contains_key(block) || items.iter().any(|(item, record)| {
            redactor.contains_key(item) || record.value.as_ref().is_some_and(|value| redactor.contains_in_json(value))
        })) {
            return Err("A synced field contains an AI API key. Remove that key from the field before syncing.".into());
        }

        let content_changed = copy.document.as_ref().is_none_or(|remote| remote.items != merged.items || remote.keys != merged.keys);
        let elapsed = merged.devices.get(&device).is_none_or(|entry| now().saturating_sub(entry.last_sync) >= HEARTBEAT_MS);
        if content_changed || elapsed { merged.devices.insert(device.clone(), Device { label: device_label(), last_sync: now() }); }
        write_checkpoint(&path, &checkpoint)?;
        if !is_selected(client) { return Err("The sync account changed.".into()); }
        let current = Settings::load();
        if super::SECTIONS.iter().any(|(section, _)| local::blocked(&current, section) != local::blocked(&prefs, section)) {
            return Err("Sync sections changed. The next sync will use the new selection.".into());
        }
        if (content_changed || elapsed) && !remote::write(client, &copy, &merged)? { continue; }
        checkpoint.landing.extend(snapshot.landing(&merged.items));
        if let Some((_, items, marker)) = &materialize_keys {
            let hashes = items.iter().filter_map(|(slot, item)| Some((slot.clone(), secret_digest(marker, item.value.as_ref()?)))).collect();
            checkpoint.landing.insert(KEY_BLOCK.into(), hashes);
        }
        write_checkpoint(&path, &checkpoint)?;
        if let Some(pass) = save_passphrase {
            if !secrets::set(&pass_slot, pass) { return Err("Could not remember the passphrase in the OS secret store.".into()); }
        }
        let (applied, mut changes) = snapshot.apply(client, &merged.items)?;
        for (block, values) in applied {
            checkpoint.pending.remove(&block);
            checkpoint.landing.remove(&block);
            checkpoint.applied.insert(block, values);
        }
        let locked = merged.keys.is_some() && materialize_keys.is_none();
        if let Some((before, items, marker)) = materialize_keys {
            let hashes = persist_keys(&before, &items, &|value| secret_digest(&marker, value))?;
            checkpoint.applied.insert(KEY_BLOCK.into(), hashes);
            checkpoint.pending.remove(KEY_BLOCK);
            checkpoint.landing.remove(KEY_BLOCK);
            checkpoint.clock = checkpoint.clock.max(items.values().map(|r| r.stamp.0).max().unwrap_or_default());
            if operation.is_some() || before != key_snapshot()? { changes.push("deviceSync.keys".into()); }
        }
        checkpoint.clock = checkpoint.clock.max(merged.items.values().flat_map(|items| items.values()).map(|r| r.stamp.0).max().unwrap_or_default());
        write_checkpoint(&path, &checkpoint)?;
        let devices = merged.devices.values().map(|device| (device.label.clone(), device.last_sync)).collect();
        let note = pass_error.unwrap_or(if locked { "Preferences synced. AI API keys are locked." } else { "Synced with your Files." });
        return Ok((Status { note: note.into(), devices }, changes));
    }
    Err("Files changed during sync. Your edits are queued for the next sync.".into())
}

fn secret_digest(marker: &str, value: &Value) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, marker.as_bytes());
    URL_SAFE_NO_PAD.encode(ring::hmac::sign(&key, value.to_string().as_bytes()).as_ref())
}
