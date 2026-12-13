//! Conversation rows keep the representative and the other matching messages intact so
//! actions and Undo can still use each message's original flags and mailbox memberships.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub const HYDRATION_LIMIT: usize = 32;

pub fn key(row: &Value) -> Option<&str> {
    row["__tkey"].as_str().or_else(|| row["threadId"].as_str()).filter(|s| !s.is_empty())
}

pub fn siblings(row: &Value) -> &[Value] {
    row["__threadMembers"].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn members(row: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(row).chain(siblings(row))
}

pub fn attach(row: &mut Value, others: Vec<Value>, me: &str) {
    row["__threadMembers"] = Value::Array(others);
    row["__threadMe"] = json!(me);
}

pub fn is_conversation(row: &Value) -> bool {
    row.get("__threadMembers").is_some()
}

/// Carry the view and hydration state when a different message becomes the row.
pub fn transfer_view(from: &mut Value, to: &mut Value) {
    let Some(from) = from.as_object_mut() else { return; };
    for key in ["__threadPartial", "__conversationFilter", "__viewMailbox", "__unreadSection", "__threadMe"] {
        if let Some(value) = from.remove(key) { to[key] = value; }
    }
}

pub fn put_newest_first(row: &mut Value) {
    let Some(others) = row.get_mut("__threadMembers").and_then(Value::as_array_mut) else { return; };
    let Some((i, at)) = others.iter().map(timestamp).enumerate().max_by_key(|(_, at)| *at) else { return; };
    let latest = others.remove(i);
    if at <= timestamp(row) {
        row["__threadMembers"].as_array_mut().unwrap().push(latest);
        return;
    }
    let mut old = std::mem::replace(row, latest);
    let Value::Array(mut siblings) = old.as_object_mut().unwrap().remove("__threadMembers").unwrap() else { unreachable!() };
    transfer_view(&mut old, row);
    if let Some(mailbox) = row.get("__viewMailbox") { old["__viewMailbox"] = mailbox.clone(); }
    siblings.push(old);
    row["__threadMembers"] = Value::Array(siblings);
}

pub fn timestamp(m: &Value) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(m["receivedAt"].as_str()?).ok()
}

/// Client-side grouping after a source has been filtered and its rows stamped with
/// account-qualified ids. The newest matching message supplies subject and preview.
pub fn collapse(mut emails: Vec<Value>, me: &str) -> Vec<Value> {
    emails.sort_by_key(|m| std::cmp::Reverse(timestamp(m)));
    let mut by_thread = HashMap::new();
    let mut rows = Vec::<Value>::new();
    for m in emails {
        let Some(t) = key(&m).map(String::from) else { rows.push(m); continue };
        let i = *by_thread.entry(t).or_insert(rows.len());
        if i == rows.len() {
            let mut m = m;
            let own = m["__account"].as_str().unwrap_or(me).to_string();
            attach(&mut m, Vec::new(), &own);
            rows.push(m);
        } else {
            rows[i]["__threadMembers"].as_array_mut().unwrap().push(m);
        }
    }
    rows
}

pub fn participants(row: &Value, recipients: bool) -> Option<String> {
    if !is_conversation(row) || (!recipients && siblings(row).is_empty()) { return None; }
    let me = row["__threadMe"].as_str().unwrap_or("");
    let mut timeline: Vec<_> = members(row).collect();
    timeline.sort_by_key(|m| std::cmp::Reverse(timestamp(m)));
    let mut seen = HashSet::new();
    let people: Vec<_> = timeline.into_iter().flat_map(|m| {
        m[if recipients { "to" } else { "from" }].as_array().into_iter().flatten().take(if recipients { usize::MAX } else { 1 })
    })
        .filter_map(|a| {
            let email = a["email"].as_str()?.trim();
            if email.is_empty() || !seen.insert(email.to_ascii_lowercase()) { return None; }
            if email.eq_ignore_ascii_case(me) { return Some("me"); }
            let name = a["name"].as_str().unwrap_or("").trim();
            Some(if name.is_empty() { email.split('@').next().unwrap_or(email) } else { name })
        }).take(4).collect();
    (!people.is_empty()).then(|| people.join(", "))
}

pub fn unread(row: &Value) -> bool {
    members(row).any(|m| m["keywords"]["$seen"] != true)
}

pub fn any_keyword(row: &Value, kw: &str) -> bool {
    members(row).any(|m| m["keywords"][kw] == true)
}

pub fn filter_mailbox(filter: &Value) -> Option<&str> {
    filter["inMailbox"].as_str().or_else(|| {
        if filter["operator"] != "AND" { return None; }
        let mut mailboxes = filter["conditions"].as_array()?.iter().filter_map(filter_mailbox);
        let id = mailboxes.next()?;
        mailboxes.all(|other| other == id).then_some(id)
    })
}

/// Mailbox part of a view filter, for choosing a real source in a virtual list.
pub fn allows_mailbox(filter: &Value, mailbox: &str) -> bool {
    if let Some(parts) = filter["conditions"].as_array() {
        return match filter["operator"].as_str() {
            Some("AND") => parts.iter().all(|p| allows_mailbox(p, mailbox)),
            Some("OR") => parts.iter().any(|p| allows_mailbox(p, mailbox)),
            _ => true,
        };
    }
    filter["inMailbox"].as_str().is_none_or(|id| id == mailbox)
        && !filter["inMailboxOtherThan"].as_array().is_some_and(|ids| ids.iter().any(|id| id == mailbox))
}

/// Evaluate the structural filters used in mail views. Text matching belongs to the
/// server's search index and is resolved with a second, uncollapsed query.
pub fn matches(filter: &Value, m: &Value) -> Option<bool> {
    if let Some(op) = filter["operator"].as_str() {
        let conditions = filter["conditions"].as_array()?;
        let decisive = match op { "AND" => false, "OR" => true, _ => return None };
        let mut unknown = false;
        for part in conditions {
            match matches(part, m) {
                Some(value) if value == decisive => return Some(value),
                None => unknown = true,
                _ => {}
            }
        }
        return (!unknown).then_some(!decisive);
    }
    for (property, value) in filter.as_object()? {
        let yes = match property.as_str() {
            "inMailbox" => m["mailboxIds"][value.as_str()?] == true,
            "inMailboxOtherThan" => m["mailboxIds"].as_object().is_some_and(|ids| ids.iter()
                .any(|(id, present)| *present == true && !value.as_array().is_some_and(|skip| skip.iter().any(|x| x == id)))),
            "hasKeyword" => m["keywords"][value.as_str()?] == true,
            "notKeyword" => m["keywords"][value.as_str()?] != true,
            "hasAttachment" => m["hasAttachment"].as_bool().unwrap_or(false) == value.as_bool()?,
            "before" | "after" => {
                let time = timestamp(m)?;
                let bound = chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok()?;
                if property == "before" { time < bound } else { time >= bound }
            }
            _ => return None,
        };
        if !yes { return Some(false); }
    }
    Some(true)
}

/// Expand one or more selected rows once, preserving each complete, routed message id.
pub fn action_ids(rows: &[Value], ids: &[String]) -> Vec<String> {
    let selected: HashMap<_, _> = rows.iter().filter_map(|m| Some((m["id"].as_str()?, m))).collect();
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for id in ids {
        for id in std::iter::once(id.as_str()).chain(selected.get(id.as_str()).into_iter()
            .flat_map(|m| siblings(m).iter().filter_map(|s| s["id"].as_str()))) {
            if seen.insert(id) { all.push(id.to_string()); }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, day: &str, email: &str, name: &str, seen: bool) -> Value {
        json!({"id": id, "threadId": "t", "receivedAt": format!("2026-12-{day}T12:00:00Z"),
            "from": [{"email": email, "name": name}], "keywords": {"$seen": seen, "$flagged": !seen}})
    }

    #[test]
    fn newest_matching_mail_and_older_marks_make_one_row() {
        let old = msg("one", "01", "other@example.test", "Someone", false);
        let latest = msg("two", "02", "mine@example.test", "", true);
        let rows = collapse(vec![old, latest], "mine@example.test");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "two");
        assert_eq!(participants(&rows[0], false).as_deref(), Some("me, Someone"));
        assert!(unread(&rows[0]));
        assert!(any_keyword(&rows[0], "$flagged"));
        assert_eq!(rows[0]["keywords"]["$flagged"], false);
    }

    #[test]
    fn changing_to_the_newest_member_keeps_the_view_and_hydration_state() {
        let mut old = msg("old", "01", "other@example.test", "Someone", false);
        let latest = msg("new", "02", "mine@example.test", "", true);
        attach(&mut old, vec![latest], "mine@example.test");
        old["__threadPartial"] = json!(true);
        old["__conversationFilter"] = json!({"inMailbox": "inbox"});
        old["__viewMailbox"] = json!("inbox");
        old["__unreadSection"] = json!(true);
        put_newest_first(&mut old);
        assert_eq!(old["id"], "new");
        assert_eq!(old["__threadPartial"], true);
        assert_eq!(old["__conversationFilter"], json!({"inMailbox": "inbox"}));
        assert_eq!(old["__viewMailbox"], "inbox");
        assert_eq!(old["__unreadSection"], true);
        assert_eq!(old["__threadMe"], "mine@example.test");
        assert!(unread(&old));
        assert_eq!(siblings(&old)[0]["id"], "old");
    }

    #[test]
    fn grouping_and_expansion_keep_same_ids_in_different_accounts_apart() {
        let rows = ["a", "b"].into_iter().flat_map(|account| ["01", "02"].into_iter().map(move |day| {
            let mut m = msg(&format!("{account}:{day}"), day, "other@example.test", "Someone", true);
            m["__tkey"] = json!(format!("{account}:t"));
            m
        })).collect();
        let rows = collapse(rows, "");
        assert_eq!(rows.len(), 2);
        assert_eq!(action_ids(&rows, &["b:02".into()]), ["b:02", "b:01"]);
        assert_eq!(action_ids(&rows, &["a:02".into(), "b:02".into(), "a:01".into()]), ["a:02", "a:01", "b:02", "b:01"]);
    }
}
