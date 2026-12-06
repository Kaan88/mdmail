//! What of the desktop is not drawn in the window (U5): the tray icon, the taskbar button's
//! overlay badge, and what a notification asks for. The decisions are plain functions with
//! tests; [`Desk`] holds the state; `window::system` runs them.
//!
//! In automation mode ([`Desk::inert`]) nothing of this reaches the owner's desktop: no tray
//! icon, no overlay, no toast (`notify::show` records them), only the log the probe reads.
use crate::reminders::{self, Due, Runner};
use crate::{desktop, icon, notify};
use mdshared_text::image::Image;
use mdshared_ui::menu::Item;
use mdshared_ui::tray::{Event, Identity, Tray};
use std::time::{Duration, Instant};

pub const OPEN: u32 = 1;
pub const NEW: u32 = 2;
pub const CHECK: u32 = 3;
pub const QUIT: u32 = 4;

/// How long the start waits for the shell to take the tray icon (a hung Explorer).
const TRAY_WAIT: Duration = Duration::from_secs(3);
const LOG_MAX: usize = 100;

/// The tray icon's menu (the old tray's).
pub fn menu() -> Vec<Item<u32>> {
    vec![Item::new(OPEN, "Open mdmail"), Item::new(NEW, "New message"), Item::new(CHECK, "Check mail"), Item::new(QUIT, "Quit").sep()]
}

/// The badge's number: the unread Inbox mail of the account shown and, with
/// unreadBadgeAllAccounts, of the other signed-in accounts.
pub fn badge_count(own: i64, others: i64, all_accounts: bool) -> i64 {
    own.max(0).saturating_add(if all_accounts { others.max(0) } else { 0 })
}

/// Closing the window keeps mdmail running: only with the setting, and only with a tray icon
/// to come back from.
pub fn hides_on_close(setting: bool, tray: bool) -> bool { setting && tray }

/// What a notification's click or button asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum ToastDo {
    /// A calendar reminder (its `Due::key`, and the `Runner::owner` that showed it): opened,
    /// or put off by minutes.
    Reminder { key: String, owner: String, snooze: Option<i64> },
    /// The window comes up on the message (an empty id: on that login's Inbox).
    Open(notify::MailRef),
    /// A button on one message: "archive", "mark-read" or "delete". The window stays as it is.
    Mail { r: notify::MailRef, action: &'static str },
    /// A Delete or Archive that must be asked about ([`ask_first`]): the window comes up on
    /// the message and nothing is done to it.
    Ask { r: notify::MailRef, action: &'static str },
    /// Nothing known: the window comes up.
    Show,
}

/// A notification's button cannot ask. So with Settings > Accessibility > Confirm before
/// deleting (or archiving), or when Delete removes for good (deleteAction "permanent"), that
/// button does not act: the message is asked about in the window.
pub fn ask_first(t: ToastDo, confirm_delete: bool, confirm_archive: bool, delete_action: &str) -> ToastDo {
    match t {
        ToastDo::Mail { r, action: action @ "delete" } if confirm_delete || delete_action == "permanent" => ToastDo::Ask { r, action },
        ToastDo::Mail { r, action: action @ "archive" } if confirm_archive => ToastDo::Ask { r, action },
        t => t,
    }
}

/// A reminder notification's context: "event:<key>@<owner>". Keys are made of JMAP ids,
/// recurrence ids and numbers, none with an '@'; the owner (which has them) takes the rest.
fn event_context(key: &str, owner: &str) -> String { format!("event:{key}@{owner}") }

/// "N min" on a reminder: only in the runner of the login that showed it. False when the
/// session is another login's by now (or none): nothing is changed.
pub fn snooze_reminder(runner: Option<&mut Runner>, owner: &str, key: &str, mins: i64, now_ms: i64) -> bool {
    match runner.filter(|r| r.owner == owner) {
        Some(r) => { r.snooze(key, mins, now_ms); true }
        None => false,
    }
}

pub fn toast_do(a: &notify::Activation) -> ToastDo {
    if let Some(event) = a.context.strip_prefix("event:") {
        let (key, owner) = event.split_once('@').unwrap_or((event, ""));
        let snooze = a.action.strip_prefix("snooze-").and_then(|m| m.parse().ok()).filter(|m| (1..=24 * 60).contains(m));
        return ToastDo::Reminder { key: key.to_string(), owner: owner.to_string(), snooze };
    }
    if let Some(r) = notify::parse_inbox_context(&a.context) { return ToastDo::Open(r); }
    let Some(r) = notify::parse_mail_context(&a.context) else { return ToastDo::Show };
    match ["archive", "mark-read", "delete"].into_iter().find(|x| *x == a.action) {
        Some(action) => ToastDo::Mail { r, action },
        None => ToastDo::Open(r),
    }
}

/// The list action behind a toast's button: "mark-read" marks read (never back to unread).
pub fn list_action(button: &str) -> &str { if matches!(button, "mark-read" | "read") { "read!" } else { button } }

/// A due reminder's notification; None under Do not disturb. `owner`: the login's
/// (`Runner::owner`), carried in the context.
pub fn reminder_note(d: &Due, owner: &str, dnd: bool, sound: bool, tone: notify::Tone, now_ms: i64) -> Option<notify::Note> {
    if dnd { return None; }
    let when = reminders::when_label(d, now_ms);
    let body = if d.calendar.is_empty() { when } else { format!("{when} \u{b7} {}", d.calendar) };
    let mut n = notify::reminder_note(&d.key, d.fire_ms, &d.title, &body, sound);
    n.tone = tone;
    n.context = event_context(&d.key, owner);
    Some(n)
}

/// One notification for the reminders that came due while mdmail was closed.
pub fn missed_note(missed: &[Due], dnd: bool) -> Option<notify::Note> {
    if dnd || missed.is_empty() { return None; }
    Some(notify::Note {
        id: "reminder:missed".into(),
        group: "reminders".into(),
        title: missed_title(missed.len()),
        body: missed.iter().take(2).map(|d| reminders::missed_row(d).0).collect::<Vec<_>>().join("\n"),
        context: String::new(),
        actions: vec![],
        sound: false,
        tone: notify::Tone::default(),
    })
}

pub fn missed_title(n: usize) -> String {
    if n == 1 { "1 missed reminder".into() } else { format!("{n} missed reminders") }
}

fn image(unread: i64) -> Option<Image> {
    let n = u32::try_from(unread.max(0)).unwrap_or(u32::MAX);
    Image::new(32, 32, icon::render(&icon::app_svg(n), 32)?)
}

#[cfg(target_os = "macos")]
fn template_images(unread: bool) -> Vec<Image> {
    // The unread dot sits just above the shortened envelope's top-right corner.
    let svg = if unread {
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18">
        <path d="M12 5H3v10h12V8M3 5l6 5 3-2.5" fill="none" stroke="black" stroke-width="1.4" stroke-linejoin="round"/>
        <circle cx="15" cy="4.5" r="1.65" fill="black"/></svg>"#
    } else {
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18">
        <rect x="3" y="5" width="12" height="10" rx="1" fill="none" stroke="black" stroke-width="1.4"/>
        <path d="m3.5 6 5.5 4.5L14.5 6" fill="none" stroke="black" stroke-width="1.4" stroke-linejoin="round"/></svg>"#
    };
    [18, 36].into_iter().filter_map(|size| Image::new(size, size, icon::render(svg, size)?)).collect()
}

/// The tray icon and badge, and what the window knows about being closed to the tray.
#[derive(Default)]
pub struct Desk {
    /// Automation: nothing reaches the desktop.
    pub inert: bool,
    tray: Option<Tray>,
    /// The number the badge shows now (None: not drawn yet, or to be drawn again).
    pub count: Option<i64>,
    pub tooltip: String,
    /// The window was closed to the tray.
    pub hidden: bool,
    /// Close to tray as the automation channel set it (else the setting).
    pub close_override: Option<bool>,
    /// What happened, newest last (the automation probe).
    pub log: Vec<String>,
    /// A notification's message waiting for its folder's list.
    pub open_when_listed: Option<String>,
    /// When the reminders were last read from the server.
    pub fetched_at: Option<Instant>,
}

impl Desk {
    pub fn new(inert: bool) -> Desk { Desk { inert, ..Default::default() } }

    pub fn note(&mut self, line: impl Into<String>) {
        self.log.push(line.into());
        let len = self.log.len();
        if len > LOG_MAX { self.log.drain(..len - LOG_MAX); }
    }

    /// Puts the icon in the tray. `wake` is called on a system thread when an event waits.
    /// A desktop without a tray only logs it: closing the window then quits.
    pub fn start(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        if self.inert { self.note("tray: inert (automation)"); return; }
        let Some(img) = image(0) else { return };
        match Tray::new_within(&Identity { name: "mdmail", id: "mdmail" }, &img, wake, TRAY_WAIT) {
            Ok(mut t) => {
                #[cfg(target_os = "macos")]
                if let Err(e) = t.set_template_icon(&template_images(false)) { self.note(format!("tray template: {e}")); }
                if let Err(e) = t.set_menu(&menu()) { self.note(format!("tray menu: {e}")); }
                self.tray = Some(t);
                self.count = None;
            }
            Err(e) => { eprintln!("no tray icon: {e}"); self.note(format!("tray: {e}")); }
        }
    }

    /// Whether there is a tray icon to come back from (automation: as if there were).
    pub fn available(&self) -> bool { self.inert || self.tray.as_ref().is_some_and(|t| t.is_shown()) }

    pub fn events(&self) -> Vec<Event> { self.tray.as_ref().map(|t| t.events()).unwrap_or_default() }

    /// The unread count on the tray icon, its tooltip and the taskbar button `hwnd`.
    pub fn set_count(&mut self, n: i64, hwnd: Option<isize>) {
        if self.count == Some(n) { return; }
        #[cfg(target_os = "macos")]
        let template_changed = self.count.map(|last| last > 0) != Some(n > 0);
        self.count = Some(n);
        self.tooltip = desktop::tooltip(n);
        self.note(format!("badge {n}"));
        if self.inert { return; }
        #[cfg(target_os = "macos")]
        crate::platform::macos::set_badge(n);
        if let Some(t) = self.tray.as_mut() {
            #[cfg(target_os = "macos")]
            if template_changed { let _ = t.set_template_icon(&template_images(n > 0)); }
            #[cfg(not(target_os = "macos"))]
            if let Some(img) = image(n) { let _ = t.set_icon(&img); }
            let _ = t.set_tooltip(&self.tooltip);
        }
        #[cfg(windows)]
        if let Some(hwnd) = hwnd {
            let px = (n > 0).then(|| icon::render(&icon::overlay_svg(u32::try_from(n).unwrap_or(u32::MAX)), 32)).flatten();
            crate::platform::win::set_overlay(hwnd, px.as_deref().map(|p| (p, 32)), &self.tooltip);
        }
        #[cfg(not(windows))]
        let _ = hwnd;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::{Activation, MailRef};

    fn act(action: &str, context: &str) -> ToastDo { toast_do(&Activation { action: action.into(), context: context.into() }) }

    #[cfg(target_os = "macos")]
    #[test]
    fn menu_bar_templates_have_two_scales_and_a_separate_unread_dot() {
        let plain = template_images(false);
        let unread = template_images(true);
        assert_eq!(plain.len(), 2);
        assert_eq!(unread.len(), 2);
        for ((plain, unread), size) in plain.iter().zip(&unread).zip([18, 36]) {
            assert_eq!((plain.width, plain.height), (size, size));
            assert_eq!((unread.width, unread.height), (plain.width, plain.width));
            assert!(unread.rgba.chunks_exact(4).all(|pixel| pixel[..3] == [0, 0, 0]));
            let scale = plain.width / 18;
            assert_eq!(plain.pixel(15 * scale, 3 * scale).unwrap()[3], 0);
            assert!(unread.pixel(15 * scale, 3 * scale).unwrap()[3] > 0);
        }
    }

    #[test]
    fn the_badge_counts_other_accounts_only_when_asked() {
        assert_eq!(badge_count(3, 5, true), 8);
        assert_eq!(badge_count(3, 5, false), 3);
        assert_eq!(badge_count(0, 0, true), 0);
        assert_eq!(badge_count(-1, 2, true), 2, "a count that went below zero is none");
        let mut d = Desk::new(true);
        d.set_count(8, None);
        d.set_count(8, None);
        assert_eq!((d.count, d.tooltip.as_str()), (Some(8), "mdmail: 8 unread messages"));
        assert_eq!(d.log, ["badge 8"], "an unchanged count is not drawn again");
    }

    #[test]
    fn toast_buttons_map_to_actions() {
        let one = notify::mail_context("e1", "inbox", "me@example.org");
        let r = MailRef { id: "e1".into(), mailbox: Some("inbox".into()), account: Some("me@example.org".into()) };
        for (button, list) in [("archive", "archive"), ("mark-read", "read!"), ("delete", "delete")] {
            assert_eq!(act(button, &one), ToastDo::Mail { r: r.clone(), action: button });
            assert_eq!(list_action(button), list);
        }
        assert_eq!(act("open", &one), ToastDo::Open(r.clone()));
        assert_eq!(act("something-new", &one), ToastDo::Open(r));
        // several messages: the Inbox, whatever was pressed
        let ToastDo::Open(inbox) = act("delete", &notify::inbox_context("me@example.org")) else { panic!() };
        assert_eq!(inbox.id, "");
        let due = |action: &str, context: &str, key: &str, owner: &str, snooze| assert_eq!(act(action, context), ToastDo::Reminder { key: key.into(), owner: owner.into(), snooze });
        due("open", "event:ev:a:123@https://s|me@example.org", "ev:a:123", "https://s|me@example.org", None);
        due("snooze-10", "event:acc~ev|2026-11-29T10:00:00:a:123@o", "acc~ev|2026-11-29T10:00:00:a:123", "o", Some(10));
        due("snooze-x", "event:k", "k", "", None);
        assert_eq!(act("delete", ""), ToastDo::Show);
        assert_eq!(act("delete", "mail:"), ToastDo::Show);
    }

    #[test]
    fn what_must_be_asked_is_not_done_from_the_notification() {
        let r = MailRef { id: "e1".into(), mailbox: None, account: None };
        let mail = |action| ToastDo::Mail { r: r.clone(), action };
        let ask = |action| ToastDo::Ask { r: r.clone(), action };
        for (confirm, how) in [(true, "trash"), (false, "permanent"), (true, "permanent")] {
            assert_eq!(ask_first(mail("delete"), confirm, false, how), ask("delete"));
            assert_eq!(ask_first(mail("archive"), confirm, false, how), mail("archive"));
            assert_eq!(ask_first(mail("mark-read"), confirm, true, how), mail("mark-read"));
        }
        assert_eq!(ask_first(mail("archive"), false, true, "trash"), ask("archive"));
        assert_eq!(ask_first(mail("delete"), false, true, "trash"), mail("delete"), "confirm before archiving says nothing of Delete");
        assert_eq!(ask_first(mail("delete"), false, false, "trash-and-read"), mail("delete"));
        assert_eq!(ask_first(ToastDo::Open(r.clone()), true, true, "permanent"), ToastDo::Open(r.clone()));
    }

    #[test]
    fn a_snooze_stays_with_the_login_that_showed_the_reminder() {
        let d = Due { key: "ev:a:1".into(), event: "ev".into(), alert: "a".into(), fire_ms: 1, start_ms: None, title: "t".into(), calendar: String::new(), task: false };
        let owner = crate::login_store::new_id();
        let n = reminder_note(&d, &owner, false, false, notify::Tone::default(), 0).unwrap();
        let ToastDo::Reminder { key, owner: from, snooze: Some(mins) } = act("snooze-5", &n.context) else { panic!("{}", n.context) };
        assert_eq!((key.as_str(), from.as_str(), mins), ("ev:a:1", owner.as_str(), 5));
        let mut other = Runner::default();
        other.owner = crate::login_store::new_id();
        assert!(!snooze_reminder(Some(&mut other), &from, &key, mins, 0), "another login's runner");
        assert!(!snooze_reminder(None, &from, &key, mins, 0));
        let mut own = Runner::default();
        own.owner = owner;
        assert!(snooze_reminder(Some(&mut own), &from, &key, mins, 0));
    }

    #[test]
    fn do_not_disturb_keeps_reminders_quiet() {
        let d = Due { key: "ev:a:1".into(), event: "ev".into(), alert: "a".into(), fire_ms: 1, start_ms: Some(60_000), title: "Team call".into(), calendar: "Work".into(), task: false };
        assert!(reminder_note(&d, "o", true, true, notify::Tone::default(), 0).is_none());
        let n = reminder_note(&d, "o", false, true, notify::Tone::Relax, 0).unwrap();
        assert_eq!((n.title.as_str(), n.body.as_str(), n.context.as_str()), ("Team call", "In 1 minute \u{b7} Work", "event:ev:a:1@o"));
        assert_eq!(n.tone, notify::Tone::Relax);
        assert!(missed_note(std::slice::from_ref(&d), true).is_none());
        assert_eq!(missed_note(&[d], false).unwrap().title, "1 missed reminder");
    }

    #[test]
    fn closing_hides_only_with_a_tray() {
        assert!(hides_on_close(true, true));
        assert!(!hides_on_close(true, false));
        assert!(!hides_on_close(false, true));
        assert_eq!(menu().iter().map(|i| i.id).collect::<Vec<_>>(), [OPEN, NEW, CHECK, QUIT]);
    }
}
