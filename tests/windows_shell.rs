#![cfg(windows)]

//! Exercises Windows shell events through a demo copy of mdmail, with no mail account.
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use serde_json::{json, Value};
use windows::core::{BOOL, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
    WM_NCDESTROY,
};

struct Demo(Child, Option<PathBuf>);

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        if std::thread::panicking() {
            if let Some(trace) = self.1.as_ref().and_then(|path| std::fs::read_to_string(path).ok()) {
                eprintln!("{trace}");
            }
        }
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
    start_demo_with_data(scratch, "mockups")
}

fn start_demo_with_data(scratch: Option<&Path>, data: &str) -> (Demo, BufReader<TcpStream>) {
    start_demo_with_options(scratch, data, &[])
}

fn start_demo_with_options(scratch: Option<&Path>, data: &str, options: &[(&str, &str)]) -> (Demo, BufReader<TcpStream>) {
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let mut app = Command::new(env!("CARGO_BIN_EXE_mdmail"));
    app
        .env("MDMAIL_PROFILE", format!("test-quit-{}-{port}", std::process::id()))
        .env("MDMAIL_AUTOMATION", "1")
        .env("MDMAIL_AUTOMATION_PORT", port.to_string())
        .env("MDMAIL_DEMO", data)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x08000000);
    let trace = if let Some(root) = scratch {
        app.env("APPDATA", root).env("LOCALAPPDATA", root).env("MDMAIL_SHOTS_DIR", root);
        let trace = root.join("demo-stderr.log");
        app.env("MDMAIL_DEMO_WEBVIEW_TRACE", "1").stderr(std::fs::File::create(&trace).unwrap());
        Some(trace)
    } else { None };
    app.envs(options.iter().copied());
    let mut demo = Demo(app.spawn().unwrap(), trace);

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

#[test]
fn reader_answers_and_switches_messages_during_slow_webview_startup() {
    let scratch = Scratch::new("slow-web");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "1", &[
        ("MDMAIL_WEBVIEW", "layers"),
        ("MDMAIL_DEMO_WEBVIEW_START_DELAY_MS", "6000"),
    ]);
    let state = |io: &mut BufReader<TcpStream>| -> Value {
        serde_json::from_str(&command(io, "reader")).unwrap()
    };
    assert!(command(&mut io, "open a0-inbox-m3").starts_with("ok "));
    let first = state(&mut io);
    assert_eq!(first["shown"], "ready");
    assert_eq!(first["web"]["starting"], 0, "{first}");
    assert_eq!(first["web"]["made"], false);
    assert!(command(&mut io, "open a0-inbox-m1").starts_with("ok "));
    let second = state(&mut io);
    assert_eq!(second["id"], "a0-inbox-m1");
    assert_eq!(second["shown"], "ready");
    assert_eq!(second["web"]["starting"], 0);
    let deadline = Instant::now() + Duration::from_secs(18);
    loop {
        let current = state(&mut io);
        assert_eq!(current["id"], "a0-inbox-m1");
        if current["web"]["starting"].is_null() {
            assert!(current["web"]["made"] == true || current["web"]["error"].is_string(), "{current}");
            break;
        }
        assert!(Instant::now() < deadline, "WebView2 startup never settled: {current}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("mdmail-{label}-{:016x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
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
    let scratch = Scratch::new("details");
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

const DIGEST: &str = "a0-inbox-m0";
const BANK: &str = "a0-inbox-m1";
const DELIA: &str = "a0-inbox-m2";
const HANA: &str = "a0-inbox-m6";

struct PointerDemo {
    // Drop the app before removing its throwaway profile.
    _app: Demo,
    io: BufReader<TcpStream>,
    scratch: Scratch,
}

impl PointerDemo {
    fn start() -> Self {
        let scratch = Scratch::new("pointer");
        let (app, io) = start_demo_with_data(Some(&scratch.0), "1");
        let mut test = Self { _app: app, io, scratch };
        test.send("resize 1280 800");
        test
    }

    fn send(&mut self, line: &str) {
        let answer = command(&mut self.io, line);
        assert!(answer.starts_with("ok") || answer.starts_with("tab ") || answer == "pane off", "{line}: {answer}");
    }

    fn state(&mut self, line: &str) -> Value {
        let answer = command(&mut self.io, line);
        serde_json::from_str(&answer).unwrap_or_else(|e| panic!("{line}: {e}: {answer}"))
    }

    fn has_row(&mut self, id: &str) -> bool {
        self.state("list-rows").as_array().unwrap().iter().any(|row| row["id"] == id)
    }

    fn row_coordinates(&mut self, id: &str) -> (f64, f64, f64) {
        let rows = self.state("list-rows");
        let row = rows.as_array().unwrap().iter().find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("{id} not visible: {rows}"));
        (row["x"].as_f64().unwrap(), row["y"].as_f64().unwrap(), row["h"].as_f64().unwrap())
    }

    fn avatar(&mut self, id: &str) {
        let (x, y, h) = self.row_coordinates(id);
        assert!(h >= 40.0, "the regular list has avatars");
        self.send(&format!("click {} {}", x + 36.0, y + 27.0));
    }

    fn repaint(&mut self) {
        self.send(&format!("screenshot {}", self.scratch.0.join("frame.png").display()));
    }

    fn density(&mut self, index: usize) {
        self.send("settings tab appearance");
        self.send(&format!("settings set density {index}"));
        self.send("settings close");
    }

    fn actions(&mut self, corner: Option<usize>, persistent_more: bool) {
        self.send("settings tab message_list");
        self.send(&format!("settings set hoverActionsMode {}", usize::from(corner.is_some())));
        if let Some(corner) = corner { self.send(&format!("settings set hoverActionsCorner {corner}")); }
        self.send("settings close");
        self.send(if persistent_more { "reader-pref showRowActionButton on" } else { "reader-pref showRowActionButton off" });
    }

    fn controls(&mut self) -> Value { self.state(&format!("list-controls {DELIA}")) }
}

#[test]
fn pr65_13_entry_press_never_arms_an_unpainted_row_action() {
    let mut test = PointerDemo::start();
    // The wide list exposes Delete, Archive, and Spam at every density.
    test.send("pane off");
    test.send("settings tab message_list");
    test.send("settings set hoverAction:spam on");
    test.send("settings close");
    let mut failures = Vec::new();
    for density in 0..4 {
        test.density(density);
        for corner in [None, Some(0), Some(1), Some(2), Some(3)] {
            for more in [false, true] {
                test.actions(corner, more);
                let controls = test.controls();
                for action in ["Delete", "Archive", "Spam"] {
                    let button = controls["buttons"].as_array().unwrap().iter()
                        .find(|part| part["action"] == action).unwrap_or_else(|| panic!("{action}: {controls}"));
                    let (x, y) = (button["x"].as_f64().unwrap(), button["y"].as_f64().unwrap());
                    test.send("hover 15 85");
                    test.repaint();
                    test.send(&format!("down {x} {y}"));
                    if !test.controls()["pressed"].is_null() {
                        failures.push(format!("density={density} corner={corner:?} more={more} {action}"));
                    }
                    test.send("up 15 85");
                }
            }
        }
    }
    assert!(failures.is_empty(), "entry presses armed unseen controls: {failures:?}");
}

#[test]
fn pr65_17_early_clicks_open_the_sender_and_300_ms_enables_delete() {
    let mut test = PointerDemo::start();
    test.density(0);
    test.actions(Some(1), false);
    let (x, y, h) = test.row_coordinates(DELIA);
    let (x, y) = (x + 33.0, y + h / 2.0);
    for ms in [16, 40, 299, 300] {
        test.send("hover 680 100");
        test.send("row-action-clock start");
        test.repaint();
        test.send(&format!("hover {x} {y}"));
        test.repaint();
        test.send(&format!("row-action-clock {ms}"));
        test.send(&format!("click {x} {y}"));
        if ms < 300 {
            assert!(test.has_row(DELIA), "{ms} ms: Delete was still arming");
            assert_eq!(test.state("shell")["reader_id"], DELIA, "{ms} ms: the sender opens normally");
        } else {
            assert!(!test.has_row(DELIA), "Delete is armed at 300 ms");
        }
    }
}

#[test]
fn pr65_24_star_and_read_act_immediately_without_opening_the_message() {
    let mut test = PointerDemo::start();
    test.density(3);
    test.actions(Some(1), false);
    let (row_x, row_y, _) = test.row_coordinates(DELIA);
    for ms in [0, 120, 240] {
        for (action, was_unread, expected_unread) in [("Star", true, true), ("Read", true, false), ("Read", false, true)] {
            test.send(&format!("act-row unstar {DELIA}"));
            let initial_read = if was_unread { "unread!" } else { "read!" };
            test.send(&format!("act-row {initial_read} {DELIA}"));
            let before = test.controls();
            assert_eq!(before["unread"], was_unread);
            assert_eq!(before["flagged"], false);

            let button = before["buttons"].as_array().unwrap().iter()
                .find(|part| part["action"] == action).unwrap();
            let (x, y) = (&button["x"], &button["y"]);
            test.send("hover 680 100");
            test.send("row-action-clock start");
            test.repaint();
            test.send(&format!("hover {} {}", row_x + 215.0, row_y + 48.0));
            test.repaint();
            test.send(&format!("hover {x} {y}"));
            test.send(&format!("row-action-clock {ms}"));
            test.send(&format!("click {x} {y}"));

            let after = test.controls();
            assert_eq!(after["flagged"], action == "Star", "{action} at {ms} ms");
            assert_eq!(after["unread"], expected_unread, "{action} at {ms} ms");
            let shell = test.state("shell");
            assert!(shell["reader_id"].is_null(), "{action} at {ms} ms opened the message");
            assert_eq!(shell["selected"], json!([]));
        }
    }
}

#[test]
fn pr65_16_delete_painted_for_keyboard_focus_accepts_the_first_click() {
    let mut test = PointerDemo::start();
    test.density(0);
    test.actions(Some(1), true);
    let (x, y, h) = test.row_coordinates(DELIA);
    test.send(&format!("click {} {}", x + 155.0, y + h / 2.0));
    test.send("hover 680 100");
    for _ in 0..35 {
        if test.state("shell")["focus"] == "RowActions" { break; }
        test.send("key tab");
    }
    assert_eq!(test.state("shell")["focus"], "RowActions");
    test.send("row-action-clock start");
    test.repaint();
    let controls = test.controls();
    let delete = controls["buttons"].as_array().unwrap().iter().find(|part| part["action"] == "Delete").unwrap();
    test.send(&format!("click {} {}", delete["x"], delete["y"]));
    assert!(!test.has_row(DELIA), "Delete was visibly painted for the focused row");
}

#[test]
fn pr65_15_one_check_restores_thread_expansion_details_and_scroll() {
    const THREAD: &str = "a0-inbox-m3";
    let mut test = PointerDemo::start();
    test.send("act read! a0-inbox-m4 a0-inbox-m5");
    test.send(&format!("open {THREAD}"));
    test.send("thread all");
    std::thread::sleep(Duration::from_millis(400));
    test.repaint();
    test.send("wheel 1000 400 0 2000");
    test.repaint();
    let conv = test.state("reader")["conv"].clone();
    let details = conv["cards"][0]["details"][1].as_array().expect("the first card's details link is visible");
    test.send(&format!("click {} {}", details[0], details[1]));
    test.send("wheel 1000 400 0 -380");
    test.repaint();
    test.avatar(DIGEST);
    test.repaint();
    let before = test.state("reader")["conv"].clone();
    assert_eq!(before["cards"][0]["details"][0], true);
    assert!(before["scroll"].as_f64().unwrap() > 100.0);

    test.avatar(DELIA);
    assert_eq!(test.state("shell")["reader"], "2 selected");
    test.avatar(DELIA);
    test.repaint();

    let shell = test.state("shell");
    assert_eq!(shell["reader_id"], THREAD);
    assert_eq!(shell["selected"], json!([DIGEST]));
    let after = test.state("reader")["conv"].clone();
    let cards = |conv: &Value| conv["cards"].as_array().unwrap().iter()
        .map(|card| (card["open"] == true, card["details"][0] == true)).collect::<Vec<_>>();
    assert_eq!(cards(&after), cards(&before), "expanded cards and their details should survive the summary");
    let offset_error = (after["scroll"].as_f64().unwrap() - before["scroll"].as_f64().unwrap()).abs();
    assert!(offset_error <= 1.0, "scroll before {} after {}", before["scroll"], after["scroll"]);
}

#[test]
fn pr65_7_last_uncheck_preserves_the_explicitly_unread_message() {
    let mut test = PointerDemo::start();
    test.send(&format!("open {DELIA}"));
    test.send("tool unread");
    assert_eq!(test.state("shell")["unread_selected"], true);
    let unread = test.state("reader")["inbox_unread"].clone();

    test.avatar(DIGEST);
    test.avatar(BANK);
    test.avatar(BANK);
    test.avatar(DIGEST);

    let shell = test.state("shell");
    assert_eq!(shell["selected"], json!([DELIA]));
    assert_eq!(shell["reader_id"], DELIA);
    assert_eq!(shell["unread_selected"], true, "restoring the reader must preserve the unread reminder");
    assert_eq!(test.state("reader")["inbox_unread"], unread);
    assert!(shell["mark_pending"].is_null());
}

#[test]
fn pr65_8_left_floating_delete_requires_a_painted_button() {
    let mut test = PointerDemo::start();
    for line in ["settings tab appearance", "settings set density 0", "settings close",
        "settings tab message_list", "settings set hoverActionsMode 1", "settings set hoverActionsCorner 1", "settings close"] {
        test.send(line);
    }

    let (x, y, h) = test.row_coordinates(DELIA);
    assert!(h < 40.0);
    let (x, y) = (x + 33.0, y + h / 2.0);
    test.send("hover 680 100");
    test.repaint();
    test.send(&format!("click {x} {y}"));
    assert!(test.has_row(DELIA), "the first press must not hit the newly revealed Delete button");

    test.send("row-action-clock start");
    test.send(&format!("hover {x} {y}"));
    test.repaint();
    test.send("row-action-clock 300");
    test.send(&format!("click {x} {y}"));
    assert!(!test.has_row(DELIA), "the painted Delete button must still work");
}

#[test]
fn pr65_9_replacing_the_folder_list_discards_the_saved_reader() {
    let mut test = PointerDemo::start();
    test.send(&format!("open {HANA}"));
    test.avatar(DIGEST);
    test.avatar(DELIA);
    assert_eq!(test.state("shell")["reader"], "2 selected");
    test.avatar(DELIA);
    test.send("folder a0-archive");
    test.send("folder a0-inbox");
    assert!(test.state("shell")["reader_id"].is_null());

    test.avatar(BANK);
    test.avatar(BANK);
    let shell = test.state("shell");
    assert_eq!(shell["selected"], json!([]));
    assert!(shell["reader_id"].is_null(), "a fresh check session cannot restore the previous Inbox visit");
}

#[test]
fn pr65_10_one_check_restores_the_reader_and_keeps_the_bulk_target() {
    let mut test = PointerDemo::start();
    test.send(&format!("open {HANA}"));
    test.avatar(DIGEST);
    assert_eq!(test.state("shell")["reader_id"], HANA);
    test.avatar(DELIA);
    assert_eq!(test.state("shell")["reader"], "2 selected");
    test.avatar(DELIA);

    let shell = test.state("shell");
    assert_eq!(shell["reader_id"], HANA);
    assert_eq!(shell["selected"], json!([DIGEST]));
    test.send("key e");
    assert!(!test.has_row(DIGEST), "Archive must use the remaining check");
    assert!(test.has_row(HANA), "the restored reader is not the bulk target");
}

#[test]
fn sg9_sg10_compact_sidebar_user_folder_click_and_keyboard_traversal() {
    let mut test = PointerDemo::start();
    test.send("resize 860 640");
    test.repaint();
    assert_eq!(test.state("shell")["folded"], true, "860px window auto-folds the sidebar");

    // SG-3 / SG-10: real keyboard Tab + Enter opens the folded list-title folder menu.
    for _ in 0..30 {
        if test.state("shell")["focus"] == "ListHead(Name)" { break; }
        test.send("key Tab");
    }
    assert_eq!(test.state("shell")["focus"], "ListHead(Name)");
    test.send("key Enter");
    assert_eq!(test.state("shell")["menu"], true, "Enter on folded list title opens folder menu");
    test.send("key Escape");
    assert_eq!(test.state("shell")["menu"], false);

    // SG-9: clicking a user folder (and a nested subfolder) in a temporarily opened compact sidebar
    // goes through folder_drag_event Release::Click and must fold the sidebar back.
    let click_tree_row = |test: &mut PointerDemo, target_label: &str| {
        assert_eq!(command(&mut test.io, "fold off"), "folded false");
        test.repaint();
        assert_eq!(test.state("shell")["folded"], false);
        let tree = test.state("tree");
        let row = tree.as_array().unwrap().iter()
            .find(|r| r["label"] == target_label)
            .unwrap_or_else(|| panic!("row {target_label:?} missing from tree: {tree}"));
        let x = row["x"].as_f64().unwrap() + row["w"].as_f64().unwrap() * 0.5;
        let y = row["y"].as_f64().unwrap() + row["h"].as_f64().unwrap() * 0.5;
        test.send(&format!("click {x:.1} {y:.1}"));
    };

    click_tree_row(&mut test, "Projects");
    let shell = test.state("shell");
    assert_eq!(shell["folder"], "a0-projects");
    assert_eq!(shell["folded"], true, "clicking user folder Projects must fold compact sidebar back (SG-9)");

    click_tree_row(&mut test, "Q3 report");
    let shell = test.state("shell");
    assert_eq!(shell["folder"], "a0-q3");
    assert_eq!(shell["folded"], true, "clicking nested user subfolder must fold compact sidebar back (SG-9)");

    // SG-2 / SG-10: real keyboard arrow traversal inside the temporarily opened compact sidebar
    // must keep it open; explicit Enter folds it back.
    assert_eq!(command(&mut test.io, "fold off"), "folded false");
    test.repaint();
    assert_eq!(test.state("shell")["folded"], false);
    for _ in 0..30 {
        if test.state("shell")["focus"] == "Tree" { break; }
        test.send("key Tab");
    }
    assert_eq!(test.state("shell")["focus"], "Tree");
    let before = test.state("shell")["folder"].clone();
    test.send("key Down");
    let after_down = test.state("shell");
    assert_ne!(after_down["folder"], before, "Down arrow moves to the next folder");
    assert_eq!(after_down["folded"], false, "arrow traversal must not auto-fold compact sidebar (SG-2)");
    test.send("key Enter");
    assert_eq!(test.state("shell")["folded"], true, "Enter explicitly activates and folds compact sidebar");
}

fn composer_state(io: &mut BufReader<TcpStream>) -> Value {
    let raw = command(io, "composer state");
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("composer state not json ({e}): {raw}"))
}

#[test]
fn popout_detached_send_button_works_outside_main_reader_rect() {
    let mut test = PointerDemo::start();
    // Shrink the main window so its reader rect does NOT cover the 640x640 detached window's Send button.
    test.send("resize 520 480");
    test.repaint();
    test.send("composer new");
    test.send("composer set to ada@example.com");
    test.send("composer set subject Detached send test");
    test.send("composer set body Hello from detached window");
    assert_eq!(command(&mut test.io, "composer popout"), "ok");

    let st = composer_state(&mut test.io);
    assert_eq!(st["popout"], true);
    let send = st["send_rect"].as_object().expect("detached Send button laid out");
    let sx = send["x"].as_f64().unwrap() + send["w"].as_f64().unwrap() * 0.5;
    let sy = send["y"].as_f64().unwrap() + send["h"].as_f64().unwrap() * 0.5;
    assert!(sy > 480.0, "detached Send button ({sy}) must sit outside main window height (480)");

    assert_eq!(command(&mut test.io, &format!("composer popout-click {sx:.1} {sy:.1}")), "ok");
    // Sending closes the composer (demo mode completes send immediately).
    let after = composer_state(&mut test.io);
    assert_eq!(after["open"], false, "detached Send button must send and close composer: {after}");
    assert_eq!(after["status"], "Demo: Message sent.");
}

#[test]
fn popout_close_refused_during_queued_send_and_scheduled_send_behind_autosave() {
    for scheduled in [false, true] {
        let mut test = PointerDemo::start();
        test.send("composer new");
        test.send("composer set to ada@example.com");
        test.send("composer set subject Queued send guard");
        test.send("composer set body Important message");
        assert_eq!(command(&mut test.io, "composer popout"), "ok");

        // Hold an in-flight autosave, then trigger Send (Ctrl+Enter) or Schedule behind it.
        assert_eq!(command(&mut test.io, "composer autosave-hold"), "ok");
        let expected_at = if scheduled {
            let reply = command(&mut test.io, "composer queue-schedule 1893456000000");
            assert_eq!(reply, "ok 1893456000000");
            Some(1_893_456_000_000_i64)
        } else {
            assert_eq!(command(&mut test.io, "composer popout-key Ctrl+Enter"), "ok");
            None
        };
        let st = composer_state(&mut test.io);
        assert!(st["busy"].is_string(), "queued send/schedule sets busy state: {st}");

        // Attempt to close the detached window while send/schedule is queued behind autosave:
        // must be refused so Queued::Send / Queued::Schedule is not overwritten by Queued::Save(true).
        assert_eq!(command(&mut test.io, "composer popout-close"), "ok");
        let after_close = composer_state(&mut test.io);
        assert_eq!(after_close["popout"], true, "close during queued send must not close popout");
        assert!(after_close["busy"].is_string(), "queued send busy state preserved");

        // Now finish the held autosave: the queued Send / Schedule must run and produce exactly
        // one accepted outgoing message with the expected contents and scheduled time (T1).
        assert_eq!(command(&mut test.io, "composer autosave-finish"), "ok");
        let done = composer_state(&mut test.io);
        assert_eq!(
            done["open"],
            false,
            "queued send (scheduled={scheduled}) must still execute after autosave finishes: {done}"
        );
        let outbox: Value = serde_json::from_str(&command(&mut test.io, "composer outbox")).unwrap();
        let accepted = outbox["accepted"].as_array().expect("accepted array");
        assert_eq!(accepted.len(), 1, "expected exactly one accepted send (scheduled={scheduled}): {outbox}");
        assert_eq!(outbox["drafts"], 0, "close must not have converted the send into a draft save: {outbox}");
        assert_eq!(accepted[0]["to"], "ada@example.com");
        assert_eq!(accepted[0]["subject"], "Queued send guard");
        assert!(
            accepted[0]["text"].as_str().unwrap_or("").contains("Important message"),
            "outgoing body must match: {outbox}"
        );
        let sent_line = outbox["sent"][0].as_str().unwrap_or("");
        if let Some(at) = expected_at {
            assert_eq!(accepted[0]["send_at"], at, "scheduled timestamp must be preserved: {outbox}");
            assert!(sent_line.contains(&format!("at={at}")), "sent summary missing scheduled time: {sent_line}");
        } else {
            assert!(accepted[0]["send_at"].is_null(), "immediate send must have no send_at: {outbox}");
            assert!(sent_line.contains("at=0"), "immediate send must record at=0: {sent_line}");
        }
    }
}

#[test]
fn popout_and_putback_preserve_focus_selection_undo_and_restore_origin_folder() {
    let mut test = PointerDemo::start();
    test.send(&format!("open {HANA}"));
    test.send("tool reply");
    test.send("composer focus-part body");
    test.send("composer set body Hi Hana, twenty minutes works.");
    test.send("composer insert-body  Let us confirm.");
    let body_now = composer_state(&mut test.io)["body"].as_str().unwrap().to_string();
    let start = body_now.find("twenty minutes").expect("target text in body");
    let end = start + "twenty minutes".len();
    test.send(&format!("composer select-body {start} {end}"));
    assert_eq!(composer_state(&mut test.io)["selected_text"], "twenty minutes");

    // Simulate clicking the docked Pop out button (which leaves main-window focus on CPart::PopOut).
    test.send("composer focus-part popout");
    assert_eq!(command(&mut test.io, "composer popout"), "ok");

    let st = composer_state(&mut test.io);
    assert_eq!(st["popout"], true);
    assert_eq!(st["popout_focus"], "Shell(Comp(Body))", "Pop out must restore last editable focus, not CPart::PopOut");
    assert_eq!(st["selected_text"], "twenty minutes", "selection survives real pop_out_composer");

    // Browse to another folder in the main window while the reply is popped out.
    test.send("folder a0-projects");
    assert_eq!(test.state("shell")["folder"], "a0-projects");

    // Real put_back_composer must restore originating folder + answered message, focus, selection, and undo.
    assert_eq!(command(&mut test.io, "composer putback"), "ok");
    let after = composer_state(&mut test.io);
    assert_eq!(after["popout"], false);
    assert_eq!(after["focus"], "Comp(Body)", "Put back restores editable focus");
    assert_eq!(after["selected_text"], "twenty minutes", "selection survives real put_back_composer");
    assert_eq!(test.state("shell")["reader_id"], HANA, "Put back restores answered message context");

    // Ctrl+Z still reverts the pre-move edit after both transitions.
    test.send("key Ctrl+z");
    let body_after_undo = composer_state(&mut test.io)["body"].as_str().unwrap_or("").to_string();
    assert!(!body_after_undo.contains("Let us confirm."), "undo reverted pre-move edit: {body_after_undo:?}");
}

#[test]
fn popout_autosave_runs_while_main_window_is_hidden() {
    let mut test = PointerDemo::start();
    test.send("composer new");
    test.send("composer focus-part body");
    assert_eq!(command(&mut test.io, "composer popout"), "ok");

    // Close the main window while the detached compose window stays open.
    test.send("close-window");
    let st = composer_state(&mut test.io);
    assert_eq!(st["popout"], true);
    assert_eq!(st["main_closed"], true, "main window closed while draft stays open");
    let outbox_before: Value = serde_json::from_str(&command(&mut test.io, "composer outbox")).unwrap();
    assert_eq!(outbox_before["drafts"], 0, "fresh untouched draft should not be saved yet");

    // T2: edit the detached draft through real popout input while the main window is hidden, then
    // wait for the real Timer::Autosave debounce (QUIET = 2s, TICK = 500ms) to save it.
    assert_eq!(command(&mut test.io, "composer popout-text Hidden main timer save"), "ok");
    let deadline = Instant::now() + Duration::from_secs(7);
    let mut saved = composer_state(&mut test.io);
    let mut outbox = outbox_before;
    while Instant::now() < deadline {
        saved = composer_state(&mut test.io);
        outbox = serde_json::from_str(&command(&mut test.io, "composer outbox")).unwrap();
        if outbox["drafts"].as_u64().unwrap_or(0) >= 1 && saved["draft_saved"] == true {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(
        outbox["drafts"].as_u64().unwrap_or(0) >= 1 && saved["draft_saved"] == true,
        "timer-driven autosave did not save while main window was hidden: state={saved} outbox={outbox}"
    );
    assert!(
        saved["save_note"].as_str().unwrap_or("").starts_with("Draft saved"),
        "timer-driven autosave must update save_note: {saved}"
    );
    assert_eq!(saved["main_closed"], true, "main window stays hidden during detached autosave");
}

#[test]
fn popout_failed_native_creation_keeps_composer_docked() {
    let (_demo, mut io) = start_demo_with_options(None, "mockups", &[
        ("MDMAIL_TEST_FAIL_POPOUT_NATIVE", "1"),
    ]);
    assert!(command(&mut io, "composer new").starts_with("ok"));
    let reply = command(&mut io, "composer popout");
    assert!(reply.starts_with("error "), "failed native creation must report error: {reply}");
    let st = composer_state(&mut io);
    assert_eq!(st["popout"], false, "composer must stay docked when native creation fails");
}

#[test]
fn popout_tab_accepts_recipient_suggestion_and_drop_routing_isolates_windows() {
    let mut test = PointerDemo::start();
    test.send("composer new");
    assert_eq!(command(&mut test.io, "composer popout"), "ok");

    // M5: typing a prefix in To opens suggestions; Down highlights the first match and Tab in the
    // detached window must accept it into a chip instead of jumping focus away.
    test.send("composer focus-part to");
    test.send("composer type to ha");
    assert_eq!(command(&mut test.io, "composer popout-key Down"), "ok");
    let before_tab = composer_state(&mut test.io);
    assert_eq!(before_tab["sugg_open"], true, "recipient suggestion popup open: {before_tab}");
    assert_eq!(before_tab["highlight"], 1, "Down advances highlight to second suggestion: {before_tab}");
    assert_eq!(before_tab["to_chips"], 0);

    assert_eq!(command(&mut test.io, "composer popout-key Tab"), "ok");
    let after_tab = composer_state(&mut test.io);
    assert_eq!(after_tab["to_chips"], 1, "Tab must accept the recipient suggestion in detached window: {after_tab}");
    assert_eq!(after_tab["popout_focus"], "Shell(Comp(Field(To)))", "focus stays in To after accepting suggestion");

    // With no suggestion open, Tab advances focus to the next stop.
    assert_eq!(command(&mut test.io, "composer popout-key Tab"), "ok");
    let after_next_tab = composer_state(&mut test.io);
    assert_ne!(after_next_tab["popout_focus"], "Shell(Comp(Field(To)))", "Tab traverses focus when no suggestion is open");

    // M7: detached drop refuses wrong generation, accepts valid generation, and main window reader
    // drop does NOT attach to the detached draft.
    let gen = after_next_tab["gen"].as_u64().unwrap();
    let sample = "docs/mockups/assets/team-offsite.ics";
    let wrong_gen = command(&mut test.io, &format!("composer popout-drop-gen {} {sample}", gen + 99));
    assert!(wrong_gen.starts_with("refused:"), "mismatched draft generation must be refused: {wrong_gen}");
    assert_eq!(composer_state(&mut test.io)["att_count"], 0);

    let ok_drop = command(&mut test.io, &format!("composer popout-drop {sample}"));
    assert_eq!(ok_drop, "ok");
    assert_eq!(composer_state(&mut test.io)["att_count"], 1, "valid detached drop attaches file");

    // Dropping onto the main window's reader while the draft is popped out must NOT attach to the
    // detached draft (att_count stays 1, does not become 2).
    assert_eq!(command(&mut test.io, &format!("drop-reader {sample}")), "ok");
    assert_eq!(composer_state(&mut test.io)["att_count"], 1, "main-window reader drop must not attach to detached draft");
}

#[test]
fn popout_putback_restores_message_beyond_first_page_without_stealing_focus() {
    // M4a + M4b: demo=1 has 1,800 Inbox messages (page size 50), so a0-inbox-m60 is beyond the
    // cached first page. Put back must still restore it by id without declaring it missing and
    // must keep keyboard focus in the editor when page 2 arrives and selects its row.
    let (_demo, mut io) = start_demo_with_data(None, "1");
    // Load page 2 of Inbox so a0-inbox-m60 is reachable, open it, reply, pop out.
    assert!(command(&mut io, "scroll-list 5000").starts_with("ok "));
    assert_eq!(command(&mut io, "open a0-inbox-m60"), "ok a0-inbox-m60");
    assert!(command(&mut io, "tool reply").starts_with("ok"));
    assert_eq!(command(&mut io, "composer focus-part body"), "ok");
    assert_eq!(command(&mut io, "composer popout"), "ok");

    // Browse to another folder while detached, then Put back: Inbox's cached page 1 (0..50) loads
    // synchronously without a0-inbox-m60.
    assert_eq!(command(&mut io, "folder a0-projects"), "ok");
    assert_eq!(command(&mut io, "composer putback"), "ok");

    let comp = composer_state(&mut io);
    assert_eq!(comp["popout"], false);
    assert_eq!(comp["focus"], "Comp(Body)", "Put back keeps focus in composer body");
    let shell: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
    let reader: Value = serde_json::from_str(&command(&mut io, "reader")).unwrap();
    assert_eq!(shell["folder"], "a0-inbox", "Put back restored Inbox folder");
    assert_eq!(reader["id"], "a0-inbox-m60", "answered message beyond first page restored by id: {reader}");
    let status = shell["status"].as_str().unwrap_or("");
    assert!(
        !status.contains("could not be found") && !status.contains("no longer available"),
        "existing page-2 message must not be declared missing: {status:?}"
    );

    // When page 2 is loaded, the pending composer restore selects a0-inbox-m60 in the list while
    // leaving keyboard focus in the composer body (M4b).
    assert!(command(&mut io, "scroll-list 5000").starts_with("ok "));
    let after_page: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
    let comp_after = composer_state(&mut io);
    assert_eq!(after_page["selected"], json!(["a0-inbox-m60"]), "row selected once its page lands: {after_page}");
    assert_eq!(comp_after["focus"], "Comp(Body)", "loading page must not steal focus from editor: {comp_after}");
}

#[test]
fn popout_detached_send_partial_delivery_warning_reopens_main_window() {
    // S2: with close-to-tray off and the main window closed, sending a detached draft that yields
    // a partial-delivery warning must reopen the main window to show the warning instead of exiting.
    let (mut demo, mut io) = start_demo(None);
    assert_eq!(command(&mut io, "close-to-tray off"), "ok");
    assert_eq!(command(&mut io, "composer new"), "ok");
    assert_eq!(command(&mut io, "composer set to ada@example.com"), "ok");
    assert_eq!(command(&mut io, "composer set subject Partial warning test"), "ok");
    assert_eq!(command(&mut io, "composer set body Hello"), "ok");
    assert_eq!(command(&mut io, "composer popout"), "ok");

    assert_eq!(command(&mut io, "close-window"), "ok");
    assert_eq!(composer_state(&mut io)["main_closed"], true);
    assert_eq!(
        command(&mut io, "composer send-warning Some recipients were refused: bad@example.com."),
        "ok"
    );
    assert_eq!(command(&mut io, "composer popout-key Ctrl+Enter"), "ok");

    // Process stays alive, main window is visible again, and the warning is on the status bar.
    assert!(demo.0.try_wait().unwrap().is_none(), "app must not auto-exit and drop a partial-delivery warning");
    let desk: Value = serde_json::from_str(&command(&mut io, "desk")).unwrap();
    assert_eq!(desk["hidden"], false, "main window must reopen to display delivery warning: {desk}");
    let after = composer_state(&mut io);
    assert_eq!(after["open"], false);
    assert!(
        after["status"].as_str().unwrap_or("").contains("Some recipients were refused: bad@example.com."),
        "partial-delivery warning must be shown on status: {after}"
    );
}

#[test]
fn popout_putback_leaves_check_mode_without_moving_checks_to_answered_message() {
    // M4d: checking another row while a reply is popped out and then putting the reply back must
    // leave check mode cleanly (never leaving check mode active with the answered message checked).
    let mut test = PointerDemo::start();
    test.send(&format!("open {HANA}"));
    assert!(command(&mut test.io, "tool reply").starts_with("ok"));
    test.send("composer focus-part body");
    assert_eq!(command(&mut test.io, "composer popout"), "ok");

    // Check DELIA in the main list while the reply is popped out.
    test.avatar(DELIA);
    let checked = test.state("shell");
    assert_eq!(checked["checks"], true, "checking DELIA enters check mode: {checked}");
    assert_eq!(checked["selected"], json!([DELIA]));

    // Put back: check mode must exit cleanly and selection must return to HANA without checks.
    assert_eq!(command(&mut test.io, "composer putback"), "ok");
    let after = test.state("shell");
    assert_eq!(after["checks"], false, "put-back must exit check mode instead of moving check to HANA: {after}");
    assert_eq!(after["selected"], json!([HANA]));
    assert_eq!(after["reader_id"], HANA);
    assert_eq!(composer_state(&mut test.io)["focus"], "Comp(Body)", "focus stays in docked reply");
}

#[test]
fn popout_send_partial_delivery_warning_cancels_pending_explicit_quit() {
    // S2a: if an explicit Quit is pending while a detached send is queued behind autosave and the
    // send finishes with a partial-delivery warning, the pending quit must be cancelled so the
    // warning is displayed in a visible window rather than exiting via quit_when_done().
    let (mut demo, mut io) = start_demo(None);
    assert_eq!(command(&mut io, "composer new"), "ok");
    assert_eq!(command(&mut io, "composer set to ada@example.com"), "ok");
    assert_eq!(command(&mut io, "composer set subject Quit warning test"), "ok");
    assert_eq!(command(&mut io, "composer set body Hello"), "ok");
    assert_eq!(command(&mut io, "composer popout"), "ok");

    // Queue a send behind an in-flight autosave, arm a partial-delivery warning, and trigger Quit.
    assert_eq!(command(&mut io, "composer autosave-hold"), "ok");
    assert_eq!(command(&mut io, "composer popout-key Ctrl+Enter"), "ok");
    let queued = composer_state(&mut io);
    assert_eq!(queued["open"], true, "send must be queued behind autosave: {queued}");
    assert!(queued["busy"].is_string(), "queued send sets busy: {queued}");
    assert_eq!(
        command(&mut io, "composer send-warning Some recipients were refused: bad@example.com."),
        "ok"
    );
    assert_eq!(command(&mut io, "quit-request"), "ok");
    let after_quit = composer_state(&mut io);
    assert_eq!(after_quit["open"], true, "quit must wait for queued send: {after_quit}");

    // Finish autosave so the queued send completes with the partial-delivery warning while quitting.
    assert_eq!(command(&mut io, "composer autosave-finish"), "ok");
    assert!(demo.0.try_wait().unwrap().is_none(), "pending explicit quit must be cancelled on delivery warning");
    let desk: Value = serde_json::from_str(&command(&mut io, "desk")).unwrap();
    assert_eq!(desk["hidden"], false, "main window must be visible to show delivery warning: {desk}");
    let after = composer_state(&mut io);
    assert_eq!(after["open"], false);
    assert!(
        after["status"].as_str().unwrap_or("").contains("Some recipients were refused: bad@example.com."),
        "partial-delivery warning must stay visible: {after}"
    );
}
