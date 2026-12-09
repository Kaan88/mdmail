//! Profile-local cache size/age limits. Path names contain no sender or login text.
use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FILES: usize = 2048;

pub(super) fn account_scope(owner: &str) -> String {
    crate::hex_lower(Sha256::digest(owner.as_bytes()))
}

fn hex_name(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn path(root: &Path, scope: &str, key: &str) -> PathBuf {
    let kind = key.split_once(':').map_or("", |(kind, _)| kind);
    let hash = crate::hex_lower(Sha256::digest(format!("sender-v2:{key}").as_bytes()));
    root.join(scope).join(format!("{kind}-{hash}"))
}

#[derive(Default)]
struct Index {
    files: HashMap<PathBuf, (u64, SystemTime)>,
    bytes: u64,
}

impl Index {
    fn add(&mut self, path: PathBuf, size: u64, time: SystemTime) {
        self.bytes += size;
        if let Some((old, _)) = self.files.insert(path, (size, time)) { self.bytes -= old; }
    }

    fn trim(&mut self, cap: u64, files: usize) {
        let mut ordered: Vec<_> = self.files.iter().map(|(p, (_, t))| (p.clone(), *t)).collect();
        ordered.sort_by_key(|(_, at)| *at);
        for (path, _) in ordered {
            if self.bytes <= cap && self.files.len() <= files { break; }
            if crate::signout::remove_any(&path).is_ok() {
                if let Some((size, _)) = self.files.remove(&path) { self.bytes -= size; }
            }
        }
    }
}

static INDEX: Mutex<Option<Index>> = Mutex::new(None);
fn index() -> std::sync::MutexGuard<'static, Option<Index>> { INDEX.lock().unwrap_or_else(|e| e.into_inner()) }

fn scan(root: &Path, now: SystemTime) -> Index {
    let mut index = Index::default();
    if !std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) { return index; }
    for dir in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = dir.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(kind) = dir.file_type() else { continue };
        // Remove the previous flat caches: they contained raw contact photos and
        // could contain a DNS-only logo. Do not adopt them.
        if kind.is_file() && (hex_name(name, 32) || hex_name(name, 64)) {
            let _ = std::fs::remove_file(dir.path());
        }
        if !kind.is_dir() || !hex_name(name, 64) { continue; }
        for entry in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some((kind, hash)) = name.split_once('-') else { continue };
            if !matches!(kind, "contact" | "grav" | "fav" | "bimi") { continue; }
            let Ok(stat) = entry.metadata() else { continue };
            if !stat.is_file() || !entry.file_type().is_ok_and(|t| t.is_file()) { continue; }
            let path = entry.path();
            if hash.ends_with(".tmp") {
                let _ = std::fs::remove_file(path);
                continue;
            }
            if !hex_name(hash, 64) { continue; }
            let at = stat.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let age = now.duration_since(at).unwrap_or(Duration::MAX);
            let expired = if stat.len() == 0 { age >= NEGATIVE_TTL } else if kind == "bimi" {
                age >= BIMI_TTL || !has_live_mark(&path, age, now)
            } else { age >= POSITIVE_TTL };
            if !expired || crate::signout::remove_any(&path).is_err() { index.add(path, stat.len(), at); }
        }
    }
    index.trim(MAX_TOTAL_BYTES, MAX_FILES);
    index
}

fn has_live_mark(path: &Path, age: Duration, now: SystemTime) -> bool {
    let meta = || {
        let file = std::fs::File::open(path).ok()?;
        let mut line = Vec::new();
        BufReader::new(file).take(4096).read_until(b'\n', &mut line).ok()?;
        parse_meta(&line)
    };
    meta().is_some_and(|m| m.expires.is_some() && !ttl("bimi:", &m, age, now).is_zero())
}

pub(super) fn sweep(config: &Path) {
    index().get_or_insert_with(|| scan(&config.join("avatars"), SystemTime::now()));
}

pub(super) fn clear(config: &Path) -> crate::cachedata::Report {
    let mut index = index();
    let report = crate::cachedata::clear_in(config);
    *index = None;
    report
}

/// The sign-out worker invalidated jobs first. Wait for any pre-invalidation
/// write to finish before the sign-out wipe (and its retry list) sees the files.
pub(super) fn sign_out_barrier() {
    *index() = None;
}

pub(super) fn store(root: &Path, path: &Path, generation: u64, entry: Option<(&Meta, &[u8])>) {
    let mut index = index();
    if generation != GEN.load(Ordering::SeqCst) { return; }
    let idx = index.get_or_insert_with(|| scan(root, SystemTime::now()));
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() { return; }
    if [root, dir].into_iter().any(|p| !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())) { return; }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut write = || -> Option<()> {
        let mut file = std::fs::File::create(&tmp).ok()?;
        if let Some((meta, bytes)) = entry {
            let header = serde_json::to_vec(&json!({"tip": meta.brand_tip, "expires": meta.expires})).ok()?;
            if header.len() >= 4096 { return None; }
            file.write_all(&header).ok()?;
            file.write_all(b"\n").ok()?;
            file.write_all(bytes).ok()?;
        }
        let size = file.metadata().ok()?.len();
        drop(file);
        // A refresh/switch can happen during a slow write.
        if generation != GEN.load(Ordering::SeqCst) { return None; }
        std::fs::rename(&tmp, path).ok()?;
        idx.add(path.to_owned(), size, SystemTime::now());
        if idx.bytes > MAX_TOTAL_BYTES || idx.files.len() > MAX_FILES { idx.trim(MAX_TOTAL_BYTES, MAX_FILES); }
        Some(())
    };
    if write().is_none() { let _ = std::fs::remove_file(tmp); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_drops_legacy_expired_and_oldest_over_budget() {
        let root = std::env::temp_dir().join(format!("mdmail-avatar-sweep-{}", std::process::id()));
        let a = account_scope("a");
        let b = account_scope("b");
        for scope in [&a, &b] { std::fs::create_dir_all(root.join(scope)).unwrap(); }
        let legacy = root.join("a".repeat(64));
        let expired = path(&root, &a, "fav:old");
        let active = path(&root, &a, "contact:new");
        let other = path(&root, &b, "grav:new");
        std::fs::write(&legacy, b"old raw photo").unwrap();
        std::fs::write(&expired, []).unwrap();
        let now = SystemTime::now() + NEGATIVE_TTL + Duration::from_secs(1);
        std::fs::write(&active, b"64 px PNG").unwrap();
        std::fs::write(&other, b"picture").unwrap();
        let mut idx = scan(&root, now);
        assert!(!legacy.exists() && !expired.exists());
        assert!(active.exists() && other.exists());
        idx.add(active.clone(), 9, now - Duration::from_secs(1));
        idx.add(other.clone(), 7, now);
        idx.trim(7, 1);
        assert!(!active.exists() && other.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
