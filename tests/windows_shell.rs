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
    warm_up_webview2();
    launch_demo(scratch, data, options)
}

/// WebView2's first start on a cold machine (a fresh GitHub runner: the runtime's files never
/// read since boot) takes most of the 15 s the window gives a page to start (`Timer::WebStart`),
/// and longer when several start at once. The binary's first tests (the first four by name, all
/// started together) then failed at "WebView2 did not finish starting" in two of three 0.18.0
/// runs, and took 15 to 18 s instead of a few in the runs that passed. So the binary starts one
/// page first, alone, with the time it needs (a start the window gives up on is tried again),
/// and no test's demo starts before it is done: a test's own 15 s then times the window, not a
/// cold disk. What it took is written to the test output (`stderr` itself, not captured).
fn warm_up_webview2() {
    static WARM: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    WARM.get_or_init(|| {
        let started = Instant::now();
        let deadline = started + Duration::from_secs(120);
        let mut tries = Vec::new();
        let outcome = loop {
            let begun = Instant::now();
            // a launch that fails is the test's to report, not the warm-up's
            let attempt = std::panic::catch_unwind(|| -> Value {
                let scratch = Scratch::new("warm-webview2");
                let (_demo, mut io) = launch_demo(Some(&scratch.0), "1", &[("MDMAIL_WEBVIEW", "layers")]);
                assert!(command(&mut io, "open a0-inbox-m3").starts_with("ok "));
                loop {
                    let reader: Value = serde_json::from_str(&command(&mut io, "reader")).unwrap();
                    if reader["web"]["starting"].is_null() || Instant::now() >= deadline { return reader["web"].clone(); }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            let ms = begun.elapsed().as_millis();
            match attempt {
                Ok(web) if web["made"] == true => { tries.push(format!("ready in {ms} ms")); break "ready"; }
                Ok(web) if web["error"].is_null() && web["starting"].is_null() && web["start_dropped"] == 0 => { tries.push(format!("no page started: {web}")); break "not needed"; }
                Ok(web) => tries.push(format!("not ready after {ms} ms: {}", web["error"])),
                Err(_) => tries.push(format!("the demo failed after {ms} ms")),
            }
            if Instant::now() >= deadline || tries.len() >= 5 { break "never ready"; }
        };
        let _ = writeln!(std::io::stderr(), "windows_shell: WebView2 warm-up {outcome} after {} ms ({})",
            started.elapsed().as_millis(), tries.join("; "));
    });
}

fn launch_demo(scratch: Option<&Path>, data: &str, options: &[(&str, &str)]) -> (Demo, BufReader<TcpStream>) {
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

/// An attachment previews in the Files preview over the reader (owner todo 2026-12-14): the
/// reader's page goes from view while it is up, Escape closes it and the page comes back; a PDF
/// shows in the preview's own page; opening another message closes it.
#[test]
fn an_attachment_previews_over_the_reader_and_escape_closes_it() {
    let scratch = Scratch::new("att-preview");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "1", &[("MDMAIL_WEBVIEW", "layers")]);
    let reader = |io: &mut BufReader<TcpStream>| -> Value { serde_json::from_str(&command(io, "reader")).unwrap() };
    let preview = |io: &mut BufReader<TcpStream>| -> Value {
        let answer = command(io, "files preview state");
        if answer == "closed" { Value::Null } else { serde_json::from_str(&answer).unwrap() }
    };
    // (no screenshot between polls: the window draws the changes itself, and a screenshot waits
    // for WebView2's own capture of the page, which took over the 5 s answer limit on a GitHub
    // runner, PR #140)
    let wait = |io: &mut BufReader<TcpStream>, what: &str, f: &dyn Fn(&mut BufReader<TcpStream>) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !f(io) {
            assert!(Instant::now() < deadline, "{what}: reader {} preview {}", reader(io), preview(io));
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    assert!(command(&mut io, "open a0-inbox-m3").starts_with("ok "));
    wait(&mut io, "the message's page shows", &|io| reader(io)["web"]["place"] == "Shown");

    // the picture: drawn by the preview itself, the reader's page out of view under it
    assert!(command(&mut io, "att preview 0").contains("preview lake-house.jpg"));
    wait(&mut io, "the picture shows", &|io| preview(io)["kind"] == "image");
    let p = preview(&mut io);
    assert_eq!(p["attachment"], true, "{p}");
    assert_eq!(p["name"], "lake-house.jpg");
    wait(&mut io, "the reader's page goes from view", &|io| reader(io)["web"]["place"] == "Hidden");
    keys(&mut io, &["Escape"]);
    assert!(preview(&mut io).is_null(), "Escape closes the preview");
    assert_eq!(reader(&mut io)["id"], "a0-inbox-m3", "the message stays open");
    wait(&mut io, "the reader's page comes back", &|io| reader(io)["web"]["place"] == "Shown");

    // the PDF: in the preview's own page
    assert!(command(&mut io, "att preview 1").contains("preview Q3-agenda-draft.pdf"));
    wait(&mut io, "the PDF starts in its page", &|io| { let p = preview(io); p["kind"] == "pdf" && (p["web_started"] == true || p["web_error"].is_string()) });
    let p = preview(&mut io);
    assert!(p["web_error"].is_null(), "{p}");
    keys(&mut io, &["Escape"]);
    wait(&mut io, "the PDF preview closes", &|io| preview(io).is_null());

    // opening another message closes a preview left up
    assert!(command(&mut io, "att preview 0").starts_with("ok "));
    wait(&mut io, "the picture shows again", &|io| preview(io)["kind"] == "image");
    assert!(command(&mut io, "open a0-inbox-m1").starts_with("ok "));
    wait(&mut io, "another message closes the preview", &|io| preview(io).is_null());
}

/// An attachment's preview over the reader (PR #140 review): Escape closes it even when the
/// keyboard is still in the message's page (its key comes from that page); a link in a previewed
/// page whose text names another address asks first, as the message's own do; and a message
/// marked as phishing has its attachments' links off as well as its own.
#[test]
fn an_attachment_preview_takes_escape_from_the_page_and_keeps_the_messages_link_rules() {
    let scratch = Scratch::new("att-links");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "1", &[("MDMAIL_WEBVIEW", "layers")]);
    let reader = |io: &mut BufReader<TcpStream>| -> Value { serde_json::from_str(&command(io, "reader")).unwrap() };
    let preview = |io: &mut BufReader<TcpStream>| -> Value {
        let answer = command(io, "files preview state");
        if answer == "closed" { Value::Null } else { serde_json::from_str(&answer).unwrap() }
    };
    let wait = |io: &mut BufReader<TcpStream>, what: &str, f: &dyn Fn(&mut BufReader<TcpStream>) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !f(io) {
            assert!(Instant::now() < deadline, "{what}: reader {} preview {}", reader(io), preview(io));
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let last_link = |io: &mut BufReader<TcpStream>| -> String {
        reader(io)["links"].as_array().and_then(|l| l.last()).and_then(Value::as_str).unwrap_or("").to_string()
    };

    // Escape from the message's page (the keyboard left in it) closes the preview
    assert!(command(&mut io, "open a0-inbox-m3").starts_with("ok "));
    assert!(command(&mut io, "att preview 0").contains("preview lake-house.jpg"));
    wait(&mut io, "the picture shows", &|io| preview(io)["kind"] == "image");
    assert_eq!(command(&mut io, "web-key Escape"), "ok");
    assert!(preview(&mut io).is_null(), "Escape from the message's page closes the preview");
    assert_eq!(reader(&mut io)["id"], "a0-inbox-m3", "the message stays open");

    // a page attachment's deceptive link asks first; a plain one goes (automation: no browser)
    assert!(command(&mut io, "att preview-as notes.html").contains("preview notes.html"), "an .html attachment previews");
    wait(&mut io, "the page shows", &|io| preview(io)["kind"] == "document");
    assert_eq!(preview(&mut io)["attachment"], true);
    assert_eq!(command(&mut io, "files preview web-link https://login.evil.example/ https://bank.example.com/"), "ok");
    let r = reader(&mut io);
    assert!(r["risky"].is_object(), "the deceptive link asks first: {r}");
    assert_eq!(last_link(&mut io), "asked https://login.evil.example/");
    assert_eq!(command(&mut io, "att cancel"), "ok");
    assert!(reader(&mut io)["risky"].is_null());
    assert!(preview(&mut io).is_object(), "the preview stays under the question");
    assert_eq!(command(&mut io, "files preview web-link https://plain.example/"), "ok");
    let r = reader(&mut io);
    assert!(r["risky"].is_null() && r["status"].as_str().is_some_and(|s| s.contains("browser open requested for https://plain.example/")), "{r}");
    assert_eq!(command(&mut io, "files preview close"), "ok");

    // a message marked as phishing: its attachment's links are off, deceptive or not
    assert!(command(&mut io, "open a0-inbox-m1").starts_with("ok "));
    wait(&mut io, "the phishing message opens", &|io| reader(io)["id"] == "a0-inbox-m1");
    assert!(command(&mut io, "att preview-as notes.html").contains("preview notes.html"));
    wait(&mut io, "its page shows", &|io| preview(io)["kind"] == "document");
    for (link, text) in [("https://phish.example/a", ""), ("https://phish.example/b", "https://bank.example.com/")] {
        assert_eq!(command(&mut io, &format!("files preview web-link {link} {text}")), "ok");
        let r = reader(&mut io);
        assert!(r["risky"].is_null(), "no question: the link is off: {r}");
        assert_eq!(last_link(&mut io), format!("refused {link}"), "{r}");
        assert!(r["status"].as_str().is_some_and(|s| s.contains("links of this message are turned off")), "{r}");
    }
}

/// A WebView2 start slower than `Timer::WebStart` (shortened here by
/// `MDMAIL_DEMO_WEBVIEW_START_WAIT_MS`) is not a failure (#137 review): the message shows as text,
/// the status line says the view is slow, and the page takes over when the view is ready.
#[test]
fn a_webview_start_slower_than_its_timer_still_shows_the_page_when_ready() {
    let scratch = Scratch::new("slow-web-ready");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "1", &[
        ("MDMAIL_WEBVIEW", "layers"),
        // 8 waits of 2.5 s: room for WebView2's own start under load after the 3 s delay
        ("MDMAIL_DEMO_WEBVIEW_START_DELAY_MS", "3000"),
        ("MDMAIL_DEMO_WEBVIEW_START_WAIT_MS", "2500"),
    ]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    assert!(command(&mut io, "open a0-inbox-m3").starts_with("ok "));
    let deadline = Instant::now() + Duration::from_secs(10);
    let slow = loop {
        let r = json(&mut io, "reader");
        if r["web"]["start_waits"].as_u64().unwrap() >= 1 { break r; }
        assert!(Instant::now() < deadline, "the start timer never ran out: {r}");
        std::thread::sleep(Duration::from_millis(30));
    };
    if slow["web"]["starting"].is_null() {
        // the view was ready just as the timer ran out
        assert_eq!(slow["web"]["made"], true, "{slow}");
    } else {
        assert_eq!(slow["web"]["starting"], 0, "the start goes on: {slow}");
        assert!(slow["web"]["error"].is_null(), "a slow start is not a failure: {slow}");
        assert_eq!(slow["shown"], "ready", "the message shows (as text) meanwhile: {slow}");
        let status = json(&mut io, "shell")["status"].as_str().unwrap_or("").to_string();
        assert!(status.contains("slow to start"), "{status}");
    }
    let deadline = Instant::now() + Duration::from_secs(25);
    let ready = loop {
        let r = json(&mut io, "reader");
        if r["web"]["starting"].is_null() { break r; }
        assert!(Instant::now() < deadline, "WebView2 startup never settled: {r}");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(ready["web"]["made"], true, "{ready}");
    assert!(ready["web"]["error"].is_null(), "{ready}");
    assert_eq!(ready["web"]["start_dropped"], 0, "{ready}");
    assert_eq!(ready["id"], "a0-inbox-m3");
    assert_eq!(ready["html"], true, "the open message switched to its page: {ready}");
    let status = json(&mut io, "shell")["status"].as_str().unwrap_or("").to_string();
    assert!(!status.contains("slow to start"), "the slow line goes with the view ready: {status}");
}

/// A start that never finishes is dropped, and the next message opened starts the view again;
/// only the last of those turns the HTML view off for the session.
#[test]
fn a_webview_start_that_never_finishes_is_tried_again_before_the_view_turns_off() {
    let scratch = Scratch::new("slow-web-retry");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "1", &[
        ("MDMAIL_WEBVIEW", "layers"),
        // longer than the 8 waits of 150 ms each: every start is dropped
        ("MDMAIL_DEMO_WEBVIEW_START_DELAY_MS", "12000"),
        ("MDMAIL_DEMO_WEBVIEW_START_WAIT_MS", "150"),
    ]);
    let reader = |io: &mut BufReader<TcpStream>| -> Value { serde_json::from_str(&command(io, "reader")).unwrap() };
    let settled = |io: &mut BufReader<TcpStream>| -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let r = reader(io);
            if r["web"]["starting"].is_null() { return r; }
            assert!(Instant::now() < deadline, "the start was never given up: {r}");
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    // each open starts the view again after a dropped start (for the reader or, in a
    // conversation, a card page), and nothing starts it in between
    let ids = ["a0-inbox-m1", "a0-inbox-m3"];
    let mut opens = 0;
    let r = loop {
        assert!(command(&mut io, &format!("open {}", ids[opens % 2])).starts_with("ok "));
        opens += 1;
        let r = reader(&mut io);
        assert!(!r["web"]["starting"].is_null(), "the view starts (again) with open {opens}: {r}");
        let r = settled(&mut io);
        assert_eq!(r["web"]["made"], false, "{r}");
        assert_eq!(r["shown"], "ready", "the message shows as text: {r}");
        if r["web"]["error"].is_string() { break r; }
        assert!(r["web"]["error"].is_null(), "{r}");
        assert_eq!(r["web"]["start_dropped"], opens as u64, "a dropped start leaves the view to the next open: {r}");
        // nothing starts it again before the next open
        std::thread::sleep(Duration::from_millis(400));
        let r = reader(&mut io);
        assert!(r["web"]["starting"].is_null() && r["web"]["start_dropped"] == opens as u64, "{r}");
        assert!(opens < 3, "the view never turned off: {r}");
    };
    assert!(r["web"]["error"].as_str().unwrap().contains("did not finish"), "{r}");
    assert_eq!(opens, 3, "{r}");
    assert_eq!(r["web"]["start_dropped"], 2, "two starts were dropped before the third ended it: {r}");
    let last = ids[opens % 2];
    // no further start: the text stays for the session
    assert!(command(&mut io, &format!("open {last}")).starts_with("ok "));
    let r = reader(&mut io);
    assert!(r["web"]["starting"].is_null(), "{r}");
    assert_eq!(r["web"]["made"], false, "{r}");
}

/// While WebView2 is slow to start, and after a slow start was given up, a conversation's open
/// cards show their text, not a page's loading skeleton until the next open.
#[test]
fn conversation_cards_show_their_text_while_webview2_is_slow_to_start() {
    let scratch = Scratch::new("slow-web-cards");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "1", &[
        ("MDMAIL_WEBVIEW", "layers"),
        ("MDMAIL_DEMO_WEBVIEW_START_DELAY_MS", "12000"),
        ("MDMAIL_DEMO_WEBVIEW_START_WAIT_MS", "400"),
    ]);
    let reader = |io: &mut BufReader<TcpStream>| -> Value { serde_json::from_str(&command(io, "reader")).unwrap() };
    assert!(command(&mut io, "open a0-inbox-m3").starts_with("ok "));
    assert_eq!(command(&mut io, "thread all"), "ok");
    // the open cards other than the main one (theirs are the card pages)
    let bodies = |r: &Value| -> Vec<String> {
        r["conv"]["cards"].as_array().expect("a conversation").iter()
            .filter(|c| c["open"] == true && c["main"] == false && !c["body"].is_null())
            .map(|c| c["body"].as_str().unwrap().to_string()).collect()
    };
    let settle = |io: &mut BufReader<TcpStream>, ok: &dyn Fn(&Value) -> bool, what: &str| -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let r = reader(io);
            if ok(&r) { return r; }
            assert!(Instant::now() < deadline, "{what}: {r}");
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let r = settle(&mut io, &|r| r["web"]["start_waits"].as_u64().unwrap() >= 1 && !r["web"]["starting"].is_null()
        && bodies(r).iter().all(|b| b != "loading"), "the start never became slow");
    assert!(!bodies(&r).is_empty(), "the conversation has open cards besides the main one: {r}");
    std::thread::sleep(Duration::from_millis(100));
    let r = reader(&mut io);
    if !r["web"]["starting"].is_null() {
        assert!(bodies(&r).iter().all(|b| b == "text"), "the cards show their text while the view is slow: {r}");
    }
    let r = settle(&mut io, &|r| r["web"]["start_dropped"] == 1, "the start was never given up");
    std::thread::sleep(Duration::from_millis(300));
    let r2 = reader(&mut io);
    assert!(r2["web"]["starting"].is_null(), "nothing starts the view before the next open: {r2} (was {r})");
    assert!(bodies(&r2).iter().all(|b| b == "text"), "the cards show their text after the start was given up: {r2}");
    assert!(r2["web"]["error"].is_null(), "{r2}");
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

/// Switching between messages whose bodies are cached (c18-switch-speed): one whose page is made
/// out of view waits for it while the message before stays, header and page, and a message the
/// view keeps swaps its page back in. No frame drawn in between shows a message still loading (its
/// header over an empty body) or its page held out of view (the reader's bare ground).
#[test]
fn switching_between_cached_messages_never_draws_an_empty_body() {
    let scratch = Scratch::new("switch-speed");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "mockups-html", &[("MDMAIL_WEBVIEW", "layers")]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    // three single messages of the demo's Inbox, each with its own HTML body
    let ids = ["a0-inbox-m2", "a0-inbox-m3", "a0-inbox-m4"];
    for (i, id) in ids.iter().enumerate() {
        let file = scratch.0.join(format!("m{i}.json"));
        let body = format!("<div style='font:20px serif;padding:20px;background:#fff'>Message {i}<p>{}</p></div>", "Some text of the message. ".repeat(40));
        std::fs::write(&file, json!({"subject": format!("Switch {i}"), "from": [{"name": "Sender", "email": "s@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}], "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": body}}, "attachments": []}).to_string()).unwrap();
        assert_eq!(command(&mut io, &format!("reader-pref body-for {id} {}", file.display())), "ok");
    }
    // the open message shown, its page on screen (`switch-state` ends no wait)
    let settled = |io: &mut BufReader<TcpStream>, id: &str| -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let s = json(io, "switch-state");
            if s["pending"].is_null() && s["open"] == id && s["shown"] == "ready" && s["seq"] == s["revealed"] && s["page_on"] == id && s["held"] == false { return s; }
            assert!(Instant::now() < deadline, "{id} never settled: {s}");
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    // each opened once (the first while the view starts: its page is made before the view can keep it)
    for id in ids {
        assert!(command(&mut io, &format!("open {id}")).starts_with("ok "));
        settled(&mut io, id);
    }
    // watched from here: a kept page swapped back in, a page made while the message before stays,
    // and a kept page again
    let before = json(&mut io, "switch-state watch");
    for id in [ids[1], ids[0], ids[2]] {
        assert!(command(&mut io, &format!("open {id}")).starts_with("ok "));
        settled(&mut io, id);
    }
    let s = json(&mut io, "switch-state");
    let frames = s["frames"].as_array().expect("frames watched");
    assert!(frames.len() >= 3, "{s}");
    let count = |k: &str| s[k].as_u64().unwrap() - before[k].as_u64().unwrap();
    // the second and third messages' pages were kept and swap back in; the first one's page is
    // made ahead (as the open one's neighbour) or made while the message before stays
    assert!(count("swaps") >= 2, "{s}");
    assert_eq!(count("swaps") + count("waited"), 3, "every open was from the cache and waited for its page: {s}");
    assert_eq!(count("went_on"), 0, "no open went on without its page: {s}");
    assert_eq!(count("watchdog"), 0, "no switch waited for the watch (`FRONT_WAIT_MAX`): {s}");
    // (`open` / `page_on` are the window's own record of what it shows, not the composed pixels:
    // `tools/flicker/switch_speed.py` checks those)
    for f in frames {
        assert_eq!(f["shown"], true, "a frame with a message still loading: {f} in {s}");
        assert_eq!(f["held"], false, "a frame with the page held out of view: {f} in {s}");
        // the header and the page are of one message in every frame
        assert_eq!(f["open"], f["page_on"], "a frame with one message's header over another's page: {f} in {s}");
        // while an open waits, the message before is the one on screen
        if !f["pending"].is_null() { assert_ne!(f["open"], f["pending"], "{f}"); }
    }
    assert!(s["kept"].as_u64().unwrap() >= 2, "the two messages left are kept: {s}");
}

/// The pages the view keeps go (the one on screen stays), so the next open of another message
/// waits for its page, held back by `MDMAIL_DEMO_PREP_DELAY_MS` (which also makes none ahead):
/// a test sees the wait itself, never a page laid out by an earlier step.
fn forget_pages(io: &mut BufReader<TcpStream>) {
    let s: Value = serde_json::from_str(&command(io, "switch-state forget")).unwrap();
    assert!(s["pending"].is_null(), "nothing waits while the pages are forgotten: {s}");
}

/// Message `id` made unread (the demo's own messages are read), checked: a test of a read mark
/// that never happens needs a message that is not read already.
fn make_unread(io: &mut BufReader<TcpStream>, id: &str) {
    assert!(command(io, &format!("act unread! {id}")).starts_with("ok"), "unread {id}");
    assert_ne!(read_mark(io, id), Value::Bool(true), "precondition: {id} is unread");
}

/// Message `id`'s `$seen` keyword (Null: not read).
fn read_mark(io: &mut BufReader<TcpStream>, id: &str) -> Value {
    let k: Value = serde_json::from_str(&command(io, &format!("keywords {id}"))).unwrap();
    k["$seen"].clone()
}

/// Waits until message `id` is read (the positive control: its open does mark it read).
fn wait_read(io: &mut BufReader<TcpStream>, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while read_mark(io, id) != Value::Bool(true) {
        assert!(Instant::now() < deadline, "{id} opened, never marked read");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A message whose page is still being made out of view (the demo's `MDMAIL_DEMO_PREP_DELAY_MS`
/// holds its report back): the selection going back to the message on screen gives it up (it
/// never opens, is never marked read), and a theme change opens it with its page made afresh in
/// the new colours, never the one made in the old.
#[test]
fn a_waiting_open_gives_way_to_the_selection_and_to_a_theme_change() {
    let scratch = Scratch::new("switch-wait");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "mockups-html", &[("MDMAIL_WEBVIEW", "layers"), ("MDMAIL_DEMO_PREP_DELAY_MS", "1500")]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    let ids = ["a0-inbox-m2", "a0-inbox-m3", "a0-inbox-m4"];
    for (i, id) in ids.iter().enumerate() {
        let file = scratch.0.join(format!("w{i}.json"));
        let body = format!("<div style='font:20px serif;padding:20px'>Waiting {i}</div>");
        std::fs::write(&file, json!({"subject": format!("Wait {i}"), "from": [{"name": "Sender", "email": "s@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}], "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": body}}, "attachments": []}).to_string()).unwrap();
        assert_eq!(command(&mut io, &format!("reader-pref body-for {id} {}", file.display())), "ok");
    }
    let settled = |io: &mut BufReader<TcpStream>, id: &str| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let s = json(io, "switch-state");
            if s["pending"].is_null() && s["open"] == id && s["shown"] == "ready" && s["seq"] == s["revealed"] && s["page_on"] == id { return; }
            assert!(Instant::now() < deadline, "{id} never settled: {s}");
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    make_unread(&mut io, ids[2]);
    for id in &ids[..2] {
        assert!(command(&mut io, &format!("open {id}")).starts_with("ok "));
        settled(&mut io, id);
    }
    // the third waits for its page; the selection goes back to the second, on screen
    forget_pages(&mut io);
    assert!(command(&mut io, "select 4").starts_with("ok "));
    let s = json(&mut io, "switch-state");
    assert_eq!(s["pending"], ids[2], "it waits for its page: {s}");
    assert_eq!(s["open"], ids[1], "the message before stays: {s}");
    assert!(command(&mut io, "select 3").starts_with("ok "));
    let s = json(&mut io, "switch-state");
    assert!(s["pending"].is_null(), "given up when the selection went back: {s}");
    std::thread::sleep(Duration::from_millis(2200));
    let s = json(&mut io, "switch-state");
    assert_eq!(s["open"], ids[1], "the given-up message never opened: {s}");
    assert_ne!(read_mark(&mut io, ids[2]), Value::Bool(true), "nor was it marked read");
    // waiting again, then the theme changes: it opens now, its page made in the new colours
    forget_pages(&mut io);
    assert!(command(&mut io, "select 4").starts_with("ok "));
    assert_eq!(json(&mut io, "switch-state")["pending"], ids[2]);
    let before = json(&mut io, "switch-state");
    command(&mut io, "theme dark");
    let s = json(&mut io, "switch-state");
    assert!(s["pending"].is_null(), "{s}");
    assert_eq!(s["open"], ids[2], "{s}");
    settled(&mut io, ids[2]);
    let after = json(&mut io, "switch-state");
    assert_eq!(after["swaps"], before["swaps"], "the page made in the old colours never showed: {after}");
    // the positive control: opened, it is marked read
    wait_read(&mut io, ids[2]);
}

/// A message waiting for its page (held back by `MDMAIL_DEMO_PREP_DELAY_MS`) never opens once the
/// window no longer asks for it, nor half made: the list moving on by the keyboard, typed text (a
/// key's text), Escape, and a reply opened over the reader. It is never marked read either.
#[test]
fn a_waiting_open_never_opens_unwanted_or_half_made() {
    let scratch = Scratch::new("switch-unwanted");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "mockups-html", &[("MDMAIL_WEBVIEW", "layers"), ("MDMAIL_DEMO_PREP_DELAY_MS", "1200")]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    let ids = ["a0-inbox-m2", "a0-inbox-m3", "a0-inbox-m4"];
    for (i, id) in ids.iter().enumerate() {
        let file = scratch.0.join(format!("u{i}.json"));
        let body = format!("<div style='font:20px serif;padding:20px'>Unwanted {i}</div>");
        std::fs::write(&file, json!({"subject": format!("Unwanted {i}"), "from": [{"name": "Sender", "email": "s@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}], "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": body}}, "attachments": []}).to_string()).unwrap();
        assert_eq!(command(&mut io, &format!("reader-pref body-for {id} {}", file.display())), "ok");
    }
    let settled = |io: &mut BufReader<TcpStream>, id: &str| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let s = json(io, "switch-state");
            if s["pending"].is_null() && s["open"] == id && s["shown"] == "ready" && s["seq"] == s["revealed"] && s["page_on"] == id && s["frozen"] == false { return; }
            assert!(Instant::now() < deadline, "{id} never settled: {s}");
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    make_unread(&mut io, ids[2]);
    for id in &ids[..2] {
        assert!(command(&mut io, &format!("open {id}")).starts_with("ok "));
        settled(&mut io, id);
    }
    // typed text (a key's text: `j` in the reader) is no command: the waiting open stays waiting
    forget_pages(&mut io);
    assert!(command(&mut io, "select 4").starts_with("ok "));
    assert_eq!(json(&mut io, "switch-state")["pending"], ids[2]);
    command(&mut io, "type j");
    let s = json(&mut io, "switch-state");
    assert_eq!(s["open"], ids[1], "typed text did not open it half made: {s}");
    // Escape leaves rather than acts (in the list it clears the selection): the waiting message is
    // given up, never opened half made
    command(&mut io, "key Escape");
    let s = json(&mut io, "switch-state");
    assert!(s["pending"].is_null(), "{s}");
    assert_ne!(s["open"], ids[2], "Escape did not open it half made: {s}");
    // a reply opened over the reader: the waiting message is no longer wanted, it never opens
    command(&mut io, "select 3");
    settled(&mut io, ids[1]);
    forget_pages(&mut io);
    command(&mut io, "select 4");
    assert_eq!(json(&mut io, "switch-state")["pending"], ids[2]);
    assert!(command(&mut io, "compose reply").starts_with("ok"));
    std::thread::sleep(Duration::from_millis(2000));
    let s = json(&mut io, "switch-state");
    assert!(s["pending"].is_null(), "{s}");
    assert_ne!(s["open"], ids[2], "it never opened behind the composer: {s}");
    assert_eq!(s["frozen"], false, "{s}");
    assert_ne!(read_mark(&mut io, ids[2]), Value::Bool(true), "nor was it marked read");
}

/// While a message waits for its page (held back by `MDMAIL_DEMO_PREP_DELAY_MS`), the keyboard
/// moves the list on (Down) and clicks go A -> B -> C: the message on screen at the end is the one
/// selected last, and the ones passed over never open, are never marked read, and their page
/// arriving late changes nothing.
#[test]
fn a_waiting_open_passed_over_by_the_keyboard_or_clicks_never_opens() {
    let scratch = Scratch::new("switch-passed");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "mockups-html", &[("MDMAIL_WEBVIEW", "layers"), ("MDMAIL_DEMO_PREP_DELAY_MS", "800")]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    let ids = ["a0-inbox-m2", "a0-inbox-m3", "a0-inbox-m4"];
    for (i, id) in ids.iter().enumerate() {
        let file = scratch.0.join(format!("p{i}.json"));
        let body = format!("<div style='font:20px serif;padding:20px'>Passed {i}</div>");
        std::fs::write(&file, json!({"subject": format!("Passed {i}"), "from": [{"name": "Sender", "email": "s@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}], "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": body}}, "attachments": []}).to_string()).unwrap();
        assert_eq!(command(&mut io, &format!("reader-pref body-for {id} {}", file.display())), "ok");
    }
    let settled = |io: &mut BufReader<TcpStream>, id: &str| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let s = json(io, "switch-state");
            if s["pending"].is_null() && s["open"] == id && s["shown"] == "ready" && s["seq"] == s["revealed"] && s["page_on"] == id && s["frozen"] == false { return; }
            assert!(Instant::now() < deadline, "{id} never settled: {s}");
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    make_unread(&mut io, ids[1]);
    assert!(command(&mut io, &format!("open {}", ids[0])).starts_with("ok "));
    settled(&mut io, ids[0]);
    // m3 waits for its page; Down moves the list to m4 before m3's page is laid out
    forget_pages(&mut io);
    assert!(command(&mut io, "select 3").starts_with("ok "));
    assert_eq!(json(&mut io, "switch-state")["pending"], ids[1]);
    command(&mut io, "key Down");
    settled(&mut io, ids[2]);
    std::thread::sleep(Duration::from_millis(1200));
    let s = json(&mut io, "switch-state");
    assert_eq!(s["open"], ids[2], "the row selected last is the one on screen: {s}");
    assert!(s["pending"].is_null(), "{s}");
    assert_ne!(read_mark(&mut io, ids[1]), Value::Bool(true), "the message passed over was never marked read");
    // clicks A -> B -> C while B waits: C opens, B never does
    forget_pages(&mut io);
    assert!(command(&mut io, "select 3").starts_with("ok "));
    assert!(command(&mut io, "select 2").starts_with("ok "));
    settled(&mut io, ids[0]);
    std::thread::sleep(Duration::from_millis(1200));
    let s = json(&mut io, "switch-state");
    assert_eq!(s["open"], ids[0], "{s}");
    assert_ne!(read_mark(&mut io, ids[1]), Value::Bool(true), "B was passed over: never marked read");
    // the positive control: B opened is marked read
    assert!(command(&mut io, "select 3").starts_with("ok "));
    settled(&mut io, ids[1]);
    wait_read(&mut io, ids[1]);
}

/// j and k in the reader while a message waits for its page count from the waiting message: j j
/// goes two messages on, k k two back, and the message passed over is never opened or marked read.
#[test]
fn reader_j_and_k_count_from_the_waiting_message() {
    let scratch = Scratch::new("switch-jk");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "mockups-html", &[("MDMAIL_WEBVIEW", "layers"), ("MDMAIL_DEMO_PREP_DELAY_MS", "800")]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    let ids = ["a0-inbox-m2", "a0-inbox-m3", "a0-inbox-m4"];
    for (i, id) in ids.iter().enumerate() {
        let file = scratch.0.join(format!("k{i}.json"));
        let body = format!("<div style='font:20px serif;padding:20px'>Keys {i}</div>");
        std::fs::write(&file, json!({"subject": format!("Keys {i}"), "from": [{"name": "Sender", "email": "s@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}], "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": body}}, "attachments": []}).to_string()).unwrap();
        assert_eq!(command(&mut io, &format!("reader-pref body-for {id} {}", file.display())), "ok");
    }
    let settled = |io: &mut BufReader<TcpStream>, id: &str| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let s = json(io, "switch-state");
            if s["pending"].is_null() && s["open"] == id && s["shown"] == "ready" && s["seq"] == s["revealed"] && s["page_on"] == id && s["frozen"] == false { return; }
            assert!(Instant::now() < deadline, "{id} never settled: {s}");
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    make_unread(&mut io, ids[1]);
    assert!(command(&mut io, &format!("open {}", ids[0])).starts_with("ok "));
    settled(&mut io, ids[0]);
    // the keyboard in the reader (F6 moves it from pane to pane)
    // (the reader's pane: its page, its toolbar or its details; j and k act the same in each)
    let in_reader = |io: &mut BufReader<TcpStream>| json(io, "shell")["focus"].as_str().is_some_and(|f| f.starts_with("Reader"));
    for _ in 0..8 {
        if in_reader(&mut io) { break; }
        command(&mut io, "key F6");
    }
    assert!(in_reader(&mut io), "the reader has the keyboard: {}", json(&mut io, "shell")["focus"]);
    // j j: the first j waits for m3's page, the second goes on from m3 to m4
    forget_pages(&mut io);
    command(&mut io, "key j");
    assert_eq!(json(&mut io, "switch-state")["pending"], ids[1], "m3 waits for its page");
    command(&mut io, "key j");
    settled(&mut io, ids[2]);
    std::thread::sleep(Duration::from_millis(1200));
    let s = json(&mut io, "switch-state");
    assert_eq!(s["open"], ids[2], "j j went two messages on: {s}");
    assert_ne!(read_mark(&mut io, ids[1]), Value::Bool(true), "m3, passed over, was never marked read");
    // k k: back two, to m2
    forget_pages(&mut io);
    command(&mut io, "key k");
    assert_eq!(json(&mut io, "switch-state")["pending"], ids[1], "m3 waits for its page again");
    command(&mut io, "key k");
    settled(&mut io, ids[0]);
    std::thread::sleep(Duration::from_millis(1200));
    let s = json(&mut io, "switch-state");
    assert_eq!(s["open"], ids[0], "k k went two messages back: {s}");
    assert_ne!(read_mark(&mut io, ids[1]), Value::Bool(true), "m3 was never marked read");
}

/// An unread message waiting for its page (held back by `MDMAIL_DEMO_PREP_DELAY_MS`): the two
/// keys of a go-to shortcut (`g s`: Starred) go to the folder and never open it first (`s` alone
/// would star it), and `u` (Mark unread) opens it and leaves it unread: no automatic mark follows.
#[test]
fn a_waiting_unread_message_is_not_marked_by_go_to_keys_nor_after_u() {
    let scratch = Scratch::new("switch-keys");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "mockups-html", &[("MDMAIL_WEBVIEW", "layers"), ("MDMAIL_DEMO_PREP_DELAY_MS", "1200")]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    let ids = ["a0-inbox-m2", "a0-inbox-m3", "a0-inbox-m4"];
    for (i, id) in ids.iter().enumerate() {
        let file = scratch.0.join(format!("g{i}.json"));
        let body = format!("<div style='font:20px serif;padding:20px'>Go {i}</div>");
        std::fs::write(&file, json!({"subject": format!("Go {i}"), "from": [{"name": "Sender", "email": "s@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}], "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": body}}, "attachments": []}).to_string()).unwrap();
        assert_eq!(command(&mut io, &format!("reader-pref body-for {id} {}", file.display())), "ok");
    }
    let settled = |io: &mut BufReader<TcpStream>, id: &str| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let s = json(io, "switch-state");
            if s["pending"].is_null() && s["open"] == id && s["shown"] == "ready" && s["seq"] == s["revealed"] && s["page_on"] == id && s["frozen"] == false { return; }
            assert!(Instant::now() < deadline, "{id} never settled: {s}");
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    make_unread(&mut io, ids[1]);
    assert!(command(&mut io, &format!("open {}", ids[0])).starts_with("ok "));
    settled(&mut io, ids[0]);
    let starred = |io: &mut BufReader<TcpStream>| json(io, &format!("keywords {}", ids[1]))["$flagged"].clone();
    let star_before = starred(&mut io);
    // g s while m3 waits: Starred opens, m3 is neither opened nor starred nor marked read
    forget_pages(&mut io);
    assert!(command(&mut io, "select 3").starts_with("ok "));
    let before = json(&mut io, "switch-state");
    assert_eq!(before["pending"], ids[1]);
    command(&mut io, "key g");
    command(&mut io, "key s");
    // (a waiting open opened by a key counts as one that went on without its page)
    let s = json(&mut io, "switch-state");
    assert_eq!(s["went_on"], before["went_on"], "neither key opened the waiting message: {s}");
    std::thread::sleep(Duration::from_millis(1800));
    let s = json(&mut io, "switch-state");
    assert_ne!(s["open"], ids[1], "the go-to keys never opened it: {s}");
    // (the message's keywords are read from the Inbox's list: back there first)
    command(&mut io, "key g");
    command(&mut io, "key i");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !command(&mut io, &format!("keywords {}", ids[1])).starts_with('{') {
        assert!(Instant::now() < deadline, "the Inbox never came back");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(starred(&mut io), star_before, "`s` as the second key of `g s` did not star it");
    // u while m3 waits opens it and leaves it unread (the Inbox may have opened m3 again as its
    // selection: unread again first)
    assert!(command(&mut io, &format!("open {}", ids[0])).starts_with("ok "));
    settled(&mut io, ids[0]);
    make_unread(&mut io, ids[1]);
    forget_pages(&mut io);
    assert!(command(&mut io, "select 3").starts_with("ok "));
    assert_eq!(json(&mut io, "switch-state")["pending"], ids[1]);
    command(&mut io, "key u");
    settled(&mut io, ids[1]);
    std::thread::sleep(Duration::from_millis(1500));
    assert_ne!(read_mark(&mut io, ids[1]), Value::Bool(true), "marked unread by hand: no automatic mark followed");
}

/// The switch under Servo (the servo-reader gate, with `MDMAIL_SERVO_LIBRARY`): kept and waiting
/// opens show no frame with a message still loading or its page held, the header and page are of
/// one message in every frame the window draws (the window's bookkeeping, not the composed
/// pixels: `tools/flicker/switch_speed.py` checks those), and nothing stays held back after.
/// Without the engine library (the default build's run) there is nothing to check.
#[test]
fn switching_under_servo_never_draws_an_empty_body_nor_stays_held() {
    // (runs whenever the engine is built in and its library named: a library that cannot load
    // then fails the test, `servo` below must be "running"; skipped only without either)
    if !cfg!(feature = "servo-reader") || std::env::var_os("MDMAIL_SERVO_LIBRARY").is_none() {
        eprintln!("switching_under_servo: skipped (no servo-reader build or no MDMAIL_SERVO_LIBRARY)");
        return;
    }
    let scratch = Scratch::new("switch-servo");
    let (_demo, mut io) = start_demo_with_options(Some(&scratch.0), "mockups-html", &[("MDMAIL_WEBVIEW", "servo")]);
    let json = |io: &mut BufReader<TcpStream>, line: &str| -> Value { serde_json::from_str(&command(io, line)).unwrap() };
    let ids = ["a0-inbox-m2", "a0-inbox-m3", "a0-inbox-m4"];
    for (i, id) in ids.iter().enumerate() {
        let file = scratch.0.join(format!("s{i}.json"));
        let body = format!("<div style='font:20px serif;padding:20px;background:#fff'>Servo {i}<p>{}</p></div>", "Text of the message. ".repeat(30));
        std::fs::write(&file, json!({"subject": format!("Servo {i}"), "from": [{"name": "Sender", "email": "s@example.org"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}], "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": body}}, "attachments": []}).to_string()).unwrap();
        assert_eq!(command(&mut io, &format!("reader-pref body-for {id} {}", file.display())), "ok");
    }
    let settled = |io: &mut BufReader<TcpStream>, id: &str| -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let s = json(io, "switch-state");
            if s["pending"].is_null() && s["open"] == id && s["shown"] == "ready" && s["seq"] == s["revealed"] && s["page_on"] == id && s["held"] == false { return s; }
            assert!(Instant::now() < deadline, "{id} never settled: {s}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    for id in ids {
        assert!(command(&mut io, &format!("open {id}")).starts_with("ok "));
        settled(&mut io, id);
    }
    let servo = json(&mut io, "reader")["web"]["layers"]["servo"].clone();
    assert_eq!(servo, "running", "the Servo engine runs for this test");
    json(&mut io, "switch-state watch");
    for id in [ids[1], ids[0], ids[2], ids[1]] {
        assert!(command(&mut io, &format!("open {id}")).starts_with("ok "));
        settled(&mut io, id);
    }
    std::thread::sleep(Duration::from_millis(600));
    let s = json(&mut io, "switch-state");
    for f in s["frames"].as_array().expect("frames") {
        assert_eq!(f["shown"], true, "{f} in {s}");
        assert_eq!(f["held"], false, "{f} in {s}");
        assert_eq!(f["open"], f["page_on"], "{f} in {s}");
    }
    assert_eq!(s["frozen"], false, "nothing stays held back: {s}");
    assert_eq!(s["watchdog"], 0, "no switch waited for the watch: every page's frame came: {s}");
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
            // The next sample takes a whole-window screenshot, including the reader's
            // async WebView2 preview. Finish this open before starting the next clock.
            // The click and its immediate assertions above must not wait for the page.
            wait_until(Duration::from_secs(15), "reader ready before the next hover", || {
                let r = test.state("reader");
                let web = &r["web"];
                assert_eq!(r["id"], DELIA);
                (r["shown"] == "ready" && web["starting"].is_null()
                    && (r["html"] == false || (web["waiting"] == false && web["seq"] == web["revealed"])))
                    .then_some(())
            });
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

fn center(rect: &Value) -> (f64, f64) {
    let value = |key: &str| rect[key].as_f64().unwrap_or_else(|| panic!("missing {key} in {rect}"));
    (value("x") + value("w") / 2.0, value("y") + value("h") / 2.0)
}

fn click_composer_control(test: &mut PointerDemo, part: &str, detached: bool) {
    let state = composer_state(&mut test.io);
    let rect = &state["layout"]["controls"][part];
    assert!(!rect.is_null(), "missing {part}: {state}");
    let (x, y) = center(rect);
    let click = if detached { "composer popout-click" } else { "click" };
    test.send(&format!("{click} {x} {y}"));
}

#[test]
fn compact_composer_keeps_validation_files_and_actions_available_across_resize() {
    let mut test = PointerDemo::start();
    test.send("resize 520 480");
    test.send("composer new");
    test.send("composer set subject Quarterly planning");
    test.send("composer set body Meeting confirmed.");
    test.send("key Ctrl+Shift+B");
    for i in 0..10 { test.send(&format!("composer attachdemo planning-agenda-{i}.pdf 410")); }
    test.send("composer save");
    test.repaint();
    click_composer_control(&mut test, "Send", false);
    test.repaint();
    let small = composer_state(&mut test.io);
    let layout = &small["layout"];
    assert_eq!(layout["compact"], true);
    assert_eq!(layout["folder_strip_width"], 0.0);
    assert_eq!(small["focus"], "Comp(Field(To))");
    assert_eq!(small["recipient_error"], "Add at least one recipient.");
    assert!(!layout["recipient_message"].is_null() && !layout["save_note"].is_null(), "{small}");
    assert!(layout["controls"]["Field(Cc)"].is_null() && !layout["controls"]["Field(Bcc)"].is_null());
    assert!(layout["controls"]["Schedule"].is_null() && !layout["controls"]["Close"].is_null());
    let body = layout["body"].clone();
    let (x, y) = center(&layout["attachment_view"]);
    test.send(&format!("wheel {x} {y} 0 -800"));
    test.repaint();
    click_composer_control(&mut test, "AttRemove(9)", false);
    test.repaint();
    assert_eq!(composer_state(&mut test.io)["att_count"], 9);
    assert_eq!(composer_state(&mut test.io)["layout"]["body"], body);

    click_composer_control(&mut test, "More", false);
    test.repaint();
    let before = composer_state(&mut test.io);
    for label in ["Send later", "Request read receipt", "Delivery notification", "Templates", "Pop out", "Proofread spelling", "High priority", "Low priority", "Attach from Files", "Discard the draft"] {
        assert!(before["layout"]["menu_rows"].as_array().unwrap().contains(&json!(label)), "{label}: {before}");
    }
    test.send("key Down");
    test.send("key Down");
    test.send("key Enter");
    if test.state("shell")["menu"] == true { test.send("key Escape"); }
    assert_eq!(composer_state(&mut test.io)["delivery"]["read_receipt"], true);
    click_composer_control(&mut test, "FormatMore", false);
    test.send("key Down");
    test.send("key Enter");
    assert_eq!(composer_state(&mut test.io)["formatting"]["strike"], true);
    test.send("resize 800 570");
    test.repaint();
    let wide = composer_state(&mut test.io);
    assert_eq!(wide["layout"]["compact"], false);
    assert!(wide["layout"]["folder_strip_width"].as_f64().unwrap() > 0.0);
    assert!(!wide["layout"]["controls"]["Options"].is_null());
    assert_eq!(wide["delivery"]["read_receipt"], true);
    assert_eq!(wide["recipient_error"], "Add at least one recipient.");
    assert_eq!(wide["att_count"], 9);
    test.send("composer focus-part to");
    test.send("type Ada");
    assert!(composer_state(&mut test.io)["recipient_error"].is_null());

    test.send("resize 520 480");
    test.repaint();
    test.send("click 26 70");
    assert_eq!(test.state("shell")["menu"], true, "the rail Mail icon opens the folder menu");
    test.send("key Escape");
    click_composer_control(&mut test, "Close", false);
    test.repaint();
    assert_eq!(composer_state(&mut test.io)["open"], false);
}

#[test]
fn detached_compact_composer_at_minimum_size_keeps_send_note_and_more() {
    let scratch = Scratch::new("compact-detached");
    let profile = "test-compact-detached";
    let config = scratch.0.join("mdmail").join("profiles").join(profile);
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("shell.json"), r#"{"composeWindow":{"x":20,"y":20,"w":520,"h":480}}"#).unwrap();
    let (app, io) = start_demo_with_options(Some(&scratch.0), "mockups", &[("MDMAIL_PROFILE", profile)]);
    let mut test = PointerDemo { _app: app, io, scratch };
    test.send("composer new");
    test.send("composer set subject Detached draft");
    test.send("composer set body Meeting confirmed.");
    test.send("composer save");
    test.send("composer popout");
    let shot = format!("composer popout-screenshot {}", test.scratch.0.join("popout.png").display());
    test.send(&shot);
    click_composer_control(&mut test, "Send", true);
    test.send(&shot);
    let state = composer_state(&mut test.io);
    let layout = &state["layout"];
    assert_eq!(layout["popout_size"], json!([520.0, 480.0]));
    assert_eq!(layout["compact"], true);
    assert_eq!(state["popout_focus"], "Shell(Comp(Field(To)))");
    assert!(!layout["recipient_message"].is_null() && !layout["save_note"].is_null(), "{state}");
    assert!(layout["controls"]["Close"].is_null() && layout["controls"]["PopOut"].is_null());
    click_composer_control(&mut test, "More", true);
    test.send(&shot);
    let menu = composer_state(&mut test.io);
    let labels = menu["layout"]["menu_rows"].as_array().unwrap();
    assert!(labels.contains(&json!("Send later")) && !labels.contains(&json!("Pop out")));
    // Down lights the first row, Send later. The popout is a real window: the screen's own
    // pointer (where it rests on a runner) lights the row under it when Windows tells the window
    // it moved (a window opening or closing under it, as other tests' windows do), and Down then
    // goes on from that row; so with a row lit before Down, Down steps on until Send later is lit
    let lit = |test: &mut PointerDemo| -> (Value, Value) {
        let state = composer_state(&mut test.io);
        (state["layout"]["menu_lit"].clone(), state)
    };
    // the move Windows sends where the screen's pointer rests (beside the rows, it lights none)
    test.send("composer popout-native-move");
    let (before, _) = lit(&mut test);
    test.send("composer popout-key Down");
    let (mut now, mut state) = lit(&mut test);
    for _ in 0..labels.len() {
        if now == "Send later" || state["layout"]["menu_rows"].is_null() { break; }
        test.send("composer popout-key Down");
        (now, state) = lit(&mut test);
    }
    assert_eq!(now, "Send later", "Down lit Send later in the open menu (lit before Down: {before}): {state}");
    // Windows sends the same move again on its own (a window opening or closing under the
    // resting pointer): a repeat at the same place is no move, and the row Down lit stays
    test.send("composer popout-native-move");
    let (now, state) = lit(&mut test);
    assert_eq!(now, "Send later", "a repeated move at the same place kept the lit row: {state}");
    test.send("composer popout-key Enter");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = composer_state(&mut test.io);
        if state["dialog"] == "Schedule send" { break; }
        assert!(Instant::now() < deadline, "Enter on Send later opened Schedule send: {state}");
        std::thread::sleep(Duration::from_millis(40));
    }
}

#[test]
fn rich_body_controls_follow_the_draft_into_a_minimum_size_popout() {
    let mut test = PointerDemo::start();
    assert_eq!(command(&mut test.io, "theme light"), "dark false");
    test.send("composer inline-draft-demo");
    test.send("composer attachdemo agenda.pdf 4");
    test.repaint();
    let center = |r: &Value| {
        (r["x"].as_f64().unwrap() + r["w"].as_f64().unwrap() / 2.0,
            r["y"].as_f64().unwrap() + r["h"].as_f64().unwrap() / 2.0)
    };
    let image = |state: &Value, action| {
        state["image_controls"].as_array().unwrap().iter().find(|c| c["action"] == action)
            .unwrap_or_else(|| panic!("missing {action}: {state}"))["rect"].clone()
    };
    let state = test.state("composer state");
    assert_eq!(state["attachments"], json!(["agenda.pdf"]));
    let (x, y) = center(&image(&state, "Picture"));
    test.send(&format!("hover {x} {y}"));
    test.repaint();
    let state = test.state("composer state");
    let (x, y) = center(&image(&state, "Small"));
    test.send(&format!("click {x} {y}"));
    assert!(test.state("composer outgoing")["html"].as_str().unwrap().contains("width=\"180\""));

    let state = test.state("composer state");
    let at = state["body"].as_str().unwrap().find("Thanks, Robin").unwrap();
    test.send(&format!("composer select-body {at} {at}"));
    test.repaint();
    let (x, y) = center(&test.state("composer state")["style_rect"]);
    test.send(&format!("click {x} {y}"));
    test.repaint();
    let state = test.state("composer state");
    let menu = state["style_menu"].as_array().unwrap();
    assert_eq!(menu.iter().map(|item| item["label"].as_str().unwrap()).collect::<Vec<_>>(),
        ["Body", "Heading 1", "Heading 2", "Heading 3", "Code block"]);
    let (x, y) = center(&menu[4]["rect"]);
    test.send(&format!("click {x} {y}"));
    assert_eq!(test.state("composer state")["formatting"]["style"], "Code");
    test.send("key Tab");
    test.send("key End");
    test.send("key Enter");
    test.send("type return;");
    assert!(test.state("composer outgoing")["text"].as_str().unwrap().ends_with("    Thanks, Robin\n    return;"));

    test.send("composer popout");
    assert_eq!(command(&mut test.io, "theme dark"), "dark true");
    test.send("composer popout-resize 520 480");
    test.send("composer popout-key Ctrl+Home");
    let state = test.state("composer state");
    let (x, y) = center(&image(&state, "Picture"));
    test.send(&format!("composer popout-click {x} {y}"));
    let state = test.state("composer state");
    let (x, y) = center(&image(&state, "Full"));
    test.send(&format!("composer popout-click {x} {y}"));
    let state = test.state("composer state");
    let remove = image(&state, "Remove");
    assert!(remove["x"].as_f64().unwrap() + remove["w"].as_f64().unwrap() <= 520.0);
    let (x, y) = center(&remove);
    test.send(&format!("composer popout-click {x} {y}"));
    assert_eq!(test.state("composer outgoing")["inline"], 0);
    test.send("composer popout-key Ctrl+Z");
    let outgoing = test.state("composer outgoing");
    assert_eq!(outgoing["inline"], 1);
    assert!(outgoing["html"].as_str().unwrap().contains("width=\"680\""));
    let (x, y) = center(&test.state("composer state")["body_rect"]);
    let path = test.scratch.0.join("drop.png");
    image::RgbaImage::from_pixel(60, 20, image::Rgba([224, 168, 102, 255])).save(&path).unwrap();
    test.send(&format!("composer popout-drop-at {x} {y} {}", path.display()));
    assert_eq!(test.state("composer outgoing")["inline"], 2);
    assert_eq!(test.state("composer state")["attachments"], json!(["agenda.pdf"]));
    test.send("composer popout-key Ctrl+Enter");
    let outbox = test.state("composer outbox");
    let sent = &outbox["content"][0];
    assert_eq!(sent["inline"].as_array().unwrap().len(), 2);
    assert!(sent["html"].as_str().unwrap().contains("width=\"680\""));
    assert!(sent["text"].as_str().unwrap().contains("    return;"));
}

#[test]
fn compact_popout_style_and_inline_image_editing_work_with_attachments() {
    let mut test = PointerDemo::start();
    test.send("composer inline-draft-demo");
    for i in 0..6 { test.send(&format!("composer attachdemo quarterly-planning-attachment-{i}.pdf 410")); }
    test.send("composer popout");
    test.send("composer popout-resize 520 480");
    test.send("composer popout-key Ctrl+Home");
    let state = test.state("composer state");
    assert_eq!(state["layout"]["popout_size"], json!([520.0, 480.0]));
    assert_eq!(state["layout"]["compact"], true);
    assert_eq!(state["att_count"], 6);
    assert!(state["layout"]["attachment_view"]["h"].as_f64().unwrap() > 0.0);

    click_composer_control(&mut test, "Format(Style)", true);
    let state = test.state("composer state");
    let menu = state["style_menu"].as_array().unwrap();
    assert_eq!(menu.iter().map(|item| item["label"].as_str().unwrap()).collect::<Vec<_>>(),
        ["Body", "Heading 1", "Heading 2", "Heading 3", "Code block"]);
    assert_eq!(menu[0]["checked"], true);
    let (x, y) = center(&menu[4]["rect"]);
    test.send(&format!("composer popout-click {x} {y}"));
    assert_eq!(test.state("composer state")["formatting"]["style"], "Code");
    assert!(test.state("composer outgoing")["html"].as_str().unwrap().contains("<pre "));

    click_composer_control(&mut test, "Format(Style)", true);
    assert_eq!(test.state("composer state")["style_menu"][4]["checked"], true);
    test.send("composer popout-key Escape");
    test.send("composer focus-part body");
    test.send("composer popout-key Ctrl+Shift+E");
    assert_eq!(test.state("composer state")["formatting"]["style"], "Body");
    test.send("composer popout-key Ctrl+Shift+E");
    assert_eq!(test.state("composer state")["formatting"]["style"], "Code");

    for action in ["Picture", "Small", "Remove"] {
        let state = test.state("composer state");
        let control = state["image_controls"].as_array().unwrap().iter()
            .find(|control| control["action"] == action)
            .unwrap_or_else(|| panic!("missing {action}: {state}"));
        let rect = &control["rect"];
        let body = &state["layout"]["body"];
        let n = |r: &Value, dim: &str| r[dim].as_f64().unwrap();
        assert!(n(rect, "x") >= n(body, "x") && n(rect, "y") >= n(body, "y"));
        assert!(n(rect, "x") + n(rect, "w") <= n(body, "x") + n(body, "w") + 0.01);
        assert!(n(rect, "y") + n(rect, "h") <= n(body, "y") + n(body, "h") + 0.01);
        let (x, y) = center(rect);
        test.send(&format!("composer popout-click {x} {y}"));
        if action == "Small" {
            assert!(test.state("composer outgoing")["html"].as_str().unwrap().contains("width=\"180\""));
        }
    }
    assert_eq!(test.state("composer outgoing")["inline"], 0);
    test.send("composer popout-key Ctrl+Z");
    let outgoing = test.state("composer outgoing");
    let html = outgoing["html"].as_str().unwrap();
    assert_eq!(outgoing["inline"], 1);
    assert!(html.contains("width=\"180\"") && html.contains("<pre "));
    assert_eq!(test.state("composer state")["att_count"], 6);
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

struct MockJmapServer {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockJmapServer {
    fn start(
        username: &'static str,
        primary_account: &'static str,
        shared_account: Option<(&'static str, &'static str)>,
        mailboxes: Vec<(String, Value)>,
        emails: Vec<(String, Value)>,
    ) -> Self {
        use std::io::Read;
        use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = std::thread::spawn(move || {
            let mut accounts = serde_json::Map::new();
            accounts.insert(primary_account.to_string(), json!({
                "name": username,
                "isPersonal": true,
                "isReadOnly": false,
                "accountCapabilities": {
                    "urn:ietf:params:jmap:mail": {},
                    "urn:ietf:params:jmap:submission": {}
                }
            }));
            if let Some((shared_id, shared_name)) = shared_account {
                accounts.insert(shared_id.to_string(), json!({
                    "name": shared_name,
                    "isPersonal": false,
                    "isReadOnly": false,
                    "accountCapabilities": {
                        "urn:ietf:params:jmap:mail": {}
                    }
                }));
            }
            let session_json = json!({
                "capabilities": {
                    "urn:ietf:params:jmap:core": {
                        "maxSizeUpload": 50000000,
                        "maxConcurrentUpload": 4,
                        "maxSizeRequest": 10000000,
                        "maxConcurrentRequests": 4,
                        "maxCallsInRequest": 32,
                        "maxObjectsInGet": 500,
                        "maxObjectsInSet": 500,
                        "collationAlgorithms": []
                    },
                    "urn:ietf:params:jmap:mail": {},
                    "urn:ietf:params:jmap:submission": {}
                },
                "accounts": accounts,
                "primaryAccounts": {
                    "urn:ietf:params:jmap:mail": primary_account,
                    "urn:ietf:params:jmap:submission": primary_account
                },
                "username": username,
                "apiUrl": format!("http://127.0.0.1:{port}/jmap"),
                "downloadUrl": format!("http://127.0.0.1:{port}/download/{{accountId}}/{{blobId}}/{{name}}"),
                "uploadUrl": format!("http://127.0.0.1:{port}/upload/{{accountId}}/"),
                "eventSourceUrl": format!("http://127.0.0.1:{port}/events"),
                "state": "s0"
            });

            fn matches_filter(email: &Value, filter: &Value) -> bool {
                if filter.is_null() { return true; }
                if let Some(op) = filter["operator"].as_str() {
                    let conds = filter["conditions"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                    return match op {
                        "AND" => conds.iter().all(|c| matches_filter(email, c)),
                        "OR" => conds.iter().any(|c| matches_filter(email, c)),
                        "NOT" => !conds.iter().any(|c| matches_filter(email, c)),
                        _ => true,
                    };
                }
                if let Some(mb) = filter["inMailbox"].as_str() {
                    if email["mailboxIds"][mb] != true { return false; }
                }
                if let Some(not_mb) = filter["inMailboxOtherThan"].as_array() {
                    let excluded: Vec<&str> = not_mb.iter().filter_map(Value::as_str).collect();
                    let in_other = email["mailboxIds"].as_object().is_some_and(|o| {
                        o.iter().any(|(k, v)| *v == true && !excluded.contains(&k.as_str()))
                    });
                    if !in_other { return false; }
                }
                if let Some(kw) = filter["hasKeyword"].as_str() {
                    if email["keywords"][kw] != true { return false; }
                }
                if let Some(hdr) = filter["header"].as_array() {
                    if hdr.len() >= 2 && hdr[0].as_str().is_some_and(|h| h.eq_ignore_ascii_case("Message-ID")) {
                        let want = hdr[1].as_str().unwrap_or("").trim().trim_start_matches('<').trim_end_matches('>');
                        let hit = email["messageId"].as_array().is_some_and(|ids| {
                            ids.iter().filter_map(Value::as_str)
                                .any(|v| v.trim().trim_start_matches('<').trim_end_matches('>') == want)
                        });
                        if !hit { return false; }
                    }
                }
                true
            }

            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let mut header_end = None;
                        let mut content_len = 0usize;
                        while let Ok(n) = stream.read(&mut chunk) {
                            if n == 0 { break; }
                            buf.extend_from_slice(&chunk[..n]);
                            if header_end.is_none() {
                                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    header_end = Some(pos + 4);
                                    let head = String::from_utf8_lossy(&buf[..pos]);
                                    for line in head.lines() {
                                        if let Some((k, v)) = line.split_once(':') {
                                            if k.trim().eq_ignore_ascii_case("content-length") {
                                                content_len = v.trim().parse().unwrap_or(0);
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(end) = header_end {
                                if buf.len() >= end + content_len { break; }
                            }
                        }
                        let Some(end) = header_end else { continue };
                        let head = String::from_utf8_lossy(&buf[..end]);
                        let req_line = head.lines().next().unwrap_or("");
                        let mut req_parts = req_line.split_whitespace();
                        let method = req_parts.next().unwrap_or("");
                        let path = req_parts.next().unwrap_or("");
                        let body_bytes = &buf[end..buf.len().min(end + content_len)];

                        let (status, resp_body) = if path == "/events" {
                            ("404 Not Found", String::new())
                        } else if method == "GET" && (path.contains("jmap") || path == "/") {
                            ("200 OK", session_json.to_string())
                        } else if method == "POST" && path == "/jmap" {
                            let req: Value = serde_json::from_slice(body_bytes).unwrap_or_default();
                            let calls = req["methodCalls"].as_array().cloned().unwrap_or_default();
                            let mut responses: Vec<Value> = Vec::new();
                            let mut query_ids: std::collections::HashMap<String, Vec<String>> = Default::default();
                            let mut thread_email_ids: std::collections::HashMap<String, Vec<String>> = Default::default();

                            for call in calls {
                                let name = call[0].as_str().unwrap_or("");
                                let args = &call[1];
                                let cid = call[2].as_str().unwrap_or("0");
                                let acct = args["accountId"].as_str().unwrap_or(primary_account);

                                let res = match name {
                                    "Mailbox/get" => {
                                        let list: Vec<Value> = mailboxes.iter()
                                            .filter(|(a, _)| a == acct)
                                            .map(|(_, m)| m.clone())
                                            .collect();
                                        json!([name, {"accountId": acct, "state": "m1", "list": list, "notFound": []}, cid])
                                    }
                                    "Identity/get" => {
                                        json!([name, {"accountId": acct, "state": "i1", "list": [{
                                            "id": format!("id-{acct}"),
                                            "name": username,
                                            "email": username,
                                            "textSignature": "",
                                            "htmlSignature": ""
                                        }], "notFound": []}, cid])
                                    }
                                    "Email/query" => {
                                        let filter = &args["filter"];
                                        let ids: Vec<String> = emails.iter()
                                            .filter(|(a, m)| a == acct && matches_filter(m, filter))
                                            .filter_map(|(_, m)| m["id"].as_str().map(String::from))
                                            .collect();
                                        query_ids.insert(cid.to_string(), ids.clone());
                                        json!([name, {
                                            "accountId": acct,
                                            "queryState": "q1",
                                            "canCalculateChanges": false,
                                            "position": 0,
                                            "ids": ids,
                                            "total": ids.len()
                                        }, cid])
                                    }
                                    "Thread/get" => {
                                        let requested: Vec<String> = if let Some(arr) = args["ids"].as_array() {
                                            arr.iter().filter_map(Value::as_str).map(String::from).collect()
                                        } else if let Some(ref_of) = args["#ids"]["resultOf"].as_str() {
                                            query_ids.get(ref_of).cloned().unwrap_or_default().into_iter().filter_map(|eid| {
                                                emails.iter().find(|(a, m)| a == acct && m["id"] == eid)
                                                    .and_then(|(_, m)| m["threadId"].as_str().map(String::from))
                                            }).collect()
                                        } else {
                                            vec![]
                                        };
                                        let mut list = Vec::new();
                                        let mut all_eids = Vec::new();
                                        for tid in requested {
                                            let eids: Vec<String> = emails.iter()
                                                .filter(|(a, m)| a == acct && m["threadId"] == tid)
                                                .filter_map(|(_, m)| m["id"].as_str().map(String::from))
                                                .collect();
                                            all_eids.extend(eids.clone());
                                            list.push(json!({"id": tid, "emailIds": eids}));
                                        }
                                        thread_email_ids.insert(cid.to_string(), all_eids);
                                        json!([name, {"accountId": acct, "state": "t1", "list": list, "notFound": []}, cid])
                                    }
                                    "Email/get" => {
                                        let ids: Vec<String> = if let Some(arr) = args["ids"].as_array() {
                                            arr.iter().filter_map(Value::as_str).map(String::from).collect()
                                        } else if let Some(ref_of) = args["#ids"]["resultOf"].as_str() {
                                            let path = args["#ids"]["path"].as_str().unwrap_or("");
                                            if path.contains("emailIds") {
                                                thread_email_ids.get(ref_of).cloned().unwrap_or_default()
                                            } else {
                                                query_ids.get(ref_of).cloned().unwrap_or_default()
                                            }
                                        } else {
                                            emails.iter().filter(|(a, _)| a == acct)
                                                .filter_map(|(_, m)| m["id"].as_str().map(String::from))
                                                .collect()
                                        };
                                        let mut list = Vec::new();
                                        let mut not_found = Vec::new();
                                        for id in ids {
                                            if let Some((_, m)) = emails.iter().find(|(a, m)| a == acct && m["id"] == id) {
                                                list.push(m.clone());
                                            } else {
                                                not_found.push(id);
                                            }
                                        }
                                        json!([name, {"accountId": acct, "state": "e1", "list": list, "notFound": not_found}, cid])
                                    }
                                    "Email/set" => {
                                        json!([name, {"accountId": acct, "oldState": "e1", "newState": "e2", "created": {}, "updated": {}, "destroyed": []}, cid])
                                    }
                                    _ => {
                                        json!([name, {"accountId": acct, "state": "s0", "list": [], "notFound": []}, cid])
                                    }
                                };
                                responses.push(res);
                            }
                            ("200 OK", json!({"methodResponses": responses, "sessionState": "s0"}).to_string())
                        } else {
                            ("200 OK", "{}".to_string())
                        };

                        let reply = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(), resp_body
                        );
                        let _ = stream.write_all(reply.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self { port, stop, handle: Some(handle) }
    }

    fn url(&self) -> String { format!("http://127.0.0.1:{}", self.port) }
}

impl Drop for MockJmapServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() { let _ = h.join(); }
    }
}

fn start_live_app(scratch: &Path) -> (Demo, BufReader<TcpStream>) {
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let mut app = Command::new(env!("CARGO_BIN_EXE_mdmail"));
    app
        .env("MDMAIL_PROFILE", format!("test-live-{}-{port}", std::process::id()))
        .env("MDMAIL_AUTOMATION", "1")
        .env("MDMAIL_AUTOMATION_PORT", port.to_string())
        // the app's secrets stay in memory: a test run never fills the real Credential Manager
        .env("MDMAIL_TEST_MEMORY_SECRETS", "1")
        .env("APPDATA", scratch)
        .env("LOCALAPPDATA", scratch)
        .env("MDMAIL_SHOTS_DIR", scratch)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x08000000);
    let mut demo = Demo(app.spawn().unwrap(), None);

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut io = loop {
        if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) {
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            break BufReader::new(stream);
        }
        assert!(demo.0.try_wait().unwrap().is_none(), "live app quit during startup");
        assert!(Instant::now() < deadline, "live app automation port never opened");
        std::thread::sleep(Duration::from_millis(20));
    };
    let ready_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let reply = command(&mut io, "desk");
        if reply.starts_with('{') { break; }
        assert!(Instant::now() < ready_deadline, "live app never became ready: {reply:?}");
        std::thread::sleep(Duration::from_millis(40));
    }
    (demo, io)
}

fn mock_email(id: &str, mailbox: &str, subject: &str, from: &str, body: &str, msg_id: &str) -> Value {
    json!({
        "id": id,
        "blobId": format!("blob-{id}"),
        "threadId": format!("t-{id}-{mailbox}"),
        "mailboxIds": { mailbox: true },
        "keywords": {"$seen": true},
        "size": body.len() + 200,
        "receivedAt": "2026-12-10T10:00:00Z",
        "messageId": [msg_id],
        "from": [{"name": from, "email": from}],
        "to": [{"name": "Alice", "email": "alice@example.test"}],
        "cc": [],
        "replyTo": [],
        "subject": subject,
        "sentAt": "2026-12-10T10:00:00Z",
        "hasAttachment": false,
        "preview": body,
        "textBody": [{"partId": "t", "type": "text/plain"}],
        "htmlBody": [],
        "attachments": [],
        "bodyValues": {"t": {"value": body, "isEncodingProblem": false, "isTruncated": false}}
    })
}

fn mock_draft(id: &str, mailbox: &str, subject: &str, from: &str, body: &str, msg_id: &str, in_reply_to: Option<&str>) -> Value {
    let mut m = mock_email(id, mailbox, subject, from, body, msg_id);
    m["keywords"]["$draft"] = json!(true);
    if let Some(irt) = in_reply_to {
        m["inReplyTo"] = json!([irt]);
        m["references"] = json!([irt]);
    }
    m
}

fn wait_until<T>(timeout: Duration, desc: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(v) = f() { return v; }
        assert!(Instant::now() < deadline, "timed out waiting for {desc}");
        std::thread::sleep(Duration::from_millis(40));
    }
}

#[test]
fn popout_putback_preserves_shared_and_all_inboxes_source_with_colliding_raw_ids() {
    // M4c production-path regression test:
    // Both personal ("acc-personal"), shared ("acc-shared-team"), and second-login ("acc-work")
    // accounts contain a message with the exact same raw JMAP id "m-same".
    // Starting Forward (shared mailbox, async body fetch path) and Reply (All inboxes) the way the
    // app does, popping out, browsing to the colliding personal "m-same", and putting back must
    // keep `c.of == "m-same"` while restoring the originating account and message.
    let alice_server = MockJmapServer::start(
        "alice@example.test",
        "acc-personal",
        Some(("acc-shared-team", "Team Support")),
        vec![
            ("acc-personal".into(), json!({"id": "mb-inbox", "name": "Inbox", "role": "inbox", "totalEmails": 1, "unreadEmails": 0, "myRights": {"mayReadItems": true, "mayAddItems": true}})),
            ("acc-personal".into(), json!({"id": "mb-drafts", "name": "Drafts", "role": "drafts", "totalEmails": 2, "unreadEmails": 0, "myRights": {"mayReadItems": true, "mayAddItems": true}})),
            ("acc-personal".into(), json!({"id": "mb-sent", "name": "Sent", "role": "sent", "totalEmails": 0, "unreadEmails": 0, "myRights": {"mayReadItems": true, "mayAddItems": true}})),
            ("acc-shared-team".into(), json!({"id": "mb-shared", "name": "Team Support", "role": null, "totalEmails": 1, "unreadEmails": 0, "myRights": {"mayReadItems": true, "mayAddItems": true}})),
        ],
        vec![
            ("acc-personal".into(), mock_email("m-same", "mb-inbox", "Personal colliding message", "personal@example.test", "PERSONAL_COLLIDING_BODY", "personal-same@example.test")),
            ("acc-personal".into(), mock_draft("d-reply", "mb-drafts", "Re: Personal colliding message", "alice@example.test", "Draft reply body", "draft-reply@example.test", Some("personal-same@example.test"))),
            ("acc-personal".into(), mock_draft("d-plain", "mb-drafts", "Standalone draft", "alice@example.test", "Plain draft body", "draft-plain@example.test", None)),
            ("acc-shared-team".into(), mock_email("m-same", "mb-shared", "Shared team message", "team@example.test", "SHARED_TEAM_BODY", "shared-same@example.test")),
        ],
    );
    let work_server = MockJmapServer::start(
        "work@example.test",
        "acc-work",
        None,
        vec![
            ("acc-work".into(), json!({"id": "mb-work-inbox", "name": "Inbox", "role": "inbox", "totalEmails": 1, "unreadEmails": 0, "myRights": {"mayReadItems": true, "mayAddItems": true}})),
        ],
        vec![
            ("acc-work".into(), mock_email("m-same", "mb-work-inbox", "Work All-Inboxes message", "work@example.test", "WORK_ALL_INBOXES_BODY", "work-same@example.test")),
        ],
    );

    let scratch = Scratch::new("m4c-live");
    let (_app, mut io) = start_live_app(&scratch.0);

    // Sign in as alice@example.test through the real live sign-in path.
    assert_eq!(command(&mut io, &format!("live-signin {} alice@example.test pw", alice_server.url())), "ok");
    wait_until(Duration::from_secs(10), "live session", || {
        let sh: Value = serde_json::from_str(&command(&mut io, "shell")).ok()?;
        (sh["session"] == "live").then_some(())
    });

    // Discover shared mailboxes on alice's session, pool work@example.test, and enable All inboxes.
    let shared_folders: Value = serde_json::from_str(&command(&mut io, "load-shared")).unwrap();
    let shared_folder = shared_folders.as_array().unwrap().iter()
        .filter_map(Value::as_str)
        .find(|id| id.contains("acc-shared-team") && id.ends_with("mb-shared"))
        .unwrap_or_else(|| panic!("missing shared folder: {shared_folders}"))
        .to_string();

    let pool_reply = command(&mut io, &format!("live-pool {} work@example.test pw", work_server.url()));
    let work_key = pool_reply.strip_prefix("ok ").unwrap_or_else(|| panic!("live-pool failed: {pool_reply}")).to_string();
    assert_eq!(command(&mut io, "enable-unified"), "ok");

    // --- 1. Shared-mailbox Forward (async body fetch path) with colliding raw id "m-same" ---
    // Turn the reading pane off while selecting so Forward must take the async `email_full` path
    // without a concurrent selection-open timer changing `reader.guard.current()` mid-fetch.
    assert_eq!(command(&mut io, "pane off"), "pane off");
    assert_eq!(command(&mut io, &format!("folder {shared_folder}")), "ok");
    let shared_row = wait_until(Duration::from_secs(10), "shared mailbox row", || {
        let rows: Value = serde_json::from_str(&command(&mut io, "list-rows")).ok()?;
        rows.as_array()?.iter()
            .filter_map(|r| r["id"].as_str())
            .find(|id| id.contains("acc-shared-team") && id.ends_with("m-same"))
            .map(str::to_owned)
    });
    let sel_reply = command(&mut io, &format!("select {shared_row}"));
    assert!(sel_reply.starts_with("ok "), "select {shared_row:?} failed: {sel_reply}; rows={}", command(&mut io, "list-rows"));
    assert_eq!(command(&mut io, "key f"), "ok");

    let fwd = wait_until(Duration::from_secs(10), "shared forward composer", || {
        let st = composer_state(&mut io);
        (st["open"] == true && st["title"] == "Forward").then_some(st)
    });
    assert_eq!(fwd["of"], "m-same", "c.of must keep raw server id for sending/threading/drafts: {fwd}");
    assert_eq!(fwd["source_row_id"], shared_row, "source_row_id must preserve qualified shared row: {fwd}");
    assert_eq!(fwd["subject"], "Fwd: Shared team message", "forward must use shared message, not colliding personal: {fwd}");
    let fwd_outgoing: Value = serde_json::from_str(&command(&mut io, "composer outgoing")).unwrap();
    assert!(
        fwd_outgoing["text"].as_str().unwrap_or("").contains("SHARED_TEAM_BODY"),
        "forward outgoing text must come from shared account, not personal: {fwd_outgoing}"
    );
    assert_eq!(command(&mut io, "pane right"), "pane right");

    assert_eq!(command(&mut io, "composer popout"), "ok");
    assert_eq!(command(&mut io, "folder mb-inbox"), "ok");
    wait_until(Duration::from_secs(10), "personal inbox m-same", || {
        let rows: Value = serde_json::from_str(&command(&mut io, "list-rows")).ok()?;
        rows.as_array()?.iter().any(|r| r["id"] == "m-same").then_some(())
    });
    assert_eq!(command(&mut io, "open m-same"), "ok m-same");
    wait_until(Duration::from_secs(10), "personal colliding reader", || {
        let sh: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
        (sh["reader"] == "ready" && sh["reader_id"] == "m-same" && sh["reader_account"] == "acc-personal").then_some(())
    });

    assert_eq!(command(&mut io, "composer putback"), "ok");
    let deadline = Instant::now() + Duration::from_secs(10);
    let restored_shared = loop {
        let last_sh = command(&mut io, "shell");
        let sh: Value = serde_json::from_str(&last_sh).unwrap();
        if sh["open_folder"] == shared_folder && sh["reader"] == "ready" && sh["reader_id"] == shared_row {
            break sh;
        }
        assert!(Instant::now() < deadline, "timed out waiting for put-back to shared message: last_sh={last_sh} comp={}", command(&mut io, "composer state"));
        std::thread::sleep(Duration::from_millis(40));
    };
    assert_eq!(restored_shared["reader_account"], "acc-shared-team", "must open shared account: {restored_shared}");
    assert_eq!(restored_shared["reader_subject"], "Shared team message", "must open shared message, not colliding personal: {restored_shared}");
    assert!(
        restored_shared["reader_body"].as_str().unwrap_or("").contains("SHARED_TEAM_BODY"),
        "reader body must be shared message: {restored_shared}"
    );
    assert!(
        !restored_shared["status"].as_str().unwrap_or("").contains("no longer available"),
        "must not report shared message missing: {restored_shared}"
    );

    // Discard the clean forward composer before the next scenario.
    assert_eq!(command(&mut io, "composer close"), "ok");
    wait_until(Duration::from_secs(5), "composer closed", || {
        (composer_state(&mut io)["open"] == false).then_some(())
    });

    // --- 2. All inboxes Reply to second-login row with colliding raw id "m-same" ---
    assert_eq!(command(&mut io, "folder __unified"), "ok");
    let work_row = wait_until(Duration::from_secs(10), "All inboxes work row", || {
        let rows: Value = serde_json::from_str(&command(&mut io, "list-rows")).ok()?;
        rows.as_array()?.iter()
            .filter_map(|r| r["id"].as_str())
            .find(|id| id.starts_with(&work_key) && id.ends_with("m-same"))
            .map(str::to_owned)
    });
    assert_eq!(command(&mut io, &format!("open {work_row}")), format!("ok {work_row}"));
    wait_until(Duration::from_secs(10), "work message open in reader", || {
        let sh: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
        (sh["reader"] == "ready" && sh["reader_id"] == work_row && sh["reader_account"] == "acc-work").then_some(())
    });

    assert!(command(&mut io, "tool reply").starts_with("ok"));
    let reply = wait_until(Duration::from_secs(10), "All inboxes reply composer", || {
        let st = composer_state(&mut io);
        (st["open"] == true && st["title"] == "Reply").then_some(st)
    });
    assert_eq!(reply["of"], "m-same", "c.of must stay raw server id: {reply}");
    assert_eq!(reply["source_row_id"], work_row, "source_row_id must preserve qualified All-inboxes row: {reply}");

    assert_eq!(command(&mut io, "composer popout"), "ok");
    assert_eq!(command(&mut io, "folder mb-inbox"), "ok");
    wait_until(Duration::from_secs(10), "personal inbox m-same", || {
        let rows: Value = serde_json::from_str(&command(&mut io, "list-rows")).ok()?;
        rows.as_array()?.iter().any(|r| r["id"] == "m-same").then_some(())
    });
    assert_eq!(command(&mut io, "open m-same"), "ok m-same");
    wait_until(Duration::from_secs(10), "personal colliding reader", || {
        let sh: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
        (sh["reader"] == "ready" && sh["reader_id"] == "m-same" && sh["reader_account"] == "acc-personal").then_some(())
    });

    assert_eq!(command(&mut io, "composer putback"), "ok");
    let restored_work = wait_until(Duration::from_secs(10), "put-back to All inboxes work message", || {
        let sh: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
        (sh["folder"] == "__unified" && sh["reader"] == "ready" && sh["reader_id"] == work_row).then_some(sh)
    });
    assert_eq!(restored_work["reader_account"], "acc-work", "must open work account: {restored_work}");
    assert_eq!(restored_work["reader_subject"], "Work All-Inboxes message", "must open work message, not colliding personal: {restored_work}");
    assert!(
        restored_work["reader_body"].as_str().unwrap_or("").contains("WORK_ALL_INBOXES_BODY"),
        "reader body must be work message: {restored_work}"
    );
    assert!(
        !restored_work["status"].as_str().unwrap_or("").contains("no longer available"),
        "must not report work message missing: {restored_work}"
    );

    assert_eq!(command(&mut io, "composer close"), "ok");
    wait_until(Duration::from_secs(5), "composer closed", || {
        (composer_state(&mut io)["open"] == false).then_some(())
    });

    // --- 2b. All inboxes Reply from the list (reader closed) to the active login's row ---
    // The list's copy carries the qualified row id; the composer must answer the server id.
    assert_eq!(command(&mut io, "pane off"), "pane off");
    assert_eq!(command(&mut io, "folder __unified"), "ok");
    let own_row = wait_until(Duration::from_secs(10), "All inboxes personal row", || {
        let rows: Value = serde_json::from_str(&command(&mut io, "list-rows")).ok()?;
        rows.as_array()?.iter()
            .filter_map(|r| r["id"].as_str())
            .find(|id| id.ends_with("m-same") && !id.starts_with(&work_key) && !id.contains("acc-shared-team"))
            .map(str::to_owned)
    });
    let sel_reply = command(&mut io, &format!("select {own_row}"));
    assert!(sel_reply.starts_with("ok "), "select {own_row:?} failed: {sel_reply}");
    assert_eq!(command(&mut io, "key r"), "ok");
    let list_reply = wait_until(Duration::from_secs(10), "list reply composer", || {
        let st = composer_state(&mut io);
        (st["open"] == true && st["title"] == "Reply").then_some(st)
    });
    assert_eq!(list_reply["of"], "m-same", "c.of must be the server id: {list_reply}");
    assert_eq!(list_reply["source_row_id"], own_row, "source_row_id keeps the list row: {list_reply}");
    let list_out: Value = serde_json::from_str(&command(&mut io, "composer outgoing")).unwrap();
    assert_eq!(list_out["answering"], "m-same", "the answered flag must name the server id: {list_out}");
    assert_eq!(command(&mut io, "composer close"), "ok");
    wait_until(Duration::from_secs(5), "list reply closed", || {
        (composer_state(&mut io)["open"] == false).then_some(())
    });
    assert_eq!(command(&mut io, "pane right"), "pane right");

    // --- 3. Reopened drafts: reply draft resolves source_row_id; plain draft behaves as before ---
    assert_eq!(command(&mut io, "folder mb-drafts"), "ok");
    wait_until(Duration::from_secs(10), "drafts loaded", || {
        let rows: Value = serde_json::from_str(&command(&mut io, "list-rows")).ok()?;
        rows.as_array()?.iter().any(|r| r["id"] == "d-reply").then_some(())
    });
    assert_eq!(command(&mut io, "open d-reply"), "ok d-reply");
    let reply_draft = wait_until(Duration::from_secs(10), "reopened reply draft source_row_id", || {
        let st = composer_state(&mut io);
        (st["open"] == true && st["source_row_id"] == "m-same").then_some(st)
    });
    assert_eq!(reply_draft["of"], "", "reopened draft keeps c.of empty as before");
    assert_eq!(command(&mut io, "composer popout"), "ok");
    assert_eq!(command(&mut io, "folder mb-sent"), "ok");
    assert_eq!(command(&mut io, "composer putback"), "ok");
    let restored_draft_orig = wait_until(Duration::from_secs(10), "reopened reply draft put-back", || {
        let sh: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
        (sh["folder"] == "mb-inbox" && sh["reader"] == "ready" && sh["reader_id"] == "m-same").then_some(sh)
    });
    assert_eq!(restored_draft_orig["reader_account"], "acc-personal");
    assert_eq!(restored_draft_orig["reader_subject"], "Personal colliding message");
    assert_eq!(command(&mut io, "composer close"), "ok");
    wait_until(Duration::from_secs(5), "reply draft closed", || {
        (composer_state(&mut io)["open"] == false).then_some(())
    });

    // Plain draft with no source id behaves as now (Put back stays in current folder without error).
    assert_eq!(command(&mut io, "folder mb-drafts"), "ok");
    wait_until(Duration::from_secs(10), "plain draft loaded", || {
        let rows: Value = serde_json::from_str(&command(&mut io, "list-rows")).ok()?;
        rows.as_array()?.iter().any(|r| r["id"] == "d-plain").then_some(())
    });
    assert_eq!(command(&mut io, "open d-plain"), "ok d-plain");
    let plain_draft = wait_until(Duration::from_secs(10), "plain draft open", || {
        let st = composer_state(&mut io);
        (st["open"] == true).then_some(st)
    });
    assert_eq!(plain_draft["of"], "");
    assert!(plain_draft["source_row_id"].is_null());
    assert_eq!(command(&mut io, "composer popout"), "ok");
    assert_eq!(command(&mut io, "folder mb-sent"), "ok");
    assert_eq!(command(&mut io, "composer putback"), "ok");
    let after_plain = composer_state(&mut io);
    assert_eq!(after_plain["popout"], false);
    let sh_plain: Value = serde_json::from_str(&command(&mut io, "shell")).unwrap();
    assert_eq!(sh_plain["folder"], "mb-sent");
    assert!(
        !sh_plain["status"].as_str().unwrap_or("").contains("no longer available"),
        "plain draft put-back must not report missing message: {sh_plain}"
    );
}

// ------------------------------------------------------------ Settings: the unsaved question,
// answered through the window's own key dispatch (phase 1 round 2: Save, refused Save, writes
// still on their way at quit or restart, two questions in a row, keep editing).

fn settings_json(io: &mut BufReader<TcpStream>) -> Value {
    serde_json::from_str(&command(io, "settings state")).unwrap()
}

fn question(io: &mut BufReader<TcpStream>) -> Value {
    serde_json::from_str(&command(io, "drag-state")).unwrap()
}

/// Types `keys` (`key NAME` each), waiting a frame between them.
fn keys(io: &mut BufReader<TcpStream>, keys: &[&str]) {
    for k in keys {
        assert_eq!(command(io, &format!("key {k}")), "ok", "{k}");
        std::thread::sleep(Duration::from_millis(60));
    }
}

/// The question's buttons are Cancel, Discard, Save (focus on Cancel).
const ANSWER_DISCARD: [&str; 2] = ["Tab", "Enter"];
const ANSWER_SAVE: [&str; 3] = ["Tab", "Tab", "Enter"];

fn typed_trusted_senders(io: &mut BufReader<TcpStream>, text: &str) {
    assert!(command(io, "settings open").starts_with('{'));
    assert_eq!(command(io, "settings tab privacy"), "tab privacy");
    // pressed where it is drawn: after a frame
    wait_until(Duration::from_secs(3), "the Trusted senders editor", || {
        command(io, "settings press trusted.bookText").starts_with("ok").then_some(())
    });
    assert_eq!(command(io, &format!("type {text}")), "ok");
    assert_eq!(command(io, "settings draft"), format!("{text:?}"));
}

fn asks_save_editor(io: &mut BufReader<TcpStream>) -> Value {
    wait_until(Duration::from_secs(3), "the unsaved question", || {
        let q = question(io);
        (q["ask"] == "Some(SaveEditor(Settings))" && q["ask_ready"] == true).then_some(q)
    })
}

#[test]
fn settings_question_save_writes_and_two_questions_in_a_row_each_keep_or_drop_their_draft() {
    let (_demo, mut io) = start_demo(None);
    // first: Escape asks, Discard drops the text
    typed_trusted_senders(&mut io, "first@example.org");
    keys(&mut io, &["Escape"]);
    let q = asks_save_editor(&mut io);
    assert_eq!(q["ask_focus"], "Cancel", "{q}");
    keys(&mut io, &ANSWER_DISCARD);
    assert_eq!(command(&mut io, "settings draft"), "none");
    assert!(!command(&mut io, "settings rows").contains("first@example.org"), "Discard wrote nothing");
    // second, right after: Escape asks again, Save writes it and closes the editor
    assert!(command(&mut io, "settings press trusted.bookText").starts_with("ok"));
    assert_eq!(command(&mut io, "type second@example.org"), "ok");
    keys(&mut io, &["Escape"]);
    asks_save_editor(&mut io);
    keys(&mut io, &ANSWER_SAVE);
    wait_until(Duration::from_secs(5), "the saved list", || {
        (command(&mut io, "settings draft") == "none" && command(&mut io, "settings rows").contains("second@example.org")).then_some(())
    });
    assert_eq!(question(&mut io)["ask"], "None");
}

#[test]
fn settings_question_save_refused_keeps_the_draft_open() {
    let (_demo, mut io) = start_demo(None);
    assert!(command(&mut io, "settings open").starts_with('{'));
    assert_eq!(command(&mut io, "settings tab calendar"), "tab calendar");
    wait_until(Duration::from_secs(3), "the New calendar editor", || {
        command(&mut io, "settings press calendar.new").starts_with("ok").then_some(())
    });
    // a colour chosen and no name: changed, and refused by Create
    command(&mut io, "settings set calendar.draft.color 2");
    assert!(command(&mut io, "settings rows").contains("calendar.draft.color"));
    std::thread::sleep(Duration::from_millis(250));
    keys(&mut io, &["Escape"]);
    asks_save_editor(&mut io);
    keys(&mut io, &ANSWER_SAVE);
    std::thread::sleep(Duration::from_millis(200));
    let rows = command(&mut io, "settings rows");
    assert!(rows.contains("server.cal.newname") && rows.contains("calendar.draft.color"), "the editor stays: {rows}");
    let state = settings_json(&mut io);
    assert!(state["status"].as_str().unwrap_or("").contains("could not be saved") || rows.contains("Enter a calendar name"), "{state} {rows}");
    // still changed: Escape (after the first clears the warning) asks again, never drops it
    keys(&mut io, &["Escape", "Escape"]);
    asks_save_editor(&mut io);
    keys(&mut io, &["Escape"]);
    assert!(command(&mut io, "settings rows").contains("server.cal.newname"));
}

#[test]
fn settings_keep_editing_after_the_leave_question_types_into_the_draft() {
    let (_demo, mut io) = start_demo(None);
    typed_trusted_senders(&mut io, "a@example.org");
    // the rail's Mail: the leave question lists the draft; Escape keeps editing
    assert_eq!(command(&mut io, "click 24 61"), "ok");
    let q = asks_save_editor(&mut io);
    assert!(q["ask_body"].as_str().unwrap().contains("Trusted senders (Privacy & security)"), "{q}");
    keys(&mut io, &["Escape"]);
    assert_eq!(command(&mut io, "type b"), "ok");
    assert_eq!(command(&mut io, "settings draft"), "\"a@example.orgb\"");
}

#[test]
fn settings_quit_waits_for_a_settings_write_still_on_its_way() {
    // ends well: the quit goes on once the write is done (`quit-request` is the user's quit)
    let (mut demo, mut io) = start_demo(None);
    assert!(command(&mut io, "settings open").starts_with('{'));
    assert_eq!(command(&mut io, "settings hold-write"), "ok 1");
    assert_eq!(command(&mut io, "quit-request"), "ok");
    std::thread::sleep(Duration::from_millis(300));
    assert!(demo.0.try_wait().unwrap().is_none(), "quit did not wait for the write");
    assert!(settings_json(&mut io)["status"].as_str().unwrap().contains("Waiting for Settings to finish saving"));
    assert!(command(&mut io, "settings end-write ok").starts_with("ok"));
    wait_for_success(&mut demo);

    // refused: mdmail stays, with the reason, and a later quit goes on
    let (mut demo, mut io) = start_demo(None);
    assert!(command(&mut io, "settings open").starts_with('{'));
    assert_eq!(command(&mut io, "settings hold-write"), "ok 1");
    assert_eq!(command(&mut io, "quit-request"), "ok");
    assert!(command(&mut io, "settings end-write fail").contains("refused"));
    std::thread::sleep(Duration::from_millis(300));
    assert!(demo.0.try_wait().unwrap().is_none(), "a refused write was quit past");
    assert_eq!(command(&mut io, "quit-request"), "ok");
    wait_for_success(&mut demo);
}

#[test]
fn settings_restart_to_update_waits_for_a_write_then_asks_about_a_new_draft() {
    let (_demo, mut io) = start_demo(None);
    assert!(command(&mut io, "settings open").starts_with('{'));
    assert_eq!(command(&mut io, "settings hold-write"), "ok 1");
    assert!(command(&mut io, "settings restart-update").contains("Waiting for Settings to finish saving"));
    // typed while the write was on its way: asked about before the update starts
    typed_trusted_senders(&mut io, "late@example.org");
    assert!(command(&mut io, "settings end-write ok").starts_with("ok"));
    let q = asks_save_editor(&mut io);
    assert!(q["ask_body"].as_str().unwrap().contains("restarts to update"), "{q}");
    assert!(q["ask_body"].as_str().unwrap().contains("Trusted senders"), "{q}");
    // Discard: the update starts (the demo profile has none to install, and says so)
    keys(&mut io, &ANSWER_DISCARD);
    let status = wait_until(Duration::from_secs(3), "the update step", || {
        let s = settings_json(&mut io)["status"].as_str().unwrap_or("").to_string();
        (!s.is_empty() && !s.contains("Waiting")).then_some(s)
    });
    assert!(status.contains("update") || status.contains("profile"), "{status}");
    assert_eq!(command(&mut io, "settings draft"), "none");
}

/// A press on a Settings control once its page has read its data (a slow runner reads the
/// demo's filters later) and the control is drawn. The window scrolls an off-screen control
/// into view itself ("not in view"); a blind scroll before the page's first frame would carry
/// a control at the top (Filters' New rule) out of view for good.
fn press_drawn(io: &mut BufReader<TcpStream>, key: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let last = command(io, &format!("settings press {key}"));
        if last.starts_with("ok") { return; }
        assert!(Instant::now() < deadline, "timed out pressing {key}: {last}");
        std::thread::sleep(Duration::from_millis(80));
    }
}

#[test]
fn settings_tag_rename_through_its_editor_refuses_a_taken_name_and_keeps_it_typed() {
    let (_demo, mut io) = start_demo(None);
    assert!(command(&mut io, "settings open").starts_with('{'));
    assert_eq!(command(&mut io, "settings tab folders"), "tab folders");
    press_drawn(&mut io, "folders.tag.edit:urgent");
    let rows = command(&mut io, "settings rows");
    assert!(rows.contains("tag.rename:urgent"), "the tag's editor opened: {rows}");
    // a name another tag has: refused by Save, said, and the typed name stays in the editor
    assert!(command(&mut io, "settings set tag.rename:urgent Work").starts_with("ok"));
    press_drawn(&mut io, "folders.save");
    let state = settings_json(&mut io);
    assert!(!state["status"].as_str().unwrap_or("").is_empty(), "the refusal is said: {state}");
    assert!(command(&mut io, "settings rows").contains("tag.rename:urgent"), "the editor stays open");
    // the typed name is still the editor's: closing it asks (the first Escape clears the warning)
    keys(&mut io, &["Escape", "Escape"]);
    let q = asks_save_editor(&mut io);
    assert_eq!(q["ask_body"], "Save or discard your changes before closing this editor.");
    keys(&mut io, &["Escape"]);
    // a free name: saved, the editor closes, the card shows it
    assert!(command(&mut io, "settings set tag.rename:urgent Urgent now").starts_with("ok"));
    press_drawn(&mut io, "folders.save");
    wait_until(Duration::from_secs(3), "the renamed tag", || {
        let rows = command(&mut io, "settings rows");
        (!rows.contains("tag.rename:urgent") && rows.contains("Urgent now")).then_some(())
    });
}

#[test]
fn settings_filter_editor_cancel_asks_and_its_answers_reach_the_filters_save_and_discard() {
    let (_demo, mut io) = start_demo(None);
    assert!(command(&mut io, "settings open").starts_with('{'));
    assert_eq!(command(&mut io, "settings tab filters"), "tab filters");
    press_drawn(&mut io, "server.rule.new");
    assert!(command(&mut io, "settings set server.rule.name Invoices").starts_with("ok"));
    // Cancel on the changed filter asks; Cancel there keeps it
    press_drawn(&mut io, "server.rule.close");
    let q = asks_save_editor(&mut io);
    assert_eq!(q["ask_body"], "Save or discard your changes before closing this editor.");
    keys(&mut io, &["Escape"]);
    assert!(command(&mut io, "settings rows").contains("server.rule.heading"), "kept open");
    // Save goes to the filter's own Save (the demo cannot save filters: it stays, said)
    press_drawn(&mut io, "server.rule.close");
    asks_save_editor(&mut io);
    keys(&mut io, &ANSWER_SAVE);
    std::thread::sleep(Duration::from_millis(200));
    let rows = command(&mut io, "settings rows");
    assert!(rows.contains("server.rule.heading") && rows.contains("Invoices"), "refused: the filter stays: {rows}");
    assert!(rows.contains("Sign in to save"), "{rows}");
    // Discard closes it without the filter
    keys(&mut io, &["Escape"]);
    press_drawn(&mut io, "server.rule.close");
    asks_save_editor(&mut io);
    keys(&mut io, &ANSWER_DISCARD);
    wait_until(Duration::from_secs(3), "the closed filter", || {
        (!command(&mut io, "settings rows").contains("server.rule.heading")).then_some(())
    });
}

// ------------------------------------------------------------ Settings, phase 1 round 3: keep
// editing puts the keyboard back in the draft (after a clicked Cancel, after the account
// switcher's Sign out), masked-address drafts, and the question's words.

fn field(io: &mut BufReader<TcpStream>, key: &str) -> Value {
    serde_json::from_str(&command(io, &format!("settings field {key}"))).unwrap_or_else(|_| panic!("field {key}"))
}

#[test]
fn settings_filter_cancel_clicked_then_the_questions_cancel_types_into_the_filter() {
    let (_demo, mut io) = start_demo(None);
    assert!(command(&mut io, "settings open").starts_with('{'));
    assert_eq!(command(&mut io, "settings tab filters"), "tab filters");
    press_drawn(&mut io, "server.rule.new");
    // typed into the name field (a click puts the keyboard there)
    press_drawn(&mut io, "server.rule.name");
    assert_eq!(command(&mut io, "type Invoices"), "ok");
    assert_eq!(field(&mut io, "server.rule.name")["text"], "Invoices");
    // the footer's Cancel, clicked: the question; its default answer (Cancel) by Enter
    press_drawn(&mut io, "server.rule.close");
    let q = asks_save_editor(&mut io);
    assert_eq!(q["ask_focus"], "Cancel", "{q}");
    assert_eq!(q["ask_body"], "Save or discard your changes before closing this editor.");
    keys(&mut io, &["Enter"]);
    assert_eq!(question(&mut io)["ask"], "None");
    // the keyboard is back in the name field, not on the Cancel that asked
    wait_until(Duration::from_secs(3), "the name field focused", || (field(&mut io, "server.rule.name")["focused"] == true).then_some(()));
    assert_eq!(command(&mut io, "type Z"), "ok");
    assert_eq!(field(&mut io, "server.rule.name")["text"], "InvoicesZ", "Z reached the draft");
}

#[test]
fn settings_sign_out_from_the_switcher_cancelled_at_the_draft_question_types_into_the_draft() {
    let (_demo, mut io) = start_demo(None);
    typed_trusted_senders(&mut io, "a@example.org");
    // the account switcher, clicked on the rail's avatar; its Sign out (the last item) by keys
    let at = command(&mut io, "menu rail-at");
    assert_eq!(command(&mut io, &format!("click {at}")), "ok");
    std::thread::sleep(Duration::from_millis(150));
    keys(&mut io, &["Up", "Enter"]);
    let q = wait_until(Duration::from_secs(3), "the Sign out question", || {
        let q = question(&mut io);
        (q["ask"].as_str().unwrap_or("").starts_with("Some(RemoveLogin") && q["ask_ready"] == true).then_some(q)
    });
    assert_eq!(q["ask_focus"], "Cancel", "{q}");
    // confirmed: the draft question comes next; its Cancel keeps editing
    keys(&mut io, &["Tab", "Enter"]);
    let q = asks_save_editor(&mut io);
    assert!(q["ask_body"].as_str().unwrap().contains("Trusted senders"), "{q}");
    keys(&mut io, &["Escape"]);
    assert_eq!(question(&mut io)["ask"], "None");
    assert_eq!(command(&mut io, "type c"), "ok");
    assert_eq!(command(&mut io, "settings draft"), "\"a@example.orgc\"", "typing reached the draft without a click");
}

fn masked_security(io: &mut BufReader<TcpStream>) {
    assert!(command(io, "settings open").starts_with('{'));
    assert_eq!(command(io, "settings tab security"), "tab security");
    assert_eq!(command(io, "settings masked-fixture"), "ok");
    let rows = command(io, "settings rows");
    assert!(rows.contains("server.masked.open:m0"), "the fixture's addresses: {rows}");
}

#[test]
fn settings_masked_description_is_asked_about_while_a_toggle_runs_and_quit_keeps_it_when_not_saved() {
    let (mut demo, mut io) = start_demo(None);
    masked_security(&mut io);
    press_drawn(&mut io, "server.masked.open:m0");
    assert_eq!(command(&mut io, "settings masked-fixture read"), "ok");
    press_drawn(&mut io, "server.masked.desc");
    assert_eq!(command(&mut io, "key End"), "ok");
    assert_eq!(command(&mut io, "type groceries"), "ok");
    assert_eq!(field(&mut io, "server.masked.desc")["text"], "Shop 0groceries");
    // another change on its way (a toggle's) is no save of the description: another address asks
    assert_eq!(command(&mut io, "settings masked-fixture busy"), "ok");
    press_drawn(&mut io, "server.masked.open:m1");
    let q = asks_save_editor(&mut io);
    assert_eq!(q["ask_body"], "Save or discard your changes before opening another editor.");
    keys(&mut io, &["Escape"]);
    wait_until(Duration::from_secs(3), "the description focused", || (field(&mut io, "server.masked.desc")["focused"] == true).then_some(()));
    assert_eq!(command(&mut io, "type !"), "ok");
    assert_eq!(field(&mut io, "server.masked.desc")["text"], "Shop 0groceries!");
    assert_eq!(command(&mut io, "settings masked-fixture idle"), "ok");
    // quit: the question says mdmail quits and lists the draft; its Save cannot write it (the
    // demo has no server): mdmail stays with the text
    assert_eq!(command(&mut io, "quit-request"), "ok");
    let q = asks_save_editor(&mut io);
    let body = q["ask_body"].as_str().unwrap();
    assert!(body.starts_with("Save or discard what you typed before mdmail quits."), "{q}");
    assert!(body.contains("Masked address description (Password & sign-in)"), "{q}");
    keys(&mut io, &ANSWER_SAVE);
    std::thread::sleep(Duration::from_millis(400));
    assert!(demo.0.try_wait().unwrap().is_none(), "quit went on without the description saved");
    assert_eq!(field(&mut io, "server.masked.desc")["text"], "Shop 0groceries!");
    // asked again; Discard quits
    assert_eq!(command(&mut io, "quit-request"), "ok");
    asks_save_editor(&mut io);
    keys(&mut io, &ANSWER_DISCARD);
    wait_for_success(&mut demo);
}

#[test]
fn settings_new_masked_address_cancel_asks_when_typed_and_keeps_editing() {
    let (_demo, mut io) = start_demo(None);
    masked_security(&mut io);
    press_drawn(&mut io, "server.masked.new");
    press_drawn(&mut io, "server.masked.newsite");
    assert_eq!(command(&mut io, "type shop.example"), "ok");
    press_drawn(&mut io, "server.masked.cancel");
    let q = asks_save_editor(&mut io);
    assert_eq!(q["ask_body"], "Save or discard your changes before closing this editor.");
    keys(&mut io, &["Escape"]);
    wait_until(Duration::from_secs(3), "the website focused", || (field(&mut io, "server.masked.newsite")["focused"] == true).then_some(()));
    assert_eq!(command(&mut io, "type /x"), "ok");
    assert_eq!(field(&mut io, "server.masked.newsite")["text"], "shop.example/x");
    // Discard: emptied and closed
    press_drawn(&mut io, "server.masked.cancel");
    asks_save_editor(&mut io);
    keys(&mut io, &ANSWER_DISCARD);
    wait_until(Duration::from_secs(3), "the closed form", || (!command(&mut io, "settings rows").contains("server.masked.newsite")).then_some(()));
}

