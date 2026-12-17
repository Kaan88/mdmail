//! Right-click context menus (Bulwark's email/mailbox/calendar/contact/file menus): the rows of
//! the menus that do not depend on what is on screen (groups, confirmations, the composer's
//! editor), the folder lists of the other accounts for "Copy to account" and message drags, the
//! cross-account copy and move, and the server work behind some entries.
use crate::{jmap, mail};
use serde_json::{json, Value};
use std::sync::Arc;

/// One menu row. `kind`: 0 an entry, 1 a separator, 2 a header. An entry whose action starts with
/// "sub:" opens a flyout; "ask:" asks first (`confirm`); "do:" is the confirmed action.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CtxItem {
    pub icon: String,
    pub label: String,
    pub hint: String,
    pub action: String,
    pub kind: i32,
    pub sub: bool,
    pub danger: bool,
    pub enabled: bool,
    pub checked: bool,
    pub color: crate::ui_types::Color,
}

/// A row of a message drag's targets: `kind` 0 an account name, 1 a folder (`id` = login, unit
/// separator, folder id), 2 a note.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DndAcct {
    pub kind: i32,
    pub id: String,
    pub label: String,
    pub depth: i32,
}

// ---- item builders ----
fn it(icon: &str, label: &str, hint: &str, action: &str) -> CtxItem {
    CtxItem { icon: icon.into(), label: label.into(), hint: hint.into(), action: action.into(), enabled: true, ..Default::default() }
}
fn sub(icon: &str, label: &str, action: &str) -> CtxItem { CtxItem { sub: true, ..it(icon, label, "", action) } }
fn danger(icon: &str, label: &str, hint: &str, action: &str) -> CtxItem { CtxItem { danger: true, ..it(icon, label, hint, action) } }
fn off(mut i: CtxItem, enabled: bool) -> CtxItem { i.enabled = enabled; i }
fn sep() -> CtxItem { CtxItem { kind: 1, ..it("", "", "", "") } }
fn header(label: &str) -> CtxItem { CtxItem { kind: 2, ..it("", label, "", "") } }

const G_REPLY: &str = "\u{E97A}";
const G_REPLY_ALL: &str = "\u{EE35}";
const G_FORWARD: &str = "\u{E72D}";
const G_ARCHIVE: &str = "\u{E7B8}";
const G_DELETE: &str = "\u{E74D}";
const G_MOVE: &str = "\u{E8DE}";
const G_READ: &str = "\u{E8C3}";
const G_UNREAD: &str = "\u{E715}";
const G_STAR: &str = "\u{E734}";
const G_STARRED: &str = "\u{E735}";
const G_TAG: &str = "\u{E8EC}";
const G_SPAM: &str = "\u{E8F8}";
const G_MORE: &str = "\u{E712}";
const G_OPEN: &str = "\u{E8A7}";
const G_DOWNLOAD: &str = "\u{E896}";
const G_COPY: &str = "\u{E8C8}";
const G_SEARCH: &str = "\u{E721}";
#[allow(dead_code)]
const G_ADD: &str = "\u{E710}";
const G_RENAME: &str = "\u{E8AC}";
const G_NEW_FOLDER: &str = "\u{E8F4}";
const G_REFRESH: &str = "\u{E72C}";
const G_CALENDAR: &str = "\u{E787}";
const G_CONTACT: &str = "\u{E77B}";
const G_ADD_CONTACT: &str = "\u{E8FA}";
const G_CHECK: &str = "\u{E73E}";
const G_TASK: &str = "\u{E9D5}";
const G_EDIT: &str = "\u{E70F}";
const G_DUP: &str = "\u{E8C8}";
const G_EYE: &str = "\u{E7B3}";
const G_EMPTY: &str = "\u{E894}";
const G_SELECT_ALL: &str = "\u{E8B3}";
const G_UPLOAD: &str = "\u{E898}";
const G_SETTINGS: &str = "\u{E713}";
const G_MAYBE: &str = "\u{E9CE}";
const G_CANCEL: &str = "\u{E711}";
const G_CLOCK: &str = "\u{E823}";
const G_COLOR: &str = "\u{E790}";
const G_UP: &str = "\u{E74A}";
const G_DOWN: &str = "\u{E74B}";
const G_ERASE: &str = "\u{E75C}";
const G_GROUP: &str = "\u{E716}";
const G_SHARE: &str = "\u{E72D}";
const G_CUT: &str = "\u{E8C6}";
const G_PASTE: &str = "\u{E77F}";
const G_HOME: &str = "\u{E80F}";
const G_FOLDER: &str = "\u{E8B7}";
const G_DEFAULT: &str = "\u{E735}";

/// Row heights of a menu (entry, separator, header), for its height and a flyout's position.
fn row_h(i: &CtxItem) -> f32 { match i.kind { 1 => 9.0, 2 => 24.0, _ => 30.0 } }

/// A menu's height: its rows and the padding.
pub fn menu_height(items: &[CtxItem]) -> f32 { items.iter().map(row_h).sum::<f32>() + 10.0 }

fn kw(m: &Option<Value>, k: &str) -> bool { m.as_ref().is_some_and(|m| m["keywords"][k].as_bool() == Some(true)) }

/// First address of "Name <a@b>, ..." or a bare address.
fn first_addr(s: &str) -> String {
    jmap::parse_addresses(s).first().and_then(|a| a["email"].as_str().map(String::from)).unwrap_or_else(|| s.trim().to_string())
}

/// A settings row key that names a calendar / address book on the management pages: (is book, id).
fn coll_id(key: &str) -> Option<(bool, String)> {
    for (p, book) in [("calset:", false), ("bookset:", true)] { if let Some(id) = key.strip_prefix(p) { return Some((book, id.into())); } }
    let (book, rest) = if let Some(r) = key.strip_prefix("server.cal.") { (false, r) } else { (true, key.strip_prefix("server.book.")?) };
    let (_, id) = rest.split_once(':')?;
    Some((book, id.into()))
}

fn group_items() -> Vec<CtxItem> {
    vec![
        it(G_OPEN, "Open", "", "open"),
        it(G_RENAME, "Rename group", "", "rename"),
        sub(G_UNREAD, "Send email to group", "sub:group-mail"),
        sep(),
        danger(G_DELETE, "Delete group", "", "ask:delete"),
    ]
}

/// The question for an "ask:" entry of a `kind` menu on `id` (the confirmation's danger row).
pub fn confirm_label(kind: &str, action: &str, id: &str) -> &'static str {
    match (kind, action) {
        ("folder", "empty") => "Delete all messages permanently",
        ("folder", _) => "Delete this folder",
        ("cal", _) => "Delete calendar and its events",
        // a file outside the trash only moves there; trashed and shared items go for good
        ("file", _) if !crate::files::is_trashed(id) && !crate::files::is_shared(id) => "Move to trash",
        ("file", _) => "Delete for good",
        ("files-bg", "empty-trash") => "Delete everything in the trash",
        ("calset", "clear") => "Delete every event in this calendar",
        ("calset", _) => "Delete calendar and its events",
        ("bookset", _) | ("ct-book", _) => "Delete address book and its contacts",
        ("group", _) => "Delete group",
        ("tag", _) => "Delete this tag (messages keep it)",
        ("mail", _) => "Delete selected messages",
        _ => "Delete",
    }
}

fn confirm(label: &str, action: &str) -> Vec<CtxItem> {
    vec![header("Are you sure?"), danger(G_DELETE, label, "", action), it("\u{E711}", "Cancel", "Esc", "")]
}

/// Folders of the other signed-in accounts, loaded in the background when a message menu opens
/// (or a message drag starts): one load per login at a time, a failed load is shown as failed.
static ACCT_FOLDERS: std::sync::Mutex<Option<crate::copymsg::FolderCache>> = std::sync::Mutex::new(None);

fn with_cache<R>(f: impl FnOnce(&mut crate::copymsg::FolderCache) -> R) -> R {
    f(ACCT_FOLDERS.lock().unwrap().get_or_insert_with(Default::default))
}

/// A login's folders changed (its folder list was re-read, a push said so, a copy or move filed
/// into it): forget what was loaded, the next menu loads it again.
pub fn folders_changed(login: &str) { with_cache(|c| c.invalidate(login)); }

/// The login a list row belongs to.
fn row_login(id: &str) -> String { mail::owner(id).unwrap_or_else(crate::unified::active_user) }

/// The connected logins a message of `from` can be copied to (Bulwark lists the accounts it has
/// a client for; one that is not connected has nothing to copy into).
fn other_logins(from: &str) -> Vec<String> {
    crate::oauth::login_keys().into_iter()
        .filter(|l| l != from && crate::unified::cached(l).is_some()).collect()
}

/// Load the folders of the accounts `ids` could be copied to (the menu or drag of those rows).
pub fn prefetch_copy_targets(ids: &[String]) {
    let from = ids.first().map(|i| row_login(i)).unwrap_or_default();
    for login in other_logins(&from) { load_folders(login); }
}

/// Load `login`'s folders unless that is running or done. When the account's folders changed
/// while it ran, its answer is dropped and a new load starts at once.
pub fn load_folders(login: String) {
    let Some(gen) = with_cache(|c| c.begin(&login)) else { return };
    std::thread::spawn(move || {
        let res = crate::unified::cached(&login).ok_or_else(|| "The account is not connected.".to_string())
            .and_then(|c| crate::unified::mailboxes_of(&c, &c.account))
            .map(|list| crate::copymsg::folder_choices(&list));
        let taken = with_cache(|c| c.finish(&login, gen, res));
        if !taken { load_folders(login); }
    });
}

/// The flyout: every other connected account with its folders.
pub fn copy_items(from: &str) -> Vec<CtxItem> {
    use crate::copymsg::Slot;
    let mut v = vec![];
    for login in other_logins(from) {
        if !v.is_empty() { v.push(sep()); }
        v.push(header(&crate::oauth::login_label(&login)));
        match with_cache(|c| c.slot(&login).cloned()) {
            Some(Slot::Ready(list)) if !list.is_empty() => for (id, name, depth) in list {
                v.push(it(G_FOLDER, &format!("{}{name}", "   ".repeat(depth)), "", &format!("copyacct:{login}\u{1f}{id}")));
            },
            Some(Slot::Ready(_)) => v.push(off(it("", "No folders", "", ""), false)),
            Some(Slot::Failed(_)) => v.push(off(it("", "Could not load folders", "Reopen to retry", ""), false)),
            Some(Slot::Loading) | None => v.push(off(it("", "Loading folders…", "", ""), false)),
        }
    }
    if v.is_empty() { v.push(off(it("", "No other accounts", "", ""), false)); }
    v
}

/// Targets of a message drag: the other connected accounts' folders (Bulwark's sidebar shows every
/// account's folders; dropping on one of another account moves the message there).
/// Rows: kind 0 account name, 1 folder (id = login, unit separator, folder id), 2 a note.
pub fn drag_rows(from: &str) -> Vec<DndAcct> {
    use crate::copymsg::Slot;
    let row = |kind: i32, id: String, label: String, depth: i32| DndAcct { kind, id, label, depth };
    let mut v = vec![];
    for login in other_logins(from) {
        v.push(row(0, String::new(), login.clone(), 0));
        match with_cache(|c| c.slot(&login).cloned()) {
            Some(Slot::Ready(list)) if !list.is_empty() => for (id, name, depth) in list {
                v.push(row(1, format!("{login}\u{1f}{id}"), name, depth as i32));
            },
            Some(Slot::Ready(_)) => v.push(row(2, String::new(), "No folders".into(), 0)),
            Some(Slot::Failed(_)) => v.push(row(2, String::new(), "Could not load folders".into(), 0)),
            Some(Slot::Loading) | None => v.push(row(2, String::new(), "Loading folders…".into(), 0)),
        }
    }
    v
}

/// The path of the folder a drop on `spec` ("login", unit separator, folder id) lands in, for the toast.
pub fn drop_path(spec: &str) -> String {
    use crate::copymsg::Slot;
    let (login, mailbox) = spec.split_once('\u{1f}').unwrap_or((spec, ""));
    let path = match with_cache(|c| c.slot(login).cloned()) {
        Some(Slot::Ready(list)) => crate::copymsg::path_of(&list, mailbox),
        _ => None,
    };
    // the folders were forgotten meanwhile (a push): name the account rather than nothing
    path.filter(|p| !p.is_empty()).unwrap_or_else(|| login.to_string())
}

/// A copy or move of messages into a folder of another account, ready to run.
pub struct Transfer {
    clients: std::collections::HashMap<String, Arc<jmap::Client>>,
    /// (row id, login, message id, shared account)
    rows: Vec<(String, String, String, Option<String>)>,
    dest_login: String,
    mailbox: String,
    path: String,
    keep_original: bool,
}

/// What a transfer did: the toast, the list rows that moved away, and the logins whose folders
/// and counts are to be read again (`folders_changed` for each, then reload).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moved {
    pub toast: String,
    pub moved_rows: Vec<String>,
    pub touched: Vec<String>,
}

/// Copy (`keep_original`) or move `ids` into folder `spec` ("login", unit separator, mailbox id)
/// of another account (Bulwark crossAccountMoveEmails). Resolves the rows and their accounts
/// (`active`: the open account's client); `Transfer::run` then does the work.
pub fn prepare_transfer(active: Option<Arc<jmap::Client>>, ids: &[String], spec: &str, keep_original: bool) -> Option<Transfer> {
    let (dest_login, mailbox) = spec.split_once('\u{1f}')?;
    let (dest_login, mailbox) = (dest_login.to_string(), mailbox.to_string());
    let path = drop_path(spec);
    let active_login = crate::unified::active_user();
    let mut clients: std::collections::HashMap<String, Arc<jmap::Client>> = Default::default();
    for id in ids {
        let l = row_login(id);
        let c = if l == active_login { active.clone() } else { crate::unified::cached(&l) };
        if let Some(c) = c { clients.entry(l).or_insert(c); }
    }
    let rows: Vec<(String, String, String, Option<String>)> = ids.iter().map(|i| (i.clone(), row_login(i), crate::unified::real_id(i).to_string(), mail::shared_account(i))).collect();
    Some(Transfer { clients, rows, dest_login, mailbox, path, keep_original })
}

impl Transfer {
    /// Run the copy or move (blocking). A move removes each source message only after its copy
    /// is confirmed.
    pub fn run(self) -> Moved {
        let Transfer { clients, rows, dest_login, mailbox, path, keep_original } = self;
        let mut touched: Vec<String> = vec![dest_login.clone()];
        let mut moved_rows: Vec<String> = vec![];
        let msg = (|| {
            let dst = crate::unified::cached(&dest_login).ok_or("The other account is not connected.")?;
            let items: Vec<(String, crate::copymsg::Place)> = rows.iter().map(|(_, login, id, shared)| {
                let account = shared.clone().or_else(|| clients.get(login).map(|c| c.account.clone())).unwrap_or_default();
                (id.clone(), crate::copymsg::Place { login: login.clone(), account })
            }).collect();
            let dest = crate::copymsg::Dest { place: crate::copymsg::Place { login: dest_login.clone(), account: dst.account.clone() }, mailbox };
            let side = |l: &str| clients.get(l).map(|c| c.as_ref() as &dyn crate::copymsg::Side);
            // one run per source place: an id is only unique within its account, so what moved is
            // matched to its rows within that place
            let mut places: Vec<crate::copymsg::Place> = vec![];
            for (_, p) in &items { if !places.contains(p) { places.push(p.clone()); } }
            let mut rep = crate::copymsg::Report::default();
            for place in places {
                let group: Vec<(String, crate::copymsg::Place)> = items.iter().filter(|(_, p)| *p == place).cloned().collect();
                let plan = crate::copymsg::plan(&group, &dest.place);
                let r = crate::copymsg::run(&plan, &dest, dst.as_ref(), &side, keep_original);
                if !keep_original {
                    let moved: Vec<String> = rows.iter().zip(&items)
                        .filter(|(row, (id, p))| *p == place && r.copied.contains(id) && !r.failed.iter().any(|f| f.0 == *id) && row.1 == place.login)
                        .map(|(row, _)| row.0.clone()).collect();
                    touched.extend(moved.iter().map(|_| place.login.clone()));
                    moved_rows.extend(moved);
                }
                rep.copied.extend(r.copied);
                rep.failed.extend(r.failed);
            }
            Ok::<String, String>(if keep_original { crate::copymsg::summary(&rep, true) } else { crate::copymsg::move_toast(&rep, &path) })
        })().unwrap_or_else(|e: String| format!("Could not {}: {e}", if keep_original { "copy" } else { "move" }));
        touched.sort();
        touched.dedup();
        Moved { toast: msg, moved_rows, touched }
    }
}

pub fn hex_color(h: &str) -> crate::ui_types::Color {
    let n = u32::from_str_radix(h.trim_start_matches('#'), 16).unwrap_or(0x3b82f6);
    crate::ui_types::Color::from_rgb_u8((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

/// Mark the unread messages `filter` finds as read, in batches of maxObjectsInSet: how many
/// were marked. Each round asks for the unread ones only, and the rounds stop after as many as
/// the first round's total needs (plus one), so a server that keeps answering cannot loop it.
pub fn mark_read_by_query(c: &jmap::Client, filter: Value) -> Result<usize, String> {
    if crate::gsearch::empty_mail_scope(&filter) { return Ok(0); }
    let filter = json!({"operator": "AND", "conditions": [filter, {"notKeyword": "$seen"}]});
    let mut n = 0;
    let mut rounds: Option<usize> = None;
    loop {
        let q = c.call(json!([["Email/query", {"accountId": c.account, "filter": filter.clone(), "limit": c.max_set(), "calculateTotal": true}, "q"]]))?;
        let ids: Vec<String> = q[0][1]["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if ids.is_empty() { return Ok(n); }
        let left = rounds.get_or_insert_with(|| {
            let total = q[0][1]["total"].as_u64().map(|t| t as usize).unwrap_or(ids.len());
            total.div_ceil(c.max_set()) + 1
        });
        if *left == 0 { return Ok(n); }
        *left -= 1;
        let (ok, bad) = c.set_keyword(&ids, "$seen", true)?;
        if !bad.is_empty() { return Err(bad.join("; ")); }
        if ok == 0 { return Ok(n); }
        n += ok;
    }
}

/// Delete every event of calendar `cid` (the calendar settings' "Clear").
pub fn clear_calendar(c: &jmap::Client, cid: &str) -> Result<(), String> {
    let acc = c.account_for("urn:ietf:params:jmap:calendars");
    loop {
        let q = c.call(json!([["CalendarEvent/query", {"accountId": acc, "filter": {"inCalendar": cid}, "limit": c.max_set()}, "q"]]))?;
        let ids = q[0][1]["ids"].as_array().cloned().unwrap_or_default();
        if ids.is_empty() { return Ok(()); }
        let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "destroy": ids}, "d"]]))?;
        if r[0][1]["destroyed"].as_array().is_none_or(|a| a.is_empty()) { return Err("The server deleted nothing".into()); }
    }
}

/// Move calendar `id` one place up or down in `order`: the Calendar/set update of every
/// sortOrder, None at either end.
pub fn reorder_update(order: &[String], id: &str, up: bool) -> Option<Value> {
    let mut order = order.to_vec();
    let i = order.iter().position(|x| x == id)?;
    let j = if up { i.wrapping_sub(1) } else { i + 1 };
    if j >= order.len() { return None; }
    order.swap(i, j);
    let upd: serde_json::Map<String, Value> = order.iter().enumerate().map(|(n, x)| (x.clone(), json!({"sortOrder": n}))).collect();
    Some(Value::Object(upd))
}

/// The consequences of a role change, including displaced roles and consent that will reset.
pub fn role_confirm_label(list: &[Value], fid: &str, role: Option<&str>, account: &str, consent: &crate::retention::Consent) -> Option<String> {
    use crate::folders::{role_name, role_of};
    if !crate::folders::role_needs_confirm(list, fid, role) { return None; }
    // the folders named by their paths, so the question says which ones change (review S5)
    let path = |id: &str| crate::folders::display_path(list, id).map_or_else(|| "this folder".to_string(), |p| format!("\u{201c}{p}\u{201d}"));
    let previous_holder = role.and_then(|role| list.iter().find(|m| m["id"] != fid && m["role"].as_str() == Some(role)))
        .and_then(|m| m["id"].as_str());
    let here = path(fid);
    let mut text = match (role_of(list, fid), role) {
        (Some(old), Some(new)) => format!("Replace the {} role with {} on {here}.", role_name(old), role_name(new)),
        (Some(old), None) => format!("Remove the {} role from {here}.", role_name(old)),
        (None, Some(new)) if previous_holder.is_some() => format!("Move the {} role to {here}.", role_name(new)),
        (None, Some(new)) => format!("Give {here} the {} role.", role_name(new)),
        (None, None) => return None,
    };
    if let (Some(role), Some(holder)) = (role, previous_holder) {
        text.push_str(&format!("\n{} will lose the {} role.", path(holder), role_name(role)));
    }
    for role in crate::folders::changed_retention_roles(list, fid, role) {
        if let Some(days) = consent.get(&crate::retention::consent_key(account, role)) {
            let unit = if *days == 1 { "day" } else { "days" };
            text.push_str(&format!("\n{} retention will turn off.\nIf re-enabled, messages in that folder will be\ndeleted after {days} {unit}.", role_name(role)));
        }
    }
    Some(text)
}

/// Add folder `fid` to the end of the favourites or take it out (toggleFavoriteFolder). False
/// when the favourites are full (`folders::MAX_FAVOURITES`) and nothing changed.
pub fn toggle_pin(fid: &str) -> bool {
    let pin = !mail::is_pinned(fid);
    let key = mail::pin_key_of(fid);
    let full = crate::folders::decode_pinned(crate::settings::Settings::load().prefs.get(crate::folders::KEY_PINNED)).len() >= crate::folders::MAX_FAVOURITES;
    if pin && full { return false; }
    crate::settings::update_pref(crate::folders::KEY_PINNED, |v| crate::folders::encode_pin(v, &key, pin));
    true
}

/// Mute or unmute new-mail notifications of folder `fid`: the toast.
pub fn toggle_mute(fid: &str) -> &'static str {
    let account = mail::folder_scope();
    let mut muted = false;
    crate::settings::update_pref(crate::folders::KEY_MUTES, |v| {
        let mut m = crate::folders::Mutes::decode(v);
        muted = !m.muted(&account, fid);
        m.set_muted(&account, fid, muted);
        m.encode()
    });
    if muted { "New mail in this folder stays quiet" } else { "Notifications back on for this folder" }
}

/// Folder `fid`'s unread count mode ("fcount:" entries).
pub fn set_count_mode(fid: &str, mode: &str) {
    let scope = mail::folder_scope();
    if scope.is_empty() { return; }
    let mode = crate::folders::CountMode::parse(mode);
    crate::settings::update_pref(crate::folders::KEY_COUNT_MODES, |v| {
        let map = crate::folders::encode_count_mode(crate::folders::appearance_map(v, &scope), fid, mode);
        crate::folders::with_appearance_map(v, &scope, map)
    });
}

/// Folder `fid`'s icon ("ficon:" entries; "default" for none).
pub fn set_icon(fid: &str, icon: &str) {
    let scope = mail::folder_scope();
    if scope.is_empty() { return; }
    let icon = Some(icon).filter(|n| *n != "default");
    crate::settings::update_pref(crate::folders::KEY_ICONS, |v| {
        let map = crate::folders::encode_icon(crate::folders::appearance_map(v, &scope), fid, icon);
        crate::folders::with_appearance_map(v, &scope, map)
    });
}

// ---- the composer's editor (Bulwark: composer-selection-menu plus the browser's own editing menu)

/// Right-click menu of the rich-text editor: spelling, clipboard, formatting, link, table, image, AI.
/// `ai_hidden`: the AI assistant is off.
pub fn rte_items(c: &crate::rte::CtxInfo, ai_hidden: bool) -> Vec<CtxItem> {
    let mut v = vec![];
    if let Some((word, sugg)) = &c.spell {
        if sugg.is_empty() { v.push(off(it("", "No suggestions", "", ""), false)); }
        for s in sugg.iter().take(5) { v.push(it("", s, "", &format!("spell:{s}"))); }
        v.push(it(G_ADD, &format!("Add \u{201C}{word}\u{201D} to dictionary"), "", "spell-add"));
        v.push(it("", "Ignore", "", "spell-ignore"));
        v.push(sep());
    }
    v.extend([
        off(it(G_CUT, "Cut", "Ctrl+X", "cut"), c.has_sel),
        off(it(G_COPY, "Copy", "Ctrl+C", "copy"), c.has_sel),
        it(G_PASTE, "Paste", "Ctrl+V", "paste"),
        it(G_PASTE, "Paste as plain text", "Ctrl+Shift+V", "paste-plain"),
        sep(),
        it(G_SELECT_ALL, "Select all", "Ctrl+A", "select-all"),
        sep(),
        sub("\u{E8D2}", "Format", "sub:rte-format"),
        sub("\u{E8E4}", "Paragraph", "sub:rte-para"),
    ]);
    if c.in_table { v.push(sub("\u{E80A}", "Table", "sub:rte-table")); }
    v.push(sep());
    match &c.link {
        Some(_) => v.extend([
            it(G_EDIT, "Edit link\u{2026}", "Ctrl+K", "link"),
            it(G_OPEN, "Open link", "", "link-open"),
            it(G_COPY, "Copy link address", "", "copy-link"),
            it("\u{E711}", "Remove link", "", "link-remove"),
        ]),
        None => v.push(off(it("\u{E71B}", "Insert link\u{2026}", "Ctrl+K", "link"), !c.image)),
    }
    if c.image {
        v.push(sep());
        v.push(it("\u{E9A6}", "Original image size", "", "image-size:0"));
        v.push(it("\u{E9A6}", "Small (240 px)", "", "image-size:240"));
        v.push(it("\u{E9A6}", "Medium (480 px)", "", "image-size:480"));
    }
    if !ai_hidden {
        v.push(sep());
        v.push(sub("\u{E945}", if c.has_sel { "Rewrite selection with AI" } else { "Rewrite with AI" }, "sub:rte-ai"));
    }
    v.push(sep());
    v.push(off(it("\u{E7A7}", "Undo", "Ctrl+Z", "undo"), c.can_undo));
    v.push(off(it("\u{E7A6}", "Redo", "Ctrl+Y", "redo"), c.can_redo));
    v
}

/// A flyout of the editor's menu.
pub fn rte_sub(which: &str, c: &crate::rte::CtxInfo, ai_busy: bool) -> Vec<CtxItem> {
    let chk = |mut i: CtxItem, on: bool| { i.checked = on; i };
    match which {
        "rte-format" => vec![
            chk(it("", "Bold", "Ctrl+B", "bold"), c.bold),
            chk(it("", "Italic", "Ctrl+I", "italic"), c.italic),
            chk(it("", "Underline", "Ctrl+U", "underline"), c.underline),
            chk(it("", "Strikethrough", "Ctrl+Shift+S", "strike"), c.strike),
            chk(it("\u{E943}", "Inline code", "Ctrl+E", "code-inline"), c.code),
            chk(it("\u{E7E6}", "Highlight", "Ctrl+Shift+H", "highlight"), c.highlight),
            sep(),
            it(G_ERASE, "Clear formatting", "Ctrl+\\", "clear"),
        ],
        "rte-para" => vec![
            chk(it("", "Normal text", "Ctrl+Alt+0", "para"), c.block == "p"),
            chk(it("", "Heading 1", "Ctrl+Alt+1", "h1"), c.block == "h1"),
            chk(it("", "Heading 2", "Ctrl+Alt+2", "h2"), c.block == "h2"),
            chk(it("", "Heading 3", "Ctrl+Alt+3", "h3"), c.block == "h3"),
            sep(),
            chk(it("\u{E8FD}", "Bulleted list", "Ctrl+Shift+8", "bullet"), c.block == "bullet"),
            chk(it("", "Numbered list", "Ctrl+Shift+7", "numbered"), c.block == "ordered"),
            chk(it("", "Quote", "Ctrl+Shift+B", "quote"), c.block == "quote"),
            chk(it("\u{E943}", "Code block", "Ctrl+Alt+C", "code"), c.block == "code"),
            sep(),
            chk(it("\u{E8E4}", "Align left", "Ctrl+Shift+L", "align:left"), c.align == "left"),
            chk(it("\u{E8E3}", "Center", "Ctrl+Shift+E", "align:center"), c.align == "center"),
            chk(it("\u{E8E2}", "Align right", "Ctrl+Shift+R", "align:right"), c.align == "right"),
            chk(it("", "Justify", "Ctrl+Shift+J", "align:justify"), c.align == "justify"),
        ],
        "rte-table" => vec![
            it("", "Add row above", "", "table-op:row-above"),
            it("", "Add row below", "", "table-op:row-below"),
            it("", "Add column left", "", "table-op:col-left"),
            it("", "Add column right", "", "table-op:col-right"),
            sep(),
            it("", "Delete row", "", "table-op:del-row"),
            it("", "Delete column", "", "table-op:del-col"),
            it("", "Toggle header row", "", "table-op:header"),
            sep(),
            danger(G_DELETE, "Delete table", "", "table-op:del-table"),
        ],
        "rte-ai" => ["Improve", "Shorten", "Formal", "Casual", "Fix spelling", "Translate"].iter()
            .map(|a| off(it("", a, "", &format!("ai:{a}")), !ai_busy)).collect(),
        _ => vec![],
    }
}
