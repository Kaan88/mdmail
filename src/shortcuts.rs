//! Keyboard shortcuts in every app and the `?` help sheet.
//!
//! Bulwark: lib/keyboard-shortcuts/{mail,calendar,contacts,files}.ts (what the help lists),
//! hooks/use-keyboard-shortcuts.ts (mail keys, the `g` sequences), lib/calendar-shortcuts.ts,
//! components/contacts/contact-list.tsx and components/files/file-browser.tsx (their list keys),
//! components/command-palette/command-palette.tsx (`?` and Ctrl+K in every app),
//! components/keyboard-shortcuts-modal.tsx (the help sheet).
//!
//! `resolve` turns a key press into an [`Action`] without touching the UI (unit tested); the UI
//! runs the action. Keys this does not claim (`Action::Pass`) fall through to the UI's own handling.
//! It is the one place the rules for every key live: single-key shortcuts off (Settings >
//! Accessibility) means no unmodified printable key acts, a text field with the keyboard keeps
//! everything but the app-level chords (Ctrl+K, Ctrl+N, Ctrl+Shift+M, Ctrl+1..4), and on macOS
//! the keys the system keeps move (`Ctx::mac`). The help sheet is printed from the same table,
//! with the platform's names (`display`).

use std::time::Duration;

// Key texts of the non-printing keys (private-use code points, as the window reports them)
pub const UP: &str = "\u{F700}";
pub const DOWN: &str = "\u{F701}";
pub const LEFT: &str = "\u{F702}";
pub const RIGHT: &str = "\u{F703}";
pub const HOME: &str = "\u{F729}";
pub const END: &str = "\u{F72B}";
pub const ESC: &str = "\u{1b}";
pub const DEL: &str = "\u{7f}";
pub const BACKSPACE: &str = "\u{8}";
pub const F2: &str = "\u{F705}";
pub const F5: &str = "\u{F708}";
pub const F9: &str = "\u{F70C}";
pub const F10: &str = "\u{F70D}";
pub const PGUP: &str = "\u{F72C}";
pub const PGDN: &str = "\u{F72D}";

fn is_enter(t: &str) -> bool { t == "\n" || t == "\r" }

/// How long a pending `g` waits for its second key (Bulwark GO_TO_SEQUENCE_MS).
pub const GO_TO_SEQUENCE: Duration = Duration::from_millis(1500);

/// Where the key was pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place { Mail, Calendar, Contacts, Files, Settings, Admin, Composer, Folders }

/// What the UI looks like right now, as far as the keys care.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ctx {
    /// A message is open (mdmail's selection).
    pub has_mail: bool,
    /// The calendar's event editor is open.
    pub editor_open: bool,
    /// Settings > Calendar > Tasks.
    pub tasks_enabled: bool,
    /// A contact is selected.
    pub has_contact: bool,
    /// A file row is highlighted.
    pub has_file: bool,
    /// Settings > Accessibility > Single-key shortcuts.
    pub single_keys: bool,
    /// A `g` was pressed less than GO_TO_SEQUENCE ago.
    pub g_pending: bool,
    /// A text field has the keyboard (the search box): only the app-level chords act.
    pub typing: bool,
    /// macOS bindings: Ctrl is Command (`mdshared_ui::keys`), so Cmd+Q stays Quit and Option
    /// types (Mark as read is Cmd+Shift+U, the accessibility options Option+Cmd+A).
    pub mac: bool,
}

/// Settings > Accessibility > Single-key shortcuts.
pub fn single_keys_on() -> bool { crate::settings::bool_pref("singleKeyShortcuts", true) }

/// The key text `resolve` takes for a toolkit key, if it is one the table knows.
pub fn key_text(name: &mdshared_ui::keys::KeyName, shift: bool) -> Option<String> {
    use mdshared_ui::keys::KeyName as K;
    Some(match name {
        // a letter with Shift is its capital (Shift+R is reply all, Shift+I mark as unread)
        K::Char(c) if shift && c.is_ascii_lowercase() => c.to_ascii_uppercase().to_string(),
        K::Char(c) => c.to_string(),
        K::Enter => "\n".into(),
        K::Escape => ESC.into(),
        K::Delete => DEL.into(),
        K::Backspace => BACKSPACE.into(),
        K::Up => UP.into(), K::Down => DOWN.into(), K::Left => LEFT.into(), K::Right => RIGHT.into(),
        K::Home => HOME.into(), K::End => END.into(), K::PageUp => PGUP.into(), K::PageDown => PGDN.into(),
        K::F(2) => F2.into(), K::F(5) => F5.into(), K::F(9) => F9.into(), K::F(10) => F10.into(),
        _ => return None,
    })
}

/// `resolve` for a toolkit key press.
pub fn resolve_key(place: Place, ctx: Ctx, name: &mdshared_ui::keys::KeyName, mods: mdshared_ui::keys::Mods) -> Action {
    match key_text(name, mods.shift) {
        // the Mac's Control key is no shortcut modifier here: such a key is not the table's
        Some(t) if !mods.control => resolve(place, ctx, &t, mods.shift, mods.ctrl, mods.alt),
        _ => Action::Pass,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Not ours: let the older handler have it.
    Pass,
    Palette,
    Help,
    /// Ctrl+1..4: the app at that place of the rail (Mail, Calendar, Contacts, Files).
    GoApp(usize),
    A11y,
    Refresh,
    Compose,
    FocusSearch,
    // mail
    SearchFilters,
    GoTo(&'static str),
    ArmGo,
    Open,
    ToggleSelect,
    Extend(i32),
    Mail(&'static str),
    Undo,
    // calendar
    Cal(&'static str),
    CalView(i32),
    NewEvent,
    /// Next (1) or previous (-1) in a list.
    Move(i32),
    // the folder tree
    ExpandAll,
    /// Shift+F10 (the Menu key is made Shift+F10): the menu of the item the keyboard is on.
    ContextMenu,
}

/// A printable key that only counts as a "single-key shortcut" (WCAG 2.1.4), which Settings >
/// Accessibility can turn off. Enter, Escape, Delete, the arrows and F-keys always work.
pub fn is_single_key(t: &str) -> bool {
    let mut it = t.chars();
    matches!((it.next(), it.next()), (Some(c), None) if c.is_ascii_graphic())
}

/// Ctrl+1..4's place on the rail for key text `l` ("1" is 0).
fn go_digit(l: &str) -> Option<usize> {
    l.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (1..=4).contains(n) && l.len() == 1).map(|n| n as usize - 1)
}

/// Turn a key press into an action. `t` is the key text, already with shift applied.
pub fn resolve(place: Place, ctx: Ctx, t: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    let lower = t.to_lowercase();
    let l = lower.as_str();
    // ---- composer (Bulwark email-composer.tsx capture handler) ----
    if place == Place::Composer {
        // the app keeps going around a draft: the palette and Ctrl+1..4 work from the composer too
        // (the rich body takes Ctrl+K first, as Insert link: `composer_format_key`)
        if ctrl && !shift && !alt && l == "k" { return Palette; }
        if ctrl && !shift && !alt { if let Some(n) = go_digit(l) { return GoApp(n); } }
        // a new message beside the one being written (that one is parked, not lost)
        if ctrl && !alt && ((!shift && l == "n") || (shift && l == "m")) { return Compose; }
        return Pass;
    }
    // ---- every app: the app-level chords, which act from a text field too ----
    if ctrl && !shift && !alt && l == "k" { return Palette; }
    if ctrl && shift && !alt && l == "m" && place == Place::Mail { return Compose; }
    // Ctrl+N composes in Mail (Contacts' own Ctrl+N is a new contact, Calendar's a new event)
    if ctrl && !shift && !alt && l == "n" && place == Place::Mail { return Compose; }
    if ctrl && !shift && !alt && l == "n" && place == Place::Calendar && !ctx.editor_open { return NewEvent; }
    if ctrl && !shift && !alt { if let Some(n) = go_digit(l) { return GoApp(n); } }
    // Alt+Shift+A types Å on a Mac: Option+Command+A there
    if if ctx.mac { ctrl && alt && !shift } else { alt && shift && !ctrl } && l == "a" { return A11y; }
    // the search filters open from the search box too
    if ctrl && shift && !alt && l == "f" && place == Place::Mail { return SearchFilters; }
    // a text field has the keyboard: every other key is the field's
    if ctx.typing { return Pass; }
    // Shift+F10: the menu of the item the keyboard is on (Mail list: window.rs list_menu_key)
    if shift && !ctrl && !alt && t == F10 && matches!(place, Place::Calendar | Place::Contacts | Place::Files | Place::Folders) { return ContextMenu; }
    // F5 / F9 refresh Mail; the other pages refresh on their own F5 (their `key`)
    if !ctrl && !alt && (t == F5 || t == F9) && place == Place::Mail { return Refresh; }
    // a printable key with no Ctrl or Alt is a single-key shortcut, off with the setting
    let single = is_single_key(t) && !ctrl && !alt;
    if single && !ctx.single_keys { return Pass; }
    if single && t == "?" && !(place == Place::Calendar && ctx.editor_open) { return Help; }
    match place {
        Place::Mail => mail(ctx, t, l, shift, ctrl, alt),
        Place::Calendar => calendar(ctx, t, l, shift, ctrl, alt),
        Place::Contacts => contacts(ctx, t, l, shift, ctrl, alt),
        Place::Folders => if single && t == "*" { ExpandAll } else { Pass },
        _ => Pass,
    }
}

fn mail(ctx: Ctx, t: &str, l: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    if alt { return Pass; }
    if ctrl {
        return match (l, shift) {
            ("f", false) => FocusSearch,
            ("f", true) => SearchFilters,
            ("g", true) if ctx.has_mail => Mail("forward"),
            ("e", false) => FocusSearch,
            // Windows desktop key for Mark as read (Cmd+Q quits on a Mac: Cmd+Shift+U there)
            ("q", false) if !ctx.mac => if ctx.has_mail { Mail("read!") } else { Pass },
            ("u", true) if ctx.mac => if ctx.has_mail { Mail("read!") } else { Pass },
            ("u", false) => if ctx.has_mail { Mail("unread!") } else { Pass },
            ("r", false) => if ctx.has_mail { Mail("reply") } else { Pass },
            ("r", true) => if ctx.has_mail { Mail("reply-all") } else { Pass },
            ("z", false) => Undo,
            _ => Pass,
        };
    }
    // second half of a `g` sequence, before the single keys so s / t / a / d jump
    if ctx.g_pending {
        let target = match l { "i" => Some("inbox"), "s" => Some("starred"), "t" => Some("sent"), "d" => Some("drafts"), "a" => Some("all"), _ => None };
        if let Some(target) = target.filter(|_| !shift) { return GoTo(target); }
    }
    match t {
        _ if shift && (t == DOWN || t == "J") => Extend(1),
        _ if shift && (t == UP || t == "K") => Extend(-1),
        _ if is_enter(t) || t == "o" => Open,
        "g" => ArmGo,
        "x" => if ctx.has_mail { ToggleSelect } else { Pass },
        "c" => Compose,
        "j" => Move(1),
        "k" => Move(-1),
        "/" => FocusSearch,
        // Delete is the named key: it acts with single keys off too
        _ if t == DEL => Mail("delete"),
        "z" => Undo,
        _ => match mail_key_action(t) { Some(a) => Mail(a), None => Pass },
    }
}

/// Single-key mail actions on an open message (the palette shows these as hints).
pub fn mail_key_action(t: &str) -> Option<&'static str> {
    Some(match t {
        "r" => "reply", "R" | "a" => "reply-all", "f" => "forward", "s" => "star", "e" => "archive",
        "#" | "\u{7f}" => "delete", "u" => "unread!", "I" => "read!", "!" => "spam",
        // the mockups' shortcut sheet: l tags, v moves (menus, not mail actions)
        "l" => "tag-menu", "v" => "move-menu",
        // Bulwark's z: undo the last action (as Ctrl+Z)
        "z" => "undo",
        _ => return None,
    })
}

fn calendar(ctx: Ctx, t: &str, l: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    // the event editor's keys (Ctrl+Enter saves, Esc closes) are the editor's own
    if ctx.editor_open { return Pass; }
    if ctrl || alt { return Pass; }
    // letters either case (Shift+T is today too)
    match l {
        _ if t == LEFT => Cal("prev"),
        _ if t == RIGHT => Cal("next"),
        // the page's own keys (calendar_page.rs Page::key): j / n next, k / p previous
        "j" | "n" => Cal("next"),
        "k" | "p" => Cal("prev"),
        "t" => Cal("today"),
        "d" => CalView(0),
        "w" => CalView(1),
        "m" => CalView(2),
        "a" => CalView(3),
        "l" if ctx.tasks_enabled => CalView(4),
        "c" => NewEvent,
        _ if t == PGUP => Cal("prev"),
        _ if t == PGDN => Cal("next"),
        _ => { let _ = shift; Pass }
    }
}

/// Contacts' only key of the table ("/"); the list's named keys are the page's own
/// (`ui::contacts_page::Page::key`).
fn contacts(_ctx: Ctx, t: &str, _l: &str, _shift: bool, ctrl: bool, alt: bool) -> Action {
    if !ctrl && !alt && t == "/" { Action::FocusSearch } else { Action::Pass }
}

// ---------------- the help sheet (keyboard-shortcuts-modal.tsx) ----------------

/// One help row: keys in Bulwark's notation ("Ctrl + R / r", alternatives split by " / ").
pub struct Entry(pub &'static str, pub &'static str);
pub struct Section(pub &'static str, pub &'static [Entry]);

/// The keys mdmail handles, per app, in Bulwark's sections and words. The Windows desktop
/// key comes first, then the page key (lib/keyboard-shortcuts shortcutKeyFor, host "windows").
/// Only keys the window really acts on are listed (`tests::every_help_key_is_a_real_binding`
/// holds the single keys and chords to `resolve`); rows mdmail has no feature for (agenda,
/// task list, proofreading) are left out.
pub const MAIL_HELP: &[Section] = &[
    Section("Navigation", &[
        Entry("j / \u{2193}", "Next email"),
        Entry("k / \u{2191}", "Previous email"),
        Entry("Enter / o", "Open email"),
        Entry("Esc", "Close / Deselect"),
        Entry("n", "Next unread email"),
        Entry("g \u{2192} i", "Go to Inbox"),
        Entry("g \u{2192} s", "Go to Starred"),
        Entry("g \u{2192} t", "Go to Sent"),
        Entry("g \u{2192} d", "Go to Drafts"),
        Entry("g \u{2192} a", "Go to Archive"),
        Entry("Alt + \u{2190}", "Back to the list"),
        Entry("F6 / Shift + F6", "Next or previous pane"),
        Entry("Tab / Shift + Tab", "Next or previous control"),
        Entry("Shift + F10", "Open the context menu"),
    ]),
    // the folder tree's own keys (`window.rs` tree_key)
    Section("Folders", &[
        Entry("F2", "Rename the folder"),
        Entry("*", "Expand all folders"),
    ]),
    // the reader's own keys while it shows a conversation (`window/thread_web.rs`)
    Section("Conversation", &[
        Entry("n", "Next message"),
        Entry("p", "Previous message"),
        Entry("Enter / o", "Expand or collapse"),
        Entry(";", "Expand all"),
        Entry(":", "Collapse all"),
    ]),
    Section("Email Actions", &[
        Entry("Ctrl + R / r", "Reply"),
        Entry("Ctrl + Shift + R / Shift + R", "Reply all"),
        Entry("Ctrl + Shift + G / f", "Forward"),
        Entry("s", "Star / Unstar"),
        Entry("e", "Archive"),
        Entry("Del / #", "Delete"),
        Entry("Ctrl + U / u", "Mark as unread"),
        Entry("Ctrl + Q / Shift + I", "Mark as read"),
        Entry("!", "Report spam / Not spam"),
        Entry("v", "Move to"),
        Entry("l", "Tag"),
        Entry("Ctrl + Z / z", "Undo"),
    ]),
    Section("Global", &[
        Entry("Ctrl + N / Ctrl + Shift + M / c", "Compose new email"),
        Entry("Ctrl + F / Ctrl + E / /", "Focus search"),
        Entry("Ctrl + Shift + F", "Search filters"),
        Entry("F9 / F5", "Refresh emails"),
        Entry("Ctrl + 1 / Ctrl + 2 / Ctrl + 3 / Ctrl + 4", "Go to Mail, Calendar, Contacts or Files"),
        Entry("Ctrl + A", "Select all"),
        Entry("x / Space", "Select (check) email (Space opens it with the reading pane off)"),
        Entry("Shift + \u{2193} / Shift + \u{2191}", "Extend selection down / up"),
    ]),
    Section("Composer", &[
        Entry("Ctrl + Enter", "Send email"),
        Entry("Ctrl + Shift + Enter", "Schedule send"),
        Entry("Ctrl + S", "Save draft"),
        Entry("Ctrl + K", "Insert link"),
        Entry("Ctrl + Shift + C", "Show Cc"),
        Entry("Ctrl + Shift + B", "Show Bcc"),
        Entry("Ctrl + F", "Find in the message"),
        Entry("Esc", "Close the composer"),
    ]),
];

/// The keys `ui::calendar_page::Page::key` handles (`calendar` below resolves the same single keys).
pub const CALENDAR_HELP: &[Section] = &[
    Section("Navigation", &[
        Entry("t", "Go to today"),
        Entry("j / n / \u{2192} / PageDown", "Next period"),
        Entry("k / p / \u{2190} / PageUp", "Previous period"),
        Entry("d / w / m / a", "Day, week, month or agenda view"),
        Entry("l", "Tasks view"),
        Entry("Esc", "Deselect"),
    ]),
    Section("Events", &[
        Entry("Ctrl + N / c", "New event"),
        Entry("Enter", "Edit the selected event"),
        Entry("Del", "Delete the selected event"),
        Entry("F5", "Refresh"),
    ]),
];

pub const CONTACTS_HELP: &[Section] = &[
    Section("List", &[
        Entry("\u{2193} / \u{2191}", "Next or previous contact"),
        Entry("Home / End", "First or last"),
        Entry("Enter", "Edit the contact"),
        Entry("Esc", "Clear the search"),
    ]),
    Section("Actions", &[
        Entry("Ctrl + N", "New contact"),
        Entry("Del", "Delete"),
        Entry("F5", "Refresh"),
    ]),
    Section("Global", &[
        Entry("Ctrl + F / /", "Search"),
    ]),
];

pub const FILES_HELP: &[Section] = &[
    Section("List", &[
        Entry("\u{2193} / \u{2191}", "Next or previous item"),
        Entry("\u{2190} / \u{2192}", "Previous or next item (grid)"),
        Entry("Home / End", "First or last"),
        Entry("Enter", "Open"),
        Entry("Alt + \u{2191} / Backspace", "Up a folder"),
    ]),
    Section("Actions", &[
        Entry("F2", "Rename"),
        Entry("Del", "Delete"),
        Entry("F5", "Refresh"),
    ]),
];

/// Keys every app shares (Bulwark GENERAL_SHORTCUTS), added to each app's "Global" section.
pub const GENERAL_HELP: &[Entry] = &[
    Entry("Ctrl + K", "Open the command palette"),
    Entry("?", "Show shortcuts"),
    Entry("Alt + Shift + A", "Open the accessibility options"),
];

pub const TABS: [&str; 4] = ["Mail", "Calendar", "Contacts", "Files"];

fn sections(tab: usize) -> &'static [Section] {
    match tab { 1 => CALENDAR_HELP, 2 => CONTACTS_HELP, 3 => FILES_HELP, _ => MAIL_HELP }
}

/// The keys of a row: alternatives ("j / ↓") split apart. A lone "/" is a key, not a separator.
pub fn alternatives(keys: &str) -> Vec<String> {
    if keys.trim() == "/" { return vec!["/".into()]; }
    let mut out: Vec<String> = vec![];
    for part in keys.split(" / ") {
        let p = part.trim();
        if p.is_empty() { continue; }
        out.push(p.to_string());
    }
    out
}

/// A key of the table as this platform binds it (the sheet's notation). On a Mac Cmd+Q quits,
/// Option+Shift+A types and Option+Left moves by word, so those rows move as `resolve` moves
/// them (`Ctx::mac`) and as the toolkit moves Back (`mdshared_ui::keys::for_platform`).
pub fn platform_alt(alt: &str, mac: bool) -> String {
    if !mac { return alt.to_string(); }
    match alt {
        "Ctrl + Q" => "Ctrl + Shift + U".into(),
        "Alt + Shift + A" => "Ctrl + Alt + A".into(),
        "Alt + \u{2190}" => "Ctrl + [".into(),
        a => a.to_string(),
    }
}

/// A chord in the toolkit's notation ("Ctrl + \u{2190}" as "Ctrl+Left"), for `keys::label`.
fn toolkit_chord(alt: &str) -> String {
    alt.split(" + ").map(|k| match k.trim() {
        "\u{2190}" => "Left", "\u{2192}" => "Right", "\u{2191}" => "Up", "\u{2193}" => "Down",
        "Esc" => "Escape", "Del" => "Delete", k => k,
    }).collect::<Vec<_>>().join("+")
}

/// One alternative as this platform prints it: the platform's binding, and on macOS the Mac's
/// symbols from the toolkit (`mdshared_ui::keys::label`: "Ctrl + Shift + R" is "\u{21e7}\u{2318}R").
pub fn display(alt: &str) -> String {
    let a = platform_alt(alt, mdshared_ui::keys::MAC);
    if mdshared_ui::keys::MAC && a.contains(" + ") { mdshared_ui::keys::label_owned(toolkit_chord(&a)) } else { a }
}

/// Flattened rows of one tab: a header row per section, then its entries; the general keys
/// go into the "Global" section (or one of their own), and single keys are marked so the sheet
/// can grey them out while single-key shortcuts are off.
pub fn help_rows(tab: usize, tasks_enabled: bool) -> Vec<(String, String, Vec<String>)> {
    let mut rows = help_rows_for(tab, tasks_enabled, mdshared_ui::keys::MAC);
    if mdshared_ui::keys::MAC {
        for r in &mut rows { for a in &mut r.2 { if a.contains(" + ") { *a = mdshared_ui::keys::label_owned(toolkit_chord(a)); } } }
    }
    rows
}

/// `help_rows` with the bindings of a platform (`mac`), still in the sheet's notation.
pub fn help_rows_for(tab: usize, tasks_enabled: bool, mac: bool) -> Vec<(String, String, Vec<String>)> {
    let alternatives = |k: &str| alternatives(k).into_iter().map(|a| platform_alt(&a, mac)).collect::<Vec<_>>();
    let mut out = vec![];
    let secs = sections(tab);
    let mut had_global = false;
    for s in secs {
        out.push((s.0.to_string(), String::new(), vec![]));
        for e in s.1 {
            if tab == 1 && e.1 == "Tasks view" && !tasks_enabled { continue; }
            out.push((String::new(), e.1.to_string(), alternatives(e.0)));
        }
        if s.0 == "Global" {
            had_global = true;
            for e in GENERAL_HELP { out.push((String::new(), e.1.to_string(), alternatives(e.0))); }
        }
    }
    if !had_global {
        out.push(("Global".to_string(), String::new(), vec![]));
        for e in GENERAL_HELP { out.push((String::new(), e.1.to_string(), alternatives(e.0))); }
    }
    out
}

/// The keys of the sheet's row `label` on tab `tab` (its sections, then the keys every app
/// shares), as the sheet writes them. Tooltips read their keys here, so a tooltip and the sheet
/// cannot disagree.
pub fn sheet_keys(tab: usize, label: &str) -> Option<&'static str> {
    sections(tab).iter().flat_map(|s| s.1.iter()).chain(GENERAL_HELP.iter()).find(|e| e.1 == label).map(|e| e.0)
}

/// One alternative as a tooltip writes it: "Ctrl + R" as "Ctrl+R", a letter as on its keycap
/// ("e" as "E"; the sheet always spells out Shift, so the capital is never ambiguous), and a
/// `g` sequence as "G then I".
pub fn keycap(alt: &str) -> String {
    if mdshared_ui::keys::MAC { let a = platform_alt(alt, true); if a.contains(" + ") { return mdshared_ui::keys::label_owned(toolkit_chord(&a)); } }
    let cap = |k: &str| { let k = k.trim(); if k.chars().count() == 1 { k.to_uppercase() } else { k.to_string() } };
    if alt.contains('\u{2192}') { return alt.split('\u{2192}').map(cap).collect::<Vec<_>>().join(" then "); }
    if alt.trim() == "+" { return "+".into(); }
    alt.split(" + ").map(cap).collect::<Vec<_>>().join("+")
}

/// The key a tooltip names for the sheet's row `label` on tab `tab`: alternative `nth` when
/// given (Ctrl+1..4 share one row), else the first, which the sheet lists as the Windows desktop
/// key. A single key is skipped while single-key shortcuts are off (Settings > Accessibility),
/// as the palette leaves out their hints. None: the row is not on the sheet, or has no key left.
pub fn tip_key(tab: usize, label: &str, nth: Option<usize>, single_keys: bool) -> Option<String> {
    let alts = alternatives(sheet_keys(tab, label)?);
    let usable = |a: &&String| single_keys || !is_single_key(a);
    let pick = match nth { Some(i) => alts.get(i).filter(usable), None => alts.iter().find(usable) };
    pick.map(|a| keycap(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx { Ctx { single_keys: true, has_mail: true, ..Default::default() } }

    #[test]
    fn mail_keys_never_flip_and_backspace_does_not_delete() {
        assert_eq!(resolve(Place::Mail, ctx(), BACKSPACE, false, false, false), Action::Pass);
        assert_eq!(mail_key_action("I"), Some("read!"));
        assert_eq!(mail_key_action("u"), Some("unread!"));
        // the shortcut sheet's l (tag) and v (move) open their menus
        assert_eq!((mail_key_action("l"), mail_key_action("v")), (Some("tag-menu"), Some("move-menu")));
        // every single-key hint the palette shows for mail resolves to that command
        for (k, a) in [("r", "reply"), ("a", "reply-all"), ("f", "forward"), ("e", "archive"), ("#", "delete"), ("s", "star"), ("!", "spam")] {
            let via_table = match resolve(Place::Mail, ctx(), k, false, false, false) { Action::Mail(x) => Some(x), _ => mail_key_action(k) };
            assert_eq!(via_table, Some(a), "{k}");
        }
    }

    #[test]
    fn palette_and_help_everywhere() {
        for p in [Place::Mail, Place::Calendar, Place::Contacts, Place::Files, Place::Settings] {
            assert_eq!(resolve(p, ctx(), "k", false, true, false), Action::Palette);
            assert_eq!(resolve(p, ctx(), "?", true, false, false), Action::Help);
            assert_eq!(resolve(p, ctx(), F5, false, false, false) == Action::Refresh, p == Place::Mail);
            assert_eq!(resolve(p, ctx(), "A", true, false, true), Action::A11y);
        }
        // the composer opens the palette too (it has no link to insert) and types "?"
        assert_eq!(resolve(Place::Composer, ctx(), "k", false, true, false), Action::Palette);
        assert_eq!(resolve(Place::Composer, ctx(), "?", true, false, false), Action::Pass);
    }

    #[test]
    fn single_keys_off_leaves_named_keys() {
        let c = Ctx { single_keys: false, ..ctx() };
        assert_eq!(resolve(Place::Mail, c, "?", true, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, c, "x", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, c, "\n", false, false, false), Action::Open);
        assert_eq!(resolve(Place::Mail, c, "k", false, true, false), Action::Palette);
        assert_eq!(resolve(Place::Calendar, c, LEFT, false, false, false), Action::Cal("prev"));
    }

    #[test]
    fn g_sequences() {
        assert_eq!(resolve(Place::Mail, ctx(), "g", false, false, false), Action::ArmGo);
        let armed = Ctx { g_pending: true, ..ctx() };
        assert_eq!(resolve(Place::Mail, armed, "i", false, false, false), Action::GoTo("inbox"));
        assert_eq!(resolve(Place::Mail, armed, "s", false, false, false), Action::GoTo("starred"));
        assert_eq!(resolve(Place::Mail, armed, "t", false, false, false), Action::GoTo("sent"));
        assert_eq!(resolve(Place::Mail, armed, "d", false, false, false), Action::GoTo("drafts"));
        assert_eq!(resolve(Place::Mail, armed, "a", false, false, false), Action::GoTo("all"));
        // without the `g`, s and a are star and reply-all again
        assert_eq!(resolve(Place::Mail, ctx(), "s", false, false, false), Action::Mail("star"));
        assert_eq!(resolve(Place::Mail, ctx(), "a", false, false, false), Action::Mail("reply-all"));
        // Shift+G stays refresh (older handler)
        assert_eq!(resolve(Place::Mail, armed, "G", true, false, false), Action::Pass);
    }

    #[test]
    fn mail_keys() {
        assert_eq!(resolve(Place::Mail, ctx(), DOWN, true, false, false), Action::Extend(1));
        assert_eq!(resolve(Place::Mail, ctx(), "K", true, false, false), Action::Extend(-1));
        assert_eq!(resolve(Place::Mail, ctx(), DOWN, false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "o", false, false, false), Action::Open);
        assert_eq!(resolve(Place::Mail, ctx(), "x", false, false, false), Action::ToggleSelect);
        assert_eq!(resolve(Place::Mail, ctx(), "f", false, true, false), Action::FocusSearch);
        assert_eq!(resolve(Place::Mail, ctx(), "F", true, true, false), Action::SearchFilters);
        let none = Ctx { has_mail: false, ..ctx() };
        assert_eq!(resolve(Place::Mail, none, "f", false, true, false), Action::FocusSearch);
        assert_eq!(resolve(Place::Mail, none, "x", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "q", false, true, false), Action::Mail("read!"));
        assert_eq!(resolve(Place::Mail, ctx(), "z", false, true, false), Action::Undo);
        assert_eq!(resolve(Place::Mail, ctx(), F9, false, false, false), Action::Refresh);
        assert_eq!(resolve(Place::Mail, ctx(), "M", true, true, false), Action::Compose);
    }

    #[test]
    fn composer_keys() {
        // Ctrl+Shift+C / B are the composer's own (it shows Cc and Bcc itself)
        assert_eq!(resolve(Place::Composer, ctx(), "C", true, true, false), Action::Pass);
        assert_eq!(resolve(Place::Composer, ctx(), "b", false, true, false), Action::Pass);
        // and the help sheet says so, as Bulwark's composer list does ("Show Cc", "Show Bcc")
        let composer = MAIL_HELP.iter().find(|s| s.0 == "Composer").expect("a Composer section");
        for (key, label) in [("Ctrl + Shift + C", "Show Cc"), ("Ctrl + Shift + B", "Show Bcc")] {
            assert!(composer.1.iter().any(|e| e.0 == key && e.1 == label), "{key}");
        }
        // Ctrl+1..4 leave the composer for another app (the draft stays); typed digits stay text
        assert_eq!(resolve(Place::Composer, ctx(), "2", false, true, false), Action::GoApp(1));
        assert_eq!(resolve(Place::Composer, ctx(), "4", false, true, false), Action::GoApp(3));
        assert_eq!(resolve(Place::Composer, ctx(), "2", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Composer, ctx(), "5", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Composer, ctx(), "n", false, true, false), Action::Compose);
        assert_eq!(resolve(Place::Composer, ctx(), "M", true, true, false), Action::Compose);
        assert_eq!(resolve(Place::Composer, ctx(), "n", false, false, false), Action::Pass);
    }

    #[test]
    fn tooltips_read_their_keys_from_the_sheet() {
        assert_eq!(tip_key(0, "Archive", None, true).as_deref(), Some("E"));
        assert_eq!(tip_key(0, "Reply", None, true).as_deref(), Some(keycap("Ctrl + R").as_str()));
        assert_eq!(tip_key(0, "Reply all", None, true).as_deref(), Some(keycap("Ctrl + Shift + R").as_str()));
        assert_eq!(tip_key(0, "Delete", None, true).as_deref(), Some("Del"));
        assert_eq!(tip_key(0, "Star / Unstar", None, true).as_deref(), Some("S"));
        // single keys off: the next alternative that is not one, or none
        assert_eq!(tip_key(0, "Archive", None, false), None);
        assert_eq!(tip_key(0, "Mark as unread", None, false).as_deref(), Some(keycap("Ctrl + U").as_str()));
        // one row, four keys: the rail's buttons pick theirs
        let row = "Go to Mail, Calendar, Contacts or Files";
        assert_eq!(tip_key(0, row, Some(2), true).as_deref(), Some(keycap("Ctrl + 3").as_str()));
        // the keys every app shares are found from any tab
        assert_eq!(tip_key(3, "Open the command palette", None, true).as_deref(), Some(keycap("Ctrl + K").as_str()));
        assert_eq!(tip_key(1, "Go to today", None, true).as_deref(), Some("T"));
        assert_eq!(tip_key(0, "No such row", None, true), None);
        assert_eq!(keycap("g \u{2192} i"), "G then I");
        if !mdshared_ui::keys::MAC { assert_eq!(keycap("Shift + \u{2193}"), "Shift+\u{2193}"); }
    }

    #[test]
    fn calendar_keys() {
        let c = ctx();
        assert_eq!(resolve(Place::Calendar, c, RIGHT, false, false, false), Action::Cal("next"));
        assert_eq!(resolve(Place::Calendar, c, "t", false, false, false), Action::Cal("today"));
        assert_eq!(resolve(Place::Calendar, c, "w", false, false, false), Action::CalView(1));
        assert_eq!(resolve(Place::Calendar, c, "n", false, false, false), Action::Cal("next"));
        assert_eq!(resolve(Place::Calendar, c, "p", false, false, false), Action::Cal("prev"));
        assert_eq!(resolve(Place::Calendar, c, "a", false, false, false), Action::CalView(3));
        assert_eq!(resolve(Place::Calendar, c, "c", false, false, false), Action::NewEvent);
        assert_eq!(resolve(Place::Calendar, Ctx { single_keys: false, ..c }, "n", false, true, false), Action::NewEvent);
        assert_eq!(resolve(Place::Calendar, c, "/", false, false, false), Action::Pass);
        // Ctrl+R was resolved and never acted on: not a Calendar key
        assert_eq!(resolve(Place::Calendar, c, "r", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Calendar, c, "T", true, false, false), Action::Cal("today"));
        let open = Ctx { editor_open: true, ..c };
        assert_eq!(resolve(Place::Calendar, open, "\n", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Calendar, open, ESC, false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Calendar, open, "t", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Calendar, open, "?", true, false, false), Action::Pass);
    }

    #[test]
    fn tasks_shortcut_and_help_follow_the_setting() {
        for tasks_enabled in [false, true] {
            let c = Ctx { tasks_enabled, ..ctx() };
            assert_eq!(resolve(Place::Calendar, c, "l", false, false, false) == Action::CalView(4), tasks_enabled);
            assert_eq!(help_rows(1, tasks_enabled).iter().any(|row| row.1 == "Tasks view"), tasks_enabled);
        }
    }

    #[test]
    fn list_keys() {
        // Contacts' "/" is the table's (a single key); the lists' named keys are the pages' own
        assert_eq!(resolve(Place::Contacts, ctx(), "/", false, false, false), Action::FocusSearch);
        assert_eq!(resolve(Place::Contacts, Ctx { single_keys: false, ..ctx() }, "/", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Files, ctx(), "x", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Folders, ctx(), "*", true, false, false), Action::ExpandAll);
        assert_eq!(resolve(Place::Folders, Ctx { single_keys: false, ..ctx() }, "*", true, false, false), Action::Pass);
    }

    #[test]
    fn help_rows_split_keys() {
        assert_eq!(alternatives("j / ↓"), vec!["j", "↓"]);
        assert_eq!(alternatives("/"), vec!["/"]);
        assert_eq!(alternatives("Ctrl + E / /"), vec!["Ctrl + E", "/"]);
        assert_eq!(alternatives("Ctrl + 1 / Ctrl + 2"), vec!["Ctrl + 1", "Ctrl + 2"]);
        let rows = help_rows(0, true);
        assert_eq!(rows[0].0, "Navigation");
        assert!(rows.iter().any(|r| r.1 == "Show shortcuts" && r.2 == vec!["?"]));
        // apps without a Global section get one with the general keys
        let files = help_rows(3, true);
        assert!(files.iter().any(|r| r.0 == "Global"));
        assert!(files.iter().any(|r| r.1 == "Open the command palette"));
        // general keys are listed once per tab
        assert_eq!(help_rows(1, true).iter().filter(|r| r.1 == "Show shortcuts").count(), 1);
    }

    /// A help row's key as `resolve` takes it: (text, shift, ctrl, alt).
    fn parse_key(alt: &str) -> Option<(String, bool, bool, bool)> {
        let (mut shift, mut ctrl, mut al) = (false, false, false);
        let mut key = String::new();
        for part in alt.split(" + ") {
            match part.trim() {
                "Ctrl" => ctrl = true,
                "Shift" => shift = true,
                "Alt" => al = true,
                k => key = k.to_string(),
            }
        }
        let text = match key.as_str() {
            "Enter" => "\n".to_string(), "Esc" => ESC.into(), "Del" => DEL.into(), "Backspace" => BACKSPACE.into(),
            "\u{2193}" => DOWN.into(), "\u{2191}" => UP.into(), "\u{2190}" => LEFT.into(), "\u{2192}" => RIGHT.into(),
            "Home" => HOME.into(), "End" => END.into(), "F2" => F2.into(), "F5" => F5.into(), "F9" => F9.into(),
            "PageUp" => PGUP.into(), "PageDown" => PGDN.into(),
            k if k.chars().count() == 1 => {
                let c = k.chars().next()?;
                // Shift + letter is the capital the key types
                if shift && c.is_ascii_lowercase() { shift = false; c.to_ascii_uppercase().to_string() } else { k.to_string() }
            }
            _ => return None,
        };
        Some((text, shift, ctrl, al))
    }

    /// The help sheet lists real bindings, on Windows and Linux and with the Mac's: every key it
    /// shows is one `resolve` answers, or one a view handles with the named key itself (below,
    /// with where).
    #[test]
    fn every_help_key_is_a_real_binding() {
        // the lists' and the reader's named keys (window.rs key / list_key / reader_key, the pages'
        // `key`), the conversation's n, p, ; and : (`window/thread_web.rs` conv_key), F6 and Tab
        // (focus), Shift+F10 (the menus), Alt+Left / Cmd+[ (window.rs reader_back_chord), the
        // composer's own keys, Files' Alt+Up and Backspace (files_page.rs)
        let elsewhere = ["n", "p", ";", ":", "\u{2193}", "\u{2191}", "Esc", "Ctrl + A", "Shift + \u{2193}", "Shift + \u{2191}",
            "Ctrl + Enter", "Ctrl + Shift + Enter", "Ctrl + S", "Ctrl + F", "Ctrl + Shift + C", "Ctrl + Shift + B", "Del", "Enter", "Backspace", "\u{2190}", "\u{2192}", "Ctrl + N", "F2", "PageDown", "PageUp",
            "Space", "Home", "End", "F5", "Alt + \u{2190}", "Ctrl + [", "F6", "Shift + F6", "Tab", "Shift + Tab", "Shift + F10", "Alt + \u{2191}"];
        for mac in [false, true] {
            let c = Ctx { single_keys: true, has_mail: true, tasks_enabled: true, mac, ..Default::default() };
            for (tab, place) in [(0, Place::Mail), (1, Place::Calendar), (2, Place::Contacts), (3, Place::Files)] {
                let mut section = String::new();
                for (head, _label, alts) in help_rows_for(tab, true, mac) {
                    if !head.is_empty() { section = head; continue; }
                    for alt in alts {
                        if alt.contains('\u{2192}') && alt.starts_with("g ") {
                            // the go-to keys: `g`, then the letter
                            let letter = alt.rsplit(' ').next().unwrap_or("");
                            let armed = Ctx { g_pending: true, ..c };
                            assert!(matches!(resolve(place, armed, letter, false, false, false), Action::GoTo(_)), "{alt}");
                            continue;
                        }
                        if elsewhere.contains(&alt.as_str()) { continue; }
                        let Some((text, shift, ctrl, al)) = parse_key(&alt) else { panic!("{alt}: not a key") };
                        let at = if section == "Folders" { Place::Folders } else { place };
                        let got = resolve(at, c, &text, shift, ctrl, al);
                        assert!(got != Action::Pass, "mac {mac} tab {tab} {alt}: resolve says {got:?}");
                    }
                }
            }
        }
    }

    const PLACES: [Place; 8] = [Place::Mail, Place::Calendar, Place::Contacts, Place::Files, Place::Settings, Place::Admin, Place::Composer, Place::Folders];

    /// Every printable key, with and without Shift, as the window reports it.
    fn printable() -> Vec<(String, bool)> {
        (0x21u8..0x7f).flat_map(|b| { let c = (b as char).to_string(); [(c.clone(), false), (c, true)] }).collect()
    }

    /// The key walk: with single-key shortcuts off no unmodified printable key does anything in
    /// any view (a `g` pending or not); with them on, every key the views act on still acts.
    #[test]
    fn key_walk_single_keys_on_and_off() {
        for single_keys in [false, true] {
            for g_pending in [false, true] {
                let c = Ctx { single_keys, g_pending, has_mail: true, tasks_enabled: true, ..Default::default() };
                for place in PLACES {
                    for (t, shift) in printable() {
                        let got = resolve(place, c, &t, shift, false, false);
                        if !single_keys { assert_eq!(got, Action::Pass, "{place:?} {t:?} acted with single keys off"); }
                    }
                }
            }
        }
        use Action::*;
        let on = Ctx { single_keys: true, has_mail: true, tasks_enabled: true, ..Default::default() };
        let table: &[(Place, &str, Action)] = &[
            (Place::Mail, "j", Move(1)), (Place::Mail, "k", Move(-1)), (Place::Mail, "o", Open), (Place::Mail, "x", ToggleSelect),
            (Place::Mail, "c", Compose), (Place::Mail, "g", ArmGo), (Place::Mail, "/", FocusSearch), (Place::Mail, "z", Undo),
            (Place::Mail, "?", Help), (Place::Mail, "r", Mail("reply")), (Place::Mail, "R", Mail("reply-all")), (Place::Mail, "a", Mail("reply-all")),
            (Place::Mail, "f", Mail("forward")), (Place::Mail, "s", Mail("star")), (Place::Mail, "e", Mail("archive")),
            (Place::Mail, "#", Mail("delete")), (Place::Mail, "u", Mail("unread!")), (Place::Mail, "I", Mail("read!")),
            (Place::Mail, "!", Mail("spam")), (Place::Mail, "l", Mail("tag-menu")), (Place::Mail, "v", Mail("move-menu")),
            (Place::Calendar, "t", Cal("today")), (Place::Calendar, "j", Cal("next")), (Place::Calendar, "n", Cal("next")),
            (Place::Calendar, "k", Cal("prev")), (Place::Calendar, "p", Cal("prev")), (Place::Calendar, "d", CalView(0)),
            (Place::Calendar, "w", CalView(1)), (Place::Calendar, "m", CalView(2)), (Place::Calendar, "a", CalView(3)),
            (Place::Calendar, "l", CalView(4)), (Place::Calendar, "c", NewEvent), (Place::Calendar, "?", Help),
            (Place::Contacts, "/", FocusSearch), (Place::Contacts, "?", Help), (Place::Files, "?", Help),
            (Place::Folders, "*", ExpandAll),
        ];
        for (place, t, want) in table {
            let shift = t.chars().all(|c| c.is_ascii_uppercase()) || ["?", "#", "!", "*"].contains(t);
            assert_eq!(&resolve(*place, on, t, shift, false, false), want, "{place:?} {t}");
            assert_eq!(resolve(*place, Ctx { single_keys: false, ..on }, t, shift, false, false), Pass, "{place:?} {t} off");
        }
        let armed = Ctx { g_pending: true, ..on };
        for (t, to) in [("i", "inbox"), ("s", "starred"), ("t", "sent"), ("d", "drafts"), ("a", "all")] {
            assert_eq!(resolve(Place::Mail, armed, t, false, false, false), GoTo(to));
        }
        // the named keys and the chords act with single keys off
        let off = Ctx { single_keys: false, ..on };
        for (place, t, shift, ctrl, want) in [
            (Place::Mail, "\n", false, false, Open), (Place::Mail, DEL, false, false, Mail("delete")),
            (Place::Mail, "r", false, true, Mail("reply")), (Place::Mail, "R", true, true, Mail("reply-all")),
            (Place::Mail, "u", false, true, Mail("unread!")), (Place::Mail, "q", false, true, Mail("read!")),
            (Place::Mail, "z", false, true, Undo), (Place::Mail, F5, false, false, Refresh), (Place::Mail, F9, false, false, Refresh),
            (Place::Mail, DOWN, true, false, Extend(1)), (Place::Calendar, LEFT, false, false, Cal("prev")),
            (Place::Calendar, PGDN, false, false, Cal("next")), (Place::Files, "k", false, true, Palette), (Place::Calendar, "n", false, true, NewEvent),
        ] {
            assert_eq!(resolve(place, off, t, shift, ctrl, false), want, "{place:?} {t:?}");
        }
    }

    /// The search box has the keyboard: the message chords are the text's, the app's are not.
    #[test]
    fn typing_keeps_only_the_app_chords() {
        let c = Ctx { typing: true, ..ctx() };
        for (t, shift, ctrl, alt) in [("r", false, true, false), ("R", true, true, false), ("u", false, true, false), ("q", false, true, false),
            ("G", true, true, false), ("f", false, true, false), ("z", false, true, false),
            (F5, false, false, false), (F9, false, false, false), ("e", false, false, false), ("/", false, false, false), ("?", true, false, false)] {
            assert_eq!(resolve(Place::Mail, c, t, shift, ctrl, alt), Action::Pass, "{t:?} ctrl {ctrl}");
        }
        assert_eq!(resolve(Place::Mail, c, "k", false, true, false), Action::Palette);
        assert_eq!(resolve(Place::Mail, c, "n", false, true, false), Action::Compose);
        assert_eq!(resolve(Place::Mail, c, "M", true, true, false), Action::Compose);
        assert_eq!(resolve(Place::Mail, c, "2", false, true, false), Action::GoApp(1));
        assert_eq!(resolve(Place::Mail, c, "F", true, true, false), Action::SearchFilters);
        assert_eq!(resolve(Place::Mail, c, "A", true, false, true), Action::A11y);
    }

    /// The Mac's bindings: Cmd+Q is Quit, Option+Shift+A types; the sheet says what acts.
    #[test]
    fn mac_bindings_and_sheet_agree() {
        let mac = Ctx { mac: true, ..ctx() };
        assert_eq!(resolve(Place::Mail, mac, "q", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, mac, "U", true, true, false), Action::Mail("read!"));
        assert_eq!(resolve(Place::Mail, mac, "u", false, true, false), Action::Mail("unread!"));
        assert_eq!(resolve(Place::Mail, mac, "A", true, false, true), Action::Pass);
        assert_eq!(resolve(Place::Mail, mac, "a", false, true, true), Action::A11y);
        // off the Mac Ctrl+Shift+U is nothing and Ctrl+Q marks read
        assert_eq!(resolve(Place::Mail, ctx(), "U", true, true, false), Action::Pass);
        let keys = |mac| help_rows_for(0, true, mac).into_iter().flat_map(|r| r.2).collect::<Vec<_>>();
        assert!(keys(true).contains(&"Ctrl + Shift + U".to_string()) && !keys(true).contains(&"Ctrl + Q".to_string()));
        assert!(keys(true).contains(&"Ctrl + Alt + A".to_string()) && keys(true).contains(&"Ctrl + [".to_string()));
        assert!(keys(false).contains(&"Ctrl + Q".to_string()) && keys(false).contains(&"Alt + Shift + A".to_string()));
        assert_eq!(toolkit_chord("Ctrl + Shift + \u{2193}"), "Ctrl+Shift+Down");
        // the back chord the sheet names is the toolkit's
        assert_eq!(mdshared_ui::keys::for_platform("Alt+Left"), if mdshared_ui::keys::MAC { "Ctrl+[" } else { "Alt+Left" });
    }

    /// Every action `resolve` can answer has a consumer: the window's chords
    /// (`window/overlays.rs` chord_key, late_key), the mail keys (`window/reading.rs` mail_key,
    /// `window/thread_web.rs` ring_key, `window.rs` key and list_key), the Calendar and Contacts
    /// pages (`key`), Files (`key`) and the folder tree (`window.rs` tree_key). A new action fails here until
    /// one is written and listed.
    #[test]
    fn every_resolved_action_has_a_consumer() {
        fn consumed(place: Place, a: &Action) -> bool {
            use Action::*;
            match a {
                Pass => true,
                Palette | Help | GoApp(_) | A11y => true,
                Compose => matches!(place, Place::Mail | Place::Composer),
                Refresh | FocusSearch | SearchFilters | GoTo(_) | ArmGo | Open | ToggleSelect | Extend(_) | Mail(_) | Undo | Move(_) => {
                    place == Place::Mail || (place == Place::Contacts && *a == FocusSearch)
                }
                Cal(_) | CalView(_) | NewEvent => place == Place::Calendar,
                ExpandAll => place == Place::Folders,
                ContextMenu => matches!(place, Place::Calendar | Place::Contacts | Place::Files | Place::Folders),
            }
        }
        let names = [UP, DOWN, LEFT, RIGHT, HOME, END, ESC, DEL, BACKSPACE, F2, F5, F9, F10, PGUP, PGDN, "\n"];
        let mut keys: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        keys.extend(printable().into_iter().map(|k| k.0));
        for mac in [false, true] {
            for typing in [false, true] {
                for g_pending in [false, true] {
                    let c = Ctx { single_keys: true, has_mail: true, tasks_enabled: true, mac, typing, g_pending, ..Default::default() };
                    for place in PLACES {
                        for t in &keys {
                            for m in 0..8 {
                                let (shift, ctrl, alt) = (m & 1 != 0, m & 2 != 0, m & 4 != 0);
                                let a = resolve(place, c, t, shift, ctrl, alt);
                                assert!(consumed(place, &a), "{place:?} {t:?} s{shift} c{ctrl} a{alt}: {a:?} has no consumer");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn forward_has_a_chord_without_single_keys_or_altgr() {
        let c = Ctx { has_mail: true, single_keys: false, ..Default::default() };
        assert_eq!(resolve(Place::Mail, c, "G", true, true, false), Action::Mail("forward"));
        assert_eq!(resolve(Place::Mail, c, "G", true, true, true), Action::Pass);
        assert_eq!(resolve(Place::Mail, Ctx { has_mail: false, ..c }, "G", true, true, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, c, "f", false, true, false), Action::FocusSearch);
        assert_eq!(resolve(Place::Mail, c, "F", true, true, false), Action::SearchFilters);
        assert_eq!(tip_key(0, "Forward", None, false).as_deref(), Some(keycap("Ctrl + Shift + G").as_str()));
    }

    #[test]
    fn ctrl_digits_and_n_go_where_they_say() {
        assert_eq!(resolve(Place::Mail, ctx(), "1", false, true, false), Action::GoApp(0));
        assert_eq!(resolve(Place::Files, ctx(), "4", false, true, false), Action::GoApp(3));
        assert_eq!(resolve(Place::Mail, ctx(), "5", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "n", false, true, false), Action::Compose);
        // in Contacts Ctrl+N is the page's new contact
        assert_eq!(resolve(Place::Contacts, ctx(), "n", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "R", true, true, false), Action::Mail("reply-all"));
        assert_eq!(resolve(Place::Mail, ctx(), "j", false, false, false), Action::Move(1));
    }

    #[test]
    fn single_key_detection() {
        assert!(is_single_key("x"));
        assert!(is_single_key("?"));
        assert!(!is_single_key("\n"));
        assert!(!is_single_key(DOWN));
        assert!(!is_single_key("Ctrl + K"));
    }
}
