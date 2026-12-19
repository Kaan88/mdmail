//! Files app: JMAP File Storage (FileNode). Handles both Stalwart 0.16 (`nodeType`, `type`)
//! and 1.0 / draft 18 (`@type`, `mediaType`) shapes, like Bulwark. Browse, breadcrumb,
//! upload, download/open, new folder, rename, delete; sidebar (My files tree, Favorites,
//! Recent); star, move, cut/copy/paste,
//! duplicate (Bulwark files-sidebar / file-browser).
//!
//! Nodes of every account with the filenode capability are listed; a node is addressed by
//! its key: the bare id in the primary account, `account|id` in another (shared) one.
use crate::jmap::Client;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(crate) const CAP: &str = "urn:ietf:params:jmap:filenode";

#[derive(Default)]
struct State {
    login: String,
    nodes: Vec<Value>,
    cwd: String,
    draft18: bool,
    rename: Option<String>,
    primary: String,
    /// Folders open in the sidebar tree (keys).
    expanded: HashSet<String>,
    /// Cut or copied keys, and whether it was a cut.
    clipboard: Option<(Vec<String>, bool)>,
}

thread_local! { static ST: RefCell<State> = RefCell::new(State::default()); }

pub fn bind_view(login: &str) { ST.with(|s| s.borrow_mut().login = login.into()); }

pub fn view_login() -> String { ST.with(|s| s.borrow().login.clone()) }

pub const PROPS: [&str; 12] = ["id", "parentId", "name", "type", "blobId", "size", "created", "modified", "nodeType", "@type", "mediaType", "myRights"];

pub(crate) fn is_dir(n: &Value) -> bool {
    match n["nodeType"].as_str().or(n["@type"].as_str().map(|t| match t { "Directory" => "directory", "File" => "file", _ => "other" })) {
        Some("directory") => true,
        Some(_) => false,
        None => n["blobId"].is_null(),
    }
}

pub(crate) fn mime(n: &Value) -> String {
    n["type"].as_str().or(n["mediaType"].as_str()).unwrap_or("application/octet-stream").to_string()
}

pub(crate) fn key(n: &Value) -> String { n["_key"].as_str().unwrap_or("").to_string() }

fn reserved_sync_file(n: &Value) -> bool {
    n["parentId"].is_null() && !is_dir(n) && n["name"] == crate::device_sync::FILE_NAME
}
pub(crate) fn acc_of(n: &Value) -> String { n["_acc"].as_str().unwrap_or("").to_string() }
pub(crate) fn raw_id(n: &Value) -> String { n["id"].as_str().unwrap_or("").to_string() }
fn shared(n: &Value) -> bool { n["_shared"] == true }

/// The key of a node's parent (empty for a root).
pub(crate) fn parent_key(n: &Value) -> String {
    match n["parentId"].as_str() {
        None | Some("") => String::new(),
        Some(p) if shared(n) => format!("{}|{p}", acc_of(n)),
        Some(p) => p.to_string(),
    }
}

/// The nodes indexed by their parent key ("" for roots) and by their own key, in one pass (O(n)).
/// Rendering reads each folder's children and each key straight out of this instead of rescanning
/// the whole list, so the tree is O(n) rather than O(n²).
#[derive(Default, Debug)]
pub struct NodeIndex {
    pub by_parent: HashMap<String, Vec<usize>>,
    pub by_key: HashMap<String, usize>,
}

/// Build the parent/children and key indexes over `nodes`.
pub fn index(nodes: &[Value]) -> NodeIndex {
    let mut ix = NodeIndex::default();
    for (i, n) in nodes.iter().enumerate() {
        ix.by_key.insert(key(n), i);
        ix.by_parent.entry(parent_key(n)).or_default().push(i);
    }
    ix
}

/// One directory of the "My files" sidebar tree.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeNode {
    pub key: String,
    pub name: String,
    pub depth: i32,
    pub has_kids: bool,
    pub open: bool,
}

/// The "My files" directory tree (depth-first, name-sorted at each level; the trash folder and
/// shared drives are left out), walked from the parent index in O(n) rather than rescanning the
/// nodes per level.
pub fn dir_tree(nodes: &[Value], ix: &NodeIndex, expanded: &HashSet<String>) -> Vec<TreeNode> {
    fn walk(nodes: &[Value], ix: &NodeIndex, expanded: &HashSet<String>, parent: &str, depth: i32, out: &mut Vec<TreeNode>) {
        let mut kids: Vec<&Value> = ix.by_parent.get(parent).map(|idx| idx.iter().map(|&i| &nodes[i]).collect()).unwrap_or_default();
        kids.retain(|n| !shared(n) && is_dir(n) && !(parent.is_empty() && n["name"] == TRASH_NAME));
        kids.sort_by_key(|n| n["name"].as_str().unwrap_or("").to_lowercase());
        for n in kids {
            let k = key(n);
            let has_kids = ix.by_parent.get(&k).is_some_and(|idx| idx.iter().any(|&i| is_dir(&nodes[i])));
            let open = expanded.contains(&k);
            out.push(TreeNode { key: k.clone(), name: n["name"].as_str().unwrap_or("").to_string(), depth, has_kids, open });
            if open { walk(nodes, ix, expanded, &k, depth + 1, out); }
        }
    }
    let mut out = vec![];
    walk(nodes, ix, expanded, "", 1, &mut out);
    out
}

/// The Files flows of src/files_x.rs read the view through these: every node (borrowed,
/// never copied on the UI thread), the folder on screen, whether nodes are created in the
/// draft-18 shape.
pub(crate) fn with_nodes<R>(f: impl FnOnce(&[Value]) -> R) -> R { ST.with(|s| f(&s.borrow().nodes)) }
pub(crate) fn cwd() -> String { ST.with(|s| s.borrow().cwd.clone()) }
pub(crate) fn draft18() -> bool { ST.with(|s| s.borrow().draft18) }

/// The nodes listed in folder `k` (not the trash and what is in it), in node order: the pure form
/// of [`children`], read through the parent index instead of rescanning the whole list.
pub fn children_in<'a>(nodes: &'a [Value], ix: &NodeIndex, k: &str, hidden: &HashSet<String>) -> Vec<&'a Value> {
    ix.by_parent.get(k).map(|idx| idx.iter().map(|&i| &nodes[i])
        .filter(|n| (!k.is_empty() || !shared(n)) && !hidden.contains(&key(n)))
        .collect()).unwrap_or_default()
}

/// The nodes listed in folder `k` (not the trash and what is in it).
pub(crate) fn children(k: &str) -> Vec<Value> {
    ST.with(|s| {
        let s = s.borrow();
        let hidden = trash_subtree(&s);
        let ix = index(&s.nodes);
        children_in(&s.nodes, &ix, k, &hidden).into_iter().cloned().collect()
    })
}

pub(crate) fn node(k: &str) -> Option<Value> { ST.with(|s| s.borrow().nodes.iter().find(|n| key(n) == k).cloned()) }

// ---------------- trash (Bulwark lib/files-trash.ts) ----------------
//
// Stalwart keeps no deleted FileNodes, so the trash is a folder the app manages: `.Trash` at
// the root of the user's own drive, hidden from every listing. Each delete puts its items in a
// folder of its own inside it, named `<ms since epoch>~<parent id>`, so Restore knows where
// they came from and two deleted files of the same name never clash.

pub const TRASH_NAME: &str = ".Trash";
/// The trash as a place in the Files view (no JMAP id contains "*").
pub const TRASH_LOC: &str = "*trash";

/// The name of the folder one delete's items go into.
pub fn trash_batch_name(parent: Option<&str>, deleted_ms: i64) -> String { format!("{deleted_ms}~{}", parent.unwrap_or("")) }

/// When a batch was deleted (ms) and from which folder (None: the root); None for other names.
pub fn parse_trash_batch(name: &str) -> Option<(i64, Option<String>)> {
    let (ms, parent) = name.split_once('~')?;
    if ms.len() < 10 || !ms.bytes().all(|b| b.is_ascii_digit()) { return None; }
    if !parent.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') { return None; }
    Some((ms.parse().ok()?, (!parent.is_empty()).then(|| parent.to_string())))
}

fn trash_folder(s: &State) -> Option<&Value> {
    s.nodes.iter().find(|n| !shared(n) && parent_key(n).is_empty() && is_dir(n) && n["name"] == TRASH_NAME)
}

/// The trash folder and everything in it (keys), kept out of normal listings.
fn trash_subtree(s: &State) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Some(t) = trash_folder(s) else { return ids };
    ids.insert(key(t));
    loop {
        let before = ids.len();
        for n in &s.nodes { if ids.contains(&parent_key(n)) { ids.insert(key(n)); } }
        if ids.len() == before { return ids; }
    }
}

/// The keys of everything the trash holds, whatever the screen's filters hide.
pub fn trashed_keys() -> Vec<String> { ST.with(|s| trashed_items(&s.borrow()).iter().map(|t| key(&t.0)).collect()) }

/// What the trash holds: (item, its batch key if any, deleted at ms, the folder it came from).
fn trashed_items(s: &State) -> Vec<(Value, Option<String>, Option<i64>, Option<String>)> {
    let Some(t) = trash_folder(s) else { return vec![] };
    let tk = key(t);
    let mut out = vec![];
    for child in s.nodes.iter().filter(|n| parent_key(n) == tk) {
        match is_dir(child).then(|| parse_trash_batch(child["name"].as_str().unwrap_or(""))).flatten() {
            Some((ms, from)) => {
                let bk = key(child);
                for n in s.nodes.iter().filter(|n| parent_key(n) == bk) { out.push((n.clone(), Some(bk.clone()), Some(ms), from.clone())); }
            }
            None => out.push((child.clone(), None, None, None)),
        }
    }
    out
}

/// Whether a node sits in the trash (an item of it, not the trash folder itself).
pub fn is_shared(k: &str) -> bool { node(k).is_some_and(|n| shared(&n)) }

pub fn is_trashed(k: &str) -> bool { ST.with(|s| { let s = s.borrow(); trash_subtree(&s).contains(k) && trash_folder(&s).is_none_or(|t| key(t) != k) }) }

/// A name not taken among `used` (Bulwark getUniqueName: "name (2).ext").
pub fn unique_name(name: &str, used: &HashSet<String>) -> String {
    if !used.contains(name) { return name.to_string(); }
    let (stem, ext) = match name.rfind('.') { Some(i) if i > 0 => (&name[..i], &name[i..]), _ => (name, "") };
    (2..).map(|i| format!("{stem} ({i}){ext}")).find(|n| !used.contains(n)).unwrap()
}

/// Favourites and recent files live on this device (Bulwark: files-favorites / files-recent-files).
#[test]
fn a_file_action_and_search_use_the_issuing_views_login_even_after_switching() {
    let first = crate::login_store::new_id();
    let second = crate::login_store::new_id();
    bind_view(&first);
    let issued_by = view_login();
    bind_view(&second);
    toggle_star(&issued_by, "same");
    note_recent(&issued_by, "local");
    crate::search_history::add(&issued_by, "from the first account");
    assert!(prefs_list(&second, "filesFavorites").is_empty());
    assert!(prefs_list(&second, "filesRecent").is_empty());
    assert!(crate::search_history::load(&second).is_empty());
    assert_eq!(prefs_list(&first, "filesFavorites"), ["same"]);
    assert_eq!(prefs_list(&first, "filesRecent"), ["local"]);
    assert_eq!(crate::search_history::load(&first), ["from the first account"]);
}

fn local(login: &str) -> Value {
    crate::login_data_dir(login).and_then(|dir| std::fs::read_to_string(dir.join("files.json")).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

fn prefs_list(login: &str, name: &str) -> Vec<String> {
    local(login)[name].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn set_prefs_list(login: &str, name: &str, v: &[String]) {
    let mut l = local(login);
    l[name] = json!(v);
    if let (Some(dir), Some(values)) = (crate::login_data_dir(login), l.as_object()) {
        let _ = crate::settings::write_file(&dir.join("files.json"), values);
    }
}

/// The sidebar's lists of nodes from anywhere in the drive, used as a folder on screen (`cwd`).
pub const RECENT_LOC: &str = "@recent";
pub const STARRED_LOC: &str = "@starred";

/// The name of a list that is no folder (Recent, Starred), for the breadcrumb.
pub fn virtual_label(loc: &str) -> Option<&'static str> {
    match loc { RECENT_LOC => Some("Recent"), STARRED_LOC => Some("Starred"), _ => None }
}

/// The keys listed by a list that is no folder.
fn virtual_keys(s: &State, loc: &str) -> Option<Vec<String>> {
    match loc {
        RECENT_LOC => Some(prefs_list(&s.login, "filesRecent")),
        STARRED_LOC => Some(prefs_list(&s.login, "filesFavorites")),
        _ => None,
    }
}

pub fn is_starred(k: &str) -> bool { prefs_list(&view_login(), "filesFavorites").iter().any(|x| x == k) }

/// Star / unstar a folder (Bulwark keeps favourites on the device, `files-favorites`).
pub fn toggle_star(login: &str, k: &str) {
    let _guard = crate::device_sync::lock_files();
    let mut v = prefs_list(login, "filesFavorites");
    if let Some(i) = v.iter().position(|x| x == k) { v.remove(i); } else { v.push(k.to_string()); }
    set_prefs_list(login, "filesFavorites", &v);
    crate::device_sync::changed();
}

/// Drop an entry from the sidebar's Recent list.
pub fn remove_recent(login: &str, k: &str) {
    let _guard = crate::device_sync::lock_files();
    let mut v = prefs_list(login, "filesRecent");
    v.retain(|x| x != k);
    set_prefs_list(login, "filesRecent", &v);
}

/// The folder a node sits in (for "Show in folder").
pub fn parent_of(k: &str) -> Option<String> {
    ST.with(|s| s.borrow().nodes.iter().find(|n| key(n) == k).map(parent_key))
}

pub(crate) fn note_recent(login: &str, k: &str) {
    let _guard = crate::device_sync::lock_files();
    let mut v = prefs_list(login, "filesRecent");
    v.retain(|x| x != k);
    v.insert(0, k.to_string());
    v.truncate(10);
    set_prefs_list(login, "filesRecent", &v);
}


/// A node of `acc` as the view holds it: its account, and its key (`account|id` when shared).
fn prepare(mut n: Value, acc: &str, shared: bool) -> Value {
    let id = raw_id(&n);
    n["_acc"] = json!(acc);
    n["_shared"] = json!(shared);
    n["_key"] = json!(if shared { format!("{acc}|{id}") } else { id });
    n
}

/// One listing of every account with file storage.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub nodes: Vec<Value>,
    pub draft18: bool,
    pub primary: String,
    /// The (type, account, state) each account was read at (livesync).
    pub states: Vec<crate::livesync::Step>,
    /// Whether every account with file storage was read and gave its state: push can only keep
    /// the listing fresh when it was.
    pub complete: bool,
}

/// List the login’s file storage (blocking; run it off the UI thread).
pub fn fetch_nodes(c: &Client) -> Result<Listing, String> {
    if !c.has(CAP) { return Err("This server has no file storage.".into()); }
    let primary = c.personal_account_for(CAP).ok_or("This login has no personal file storage.")?;
    // Stalwart 1.0 (File Storage draft 18) advertises supportedNodeTypes and uses @type on create.
    let draft_cap = c.session["accounts"][&primary]["accountCapabilities"][CAP].get("supportedNodeTypes").is_some()
        || c.session["capabilities"][CAP].get("supportedNodeTypes").is_some();
    let state = crate::livesync::state_of(c, "FileNode", &primary);
    let ids = c.query_all("FileNode/query", &primary, json!({}))?;
    let mut nodes = Vec::new();
    for chunk in ids.chunks(c.max_get()) {
        let g = c.call(json!([["FileNode/get", {"accountId": primary, "ids": chunk, "properties": PROPS}, "g"]]))?;
        for n in g[0][1]["list"].as_array().cloned().unwrap_or_default() {
            if !reserved_sync_file(&n) { nodes.push(prepare(n, &primary, false)); }
        }
    }
    let draft18 = draft_cap || nodes.iter().any(|n| n["@type"].is_string());
    let complete = state.is_some();
    let states = state.map(|state| ("FileNode".into(), primary.clone(), state)).into_iter().collect();
    Ok(Listing { nodes, draft18, primary, states, complete })
}

/// Make a listing the nodes held in memory.
pub(crate) fn store(l: Listing) {
    ST.with(|s| { let mut s = s.borrow_mut(); s.nodes = l.nodes; s.draft18 = l.draft18; s.primary = l.primary; });
}

/// Open folder `folder` (a key, "" for My files, or [`TRASH_LOC`]).
pub(crate) fn set_cwd(folder: &str) { ST.with(|s| s.borrow_mut().cwd = folder.to_string()); }

/// The demo (and the tests): `nodes` of account `primary` as a listing, in the draft-18 shape.
pub(crate) fn install(nodes: Vec<Value>, primary: &str) {
    let nodes = nodes.into_iter().map(|node| prepare(node, primary, false)).collect();
    store(Listing { nodes, draft18: true, primary: primary.into(), ..Default::default() });
}

/// The demo: changes the nodes held in memory in place (what the server would do).
pub(crate) fn edit_nodes<R>(f: impl FnOnce(&mut Vec<Value>, &str) -> R) -> R {
    ST.with(|s| { let mut s = s.borrow_mut(); let p = s.primary.clone(); f(&mut s.nodes, &p) })
}

/// A node made by the demo, as the view holds it.
pub(crate) fn prepared(n: Value, acc: &str) -> Value { prepare(n, acc, false) }

/// Forget every node (another account, a sign-out).
pub(crate) fn reset() { ST.with(|s| *s.borrow_mut() = State::default()); }

/// Run `f` with listing `l` as the nodes this thread holds, then put back what the thread held
/// before (even when `f` panics). The assistant's file tools run on a worker thread of their own
/// and plan with the same helpers as the view ([`move_plan`], [`delete_op`], [`restore_plan`]);
/// this never touches the view's nodes on the UI thread.
pub(crate) fn with_listing<R>(l: Listing, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<State>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(before) = self.0.take() { let _ = ST.try_with(|s| *s.borrow_mut() = before); }
        }
    }
    let _restore = Restore(Some(ST.with(|s| std::mem::take(&mut *s.borrow_mut()))));
    store(l);
    f()
}

/// The trash folder and everything in it (keys): what no listing shows.
pub(crate) fn trash_keys() -> HashSet<String> { ST.with(|s| trash_subtree(&s.borrow())) }

/// What the trash holds: (item, deleted at ms, the folder key it came from).
pub(crate) fn trash_entries() -> Vec<(Value, Option<i64>, Option<String>)> {
    ST.with(|s| trashed_items(&s.borrow()).into_iter().map(|(n, _, ms, from)| (n, ms, from)).collect())
}

/// Apply FileNode deltas of each account to the nodes as the view holds them.
fn apply_deltas(nodes: &mut Vec<Value>, primary: &str, ds: &[crate::livesync::Applied]) {
    for (_, acc, _, d) in ds {
        crate::livesync::apply(nodes, acc, d, |n| (acc_of(n), raw_id(n)), |n| prepare(n, acc, acc != primary));
    }
}

/// Live update (livesync): apply the deltas to the nodes held in memory.
pub fn apply_live(ds: &[crate::livesync::Applied]) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let primary = s.primary.clone();
        for (_, account, _, delta) in ds.iter().filter(|(_, account, _, _)| account == &primary) {
            crate::livesync::apply(&mut s.nodes, account, delta, |n| (acc_of(n), raw_id(n)), |n| prepare(n, account, false));
        }
        s.nodes.retain(|node| !reserved_sync_file(node));
    });
}

/// A sidebar entry (My files tree, Favorites, Recent, Trash).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavRow {
    pub kind: String,
    pub id: String,
    pub label: String,
    pub icon: String,
    pub count: String,
    pub color: crate::ui_types::Color,
    pub depth: i32,
    /// Section title shown above the row.
    pub header: String,
}

/// A listed node of the folder on screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileRow {
    pub id: String,
    pub name: String,
    pub folder: bool,
    pub size: String,
    pub modified: String,
    pub renaming: bool,
    pub starred: bool,
    pub cut: bool,
    /// An item listed in the Files trash.
    pub trashed: bool,
    /// The type icon (a 24 x 24 stroke path), its colour and whether it has a type of its own.
    pub icon: String,
    pub tint: crate::ui_types::Color,
    pub typed: bool,
    /// An image file's thumbnail, and whether the row should ask for it once it is drawn.
    pub thumb: Option<crate::ui_types::Raster>,
    pub has_thumb: bool,
    pub want_thumb: bool,
}

fn nav(kind: &str, id: &str, label: &str, icon: &str, depth: i32, header: &str) -> NavRow {
    NavRow { kind: kind.into(), id: id.into(), label: label.into(), icon: icon.into(), count: "".into(), color: Default::default(), depth, header: header.into() }
}

/// The folder on screen, listed: its rows in display order (Settings > Files, the order and the
/// search, src/files_view.rs, G-015), the file keys in that order (for the preview), how many
/// rows are folders, and how many nodes the folder holds before the search and hidden filter.
pub fn listing(fs: &crate::files_view::FilesSettings, sort: (crate::files_view::SortKey, crate::files_view::Dir), query: &str) -> (Vec<FileRow>, Vec<String>, usize, usize) {
    let login = view_login();
    let favs = prefs_list(&login, "filesFavorites");
    ST.with(|s| {
        let s = s.borrow();
        let hidden = trash_subtree(&s);
        let in_trash = s.cwd == TRASH_LOC;
        let trashed = if in_trash { trashed_items(&s) } else { vec![] };
        let all: Vec<&Value> = if in_trash { trashed.iter().map(|t| &t.0).collect() } else if let Some(keys) = virtual_keys(&s, &s.cwd) {
            keys.iter().filter_map(|k| s.nodes.iter().find(|n| key(n) == *k && !hidden.contains(k))).collect()
        } else {
            s.nodes.iter().filter(|n| parent_key(n) == s.cwd && (!s.cwd.is_empty() || !shared(n)) && !hidden.contains(&key(n))).collect()
        };
        // in the trash the date is when an item was deleted (Bulwark displayResources)
        let entries: Vec<crate::files_view::Entry> = all.iter().map(|n| crate::files_view::entry(n, trashed.iter().find(|t| key(&t.0) == key(n)).and_then(|t| t.2))).collect();
        let rows: Vec<&Value> = crate::files_view::arrange(&entries, fs.show_hidden, query, sort.0, sort.1).into_iter().map(|i| all[i]).collect();
        let fmt = crate::cal_fmt::DateFmt::current();
        let deleted_at = |n: &Value| trashed.iter().find(|t| key(&t.0) == key(n)).and_then(|t| t.2)
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| format!("Deleted {}", fmt.stamp(t.with_timezone(&chrono::Local).naive_local(), true, false)));
        let cut: Vec<String> = s.clipboard.as_ref().filter(|c| c.1).map(|c| c.0.clone()).unwrap_or_default();
        let out: Vec<FileRow> = rows.iter().map(|n| FileRow {
            trashed: in_trash,
            id: key(n),
            name: n["name"].as_str().unwrap_or("").into(),
            folder: is_dir(n),
            size: if is_dir(n) { "".into() } else { crate::human_size(n["size"].as_u64().unwrap_or(0)) },
            modified: deleted_at(n).or_else(|| crate::mail::parse_time(&n["modified"])
                .map(|t| fmt.stamp(t.naive_local(), true, false))).unwrap_or_default(),
            renaming: s.rename.as_deref() == Some(key(n).as_str()),
            starred: favs.contains(&key(n)),
            cut: cut.contains(&key(n)),
            ..Default::default()
        }).collect();
        let order = rows.iter().filter(|n| !is_dir(n)).map(|n| key(n)).collect();
        let folders = rows.iter().filter(|n| is_dir(n)).count();
        (out, order, folders, all.len())
    })
}

/// The breadcrumb of the folder on screen: (key, name), My files first.
pub fn crumbs() -> Vec<(String, String)> {
    ST.with(|s| {
        let s = s.borrow();
        if let Some(label) = virtual_label(&s.cwd) { return vec![(s.cwd.clone(), label.to_string())]; }
        let ix = index(&s.nodes);
        let mut crumbs: Vec<(String, String)> = vec![];
        let mut cur = s.cwd.clone();
        let mut guard = 0;
        while !cur.is_empty() && guard < 64 {
            guard += 1;
            let Some(&i) = ix.by_key.get(&cur) else { break };
            let n = &s.nodes[i];
            crumbs.push((cur.clone(), n["name"].as_str().unwrap_or("").to_string()));
            cur = parent_key(n);
        }
        if s.cwd == TRASH_LOC { crumbs.push((TRASH_LOC.into(), "Trash".into())); }
        crumbs.push(("".into(), "My files".into()));
        crumbs.reverse();
        crumbs
    })
}

/// The sidebar (Bulwark files-sidebar): My files tree, Favorites, Recent, Trash.
pub fn sidebar() -> Vec<NavRow> {
    let login = view_login();
    let favs = prefs_list(&login, "filesFavorites");
    let recent = prefs_list(&login, "filesRecent");
    ST.with(|s| {
        let s = s.borrow();
        let hidden = trash_subtree(&s);
        let ix = index(&s.nodes);
        let mut v = vec![nav("root", "", "My files", "\u{E8B7}", 0, "")];
        for t in dir_tree(&s.nodes, &ix, &s.expanded) {
            let mut r = nav("folder", &t.key, &t.name, "\u{E8B7}", t.depth, "");
            r.count = if t.has_kids { if t.open { "\u{E70D}".into() } else { "\u{E76C}".into() } } else { "".into() };
            v.push(r);
        }
        let mut first = true;
        for f in &favs {
            let Some(n) = s.nodes.iter().find(|n| key(n) == *f && !hidden.contains(f)) else { continue };
            v.push(nav("fav", f, n["name"].as_str().unwrap_or(""), "\u{E735}", 0, if first { "Favorites" } else { "" }));
            first = false;
        }
        let mut first = true;
        for f in &recent {
            let Some(n) = s.nodes.iter().find(|n| key(n) == *f && !hidden.contains(f)) else { continue };
            v.push(nav("recent", f, n["name"].as_str().unwrap_or(""), "\u{E81C}", 0, if first { "Recent" } else { "" }));
            first = false;
        }
        // Bulwark's Trash section, with how many items it holds
        let mut t = nav("trash", TRASH_LOC, "Trash", "\u{E74D}", 0, "");
        let n = trashed_items(&s).len();
        if n > 0 { t.label = format!("Trash ({n})"); }
        v.push(t);
        v
    })
}

/// The sidebar's tree of folders as it stands (the open ones expanded).
pub fn tree() -> Vec<TreeNode> {
    ST.with(|s| { let s = s.borrow(); let ix = index(&s.nodes); dir_tree(&s.nodes, &ix, &s.expanded) })
}

/// Opens the tree down to folder `k` (so the folder on screen shows in the sidebar).
pub fn expand_to(k: &str) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let ix = index(&s.nodes);
        let mut cur = ix.by_key.get(k).map(|&i| parent_key(&s.nodes[i])).unwrap_or_default();
        let mut guard = 0;
        while !cur.is_empty() && guard < 64 {
            guard += 1;
            s.expanded.insert(cur.clone());
            cur = ix.by_key.get(&cur).map(|&i| parent_key(&s.nodes[i])).unwrap_or_default();
        }
    });
}

/// Where a node is, as the details panel says it: the names of its folders, "Projects / Offsite"
/// (My files for one in the top level).
pub fn location(k: &str) -> String {
    ST.with(|s| {
        let s = s.borrow();
        let ix = index(&s.nodes);
        let mut names: Vec<String> = vec![];
        let mut cur = ix.by_key.get(k).map(|&i| parent_key(&s.nodes[i])).unwrap_or_default();
        let mut guard = 0;
        while !cur.is_empty() && guard < 64 {
            guard += 1;
            let Some(&i) = ix.by_key.get(&cur) else { break };
            names.push(s.nodes[i]["name"].as_str().unwrap_or("").to_string());
            cur = parent_key(&s.nodes[i]);
        }
        if names.is_empty() { return "My files".into(); }
        names.reverse();
        names.join(" / ")
    })
}

/// A node's created time as the details panel writes it ("23 Nov 2026"), and how many it is shared with.
pub fn created_of(k: &str) -> String {
    node(k).and_then(|n| crate::mail::parse_time(&n["created"]))
        .map(|t| crate::cal_fmt::DateFmt::current().date(t.date_naive())).unwrap_or_default()
}

/// Sidebar folder chevron: open or close a folder of the tree.
pub fn toggle_expand(k: &str) {
    ST.with(|s| { let mut s = s.borrow_mut(); if !s.expanded.remove(k) { s.expanded.insert(k.to_string()); } });
}

/// Open a file in the program the system has for it, from a temporary copy.
pub fn open_external(c: Arc<Client>, n: Value) {
    let name = crate::sanitize_name(n["name"].as_str().unwrap_or("file"));
    std::thread::spawn(move || {
        if let Ok(bytes) = c.download_from(&acc_of(&n), n["blobId"].as_str().unwrap_or(""), &name, &mime(&n)) {
            let dir = crate::platform::mail_temp_dir();
            let _ = std::fs::create_dir_all(&dir);
            let p = dir.join(&name);
            if std::fs::write(&p, bytes).is_ok() { crate::oauth::open_browser(&p.to_string_lossy()); }
        }
    });
}

/// The (account, raw id) a new node goes into for a folder key ("" = the primary root).
pub(crate) fn target(k: &str) -> (String, Option<String>) {
    if k.is_empty() { return (ST.with(|s| s.borrow().primary.clone()), None); }
    match node(k) { Some(n) => (acc_of(&n), Some(raw_id(&n))), None => (ST.with(|s| s.borrow().primary.clone()), None) }
}

/// Create a node; returns the new raw id.
pub(crate) fn create_in(c: &Client, draft: bool, acc: &str, parent: Option<&str>, name: &str, blob: Option<(&str, &str)>) -> Result<String, String> {
    let p = parent.map(|p| json!(p)).unwrap_or(Value::Null);
    let node = match (blob, draft) {
        (None, false) => json!({"parentId": p, "name": name}),
        (None, true) => json!({"@type": "Directory", "parentId": p, "name": name}),
        (Some((b, t)), false) => json!({"parentId": p, "name": name, "blobId": b, "type": t}),
        (Some((b, t)), true) => json!({"@type": "File", "parentId": p, "name": name, "blobId": b, "mediaType": t}),
    };
    let r = c.call(json!([["FileNode/set", {"accountId": acc, "onExists": "rename", "create": {"n": node}}, "s"]]))?;
    r[0][1]["created"]["n"]["id"].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCreated"]["n"]))
}

/// A new folder named `name` in folder `cwd` (the folder on screen; never the Trash view):
/// (draft-18 shape, account, parent) to hand to [`create_in`] off the UI thread. UI thread.
pub fn new_folder_plan(cwd: &str, name: &str) -> Result<(bool, String, Option<String>, String), String> {
    crate::files_x::no_trash(cwd)?;
    let name = name.trim().to_string();
    if name.is_empty() { return Err(String::new()); }
    let (acc, parent) = target(cwd);
    Ok((ST.with(|s| s.borrow().draft18), acc, parent, name))
}

/// Mark a node as being renamed (None: no rename open).
pub fn start_rename(id: Option<&str>) {
    ST.with(|s| s.borrow_mut().rename = id.map(String::from));
}

/// One FileNode/set on a node's account, reporting the method error or the first SetError.
pub fn node_set(c: &Client, acc: &str, args: Value) -> Result<(), String> {
    let mut a = args;
    a["accountId"] = json!(acc);
    let r = c.call(json!([["FileNode/set", a, "s"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    if r[0][0] != "FileNode/set" { return Err("The server did not confirm the file change.".into()); }
    for k in ["notCreated", "notUpdated", "notDestroyed"] {
        if let Some(e) = r[0][1][k].as_object().and_then(|m| m.values().next()) { return Err(crate::jmap::set_error(e)); }
    }
    Ok(())
}

/// Whether deleting `id` removes it for good (a shared drive item, or one already in the trash).
pub fn deletes_permanently(id: &str) -> bool {
    node(id).is_some_and(|n| shared(&n)) || is_trashed(id)
}

/// Move `item` (raw id, in `acc`, from folder `parent`) to the trash: into a batch folder of its
/// own inside the trash folder (`trash`, made first when there is none). A failed move removes
/// the batch again.
pub fn trash_item(c: &Client, draft: bool, acc: &str, trash: Option<String>, parent: Option<&str>, item: &str) -> Result<String, String> {
    let trash = match trash { Some(t) => t, None => create_in(c, draft, acc, None, TRASH_NAME, None)? };
    let batch = create_in(c, draft, acc, Some(&trash), &trash_batch_name(parent, chrono::Utc::now().timestamp_millis()), None)?;
    let r = c.call(json!([["FileNode/set", {"accountId": acc, "update": {item: {"parentId": batch}}}, "s"]]))?;
    let failure = if r[0][0] == "error" {
        Some(crate::jmap::method_error(&r[0][1]))
    } else {
        r[0][1]["notUpdated"].get(item).map(crate::jmap::set_error)
    };
    if let Some(error) = failure {
        let _ = node_set(c, acc, json!({"destroy": [batch]}));
        return Err(error);
    }
    if r[0][1]["updated"].get(item).is_none() { return Err("The server did not confirm the move to Trash.".into()); }
    Ok(batch)
}

/// How a node is deleted, decided on the UI thread from the loaded tree ([`delete_op`]) and run
/// off it ([`delete`]).
#[derive(Clone, Debug, PartialEq)]
pub enum DeleteOp {
    /// Removed for good: a shared drive item, or one already in the trash (with its emptied batch).
    Destroy { acc: String, args: Value },
    /// Moved to the trash folder (`trash`: its raw id, None when it must be made first).
    Trash { draft: bool, acc: String, trash: Option<String>, parent: Option<String>, item: String },
}

/// Deleting `id`: in the user's own drive it goes to the trash; in a shared drive, or when it is
/// already in the trash, it is removed for good (Bulwark deletesToTrash). UI thread; it also
/// leaves the clipboard. None: no such node loaded.
pub fn delete_op(id: &str) -> Option<DeleteOp> {
    let n = node(id)?;
    ST.with(|s| { let mut s = s.borrow_mut(); if let Some(cb) = s.clipboard.as_mut() { cb.0.retain(|x| x != id); } });
    if shared(&n) { return Some(DeleteOp::Destroy { acc: acc_of(&n), args: json!({"destroy": [raw_id(&n)], "onDestroyRemoveChildren": true}) }); }
    if is_trashed(id) { return purge_plan(id).map(|(acc, args)| DeleteOp::Destroy { acc, args }); }
    let (trash, draft) = ST.with(|s| { let s = s.borrow(); (trash_folder(&s).map(raw_id), s.draft18) });
    let parent = n["parentId"].as_str().filter(|p| !p.is_empty()).map(String::from);
    Some(DeleteOp::Trash { draft, acc: acc_of(&n), trash, parent, item: raw_id(&n) })
}

/// Run a [`delete_op`] (blocking).
pub fn delete(c: &Client, op: &DeleteOp) -> Result<Option<String>, String> {
    match op {
        DeleteOp::Destroy { acc, args } => node_set(c, acc, args.clone()).map(|()| None),
        DeleteOp::Trash { draft, acc, trash, parent, item } => trash_item(c, *draft, acc, trash.clone(), parent.as_deref(), item).map(Some),
    }
}

/// Batches (keys) left empty once `gone` leave the trash.
fn emptied_batches(s: &State, gone: &[String]) -> Vec<String> {
    let mut out = vec![];
    for (_, b, _, _) in trashed_items(s).iter().filter(|t| gone.contains(&key(&t.0))) {
        let Some(b) = b else { continue };
        if out.contains(b) { continue; }
        if s.nodes.iter().filter(|n| parent_key(n) == *b).all(|n| gone.contains(&key(n))) { out.push(b.clone()); }
    }
    out
}

/// Deleting an item of the trash for good, and its batch folder when that empties: the account
/// and the FileNode/set arguments.
pub fn purge_plan(id: &str) -> Option<(String, Value)> {
    let n = node(id)?;
    let mut destroy = vec![raw_id(&n)];
    ST.with(|s| { let s = s.borrow(); destroy.extend(emptied_batches(&s, &[id.to_string()]).iter().filter_map(|b| s.nodes.iter().find(|x| key(x) == *b).map(raw_id))); });
    Some((acc_of(&n), json!({"destroy": destroy, "onDestroyRemoveChildren": true})))
}

/// Putting a trashed item back where it came from (the root when that folder is gone or itself
/// in the trash), under a free name: the account and the FileNode/set arguments.
pub fn restore_plan(id: &str) -> Option<(String, Value)> {
    ST.with(|s| restore_plan_in(&s.borrow(), id))
}

fn restore_plan_in(s: &State, id: &str) -> Option<(String, Value)> {
    let (n, _, _, from) = trashed_items(s).into_iter().find(|t| key(&t.0) == id)?;
    let hidden = trash_subtree(s);
    let target = from.filter(|f| s.nodes.iter().any(|x| !shared(x) && key(x) == *f && is_dir(x) && !hidden.contains(f)));
    let tk = target.clone().unwrap_or_default();
    let mut used: HashSet<String> = s.nodes.iter().filter(|x| !shared(x) && parent_key(x) == tk && !hidden.contains(&key(x)))
        .filter_map(|x| x["name"].as_str().map(String::from)).collect();
    // the trash folder and the Device Sync file are hidden from listings but hold their names
    if tk.is_empty() { used.extend([TRASH_NAME.to_string(), crate::device_sync::FILE_NAME.to_string()]); }
    let name = n["name"].as_str().unwrap_or("").to_string();
    let free = unique_name(&name, &used);
    let mut patch = json!({"parentId": target});
    if free != name { patch["name"] = json!(free); }
    let batches: Vec<String> = emptied_batches(s, &[id.to_string()]).iter().filter_map(|b| s.nodes.iter().find(|x| key(x) == *b).map(raw_id)).collect();
    let mut args = json!({"update": {raw_id(&n): patch}});
    if !batches.is_empty() { args["destroy"] = json!(batches); }
    Some((acc_of(&n), args))
}

// ---------------- move, cut / copy / paste, duplicate ----------------

/// Folders a node can move into: (key, label with indent), My files first; not itself or below it.
pub fn move_targets(k: &str) -> Vec<(String, String)> {
    ST.with(|s| {
        let s = s.borrow();
        let Some(me) = s.nodes.iter().find(|n| key(n) == k) else { return vec![] };
        let acc = acc_of(me);
        let mut out = vec![];
        if !shared(me) { out.push((String::new(), "My files".to_string())); }
        fn walk(s: &State, acc: &str, parent: &str, depth: usize, skip: &str, cur_parent: &str, out: &mut Vec<(String, String)>) {
            let mut kids: Vec<&Value> = s.nodes.iter().filter(|n| is_dir(n) && acc_of(n) == acc && parent_key(n) == parent).collect();
            kids.sort_by_key(|n| n["name"].as_str().unwrap_or("").to_lowercase());
            for n in kids {
                let k = key(n);
                if k == skip || (parent.is_empty() && !shared(n) && n["name"] == TRASH_NAME) { continue; }
                if k != cur_parent { out.push((k.clone(), format!("{}{}", "   ".repeat(depth), n["name"].as_str().unwrap_or("")))); }
                walk(s, acc, &k, depth + 1, skip, cur_parent, out);
            }
        }
        let root = if shared(me) { s.nodes.iter().filter(|n| acc_of(n) == acc).map(parent_key).find(|p| !s.nodes.iter().any(|n| key(n) == *p)).unwrap_or_default() } else { String::new() };
        walk(&s, &acc, &root, 1, k, &parent_key(me), &mut out);
        if parent_key(me).is_empty() { out.retain(|o| !o.0.is_empty()); }
        out
    })
}

pub fn can_move(key: &str, dest: &str) -> bool {
    let Some(source) = node(key) else { return false };
    if is_trashed(key) || parent_key(&source) == dest { return false; }
    if dest.is_empty() { return !shared(&source); }
    let Some(target) = node(dest) else { return false };
    if !is_dir(&target) || is_trashed(dest) || acc_of(&target) != acc_of(&source)
        || (!shared(&target) && parent_key(&target).is_empty() && target["name"] == TRASH_NAME) {
        return false;
    }
    let mut next = Some(dest.to_string());
    let mut seen = HashSet::new();
    while let Some(id) = next {
        if id == key || !seen.insert(id.clone()) { return false; }
        next = parent_of(&id);
    }
    true
}

pub fn top_level_selection(keys: &[String]) -> Vec<String> {
    let selected: HashSet<_> = keys.iter().collect();
    keys.iter().filter(|key| {
        let mut parent = parent_of(key);
        let mut seen = HashSet::new();
        while let Some(id) = parent {
            if selected.contains(&id) || !seen.insert(id.clone()) { return false; }
            parent = parent_of(&id);
        }
        true
    }).cloned().collect()
}

pub fn common_move_targets(keys: &[String]) -> Vec<(String, String)> {
    let Some(first) = keys.first() else { return Vec::new() };
    move_targets(first).into_iter().filter(|(to, _)| keys.iter().all(|key| can_move(key, to))).collect()
}

/// Moving a node into folder `dest` ("" = the root): the account and the FileNode/set arguments.
pub fn move_plan(k: &str, dest: &str) -> Option<(String, Value)> {
    if !can_move(k, dest) { return None; }
    let n = node(k)?;
    // a target that went away is no move (never the root by surprise)
    let parent = if dest.is_empty() { Value::Null } else { json!(raw_id(&node(dest)?)) };
    Some((acc_of(&n), json!({"update": { raw_id(&n): {"parentId": parent} }, "onExists": "rename"})))
}

/// The plan that puts node `k` back in the folder it is in now (the Undo of a move).
pub fn back_plan(k: &str) -> Option<(String, Value)> {
    let n = node(k)?;
    let parent = n.get("parentId").cloned().filter(|p| p.as_str().is_some_and(|s| !s.is_empty())).unwrap_or(Value::Null);
    Some((acc_of(&n), json!({"update": { raw_id(&n): {"parentId": parent} }, "onExists": "rename"})))
}

/// Cut or copy a node for a later paste.
pub fn set_clipboard(k: &str, cut: bool) {
    ST.with(|s| s.borrow_mut().clipboard = Some((vec![k.to_string()], cut)));
}

/// Cut or copy several nodes (keys) for a later paste; nothing when `keys` is empty.
pub fn set_clipboard_keys(keys: Vec<String>, cut: bool) {
    if keys.is_empty() { return; }
    ST.with(|s| s.borrow_mut().clipboard = Some((keys, cut)));
}

/// A cut of `keys` was pasted: the clipboard no longer holds it (a newer Cut or Copy stays).
pub fn clear_cut(keys: &[String]) {
    ST.with(|s| { let mut s = s.borrow_mut(); if s.clipboard.as_ref().is_some_and(|c| c.1 && c.0 == keys) { s.clipboard = None; } });
}

pub fn has_clipboard() -> bool { ST.with(|s| s.borrow().clipboard.as_ref().is_some_and(|c| !c.0.is_empty())) }

/// Copy a node (a folder with everything below it) into `parent` under `name`: files reuse their blob.
fn copy_tree(c: &Client, draft: bool, nodes: &[Value], src: &Value, acc: &str, parent: Option<&str>, name: &str) -> Result<(), String> {
    if !is_dir(src) {
        let blob = src["blobId"].as_str().unwrap_or("").to_string();
        let blob = if acc_of(src) == acc { blob } else {
            let bytes = c.download_from(&acc_of(src), &blob, name, &mime(src))?;
            c.upload_to(acc, bytes, &mime(src))?.0
        };
        create_in(c, draft, acc, parent, name, Some((&blob, &mime(src))))?;
        return Ok(());
    }
    let id = create_in(c, draft, acc, parent, name, None)?;
    let k = key(src);
    for child in nodes.iter().filter(|n| parent_key(n) == k) {
        copy_tree(c, draft, nodes, child, acc, Some(&id), child["name"].as_str().unwrap_or(""))?;
    }
    Ok(())
}

/// A paste of the clipboard into the folder on screen, taken on the UI thread ([`paste_op`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PasteOp {
    pub keys: Vec<String>,
    pub cut: bool,
    pub cwd: String,
    pub draft: bool,
    pub nodes: Vec<Value>,
    pub acc: String,
    pub parent: Option<String>,
}

/// The paste the clipboard asks for (UI thread). A cut stays on the clipboard until its paste
/// succeeds ([`clear_cut`]). None: nothing to paste.
pub fn paste_op() -> Option<PasteOp> {
    let (keys, cut) = ST.with(|s| s.borrow().clipboard.clone()).filter(|c| !c.0.is_empty())?;
    let (cwd, draft, nodes) = ST.with(|s| { let s = s.borrow(); (s.cwd.clone(), s.draft18, s.nodes.clone()) });
    let (acc, parent) = target(&cwd);
    Some(PasteOp { keys, cut, cwd, draft, nodes, acc, parent })
}

/// Run a [`paste_op`] (blocking): a cut within one account moves, anything else copies (and a
/// cut then removes the original). Returns whether it was a cut.
pub fn paste(c: &Client, op: &PasteOp) -> Result<bool, String> {
    let PasteOp { keys, cut, cwd, draft, nodes, acc, parent } = op;
    let (cut, draft) = (*cut, *draft);
    if !keys.iter().any(|k| nodes.iter().any(|n| key(n) == *k)) { return Err("The items you cut or copied are no longer there.".into()); }
    for k in keys {
        let Some(src) = nodes.iter().find(|n| key(n) == *k) else { continue };
        let name = src["name"].as_str().unwrap_or("file").to_string();
        if cut && acc_of(src) == *acc {
            if parent_key(src) == *cwd { continue; }
            c.call(json!([["FileNode/set", {"accountId": acc, "onExists": "rename", "update": { raw_id(src): {"parentId": parent.clone().map(Value::from).unwrap_or(Value::Null)} }}, "m"]]))
                .and_then(|r| r[0][1]["notUpdated"].as_object().and_then(|m| m.values().next()).map(|e| Err(crate::jmap::set_error(e))).unwrap_or(Ok(())))?;
        } else {
            copy_tree(c, draft, nodes, src, acc, parent.as_deref(), &name)?;
            if cut {
                c.call(json!([["FileNode/set", {"accountId": acc_of(src), "destroy": [raw_id(src)], "onDestroyRemoveChildren": true}, "d"]]))?;
            }
        }
    }
    Ok(cut)
}

/// "name (copy).ext" (a folder: "name (copy)"), Bulwark duplicateResource.
pub fn copy_name(name: &str, dir: bool) -> String {
    match name.rfind('.') { Some(i) if i > 0 && !dir => format!("{} (copy){}", &name[..i], &name[i..]), _ => format!("{name} (copy)") }
}

/// A duplicate of a node next to the original, taken on the UI thread ([`duplicate_op`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateOp {
    pub src: Value,
    pub name: String,
    pub draft: bool,
    pub nodes: Vec<Value>,
    pub acc: String,
    pub parent: Option<String>,
}

/// Duplicating node `k` (UI thread). None: no such node loaded.
pub fn duplicate_op(k: &str) -> Option<DuplicateOp> {
    let src = node(k)?;
    let name = copy_name(src["name"].as_str().unwrap_or("file"), is_dir(&src));
    let (draft, nodes) = ST.with(|s| { let s = s.borrow(); (s.draft18, s.nodes.clone()) });
    let parent = parent_key(&src);
    let (acc, pid) = target(&parent);
    let (acc, parent) = if parent.is_empty() { (acc_of(&src), None) } else { (acc, pid) };
    Some(DuplicateOp { src, name, draft, nodes, acc, parent })
}

/// Run a [`duplicate_op`] (blocking).
pub fn duplicate(c: &Client, op: &DuplicateOp) -> Result<(), String> {
    copy_tree(c, op.draft, &op.nodes, &op.src, &op.acc, op.parent.as_deref(), &op.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restore_to_the_top_never_takes_the_trash_or_sync_name() {
        let nodes = vec![
            json!({"id": "tr", "parentId": null, "name": TRASH_NAME, "nodeType": "directory"}),
            json!({"id": "b", "parentId": "tr", "name": "1765000000000~gone", "nodeType": "directory"}),
            json!({"id": "x", "parentId": "b", "name": TRASH_NAME, "nodeType": "directory"}),
            json!({"id": "y", "parentId": "b", "name": crate::device_sync::FILE_NAME, "nodeType": "file", "blobId": "q"}),
        ];
        let l = Listing { nodes: nodes.into_iter().map(|n| prepare(n, "A", false)).collect(), primary: "A".into(), ..Default::default() };
        with_listing(l, || {
            assert_eq!(restore_plan("x").unwrap().1["update"]["x"], json!({"parentId": null, "name": ".Trash (2)"}));
            assert_eq!(restore_plan("y").unwrap().1["update"]["y"], json!({"parentId": null, "name": ".mdmail-sync (2).json"}));
        });
    }

    #[test]
    fn listings_refuse_a_delegated_primary_file_account() {
        let c = Client::fake("https://mail.example.test", "A", &[CAP], |_| panic!("no Files requests"));
        let mut session = c.session_snapshot();
        session["accounts"]["A"]["isPersonal"] = json!(false);
        c.set_live_session(session);
        let Err(error) = fetch_nodes(&c) else { panic!("delegated Files must stay hidden") };
        assert_eq!(error, "This login has no personal file storage.");
    }

    #[test]
    fn live_deltas_update_nodes_of_their_account_with_their_keys() {
        use crate::livesync::Delta;
        let mut nodes = vec![prepare(json!({"id": "n1", "name": "a"}), "P", false), prepare(json!({"id": "n1", "name": "shared a"}), "S", true),
            prepare(json!({"id": "n2", "name": "b", "size": 3}), "P", false)];
        let ds = vec![
            ("FileNode".to_string(), "S".to_string(), "s".to_string(), Delta { destroyed: vec![], fetched: vec![json!({"id": "n9", "name": "new shared"})], state: "t".into() }),
            ("FileNode".to_string(), "P".to_string(), "s".to_string(), Delta { destroyed: vec!["n1".into()], fetched: vec![json!({"id": "n2", "name": "b2"})], state: "t".into() }),
        ];
        apply_deltas(&mut nodes, "P", &ds);
        let got: Vec<(String, String)> = nodes.iter().map(|n| (key(n), n["name"].as_str().unwrap().to_string())).collect();
        assert_eq!(got, [("S|n1".to_string(), "shared a".to_string()), ("n2".to_string(), "b2".to_string()), ("S|n9".to_string(), "new shared".to_string())]);
        assert!(nodes[1].get("size").is_none(), "replaced whole");
        assert_eq!(nodes[2]["_shared"], true);
    }

    #[test]
    fn trash_batch_names() {
        assert_eq!(trash_batch_name(Some("b12"), 1730112000000), "1730112000000~b12");
        assert_eq!(trash_batch_name(None, 1730112000000), "1730112000000~");
        assert_eq!(parse_trash_batch("1730112000000~b12"), Some((1730112000000, Some("b12".into()))));
        assert_eq!(parse_trash_batch("1730112000000~"), Some((1730112000000, None)));
        assert_eq!(parse_trash_batch("report.pdf"), None);
        assert_eq!(parse_trash_batch("123~x"), None);
        assert_eq!(parse_trash_batch("1730112000000~a/b"), None);
    }

    #[test]
    fn trash_listing_and_names() {
        let n = |id: &str, parent: Option<&str>, name: &str, dir: bool| {
            let mut v = json!({"id": id, "parentId": parent, "name": name, "_key": id, "_acc": "a", "_shared": false});
            if !dir { v["blobId"] = json!("b"); }
            v
        };
        let s = State { nodes: vec![
            n("t", None, ".Trash", true), n("bt", Some("t"), "1730112000000~d", true), n("f", Some("bt"), "a.txt", false),
            n("loose", Some("t"), "stray.txt", false), n("d", None, "Docs", true), n("g", Some("d"), "keep.txt", false),
        ], ..Default::default() };
        let sub = trash_subtree(&s);
        assert!(sub.contains("t") && sub.contains("bt") && sub.contains("f") && sub.contains("loose"));
        assert!(!sub.contains("d") && !sub.contains("g"));
        let items = trashed_items(&s);
        assert_eq!(items.len(), 2);
        let f = items.iter().find(|t| t.0["id"] == "f").unwrap();
        assert_eq!((f.1.as_deref(), f.2, f.3.as_deref()), (Some("bt"), Some(1730112000000), Some("d")));
        assert_eq!(emptied_batches(&s, &["f".into()]), vec!["bt".to_string()]);
        let used: HashSet<String> = ["a.txt".to_string(), "a (2).txt".to_string()].into();
        assert_eq!(unique_name("a.txt", &used), "a (3).txt");
        assert_eq!(unique_name("b", &used), "b");
    }

    #[test]
    fn the_indexed_tree_matches_the_old_recursive_scan() {
        let n = |id: &str, parent: Option<&str>, name: &str, dir: bool, sh: bool| {
            let mut v = json!({"id": id, "parentId": parent, "name": name, "_key": if sh { format!("S|{id}") } else { id.to_string() }, "_acc": if sh { "S" } else { "P" }, "_shared": sh});
            if !dir { v["blobId"] = json!("b"); }
            v
        };
        let nodes = vec![
            n("docs", None, "Docs", true, false),
            n("work", None, "Work", true, false),
            n("trash", None, ".Trash", true, false),
            n("a", Some("docs"), "a.txt", false, false),
            n("sub", Some("docs"), "Sub", true, false),
            n("b", Some("sub"), "b.txt", false, false),
            n("deep", Some("docs"), "Deep", true, false),
            n("deeper", Some("deep"), "Deeper", true, false),
            n("s1", None, "Shared", true, true),
        ];
        let expanded: HashSet<String> = ["docs".to_string(), "deep".to_string()].into();
        // the old, per-level scan, reproduced for the comparison
        fn old_scan(nodes: &[Value], expanded: &HashSet<String>, parent: &str, depth: i32, out: &mut Vec<TreeNode>) {
            let mut kids: Vec<&Value> = nodes.iter().filter(|n| !shared(n) && is_dir(n) && parent_key(n) == parent && !(parent.is_empty() && n["name"] == TRASH_NAME)).collect();
            kids.sort_by_key(|n| n["name"].as_str().unwrap_or("").to_lowercase());
            for n in kids {
                let k = key(n);
                let has_kids = nodes.iter().any(|c| is_dir(c) && parent_key(c) == k);
                let open = expanded.contains(&k);
                out.push(TreeNode { key: k.clone(), name: n["name"].as_str().unwrap_or("").to_string(), depth, has_kids, open });
                if open { old_scan(nodes, expanded, &k, depth + 1, out); }
            }
        }
        let ix = index(&nodes);
        let new = dir_tree(&nodes, &ix, &expanded);
        let mut old = vec![];
        old_scan(&nodes, &expanded, "", 1, &mut old);
        assert_eq!(new, old);
        // the index lists each folder's children by key, in node order
        let kids: Vec<String> = ix.by_parent.get("docs").unwrap().iter().map(|&i| key(&nodes[i])).collect();
        assert_eq!(kids, ["a", "sub", "deep"]);
        assert_eq!(ix.by_key.get("deeper").copied(), Some(7usize));
    }

    #[test]
    fn a_folder_lists_its_indexed_children_like_the_old_scan() {
        // the browser's own listing (not the tree): the root shows no shared drive, and what is
        // in the trash is hidden in every folder
        let n = |id: &str, parent: Option<&str>, name: &str, dir: bool, sh: bool| {
            let mut v = json!({"id": id, "parentId": parent, "name": name, "_key": if sh { format!("S|{id}") } else { id.to_string() }, "_acc": if sh { "S" } else { "P" }, "_shared": sh});
            if !dir { v["blobId"] = json!("b"); }
            v
        };
        let nodes = vec![
            n("docs", None, "Docs", true, false),
            n("work", None, "Work", true, false),
            n("s1", None, "Shared", true, true),
            n("a", Some("docs"), "a.txt", false, false),
            n("gone", Some("docs"), "gone.txt", false, false),
            n("sub", Some("docs"), "Sub", true, false),
            n("b", Some("sub"), "b.txt", false, false),
        ];
        let hidden: HashSet<String> = ["gone".to_string()].into();
        let ix = index(&nodes);
        for k in ["", "docs", "sub", "nothing"] {
            let old: Vec<String> = nodes.iter()
                .filter(|n| parent_key(n) == k && (!k.is_empty() || !shared(n)) && !hidden.contains(&key(n)))
                .map(key).collect();
            let new: Vec<String> = children_in(&nodes, &ix, k, &hidden).into_iter().map(key).collect();
            assert_eq!(new, old, "folder {k:?}");
        }
        assert_eq!(children_in(&nodes, &ix, "", &hidden).len(), 2, "the shared drive is not a child of the root");
        assert_eq!(children_in(&nodes, &ix, "docs", &hidden).iter().map(|n| key(n)).collect::<Vec<_>>(), ["a", "sub"]);
    }
}

#[cfg(test)]
mod op_tests {
    use super::*;

    fn load() {
        let nodes = vec![
            prepare(json!({"id": "f1", "name": "a.txt", "parentId": "d1", "blobId": "b1"}), "P", false),
            prepare(json!({"id": "d1", "name": "Docs", "type": "d"}), "P", false),
            prepare(json!({"id": "s1", "name": "theirs.txt", "blobId": "b2"}), "S", true),
        ];
        store(Listing { nodes, draft18: false, primary: "P".into(), states: vec![], complete: true });
        set_cwd("");
    }

    #[test]
    fn ops_carry_the_loaded_state_to_a_worker_thread() {
        load();
        // a shared item goes for good, an own one to the (not yet made) trash
        let shared = delete_op("S|s1").unwrap();
        assert_eq!(shared, DeleteOp::Destroy { acc: "S".into(), args: json!({"destroy": ["s1"], "onDestroyRemoveChildren": true}) });
        let own = delete_op("f1").unwrap();
        assert_eq!(own, DeleteOp::Trash { draft: false, acc: "P".into(), trash: None, parent: Some("d1".into()), item: "f1".into() });
        assert!(delete_op("missing").is_none(), "nothing loaded: no op, not a silent Ok");
        // the op is all a worker needs: the thread-local view state is empty there
        let seen = std::thread::spawn(move || (node("f1").is_none(), own)).join().unwrap();
        assert!(seen.0, "a worker thread does not see the view's nodes");
        let dup = duplicate_op("f1").unwrap();
        assert_eq!((dup.name.as_str(), dup.acc.as_str(), dup.nodes.len()), ("a (copy).txt", "P", 3));
        assert!(paste_op().is_none(), "empty clipboard");
        set_clipboard("f1", true);
        let op = paste_op().unwrap();
        assert!(op.cut && op.keys == ["f1"] && op.nodes.len() == 3);
        assert!(has_clipboard(), "a cut stays until its paste succeeds");
        clear_cut(&op.keys);
        assert!(!has_clipboard());
    }

    #[test]
    fn nothing_is_added_to_the_trash() {
        load();
        assert!(new_folder_plan(TRASH_LOC, "x").is_err());
        assert!(crate::files_x::upload_target(&crate::files_x::Job::Files(vec![]), TRASH_LOC, &Default::default()).is_err());
        assert_eq!(new_folder_plan("", " New ").unwrap(), (false, "P".into(), None, "New".into()));
    }
}

#[cfg(test)]
#[path = "files_live_tests.rs"]
mod live_tests;
