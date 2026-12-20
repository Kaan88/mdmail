//! Claude Code's local provider (3.5). There is no Node helper or separate bridge installation.
use super::agent::Sink;
use super::anthropic::ModelInfo;
use super::bridge::{self, Server};
use super::claude_process::Process;
use super::config::{Provider, Settings};
use super::history::{AssistantTurn, ChatOutcome, Entry, Raw};
use super::tools::{self, Approve, Ctx, Outcome};
use super::{Cancel, ProviderError, ToolCall};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{atomic::Ordering, mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(25);
const SCRATCH_PREFIX: &str = "mdmail-claude-";
const LEASE: &str = ".lease";
const SWEEP_LOCK: &str = "mdmail-claude-sweep.lock";
const PROJECT_OWNER: &str = ".mdmail-owned-project";
const LEGACY_PROJECT_SWEEP: &str = "claude-legacy-projects-v1";
const UNLEASED_GRACE: Duration = Duration::from_secs(24 * 60 * 60);
const NOT_FOUND: &str = "Claude Code wasn't found. Set its executable path in the assistant settings.";

fn io_error(e: io::Error) -> ProviderError { ProviderError::new(format!("Could not run Claude Code: {e}")) }

pub(super) fn find(path: &str) -> Result<PathBuf, ProviderError> {
    let explicit = Path::new(path.trim());
    #[cfg(test)]
    {
        // Unit tests may pass only our temporary CLI fixtures. A default or empty path
        // must never fall through to the account's real Claude Code installation.
        let allowed = explicit.parent().is_some_and(|dir| {
            dir.parent() == Some(std::env::temp_dir().as_path())
                && dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("mdmail-claude-"))
        });
        if !allowed { return Err(ProviderError::new(NOT_FOUND)); }
    }
    if !path.trim().is_empty() {
        if !explicit.is_absolute() || !explicit.is_file() || (cfg!(windows) && !windows_cli(explicit)) {
            return Err(ProviderError::new("The configured Claude executable must be an existing absolute path."));
        }
        return explicit.canonicalize().map_err(io_error);
    }
    discover()
}

#[cfg(test)]
fn discover() -> Result<PathBuf, ProviderError> { Err(ProviderError::new(NOT_FOUND)) }

fn windows_cli(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ["exe", "cmd", "bat"].iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

#[cfg(not(test))]
fn discover() -> Result<PathBuf, ProviderError> {
    let cwd = std::env::current_dir().and_then(|p| p.canonicalize()).ok();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = std::env::split_paths(&path).filter(|p| p.is_absolute())
        .filter_map(|p| p.canonicalize().ok()).filter(|p| Some(p) != cwd.as_ref()).collect();
    if let Some(home) = user_home() {
        if let Ok(dir) = home.join(".local").join("bin").canonicalize() {
            if Some(&dir) != cwd.as_ref() { dirs.push(dir); }
        }
    }
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd", "claude.bat"] } else { &["claude"] };
    for name in names {
        for dir in &dirs {
            let path = dir.join(name);
            if path.is_file() { return path.canonicalize().map_err(io_error); }
        }
    }
    Err(ProviderError::new(NOT_FOUND))
}

#[cfg(not(test))]
fn user_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

#[cfg(not(test))]
fn sweep_root(_: &Path) -> PathBuf { crate::platform::data_dir() }

#[cfg(test)]
fn sweep_root(temp: &Path) -> PathBuf { temp.to_path_buf() }

fn scratch_guard(temp: &Path) -> io::Result<fs::File> { lock_sweep_root(&sweep_root(temp)) }

fn lock_sweep_root(root: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(root)?;
    let file = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(root.join(SWEEP_LOCK))?;
    file.lock()?;
    Ok(file)
}

struct Scratch(PathBuf, Mutex<Option<fs::File>>);

impl Scratch {
    fn new() -> io::Result<Self> { Self::new_in(&std::env::temp_dir()) }

    fn new_in(temp: &Path) -> io::Result<Self> {
        let _claim = scratch_guard(temp)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        #[cfg(not(unix))]
        builder.recursive(false);
        for _ in 0..4 {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).map_err(|_| io::Error::other("Could not create a private temporary folder."))?;
            let key: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let path = temp.join(format!("{SCRATCH_PREFIX}{key}"));
            match builder.create(&path) {
                Ok(()) => {
                    let lease = fs::OpenOptions::new().read(true).write(true).create_new(true).open(path.join(LEASE))
                        .and_then(|lease| { lease.lock()?; Ok(lease) });
                    match lease {
                        Ok(lease) => return Ok(Self(path, Mutex::new(Some(lease)))),
                        Err(error) => {
                            let _ = fs::remove_dir_all(path);
                            return Err(error);
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("Could not create a private temporary folder."))
    }
}

impl Scratch {
    fn cleanup(&self) {
        drop(self.1.lock().unwrap_or_else(|e| e.into_inner()).take());
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Drop for Scratch {
    fn drop(&mut self) { self.cleanup(); }
}

#[cfg(test)]
pub(super) struct TestScratch(Scratch);

#[cfg(test)]
impl TestScratch {
    pub fn new() -> Self { Self(Scratch::new().unwrap()) }
    pub fn path(&self) -> &Path { &self.0.0 }

    pub fn fake_cli(&self) -> PathBuf {
        #[cfg(windows)]
        let (file, script) = ("claude.cmd", r#"@echo off
if "%~1"=="--version" (
  echo test-cli 1.0
  exit /b 0
)
for %%A in (%*) do if "%%~A"=="--resume" goto resume
set "MDMAIL_TEST_STDIN=%~dp0stdin.txt"
powershell.exe -NoProfile -NonInteractive -Command "[IO.File]::WriteAllText($env:MDMAIL_TEST_STDIN, [Console]::In.ReadToEnd())"
type "%~dp0ok.jsonl"
exit /b 0
:resume
set "MDMAIL_TEST_STDIN=%~dp0resume.txt"
powershell.exe -NoProfile -NonInteractive -Command "[IO.File]::WriteAllText($env:MDMAIL_TEST_STDIN, [Console]::In.ReadToEnd())"
type "%~dp0fail.jsonl"
exit /b 1
"#);
        #[cfg(unix)]
        let (file, script) = ("claude", r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "test-cli 1.0"
  exit 0
fi
dir="$(dirname "$0")"
for arg do
  if [ "$arg" = "--resume" ]; then
    cat > "$dir/resume.txt"
    cat "$dir/fail.jsonl"
    exit 1
  fi
done
cat > "$dir/stdin.txt"
cat "$dir/ok.jsonl"
"#);
        let path = self.path().join(file);
        #[cfg(windows)]
        let script = script.replace('\n', "\r\n");
        #[cfg(unix)]
        let script = script.replace("dir=\"$(dirname \"$0\")\"", &format!("dir='{}'", self.path().to_string_lossy().replace('\'', "'\\''")));
        fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    }
}

#[derive(Default)]
pub(super) struct Session {
    workspace: Option<Arc<Workspace>>,
}

struct Workspace {
    scratch: Scratch,
    cwd: PathBuf,
    project: Option<PathBuf>,
    #[cfg(test)]
    home: Option<PathBuf>,
    active: Mutex<Option<Cancel>>,
    finished: Mutex<()>,
}

fn workspaces() -> &'static Mutex<(bool, Vec<Weak<Workspace>>)> {
    static LIVE: OnceLock<Mutex<(bool, Vec<Weak<Workspace>>)>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new((false, vec![])))
}

/// Cancel a running Claude process and let its process-tree guard finish before cleaning files.
pub(crate) fn shutdown() {
    let mut live = workspaces().lock().unwrap_or_else(|e| e.into_inner());
    live.0 = true;
    for workspace in live.1.iter().filter_map(Weak::upgrade) {
        if let Some(cancel) = workspace.active.lock().unwrap_or_else(|e| e.into_inner()).as_ref() { cancel.cancel(); }
        let _finished = workspace.finished.lock().unwrap_or_else(|e| e.into_inner());
        workspace.cleanup();
    }
}

fn canonical_cwd(scratch: &Scratch) -> io::Result<PathBuf> {
    let cwd = scratch.0.join("cwd");
    fs::create_dir(&cwd)?;
    Ok(ordinary_path(cwd.canonicalize()?))
}

fn ordinary_path(absolute: PathBuf) -> PathBuf {
    // Child processes see the ordinary Windows path spelling, without the verbatim prefix.
    #[cfg(windows)]
    if let Some(s) = absolute.to_str() {
        if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(drive) = s.strip_prefix(r"\\?\") {
            if drive.as_bytes().get(1) == Some(&b':') { return PathBuf::from(drive); }
        }
    }
    absolute
}

fn scratch_name(name: &str) -> bool {
    name.strip_prefix(SCRATCH_PREFIX).is_some_and(|key| key.len() == 32 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn project_path(cwd: &Path, home: &Path) -> Option<PathBuf> {
    let path = cwd.to_str()?;
    // Claude versions hash longer slugs. Disable session persistence if the exact key is unknown.
    if path.encode_utf16().count() > 200 || !home.is_absolute() { return None; }
    let slug: String = path.encode_utf16().map(|ch| {
        u8::try_from(ch).ok().filter(u8::is_ascii_alphanumeric).map_or('-', char::from)
    }).collect();
    let nonce = cwd.parent()?.file_name()?.to_str()?;
    if !scratch_name(nonce) || !slug.ends_with(&format!("{nonce}-cwd")) { return None; }
    let config = home.join(".claude");
    let projects = config.join("projects");
    for dir in [&config, &projects] {
        if !plain_dir(dir) && !fs::symlink_metadata(dir).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            return None;
        }
    }
    Some(projects.join(slug))
}

fn plain_dir(path: &Path) -> bool {
    let Ok(info) = fs::symlink_metadata(path) else { return false; };
    if !info.is_dir() || info.file_type().is_symlink() { return false; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 { return false; }
    }
    true
}

fn owned_project(path: &Path, scratch_name: &str) -> bool {
    if !plain_dir(path) { return false; }
    let marker = path.join(PROJECT_OWNER);
    fs::symlink_metadata(&marker).is_ok_and(|info| info.is_file() && info.len() == scratch_name.len() as u64)
        && fs::read_to_string(marker).is_ok_and(|contents| contents == scratch_name)
}

fn claim_project(cwd: &Path, home: &Path) -> Option<PathBuf> {
    let project = project_path(cwd, home)?;
    let nonce = cwd.parent()?.file_name()?.to_str()?;
    let projects = project.parent()?;
    fs::create_dir_all(projects).ok()?;
    if !plain_dir(projects) || !plain_dir(projects.parent()?) { return None; }
    fs::create_dir(&project).ok()?; // An existing project belongs to someone else.
    let marker = project.join(PROJECT_OWNER);
    use std::io::Write;
    if fs::OpenOptions::new().write(true).create_new(true).open(marker).and_then(|mut file| file.write_all(nonce.as_bytes())).is_err() {
        return None;
    }
    Some(project)
}

fn legacy_project(path: &Path, cwd: &Path) -> bool {
    if !plain_dir(path) { return false; }
    let Ok(entries) = fs::read_dir(path) else { return false; };
    let mut transcripts = 0;
    for entry in entries {
        let Ok(entry) = entry else { return false; };
        let file = entry.path();
        let uuid = file.file_stem().and_then(|s| s.to_str()).is_some_and(|s| {
            s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if [8,13,18,23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() })
        });
        if !uuid || file.extension().is_none_or(|e| e != "jsonl") || transcripts >= 32
            || !fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file() && meta.len() <= 16_000_000) { return false; }
        let Ok(input) = fs::File::open(&file) else { return false; };
        let mut matches = false;
        for line in BufReader::new(input).lines() {
            let Ok(line) = line else { return false; };
            let Ok(value) = serde_json::from_str::<Value>(&line) else { return false; };
            if let Some(dir) = value["cwd"].as_str() {
                if Path::new(dir) != cwd { return false; }
                matches |= matches!(value["type"].as_str(), Some("user" | "assistant"));
            }
        }
        if !matches { return false; }
        transcripts += 1;
    }
    transcripts != 0
}

/// Remove abandoned work sent to Claude on a previous launch. A locked scratch
/// lease belongs to another live instance, even if it uses a different profile.
pub(crate) fn sweep_startup() {
    #[cfg(not(test))]
    sweep(&std::env::temp_dir(), user_home().as_deref());
}

fn sweep(temp: &Path, home: Option<&Path>) {
    let Ok(temp) = temp.canonicalize().map(ordinary_path) else { return };
    let Ok(_claim) = scratch_guard(&temp) else { return };
    use sha2::{Digest, Sha256};
    let scope = crate::hex_lower(Sha256::digest(temp.as_os_str().as_encoded_bytes()));
    let migration = sweep_root(&temp).join(format!("{LEGACY_PROJECT_SWEEP}-{scope}"));
    let migrate = !migration.exists();
    let mut deferred = false;
    let mut names = std::collections::HashSet::new();
    if let Ok(entries) = fs::read_dir(&temp) {
        names.extend(entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| scratch_name(name)));
    }
    if let Some(home) = home {
        let config = home.join(".claude");
        let projects = config.join("projects");
        if plain_dir(&config) && plain_dir(&projects) {
            if let Ok(entries) = fs::read_dir(projects) {
                for entry in entries.flatten() {
                    let file_name = entry.file_name();
                    let Some(slug) = file_name.to_str() else { continue };
                    let Some((_, key)) = slug.rsplit_once(SCRATCH_PREFIX) else { continue };
                    let Some(key) = key.strip_suffix("-cwd") else { continue };
                    let name = format!("{SCRATCH_PREFIX}{key}");
                    let cwd = temp.join(&name).join("cwd");
                    if scratch_name(&name) && project_path(&cwd, home).as_deref() == Some(entry.path().as_path())
                        && (owned_project(&entry.path(), &name) || (migrate && legacy_project(&entry.path(), &cwd))) {
                        names.insert(name);
                    }
                }
            }
        }
    }
    for name in names {
        let scratch = temp.join(&name);
        let lease = match fs::symlink_metadata(&scratch) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Ok(info) if plain_dir(&scratch) => {
                let lease_path = scratch.join(LEASE);
                match fs::symlink_metadata(&lease_path) {
                    Ok(meta) if meta.is_file() => {
                        let Ok(file) = fs::OpenOptions::new().read(true).write(true).open(lease_path) else { continue };
                        if file.try_lock().is_err() { deferred = true; continue; }
                        Some(file)
                    }
                    // Old installations left no lease. Allow a grace period for their scratch
                    // and for a second instance that is still creating its lease.
                    Err(e) if e.kind() == io::ErrorKind::NotFound
                        && info.modified().ok().and_then(|time| time.elapsed().ok()).is_some_and(|age| age >= UNLEASED_GRACE) => None,
                    _ => { deferred = true; continue; },
                }
            }
            _ => continue,
        };
        let cwd = scratch.join("cwd");
        if let Some(project) = home.and_then(|home| project_path(&cwd, home)) {
            if migrate && !owned_project(&project, &name) && legacy_project(&project, &cwd) {
                let result = fs::OpenOptions::new().write(true).create_new(true).open(project.join(PROJECT_OWNER))
                    .and_then(|mut file| file.write_all(name.as_bytes()));
                deferred |= result.is_err();
            }
            if owned_project(&project, &name) { let _ = fs::remove_dir_all(project); }
        }
        drop(lease);
        if plain_dir(&scratch) { let _ = fs::remove_dir_all(scratch); }
    }
    if migrate && !deferred && home.is_some() { let _ = fs::OpenOptions::new().write(true).create_new(true).open(migration); }
}

impl Workspace {
    fn new(home: Option<&Path>) -> io::Result<Arc<Self>> {
        let scratch = Scratch::new()?;
        let cwd = canonical_cwd(&scratch)?;
        let project = home.and_then(|home| claim_project(&cwd, home));
        let workspace = Arc::new(Self { scratch, cwd, project, active: Mutex::new(None), finished: Mutex::new(()),
            #[cfg(test)]
            home: home.map(Path::to_path_buf),
        });
        let mut live = workspaces().lock().unwrap_or_else(|e| e.into_inner());
        if live.0 { return Err(io::Error::other("The app is closing.")); }
        live.1.retain(|w| w.strong_count() > 0);
        live.1.push(Arc::downgrade(&workspace));
        Ok(workspace)
    }

    fn cleanup(&self) {
        if let Some(project) = &self.project {
            if let Some(projects) = project.parent() {
                if let Some(config) = projects.parent() {
                    if config.file_name().is_some_and(|s| s == ".claude") && projects.file_name().is_some_and(|s| s == "projects")
                        && plain_dir(config) && plain_dir(projects)
                        && self.scratch.0.file_name().and_then(|name| name.to_str()).is_some_and(|name| owned_project(project, name)) {
                        let _ = fs::remove_dir_all(project);
                    }
                }
            }
        }
        self.scratch.cleanup();
    }
}

impl Drop for Workspace {
    fn drop(&mut self) { self.cleanup(); }
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: std::time::SystemTime,
    volume: u64,
    id: u64,
}

fn file_stamp(file: &fs::File) -> io::Result<FileStamp> {
    let metadata = file.metadata()?;
    #[cfg(windows)]
    let (volume, id) = {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 { return Err(io::Error::last_os_error()); }
        (u64::from(info.dwVolumeSerialNumber), (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow))
    };
    #[cfg(unix)]
    let (volume, id) = {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    };
    Ok(FileStamp { len: metadata.len(), modified: metadata.modified()?, volume, id })
}

fn lock_executable(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        // Deny write and delete on this file even while a command shim is starting.
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

fn digest(file: &mut fs::File) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = io::Read::read(file, &mut buf)?;
        if n == 0 { break; }
        hash.update(&buf[..n]);
    }
    Ok(crate::hex_lower(hash.finalize()))
}

fn cached_digest(path: &Path, file: &mut fs::File) -> io::Result<String> {
    type Hashes = std::collections::HashMap<PathBuf, (FileStamp, String)>;
    static HASHES: OnceLock<Mutex<Hashes>> = OnceLock::new();
    let stamp = file_stamp(file)?;
    let mut hashes = HASHES.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, value)) = hashes.get(path).filter(|(cached, _)| *cached == stamp) {
        return Ok(value.clone());
    }
    let value = digest(file)?;
    if file_stamp(file)? != stamp { return Err(io::Error::other("The executable changed while being read.")); }
    if hashes.len() >= 64 { hashes.clear(); }
    hashes.insert(path.to_path_buf(), (stamp, value.clone()));
    Ok(value)
}

struct LaunchFile { path: PathBuf, _file: fs::File }

pub(super) struct Executable {
    path: PathBuf,
    digest: String,
}

impl Executable {
    fn read(path: PathBuf) -> Result<Self, ProviderError> {
        let mut file = lock_executable(&path).map_err(io_error)?;
        let digest = cached_digest(&path, &mut file).map_err(io_error)?;
        Ok(Self { path, digest })
    }

    fn checked_file(&self) -> Result<fs::File, ProviderError> {
        let mut file = lock_executable(&self.path).map_err(io_error)?;
        if cached_digest(&self.path, &mut file).map_err(io_error)? != self.digest { return Err(Self::changed()); }
        Ok(file)
    }

    fn changed() -> ProviderError {
        ProviderError::new("The Claude executable changed. Approve the new version in Assistant settings.")
    }

    fn launch_file(&self, scratch: &Path) -> Result<LaunchFile, ProviderError> {
        let file = self.checked_file()?;
        #[cfg(windows)]
        {
            let _ = scratch;
            Ok(LaunchFile { path: self.path.clone(), _file: file })
        }
        #[cfg(unix)]
        {
            use std::io::Seek;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = file;
            file.rewind().map_err(io_error)?;
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = scratch.join(format!("verified-claude-{seq}"));
            let mut copy = fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(&path).map_err(io_error)?;
            io::copy(&mut file, &mut copy).map_err(io_error)?;
            copy.set_permissions(fs::Permissions::from_mode(0o500)).map_err(io_error)?;
            drop(copy);
            let mut copy = fs::File::open(&path).map_err(io_error)?;
            if digest(&mut copy).map_err(io_error)? != self.digest { return Err(Self::changed()); }
            Ok(LaunchFile { path, _file: copy })
        }
    }

    fn marker(&self, root: &Path) -> PathBuf {
        use sha2::{Digest, Sha256};
        let path = crate::hex_lower(Sha256::digest(self.path.as_os_str().as_encoded_bytes()));
        root.join(format!("{path}-{}", self.digest))
    }
}

#[cfg(not(test))]
fn approval_dir(_: &Path) -> PathBuf { crate::config_dir().join("claude-approvals") }

#[cfg(test)]
fn approval_dir(path: &Path) -> PathBuf { path.parent().expect("test fixture path").join("claude-approvals") }

const CLAUDE_APPROVAL_TEXT: &str = "Run this Claude executable on your computer? It will receive this conversation. mdmail remembers approval for this program until it changes.";
const NEED_APPROVAL: &str = "Approve the Claude executable with Test connection in Assistant settings.";

fn authorize_in(executable: Executable, root: &Path, cancel: &Cancel, approval: Option<&mut dyn FnMut(&Path) -> bool>) -> Result<Executable, ProviderError> {
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let marker = executable.marker(root);
    if fs::symlink_metadata(&marker).is_ok_and(|info| info.is_file()) { return Ok(executable); }
    let approve = approval.ok_or_else(|| ProviderError::new(NEED_APPROVAL))?;
    if !approve(&executable.path) { return Err(ProviderError::new("The Claude executable was not approved.")); }
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let _file = executable.checked_file()?;
    fs::create_dir_all(root).map_err(io_error)?;
    match fs::OpenOptions::new().write(true).create_new(true).open(marker) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(io_error(error)),
    }
    Ok(executable)
}

impl Session {
    pub(super) fn authorize(&mut self, settings: &Settings, ctx: Option<&Ctx>, cancel: &Cancel) -> Result<Executable, ProviderError> {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        let executable = Executable::read(find(&settings.claude_path())?)?;
        #[cfg(test)]
        if ctx.is_none() { return Ok(executable); } // find() accepts only explicit test fixtures in this build
        let root = approval_dir(&executable.path);
        let Some(ctx) = ctx else { return authorize_in(executable, &root, cancel, None); };
        let mut ask = |path: &Path| ctx.host.approve(CLAUDE_APPROVAL_TEXT,
            Approve { report_after: false, account: None, html_links: None, html_link_count: None, name: "Claude executable", details: Some(path.to_string_lossy().into_owned()),
                confirm_label: Some("Run executable".into()), always: true, danger: true }, cancel);
        authorize_in(executable, &root, cancel, Some(&mut ask))
    }

    pub(super) fn run_authorized(&mut self, executable: &Executable, settings: &Settings, provider: &Provider, system: &str, history: &[Entry],
        ctx: Option<&Ctx>, cancel: &Cancel, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        if self.workspace.is_none() {
            #[cfg(test)]
            let home: Option<PathBuf> = None;
            #[cfg(not(test))]
            let home = user_home();
            self.workspace = Some(Workspace::new(home.as_deref()).map_err(io_error)?);
        }
        let workspace = self.workspace.as_ref().unwrap();
        let live = workspaces().lock().unwrap_or_else(|e| e.into_inner());
        if live.0 { return Err(ProviderError::aborted()); }
        let _finished = workspace.finished.lock().unwrap_or_else(|e| e.into_inner());
        *workspace.active.lock().unwrap_or_else(|e| e.into_inner()) = Some(cancel.clone());
        drop(live);
        let result = run_with_path(executable, workspace, settings, provider, system, history, ctx, cancel, sink);
        *workspace.active.lock().unwrap_or_else(|e| e.into_inner()) = None;
        result
    }
}

fn base_command(path: &Path, cwd: &Path) -> Command {
    let mut c = Command::new(path);
    c.current_dir(cwd);
    // This provider uses the CLI's login. Do not pass an inherited API key, a gateway override,
    // or the surrounding agent's Claude session marker through to the child.
    for key in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY", "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CONFIG_DIR", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_PROJECT_DIR_NAME", "MDMAIL_MCP_TOKEN"] {
        c.env_remove(key);
    }
    c
}

pub fn ping(settings: &Settings, cancel: &Cancel, approval: Option<&mut dyn FnMut(&Path) -> bool>) -> Result<(String, PathBuf), ProviderError> {
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let executable = Executable::read(find(&settings.claude_path())?)?;
    #[cfg(test)]
    if approval.is_none() { return Ok((ping_path(&executable, cancel)?, executable.path)); }
    let root = approval_dir(&executable.path);
    let executable = authorize_in(executable, &root, cancel, approval)?;
    Ok((ping_path(&executable, cancel)?, executable.path))
}

const INIT_MODELS_REQUEST: &str = "{\"type\":\"control_request\",\"request_id\":\"m1\",\"request\":{\"subtype\":\"initialize\"}}\n";
const MODELS_TIMEOUT: Duration = Duration::from_secs(30);

fn old_cli_models(has_list: bool) -> &'static str {
    if has_list {
        "This version of Claude Code doesn't list its models. Keeping the previous list."
    } else {
        "This version of Claude Code doesn't list its models. Keeping the built-in list."
    }
}

/// Asks Claude Code for its models via the stream-json `initialize` control request (no user
/// message is sent). Account details in the answer are ignored and never logged or stored.
pub(super) fn fetch_models(
    settings: &Settings, redactor: &super::redact::Redactor, cancel: &Cancel,
    approval: Option<&mut dyn FnMut(&Path) -> bool>,
) -> Result<Vec<ModelInfo>, ProviderError> {
    fetch_models_within(settings, redactor, cancel, approval, MODELS_TIMEOUT)
}

pub(super) fn fetch_models_within(
    settings: &Settings, redactor: &super::redact::Redactor, cancel: &Cancel,
    approval: Option<&mut dyn FnMut(&Path) -> bool>, timeout: Duration,
) -> Result<Vec<ModelInfo>, ProviderError> {
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let has_list = settings.connections.iter()
        .find(|c| c.kind == super::config::Kind::Claude)
        .is_some_and(|c| !c.model_list.is_empty());
    let executable = Executable::read(find(&settings.claude_path())?)?;
    #[cfg(test)]
    if approval.is_none() { return fetch_models_path(&executable, redactor, cancel, timeout, has_list); }
    let root = approval_dir(&executable.path);
    let executable = authorize_in(executable, &root, cancel, approval)?;
    fetch_models_path(&executable, redactor, cancel, timeout, has_list)
}

fn parse_init_models(line: &str, redactor: &super::redact::Redactor, has_list: bool) -> Option<Result<Vec<ModelInfo>, ProviderError>> {
    let val = serde_json::from_str::<Value>(line).ok()?;
    if val["type"].as_str() != Some("control_response") { return None; }
    let resp = &val["response"];
    if resp["request_id"].as_str() != Some("m1") { return None; }
    if resp["subtype"].as_str() != Some("success") {
        return Some(Err(ProviderError::new(old_cli_models(has_list))));
    }
    let Some(items) = resp["response"].get("models").and_then(Value::as_array) else {
        return Some(Err(ProviderError::new(old_cli_models(has_list))));
    };
    let mut models = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let pick = |k: &str| item[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        let value = pick("value");
        let resolved = pick("resolvedModel");
        let display = pick("displayName");
        let (id, name) = if value == Some("default") {
            ("default".to_string(), "Claude Code default".to_string())
        } else {
            let Some(id) = resolved.or(value) else { continue };
            let name = display.map(String::from).unwrap_or_else(|| super::anthropic::model_name(id, &[]));
            (id.to_string(), name)
        };
        if id.len() > super::openai::MAX_MODEL_ID || id.chars().any(super::openai::is_disallowed_char) { continue; }
        if redactor.contains_key(&id) || !seen.insert(id.clone()) { continue; }
        let name = super::openai::clean_model_name(&name, &id, redactor);
        models.push(ModelInfo { id, name });
        if models.len() >= super::openai::MAX_MODELS { break; }
    }
    Some(Ok(models))
}

fn fetch_models_path(
    executable: &Executable, redactor: &super::redact::Redactor, cancel: &Cancel, timeout: Duration, has_list: bool,
) -> Result<Vec<ModelInfo>, ProviderError> {
    let scratch = Scratch::new().map_err(io_error)?;
    let cwd = canonical_cwd(&scratch).map_err(io_error)?;
    let launch = executable.launch_file(&scratch.0)?;
    let mut cmd = base_command(&launch.path, &cwd);
    cmd.args([
        "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--tools", "", "--setting-sources", "", "--disable-slash-commands", "--strict-mcp-config",
        "--no-session-persistence",
    ]);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut process = Process::start(&mut cmd).map_err(io_error)?;
    let pipe_error = || ProviderError::new("Could not open Claude Code's input and output.");
    let mut stdin = process.child.stdin.take().ok_or_else(pipe_error)?;
    let stderr = tail(process.child.stderr.take().ok_or_else(pipe_error)?, 4000)?;
    let mut stdout = BufReader::new(process.child.stdout.take().ok_or_else(pipe_error)?);
    let (tx, rx) = mpsc::sync_channel(32);
    std::thread::Builder::new().name("assistant-claude-models".into()).spawn(move || {
        let mut line = String::new();
        loop {
            match bridge::read_line(&mut stdout, &mut line) {
                Ok(true) => if tx.send(Ok(std::mem::take(&mut line))).is_err() { break; },
                Ok(false) => break,
                Err(e) => { let _ = tx.send(Err(e)); break; }
            }
        }
    }).map_err(io_error)?;
    let _ = stdin.write_all(INIT_MODELS_REQUEST.as_bytes()).and_then(|()| stdin.flush());
    let started = Instant::now();
    let mut answer = None;
    loop {
        if cancel.is_cancelled() {
            drop(stdin);
            drop(process);
            return Err(ProviderError::aborted());
        }
        if started.elapsed() >= timeout {
            drop(stdin);
            drop(process);
            return Err(ProviderError::new("Claude Code did not return its model list in time."));
        }
        match rx.recv_timeout(POLL) {
            Ok(Ok(line)) => {
                if let Some(parsed) = parse_init_models(&line, redactor, has_list) {
                    answer = Some(parsed);
                    break;
                }
            }
            Ok(Err(e)) => {
                drop(stdin);
                drop(process);
                return Err(io_error(e));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    drop(stdin);
    drop(process);
    if let Some(result) = answer { return result; }
    let err = stderr.finish().to_ascii_lowercase();
    if err.contains("unknown option") || err.contains("input-format") || err.contains("unexpected argument") {
        return Err(ProviderError::new(old_cli_models(has_list)));
    }
    Err(ProviderError::new("Claude Code exited without returning a model list."))
}

fn ping_path(executable: &Executable, cancel: &Cancel) -> Result<String, ProviderError> {
    let scratch = Scratch::new().map_err(io_error)?;
    let cwd = canonical_cwd(&scratch).map_err(io_error)?;
    let launch = executable.launch_file(&scratch.0)?;
    let mut cmd = base_command(&launch.path, &cwd);
    cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut process = Process::start(&mut cmd).map_err(io_error)?;
    let stdout = tail(process.child.stdout.take().ok_or_else(|| ProviderError::new("Claude Code stdout was not available."))?, 4000)?;
    let stderr = tail(process.child.stderr.take().ok_or_else(|| ProviderError::new("Claude Code stderr was not available."))?, 4000)?;
    let started = Instant::now();
    let status = loop {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        if started.elapsed() >= Duration::from_secs(30) { return Err(ProviderError::new("Claude Code did not report its version within 30 seconds.")); }
        if let Some(status) = process.status().map_err(io_error)? { break status; }
        std::thread::sleep(POLL);
    };
    // Process exit closes its stdout. Joining here is bounded by the child tree's lifetime.
    drop(process);
    let version = stdout.finish();
    let stderr = stderr.finish();
    if !status.success() || version.trim().is_empty() {
        return Err(ProviderError::new(if stderr.trim().is_empty() { "Claude Code did not report its version.".into() } else { stderr }));
    }
    Ok(version.trim().to_owned())
}

fn transcript(history: &[Entry], redactor: &super::redact::Redactor) -> String {
    let mut out = vec![];
    // A provider reply or a tool result must not be able to close the transcript wrapper.
    let tag = regex::Regex::new(r"(?i)<(\s*)/(\s*)(user|assistant|tool_result)\b").expect("static transcript tag");
    let safe = |text: &str| tag.replace_all(text, "<${1}\\/${2}${3}").into_owned();
    for entry in history {
        match entry {
            Entry::User { text } => out.push(format!("<user>\n{}\n</user>", safe(text))),
            Entry::Assistant(a) => out.push(format!("<assistant>\n{}\n</assistant>", safe(&a.text))),
            Entry::Tool { results } => out.extend(results.iter().map(|r| {
                let name = r.name.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
                let mut content = serde_json::Value::String(r.content.clone());
                redactor.outgoing_body(&mut content);
                let text = super::redact::safe_prefix(content.as_str().unwrap_or(""), 4000);
                format!("<tool_result name=\"{name}\">\n{}\n</tool_result>", safe(text))
            })),
        }
    }
    out.join("\n\n")
}

fn prompt(history: &[Entry], use_resume: bool, redactor: &super::redact::Redactor) -> Result<(String, Option<String>), ProviderError> {
    let Some((Entry::User { text }, earlier)) = history.split_last() else {
        return Err(ProviderError::new("Claude Code needs a user message."));
    };
    if use_resume {
        if let Some(Entry::Assistant(AssistantTurn { raw: Raw::Claude { session: Some(session) }, .. })) = earlier.last() {
            if !session.is_empty() {
                return Ok((text.clone(), Some(session.clone())));
            }
        }
    }
    if earlier.is_empty() { return Ok((text.clone(), None)); }
    Ok((format!("Earlier in this conversation:\n\n{}\n\nThe user now says:\n{text}", transcript(earlier, redactor)), None))
}

struct ChildTail {
    bytes: Arc<Mutex<VecDeque<u8>>>,
    thread: std::thread::JoinHandle<()>,
}

impl ChildTail {
    fn contents(&self) -> String {
        let mut bytes = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(bytes.make_contiguous()).into_owned()
    }

    fn finish(self) -> String {
        // The child tree is gone at this point, but an unexpected inherited handle must
        // not keep a version check waiting indefinitely.
        let until = Instant::now() + Duration::from_millis(150);
        while !self.thread.is_finished() && Instant::now() < until { std::thread::sleep(POLL); }
        self.contents()
    }
}

fn append_tail(tail: &mut VecDeque<u8>, bytes: &[u8], limit: usize) {
    tail.extend(bytes);
    let excess = tail.len().saturating_sub(limit);
    tail.drain(..excess);
}

fn tail(mut input: impl Read + Send + 'static, limit: usize) -> Result<ChildTail, ProviderError> {
    let bytes = Arc::new(Mutex::new(VecDeque::new()));
    let output = bytes.clone();
    let thread = std::thread::Builder::new().name("assistant-claude-tail".into()).spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(n) = input.read(&mut buffer) {
            if n == 0 { break; }
            append_tail(&mut output.lock().unwrap_or_else(|e| e.into_inner()), &buffer[..n], limit);
        }
    }).map_err(io_error)?;
    Ok(ChildTail { bytes, thread })
}

#[derive(Default)]
struct Stream {
    text: String,
    session: Option<String>,
    result: Option<Value>,
    turns: usize,
    next_segment: bool,
    other: VecDeque<u8>,
}

impl Stream {
    fn line(&mut self, line: &str, sink: &mut dyn Sink) -> Result<(), ProviderError> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            append_tail(&mut self.other, line.as_bytes(), 4000);
            return Ok(());
        };
        if self.session.is_none() {
            self.session = value["session_id"].as_str().map(str::to_owned);
        }
        match value["type"].as_str() {
            Some("stream_event") => {
                let event = &value["event"];
                match event["type"].as_str() {
                    Some("message_start") => {
                        if self.turns > 0 {
                            self.next_segment = !self.text.is_empty();
                            sink.turn_start();
                        }
                        self.turns += 1;
                    }
                    Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                        let text = event["delta"]["text"].as_str().unwrap_or_default();
                        if text.is_empty() { return Ok(()); }
                        if self.text.len().saturating_add(text.len()) > super::sse::MAX_EVENT { return Err(super::sse::too_large()); }
                        if self.next_segment { self.text.push_str("\n\n"); self.next_segment = false; }
                        self.text.push_str(text);
                        sink.text(text);
                    }
                    _ => {}
                }
            }
            Some("result") => self.result = Some(value),
            _ => {}
        }
        Ok(())
    }

    fn finish(mut self, status: Option<std::process::ExitStatus>, stderr: &str, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
        let mut diagnostics = String::from_utf8_lossy(self.other.make_contiguous()).into_owned();
        diagnostics.push_str(stderr);
        let tail: String = diagnostics.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
        let result = self.result.ok_or_else(|| {
            let code = status.and_then(|s| s.code()).map_or_else(|| "unknown".into(), |c| c.to_string());
            let detail = if tail.trim().is_empty() { String::new() } else { format!(": {}", tail.trim()) };
            ProviderError::new(format!("Claude Code exited with code {code} without a result{detail}"))
        })?;
        let subtype = result["subtype"].as_str().unwrap_or_default();
        let failed = result["is_error"] == true || subtype != "success";
        let message = result["result"].as_str().unwrap_or_default();
        if self.text.is_empty() {
            if failed {
                let errors = result["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
                let reason = [message, &errors, subtype, tail.trim(), "Claude Code reported an error."].into_iter().find(|r| !r.is_empty()).unwrap();
                return Err(ProviderError::new(reason));
            }
            self.text = message.to_owned();
            if !self.text.is_empty() { sink.text(&self.text); }
        }
        Ok(ChatOutcome { turn: AssistantTurn { text: self.text, tool_calls: vec![], raw: Raw::Claude { session: self.session } },
            stop_reason: (!subtype.is_empty()).then(|| subtype.into()) })
    }
}

fn command(path: &Path, workspace: &Workspace, system: &str, model: &str, effort: &str, session: Option<&str>, server: Option<&Server>) -> Result<Command, ProviderError> {
    let mut cmd = base_command(path, &workspace.cwd);
    let system_file = workspace.scratch.0.join("system.txt");
    fs::write(&system_file, system).map_err(io_error)?;
    cmd.args(["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages",
        "--system-prompt-file"]).arg(system_file)
        .args(["--tools", "", "--setting-sources", "", "--disable-slash-commands", "--strict-mcp-config"]);
    if !model.is_empty() && model != "default" { cmd.arg(format!("--model={model}")); }
    if ["low", "medium", "high", "xhigh", "max"].contains(&effort) { cmd.args(["--effort", effort]); }
    if let Some(session) = session { cmd.args(["--resume", session]); }
    if let Some(server) = server {
        let config_file = workspace.scratch.0.join("mcp.json");
        let config = json!({"mcpServers": {(bridge::NAME): {"type": "stdio",
            "command": std::env::current_exe().map_err(io_error)?,
            "args": ["--ai-mcp-bridge", server.port.to_string()], "env": {"MDMAIL_MCP_TOKEN": server.token}}}});
        fs::write(&config_file, config.to_string()).map_err(io_error)?;
        cmd.arg("--mcp-config").arg(config_file).args(["--allowedTools", "mcp__mdmail"]);
    }
    cmd.env("MCP_TOOL_TIMEOUT", "3600000").env("MCP_TIMEOUT", "60000");
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(cmd)
}

fn run_child(cmd: &mut Command, prompt: String, server: Option<&Server>, cancel: &Cancel,
    steps: mpsc::Receiver<(ToolCall, Outcome)>, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let mut process = Process::start(cmd).map_err(io_error)?;
    let pipe_error = || ProviderError::new("Could not open Claude Code's input and output.");
    let mut stdin = process.child.stdin.take().ok_or_else(pipe_error)?;
    let stderr = tail(process.child.stderr.take().ok_or_else(pipe_error)?, 4000)?;
    let mut stdout = BufReader::new(process.child.stdout.take().ok_or_else(pipe_error)?);
    let (tx, rx) = mpsc::sync_channel(32);
    std::thread::Builder::new().name("assistant-claude-out".into()).spawn(move || {
        let mut line = String::new();
        loop {
            match bridge::read_line(&mut stdout, &mut line) {
                Ok(true) => if tx.send(Ok(std::mem::take(&mut line))).is_err() { break; },
                Ok(false) => break,
                Err(e) => { let _ = tx.send(Err(e)); break; }
            }
        }
    }).map_err(io_error)?;
    std::thread::Builder::new().name("assistant-claude-in".into()).spawn(move || {
        let _ = stdin.write_all(prompt.as_bytes());
    }).map_err(io_error)?;
    let mut parsed = Stream::default();
    let mut last = Instant::now();
    let mut result_at = None;
    let mut status = None;
    let mut output_closed = false;
    loop {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        for (call, o) in steps.try_iter() {
            sink.step(&call, &o);
            last = Instant::now();
        }
        if status.is_none() { status = process.status().map_err(io_error)?; }
        if (output_closed && status.is_some())
            || result_at.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(2)) { break; }
        let active_tool = server.is_some_and(|s| s.busy.load(Ordering::Acquire));
        if active_tool { last = Instant::now(); }
        if last.elapsed() >= super::sse::IDLE { return Err(super::sse::idle_error(super::sse::IDLE)); }
        if output_closed { std::thread::sleep(POLL); continue; }
        match rx.recv_timeout(POLL) {
            Ok(Ok(line)) => {
                // The bridge queues the tool outcome before replying to Claude.
                // Publish its mail policy before processing text that can depend on that reply.
                for (call, outcome) in steps.try_iter() { sink.step(&call, &outcome); }
                last = Instant::now();
                parsed.line(&line, sink)?;
                if parsed.result.is_some() && result_at.is_none() { result_at = Some(last); }
            }
            Ok(Err(e)) => return Err(io_error(e)),
            Err(mpsc::RecvTimeoutError::Disconnected) => output_closed = true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    drop(process);
    let stderr = stderr.finish();
    parsed.finish(status, &stderr, sink)
}

struct Observed<'a> { sink: &'a mut dyn Sink, text: bool }

impl Sink for Observed<'_> {
    fn turn_start(&mut self) { self.sink.turn_start(); }
    fn text(&mut self, text: &str) { self.text |= !text.is_empty(); self.sink.text(text); }
    fn step(&mut self, call: &ToolCall, result: &Outcome) { self.sink.step(call, result); }
}

fn run_with_path(executable: &Executable, workspace: &Workspace, settings: &Settings, provider: &Provider, system: &str, history: &[Entry],
    tools_ctx: Option<&Ctx>, cancel: &Cancel, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
    let redactor = settings.provider_redactor();
    settings.validate_provider(provider, &redactor)?;
    for entry in history { entry.check_numeric(&redactor)?; }
    let system = redactor.outgoing_text(system);
    let persistence = workspace.project.is_some() || cfg!(test);
    let (mut text, mut resume) = prompt(history, persistence, &redactor)?;
    if resume.as_deref().is_some_and(|session| redactor.contains_key(session)) {
        (text, resume) = prompt(history, false, &redactor)?;
    }
    let defs = tools_ctx.map(|ctx| tools::tools_for(&ctx.settings)).unwrap_or_default();
    loop {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        let (tx, rx) = mpsc::channel();
        let server = match tools_ctx.filter(|_| !defs.is_empty()) {
            Some(ctx) => Some(Server::start(ctx, &defs, tx).map_err(io_error)?),
            None => None,
        };
        let launch = executable.launch_file(&workspace.scratch.0)?;
        let mut cmd = command(&launch.path, workspace, &system, &provider.model, &settings.effort, resume.as_deref(), server.as_ref())?;
        if !persistence { cmd.arg("--no-session-persistence"); }
        #[cfg(test)]
        if let Some(home) = &workspace.home { cmd.env("HOME", home).env("USERPROFILE", home); }
        let mut observed = Observed { sink, text: false };
        let result = run_child(&mut cmd, redactor.outgoing_text(&text), server.as_ref(), cancel, rx, &mut observed);
        let used_tool = server.as_ref().map(|s| s.used_tool.clone());
        let result = result.map_err(|mut e| {
            if let Some(server) = &server { e.message = e.message.replace(&server.token, "[redacted]"); }
            e
        });
        drop(server);
        let may_replay = !observed.text && !used_tool.is_some_and(|s| s.load(Ordering::Acquire));
        if result.as_ref().err().is_some_and(|e| {
            let msg = e.message.to_ascii_lowercase();
            !e.is_aborted() && ["session", "conversation", "resume"].iter().any(|word| msg.contains(word))
        }) && resume.is_some() && may_replay {
            (text, resume) = prompt(history, false, &redactor)?;
            continue;
        }
        return result;
    }
}

pub fn run(settings: &Settings, provider: &Provider, system: &str, history: &[Entry],
    ctx: Option<&Ctx>, cancel: &Cancel, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
    let mut session = Session::default();
    let path = session.authorize(settings, ctx, cancel)?;
    session.run_authorized(&path, settings, provider, system, history, ctx, cancel, sink)
}

pub fn complete(settings: &Settings, provider: &Provider, system: &str, history: &[Entry],
    cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<ChatOutcome, ProviderError> {
    struct TextOnly<'a>(&'a mut dyn FnMut(&str));
    impl Sink for TextOnly<'_> {
        fn text(&mut self, text: &str) { (self.0)(text); }
        fn step(&mut self, _: &ToolCall, _: &Outcome) {}
    }
    run(settings, provider, system, history, None, cancel, &mut TextOnly(on_text))
}

#[test]
#[cfg(test)]
fn startup_sweeps_crashed_claude_files_and_preserves_live_and_unrelated_projects() {
    let fixture = TestScratch::new();
    let temp = fixture.path().join("temp");
    let home = fixture.path().join("home");
    fs::create_dir_all(&temp).unwrap();
    let temp = ordinary_path(temp.canonicalize().unwrap());
    let live = Scratch::new_in(&temp).unwrap();
    let live_cwd = canonical_cwd(&live).unwrap();
    let live_project = project_path(&live_cwd, &home).unwrap();
    assert_eq!(claim_project(&live_cwd, &home), Some(live_project.clone()));
    let mut crashed = Scratch::new_in(&temp).unwrap();
    let crashed_cwd = canonical_cwd(&crashed).unwrap();
    let crashed_project = project_path(&crashed_cwd, &home).unwrap();
    assert_eq!(claim_project(&crashed_cwd, &home), Some(crashed_project.clone()));
    fs::write(crashed_project.join("transcript.jsonl"), "fixture").unwrap();
    fs::write(crashed.0.join("system.txt"), "fixture").unwrap();
    drop(crashed.1.get_mut().unwrap().take()); // the OS releases the lock when a process dies
    let orphan = temp.join(format!("{SCRATCH_PREFIX}{}", "a".repeat(32))).join("cwd");
    let orphan = claim_project(&orphan, &home).unwrap();
    let unmarked = project_path(&temp.join(format!("{SCRATCH_PREFIX}{}", "c".repeat(32))).join("cwd"), &home).unwrap();
    fs::create_dir_all(&unmarked).unwrap();
    let unrelated = crashed_project.parent().unwrap().join(format!("unrelated-mdmail-claude-{}-cwd", "b".repeat(32)));
    fs::create_dir_all(&unrelated).unwrap();

    sweep(&temp, Some(&home));
    assert!(!crashed.0.exists() && !crashed_project.exists() && !orphan.exists());
    assert!(live.0.exists() && live_project.exists() && unrelated.exists() && unmarked.exists());
}

#[test]
fn startup_sweep_waits_for_new_scratch_to_finish_locking_its_lease() {
    let fixture = TestScratch::new();
    let temp = fixture.path().join("temp");
    fs::create_dir(&temp).unwrap();
    let guard = scratch_guard(&temp).unwrap();
    let scratch = temp.join(format!("{SCRATCH_PREFIX}{}", "d".repeat(32)));
    fs::create_dir(&scratch).unwrap();
    let lease = fs::OpenOptions::new().read(true).write(true).create_new(true).open(scratch.join(LEASE)).unwrap();
    let copy = temp.clone();
    let (ping, done) = mpsc::channel();
    let sweeper = std::thread::spawn(move || { sweep(&copy, None); ping.send(()).unwrap(); });
    assert!(done.recv_timeout(Duration::from_millis(50)).is_err());
    lease.lock().unwrap();
    drop(guard);
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    sweeper.join().unwrap();
    assert!(scratch.is_dir());
}

#[cfg(windows)]
#[test]
fn launch_denies_replacement_and_rechecks_a_new_file_even_with_the_same_size_and_mtime() {
    let scratch = TestScratch::new();
    let path = scratch.path().join("claude.cmd");
    fs::write(&path, b"old").unwrap();
    let cli = Executable::read(path.clone()).unwrap();
    let guard = cli.launch_file(scratch.path()).unwrap();
    assert!(fs::write(&path, b"new").is_err());
    assert!(fs::rename(&path, scratch.path().join("other.cmd")).is_err());
    drop(guard);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let replacement = scratch.path().join("new.cmd");
    fs::write(&replacement, b"new").unwrap();
    fs::OpenOptions::new().write(true).open(&replacement).unwrap().set_modified(modified).unwrap();
    fs::rename(&path, scratch.path().join("other.cmd")).unwrap();
    fs::rename(replacement, &path).unwrap();
    assert!(cli.launch_file(scratch.path()).is_err());
    assert!(CLAUDE_APPROVAL_TEXT.contains("remembers approval for this program until it changes"));
}

#[test]
fn sweep_locks_serialize_profiles_using_the_same_user_directory() {
    let fixture = TestScratch::new();
    let alice = fixture.path().join("alice");
    let bob = fixture.path().join("bob");
    let lease = lock_sweep_root(&alice).unwrap();
    let other_profile = fs::OpenOptions::new().read(true).write(true).open(alice.join(SWEEP_LOCK)).unwrap();
    assert!(other_profile.try_lock().is_err());
    let _other_user = lock_sweep_root(&bob).unwrap();
    drop(lease);
    assert!(other_profile.try_lock().is_ok());
}

#[test]
fn legacy_sweep_requires_the_exact_slug_and_only_matching_transcripts() {
    let fixture = TestScratch::new();
    let temp = fixture.path().join("temp");
    let home = fixture.path().join("home");
    fs::create_dir(&temp).unwrap();
    let temp = ordinary_path(temp.canonicalize().unwrap());
    let dir = |letter: &str| {
        let cwd = temp.join(format!("{SCRATCH_PREFIX}{}", letter.repeat(32))).join("cwd");
        let project = project_path(&cwd, &home).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("9aebf59b-846e-42a3-b26a-dac99fc8c5c7.jsonl"), json!({"type":"user","cwd":cwd}).to_string()).unwrap();
        project
    };
    let safe = dir("a");
    let mixed = dir("b");
    fs::write(mixed.join("own-notes.txt"), "keep").unwrap();
    sweep(&temp, Some(&home));
    assert!(!safe.exists() && mixed.exists());
    let late = dir("c");
    sweep(&temp, Some(&home));
    assert!(late.exists(), "the unmarked legacy migration is one-time");
}

#[test]
fn claude_confirmation_persists_for_one_shot_calls_and_expires_after_an_executable_change() {
    let fixture = TestScratch::new();
    let root = fixture.path().join("approvals");
    let path = fixture.path().join("claude.cmd");
    fs::write(&path, "first version").unwrap();
    let executable = || Executable::read(path.clone()).unwrap();
    let cancel = Cancel::new();
    assert!(authorize_in(executable(), &root, &cancel, None).is_err());
    assert!(authorize_in(executable(), &root, &cancel, Some(&mut |_| false)).is_err());
    let first = authorize_in(executable(), &root, &cancel, Some(&mut |asked| asked == path)).unwrap();
    assert!(authorize_in(executable(), &root, &Cancel::new(), None).is_ok());
    let moved = fixture.path().join("moved.cmd");
    fs::copy(&path, &moved).unwrap();
    assert!(authorize_in(Executable::read(moved).unwrap(), &root, &cancel, None).is_err());
    fs::write(&path, "second version").unwrap();
    assert!(first.checked_file().is_err());
    assert!(authorize_in(executable(), &root, &cancel, None).is_err());
}

#[cfg(all(test, windows))]
#[test]
fn fake_home_session_keeps_one_working_folder_and_removes_only_its_project() {
    use super::claude_tests::Record;
    let fake = TestScratch::new();
    let home = fake.path().join("home");
    let projects = home.join(".claude").join("projects");
    let other = projects.join("unrelated");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("session.jsonl"), "must stay").unwrap();
    let cli = fake.path().join("claude.cmd");
    fs::write(&cli, "@echo off\r\npowershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"%~dp0session.ps1\" %*\r\n").unwrap();
    let script = r#"
$cwd = [IO.Directory]::GetCurrentDirectory()
$slug = [regex]::Replace($cwd, '[^A-Za-z0-9]', '-')
$bucket = Join-Path (Join-Path $env:USERPROFILE '.claude\projects') $slug
$file = Join-Path $bucket 'resume-fixture.jsonl'
$prompt = [Console]::In.ReadToEnd()
if ($args -contains '--resume') {
    if (!(Test-Path -LiteralPath $file) -or $prompt -ne 'second') { exit 7 }
} else {
    if ($prompt -ne 'first') { exit 8 }
}
if (!($args -contains '--model=fixture')) { exit 9 }
[void][IO.Directory]::CreateDirectory($bucket)
[IO.File]::WriteAllText((Join-Path $bucket 'cwd.txt'), $cwd)
[IO.File]::AppendAllText($file, $prompt)
[Console]::WriteLine('{"type":"system","subtype":"init","session_id":"resume-fixture"}')
[Console]::WriteLine('{"type":"result","subtype":"success","result":"answer"}')
"#;
    fs::write(fake.path().join("session.ps1"), script).unwrap();
    let workspace = Workspace::new(Some(&home)).unwrap();
    let scratch = workspace.scratch.0.clone();
    let cwd = workspace.cwd.clone();
    let project = workspace.project.clone().unwrap();
    let mut session = Session { workspace: Some(workspace) };
    let settings = Settings::from(crate::assistant::config::Slots { claude_path: cli.to_string_lossy().into_owned(), ..Default::default() });
    let provider = Provider { id: "fixture".into(), kind: super::config::Kind::Claude, label: "Claude".into(),
        title: None, model: "fixture".into(), base_url: String::new() };
    let mut history = vec![Entry::User { text: "first".into() }];
    let mut sink = Record::default();
    let cancel = Cancel::new();
    let cli = session.authorize(&settings, None, &cancel).unwrap();
    history.push(Entry::Assistant(session.run_authorized(&cli, &settings, &provider, "test system", &history, None, &cancel, &mut sink).unwrap().turn));
    assert!(project.join("resume-fixture.jsonl").is_file(), "fixture wrote its project slug");
    assert_eq!(PathBuf::from(fs::read_to_string(project.join("cwd.txt")).unwrap()), cwd);
    history.push(Entry::User { text: "second".into() });
    session.run_authorized(&cli, &settings, &provider, "test system", &history, None, &cancel, &mut sink).unwrap();
    assert_eq!(fs::read_to_string(project.join("resume-fixture.jsonl")).unwrap(), "firstsecond");
    drop(session);
    assert!(!scratch.exists() && !cwd.exists() && !project.exists());
    assert_eq!(fs::read_to_string(other.join("session.jsonl")).unwrap(), "must stay");
}
