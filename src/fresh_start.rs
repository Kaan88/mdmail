//! Park pre-v6 account files without opening them. Runtime stores use accounts-data-v6
//! even when one of the old files is locked and the backup has to wait.
use serde::{Deserialize, Serialize, de::{IgnoredAny, MapAccess, Visitor}};
use std::{io, path::{Path, PathBuf}};

pub const DATA_DIR: &str = "accounts-data-v6";
const PLAN: &str = "legacy-backup-pending.json";
const RECEIPT: &str = "legacy-backup-v6.json";
const PROBLEM_SHOWN: &str = "legacy-backup-problem-shown";
static PROBLEMS: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());
const DEVICE_PREFS: &str = "prefs-v6.json";

const OLD: &[&str] = &[
    "login.txt", "login-index.json", "login-staging.json", "login-data-staging.json",
    "login-data-v3", "login-drafts-v4", "legacy-unassigned.json", "prefs.json",
    "ai-logins.json", "ai-memory.json", "ai-chat-cleaned", "memory.txt", "compose-style.json", "calendar.json",
    "retention", "recovery", "mail-operations", "calendar-splits", "settings-sync.json",
    "settings-sync.json.tmp", "avatars", "files.json", "search-history.json", crate::reminders::STATE_FILE,
    crate::notices::FILE, "oauth-clients.json", "pending-delete.txt",
];

fn legacy_name(name: &str) -> bool {
    if name.contains(['/', '\\', ':']) || Path::new(name).components().count() != 1 { return false; }
    let known = |name: &str| OLD.contains(&name) || name == "chat.json"
        || (name.starts_with("chat-") && name.ends_with(".json"));
    known(name)
        || ["calendar.json.", "prefs.json.", "login-index.json."].iter().any(|prefix| name.starts_with(prefix))
        || (name.ends_with(".tmp") && name.match_indices('.').any(|(end, _)| known(&name[..end])))
}

#[derive(Serialize, Deserialize)]
struct Batch { backup: String, items: Vec<String> }

#[derive(Serialize, Deserialize)]
struct Receipt { backup: Option<String>, shown: bool }

fn journal<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    crate::settings::write_text(path, &serde_json::to_string(value)?)
}

fn load<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(serde_json::from_str(&text)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn exists(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn valid_backup(name: &str) -> bool {
    name.strip_prefix("legacy-backup-").is_some_and(|date|
        !date.is_empty() && date.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
}

fn rollback(root: &Path, batch: &Batch) -> io::Result<()> {
    for name in batch.items.iter().rev() {
        let from = root.join(&batch.backup).join(name);
        let to = root.join(name);
        if exists(&from)? {
            if exists(&to)? { return Err(io::Error::other("An original file was recreated while the backup was pending.")); }
            std::fs::rename(from, to)?;
        }
    }
    let dir = root.join(&batch.backup);
    if exists(&dir)? { std::fs::remove_dir(dir)?; }
    std::fs::remove_file(root.join(PLAN))
}

// prefs.json also contained device preferences. Retain only known device-wide values.
// The original preferences file is archived byte for byte, even if it is malformed.
fn device_defaults(root: &Path) -> io::Result<serde_json::Map<String, serde_json::Value>> {
    use serde::Deserializer;
    struct DeviceOnly;
    impl<'de> Visitor<'de> for DeviceOnly {
        type Value = serde_json::Map<String, serde_json::Value>;
        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("device preferences")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut device = serde_json::Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if crate::settings::device_preference(&key) {
                    device.insert(key, map.next_value()?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(device)
        }
    }
    let file = match std::fs::File::open(root.join("prefs.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e),
    };
    match serde_json::Deserializer::from_reader(std::io::BufReader::new(file)).deserialize_map(DeviceOnly) {
        Ok(device) => Ok(device),
        Err(e) if e.is_io() => Err(e.into()),
        Err(_) => Ok(Default::default()),
    }
}

fn prepare_with(root: &Path, rename: impl Fn(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    if exists(&root.join(RECEIPT))? {
        // A crash after committing the receipt leaves a harmless staging file.
        if exists(&root.join(PLAN))? { std::fs::remove_file(root.join(PLAN))?; }
        return Ok(());
    }
    if let Some(batch) = load::<Batch>(&root.join(PLAN))? {
        if !valid_backup(&batch.backup) || batch.items.iter().any(|n| !legacy_name(n)) {
            return Err(io::Error::other("Invalid legacy backup plan."));
        }
        rollback(root, &batch)?;
    }
    std::fs::create_dir_all(root)?;
    let mut items = Vec::new();
    for file in std::fs::read_dir(root)? {
        let file = file?;
        if let Some(name) = file.file_name().to_str().filter(|name| legacy_name(name)) { items.push(name.into()); }
    }
    if items.is_empty() { return journal(&root.join(RECEIPT), &Receipt { backup: None, shown: false }); }
    items.sort();

    if !exists(&root.join(DEVICE_PREFS))? {
        let device = device_defaults(root)?;
        if !device.is_empty() { crate::settings::write_file(&root.join(DEVICE_PREFS), &device)?; }
    }
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut backup = format!("legacy-backup-{date}");
    let mut suffix = 1;
    while exists(&root.join(&backup))? {
        backup = format!("legacy-backup-{date}-{suffix}");
        suffix += 1;
    }
    let batch = Batch { backup, items };
    journal(&root.join(PLAN), &batch)?;
    let target = root.join(&batch.backup);
    let result = std::fs::create_dir(&target).and_then(|_| {
        for name in &batch.items { rename(&root.join(name), &target.join(name))?; }
        journal(&root.join(RECEIPT), &Receipt { backup: Some(batch.backup.clone()), shown: false })
    });
    if let Err(error) = result {
        if let Err(rollback) = rollback(root, &batch) {
            return Err(io::Error::other(format!("{error}. Restoring the original files also failed: {rollback}")));
        }
        return Err(error);
    }
    std::fs::remove_file(root.join(PLAN))
}

pub fn prepare(root: &Path) -> io::Result<()> {
    std::fs::create_dir_all(root)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(root.join("legacy-backup.lock"))?;
    lock.try_lock()?;
    prepare_with(root, |from, to| std::fs::rename(from, to))
}

pub fn record_problem(root: &Path, error: io::Error) {
    if root.join(PROBLEM_SHOWN).is_file() { return; }
    let note = format!("Could not finish backing up previous account data in {}. mdmail will try again at the next start. {error}", root.display());
    PROBLEMS.lock().unwrap().push((root.to_owned(), note));
}

pub fn completed(root: &Path) -> bool {
    load::<Receipt>(&root.join(RECEIPT)).ok().flatten().is_some_and(|r| r.backup.as_deref().is_none_or(valid_backup))
}

pub fn take_notice(root: &Path) -> Option<String> {
    let mut pending = PROBLEMS.lock().unwrap();
    if let Some(i) = pending.iter().position(|(path, _)| path == root) {
        let _ = crate::settings::write_text(&root.join(PROBLEM_SHOWN), "shown");
        return Some(pending.swap_remove(i).1);
    }
    drop(pending);
    let mut receipt = load::<Receipt>(&root.join(RECEIPT)).ok().flatten()?;
    let backup = receipt.backup.as_deref().filter(|name| valid_backup(name))?;
    if receipt.shown { return None; }
    let path = root.join(backup);
    receipt.shown = true;
    journal(&root.join(RECEIPT), &receipt).ok()?;
    Some(format!("mdmail now stores accounts differently. Sign in again to each account. Your previous local data is in {}.", path.display()))
}

pub fn prefs_path(root: &Path) -> PathBuf { root.join(DEVICE_PREFS) }

#[cfg(test)]
mod tests {
    use super::*;
    struct Temp(PathBuf);
    impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn backup_preserves_bytes_and_shows_its_path_once() {
        let dir = Temp(std::env::temp_dir().join(crate::login_store::new_id()));
        let root = &dir.0;
        std::fs::create_dir_all(root.join("mail-operations")).unwrap();
        std::fs::write(root.join("mail-operations/bad.json"), [0xff, 0, 13, 10]).unwrap();
        std::fs::write(root.join("calendar.json"), b"{not parsed").unwrap();
        std::fs::write(root.join("prefs.json"), br#"{"theme":"dark","preferredIdentityIds":{"old":"alice"},"replyOnlyIdentities":{"old":["bob"]},"allMailFolderIds":{"old":["inbox"]}}"#).unwrap();
        prepare(root).unwrap();
        let receipt: Receipt = load(&root.join(RECEIPT)).unwrap().unwrap();
        let dest = root.join(receipt.backup.unwrap());
        assert_eq!(std::fs::read(dest.join("mail-operations/bad.json")).unwrap(), [0xff, 0, 13, 10]);
        assert_eq!(std::fs::read(dest.join("calendar.json")).unwrap(), b"{not parsed");
        assert!(!root.join("calendar.json").exists());
        let prefs: serde_json::Value = load(&prefs_path(root)).unwrap().unwrap();
        assert_eq!(prefs["theme"], "dark");
        for key in ["preferredIdentityIds", "replyOnlyIdentities", "allMailFolderIds"] { assert!(prefs[key].is_null(), "{key}"); }
        let prompt = take_notice(root).unwrap();
        assert!(prompt.contains(&dest.display().to_string()));
        prepare(root).unwrap();
        assert!(take_notice(root).is_none());
    }

    #[test]
    fn rollback_failure_is_reported_once_and_the_later_start_writes_the_receipt() {
        let dir = Temp(std::env::temp_dir().join(crate::login_store::new_id()));
        let root = &dir.0;
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(root.join("calendar.json"), b"original").unwrap();
        std::fs::write(root.join("login.txt"), b"fixture").unwrap();
        let error = prepare_with(root, |from, to| {
            if from.ends_with("login.txt") {
                std::fs::write(root.join("calendar.json"), b"collision")?;
                return Err(io::Error::other("fixture move refused"));
            }
            std::fs::rename(from, to)
        }).unwrap_err();
        assert!(!completed(root));
        record_problem(root, error);
        let note = take_notice(root).unwrap();
        assert!(note.contains(root.to_str().unwrap()) && note.contains("Restoring the original files also failed"));
        record_problem(root, io::Error::other("still blocked"));
        assert!(take_notice(root).is_none());
        std::fs::remove_file(root.join("calendar.json")).unwrap();
        prepare(root).unwrap();
        assert!(completed(root));
        assert!(take_notice(root).unwrap().contains("legacy-backup-"));
        assert!(take_notice(root).is_none());
    }

    #[test]
    fn account_preferences_and_temporary_files_stay_in_the_backup() {
        let dir = Temp(std::env::temp_dir().join(crate::login_store::new_id()));
        let root = &dir.0;
        std::fs::create_dir_all(root).unwrap();
        let prefs = br##"{"theme":"dark","emailKeywords":[{"id":"private"}],"birthdayCalendarColor":"#ffeedd","sharedCalendarColors":{"a":"red"},"notificationMutes":{"mailboxes":{"1/in":true}}}"##;
        std::fs::write(root.join("prefs.json"), prefs).unwrap();
        std::fs::write(root.join("chat-local.json.7.tmp"), b"opaque").unwrap();
        std::fs::write(root.join("oauth-clients.json.tmp"), b"pending").unwrap();
        std::fs::write(root.join("window.json.tmp"), b"device state").unwrap();
        prepare(root).unwrap();
        let receipt: Receipt = load(&root.join(RECEIPT)).unwrap().unwrap();
        let backup = root.join(receipt.backup.unwrap());
        assert_eq!(std::fs::read(backup.join("prefs.json")).unwrap(), prefs);
        assert_eq!(std::fs::read(backup.join("chat-local.json.7.tmp")).unwrap(), b"opaque");
        assert_eq!(std::fs::read(backup.join("oauth-clients.json.tmp")).unwrap(), b"pending");
        assert!(root.join("window.json.tmp").is_file());
        let device: serde_json::Value = load(&prefs_path(root)).unwrap().unwrap();
        assert_eq!(device, serde_json::json!({"theme":"dark"}));
    }

    #[test]
    fn partial_failure_rolls_back_and_next_start_retries() {
        let dir = Temp(std::env::temp_dir().join(crate::login_store::new_id()));
        let root = &dir.0;
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(root.join("chat-old.json"), b"opaque chat").unwrap();
        std::fs::write(root.join("settings-sync.json"), b"opaque sync").unwrap();
        let failure = prepare_with(root, |from, to| {
            if from.ends_with("settings-sync.json") { Err(io::Error::other("locked")) } else { std::fs::rename(from, to) }
        });
        assert!(failure.is_err());
        assert_eq!(std::fs::read(root.join("chat-old.json")).unwrap(), b"opaque chat");
        assert_eq!(std::fs::read(root.join("settings-sync.json")).unwrap(), b"opaque sync");
        assert!(take_notice(root).is_none());
        prepare(root).unwrap();
        assert!(!root.join("settings-sync.json").exists());
        assert!(take_notice(root).is_some());
    }
}
