//! The command palette (Ctrl+K) and "Search everything".
//!
//! Bulwark: components/command-palette/command-palette.tsx (the commands, grouped: the current
//! app's own first, then Go to, Actions, Account), lib/command-registry.ts (commandMatches,
//! every word in the label or the keywords), lib/app-commands.ts (commands that need the mail
//! page), components/global-search/global-search-palette.tsx (one query across mail, contacts,
//! calendar and files; scope chips; recent searches; five rows per kind; Enter opens a hit).

use crate::gsearch::{self, Hit, Parsed, Scope};
use std::collections::HashMap;

// stroke icons, 24 x 24 path data in the style of design/mockups (`I`)
pub const I_MAIL: &str = "M4 4h16v16H4z M22 6l-10 7L2 6";
pub const I_CAL: &str = "M3 4h18v18H3z M16 2v4 M8 2v4 M3 10h18";
pub const I_PEOPLE: &str = "M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2 M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z";
pub const I_FOLDER: &str = "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z";
pub const I_SETTINGS: &str = "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z";
pub const I_ADMIN: &str = "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z";
pub const I_COMPOSE: &str = "M12 20h9 M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z";
pub const I_SEARCH: &str = "M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16z M21 21l-4.35-4.35";
pub const I_KEYS: &str = "M2 6h20v12H2z M6 10h.01 M10 10h.01 M14 10h.01 M18 10h.01 M7 14h10";
pub const I_SUN: &str = "M12 17a5 5 0 1 0 0-10 5 5 0 0 0 0 10z M12 1v2 M12 21v2 M4.2 4.2l1.4 1.4 M18.4 18.4l1.4 1.4 M1 12h2 M21 12h2 M4.2 19.8l1.4-1.4 M18.4 5.6l1.4-1.4";
pub const I_MOON: &str = "M21 12.8A9 9 0 1 1 11.2 3 7 7 0 0 0 21 12.8z";
pub const I_USER: &str = "M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2 M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z";
pub const I_SIGNOUT: &str = "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4 M16 17l5-5-5-5 M21 12H9";
pub const I_REPLY: &str = "M9 17l-5-5 5-5 M20 18v-2a4 4 0 0 0-4-4H4";
pub const I_REPLYALL: &str = "M7 17l-5-5 5-5 M12 17l-5-5 5-5 M22 18v-2a4 4 0 0 0-4-4H7";
pub const I_FORWARD: &str = "M15 17l5-5-5-5 M4 18v-2a4 4 0 0 1 4-4h12";
pub const I_ARCHIVE: &str = "M21 8v13H3V8 M1 3h22v5H1z M10 12h4";
pub const I_DELETE: &str = "M3 6h18 M19 6l-1 14H6L5 6 M8 6V4h8v2";
pub const I_STAR: &str = "M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01z";
pub const I_READ: &str = "M3 9l9 6 9-6 M3 9v11h18V9l-9-6z";
pub const I_SPAM: &str = "M12 9v4 M12 17h.01 M10.3 3.9 1.8 18h20.4L13.7 3.9a2 2 0 0 0-3.4 0z";
pub const I_ADD: &str = "M12 5v14 M5 12h14";
pub const I_REFRESH: &str = "M23 4v6h-6 M1 20v-6h6 M3.51 9a9 9 0 0 1 14.85-3.36L23 10 M1 14l4.64 4.36A9 9 0 0 0 20.49 15";
pub const I_UPLOAD: &str = "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4 M17 8l-5-5-5 5 M12 3v12";
pub const I_TRASH: &str = "M3 6h18 M19 6l-1 14H6L5 6 M8 6V4h8v2";
pub const I_A11Y: &str = "M12 6a2 2 0 1 0 0-4 2 2 0 0 0 0 4z M5 8l7 2 7-2 M12 10v5 M9 22l3-7 3 7";
pub const I_FILE: &str = "M14 2H6v20h12V8z M14 2v6h6";
pub const I_CLOCK: &str = "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z M12 6v6l4 2";
pub const I_TODAY: &str = "M3 4h18v18H3z M16 2v4 M8 2v4 M3 10h18 M10 15h4";

#[derive(Clone, Debug, PartialEq)]
pub struct Cmd {
    pub id: String,
    pub group: String,
    pub icon: &'static str,
    pub label: String,
    pub keywords: Vec<String>,
    pub shortcut: String,
}

fn cmd(id: &str, group: &str, icon: &'static str, label: &str, shortcut: &str) -> Cmd {
    Cmd { id: id.into(), group: group.into(), icon, label: label.into(), keywords: vec![], shortcut: shortcut.into() }
}

/// Bulwark commandMatches: every word of the needle in the label or the keywords.
pub fn command_matches(needle: &str, label: &str, keywords: &[String]) -> bool {
    let words: Vec<String> = needle.split_whitespace().map(|w| w.to_lowercase()).collect();
    if words.is_empty() { return true; }
    let hay = std::iter::once(label.to_string()).chain(keywords.iter().cloned()).collect::<Vec<_>>().join(" ").to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// What the palette offers depends on where it was opened.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    pub app: i32,
    pub settings_open: bool,
    pub settings_tab: String,
    pub settings_tabs: Vec<(String, String)>,
    pub has_mail: bool,
    pub mail_many: bool,
    /// The commands act on a whole similar-emails group: its answers go to the newest message.
    pub mail_group: bool,
    /// The open message is a conversation (Expand all, Collapse all).
    pub conversation: bool,
    pub mail_unread: bool,
    pub mail_flagged: bool,
    pub in_junk: bool,
    pub cal_view: i32,
    pub tasks_enabled: bool,
    pub in_trash: bool,
    pub calendars: bool,
    pub contacts: bool,
    pub files: bool,
    pub admin: bool,
    pub dark: bool,
    pub single_keys: bool,
    pub accounts: Vec<(String, String)>,
    pub account: String,
}

/// The palette's commands in Bulwark's order: the open app's own, Go to, Actions, Account.
pub fn commands(x: &Ctx) -> Vec<Cmd> {
    let mut v: Vec<Cmd> = vec![];
    // single-key hints only while single-key shortcuts are on
    let k = |s: &str| if x.single_keys || !crate::shortcuts::is_single_key(s) { s.to_string() } else { String::new() };
    if x.settings_open {
        for (id, label) in &x.settings_tabs {
            if *id == x.settings_tab { continue; }
            let mut c = cmd(&format!("settings:{id}"), "Settings", I_SETTINGS, &format!("Go to {label} settings"), "");
            c.keywords = vec!["settings".into()];
            if label.contains("Filters") { c.keywords.push("rules".into()); }
            if let Some(page) = crate::settings::page_def(id) { c.keywords.extend(page.earlier_names.iter().map(|n| n.to_lowercase())); }
            v.push(c);
        }
    } else {
        match x.app {
            0 if x.has_mail => {
                let g = "Mail";
                if !x.mail_many {
                    let (reply, reply_all, forward) = if x.mail_group { ("Reply to newest", "Reply all to newest", "Forward newest") }
                        else { ("Reply", "Reply all", "Forward") };
                    v.push(cmd("mail:reply", g, I_REPLY, reply, &k("r")));
                    v.push(cmd("mail:reply-all", g, I_REPLYALL, reply_all, &k("a")));
                    v.push(cmd("mail:forward", g, I_FORWARD, forward, if x.single_keys { "f" } else { "Ctrl + Shift + G" }));
                }
                v.push(cmd("mail:archive", g, I_ARCHIVE, "Archive", &k("e")));
                v.push(cmd("mail:delete", g, I_DELETE, "Delete", &k("#")));
                if x.mail_unread { v.push(cmd("mail:read", g, I_READ, "Mark as read", "Shift + I")); }
                else { v.push(cmd("mail:unread", g, I_MAIL, "Mark as unread", &k("u"))); }
                v.push(cmd("mail:star", g, I_STAR, if x.mail_flagged { "Unstar" } else { "Star" }, &k("s")));
                v.push(cmd("mail:spam", g, I_SPAM, if x.in_junk { "Not spam" } else { "Report spam" }, &k("!")));
                if x.conversation {
                    v.push(cmd("mail:expand-all", g, I_MAIL, "Expand all messages", &k(";")));
                    v.push(cmd("mail:collapse-all", g, I_MAIL, "Collapse all messages", &k(":")));
                }
            }
            1 => {
                let g = "Calendar";
                v.push(cmd("cal:new", g, I_ADD, "New event", &k("c")));
                if x.tasks_enabled { v.push(cmd("cal:task", g, I_ADD, "New task", "")); }
                v.push(cmd("cal:search", g, I_SEARCH, "Search events", ""));
                v.push(cmd("cal:today", g, I_TODAY, "Go to today", &k("t")));
                for (i, (key, label)) in [("d", "Day view"), ("w", "Week view"), ("m", "Month view")].iter().enumerate() {
                    if x.cal_view != i as i32 { v.push(cmd(&format!("cal:view{i}"), g, I_CAL, label, &k(key))); }
                }
                if x.tasks_enabled && x.cal_view != 4 { v.push(cmd("cal:tasks", g, I_CAL, "Tasks view", &k("l"))); }
                v.push(cmd("cal:refresh", g, I_REFRESH, "Refresh", "F5"));
            }
            2 => {
                let g = "Contacts";
                v.push(cmd("ct:new", g, I_ADD, "New contact", ""));
            }
            3 => {
                let g = "Files";
                if !x.in_trash {
                    v.push(cmd("fl:upload", g, I_UPLOAD, "Upload files", ""));
                    v.push(cmd("fl:upload-folder", g, I_UPLOAD, "Upload folder", ""));
                    v.push(cmd("fl:new-folder", g, I_FOLDER, "New folder", ""));
                    v.push(cmd("fl:trash", g, I_TRASH, "Trash", ""));
                } else {
                    v.push(cmd("fl:empty-trash", g, I_TRASH, "Empty trash", ""));
                }
                v.push(cmd("fl:refresh", g, I_REFRESH, "Refresh", ""));
            }
            _ => {}
        }
    }
    let nav = "Go to";
    v.push(cmd("go:mail", nav, I_MAIL, "Go to Mail", ""));
    if x.calendars { v.push(cmd("go:calendar", nav, I_CAL, "Go to Calendar", "")); }
    if x.contacts { v.push(cmd("go:contacts", nav, I_PEOPLE, "Go to Contacts", "")); }
    if x.files { v.push(cmd("go:files", nav, I_FOLDER, "Go to Files", "")); }
    v.push(cmd("go:settings", nav, I_SETTINGS, "Go to Settings", ""));
    if x.admin { v.push(cmd("go:admin", nav, I_ADMIN, "Go to Stalwart admin", "")); }
    // "c" and "/" compose and search only in Mail (another app gives the same keys its own meaning)
    let in_mail = x.app == 0 && !x.settings_open;
    let act = "Actions";
    v.push(cmd("compose", act, I_COMPOSE, "Compose", &if in_mail { k("c") } else { String::new() }));
    v.push(cmd("search", act, I_SEARCH, "Search mail", &if in_mail { k("/") } else { String::new() }));
    let mut all = cmd("search-everything", act, I_SEARCH, "Search everything", "");
    all.keywords = vec!["Contacts".into(), "Calendar".into(), "Files".into()];
    v.push(all);
    v.push(cmd("theme", act, if x.dark { I_SUN } else { I_MOON }, if x.dark { "Switch to light theme" } else { "Switch to dark theme" }, ""));
    v.push(cmd("shortcuts", act, I_KEYS, "Show keyboard shortcuts", &k("?")));
    let mut a11y = cmd("a11y", "Accessibility", I_A11Y, "Open the accessibility options", "Alt + Shift + A");
    a11y.keywords = vec!["contrast".into(), "font".into(), "motion".into(), "focus".into()];
    v.push(a11y);
    let acct = "Account";
    for (login, label) in &x.accounts {
        if *login == x.account { continue; }
        let mut c = cmd(&format!("account:{login}"), acct, I_USER, &format!("Switch to {label}"), "");
        c.keywords = vec!["Switch account".into(), label.clone()];
        v.push(c);
    }
    v.push(cmd("sign-out", acct, I_SIGNOUT, &x.accounts.iter().find(|(login, _)| *login == x.account).map_or_else(|| "Sign out".into(), |(_, label)| format!("Sign out of {label}")), ""));
    // the hints as this platform binds and prints them (Cmd and Option symbols on a Mac)
    for c in &mut v { if !c.shortcut.is_empty() { c.shortcut = crate::shortcuts::display(&c.shortcut); } }
    v
}

pub fn filter(cmds: &[Cmd], needle: &str) -> Vec<Cmd> {
    cmds.iter().filter(|c| command_matches(needle, &c.label, &c.keywords)).cloned().collect()
}

// ---------------- palette rows ----------------

/// One row of the palette list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteRow {
    pub header: String,
    pub icon: String,
    pub label: String,
    pub hint: String,
    pub sub: String,
    pub action: String,
}

fn row(header: &str, icon: &str, label: &str, hint: &str, sub: &str, action: &str) -> PaletteRow {
    PaletteRow { header: header.into(), icon: icon.into(), label: label.into(), hint: hint.into(), sub: sub.into(), action: action.into() }
}

/// What the palette lists: the rows, what each runs (command id, "hit:<n>", "recent:<query>",
/// or "" for a header-only row), the hits behind "hit:<n>", the empty-list text and the status.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub rows: Vec<PaletteRow>,
    pub actions: Vec<String>,
    pub shown: Vec<Hit>,
    pub empty: String,
    pub status: String,
}

/// The search in progress: hits by kind as they land, the kinds still loading, the errors.
#[derive(Clone, Debug, Default)]
pub struct SearchState {
    pub hits: HashMap<&'static str, Vec<Hit>>,
    pub loading: Vec<&'static str>,
    pub errors: Vec<String>,
    pub parsed: Parsed,
}

fn kind_key(s: Scope) -> &'static str { s.name() }

/// Commands mode: the matching commands, a header on the first of each group.
pub fn command_listing(cmds: &[Cmd], q: &str) -> Listing {
    let mut l = Listing::default();
    let mut last = String::new();
    for c in filter(cmds, q) {
        let header = if c.group != last { last = c.group.clone(); c.group.clone() } else { String::new() };
        l.rows.push(row(&header, c.icon, &c.label, &c.shortcut, "", &c.id));
        l.actions.push(c.id.clone());
    }
    if l.rows.is_empty() { l.empty = "No matching commands".into(); }
    l
}

/// Search mode: recent searches for an empty query, else up to ROWS_PER_KIND hits per kind in
/// the query's scope, each kind headed by its count ("…" while it loads).
pub fn search_listing(s: &SearchState, q: &str, recent: &[String]) -> Listing {
    let mut l = Listing::default();
    let trimmed = q.trim();
    if trimmed.is_empty() {
        for (i, r) in recent.iter().enumerate() {
            l.rows.push(row(if i == 0 { "Recent searches" } else { "" }, I_CLOCK, r, "", "", &format!("recent:{r}")));
            l.actions.push(format!("recent:{r}"));
        }
        if recent.is_empty() { l.empty = "Search mail, contacts, events and files. Try from:, subject:, has:attachment, after:2026-01-01.".into(); }
        return l;
    }
    let scope = s.parsed.scope;
    for kind in [Scope::Mail, Scope::Contacts, Scope::Calendar, Scope::Files] {
        if scope != Scope::All && scope != kind { continue; }
        let key = kind_key(kind);
        let hits = s.hits.get(key).cloned().unwrap_or_default();
        let loading = s.loading.contains(&key);
        if hits.is_empty() && !loading { continue; }
        let label = match kind { Scope::Mail => "Mail", Scope::Contacts => "Contacts", Scope::Calendar => "Calendar", _ => "Files" };
        let head = format!("{label}  {}{}", hits.len(), if loading { "  …" } else { "" });
        let icon = match kind { Scope::Mail => I_MAIL, Scope::Contacts => I_PEOPLE, Scope::Calendar => I_CAL, _ => I_FILE };
        if hits.is_empty() {
            l.rows.push(row(&head, "", "", "", "", ""));
            l.actions.push(String::new());
            continue;
        }
        for (i, h) in hits.iter().take(gsearch::ROWS_PER_KIND).enumerate() {
            let date = h.date.get(..10).unwrap_or("");
            let icon = if kind == Scope::Files && h.place == h.id { I_FOLDER } else { icon };
            let n = l.shown.len();
            l.rows.push(row(if i == 0 { &head } else { "" }, icon, &h.title, if kind == Scope::Mail || kind == Scope::Files { date } else { "" }, &h.subtitle, &format!("hit:{n}")));
            l.actions.push(format!("hit:{n}"));
            l.shown.push(h.clone());
        }
    }
    let busy = !s.loading.is_empty();
    if l.rows.is_empty() && !busy { l.empty = format!("No results for “{trimmed}”"); }
    l.status = if busy { "Searching…".into() } else { s.errors.join(" · ") };
    l
}

/// The kinds a query searches: those in its scope that the account has (`has` a capability)
/// and that the query asks something of.
pub fn search_kinds(p: &Parsed, has: impl Fn(&str) -> bool) -> Vec<Scope> {
    [Scope::Mail, Scope::Contacts, Scope::Calendar, Scope::Files].into_iter()
        .filter(|k| p.scope == Scope::All || p.scope == *k)
        .filter(|k| match k {
            Scope::Contacts => has("urn:ietf:params:jmap:contacts"),
            Scope::Calendar => has("urn:ietf:params:jmap:calendars"),
            Scope::Files => has("urn:ietf:params:jmap:filenode"),
            _ => true,
        })
        .filter(|k| if *k == Scope::Files { !p.terms.is_empty() } else { gsearch::has_remote_query(p, *k) })
        .collect()
}

/// One kind's ranked hits. `roles` maps a role to its mailbox id, `prefer` lists the folders
/// whose copy of a message wins, `names` maps a mailbox id to its name. Blocking.
pub fn search_kind(c: &crate::jmap::Client, kind: Scope, p: &Parsed, roles: &HashMap<String, String>, prefer: &[String],
    names: &HashMap<String, String>) -> Result<Vec<Hit>, String> {
    let res = match kind {
        Scope::Mail => gsearch::search_mail(c, p, roles, prefer, |id| names.get(id).cloned().unwrap_or_default()),
        Scope::Contacts => gsearch::search_contacts(c, p),
        Scope::Calendar => gsearch::search_events(c, p),
        _ => gsearch::file_nodes(c).map(|n| gsearch::filter_files(&n, p)),
    };
    res.map(|h| gsearch::rank(h, p))
}

/// Records one kind's result in the search state (an error as "<kind>: <error>").
pub fn landed(s: &mut SearchState, kind: Scope, res: Result<Vec<Hit>, String>) {
    let key = kind_key(kind);
    s.loading.retain(|k| *k != key);
    match res {
        Ok(h) => { s.hits.insert(key, h); }
        Err(e) => s.errors.push(format!("{key}: {e}")),
    }
}

/// The highlighted row after an arrow key: wraps around and skips header-only rows.
pub fn next_active(actions: &[String], active: i32, d: i32) -> i32 {
    let n = actions.len() as i32;
    if n == 0 { return active; }
    let mut i = active;
    for _ in 0..n {
        i = if i < 0 { if d > 0 { 0 } else { n - 1 } } else { (i + d).rem_euclid(n) };
        if !actions[i as usize].is_empty() { break; }
    }
    i
}

/// Enter: the highlighted row's action; with none highlighted, the best hit.
pub fn enter_action(actions: &[String], active: i32) -> Option<String> {
    let pick = if active >= 0 { actions.get(active as usize).cloned() } else { actions.iter().find(|a| a.starts_with("hit:")).cloned() };
    pick.filter(|a| !a.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_task_commands_follow_the_setting() {
        let mut c = Ctx { app: 1, tasks_enabled: false, ..base() };
        assert!(commands(&c).iter().all(|cmd| !matches!(cmd.id.as_str(), "cal:task" | "cal:tasks")));
        c.tasks_enabled = true;
        assert!(commands(&c).iter().any(|cmd| cmd.id == "cal:task"));
        assert!(commands(&c).iter().any(|cmd| cmd.id == "cal:tasks" && cmd.shortcut == "l"));
    }

    fn base() -> Ctx {
        Ctx { calendars: true, contacts: true, files: true, single_keys: true, dark: true, account: "me@x.org".into(),
              accounts: vec![("me@x.org".into(), "me@x.org".into()), ("other@y.org".into(), "other@y.org".into())], ..Default::default() }
    }

    #[test]
    fn matches_every_word() {
        assert!(command_matches("go cal", "Go to Calendar", &[]));
        assert!(command_matches("", "Anything", &[]));
        assert!(command_matches("files", "Search everything", &["Contacts".into(), "Files".into()]));
        assert!(!command_matches("go mail x", "Go to Mail", &[]));
    }

    #[test]
    fn app_commands_come_first() {
        let mut x = base();
        x.app = 1;
        x.cal_view = 1;
        let v = commands(&x);
        assert_eq!(v[0].group, "Calendar");
        assert_eq!(v[0].label, "New event");
        // the current view is not offered
        assert!(!v.iter().any(|c| c.label == "Week view"));
        assert!(v.iter().any(|c| c.label == "Day view" && c.shortcut == "d"));
        // compose has no "c" hint outside Mail (Calendar's n / c means new event)
        assert_eq!(v.iter().find(|c| c.id == "compose").unwrap().shortcut, "");
    }

    #[test]
    fn mail_commands_need_an_open_message() {
        let mut x = base();
        assert!(!commands(&x).iter().any(|c| c.group == "Mail"));
        x.has_mail = true;
        x.mail_unread = true;
        let v = commands(&x);
        assert!(v.iter().any(|c| c.id == "mail:read"));
        assert!(!v.iter().any(|c| c.id == "mail:unread"));
        assert_eq!(v.iter().find(|c| c.id == "compose").unwrap().shortcut, "c");
        x.single_keys = false;
        assert_eq!(commands(&x).iter().find(|c| c.id == "mail:reply").unwrap().shortcut, "");
    }

    #[test]
    fn a_multi_selection_can_archive_but_cannot_reply_or_forward() {
        let x = Ctx { has_mail: true, mail_many: true, ..base() };
        let commands = commands(&x);
        assert!(commands.iter().any(|c| c.id == "mail:archive"));
        for id in ["mail:reply", "mail:reply-all", "mail:forward"] {
            assert!(!commands.iter().any(|c| c.id == id));
        }
    }

    #[test]
    fn accounts_and_capabilities() {
        let mut x = base();
        let v = commands(&x);
        assert!(v.iter().any(|c| c.label == "Switch to other@y.org"));
        assert!(!v.iter().any(|c| c.label == "Switch to me@x.org"));
        assert_eq!(v.last().unwrap().label, "Sign out of me@x.org");
        x.files = false;
        assert!(!commands(&x).iter().any(|c| c.id == "go:files"));
        assert_eq!(filter(&commands(&x), "theme")[0].label, "Switch to light theme");
    }

    #[test]
    fn settings_pages() {
        let mut x = base();
        x.settings_open = true;
        x.settings_tab = "general".into();
        x.settings_tabs = vec![("general".into(), "General".into()), ("appearance".into(), "Appearance".into())];
        let v = commands(&x);
        assert_eq!(v[0].label, "Go to Appearance settings");
        assert!(!v.iter().any(|c| c.label == "Go to General settings"));
    }
}
