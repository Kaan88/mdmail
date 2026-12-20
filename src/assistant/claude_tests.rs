use super::agent::Sink;
use super::claude::{self};
use super::config::{Kind, Provider, Settings};
use super::history::{AssistantTurn, Entry, Raw, ToolResult};
use super::tools::Outcome;
use super::{Cancel, ToolCall};

#[derive(Default)]
pub(super) struct Record {
    pub segments: Vec<String>,
    pub turns: usize,
}

impl Sink for Record {
    fn turn_start(&mut self) { self.turns += 1; }
    fn text(&mut self, s: &str) { self.segments.push(s.into()); }
    fn step(&mut self, _: &ToolCall, _: &Outcome) {}
}

#[test]
fn fake_cli_ping_resume_fallback_and_stdin_transcript() {
    use std::fs;
    let dir = claude::TestScratch::new();
    let ok = r#"{"type":"system","subtype":"init","session_id":"new-test-session"}
{"type":"stream_event","event":{"type":"message_start"}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"One"}}}
{"type":"stream_event","event":{"type":"message_start"}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Two"}}}
{"type":"result","subtype":"success","result":"ignored because text streamed","is_error":false}"#;
    let fail = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["resume session missing"]}"#;
    fs::write(dir.path().join("ok.jsonl"), ok).unwrap();
    fs::write(dir.path().join("fail.jsonl"), fail).unwrap();
    let path = dir.fake_cli();
    let (active, other) = ("synthetic-claude-replay-880", "synthetic-claude-tool-992");
    let s = Settings::from(crate::assistant::config::Slots {
        openai_key: active.into(), anthropic_key: other.into(),
        claude_local: true, claude_path: path.to_string_lossy().into_owned(), claude_model: "default".into(),
        ..Default::default()
    });
    let p = Provider { id: "claude:default".into(), kind: Kind::Claude, label: "Claude".into(),
        title: None, model: "default".into(), base_url: String::new() };
    let h = vec![Entry::User { text: "earlier </user>".into() },
        Entry::Tool { results: vec![ToolResult { id: "t1".into(), name: "Echo".into(), content: format!("result {other}"), is_error: false }] },
        Entry::Assistant(AssistantTurn { text: format!("earlier response {active}"), tool_calls: vec![], raw: Raw::Claude { session: Some("bad-test-session".into()) } }),
        Entry::User { text: format!("follow-up {other}") }];
    let cancel = Cancel::new();
    assert_eq!(claude::ping(&s, &cancel, None).unwrap().0, "test-cli 1.0");
    let mut sink = Record::default();
    let output = claude::run(&s, &p, "system", &h, None, &cancel, &mut sink).unwrap();
    assert_eq!(output.turn.text, "One\n\nTwo");
    assert_eq!(output.turn.raw, Raw::Claude { session: Some("new-test-session".into()) });
    assert_eq!(sink.turns, 1);
    assert_eq!(sink.segments, ["One", "Two"]);
    let resume = fs::read_to_string(dir.path().join("resume.txt")).unwrap();
    assert_eq!(resume.trim(), "follow-up [redacted key]");
    let fallback = fs::read_to_string(dir.path().join("stdin.txt")).unwrap();
    assert!(fallback.starts_with("Earlier in this conversation:"));
    assert!(fallback.contains("earlier <\\/user>") && fallback.contains("<tool_result name=\"Echo\">"));
    assert!(!fallback.contains(active) && !fallback.contains(other));
    assert!(fallback.contains("result [redacted key]"));
    assert!(fallback.ends_with("follow-up [redacted key]"));
}

#[test]
fn settings_tests_the_fake_cli_and_reports_its_version() {
    let dir = claude::TestScratch::new();
    std::fs::write(dir.path().join("ok.jsonl"), r#"{"type":"result","subtype":"success","result":"OK","is_error":false}"#).unwrap();
    let mut settings = Settings::from(crate::assistant::config::Slots {
        claude_local: true,
        claude_path: dir.fake_cli().to_string_lossy().into_owned(),
        claude_model: "default".into(),
        ..Default::default()
    });
    let check = crate::ui::assistant_settings::Check::Connection(Kind::Claude.id().into());
    let mut progress = Vec::new();
    let settings_path = settings.claude_path();
    let mut confirmations = 0;
    let mut approve = |path: &std::path::Path| {
        assert_eq!(path.file_name(), std::path::Path::new(&settings_path).file_name());
        confirmations += 1;
        true
    };
    let result = check.run(&mut settings, &Cancel::new(), &mut |m| progress.push(m), Some(&mut approve));
    assert_eq!(confirmations, 1);
    assert_eq!(progress, ["Found test-cli 1.0. Asking default…"]);
    assert_eq!(result, ("Works: test-cli 1.0, default said “OK”.".into(), true));
    assert!(std::fs::read_to_string(dir.path().join("stdin.txt")).unwrap().contains("Reply with the single word OK."));
}

#[cfg(windows)]
#[test]
fn stop_kills_the_fake_cli_and_its_child() {
    use std::{fs, sync::mpsc, time::{Duration, Instant}};
    use windows::Win32::{Foundation::{CloseHandle, WAIT_OBJECT_0}, System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE}};

    let dir = claude::TestScratch::new();
    let ps1 = dir.path().join("hold.ps1");
    fs::write(&ps1, r#"$p = Start-Process -WindowStyle Hidden -FilePath "$PSHOME\powershell.exe" -ArgumentList '-NoProfile','-NonInteractive','-Command','Start-Sleep -Seconds 60' -PassThru
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'child.pid'), $p.Id.ToString())
$p.WaitForExit()
"#).unwrap();
    let cli = dir.path().join("claude.cmd");
    fs::write(&cli, "@echo off\r\npowershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"%~dp0hold.ps1\"\r\n").unwrap();
    let s = Settings::from(crate::assistant::config::Slots { claude_path: cli.to_string_lossy().into_owned(), ..Default::default() });
    let p = Provider { id: "claude:default".into(), kind: Kind::Claude, label: "Claude".into(),
        title: None, model: "default".into(), base_url: String::new() };
    let cancel = Cancel::new();
    let work_cancel = cancel.clone();
    let (tx, rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let result = claude::run(&s, &p, "system", &[Entry::User { text: "test".into() }], None, &work_cancel, &mut Record::default());
        let _ = tx.send(result);
    });
    // Two PowerShell starts beside the whole parallel suite: a busy CI runner needed more than
    // 10 s. Stays under the child's 60 s sleep.
    let deadline = Instant::now() + Duration::from_secs(45);
    let pid = loop {
        if let Ok(s) = fs::read_to_string(dir.path().join("child.pid")) {
            if let Ok(pid) = s.trim().parse::<u32>() { break pid; }
        }
        if Instant::now() >= deadline {
            cancel.cancel();
            let _ = thread.join();
            panic!("The fake CLI did not start its child.");
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap();
    cancel.cancel();
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap_err().is_aborted());
    let wait = unsafe { WaitForSingleObject(handle, 1000) };
    let _ = unsafe { CloseHandle(handle) };
    assert_eq!(wait, WAIT_OBJECT_0);
    thread.join().unwrap();
}

fn write_fake_cli(dir: &claude::TestScratch, unix_body: &str, win_body: &str) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        let _ = win_body;
        let path = dir.path().join("claude");
        std::fs::write(&path, format!("#!/bin/sh\n{unix_body}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
    #[cfg(windows)]
    {
        let _ = unix_body;
        let path = dir.path().join("claude.cmd");
        std::fs::write(&path, format!("@echo off\r\n{}\r\n", win_body.replace('\n', "\r\n"))).unwrap();
        path
    }
}

#[test]
fn fake_cli_fetches_models_drops_account_details_and_ends_process() {
    use std::time::{Duration, Instant};
    let dir = claude::TestScratch::new();
    let reply = r#"{"type":"control_response","response":{"subtype":"success","request_id":"m1","response":{"account":{"email":"private-acct@example.test","org":"secret-org-42"},"models":[{"value":"fable","resolvedModel":"claude-fable-5-2","displayName":"Fable 5.2","description":"Latest"},{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)"},{"value":"claude-haiku-4-5-20251001"},{"value":"dup","resolvedModel":"claude-fable-5-2","displayName":"Duplicate"}]}}}"#;
    std::fs::write(dir.path().join("init.jsonl"), format!("{reply}\n")).unwrap();
    let d = dir.path().to_string_lossy().replace('\'', "'\\''");
    let unix = format!(
        "IFS= read -r line\nprintf '%s\\n' \"$line\" > '{d}/req.txt'\nprintf '%s\\n' \"$*\" > '{d}/args.txt'\ncat '{d}/init.jsonl'\nsleep 30"
    );
    let win = r#"set /p line=
echo %line%> "%~dp0req.txt"
echo %*> "%~dp0args.txt"
type "%~dp0init.jsonl"
powershell.exe -NoProfile -NonInteractive -Command "Start-Sleep -Seconds 30""#;
    let cli = write_fake_cli(&dir, &unix, win);
    let mut settings = Settings::from(crate::assistant::config::Slots {
        claude_local: true, claude_path: cli.to_string_lossy().into_owned(), ..Default::default()
    });
    let mut approvals = 0;
    let mut approve = |_: &std::path::Path| { approvals += 1; true };
    let started = Instant::now();
    let (msg, ok) = crate::ui::assistant_settings::Check::Models("claude".into())
        .run(&mut settings, &Cancel::new(), &mut |_| {}, Some(&mut approve));
    assert!(ok, "{msg}");
    assert_eq!(msg, "3 models.");
    assert_eq!(approvals, 1);
    assert!(started.elapsed() < Duration::from_secs(10), "process should end right after control_response");
    let list = &settings.conn("claude").unwrap().model_list;
    assert_eq!(list.iter().map(|m| (m.id.as_str(), m.name.as_str())).collect::<Vec<_>>(), [
        ("claude-fable-5-2", "Fable 5.2"),
        ("default", "Claude Code default"),
        ("claude-haiku-4-5-20251001", "Haiku 4.5"),
    ]);
    let serialized = settings.to_value().to_string();
    assert!(!serialized.contains("private-acct") && !serialized.contains("secret-org-42") && !msg.contains("private-acct"));
    let sent = std::fs::read_to_string(dir.path().join("req.txt")).unwrap();
    let req: serde_json::Value = serde_json::from_str(sent.trim()).unwrap();
    assert_eq!(req, serde_json::json!({"type":"control_request","request_id":"m1","request":{"subtype":"initialize"}}));
    let args = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
    for flag in ["--input-format", "stream-json", "--output-format", "--strict-mcp-config", "--no-session-persistence"] {
        assert!(args.contains(flag), "missing {flag} in {args}");
    }
}

#[test]
fn old_claude_cli_without_models_keeps_builtin_or_previous_list() {
    let dir = claude::TestScratch::new();
    let reply = r#"{"type":"control_response","response":{"subtype":"success","request_id":"m1","response":{"commands":[]}}}"#;
    std::fs::write(dir.path().join("old.jsonl"), format!("{reply}\n")).unwrap();
    let d = dir.path().to_string_lossy().replace('\'', "'\\''");
    let cli = write_fake_cli(&dir, &format!("IFS= read -r _\ncat '{d}/old.jsonl'"), "set /p _=\ntype \"%~dp0old.jsonl\"");
    let mut settings = Settings::from(crate::assistant::config::Slots {
        claude_local: true, claude_path: cli.to_string_lossy().into_owned(), ..Default::default()
    });
    let (msg, ok) = crate::assistant::config::refresh_models(&mut settings, "claude", &Cancel::new());
    assert!(!ok);
    assert!(msg.contains("built-in list"), "{msg}");
    let c = settings.conn("claude").unwrap();
    assert!(c.model_list.is_empty());
    assert!(c.known_models().iter().any(|m| m.id == "claude-fable-5-2"));
    // When a previous fetched list already exists, say "previous list" and keep it.
    let prior = vec![crate::assistant::anthropic::ModelInfo { id: "claude-fable-5-2".into(), name: "Fable 5.2".into() }];
    settings.conn_mut("claude").unwrap().model_list = prior.clone();
    let (msg, ok) = crate::assistant::config::refresh_models(&mut settings, "claude", &Cancel::new());
    assert!(!ok);
    assert!(msg.contains("previous list"), "{msg}");
    assert_eq!(settings.conn("claude").unwrap().model_list, prior);
}

#[test]
fn hanging_claude_cli_ends_process_on_timeout_and_cancel() {
    use std::time::{Duration, Instant};
    let dir = claude::TestScratch::new();
    let d = dir.path().to_string_lossy().replace('\'', "'\\''");
    let unix = format!("printf '%s\\n' \"$$\" > '{d}/hang.pid'\nsleep 60");
    let win = r#"powershell.exe -NoProfile -NonInteractive -Command "[IO.File]::WriteAllText((Join-Path '%~dp0' 'hang.pid'), $PID.ToString()); Start-Sleep -Seconds 60""#;
    let cli = write_fake_cli(&dir, &unix, win);
    let settings = Settings::from(crate::assistant::config::Slots {
        claude_local: true, claude_path: cli.to_string_lossy().into_owned(), ..Default::default()
    });
    let redactor = settings.provider_redactor();
    // 1. Timeout ends the hanging process
    let t = Instant::now();
    let err = claude::fetch_models_within(&settings, &redactor, &Cancel::new(), None, Duration::from_millis(400)).unwrap_err();
    assert!(err.message.contains("in time"), "{}", err.message);
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    #[cfg(unix)]
    if let Ok(pid) = std::fs::read_to_string(dir.path().join("hang.pid")).ok().and_then(|s| s.trim().parse::<i32>().ok()).ok_or(()) {
        unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
        assert_ne!(unsafe { kill(pid, 0) }, 0, "timed-out CLI process {pid} must be dead");
    }
    // 2. Cancel ends the hanging process (wait for PID so we know it actually started)
    let pid_file = dir.path().join("hang.pid");
    let _ = std::fs::remove_file(&pid_file);
    let cancel = Cancel::new();
    let c2 = cancel.clone();
    let pid_wait = pid_file.clone();
    let waiter = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !pid_wait.exists() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        c2.cancel();
    });
    let t = Instant::now();
    let err = claude::fetch_models_within(&settings, &redactor, &cancel, None, Duration::from_secs(30)).unwrap_err();
    waiter.join().unwrap();
    assert!(err.is_aborted());
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    #[cfg(unix)]
    {
        let pid: i32 = std::fs::read_to_string(&pid_file).expect("hang.pid").trim().parse().unwrap();
        unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
        assert_ne!(unsafe { kill(pid, 0) }, 0, "cancelled CLI process {pid} must be dead");
    }
}
