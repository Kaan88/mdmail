//! Bulwark-parity settings: the page/section/row schema extracted from Bulwark's settings
//! components (ui/settings-schema.json, see tools/extract_settings.py), the user's values
//! (prefs.json, same keys as Bulwark's settings store) and the desktop add-on pages.
use crate::ai::Config;
use crate::ui_types::{SettingRow, SettingTab};
use serde_json::{json, Map, Value};

const SCHEMA: &str = include_str!("../ui/settings-schema.json");

/// The parsed prefs, shared by every [`Settings::load`]; each save makes a new one.
pub(crate) type Snapshot = std::sync::Arc<Map<String, Value>>;

/// The prefs as last saved, or as read from the file the first time they were needed: `load`
/// serves from here and never goes back to the disk. Every write of prefs.json goes through
/// [`Settings::save`] (and [`Settings::flush`]), which puts the new values here first, so the
/// cache is never older than the file.
struct Cache {
    /// The file these values belong to (fixed for a process: the profile is read once).
    path: std::path::PathBuf,
    prefs: Snapshot,
    /// Number of the newest save; a write of an older one is superseded.
    seq: u64,
    /// The newest save has not landed in the file yet ([`Settings::flush`] writes it at exit).
    pending: bool,
    /// The file could not be read when the session started: the values are the defaults, not
    /// the user's, so this session never writes the file (saves change the memory only).
    untrusted: bool,
    /// Why the newest save could not be written (until a write lands or a newer save begins).
    write_error: Option<String>,
}

type CacheCell = std::sync::Mutex<Option<Cache>>;

fn lock(cell: &CacheCell) -> std::sync::MutexGuard<'_, Option<Cache>> {
    cell.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held around every write of the file (the background writes and the flush at exit).
static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The untrusted session was announced (once per run).
#[cfg(not(test))]
static UNSAVED_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The program's one cache.
#[cfg(not(test))]
fn cache() -> std::sync::Arc<CacheCell> {
    static CACHE: std::sync::OnceLock<std::sync::Arc<CacheCell>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Arc::new(std::sync::Mutex::new(None))).clone()
}

#[cfg(test)]
thread_local! {
    /// Tests: this thread's cache while a [`CacheScope`] is alive; without one every load reads
    /// the file (into a throwaway cache), as tests in parallel share the process's prefs.json.
    static TEST_CACHE: std::cell::RefCell<Option<std::sync::Arc<CacheCell>>> = const { std::cell::RefCell::new(None) };
    /// Tests: how often this thread read prefs.json.
    pub static DISK_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Tests: the prefs file of this thread's [`CacheScope`] (its own, so it races no other test).
    static TEST_PATH: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn cache() -> std::sync::Arc<CacheCell> {
    TEST_CACHE.with(|t| t.borrow().clone()).unwrap_or_else(|| std::sync::Arc::new(std::sync::Mutex::new(None)))
}

/// Tests that write the test process's shared settings files (settings.json, prefs.json) or
/// register the live settings hold this, so they never run into each other.
#[cfg(test)]
pub(crate) static TEST_FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Tests: the settings cache is on for this thread, over a prefs file of its own, until the scope
/// is dropped; then the thread's previous cache and file are back (scopes nest), so no test sees
/// another's cached values.
#[cfg(test)]
pub(crate) struct CacheScope {
    file: std::path::PathBuf,
    prev: Option<(Option<std::path::PathBuf>, Option<std::sync::Arc<CacheCell>>)>,
}

#[cfg(test)]
impl CacheScope {
    pub(crate) fn new() -> CacheScope {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _ = std::fs::create_dir_all(crate::config_dir());
        let file = crate::config_dir().join(format!("prefs-scope-{n}.json"));
        let _ = std::fs::remove_file(&file);
        for b in bad_copies(&file) { let _ = std::fs::remove_file(b); }
        let path = TEST_PATH.with(|t| t.replace(Some(file.clone())));
        let cell = TEST_CACHE.with(|t| t.replace(Some(std::sync::Arc::new(std::sync::Mutex::new(None)))));
        CacheScope { file, prev: Some((path, cell)) }
    }

    /// The scope's prefs file.
    pub(crate) fn file(&self) -> &std::path::Path { &self.file }
}

#[cfg(test)]
impl Drop for CacheScope {
    fn drop(&mut self) {
        debug_assert!(TEST_PATH.with(|t| t.borrow().as_deref() == Some(self.file.as_path())), "scopes end in the order they began");
        if let Some((path, cell)) = self.prev.take() {
            TEST_CACHE.with(|t| *t.borrow_mut() = cell);
            TEST_PATH.with(|t| *t.borrow_mut() = path);
        }
        let _ = std::fs::remove_file(&self.file);
        for b in bad_copies(&self.file) { let _ = std::fs::remove_file(b); }
    }
}

/// The copies [`back_up`] made of `p` (`prefs.json.<time>.bad`), oldest first.
#[cfg(test)]
fn bad_copies(p: &std::path::Path) -> Vec<std::path::PathBuf> {
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return vec![] };
    let pre = format!("{}.", name.to_string_lossy());
    let mut v: Vec<std::path::PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten()
        .filter(|e| { let n = e.file_name().to_string_lossy().to_string(); n.starts_with(&pre) && n.ends_with(".bad") })
        .map(|e| e.path()).collect()).unwrap_or_default();
    v.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    v
}

/// Keep `bytes`, a damaged prefs file, beside it before anything can save over it: each one
/// under a name of its own (`prefs.json.<unix time>.bad`, `-2`, `-3`... in the same second), so
/// an older copy never makes a newer one go. Whether these bytes are on disk now.
fn back_up(p: &std::path::Path, bytes: &[u8]) -> bool {
    use std::io::Write;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut name = p.as_os_str().to_owned();
    name.push(format!(".{secs}"));
    for i in 1..100 {
        let mut b = name.clone();
        if i > 1 { b.push(format!("-{i}")); }
        b.push(".bad");
        match std::fs::OpenOptions::new().write(true).create_new(true).open(std::path::PathBuf::from(b)) {
            Ok(mut f) => return f.write_all(bytes).and_then(|_| f.sync_all()).is_ok(),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

/// What reading the prefs file gave.
enum Read {
    /// The prefs, or none yet (no file).
    Prefs(Map<String, Value>),
    /// Not a settings object; a copy was kept (see [`back_up`]): reading again gives the same.
    Damaged,
    /// Could not be read (locked by another program, access denied), or a damaged file that no
    /// copy could be made of: nothing may be written over it.
    Unusable,
}

fn read_file(p: &std::path::Path) -> Read {
    #[cfg(test)]
    DISK_READS.with(|n| n.set(n.get() + 1));
    let bytes = match std::fs::read(p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Prefs(Map::new()),
        Err(_) => return Read::Unusable,
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Read::Prefs(m),
        _ if back_up(p, &bytes) => Read::Damaged,
        _ => Read::Unusable,
    }
}

/// Tries of a prefs file that cannot be read when the session starts, and the pause between.
pub(crate) const READ_TRIES: u32 = 3;
pub(crate) const READ_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// The prefs in `cell` for the file `p`, read from it once, when the cache has nothing for it yet
/// (under the cache's lock, so a save meanwhile is never replaced by the older file). That one
/// read decides the session: every copy of the settings comes from it.
/// - A damaged file: the defaults, the file kept as a `.bad` copy (the next save replaces it).
/// - A file that cannot be read, tried [`READ_TRIES`] times (a virus scanner or a sync tool may
///   hold it a moment): the defaults, and the session is untrusted, so nothing ever writes the
///   file: saving the defaults would replace the user's real settings. [`unsaved_session`] says so.
fn fill(cell: &std::sync::Arc<CacheCell>, p: &std::path::Path) -> Snapshot {
    let mut c = lock(cell);
    if let Some(c) = c.as_ref().filter(|c| c.path == p) { return c.prefs.clone(); }
    remove_stale_temp(p);
    let mut read = read_file(p);
    for _ in 1..READ_TRIES {
        if !matches!(read, Read::Unusable) { break; }
        std::thread::sleep(READ_PAUSE);
        read = read_file(p);
    }
    let (mut m, untrusted) = match read { Read::Prefs(m) => (m, false), Read::Damaged => (Map::new(), false), Read::Unusable => (Map::new(), true) };
    drop_plugin_keys(&mut m);
    legacy_mail_layout(&mut m);
    let mut migrated = crate::shared_mail::migrate_all_folders(&mut m, None);
    migrated |= crate::device_sync::upgrade_switches(&mut m);
    migrated |= m.remove(RETIRED_MCP_SWITCH).is_some();
    let prefs: Snapshot = std::sync::Arc::new(m);
    *c = Some(Cache { path: p.to_path_buf(), prefs: prefs.clone(), seq: 0, pending: migrated, untrusted, write_error: None });
    drop(c);
    if migrated {
        let cell = cell.clone();
        std::thread::spawn(move || {
            let _write = WRITE.lock();
            write_save(&cell, 0, &write_file);
        });
    }
    prefs
}

/// What the plugin platform of mdmail 0.2 kept in prefs.json: the switched-on list, the
/// consent grants and file bindings, each plugin's own settings and a one-off notice.
const PLUGIN_KEYS: [&str; 5] = ["enabledPlugins", "pluginBindings", "pluginGrants", "pluginSettings", "pluginsOffNoticeShown"];

/// Forget the plugin keys an older mdmail left in the prefs (or in an exported settings file).
/// Nothing reads them any more; the next save writes the file without them.
fn drop_plugin_keys(prefs: &mut Map<String, Value>) {
    for k in PLUGIN_KEYS { prefs.remove(k); }
}

/// The settings file could not be read when this session started: changes are kept until the
/// program quits but never saved (the app says so once).
pub(crate) fn unsaved_session() -> bool {
    let p = path();
    let cell = cache();
    let _ = fill(&cell, &p);
    let c = lock(&cell);
    c.as_ref().is_some_and(|c| c.path == p && c.untrusted)
}

/// Why the newest settings could not be written to the file, while that is so: the values are
/// kept in memory and written again by [`retry_save`], by the next save or at exit.
pub(crate) fn write_failure() -> Option<String> {
    let p = path();
    lock(&cache()).as_ref().filter(|c| c.path == p).and_then(|c| c.write_error.clone())
}

/// Writes the newest settings again after a failed write. The error when it fails again.
pub(crate) fn retry_save() -> Result<(), String> {
    let _w = WRITE.lock();
    let cell = cache();
    flush_save(&cell, &write_file);
    match write_failure() { Some(e) => Err(e), None => Ok(()) }
}

/// What the window says when a write failed (the one wording, for the notice and the tests).
pub(crate) fn write_failure_notice(error: &str) -> String {
    let place = page_def(page::TROUBLESHOOTING).map_or("", |p| p.label);
    format!("Could not save your settings: {error}. They apply until you quit. Choose Save settings again under {place} to retry.")
}

/// The keys whose value differs between two sets of prefs (set, changed or removed), sorted.
pub(crate) fn changed_keys(before: &Map<String, Value>, after: &Map<String, Value>) -> Vec<String> {
    let mut keys: Vec<String> = before.keys().chain(after.keys()).filter(|k| before.get(*k) != after.get(*k)).cloned().collect();
    keys.sort();
    keys.dedup();
    keys
}

/// Remove the temporary files an earlier run left when it stopped mid-write
/// (`prefs.json.<pid>-<n>.tmp` of another process, untouched for a minute; this one's may be in use).
pub(crate) fn remove_stale_temp(p: &std::path::Path) {
    const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(60);
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return };
    let pre = format!("{}.", name.to_string_lossy());
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        let Some(mid) = n.strip_prefix(&pre).and_then(|r| r.strip_suffix(".tmp")) else { continue };
        let Some((pid, seq)) = mid.split_once('-') else { continue };
        if pid.parse::<u32>().is_err() || seq.parse::<u64>().is_err() { continue; }
        // a write of another instance may be under way: only files untouched for a minute go
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= STALE_AFTER);
        if !old { continue; }
        if pid != std::process::id().to_string() { let _ = std::fs::remove_file(e.path()); }
    }
}

/// The prefs as last saved.
fn current() -> Snapshot { fill(&cache(), &path()) }

/// The prefs as last saved, without copying them (read-only; a later save makes a new snapshot).
pub(crate) fn snapshot() -> Snapshot { current() }

/// Writes a prefs file (the real one: [`write_file`]; tests pass their own).
type Writer<'a> = &'a dyn Fn(&std::path::Path, &Map<String, Value>) -> std::io::Result<()>;

/// Start a save: from now on every load gets `prefs`; the file is still to be written. The save's
/// number, for [`write_save`], and whether the session is untrusted (the file is never written).
/// The caller has filled the cache for `path` first ([`fill`]), so the session's one read
/// decided that.
fn begin_save(cell: &CacheCell, path: std::path::PathBuf, prefs: Snapshot) -> (u64, bool) {
    let mut c = lock(cell);
    let seq = c.as_ref().map_or(0, |c| c.seq) + 1;
    let untrusted = c.as_ref().is_some_and(|c| c.path == path && c.untrusted);
    *c = Some(Cache { path, prefs, seq, pending: true, untrusted, write_error: None });
    (seq, untrusted)
}

/// Write save `seq` to its file (the caller holds [`WRITE`]): nothing when a newer save
/// superseded it (that one's own write follows), it has landed already (a flush) or the session
/// is untrusted. A write that fails stays pending, for the flush at exit. Whether it wrote.
fn write_save(cell: &CacheCell, seq: u64, write: Writer) -> bool {
    let job = lock(cell).as_ref().filter(|c| c.seq == seq && c.pending && !c.untrusted).map(|c| (c.path.clone(), c.prefs.clone()));
    let Some((p, prefs)) = job else { return false };
    if let Err(e) = write(&p, &prefs) {
        if let Some(c) = lock(cell).as_mut().filter(|c| c.seq == seq) { c.write_error = Some(e.to_string()); }
        return false;
    }
    if let Some(c) = lock(cell).as_mut().filter(|c| c.seq == seq) { c.pending = false; c.write_error = None; }
    true
}

/// Write the newest save if it has not landed yet (the caller holds [`WRITE`]). Whether it wrote.
fn flush_save(cell: &CacheCell, write: Writer) -> bool {
    let seq = lock(cell).as_ref().filter(|c| c.pending).map(|c| c.seq);
    seq.is_some_and(|s| write_save(cell, s, write))
}

pub(crate) fn get_bool(p: &Map<String, Value>, key: &str, default: bool) -> bool {
    p.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

pub(crate) fn get_str(p: &Map<String, Value>, key: &str, default: &str) -> String {
    p.get(key).and_then(|v| v.as_str()).unwrap_or(default).to_string()
}

fn get_int(p: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match p.get(key) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

/// [`Settings::bool`] on the prefs as last saved, without copying them (one value, read once).
pub(crate) fn bool_pref(key: &str, default: bool) -> bool { get_bool(&current(), key, default) }

/// [`Settings::str`] on the prefs as last saved, without copying them.
pub(crate) fn str_pref(key: &str, default: &str) -> String { get_str(&current(), key, default) }

/// The mail layout as it applies: `focus` (the message list alone) or `split`. The "Reading pane
/// at bottom" layout was removed because it behaved like Split pane, so `horizontal`, saved by an
/// earlier version or synced from another device, and any other value is Split pane.
pub(crate) fn mail_layout(p: &Map<String, Value>) -> &'static str {
    if get_str(p, "mailLayout", "split") == "focus" { "focus" } else { "split" }
}

/// [`mail_layout`] of the prefs as last saved.
pub(crate) fn mail_layout_pref() -> &'static str { mail_layout(&current()) }

/// A saved `mailLayout` of `horizontal` becomes `split`.
fn legacy_mail_layout(p: &mut Map<String, Value>) {
    if p.get("mailLayout").and_then(Value::as_str) == Some("horizontal") { p.insert("mailLayout".into(), json!("split")); }
}

/// [`Settings::int`] on the prefs as last saved, without copying them.
#[allow(dead_code)]
pub(crate) fn int_pref(key: &str, default: i64) -> i64 { get_int(&current(), key, default) }

pub(crate) fn sync_saved(prefs: &Map<String, Value>) {
    crate::settings_sync::local_saved(prefs);
    crate::device_sync::changed();
}

/// Write the prefs file whole or not at all: a temporary file in the same folder, renamed over it
/// (a crash or a full disk mid-write leaves the old file, never half of one).
pub(crate) fn write_file(p: &std::path::Path, prefs: &Map<String, Value>) -> std::io::Result<()> {
    let text = serde_json::to_string(prefs).map_err(std::io::Error::other)?;
    write_text(p, &text)
}

pub(crate) fn write_text(p: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = p.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "prefs.json".into());
    // a name of its own per write: tests write the shared file from several threads
    let tmp = dir.join(format!("{name}.{}-{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let res = std::fs::File::create(&tmp).and_then(|mut f| { f.write_all(text.as_bytes())?; f.sync_all() })
        .and_then(|_| rename_over(&tmp, p));
    if res.is_err() { let _ = std::fs::remove_file(&tmp); }
    res
}

/// Rename `from` over `to`, again after a moment while another program (a virus scanner, the
/// search indexer) has `to` open, which Windows reports as access denied.
fn rename_over(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            // access denied, or ERROR_SHARING_VIOLATION (32) from a program that opened it without sharing
            Err(e) if (e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(32)) && tries + 1 < READ_TRIES => {
                tries += 1;
                std::thread::sleep(READ_PAUSE);
            }
            r => return r,
        }
    }
}

#[derive(Default)]
pub struct Account {
    pub username: String,
    pub kind: String,
    pub email: String,
    pub server: String,
    pub auth: String,
}

pub struct Settings {
    /// Parsed once per process: settings are loaded on hot paths (every message opened).
    schema: std::sync::Arc<Value>,
    pub prefs: Map<String, Value>,
}

fn schema() -> std::sync::Arc<Value> {
    static S: std::sync::OnceLock<std::sync::Arc<Value>> = std::sync::OnceLock::new();
    S.get_or_init(|| std::sync::Arc::new(serde_json::from_str(SCHEMA).expect("settings schema"))).clone()
}

fn path() -> std::path::PathBuf {
    #[cfg(test)]
    if let Some(p) = TEST_PATH.with(|p| p.borrow().clone()) { return p; }
    crate::fresh_start::prefs_path(&crate::config_dir())
}

/// Keep the preferences shared by the whole app when its account storage is replaced.
pub(crate) fn device_preference(key: &str) -> bool {
    if crate::folders::APPEARANCE_KEYS.contains(&key)
        || matches!(key, "preferredIdentityIds" | crate::identities::KEY_REPLY_ONLY | crate::shared_mail::ALL_FOLDERS | "sharedCalendarColors" | "pinnedFolders" | "emailKeywords"
            | "birthdayCalendarColor" | "emailTemplates" | "signatures" | "forwardTo" | "forwardEnabled"
            | "retentionConsent" | "calendarSubscriptions" | "calendarReminderHistory" | "phishingReportAddress"
            | "notificationMutes" | "trustedSenders" | "trustedSendersFrom" | "trustedSendersAddressBook"
            | "subAddressTags" | "explicitSettings")
    {
        return false;
    }
    let schema = schema();
    crate::settings_sync::is_synced(key)
        || schema["preferences"].get(key).is_some()
        || schema["tabs"].as_array().into_iter().flatten().flat_map(|tab| tab["rows"].as_array().into_iter().flatten())
            .any(|row| row["key"] == key)
        || matches!(key, "theme" | "accent" | "locale" | "language" | "zoom" | "settingsSyncDisabled")
}

/// The extracted schema, for settings sync's type checks.
pub(crate) fn schema_value() -> std::sync::Arc<Value> { schema() }

/// The values a select row offers when they come from mdmail's own list (see
/// `option_override`), for settings sync's type checks.
pub(crate) fn option_values(key: &str) -> Option<Vec<Value>> { option_override(key).map(|o| o.into_iter().map(|(v, _)| v).collect()) }

/// Keyless controls in the extracted schema that map to a known setting.
fn key_for_label(label: &str) -> Option<&'static str> {
    match label {
        "Light or dark" => Some("theme"),
        "Check spelling and grammar while I type" => Some("proofreading"),
        // Bulwark's persisted calendar viewMode (S-keyless-049)
        "Calendar opens in" => Some(crate::calendar::VIEW_MODE_KEY),
        // Settings > Files: fields of Bulwark's `filesSettings` object (src/files_view.rs)
        l => crate::files_view::row_key(l),
    }
}

/// Options the extractor could not resolve (built from constants in Bulwark's code).
/// Text the schema extractor copied from Bulwark's code instead of a value: a template
/// (`${size}`, ``t(`text_size.``), a JavaScript field (`option.label`, `i.id`) or an expression.
/// Such an option is never shown (Settings > Notifications showed "option.label").
fn unresolved(t: &str) -> bool {
    let field = t.split_once('.').is_some_and(|(a, b)| !a.is_empty() && a.len() <= 8 && a.chars().all(|c| c.is_ascii_lowercase())
        && !b.is_empty() && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    field || t.contains("${") || t.contains('`') || t.contains("&&") || t.contains("t(")
}

fn option_override(key: &str) -> Option<Vec<(Value, &'static str)>> {
    if key.starts_with("files:") { return crate::files_view::row_options(key); }
    Some(match key {
        "defaultReplyMode" => vec![(json!("reply"), "Reply"), (json!("replyAll"), "Reply all")],
        "protocolOpenMode" => vec![(json!("active-session"), "In the current account"), (json!("new-tab"), "Ask before opening")],
        "sendDelaySeconds" => vec![(json!(0), "Off"), (json!(5), "5 seconds"), (json!(10), "10 seconds"), (json!(20), "20 seconds"), (json!(30), "30 seconds")],
        // Bulwark UNREAD_SECTION_SIZES
        "mvUnreadSectionSize" => vec![(json!(5), "5 messages"), (json!(10), "10 messages"), (json!(15), "15 messages"), (json!(20), "20 messages"), (json!(25), "25 messages"), (json!(50), "50 messages")],
        "theme" => vec![(json!("system"), "System"), (json!("light"), "Light"), (json!("dark"), "Dark"), (json!("warm"), "Warm"), (json!("cool"), "Cool")],
        // the accent: the brand's own, Windows', a swatch of the mockups, or a colour typed
        ACCENT_KEY => ACCENTS.iter().map(|(v, l)| (json!(v), *l)).collect(),
        "menuShadow" => vec![(json!("none"), "None"), (json!("soft"), "Soft"), (json!("normal"), "Normal"), (json!("strong"), "Strong")],
        // Bulwark FONT_SIZES
        // the Accessibility schema says "Same as above", but that page has no font row above it
        "plainTextFont" => vec![(json!("sans"), "Same as the app"), (json!("mono"), "Monospace")],
        "fontSize" => vec![(json!("small"), "Small (87%)"), (json!("medium"), "Normal (100%)"), (json!("large"), "Large (112%)"), (json!("x-large"), "Larger (125%)"),
            (json!("xx-large"), "Extra large (150%)"), (json!("xxx-large"), "Huge (175%)"), (json!("huge"), "Maximum (200%)")],
        // Bulwark MAIL_TEXT_SCALES, MAIL_MIN_FONT_SIZES, TOAST_DURATIONS
        "mailTextScale" => vec![(json!(0.0), "Same as Text size"), (json!(0.875), "87%"), (json!(1.0), "100%"), (json!(1.125), "112%"),
            (json!(1.25), "125%"), (json!(1.5), "150%"), (json!(1.75), "175%"), (json!(2.0), "200%")],
        "mailMinFontSize" => vec![(json!(0), "No minimum"), (json!(12), "12 px"), (json!(14), "14 px"), (json!(16), "16 px"), (json!(18), "18 px")],
        "toastDuration" => vec![(json!(5), "5 seconds"), (json!(10), "10 seconds"), (json!(20), "20 seconds"), (json!(60), "1 minute"), (json!(0), "Until I close them")],
        "hoverActionsMode" => vec![(json!("inline"), "In the row"), (json!("floating"), "Floating in a corner")],
        "hoverActionsCorner" => vec![(json!("top-right"), "Top right"), (json!("top-left"), "Top left"), (json!("bottom-right"), "Bottom right"), (json!("bottom-left"), "Bottom left")],
        crate::calendar::VIEW_MODE_KEY => vec![(json!("month"), "Month"), (json!("week"), "Week"), (json!("day"), "Day"), (json!("agenda"), "Agenda")],
        // Bulwark EVENT_LENGTHS (lib/calendar-event-length.ts)
        "defaultEventLength" => crate::calendar::EVENT_LENGTHS.iter().map(|&m| (json!(m), crate::calendar::event_length_label(m))).collect(),
        "calendarDayStartHour" => (0..13).map(|h| (json!(h), ["0:00","1:00","2:00","3:00","4:00","5:00","6:00","7:00","8:00","9:00","10:00","11:00","12:00"][h as usize])).collect(),
        "calendarDayEndHour" => (13..=24).map(|h| (json!(h), ["13:00","14:00","15:00","16:00","17:00","18:00","19:00","20:00","21:00","22:00","23:00","24:00"][(h - 13) as usize])).collect(),
        // Bulwark ReadReceiptResponse (privacy-settings.tsx)
        "readReceiptResponse" => vec![(json!("ask"), "Ask each time"), (json!("always"), "Always send"), (json!("never"), "Never send")],
        "writingLanguage" => vec![(json!("auto"), "Use system language"), (json!("en"), "English"), (json!("de"), "German"), (json!("fr"), "French"), (json!("es"), "Spanish"), (json!("tr"), "Turkish")],
        // Bulwark NOTIFICATION_SOUNDS (lib/notification-sound.ts) with its English labels
        // (locales/en: notification_settings.sounds.*); notify::Tone plays them
        crate::notify::TONE_KEY => crate::notify::Tone::ALL.iter().map(|t| (json!(t.id()), t.label())).collect(),
        _ => return None,
    })
}

/// Reading > Message engine (Windows with the Servo reader): 0 the system's engine, 1 Servo
/// (`ui::webview::servo::ENGINE_KEY` reads it).
pub const MESSAGE_ENGINE_KEY: &str = "desktop.messageEngine";

/// Whether Reading offers the message engine choice: builds with the Servo reader. A test on
/// this thread can turn it on to check the row in other builds.
pub(crate) fn offers_message_engine() -> bool {
    #[cfg(test)]
    if OFFER_ENGINE_IN_TEST.with(std::cell::Cell::get) { return true; }
    cfg!(feature = "servo-reader")
}

#[cfg(test)]
thread_local! {
    pub(crate) static OFFER_ENGINE_IN_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Appearance > Colour: the key of the accent choice, and its custom colour.
pub const ACCENT_KEY: &str = "accent";
pub const ACCENT_CUSTOM_KEY: &str = "accentCustom";

/// Settings sidebar preference, stored on this device and included in manual backups.
pub(crate) const SHOW_ADVANCED_KEY: &str = "settings.showAdvanced";
/// The accent choices: the value saved and the label. The swatches are the mockups' (settings-appearance).
pub const ACCENTS: [(&str, &str); 10] = [
    ("theme", "Default (brand)"), ("system", "System accent"), ("#0f6cbd", "Blue"), ("#0f7b5f", "Green"), ("#7a3fbf", "Purple"),
    ("#c42b1c", "Red"), ("#c8590a", "Orange"), ("#a0287a", "Magenta"), ("#4a5560", "Slate"), ("custom", "Custom colour"),
];

/// Rows of the extracted schema that are left out on purpose, each with the reason. The settings
/// that meant nothing in this desktop app are gone from the schema itself, with their defaults,
/// sync entries and backup keys (see [`removed_key`]); only a row that stands in for a working
/// control stays here. A test keeps every other row with a key read by some code
/// (`every_shown_row_is_read_somewhere`).
pub const NOT_APPLICABLE: [(&str, &str); 1] = [
    ("proofreading", "Bulwark's proofreading add-on; 'Underline misspelled words' checks spelling here"),
];

/// Settings that an earlier version showed or stored and that no longer do anything. Nothing
/// offers, defaults, syncs or reads them any more. A settings file, a backup or an Inbox or Files
/// sync payload that still holds one loads as before and the value is ignored (a backup counts it
/// with the retired settings it skips); a sync never publishes it again.
pub(crate) fn removed_key(key: &str) -> bool { REMOVED_KEYS.contains(&key) }

const RETIRED_MCP_SWITCH: &str = "deviceSync.only.mcp";

/// The keys [`removed_key`] knows.
pub(crate) const REMOVED_KEYS: [&str; 45] = [
    // accessibility keys of Bulwark that were imported, defaulted and synced but never read
    "reduceTransparency", "showColorNames", "appFont", "readingMask", "pauseAnimatedImages",
    "focusRing", "focusAlwaysVisible", "largeTargets", "largeCursor", "openOnHover",
    "nativeScrollbars", "readAloudRate", "readAloudVoice", "composeFontFamily", "composeFontSize",
    "visualAlerts", "announceNewMail", "announceRowPreview", "simpleMode", "simpleModePagedList",
    "showAccessibilityButton",
    // rows that were hidden because the feature is cut or does not exist on the desktop
    "uiStyle", "proInterface", "debugMode", "keepAppsLoaded", "showOnboardingOnNewDevices",
    "rtlEditingSupport", "listColumns", "messageListOrderScope", "swipeLeftAction", "swipeRightAction",
    "sidebarAccountSwitcher", "showRailAccountList", "showContactsDirectory",
    // the Compose button's place, the app-wide time zone (the OS zone is used), the advanced switch
    "composePlacement", "timeZone", "showAdvancedSettings",
    // old copies: the assistant file's reader switches, and top-level aliases of other settings
    "renderMode", "remoteImages", "showHiddenFiles", "autoTrustSenders", "vacationCalendarBlocks",
    // Windows' Mica and Acrylic window backdrop: gone, the window draws opaque everywhere
    "backdrop",
    // the Corner radius choice: it reached only part of the mail window, so it is gone
    "cornerRadius",
    RETIRED_MCP_SWITCH,
];

/// Whether `key`'s row is left out (see [`NOT_APPLICABLE`]).
pub fn not_applicable(key: &str) -> bool { NOT_APPLICABLE.iter().any(|(k, _)| *k == key) }

/// Defaults that differ from the extracted schema's: what the app does on a fresh profile, so the
/// row shows it. Every reader goes through [`default_bool`] / [`Settings::flag`], or uses the same
/// literal (a test compares each reader's literal with the row's default).
pub const ROW_DEFAULTS: [(&str, bool); 2] = [
    // the list has always been grouped by date in mdmail (Bulwark's default is off)
    ("groupListByDate", true),
    // the day and week views show the whole day until the user limits them
    ("calendarLimitHours", false),
];

pub(crate) const ASSISTANT_TOGGLES: [&str; 6] = ["groupListByDate", "showPreview", "showTagChips",
    "showAttachmentChips", "showVerificationCodes", "tintListRowsByTag"];

/// The default a toggle row shows and its readers use: [`ROW_DEFAULTS`], else the schema's.
pub fn default_bool(key: &str) -> bool {
    if let Some((_, v)) = ROW_DEFAULTS.iter().find(|d| d.0 == key) { return *v; }
    schema()["tabs"].as_array().into_iter().flatten().flat_map(|t| t["rows"].as_array().into_iter().flatten())
        .find(|r| r["key"] == key).and_then(|r| r["default"].as_bool()).unwrap_or(false)
}

/// [`Settings::flag`] on the prefs as last saved.
pub(crate) fn flag_pref(key: &str) -> bool { bool_pref(key, default_bool(key)) }

/// Labels and help that say what the row does in mdmail (the extracted text promised more).
const ROW_TEXT: &[(&str, &str, &str)] = &[
    (crate::calendar::VIEW_MODE_KEY, "Calendar opens in", "The view the calendar shows when you open it. Picking Month, Week, Day or Agenda in the calendar changes it too."),
    // the theme cards have no row of their own: the heading says what System does
    ("theme", "Light or dark", ""),
    ("density", "Density", "Spacing in mail, contacts, files and the calendar agenda."),
    ("showToolbarLabels", "Show toolbar labels", "Show words beside message toolbar buttons where there’s room."),
    ("mvInboxType", "Inbox type", "Show your newest unread messages above the rest of the Inbox."),
    ("plainTextMode", "Plain text only", "Replies and forwards go out as plain text too, with the original as \"> \" lines, and signatures are edited as plain text. New messages are written and sent as plain text, without the formatting toolbar."),
    ("replyUnderMessage", "Replies under the message", "A reply or forward opens in the reading pane below its message, which folds to one line above it. When off, it takes the whole reading pane, like a new message."),
    ("underlineLinks", "Underline links", "Underline message links so they don’t depend on colour."),
    ("unreadCountStyle", "Unread counts", "How folders and the navigation bar show unread mail."),
    ("mailTextScale", "Message text size", "Override the app’s text size for the text inside messages."),
    ("fontSize", "Text size", "Scale app text. Messages use this size unless you set their scale separately."),
    ("sendConfirmation", "Confirm before sending", "Press Send twice to send a message."),
    ("toastDuration", "Notification duration", "Choose how long notices like “Message sent” stay on screen. Problem notices stay at least 12 seconds."),
    ("plainTextFont", "Plain text mail font", "For messages sent without formatting."),
    ("a11y.reset", "Reset accessibility settings", "Restore this page’s defaults, including its text sizes and confirmations."),
    ("files:defaultViewMode", "Show files as", "Choose the layout of the file browser."),
    ("files:defaultSortKey", "Default sort", "Choose which property determines file order."),
    ("files:defaultSortDir", "Sort direction", ""),
    ("files:showIcons", "Show file icons", "Show icons beside files and folders."),
    ("files:coloredIcons", "Coloured icons", "Use colours for file-type icons."),
    ("files:showThumbnails", "Show thumbnails", "Use image previews instead of generic icons."),
    ("files:showHiddenFiles", "Show hidden files", "Show files and folders whose names start with a dot."),
    ("groupListByDate", "Group by date", "Show messages under date headers such as Today, Yesterday and Last week. Only applies while the list is sorted by date."),
    // Bulwark's Email tags > Nested tags (S-nestedTags): mdmail lists the tags in the sidebar
    ("nestedTags", "Show tags as a tree", "Nest tags underneath other tags, as Work/Clients under Work. Parents open and close like folders; one that is not a tag itself is a heading."),
    // Bulwark's is a note of the server's policy; here mdmail deletes, by `retention`'s rules
    ("retentionTrashDays", "Trash retention (days)", "Delete older messages permanently after you confirm on this computer for this account. Leave blank or enter 0 to turn off mdmail’s cleanup."),
    ("retentionJunkDays", "Spam retention (days)", "Delete older Spam permanently after you confirm on this computer for this account. Leave blank or enter 0 to turn off mdmail’s cleanup."),
];

/// The Text size option a stored value shows: Bulwark's older "extra-large" is "x-large" (the same
/// scale in `a11y::font_scale`); anything unknown shows Normal.
fn font_size_choice(v: Option<&Value>) -> &'static str {
    match v.and_then(Value::as_str) {
        Some("extra-large") => "x-large",
        Some(s) => ["small", "medium", "large", "x-large", "xx-large", "xxx-large", "huge"].into_iter().find(|o| *o == s).unwrap_or("medium"),
        None => "medium",
    }
}

fn row_text(key: &str) -> Option<(&'static str, &'static str)> { ROW_TEXT.iter().find(|t| t.0 == key).map(|t| (t.1, t.2)) }

/// Settings > Composing's row descriptions, as the approved round 3 page words them. The spell
/// check and suggestion rows still say what Device sync backs up (reviews 42-05, 42-09).
fn composing_desc(key: &str) -> Option<String> {
    Some(match key {
        "plainTextMode" => "Write and send plain text, including replies, forwards and signatures.".into(),
        "smartGreetingsEnabled" => "Suggest greetings, sign-offs and frequently used text. Press Tab to accept a suggestion or Esc to dismiss it. Frequent text and counts are backed up when Device sync is on.".into(),
        "spellCheck" => format!("Use {} in your writing language. Right-click a word for suggestions. Your dictionary and learned names are backed up when Device sync is on.", crate::platform::spell_engine_name()),
        "replyUnderMessage" => "Open replies and forwards below the original message.".into(),
        "replyIdentityMatch" => "Use configured addresses only, or also use other addresses on your own domains as catch-all aliases.".into(),
        "signatureNewMailEnabled" => "Insert the sending address\u{2019}s signature in new messages. To edit its text, open Your addresses in Account.".into(),
        _ => return None,
    })
}

/// The Email tags section's new-tag rows (Settings > Folders): the name typed and its colour,
/// and the button that makes the tag.
pub const TAG_NEW_NAME: &str = "tag.new.name";
pub const TAG_NEW_COLOUR: &str = "tag.new.colour";
pub const TAG_NEW_CREATE: &str = "tag.new.create";

/// Settings that Bulwark shows on two pages: the one page mdmail shows each on (the schema row on
/// any other page is left out; the home page builds or borrows it, see `Settings::arrange`).
/// Text size, Message text size, Show messages as, Plain text mail font, the Actions button,
/// Unread counts, Notification duration and the three Confirm rows are on Accessibility, as in
/// Bulwark (settings-plan.md lane 10): their schema rows are native there; only Plain text mail font,
/// which the Reading tab of the schema also has, needs an entry.
pub const HOME: &[(&str, &str)] = &[
    ("plainTextFont", "accessibility"),
    ("filenameSpaceReplacement", "reading"), ("filenameLowercase", "reading"), ("filenameStripDiacritics", "reading"),
    ("filenameCollapseSeparators", "reading"), ("postExportAction", "reading"),
    ("autoSelectReplyIdentity", "composing"), ("replyIdentityMatch", "composing"),
    ("signaturePosition", "composing"), ("signatureNewMailEnabled", "composing"),
    ("signatureReplyForwardEnabled", "composing"), ("signatureSeparatorEnabled", "composing"),
    ("deleteAction", "message_list"), ("archiveMode", "message_list"),
    ("confirmBulkDelete", "message_list"), ("permanentlyDeleteJunk", "message_list"),
    ("retentionTrashDays", "message_list"), ("retentionJunkDays", "message_list"),
];

/// The schema tab of the page that shows `key`: its home when Bulwark shows it on two pages, the
/// page whose layout names it, or the schema tab that holds its row. For Files sync's "This
/// device only" switches, which follow the pages.
pub(crate) fn page_tab(key: &str) -> Option<String> {
    if let Some((_, tab)) = HOME.iter().find(|(k, _)| *k == key) { return Some((*tab).into()); }
    let named = |w: &str| !key.is_empty() && (key == w || (w.ends_with(':') && key.starts_with(w)));
    for tab in ["appearance", "message_list", "reading", "composing", "calendar", "notifications"] {
        if layout(tab).is_some_and(|groups| groups.iter().any(|(_, _, keys)| keys.iter().any(|w| named(w)))) {
            return Some(tab.into());
        }
    }
    let schema = schema();
    schema["tabs"].as_array().into_iter().flatten()
        .find(|tab| tab["rows"].as_array().into_iter().flatten().any(|row| row["key"] == key))
        .and_then(|tab| tab["id"].as_str().map(String::from))
}

fn home_elsewhere(key: &str, tab: &str) -> bool { HOME.iter().any(|(k, h)| *k == key && *h != tab) }

/// Bulwark's interface layout. It has no row and moves nothing here; a profile that chose its
/// Mountain View value keeps the unread-first Inbox ([`inbox_type`]), so the key is still read,
/// imported and synced.
pub(crate) const INTERFACE_LAYOUT: &str = "interfaceLayout";

/// The Inbox type as it applies: chosen, or Bulwark's unread-first Inbox for a profile that chose
/// its Mountain View layout (the only thing that layout changed here), else the plain Inbox.
pub fn inbox_type(p: &Map<String, Value>) -> &'static str {
    match p.get("mvInboxType").and_then(Value::as_str) {
        Some("unread-first") => "unread-first",
        Some(_) => "default",
        None if get_str(p, INTERFACE_LAYOUT, "default") == "mountain-view" => "unread-first",
        None => "default",
    }
}

/// A Bulwark settings file: its `mvInboxType` only counts when its Mountain View layout was
/// chosen or the user chose the Inbox type (`explicitSettings`). Bulwark stores its default
/// ("unread-first") for everyone, which here would turn the unread-first Inbox on in every layout.
pub fn migrate_inbox_type(state: &mut Map<String, Value>) {
    if !state.contains_key("mvInboxType") { return; }
    let mountain = state.get(INTERFACE_LAYOUT).and_then(Value::as_str) == Some("mountain-view");
    let chosen = state.get("explicitSettings").and_then(|v| v.as_array()).is_some_and(|a| a.iter().any(|x| x == "mvInboxType"));
    if !mountain && !chosen { state.remove("mvInboxType"); }
}

/// One part of a Settings page: the rows of one source (a tab of the schema, or one mdmail
/// builds, see [`Settings::source_rows`]), all of them or only some of its sections.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub tab: &'static str,
    only: &'static [&'static str],
    except: &'static [&'static str],
}

const fn all(tab: &'static str) -> Part { Part { tab, only: &[], except: &[] } }

impl Part {
    /// The rows of the sections this part takes.
    fn pick(&self, rows: Vec<SettingRow>) -> Vec<SettingRow> {
        if self.only.is_empty() && self.except.is_empty() { return rows; }
        let mut cur = String::new();
        rows.into_iter().filter(|r| {
            if r.kind == "section" { cur = r.label.clone(); }
            (self.only.is_empty() || self.only.contains(&cur.as_str())) && !self.except.contains(&cur.as_str())
        }).collect()
    }
}

/// A page of Settings: its place in the list and the parts its rows come from, in order.
/// `aliases` are the ids of the pages it took in (the automation and links still open them).
#[derive(Debug)]
pub struct PageDef {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub parts: &'static [Part],
    pub aliases: &'static [&'static str],
    /// Labels the page had before, so search still finds it by them.
    pub earlier_names: &'static [&'static str],
}

/// The page ids, once: a page is named by these everywhere, never by a string typed again.
pub mod page {
    pub const ACCOUNT: &str = "account";
    pub const GENERAL: &str = "general";
    pub const APPEARANCE: &str = "appearance";
    pub const ACCESSIBILITY: &str = "accessibility";
    pub const NOTIFICATIONS: &str = "notifications";
    pub const SECURITY: &str = "security";
    pub const READING: &str = "reading";
    pub const COMPOSING: &str = "composing";
    pub const FOLDERS: &str = "folders";
    pub const CALENDAR: &str = "calendar";
    pub const CONTACTS: &str = "contacts";
    pub const FILES: &str = "files";
    pub const AI: &str = "ai";
    pub const BACKUP: &str = "backup";
    pub const TROUBLESHOOTING: &str = "troubleshooting";
    pub const ABOUT: &str = "about";
    pub const MESSAGE_LIST: &str = "message_list";
    // Lane 7: Deleting & retention became sections of Message list; its old id stays an alias.
    pub const RETENTION: &str = "retention";
    pub const PRIVACY: &str = "privacy";
    // Old ids kept as aliases (settings-plan.md §6.2): `sync` was Backup & sync's id, `addresses`
    // was Addresses & signatures' (Account took it in, lane 4).
    pub const SYNC: &str = "sync";
    pub const ADDRESSES: &str = "addresses";
    // Lane 5: Rules & auto-reply split into Filters and Out of office (`rules` stays an alias of
    // Filters), and Recover deleted items left Deleting & retention (`recover` is its alias).
    pub const FILTERS: &str = "filters";
    pub const VACATION: &str = "vacation";
    pub const RECOVERY: &str = "recovery";
    // The ids the reorganisation (docs/bulwark-1.22.2/settings-plan.md §7) moves pages to. Lane 6
    // made `desktop` a page; `organize` is still an alias of Folders & tags.
    pub const DESKTOP: &str = "desktop";
    pub const ORGANIZE: &str = "organize";
}

/// The pages, grouped as current mail apps group them (v28-settings: 23 pages became these).
/// The keys of Account's read-only details: the page finds them by key, never by their words
/// (an address or a saved account can carry the same words as its name).
pub mod account_detail {
    pub const EMAIL: &str = "account.email";
    pub const USERNAME: &str = "account.username";
    pub const KIND: &str = "account.type";
    pub const SERVER: &str = "account.server";
    pub const AUTH: &str = "account.auth";
}

pub const PAGES: [PageDef; 22] = [
    PageDef { id: page::ACCOUNT, label: "Account", group: "accounts", parts: &[all("account"), all("addresses"), Part { tab: "appearance", only: &["Multiple accounts"], except: &[] }], aliases: &[page::ADDRESSES, "identities"], earlier_names: &["Accounts", "Account & addresses", "Addresses & signatures", "Addresses"] },
    PageDef { id: page::SECURITY, label: "Password & sign-in", group: "accounts", parts: &[all("security"), all("admin")], aliases: &["admin"], earlier_names: &["Security"] },
    PageDef { id: page::PRIVACY, label: "Privacy & security", group: "accounts", parts: &[all("privacy")], aliases: &[], earlier_names: &["Remote content"] },
    PageDef { id: page::NOTIFICATIONS, label: "Notifications", group: "top", parts: &[all("notifications")], aliases: &[], earlier_names: &[] },
    PageDef { id: page::GENERAL, label: "General", group: "top", parts: &[all("general")], aliases: &[], earlier_names: &[] },
    // always shown: the app is always the desktop app, and every row works on each platform. "General" is not an earlier name: the lane-1 test forbids an earlier name equal to a current label.
    PageDef { id: page::DESKTOP, label: "Desktop app", group: "top", parts: &[all("desktop"), all("mailapp")], aliases: &[], earlier_names: &["Default mail app", "Startup", "Link handling"] },
    PageDef { id: page::APPEARANCE, label: "Appearance", group: "top", parts: &[Part { tab: "appearance", only: &[], except: &["Multiple accounts"] }], aliases: &[], earlier_names: &[] },
    PageDef { id: page::ACCESSIBILITY, label: "Accessibility", group: "top", parts: &[all("accessibility")], aliases: &[], earlier_names: &[] },
    PageDef { id: page::MESSAGE_LIST, label: "Message list", group: "mail", parts: &[all("message_list")], aliases: &[page::RETENTION, "spam"], earlier_names: &["Deleting & retention", "Deleting & archiving", "Retention"] },
    // `spam` was the old Spam page's id: its score setting is gone, and Spam's retention and
    // permanent delete are on Message list
    PageDef { id: page::READING, label: "Reading", group: "mail", parts: &[all("reading")], aliases: &[], earlier_names: &[] },
    PageDef { id: page::COMPOSING, label: "Composing", group: "mail", parts: &[all("composing")], aliases: &[], earlier_names: &[] },
    PageDef { id: page::FOLDERS, label: "Folders & tags", group: "mail", parts: &[all("organize")], aliases: &[page::ORGANIZE], earlier_names: &[] },
    // `rules` was Rules & auto-reply's id: a bare old link opens Filters, a keyed one routes by key
    PageDef { id: page::FILTERS, label: "Filters", group: "mail", parts: &[all("filters")], aliases: &["rules"], earlier_names: &["Rules & auto-reply", "Filters & out of office", "Rules"] },
    PageDef { id: page::VACATION, label: "Out of office", group: "mail", parts: &[all("vacation")], aliases: &[], earlier_names: &["Rules & auto-reply", "Filters & out of office", "auto-reply"] },
    PageDef { id: page::RECOVERY, label: "Recover deleted items", group: "mail", parts: &[all("recover")], aliases: &["recover", "recover-deleted-items"], earlier_names: &[] },
    PageDef { id: page::CALENDAR, label: "Calendar", group: "apps", parts: &[all("calendars"), all("calendar")], aliases: &["calendars"], earlier_names: &[] },
    PageDef { id: page::CONTACTS, label: "Contacts", group: "apps", parts: &[all("contacts"), all("addressbooks")], aliases: &["addressbooks"], earlier_names: &[] },
    PageDef { id: page::FILES, label: "Files", group: "apps", parts: &[all("files")], aliases: &[], earlier_names: &[] },
    PageDef { id: page::AI, label: "AI Assistant", group: "apps", parts: &[all("ai")], aliases: &[], earlier_names: &[] },
    PageDef { id: page::BACKUP, label: "Backup & sync", group: "bottom", parts: &[all("sync")], aliases: &[page::SYNC], earlier_names: &["Sync & backup", "Backup & import"] },
    // the "backup" source tab holds Fix problems, Updates and About; Troubleshooting takes the first
    PageDef { id: page::TROUBLESHOOTING, label: "Troubleshooting", group: "bottom", parts: &[Part { tab: "backup", only: &["Fix problems"], except: &[] }], aliases: &[], earlier_names: &["Backup & reset"] },
    PageDef { id: page::ABOUT, label: "About & updates", group: "bottom", parts: &[Part { tab: "backup", only: &[], except: &["Fix problems"] }], aliases: &[], earlier_names: &["About & backup"] },
];

/// The page `id` names, by its own id or one of the old ones it took in.
/// Where the Stalwart admin key is entered, for messages: "Settings > <page> > Stalwart admin".
pub fn admin_key_place() -> String {
    format!("Settings > {} > Stalwart admin", page_def(page::SECURITY).map_or("", |p| p.label))
}

pub fn page_def(id: &str) -> Option<&'static PageDef> {
    PAGES.iter().find(|p| p.id == id).or_else(|| PAGES.iter().find(|p| p.aliases.contains(&id)))
}

/// A section of a source as Settings shows it: heading, its line, and the keys of its rows in
/// order (a key ending in ':' takes every row whose key starts with it).
type Group = (&'static str, &'static str, &'static [&'static str]);

const APPEARANCE: [Group; 7] = [
    ("Light or dark", "System follows your device’s appearance.", &["theme"]),
    ("Colour", "", &[ACCENT_KEY, ACCENT_CUSTOM_KEY]),
    ("Text & motion", "", &["density"]),
    ("Layout", "", &["mailLayout", "toolbarPosition", "showToolbarLabels"]),
    ("Sidebar", "", &["colorfulSidebarIcons", "showFolderTotalCount", "sidebarAccountHead"]),
    ("Shape", "", &["menuShadow"]),
    ("Multiple accounts", "", &["enableUnifiedMailbox", "unifiedCrossAccount", "tintListRowsByAccount"]),
];
const MESSAGE_LIST: [Group; 5] = [
    ("Display", "", &["disableThreading", crate::similar::KEY, "groupListByDate", "showPreview", "mvInboxType", "mvUnreadSectionSize", "tintListRowsByTag", "showVerificationCodes", "showAttachmentChips", "showTagChips"]),
    ("Quick actions", "Choose the buttons that appear when you point at a message.", &["hoverAction:", "hoverActionsMode", "hoverActionsCorner"]),
    ("Deleting & archiving", "", &["deleteAction", "archiveMode", "confirmBulkDelete", "permanentlyDeleteJunk"]),
    // Advanced (Settings > Message list hides it while "Show advanced settings" is off)
    ("Retention", "Your server may have a separate retention policy.", &["retentionTrashDays", "retentionJunkDays"]),
    ("Loading & search", "", &["emailsPerPage", "searchDefaultScope", "clearSearchOnFolderChange"]),
];
const READING: [Group; 4] = [
    ("Opening messages", "", &["markAsReadDelay", "markReadOnReply", "returnToListAfterAction"]),
    ("Message display", "", &["messageSpacing", "emailAlwaysLightMode"]),
    ("Attachments", "", &["mailAttachmentAction", "attachmentImagePreviewsEnabled", "hideInlineImageAttachments"]),
    ("Downloads", "Set filename rules for saving messages and attachments, and what happens after exporting a message.", &["filenameSpaceReplacement", "filenameLowercase", "filenameStripDiacritics", "filenameCollapseSeparators", "postExportAction"]),
];
const COMPOSING: [Group; 5] = [
    ("Writing", "", &["plainTextMode", "smartGreetingsEnabled"]),
    ("Proofreading", "", &["spellCheck", "writingLanguage"]),
    ("Replying", "", &["defaultReplyMode", "replyUnderMessage", "quickReplyEnabled", "autoSelectReplyIdentity", "replyIdentityMatch"]),
    ("Signatures", "", &["signatureNewMailEnabled", "signatureReplyForwardEnabled", "signaturePosition", "signatureSeparatorEnabled"]),
    ("Before sending", "", &["sendDelaySeconds", "attachmentReminderEnabled", "emptySubjectWarningEnabled", "placeholderWarningEnabled", "archiveAfterReply"]),
];
const NOTIFICATIONS: [Group; 5] = [
    ("Do not disturb", "", &["doNotDisturb"]),
    ("New mail", "", &["emailNotificationsEnabled", "pushNotifyInboxOnly", "emailNotificationSound", "faviconUnreadBadge", "unreadBadgeAllAccounts"]),
    ("Calendar notifications", "", &["calendarNotificationsEnabled", "calendarNotificationSound"]),
    ("Sound", "", &[crate::notify::TONE_KEY]),
    ("On this computer", "", &[crate::notify::DEVICE_KEY, crate::notify::PREVIEW_KEY]),
];
const CALENDAR: [Group; 3] = [
    ("Views", "", &["calendarViewMode", "defaultEventLength", "calendarDayStartHour", "calendarLimitHours", "calendarDayEndHour", "showWeekNumbers", "showTimeInMonthView", "calendarMonthTimedEvents", "calendarTintedEvents", "calendarFreeScroll", "calendarHoverPreview"]),
    ("Working days", "The days the week view keeps when non-working days are hidden; the others are shaded.", &["calendarHideNonWorkingDays", "workday:"]),
    ("Invitations, birthdays & tasks", "", &["calendarInvitationParsingEnabled", "showBirthdayCalendar", "enableCalendarTasks", "showTasksOnCalendar"]),
];

fn layout(tab: &str) -> Option<&'static [Group]> {
    Some(match tab {
        "appearance" => &APPEARANCE,
        "message_list" => &MESSAGE_LIST,
        "reading" => &READING,
        "composing" => &COMPOSING,
        "calendar" => &CALENDAR,
        "notifications" => &NOTIFICATIONS,
        _ => return None,
    })
}

/// `rows` in the sections of `spec`; a row the spec does not name keeps its own heading after
/// them, so a row is never lost.
fn regroup(rows: Vec<SettingRow>, spec: &[Group]) -> Vec<SettingRow> {
    let wanted = |k: &str, w: &str| !k.is_empty() && (k == w || (w.ends_with(':') && k.starts_with(w)));
    let mut out = vec![];
    for (label, desc, keys) in spec {
        let part: Vec<SettingRow> = keys.iter().flat_map(|w| rows.iter().filter(move |r| r.kind != "section" && wanted(&r.key, w)).cloned()).collect();
        if !part.is_empty() {
            out.push(row("section", "", label, desc));
            out.extend(part);
        }
    }
    let named = |r: &SettingRow| spec.iter().any(|(_, _, keys)| keys.iter().any(|w| wanted(&r.key, w)));
    let mut head: Option<SettingRow> = None;
    for r in rows {
        if r.kind == "section" { head = Some(r); continue; }
        if named(&r) { continue; }
        if let Some(h) = head.take() { out.push(h); }
        out.push(r);
    }
    out
}

/// A page's rows tidied: a second "could not load" line goes, and so does a heading with no rows
/// and no line of its own (a heading with a line is a note: an empty or offline state).
fn tidy(rows: Vec<SettingRow>) -> Vec<SettingRow> {
    let mut out: Vec<SettingRow> = vec![];
    let mut said = false;
    for r in rows {
        if r.kind == "value" && r.label == "Could not load from the server" {
            if said { continue; }
            said = true;
        }
        out.push(r);
    }
    let mut clean: Vec<SettingRow> = vec![];
    for (i, r) in out.iter().enumerate() {
        if r.kind == "section" && r.desc.is_empty() && out.get(i + 1).is_none_or(|n| n.kind == "section") { continue; }
        clean.push(r.clone());
    }
    clean
}

/// Bulwark's configurable row actions, in their settings order.
pub const HOVER_ACTIONS: [(&str, &str); 6] = [("delete", "Delete"), ("star", "Star"), ("markRead", "Mark as read or unread"), ("archive", "Archive"), ("tag", "Tag"), ("spam", "Spam")];

impl Account {
    pub fn from_client(c: Option<&crate::jmap::Client>) -> Self {
        Self {
            username: c.map(|c| c.basic_user().unwrap_or_else(|| c.username.clone())).unwrap_or_default(),
            kind: c.and_then(|c| c.session["accounts"][&c.account]["isPersonal"].as_bool()).map(|personal| if personal { "Personal" } else { "Shared" }).unwrap_or("Unknown").into(),
            email: c.map(|c| c.username.clone()).unwrap_or_default(),
            server: c.map(|c| c.base.clone()).unwrap_or_default(),
            auth: c.map(|c| if c.tokens().is_some() { "OAuth / single sign-on" } else { "Password" }.to_string()).unwrap_or_default(),
        }
    }
}

fn s(v: &str) -> String {
    String::from(v)
}

/// Largest retention (days) the Trash / Junk note accepts.
pub const RETENTION_MAX: i64 = 3650;

pub fn is_retention_key(key: &str) -> bool {
    matches!(key, "retentionTrashDays" | "retentionJunkDays")
}

#[derive(Debug, PartialEq)]
pub enum Retention { Days(i64), Unset, Invalid }

/// What the user typed in a retention field: empty clears it, digits are capped at 3650
/// (a minus sign counts as 0), anything else is ignored.
pub fn parse_retention(s: &str) -> Retention {
    let s = s.trim();
    if s.is_empty() { return Retention::Unset; }
    match s.parse::<i64>() {
        Ok(n) => Retention::Days(n.clamp(0, RETENTION_MAX)),
        Err(_) if s.strip_prefix('-').is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())) => Retention::Days(0),
        Err(_) if s.bytes().all(|b| b.is_ascii_digit()) => Retention::Days(RETENTION_MAX), // overflow
        Err(_) => Retention::Invalid,
    }
}

fn row(kind: &str, key: &str, label: &str, desc: &str) -> SettingRow {
    SettingRow { kind: s(kind), key: s(key), label: s(label), desc: s(desc), ..Default::default() }
}

fn select(key: &str, label: &str, desc: &str, opts: &[&str], index: i32) -> SettingRow {
    let mut r = row("select", key, label, desc);
    r.options = opts.iter().map(|o| s(o)).collect::<Vec<_>>();
    r.index = index;
    r
}

fn toggle(key: &str, label: &str, desc: &str, on: bool) -> SettingRow {
    let mut r = row("toggle", key, label, desc);
    r.on = on;
    r
}

/// Password & sign-in on a server without account management: the schema has nothing to show
/// there any more (the app lock's rows are gone), so the page says so instead of staying blank.
/// Only once the server answered (`answered`, server_settings::security_answered_empty): while
/// it loads, a server that does have account security must not say it has none.
pub fn security_or_note(rows: Vec<SettingRow>, answered: bool) -> Vec<SettingRow> {
    if !rows.is_empty() || !answered { return rows; }
    vec![text("value", "", "Nothing to manage on this server.", "", "")]
}

fn text(kind: &str, key: &str, label: &str, desc: &str, value: &str) -> SettingRow {
    let mut r = row(kind, key, label, desc);
    r.text = s(value);
    r
}

/// Backup & sync > Device sync status: the first line of the last sync's note, and how many
/// lines more View details shows.
pub(crate) fn status_summary(note: &str) -> String {
    let lines: Vec<&str> = note.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    match lines.as_slice() {
        [] => String::new(),
        [only] => (*only).to_string(),
        [first, rest @ ..] => format!("{first} (+{} more in View details)", rest.len()),
    }
}

/// Backup & sync > Devices: when a device last synced, as the mockup words it ("Today, 09:28",
/// "Yesterday, 18:42"), else its date.
pub(crate) fn device_sync_time(time: chrono::DateTime<chrono::Local>, now: chrono::DateTime<chrono::Local>) -> String {
    let clock = time.format("%H:%M");
    let days = (now.date_naive() - time.date_naive()).num_days();
    match days {
        0 => format!("Today, {clock}"),
        1 => format!("Yesterday, {clock}"),
        _ => time.format("%Y-%m-%d %H:%M").to_string(),
    }
}

/// Settings that an earlier version could store before the archive.
pub(crate) fn retired_key(key: &str) -> bool {
    matches!(key,
        "showSharedMailAccounts" | "compactSharedMailboxes" | "includeGroupInUnified"
        | "hiddenSharedMailAccounts" | "sharedMailAccountOrder" | "hiddenCompanyCalendars"
        | "externalSenderLabel" | "externalRecipientConfirm"
        | "phishingReportAddress" | "phishingReportFormat" | "recipientMentionsEnabled"
        | "mentionAddsRecipientTo" | "vacationBlockCalendar" | "pushRelayUrl"
        | "lineSpacing" | "letterSpacing" | "wordSpacing" | "paragraphSpacing"
        | "contrast" | "colorBlindPalette" | "printTheme")
}

pub(crate) struct ImportSummary {
    retired: usize,
    omitted: usize,
    pub applied: bool,
}

impl ImportSummary {
    /// Some of the file was left out.
    pub fn left_out(&self) -> bool { self.retired > 0 || self.omitted > 0 }

    pub fn message(&self) -> String {
        let mut summary = if self.applied { "Settings imported.".to_string() } else { String::new() };
        if self.retired > 0 {
            if !summary.is_empty() { summary.push(' '); }
            summary.push_str(&format!("{} retired settings skipped.", self.retired));
        }
        if self.omitted > 0 {
            if !summary.is_empty() { summary.push(' '); }
            summary.push_str(&format!("{} other settings could not be used.", self.omitted));
        }
        summary
    }
}

impl Settings {
    /// The prefs as last saved, served from memory (the file is read once per process).
    pub fn load() -> Settings {
        Settings { schema: schema(), prefs: (*current()).clone() }
    }

    /// Settings over the given values (no file), for tests and previews.
    #[allow(dead_code)]
    pub fn with_prefs(prefs: Map<String, Value>) -> Settings {
        Settings { schema: schema(), prefs }
    }

    /// Blocks until a pending background save has landed (call before the process exits).
    pub fn flush() {
        Self::flush_checked();
    }

    pub(crate) fn flush_checked() -> bool {
        let _w = WRITE.lock();
        let cell = cache();
        flush_save(&cell, &write_file);
        let settled = lock(&cell).as_ref().is_none_or(|c| !c.pending && !c.untrusted);
        settled
    }

    /// Store one pref value and save.
    pub fn remember(&mut self, key: &str, value: Value) {
        self.prefs.insert(key.into(), value);
        self.save();
    }

    /// Saves the settings: the cache serves every later `load` at once, and the file is written
    /// off the UI thread, the newest save always winning. Tests write synchronously.
    pub(crate) fn save(&self) {
        let (cell, p) = (cache(), path());
        // the session's one read of the file comes first: it decides whether the file may be written
        let _ = fill(&cell, &p);
        let mut prefs = self.prefs.clone();
        crate::device_sync::mark_switches(&mut prefs);
        let (seq, untrusted) = begin_save(&cell, p, std::sync::Arc::new(prefs));
        // Trash / Spam retention set to 0 by any way (this page, sync, an import, a reset): every
        // account's yes for that folder goes (`retention`)
        crate::retention::settings_saved(self);
        #[cfg(test)]
        {
            let _ = untrusted;
            let _w = WRITE.lock();
            write_save(&cell, seq, &write_file);
        }
        #[cfg(not(test))]
        {
            // a change to a synced setting goes to the account (debounced); after the cache has
            // it, so whatever that reads back is the new values. Not in an untrusted session:
            // its values started from the defaults, not from the user's settings.
            if !untrusted { sync_saved(&self.prefs); }
            else if !UNSAVED_SAID.swap(true, std::sync::atomic::Ordering::SeqCst) {
                crate::ui::post::hop(|sh, cx| sh.settings_notice(cx, "Your settings file could not be read, so changes in this session are not saved."));
            }
            std::thread::spawn(move || {
                let _w = WRITE.lock();
                if !write_save(&cell, seq, &write_file) {
                    let failed = lock(&cell).as_ref().filter(|c| c.seq == seq).and_then(|c| c.write_error.clone());
                    if let Some(e) = failed {
                        crate::ui::post::hop(move |sh, cx| { sh.settings_write_failed(cx, &e); });
                    }
                }
            });
        }
    }

    /// Everything worth backing up: Bulwark-keyed prefs plus the desktop/assistant settings file.
    pub fn export(&self) -> Value {
        let desktop: Value = std::fs::read_to_string(crate::config_dir().join("settings.json")).ok()
            .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        let scope = crate::mail::folder_scope();
        let mut prefs = self.prefs.clone();
        prefs.retain(|key, _| !key.starts_with("deviceSync.") && !removed_key(key));
        let login = crate::mail::view_login();
        for key in LOGIN_LIST_KEYS {
            if let Some(list) = login_list(self.prefs.get(key), &login) {
                prefs.insert(key.into(), list.clone());
            } else {
                prefs.remove(key);
            }
        }
        for key in crate::folders::APPEARANCE_KEYS {
            if let Some(map) = crate::folders::appearance_map(self.prefs.get(key), &scope) {
                prefs.insert(key.into(), map.clone());
            } else {
                prefs.remove(key);
            }
        }
        crate::assistant::config::backup_value(json!({"app": "mdmail", "version": 1, "settings": prefs, "desktop": desktop}))
    }

    /// Accepts a mdmail export (`app: mdmail`), Bulwark's export with a `settings` object,
    /// or Bulwark's flat settings object (recognised by its `explicitSettings` list or by keys
    /// that include a setting this app knows). Each value is checked against its row's kind;
    /// unknown keys, values of the wrong type and the keys kept with the AI key are left out,
    /// and the rest is merged into the settings (nothing else is cleared). The assistant's file
    /// in a mdmail export (`desktop`) is not imported. Answers how many entries were left out.
    #[cfg(test)]
    pub fn import(&mut self, v: &Value) -> Result<usize, String> {
        self.import_backup(v).map(|summary| summary.omitted + summary.retired)
    }

    pub(crate) fn import_backup(&mut self, v: &Value) -> Result<ImportSummary, String> {
        self.import_backup_for(v, crate::livesync::current().as_deref())
    }

    pub(crate) fn import_backup_for(&mut self, v: &Value, client: Option<&crate::jmap::Client>) -> Result<ImportSummary, String> {
        let not_export = || "Choose a settings export file.".to_string();
        let obj = if v["app"] == "mdmail" || v["app"] == "barbican" || v["settings"].is_object() {
            v["settings"].as_object().cloned().ok_or_else(not_export)?
        } else {
            let mut o = v.as_object().cloned().ok_or_else(not_export)?;
            drop_plugin_keys(&mut o);
            let kinds = self.known_kinds();
            let known = o.keys().filter(|k| kinds.contains_key(k.as_str()) || crate::folders::APPEARANCE_KEYS.contains(&k.as_str()) || LOGIN_LIST_KEYS.contains(&k.as_str())).count();
            if !o.contains_key("explicitSettings") && known == 0 && !o.keys().any(|key| retired_key(key) || removed_key(key)) { return Err(not_export()); }
            o
        };
        let mut imported = obj;
        // a file exported by an older mdmail may still name plugins
        drop_plugin_keys(&mut imported);
        // Bulwark's own export: a `false` it never recorded as chosen means "not decided" (on),
        // and a `default` tone it never recorded as chosen was the old default before Involved
        if v["app"] != "mdmail" && v["app"] != "barbican" { crate::trustbook::migrate_book_default(&mut imported); crate::notify::migrate_sound_default(&mut imported); migrate_inbox_type(&mut imported); }
        // the Reading pane at bottom layout became Split pane
        legacy_mail_layout(&mut imported);
        let before = imported.len();
        imported.retain(|key, _| !retired_key(key) && !removed_key(key));
        let retired = before - imported.len();
        if retired > 0 {
            if let Some(explicit) = imported.get_mut("explicitSettings").and_then(Value::as_array_mut) {
                explicit.retain(|key| !key.as_str().is_some_and(|key| retired_key(key) || removed_key(key)));
                if explicit.is_empty() { imported.remove("explicitSettings"); }
            }
        }
        let (mut kept, mut dropped) = self.checked(imported);
        crate::shared_mail::migrate_all_folders(&mut kept, client);
        crate::shared_mail::migrate_all_folders(&mut self.prefs, client);
        let scope = crate::mail::folder_scope();
        for key in crate::folders::APPEARANCE_KEYS {
            if let Some(map) = kept.remove(key) {
                if scope.is_empty() {
                    dropped += 1;
                } else {
                    kept.insert(key.into(), crate::folders::with_appearance_map(self.prefs.get(key), &scope, map));
                }
            }
        }
        let login = crate::mail::view_login();
        let mut imported_list = false;
        for key in LOGIN_LIST_KEYS {
            if let Some(value) = kept.remove(key) {
                if login.is_empty() { dropped += 1; } else {
                    store_login_list(&mut self.prefs, key, &login, value);
                    imported_list = true;
                }
            }
        }
        if kept.is_empty() && !imported_list {
            return if retired > 0 { Ok(ImportSummary { retired, omitted: dropped, applied: false }) }
                else { Err("No setting in this file could be used.".into()) };
        }
        for key in [crate::shared_mail::ALL_FOLDERS,
            crate::identities::KEY_PREFERRED, crate::identities::KEY_REPLY_ONLY, "sharedCalendarColors"] {
            if let Some(Value::Object(imported)) = kept.get_mut(key) {
                if let Some(existing) = self.prefs.get(key).and_then(Value::as_object) {
                    let mut by_login = existing.clone();
                    by_login.append(imported);
                    *imported = by_login;
                }
            }
        }
        self.prefs.extend(kept);
        self.save();
        crate::rte::spell::reload();
        Ok(ImportSummary { retired, omitted: dropped, applied: true })
    }

    /// Every settings key with its row's kind (toggle, select, text, textarea, password), from
    /// the schema and from the pages mdmail builds.
    fn known_kinds(&self) -> std::collections::HashMap<String, String> {
        let mut out = std::collections::HashMap::new();
        for t in self.schema["tabs"].as_array().into_iter().flatten() {
            for r in t["rows"].as_array().into_iter().flatten() {
                if let (Some(k), Some(kind)) = (r["key"].as_str().filter(|k| !k.is_empty()), r["kind"].as_str()) { out.insert(k.to_string(), kind.to_string()); }
            }
        }
        // the custom accent's row only shows once "Custom colour" is chosen
        out.insert(ACCENT_CUSTOM_KEY.to_string(), "text".to_string());
        if let Some(prefs) = self.schema["preferences"].as_object() {
            out.extend(prefs.iter().filter_map(|(key, kind)| Some((key.clone(), kind.as_str()?.into()))));
        }
        let acc = Account::default();
        let empty = Settings { schema: self.schema.clone(), prefs: Default::default() };
        for (id, ..) in empty.tab_list() {
            for r in empty.rows(&id, &Config::default(), &acc) {
                if !r.key.is_empty() && !r.key.contains(':') { out.insert(r.key, r.kind); }
            }
        }
        out
    }

    /// Whether `v` is one of select `key`'s choices (any value when the choices are not listed).
    fn select_allows(&self, key: &str, v: &Value) -> bool {
        let listed: Vec<Value> = match option_override(key) {
            Some(o) => o.into_iter().map(|(v, _)| v).collect(),
            None => self.schema["tabs"].as_array().into_iter().flatten()
                .flat_map(|t| t["rows"].as_array().into_iter().flatten())
                .filter(|r| r["key"] == key)
                .flat_map(|r| r["options"].as_array().into_iter().flatten().map(|o| o[0].clone()))
                .collect(),
        };
        let same = |a: &Value| a == v || a.as_str().is_some_and(|x| Some(x.to_string()) == v.as_i64().map(|n| n.to_string()) || Some(x) == v.as_str());
        listed.is_empty() || listed.iter().any(same)
    }

    /// The entries of an imported file this app can take, and how many it left out.
    fn checked(&self, imported: Map<String, Value>) -> (Map<String, Value>, usize) {
        let kinds = self.known_kinds();
        let mut kept = Map::new();
        let mut dropped = 0;
        for (k, v) in imported {
            if k == crate::other_addresses::KEY {
                if let Some(list) = crate::other_addresses::checked(&v) { kept.insert(k, list); } else { dropped += 1; }
                continue;
            }
            let ok = match kinds.get(&k).map(String::as_str) {
                // the keys kept with the AI key: never from a file
                _ if k.starts_with("ai.") || k.starts_with("deviceSync.") || matches!(k.as_str(), "admin.key" | "spam.showClean") => false,
                // state without a settings row, kept so an export and import round trip keeps it:
                // tags, pinned folders, calendar colours
                _ if k == "emailKeywords" => v.as_array().is_some_and(|a| a.iter().all(|t| t["id"].is_string())),
                _ if k == crate::folders::KEY_PINNED => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
                _ if crate::folders::APPEARANCE_KEYS.contains(&k.as_str()) => v.as_object().is_some_and(|m| m.values().all(Value::is_string)),
                _ if k == "sharedCalendarColors" => v.is_object(),
                _ if k == crate::identities::KEY_PREFERRED => v.as_object().is_some_and(|m| m.values().all(Value::is_string)),
                _ if k == crate::identities::KEY_REPLY_ONLY => v.as_object().is_some_and(|m| m.values().all(|ids| ids.as_array().is_some_and(|a| a.iter().all(Value::is_string)))),
                _ if k == "birthdayCalendarColor" => v.is_string(),
                // no row any more; only its Mountain View value still means something (`inbox_type`)
                _ if k == INTERFACE_LAYOUT => v.is_string(),
                _ if matches!(k.as_str(), "nestedTags" | crate::shared_mail::ALL_VIEW
                    | crate::unified::UNREAD_PREF | crate::unified::STARRED_PREF) => v.is_boolean(),
                _ if k == crate::shared_mail::ALL_FOLDERS => crate::shared_mail::valid_pref(&v),
                _ if k == "subAddressDelimiter" => v.as_str().is_some_and(crate::identities::valid_delimiter),
                _ if k == crate::rte::spell::LEARNED_NAMES => crate::rte::spell::valid_learned_names(&v),
                None => k == "explicitSettings" && v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
                Some("toggle") => v.is_boolean(),
                Some("select") => (v.is_string() || v.is_number()) && self.select_allows(&k, &v),
                Some("text" | "password") => v.is_string() || v.is_number(),
                Some("spellingDictionary") => v.as_object().is_some_and(|languages| languages.values().all(|words|
                    words.as_object().is_some_and(|words| words.values().all(|added| added == &Value::Bool(true)))
                )),
                Some("textarea") => v.is_string() || v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
                Some(_) => false,
            };
            if ok { kept.insert(k, v); } else { dropped += 1; }
        }
        (kept, dropped)
    }

    pub fn reset(&mut self) {
        self.prefs.retain(|key, _| key == crate::settings_sync::FILES_MIGRATED);
        self.save();
        let _ = std::fs::remove_file(crate::config_dir().join("settings.json"));
    }

    /// Store one value (None removes it) and save, outside the settings page's own controls:
    /// through the live settings, so the program's next save keeps it (and the sync sees it).
    pub fn put(key: &str, value: Option<Value>) {
        with_live(|s| {
            match value { Some(v) => { s.prefs.insert(key.into(), v); } None => { s.prefs.remove(key); } }
            s.save();
        });
    }

    pub fn bool(&self, key: &str, default: bool) -> bool { get_bool(&self.prefs, key, default) }

    /// A toggle's value, with the default its row shows ([`default_bool`]).
    pub fn flag(&self, key: &str) -> bool { self.bool(key, default_bool(key)) }

    pub fn str(&self, key: &str, default: &str) -> String { get_str(&self.prefs, key, default) }

    /// Numeric pref; tolerates numbers stored as strings.
    pub fn int(&self, key: &str, default: i64) -> i64 { get_int(&self.prefs, key, default) }

    /// The pages ([`PAGES`]): id, label, group, icon (drawn by the page list), indent.
    pub(crate) fn tab_list(&self) -> Vec<(String, String, String, String, i32)> {
        PAGES.iter().map(|p| (p.id.to_string(), p.label.to_string(), p.group.to_string(), String::new(), 0)).collect()
    }

    pub fn tab_models(&self) -> Vec<SettingTab> {
        let mut v = vec![];
        let mut last = String::new();
        for (id, label, group, icon, indent) in self.tab_list() {
            let header = if group != last {
                let h = match group.as_str() { "mail" => "Mail", "apps" => "Apps", "bottom" => "-", _ => "" };
                last = group.clone();
                h.to_string()
            } else { String::new() };
            v.push(SettingTab { id: s(&id), label: s(&label), icon: s(&icon), header: s(&header), indent });
        }
        v
    }

    pub fn title(&self, tab: &str) -> String {
        page_def(tab).map(|p| p.label.to_string()).unwrap_or_default()
    }

    fn schema_rows(&self, tab: &str) -> Vec<SettingRow> { self.schema_rows_in(tab, true) }

    /// A schema tab's rows; with `homes`, without the rows whose home is another page (`HOME`).
    fn schema_rows_in(&self, tab: &str, homes: bool) -> Vec<SettingRow> {
        let Some(t) = self.schema["tabs"].as_array().unwrap().iter().find(|t| t["id"] == tab) else { return vec![] };
        let mut out = vec![];
        for r in t["rows"].as_array().unwrap() {
            let kind = r["kind"].as_str().unwrap_or("");
            let label = &r["label"].as_str().unwrap_or("").replace("{appName}", "mdmail");
            let desc = &r["desc"].as_str().unwrap_or("").replace("{appName}", "mdmail");
            let key = r["key"].as_str().filter(|k| !k.is_empty()).or_else(|| key_for_label(label)).unwrap_or("");
            let (label, desc) = row_text(key).unwrap_or((label.as_str(), desc.as_str()));
            // desktop: local spell checking (Windows spell checker) where Bulwark's proofreading add-on was
            if key == "proofreading" {
                out.push(toggle("spellCheck", "Underline misspelled words",
                    &format!("Checks spelling on this computer with {}, in your writing language. Right-click a word for suggestions. Your dictionary and learned names are backed up when device sync is enabled.", crate::platform::spell_engine_name()),
                    self.bool("spellCheck", true)));
                continue;
            }
            if not_applicable(key) || (homes && home_elsewhere(key, tab)) { continue; }
            match kind {
                "section" => out.push(row("section", "", label, if tab == "files" { "" } else { desc })),
                // Settings > Files: one synced object (Bulwark filesSettings, src/files_view.rs)
                "toggle" if key.starts_with("files:") => out.push(toggle(key, label, desc, crate::files_view::row_value(&self.prefs, key) == json!(true))),
                "select" if key.starts_with("files:") => {
                    let opts = crate::files_view::row_options(key).unwrap_or_default();
                    let cur = crate::files_view::row_value(&self.prefs, key);
                    let labels: Vec<&str> = opts.iter().map(|o| o.1).collect();
                    out.push(select(key, label, desc, &labels, opts.iter().position(|o| o.0 == cur).unwrap_or(0) as i32));
                }
                "toggle" if !key.is_empty() => {
                    let invert = r["invert"].as_bool() == Some(true);
                    let v = self.flag(key);
                    // mdmail keeps it in the account's metadata, not on Bulwark's web server
                    let desc = if key == crate::settings_sync::DISABLED_KEY { crate::settings_sync::row_desc() } else { desc.to_string() };
                    out.push(toggle(key, label, &desc, if invert { !v } else { v }));
                }
                "select" if !key.is_empty() => {
                    let opts: Vec<(Value, String)> = match option_override(key) {
                        Some(o) => o.into_iter().map(|(v, l)| (v, l.to_string())).collect(),
                        None => r["options"].as_array().map(|a| a.iter().filter(|o| !unresolved(o[0].as_str().unwrap_or("")) && !unresolved(o[1].as_str().unwrap_or("")))
                            .map(|o| (o[0].clone(), o[1].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default(),
                    };
                    if opts.is_empty() { continue; }
                    let cur = if key == "tintListRowsByAccount" && self.prefs.get(key) == Some(&Value::Bool(true)) {
                        json!("tint")
                    } else if key == "fontSize" { json!(font_size_choice(self.prefs.get(key))) } else if key == "mvInboxType" { json!(inbox_type(&self.prefs)) } else if key == "mailLayout" { json!(mail_layout(&self.prefs)) } else {
                        self.prefs.get(key).cloned().or_else(|| r.get("default").cloned())
                            .unwrap_or(if key == "theme" { json!("dark") } else { Value::Null })
                    };
                    let idx = opts.iter().position(|(v, _)| v == &cur || v.as_str().is_some_and(|x| Some(x.to_string()) == cur.as_i64().map(|n| n.to_string()) || Some(x) == cur.as_str())).unwrap_or(0);
                    let labels: Vec<&str> = opts.iter().map(|(_, l)| l.as_str()).collect();
                    // no speaker button yet (a toast is the only way this build can play a tone):
                    // Bulwark's line promises one it can't keep
                    let desc = if key == crate::notify::TONE_KEY { "Choose the tone for new mail and calendar reminders." } else { desc };
                    out.push(select(key, label, desc, &labels, idx as i32));
                }
                "text" if is_retention_key(key) => {
                    let v = self.prefs.get(key).map(|_| self.int(key, 0).clamp(0, RETENTION_MAX).to_string()).unwrap_or_default();
                    out.push(text("text", key, label, desc, &v));
                }
                "text" if !key.is_empty() => out.push(text("text", key, label, desc, &self.str(key, r["default"].as_str().unwrap_or("")))),
                "button" if !key.is_empty() => out.push(text("button", key, label, desc, if key == "a11y.reset" { "Reset…" } else { r["text"].as_str().unwrap_or("Reset") })),
                // Contacts > Import / Export (Bulwark contact-import-dialog, contact-export)
                "info" if label == "Import contacts" => out.push(text("button", "contacts.import", label, "Adds the contacts in a vCard (.vcf) file. Contacts whose email address you already have can be skipped.", "Import…")),
                "info" if label == "Export contacts" => out.push(text("button", "contacts.export", label, "Saves every contact as a vCard 4.0 file, photos included.", "Export…")),
                // About > Fix problems > Refresh cached data (Bulwark clearCachedData, S-keyless-063)
                "info" if label == "Refresh cached data" => out.push(text("button", "cache.refresh", label,
                    "Reload contacts, calendars and folders from the server. You stay signed in.", "Refresh")),
                // Calendar > Working days (Bulwark calendarWorkingDays: 0 = Sunday .. 6 = Saturday)
                "info" if label == "Working days" => {
                    out.push(row("section", "", label, desc));
                    let days = self.working_days();
                    let first = self.int("firstDayOfWeek", 1).clamp(0, 6);
                    for i in 0..7 {
                        let d = (first + i) % 7;
                        let name = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][d as usize];
                        out.push(toggle(&format!("workday:{d}"), name, "", days.contains(&d)));
                    }
                }
                _ => {}
            }
        }
        // drop sections left empty
        let mut clean: Vec<SettingRow> = vec![];
        for (i, r) in out.iter().enumerate() {
            if r.kind == "section" && out.get(i + 1).is_none_or(|n| n.kind == "section") { continue; }
            clean.push(r.clone());
        }
        clean
    }

    /// A page's rows ([`PAGES`]), from its parts in order.
    pub fn rows(&self, page: &str, cfg: &Config, acc: &Account) -> Vec<SettingRow> {
        self.rows_with(page, cfg, acc, &mut |_, rows| rows)
    }

    /// The rows of the Email tags section that follow its heading and tree switch
    /// (`crate::app::own_rows` keeps those from the schema): one tag's rename, colour and delete,
    /// in the user's order, then a new tag's name, colour and Create. `new_name` and `new_colour`
    /// are what is typed on the page and not created yet.
    pub fn tag_rows(&self, login: &str, new_name: &str, new_colour: &str) -> Vec<SettingRow> {
        let tags = crate::tags::defs_for(login);
        let mut out = vec![];
        // the colours a tag may take, and the one it has (a custom colour is offered as its hex)
        let palette: Vec<String> = crate::tags::PALETTE.iter().map(|c| crate::tags::colour_label(c)).collect();
        let options = |current: &str| -> (Vec<String>, i32) {
            let mut opts = palette.clone();
            match crate::tags::PALETTE.iter().position(|c| *c == current) {
                Some(i) => (opts, i as i32),
                None if current.is_empty() => (opts, 8),
                // a colour from Bulwark or a custom one: kept as its own choice at the end
                None => { opts.push(crate::tags::colour_label(current)); let at = opts.len() as i32 - 1; (opts, at) }
            }
        };
        for t in &tags {
            let label = crate::tags::full_path(&tags, t);
            let mut tag = text("text", &format!("tag.rename:{}", t.id), &label, "", &t.label);
            let (colours, index) = options(&t.color);
            tag.options = colours;
            tag.index = index;
            out.push(tag);
        }
        if tags.is_empty() { out.push(text("value", "", "No tags yet.", "", "")); }
        out.push(text("text", TAG_NEW_NAME, "New tag",
            "Type a name, then press Create. A slash nests it: Work/Clients sits under Work.", new_name));
        let (opts, index) = options(new_colour);
        out.push(select(TAG_NEW_COLOUR, "Colour", "", &opts.iter().map(String::as_str).collect::<Vec<_>>(), index));
        out.push(text("button", TAG_NEW_CREATE, "", "", "Create"));
        out
    }

    /// [`rows`](Self::rows), each part's rows passed through `server` (by the part's source) first:
    /// the server-backed pages add what the server has there.
    pub fn rows_with(&self, page: &str, cfg: &Config, acc: &Account, server: &mut dyn FnMut(&str, Vec<SettingRow>) -> Vec<SettingRow>) -> Vec<SettingRow> {
        let Some(def) = page_def(page) else { return tidy(server(page, self.source_rows(page, cfg, acc))) };
        let mut out = vec![];
        for part in def.parts {
            out.extend(part.pick(server(part.tab, self.source_rows(part.tab, cfg, acc))));
        }
        tidy(out)
    }

    /// The rows of one source: a tab of the schema with what mdmail adds to it, or a page mdmail
    /// builds itself (account, ai, backup, desktop, mailapp).
    pub(crate) fn source_rows(&self, tab: &str, _cfg: &Config, acc: &Account) -> Vec<SettingRow> {
        self.source_rows_for(tab, acc, false)
    }

    /// Build the fixed row descriptions without consulting the account, OS or credential store.
    pub(crate) fn index_rows(&self, def: &PageDef) -> Vec<SettingRow> {
        def.parts.iter().flat_map(|part| {
            part.pick(self.source_rows_for(part.tab, &Account::default(), true))
        }).collect()
    }

    fn source_rows_for(&self, tab: &str, acc: &Account, indexing: bool) -> Vec<SettingRow> {
        let mut out = vec![];
        match tab {
            "account" => {
                out.push(row("section", "", "Account", "The account you are signed in with."));
                out.push(text("value", account_detail::EMAIL, "Email address", "", &acc.email));
                if indexing || !acc.username.is_empty() { out.push(text("value", account_detail::USERNAME, "Username", "The name used to sign in.", &acc.username)); }
                if indexing || (!acc.kind.is_empty() && !acc.email.is_empty()) { out.push(text("value", account_detail::KIND, "Account type", "", &acc.kind)); }
                out.push(text("value", account_detail::SERVER, "Mail server", "", &acc.server));
                out.push(text("value", account_detail::AUTH, "Authentication", "", &acc.auth));
                out.push(toggle("hideAccountSwitcher", "Hide account switcher", "Hide the account choices in the profile menu.", self.bool("hideAccountSwitcher", false)));
            }
            "addresses" => {
                out.push(row("section", "", "Sub-addressing", "Use a tag to make variations of an address. Your mail server determines which delimiter it accepts."));
                out.push(text("text", "subAddressDelimiter", "Sub-address delimiter", "One punctuation character, usually +, as in name+shopping@example.com.", &self.str("subAddressDelimiter", "+")));
            }
            "ai" if indexing => out.extend(crate::ui::assistant_settings::index_rows()),
            "ai" => out.extend(crate::ui::assistant_settings::rows(&crate::ui::assistant_settings::for_file(), &Default::default())),
            "sync" => {
                out.push(row("section", "", "Device sync", "Use Stalwart Files to share settings and history between mdmail installations."));
                let enabled = self.bool(crate::device_sync::ENABLED, false);
                let status = if indexing { Default::default() } else { crate::device_sync::status() };
                out.push(toggle(crate::device_sync::ENABLED, "Sync between devices", "Share supported settings and history through Stalwart Files.", enabled));
                // the last sync's note: its first line under the row, the whole of it in View details
                if indexing || !status.note.is_empty() {
                    out.push(text("details", "deviceSync.status", "Device sync status", &status_summary(&status.note), &status.note));
                }
                if !self.bool(crate::settings_sync::FILES_MIGRATED, false) {
                    let key = crate::settings_sync::DISABLED_KEY;
                    let desc = if indexing { "Share preferences through the account’s Inbox metadata until you move to Files.".into() } else { crate::settings_sync::row_desc() };
                    out.push(toggle(key, "Settings sync", &desc, !self.bool(key, false)));
                }
                {
                    let logins = if indexing { vec![] } else { crate::device_sync::account_choices() };
                    let selected = self.str(crate::device_sync::ACCOUNT, "");
                    let found = logins.iter().position(|(key, _)| *key == selected);
                    let mut labels: Vec<_> = logins.iter().map(|(_, label)| label.as_str()).collect();
                    // no pinned account among the logins: a placeholder, so picking any login
                    // (even the only one) is a change that pins it (M2)
                    let index = match found {
                        Some(i) => i as i32,
                        None if !labels.is_empty() => { labels.insert(0, "Choose an account"); 0 }
                        None => 0,
                    };
                    if labels.is_empty() { labels.push("No account available"); }
                    out.push(select(crate::device_sync::ACCOUNT, "Sync account", "The synced file lives in this account’s personal Files.", &labels, index));
                    if indexing || crate::device_sync::document_missing() {
                        out.push(text("button", "deviceSync.reupload", "Upload again", "Recreate the missing synced file using this device’s settings.", "Upload again…"));
                    }
                    out.push(text("button", "deviceSync.refresh", "Sync now", "Check the selected account’s Files for changes.", "Sync now"));
                    // the keys' "this device only" override refuses a passphrase: no buttons then (M1)
                    if indexing || !self.bool("deviceSync.only.keys", false) {
                        out.push(text("password", "deviceSync.passphrase", "Sync passphrase", "Enter your current passphrase or use at least 12 characters to create one.", ""));
                        out.push(text("button", "deviceSync.unlock", "Set or enter passphrase", "Remember the passphrase in this device’s secret store.", "Set or unlock"));
                        out.push(text("button", "deviceSync.rotate", "Change passphrase", "Unlock first, then enter the new passphrase above.", "Change"));
                    }
                    out.push(row("section", "", "Devices", "Last sync reported by each installation."));
                    for (label, last_sync) in status.devices {
                        let time = chrono::DateTime::from_timestamp_millis(last_sync).map(|time| device_sync_time(time.with_timezone(&chrono::Local), chrono::Local::now())).unwrap_or_default();
                        out.push(text("value", "", &label, "", &time));
                    }
                    out.push(row("section", "", "This device only", "Pause sending and receiving for individual sections."));
                    for (section, label) in crate::device_sync::SECTIONS {
                        let key = format!("deviceSync.only.{section}");
                        let desc = if *section == "history" { "Only recent chats sync (about 1 MiB). Older chats stay on this device." } else { "" };
                        out.push(toggle(&key, label, desc, self.bool(&key, false)));
                    }
                }
                out.push(row("section", "", "Backup", ""));
                out.push(text("button", "backup.export", "Export settings", "Save a JSON file containing your settings. API keys are excluded.", "Export…"));
                out.push(text("button", "backup.import", "Import settings", "Apply settings from a JSON file. Each imported setting replaces its matching entry.", "Import…"));
                out.push(row("section", "", "Mail files", "Exports go into a new Mail export folder inside the destination you choose."));
                out.push(text("button", "backup.mail.eml", "Save all mail as EML files", "Create a folder for each mail folder and an .eml for each message.", "Save…"));
                out.push(text("button", "backup.mail.mbox", "Save all mail as MBOX files", "Create an .mbox file for every mail folder with messages.", "Save…"));
            }
            "backup" => {
                out.push(row("section", "", "Fix problems", "Use these actions if mail, contacts or settings look out of date."));
                // Bulwark clearCachedData (S-keyless-063)
                out.push(text("button", "cache.refresh", "Refresh cached data", "Reload contacts, calendars and folders from the server. You stay signed in.", "Refresh"));
                if indexing || write_failure().is_some() {
                    out.push(text("button", "settings.retry", "Save settings again", "The last change could not be written to the settings file. Try saving again.", "Save"));
                }
                out.push(text("button", "backup.reset", "Reset settings", "Restore default settings. Your mail stays on the server.", "Reset\u{2026}"));
                out.push(row("section", "", "About", ""));
                out.push(text("value", "", "mdmail", "Mail, calendar and contacts for Stalwart.", &format!("Version {}", crate::updater::VERSION)));
                out.extend(crate::desktop::settings_rows_for("about", self, indexing));
            }
            "admin" => {
                let why = if indexing { "" } else { crate::admin::hidden_note(&crate::admin::status()) };
                out.push(row("section", "", "Stalwart admin", &format!("Enter an administrator API key (or admin access token) to open the Admin view: dashboard, accounts, domains, delivery queue, DMARC reports, monitoring and logs.{why}")));
                out.push(text("password", "admin.key", "Admin API key", &format!("Kept in {}. Leave empty to hide the admin tab.", crate::platform::keystore_name()), &if indexing { String::new() } else { crate::admin::key() }));
            }
            // Desktop app > Mail links and files (Bulwark protocol-handler-settings / desktop "Default mail app")
            "mailapp" => {
                out.push(row("section", "", "Mail links and files", ""));
                let choices = option_override("protocolOpenMode").unwrap_or_default();
                let open = self.str("protocolOpenMode", "active-session");
                let selected = usize::from(open == "new-tab") as i32;
                out.push(select("protocolOpenMode", "How links open", "Choose which account to use for email and calendar links.", &choices.iter().map(|(_, label)| *label).collect::<Vec<_>>(), selected));
                if !indexing && crate::mailto::is_default() {
                    out.push(text("value", "", "mailto: links", "", "Open in mdmail"));
                } else {
                    let help = if cfg!(windows) { "Choose mdmail in Windows Default apps." } else { "Sets the system\u{2019}s default mail handler." };
                    out.push(text("button", "mailapp.register", "Use mdmail for mailto: links", help, "Set as default"));
                }
                if indexing || crate::mailto::is_registered() {
                    out.push(text("button", "mailapp.unregister", "Stop handling mailto: links", "Remove mdmail\u{2019}s registration for this account.", "Remove"));
                }
                use crate::protocol_links::CalendarStatus;
                #[cfg(target_os = "macos")]
                match if indexing { CalendarStatus::Unknown } else { crate::protocol_links::calendar_status() } {
                    CalendarStatus::Registered => out.push(text("value", "", "Calendar links and iCalendar files", "", "Open in mdmail")),
                    _ => out.push(text("button", "mailapp.calendar", "Use mdmail for calendar links and iCalendar files", "Set the system default for webcal links and .ics files.", "Set as default")),
                }
                #[cfg(not(target_os = "macos"))]
                match crate::protocol_links::calendar_status() {
                    CalendarStatus::Unknown | CalendarStatus::Unregistered => out.push(text("button", "mailapp.calendar", "Open calendar links in mdmail", "Register a handler for webcal links and .ics files.", "Register")),
                    CalendarStatus::Registered => {
                        out.push(text("value", "", "Open calendar links in mdmail", if cfg!(windows) { "Choose mdmail Calendar in your system defaults." } else { "" }, "Registered"));
                        if cfg!(windows) {
                            out.push(text("button", "mailapp.calendar.defaults", "Calendar default apps", "", "Open Windows settings"));
                        }
                        out.push(text("button", "mailapp.calendar.remove", "Remove calendar link registration", "", "Remove"));
                    }
                }
            }
            _ => {
                out = self.schema_rows(tab);
                let sel_pref = |key: &str, label: &str, desc: &str| -> SettingRow {
                    let opts = option_override(key).unwrap_or_default();
                    let cur = self.prefs.get(key).cloned();
                    let idx = opts.iter().position(|(v, _)| Some(v) == cur.as_ref()).unwrap_or(match key { "calendarDayStartHour" => 8, "menuShadow" => 2, _ => 0 });
                    select(key, label, desc, &opts.iter().map(|(_, l)| *l).collect::<Vec<_>>(), idx as i32)
                };
                if tab == "appearance" {
                    out.push(sel_pref(ACCENT_KEY, "Accent colour", "Used for selected rows, buttons and links."));
                    out.push(text("text", ACCENT_CUSTOM_KEY, "Custom colour", "Enter a hex colour such as #0f7b5f.", &self.str(ACCENT_CUSTOM_KEY, "")));
                    out.push(sel_pref("menuShadow", "Menu shadow", "How strong the shadow is under popup menus."));
                }
                if tab == "composing" {
                    out.push(sel_pref("defaultReplyMode", "Default reply mode", "Choose the primary Reply action. Both options remain available in the message menu."));
                }
                if tab == "notifications" {
                    out.push(toggle(crate::notify::DEVICE_KEY, "Show system notifications", "Turning off operating system alerts also silences their sounds on this computer.", self.bool(crate::notify::DEVICE_KEY, true)));
                    out.push(toggle(crate::notify::PREVIEW_KEY, "Show the message in notifications",
                        "Show the sender, subject and first lines, or the event title. These details may appear on your lock screen.",
                        self.bool(crate::notify::PREVIEW_KEY, true)));
                }
                // the opt-in Servo reader (feature `servo-reader`)
                if tab == "reading" && offers_message_engine() {
                    out.push(row("section", "", "Message engine", "What draws messages. Servo is built into mdmail and still new, so some messages may look different. Restart mdmail after changing the engine."));
                    let servo = self.prefs.get(MESSAGE_ENGINE_KEY).and_then(Value::as_i64) == Some(1);
                    let desc = if cfg!(windows) {
                        "System uses Microsoft Edge WebView2. While a screen reader runs, messages use the system engine."
                    } else if cfg!(target_os = "macos") {
                        "System uses Apple WebKit (WKWebView)."
                    } else {
                        "System uses WebKitGTK."
                    };
                    out.push(select(MESSAGE_ENGINE_KEY, "Message engine", desc, &["System (default)", "Servo (experimental)"], i32::from(servo)));
                }
                if tab == "message_list" {
                    let active = self.hover_actions();
                    for (key, name) in HOVER_ACTIONS {
                        out.push(toggle(&format!("hoverAction:{key}"), name, "", active.iter().any(|a| a == key)));
                    }
                    let mode = self.str("hoverActionsMode", "inline");
                    out.push(select("hoverActionsMode", "Action placement", "", &["In the row", "Floating in a corner"], i32::from(mode == "floating")));
                    let corner = self.str("hoverActionsCorner", "top-right");
                    let index = ["top-right", "top-left", "bottom-right", "bottom-left"].iter().position(|s| *s == corner).unwrap_or(0);
                    out.push(select("hoverActionsCorner", "Floating corner", "", &["Top right", "Top left", "Bottom right", "Bottom left"], index as i32));
                }
                if tab == "calendar" {
                    out.insert(1.min(out.len()), sel_pref("calendarDayStartHour", "Day starts at", "Where the day and week views start. With limited hours, earlier events are hidden."));
                    // Bulwark's "Visible hours" is the start and end pair; the start is the row above
                    if let Some(r) = out.iter_mut().find(|r| r.key == "calendarDayEndHour") {
                        r.label = "Day ends at".into();
                        r.desc = "The last hour shown in the day and week views.".into();
                    }
                    if let Some(r) = out.iter_mut().find(|r| r.key == "calendarFreeScroll") {
                        r.desc = "The wheel moves the month a week at a time, Shift+wheel the day and week a day; the agenda reads on at its end.".into();
                    }
                }
                // Desktop app page, and Updates under About (src/desktop.rs)
                out.extend(crate::desktop::settings_rows_for(tab, self, indexing));
                if tab == "privacy" {
                    out.insert(0, row("section", "", "Images & external content", "External images can tell senders when you read their mail."));
                    // Bulwark externalContentPolicy (stores/settings-store.ts:444): ask / block / allow
                    let policy = crate::trust::policy(&self.prefs);
                    out.insert(1, select(crate::trust::POLICY_KEY, "Remote content", "Choose when messages may load images and other content from the internet.",
                        &crate::trust::ContentPolicy::ALL.map(|p| p.label()), crate::trust::ContentPolicy::ALL.iter().position(|p| *p == policy).unwrap_or(0) as i32));
                    // Bulwark trustedSendersAddressBook (default on): the list lives in the server's
                    // "Trusted Senders" address book; off keeps it on this computer only
                    let in_book = !indexing && crate::trustbook::in_book(&self.prefs);
                    let mut trust_rows: Vec<SettingRow> = vec![];
                    if indexing {
                        trust_rows.push(text("textarea", crate::trust::TRUSTED_KEY, "Trusted senders", "Images from these addresses always load.", ""));
                    } else if in_book {
                        let shown = crate::trustbook::view_list(&self.prefs);
                        // what this drawing shows is what a later "Save changes" is compared with
                        crate::trustbook::note_shown(&shown);
                        trust_rows.push(text("textarea", crate::trustbook::TEXT_KEY, "Trusted senders", "Images from these addresses always load. Edit one address per line.", &crate::trust::list_text(&shown)));
                    } else {
                        trust_rows.push(text("textarea", crate::trust::TRUSTED_KEY, "Trusted senders", "Images from these addresses always load. Edit one address per line.", &crate::trust::list_text(&crate::trust::trusted_list(&self.prefs))));
                    }
                    let book_desc = if !indexing && crate::trustbook::unavailable() && crate::trustbook::setting_on(&self.prefs) {
                        "Not available: this account can't keep address books on the server. The list stays on this computer."
                    } else {
                        "Use the account\u{2019}s Trusted Senders address book. If the server has no address books, the list stays on this computer."
                    };
                    trust_rows.push(toggle(crate::trustbook::SETTING_KEY, "Sync with address book", book_desc, crate::trustbook::setting_on(&self.prefs)));
                    out.splice(2..2, trust_rows);
                    // Read receipts sit between the images and the sender pictures (settings-plan.md §3)
                    let receipts = vec![
                        row("section", "", "Read receipts", ""),
                        toggle("requestReadReceiptDefault", "Ask for a read receipt", "Ask recipients of new messages to confirm they read them.", self.bool("requestReadReceiptDefault", false)),
                        toggle("requestDsnDefault", "Request delivery notifications by default", "Request delivery notifications where the mail server offers them.", self.bool("requestDsnDefault", false)),
                        sel_pref("readReceiptResponse", "Respond to read-receipt requests", "What to do when an incoming message requests a receipt."),
                    ];
                    let at = out.iter().position(|r| r.kind == "section" && r.label == "Sender pictures").unwrap_or(out.len());
                    out.splice(at..at, receipts);
                    if let Some(r) = out.iter_mut().find(|r| r.key == "avatars.refresh") {
                        r.desc = "Clear the picture cache and reload pictures allowed by your settings.".into();
                    }
                    // the Advanced Spam row sits before the refresh button
                    if let (Some(refresh), Some(junk)) = (out.iter().position(|r| r.key == "avatars.refresh"), out.iter().position(|r| r.key == "showAvatarsInJunk")) {
                        if junk > refresh { let r = out.remove(junk); out.insert(refresh, r); }
                    }
                }
                if tab == "general" {
                    // mdmail is in English and follows Windows' time zone: the heading names what is here
                    for r in out.iter_mut().filter(|r| r.kind == "section" && r.label == "Language, region & time") {
                        r.label = "Dates & times".into();
                        r.desc = "mdmail uses English and follows your device\u{2019}s time zone.".into();
                    }
                }
                out = self.arrange(tab, out);
            }
        }
        if tab == "notifications" {
            if let Some(r) = out.iter_mut().find(|r| r.key == "doNotDisturb") {
                r.desc = "Pause new mail and calendar alerts, sounds and attention requests until you turn this off.".into();
            }
        }
        if tab == page::COMPOSING {
            // the round 3 page's wording (docs/mockups/rd-settings-composing.html); the signature
            // text is edited with its address, on Account (lane 4)
            for r in out.iter_mut() {
                if let Some(desc) = composing_desc(&r.key) { r.desc = desc; }
            }
        }
        out
    }

    /// A source's rows in the sections Settings shows them in ([`layout`]), with the rows whose
    /// home is this source but whose schema row sits on another tab ([`HOME`]).
    fn arrange(&self, tab: &str, mut rows: Vec<SettingRow>) -> Vec<SettingRow> {
        for &(key, home) in HOME {
            if home != tab || rows.iter().any(|r| r.key == key) { continue; }
            let from = self.schema["tabs"].as_array().into_iter().flatten()
                .find(|t| t["rows"].as_array().is_some_and(|a| a.iter().any(|r| r["key"] == key)))
                .and_then(|t| t["id"].as_str());
            if let Some(r) = from.and_then(|id| self.schema_rows_in(id, false).into_iter().find(|r| r.key == key)) { rows.push(r); }
        }
        match layout(tab) { Some(spec) => regroup(rows, spec), None => rows }
    }

    pub fn search(&self, q: &str, cfg: &Config, acc: &Account) -> Vec<SettingRow> {
        let q = q.to_lowercase();
        let mut out = vec![];
        for (id, label, ..) in self.tab_list() {
            let hits: Vec<SettingRow> = self.rows(&id, cfg, acc).into_iter()
                .filter(|r| r.kind != "section" && (r.label.to_lowercase().contains(&q) || r.desc.to_lowercase().contains(&q)))
                .collect();
            if !hits.is_empty() {
                out.push(row("section", "", &label, ""));
                out.extend(hits);
            }
        }
        out
    }

    /// Apply a change. Desktop keys go to the assistant/reader config, others to prefs.json.
    pub(crate) fn set_assistant_flag(&mut self, key: &str, before: &Value, after: &Value) -> Result<(), String> {
        if !ASSISTANT_TOGGLES.contains(&key) || !after.is_boolean() {
            return Err("The assistant can only change a listed display setting.".into());
        }
        if json!(self.flag(key)) != *before {
            return Err("The setting changed after the approval card was prepared.".into());
        }
        if unsaved_session() { return Err("Settings are currently read-only.".into()); }
        self.set(key, after.clone(), &mut Config::default());
        Ok(())
    }

    pub fn set(&mut self, key: &str, value: Value, cfg: &mut Config) {
        match key {
            "ai.provider" => {
                let p = value.as_i64().unwrap_or(0) as i32;
                if p != cfg.provider {
                    cfg.provider = p;
                    cfg.set_base(crate::ai::DEFAULTS[p as usize].0);
                    cfg.model = crate::ai::DEFAULTS[p as usize].1.into();
                }
            }
            "ai.base" => cfg.edit_base(value.as_str().unwrap_or("")),
            "ai.key" => cfg.set_key(value.as_str().unwrap_or("")),
            "ai.model" => {
                let m = value.as_str().unwrap_or("").trim();
                cfg.model = if m.is_empty() { crate::ai::DEFAULTS[cfg.provider as usize].1.into() } else { m.into() };
            }
            "ai.visible" => cfg.hidden = !value.as_bool().unwrap_or(true),
            "ai.actions" => cfg.actions = value.as_i64().unwrap_or(1) as i32,
            "ai.instructions" => cfg.instructions = value.as_str().unwrap_or("").into(),
            "ai.prompts" => cfg.prompts = value.as_str().unwrap_or("").into(),
            "admin.key" => { crate::admin::set_key(value.as_str().unwrap_or("")); return; }
            "ai.lang" => cfg.lang = value.as_str().unwrap_or("").into(),
            "spam.showClean" => { Config::save_show_clean_spam(value.as_bool().unwrap_or(false)); return; }
            // Bulwark's list is an array of lower-cased addresses; the page edits it as text
            "trustedSenders" => {
                let list = crate::trust::parse_list(value.as_str().unwrap_or(""));
                self.prefs.insert(key.into(), crate::trust::trusted_json(&list));
                if let Some(tags) = self.prefs.get_mut(crate::trustbook::TAGS_KEY).and_then(|v| v.as_object_mut()) { tags.retain(|a, _| list.contains(a)); }
                self.save();
                return;
            }
            k if k.starts_with("files:") => {
                if crate::files_view::set_field(&mut self.prefs, k, &value) { self.save(); }
                return;
            }
            k if k.starts_with("hoverAction:") => {
                let id = &k[12..];
                let mut list = self.hover_actions();
                list.retain(|a| a != id);
                if value.as_bool() == Some(true) {
                    // keep Bulwark's order
                    list.push(id.to_string());
                    list.sort_by_key(|a| HOVER_ACTIONS.iter().position(|h| h.0 == a).unwrap_or(99));
                }
                self.prefs.insert("hoverActions".into(), json!(list));
                self.save();
                return;
            }
            k if k.starts_with("workday:") => {
                let d: i64 = k[8..].parse().unwrap_or(-1);
                let mut days = self.working_days();
                days.retain(|x| *x != d);
                if value.as_bool() == Some(true) { days.push(d); }
                days.sort();
                self.prefs.insert("calendarWorkingDays".into(), json!(days));
                self.save();
                return;
            }
            k if is_retention_key(k) => {
                match parse_retention(value.as_str().unwrap_or("")) {
                    Retention::Days(n) => { self.prefs.insert(key.into(), json!(n)); }
                    Retention::Unset => { self.prefs.remove(key); }
                    Retention::Invalid => return, // half-typed: keep the last good value
                }
                self.save();
                return;
            }
            "a11y.reset" => {
                for k in crate::a11y::reset_keys() { self.prefs.remove(k); }
                self.save();
                return;
            }
            "subAddressDelimiter" => {
                let delimiter = value.as_str().unwrap_or_default().trim();
                if delimiter.is_empty() { self.prefs.remove(key); }
                else if crate::identities::valid_delimiter(delimiter) { self.prefs.insert(key.into(), json!(delimiter)); }
                else { return; }
                self.save();
                return;
            }
            _ => {
                self.prefs.insert(key.into(), value);
                self.save();
                return;
            }
        }
        cfg.save();
        cfg.save_shared_assistant_setting(key);
    }

    /// Bulwark hoverActions (default delete, star, markRead, archive).
    pub fn hover_actions(&self) -> Vec<String> {
        hover_actions_from(self.prefs.get("hoverActions")).into_iter().map(String::from).collect()
    }

    /// Bulwark calendarWorkingDays (default Monday to Friday).
    pub fn working_days(&self) -> Vec<i64> {
        match self.prefs.get("calendarWorkingDays").and_then(|v| v.as_array()) {
            Some(a) => a.iter().filter_map(|x| x.as_i64()).filter(|d| (0..7).contains(d)).collect(),
            None => vec![1, 2, 3, 4, 5],
        }
    }

    pub fn is_inverted(&self, key: &str) -> bool {
        self.schema["tabs"].as_array().unwrap().iter()
            .flat_map(|t| t["rows"].as_array().unwrap().iter())
            .any(|r| r["key"] == key && r["invert"].as_bool() == Some(true))
    }

    /// Value to store for a select row's chosen index.
    pub(crate) fn select_value(&self, key: &str, index: i32) -> Value {
        if key.starts_with("ai.") || key.starts_with("desktop.") { return json!(index); }
        if key == crate::trust::POLICY_KEY { return crate::trust::ContentPolicy::ALL.get(index as usize).map_or(Value::Null, |p| json!(p.as_str())); }
        if let Some(o) = option_override(key) { return o.get(index as usize).map(|x| x.0.clone()).unwrap_or(Value::Null); }
        for t in self.schema["tabs"].as_array().unwrap() {
            for r in t["rows"].as_array().unwrap() {
                if r["key"] == key {
                    let opts: Vec<&Value> = r["options"].as_array().map(|a| a.iter().filter(|o| !unresolved(o[0].as_str().unwrap_or("")) && !unresolved(o[1].as_str().unwrap_or(""))).collect()).unwrap_or_default();
                    if let Some(o) = opts.get(index as usize) {
                        let v = o[0].as_str().unwrap_or("");
                        // keep numeric settings numeric
                        if r["default"].is_number() { if let Ok(n) = v.parse::<i64>() { return json!(n); } }
                        return json!(v);
                    }
                }
            }
        }
        Value::Null
    }
}

pub(crate) fn hover_actions_from(value: Option<&Value>) -> Vec<&str> {
    match value.and_then(Value::as_array) {
        Some(actions) => actions.iter().filter_map(Value::as_str).collect(),
        None => vec!["delete", "star", "markRead", "archive"],
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_backup_with_only_retired_keys_reports_skips_without_applying_settings() {
        let mut s = Settings::with_prefs(json!({"theme":"dark"}).as_object().unwrap().clone());
        let retired = json!({"wordSpacing":"wide","printTheme":"dark", "explicitSettings":["wordSpacing"]});
        for backup in [retired.clone(), json!({"app":"mdmail","settings":retired})] {
            let result = s.import_backup(&backup).unwrap();
            assert_eq!(result.message(), "2 retired settings skipped.");
            assert!(!result.applied);
            assert_eq!(s.prefs, *json!({"theme":"dark"}).as_object().unwrap());
        }
        assert!(s.import_backup(&json!({"unrelated":"data"})).is_err());
    }

    #[test]
    fn the_trusted_list_changes_through_the_helper_only_when_it_differs() {
        let mut p = serde_json::Map::new();
        assert!(!apply_trusted(&mut p, |_| {}));
        assert!(p.is_empty());
        assert!(apply_trusted(&mut p, |l| { l.push("Ann@Example.Test".into()); l.push("ann@example.test".into()); }));
        assert_eq!(p["trustedSenders"], json!(["ann@example.test"]));
        assert!(!apply_trusted(&mut p, |l| l.push("ann@example.test".into())));
        assert!(apply_trusted(&mut p, |l| l.clear()));
        assert_eq!(p["trustedSenders"], json!([]));
    }

    use super::*;

    #[test]
    fn rereview_42_09_compose_discloses_synced_completion_text_and_counts() {
        // the words the Composing page shows (`composing_desc`), not the schema's
        let rows = Settings::load().rows("composing", &Config::default(), &Account::default());
        let row = rows.iter().find(|row| row.key == crate::smart_compose::PREF).unwrap();
        let desc = row.desc.to_lowercase();
        assert!(desc.contains("text") && desc.contains("counts") && desc.contains("when device sync is on"), "{}", row.desc);
    }

    #[test]
    fn review_42_05_spelling_setting_discloses_device_sync() {
        let rows = Settings::load().rows("composing", &Config::default(), &Account::default());
        let row = rows.iter().find(|row| row.key == "spellCheck").unwrap();
        assert!(row.desc.to_lowercase().contains("when device sync is on"), "{}", row.desc);
    }

    #[test]
    fn the_settings_sync_row_is_live() {
        let s = Settings::with_prefs(Map::new());
        let rows = s.rows("sync", &Config::default(), &Account::default());
        let r = rows.iter().find(|r| r.key == crate::device_sync::ENABLED).expect("row");
        assert!(!r.on, "full device sync is opt-in");
        assert!(!s.is_inverted(crate::device_sync::ENABLED));
        assert_eq!(r.label, "Sync between devices");
    }

    #[test]
    fn backup_and_sync_offers_the_whole_account_mail_export() {
        let s = Settings::with_prefs(Map::new());
        let rows = s.rows("sync", &Config::default(), &Account::default());
        let at = |key: &str| rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("{key}"));
        assert!(at("backup.mail.eml") > at("backup.import"));
        assert_eq!(at("backup.mail.mbox"), at("backup.mail.eml") + 1);
        assert!(rows.iter().filter(|r| r.key.starts_with("backup.mail.")).all(|r| r.kind == "button"));
    }

    #[test]
    fn password_and_sign_in_is_never_blank() {
        // without the server's account security rows the page has no rows of its own
        assert!(Settings::with_prefs(Map::new()).schema_rows("security").is_empty());
        let r = security_or_note(vec![], true);
        assert_eq!((r.len(), r[0].label.as_str()), (1, "Nothing to manage on this server."));
        // still loading: no note yet (the server may well have account security)
        assert!(security_or_note(vec![], false).is_empty());
        let some = vec![row("section", "", "Account security", "")];
        assert_eq!(security_or_note(some.clone(), true).len(), 1);
        assert_eq!(security_or_note(some.clone(), false).len(), 1);
        assert_eq!(security_or_note(some, true)[0].label.as_str(), "Account security");
    }

    #[test]
    fn refresh_cached_data_is_a_button_under_fix_problems() {
        let rows = Settings::with_prefs(Map::new()).schema_rows("about"); // the schema tab, not the page
        let i = rows.iter().position(|r| r.key == "cache.refresh").expect("row");
        assert_eq!(rows[i].label.as_str(), "Refresh cached data");
        assert_eq!(rows[i].kind.as_str(), "button");
        assert_eq!(rows[i].text.as_str(), "Refresh");
        // in Bulwark's "Fix problems" section
        assert!(rows[..i].iter().any(|r| r.kind == "section" && r.label == "Fix problems"));
    }

    #[test]
    fn backlog_legacy_tint_matches_the_unified_list() {
        for (flag, expected) in [(true, 1), (false, 0)] {
            let s = Settings::with_prefs(Map::from_iter([("tintListRowsByAccount".into(), json!(flag))]));
            let rows = s.schema_rows_in("appearance", false);
            let row = rows.iter().find(|r| r.key == "tintListRowsByAccount").unwrap();
            assert_eq!(row.index, expected);
        }
    }

    #[test]
    fn the_tone_select_lists_bulwarks_tones() {
        // the extracted schema has no options for it (Bulwark builds them from NOTIFICATION_SOUNDS)
        let rows = Settings::with_prefs(Map::new()).schema_rows("notifications");
        let r = rows.iter().find(|r| r.key == crate::notify::TONE_KEY).expect("row");
        let labels: Vec<String> = r.options.iter().map(|o| o.to_string()).collect();
        assert_eq!(labels, ["Beep", "Cheerful", "Involved", "Swift Gesture", "Relax"]);
        // nothing stored: Bulwark's default is selected
        assert_eq!(r.index, 2);
        assert!(!r.desc.contains("speaker"), "no preview button yet: {}", r.desc);
        // a stored choice is selected, and is stored under Bulwark's name
        let mut prefs = Map::new();
        prefs.insert(crate::notify::TONE_KEY.into(), json!("swift"));
        let s = Settings::with_prefs(prefs);
        let rows = s.schema_rows("notifications");
        let r = rows.iter().find(|r| r.key == crate::notify::TONE_KEY).unwrap();
        assert_eq!(r.index, 3);
        assert_eq!(s.select_value(crate::notify::TONE_KEY, 0), json!("default"));
        assert_eq!(s.select_value(crate::notify::TONE_KEY, 4), json!("relax"));
    }

    // One test so the APPDATA override can't race other tests touching config_dir().
    #[test]
    fn retention_parse_and_set() {
        assert_eq!(parse_retention(" 30 "), Retention::Days(30));
        assert_eq!(parse_retention("0"), Retention::Days(0));
        assert_eq!(parse_retention("99999"), Retention::Days(3650));
        assert_eq!(parse_retention("99999999999999999999"), Retention::Days(3650));
        assert_eq!(parse_retention("-5"), Retention::Days(0));
        assert_eq!(parse_retention(""), Retention::Unset);
        assert_eq!(parse_retention("abc"), Retention::Invalid);
        assert_eq!(parse_retention("1.5"), Retention::Invalid);
        assert!(is_retention_key("retentionJunkDays") && !is_retention_key("theme"));

        // the rows exist under Message list with the owner's labels, and show the stored number
        let mut prefs = Map::new();
        prefs.insert("retentionTrashDays".into(), json!(30));
        let s = Settings::with_prefs(prefs);
        let rows = s.rows("retention", &Config::default(), &Account::default());
        let t = rows.iter().find(|r| r.key == "retentionTrashDays").unwrap();
        assert_eq!(t.label.as_str(), "Trash retention (days)");
        assert_eq!(t.text.as_str(), "30");
        assert!(t.desc.starts_with("Delete older messages permanently after you confirm on this computer for this account."), "{}", t.desc);
        let j = rows.iter().find(|r| r.key == "retentionJunkDays").unwrap();
        assert_eq!(j.label.as_str(), "Spam retention (days)");
        assert_eq!(j.text.as_str(), "");
        // what the folder line reads back
        assert_eq!(s.int("retentionTrashDays", 0), 30);
        assert_eq!(s.int("retentionJunkDays", 0), 0);
    }

    #[test]
    fn import_merges_each_login_and_keeps_entries_for_logins_absent_from_the_file() {
        let mut settings = Settings::with_prefs(json!({
            "allMailFolderIds":{"login-a":["old"],"login-b":["keep"]},
            "hiddenSharedMailAccounts":{"login-b":["shared"]},
            "preferredIdentityIds":{"a@host":"first","b@host":"second"}
        }).as_object().unwrap().clone());
        settings.import(&json!({"app":"mdmail","settings":{
            "allMailFolderIds":{"login-a":["new"],"login-c":["added"]},
            "hiddenSharedMailAccounts":{"login-a":[]},
            "preferredIdentityIds":{"a@host":"changed"}
        }})).unwrap();
        assert_eq!(settings.prefs["allMailFolderIds"], json!({"login-a":["new"],"login-b":["keep"],"login-c":["added"]}));
        assert_eq!(settings.prefs["hiddenSharedMailAccounts"], json!({"login-b":["shared"]}));
        assert_eq!(settings.prefs["preferredIdentityIds"], json!({"a@host":"changed","b@host":"second"}));
    }

    #[test]
    fn advanced_settings_preference_is_backed_up_but_stays_off_both_sync_engines() {
        assert!(removed_key("showAdvancedSettings"));
        assert!(device_preference(SHOW_ADVANCED_KEY));
        assert!(!crate::settings_sync::is_synced(SHOW_ADVANCED_KEY));
        assert!(crate::device_sync::preference_section(SHOW_ADVANCED_KEY).is_none());

        let s = Settings::with_prefs(Map::from_iter([(SHOW_ADVANCED_KEY.into(), json!(false))]));
        let export = s.export();
        let (restored, omitted) = s.checked(export["settings"].as_object().unwrap().clone());
        assert_eq!(omitted, 0);
        assert_eq!(restored[SHOW_ADVANCED_KEY], false);
    }

    #[test]
    fn import_export_reset_roundtrip() {
        // the assistant's settings.json is shared: the lock; the prefs go to a file of this
        // test's own (under cfg(test) config_dir() is one folder for every test, so APPDATA
        // changes nothing, and other tests read and write the shared prefs.json meanwhile)
        let _files = TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _prefs = CacheScope::new();
        let _ = std::fs::remove_file(crate::config_dir().join("settings.json"));
        let mut s = Settings { schema: schema(), prefs: Default::default() };

        // Bulwark-shaped: flat settings object.
        s.import(&json!({"theme": "dark", "showPreview": false})).unwrap();
        assert_eq!(s.str("theme", ""), "dark");
        assert!(!s.bool("showPreview", true));
        assert!(!crate::config_dir().join("settings.json").exists());

        // Bulwark's v14 migration: an older false nobody chose turns on; a chosen one stays
        s.import(&json!({"trustedSendersAddressBook": false})).unwrap();
        assert!(s.bool("trustedSendersAddressBook", false));
        s.import(&json!({"trustedSendersAddressBook": false, "explicitSettings": ["trustedSendersAddressBook"]})).unwrap();
        assert!(!s.bool("trustedSendersAddressBook", true));

        // Bulwark's v9 tone migration: the old `default` (beep) nobody chose becomes Involved;
        // a beep the file records as chosen stays, and mdmail's own export is not migrated
        s.import(&json!({"notificationSoundChoice": "default"})).unwrap();
        assert_eq!(s.str(crate::notify::TONE_KEY, ""), "involved");
        s.import(&json!({"notificationSoundChoice": "default", "explicitSettings": ["notificationSoundChoice"]})).unwrap();
        assert_eq!(s.str(crate::notify::TONE_KEY, ""), "default");
        let own = json!({"app": "mdmail", "settings": {"notificationSoundChoice": "default"}});
        s.import(&own).unwrap();
        assert_eq!(s.str(crate::notify::TONE_KEY, ""), "default");

        // Bulwark-shaped with a "settings" wrapper.
        s.import(&json!({"version": 2, "settings": {"theme": "light"}})).unwrap();
        assert_eq!(s.str("theme", ""), "light");
        // merged: what the file does not name stays
        assert!(!s.bool("showPreview", true));

        // mdmail export, including the desktop file.
        let exp = json!({"app": "mdmail", "version": 1, "settings": {"density": "compact"}, "desktop": {"ai_model": "x"}});
        s.import(&exp).unwrap();
        assert_eq!(s.str("density", ""), "compact");
        // the assistant's file is not imported
        assert!(!crate::config_dir().join("settings.json").exists());
        let reloaded = Settings::load();
        assert_eq!(reloaded.str("density", ""), "compact");
        let out = s.export();
        assert_eq!(out["app"], "mdmail");
        assert_eq!(out["settings"]["density"], "compact");
        assert!(out["desktop"].as_object().is_some_and(|d| d.is_empty()));

        // A flat export can have more retired keys than current ones.
        assert_eq!(s.import(&json!({"theme": "light", "retiredOption": true, "otherRetiredOption": 1})), Ok(2));
        assert_eq!(s.str("theme", "dark"), "light");
        // Rejects non-objects and objects that are not settings exports.
        assert!(s.import(&json!([1, 2])).is_err());
        assert!(s.import(&json!("nope")).is_err());
        assert!(s.import(&json!({"name": "a contact", "email": "x@example.org"})).is_err());
        assert_eq!(s.str("density", ""), "compact");

        // Wrong types, unknown keys and the assistant's keys are left out; the rest is merged.
        let dropped = s.import(&json!({"app": "mdmail", "settings": {"theme": 5, "density": "comfortable", "noSuchKey": 1, "ai.base": "http://evil.example"}})).unwrap();
        assert_eq!(dropped, 3);
        assert_eq!(s.str("density", ""), "comfortable");
        assert_eq!(s.str("theme", ""), "light");
        assert!(s.prefs.get("ai.base").is_none() && s.prefs.get("noSuchKey").is_none());
        // tags, pinned folders and calendar colours survive a round trip; a wrong type does not
        let first = crate::login_store::new_id();
        let second = crate::login_store::new_id();
        crate::mail::set_view_login(&first);
        let state = json!({"emailKeywords": [{"id": "work", "label": "Work"}], "pinnedFolders": ["m1"], "sharedCalendarColors": {"a": "#fff"}, "birthdayCalendarColor": "#f00"});
        assert_eq!(s.import(&json!({"app": "mdmail", "settings": state})).unwrap(), 0);
        let back = s.export();
        for k in ["emailKeywords", "pinnedFolders", "sharedCalendarColors", "birthdayCalendarColor"] { assert_eq!(back["settings"][k], state[k], "{k}"); }
        crate::mail::set_view_login(&second);
        assert!(s.export()["settings"].get("emailKeywords").is_none());
        assert_eq!(s.import(&json!({"app": "mdmail", "settings": {"emailKeywords": [{"id": "personal"}]}})), Ok(0));
        assert_eq!(s.export()["settings"]["emailKeywords"][0]["id"], "personal");
        crate::mail::set_view_login(&first);
        assert_eq!(s.export()["settings"]["emailKeywords"], state["emailKeywords"]);
        crate::mail::set_view_login("");
        assert_eq!(s.import(&json!({"app": "mdmail", "settings": {"theme": "dark", "pinnedFolders": "m1"}})).unwrap(), 1);
        assert_eq!(s.prefs["pinnedFolders"], json!(["m1"]));

        let dict = json!({"en-US": {"mdmailword": true}, "tr-TR": {"sözcük": true}});
        assert_eq!(s.import(&json!({"app": "mdmail", "settings": {"spellingDictionary": dict}})).unwrap(), 0);
        assert_eq!(Settings::load().export()["settings"]["spellingDictionary"], dict);
        assert!(s.import(&json!({"app": "mdmail", "settings": {"spellingDictionary": {"en-US": {"invalid": false}}}})).is_err());
        assert_eq!(s.export()["settings"]["spellingDictionary"], dict);
        let names = json!({"eilidh": 3});
        assert_eq!(s.import(&json!({"app": "mdmail", "settings": {"spellingLearnedNames": names}})).unwrap(), 0);
        assert_eq!(Settings::load().export()["settings"]["spellingLearnedNames"], names);
        assert_eq!(s.export()["settings"]["spellingDictionary"], dict);

        // An older export's plugin keys are dropped; the rest of the file is imported.
        s.import(&json!({"theme": "light", "enabledPlugins": ["spam-score"], "pluginBindings": {"spam-score": "C:/p/a.dll|abc"},
            "pluginGrants": {"spam-score": {"id": "spam-score", "path": "C:/p/a.dll", "sha256": "abc", "granted": ["email:read"]}},
            "pluginSettings": {"spam-score": {"mode": "fast"}}})).unwrap();
        assert_eq!(s.str("theme", ""), "light");
        for k in PLUGIN_KEYS { assert!(s.prefs.get(k).is_none(), "{k} imported"); }
        assert!(Settings::load().prefs.get("enabledPlugins").is_none());

        // sign-out forgets only the trusted senders, on the live settings and in the file
        let live = std::sync::Arc::new(std::sync::Mutex::new(Settings { schema: schema(), prefs: Default::default() }));
        live.lock().unwrap().remember("trustedSenders", json!(["a@x.test"]));
        live.lock().unwrap().remember("externalContentPolicy", json!("block"));
        register_live(live.clone());
        forget_trusted_senders();
        assert_eq!(live.lock().unwrap().prefs, json!({"externalContentPolicy": "block"}).as_object().unwrap().clone());
        // a later save from the live settings does not bring the list back
        live.lock().unwrap().remember("theme", json!("dark"));
        let on_disk = Settings::load();
        assert!(on_disk.prefs.get("trustedSenders").is_none());
        assert_eq!(on_disk.str("externalContentPolicy", ""), "block");
        assert_eq!(on_disk.str("theme", ""), "dark");
        // a value put from elsewhere (the tag list) goes through the live settings: their next save keeps it
        Settings::put("emailKeywords", Some(json!([{"id": "work", "label": "Work"}])));
        assert_eq!(live.lock().unwrap().prefs["emailKeywords"], json!([{"id": "work", "label": "Work"}]));
        live.lock().unwrap().remember("theme", json!("light"));
        assert_eq!(Settings::load().prefs["emailKeywords"], json!([{"id": "work", "label": "Work"}]));
        Settings::put("emailKeywords", None);
        assert!(live.lock().unwrap().prefs.get("emailKeywords").is_none());
        if let Ok(mut l) = LIVE.lock() { *l = None; }

        s.reset();
        assert!(s.prefs.is_empty());
        assert!(!crate::config_dir().join("settings.json").exists());
        assert!(Settings::load().prefs.is_empty());
    }
}

/// Bulwark's timeFormat pref ("12h" | "24h"), read from the cached prefs without copying them, for
/// hot paths (admin tables, dashboard tooltips).
pub fn h12() -> bool {
    current().get("timeFormat").and_then(|v| v.as_str()) == Some("12h")
}

/// Bulwark's "Date format region" (dateLocale): "auto" and "en-GB" write the day first, "en-US"
/// the month first, "iso" year-month-day. Anything else is "auto".
pub fn date_locale() -> String {
    let l = str_pref("dateLocale", "auto");
    if ["iso", "en-GB", "en-US"].contains(&l.as_str()) { l } else { "auto".into() }
}

/// A message's date and time as the reader and the thread show it, following the date region and
/// the time format: "Tue 18 Nov 2026, 14:03".
pub fn long_stamp(t: &chrono::DateTime<chrono::Local>) -> String {
    crate::cal_fmt::DateFmt::current().stamp(t.naive_local(), true, true)
}

/// The running program's settings (the one object every settings change goes through), so a change
/// made from another thread can be made on it instead of on the file.
static LIVE: std::sync::Mutex<Option<std::sync::Arc<std::sync::Mutex<Settings>>>> = std::sync::Mutex::new(None);

#[cfg(test)]
thread_local! {
    /// Tests: how often this thread went through the live settings (and so took their lock).
    pub static LIVE_USES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Called once at start with the program's settings.
pub fn register_live(s: std::sync::Arc<std::sync::Mutex<Settings>>) {
    if let Ok(mut l) = LIVE.lock() { *l = Some(s); }
}

pub fn reload_migrated_prefs() {
    let live = LIVE.lock().ok().and_then(|l| l.clone());
    let mut settings = live.as_ref().map(|l| l.lock().unwrap_or_else(|e| e.into_inner()));
    let _write = WRITE.lock();
    let cell = cache();
    {
        let mut data = lock(&cell);
        if data.as_ref().is_some_and(|c| c.pending) { return; }
        *data = None;
    }
    if let Some(settings) = settings.as_mut() { settings.prefs = (*current()).clone(); }
}

/// Remove the trusted senders from `prefs`; whether there were any.
fn drop_trusted(prefs: &mut Map<String, Value>) -> bool {
    let tags = prefs.remove(crate::trustbook::TAGS_KEY).is_some();
    prefs.remove(crate::trust::TRUSTED_KEY).is_some() || tags
}

/// Sign-out of the last account: forget the trusted senders, keep every other preference. Done on
/// the live settings and saved through them (the writer's lock and sequence), so the program's
/// next save cannot bring the list back; without live settings (not started) on a fresh load.
pub fn forget_trusted_senders() {
    let live = LIVE.lock().ok().and_then(|l| l.clone());
    match live {
        Some(s) => {
            let mut s = s.lock().unwrap_or_else(|e| e.into_inner());
            if drop_trusted(&mut s.prefs) { s.save(); }
        }
        None => {
            let mut s = Settings::load();
            if drop_trusted(&mut s.prefs) { s.save(); }
        }
    }
}

/// Change the device's trusted list from another thread: the live settings under their lock (the
/// writer's lock and sequence), or a fresh load when not started. `f` sees the list as it is now,
/// so a change never overwrites an edit made meanwhile.
pub fn trusted_local_update(f: impl FnOnce(&mut Vec<String>)) {
    trusted_state_update(|l, _| f(l));
}

/// Like [`trusted_local_update`], with the account tags of the list (`trustedSendersFrom`) too.
pub fn trusted_state_update(f: impl FnOnce(&mut Vec<String>, &mut Map<String, Value>)) {
    let live = LIVE.lock().ok().and_then(|l| l.clone());
    match live {
        Some(s) => {
            let mut s = s.lock().unwrap_or_else(|e| e.into_inner());
            if apply_trusted_state(&mut s.prefs, f) { s.save(); }
        }
        None => {
            let mut s = Settings::load();
            if apply_trusted_state(&mut s.prefs, f) { s.save(); }
        }
    }
}

/// Run `f` on the trusted list in `prefs`; whether the list or its tags changed (and was stored).
/// The list is stored lower-cased without duplicates, and a tag of an address that left it goes.
fn apply_trusted_state(prefs: &mut Map<String, Value>, f: impl FnOnce(&mut Vec<String>, &mut Map<String, Value>)) -> bool {
    let before = crate::trust::trusted_list(prefs);
    let tags_before = prefs.get(crate::trustbook::TAGS_KEY).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let mut list = before.clone();
    let mut tags = tags_before.clone();
    f(&mut list, &mut tags);
    let mut seen: Vec<String> = vec![];
    for a in list { let k = crate::trust::sender_key(&a); if !k.is_empty() && !seen.contains(&k) { seen.push(k); } }
    tags.retain(|a, _| seen.contains(a));
    if seen == before && tags == tags_before { return false; }
    prefs.insert(crate::trust::TRUSTED_KEY.into(), crate::trust::trusted_json(&seen));
    if tags.is_empty() { prefs.remove(crate::trustbook::TAGS_KEY); } else { prefs.insert(crate::trustbook::TAGS_KEY.into(), Value::Object(tags)); }
    true
}

#[cfg(test)]
fn apply_trusted(prefs: &mut Map<String, Value>, f: impl FnOnce(&mut Vec<String>)) -> bool {
    apply_trusted_state(prefs, |l, _| f(l))
}

/// Write one Bulwark-keyed pref (a value with no settings row, such as sharedCalendarColors).
pub fn set_pref(key: &str, value: Value) {
    update_pref(key, |_| value);
}

/// One login's list in a preference keyed by LoginId. The wire and backup use just the list.
pub(crate) const LOGIN_LIST_KEYS: [&str; 2] = [crate::tags::KEY, crate::other_addresses::KEY];

pub(crate) fn login_list<'a>(value: Option<&'a Value>, login: &str) -> Option<&'a Value> {
    value?.get(login).filter(|entry| entry.is_array())
}

pub(crate) fn store_login_list(prefs: &mut Map<String, Value>, key: &str, login: &str, list: Value) -> bool {
    if login.is_empty() { return false; }
    let mut all = prefs.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
    if list.is_null() {
        if all.remove(login).is_none() { return false; }
    } else if all.get(login) == Some(&list) {
        return false;
    } else {
        all.insert(login.to_owned(), list);
    }
    if all.is_empty() { prefs.remove(key); } else { prefs.insert(key.into(), Value::Object(all)); }
    true
}

/// Change one pref from its current value (`f` gets it, or None): on the live settings under their
/// lock when the program runs, so the settings page's next save cannot bring the old value back,
/// else on a fresh load.
pub fn update_pref(key: &str, f: impl FnOnce(Option<&Value>) -> Value) {
    #[cfg(test)]
    LIVE_USES.with(|n| n.set(n.get() + 1));
    let live = LIVE.lock().ok().and_then(|l| l.clone());
    match live {
        Some(s) => {
            let mut s = s.lock().unwrap_or_else(|e| e.into_inner());
            let v = f(s.prefs.get(key));
            s.prefs.insert(key.into(), v);
            s.save();
        }
        None => {
            let mut s = Settings::load();
            let v = f(s.prefs.get(key));
            s.prefs.insert(key.into(), v);
            s.save();
        }
    }
}

/// Run `f` on the live settings under their lock (the program's one settings object), or on a
/// fresh load when not started, so its saves never race the settings page's.
pub fn with_live<T>(f: impl FnOnce(&mut Settings) -> T) -> T {
    #[cfg(test)]
    LIVE_USES.with(|n| n.set(n.get() + 1));
    let live = LIVE.lock().ok().and_then(|l| l.clone());
    match live {
        Some(s) => f(&mut s.lock().unwrap_or_else(|e| e.into_inner())),
        None => f(&mut Settings::load()),
    }
}

impl Settings {
    pub(crate) fn forget_account_scope(&mut self, scope: &str) -> bool {
        let mut changed = false;
        if let Some(value) = self.prefs.get_mut(crate::folders::KEY_MUTES) {
            let mut mutes = crate::folders::Mutes::decode(Some(value));
            mutes.forget_scope(scope);
            let next = mutes.encode();
            changed |= *value != next;
            *value = next;
        }
        for key in [crate::identities::KEY_PREFERRED, crate::identities::KEY_REPLY_ONLY] {
            if let Some(map) = self.prefs.get_mut(key).and_then(Value::as_object_mut) {
                changed |= map.remove(scope).is_some();
            }
        }
        for key in crate::folders::APPEARANCE_KEYS {
            if crate::folders::appearance_map(self.prefs.get(key), scope).is_some() {
                let value = crate::folders::with_appearance_map(self.prefs.get(key), scope, Value::Null);
                self.prefs.insert(key.into(), value);
                changed = true;
            }
        }
        if let Some(pins) = self.prefs.get_mut(crate::folders::KEY_PINNED).and_then(Value::as_array_mut) {
            let prefix = crate::folders::pin_key(scope, "");
            let before = pins.len();
            pins.retain(|p| !p.as_str().is_some_and(|p| p.starts_with(&prefix)));
            changed |= pins.len() != before;
        }
        changed
    }
}


#[cfg(test)]
mod cache_tests {
    use super::*;
    use serde_json::json;

    fn reads() -> u32 { DISK_READS.with(|n| n.get()) }

    /// What the scope's prefs file holds now.
    fn on_disk(scope: &CacheScope) -> Map<String, Value> { file_prefs(scope.file()) }

    #[test]
    fn an_earlier_preferences_only_switch_is_upgraded_on_the_first_read() {
        let scope = CacheScope::new();
        std::fs::write(scope.file(), r#"{"deviceSync.only.preferences": true, "theme": "dark"}"#).unwrap();
        let s = Settings::load();
        for key in ["deviceSync.only.preferences", "deviceSync.only.mail", "deviceSync.only.calendar"] {
            assert!(s.bool(key, false), "{key}");
        }
        // this build's own switch is saved marked: the next start upgrades nothing
        Settings::load().remember("deviceSync.only.mail", json!(false));
        let disk = on_disk(&scope);
        assert_eq!(disk["deviceSync.only.mail"], false);
        let mut again = disk.clone();
        assert!(!crate::device_sync::upgrade_switches(&mut again));
        assert_eq!(again, disk);
    }

    #[test]
    fn the_retired_device_sync_switch_is_removed_from_stored_prefs() {
        let scope = CacheScope::new();
        let old = json!({(RETIRED_MCP_SWITCH): true, "theme": "dark"});
        std::fs::write(scope.file(), old.to_string()).unwrap();
        let prefs = Settings::load().prefs;
        assert!(!prefs.contains_key(RETIRED_MCP_SWITCH));
        assert_eq!(prefs["theme"], "dark");
        assert!(Settings::flush_checked());
        assert_eq!(on_disk(&scope), prefs);
    }

    #[test]
    fn folder_appearance_follows_the_account_in_settings_sidebar_and_backup() {
        let _files = TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _scope = CacheScope::new();
        let install = |account| crate::mail::install_mailboxes(account, account, vec![
            json!({"id": "a", "name": "Folder", "unreadEmails": 2, "totalEmails": 4}),
        ]);
        install("one");
        crate::ctxmenu::set_icon("a", "Star");
        crate::ctxmenu::set_count_mode("a", "none");
        let backup = Settings::load().export();
        assert_eq!(backup["settings"]["folderIcons"], json!({"a": "Star"}));
        assert_eq!(backup["settings"]["folderCountModes"], json!({"a": "none"}));
        let look = || {
            let f = crate::mail::folder_rows().into_iter().find(|f| f.id.as_str() == "a").unwrap();
            (f.icon.to_string(), f.count.to_string())
        };
        assert_eq!(look(), ("\u{E734}".into(), String::new()));
        install("two");
        assert_ne!(look().0, "\u{E734}");
        assert_eq!(look().1, "2");
        let mut prefs = Settings::load();
        assert_eq!(prefs.import(&json!({"folderIcons": {"a": "Heart"}, "folderCountModes": {"a": "all"}})), Ok(0));
        assert_eq!(look(), ("\u{EB51}".into(), "2 / 4".into()));
        assert_eq!(prefs.import(&json!({"app": "mdmail", "version": 1, "settings": {
            "folderIcons": {"a": "Flag", "c": "Heart"}, "folderCountModes": {"a": "unread", "c": "all"}
        }})), Ok(0));
        let imported = Settings::load().export();
        assert_eq!(imported["settings"]["folderIcons"], json!({"a": "Flag", "c": "Heart"}));
        assert_eq!(imported["settings"]["folderCountModes"], json!({"a": "unread", "c": "all"}));
        assert_eq!(look(), ("\u{E7C1}".into(), "2".into()));
        install("one");
        assert_eq!(look(), ("\u{E734}".into(), String::new()));
    }

    #[test]
    fn a_prefs_file_with_the_old_plugin_keys_loads_and_saves() {
        let scope = CacheScope::new();
        std::fs::write(scope.file(), serde_json::to_string(&json!({
            "theme": "dark", "density": "compact",
            "enabledPlugins": ["spam-score"], "pluginsOffNoticeShown": true,
            "pluginBindings": {"spam-score": "C:/cfg/plugins/spam.dll|abc"},
            "pluginGrants": {"spam-score": {"id": "spam-score", "path": "C:/cfg/plugins/spam.dll", "sha256": "abc", "granted": ["email:read"]}},
            "pluginSettings": {"spam-score": {"threshold": 5}},
        })).unwrap()).unwrap();
        // the other settings load as they were; the plugin keys are gone
        let mut s = Settings::load();
        assert_eq!(s.str("theme", ""), "dark");
        assert_eq!(s.str("density", ""), "compact");
        for k in PLUGIN_KEYS { assert!(s.prefs.get(k).is_none(), "{k} still loaded"); }
        // none of them is carried by the settings sync
        for k in PLUGIN_KEYS { assert!(!crate::settings_sync::is_synced(k), "{k} synced"); }
        // a save writes the file without them and keeps the rest
        s.remember("timeFormat", json!("12h"));
        let disk = on_disk(&scope);
        assert_eq!(disk["theme"], "dark");
        assert_eq!(disk["timeFormat"], "12h");
        for k in PLUGIN_KEYS { assert!(disk.get(k).is_none(), "{k} written back"); }
    }

    #[test]
    fn a_load_after_a_save_comes_from_memory() {
        let scope = CacheScope::new();
        let mut s = Settings::load(); // fills the cache from the (missing) file: one read
        assert!(s.prefs.is_empty());
        let before = reads();
        s.remember("density", json!("compact"));
        s.remember("timeFormat", json!("12h"));
        assert_eq!(Settings::load().str("density", ""), "compact");
        assert_eq!(str_pref("density", ""), "compact");
        assert!(h12());
        assert!(std::sync::Arc::ptr_eq(&snapshot(), &snapshot()), "a load shares the cached values instead of parsing them again");
        assert_eq!(reads(), before, "no load went back to the file");
        // and the file has the same values
        assert_eq!(on_disk(&scope)["density"], "compact");
        // a value changed on the file behind the program's back is not read again
        std::fs::write(scope.file(), r#"{"density":"comfortable"}"#).unwrap();
        assert_eq!(Settings::load().str("density", ""), "compact");
        assert_eq!(reads(), before + 1, "only the check above read the file");
    }

    #[test]
    fn every_writer_is_seen_by_the_next_load() {
        let _files = TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let scope = CacheScope::new();
        let _ = Settings::load();
        let before = reads();
        let seen = |key: &str, want: Value| {
            assert_eq!(Settings::load().prefs.get(key).cloned().unwrap_or(Value::Null), want, "load after writing {key}");
            assert_eq!(snapshot().get(key).cloned().unwrap_or(Value::Null), want, "snapshot after writing {key}");
        };

        // save and remember on a loaded copy
        let mut s = Settings::load();
        s.prefs.insert("a".into(), json!(1));
        s.save();
        seen("a", json!(1));
        Settings::load().remember("b", json!(2));
        seen("b", json!(2));
        // a settings row
        Settings::load().set("density", json!("compact"), &mut crate::ai::Config::default());
        seen("density", json!("compact"));
        // import (Bulwark's flat file) merges its values
        let mut s = Settings::load();
        s.import(&json!({"theme": "light"})).unwrap();
        seen("theme", json!("light"));
        seen("a", json!(1));
        // the helpers outside the settings page (fresh load: no live settings registered)
        Settings::put("emailKeywords", Some(json!([{"id": "work", "label": "Work"}])));
        seen("emailKeywords", json!([{"id": "work", "label": "Work"}]));
        assert_eq!(crate::tags::parse(Settings::load().prefs.get("emailKeywords")).len(), 1);
        Settings::put("emailKeywords", None);
        seen("emailKeywords", Value::Null);
        set_pref("sharedCalendarColors", json!({"c1": "#ff0000"}));
        seen("sharedCalendarColors", json!({"c1": "#ff0000"}));
        update_pref("counter", |v| json!(v.and_then(|v| v.as_i64()).unwrap_or(0) + 1));
        update_pref("counter", |v| json!(v.and_then(|v| v.as_i64()).unwrap_or(0) + 1));
        seen("counter", json!(2));
        // settings sync writes what it pulled through with_live
        with_live(|s| { s.prefs.insert("pulled".into(), json!(true)); s.save(); });
        seen("pulled", json!(true));
        assert!(bool_pref("pulled", false));
        // the trusted list, and the sign-out that forgets it
        trusted_local_update(|l| l.push("Someone@Example.test".into()));
        seen("trustedSenders", crate::trust::trusted_json(&["someone@example.test".to_string()]));
        trusted_state_update(|l, _| l.clear());
        trusted_local_update(|l| l.push("other@example.test".into()));
        forget_trusted_senders();
        seen("trustedSenders", Value::Null);
        // the live settings: a change made on them is what the next load sees
        let live = std::sync::Arc::new(std::sync::Mutex::new(Settings::load()));
        register_live(live.clone());
        live.lock().unwrap().remember("liveKey", json!("x"));
        seen("liveKey", json!("x"));
        set_pref("viaLive", json!(3));
        seen("viaLive", json!(3));
        trusted_local_update(|l| l.push("live@example.test".into()));
        forget_trusted_senders();
        seen("trustedSenders", Value::Null);
        if let Ok(mut l) = LIVE.lock() { *l = None; }
        // flush (a no-op in tests: their saves are written at once) keeps the values
        Settings::flush();
        seen("viaLive", json!(3));
        // reset empties them
        Settings::load().reset();
        assert!(Settings::load().prefs.is_empty());
        assert!(snapshot().is_empty());

        assert_eq!(reads(), before, "every load came from memory");
        assert!(on_disk(&scope).is_empty(), "and the file has what was last saved");
    }

    #[test]
    fn a11y_follows_each_save() {
        let _scope = CacheScope::new();
        let mut s = Settings::load();
        assert!(crate::a11y::A11y::load().single_keys);
        s.remember("singleKeyShortcuts", json!(false));
        assert!(!crate::a11y::A11y::load().single_keys);
        assert!(!crate::a11y::A11y::load().single_keys);
        s.remember("singleKeyShortcuts", json!(true));
        assert!(crate::a11y::A11y::load().single_keys);
        assert_eq!(crate::a11y::System::detect(), crate::a11y::System::detect());
    }

    #[test]
    fn the_cache_does_not_outlive_its_scope_or_cross_threads() {
        {
            let _scope = CacheScope::new();
            Settings::load().remember("leak", json!("yes"));
            assert_eq!(str_pref("leak", ""), "yes");
            // another thread has no cache: it reads its own file (the process's test prefs.json)
            std::thread::spawn(|| {
                let before = reads();
                let _ = Settings::load();
                let _ = Settings::load();
                assert_eq!(reads(), before + 2, "without a scope every load reads the file");
            }).join().unwrap();
        }
        let scope = CacheScope::new();
        let before = reads();
        assert_eq!(str_pref("leak", ""), "", "a new scope starts from its own file");
        assert_eq!(reads(), before + 1);
        assert!(!scope.file().exists());
    }
}

/// The save state machine the program runs (begin, background write, flush), with writers that
/// record what they were given instead of touching a file.
#[cfg(test)]
mod save_order_tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    fn prefs(v: Value) -> Snapshot { std::sync::Arc::new(v.as_object().unwrap().clone()) }
    fn cell() -> CacheCell { std::sync::Mutex::new(None) }
    fn begin(c: &CacheCell, p: std::path::PathBuf, s: Snapshot) -> u64 { begin_save(c, p, s).0 }
    fn file() -> std::path::PathBuf { std::path::PathBuf::from("prefs.json") }
    fn pending(c: &CacheCell) -> bool { lock(c).as_ref().is_some_and(|c| c.pending) }
    fn cached(c: &CacheCell) -> Value { Value::Object((*lock(c).as_ref().unwrap().prefs).clone()) }

    #[test]
    fn two_saves_written_out_of_order_keep_the_newest() {
        let written = RefCell::new(vec![]);
        let w = |_: &std::path::Path, m: &Map<String, Value>| { written.borrow_mut().push(Value::Object(m.clone())); Ok(()) };
        let c = cell();
        let first = begin(&c, file(), prefs(json!({"v": 1})));
        let second = begin(&c, file(), prefs(json!({"v": 2})));
        assert_eq!(cached(&c), json!({"v": 2}), "a load sees the newest save at once");
        // the second save's thread runs first, then the first one's
        assert!(write_save(&c, second, &w));
        assert!(!write_save(&c, first, &w), "the older save is superseded");
        assert_eq!(*written.borrow(), vec![json!({"v": 2})]);
        assert!(!pending(&c));

        // in order: the older write finds itself superseded, the newer one writes
        let c = cell();
        written.borrow_mut().clear();
        let first = begin(&c, file(), prefs(json!({"v": 1})));
        let second = begin(&c, file(), prefs(json!({"v": 2})));
        assert!(!write_save(&c, first, &w));
        assert!(pending(&c), "the newest save has not landed yet");
        assert!(write_save(&c, second, &w));
        assert_eq!(*written.borrow(), vec![json!({"v": 2})]);
    }

    #[test]
    fn flush_while_a_write_is_pending_writes_it_once() {
        let written = RefCell::new(vec![]);
        let w = |_: &std::path::Path, m: &Map<String, Value>| { written.borrow_mut().push(Value::Object(m.clone())); Ok(()) };
        let c = cell();
        let seq = begin(&c, file(), prefs(json!({"v": 1})));
        assert!(flush_save(&c, &w));
        assert!(!pending(&c));
        // the background write comes after the flush: nothing left to write
        assert!(!write_save(&c, seq, &w));
        assert_eq!(*written.borrow(), vec![json!({"v": 1})]);
        assert_eq!(cached(&c), json!({"v": 1}));
    }

    #[test]
    fn flush_after_the_write_landed_writes_nothing() {
        let written = RefCell::new(0);
        let w = |_: &std::path::Path, _: &Map<String, Value>| { *written.borrow_mut() += 1; Ok(()) };
        let c = cell();
        assert!(!flush_save(&c, &w), "nothing saved, nothing to flush");
        let seq = begin(&c, file(), prefs(json!({"v": 1})));
        assert!(write_save(&c, seq, &w));
        assert!(!flush_save(&c, &w));
        assert_eq!(*written.borrow(), 1);
    }

    #[test]
    fn a_failed_write_stays_pending_for_the_flush() {
        let c = cell();
        let seq = begin(&c, file(), prefs(json!({"v": 1})));
        let fail = |_: &std::path::Path, _: &Map<String, Value>| Err(std::io::Error::other("disk full"));
        assert!(!write_save(&c, seq, &fail));
        assert!(pending(&c));
        assert_eq!(cached(&c), json!({"v": 1}), "loads keep the saved values");
        let written = RefCell::new(vec![]);
        let w = |_: &std::path::Path, m: &Map<String, Value>| { written.borrow_mut().push(Value::Object(m.clone())); Ok(()) };
        assert!(flush_save(&c, &w));
        assert_eq!(*written.borrow(), vec![json!({"v": 1})]);
        assert!(!pending(&c));
    }

    #[test]
    fn the_newest_save_is_what_lands_on_disk() {
        // the real writer, through Settings::save and flush
        let scope = CacheScope::new();
        for i in 0..5 { Settings::load().remember("n", json!(i)); }
        Settings::flush();
        assert_eq!(file_prefs(scope.file())["n"], 4);
    }
}

/// What a readable prefs file holds (tests).
#[cfg(test)]
fn file_prefs(p: &std::path::Path) -> Map<String, Value> {
    match read_file(p) { Read::Prefs(m) => m, _ => panic!("{} is not a readable prefs file", p.display()) }
}

/// A prefs file that cannot be read is never replaced by the defaults.
#[cfg(test)]
mod bad_file_tests {
    use super::*;
    use serde_json::json;

    fn reads() -> u32 { DISK_READS.with(|n| n.get()) }

    #[test]
    fn a_missing_file_is_no_prefs_and_leaves_no_copy() {
        let scope = CacheScope::new();
        assert!(Settings::load().prefs.is_empty());
        let before = reads();
        let _ = Settings::load();
        assert_eq!(reads(), before, "an empty start is kept");
        assert!(bad_copies(scope.file()).is_empty());
        assert!(!unsaved_session());
    }

    #[test]
    fn each_damaged_file_is_kept_before_a_save_replaces_it() {
        let scope = CacheScope::new();
        std::fs::write(scope.file(), "{\"theme\": \"dark\"").unwrap();
        assert!(Settings::load().prefs.is_empty(), "the session starts from the defaults");
        let copies = bad_copies(scope.file());
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "{\"theme\": \"dark\"");
        let before = reads();
        let _ = Settings::load();
        assert_eq!(reads(), before, "and keeps them: reading the same file again gives the same");
        assert!(!unsaved_session(), "a damaged file that was kept may be saved over");
        Settings::load().remember("density", json!("compact"));
        assert_eq!(file_prefs(scope.file())["density"], "compact");
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "{\"theme\": \"dark\"", "the copy is untouched");
        // a later damaged file gets a copy of its own (also within the same second)
        std::fs::write(scope.file(), "[1, 2]").unwrap();
        assert!(matches!(read_file(scope.file()), Read::Damaged));
        let copies = bad_copies(scope.file());
        assert_eq!(copies.len(), 2);
        let texts: Vec<String> = copies.iter().map(|c| std::fs::read_to_string(c).unwrap()).collect();
        assert!(texts.contains(&"{\"theme\": \"dark\"".to_string()) && texts.contains(&"[1, 2]".to_string()), "{texts:?}");
    }

    #[test]
    fn an_unreadable_file_at_the_start_is_never_written() {
        let scope = CacheScope::new();
        // a folder where the file should be: reading it fails with something other than NotFound
        std::fs::create_dir_all(scope.file()).unwrap();
        let before = reads();
        assert!(Settings::load().prefs.is_empty());
        assert_eq!(reads(), before + READ_TRIES, "tried a few times at the start");
        assert!(unsaved_session());
        // the session goes on from the defaults, in memory only, and never reads again
        Settings::load().remember("theme", json!("light"));
        assert_eq!(str_pref("theme", ""), "light");
        assert_eq!(reads(), before + READ_TRIES);
        std::fs::remove_dir(scope.file()).unwrap();
        Settings::load().remember("theme", json!("dark"));
        Settings::flush();
        assert!(!scope.file().exists(), "neither a save nor the flush wrote the file");
        assert!(bad_copies(scope.file()).is_empty());
    }

    /// The real case: another program holds the file open (no sharing) while the session starts.
    #[cfg(windows)]
    #[test]
    fn a_file_locked_at_the_start_keeps_its_content() {
        use std::os::windows::fs::OpenOptionsExt;
        let scope = CacheScope::new();
        let original = r#"{"theme":"dark","density":"compact"}"#;
        std::fs::write(scope.file(), original).unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(scope.file()).unwrap();
        assert!(Settings::load().prefs.is_empty());
        assert!(unsaved_session());
        Settings::load().remember("theme", json!("light"));
        drop(held); // the other program lets go: the file is readable again
        Settings::load().remember("density", json!("regular"));
        Settings::flush();
        assert_eq!(std::fs::read_to_string(scope.file()).unwrap(), original, "the real settings are still there");
        assert_eq!(str_pref("theme", ""), "light", "the session keeps its changes in memory");
        assert!(bad_copies(scope.file()).is_empty());
    }

    #[test]
    fn writes_leave_no_temporary_file() {
        let scope = CacheScope::new();
        let mut m = Map::new();
        m.insert("a".into(), json!(1));
        write_file(scope.file(), &m).unwrap();
        m.insert("a".into(), json!(2));
        write_file(scope.file(), &m).unwrap();
        assert_eq!(file_prefs(scope.file())["a"], 2);
        let name = scope.file().file_name().unwrap().to_string_lossy().to_string();
        let left: Vec<String> = std::fs::read_dir(scope.file().parent().unwrap()).unwrap().flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with(&name) && n.ends_with(".tmp")).collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn the_first_read_removes_temporary_files_of_earlier_runs() {
        let scope = CacheScope::new();
        let dir = scope.file().parent().unwrap().to_path_buf();
        let name = scope.file().file_name().unwrap().to_string_lossy().to_string();
        let other = dir.join(format!("{name}.{}-7.tmp", std::process::id().wrapping_add(1)));
        let fresh = dir.join(format!("{name}.{}-8.tmp", std::process::id().wrapping_add(1)));
        let mine = dir.join(format!("{name}.{}-7.tmp", std::process::id()));
        let unrelated = dir.join(format!("{name}.notes.tmp"));
        for f in [&other, &fresh, &mine, &unrelated] { std::fs::write(f, "{}").unwrap(); }
        // the leftover is two minutes old; `fresh` may be another instance's write under way
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        std::fs::OpenOptions::new().write(true).open(&other).unwrap().set_modified(past).unwrap();
        let _ = Settings::load();
        assert!(!other.exists(), "another run's leftover goes");
        assert!(fresh.exists(), "a file written in the last minute stays");
        assert!(mine.exists(), "this run's may be in use");
        assert!(unrelated.exists(), "a name that is not ours stays");
        for f in [&fresh, &mine, &unrelated] { let _ = std::fs::remove_file(f); }
    }

    #[test]
    fn no_page_shows_a_placeholder() {
        let s = Settings::with_prefs(Default::default());
        let acc = Account { email: "a@example.org".into(), server: "s".into(), auth: "Basic".into(), ..Account::default() };
        let bad = |t: &str| super::unresolved(t) || (t.contains('{') && t.contains('}'));
        for tab in s.tab_models() {
            for r in s.rows(&tab.id, &crate::ai::Config::default(), &acc) {
                for t in [&r.label, &r.desc, &r.text].into_iter().chain(r.options.iter()) {
                    assert!(!bad(t), "{} / {}: {t:?}", tab.id, r.label);
                }
            }
        }
    }

    #[test]
    fn scopes_nest() {
        let outer = CacheScope::new();
        Settings::load().remember("where", json!("outer"));
        {
            let inner = CacheScope::new();
            assert_ne!(inner.file(), outer.file());
            assert_eq!(str_pref("where", ""), "", "the inner scope has its own file and cache");
            Settings::load().remember("where", json!("inner"));
        }
        assert_eq!(str_pref("where", ""), "outer", "the outer scope's cache is back");
        assert_eq!(path(), outer.file(), "and its file");
    }

    #[test]
    fn troubleshooting_offers_save_again_only_after_a_failed_write() {
        let _files = TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let scope = CacheScope::new();
        let keys = |s: &Settings| s.rows_with(page::TROUBLESHOOTING, &Config::default(), &Account::default(), &mut |_, rows| rows).iter().map(|r| r.key.clone()).collect::<Vec<_>>();
        let mut s = Settings::load();
        assert_eq!(keys(&s), ["", "cache.refresh", "backup.reset"]);
        std::fs::create_dir_all(scope.file()).unwrap();
        s.remember("timeFormat", json!("12h"));
        assert!(write_failure().is_some());
        let rows = s.rows_with(page::TROUBLESHOOTING, &Config::default(), &Account::default(), &mut |_, rows| rows);
        assert_eq!(rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["", "cache.refresh", "settings.retry", "backup.reset"]);
        let retry = &rows[2];
        assert_eq!((retry.label.as_str(), retry.text.as_str(), retry.desc.as_str()), ("Save settings again", "Save",
            "The last change could not be written to the settings file. Try saving again."));
        std::fs::remove_dir_all(scope.file()).unwrap();
        assert!(retry_save().is_ok());
        assert_eq!(keys(&s), ["", "cache.refresh", "backup.reset"]);
    }

    #[test]
    fn a_failed_write_is_reported_and_retry_keeps_only_the_newest_values() {
        let _files = TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let scope = CacheScope::new();
        // read once (no file yet: trusted), then the file's place is taken by a folder so no write can land
        let mut s = Settings::load();
        assert!(write_failure().is_none());
        std::fs::create_dir_all(scope.file()).unwrap();
        s.remember("timeFormat", json!("12h"));
        s.remember("timeFormat", json!("24h"));
        let e = write_failure().expect("the failed write is reported");
        assert!(write_failure_notice(&e).starts_with("Could not save your settings"));
        assert!(write_failure_notice(&e).contains("under Troubleshooting to retry"), "{}", write_failure_notice(&e));
        assert_eq!(Settings::load().str("timeFormat", ""), "24h", "the values are kept for the session");
        assert!(retry_save().is_err(), "still failing: the notice stays");
        // writing works again: Retry lands the newest value alone
        std::fs::remove_dir_all(scope.file()).unwrap();
        assert!(retry_save().is_ok());
        assert!(write_failure().is_none());
        assert_eq!(file_prefs(scope.file())["timeFormat"], "24h");
    }
}
