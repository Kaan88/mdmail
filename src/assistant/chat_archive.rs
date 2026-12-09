//! Read-only transcripts of completed assistant turns, scoped to a login.
use serde_json::{json, Value};
use std::io;

/// Chat history kept per file. Device sync carries the whole file inside one 4 MiB document,
/// so older conversations are dropped once the file passes this size (F20).
pub(crate) const MAX_BYTES: usize = 1024 * 1024;

/// Drop the oldest conversations until the records fit in [`MAX_BYTES`]. Returns how many went.
pub(crate) fn cap(records: &mut Vec<Value>) -> usize {
    let size = |r: &Value| serde_json::to_vec(r).map_or(0, |b| b.len() + 1);
    let mut total: usize = 2 + records.iter().map(size).sum::<usize>();
    if total <= MAX_BYTES {
        return 0;
    }
    records.sort_by_key(|record| record["updated"].as_i64().unwrap_or_default());
    let mut dropped = 0;
    while total > MAX_BYTES && !records.is_empty() {
        total -= size(&records.remove(0));
        dropped += 1;
    }
    dropped
}

fn path(login: &str) -> io::Result<std::path::PathBuf> {
    crate::login_data_dir(login)
        .map(|dir| dir.join("chat.json"))
        .ok_or_else(|| io::Error::other("No chat history for this login."))
}

fn read(path: &std::path::Path) -> io::Result<Vec<Value>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub(crate) fn list(login: &str) -> io::Result<Vec<Value>> {
    let _guard = crate::device_sync::lock_files();
    let mut records = read(&path(login)?)?;
    records.sort_by_key(|record| std::cmp::Reverse(record["updated"].as_i64().unwrap_or_default()));
    Ok(records)
}

pub(crate) fn save(
    login: &str,
    id: &str,
    messages: Vec<Value>,
    current: impl FnOnce() -> bool,
) -> io::Result<()> {
    let _guard = crate::device_sync::lock_files();
    if messages.is_empty() || !current() {
        return Ok(());
    }
    let path = path(login)?;
    let mut records = read(&path)?;
    records.retain(|record| record["id"] != id);
    records.push(
        json!({ "id": id, "updated": chrono::Utc::now().timestamp_millis(), "messages": messages }),
    );
    cap(&mut records);
    crate::settings::write_text(&path, &serde_json::to_string(&records)?)?;
    crate::device_sync::changed();
    Ok(())
}

pub(crate) fn remove(login: &str, id: &str) -> io::Result<()> {
    let _guard = crate::device_sync::lock_files();
    let path = path(login)?;
    let mut records = read(&path)?;
    records.retain(|record| record["id"] != id);
    crate::settings::write_text(&path, &serde_json::to_string(&records)?)?;
    crate::device_sync::changed();
    Ok(())
}

#[test]
fn cap_drops_the_oldest_conversations_first() {
    let big = "x".repeat(MAX_BYTES / 3);
    let mut records: Vec<Value> = (0..5)
        .map(|i| json!({"id": format!("c{i}"), "updated": i, "messages": [big]}))
        .collect();
    let dropped = cap(&mut records);
    assert!(dropped >= 3);
    assert!(serde_json::to_vec(&records).unwrap().len() <= MAX_BYTES);
    assert_eq!(records.last().unwrap()["id"], "c4");
    let mut small = vec![json!({"id": "a", "updated": 1, "messages": []})];
    assert_eq!(cap(&mut small), 0);
}
