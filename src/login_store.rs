//! The profile-local login index. Credential mutations are serialized by OAuth's profile lock.
use crate::secrets::{self, Backend};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginId {
    #[serde(rename = "loginId")]
    pub key: String,
    pub user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub principal: String,
    pub server: String,
    pub kind: String,
    #[serde(default, rename = "accountIds")]
    pub accounts: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_again: bool,
}

impl LoginId {
    pub fn from_entry(v: &Value) -> Self {
        let field = |name: &str| v[name].as_str().unwrap_or("").to_owned();
        let mut accounts: Vec<String> = v["accountIds"].as_array().into_iter().flatten()
            .filter_map(|id| id.as_str().map(str::to_owned)).collect();
        accounts.sort();
        accounts.dedup();
        Self { key: field("loginId"), user: field("user"), principal: field("principal"), server: canonical_server(&field("server")),
            kind: field("kind"), accounts, sign_again: v["signAgain"] == true }
    }

    pub fn new(mut self) -> Self {
        self.key = new_id();
        self
    }

    pub fn descriptor_eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.same_principal(other)
    }

    fn same_principal(&self, other: &Self) -> bool {
        self.server == other.server && self.principal() == other.principal()
    }

    pub fn principal(&self) -> &str { if self.principal.is_empty() { &self.user } else { &self.principal } }

    pub fn matches_qualifier(&self, account: &str) -> bool {
        !account.is_empty() && [&*self.key, &*self.user, self.principal()].iter().any(|id| id.eq_ignore_ascii_case(account))
    }

    pub fn verified_descriptor(&self) -> bool {
        !self.accounts.is_empty() && matches!(self.kind.as_str(), "password" | "oauth")
            && crate::restore::check_login(&self.server, &self.user).is_ok()
    }

    pub fn same_account(&self, other: &Self, account: &str) -> bool {
        self.server == other.server && origin(&self.server).is_some()
            && other.accounts.iter().any(|a| a == account)
    }

    pub fn matches(&self, user: &str, server: &str) -> bool {
        self.user == user && self.server == canonical_server(server)
    }

    fn value(&self) -> Value {
        json!(self)
    }
}

pub fn new_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("random login id");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36 && id.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() && !b.is_ascii_uppercase() }
    })
}

pub fn origin(server: &str) -> Option<String> {
    if server.is_empty() { return None; }
    let url = reqwest::Url::parse(server).ok()?;
    url.host_str()?;
    Some(url.origin().ascii_serialization())
}

/// URL parsing canonicalizes host and port. Keep the original path bytes, including case.
pub fn canonical_server(server: &str) -> String {
    let server = server.trim();
    if server.is_empty() { return String::new(); }
    let input = if server.contains("://") { server.to_owned() } else { format!("https://{server}") };
    let Some(base) = origin(&input) else { return server.into(); };
    let suffix = input.split_once("://").and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..])).unwrap_or("");
    let path = suffix.trim_end_matches('/').strip_suffix("/.well-known/jmap").unwrap_or(suffix.trim_end_matches('/'));
    format!("{base}{path}")
}

pub fn account_scope(login: &str, account: &str) -> String {
    format!("account:{login}\n{account}")
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Read, Write, Removed, Changed }

#[derive(Clone, Default)]
pub struct Index {
    generation: u64,
    namespace: Option<String>,
    pub startup: Option<String>,
    pub rows: Vec<LoginId>,
    pending_delete: Vec<LoginId>,
}

impl Index {
    pub fn fully_removed(&self) -> bool { self.rows.is_empty() && self.pending_delete.is_empty() }

    fn data(&self) -> Value {
        let mut data = json!({"version":4, "generation":self.generation, "startup":self.startup,
            "logins":self.rows, "pendingDelete":self.pending_delete});
        if let Some(namespace) = &self.namespace { data["namespace"] = json!(namespace); }
        data
    }

    fn digest(&self) -> String {
        use sha2::Digest;
        crate::hex_lower(sha2::Sha256::digest(self.data().to_string().as_bytes()))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Marker {
    generation: u64,
    digest: Option<String>,
    head: Option<String>,
    startup: Option<String>,
    pending: Option<String>,
    #[serde(default)]
    applying: bool,
    // The old head is the end of the committed transaction's backup chain.
    release: Option<(String, Option<String>)>,
    #[serde(default)]
    records: usize,
    #[serde(default)]
    obsolete: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
enum Change {
    Put(LoginId),
    Remove(LoginId),
    Clean(String),
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    previous: Option<String>,
    change: Change,
    undo: Option<bool>,
}

impl Change {
    fn apply(&self, index: &mut Index) {
        match self {
            Self::Put(row) => {
                if let Some(existing) = index.rows.iter_mut().find(|r| r.key == row.key) {
                    *existing = row.clone();
                } else {
                    index.rows.insert(0, row.clone());
                }
            }
            Self::Remove(row) => {
                index.rows.retain(|r| r.key != row.key);
                index.pending_delete.push(row.clone());
            }
            Self::Clean(key) => index.pending_delete.retain(|r| &r.key != key),
        }
    }
}

pub struct Store<'a> {
    backend: &'a dyn Backend,
    profile: &'a str,
    file: PathBuf,
    namespace: Option<String>,
}

impl<'a> Store<'a> {
    pub fn new(backend: &'a dyn Backend, profile: &'a str, dir: &Path) -> Self {
        Self { backend, profile, file: dir.join("accounts-data-v6").join("login-index.json"), namespace: profile_namespace(profile, dir).ok() }
    }

    fn name(&self, suffix: &str) -> String {
        secrets::target(self.profile, &format!("profile-{}/accounts-v6/{suffix}", self.namespace.as_deref().unwrap_or_default()))
    }

    fn target(&self, key: &str) -> String { self.name(&format!("login/{key}")) }

    fn own_client_target(&self, server: &str, user: &str) -> String {
        use sha2::Digest;
        let identity = json!([canonical_server(server), user]).to_string();
        self.name(&format!("own-client/{}", crate::hex_lower(sha2::Sha256::digest(identity))))
    }

    pub(crate) fn own_client(&self, server: &str, user: &str) -> Result<Option<Value>, Error> {
        self.decode(&self.own_client_target(server, user))
    }

    pub(crate) fn save_own_client(&self, login: &LoginId, value: &Value) -> Result<(), Error> {
        let index = self.read()?.ok_or(Error::Read)?;
        if !index.rows.iter().any(|row| row.key == login.key && row.matches(&login.user, &login.server)) {
            return Err(Error::Removed);
        }
        self.write(&self.own_client_target(&login.server, &login.user), value)
    }

    pub(crate) fn erase_own_client(&self, server: &str, user: &str) -> Result<(), Error> {
        self.erase(&self.own_client_target(server, user))
    }

    fn marker_target(&self) -> String { self.name("login-journal") }
    fn record_target(&self, key: &str) -> String {
        self.name(&format!("login-history/{key}"))
    }

    fn undo_target(&self, key: &str) -> String {
        self.name(&format!("login-undo/{key}"))
    }

    fn raw(&self, target: &str) -> Result<Option<String>, Error> {
        if self.namespace.is_none() { return Err(Error::Read); }
        self.backend.read_checked(target).map_err(|_| Error::Read)
    }

    fn decode<T: serde::de::DeserializeOwned>(&self, target: &str) -> Result<Option<T>, Error> {
        self.raw(target)?.map(|s| serde_json::from_str(&s).map_err(|_| Error::Read)).transpose()
    }

    fn write_raw(&self, target: &str, text: &str) -> Result<(), Error> {
        if !self.backend.write(target, text) && !self.backend.write(target, text) { return Err(Error::Write); }
        if self.raw(target)?.as_deref() != Some(text) { return Err(Error::Write); }
        Ok(())
    }

    fn write<T: Serialize>(&self, target: &str, data: &T) -> Result<(), Error> {
        self.write_raw(target, &serde_json::to_string(data).map_err(|_| Error::Write)?)
    }

    fn erase(&self, target: &str) -> Result<(), Error> {
        self.backend.remove(target);
        if self.raw(target)?.is_some() { return Err(Error::Write); }
        Ok(())
    }

    fn read_disk(&self) -> Result<Option<Index>, Error> {
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Read),
        };
        let data: Value = serde_json::from_str(&text).map_err(|_| Error::Read)?;
        if data["version"] != 4 || data["namespace"].as_str() != self.namespace.as_deref() { return Err(Error::Read); }
        let rows: Vec<LoginId> = serde_json::from_value(data["logins"].clone()).map_err(|_| Error::Read)?;
        let pending_delete: Vec<LoginId> = serde_json::from_value(data["pendingDelete"].clone()).map_err(|_| Error::Read)?;
        let mut keys = std::collections::HashSet::new();
        if rows.iter().chain(&pending_delete).any(|row| !valid_id(&row.key) || !keys.insert(&row.key)) { return Err(Error::Read); }
        let startup = serde_json::from_value::<Option<String>>(data["startup"].clone()).map_err(|_| Error::Read)?;
        if startup.as_ref().is_some_and(|id| !rows.iter().any(|row| &row.key == id)) { return Err(Error::Read); }
        Ok(Some(Index { generation: data["generation"].as_u64().ok_or(Error::Read)?,
            namespace: data["namespace"].as_str().map(str::to_owned), startup, rows, pending_delete }))
    }

    pub fn read(&self) -> Result<Option<Index>, Error> {
        let Some(marker): Option<Marker> = self.decode(&self.marker_target())? else { return Ok(None); };
        if marker.pending.is_some() || marker.generation == 0 { return Err(Error::Read); }
        let index = self.read_disk()?.ok_or(Error::Read)?;
        if index.generation != marker.generation || index.startup != marker.startup
            || marker.digest.as_deref() != Some(&index.digest()) { return Err(Error::Read); }
        Ok(Some(index))
    }

    fn publish(&self, index: &Index) -> Result<(), Error> {
        crate::settings::write_file(&self.file, index.data().as_object().unwrap()).map_err(|_| Error::Write)
    }

    fn credential(v: &Value) -> Value {
        let mut secret = serde_json::Map::new();
        for key in ["pass", "refresh", "endpoint", "client", "clientSecret", "passwordCode", "scope", "scopesOffered", "scopesRequested", "authUser", "appPassword"] {
            if let Some(value) = v.get(key) { secret.insert(key.into(), value.clone()); }
        }
        Value::Object(secret)
    }

    fn bound(row: &LoginId, credential: &Value) -> Value {
        json!({"binding": Self::binding(row), "credential":credential})
    }

    fn binding(row: &LoginId) -> String {
        use sha2::Digest;
        let data = json!([row.key, row.server, row.principal(), row.user, row.kind]);
        crate::hex_lower(sha2::Sha256::digest(data.to_string().as_bytes()))
    }

    fn blob(&self, key: &str, digest: &str) -> String { self.name(&format!("login-blobs/{key}/{digest}")) }

    fn blob_intent(&self, key: &str) -> String { self.name(&format!("login-blob-intent/{key}")) }

    fn recover_blob(&self, key: &str) -> Result<(), Error> {
        let intent = self.blob_intent(key);
        let Some(raw) = self.raw(&intent)? else { return Ok(()); };
        let current = self.raw(&self.target(key))?;
        self.remove_blob(key, &raw, current.as_deref())?;
        let staged: Value = serde_json::from_str(&raw).map_err(|_| Error::Read)?;
        if let Some(previous) = staged["previous"].as_object() {
            self.remove_blob(key, &Value::Object(previous.clone()).to_string(), current.as_deref())?;
        }
        self.erase(&intent)
    }

    fn write_bound(&self, key: &str, mut payload: Value, previous: Option<&str>) -> Result<(), Error> {
        self.recover_blob(key)?;
        let mut intent = json!({});
        if let Some(previous) = previous.and_then(|old| serde_json::from_str::<Value>(old).ok()) {
            if let Some(blob) = previous.get("blob") { intent["previous"] = json!({"blob":blob}); }
        }
        let mut oversized = None;
        if payload.to_string().len() > 2560 {
            let credential = payload.as_object_mut().unwrap().remove("credential").ok_or(Error::Write)?.to_string();
            if credential.len() > 2560 { return Err(Error::Write); }
            use sha2::Digest;
            let digest = crate::hex_lower(sha2::Sha256::digest(credential.as_bytes()));
            intent["blob"] = json!(digest);
            payload["blob"] = json!(digest);
            oversized = Some((digest, credential));
        }
        if intent != json!({}) { self.write(&self.blob_intent(key), &intent)?; }
        if let Some((digest, credential)) = oversized { self.write_raw(&self.blob(key, &digest), &credential)?; }
        self.write(&self.target(key), &payload)?;
        // Once the new pointer is verified, an interrupted cleanup can replay from the intent.
        let _ = self.recover_blob(key);
        Ok(())
    }

    fn verified_secret(&self, row: &LoginId) -> Result<Option<Value>, Error> {
        let Some(v): Option<Value> = self.decode(&self.target(&row.key))? else { return Ok(None); };
        if v["binding"] != Self::binding(row) { return Err(Error::Read); }
        let mut credential = v["credential"].clone();
        if let Some(digest) = v["blob"].as_str() {
            use sha2::Digest;
            if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(Error::Read); }
            let text = self.raw(&self.blob(&row.key, digest))?.ok_or(Error::Read)?;
            if crate::hex_lower(sha2::Sha256::digest(text.as_bytes())) != digest { return Err(Error::Read); }
            credential = serde_json::from_str(&text).map_err(|_| Error::Read)?;
        }
        if !credential.is_object() { return Err(Error::Read); }
        Ok(Some(Self::credential(&credential)))
    }

    fn remove_blob(&self, key: &str, from: &str, retained: Option<&str>) -> Result<(), Error> {
        let digest = |raw: &str| serde_json::from_str::<Value>(raw).ok()
            .and_then(|v| v["blob"].as_str().filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_owned));
        if let Some(old) = digest(from).filter(|old| Some(old) != retained.and_then(digest).as_ref()) {
            self.erase(&self.blob(key, &old))?;
        }
        Ok(())
    }

    pub(crate) fn erase_login(&self, key: &str) -> Result<(), Error> {
        self.recover_blob(key)?;
        let target = self.target(key);
        if let Some(current) = self.raw(&target)? { self.remove_blob(key, &current, None)?; }
        self.erase(&target)
    }

    pub fn entry(&self, row: &LoginId) -> Result<Value, Error> {
        Ok(Self::combined(row, &self.verified_secret(row)?.unwrap_or_else(|| json!({}))))
    }
    fn record_chain(&self, head: Option<&str>, stop: Option<&str>) -> Result<Vec<(String, Record)>, Error> {
        let mut next = head.map(str::to_owned);
        let mut seen = std::collections::HashSet::new();
        let mut records = Vec::new();
        while next.as_deref() != stop {
            let key = next.filter(|key| valid_id(key) && seen.insert(key.clone())).ok_or(Error::Read)?;
            let record = self.read_record(&key)?;
            let id = match &record.change { Change::Put(row) | Change::Remove(row) => &row.key, Change::Clean(id) => id };
            if !valid_id(id) { return Err(Error::Read); }
            next = record.previous.clone();
            records.push((key, record));
        }
        Ok(records)
    }

    // Credential Manager limits each blob to 2,560 bytes. A shared mailbox grant can make
    // a descriptor larger than that, so big non-secret history records use separate parts.
    fn write_record(&self, key: &str, record: &Record) -> Result<(), Error> {
        const PART_BYTES: usize = 2400;
        let target = self.record_target(key);
        let text = serde_json::to_string(record).map_err(|_| Error::Write)?;
        if text.len() <= PART_BYTES { return self.write_raw(&target, &text); }
        let mut parts = 0;
        let mut remaining = text.as_str();
        while !remaining.is_empty() {
            let end = remaining.floor_char_boundary(PART_BYTES.min(remaining.len()));
            self.write_raw(&format!("{target}/{parts}"), &remaining[..end])?;
            remaining = &remaining[end..];
            parts += 1;
            if parts >= 1024 { return Err(Error::Write); }
        }
        self.write(&target, &json!({"parts":parts}))
    }

    fn read_record(&self, key: &str) -> Result<Record, Error> {
        let target = self.record_target(key);
        let mut value: Value = self.decode(&target)?.ok_or(Error::Read)?;
        if let Some(parts) = value["parts"].as_u64() {
            if !(1..1024).contains(&parts) { return Err(Error::Read); }
            let mut text = String::new();
            for part in 0..parts { text.push_str(&self.raw(&format!("{target}/{part}"))?.ok_or(Error::Read)?); }
            value = serde_json::from_str(&text).map_err(|_| Error::Read)?;
        }
        serde_json::from_value(value).map_err(|_| Error::Read)
    }

    fn replay(&self, marker: &Marker) -> Result<Index, Error> {
        let records = self.record_chain(marker.head.as_deref(), None)?;
        let mut index = Index { generation: marker.generation, namespace: self.namespace.clone(), startup: marker.startup.clone(), ..Index::default() };
        for (_, record) in records.into_iter().rev() { record.change.apply(&mut index); }
        if index.startup.as_ref().is_some_and(|key| !index.rows.iter().any(|row| &row.key == key)) { return Err(Error::Read); }
        Ok(index)
    }

    fn rebuild(&self, marker: &Marker) -> Result<Index, Error> {
        let index = self.replay(marker)?;
        if marker.digest.as_deref() != Some(&index.digest()) { return Err(Error::Read); }
        self.publish(&index)?;
        Ok(index)
    }

    fn restore_undo(&self, marker: &Marker) -> Result<(), Error> {
        for (key, record) in self.record_chain(marker.pending.as_deref(), marker.head.as_deref())? {
            let (Change::Put(row), Some(had_old)) = (record.change, record.undo) else { continue; };
            let target = self.target(&row.key);
            if had_old {
                let old = self.raw(&self.undo_target(&key))?.ok_or(Error::Read)?;
                if let Some(staged) = self.raw(&target)? { self.remove_blob(&row.key, &staged, Some(&old))?; }
                self.write_raw(&target, &old)?;
                self.recover_blob(&row.key)?;
            } else {
                self.erase_login(&row.key)?;
            }
        }
        Ok(())
    }

    fn release_undo(&self, marker: &mut Marker) -> Result<(), Error> {
        let Some((head, stop)) = &marker.release else { return Ok(()); };
        for (key, record) in self.record_chain(Some(head), stop.as_deref())? {
            if let (Some(true), Change::Put(row)) = (record.undo, record.change) {
                let undo = self.undo_target(&key);
                if let Some(old) = self.raw(&undo)? {
                    let current = self.raw(&self.target(&row.key))?;
                    self.remove_blob(&row.key, &old, current.as_deref())?;
                    self.erase(&undo)?;
                }
            }
        }
        marker.release = None;
        self.write(&self.marker_target(), marker)
    }

    fn recover(&self, marker: &mut Marker) -> Result<(), Error> {
        if let Some(head) = marker.pending.clone() {
            if marker.applying { self.restore_undo(marker)?; }
            // The initial transaction may have published an index before the keystore commit failed.
            if marker.generation != 0 { self.rebuild(marker)?; }
            marker.release = Some((head, marker.head.clone()));
            marker.pending = None;
            marker.applying = false;
            self.write(&self.marker_target(), marker)?;
        }
        self.release_undo(marker)?;
        let _ = self.prune(marker);
        Ok(())
    }

    fn prune(&self, marker: &mut Marker) -> Result<(), Error> {
        while let Some(key) = marker.obsolete.clone() {
            let record = self.read_record(&key)?;
            let target = self.record_target(&key);
            let data: Value = self.decode(&target)?.ok_or(Error::Read)?;
            marker.obsolete = record.previous;
            self.write(&self.marker_target(), marker)?;
            for part in 0..data["parts"].as_u64().unwrap_or(0).min(1023) {
                self.erase(&format!("{target}/{part}"))?;
            }
            self.erase(&target)?;
        }
        Ok(())
    }

    fn compact(&self, marker: &mut Marker, index: &Index) -> Result<(), Error> {
        if marker.records <= 24 + 4 * (index.rows.len() + index.pending_delete.len()) || marker.release.is_some()
            || marker.obsolete.is_some() { return Ok(()); }
        let mut snapshot = marker.clone();
        snapshot.obsolete = marker.head.clone();
        snapshot.head = None;
        snapshot.records = 0;
        let pending = index.pending_delete.iter().cloned().map(Change::Remove);
        for change in index.rows.iter().rev().cloned().map(Change::Put).chain(pending) {
            let key = new_id();
            self.write_record(&key, &Record { previous: snapshot.head.take(), change, undo: None })?;
            snapshot.head = Some(key);
            snapshot.records += 1;
        }
        self.write(&self.marker_target(), &snapshot)?;
        self.prune(&mut snapshot)
    }

    /// Prepare the identity record and an optional keystore-only undo copy, then commit
    /// the generation. A crash or failed index publication restores the old credential.
    fn transact(&self, mut marker: Marker, mut index: Index, startup: Option<String>,
                changes: Vec<(Change, Option<Value>)>) -> Result<Index, Error> {
        let mut head = marker.head.clone();
        let mut writes = Vec::new();
        let mut backups = Vec::new();
        let count = changes.len();
        for (change, secret) in changes {
            let key = new_id();
            let mut undo = None;
            if let (Change::Put(row), Some(value)) = (&change, secret) {
                let target = self.target(&row.key);
                let old = self.raw(&target)?;
                undo = Some(old.is_some());
                if let Some(old) = old { backups.push((self.undo_target(&key), old)); }
                writes.push((row.key.clone(), (!value.is_null()).then(|| Self::bound(row, &value))));
            }
            change.apply(&mut index);
            self.write_record(&key, &Record { previous: head, change, undo })?;
            head = Some(key);
        }
        index.generation = marker.generation.checked_add(1).ok_or(Error::Write)?;
        index.namespace.clone_from(&self.namespace);
        index.startup = startup;
        let old_head = marker.head.clone();
        let mut prepared = marker.clone();
        if head != old_head {
            prepared.pending.clone_from(&head);
            self.write(&self.marker_target(), &prepared)?;
        } else if marker.generation == 0 {
            self.write(&self.marker_target(), &prepared)?;
        }
        let result = backups.iter().try_for_each(|(target, old)| self.write_raw(target, old)).and_then(|_| {
            if !writes.is_empty() {
                prepared.applying = true;
                self.write(&self.marker_target(), &prepared)?;
            }
            Ok(())
        }).and_then(|_| writes.iter().try_for_each(|(key, payload)| match payload {
            Some(payload) => self.write_bound(key, payload.clone(), None),
            None => self.erase(&self.target(key)),
        }))
            .and_then(|_| self.publish(&index));
        if let Err(error) = result {
            // Even if the index itself is locked, roll back the secret immediately.
            if prepared.pending.is_some() && (!prepared.applying || self.restore_undo(&prepared).is_ok()) {
                prepared.release = head.map(|key| (key, old_head));
                prepared.pending = None;
                prepared.applying = false;
                if self.write(&self.marker_target(), &prepared).is_ok() { let _ = self.release_undo(&mut prepared); }
            }
            return Err(error);
        }
        marker.generation = index.generation;
        marker.records = marker.records.saturating_add(count);
        marker.digest = Some(index.digest());
        marker.startup.clone_from(&index.startup);
        marker.head = head.clone();
        marker.release = head.filter(|key| Some(key) != old_head.as_ref()).map(|key| (key, old_head));
        if let Err(error) = self.write(&self.marker_target(), &marker) {
            // A write that succeeded but could not be read back is resolved by the next checked read.
            if let Ok(Some(mut current)) = self.decode(&self.marker_target()) {
                let _ = self.recover(&mut current);
            }
            return Err(error);
        }
        let _ = self.release_undo(&mut marker);
        let _ = self.compact(&mut marker, &index);
        Ok(index)
    }

    /// Only the profile's current keystore journal can open or rebuild its index.
    pub fn open(&self) -> Result<Index, Error> {
        let mut marker = self.decode::<Marker>(&self.marker_target())?.unwrap_or_default();
        self.recover(&mut marker)?;
        if marker.generation == 0 {
            return self.transact(marker, Index::default(), None, Vec::new());
        }
        match self.read() {
            Ok(Some(index)) => Ok(index),
            _ => self.rebuild(&marker),
        }
    }
    fn committed(&self) -> Result<(Marker, Index), Error> {
        let index = self.open()?;
        let mut marker = self.decode(&self.marker_target())?.ok_or(Error::Read)?;
        self.recover(&mut marker)?;
        Ok((marker, index))
    }

    pub fn save(&self, descriptor: &LoginId, entry: &Value) -> Result<LoginId, Error> {
        let (marker, index) = self.committed()?;
        if !descriptor.verified_descriptor() { return Err(Error::Read); }
        let mut row = descriptor.clone();
        // The form supplies a key for a repair. Keep the selected login's UUID when
        // authentication verifies the same server and principal, even with a different kind.
        row.key = index.rows.iter().find(|row| row.key == descriptor.key && row.same_principal(descriptor))
            .or_else(|| index.rows.iter().find(|row| row.descriptor_eq(descriptor)))
            .map_or_else(new_id, |row| row.key.clone());
        row.sign_again = false;
        let secret = Self::credential(entry);
        let remember = crate::restore::can_restore(&Self::combined(&row, &secret)) && secret.to_string().len() <= 2560;
        row.sign_again = !remember;
        let secret = if remember { secret } else { Value::Null };
        let startup = if remember { Some(row.key.clone()) } else { index.startup.clone().filter(|key| key != &row.key) };
        self.transact(marker, index, startup, vec![(Change::Put(row.clone()), Some(secret))])?;
        Ok(row)
    }

    fn combined(row: &LoginId, secret: &Value) -> Value {
        let mut entry = row.value();
        for (key, value) in secret.as_object().unwrap() { entry[key] = value.clone(); }
        entry
    }

    pub fn update(&self, key: &str, edit: impl FnOnce(&mut Value) -> bool) -> Result<bool, Error> {
        let index = self.read()?.ok_or(Error::Read)?;
        let Some(row) = index.rows.iter().find(|row| row.key == key) else { return Ok(false); };
        let old = self.verified_secret(row)?.ok_or(Error::Removed)?;
        let mut secret = old.clone();
        if !edit(&mut secret) { return Ok(false); }
        // Refresh updates only the payload, so the published descriptor and generation stay valid.
        let target = self.target(key);
        let prior = self.raw(&target)?.ok_or(Error::Removed)?;
        if let Err(error) = self.write_bound(key, Self::bound(row, &secret), Some(&prior)) {
            if self.write_raw(&target, &prior).is_ok() { let _ = self.recover_blob(key); }
            return Err(error);
        }
        Ok(true)
    }

    pub fn activate(&self, previous: &LoginId, observed: &LoginId, startup: bool) -> Result<LoginId, Error> {
        if !crate::restore::valid_username(&observed.user) { return Err(Error::Read); }
        let (marker, index) = self.committed()?;
        let known = index.rows.iter().find(|row| row.key == previous.key).ok_or(Error::Removed)?;
        if !known.descriptor_eq(previous) { return Err(Error::Read); }
        let secret = self.verified_secret(known)?.ok_or(Error::Read)?;
        if !known.descriptor_eq(observed) { return Err(Error::Changed); }
        let mut row = observed.clone();
        row.key.clone_from(&known.key);
        let next_startup = if startup { Some(row.key.clone()) } else { index.startup.clone() };
        if *known != row || index.startup != next_startup {
            let rebind = (known.user != row.user || known.principal != row.principal).then_some(secret);
            self.transact(marker, index, next_startup, vec![(Change::Put(row.clone()), rebind)])?;
        }
        Ok(row)
    }

    pub fn remove(&self, expected: &LoginId) -> Result<Vec<LoginId>, Error> {
        let (marker, mut index) = self.committed()?;
        let key = &expected.key;
        if let Some(row) = index.rows.iter().find(|row| row.key == *key).cloned() {
            if row != *expected { return Err(Error::Changed); }
            let startup = index.startup.clone().filter(|id| id != key);
            index = self.transact(marker, index, startup, vec![(Change::Remove(row), None)])?;
        } else if !index.pending_delete.iter().any(|row| row == expected) { return Err(Error::Changed); }
        Ok(index.rows)
    }

    pub fn pending(&self) -> Result<Vec<LoginId>, Error> {
        let index = self.open()?;
        for row in index.rows.iter().chain(&index.pending_delete) { let _ = self.recover_blob(&row.key); }
        Ok(index.pending_delete)
    }

    pub fn finish_delete(&self, key: &str, cleanup: impl FnOnce(&LoginId, &[LoginId]) -> bool) -> Result<(), Error> {
        let (marker, index) = self.committed()?;
        let journal = self.replay(&marker)?;
        if marker.digest.as_deref() != Some(&journal.digest()) { return Err(Error::Read); }
        let Some(row) = journal.pending_delete.iter().find(|r| r.key == key) else { return Ok(()); };
        self.erase_login(key)?;
        if !cleanup(row, &index.rows) { return Err(Error::Write); }
        let startup = index.startup.clone();
        self.transact(marker, index, startup, vec![(Change::Clean(key.into()), None)])?;
        Ok(())
    }
}

/// Pin the existing namespace on upgrade so the profile can subsequently move with its keys.
pub fn profile_namespace(profile: &str, dir: &Path) -> std::io::Result<String> {
    let file = dir.join("credential-profile-id");
    let read = || match std::fs::read_to_string(&file) {
        Ok(id) if id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) => Ok(Some(id)),
        Ok(_) => Err(std::io::Error::other("Invalid credential profile id")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    if let Some(id) = read()? { return Ok(id); }
    std::fs::create_dir_all(dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("credential-profile-id.lock"))?;
    lock.lock()?;
    if let Some(id) = read()? { return Ok(id); }
    let legacy = legacy_namespace(profile, dir);
    let data = dir.join(crate::fresh_start::DATA_DIR);
    // Only the old namespace for this path can be adopted. A copied index pointing elsewhere
    // is not proof of a move, and an empty folder at the old path gets its own fresh id.
    let index_matches = std::fs::read_to_string(data.join("login-index.json")).ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|index| index["version"] == 4 && index["namespace"] == legacy);
    let rebuild = !data.join("login-index.json").exists() && std::fs::read_to_string(data.join("login.txt")).ok()
        .is_some_and(|text| text.lines().nth(2).is_some_and(valid_id));
    let id = if index_matches || rebuild { legacy } else {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| std::io::Error::other(error.to_string()))?;
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    };
    crate::settings::write_text(&file, &id)?;
    Ok(id)
}

fn legacy_namespace(profile: &str, dir: &Path) -> String {
    use sha2::Digest;
    let absolute = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let path = absolute.to_string_lossy();
    #[cfg(windows)]
    let path = path.replace('/', "\\").to_lowercase();
    let digest = sha2::Sha256::digest(format!("{profile}\n{path}"));
    crate::hex_lower(digest)
}


#[cfg(test)]
mod tests {
    #[test]
    fn a_saved_browser_sign_in_keeps_the_scopes_it_asked_for() {
        let entry = serde_json::json!({"refresh": "r", "scope": "openid", "scopesOffered": true,
            "scopesRequested": "urn:stalwart:oauth:scope:security", "other": 1});
        let credential = super::Store::credential(&entry);
        assert_eq!(credential["scopesRequested"], "urn:stalwart:oauth:scope:security");
        assert!(credential.get("other").is_none());
    }

    use super::*;
    use crate::secrets::testkit::Fake;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self { Self(std::env::temp_dir().join(format!("mdmail-login-index-{}", new_id()))) }
    }
    impl Drop for Temp {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn account(user: &str, server: &str, kind: &str) -> LoginId {
        LoginId::from_entry(&json!({"user":user,"server":server,"kind":kind,"accountIds":["account-1"]}))
    }

    fn oauth(refresh: &str) -> Value {
        json!({"refresh":refresh,"endpoint":"https://mx.example.test/token","client":"fixture"})
    }

    #[test]
    fn repairing_password_with_oauth_keeps_the_login_and_its_state() {
        let dir = Temp::new();
        let backend = Fake::default();
        let store = Store::new(&backend, "fixture", &dir.0);
        let user = "robin@example.test";
        let old = store.save(&account(user, "https://mx.example.test", "password"),
            &json!({"pass":"app-password","appPassword":true})).unwrap();
        let scope = account_scope(&old.key, "account-1");
        let prefs = crate::settings::Settings::with_prefs(
            json!({(crate::shared_mail::ALL_FOLDERS): {(scope): ["archive"]}}).as_object().unwrap().clone());
        let draft_path = dir.0.join("recovery").join("drafts.json");
        let draft = crate::recovery::Entry::from_outgoing("draft-1", &old.key, "Draft", "", 0,
            &crate::jmap::Outgoing::default());
        crate::recovery::put_at(&draft_path, draft).unwrap();

        let mut repair = account(user, "https://mx.example.test/.well-known/jmap", "oauth");
        repair.key.clone_from(&old.key);
        let new = store.save(&repair, &oauth("replacement")).unwrap();
        let index = store.open().unwrap();
        assert_eq!(index.rows, vec![new.clone()]);
        assert_eq!(new.key, old.key);
        assert_eq!(index.startup.as_deref(), Some(old.key.as_str()));
        assert_eq!(new.kind, "oauth");
        let entry = store.entry(&new).unwrap();
        assert_eq!(entry["refresh"], "replacement");
        assert!(entry.get("pass").is_none());
        assert_eq!(crate::shared_mail::all_folder_ids(&prefs, &account_scope(&new.key, "account-1"), None),
            Some(vec!["archive".into()]));
        assert!(crate::recovery::read_at(&draft_path).iter().any(|draft| draft.account == new.key && draft.id == "draft-1"));
    }

    #[test]
    fn a_repair_for_a_different_server_or_principal_keeps_the_original_login() {
        for (server, principal) in [("https://mx.example.test", "someone-else"), ("https://other.example.test", "robin")] {
            let dir = Temp::new();
            let backend = Fake::default();
            let store = Store::new(&backend, "fixture", &dir.0);
            let user = "robin@example.test";
            let mut saved = account(user, "https://mx.example.test", "password");
            saved.principal = "robin".into();
            let old = store.save(&saved, &json!({"pass":"original"})).unwrap();
            let mut repair = account(user, server, "oauth");
            repair.principal = principal.into();
            repair.key.clone_from(&old.key);
            let separate = store.save(&repair, &oauth("replacement")).unwrap();
            assert_ne!(old.key, separate.key);
            assert_eq!(store.open().unwrap().rows, vec![separate, old.clone()]);
            assert_eq!(store.entry(&old).unwrap()["pass"], "original");
        }
    }

    #[test]
    fn repairing_with_the_same_kind_replaces_the_credential() {
        let dir = Temp::new();
        let backend = Fake::default();
        let store = Store::new(&backend, "fixture", &dir.0);
        let descriptor = account("robin@example.test", "https://mx.example.test", "oauth");
        let old = store.save(&descriptor, &oauth("original")).unwrap();
        let repaired = store.save(&old, &oauth("replacement")).unwrap();
        assert_eq!(repaired, old);
        assert_eq!(store.open().unwrap().rows, vec![repaired.clone()]);
        assert_eq!(store.entry(&repaired).unwrap()["refresh"], "replacement");
    }

    #[test]
    fn an_own_client_belongs_to_the_account_across_auth_kinds() {
        let dir = Temp::new();
        let backend = Fake::default();
        let store = Store::new(&backend, "fixture", &dir.0);
        let server = "https://mx.example.test";
        let user = "robin@example.test";
        let row = store.save(&account(user, server, "password"), &json!({})).unwrap();
        assert!(row.sign_again);
        let setting = json!({"id": "owned", "secret": "fixture"});
        store.save_own_client(&row, &setting).unwrap();
        assert!(store.entry(&row).unwrap().get("clientSecret").is_none());
        let oauth = store.save(&account(user, server, "oauth"), &oauth("fixture-token")).unwrap();
        assert_ne!(row.key, oauth.key);
        assert_eq!(store.own_client(&oauth.server, &oauth.user).unwrap(), Some(setting));
        assert_eq!(store.own_client(server, "someone-else").unwrap(), None);
        assert_eq!(store.own_client("https://other.example.test", user).unwrap(), None);
        store.erase_own_client(server, user).unwrap();
        assert_eq!(store.own_client(server, user).unwrap(), None);
    }

    #[test]
    fn upgrading_then_moving_the_profile_preserves_the_v6_vault() {
        let tmp = Temp::new();
        let backend = Fake::default();
        let old = tmp.0.join("original");
        let moved = tmp.0.join("moved");
        let profile = "fixture";
        let legacy = Store { backend: &backend, profile, file: old.join("accounts-data-v6/login-index.json"),
            namespace: Some(legacy_namespace(profile, &old)) };
        let row = legacy.save(&account("alice@example.test", "https://mx.example.test", "oauth"), &oauth("fixture-refresh")).unwrap();
        let pinned = Store::new(&backend, profile, &old);
        assert_eq!(pinned.namespace, legacy.namespace);
        assert_eq!(pinned.entry(&row).unwrap()["refresh"], "fixture-refresh");
        std::fs::rename(&old, &moved).unwrap();
        let reopened = Store::new(&backend, profile, &moved);
        assert_eq!(reopened.open().unwrap().startup.as_deref(), Some(row.key.as_str()));
        assert_eq!(reopened.entry(&row).unwrap()["refresh"], "fixture-refresh");
        let fresh = Store::new(&backend, profile, &old);
        assert_ne!(fresh.namespace, reopened.namespace);
        assert!(fresh.open().unwrap().rows.is_empty());
    }

    #[test]
    fn login_identity_distinguishes_auth_kind_exact_case_origin_and_path() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let mut keys = Vec::new();
        for desc in [
            account("Éva", "HTTPS://MX.example.test/Jmap", "password"),
            account("Éva", "https://mx.example.test/Jmap", "oauth"),
            account("éva", "https://mx.example.test/Jmap", "password"),
            account("Éva", "https://other.example.test/Jmap", "password"),
            account("Éva", "https://mx.example.test/jmap", "password"),
        ] {
            let credential = if desc.kind == "oauth" { oauth("fixture") } else { json!({"pass":"fixture"}) };
            keys.push(store.save(&desc, &credential).unwrap().key);
        }
        let index = store.read().unwrap().unwrap();
        assert_eq!(index.rows.len(), 5);
        assert_ne!(keys[0], keys[4]);
        assert_eq!(index.generation, 6);
        let row = store.save(&account("Éva", "https://mx.example.test/Jmap", "password"), &json!({"pass":"changed"})).unwrap();
        assert_eq!(row.key, keys[0]);
        assert_eq!(store.entry(index.rows.iter().find(|r| r.key == keys[1]).unwrap()).unwrap()["refresh"], "fixture");
        assert!(!std::fs::read_to_string(&store.file).unwrap().contains("\"pass\""));
    }

    #[test]
    fn a_returned_identity_and_an_alias_have_separate_credentials_but_share_the_account() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let host = "https://mx.example.test";
        let alice = store.save(&account("alice", host, "oauth"), &oauth("alice")).unwrap();
        let bob = store.save(&account("bob", host, "oauth"), &oauth("bob")).unwrap();
        assert_ne!(alice.key, bob.key);
        assert_eq!(store.entry(&alice).unwrap()["refresh"], "alice");
        let alias = store.save(&account("bob@example.test", host, "password"), &json!({"pass":"fixture"})).unwrap();
        assert!(bob.same_account(&alias, "account-1"));
        assert!(!bob.same_account(&account("bob", "https://other.example.test", "oauth"), "account-1"));
        assert!(store.remove(&bob).unwrap().iter().any(|row| bob.same_account(row, "account-1") && row.key == alias.key));
    }

    #[cfg(windows)]
    #[test]
    fn failed_index_write_preserves_other_rows_and_secrets() {
        use std::os::windows::fs::OpenOptionsExt;
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let first = store.save(&account("mail", "https://mx.example.test", "password"), &json!({"pass":"fixture"})).unwrap();
        let previous = std::fs::read(&store.file).unwrap();
        let original = store.raw(&store.target(&first.key)).unwrap();
        let locked = std::fs::OpenOptions::new().read(true).share_mode(3).open(&store.file).unwrap();
        assert_eq!(store.save(&account("mail", "https://other.example.test", "password"), &json!({"pass":"other"})), Err(Error::Write));
        assert_eq!(store.remove(&first), Err(Error::Write));
        drop(locked);
        assert_eq!(std::fs::read(&store.file).unwrap(), previous);
        assert_eq!(store.raw(&store.target(&first.key)).unwrap(), original);
        assert_eq!(b.new.borrow().keys().filter(|k| k.starts_with(&store.name("login/"))).count(), 1);
        assert_eq!(store.read().unwrap().unwrap().rows, vec![first]);
    }

    #[test]
    fn a_late_refresh_or_password_update_cannot_resurrect_a_removed_id() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let row = account("mail", "https://mx.example.test", "oauth");
        let old = store.save(&row, &oauth("initial")).unwrap();
        assert!(store.remove(&old).unwrap().is_empty());
        let new = store.save(&row, &oauth("new login")).unwrap();
        assert_ne!(old.key, new.key);
        assert!(!store.update(&old.key, |_| panic!("removed credential must not be changed")).unwrap());
        store.finish_delete(&old.key, |_, _| true).unwrap();
        assert!(store.verified_secret(&old).unwrap().is_none());
        assert_eq!(store.entry(&new).unwrap()["refresh"], "new login");
    }

    #[test]
    fn repaired_password_is_read_back_under_the_same_id() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let descriptor = account("mail", "https://mx.example.test", "password");
        let row = store.save(&descriptor, &json!({"pass":""})).unwrap();
        assert!(!crate::restore::can_restore(&store.entry(&row).unwrap()));
        let saved = store.save(&descriptor, &json!({"pass":"repaired"})).unwrap();
        let reopened = store.read().unwrap().unwrap().rows.remove(0);
        assert_eq!(saved.key, row.key);
        assert_eq!(reopened.key, saved.key);
        assert!(crate::restore::can_restore(&store.entry(&reopened).unwrap()));
    }

    #[test]
    fn a_swapped_payload_never_restores_for_the_index_identity() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let alice = store.save(&account("alice", "https://a.test", "password"), &json!({"pass":"a"})).unwrap();
        let bob = store.save(&account("bob", "https://b.test", "password"), &json!({"pass":"b"})).unwrap();
        let bad = store.raw(&store.target(&bob.key)).unwrap().unwrap();
        b.write(&store.target(&alice.key), &bad);
        assert_eq!(store.entry(&alice), Err(Error::Read));
        assert!(!crate::restore::can_restore(&alice.value()));
        let mut wrong = alice.clone();
        wrong.server = "https://wrong.test".into();
        let mismatched = Store::bound(&wrong, &json!({"pass":"a"}));
        b.write(&store.target(&alice.key), &mismatched.to_string());
        assert_eq!(store.entry(&alice), Err(Error::Read));
        assert_eq!(store.entry(&bob).unwrap()["pass"], "b");
    }

    #[test]
    fn committed_history_rebuilds_lost_and_damaged_indexes_and_keeps_tombstones() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let removed = store.save(&account("removed", "https://a.test", "password"), &json!({"pass":"old"})).unwrap();
        let kept = store.save(&account("kept", "https://b.test", "password"), &json!({"pass":"new"})).unwrap();
        store.remove(&removed).unwrap();
        // A restart can replay local cleanup even after the credential itself is gone.
        std::fs::remove_file(&store.file).unwrap();
        b.unreadable.set(Some("accounts"));
        let rebuilt = store.open().unwrap();
        assert_eq!(rebuilt.rows, vec![kept.clone()]);
        assert_eq!(rebuilt.pending_delete, vec![removed.clone()]);
        assert_eq!(store.finish_delete(&removed.key, |row, remaining| {
            assert_eq!(row, &removed);
            assert_eq!(remaining, std::slice::from_ref(&kept));
            false
        }), Err(Error::Write));
        assert_eq!(store.pending().unwrap(), vec![removed.clone()]);
        store.finish_delete(&removed.key, |_, _| true).unwrap();
        std::fs::write(&store.file, b"broken").unwrap();
        let rebuilt = store.open().unwrap();
        assert_eq!(rebuilt.rows, vec![kept.clone()]);
        assert!(rebuilt.pending_delete.is_empty());
        assert_eq!(store.entry(&kept).unwrap()["pass"], "new");
        assert!(store.verified_secret(&removed).unwrap().is_none());
        let mut modified = rebuilt.data();
        modified["logins"][0]["user"] = json!("changed");
        crate::settings::write_file(&store.file, modified.as_object().unwrap()).unwrap();
        assert_eq!(store.read().err(), Some(Error::Read));
        assert_eq!(store.open().unwrap().rows, vec![kept]);
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_existing_index_write_rolls_back_with_or_without_an_old_credential() {
        use std::os::windows::fs::OpenOptionsExt;
        for entry in [json!({}), json!({"pass":"old"})] {
            let b = Fake::default();
            let dir = Temp::new();
            let store = Store::new(&b, "fixture", &dir.0);
            let row = store.save(&account("mail", "https://mx.test", "password"), &entry).unwrap();
            let before = store.raw(&store.target(&row.key)).unwrap();
            let locked = std::fs::OpenOptions::new().read(true).share_mode(3).open(&store.file).unwrap();
            let mut repair = row.clone();
            repair.kind = "oauth".into();
            assert_eq!(store.save(&repair, &oauth("replacement")), Err(Error::Write));
            assert_eq!(store.raw(&store.target(&row.key)).unwrap(), before);
            drop(locked);
            assert_eq!(store.read().unwrap().unwrap().rows, vec![row]);
        }
    }

    #[test]
    fn an_unremembered_login_keeps_its_uuid_through_new_mailbox_grants_and_index_rebuild() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let mut desc = account("mail", "https://mx.test", "password");
        let id = store.save(&desc, &json!({})).unwrap();
        assert!(id.sign_again);
        assert!(store.verified_secret(&id).unwrap().is_none());
        desc.accounts.push("shared".into());
        std::fs::remove_file(&store.file).unwrap();
        let saved = store.save(&desc, &json!({"pass":"fixture"})).unwrap();
        assert_eq!(saved.key, id.key);
        assert_eq!(saved.accounts, desc.accounts);
        assert!(crate::restore::can_restore(&store.entry(&saved).unwrap()));
    }

    #[test]
    fn a_long_shared_account_list_survives_keystore_blob_limits_and_index_loss() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let mut desc = account("mail", "https://mx.test", "password");
        desc.accounts = (0..180).map(|n| format!("shared-account-{n:03}-測試")).collect();
        let saved = store.save(&desc, &json!({"pass":"fixture"})).unwrap();
        assert!(b.new.borrow().values().all(|v| v.len() < 2560));
        std::fs::remove_file(&store.file).unwrap();
        assert_eq!(store.open().unwrap().rows, vec![saved]);
    }

    #[test]
    fn stale_broken_selection_cannot_remove_a_verified_login() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let broken = account("mail", "", "password");
        assert!(store.save(&broken, &json!({"pass":"old"})).is_err());
        let verified = store.save(&account("mail", "https://mx.test/work", "password"), &json!({"pass":"new"})).unwrap();
        let mut stale = verified.clone();
        stale.server.clear();
        assert_eq!(store.remove(&stale), Err(Error::Changed));
        assert_eq!(store.entry(&verified).unwrap()["pass"], "new");
    }

    #[test]
    fn a_copied_index_and_untrusted_tombstone_cannot_remove_another_profiles_secret() {
        let backend = Fake::default();
        let original = Temp::new();
        let copy = Temp::new();
        let source = Store::new(&backend, "same-name", &original.0);
        let target = Store::new(&backend, "same-name", &copy.0);
        let row = source.save(&account("alice", "https://mx.test/work", "password"), &json!({"pass":"work"})).unwrap();
        assert_ne!(source.target(&row.key), target.target(&row.key));
        let mut disk = source.read().unwrap().unwrap();
        disk.startup = None;
        disk.rows.clear();
        disk.pending_delete.push(row.clone());
        target.publish(&disk).unwrap();
        assert!(target.open().unwrap().fully_removed());
        target.finish_delete(&row.key, |_, _| panic!("untrusted disk tombstone")).unwrap();
        assert_eq!(source.entry(&row).unwrap()["pass"], "work");
        assert_eq!(source.read().unwrap().unwrap().rows, [row]);
    }

    #[test]
    fn oversized_credential_isolated_and_the_binding_fits_a_near_limit_credential() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let base = "https://mx.test/work";
        let near = "n".repeat(2455);
        let good = store.save(&account("near", base, "oauth"), &oauth(&near)).unwrap();
        assert_eq!(store.entry(&good).unwrap()["refresh"], near);
        assert!(backend.new.borrow().iter().filter(|(key, _)| key.contains("profile-")).all(|(_, value)| value.len() <= 2560));
        assert!(backend.new.borrow().keys().any(|key| key.contains("/login-blobs/")));
    }

    #[test]
    fn a_blob_without_a_published_pointer_is_cleaned_on_startup_and_remove() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let row = store.save(&account("mail", "https://mx.test/work", "oauth"), &oauth("old")).unwrap();
        let digest = "a".repeat(64);
        let blob = store.blob(&row.key, &digest);
        let intent = store.blob_intent(&row.key);
        let orphan = || {
            backend.write(&blob, "new token");
            backend.write(&intent, &json!({"blob":digest}).to_string());
        };
        orphan();
        assert!(store.pending().unwrap().is_empty());
        assert!(backend.read(&blob).is_none());
        assert_eq!(store.entry(&row).unwrap()["refresh"], "old");
        orphan();
        store.remove(&row).unwrap();
        store.finish_delete(&row.key, |_, _| {
            assert!(backend.read(&blob).is_none());
            assert!(backend.read(&intent).is_none());
            assert!(backend.read(&store.target(&row.key)).is_none());
            true
        }).unwrap();
    }

    #[test]
    fn retiring_a_large_blob_replays_after_the_new_pointer_is_committed() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let row = store.save(&account("mail", "https://mx.test/work", "oauth"), &oauth(&"x".repeat(2455))).unwrap();
        let primary: Value = store.decode(&store.target(&row.key)).unwrap().unwrap();
        let digest = primary["blob"].as_str().unwrap();
        let old_blob = store.blob(&row.key, digest);
        backend.write(&store.blob_intent(&row.key), &json!({"previous":{"blob":digest}}).to_string());
        backend.write(&store.target(&row.key), &Store::bound(&row, &oauth("replacement")).to_string());
        assert!(backend.read(&old_blob).is_some());
        store.pending().unwrap();
        assert!(backend.read(&old_blob).is_none());
        assert_eq!(store.entry(&row).unwrap()["refresh"], "replacement");
    }

    #[test]
    fn a_failed_keystore_read_cannot_wipe_any_local_data() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let row = store.save(&account("mail", "https://mx.test", "password"), &json!({"pass":"fixture"})).unwrap();
        backend.unreadable.set(Some("login-journal"));
        assert_eq!(store.remove(&row), Err(Error::Read));
        assert_eq!(store.finish_delete(&row.key, |_, _| panic!("wiped data without inventory")), Err(Error::Read));
        backend.unreadable.set(None);
        store.remove(&row).unwrap();
        backend.unreadable.set(Some(Box::leak(row.key.clone().into_boxed_str())));
        assert_eq!(store.finish_delete(&row.key, |_, _| panic!("wiped data without verified credential removal")), Err(Error::Read));
    }

    #[test]
    fn first_start_ignores_old_index_and_keystore_lists() {
        let backend = Fake::default();
        let dir = Temp::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("login-index.json"), b"previous index").unwrap();
        let list = secrets::target("fixture", "accounts");
        backend.write(&list, "previous list");
        backend.old.borrow_mut().insert("accounts".into(), "old list".into());
        backend.unreadable.set(Some("accounts"));
        let store = Store::new(&backend, "fixture", &dir.0);
        assert!(store.open().unwrap().rows.is_empty());
        assert_eq!(backend.new.borrow()[&list], "previous list");
        assert_eq!(backend.old.borrow()["accounts"], "old list");
        assert_eq!(std::fs::read(dir.0.join("login-index.json")).unwrap(), b"previous index");
    }

    #[test]
    fn unremembered_b_does_not_change_the_startup_login_a() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let a = store.save(&account("mail", "https://mx.test/a", "password"), &json!({"pass":"saved"})).unwrap();
        let b = store.save(&account("mail", "https://mx.test/b", "password"), &json!({})).unwrap();
        assert!(b.sign_again);
        assert_eq!(store.read().unwrap().unwrap().startup, Some(a.key));
    }

    #[test]
    fn compaction_bounds_churn_and_preserves_pending_wipes() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let removed = store.save(&account("gone", "https://mx.test/work", "password"), &json!({"pass":"old"})).unwrap();
        store.remove(&removed).unwrap();
        let remaining = account("kept", "https://mx.test/home", "password");
        let mut live = None;
        for n in 0..95 { live = Some(store.save(&remaining, &json!({"pass":n.to_string()})).unwrap()); }
        assert!(backend.new.borrow().keys().filter(|key| key.contains("/login-history/")).count() <= 32);
        std::fs::remove_file(&store.file).unwrap();
        assert_eq!(store.open().unwrap().rows, [live.unwrap()]);
        assert_eq!(store.pending().unwrap(), [removed]);
    }

    #[test]
    fn cleanup_uses_the_committed_inventory_after_removal_and_after_any_new_sign_in() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let old = store.save(&account("one", "https://mx.test", "password"), &json!({"pass":"fixture"})).unwrap();
        assert!(store.remove(&old).unwrap().is_empty());
        let new = store.save(&account("two", "https://mx.test", "password"), &json!({"pass":"fixture"})).unwrap();
        store.finish_delete(&old.key, |_, inventory| {
            assert_eq!(inventory, std::slice::from_ref(&new));
            true
        }).unwrap();
        store.remove(&new).unwrap();
        store.finish_delete(&new.key, |_, inventory| {
            assert!(inventory.is_empty());
            true
        }).unwrap();
    }

    #[test]
    fn last_removal_is_pending_until_both_the_profile_file_and_key_are_wiped() {
        let backend = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&backend, "fixture", &dir.0);
        let row = store.save(&account("mail", "https://mx.test/a", "password"), &json!({"pass":"fixture"})).unwrap();
        let admin = store.name("fixture-admin-key");
        let data = dir.0.join("files.json");
        backend.write(&admin, "fixture");
        std::fs::write(&data, "{}").unwrap();
        store.remove(&row).unwrap();
        assert_eq!(store.finish_delete(&row.key, |_, remaining| {
            assert!(remaining.is_empty());
            backend.remove(&admin);
            false // the last profile file is still locked
        }), Err(Error::Write));
        assert!(data.exists());
        let reopened = Store::new(&backend, "fixture", &dir.0);
        assert_eq!(reopened.pending().unwrap(), [row.clone()]);
        reopened.finish_delete(&row.key, |_, remaining| {
            assert!(remaining.is_empty());
            assert!(backend.read(&admin).is_none());
            std::fs::remove_file(&data).is_ok()
        }).unwrap();
        assert!(reopened.read().unwrap().unwrap().fully_removed());
        assert!(!data.exists());
    }
}
