//! Owner-private replication in Stalwart Files. See docs/SYNC.md for the wire format.
mod crypto;
mod local;
mod remote;
mod worker;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) use local::{ACCOUNT, ENABLED, SECTIONS, mark_switches, preference_section, upgrade_switches};
pub(crate) use worker::{
    account_choices, active, change_passphrase, changed, document_missing, flush, forget_login, init, is_selected,
    keys_ready, push, refresh, reupload, status, submit_passphrase,
};
#[cfg(test)]
pub(crate) use worker::{TestView, TEST_VIEW};
pub(crate) const FILE_NAME: &str = remote::NAME;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const FORMAT: u32 = 1;

type Values = BTreeMap<String, Value>;
type Items = BTreeMap<String, Record>;
type Blocks<T> = BTreeMap<String, BTreeMap<String, T>>;
// A local-only checkpoint entry. Search item IDs use URL-safe Base64 and cannot contain '$'.
const SEARCH_ORDER: &str = "$order";

/// UTC milliseconds, then a random installation ID as a deterministic tie breaker.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Stamp(i64, String);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    stamp: Stamp,
    // Absent means tombstone. Keep only the latest record, including deletions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Device {
    label: String,
    last_sync: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Document {
    format: u32,
    items: Blocks<Record>,
    devices: BTreeMap<String, Device>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keys: Option<crypto::Envelope>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            format: FORMAT,
            items: BTreeMap::new(),
            devices: BTreeMap::new(),
            keys: None,
        }
    }
}

impl Document {
    fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err("The device sync file exceeds 4 MiB.".into());
        }
        let mut document: Self =
            serde_json::from_slice(bytes).map_err(|_| "The device sync file could not be read.")?;
        if document.format != FORMAT {
            return Err("This device sync format needs a different version of mdmail.".into());
        }
        // Filter the retired section before comparing remote and merged content, so an
        // older device publishing it does not trigger an upload to remove it.
        document.items.retain(|name, _| !name.starts_with("mcp/"));
        Ok(document)
    }

    fn encode(&self) -> Result<Vec<u8>, String> {
        let bytes =
            serde_json::to_vec(self).map_err(|_| "Could not encode the device sync file.")?;
        if bytes.len() > MAX_BYTES {
            return Err(
                "The device sync file is full (4 MiB). Your changes are still on this device."
                    .into(),
            );
        }
        Ok(bytes)
    }
}

fn digest(bytes: &[u8]) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

fn value_digest(value: &Value) -> String {
    digest(value.to_string().as_bytes())
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Checkpoint {
    /// Last materialized local hashes, keyed by local block and item. Secret hashes are keyed.
    applied: Blocks<String>,
    clock: i64,
    #[serde(default)]
    pending: Blocks<Pending>,
    /// Intended materialization, written after the server accepts the merge and before touching
    /// the profile. A restart can recognize values that already landed before a partial failure.
    #[serde(default)]
    landing: Blocks<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pending {
    fingerprint: Option<String>,
    stamp: Stamp,
}

pub(crate) fn lock_files() -> std::sync::MutexGuard<'static, ()> {
    local::FILES.lock().unwrap_or_else(|e| e.into_inner())
}

impl Checkpoint {
    fn reconcile_landing(
        &mut self,
        block: &str,
        current: impl FnOnce() -> BTreeMap<String, String>,
    ) {
        if let Some(target) = self.landing.remove(block) {
            if current() == target {
                self.applied.insert(block.into(), target);
                self.pending.remove(block);
            }
        }
    }

    fn edits(
        &mut self,
        block: &str,
        current: &Values,
        stamp: &Stamp,
        hash: &dyn Fn(&Value) -> String,
    ) -> Items {
        self.reconcile_landing(block, || {
            current
                .iter()
                .map(|(key, value)| (key.clone(), hash(value)))
                .collect()
        });
        let records = difference(current, self.applied.get(block), stamp, hash);
        self.remember_edits(block, records, |_, value| hash(value))
    }

    fn search_edits(
        &mut self,
        block: &str,
        current: &Values,
        order: &[String],
        stamp: &Stamp,
    ) -> Items {
        self.reconcile_landing(block, || search_hashes(current, order));
        let mut baseline = self.applied.get(block).cloned();
        let previous_order: Option<Vec<String>> = baseline
            .as_mut()
            .and_then(|before| before.remove(SEARCH_ORDER))
            .and_then(|encoded| serde_json::from_str(&encoded).ok());
        let mut records = difference(current, baseline.as_ref(), stamp, &value_digest);
        if let Some(previous) = &previous_order {
            // Local searches move to the front. Walk backwards through the suffix whose items
            // kept their relative order. Removing an item alone never promotes another query.
            let mut before = previous.len();
            let retained = order
                .iter()
                .rev()
                .take_while(|id| {
                    if let Some(index) = previous[..before].iter().position(|old| old == *id) {
                        before = index;
                        true
                    } else {
                        false
                    }
                })
                .count();
            for id in order.iter().take(order.len() - retained) {
                records.entry(id.clone()).or_insert_with(|| Record {
                    stamp: stamp.clone(),
                    value: current.get(id).cloned(),
                });
            }
        }
        for (rank, id) in order.iter().enumerate() {
            if let Some(record) = records.get_mut(id) {
                let rank = rank as i64;
                record.stamp = if baseline.is_none() {
                    Stamp(-1 - rank, stamp.1.clone())
                } else {
                    Stamp(
                        stamp.0.saturating_add(order.len() as i64 - 1 - rank),
                        stamp.1.clone(),
                    )
                };
            }
        }
        self.remember_edits(block, records, |id, value| {
            let rank = order.iter().position(|item| item == id);
            value_digest(&serde_json::json!([value, rank]))
        })
    }

    fn remember_edits(
        &mut self,
        block: &str,
        mut records: Items,
        hash: impl Fn(&str, &Value) -> String,
    ) -> Items {
        let pending = self.pending.entry(block.into()).or_default();
        pending.retain(|key, _| records.contains_key(key));
        for (key, record) in &mut records {
            let fingerprint = record.value.as_ref().map(|value| hash(key, value));
            let entry = pending.entry(key.clone()).or_insert_with(|| Pending {
                fingerprint: fingerprint.clone(),
                stamp: record.stamp.clone(),
            });
            if entry.fingerprint != fingerprint {
                *entry = Pending {
                    fingerprint,
                    stamp: record.stamp.clone(),
                };
            }
            record.stamp = entry.stamp.clone();
        }
        records
    }
}

fn search_hashes(current: &Values, order: &[String]) -> BTreeMap<String, String> {
    let mut hashes: BTreeMap<_, _> = current
        .iter()
        .map(|(key, value)| (key.clone(), value_digest(value)))
        .collect();
    hashes.insert(SEARCH_ORDER.into(), serde_json::json!(order).to_string());
    hashes
}

fn merge_items(remote: &mut Items, local: &Items) {
    for (key, record) in local {
        if remote.get(key).is_none_or(|current| {
            // Negative timestamps are ranks for previously unsynced local search lists.
            // They seed absent items without superseding an established revision.
            (record.stamp.0 >= 0 && record.stamp > current.stamp)
                || (record.stamp == current.stamp && record.value.is_none())
        }) {
            remote.insert(key.clone(), record.clone());
        }
    }
}

fn difference(
    current: &Values,
    before: Option<&BTreeMap<String, String>>,
    stamp: &Stamp,
    fingerprint: &dyn Fn(&Value) -> String,
) -> Items {
    let keys: BTreeSet<_> = current
        .keys()
        .chain(before.into_iter().flatten().map(|(key, _)| key))
        .collect();
    keys.into_iter()
        .filter_map(|key| {
            let value = current.get(key);
            let old = before.and_then(|old| old.get(key));
            if value.map(fingerprint).as_ref() == old {
                return None;
            }
            // On first contact existing server values (including tombstones) take precedence;
            // independent local keys still populate the file. Migrations have the same priority.
            let stamp = if before.is_none() {
                Stamp::default()
            } else {
                stamp.clone()
            };
            Some((
                key.clone(),
                Record {
                    stamp,
                    value: value.cloned(),
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn independent_edits_converge_and_deletion_beats_an_old_replica() {
        let before = BTreeMap::from([("a".into(), value_digest(&json!("old")))]);
        let left = difference(
            &Values::new(),
            Some(&before),
            &Stamp(8, "a".into()),
            &value_digest,
        );
        let right = difference(
            &BTreeMap::from([("a".into(), json!("stale")), ("b".into(), json!("new"))]),
            Some(&before),
            &Stamp(7, "b".into()),
            &value_digest,
        );
        let mut one = left.clone();
        merge_items(&mut one, &right);
        let mut two = right;
        merge_items(&mut two, &left);
        assert_eq!(one, two);
        assert_eq!(one["a"].value, None);
        assert_eq!(one["b"].value, Some(json!("new")));
        merge_items(
            &mut one,
            &difference(
                &BTreeMap::from([("a".into(), json!("first device"))]),
                None,
                &Stamp(99, "c".into()),
                &value_digest,
            ),
        );
        assert_eq!(one["a"].value, None);
    }

    #[test]
    fn same_time_edits_resolve_by_installation_id() {
        let edit = |device, value| {
            Items::from([(
                "choice".into(),
                Record {
                    stamp: Stamp(42, device),
                    value: Some(json!(value)),
                },
            )])
        };
        let mut left = edit("a".into(), "first");
        merge_items(&mut left, &edit("z".into(), "last"));
        assert_eq!(left["choice"].value, Some(json!("last")));
    }

    #[test]
    fn retries_reuse_offline_stamps_and_resume_an_interrupted_apply() {
        let value = Values::from([("leaf".into(), json!("edited"))]);
        let mut checkpoint = Checkpoint::default();
        checkpoint
            .applied
            .insert("preferences".into(), BTreeMap::new());
        let first = checkpoint.edits(
            "preferences",
            &value,
            &Stamp(10, "device".into()),
            &value_digest,
        );
        let second = checkpoint.edits(
            "preferences",
            &value,
            &Stamp(20, "device".into()),
            &value_digest,
        );
        assert_eq!(first, second);
        checkpoint.landing.insert(
            "preferences".into(),
            BTreeMap::from([("leaf".into(), value_digest(&value["leaf"]))]),
        );
        assert!(checkpoint
            .edits(
                "preferences",
                &value,
                &Stamp(30, "device".into()),
                &value_digest
            )
            .is_empty());
    }
}
