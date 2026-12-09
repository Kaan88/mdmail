//! Saved searches (Bulwark 1.22.2: `SavedSearch` in lib/jmap/search-utils.ts, kept per account
//! in the settings store). A saved search is a name and the search text it replays: the filter
//! panel only writes terms into the search text (`from:`, `after:`, `in:`...), so the text holds
//! all the criteria. Kept per sign-in in `saved-searches.json` and replicated by device sync
//! (the "mail" section, one record per id, like the favourite files).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const FILE: &str = "saved-searches.json";
/// Bulwark has no limit; this keeps the file and the dropdown sane.
pub const MAX: usize = 50;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub id: String,
    pub name: String,
    pub query: String,
}

fn path(login: &str) -> Option<PathBuf> { Some(crate::login_data_dir(login)?.join(FILE)) }

/// Settings can come from another device or an edited file (Bulwark `sanitizeSavedSearches`):
/// entries without an id, a name or any criteria go, and so do repeated ids.
pub fn sanitize(list: Vec<Saved>) -> Vec<Saved> {
    let mut seen = std::collections::HashSet::new();
    list.into_iter()
        .filter_map(|s| {
            let (name, query) = (s.name.trim().to_string(), s.query.trim().to_string());
            if s.id.is_empty() || name.is_empty() || query.is_empty() || !seen.insert(s.id.clone()) { return None; }
            Some(Saved { id: s.id, name, query })
        })
        .collect()
}

pub fn load(login: &str) -> Vec<Saved> {
    let raw = path(login).and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(&s).ok())
        .unwrap_or_default();
    // one bad entry does not take the others with it
    sanitize(raw.into_iter().filter_map(|v| serde_json::from_value::<Saved>(v).ok()).collect())
}

fn save(login: &str, v: &[Saved]) -> Result<(), String> {
    let p = path(login).ok_or("There is no profile folder for this account.")?;
    crate::settings::write_text(&p, &serde_json::to_string(v).unwrap_or_default()).map_err(|e| format!("Could not save: {e}"))?;
    crate::device_sync::changed();
    Ok(())
}

fn new_id(list: &[Saved]) -> String {
    let base = chrono::Utc::now().timestamp_millis();
    (0..).map(|n| format!("s{:x}", base + n)).find(|id| !list.iter().any(|s| &s.id == id)).unwrap_or_default()
}

fn check(name: &str, query: &str) -> Result<(String, String), &'static str> {
    let (name, query) = (name.trim(), query.trim());
    if query.is_empty() { return Err("There is nothing to save: type a search or set a filter."); }
    if name.is_empty() { return Err("Give the search a name."); }
    Ok((name.to_string(), query.to_string()))
}

/// The list with a new saved search at the end; `Err` when the name or the search is empty or
/// the list is full.
pub fn with_added(list: &[Saved], name: &str, query: &str) -> Result<Vec<Saved>, &'static str> {
    let (name, query) = check(name, query)?;
    if list.len() >= MAX { return Err("There are too many saved searches. Delete one first."); }
    let mut v = list.to_vec();
    v.push(Saved { id: new_id(list), name, query });
    Ok(v)
}

/// The list with `id` renamed and its search text replaced (Bulwark "Update saved search").
pub fn with_updated(list: &[Saved], id: &str, name: &str, query: &str) -> Result<Vec<Saved>, &'static str> {
    let (name, query) = check(name, query)?;
    if !list.iter().any(|s| s.id == id) { return Err("That saved search is gone."); }
    Ok(list.iter().map(|s| if s.id == id { Saved { id: s.id.clone(), name: name.clone(), query: query.clone() } } else { s.clone() }).collect())
}

/// The saved searches the dropdown lists for the box text: all of them when it is empty, else
/// those whose name or search contains it (case-insensitive).
pub fn matching(list: &[Saved], text: &str) -> Vec<Saved> {
    let q = text.trim().to_lowercase();
    list.iter().filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q) || s.query.to_lowercase().contains(&q)).cloned().collect()
}

pub fn with_removed(list: &[Saved], id: &str) -> Vec<Saved> { list.iter().filter(|s| s.id != id).cloned().collect() }

pub fn add(login: &str, name: &str, query: &str) -> Result<(), String> {
    let _guard = crate::device_sync::lock_files();
    let next = with_added(&load(login), name, query)?;
    save(login, &next)
}

pub fn update(login: &str, id: &str, name: &str, query: &str) -> Result<(), String> {
    let _guard = crate::device_sync::lock_files();
    let next = with_updated(&load(login), id, name, query)?;
    save(login, &next)
}

/// `Ok(true)` when the saved search was there and is gone.
pub fn remove(login: &str, id: &str) -> Result<bool, String> {
    let _guard = crate::device_sync::lock_files();
    let cur = load(login);
    let next = with_removed(&cur, id);
    if next.len() == cur.len() { return Ok(false); }
    save(login, &next).map(|()| true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_update_remove() {
        let v = with_added(&[], "  Invoices ", " from:ann invoice ").unwrap();
        assert_eq!((v[0].name.as_str(), v[0].query.as_str()), ("Invoices", "from:ann invoice"));
        let v = with_added(&v, "Unread", "is:unread").unwrap();
        assert_eq!(v.len(), 2);
        assert_ne!(v[0].id, v[1].id);
        let id = v[0].id.clone();
        let u = with_updated(&v, &id, "Bills", "from:bob").unwrap();
        assert_eq!((u[0].name.as_str(), u[0].query.as_str(), u[0].id.as_str()), ("Bills", "from:bob", id.as_str()));
        assert_eq!(u[1], v[1]);
        assert_eq!(with_removed(&u, &id), vec![v[1].clone()]);
        assert!(with_updated(&v, "nope", "x", "y").is_err());
    }

    #[test]
    fn the_dropdown_lists_all_when_empty_else_matches() {
        let v = with_added(&with_added(&[], "Invoices", "from:ann").unwrap(), "Unread", "is:unread").unwrap();
        assert_eq!(matching(&v, "  ").len(), 2);
        assert_eq!(matching(&v, "INV")[0].name, "Invoices");
        assert_eq!(matching(&v, "is:un")[0].name, "Unread");
        assert!(matching(&v, "zzz").is_empty());
    }

    #[test]
    fn refuses_empty_name_search_and_a_full_list() {
        assert!(with_added(&[], "  ", "is:unread").is_err());
        assert!(with_added(&[], "Name", "   ").is_err());
        let mut v = Vec::new();
        for i in 0..MAX { v = with_added(&v, &format!("s{i}"), "is:unread").unwrap(); }
        assert!(with_added(&v, "one more", "is:unread").is_err());
    }

    #[test]
    fn sanitize_keeps_a_long_list_and_a_bad_entry_does_not_empty_it() {
        let s = |i: usize| Saved { id: format!("{i}"), name: "n".into(), query: "q".into() };
        assert_eq!(sanitize((0..MAX + 5).map(s).collect()).len(), MAX + 5);
        let raw: Vec<serde_json::Value> = serde_json::from_str(r#"[{"id":"1","name":"a","query":"x"},{"id":5},{"id":"2","name":"b","query":"y"}]"#).unwrap();
        let v = sanitize(raw.into_iter().filter_map(|v| serde_json::from_value::<Saved>(v).ok()).collect());
        assert_eq!(v.len(), 2);
    }

    #[test]
    fn sanitize_drops_bad_entries_and_repeated_ids() {
        let s = |id: &str, n: &str, q: &str| Saved { id: id.into(), name: n.into(), query: q.into() };
        let v = sanitize(vec![s("1", " A ", "x"), s("1", "dup", "y"), s("", "no id", "x"), s("2", " ", "x"), s("3", "n", " "), s("4", "B", "is:unread")]);
        assert_eq!(v, vec![s("1", "A", "x"), s("4", "B", "is:unread")]);
    }
}
