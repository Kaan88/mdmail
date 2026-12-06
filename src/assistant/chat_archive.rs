//! Read-only transcripts of completed assistant turns, scoped to a login.
use serde_json::{json, Value};
use std::io;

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
