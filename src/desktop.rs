//! Desktop preferences, notification routing and update settings.
use crate::{jmap::Client, notify, platform, settings, updater};

/// Close to tray is on unless the settings say otherwise (Settings > Desktop app, U8); the old
/// app's default was off. Which default stays is the owner's call.
pub const CLOSE_TO_TRAY_DEFAULT: bool = true;

/// Settings (prefs.json keys, all per computer like Bulwark's DesktopOsSettings).
pub struct Prefs {
    pub close_to_tray: bool,
    pub start_at_login: bool,
    pub start_minimized: bool,
}

impl Prefs {
    pub fn load() -> Prefs { Prefs::of(&settings::Settings::load()) }

    pub fn of(p: &settings::Settings) -> Prefs {
        Prefs {
            close_to_tray: p.bool("desktop.closeToTray", CLOSE_TO_TRAY_DEFAULT),
            start_at_login: p.bool("desktop.startAtLogin", false),
            start_minimized: p.bool("desktop.startMinimized", false),
        }
    }
}

/// Bulwark "Start in the tray": only when started at sign-in, and only with a tray to come back from.
pub fn start_hidden_for(args: &[String], p: &Prefs, tray: bool) -> bool {
    tray && p.start_at_login && p.start_minimized && args.iter().any(|a| a == platform::AUTOSTART_ARG)
}

/// The tray's tooltip (and the overlay's description).
pub fn tooltip(unread: i64) -> String {
    match unread { 0 => "mdmail".into(), 1 => "mdmail: 1 unread message".into(), n => format!("mdmail: {n} unread messages") }
}

/// A notification may only modify mail in the login that issued it.
pub fn mail_action<'a>(client: &Client, mail: &notify::MailRef, action: &'a str) -> Result<Option<&'a str>, &'static str> {
    if !matches!(action, "archive" | "mark-read" | "delete") { return Ok(None); }
    if mail.account.as_deref().is_some_and(|x| x != crate::unified::login_of(client)) {
        return Err("That message belongs to another account. Click the notification to switch to it.");
    }
    Ok(Some(if action == "mark-read" { "read" } else { action }))
}

/// Resolve a notification's message in the active login. After a login switch
/// the old list is stale; in that case consult the server even on a cache hit.
pub fn location(c: &Client, r: &notify::MailRef, fresh: bool) -> notify::Location {
    if r.id.is_empty() { return notify::Location::Unknown; }
    if !fresh {
        if let Some(m) = crate::mail::email(&r.id) {
            if let Some(boxes) = m["mailboxIds"].as_object() {
                return notify::Location::In(boxes.iter().filter(|(_, v)| **v == true).map(|(id, _)| id.clone()).collect());
            }
        }
    }
    match c.email_mailboxes(&r.id) {
        Ok(Some(b)) => notify::Location::In(b), Ok(None) => notify::Location::Gone, Err(_) => notify::Location::Unknown,
    }
}

// ---------------- settings ----------------

fn s(v: &str) -> String { v.into() }

fn row(kind: &str, key: &str, label: &str, desc: &str) -> crate::ui_types::SettingRow {
    crate::ui_types::SettingRow { kind: s(kind), key: s(key), label: s(label), desc: s(desc), options: Default::default(), index: 0, on: false, text: s("") }
}

/// Rows of the Desktop app page and the Updates section of About (Bulwark desktop-os-settings.tsx,
/// desktop-update-settings.tsx).
pub fn settings_rows(tab: &str, p: &settings::Settings) -> Vec<crate::ui_types::SettingRow> {
    settings_rows_for(tab, p, false)
}

pub(crate) fn settings_rows_for(tab: &str, p: &settings::Settings, indexing: bool) -> Vec<crate::ui_types::SettingRow> {
    let mut out = vec![];
    let toggle = |key: &str, label: &str, desc: &str, on: bool| { let mut r = row("toggle", key, label, desc); r.on = on; r };
    match tab {
        "desktop" => {
            out.push(row("section", "", "Starting and closing", "How the app works with your computer."));
            let login = !indexing && start_at_login_shown(p);
            out.push(toggle("desktop.startAtLogin", "Start when you sign in to your computer", "The app starts by itself when you sign in.", login));
            out.push(toggle("desktop.startMinimized", "Start in the tray", "No window opens at sign-in. Use the tray icon to open it.", p.bool("desktop.startMinimized", false)));
            out.push(toggle("desktop.closeToTray", "Keep running in the tray when closed", "New mail and reminders keep coming after you close the window.", p.bool("desktop.closeToTray", CLOSE_TO_TRAY_DEFAULT)));
        }
        "about" if indexing => {
            out.push(row("section", "", "Updates", "Check now, download, restart to update or install on next start."));
            out.push(toggle("desktop.autoUpdate", "Check for updates automatically", "", true));
        }
        "about" => out.extend(about_rows(updater::enabled(), p)),
        _ => {}
    }
    out
}

/// What "Start when you sign in" shows: whether mdmail really starts at sign-in (the Run value
/// is there, starts this program and Task Manager has not turned it off), so a value removed or
/// left pointing elsewhere shows off; turning it on writes it again. The setting as saved in a
/// test or automation run, and outside the default profile (they never register).
pub fn start_at_login_shown(p: &settings::Settings) -> bool {
    let saved = p.bool("desktop.startAtLogin", false);
    if cfg!(test) || crate::automation::enabled() || !crate::profile::is_default(crate::profile::current()) { return saved; }
    platform::autostart_active()
}

/// The Updates section of About; outside the default profile only a note (see `updater::enabled`).
fn about_rows(enabled: bool, p: &settings::Settings) -> Vec<crate::ui_types::SettingRow> {
    let mut out = vec![];
    let toggle = |key: &str, label: &str, desc: &str, on: bool| { let mut r = row("toggle", key, label, desc); r.on = on; r };
    if !enabled {
        out.push(row("section", "", "Updates", "This profile does not update mdmail. The default profile checks for updates and installs them."));
        return out;
    }
    out.push(row("section", "", "Updates", ""));
    #[cfg(windows)]
    windows_update_rows(&mut out);
    #[cfg(unix)]
    {
        let (button, label, status) = updater::about();
        let mut r = row("button", button, "Updates", &format!("mdmail {} · {status}", updater::VERSION));
        r.text = s(label);
        out.push(r);
    }
    let update_help = if cfg!(windows) {
        "Checks every few hours and downloads new versions in the background. Nothing installs until you say so."
    } else {
        "Checks at launch and every few hours. Choose an available update to download and install it."
    };
    out.push(toggle("desktop.autoUpdate", "Check for updates automatically", update_help, p.bool("desktop.autoUpdate", true)));
    out
}

#[cfg(windows)]
fn windows_update_rows(out: &mut Vec<crate::ui_types::SettingRow>) {
    let st = updater::state();
    let kind = updater::current_kind();
    let (label, button) = match st.status {
        updater::Status::Ready => ("Restart to update", "desktop.update.restart"),
        updater::Status::Available if !matches!(kind, updater::Kind::Dev) => ("Download", "desktop.update.download"),
        _ => ("Check now", "desktop.update.check"),
    };
    let ready = st.status == updater::Status::Ready;
    let approved = ready && updater::Pending::load().is_some_and(|p| p.approved);
    let status = if approved {
        format!("Version {} will install the next time you start mdmail.", st.target)
    } else {
        updater::status_text(&st, kind)
    };
    let mut r = row("button", button, "Updates", &format!("mdmail {} · {status}", updater::VERSION));
    r.text = s(label);
    out.push(r);
    if ready && !approved {
        let mut later = row("button", "desktop.update.later", "Install on next start", "");
        later.text = s("Install next time");
        out.push(later);
    }
}

/// After a desktop setting changed. `by_user`: the user flipped its toggle on the Settings page
/// (only then may Start at login undo a Startup apps "off"); false for an import or a reset.
pub fn setting_changed(key: &str, on: bool, by_user: bool) -> Result<(), String> {
    match key {
        "desktop.startAtLogin" => {
            let plan = platform::autostart_plan(on, &platform::launcher_path());
            platform::apply_autostart(&plan, by_user)?;
        }
        "desktop.autoUpdate" if on => updater::check(false),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_start_only_at_login_with_tray() {
        let p = Prefs { close_to_tray: false, start_at_login: true, start_minimized: true };
        let at_login = vec!["mdmail".to_string(), "--autostart".to_string()];
        assert!(start_hidden_for(&at_login, &p, true));
        // started by hand: the window opens
        assert!(!start_hidden_for(&["mdmail".to_string()], &p, true));
        // no tray to come back from (or automation): the window opens
        assert!(!start_hidden_for(&at_login, &p, false));
        assert!(!start_hidden_for(&at_login, &Prefs { start_minimized: false, ..p }, true));
        assert!(!start_hidden_for(&at_login, &Prefs { start_at_login: false, close_to_tray: false, start_minimized: true }, true));
    }

    #[test]
    fn close_to_tray_is_on_until_said_otherwise() {
        let of = |m: serde_json::Map<String, serde_json::Value>| Prefs::of(&settings::Settings::with_prefs(m)).close_to_tray;
        assert!(of(Default::default()));
        assert!(!of([("desktop.closeToTray".to_string(), serde_json::json!(false))].into_iter().collect()));
    }

    #[test]
    fn tooltips() {
        assert_eq!(tooltip(0), "mdmail");
        assert_eq!(tooltip(1), "mdmail: 1 unread message");
        assert_eq!(tooltip(5), "mdmail: 5 unread messages");
    }

    #[test]
    fn desktop_rows() {
        let mut m = serde_json::Map::new();
        let p = settings::Settings::with_prefs(m.clone());
        let keys: Vec<String> = settings_rows("desktop", &p).iter().map(|r| r.key.to_string()).collect();
        // "Start in the tray" keeps its position while start at sign-in is off.
        assert_eq!(keys, ["", "desktop.startAtLogin", "desktop.startMinimized", "desktop.closeToTray"]);
        m.insert("desktop.startAtLogin".into(), serde_json::json!(true));
        let p = settings::Settings::with_prefs(m);
        let keys: Vec<String> = settings_rows("desktop", &p).iter().map(|r| r.key.to_string()).collect();
        assert_eq!(keys, ["", "desktop.startAtLogin", "desktop.startMinimized", "desktop.closeToTray"]);
        let about: Vec<String> = about_rows(true, &p).iter().map(|r| r.key.to_string()).collect();
        assert_eq!(about, ["", "desktop.update.check", "desktop.autoUpdate"]);
        // another profile does not update: a note, no buttons or toggles
        let about: Vec<String> = about_rows(false, &p).iter().map(|r| r.key.to_string()).collect();
        assert_eq!(about, [""]);
        // (a test process runs under a throwaway profile)
        assert_eq!(settings_rows("about", &p).len(), 1);
    }
}
