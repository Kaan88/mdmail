//! Undo for mail actions (archive, delete to Trash, spam, not spam, move, mark read / unread,
//! star, tag), and the one stack Ctrl+Z (and Bulwark's `z`) walks back through, undo send
//! included.
//!
//! Before an action changes the list, [`capture`] keeps what each message was: its folders
//! (`mailboxIds`), its keywords and where its row sat. Undoing it then:
//!
//! * a move (archive, delete, spam, not spam, move): every message goes back to the folders it
//!   was in, with the keywords the move changed (`$seen` for "move to Trash and mark read",
//!   `$junk` / `$notjunk` for spam) as they were, in one `Email/set` ([`restore_patch`]); the
//!   rows go back into the list where they were when it is still the same list, else the sync
//!   after the write brings them;
//! * a mark or tag: the opposite mark on the messages whose value it changed
//!   ([`keyword_undo`]), through the same path as any mark (the list, the counts and the
//!   server's write in order).
//!
//! A delete for good is never undoable (it is asked first). Ids are stable across moves in
//! JMAP, so the same ids are moved back. The stack keeps [`DEPTH`] entries for at most
//! [`MAX_AGE`] each and is emptied with the session.
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

/// How many actions Ctrl+Z can walk back.
pub const DEPTH: usize = 20;
/// An action older than this is no longer undone (the messages may have moved on since).
pub const MAX_AGE: Duration = Duration::from_secs(10 * 60);

/// One action as it can be undone.
#[derive(Clone, Debug, PartialEq)]
pub struct MailUndo {
    /// The action as it ran (mail.rs names, toggles resolved: star / unstar, read / unread).
    pub action: String,
    /// Each message before the action: (index in the list then, the message as listed).
    pub rows: Vec<(usize, Value)>,
    /// The list those indexes are of (`mail::list_generation`).
    pub generation: u64,
    /// The folder counts the action moved (undone with the action).
    pub deltas: Vec<(String, i64, i64)>,
    /// The shared account the rows came from (unified inbox), if any.
    pub shared: Option<String>,
    /// "Move to Trash and mark read": the delete set `$seen` too.
    pub read_after: bool,
    /// What the toast said.
    pub text: String,
    /// Of the messages, those the list kept listed before the action (opened on the Unread or
    /// Starred tab, `mail::keep_listed`): an undo keeps them listed for good, as they were.
    pub kept: Vec<String>,
    /// Routed ids whose result and inverse patch are still in the write queue.
    pub pending: Vec<String>,
}

impl MailUndo {
    pub fn ids(&self) -> Vec<String> {
        self.rows.iter().filter_map(|(_, m)| m["id"].as_str().map(String::from)).collect()
    }

    /// A group of this action whose write failed (its rows and counts are back already): its
    /// messages leave the undo, and its count changes are not undone a second time. True while
    /// messages remain.
    pub fn drop_group(&mut self, ids: &[String], deltas: &[(String, i64, i64)]) -> bool {
        let ids: std::collections::HashSet<_> = ids.iter().map(String::as_str).collect();
        self.pending.retain(|id| !ids.contains(id.as_str()));
        self.rows.retain(|(_, m)| !m["id"].as_str().is_some_and(|i| ids.contains(i)));
        for (_, m) in &mut self.rows {
            if let Some(members) = m.get_mut("__threadMembers").and_then(Value::as_array_mut) {
                members.retain(|m| !m["id"].as_str().is_some_and(|id| ids.contains(id)));
            }
        }
        self.deltas.extend(deltas.iter().map(|(b, t, u)| (b.clone(), -t, -u)));
        !self.rows.is_empty()
    }

    /// Another group of the same action (a selection over several folders, acted on group by
    /// group) joins this one: one undo for the whole selection.
    pub fn merge(&mut self, other: MailUndo) {
        self.rows.extend(other.rows);
        self.rows.sort_by_key(|(i, _)| *i);
        self.deltas.extend(other.deltas);
        self.kept.extend(other.kept);
        self.pending.extend(other.pending);
        if self.shared.is_none() { self.shared = other.shared; }
    }
}

/// An entry of the stack: a mail action, or a sent message held for undo (the window keeps the
/// held message itself; the entry only says where it is in the order).
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Mail(MailUndo),
    Send,
}

/// The undo stack: newest last.
#[derive(Default)]
pub struct Stack {
    items: Vec<(u64, Instant, Entry)>,
    next: u64,
}

impl Stack {
    /// Adds an entry; the oldest goes past [`DEPTH`]. Returns its number.
    pub fn push(&mut self, e: Entry, now: Instant) -> u64 {
        self.next += 1;
        self.items.push((self.next, now, e));
        if self.items.len() > DEPTH { self.items.remove(0); }
        self.next
    }

    /// The newest entry that can still be undone, taken off the stack. Entries too old, and a
    /// send whose hold is over (`send_live` false), are dropped on the way.
    pub fn pop(&mut self, now: Instant, send_live: bool) -> Option<(u64, Entry)> {
        while let Some((seq, at, e)) = self.items.pop() {
            match e {
                Entry::Send if !send_live => continue,
                Entry::Mail(_) if now.saturating_duration_since(at) > MAX_AGE => continue,
                e => return Some((seq, e)),
            }
        }
        None
    }

    /// Every entry [`Stack::pop`] could still take, newest first (left on the stack).
    pub fn candidates(&self, now: Instant, send_live: bool) -> Vec<(u64, &Entry)> {
        self.items.iter().rev().filter(|(_, at, e)| match e {
            Entry::Send => send_live,
            Entry::Mail(_) => now.saturating_duration_since(*at) <= MAX_AGE,
        }).map(|(s, _, e)| (*s, e)).collect()
    }

    pub fn recorded_at(&self, seq: u64) -> Option<Instant> {
        self.items.iter().find(|(s, ..)| *s == seq).map(|(_, at, _)| *at)
    }

    /// Entry `seq`, left on the stack.
    pub fn get(&self, seq: u64) -> Option<&Entry> { self.items.iter().find(|(s, ..)| *s == seq).map(|x| &x.2) }

    /// Whether [`Stack::pop`] would find something.
    pub fn can_pop(&self, now: Instant, send_live: bool) -> bool {
        self.items.iter().any(|(_, at, e)| match e {
            Entry::Send => send_live,
            Entry::Mail(_) => now.saturating_duration_since(*at) <= MAX_AGE,
        })
    }

    /// Entry `seq` taken off the stack (its toast's Undo), wherever it is.
    pub fn take(&mut self, seq: u64) -> Option<Entry> {
        let i = self.items.iter().position(|(s, ..)| *s == seq)?;
        Some(self.items.remove(i).2)
    }

    /// Entry `seq` can no longer be undone (its write failed: the rows are back already).
    pub fn forget(&mut self, seq: u64) { self.items.retain(|(s, ..)| *s != seq); }

    /// One group of entry `seq` failed ([`MailUndo::drop_group`]); the entry goes when no
    /// message is left in it. True while it stays.
    pub fn drop_group(&mut self, seq: u64, ids: &[String], deltas: &[(String, i64, i64)]) -> bool {
        let Some(i) = self.items.iter().position(|(s, ..)| *s == seq) else { return false };
        let keep = match &mut self.items[i].2 { Entry::Mail(u) => u.drop_group(ids, deltas), Entry::Send => true };
        if !keep { self.items.remove(i); }
        keep
    }

    pub fn completed(&mut self, seq: u64, ids: &[String], receipts: &std::collections::HashMap<String, Value>,
                     destinations: &std::collections::HashMap<String, Value>) {
        if let Some((_, _, Entry::Mail(u))) = self.items.iter_mut().find(|(s, _, _)| *s == seq) {
            let ids: std::collections::HashSet<_> = ids.iter().map(String::as_str).collect();
            u.pending.retain(|id| !ids.contains(id.as_str()));
            for (_, message) in &mut u.rows {
                if let Some(row) = message["id"].as_str().filter(|row| ids.contains(row)) {
                    let real = crate::unified::real_id(row);
                    let (receipt, destination) = (receipts.get(real), destinations.get(real));
                    if let Some(receipt) = receipt { message["__scopedRestore"] = receipt.clone(); }
                    if let Some(destination) = destination { message["__restoreDestination"] = destination.clone(); }
                }
            }
        }
    }

    pub fn contains(&self, seq: u64) -> bool { self.items.iter().any(|(s, ..)| *s == seq) }

    pub fn clear(&mut self) { self.items.clear(); }

    pub fn len(&self) -> usize { self.items.len() }

    pub fn is_empty(&self) -> bool { self.items.is_empty() }
}

/// Whether an action can be undone (`permanent`: a delete for good).
pub fn undoable(action: &str, permanent: bool) -> bool {
    match action {
        "delete" => !permanent,
        "archive" | "spam" | "notspam" | "star" | "unstar" | "pin" | "unpin" | "read" | "unread" => true,
        a => a.starts_with("move:") || a.starts_with("tag:") || a.starts_with("untag:"),
    }
}

/// Whether the action moves the messages to another folder.
pub fn moves(action: &str) -> bool {
    matches!(action, "archive" | "delete" | "spam" | "notspam") || action.starts_with("move:")
}

/// The keywords a move changes besides the folders.
fn move_keywords(action: &str, read_after: bool) -> Vec<&'static str> {
    match action {
        "spam" | "notspam" => vec!["$junk", "$notjunk"],
        "delete" if read_after => vec!["$seen"],
        _ => vec![],
    }
}

/// What is kept of each message before `action` (`rows`: the rows as listed, from
/// `mail::listed_rows`), or None when it cannot be undone.
pub fn capture(action: &str, rows: Vec<(usize, Value)>, generation: u64, deltas: Vec<(String, i64, i64)>, shared: Option<String>,
               permanent: bool, read_after: bool) -> Option<MailUndo> {
    if !undoable(action, permanent) || rows.is_empty() { return None; }
    let text = toast_text(action, rows.len());
    Some(MailUndo { action: action.to_string(), rows, generation, deltas, shared, read_after, text, kept: vec![], pending: vec![] })
}

/// The `Email/set` patch that puts message `m` back as it was before `action`: its folders and
/// the keywords the action changed (true where it had them, else removed).
pub fn restore_patch(m: &Value, action: &str, read_after: bool) -> Value {
    if let Some(scoped) = m.get("__scopedRestore") { return scoped.clone(); }
    let mut p = Map::new();
    let had = |kw: &str| m["keywords"].as_object().is_some_and(|o| o.iter().any(|(k, v)| k.eq_ignore_ascii_case(kw) && v == true));
    let mut kws: Vec<String> = Vec::new();
    if moves(action) {
        let boxes: Map<String, Value> = m["mailboxIds"].as_object().map(|o| o.iter().filter(|(_, v)| **v == true).map(|(k, _)| (k.clone(), json!(true))).collect()).unwrap_or_default();
        p.insert("mailboxIds".into(), Value::Object(boxes));
        kws.extend(move_keywords(action, read_after).into_iter().map(String::from));
    } else {
        kws.extend(crate::mail::action_keywords(action).into_iter().map(|(kw, _)| kw));
    }
    for kw in kws {
        p.insert(crate::jmap::keyword_path(&kw), if had(&kw) { json!(true) } else { Value::Null });
    }
    Value::Object(p)
}

/// [`restore_patch`] for the account whose folders are loaded (`loaded`): a folder the message
/// was in that is gone since (deleted meanwhile) is left out, and a message left with none goes
/// to `inbox`. None when there is nowhere to put it.
pub fn restore_patch_in(m: &Value, action: &str, read_after: bool, loaded: &[String], inbox: Option<&str>) -> Option<Value> {
    let mut p = restore_patch(m, action, read_after);
    if let Some(o) = p.get_mut("mailboxIds").and_then(Value::as_object_mut) {
        o.retain(|k, _| loaded.iter().any(|l| l == k));
        if o.is_empty() { o.insert(inbox?.to_string(), json!(true)); }
    }
    Some(p)
}

/// The marks that undo a mark or tag: the opposite action on the messages whose value it
/// changed (a star on a selection where some were starred already unstars only the others).
/// Empty for a move.
pub fn keyword_undo(u: &MailUndo) -> Vec<(String, Vec<String>)> {
    if let Some(tag) = u.action.strip_prefix("untag:") {
        return [("$label:", "tag:"), ("$color:", "tag-color:")].into_iter().filter_map(|(key, back)| {
            let keyword = format!("{key}{tag}");
            let ids: Vec<_> = u.rows.iter().filter(|(_, m)| m["keywords"][&keyword] == true)
                .filter_map(|(_, m)| m["id"].as_str().map(str::to_owned)).collect();
            (!ids.is_empty()).then(|| (format!("{back}{tag}"), ids))
        }).collect();
    }
    let Some((kw, on)) = crate::mail::action_keyword(&u.action) else { return vec![] };
    let back = match u.action.as_str() {
        "star" => "unstar".to_string(),
        "unstar" => "star".to_string(),
        "pin" => "unpin".to_string(),
        "unpin" => "pin".to_string(),
        "read" => "unread".to_string(),
        "unread" => "read".to_string(),
        a if a.starts_with("tag:") => format!("untag-label:{}", &a[4..]),
        _ => return vec![],
    };
    let ids: Vec<String> = u.rows.iter()
        .filter(|(_, m)| (m["keywords"][kw.as_str()] == true) != on)
        .filter_map(|(_, m)| m["id"].as_str().map(String::from)).collect();
    if ids.is_empty() { vec![] } else { vec![(back, ids)] }
}

/// "Message" or "3 messages", for the toasts.
fn count(n: usize, cap: bool) -> String {
    match (n, cap) { (1, true) => "Message".into(), (1, false) => "1 message".into(), (n, _) => format!("{n} messages") }
}

/// The toast after an action on `n` messages ("3 messages archived", "Message moved to
/// Trash"); a move names its folder and a tag its label where they are known.
pub fn toast_text(action: &str, n: usize) -> String {
    let who = count(n, true);
    match action {
        "archive" => format!("{who} archived"),
        "delete" => format!("{who} moved to Trash"),
        "spam" => format!("{who} marked as spam"),
        "notspam" => format!("{who} marked as not spam"),
        "read" => format!("{who} marked as read"),
        "unread" => format!("{who} marked as unread"),
        "star" => format!("{who} starred"),
        "unstar" => format!("{who} unstarred"),
        "pin" => format!("{who} pinned"),
        "unpin" => format!("{who} unpinned"),
        a => {
            if let Some(f) = a.strip_prefix("move:") { return move_toast(n, &folder_name(f)); }
            if let Some(t) = a.strip_prefix("tag:") { return format!("{who} tagged {}", tag_label(t)); }
            if let Some(t) = a.strip_prefix("untag:") { return format!("{} removed from {}", tag_label(t), count(n, false)); }
            format!("{who} changed")
        }
    }
}

/// Whether an action shows a toast: a move or a tag always (the rows leave or the change is
/// small), a mark or a star only on several messages (one row shows its own change).
pub fn shows_toast(action: &str, n: usize) -> bool {
    moves(action) || action.starts_with("tag:") || action.starts_with("untag:") || n > 1
}

/// The toast of a move of `n` messages to the folder named `name` ("" not known).
pub fn move_toast(n: usize, name: &str) -> String {
    let who = count(n, true);
    if name.is_empty() { format!("{who} moved") } else { format!("{who} moved to {name}") }
}

fn folder_name(id: &str) -> String {
    crate::mail::mailboxes().iter().find(|m| m["id"] == id).and_then(|m| m["name"].as_str().map(String::from)).unwrap_or_default()
}

fn tag_label(id: &str) -> String {
    crate::tags::defs().into_iter().find(|t| t.id == id).map(|t| t.label).unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, boxes: &[&str], kws: &[&str]) -> Value {
        let mb: Map<String, Value> = boxes.iter().map(|b| (b.to_string(), json!(true))).collect();
        let kw: Map<String, Value> = kws.iter().map(|k| (k.to_string(), json!(true))).collect();
        json!({"id": id, "mailboxIds": mb, "keywords": kw})
    }

    fn entry(action: &str, rows: Vec<Value>) -> MailUndo {
        capture(action, rows.into_iter().enumerate().collect(), 1, vec![], None, false, false).unwrap()
    }

    #[test]
    fn what_can_be_undone() {
        for a in ["archive", "delete", "spam", "notspam", "star", "unstar", "read", "unread", "move:x", "tag:work", "untag:work"] {
            assert!(undoable(a, false), "{a}");
        }
        assert!(!undoable("delete", true), "a delete for good is not undone");
        assert!(!undoable("moveto:x", false), "a move to another account is not undone here");
        assert!(capture("archive", vec![], 1, vec![], None, false, false).is_none(), "nothing listed, nothing to undo");
    }

    #[test]
    fn a_move_goes_back_to_every_folder_it_was_in() {
        let m = msg("a", &["inbox", "work"], &["$seen"]);
        assert_eq!(restore_patch(&m, "archive", false), json!({"mailboxIds": {"inbox": true, "work": true}}));
        assert_eq!(restore_patch(&m, "move:x", false), json!({"mailboxIds": {"inbox": true, "work": true}}));
        // a folder the server listed as false is not one the message is in
        let odd = json!({"id": "b", "mailboxIds": {"inbox": true, "old": false}, "keywords": {}});
        assert_eq!(restore_patch(&odd, "delete", false), json!({"mailboxIds": {"inbox": true}}));
    }

    #[test]
    fn a_move_puts_back_the_keywords_it_changed() {
        // trash and mark read: an unread message is unread again
        let unread = msg("a", &["inbox"], &[]);
        assert_eq!(restore_patch(&unread, "delete", true), json!({"mailboxIds": {"inbox": true}, "keywords/$seen": null}));
        let read = msg("a", &["inbox"], &["$seen"]);
        assert_eq!(restore_patch(&read, "delete", true), json!({"mailboxIds": {"inbox": true}, "keywords/$seen": true}));
        // spam set $junk and took $notjunk off: both as they were
        let ham = msg("a", &["inbox"], &["$notjunk"]);
        assert_eq!(restore_patch(&ham, "spam", false), json!({"mailboxIds": {"inbox": true}, "keywords/$junk": null, "keywords/$notjunk": true}));
        let junk = msg("a", &["junk"], &["$junk"]);
        assert_eq!(restore_patch(&junk, "notspam", false), json!({"mailboxIds": {"junk": true}, "keywords/$junk": true, "keywords/$notjunk": null}));
    }

    #[test]
    fn a_folder_deleted_since_is_left_out_and_the_inbox_takes_the_rest() {
        let loaded = vec!["in".to_string(), "work".to_string()];
        let m = msg("a", &["work", "gone"], &[]);
        assert_eq!(restore_patch_in(&m, "archive", false, &loaded, Some("in")), Some(json!({"mailboxIds": {"work": true}})));
        let only_gone = msg("b", &["gone"], &[]);
        assert_eq!(restore_patch_in(&only_gone, "move:x", false, &loaded, Some("in")), Some(json!({"mailboxIds": {"in": true}})));
        assert_eq!(restore_patch_in(&only_gone, "move:x", false, &loaded, None), None, "no Inbox either: not sent");
        // a mark has no folders to check
        assert_eq!(restore_patch_in(&m, "star", false, &loaded, None), Some(json!({"keywords/$flagged": null})));
    }

    #[test]
    fn a_failed_group_leaves_the_rest_of_the_undo() {
        let t0 = Instant::now();
        let mut s = Stack::default();
        let mut u = capture("archive", vec![(0, msg("a", &["in"], &[]))], 1, vec![("in".into(), -1, 0)], None, false, false).unwrap();
        u.merge(capture("archive", vec![(1, msg("b", &["work"], &[]))], 1, vec![("work".into(), -1, 0)], None, false, false).unwrap());
        let seq = s.push(Entry::Mail(u), t0);
        assert!(s.drop_group(seq, &["b".to_string()], &[("work".into(), -1, 0)]), "a is still undoable");
        let Some(Entry::Mail(u)) = s.take(seq) else { panic!("kept") };
        assert_eq!(u.ids(), ["a"]);
        // the failed group's counts net to nothing in the undo
        let net: i64 = u.deltas.iter().filter(|d| d.0 == "work").map(|d| d.1).sum();
        assert_eq!(net, 0);
        let seq = s.push(Entry::Mail(u), t0);
        assert!(!s.drop_group(seq, &["a".to_string()], &[]), "nothing left");
        assert!(s.is_empty());
    }

    #[test]
    fn a_mark_patch_names_only_its_keyword() {
        let m = msg("a", &["inbox"], &["$flagged", "$label:work"]);
        assert_eq!(restore_patch(&m, "unstar", false), json!({"keywords/$flagged": true}));
        assert_eq!(restore_patch(&m, "read", false), json!({"keywords/$seen": null}));
        assert_eq!(restore_patch(&m, "untag:work", false), json!({"keywords/$label:work": true, "keywords/$color:work": null}));
    }

    #[test]
    fn a_mark_is_undone_only_where_it_changed_something() {
        // star on a selection where b was starred already: undo unstars a only
        let u = entry("star", vec![msg("a", &["in"], &[]), msg("b", &["in"], &["$flagged"])]);
        assert_eq!(keyword_undo(&u), vec![("unstar".to_string(), vec!["a".to_string()])]);
        let u = entry("read", vec![msg("a", &["in"], &[]), msg("b", &["in"], &["$seen"])]);
        assert_eq!(keyword_undo(&u), vec![("unread".to_string(), vec!["a".to_string()])]);
        let u = entry("unread", vec![msg("a", &["in"], &["$seen"])]);
        assert_eq!(keyword_undo(&u), vec![("read".to_string(), vec!["a".to_string()])]);
        let u = entry("tag:work", vec![msg("a", &["in"], &[]), msg("b", &["in"], &["$label:work"])]);
        assert_eq!(keyword_undo(&u), vec![("untag-label:work".to_string(), vec!["a".to_string()])]);
        let u = entry("untag:work", vec![msg("a", &["in"], &["$label:work"])]);
        assert_eq!(keyword_undo(&u), vec![("tag:work".to_string(), vec!["a".to_string()])]);
        // nothing changed: nothing to undo
        let u = entry("star", vec![msg("b", &["in"], &["$flagged"])]);
        assert!(keyword_undo(&u).is_empty());
        // a move is not a mark
        assert!(keyword_undo(&entry("archive", vec![msg("a", &["in"], &[])])).is_empty());
    }

    #[test]
    fn the_stack_walks_back_newest_first_and_keeps_its_depth() {
        let t0 = Instant::now();
        let mut s = Stack::default();
        let a = s.push(Entry::Mail(entry("archive", vec![msg("a", &["in"], &[])])), t0);
        let b = s.push(Entry::Mail(entry("delete", vec![msg("b", &["in"], &[])])), t0);
        assert!(s.can_pop(t0, false));
        assert_eq!(s.pop(t0, false).map(|x| x.0), Some(b));
        assert_eq!(s.pop(t0, false).map(|x| x.0), Some(a));
        assert!(s.pop(t0, false).is_none());
        for _ in 0..DEPTH + 5 { s.push(Entry::Send, t0); }
        assert_eq!(s.len(), DEPTH);
    }

    #[test]
    fn old_entries_and_an_ended_send_are_skipped() {
        let t0 = Instant::now();
        let mut s = Stack::default();
        let old = s.push(Entry::Mail(entry("archive", vec![msg("a", &["in"], &[])])), t0);
        let mail = s.push(Entry::Mail(entry("archive", vec![msg("b", &["in"], &[])])), t0 + MAX_AGE);
        s.push(Entry::Send, t0 + MAX_AGE);
        let later = t0 + MAX_AGE + Duration::from_secs(1);
        // the send's hold is over: the mail action under it is next
        assert_eq!(s.pop(later, false).map(|x| x.0), Some(mail));
        // the first archive is over ten minutes old: gone
        assert!(!s.can_pop(later, false));
        assert!(s.pop(later, false).is_none());
        assert!(!s.contains(old));
        // a live send comes first
        let mut s = Stack::default();
        s.push(Entry::Mail(entry("archive", vec![msg("a", &["in"], &[])])), t0);
        s.push(Entry::Send, t0);
        assert_eq!(s.pop(t0, true).map(|x| x.1), Some(Entry::Send));
    }

    #[test]
    fn a_toast_takes_its_own_entry_and_a_failed_write_forgets_it() {
        let t0 = Instant::now();
        let mut s = Stack::default();
        let a = s.push(Entry::Mail(entry("archive", vec![msg("a", &["in"], &[])])), t0);
        let b = s.push(Entry::Mail(entry("spam", vec![msg("b", &["in"], &[])])), t0);
        assert!(matches!(s.take(a), Some(Entry::Mail(u)) if u.action == "archive"));
        assert!(s.take(a).is_none(), "taken once");
        s.forget(b);
        assert!(s.is_empty());
    }

    #[test]
    fn groups_of_one_selection_merge_in_list_order() {
        let mut u = capture("delete", vec![(4, msg("d", &["in"], &[]))], 7, vec![("in".into(), -1, 0)], None, false, false).unwrap();
        u.merge(capture("delete", vec![(1, msg("a", &["ar"], &[]))], 7, vec![("ar".into(), -1, 0)], None, false, false).unwrap());
        assert_eq!(u.ids(), ["a", "d"]);
        assert_eq!(u.deltas.len(), 2);
    }

    #[test]
    fn toast_words() {
        assert_eq!(toast_text("archive", 1), "Message archived");
        assert_eq!(toast_text("archive", 3), "3 messages archived");
        assert_eq!(toast_text("delete", 2), "2 messages moved to Trash");
        assert_eq!(toast_text("spam", 1), "Message marked as spam");
        assert_eq!(toast_text("read", 4), "4 messages marked as read");
        assert_eq!(toast_text("move:nowhere", 1), "Message moved");
        assert_eq!(toast_text("untag:zz", 2), "zz removed from 2 messages");
        assert!(shows_toast("archive", 1) && shows_toast("tag:x", 1) && shows_toast("move:x", 1));
        assert!(!shows_toast("star", 1) && !shows_toast("read", 1) && shows_toast("star", 2));
    }
}
