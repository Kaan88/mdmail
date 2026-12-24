//! Mail view state (folders, tags, message list with paging and selection) and actions.
//! State lives on the UI thread; network work runs on background threads: each load is a
//! `start_*` (UI thread: the state and the generation), a blocking fetch (a worker) and a
//! `*_landed` / `*_loaded` (UI thread: the result goes into the state if it is still current).
use crate::jmap::Client;
use chrono::{DateTime, Datelike, Local};
use serde_json::{json, Value};
use crate::ui_types::Color;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Default)]
struct ListState {
    filter: Value,
    request: crate::mail_scope::Request,
    scope: Option<Arc<crate::mail_scope::ResolvedScope>>,
    collapse: bool,
    emails: Vec<Value>,
    by_id: RefCell<Option<HashMap<String, (usize, Option<usize>)>>>,
    threads: HashMap<String, usize>,
    total: usize,
    checked: HashSet<String>,
    loading: bool,
    generation: u64,
    /// States of what is loaded, for Email/queryChanges + Email/changes + Thread/changes.
    sync: Option<SyncStates>,
    /// State of the paged query, even when the server cannot calculate deltas.
    query_state: Option<String>,
    syncing: bool,
    sync_again: bool,
    /// Full reloads (`start_reload`) in flight for this list.
    reloading: usize,
    /// Rows at the top that are the unread-first section (0 = not an unread-first list).
    section: usize,
    /// Unread-first section size for this list, when the Inbox shows unread first.
    unread_first: Option<usize>,
    /// Messages that stay listed although the filter no longer finds them (opened on an
    /// Unread / Starred tab), until another list starts.
    kept: HashSet<String>,
    /// Of those, the ones listed now that the server's query did not return: paging and
    /// "more to load" leave them out.
    extra: HashSet<String>,
    /// Local actions (`revert_for`) made on this list so far.
    actions: u64,
    // A page or delta started before a local removal must not put that message back.
    removals: u64,
    /// A cached first page is shown: (its row count, `actions` then); its refresh checks both.
    cached: Option<(usize, u64)>,
    /// This list's first page may be kept by the preload (a folder's, never a search's).
    uncacheable: bool,
    /// This list is a search's results (no similar-emails groups, `crate::similar`).
    search: bool,
    /// The similar-emails groups the rows were last built with ([`list_rows`]).
    shown: ShownGroups,
    /// Syncs and reloads of this list begun so far (each job carries its number).
    syncs: u64,
    /// Rows an undo put back and keeps listed, released once a sync begun after `.1` (the
    /// `syncs` count when the undo's write was answered) lands ([`release_kept_after`]).
    release: Vec<(String, u64)>,
    /// Members removed by untagging in this list, with their former row positions. Kept
    /// until the list changes so a refused write or Undo can restore them in place.
    tag_departures: HashMap<String, (usize, Value)>,
}

impl ListState {
    fn emails_mut(&mut self) -> &mut Vec<Value> {
        *self.by_id.get_mut() = None;
        &mut self.emails
    }

    fn location(&self, id: &str) -> Option<(usize, Option<usize>)> {
        self.by_id.borrow_mut().get_or_insert_with(|| {
            self.emails.iter().enumerate().flat_map(|(i, row)| {
                crate::thread_rows::members(row).enumerate().filter_map(move |(j, m)| {
                    Some((m["id"].as_str()?.to_string(), (i, j.checked_sub(1))))
                })
            }).collect()
        }).get(id).copied()
    }

    fn message(&self, id: &str) -> Option<&Value> {
        let (i, member) = self.location(id)?;
        let row = self.emails.get(i)?;
        member.map_or(Some(row), |j| crate::thread_rows::siblings(row).get(j))
    }
}

#[derive(Clone, PartialEq, Debug)]
struct SyncStates { account: String, query: String, email: String, thread: String }

fn states_of(c: &Client, p: &crate::jmap::ListPage) -> Option<SyncStates> {
    Some(SyncStates { account: c.state_key(), query: p.query_state.clone()?, email: p.email_state.clone()?, thread: p.thread_state.clone()? })
        .filter(|_| p.can_calculate_changes)
}

#[derive(Default)]
struct BoxState {
    login: String,
    list: Vec<Value>,
    collapsed: HashSet<String>,
    /// JMAP account id of `list` (the key of its notification mutes).
    account: String,
    /// The pin scope of `list` (Client::account_scope: server, login and account).
    scope: String,
    /// (Client::state_key, Mailbox state) of `list`, for Mailbox/changes.
    state: Option<(String, String)>,
}

thread_local! {
    static LIST: RefCell<ListState> = RefCell::new(ListState::default());
    static BOXES: RefCell<BoxState> = RefCell::new(BoxState::default());
}

pub const PAGE: usize = 50;

/// Bulwark list settings read from prefs (Settings > Message list / General).
struct ListPrefs {
    group_by_date: bool, show_preview: bool, date_format: String, h12: bool, per_page: usize,
    attachment_chips: bool, codes: bool, tint_rows: bool, hide_inline_images: bool,
    /// Settings > Message list > Show tags in the list.
    tag_chips: bool,
    /// Settings > General > Date format region.
    date_locale: String,
}

fn list_prefs() -> ListPrefs { list_prefs_from(&crate::settings::Settings::load()) }

fn list_prefs_from(p: &crate::settings::Settings) -> ListPrefs {
    ListPrefs {
        // Bulwark's default is false; mdmail kept its date groups (settings::ROW_DEFAULTS, the row shows it)
        group_by_date: p.flag("groupListByDate"),
        show_preview: p.bool("showPreview", true),
        date_format: p.str("dateFormat", "smart"),
        h12: p.str("timeFormat", "24h") == "12h",
        per_page: p.prefs.get("emailsPerPage").and_then(|v| v.as_u64()).unwrap_or(50).clamp(10, 200) as usize,
        // Bulwark shows attachment chips only in the regular and comfortable densities
        attachment_chips: p.bool("showAttachmentChips", true) && matches!(p.str("density", "regular").as_str(), "regular" | "comfortable"),
        codes: p.bool("showVerificationCodes", true),
        tint_rows: p.bool("tintListRowsByTag", false),
        hide_inline_images: p.bool("hideInlineImageAttachments", true),
        tag_chips: p.bool("showTagChips", true),
        date_locale: { let l = p.str("dateLocale", "auto"); if ["iso", "en-GB", "en-US"].contains(&l.as_str()) { l } else { "auto".into() } },
    }
}

pub fn page_size() -> usize { list_prefs().per_page }

fn rgb(c: u32) -> Color {
    Color::from_argb_encoded(0xff000000 | c)
}

/// A tag's name: its label, else the last part of its id.
fn tag_name(defs: &[crate::tags::TagDef], id: &str) -> String {
    defs.iter().find(|t| t.id == id).map(|t| t.label.clone()).filter(|l| !l.is_empty())
        .unwrap_or_else(|| id.rsplit(crate::tags::SEPARATOR).next().unwrap_or(id).to_string())
}

#[cfg(test)]
#[test]
fn a_tag_is_named_by_its_label_else_its_last_part() {
    let defs = vec![crate::tags::TagDef { id: "work".into(), label: "Work".into(), color: "blue".into() }];
    assert_eq!(tag_name(&defs, "work"), "Work");
    assert_eq!(tag_name(&defs, "projects/offsite"), "offsite");
}

/// A tag's colour (the user's tags, src/tags.rs; an unknown keyword is grey).
fn tag_color(defs: &[crate::tags::TagDef], id: &str) -> Color {
    rgb(defs.iter().find(|t| t.id == id).map(|t| crate::tags::color_rgb(&t.color)).unwrap_or(0x9ca3af))
}

// ---------------- folders ----------------

/// A row of the sidebar's folder tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub depth: i32,
    pub unread: i32,
    pub total: i32,
    pub color: Color,
    pub count: String,
    /// 0 no children, 1 open, 2 folded.
    pub chevron: i32,
    pub muted: bool,
    pub pinned: bool,
    pub quiet: bool,
}

pub(crate) fn role_icon(role: &str) -> &'static str {
    match role {
        "inbox" => "\u{E715}", "drafts" => "\u{E70B}", "sent" => "\u{E724}", "archive" => "\u{E7B8}",
        "junk" => "\u{E8F8}", "trash" => "\u{E74D}", _ => "\u{E8B7}",
    }
}

/// Another account's folders (the source of unified rows) in tree order for the Move picker:
/// (id, name, depth, icon code), role folders named as the sidebar names them.
pub fn source_folder_rows(list: &[Value]) -> Vec<(String, String, i32, &'static str)> {
    let mut children: HashMap<String, Vec<&Value>> = HashMap::new();
    for m in list { children.entry(m["parentId"].as_str().unwrap_or("").to_string()).or_default().push(m); }
    for v in children.values_mut() { v.sort_by_key(|m| crate::folders::sibling_key(m, false)); }
    fn walk(p: &str, d: i32, ch: &HashMap<String, Vec<&Value>>, out: &mut Vec<(String, String, i32, &'static str)>) {
        let Some(kids) = ch.get(p) else { return };
        for m in kids {
            let (id, role) = (m["id"].as_str().unwrap_or(""), m["role"].as_str().unwrap_or(""));
            if id.is_empty() || out.iter().any(|r| r.0 == id) { continue; }
            let name = match role {
                "inbox" => "Inbox", "sent" => "Sent", "trash" => "Trash", "junk" => "Spam",
                "drafts" => "Drafts", "archive" => "Archive", _ => m["name"].as_str().unwrap_or(""),
            };
            out.push((id.to_string(), name.to_string(), d, role_icon(role)));
            walk(id, d + 1, ch, out);
        }
    }
    let mut out = Vec::new();
    walk("", 0, &children, &mut out);
    out
}

fn role_color(role: &str) -> Color {
    rgb(match role {
        "inbox" => 0x818cf8, "drafts" => 0xa78bfa, "sent" => 0x34d399, "archive" => 0xf59e0b,
        "junk" => 0xf87171, "trash" => 0xa1a1aa, _ => 0xd4d4d4,
    })
}

pub(crate) fn count_text(role: &str, unread: i64, total: i64) -> String {
    if unread > 0 && total > unread && role != "inbox" && role != "" { format!("{unread} / {total}") }
    else if unread > 0 { unread.to_string() }
    else if total > 0 && matches!(role, "drafts" | "sent" | "junk" | "") { total.to_string() }
    else { String::new() }
}

/// The sidebar's folder rows: the tree of the loaded folders (folded ones without their
/// children), "All inboxes" when the unified inbox is on and "Scheduled" after Drafts.
pub fn folder_rows() -> Vec<Folder> { folder_rows_hiding(false) }

/// The rows of the sidebar's tree: with Settings > Folders > Hide unsubscribed folders on,
/// without them (Bulwark trims only the sidebar; pickers and search still list every folder).
pub fn sidebar_folder_rows() -> Vec<Folder> {
    folder_rows_hiding(crate::settings::Settings::load().bool(crate::folders::KEY_HIDE_UNSUBSCRIBED, false))
}

fn folder_rows_hiding(hide_unsubscribed: bool) -> Vec<Folder> {
    let prefs = crate::settings::Settings::load();
    let colorful = prefs.bool("colorfulSidebarIcons", false);
    let totals = prefs.bool("showFolderTotalCount", false);
    let style = crate::a11y::A11y::from(&prefs.prefs, crate::a11y::System::default()).unread_style;
    let pins = crate::folders::decode_pinned(prefs.prefs.get(crate::folders::KEY_PINNED));
    let mutes = crate::folders::Mutes::decode(prefs.prefs.get(crate::folders::KEY_MUTES));
    BOXES.with(|b| {
        let b = b.borrow();
        let scope = b.scope.as_str();
        let map = |key| crate::folders::appearance_map(prefs.prefs.get(key), scope);
        // Settings > Folders > Hide unsubscribed folders: they leave the sidebar (a way to a shown subfolder stays)
        let hidden = if hide_unsubscribed { crate::folders::hidden_unsubscribed(&b.list) } else { HashSet::new() };
        let modes = crate::folders::decode_count_modes(map(crate::folders::KEY_COUNT_MODES));
        let icons = crate::folders::decode_icons(map(crate::folders::KEY_ICONS));
        let mut children: HashMap<String, Vec<&Value>> = HashMap::new();
        for m in b.list.iter().filter(|m| !hidden.contains(m["id"].as_str().unwrap_or(""))) {
            children.entry(m["parentId"].as_str().unwrap_or("").to_string()).or_default().push(m);
        }
        // a favourite stays where it is in the tree (Bulwark 1.22.2); the Favourites section lists it again
        for v in children.values_mut() {
            v.sort_by_key(|m| crate::folders::sibling_key(m, false));
        }
        struct Look<'a> { modes: &'a HashMap<String, crate::folders::CountMode>, icons: &'a HashMap<String, String>, pins: &'a [String], mutes: &'a crate::folders::Mutes, scope: &'a str }
        fn walk(p: &str, d: i32, ch: &HashMap<String, Vec<&Value>>, col: &HashSet<String>, out: &mut Vec<Folder>, colorful: bool, totals: bool, look: &Look) {
            let Some(kids) = ch.get(p) else { return };
            for m in kids {
                let id = m["id"].as_str().unwrap_or("");
                let role = m["role"].as_str().unwrap_or("");
                let has_kids = ch.contains_key(id);
                let collapsed = col.contains(id);
                let (unread, total) = (m["unreadEmails"].as_i64().unwrap_or(0), m["totalEmails"].as_i64().unwrap_or(0));
                let name = match role {
                    "inbox" => "Inbox", "sent" => "Sent", "trash" => "Trash", "junk" => "Spam",
                    "drafts" => "Drafts", "archive" => "Archive", _ => m["name"].as_str().unwrap_or(""),
                };
                out.push(Folder {
                    id: id.into(),
                    name: name.into(),
                    icon: look.icons.get(id).and_then(|n| crate::folders::icon_glyph(n)).unwrap_or(role_icon(role)).into(),
                    depth: d,
                    unread: unread as i32,
                    total: total as i32,
                    color: if colorful { role_color(role) } else { rgb(0xa3a3a3) },
                    count: (match look.modes.get(id) {
                        Some(mode) => crate::folders::count_text(*mode, unread, total),
                        None if totals => count_text(role, unread, total),
                        None => if unread > 0 { unread.to_string() } else { String::new() },
                    }).into(),
                    chevron: if has_kids { if collapsed { 2 } else { 1 } } else { 0 },
                    muted: m["isSubscribed"].as_bool() == Some(false),
                    pinned: look.pins.contains(&crate::folders::pin_key(look.scope, id)),
                    quiet: look.mutes.muted(look.scope, id),
                });
                if !collapsed { walk(id, d + 1, ch, col, out, colorful, totals, look); }
                // the mockups: a Starred view under Inbox (every message with $flagged)
                if role == "inbox" && d == 0 {
                    out.push(Folder {
                        id: STARRED.into(), name: "Starred".into(), icon: "\u{E734}".into(), depth: 0,
                        unread: 0, total: 0, color: rgb(0xfbbf24), count: "".into(), chevron: 0, muted: false, pinned: false, quiet: false,
                    });
                }
                if role == "drafts" && d == 0 {
                    out.push(Folder {
                        id: "__scheduled".into(), name: "Scheduled".into(), icon: "\u{E787}".into(), depth: 0,
                        unread: 0, total: 0, color: rgb(0x60a5fa), count: "".into(), chevron: 0, muted: false, pinned: false, quiet: false,
                    });
                }
            }
        }
        let mut out = vec![];
        if crate::unified::enabled() {
            // Bulwark: the unified inbox carries the summed unread count of every inbox it merges
            let own = b.list.iter().find(|m| m["role"] == "inbox").and_then(|m| m["unreadEmails"].as_i64()).unwrap_or(0);
            let unread = crate::unified::unread_total(own);
            out.push(Folder {
                id: crate::unified::FOLDER_ID.into(), name: "All inboxes".into(), icon: "\u{E715}".into(), depth: 0,
                unread: unread as i32, total: 0, color: if colorful { rgb(0xc8234a) } else { rgb(0xa3a3a3) },
                count: if unread > 0 { unread.to_string() } else { String::new() }, chevron: 0, muted: false, pinned: false, quiet: false,
            });
        }
        if crate::unified::enabled() {
            let starred = if crate::unified::cross_account() { "Starred across accounts" } else { "Starred (combined)" };
            for (id, key, name, icon) in [
                (crate::unified::UNREAD_FOLDER, crate::unified::UNREAD_PREF, "Unread", "\u{E8C3}"),
                (crate::unified::STARRED_FOLDER, crate::unified::STARRED_PREF, starred, "\u{E734}"),
                (crate::shared_mail::ALL_MAIL, crate::shared_mail::ALL_VIEW, "All mail", "\u{E119}"),
            ] {
                if prefs.bool(key, false) {
                    out.push(Folder { id: id.into(), name: name.into(), icon: icon.into(), ..Folder::default() });
                }
            }
        }
        let look = Look { modes: &modes, icons: &icons, pins: &pins, mutes: &mutes, scope };
        walk("", 0, &children, &b.collapsed, &mut out, colorful, totals, &look);
        // Settings > Accessibility > Unread counts: a number, a dot, or nothing
        if style != "count" {
            for f in out.iter_mut() {
                // a folder set to "No counter" shows no dot either
                if f.unread > 0 && modes.get(f.id.as_str()) != Some(&crate::folders::CountMode::None) {
                    // "unread counts hidden" still shows the total of a folder set to "all" (sidebar.tsx:305-309)
                    f.count = if style == "dot" { "\u{25CF}".into() } else { crate::folders::hidden_count(&f.count, f.total as i64).into() };
                }
            }
        }
        out
    })
}

/// The window title: Bulwark faviconUnreadBadge, the Inbox unread count where the taskbar shows
/// it; with unreadBadgeAllAccounts (default on) every signed-in account's inbox counts.
pub fn window_title() -> String {
    let prefs = crate::settings::Settings::load();
    let inbox_unread = BOXES.with(|b| b.borrow().list.iter().find(|m| m["role"] == "inbox").and_then(|m| m["unreadEmails"].as_i64()).unwrap_or(0));
    let others = if prefs.bool("unreadBadgeAllAccounts", true) { crate::unified::other_logins_unread() } else { 0 };
    badge_title(prefs.bool("faviconUnreadBadge", true), inbox_unread + others)
}

/// The window title with the unread badge: "(3) mdmail".
pub fn badge_title(on: bool, unread: i64) -> String {
    if on && unread > 0 { format!("({unread}) mdmail") } else { "mdmail".into() }
}

/// Fold or unfold a folder's children in the sidebar.
pub fn toggle_folder(id: &str) {
    BOXES.with(|b| {
        let mut b = b.borrow_mut();
        if !b.collapsed.remove(id) { b.collapsed.insert(id.to_string()); }
    });
}

/// The folders above `id` in the tree, nearest first.
fn ancestors_of(list: &[Value], id: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = id.to_string();
    // a cycle in the server's data must not loop
    while out.len() < 64 {
        let Some(p) = list.iter().find(|m| m["id"] == cur.as_str()).and_then(|m| m["parentId"].as_str()).filter(|p| !p.is_empty()) else { break };
        out.push(p.to_string());
        cur = p.to_string();
    }
    out
}

/// Unfold the folders above `id`, so the selected folder shows in the tree. True when any opened.
pub fn reveal_folder(id: &str) -> bool {
    BOXES.with(|b| {
        let mut b = b.borrow_mut();
        let up = ancestors_of(&b.list, id);
        up.iter().fold(false, |any, a| b.collapsed.remove(a) | any)
    })
}

/// Role and name of a folder of the active account.
pub fn mailbox_info(id: &str) -> (String, String) {
    BOXES.with(|b| b.borrow().list.iter().find(|m| m["id"] == id)
        .map(|m| (m["role"].as_str().unwrap_or("").to_string(), m["name"].as_str().unwrap_or("").to_string()))
        .unwrap_or_default())
}

/// The active account's folders as Mailbox/get returned them.
pub fn mailboxes() -> Vec<Value> { BOXES.with(|b| b.borrow().list.clone()) }
/// The account the folder list was loaded from.
pub fn mailboxes_account() -> String { BOXES.with(|b| b.borrow().account.clone()) }
/// The active account's pinned folder ids (pins are stored per server and account).
pub fn pinned_ids() -> HashSet<String> {
    let prefs = crate::settings::Settings::load();
    let pins = crate::folders::decode_pinned(prefs.prefs.get(crate::folders::KEY_PINNED));
    BOXES.with(|b| { let b = b.borrow(); b.list.iter().filter_map(|m| m["id"].as_str())
        .filter(|id| pins.contains(&crate::folders::pin_key(&b.scope, id))).map(String::from).collect() })
}
/// The active account's favourite folders, in the order the Favourites section lists them.
pub fn favourite_ids() -> Vec<String> {
    let prefs = crate::settings::Settings::load();
    let pins = crate::folders::decode_pinned(prefs.prefs.get(crate::folders::KEY_PINNED));
    BOXES.with(|b| {
        let b = b.borrow();
        pins.iter().filter_map(|k| b.list.iter().filter_map(|m| m["id"].as_str())
            .find(|id| crate::folders::pin_key(&b.scope, id) == *k).map(String::from)).collect()
    })
}
/// The pin key of one of the active account's folders.
pub fn pin_key_of(id: &str) -> String { BOXES.with(|b| crate::folders::pin_key(&b.borrow().scope, id)) }

pub fn folder_scope() -> String { BOXES.with(|b| b.borrow().scope.clone()) }
/// Whether a folder is pinned / its notifications muted, from the saved settings (not the sidebar
/// rows, which lack a folder under a collapsed parent).
pub fn is_pinned(id: &str) -> bool {
    let prefs = crate::settings::Settings::load();
    crate::folders::decode_pinned(prefs.prefs.get(crate::folders::KEY_PINNED)).contains(&pin_key_of(id))
}
pub fn is_muted(id: &str) -> bool {
    let prefs = crate::settings::Settings::load();
    crate::folders::Mutes::decode(prefs.prefs.get(crate::folders::KEY_MUTES)).muted(&folder_scope(), id)
}

/// The JMAP account ID of the folders shown in the sidebar.
pub fn account_id() -> String { BOXES.with(|b| b.borrow().account.clone()) }
/// The id of the active account's folder with this role (inbox, sent, drafts, trash, junk, ...).
pub fn role_id(role: &str) -> Option<String> {
    BOXES.with(|b| b.borrow().list.iter().find(|m| m["role"] == role).and_then(|m| m["id"].as_str().map(String::from)))
}

/// Senders (name, address) of the loaded list, newest first, once each: search suggestions.
pub fn senders() -> Vec<(String, String)> {
    LIST.with(|l| {
        let mut seen = HashSet::new();
        l.borrow().emails.iter().filter_map(|m| {
            let f = &m["from"][0];
            let e = f["email"].as_str()?.trim().to_string();
            if e.is_empty() || !seen.insert(e.to_lowercase()) { return None; }
            Some((f["name"].as_str().unwrap_or("").trim().to_string(), e))
        }).collect()
    })
}

pub fn view_login() -> String { BOXES.with(|boxes| boxes.borrow().login.clone()) }

pub fn set_view_login(login: &str) { BOXES.with(|boxes| boxes.borrow_mut().login = login.to_owned()); }

/// The active account's folders as loaded (Mailbox/get objects), for the folder drag and drop.
pub fn mailbox_list() -> Vec<Value> { BOXES.with(|b| b.borrow().list.clone()) }

/// The loaded list's filter (what the search box ran), for SearchSnippet/get.
pub fn list_filter() -> Value { LIST.with(|l| l.borrow().filter.clone()) }

pub fn list_scope() -> Option<Arc<crate::mail_scope::ResolvedScope>> { LIST.with(|l| l.borrow().scope.clone()) }

pub fn invalidate_read_scope(expected: &Arc<crate::mail_scope::ResolvedScope>, reason: &str) {
    LIST.with(|l| {
        let mut list = l.borrow_mut();
        if list.scope.as_ref().is_some_and(|current| Arc::ptr_eq(current, expected)) {
            let mut invalid = (**expected).clone();
            invalid.failures.insert(String::new(), reason.to_owned());
            list.scope = Some(Arc::new(invalid));
        }
    });
}

pub fn list_scope_reason() -> Option<String> {
    LIST.with(|l| {
        let list = l.borrow();
        list.request.reason.clone().or_else(|| list.scope.as_ref().and_then(|scope| scope.request.reason.clone()))
    })
}

pub fn mailbox_role(id: &str) -> String {
    if crate::shared_mail::is_shared(id) {
        return crate::shared_mail::folder(id).and_then(|f| f["role"].as_str().map(String::from)).unwrap_or_default();
    }
    BOXES.with(|b| b.borrow().list.iter().find(|m| m["id"] == id).and_then(|m| m["role"].as_str()).unwrap_or("").to_string())
}

/// A folder tree fetched for one client (see [`fetch_mailboxes`]).
pub struct MailboxLoad {
    pub list: Vec<Value>,
    state: Option<String>,
    /// (Client::state_key, Mailbox state) the delta was merged into; None for a full read.
    base: Option<(String, String)>,
    pub counts: HashMap<String, usize>,
}

/// What the folder load starts from: with a known Mailbox state of this client (not at sign-in),
/// only what changed is asked for (Mailbox/changes) instead of re-reading every folder. UI thread.
pub fn mailboxes_since(c: &Client, select_inbox: bool) -> Option<(String, Vec<Value>)> {
    if select_inbox { return None; }
    BOXES.with(|b| { let b = b.borrow(); b.state.clone().filter(|(a, _)| *a == c.state_key()).map(|(_, s)| (s, b.list.clone())) })
}

/// Read the folder tree and the tag counts (blocking: a worker thread).
pub fn fetch_mailboxes(c: &Client, since: Option<(String, Vec<Value>)>) -> Result<MailboxLoad, String> {
    let mut load = read_mailboxes(c, since)?;
    load.counts = tag_counts(c);
    Ok(load)
}

/// Required first load. Account-scoped tag counts are optional and queried after binding.
pub fn fetch_initial_mailboxes(c: &Client) -> Result<MailboxLoad, String> { read_mailboxes(c, None) }

fn read_mailboxes(c: &Client, since: Option<(String, Vec<Value>)>) -> Result<MailboxLoad, String> {
    let base = since.as_ref().map(|(s, _)| (c.state_key(), s.clone()));
    let delta = since.and_then(|(s, have)| c.mailbox_delta(&s, &have).ok().flatten());
    let (list, state, base) = match delta {
        Some((list, state)) => (list, Some(state), base),
        None => { let (l, s) = c.mailboxes_with_state()?; (l, s, None) }
    };
    Ok(MailboxLoad { list, state, base, counts: HashMap::new() })
}

/// A folder load arrived (UI thread): installed unless it is stale (a delta merged into a list
/// another load replaced meanwhile, or a change that finished after an account switch). Returns
/// the Inbox id when it was installed.
pub fn mailboxes_loaded(c: &Client, load: MailboxLoad) -> Option<Option<String>> {
    let MailboxLoad { list, state, base, counts } = load;
    let inbox = list.iter().find(|m| m["role"] == "inbox").and_then(|m| m["id"].as_str()).map(String::from);
    let stale = base.is_some() && BOXES.with(|b| b.borrow().state != base);
    if stale { return None; }
    if !crate::unified::is_active(c) && !crate::unified::active_user().is_empty() { return None; }
    BOXES.with(|b| { let mut b = b.borrow_mut(); b.list = list; b.login = c.login_key().to_owned(); b.account = c.account.clone(); b.scope = c.account_scope(); b.state = state.map(|s| (c.state_key(), s)); });
    // the copy and move pickers hold this login's folders from before
    crate::ctxmenu::folders_changed(&crate::unified::login_of(c));
    set_tag_counts(counts);
    Some(inbox)
}

/// A folder tree that did not come from a server (the demo data source, `src/ui/demo.rs`):
/// installed as [`mailboxes_loaded`] installs a server's, with no Mailbox state to sync from and
/// nothing folded. UI thread.
pub fn install_mailboxes(account: &str, scope: &str, list: Vec<Value>) {
    BOXES.with(|b| {
        let mut b = b.borrow_mut();
        b.list = list;
        b.account = account.to_string();
        b.scope = scope.to_string();
        b.state = None;
        b.collapsed.clear();
    });
    set_tag_counts(HashMap::new());
}

/// Changes the loaded folders in place (a rename, a move or a new folder shown before the server
/// answers, or in the demo); the next folder load replaces them with the server's. UI thread.
pub fn patch_mailboxes(f: impl FnOnce(&mut Vec<Value>)) {
    BOXES.with(|b| f(&mut b.borrow_mut().list));
}

// ---------------- tags ----------------

pub fn tag_filter(id: &str) -> Value {
    let conditions = crate::tags::keywords(id).map(|keyword| json!({"hasKeyword": keyword}));
    json!({"operator": "OR", "conditions": conditions})
}

use crate::tags::{has as message_has_tag, id_of_keyword as tag_id};

fn required_tag(filter: &Value) -> Option<&str> {
    if let Some(id) = filter["hasKeyword"].as_str().and_then(tag_id) { return Some(id); }
    let conditions = filter["conditions"].as_array()?;
    if filter["operator"] == "AND" { return conditions.iter().find_map(required_tag); }
    let id = conditions.first()?["hasKeyword"].as_str().and_then(tag_id)?;
    (filter == &tag_filter(id)).then_some(id)
}

pub fn tag_counts(c: &Client) -> HashMap<String, usize> {
    let defs = crate::tags::defs_for(c.login_key());
    if defs.is_empty() { return HashMap::new(); }
    let calls: Vec<Value> = defs.iter().enumerate().map(|(i, t)| json!(["Email/query", {
        "accountId": c.account, "filter": tag_filter(&t.id), "limit": 0, "calculateTotal": true
    }, format!("t{i}")])).collect();
    // Client::request splits the batch by maxCallsInRequest
    match c.request(Value::Array(calls)) {
        Ok(r) => defs.iter().zip(r.iter()).map(|(t, x)| (t.id.clone(), x[1]["total"].as_u64().unwrap_or(0) as usize)).collect(),
        Err(_) => HashMap::new(),
    }
}

thread_local! {
    /// Tag counts from the last fetch.
    static TAG_COUNTS: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

/// A row of the sidebar's tag list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tag {
    /// The tag's colour dot (grey for a group a missing parent stands for).
    pub color: Color,
    pub count: String,
    /// The tag's id, or the path a group stands for.
    pub id: String,
    pub name: String,
    pub depth: i32,
    /// A level with no tag of its own: a heading, never selected, renamed or dropped on.
    pub group: bool,
}

pub fn set_tag_counts(counts: HashMap<String, usize>) {
    TAG_COUNTS.with(|t| *t.borrow_mut() = counts);
}

/// The sidebar's tag list from the user's tags (the tree with nestedTags, flat without) and the
/// last counts.
pub fn tag_rows() -> Vec<Tag> {
    let defs = crate::tags::defs();
    let rows = crate::tags::rows(&defs, crate::tags::nested());
    TAG_COUNTS.with(|c| {
        let c = c.borrow();
        rows.into_iter().map(|r| Tag {
            color: r.def.as_ref().map(|d| rgb(crate::tags::color_rgb(&d.color))).unwrap_or_else(|| rgb(0x9ca3af)),
            count: r.def.as_ref().and_then(|d| c.get(&d.id)).filter(|n| **n > 0).map(|n| n.to_string()).unwrap_or_default(),
            id: r.path, name: r.label, depth: r.depth, group: r.def.is_none(),
        }).collect()
    })
}

// ---------------- list ----------------

pub fn tint(s: &str) -> Color {
    // the palette's tint hues (rose, sky, mint, amber): Theme.tint-bg/-fg turn them into avatar pairs
    const P: [u32; 4] = [0xf0577a, 0x60a5fa, 0x34d399, 0xfbbf24];
    let h = s.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    rgb(P[(h as usize) % P.len()])
}

/// The shape a list is expected to have before any page of it is known, from the real grouping
/// rule: the date headings of the last days in `group_label`'s words with a typical count of
/// rows under each (an unread-first Inbox: its two sections). The last group is open-ended.
pub fn default_shape(grouped: bool, unread_first: bool) -> Vec<(Option<String>, usize)> {
    if unread_first { return vec![(Some("Unread".into()), 3), (Some("Everything else".into()), usize::MAX)]; }
    if !grouped { return vec![(None, usize::MAX)]; }
    let now = Local::now();
    let counts = [4usize, 5, 6, 6, 8];
    let mut out: Vec<(Option<String>, usize)> = counts.iter().enumerate()
        .map(|(i, n)| (Some(group_label(&(now - chrono::Duration::days(i as i64)))), *n)).collect();
    if let Some(l) = out.last_mut() { l.1 = usize::MAX; }
    out
}

fn group_label(t: &DateTime<Local>) -> String {
    let today = Local::now().date_naive();
    match (today - t.date_naive()).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => t.format("%A").to_string(),
        _ if t.year() == today.year() => t.format("%B").to_string(),
        _ => t.format("%B %Y").to_string(),
    }
}

/// A collapsed conversation row's date: the list's own label, so the date format and the 12 hour
/// settings apply (the default format is the mockup's: the time today, "Yesterday", the weekday).
pub fn thread_when(received_at: &Value) -> String {
    let Some(t) = parse_time(received_at) else { return String::new() };
    time_label_with(&t, &list_prefs())
}

/// A message's date as the contact detail's recent mail shows it: "Today", else "18 Nov"
/// (with the year when it is not this one).
pub fn recent_when(received_at: &Value) -> String {
    let Some(t) = parse_time(received_at) else { return String::new() };
    let today = Local::now().date_naive();
    if t.date_naive() == today { "Today".into() } else { crate::cal_fmt::DateFmt::current().date_near(t.date_naive(), today.year()) }
}

fn time_label_with(t: &DateTime<Local>, lp: &ListPrefs) -> String {
    let fmt = crate::cal_fmt::DateFmt::new(crate::cal_fmt::Region::of(&lp.date_locale), lp.h12);
    let hm = || fmt.time(t.naive_local());
    let short = || fmt.day_month(t.date_naive());
    let days = (Local::now().date_naive() - t.date_naive()).num_days();
    match lp.date_format.as_str() {
        "relative" => match days {
            0 => hm(),
            1 => "Yesterday".into(),
            2..=6 => format!("{days} days ago"),
            _ => short(),
        },
        "full" => fmt.numeric_stamp(t.naive_local()),
        // the mockups' list: the time today, "Yesterday", then the weekday, then the date
        _ => match days { 0 => hm(), 1 => "Yesterday".into(), 2..=6 => t.format("%a").to_string(), _ => short() },
    }
}

#[allow(dead_code)]
fn time_label(t: &DateTime<Local>) -> String {
    match (Local::now().date_naive() - t.date_naive()).num_days() {
        0 => t.format("%H:%M").to_string(),
        1..=6 => t.format("%a %H:%M").to_string(),
        _ => t.format("%d %b").to_string(),
    }
}

pub fn parse_time(v: &Value) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|d| d.with_timezone(&Local))
}

pub fn sender(v: &Value) -> String {
    let f = &v["from"][0];
    f["name"].as_str().filter(|s| !s.is_empty()).or(f["email"].as_str()).unwrap_or("(unknown)").to_string()
}

/// The sender as a list row names it: the display name, else the part of the address before the
/// `@` ("no.reply" for no.reply@pay.example.net, as Gmail and the conversation rows show it).
pub fn list_sender(v: &Value) -> String {
    let f = &v["from"][0];
    if let Some(name) = f["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) { return name.to_string(); }
    match f["email"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        Some(email) => email.split('@').next().filter(|local| !local.is_empty()).unwrap_or(email).to_string(),
        None => "(unknown)".into(),
    }
}

/// How unified rows show their account: Bulwark's tintListRowsByAccount (a bool there;
/// mdmail's select stores dot / tint / none). The dot needs two or more accounts.
fn account_mark(p: &crate::settings::Settings) -> &'static str {
    account_mark_of(p.prefs.get("tintListRowsByAccount"), crate::unified::several_accounts())
}

/// The mark for a stored tintListRowsByAccount value. An old `false`, or no value, is the dot.
/// The retired `showAccountDot` no longer hides it: the select alone decides.
fn account_mark_of(stored: Option<&Value>, several: bool) -> &'static str {
    let mark = match stored {
        Some(Value::Bool(true)) => "tint",
        Some(Value::String(s)) if s == "tint" => "tint",
        Some(Value::String(s)) if s == "none" => "none",
        _ => "dot",
    };
    if mark == "dot" && !several { "none" } else { mark }
}

/// Whether a list filter shows the Junk folder (no sender pictures there by default).
fn filter_in_junk(filter: &Value) -> bool {
    if let (Some(account), Some(login), Some(id)) = (filter["__sharedAccount"].as_str(),
        filter["__sharedLogin"].as_str(), filter["filter"]["inMailbox"].as_str())
    { return mailbox_role(&crate::unified::row_id(login, Some(account), id)) == "junk"; }
    filter["inMailbox"].as_str().is_some_and(|id| mailbox_role(id) == "junk")
}

pub fn in_junk(m: &Value) -> bool {
    // the row the reader opened it as (a unified row of another login or a shared account reads
    // its folders in its own account), else the server's id
    let row = m["__rowId"].as_str().or_else(|| m["id"].as_str()).unwrap_or("");
    in_junk_row(row, m)
}

/// [`in_junk`] for message `m` of list row `row`: its folders read in the row's own account.
pub fn in_junk_row(row: &str, m: &Value) -> bool {
    m["keywords"]["$junk"] == true || message_roles(row, m).iter().any(|role| role == "junk")
}

/// Metadata only. No list rebuild, preload or message load starts a picture download.
pub fn avatar_sender(m: &Value, junk_folder: bool) -> crate::avatars::Sender {
    let meta = &m["__senderAuth"];
    crate::avatars::Sender {
        id: m["id"].as_str().unwrap_or("").into(),
        email: m["from"][0]["email"].as_str().unwrap_or("").trim().to_string(),
        brand: meta["brand"].as_str().map(String::from),
        failed_dmarc: meta["failed"] == true,
        pass_hint: meta["passHint"] == true,
        fail_hint: meta["failHint"] == true,
        junk: junk_folder || m["__senderJunk"] == true || in_junk(m),
    }
}

/// One row of the message list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mail {
    /// The stable identity of a collapsed row when a new reply replaces its message.
    pub conversation: Option<String>,
    pub initials: String,
    pub color: Color,
    pub sender: String,
    pub subject: String,
    pub preview: String,
    pub time: String,
    pub unread: bool,
    pub attach: bool,
    /// The date group (or unread-first section) header above the row.
    pub header: String,
    pub threads: i32,
    /// How many emails the row stands for, as its actions take them: a conversation's every
    /// message, a similar-emails group's every member's (the selection summary counts these).
    pub emails: usize,
    pub flagged: bool,
    pub pinned: bool,
    pub answered: bool,
    pub forwarded: bool,
    pub draft: bool,
    pub checked: bool,
    pub tags: Vec<Color>,
    /// The tags' names, in the order of `tags` (the list's chips).
    pub tag_names: Vec<String>,
    pub account: String,
    pub account_color: Color,
    pub id: String,
    pub code: String,
    pub row_tint: Color,
    pub files: Vec<String>,
    /// A search hit: the highlighted subject and preview (markdown).
    pub hl: bool,
    pub hl_subject: String,
    pub hl_preview: String,
    pub avatar_sender: crate::avatars::Sender,
    /// The other messages a similar-emails group folds into this row (`crate::similar`), in
    /// list order (newest first); empty for every other row. The row is the newest member.
    pub similar: Vec<String>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static ROW_KEY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Mail {
    pub fn list_key(&self) -> String {
        #[cfg(test)]
        ROW_KEY_CALLS.with(|n| n.set(n.get() + 1));
        // a similar-emails group: its own kind of key (never a member's own row's), so a group that
        // splits, or one that a member joins or leaves at either end, is found again by its
        // members (`ui::list` rebuild), on the message the row opened first
        if !self.similar.is_empty() { return format!("\u{1e}{}", self.id); }
        self.conversation.as_ref().map_or_else(|| self.id.clone(), |id| format!("\u{1d}{id}"))
    }

    /// How many messages the row stands for as a similar-emails group (None: not a group).
    pub fn similar_count(&self) -> Option<usize> {
        (!self.similar.is_empty()).then(|| self.similar.len() + 1)
    }
}

/// Everything a row needs that is shared across the list, read once per build.
struct RowCtx {
    lp: ListPrefs,
    junk: bool,
    recipients: bool,
    tdefs: HashMap<String, Vec<crate::tags::TagDef>>,
    default_tags: Vec<crate::tags::TagDef>,
    login: String,
    unified: bool,
    mark: &'static str,
}

impl RowCtx {
    fn new(p: &crate::settings::Settings, st: &ListState) -> RowCtx {
        let lp = list_prefs_from(p);
        let junk = filter_in_junk(&st.filter);
        let recipients = crate::thread_rows::filter_mailbox(&st.filter)
            .is_some_and(|id| matches!(mailbox_role(id).as_str(), "sent" | "drafts"));
        let tdefs = p.prefs.get(crate::tags::KEY).and_then(Value::as_object).into_iter().flatten()
            .map(|(login, tags)| (login.clone(), crate::tags::parse(Some(tags)))).collect();
        let login = view_login();
        let unified = st.filter["unified"] == true;
        let mark = if unified { account_mark(p) } else { "none" };
        RowCtx { lp, junk, recipients, tdefs, default_tags: crate::tags::defaults(), login, unified, mark }
    }
}

/// A cleaned preview remembered per message so a rebuild does not redo it.
#[derive(Default)]
struct RowMemo { preview_src: String, preview: String }

thread_local! {
    /// Cleaned previews by message id, verified against the raw text they were built from.
    static ROW_CACHE: RefCell<HashMap<String, RowMemo>> = RefCell::new(HashMap::new());
}

/// `clean_preview(raw)`, computed once per message and reused across rebuilds. The raw text is
/// kept beside the result so a changed preview recomputes instead of serving a stale one, and an
/// id from an earlier list can never leak wrong data.
fn cached_preview(id: &str, raw: &str) -> String {
    ROW_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let e = c.entry(id.to_string()).or_default();
        if e.preview_src != raw { e.preview_src = raw.to_string(); e.preview = clean_preview(raw); }
        e.preview.clone()
    })
}

/// Drop cached previews other than those of the messages `keep` (the list now shown), so the
/// cache stays the size of the list rather than growing with every folder visited.
fn prune_previews<'a>(keep: impl Iterator<Item = &'a str>) {
    let keep: HashSet<&str> = keep.collect();
    ROW_CACHE.with(|c| c.borrow_mut().retain(|id, _| keep.contains(id.as_str())));
}

/// One row's data from one message. `t` is the parsed received time (computed once for the header), `header` the group
/// header, `checked` the selection state.
fn mail_row(st: &ListState, m: &Value, t: Option<DateTime<Local>>, header: &str, checked: bool, ctx: &RowCtx) -> Mail {
    let s = crate::thread_rows::participants(m, ctx.recipients).unwrap_or_else(|| list_sender(m));
    let kw = &m["keywords"];
    let id = m["id"].as_str().unwrap_or("").to_string();
    let tag_ids: std::collections::BTreeSet<&str> = crate::thread_rows::members(m)
        .flat_map(crate::tags::message_ids).collect();
    let login = crate::unified::parse_row(&id).map_or(ctx.login.as_str(), |(login, _, _)| login);
    let defs = ctx.tdefs.get(login).unwrap_or(&ctx.default_tags);
    let tags: Vec<Color> = tag_ids.iter().map(|k| tag_color(defs, k)).collect();
    let tag_names: Vec<String> = tag_ids.iter().map(|k| tag_name(defs, k)).collect();
    // the row's tint (below) still follows the first tag when the chips are hidden
    let tint_from = tags.first().copied();
    let (tags, tag_names) = if ctx.lp.tag_chips { (tags, tag_names) } else { (vec![], vec![]) };
    let acct = m["__account"].as_str().filter(|_| ctx.unified).unwrap_or("");
    let acct_color = if acct.is_empty() { None } else { Some(rgb(crate::unified::account_color(acct))) };
    let row_tint = if let (true, Some(c)) = (ctx.mark == "tint", acct_color) { c.with_alpha(0.10) } else if ctx.lp.tint_rows { tint_from.map(|c| c.with_alpha(0.12)).unwrap_or(Color::from_argb_u8(0, 0, 0, 0)) } else { Color::from_argb_u8(0, 0, 0, 0) };
    // one-time codes only for fresh mail (Bulwark: received within the last day)
    let fresh = t.as_ref().is_some_and(|t| { let age = Local::now().signed_duration_since(*t); age.num_minutes() >= -5 && age.num_hours() <= 24 });
    let subject = m["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)");
    let code = if ctx.lp.codes && fresh {
        crate::otp::find(m["subject"].as_str().unwrap_or(""), m["preview"].as_str().unwrap_or("")).unwrap_or_default()
    } else { String::new() };
    let files: Vec<String> = if ctx.lp.attachment_chips {
        let names: Vec<String> = attachment_names(m, ctx.lp.hide_inline_images);
        let mut v: Vec<String> = names.iter().take(2).cloned().collect();
        if names.len() > 2 { v.push(format!("+{}", names.len() - 2)); }
        v
    } else { vec![] };
    let preview_clean = if ctx.lp.show_preview { cached_preview(&id, m["preview"].as_str().unwrap_or("")) } else { String::new() };
    // a search hit: the server's highlighted subject and preview (SearchSnippet/get)
    let hl = crate::search_ui::styled(&id, subject, &preview_clean);
    Mail {
        conversation: crate::thread_rows::is_conversation(m).then(|| crate::thread_rows::key(m).map(String::from)).flatten(),
        initials: crate::app::initials(&sender(m)),
        color: tint(&sender(m)),
        sender: s,
        subject: subject.into(),
        preview: preview_clean,
        time: t.as_ref().map(|t| time_label_with(t, &ctx.lp)).unwrap_or_default(),
        unread: crate::thread_rows::unread(m),
        attach: crate::thread_rows::members(m).any(|m| m["hasAttachment"] == true),
        header: header.into(),
        threads: st.threads.get(m["__tkey"].as_str().or(m["threadId"].as_str()).unwrap_or("")).copied().unwrap_or(1) as i32,
        emails: crate::thread_rows::members(m).count(),
        flagged: crate::thread_rows::any_keyword(m, "$flagged"),
        pinned: crate::thread_rows::any_keyword(m, "$pinned"),
        answered: crate::thread_rows::any_keyword(m, "$answered"),
        forwarded: crate::thread_rows::any_keyword(m, "$forwarded"),
        draft: kw["$draft"].as_bool() == Some(true),
        checked,
        tags,
        tag_names,
        account: if ctx.mark == "dot" { acct.into() } else { "".into() },
        account_color: acct_color.unwrap_or(rgb(0)),
        id,
        code,
        row_tint,
        files,
        hl: hl.is_some(),
        hl_subject: hl.as_ref().map(|h| h.0.clone()).unwrap_or_default(),
        hl_preview: hl.map(|h| h.1).unwrap_or_default(),
        avatar_sender: avatar_sender(m, ctx.junk),
        similar: Vec::new(),
    }
}

/// `p`: the settings, read once for the whole list.
fn build_rows(st: &ListState, p: &crate::settings::Settings) -> Vec<Mail> { build_rows_grouped(st, p).0 }

/// The rows, and the similar-emails groups among them (each group's ids, the row's own first).
fn build_rows_grouped(st: &ListState, p: &crate::settings::Settings) -> (Vec<Mail>, Vec<Vec<String>>) {
    let ctx = RowCtx::new(p, st);
    if st.collapse {
        let shown = displayed_emails(st, ctx.lp.per_page);
        let runs = similar_runs(st, &shown, p.flag(crate::similar::KEY));
        let groups = runs.iter().filter(|r| r.len() > 1)
            .map(|r| shown[r.clone()].iter().filter_map(|m| m["id"].as_str().map(String::from)).collect()).collect();
        return (render_runs(st, &shown, &runs, &ctx), groups);
    }
    (build_rows_from(st, 0, String::new(), &ctx), Vec::new())
}

// ---------------- similar emails (`crate::similar`) ----------------

/// Whether the list folds similar emails: the switch, conversations on, the date order, and
/// not a search, Drafts or Sent.
fn similar_scope(st: &ListState, switch_on: bool) -> crate::similar::Scope {
    let folder_role = crate::thread_rows::filter_mailbox(&st.filter).map(mailbox_role);
    crate::similar::Scope {
        switch_on,
        conversations: st.collapse,
        // the list's query is ordered by the received date (newest first) whatever the view
        date_sorted: crate::jmap::list_sort()[0]["property"] == "receivedAt",
        search: st.search,
        drafts_or_sent: folder_role.as_deref().is_some_and(|role| matches!(role, "sent" | "drafts")),
    }
}

/// The rows in the order shown (`shown`) split into runs: a run of two or more is a similar-emails
/// group, every other row a run of one (all runs of one when the fold does not apply).
#[cfg(test)]
thread_local! { static FOLDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

fn similar_runs(st: &ListState, shown: &[&Value], switch_on: bool) -> Vec<std::ops::Range<usize>> {
    #[cfg(test)]
    FOLDS.with(|n| n.set(n.get() + 1));
    let single = || (0..shown.len()).map(|i| i..i + 1).collect();
    if !similar_scope(st, switch_on).applies() { return single(); }
    // a view over several folders (All mail, unified inboxes, a tag): members share the folder
    let mixed = crate::thread_rows::filter_mailbox(&st.filter).is_none();
    // another account's folders, read once per source for the whole list (not per row)
    let mut boxes: HashMap<String, Option<Vec<Value>>> = HashMap::new();
    let mut own_mail = |id: &str, m: &Value| -> bool {
        let roles = if foreign(id) {
            let key = crate::unified::row_source_key(id).unwrap_or_default();
            boxes.entry(key).or_insert_with(|| crate::unified::row_boxes(id)).as_ref()
                .map(|b| crate::unified::roles_in(b, m)).unwrap_or_default()
        } else { message_roles(id, m) };
        roles.iter().any(|r| r == "sent" || r == "drafts")
    };
    let keys: Vec<_> = shown.iter().enumerate().map(|(i, m)| {
        let size = st.threads.get(crate::thread_rows::key(m).unwrap_or("")).copied().unwrap_or(1);
        let pinned = crate::thread_rows::any_keyword(m, "$pinned");
        let zone = u8::from(pinned) | if st.unread_first.is_some() && i < st.section { 2 } else { 0 };
        // in a mixed view the user's own mail (Sent, Drafts) stays out, as those folders do
        let own = mixed && own_mail(m["id"].as_str().unwrap_or(""), m);
        crate::similar::key(m, size, zone, mixed, own)
    }).collect();
    crate::similar::runs(&keys)
}

/// The similar-emails groups the list was last drawn with (`list_rows`): what the user sees, and
/// so what every row action, menu and the reader read, never the preference as saved since (a
/// settings sync or a switch can change it before the next rebuild). Built once per rebuild, with
/// an index from each member to its group.
#[derive(Clone, Debug, Default)]
struct ShownGroups {
    /// Each group's message ids in the order shown, the row's own message first.
    groups: Vec<Vec<String>>,
    /// Member id → its group.
    of: HashMap<String, usize>,
}

impl ShownGroups {
    fn new(groups: Vec<Vec<String>>) -> ShownGroups {
        let of = groups.iter().enumerate().flat_map(|(g, ids)| ids.iter().map(move |id| (id.clone(), g))).collect();
        ShownGroups { groups, of }
    }
}

/// The shown group message `id` is in, as the list holds its members now (two or more; a member
/// that left the list since is left out, and a group left with one message is none).
fn shown_group<'a>(st: &'a ListState, id: &str) -> Option<Vec<&'a Value>> {
    let g = &st.shown.groups[*st.shown.of.get(id)?];
    let members: Vec<&Value> = g.iter().filter_map(|m| st.message(m)).collect();
    (members.len() > 1).then_some(members)
}

/// The shown group whose row is `id` (its first member).
fn shown_row_group<'a>(st: &'a ListState, id: &str) -> Option<Vec<&'a Value>> {
    shown_group(st, id).filter(|g| g[0]["id"] == id)
}

/// The group message `id` belongs to (its row's message or a folded one), as the list holds them,
/// newest first: what opening the group stacks in the reader. None: not in a group.
pub fn similar_members(id: &str) -> Option<Vec<Value>> {
    LIST.with(|l| { let l = l.borrow(); shown_group(&l, id).map(|g| g.into_iter().cloned().collect()) })
}

/// One member's part of a group's signature: its id and read state.
fn member_sig(id: &str, unread: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    unread.hash(&mut h);
    h.finish()
}

/// A signature of the shown group message `id` is in: its messages and their read state, in any
/// order (summed, nothing allocated). What the reader compares with the stack it shows after every
/// event (`similar_follow`). None: not in a group.
pub fn similar_state(id: &str) -> Option<u64> {
    LIST.with(|l| {
        let l = l.borrow();
        let g = &l.shown.groups[*l.shown.of.get(id)?];
        let (mut sig, mut n) = (0u64, 0usize);
        for m in g.iter().filter_map(|m| l.message(m)) {
            sig = sig.wrapping_add(member_sig(m["id"].as_str().unwrap_or(""), crate::thread_rows::unread(m)));
            n += 1;
        }
        (n > 1).then_some(sig)
    })
}

/// [`similar_state`] of a stack the reader made from `thread` (a [`similar_thread`]) for row `open`.
pub fn stacked_state(open: &str, thread: &[Value]) -> Option<u64> {
    if thread.len() < 2 || !thread.iter().any(|m| m["__similar"] == true) { return None; }
    Some(thread.iter().fold(0u64, |sig, m| sig.wrapping_add(member_sig(
        &crate::unified::same_source(open, m["id"].as_str().unwrap_or("")), crate::thread_rows::unread(m)))))
}

/// `ids` with each similar-emails group's row followed by the messages folded into it: what an
/// action on the rows acts on (a conversation's members are added after, `thread_rows::action_ids`).
fn with_similar(st: &ListState, ids: &[String]) -> Vec<String> {
    if st.shown.groups.is_empty() { return ids.to_vec(); }
    ids.iter().flat_map(|id| {
        let folded = shown_row_group(st, id).map(|g| g[1..].iter().filter_map(|m| m["id"].as_str().map(String::from)).collect::<Vec<_>>()).unwrap_or_default();
        std::iter::once(id.clone()).chain(folded)
    }).collect()
}

/// [`similar_members`] as the messages of a conversation, as `jmap::Client::thread_emails` answers
/// them: server ids (the members share the account, so the reader's `unified::same_source` with
/// the open row gives each its list id back), each marked `__similar` (the stack is a group, not
/// a server thread). What the reader stacks for an open group.
pub fn similar_thread(id: &str) -> Option<Vec<Value>> {
    similar_members(id).map(|group| group.into_iter().map(|mut m| {
        if let Some(real) = m["id"].as_str().map(|i| crate::unified::real_id(i).to_string()) { m["id"] = json!(real); }
        m["__similar"] = json!(true);
        m
    }).collect())
}

/// The list row of `id` as one message standing for all it holds: a similar-emails group's row is
/// its newest message with every other member (and their conversations' messages) as its
/// conversation members, so `thread_rows::unread`, `any_keyword` and the tag ticks read the whole
/// group as they read a conversation row. Any other row: its message, as [`email`].
pub fn row_view(id: &str) -> Option<Value> {
    LIST.with(|l| {
        let l = l.borrow();
        let Some(g) = shown_row_group(&l, id) else { return l.message(id).cloned() };
        let mut row = g[0].clone();
        let mut members: Vec<Value> = crate::thread_rows::siblings(g[0]).to_vec();
        members.extend(g[1..].iter().flat_map(|m| crate::thread_rows::members(m).cloned()));
        let me = row["__threadMe"].as_str().unwrap_or("").to_string();
        crate::thread_rows::attach(&mut row, members, &me);
        Some(row)
    })
}

/// How many messages the shown similar-emails group with row `id` holds (None: not a group's row).
pub fn similar_row_size(id: &str) -> Option<usize> {
    LIST.with(|l| shown_row_group(&l.borrow(), id).map(|g| g.len()))
}

/// The row of the shown similar-emails group message `id` is in, and how many it holds.
pub fn similar_row_of(id: &str) -> Option<(String, usize)> {
    LIST.with(|l| shown_group(&l.borrow(), id).map(|g| (g[0]["id"].as_str().unwrap_or("").to_string(), g.len())))
}

/// What a list gesture (an open menu, a drag) was started on: each row and the messages its
/// similar-emails group held then. The action it ends in runs only while that still holds
/// ([`frozen_holds`]): a group that grew, shrank or formed meanwhile is not acted on in its new shape.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frozen(Vec<(String, Vec<String>)>);

/// The rows `ids` as their groups are shown now (see [`Frozen`]).
pub fn freeze(ids: &[String]) -> Frozen {
    LIST.with(|l| {
        let l = l.borrow();
        Frozen(ids.iter().map(|id| (id.clone(), with_similar(&l, std::slice::from_ref(id)))).collect())
    })
}

/// Whether every row of `f` still stands for the same messages.
pub fn frozen_holds(f: &Frozen) -> bool {
    LIST.with(|l| {
        let l = l.borrow();
        f.0.iter().all(|(id, members)| with_similar(&l, std::slice::from_ref(id)) == *members)
    })
}

/// What an action refused for a list that changed under its menu or drag says.
pub const GROUP_CHANGED: &str = "The list changed while you chose. Nothing was done: check the selection and try again.";

/// The ids shown as rows of their own: not the messages folded into a group's row.
fn hidden_in_groups(st: &ListState) -> HashSet<&str> {
    st.shown.groups.iter().flat_map(|g| g[1..].iter()).map(String::as_str).collect()
}

/// The rows of a collapsed list from its runs (`similar_runs`): one row per run, a group's row
/// summing up its members.
fn render_runs(st: &ListState, shown: &[&Value], runs: &[std::ops::Range<usize>], ctx: &RowCtx) -> Vec<Mail> {
    let mut last = String::new();
    runs.iter().map(|run| {
        let i = run.start;
        let m = shown[i];
        let t = parse_time(&m["receivedAt"]);
        let header = row_header(st, i, m, t.as_ref(), &mut last, ctx);
        let mut row = mail_row(st, m, t, &header, st.checked.contains(m["id"].as_str().unwrap_or("")), ctx);
        if run.len() > 1 {
            let members: Vec<Mail> = shown[run.start + 1..run.end].iter()
                .map(|m| mail_row(st, m, parse_time(&m["receivedAt"]), "", false, ctx)).collect();
            fold_similar(&mut row, &members);
        }
        row
    }).collect()
}

/// A similar-emails group's row: the newest member's sender, subject, preview and time (`row`),
/// unread when any member is, the star, clip, pin, reply and forward marks of any member, and every
/// member's tags once, in the order of the newest member that has each.
fn fold_similar(row: &mut Mail, others: &[Mail]) {
    for o in others {
        row.emails += o.emails;
        row.unread |= o.unread;
        row.flagged |= o.flagged;
        row.pinned |= o.pinned;
        row.attach |= o.attach;
        row.answered |= o.answered;
        row.forwarded |= o.forwarded;
        for (c, name) in o.tags.iter().zip(&o.tag_names) {
            if !row.tag_names.contains(name) { row.tags.push(*c); row.tag_names.push(name.clone()); }
        }
    }
    row.similar = others.iter().map(|o| o.id.clone()).collect();
}

/// Preserve server order for anchors while navigation follows the visible pins.
fn displayed_emails(st: &ListState, per_page: usize) -> Vec<&Value> {
    let mut ordered: Vec<_> = st.emails.iter().collect();
    if st.collapse {
        let (unread, rest) = ordered.split_at_mut(st.section.min(st.emails.len()));
        for group in std::iter::once(unread).chain(rest.chunks_mut(per_page)) {
            group.sort_by_key(|m| !crate::thread_rows::any_keyword(m, "$pinned"));
        }
    }
    ordered
}

/// Rows for `st.emails[start..]`, with `last` the date group of the row just before `start`.
fn build_rows_from(st: &ListState, start: usize, last: String, ctx: &RowCtx) -> Vec<Mail> {
    render_rows(st, st.emails[start..].iter(), start, last, ctx)
}

fn render_rows<'a>(st: &ListState, messages: impl Iterator<Item = &'a Value>, start: usize, mut last: String, ctx: &RowCtx) -> Vec<Mail> {
    messages.enumerate().map(|(j, m)| {
        let i = start + j;
        let t = parse_time(&m["receivedAt"]);
        let header = row_header(st, i, m, t.as_ref(), &mut last, ctx);
        mail_row(st, m, t, &header, st.checked.contains(m["id"].as_str().unwrap_or("")), ctx)
    }).collect()
}

/// The header above the row at index `i` (message `m`, received `t`), `last` the date group of the
/// row before it (updated).
fn row_header(st: &ListState, i: usize, m: &Value, t: Option<&DateTime<Local>>, last: &mut String, ctx: &RowCtx) -> String {
    let g = if crate::thread_rows::any_keyword(m, "$pinned") { "Pinned".into() } else { t.map(group_label).unwrap_or_default() };
    if st.unread_first.is_some() {
        // Bulwark unread-first Inbox: the unread section, then everything else
        if i == 0 && st.section > 0 { "Unread".to_string() } else if i == st.section { "Everything else".to_string() } else { String::new() }
    } else if ctx.lp.group_by_date && g != *last { *last = g.clone(); g } else { String::new() }
}

/// The group header of the row at index `i` (for rebuilding one row in place).
fn header_at(st: &ListState, i: usize, ctx: &RowCtx) -> String {
    if st.unread_first.is_some() {
        return if i == 0 && st.section > 0 { "Unread".into() } else if i == st.section { "Everything else".into() } else { String::new() };
    }
    if !ctx.lp.group_by_date { return String::new(); }
    let g = |idx: usize| st.emails.get(idx).map(|m| {
        if crate::thread_rows::any_keyword(m, "$pinned") { "Pinned".into() } else { parse_time(&m["receivedAt"]).as_ref().map(group_label).unwrap_or_default() }
    }).unwrap_or_default();
    let cur = g(i);
    let prev = if i > 0 { g(i - 1) } else { String::new() };
    if cur != prev { cur } else { String::new() }
}

/// One row rebuilt from its position (a mark changed its keywords; the header is unchanged).
fn row_at(st: &ListState, i: usize, ctx: &RowCtx) -> Mail {
    let m = &st.emails[i];
    let t = parse_time(&m["receivedAt"]);
    let header = header_at(st, i, ctx);
    mail_row(st, m, t, &header, st.checked.contains(m["id"].as_str().unwrap_or("")), ctx)
}

/// Two list rows show the same thing (every field, the picture by value).
pub fn same_row(a: &Mail, b: &Mail) -> bool { a == b }

// ---------------- in-place row updates (unit-tested) ----------------

/// Set one row's checkbox from `st.checked`, without rebuilding the list.
fn set_checked_of(rows: &mut [Mail], st: &ListState, id: &str) {
    if let Some(r) = rows.iter_mut().find(|r| r.id == id) { r.checked = st.checked.contains(id); }
}

fn toggle_checked_state(st: &mut ListState, id: &str) {
    if !st.checked.remove(id) { st.checked.insert(id.to_string()); }
}

/// Toggle one message's checkbox in `st` and the matching row (a checkbox click).
fn toggle_checked_of(rows: &mut [Mail], st: &mut ListState, id: &str) {
    toggle_checked_state(st, id);
    set_checked_of(rows, st, id);
}

fn toggle_all_checked(st: &mut ListState) {
    if st.checked.is_empty() {
        // the rows: not the messages folded into a similar-emails group's row (its row stands for them)
        let checked = {
            let hidden = hidden_in_groups(st);
            st.emails.iter().filter_map(|m| m["id"].as_str().filter(|id| !hidden.contains(*id)).map(String::from)).collect()
        };
        st.checked = checked;
    } else {
        st.checked.clear();
    }
}

/// Select all / none in `st`, then set every row's checkbox in place.
fn select_all_of(rows: &mut [Mail], st: &mut ListState) {
    toggle_all_checked(st);
    for r in rows.iter_mut() { r.checked = st.checked.contains(r.id.as_str()); }
}

/// Rebuild only the rows whose id is in `ids` (a mark changed their keywords), in place.
fn refresh_marked_of(rows: &mut [Mail], st: &ListState, ids: &[String], p: &crate::settings::Settings) {
    if ids.is_empty() { return; }
    // similar-emails groups: a row is not its message's position; the rows built again replace
    // those that changed when the shape is the same (else the window's rebuild brings them)
    if st.collapse && similar_scope(st, p.flag(crate::similar::KEY)).applies() {
        let fresh = build_rows(st, p);
        if fresh.len() == rows.len() && rows.iter().zip(&fresh).all(|(a, b)| a.id == b.id && a.similar == b.similar) {
            for (row, new) in rows.iter_mut().zip(fresh) { if !same_row(row, &new) { *row = new; } }
        }
        return;
    }
    let ctx = RowCtx::new(p, st);
    let index: HashMap<&str, usize> = st.emails.iter().enumerate().filter_map(|(i, m)| m["id"].as_str().map(|id| (id, i))).collect();
    for id in ids {
        let Some(&i) = index.get(id.as_str()) else { continue };
        // the row at this position must be this message: after sign-out the rows are emptied while
        // `st` still holds the old list for a moment, and writing by position would put one
        // message's data on another's row
        let Some(old) = rows.get(i) else { continue };
        if old.id.as_str() != id.as_str() { continue; }
        let row = row_at(st, i, &ctx);
        if !same_row(old, &row) { rows[i] = row; }
    }
}

/// Build the rows appended from index `start` and push them (a load-more page). Writes nothing and
/// returns false when the rows are not that long (they were replaced, e.g. at sign-out), so the
/// page cannot land at the wrong offset; the caller rebuilds the list instead.
fn append_rows_of(rows: &mut Vec<Mail>, st: &ListState, start: usize, p: &crate::settings::Settings) -> bool {
    if rows.len() != start { return false; }
    // a page can grow the group at its edge: the list is built again (`more_landed` rebuilds)
    if st.collapse && similar_scope(st, p.flag(crate::similar::KEY)).applies() { return false; }
    let ctx = RowCtx::new(p, st);
    let last = st.emails.get(start.wrapping_sub(1)).map(|m| {
        if m["keywords"]["$pinned"] == true { "Pinned".into() } else { parse_time(&m["receivedAt"]).as_ref().map(group_label).unwrap_or_default() }
    }).unwrap_or_default();
    rows.extend(build_rows_from(st, start, last, &ctx));
    true
}

/// An image the body references by cid (not a real attachment).
pub fn is_inline_image(a: &Value) -> bool {
    a["cid"].is_string() && a["disposition"] != "attachment" && a["type"].as_str().is_some_and(|t| t.starts_with("image/"))
}

/// File names of a message's attachments; with `hide_inline` the inline images (cid-referenced
/// pictures in the body) are left out, like Bulwark's hideInlineImageAttachments.
pub fn attachment_names(m: &Value, hide_inline: bool) -> Vec<String> {
    m["attachments"].as_array().map(|a| a.iter().filter(|p| !(hide_inline && is_inline_image(p))).map(|p| p["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("attachment").to_string()).collect()).unwrap_or_default()
}

/// Bulwark density: extra-compact / compact / regular / comfortable, as a row height.
pub fn row_height(p: &crate::settings::Settings) -> f32 {
    let height = match p.str("density", "regular").as_str() {
        // the kit's .mrow.dense/.xdense (one line, no gap), .mrow (76 + 2 gap), .relaxed (40 px avatar)
        "extra-compact" => 26.0, "compact" => 32.0, "comfortable" => 86.0, _ => 78.0,
    };
    height * crate::a11y::font_scale(&p.str("fontSize", "medium")).max(1.0)
}

/// Every row of the list, from one read of the settings. A preview cache entry for a message the
/// list no longer holds is dropped: the cache stays the size of the list shown, across folder
/// switches and sign-outs.
pub fn list_rows() -> Vec<Mail> {
    let p = crate::settings::Settings::load();
    LIST.with(|l| {
        let (rows, groups) = build_rows_grouped(&l.borrow(), &p);
        // what the rows show is what the actions, menus and the reader go by
        l.borrow_mut().shown = ShownGroups::new(groups);
        prune_previews(rows.iter().flat_map(|r| std::iter::once(r.id.as_str()).chain(r.similar.iter().map(String::as_str))));
        rows
    })
}

/// More messages than are loaded.
pub fn has_more() -> bool { LIST.with(|l| { let l = l.borrow(); server_len(&l) < l.total }) }

/// The loaded rows the server's query returned (the kept extras left out).
fn server_len(st: &ListState) -> usize { st.emails.len().saturating_sub(st.extra.len()) }

/// Keep message `id` listed in this list even once its filter no longer finds it (a message
/// opened on the Unread or Starred tab, read since). Ends with the list.
pub fn keep_listed(id: &str) { LIST.with(|l| { l.borrow_mut().kept.insert(id.to_string()); }) }

/// A sync's delta applied with the kept extras stepped out (its indexes are the query's), then
/// put back where they were.
fn apply_delta_keeping(st: &mut ListState, d: &crate::jmap::ListDelta) {
    *st.by_id.get_mut() = None;
    let before = st.emails.clone();
    if !st.extra.is_empty() {
        let extra = std::mem::take(&mut st.extra);
        st.emails.retain(|m| !m["id"].as_str().is_some_and(|i| extra.contains(i)));
    }
    crate::jmap::apply_list_delta(&mut st.emails, &mut st.total, &mut st.threads, d);
    let fresh: Vec<Value> = d.emails.values().cloned().collect();
    restore_kept(st, before, &fresh);
}

/// After the rows were replaced (`before`: the rows until then): kept messages the new rows
/// lack go back where they were, as `fresh` has them if it does (their new keywords).
fn restore_kept(st: &mut ListState, before: Vec<Value>, fresh: &[Value]) {
    *st.by_id.get_mut() = None;
    if st.kept.is_empty() { return; }
    st.extra.clear();
    for (i, m) in before.into_iter().enumerate() {
        let Some(id) = m["id"].as_str().map(String::from) else { continue };
        if !st.kept.contains(&id) { continue; }
        if let Some(existing) = st.emails.iter().find(|e| e["id"] == id.as_str()
            || (crate::thread_rows::is_conversation(&m) && crate::thread_rows::key(&m).is_some_and(|key| crate::thread_rows::key(e) == Some(key)))) {
            if let Some(new_id) = existing["id"].as_str() {
                if new_id != id { st.kept.remove(&id); st.kept.insert(new_id.to_string()); }
            }
            continue;
        }
        let mut m = m;
        if let Some(f) = fresh.iter().find(|e| e["id"] == id.as_str()) {
            if crate::thread_rows::is_conversation(&m) && !crate::thread_rows::is_conversation(f) {
                let members = m["__threadMembers"].clone();
                let mut fresh = f.clone();
                fresh["__threadMembers"] = members;
                crate::thread_rows::transfer_view(&mut m, &mut fresh);
                m = fresh;
            } else { m = f.clone(); }
        }
        if let Some(members) = m.get_mut("__threadMembers").and_then(Value::as_array_mut) {
            for member in members {
                if let Some(f) = fresh.iter().find(|f| f["id"] == member["id"]) {
                    member["keywords"] = f["keywords"].clone();
                    member["mailboxIds"] = f["mailboxIds"].clone();
                }
            }
        }
        let at = i.min(st.emails.len());
        st.emails.insert(at, m);
        st.extra.insert(id);
    }
}

/// How many messages are checked.
pub fn checked_count() -> usize { LIST.with(|l| l.borrow().checked.len()) }

/// Rebuild only the rows a mark changed (read / unread / star / tag), leaving the rest alone.
pub fn refresh_rows(rows: &mut [Mail], ids: &[String]) {
    if ids.is_empty() { return; }
    let p = crate::settings::Settings::load();
    LIST.with(|l| refresh_marked_of(rows, &l.borrow(), ids, &p));
}

/// Append the rows for the emails from index `start` (the load-more page), not the whole list.
/// False when `rows` no longer has `start` rows (the list was emptied meanwhile): rebuild then.
pub fn append_rows(rows: &mut Vec<Mail>, start: usize) -> bool {
    let p = crate::settings::Settings::load();
    LIST.with(|l| append_rows_of(rows, &l.borrow(), start, &p))
}

pub type Page = Result<crate::jmap::ListPage, String>;

pub fn is_virtual(filter: &Value) -> bool { filter["scheduled"] == true || filter["unified"] == true || filter["__sharedAccount"].is_string() }

fn plain((emails, total, threads): (Vec<Value>, usize, HashMap<String, usize>)) -> crate::jmap::ListPage {
    crate::jmap::ListPage { emails, total, threads, ..Default::default() }
}

/// Bulwark's unread-first Inbox (Settings > Message list > Inbox type, `settings::inbox_type`): the
/// newest `mvUnreadSectionSize` unread messages on top, then the read ones. UI thread only.
pub fn unread_first_size(filter: &Value) -> Option<usize> {
    let p = crate::settings::Settings::load();
    if crate::settings::inbox_type(&p.prefs) != "unread-first" { return None; }
    let mb = filter["inMailbox"].as_str()?;
    if filter.as_object()?.len() != 1 || mailbox_role(mb) != "inbox" { return None; }
    Some(unread_section_size(p.int("mvUnreadSectionSize", 25)))
}

/// Bulwark UNREAD_SECTION_SIZES (default 25).
pub fn unread_section_size(v: i64) -> usize {
    match v { 5 | 10 | 15 | 20 | 25 | 50 => v as usize, _ => 25 }
}

fn and(a: &Value, b: Value) -> Value { json!({"operator": "AND", "conditions": [a, b]}) }

/// The unread section followed by the first `n` remaining messages in normal sort order.
/// The page is two queries, so it carries no sync states (a sync re-fetches it in full).
fn fetch_unread_first(c: &Client, filter: &Value, size: usize, n: usize) -> Result<(crate::jmap::ListPage, usize), String> {
    let (mut sec, _, mut threads) = c.list(and(filter, json!({"notKeyword": "$seen"})), 0, size)?;
    let k = sec.len();
    let (rest, total, th) = c.list(filter.clone(), 0, n.saturating_add(k))?;
    threads.extend(th);
    let selected: HashSet<_> = sec.iter().filter_map(|row| row["id"].as_str()).collect();
    let tail: Vec<_> = rest.into_iter().filter(|row| !row["id"].as_str().is_some_and(|id| selected.contains(id))).take(n).collect();
    for row in &mut sec { row["__unreadSection"] = json!(true); }
    sec.extend(tail);
    Ok((plain((sec, total, threads)), k))
}

/// First `n` messages of a list filter (scheduled and unified are virtual). For the unified
/// list `loaded` holds the rows already shown, so a reload asks each source for as many.
pub fn fetch_list(c: &Client, filter: Value, n: usize, loaded: &[Value], unread_first: Option<usize>, collapse: bool) -> Result<(crate::jmap::ListPage, usize), String> {
    match unread_first {
        Some(size) if collapse => fetch_unread_conversations(c, &filter, size, n),
        Some(size) => fetch_unread_first(c, &filter, size, n),
        None => fetch(c, filter, n, loaded, collapse).map(|p| (p, 0)),
    }
}

pub fn fetch_view(c: &Client, filter: Value, n: usize, loaded: &[Value], unread_first: Option<usize>, collapse: bool,
                  request: crate::mail_scope::Request) -> Result<(crate::jmap::ListPage, usize), String> {
    if filter["scheduled"] == true && request.reason.is_none() { return fetch_list(c, filter, n, loaded, unread_first, collapse); }
    if filter["unified"] == true {
        let scope = crate::unified::resolve_view(request, crate::unified::View::from_filter(&filter));
        let limits = crate::unified::positions(loaded).into_iter().map(|(key, count)| (key, count.max(page_size()))).collect();
        let (page, scope) = crate::unified::page_resolved(scope, &HashMap::new(), &limits, page_size(), collapse);
        if page.0.is_empty() && !scope.failures.is_empty() { return Err(crate::unified::source_errors(&scope.failures)); }
        let mut page = plain(page);
        page.mail_scope = Some(Arc::new(scope));
        return Ok((page, 0));
    }
    let mut scope = crate::mail_scope::ResolvedScope::local(c, &filter, request)?;
    let (mut page, section) = match scope.sources.first_mut() {
        None => (Default::default(), 0),
        Some(source) if source.no_tags => {
            let (page, section, _) = filtered_local_page(source, 0, n, collapse, unread_first)?;
            (plain(page), section)
        }
        Some(source) => fetch_list(c, resolved_filter(filter, source), n, loaded, unread_first, collapse)?,
    };
    page.mail_scope = Some(Arc::new(scope));
    Ok((page, section))
}

fn resolved_filter(mut filter: Value, source: &crate::mail_scope::Source) -> Value {
    if source.route.shared {
        filter["filter"] = source.filter.clone();
        filter
    } else { source.filter.clone() }
}

fn filtered_local_page(src: &mut crate::mail_scope::Source, pos: usize, n: usize, collapse: bool, unread_first: Option<usize>) -> Result<(crate::unified::Page, usize, bool), String> {
    let ((mut rows, total, threads), section, restarted) = src.filtered_page(pos, n, collapse, unread_first)?;
    let route = &src.route;
    if route.shared {
        let key = route.key();
        for row in &mut rows {
            crate::unified::tag_row(row, &route.user, Some(&route.account), &key);
            if let Some(members) = row["__threadMembers"].as_array_mut() {
                for member in members { crate::unified::tag_row(member, &route.user, Some(&route.account), &key); }
            }
        }
    }
    Ok(((rows, total, threads), section, restarted))
}

fn fetch_unread_conversations(c: &Client, filter: &Value, size: usize, n: usize) -> Result<(crate::jmap::ListPage, usize), String> {
    let unread = c.list_page(and(filter, json!({"notKeyword": "$seen"})), 0, None, size, true)?;
    let mut rest = c.list_page(filter.clone(), 0, None, n.saturating_add(size), true)?;
    let selected: HashMap<_, _> = unread.emails.iter().filter_map(|row| Some((crate::thread_rows::key(row)?, row))).collect();
    // The section is chosen by unread mail, while its representative and action
    // scope still come from the full folder (including read replies).
    let mut section = Vec::new();
    let mut others = Vec::new();
    for mut row in rest.emails.drain(..) {
        if let Some(unread_row) = crate::thread_rows::key(&row).and_then(|key| selected.get(key)) {
            // A very old unread reply can be outside the hydration window. Keep
            // one unread witness so the section row still displays as unread.
            if !crate::thread_rows::unread(&row) {
                let mut witness = (*unread_row).clone();
                if let Some(o) = witness.as_object_mut() {
                    o.remove("__threadMembers");
                    o.remove("__threadPartial");
                    o.remove("__threadMe");
                }
                if let Some(siblings) = row["__threadMembers"].as_array_mut() {
                    if siblings.len() == crate::thread_rows::HYDRATION_LIMIT - 1 {
                        if let Some((oldest, _)) = siblings.iter().enumerate().min_by_key(|(_, m)| crate::thread_rows::timestamp(m)) {
                            siblings.swap_remove(oldest);
                        }
                    }
                    siblings.push(witness);
                }
            }
            row["__unreadSection"] = json!(true);
            section.push(row);
        } else { others.push(row); }
    }
    // An unread message can be older than the loaded prefix. Retrieve the
    // latest row for any missing section thread from its hydrated membership.
    let found: HashSet<_> = section.iter().filter_map(crate::thread_rows::key).map(String::from).collect();
    let mut missing: Vec<Value> = unread.emails.into_iter()
        .filter(|m| crate::thread_rows::key(m).is_some_and(|key| !found.contains(key)))
        .collect();
    if !missing.is_empty() {
        let tids: Vec<_> = missing.iter().map(|m| m["threadId"].clone()).collect();
        let threads = c.get_all("Thread/get", &c.account, &tids, None)?;
        c.fill_conversations(&c.account, filter, &mut missing, &threads, rest.query_state.as_deref())?;
        for mut row in missing {
            crate::thread_rows::put_newest_first(&mut row);
            c.annotate_sender(&mut row, false);
            row["__unreadSection"] = json!(true);
            section.push(row);
        }
    }
    section.sort_by_key(|m| std::cmp::Reverse(crate::thread_rows::timestamp(m)));
    let section_len = section.len();
    section.extend(others.into_iter().take(n));
    rest.emails = section;
    rest.threads.extend(unread.threads);
    rest.can_calculate_changes = false;
    Ok((rest, section_len))
}

fn fetch(c: &Client, filter: Value, n: usize, loaded: &[Value], collapse: bool) -> Page {
    if filter["scheduled"] == true {
        c.scheduled().map(|e| { let n = e.len(); plain((e, n, HashMap::new())) })
    } else if filter["unified"] == true {
        let profiles = crate::oauth::descriptors().unwrap_or_default();
        let request = crate::mail_scope::Request::search(crate::gsearch::parse(filter["text"].as_str().unwrap_or_default()), String::new(), &profiles);
        fetch_view(c, filter, n, loaded, None, collapse, request).map(|(page, _)| page)
    } else { scoped_list_page(c, filter, 0, None, n, collapse) }
}

fn scoped_list_page(c: &Client, filter: Value, position: usize, anchor: Option<&str>, limit: usize, collapse: bool) -> Page {
    let Some(account) = filter["__sharedAccount"].as_str() else { return c.list_page(filter, position, anchor, limit, collapse); };
    let login = filter["__sharedLogin"].as_str().ok_or("The shared mailbox has no login.")?;
    crate::unified::fetch_shared(c, login, account, &filter["filter"], position, anchor, limit, collapse)
}

#[cfg(test)]
#[test]
fn shared_folder_reads_use_its_account_and_keep_bare_ids_on_the_wire() {
    let fake = Client::fake("https://mail.example.test", "own", &[], |calls| {
        Ok(calls.as_array().unwrap().iter().map(|call| {
            assert_eq!(call[1]["accountId"], "shared");
            let args = match call[0].as_str().unwrap() {
                "Email/query" => {
                    assert_eq!(call[1]["filter"], json!({"inMailbox": "box"}));
                    assert_eq!(call[1]["anchor"], "same");
                    json!({"total": 2, "ids": ["next"]})
                }
                "Email/get" => json!({"list": [{"id": "next", "threadId": "thread", "mailboxIds": {"box": true}}]}),
                "Thread/get" => json!({"list": [{"id": "thread", "emailIds": ["same", "next"]}]}),
                "Mailbox/get" => json!({"list": []}),
                other => panic!("Unexpected call {other}"),
            };
            json!([call[0], args, call[2]])
        }).collect())
    });
    fake.set_live_session(json!({"accounts": {"shared": {"accountCapabilities": {"urn:ietf:params:jmap:mail": {}}}}}));
    let login = "member@example.test";
    let key = crate::unified::row_id(login, Some("shared"), "box");
    let anchor = crate::unified::row_id(login, Some("shared"), "same");
    let page = scoped_list_page(&fake, folder_filter(&key, None), 1, Some(&anchor), 20, false).unwrap();
    assert_eq!(page.emails[0]["id"], crate::unified::row_id(login, Some("shared"), "next"));
    assert_eq!(page.threads.get(&crate::unified::row_id(login, Some("shared"), "thread")), Some(&2));
    assert!(count_deltas(&page.emails, "read", None, false, false).is_empty());
}

fn unified_text(filter: &Value) -> Option<String> {
    filter["text"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from)
}

/// The sidebar's Starred view (not a mailbox: the flagged mail of every folder).
pub const STARRED: &str = "__starred";

#[cfg(test)]
#[test]
fn shared_junk_lookup_does_not_use_a_same_named_primary_id() {
    use crate::shared_mail::{self, Account};
    use crate::unified::row_id;
    let login = "member@example.test";
    install_mailboxes("own", "scope", vec![json!({"id": "same", "role": "junk"}), json!({"id": "other", "role": "inbox"})]);
    shared_mail::install("scope".into(), login.into(), vec![Account {
            email: None,
        id: "shared".into(), name: "Team".into(), error: None,
        boxes: vec![json!({"id": "same", "role": "inbox"}), json!({"id": "other", "role": "junk"}),
            json!({"id": "bin", "role": "trash"})],
    }]);
    let m = |folder: &str| json!({"id": row_id(login, Some("shared"), "m"), "mailboxIds": {folder: true}});
    assert!(!in_junk(&m("same")));
    assert!(in_junk(&m("other")));
    assert!(in_junk(&json!({"id": "m", "mailboxIds": {"same": true}})));
    let in_trash = m("bin");
    let key = in_trash["id"].as_str().unwrap().to_string();
    set_conv_messages(vec![in_trash]);
    assert_eq!(role_groups(CONV, std::slice::from_ref(&key)), vec![("trash".into(), vec![key.clone()])]);
    set_conv_messages(vec![]);
    shared_mail::clear();
}

/// Starred: flagged mail of every folder but Trash and Spam (as the global search,
/// `gsearch::global_mail_filter`).
pub(crate) fn starred_filter() -> Value {
    let skip: Vec<String> = ["trash", "junk"].iter().filter_map(|r| role_id(r)).collect();
    if skip.is_empty() { json!({"hasKeyword": "$flagged"}) }
    else { json!({"operator": "AND", "conditions": [{"hasKeyword": "$flagged"}, {"inMailboxOtherThan": skip}]}) }
}

/// Whether a folder id is a view over several mailboxes (Starred, Scheduled, All inboxes).
pub fn is_virtual_folder(id: &str) -> bool { id.starts_with("__") || id == crate::unified::FOLDER_ID }

/// The "folder" a conversation card's action runs from (v29-thread): none of its own, so every
/// message acts from the role of its own mailboxes (`message_role`), never from the folder the
/// conversation was opened in (a card from the Inbox in a thread opened from Trash moves to
/// Trash; it is not deleted for good).
pub const CONV: &str = "__conv";

/// The action source for search results, which can belong to any mailbox.
pub const SEARCH: &str = "__search";

pub fn action_folder(folder: &str, searching: bool) -> &str {
    if searching { SEARCH } else { folder }
}

thread_local! {
    /// The open conversation's messages (the thread list: ids and mailboxes), for the roles of
    /// cards that are not rows of the list.
    static CONV_MSGS: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The reader opened (or refreshed) a conversation: its messages, for `message_role`.
pub fn set_conv_messages(v: Vec<Value>) { CONV_MSGS.with(|c| *c.borrow_mut() = v); }

/// A message of the open conversation by id (a list row or not).
pub fn conv_message(id: &str) -> Option<Value> {
    let real = crate::unified::real_id(id);
    CONV_MSGS.with(|c| c.borrow().iter().find(|m| m["id"] == id || m["id"] == real).cloned())
}

/// The role an action on `ids` acts from: the open folder's, or in a view over several
/// mailboxes the messages' own mailbox's (when they share one role; "" when they do not).
pub fn acting_role(folder: &str, ids: &[String]) -> String {
    if !is_virtual_folder(folder) { return mailbox_role(folder); }
    let mut roles = ids.iter().map(|i| message_role(i));
    let Some(first) = roles.next() else { return String::new() };
    if roles.all(|r| r == first) { first } else { String::new() }
}

/// The action the Spam key and button send for `role`: Not spam in Junk, else Report spam.
pub fn spam_action<'a>(action: &'a str, role: &str) -> &'a str {
    if action == "spam" && role == "junk" { "notspam" } else { action }
}

/// The role a message acts from: "trash" or "junk" only when that is the one mailbox it is in,
/// else the first other role among its mailboxes ("" for a folder of the user's own).
pub fn message_role(id: &str) -> String {
    LIST.with(|l| l.borrow().message(id).map(|m| roles_role(&message_roles(id, m))))
        .or_else(|| conv_message(id).map(|m| roles_role(&message_roles(id, &m)))).unwrap_or_default()
}

/// The roles of the folders message `m` (list row `id`) is in, read in its own account: the
/// active account's folders for its own rows, the source's for a unified row of another login or
/// a shared account (unknown there: none, so nothing is taken for Trash or Spam).
pub fn message_roles(id: &str, m: &Value) -> Vec<String> {
    if foreign(id) {
        return crate::unified::row_boxes(id).map(|b| crate::unified::roles_in(&b, m)).unwrap_or_default();
    }
    m["mailboxIds"].as_object().map(|o| o.iter().filter(|(_, member)| **member == true)
        .map(|(id, _)| mailbox_role(id)).collect()).unwrap_or_default()
}

/// Which cards belong in the conversation before the reader lays them out.
pub fn conversation_visibility(open: &str, thread: &[Value], show_away: bool) -> (Vec<Value>, usize, usize) {
    if show_away { return (thread.to_vec(), 0, 0); }
    let (mut trash, mut junk) = (0, 0);
    let shown = thread.iter().filter(|m| {
        let real = crate::unified::real_id(open);
        if m["id"] == real || m["id"] == open { return true; }
        let id = crate::unified::same_source(open, crate::unified::real_id(m["id"].as_str().unwrap_or("")));
        let roles = message_roles(&id, m);
        let away = !roles.is_empty() && roles.iter().all(|r| r == "trash" || r == "junk");
        if away { if roles.iter().any(|r| r == "junk") { junk += 1; } else { trash += 1; } }
        !away
    }).cloned().collect();
    (shown, trash, junk)
}

/// Whether list row `id` is a message of another account than the one on screen: a unified row of
/// another login, or of a shared account. Its ids and folders are that account's; every write on
/// it goes through that login, to that account.
pub fn foreign(id: &str) -> bool {
    match crate::unified::parse_row(id) {
        None => false,
        Some((user, shared, _)) => shared.is_some() || user != crate::unified::active_user(),
    }
}

fn roles_role(roles: &[String]) -> String {
    if roles.len() == 1 && (roles[0] == "trash" || roles[0] == "junk") { return roles[0].clone(); }
    roles.iter().find(|r| !r.is_empty() && *r != "trash" && *r != "junk").cloned().unwrap_or_default()
}

/// The messages of an action grouped by the role they act from (one group outside a view over
/// several mailboxes), in first-seen order.
pub fn role_groups(folder: &str, ids: &[String]) -> Vec<(String, Vec<String>)> {
    if !is_virtual_folder(folder) { return vec![(mailbox_role(folder), ids.to_vec())]; }
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for id in ids {
        let r = message_role(id);
        match out.iter_mut().find(|(g, _)| *g == r) {
            Some((_, v)) => v.push(id.clone()),
            None => out.push((r, vec![id.clone()])),
        }
    }
    out
}

#[cfg(test)]
mod role_tests {
    use super::{acting_role, archive_slot, mailbox_role, trash_scope, confirm_groups, delete_destroys, role_groups, roles_role, set_conv_messages, BOXES, CONFIRM_BULK, CONFIRM_PAUSE, CONV};
    use serde_json::json;

    /// The Opus review's data-loss case: a conversation opened from Trash, Delete on its Inbox
    /// card. The card acts from its own mailbox: it goes to Trash, it is not destroyed.
    #[test]
    fn a_card_acts_from_its_own_mailbox_not_the_folder_shown() {
        BOXES.with(|b| b.borrow_mut().list = vec![json!({"id": "mb-in", "role": "inbox"}), json!({"id": "mb-tr", "role": "trash"}), json!({"id": "mb-jk", "role": "junk"})]);
        set_conv_messages(vec![
            json!({"id": "c-in", "mailboxIds": {"mb-in": true}}),
            json!({"id": "c-tr", "mailboxIds": {"mb-tr": true}}),
            json!({"id": "c-jk", "mailboxIds": {"mb-jk": true}}),
        ]);
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(acting_role(CONV, &ids(&["c-in"])), "inbox");
        assert!(!delete_destroys(&acting_role(CONV, &ids(&["c-in"]))));
        // a card that is in Trash is deleted for good, as in Trash itself; one in Junk acts from Junk
        assert_eq!(acting_role(CONV, &ids(&["c-tr"])), "trash");
        assert!(delete_destroys(&acting_role(CONV, &ids(&["c-tr"]))));
        assert_eq!(acting_role(CONV, &ids(&["c-jk"])), "junk");
        assert_eq!(role_groups(CONV, &ids(&["c-in", "c-tr", "c-jk"])).len(), 3);
        // the folder shown never decides: Trash's role is not the card's
        assert_eq!(acting_role("mb-tr", &ids(&["c-in"])), "trash");
        // a card the conversation does not know acts as from a folder of the user's own (never destroyed)
        assert_eq!(acting_role(CONV, &ids(&["nope"])), "");
        set_conv_messages(Vec::new());
        BOXES.with(|b| b.borrow_mut().list.clear());
    }

    /// Wave 3 (Bulwark 1.22.2): in Archive the Archive slot moves to the Inbox; in Trash it
    /// restores to the folder the message left, or the Inbox when that is gone or unknown.
    #[test]
    fn archive_slot_moves_to_inbox_from_archive_and_restores_from_trash() {
        BOXES.with(|b| b.borrow_mut().list = vec![json!({"id": "w3-in", "role": "inbox"}), json!({"id": "w3-ar", "role": "archive"}),
            json!({"id": "w3-tr", "role": "trash"}), json!({"id": "w3-work", "role": null}), json!({"id": "w3-ro", "role": null, "myRights": {"mayAddItems": false}})]);
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let roles = |f: &str| mailbox_role(f);
        crate::trash_origin::remember(&trash_scope(), &[("w3-a".into(), json!({"w3-work": true}).as_object().unwrap().clone()),
            ("w3-b".into(), json!({"w3-ro": true}).as_object().unwrap().clone())], &roles);
        assert_eq!(archive_slot("archive", true, &ids(&["m"])), Some(("move:w3-in".to_string(), "Move to Inbox")));
        assert_eq!(archive_slot("trash", true, &ids(&["w3-a"])), Some(("move:w3-work".to_string(), "Restore")));
        // the folder takes no mail: the Inbox; an unknown message: the Inbox
        assert_eq!(archive_slot("trash", true, &ids(&["w3-b"])), Some(("move:w3-in".to_string(), "Restore")));
        assert_eq!(archive_slot("trash", true, &ids(&["w3-zz"])), Some(("move:w3-in".to_string(), "Restore")));
        assert_eq!(archive_slot("trash", true, &ids(&["w3-a", "w3-zz"])), Some(("move:w3-in".to_string(), "Restore")));
        // anywhere else, or another account's rows: Archive as before
        assert_eq!(archive_slot("inbox", true, &ids(&["m"])), None);
        assert_eq!(archive_slot("archive", false, &ids(&["m"])), None);
        BOXES.with(|b| b.borrow_mut().list.clear());
    }

    /// v31-xacct: another account's message (a unified row) acts from the role of its own
    /// account's folder, never from the folder that has the same short id on screen.
    #[test]
    fn another_accounts_card_acts_from_its_own_accounts_folders() {
        // on screen "x1" is the Inbox; in the other login's account "x1" is its Trash
        BOXES.with(|b| b.borrow_mut().list = vec![json!({"id": "x1", "role": "inbox"}), json!({"id": "x2", "role": "trash"})]);
        crate::unified::remember_boxes("xacct-role@example.test", vec![json!({"id": "x1", "role": "trash"}), json!({"id": "x2", "role": "inbox"})]);
        let other = |id: &str| crate::unified::row_id("xacct-role@example.test", None, id);
        set_conv_messages(vec![json!({"id": "r1", "mailboxIds": {"x1": true}}), json!({"id": "r2", "mailboxIds": {"x2": true}})]);
        assert_eq!(acting_role(CONV, &[other("r1")]), "trash");
        assert!(delete_destroys(&acting_role(CONV, &[other("r1")])));
        assert_eq!(acting_role(CONV, &[other("r2")]), "inbox", "not destroyed: its own account has it in the Inbox");
        // a source not read in this run: no role, so nothing counts as Trash
        let unknown = crate::unified::row_id("xacct-unread@example.test", None, "r1");
        assert_eq!(acting_role(CONV, &[unknown]), "");
        // the account on screen's own messages keep its folders
        assert_eq!(acting_role(CONV, &["r1".to_string()]), "inbox");
        set_conv_messages(Vec::new());
        BOXES.with(|b| b.borrow_mut().list.clear());
    }

    fn g(role: &str, ids: &[&str]) -> (String, Vec<String>) { (role.into(), ids.iter().map(|s| s.to_string()).collect()) }

    fn after_double_click_pause() {
        CONFIRM_BULK.with(|x| x.borrow_mut().as_mut().unwrap().0 -= CONFIRM_PAUSE);
    }

    #[test]
    fn a_mixed_delete_that_destroys_asks_once_whatever_the_count() {
        for groups in [vec![g("inbox", &["a"]), g("trash", &["b"])], vec![g("inbox", &["a", "c"]), g("trash", &["b", "d"])]] {
            CONFIRM_BULK.with(|x| *x.borrow_mut() = None);
            let q = confirm_groups(&groups, "delete").unwrap_err();
            assert!(q.contains("for good") && q.contains("to Trash"), "{q}");
            after_double_click_pause();
            // the second press goes through, once for the whole selection
            assert!(confirm_groups(&groups, "delete").is_ok());
            // and the arm is spent: the next delete asks again
            assert!(confirm_groups(&groups, "delete").is_err());
            CONFIRM_BULK.with(|x| *x.borrow_mut() = None);
        }
    }

    #[test]
    fn the_second_press_confirms_only_the_same_action_on_the_same_selection() {
        use super::confirm_action;
        let ids = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        CONFIRM_BULK.with(|x| *x.borrow_mut() = None);
        assert!(confirm_action(&ids(&["a", "b"]), "delete", true).is_err());
        // another selection asks anew (and arms for itself)
        assert!(confirm_action(&ids(&["a", "c"]), "delete", true).is_err());
        after_double_click_pause();
        assert!(confirm_action(&ids(&["c", "a"]), "delete", true).is_ok(), "the same selection, in any order");
        // a single delete for good asks too
        assert!(confirm_action(&ids(&["a"]), "delete", true).unwrap_err().contains("for good"));
        after_double_click_pause();
        assert!(confirm_action(&ids(&["a"]), "delete", true).is_ok());
        assert!(confirm_action(&ids(&["a"]), "delete", false).is_ok(), "a single move to Trash does not ask");
        CONFIRM_BULK.with(|x| *x.borrow_mut() = None);
    }

    #[test]
    fn a_fast_second_delete_does_not_confirm_or_restart_the_wait() {
        use super::{ask_once_at, CONFIRM_WINDOW};
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let ask = |now| ask_once_at("delete:test", true, now, || "ask".into());
        assert!(ask(start).is_err());
        assert!(ask(start + Duration::from_millis(200)).is_err());
        assert!(ask(start + CONFIRM_PAUSE).is_ok());
        assert!(ask(start + CONFIRM_PAUSE).is_err());
        assert!(ask(start + CONFIRM_PAUSE + CONFIRM_WINDOW).is_err());
        CONFIRM_BULK.with(|x| *x.borrow_mut() = None);
    }

    fn v(x: &[&str]) -> Vec<String> { x.iter().map(|s| s.to_string()).collect() }
    #[test]
    fn trash_or_junk_only_when_alone() {
        assert_eq!(roles_role(&v(&["trash"])), "trash");
        assert_eq!(roles_role(&v(&["junk"])), "junk");
        assert_eq!(roles_role(&v(&["trash", "inbox"])), "inbox");
        assert_eq!(roles_role(&v(&["", "trash"])), "");
        assert_eq!(roles_role(&v(&["archive"])), "archive");
    }
}

/// The list filter for a folder (virtual folders included), optionally searched.
pub fn folder_filter(folder: &str, text: Option<&str>) -> Value {
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    if let Some((login, account, id)) = crate::shared_mail::folder_ref(folder) {
        let filter = match text {
            Some(t) => crate::gsearch::mailbox_search_filter(t, Some(id), |role| {
                crate::shared_mail::destinations(account).into_iter().find(|f| mailbox_role(&f.id) == role)
                    .map(|f| crate::unified::real_id(&f.id).to_string())
            }),
            None => json!({"inMailbox": id}),
        };
        return json!({"__sharedAccount": account, "__sharedLogin": login, "filter": filter});
    }
    match (folder, text) {
        (crate::shared_mail::ALL_MAIL, t) => json!({"unified": true, "allMail": true, "text": t}),
        (crate::unified::UNREAD_FOLDER, t) => json!({"unified": true, "unifiedView": "unread", "text": t}),
        (crate::unified::STARRED_FOLDER, t) => json!({"unified": true, "unifiedView": "starred", "text": t}),
        (crate::unified::FOLDER_ID, t) => json!({"unified": true, "text": t}),
        ("__scheduled", _) => json!({"scheduled": true}),
        (STARRED, None) => starred_filter(),
        (STARRED, Some(t)) if crate::gsearch::parse(t).mailbox_role.is_some() =>
            and(&json!({"hasKeyword": "$flagged"}), crate::gsearch::mailbox_search_filter(t, None, role_id)),
        (STARRED, Some(t)) => json!({"operator": "AND", "conditions": [starred_filter(), crate::gsearch::mailbox_search_filter(t, None, role_id)]}),
        // the query syntax (from:, has:attachment, before:, in:trash, ...) as JMAP conditions
        (f, Some(t)) => crate::gsearch::mailbox_search_filter(t, Some(f), role_id),
        (f, None) => json!({"inMailbox": f}),
    }
}

/// Whether the shown list is the unified one.
pub fn showing_unified() -> bool { LIST.with(|l| l.borrow().filter["unified"] == true) }

pub fn showing_aggregate_mail() -> bool {
    LIST.with(|l| {
        let l = l.borrow();
        l.filter["unified"] == true || l.filter["__sharedAccount"].is_string()
    })
}

/// Forget the open list and invalidate every page still in flight: a new list, as at sign-out
/// (which also empties the model itself) or when the unified folder is turned off. The generation
/// bump is what a load-more, a sync or a reload started before now checks.
pub fn forget_list() {
    crate::search_ui::highlight_query("");
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        let generation = l.generation + 1;
        *l = ListState { generation, ..Default::default() };
    });
    UNCONFIRMED.with(|u| u.borrow_mut().clear());
    ABSENT.with(|a| a.borrow_mut().clear());
    // the cleaned previews are the previous account's mail
    prune_previews(std::iter::empty::<&str>());
}

/// Clear all UI-thread mail data before publishing a different login.
pub fn forget_account_view() {
    forget_list();
    set_conv_messages(Vec::new());
    crate::search_ui::clear_snippets();
    BOXES.with(|boxes| *boxes.borrow_mut() = BoxState::default());
    set_tag_counts(HashMap::new());
}

/// A first page to load (see [`start_list`]).
pub struct ListLoad { pub generation: u64, pub filter: Value, pub page: usize, pub unread_first: Option<usize>, pub collapse: bool }

pub fn collapse_threads(filter: &Value) -> bool {
    filter["scheduled"] != true && !crate::settings::bool_pref("disableThreading", false)
}

/// Start loading the first page of a list (folder, tag or search filter): the state takes the new
/// filter now, and a page of the list before is dropped when it lands. UI thread; then
/// [`fetch_list`] on a worker and [`list_loaded`].
pub fn start_list(filter: Value) -> ListLoad {
    start_view(filter, Default::default())
}

pub fn start_view(filter: Value, request: crate::mail_scope::Request) -> ListLoad {
    let collapse = collapse_threads(&filter);
    let (generation, unread_first) = LIST.with(|l| {
        let mut l = l.borrow_mut();
        l.generation += 1;
        l.filter = filter.clone();
        l.request = request;
        l.scope = None;
        l.collapse = collapse;
        l.checked.clear();
        l.kept.clear();
        l.tag_departures.clear();
        l.extra.clear();
        l.release.clear();
        l.cached = None;
        l.uncacheable = false;
        l.search = false;
        l.shown = ShownGroups::default();
        // the rows and states still belong to the previous list: a sync before the first page
        // arrives must not run the new filter against them
        l.sync = None;
        l.query_state = None;
        l.loading = true;
        // a reload still on its way is the previous list's and will not be counted down
        l.reloading = 0;
        l.unread_first = unread_first_size(&filter);
        (l.generation, l.unread_first)
    });
    crate::search_ui::clear_snippets();
    ListLoad { generation, filter, page: page_size(), unread_first, collapse }
}

pub fn list_request() -> crate::mail_scope::Request { LIST.with(|l| l.borrow().request.clone()) }

/// The first page landed (UI thread). None: another list was started meanwhile. Some(Ok(ids)):
/// the listed ids (for their search snippets); Some(Err): the list is empty and why.
pub fn list_loaded(c: &Client, generation: u64, res: Result<(crate::jmap::ListPage, usize), String>) -> Option<Result<Vec<String>, String>> {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.generation != generation { return None; }
        l.loading = false;
        Some(match res {
            Ok((p, section)) => {
                l.scope = p.mail_scope.clone();
                if l.filter["unified"] != true {
                    if let Some(source) = p.mail_scope.as_ref().and_then(|scope| scope.sources.first()) {
                        l.filter = resolved_filter(l.filter.clone(), source);
                    }
                }
                l.sync = states_of(c, &p); l.query_state = p.query_state;
                *l.emails_mut() = p.emails; l.total = p.total; l.threads = p.threads; l.section = section;
                Ok(l.emails.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
            }
            Err(e) => { l.emails_mut().clear(); l.total = 0; l.section = 0; l.sync = None; Err(e) }
        })
    })
}

/// A first page that did not come from a server (the demo data source, `src/ui/demo.rs`): as
/// [`list_loaded`], without the states a sync would start from. None: another list was started
/// meanwhile; otherwise the listed ids.
pub fn list_landed_local(generation: u64, page: crate::jmap::ListPage) -> Option<Vec<String>> {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.generation != generation { return None; }
        l.loading = false;
        l.sync = None;
        *l.emails_mut() = page.emails;
        l.total = page.total;
        l.threads = page.threads;
        l.section = 0;
        Some(l.emails.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
    })
}

/// A first page that could not be had (the demo's simulated offline load): as [`list_loaded`]'s
/// failure. False: another list was started meanwhile.
pub fn list_failed_local(generation: u64) -> bool {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.generation != generation { return false; }
        l.loading = false;
        l.emails_mut().clear(); l.total = 0; l.section = 0; l.sync = None;
        true
    })
}

/// How many messages the open list has in all (the server's count), and how many are loaded.
pub fn list_counts() -> (usize, usize) { LIST.with(|l| { let l = l.borrow(); (l.total, l.emails.len()) }) }

/// A list is being loaded and its first page has not landed.
pub fn list_loading() -> bool { LIST.with(|l| l.borrow().loading) }

/// The open list's first page as it is now (marks and syncs applied), for the preload cache
/// (`listcache`) to show it again at once: its key's filter and unread-first size, the page and
/// the unread section. None while a page loads, for a list with no rows or a search.
pub fn first_page_snapshot() -> Option<(Value, Option<usize>, crate::jmap::ListPage, usize)> {
    LIST.with(|l| {
        let l = l.borrow();
        if l.loading || l.uncacheable || l.emails.is_empty() || !l.filter["text"].is_null() || l.filter["unified"] == true { return None; }
        let n = page_size().max(l.section);
        let emails: Vec<Value> = l.emails.iter().take(n).cloned().collect();
        let threads = emails.iter().filter_map(crate::thread_rows::key).filter_map(|t| l.threads.get(t).map(|n| (t.to_string(), *n))).collect();
        let s = l.sync.as_ref();
        let page = crate::jmap::ListPage {
            total: l.total, threads, emails,
            query_state: s.map(|s| s.query.clone()), email_state: s.map(|s| s.email.clone()), thread_state: s.map(|s| s.thread.clone()),
            can_calculate_changes: s.is_some(),
            mail_scope: None,
        };
        Some((l.filter.clone(), l.unread_first, page, l.section))
    })
}

/// A first page that was fetched again behind a cached one (the same list, the generation the
/// cached page was shown for): its rows replace the cached ones. False when another list was
/// started meanwhile. UI thread; the caller rebuilds the rows keeping the place (`list_changed`).
pub fn list_refreshed(c: &Client, generation: u64, res: Result<(crate::jmap::ListPage, usize), String>) -> bool {
    // more pages were paged in meanwhile: the first page would cut them off
    // (compared with the rows the cached page had, not with today's page size)
    if LIST.with(|l| { let l = l.borrow(); l.generation != generation || l.emails.len() > l.cached.map_or_else(|| page_size().max(l.section), |c| c.0) }) { return false; }
    // an action taken on the cached rows is newer than this answer, which was asked before it:
    // the rows stay and the action's own sync brings them up to date
    // (a newer view of the list - a sync, a reload - cleared `cached`: it wins over this answer)
    if LIST.with(|l| { let l = l.borrow(); l.cached.is_none_or(|c| c.1 != l.actions) }) { return false; }
    if res.is_err() { return false; }
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        l.cached = None;
        l.syncs += 1;
    });
    list_loaded(c, generation, res).is_some()
}

/// The unread-first section size of the open list (None: not an unread-first list). UI thread.
pub fn list_unread_first() -> Option<usize> { LIST.with(|l| l.borrow().unread_first) }

pub fn list_collapsed() -> bool { LIST.with(|l| l.borrow().collapse) }

/// A cached first page was just shown (`list_loaded`): its refresh may replace it only while
/// no more rows were paged in and no local action ran since.
/// The list just started is not one to keep in the preload cache (a search). UI thread.
pub fn mark_uncacheable(generation: u64) {
    LIST.with(|l| { let mut l = l.borrow_mut(); if l.generation == generation { l.uncacheable = true; } });
}

/// The list just started is a search's results: never kept by the preload, and no similar-emails
/// groups (each hit stands alone, `crate::similar`). UI thread.
pub fn mark_search(generation: u64) {
    mark_uncacheable(generation);
    LIST.with(|l| { let mut l = l.borrow_mut(); if l.generation == generation { l.search = true; } });
}

pub fn note_cached_shown(generation: u64) {
    LIST.with(|l| { let mut l = l.borrow_mut(); if l.generation == generation { l.cached = Some((l.emails.len(), l.actions)); } });
}

/// The ids of the loaded list.
pub fn list_ids() -> Vec<String> {
    LIST.with(|l| l.borrow().emails.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
}

pub(crate) fn visit_list_messages(mut visit: impl FnMut(&str, &Value)) {
    LIST.with(|list| {
        for row in &list.borrow().emails {
            for message in crate::thread_rows::members(row) {
                if let Some(id) = message["id"].as_str() { visit(id, message); }
            }
        }
    });
}

/// Keep a checked conversation checked when a new reply becomes its list representative.
fn retain_selection(st: &mut ListState, before: &[Value]) {
    let old: HashSet<_> = before.iter()
        .filter(|m| m["id"].as_str().is_some_and(|id| st.checked.contains(id)))
        .filter_map(crate::thread_rows::key).collect();
    st.checked = st.emails.iter().filter_map(|m| {
        let id = m["id"].as_str()?;
        (st.checked.contains(id) || (st.collapse && crate::thread_rows::key(m).is_some_and(|k| old.contains(k))))
            .then(|| id.to_string())
    }).collect();
}

/// The next page to load (see [`start_more`]).
pub struct MoreLoad {
    generation: u64,
    removals: u64,
    syncs: u64,
    filter: Value,
    request: crate::mail_scope::Request,
    pos: usize,
    anchor: Option<String>,
    total: usize,
    query_state: Option<String>,
    loaded: Arc<HashSet<String>>,
    unified: Option<HashMap<String, usize>>,
    scope: Option<Arc<crate::mail_scope::ResolvedScope>>,
    collapse: bool,
    unread_first: Option<usize>,
}

impl MoreLoad {
    /// Where the page starts in the list (a source that is not a server pages by it: the demo).
    pub fn pos(&self) -> usize { self.pos }
}

/// Start loading the next page; None while one loads or when everything is loaded. UI thread.
pub fn start_more() -> Option<MoreLoad> {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.loading || server_len(&l) >= l.total || tag_write_pending(&l.filter) { return None; }
        // an emptied list pages from the top without a row to anchor to: once the server has
        // dropped the rows, or they would come back
        if l.emails.is_empty() && (l.syncing || l.reloading > 0 || removal_write_pending(l.generation)) { return None; }
        l.loading = true;
        let unified = (l.filter["unified"] == true).then(|| crate::unified::positions(&l.emails));
        let (filter, pos, anchor) = if l.unread_first.is_some() {
            (l.filter.clone(), server_len(&l).saturating_sub(l.section), None)
        } else {
            // the anchor is the last row the query returned (a kept extra is not in it)
            let anchor = l.emails.iter().rev().filter_map(|m| m["id"].as_str()).find(|i| !l.extra.contains(*i)).map(String::from);
            (l.filter.clone(), server_len(&l), anchor)
        };
        let loaded = l.emails.iter().filter_map(|m| m["id"].as_str()).filter(|id| !l.extra.contains(*id)).map(str::to_owned).collect();
        Some(MoreLoad { generation: l.generation, removals: l.removals, syncs: l.syncs, filter, request: l.request.clone(), pos, anchor,
            total: l.total, query_state: l.query_state.clone(), loaded: Arc::new(loaded),
            unified, scope: l.scope.clone(), collapse: l.collapse, unread_first: l.unread_first })
    })
}

pub type MorePage = Result<(crate::jmap::ListPage, crate::unified::SourceFailures), String>;

/// Fetch the next page (blocking: a worker thread).
pub fn fetch_more(c: &Client, m: &MoreLoad) -> MorePage {
    if m.unified.is_none() {
        if let Some(mut scope) = m.scope.as_deref().cloned() {
            scope.restarted.clear();
            if let Some(source) = scope.sources.first_mut().filter(|source| source.no_tags) {
                let (pos, size) = if m.unread_first.is_some() { (0, m.pos.saturating_add(page_size())) } else { (m.pos, page_size()) };
                let (page, _, restarted) = filtered_local_page(source, pos, size, m.collapse, m.unread_first)?;
                if restarted { scope.restarted.insert(source.route.key()); }
                let mut page = plain(page);
                page.mail_scope = Some(Arc::new(scope));
                return Ok((page, HashMap::new()));
            }
        } else {
            return restart_local_page(c, m);
        }
    }
    if let Some(size) = m.unread_first {
        let count = m.pos.saturating_add(page_size());
        let result = if m.collapse { fetch_unread_conversations(c, &m.filter, size, count) }
            else { fetch_unread_first(c, &m.filter, size, count) };
        return result.map(|(p, _)| (p, HashMap::new()));
    }
    match &m.unified {
        // unified: each source continues after its own loaded rows (Bulwark positionsByAccount)
        Some(pos) => {
            let scope = m.scope.as_deref().ok_or("The list scope is unavailable.")?.clone();
            let (page, scope) = crate::unified::page_resolved_with(scope, pos, &HashMap::new(), page_size(), m.collapse, m.loaded.clone());
            let failures = scope.failures.clone();
            let mut page = plain(page);
            page.mail_scope = Some(Arc::new(scope));
            Ok((page, failures))
        }
        // anchored after the last loaded message (RFC 8620 §5.5), so new mail cannot shift the page
        None => {
            let mut filter = m.filter.clone();
            if let Some(source) = m.scope.as_ref().and_then(|scope| scope.sources.first()) {
                if m.unread_first.is_none() { filter = resolved_filter(filter, source); }
            }
            let page = match scoped_list_page(c, filter, m.pos, m.anchor.as_deref(), page_size(), m.collapse) {
                Err(error) if error == crate::jmap::LIST_PAGE_STALLED => return restart_local_page(c, m),
                result => result?,
            };
            if page.total != m.total || page.query_state != m.query_state
                || page.emails.iter().any(|mrow| mrow["id"].as_str().is_some_and(|id| m.loaded.contains(id)))
                || (page.emails.is_empty() && m.pos < page.total) {
                return restart_local_page(c, m);
            }
            Ok((page, HashMap::new()))
        }
    }
}

/// Verify a cached or shifted query through the requested scroll depth before using it for actions.
fn restart_local_page(c: &Client, m: &MoreLoad) -> MorePage {
    let (mut page, _) = fetch_view(c, m.filter.clone(), m.pos.saturating_add(page_size()), &[], m.unread_first, m.collapse, m.request.clone())?;
    if let Some(scope) = page.mail_scope.as_mut() {
        let scope = Arc::make_mut(scope);
        scope.restarted.insert(crate::unified::source_key(c.login_key(), m.filter["__sharedAccount"].as_str()));
    }
    Ok((page, HashMap::new()))
}

/// What a landed page asks of the rows.
#[derive(Debug, PartialEq)]
pub enum MoreLanded {
    /// Another list was started meanwhile (or the page failed): nothing changes.
    Dropped,
    /// Rows from this index on are new ([`append_rows`]).
    Append(usize),
    /// The rows were merged (unified list): rebuild them.
    Rebuild,
}

/// The next page landed (UI thread). Returns any error to show alongside the rows.
pub fn more_loaded(m: &MoreLoad, res: MorePage) -> (MoreLanded, Option<String>) {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.generation != m.generation { return (MoreLanded::Dropped, None); }
        l.loading = false;
        if l.removals != m.removals || l.syncs != m.syncs { return (MoreLanded::Dropped, None); }
        let (mut p, failures) = match res {
            Ok(result) => result,
            Err(error) => { l.scope = None; return (MoreLanded::Rebuild, Some(error)); }
        };
        let restarted = p.mail_scope.as_ref().map(|scope| &scope.restarted);
        let error = (!failures.is_empty()).then(|| crate::unified::source_errors(&failures));
        *l.by_id.get_mut() = None;
        // a page of another list state: the rows no longer form one snapshot, so the next sync
        // re-queries in full
        if l.query_state != p.query_state { l.sync = None; }
        l.query_state = p.query_state.take();
        let before = l.emails.len();
        let replaced = m.unread_first.is_some()
            || (m.unified.is_none() && restarted.is_some_and(|sources| !sources.is_empty()));
        let landed = if replaced {
            if !failures.is_empty() {
                p.emails.extend(l.emails.iter().filter(|row| {
                    row["__src"].as_str().is_some_and(|key| failures.contains_key(key))
                }).cloned());
                crate::unified::merge_sorted(&mut p.emails);
            }
            let fresh = p.emails;
            let before = std::mem::replace(&mut l.emails, fresh.clone());
            l.section = fresh.iter().take_while(|row| row["__unreadSection"] == true).count();
            retain_selection(&mut l, &before);
            restore_kept(&mut l, before, &fresh);
            MoreLanded::Rebuild
        } else if l.filter["unified"] == true {
            // merge cursor: rows from every source, re-ordered by time
            let before = restarted.filter(|sources| !sources.is_empty()).map(|sources| {
                let before = l.emails.clone();
                l.emails.retain(|m| m["__src"].as_str().is_none_or(|key| !sources.contains(key)));
                l.threads.retain(|id, _| crate::unified::parse_row(id).is_none_or(|(login, account, _)| {
                    !sources.contains(&crate::unified::source_key(login, account))
                }));
                before
            });
            l.emails.extend(p.emails);
            crate::unified::merge_sorted(&mut l.emails);
            if let Some(before) = before {
                retain_selection(&mut l, &before);
                let fresh = l.emails.clone();
                restore_kept(&mut l, before, &fresh);
            }
            MoreLanded::Rebuild
        } else {
            let identity = |m: &Value| {
                let id = m["id"].as_str().unwrap_or("");
                if m.get("__threadMembers").is_some() {
                    return crate::thread_rows::key(m).map_or_else(|| id.to_string(), |key| format!("\u{1d}{key}"));
                }
                id.to_string()
            };
            let mut have: HashSet<_> = l.emails.iter().map(identity).collect();
            l.emails.extend(p.emails.into_iter().filter(|m| have.insert(identity(m))));
            // the page appended after the loaded rows: build only those (when the list was empty,
            // rebuild so similar-emails groups and previews follow the fresh first page)
            if m.collapse || before == 0 { MoreLanded::Rebuild } else { MoreLanded::Append(before) }
        };
        if let Some(scope) = p.mail_scope.take() {
            if l.filter["unified"] != true {
                if let Some(source) = scope.sources.first() { l.filter = resolved_filter(l.filter.clone(), source); }
            }
            l.scope = Some(scope);
            l.cached = None;
        }
        l.total = if error.is_some() { l.total.max(p.total) } else { p.total };
        l.threads.extend(p.threads);
        (landed, error)
    })
}

/// How a sync goes (see [`start_sync`]).
pub enum SyncStart {
    /// Nothing loaded, or a sync is running (it runs once more when it ends).
    Skip,
    /// The states do not allow a delta: reload in full ([`start_reload`]).
    Full,
    /// Ask what changed since `states` ([`fetch_delta`]).
    Delta(SyncJob),
}

pub struct SyncJob { filter: Value, states: SyncStates, generation: u64, seq: u64, removals: u64, collapse: bool, loaded: Vec<Value> }

impl SyncJob {
    /// The list this sync was begun for (`list_generation`).
    pub fn generation(&self) -> u64 { self.generation }
}

impl ReloadJob {
    /// The list this reload was begun for (`list_generation`).
    pub fn generation(&self) -> u64 { self.generation }
}

/// Bring the loaded list up to date (after push or an action): only what changed
/// (Email/queryChanges, Email/changes, Thread/changes) when the states allow it, else a reload.
/// UI thread.
pub fn start_sync(c: &Client) -> SyncStart {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.filter.is_null() || tag_write_pending(&l.filter) { return SyncStart::Skip; }
        if l.syncing { l.sync_again = true; return SyncStart::Skip; }
        match l.sync.clone() {
            Some(s) if s.account == c.state_key() && !is_virtual(&l.filter) => {
                l.syncing = true;
                l.syncs += 1;
                let loaded = if l.collapse { l.emails.iter().filter(|m| !m["id"].as_str().is_some_and(|id| l.extra.contains(id))).cloned().collect() } else { vec![] };
                SyncStart::Delta(SyncJob { filter: l.filter.clone(), states: s, generation: l.generation, seq: l.syncs, removals: l.removals, collapse: l.collapse, loaded })
            }
            _ => SyncStart::Full,
        }
    })
}

/// What changed in the list (blocking: a worker thread).
pub fn fetch_delta(c: &Client, j: &SyncJob) -> Result<Option<crate::jmap::ListDelta>, String> {
    c.list_delta(&j.filter, &j.states.query, &j.states.email, &j.states.thread, j.collapse, &j.loaded)
}

/// A delta landed (UI thread): the rows are rebuilt by the caller; returns (reload in full, sync again).
pub fn sync_landed(c: &Client, j: SyncJob, res: Result<Option<crate::jmap::ListDelta>, String>) -> (bool, bool) {
    let s = j.states;
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        l.syncing = false;
        let again = std::mem::take(&mut l.sync_again);
        if l.generation != j.generation { return (false, again); }
        if l.removals != j.removals { return (false, again); }
        // the list was reloaded or paged meanwhile: start over from its new states
        if l.sync.as_ref() != Some(&s) { return (false, true); }
        match res {
            Ok(Some(d)) => {
                let st = &mut *l;
                st.cached = None;
                apply_delta_keeping(st, &d);
                // cached bodies take the new keywords; what left the list or a changed thread is re-read
                crate::bodycache::with(|b| b.on_sync(&c.account_scope(), d.emails.iter(), &d.removed, &d.destroyed_threads));
                retain_selection(st, &j.loaded);
                st.query_state = Some(d.query_state.clone());
                st.sync = Some(SyncStates { account: s.account.clone(), query: d.query_state, email: d.email_state, thread: d.thread_state });
                release_due(st, j.seq);
                (false, again)
            }
            _ => (true, false),
        }
    })
}

/// A reload of what is loaded (see [`start_reload`]).
pub struct ReloadJob { pub filter: Value, pub n: usize, generation: u64, pub loaded: Vec<Value>, pub unread_first: Option<usize>, pub collapse: bool,
    pub request: crate::mail_scope::Request, seq: u64, removals: u64 }

/// Re-fetch what is loaded, keeping the scroll depth: None when nothing is loaded. UI thread;
/// then [`fetch_list`] with the job's fields on a worker and [`reload_landed`].
pub fn start_reload() -> Option<ReloadJob> {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.filter.is_null() || tag_write_pending(&l.filter) { return None; }
        let loaded = if l.filter["unified"] == true { l.emails.clone() } else { vec![] };
        let n = l.emails.len().saturating_sub(l.section).max(PAGE);
        l.syncs += 1;
        l.reloading += 1;
        Some(ReloadJob { filter: l.filter.clone(), n, generation: l.generation, loaded, unread_first: l.unread_first, collapse: l.collapse,
            request: l.request.clone(), seq: l.syncs, removals: l.removals })
    })
}

/// A reload landed (UI thread): the rows are rebuilt by the caller.
pub fn reload_landed(c: &Client, j: &ReloadJob, res: Result<(crate::jmap::ListPage, usize), String>) {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.generation != j.generation { return; }
        l.reloading = l.reloading.saturating_sub(1);
        if l.removals != j.removals { return; }
        if let Ok((p, section)) = res {
            l.scope = p.mail_scope.clone();
            if l.filter["unified"] != true {
                if let Some(source) = p.mail_scope.as_ref().and_then(|scope| scope.sources.first()) {
                    l.filter = resolved_filter(l.filter.clone(), source);
                }
            }
            l.cached = None;
            l.sync = states_of(c, &p);
            l.query_state = p.query_state;
            let fresh = p.emails.clone();
            let before = std::mem::replace(l.emails_mut(), p.emails);
            l.total = p.total; l.threads = p.threads; l.section = section;
            let st = &mut *l;
            retain_selection(st, &before);
            restore_kept(st, before, &fresh);
            release_due(st, j.seq);
        } else { l.scope = None; }
    });
}

/// Rows an undo put back are no longer kept: they stay only where the server's own answer lists
/// them (an undo whose write failed; a row only kept now leaves the list at once). UI thread.
pub fn unkeep(ids: &[String]) {
    let selected: HashSet<_> = ids.iter().collect();
    LIST.with(|l| {
        let st = &mut *l.borrow_mut();
        st.release.retain(|(i, _)| !selected.contains(i));
        unkeep_in(st, ids);
    });
}

/// The undo's write went through: its rows stay kept until a sync or reload begun from now on
/// lands (one begun earlier may still list them elsewhere), then only the server's list decides
/// (another device may move or delete them later). UI thread.
pub fn release_kept_after(ids: &[String]) {
    LIST.with(|l| {
        let st = &mut *l.borrow_mut();
        let after = st.syncs;
        for id in ids.iter().filter(|i| st.kept.contains(*i)) { st.release.push((id.clone(), after)); }
    });
}

/// Of `ids`, those the list keeps listed now (see [`keep_listed`]).
pub fn kept_among(ids: &[String]) -> Vec<String> {
    LIST.with(|l| { let l = l.borrow(); ids.iter().filter(|i| l.kept.contains(*i)).cloned().collect() })
}

/// An undo's write went through: its rows ([`restore_rows`] keeps them) are released after the
/// next sync ([`release_kept_after`]), except those the list kept listed before the action
/// (`kept_before`): they stay kept for the rest of the list's life, as they were.
pub fn undo_written(ids: &[String], kept_before: &[String]) {
    let kept: HashSet<_> = kept_before.iter().collect();
    let release: Vec<String> = ids.iter().filter(|i| !kept.contains(*i)).cloned().collect();
    release_kept_after(&release);
}

/// A sync or reload numbered `seq` landed: the rows waiting for one begun after their undo's
/// write are released.
fn release_due(st: &mut ListState, seq: u64) {
    if st.release.is_empty() { return; }
    let due: Vec<String> = st.release.iter().filter(|(_, after)| seq > *after).map(|(i, _)| i.clone()).collect();
    st.release.retain(|(_, after)| seq <= *after);
    unkeep_in(st, &due);
}

fn unkeep_in(st: &mut ListState, ids: &[String]) {
    for id in ids {
        st.kept.remove(id);
        // listed only because it was kept (the server's list no longer has it): it goes
        if st.extra.remove(id) { st.emails_mut().retain(|m| m["id"] != id.as_str()); }
    }
}

/// Toggle one message's checkbox (and its row in `rows`).
pub fn toggle_check(rows: &mut [Mail], id: &str) {
    LIST.with(|l| toggle_checked_of(rows, &mut l.borrow_mut(), id));
}

/// Select all / none (and the rows' checkboxes).
pub fn select_all(rows: &mut [Mail]) {
    LIST.with(|l| select_all_of(rows, &mut l.borrow_mut()));
}

pub fn checked_ids() -> Vec<String> {
    LIST.with(|l| l.borrow().checked.iter().cloned().collect())
}

/// Shared JMAP account a listed message belongs to (unified list with group inboxes), if any.
/// (Unified rows carry their source in the id itself, so this holds for rows that are not,
/// or no longer, in the list too: thread members, a row removed meanwhile.)
pub fn shared_account(id: &str) -> Option<String> {
    crate::unified::parse_row(id).and_then(|r| r.1).map(String::from)
}

/// Remembered account a listed message belongs to (unified list), if any.
pub fn owner(id: &str) -> Option<String> {
    crate::unified::parse_row(id).map(|r| r.0.to_string()).filter(|a| !a.is_empty())
}

/// Server ids of list ids (unified rows carry their source in front).
pub fn real_ids(ids: &[String]) -> Vec<String> {
    ids.iter().map(|i| crate::unified::real_id(i).to_string()).collect()
}

/// The message after `cur` in the list that is not among `ids` (else the one before it).
pub fn next_after(cur: &str, ids: &[String]) -> Option<String> {
    if cur.is_empty() { return None; }
    LIST.with(|l| {
        let l = l.borrow();
        // the rows as shown: the messages folded into a similar-emails group are not rows
        let hidden = hidden_in_groups(&l);
        let rows: Vec<&Value> = displayed_emails(&l, page_size()).into_iter()
            .filter(|m| m["id"].as_str().is_none_or(|id| !hidden.contains(id) || id == cur)).collect();
        let pos = rows.iter().position(|m| m["id"] == cur)?;
        let excluded: HashSet<_> = ids.iter().map(String::as_str).collect();
        rows[pos + 1..].iter().chain(rows[..pos].iter().rev()).filter_map(|m| m["id"].as_str())
            .find(|id| !excluded.contains(id)).map(String::from)
    })
}

pub fn email(id: &str) -> Option<Value> {
    LIST.with(|l| l.borrow().message(id).cloned())
}

/// The drag preview uses the release predicate on borrowed rows. Do not
/// clone whole messages on each frame while the pointer rests over a folder.
pub fn can_move_to_folder(ids: &[String], folder: &str) -> bool {
    if ids.iter().any(|id| foreign(id)) { return false; }
    LIST.with(|l| {
        let l = l.borrow();
        ids.iter().any(|id| l.message(id).is_some_and(|m| !crate::dnd::already_in(m, folder)))
    })
}

pub fn has_email(id: &str) -> bool {
    LIST.with(|l| l.borrow().location(id).is_some())
}

/// The count update needs only mailbox membership and whether a message was seen.
pub fn messages_for_counts(ids: &[String]) -> Vec<Value> {
    LIST.with(|l| {
        let l = l.borrow();
        ids.iter().filter_map(|id| {
            let m = l.message(id)?;
            Some(json!({"id": id, "mailboxIds": m["mailboxIds"], "keywords": {"$seen": m["keywords"]["$seen"]}}))
        }).collect()
    })
}

pub fn partial_conversations(ids: &[String]) -> Vec<Value> {
    LIST.with(|l| {
        let l = l.borrow();
        ids.iter().filter_map(|id| l.message(id).filter(|m| m["__threadPartial"] == true).cloned()).collect()
    })
}

pub fn complete_conversations(generation: u64, completed: Vec<(String, Vec<Value>)>) -> bool {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.generation != generation || completed.iter().any(|(id, _)| !l.emails.iter().any(|m| m["id"] == id.as_str())) {
            return false;
        }
        *l.by_id.get_mut() = None;
        for (id, members) in completed {
            let row = l.emails.iter_mut().find(|m| m["id"] == id).unwrap();
            let me = row["__threadMe"].as_str().unwrap_or("").to_string();
            crate::thread_rows::attach(row, members, &me);
            row.as_object_mut().unwrap().remove("__threadPartial");
        }
        true
    })
}

/// Tests: the list holds `rows` (threaded when `collapse`).
#[cfg(test)]
pub(crate) fn set_rows_for_test(collapse: bool, rows: Vec<Value>) {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        *l = ListState::default();
        l.collapse = collapse;
        l.emails = rows;
    });
}

/// The list row of the conversation message `id` belongs to, when the list shows conversations and
/// the row holds more than one message (Bulwark `conversationInList(...).length > 1`): what
/// "Delete conversation" in the reader acts on, as ticking that row and pressing Delete does.
pub fn conversation_row_of(id: &str) -> Option<String> {
    LIST.with(|l| {
        let l = l.borrow();
        let (i, _) = l.location(id)?;
        let row = l.emails.get(i)?;
        (l.collapse && crate::thread_rows::is_conversation(row) && crate::thread_rows::members(row).count() > 1)
            .then(|| row["id"].as_str().map(String::from))?
    })
}

pub fn action_ids(ids: &[String]) -> Vec<String> {
    #[cfg(test)]
    ACTION_ID_EXPANSIONS.with(|n| n.set(n.get() + 1));
    LIST.with(|l| {
        let l = l.borrow();
        let ids = with_similar(&l, ids);
        crate::thread_rows::action_ids(&l.emails, &ids)
    })
}

#[cfg(test)]
thread_local! { static ACTION_ID_EXPANSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
pub(crate) fn take_action_id_expansions() -> usize { ACTION_ID_EXPANSIONS.with(|n| n.replace(0)) }

/// The conversation represented by each list target while its menu is open.
pub fn menu_threads(ids: &[String]) -> HashMap<String, String> {
    LIST.with(|l| {
        let l = l.borrow();
        ids.iter().filter_map(|id| {
            let (i, None) = l.location(id)? else { return None };
            let row = &l.emails[i];
            if !crate::thread_rows::is_conversation(row) { return None; }
            Some((id.clone(), crate::thread_rows::key(row)?.into()))
        }).collect()
    })
}

/// Resolve a menu's original conversations to their current representatives after a list update.
pub fn menu_row_ids(ids: &[String], threads: &HashMap<String, String>) -> Vec<String> {
    LIST.with(|l| {
        let l = l.borrow();
        ids.iter().filter_map(|id| match threads.get(id) {
            None => Some(id.clone()),
            Some(key) => l.emails.iter().find(|row| {
                crate::thread_rows::is_conversation(row) && crate::thread_rows::key(row) == Some(key)
            })?["id"].as_str().map(String::from),
        }).collect()
    })
}

/// The cached members of one list row, for its hover controls.
pub fn row_action_ids(id: &str) -> Vec<String> {
    LIST.with(|l| {
        let list = l.borrow();
        if shown_row_group(&list, id).is_some() {
            return crate::thread_rows::action_ids(&list.emails, &with_similar(&list, &[id.to_string()]));
        }
        if let Some((index, None)) = list.location(id) {
            crate::thread_rows::members(&list.emails[index])
                .filter_map(|m| m["id"].as_str().map(String::from)).collect()
        } else { vec![id.to_string()] }
    })
}

pub fn all_conversation_rows(ids: &[String]) -> bool {
    LIST.with(|l| {
        let l = l.borrow();
        // a similar-emails group's row stands for separate emails, not a conversation: the
        // questions count its messages ("Move 3 messages to Trash?")
        l.collapse && ids.iter().all(|id| l.message(id).is_some_and(crate::thread_rows::is_conversation) && shown_row_group(&l, id).is_none())
    })
}

fn cache_account(id: &str) -> Option<String> {
    match crate::unified::parse_row(id) {
        Some((login, shared, _)) => crate::unified::cached_client(login).map(|c| c.scoped(shared.unwrap_or(&c.account)).account_scope()),
        None => Some(folder_scope()),
    }
}

/// Update a message locally (optimistic UI). The reader's cached copies (bodies, conversation
/// rows, the open message) take the change too.
pub fn patch_local(ids: &[String], f: impl Fn(&mut Value)) {
    let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        for id in &selected {
            if let Some((row, member)) = l.location(id) {
                let m = &mut l.emails[row];
                if let Some(member) = member { f(&mut m["__threadMembers"][member]); }
                else { f(m); }
            } else if let Some((_, m)) = l.tag_departures.get_mut(*id) {
                f(m);
            }
        }
    });
    crate::bodycache::with(|b| b.patch_local(ids, cache_account, &f));
    crate::CUR_MSG.with(|x| {
        if let Some((m, _)) = x.borrow_mut().as_mut() {
            if let Some(id) = m["__rowId"].as_str().or_else(|| m["id"].as_str()) {
                if selected.contains(id) { f(Arc::make_mut(m)); }
            }
        }
    });
}

/// Drop messages from the list (moved or deleted): the unread-first section, the total and the
/// selection follow.
pub fn remove_local(ids: &[String]) {
    crate::bodycache::with(|b| b.remove_local(ids, cache_account));
    remove_list_members(ids);
}

fn remove_list_members(ids: &[String]) {
    let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        l.removals += 1;
        l.cached = None;
        let before = l.emails.len();
        let mut seen = 0;
        let mut section = l.section;
        let old_section = section;
        let mut promoted = Vec::new();
        l.emails_mut().retain_mut(|m| {
            seen += 1;
            let removes = |m: &Value| m["id"].as_str().is_some_and(|id| selected.contains(id));
            let rep_removed = removes(m);
            if let Some(others) = m.get_mut("__threadMembers").and_then(Value::as_array_mut) {
                others.retain(|m| !removes(m));
                if rep_removed {
                    let Some((i, _)) = others.iter().enumerate().max_by_key(|(_, m)| crate::thread_rows::timestamp(m)) else {
                        if seen <= old_section { section -= 1; }
                        return false;
                    };
                    let mut next = others.remove(i);
                    let remaining = std::mem::take(others);
                    crate::thread_rows::transfer_view(m, &mut next);
                    next["__threadMembers"] = Value::Array(remaining);
                    promoted.push((m["id"].as_str().unwrap_or("").to_string(), next["id"].as_str().unwrap_or("").to_string()));
                    *m = next;
                }
                true
            } else {
                if rep_removed && seen <= old_section { section -= 1; }
                !rep_removed
            }
        });
        l.section = section;
        for (old, new) in promoted {
            if l.checked.remove(&old) { l.checked.insert(new.clone()); }
            if l.kept.remove(&old) { l.kept.insert(new.clone()); }
            if l.extra.remove(&old) { l.extra.insert(new); }
        }
        let mut removed = before - l.emails.len();
        for i in ids {
            l.kept.remove(i);
            // a kept extra was never in the total
            if l.extra.remove(i) { removed = removed.saturating_sub(1); }
        }
        l.total = l.total.saturating_sub(removed);
        for i in ids { l.checked.remove(i); }
    });
}

/// Only the list's required tag decides membership here. Other conditions were already
/// satisfied by the listed message and the tag action leaves them alone.
fn update_tag_membership(ids: &[String], keyword: &str) -> bool {
    let Some(tag) = tag_id(keyword) else { return false; };
    let (generation, removed, restored) = LIST.with(|l| {
        let mut l = l.borrow_mut();
        if required_tag(&l.filter) != Some(tag) { return (l.generation, vec![], vec![]); }
        let mut removed = Vec::new();
        let mut restored = Vec::new();
        for id in ids {
            if let Some((index, _)) = l.location(id) {
                let Some(m) = l.message(id).filter(|m| !message_has_tag(m, tag)) else { continue; };
                let mut m = m.clone();
                let row = &l.emails[index];
                if crate::thread_rows::is_conversation(row) {
                    if m["id"] != row["id"] { crate::thread_rows::transfer_view(&mut row.clone(), &mut m); }
                    m["__threadMembers"] = json!([]);
                }
                l.tag_departures.insert(id.clone(), (index, m));
                removed.push(id.clone());
            } else if l.tag_departures.get(id).is_some_and(|(_, m)| message_has_tag(m, tag)) {
                if let Some(row) = l.tag_departures.remove(id) { restored.push(row); }
            }
        }
        if !removed.is_empty() || !restored.is_empty() {
            // The local list no longer represents the original query state.
            l.sync = None;
            l.removals += 1;
            l.cached = None;
        }
        (l.generation, removed, restored)
    });
    if !removed.is_empty() { remove_list_members(&removed); }
    if !restored.is_empty() {
        let mut restored = restored;
        restored.sort_by_key(|(index, _)| *index);
        insert_rows(generation, &restored, false);
    }
    !removed.is_empty()
}

pub fn sort_demo_pins() {
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        let section = l.section.min(l.emails.len());
        let (unread, rest) = l.emails_mut().split_at_mut(section);
        for group in [unread, rest] {
            group.sort_by(|a, b| (a["keywords"]["$pinned"] != true).cmp(&(b["keywords"]["$pinned"] != true))
                .then_with(|| b["receivedAt"].as_str().cmp(&a["receivedAt"].as_str())));
        }
    });
}

/// A separate press before the permanent delete question expires.
const CONFIRM_WINDOW: std::time::Duration = std::time::Duration::from_secs(6);
const CONFIRM_PAUSE: std::time::Duration = std::time::Duration::from_millis(300);

// The armed question: when it was asked, and of what (the action and the selection's ids).
thread_local! { static CONFIRM_BULK: std::cell::RefCell<Option<(std::time::Instant, String)>> = const { std::cell::RefCell::new(None) }; }

pub fn permanent_delete_armed() -> bool { CONFIRM_BULK.with(|x| x.borrow().is_some()) }

pub fn cancel_permanent_delete() { CONFIRM_BULK.with(|x| *x.borrow_mut() = None); }

/// Put text on the clipboard (platform layer).
pub fn copy_to_clipboard(text: &str) -> bool {
    crate::platform::copy_text(text)
}

/// Whether a reversible mail action opens the ordinary confirmation dialog.
pub fn ordinary_action_asks(action: &str, n: usize) -> bool {
    match action {
        "delete" => crate::a11y::A11y::load().confirm_delete || (n > 1 && crate::settings::bool_pref("confirmBulkDelete", true)),
        "archive" => crate::a11y::A11y::load().confirm_archive,
        _ => false,
    }
}

/// A permanent delete always asks for a second press.
pub fn confirm_action(ids: &[String], action: &str, destroys: bool) -> Result<(), String> {
    let what = if ids.len() > 1 { format!("{} messages", ids.len()) } else { "this message".into() };
    ask_once(&arm_key(action, ids), action == "delete" && destroys,
        || format!("Delete {what} for good? Press Delete again to confirm."))
}

/// What a confirmation is about: the action and the selection, in any order.
fn arm_key(action: &str, ids: &[String]) -> String {
    let mut v: Vec<&str> = ids.iter().map(String::as_str).collect();
    v.sort_unstable();
    format!("{action}:{}", v.join(","))
}

/// The "press again" arm: Err(question) the first time when `ask`; Ok when the same action on
/// the same selection comes again within CONFIRM_WINDOW (or when not asked). Anything else asks
/// anew.
fn ask_once(key: &str, ask: bool, question: impl FnOnce() -> String) -> Result<(), String> {
    ask_once_at(key, ask, std::time::Instant::now(), question)
}

fn ask_once_at(key: &str, ask: bool, now: std::time::Instant, question: impl FnOnce() -> String) -> Result<(), String> {
    CONFIRM_BULK.with(|x| {
        let mut arm = x.borrow_mut();
        if ask {
            match arm.as_ref().filter(|(t, k)| k == key && now.duration_since(*t) < CONFIRM_WINDOW) {
                Some((t, _)) if now.duration_since(*t) < CONFIRM_PAUSE => return Err(question()),
                Some(_) => {}
                None => {
                    *arm = Some((now, key.to_string()));
                    return Err(question());
                }
            }
        }
        *arm = None;
        Ok(())
    })
}

pub(crate) fn delete_reason(role: &str) -> Option<crate::jmap::DeleteReason> {
    use crate::jmap::DeleteReason;
    if crate::settings::str_pref("deleteAction", "trash") == "permanent" { return Some(DeleteReason::Setting); }
    (role == "trash" || (role == "junk" && crate::settings::bool_pref("permanentlyDeleteJunk", false)))
        .then(|| DeleteReason::FolderRole(role.into()))
}

pub(crate) fn delete_confirmation(id: &str, role: &str) -> Option<crate::jmap::DeleteConfirmation> {
    let message = email(id).or_else(|| conv_message(id))?;
    crate::jmap::DeleteConfirmation::new(&message, delete_reason(role)?)
}

/// Whether deleting from a folder of this role is for good (Trash; Junk with
/// permanentlyDeleteJunk; anywhere with deleteAction "permanent").
pub fn delete_destroys(role: &str) -> bool {
    delete_reason(role).is_some()
}

/// One question for an action on a selection split by folder role (a view over several
/// mailboxes): the selection counts as a whole, and a delete that destroys any of it asks as
/// a single delete for good does ("Delete 2 for good and move 2 to Trash?"). Ok: run every
/// group, unasked.
pub fn confirm_groups(groups: &[(String, Vec<String>)], action: &str) -> Result<(), String> {
    let ids: Vec<String> = groups.iter().flat_map(|g| g.1.iter().cloned()).collect();
    let n = ids.len();
    if action == "delete" {
        let permanent: Vec<String> = groups.iter().filter(|g| delete_destroys(&g.0)).flat_map(|g| g.1.iter().cloned()).collect();
        let gone = permanent.len();
        if gone > 0 {
            if gone == n { return confirm_action(&ids, action, true); }
            let moved = n - gone;
            let them = |k: usize| if k == 1 { "1 message".to_string() } else { format!("{k} messages") };
            let key = format!("{}|{}", arm_key(action, &ids), arm_key("permanent", &permanent));
            return ask_once(&key, true,
                || format!("Delete {} for good and move {moved} to Trash? Press Delete again to confirm.", them(gone)));
        }
    }
    confirm_action(&ids, action, false)
}

/// "read!" / "unread!": the plain action, never toggled.
pub fn forced(action: &str) -> Option<&str> {
    match action { "read!" => Some("read"), "unread!" => Some("unread"), _ => None }
}

/// "star" / "read" toggle from the first selected message's state.
pub fn resolve_toggle(ids: &[String], action: &str) -> String {
    let first = ids.first().and_then(|i| email(i));
    match action {
        "star" if first.as_ref().is_some_and(|m| m["keywords"]["$flagged"].as_bool() == Some(true)) => "unstar".to_string(),
        "read" if first.as_ref().is_some_and(|m| m["keywords"]["$seen"].as_bool() == Some(true)) => "unread".to_string(),
        // a key that names one state (Ctrl+Q / Shift+I mark as read, u marks unread) never flips
        a => forced(a).unwrap_or(a).to_string(),
    }
}

pub fn resolve_row_toggle(ids: &[String], action: &str) -> String {
    // the first row as the menus read it: a similar-emails group's members, else its message
    // with its conversation's members (`row_view`)
    let first = ids.first().and_then(|i| row_view(i));
    match action {
        "star" if first.as_ref().is_some_and(|m| crate::thread_rows::any_keyword(m, "$flagged")) => "unstar".into(),
        "read" if first.as_ref().is_some_and(|m| !crate::thread_rows::unread(m)) => "unread".into(),
        a => forced(a).unwrap_or(a).to_string(),
    }
}

/// An action applied locally, to be sent to the server ([`apply_remote`]).
pub struct ApplyPlan {
    pub action: String,
    pub expanded: bool,
    pub move_scope: Vec<(String, String)>,
    pub failures: Vec<(String, String)>,
    /// A plain move was interrupted. Only these messages are known to have gone unsent.
    pub not_sent: Option<Vec<String>>,
    pub restore_patches: HashMap<String, Value>,
    /// The destination folder or exact memberships the action gave each message.
    pub restore_destinations: HashMap<String, Value>,
    /// The server's ids of the messages.
    pub ids: Vec<String>,
    /// The shared/group account the rows came from (unified inbox), if any.
    pub shared: Option<String>,
    /// Delete for good (in Trash; in Junk with permanentlyDeleteJunk).
    pub permanent: bool,
    pub(crate) confirmed_delete: Vec<(String, crate::jmap::DeleteConfirmation)>,
    /// Move a delete to Trash and mark it read in the same shared write.
    pub read_after: bool,
    /// (id, receivedAt) for archiving into year / month folders.
    pub received: Vec<(String, String)>,
    pub archive_mode: String,
    /// Rows left the list (a move or delete): rebuild it; else refresh the marked rows.
    pub removed: bool,
    /// The open message is among them: the reader closes.
    pub close_reader: bool,
    /// returnToListAfterAction off: the message to open instead.
    pub open_next: Option<String>,
}

impl ApplyPlan {
    /// An expanded Archive can encounter a message already in the destination it would use.
    pub fn unchanged_archive_rows(&self, rows: &[String]) -> Vec<String> {
        if !self.expanded || self.action != "archive" { return vec![]; }
        let refused: HashSet<_> = self.failures.iter().map(|(id, _)| id.as_str()).collect();
        rows.iter().filter(|row| {
            let id = crate::unified::real_id(row);
            !self.restore_destinations.contains_key(id) && !refused.contains(id)
        }).cloned().collect()
    }
}

/// Apply an already confirmed and resolved action to `ids` locally, all of one source. `folder` is the open
/// folder, `open` the open message, `selection` everything the user acted on (the next message
/// to open skips all of it). UI thread.
#[cfg(test)]
pub fn apply_local(ids: &[String], action: &str, folder: &str, open: &str, selection: &[String]) -> ApplyPlan {
    apply_local_scoped(ids, action, folder, open, selection, &[])
}

pub fn apply_local_scoped(ids: &[String], action: &str, folder: &str, open: &str, selection: &[String], move_scope: &[(String, String)]) -> ApplyPlan {
    let current_role = acting_role(folder, ids);
    let permanent = action == "delete" && delete_destroys(&current_role);
    let confirmed_delete = if permanent {
        ids.iter().filter_map(|id| Some((crate::unified::real_id(id).to_string(), delete_confirmation(id, &current_role)?))).collect()
    } else { Vec::new() };
    // rows of a shared/group account (unified inbox) go out with that account's id
    let shared = ids.first().and_then(|i| shared_account(i));
    let next_snapshot = next_after(open, selection);
    // Bulwark archiveMode: one Archive folder, or a folder per year / month inside it
    let archive_mode = crate::settings::str_pref("archiveMode", "single");
    let received: Vec<(String, String)> = if action == "archive" && archive_mode != "single" {
        ids.iter().map(|i| (crate::unified::real_id(i).to_string(), email(i).and_then(|m| m["receivedAt"].as_str().map(String::from)).unwrap_or_default())).collect()
    } else { vec![] };
    // Restore puts it back where it was (Bulwark rememberTrashOrigins)
    if action == "delete" && !permanent { remember_trash_origins(ids); }
    let mut removed = false;
    let mut tag_move = false;
    match action {
        "star" => patch_local(ids, |m| m["keywords"]["$flagged"] = json!(true)),
        "unstar" => patch_local(ids, |m| { if let Some(o) = m["keywords"].as_object_mut() { o.remove("$flagged"); } }),
        "pin" => patch_local(ids, |m| m["keywords"]["$pinned"] = json!(true)),
        "unpin" => patch_local(ids, |m| { if let Some(o) = m["keywords"].as_object_mut() { o.remove("$pinned"); } }),
        "read" => patch_local(ids, |m| m["keywords"]["$seen"] = json!(true)),
        "unread" => patch_local(ids, |m| { if let Some(o) = m["keywords"].as_object_mut() { o.remove("$seen"); } }),
        a if action_keyword(a).is_some_and(|(keyword, _)| tag_id(&keyword).is_some()) => {
            if let Some((keyword, _)) = action_keyword(a) {
                let keywords = action_keywords(a);
                patch_local(ids, |m| {
                    for (key, on) in &keywords { set_keyword_value(m, key, *on); }
                });
                removed = update_tag_membership(ids, &keyword);
            }
        }
        "archive" if current_role == "archive" && archive_mode == "single" => {}
        a if removes_rows(a) => {
            if let Some(left) = (!permanent).then(|| move_in_tag_list(ids, a, move_scope, &archive_mode)).flatten() {
                tag_move = true;
                removed = left;
            } else { remove_local(ids); removed = true; }
        }
        _ => {}
    }
    let (mut close_reader, mut open_next) = (false, None);
    if removed {
        if ids.iter().any(|i| i == open) && (!tag_move || !has_email(open)) {
            // returnToListAfterAction off: open the next message (Bulwark), else go back to the list
            if !crate::settings::bool_pref("returnToListAfterAction", true) { open_next = next_snapshot; }
            close_reader = true;
        }
    }
    let read_after = action == "delete" && !permanent && crate::settings::str_pref("deleteAction", "trash") == "trash-and-read";
    ApplyPlan { action: action.to_string(), ids: real_ids(ids), shared, permanent, confirmed_delete, read_after, received, archive_mode, removed, close_reader, open_next,
        expanded: false, move_scope: vec![], failures: vec![], not_sent: None, restore_patches: HashMap::new(), restore_destinations: HashMap::new() }
}

fn move_in_tag_list(ids: &[String], action: &str, move_scope: &[(String, String)], archive_mode: &str) -> Option<bool> {
    let filter = list_filter();
    let tag = required_tag(&filter)?;
    LIST.with(|l| l.borrow_mut().actions += 1);
    let leaving: Vec<_> = ids.iter().filter(|id| {
        let real_id = crate::unified::real_id(id);
        patch_local(std::slice::from_ref(id), |m| project_move(m, real_id, action, move_scope, archive_mode));
        email(id).is_some_and(|m| !message_has_tag(&m, tag) || crate::thread_rows::matches(&filter, &m) == Some(false))
    }).cloned().collect();
    if !leaving.is_empty() { remove_local(&leaving); }
    Some(!leaving.is_empty())
}

pub(crate) fn project_move(m: &mut Value, id: &str, action: &str, move_scope: &[(String, String)], archive_mode: &str) {
    let mut target = if let Some(spec) = action.strip_prefix("moveto:") {
        spec.split_once('\u{1f}').and_then(|(role, name)| crate::unified::match_mailbox(&mailboxes(), role, name))
    } else { action_target(action) };
    if let Some(folder) = target.as_mut().filter(|_| action == "archive" && archive_mode != "single") {
        let boxes = mailboxes();
        for name in archive_path(m["receivedAt"].as_str().unwrap_or_default(), archive_mode) {
            let Some(child) = boxes.iter().find(|m| m["parentId"] == folder.as_str() && m["name"] == name)
                .and_then(|box_| box_["id"].as_str()) else { return; };
            *folder = child.to_owned();
        }
    }
    if let Some(target) = target {
        let scope = if replaces_mailboxes(action) { &[] } else { move_scope };
        apply_named_move(m, id, &target, scope);
        match action {
            "spam" => { set_keyword_value(m, "$junk", true); set_keyword_value(m, "$notjunk", false); }
            "notspam" => { set_keyword_value(m, "$junk", false); set_keyword_value(m, "$notjunk", true); }
            "delete" if crate::settings::str_pref("deleteAction", "trash") == "trash-and-read" => set_keyword_value(m, "$seen", true),
            _ => {}
        }
    }
}

/// A cross-folder action removes the selected source membership. A plain move replaces
/// the entire set, following the same rules as the corresponding JMAP update.
pub(crate) fn apply_named_move(m: &mut Value, id: &str, target: &str, move_scope: &[(String, String)]) {
    if move_scope.is_empty() {
        m["mailboxIds"] = json!({target: true});
    } else if let Some((_, source)) = move_scope.iter().find(|(row, _)| row == id) {
        if let Some(boxes) = m["mailboxIds"].as_object_mut() { boxes.remove(source); }
        m["mailboxIds"][target] = json!(true);
    }
}

/// Note the folder each of `ids` is in as it goes to Trash ([`crate::trash_origin`]).
pub fn remember_trash_origins(ids: &[String]) {
    // another login's or a shared account's rows are not noted: their folders are not this
    // account's (Restore then takes them to the Inbox)
    let messages: Vec<_> = ids.iter().filter(|i| !foreign(i)).filter_map(|i| {
        let m = email(i)?;
        Some((crate::unified::real_id(i).to_string(), m["mailboxIds"].as_object()?.clone()))
    }).collect();
    crate::trash_origin::remember(&trash_scope(), &messages, &|f| mailbox_role(f));
}

/// The account on screen, for [`crate::trash_origin`].
pub fn trash_scope() -> String {
    crate::trash_origin::scope(&view_login(), &BOXES.with(|b| b.borrow().scope.clone()))
}

/// Where Restore puts `ids` (all in Trash): the folder they came from while it still exists and
/// takes mail, else the Inbox (Bulwark restoreTargetForAll).
pub fn restore_target(ids: &[String]) -> Option<String> {
    let boxes = mailboxes();
    let usable = |f: &str| boxes.iter().any(|m| m["id"] == f && m["myRights"]["mayAddItems"] != false
        && !matches!(m["role"].as_str(), Some("trash" | "junk" | "drafts" | "sent" | "scheduled")));
    let real: Vec<String> = ids.iter().map(|i| crate::unified::real_id(i).to_string()).collect();
    crate::trash_origin::target_for_all(&trash_scope(), &real, &usable, role_id("inbox"))
}

/// What the Archive slot (button, key E, menu row) does for `ids` acting from `role`, all of the
/// account on screen (`own`): in Archive it is "Move to Inbox", in Trash "Restore" (Bulwark
/// 1.22.2 email-viewer: Archive is hidden there and these take its place). None: plain Archive.
pub fn archive_slot(role: &str, own: bool, ids: &[String]) -> Option<(String, &'static str)> {
    if !own || ids.is_empty() { return None; }
    match role {
        "archive" => role_id("inbox").map(|i| (format!("move:{i}"), "Move to Inbox")),
        "trash" => restore_target(ids).map(|t| (format!("move:{t}"), "Restore")),
        _ => None,
    }
}

/// The keyword (and the value it is set to) a mark or tag action changes.
pub fn action_keyword(action: &str) -> Option<(String, bool)> {
    Some(match action {
        "star" => ("$flagged".into(), true),
        "unstar" => ("$flagged".into(), false),
        "pin" => ("$pinned".into(), true),
        "unpin" => ("$pinned".into(), false),
        "read" => ("$seen".into(), true),
        "unread" => ("$seen".into(), false),
        a if a.starts_with("tag:") => (format!("$label:{}", &a[4..]), true),
        a if a.starts_with("untag:") => (format!("$label:{}", &a[6..]), false),
        a if a.starts_with("tag-color:") => (format!("$color:{}", &a[10..]), true),
        a if a.starts_with("untag-label:") => (format!("$label:{}", &a[12..]), false),
        _ => return None,
    })
}

/// Untag removes both supported spellings in one patch. Undo can restore either spelling.
pub fn action_keywords(action: &str) -> Vec<(String, bool)> {
    let mut keywords: Vec<_> = action_keyword(action).into_iter().collect();
    if let Some(id) = action.strip_prefix("untag:") { keywords.push((format!("$color:{id}"), false)); }
    keywords
}

fn removes_rows(action: &str) -> bool {
    ["delete", "archive", "spam", "notspam"].contains(&action) || action.starts_with("move:") || action.starts_with("moveto:")
}

thread_local! {
    /// Keyword changes the server has not confirmed yet, per (list id, keyword): the value the
    /// server last had (before the first unconfirmed write; then what each confirmed write set)
    /// and how many writes on it are still on their way. A failed write puts the row back to
    /// that value once no later write on the same keyword is waiting (the last one decides).
    static UNCONFIRMED: RefCell<HashMap<(String, String), (bool, usize)>> = RefCell::new(HashMap::new());
    /// Keyword values to put back on a row that a move or delete took out of the list while its
    /// mark or tag was on its way: when that move fails too, the row comes back with them.
    static ABSENT: RefCell<HashMap<String, Vec<(String, bool)>>> = RefCell::new(HashMap::new());
    /// Row-removing writes (move, delete, archive, spam) still in flight: write id -> list
    /// generation. An emptied list waits for them before it asks for its next page.
    static PENDING_REMOVALS: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
    static NEXT_WRITE_ID: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

/// A later explicit change to this row is already visible.
pub(crate) fn seen_pending(id: &str) -> bool {
    UNCONFIRMED.with(|u| u.borrow().contains_key(&(id.to_owned(), "$seen".into())))
}

fn tag_write_pending(filter: &Value) -> bool {
    required_tag(filter).is_some_and(|tag| UNCONFIRMED.with(|u| u.borrow().keys().any(|(_, key)| tag_id(key) == Some(tag))))
}

fn removal_write_pending(generation: u64) -> bool {
    PENDING_REMOVALS.with(|p| p.borrow().values().any(|&g| g == generation))
}

fn clear_pending_removal(write_id: u64) {
    if write_id != 0 { PENDING_REMOVALS.with(|p| { p.borrow_mut().remove(&write_id); }); }
}

fn set_keyword_value(m: &mut Value, kw: &str, on: bool) {
    if on { m["keywords"][kw] = json!(true); } else if let Some(o) = m["keywords"].as_object_mut() { o.remove(kw); }
}

/// How to put the list back when an action's server write fails ([`revert_for`], [`settle`]).
#[derive(Clone, Debug, Default)]
pub struct Revert {
    /// (list id, keyword, value the action set).
    keys: Vec<(String, String, bool)>,
    /// Rows a move or delete took out: (index, message), for the list of `generation`.
    rows: Arc<Vec<(usize, Value)>>,
    generation: u64,
    write_id: u64,
}

/// Before `action` changes `ids` locally (UI thread): what a failure of its write undoes. A mark
/// or tag is registered as unconfirmed until [`settle`].
pub fn revert_for(ids: &[String], action: &str) -> Revert {
    let mut r = Revert { generation: LIST.with(|l| { let mut l = l.borrow_mut(); l.actions += 1; l.generation }), ..Default::default() };
    let keywords = action_keywords(action);
    if !keywords.is_empty() {
        UNCONFIRMED.with(|u| {
            let mut u = u.borrow_mut();
            LIST.with(|l| {
                let state = l.borrow();
                for id in ids {
                    let Some(m) = state.message(id).or_else(|| state.tag_departures.get(id).map(|(_, m)| m)) else { continue };
                    for (kw, on) in &keywords {
                        let now = m["keywords"][kw.as_str()] == true;
                        u.entry((id.clone(), kw.clone())).or_insert((now, 0)).1 += 1;
                        r.keys.push((id.clone(), kw.clone(), *on));
                    }
                }
            });
        });
    } else if removes_rows(action) {
        r.rows = Arc::new(listed_rows(ids));
        if !r.rows.is_empty() {
            let id = NEXT_WRITE_ID.with(|n| { let id = n.get(); n.set(id.wrapping_add(1).max(1)); id });
            r.write_id = id;
            PENDING_REMOVALS.with(|p| { p.borrow_mut().insert(id, r.generation); });
        }
    }
    r
}

/// The server answered `r`'s write (UI thread, in the order the writes were made). After a
/// failure the rows go back: a mark or tag to the value the server has (unless a later write on
/// it still waits), a moved or deleted row into the list where it was. True: the list changed.
pub fn settle_partial(r: &Revert, failed: &[String]) {
    if required_tag(&list_filter()).is_some() { restore_move_rows(r, failed); }
    let failed: HashSet<_> = failed.iter().collect();
    let mut good = r.clone();
    good.keys.retain(|(id, _, _)| !failed.contains(id));
    settle(&good, true);
    let mut missed = r.clone();
    missed.keys.retain(|(id, _, _)| failed.contains(id));
    // A failed move may have left the view before our write. The server refresh
    // decides which rows to show. A refused keyword reverts only that message.
    missed.rows = Arc::default();
    settle(&missed, false);
}

/// Restore only messages known to have stayed put, keeping a partial thread at its old position.
pub fn restore_move_rows(r: &Revert, ids: &[String]) -> bool {
    clear_pending_removal(r.write_id);
    let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
    let mut rows = Vec::new();
    for (index, row) in r.rows.iter() {
        let mut members = crate::thread_rows::members(row)
            .filter(|m| m["id"].as_str().is_some_and(|id| selected.contains(id))).cloned();
        let Some(mut kept) = members.next() else { continue; };
        if crate::thread_rows::is_conversation(row) {
            if kept["id"] != row["id"] { crate::thread_rows::transfer_view(&mut row.clone(), &mut kept); }
            kept["__threadMembers"] = Value::Array(members.collect());
        }
        rows.push((*index, kept));
    }
    insert_rows(r.generation, &rows, false)
}

pub fn settle(r: &Revert, ok: bool) -> bool {
    clear_pending_removal(r.write_id);
    let mut changed = false;
    for (id, kw, on) in &r.keys {
        let back = UNCONFIRMED.with(|u| {
            let mut u = u.borrow_mut();
            let k = (id.clone(), kw.clone());
            let e = u.get_mut(&k)?;
            e.1 = e.1.saturating_sub(1);
            if ok { e.0 = *on; }
            if e.1 > 0 { return None; }
            let base = e.0;
            u.remove(&k);
            (!ok).then_some(base)
        });
        if let Some(base) = back {
            if !has_email(id) && !LIST.with(|l| l.borrow().tag_departures.contains_key(id)) {
                ABSENT.with(|a| a.borrow_mut().entry(id.clone()).or_default().push((kw.clone(), base)));
            }
            patch_local(std::slice::from_ref(id), |m| set_keyword_value(m, kw, base));
            update_tag_membership(std::slice::from_ref(id), kw);
            changed = true;
        }
    }
    if ok && !r.rows.is_empty() {
        // moved for good: nothing of them comes back
        ABSENT.with(|a| { let mut a = a.borrow_mut(); for (_, m) in r.rows.iter() { if let Some(id) = m["id"].as_str() { a.remove(id); } } });
    }
    if !ok && !r.rows.is_empty() {
        changed |= insert_rows(r.generation, &r.rows, false);
    }
    changed
}

/// Puts rows a move or delete took out back into the list of `generation`, where they were
/// (`rows`: (index, message), ascending), unless the list was replaced since or the row is back
/// already. `undo`: an undo put them back (a local action of its own: a refresh begun before it
/// loses). True when the list changed.
fn insert_rows(generation: u64, rows: &[(usize, Value)], undo: bool) -> bool {
    let mut changed = false;
    if generation == list_generation() && required_tag(&list_filter()).is_some() {
        for m in rows.iter().flat_map(|(_, row)| crate::thread_rows::members(row)) {
            if let Some(id) = m["id"].as_str().filter(|id| has_email(id)) {
                patch_local(&[id.to_owned()], |row| row["mailboxIds"] = m["mailboxIds"].clone());
                changed = true;
            }
        }
    }
    LIST.with(|l| {
        let mut l = l.borrow_mut();
        if l.generation != generation { return false; }
        if undo { l.actions += 1; }
        let mut present: HashSet<_> = l.emails.iter().flat_map(crate::thread_rows::members)
            .filter_map(|m| m["id"].as_str().map(String::from)).collect();
        for (i, m) in rows {
            let filter = l.filter.get("filter").unwrap_or(&l.filter);
            if undo && *i == usize::MAX && crate::thread_rows::matches(filter, m) == Some(false) { continue; }
            if m["id"].as_str().is_some_and(|id| present.contains(id)) { continue; }
            if let Some(existing) = l.emails.iter_mut().find(|row| crate::thread_rows::is_conversation(row)
                && crate::thread_rows::key(m).is_some_and(|key| crate::thread_rows::key(row) == Some(key))) {
                let mut members: Vec<_> = crate::thread_rows::members(existing).cloned().collect();
                members.extend(crate::thread_rows::members(m)
                    .filter(|m| m["id"].as_str().is_some_and(|id| present.insert(id.to_string()))).cloned());
                members.sort_by_key(crate::thread_rows::timestamp);
                let mut latest = members.pop().unwrap();
                for member in &mut members { member.as_object_mut().unwrap().remove("__threadMembers"); }
                crate::thread_rows::transfer_view(existing, &mut latest);
                latest["__threadMembers"] = Value::Array(members);
                *existing = latest;
                changed = true;
                continue;
            }
            if *i == usize::MAX { continue; }
            let at = (*i).min(l.emails.len());
            if at < l.section || (l.unread_first.is_some() && m["__unreadSection"] == true) { l.section += 1; }
            let mut m = m.clone();
            // marks or tags that failed while the row was out: the server's values
            if let Some(back) = m["id"].as_str().and_then(|id| ABSENT.with(|a| a.borrow_mut().remove(id))) {
                for (kw, on) in back { set_keyword_value(&mut m, &kw, on); }
            }
            // an undo's rows stay listed through a sync that was begun before the undo's own
            // write (it still has them in the other folder); the next one lists them for real
            if undo { if let Some(id) = m["id"].as_str() { l.kept.insert(id.to_string()); } }
            present.extend(crate::thread_rows::members(&m).filter_map(|m| m["id"].as_str().map(String::from)));
            l.emails.insert(at, m);
            l.total += 1;
            changed = true;
        }
        if changed { *l.by_id.get_mut() = None; }
        changed
    })
}

/// Undo of a move or delete (UI thread): the rows go back into the list they left, where they
/// were, when it is still the same list (`generation`); else the sync after the undo's write
/// brings them. True when the list changed.
pub fn restore_rows(generation: u64, rows: &[(usize, Value)]) -> bool { insert_rows(generation, rows, true) }

/// The list's generation now (a new list, a reload: a new one).
pub fn list_generation() -> u64 { LIST.with(|l| l.borrow().generation) }

/// Where each of `ids` sits in the list now, with its message as listed: (index, message),
/// ascending. The rows an action is about to move away (what an undo puts back).
pub fn listed_rows(ids: &[String]) -> Vec<(usize, Value)> {
    let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
    let has = |m: &Value| m["id"].as_str().is_some_and(|id| selected.contains(id));
    LIST.with(|l| {
        let l = l.borrow();
        let mut rows = Vec::new();
        for (i, row) in l.emails.iter().enumerate() {
            if has(row) {
                let mut row = row.clone();
                if let Some(others) = row.get_mut("__threadMembers").and_then(Value::as_array_mut) { others.retain(has); }
                rows.push((i, row));
            }
        }
        rows.extend(l.emails.iter().flat_map(crate::thread_rows::siblings).filter(|m| has(m)).map(|m| (usize::MAX, m.clone())));
        rows
    })
}

/// Send an applied action to the server (blocking: a worker thread). After a failure the
/// optimistic change is undone by reloading the list; after success a sync follows.
pub fn conversation_move_scope(ids: &[String]) -> Vec<(String, String)> {
    let filter = list_filter();
    let filter = filter.get("filter").unwrap_or(&filter);
    let active = mailboxes();
    let mut source_cache = HashMap::new();
    LIST.with(|l| {
        let list = l.borrow();
        ids.iter().filter_map(|id| {
            let (row, _) = list.location(id)?;
            let m = list.message(id)?;
            let scope = m["__viewMailbox"].as_str().or(list.emails[row]["__viewMailbox"].as_str())
                .or_else(|| crate::thread_rows::filter_mailbox(filter));
            let scope = match scope {
                Some(scope) => scope.to_string(),
                None => {
                    let source_boxes = if foreign(id) {
                        let (owner, shared, _) = crate::unified::parse_row(id)?;
                        source_cache.entry((owner, shared)).or_insert_with(|| crate::unified::row_boxes(id).unwrap_or_default())
                    } else { &active };
                    source_boxes.iter().filter_map(|folder| folder["id"].as_str()).find(|folder| {
                        m["mailboxIds"][*folder] == true && crate::thread_rows::allows_mailbox(filter, folder)
                    })?.to_string()
                }
            };
            Some((crate::unified::real_id(id).to_string(), scope))
        }).collect()
    })
}

pub fn replaces_mailboxes(action: &str) -> bool { matches!(action, "delete" | "spam" | "notspam") }

pub fn uses_move_scope(action: &str) -> bool { crate::undo::moves(action) || action.starts_with("moveto:") }

/// A plain Archive would keep this message's sole membership exactly as it is.
pub fn already_in_single_archive(id: &str) -> bool {
    crate::settings::str_pref("archiveMode", "single") == "single"
        && email(id).or_else(|| conv_message(id)).is_some_and(|message| message_roles(id, &message) == ["archive"])
}

/// For the adaptive Archive control, remove the membership that gave the control its meaning.
pub fn archive_move_scope(ids: &[String], role: &str) -> Vec<(String, String)> {
    ids.iter().filter_map(|id| {
        let message = email(id).or_else(|| conv_message(id))?;
        let source = message["mailboxIds"].as_object()?.iter()
            .find(|(folder, member)| **member == true && mailbox_role(folder) == role)?.0;
        Some((crate::unified::real_id(id).to_string(), source.clone()))
    }).collect()
}

pub fn records_plain_move(action: &str) -> bool {
    matches!(action, "delete" | "archive") || action.starts_with("move:")
}

pub fn apply_remote_record(c: &Client, p: &mut ApplyPlan) -> Result<(), String> {
    if p.permanent && p.action == "delete" {
        let scoped = p.shared.as_deref().filter(|account| *account != c.account).map(|account| c.scoped(account));
        let client = scoped.as_ref().unwrap_or(c);
        p.failures = permanent_failures(client, p);
        return Ok(());
    }
    if action_keyword(&p.action).is_some_and(|(keyword, _)| p.expanded || tag_id(&keyword).is_some()) {
        p.failures = write_keywords(c, p);
        return Ok(());
    }
    if !p.expanded {
        if let Some(target) = p.action.strip_prefix("move:").map(str::to_owned) {
            return plain_named_move(c, p, &target);
        }
        if matches!(p.action.as_str(), "delete" | "archive") {
            let (destinations, failures) = plain_move(c, p)?;
            p.restore_destinations = destinations;
            p.failures = failures;
            return Ok(());
        }
        return apply_remote(c, p);
    }
    if uses_move_scope(&p.action) {
        scoped_move(c, p)?;
    } else { return apply_remote(c, p); }
    Ok(())
}

fn conversation_source_messages(c: &Client, p: &mut ApplyPlan) -> Result<Vec<(Value, String)>, String> {
    let ids: Vec<_> = p.ids.iter().cloned().map(Value::from).collect();
    let fresh = c.get_all("Email/get", &c.account, &ids, Some(&json!(["id", "mailboxIds", "keywords"])))?;
    let mut by_id: HashMap<_, _> = fresh.into_iter().filter_map(|m| Some((m["id"].as_str()?.to_string(), m))).collect();
    let sources: HashMap<_, _> = p.move_scope.iter().map(|(id, src)| (id.as_str(), src)).collect();
    let mut messages = Vec::new();
    for id in &p.ids {
        let Some(message) = by_id.remove(id) else {
            p.failures.push((id.clone(), "The message no longer exists.".into()));
            continue;
        };
        let Some(source) = sources.get(id.as_str()).filter(|source| message["mailboxIds"][source.as_str()] == true) else {
            p.failures.push((id.clone(), "The message has left its original folder.".into()));
            continue;
        };
        messages.push((message, (*source).clone()));
    }
    Ok(messages)
}

/// Invert a move into Trash or Junk by changing only the memberships the move changed.
fn restore_mailbox_memberships(original: &Value, destination: &str) -> serde_json::Map<String, Value> {
    let mut restore = serde_json::Map::new();
    restore.insert(crate::jmap::mailbox_path(destination), Value::Null);
    for (folder, _) in original.as_object().into_iter().flatten().filter(|(_, on)| **on == true) {
        restore.insert(crate::jmap::mailbox_path(folder), Value::Bool(true));
    }
    restore
}

fn scoped_move(c: &Client, p: &mut ApplyPlan) -> Result<(), String> {
    let action = p.action.as_str();
    let target_role = match action { "delete" => "trash", "archive" => "archive", "spam" => "junk", "notspam" => "inbox", _ => "" };
    let targets: HashMap<_, _> = if action == "archive" && !p.received.is_empty() {
        archive_targets(c, &p.received, &p.archive_mode)?.into_iter().flat_map(|(folder, ids)| ids.into_iter().map(move |id| (id, folder.clone()))).collect()
    } else {
        let target = if let Some(folder) = action.strip_prefix("move:") { folder.to_string() }
            else if let Some(spec) = action.strip_prefix("moveto:") { crate::unified::resolve_moveto(c, &c.account, spec)? }
            else { c.move_destination(target_role)? };
        p.ids.iter().map(|id| (id.clone(), target.clone())).collect()
    };
    let read_after = p.read_after;
    let replace_mailboxes = replaces_mailboxes(action);
    let archive = action == "archive";
    let marks: &[(&str, bool)] = match action {
        "spam" => &[("$junk", true), ("$notjunk", false)],
        "notspam" => &[("$notjunk", true), ("$junk", false)],
        _ if read_after => &[("$seen", true)],
        _ => &[],
    };
    let mut updates = Vec::new();
    for (message, source) in conversation_source_messages(c, p)? {
        let Some(id) = message["id"].as_str() else { continue; };
        let Some(target) = targets.get(id) else { continue; };
        let mut changes = serde_json::Map::new();
        let mut restore = serde_json::Map::new();
        if replace_mailboxes {
            let destination = json!({target: true});
            if message["mailboxIds"] != destination {
                changes.insert("mailboxIds".into(), destination.clone());
                restore = restore_mailbox_memberships(&message["mailboxIds"], target);
            }
        } else if &source != target {
            let remove = crate::jmap::mailbox_path(&source);
            let add = crate::jmap::mailbox_path(target);
            changes.insert(remove.clone(), Value::Null);
            changes.insert(add.clone(), json!(true));
            restore.insert(remove, json!(true));
            if message["mailboxIds"][target.as_str()] != true { restore.insert(add, Value::Null); }
        }
        for &(keyword, on) in marks {
            let path = crate::jmap::keyword_path(keyword);
            changes.insert(path.clone(), if on { json!(true) } else { Value::Null });
            restore.insert(path, if message["keywords"][keyword] == true { json!(true) } else { Value::Null });
        }
        if !changes.is_empty() {
            updates.push((id.to_string(), Value::Object(changes)));
            p.restore_patches.insert(id.to_string(), Value::Object(restore));
            p.restore_destinations.insert(id.to_string(), json!(target));
        } else if !archive {
            p.failures.push((id.to_string(), "The message is already in the destination folder.".into()));
        }
    }
    p.failures.extend(c.email_set_report(&updates, &[]));
    let failures: HashSet<_> = p.failures.iter().map(|(id, _)| id.as_str()).collect();
    p.restore_patches.retain(|id, _| !failures.contains(id.as_str()));
    p.restore_destinations.retain(|id, _| !failures.contains(id.as_str()));
    Ok(())
}

fn plain_named_move(c: &Client, p: &mut ApplyPlan, target: &str) -> Result<(), String> {
    let scoped = p.shared.as_deref().filter(|account| *account != c.account).map(|account| c.scoped(account));
    let client = scoped.as_ref().unwrap_or(c);
    let destination = json!({target: true});
    let updates: Vec<_> = p.ids.iter().map(|id| (id.clone(), json!({"mailboxIds": destination}))).collect();
    let mut batches = updates.chunks(client.max_set());
    while let Some(batch) = batches.next() {
        match client.email_update_batch(batch) {
            Ok(refused) => {
                let failed: HashSet<_> = refused.iter().map(|(id, _)| id.as_str()).collect();
                p.restore_destinations.extend(batch.iter().filter(|(id, _)| !failed.contains(id.as_str()))
                    .map(|(id, _)| (id.clone(), destination.clone())));
                p.failures.extend(refused);
            }
            Err(error) => {
                let mut unsent = Vec::new();
                if crate::writeq::connect_failed(&error) { unsent.extend(batch.iter().map(|(id, _)| id.clone())); }
                unsent.extend(batches.flatten().map(|(id, _)| id.clone()));
                p.not_sent = Some(unsent);
                return Err(error);
            }
        }
    }
    Ok(())
}

fn permanent_failures(c: &Client, p: &ApplyPlan) -> Vec<(String, String)> {
    let confirmed = p.confirmed_delete.iter().map(|(id, _)| id.as_str()).collect::<HashSet<_>>();
    let mut failures = c.destroy_confirmed(&p.confirmed_delete);
    failures.extend(p.ids.iter().filter(|id| !confirmed.contains(id.as_str()))
        .map(|id| (id.clone(), "The original message folders could not be confirmed.".into())));
    failures
}

fn write_keywords(c: &Client, p: &ApplyPlan) -> Vec<(String, String)> {
    let scoped = p.shared.as_deref().filter(|account| *account != c.account).map(|account| c.scoped(account));
    let client = scoped.as_ref().unwrap_or(c);
    let patch: serde_json::Map<_, _> = action_keywords(&p.action).into_iter()
        .map(|(keyword, on)| (crate::jmap::keyword_path(&keyword), if on { json!(true) } else { Value::Null })).collect();
    let updates: Vec<_> = p.ids.iter().map(|id| (id.clone(), Value::Object(patch.clone()))).collect();
    client.email_set_report(&updates, &[])
}

pub fn apply_remote(c: &Client, p: &ApplyPlan) -> Result<(), String> {
    let ids = &p.ids;
    let check = |r: (usize, Vec<String>)| if r.1.is_empty() { Ok(()) } else { Err(r.1.join("; ")) };
    if p.permanent && p.action == "delete" {
        let scoped = p.shared.as_deref().filter(|account| *account != c.account).map(|account| c.scoped(account));
        let failures = permanent_failures(scoped.as_ref().unwrap_or(c), p);
        if failures.is_empty() { return Ok(()); }
        return Err(format!("Skipped {} messages. {}", failures.len(), failures[0].1));
    }
    if matches!(p.action.as_str(), "delete" | "archive") {
        let (_, failures) = plain_move(c, p)?;
        return if failures.is_empty() { Ok(()) } else { Err(failures.into_iter().map(|(_, error)| error).collect::<Vec<_>>().join("; ")) };
    }
    if action_keyword(&p.action).is_some_and(|(keyword, _)| tag_id(&keyword).is_some()) {
        let failures = write_keywords(c, p);
        return if failures.is_empty() { Ok(()) } else { Err(failures.into_iter().map(|(_, error)| error).collect::<Vec<_>>().join("; ")) };
    }
    if let Some(acct) = &p.shared { return crate::unified::shared_apply(c, acct, ids, &p.action); }
    match p.action.as_str() {
        "spam" => c.mark_spam(ids, true),
        "notspam" => c.mark_spam(ids, false),
        "star" => check(c.set_keyword(ids, "$flagged", true)?),
        "unstar" => check(c.set_keyword(ids, "$flagged", false)?),
        "pin" => check(c.set_keyword(ids, "$pinned", true)?),
        "unpin" => check(c.set_keyword(ids, "$pinned", false)?),
        "read" => check(c.set_keyword(ids, "$seen", true)?),
        "unread" => check(c.set_keyword(ids, "$seen", false)?),
        a if a.starts_with("move:") => check(c.move_to(ids, &a[5..])?),
        // another account's rows: the folder with the same role or name there
        a if a.starts_with("moveto:") => { let t = crate::unified::resolve_moveto(c, &c.account, &a[7..])?; check(c.move_to(ids, &t)?) }
        a => Err(format!("Unknown action {a}")),
    }
}

/// Folder path under Archive for a message received at `received` (Bulwark archiveEmails:
/// the local year, and for "month" the two-digit month inside it).
pub fn archive_path(received: &str, mode: &str) -> Vec<String> {
    let Some(t) = parse_time(&json!(received)) else { return vec![] };
    match mode {
        "year" => vec![t.year().to_string()],
        "month" => vec![t.year().to_string(), format!("{:02}", t.month())],
        _ => vec![],
    }
}

#[cfg(test)]
#[test]
fn permanent_delete_skips_messages_moved_to_another_mailbox() {
    let client = Client::fake("https://permanent-delete.example.test", "own", &[], |calls| {
        let args = &calls[0][1];
        let tag = &calls[0][2];
        Ok(vec![match calls[0][0].as_str().unwrap() {
            "Email/get" => json!(["Email/get", {"state": "fresh", "list": [
                {"id": "held", "mailboxIds": {"junk": true}},
                {"id": "moved", "mailboxIds": {"junk": true, "archive": true}}
            ]}, tag]),
            "Mailbox/get" => json!(["Mailbox/get", {"list": [{"id": "junk", "role": "junk"}]}, tag]),
            "Email/set" => {
                assert_eq!(args["ifInState"], "fresh");
                assert_eq!(args["destroy"], json!(["held"]));
                json!(["Email/set", {"destroyed": ["held"]}, tag])
            }
            other => panic!("unexpected {other}"),
        }])
    });
    let mut plan = ApplyPlan { action: "delete".into(), ids: vec!["held".into(), "moved".into()], shared: None,
        permanent: true, confirmed_delete: ["held", "moved"].map(|id| (id.into(),
            crate::jmap::DeleteConfirmation::new(&json!({"mailboxIds": {"junk": true}}), crate::jmap::DeleteReason::FolderRole("junk".into())).unwrap())).into(),
        read_after: false, received: vec![], archive_mode: String::new(), removed: true, close_reader: false,
        open_next: None, expanded: false, move_scope: vec![], failures: vec![], not_sent: None, restore_patches: HashMap::new(),
        restore_destinations: HashMap::new() };
    apply_remote_record(&client, &mut plan).unwrap();
    assert_eq!(plan.failures.len(), 1);
    assert_eq!(plan.failures[0].0, "moved");
}

#[cfg(test)]
#[test]
fn shared_trash_and_read_is_one_write_and_a_permanent_plan_only_destroys() {
    let c = Client::fake("https://shared-delete.example.test", "own", &[], |calls| {
        let args = &calls[0][1];
        assert_eq!(args["accountId"], "shared");
        match calls[0][0].as_str().unwrap() {
            "Mailbox/get" => Ok(vec![json!(["Mailbox/get", {"list": [{"id": "trash", "role": "trash"}]}, "0"])]),
            "Email/get" => Ok(vec![json!(["Email/get", {"state": "s", "list": [{"id": "hard", "mailboxIds": {"trash": true}}]}, "g"])]),
            "Email/set" if args["destroy"] == json!(["hard"]) => {
                assert_eq!(args["ifInState"], "s");
                Ok(vec![json!(["Email/set", {"destroyed": ["hard"]}, "set"])])
            }
            "Email/set" => {
                assert_eq!(args["update"], json!({"soft": {"mailboxIds": {"trash": true}, "keywords/$seen": true}}));
                Ok(vec![json!(["Email/set", {"updated": {"soft": null}}, "s"])])
            }
            other => panic!("Unexpected method {other}"),
        }
    });
    let mut plan = ApplyPlan { action: "delete".into(), ids: vec!["soft".into()], shared: Some("shared".into()),
        permanent: false, confirmed_delete: vec![], read_after: true, received: vec![], archive_mode: String::new(), removed: true, close_reader: false, open_next: None,
        expanded: false, move_scope: vec![], failures: vec![], not_sent: None, restore_patches: HashMap::new(), restore_destinations: HashMap::new() };
    assert_eq!(apply_remote(&c, &plan), Ok(()));
    plan.ids = vec!["hard".into()];
    plan.permanent = true;
    plan.confirmed_delete = vec![("hard".into(), crate::jmap::DeleteConfirmation::new(
        &json!({"mailboxIds": {"trash": true}}), crate::jmap::DeleteReason::FolderRole("trash".into())).unwrap())];
    plan.read_after = false;
    assert_eq!(apply_remote(&c, &plan), Ok(()));
}

fn plain_move(c: &Client, p: &ApplyPlan) -> Result<(HashMap<String, Value>, Vec<(String, String)>), String> {
    let scoped = p.shared.as_deref().filter(|account| *account != c.account).map(|account| c.scoped(account));
    let client = scoped.as_ref().unwrap_or(c);
    let target_role = if p.action == "archive" { "archive" } else { "trash" };
    let groups = if p.shared.is_none() && p.action == "archive" && !p.received.is_empty() {
        archive_targets(client, &p.received, &p.archive_mode)?
    } else {
        let target = if p.shared.is_some() {
            client.role_ids()?.remove(target_role).ok_or_else(|| format!("The shared account has no {target_role} folder."))?
        } else { client.move_destination(target_role)? };
        vec![(target, p.ids.clone())]
    };
    let mut destinations = HashMap::new();
    let mut updates = Vec::new();
    for (target, ids) in groups {
        for id in ids {
            let mut patch = json!({"mailboxIds": {target.as_str(): true}});
            if p.read_after { patch["keywords/$seen"] = Value::Bool(true); }
            destinations.insert(id.clone(), patch["mailboxIds"].clone());
            updates.push((id, patch));
        }
    }
    let mut failures = client.email_set_report(&updates, &[]);
    failures.extend(p.ids.iter().filter(|id| !destinations.contains_key(*id))
        .map(|id| (id.clone(), "The destination folder could not be confirmed.".into())));
    for (id, _) in &failures { destinations.remove(id); }
    Ok((destinations, failures))
}

fn archive_targets(c: &Client, received: &[(String, String)], mode: &str) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut boxes = c.mailboxes()?;
    let archive = boxes.iter().find(|m| m["role"] == "archive").and_then(|m| m["id"].as_str().map(String::from))
        .ok_or("There is no Archive folder.")?;
    let mut groups: Vec<(String, Vec<String>)> = vec![];
    for (id, at) in received {
        let mut parent = archive.clone();
        for name in archive_path(at, mode) {
            let found = boxes.iter().find(|m| m["parentId"].as_str() == Some(parent.as_str()) && m["name"] == name.as_str())
                .and_then(|m| m["id"].as_str().map(String::from));
            parent = match found {
                Some(f) => f,
                None => {
                    let new = c.create_mailbox(&name, Some(&parent))?;
                    boxes.push(json!({"id": new, "name": name, "parentId": parent}));
                    new
                }
            };
        }
        match groups.iter_mut().find(|g| g.0 == parent) { Some(g) => g.1.push(id.clone()), None => groups.push((parent, vec![id.clone()])) }
    }
    Ok(groups)
}

/// How an action on `msgs` (their `mailboxIds` and `$seen` as they are before it) changes the
/// folder counts: (mailbox id, total change, unread change), one entry per folder. A move (archive,
/// trash, junk, back to the inbox, a folder) takes each message out of every folder it is in and
/// into `target` (when known; read there with `read_after`, the "trash and mark read" delete);
/// a permanent delete only takes them out; read / unread change the unread count of every folder
/// the message is in. Pure (the window applies it with [`adjust_counts`]).
pub fn count_deltas(msgs: &[Value], action: &str, target: Option<&str>, permanent: bool, read_after: bool) -> Vec<(String, i64, i64)> {
    let mut out: Vec<(String, i64, i64)> = Vec::new();
    let mut add = |id: &str, t: i64, u: i64| {
        if t == 0 && u == 0 { return; }
        match out.iter_mut().find(|x| x.0 == id) { Some(x) => { x.1 += t; x.2 += u; } None => out.push((id.to_string(), t, u)) }
    };
    let moving = matches!(action, "delete" | "archive" | "spam" | "notspam") || action.starts_with("move:");
    for m in msgs {
        // Shared mailbox ids may collide with the active login's folders. Their counts are refreshed by push.
        if m["__jmap"].is_string() || m["id"].as_str().is_some_and(crate::shared_mail::is_shared) { continue; }
        let unseen = m["keywords"]["$seen"].as_bool() != Some(true);
        let boxes: Vec<String> = m["mailboxIds"].as_object().map(|o| o.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect()).unwrap_or_default();
        match action {
            "read" if unseen => for b in &boxes { add(b, 0, -1); },
            "unread" if !unseen => for b in &boxes { add(b, 0, 1); },
            _ if moving => {
                // a message already in the target stays there
                if target.is_some_and(|t| boxes.len() == 1 && boxes[0] == t) && !permanent { continue; }
                // a message also in the target keeps its place there: nothing is added to it again
                // (only "trash and mark read" takes it out of the unread count)
                let target = target.filter(|_| !permanent);
                let held = target.is_some_and(|t| boxes.iter().any(|b| b == t));
                for b in boxes.iter().filter(|b| !(held && Some(b.as_str()) == target)) { add(b, -1, if unseen { -1 } else { 0 }); }
                match (target, held) {
                    (Some(t), false) => add(t, 1, if unseen && !read_after { 1 } else { 0 }),
                    (Some(t), true) if unseen && read_after => add(t, 0, -1),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out
}

/// The loaded folders take count changes ([`count_deltas`]) at once: the tree, the window title
/// and the account's unread badge follow without waiting for the server (the next folder load
/// replaces them with the server's own).
pub fn adjust_counts(deltas: &[(String, i64, i64)]) {
    BOXES.with(|b| {
        let mut b = b.borrow_mut();
        for (id, t, u) in deltas {
            if let Some(m) = b.list.iter_mut().find(|m| m["id"] == id.as_str()) {
                // the sums are kept unclamped (`_rawTotal`, `_rawUnread`), so changes undone in
                // another order than they were made add back up; the counts shown are clamped.
                // A raw value that no longer matches the count shown (the server's replaced it)
                // is not used.
                let (shown_t, shown_u) = (m["totalEmails"].as_i64().unwrap_or(0), m["unreadEmails"].as_i64().unwrap_or(0));
                let raw = (m["_rawTotal"].as_i64(), m["_rawUnread"].as_i64());
                let (rt, ru) = match raw {
                    (Some(rt), Some(ru)) if rt.max(0) == shown_t && ru.clamp(0, rt.max(0)) == shown_u => (rt, ru),
                    _ => (shown_t, shown_u),
                };
                let (rt, ru) = (rt + t, ru + u);
                let total = rt.max(0);
                m["totalEmails"] = json!(total);
                m["unreadEmails"] = json!(ru.clamp(0, total));
                m["_rawTotal"] = json!(rt);
                m["_rawUnread"] = json!(ru);
            }
        }
    });
}

/// The loaded folder with role `role` (inbox, archive, trash, junk), if there is one.
pub fn role_folder(role: &str) -> Option<String> {
    BOXES.with(|b| b.borrow().list.iter().find(|m| m["role"] == role).and_then(|m| m["id"].as_str().map(String::from)))
}

/// The folder an action puts messages in, when it moves them (None: it does not, or that
/// folder is not loaded).
pub fn action_target(action: &str) -> Option<String> {
    match action {
        "archive" => role_folder("archive"),
        "delete" => role_folder("trash"),
        "spam" => role_folder("junk"),
        "notspam" => role_folder("inbox"),
        a => a.strip_prefix("move:").map(String::from),
    }
}

/// Mark the row as read locally (the reader opened it).
pub fn mark_read_local(rows: &mut [Mail], id: &str) {
    patch_local(&[id.to_string()], |m| m["keywords"]["$seen"] = json!(true));
    refresh_conversation_unread(rows, id);
}

/// Undoes [`mark_read_local`] (the server did not take the mark).
pub fn mark_unread_local(rows: &mut [Mail], id: &str) {
    patch_local(&[id.to_string()], |m| m["keywords"]["$seen"] = json!(false));
    refresh_conversation_unread(rows, id);
}

fn refresh_conversation_unread(rows: &mut [Mail], id: &str) {
    LIST.with(|l| {
        let l = l.borrow();
        let Some(message) = l.emails.iter().find(|m| crate::thread_rows::members(m).any(|e| e["id"] == id)) else { return; };
        let Some(listed) = message["id"].as_str() else { return };
        // the row that shows it: its own, or the similar-emails group's it is folded into; unread
        // while any message the row stands for is
        if let Some(row) = rows.iter_mut().find(|r| r.id == listed || r.similar.iter().any(|s| s == listed)) {
            row.unread = std::iter::once(&row.id).chain(&row.similar).filter_map(|m| l.message(m)).any(crate::thread_rows::unread);
        }
    });
}

/// Previews often pad with invisible characters (zero-width, soft hyphen, combining grapheme
/// joiner, Hangul fillers) that browsers draw as nothing; drop them and collapse whitespace.
pub fn clean_preview(p: &str) -> String {
    let invisible = |c: char| matches!(c as u32,
        0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F |
        0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xE0000..=0xE007F);
    let t: String = p.chars().filter(|c| !invisible(*c)).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() { "No preview available".into() } else { t }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tell_accounts_apart_follows_its_select_alone() {
        use serde_json::json;
        let mark = super::account_mark_of;
        assert_eq!(mark(None, true), "dot");
        assert_eq!(mark(Some(&json!(false)), true), "dot", "an old stored false still reads as the dot");
        assert_eq!(mark(Some(&json!(true)), true), "tint");
        assert_eq!(mark(Some(&json!("dot")), true), "dot");
        assert_eq!(mark(Some(&json!("tint")), true), "tint");
        assert_eq!(mark(Some(&json!("none")), true), "none");
        assert_eq!(mark(Some(&json!("dot")), false), "none", "one account has nothing to tell apart");
    }

    #[test]
    fn the_default_shape_follows_the_grouping_rule() {
        let s = super::default_shape(true, false);
        assert_eq!(s[0].0.as_deref(), Some("Today"));
        assert_eq!(s[1].0.as_deref(), Some("Yesterday"));
        assert_eq!(s.last().map(|g| g.1), Some(usize::MAX), "the last group fills the rest");
        assert_eq!(super::default_shape(false, false), vec![(None, usize::MAX)]);
        assert_eq!(super::default_shape(true, true)[0].0.as_deref(), Some("Unread"));
    }

    #[test]
    fn ancestors_walk_up_the_tree() {
        let l = vec![json!({"id": "a"}), json!({"id": "b", "parentId": "a"}), json!({"id": "c", "parentId": "b"}),
            json!({"id": "x", "parentId": "y"}), json!({"id": "y", "parentId": "x"})];
        assert_eq!(super::ancestors_of(&l, "c"), ["b", "a"]);
        assert!(super::ancestors_of(&l, "a").is_empty());
        assert!(super::ancestors_of(&l, "missing").is_empty());
        // a cycle ends
        assert_eq!(super::ancestors_of(&l, "x").len(), 64);
    }

    use super::*;

    #[test]
    fn forced_read_never_toggles() {
        assert_eq!(forced("read!"), Some("read"));
        assert_eq!(forced("unread!"), Some("unread"));
        assert_eq!(forced("read"), None);
        assert_eq!(resolve_toggle(&["nope".into()], "read!"), "read");
        assert_eq!(resolve_toggle(&["nope".into()], "unread!"), "unread");
    }

    #[test]
    fn unread_badge_title() {
        assert_eq!(badge_title(true, 5), "(5) mdmail");
        assert_eq!(badge_title(true, 0), "mdmail");
        assert_eq!(badge_title(false, 5), "mdmail");
    }

    #[test]
    fn archive_paths() {
        // local time of the message: mid-year dates are safe in any time zone
        assert_eq!(archive_path("2024-06-15T12:00:00Z", "year"), vec!["2024"]);
        assert_eq!(archive_path("2024-06-15T12:00:00Z", "month"), vec!["2024", "06"]);
        assert!(archive_path("2024-06-15T12:00:00Z", "single").is_empty());
        assert!(archive_path("nonsense", "year").is_empty());
        assert_eq!(unread_section_size(50), 50);
        assert_eq!(unread_section_size(7), 25);
    }

    // ---------------- incremental row updates (#8, #19) ----------------

    fn msg(id: &str, from: &str, at: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "from": [{"name": from, "email": format!("{}@example.test", from.to_lowercase())}],
            "receivedAt": at,
            "subject": format!("Subject {id}"),
            "preview": format!("Preview {id}"),
            "keywords": {"$seen": false},
            "hasAttachment": false,
            "threadId": format!("thread-{id}"),
        })
    }

    /// A message with the list's optional parts: read/flagged, a tag, files (one real, one inline).
    fn rich(id: &str, from: &str, at: &str, seen: bool, flagged: bool, label: Option<&str>) -> Value {
        let mut kw = serde_json::Map::new();
        kw.insert("$seen".into(), json!(seen));
        if flagged { kw.insert("$flagged".into(), json!(true)); }
        if let Some(l) = label { kw.insert(format!("$label:{l}"), json!(true)); }
        json!({
            "id": id,
            "from": [{"name": from, "email": format!("{}@example.test", from.to_lowercase())}],
            "receivedAt": at,
            "subject": format!("Subject {id}"),
            "preview": format!("Preview {id}\u{200b}   with\tspace"),
            "keywords": Value::Object(kw),
            "hasAttachment": true,
            "threadId": format!("thread-{id}"),
            "attachments": [
                {"name": format!("{id}.pdf"), "type": "application/pdf"},
                {"name": "inline.png", "type": "image/png", "cid": "c1"},
            ],
        })
    }

    fn list_state(emails: Vec<serde_json::Value>) -> ListState {
        ListState { emails, total: 100, threads: HashMap::new(), ..Default::default() }
    }

    #[test]
    fn imported_color_tags_match_list_reader_drop_and_discovery() {
        let load = start_list(tag_filter("blue"));
        let make = |id, keywords| json!({"id": id, "mailboxIds":{"inbox":true}, "keywords": keywords});
        let legacy = make("color", json!({"$color:blue":true}));
        let both = make("both", json!({"$label:blue":true,"$color:blue":true}));
        let off = make("off", json!({"$color:blue":false}));
        let messages = vec![legacy.clone(), both.clone(), off];
        list_landed_local(load.generation, crate::jmap::ListPage { total: 3, emails: messages.clone(), ..Default::default() });
        let names: HashMap<_, _> = list_rows().into_iter().filter(|m| !m.id.is_empty()).map(|m| (m.id, m.tag_names)).collect();
        assert_eq!(names["color"], ["Blue"]);
        assert_eq!(names["both"], ["Blue"]);
        assert!(names["off"].is_empty());
        assert_eq!(crate::ui::reader_pane::tag_chips(&legacy).iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(), ["Blue"]);
        assert_eq!(crate::ui::reader_pane::tag_chips(&both).len(), 1);
        assert_eq!(crate::dnd::mail_drop_action(&crate::dnd::MailDrop::Tag("blue".into()), &[legacy, both]),
            Some(("untag:blue".into(), vec!["color".into(), "both".into()])));
        assert_eq!(crate::tags::discover(&messages).found, [("blue".into(), 2)]);
        let (source, writes) = crate::unified::scope_tests::fixture("tagged-r7", "fixture",
            vec![json!({"id":"inbox","role":"inbox"})], messages);
        let (page, _) = fetch_view(&source.client, tag_filter("blue"), 50, &[], None, false, Default::default()).unwrap();
        assert_eq!(page.emails.iter().filter_map(|m| m["id"].as_str()).collect::<Vec<_>>(), ["color", "both"]);
        page.mail_scope.unwrap().prepare(&Default::default()).unwrap().write();
        assert_eq!(*writes.lock().unwrap(), [("tagged-r7".into(),"color".into()), ("tagged-r7".into(),"both".into())]);
    }

    #[test]
    fn tag_list_removes_untagged_rows_and_restores_on_refusal_or_undo() {
        let tag = tag_filter("blue");
        let message = json!({"id": "a", "keywords": {"$label:blue": true}});
        let load = start_list(tag);
        list_landed_local(load.generation, crate::jmap::ListPage {
            emails: vec![message], total: 1, ..Default::default()
        });
        let ids = vec!["a".into()];
        let refused = revert_for(&ids, "untag:blue");
        let plan = apply_local(&ids, "untag:blue", SEARCH, "a", &ids);
        assert!(plan.removed && plan.close_reader);
        assert_eq!(list_counts(), (0, 0));
        assert!(settle(&refused, false));
        assert_eq!(list_counts(), (1, 1));
        assert_eq!(email("a").unwrap()["keywords"]["$label:blue"], true);

        let accepted = revert_for(&ids, "untag:blue");
        apply_local(&ids, "untag:blue", SEARCH, "", &ids);
        settle(&accepted, true);
        assert!(!has_email("a"));
        let undo = revert_for(&ids, "tag:blue");
        apply_local(&ids, "tag:blue", SEARCH, "", &ids);
        assert_eq!(list_counts(), (1, 1));
        assert!(settle(&undo, false));
        assert_eq!(list_counts(), (0, 0));
        forget_list();
    }

    #[test]
    fn tag_undo_does_not_insert_into_a_different_search_generation() {
        let tag = tag_filter("blue");
        let load = start_list(tag.clone());
        list_landed_local(load.generation, crate::jmap::ListPage {
            emails: vec![json!({"id": "a", "subject": "Invoice", "keywords": {"$label:blue": true}})],
            total: 1, ..Default::default()
        });
        let ids = vec!["a".into()];
        let removed = revert_for(&ids, "untag:blue");
        apply_local(&ids, "untag:blue", SEARCH, "", &ids);
        settle(&removed, true);

        let narrowed = start_list(and(&tag, json!({"subject": "nevermatches"})));
        list_landed_local(narrowed.generation, Default::default());
        let undo = revert_for(&ids, "tag:blue");
        apply_local(&ids, "tag:blue", SEARCH, "", &ids);
        settle(&undo, true);
        assert_eq!(list_counts(), (0, 0));
        assert!(!has_email("a"));
        forget_list();
    }

    #[test]
    fn moving_to_inbox_rechecks_tag_and_folder_membership() {
        let _settings = crate::settings::CacheScope::new();
        let tag = tag_filter("orange");
        let archived = [
            json!({"id": "a", "mailboxIds": {"archive": true}, "keywords": {"$label:orange": true}}),
            json!({"id": "b", "mailboxIds": {"archive": true}, "keywords": {"$color:orange": true}}),
        ];
        let ids = vec!["a".into(), "b".into()];
        for (filter, stays) in [(tag.clone(), true), (and(&tag, json!({"inMailbox": "archive"})), false)] {
            let load = start_list(filter);
            list_landed_local(load.generation, crate::jmap::ListPage {
                emails: archived.to_vec(), total: 2, ..Default::default()
            });
            let move_scope: Vec<_> = ids.iter().map(|id: &String| (id.clone(), "archive".into())).collect();
            let planned = crate::ui::actions::run_resolved_rows_scoped(
                &ids, "move:inbox", SEARCH, "a", &ids, true, Some(&move_scope));
            assert_eq!(planned.plan.close_reader, !stays);
            assert_eq!(list_counts().0, if stays { 2 } else { 0 });
            if stays {
                for id in &ids {
                    let row = email(id).unwrap();
                    assert_eq!(row["mailboxIds"], json!({"inbox": true}));
                    assert!(message_has_tag(&row, "orange"));
                }
            }
            let undo = planned.undo.unwrap();
            assert!(restore_rows(undo.generation, &undo.rows));
            for (id, original) in ids.iter().zip(&archived) {
                let row = email(id).unwrap();
                assert_eq!(row["mailboxIds"], original["mailboxIds"]);
                assert_eq!(row["keywords"], original["keywords"]);
            }
            assert_eq!(list_counts().0, 2);
        }
        forget_list();
    }

    #[test]
    fn archive_retains_tag_membership_but_removes_out_of_scope_rows() {
        let _settings = crate::settings::CacheScope::new();
        install_mailboxes("test", "archive-in-tag", vec![json!({"id": "inbox", "role": "inbox"}), json!({"id": "archive", "role": "archive"})]);
        let tagged = json!({"id": "m", "mailboxIds": {"inbox": true}, "keywords": {"$label:orange": true}});
        let ids = vec!["m".into()];
        let tag = tag_filter("orange");
        for (filter, stays) in [(tag.clone(), true), (and(&tag, json!({"inMailbox": "inbox"})), false)] {
            let load = start_list(filter);
            list_landed_local(load.generation, crate::jmap::ListPage { emails: vec![tagged.clone()], total: 1, ..Default::default() });
            let planned = crate::ui::actions::run_resolved_rows(&ids, "archive", SEARCH, "m", &ids, false);
            assert_eq!(list_counts().0, usize::from(stays));
            assert_eq!(planned.plan.close_reader, !stays);
            if stays { assert_eq!(email("m").unwrap()["mailboxIds"], json!({"archive": true})); }
            assert!(settle(&planned.revert, false));
            assert_eq!(email("m").unwrap()["mailboxIds"], tagged["mailboxIds"]);
        }
        forget_list();
    }

    fn prefs() -> crate::settings::Settings {
        crate::settings::Settings::with_prefs(serde_json::Map::new())
    }

    fn settings(pairs: &[(&str, Value)]) -> crate::settings::Settings {
        let mut m = serde_json::Map::new();
        for (k, v) in pairs { m.insert((*k).to_string(), v.clone()); }
        crate::settings::Settings::with_prefs(m)
    }

    /// Every field of `Mail`, compared by name. A test failure names what differs, and a field
    /// `same_row` forgot cannot make the equivalence tests pass by being skipped here too.
    fn assert_same_fields(a: &Mail, b: &Mail, what: &str) {
        assert_eq!(a.id, b.id, "{what}: id");
        assert_eq!(a.sender, b.sender, "{what}: sender");
        assert_eq!(a.initials, b.initials, "{what}: initials");
        assert_eq!(a.color, b.color, "{what}: color");
        assert_eq!(a.subject, b.subject, "{what}: subject");
        assert_eq!(a.preview, b.preview, "{what}: preview");
        assert_eq!(a.time, b.time, "{what}: time");
        assert_eq!(a.unread, b.unread, "{what}: unread");
        assert_eq!(a.attach, b.attach, "{what}: attach");
        assert_eq!(a.header, b.header, "{what}: header");
        assert_eq!(a.threads, b.threads, "{what}: threads");
        assert_eq!(a.flagged, b.flagged, "{what}: flagged");
        assert_eq!(a.answered, b.answered, "{what}: answered");
        assert_eq!(a.checked, b.checked, "{what}: checked");
        assert_eq!(a.draft, b.draft, "{what}: draft");
        assert_eq!(a.account, b.account, "{what}: account");
        assert_eq!(a.account_color, b.account_color, "{what}: account-color");
        assert_eq!(a.code, b.code, "{what}: code");
        assert_eq!(a.row_tint, b.row_tint, "{what}: row-tint");
        assert_eq!(a.hl, b.hl, "{what}: hl");
        assert_eq!(a.hl_subject, b.hl_subject, "{what}: hl-subject");
        assert_eq!(a.hl_preview, b.hl_preview, "{what}: hl-preview");
        assert_eq!(a.tags, b.tags, "{what}: tags");
        assert_eq!(a.files, b.files, "{what}: files");
        assert_eq!(a.avatar_sender, b.avatar_sender, "{what}: avatar sender");
        assert_eq!(a.similar, b.similar, "{what}: similar");
    }

    fn assert_rows_named(model: &[Mail], expected: &[Mail], what: &str) {
        assert_eq!(model.len(), expected.len(), "{what}: row count");
        for (i, e) in expected.iter().enumerate() {
            let a = &model[i];
            assert_same_fields(a, e, &format!("{what} row {i}"));
            // and the comparison the update path uses must agree: a rebuilt row is "the same"
            assert!(same_row(a, e), "{what} row {i}: same_row sees a difference");
        }
    }

    fn assert_rows(model: &[Mail], expected: &[Mail]) {
        assert_rows_named(model, expected, "list");
    }

    fn three() -> Vec<Value> {
        vec![
            msg("a", "Alice", "2024-06-15T12:00:00Z"),
            msg("b", "Bob", "2024-06-16T12:00:00Z"),
            msg("c", "Carol", "2024-06-17T12:00:00Z"),
        ]
    }

    #[test]
    fn checkbox_toggle_matches_full_rebuild() {
        let mut st = list_state(three());
        let p = prefs();
        let mut model = build_rows(&st, &p);
        toggle_checked_of(&mut model, &mut st, "b");
        assert_rows(&model, &build_rows(&st, &p));
        // toggle it back
        toggle_checked_of(&mut model, &mut st, "b");
        assert_rows(&model, &build_rows(&st, &p));
    }

    #[test]
    fn select_all_matches_full_rebuild() {
        let mut st = list_state(three());
        let p = prefs();
        let mut model = build_rows(&st, &p);
        select_all_of(&mut model, &mut st);
        assert_rows(&model, &build_rows(&st, &p));
        select_all_of(&mut model, &mut st);
        assert_rows(&model, &build_rows(&st, &p));
    }

    #[test]
    fn mark_read_matches_full_rebuild() {
        let mut st = list_state(three());
        let p = prefs();
        let mut model = build_rows(&st, &p);
        for m in st.emails.iter_mut() {
            if ["b", "c"].contains(&m["id"].as_str().unwrap_or("")) { m["keywords"]["$seen"] = serde_json::json!(true); }
        }
        refresh_marked_of(&mut model, &st, &["b".to_string(), "c".to_string()], &p);
        assert_rows(&model, &build_rows(&st, &p));
    }

    #[test]
    fn mark_tag_matches_full_rebuild() {
        let mut st = list_state(three());
        let p = prefs();
        let mut model = build_rows(&st, &p);
        for m in st.emails.iter_mut() {
            if m["id"] == "b" { m["keywords"]["$label:red"] = serde_json::json!(true); }
        }
        refresh_marked_of(&mut model, &st, &["b".to_string()], &p);
        assert_rows(&model, &build_rows(&st, &p));
    }

    #[test]
    fn load_more_matches_full_rebuild() {
        let mut st = list_state(vec![msg("a", "Alice", "2024-06-15T12:00:00Z"), msg("b", "Bob", "2024-06-15T13:00:00Z")]);
        let p = prefs();
        let mut model = build_rows(&st, &p);
        // the next page appends two messages in a later month (a new date group header)
        st.emails.extend([msg("c", "Carol", "2024-07-20T08:30:00Z"), msg("d", "Dan", "2024-07-20T09:00:00Z")]);
        assert!(append_rows_of(&mut model, &st, 2, &p), "the page is refused");
        assert_rows(&model, &build_rows(&st, &p));
    }

    /// A load-more started before the list was emptied (sign-out swaps in an empty model) must not
    /// write its rows at an offset of the list it was built for: it is refused instead, so the
    /// caller rebuilds.
    #[test]
    fn append_after_the_model_was_replaced_is_refused() {
        let mut st = list_state(three());
        let p = prefs();
        let mut model = build_rows(&st, &p);
        st.emails.extend([msg("d", "Dan", "2024-07-20T08:30:00Z"), msg("e", "Eve", "2024-07-20T09:00:00Z")]);
        // the model the page was built for is gone: the one now shown is empty
        let mut empty: Vec<Mail> = vec![];
        assert!(!append_rows_of(&mut empty, &st, 3, &p));
        assert!(empty.is_empty());
        // a model of another length is not written either (the rows would sit at the wrong place)
        assert!(!append_rows_of(&mut model, &st, 4, &p));
        assert_eq!(model.len(), 3);
    }

    /// A row is only written where its own id sits: a mark for a message whose row is not at that
    /// position (the model was replaced, or holds another list) leaves the row alone.
    #[test]
    fn refresh_marked_skips_a_row_of_another_message() {
        let mut st = list_state(three());
        let p = prefs();
        // a model with other messages, at the same positions
        let mut other = build_rows(&list_state(vec![
            msg("x", "Xena", "2024-06-15T12:00:00Z"),
            msg("y", "Yuri", "2024-06-16T12:00:00Z"),
            msg("z", "Zoe", "2024-06-17T12:00:00Z"),
        ]), &p);
        let before: Vec<Mail> = other.clone();
        st.emails[0]["keywords"]["$seen"] = json!(true);
        st.emails[1]["keywords"]["$label:red"] = json!(true);
        refresh_marked_of(&mut other, &st, &["a".to_string(), "b".to_string(), "missing".to_string()], &p);
        assert_rows(&other, &before);
        // when the model does hold those messages, a mark updates its row
        let mut model = build_rows(&st, &p);
        st.emails[2]["keywords"]["$seen"] = json!(true);
        refresh_marked_of(&mut model, &st, &["c".to_string()], &p);
        assert_rows(&model, &build_rows(&st, &p));
    }

    /// A message kept on a tab (read since, so the server's query no longer returns it) stays
    /// where it was after a reload, under the same date heading as its neighbours, and paging
    /// continues after the rows the query did return.
    #[test]
    fn a_kept_row_survives_a_reload_and_paging() {
        let p = prefs();
        let day = |id: &str, from: &str| msg(id, from, "2024-06-16T12:00:00Z");
        LIST.with(|l| {
            let mut l = l.borrow_mut();
            *l = ListState::default();
            l.filter = json!({"inMailbox": "mb1"});
            l.emails = vec![day("a", "Alice"), day("b", "Bob"), day("c", "Carol")];
            l.total = 5;
            l.kept.insert("b".into());
            // the reload answers without b (it was read)
            let before = std::mem::replace(&mut l.emails, vec![day("a", "Alice"), day("c", "Carol")]);
            l.total = 4;
            let st = &mut *l;
            restore_kept(st, before, &[]);
            assert_eq!(st.emails.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a", "b", "c"]);
            // one date heading for the three, not one for the kept row
            let rows = build_rows(st, &p);
            assert_eq!(rows.iter().filter(|r| !r.header.is_empty()).count(), 1);
        });
        assert_eq!(email("b").and_then(|m| m["id"].as_str().map(String::from)).as_deref(), Some("b"));
        assert!(has_more());
        let m = start_more().expect("a next page");
        assert_eq!((m.pos(), m.anchor.as_deref()), (2, Some("c")));
        // the page lands after all three rows; the rows built so far take it
        let mut rows = list_rows();
        let (landed, _) = more_loaded(&m, Ok((crate::jmap::ListPage { emails: vec![day("d", "Dan"), day("e", "Eve")], total: 4, ..Default::default() }, HashMap::new())));
        assert_eq!(landed, MoreLanded::Append(3));
        assert!(append_rows(&mut rows, 3));
        assert_eq!(rows.len(), 5);
        assert!(!has_more());
        LIST.with(|l| *l.borrow_mut() = ListState::default());
    }

    /// A message a push adds lands at the query's index, not shifted by a kept row above it.
    #[test]
    fn a_pushed_row_lands_at_its_query_index_past_a_kept_row() {
        let day = |id: &str| msg(id, "Ann", "2024-06-16T12:00:00Z");
        LIST.with(|l| {
            let mut l = l.borrow_mut();
            *l = ListState::default();
            // the query returns a, c; b is kept above c
            l.emails = vec![day("a"), day("b"), day("c")];
            l.total = 2;
            l.kept.insert("b".into());
            l.extra.insert("b".into());
            let d = crate::jmap::ListDelta { added: vec![("n".into(), 1)], emails: [("n".to_string(), day("n"))].into_iter().collect(), ..Default::default() };
            apply_delta_keeping(&mut l, &d);
            let st = &*l;
            // n is second in the query (after a), b back at its place
            assert_eq!(st.emails.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a", "b", "n", "c"]);
            *l = ListState::default();
        });
    }

    /// An action on a kept row (moved or deleted) drops it without taking it off the total,
    /// which never counted it; another list forgets what was kept.
    #[test]
    fn an_action_on_a_kept_row_leaves_the_total() {
        LIST.with(|l| {
            let mut l = l.borrow_mut();
            *l = ListState::default();
            l.emails = three();
            l.total = 2;
            l.kept.insert("b".into());
            l.extra.insert("b".into());
        });
        remove_local(&["b".to_string()]);
        LIST.with(|l| {
            let l = l.borrow();
            assert_eq!(l.emails.len(), 2);
            assert_eq!(l.total, 2);
            assert!(l.kept.is_empty() && l.extra.is_empty());
        });
        keep_listed("a");
        start_list(json!({"inMailbox": "mb2"}));
        LIST.with(|l| { assert!(l.borrow().kept.is_empty()); *l.borrow_mut() = ListState::default(); });
    }

    /// "Delete conversation" in the reader (Bulwark 1.22.1 `conversationInList(...).length > 1`) acts
    /// on the conversation's list row: for the row's own message and for another message of it, only
    /// while the list shows conversations and the row holds more than one message.
    #[test]
    fn the_reader_finds_the_conversation_row_of_its_message() {
        let msg = |id: &str| json!({"id": id, "threadId": "t1"});
        let mut conversation = msg("a");
        crate::thread_rows::attach(&mut conversation, vec![msg("b"), msg("c")], "a");
        let mut single = json!({"id": "s", "threadId": "t2"});
        crate::thread_rows::attach(&mut single, vec![], "s");
        let set = |collapse: bool| LIST.with(|l| {
            let mut l = l.borrow_mut();
            *l = ListState::default();
            l.collapse = collapse;
            l.emails = vec![conversation.clone(), single.clone(), json!({"id": "plain"})];
        });
        set(true);
        assert_eq!(conversation_row_of("a").as_deref(), Some("a"));
        assert_eq!(conversation_row_of("c").as_deref(), Some("a"), "a message of the conversation, not its row's own");
        assert_eq!(conversation_row_of("s"), None, "one message is no conversation to delete");
        assert_eq!(conversation_row_of("plain"), None);
        assert_eq!(conversation_row_of("elsewhere"), None, "not in the list");
        // threading off (disableThreading): Bulwark offers nothing
        set(false);
        assert_eq!(conversation_row_of("a"), None);
        LIST.with(|l| *l.borrow_mut() = ListState::default());
    }

    /// Sign-out forgets the list's own state and bumps the generation, so a load-more, a sync or a
    /// reload started before it is dropped when it lands (as `clear_list` does).
    #[test]
    fn failed_initial_mailbox_load_preserves_the_old_view_until_commit() {
        use crate::shared_mail::{self, Account};
        install_mailboxes("account", "A", vec![json!({"id":"same","name":"A only","role":"inbox"})]);
        set_view_login("login-a");
        set_conv_messages(vec![json!({"id":"same-email","subject":"A only"})]);
        shared_mail::install("A".into(), "login-a".into(), vec![Account {
            email: None,
            id:"group".into(), name:"A group".into(), error:None, boxes:vec![json!({"id":"shared","name":"A shared"})],
        }]);
        let b = Client::fake("https://mx.example.test/B", "account", &[], |_| {
            Ok(vec![json!(["error",{"type":"serverFail","description":"fixture offline"},"0"])])
        });
        assert!(fetch_initial_mailboxes(&b).is_err());
        assert_eq!(view_login(), "login-a");
        assert_eq!(mailboxes()[0]["name"], "A only");
        assert_eq!(conv_message("same-email").unwrap()["subject"], "A only");
        assert!(!shared_mail::rows().is_empty());
        forget_account_view();
        shared_mail::clear();
        assert!(mailboxes().is_empty());
        assert!(shared_mail::rows().is_empty());
        assert!(conv_message("same-email").is_none());
    }

    #[test]
    fn sign_out_forgets_the_list_state() {
        let gen = LIST.with(|l| {
            let mut l = l.borrow_mut();
            l.emails = three();
            l.total = 99;
            l.checked.insert("a".into());
            l.checked.insert("b".into());
            l.filter = json!({"inMailbox": "mb1"});
            l.loading = true;
            l.generation
        });
        forget_list();
        LIST.with(|l| {
            let l = l.borrow();
            assert!(l.emails.is_empty(), "the messages are left");
            assert_eq!(l.total, 0);
            assert!(l.checked.is_empty());
            assert!(l.filter.is_null());
            assert!(!l.loading);
            assert!(l.sync.is_none());
            assert_eq!(l.generation, gen + 1, "the generation did not move");
        });
    }

    #[test]
    fn junk_metadata_follows_the_message_outside_the_junk_view() {
        install_mailboxes("account", "scope", vec![json!({"id":"spam", "role":"junk"})]);
        let mut m = msg("a", "Alice", "2024-06-15T12:00:00Z");
        m["mailboxIds"] = json!({"inbox": true, "spam": true});
        assert!(avatar_sender(&m, false).junk);
        m["mailboxIds"]["spam"] = json!(false);
        assert!(!avatar_sender(&m, false).junk);
        assert!(avatar_sender(&m, true).junk);
        m["keywords"]["$junk"] = json!(true);
        assert!(avatar_sender(&m, false).junk);
    }

    #[test]
    fn same_row_sees_every_field() {
        let st = list_state(three());
        let p = prefs();
        let base = build_rows(&st, &p).remove(1);
        // two empty pictures (the row has none) are the same picture; a rebuild clones the rest
        assert!(same_row(&base, &base.clone()));
        // rebuilt tag/file lists are compared by content
        let mut rebuilt = base.clone();
        rebuilt.tags = base.tags.iter().copied().collect();
        rebuilt.files = base.files.to_vec();
        assert!(same_row(&base, &rebuilt));

        let styled = || "**hit**".to_string();
        let mut variants: Vec<(&str, Mail)> = vec![];
        macro_rules! vary { ($name:literal, $field:ident, $value:expr) => {{
            let mut m = base.clone();
            m.$field = $value;
            variants.push(($name, m));
        }}; }
        vary!("id", id, "other".into());
        vary!("sender", sender, "Zed".into());
        vary!("initials", initials, "ZZ".into());
        vary!("color", color, Color::from_argb_u8(255, 1, 2, 3));
        vary!("subject", subject, "Elsewhere".into());
        vary!("preview", preview, "Elsewhere".into());
        vary!("time", time, "99:99".into());
        vary!("unread", unread, !base.unread);
        vary!("attach", attach, !base.attach);
        vary!("header", header, "Today".into());
        vary!("threads", threads, base.threads + 1);
        vary!("flagged", flagged, !base.flagged);
        vary!("answered", answered, !base.answered);
        vary!("checked", checked, !base.checked);
        vary!("draft", draft, !base.draft);
        vary!("account", account, "acct".into());
        vary!("account-color", account_color, Color::from_argb_u8(255, 9, 9, 9));
        vary!("code", code, "123456".into());
        vary!("row-tint", row_tint, Color::from_argb_u8(16, 1, 2, 3));
        vary!("hl", hl, !base.hl);
        vary!("hl-subject", hl_subject, styled());
        vary!("hl-preview", hl_preview, styled());
        vary!("tags", tags, vec![Color::from_argb_u8(255, 1, 1, 1)]);
        vary!("tag-names", tag_names, vec!["Work".to_string()]);
        vary!("files", files, vec!["x.pdf".to_string()]);
        vary!("avatar-sender", avatar_sender, crate::avatars::Sender { junk: true, ..Default::default() });
        for (name, changed) in variants {
            assert!(!same_row(&base, &changed), "same_row misses {name}");
            assert!(!same_row(&changed, &base), "same_row is asymmetric on {name}");
        }
    }

    /// A keyboard walk (`move_sel` in main.rs) reads ids and `unread` off the rows: both must be
    /// those of a full rebuild after an in-place mark.
    #[test]
    fn keyboard_walk_sees_the_same_rows() {
        let mut st = list_state(three());
        let p = prefs();
        let mut model = build_rows(&st, &p);
        st.emails[0]["keywords"]["$seen"] = json!(true);
        st.emails[2]["keywords"]["$seen"] = json!(true);
        refresh_marked_of(&mut model, &st, &["a".to_string(), "c".to_string()], &p);
        let walk = |m: &[Mail], unread_only: bool| -> Vec<String> {
            m.iter().filter(|r| !unread_only || r.unread).map(|r| r.id.to_string()).collect()
        };
        let rebuilt = build_rows(&st, &p);
        assert_eq!(walk(&model, false), walk(&rebuilt, false));
        assert_eq!(walk(&model, true), walk(&rebuilt, true));
        assert_eq!(walk(&model, true), vec!["b".to_string()]);
    }

    /// Thread counts, stars and tags are row data too: an in-place rebuild of a marked row keeps
    /// them (and takes an updated count).
    #[test]
    fn threads_and_flags_match_a_full_rebuild() {
        let mut st = list_state(vec![
            rich("a", "Alice", "2024-06-17T12:00:00Z", false, true, Some("red")),
            rich("b", "Bob", "2024-06-16T12:00:00Z", true, false, None),
        ]);
        st.threads.insert("thread-a".into(), 3);
        st.threads.insert("thread-b".into(), 2);
        let p = prefs();
        let mut model = build_rows(&st, &p);
        assert_eq!(model[0].threads, 3);
        assert!(model[0].flagged);
        assert_eq!(model[0].tags.len(), 1);
        st.threads.insert("thread-a".into(), 4);
        refresh_marked_of(&mut model, &st, &["a".to_string()], &p);
        assert_eq!(model[0].threads, 4);
        assert_rows(&model, &build_rows(&st, &p));
    }

    /// Every incremental path over one list state, compared field by field with a full rebuild
    /// after each step: checkbox on/off, select all/none, read + star + tag, and a load-more page
    /// (one message in the last date group, one in the next month).
    fn check_paths(label: &str, st0: ListState, p: &crate::settings::Settings) {
        let mut st = st0;
        let mut model = build_rows(&st, p);
        let expect = |st: &ListState| build_rows(st, p);
        assert_rows_named(&model, &expect(&st), label);
        let set = |st: &mut ListState, i: usize, k: &str, on: bool| {
            if on { st.emails[i]["keywords"][k] = json!(true); }
            else if let Some(o) = st.emails[i]["keywords"].as_object_mut() { o.remove(k); }
        };

        let id = st.emails[1]["id"].as_str().unwrap().to_string();
        toggle_checked_of(&mut model, &mut st, &id);
        assert_rows_named(&model, &expect(&st), &format!("{label}: check"));
        toggle_checked_of(&mut model, &mut st, &id);
        assert_rows_named(&model, &expect(&st), &format!("{label}: uncheck"));
        select_all_of(&mut model, &mut st);
        assert_rows_named(&model, &expect(&st), &format!("{label}: select-all"));
        select_all_of(&mut model, &mut st);
        assert_rows_named(&model, &expect(&st), &format!("{label}: select-none"));

        let first = st.emails[0]["id"].as_str().unwrap().to_string();
        for (k, on) in [("$seen", true), ("$flagged", true), ("$label:red", true)] { set(&mut st, 0, k, on); }
        refresh_marked_of(&mut model, &st, &[first.clone()], p);
        assert_rows_named(&model, &expect(&st), &format!("{label}: mark"));
        for (k, on) in [("$seen", false), ("$flagged", false), ("$label:red", false)] { set(&mut st, 0, k, on); }
        refresh_marked_of(&mut model, &st, &[first], p);
        assert_rows_named(&model, &expect(&st), &format!("{label}: unmark"));

        let start = st.emails.len();
        st.emails.push(rich("x", "Xena", "2024-06-20T08:00:00Z", true, false, None));
        st.emails.push(rich("y", "Yuri", "2024-08-01T09:00:00Z", false, true, Some("blue")));
        assert!(append_rows_of(&mut model, &st, start, p), "{label}: load-more refused");
        assert_rows_named(&model, &expect(&st), &format!("{label}: load-more"));

        // a sync delta (one new, one gone, one read elsewhere) applied to what is loaded gives
        // the rows a full reload of the new list gives
        let z = rich("z", "Zoe", "2024-09-01T10:00:00Z", false, false, None);
        let mut after = st.emails.clone();
        after.insert(0, z.clone());
        after.retain(|m| m["id"] != "b");
        let mut emails = HashMap::from([("z".to_string(), z)]);
        if let Some(m) = after.iter_mut().find(|m| m["id"] == "c") {
            m["keywords"]["$seen"] = json!(true);
            let mut fresh = m.clone();
            if let Some(o) = fresh.as_object_mut() { o.remove("__account"); }
            emails.insert("c".into(), fresh);
        }
        let d = crate::jmap::ListDelta { removed: vec!["b".into()], added: vec![("z".into(), 0)], emails, ..Default::default() };
        crate::jmap::apply_list_delta(&mut st.emails, &mut st.total, &mut st.threads, &d);
        assert_eq!(st.emails, after, "{label}: sync");
        let full = ListState {
            filter: st.filter.clone(), emails: after, threads: st.threads.clone(), total: st.total, checked: st.checked.clone(),
            section: st.section, unread_first: st.unread_first, ..Default::default()
        };
        let rows = build_rows(&full, p);
        model = build_rows(&st, p);
        assert_rows_named(&model, &rows, &format!("{label}: sync"));
    }

    #[test]
    fn every_incremental_path_matches_a_full_rebuild() {
        check_paths("plain", list_state(three()), &prefs());

        // every list setting that changes a row
        let fancy = settings(&[
            ("groupListByDate", json!(false)),
            ("showPreview", json!(false)),
            ("dateFormat", json!("full")),
            ("timeFormat", json!("12h")),
            ("density", json!("compact")),           // Bulwark: no attachment chips here
            ("tintListRowsByTag", json!(true)),
            ("showVerificationCodes", json!(false)),
            ("hideInlineImageAttachments", json!(false)),
        ]);
        let attached = list_state(vec![
            rich("a", "Alice", "2024-06-17T12:00:00Z", false, true, Some("red")),
            rich("b", "Bob", "2024-06-16T12:00:00Z", true, false, None),
            msg("c", "Carol", "2024-06-15T12:00:00Z"),
        ]);
        check_paths("settings", attached, &fancy);

        // unread first: the two section headers
        let mut unread = list_state(vec![
            rich("u1", "Uma", "2024-06-17T12:00:00Z", false, false, Some("red")),
            rich("u2", "Ugo", "2024-06-17T11:00:00Z", false, false, None),
            rich("r1", "Rita", "2024-06-16T12:00:00Z", true, true, None),
            rich("r2", "Rolf", "2024-06-15T12:00:00Z", true, false, None),
        ]);
        unread.unread_first = Some(2);
        unread.section = 2;
        check_paths("unread-first", unread, &prefs());

        // the unified list: each row's account colour, and the per-account row tint
        let unified = list_state(vec![
            { let mut m = rich("acct1|a", "Alice", "2024-06-17T12:00:00Z", false, false, None); m["__account"] = json!("acct1"); m },
            { let mut m = rich("acct2|b", "Bob", "2024-06-16T12:00:00Z", true, false, None); m["__account"] = json!("acct2"); m },
        ]);
        let mut unified = unified;
        unified.filter = json!({"unified": true});
        check_paths("unified-tint", unified, &settings(&[("tintListRowsByAccount", json!("tint"))]));
    }

    /// The Spam key and button: Not spam in Junk, in a folder or in a search over every folder
    /// (there each message's own mailbox decides, not the folder that stayed open).
    #[test]
    fn spam_is_not_spam_only_for_a_message_in_junk() {
        BOXES.with(|b| b.borrow_mut().list = vec![json!({"id": "in", "role": "inbox"}), json!({"id": "jk", "role": "junk"})]);
        let mut inbox_msg = rich("m-in", "Ann", "2026-12-03T10:00:00Z", true, false, None);
        inbox_msg["mailboxIds"] = json!({"in": true});
        let mut junk_msg = rich("m-jk", "Bob", "2026-12-03T10:01:00Z", true, false, None);
        junk_msg["mailboxIds"] = json!({"jk": true});
        LIST.with(|l| *l.borrow_mut() = list_state(vec![inbox_msg, junk_msg]));
        let key = |folder: &str, id: &str, searching: bool| spam_action("spam", &acting_role(action_folder(folder, searching), &[id.to_string()])).to_string();
        assert_eq!(key("jk", "m-jk", false), "notspam", "in Junk");
        assert_eq!(key("in", "m-in", false), "spam", "in the Inbox");
        assert_eq!(key("jk", "m-in", true), "spam", "a search from Junk, an Inbox result");
        assert_eq!(key("in", "m-jk", true), "notspam", "a search from the Inbox, a Junk result");
        assert_eq!(spam_action("delete", "junk"), "delete", "only the Spam key changes");
        BOXES.with(|b| *b.borrow_mut() = BoxState::default());
        LIST.with(|l| *l.borrow_mut() = ListState::default());
    }

    #[test]
    fn card_delete_promotes_a_sibling_without_shrinking_the_unread_section() {
        let mut first = rich("top", "Alice", "2026-12-03T10:02:00Z", false, false, None);
        first["threadId"] = json!("same");
        let mut sibling = rich("sibling", "Bob", "2026-12-03T10:01:00Z", false, false, None);
        sibling["threadId"] = json!("same");
        first["__unreadSection"] = json!(true);
        first["__threadPartial"] = json!(true);
        first["__conversationFilter"] = json!({"inMailbox": "inbox"});
        first["__viewMailbox"] = json!("inbox");
        crate::thread_rows::attach(&mut first, vec![sibling], "alice@example.test");
        let mut state = list_state(vec![first, rich("read", "Carol", "2026-12-03T10:00:00Z", true, false, None)]);
        state.total = 2;
        state.section = 1;
        state.checked.insert("top".into());
        LIST.with(|l| *l.borrow_mut() = state);
        let snapshot = listed_rows(&["top".into()]);
        assert!(has_email("top"));
        remove_local(&["top".into()]);
        LIST.with(|l| {
            let state = l.borrow();
            assert_eq!((state.section, state.total), (1, 2));
            assert_eq!(state.emails[0]["id"], "sibling");
            assert_eq!(state.emails[0]["__unreadSection"], true);
            assert_eq!(state.emails[0]["__threadPartial"], true);
            assert_eq!(state.emails[0]["__threadMe"], "alice@example.test");
            assert_eq!(state.emails[0]["__conversationFilter"], json!({"inMailbox": "inbox"}));
            assert_eq!(state.emails[0]["__viewMailbox"], "inbox");
            assert!(state.checked.contains("sibling"));
        });
        assert!(!has_email("top"));
        assert!(has_email("sibling"));
        assert!(restore_rows(list_generation(), &snapshot));
        assert!(has_email("top") && has_email("sibling"));
        assert_eq!(partial_conversations(&["top".into()])[0]["__conversationFilter"], json!({"inMailbox": "inbox"}));
        assert_eq!(partial_conversations(&["top".into()])[0]["__threadPartial"], true);
        remove_local(&["top".into()]);
        remove_local(&["sibling".into()]);
        LIST.with(|l| assert_eq!((l.borrow().section, l.borrow().total), (0, 1)));
    }

    #[test]
    fn navigation_uses_the_pin_order_the_list_displays() {
        let first = json!({"id": "newest"});
        let pinned = json!({"id": "pinned", "keywords": {"$pinned": true}});
        let mut state = list_state(vec![first, pinned, json!({"id": "oldest"})]);
        state.collapse = true;
        LIST.with(|l| *l.borrow_mut() = state);
        assert_eq!(next_after("pinned", &[]).as_deref(), Some("newest"));
    }

    #[test]
    fn kept_conversations_retain_members_when_delta_only_has_raw_messages() {
        let mut first = json!({"id": "top", "threadId": "t", "keywords": {}});
        let sibling = json!({"id": "sibling", "threadId": "t", "keywords": {}});
        crate::thread_rows::attach(&mut first, vec![sibling], "");
        let mut state = list_state(vec![first]);
        state.kept.insert("top".into());
        let delta = crate::jmap::ListDelta {
            removed: vec!["top".into()],
            emails: HashMap::from([
                ("top".into(), json!({"id": "top", "threadId": "t", "keywords": {"$seen": true}})),
                ("sibling".into(), json!({"id": "sibling", "threadId": "t", "keywords": {"$seen": true}})),
            ]),
            ..Default::default()
        };
        apply_delta_keeping(&mut state, &delta);
        assert!(state.extra.contains("top"));
        assert_eq!(crate::thread_rows::members(&state.emails[0]).count(), 2);
        assert!(!crate::thread_rows::unread(&state.emails[0]));
    }

    #[test]
    fn marking_the_last_unread_unified_card_clears_the_conversation_badge() {
        let mut first = rich("alice|top", "Alice", "2026-12-03T10:01:00Z", true, false, None);
        let sibling = rich("alice|sibling", "Bob", "2026-12-03T10:00:00Z", false, false, None);
        crate::thread_rows::attach(&mut first, vec![sibling], "");
        let state = list_state(vec![first]);
        let mut rows = build_rows(&state, &prefs());
        assert!(rows.iter().find(|row| row.id == "alice|top").unwrap().unread);
        LIST.with(|l| *l.borrow_mut() = state);
        mark_read_local(&mut rows, "alice|sibling");
        assert!(!rows.iter().find(|row| row.id == "alice|top").unwrap().unread);
    }

    /// Settings > Message list > Show tags in the list, and General > Date format region.
    #[test]
    fn the_tag_chips_and_the_date_region_follow_their_settings() {
        let tagged = || { let mut m = msg("a", "Alice", "2024-06-15T12:00:00Z"); m["keywords"]["$label:red"] = json!(true); m };
        let rows = |p: &crate::settings::Settings| { let st = list_state(vec![tagged()]); build_rows(&st, p) };
        let on = rows(&settings(&[("tintListRowsByTag", json!(true))]));
        assert_eq!(on[0].tag_names.len(), 1);
        let off = rows(&settings(&[("showTagChips", json!(false)), ("tintListRowsByTag", json!(true))]));
        assert!(off[0].tags.is_empty() && off[0].tag_names.is_empty(), "no chips");
        assert_eq!(off[0].row_tint, on[0].row_tint, "the tint still follows the tag");
        // the same day in each region (the date is old, so the list shows the day, not a weekday)
        let at = |loc: &str| rows(&settings(&[("dateLocale", json!(loc))]))[0].time.clone();
        assert_eq!(at("auto"), "15 Jun");
        assert_eq!(at("en-GB"), "15 Jun");
        assert_eq!(at("en-US"), "Jun 15");
        assert_eq!(at("iso"), "06-15");
        let full = |loc: &str| rows(&settings(&[("dateFormat", json!("full")), ("dateLocale", json!(loc))]))[0].time.clone();
        assert!(full("auto").starts_with("15/06/2024"));
        assert!(full("en-US").starts_with("06/15/2024"));
        assert!(full("iso").starts_with("2024-06-15"));
    }

    /// A few rows' fields pinned to hand-written values (not to another code path): the cleaned
    /// preview, the search highlight, the one-time code, the tag tint and the date group header.
    /// A change in `mail_row` has to be a deliberate change here too.
    #[test]
    fn rows_carry_the_expected_field_values() {
        let p = settings(&[("tintListRowsByTag", json!(true))]);
        let mut tagged = msg("a", "Alice", "2024-06-15T12:00:00Z");
        tagged["preview"] = json!("Preview\u{200b}   a\u{00ad} with\tspace");
        tagged["keywords"]["$label:red"] = json!(true);
        let mut hit = msg("b", "Bob", "2024-06-16T12:00:00Z");
        hit["keywords"]["$seen"] = json!(true);
        let mut fresh = msg("c", "Carol", &Local::now().to_rfc3339());
        fresh["subject"] = json!("Your verification code is 177945");
        fresh["keywords"]["$seen"] = json!(true);
        let st = list_state(vec![tagged, hit, fresh]);
        // the server's snippet for "b": the search term marked in the subject and in the preview
        crate::search_ui::clear_snippets();
        crate::search_ui::seed_snippet("b",
            vec![("Subject ".into(), false), ("b".into(), true)],
            vec![("Preview ".into(), true), ("b".into(), false)]);
        let rows = build_rows(&st, &p);
        crate::search_ui::clear_snippets();

        let no_colour = Color::from_argb_u8(255, 0, 0, 0);
        // row 0: the preview has its invisible characters dropped, the tag tints the row, and the
        // date group header names the month (the message is from another year)
        let a = &rows[0];
        assert_eq!(a.id.as_str(), "a");
        assert_eq!(a.sender.as_str(), "Alice");
        assert_eq!(a.initials.as_str(), "AL");
        assert_eq!(a.subject.as_str(), "Subject a");
        assert_eq!(a.preview.as_str(), "Preview a with space");
        assert_eq!(a.header.as_str(), "June 2024");
        assert_eq!(a.time.as_str(), "15 Jun");
        assert!(a.unread);
        assert!(!a.flagged && !a.answered && !a.draft && !a.checked && !a.attach);
        assert!(!a.hl);
        assert_eq!(a.hl_subject, "");
        assert_eq!(a.hl_preview, "");
        assert_eq!(a.code.as_str(), "");
        assert_eq!(a.threads, 1);
        assert_eq!(a.files.iter().count(), 0);
        assert_eq!(a.account.as_str(), "");
        assert_eq!(a.account_color, no_colour);
        assert_eq!(a.tags.iter().copied().collect::<Vec<_>>(), vec![Color::from_argb_u8(255, 0xef, 0x44, 0x44)]);
        assert_eq!(a.tag_names, vec!["Red".to_string()], "the chip carries the tag's label");
        // the row tint is the tag's own red at 12% opacity (Bulwark tintListRowsByTag)
        assert_eq!(a.row_tint, Color::from_argb_u8(31, 0xef, 0x44, 0x44));
        assert!(!a.avatar_sender.junk && a.avatar_sender.brand.is_none());

        // row 1: the same date group (no header of its own), a search hit with both parts marked
        let b = &rows[1];
        assert_eq!(b.header.as_str(), "");
        assert_eq!(b.preview.as_str(), "Preview b");
        assert!(!b.unread);
        assert!(b.hl);
        assert_eq!(b.hl_subject, "Subject <font color=\"#c8234a\">**b**</font>");
        assert_eq!(b.hl_preview, "<font color=\"#c8234a\">**Preview**</font> b");

        // row 2: todays mail, with its one-time code
        let c = &rows[2];
        assert_eq!(c.header.as_str(), "Today");
        assert_eq!(c.subject.as_str(), "Your verification code is 177945");
        assert_eq!(c.code.as_str(), "177945");
        assert!(!c.unread);
        assert!(!c.time.is_empty());
    }

    // ---- a cached first page and its refresh (`list_refreshed`, `note_cached_shown`) ----

    fn test_client() -> Client { Client::fake("https://mail.example.test", "a", &[], |_| Ok(vec![])) }

    #[test]
    fn paging_collapsed_all_inboxes_keeps_rows_for_a_login_rejected_during_discovery() {
        let row = |source, id| json!({"__src":source,"id":id,"__threadMembers":[]});
        LIST.with(|l| {
            let mut l = l.borrow_mut();
            *l = list_state(vec![row("a", "first"), row("b", "other")]);
            l.filter = json!({"unified":true});
            l.collapse = true;
            l.total = 5;
        });
        let load = start_more().unwrap();
        let page = crate::jmap::ListPage { emails: vec![row("a", "first"), row("a", "second")], total: 2, ..Default::default() };
        let (sources, failures) = crate::unified::discover_sources(vec!["a".into(), "b".into()],
            |login| (login == "a").then(|| Arc::new(test_client())), |login| format!("Account {login}"));
        assert_eq!(sources.len(), 1);
        let (landed, error) = more_loaded(&load, Ok((page, failures)));
        assert_eq!(landed, MoreLanded::Rebuild);
        assert_eq!(error.as_deref(), Some("Account b: Could not connect to this account."));
        assert!(has_email("other"));
        assert!(has_email("second"));
        assert_eq!(start_more().unwrap().unified.unwrap()["b"], 1);
    }

    #[test]
    fn emptied_list_waits_for_removal_write_then_pages_from_zero_and_supports_undo() {
        let c = test_client();
        let row = |id: &str| msg(id, "Alice", "2024-06-16T12:00:00Z");
        let load = start_list(json!({"inMailbox": "mb1"}));
        let first = crate::jmap::ListPage {
            emails: vec![row("m1"), row("m2")], total: 4,
            query_state: Some("q1".into()), email_state: Some("e1".into()), thread_state: Some("t1".into()),
            can_calculate_changes: true, ..Default::default()
        };
        list_loaded(&c, load.generation, Ok((first, 0))).expect("first page").expect("ok");
        let ids = vec!["m1".to_string(), "m2".to_string()];
        let undo_rows = listed_rows(&ids);
        let revert = revert_for(&ids, "delete");
        remove_local(&ids);
        assert!(list_ids().is_empty() && has_more());
        // removal write still in flight: paging waits so it cannot fetch the removed rows
        assert!(start_more().is_none());
        settle(&revert, true);
        // delta sync still in flight: paging waits for the updated query state
        let SyncStart::Delta(job) = start_sync(&c) else { panic!("expected delta") };
        assert!(start_more().is_none());
        let delta = crate::jmap::ListDelta {
            removed: ids.clone(), total: Some(2),
            query_state: "q2".into(), email_state: "e2".into(), thread_state: "t2".into(), ..Default::default()
        };
        assert_eq!(sync_landed(&c, job, Ok(Some(delta))), (false, false));
        // now paging starts cleanly at position 0 with no anchor and loads m3, m4
        let m = start_more().expect("next page after sync");
        assert_eq!((m.pos(), m.anchor.as_deref()), (0, None));
        let next = crate::jmap::ListPage {
            emails: vec![row("m3"), row("m4")], total: 2, query_state: Some("q2".into()), ..Default::default()
        };
        let (landed, err) = more_loaded(&m, Ok((next, HashMap::new())));
        assert_eq!((landed, err), (MoreLanded::Rebuild, None));
        assert_eq!(list_ids(), ["m3", "m4"]);
        assert!(!has_more());
        // undo puts m1, m2 back at 0..2 ahead of m3, m4 with no duplicates
        assert!(restore_rows(load.generation, &undo_rows));
        assert_eq!(list_ids(), ["m1", "m2", "m3", "m4"]);
        assert_eq!(list_counts(), (4, 4));
        // a list with rows left pages at once, as before, also while a removal is on its way
        LIST.with(|l| l.borrow_mut().total = 9);
        let revert = revert_for(&["m1".to_string()], "archive");
        remove_local(&["m1".to_string()]);
        assert!(start_more().is_some());
        settle(&revert, true);
        // a reload of the list before this one never holds up a later list
        LIST.with(|l| l.borrow_mut().loading = false);
        let job = start_reload().expect("reload");
        let next = start_list(json!({"inMailbox": "mb2"}));
        reload_landed(&c, &job, Err("gone".into()));
        let page = crate::jmap::ListPage { emails: vec![row("n1")], total: 2, ..Default::default() };
        list_loaded(&c, next.generation, Ok((page, 0))).expect("landed").expect("ok");
        remove_local(&["n1".to_string()]);
        assert!(list_ids().is_empty() && start_more().is_some());
        forget_list();
    }

    #[test]
    fn a_list_menu_follows_the_conversation_when_push_changes_its_representative() {
        let row = |id| json!({"id":id,"threadId":"same"});
        let mut original = row("original");
        crate::thread_rows::attach(&mut original, vec![row("older")], "");
        LIST.with(|l| *l.borrow_mut() = list_state(vec![original]));
        let ids = ["original".to_string()];
        let threads = menu_threads(&ids);

        let mut current = row("newest");
        crate::thread_rows::attach(&mut current, vec![row("original"), row("older")], "");
        LIST.with(|l| *l.borrow_mut() = list_state(vec![current]));
        assert_eq!(action_ids(&menu_row_ids(&ids, &threads)), ["newest", "original", "older"]);
        LIST.with(|l| *l.borrow_mut() = list_state(vec![row("unrelated")]));
        assert!(menu_row_ids(&ids, &threads).is_empty());
    }

    #[test]
    fn local_mail_actions_update_and_evict_the_cached_body_and_thread() {
        let id = "review-message";
        let thread = "review-thread";
        let message = json!({"id": id, "threadId": thread, "keywords": {}});
        let c = Client::fake("https://mail.example.test", "cache-review", &[], move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|call| match call[0].as_str() {
                Some("Email/get") => json!(["Email/get", {"list":[message]}, call[2]]),
                Some("Thread/get") => json!(["Thread/get", {"list":[{"id":thread,"emailIds":[id]}]}, call[2]]),
                _ => panic!("unexpected request: {call}"),
            }).collect())
        });
        let scope = c.account_scope();
        BOXES.with(|b| b.borrow_mut().scope = scope.clone());
        let (_, rows) = crate::msgload::fetch(&c, id, None, true, false).unwrap();
        assert_eq!(rows.unwrap()[0]["id"], id);
        let ids = [id.to_string()];
        patch_local(&ids, |m| {
            m["keywords"]["$flagged"] = json!(true);
            m["keywords"]["$label:red"] = json!(true);
        });
        crate::bodycache::with(|b| {
            let body = b.get(&scope, id).unwrap();
            let rows = b.thread(&scope, thread).unwrap();
            assert_eq!(body["keywords"], json!({"$flagged":true, "$label:red":true}));
            assert_eq!(rows[0]["keywords"], body["keywords"]);
        });
        remove_local(&ids);
        crate::bodycache::with(|b| {
            assert!(b.get(&scope, id).is_none());
            assert!(b.thread(&scope, thread).is_none());
        });
    }

    fn lpage(ids: &[&str]) -> crate::jmap::ListPage {
        crate::jmap::ListPage { emails: ids.iter().map(|i| msg(i, "Alice", "2024-06-15T12:00:00Z")).collect(), total: 10, ..Default::default() }
    }

    /// A list started and its cached page shown, as `land_first_page` does.
    fn cached_list(ids: &[&str]) -> u64 {
        LIST.with(|l| *l.borrow_mut() = ListState::default());
        let g = start_list(json!({"inMailbox": "mb1"})).generation;
        list_landed_local(g, lpage(ids)).expect("landed");
        note_cached_shown(g);
        g
    }

    fn shown_ids() -> Vec<String> { list_ids() }

    #[test]
    fn hover_rights_include_older_members_of_the_cached_row() {
        use crate::{shared_mail, unified};
        let login = "hover-acl@example.test";
        let account = "hover-team";
        let newest = unified::row_id(login, Some(account), "newest");
        let older = unified::row_id(login, Some(account), "older");
        let c = crate::jmap::Client::fake("https://hover-acl.example.test", "personal", &[], |_| panic!("rights should be cached"));
        c.set_live_session(json!({"accounts": {account: {"isReadOnly": false, "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}}}}));
        shared_mail::install("personal".into(), login.into(), vec![shared_mail::Account {
            email: None,
            id: account.into(), name: "Team".into(), error: None,
            boxes: vec![
                json!({"id": "in", "myRights": {"mayRemoveItems": true}}),
                json!({"id": "locked", "myRights": {"mayRemoveItems": false}}),
                json!({"id": "trash", "role": "trash", "myRights": {"mayAddItems": true}}),
            ],
        }]);
        cached_list(&[&newest, "another"]);
        LIST.with(|l| {
            let mut l = l.borrow_mut();
            l.emails[0]["mailboxIds"] = json!({"in": true});
            l.emails[0]["__threadMembers"] = json!([{"id": older, "mailboxIds": {"in": true, "locked": true}}]);
        });
        let ids = row_action_ids(&newest);
        assert_eq!(ids, [newest.clone(), older]);
        assert!(shared_mail::check_selection(&c, &[newest], email, "delete", false, false, None).is_ok());
        assert!(shared_mail::check_selection(&c, &ids, email, "delete", false, false, None).is_err());
        assert_eq!(row_action_ids("another"), ["another"]);
        unified::forget_boxes(&unified::source_key(login, Some(account)));
        shared_mail::clear();
    }

    #[test]
    fn undo_of_a_replacing_move_only_restores_original_memberships() {
        let original = json!({"inbox": true, "old/~": true, "unrelated": false});
        assert_eq!(Value::Object(restore_mailbox_memberships(&original, "trash")),
            json!({"mailboxIds/trash": null, "mailboxIds/inbox": true, "mailboxIds/old~1~0": true}));
        assert_eq!(Value::Object(restore_mailbox_memberships(&json!({"junk": true, "inbox": true}), "junk")),
            json!({"mailboxIds/junk": true, "mailboxIds/inbox": true}), "keep a pre-existing destination membership");
    }

    #[test]
    fn undo_keeps_an_unlisted_member_out_of_the_wrong_folder() {
        let gen = cached_list(&["a"]);
        LIST.with(|l| {
            let mut list = l.borrow_mut();
            list.emails[0]["threadId"] = json!("thread");
            list.emails[0]["__threadMembers"] = json!([]);
        });
        let mut row = json!({"id": "b", "threadId": "thread", "mailboxIds": {"archive": true}});
        assert!(!restore_rows(gen, &[(usize::MAX, row.clone())]));
        assert!(email("b").is_none());
        row["mailboxIds"]["mb1"] = json!(true);
        assert!(restore_rows(gen, &[(usize::MAX, row)]));
        assert!(email("b").is_some());
    }

    #[test]
    fn rows_an_undo_put_back_survive_a_late_delta() {
        let gen = cached_list(&["a", "c"]);
        let b = json!({"id": "b", "threadId": "b", "mailboxIds": {"in": true}, "keywords": {}});
        assert!(restore_rows(gen, &[(1, b)]));
        assert_eq!(shown_ids(), ["a", "b", "c"]);
        // a sync begun before the undo's write says b left the folder: it stays (kept)
        LIST.with(|l| {
            let st = &mut *l.borrow_mut();
            let d = crate::jmap::ListDelta { removed: vec!["b".into()], ..Default::default() };
            apply_delta_keeping(st, &d);
        });
        assert_eq!(shown_ids(), ["a", "b", "c"]);
    }

    #[test]
    fn an_undone_row_is_released_by_a_sync_begun_after_the_undo_write() {
        let gen = cached_list(&["a", "c"]);
        let b = json!({"id": "b", "threadId": "b", "mailboxIds": {"in": true}, "keywords": {}});
        assert!(restore_rows(gen, &[(1, b)]));
        let removed = crate::jmap::ListDelta { removed: vec!["b".into()], ..Default::default() };
        // a sync begun before the undo's write answered: b stays (it may still be elsewhere there)
        let early = LIST.with(|l| { let mut l = l.borrow_mut(); l.syncs += 1; l.syncs });
        release_kept_after(&["b".to_string()]);
        LIST.with(|l| { let st = &mut *l.borrow_mut(); apply_delta_keeping(st, &removed); release_due(st, early); });
        assert_eq!(shown_ids(), ["a", "b", "c"]);
        // another device then deletes it: a sync begun after the undo's write removes it for good
        let late = LIST.with(|l| { let mut l = l.borrow_mut(); l.syncs += 1; l.syncs });
        LIST.with(|l| { let st = &mut *l.borrow_mut(); apply_delta_keeping(st, &removed); release_due(st, late); });
        assert_eq!(shown_ids(), ["a", "c"]);
        // and no later delta or reload brings it back
        LIST.with(|l| { let st = &mut *l.borrow_mut(); let before = st.emails.clone(); restore_kept(st, before, &[]); });
        assert_eq!(shown_ids(), ["a", "c"]);
    }

    #[test]
    fn a_row_kept_on_a_tab_stays_kept_after_its_undo() {
        // the Unread tab: b was opened (read since) and is listed only because it is kept
        let gen = cached_list(&["a", "b", "c"]);
        keep_listed("b");
        let ids = vec!["b".to_string(), "c".to_string()];
        let kept_before = kept_among(&ids);
        assert_eq!(kept_before, ["b"]);
        let rows = listed_rows(&ids);
        remove_local(&ids);
        assert!(restore_rows(gen, &rows));
        undo_written(&ids, &kept_before);
        // the next sync's query no longer has b (read) nor c (gone elsewhere): b stays, c goes
        let late = LIST.with(|l| { let mut l = l.borrow_mut(); l.syncs += 1; l.syncs });
        LIST.with(|l| {
            let st = &mut *l.borrow_mut();
            apply_delta_keeping(st, &crate::jmap::ListDelta { removed: vec!["b".into(), "c".into()], ..Default::default() });
            release_due(st, late);
        });
        assert_eq!(shown_ids(), ["a", "b"]);
        // and through a later reload too
        LIST.with(|l| {
            let st = &mut *l.borrow_mut();
            let fresh = vec![json!({"id": "a", "threadId": "a"})];
            let before = std::mem::replace(&mut st.emails, fresh.clone());
            restore_kept(st, before, &fresh);
        });
        assert_eq!(shown_ids(), ["a", "b"]);
    }

    #[test]
    fn a_failed_undo_leaves_no_ghost_row() {
        let gen = cached_list(&["a", "c"]);
        let b = json!({"id": "b", "threadId": "b", "mailboxIds": {"in": true}, "keywords": {}});
        assert!(restore_rows(gen, &[(1, b)]));
        // the server refused the restore: unkept, then the reload without b replaces the rows
        unkeep(&["b".to_string()]);
        LIST.with(|l| {
            let st = &mut *l.borrow_mut();
            let fresh = vec![json!({"id": "a", "threadId": "a"}), json!({"id": "c", "threadId": "c"})];
            let before = std::mem::replace(&mut st.emails, fresh.clone());
            restore_kept(st, before, &fresh);
        });
        assert_eq!(shown_ids(), ["a", "c"]);
        // a row already only kept (a delta took it out) leaves at once
        let gen = cached_list(&["a", "c"]);
        assert!(restore_rows(gen, &[(1, json!({"id": "b", "threadId": "b"}))]));
        LIST.with(|l| { let st = &mut *l.borrow_mut(); apply_delta_keeping(st, &crate::jmap::ListDelta { removed: vec!["b".into()], ..Default::default() }); });
        assert_eq!(shown_ids(), ["a", "b", "c"]);
        unkeep(&["b".to_string()]);
        assert_eq!(shown_ids(), ["a", "c"]);
    }

    #[test]
    fn a_refresh_replaces_the_cached_page() {
        let c = test_client();
        let g = cached_list(&["a", "b", "c"]);
        assert!(list_refreshed(&c, g, Ok((lpage(&["n", "a", "b", "c"]), 0))));
        assert_eq!(shown_ids(), ["n", "a", "b", "c"]);
    }

    #[test]
    fn a_refresh_loses_to_a_local_action() {
        let c = test_client();
        let g = cached_list(&["a", "b", "c"]);
        let _ = revert_for(&["a".to_string()], "read");
        assert!(!list_refreshed(&c, g, Ok((lpage(&["x", "y"]), 0))));
        assert_eq!(shown_ids(), ["a", "b", "c"]);
    }

    #[test]
    fn a_refresh_loses_to_a_sync_delta() {
        let c = test_client();
        let g = cached_list(&["a", "b", "c"]);
        let states = SyncStates { account: c.state_key(), query: "q1".into(), email: "e1".into(), thread: "t1".into() };
        LIST.with(|l| l.borrow_mut().sync = Some(states.clone()));
        let job = SyncJob { filter: json!({"inMailbox": "mb1"}), states, generation: g, seq: 0, removals: 0, collapse: false, loaded: vec![] };
        let delta = crate::jmap::ListDelta { query_state: "q2".into(), email_state: "e2".into(), thread_state: "t2".into(), ..Default::default() };
        sync_landed(&c, job, Ok(Some(delta)));
        assert!(!list_refreshed(&c, g, Ok((lpage(&["x", "y"]), 0))));
    }

    #[test]
    fn a_refresh_loses_to_a_reload() {
        let c = test_client();
        let g = cached_list(&["a", "b", "c"]);
        let job = ReloadJob { filter: json!({"inMailbox": "mb1"}), n: 3, generation: g, loaded: vec![], unread_first: None, collapse: false,
            request: Default::default(), seq: 0, removals: 0 };
        reload_landed(&c, &job, Ok((lpage(&["a", "b", "c", "d"]), 0)));
        assert!(!list_refreshed(&c, g, Ok((lpage(&["x", "y"]), 0))));
    }

    #[test]
    fn a_refresh_loses_to_a_load_more() {
        let c = test_client();
        let g = cached_list(&["a", "b", "c"]);
        let m = start_more().expect("a next page");
        let (landed, _) = more_loaded(&m, Ok((lpage(&["d", "e"]), HashMap::new())));
        assert_eq!(landed, if m.collapse { MoreLanded::Rebuild } else { MoreLanded::Append(3) });
        assert!(!list_refreshed(&c, g, Ok((lpage(&["x", "y"]), 0))));
        assert_eq!(shown_ids().len(), 5);
    }

    #[test]
    fn a_delta_started_before_a_card_delete_cannot_restore_that_card() {
        let client = test_client();
        let generation = cached_list(&["top"]);
        let states = SyncStates { account: client.state_key(), query: "q".into(), email: "e".into(), thread: "t".into() };
        LIST.with(|l| {
            let mut state = l.borrow_mut();
            state.sync = Some(states.clone());
            crate::thread_rows::attach(&mut state.emails[0], vec![json!({"id": "sibling"})], "");
        });
        let SyncStart::Delta(job) = start_sync(&client) else { panic!("expected a delta"); };
        remove_local(&["sibling".into()]);
        let delta = crate::jmap::ListDelta {
            emails: HashMap::from([("top".into(), job.loaded[0].clone())]),
            query_state: "new-query".into(),
            ..Default::default()
        };
        assert_eq!(sync_landed(&client, job, Ok(Some(delta))), (false, false));
        assert_eq!(list_generation(), generation);
        assert!(email("sibling").is_none());
        LIST.with(|l| assert_eq!(l.borrow().sync.as_ref(), Some(&states)));
    }

    #[test]
    fn a_refresh_of_another_list_or_an_error_changes_nothing() {
        let c = test_client();
        let g = cached_list(&["a", "b", "c"]);
        assert!(!list_refreshed(&c, g + 1, Ok((lpage(&["x"]), 0))));
        assert!(!list_refreshed(&c, g, Err("down".into())));
        assert_eq!(shown_ids(), ["a", "b", "c"]);
    }

    #[test]
    fn the_snapshot_is_the_first_page_with_its_states() {
        let g = cached_list(&["a", "b", "c"]);
        let _ = g;
        LIST.with(|l| l.borrow_mut().sync = Some(SyncStates { account: "k".into(), query: "q".into(), email: "e".into(), thread: "t".into() }));
        let (filter, _, page, section) = first_page_snapshot().expect("a snapshot");
        assert_eq!(filter, json!({"inMailbox": "mb1"}));
        assert_eq!((page.emails.len(), section), (3, 0));
        assert_eq!(page.query_state.as_deref(), Some("q"));
        assert!(page.can_calculate_changes);
        // more rows than a page keep only the page (or the unread section when it is larger)
        LIST.with(|l| { let mut l = l.borrow_mut(); let n = page_size() + 5; l.emails = (0..n).map(|i| msg(&format!("m{i}"), "Bob", "2024-06-15T12:00:00Z")).collect(); });
        assert_eq!(first_page_snapshot().expect("a snapshot").2.emails.len(), page_size());
        LIST.with(|l| l.borrow_mut().section = page_size() + 3);
        assert_eq!(first_page_snapshot().expect("a snapshot").2.emails.len(), page_size() + 3);
    }

    #[test]
    fn the_snapshot_is_none_for_what_is_not_cached() {
        let g = cached_list(&["a", "b", "c"]);
        mark_uncacheable(g);
        assert!(first_page_snapshot().is_none());
        // a text filter (a search) and the unified inbox
        for f in [json!({"inMailbox": "mb1", "text": "invoice"}), json!({"unified": true})] {
            cached_list(&["a"]);
            LIST.with(|l| l.borrow_mut().filter = f);
            assert!(first_page_snapshot().is_none());
        }
        // still loading, and no rows
        LIST.with(|l| *l.borrow_mut() = ListState::default());
        start_list(json!({"inMailbox": "mb1"}));
        assert!(first_page_snapshot().is_none());
        cached_list(&[]);
        assert!(first_page_snapshot().is_none());
    }
}

/// "Also group similar emails" over the list (`crate::similar` has the rules on their own).
#[cfg(test)]
mod similar_tests {
    use super::*;

    const PAY: &str = "no.reply@pay.example.net";

    /// A single-message row as a collapsed list holds it: its own conversation of one.
    fn m(id: &str, from: &str, subject: &str, minute: u32, seen: bool, tag: Option<&str>) -> Value {
        let mut keywords = json!({"$seen": seen});
        if let Some(t) = tag { keywords[format!("$label:{t}")] = json!(true); }
        let mut row = json!({
            "id": id, "threadId": format!("t-{id}"), "from": [{"email": from}], "subject": subject,
            "preview": format!("Preview of {id}"), "receivedAt": format!("2024-06-15T12:{minute:02}:00Z"),
            "mailboxIds": {"inbox": true}, "keywords": keywords, "hasAttachment": false,
        });
        crate::thread_rows::attach(&mut row, Vec::new(), "me@example.test");
        row
    }

    fn pay(id: &str, minute: u32, seen: bool) -> Value { m(id, PAY, "Payment edited", minute, seen, Some("pink")) }

    fn other(id: &str, minute: u32) -> Value { m(id, "delia@example.org", "Invoice 20481", minute, true, None) }

    fn state(filter: Value, emails: Vec<Value>) -> ListState {
        ListState { filter, collapse: true, emails, total: 100, ..Default::default() }
    }

    fn inbox(emails: Vec<Value>) -> ListState { state(json!({"inMailbox": "inbox"}), emails) }

    fn on() -> crate::settings::Settings { crate::settings::Settings::with_prefs(serde_json::Map::new()) }

    fn shape(rows: &[Mail]) -> Vec<(String, usize)> {
        rows.iter().map(|r| (r.id.clone(), r.similar_count().unwrap_or(1))).collect()
    }

    #[test]
    fn the_switch_is_on_by_default_and_is_a_message_list_display_row() {
        assert!(crate::settings::default_bool(crate::similar::KEY), "the owner chose on for everyone");
        assert!(on().flag(crate::similar::KEY));
        assert!(crate::settings_sync::is_synced(crate::similar::KEY), "settings sync carries it with the other list switches");
    }

    #[test]
    fn a_run_folds_into_one_row_that_sums_up_its_members() {
        let mut flagged = pay("p2", 4, true);
        flagged["keywords"]["$flagged"] = json!(true);
        flagged["keywords"]["$label:blue"] = json!(true);
        let st = inbox(vec![pay("p1", 5, false), flagged, pay("p3", 3, true), other("o", 2), pay("p4", 1, true)]);
        let rows = build_rows(&st, &on());
        assert_eq!(shape(&rows), [("p1".into(), 3), ("o".into(), 1), ("p4".into(), 1)]);
        let g = &rows[0];
        assert_eq!(g.similar, ["p2", "p3"]);
        assert_eq!(g.sender, "no.reply", "no display name: the part before the @");
        assert_eq!(g.subject, "Payment edited");
        assert_eq!(g.preview, "Preview of p1", "the newest member's");
        assert_eq!(g.time, build_rows(&inbox(vec![pay("p1", 5, false)]), &on())[0].time, "the newest time");
        assert!(g.unread && g.flagged, "unread and starred when any member is");
        assert_eq!(g.tag_names, ["Pink", "Blue"], "every member's tag, once, newest first");
        assert!(rows[2].similar.is_empty());
        assert_eq!(rows[2].sender, "no.reply", "a row of its own names the sender the same way");
    }

    #[test]
    fn a_new_matching_mail_on_top_joins_and_the_row_keeps_its_place_and_selection() {
        let before = build_rows(&inbox(vec![pay("p1", 5, true), pay("p2", 4, true), other("o", 2)]), &on());
        let after = build_rows(&inbox(vec![pay("new", 9, false), pay("p1", 5, true), pay("p2", 4, true), other("o", 2)]), &on());
        assert_eq!(shape(&after), [("new".into(), 3), ("o".into(), 1)]);
        assert!(after[0].unread, "the dot comes on with the new mail");
        // the list's selection stays on the group (found again by its messages, `ui::list`)
        let mut list = crate::ui::list::MessageList::new(78.0, 28.0);
        list.replace(before);
        list.select_id("p1");
        list.rebuild(after);
        assert_eq!(list.single().map(|r| r.id.as_str()), Some("new"));
        // and a single row that a matching mail joins becomes the group, still selected
        list.replace(build_rows(&inbox(vec![pay("p2", 4, true), other("o", 2)]), &on()));
        list.select_id("p2");
        list.rebuild(build_rows(&inbox(vec![pay("p1", 5, true), pay("p2", 4, true), other("o", 2)]), &on()));
        assert_eq!(list.single().map(|r| (r.id.as_str(), r.similar_count())), Some(("p1", Some(2))));
    }

    #[test]
    fn the_selection_stays_on_the_message_the_row_opened_when_a_group_splits_shrinks_or_grows_older() {
        let off = crate::settings::Settings::with_prefs(json!({crate::similar::KEY: false}).as_object().unwrap().clone());
        let run = || vec![pay("m6", 9, true), pay("m7", 8, true), pay("m8", 7, true), other("o", 6)];
        let mut list = crate::ui::list::MessageList::new(78.0, 28.0);
        let selected = |list: &crate::ui::list::MessageList| list.single().map(|r| (r.id.clone(), r.similar_count()));
        // grouping switched off: three rows; the selection stays on m6, the message the reader shows
        list.replace(build_rows(&inbox(run()), &on()));
        list.select_id("m6");
        list.rebuild(build_rows(&inbox(run()), &off));
        assert_eq!(selected(&list), Some(("m6".into(), None)));
        // the oldest member leaves: the group (now two) stays selected
        list.replace(build_rows(&inbox(run()), &on()));
        list.select_id("m6");
        list.rebuild(build_rows(&inbox(vec![pay("m6", 9, true), pay("m7", 8, true), other("o", 6)]), &on()));
        assert_eq!(selected(&list), Some(("m6".into(), Some(2))));
        // a group that joins and splits again: the selection stays with the message the reader
        // shows (m7's group), not with the row's first message (m6, pinned away again)
        let mut pin6 = run();
        pin6[0]["keywords"]["$pinned"] = json!(true);
        list.replace(build_rows(&inbox(pin6.clone()), &on()));
        list.select_id("m7");
        list.open = Some("m7".into());
        list.rebuild(build_rows(&inbox(run()), &on()));
        assert_eq!(selected(&list), Some(("m6".into(), Some(3))), "m6 joined on top");
        list.rebuild(build_rows(&inbox(pin6), &on()));
        assert_eq!(selected(&list), Some(("m7".into(), Some(2))), "pinned away again: the reader's group");
        list.open = None;
        // the next page extends the group at its older edge: still selected
        list.replace(build_rows(&inbox(vec![pay("m6", 9, true), pay("m7", 8, true)]), &on()));
        list.select_id("m6");
        list.rebuild(build_rows(&inbox(run()), &on()));
        assert_eq!(selected(&list), Some(("m6".into(), Some(3))));
    }

    #[test]
    fn an_unrelated_mail_or_a_conversation_between_members_splits_the_group() {
        let rows = build_rows(&inbox(vec![pay("p1", 5, true), other("o", 4), pay("p2", 3, true), pay("p3", 2, true)]), &on());
        assert_eq!(shape(&rows), [("p1".into(), 1), ("o".into(), 1), ("p2".into(), 2)]);
        // the email between them gone: the halves join (nothing is stored)
        let rows = build_rows(&inbox(vec![pay("p1", 5, true), pay("p2", 3, true), pay("p3", 2, true)]), &on());
        assert_eq!(shape(&rows), [("p1".into(), 3)]);
        // a conversation with replies (the server's thread has three) stays its own row
        let mut st = inbox(vec![pay("p1", 5, true), pay("c", 4, true), pay("p2", 3, true), pay("p3", 2, true)]);
        st.threads.insert("t-c".into(), 3);
        let rows = build_rows(&st, &on());
        assert_eq!(shape(&rows), [("p1".into(), 1), ("c".into(), 1), ("p2".into(), 2)]);
        assert_eq!(rows[1].threads, 3, "the conversation keeps its own count");
    }

    #[test]
    fn nothing_folds_with_the_switch_off_conversations_off_in_search_drafts_or_sent() {
        let run = || vec![pay("p1", 5, true), pay("p2", 4, true), pay("p3", 3, true)];
        let off = crate::settings::Settings::with_prefs(json!({crate::similar::KEY: false}).as_object().unwrap().clone());
        assert_eq!(build_rows(&inbox(run()), &off).len(), 3, "the switch off");
        assert_eq!(build_rows(&inbox(run()), &on()).len(), 1);
        let mut st = inbox(run());
        st.collapse = false;
        assert_eq!(build_rows(&st, &on()).len(), 3, "Group messages by conversation off");
        let mut st = inbox(run());
        st.search = true;
        assert_eq!(build_rows(&st, &on()).len(), 3, "search results");
        install_mailboxes("acc", "acc", vec![json!({"id": "sent", "role": "sent", "name": "Sent"}),
            json!({"id": "drafts", "role": "drafts", "name": "Drafts"}), json!({"id": "inbox", "role": "inbox", "name": "Inbox"})]);
        for folder in ["sent", "drafts"] {
            let st = state(json!({"inMailbox": folder}), run());
            assert_eq!(build_rows(&st, &on()).len(), 3, "{folder}");
        }
        assert!(similar_scope(&inbox(run()), true).date_sorted, "the list is ordered by date");
        install_mailboxes("", "", Vec::new());
    }

    #[test]
    fn in_mixed_views_members_share_the_folder_and_groups_never_cross_accounts() {
        let at = |login: &str, n: &str, minute: u32, folder: &str| {
            let mut v = pay(&crate::unified::row_id(login, None, n), minute, true);
            v["mailboxIds"] = json!({folder: true});
            v
        };
        // All inboxes: Personal and Work both got "Payment edited" from the same address
        let st = state(json!({"unified": true}), vec![at("personal", "1", 9, "in-p"), at("personal", "2", 8, "in-p"),
            at("work", "1", 7, "in-w"), at("work", "2", 6, "in-w")]);
        let rows = build_rows(&st, &on());
        assert_eq!(rows.iter().map(|r| r.similar_count()).collect::<Vec<_>>(), [Some(2), Some(2)]);
        // All mail: the same account, two folders
        let st = state(json!({"unified": true, "allMail": true}), vec![at("me", "1", 9, "inbox"), at("me", "2", 8, "archive"), at("me", "3", 7, "archive")]);
        let rows = build_rows(&st, &on());
        assert_eq!(rows.iter().map(|r| r.similar_count().unwrap_or(1)).collect::<Vec<_>>(), [1, 2]);
        // a mixed view leaves out what the user sent
        install_mailboxes("acc", "acc", vec![json!({"id": "sent", "role": "sent", "name": "Sent"})]);
        let own = |id: &str, minute: u32| { let mut v = pay(id, minute, true); v["mailboxIds"] = json!({"sent": true}); v };
        let st = state(json!({"hasKeyword": "$label:pink"}), vec![own("s1", 9), own("s2", 8)]);
        assert_eq!(build_rows(&st, &on()).len(), 2);
        install_mailboxes("", "", Vec::new());
    }

    #[test]
    fn pinned_rows_and_the_unread_section_keep_to_themselves() {
        let mut pinned = pay("p1", 5, true);
        pinned["keywords"]["$pinned"] = json!(true);
        let rows = build_rows(&inbox(vec![pinned, pay("p2", 4, true), pay("p3", 3, true)]), &on());
        assert_eq!(shape(&rows), [("p1".into(), 1), ("p2".into(), 2)]);
        let mut st = inbox(vec![pay("u1", 5, false), pay("u2", 4, false), pay("r1", 3, true)]);
        st.unread_first = Some(2);
        st.section = 2;
        let rows = build_rows(&st, &on());
        assert_eq!(shape(&rows), [("u1".into(), 2), ("r1".into(), 1)]);
        assert_eq!((rows[0].header.as_str(), rows[1].header.as_str()), ("Unread", "Everything else"));
    }

    #[test]
    fn actions_on_the_group_row_take_every_member_and_never_a_neighbouring_group() {
        let _s = crate::settings::CacheScope::new();
        // two groups from the same address, split by another sender's mail
        set_rows_for_test(true, vec![pay("p1", 9, false), pay("p2", 8, true), other("o", 7), pay("q1", 6, true), pay("q2", 5, true)]);
        // the rows on screen are what the actions go by
        list_rows();
        assert_eq!(action_ids(&["p1".into()]), ["p1", "p2"]);
        assert_eq!(action_ids(&["q1".into(), "o".into()]), ["q1", "q2", "o"]);
        assert_eq!(row_action_ids("p1"), ["p1", "p2"], "the hover buttons too");
        // a member alone (a card in the reader) is only itself
        assert_eq!(action_ids(&["p2".into()]), ["p2"]);
        // the toggles read the whole group: one unread member marks all read, one star unstars
        assert_eq!(resolve_row_toggle(&["p1".into()], "read"), "read");
        assert_eq!(resolve_row_toggle(&["q1".into()], "read"), "unread");
        LIST.with(|l| l.borrow_mut().emails[4]["keywords"]["$flagged"] = json!(true));
        assert_eq!(resolve_row_toggle(&["q1".into()], "star"), "unstar");
        // Select all ticks the rows (the folded members come with their row's actions)
        select_all(&mut []);
        let mut ticked = checked_ids();
        ticked.sort();
        assert_eq!(ticked, ["o", "p1", "q1"]);
        // the next row after the open one skips the folded members
        assert_eq!(next_after("p1", &["p1".into(), "p2".into()]), Some("o".into()));
        // the reader stacks the group from any member
        let ids = |g: Option<Vec<Value>>| g.unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(ids(similar_members("p2")), ["p1", "p2"]);
        assert_eq!(ids(similar_thread("q1")), ["q1", "q2"]);
        assert!(similar_members("o").is_none());
        let members = |id: &str| crate::thread_rows::members(&row_view(id).unwrap()).map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(members("q1"), ["q1", "q2"], "the menus read every message of the row");
        assert_eq!(members("q2"), ["q2"], "a folded member alone is only itself");
        forget_list();
    }

    fn set_switch(on: bool) {
        crate::settings::with_live(|s| { s.prefs.insert(crate::similar::KEY.into(), json!(on)); s.save(); });
    }

    fn pinned(id: &str, minute: u32) -> Value { let mut v = pay(id, minute, true); v["keywords"]["$pinned"] = json!(true); v }

    #[test]
    fn an_open_menu_or_drag_notices_when_its_rows_group_changes_and_a_neighbour_does_not() {
        let _s = crate::settings::CacheScope::new();
        // m6 pinned on its own, m7 and m8 a group under it; another sender's row, then a group of two
        set_rows_for_test(true, vec![pinned("m6", 9), pay("m7", 8, true), pay("m8", 7, true), other("o", 6), pay("q1", 5, true), pay("q2", 4, true)]);
        list_rows();
        let single = freeze(&["m6".into()]);
        let group = freeze(&["m7".into()]);
        let neighbour = freeze(&["q1".into(), "o".into()]);
        assert!(frozen_holds(&single) && frozen_holds(&group) && frozen_holds(&neighbour));
        // m6 unpinned while the menus are up: it joins m7 and m8 (the list is drawn again)
        LIST.with(|l| { let mut l = l.borrow_mut(); l.emails[0]["keywords"]["$pinned"] = json!(false); });
        list_rows();
        assert_eq!(action_ids(&["m6".into()]), ["m6", "m7", "m8"], "the row now stands for three");
        assert!(!frozen_holds(&single), "a menu opened on one message must not take three");
        assert!(!frozen_holds(&group), "a menu opened on the group of two must not take one");
        assert!(frozen_holds(&neighbour), "the neighbouring group is untouched");
    }

    #[test]
    fn actions_go_by_the_grouping_on_screen_not_a_preference_pulled_since() {
        let _s = crate::settings::CacheScope::new();
        let rows = || vec![pay("p1", 9, false), pay("p2", 8, true), pay("p3", 7, true)];
        // drawn with the switch off, then a sync turns it on before any rebuild
        set_switch(false);
        set_rows_for_test(true, rows());
        assert_eq!(list_rows().len(), 3);
        set_switch(true);
        assert_eq!(action_ids(&["p1".into()]), ["p1"], "three rows on screen: the top one alone");
        assert_eq!(row_action_ids("p1"), ["p1"]);
        assert_eq!(list_rows().len(), 1);
        assert_eq!(action_ids(&["p1".into()]), ["p1", "p2", "p3"], "drawn again: the group");
        // drawn grouped, then a sync turns it off before any rebuild
        set_switch(false);
        assert_eq!(action_ids(&["p1".into()]), ["p1", "p2", "p3"], "one row on screen: all three");
        assert_eq!(list_rows().len(), 3);
        assert_eq!(action_ids(&["p1".into()]), ["p1"]);
        forget_list();
    }

    #[test]
    fn the_reader_sees_a_group_change_in_members_or_read_state() {
        let _s = crate::settings::CacheScope::new();
        set_rows_for_test(true, vec![pay("p1", 9, false), pay("p2", 8, true), pay("p3", 7, true), other("o", 6), pay("s", 5, true)]);
        list_rows();
        let thread = similar_thread("p1").unwrap();
        assert!(thread.iter().all(|m| m["__similar"] == true));
        let stacked = stacked_state("p1", &thread);
        assert_eq!(stacked, similar_state("p1"), "what the reader stacks is the group as listed");
        assert_eq!(similar_state("p2"), stacked, "from any member");
        assert_eq!(stacked_state("o", &[other("o", 6)]), None, "a server thread is no group stack");
        // a member's read state changes (U on the row, a card read): the stack is out of date
        patch_local(&["p2".into()], |m| m["keywords"]["$seen"] = json!(false));
        assert_ne!(similar_state("p1"), stacked);
        // a member leaves (archived from its card): out of date again
        LIST.with(|l| { l.borrow_mut().emails_mut().remove(2); });
        list_rows();
        assert_eq!(similar_members("p1").unwrap().len(), 2);
        // the last other member leaves: no group, the reader shows the message on its own
        LIST.with(|l| { l.borrow_mut().emails_mut().remove(1); });
        list_rows();
        assert_eq!(similar_state("p1"), None);
        // a single message that a matching one joins on top becomes a group
        assert_eq!(similar_state("s"), None);
        LIST.with(|l| { l.borrow_mut().emails_mut().insert(2, pay("s0", 6, false)); });
        list_rows();
        assert_eq!(similar_members("s").map(|v| v.len()), Some(2));
        forget_list();
    }

    #[test]
    fn reading_a_member_keeps_the_dot_while_any_other_is_unread() {
        let _s = crate::settings::CacheScope::new();
        set_rows_for_test(true, vec![pay("m6", 9, true), pay("m7", 8, true), pay("m8", 7, false), other("o", 6)]);
        let mut rows = list_rows();
        assert!(rows[0].unread, "the oldest member is unread");
        // opening the group read m8 (its card): no unread member left, the dot goes
        mark_read_local(&mut rows, "m8");
        assert!(!rows[0].unread);
        mark_unread_local(&mut rows, "m8");
        assert!(rows[0].unread, "the mark taken back: the dot is back");
        // m6 (the row's own message) read while m8 is still unread: the dot stays
        patch_local(&["m6".into()], |m| m["keywords"]["$seen"] = json!(false));
        mark_read_local(&mut rows, "m6");
        assert!(rows[0].unread, "m8 is still unread");
        forget_list();
    }

    #[test]
    fn the_menus_read_the_whole_group_as_the_action_does() {
        let _s = crate::settings::CacheScope::new();
        // only the oldest member is starred, unread and tagged Blue
        let mut old = pay("m8", 7, false);
        old["keywords"]["$flagged"] = json!(true);
        old["keywords"]["$label:blue"] = json!(true);
        set_rows_for_test(true, vec![pay("m6", 9, true), pay("m7", 8, true), old]);
        list_rows();
        let row = row_view("m6").unwrap();
        assert!(crate::thread_rows::any_keyword(&row, "$flagged"), "the menu says Unstar");
        assert!(crate::thread_rows::unread(&row), "the menu says Mark as read");
        assert!(crate::thread_rows::members(&row).any(|m| crate::tags::has(m, "blue")), "Blue is ticked");
        assert_eq!(resolve_row_toggle(&["m6".into()], "star"), "unstar", "and Star there unstars, as it says");
        assert_eq!(resolve_row_toggle(&["m6".into()], "read"), "read");
        // a group's row is separate emails, not a conversation: the questions count them
        assert!(!all_conversation_rows(&["m6".into()]));
        forget_list();
    }

    #[test]
    fn the_fold_is_worked_out_once_per_rebuild_and_actions_reuse_it() {
        let _s = crate::settings::CacheScope::new();
        let mut rows: Vec<Value> = (0..300).map(|i| pay(&format!("p{i}"), 59 - (i % 60) as u32, i % 2 == 0)).collect();
        for (i, r) in rows.iter_mut().enumerate() { if i % 3 == 0 { r["from"][0]["email"] = json!(format!("x{i}@example.org")); } }
        set_rows_for_test(true, rows);
        FOLDS.with(|n| n.set(0));
        list_rows();
        assert_eq!(FOLDS.with(|n| n.get()), 1);
        let ids: Vec<String> = (0..300).map(|i| format!("p{i}")).collect();
        action_ids(&ids);
        row_action_ids("p1");
        resolve_row_toggle(&ids, "star");
        next_after("p1", &ids[..2]);
        select_all(&mut []);
        freeze(&ids);
        similar_members("p2");
        row_view("p1");
        assert_eq!(FOLDS.with(|n| n.get()), 1, "no action works the groups out again");
        forget_list();
    }
}

/// A message of another account's Spam folder is in Junk by that account's folders, not the
/// active account's: read through its list row (the reader's `__rowId`, or the row a page is made
/// ahead for), never through the bare server id.
#[test]
fn junk_is_read_in_the_rows_own_account() {
    let row = crate::unified::row_id("junk-row-other@example.org", Some("shared-junk-acct"), "JM1");
    let key = crate::unified::source_key("junk-row-other@example.org", Some("shared-junk-acct"));
    crate::unified::remember_boxes(&key, vec![serde_json::json!({"id": "JSPAM", "role": "junk"}), serde_json::json!({"id": "JIN", "role": "inbox"})]);
    let m = serde_json::json!({"id": "JM1", "mailboxIds": {"JSPAM": true}, "keywords": {}});
    assert!(in_junk_row(&row, &m), "its own account's Spam folder");
    assert!(!in_junk_row(&row, &serde_json::json!({"id": "JM1", "mailboxIds": {"JIN": true}, "keywords": {}})));
    let mut opened = m.clone();
    opened["__rowId"] = serde_json::json!(row);
    assert!(in_junk(&opened), "the reader's copy carries its row");
    crate::unified::forget_boxes(&key);
}
