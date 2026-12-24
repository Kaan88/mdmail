//! Where the sign-in secrets live (remembered sessions, the admin API key, the AI key).
//!
//! * One set per profile (`profile.rs`): the entry is `mdmail/<profile>/<name>`, so two
//!   profiles never share a secret.
//! * Windows: a generic credential written with `CRED_PERSIST_LOCAL_MACHINE` (C# port ADR 0008:
//!   refresh tokens must not roam with the Windows profile; the `keyring` crate can only write
//!   `CRED_PERSIST_ENTERPRISE`), the value as UTF-8. Linux: Secret Service through `keyring`.
//!   macOS: generic passwords in the user's Keychain through `keyring`.
//! * Upgrade from 0.1.0, which wrote `session.Barbican` and friends (service `Barbican`, user
//!   `<name>`) through `keyring`: the default profile adopts such an entry the first time it is
//!   read (copy, read back, then remove the old one). Other profiles never look at the old names.
//!   A downgrade to 0.1.0 after that signs in again.
use crate::profile;

/// The entry for a secret of a profile.
pub fn target(profile: &str, name: &str) -> String {
    format!("mdmail/{profile}/{name}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadError;

/// A place secrets can be kept: the real store, or a fake in the tests.
pub trait Backend {
    fn read(&self, target: &str) -> Option<String>;
    fn read_checked(&self, target: &str) -> Result<Option<String>, ReadError> { Ok(self.read(target)) }
    fn write(&self, target: &str, value: &str) -> bool;
    fn remove(&self, target: &str);
    /// The 0.1.0 entry (service `Barbican`, user `name`).
    fn read_legacy(&self, name: &str) -> Option<String>;
    fn read_legacy_checked(&self, name: &str) -> Result<Option<String>, ReadError> { Ok(self.read_legacy(name)) }
    fn remove_legacy(&self, name: &str);
}

/// A metadata-only lookup, separate from the interface that can read or change secret values.
pub(crate) trait Presence {
    fn contains(&self, target: &str) -> bool;
    fn contains_legacy(&self, name: &str) -> bool;
}

pub(crate) fn contains(b: &dyn Presence, profile: &str, name: &str) -> bool {
    b.contains(&target(profile, name)) || (profile::is_default(profile) && b.contains_legacy(name))
}

/// Where a secret read came from (for the one diagnostic line per start; never a value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The profile's own entry (`mdmail/<profile>/<name>`).
    New,
    /// A 0.1.0 entry, adopted just now.
    Legacy,
    /// Nothing stored.
    None,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self { Source::New => "new", Source::Legacy => "legacy", Source::None => "none" }
    }
}

/// A secret of `profile`; the default profile adopts a 0.1.0 entry when it has none of its own.
pub fn load(b: &dyn Backend, profile: &str, name: &str) -> Option<String> {
    load_with_source(b, profile, name).0
}

/// Inspect the current and legacy keys without migrating either. Absence is distinct from
/// an unavailable store. Conflicting copies cannot establish what the full inventory contains.
pub fn load_checked(b: &dyn Backend, profile: &str, name: &str) -> Result<Option<String>, ReadError> {
    let current = b.read_checked(&target(profile, name))?;
    if !profile::is_default(profile) { return Ok(current); }
    let legacy = b.read_legacy_checked(name)?;
    match (&current, &legacy) {
        (Some(a), Some(b)) if a != b => Err(ReadError),
        _ => Ok(current.or(legacy)),
    }
}

/// [`load`], and where the value came from.
pub fn load_with_source(b: &dyn Backend, profile: &str, name: &str) -> (Option<String>, Source) {
    let t = target(profile, name);
    if let Some(v) = b.read(&t) { return (Some(v), Source::New); }
    if !profile::is_default(profile) { return (None, Source::None); }
    let Some(old) = b.read_legacy(name) else {
        // another instance may have migrated between the two reads
        return match b.read(&t) { Some(v) => (Some(v), Source::New), None => (None, Source::None) };
    };
    if b.write(&t, &old) && b.read(&t).as_deref() == Some(old.as_str()) {
        b.remove_legacy(name);
    }
    (Some(old), Source::Legacy)
}

/// Store a secret; the default profile also drops a stale 0.1.0 copy. False when it could not
/// be written (the old copy is then kept).
pub fn save(b: &dyn Backend, profile: &str, name: &str, value: &str) -> bool {
    if !b.write(&target(profile, name), value) { return false; }
    if profile::is_default(profile) { b.remove_legacy(name); }
    true
}

/// Remove a secret (sign-out): the profile's own entry, and for the default profile the 0.1.0 one.
pub fn forget(b: &dyn Backend, profile: &str, name: &str) {
    b.remove(&target(profile, name));
    if profile::is_default(profile) { b.remove_legacy(name); }
}

// ---- the real store for this process ----

// A unit-test process keeps its secrets in memory: it never writes to (or leaves anything in)
// the real Credential Manager / Secret Service.
/// The demo, and an automated test run that asks for it (`MDMAIL_TEST_MEMORY_SECRETS`), keep
/// secrets in memory: a test run must never fill the real Credential Manager / Keychain.
#[cfg(not(test))]
fn in_memory() -> bool {
    crate::ui::demo::enabled()
        || (crate::automation::enabled() && std::env::var_os("MDMAIL_TEST_MEMORY_SECRETS").is_some())
}
#[cfg(not(test))]
pub(crate) fn store() -> &'static dyn Backend {
    if in_memory() { &demo::Demo } else { &Os }
}
#[cfg(test)]
pub(crate) fn store() -> &'static mem::Mem { &mem::Mem }

pub fn get(name: &str) -> Option<String> { load(store(), profile::current(), name) }
#[cfg(not(test))]
pub(crate) fn exists(name: &str) -> bool {
    let backend: &dyn Presence = if in_memory() { &demo::Demo } else { &Os };
    contains(backend, profile::current(), name)
}
#[cfg(test)]
pub(crate) fn exists(name: &str) -> bool { contains(store(), profile::current(), name) }
pub fn set(name: &str, value: &str) -> bool { save(store(), profile::current(), name, value) }
pub fn delete(name: &str) { forget(store(), profile::current(), name) }

#[cfg(not(test))]
mod demo {
    use super::Backend;
    use std::{collections::HashMap, sync::{Mutex, OnceLock}};

    fn entries() -> &'static Mutex<HashMap<String, String>> {
        static ENTRIES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        ENTRIES.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub(super) struct Demo;
    impl super::Presence for Demo {
        fn contains(&self, t: &str) -> bool { entries().lock().unwrap().contains_key(t) }
        fn contains_legacy(&self, _: &str) -> bool { false }
    }
    impl Backend for Demo {
        fn read(&self, t: &str) -> Option<String> { entries().lock().unwrap().get(t).cloned() }
        fn write(&self, t: &str, v: &str) -> bool { entries().lock().unwrap().insert(t.into(), v.into()); true }
        fn remove(&self, t: &str) { entries().lock().unwrap().remove(t); }
        fn read_legacy(&self, _: &str) -> Option<String> { None }
        fn remove_legacy(&self, _: &str) {}
    }
}

#[cfg(test)]
mod mem {
    use super::Backend;
    use std::collections::HashMap;
    use std::sync::Mutex;

    static NEW: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    fn with<R>(f: impl FnOnce(&mut HashMap<String, String>) -> R) -> R {
        f(NEW.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
    }

    /// The in-process store the `get`/`set`/`delete` of a test process use.
    pub struct Mem;
    impl super::Presence for Mem {
        fn contains(&self, t: &str) -> bool { with(|m| m.contains_key(t)) }
        fn contains_legacy(&self, _: &str) -> bool { false }
    }
    impl Backend for Mem {
        fn read(&self, t: &str) -> Option<String> { with(|m| m.get(t).cloned()) }
        fn write(&self, t: &str, v: &str) -> bool { with(|m| m.insert(t.into(), v.into())); true }
        fn remove(&self, t: &str) { with(|m| m.remove(t)); }
        fn read_legacy(&self, _: &str) -> Option<String> { None }
        fn remove_legacy(&self, _: &str) {}
    }
}

// (a test process uses the in-memory store instead, see `store`)
#[cfg_attr(test, allow(dead_code))]
pub(crate) struct Os;

impl Presence for Os {
    fn contains(&self, target: &str) -> bool { os::contains(target) }
    fn contains_legacy(&self, name: &str) -> bool { os::contains_legacy(name) }
}

impl Backend for Os {
    fn read(&self, target: &str) -> Option<String> { self.read_checked(target).ok().flatten() }
    fn read_checked(&self, target: &str) -> Result<Option<String>, ReadError> { os::read(target) }
    fn write(&self, target: &str, value: &str) -> bool { os::write(target, value) }
    fn remove(&self, target: &str) { os::remove(target) }
    fn read_legacy(&self, name: &str) -> Option<String> {
        self.read_legacy_checked(name).ok().flatten()
    }
    fn read_legacy_checked(&self, name: &str) -> Result<Option<String>, ReadError> {
        keyring_read("Barbican", name)
    }
    fn remove_legacy(&self, name: &str) {
        if let Ok(e) = keyring::Entry::new("Barbican", name) { let _ = e.delete_credential(); }
    }
}

fn keyring_read(service: &str, name: &str) -> Result<Option<String>, ReadError> {
    match keyring::Entry::new(service, name).and_then(|entry| entry.get_password()) {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err(ReadError),
    }
}

#[cfg(windows)]
mod os {
    use super::ReadError;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

    /// The system listing returns metadata for one target and keeps its credential blob out of mdmail.
    pub fn contains(target: &str) -> bool {
        use std::os::windows::{ffi::OsStringExt, process::CommandExt};
        use windows::Win32::System::{SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW};
        let mut dir = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        if len == 0 || len >= dir.len() { return false; }
        let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&dir[..len])).join("cmdkey.exe");
        std::process::Command::new(path)
            .arg(format!("/list:{target}")).creation_flags(CREATE_NO_WINDOW.0)
            .stdin(std::process::Stdio::null()).output().is_ok_and(|out| {
                out.status.success() && listed_generic_target(&out.stdout, target)
            })
    }

    fn listed_generic_target(stdout: &[u8], target: &str) -> bool {
        const PREFIX: &[u8] = b"LegacyGeneric:target=";
        stdout.split(|b| *b == b'\n').any(|line| {
            let line = line.trim_ascii_end();
            let Some(offset) = line.len().checked_sub(PREFIX.len() + target.len()) else { return false; };
            line[offset..offset + PREFIX.len()].eq_ignore_ascii_case(PREFIX)
                && line[offset + PREFIX.len()..].eq_ignore_ascii_case(target.as_bytes())
        })
    }

    pub fn contains_legacy(name: &str) -> bool {
        // keyring's Windows default target is user.service, the same name the old reader used.
        contains(&format!("{name}.Barbican"))
    }

    #[cfg(test)]
    #[test]
    fn metadata_listing_matches_only_the_exact_generic_target() {
        let stdout = b"    Destino: LegacyGeneric:target=mdmail/default/ai-api-key\r\n";
        assert!(listed_generic_target(stdout, "mdmail/DEFAULT/ai-api-key"));
        assert!(!listed_generic_target(stdout, "mdmail/default/ai"));
        assert!(!listed_generic_target(b"    Target: Domain:target=mdmail/default/ai-api-key\n", "mdmail/default/ai-api-key"));
        assert!(listed_generic_target(b"    Target: LegacyGeneric:target=ai-api-key.Barbican\n", "ai-api-key.Barbican"));
    }

    pub fn read(target: &str) -> Result<Option<String>, ReadError> {
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        if unsafe { CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) } == 0 {
            return if unsafe { GetLastError() } == ERROR_NOT_FOUND { Ok(None) } else { Err(ReadError) };
        }
        if p.is_null() { return Err(ReadError); }
        let out = unsafe {
            let c = &*p;
            let bytes = if c.CredentialBlob.is_null() { &[][..] } else { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) };
            String::from_utf8(bytes.to_vec()).map(Some).map_err(|_| ReadError)
        };
        unsafe { CredFree(p as *const _) };
        out
    }

    pub fn write(target: &str, value: &str) -> bool {
        let mut t = wide(target);
        // the entry's user name is its last path part (`session`, `accounts`, ...)
        let mut user = wide(target.rsplit('/').next().unwrap_or(target));
        let mut blob = value.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: t.as_mut_ptr(),
            Comment: std::ptr::null_mut(),
            LastWritten: unsafe { std::mem::zeroed() },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: user.as_mut_ptr(),
        };
        let ok = unsafe { CredWriteW(&cred, 0) } != 0;
        blob.iter_mut().for_each(|b| *b = 0);
        ok
    }

    pub fn remove(target: &str) {
        let t = wide(target);
        unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) };
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod os {
    use super::ReadError;
    use std::collections::HashMap;
    use zbus::{Connection, Proxy, OwnedObjectPath};

    fn listed(service: &str, user: &str) -> zbus::Result<bool> {
        zbus::block_on(lookup(service, user))
    }

    async fn lookup(service: &str, user: &str) -> zbus::Result<bool> {
        let conn = Connection::session().await?;
        let dest = "org.freedesktop.secrets";
        let proxy = Proxy::new(&conn, dest, "/org/freedesktop/secrets", "org.freedesktop.Secret.Service").await?;
        let mut attributes = HashMap::from([("service", service), ("username", user), ("target", "default")]);
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = proxy.call("SearchItems", &(attributes.clone(),)).await?;
        if !unlocked.is_empty() || !locked.is_empty() { return Ok(true); }
        // Older keyring entries lacked the target attribute and were stored in the default collection.
        let collection: OwnedObjectPath = proxy.call("ReadAlias", &("default",)).await?;
        if collection.as_str() == "/" { return Ok(false); }
        let collection = Proxy::new(&conn, dest, collection, "org.freedesktop.Secret.Collection").await?;
        attributes.remove("target");
        let items: Vec<OwnedObjectPath> = collection.call("SearchItems", &(attributes,)).await?;
        Ok(!items.is_empty())
    }

    pub fn contains(target: &str) -> bool { listed("mdmail", target).unwrap_or(false) }
    pub fn contains_legacy(name: &str) -> bool { listed("Barbican", name).unwrap_or(false) }

    fn entry(target: &str) -> Option<keyring::Entry> { keyring::Entry::new("mdmail", target).ok() }
    pub fn read(target: &str) -> Result<Option<String>, ReadError> { super::keyring_read("mdmail", target) }
    pub fn write(target: &str, value: &str) -> bool { entry(target).is_some_and(|e| e.set_password(value).is_ok()) }
    pub fn remove(target: &str) { if let Some(e) = entry(target) { let _ = e.delete_credential(); } }
}

#[cfg(target_os = "macos")]
mod os {
    use super::ReadError;
    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};

    fn listed(service: &str, account: &str) -> bool {
        let Ok(keychain) = SecKeychain::default_for_domain(SecPreferencesDomain::User) else { return false; };
        ItemSearchOptions::new()
            .keychains(&[keychain])
            .class(ItemClass::generic_password())
            .service(service)
            .account(account)
            .load_attributes(true)
            .limit(1)
            .search()
            .is_ok_and(|items| !items.is_empty())
    }

    pub fn contains(target: &str) -> bool { listed("mdmail", target) }
    pub fn contains_legacy(name: &str) -> bool { listed("Barbican", name) }
    pub fn read(target: &str) -> Result<Option<String>, ReadError> { super::keyring_read("mdmail", target) }
    pub fn write(target: &str, value: &str) -> bool {
        keyring::Entry::new("mdmail", target).and_then(|entry| entry.set_password(value)).is_ok()
    }
    pub fn remove(target: &str) {
        if let Ok(entry) = keyring::Entry::new("mdmail", target) { let _ = entry.delete_credential(); }
    }
}

/// An in-memory [`Backend`] for tests (never the Credential Manager): the profile's entries, the
/// 0.1.0 ones, and a switch that makes every write fail.
#[cfg(test)]
pub(crate) mod testkit {
    use super::Backend;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct Fake {
        pub new: RefCell<HashMap<String, String>>,
        pub old: RefCell<HashMap<String, String>>,
        pub fail_writes: Cell<bool>,
        pub unreadable: Cell<Option<&'static str>>,
    }

    impl super::Presence for Fake {
        fn contains(&self, t: &str) -> bool { self.new.borrow().contains_key(t) }
        fn contains_legacy(&self, n: &str) -> bool { self.old.borrow().contains_key(n) }
    }

    impl Backend for Fake {
        fn read(&self, t: &str) -> Option<String> { self.new.borrow().get(t).cloned() }
        fn read_checked(&self, t: &str) -> Result<Option<String>, super::ReadError> {
            if self.unreadable.get().is_some_and(|key| t.rsplit('/').next() == Some(key)) { return Err(super::ReadError); }
            Ok(self.read(t))
        }
        fn write(&self, t: &str, v: &str) -> bool {
            if self.fail_writes.get() { return false; }
            self.new.borrow_mut().insert(t.into(), v.into());
            true
        }
        fn remove(&self, t: &str) { self.new.borrow_mut().remove(t); }
        fn read_legacy(&self, n: &str) -> Option<String> { self.old.borrow().get(n).cloned() }
        fn remove_legacy(&self, n: &str) { self.old.borrow_mut().remove(n); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::testkit::Fake;

    #[test]
    fn entries_are_named_per_profile() {
        assert_eq!(target("default", "session"), "mdmail/default/session");
        assert_eq!(target("auto-8792", "accounts"), "mdmail/auto-8792/accounts");
        assert_ne!(target("dev", "session"), target("default", "session"));
        // the names of 0.1.0 (user `session` under service `Barbican`) are never produced
        assert!(target("default", "session").contains('/'));
    }

    #[test]
    fn presence_checks_legacy_without_migrating_and_keeps_profiles_separate() {
        let b = Fake::default();
        b.old.borrow_mut().insert("ai-api-key".into(), "legacy fixture".into());
        assert!(contains(&b, "default", "ai-api-key"));
        assert!(!contains(&b, "dev", "ai-api-key"));
        assert!(b.new.borrow().is_empty());
        assert_eq!(b.old.borrow().get("ai-api-key").map(String::as_str), Some("legacy fixture"));
        b.new.borrow_mut().insert(target("dev", "ai-api-key"), "unbound fixture".into());
        assert!(contains(&b, "dev", "ai-api-key"));
        assert_eq!(b.new.borrow().get(&target("dev", "ai-api-key")).map(String::as_str), Some("unbound fixture"));
    }

    #[test]
    fn two_profiles_never_share_a_secret() {
        let b = Fake::default();
        assert!(save(&b, "default", "session", "mine"));
        assert_eq!(load(&b, "dev", "session"), None);
        assert!(save(&b, "dev", "session", "other"));
        assert_eq!(load(&b, "default", "session").as_deref(), Some("mine"));
        assert_eq!(load(&b, "dev", "session").as_deref(), Some("other"));
        forget(&b, "dev", "session");
        assert_eq!(load(&b, "default", "session").as_deref(), Some("mine"));
    }

    #[test]
    fn default_profile_adopts_the_old_entry_without_losing_it() {
        let b = Fake::default();
        b.old.borrow_mut().insert("session".into(), "{\"kind\":\"password\"}".into());
        assert_eq!(load(&b, "default", "session").as_deref(), Some("{\"kind\":\"password\"}"));
        // copied, and the old one is gone
        assert_eq!(b.new.borrow().get("mdmail/default/session").map(String::as_str), Some("{\"kind\":\"password\"}"));
        assert!(b.old.borrow().is_empty());
        // and reads from now on come from the new entry
        assert_eq!(load(&b, "default", "session").as_deref(), Some("{\"kind\":\"password\"}"));
    }

    #[test]
    fn failed_copy_keeps_the_old_entry() {
        let b = Fake::default();
        b.fail_writes.set(true);
        b.old.borrow_mut().insert("accounts".into(), "[1]".into());
        // still readable, and still there for the next try
        assert_eq!(load(&b, "default", "accounts").as_deref(), Some("[1]"));
        assert_eq!(b.old.borrow().get("accounts").map(String::as_str), Some("[1]"));
        assert!(!save(&b, "default", "accounts", "[2]"));
        assert_eq!(b.old.borrow().get("accounts").map(String::as_str), Some("[1]"));
    }

    #[test]
    fn other_profiles_never_read_the_old_entries() {
        let b = Fake::default();
        b.old.borrow_mut().insert("session".into(), "mine".into());
        assert_eq!(load(&b, "dev", "session"), None);
        assert_eq!(load(&b, "auto-8792", "session"), None);
        // and a sign-out in another profile leaves them alone
        forget(&b, "dev", "session");
        assert!(b.old.borrow().contains_key("session"));
    }

    #[test]
    fn newer_entry_wins_over_the_old_one() {
        let b = Fake::default();
        b.old.borrow_mut().insert("session".into(), "old".into());
        assert!(save(&b, "default", "session", "new"));
        // saving drops the stale copy
        assert!(b.old.borrow().is_empty());
        assert_eq!(load(&b, "default", "session").as_deref(), Some("new"));
    }

    #[test]
    fn sign_out_of_the_default_profile_removes_both() {
        let b = Fake::default();
        b.old.borrow_mut().insert("session".into(), "old".into());
        assert!(save(&b, "default", "accounts", "[]"));
        b.old.borrow_mut().insert("accounts".into(), "stale".into());
        forget(&b, "default", "session");
        forget(&b, "default", "accounts");
        assert_eq!(load(&b, "default", "session"), None);
        assert_eq!(load(&b, "default", "accounts"), None);
        assert!(b.old.borrow().is_empty());
    }

    /// The real store, under a throwaway profile (never the user's entries).
    #[cfg(windows)]
    #[test]
    #[ignore = "uses the real Windows Credential Manager"]
    fn real_store_round_trip() {
        let p = format!("test-{}", std::process::id());
        let (t, v) = (target(&p, "unit"), "a\u{e9}\u{4e2d} secret");
        assert_eq!(os::read(&t), Ok(None));
        assert!(os::write(&t, v));
        assert_eq!(os::read(&t).unwrap().as_deref(), Some(v));
        assert!(os::write(&t, "second"));
        assert_eq!(os::read(&t).unwrap().as_deref(), Some("second"));
        os::remove(&t);
        assert_eq!(os::read(&t), Ok(None));
    }
}
