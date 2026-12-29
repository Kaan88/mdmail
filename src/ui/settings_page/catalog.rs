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
        settings::page::ACCOUNT => &[
            ("Signed-in accounts", "sign in again add account repair remove sign out log out logout log off sign off"),
            // its own section, shown only while drafts of a removed account wait
            ("Recover drafts", "recover drafts restore drafts removed account"),
            ("Account", "storage usage quota"),
            ("Lists in the sidebar", "all mail show hide unified unread unified starred"),
            (super::account::FOLDERS, "all mail folder selection include exclude use defaults find a folder"),
            ("Your addresses", "identities edit address add address delete address set as primary your name email address reply-to bcc signature formatted signature plain-text version reply-only replies only"),
            ("My other addresses", "personal addresses new address remove address"),
        ],
        settings::page::SECURITY => &[
            ("Sign-in", "how you sign in sign in again single sign-on browser login sign-in method"),
            ("Your own sign-in client", "client id client secret clear the saved secret save sign-in client oauth redirect address full access"),
            ("Change password", "current password new password confirm new password verification code change password"),
            ("Two-step sign-in", "two-factor 2FA TOTP authenticator verification code secret key QR code scan setup link copy link two-step MFA OTP one-time code"),
            ("Use your mail in other apps", "mail apps IMAP SMTP CalDAV CardDAV WebDAV server host hostname port user name username incoming outgoing Thunderbird Apple Mail Outlook phone mail app setup copy"),
            ("App passwords", "application passwords new app password app name expires allowed IPs allowed IP addresses create app password revoke"),
            ("API keys", "new api key key name expires allowed IPs allowed IP addresses create API key revoke"),
            ("Encryption at rest", "encrypt new emails on upload allow spam training before encrypting emails turn on encryption turn off encryption"),
            ("Public keys", "S/MIME PGP public key name add public key delete key use for encryption smime OpenPGP certificate"),
            ("S/MIME key", "smime S/MIME certificate private key import encrypted mail decrypt remove key keychain"),
            // Refresh shows under the list when it can't load; with the list, its row matches by its own text
            ("Masked addresses", "edit copy enable disable delete masked address description save description not available not allowed refresh"),
            ("Create masked address", "new masked address website (optional) domain description (optional)"),
        ],
        settings::page::VACATION => &[
            ("Out of office", "vacation autoreply away holiday auto-reply automatic reply reply to from (optional) until (optional)"),
            // the template picker sits in Message (Template preview is left out: only the demo draws it)
            ("Message", "subject message HTML unsaved message save message discard edits out-of-office template fill the subject and message use template save message and turn on save message and turn off"),
            ("Message", "reply preview show preview hide preview"),
            ("Forward while away", "forward messages forward to save forwarding discard forwarding keep in inbox"),
        ],
        settings::page::FILTERS => &[
            ("Filters", "rules new filter add filter edit filter reload retry apply filter to matching messages cancel preview add condition remove condition add action remove action move up move down check inbox delete filter show each filter's conditions and actions drag reorder move above it"),
            // a filter's options are in its editor: with none open, they lead to the list to open one
            ("Filters", FILTER_OPTIONS),
            ("Filter options", FILTER_OPTIONS),
            ("Server rules", "rules kept on the server Outlook read-only"),
            ("Script", "Sieve active script edit the mail filter script"),
        ],
        settings::page::FOLDERS => &[
            ("Email tags", "new tag tag name rename tag colour color delete tag custom hex swatches palette find unrecognised tags unrecognized scan messages add tag"),
            ("Your folders", "new folder create rename delete folder folder subscription counter folder message count folder icon move folder parent new subfolder place inside"),
            ("Standard folder roles", "inbox drafts sent trash archive spam junk"),
        ],
        settings::page::COMPOSING => &[("Email templates", "templates new template edit template delete template save template placeholders favourite Bulwark")],
        settings::page::RECOVERY => &[("Recoverable items", "recover deleted items restore recoverable messages events contacts files filter scripts archive deleted mail older items load more sign in again")],
        settings::page::CALENDAR => &[
            ("Your calendars", "new calendar create calendar name colour color show in calendar default calendar set as default delete calendar default reminders timed all-day drag reorder sort order"),
            ("Views & hours", "calendar views working hours first day of week"),
            ("Invitations, birthdays & tasks", "event alerts reminder sound calendar notifications"),
            ("Use calendars in other apps (CalDAV)", "caldav server settings"),
        ],
        settings::page::CONTACTS => &[
            ("Address books", "new address book create address book name default address book set as default delete address book"),
            ("Contact categories", "rename category remove category keywords categories"),
            ("Import & export", "vcard vcf import export contacts"),
        ],
        settings::page::AI => &[
            ("Connections", "show save API key test connection base URL endpoint local Claude connections menu services gateway compatible switch off example suggestions"),
            ("Memory", "remember notes sync for this account device sync Stalwart Files excluded"),
            ("Assistant memory", "memory & history saved note delete note AI provider later chats"),
            ("Chat history", "view transcript saved chat"),
        ],
        _ => &[],
    }
}

const FILTER_OPTIONS: &str = "enable filter condition action match field comparison header name value folder saved tag keyword keep a copy rejection message stop processing include spam active from active through save filter run on existing mail saved filter where in the list suggested placement at the top at the bottom";

// Bulwark 1.22.2 `lib/settings-search.ts`: `searchWords`, `matchesAllWords`, `matchesSubResult`.

/// Scripts written without spaces between words (Han, Hiragana, Katakana, Thai): a query word
/// there can only be found inside the text, not at the start of a word.
fn no_word_breaks(word: &str) -> bool {
    word.chars().any(|c| matches!(c as u32, 0x0E00..=0x0E7F | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F))
}

/// The words of a text or query: letters and digits, lower case.
pub(crate) fn search_words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// Every word of the query starts a word of the text, in any order ("lock" finds "App lock",
/// not "Clock" or "Block"). In Chinese, Japanese and Thai a query word may sit anywhere.
pub(crate) fn matches_all_words(text: &str, q: &str) -> bool {
    let words = search_words(q);
    if words.is_empty() { return false; }
    let haystack = search_words(text);
    let flat = text.to_lowercase();
    words.iter().all(|word| if no_word_breaks(word) { flat.contains(word.as_str()) } else { haystack.iter().any(|w| w.starts_with(word.as_str())) })
}

/// Shortest one-word query that is looked for in a row's description too (Bulwark
/// `DESCRIPTION_MIN_WORD`): a short word on its own starts a word in many descriptions.
const DESCRIPTION_MIN_WORD: usize = 6;

/// One row matches when every word of the query starts a word of its name, description or
/// synonyms; a single word of up to five letters only in its name and synonyms. Words spread
/// over several rows don't count.
fn row_matches(name: &str, desc: &str, keywords: &str, q: &str) -> bool {
    let words = search_words(q);
    match words.as_slice() {
        [] => false,
        [only] if only.chars().count() < DESCRIPTION_MIN_WORD && !no_word_breaks(only) => matches_all_words(&format!("{name} {keywords}"), q),
        _ => matches_all_words(&format!("{name} {desc} {keywords}"), q),
    }
}

/// Old page ids that only keep old links working: a typed word finds the page's rows, not the
/// whole page (the old Spam page's settings are now single rows on Message list).
const LINK_ONLY_ALIASES: [&str; 1] = ["spam"];

/// A page matches by its name, its id, its aliases and earlier names (Bulwark: label, id and
/// `tabKeywords` as one text).
pub(super) fn page_hit(id: &str, label: &str, q: &str) -> bool {
    let mut text = format!("{label} {}", id.replace('_', " "));
    if let Some(page) = settings::page_def(id) {
        for alias in page.aliases.iter().filter(|alias| !LINK_ONLY_ALIASES.contains(alias)) { text.push(' '); text.push_str(&alias.replace('_', " ")); }
        for name in page.earlier_names { text.push(' '); text.push_str(name); }
    }
    matches_all_words(&text, q)
}

pub(super) fn row_hit(row: &SettingRow, q: &str) -> bool {
    // mdmail also names a row by its choices and its button text; they count as its name.
    let mut name = row.label.clone();
    for text in row.options.iter().chain(matches!(row.kind.as_str(), "button" | "value" | "account-card").then_some(&row.text)) {
        name.push(' '); name.push_str(text);
    }
    if let Some(summary) = &row.filter_summary {
        for span in summary.conditions.iter().chain(&summary.actions) {
            name.push(' ');
            name.push_str(span.text());
        }
    }
    // An account row keeps its email and server in `desc`; they name the account.
    if row.key.starts_with("accounts.remove.") { name.push(' '); name.push_str(&row.desc); }
    if row.kind == "meter" && row.label == "Storage usage" { name.push_str(" quota"); }
    row_matches(&name, &row.desc, &row_aliases(&row.key).join(" "), q)
}

fn row_aliases(key: &str) -> &'static [&'static str] {
    match key {
        "account.security" => &["Authentication", "How you sign in"],
        "settings.account" => &["Selected account"],
        "accounts.add" => &["Add another account", "Add account", "Sign in to mdmail"],
        "account.sign-out" => &["Sign out", "Log out", "Logout", "Log off", "Sign off"],
        "subAddressDelimiter" => &["Character before an address tag", "Sub-address delimiter"],
        "all-mail:all:" => &["All mail view", "Show", "Hide"],
        crate::unified::UNREAD_PREF => &["Unified unread"],
        crate::unified::STARRED_PREF => &["Unified starred"],
        "all-mail:reset:" => &["Use defaults", "All mail folder selection"],
        k if k.starts_with("all-mail:folder:") => &["Include", "Exclude"],
        "theme" => &["Light or dark", "Theme", "Theme and colour mode", "Colour mode", BW_DARK_MODE],
        "hoverActionsMode" => &["Hover actions", "Message row hover actions"],
        "notificationSoundChoice" => &["Tone", "Sounds"],
        // it also lets a reminder flash the taskbar (bounce the Dock)
        "desktop.notificationsEnabled" => &["Show notifications on this device", "Turn on for this device", "This PC", BW_TASKBAR],
        "filenameSpaceReplacement" => &["Spaces"],
        "faviconUnreadBadge" => &["Badge", "Taskbar badge", "Unread badge", "taskbar"],
        crate::notify::PREVIEW_KEY => &["Previews", "Preview"],
        // Writing held these two before Proofreading was split off (Bulwark names the section Proofreading)
        "spellCheck" | "writingLanguage" => &["Writing", "Spell check", "Spelling", "Proofreading"],
        "ai.effort" => &["Effort"],
        "senderFavicons" => &["Sender pictures from the web", "logos", "BIMI", "DNS", "favicon"],
        // short technical words that were only in the description (the matcher skips descriptions for one short word)
        "contacts.import" => &["vCard", "VCF"],
        "contacts.export" => &["vCard", "VCF"],
        "emailNotificationSound" | "calendarNotificationSound" => &["Audio", "Beep", "Chime", "Sounds"],
        // Replying held the signature rows before Signatures was split off (round 3)
        "signatureSeparatorEnabled" => &["RFC", "dashes", "separator", "Replying"],
        "signatureReplyForwardEnabled" | "signaturePosition" => &["Replying"],
        "placeholderWarningEnabled" => &["TODO", "TBD", WARNINGS],
        "singleKeyShortcuts" => &["Ctrl", "Alt", "hotkeys"],
        "sendDelaySeconds" => &["Undo", WARNINGS],
        "attachmentReminderEnabled" | "emptySubjectWarningEnabled" => &[WARNINGS],
        "emailAlwaysLightMode" => &["Light background for messages"],
        crate::settings::MESSAGE_ENGINE_KEY => &["WebView2", "Servo", "Browser engine", "Rendering engine"],
        "calendarHoverPreview" => &["Event previews in the calendar"],
        "showPreview" => &["Conversations and preview lines", "Preview lines"],
        "markAsReadDelay" => &["Marking mail as read"],
        "confirmBulkDelete" => &["Asking before deleting several messages"],
        "showAvatarsInJunk" => &["Show avatars in Spam"],
        "tintListRowsByTag" => &["Tint list rows by tag color"],
        "calendarTintedEvents" => &["Light event colors"],
        "calendarDayEndHour" => &["Visible hours"],
        "defaultEventLength" => &["Event duration", "Meeting length"],
        "admin.key" => &["Stalwart admin key", "admin access token"],
        "server.sec.pw.open" => &["change password current password new password confirm new password verification code"],
        "server.sec.totp.start" | "server.sec.totp.manage" => &["two-factor 2FA TOTP authenticator verification code secret key QR code scan setup link copy link two-step MFA OTP one-time code"],
        "server.sec.app.new" => &["app name expires allowed IPs allowed IP addresses create app password revoke"],
        "server.sec.key.new" => &["key name expires allowed IPs allowed IP addresses create API key revoke"],
        "server.masked.new" => &["create masked address website domain description"],
        "backup.mail.eml" | "backup.mail.mbox" => &["Mail files", "Export all mail", "Download all mail", "Mail backup", "mbox eml export mail"],
        // its help said "Downloads a JSON file" before the 0.17 wording
        "backup.export" => &["Download settings", "Settings backup"],
        // lane 10 moved these to Accessibility; the words of their old places still find them
        "fontSize" => &["Text & layout", "Font size", "Fonts", BW_TEXT_SIZE],
        "plainTextFont" => &["Font for plain text mail", "Fonts"],
        "plainTextMode" => &["Rich text editor", "HTML compose", "Formatting"],
        "toastDuration" => &["In-app notices", "Toast duration", "Undo"],
        "showRowActionButton" => &["Row action button"],
        "unreadCountStyle" => &["Unread count style"],
        key if super::ai::key_test(key).is_some() => &["Test connection"],
        key if matches!(super::ai::conn_field(key), Some((_, "base"))) => &["Base URL", "Endpoint"],
        key if key.starts_with("folder.subscribe:") => &["Subscription"],
        key if key.starts_with("server.ident.offer:") => &["Reply-only addresses", "Replies only", "New mail"],
        "hideUnsubscribedFolders" => &["Hide from sidebar", "Unsubscribed folders", "Subscriptions"],
        key if key.starts_with("folder.counter:") => &["Counter"],
        // Bulwark's synonyms (`tabSearchEntries` `synonyms`, en locale), on the matching mdmail rows
        "desktop.closeToTray" | "desktop.startMinimized" => &[BW_TRAY],
        "desktop.startAtLogin" => &[BW_AUTOSTART],
        "mailapp.register" => &[BW_DEFAULT_APP],
        "desktop.autoUpdate" => &[BW_UPDATES, BW_VERSION],
        "doNotDisturb" => &[BW_QUIET_HOURS, BW_DO_NOT_DISTURB],
        "disableThreading" => &[BW_THREADS],
        crate::similar::KEY => &["Group similar emails", "Same sender", "Notifications", "Fold", "Stack", "Gmail"],
        crate::trust::POLICY_KEY => &["Privacy", "Privacy & security", BW_REMOTE_CONTENT, BW_BLOCK_IMAGES],
        "mailLayout" => &[BW_READING_PANE],
        "firstDayOfWeek" => &[BW_WEEK_START],
        // what empties Trash by itself; Delete action only says what deleting a message does
        "retentionTrashDays" => &[BW_EMPTY_TRASH],
        "signatureNewMailEnabled" => &[BW_SIGNATURE, "Replying"],
        // wave 3: Bulwark's own words for these rows, so a search with either finds them
        "markReadOnReply" => &["Mark read after reply", "Read after forwarding"],
        "archiveAfterReply" => &["Archive after reply", "Archive when replied", "Auto archive"],
        _ => &[],
    }
}

const WARNINGS: &str = "Warnings before sending";

// Bulwark 1.22.2 `locales/en/common.json` `uxs_structure.search` and `uxp2_settings.search`.
// The sign-out, password, two-factor, encryption and vacation synonyms are in `extra` terms.
const BW_SIGNATURE: &str = "signature email signature sign-off footer";
const BW_TEXT_SIZE: &str = "font size bigger text larger text zoom";
const BW_REMOTE_CONTENT: &str = "remote images external content tracking pixels trusted senders";
const BW_VERSION: &str = "version update about";
const BW_TRAY: &str = "tray system tray notification area background close to tray";
const BW_AUTOSTART: &str = "autostart startup start with Windows launch at login open at login run at startup";
const BW_DEFAULT_APP: &str = "default mail app default email program mailto email links";
const BW_UPDATES: &str = "updates update new version";
const BW_TASKBAR: &str = "taskbar flash blink Dock bounce attention";
const BW_QUIET_HOURS: &str = "do not disturb silent mute";
const BW_THREADS: &str = "threads thread conversation view conversations";
const BW_BLOCK_IMAGES: &str = "block images remote images load images external images";
const BW_DARK_MODE: &str = "dark mode light mode night mode dark theme";
const BW_READING_PANE: &str = "reading pane preview pane split view";
const BW_WEEK_START: &str = "week start start of week Monday Sunday";
const BW_EMPTY_TRASH: &str = "empty trash trash bin deleted items";
const BW_DO_NOT_DISTURB: &str = "mute silence";

/// Backup & sync's sections that hold device sync alone: without a settings store (the demo)
/// they are not shown, with their rows.
pub(super) const DEVICE_SYNC_SECTIONS: [&str; 2] = ["Devices", "This device only"];

pub(super) fn page_has_rows(id: &str, q: &str, store: bool) -> bool {
    sections(id, q).next().is_some() || index().iter().find(|page| page.id == id).is_some_and(|page| page.rows.iter().any(|row| {
        (store || !(row.key == "admin.key" || row.label == "Stalwart admin" || row.key.starts_with("deviceSync.")
            || (row.kind == "section" && DEVICE_SYNC_SECTIONS.contains(&row.label.as_str()))))
            && row_hit(row, q)
    }))
}

pub(super) fn sections<'a>(id: &str, q: &'a str) -> impl Iterator<Item = &'static str> + 'a {
    extra(id).iter().filter(move |(heading, terms)| row_matches(heading, "", terms, q))
        .map(|&(heading, _)| heading)
}

/// The setting row `key` depends on, and why it is unavailable while that is off (shown only
/// then: `Page::load`).
pub(super) fn dependency(key: &str) -> Option<(&'static str, &'static str)> {
    use crate::notify::{DEVICE_KEY, PREVIEW_KEY};
    Some(match key {
        "desktop.startMinimized" => ("desktop.startAtLogin", "Available when the app starts at sign-in."),
        "calendarDayEndHour" => ("calendarLimitHours", "Available when Limit visible hours is on."),
        "showTasksOnCalendar" => ("enableCalendarTasks", "Available when Tasks is on."),
        "signaturePosition" => ("signatureReplyForwardEnabled", "Available when signatures on replies and forwards are on."),
        "signatureSeparatorEnabled" => ("signature", "Available when signatures are on."),
        "replyIdentityMatch" => ("autoSelectReplyIdentity", "Available when you reply from the receiving address."),
        "unifiedCrossAccount" | "tintListRowsByAccount" | "all-mail:all:" | crate::unified::UNREAD_PREF
        | crate::unified::STARRED_PREF => ("enableUnifiedMailbox", "Available when Unified mailbox is on."),
        key if key.starts_with("all-mail:") || key == super::account::FOLDER_ACCOUNT => ("enableUnifiedMailbox", "Available when Unified mailbox is on."),
        "unreadBadgeAllAccounts" => ("faviconUnreadBadge", "Available when the taskbar unread count is on."),
        "emailNotificationSound" | "pushNotifyInboxOnly" => ("emailNotificationsEnabled", "Available when mail notifications are on."),
        "calendarNotificationSound" => ("calendarNotificationsEnabled", "Available when event notifications are on."),
        PREVIEW_KEY => (DEVICE_KEY, "Available when system notifications are on."),
        "mvUnreadSectionSize" => ("mvInboxType", "Available when Inbox type is Unread first."),
        // a group is drawn from the rows conversation grouping made (the approved mockup)
        crate::similar::KEY => ("disableThreading", "Available when Group messages by conversation is on."),
        "hoverActionsCorner" => ("hoverActionsMode", "Available when actions float in a corner."),
        "accentCustom" => ("accent", "Available when you choose a custom accent colour."),
        // the Files view draws no icon to colour while its icons are off (`files_page::row_icon`)
        "files:coloredIcons" => ("files:showIcons", "Available when Show file icons is on."),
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
        "accent" => row.options.get(row.index as usize).is_some_and(|label| label == "Custom colour"),
        _ => row.on,
    };
    !enabled || dependency(parent).is_some_and(|(ancestor, _)| parent_off(rows, ancestor))
}

pub(super) fn alias_row(page: &str) -> Option<&'static str> {
    match page {
        "admin" => Some("admin.key"),
        "retention" => Some("retentionTrashDays"),
        _ => None,
    }
}

pub(super) fn deep_link(key: &str) -> Option<(&'static str, String)> {
    let key = alias_row(key).unwrap_or(key);
    let fixed = match key {
        "all-mail:all:" => Some((settings::page::ACCOUNT, "All mail view")),
        super::YOUR_ADDRESSES => Some((settings::page::ACCOUNT, "Your addresses")),
        "externalContentPolicy" => Some((settings::page::PRIVACY, "Remote content")),
        "trustedSenders" | "trustedSendersText" => Some((settings::page::PRIVACY, "Trusted senders")),
        "calendar.link.caldav" => Some((settings::page::SECURITY, "Use your mail in other apps")),
        "calendar.link.notifications" => Some((settings::page::NOTIFICATIONS, "Calendar notifications")),
        _ => None,
    };
    if let Some((page, label)) = fixed { return Some((page, label.into())); }
    if key.is_empty() { return None; }
    index().iter().find_map(|page| {
        page.rows.iter().find(|row| row.key == key).map(|row| (page.id, row.label.clone()))
    })
}

pub(super) fn account_page(id: &str) -> bool { matches!(id, settings::page::SECURITY | settings::page::FOLDERS | settings::page::FILTERS | settings::page::VACATION | settings::page::RECOVERY | settings::page::CONTACTS | settings::page::CALENDAR) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope { Device, DeviceAccount, Synced, Account, SyncedAccount }

/// The one plain line under a settings page's title stating where its settings are usually kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StorageStatement {
    pub(super) icon: &'static str,
    pub(super) text: String,
}

impl Scope {
    pub(super) fn note(self) -> &'static str {
        match self {
            Self::Device => "Only on this computer",
            Self::DeviceAccount => "Only on this computer for this account",
            Self::Synced => "Synced across your devices",
            Self::Account => "For this account only",
            Self::SyncedAccount => "Synced for this account",
        }
    }

    pub(super) fn section_note(self) -> &'static str {
        match self {
            Self::Device => "Kept on this computer.",
            Self::DeviceAccount => "Kept on this computer for this account.",
            Self::Synced => "Synced across your devices.",
            Self::Account => "Saved with your account.",
            Self::SyncedAccount => "Synced for this account.",
        }
    }

    pub(super) fn page_statement(self) -> StorageStatement {
        match self {
            Self::Device => StorageStatement {
                icon: crate::ui::icons::MONITOR,
                text: "Kept on this computer.".into(),
            },
            Self::DeviceAccount => StorageStatement {
                icon: crate::ui::icons::MONITOR,
                text: "Kept on this computer for this account.".into(),
            },
            Self::Synced | Self::SyncedAccount => StorageStatement {
                icon: crate::ui::icons::CLOUD,
                text: "Saved with your account, synced to your devices.".into(),
            },
            Self::Account => StorageStatement {
                icon: crate::ui::icons::CLOUD,
                text: "Saved with your account.".into(),
            },
        }
    }
}

pub(super) struct Scopes<'a> {
    prefs: &'a Settings,
    inbox: bool,
    multiple_accounts: bool,
    /// Key sync can run: a sync passphrase exists on this device and the last sync used it.
    keys_ready: bool,
}

impl<'a> Scopes<'a> {
    pub(super) fn new(prefs: &'a Settings, inbox_supported: bool, multiple_accounts: bool) -> Self {
        let inbox = inbox_supported && !prefs.bool(crate::settings_sync::DISABLED_KEY, false)
            && !prefs.bool(crate::settings_sync::FILES_MIGRATED, false);
        Self { prefs, inbox, multiple_accounts, keys_ready: crate::device_sync::keys_ready() }
    }

    #[cfg(test)]
    fn keys_ready(mut self, ready: bool) -> Self { self.keys_ready = ready; self }

    pub(super) fn files(&self, section: &str) -> bool {
        self.prefs.bool(crate::device_sync::ENABLED, false)
            && !self.prefs.bool(&format!("deviceSync.only.{section}"), false)
    }

    pub(super) fn section_excluded(&self, section: &str) -> bool {
        self.prefs.bool(&format!("deviceSync.only.{section}"), false)
    }

    pub(super) fn sync_account_label(&self, viewed_login: Option<&str>, viewed_email: &str) -> Option<String> {
        let selected = self.prefs.str(crate::device_sync::ACCOUNT, "");
        let selected = selected.trim();
        if selected.is_empty() {
            return None;
        }
        if let Some(viewed) = viewed_login {
            if viewed == selected {
                return None;
            }
        }
        let label = crate::device_sync::account_choices()
            .into_iter()
            .find(|(key, _)| key == selected)
            .map(|(_, label)| label)
            .unwrap_or_else(|| selected.to_owned());
        if viewed_login.is_none() && !viewed_email.is_empty() && label == viewed_email {
            return None;
        }
        Some(label)
    }

    pub(super) fn ai_memory_statement(&self, viewed_login: Option<&str>, viewed_email: &str) -> StorageStatement {
        let text = if self.section_excluded("history") {
            "Kept on this computer. Excluded from Device sync on this device.".into()
        } else if let Some(sync_account) = self.sync_account_label(viewed_login, viewed_email) {
            if self.files("history") {
                format!("Kept on this computer. Also synced through {sync_account}’s Stalwart Files.")
            } else {
                format!("Kept on this computer. Also synced through {sync_account}’s Stalwart Files when Device sync is on.")
            }
        } else {
            "Kept on this computer. Also synced through your account’s Stalwart Files when Device sync is on.".into()
        };
        StorageStatement { icon: crate::ui::icons::MONITOR, text }
    }

    fn preference(&self, key: &str) -> bool {
        crate::device_sync::preference_section(key).is_some_and(|section| self.files(section))
            || (self.inbox && crate::settings_sync::inbox_syncs(key, self.multiple_accounts))
    }

    pub(super) fn row(&self, row: &SettingRow) -> Option<Scope> {
        use Scope::*;
        match classify_row(row) {
            StorageKind::None => None,
            StorageKind::DeviceOnly => Some(Device),
            StorageKind::ServerAccount => Some(Account),
            StorageKind::Preference { key, account } => Some(match (self.preference(key), account) {
                (true, true) => SyncedAccount,
                (true, false) => Synced,
                (false, true) => DeviceAccount,
                (false, false) => Device,
            }),
            StorageKind::PlainPreference => Some(if self.preference(&row.key) { Synced } else { Device }),
            StorageKind::AiAssistant => Some(if self.files("assistant") { Synced } else { Device }),
            StorageKind::AiKey => Some(if self.keys_ready && self.files("keys") { Synced } else { Device }),
            StorageKind::AiHistory => Some(if self.files("history") { SyncedAccount } else { DeviceAccount }),
        }
    }

    /// The most common storage on the page. A tie with device storage leaves the
    /// device-only rows marked. Other ties follow the order below.
    pub(super) fn common(&self, rows: &[SettingRow]) -> Option<Scope> {
        use Scope::*;
        let mut counts = [0; 5];
        for scope in rows.iter().filter_map(|row| self.row(row)) {
            counts[scope as usize] += 1;
        }
        [Account, SyncedAccount, Synced, DeviceAccount, Device].into_iter()
            .filter(|&scope| counts[scope as usize] > 0)
            .min_by_key(|&scope| std::cmp::Reverse(counts[scope as usize]))
    }

    /// Whether either Device sync (Stalwart Files) or Inbox settings sync is currently active.
    pub(super) fn any_sync_on(&self) -> bool {
        self.prefs.bool(crate::device_sync::ENABLED, false) || self.inbox
    }

    /// The usual storage scope for page `page_id` (used for the one-line page statement and for
    /// deciding which sections or rows differ from their page).
    pub(super) fn page_scope(&self, page_id: &str, rows: &[SettingRow]) -> Option<Scope> {
        match page_id {
            settings::page::BACKUP => Some(if self.any_sync_on() { Scope::Synced } else { Scope::Device }),
            settings::page::CALENDAR => {
                let prefs_only: Vec<&SettingRow> = rows.iter()
                    .filter(|r| !r.key.starts_with("server.cal.") && !r.key.starts_with("calset:") && !r.key.starts_with("calendar.draft.") && !r.key.starts_with("calendar.alert:"))
                    .collect();
                let mut counts = [0; 5];
                for scope in prefs_only.into_iter().filter_map(|row| self.row(row)) {
                    counts[scope as usize] += 1;
                }
                [Scope::Account, Scope::SyncedAccount, Scope::Synced, Scope::DeviceAccount, Scope::Device].into_iter()
                    .filter(|&scope| counts[scope as usize] > 0)
                    .min_by_key(|&scope| std::cmp::Reverse(counts[scope as usize]))
                    .or_else(|| self.common(rows))
            }
            settings::page::AI => Some(if self.files("assistant") { Scope::Synced } else { Scope::Device }),
            _ => self.common(rows),
        }
    }

    /// The one-line storage statement shown under the title of `page_id`, if the page stores settings.
    pub(super) fn page_statement(
        &self,
        page_id: &str,
        ai_memory_tab: bool,
        viewed_login: Option<&str>,
        viewed_email: &str,
        rows: &[SettingRow],
    ) -> Option<StorageStatement> {
        if page_id == settings::page::AI && ai_memory_tab {
            return Some(self.ai_memory_statement(viewed_login, viewed_email));
        }
        if let Some(statement) = super::small_pages::statement(page_id) { return Some(statement); }
        self.page_scope(page_id, rows).map(Scope::page_statement)
    }

    /// One-sentence note for the Folders section description naming where folder icons and
    /// counters are stored, or `None` when the page statement already covers them.
    pub(super) fn folder_appearance_note(&self, page_scope: Option<Scope>) -> Option<&'static str> {
        let synced = self.preference(crate::folders::KEY_ICONS)
            && self.preference(crate::folders::KEY_COUNT_MODES);
        let scope = if synced { Scope::SyncedAccount } else { Scope::DeviceAccount };
        if page_scope == Some(scope) || (synced && page_scope == Some(Scope::Synced)) {
            return None;
        }
        Some(if synced {
            "Folder icons and counters are synced across your devices."
        } else {
            "Folder icons and counters are kept only on this computer."
        })
    }

    /// One-sentence note for the Email tags section description naming where tag names and
    /// colours are stored, or `None` when the page statement already covers them.
    pub(super) fn tag_definitions_note(&self, page_scope: Option<Scope>) -> Option<&'static str> {
        let synced = self.preference(crate::tags::KEY);
        let scope = if synced { Scope::SyncedAccount } else { Scope::DeviceAccount };
        if page_scope == Some(scope) || (synced && page_scope == Some(Scope::Synced)) {
            return None;
        }
        Some(if synced {
            "Tag names and colours are synced across your devices."
        } else {
            "Tag names and colours are kept only on this computer."
        })
    }

    /// Splits differing storage notes into whole-section notes (keyed by stable [`section_id`],
    /// when every scoped row in a section shares one scope that differs from `page_scope`) and
    /// per-row notes (for mixed sections).
    pub(super) fn partition_notes(
        &self,
        page_id: &str,
        ai_memory_tab: bool,
        page_scope: Option<Scope>,
        rows: &[SettingRow],
    ) -> (std::collections::HashMap<String, Scope>, std::collections::HashMap<String, Scope>) {
        let mut section_notes = std::collections::HashMap::new();
        let mut row_notes = std::collections::HashMap::new();
        if page_id == settings::page::BACKUP {
            return (section_notes, row_notes);
        }
        // M7: On AI Memory & history, the page statement describes stored notes & chats (`history`),
        // while `ai.memory` ("Remember notes for later chats") syncs with `assistant` preferences.
        // Mark `ai.memory` whenever its sync state differs from history's sync state.
        if page_id == settings::page::AI && ai_memory_tab {
            let history_syncs = self.files("history");
            if let Some(toggle) = rows.iter().find(|r| r.key == "ai.memory") {
                if let Some(scope) = self.row(toggle) {
                    let toggle_syncs = matches!(scope, Scope::Synced | Scope::SyncedAccount);
                    if toggle_syncs != history_syncs {
                        row_notes.insert(toggle.key.clone(), scope);
                    }
                }
            }
            return (section_notes, row_notes);
        }
        let mut sections: Vec<(String, Vec<(String, Scope)>)> = Vec::new();
        for row in rows {
            if row.kind == "section"
                && !row.key.starts_with("calset:")
                && !row.key.starts_with("bookset:")
                && !matches!(row.key.as_str(), "contacts.bookResult" | "contacts.categoryResult" | "contacts.orderPreview" | "folders.scan.status")
            {
                sections.push((section_id(page_id, row), Vec::new()));
                continue;
            }
            let Some(scope) = self.row(row) else { continue };
            if sections.is_empty() {
                sections.push((String::new(), Vec::new()));
            }
            sections.last_mut().unwrap().1.push((row.key.clone(), scope));
        }
        for (id, items) in sections {
            if items.is_empty() { continue; }
            let first = items[0].1;
            let uniform = items.iter().all(|(_, s)| *s == first);
            if uniform && !id.is_empty() && Some(first) != page_scope {
                section_notes.insert(id, first);
            } else {
                for (key, scope) in items {
                    if Some(scope) != page_scope {
                        row_notes.insert(key, scope);
                    }
                }
            }
        }
        (section_notes, row_notes)
    }
}

/// Stable identifier for a top-level settings section so section-level storage notes survive
/// heading text renames (e.g. Account's "Your addresses" -> "Email addresses", Calendar's
/// "Calendars" -> "Your calendars", Contacts' "Address books" -> "Address books · N").
pub(super) fn section_id(page_id: &str, row: &SettingRow) -> String {
    if page_id == settings::page::ACCOUNT
        && (row.key == super::account::IDENTITIES
            || matches!(row.label.as_str(), "Your addresses" | "Email addresses"))
    {
        return super::account::IDENTITIES.into();
    }
    if page_id == settings::page::ACCOUNT
        && (row.key == super::account::DETAILS
            || row.label == "Account"
            || (row.key == "settings.account" && row.desc == "Settings of the selected account."))
    {
        return super::account::DETAILS.into();
    }
    if page_id == settings::page::CALENDAR
        && (row.key == "calendar.your-calendars"
            || row.key == "calendar.new"
            || matches!(row.label.as_str(), "Calendars" | "Your calendars")
            || row.label.starts_with("Your calendars  \u{b7}  "))
    {
        return "calendar.your-calendars".into();
    }
    if page_id == settings::page::CONTACTS
        && (row.key == "contacts.manage.newBook"
            || row.label == "Address books"
            || row.label.starts_with("Address books · "))
    {
        return "contacts.address-books".into();
    }
    if page_id == settings::page::FOLDERS {
        if row.key == super::folders::FOLDERS_HEADING
            || row.label == "Your folders"
            || row.label.starts_with("Your folders  ·  ")
        {
            return "folders.your-folders".into();
        }
        if row.key == super::folders::TAGS_HEADING
            || row.key == super::folders::NEW_TAG
            || row.label == "Email tags"
            || row.label.starts_with("Email tags  ·  ")
        {
            return "folders.email-tags".into();
        }
    }
    if !row.key.is_empty() && row.kind == "section" {
        return row.key.clone();
    }
    format!("{page_id}:{}", row.label)
}

/// Explicit storage classification for every Settings row, matching where its value is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StorageKind {
    None,
    DeviceOnly,
    ServerAccount,
    Preference { key: &'static str, account: bool },
    PlainPreference,
    AiAssistant,
    AiKey,
    AiHistory,
}

pub(super) fn classify_row(row: &SettingRow) -> StorageKind {
    use StorageKind::*;
    let key = row.key.as_str();
    if key.is_empty() {
        return None;
    }
    // Stored-item rows that are rendered as "button" or custom cards must be classified
    // BEFORE generic action/navigation buttons are excluded.
    // L9: Saved chat transcripts (`chat.view.*`, kind "button") and memory rows.
    if key.starts_with("memory.") || key.starts_with("chat.") {
        return AiHistory;
    }
    // M6: Address book and contact category cards (`contacts-item`) and inline category rename
    // write to the server (AddressBook/set, ContactCard/set).
    if key.starts_with("bookset:")
        || key.starts_with("contacts.manage.category:")
        || key == "contacts.manage.categoryName"
    {
        return ServerAccount;
    }
    // M11: Real folder rows from server_settings::rows("organize") and folders::add_folder_search_rows
    // are kind "button" (with folder.counter:* later becoming "folder-card").
    if key.starts_with("folder.icon:") {
        return Preference { key: "folderIcons", account: true };
    }
    if key.starts_with("folder.counter:") {
        return Preference { key: "folderCountModes", account: true };
    }
    if key.starts_with("folder.subscribe:")
        || key.starts_with("folder.role:")
        || key.starts_with("folders.move:")
    {
        return ServerAccount;
    }
    if matches!(row.kind.as_str(), "section" | "empty" | "meter" | "value" | "button" | "details" | "account-card")
        || key == super::account::SEARCH_FOLDERS
        || matches!(row.kind.as_str(), "vacation-template" | "vacation-preview" | "vacation-forward-save")
        || matches!(key, "settings.account" | "folders.parent" | "folders.tag.hex" | super::ai::TAB)
        || key.starts_with(super::ai::SELECT)
    {
        return None;
    }
    match key {
        crate::trustbook::TEXT_KEY => ServerAccount,
        "all-mail:all:" => Preference { key: crate::shared_mail::ALL_VIEW, account: false },
        k if k.starts_with("all-mail:") => Preference { key: crate::shared_mail::ALL_FOLDERS, account: true },
        k if k.starts_with("tag.") || k.starts_with("folders.tag.edit:") => Preference { key: "emailKeywords", account: true },
        k if k.starts_with("other-address.") => Preference { key: "myOtherAddresses", account: true },
        // Server-backed calendar cards & inline calendar edits
        k if k.starts_with("calset:")
            || k.starts_with("calendar.draft.")
            || k.starts_with("calendar.alert:") => ServerAccount,
        // the reply-only switch is a synced preference of this account, not a server setting
        k if k.starts_with("server.ident.offer:") => Preference { key: crate::identities::KEY_REPLY_ONLY, account: true },
        "server.sec.client.id" | "server.sec.client.secret" | "server.sec.client.remove-secret" => DeviceOnly,
        k if k.starts_with("server.") || k.starts_with("folder.") || row.kind == "rule" => ServerAccount,
        k if k.starts_with("files:") => Preference { key: "filesSettings", account: false },
        k if k.starts_with("workday:") => Preference { key: "calendarWorkingDays", account: false },
        k if k.starts_with("hoverAction:") => Preference { key: "hoverActions", account: false },
        // Local-only device settings (keychain, OS startup/notifications, sync switches)
        "admin.key" | "spam.showClean" | "settingsSyncDisabled" | "doNotDisturb" | "calendarViewMode" | "protocolOpenMode" => DeviceOnly,
        k if k.starts_with("desktop.") || k.starts_with("notify.") || k.starts_with("deviceSync.") => DeviceOnly,
        k if k.starts_with("ai.") => match super::ai::conn_field(k) {
            Some((_, "path")) => DeviceOnly,
            Some((_, "key")) => AiKey,
            _ => AiAssistant,
        },
        _ => PlainPreference,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_aliases_lead_to_the_corresponding_row() {
        assert!(deep_link("admin") == deep_link("admin.key"));
        assert!(deep_link("retention") == deep_link("retentionTrashDays"));
        assert!(deep_link("admin").is_some() && deep_link("retention").is_some());
    }

    #[test]
    fn short_technical_words_and_account_details_still_find_their_rows() {
        let row = |key: &str, label: &str, desc: &str| SettingRow { kind: "button".into(), key: key.into(), label: label.into(), desc: desc.into(), ..Default::default() };
        for (key, label, q) in [("contacts.import", "Import contacts", "vcf"), ("contacts.export", "Export contacts", "vcard"),
            ("senderFavicons", "Show sender logos", "bimi"), ("senderFavicons", "Show sender logos", "dns"),
            ("plainTextFont", "Plain text mail font", "fonts"), ("emailNotificationSound", "Sound for new mail", "audio")] {
            assert!(row_hit(&row(key, label, "x"), q), "{q} should find {label}");
        }
        let account = row("accounts.remove.0", "Work", "Current account · me@gmail.com · mail.example.org");
        assert!(row_hit(&account, "gmail") && row_hit(&account, "mail.ex"));
        for (key, q) in [("placeholderWarningEnabled", "warnings before sending"), ("emptySubjectWarningEnabled", "warnings"), ("theme", "colour mode"),
            ("theme", "theme and colour mode"), ("emailAlwaysLightMode", "light background"), ("calendarHoverPreview", "event previews"),
            ("showPreview", "preview lines"), ("markAsReadDelay", "marking mail as read"), ("confirmBulkDelete", "asking before deleting"),
            ("emailNotificationSound", "sounds"), ("calendarNotificationSound", "sounds"), ("notificationSoundChoice", "sounds")] {
            assert!(row_hit(&row(key, "Label", ""), q), "{q} should find {key}");
        }
        assert!(!row_hit(&row("accounts.add", "Add another account", "me@gmail.com"), "gmail"));
    }

    #[test]
    fn search_follows_bulwarks_word_prefix_rule_within_one_row() {
        // lane 12: Bulwark 1.22.2 lib/settings-search.ts matchesAllWords / matchesSubResult
        assert!(matches_all_words("Email notifications", "notif email"));
        assert!(!matches_all_words("Email notifications", "ail"));
        assert!(!matches_all_words("Block clock", "lock"));
        assert!(matches_all_words("设置 邮件", "邮"));
        assert!(search_words("").is_empty() && !matches_all_words("anything", " "));
        // a single word under six letters looks at the name and synonyms only, not the description
        assert!(!row_matches("Name", "Shown in the tray", "", "tray"));
        assert!(row_matches("Name", "Shown in the tray", "", "shown tray"));
        assert!(row_matches("Name", "Reading the address", "", "address"));
        // words spread over two rows do not count
        let page = |id: &str| index().iter().find(|p| p.id == id).unwrap();
        assert!(page_has_rows("composing", "undo send", true));
        assert!(!page_has_rows("composing", "undo spellcheck zzz", true));
        // Bulwark synonyms
        for (q, id, key) in [("dark mode", "appearance", "theme"), ("autostart", "desktop", "desktop.startAtLogin"),
            ("reading pane", "appearance", "mailLayout"), ("threads", "message_list", "disableThreading"),
            ("block images", "privacy", crate::trust::POLICY_KEY), ("do not disturb", "notifications", "doNotDisturb"),
            ("empty trash", "message_list", "retentionTrashDays"), ("zoom", "accessibility", "fontSize")] {
            assert!(page(id).rows.iter().any(|r| r.key == key && row_hit(r, q)), "{q}");
        }
        // wave 3: Bulwark's rows, on Bulwark's pages
        for (q, id, key) in [("mark read after reply", "reading", "markReadOnReply"), ("read after forwarding", "reading", "markReadOnReply"),
            ("archive after replying", "composing", "archiveAfterReply"), ("auto archive", "composing", "archiveAfterReply")] {
            assert!(page(id).rows.iter().any(|r| r.key == key && row_hit(r, q)), "{q}");
        }
        for (q, id) in [("2fa", "security"), ("logout", "account"), ("autoreply", "vacation"), ("openpgp", "security")] {
            assert!(sections(id, q).next().is_some(), "{q}");
        }
        assert!(page_hit("security", "Password & sign-in", "security"));
        assert!(!page_hit("security", "Password & sign-in", "ign"));
    }

    #[test]
    fn preference_scopes_follow_the_sync_engine_for_every_indexed_key() {
        for &(paused, _) in crate::device_sync::SECTIONS {
            let mut prefs = Settings::with_prefs(Default::default());
            prefs.prefs.insert(crate::device_sync::ENABLED.into(), serde_json::json!(true));
            prefs.prefs.insert(format!("deviceSync.only.{paused}"), serde_json::json!(true));
            let scopes = Scopes::new(&prefs, false, true);
            for page in index() {
                for row in &page.rows {
                    // The plain preference keys go directly through the engine. Composite and
                    // server-backed rows are covered by their own assertions below.
                    if row.key.is_empty() || row.key.contains(['.', ':']) || row.kind == "button" {
                        continue;
                    }
                    let Some(scope) = scopes.row(row) else { continue };
                    let section = crate::device_sync::preference_section(&row.key);
                    let expected = if section.is_some_and(|section| section != paused) { Scope::Synced } else { Scope::Device };
                    assert_eq!(scope, expected, "{} / {} with {paused} paused", page.id, row.key);
                }
            }
        }
    }

    #[test]
    fn actions_do_not_claim_a_scope_or_make_a_page_mixed() {
        let prefs = Settings::with_prefs(Default::default());
        let scopes = Scopes::new(&prefs, true, false);
        for key in ["a11y.reset", "backup.import", "backup.reset", "contacts.import", "contacts.export"] {
            let action = SettingRow { key: key.into(), kind: "button".into(), ..SettingRow::default() };
            assert_eq!(scopes.row(&action), None, "{key}");
            let toggle = SettingRow { key: "emailNotificationsEnabled".into(), kind: "toggle".into(), ..SettingRow::default() };
            assert_eq!(scopes.common(&[toggle, action]), Some(Scope::Synced));
        }
    }

    #[test]
    fn api_key_rows_say_synced_only_when_key_sync_can_run() {
        let prefs = Settings::with_prefs(serde_json::json!({"deviceSync.enabled": true}).as_object().unwrap().clone());
        let row = |key: &str| SettingRow { key: key.into(), kind: "password".into(), ..SettingRow::default() };
        let key = row("ai.c.openai.key");
        let model = row("ai.c.openai.model");
        let before = Scopes::new(&prefs, false, false).keys_ready(false);
        assert_eq!(before.row(&key), Some(Scope::Device), "no passphrase yet");
        assert_eq!(before.row(&model), Some(Scope::Synced), "the connection itself syncs");
        assert_eq!(Scopes::new(&prefs, false, false).keys_ready(true).row(&key), Some(Scope::Synced));
        let paused = Settings::with_prefs(serde_json::json!({"deviceSync.enabled": true, "deviceSync.only.keys": true}).as_object().unwrap().clone());
        assert_eq!(Scopes::new(&paused, false, false).keys_ready(true).row(&key), Some(Scope::Device));
    }

    #[test]
    fn scopes_distinguish_inbox_sync_files_sync_and_server_rows() {
        let prefs = |object: serde_json::Value| Settings::with_prefs(object.as_object().unwrap().clone());
        let row = |key: &str| SettingRow { key: key.into(), kind: "toggle".into(), ..SettingRow::default() };
        let empty = prefs(serde_json::json!({}));
        let inbox = Scopes::new(&empty, true, false);
        assert_eq!(inbox.row(&row("markAsReadDelay")), Some(Scope::Synced));
        assert_eq!(inbox.row(&row("emailNotificationsEnabled")), Some(Scope::Synced));
        assert_eq!(inbox.row(&row(crate::trust::TRUSTED_KEY)), Some(Scope::Device));
        assert_eq!(inbox.row(&row(crate::trustbook::TEXT_KEY)), Some(Scope::Account));
        assert_eq!(Scopes::new(&empty, true, true).row(&row("enableUnifiedMailbox")), Some(Scope::Device));
        for blocked in [serde_json::json!({"settingsSyncDisabled": true}), serde_json::json!({"deviceSync.migrated": true})] {
            assert_eq!(Scopes::new(&prefs(blocked), true, false).row(&row("markAsReadDelay")), Some(Scope::Device));
        }
        let file_prefs = prefs(serde_json::json!({"deviceSync.enabled": true, "deviceSync.only.calendar": true}));
        let files = Scopes::new(&file_prefs, false, false);
        assert_eq!(files.row(&row("markAsReadDelay")), Some(Scope::Synced));
        assert_eq!(files.row(&row("calendarLimitHours")), Some(Scope::Device));
        assert_eq!(files.row(&row("showWeekNumbers")), Some(Scope::Device), "a Calendar-page setting");
        assert_eq!(files.row(&row("workday:1")), Some(Scope::Device));
        assert_eq!(files.row(&row("trustedSenders")), Some(Scope::Synced));
        let offer = row("server.ident.offer:i1");
        assert_eq!(inbox.row(&offer), Some(Scope::SyncedAccount), "reply-only addresses sync per account");
        assert_eq!(files.row(&offer), Some(Scope::SyncedAccount));
        assert_eq!(Scopes::new(&empty, false, false).row(&offer), Some(Scope::DeviceAccount), "local per-account pref when sync is off");
        assert_eq!(Scopes::new(&empty, false, false).row(&row("all-mail:folder:inbox")), Some(Scope::DeviceAccount));
        assert_eq!(Scopes::new(&empty, false, false).row(&row("other-address.0")), Some(Scope::DeviceAccount));
        assert_eq!(Scopes::new(&empty, false, false).row(&row("memory.delete.0")), Some(Scope::DeviceAccount));
        assert_eq!(files.row(&row("server.ident.name:i1")), Some(Scope::Account), "the identity itself lives on the server");
        assert_eq!(files.row(&row("server.sec.client.id")), Some(Scope::Device));
        assert_eq!(files.row(&row("server.sec.client.secret")), Some(Scope::Device));
        assert_eq!(files.row(&row("server.sec.client.remove-secret")), Some(Scope::Device));
        assert_eq!(files.row(&row("spam.showClean")), Some(Scope::Device));
        let device = row(crate::notify::DEVICE_KEY);
        let synced = row("emailNotificationsEnabled");
        let account = row("server.sec.app.create");
        assert_eq!(inbox.common(&[device.clone(), synced.clone()]), Some(Scope::Synced));
        assert_eq!(inbox.common(&[synced.clone(), device.clone(), device.clone()]), Some(Scope::Device));
        assert_eq!(inbox.common(&[synced, account.clone(), device]), Some(Scope::Account));
        assert_eq!(inbox.common(&[account]), Some(Scope::Account));
        assert_eq!(inbox.common(&[]), None);
    }

    #[test]
    fn partition_notes_groups_whole_differing_sections_and_keeps_mixed_row_notes() {
        let prefs = Settings::with_prefs(serde_json::json!({"deviceSync.enabled": true}).as_object().unwrap().clone());
        let scopes = Scopes::new(&prefs, false, false).keys_ready(false);
        let sec = |label: &str| SettingRow { kind: "section".into(), label: label.into(), ..SettingRow::default() };
        let sub = |key: &str, label: &str| SettingRow { kind: "section".into(), key: key.into(), label: label.into(), ..SettingRow::default() };
        let row = |key: &str| SettingRow { kind: "toggle".into(), key: key.into(), ..SettingRow::default() };
        // Whole differing section on Calendar (including calset: sub-sections) gets one section note.
        let cal_rows = vec![
            sec("Your calendars"),
            sub("calset:1", "Work"),
            row("server.cal.visible:1"),
            sub("calset:2", "Personal"),
            row("server.cal.visible:2"),
            sec("Views & hours"),
            row("calendarLimitHours"),
        ];
        let page_scope = scopes.page_scope(settings::page::CALENDAR, &cal_rows);
        assert_eq!(page_scope, Some(Scope::Synced));
        let (sec_notes, row_notes) = scopes.partition_notes(settings::page::CALENDAR, false, page_scope, &cal_rows);
        assert_eq!(sec_notes.get("calendar.your-calendars"), Some(&Scope::Account));
        assert!(row_notes.is_empty());

        // Mixed section on AI Connections keeps per-row notes only on differing rows (e.g. local Claude path & unlocked key).
        let ai_rows = vec![
            sec("Claude"),
            row("ai.c.claude.claudeModel"),
            row("ai.c.claude.path"),
            sec("OpenAI"),
            row("ai.c.openai.model"),
            row("ai.c.openai.key"),
        ];
        let ai_scope = scopes.page_scope(settings::page::AI, &ai_rows);
        assert_eq!(ai_scope, Some(Scope::Synced));
        let (sec_notes, row_notes) = scopes.partition_notes(settings::page::AI, false, ai_scope, &ai_rows);
        assert!(sec_notes.is_empty());
        assert_eq!(row_notes.get("ai.c.claude.path"), Some(&Scope::Device));
        assert_eq!(row_notes.get("ai.c.openai.key"), Some(&Scope::Device));
        assert!(!row_notes.contains_key("ai.c.claude.claudeModel"));
        assert!(!row_notes.contains_key("ai.c.openai.model"));

        // M1 & L4: Local per-account prefs (unified folders, other addresses, local saved notes)
        // resolve to DeviceAccount ("Kept on this computer for this account."), not server Account.
        let local_prefs = Settings::with_prefs(Default::default());
        let local = Scopes::new(&local_prefs, false, false);
        let acct_rows = vec![
            sec("My other addresses"),
            row("other-address.0"),
            sec("All mail folders"),
            row("all-mail:folder:inbox"),
        ];
        assert_eq!(local.page_scope(settings::page::ACCOUNT, &acct_rows), Some(Scope::DeviceAccount));
        let stmt = local.page_statement(settings::page::ACCOUNT, false, None, "", &acct_rows).unwrap();
        assert_eq!(stmt.icon, crate::ui::icons::MONITOR);
        assert_eq!(stmt.text, "Kept on this computer for this account.");

        let mem_search_rows = vec![
            sec("Assistant memory"),
            row("memory.delete.0"),
            sec("Chat history"),
            SettingRow { kind: "button".into(), key: "chat.view.abc".into(), ..SettingRow::default() },
        ];
        let (mem_sec, _) = local.partition_notes(settings::page::AI, false, Some(Scope::Device), &mem_search_rows);
        assert_eq!(mem_sec.get("ai:Assistant memory"), Some(&Scope::DeviceAccount));
        assert_eq!(mem_sec.get("ai:Chat history"), Some(&Scope::DeviceAccount));
        assert_eq!(Scope::DeviceAccount.section_note(), "Kept on this computer for this account.");

        // L10: sync_account_label compares login identifiers (not only emails), keeping the label when logins differ.
        let sync_prefs = Settings::with_prefs(serde_json::json!({"deviceSync.account": "login-work"}).as_object().unwrap().clone());
        let sync_scopes = Scopes::new(&sync_prefs, false, false);
        assert_eq!(sync_scopes.sync_account_label(Some("login-work"), "robin@example.test"), None);
        assert_eq!(sync_scopes.sync_account_label(Some("login-home"), "robin@example.test"), Some("login-work".into()));
    }

    #[test]
    fn every_catalog_row_and_custom_key_has_an_explicit_storage_classification() {
        // 1) Exhaustive table of every plain preference key in `catalog::index()`, paired with
        // whether Device sync carries it. Any new catalog ID without an explicit entry fails here.
        const CATALOG_PLAIN_PREFS: &[(&str, bool)] = &[
            // Account
            ("hideAccountSwitcher", true),
            ("subAddressDelimiter", true),
            ("enableUnifiedMailbox", true),
            ("unifiedCrossAccount", true),
            ("tintListRowsByAccount", true),
            // Privacy & security
            ("externalContentPolicy", true),
            ("trustedSenders", true),
            ("trustedSendersAddressBook", true),
            ("requestReadReceiptDefault", true),
            ("requestDsnDefault", true),
            ("readReceiptResponse", true),
            ("senderFavicons", true),
            ("gravatarAvatars", true),
            ("showAvatarsInJunk", true),
            // Notifications
            ("emailNotificationsEnabled", true),
            ("emailNotificationSound", true),
            ("pushNotifyInboxOnly", true),
            ("faviconUnreadBadge", true),
            ("unreadBadgeAllAccounts", true),
            ("calendarNotificationsEnabled", true),
            ("calendarNotificationSound", true),
            ("notificationSoundChoice", true),
            // General
            ("dateFormat", true),
            ("dateLocale", true),
            ("timeFormat", true),
            ("firstDayOfWeek", true),
            // Appearance
            ("theme", true),
            ("accent", true),
            ("accentCustom", true),
            ("density", true),
            ("mailLayout", true),
            ("toolbarPosition", true),
            ("showToolbarLabels", true),
            ("colorfulSidebarIcons", true),
            ("showFolderTotalCount", true),
            ("sidebarAccountHead", true),
            ("menuShadow", true),
            // Accessibility
            ("fontSize", true),
            ("plainTextFont", true),
            ("readingWidth", true),
            ("underlineLinks", true),
            ("reduceMotion", true),
            ("singleKeyShortcuts", true),
            ("showRowActionButton", true),
            ("mailViewMode", true),
            ("mailTextScale", true),
            ("mailMinFontSize", true),
            ("mailOverrideStyles", true),
            ("mailFitWidth", true),
            ("toastDuration", true),
            ("sendConfirmation", true),
            ("confirmDelete", true),
            ("confirmArchive", true),
            ("unreadCountStyle", true),
            // Message list
            ("disableThreading", true),
            (crate::similar::KEY, true),
            ("groupListByDate", true),
            ("showPreview", true),
            ("mvInboxType", true),
            ("mvUnreadSectionSize", true),
            ("tintListRowsByTag", true),
            ("showVerificationCodes", true),
            ("showAttachmentChips", true),
            ("showTagChips", true),
            ("hoverActionsMode", true),
            ("hoverActionsCorner", true),
            ("deleteAction", true),
            ("archiveMode", true),
            ("confirmBulkDelete", true),
            ("permanentlyDeleteJunk", true),
            ("retentionTrashDays", true),
            ("retentionJunkDays", true),
            ("emailsPerPage", true),
            ("searchDefaultScope", true),
            ("clearSearchOnFolderChange", true),
            // Reading
            ("markAsReadDelay", true),
            ("markReadOnReply", true),
            ("returnToListAfterAction", true),
            ("messageSpacing", true),
            ("emailAlwaysLightMode", true),
            ("mailAttachmentAction", true),
            ("attachmentImagePreviewsEnabled", true),
            ("hideInlineImageAttachments", true),
            // Composing
            ("plainTextMode", true),
            ("smartGreetingsEnabled", true),
            ("spellCheck", true),
            ("writingLanguage", true),
            ("defaultReplyMode", true),
            ("replyUnderMessage", true),
            ("quickReplyEnabled", true),
            ("autoSelectReplyIdentity", true),
            ("replyIdentityMatch", true),
            ("signatureNewMailEnabled", true),
            ("signatureReplyForwardEnabled", true),
            ("signaturePosition", true),
            ("signatureSeparatorEnabled", true),
            ("sendDelaySeconds", true),
            ("attachmentReminderEnabled", true),
            ("emptySubjectWarningEnabled", true),
            ("placeholderWarningEnabled", true),
            ("archiveAfterReply", true),
            // Folders & tags
            ("hideUnsubscribedFolders", true),
            ("nestedTags", true),
            // Calendar
            ("defaultEventLength", true),
            ("calendarDayStartHour", true),
            ("calendarLimitHours", true),
            ("calendarDayEndHour", true),
            ("showWeekNumbers", true),
            ("showTimeInMonthView", true),
            ("calendarMonthTimedEvents", true),
            ("calendarTintedEvents", true),
            ("calendarFreeScroll", true),
            ("calendarHoverPreview", true),
            ("calendarHideNonWorkingDays", true),
            ("calendarInvitationParsingEnabled", true),
            ("showBirthdayCalendar", true),
            ("enableCalendarTasks", true),
            ("showTasksOnCalendar", true),
            // Contacts
            ("groupContactsByLetter", true),
            ("sortContactsByLastName", true),
            // Files (downloads)
            ("filenameSpaceReplacement", true),
            ("filenameLowercase", true),
            ("filenameStripDiacritics", true),
            ("filenameCollapseSeparators", true),
            ("postExportAction", true),
        ];

        let mut seen_plain = std::collections::HashSet::new();
        for page in index() {
            for row in &page.rows {
                let kind = classify_row(row);
                if kind == StorageKind::PlainPreference {
                    let entry = CATALOG_PLAIN_PREFS.iter().find(|&&(k, _)| k == row.key);
                    let Some(&(_, syncs)) = entry else {
                        panic!(
                            "{}/{}: key {:?} (kind={:?}) has no explicit entry in CATALOG_PLAIN_PREFS or classify_row",
                            page.id, row.label, row.key, row.kind
                        );
                    };
                    assert_eq!(
                        crate::device_sync::preference_section(&row.key).is_some(),
                        syncs,
                        "{}/{}: key {:?} device_sync expectation mismatch",
                        page.id, row.label, row.key
                    );
                    seen_plain.insert(row.key.as_str());
                }
            }
        }
        // Every entry in the explicit table must still exist in the catalog (no stale entries).
        for &(key, _) in CATALOG_PLAIN_PREFS {
            assert!(seen_plain.contains(key), "stale key {key:?} in CATALOG_PLAIN_PREFS");
        }

        // 2) Production row-constructor fixtures (server_settings::rows, assistant_settings::rows)
        // verified independently of `classify_row` by asserting `Scopes::row` under sync-off and sync-on.
        #[derive(Clone, Copy, Debug)]
        enum Expected {
            Action,
            LocalDevice,
            Server,
            LocalOrSyncedAccountPref,
            AiPref,
            AiSecretKey,
        }
        let off_prefs = Settings::with_prefs(Default::default());
        let on_prefs = Settings::with_prefs(serde_json::json!({"deviceSync.enabled": true}).as_object().unwrap().clone());
        let scopes_off = Scopes::new(&off_prefs, false, false).keys_ready(false);
        let scopes_on = Scopes::new(&on_prefs, false, false).keys_ready(true);
        let check_row = |row: &SettingRow, expected: Expected| {
            let (want_off, want_on) = match expected {
                Expected::Action => (None, None),
                Expected::LocalDevice => (Some(Scope::Device), Some(Scope::Device)),
                Expected::Server => (Some(Scope::Account), Some(Scope::Account)),
                Expected::LocalOrSyncedAccountPref => (Some(Scope::DeviceAccount), Some(Scope::SyncedAccount)),
                Expected::AiPref => (Some(Scope::Device), Some(Scope::Synced)),
                Expected::AiSecretKey => (Some(Scope::Device), Some(Scope::Synced)),
            };
            assert_eq!(scopes_off.row(row), want_off, "sync-off mismatch for kind={} key={}", row.kind, row.key);
            assert_eq!(scopes_on.row(row), want_on, "sync-on mismatch for kind={} key={}", row.kind, row.key);
        };

        let cache = crate::server_settings::Shared::default();
        {
            let mut k = cache.lock().unwrap();
            k.account = "acc1".into();
            k.mailboxes = vec![
                serde_json::json!({"id": "in", "name": "Inbox", "role": "inbox", "totalEmails": 3, "unreadEmails": 1, "isSubscribed": true}),
                serde_json::json!({"id": "p", "name": "Projects", "role": null, "totalEmails": 4, "unreadEmails": 0, "isSubscribed": true}),
            ];
            k.calendars = vec![
                serde_json::json!({"id": "c1", "name": "Personal", "isDefault": true, "isVisible": true}),
                serde_json::json!({"id": "c2", "name": "Work", "isDefault": false, "isVisible": true}),
            ];
            k.books = vec![
                serde_json::json!({"id": "b1", "name": "Personal", "isDefault": true}),
                serde_json::json!({"id": "b2", "name": "Work", "isDefault": false}),
            ];
            k.ids_loaded = true;
            k.identities = vec![
                serde_json::json!({"id": "i1", "name": "Robin", "email": "robin@example.test"}),
            ];
            k.tpl_state = 1;
            k.templates = vec![
                serde_json::json!({"id": "t1", "name": "Weekly", "subject": "Update", "category": "Work"}),
            ];
            k.archived = vec![
                serde_json::json!({"id": "r1", "subject": "Old mail", "from": [{"email": "a@example.test"}]}),
            ];
            k.sec.checked = true;
            k.sec.cap = Some("urn:stalwart:jmap");
            k.sec.password_session = true;
            k.sec.app_passwords = vec![crate::security::Credential {
                id: "a1".into(), description: "Phone".into(), created_at: None, expires_at: None, allowed_ips: vec![],
            }];
            k.masked_state = 1;
            k.masked_shown = true;
            k.masked = vec![crate::masked::Masked {
                id: "m1".into(), email: "mask@example.test".into(), for_domain: None, description: Some("Shop".into()), enabled: true,
            }];
        }

        // Folders ("organize"): real production rows include kind="button" for icon, counter, subscribe, role.
        let org_rows = crate::server_settings::rows("organize", &cache, &off_prefs).unwrap();
        fn find<'a>(rows: &'a [SettingRow], key: &str) -> &'a SettingRow {
            rows.iter().find(|r| r.key == key).unwrap_or_else(|| panic!("missing production row {key}"))
        }
        assert_eq!(find(&org_rows, "folder.icon:p").kind, "button");
        assert_eq!(find(&org_rows, "folder.counter:p").kind, "button");
        assert_eq!(find(&org_rows, "folder.subscribe:p").kind, "button");
        assert_eq!(find(&org_rows, "folder.role:inbox").kind, "button");
        check_row(find(&org_rows, "folder.icon:p"), Expected::LocalOrSyncedAccountPref);
        check_row(find(&org_rows, "folder.counter:p"), Expected::LocalOrSyncedAccountPref);
        check_row(find(&org_rows, "folder.subscribe:p"), Expected::Server);
        check_row(find(&org_rows, "folder.role:inbox"), Expected::Server);
        check_row(find(&org_rows, "server.folder.rename:p"), Expected::Server);
        check_row(find(&org_rows, "server.folder.create"), Expected::Action);

        // Composing (Email templates): pure action buttons (`edit`, `new`) do not decide the page scope.
        let tpl_rows = crate::server_settings::rows("composing", &cache, &off_prefs).unwrap();
        assert_eq!(find(&tpl_rows, "server.tpl.edit:t1").kind, "button");
        check_row(find(&tpl_rows, "server.tpl.edit:t1"), Expected::Action);
        check_row(find(&tpl_rows, "server.tpl.new"), Expected::Action);

        // Calendars & Address books & Addresses & Recovery: real production rows (L14: restore/default actions stay None).
        let cal_rows = crate::server_settings::rows("calendars", &cache, &off_prefs).unwrap();
        check_row(find(&cal_rows, "server.cal.rename:c1"), Expected::Server);
        check_row(find(&cal_rows, "server.cal.default:c2"), Expected::Action);
        let book_rows = crate::server_settings::rows("addressbooks", &cache, &off_prefs).unwrap();
        check_row(find(&book_rows, "server.book.rename:b1"), Expected::Server);
        check_row(find(&book_rows, "server.book.default:b2"), Expected::Action);
        let addr_rows = crate::server_settings::rows("addresses", &cache, &off_prefs).unwrap();
        check_row(find(&addr_rows, "server.ident.edit:i1"), Expected::Server);
        let rec_rows = crate::server_settings::rows("recover", &cache, &off_prefs).unwrap();
        assert_eq!(find(&rec_rows, "server.restore:r1").kind, "button");
        check_row(find(&rec_rows, "server.restore:r1"), Expected::Action);

        // Password & sign-in: pure action buttons (open, start, revoke) do not decide the page statement (L14).
        let sec_rows = crate::server_settings::rows("security", &cache, &off_prefs).unwrap();
        assert_eq!(find(&sec_rows, "server.sec.pw.open").kind, "button");
        assert_eq!(find(&sec_rows, "server.sec.revoke.app:a1").kind, "button");
        assert_eq!(find(&sec_rows, "server.masked.open:m1").kind, "button");
        check_row(find(&sec_rows, "server.sec.pw.open"), Expected::Action);
        check_row(find(&sec_rows, "server.sec.totp.start"), Expected::Action);
        check_row(find(&sec_rows, "server.sec.revoke.app:a1"), Expected::Action);
        check_row(find(&sec_rows, "server.masked.open:m1"), Expected::Action);

        // AI Assistant: real production rows from assistant_settings::rows.
        let ai_cfg = crate::assistant::config::Settings::from(crate::assistant::config::Slots::default());
        let ai_rows = super::super::ai::rows(&ai_cfg, &super::super::ai::View { all: true, ..Default::default() });
        check_row(find(&ai_rows, "ai.memory"), Expected::AiPref);
        check_row(find(&ai_rows, super::super::ai::MEMORY_SYNC), Expected::Action);
        if let Some(key_row) = ai_rows.iter().find(|r| r.key.ends_with(".key")) {
            check_row(key_row, Expected::AiSecretKey);
        }
        if let Some(path_row) = ai_rows.iter().find(|r| r.key.ends_with(".path")) {
            check_row(path_row, Expected::LocalDevice);
        }
    }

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
