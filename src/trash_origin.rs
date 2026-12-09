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

/// The folder each message is in as it goes to Trash: the first of its folders that is neither
/// Trash nor Spam (`roles`: folder id to role). Messages with no such folder are not noted.
pub fn remember(messages: &[(String, Map<String, Value>)], roles: &dyn Fn(&str) -> String) {
    let mut list = read();
    let mut changed = false;
    for (id, folders) in messages {
        let Some(from) = folders.iter().filter(|(_, on)| **on == Value::Bool(true)).map(|(f, _)| f)
            .find(|f| !matches!(roles(f).as_str(), "trash" | "junk")) else { continue };
        // newest last, so the oldest go first when the list is full
        list.retain(|(i, _)| i != id);
        list.push((id.clone(), from.clone()));
        changed = true;
    }
    if !changed { return; }
    if list.len() > KEPT { list.drain(..list.len() - KEPT); }
    write(&list);
}

/// The folder this device saw `id` leave for Trash, if any.
pub fn origin(id: &str) -> Option<String> {
    read().into_iter().rev().find(|(i, _)| i == id).map(|(_, f)| f)
}

/// Where Restore puts `id`: the folder it came from while that still exists, is not Trash and
/// takes mail (`usable`), else `inbox`.
pub fn target(id: &str, usable: &dyn Fn(&str) -> bool, inbox: Option<String>) -> Option<String> {
    origin(id).filter(|f| usable(f)).or(inbox)
}

/// One place for several messages: where they all came from, or the Inbox when they differ.
pub fn target_for_all(ids: &[String], usable: &dyn Fn(&str) -> bool, inbox: Option<String>) -> Option<String> {
    let mut targets = ids.iter().map(|id| target(id, usable, inbox.clone()));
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
        remember(&[("m1".into(), boxes(json!({"work": true}))), ("m2".into(), boxes(json!({"t": true, "news": true}))),
            ("m3".into(), boxes(json!({"j": true})))], &roles);
        assert_eq!(origin("m1").as_deref(), Some("work"));
        assert_eq!(origin("m2").as_deref(), Some("news"));
        assert_eq!(origin("m3"), None, "nothing but Spam to go back to");
        let all = |_: &str| true;
        let inbox = Some("i".to_string());
        assert_eq!(target("m1", &all, inbox.clone()).as_deref(), Some("work"));
        assert_eq!(target("m3", &all, inbox.clone()).as_deref(), Some("i"));
        // the folder is gone
        assert_eq!(target("m1", &|f| f != "work", inbox.clone()).as_deref(), Some("i"));
        assert_eq!(target_for_all(&["m1".into()], &all, inbox.clone()).as_deref(), Some("work"));
        assert_eq!(target_for_all(&["m1".into(), "m2".into()], &all, inbox.clone()).as_deref(), Some("i"));
        // deleted again from elsewhere: the newest note counts
        remember(&[("m1".into(), boxes(json!({"news": true})))], &roles);
        assert_eq!(origin("m1").as_deref(), Some("news"));
        assert_eq!(target_for_all(&["m1".into(), "m2".into()], &all, inbox).as_deref(), Some("news"));
    }

    #[test]
    fn the_list_keeps_the_newest() {
        let _ = std::fs::remove_file(path());
        let many: Vec<_> = (0..KEPT + 5).map(|i| (format!("x{i}"), boxes(json!({"f": true})))).collect();
        remember(&many, &|_| String::new());
        assert_eq!(read().len(), KEPT);
        assert_eq!(origin("x0"), None);
        assert_eq!(origin(&format!("x{}", KEPT + 4)).as_deref(), Some("f"));
    }
}
