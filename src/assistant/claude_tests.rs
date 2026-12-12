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
