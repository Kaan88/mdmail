#![cfg(windows)]

//! Exercises Windows shell events through a demo copy of mdmail, with no mail account.
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows::core::{BOOL, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
    WM_NCDESTROY,
};

struct Demo(Child);

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn command(io: &mut BufReader<TcpStream>, line: &str) -> String {
    writeln!(io.get_mut(), "{line}").unwrap();
    let mut answer = String::new();
    io.read_line(&mut answer).unwrap_or_else(|e| panic!("{line}: {e}"));
    answer.trim_end().to_string()
}

fn helper_for(pid: u32) -> HWND {
    unsafe extern "system" fn find(hwnd: HWND, state: LPARAM) -> BOOL {
        // EnumWindows calls back synchronously with the pointer supplied below.
        let (pid, helper) = unsafe { &mut *(state.0 as *mut (u32, HWND)) };
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)); }
        if owner == *pid {
            let mut class = [0; 64];
            let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
            if class[..len].iter().copied().eq("Winit Thread Event Target".encode_utf16()) {
                *helper = hwnd;
                return false.into();
            }
        }
        true.into()
    }
    let mut state = (pid, HWND::default());
    unsafe { let _ = EnumWindows(Some(find), LPARAM(&mut state as *mut (u32, HWND) as isize)); }
    state.1
}

fn start_demo(scratch: Option<&Path>) -> (Demo, BufReader<TcpStream>) {
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let mut app = Command::new(env!("CARGO_BIN_EXE_mdmail"));
    app
        .env("MDMAIL_PROFILE", format!("test-quit-{}-{port}", std::process::id()))
        .env("MDMAIL_AUTOMATION", "1")
        .env("MDMAIL_AUTOMATION_PORT", port.to_string())
        .env("MDMAIL_DEMO", "mockups")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x08000000);
    if let Some(root) = scratch {
        app.env("APPDATA", root).env("LOCALAPPDATA", root).env("MDMAIL_SHOTS_DIR", root);
    }
    let mut demo = Demo(app.spawn().unwrap());

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut io = loop {
        if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) {
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            break BufReader::new(stream);
        }
        assert!(demo.0.try_wait().unwrap().is_none(), "demo quit during startup");
        assert!(Instant::now() < deadline, "demo automation port never opened");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(command(&mut io, "desk").starts_with('{'), "demo is ready");
    (demo, io)
}

fn wait_for_success(demo: &mut Demo) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = demo.0.try_wait().unwrap() {
            assert!(status.success(), "the test copy exited with {status}");
            return;
        }
        assert!(Instant::now() < deadline, "the test copy did not quit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn notification_hop_runs_after_winit_helper_loses_its_dispatcher() {
    let (mut demo, mut io) = start_demo(None);
    let helper = helper_for(demo.0.id());
    assert!(!helper.is_invalid());
    // Windows reserves DestroyWindow for the owning thread. Ask the helper's procedure to run
    // its real destruction cleanup, which drops the userdata that dispatches proxy messages.
    let sent = unsafe { SendMessageTimeoutW(helper, WM_NCDESTROY, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 3000, None) };
    assert_ne!(sent.0, 0, "winit helper never handled WM_NCDESTROY");

    // note-activate uses the same post::hop as production notification and draft-save callbacks.
    assert_eq!(command(&mut io, "note-activate open quit-test"), "ok");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if command(&mut io, "desk").contains("activated open quit-test") { break; }
        assert!(Instant::now() < deadline, "the notification hop never ran on the UI thread");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(command(&mut io, "tray quit"), "ok");
    wait_for_success(&mut demo);
}

#[test]
fn repeated_installer_quit_waits_for_the_unsaved_draft_after_a_failure() {
    let (mut demo, mut io) = start_demo(None);
    for line in [
        "composer hold-park-save on",
        "composer new",
        "composer set subject Quit regression draft",
    ] {
        assert_eq!(command(&mut io, line), "ok", "{line}");
    }
    assert_eq!(command(&mut io, "composer park"), "ok parked 1");
    assert_eq!(command(&mut io, "composer fixture-parked-upload start"), "ok");
    assert_eq!(command(&mut io, "close-to-tray off"), "ok");
    assert_eq!(command(&mut io, "window close"), "ok");
    assert_eq!(command(&mut io, "composer fixture-parked-upload fail"), "ok");
    assert!(command(&mut io, "desk").contains("upload failed"));

    let name = HSTRING::from(format!(r"Local\mdmail.Quit.{}", demo.0.id()));
    let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name) }.unwrap();
    let signalled = unsafe { SetEvent(event) };
    unsafe { CloseHandle(event).unwrap(); }
    signalled.unwrap();

    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        assert!(demo.0.try_wait().unwrap().is_none(), "the repeated quit bypassed draft saving");
        let state = command(&mut io, "desk");
        if state.contains("Saving the drafts before quitting") { break; }
        assert!(Instant::now() < deadline, "installer quit did not retry the draft save: {state}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(command(&mut io, "window close"), "ok");
    assert_eq!(command(&mut io, "composer hold-park-save off"), "ok");
    wait_for_success(&mut demo);
}

#[test]
fn conversation_shortcuts_keep_their_card_after_leaving_details_focus() {
    use serde_json::{json, Value};
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    let scratch = Scratch(std::env::temp_dir().join(format!("mdmail-details-{:016x}", getrandom::u64().unwrap())));
    std::fs::create_dir(&scratch.0).unwrap();
    let fixture = scratch.0.join("thread.json");
    let main = |id, date| json!({
        "id": id, "threadId": "details-test", "subject": "Details focus regression",
        "receivedAt": date, "keywords": {"$seen": true}, "mailboxIds": {"a0-inbox": true},
        "from": [{"name": "Sender", "email": "sender@example.test"}], "to": [{"email": "reader@example.test"}],
        "textBody": [{"partId": "1", "type": "text/plain"}], "bodyValues": {"1": {"value": "Message body"}}
    });
    let messages = [main("earlier-card", "2026-11-20T10:00:00Z"), main("latest-card", "2026-11-21T10:00:00Z")];
    std::fs::write(&fixture, serde_json::to_vec(&messages).unwrap()).unwrap();
    let (_demo, mut io) = start_demo(Some(&scratch.0));
    let state = |io: &mut BufReader<TcpStream>| -> Value {
        serde_json::from_str(&command(io, "reader")).unwrap()
    };
    let repaint = |io: &mut BufReader<TcpStream>| {
        let answer = command(io, &format!("screenshot {}", scratch.0.join("frame.png").display()));
        assert!(answer.starts_with("ok "), "{answer}");
    };

    assert_eq!(command(&mut io, "resize 1480 900"), "ok");
    assert_eq!(command(&mut io, &format!("reader-pref thread-from {}", fixture.display())), "ok");
    assert!(command(&mut io, "open 3").starts_with("ok "));
    repaint(&mut io);
    let initial = state(&mut io);
    assert_eq!(initial["conv"]["focus"], 1);
    assert_eq!(initial["conv"]["cards"][0]["id"], "earlier-card");

    for _ in 0..40 {
        if state(&mut io)["focus"] == "ReaderDetails" { break; }
        assert_eq!(command(&mut io, "key Tab"), "ok");
    }
    assert_eq!(state(&mut io)["focus"], "ReaderDetails");
    assert_eq!(command(&mut io, "key Enter"), "ok");
    repaint(&mut io);
    assert_eq!(state(&mut io)["focus"], "ReaderDetails", "activation stays on the link");
    assert_eq!(command(&mut io, "key p"), "ok");
    repaint(&mut io);
    assert_eq!(state(&mut io)["conv"]["focus"], 0);
    assert_eq!(command(&mut io, "key v"), "ok");
    assert_eq!(state(&mut io)["picker"]["ids"], json!(["earlier-card"]), "Move must target the card reached with p");
}
