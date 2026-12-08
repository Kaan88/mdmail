use super::{digest, value_digest, Blocks, Items, Record, Values, MAX_BYTES};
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
    ("history", "Assistant chat and memory"),
    ("search", "Search history"),
    ("compose", "Compose style"),
    ("mcp", "MCP server list"),
    ("keys", "AI API keys"),
];

pub(super) static FILES: Mutex<()> = Mutex::new(());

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
];
const EXTRA_PREFS: &[&str] = &[
    "spellingDictionary",
    "filesSettings",
    "filesShowDetails",
    "subAddressTags",
    "nestedTags",
    "enableCrossAllView",
    "desktop.closeToTray",
    "desktop.autoUpdate",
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
    ) {
        return false;
    }
    EXTRA_PREFS.contains(&key)
        || crate::settings_sync::is_preference(key)
        || pref_kinds()
            .get(key)
            .is_some_and(|kind| matches!(kind.as_str(), "toggle" | "select" | "text" | "textarea"))
}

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

/// The section that carries this stored preference, including per-login preferences.
pub(crate) fn preference_section(key: &str) -> Option<&'static str> {
    (pref_allowed(key) || SCOPED.contains(&key)).then(|| pref_section(key))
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
}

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
        "filesSettings"
        | "sharedCalendarColors"
        | "trustedSendersFrom"
        | "notificationMutes"
        | "preferredIdentityIds"
        | crate::shared_mail::ALL_FOLDERS => Shape::Map,
        _ => Shape::Value,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Pref(String),
    Scoped(String, Box<LoginId>),
    Assistant(String),
    File(PathBuf),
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
                        "preferredIdentityIds" | crate::shared_mail::ALL_FOLDERS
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
            crate::shared_mail::ALL_FOLDERS => {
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
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("A local sync file exceeds 4 MiB.".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "A local sync file contains invalid JSON.".into())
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
        for (name, block) in &self.blocks {
            if block.shape == Shape::Search {
                if let Some(records) = items.get_mut(name) {
                    compact_searches(records);
                }
            }
        }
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
            add(
                &mut blocks,
                &prefs,
                pref_section(key),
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
                add(
                    &mut blocks,
                    &prefs,
                    "assistant",
                    key,
                    Source::Assistant(key.into()),
                    Shape::Value,
                    assistant[key].clone(),
                );
            }
        }
        if !blocked(&prefs, "preferences") {
            let desktop = config::sync_desktop()?;
            for key in config::SYNC_DESKTOP {
                add(
                    &mut blocks,
                    &prefs,
                    "preferences",
                    key,
                    Source::Assistant((*key).into()),
                    Shape::Value,
                    desktop[*key].clone(),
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
                add(
                    &mut blocks,
                    &prefs,
                    pref_section(key),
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
            for (section, name, shape) in [
                ("search", "search-history.json", Shape::Search),
                ("compose", "compose-style.json", Shape::Tree),
                ("mail", "files.json", Shape::Set),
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
                        if key == "preferredIdentityIds"
                            || folders::APPEARANCE_KEYS.contains(&key.as_str())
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
                let Some(section) = name.split('/').next() else {
                    continue;
                };
                let current = match &block.source {
                    Source::Pref(key) => prefs.prefs.get(key).cloned().unwrap_or_default(),
                    Source::Scoped(key, login) => scoped_read(&prefs.prefs, key, login),
                    _ => continue,
                };
                if blocked(prefs, section) || current != block.value {
                    continue;
                }
                let next = resolved(name, block, items);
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
            if blocked(&prefs, name.split('/').next().unwrap_or("")) {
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
                        if path.ends_with("compose-style.json") {
                            crate::smart_compose::invalidate_saved_style();
                        }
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
            let desktop = config::SYNC_DESKTOP.contains(&field.as_str());
            if provider
                .iter()
                .any(|(key, before, _)| *key == field && *before != value)
            {
                changed.push(
                    match field.as_str() {
                        "showCleanSpam" => "spam.showClean",
                        _ => "deviceSync.assistant",
                    }
                    .into(),
                );
            }
            let section = if desktop { "preferences" } else { "assistant" };
            applied.insert(format!("{section}/{field}"), hashes(&Shape::Value, &value));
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
                if key == "preferredIdentityIds" {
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
    let candidate = assemble(&block.shape, records, &block.value);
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
        "doNotDisturb",
        "calendarViewMode",
        "trustedSenders",
        "filesSettings",
        "protocolOpenMode",
        "desktop.closeToTray",
    ] {
        assert!(pref_allowed(key), "{key}");
    }
    for key in [
        "password",
        "logins",
        "admin.key",
        "desktop.startAtLogin",
        "desktop.startMinimized",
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
            !matches!(key, "settingsSyncDisabled" | "replyDockShare"),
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
