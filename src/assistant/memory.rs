//! Account-local assistant notes, with optional device sync.
use serde_json::{json, Map, Value};
use std::{fs, io, path::PathBuf};

const FILE: &str = "ai-memory.json";
const MAX_NOTES: usize = 32;
pub(crate) const MAX_NOTE: usize = 300;


pub(crate) struct Store(PathBuf);

impl Store {
    pub(crate) fn profile() -> Self { Self(crate::account_data_dir()) }

    #[cfg(test)]
    pub(crate) fn fixture(path: &std::path::Path) -> Self { Self(path.into()) }

    fn read(&self) -> io::Result<Map<String, Value>> {
        match fs::read(self.0.join(FILE)) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn notes(&self, account: &str) -> io::Result<Vec<String>> {
        let _lock = crate::device_sync::lock_files();
        account_notes(&self.read()?, account)
    }

    pub(crate) fn add(&self, account: &str, note: &str) -> io::Result<()> {
        if note.trim().is_empty() || note.chars().count() > MAX_NOTE {
            return Err(io::Error::other("Use between 1 and 300 characters for a note."));
        }
        let _lock = crate::device_sync::lock_files();
        let mut all = self.read()?;
        let mut notes = account_notes(&all, account)?;
        if notes.iter().any(|n| n == note) { return Ok(()); }
        if notes.len() >= MAX_NOTES {
            return Err(io::Error::other("This account has 32 notes. Delete a note in Settings first."));
        }
        notes.push(note.into());
        all.insert(account.to_owned(), json!(notes));
        fs::create_dir_all(&self.0)?;
        crate::settings::write_file(&self.0.join(FILE), &all)?;
        crate::device_sync::changed();
        Ok(())
    }

    pub(crate) fn delete(&self, account: &str, note: &str) -> io::Result<()> {
        let _lock = crate::device_sync::lock_files();
        let mut all = self.read()?;
        let mut notes = account_notes(&all, account)?;
        let len = notes.len();
        notes.retain(|text| text != note);
        if len == notes.len() { return Ok(()); }
        if notes.is_empty() { all.remove(account); } else { all.insert(account.into(), json!(notes)); }
        crate::settings::write_file(&self.0.join(FILE), &all)?;
        crate::device_sync::changed();
        Ok(())
    }


    pub(crate) fn forget_account(&self, account: &str) -> io::Result<()> {
        let _lock = crate::device_sync::lock_files();
        let mut all = self.read()?;
        if all.remove(account).is_some() { crate::settings::write_file(&self.0.join(FILE), &all)?; }
        Ok(())
    }

}

fn account_notes(all: &Map<String, Value>, account: &str) -> io::Result<Vec<String>> {
    match all.get(account) {
        Some(notes) => Ok(serde_json::from_value(notes.clone())?),
        None => Ok(vec![]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_persist_and_delete_only_from_the_current_account() {
        let dir = super::super::claude::TestScratch::new();
        let store = Store(dir.path().into());
        let alice = crate::login_store::new_id();
        let bob = crate::login_store::new_id();
        store.add(&alice, "Tea").unwrap();
        store.add(&bob, "Coffee").unwrap();
        store.add(&alice, "Tea").unwrap();
        assert_eq!(Store(dir.path().into()).notes(&alice).unwrap(), ["Tea"]);
        store.delete(&alice, "Tea").unwrap();
        assert!(store.notes(&alice).unwrap().is_empty());
        assert_eq!(store.notes(&bob).unwrap(), ["Coffee"]);
    }

}
