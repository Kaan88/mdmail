//! Loopback checks for the Files workers. The app profile and credential store are unused.
use super::*;
use crate::{files_view as preview, files_x as transfer};
use std::path::PathBuf;

const EML: &[u8] = b"From: Alice <alice@barbican.test>\r\nTo: Bob <bob@barbican.test>\r\nSubject: File preview fixture\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nPreview body.\r\n";

fn connect(user: &str, password_var: &str) -> Client {
    let password = std::env::var(password_var).expect("set the loopback test account's password");
    crate::live_stalwart::connect(user, &password)
}

struct Cleanup<'a> {
    client: &'a Client,
    account: &'a str,
    folder: String,
    moved: Vec<(String, String)>,
    new_trash: Option<String>,
    path: Option<PathBuf>,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        if let Ok(list) = fetch_nodes(self.client) {
            for (id, batch) in &self.moved {
                if list.nodes.iter().any(|n| acc_of(n) == self.account && raw_id(n) == *batch) {
                    node_set(self.client, self.account, json!({"destroy": [batch], "onDestroyRemoveChildren": true})).expect("cleanup test Trash batch");
                } else if list.nodes.iter().any(|n| acc_of(n) == self.account && raw_id(n) == *id) {
                    node_set(self.client, self.account, json!({"destroy": [id]})).expect("cleanup restored test file");
                }
            }
        }
        node_set(self.client, self.account, json!({"destroy": [&self.folder], "onDestroyRemoveChildren": true})).expect("cleanup test folder");
        if let Some(trash) = &self.new_trash {
            let list = fetch_nodes(self.client).expect("check that test-created Trash is empty");
            if !list.nodes.iter().any(|n| acc_of(n) == self.account && n["parentId"] == *trash) {
                node_set(self.client, self.account, json!({"destroy": [trash]})).expect("cleanup empty test-created Trash");
            }
        }
        if let Some(path) = &self.path { let _ = std::fs::remove_file(path); }
    }
}

fn check_account(client: &Client, user: &str) {
    store(fetch_nodes(client).expect("read initial file storage"));
    let acc = client.account_for(CAP);
    let draft = draft18();
    let tag = format!("v32-files-{}-{}", user, chrono::Utc::now().timestamp_millis());
    let folder = create_in(client, draft, &acc, None, &tag, None).expect("create test folder");
    let path = std::env::temp_dir().join(format!("{tag}.txt"));
    let mut cleanup = Cleanup { client, account: &acc, folder: folder.clone(), moved: vec![], new_trash: None, path: Some(path.clone()) };
    let sub = create_in(client, draft, &acc, Some(&folder), "Subfolder", None).expect("create target folder");
    let txt = transfer::create_new_file(client, draft, &acc, Some(&folder), path.file_name().unwrap().to_str().unwrap()).expect("create empty text file");
    let bytes = b"File content from the loopback fixture.\n";
    std::fs::write(&path, bytes).expect("write local upload");
    store(fetch_nodes(client).expect("read created nodes"));
    let name = node(&txt).unwrap()["name"].as_str().unwrap().to_string();
    let original = node(&txt).unwrap()["blobId"].as_str().unwrap().to_string();
    assert_eq!(client.download_from(&acc, &original, &name, "text/plain").unwrap(), b"");
    for choice in [transfer::Choice::Skip, transfer::Choice::Keep, transfer::Choice::Replace] {
        let job = transfer::Job::Files(vec![path.clone()]);
        let choices = [(name.clone(), choice)].into_iter().collect();
        let target = transfer::upload_target(&job, &folder, &choices).unwrap();
        let (status, _) = transfer::run_upload(client, &target, job, &choices);
        if choice == transfer::Choice::Skip { assert!(status.contains("1 skipped"), "{status}"); }
        else { assert_eq!(status, "Uploaded 1 file"); }
        store(fetch_nodes(client).expect("read after upload"));
    }
    let kept = children(&folder).into_iter().find(|n| !is_dir(n) && raw_id(n) != txt).expect("Keep both copy");
    let kept_id = raw_id(&kept);
    assert_eq!(children(&folder).iter().filter(|n| !is_dir(n)).count(), 2);
    let replaced = node(&txt).unwrap()["blobId"].as_str().unwrap().to_string();
    assert_ne!(replaced, original);
    assert!(matches!(preview::load_preview(client, &acc, &replaced, "text/plain", preview::Kind::Text),
        preview::Shown::Text(text, false) if text.as_bytes() == bytes));
    let (acc, args) = move_plan(&txt, &sub).expect("safe move into test folder");
    node_set(client, &acc, args).expect("move uploaded file");
    store(fetch_nodes(client).expect("read after move"));
    assert_eq!(parent_of(&txt).as_deref(), Some(sub.as_str()));
    let (plan, _) = transfer::zip_of(&[sub.clone()], &tag).expect("download folder plan");
    assert_eq!(plan.files.len(), 1);
    let mut fetch = |f: &transfer::ZipFile, out: &mut dyn std::io::Write| {
        client.download_to(&f.acc, &f.blob, &f.name, &f.mime, out)
    };
    let mut zip = Vec::new();
    transfer::write_zip(&plan, &mut zip, &std::sync::atomic::AtomicBool::new(false), &mut fetch, &mut |_, _| {}).expect("stream folder ZIP");
    assert!(zip.starts_with(b"PK\x03\x04"));

    let op = delete_op(&txt).unwrap();
    let DeleteOp::Trash { trash, .. } = op else { panic!("trash a file from the user's drive") };
    let trash = trash.unwrap_or_else(|| {
        let id = create_in(client, draft, &acc, None, TRASH_NAME, None).expect("create Trash");
        cleanup.new_trash = Some(id.clone());
        id
    });
    for (item, parent) in [(&txt, &sub), (&kept_id, &folder)] {
        let batch = trash_item(client, draft, &acc, Some(trash.clone()), Some(parent), item).expect("move only the test files to Trash");
        cleanup.moved.push((item.clone(), batch));
    }
    store(fetch_nodes(client).expect("read Trash"));
    assert!(is_trashed(&txt) && is_trashed(&kept_id));
    for item in [&txt, &kept_id] {
        let (account, args) = restore_plan(item).expect("plan Undo");
        node_set(client, &account, args).expect("Undo a trash move");
    }
    store(fetch_nodes(client).expect("read restored file"));
    assert_eq!(parent_of(&txt).as_deref(), Some(sub.as_str()));
    assert_eq!(parent_of(&kept_id).as_deref(), Some(folder.as_str()));
    assert!(!is_trashed(&txt) && !is_trashed(&kept_id));

    let html = b"<h1>Preview</h1><img src='https://example.invalid/remote.png'>";
    let (blob, _) = client.upload_to(&acc, html.to_vec(), "text/html").unwrap();
    create_in(client, draft, &acc, Some(&folder), "fixture.html", Some((&blob, "text/html"))).unwrap();
    assert!(matches!(preview::load_preview(client, &acc, &blob, "text/html", preview::Kind::Html),
        preview::Shown::Doc { page, .. } if page.contains("Preview") && page.contains("img-src data:") && page.contains("script-src 'none'")));
    let (blob, _) = client.upload_to(&acc, EML.to_vec(), "message/rfc822").unwrap();
    create_in(client, draft, &acc, Some(&folder), "fixture.eml", Some((&blob, "message/rfc822"))).unwrap();
    assert!(matches!(preview::load_preview(client, &acc, &blob, "message/rfc822", preview::Kind::Eml),
        preview::Shown::Doc { page, .. } if page.contains("File preview fixture") && page.contains("Preview body.")));
    eprintln!("Files transfer, preview, Trash and Undo verified for {user}");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_files_parity() {
    check_account(&connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"), "alice");
    check_account(&connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD"), "bob");
}

#[test]
#[ignore = "requires loopback Stalwart and 24 MiB of available temporary upload quota on alice"]
fn live_large_eml() {
    let client = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    store(fetch_nodes(&client).expect("read Files capability before creating the fixture"));
    let acc = client.account_for(CAP);
    let draft = draft18();
    let tag = format!("v32-files-alice-{}", chrono::Utc::now().timestamp_millis());
    let folder = create_in(&client, draft, &acc, None, &tag, None).expect("create test folder");
    let _cleanup = Cleanup { client: &client, account: &acc, folder: folder.clone(), moved: vec![], new_trash: None, path: None };
    let mut long_message = EML.to_vec();
    // Stalwart from 1.3.2 on refuses files over FileStorage.maxSize, 25 MiB by default
    long_message.resize(24 * 1024 * 1024, b'x');
    let (blob, _) = client.upload_to(&acc, long_message, "message/rfc822").expect("upload large fixture");
    create_in(&client, draft, &acc, Some(&folder), "large-fixture.eml", Some((&blob, "message/rfc822"))).unwrap();
    let start = std::time::Instant::now();
    let shown = std::thread::scope(|threads| threads.spawn(|| {
        preview::load_preview(&client, &acc, &blob, "message/rfc822", preview::Kind::Eml)
    }).join().expect("preview worker returned"));
    assert!(matches!(shown, preview::Shown::Doc { page, cut: true, .. }
        if page.contains("Preview body.") && page.contains(preview::CUT_NOTE) && page.len() <= 2 * preview::TEXT_SHOW_BYTES));
    eprintln!("24 MiB EML with a capped payload from Email/parse completed on the worker in {:?}", start.elapsed());
}
