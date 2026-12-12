#![cfg(windows)]

//! Exercises a real worker hop through a demo copy of mdmail, with no mail account.
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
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

fn start_demo() -> (Demo, BufReader<TcpStream>) {
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let mut demo = Demo(Command::new(env!("CARGO_BIN_EXE_mdmail"))
        .env("MDMAIL_PROFILE", format!("test-quit-{}-{port}", std::process::id()))
        .env("MDMAIL_AUTOMATION", "1")
        .env("MDMAIL_AUTOMATION_PORT", port.to_string())
        .env("MDMAIL_DEMO", "mockups")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn().unwrap());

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
    let (mut demo, mut io) = start_demo();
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
    let (mut demo, mut io) = start_demo();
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
