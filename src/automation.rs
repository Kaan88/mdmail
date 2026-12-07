//! Test automation over loopback, enabled only when MDMAIL_AUTOMATION=1 (a test profile).
//! Listens on 127.0.0.1:<MDMAIL_AUTOMATION_PORT|8792> for one command per line; each line is
//! handed to the window's UI thread (`ui::post`) and answered from there. The window's own
//! commands are in `ui::window` (`screenshot PATH`, `shell`, `fold`, `theme`, `click`, `hover`,
//! `key`, `type`, `resize`, `folder`, `account`, `menu`); the others are here:
//!   pick PATH[|PATH...]  (answer the next file-open picker with these files instead of a dialog)
//!   save PATH / savepick PATH (answer the next save-file dialog with this path)
//!   rx-banners           (the open message's reader banners as JSON)
//!   rx-import PATH / rx-find TEXT / rx-destroy ID...  (test messages; only on the test account,
//!   and only in a build with `--features automation-writes`: release builds cannot write)
//!   notes | note-activate ACTION CONTEXT   (notifications are recorded, not shown, in automation
//!                        runs; activate takes the toast-click path)
//!   cache-clear | cache  (the body cache)
//!   update-check         (run the updater's check now)
//!   tray quit            (end the process)
//!   desk | tray click|open|new|check | window close | close-to-tray on|off | new-mail [N] [dnd]
//!   | reminder           (the window's, `window::system`: tray, badge and notifications are
//!                        inert here and only logged; new-mail and reminder are the demo's)
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

thread_local! {
    static PICK: std::cell::RefCell<Option<Vec<std::path::PathBuf>>> = const { std::cell::RefCell::new(None) };
    static SAVE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Files for a file-open picker: the paths queued by the `pick` command when automation is on,
/// otherwise the native dialog.
pub fn pick_files() -> Option<Vec<std::path::PathBuf>> {
    pick_filtered_files("", &[])
}

/// A folder to upload: the first path queued by `pick` when automation is on, otherwise the native dialog.
pub fn pick_folder() -> Option<std::path::PathBuf> {
    if enabled() { return PICK.with(|p| p.borrow_mut().take()).and_then(|v| v.into_iter().next()); }
    rfd::FileDialog::new().pick_folder()
}

pub fn pick_filtered_files(filter: &str, exts: &[&str]) -> Option<Vec<std::path::PathBuf>> {
    if enabled() { return PICK.with(|p| p.borrow_mut().take()); }
    let mut d = rfd::FileDialog::new();
    if !exts.is_empty() { d = d.add_filter(filter, exts); }
    d.pick_files()
}

/// A save-as path: the one queued by the `save`/`savepick` command when automation is on
/// (none queued saves nothing, so no dialog opens), otherwise the native dialog.
pub fn save_file(name: &str, filter: &str, exts: &[&str]) -> Option<std::path::PathBuf> {
    if enabled() { return SAVE.with(|p| p.borrow_mut().take()); }
    let mut d = rfd::FileDialog::new().set_file_name(name);
    if !exts.is_empty() { d = d.add_filter(filter, exts); }
    d.save_file()
}

pub fn enabled() -> bool {
    explicitly_enabled(std::env::var("MDMAIL_AUTOMATION").ok().as_deref())
}

fn explicitly_enabled(value: Option<&str>) -> bool { value == Some("1") }

#[cfg(test)]
#[test]
fn copy_code_automation_requires_the_explicit_automation_gate() {
    for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] { assert!(!explicitly_enabled(value)); }
    assert!(explicitly_enabled(Some("1")));
}

/// How long a client waits for a command's answer before it reads "timeout".
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Starts the listener on its own thread: each line goes to the window's UI thread, which
/// answers it ("timeout" after [`ANSWER_WAIT`]); `tray quit` ends the program.
pub fn listen() {
    let port = std::env::var("MDMAIL_AUTOMATION_PORT").ok().and_then(|s| s.parse::<u16>().ok()).unwrap_or(8792);
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => { std::thread::spawn(move || serve(listener)); }
        Err(e) => eprintln!("automation: cannot listen on port {port}: {e}"),
    }
}

fn serve(listener: TcpListener) {
    for stream in listener.incoming().flatten() {
        let Ok(mut out) = stream.try_clone() else { continue };
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            if line.trim() == "tray quit" {
                // answered before the process ends
                let _ = writeln!(out, "ok");
                crate::ui::post::post(crate::ui::Msg::Quit);
                return;
            }
            let (rtx, rrx) = std::sync::mpsc::channel();
            if !crate::ui::post::post(crate::ui::Msg::Automation(line, rtx)) { return; }
            let answer = rrx.recv_timeout(ANSWER_WAIT).unwrap_or_else(|_| "timeout".into());
            if writeln!(out, "{answer}").is_err() { break; }
        }
    }
}

/// A command that is not the window's (UI thread).
pub fn command(line: &str) -> String {
    let a: Vec<_> = line.trim().splitn(2, ' ').collect();
    let args: Vec<_> = a.get(1).copied().unwrap_or("").split_whitespace().collect();
    match a[0] {
        "pick" => {
            let v: Vec<std::path::PathBuf> = a.get(1).copied().unwrap_or("").split('|').filter(|p| !p.is_empty()).map(Into::into).collect();
            PICK.with(|p| *p.borrow_mut() = Some(v));
            "ok".into()
        }
        "save" | "savepick" => {
            let p = a.get(1).copied().unwrap_or("").trim();
            SAVE.with(|s| *s.borrow_mut() = (!p.is_empty()).then(|| p.into()));
            "ok".into()
        }
        "rx-banners" => crate::reader::probe(),
        #[cfg(feature = "automation-writes")]
        "rx-import" => writes::automation_import(a.get(1).copied().unwrap_or("").trim()),
        #[cfg(feature = "automation-writes")]
        "rx-find" => writes::automation_find(a.get(1).copied().unwrap_or("").trim()),
        #[cfg(feature = "automation-writes")]
        "rx-destroy" => writes::automation_destroy(a.get(1).copied().unwrap_or("")),
        "notes" => serde_json::to_string(&crate::notify::SHOWN.lock().unwrap().iter().map(|n| serde_json::json!({
            "id": n.id, "group": n.group, "title": n.title, "body": n.body, "context": n.context,
            "actions": n.actions.iter().map(|a| a.0.clone()).collect::<Vec<_>>()})).collect::<Vec<_>>()).unwrap_or_default(),
        "note-activate" => {
            crate::notify::activate(crate::notify::Activation { action: args.first().copied().unwrap_or("open").into(), context: args.get(1).copied().unwrap_or("").into() });
            "ok".into()
        }
        "cache-clear" => { crate::bodycache::with(|c| c.clear()); crate::listcache::with(|c| c.clear()); "ok".into() }
        "cache" => crate::bodycache::with(|c| format!("bodies {} bytes {} shell false | {}", c.len(), c.bytes(), crate::listcache::with(|l| { let (h, m) = l.stats(); format!("lists {} bytes {} hits {h} misses {m}", l.len(), l.bytes()) }))),
        "update-check" => { if crate::updater::enabled() { crate::updater::check(true); "ok".into() } else { "updates are off in this profile".into() } }
        other => format!("unknown command {other}"),
    }
}

#[cfg(feature = "automation-writes")]
mod writes {
    use serde_json::json;

    /// The test account the automation channel may write to.
    pub const TEST_ACCOUNT: &str = "mail@example.org";

    fn test_client() -> Result<crate::jmap::Client, String> {
        if !super::enabled() || crate::profile::is_default(crate::profile::current()) { return Err("test profile required".into()); }
        let v = crate::oauth::remembered().ok_or("not signed in")?;
        if !v["user"].as_str().is_some_and(|u| u.eq_ignore_ascii_case(TEST_ACCOUNT)) {
            return Err(format!("refused: the remembered account is not {TEST_ACCOUNT}"));
        }
        let c = crate::restore::connect(&v)?;
        if !c.username.eq_ignore_ascii_case(TEST_ACCOUNT) { return Err(format!("refused: the active account is not {TEST_ACCOUNT}")); }
        Ok(c)
    }

    /// `rx-import PATH`: import an .eml into the test account's Inbox (Email/import, nothing sent).
    pub fn automation_import(path: &str) -> String {
        let res = (|| -> Result<String, String> {
            let c = test_client()?;
            let data = std::fs::read(path).map_err(|e| e.to_string())?;
            let (blob, _) = c.upload(data, "message/rfc822")?;
            let inbox = c.role_ids()?.get("inbox").cloned().ok_or("no inbox")?;
            let r = c.call(json!([["Email/import", {"accountId": c.account, "emails": {"m": {"blobId": blob, "mailboxIds": {inbox: true}, "keywords": {}}}}, "i"]]))?;
            let id = r[0][1]["created"]["m"]["id"].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCreated"]["m"]))?;
            Ok(id)
        })();
        match res { Ok(id) => format!("imported {id}"), Err(e) => format!("error {e}") }
    }

    /// `rx-find TEXT`: ids of the test account's messages whose subject contains TEXT (read-only).
    pub fn automation_find(text: &str) -> String {
        let res = (|| -> Result<Vec<String>, String> {
            let c = test_client()?;
            let r = c.call(json!([["Email/query", {"accountId": c.account, "filter": {"subject": text}, "limit": 50}, "q"]]))?;
            Ok(r[0][1]["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default())
        })();
        match res { Ok(v) => v.join(" "), Err(e) => format!("error {e}") }
    }

    /// `rx-destroy ID…`: delete test messages for good (test account only).
    pub fn automation_destroy(ids: &str) -> String {
        let res = (|| -> Result<usize, String> {
            let c = test_client()?;
            let ids: Vec<String> = ids.split_whitespace().map(String::from).collect();
            if ids.is_empty() { return Ok(0); }
            c.destroy(&ids)
        })();
        match res { Ok(n) => format!("destroyed {n}"), Err(e) => format!("error {e}") }
    }
}
