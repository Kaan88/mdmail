//! Profile-local cache size/age limits. Path names contain no sender or login text.
use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FILES: usize = 2048;
const SOURCES_FILE: &str = "sources.json";
const MAX_SOURCES_BYTES: u64 = 512 * 1024;

pub(super) fn account_scope(owner: &str) -> String {
    crate::hex_lower(Sha256::digest(owner.as_bytes()))
}

pub(super) fn hex_name(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn path(root: &Path, scope: &str, key: &str) -> PathBuf {
    let kind = key.split_once(':').map_or("", |(kind, _)| kind);
    let hash = crate::hex_lower(Sha256::digest(format!("sender-v2:{key}").as_bytes()));
    root.join(scope).join(format!("{kind}-{hash}"))
}

pub(super) fn sources_path(root: &Path, scope: &str) -> PathBuf {
    root.join(scope).join(SOURCES_FILE)
}

pub(super) fn valid_source(s: &str) -> bool {
    matches!(s, "bimi" | "grav" | "fav")
        || s.strip_prefix("contact:").is_some_and(|h| hex_name(h, 64))
}

fn unix_secs(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn trim_sources(entries: &mut HashMap<String, (String, i64)>, now: SystemTime) {
    let now_s = unix_secs(now);
    let idle = IDLE_TTL.as_secs() as i64;
    entries.retain(|k, (src, ts)| {
        hex_name(k, 64) && valid_source(src) && *ts >= 0 && now_s.saturating_sub(*ts) < idle
    });
    if entries.len() > MAX_FILES {
        let mut by_age: Vec<_> = entries.iter().map(|(k, (_, ts))| (k.clone(), *ts)).collect();
        by_age.sort_by_key(|(_, ts)| *ts);
        let drop_n = entries.len() - MAX_FILES;
        for (k, _) in by_age.into_iter().take(drop_n) { entries.remove(&k); }
    }
}

pub(super) fn load_sources(root: &Path, scope: &str, now: SystemTime) -> HashMap<String, (String, i64)> {
    if scope.is_empty() { return HashMap::new(); }
    read_sources_file(&sources_path(root, scope), now).map_or_else(HashMap::new, |(m, _)| m)
}

fn read_sources_file(path: &Path, now: SystemTime) -> Option<(HashMap<String, (String, i64)>, bool)> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_SOURCES_BYTES { return None; }
    let mut data = Vec::new();
    file.take(MAX_SOURCES_BYTES + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX_SOURCES_BYTES { return None; }
    let raw: Value = serde_json::from_slice(&data).ok()?;
    let obj = raw.as_object()?;
    let mut out = HashMap::with_capacity(obj.len().min(MAX_FILES));
    for (k, v) in obj {
        let Some(arr) = v.as_array() else { continue };
        let (Some(src), Some(ts)) = (arr.first().and_then(Value::as_str), arr.get(1).and_then(Value::as_i64)) else { continue };
        out.insert(k.clone(), (src.to_owned(), ts));
    }
    trim_sources(&mut out, now);
    let changed = out.len() != obj.len();
    Some((out, changed))
}

fn write_sources_atomic(path: &Path, entries: &HashMap<String, (String, i64)>, generation: Option<u64>) -> Option<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let write = || -> Option<()> {
        let mut obj = serde_json::Map::with_capacity(entries.len());
        for (k, (src, ts)) in entries {
            obj.insert(k.clone(), json!([src, ts]));
        }
        let data = serde_json::to_vec(&Value::Object(obj)).ok()?;
        if data.len() as u64 > MAX_SOURCES_BYTES { return None; }
        let mut file = std::fs::File::create(&tmp).ok()?;
        file.write_all(&data).ok()?;
        drop(file);
        if generation.is_some_and(|g| g != GEN.load(Ordering::SeqCst)) { return None; }
        std::fs::rename(&tmp, path).ok()?;
        Some(())
    };
    let ok = write();
    if ok.is_none() { let _ = std::fs::remove_file(tmp); }
    ok
}

pub(super) fn save_sources(
    root: &Path, scope: &str, generation: u64, entries: &HashMap<String, (String, i64)>, now: SystemTime,
) {
    if scope.is_empty() { return; }
    let _index = index();
    if generation != GEN.load(Ordering::SeqCst) { return; }
    let path = sources_path(root, scope);
    let Some(dir) = path.parent() else { return };
    let mut clean = entries.clone();
    trim_sources(&mut clean, now);
    if clean.is_empty() {
        let _ = crate::signout::remove_any(&path);
        return;
    }
    if std::fs::create_dir_all(dir).is_err() { return; }
    if [root, dir].into_iter().any(|p| !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())) { return; }
    let _ = write_sources_atomic(&path, &clean, Some(generation));
}

fn prune_sources_file(path: &Path, now: SystemTime) {
    let Some((entries, changed)) = read_sources_file(path, now) else {
        let _ = crate::signout::remove_any(path);
        return;
    };
    if entries.is_empty() {
        let _ = crate::signout::remove_any(path);
    } else if changed {
        let _ = write_sources_atomic(path, &entries, None);
    }
}

pub(super) fn touch(path: &Path, now: SystemTime) {
    let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) else { return };
    if file.set_modified(now).is_ok() {
        if let Ok(mut guard) = INDEX.try_lock() {
            if let Some(idx) = guard.as_mut() {
                if let Some((_, at)) = idx.files.get_mut(path) { *at = now; }
            }
        }
    }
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
            if name == SOURCES_FILE {
                if entry.file_type().is_ok_and(|t| t.is_file()) { prune_sources_file(&entry.path(), now); }
                continue;
            }
            if name.starts_with("sources.") && name.ends_with(".tmp") {
                let _ = std::fs::remove_file(entry.path());
                continue;
            }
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
            // Positive pictures stay past POSITIVE_TTL/BIMI_TTL so they keep showing while
            // renewing; unused files go after IDLE_TTL, and BIMI never outlives its certificate.
            let expired = if stat.len() == 0 { age >= NEGATIVE_TTL } else if kind == "bimi" {
                age >= IDLE_TTL || !has_live_cert(&path, now)
            } else { age >= IDLE_TTL };
            if !expired || crate::signout::remove_any(&path).is_err() { index.add(path, stat.len(), at); }
        }
    }
    index.trim(MAX_TOTAL_BYTES, MAX_FILES);
    index
}

fn has_live_cert(path: &Path, now: SystemTime) -> bool {
    let meta = || {
        let file = std::fs::File::open(path).ok()?;
        let mut line = Vec::new();
        BufReader::new(file).take(4096).read_until(b'\n', &mut line).ok()?;
        parse_meta(&line)
    };
    meta().is_some_and(|m| cert_left("bimi:", &m, now).is_some())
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
            let fetched = meta.fetched.unwrap_or_else(|| unix_secs(SystemTime::now()));
            let header = serde_json::to_vec(&json!({"tip": meta.brand_tip, "expires": meta.expires, "fetched": fetched})).ok()?;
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
        let _ = std::fs::remove_dir_all(&root);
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

    #[test]
    fn sweep_evicts_by_last_use_and_size_and_drops_expired_bimi_certs() {
        let root = std::env::temp_dir().join(format!("mdmail-avatar-last-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let scope = account_scope("usage");
        std::fs::create_dir_all(root.join(&scope)).unwrap();
        let now = SystemTime::now();
        let write_at = |key: &str, header: Value, body: &[u8], mtime: SystemTime| {
            let p = path(&root, &scope, key);
            let mut raw = serde_json::to_vec(&header).unwrap();
            raw.push(b'\n');
            raw.extend_from_slice(body);
            std::fs::write(&p, raw).unwrap();
            std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_modified(mtime).unwrap();
            p
        };
        let day = Duration::from_secs(24 * 3600);
        // Past 14-day freshness but used 5 days ago: kept so it can show while renewing.
        let stale_used = write_at("fav:used.test", json!({"fetched": unix_secs(now - 20 * day)}), b"1234567890", now - 5 * day);
        // Unused for 60 days: swept.
        let idle = write_at("fav:idle.test", json!({"fetched": unix_secs(now - 61 * day)}), b"1234567890", now - IDLE_TTL);
        // BIMI past 1-day TTL with a valid cert: kept; BIMI past its cert end: swept.
        let bimi_live = write_at("bimi:live.test", json!({"tip": "Live", "expires": unix_secs(now + 10 * day), "fetched": unix_secs(now - 3 * day)}), b"<svg/>", now - 3 * day);
        let bimi_dead = write_at("bimi:dead.test", json!({"tip": "Dead", "expires": unix_secs(now - Duration::from_secs(1)), "fetched": unix_secs(now - day)}), b"<svg/>", now - Duration::from_secs(60));
        // An older-fetched picture that was touched more recently survives size trimming ahead of a newer-fetched one.
        let touched = write_at("grav:touched", json!({"fetched": unix_secs(now - 30 * day)}), &[b'a'; 40], now - 10 * day);
        touch(&touched, now - Duration::from_secs(10));
        let older_use = write_at("grav:older-use", json!({"fetched": unix_secs(now - 2 * day)}), &[b'b'; 40], now - 2 * day);

        // Sources record drops entries unused for 60 days while keeping active ones.
        let mut src = HashMap::new();
        let active_h = "1".repeat(64);
        let idle_h = "2".repeat(64);
        src.insert(active_h.clone(), ("fav".into(), unix_secs(now - 5 * day)));
        src.insert(idle_h.clone(), ("grav".into(), unix_secs(now - IDLE_TTL)));
        write_sources_atomic(&sources_path(&root, &scope), &src, None).unwrap();

        let mut idx = scan(&root, now);
        assert!(stale_used.exists(), "expired but recently used picture stays");
        assert!(!idle.exists(), "60-day unused picture is swept");
        assert!(bimi_live.exists(), "stale BIMI with live cert stays");
        assert!(!bimi_dead.exists(), "BIMI past cert end is swept");
        assert!(touched.exists() && older_use.exists());
        let kept_sources = load_sources(&root, &scope, now);
        assert!(kept_sources.contains_key(&active_h) && !kept_sources.contains_key(&idle_h));

        // Trim by size: the most recently touched file survives, least recently used goes first.
        let touched_len = touched.metadata().unwrap().len();
        idx.trim(touched_len, MAX_FILES);
        assert!(touched.exists(), "most recently used file survives size trim");
        assert!(!older_use.exists() && !stale_used.exists() && !bimi_live.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
