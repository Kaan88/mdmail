//! mdmail's own settings sync. Bulwark keeps a login's settings as one encrypted blob on its
//! own web server (lib/settings-sync.ts, app/api/settings/route.ts) and pulls / pushes it from
//! the settings store (stores/settings-store.ts loadFromServer, enableSync, the auto-sync block).
//! mdmail has no web server, so the blob lives in the account itself: the Inbox's JMAP metadata
//! (`urn:ietf:params:jmap:metadata`, as the templates in src/templates.rs), under mdmail's own
//! namespace `org.barbican.settings` (not Bulwark's: the two apps' settings differ).
//!
//! * The blob is split over entries of at most 8 KB each (Stalwart's per-entry limit), named by a
//!   random generation (`part.<gen>.<i>`), plus a manifest naming the generation, the part count
//!   and the SHA-256 of the parts. Parts, manifest and the removal of the old generation go in one
//!   update of the Inbox (all or nothing), only in the Mailbox state the Inbox was read at; a
//!   reader that finds parts not matching the manifest takes it as "not ready" and keeps the
//!   local settings.
//! * What syncs is an allowlist: the settings schema's preferences and a few Bulwark-keyed values
//!   with no row ([`EXTRA`]), minus [`DENY`]: sign-ins, the device's state, the
//!   desktop and assistant settings, and whatever loads content or sends data somewhere.
//!   Pulled values are checked against their kind and bounded. Known retired keys
//!   stay opaque and are copied back only when replacing that same account’s blob.
//! * The owner logic is Bulwark's loadFromServer: the local settings mirror one account's server
//!   copy; another account's pull starts from defaults (never pushes the first account's state
//!   under its name), and a push goes only to the account whose pull settled.
//! * Each preference merges against the last shared value. The manifest timestamp resolves
//!   edits to the same preference on both devices.
//! * `settingsSyncDisabled` (Bulwark's key) switches it off: no pull, no push.
use crate::jmap::Client;
use crate::settings::{login_list, store_login_list, LOGIN_LIST_KEYS};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// Keeps the app's old name (Barbican): it names the settings already stored on the server.
const NS: &str = "org.barbican.settings";
const FORMAT: i64 = 1;
/// Stalwart's limit for one metadata value (the value's JSON in UTF-8).
pub const MAX_ENTRY_BYTES: usize = 8192;
const PART_WRAPPER_BYTES: usize = r#"{"d":""}"#.len();

#[cfg(test)]
fn valid_metadata_key(key: &str) -> bool {
    key.len() <= 120 && key.split('.').all(|p| {
        let mut c = p.chars();
        c.next().is_some_and(|f| f.is_ascii_lowercase() || f.is_ascii_digit()) && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '-')
    })
}

fn value_bytes(v: &Value) -> usize { serde_json::to_string(v).map_or(0, |s| s.len()) }
/// A mailbox holds at most 64 KB of shared metadata, shared with Bulwark's templates in the same
/// Inbox (lib/jmap/bulwark-metadata.ts:8), and a push briefly holds two generations: the blob is
/// kept to 20 KB in all (its parts' JSON), in at most 4 parts. Pulled data is held to the same.
pub const MAX_PARTS: usize = 4;
pub const MAX_BLOB_BYTES: usize = 20 * 1024;
const MAX_TEXT_CHARS: usize = 4096;
const MAX_VALUE_BYTES: usize = 32 * 1024;
const MAX_ITEMS: usize = 1000;
/// Bulwark waits 2 s (SYNC_DEBOUNCE_MS); a little longer here, as typing saves on every key.
#[cfg(not(test))]
const DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(3);
pub const DISABLED_KEY: &str = "settingsSyncDisabled";
pub(crate) const FILES_MIGRATED: &str = "deviceSync.migrated";

fn manifest_key() -> String { format!("{NS}.manifest") }
fn part_prefix() -> String { format!("{NS}.part.") }
fn part_key(gen: &str, i: usize) -> String { format!("{NS}.part.{gen}.{i}") }

// ---------------------------------------------------------------- what syncs (pure)

/// Never synced, and never applied from a server copy: the sync switch itself, device state (Bulwark DEVICE_LOCAL_SETTING_KEYS), and settings that make this
/// computer send data, load remote content, drop a warning or a confirmation, or delete for good.
/// Whoever can write the account's metadata (a sharee of a shared Inbox too) could otherwise
/// switch them on this computer.
const DENY: &[&str] = &[
    // the switch, device state
    DISABLED_KEY, "doNotDisturb",
    "pinnedFolders", "subAddressTags", "replyDockShare", "explicitSettings",
    // the calendar's view (Bulwark keeps viewMode in the device's calendar-storage)
    "calendarViewMode", "protocolOpenMode", "notificationMutes",
    // sends data somewhere, or tells senders something
    "pushRelayUrl", "phishingReportAddress", "readReceiptResponse", "requestReadReceiptDefault", "requestDsnDefault", "proofreading",
    // loads remote content
    "trustedSenders", "trustedSendersFrom", "trustedSendersAddressBook", "externalContentPolicy",
    "gravatarAvatars", "senderFavicons", "showAvatarsInJunk",
    // warnings and confirmations
    "externalRecipientConfirm", "externalSenderLabel", "sendConfirmation", "sendDelaySeconds", "confirmDelete",
    "confirmArchive", "confirmBulkDelete", "attachmentReminderEnabled", "emptySubjectWarningEnabled", "placeholderWarningEnabled",
    // deletes for good
    "deleteAction", "permanentlyDeleteJunk",
];

/// Whether `key` may never sync, whatever the lists say: any key of mdmail's own desktop,
/// assistant or server pages (they have a dot), and [`DENY`]. The plugin keys an older mdmail
/// kept (`enabledPlugins` and the like) have no schema row and are not in [`EXTRA`]: they are
/// neither pushed nor read.
fn denied(key: &str) -> bool {
    key.is_empty() || key.contains('.') || key.contains(':') || DENY.contains(&key)
}

/// Kept as this device has them once it holds several logins (Bulwark CROSS_ACCOUNT_VIEW_KEYS).
/// mdmail's All mail switch sits with them.
const CROSS_ACCOUNT: &[&str] = &["enableUnifiedMailbox", "unifiedCrossAccount", crate::shared_mail::ALL_VIEW];

fn retired_pending(key: &str) -> bool { !denied(key) && crate::settings::retired_key(key) }

fn journal_key(key: &str) -> bool { is_synced(key) || retired_pending(key) }

fn publishable(key: &str, keep_cross: bool) -> bool { !keep_cross || !CROSS_ACCOUNT.contains(&key) }
/// Maps keyed by Bulwark's account id: a pull takes only the pulling account's entry, a push
/// carries only it (Bulwark PER_ACCOUNT_MAP_KEYS).
const PER_ACCOUNT: &[&str] = &["preferredIdentityIds", crate::identities::KEY_REPLY_ONLY, crate::shared_mail::ALL_FOLDERS];

#[derive(Clone, Debug, PartialEq)]
enum Kind { Bool, Text, Num, Scalar, OneOf(Vec<Value>), List(&'static [&'static str]), Days, Retention, Delimiter, Obj, Arr }

/// Bulwark-keyed values mdmail keeps that have no schema row of their own.
const EXTRA: &[(&str, &str)] = &[
    ("theme", "oneof"), ("hoverActions", "hover"), ("hoverActionsMode", "oneof"), ("hoverActionsCorner", "oneof"),
    ("calendarWorkingDays", "days"), ("calendarDayStartHour", "oneof"),
    // retired: nothing reads it, but older devices still send it
    ("showAccountDot", "bool"),
    // the All mail switch, beside Unified mailbox, and its folders (no schema rows: the page builds them)
    (crate::shared_mail::ALL_VIEW, "bool"), (crate::shared_mail::ALL_FOLDERS, "obj"),
    // no row; only its Mountain View value still means something (`settings::inbox_type`)
    (crate::settings::INTERFACE_LAYOUT, "text"),
    ("calendarNarrowWeekAllDays", "bool"), ("spellCheck", "bool"),
    ("birthdayCalendarColor", "text"),
    ("defaultReplyMode", "oneof"), ("hideAccountSwitcher", "bool"),
    // Settings > Appearance > Colour and Shape (src/ui/metrics.rs, window.rs)
    ("accent", "oneof"), ("accentCustom", "text"), ("menuShadow", "oneof"),
    ("emailKeywords", "arr"), (crate::other_addresses::KEY, "arr"), ("sharedCalendarColors", "obj"),
    ("folderIcons", "obj"), ("folderCountModes", "obj"),
    ("preferredIdentityIds", "obj"), (crate::identities::KEY_REPLY_ONLY, "obj"),
    // Settings > Files (src/files_view.rs normalises what it reads)
    ("filesSettings", "obj"),
];

fn kind_of_default(d: &Value) -> Kind {
    match d { Value::String(_) => Kind::Text, Value::Number(_) => Kind::Num, Value::Bool(_) => Kind::Bool, _ => Kind::Scalar }
}

/// Every synced key and what its value must be: the schema's rows (a toggle a boolean, a select
/// one of mdmail's own options or the type of its default, a text a string), then [`EXTRA`]
/// and the accessibility keys, minus everything [`denied`].
fn kinds() -> &'static HashMap<String, Kind> {
    static K: std::sync::OnceLock<HashMap<String, Kind>> = std::sync::OnceLock::new();
    K.get_or_init(|| {
        let mut m = HashMap::new();
        let schema = crate::settings::schema_value();
        for t in schema["tabs"].as_array().into_iter().flatten() {
            for r in t["rows"].as_array().into_iter().flatten() {
                let Some(key) = r["key"].as_str().filter(|k| !denied(k)) else { continue };
                let d = r.get("default").cloned().unwrap_or(Value::Null);
                let k = match r["kind"].as_str().unwrap_or("") {
                    "toggle" => if d.is_string() { Kind::Text } else { Kind::Bool },
                    "select" => match crate::settings::option_values(key) { Some(o) => Kind::OneOf(o), None => kind_of_default(&d) },
                    "text" if crate::settings::is_retention_key(key) => Kind::Retention,
                    "text" | "info" => Kind::Text,
                    _ => continue,
                };
                let k = match key {
                    "subAddressDelimiter" => Kind::Delimiter,
                    // mdmail's select stores dot / tint / none; Bulwark keeps a boolean (`mail::account_mark`)
                    "tintListRowsByAccount" => Kind::OneOf(vec![json!("dot"), json!("tint"), json!("none"), json!(true), json!(false)]),
                    _ => k,
                };
                m.entry(key.to_string()).or_insert(k);
            }
        }
        for (key, t) in EXTRA {
            if denied(key) { continue; }
            let k = match *t {
                "bool" => Kind::Bool, "text" => Kind::Text, "days" => Kind::Days, "obj" => Kind::Obj, "arr" => Kind::Arr,
                "hover" => Kind::List(&["delete", "star", "markRead", "archive", "spam", "tag"]),
                _ => crate::settings::option_values(key).map(Kind::OneOf).unwrap_or(Kind::Scalar),
            };
            m.insert(key.to_string(), k);
        }
        for (key, d) in crate::a11y::DEFAULTS {
            if denied(key) { continue; }
            let k = match *d { "true" | "false" => Kind::Bool, n if n.parse::<f64>().is_ok() => Kind::Num, _ => Kind::Text };
            m.entry(key.to_string()).or_insert(k);
        }
        m
    })
}

/// Whether `key` is carried by the sync.
pub fn is_synced(key: &str) -> bool { !denied(key) && kinds().contains_key(key) }

pub(crate) fn preference_names() -> impl Iterator<Item = &'static str> {
    kinds().keys().map(String::as_str).chain(DENY.iter().copied())
}

/// Whether this preference can travel through Inbox sync for this account list.
pub(crate) fn inbox_syncs(key: &str, multiple_accounts: bool) -> bool {
    is_synced(key) && publishable(key, multiple_accounts)
}

pub(crate) fn is_preference(key: &str) -> bool { is_synced(key) || DENY.contains(&key) }

fn same_number(a: &Value, b: &Value) -> bool { matches!((a.as_f64(), b.as_f64()), (Some(x), Some(y)) if x == y) }

fn text_ok(v: &Value) -> bool { v.as_str().is_some_and(|s| s.chars().count() <= MAX_TEXT_CHARS) }

/// Whether a pulled value has the shape its key needs (bounded).
fn fits(k: &Kind, v: &Value) -> bool {
    match k {
        Kind::Bool => v.is_boolean(),
        Kind::Text => text_ok(v),
        Kind::Num => v.as_f64().is_some_and(f64::is_finite),
        Kind::Scalar => v.is_boolean() || v.as_f64().is_some_and(f64::is_finite) || text_ok(v),
        Kind::OneOf(o) => o.iter().any(|x| x == v || same_number(x, v) || (x.is_string() && v.is_number() && x.as_str() == Some(v.to_string().as_str()))),
        Kind::List(ids) => v.as_array().is_some_and(|a| a.len() <= ids.len() && a.iter().all(|x| x.as_str().is_some_and(|s| ids.contains(&s)))),
        Kind::Days => v.as_array().is_some_and(|a| a.len() <= 7 && a.iter().all(|x| x.as_i64().is_some_and(|d| (0..7).contains(&d)))),
        Kind::Retention => v.as_i64().is_some_and(|n| (0..=crate::settings::RETENTION_MAX).contains(&n)),
        Kind::Delimiter => v.as_str().is_some_and(crate::identities::valid_delimiter),
        Kind::Obj => v.as_object().is_some_and(|o| o.len() <= MAX_ITEMS) && crate::templates::value_bytes(v) <= MAX_VALUE_BYTES,
        Kind::Arr => v.as_array().is_some_and(|a| a.len() <= MAX_ITEMS) && crate::templates::value_bytes(v) <= MAX_VALUE_BYTES,
    }
}

/// A pulled settings object with only synced keys of the right kind. `null` stays: it means the
/// setting is at its default on the device that wrote it.
pub fn validate(raw: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in raw {
        let Some(kind) = kinds().get(k.as_str()).filter(|_| !denied(k)) else { continue };
        if k == crate::other_addresses::KEY {
            if v.is_null() || fits(kind, v) {
                if let Some(list) = crate::other_addresses::checked_synced(v) { out.insert(k.clone(), list); }
            }
        } else if v.is_null() || fits(kind, v) && (k != crate::shared_mail::ALL_FOLDERS || crate::shared_mail::valid_pref(v)) {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

fn color_login(owner: &str) -> &str {
    owner.strip_prefix("account:").and_then(|scope| scope.split_once('\n')).map_or(owner, |(login, _)| login)
}

/// The synced keys `prefs` holds, as they are (what a local change is measured against).
fn view(prefs: &Map<String, Value>, owner: Option<&str>) -> Map<String, Value> {
    prefs.iter().filter(|(k, _)| is_synced(k)).filter_map(|(k, v)| {
        if LOGIN_LIST_KEYS.contains(&k.as_str()) {
            return login_list(Some(v), color_login(owner?)).map(|list| (k.clone(), list.clone()));
        }
        if k == crate::calendar::SHARED_COLORS {
            let colors = crate::calendar::login_colors(Some(v), color_login(owner?));
            return (!colors.as_object()?.is_empty()).then(|| (k.clone(), colors));
        }
        let value = if crate::folders::APPEARANCE_KEYS.contains(&k.as_str()) {
            crate::folders::appearance_map(Some(v), owner?)?
        } else if PER_ACCOUNT.contains(&k.as_str()) {
            v.get(owner?)?
        } else { v };
        Some((k.clone(), value.clone()))
    }).collect()
}

/// What a push carries for `acct` (Bulwark's account id): every synced key, `null` for one at
/// its default, a per-account map with only `acct`'s entry.
fn blob_for(prefs: &Map<String, Value>, acct: &str, owner: &str) -> Map<String, Value> {
    let mut keys: Vec<&String> = kinds().keys().collect();
    keys.sort();
    let mut out = Map::new();
    for k in keys {
        if denied(k) { continue; }
        if LOGIN_LIST_KEYS.contains(&k.as_str()) {
            out.insert(k.clone(), login_list(prefs.get(k), color_login(owner)).cloned().unwrap_or(Value::Null));
            continue;
        }
        if k == crate::calendar::SHARED_COLORS {
            out.insert(k.clone(), crate::calendar::login_colors(prefs.get(k), color_login(owner)));
            continue;
        }
        if crate::folders::APPEARANCE_KEYS.contains(&k.as_str()) {
            let map = crate::folders::appearance_map(prefs.get(k), owner);
            out.insert(k.clone(), map.cloned().unwrap_or(Value::Null));
            continue;
        }
        if PER_ACCOUNT.contains(&k.as_str()) {
            let local = owner;
            if let Some(e) = prefs.get(k).and_then(|m| m.get(local)) { out.insert(k.clone(), json!({ acct: e })); }
            // mdmail's own key: an empty map says this account is back at its defaults
            else if k == crate::shared_mail::ALL_FOLDERS { out.insert(k.clone(), json!({})); }
            continue;
        }
        out.insert(k.clone(), prefs.get(k).cloned().unwrap_or(Value::Null));
    }
    out
}

/// Review changes to individual addresses against the last list both devices saw.
fn merge_other_addresses(base: Option<&Value>, local: Option<&Value>, remote: Option<&Value>) -> (Value, bool) {
    fn entries(value: Option<&Value>) -> &[Value] {
        value.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
    }
    let (base, local, remote) = (entries(base), entries(local), entries(remote));
    let mut merged: Vec<_> = remote.iter().filter(|entry| !base.contains(entry) || local.contains(entry))
        .chain(local.iter().filter(|entry| !base.contains(entry) && !remote.contains(entry))).collect();
    let limited = merged.len() > crate::other_addresses::MAX_ADDRESSES;
    merged.truncate(crate::other_addresses::MAX_ADDRESSES);
    (if merged.is_empty() { Value::Null } else { json!(merged) }, limited)
}

/// Merge against the last server values shared with this login. The manifest timestamp
/// breaks ties only when both sides changed the same key.
fn merge(prefs: &mut Map<String, Value>, incoming: &Map<String, Value>, dirty: &mut Map<String, Value>, common: &mut Map<String, Value>, server_ms: i64, acct: &str, owner: &str, keep_cross: bool) -> (Vec<String>, bool) {
    let mut changed = vec![];
    let mut address_limit = false;
    for (k, v) in incoming {
        if denied(k) || !is_synced(k) { continue; }
        if keep_cross && CROSS_ACCOUNT.contains(&k.as_str()) { continue; }
        let current_colors;
        let remote_colors;
        let (local, remote) = if k == crate::calendar::SHARED_COLORS {
            current_colors = crate::calendar::login_colors(prefs.get(k), color_login(owner));
            let Some(colors) = crate::calendar::checked_colors(v) else { continue; };
            remote_colors = colors;
            (Some(&current_colors), Some(&remote_colors))
        } else if LOGIN_LIST_KEYS.contains(&k.as_str()) {
            (login_list(prefs.get(k), color_login(owner)), Some(v).filter(|v| v.is_array()))
        } else if crate::folders::APPEARANCE_KEYS.contains(&k.as_str()) {
            (crate::folders::appearance_map(prefs.get(k), owner), Some(v).filter(|v| v.is_object()))
        } else if PER_ACCOUNT.contains(&k.as_str()) {
            // All mail's map without this account's entry: reset on the other device (an older
            // build sends no such key at all)
            let entry = v.get(acct);
            if entry.is_none() && k != crate::shared_mail::ALL_FOLDERS { continue; }
            (prefs.get(k).and_then(|m| m.get(owner)), entry)
        } else {
            (prefs.get(k), Some(v).filter(|v| !v.is_null()))
        };
        let remote_value = remote.unwrap_or(&Value::Null);
        let previous = common.insert(k.clone(), remote_value.clone());
        if k == crate::other_addresses::KEY {
            let local_edited = dirty.contains_key(k);
            let (merged, limited) = if local_edited { merge_other_addresses(previous.as_ref(), local, remote) }
                else { merge_other_addresses(None, None, remote) };
            address_limit |= limited;
            if &merged == remote_value { dirty.remove(k); }
            if store_login_list(prefs, k, color_login(owner), merged) { changed.push(k.clone()); }
            continue;
        }
        if let Some(edited) = dirty.get(k).and_then(Value::as_i64) {
            // Older clients saved no baseline. Keep their pending changes until we
            // can compare this key, unless both devices already agree.
            let local_value = local.unwrap_or(&Value::Null);
            if local != remote && previous.as_ref() != Some(local_value)
                && (previous.as_ref().is_none_or(|base| base == remote_value) || edited > server_ms) {
                continue;
            }
        }
        dirty.remove(k);
        if LOGIN_LIST_KEYS.contains(&k.as_str()) {
            if store_login_list(prefs, k, color_login(owner), remote_value.clone()) { changed.push(k.clone()); }
            continue;
        }
        if k == crate::calendar::SHARED_COLORS {
            if local != remote {
                prefs.insert(k.clone(), crate::calendar::with_login_colors(prefs.get(k), color_login(owner), remote_value));
                changed.push(k.clone());
            }
            continue;
        }
        if crate::folders::APPEARANCE_KEYS.contains(&k.as_str()) {
            if crate::folders::appearance_map(prefs.get(k), owner) != Some(v).filter(|v| v.is_object()) {
                prefs.insert(k.clone(), crate::folders::with_appearance_map(prefs.get(k), owner, v.clone()));
                changed.push(k.clone());
            }
            continue;
        }
        if PER_ACCOUNT.contains(&k.as_str()) {
            let mut m = prefs.get(k).cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
            let local = owner;
            let Some(e) = v.get(acct) else {
                // a reset only undoes a shared choice: with none, this entry was never pushed
                // (an empty map also comes from a device that never chose), so it stays and goes out
                if previous.as_ref().is_none_or(Value::is_null) && m.get(local).is_some() {
                    dirty.insert(k.clone(), json!(server_ms));
                    continue;
                }
                if m.as_object_mut().and_then(|m| m.remove(local)).is_some() { prefs.insert(k.clone(), m); changed.push(k.clone()); }
                continue;
            };
            if m.get(local) != Some(e) { m[local] = e.clone(); prefs.insert(k.clone(), m); changed.push(k.clone()); }
            continue;
        }
        let before = prefs.get(k).cloned();
        if v.is_null() { prefs.remove(k); } else { prefs.insert(k.clone(), v.clone()); }
        if prefs.get(k) != before.as_ref() { changed.push(k.clone()); }
    }
    (changed, address_limit)
}

/// Bulwark resetSyncedState: another account's synced settings go back to their defaults (the
/// per-account maps keep the other logins' entries, which are never pushed elsewhere).
fn reset_synced(prefs: &mut Map<String, Value>, keep_cross: bool) -> bool {
    let before = prefs.len();
    prefs.retain(|k, _| !is_synced(k) || k == crate::calendar::SHARED_COLORS || LOGIN_LIST_KEYS.contains(&k.as_str()) || PER_ACCOUNT.contains(&k.as_str()) || crate::folders::APPEARANCE_KEYS.contains(&k.as_str())
        || (keep_cross && CROSS_ACCOUNT.contains(&k.as_str())));
    prefs.len() != before
}

// ---------------------------------------------------------------- the stored blob (pure)

/// One character's size inside a JSON string (serde_json's escapes).
fn escaped_len(c: char) -> usize {
    match c { '"' | '\\' | '\u{08}' | '\u{0c}' | '\n' | '\r' | '\t' => 2, c if (c as u32) < 0x20 => 6, c => c.len_utf8() }
}

/// `text` split into strings whose wrapped JSON fits one metadata entry.
pub fn chunk(text: &str) -> Vec<String> {
    let budget = MAX_ENTRY_BYTES - PART_WRAPPER_BYTES;
    let mut out = vec![];
    let mut cur = String::new();
    let mut used = 0;
    for c in text.chars() {
        let n = escaped_len(c);
        if used + n > budget { out.push(std::mem::take(&mut cur)); used = 0; }
        cur.push(c);
        used += n;
    }
    if !cur.is_empty() || out.is_empty() { out.push(cur); }
    out
}

fn sha256_hex(s: &str) -> String { Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect() }

fn ms_of(at: &str) -> Option<i64> { chrono::DateTime::parse_from_rfc3339(at).ok().map(|d| d.timestamp_millis()) }

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A generation id fits Bulwark's metadata key rule (src/templates.rs valid_key) and is short.
fn good_gen(g: &str) -> bool { (1..=16).contains(&g.len()) && g.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }

/// The entries to write for `settings`: the parts (written first) and the manifest.
pub fn encode(settings: &Map<String, Value>, updated: &str, gen: &str) -> Result<(Vec<(String, Value)>, Value), String> {
    let text = json!({"format": FORMAT, "settings": settings}).to_string();
    if text.len() > MAX_BLOB_BYTES { return Err(format!("Your settings are too big to sync ({} of {} bytes).", text.len(), MAX_BLOB_BYTES)); }
    let parts: Vec<_> = chunk(&text).into_iter().enumerate()
        .map(|(i, data)| (part_key(gen, i), json!({"d": data}))).collect();
    let stored: usize = parts.iter().map(|(_, part)| value_bytes(part)).sum();
    if parts.len() > MAX_PARTS || stored > MAX_BLOB_BYTES { return Err(format!("Your settings are too big to sync ({stored} of {MAX_BLOB_BYTES} bytes).")); }
    let manifest = json!({"format": FORMAT, "updatedAt": updated, "gen": gen, "parts": parts.len(), "bytes": text.len(), "sha256": sha256_hex(&text)});
    Ok((parts, manifest))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest { pub updated: String, pub updated_ms: i64, pub gen: String }

#[derive(Clone, Debug, PartialEq)]
pub enum Remote {
    /// No manifest: nothing was stored yet.
    Nothing,
    /// A manifest whose parts are missing, do not match its hash, or are not a blob this version
    /// reads (a write in progress, or a newer format): the local settings stay.
    NotReady,
    /// A manifest of a newer format (a newer mdmail wrote it): neither applied nor overwritten.
    Newer,
    Blob { manifest: Manifest, settings: Map<String, Value>, opaque: Map<String, Value> },
}

/// The blob in an Inbox metadata object, checked against its manifest and validated.
pub fn decode(meta: &Value) -> Remote {
    let m = &meta[manifest_key()];
    if m.is_null() { return Remote::Nothing; }
    if m["format"].as_i64().is_some_and(|f| f > FORMAT) { return Remote::Newer; }
    let (Some(gen), Some(parts), Some(updated), Some(sha)) = (m["gen"].as_str(), m["parts"].as_u64(), m["updatedAt"].as_str(), m["sha256"].as_str()) else { return Remote::NotReady };
    let Some(updated_ms) = ms_of(updated) else { return Remote::NotReady };
    if m["format"].as_i64() != Some(FORMAT) || !good_gen(gen) || parts == 0 || parts as usize > MAX_PARTS { return Remote::NotReady; }
    let mut text = String::new();
    for i in 0..parts as usize {
        let part = &meta[part_key(gen, i)];
        let Some(p) = part["d"].as_str().or_else(|| part.as_str()) else { return Remote::NotReady };
        text.push_str(p);
        if text.len() > MAX_BLOB_BYTES { return Remote::NotReady; }
    }
    if sha256_hex(&text) != sha.to_ascii_lowercase() { return Remote::NotReady; }
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return Remote::NotReady };
    let Some(s) = v["settings"].as_object().filter(|_| v["format"].as_i64() == Some(FORMAT)) else { return Remote::NotReady };
    let opaque = s.iter().filter(|(key, _)| retired_pending(key))
        .map(|(key, value)| (key.clone(), value.clone())).collect();
    Remote::Blob { manifest: Manifest { updated: updated.to_string(), updated_ms, gen: gen.to_string() }, settings: validate(s), opaque }
}

/// Our part entries in an Inbox metadata object (to drop the old ones once a new blob is in).
fn part_keys(meta: &Value) -> Vec<String> {
    let p = part_prefix();
    meta.as_object().map(|o| o.keys().filter(|k| k.starts_with(&p)).cloned().collect()).unwrap_or_default()
}


// ---------------------------------------------------------------- this device's sync state (pure)

/// Kept in settings-sync.json next to prefs.json (Bulwark keeps the same in localStorage:
/// `settings-sync-owner` and `settings-sync-stamps`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceState {
    /// The account whose server copy the local settings mirror (`Client::state_key`); None on a
    /// device that never synced, whose settings are its own and are adopted by the first sign-in.
    pub owner: Option<String>,
    /// The local settings are no clean copy of the owner's: its pull failed while another
    /// account's settings were here, or a synced setting changed while an account they are not
    /// of was signed in. Nothing is pushed, and the next pull starts over from defaults.
    pub blocked: bool,
    /// The `updatedAt` of the owner's server copy last applied or written here.
    pub base: Option<String>,
    /// Last observed remote values, projected to this login, including explicit clears.
    common: Map<String, Value>,
    /// The last common address list for each login, including inactive logins.
    address_common: Map<String, Value>,
    address_limit: bool,
    base_generation: Option<String>,
    /// Synced keys changed here that the server has not taken yet: key -> when (ms).
    pub dirty: Map<String, Value>,
    /// Unacknowledged values and their merge base, keyed by login.
    pending: Map<String, Value>,
    /// The account signed in now (in memory only).
    active: Option<String>,
    /// The synced values as last seen (in memory only): what a save is compared with.
    seen: Option<Map<String, Value>>,
    seen_owner: Option<String>,
    disabled: Option<bool>,
}

/// What a local save changed.
#[derive(Debug, Default, PartialEq)]
pub struct Saved {
    /// A change of the owner's was recorded (to push).
    pub dirty: bool,
    /// The settings stopped being the owner's clean copy (the holder or the block changed).
    pub holder: bool,
    pub toggled: Option<bool>,
}

/// What a settled pull did, and what comes next.
#[derive(Debug, Default, PartialEq)]
pub struct Settled { pub changed: bool, pub push: bool, pub blocked: bool, pub owner_changed: bool }

/// A push ready to write.
#[derive(Clone, Debug, PartialEq)]
pub struct Push { pub blob: Map<String, Value>, pub sent: Map<String, Value>, pub updated: String, pub changed: bool, address_limit: bool }

impl DeviceState {
    pub fn from_json(v: &Value) -> DeviceState {
        DeviceState {
            owner: v["owner"].as_str().map(String::from), blocked: v["blocked"] == true, base: v["base"].as_str().map(String::from),
            common: v["common"].as_object().cloned().unwrap_or_default(),
            address_common: v["addressCommon"].as_object().cloned().unwrap_or_default(),
            pending: v["pending"].as_object().cloned().unwrap_or_default(),
            base_generation: v["baseGeneration"].as_str().map(String::from),
            dirty: v["dirty"].as_object().map(|d| d.iter().filter(|(k, t)| journal_key(k) && t.is_i64()).map(|(k, t)| (k.clone(), t.clone())).collect()).unwrap_or_default(),
            ..Default::default()
        }
    }

    pub fn to_json(&self) -> Value {
        json!({"owner": self.owner, "blocked": self.blocked, "base": self.base,
            "baseGeneration": self.base_generation, "common": self.common, "addressCommon": self.address_common,
            "dirty": self.dirty, "pending": self.pending})
    }

    fn remember_pending(&mut self, prefs: &Map<String, Value>) {
        let Some(owner) = self.owner.as_deref().filter(|_| !self.blocked) else { return };
        if self.dirty.is_empty() {
            self.pending.remove(owner);
            return;
        }
        let current = view(prefs, Some(owner));
        let previous = self.pending.get(owner);
        let values: Map<_, _> = self.dirty.keys().filter_map(|key| {
            let value = if is_synced(key) {
                Some(current.get(key).cloned().unwrap_or(Value::Null))
            } else if retired_pending(key) {
                match previous {
                    Some(saved) => saved["values"].get(key).cloned(),
                    None => Some(prefs.get(key).cloned().unwrap_or(Value::Null)),
                }
            } else { None };
            value.map(|value| (key.clone(), value))
        }).collect();
        self.pending.insert(owner.into(), json!({"values": values, "dirty": self.dirty, "base": self.base, "common": self.common}));
    }

    fn restore_pending(&mut self, prefs: &mut Map<String, Value>, owner: &str, keep_cross: bool) -> bool {
        let Some(saved) = self.pending.get(owner) else { return false };
        let Some(values) = saved["values"].as_object() else { return false };
        self.dirty = saved["dirty"].as_object().into_iter().flatten().filter(|(k, t)| t.is_i64() && (is_synced(k) || retired_pending(k) && values.contains_key(*k)))
            .map(|(k, t)| (k.clone(), t.clone())).collect();
        self.base = saved["base"].as_str().map(String::from);
        self.common = saved["common"].as_object().cloned().unwrap_or_default();
        let mut changed = false;
        for (key, value) in values.iter().filter(|(k, _)| is_synced(k) && self.dirty.contains_key(*k)) {
            if keep_cross && CROSS_ACCOUNT.contains(&key.as_str()) { continue; }
            let before = prefs.get(key).cloned();
            if key == crate::calendar::SHARED_COLORS {
                if let Some(colors) = crate::calendar::checked_colors(value) {
                    prefs.insert(key.clone(), crate::calendar::with_login_colors(before.as_ref(), color_login(owner), &colors));
                }
            } else if LOGIN_LIST_KEYS.contains(&key.as_str()) {
                store_login_list(prefs, key, color_login(owner), value.clone());
            } else if crate::folders::APPEARANCE_KEYS.contains(&key.as_str()) {
                prefs.insert(key.clone(), crate::folders::with_appearance_map(before.as_ref(), owner, value.clone()));
            } else if PER_ACCOUNT.contains(&key.as_str()) {
                let mut entries = before.as_ref().and_then(Value::as_object).cloned().unwrap_or_default();
                if value.is_null() { entries.remove(owner); } else { entries.insert(owner.into(), value.clone()); }
                if entries.is_empty() { prefs.remove(key); } else { prefs.insert(key.clone(), Value::Object(entries)); }
            } else if value.is_null() { prefs.remove(key); } else { prefs.insert(key.clone(), value.clone()); }
            changed |= prefs.get(key) != before.as_ref();
        }
        changed
    }

    fn reset_base(&mut self) {
        self.base = None;
        self.base_generation = None;
        self.common.clear();
    }

    fn merge_remote(&mut self, prefs: &mut Map<String, Value>, manifest: &Manifest, settings: &Map<String, Value>,
        acct: &str, owner: &str, keep_cross: bool) -> bool {
        let key = crate::other_addresses::KEY;
        let login = color_login(owner);
        let missing;
        let settings = if self.base.as_deref() == Some(&manifest.updated) && self.base_generation.as_deref() == Some(&manifest.gen) {
            // An older build could mark this manifest as seen while dropping the entire list.
            if self.common.contains_key(key) { return false; }
            let Some(addresses) = settings.get(key) else { return false; };
            missing = Map::from_iter([(key.to_string(), addresses.clone())]);
            &missing
        } else { settings };
        if let Some(base) = self.address_common.get(login) {
            self.common.entry(key).or_insert_with(|| base.clone());
        }
        let (changed, limited) = merge(prefs, settings, &mut self.dirty, &mut self.common, manifest.updated_ms, acct, owner, keep_cross);
        if let Some(base) = self.common.get(key).filter(|_| settings.contains_key(key)) {
            self.address_common.insert(login.into(), base.clone());
            self.address_limit = limited;
        }
        self.base = Some(manifest.updated.clone());
        self.base_generation = Some(manifest.gen.clone());
        !changed.is_empty()
    }

    /// The values the device starts with (no change is recorded for them).
    pub fn start(&mut self, prefs: &Map<String, Value>) {
        self.seen_owner = self.active.clone().or_else(|| self.owner.clone());
        self.seen = Some(view(prefs, self.seen_owner.as_deref()));
        self.disabled = Some(prefs.get(DISABLED_KEY) == Some(&json!(true)));
        if self.owner.as_deref().is_some_and(|owner| !self.pending.contains_key(owner)) { self.remember_pending(prefs); }
    }

    /// The account signed in now (`Client::state_key`), None when nobody is.
    pub fn activate(&mut self, who: Option<&str>) {
        if self.active.as_deref() != who { self.address_limit = false; }
        self.active = who.map(String::from);
    }

    /// Old, flat folder appearance belongs to the remembered sync owner. If there has never
    /// been one, attach it to the first connected account, even if sync is off or unsupported.
    fn migrate_folder_appearance(&self, prefs: &mut Map<String, Value>, account: &str) -> bool {
        crate::folders::migrate_appearance(prefs, self.owner.as_deref().unwrap_or(account))
    }

    /// A change made now is the owner's: its account is signed in and the settings are its clean copy.
    #[cfg(test)]
    pub fn tracking(&self) -> bool { self.active.is_some() && self.active == self.owner && !self.blocked }

    /// A save of `prefs` at `now_ms`. A changed synced key is the owner's change (to push) only
    /// while [`tracking`](Self::tracking); else the settings are blocked (never pushed anywhere;
    /// the next pull starts over from defaults), held by the signed-in account if there is one.
    #[cfg(test)]
    pub fn saved(&mut self, prefs: &Map<String, Value>, now_ms: i64) -> Saved { self.saved_for(prefs, now_ms, false) }

    fn has_pending(&self, keep_cross: bool) -> bool { self.dirty.keys().any(|key| publishable(key, keep_cross)) }

    fn saved_for(&mut self, prefs: &Map<String, Value>, now_ms: i64, keep_cross: bool) -> Saved {
        let mut out = Saved::default();
        let disabled = prefs.get(DISABLED_KEY) == Some(&json!(true));
        if self.disabled.is_some_and(|d| d != disabled) { out.toggled = Some(disabled); }
        self.disabled = Some(disabled);
        let shown_owner = self.active.clone().or_else(|| self.owner.clone());
        let now = view(prefs, shown_owner.as_deref());
        let previous_owner = std::mem::replace(&mut self.seen_owner, shown_owner);
        let Some(seen) = self.seen.replace(now.clone()) else { return out };
        let changed: std::collections::HashSet<_> = seen.keys().chain(now.keys())
            .filter(|k| publishable(k, keep_cross) && seen.get(*k) != now.get(*k)).cloned().collect();
        if changed.is_empty() { return out; }
        if let Some(active) = self.active.clone() {
            let key = crate::other_addresses::KEY;
            if changed.contains(key) {
                let base = self.common.get(key).filter(|_| self.owner.as_deref() == Some(active.as_str()))
                    .or_else(|| previous_owner.as_deref().filter(|previous| color_login(previous) == color_login(&active)).and_then(|_| seen.get(key)))
                    .cloned().unwrap_or(Value::Null);
                self.address_common.entry(color_login(&active)).or_insert(base);
            }
            if self.owner.as_deref() != Some(active.as_str()) {
                self.owner = Some(active.clone());
                self.reset_base();
                self.dirty.clear();
                self.blocked = true;
            }
            // A blocked view may still have the previous login's settings displayed.
            // Record just the keys the current user edited, preserving any already parked values.
            let prior = self.pending.get(&active).cloned().unwrap_or(Value::Null);
            let mut values = prior["values"].as_object().cloned().unwrap_or_default();
            if self.dirty.is_empty() && self.blocked {
                self.dirty = prior["dirty"].as_object().cloned().unwrap_or_default();
            }
            for k in changed {
                let stamp = self.dirty.get(&k).and_then(Value::as_i64).map_or(now_ms, |last| now_ms.max(last.saturating_add(1)));
                self.dirty.insert(k.clone(), json!(stamp));
                values.insert(k.clone(), now.get(&k).cloned().unwrap_or(Value::Null));
            }
            if self.blocked {
                self.pending.insert(active, json!({"values": values, "dirty": self.dirty,
                    "base": prior["base"], "common": prior["common"]}));
                out.holder = true;
            } else {
                self.remember_pending(prefs);
                out.dirty = true;
            }
        } else if !self.blocked {
            self.blocked = true;
            out.holder = true;
        }
        out
    }

    /// Bulwark loadFromServer for `owner` (and its Bulwark account id `acct`): `remote` is the
    /// pull's outcome. The caller saves `prefs` when `changed`, then pushes when `push`.
    pub fn settle(&mut self, prefs: &mut Map<String, Value>, owner: &str, acct: &str, remote: Result<Remote, String>, keep_cross: bool) -> Settled {
        let before = self.owner.clone();
        // the settings here are another account's, or no clean copy of this one's
        let foreign = self.owner.as_deref().is_some_and(|o| o != owner) || self.blocked;
        let mut out = Settled { changed: self.migrate_folder_appearance(prefs, owner), ..Settled::default() };
        if foreign {
            if let (Some(old), Some(base)) = (&self.owner, self.common.get(crate::other_addresses::KEY)) {
                self.address_common.insert(color_login(old).into(), base.clone());
            }
            self.remember_pending(prefs);
            out.changed |= reset_synced(prefs, keep_cross);
            self.dirty.clear();
            self.reset_base();
        }
        self.owner = Some(owner.to_string());
        if matches!(remote, Ok(Remote::Nothing | Remote::Blob { .. })) { self.address_limit = false; }
        out.changed |= self.restore_pending(prefs, owner, keep_cross);
        match remote {
            // this one's could not be read: defaults, and no push for it, rather than pushing the
            // other account's settings (or changes made while they were here) under its name
            Err(_) | Ok(Remote::NotReady | Remote::Newer) => { self.blocked = foreign; out.blocked = foreign; }
            Ok(Remote::Nothing) => {
                // a new account starts from defaults, not from what another left here (#1185)
                self.blocked = false;
                self.reset_base();
                out.push = !foreign || self.has_pending(keep_cross);
            }
            Ok(Remote::Blob { manifest, settings, .. }) => {
                self.blocked = false;
                out.changed |= self.merge_remote(prefs, &manifest, &settings, acct, owner, keep_cross);
                out.push = self.has_pending(keep_cross);
            }
        }
        self.remember_pending(prefs);
        out.owner_changed = before != self.owner;
        self.seen_owner = Some(owner.to_owned());
        self.seen = Some(view(prefs, Some(owner)));
        out
    }

    /// Before a push for `owner`: a server copy newer than [`base`](Self::base) is merged in first
    /// (local unsent changes stay). None when the local settings are not `owner`'s clean copy
    /// (never push one account's state under another), or the server holds a newer format.
    pub fn prepare(&mut self, prefs: &mut Map<String, Value>, owner: &str, acct: &str, remote: &Remote, now_ms: i64, keep_cross: bool) -> Option<Push> {
        if self.owner.as_deref() != Some(owner) || self.blocked || matches!(remote, Remote::Newer | Remote::NotReady) { return None; }
        let mut changed = self.migrate_folder_appearance(prefs, owner);
        let mut floor = self.base.as_deref().and_then(ms_of).unwrap_or(0);
        let mut address_limit = false;
        if let Remote::Blob { manifest, settings, .. } = remote {
            let newer = self.base.as_deref() != Some(&manifest.updated) || self.base_generation.as_deref() != Some(&manifest.gen);
            changed |= self.merge_remote(prefs, manifest, settings, acct, owner, keep_cross);
            address_limit = newer && settings.contains_key(crate::other_addresses::KEY) && self.address_limit;
            floor = floor.max(manifest.updated_ms);
        }
        self.seen_owner = Some(owner.to_owned());
        self.seen = Some(view(prefs, Some(owner)));
        // never older than the copy it replaces, so other devices take it
        self.remember_pending(prefs);
        let mut blob = blob_for(prefs, acct, owner);
        if let Remote::Blob { opaque, .. } = remote {
            blob.extend(opaque.iter().filter(|(key, _)| retired_pending(key))
                .map(|(key, value)| (key.clone(), value.clone())));
        }
        let mut sent = self.dirty.clone();
        let pending = self.pending.get(owner);
        sent.retain(|key, _| {
            if is_synced(key) { return true; }
            if !retired_pending(key) { return false; }
            let Some(value) = pending.and_then(|saved| saved["values"].get(key)) else { return false; };
            blob.insert(key.clone(), value.clone());
            true
        });
        if keep_cross {
            for key in CROSS_ACCOUNT {
                sent.remove(*key);
                let stored = match remote { Remote::Blob { settings, .. } => settings.get(*key), _ => None };
                if let Some(value) = stored { blob.insert((*key).into(), value.clone()); } else { blob.remove(*key); }
            }
        }
        Some(Push { blob, sent, updated: iso(now_ms.max(floor + 1)), changed, address_limit })
    }

    /// The server took a push: its changes are no longer only here (Bulwark acknowledgeChanges).
    pub fn pushed(&mut self, owner: &str, acct: &str, p: &Push) {
        let mut common: Map<_, _> = p.blob.iter().filter(|(k, _)| is_synced(k)).map(|(k, v)| {
            let value = if PER_ACCOUNT.contains(&k.as_str()) { v[acct].clone() } else { v.clone() };
            (k.clone(), value)
        }).collect();
        for key in PER_ACCOUNT { common.entry(*key).or_insert(Value::Null); }
        if let Some(base) = common.get(crate::other_addresses::KEY) {
            self.address_common.insert(color_login(owner).into(), base.clone());
        }
        if self.owner.as_deref() == Some(owner) && !self.blocked {
            self.address_limit = p.address_limit;
            self.base = Some(p.updated.clone());
            self.base_generation = None;
            self.common = common.clone();
            for (key, stamp) in &p.sent { if self.dirty.get(key) == Some(stamp) { self.dirty.remove(key); } }
        }
        if let Some(saved) = self.pending.get_mut(owner) {
            for (key, stamp) in &p.sent {
                if saved["dirty"].get(key) == Some(stamp) {
                    if let Some(dirty) = saved["dirty"].as_object_mut() { dirty.remove(key); }
                    if let Some(values) = saved["values"].as_object_mut() { values.remove(key); }
                }
            }
            if saved["dirty"].as_object().is_none_or(Map::is_empty) { self.pending.remove(owner); }
            else {
                saved["base"] = json!(p.updated);
                saved["common"] = Value::Object(common);
            }
        }
    }

    /// The last account signed out with the sync on (Bulwark forgetSyncedSettings): its synced
    /// settings go back to defaults and the device is nobody's. Whether anything was done.
    pub fn forget(&mut self, prefs: &mut Map<String, Value>, owner: &str, disabled: bool) -> bool {
        if disabled || self.owner.as_deref() != Some(owner) { return false; }
        self.remember_pending(prefs);
        reset_synced(prefs, false);
        *self = DeviceState { active: self.active.take(), disabled: self.disabled, pending: std::mem::take(&mut self.pending),
            address_common: std::mem::take(&mut self.address_common), ..Default::default() };
        self.seen = Some(view(prefs, None));
        true
    }
}

// ---------------------------------------------------------------- requests

/// Whether the server keeps metadata (the sync needs it).
pub fn supported(c: &Client) -> bool { c.has("urn:ietf:params:jmap:metadata") }

fn inbox(c: &Client) -> Result<String, String> { c.role_ids()?.get("inbox").cloned().ok_or_else(|| "No Inbox.".into()) }

/// What a read of the Inbox found: the blob, our part entries there now, and the Mailbox state
/// it was read at (the write that follows goes only in that state).
#[derive(Debug)]
pub struct Fetched { pub remote: Remote, pub parts: Vec<String>, pub state: Option<String> }

/// The stored blob. An Inbox that is not returned, or returned without its metadata, is an
/// error, not "nothing stored".
pub fn fetch(c: &Client) -> Result<Fetched, String> {
    let id = inbox(c)?;
    let r = c.call(json!([["Mailbox/get", {"accountId": c.account, "ids": [id.clone()], "properties": ["metadata"]}, "m"]]))?;
    let Some(item) = r.first().and_then(|a| a[1]["list"].as_array()).and_then(|l| l.iter().find(|m| m["id"] == id.as_str())) else {
        return Err("The server did not return the Inbox.".into());
    };
    let Some(meta) = item.get("metadata") else { return Err("The server did not return the Inbox's metadata.".into()) };
    Ok(Fetched { remote: decode(meta), parts: part_keys(meta), state: r[0][1]["state"].as_str().map(String::from) })
}

fn new_gen() -> String {
    let mut b = [0u8; 4];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Debug, PartialEq)]
enum StoreError {
    /// The Inbox changed since it was read (another computer, ifInState).
    Changed,
    Failed(String),
}

/// One Mailbox/set answer, or why the Inbox was not updated.
fn set_answer(r: &[Value], inbox: &str) -> Result<(), StoreError> {
    let Some(a) = r.first() else { return Err(StoreError::Failed("The server did not answer.".into())) };
    if a[0] == "error" {
        return Err(if a[1]["type"] == "stateMismatch" { StoreError::Changed } else { StoreError::Failed(crate::jmap::method_error(&a[1])) });
    }
    if let Some(e) = a[1]["notUpdated"].get(inbox) { return Err(StoreError::Failed(crate::jmap::set_error(e))); }
    Ok(())
}

/// Write `settings` as a new generation in one update of the Inbox: its parts, the manifest
/// naming them and the removal of the parts in `old` (another generation's). One object's update
/// is all or nothing (RFC 8620 §5.3), so only one generation is ever left. `guard`: the Mailbox
/// state the Inbox was read at (ifInState), so a write from another computer since is not
/// overwritten unseen.
fn store(c: &Client, settings: &Map<String, Value>, updated: &str, old: &[String], guard: &str) -> Result<(), StoreError> {
    store_gen(c, settings, updated, old, &new_gen(), guard)
}

fn store_gen(c: &Client, settings: &Map<String, Value>, updated: &str, old: &[String], gen: &str, guard: &str) -> Result<(), StoreError> {
    let (parts, manifest) = encode(settings, updated, gen).map_err(StoreError::Failed)?;
    let inbox = inbox(c).map_err(StoreError::Failed)?;
    let mut patch = Map::new();
    let fresh = format!("{}{gen}.", part_prefix());
    for k in old { if !k.starts_with(&fresh) { patch.insert(format!("metadata/{k}"), Value::Null); } }
    for (k, v) in &parts { patch.insert(format!("metadata/{k}"), v.clone()); }
    patch.insert(format!("metadata/{}", manifest_key()), manifest);
    let mut args = json!({"accountId": c.account, "update": { inbox.clone(): patch }});
    args["ifInState"] = json!(guard);
    let r = c.request(json!([["Mailbox/set", args, "s"]])).map_err(StoreError::Failed)?;
    set_answer(&r, &inbox)
}

const NOT_READY: &str = "Settings sync is waiting for the server copy to finish loading.";
const NEWER: &str = "Another computer synced these settings with a newer mdmail. Update mdmail here to sync again.";
/// Maximum guarded writes in one push.
const GUARDED_TRIES: usize = 4;

/// Run `f` on the settings and this device's sync state under their locks; `f` says whether it
/// changed the settings (to save them).
type Access<'a> = dyn FnMut(&mut dyn FnMut(&mut Map<String, Value>, &mut DeviceState) -> bool) + 'a;

/// One push for `owner`: read the server's copy (a newer format is never overwritten), merge a
/// newer one in, write in the state it was read at, and acknowledge what was sent. On a
/// stateMismatch it reads, merges and tries again. Exhaustion leaves edits queued.
/// Ok(false) means the local settings belong to a different owner.
fn push_core(c: &Client, owner: &str, acct: &str, keep_cross: bool, now: &dyn Fn() -> i64, access: &mut Access) -> Result<bool, String> {
    for _ in 0..GUARDED_TRIES {
        let f = fetch(c)?;
        match f.remote {
            Remote::Newer => return Err(NEWER.into()),
            Remote::NotReady => return Err(NOT_READY.into()),
            _ => {}
        }
        let mut job = None;
        access(&mut |prefs, st| {
            job = st.prepare(prefs, owner, acct, &f.remote, now(), keep_cross);
            job.as_ref().is_some_and(|p| p.changed)
        });
        let Some(p) = job else { return Ok(false) };
        if p.sent.is_empty() && f.remote != Remote::Nothing { return Ok(false); }
        let guard = f.state.as_deref().ok_or("The server did not return the Inbox state.")?;
        match store(c, &p.blob, &p.updated, &f.parts, guard) {
            Ok(()) => {
                access(&mut |_, st| { st.pushed(owner, acct, &p); false });
                return Ok(true);
            }
            Err(StoreError::Changed) => continue,
            Err(StoreError::Failed(e)) => return Err(e),
        }
    }
    Err("The server kept refusing the settings.".into())
}

// ---------------------------------------------------------------- the running program

/// The account signed in now, for the sync.
#[derive(Clone)]
struct Active { client: std::sync::Arc<Client>, owner: String, acct: String, gen: u64, settled: bool, blocked: bool }

static STATE: std::sync::Mutex<Option<DeviceState>> = std::sync::Mutex::new(None);
static ACTIVE: std::sync::Mutex<Option<Active>> = std::sync::Mutex::new(None);
static NOTE: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);
static LAST_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(not(test))]
static PUSH_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PUSHING: std::sync::Mutex<()> = std::sync::Mutex::new(());
static MIGRATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Flushes of an outgoing account still running: a pull waits for them.
static FLUSHING: std::sync::Mutex<u32> = std::sync::Mutex::new(0);
static FLUSHED: std::sync::Condvar = std::sync::Condvar::new();
type Applied = Box<dyn Fn() + Send + Sync>;
static ON_APPLIED: std::sync::OnceLock<Applied> = std::sync::OnceLock::new();

const UNSUPPORTED: &str = "Not available: this server keeps no account metadata (Stalwart 1.0 or later does), so your settings stay on this computer.";
const ADDRESS_LIMIT: &str = "Only 20 entries fit in My other addresses. Extra addresses from settings sync were left out.";
const BLOCKED: &str = "Paused: this account's settings could not be read while another account's were here. mdmail shows the default settings and tries again at the next sign-in.";
const FROZEN: &str = "Paused: mdmail could not read your settings file when it started, so nothing is synced until you restart it.";
const ABOUT: &str = "Your other computers signed in to this account get the same mdmail settings, kept in your account on the server (anyone you share your Inbox with can read them). Sign-ins, trusted senders, remote content, warnings and this computer's desktop settings stay here.";

/// The row's text: what the sync does (or why it cannot), and the last push's error.
fn describe(note: Option<&str>, err: Option<&str>) -> String {
    let base = note.unwrap_or(ABOUT).to_string();
    match err { Some(e) => format!("{base} Last sync failed: {e}"), None => base }
}

/// The Settings > About row's description.
pub fn row_desc() -> String {
    if frozen() { return FROZEN.to_string(); }
    let note = *NOTE.lock().unwrap_or_else(|e| e.into_inner());
    let err = LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let limited = with_state(|st| st.address_limit);
    let mut message = describe(note, err.as_deref());
    if limited { message.push(' '); message.push_str(ADDRESS_LIMIT); }
    message
}

fn state_path() -> std::path::PathBuf { crate::account_data_dir().join("settings-sync.json") }

/// Write the state file whole or not at all (a temporary file renamed over it).
fn write_state(v: &Value) {
    // the settings it describes are not the user's this session (see `frozen`): the file stays
    if frozen() { return; }
    #[cfg(test)]
    STATE_WRITES.with(|n| n.set(n.get() + 1));
    #[cfg(not(test))]
    {
        let _ = std::fs::create_dir_all(crate::account_data_dir());
        let tmp = crate::account_data_dir().join("settings-sync.json.tmp");
        if std::fs::write(&tmp, v.to_string()).is_ok() { let _ = std::fs::rename(&tmp, state_path()); }
    }
    #[cfg(test)]
    let _ = v;
}

fn persist(st: &DeviceState) { write_state(&st.to_json()); }

/// What the file says while changed settings are not on disk yet: nobody's and blocked, with the
/// base from before, so after a crash in between any pull resets first and nothing counts as
/// newer. The real state is written after `Settings::flush`.
fn interim(old_base: Option<String>) -> Value { json!({"owner": null, "blocked": true, "base": old_base, "dirty": {}}) }

fn persist_interim(old_base: Option<String>, st: &DeviceState) {
    let mut state = interim(old_base);
    state["pending"] = json!(st.pending);
    write_state(&state);
}

/// Run `f` on this device's sync state (loaded on first use). Lock order: the live settings, then
/// this; never take the live settings inside `f`.
fn with_state<T>(f: impl FnOnce(&mut DeviceState) -> T) -> T {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = g.get_or_insert_with(|| {
        let v = std::fs::read_to_string(state_path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        DeviceState::from_json(&v)
    });
    f(st)
}

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// The settings file could not be read when this session started, so the settings here are the
/// defaults, not the user's ([`crate::settings::unsaved_session`]): the sync neither pulls (a pull
/// would be saved over nothing), pushes (it would send the defaults, and changes left marked from
/// the last session, at their default values) nor writes settings-sync.json (it would name an
/// owner for settings that are still another's on disk). Every entry point checks it.
fn frozen() -> bool { crate::settings::unsaved_session() }

#[cfg(test)]
thread_local! {
    /// Tests: how often this thread wrote (or would have written) settings-sync.json.
    static STATE_WRITES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub(crate) fn migrated() -> bool { crate::settings::bool_pref(FILES_MIGRATED, false) }

fn inbox_enabled() -> bool { !crate::settings::bool_pref(DISABLED_KEY, false) }

fn disabled() -> bool {
    frozen() || migrated() || MIGRATING.load(std::sync::atomic::Ordering::SeqCst)
        || !inbox_enabled()
}

/// Freeze Inbox I/O during the switch to Files. When Inbox sync is on, a write already in
/// flight finishes before import. If Files fails, the Inbox switch still controls syncing.
pub(crate) struct Handoff {
    _writes: Option<std::sync::MutexGuard<'static, ()>>,
    use_inbox: bool,
    pub(crate) flush_error: Option<String>,
}

pub(crate) struct LocalPending {
    pub(crate) owner: String,
    pub(crate) key: String,
    pub(crate) common: Value,
    pub(crate) value: Option<Value>,
    edited_at: i64,
}

#[cfg(test)]
impl LocalPending {
    pub(crate) fn new(owner: &str, key: &str, common: Value, value: Option<Value>) -> Self {
        LocalPending { owner: owner.into(), key: key.into(), common, value, edited_at: 0 }
    }
}

pub(crate) fn log_handoff_error(message: &str) {
    let path = crate::config_dir().join("device-sync-migration.log");
    let line = format!("{} {message}\n", chrono::Utc::now().to_rfc3339());
    use std::io::Write;
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = log.write_all(line.as_bytes());
    }
}

pub(crate) fn begin_handoff() -> Result<Handoff, String> {
    let use_inbox = inbox_enabled();
    let active = if use_inbox {
        wait_flushes(std::time::Duration::from_secs(10));
        pending_push()
    } else { None };
    let mut handoff = pause_inbox();
    if handoff.uses_inbox() != use_inbox || inbox_enabled() != use_inbox {
        return Err("The Inbox sync switch changed. Retry Files migration.".into());
    }
    if let Some(active) = active.filter(|a| current(a.gen)) {
        // A legacy push merges Inbox edits before the write. Stage it on a copy so the
        // local values and journal survive until Files commits, even if either write fails.
        let (mut prefs, mut state) = crate::settings::with_live(|s| {
            with_state(|st| (s.prefs.clone(), st.clone()))
        });
        let mut access = |f: &mut dyn FnMut(&mut Map<String, Value>, &mut DeviceState) -> bool| {
            f(&mut prefs, &mut state);
        };
        if let Err(error) = push_core(&active.client, &active.owner, &active.acct, keep_cross(), &now_ms, &mut access) {
            let message = format!("Could not send pending Inbox settings before migration: {error}");
            log_handoff_error(&message);
            handoff.flush_error = Some(message);
        }
    }
    Ok(handoff)
}

fn pause_inbox() -> Handoff {
    let use_inbox = inbox_enabled();
    let guard = use_inbox.then(|| PUSHING.lock().unwrap_or_else(|e| e.into_inner()));
    MIGRATING.store(true, std::sync::atomic::Ordering::SeqCst);
    Handoff { _writes: guard, use_inbox, flush_error: None }
}

impl Handoff {
    pub(crate) fn uses_inbox(&self) -> bool { self.use_inbox }

    pub(crate) fn still_current(&self) -> bool {
        self.use_inbox == inbox_enabled()
    }

    /// The journal identifies edits that did not reach the Inbox and need to go to Files. Its
    /// common values identify edits within a list or map without deleting unrelated Files items.
    pub(crate) fn pending_local(&self, client: &Client) -> Vec<LocalPending> {
        let mut edits = pending_local(client);
        edits.sort_by(|a, b| (a.edited_at, &a.owner, &a.key).cmp(&(b.edited_at, &b.owner, &b.key)));
        edits
    }

    pub(crate) fn complete(&self) -> bool {
        crate::settings::Settings::put(FILES_MIGRATED, Some(json!(true)));
        crate::settings::Settings::flush_checked()
    }
}

fn pending_local(client: &Client) -> Vec<LocalPending> {
    let target = client.account_scope();
    let prefs = crate::settings::snapshot();
    with_state(|st| {
        let relevant = |owner: &str| owner == target || st.active.as_deref() == Some(owner);
        let mut marked = std::collections::BTreeMap::new();
        for (owner, saved) in st.pending.iter().filter(|(owner, _)| relevant(owner)) {
            for (key, stamp) in saved["dirty"].as_object().into_iter().flatten().filter(|(key, _)| is_synced(key)) {
                marked.insert((owner.clone(), key.clone()), LocalPending {
                    owner: owner.clone(), key: key.clone(), common: saved["common"][key].clone(),
                    value: saved["values"].get(key).cloned(), edited_at: stamp.as_i64().unwrap_or_default(),
                });
            }
        }
        if let Some(owner) = st.owner.as_ref().filter(|owner| relevant(owner) && !st.blocked) {
            let current = view(&prefs, Some(owner));
            for (key, stamp) in st.dirty.iter().filter(|(key, _)| is_synced(key)) {
                marked.entry((owner.clone(), key.clone())).or_insert_with(|| LocalPending {
                    owner: owner.clone(), key: key.clone(), common: st.common.get(key).cloned().unwrap_or_default(),
                    value: Some(current.get(key).cloned().unwrap_or_default()), edited_at: stamp.as_i64().unwrap_or_default(),
                });
            }
        }
        marked.into_values().collect()
    })
}

impl Drop for Handoff {
    fn drop(&mut self) {
        MIGRATING.store(false, std::sync::atomic::Ordering::SeqCst);
        if !disabled() && ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            std::thread::spawn(restart);
        }
    }
}

/// Whether an account's settings are pulled: the server keeps metadata and the switch is on.
fn may_pull(supported: bool, disabled: bool) -> bool { supported && !disabled }

/// Whether a push may go to the account signed in: its pull settled without being blocked, the
/// server keeps metadata and the switch is on (the owner check is [`DeviceState::prepare`]'s).
fn may_push(settled: bool, blocked: bool, supported: bool, disabled: bool) -> bool { settled && !blocked && may_pull(supported, disabled) }

/// At start, with the settings as loaded; and what redraws the window after a pull changed them.
pub fn init(prefs: &Map<String, Value>, on_applied: Applied) {
    if frozen() { return; }
    with_state(|st| st.start(prefs));
    let _ = ON_APPLIED.set(on_applied);
}

fn applied() { if let Some(f) = ON_APPLIED.get() { f(); } }

/// Every settings save (under the live settings' lock): a change to a synced key is recorded and
/// pushed a few seconds later; switching the sync back on pulls.
#[cfg_attr(test, allow(dead_code))]
pub fn local_saved(prefs: &Map<String, Value>) {
    if frozen() || crate::settings::get_bool(prefs, FILES_MIGRATED, false) { return; }
    let s = with_state(|st| {
        let keep = st.active.is_some() && keep_cross();
        let s = st.saved_for(prefs, now_ms(), keep);
        if s.dirty || s.holder { persist(st); }
        s
    });
    if s.toggled == Some(false) { std::thread::spawn(restart); }
    #[cfg(not(test))]
    if s.dirty { schedule_push(); }
}

fn keep_cross() -> bool { crate::oauth::login_keys().len() > 1 }

/// A sign-in, a restored session or an account switch: pull for `c` in the background. Nothing
/// is pushed for it until this pull has settled.
pub fn begin(c: std::sync::Arc<Client>) {
    if let Some(a) = activate(c) { std::thread::spawn(move || pull(a)); }
}

#[cfg(test)]
pub(crate) fn begin_for_migration_test(c: std::sync::Arc<Client>) {
    init(&crate::settings::snapshot(), Box::new(|| {}));
    if let Some(a) = activate(c) { pull(a); }
}

fn activate(c: std::sync::Arc<Client>) -> Option<Active> {
    if frozen() || migrated() { return None; }
    let gen = GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let ok = supported(&c);
    *NOTE.lock().unwrap_or_else(|e| e.into_inner()) = if ok { None } else { Some(UNSUPPORTED) };
    *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let a = Active { owner: c.account_scope(), acct: crate::identities::account_key(&c.username, &c.base), client: c, gen, settled: false, blocked: false };
    crate::settings::with_live(|s| {
        if !current(gen) { return; }
        let migrated = with_state(|st| {
            st.activate(Some(&a.owner));
            let migrated = st.migrate_folder_appearance(&mut s.prefs, &a.owner);
            st.start(&s.prefs);
            migrated
        });
        if migrated { s.save(); }
    });
    if !current(gen) { return None; }
    *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(a.clone());
    may_pull(ok, disabled()).then_some(a)
}

/// Nothing more goes to (or comes from) the account that was in.
fn end() {
    GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    with_state(|st| st.activate(None));
}

/// The session ended without a sign-out (its sign-in was turned down): nothing more goes to or
/// comes from the account, and what waits is not flushed (the server would refuse it).
pub fn stop() {
    if frozen() { return; }
    end();
}

fn current(gen: u64) -> bool { GEN.load(std::sync::atomic::Ordering::SeqCst) == gen }

/// Run `f` on a worker thread that pulls wait for (see [`wait_flushes`]).
fn counted(f: impl FnOnce() + Send + 'static) {
    *FLUSHING.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    std::thread::spawn(move || {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let mut n = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
        *n = n.saturating_sub(1);
        FLUSHED.notify_all();
    });
}

/// Wait (at most `max`) until the flushes of accounts being left are done.
pub fn wait_flushes(max: std::time::Duration) {
    let g = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    let _ = FLUSHED.wait_timeout_while(g, max, |n| *n > 0);
}

/// The account signed in, when it has changes waiting to be pushed and may get them.
fn pending_push() -> Option<Active> {
    let a = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    if !may_push(a.settled, a.blocked, supported(&a.client), disabled()) { return None; }
    let keep = keep_cross();
    with_state(|st| st.owner.as_deref() == Some(a.owner.as_str()) && !st.blocked && st.has_pending(keep)).then_some(a)
}

/// Before an account switch (Bulwark flushSync): the changes still waiting for the debounce go
/// to the account being left now, on a worker thread; the next account's pull waits for it.
pub fn flush() {
    if frozen() { return; }
    if let Some(a) = pending_push() { counted(move || push_as(&a, false)); }
}

/// Flush settings for the account whose view is being left.
pub fn leave() {
    if frozen() { return; }
    let pending = pending_push();
    end();
    if let Some(p) = pending { counted(move || push_as(&p, false)); }
}

/// Give settings from this login a chance to reach its server before erasing credentials.
pub fn flush_before_removal(login: &str, max: std::time::Duration) -> std::io::Result<usize> {
    if migrated() { return Ok(0); }
    if let Some(active) = pending_push().filter(|active| active.client.login_key() == login) {
        counted(move || push_as(&active, false));
        wait_flushes(max);
    }
    checked_state(&state_path())?;
    Ok(crate::settings::with_live(|settings| with_state(|state| {
        if state.owner.as_deref().is_some_and(|owner| color_login(owner) == login) {
            state.remember_pending(&settings.prefs);
        }
        pending_count(login, state)
    })))
}

fn pending_count(login: &str, state: &DeviceState) -> usize {
    state.pending.iter().filter(|(owner, _)| color_login(owner) == login)
        .filter_map(|(_, pending)| pending["dirty"].as_object())
        .flat_map(|dirty| dirty.keys()).filter(|key| journal_key(key))
        .collect::<std::collections::HashSet<_>>().len()
}

fn discard_login(state: &mut DeviceState, login: &str) {
    state.pending.retain(|owner, _| color_login(owner) != login);
    state.address_common.remove(login);
    if state.owner.as_deref().is_some_and(|owner| color_login(owner) == login) {
        state.owner = None;
        state.dirty.clear();
        state.reset_base();
        state.blocked = true;
    }
}

pub fn removal_warning(count: usize) -> String {
    if count == 1 {
        "1 settings change hasn't reached the server.\nIt will be lost if you sign out now.".into()
    } else {
        format!("{count} settings changes haven't reached the server.\nThey will be lost if you sign out now.")
    }
}

fn checked_state(path: &std::path::Path) -> std::io::Result<Option<DeviceState>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let value: Value = serde_json::from_str(&text)?;
    if !value.is_object() { return Err(std::io::Error::other("Invalid settings sync state")); }
    Ok(Some(DeviceState::from_json(&value)))
}

pub fn forget_login(login: &str) -> bool {
    let path = state_path();
    let mut cached = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(disk) = checked_state(&path) else { return false; };
    if let Some(mut disk) = disk {
        discard_login(&mut disk, login);
        let value = disk.to_json();
        if crate::settings::write_file(&path, value.as_object().unwrap()).is_err() { return false; }
    }
    if let Some(state) = cached.as_mut() { discard_login(state, login); }
    true
}

/// The removal journal stays pending until prefs and sync state are both durable.
pub fn finish_sign_out() -> bool {
    finish_sign_out_at(&state_path(), || {
        if frozen() { return false; }
        crate::settings::with_live(|s| { if reset_last_login(&mut s.prefs) { s.save(); } });
        crate::settings::Settings::flush_checked()
    })
}

fn reset_last_login(prefs: &mut Map<String, Value>) -> bool {
    let before = prefs.len();
    prefs.retain(|key, _| !PER_ACCOUNT.contains(&key.as_str()) && !crate::folders::APPEARANCE_KEYS.contains(&key.as_str())
        && !LOGIN_LIST_KEYS.contains(&key.as_str()) && !matches!(key.as_str(), crate::calendar::SHARED_COLORS | "birthdayCalendarColor"));
    let cleared = prefs.len() != before;
    let synced = !crate::settings::get_bool(prefs, FILES_MIGRATED, false)
        && prefs.get(DISABLED_KEY) != Some(&json!(true)) && reset_synced(prefs, false);
    cleared || synced
}

fn finish_sign_out_at(path: &std::path::Path, reset: impl FnOnce() -> bool) -> bool {
    if !reset() { return false; }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if crate::signout::remove_any(path).is_err() { return false; }
    *state = None;
    true
}

#[test]
fn a_failed_reset_keeps_pending_settings_for_the_removal_retry() {
    let path = std::env::temp_dir().join(crate::login_store::new_id());
    std::fs::write(&path, b"{}").unwrap();
    assert!(!finish_sign_out_at(&path, || false));
    assert_eq!(std::fs::read(&path).unwrap(), b"{}");
    assert!(finish_sign_out_at(&path, || true));
    assert!(!path.exists());
}

fn forget(owner: &str) {
    if frozen() { return; }
    let mut done = false;
    crate::settings::with_live(|s| {
        let off = s.prefs.get(DISABLED_KEY) == Some(&json!(true));
        done = with_state(|st| {
            let old = st.base.clone();
            let d = st.forget(&mut s.prefs, owner, off);
            if d { persist_interim(old, st); }
            d
        });
        if done { s.save(); }
    });
    if done {
        crate::settings::Settings::flush();
        with_state(|st| persist(st));
        applied();
    }
}

/// The sync was switched back on: pull again for the account signed in.
fn restart() {
    if disabled() { return; }
    let a = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(a) = a { begin(a.client); }
}

fn pull(a: Active) {
    if disabled() { return; }
    // a restored session can sign in before the window set up the live settings
    for _ in 0..600 {
        if ON_APPLIED.get().is_some() { break; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // the account just left gets its waiting changes first
    wait_flushes(std::time::Duration::from_secs(10));
    if disabled() || !current(a.gen) { return; }
    let remote = fetch(&a.client).map(|f| f.remote);
    let keep = keep_cross();
    let mut out = None;
    crate::settings::with_live(|s| {
        if disabled() || !current(a.gen) { return; }
        let r = with_state(|st| {
            let old = st.base.clone();
            let was_blocked = st.blocked;
            let r = st.settle(&mut s.prefs, &a.owner, &a.acct, remote, keep);
            if r.owner_changed || (!was_blocked && st.blocked) { persist_interim(old, st); }
            else if !r.changed { persist(st); }
            r
        });
        if r.changed { s.save(); }
        out = Some(r);
    });
    let Some(r) = out else { return };
    if r.owner_changed || r.changed {
        // the owner is written only once the settings it describes are on disk
        crate::settings::Settings::flush();
        with_state(|st| persist(st));
    }
    if let Some(x) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|x| x.gen == a.gen) {
        x.settled = true;
        x.blocked = r.blocked;
    }
    if r.blocked { *NOTE.lock().unwrap_or_else(|e| e.into_inner()) = Some(BLOCKED); }
    if r.changed { applied(); }
    if r.push && !disabled() { push_as(&a, true); }
}

#[cfg(not(test))]
fn schedule_push() {
    let seq = PUSH_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(DEBOUNCE);
        if PUSH_SEQ.load(std::sync::atomic::Ordering::SeqCst) == seq { push_now(); }
    });
}

/// The debounced push to the account signed in, if its pull settled.
#[cfg_attr(test, allow(dead_code))]
fn push_now() {
    if frozen() { return; }
    if let Some(a) = pending_push() { push_as(&a, true); }
}

/// Push to `a` (one push at a time). `check_gen`: only while `a` is still the account signed in
/// (a flush of the account being left goes regardless; the owner check still holds).
fn push_as(a: &Active, check_gen: bool) {
    if push_as_checked(a, check_gen) == Ok(true) && crate::settings::bool_pref(crate::device_sync::ENABLED, false) {
        crate::device_sync::changed();
    }
}

fn push_as_checked(a: &Active, check_gen: bool) -> Result<bool, String> {
    if disabled() { return Ok(false); }
    let _one = PUSHING.lock().unwrap_or_else(|e| e.into_inner());
    if disabled() || (check_gen && !current(a.gen)) { return Ok(false); }
    let keep = keep_cross();
    let gen = a.gen;
    let mut redraw = false;
    let mut access = |f: &mut dyn FnMut(&mut Map<String, Value>, &mut DeviceState) -> bool| {
        let mut changed = false;
        crate::settings::with_live(|s| {
            if disabled() || (check_gen && !current(gen)) { return; }
            changed = with_state(|st| {
                let c = f(&mut s.prefs, st);
                if !c { persist(st); }
                c
            });
            if changed { s.save(); }
        });
        if changed {
            redraw = true;
            crate::settings::Settings::flush();
            with_state(|st| persist(st));
        }
    };
    let res = push_core(&a.client, &a.owner, &a.acct, keep, &now_ms, &mut access);
    if redraw { applied(); }
    // a failed write keeps the changes marked: the next change or sign-in sends them
    *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = res.as_ref().err().cloned();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn obj(v: Value) -> Map<String, Value> { v.as_object().cloned().unwrap() }

    #[test]
    fn tell_accounts_apart_and_all_mail_sync_with_their_neighbours() {
        // the select stores dot / tint / none, Bulwark a boolean: those pass, nothing else does
        for mark in [json!("dot"), json!("tint"), json!("none"), json!(true), json!(false)] {
            let v = obj(json!({"tintListRowsByAccount": mark}));
            assert_eq!(validate(&v), v, "{mark}");
        }
        for bad in [json!("garbage"), json!(1)] {
            assert!(validate(&obj(json!({"tintListRowsByAccount": bad}))).is_empty(), "{bad}");
        }
        // the retired dot switch is still accepted from older devices
        assert_eq!(validate(&obj(json!({"showAccountDot": false}))).len(), 1);
        // All mail's switch syncs like Unified mailbox, and stays per device with several logins
        let all = crate::shared_mail::ALL_VIEW;
        assert_eq!(validate(&obj(json!({ (all): true }))).len(), 1);
        for key in ["enableUnifiedMailbox", all] {
            assert!(inbox_syncs(key, false), "{key}");
            assert!(!inbox_syncs(key, true), "{key}");
        }
    }
    fn blob(settings: Value, updated: &str) -> Remote {
        Remote::Blob { manifest: Manifest { updated: updated.into(), updated_ms: ms_of(updated).unwrap(), gen: "ab".into() }, settings: validate(&obj(settings)), opaque: Map::new() }
    }
    fn meta_of(entries: &[(String, Value)], manifest: &Value) -> Value {
        let mut m = Map::new();
        for (k, v) in entries { m.insert(k.clone(), v.clone()); }
        m.insert(manifest_key(), manifest.clone());
        Value::Object(m)
    }
    /// A device whose settings are `owner`'s, with `owner` signed in.
    fn state(owner: Option<&str>, base: Option<&str>) -> DeviceState {
        let mut st = DeviceState { owner: owner.map(String::from), base: base.map(String::from), ..Default::default() };
        st.activate(owner);
        st.start(&Map::new());
        st
    }

    #[test]
    fn warm_and_cool_themes_survive_validate() {
        let raw = json!({"theme":"warm","accent":"#0f7b5f","accentCustom":"#7a3fbf","menuShadow":"none"});
        assert_eq!(Value::Object(validate(raw.as_object().unwrap())), raw);
        let cool = json!({"theme":"cool"});
        assert_eq!(Value::Object(validate(cool.as_object().unwrap())), cool);
    }

    #[test]
    fn a_blob_round_trips_through_parts_that_each_fit_an_entry() {
        // quotes, backslashes, control characters and non-ASCII all count as JSON spells them
        let mut s = Map::new();
        s.insert("emailKeywords".into(), json!((0..120).map(|i| json!({"id": format!("t{i}"), "label": format!("\"Tag\\ {i}\n\u{1}ünï ✓"), "color": "#ff0000"})).collect::<Vec<_>>()));
        s.insert("theme".into(), json!("dark"));
        let (parts, manifest) = encode(&s, "2026-11-25T10:00:00.000Z", "0a1b").unwrap();
        assert!(parts.len() > 1, "{}", parts.len());
        for (k, v) in &parts {
            assert!(v["d"].is_string(), "{k}");
            assert!(value_bytes(v) <= MAX_ENTRY_BYTES, "{k}");
            assert!(valid_metadata_key(k.strip_prefix("org.barbican.").unwrap()), "{k}");
        }
        assert!(manifest.is_object());
        assert_eq!(manifest["parts"], parts.len());
        let Remote::Blob { manifest: m, settings, .. } = decode(&meta_of(&parts, &manifest)) else { panic!() };
        assert_eq!(m.gen, "0a1b");
        assert_eq!(settings, s);
        assert_eq!(chunk(""), vec![String::new()]);
        // a piece never splits inside the budget wrongly: the exact budget fits, one more does not
        let exact = "a".repeat(MAX_ENTRY_BYTES - PART_WRAPPER_BYTES);
        assert_eq!(chunk(&exact).len(), 1);
        assert_eq!(chunk(&format!("{exact}\"")).len(), 2);
    }

    #[test]
    fn the_invitation_switch_syncs_as_a_setting_not_as_a_retired_value() {
        assert!(!crate::settings::retired_key("calendarInvitationParsingEnabled"));
        assert!(is_synced("calendarInvitationParsingEnabled"));
        let mut s = Map::new();
        s.insert("calendarInvitationParsingEnabled".into(), json!(false));
        let (parts, manifest) = encode(&s, "2026-12-09T10:00:00.000Z", "0a1c").unwrap();
        let Remote::Blob { settings, opaque, .. } = decode(&meta_of(&parts, &manifest)) else { panic!() };
        assert_eq!(settings.get("calendarInvitationParsingEnabled"), Some(&json!(false)));
        assert!(!opaque.contains_key("calendarInvitationParsingEnabled"), "not carried as opaque");
    }

    #[test]
    fn a_legacy_blob_with_string_parts_still_decodes() {
        let expected = blob(json!({"theme":"light"}), "2026-11-25T10:00:00.000Z");
        let text = r#"{"format":1,"settings":{"theme":"light"}}"#;
        let manifest = json!({"format":1, "gen":"ab", "updatedAt":"2026-11-25T10:00:00.000Z",
            "parts":2, "bytes":text.len(), "sha256":sha256_hex(text)});
        let (first, second) = text.split_at(15);
        let parts = [(part_key("ab", 0), json!(first)), (part_key("ab", 1), json!(second))];
        assert_eq!(decode(&meta_of(&parts, &manifest)), expected);
    }

    #[test]
    #[ignore = "needs a disposable loopback Stalwart with the Alice fixture"]
    fn live_inbox_metadata_object_parts_round_trip() {
        let password = std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("set the disposable fixture password");
        let client = crate::live_stalwart::connect_at(crate::live_stalwart::settings_port(), "alice@barbican.test", &password);
        let folder = inbox(&client).unwrap();
        let before = fetch(&client).unwrap();
        assert_eq!(before.remote, Remote::Nothing, "use an empty test fixture");
        let response = client.request(json!([["Mailbox/set", {
            "accountId": client.account, "update": {(folder.clone()): {
                (format!("metadata/{}", part_key("dead", 0))): "invalid string part"
            }}
        }, "old"]])).unwrap();
        assert!(matches!(set_answer(&response, &folder), Err(StoreError::Failed(error)) if error.contains("Namespace values must be objects")));
        let before = fetch(&client).unwrap();
        let settings = obj(json!({"theme":"dark", "density":"compact"}));
        store(&client, &settings, "2026-11-25T10:00:00.000Z", &[], before.state.as_deref().unwrap()).unwrap();
        let result = fetch(&client).unwrap();
        let mut patch: Map<_, _> = result.parts.iter().map(|key| (format!("metadata/{key}"), Value::Null)).collect();
        patch.insert(format!("metadata/{}", manifest_key()), Value::Null);
        let response = client.request(json!([["Mailbox/set", {
            "accountId":client.account, "ifInState":result.state,
            "update":{(folder.clone()):patch}
        }, "cleanup"]])).unwrap();
        set_answer(&response, &folder).unwrap();
        assert!(matches!(result.remote, Remote::Blob { settings: actual, .. } if actual == settings));
    }

    #[test]
    fn a_retired_dirty_value_is_parked_and_pushed_for_its_original_login() {
        let journal = json!({"owner":"A","dirty":{"letterSpacing":20,"pushRelayUrl":21},
            "pending":{"A":{"dirty":{"letterSpacing":20,"pushRelayUrl":21},
                "values":{"letterSpacing":{"original":"large"},"pushRelayUrl":"local-only"}}}});
        let mut state = DeviceState::from_json(&journal);
        let mut prefs = obj(json!({"letterSpacing":"stale-local"}));
        state.start(&prefs);
        assert!(state.dirty.contains_key("letterSpacing"));
        assert!(!state.dirty.contains_key("pushRelayUrl"));

        let switched = state.settle(&mut prefs, "B", "wire", Ok(Remote::Nothing), false);
        assert!(!switched.push);
        let other = state.prepare(&mut prefs, "B", "wire", &Remote::Nothing, 30, false).unwrap();
        assert!(!other.blob.contains_key("letterSpacing"));
        let remote = Remote::Blob {
            manifest: Manifest { updated: "2026-12-04T00:00:00Z".into(), updated_ms: 10, gen: "ab".into() },
            settings: Map::new(),
            opaque: obj(json!({"letterSpacing":"older-server","wordSpacing":"preserved"})),
        };
        assert!(state.settle(&mut prefs, "A", "wire", Ok(remote.clone()), false).push);
        assert_eq!(prefs["letterSpacing"], "stale-local");
        let push = state.prepare(&mut prefs, "A", "wire", &remote, 35, false).unwrap();
        assert_eq!(push.blob["letterSpacing"], json!({"original":"large"}));
        assert_eq!(push.blob["wordSpacing"], "preserved");
        assert_eq!(push.sent["letterSpacing"], 20);
        assert!(!push.blob.contains_key("pushRelayUrl"));
        state.pushed("A", "wire", &push);
        assert!(!state.dirty.contains_key("letterSpacing"));
        assert!(state.pending.get("A").is_none());
    }

    #[test]
    fn replacing_a_blob_keeps_only_known_retired_values_with_their_remote_account() {
        let raw = obj(json!({
            "theme": "dark",
            "letterSpacing": {"mode": "custom", "preset": [1, null]},
            "localOnlyOption": "remote",
            "ai.key": "excluded"
        }));
        let (parts, manifest) = encode(&raw, "2026-12-04T00:00:00Z", "ab").unwrap();
        let mut remote = decode(&meta_of(&parts, &manifest));
        let Remote::Blob { opaque, .. } = &mut remote else { panic!("expected a settings blob"); };
        assert_eq!(*opaque, obj(json!({"letterSpacing":raw["letterSpacing"]})));
        opaque.insert("localOnlyOption".into(), json!("remote"));
        opaque.insert("theme".into(), json!("old opaque value"));
        let mut prefs = obj(json!({"localOnlyOption": "local"}));
        let mut state = DeviceState { owner: Some("a".into()), ..Default::default() };
        let push = state.prepare(&mut prefs, "a", "wire-a", &remote, 0, false).unwrap();
        assert_eq!(prefs["theme"], "dark");
        assert_eq!(prefs["localOnlyOption"], "local");
        assert!(!prefs.contains_key("letterSpacing"));
        assert_eq!(push.blob["letterSpacing"], raw["letterSpacing"]);
        assert_eq!(push.blob["theme"], "dark");
        assert!(!push.blob.contains_key("localOnlyOption"));
        assert!(!push.blob.contains_key("ai.key"));

        state.owner = Some("b".into());
        let other = state.prepare(&mut prefs, "b", "wire-b", &Remote::Nothing, 0, false).unwrap();
        assert!(!other.blob.contains_key("letterSpacing"));
        assert!(!other.blob.contains_key("localOnlyOption"));
    }

    #[test]
    fn a_blob_over_20_kb_is_not_pushed_and_the_row_says_why() {
        // 64 KB of shared metadata per mailbox, with Bulwark's templates and two generations
        let mut big = Map::new();
        big.insert("x".into(), json!("y".repeat(MAX_BLOB_BYTES)));
        assert!(encode(&big, "2026-11-25T10:00:00.000Z", "aa").unwrap_err().contains("too big"));
        // escapes count: text under the cap whose stored JSON is over it is refused too
        let mut quoted = Map::new();
        quoted.insert("x".into(), json!("\"".repeat(MAX_BLOB_BYTES / 3)));
        assert!(encode(&quoted, "2026-11-25T10:00:00.000Z", "aa").is_err());
        let mut ok = Map::new();
        ok.insert("x".into(), json!("y".repeat(MAX_BLOB_BYTES - 200)));
        let (parts, _) = encode(&ok, "2026-11-25T10:00:00.000Z", "aa").unwrap();
        assert!(parts.len() <= MAX_PARTS && parts.iter().map(|p| crate::templates::value_bytes(&p.1)).sum::<usize>() <= MAX_BLOB_BYTES);
        let d = describe(None, Some("Your settings are too big to sync (25000 of 20480 bytes)."));
        assert!(d.contains("Sign-ins") && d.ends_with("Last sync failed: Your settings are too big to sync (25000 of 20480 bytes)."), "{d}");
        assert!(describe(Some(UNSUPPORTED), None).starts_with("Not available"));
        assert!(ABOUT.contains("share your Inbox"));
    }

    #[test]
    fn parts_that_do_not_match_the_manifest_are_not_applied() {
        let s = obj(json!({"theme": "light"}));
        let (parts, manifest) = encode(&s, "2026-11-25T10:00:00.000Z", "abcd").unwrap();
        assert!(matches!(decode(&meta_of(&parts, &manifest)), Remote::Blob { .. }));
        let mut other = parts.clone();
        other[0].1["d"] = json!(other[0].1["d"].as_str().unwrap().replace("light", "dark!"));
        assert_eq!(decode(&meta_of(&other, &manifest)), Remote::NotReady);
        assert_eq!(decode(&meta_of(&[], &manifest)), Remote::NotReady);
        let mut m = manifest.clone();
        m["parts"] = json!(MAX_PARTS + 1);
        assert_eq!(decode(&meta_of(&parts, &m)), Remote::NotReady);
        let mut m = manifest.clone();
        m["format"] = json!(0);
        assert_eq!(decode(&meta_of(&parts, &m)), Remote::NotReady);
        let mut m = manifest.clone();
        m["gen"] = json!("../x");
        assert_eq!(decode(&meta_of(&parts, &m)), Remote::NotReady);
        // a newer format, whatever else its manifest holds
        assert_eq!(decode(&meta_of(&[], &json!({"format": 2, "layout": "other"}))), Remote::Newer);
        assert_eq!(decode(&json!({"org.bulwarkmail.templates": {}})), Remote::Nothing);
        assert_eq!(decode(&Value::Null), Remote::Nothing);
    }

    #[test]
    fn only_allowlisted_keys_of_the_right_kind_are_taken() {
        let v = validate(&obj(json!({
            "theme": "dark", "density": "compact", "showPreview": false, "firstDayOfWeek": 0, "retentionTrashDays": 30,
            "calendarWorkingDays": [1, 2, 3], "hoverActions": ["delete", "star"], "subAddressDelimiter": "-",
            "fontSize": "large", "mailTextScale": 1.25, "underlineLinks": true, "showRowActionButton": null,
            // never applied, whatever a server copy says (the plugin keys are an older mdmail's)
            "enabledPlugins": ["evil"], "pluginBindings": {"evil": "C:/x.dll|h"}, "pluginGrants": {"evil": ["net"]}, "plugin:evil": true,
            "settingsSyncDisabled": true, "trustedSenders": ["a@example.test"], "externalContentPolicy": "allow",
            "pushRelayUrl": "https://relay.example.test", "proInterface": true, "ai.key": "k", "desktop.startAtLogin": true,
            "readReceiptResponse": "always", "externalRecipientConfirm": false, "externalSenderLabel": false, "showAvatarsInJunk": true,
            "deleteAction": "permanent", "permanentlyDeleteJunk": true, "sendConfirmation": false, "sendDelaySeconds": 0,
            "confirmBulkDelete": false, "debugMode": true,
            "accounts": [], "windowState": {}, "unknownThing": 1,
        })));
        for k in ["theme", "density", "showPreview", "firstDayOfWeek", "retentionTrashDays", "calendarWorkingDays", "hoverActions",
            "subAddressDelimiter", "fontSize", "mailTextScale", "underlineLinks", "showRowActionButton"] {
            assert!(v.contains_key(k), "{k} dropped");
        }
        assert_eq!(v.len(), 12, "{v:?}");
        for k in ["enabledPlugins", "pluginBindings", "pluginGrants", "settingsSyncDisabled", "trustedSenders", "externalContentPolicy",
            "pushRelayUrl", "gravatarAvatars", "senderFavicons", "doNotDisturb", "readReceiptResponse", "requestReadReceiptDefault", "requestDsnDefault",
            "externalRecipientConfirm", "externalSenderLabel", "showAvatarsInJunk", "deleteAction", "permanentlyDeleteJunk",
            "sendConfirmation", "sendDelaySeconds", "confirmDelete", "confirmArchive", "confirmBulkDelete", "attachmentReminderEnabled",
            "emptySubjectWarningEnabled", "placeholderWarningEnabled", "phishingReportAddress", "debugMode", "proofreading"] {
            assert!(!is_synced(k), "{k}");
            assert!(!blob_for(&obj(json!({k: true})), "a", "owner-a").contains_key(k), "{k} pushed");
        }
        assert!(is_synced("showPreview") && is_synced("preferredIdentityIds") && is_synced("theme"));
        // Settings > Folders > Email tags: Show tags as a tree travels with the other settings,
        // and a tag made there (a nested one) inside emailKeywords
        assert!(is_synced("nestedTags") && is_synced(crate::tags::KEY));
        assert!(blob_for(&obj(json!({"nestedTags": true})), "a", "owner-a")["nestedTags"] == json!(true));
        let tags = json!([{"id": "work", "label": "Work", "color": "blue"},
            {"id": "work/clients", "label": "Clients", "color": "indigo"}]);
        assert_eq!(validate(&obj(json!({"emailKeywords": tags.clone()}))).get("emailKeywords"), Some(&tags));
        // the blob carries the login's own list (emailKeywords is keyed by login on this device)
        let keyed = json!({"login-a": tags.clone()});
        assert_eq!(blob_for(&obj(json!({"emailKeywords": keyed})), "a", "login-a")["emailKeywords"], tags);
        // an entry with no id is not a tag: the list is read by id, and parse drops it
        assert_eq!(crate::tags::parse(Some(&json!([{"label": "No id"}]))).len(), 0);
    }

    #[test]
    fn removed_settings_in_a_copy_are_ignored_and_never_published() {
        let mut copy = Map::new();
        for key in crate::settings::REMOVED_KEYS { copy.insert(key.to_string(), json!("on")); }
        copy.insert("theme".into(), json!("dark"));
        // a copy another device wrote with them: only the live setting is taken
        assert_eq!(validate(&copy), obj(json!({"theme": "dark"})));
        let mut prefs = obj(json!({"density": "compact", "focusRing": "thick", "proInterface": true}));
        let (changed, _) = merge(&mut prefs, &copy, &mut Map::new(), &mut Map::new(), 0, "acct", "owner", false);
        assert_eq!(changed, ["theme"]);
        assert_eq!(prefs["focusRing"], json!("thick"), "the local value is left alone");
        assert!(!prefs.contains_key("uiStyle"));
        // what this device holds of them is never carried to the account, nor kept pending
        for key in crate::settings::REMOVED_KEYS {
            assert!(!is_synced(key) && !journal_key(key), "{key}");
            assert!(!blob_for(&obj(json!({key: "on"})), "acct", "owner").contains_key(key), "{key} pushed");
        }
        // the Mountain View interface layout still travels: it decides the unread-first Inbox
        assert!(is_synced(crate::settings::INTERFACE_LAYOUT));
        assert!(!is_synced("mailLayoutHorizontal"));
    }

    #[test]
    fn wrong_types_and_oversized_values_are_dropped() {
        let v = validate(&obj(json!({
            "showPreview": "yes", "theme": "neon", "density": 3, "firstDayOfWeek": "x", "retentionTrashDays": 99999,
            "calendarWorkingDays": [1, 9], "hoverActions": ["delete", "rm -rf"], "subAddressDelimiter": "ab",
            "accentCustom": "z".repeat(MAX_TEXT_CHARS + 1), "folderIcons": [1],
            "emailKeywords": (0..MAX_ITEMS + 1).map(|i| json!(i)).collect::<Vec<_>>(), "toastDuration": 10,
        })));
        assert_eq!(v, obj(json!({"toastDuration": 10})));
        assert!(fits(&Kind::OneOf(vec![json!("10")]), &json!(10)));
        assert!(fits(&Kind::OneOf(vec![json!(1.0)]), &json!(1)));
    }

    #[test]
    fn offline_edits_warn_and_are_removed_only_for_the_confirmed_login() {
        let owner = "account:removed-login\nmail";
        let mut pending = state(Some(owner), None);
        pending.dirty.insert("theme".into(), json!(100));
        pending.remember_pending(&obj(json!({"theme":"dark"})));
        pending.pending.insert("account:other-login\nmail".into(), json!({"dirty":{"accent":90}}));
        assert_eq!(pending_count("removed-login", &pending), 1);
        assert_eq!(removal_warning(1).replace('\n', " "), "1 settings change hasn't reached the server. It will be lost if you sign out now.");
        assert!(pending.pending.contains_key(owner));
        discard_login(&mut pending, "removed-login");
        assert_eq!(pending_count("removed-login", &pending), 0);
        assert_eq!(pending_count("other-login", &pending), 1);
    }

    #[test]
    fn last_account_clears_account_settings_with_sync_off_or_on() {
        for off in [false, true] {
            let mut prefs = obj(json!({DISABLED_KEY:off,"theme":"dark","emailKeywords":[{"id":"secret-tag"}],
                "sharedCalendarColors":{"a|b|c":"#fff"},"birthdayCalendarColor":"#fff","folderIcons":{"one":"box"},
                "folderCountModes":{"one":"all"},"preferredIdentityIds":{"a":"from"},"allMailFolderIds":{"a":["inbox"]},
                "notificationMutes":{"mailboxes":{}}}));
            assert!(reset_last_login(&mut prefs));
            assert_eq!(prefs.contains_key("theme"), off);
            assert_eq!(prefs.keys().filter(|k| k.as_str() != "theme").map(String::as_str).collect::<std::collections::HashSet<_>>(),
                std::collections::HashSet::from(["notificationMutes", DISABLED_KEY]));
        }
    }

    #[test]
    fn folder_mutes_never_cross_the_sync_manifest() {
        let key = crate::folders::KEY_MUTES;
        let value = json!({"mailboxes":{"account:login-a\naccount/folder":true}});
        let mut prefs = obj(json!({key:value}));
        let remote = obj(json!({key:{"mailboxes":{}}}));
        assert!(!is_synced(key));
        assert!(!blob_for(&prefs, "account", "owner").contains_key(key));
        assert!(!validate(&remote).contains_key(key));
        merge(&mut prefs, &remote, &mut Map::new(), &mut Map::new(), 0, "account", "owner", false);
        assert_eq!(prefs[key], value);
    }

    #[test]
    fn calendar_colors_round_trip_only_the_logins_own_calendars() {
        let a = "account:login-a\nshared";
        let b = "account:login-b\nshared";
        let key = crate::calendar::SHARED_COLORS;
        let mut prefs = obj(json!({key: {"login-a|shared|cal":"#112233", "login-b|shared|cal":"#445566"}}));
        let push = blob_for(&prefs, "wire-a", a);
        assert_eq!(push[key], json!({"shared|cal":"#112233"}));
        assert_eq!(blob_for(&prefs, "wire-b", b)[key], json!({"shared|cal":"#445566"}));
        let merge_colors = |prefs: &mut Map<String, Value>, value| {
            merge(prefs, &obj(json!({key:value})), &mut Map::new(), &mut Map::new(), 0, "wire-a", a, false);
        };
        merge_colors(&mut prefs, json!({"shared|cal":"#778899", "login-b|shared|cal":"#ffffff"}));
        assert_eq!(prefs[key], json!({"login-a|shared|cal":"#778899", "login-b|shared|cal":"#445566"}));
        merge_colors(&mut prefs, Value::Null);
        reset_synced(&mut prefs, false);
        assert_eq!(prefs[key], json!({"login-b|shared|cal":"#445566"}));
    }

    #[test]
    fn a_push_carries_only_this_accounts_entry_and_nulls_for_defaults() {
        let prefs = obj(json!({"theme": "light", "enabledPlugins": ["p"], "preferredIdentityIds": {"owner-ann": "i1", "owner-bob": "i2"}}));
        let b = blob_for(&prefs, "ann@mail.example.test", "owner-ann");
        assert_eq!(b["theme"], "light");
        assert_eq!(b["preferredIdentityIds"], json!({"ann@mail.example.test": "i1"}));
        assert_eq!(b["showPreview"], Value::Null);
        assert!(!b.contains_key("enabledPlugins") && !b.contains_key(DISABLED_KEY));
        assert!(!blob_for(&prefs, "carl@example.test", "owner-carl").contains_key("preferredIdentityIds"));
        // the blob of every synced key at a value fits the cap with room for tags
        assert!(encode(&b, "2026-11-25T10:00:00.000Z", "aa").is_ok());
    }

    #[test]
    fn a_server_copy_with_old_plugin_keys_is_not_applied() {
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"enabledPlugins": [], "theme": "dark"}));
        let s = obj(json!({"enabledPlugins": ["evil"], "pluginBindings": {"evil": "x"}, "pluginGrants": {"evil": ["fs"]}, "theme": "light"}));
        let (parts, manifest) = encode(&s, "2026-11-25T10:00:00.000Z", "cd").unwrap();
        let r = st.settle(&mut prefs, "A", "ann@x", Ok(decode(&meta_of(&parts, &manifest))), false);
        assert!(r.changed);
        assert_eq!(prefs["theme"], "light");
        assert_eq!(prefs["enabledPlugins"], json!([]));
        assert!(!prefs.contains_key("pluginBindings") && !prefs.contains_key("pluginGrants"));
        let mut d = Map::new();
        assert!(merge(&mut prefs, &obj(json!({"enabledPlugins": ["evil"], "settingsSyncDisabled": true, "deleteAction": "permanent"})), &mut d, &mut Map::new(), 0, "a", "owner-a", false).0.is_empty());
    }

    #[test]
    fn nothing_stored_pushes_the_local_settings_of_a_device_that_never_synced() {
        let mut st = state(None, None);
        st.activate(Some("A"));
        let mut prefs = obj(json!({"theme": "light"}));
        let r = st.settle(&mut prefs, "A", "a", Ok(Remote::Nothing), false);
        assert_eq!(r, Settled { changed: false, push: true, blocked: false, owner_changed: true });
        assert_eq!(st.owner.as_deref(), Some("A"));
        let p = st.prepare(&mut prefs, "A", "a", &Remote::Nothing, 1_000, false).unwrap();
        assert_eq!(p.blob["theme"], "light");
    }

    #[test]
    fn another_accounts_settings_are_never_pushed_under_this_one() {
        // the device mirrors A; B signs in and has nothing stored: defaults, owner B, no push
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        st.activate(Some("B"));
        let mut prefs = obj(json!({"theme": "light", "density": "compact", "enabledPlugins": ["p"], "preferredIdentityIds": {"a@x": "i1"}}));
        st.dirty.insert("theme".into(), json!(5));
        let r = st.settle(&mut prefs, "B", "b@x", Ok(Remote::Nothing), false);
        assert_eq!(r, Settled { changed: true, push: false, blocked: false, owner_changed: true });
        assert!(!prefs.contains_key("theme") && !prefs.contains_key("density"));
        assert_eq!(prefs["enabledPlugins"], json!(["p"]), "device settings stay");
        assert_eq!(prefs["preferredIdentityIds"], json!({"a@x": "i1"}));
        assert!(st.dirty.is_empty() && st.base.is_none());
        // B's pull failed while A's settings were here: defaults, B holds them blocked
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"theme": "light"}));
        let r = st.settle(&mut prefs, "B", "b@x", Err("offline".into()), false);
        assert_eq!(r, Settled { changed: true, push: false, blocked: true, owner_changed: true });
        assert_eq!((st.owner.as_deref(), st.blocked), (Some("B"), true));
        assert!(prefs.is_empty());
        assert!(st.prepare(&mut prefs, "B", "b@x", &Remote::Nothing, 1, false).is_none(), "blocked: no push");
        assert!(st.prepare(&mut prefs, "A", "a@x", &Remote::Nothing, 1, false).is_none(), "not A's");
        // the same account's failed pull keeps everything (nothing pushed now)
        let mut st = state(None, None);
        let mut prefs = obj(json!({"theme": "light"}));
        let r = st.settle(&mut prefs, "A", "a", Ok(Remote::NotReady), false);
        assert!(!r.changed && !r.push && !r.blocked);
        assert_eq!((st.owner.as_deref(), prefs["theme"].as_str()), (Some("A"), Some("light")));
    }

    #[test]
    fn folder_sync_uses_flat_maps_without_sharing_mailbox_ids() {
        use crate::folders::{appearance_map, KEY_COUNT_MODES, KEY_ICONS};
        let mut prefs = obj(json!({KEY_ICONS: {"a": "legacy"}}));
        let settings = obj(json!({KEY_ICONS: {"a": "Star"}, KEY_COUNT_MODES: {"a": "none"}}));
        let mut dirty = Map::new();
        merge(&mut prefs, &settings, &mut dirty, &mut Map::new(), 0, "A", "owner-a", false);
        assert!(appearance_map(prefs.get(KEY_ICONS), "owner-b").is_none());
        assert_eq!(blob_for(&prefs, "B", "owner-b")[KEY_ICONS], Value::Null);

        reset_synced(&mut prefs, false);
        let other = obj(json!({KEY_ICONS: {"a": "Heart"}, KEY_COUNT_MODES: {"a": "all"}}));
        merge(&mut prefs, &other, &mut dirty, &mut Map::new(), 0, "B", "owner-b", false);
        for key in [KEY_ICONS, KEY_COUNT_MODES] {
            assert_eq!(blob_for(&prefs, "A", "owner-a")[key], settings[key]);
            assert_eq!(blob_for(&prefs, "B", "owner-b")[key], other[key]);
        }
        merge(&mut prefs, &obj(json!({KEY_ICONS: null})), &mut dirty, &mut Map::new(), 1, "B", "owner-b", false);
        assert_eq!(blob_for(&prefs, "A", "owner-a")[KEY_ICONS], settings[KEY_ICONS]);
        assert_eq!(blob_for(&prefs, "B", "owner-b")[KEY_ICONS], Value::Null);
    }

    #[test]
    fn private_tags_follow_each_login_even_when_sync_is_off() {
        let mut prefs = obj(json!({DISABLED_KEY: true}));
        let a = json!([{"id":"same","label":"A private"}]);
        let b = json!([{"id":"same","label":"B private"}]);
        let mut st = state(Some("A"), None);
        crate::tags::store(&mut prefs, "A", a.clone());
        st.activate(Some("B"));
        st.start(&prefs);
        assert!(crate::tags::value_for(prefs.get(crate::tags::KEY), "B").is_none());
        crate::tags::store(&mut prefs, "B", b.clone());
        assert_eq!(blob_for(&prefs, "wire", "B")[crate::tags::KEY], b);
        st.activate(Some("A"));
        st.start(&prefs);
        assert_eq!(view(&prefs, Some("A"))[crate::tags::KEY], a);
        merge(&mut prefs, &obj(json!({"emailKeywords": null})), &mut Map::new(), &mut Map::new(), 0, "wire", "B", false);
        assert_eq!(blob_for(&prefs, "wire", "A")[crate::tags::KEY], a);
    }

    #[test]
    fn malformed_synced_addresses_keep_valid_entries_and_merge_on_the_next_local_edit() {
        let key = crate::other_addresses::KEY;
        let owner = crate::login_store::account_scope("login-a", "jmap-a");
        let date = "2026-11-25T10:00:00.000Z";
        let later = "2026-11-25T10:01:00.000Z";
        let wire = obj(json!({(key):[" Existing@Example.test ",17,"bad address","remove@example.test"]}));
        let (parts, manifest) = encode(&wire, date, "ab").unwrap();
        let (mut prefs, mut device) = (Map::new(), state(Some(&owner), Some(date)));
        device.base_generation = Some("ab".into()); // persisted by an older build that skipped this key
        let remote = decode(&meta_of(&parts, &manifest));
        assert!(device.settle(&mut prefs, &owner, "wire", Ok(remote), false).changed);
        assert_eq!(crate::other_addresses::from_prefs(&prefs, "login-a"), ["existing@example.test", "remove@example.test"]);

        let edited = json!(["existing@example.test","local@example.test"]);
        assert!(store_login_list(&mut prefs, key, "login-a", edited));
        assert!(device.saved(&prefs, ms_of(later).unwrap() + 1).dirty);
        let wire = obj(json!({(key):["existing@example.test","remove@example.test",false,"remote@example.test"]}));
        let (parts, manifest) = encode(&wire, later, "ac").unwrap();
        let push = device.prepare(&mut prefs, &owner, "wire", &decode(&meta_of(&parts, &manifest)),
            ms_of(later).unwrap() + 2, false).unwrap();
        assert_eq!(push.blob[key], json!(["existing@example.test","remote@example.test","local@example.test"]));
        assert!(push.sent.contains_key(key));
    }

    #[test]
    fn an_address_deleted_without_a_journal_base_stays_deleted_across_login_switches() {
        let key = crate::other_addresses::KEY;
        let owner = crate::login_store::account_scope("login-a", "mail");
        let other = crate::login_store::account_scope("login-b", "mail");
        let mut prefs = Map::new();
        store_login_list(&mut prefs, key, "login-a", json!(["stay@example.test", "delete@example.test"]));
        let mut device = state(Some(&owner), None);
        device.start(&prefs);
        store_login_list(&mut prefs, key, "login-a", json!(["stay@example.test"]));
        assert!(device.saved(&prefs, 1).dirty);
        device.settle(&mut prefs, &other, "b", Ok(Remote::Nothing), false);
        let mut device = DeviceState::from_json(&device.to_json());
        let remote = blob(json!({(key):["stay@example.test", "delete@example.test", "new@example.test"]}), "2026-11-25T10:01:00.000Z");
        assert!(device.settle(&mut prefs, &owner, "a", Ok(remote), false).push);
        assert_eq!(crate::other_addresses::from_prefs(&prefs, "login-a"), ["stay@example.test", "new@example.test"]);
    }

    #[test]
    fn an_oversized_address_merge_reports_the_cap_and_a_legacy_backup_is_restorable() {
        let key = crate::other_addresses::KEY;
        let owner = crate::login_store::account_scope("login", "mail");
        let date = "2026-11-25T10:01:00.000Z";
        let addresses: Vec<_> = (0..21).map(|i| format!("a{i}@example.test")).collect();
        let mut prefs = Map::new();
        let mut device = state(Some(&owner), None);
        device.start(&prefs);
        store_login_list(&mut prefs, key, "login", json!([addresses[20]]));
        assert!(device.saved(&prefs, 1).dirty);
        let remote = blob(json!({(key):&addresses[..20]}), date);
        device.settle(&mut prefs, &owner, "mail", Ok(remote), false);
        assert!(device.address_limit);
        device.settle(&mut prefs, &owner, "mail", Err("offline".into()), false);
        assert!(device.address_limit);
        device.settle(&mut prefs, &owner, "mail", Ok(blob(json!({(key):&addresses[..20]}), date)), false);
        assert!(!device.address_limit);
        assert_eq!(crate::other_addresses::from_prefs(&prefs, "login"), addresses[..20]);
        let scope = crate::settings::CacheScope::new();
        crate::mail::set_view_login("login");
        let mut imported = crate::settings::Settings::load();
        assert_eq!(imported.import(&json!({"app":"mdmail", "settings":{(key):addresses}})).unwrap(), 0);
        assert_eq!(crate::other_addresses::from_prefs(&imported.prefs, "login"), addresses[..20]);
        drop(scope);
    }

    #[test]
    fn other_addresses_round_trip_only_the_syncing_login_and_keep_pending_edits() {
        let key = crate::other_addresses::KEY;
        let a = crate::login_store::account_scope("login-a", "jmap-a");
        let b = crate::login_store::account_scope("login-b", "jmap-b");
        let a_list = json!(["private-a@example.com"]);
        let b_list = json!(["private-b@example.org"]);
        let mut prefs = Map::new();
        store_login_list(&mut prefs, key, "login-a", a_list.clone());
        store_login_list(&mut prefs, key, "login-b", b_list.clone());
        let date = "2026-11-25T10:00:00.000Z";
        let wire = blob_for(&prefs, "wire-a", &a);
        assert_eq!(wire[key], a_list);
        let (parts, manifest) = encode(&wire, date, "ab").unwrap();
        let mut pulled = Map::new();
        let mut device = state(Some(&a), None);
        let remote = decode(&meta_of(&parts, &manifest));
        assert!(device.settle(&mut pulled, &a, "wire-a", Ok(remote.clone()), false).changed);
        assert_eq!(crate::other_addresses::from_prefs(&pulled, "login-a"), ["private-a@example.com"]);
        assert!(crate::other_addresses::from_prefs(&pulled, "login-b").is_empty());
        assert_eq!(blob_for(&prefs, "wire-b", &b)[key], b_list);

        // A removal is a pending null. A different login's pull keeps it parked for A.
        assert!(store_login_list(&mut pulled, key, "login-a", Value::Null));
        assert!(device.saved(&pulled, ms_of(date).unwrap() + 1).dirty);
        device.activate(Some(&b));
        device.start(&pulled);
        device.settle(&mut pulled, &b, "wire-b", Ok(blob(json!({key: b_list}), date)), false);
        assert_eq!(pending_count("login-a", &device), 1);
        device.activate(Some(&a));
        device.start(&pulled);
        assert!(device.settle(&mut pulled, &a, "wire-a", Ok(remote), false).push);
        assert_eq!(blob_for(&pulled, "wire-a", &a)[key], Value::Null);
        assert_eq!(blob_for(&pulled, "wire-b", &b)[key], b_list);
        pulled.insert(DISABLED_KEY.into(), json!(true));
        assert!(reset_last_login(&mut pulled));
        assert!(!pulled.contains_key(key));
    }

    #[test]
    fn editing_one_folder_after_upgrade_keeps_the_legacy_entries_in_the_push() {
        use crate::folders::{appearance_map, encode_icon, encode_count_mode, with_appearance_map, CountMode, KEY_COUNT_MODES, KEY_ICONS};
        let date = "2026-11-25T10:00:00.000Z";
        let flat = json!({"folderIcons": {"a": "Star", "c": "Heart"}, "folderCountModes": {"a": "none", "c": "unread"}});
        let mut prefs = obj(flat.clone());
        let remote = blob(flat, date);
        let mut st = state(Some("A"), Some(date));
        st.activate(Some("A"));
        assert!(st.migrate_folder_appearance(&mut prefs, "A"));
        st.start(&prefs);
        assert!(!st.settle(&mut prefs, "A", "a", Ok(remote.clone()), false).changed, "migration ran once");
        let icons = encode_icon(appearance_map(prefs.get(KEY_ICONS), "A"), "d", Some("Flag"));
        let modes = encode_count_mode(appearance_map(prefs.get(KEY_COUNT_MODES), "A"), "d", Some(CountMode::All));
        for (key, map) in [(KEY_ICONS, icons), (KEY_COUNT_MODES, modes)] {
            prefs.insert(key.into(), with_appearance_map(prefs.get(key), "A", map));
        }
        let now = ms_of(date).unwrap() + 100;
        assert!(st.saved(&prefs, now).dirty);
        let push = st.prepare(&mut prefs, "A", "a", &remote, now, false).unwrap();
        assert_eq!(push.blob[KEY_ICONS], json!({"a": "Star", "c": "Heart", "d": "Flag"}));
        assert_eq!(push.blob[KEY_COUNT_MODES], json!({"a": "none", "c": "unread", "d": "all"}));
    }

    #[test]
    fn a_switch_migrates_flat_appearance_for_the_remembered_owner_not_the_new_login() {
        use crate::folders::{appearance_map, with_appearance_map, KEY_ICONS};
        let hash = crate::retention::account_id("B");
        let mixed = with_appearance_map(Some(&json!({"a": "Star", &hash: "Flag"})), "B", json!({"a": "Heart"}));
        assert_eq!(mixed[&hash], "Flag", "scoped writes preserve strings even if an ID matches an account hash");
        let mut prefs = obj(json!({KEY_ICONS: mixed}));
        let mut st = state(Some("A"), None);
        st.activate(Some("B"));
        assert!(st.settle(&mut prefs, "B", "b", Ok(Remote::Nothing), false).changed);
        assert_eq!(appearance_map(prefs.get(KEY_ICONS), "A"), Some(&json!({"a": "Star", &hash: "Flag"})));
        assert_eq!(appearance_map(prefs.get(KEY_ICONS), "B"), Some(&json!({"a": "Heart"})));
    }

    #[test]
    fn a_change_made_while_blocked_never_reaches_the_other_account() {
        // A's settings here; B signs in and its pull fails: blocked for B
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light"}));
        st.start(&prefs);
        st.activate(Some("B"));
        st.settle(&mut prefs, "B", "b@x", Err("offline".into()), false);
        // B's edit is pending for B even though it cannot push yet.
        prefs.insert("density".into(), json!("compact"));
        let s = st.saved(&prefs, 10);
        assert!(!s.dirty && s.holder);
        assert_eq!(pending_count("B", &DeviceState::from_json(&st.to_json())), 1);
        assert_eq!(pending_count("A", &st), 0);
        // Returning to A never exposes B's edit.
        st.activate(Some("A"));
        let r = st.settle(&mut prefs, "A", "a@x", Ok(blob(json!({"theme": "dark"}), "2026-11-21T00:00:00.000Z")), false);
        assert!(!r.push && !r.blocked);
        assert_eq!(prefs, obj(json!({"theme": "dark"})));
        let p = st.prepare(&mut prefs, "A", "a@x", &Remote::Nothing, 1, false).unwrap();
        assert_eq!(p.blob["density"], Value::Null);
        assert!(p.sent.is_empty());

        // B could not pull at all (no metadata, or the switch off): a change on B's session
        // makes the settings B's, blocked, and A's next pull starts over too
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light"}));
        st.start(&prefs);
        st.activate(Some("B"));
        prefs.insert("density".into(), json!("compact"));
        let s = st.saved(&prefs, 10);
        assert_eq!(s, Saved { dirty: false, holder: true, toggled: None });
        assert_eq!((st.owner.as_deref(), st.blocked), (Some("B"), true));
        st.activate(Some("A"));
        st.settle(&mut prefs, "A", "a@x", Ok(blob(json!({"theme": "dark"}), "2026-11-19T00:00:00.000Z")), false);
        assert!(!prefs.contains_key("density"), "{prefs:?}");
        assert_eq!(prefs["theme"], "dark");
        // and with nobody signed in, a change blocks the settings; the owner and what waits stay
        let mut st = state(Some("A"), None);
        st.dirty.insert("theme".into(), json!(1));
        st.activate(None);
        let mut prefs = obj(json!({"theme": "x"}));
        assert!(st.saved(&prefs, 1).holder);
        assert_eq!((st.owner.as_deref(), st.blocked, st.dirty.len()), (Some("A"), true, 1));
        prefs.insert("theme".into(), json!("y"));
        assert_eq!(st.saved(&prefs, 2), Saved::default());
    }

    #[test]
    fn a_change_with_nobody_signed_in_is_never_pushed_to_the_next_account() {
        // A's settings, then "add account" (nobody signed in) and a change
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light", "density": "compact"}));
        st.start(&prefs);
        st.activate(None);
        prefs.insert("theme".into(), json!("dark"));
        assert!(st.saved(&prefs, 5).holder);
        // B signs in, nothing stored on its server: it starts from defaults, nothing of A's goes up
        st.activate(Some("B"));
        let r = st.settle(&mut prefs, "B", "b@x", Ok(Remote::Nothing), false);
        assert!(r.changed && !r.blocked, "{r:?}");
        assert!(!prefs.contains_key("theme") && !prefs.contains_key("density"), "{prefs:?}");
        assert_eq!(st.owner.as_deref(), Some("B"));
        assert!(st.prepare(&mut prefs, "A", "a@x", &Remote::Nothing, 9, false).is_none(), "not A's any more");
        if let Some(p) = st.prepare(&mut prefs, "B", "b@x", &Remote::Nothing, 9, false) {
            assert!(p.blob["theme"].is_null() && p.blob["density"].is_null(), "defaults only");
        }
        // and the same account signing in again also starts over
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light"}));
        st.start(&prefs);
        st.activate(None);
        prefs.insert("theme".into(), json!("dark"));
        st.saved(&prefs, 5);
        st.activate(Some("A"));
        st.settle(&mut prefs, "A", "a@x", Ok(blob(json!({"theme": "system"}), "2026-11-19T00:00:00.000Z")), false);
        assert_eq!(prefs["theme"], "system");
    }

    #[test]
    fn until_the_settings_are_on_disk_the_state_file_says_nobodys_and_blocked() {
        let v = interim(Some("2026-11-20T00:00:00.000Z".into()));
        let st = DeviceState::from_json(&v);
        assert_eq!((st.owner, st.blocked, st.base.as_deref(), st.dirty.len()), (None, true, Some("2026-11-20T00:00:00.000Z"), 0));
    }

    #[test]
    fn another_accounts_copy_replaces_the_local_one_except_cross_account_views() {
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"theme": "light", "density": "compact", "enableUnifiedMailbox": true}));
        let r = st.settle(&mut prefs, "B", "b@x", Ok(blob(json!({"theme": "dark", "enableUnifiedMailbox": false}), "2026-11-25T00:00:00.000Z")), true);
        assert!(r.changed && !r.push);
        assert_eq!(prefs, obj(json!({"enableUnifiedMailbox": true, "theme": "dark"})));
        assert_eq!(st.owner.as_deref(), Some("B"));
    }

    #[test]
    fn the_newest_copy_wins_but_an_unsent_local_change_is_kept() {
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light", "density": "compact", "showPreview": false}));
        st.common = prefs.clone();
        st.start(&prefs);
        prefs.insert("density".into(), json!("regular"));
        let late = ms_of("2026-11-24T00:00:00.000Z").unwrap();
        assert!(st.saved(&prefs, late).dirty);
        prefs.insert("showPreview".into(), json!(true));
        st.saved(&prefs, ms_of("2026-11-21T00:00:00.000Z").unwrap());
        let server = blob(json!({"theme": "dark", "density": "comfortable", "showPreview": null}), "2026-11-22T00:00:00.000Z");
        let r = st.settle(&mut prefs, "A", "a", Ok(server.clone()), false);
        assert_eq!(r, Settled { changed: true, push: true, blocked: false, owner_changed: false });
        assert_eq!(prefs, obj(json!({"theme": "dark", "density": "regular"})));
        assert_eq!(st.dirty.keys().collect::<Vec<_>>(), vec!["density"]);
        assert_eq!(st.base.as_deref(), Some("2026-11-22T00:00:00.000Z"));
        prefs.insert("theme".into(), json!("system"));
        st.saved(&prefs, 1);
        let r = st.settle(&mut prefs, "A", "a", Ok(server), false);
        assert!(!r.changed);
        assert_eq!(prefs["theme"], "system");
        let p = st.prepare(&mut prefs, "A", "a", &blob(json!({}), "2026-11-22T00:00:00.000Z"), 0, false).unwrap();
        assert_eq!(p.updated, "2026-11-22T00:00:00.001Z");
        prefs.insert("density".into(), json!("compact"));
        st.saved(&prefs, late + 1);
        st.pushed("A", "a", &p);
        assert_eq!(st.dirty.keys().collect::<Vec<_>>(), vec!["density"]);
        assert_eq!(st.base.as_deref(), Some("2026-11-22T00:00:00.001Z"));
    }

    #[test]
    fn a_remote_edit_of_another_key_keeps_an_older_pending_edit_after_restart() {
        let early = "2026-11-24T09:00:00.000Z";
        let mut st = state(Some("A"), None);
        let mut prefs = Map::new();
        st.settle(&mut prefs, "A", "a", Ok(blob(json!({"theme":"light","density":"compact","showPreview":false}), early)), false);
        prefs.remove("theme");
        st.saved(&prefs, ms_of("2026-11-24T10:00:00.000Z").unwrap());
        let mut st = DeviceState::from_json(&st.to_json());
        st.activate(Some("A"));
        st.start(&prefs);
        let remote = blob(json!({"theme":"light","density":"regular","showPreview":false}), "2026-11-24T11:00:00.000Z");
        let p = st.prepare(&mut prefs, "A", "a", &remote, ms_of(early).unwrap(), false).unwrap();
        assert!(!prefs.contains_key("theme"));
        assert_eq!(p.blob["theme"], Value::Null);
        assert_eq!(p.blob["density"], "regular");
        assert!(p.sent.contains_key("theme"));
        st.pushed("A", "a", &p);
        assert!(st.dirty.is_empty());
    }

    #[test]
    fn a_push_first_takes_in_a_newer_copy_from_another_device() {
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light"}));
        st.start(&prefs);
        prefs.insert("density".into(), json!("compact"));
        st.saved(&prefs, ms_of("2026-11-23T00:00:00.000Z").unwrap());
        let p = st.prepare(&mut prefs, "A", "a", &blob(json!({"theme": "dark", "density": "regular"}), "2026-11-22T00:00:00.000Z"), ms_of("2026-11-23T00:00:01.000Z").unwrap(), false).unwrap();
        assert!(p.changed);
        assert_eq!((p.blob["theme"].as_str(), p.blob["density"].as_str()), (Some("dark"), Some("compact")));
        assert_eq!(p.updated, "2026-11-23T00:00:01.000Z");
    }

    #[test]
    fn all_mail_folders_travel_for_this_account_only() {
        let key = crate::shared_mail::ALL_FOLDERS;
        // push: only this login's entry, under Bulwark's account id
        let prefs = obj(json!({ (key): {"A": ["inbox", "work"], "B": ["other"]} }));
        let b = blob_for(&prefs, "a@x", "A");
        assert_eq!(b[key], json!({"a@x": ["inbox", "work"]}));
        // pull: back under this login's own key, the other logins' entries kept
        let mut st = state(Some("A"), None);
        let mut pulled = obj(json!({ (key): {"A": ["old"], "B": ["other"]} }));
        st.settle(&mut pulled, "A", "a@x", Ok(blob(json!({ (key): b[key].clone() }), "2026-11-25T00:00:00.000Z")), false);
        assert_eq!(pulled[key], json!({"A": ["inbox", "work"], "B": ["other"]}));
        // a list of folder ids per account, nothing else
        assert!(validate(&obj(json!({ (key): {"a@x": "inbox"} }))).is_empty());
        assert!(validate(&obj(json!({ (key): ["inbox"] }))).is_empty());
        assert!(inbox_syncs(key, true), "its folders stay per login, so they sync with several logins too");
    }

    #[test]
    fn all_mail_folders_reset_on_one_device_reaches_the_other() {
        let key = crate::shared_mail::ALL_FOLDERS;
        let t1 = "2026-11-25T00:00:00.000Z";
        let start = blob(json!({ (key): {"a@x": ["inbox", "work"]} }), t1);
        let (mut a, mut b) = (state(Some("OA"), None), state(Some("OB"), None));
        let mut prefs_a = obj(json!({ (key): {"OA": ["inbox", "work"]} }));
        let mut prefs_b = obj(json!({ (key): {"OB": ["inbox", "work"], "other": ["x"]} }));
        a.settle(&mut prefs_a, "OA", "a@x", Ok(start.clone()), false);
        b.settle(&mut prefs_b, "OB", "a@x", Ok(start.clone()), false);
        // Use defaults on A, which pushes
        prefs_a.insert(key.into(), json!({}));
        assert!(a.saved(&prefs_a, ms_of(t1).unwrap() + 1_000).dirty);
        let p = a.prepare(&mut prefs_a, "OA", "a@x", &start, ms_of(t1).unwrap() + 1_000, false).unwrap();
        assert_eq!(p.blob[key], json!({}));
        a.pushed("OA", "a@x", &p);
        let server = blob(Value::Object(p.blob.clone()), &p.updated);
        // B pulls: its entry for this account goes, the other login's stays
        b.settle(&mut prefs_b, "OB", "a@x", Ok(server.clone()), false);
        assert_eq!(prefs_b[key], json!({"other": ["x"]}));
        // B pushes something else, A pulls: still the default
        prefs_b.insert("theme".into(), json!("dark"));
        assert!(b.saved(&prefs_b, ms_of(&p.updated).unwrap() + 1_000).dirty);
        let q = b.prepare(&mut prefs_b, "OB", "a@x", &server, ms_of(&p.updated).unwrap() + 1_000, false).unwrap();
        b.pushed("OB", "a@x", &q);
        a.settle(&mut prefs_a, "OA", "a@x", Ok(blob(Value::Object(q.blob.clone()), &q.updated)), false);
        assert_eq!(prefs_a[key], json!({}));
        assert_eq!(prefs_a["theme"], "dark");
        // a blob from an older build has no such key: the local choice stays
        let mut kept = obj(json!({ (key): {"OA": ["inbox"]} }));
        let mut c = state(Some("OA"), None);
        c.settle(&mut kept, "OA", "a@x", Ok(blob(json!({"theme": "light"}), t1)), false);
        assert_eq!(kept[key], json!({"OA": ["inbox"]}));
    }

    #[test]
    fn all_mail_folders_kept_when_the_other_device_never_chose() {
        let key = crate::shared_mail::ALL_FOLDERS;
        let t1 = "2026-11-25T00:00:00.000Z";
        // A chose before the key synced and is clean; B never chose and pushes something else
        let (mut a, mut b) = (state(Some("OA"), None), state(Some("OB"), None));
        let mut prefs_a = obj(json!({ (key): {"OA": ["inbox", "work"]} }));
        let mut prefs_b = obj(json!({"theme": "dark"}));
        b.settle(&mut prefs_b, "OB", "a@x", Ok(Remote::Nothing), false);
        let q = b.prepare(&mut prefs_b, "OB", "a@x", &Remote::Nothing, ms_of(t1).unwrap(), false).unwrap();
        assert_eq!(q.blob[key], json!({}));
        b.pushed("OB", "a@x", &q);
        let server = blob(Value::Object(q.blob.clone()), &q.updated);
        // A pulls: its choice stays, and A publishes it
        assert!(a.settle(&mut prefs_a, "OA", "a@x", Ok(server.clone()), false).push);
        assert_eq!(prefs_a[key], json!({"OA": ["inbox", "work"]}));
        assert_eq!(prefs_a["theme"], "dark");
        let p = a.prepare(&mut prefs_a, "OA", "a@x", &server, ms_of(t1).unwrap() + 1_000, false).unwrap();
        assert_eq!(p.blob[key], json!({"a@x": ["inbox", "work"]}));
        a.pushed("OA", "a@x", &p);
        assert!(a.dirty.is_empty());
        // B takes it
        b.settle(&mut prefs_b, "OB", "a@x", Ok(blob(Value::Object(p.blob.clone()), &p.updated)), false);
        assert_eq!(prefs_b[key], json!({"OB": ["inbox", "work"]}));
    }

    #[test]
    fn all_mail_folders_edit_against_a_reset_follows_the_newer() {
        let key = crate::shared_mail::ALL_FOLDERS;
        let t1 = "2026-11-25T00:00:00.000Z";
        let t1_ms = ms_of(t1).unwrap();
        let start = blob(json!({ (key): {"a@x": ["inbox", "work"]} }), t1);
        for b_edits_later in [true, false] {
            let (mut a, mut b) = (state(Some("OA"), None), state(Some("OB"), None));
            let mut prefs_a = obj(json!({ (key): {"OA": ["inbox", "work"]} }));
            let mut prefs_b = obj(json!({ (key): {"OB": ["inbox", "work"]} }));
            a.settle(&mut prefs_a, "OA", "a@x", Ok(start.clone()), false);
            b.settle(&mut prefs_b, "OB", "a@x", Ok(start.clone()), false);
            // B's edit, not yet pushed, before or after A's reset
            prefs_b.insert(key.into(), json!({"OB": ["inbox"]}));
            assert!(b.saved(&prefs_b, t1_ms + if b_edits_later { 5_000 } else { 500 }).dirty);
            prefs_a.insert(key.into(), json!({}));
            assert!(a.saved(&prefs_a, t1_ms + 1_000).dirty);
            let p = a.prepare(&mut prefs_a, "OA", "a@x", &start, t1_ms + 1_000, false).unwrap();
            a.pushed("OA", "a@x", &p);
            let server = blob(Value::Object(p.blob.clone()), &p.updated);
            let pushes = b.settle(&mut prefs_b, "OB", "a@x", Ok(server.clone()), false).push;
            if !b_edits_later {
                // the older edit gives way to the reset
                assert_eq!(prefs_b.get(key).cloned().unwrap_or(json!({})), json!({}));
                assert!(!pushes);
                continue;
            }
            // the newer edit stays and goes out; A takes it
            assert_eq!(prefs_b[key], json!({"OB": ["inbox"]}));
            assert!(pushes);
            let q = b.prepare(&mut prefs_b, "OB", "a@x", &server, t1_ms + 5_000, false).unwrap();
            assert_eq!(q.blob[key], json!({"a@x": ["inbox"]}));
            b.pushed("OB", "a@x", &q);
            a.settle(&mut prefs_a, "OA", "a@x", Ok(blob(Value::Object(q.blob.clone()), &q.updated)), false);
            assert_eq!(prefs_a[key], json!({"OA": ["inbox"]}));
        }
    }

    #[test]
    fn per_account_maps_take_only_this_accounts_entry() {
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"preferredIdentityIds": {"A": "old", "B": "keep"}}));
        st.settle(&mut prefs, "A", "a@x", Ok(blob(json!({"preferredIdentityIds": {"a@x": "new", "b@y": "evil", "c@z": "evil"}}), "2026-11-25T00:00:00.000Z")), false);
        assert_eq!(prefs["preferredIdentityIds"], json!({"A": "new", "B": "keep"}));
    }

    #[test]
    fn local_saves_record_changed_synced_keys_and_the_switch() {
        let mut st = DeviceState { owner: Some("A".into()), ..Default::default() };
        st.activate(Some("A"));
        let mut prefs = obj(json!({"theme": "dark"}));
        // before the start nothing is compared
        assert_eq!(st.saved(&prefs, 1), Saved::default());
        prefs.insert("theme".into(), json!("light"));
        assert!(st.saved(&prefs, 2).dirty);
        prefs.insert("enabledPlugins".into(), json!(["p"]));
        prefs.insert("winX".into(), json!(1));
        assert!(!st.saved(&prefs, 3).dirty, "not synced keys are not changes");
        prefs.remove("theme");
        assert!(st.saved(&prefs, 4).dirty);
        assert_eq!(st.dirty, obj(json!({"theme": 4})));
        prefs.insert(DISABLED_KEY.into(), json!(true));
        assert_eq!(st.saved(&prefs, 5).toggled, Some(true));
        prefs.insert(DISABLED_KEY.into(), json!(false));
        assert_eq!(st.saved(&prefs, 6).toggled, Some(false));
        let back = DeviceState::from_json(&json!({"owner": "A", "blocked": true, "base": "2026-11-25T00:00:00.000Z", "dirty": {"theme": 4, "enabledPlugins": 1, "density": "x"}}));
        assert_eq!((back.owner.as_deref(), back.blocked, back.base.as_deref(), back.dirty.clone()), (Some("A"), true, Some("2026-11-25T00:00:00.000Z"), obj(json!({"theme": 4}))));
        assert_eq!(DeviceState::from_json(&back.to_json()), back);
    }

    #[test]
    fn the_last_sign_out_forgets_the_synced_settings() {
        let mut st = state(Some("A"), Some("2026-11-25T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light", "enabledPlugins": ["p"], "winX": 3}));
        assert!(!st.forget(&mut prefs, "A", true), "sync off: nothing was uploaded, nothing forgotten");
        assert!(!st.forget(&mut prefs, "B", false), "not B's");
        assert!(st.forget(&mut prefs, "A", false));
        assert_eq!(prefs, obj(json!({"enabledPlugins": ["p"], "winX": 3})));
        assert_eq!((st.owner.clone(), st.base.clone(), st.blocked), (None, None, false));
        // the next account adopts what is here (a device that never synced)
        st.activate(Some("B"));
        let r = st.settle(&mut prefs, "B", "b", Ok(Remote::Nothing), false);
        assert!(r.push && !r.changed);
    }

    #[test]
    fn the_disabled_switch_stops_pull_and_push() {
        assert!(may_pull(true, false) && !may_pull(true, true) && !may_pull(false, false));
        assert!(may_push(true, false, true, false));
        assert!(!may_push(true, false, true, true), "switched off");
        assert!(!may_push(false, false, true, false), "pull not settled");
        assert!(!may_push(true, true, true, false), "blocked after another account's failed pull");
        assert!(!may_push(true, false, false, false), "no metadata");
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({DISABLED_KEY: false}));
        st.start(&prefs);
        prefs.insert(DISABLED_KEY.into(), json!(true));
        assert_eq!(st.saved(&prefs, 1), Saved { dirty: false, holder: false, toggled: Some(true) });
        assert!(st.dirty.is_empty(), "the switch itself is not synced");
        assert!(!blob_for(&prefs, "a", "owner-a").contains_key(DISABLED_KEY));
    }

    // ---------------------------------------------------------------- against the fake server

    type Log = Arc<Mutex<Vec<Value>>>;

    /// The fake's Inbox: its metadata and Mailbox state (`s<n>`, one up per write), copies other
    /// computers write right after each of our reads (one per read, as long as there are any),
    /// and what Mailbox/get of the metadata answers (None: the usual).
    #[derive(Default)]
    struct Srv { meta: Value, n: u64, others: Vec<Value>, get: Option<Value>, refuse_write: bool }

    fn fake(caps: &[&str], srv: Srv, log: &Log) -> (Client, Arc<Mutex<Srv>>) {
        let (log, srv) = (log.clone(), Arc::new(Mutex::new(srv)));
        let s2 = srv.clone();
        let c = Client::fake("https://mail.example.test", "A1", caps, move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|c| {
                log.lock().unwrap_or_else(|e| e.into_inner()).push(c.clone());
                let m = c[0].as_str().unwrap_or("");
                let a = &c[1];
                let mut s = s2.lock().unwrap();
                let r = match m {
                    "Mailbox/get" if a["properties"] == json!(["metadata"]) => {
                        let r = s.get.clone().unwrap_or_else(|| json!({"state": format!("s{}", s.n), "list": [{"id": "in1", "metadata": s.meta.clone()}]}));
                        if !s.others.is_empty() {
                            let o = s.others.remove(0);
                            s.meta = o;
                            s.n += 1;
                        }
                        r
                    }
                    "Mailbox/get" => json!({"state": format!("s{}", s.n), "list": [{"id": "in1", "role": "inbox", "name": "Inbox"}]}),
                    "Mailbox/set" => {
                        if s.refuse_write { return json!(["error", {"type": "forbidden"}, c[2]]); }
                        if a.get("ifInState").is_some_and(|x| *x != json!(format!("s{}", s.n))) {
                            return json!(["error", {"type": "stateMismatch"}, c[2]]);
                        }
                        if !s.meta.is_object() { s.meta = json!({}); }
                        for (k, v) in a["update"]["in1"].as_object().unwrap() {
                            let k = k.strip_prefix("metadata/").unwrap();
                            if v.is_null() { s.meta.as_object_mut().unwrap().remove(k); } else { s.meta[k] = v.clone(); }
                        }
                        let old = format!("s{}", s.n);
                        s.n += 1;
                        json!({"oldState": old, "newState": format!("s{}", s.n), "updated": {"in1": null}})
                    }
                    _ => json!({}),
                };
                json!([m, r, c[2]])
            }).collect())
        });
        (c, srv)
    }

    const CAPS: &[&str] = &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"];

    fn sets(log: &Log) -> Vec<Value> { log.lock().unwrap().iter().filter(|c| c[0] == "Mailbox/set").cloned().collect() }

    #[test]
    fn one_update_writes_the_parts_and_manifest_and_drops_the_old_generation() {
        let log: Log = Default::default();
        let (c, srv) = fake(CAPS, Srv { meta: json!({"org.barbican.settings.part.old.0": "x", "org.barbican.settings.manifest": {"gen": "old"}, "org.bulwarkmail.template.t": {"name": "T"}}), n: 7, ..Default::default() }, &log);
        assert!(supported(&c));
        let f = fetch(&c).unwrap();
        assert_eq!((f.remote.clone(), f.parts.clone(), f.state.as_deref()), (Remote::NotReady, vec!["org.barbican.settings.part.old.0".to_string()], Some("s7")));
        let mut s = Map::new();
        s.insert("theme".into(), json!("light"));
        s.insert("emailKeywords".into(), json!((0..160).map(|i| json!({"id": format!("k{i}"), "label": "x".repeat(40)})).collect::<Vec<_>>()));
        log.lock().unwrap().clear();
        store_gen(&c, &s, "2026-11-25T10:00:00.000Z", &f.parts, "beef", f.state.as_deref().unwrap()).unwrap();
        let calls = sets(&log);
        assert_eq!(calls.len(), 1, "one update of the Inbox");
        assert_eq!(calls[0][1]["accountId"], "A1");
        assert_eq!(calls[0][1]["ifInState"], "s7", "the state the Inbox was read at");
        let patch = calls[0][1]["update"]["in1"].as_object().unwrap();
        let parts: Vec<&String> = patch.keys().filter(|k| k.starts_with("metadata/org.barbican.settings.part.beef.")).collect();
        assert!(parts.len() > 1, "{patch:?}");
        assert_eq!(patch["metadata/org.barbican.settings.manifest"]["gen"], "beef");
        assert_eq!(patch["metadata/org.barbican.settings.manifest"]["parts"], parts.len());
        assert_eq!(patch["metadata/org.barbican.settings.part.old.0"], Value::Null);
        assert_eq!(patch.len(), parts.len() + 2);
        // read back: one generation left, the same settings; Bulwark's template is untouched
        let f = fetch(&c).unwrap();
        let Remote::Blob { settings, manifest, .. } = f.remote else { panic!() };
        assert_eq!(settings, s);
        assert_eq!(manifest.updated, "2026-11-25T10:00:00.000Z");
        assert!(f.parts.iter().all(|k| k.contains(".beef.")));
        assert!(srv.lock().unwrap().meta["org.bulwarkmail.template.t"].is_object());
        let (c, _) = fake(&["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail"], Srv::default(), &log);
        assert!(!supported(&c));
    }

    #[test]
    fn a_missing_inbox_or_metadata_is_an_error_not_nothing_stored() {
        let log: Log = Default::default();
        for get in [json!({"state": "s1", "list": [], "notFound": ["in1"]}), json!({"state": "s1", "list": [{"id": "in1"}]}), json!({"state": "s1", "list": [{"id": "other", "metadata": {}}]})] {
            let (c, _) = fake(CAPS, Srv { get: Some(get.clone()), ..Default::default() }, &log);
            assert!(fetch(&c).is_err(), "{get}");
        }
        // metadata that is there and empty is "nothing stored"
        let (c, _) = fake(CAPS, Srv { get: Some(json!({"state": "s1", "list": [{"id": "in1", "metadata": null}]})), ..Default::default() }, &log);
        assert_eq!(fetch(&c).unwrap().remote, Remote::Nothing);
        // and a pull that fails so keeps the settings (no "nothing stored" push over them)
        let mut st = state(Some("A"), Some("2026-11-20T00:00:00.000Z"));
        let mut prefs = obj(json!({"theme": "light"}));
        let r = st.settle(&mut prefs, "A", "a", fetch(&fake(CAPS, Srv { get: Some(json!({"list": []})), ..Default::default() }, &log).0).map(|f| f.remote), false);
        assert!(!r.push && !r.changed);
    }

    /// The program's access, over a plain pair.
    fn run(c: &Client, owner: &str, pair: &Mutex<(Map<String, Value>, DeviceState)>) -> Result<bool, String> {
        let mut access = |f: &mut dyn FnMut(&mut Map<String, Value>, &mut DeviceState) -> bool| {
            let mut g = pair.lock().unwrap();
            let (p, s) = &mut *g;
            f(p, s);
        };
        push_core(c, owner, "ann@mail.example.test", false, &|| ms_of("2026-11-25T12:00:00.000Z").unwrap(), &mut access)
    }

    #[test]
    fn device_local_keys_alone_never_trigger_a_sync_write() {
        let log: Log = Default::default();
        let (c, _) = fake(CAPS, Srv { meta: other_copy(json!({"enableUnifiedMailbox":false,"theme":"light"}),
            "2026-11-25T10:00:00.000Z", "aaa"), ..Default::default() }, &log);
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"enableUnifiedMailbox":false}));
        st.start(&prefs);
        prefs.insert("enableUnifiedMailbox".into(), json!(true));
        assert!(!st.saved_for(&prefs, 5, true).dirty);
        // A stamp left by a single-login configuration is also skipped in multi-login mode.
        st.dirty.insert("enableUnifiedMailbox".into(), json!(2));
        assert!(!st.has_pending(true));
        let pulled = st.settle(&mut prefs, "A", "a", fetch(&c).map(|result| result.remote), true);
        assert!(!pulled.push);
        assert_eq!(push_core(&c, "A", "a", true, &|| 6, &mut |f| { f(&mut prefs, &mut st); }), Ok(false));
        assert!(sets(&log).is_empty());
        assert_eq!(prefs["enableUnifiedMailbox"], true);
        assert_eq!(prefs["theme"], "light");
    }

    #[test]
    fn a_multi_login_push_keeps_remote_device_preferences_even_after_a_retry() {
        let log: Log = Default::default();
        let first = other_copy(json!({"enableUnifiedMailbox":true,"unifiedCrossAccount":true}), "2026-11-25T09:00:00.000Z", "aaa");
        let second = other_copy(json!({"enableUnifiedMailbox":false,"unifiedCrossAccount":null}), "2026-11-25T10:00:00.000Z", "bbb");
        let (c, srv) = fake(CAPS, Srv { meta: first, others: vec![second], ..Default::default() }, &log);
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"enableUnifiedMailbox":true,"includeGroupInUnified":true,"unifiedCrossAccount":true,"theme":"dark"}));
        st.start(&prefs);
        prefs.insert("theme".into(), json!("light"));
        st.saved_for(&prefs, 1, true);
        assert_eq!(push_core(&c, "A", "a", true, &|| 0, &mut |f| { f(&mut prefs, &mut st); }), Ok(true));
        assert_eq!(sets(&log).len(), 2);
        assert!(sets(&log).iter().all(|set| set[1]["ifInState"].is_string()));
        let Remote::Blob { settings, .. } = decode(&srv.lock().unwrap().meta) else { panic!() };
        assert_eq!(settings["enableUnifiedMailbox"], false);
        assert_eq!(settings.get("unifiedCrossAccount"), Some(&Value::Null));
        assert!(!settings.contains_key("includeGroupInUnified"));
        assert_eq!(prefs["enableUnifiedMailbox"], true);
    }

    #[test]
    fn an_incomplete_remote_generation_defers_writes_until_it_decodes() {
        let log: Log = Default::default();
        let complete = other_copy(json!({"density":"compact"}), "2026-11-25T10:00:00.000Z", "abc");
        let mut broken = complete.clone();
        broken.as_object_mut().unwrap().remove(&part_key("abc", 0));
        let (c, srv) = fake(CAPS, Srv { meta: broken.clone(), ..Default::default() }, &log);
        let mut st = state(Some("A"), None);
        st.start(&obj(json!({"theme":"dark"})));
        let prefs = obj(json!({"theme":"light"}));
        st.saved(&prefs, 1);
        let pair = Mutex::new((prefs, st));
        assert_eq!(run(&c, "A", &pair), Err(NOT_READY.into()));
        assert!(sets(&log).is_empty());
        assert_eq!(srv.lock().unwrap().meta, broken);
        assert!(pair.lock().unwrap().1.dirty.contains_key("theme"));

        let mut corrupt = complete.clone();
        corrupt[part_key("abc", 0)] = json!("wrong checksum");
        srv.lock().unwrap().meta = corrupt.clone();
        assert_eq!(run(&c, "A", &pair), Err(NOT_READY.into()));
        assert!(sets(&log).is_empty());
        assert_eq!(srv.lock().unwrap().meta, corrupt);

        srv.lock().unwrap().meta = complete;
        assert_eq!(run(&c, "A", &pair), Ok(true));
        assert!(!pair.lock().unwrap().1.dirty.contains_key("theme"));
    }

    #[test]
    fn a_failed_switch_flush_keeps_each_logins_unsent_values_until_acknowledged() {
        let log: Log = Default::default();
        let (c, _) = fake(CAPS, Srv { meta: json!({manifest_key():{"format":1}}), ..Default::default() }, &log);
        let stamp = "2026-11-24T00:00:00.000Z";
        let mut st = state(Some("A"), None);
        let mut prefs = Map::new();
        let alice = || blob(json!({"theme":"dark","density":"regular"}), stamp);
        st.settle(&mut prefs, "A", "alice", Ok(alice()), false);
        prefs.insert("theme".into(), json!("light"));
        st.saved(&prefs, 5);
        let pair = Mutex::new((prefs, st));
        assert_eq!(run(&c, "A", &pair), Err(NOT_READY.into()));
        let (mut prefs, mut st) = pair.into_inner().unwrap();
        st.activate(Some("B"));
        st.settle(&mut prefs, "B", "bob", Ok(blob(json!({"theme":"cool"}), stamp)), false);
        assert_eq!(prefs["theme"], "cool");
        prefs.insert("theme".into(), json!("warm"));
        st.saved(&prefs, 6);
        st = DeviceState::from_json(&st.to_json());
        st.activate(Some("A"));
        let result = st.settle(&mut prefs, "A", "alice", Ok(alice()), false);
        assert!(result.push);
        assert_eq!((prefs["theme"].as_str(), prefs["density"].as_str()), (Some("light"), Some("regular")));
        let sent = st.prepare(&mut prefs, "A", "alice", &alice(), 10, false).unwrap();
        st.activate(Some("B"));
        st.settle(&mut prefs, "B", "bob", Ok(blob(json!({"theme":"cool"}), stamp)), false);
        assert_eq!(prefs["theme"], "warm");
        st.pushed("A", "alice", &sent);
        assert!(!st.pending.contains_key("A"));
        assert!(st.pending.contains_key("B"));
    }

    #[test]
    fn a_flush_sends_the_waiting_change_to_the_account_being_left_only() {
        // the debounce has not run yet: theme changed on A, then A is left
        let log: Log = Default::default();
        let (c, srv) = fake(CAPS, Srv::default(), &log);
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"theme": "dark"}));
        st.start(&prefs);
        prefs.insert("theme".into(), json!("light"));
        st.saved(&prefs, 5);
        st.activate(None); // signed out / switching: the flush goes regardless of who is in now
        let pair = Mutex::new((prefs, st));
        assert_eq!(run(&c, "A", &pair), Ok(true));
        assert_eq!(sets(&log).len(), 1);
        assert!(pair.lock().unwrap().1.dirty.is_empty());
        let Remote::Blob { settings, .. } = decode(&srv.lock().unwrap().meta) else { panic!() };
        assert_eq!(settings["theme"], "light");
        // a flush for another account than the settings are of sends nothing
        log.lock().unwrap().clear();
        assert_eq!(run(&c, "B", &pair), Ok(false));
        assert!(sets(&log).is_empty());
    }

    #[test]
    fn a_newer_format_on_the_server_is_never_overwritten() {
        let log: Log = Default::default();
        let (c, _) = fake(CAPS, Srv { meta: json!({"org.barbican.settings.manifest": {"format": 2, "updatedAt": "2026-11-25T00:00:00.000Z"}}), ..Default::default() }, &log);
        let mut st = state(Some("A"), None);
        st.dirty.insert("theme".into(), json!(1));
        let pair = Mutex::new((obj(json!({"theme": "light"})), st));
        assert_eq!(run(&c, "A", &pair), Err(NEWER.to_string()));
        assert!(sets(&log).is_empty());
        // and a pull of it keeps the local settings
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"theme": "light"}));
        let r = st.settle(&mut prefs, "A", "a", fetch(&c).map(|f| f.remote), false);
        assert!(!r.changed && !r.push);
        assert_eq!(prefs["theme"], "light");
    }

    fn other_copy(settings: Value, updated: &str, gen: &str) -> Value {
        let (parts, manifest) = encode(&obj(settings), updated, gen).unwrap();
        meta_of(&parts, &manifest)
    }

    #[test]
    fn a_write_from_another_computer_since_the_read_is_merged_and_retried() {
        let log: Log = Default::default();
        // right after our first read, another computer writes its copy
        let (c, srv) = fake(CAPS, Srv { others: vec![other_copy(json!({"density": "compact", "theme": "system"}), "2026-11-25T10:00:00.000Z", "0123")], ..Default::default() }, &log);
        let mut st = state(Some("A"), None);
        let mut prefs = obj(json!({"theme": "dark"}));
        st.start(&prefs);
        prefs.insert("theme".into(), json!("light"));
        st.saved(&prefs, ms_of("2026-11-25T11:00:00.000Z").unwrap());
        let pair = Mutex::new((prefs, st));
        assert_eq!(run(&c, "A", &pair), Ok(true));
        let calls = sets(&log);
        assert_eq!(calls.len(), 2, "refused, then written in the new state");
        assert_eq!((calls[0][1]["ifInState"].as_str(), calls[1][1]["ifInState"].as_str()), (Some("s0"), Some("s1")));
        // the other computer's density came in; this computer's later theme stayed
        let g = pair.lock().unwrap();
        assert_eq!((g.0["density"].as_str(), g.0["theme"].as_str()), (Some("compact"), Some("light")));
        drop(g);
        let m = srv.lock().unwrap().meta.clone();
        let Remote::Blob { settings, .. } = decode(&m) else { panic!() };
        assert_eq!((settings["density"].as_str(), settings["theme"].as_str()), (Some("compact"), Some("light")));
        // one generation: the other computer's parts went with our write
        assert!(m.as_object().unwrap().keys().all(|k| !k.contains(".0123.")), "{m}");
    }

    #[test]
    fn every_retry_is_guarded_and_exhaustion_keeps_the_edit_pending() {
        let log: Log = Default::default();
        // another computer writes after every one of our reads
        let others = (0..10).map(|i| other_copy(json!({"density": "compact"}), &format!("2026-11-25T10:00:0{i}.000Z"), &format!("a{i}"))).collect();
        let (c, srv) = fake(CAPS, Srv { others, ..Default::default() }, &log);
        let mut st = state(Some("A"), None);
        st.dirty.insert("theme".into(), json!(ms_of("2026-11-25T11:00:00.000Z").unwrap()));
        let pair = Mutex::new((obj(json!({"theme": "light"})), st));
        assert!(run(&c, "A", &pair).is_err());
        let calls = sets(&log);
        assert_eq!(calls.len(), GUARDED_TRIES);
        assert!(calls.iter().all(|c| c[1]["ifInState"].is_string()));
        assert!(pair.lock().unwrap().1.dirty.contains_key("theme"));
        let m = srv.lock().unwrap().meta.clone();
        let Remote::Blob { settings, .. } = decode(&m) else { panic!("{m}") };
        assert_eq!(settings, obj(json!({"density": "compact"})));
    }

    #[test]
    fn flushes_are_waited_for() {
        let t = std::time::Instant::now();
        counted(|| std::thread::sleep(std::time::Duration::from_millis(150)));
        wait_flushes(std::time::Duration::from_secs(5));
        assert!(t.elapsed() >= std::time::Duration::from_millis(140));
        // nothing running: no wait
        let t = std::time::Instant::now();
        wait_flushes(std::time::Duration::from_secs(5));
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn upgraded_inbox_sync_runs_until_files_import_is_committed() {
        use crate::settings::Settings;
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _scope = crate::settings::CacheScope::new();
        let prior_active = ACTIVE.lock().unwrap().take();
        assert!(!disabled(), "upgraded installs still use Inbox sync by default");
        {
            let _failed_migration = pause_inbox();
            assert!(disabled());
        }
        assert!(!disabled(), "an unsuccessful migration leaves Inbox sync available");

        let log: Log = Default::default();
        let (client, server) = fake(CAPS, Srv {
            meta: other_copy(json!({"theme":"dark"}), "2026-11-25T10:00:00.000Z", "aaa"),
            ..Default::default()
        }, &log);
        let owner = client.account_scope();
        let active = Active { client: Arc::new(client), owner: owner.clone(), acct: "a@mail.example.test".into(),
            gen: GEN.load(std::sync::atomic::Ordering::SeqCst), settled: false, blocked: false };
        let prior_state = STATE.lock().unwrap().replace(state(Some(&owner), None));
        *ACTIVE.lock().unwrap() = Some(active.clone());
        init(&Map::new(), Box::new(|| {}));
        pull(active.clone());
        assert_eq!(Settings::load().prefs["theme"], "dark");

        let mut prefs = Settings::load();
        prefs.remember("theme", json!("light"));
        crate::settings::sync_saved(&prefs.prefs);
        push_now();
        assert_eq!(sets(&log).len(), 1);
        let Remote::Blob { settings, .. } = decode(&server.lock().unwrap().meta) else { panic!("Inbox blob expected") };
        assert_eq!(settings["theme"], "light");

        prefs.remember("theme", json!("dark"));
        crate::settings::sync_saved(&prefs.prefs);
        prefs.remember(crate::device_sync::ENABLED, json!(true));
        let handoff = begin_handoff().unwrap();
        let Remote::Blob { settings, .. } = fetch(&active.client).unwrap().remote else { panic!("migration source expected") };
        assert_eq!(settings["theme"], "dark", "migration can only import after the pending edit reaches the Inbox");
        assert!(handoff.complete());
        drop(handoff);
        let mut prefs = Settings::load();
        prefs.remember(crate::device_sync::ENABLED, json!(false));
        prefs.remember("theme", json!("light"));
        let request_count = log.lock().unwrap().len();
        crate::settings::sync_saved(&prefs.prefs);
        push_now();
        pull(active);
        assert_eq!(log.lock().unwrap().len(), request_count);
        assert!(disabled(), "turning Files off after migration does not restart Inbox sync");
        *STATE.lock().unwrap() = prior_state;
        *ACTIVE.lock().unwrap() = prior_active;
    }

    #[test]
    fn an_untrusted_session_neither_pulls_pushes_nor_writes_its_state() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        // prefs.json cannot be read when the session starts (a folder in its place)
        let scope = crate::settings::CacheScope::new();
        std::fs::create_dir_all(scope.file()).unwrap();
        assert!(crate::settings::Settings::load().prefs.is_empty());
        assert!(crate::settings::unsaved_session() && frozen() && disabled());
        assert!(row_desc().starts_with("Paused"), "{}", row_desc());

        // the server has nothing stored (a pull would push), and the last session left a change marked
        let log: Log = Default::default();
        let (c, _srv) = fake(CAPS, Srv::default(), &log);
        let c = Arc::new(c);
        let owner = c.state_key();
        let left = DeviceState { owner: Some(owner.clone()), base: Some("2026-11-20T00:00:00.000Z".into()), dirty: obj(json!({"theme": 1})), ..Default::default() };
        let before_state = STATE.lock().unwrap_or_else(|e| e.into_inner()).replace(left.clone());
        let before_active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).take();
        let _ = ON_APPLIED.set(Box::new(|| {}));
        let writes = STATE_WRITES.with(|n| n.get());

        init(&Map::new(), Box::new(|| {}));
        begin(c.clone());
        assert!(ACTIVE.lock().unwrap().is_none(), "begin did not take the account in");
        local_saved(&obj(json!({"theme": "light"})));
        // the account as a settled pull would have left it: still nothing goes out
        let a = Active { client: c.clone(), owner: owner.clone(), acct: "a@mail.example.test".into(), gen: GEN.load(std::sync::atomic::Ordering::SeqCst), settled: true, blocked: false };
        *ACTIVE.lock().unwrap() = Some(a.clone());
        pull(a.clone());
        push_now();
        push_as(&a, false);
        flush();
        restart();
        forget(&owner);
        leave();
        wait_flushes(std::time::Duration::from_secs(2));

        assert!(log.lock().unwrap().is_empty(), "nothing was read from or sent to the server: {:?}", log.lock().unwrap());
        assert_eq!(STATE_WRITES.with(|n| n.get()), writes, "settings-sync.json was not written");
        assert_eq!(STATE.lock().unwrap().as_ref(), Some(&left), "the state left from the last session is as it was");
        assert!(!scope.file().is_file(), "and prefs.json was not written either");

        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = before_state;
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = before_active;
        std::fs::remove_dir(scope.file()).unwrap();
    }
}
