//! Where a message was before it went to Trash, so Restore can put it back there (Bulwark 1.22.2
//! `lib/trash-origin.ts`). JMAP does not keep that, so this device notes it when mdmail moves
//! mail to Trash. A message deleted elsewhere, or one whose folder is gone, goes back to the
//! Inbox.
use serde_json::{Map, Value};

/// Bulwark keeps the newest 2000.
const KEPT: usize = 2000;

fn path() -> std::path::PathBuf {
    // tests run on many threads at once: each has a file of its own
    #[cfg(test)]
    { return crate::account_data_dir().join(format!("trash-origin-{:?}.json", std::thread::current().id()).replace(['(', ')'], "")); }
    #[cfg(not(test))]
    crate::account_data_dir().join("trash-origin.json")
}

fn read() -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path()) else { return vec![] };
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text) else { return vec![] };
    list.iter().filter_map(|e| Some((e[0].as_str()?.to_string(), e[1].as_str()?.to_string()))).collect()
}

fn write(list: &[(String, String)]) {
    let v = Value::Array(list.iter().map(|(id, folder)| serde_json::json!([id, folder])).collect());
    // storage refused: Restore goes to the Inbox
    let _ = crate::settings::write_text(&path(), &v.to_string());
}

/// An entry's key: message ids repeat across accounts, so each is noted under its login and
/// account (`scope`, see [`scope`]).
fn key(scope: &str, id: &str) -> String { format!("{scope}\u{1f}{id}") }

/// The scope of a login's account: Restore in one account never reads another's notes.
pub fn scope(login: &str, account: &str) -> String { format!("{login}\u{1f}{account}") }

/// The folder each message is in as it goes to Trash: the first of its folders that is neither
/// Trash nor Spam (`roles`: folder id to role). Messages with no such folder are not noted.
pub fn remember(scope: &str, messages: &[(String, Map<String, Value>)], roles: &dyn Fn(&str) -> String) {
    let mut fresh: Vec<(String, String)> = Vec::new();
    for (id, folders) in messages {
        // the Inbox when it is one of them, else the first by id (the same answer every time)
        let mut kept: Vec<&String> = folders.iter().filter(|(_, on)| **on == Value::Bool(true)).map(|(f, _)| f)
            .filter(|f| !matches!(roles(f).as_str(), "trash" | "junk")).collect();
        kept.sort_by_key(|f| (roles(f) != "inbox", f.as_str()));
        let Some(from) = kept.first().copied() else { continue };
        fresh.push((key(scope, id), from.clone()));
    }
    if fresh.is_empty() { return; }
    // newest last, so the oldest go first when the list is full
    let keys: std::collections::HashSet<&str> = fresh.iter().map(|(k, _)| k.as_str()).collect();
    let mut list: Vec<(String, String)> = read().into_iter().filter(|(k, _)| !keys.contains(k.as_str())).collect();
    let mut seen = std::collections::HashSet::new();
    let fresh: Vec<_> = fresh.into_iter().rev().filter(|(k, _)| seen.insert(k.clone())).collect::<Vec<_>>().into_iter().rev().collect();
    list.extend(fresh);
    if list.len() > KEPT { list.drain(..list.len() - KEPT); }
    write(&list);
}

/// The folders this device saw `ids` leave for Trash in `scope`, read once.
fn origins(scope: &str, ids: &[String]) -> Vec<Option<String>> {
    let list = read();
    ids.iter().map(|id| { let k = key(scope, id); list.iter().rev().find(|(i, _)| *i == k).map(|(_, f)| f.clone()) }).collect()
}

/// The folder this device saw `id` leave for Trash in `scope`, if any.
pub fn origin(scope: &str, id: &str) -> Option<String> { origins(scope, &[id.to_string()]).pop().flatten() }

/// Where Restore puts `id`: the folder it came from while that still exists in this account, is
/// not Trash and takes mail (`usable`), else `inbox`.
pub fn target(scope: &str, id: &str, usable: &dyn Fn(&str) -> bool, inbox: Option<String>) -> Option<String> {
    origin(scope, id).filter(|f| usable(f)).or(inbox)
}

/// One place for several messages: where they all came from, or the Inbox when they differ.
pub fn target_for_all(scope: &str, ids: &[String], usable: &dyn Fn(&str) -> bool, inbox: Option<String>) -> Option<String> {
    let mut targets = origins(scope, ids).into_iter().map(|o| o.filter(|f| usable(f)).or(inbox.clone()));
    let first = targets.next()??;
    if targets.all(|t| t.as_deref() == Some(first.as_str())) { Some(first) } else { inbox }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn boxes(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }

    #[test]
    fn restore_goes_back_where_the_message_came_from_or_to_the_inbox() {
        let _ = std::fs::remove_file(path());
        let roles = |f: &str| match f { "t" => "trash".to_string(), "j" => "junk".into(), "i" => "inbox".into(), _ => String::new() };
        remember("s", &[("m1".into(), boxes(json!({"work": true}))), ("m2".into(), boxes(json!({"t": true, "news": true}))),
            ("m3".into(), boxes(json!({"j": true})))], &roles);
        assert_eq!(origin("s", "m1").as_deref(), Some("work"));
        assert_eq!(origin("s", "m2").as_deref(), Some("news"));
        assert_eq!(origin("s", "m3"), None, "nothing but Spam to go back to");
        // in several folders: the Inbox first, else the same one each time
        remember("s", &[("m4".into(), boxes(json!({"a": true, "i": true, "z": true}))),
            ("m5".into(), boxes(json!({"z": true, "b": true})))], &roles);
        assert_eq!(origin("s", "m4").as_deref(), Some("i"));
        assert_eq!(origin("s", "m5").as_deref(), Some("b"));
        let all = |_: &str| true;
        let inbox = Some("i".to_string());
        assert_eq!(target("s", "m1", &all, inbox.clone()).as_deref(), Some("work"));
        assert_eq!(target("s", "m3", &all, inbox.clone()).as_deref(), Some("i"));
        // the folder is gone
        assert_eq!(target("s", "m1", &|f| f != "work", inbox.clone()).as_deref(), Some("i"));
        assert_eq!(target_for_all("s", &["m1".into()], &all, inbox.clone()).as_deref(), Some("work"));
        assert_eq!(target_for_all("s", &["m1".into(), "m2".into()], &all, inbox.clone()).as_deref(), Some("i"));
        // deleted again from elsewhere: the newest note counts
        remember("s", &[("m1".into(), boxes(json!({"news": true})))], &roles);
        assert_eq!(origin("s", "m1").as_deref(), Some("news"));
        assert_eq!(target_for_all("s", &["m1".into(), "m2".into()], &all, inbox).as_deref(), Some("news"));
    }

    #[test]
    fn the_list_keeps_the_newest() {
        let _ = std::fs::remove_file(path());
        let many: Vec<_> = (0..KEPT + 5).map(|i| (format!("x{i}"), boxes(json!({"f": true})))).collect();
        remember("s", &many, &|_| String::new());
        assert_eq!(read().len(), KEPT);
        // another account's note is not this one's
        assert_eq!(origin("other", &format!("x{}", KEPT + 4)), None);
        assert_eq!(origin("s", "x0"), None);
        assert_eq!(origin("s", &format!("x{}", KEPT + 4)).as_deref(), Some("f"));
    }
}
