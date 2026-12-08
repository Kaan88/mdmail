//! Settings search uses row descriptions and destinations, without opening pages or reading
//! their live data. Lists of user-created objects are represented by the controls that manage them.

use crate::{settings::{self, Settings}, ui_types::SettingRow};
use std::sync::OnceLock;

struct PageEntry {
    id: &'static str,
    rows: Vec<SettingRow>,
}

fn index() -> &'static [PageEntry] {
    static INDEX: OnceLock<Vec<PageEntry>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let prefs = Settings::with_prefs(Default::default());
        settings::PAGES.iter().map(|page| {
            PageEntry { id: page.id, rows: prefs.index_rows(page) }
        }).collect()
    })
}

// These headings are also destinations for fields that require a live account, a capability,
// or an open editor. Keep the field aliases here so search can route before any of them are drawn.
fn extra(page: &str) -> &'static [(&'static str, &'static str)] {
    match page {
        "account" => &[
            ("Signed-in accounts", "sign in again add account switch account repair remove sign out recover drafts"),
            ("Account", "storage usage quota"),
            ("All mail", "All mail view All mail folder selection Show Hide Include Exclude Use defaults"),
        ],
        "addresses" => &[
            ("Your addresses", "identities edit address add address delete address set as primary your name email address reply-to bcc signature formatted signature plain-text version"),
            ("My other addresses", "personal addresses new address remove address"),
        ],
        "privacy" => &[
            ("Change password", "current password new password confirm new password verification code"),
            ("Two-step sign-in", "two-factor 2FA TOTP authenticator verification code secret key setup link copy link"),
            ("App passwords", "application passwords app name expires allowed IPs create app password revoke"),
            ("API keys", "key name expires allowed IPs create API key revoke"),
            ("Encryption at rest", "encryption algorithm encrypt new emails on upload allow spam training before encrypting emails turn on encryption turn off encryption"),
            ("Public keys", "S/MIME PGP public key name add public key delete key use for encryption"),
            ("Masked addresses", "edit copy enable disable delete masked address description save description"),
            ("Create masked address", "new masked address website (optional) description (optional) refresh"),
        ],
        "rules" => &[
            ("Out of office", "vacation automatic reply reply to from (optional) until (optional) out-of-office template template preview fill the subject and message use template"),
            ("Message", "subject message HTML unsaved message save message discard edits"),
            ("Forward while away", "forward messages forward to save forwarding keep in inbox"),
            ("Filters", "rules new filter add filter edit filter reload retry apply filter to matching messages cancel preview add condition remove condition add action remove action move up move down check inbox delete filter"),
            ("Script", "Sieve active script edit the mail filter script"),
            ("Filter options", "enable filter condition action match field comparison header name value folder saved tag keyword keep a copy rejection message stop processing include spam active from active through save filter run on existing mail saved filter"),
        ],
        "folders" => &[
            ("Email tags", "new tag tag name rename tag colour color delete tag"),
            ("Your folders", "new folder create rename delete folder folder subscription counter folder message count folder icon"),
            ("Standard folder roles", "inbox drafts sent trash archive spam junk"),
        ],
        "retention" => &[("Recover deleted items", "restore recoverable messages deleted mail")],
        "calendar" => &[("Calendars", "new calendar create calendar name colour show in calendar default calendar set as default delete calendar")],
        "contacts" => &[("Address books", "new address book create address book name default address book set as default delete address book")],
        "ai" => &[
            ("Connections", "show save API key test connection base URL endpoint local Claude connections menu"),
            ("Assistant memory", "memory & history saved note delete note"),
            ("Chat history", "view transcript saved chat"),
        ],
        _ => &[],
    }
}

fn contains(text: &str, q: &str) -> bool { text.to_lowercase().contains(q) }

pub(super) fn page_hit(id: &str, label: &str, q: &str) -> bool {
    contains(label, q)
        || (q.len() > 1 && settings::page_def(id).is_some_and(|page| {
            page.aliases.iter().any(|alias| contains(&alias.replace('_', " "), q))
        }))
        || (q.len() > 1 && match id {
            "account" => contains("Account & addresses", q),
            "privacy" => contains("Privacy & security; Password & sign-in", q),
            "rules" => contains("Filters & out of office", q),
            "sync" | "backup" => contains("About & backup; Backup & reset", q),
            _ => false,
        })
}

pub(super) fn row_hit(row: &SettingRow, q: &str) -> bool {
    [&row.label, &row.desc].into_iter().chain(&row.options)
        .chain(matches!(row.kind.as_str(), "button" | "value").then_some(&row.text))
        .any(|text| contains(text, q))
        || row_aliases(&row.key).iter().any(|alias| contains(alias, q))
}

fn row_aliases(key: &str) -> &'static [&'static str] {
    match key {
        "theme" => &["Light or dark"],
        "hoverActionsMode" => &["Hover and swipe actions", "Message row hover actions"],
        "notificationSoundChoice" => &["Tone"],
        "desktop.notificationsEnabled" => &["Turn on for this device", "This PC"],
        "filenameSpaceReplacement" => &["Spaces"],
        "ai.effort" => &["Effort"],
        "senderFavicons" => &["Sender pictures from the web"],
        "showAvatarsInJunk" => &["Show avatars in Spam"],
        "tintListRowsByTag" => &["Tint list rows by tag color"],
        "calendarTintedEvents" => &["Light event colors"],
        "calendarDayEndHour" => &["Visible hours"],
        "admin.key" => &["Stalwart admin key", "admin access token"],
        key if super::ai::key_test(key).is_some() => &["Test connection"],
        key if matches!(super::ai::conn_field(key), Some((_, "base"))) => &["Base URL", "Endpoint"],
        key if key.starts_with("folder.subscribe:") => &["Subscription"],
        key if key.starts_with("folder.counter:") => &["Counter"],
        _ => &[],
    }
}

pub(super) fn page_has_rows(id: &str, q: &str, store: bool) -> bool {
    sections(id, q).next().is_some() || index().iter().find(|page| page.id == id).is_some_and(|page| page.rows.iter().any(|row| {
        (store || !(row.key == "admin.key" || row.label == "Stalwart admin" || row.key.starts_with("deviceSync.")))
            && row_hit(row, q)
    }))
}

pub(super) fn sections<'a>(id: &str, q: &'a str) -> impl Iterator<Item = &'static str> + 'a {
    extra(id).iter().filter(move |(heading, terms)| contains(heading, q) || contains(terms, q))
        .map(|&(heading, _)| heading)
}

// The reason doubles as enabled help, so switching a parent does not change row height.
pub(super) fn dependency(key: &str) -> Option<(&'static str, &'static str)> {
    use crate::notify::{DEVICE_KEY, PREVIEW_KEY, TONE_KEY};
    Some(match key {
        "desktop.startMinimized" => ("desktop.startAtLogin", "Available when the app starts at sign-in."),
        "calendarDayStartHour" | "calendarDayEndHour" => ("calendarLimitHours", "Available when Limit visible hours is on."),
        key if key.starts_with("workday:") => ("calendarHideNonWorkingDays", "Available when Hide non-working days is on."),
        "showTasksOnCalendar" => ("enableCalendarTasks", "Available when Tasks is on."),
        "signaturePosition" => ("signatureReplyForwardEnabled", "Available when signatures on replies and forwards are on."),
        "signatureSeparatorEnabled" => ("signature", "Available when signatures are on."),
        "replyIdentityMatch" => ("autoSelectReplyIdentity", "Available when you reply from the receiving address."),
        "unifiedCrossAccount" | "tintListRowsByAccount" | "all-mail:all:" => ("enableUnifiedMailbox", "Available when Unified mailbox is on."),
        key if key.starts_with("all-mail:") => ("all-mail:all:", "Available when All mail view is shown."),
        "server.vacation.forwardKeep" => ("server.vacation.forwardEnabled", "Available when Forward messages is on."),
        "unreadBadgeAllAccounts" => ("faviconUnreadBadge", "Available when the taskbar unread count is on."),
        "emailNotificationSound" | "pushNotifyInboxOnly" => ("emailNotificationsEnabled", "Available when mail notifications are on."),
        "calendarNotificationSound" => ("calendarNotificationsEnabled", "Available when event notifications are on."),
        "doNotDisturb" | "emailNotificationsEnabled" | "calendarNotificationsEnabled"
        | "faviconUnreadBadge" | "toastDuration" | TONE_KEY | PREVIEW_KEY => (DEVICE_KEY, "Available when notifications are on for this device."),
        "mvUnreadSectionSize" => ("mvInboxType", "Available when Inbox type is Unread first."),
        "hoverActionsCorner" => ("hoverActionsMode", "Available when actions float in a corner."),
        "accentCustom" => ("accent", "Available when you choose a custom accent colour."),
        key if key.starts_with("deviceSync.") && !matches!(key, "deviceSync.enabled" | "deviceSync.status") =>
            ("deviceSync.enabled", "Available when Sync between devices is on."),
        _ => return None,
    })
}

pub(super) fn parent_off(rows: &[SettingRow], parent: &str) -> bool {
    let on = |key| rows.iter().find(|row| row.key == key).is_none_or(|row| row.on);
    if parent == "signature" { return !on("signatureNewMailEnabled") && !on("signatureReplyForwardEnabled"); }
    let Some(row) = rows.iter().find(|row| row.key == parent) else { return false };
    let enabled = match parent {
        "mvInboxType" | "hoverActionsMode" => row.index == 1,
        "all-mail:all:" => row.text == "Hide",
        "accent" => row.options.get(row.index as usize).is_some_and(|label| label == "Custom colour"),
        _ => row.on,
    };
    !enabled || dependency(parent).is_some_and(|(ancestor, _)| parent_off(rows, ancestor))
}

pub(super) fn deep_link(key: &str) -> Option<(&'static str, String)> {
    let fixed = match key {
        "all-mail:all:" => Some(("account", "All mail view")),
        "externalContentPolicy" => Some(("reading", "Remote content")),
        "trustedSenders" | "trustedSendersText" => Some(("reading", "Trusted senders")),
        "recover-deleted-items" => Some(("retention", "Recover deleted items")),
        _ => None,
    };
    if let Some((page, label)) = fixed { return Some((page, label.into())); }
    if key.is_empty() { return None; }
    index().iter().find_map(|page| {
        page.rows.iter().find(|row| row.key == key).map(|row| (page.id, row.label.clone()))
    })
}

pub(super) fn scope(prefs: &Settings, id: &str, email: &str, accounts_only: bool) -> String {
    if accounts_only { return "This device".into(); }
    if account_page(id) {
        return if email.is_empty() { "This account".into() } else { format!("Account: {email}") };
    }
    let section = match id {
        "general" | "appearance" | "accessibility" => "preferences",
        "reading" | "composing" | "message_list" | "files" | "retention" => "mail",
        "calendar" => "calendar",
        "ai" => "assistant",
        _ => return "This device".into(),
    };
    if synced(prefs, section) {
        "Synced".into()
    } else {
        "This device".into()
    }
}

pub(super) fn account_page(id: &str) -> bool { matches!(id, "addresses" | "privacy" | "folders" | "rules") }

fn synced(prefs: &Settings, section: &str) -> bool {
    prefs.bool(crate::device_sync::ENABLED, false) && !prefs.bool(&format!("deviceSync.only.{section}"), false)
}

// Exceptions to the page scope on pages that mix app preferences and account controls.
pub(super) fn row_scope(prefs: &Settings, tab: &str, row: &SettingRow) -> Option<&'static str> {
    match (tab, row.key.as_str()) {
        ("privacy", "admin.key") | ("general", "desktop.startAtLogin" | "desktop.startMinimized") => Some("This device"),
        ("general", key) if key.starts_with("mailapp.") => Some("This device"),
        ("retention", key) if key.starts_with("server.restore:") => Some("This account"),
        ("reading", "trusted.bookText") => Some("This account"),
        ("reading", "trustedSenders") => Some("This device"),
        ("addresses", "subAddressDelimiter" | "signaturePosition" | "signatureNewMailEnabled"
            | "signatureReplyForwardEnabled" | "signatureSeparatorEnabled" | "autoSelectReplyIdentity" | "replyIdentityMatch") =>
            Some(if synced(prefs, "preferences") { "Synced" } else { "This device" }),
        ("calendar", key) if key.starts_with("server.cal.") => Some("This account"),
        ("contacts", key) if key.starts_with("server.book.") => Some("This account"),
        ("ai", key) if key == "ai.memory" || key.starts_with("memory.") || key.starts_with("chat.") =>
            Some(if synced(prefs, "history") { "Synced for this account" } else { "This account on this device" }),
        ("ai", key) if super::ai::conn_field(key).is_some_and(|(_, field)| field == "path") => Some("This device"),
        ("ai", key) if super::ai::key_test(key).is_some() =>
            Some(if synced(prefs, "keys") { "Synced" } else { "This device" }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_copy_uses_plain_platform_neutral_wording() {
        let mut copy = Vec::new();
        for page in index() {
            copy.push((page.id, super::super::subtitle(page.id)));
            for row in &page.rows {
                assert!(!["Tone", "Spaces", "Counter", "Subscription", "Effort"].contains(&row.label.as_str()),
                    "{}: vague label {}", page.id, row.label);
                copy.extend([row.label.as_str(), &row.desc, &row.text].into_iter()
                    .chain(row.options.iter().map(String::as_str)).map(|text| (page.id, text)));
            }
        }
        for (page, text) in copy {
            let text = text.replace("Windows 11", "").replace("Windows Default apps", "").replace("Open Windows settings", "").replace("Windows Credential Manager", "").replace("Windows spell checker", "");
            let words: Vec<_> = text.split(|c: char| !c.is_alphanumeric()).collect();
            assert!(!words.iter().any(|w| ["PC", "Windows", "Bulwark"].iter().any(|bad| w.eq_ignore_ascii_case(bad))),
                "{page}: {text}");
            assert!(!text.to_lowercase().contains(concat!("not built", " yet")), "{page}: {text}");
        }
    }
}
