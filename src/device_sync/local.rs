use super::{digest, value_digest, Blocks, Items, Record, Stamp, Values, MAX_BYTES};
use crate::{
    assistant::config,
    folders,
    jmap::Client,
    login_store::LoginId,
    settings::{self, Settings},
};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

pub(crate) const ENABLED: &str = "deviceSync.enabled";
pub(crate) const ACCOUNT: &str = "deviceSync.account";
pub(crate) const SECTIONS: &[(&str, &str)] = &[
    ("preferences", "Preferences"),
    ("mail", "Mail and Files preferences"),
    ("calendar", "Calendar preferences"),
    ("assistant", "Assistant providers and preferences"),
    ("history", "Assistant memory and recent chats"),
    ("search", "Search history"),
    ("compose", "Compose style"),
    ("mcp", "MCP server list"),
    ("keys", "AI API keys"),
];

pub(super) static FILES: Mutex<()> = Mutex::new(());

/// The AI connections, one record per connection (keyed by the digest of its id), with
/// tombstones for removed ones.
pub(super) const CONNECTION_ITEMS: &str = "assistant/connectionItems";
const CONNECTION_ITEMS_NAME: &str = "connectionItems";
/// The whole list as one record: what builds before `CONNECTION_ITEMS` read and write. This build
/// writes it from the items (so it never lags them) and turns an older build's write into items.
pub(super) const CONNECTIONS: &str = "assistant/connections";

const PROVIDER_EXCLUDED: &[&str] = &["claudePath", "openaiKey", "anthropicKey"];
const SCOPED: &[&str] = &[
    "preferredIdentityIds",
    "folderIcons",
    "folderCountModes",
    "sharedCalendarColors",
    "emailKeywords",
    "myOtherAddresses",
    "pinnedFolders",
    "notificationMutes",
    "trustedSendersFrom",
    crate::shared_mail::ALL_FOLDERS,
    crate::identities::KEY_REPLY_ONLY,
];
const EXTRA_PREFS: &[&str] = &[
    "spellingDictionary",
    crate::rte::spell::LEARNED_NAMES,
    "filesSettings",
    "filesShowDetails",
    "subAddressTags",
    "nestedTags",
    "enableCrossAllView",
];

fn pref_kinds() -> &'static BTreeMap<String, String> {
    static KINDS: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    KINDS.get_or_init(|| {
        let schema = settings::schema_value();
        schema["tabs"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|tab| tab["rows"].as_array().into_iter().flatten())
            .filter_map(|row| Some((row["key"].as_str()?.into(), row["kind"].as_str()?.into())))
            .collect()
    })
}

fn pref_allowed(key: &str) -> bool {
    if key.is_empty() || key.starts_with("deviceSync.") || SCOPED.contains(&key) {
        return false;
    }
    if key.contains(['.', ':']) && !EXTRA_PREFS.contains(&key) {
        return crate::a11y::DEFAULTS.iter().any(|(name, _)| *name == key);
    }
    if matches!(
        key,
        "settingsSyncDisabled"
            | "replyDockShare"
            | "retentionConsent"
            | "adminKey"
            | "defaultMailApp"
            | "defaultCalendarApp"
            // device state, as in Inbox sync's DENY list
            | "doNotDisturb"
            | "calendarViewMode"
            | "protocolOpenMode"
    ) {
        return false;
    }
    EXTRA_PREFS.contains(&key)
        || crate::settings_sync::is_preference(key)
        || pref_kinds()
            .get(key)
            .is_some_and(|kind| matches!(kind.as_str(), "toggle" | "select" | "text" | "textarea"))
}

/// The section in a stored preference's record name. Kept as earlier builds named it, so devices
/// on different builds still read each other's records; [`switch_section`] says which "This
/// device only" switch covers it.
fn pref_section(key: &str) -> &'static str {
    if key.starts_with("calendar")
        || matches!(
            key,
            "birthdayCalendarColor" | "sharedCalendarColors"
        )
    {
        "calendar"
    } else if SCOPED.contains(&key)
        || key.starts_with("files")
        || key.starts_with("trustedSenders")
        || key == "doNotDisturb"
    {
        "mail"
    } else {
        "preferences"
    }
}

/// The "This device only" switch that covers a stored preference: by the settings page that
/// shows it, so each switch covers the pages its label names.
fn switch_section(key: &str) -> &'static str {
    match settings::page_tab(page_key(key)).as_deref() {
        Some("calendar" | "calendars") => "calendar",
        Some("message_list" | "reading" | "composing" | "organize" | "files") => "mail",
        _ => pref_section(key),
    }
}

/// The row key a stored preference is shown under, where they differ.
fn page_key(key: &str) -> &str {
    match key {
        "hoverActions" => "hoverAction:",
        _ => key,
    }
}

/// The switch section of a block: a preference's own, else the section its name starts with.
fn block_switch<'a>(name: &'a str, source: &Source) -> &'a str {
    match source {
        Source::Pref(key) | Source::Scoped(key, _) => switch_section(key),
        _ => name.split('/').next().unwrap_or(""),
    }
}

/// The section that carries this stored preference, including per-login preferences.
pub(crate) fn preference_section(key: &str) -> Option<&'static str> {
    (pref_allowed(key) || SCOPED.contains(&key)).then(|| switch_section(key))
}

/// Set with the Preferences "This device only" switch once it follows the settings pages
/// ([`switch_section`]). Never synced or exported, like every `deviceSync.` key.
pub(crate) const SWITCHES_BY_PAGE: &str = "deviceSync.switchesByPage";
const ONLY_PREFERENCES: &str = "deviceSync.only.preferences";

/// When the prefs are first read: an earlier build's Preferences switch also kept the Message
/// list, Reading, Composing, Folders and Calendar pages' settings on this device. They now go with
/// the Mail and Calendar switches, so those are turned on too and nothing kept here starts to
/// sync. Says whether it changed the prefs.
pub(crate) fn upgrade_switches(prefs: &mut Map<String, Value>) -> bool {
    if prefs.contains_key(SWITCHES_BY_PAGE) || !settings::get_bool(prefs, ONLY_PREFERENCES, false) {
        return false;
    }
    for section in ["mail", "calendar"] {
        prefs.insert(format!("deviceSync.only.{section}"), json!(true));
    }
    prefs.insert(SWITCHES_BY_PAGE.into(), json!(true));
    true
}

/// On every save: a Preferences switch this build saves already follows the pages.
pub(crate) fn mark_switches(prefs: &mut Map<String, Value>) {
    if settings::get_bool(prefs, ONLY_PREFERENCES, false) && !prefs.contains_key(SWITCHES_BY_PAGE) {
        prefs.insert(SWITCHES_BY_PAGE.into(), json!(true));
    }
}

pub(super) fn blocked(prefs: &Settings, section: &str) -> bool {
    prefs.bool(&format!("deviceSync.only.{section}"), false)
}

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Value,
    Map,
    Tree,
    Set,
    Search,
    Completions,
    LearnedNames,
}

const LEGACY_COMPOSE: &str = "compose-style.json";
const COMPLETIONS: &str = "compose-completions-v1";
const CONVENTIONS: &[&str] = &["greet", "close", "signFirst", "signFull"];
const COMPLETION_TABLES: &[&str] = &["phrases", "replies"];

fn item_id(shape: &Shape, value: &Value) -> String {
    match shape {
        Shape::Search => value_digest(&json!(value.as_str().unwrap_or("").to_ascii_lowercase())),
        _ => value
            .get("id")
            .and_then(Value::as_str)
            .map_or_else(|| value_digest(value), |id| digest(id.as_bytes())),
    }
}

fn split(shape: &Shape, value: &Value) -> Values {
    match shape {
        Shape::Value if !value.is_null() => Values::from([(String::new(), value.clone())]),
        Shape::Value => Values::new(),
        Shape::Map => value
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        Shape::Tree => {
            fn walk(value: &Value, path: &mut Vec<String>, items: &mut Values) {
                if let Some(fields) = value.as_object() {
                    for (key, child) in fields {
                        path.push(key.clone());
                        walk(child, path, items);
                        path.pop();
                    }
                } else if !path.is_empty() {
                    items.insert(json!(path).to_string(), value.clone());
                }
            }
            let mut items = Values::new();
            walk(value, &mut Vec::new(), &mut items);
            items
        }
        Shape::Set | Shape::Search => value
            .as_array()
            .into_iter()
            .flatten()
            .map(|value| (item_id(shape, value), value.clone()))
            .collect(),
        Shape::Completions => COMPLETION_TABLES.iter().flat_map(|&kind| {
            value[kind].as_object().into_iter().flatten().map(move |(text, count)| {
                (crate::smart_compose::completion_key(kind, text), json!([kind, text, count]))
            })
        }).collect(),
        Shape::LearnedNames => crate::rte::spell::bounded_names(value).into_iter().map(|(name, count)| {
            (name_record_key(&name), json!([name, count]))
        }).collect(),
    }
}

fn assemble(shape: &Shape, items: &Items, current: &Value) -> Value {
    let value = |key: &str| items.get(key).and_then(|r| r.value.as_ref());
    match shape {
        Shape::Value => value("").cloned().unwrap_or_default(),
        Shape::Map => Value::Object(
            items
                .iter()
                .filter_map(|(key, r)| Some((key.clone(), r.value.clone()?)))
                .collect(),
        ),
        Shape::Tree => {
            let mut tree = json!({});
            let mut ordered: Vec<_> = items
                .iter()
                .filter(|(_, record)| record.value.is_some())
                .collect();
            ordered.sort_by(|a, b| a.1.stamp.cmp(&b.1.stamp));
            for (key, record) in ordered {
                let Ok(path) = serde_json::from_str::<Vec<String>>(key) else {
                    continue;
                };
                if path.is_empty() || path.len() > 16 {
                    continue;
                }
                let mut node = &mut tree;
                for key in path {
                    if !node.is_object() {
                        *node = json!({});
                    }
                    node = &mut node[key];
                }
                *node = record.value.clone().unwrap_or_default();
            }
            tree
        }
        Shape::Search => Value::Array(
            recent_search_ids(items)
                .iter()
                .take(crate::search_history::MAX_RECENT)
                .filter_map(|id| value(id).cloned())
                .collect(),
        ),
        Shape::Completions => {
            let mut raw = json!({"phrases": {}, "replies": {}});
            for (key, record) in items {
                let Some(entry) = record.value.as_ref().and_then(Value::as_array) else { continue; };
                let [kind, text, count] = entry.as_slice() else { continue; };
                let (Some(kind), Some(text)) = (kind.as_str(), text.as_str()) else { continue; };
                if COMPLETION_TABLES.contains(&kind) && *key == crate::smart_compose::completion_key(kind, text) {
                    raw[kind][text] = count.clone();
                }
            }
            crate::smart_compose::promoted_completions(&raw)
        }
        Shape::LearnedNames => {
            let raw: Map<String, Value> = items.iter().filter_map(|(key, record)| {
                let [name, count] = record.value.as_ref()?.as_array()?.as_slice() else { return None; };
                let name = name.as_str()?;
                (*key == name_record_key(name)).then(|| (name.into(), count.clone()))
            }).collect();
            json!(crate::rte::spell::bounded_names(&Value::Object(raw)))
        }
        Shape::Set => {
            let current = current
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| item_id(shape, item));
            let mut additions: Vec<_> = items.iter().filter(|(_, r)| r.value.is_some()).collect();
            additions.sort_by(|a, b| a.1.stamp.cmp(&b.1.stamp));
            let mut order: Vec<_> = current.collect();
            let rest: Vec<_> = additions
                .iter()
                .filter(|(id, _)| !order.contains(id))
                .map(|(id, _)| (*id).clone())
                .collect();
            order.extend(rest);
            Value::Array(order.iter().filter_map(|key| value(key).cloned()).collect())
        }
    }
}

fn recent_search_ids(items: &Items) -> Vec<String> {
    let mut active: Vec<_> = items
        .iter()
        .filter(|(_, record)| record.value.is_some())
        .collect();
    active.sort_by(|(a_id, a), (b_id, b)| b.stamp.cmp(&a.stamp).then(a_id.cmp(b_id)));
    active.into_iter().map(|(id, _)| id.clone()).collect()
}

fn search_order(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item.is_string())
        .map(|item| item_id(&Shape::Search, item))
        .collect()
}

fn compact_searches(items: &mut Items) {
    for id in recent_search_ids(items)
        .into_iter()
        .skip(crate::search_history::MAX_RECENT)
    {
        // Keep the evicted revision. A later search for the same text can still win.
        items.get_mut(&id).expect("ranked search record").value = None;
    }
}

fn pref_shape(key: &str) -> Shape {
    match key {
        "trustedSenders" | "explicitSettings" | "emailKeywords" | "myOtherAddresses"
        | "pinnedFolders" => Shape::Set,
        "folderIcons" | "folderCountModes" | "spellingDictionary" => Shape::Tree,
        crate::rte::spell::LEARNED_NAMES => Shape::LearnedNames,
        "filesSettings"
        | "sharedCalendarColors"
        | "trustedSendersFrom"
        | "notificationMutes"
        | "preferredIdentityIds"
        | crate::shared_mail::ALL_FOLDERS
        | crate::identities::KEY_REPLY_ONLY => Shape::Map,
        _ => Shape::Value,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Pref(String),
    Scoped(String, Box<LoginId>),
    Assistant(String),
    File(PathBuf),
    Compose(PathBuf),
    Memory(String),
    Mcp(PathBuf),
}

fn stream(id: &LoginId) -> String {
    digest(format!("{}\n{}", id.server, id.principal()).as_bytes())
}

fn account_prefix(login: &str) -> String {
    format!("account:{login}")
}

fn local_scope(login: &str, account: &str) -> String {
    crate::login_store::account_scope(login, account)
}

fn scoped_read(prefs: &Map<String, Value>, key: &str, login: &LoginId) -> Value {
    let value = prefs.get(key);
    let local = &login.key;
    match key {
        "emailKeywords" | "myOtherAddresses" => settings::login_list(value, local)
            .cloned()
            .unwrap_or_default(),
        "sharedCalendarColors" => crate::calendar::login_colors(value, local),
        "pinnedFolders" => {
            let prefix = format!("{}|", account_prefix(local));
            json!(folders::decode_pinned(value)
                .iter()
                .filter_map(|pin| pin.strip_prefix(&prefix))
                .collect::<Vec<_>>())
        }
        "notificationMutes" => {
            let mutes = folders::Mutes::decode(value);
            let prefix = format!("{}\n", account_prefix(local));
            let accounts = mutes.accounts.iter().filter_map(|scope| {
                scope
                    .strip_prefix(&prefix)
                    .map(|id| (id.to_owned(), json!(true)))
            });
            let boxes = mutes
                .mailboxes
                .iter()
                .filter_map(|(key, muted)| Some((key.strip_prefix(&prefix)?.into(), json!(muted))));
            Value::Object(accounts.chain(boxes).collect())
        }
        "trustedSendersFrom" => {
            let tags: BTreeMap<_, _> = login
                .accounts
                .iter()
                .map(|account| {
                    (
                        crate::trustbook::account_tag(&format!("{local}\n{account}")),
                        account,
                    )
                })
                .collect();
            Value::Object(
                value
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter_map(|(email, tag)| {
                        Some((email.clone(), json!(tags.get(tag.as_str()?)?)))
                    })
                    .collect(),
            )
        }
        _ => {
            let map: Map<_, _> = login
                .accounts
                .iter()
                .filter_map(|account| {
                    let scope = local_scope(local, account);
                    let v = if matches!(
                        key,
                        "preferredIdentityIds" | crate::shared_mail::ALL_FOLDERS | crate::identities::KEY_REPLY_ONLY
                    ) {
                        value?.get(scope)
                    } else {
                        folders::appearance_map(value, &scope)
                    }?;
                    Some((account.clone(), v.clone()))
                })
                .collect();
            Value::Object(map)
        }
    }
}

fn scoped_write(prefs: &mut Map<String, Value>, key: &str, login: &LoginId, value: Value) {
    let local = &login.key;
    let old = prefs.get(key);
    let next =
        match key {
            "emailKeywords" | "myOtherAddresses" => {
                settings::store_login_list(prefs, key, local, value);
                return;
            }
            "sharedCalendarColors" => crate::calendar::with_login_colors(old, local, &value),
            "pinnedFolders" => {
                let prefix = format!("{}|", account_prefix(local));
                let mut pins = folders::decode_pinned(old);
                pins.retain(|pin| !pin.starts_with(&prefix));
                pins.extend(
                    folders::decode_pinned(Some(&value))
                        .iter()
                        .map(|pin| format!("{prefix}{pin}")),
                );
                json!(pins)
            }
            "notificationMutes" => {
                let mut mutes = folders::Mutes::decode(old);
                for account in &login.accounts {
                    mutes.forget_scope(&local_scope(local, account));
                }
                for (item, muted) in value.as_object().into_iter().flatten() {
                    if let Some((account, id)) = item.split_once('/') {
                        if login.accounts.iter().any(|a| a == account) {
                            if let Some(muted) = muted.as_bool() {
                                mutes
                                    .mailboxes
                                    .insert(format!("{}/{id}", local_scope(local, account)), muted);
                            }
                        }
                    } else if muted == true && login.accounts.contains(item) {
                        mutes.accounts.push(local_scope(local, item));
                    }
                }
                mutes.encode()
            }
            "trustedSendersFrom" => {
                let mut tags = old.and_then(Value::as_object).cloned().unwrap_or_default();
                let scopes: BTreeMap<_, _> = login
                    .accounts
                    .iter()
                    .map(|account| {
                        (
                            account.as_str(),
                            crate::trustbook::account_tag(&format!("{local}\n{account}")),
                        )
                    })
                    .collect();
                tags.retain(|_, tag| !scopes.values().any(|hash| tag == hash.as_str()));
                tags.extend(value.as_object().into_iter().flatten().filter_map(
                    |(email, account)| Some((email.clone(), json!(scopes.get(account.as_str()?)?))),
                ));
                Value::Object(tags)
            }
            "preferredIdentityIds" => {
                let mut all = old.and_then(Value::as_object).cloned().unwrap_or_default();
                for account in &login.accounts {
                    let scope = local_scope(local, account);
                    if let Some(id) = value[account].as_str() {
                        all.insert(scope, json!(id));
                    } else {
                        all.remove(&scope);
                    }
                }
                Value::Object(all)
            }
            // both a list of ids per account
            crate::shared_mail::ALL_FOLDERS | crate::identities::KEY_REPLY_ONLY => {
                let mut all = old.and_then(Value::as_object).cloned().unwrap_or_default();
                for account in &login.accounts {
                    let scope = local_scope(local, account);
                    if let Some(ids) = value[account]
                        .as_array()
                        .filter(|ids| ids.iter().all(Value::is_string))
                    {
                        all.insert(scope, json!(ids));
                    } else {
                        all.remove(&scope);
                    }
                }
                Value::Object(all)
            }
            _ => {
                let mut all = old.cloned().unwrap_or_default();
                for account in &login.accounts {
                    all = folders::with_appearance_map(
                        Some(&all),
                        &local_scope(local, account),
                        value[account].clone(),
                    );
                }
                all
            }
        };
    prefs.insert(key.into(), next);
}

struct Block {
    source: Source,
    shape: Shape,
    value: Value,
}

pub(super) struct Snapshot {
    blocks: BTreeMap<String, Block>,
    pub(super) values: Blocks<Value>,
}

fn read_file(path: &Path) -> Result<Value, String> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(error) => return Err(error.to_string()),
    };
    let limit = if is_chat(path) { CHAT_READ_BYTES } else { MAX_BYTES };
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(format!("{} is larger than {} MiB, so it cannot sync.", file_label(path), limit >> 20));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| format!("{} contains invalid JSON, so it cannot sync.", file_label(path)))
}

fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(|| "A local sync file".into(), |n| n.to_string_lossy().into_owned())
}

/// Chat history: device sync uploads only the newest conversations up to this size (F20). Older
/// ones stay in each device's own `chat.json`; they are left out of the document, never removed.
pub(super) const CHAT_SYNC_BYTES: usize = 1024 * 1024;
/// A local chat history is read up to this size; it is never trimmed on disk.
const CHAT_READ_BYTES: usize = 64 * 1024 * 1024;

fn is_chat(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "chat.json")
}

fn is_chat_block(name: &str) -> bool {
    name == "history/chat.json" || name.starts_with("history/chat.json/")
}

/// Leaves only the newest chat conversations (by `updated`) within [`CHAT_SYNC_BYTES`] in each
/// chat block. Dropped records simply leave the document: no tombstone, so no device deletes
/// them (`resolved` keeps local conversations the document has no record of). Returns how many
/// were left out.
pub(super) fn cap_chat(items: &mut Blocks<Record>) -> usize {
    let size = |r: &Record| serde_json::to_vec(r).map_or(0, |b| b.len() + 1);
    let mut dropped = 0;
    for (_, records) in items.iter_mut().filter(|(name, _)| is_chat_block(name)) {
        let mut total: usize = records.values().map(size).sum();
        if total <= CHAT_SYNC_BYTES {
            continue;
        }
        let mut live: Vec<(i64, String)> = records
            .iter()
            .filter_map(|(id, r)| {
                Some((r.value.as_ref()?["updated"].as_i64().unwrap_or_default(), id.clone()))
            })
            .collect();
        live.sort();
        for (_, id) in live {
            if total <= CHAT_SYNC_BYTES {
                break;
            }
            if let Some(record) = records.remove(&id) {
                total -= size(&record);
                dropped += 1;
            }
        }
    }
    dropped
}

fn public_mcp_url(value: &Value) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(value.as_str()?).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn mcp_list(value: &Value) -> Value {
    Value::Object(
        value["mcpServers"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, entry)| {
                let entry = entry.as_object()?;
                let mut public = Map::new();
                for key in ["type", "enabled", "description"] {
                    if let Some(value) = entry
                        .get(key)
                        .filter(|value| value.is_boolean() || value.is_string())
                    {
                        public.insert(key.into(), value.clone());
                    }
                }
                if let Some(url) = entry.get("url").and_then(public_mcp_url) {
                    public.insert("url".into(), json!(url.as_str()));
                }
                Some((id.clone(), Value::Object(public)))
            })
            .collect(),
    )
}

fn merge_mcp(local: &Value, updated: &Value) -> Value {
    let public = mcp_list(&json!({"mcpServers": updated}));
    let mut file = local.as_object().cloned().unwrap_or_default();
    let mut servers = Map::new();
    for (id, entry) in public.as_object().into_iter().flatten() {
        let original = &local["mcpServers"][id];
        let mut old = original.as_object().cloned().unwrap_or_default();
        for key in ["type", "enabled", "description"] {
            old.remove(key);
        }
        let old_url = public_mcp_url(&original["url"]);
        let new_url = public_mcp_url(&entry["url"]);
        let local_only_url =
            original["url"].as_str().is_some_and(|url| !url.is_empty()) && old_url.is_none();
        if !local_only_url {
            old.remove("url");
            if let Some(url) = &new_url {
                old.insert("url".into(), json!(url.as_str()));
            }
            if old_url.as_ref().map(reqwest::Url::origin)
                != new_url.as_ref().map(reqwest::Url::origin)
            {
                old.remove("headers");
            }
        }
        old.extend(
            entry
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, _)| key.as_str() != "url")
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        servers.insert(id.clone(), Value::Object(old));
    }
    file.insert("mcpServers".into(), Value::Object(servers));
    Value::Object(file)
}

pub(super) fn logins(client: &Client) -> Vec<LoginId> {
    let mut logins: Vec<_> = crate::oauth::descriptors()
        .unwrap_or_default()
        .into_iter()
        .filter(LoginId::verified_descriptor)
        .collect();
    if let Some(login) = client
        .sync_login()
        .filter(|login| !logins.iter().any(|item| item.key == login.key))
    {
        logins.push(login.clone());
    }
    logins
}

fn add(
    blocks: &mut BTreeMap<String, Block>,
    prefs: &Settings,
    section: &str,
    name: &str,
    source: Source,
    shape: Shape,
    value: Value,
) {
    if !blocked(prefs, section) {
        blocks.insert(
            format!("{section}/{name}"),
            Block {
                source,
                shape,
                value,
            },
        );
    }
}

/// A preference's block: named by its record section, left out when its switch is on.
fn add_pref(
    blocks: &mut BTreeMap<String, Block>,
    prefs: &Settings,
    key: &str,
    name: &str,
    source: Source,
    shape: Shape,
    value: Value,
) {
    if !blocked(prefs, switch_section(key)) {
        blocks.insert(format!("{}/{name}", pref_section(key)), Block { source, shape, value });
    }
}

fn compose_blocks(value: &Value) -> Vec<(&'static str, Shape, Value)> {
    vec![(LEGACY_COMPOSE, Shape::Tree, compose_projection(&Shape::Tree, value)),
        (COMPLETIONS, Shape::Completions, compose_projection(&Shape::Completions, value))]
}

fn compose_projection(shape: &Shape, value: &Value) -> Value {
    if *shape == Shape::Completions { return crate::smart_compose::promoted_completions(value); }
    Value::Object(CONVENTIONS.iter().filter_map(|&k| Some((k.into(), value.get(k)?.clone()))).collect())
}

fn name_record_key(name: &str) -> String {
    crate::smart_compose::completion_key(crate::rte::spell::LEARNED_NAMES, name)
}

fn migrate_name_records(records: &mut Items) {
    let mut migrated = Items::new();
    records.retain(|key, record| {
        let Ok(path) = serde_json::from_str::<Vec<String>>(key) else { return true; };
        if let ([name], Some(count)) = (path.as_slice(), record.value.as_ref()) {
            super::merge_items(&mut migrated, &Items::from([(name_record_key(name), Record {
                stamp: record.stamp.clone(), value: Some(json!([name, count])),
            })]));
        }
        // Old literal-key tombstones can also be generated by a device switching key formats.
        false
    });
    super::merge_items(records, &migrated);
}

fn compact_hashed_records(records: &mut Items, shape: Shape, tombstone_limit: usize) {
    let kept = split(&shape, &assemble(&shape, records, &Value::Null));
    // Limit tombstones too. Their keys carry only the digest, even after a device removes a phrase.
    let mut removed: Vec<_> = records.iter().filter(|(key, record)| record.value.is_none()
        && key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())).map(|(key, record)| (&record.stamp, key)).collect();
    removed.sort_unstable_by(|a, b| b.cmp(a));
    let removed: std::collections::HashSet<_> = removed.into_iter().take(tombstone_limit).map(|(_, key)| key.clone()).collect();
    records.retain(|key, _| kept.contains_key(key) || removed.contains(key));
}

impl Snapshot {
    pub(super) fn search_order(&self, block: &str) -> Option<Vec<String>> {
        self.blocks
            .get(block)
            .filter(|block| block.shape == Shape::Search)
            .map(|block| search_order(&block.value))
    }

    pub(super) fn compact(&self, items: &mut Blocks<Record>) {
        // Remove geometry published by versions that allowed this preference to sync.
        items.remove("preferences/replyDockShare");
        for (name, records) in items.iter_mut() {
            if name.starts_with("compose/compose-completions-v1/") {
                compact_hashed_records(records, Shape::Completions, 640);
            } else if name == "preferences/spellingLearnedNames" {
                migrate_name_records(records);
                compact_hashed_records(records, Shape::LearnedNames, crate::rte::spell::NAME_LIMIT);
            } else if name.starts_with("compose/compose-style.json/") {
                // Strip the literal keys previously published by the experimental format.
                records.retain(|key, _| serde_json::from_str::<Vec<String>>(key).ok().is_some_and(|path|
                    path.first().is_some_and(|field| CONVENTIONS.contains(&field.as_str()))));
            }
        }
        for (name, block) in &self.blocks {
            if block.shape == Shape::Search {
                if let Some(records) = items.get_mut(name) {
                    compact_searches(records);
                }
            }
        }
    }

    fn syncs_connections(&self) -> bool {
        self.blocks.contains_key(CONNECTION_ITEMS)
    }

    /// Before this device's edits are merged: an older build's write of the whole list becomes
    /// per-connection records, and a document without them gets them from the list.
    pub(super) fn reconcile_connections(&self, items: &mut Blocks<Record>) {
        if self.syncs_connections() {
            reconcile_connections(items);
        }
    }

    /// After the merge: the whole list for older builds, from the merged per-connection records.
    pub(super) fn publish_connections(&self, items: &mut Blocks<Record>) {
        if self.syncs_connections() {
            publish_connections(items);
        }
    }

    /// The first sync of a profile an older build synced still needs its per-connection baseline,
    /// from `carry_connection_baseline` once the document is read.
    pub(super) fn needs_connection_baseline(&self, applied: &Blocks<String>) -> bool {
        self.syncs_connections()
            && !applied.contains_key(CONNECTION_ITEMS)
            && applied.contains_key(CONNECTIONS)
    }

    /// The per-connection baseline of a profile an older build synced, from its whole-list one:
    /// the local list when it is unchanged since, else the document's list when that is the one
    /// last applied here (an exact three-way base: only what changed here becomes an edit). When
    /// both changed, the document's records and this device's last check-in (`last_sync`) decide
    /// per connection held here: one not changed since that check-in is compared with the local
    /// list (a local edit goes out); one changed since keeps the document's version. A connection
    /// not held here never becomes a removal: the older build kept only a hash of the list it
    /// applied, so it may never have been here (added elsewhere during a pause); the document's
    /// version comes in. Without records or a check-in, the local list counts as edited in full,
    /// as the older build would have sent it.
    pub(super) fn carry_connection_baseline(
        &self,
        applied: &mut Blocks<String>,
        document: &Blocks<Record>,
        last_sync: Option<i64>,
    ) {
        if !self.needs_connection_baseline(applied) {
            return;
        }
        let local = &self.blocks[CONNECTION_ITEMS].value;
        let whole = &applied[CONNECTIONS];
        let items = if *whole == hashes(&Shape::Value, local) {
            hashes(&Shape::Set, local)
        } else if let Some(list) = Self::document_connections(document)
            .filter(|list| *whole == hashes(&Shape::Value, list))
        {
            hashes(&Shape::Set, list)
        } else if let (Some(records), Some(since)) = (document.get(CONNECTION_ITEMS), last_sync) {
            let here = split(&Shape::Set, local);
            records
                .iter()
                .filter_map(|(id, record)| {
                    let base = match (&record.value, here.get(id)) {
                        (Some(value), Some(_)) if record.stamp.0 <= since => value,
                        (_, Some(value)) => value,
                        // not here: the older build's baseline is one hash, so whether this
                        // device ever had it is unknown; the document's comes in
                        _ => return None,
                    };
                    Some((id.clone(), value_digest(base)))
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        applied.insert(CONNECTION_ITEMS.into(), items);
    }

    /// The whole list as the document holds it.
    fn document_connections(items: &Blocks<Record>) -> Option<&Value> {
        items.get(CONNECTIONS)?.get("")?.value.as_ref()
    }

    pub(super) fn read(client: &Client) -> Result<Self, String> {
        let prefs = Settings::load();
        let _guard = FILES.lock().unwrap_or_else(|e| e.into_inner());
        let mut blocks = BTreeMap::new();
        let mut keys: Vec<&str> = prefs.prefs.keys().map(String::as_str).collect();
        for key in pref_kinds()
            .keys()
            .map(String::as_str)
            .chain(crate::settings_sync::preference_names())
        {
            keys.push(key);
        }
        for key in EXTRA_PREFS {
            keys.push(key);
        }
        keys.sort_unstable();
        keys.dedup();
        for key in keys.into_iter().filter(|key| pref_allowed(key)) {
            add_pref(
                &mut blocks,
                &prefs,
                key,
                key,
                Source::Pref(key.into()),
                pref_shape(key),
                prefs.prefs.get(key).cloned().unwrap_or_default(),
            );
        }
        if !blocked(&prefs, "assistant") {
            let assistant = config::sync_settings()?;
            for key in config::FIELDS
                .into_iter()
                .filter(|key| !PROVIDER_EXCLUDED.contains(key))
            {
                // The connections sync one record per connection; `assistant/connections` is
                // written from them for older builds (see `publish_connections`).
                let (name, shape) = match key {
                    "connections" => (CONNECTION_ITEMS_NAME, Shape::Set),
                    _ => (key, Shape::Value),
                };
                add(
                    &mut blocks,
                    &prefs,
                    "assistant",
                    name,
                    Source::Assistant(key.into()),
                    shape,
                    assistant[key].clone(),
                );
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        let memory_path = crate::account_data_dir().join("ai-memory.json");
        let memories = if blocked(&prefs, "history") {
            Value::Null
        } else {
            read_file(&memory_path)?
        };
        for login in logins(client) {
            let id = stream(&login);
            if !seen.insert(id.clone()) {
                continue;
            }
            for key in SCOPED {
                add_pref(
                    &mut blocks,
                    &prefs,
                    key,
                    &format!("{key}/{id}"),
                    Source::Scoped((*key).into(), Box::new(login.clone())),
                    pref_shape(key),
                    scoped_read(&prefs.prefs, key, &login),
                );
            }
            let Some(dir) = crate::login_data_dir(&login.key) else {
                continue;
            };
            add(
                &mut blocks,
                &prefs,
                "history",
                &format!("memory/{id}"),
                Source::Memory(login.key.clone()),
                Shape::Set,
                memories[&login.key].clone(),
            );
            if !blocked(&prefs, "compose") {
                let path = dir.join("compose-style.json");
                for (name, shape, value) in compose_blocks(&read_file(&path)?) {
                    add(&mut blocks, &prefs, "compose", &format!("{name}/{id}"), Source::Compose(path.clone()), shape, value);
                }
            }
            for (section, name, shape) in [
                ("search", "search-history.json", Shape::Search),
                ("mail", "files.json", Shape::Set),
                ("mail", crate::saved_searches::FILE, Shape::Set),
                ("history", "chat.json", Shape::Set),
            ] {
                if blocked(&prefs, section) {
                    continue;
                }
                let path = dir.join(name);
                let mut value = read_file(&path)?;
                if name == "files.json" {
                    value = value["filesFavorites"].clone();
                }
                add(
                    &mut blocks,
                    &prefs,
                    section,
                    &format!("{name}/{id}"),
                    Source::File(path),
                    shape,
                    value,
                );
            }
        }
        if !blocked(&prefs, "history") {
            let path = crate::config_dir().join("chat.json");
            let value = read_file(&path)?;
            add(
                &mut blocks,
                &prefs,
                "history",
                "chat.json",
                Source::File(path),
                Shape::Set,
                value,
            );
        }
        if !blocked(&prefs, "mcp") {
            let path = crate::config_dir().join("mcp.json");
            let value = mcp_list(&read_file(&path)?);
            add(
                &mut blocks,
                &prefs,
                "mcp",
                "mcp.json",
                Source::Mcp(path),
                Shape::Map,
                value,
            );
        }
        let values = blocks
            .iter()
            .map(|(name, block)| (name.clone(), split(&block.shape, &block.value)))
            .collect();
        Ok(Self { blocks, values })
    }

    pub(super) fn landing(&self, items: &Blocks<Record>) -> Blocks<String> {
        self.blocks
            .iter()
            .map(|(name, block)| {
                (
                    name.clone(),
                    hashes(&block.shape, &resolved(name, block, items)),
                )
            })
            .collect()
    }

    pub(super) fn record_first_contact(&self, applied: &mut Blocks<String>) {
        for (name, block) in &self.blocks {
            applied
                .entry(name.clone())
                .or_insert_with(|| hashes(&block.shape, &block.value));
        }
    }

    pub(super) fn merge_pending_inbox(
        &self,
        pending: &[crate::settings_sync::LocalPending],
        items: &mut Blocks<Record>,
        stamp: &super::Stamp,
    ) {
        if pending.is_empty() {
            return;
        }
        let latest = items
            .values()
            .flat_map(|block| block.values())
            .map(|record| record.stamp.0)
            .max()
            .unwrap_or_default();
        let mut stamp = super::Stamp(stamp.0.max(latest.saturating_add(1)), stamp.1.clone());
        for edit in pending {
            let scope = edit
                .owner
                .strip_prefix("account:")
                .and_then(|owner| owner.split_once('\n'));
            for (name, block) in &self.blocks {
                let (local, common) = match &block.source {
                    Source::Pref(key) if key == &edit.key => {
                        (edit.value.clone().unwrap_or_else(|| block.value.clone()), edit.common.clone())
                    }
                    Source::Scoped(key, login) if key == &edit.key => {
                        let Some((_, account)) = scope.filter(|(owner, _)| *owner == login.key)
                        else {
                            continue;
                        };
                        // Inbox sync's journal keeps these as this account's entry alone
                        if matches!(
                            key.as_str(),
                            crate::identities::KEY_PREFERRED
                                | crate::identities::KEY_REPLY_ONLY
                                | crate::shared_mail::ALL_FOLDERS
                        ) || folders::APPEARANCE_KEYS.contains(&key.as_str())
                        {
                            if !login.accounts.iter().any(|id| id == account) {
                                continue;
                            }
                            let wrap = |value: &Value| {
                                if value.is_null() {
                                    json!({})
                                } else {
                                    json!({(account): value})
                                }
                            };
                            (wrap(edit.value.as_ref().unwrap_or(&block.value[account])), wrap(&edit.common))
                        } else {
                            (edit.value.clone().unwrap_or_else(|| block.value.clone()), edit.common.clone())
                        }
                    }
                    _ => continue,
                };
                let changes = if block.shape == Shape::Value {
                    // The journal marks the entire scalar, including an explicit reset to default.
                    Items::from([(
                        String::new(),
                        Record {
                            stamp: stamp.clone(),
                            value: (!local.is_null()).then_some(local),
                        },
                    )])
                } else {
                    super::difference(
                        &split(&block.shape, &local),
                        Some(&hashes(&block.shape, &common)),
                        &stamp,
                        &value_digest,
                    )
                };
                if !changes.is_empty() {
                    super::merge_items(items.entry(name.clone()).or_default(), &changes);
                }
            }
            stamp.0 = stamp.0.saturating_add(1);
        }
    }

    /// Apply only values still based on the snapshot that was sent. A local edit during the
    /// requests remains on disk and is picked up by the queued sync instead of being overwritten.
    pub(super) fn apply(
        &self,
        client: &Client,
        items: &Blocks<Record>,
    ) -> Result<(Blocks<String>, Vec<String>), String> {
        let mut applied = Blocks::new();
        let mut changed = Vec::new();
        settings::with_live(|prefs| {
            if !super::is_selected(client) {
                return Err("The sync account changed.");
            }
            let before = prefs.prefs.clone();
            for (name, block) in &self.blocks {
                let section = block_switch(name, &block.source);
                let current = match &block.source {
                    Source::Pref(key) => prefs.prefs.get(key).cloned().unwrap_or_default(),
                    Source::Scoped(key, login) => scoped_read(&prefs.prefs, key, login),
                    _ => continue,
                };
                if blocked(prefs, section) || current != block.value {
                    continue;
                }
                let mut next = resolved(name, block, items);
                if matches!(&block.source, Source::Pref(key) if key == crate::rte::spell::LEARNED_NAMES) && !next.is_null() {
                    next = json!(crate::rte::spell::bounded_names(&next));
                }
                match &block.source {
                    Source::Pref(key) if next != current => {
                        if next.is_null() {
                            prefs.prefs.remove(key);
                        } else {
                            prefs.prefs.insert(key.clone(), next.clone());
                        }
                        changed.push(key.clone());
                    }
                    Source::Scoped(key, login) if next != current => {
                        scoped_write(&mut prefs.prefs, key, login, next.clone());
                        changed.push(key.clone());
                    }
                    _ => {}
                }
                let applied_value = match &block.source {
                    Source::Scoped(key, login) => scoped_read(&prefs.prefs, key, login),
                    _ => next,
                };
                applied.insert(name.clone(), hashes(&block.shape, &applied_value));
            }
            if before != prefs.prefs {
                if before.get(crate::rte::spell::LEARNED_NAMES) != prefs.prefs.get(crate::rte::spell::LEARNED_NAMES)
                    || before.get("spellingDictionary") != prefs.prefs.get("spellingDictionary") {
                    crate::rte::spell::reload();
                }
                prefs.save();
                if !Settings::flush_checked() {
                    return Err("Could not save synced preferences locally.");
                }
            }
            Ok(())
        })?;
        // The provider settings have a separate writer and the profile files have their own lock.
        let prefs = Settings::load();
        let _guard = FILES.lock().unwrap_or_else(|e| e.into_inner());
        if !super::is_selected(client) {
            return Err("The sync account changed.".into());
        }
        let mut provider = Vec::new();
        for (name, block) in &self.blocks {
            if blocked(&prefs, block_switch(name, &block.source)) {
                continue;
            }
            let next = resolved(name, block, items);
            match &block.source {
                Source::Assistant(key) => {
                    provider.push((key.clone(), block.value.clone(), next.clone()));
                    continue;
                }
                Source::Memory(login) => {
                    let path = crate::account_data_dir().join("ai-memory.json");
                    let mut all = read_file(&path)?.as_object().cloned().unwrap_or_default();
                    if all.get(login).unwrap_or(&Value::Null) != &block.value {
                        continue;
                    }
                    if next != block.value {
                        all.insert(login.clone(), next.clone());
                        settings::write_file(&path, &all).map_err(|e| e.to_string())?;
                        changed.push("deviceSync.history".into());
                    }
                }
                Source::Compose(path) => {
                    let current = read_file(path)?;
                    if compose_projection(&block.shape, &current) != block.value { continue; }
                    let next = compose_projection(&block.shape, &next);
                    let completions = if block.shape == Shape::Completions { next.clone() }
                        else { compose_projection(&Shape::Completions, &current) };
                    let conventions = if block.shape == Shape::Tree { next.clone() }
                        else { compose_projection(&Shape::Tree, &current) };
                    let mut combined = current.as_object().cloned().unwrap_or_default();
                    for key in CONVENTIONS.iter().chain(COMPLETION_TABLES) { combined.remove(*key); }
                    combined.extend(conventions.as_object().into_iter().flatten().map(|(k,v)| (k.clone(), v.clone())));
                    combined.extend(completions.as_object().into_iter().flatten().map(|(k,v)| (k.clone(), v.clone())));
                    if Value::Object(combined.clone()) != current && !current.is_null() || next != block.value {
                        settings::write_file(path, &combined).map_err(|err| err.to_string())?;
                        crate::smart_compose::invalidate_saved_style();
                        changed.push("deviceSync.compose".into());
                    }
                    applied.insert(name.clone(), hashes(&block.shape, &next));
                    continue;
                }
                Source::File(path) => {
                    let mut file = read_file(path)?;
                    if path.ends_with("files.json") {
                        if file["filesFavorites"] != block.value {
                            continue;
                        }
                        if next == block.value {
                            applied.insert(name.clone(), hashes(&block.shape, &next));
                            continue;
                        }
                        if !file.is_object() {
                            file = json!({});
                        }
                        file["filesFavorites"] = next.clone();
                    } else {
                        if file != block.value {
                            continue;
                        }
                        file = next.clone();
                    }
                    if next != block.value {
                        settings::write_text(path, &file.to_string()).map_err(|e| e.to_string())?;
                        changed.push(format!(
                            "deviceSync.{}",
                            name.split('/').next().unwrap_or("")
                        ));
                    }
                }
                Source::Mcp(path) => {
                    let current = read_file(path)?;
                    if mcp_list(&current) != block.value {
                        continue;
                    }
                    if next == block.value {
                        applied.insert(name.clone(), hashes(&block.shape, &next));
                        continue;
                    }
                    let mcp = merge_mcp(&current, &next);
                    if mcp != current {
                        let object = mcp.as_object().expect("MCP registry object");
                        settings::write_file(path, object).map_err(|e| e.to_string())?;
                    }
                    applied.insert(name.clone(), hashes(&block.shape, &mcp_list(&mcp)));
                    continue;
                }
                _ => continue,
            }
            applied.insert(name.clone(), hashes(&block.shape, &next));
        }
        for (field, value) in config::apply_sync_settings(&provider)? {
            if provider
                .iter()
                .any(|(key, before, _)| *key == field && *before != value)
            {
                changed.push("deviceSync.assistant".into());
            }
            if field == "connections" {
                // `value` is the list as applied, by id (see `config::connections_by_id`). The
                // whole-list baseline is kept too, for an older build of this profile (and the
                // carry after it): the saved list in its own order, which is what an older build
                // compares, unless a connection kept here differs from what was applied.
                let saved = config::sync_settings()?["connections"].take();
                let whole = if split(&Shape::Set, &saved) == split(&Shape::Set, &value) {
                    &saved
                } else {
                    &value
                };
                applied.insert(CONNECTIONS.into(), hashes(&Shape::Value, whole));
                applied.insert(CONNECTION_ITEMS.into(), hashes(&Shape::Set, &value));
                continue;
            }
            applied.insert(format!("assistant/{field}"), hashes(&Shape::Value, &value));
        }
        Ok((applied, changed))
    }

    pub(super) fn migration(
        &self,
        client: &Client,
        settings: Map<String, Value>,
    ) -> Blocks<Record> {
        let selected = client.sync_login().map(stream);
        let mut imported = Blocks::new();
        for (key, mut value) in settings {
            if SCOPED.contains(&key.as_str()) {
                if matches!(
                    key.as_str(),
                    crate::identities::KEY_PREFERRED
                        | crate::identities::KEY_REPLY_ONLY
                        | crate::shared_mail::ALL_FOLDERS
                ) {
                    let legacy_key = crate::identities::account_key(&client.username, &client.base);
                    value = value
                        .get(legacy_key)
                        .map_or(Value::Null, |v| json!({(client.account.clone()): v}));
                }
                if folders::APPEARANCE_KEYS.contains(&key.as_str()) {
                    value = json!({(client.account.clone()): value});
                }
            }
            let mut name = format!("{}/{key}", pref_section(&key));
            if SCOPED.contains(&key.as_str()) {
                let Some(stream) = &selected else {
                    continue;
                };
                name.push('/');
                name.push_str(stream);
            }
            if let Some(block) = self.blocks.get(&name) {
                imported.insert(
                    name,
                    super::difference(
                        &split(&block.shape, &value),
                        None,
                        &super::Stamp::default(),
                        &value_digest,
                    ),
                );
            }
        }
        imported
    }
}

fn live_connections(items: &Items) -> Values {
    items
        .iter()
        .filter_map(|(id, record)| Some((id.clone(), record.value.clone()?)))
        .collect()
}

/// Marks the stamp of a removal read from an older build's whole list (see `removes_key`). Old
/// builds keep item records as they are, so the mark lasts.
const LIST_REMOVAL: &str = "/list";

/// Whether a connection record removes the connection's key: a tombstone, unless an older
/// build's whole list made it. Such a list may only be stale (written before that build saw the
/// connection); a real removal on an older build deletes the key there and sends its own key
/// tombstone.
pub(super) fn removes_key(record: &Record) -> bool {
    record.value.is_none() && !record.stamp.1.ends_with(LIST_REMOVAL)
}

/// When the whole-list record is newer than every per-connection record, an older build wrote
/// it (this build stamps it with the newest item's stamp), or the document has no items yet. It
/// replaced a list equal to the items, so the items are the base of a three-way diff: each
/// connection it changed, added or removed gets a record with its stamp. A connection edited on
/// this device since is not in the document yet, so it is not reverted. A removed connection (a
/// tombstone) is never restored by it: ids are random, so only a stale list names one.
fn reconcile_connections(items: &mut Blocks<Record>) {
    let Some(whole) = items.get(CONNECTIONS).and_then(|block| block.get("")).cloned() else {
        return;
    };
    // only a list is a list: a tombstone or another value says nothing about the connections
    let Some(written) = whole.value.as_ref().filter(|value| value.is_array()) else {
        return;
    };
    let written = split(&Shape::Set, written);
    let current = items.entry(CONNECTION_ITEMS.into()).or_default();
    if current.values().any(|record| record.stamp >= whole.stamp) {
        return;
    }
    let base = live_connections(current);
    let removal = Stamp(whole.stamp.0, format!("{}{LIST_REMOVAL}", whole.stamp.1));
    let changes: Items = base
        .keys()
        .chain(written.keys())
        .filter(|id| base.get(*id) != written.get(*id))
        .filter(|id| !current.get(*id).is_some_and(|record| record.value.is_none()))
        .map(|id| {
            let value = written.get(id).cloned();
            let stamp = if value.is_some() { whole.stamp.clone() } else { removal.clone() };
            (id.clone(), Record { stamp, value })
        })
        .collect();
    super::merge_items(current, &changes);
    if current.is_empty() {
        items.remove(CONNECTION_ITEMS);
    }
}

/// The whole-list record from the merged items: the document's order, then additions; stamped
/// with the newest item's stamp (never older than the record it replaces), so an older build's
/// next write is newer than every item and is recognised by `reconcile_connections`.
fn publish_connections(items: &mut Blocks<Record>) {
    let Some(current) = items.get(CONNECTION_ITEMS).filter(|block| !block.is_empty()) else {
        return;
    };
    let previous = items.get(CONNECTIONS).and_then(|block| block.get(""));
    let order = previous.and_then(|r| r.value.clone()).unwrap_or_default();
    let value = assemble(&Shape::Set, current, &order);
    let stamp = current
        .values()
        .map(|record| &record.stamp)
        .chain(previous.map(|record| &record.stamp))
        .max()
        .cloned()
        .unwrap_or_default();
    items.entry(CONNECTIONS.into()).or_default().insert(
        String::new(),
        Record {
            stamp,
            value: Some(value),
        },
    );
}

/// The item ids (see `item_id`) of connections that are live after this merge although a
/// removal was part of it: the document held a tombstone this device's edit overrode, or this
/// device's removal lost to a newer edit. Their keys must not be deleted with the removal.
pub(super) fn revived_connections(
    remote: Option<&Items>,
    local: Option<&Items>,
    merged: &Blocks<Record>,
) -> std::collections::BTreeSet<String> {
    let removed = |items: Option<&Items>, id: &str| {
        items
            .and_then(|items| items.get(id))
            .is_some_and(|record| record.value.is_none())
    };
    merged
        .get(CONNECTION_ITEMS)
        .into_iter()
        .flatten()
        .filter(|(id, record)| {
            record.value.is_some() && (removed(remote, id) || removed(local, id))
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// The item id of the connection a key entry `ai-<id>-key` belongs to.
pub(super) fn key_connection(slot: &str) -> Option<String> {
    let id = slot.strip_prefix("ai-")?.strip_suffix("-key")?;
    config::is_key_slot(slot).then(|| digest(id.as_bytes()))
}

#[cfg(test)]
#[test]
fn review_42_06_completion_keys_are_opaque_and_tables_are_bounded_before_upload() {
    fn source() -> Value {
        json!({"phrases": {"The notes are ready.": 3}, "replies": {"The notes are ready.": 4}})
    }
    let blocks = compose_blocks(&source());
    let records: Items = blocks.iter().flat_map(|(_, shape, value)| split(shape, value))
        .map(|(key, value)| (key, Record { stamp: Stamp(1, "test".into()), value: Some(value) })).collect();
    assert_eq!(records.len(), 2);
    assert!(records.keys().all(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())));
    let name = blocks.last().unwrap().0;
    let key = format!("compose/{name}/test");
    let mut block = BTreeMap::new();
    let mut all = Items::new();
    for index in 0..650 {
        let word = format!("The {} notes are ready.", "x".repeat(1 + index / 26));
        let phrase = format!("{} {word}", char::from(b'a' + (index % 26) as u8));
        let value = json!({"phrases": {(phrase): 3}});
        let entries = compose_blocks(&value);
        let (_, shape, value) = entries.last().unwrap();
        for (id, value) in split(shape, value) {
            all.insert(id, Record { stamp: Stamp(1, "test".into()), value: Some(value) });
        }
        block.insert(key.clone(), Block { source: Source::File(PathBuf::from("compose-style.json")), shape: shape.clone(), value: value.clone() });
    }
    let mut items = Blocks::from([(key.clone(), all)]);
    let snapshot = Snapshot { blocks: block, values: Default::default() };
    snapshot.compact(&mut items);
    assert_eq!(items[&key].len(), 512);
}

#[cfg(test)]
#[test]
fn review_42_07_legacy_compose_uploads_cannot_remove_completion_records() {
    let style = json!({"greet": {"Hi": 4}, "phrases": {"The notes are ready.": 3}});
    let blocks = compose_blocks(&style);
    let legacy = blocks.iter().find(|(name, _, _)| *name == "compose-style.json").unwrap();
    assert!(legacy.2.get("phrases").is_none());
    let separate = blocks.iter().find(|(name, _, _)| *name != "compose-style.json").unwrap();
    assert_eq!(separate.2["phrases"]["The notes are ready."], 3);
}

fn hashes(shape: &Shape, value: &Value) -> BTreeMap<String, String> {
    let items = split(shape, value);
    if *shape == Shape::Search {
        return super::search_hashes(&items, &search_order(value));
    }
    items
        .into_iter()
        .map(|(key, value)| (key, value_digest(&value)))
        .collect()
}

fn resolved(name: &str, block: &Block, items: &Blocks<Record>) -> Value {
    let Some(records) = items.get(name).filter(|items| !items.is_empty()) else {
        return block.value.clone();
    };
    let mut candidate = assemble(&block.shape, records, &block.value);
    // chat conversations the document left out (see `cap_chat`) stay on this device
    if matches!(&block.source, Source::File(path) if is_chat(path)) {
        if let Some(list) = candidate.as_array_mut() {
            let kept: Vec<Value> = block.value.as_array().into_iter().flatten()
                .filter(|item| !records.contains_key(&item_id(&block.shape, item)))
                .cloned()
                .collect();
            list.extend(kept);
        }
    }
    if matches!(block.source, Source::Mcp(_)) {
        return mcp_list(&json!({"mcpServers": candidate}));
    }
    if let Source::Pref(key) = &block.source {
        if !candidate.is_null() && crate::settings_sync::is_synced(key) {
            let checked =
                crate::settings_sync::validate(&Map::from_iter([(key.clone(), candidate.clone())]));
            if !checked.contains_key(key) {
                return block.value.clone();
            }
        }
    }
    candidate
}

#[test]
fn sync_allowlist_accepts_owner_preferences_and_excludes_machine_state_and_credentials() {
    for key in [
        "theme",
        "trustedSenders",
        "filesSettings",
    ] {
        assert!(pref_allowed(key), "{key}");
    }
    for key in [
        "password",
        "logins",
        "admin.key",
        "desktop.startAtLogin",
        "desktop.startMinimized",
        // device state, as in Inbox sync, and every Desktop app setting
        "doNotDisturb",
        "calendarViewMode",
        "protocolOpenMode",
        "desktop.closeToTray",
        "desktop.autoUpdate",
        "desktop.notificationsEnabled",
        "desktop.notificationPreview",
        "windowBounds",
        "windowState",
        "assistantWidth",
        "replyDockShare",
        "ai.claudePath",
        "ai.openaiKey",
        "deviceSync.account",
        "settingsSyncDisabled",
    ] {
        assert!(!pref_allowed(key), "{key}");
    }
    // settings that did nothing: a local file may still hold them, they are never published
    for key in crate::settings::REMOVED_KEYS {
        assert!(!pref_allowed(key), "{key}");
    }
    // Audit every preference the Inbox transport denied. Account-scoped preferences are
    // projected separately, so they never pass through the global preference allowlist.
    for key in
        crate::settings_sync::preference_names().filter(|key| !crate::settings_sync::is_synced(key))
    {
        assert_eq!(
            pref_allowed(key) || SCOPED.contains(&key),
            !matches!(key, "settingsSyncDisabled" | "replyDockShare" | "doNotDisturb" | "calendarViewMode" | "protocolOpenMode"),
            "{key}"
        );
    }
}

#[test]
fn first_search_import_keeps_local_order_and_only_seeds_missing_remote_items() {
    use super::{merge_items, Checkpoint, Stamp};
    let block = "search/search-history.json/account";
    let shape = Shape::Search;
    let source = json!(["train", "hotel", "invoice"]);
    let mut checkpoint = Checkpoint::default();
    let mut remote = Items::new();
    let edits = checkpoint.search_edits(
        block,
        &split(&shape, &source),
        &search_order(&source),
        &Stamp(100, "first".into()),
    );
    merge_items(&mut remote, &edits);
    assert_eq!(assemble(&shape, &remote, &Value::Null), source);

    let second = json!(["invoice", "train", "hotel", "meeting"]);
    let edits = Checkpoint::default().search_edits(
        block,
        &split(&shape, &second),
        &search_order(&second),
        &Stamp(200, "second".into()),
    );
    merge_items(&mut remote, &edits);
    assert_eq!(
        assemble(&shape, &remote, &second),
        json!(["train", "hotel", "invoice", "meeting"])
    );
}

#[test]
fn reused_search_gets_a_new_stamp_and_stays_first_after_a_pull() {
    use super::{merge_items, Checkpoint, Stamp};
    let block = "search/search-history.json/account";
    let shape = Shape::Search;
    let initial = json!(["hotel", "invoice", "train"]);
    let mut checkpoint = Checkpoint::default();
    let mut remote = checkpoint.search_edits(
        block,
        &split(&shape, &initial),
        &search_order(&initial),
        &Stamp(100, "device".into()),
    );
    checkpoint
        .applied
        .insert(block.into(), hashes(&shape, &initial));

    let repeated = json!(crate::search_history::with_added(
        &["hotel".into(), "invoice".into(), "train".into()],
        "train"
    ));
    let moved = split(&shape, &repeated);
    let order = search_order(&repeated);
    let edits = checkpoint.search_edits(block, &moved, &order, &Stamp(200, "device".into()));
    assert_eq!(edits.len(), 1);
    assert!(edits[&order[0]].stamp > remote[&order[0]].stamp);
    assert_eq!(
        checkpoint.search_edits(block, &moved, &order, &Stamp(300, "device".into())),
        edits
    );
    merge_items(&mut remote, &edits);
    let next = assemble(&shape, &remote, &initial);
    assert_eq!(next, repeated);
    checkpoint
        .landing
        .insert(block.into(), hashes(&shape, &next));
    assert!(checkpoint
        .search_edits(block, &moved, &order, &Stamp(400, "device".into()))
        .is_empty());
}

#[test]
fn searches_converge_at_the_limit_and_evicted_revisions_stay_deleted() {
    use super::{merge_items, Stamp};
    let entries = |start, end, device: &str| -> Items {
        (start..end)
            .map(|time| {
                let value = json!(format!("query {time}"));
                (
                    item_id(&Shape::Search, &value),
                    Record {
                        stamp: Stamp(time, device.into()),
                        value: Some(value),
                    },
                )
            })
            .collect()
    };
    let mut left = entries(1, 11, "left");
    let mut right = entries(11, 21, "right");
    let old = left.clone();
    let (left_before, right_before) = (left.clone(), right.clone());
    merge_items(&mut left, &right_before);
    merge_items(&mut right, &left_before);
    compact_searches(&mut left);
    compact_searches(&mut right);
    assert_eq!(left, right);
    assert_eq!(
        left.values()
            .filter(|record| record.value.is_none())
            .count(),
        10
    );
    let left_history = assemble(&Shape::Search, &left, &json!(["query 1"]));
    let right_history = assemble(&Shape::Search, &right, &json!(["query 19", "query 20"]));
    assert_eq!(left_history, right_history);
    assert_eq!(
        left_history,
        json!((11..=20)
            .rev()
            .map(|i| format!("query {i}"))
            .collect::<Vec<_>>())
    );
    // Revisiting an old replica cannot resurrect a dropped revision in either merge direction.
    merge_items(&mut left, &old);
    let mut older = old;
    merge_items(&mut older, &left);
    assert_eq!(left, right);
    assert_eq!(older, left);
    let mut repeated = entries(1, 2, "left");
    repeated.values_mut().next().unwrap().stamp.0 = 21;
    merge_items(&mut left, &repeated);
    compact_searches(&mut left);
    assert_eq!(
        assemble(&Shape::Search, &left, &right_history)[0],
        "query 1"
    );
}

#[test]
fn an_older_cloud_document_cannot_restore_reply_pane_geometry() {
    let snapshot = Snapshot {
        blocks: BTreeMap::new(),
        values: Blocks::new(),
    };
    let mut wire = Blocks::from([(
        "preferences/replyDockShare".into(),
        Items::from([(
            String::new(),
            Record {
                stamp: super::Stamp(1, "older".into()),
                value: Some(json!(0.4)),
            },
        )]),
    )]);
    snapshot.compact(&mut wire);
    assert!(wire.is_empty());
}

#[test]
fn mcp_keeps_private_urls_and_only_keeps_headers_at_the_same_origin() {
    let headers = json!({"Authorization": "fixture key"});
    for private in [
        "https://name:pass@mcp.example.test/api",
        "https://mcp.example.test/api?token=secret",
        "https://mcp.example.test/api#token",
    ] {
        let local = json!({"mcpServers":{"example":{"url":private,"headers":headers}}});
        let incoming = json!({"example":{"url":"https://other.example.test/api","enabled":true,"headers":{"Authorization":"remote secret"}}});
        let merged = merge_mcp(&local, &incoming);
        assert_eq!(
            merged["mcpServers"]["example"],
            json!({"url":private,"headers":headers,"enabled":true})
        );
        assert!(!mcp_list(&merged)["example"]
            .as_object()
            .unwrap()
            .contains_key("url"));
    }
    let local = json!({"mcpServers":{"example":{"url":"https://mcp.example.test/api","headers":headers,"env":{"LOCAL":"setting"}}}});
    for url in [
        "https://other.example.test/api",
        "http://mcp.example.test/api",
        "https://mcp.example.test:8443/api",
    ] {
        let merged = merge_mcp(&local, &json!({"example":{"url":url}}));
        assert_eq!(
            merged["mcpServers"]["example"],
            json!({"url":url,"env":{"LOCAL":"setting"}})
        );
    }
    let merged = merge_mcp(
        &local,
        &json!({"example":{"url":"https://mcp.example.test:443/new"}}),
    );
    assert_eq!(merged["mcpServers"]["example"]["headers"], headers);
    let removed = merge_mcp(&local, &json!({"example":{"enabled":false}}));
    assert!(removed["mcpServers"]["example"].get("headers").is_none());
}

#[test]
fn mail_preferences_survive_different_local_login_ids() {
    let login = |id| {
        LoginId::from_entry(
            &json!({"loginId": id, "user": "alice@example.test", "server": "https://mail.example.test", "accountIds": ["b"], "kind": "password"}),
        )
    };
    let a = login("11111111-1111-4111-8111-111111111111");
    let b = login("22222222-2222-4222-8222-222222222222");
    assert_eq!(stream(&a), stream(&b));
    let scope_a = local_scope(&a.key, "b");
    let scope_b = local_scope(&b.key, "b");
    let prefs = Map::from_iter([
        (
            "folderIcons".into(),
            folders::with_appearance_map(None, &scope_a, json!({"in": "Star"})),
        ),
        (
            "pinnedFolders".into(),
            json!([folders::pin_key(&scope_a, "in")]),
        ),
        (
            "notificationMutes".into(),
            json!({"accounts": [scope_a], "mailboxes": {}}),
        ),
    ]);
    let mut remote = Map::new();
    for key in ["folderIcons", "pinnedFolders", "notificationMutes"] {
        let portable = scoped_read(&prefs, key, &a);
        assert!(!portable.to_string().contains(&a.key));
        scoped_write(&mut remote, key, &b, portable.clone());
        assert_eq!(scoped_read(&remote, key, &b), portable);
    }
    assert!(folders::Mutes::decode(remote.get("notificationMutes")).account_muted(&scope_b));
    assert_eq!(
        folders::appearance_map(remote.get("folderIcons"), &scope_b),
        Some(&json!({"in": "Star"}))
    );
}

#[test]
fn reply_only_addresses_travel_per_account_across_local_login_ids() {
    let login = |id| {
        LoginId::from_entry(
            &json!({"loginId": id, "user": "alice@example.test", "server": "https://mail.example.test", "accountIds": ["b"], "kind": "password"}),
        )
    };
    let a = login("11111111-1111-4111-8111-111111111111");
    let b = login("22222222-2222-4222-8222-222222222222");
    let key = crate::identities::KEY_REPLY_ONLY;
    assert!(SCOPED.contains(&key));
    let (scope_a, scope_b) = (local_scope(&a.key, "b"), local_scope(&b.key, "b"));
    let prefs = Map::from_iter([(key.to_string(), json!({ (scope_a.clone()): ["team"], "account:other
x": ["y"] }))]);
    let portable = scoped_read(&prefs, key, &a);
    assert_eq!(portable, json!({"b": ["team"]}), "no local login id, no other login");
    let mut remote = Map::from_iter([(key.to_string(), json!({"account:other
x": ["keep"]}))]);
    scoped_write(&mut remote, key, &b, portable);
    assert_eq!(crate::identities::reply_only_ids(remote.get(key), &scope_b), ["team"]);
    assert_eq!(remote[key]["account:other
x"], json!(["keep"]), "another login's entry stays");
}

#[test]
fn mcp_registry_projection_leaves_credentials_and_local_process_arguments_out() {
    let config = json!({"mcpServers": {
        "local": {"type": "stdio", "command": "C:/Programs/local.exe", "args": ["token"], "env": {"PASSWORD": "token"}},
        "remote": {"type": "http", "url": "https://mcp.example.test/api", "headers": {"Authorization": "token"}},
        "private": {"url": "https://name:password@mcp.example.test/api?secret=1"}
    }});
    assert_eq!(
        mcp_list(&config),
        json!({"local":{"type":"stdio"},"remote":{"type":"http","url":"https://mcp.example.test/api"},"private":{}})
    );
}

#[cfg(test)]
mod connection_merge_tests {
    use super::*;
    use crate::device_sync::{merge_items, Checkpoint, Stamp};

    fn conn(id: &str, name: &str) -> Value {
        json!({"id": id, "type": "openai", "name": name, "baseUrl": "https://ai.example.test/v1"})
    }

    fn names(list: &Value) -> Vec<(String, String)> {
        let mut names: Vec<_> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["id"].as_str().unwrap().into(), c["name"].as_str().unwrap().into()))
            .collect();
        names.sort();
        names
    }

    fn list(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(id, name)| ((*id).into(), (*name).into())).collect()
    }

    /// The whole list older builds read is the merged items, connection for connection.
    fn array_matches_items(doc: &Blocks<Record>) {
        let array = doc[CONNECTIONS][""].value.clone().unwrap();
        assert_eq!(split(&Shape::Set, &array), live_connections(&doc[CONNECTION_ITEMS]));
        let newest = doc[CONNECTION_ITEMS].values().map(|r| &r.stamp).max().unwrap();
        assert!(doc[CONNECTIONS][""].stamp >= *newest, "never older than an item");
    }

    /// A device of this build: the steps of `worker::sync` for the connections, then the apply.
    struct Device {
        name: &'static str,
        checkpoint: Checkpoint,
        list: Value,
    }

    impl Device {
        fn new(name: &'static str, list: Value) -> Device {
            Device { name, checkpoint: Checkpoint::default(), list }
        }

        fn sync(&mut self, doc: &mut Blocks<Record>, time: i64) {
            let stamp = Stamp(time, self.name.into());
            let edits = self.checkpoint.edits(
                CONNECTION_ITEMS,
                &split(&Shape::Set, &self.list),
                &stamp,
                &value_digest,
            );
            reconcile_connections(doc);
            merge_items(doc.entry(CONNECTION_ITEMS.into()).or_default(), &edits);
            publish_connections(doc);
            array_matches_items(doc);
            let next = assemble(&Shape::Set, &doc[CONNECTION_ITEMS], &self.list);
            let (list, applied) = config::connections_by_id(&self.list, &self.list, &next);
            self.list = list;
            self.checkpoint
                .applied
                .insert(CONNECTION_ITEMS.into(), hashes(&Shape::Set, &applied));
            self.checkpoint.pending.remove(CONNECTION_ITEMS);
        }

        fn rename(&mut self, id: &str, name: &str) {
            for c in self.list.as_array_mut().unwrap() {
                if c["id"] == id {
                    c["name"] = json!(name);
                }
            }
        }

        fn remove(&mut self, id: &str) {
            self.list.as_array_mut().unwrap().retain(|c| c["id"] != id);
        }
    }

    /// A build before `connectionItems`: the list is one record (`Shape::Value`).
    struct OlderBuild {
        checkpoint: Checkpoint,
        list: Value,
    }

    impl OlderBuild {
        fn sync(&mut self, doc: &mut Blocks<Record>, time: i64) {
            let edits = self.checkpoint.edits(
                CONNECTIONS,
                &split(&Shape::Value, &self.list),
                &Stamp(time, "older".into()),
                &value_digest,
            );
            merge_items(doc.entry(CONNECTIONS.into()).or_default(), &edits);
            self.list = assemble(&Shape::Value, &doc[CONNECTIONS], &self.list);
            self.checkpoint
                .applied
                .insert(CONNECTIONS.into(), hashes(&Shape::Value, &self.list));
            self.checkpoint.pending.remove(CONNECTIONS);
        }
    }

    /// Two devices that synced `[ca, cb]` at times 10 and 11.
    fn pair(doc: &mut Blocks<Record>) -> (Device, Device) {
        let mut a = Device::new("a", json!([conn("ca", "A"), conn("cb", "B")]));
        let mut b = Device::new("b", json!([]));
        a.sync(doc, 10);
        b.sync(doc, 11);
        assert_eq!(names(&b.list), list(&[("ca", "A"), ("cb", "B")]));
        (a, b)
    }

    #[test]
    fn edits_of_different_connections_on_two_devices_both_survive() {
        let mut doc = Blocks::new();
        let (mut a, mut b) = pair(&mut doc);
        a.rename("ca", "A on a");
        b.rename("cb", "B on b");
        a.sync(&mut doc, 20);
        b.sync(&mut doc, 21);
        a.sync(&mut doc, 22);
        let both = list(&[("ca", "A on a"), ("cb", "B on b")]);
        assert_eq!(names(&a.list), both);
        assert_eq!(names(&b.list), both);
        assert_eq!(names(doc[CONNECTIONS][""].value.as_ref().unwrap()), both);
    }

    #[test]
    fn the_same_connection_edited_on_both_keeps_the_newer_edit() {
        for a_first in [true, false] {
            let mut doc = Blocks::new();
            let (mut a, mut b) = pair(&mut doc);
            a.rename("ca", "older");
            b.rename("ca", "newer");
            // the edit's stamp is its sync's, taken before the document is read
            if a_first {
                a.sync(&mut doc, 20);
                b.sync(&mut doc, 30);
            } else {
                b.sync(&mut doc, 30);
                a.sync(&mut doc, 20);
            }
            a.sync(&mut doc, 40);
            assert_eq!(names(&a.list), list(&[("ca", "newer"), ("cb", "B")]), "{a_first}");
            assert_eq!(names(&b.list), list(&[("ca", "newer"), ("cb", "B")]));
        }
    }

    /// A removal and an edit of the same connection: the later one wins, by the rule of every
    /// synced list (the removal is a tombstone record with its stamp). An edit made after the
    /// removal keeps the connection; a removal made after the edit removes it.
    #[test]
    fn a_removal_and_an_edit_of_one_connection_keep_the_later_one() {
        for removal_later in [true, false] {
            let mut doc = Blocks::new();
            let (mut a, mut b) = pair(&mut doc);
            a.remove("ca");
            b.rename("ca", "edited");
            let (removed_at, edited_at) = if removal_later { (30, 20) } else { (20, 30) };
            a.sync(&mut doc, removed_at);
            b.sync(&mut doc, edited_at);
            a.sync(&mut doc, 40);
            b.sync(&mut doc, 41);
            let expected = if removal_later {
                list(&[("cb", "B")])
            } else {
                list(&[("ca", "edited"), ("cb", "B")])
            };
            assert_eq!(names(&a.list), expected, "{removal_later}");
            assert_eq!(names(&b.list), expected, "{removal_later}");
            let removed = live_connections(&doc[CONNECTION_ITEMS]).len() == 1;
            assert_eq!(removed, removal_later);
        }
    }

    #[test]
    fn a_removal_reaches_every_device_and_does_not_come_back() {
        let mut doc = Blocks::new();
        let (mut a, mut b) = pair(&mut doc);
        let mut c = Device::new("c", json!([]));
        c.sync(&mut doc, 12);
        let old_items = doc[CONNECTION_ITEMS].clone();
        a.remove("cb");
        a.sync(&mut doc, 20);
        // b and c still hold cb, unchanged: it is removed there, not sent back
        c.sync(&mut doc, 30);
        b.sync(&mut doc, 31);
        a.sync(&mut doc, 32);
        c.sync(&mut doc, 33);
        for device in [&a, &b, &c] {
            assert_eq!(names(&device.list), list(&[("ca", "A")]), "{}", device.name);
        }
        let tombstone = &doc[CONNECTION_ITEMS][&item_id(&Shape::Set, &conn("cb", ""))];
        assert_eq!(tombstone.value, None, "the removal stays as a tombstone");
        // an old replica of the items cannot restore it
        let mut items = doc[CONNECTION_ITEMS].clone();
        merge_items(&mut items, &old_items);
        assert_eq!(items, doc[CONNECTION_ITEMS]);
        assert_eq!(names(doc[CONNECTIONS][""].value.as_ref().unwrap()), list(&[("ca", "A")]));
    }

    #[test]
    fn an_older_builds_whole_list_write_is_merged_by_connection() {
        let mut doc = Blocks::new();
        let (mut a, _) = pair(&mut doc);
        let mut older = OlderBuild { checkpoint: Checkpoint::default(), list: json!([]) };
        older.sync(&mut doc, 12);
        assert_eq!(names(&older.list), list(&[("ca", "A"), ("cb", "B")]), "it reads the list");
        // a edits cb, offline; the older build then renames ca, adds cc and removes nothing
        a.rename("cb", "B on a");
        let mut edited = older.list.clone();
        for c in edited.as_array_mut().unwrap() {
            if c["id"] == "ca" {
                c["name"] = json!("A on older");
            }
        }
        edited.as_array_mut().unwrap().push(conn("cc", "C"));
        older.list = edited;
        older.sync(&mut doc, 30);
        // a's edit is older than the older build's write, and still not reverted by it
        a.sync(&mut doc, 20);
        let all = list(&[("ca", "A on older"), ("cb", "B on a"), ("cc", "C")]);
        assert_eq!(names(&a.list), all);
        older.sync(&mut doc, 40);
        assert_eq!(names(&older.list), all, "the older build gets every connection");
        // the older build removes cc: the removal becomes a tombstone
        older.list.as_array_mut().unwrap().retain(|c| c["id"] != "cc");
        older.sync(&mut doc, 50);
        a.sync(&mut doc, 51);
        assert_eq!(names(&a.list), list(&[("ca", "A on older"), ("cb", "B on a")]));
        let cc = &doc[CONNECTION_ITEMS][&item_id(&Shape::Set, &conn("cc", ""))];
        assert_eq!((cc.value.as_ref(), cc.stamp.0), (None, 50));
        assert!(!removes_key(cc), "a removal from a whole list keeps the key");
    }

    #[test]
    fn a_whole_record_that_is_no_list_changes_no_connection() {
        for odd in [None, Some(json!({})), Some(json!("connections"))] {
            let mut doc = Blocks::new();
            let (mut a, mut b) = pair(&mut doc);
            doc.get_mut(CONNECTIONS).unwrap().insert(
                String::new(),
                Record { stamp: Stamp(30, "older".into()), value: odd.clone() },
            );
            a.sync(&mut doc, 40);
            b.sync(&mut doc, 41);
            for device in [&a, &b] {
                assert_eq!(names(&device.list), list(&[("ca", "A"), ("cb", "B")]), "{odd:?}");
            }
        }
    }

    #[test]
    fn a_stale_whole_list_cannot_restore_a_removed_connection() {
        let mut doc = Blocks::new();
        let (mut a, mut b) = pair(&mut doc);
        let mut older = OlderBuild { checkpoint: Checkpoint::default(), list: json!([]) };
        older.sync(&mut doc, 12);
        let stale = older.list.clone();
        a.remove("cb");
        a.sync(&mut doc, 20);
        let cb = item_id(&Shape::Set, &conn("cb", ""));
        assert!(removes_key(&doc[CONNECTION_ITEMS][&cb]), "a removal here removes the key");
        // the older build renames ca on its stale copy, which still names cb
        older.list = stale;
        for c in older.list.as_array_mut().unwrap() {
            if c["id"] == "ca" {
                c["name"] = json!("A on older");
            }
        }
        older.sync(&mut doc, 30);
        b.sync(&mut doc, 31);
        assert_eq!(names(&b.list), list(&[("ca", "A on older")]));
        assert_eq!(doc[CONNECTION_ITEMS][&cb].value, None);
    }

    #[test]
    fn first_contact_seeds_the_items_from_the_list() {
        let mut doc = Blocks::new();
        let mut older = OlderBuild {
            checkpoint: Checkpoint::default(),
            list: json!([conn("ca", "A"), conn("cb", "B")]),
        };
        // an older build that synced an empty list before
        older.checkpoint.applied.insert(CONNECTIONS.into(), BTreeMap::new());
        older.sync(&mut doc, 5);
        assert!(!doc.contains_key(CONNECTION_ITEMS));
        let mut fresh = Device::new("fresh", json!([conn("ca", "A here"), conn("cz", "Z")]));
        fresh.sync(&mut doc, 6);
        // the established list wins on first contact; a connection only here is added
        let seeded = &doc[CONNECTION_ITEMS];
        assert_eq!(seeded[&item_id(&Shape::Set, &conn("cb", ""))].stamp, Stamp(5, "older".into()));
        let all = list(&[("ca", "A"), ("cb", "B"), ("cz", "Z")]);
        assert_eq!(names(&fresh.list), all);
        older.sync(&mut doc, 7);
        assert_eq!(names(&older.list), all);
    }

    #[test]
    fn an_upgraded_profile_keeps_its_whole_list_baseline_per_connection() {
        let value = json!([conn("ca", "A"), conn("cb", "B")]);
        let snapshot = Snapshot {
            blocks: BTreeMap::from([(
                CONNECTION_ITEMS.into(),
                Block {
                    source: Source::Assistant("connections".into()),
                    shape: Shape::Set,
                    value: value.clone(),
                },
            )]),
            values: Blocks::new(),
        };
        let mut unchanged = Blocks::from([(CONNECTIONS.into(), hashes(&Shape::Value, &value))]);
        snapshot.carry_connection_baseline(&mut unchanged, &Blocks::new(), None);
        assert_eq!(unchanged[CONNECTION_ITEMS], hashes(&Shape::Set, &value));
        // edited here since the last sync, which applied the document's list: exact base
        let last = json!([conn("ca", "A"), conn("cb", "B"), conn("cc", "C")]);
        let mut edited = Blocks::from([(CONNECTIONS.into(), hashes(&Shape::Value, &last))]);
        let document = Blocks::from([(
            CONNECTIONS.into(),
            Items::from([(String::new(), Record { stamp: Stamp(5, "x".into()), value: Some(last.clone()) })]),
        )]);
        snapshot.carry_connection_baseline(&mut edited, &document, None);
        assert_eq!(edited[CONNECTION_ITEMS], hashes(&Shape::Set, &last));
        // the document changed too: every connection here counts as edited
        let mut edited = Blocks::from([(CONNECTIONS.into(), hashes(&Shape::Value, &json!([])))]);
        snapshot.carry_connection_baseline(&mut edited, &document, Some(10));
        assert!(edited[CONNECTION_ITEMS].is_empty(), "no records: edited in full");
        // never synced: first contact, no baseline
        let mut fresh = Blocks::new();
        snapshot.carry_connection_baseline(&mut fresh, &document, None);
        assert!(fresh.is_empty());
    }

    #[test]
    fn a_removal_that_loses_to_an_edit_marks_the_connection_revived() {
        let id = item_id(&Shape::Set, &conn("ca", ""));
        let record = |time, value: Option<Value>| Record { stamp: Stamp(time, "x".into()), value };
        let tombstone = Items::from([(id.clone(), record(20, None))]);
        let live = Items::from([(id.clone(), record(30, Some(conn("ca", "edited"))))]);
        let merged = Blocks::from([(CONNECTION_ITEMS.into(), live.clone())]);
        // the document held the removal, this device's edit won
        assert!(revived_connections(Some(&tombstone), Some(&live), &merged).contains(&id));
        // this device's removal lost to the document's edit
        assert!(revived_connections(Some(&live), Some(&tombstone), &merged).contains(&id));
        // no removal involved
        assert!(revived_connections(Some(&live), None, &merged).is_empty());
        let removed = Blocks::from([(CONNECTION_ITEMS.into(), tombstone.clone())]);
        assert!(revived_connections(Some(&live), Some(&tombstone), &removed).is_empty());
        assert_eq!(key_connection("ai-ca-key"), Some(id));
        assert_eq!(key_connection("device-sync-passphrase/x"), None);
    }
}

#[test]
fn chat_upload_keeps_the_newest_and_local_history_stays_whole() {
    let big = "x".repeat(CHAT_SYNC_BYTES / 3);
    let chat = |i: i64| json!({"id": format!("c{i}"), "updated": i, "messages": [big]});
    let name = "history/chat.json/s";
    let record = |i: i64| Record { stamp: Stamp(i, "d".into()), value: Some(chat(i)) };
    let mut items = Blocks::from([(
        name.to_string(),
        (0..5).map(|i| (item_id(&Shape::Set, &chat(i)), record(i))).collect::<Items>(),
    )]);
    let dropped = cap_chat(&mut items);
    assert!(dropped >= 3, "{dropped}");
    assert!(items[name].contains_key(&item_id(&Shape::Set, &chat(4))));
    assert!(!items[name].contains_key(&item_id(&Shape::Set, &chat(0))));
    assert!(items[name].values().all(|r| r.value.is_some()), "no tombstones");
    // this device's older conversations, absent from the document, are kept on apply
    let block = Block {
        source: Source::File(PathBuf::from("login/chat.json")),
        shape: Shape::Set,
        value: Value::Array((0..5).map(chat).collect()),
    };
    let next = resolved(name, &block, &items);
    let mut ids: Vec<_> = next.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 5);
    // a real removal (a tombstone) still removes
    items.get_mut(name).unwrap().insert(item_id(&Shape::Set, &chat(0)), Record { stamp: Stamp(9, "d".into()), value: None });
    let next = resolved(name, &block, &items);
    assert!(next.as_array().unwrap().iter().all(|c| c["id"] != "c0"));
}

#[cfg(test)]
mod saved_search_tests {
    use super::*;

    fn saved(id: &str, name: &str) -> Value {
        json!({"id": id, "name": name, "query": "from:ann"})
    }

    #[test]
    fn saved_searches_replicate_per_id_with_rename_and_delete() {
        let local = json!([saved("a", "Invoices"), saved("b", "Bills")]);
        let mut items: Items = split(&Shape::Set, &local)
            .into_iter()
            .map(|(k, v)| (k, Record { stamp: Stamp(1, "x".into()), value: Some(v) }))
            .collect();
        // the record id comes from the saved search id, so a rename keeps its record
        let id_a = item_id(&Shape::Set, &saved("a", ""));
        items.get_mut(&id_a).unwrap().value = Some(saved("a", "Renamed"));
        let id_b = item_id(&Shape::Set, &saved("b", ""));
        items.get_mut(&id_b).unwrap().value = None;
        let out = assemble(&Shape::Set, &items, &local);
        assert_eq!(out, json!([saved("a", "Renamed")]));
    }
}

#[test]
fn all_mail_travels_with_the_other_multiple_accounts_settings() {
    for key in ["enableUnifiedMailbox", "unifiedCrossAccount", crate::shared_mail::ALL_VIEW] {
        assert_eq!(preference_section(key), Some("preferences"), "{key}");
    }
    assert!(SCOPED.contains(&crate::shared_mail::ALL_FOLDERS), "its folders stay per login");
}

#[test]
fn each_device_only_switch_covers_the_pages_its_label_names() {
    // the six Calendar-page settings that kept syncing under Preferences
    for key in ["defaultEventLength", "showWeekNumbers", "showTimeInMonthView", "showBirthdayCalendar",
        "enableCalendarTasks", "showTasksOnCalendar", "calendarLimitHours", "calendarWorkingDays"] {
        assert_eq!(preference_section(key), Some("calendar"), "{key}");
    }
    // Message list, Reading, Composing and Folders & tags go with Mail
    for key in ["disableThreading", "hoverActions", "hoverActionsMode", "markAsReadDelay", "filenameLowercase",
        "plainTextMode", "defaultReplyMode", "spellCheck", "nestedTags", "hideUnsubscribedFolders", "trustedSenders"] {
        assert_eq!(preference_section(key), Some("mail"), "{key}");
    }
    for key in ["theme", "fontSize", "plainTextFont", "emailNotificationsEnabled", "dateFormat", "enableUnifiedMailbox",
        crate::shared_mail::ALL_VIEW] {
        assert_eq!(preference_section(key), Some("preferences"), "{key}");
    }
    // All mail's folders stay with Mail, as before, so a device with Mail on keeps them here
    assert_eq!(preference_section(crate::shared_mail::ALL_FOLDERS), Some("mail"));
    // records keep the names earlier builds read
    for (key, record) in [("showWeekNumbers", "preferences"), ("markAsReadDelay", "preferences"),
        (crate::shared_mail::ALL_FOLDERS, "mail"), ("calendarLimitHours", "calendar")] {
        assert_eq!(pref_section(key), record, "{key}");
    }
    let with = |section: &str| {
        let prefs = Settings::with_prefs(Map::from_iter([(format!("deviceSync.only.{section}"), json!(true))]));
        let mut blocks = BTreeMap::new();
        for key in ["showWeekNumbers", "markAsReadDelay", "theme"] {
            add_pref(&mut blocks, &prefs, key, key, Source::Pref(key.into()), Shape::Value, json!(1));
        }
        blocks.into_keys().collect::<Vec<_>>()
    };
    assert_eq!(with("calendar"), ["preferences/markAsReadDelay", "preferences/theme"]);
    assert_eq!(with("mail"), ["preferences/showWeekNumbers", "preferences/theme"]);
    assert_eq!(with("preferences"), ["preferences/markAsReadDelay", "preferences/showWeekNumbers"]);
    assert_eq!(block_switch("preferences/showWeekNumbers", &Source::Pref("showWeekNumbers".into())), "calendar");
    assert_eq!(block_switch("history/memory/x", &Source::Memory("x".into())), "history");
}

#[test]
fn an_earlier_preferences_switch_keeps_its_pages_on_this_device_after_the_upgrade() {
    let prefs = |pairs: &[(&str, bool)]| Map::from_iter(pairs.iter().map(|(k, v)| (k.to_string(), json!(v))));
    let mut earlier = prefs(&[(ONLY_PREFERENCES, true)]);
    assert!(upgrade_switches(&mut earlier));
    assert_eq!(earlier, prefs(&[(ONLY_PREFERENCES, true), ("deviceSync.only.mail", true),
        ("deviceSync.only.calendar", true), (SWITCHES_BY_PAGE, true)]));
    let upgraded = Settings::with_prefs(earlier.clone());
    for key in ["markAsReadDelay", "deleteAction", "retentionTrashDays", "permanentlyDeleteJunk", "sendDelaySeconds", "showWeekNumbers"] {
        assert!(blocked(&upgraded, preference_section(key).unwrap()), "{key} stays on this device");
    }
    assert!(!upgrade_switches(&mut earlier), "once");
    // a Preferences switch saved by this build is marked, so the next start leaves Mail and Calendar alone
    let mut later = prefs(&[(ONLY_PREFERENCES, true)]);
    mark_switches(&mut later);
    assert!(!upgrade_switches(&mut later));
    assert_eq!(later, prefs(&[(ONLY_PREFERENCES, true), (SWITCHES_BY_PAGE, true)]));
    // without the Preferences switch nothing changes, and nothing is marked
    let mut other = prefs(&[("deviceSync.only.mail", true), (ONLY_PREFERENCES, false)]);
    mark_switches(&mut other);
    assert!(!upgrade_switches(&mut other));
    assert_eq!(other, prefs(&[("deviceSync.only.mail", true), (ONLY_PREFERENCES, false)]));
    // a device with Mail on keeps All mail's folders here, as before
    assert!(blocked(&Settings::with_prefs(other), preference_section(crate::shared_mail::ALL_FOLDERS).unwrap()));
    // the marker never syncs, by either engine
    assert!(!pref_allowed(SWITCHES_BY_PAGE) && preference_section(SWITCHES_BY_PAGE).is_none());
    assert!(!crate::settings_sync::is_preference(SWITCHES_BY_PAGE));
}

#[cfg(test)]
mod legacy_identity_keys {
    use super::*;
    use crate::identities::{account_key, KEY_PREFERRED, KEY_REPLY_ONLY};
    use crate::settings_sync::LocalPending;
    use crate::shared_mail::ALL_FOLDERS;

    fn client() -> crate::jmap::Client {
        let base = "https://mail.example.test";
        let mut client = crate::jmap::Client::fake(base, "b", &[], |_| Ok(Vec::new()));
        client.bind_login(client.login_descriptor(base, "").new(), false);
        client
    }

    #[test]
    fn the_inbox_copy_keeps_reply_only_addresses_as_it_keeps_the_default_sender() {
        let client = client();
        let id = stream(client.sync_login().unwrap());
        let block = |key: &str| {
            assert_eq!(pref_section(key), "mail");
            (
                format!("mail/{key}/{id}"),
                Block { source: Source::Pref(key.into()), shape: pref_shape(key), value: json!({}) },
            )
        };
        let snapshot = Snapshot {
            blocks: BTreeMap::from([block(KEY_PREFERRED), block(KEY_REPLY_ONLY), block(ALL_FOLDERS)]),
            values: Default::default(),
        };
        // Inbox sync keeps these maps under Bulwark's account id (`user@host`).
        let legacy = account_key(&client.username, &client.base);
        let settings = Map::from_iter([
            (KEY_PREFERRED.to_string(), json!({ (legacy.clone()): "id1" })),
            (KEY_REPLY_ONLY.to_string(), json!({ (legacy.clone()): ["team"] })),
            (ALL_FOLDERS.to_string(), json!({ (legacy): ["inbox", "work"] })),
        ]);
        let imported = snapshot.migration(&client, settings);
        for (key, want) in [
            (KEY_PREFERRED, json!("id1")),
            (KEY_REPLY_ONLY, json!(["team"])),
            (ALL_FOLDERS, json!(["inbox", "work"])),
        ] {
            let items = &imported[&format!("mail/{key}/{id}")];
            assert_eq!(items.len(), 1, "{key}: {items:?}");
            assert_eq!(items["b"].value.as_ref(), Some(&want), "{key} moves to this account");
        }
    }

    #[test]
    fn a_pending_inbox_edit_of_an_account_list_reaches_the_files_copy() {
        let client = client();
        let login = client.sync_login().unwrap().clone();
        let id = stream(&login);
        let block = |key: &str| {
            (
                format!("mail/{key}/{id}"),
                Block {
                    source: Source::Scoped(key.into(), Box::new(login.clone())),
                    shape: pref_shape(key),
                    value: json!({}),
                },
            )
        };
        let snapshot = Snapshot {
            blocks: BTreeMap::from([block(KEY_PREFERRED), block(KEY_REPLY_ONLY), block(ALL_FOLDERS)]),
            values: Default::default(),
        };
        // Inbox sync's journal holds this account's entry alone, not the whole map.
        let owner = client.account_scope();
        let pending = [
            LocalPending::new(&owner, KEY_PREFERRED, Value::Null, Some(json!("id1"))),
            LocalPending::new(&owner, KEY_REPLY_ONLY, Value::Null, Some(json!(["team"]))),
            LocalPending::new(&owner, ALL_FOLDERS, Value::Null, Some(json!(["inbox"]))),
        ];
        let mut items = Blocks::new();
        snapshot.merge_pending_inbox(&pending, &mut items, &crate::device_sync::Stamp::default());
        for (key, want) in [(KEY_PREFERRED, json!("id1")), (KEY_REPLY_ONLY, json!(["team"])), (ALL_FOLDERS, json!(["inbox"]))] {
            let records = items.get(&format!("mail/{key}/{id}")).unwrap_or_else(|| panic!("{key}: {items:?}"));
            assert_eq!(records["b"].value.as_ref(), Some(&want), "{key}");
        }
    }
}
