//! Folder preferences and tree logic (Bulwark folder settings, sidebar and notification mutes).
//!
//! Folder appearance is scoped locally by client state key. Export and sync send just that
//! account's maps in Bulwark's formats: `folderIcons` {mailboxId: icon name}, `folderCountModes` {mailboxId:
//! "unread" | "all" | "none"} and `notificationMutes` {accounts: [accountId], mailboxes:
//! {"accountId/mailboxId": bool}} (lib/notification-mutes.ts, lib/folder-counts.ts,
//! stores/settings-store.ts:946-947). The favourite folders (Bulwark's favoriteFolders, a list per
//! login) are kept in mdmail's own `pinnedFolders`: folder keys (`pin_key`), in the order the
//! Favourites section lists them.
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Bulwark folder-settings.tsx STANDARD_ROLES (:49), in its order.
pub const STANDARD_ROLES: [(&str, &str); 6] = [
    ("inbox", "Inbox"), ("drafts", "Drafts"), ("sent", "Sent"), ("trash", "Trash"), ("junk", "Spam"), ("archive", "Archive"),
];

pub const KEY_ICONS: &str = "folderIcons";
pub const KEY_COUNT_MODES: &str = "folderCountModes";
pub const APPEARANCE_KEYS: [&str; 2] = [KEY_ICONS, KEY_COUNT_MODES];
pub const KEY_MUTES: &str = "notificationMutes";
pub const KEY_PINNED: &str = "pinnedFolders";

/// Only scoped entries are resolved here. Settings sync assigns legacy entries to their owner.
pub fn appearance_map<'a>(value: Option<&'a Value>, scope: &str) -> Option<&'a Value> {
    if scope.is_empty() { return None; }
    let value = value?;
    let hash = crate::retention::account_id(scope);
    let object = |key: &str| value.get(key).filter(|map| map.is_object());
    object(&format!("account:{hash}")).or_else(|| object(&hash))
}

pub fn with_appearance_map(value: Option<&Value>, scope: &str, map: Value) -> Value {
    let mut accounts = value.and_then(Value::as_object).cloned().unwrap_or_default();
    if !scope.is_empty() {
        let hash = crate::retention::account_id(scope);
        // Earlier scoped entries used the bare hash. A string at the same key is a mailbox ID.
        if accounts.get(&hash).is_some_and(Value::is_object) { accounts.remove(&hash); }
        let key = format!("account:{hash}");
        if map.is_object() { accounts.insert(key, map); } else { accounts.remove(&key); }
    }
    json!(accounts)
}

/// Move pre-upgrade mailbox entries into their owner's map once. Already scoped entries win,
/// and every other account's map is left alone.
pub fn migrate_appearance(prefs: &mut Map<String, Value>, owner: &str) -> bool {
    let mut changed = false;
    for key in APPEARANCE_KEYS {
        let Some(value) = prefs.get_mut(key) else { continue };
        let Some(accounts) = value.as_object_mut() else { continue };
        let mut legacy: Map<_, _> = accounts.iter().filter(|(_, v)| v.is_string())
            .map(|(id, v)| (id.clone(), v.clone())).collect();
        if legacy.is_empty() || owner.is_empty() { continue; }
        accounts.retain(|_, v| !v.is_string());
        legacy.extend(appearance_map(Some(value), owner).and_then(Value::as_object).cloned().unwrap_or_default());
        *value = with_appearance_map(Some(value), owner, Value::Object(legacy));
        changed = true;
    }
    changed
}

// ---------------- count modes (lib/folder-counts.ts) ----------------

/// A folder's own counter (Bulwark FolderCountMode, folder-counts.ts:9).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CountMode { Unread, All, None }

impl CountMode {
    pub const ALL: [CountMode; 3] = [CountMode::Unread, CountMode::All, CountMode::None];
    /// isFolderCountMode (folder-counts.ts:14): anything else is "not set".
    pub fn parse(s: &str) -> Option<CountMode> {
        match s { "unread" => Some(CountMode::Unread), "all" => Some(CountMode::All), "none" => Some(CountMode::None), _ => None }
    }
    pub fn name(self) -> &'static str {
        match self { CountMode::Unread => "unread", CountMode::All => "all", CountMode::None => "none" }
    }
    /// Bulwark's count_mode_* labels (folder-settings.tsx:779-781).
    pub fn label(self) -> &'static str {
        match self { CountMode::Unread => "Unread only", CountMode::All => "Unread and total", CountMode::None => "No counter" }
    }
}

/// The per-folder modes of a `folderCountModes` value; entries from another version are ignored
/// ("treat those as unset", folder-counts.ts:34).
pub fn decode_count_modes(v: Option<&Value>) -> HashMap<String, CountMode> {
    v.and_then(Value::as_object).map(|o| o.iter()
        .filter_map(|(id, m)| Some((id.clone(), CountMode::parse(m.as_str()?)?))).collect()).unwrap_or_default()
}

/// `folderCountModes` after setting (or with None clearing) one folder (setCountMode,
/// folder-settings.tsx:784-787: the entry is dropped first, then added when it is a valid mode).
pub fn encode_count_mode(v: Option<&Value>, id: &str, mode: Option<CountMode>) -> Value {
    let mut o: Map<String, Value> = v.and_then(Value::as_object).cloned().unwrap_or_default();
    o.remove(id);
    if let Some(m) = mode { o.insert(id.into(), json!(m.name())); }
    Value::Object(o)
}

/// The counter text of a folder with its own mode (resolveFolderCounts, folder-counts.ts:39-56,
/// the non-compact layout): "unread" shows the unread count, "all" unread and total, "none"
/// nothing. A folder without a mode keeps mail.rs's default text.
pub fn count_text(mode: CountMode, unread: i64, total: i64) -> String {
    match mode {
        CountMode::None => String::new(),
        CountMode::Unread => if unread > 0 { unread.to_string() } else { String::new() },
        CountMode::All => match (unread > 0, total > 0) {
            (true, true) => format!("{unread} / {total}"),
            (true, false) => unread.to_string(),
            (false, true) => total.to_string(),
            (false, false) => String::new(),
        },
    }
}

// ---------------- icons (folderIcons) ----------------

/// The icons Bulwark's folder menu offers (folder-settings.tsx ICON_CHOICES :64-82) with the glyph
/// mdmail draws for each (Segoe Fluent Icons code points).
pub const ICON_CHOICES: [(&str, &str); 18] = [
    ("Folder", "\u{E8B7}"), ("Star", "\u{E734}"), ("Heart", "\u{EB51}"), ("Bookmark", "\u{E8A4}"), ("Tag", "\u{E8EC}"),
    ("Flag", "\u{E7C1}"), ("Briefcase", "\u{E821}"), ("Users", "\u{E716}"), ("Bell", "\u{EA8F}"), ("Zap", "\u{E945}"),
    ("Globe", "\u{E774}"), ("Lock", "\u{E72E}"), ("Eye", "\u{E7B3}"), ("MessageSquare", "\u{E8BD}"), ("Mail", "\u{E119}"),
    ("Inbox", "\u{E715}"), ("Archive", "\u{E7B8}"), ("FileText", "\u{E70B}"),
];

/// The glyph of a stored icon name; None for a name mdmail has no picture for (a Tabler name
/// from Bulwark's newer picker), which then falls back to the role icon.
pub fn icon_glyph(name: &str) -> Option<&'static str> {
    ICON_CHOICES.iter().find(|(n, _)| *n == name).map(|(_, g)| *g)
}

pub fn decode_icons(v: Option<&Value>) -> HashMap<String, String> {
    v.and_then(Value::as_object).map(|o| o.iter().filter_map(|(id, n)| Some((id.clone(), n.as_str()?.to_string()))).collect()).unwrap_or_default()
}

/// `folderIcons` after setting or (None) removing one folder's icon (settings-store.ts:2153-2158).
pub fn encode_icon(v: Option<&Value>, id: &str, icon: Option<&str>) -> Value {
    let mut o: Map<String, Value> = v.and_then(Value::as_object).cloned().unwrap_or_default();
    o.remove(id);
    if let Some(i) = icon { o.insert(id.into(), json!(i)); }
    Value::Object(o)
}

// ---------------- pins ----------------

/// A folder key includes the login, its JMAP account, and the mailbox ID.
pub fn pin_key(scope: &str, mailbox: &str) -> String { format!("{}/{mailbox}", scope.replace('\n', "|")) }

/// The count text when unread counts are hidden (Bulwark sidebar.tsx:305-309 zeroes the unread
/// part only): a text that carried a total ("3 / 10") keeps the total, anything else goes.
pub fn hidden_count(resolved: &str, total: i64) -> String {
    if resolved.contains(" / ") && total > 0 { total.to_string() } else { String::new() }
}

/// The sidebar order of sibling folders, shared with the folder drag and drop: pinned first, then
/// the system folders, then sortOrder and name.
pub fn sibling_key(m: &Value, pinned: bool) -> (bool, i64, i64, String) {
    let rank = match m["role"].as_str().unwrap_or("") { "inbox" => 0, "drafts" => 1, "sent" => 2, "archive" => 3, "junk" => 4, "trash" => 5, _ => 10 };
    (!pinned, rank, m["sortOrder"].as_i64().unwrap_or(0), m["name"].as_str().unwrap_or("").to_lowercase())
}

/// Whether the standard role has no mute entry in Bulwark's menu (mailbox-context-menu.tsx:316).
pub fn mute_hidden(role: &str) -> bool { matches!(role, "trash" | "junk" | "sent" | "drafts") }

pub fn role_of<'a>(list: &'a [Value], id: &str) -> Option<&'a str> {
    list.iter().find(|m| m["id"] == id).and_then(|m| m["role"].as_str()).filter(|r| !r.is_empty())
}

pub fn role_name(role: &str) -> &str {
    STANDARD_ROLES.iter().find(|(r, _)| *r == role).map_or(role, |(_, name)| name)
}

/// Assigning Trash, Spam or Archive always asks. Clearing a standard role, replacing any
/// existing role, or moving a standard delivery role from another folder also asks.
/// Folder `id`'s path as a question names it: its parents' names and its own, joined by
/// " / " (Projects / Clients). `None` for a folder not in `list`.
pub fn display_path(list: &[Value], id: &str) -> Option<String> {
    let mut names = vec![];
    let mut at = Some(id.to_string());
    while let Some(id) = at {
        let m = list.iter().find(|m| m["id"].as_str() == Some(id.as_str()))?;
        names.push(m["name"].as_str().unwrap_or("").to_string());
        at = m["parentId"].as_str().map(str::to_string);
        // a loop in the parents
        if names.len() > list.len() { break; }
    }
    names.reverse();
    Some(names.join(" / "))
}

pub fn role_needs_confirm(list: &[Value], id: &str, role: Option<&str>) -> bool {
    let own = role_of(list, id);
    if own == role { return false; }
    own.is_some() && (role.is_some() || STANDARD_ROLES.iter().any(|(r, _)| Some(*r) == own))
        || matches!(role, Some("trash" | "junk" | "archive"))
        || matches!(role, Some("inbox" | "sent" | "drafts")) && list.iter().any(|m| m["role"].as_str() == role)
}

/// Retention roles whose holder would change, including a role displaced on the target.
pub fn changed_retention_roles(list: &[Value], id: &str, role: Option<&str>) -> Vec<&'static str> {
    let own = role_of(list, id);
    if own == role { return vec![]; }
    crate::retention::ROLES.iter().map(|r| r.0).filter(|r| Some(*r) == own || Some(*r) == role).collect()
}

/// Unread messages in a folder and everything below it.
pub fn subtree_unread(list: &[Value], id: &str) -> i64 {
    let ids: HashSet<String> = subtree(list, id).into_iter().collect();
    list.iter().filter(|m| m["id"].as_str().is_some_and(|i| ids.contains(i))).map(|m| m["unreadEmails"].as_i64().unwrap_or(0)).sum()
}

pub fn decode_pinned(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// `pinnedFolders` with one folder pinned or unpinned (a pin is kept once).
pub fn encode_pin(v: Option<&Value>, id: &str, pin: bool) -> Value {
    let mut l = decode_pinned(v);
    l.retain(|x| x != id);
    if pin { l.push(id.to_string()); }
    json!(l)
}

/// Bulwark's favourites cap (MAX_FAVORITE_FOLDERS): a list longer than this is no shortcut list.
pub const MAX_FAVOURITES: usize = 50;

/// `pinnedFolders` (the favourites, in the order listed) with two favourites swapped: Move up /
/// Move down with the one next to it (swapFavoriteFolders). Unchanged when either is missing.
pub fn swap_pins(v: Option<&Value>, a: &str, b: &str) -> Value {
    let mut l = decode_pinned(v);
    if let (Some(i), Some(j)) = (l.iter().position(|x| x == a), l.iter().position(|x| x == b)) { l.swap(i, j); }
    json!(l)
}

/// The setting that hides unsubscribed folders from the sidebar (Bulwark hideUnsubscribedFolders).
pub const KEY_HIDE_UNSUBSCRIBED: &str = "hideUnsubscribedFolders";

/// Whether a folder may leave the sidebar when unsubscribed (canHideFolder): no role.
pub fn can_hide(m: &Value) -> bool { m["role"].as_str().is_none_or(str::is_empty) }

/// The folders "Hide unsubscribed folders" takes out of the sidebar (withoutUnsubscribed): an
/// unsubscribed folder without a role, unless a subfolder still shows (the way to it).
pub fn hidden_unsubscribed(list: &[Value]) -> HashSet<String> {
    let mut kids: HashMap<&str, Vec<&Value>> = HashMap::new();
    for m in list { kids.entry(m["parentId"].as_str().unwrap_or("")).or_default().push(m); }
    fn walk<'a>(m: &'a Value, kids: &HashMap<&str, Vec<&'a Value>>, out: &mut HashSet<String>, depth: usize) -> bool {
        let id = m["id"].as_str().unwrap_or("");
        let mut shown_child = false;
        if depth < 64 {
            for c in kids.get(id).map(Vec::as_slice).unwrap_or(&[]) {
                if !walk(c, kids, out, depth + 1) { shown_child = true; }
            }
        }
        let hide = m["isSubscribed"] == false && can_hide(m) && !shown_child;
        if hide { out.insert(id.to_string()); }
        hide
    }
    let mut out = HashSet::new();
    for m in kids.get("").map(Vec::as_slice).unwrap_or(&[]) { walk(m, &kids, &mut out, 0); }
    out
}

// ---------------- notification mutes (lib/notification-mutes.ts) ----------------

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Mutes {
    /// Login and JMAP account scopes muted as a whole.
    pub accounts: Vec<String>,
    /// "scope/mailboxId" -> muted or unmuted. Missing entries follow the account.
    pub mailboxes: BTreeMap<String, bool>,
}

fn mailbox_key(account: &str, mailbox: &str) -> String { format!("{account}/{mailbox}") }

impl Mutes {
    /// normalizeNotificationMutes (notification-mutes.ts:26-37): repairs any stored value.
    pub fn decode(v: Option<&Value>) -> Mutes {
        let Some(o) = v.and_then(Value::as_object) else { return Mutes::default() };
        let accounts = o.get("accounts").and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().filter(|s| !s.is_empty()).map(String::from)).collect()).unwrap_or_default();
        let mailboxes = o.get("mailboxes").and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, b)| Some((k.clone(), b.as_bool()?))).collect()).unwrap_or_default();
        Mutes { accounts, mailboxes }
    }

    pub fn forget_scope(&mut self, scope: &str) {
        self.accounts.retain(|account| account != scope);
        let prefix = mailbox_key(scope, "");
        self.mailboxes.retain(|key, _| !key.starts_with(&prefix));
    }

    pub fn encode(&self) -> Value {
        json!({"accounts": self.accounts, "mailboxes": self.mailboxes})
    }

    pub fn account_muted(&self, account: &str) -> bool { self.accounts.iter().any(|a| a == account) }

    /// The folder's own setting, or None when it follows its account (mailboxMuteOverride).
    pub fn override_of(&self, account: &str, mailbox: &str) -> Option<bool> {
        self.mailboxes.get(&mailbox_key(account, mailbox)).copied()
    }

    /// isMailboxMuted (:56-58): its own setting always wins over the account's.
    pub fn muted(&self, account: &str, mailbox: &str) -> bool {
        self.override_of(account, mailbox).unwrap_or_else(|| self.account_muted(account))
    }

    /// setMailboxMuted (:88-100): setting it back to what the account says drops the folder's own
    /// entry, so it follows the account again later.
    pub fn set_muted(&mut self, account: &str, mailbox: &str, muted: bool) {
        let key = mailbox_key(account, mailbox);
        if muted == self.account_muted(account) { self.mailboxes.remove(&key); } else { self.mailboxes.insert(key, muted); }
    }
}

/// The folders of a new message that count for a notification: just the Inbox with
/// pushNotifyInboxOnly, else every one but Junk, Trash, Sent and Drafts (new-mail.ts:44-46).
pub fn counted_mailboxes(mailbox_ids: &[String], inbox_only: bool, inbox: &str, skip: &[String]) -> Vec<String> {
    mailbox_ids.iter().filter(|m| if inbox_only { m.as_str() == inbox } else { !skip.contains(m) }).cloned().collect()
}

/// Whether a new message stays silent: every folder that counts is muted. Mail filed in a muted
/// folder and an unmuted one still notifies (new-mail.ts:47).
pub fn silenced(mutes: &Mutes, account: &str, counted: &[String]) -> bool {
    !counted.is_empty() && counted.iter().all(|m| mutes.muted(account, m))
}

/// The folder ids of an Email/get object (`mailboxIds` is {id: true}).
pub fn mailbox_ids(m: &Value) -> Vec<String> {
    m["mailboxIds"].as_object().map(|o| o.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
}

// ---------------- tree ----------------

/// `id` and every folder below it, parents before children. A cycle in the server's data ends
/// the walk instead of looping.
pub fn subtree(list: &[Value], id: &str) -> Vec<String> {
    let mut out = vec![id.to_string()];
    let mut seen: HashSet<String> = out.iter().cloned().collect();
    let mut i = 0;
    while i < out.len() {
        let parent = out[i].clone();
        for m in list.iter().filter(|m| m["parentId"].as_str() == Some(parent.as_str())) {
            if let Some(c) = m["id"].as_str() {
                if seen.insert(c.to_string()) { out.push(c.to_string()); }
            }
        }
        i += 1;
    }
    out
}

/// Deleting folder `id` with its subfolders (the sidebar's "Delete folder"): the messages in
/// them are not destroyed. `emails`: (message id, its `mailboxIds`) of every message in the
/// subtree. A message also in a folder outside it just leaves the subtree's folders; one in no
/// other folder goes to `trash`. Returns the `Email/set` updates and the folders to destroy,
/// deepest first (a server refuses to destroy a folder that still has children).
pub fn delete_plan(list: &[Value], id: &str, emails: &[(String, Value)], trash: &str) -> (Vec<(String, Value)>, Vec<String>) {
    let gone: HashSet<String> = subtree(list, id).into_iter().collect();
    let updates = emails.iter().map(|(eid, boxes)| {
        let mut keep: serde_json::Map<String, Value> = boxes.as_object().map(|o| o.iter()
            .filter(|(k, v)| **v == true && !gone.contains(*k)).map(|(k, _)| (k.clone(), json!(true))).collect()).unwrap_or_default();
        if keep.is_empty() { keep.insert(trash.to_string(), json!(true)); }
        (eid.clone(), json!({"mailboxIds": keep}))
    }).collect();
    let mut order = subtree(list, id);
    order.reverse();
    (updates, order)
}

/// Whether folder `id` or a folder inside it has a role (Inbox, Sent, Drafts, Trash, Junk,
/// Archive...): such a tree is not deleted from the sidebar.
pub fn subtree_has_role(list: &[Value], id: &str) -> bool {
    let ids = subtree(list, id);
    list.iter().any(|m| m["id"].as_str().is_some_and(|i| ids.iter().any(|x| x == i)) && m["role"].as_str().is_some_and(|r| !r.is_empty()))
}

/// Whether a custom folder can move to a different existing parent ("" is the top level).
pub fn can_move_folder(list: &[Value], id: &str, target: &str) -> bool {
    let Some(folder) = list.iter().find(|m| m["id"] == id) else { return false };
    folder["role"].as_str().unwrap_or("").is_empty()
        && folder["parentId"].as_str().unwrap_or("") != target
        && (target.is_empty() || (list.iter().any(|m| m["id"] == target)
            && !subtree(list, id).iter().any(|s| s == target)))
}

/// Whether any folder has `id` as its parent.
pub fn has_children(list: &[Value], id: &str) -> bool { list.iter().any(|m| m["parentId"].as_str() == Some(id)) }

/// The ids in groups of at most `max` (the server's maxObjectsInSet; at least one per group).
pub fn batches<T>(items: &[T], max: usize) -> Vec<&[T]> { items.chunks(max.max(1)).collect() }

/// The Mailbox/set updates that give `id` the standard role `role` (None removes its role): the
/// folder of the same account that holds the role loses it first, one role per account
/// (setMailboxRole, email-store.ts:8373-8390). The updates run in order, one request each.
pub fn role_patches(list: &[Value], id: &str, role: Option<&str>) -> Vec<(String, Value)> {
    let mut out = vec![];
    if let Some(r) = role {
        for m in list.iter().filter(|m| m["role"].as_str() == Some(r) && m["id"].as_str() != Some(id)) {
            if let Some(h) = m["id"].as_str() { out.push((h.to_string(), json!({"role": Value::Null}))); }
        }
    }
    out.push((id.to_string(), json!({"role": role})));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favourites_swap_and_unsubscribed_folders_hide_unless_a_subfolder_shows() {
        let v = json!(["s/a", "s/b", "s/c"]);
        assert_eq!(swap_pins(Some(&v), "s/c", "s/b"), json!(["s/a", "s/c", "s/b"]));
        assert_eq!(swap_pins(Some(&v), "s/a", "s/x"), v);
        let list = vec![
            json!({"id": "inbox", "role": "inbox", "isSubscribed": false}),
            json!({"id": "old", "isSubscribed": false}),
            json!({"id": "way", "isSubscribed": false}),
            json!({"id": "kept", "parentId": "way", "isSubscribed": true}),
            json!({"id": "gone", "parentId": "old", "isSubscribed": false}),
            json!({"id": "fine", "isSubscribed": true}),
        ];
        let h = hidden_unsubscribed(&list);
        assert!(h.contains("old") && h.contains("gone"));
        assert!(!h.contains("inbox"), "a folder with a role stays");
        assert!(!h.contains("way"), "the way to a subscribed subfolder stays");
        assert!(!h.contains("kept") && !h.contains("fine"));
    }

    #[test]
    fn deleting_a_folder_keeps_its_messages() {
        let list = vec![
            json!({"id": "in", "role": "inbox"}), json!({"id": "tr", "role": "trash"}),
            json!({"id": "p", "name": "Projects"}), json!({"id": "c", "name": "Q3", "parentId": "p"}), json!({"id": "o", "name": "Other"}),
        ];
        let emails = vec![
            ("only".to_string(), json!({"p": true})),
            ("deep".to_string(), json!({"c": true})),
            ("also".to_string(), json!({"c": true, "in": true})),
        ];
        let (upd, order) = delete_plan(&list, "p", &emails, "tr");
        assert_eq!(upd, vec![
            ("only".to_string(), json!({"mailboxIds": {"tr": true}})),
            ("deep".to_string(), json!({"mailboxIds": {"tr": true}})),
            ("also".to_string(), json!({"mailboxIds": {"in": true}})),
        ], "only-here messages go to Trash, the rest stay where else they are");
        assert_eq!(order, ["c", "p"], "children first");
    }

    #[test]
    fn a_tree_holding_a_system_folder_is_not_deleted() {
        let list = vec![
            json!({"id": "p", "name": "P"}), json!({"id": "arch", "name": "Archive", "role": "archive", "parentId": "p"}),
            json!({"id": "o", "name": "O"}), json!({"id": "oc", "name": "C", "parentId": "o", "role": null}),
        ];
        assert!(subtree_has_role(&list, "p"));
        assert!(subtree_has_role(&list, "arch"));
        assert!(!subtree_has_role(&list, "o"));
    }

    #[test]
    fn a_folder_moves_only_somewhere_new_and_never_into_itself() {
        let list = vec![json!({"id": "p", "name": "P"}), json!({"id": "c", "name": "C", "parentId": "p"}), json!({"id": "o", "name": "O"})];
        assert!(can_move_folder(&list, "c", "o"));
        assert!(can_move_folder(&list, "c", ""), "to the top level");
        assert!(!can_move_folder(&list, "c", "p"), "already there");
        assert!(!can_move_folder(&list, "p", "c"), "not into its own subfolder");
        assert!(!can_move_folder(&list, "p", "p"));
        assert!(!can_move_folder(&list, "p", ""), "already at the top");
    }

    fn boxes() -> Vec<Value> {
        vec![
            json!({"id": "in", "role": "inbox"}),
            json!({"id": "a", "parentId": null, "name": "A"}),
            json!({"id": "a1", "parentId": "a"}),
            json!({"id": "a2", "parentId": "a"}),
            json!({"id": "a1x", "parentId": "a1"}),
            json!({"id": "b", "parentId": "", "role": "archive"}),
        ]
    }

    #[test]
    fn count_mode_values_round_trip_and_ignore_strangers() {
        let v = json!({"a": "all", "b": "unread", "c": "none", "d": "bogus", "e": 3});
        let m = decode_count_modes(Some(&v));
        assert_eq!(m.len(), 3);
        assert_eq!(m["a"], CountMode::All);
        assert_eq!(m["c"], CountMode::None);
        assert!(decode_count_modes(Some(&json!([1]))).is_empty());
        assert!(decode_count_modes(None).is_empty());
        for mode in CountMode::ALL { assert_eq!(CountMode::parse(mode.name()), Some(mode)); }
    }

    #[test]
    fn setting_a_count_mode_replaces_or_clears_only_that_folder() {
        let v = json!({"a": "all", "b": "none"});
        assert_eq!(encode_count_mode(Some(&v), "a", Some(CountMode::Unread)), json!({"a": "unread", "b": "none"}));
        assert_eq!(encode_count_mode(Some(&v), "b", None), json!({"a": "all"}));
        assert_eq!(encode_count_mode(None, "x", Some(CountMode::None)), json!({"x": "none"}));
    }

    #[test]
    fn counter_text_follows_the_mode() {
        assert_eq!(count_text(CountMode::None, 5, 9), "");
        assert_eq!(count_text(CountMode::Unread, 5, 9), "5");
        assert_eq!(count_text(CountMode::Unread, 0, 9), "");
        assert_eq!(count_text(CountMode::All, 5, 9), "5 / 9");
        assert_eq!(count_text(CountMode::All, 0, 9), "9");
        assert_eq!(count_text(CountMode::All, 2, 0), "2");
        assert_eq!(count_text(CountMode::All, 0, 0), "");
    }

    #[test]
    fn icons_round_trip_in_bulwarks_shape() {
        let v = encode_icon(None, "a", Some("Star"));
        assert_eq!(v, json!({"a": "Star"}));
        let v = encode_icon(Some(&v), "b", Some("Heart"));
        assert_eq!(decode_icons(Some(&v))["b"], "Heart");
        assert_eq!(encode_icon(Some(&v), "a", None), json!({"b": "Heart"}));
        assert_eq!(icon_glyph("Star"), Some("\u{E734}"));
        // a name from a newer Bulwark picker has no glyph here: the role icon stays
        assert_eq!(icon_glyph("tabler:rocket"), None);
        let glyphs: HashSet<_> = ICON_CHOICES.iter().map(|c| c.1).collect();
        assert_eq!(glyphs.len(), ICON_CHOICES.len());
    }

    #[test]
    fn pins_are_per_server_and_account() {
        let a = pin_key("https://one.test\nann@example.test\nacc", "f");
        let b = pin_key("https://two.test\nann@example.test\nacc", "f");
        assert_ne!(a, b, "the same account id on another server is not the same pin");
        assert!(!a.contains('\n'));
        let v = encode_pin(None, &a, true);
        assert!(!decode_pinned(Some(&v)).contains(&b));
    }

    #[test]
    fn standard_roles_are_guarded_when_replaced_or_removed() {
        let l = boxes();
        assert!(role_needs_confirm(&l, "in", None), "No role on the Inbox");
        assert!(role_needs_confirm(&l, "in", Some("archive")), "another role on the Inbox");
        assert!(!role_needs_confirm(&l, "in", Some("inbox")), "same role: nothing changes");
        assert!(role_needs_confirm(&l, "b", None), "Archive removal is confirmed");
        assert!(!role_needs_confirm(&l, "a", None));
        for role in ["trash", "junk", "archive"] {
            let folders = [json!({"id": "plain"}), json!({"id": "system", "role": role})];
            assert!(role_needs_confirm(&folders, "plain", Some(role)));
            assert!(role_needs_confirm(&folders[..1], "plain", Some(role)), "even if the role has no holder");
            assert!(role_needs_confirm(&folders, "system", None));
            assert!(!role_needs_confirm(&folders, "system", Some(role)));
        }
        let custom = [json!({"id": "x", "role": "important"})];
        assert!(role_needs_confirm(&custom, "x", Some("sent")), "always name the role the target loses");
    }

    #[test]
    fn hidden_style_keeps_a_total_the_text_had() {
        assert_eq!(hidden_count("3 / 10", 10), "10");
        assert_eq!(hidden_count("3", 10), "");
        assert_eq!(hidden_count("", 10), "");
        assert_eq!(hidden_count("3 / 10", 0), "");
        // mode "all" with unread resolves to "unread / total": its total stays
        assert_eq!(hidden_count(&count_text(CountMode::All, 3, 10), 10), "10");
        assert_eq!(hidden_count(&count_text(CountMode::Unread, 3, 10), 10), "");
    }

    #[test]
    fn pins_are_per_account() {
        let v = encode_pin(None, &pin_key("acc1", "f"), true);
        let pins = decode_pinned(Some(&v));
        assert!(pins.contains(&pin_key("acc1", "f")));
        assert!(!pins.contains(&pin_key("acc2", "f")), "the same mailbox id in another account is not pinned");
        assert_ne!(sibling_key(&json!({"id": "f", "name": "A"}), true), sibling_key(&json!({"id": "f", "name": "A"}), false));
    }

    #[test]
    fn pinned_folders_sort_before_system_folders() {
        let inbox = json!({"id": "in", "role": "inbox", "name": "Inbox"});
        let news = json!({"id": "n", "name": "News", "sortOrder": 5});
        let other = json!({"id": "o", "name": "Aaa"});
        let mut l = vec![&other, &inbox, &news];
        l.sort_by_key(|m| sibling_key(m, m["id"] == "n"));
        assert_eq!(l.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["n", "in", "o"]);
    }

    #[test]
    fn menu_rules_follow_bulwark() {
        assert!(mute_hidden("trash") && mute_hidden("junk") && mute_hidden("sent") && mute_hidden("drafts"));
        assert!(!mute_hidden("inbox") && !mute_hidden("") && !mute_hidden("archive"));
        let mut l = boxes();
        assert!(role_needs_confirm(&l, "a", Some("inbox")));
        assert!(!role_needs_confirm(&l, "in", Some("inbox")), "the holder itself keeps it");
        assert!(role_needs_confirm(&l, "a", Some("archive")));
        assert!(!role_needs_confirm(&l, "a", Some("sent")), "nobody holds sent here");
        assert_eq!(subtree_unread(&l, "a"), 0);
        l[2]["unreadEmails"] = json!(3);
        l[4]["unreadEmails"] = json!(4);
        assert_eq!(subtree_unread(&l, "a"), 7);
        assert_eq!(subtree_unread(&l, "a2"), 0);
    }

    #[test]
    fn pins_are_kept_once() {
        let v = encode_pin(None, "a", true);
        let v = encode_pin(Some(&v), "b", true);
        let v = encode_pin(Some(&v), "a", true);
        assert_eq!(decode_pinned(Some(&v)), vec!["b".to_string(), "a".to_string()]);
        assert_eq!(decode_pinned(Some(&encode_pin(Some(&v), "b", false))), vec!["a".to_string()]);
        assert!(decode_pinned(Some(&json!("x"))).is_empty());
    }

    #[test]
    fn muting_a_folder_does_not_mute_the_same_ids_under_another_login() {
        let a = crate::login_store::account_scope("login-a", "same");
        let b = crate::login_store::account_scope("login-b", "same");
        let mut mutes = Mutes::default();
        mutes.set_muted(&a, "inbox", true);
        assert!(silenced(&mutes, &a, &["inbox".into()]));
        assert!(!silenced(&mutes, &b, &["inbox".into()]));
        mutes.set_muted(&b, "inbox", true);
        mutes.forget_scope(&a);
        assert!(!mutes.muted(&a, "inbox"));
        assert!(mutes.muted(&b, "inbox"));
    }

    #[test]
    fn mutes_decode_repairs_the_value() {
        let m = Mutes::decode(Some(&json!({"accounts": ["u1", "", 5], "mailboxes": {"u1/x": true, "u1/y": "no", "u2/z": false}})));
        assert_eq!(m.accounts, vec!["u1".to_string()]);
        assert_eq!(m.mailboxes.len(), 2);
        assert_eq!(Mutes::decode(Some(&json!([1]))), Mutes::default());
        assert_eq!(Mutes::decode(None), Mutes::default());
        assert_eq!(Mutes::decode(Some(&m.encode())), m);
    }

    #[test]
    fn a_folders_own_mute_wins_over_its_account() {
        let mut m = Mutes::default();
        assert!(!m.muted("u1", "in"));
        m.set_muted("u1", "in", true);
        assert!(m.muted("u1", "in"));
        assert!(!m.muted("u2", "in"), "another account's folder of the same id is not muted");
        m.accounts.push("u1".into());
        assert!(m.muted("u1", "other"));
        m.set_muted("u1", "other", false);
        assert!(!m.muted("u1", "other"));
        assert_eq!(m.override_of("u1", "other"), Some(false));
        // back to what the account says: the entry goes
        m.set_muted("u1", "other", true);
        assert_eq!(m.override_of("u1", "other"), None);
        m.set_muted("u1", "in", false);
        m.accounts.clear();
        m.set_muted("u1", "in", false);
        assert!(m.mailboxes.is_empty());
    }

    #[test]
    fn mute_format_matches_bulwarks_export() {
        let mut m = Mutes::default();
        m.set_muted("acc", "mb1", true);
        assert_eq!(m.encode(), json!({"accounts": [], "mailboxes": {"acc/mb1": true}}));
    }

    #[test]
    fn mail_in_a_muted_and_an_unmuted_folder_still_notifies() {
        let mut m = Mutes::default();
        m.set_muted("u1", "in", true);
        let skip = vec!["sent".to_string()];
        let only_in = counted_mailboxes(&["in".into()], false, "in", &skip);
        assert!(silenced(&m, "u1", &only_in));
        let both = counted_mailboxes(&["in".into(), "news".into()], false, "in", &skip);
        assert!(!silenced(&m, "u1", &both));
        m.set_muted("u1", "news", true);
        assert!(silenced(&m, "u1", &both));
        // Sent does not count, so a mute of the Inbox silences a copy kept in Sent
        let with_sent = counted_mailboxes(&["in".into(), "sent".into()], false, "in", &skip);
        assert_eq!(with_sent, vec!["in".to_string()]);
        assert!(silenced(&m, "u1", &with_sent));
        // pushNotifyInboxOnly: only the Inbox counts
        let inbox_only = counted_mailboxes(&["news".into(), "in".into()], true, "in", &skip);
        assert_eq!(inbox_only, vec!["in".to_string()]);
        // nothing counts: not silenced here (the caller's other rules decide)
        assert!(!silenced(&m, "u1", &[]));
        // the mute is per account
        assert!(!silenced(&m, "u2", &only_in));
    }

    #[test]
    fn mailbox_ids_read_the_true_entries() {
        assert_eq!(mailbox_ids(&json!({"mailboxIds": {"a": true, "b": false}})), vec!["a".to_string()]);
        assert!(mailbox_ids(&json!({})).is_empty());
    }

    #[test]
    fn subtree_walks_parents_before_children() {
        let l = boxes();
        assert_eq!(subtree(&l, "a"), vec!["a", "a1", "a2", "a1x"]);
        assert_eq!(subtree(&l, "a1"), vec!["a1", "a1x"]);
        assert_eq!(subtree(&l, "in"), vec!["in"]);
        assert_eq!(subtree(&l, "gone"), vec!["gone"]);
        assert!(has_children(&l, "a"));
        assert!(!has_children(&l, "a2"));
    }

    #[test]
    fn subtree_survives_a_cycle() {
        let l = vec![json!({"id": "x", "parentId": "y"}), json!({"id": "y", "parentId": "x"})];
        assert_eq!(subtree(&l, "x"), vec!["x", "y"]);
    }

    #[test]
    fn batches_respect_the_server_limit() {
        let ids: Vec<u32> = (0..10).collect();
        let b = batches(&ids, 4);
        assert_eq!(b.iter().map(|c| c.len()).collect::<Vec<_>>(), vec![4, 4, 2]);
        assert_eq!(batches(&ids, 500).len(), 1);
        assert_eq!(batches(&ids, 0).len(), 10, "a limit of 0 still moves forward");
        assert!(batches::<u32>(&[], 4).is_empty());
    }

    #[test]
    fn a_role_moves_to_one_folder_per_account() {
        let l = boxes();
        let p = role_patches(&l, "a", Some("archive"));
        assert_eq!(p, vec![("b".to_string(), json!({"role": null})), ("a".to_string(), json!({"role": "archive"}))]);
        // the folder that already has it just keeps it
        assert_eq!(role_patches(&l, "b", Some("archive")), vec![("b".to_string(), json!({"role": "archive"}))]);
        // removing a role touches only that folder
        assert_eq!(role_patches(&l, "b", None), vec![("b".to_string(), json!({"role": null}))]);
    }
}
