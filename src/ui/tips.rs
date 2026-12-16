//! Tooltips: one rule for every control that shows an icon and no word. A tip is the control's
//! name, then its keyboard shortcut ("Archive  E"), shown after a short rest of the pointer
//! (`DELAY`) or when the keyboard lands on the control, and drawn the same everywhere (`tip`: the toolkit's tooltip with a greyed shortcut).
//!
//! The words and the keys come from one place: a command's key is read from the shortcuts
//! sheet's own row (`shortcuts::tip_key`), the table the key handler's tests hold to the real
//! bindings and the palette's hints are checked against, so a tooltip, the sheet and the palette
//! cannot name different keys. The timing is the toolkit's `tooltip::Tooltip`; the window keeps
//! one (`window/tips.rs`) and asks each screen what is under the pointer.
//!
//! Bulwark: the `title` and `aria-label` of its icon buttons, with the key from
//! lib/keyboard-shortcuts (`shortcutKeyFor`).

use crate::shortcuts;
use crate::ui::layout::RailItem;
use crate::ui::reader_pane::Tool;
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::overlay::{Bubble, ShortcutTip, Side};
use std::time::Duration;

/// How long the pointer rests on a control before its tip shows (a little under Windows' 500 ms:
/// the review asked for a short delay; a neighbour's tip still shows at once while one is up).
pub const DELAY: Duration = Duration::from_millis(400);

/// What separates the name from the key in a tip's text (`tip` greys the key).
pub const KEY_GAP: &str = "  ";
pub const ASSISTANT_KEY: &str = "Ctrl+Shift+Y";

pub fn assistant() -> String { text("Assistant", Some(ASSISTANT_KEY.into())) }

/// A command a tooltip names a key for: the sheet's row it is (tab, label) and, for a row of
/// several keys that belong to different buttons, which of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Reply, ReplyAll, Forward, Archive, Delete, Spam, Move, Tag, Unread, Read, Star,
    Compose, Refresh, Search, Palette, Help, Send, CloseComposer, Find,
    /// Ctrl+1..4: the rail's apps.
    GoApp(usize),
    CalNew, CalToday, CalNext, CalPrev, CalRefresh,
    /// d / w / m / a / l: the calendar's view segments (Day, Week, Month, Agenda, Tasks).
    CalView(usize),
    ContactNew, ContactRefresh,
    FileRename, FileDelete, FileRefresh, FileUp,
}

impl Cmd {
    /// Every command, for the test that holds each to a row of the sheet.
    pub const ALL: [Cmd; 39] = [
        Cmd::Reply, Cmd::ReplyAll, Cmd::Forward, Cmd::Archive, Cmd::Delete, Cmd::Spam, Cmd::Move, Cmd::Tag, Cmd::Unread, Cmd::Read, Cmd::Star,
        Cmd::Compose, Cmd::Refresh, Cmd::Search, Cmd::Palette, Cmd::Help, Cmd::Send, Cmd::CloseComposer, Cmd::Find,
        Cmd::GoApp(0), Cmd::GoApp(1), Cmd::GoApp(2), Cmd::GoApp(3),
        Cmd::CalNew, Cmd::CalToday, Cmd::CalNext, Cmd::CalPrev, Cmd::CalRefresh,
        Cmd::CalView(0), Cmd::CalView(1), Cmd::CalView(2), Cmd::CalView(3), Cmd::CalView(4),
        Cmd::ContactNew, Cmd::ContactRefresh,
        Cmd::FileRename, Cmd::FileDelete, Cmd::FileRefresh, Cmd::FileUp,
    ];

    /// The sheet's row: (tab, label, which key of the row).
    fn sheet(self) -> (usize, &'static str, Option<usize>) {
        match self {
            Cmd::Reply => (0, "Reply", None),
            Cmd::ReplyAll => (0, "Reply all", None),
            Cmd::Forward => (0, "Forward", None),
            Cmd::Archive => (0, "Archive", None),
            Cmd::Delete => (0, "Delete", None),
            Cmd::Spam => (0, "Report spam / Not spam", None),
            Cmd::Move => (0, "Move to", None),
            Cmd::Tag => (0, "Tag", None),
            Cmd::Unread => (0, "Mark as unread", None),
            Cmd::Read => (0, "Mark as read", None),
            Cmd::Star => (0, "Star / Unstar", None),
            Cmd::Compose => (0, "Compose new email", None),
            Cmd::Refresh => (0, "Refresh emails", None),
            Cmd::Search => (0, "Focus search", None),
            Cmd::Palette => (0, "Open the command palette", None),
            Cmd::Help => (0, "Show shortcuts", None),
            Cmd::Send => (0, "Send email", None),
            Cmd::CloseComposer => (0, "Close the composer", None),
            Cmd::Find => (0, "Find in the message", None),
            Cmd::GoApp(i) => (0, "Go to Mail, Calendar, Contacts or Files", Some(i)),
            Cmd::CalNew => (1, "New event", None),
            Cmd::CalToday => (1, "Go to today", None),
            Cmd::CalNext => (1, "Next period", None),
            Cmd::CalPrev => (1, "Previous period", None),
            Cmd::CalRefresh => (1, "Refresh", None),
            Cmd::CalView(4) => (1, "Tasks view", None),
            Cmd::CalView(i) => (1, "Day, week, month or agenda view", Some(i)),
            Cmd::ContactNew => (2, "New contact", None),
            Cmd::ContactRefresh => (2, "Refresh", None),
            Cmd::FileRename => (3, "Rename", None),
            Cmd::FileDelete => (3, "Delete", None),
            Cmd::FileRefresh => (3, "Refresh", None),
            Cmd::FileUp => (3, "Up a folder", None),
        }
    }

    /// Its key as a tip writes it; `single_keys`: Settings > Accessibility > Single-key shortcuts.
    pub fn key_with(self, single_keys: bool) -> Option<String> {
        let (tab, label, nth) = self.sheet();
        shortcuts::tip_key(tab, label, nth, single_keys)
    }

    /// Its key now (the setting read).
    pub fn key(self) -> Option<String> { self.key_with(crate::settings::bool_pref("singleKeyShortcuts", true)) }
}

/// A tip's text: the name, and the key when there is one.
pub fn text(label: &str, key: Option<String>) -> String {
    match key { Some(k) if !k.is_empty() => format!("{label}{KEY_GAP}{k}"), _ => label.to_string() }
}

/// A tip naming `label` and the key of `cmd`.
pub fn keyed(label: &str, cmd: Cmd) -> String { text(label, cmd.key()) }

/// The reader toolbar's tip for `t` (`starred`: the open message is starred, `junk`: it is in
/// Spam, `unread`: it is unread): what a press does. Archive's word is the button's own
/// (`Tool::label`, by the folder: Restore in Trash, Move to Inbox in Archive).
pub fn reader_tool(t: Tool, starred: bool, junk: bool, unread: bool) -> String {
    reader_tool_in(t, starred, junk, unread, false)
}

/// [`reader_tool`], `newest`: a whole similar-emails group is the scope ("All N"), whose answers go
/// to its newest message ("Reply to newest").
pub fn reader_tool_in(t: Tool, starred: bool, junk: bool, unread: bool, newest: bool) -> String {
    use super::actions::Kind;
    let reply_cmd = |kind| if kind == Kind::ReplyAll { Cmd::ReplyAll } else { Cmd::Reply };
    let cmd = match t {
        Tool::Reply => Some(reply_cmd(Kind::primary_reply())), Tool::ReplyAll => Some(reply_cmd(Kind::alternate_reply())),
        Tool::Forward => Some(Cmd::Forward),
        Tool::Archive => Some(Cmd::Archive), Tool::Delete => Some(Cmd::Delete), Tool::Spam => Some(Cmd::Spam),
        Tool::Move => Some(Cmd::Move), Tool::Tag => Some(Cmd::Tag), Tool::Unread => Some(Cmd::Unread), Tool::Star => Some(Cmd::Star),
        Tool::Back | Tool::Newer | Tool::Older | Tool::More => None,
    };
    let label = match t {
        Tool::Reply if newest => if Kind::primary_reply() == Kind::ReplyAll { "Reply all to newest" } else { "Reply to newest" },
        Tool::ReplyAll if newest => if Kind::alternate_reply() == Kind::ReplyAll { "Reply all to newest" } else { "Reply to newest" },
        Tool::Forward if newest => "Forward newest",
        Tool::Star if starred => "Unstar",
        Tool::Unread if unread => "Mark as read",
        Tool::Spam => if junk { "Not spam" } else { "Report spam" },
        Tool::Newer => "Newer message",
        Tool::Older => "Older message",
        Tool::Back => "Back to the list",
        t => t.label(),
    };
    text(label, cmd.and_then(Cmd::key))
}

/// The rail's tip for `item`: the app and its Ctrl+digit, or the button's name.
pub fn rail(item: RailItem, unread: i64) -> String {
    match item {
        RailItem::Mail if unread > 0 => text(&format!("Mail ({unread} unread)"), Cmd::GoApp(0).key()),
        RailItem::Mail => keyed("Mail", Cmd::GoApp(0)),
        RailItem::Calendar => keyed("Calendar", Cmd::GoApp(1)),
        RailItem::Contacts => keyed("Contacts", Cmd::GoApp(2)),
        RailItem::Files => keyed("Files", Cmd::GoApp(3)),
        RailItem::Admin => "Stalwart admin".into(),
        RailItem::Assistant => assistant(),
        RailItem::Notifications => "Notifications".into(),
        RailItem::Settings => "Settings".into(),
        RailItem::Account => "Accounts".into(),
    }
}

/// The window's caption buttons (Windows names them so).
pub fn caption(b: mdshared_ui::chrome::WinButton, maximized: bool) -> String {
    use mdshared_ui::chrome::WinButton;
    match b {
        WinButton::Close => "Close".into(),
        WinButton::Max if maximized => "Restore down".into(),
        WinButton::Max => "Maximize".into(),
        _ => "Minimize".into(),
    }
}

/// Where a tip goes beside its control rather than under it: the rail's and the folded strip's
/// (a tip under a rail button would cover the next one). The window's key names such controls
/// with this prefix.
pub const BESIDE: &str = "side:";
pub(crate) const FILTER_TIP: &str = "filter-";
pub(crate) const FILTER_SUMMARY_TIP: &str = "filter-summary-";

/// The tip for `text` (from [`text`]: the name, then the key) at `anchor` in a `win_w` x `win_h`
/// window: the toolkit's tooltip with a greyed shortcut (`Bubble::tip_shortcut`: its card, shadow,
/// 12 px text, the key muted after a 12 px gap, under the control or above it when there is no
/// room, 8 px inside the window). A `BESIDE` key puts the same tip beside its control, centred on
/// it, with the toolkit keeping the tip within the window.
pub fn tip(p: &mut Painter, key: &str, text: &str, anchor: Rect, win_w: f32, win_h: f32) -> ShortcutTip {
    let (label, sc) = split(text);
    if key.starts_with(BESIDE) {
        Bubble::tip_shortcut_beside(p, label, sc.unwrap_or(""), anchor, win_w, win_h, Side::Right, 6.0)
    } else {
        Bubble::tip_shortcut(p, label, sc.unwrap_or(""), anchor, win_w, win_h)
    }
}

fn split(text: &str) -> (&str, Option<&str>) {
    match text.split_once(KEY_GAP) { Some((a, b)) => (a, Some(b)), None => (text, None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every command a tip names a key for is a row of the shortcuts sheet with a key: renaming a
    /// row or dropping a binding breaks this test, not a tooltip.
    #[test]
    fn every_tooltip_key_comes_from_a_row_of_the_sheet() {
        for c in Cmd::ALL {
            assert!(c.key_with(true).is_some(), "{c:?} has no row with a key on the sheet");
        }
        assert_eq!(Cmd::Archive.key_with(true).as_deref(), Some("E"));
        assert_eq!(Cmd::GoApp(1).key_with(true).as_deref(), Some(crate::shortcuts::keycap("Ctrl + 2").as_str()));
        assert_eq!(Cmd::Send.key_with(true).as_deref(), Some(crate::shortcuts::keycap("Ctrl + Enter").as_str()));
        // the calendar's view segments, Tasks on l
        assert_eq!(Cmd::CalView(0).key_with(true).as_deref(), Some("D"));
        assert_eq!(Cmd::CalView(4).key_with(true).as_deref(), Some("L"));
        // single keys off: a single-key command has no key to name
        assert_eq!(Cmd::Archive.key_with(false), None);
        assert_eq!(Cmd::Reply.key_with(false).as_deref(), Some(crate::shortcuts::keycap("Ctrl + R").as_str()));
    }

    #[test]
    fn a_tip_is_the_name_then_the_key() {
        assert_eq!(text("Archive", Some("E".into())), "Archive  E");
        assert_eq!(text("More actions", None), "More actions");
        assert_eq!(text("More actions", Some(String::new())), "More actions");
        assert_eq!(split("Archive  E"), ("Archive", Some("E")));
        assert_eq!(split("Close"), ("Close", None));
    }

    /// The palette's single-key hints are keys the sheet lists for the same command: the
    /// palette, the sheet and the tooltips name one key.
    #[test]
    fn a_whole_groups_answers_say_they_go_to_the_newest() {
        use crate::ui::reader_pane::Tool;
        assert!(reader_tool_in(Tool::Forward, false, false, false, true).starts_with("Forward newest"));
        assert!(reader_tool_in(Tool::Reply, false, false, false, true).contains("to newest"));
        assert!(reader_tool_in(Tool::ReplyAll, false, false, false, true).contains("to newest"));
        assert!(reader_tool(Tool::Forward, false, false, false).starts_with("Forward") && !reader_tool(Tool::Forward, false, false, false).contains("newest"));
        let x = crate::palette::Ctx { app: 0, has_mail: true, mail_group: true, ..Default::default() };
        let labels: Vec<String> = crate::palette::commands(&x).into_iter().filter(|c| c.id.starts_with("mail:reply") || c.id == "mail:forward").map(|c| c.label).collect();
        assert_eq!(labels, ["Reply to newest", "Reply all to newest", "Forward newest"]);
    }

    #[test]
    fn the_palette_hints_are_keys_of_the_sheet() {
        let x = crate::palette::Ctx { app: 0, has_mail: true, single_keys: true, ..Default::default() };
        let pairs = [("mail:reply", Cmd::Reply), ("mail:reply-all", Cmd::ReplyAll), ("mail:forward", Cmd::Forward), ("mail:archive", Cmd::Archive),
            ("mail:delete", Cmd::Delete), ("mail:unread", Cmd::Unread), ("mail:star", Cmd::Star), ("mail:spam", Cmd::Spam), ("compose", Cmd::Compose), ("shortcuts", Cmd::Help)];
        let cmds = crate::palette::commands(&x);
        for (id, cmd) in pairs {
            let Some(c) = cmds.iter().find(|c| c.id == id) else { panic!("{id} not in the palette") };
            if c.shortcut.is_empty() { continue; }
            let (tab, label, _) = cmd.sheet();
            let alts = shortcuts::alternatives(shortcuts::sheet_keys(tab, label).unwrap_or(""));
            // the palette's "a" is Bulwark's unadvertised alias of Shift+R (shortcuts::mail)
            let ok = alts.iter().any(|a| a == &c.shortcut) || (id == "mail:reply-all" && c.shortcut == "a");
            assert!(ok, "{id}: the palette says {} and the sheet {alts:?}", c.shortcut);
        }
    }

    /// The toolkit's tip with the key greyed after the name; under the control, or beside it for
    /// the rail's (`BESIDE`), centred on it and whole pixels either way.
    #[test]
    fn a_tip_is_the_toolkits_under_or_beside_its_control() {
        let mut bmp = mdshared_text::Bitmap::new(10, 10);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let anchor = Rect::new(400.0, 50.0, 32.0, 32.0);
        let t = tip(&mut p, "tool:Archive", "Archive  E", anchor, 1280.0, 800.0);
        assert_eq!((t.label(), t.shortcut()), ("Archive", "E"));
        let r = t.rect();
        assert_eq!((r.y, r.h), (anchor.bottom() + 6.0, 26.0));
        assert!((r.cx() - anchor.cx()).abs() <= 1.0, "{r:?}");
        let plain = tip(&mut p, "fold", "Hide the folders", anchor, 1280.0, 800.0);
        assert_eq!((plain.label(), plain.shortcut()), ("Hide the folders", ""));
        // beside the rail's button, its middle level with the button's
        let rail = Rect::new(8.0, 300.0, 36.0, 36.0);
        for text in ["Calendar  Ctrl+2", "Stalwart admin"] {
            let b = tip(&mut p, &format!("{BESIDE}rail"), text, rail, 1280.0, 800.0).rect();
            assert_eq!(b.x, rail.right() + 6.0, "{text}: {b:?}");
            assert!((b.cy() - rail.cy()).abs() <= 0.5, "{text}: {b:?}");
            assert_eq!((b.x.fract(), b.y.fract()), (0.0, 0.0));
        }
        // the account button at the window's foot: the tip stays inside it
        let foot = tip(&mut p, &format!("{BESIDE}rail"), "Accounts", Rect::new(8.0, 774.0, 36.0, 26.0), 1280.0, 800.0).rect();
        assert!(foot.bottom() <= 796.0, "{foot:?}");
    }

    #[test]
    fn reader_tips_follow_the_state() {
        assert!(reader_tool(Tool::Star, true, false, false).starts_with("Unstar"));
        assert!(reader_tool(Tool::Star, false, false, false).starts_with("Star"));
        assert!(reader_tool(Tool::Spam, false, true, false).starts_with("Not spam"));
        assert!(reader_tool(Tool::Spam, false, false, false).starts_with("Report spam"), "not held over from Junk");
        // Mark as read on an unread message (a press marks it read), Mark as unread on a read one
        assert!(reader_tool(Tool::Unread, false, false, true).starts_with("Mark as read"));
        assert!(reader_tool(Tool::Unread, false, false, false).starts_with("Mark as unread"));
        // Archive says what the button says in this folder (one source: `reader_pane::set_archive_as`)
        crate::ui::reader_pane::set_archive_as(Some("Restore"));
        assert!(reader_tool(Tool::Archive, false, false, false).starts_with("Restore"));
        crate::ui::reader_pane::set_archive_as(None);
        assert!(reader_tool(Tool::Archive, false, false, false).starts_with("Archive"));
        assert_eq!(reader_tool(Tool::More, false, false, false), "More actions");
    }
}
