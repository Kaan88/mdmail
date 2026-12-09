use super::{Document, MAX_BYTES};
use crate::{files::CAP, jmap::Client};
use serde_json::{json, Value};

pub(super) const NAME: &str = ".mdmail-sync.json";
const JSON: &str = "application/json";

pub(super) struct Copy {
    pub(super) document: Option<Document>,
    account: String,
    state: String,
    id: Option<String>,
}

pub(super) fn account(client: &Client) -> Result<String, String> {
    let session = client.session_snapshot();
    let account = session["primaryAccounts"][CAP]
        .as_str()
        .ok_or("This login has no personal Files storage.")?;
    let details = &session["accounts"][account];
    let cap = &details["accountCapabilities"][CAP];
    if details["isPersonal"] != true || details["isReadOnly"] != false || !cap.is_object() {
        return Err("Sync requires writable personal Files storage.".into());
    }
    // Older Stalwart versions allow a FileNode sharee to create nodes at the owner's root.
    if !cap["supportedNodeTypes"].is_array()
        && !session["capabilities"][CAP]["supportedNodeTypes"].is_array()
    {
        return Err("Device sync requires Stalwart 1.0 or newer with JMAP Files enabled.".into());
    }
    Ok(account.into())
}

fn get(client: &Client, account: &str, ids: Value) -> Result<Value, String> {
    let response = client.call(json!([["FileNode/get", {"accountId": account, "ids": ids,
        "properties": ["id", "name", "parentId", "@type", "blobId", "size", "shareWith"]}, "get"]]))?;
    let item = response.first().ok_or("Files returned no response.")?;
    match item[0].as_str() {
        Some("FileNode/get") if item[1]["accountId"] == account => Ok(item[1].clone()),
        Some("error") => Err(crate::jmap::method_error(&item[1])),
        _ => Err("Files did not confirm the read.".into()),
    }
}

pub(super) fn read(client: &Client) -> Result<Option<Copy>, String> {
    read_named(client, NAME)
}

fn read_named(client: &Client, name: &str) -> Result<Option<Copy>, String> {
    let account = account(client)?;
    // Bracket the query with get states, including when there is no file yet. A file created
    // between query and get must never turn an old absence into a current create guard.
    let before = get(client, &account, json!([]))?;
    let ids = client.query_all(
        "FileNode/query",
        &account,
        json!({"filter": {"name": name, "isTopLevel": true}}),
    )?;
    let after = get(client, &account, json!(ids))?;
    let state = after["state"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Files did not return a state for guarded sync.")?;
    if before["state"] != state {
        return Ok(None);
    }
    let list = after["list"]
        .as_array()
        .filter(|list| list.len() == ids.len())
        .ok_or("The Files lookup was incomplete.")?;
    let mut roots = list
        .iter()
        .filter(|file| file["name"] == name && file["parentId"].is_null());
    let Some(node) = roots.next() else {
        return Ok(Some(Copy {
            account,
            state: state.into(),
            id: None,
            document: None,
        }));
    };
    // Stalwart 1.2 omits shareWith on regular files. Sharing is directory-only on that
    // version, and a root file has no parent ACL to inherit. Older builds return the file ACL.
    if roots.next().is_some()
        || node["@type"] != "File"
        || !node
            .get("shareWith")
            .is_none_or(|acl| acl.is_null() || acl.as_object().is_some_and(|a| a.is_empty()))
    {
        return Err("The reserved sync file is shared, ambiguous or has the wrong type.".into());
    }
    let id = node["id"].as_str().ok_or("Sync file is missing its ID.")?;
    let blob = node["blobId"]
        .as_str()
        .ok_or("Sync file has no contents.")?;
    let size = node["size"]
        .as_u64()
        .filter(|n| *n <= MAX_BYTES as u64)
        .ok_or("Sync file exceeds the size limit.")?;
    let bytes = client.download_capped(&account, blob, JSON, MAX_BYTES)?;
    if bytes.len() as u64 != size {
        return Err("Sync file size changed during download.".into());
    }
    let document = Document::decode(&bytes)?;
    Ok(Some(Copy {
        account,
        state: state.into(),
        id: Some(id.into()),
        document: Some(document),
    }))
}

/// False means a concurrent write won the guard. The caller reads and merges again.
pub(super) fn write(
    client: &Client,
    copy: &Copy,
    document: &Document,
    current: impl FnOnce() -> bool,
) -> Result<bool, String> {
    write_named(client, NAME, copy, document, current)
}

fn write_named(
    client: &Client,
    name: &str,
    copy: &Copy,
    document: &Document,
    current: impl FnOnce() -> bool,
) -> Result<bool, String> {
    let bytes = document.encode()?;
    let (blob, _) = client.upload_to(&copy.account, bytes, JSON)?;
    if !current() {
        return Err("The sync account or section selection changed.".into());
    }
    let mut args = match &copy.id {
        Some(id) => crate::files_x::replace_args(&copy.account, id, &blob),
        None => json!({"accountId": copy.account, "create": {"sync": {
            "@type": "File", "name": name, "parentId": null, "blobId": blob, "mediaType": JSON, "shareWith": null
        }}}),
    };
    args["ifInState"] = json!(copy.state);
    // `request`, not `call`: a method-level `stateMismatch` must reach the losing-writer branch
    // below instead of failing the sync (H6)
    let response = client.request(json!([["FileNode/set", args, "set"]]))?;
    let item = response.first().ok_or("Files returned no write result.")?;
    let result = &item[1];
    if item[0] == "FileNode/set" {
        let error = if let Some(id) = &copy.id {
            if result["updated"].get(id).is_some() {
                return Ok(true);
            }
            &result["notUpdated"][id]
        } else {
            if result["created"]["sync"]["id"].is_string() {
                return Ok(true);
            }
            &result["notCreated"]["sync"]
        };
        return match error["type"].as_str() {
            Some("alreadyExists" | "notFound" | "stateMismatch") => Ok(false),
            Some(_) if changed_since(client, copy) => Ok(false),
            Some(_) => Err(crate::jmap::set_error(error)),
            None => Err("Files did not confirm the sync write.".into()),
        };
    }
    if item[0] == "error" && result["type"] == "stateMismatch" {
        return Ok(false);
    }
    // Some server builds surface a concurrent storage assertion as a generic method error.
    if changed_since(client, copy) {
        return Ok(false);
    }
    Err(crate::jmap::method_error(result))
}

fn changed_since(client: &Client, copy: &Copy) -> bool {
    get(client, &copy.account, json!([]))
        .is_ok_and(|check| check["state"].as_str().is_some_and(|s| s != copy.state))
}

#[test]
fn refuses_unverified_and_read_only_files_accounts() {
    let client = Client::fake(
        "https://files.example.test",
        "mail",
        &[CAP],
        |_| unreachable!(),
    );
    let mut session = client.session_snapshot();
    session["primaryAccounts"][CAP] = json!("files");
    session["accounts"]["files"] = json!({"isPersonal": false, "isReadOnly": false, "accountCapabilities": {CAP: {"supportedNodeTypes": ["File"]}}});
    client.set_live_session(session.clone());
    assert!(account(&client).is_err());
    session["accounts"]["files"]["isPersonal"] = json!(true);
    session["accounts"]["files"]["isReadOnly"] = json!(true);
    client.set_live_session(session.clone());
    assert!(account(&client).is_err());
    session["accounts"]["files"]["isReadOnly"] = json!(false);
    client.set_live_session(session);
    assert_eq!(account(&client).unwrap(), "files");
}

#[test]
#[ignore = "requires a disposable Stalwart 1.x with the loopback Alice fixture"]
fn live_device_sync_guard_and_push() {
    use super::{merge_items, Record, Stamp};
    use std::{
        sync::{mpsc, Arc, Barrier},
        time::Duration,
    };
    let password =
        std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("set the disposable fixture password");
    let alice = || crate::live_stalwart::connect("alice@barbican.test", &password);
    let a = alice();
    let b = alice();
    let name = format!(".mdmail-sync-test-{}.json", crate::login_store::new_id());
    struct Cleanup<'a>(&'a Client, &'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            if let Ok(Some(Copy {
                account,
                id: Some(id),
                ..
            })) = read_named(self.0, self.1)
            {
                let _ = crate::files::node_set(self.0, &account, json!({"destroy": [id]}));
            }
        }
    }
    let _cleanup = Cleanup(&a, &name);
    let watcher = alice();
    let account_id = account(&watcher).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        watcher.watch(&["FileNode"], &mut |event| match event {
            crate::jmap::PushEvent::Open => tx.send("open").is_ok(),
            crate::jmap::PushEvent::State(state)
                if state["changed"][&account_id].get("FileNode").is_some() =>
            {
                let _ = tx.send("change");
                false
            }
            _ => true,
        })
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(8)).unwrap(), "open");
    let empty = read_named(&a, &name).unwrap().unwrap();
    assert!(empty.document.is_none());
    assert!(write_named(&a, &name, &empty, &Document::default(), || true).unwrap());
    assert_eq!(rx.recv_timeout(Duration::from_secs(8)).unwrap(), "change");

    let first = read_named(&a, &name).unwrap().unwrap();
    let second = read_named(&b, &name).unwrap().unwrap();
    let edit = |device: &str| Record {
        stamp: Stamp(1, device.into()),
        value: Some(json!(device)),
    };
    let document = |device: &str| {
        let mut doc = Document::default();
        doc.items
            .entry("fixture".into())
            .or_default()
            .insert(device.into(), edit(device));
        doc
    };
    let barrier = Arc::new(Barrier::new(2));
    let (one, two) = std::thread::scope(|scope| {
        let barrier = &barrier;
        let writer = scope.spawn(|| {
            barrier.wait();
            write_named(&a, &name, &first, &document("first"), || true)
        });
        barrier.wait();
        let two = write_named(&b, &name, &second, &document("second"), || true);
        (writer.join().unwrap(), two)
    });
    let (one, two) = (one.unwrap(), two.unwrap());
    assert_ne!(
        one, two,
        "exactly one writer with the same FileNode state must win"
    );
    let loser = if one { "second" } else { "first" };
    let current = read_named(&b, &name).unwrap().unwrap();
    let mut merged = current.document.clone().unwrap();
    merge_items(
        merged.items.get_mut("fixture").unwrap(),
        &document(loser).items["fixture"],
    );
    assert!(write_named(&b, &name, &current, &merged, || true).unwrap());
    assert_eq!(
        read_named(&a, &name).unwrap().unwrap().document.unwrap(),
        merged
    );
    assert_eq!(merged.items["fixture"].len(), 2);
}
