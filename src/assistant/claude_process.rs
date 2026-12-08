//! Process ownership for Claude Code. A running CLI and its bridge go down together on Stop.
use std::io;
use std::process::{Child, Command, ExitStatus};

pub(super) fn hidden(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

/// Spawns `command`, retrying while Linux says "Text file busy": the executable was just written
/// (a copy for launch, a test's fake CLI) and a child another thread forked meanwhile still holds
/// the write handle until it execs.
fn spawn(command: &mut Command) -> io::Result<Child> {
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(10 * tries));
            }
            result => return result,
        }
    }
}

pub(super) struct Process {
    pub child: Child,
    finished: bool,
    #[cfg(windows)]
    tree: Option<Job>,
}

impl Process {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        hidden(command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        let tree = Job::new().ok();
        let child = spawn(command)?;
        #[cfg(windows)]
        let tree = tree.filter(|job| job.add(&child).is_ok());
        Ok(Self { child, finished: false, #[cfg(windows)] tree })
    }

    pub fn status(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        self.finished |= status.is_some();
        Ok(status)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = self.tree.take() {
            drop(job); // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        } else if !self.finished {
            // Some app hosts disallow nested jobs. The built-in tree kill is the fallback.
            let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from);
            let exe = root.map(|p| p.join("System32/taskkill.exe")).unwrap_or_else(|| "taskkill.exe".into());
            let pid = self.child.id().to_string();
            let _ = hidden(&mut Command::new(exe)).args(["/PID", &pid, "/T", "/F"]).output();
        }
        #[cfg(unix)]
        {
            unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
            // A negative pid addresses the isolated process group created at spawn.
            if let Ok(pid) = i32::try_from(self.child.id()) { unsafe { kill(-pid, 9); } }
        }
        if !self.finished {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(windows)]
struct Job(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    fn new() -> windows::core::Result<Self> {
        use windows::Win32::System::JobObjects::*;
        let job = Self(unsafe { CreateJobObjectW(None, windows::core::PCWSTR::null())? });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(job.0, JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32)?;
        }
        Ok(job)
    }

    fn add(&self, child: &Child) -> windows::core::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::HANDLE, System::JobObjects::AssignProcessToJobObject};
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn a_spawn_waits_out_text_file_busy() {
    use std::{fs, io::Write, os::unix::fs::PermissionsExt};
    let dir = std::env::temp_dir().join(format!("mdmail-busy-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cli.sh");
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    // the write handle stays open for a moment, as in a child forked while it was written
    let held = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(file);
    });
    let mut child = spawn(&mut Command::new(&path)).expect("the spawn retries until the file is free");
    assert!(child.wait().unwrap().success());
    held.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}
