//! Account-qualified mail routing guards and All mail folder preferences.
use crate::{jmap::Client, mail::{self, Folder}, settings::{self, Settings}, unified, ui_types::SettingRow};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::{HashMap, HashSet}};

pub const ALL_FOLDERS: &str = "allMailFolderIds";
pub const ALL_VIEW: &str = "enableCrossAllView";
pub const ALL_MAIL: &str = "__all_mail";
pub const ACCOUNT_HEADER: &str = "*"; // outside the JMAP Id alphabet
pub const ACCOUNT_ERROR: &str = "#";
pub const ACTION: &str = "all-mail:";

#[derive(Clone)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub email: Option<String>,
    pub boxes: Vec<Value>,
    pub error: Option<String>,
}

#[derive(Default)]
struct Sidebar {
    owner: String,
    login: String,
    accounts: Vec<Account>,
}

thread_local! { static SIDE: RefCell<Sidebar> = RefCell::new(Sidebar::default()); }

pub fn clear() { SIDE.with(|s| *s.borrow_mut() = Sidebar::default()); }

pub fn install(owner: String, login: String, accounts: Vec<Account>) -> bool {
    SIDE.with(|s| {
        let mut before = s.borrow_mut();
        let changed = before.owner != owner || before.login != login || catalog_changed(&before.accounts, &accounts);
        for account in &before.accounts {
            if before.login != login || !accounts.iter().any(|a| a.id == account.id) {
                unified::forget_boxes(&unified::source_key(&before.login, Some(&account.id)));
            }
        }
        for account in &accounts {
            unified::remember_boxes(&unified::source_key(&login, Some(&account.id)), account.boxes.clone());
        }
        *before = Sidebar { owner, login, accounts };
        changed
    })
}

fn catalog_changed(before: &[Account], after: &[Account]) -> bool {
    let names = |accounts: &[Account]| accounts.iter().map(|a| (a.id.clone(), a.name.clone())).collect::<HashMap<_, _>>();
    names(before) != names(after)
}

/// Resolve shares with the current Session, including a share granted since sign-in.
pub fn fetch(c: &Client, rediscover: bool) -> Result<Vec<Account>, String> {
    if rediscover { c.refresh_session()?; }
    let session = c.session_snapshot();
    let mut accounts = Vec::new();
    for id in unified::shared_accounts(&session, &c.account) {
        let name = session["accounts"][&id]["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&id).to_owned();
        match unified::mailboxes_of(c, &id) {
            Ok(boxes) if !boxes.is_empty() => {
                let email = if name.contains('@') { Some(name.trim().to_owned()) } else {
                    crate::cal_editor::fetch_account_owner(c, &id).and_then(|owner| owner.emails.into_iter().next())
                };
                accounts.push(Account { id, name, email, boxes, error: None });
            }
            Ok(_) => {}
            Err(error) => accounts.push(Account { id, name, email: None, boxes: vec![], error: Some(error) }),
        }
    }
    Ok(accounts)
}

/// The sidebar belongs to just one login. Account ids are local to its server.
pub fn owner_address(login: &str, account: &str) -> Option<String> {
    SIDE.with(|side| {
        let side = side.borrow();
        if side.login != login { return None; }
        let a = side.accounts.iter().find(|a| a.id == account)?;
        a.email.clone().or_else(|| a.name.contains('@').then(|| a.name.trim().to_owned()))
    })
}

pub fn names() -> Vec<Account> { SIDE.with(|s| s.borrow().accounts.clone()) }

pub fn folder(id: &str) -> Option<Value> {
    let (login, account, real) = folder_ref(id)?;
    SIDE.with(|s| {
        let s = s.borrow();
        if login != s.login { return None; }
        s.accounts.iter().find(|a| a.id == account)?.boxes.iter().find(|b| b["id"] == real).cloned()
    })
}

pub fn folder_ref(id: &str) -> Option<(&str, &str, &str)> {
    let (login, account, real) = unified::parse_row(id)?;
    Some((login, account?, real))
}

pub fn is_shared(id: &str) -> bool { folder_ref(id).is_some() }

pub fn account_writable(c: &Client, account: &str) -> Result<(), &'static str> {
    match c.account_read_only(account) {
        Some(false) => Ok(()),
        Some(true) => Err("This shared mail account is read-only."),
        None => Err("This shared mail account is unavailable."),
    }
}

fn can(folder: &Value, right: &str) -> bool { folder["myRights"][right] == true }

pub fn may_add(box_: &Value) -> bool { can(box_, "mayAddItems") }

fn source_rights(action: &str, read_after: bool) -> &'static [&'static str] {
    match action {
        "read" | "unread" | "read!" | "unread!" => &["maySetSeen"],
        "star" | "unstar" | "pin" | "unpin" | "tag" => &["maySetKeywords"],
        "delete" if read_after => &["mayRemoveItems", "maySetSeen"],
        "spam" | "notspam" => &["mayRemoveItems", "maySetKeywords"],
        "delete" | "archive" | "move" => &["mayRemoveItems"],
        a if mail::action_keyword(a).is_some_and(|(keyword, _)| crate::tags::id_of_keyword(&keyword).is_some()) => &["maySetKeywords"],
        a if a.starts_with("move:") || a.starts_with("movein:") || a.starts_with("moveto:") => &["mayRemoveItems"],
        _ => &[],
    }
}

fn message_rights(
    m: &Value, rights: &[&str], folder: impl Fn(&str) -> Option<Value>,
) -> Result<(), &'static str> {
    let mut folders = m["mailboxIds"].as_object().into_iter().flatten()
        .filter(|(_, member)| **member == true).map(|(id, _)| id.as_str()).peekable();
    if folders.peek().is_none() { return Err("The shared message’s folders are unavailable."); }
    for id in folders {
        let b = folder(id).ok_or("The shared message’s folders are unavailable.")?;
        for right in rights {
            if can(&b, right) { continue; }
            return Err(match *right {
                "maySetSeen" => "You don’t have permission to change read status in this shared folder.",
                "maySetKeywords" => "You don’t have permission to change flags or tags in this shared folder.",
                _ => "You don’t have permission to remove mail from this shared folder.",
            });
        }
    }
    Ok(())
}

pub fn check_selection(c: &Client, rows: &[String], message: impl Fn(&str) -> Option<Value>,
    action: &str, permanent: bool, read_after: bool, target: Option<&str>)
    -> Result<(), &'static str>
{
    let Some(row) = rows.first() else { return Ok(()) };
    let Some((_, account, _)) = folder_ref(row) else { return Ok(()) };
    let rights = source_rights(action, !permanent && read_after);
    if rights.is_empty() { return Ok(()); }
    account_writable(c, account)?;
    let boxes = unified::row_boxes(row).ok_or("The shared message’s folders are unavailable.")?;
    for id in rows {
        let m = message(id).ok_or("The shared message is unavailable.")?;
        message_rights(&m, rights, |id| boxes.iter().find(|b| b["id"] == id).cloned())?;
    }
    let target = if let Some(id) = target {
        Some(id.to_string())
    } else {
        let role = match action {
            "delete" if !permanent => "trash", "archive" => "archive", "spam" => "junk", "notspam" => "inbox", _ => return Ok(()),
        };
        unified::match_mailbox(&boxes, role, "")
    };
    if target.is_some_and(|id| boxes.iter().any(|b| b["id"] == id && may_add(b))) { return Ok(()); }
    Err("You don’t have a writable destination folder in this shared account.")
}

/// Folder constraints known to hold for every match. In an AND, any scoped operand
/// bounds the result. An OR is bounded only when every arm names a folder.
fn read_scope(filter: &Value) -> Option<Vec<&str>> {
    if let Some(id) = filter["inMailbox"].as_str() { return Some(vec![id]); }
    let children = filter["conditions"].as_array()?;
    match filter["operator"].as_str()? {
        "AND" => children.iter().find_map(read_scope),
        "OR" => Some(children.iter().map(read_scope).collect::<Option<Vec<_>>>()?.into_iter().flatten().collect()),
        _ => None,
    }
}

pub fn check_read_filter(c: &Client, login: &str, account: &str, filter: &Value) -> Result<(), &'static str> {
    account_writable(c, account)?;
    let scope = read_scope(filter).filter(|ids| !ids.is_empty()).ok_or("Choose a shared folder before marking all mail read.")?;
    if scope.iter().all(|id| folder(&unified::row_id(login, Some(account), id)).is_some_and(|b| can(&b, "maySetSeen"))) {
        Ok(())
    } else { Err("You don’t have permission to mark all mail read in these shared folders.") }
}

/// Validate the entire matching shared set before the first write. A search result can
/// have another mailbox membership beyond the folder that bounded the query.
pub fn mark_read_by_query(c: &Client, filter: Value) -> Result<usize, String> {
    if crate::gsearch::empty_mail_scope(&filter) { return Ok(0); }
    account_writable(c, &c.account)?;
    let filter = json!({"operator": "AND", "conditions": [filter, {"notKeyword": "$seen"}]});
    let ids = c.query_all("Email/query", &c.account, json!({"filter": filter}))?;
    if ids.is_empty() { return Ok(0); }
    let ids = validate_read_ids(c, &ids.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect::<Vec<_>>())?;
    let (n, errors) = c.set_keyword(&ids, "$seen", true)?;
    if errors.is_empty() { Ok(n) } else { Err(errors.join("; ")) }
}

pub fn validate_read_ids(c: &Client, ids: &[String]) -> Result<Vec<String>, String> {
    validate_read_ids_in(c, ids, &c.mailboxes()?)
}

pub(crate) fn validate_read_ids_in(c: &Client, ids: &[String], boxes: &[Value]) -> Result<Vec<String>, String> {
    account_writable(c, &c.account)?;
    let ids: Vec<_> = ids.iter().map(|id| json!(id)).collect();
    let messages = c.get_email_exact(&c.account, &ids, &json!(["id", "mailboxIds"]))?;
    for m in &messages {
        message_rights(m, &["maySetSeen"], |id| boxes.iter().find(|b| b["id"] == id).cloned())?;
    }
    Ok(messages.iter().filter_map(|m| m["id"].as_str().map(str::to_owned)).collect())
}

/// A move can be undone only with the rights that apply to the message's current
/// memberships and the folders it is about to rejoin.
pub fn check_restore(c: &Client, patches: &[(String, Value)]) -> Result<(), String> {
    account_writable(c, &c.account)?;
    let boxes = c.mailboxes()?;
    let ids: Vec<Value> = patches.iter().map(|(id, _)| json!(id)).collect();
    let messages = c.get_all("Email/get", &c.account, &ids, Some(&json!(["id", "mailboxIds"])))?;
    let messages: HashMap<_, _> = messages.iter().filter_map(|m| Some((m["id"].as_str()?, m))).collect();
    let folder = |id: &str| boxes.iter().find(|b| b["id"] == id).cloned();
    for (id, patch) in patches {
        let current = messages.get(id.as_str()).ok_or("The shared message is unavailable.")?;
        message_rights(current, &["mayRemoveItems"], folder)?;
        if let Some(keywords) = patch.as_object() {
            for key in keywords.keys().filter(|k| k.starts_with("keywords/")) {
                let right = if key == "keywords/$seen" { "maySetSeen" } else { "maySetKeywords" };
                message_rights(current, &[right], folder)?;
            }
        }
        let full = patch["mailboxIds"].as_object().into_iter().flatten()
            .filter(|(id, member)| **member == true && current["mailboxIds"][*id] != true)
            .map(|(id, _)| id.clone());
        let sparse = patch.as_object().into_iter().flatten().filter(|(_, member)| **member == true)
            .filter_map(|(key, _)| key.strip_prefix("mailboxIds/"))
            .map(|id| id.replace("~1", "/").replace("~0", "~"));
        if !full.chain(sparse).all(|id| folder(&id).is_some_and(|b| may_add(&b))) {
            return Err("You don’t have permission to restore mail to its original shared folders.".into());
        }
    }
    Ok(())
}

fn folder_aliases(client: &Client) -> [String; 4] {
    let server = client.login.as_ref().map_or(client.base.as_str(), |login| login.server.as_str());
    let origin = crate::login_store::origin(server).unwrap_or_else(|| server.to_owned());
    let legacy = format!("{}\n{}\n{}", client.base, client.username, client.account);
    [client.state_key(), format!("account:{legacy}"), legacy, format!("account:{origin}\n{}", client.account)]
}

pub fn all_folder_ids(prefs: &Settings, owner: &str, client: Option<&Client>) -> Option<Vec<String>> {
    let all = prefs.prefs.get(ALL_FOLDERS)?;
    let value = all.get(owner).or_else(|| all.get(owner.strip_prefix("account:")?)).or_else(|| {
        let client = client.filter(|c| c.account_scope() == owner)?;
        folder_aliases(client).iter().find_map(|key| all.get(key))
    })?;
    Some(value.as_array()?.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

/// Login IDs can be upgraded immediately. Earlier server-based keys need the matching client.
pub(crate) fn migrate_all_folders(prefs: &mut serde_json::Map<String, Value>, client: Option<&Client>) -> bool {
    let Some(all) = prefs.get_mut(ALL_FOLDERS).and_then(Value::as_object_mut) else { return false };
    let legacy: Vec<_> = all.keys().filter(|k| k.split_once('\n').is_some_and(|(login, account)|
        !login.starts_with("account:") && !login.contains("://") && !account.contains('\n'))).cloned().collect();
    let mut changed = !legacy.is_empty();
    for key in legacy {
        if let Some(value) = all.remove(&key) { all.entry(format!("account:{key}")).or_insert(value); }
    }
    if let Some(c) = client {
        let owner = c.account_scope();
        for key in folder_aliases(c) {
            if let Some(value) = all.remove(&key) {
                all.entry(owner.clone()).or_insert(value);
                changed = true;
            }
        }
    }
    changed
}

pub fn valid_pref(v: &Value) -> bool {
    v.as_object().is_some_and(|m| m.values().all(|v| v.as_array().is_some_and(|a| a.iter().all(Value::is_string))))
}

/// A compact account makes its Inbox the heading. Empty special folders can be
/// omitted as long as doing so does not hide their children.
fn account_rows(account: &Account, login: &str, compact: bool, totals: bool) -> Vec<Folder> {
    let valid: HashSet<_> = account.boxes.iter().filter_map(|b| b["id"].as_str()).collect();
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    for b in account.boxes.iter().filter(|b| b["id"].is_string()) {
        let parent = b["parentId"].as_str().filter(|p| valid.contains(p)).unwrap_or("");
        children.entry(parent).or_default().push(b);
    }
    for siblings in children.values_mut() { siblings.sort_by_key(|b| crate::folders::sibling_key(b, false)); }
    let inbox = compact.then(|| children.get("").and_then(|roots| roots.iter().copied().find(|b| b["role"] == "inbox"))).flatten();
    let root = inbox.and_then(|b| b["id"].as_str()).unwrap_or(ACCOUNT_HEADER);
    let mut out = vec![make_row(login, &account.id, root, &account.name, inbox, 0, totals)];
    if let Some(error) = &account.error {
        let mut row = make_row(login, &account.id, ACCOUNT_ERROR, &format!("Could not load: {error}"), None, 1, false);
        row.muted = true;
        out.push(row);
        return out;
    }
    let mut roots = children.get("").cloned().unwrap_or_default();
    if inbox.is_some() { roots.sort_by_key(|b| b["role"].as_str().is_some_and(|role| !role.is_empty())); }
    let mut stack: Vec<_> = roots.into_iter().rev().map(|b| (b, 1)).collect();
    if let Some(boxes) = children.get(root) { stack.extend(boxes.iter().rev().map(|b| (*b, 1))); }
    let mut seen = HashSet::from([root]);
    while let Some((b, depth)) = stack.pop() {
        let Some(id) = b["id"].as_str().filter(|id| seen.insert(*id)) else { continue };
        let empty_special = matches!(b["role"].as_str(), Some("drafts" | "scheduled" | "junk" | "trash"))
            && b["totalEmails"] == 0 && !children.contains_key(id);
        if inbox.is_some() && empty_special { continue; }
        out.push(make_row(login, &account.id, id, b["name"].as_str().unwrap_or(""), Some(b), depth, totals));
        if let Some(boxes) = children.get(id) { stack.extend(boxes.iter().rev().map(|b| (*b, depth + 1))); }
    }
    out
}

fn make_row(login: &str, account: &str, id: &str, name: &str, b: Option<&Value>, depth: i32, totals: bool) -> Folder {
    let role = b.and_then(|b| b["role"].as_str()).unwrap_or("");
    let count = |key| b.and_then(|b| b[key].as_i64()).unwrap_or(0);
    let (unread, total) = (count("unreadEmails"), count("totalEmails"));
    Folder {
        id: unified::row_id(login, Some(account), id), name: name.into(), depth,
        icon: mail::role_icon(role).into(), unread: unread as i32, total: total as i32,
        count: if totals { mail::count_text(role, unread, total) } else if unread > 0 { unread.to_string() } else { String::new() },
        ..Folder::default()
    }
}

#[cfg(test)]
pub fn rows() -> Vec<Folder> {
    SIDE.with(|s| {
        let s = s.borrow();
        s.accounts.iter().flat_map(|a| account_rows(a, &s.login, false, false)).collect()
    })
}

pub fn destinations(account: &str) -> Vec<Folder> {
    SIDE.with(|s| {
        let s = s.borrow();
        let Some(a) = s.accounts.iter().find(|a| a.id == account) else { return vec![] };
        let mut rows = account_rows(a, &s.login, false, false);
        rows.remove(0);
        rows
    })
}

fn setting(kind: &str, key: String, label: &str, text: &str) -> SettingRow {
    SettingRow { kind: kind.into(), key, label: label.into(), text: text.into(), ..SettingRow::default() }
}

pub fn settings_rows(p: &Settings, email: &str, switch_account: bool, query: &str) -> Vec<SettingRow> {
    let owner = mail::folder_scope();
    if owner.is_empty() { return vec![]; }
    let boxes = mail::mailboxes();
    let selected = all_folder_ids(p, &owner, crate::livesync::current().as_deref()).unwrap_or_else(|| default_all_folders(&boxes));
    let included = boxes.iter().filter(|b| b["id"].as_str().is_some_and(|id| selected.iter().any(|f| f == id))).count();
    let mut all = setting("account-folder", format!("{ACTION}all:"), "All mail view", "");
    all.on = p.bool(ALL_VIEW, false);
    let mut heading = setting("section", String::new(), "Folders in the unified lists", "");
    heading.desc = format!("{included} of {} folders included for this account.", boxes.len());
    let mut lists = setting("section", String::new(), "Lists in the sidebar", "");
    lists.desc = "These lists use the folders chosen below.".into();
    let mut rows = vec![lists];
    for (key, label) in [(crate::unified::UNREAD_PREF, "Unread"), (crate::unified::STARRED_PREF, "Starred")] {
        let mut row = setting("account-folder", key.into(), label, "");
        row.on = p.bool(key, false);
        rows.push(row);
    }
    rows.extend([all, heading]);
    if switch_account {
        rows.push(setting("button", "account.folder-owner".into(), "Folder account", email));
    }
    rows.push(setting("text", format!("{ACTION}find"), "Find a folder", query));
    for (op, label, action) in [("include", "Include every folder", "All"), ("exclude", "Exclude every folder", "None"),
        ("reset", "All mail folder selection", "Defaults")] {
        let mut row = setting("button", format!("{ACTION}{op}:"), label, action);
        if op == "reset" { row.desc = "Include Inbox and folders without a standard role.".into(); }
        rows.push(row);
    }
    for (standard, title) in [(true, "Standard folders"), (false, "Your folders")] {
        let folders = boxes.iter().filter(|b| b["role"].as_str().is_some_and(|r| !r.is_empty()) == standard)
            .filter_map(|b| b["id"].as_str().zip(b["name"].as_str()));
        rows.push(setting("section", String::new(), title, ""));
        for (id, name) in folders {
            let mut row = setting("account-folder", format!("{ACTION}folder:{id}"), name, "");
            row.on = selected.iter().any(|f| f == id);
            rows.push(row);
        }
    }
    rows
}

pub fn default_all_folders(boxes: &[Value]) -> Vec<String> {
    boxes.iter().filter(|b| b["role"].as_str().is_none_or(|r| r == "inbox" || r.is_empty()))
        .filter_map(|b| b["id"].as_str().map(str::to_owned)).collect()
}

pub fn change(key: &str) {
    let Some((op, target)) = key.strip_prefix(ACTION).and_then(|k| k.split_once(':')) else { return };
    let owner = mail::folder_scope();
    if owner.is_empty() { return; }
    let client = crate::livesync::current();
    let boxes = mail::mailboxes();
    settings::with_live(|prefs| {
        let migrated = migrate_all_folders(&mut prefs.prefs, client.as_deref());
        if op == "all" {
            let on = prefs.bool(ALL_VIEW, false);
            prefs.prefs.insert(ALL_VIEW.into(), json!(!on));
            prefs.save();
            return;
        }
        let selection = match op {
            "folder" if boxes.iter().any(|b| b["id"] == target) => {
                let mut selected = all_folder_ids(prefs, &owner, client.as_deref()).unwrap_or_else(|| default_all_folders(&boxes));
                if let Some(i) = selected.iter().position(|id| id == target) { selected.remove(i); }
                else { selected.push(target.into()); }
                Some(Some(selected))
            }
            "include" => Some(Some(boxes.iter().filter_map(|b| b["id"].as_str().map(str::to_owned)).collect())),
            "exclude" => Some(Some(Vec::new())),
            "reset" => Some(None),
            _ => None,
        };
        if let Some(selection) = selection {
            let mut map = prefs.prefs.get(ALL_FOLDERS).and_then(Value::as_object).cloned().unwrap_or_default();
            if let Some(ids) = selection { map.insert(owner, json!(ids)); }
            else { map.remove(&owner); }
            prefs.prefs.insert(ALL_FOLDERS.into(), Value::Object(map));
            prefs.save();
        } else if migrated {
            prefs.save();
        }
    });
}



#[cfg(test)]
mod tests {
    use super::*;

    const LOGIN: &str = "access@example.test";

    fn scope(c: &Client, read_only: bool) {
        c.set_live_session(json!({"accounts": {"team": {"isReadOnly": read_only,
            "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}}}}));
    }

    fn check_message(c: &Client, row: &str, m: Option<&Value>, action: &str, permanent: bool, read_after: bool, target: Option<&str>)
        -> Result<(), &'static str>
    {
        check_selection(c, &[row.into()], |_| m.cloned(), action, permanent, read_after, target)
    }

    #[test]
    fn undo_move_checks_sparse_mailbox_additions_before_the_first_write() {
        let c = Client::fake("https://acl.example.test", "team", &[], |calls| match calls[0][0].as_str().unwrap() {
            "Email/get" => Ok(vec![json!(["Email/get", {"list": [{"id": "m", "mailboxIds": {"target": true}}]}, "0"])]),
            "Mailbox/get" => Ok(vec![json!(["Mailbox/get", {"list": [
                {"id": "target", "myRights": {"mayRemoveItems": true}},
                {"id": "locked/~", "myRights": {"mayAddItems": false}},
                {"id": "writable/~", "myRights": {"mayAddItems": true}}
            ]}, "0"])]),
            method => panic!("Unexpected request {method}"),
        });
        scope(&c, false);
        let locked = crate::jmap::mailbox_path("locked/~");
        let writable = crate::jmap::mailbox_path("writable/~");
        assert!(check_restore(&c, &[("m".into(), json!({&locked: true, "mailboxIds/target": null}))])
            .unwrap_err().contains("restore mail"));
        assert!(check_restore(&c, &[("m".into(), json!({"mailboxIds/target": true}))]).is_err());
        assert!(check_restore(&c, &[("m".into(), json!({writable: true, locked: null, "mailboxIds/target": null}))]).is_ok());
    }

    #[test]
    fn shared_writes_require_the_account_and_every_source_and_destination_right() {
        let c = Client::fake("https://acl.example.test", "own", &[], |_| panic!("ACL preflight must not write"));
        let row = unified::row_id(LOGIN, Some("team"), "message");
        let m = json!({"mailboxIds": {"in": true}});
        let account = Account { email: None, id: "team".into(), name: "Team".into(), error: None, boxes: vec![
            json!({"id": "in", "role": "inbox", "myRights": {"maySetSeen": true, "maySetKeywords": false, "mayRemoveItems": true, "mayDelete": false}}),
            json!({"id": "archive", "role": "archive", "myRights": {"mayAddItems": false}}),
            json!({"id": "trash", "role": "trash", "myRights": {"mayAddItems": true}}),
            json!({"id": "restricted", "myRights": {"mayDelete": true}}),
        ] };
        install("own".into(), LOGIN.into(), vec![account]);
        scope(&c, true);
        assert!(check_message(&c, &row, Some(&m), "read", false, false, None).unwrap_err().contains("read-only"));
        scope(&c, false);
        assert!(check_message(&c, &row, Some(&m), "read", false, false, None).is_ok());
        for action in ["star", "pin", "tag:work", "untag:work", "spam"] {
            assert!(check_message(&c, &row, Some(&m), action, false, false, None).unwrap_err().contains("flags or tags"), "{action}");
        }
        assert!(check_message(&c, &row, Some(&m), "delete", true, false, None).is_ok());
        let restricted = json!({"mailboxIds": {"restricted": true}});
        assert!(check_message(&c, &row, Some(&restricted), "delete", true, false, None).is_err());
        assert!(check_message(&c, &row, Some(&m), "archive", false, false, None).unwrap_err().contains("destination"));
        assert!(check_message(&c, &row, Some(&m), "delete", false, true, None).is_ok());
        assert!(check_message(&c, &row, Some(&m), "movein:ignored", false, false, Some("trash")).is_ok());
        assert!(check_message(&c, &row, Some(&m), "movein:ignored", false, false, Some("archive")).unwrap_err().contains("destination"));
        assert!(check_message(&c, &row, Some(&json!({"mailboxIds": {"in": true, "restricted": true}})), "read", false, false, None).is_err());
        assert!(check_read_filter(&c, LOGIN, "team", &json!({"inMailbox": "in"})).is_ok());
        assert!(check_read_filter(&c, LOGIN, "team", &json!({"operator": "OR", "conditions": [
            {"inMailbox": "in"}, {"inMailbox": "restricted"}]})).is_err());
        assert!(check_read_filter(&c, LOGIN, "team", &json!({"operator": "OR", "conditions": [
            {"inMailbox": "in"}, {"hasKeyword": "$seen"}]})).is_err());
        clear();
    }

    #[test]
    fn mark_all_refuses_an_unwritable_membership_before_the_first_write() {
        let c = Client::fake("https://acl.example.test", "team", &[], |calls| match calls[0][0].as_str().unwrap() {
            "Email/query" => Ok(vec![json!(["Email/query", {"ids": ["m"], "total": 1}, "q"])]),
            "Email/get" => Ok(vec![json!(["Email/get", {"list": [{"id": "m", "mailboxIds": {"in": true, "locked": true}}]}, "0"])]),
            "Mailbox/get" => Ok(vec![json!(["Mailbox/get", {"list": [
                {"id": "in", "myRights": {"maySetSeen": true}}, {"id": "locked", "myRights": {"maySetSeen": false}}
            ]}, "0"])]),
            method => panic!("Unexpected request {method}"),
        });
        scope(&c, false);
        assert!(mark_read_by_query(&c, json!({"inMailbox": "in"})).unwrap_err().contains("read status"));
    }

}
