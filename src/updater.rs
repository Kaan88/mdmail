//! Updates (Bulwark: lib/desktop/types.ts DesktopUpdateState, components/settings/
//! desktop-update-settings.tsx, app-update-prompt.tsx).
//!
//! The worker checks the public GitHub release's hub.txt and stages the Windows
//! per-user setup after verifying its SHA-256 and size. Opening the verified
//! setup requires approval and a local recheck of the cached offer and installer.
//!
//! Windows installs by running mdmail's own Inno Setup. The toolkit's updater has no equivalent:
//! it swaps a bare executable named by its own manifest, not the Setup that hub.txt names. What
//! the toolkit does provide is used here: versions and SHA-256 (`update`) and the staging name,
//! removal and leftover cleanup (`selfupdate`). macOS and Linux run the toolkit's updater
//! (`desktop.rs`).
use mdshared_app::selfupdate;
use mdshared_app::update::{Sha256, Version, verify_sha256_file};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

mod hub;
use hub::{Asset, Offer};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANNEL: &str = "stable";
pub const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(4 * 60 * 60);

// ---------------- install kinds ----------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Inno Setup, per user: runs the new setup silently.
    Inno,
    /// Windows Installer, per user (on hold, see wix/main.wxs): installs the new MSI.
    Msi,
    /// Windows portable zip: says a version is available.
    Zip,
    /// Debian package: the package manager owns the files, so only a notice.
    Deb,
    /// cargo run / an unpacked build.
    Dev,
}

impl Kind {
    pub fn can_install(self) -> bool { self == Kind::Inno }
}

/// The installers leave `install-kind` next to the program ("inno" / "msi" / "zip" / "deb").
pub fn detect_kind(exe: &Path, marker: Option<&str>) -> Kind {
    match marker.map(str::trim) {
        Some("inno") => Kind::Inno,
        Some("msi") => Kind::Msi,
        Some("zip") => Kind::Zip,
        Some("deb") => Kind::Deb,
        _ if exe.starts_with("/usr") => Kind::Deb,
        _ => Kind::Dev,
    }
}

pub fn current_kind() -> Kind {
    if crate::automation::enabled() {
        if let Ok(k) = std::env::var("MDMAIL_UPDATE_KIND") {
            return match k.as_str() { "inno" => Kind::Inno, "msi" => Kind::Msi, "zip" => Kind::Zip, "deb" => Kind::Deb, _ => Kind::Dev };
        }
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let marker = exe.parent().and_then(|d| std::fs::read_to_string(d.join("install-kind")).ok());
    detect_kind(&exe, marker.as_deref())
}

// ---------------- manifest ----------------

fn offer_file() -> PathBuf { updates_dir().with_file_name("update-hub-stable.txt") }

fn load_offer() -> Option<Offer> {
    hub::parse(&std::fs::read(offer_file()).ok()?).ok().filter(|offer| !offer.version.is_prerelease())
}

fn save_offer(bytes: &[u8]) -> std::io::Result<()> {
    // hub::parse has already required UTF-8. Preserve the exact bytes, including line ends.
    let text = std::str::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    crate::settings::write_text(&offer_file(), text)
}

// ---------------- state ----------------

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    Verifying,
    UpToDate,
    Downloading(u8),
    /// Downloaded and verified, waiting for the user.
    Ready,
    /// Newer version for an install that can't replace itself.
    Available,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct State {
    pub status: Status,
    pub target: String,
    pub notes_url: String,
    /// Bumped on every change, so the UI knows when to redraw.
    pub rev: u64,
}

static STATE: Mutex<State> = Mutex::new(State { status: Status::Idle, target: String::new(), notes_url: String::new(), rev: 0 });
static BUSY: Mutex<bool> = Mutex::new(false);

pub fn state() -> State { STATE.lock().unwrap().clone() }

fn set(status: Status, target: Option<&str>, notes: Option<&str>) {
    let mut s = STATE.lock().unwrap();
    s.status = status;
    if let Some(t) = target { s.target = t.into(); }
    if let Some(n) = notes { s.notes_url = n.into(); }
    s.rev += 1;
}

/// Tests: the updater is in this state (what a check, a download or a failure leaves).
#[cfg(all(test, windows))]
pub(crate) fn set_state_for_test(status: Status, target: &str) { set(status, Some(target), None); }

// Only the test binary can use a loopback server in place of GitHub.
#[cfg(test)]
fn loopback_feed() -> Option<reqwest::Url> {
    if !crate::automation::enabled() { return None; }
    let url = reqwest::Url::parse(&std::env::var("MDMAIL_UPDATE_FEED_OVERRIDE").ok()?).ok()?;
    (url.scheme() == "http" && url.host_str() == Some("127.0.0.1")).then_some(url)
}

fn manifest_url() -> String {
    #[cfg(test)]
    if let Some(url) = loopback_feed() { return url.into(); }
    hub::FEED.into()
}

/// Downloads and pending.json. Automation runs may point it elsewhere, so a test never
/// leaves an update for the user's own mdmail.
pub fn updates_dir() -> PathBuf {
    if crate::automation::enabled() {
        if let Some(d) = std::env::var_os("MDMAIL_UPDATES_DIR").filter(|d| !d.is_empty()) { return PathBuf::from(d); }
    }
    crate::platform::data_dir().join("updates")
}

pub fn auto_check() -> bool { crate::settings::bool_pref("desktop.autoUpdate", true) }

pub fn download_page() -> String {
    let s = state();
    if s.notes_url.is_empty() { format!("{}/latest", hub::RELEASES) } else { s.notes_url }
}

fn http() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(format!("mdmail/{VERSION}"))
        .https_only(!cfg!(test))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            let github = match url.host_str() {
                Some("github.com") => url.path().starts_with("/Kaan88/mdmail/releases/download/"),
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com" | "github-releases.githubusercontent.com") => true,
                _ => false,
            };
            if url.scheme() == "https" && github && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.error("Unexpected GitHub release redirect.")
            }
        }))
        .timeout(std::time::Duration::from_secs(10))
        .build().map_err(|e| e.to_string())
}

fn fetch_manifest(c: &reqwest::blocking::Client) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let response = c.get(manifest_url()).send().and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
    if response.content_length().is_some_and(|size| size > hub::FETCH_CAP) {
        return Err("hub.txt exceeds the download limit.".into());
    }
    let mut bytes = Vec::new();
    response.take(hub::FETCH_CAP + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > hub::FETCH_CAP { return Err("hub.txt exceeds the download limit.".into()); }
    Ok(bytes)
}

#[derive(Debug, PartialEq)]
enum Decision { UpToDate, Install, Notify }

fn decide(current: &Version, latest: &Version, kind: Kind) -> Decision {
    if latest.is_prerelease() || latest <= current { return Decision::UpToDate; }
    if kind.can_install() { Decision::Install } else { Decision::Notify }
}

/// Check the feed (background thread), then download when this install can replace itself.
pub fn check(manual: bool) {
    if !enabled() || (!manual && !auto_check()) { return; }
    {
        let mut b = BUSY.lock().unwrap();
        if *b { return; }
        *b = true;
    }
    set(Status::Checking, None, None);
    std::thread::spawn(|| {
        run_check(VERSION);
        *BUSY.lock().unwrap() = false;
        crate::ui::post::hop(|shell, cx| shell.refresh_update_settings(cx));
    });
}

fn run_check(current: &str) {
    clean_staging(&updates_dir());
    if let Some(p) = Pending::load().filter(|p| !p.eligible(current)) { p.discard(); }
    let fetched = http().and_then(|client| {
        let bytes = fetch_manifest(&client)?;
        let offer = hub::parse(&bytes)?;
        Ok((client, bytes, offer))
    });
    let (client, bytes, offer) = match fetched {
        Ok(fetched) => fetched,
        Err(e) => {
            if let Some(p) = Pending::load().filter(|p| p.eligible(current)
                && matches_cached_offer(p) && p.hash_matches(verify_package))
            {
                set(Status::Ready, Some(&p.version), None);
            } else {
                set(Status::Error(e), None, None);
            }
            return;
        }
    };
    let result = Version::parse(current).map_err(|e| e.to_string())
        .and_then(|current| stage_offer(&client, &bytes, offer, &current));
    if let Err(e) = result { set(Status::Error(e), None, None); }
}

fn clear_offer() -> Result<(), String> {
    match std::fs::remove_file(offer_file()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn stage_offer(client: &reqwest::blocking::Client, bytes: &[u8], offer: Offer, current: &Version) -> Result<(), String> {
    let kind = current_kind();
    let decision = decide(current, &offer.version, kind);
    let version = offer.version.to_string();
    let notes = offer.release_page();
    let mut pending = Pending::load();
    // A valid latest manifest is authoritative, including when GitHub falls back
    // to an older release after the repository owner withdraws a newer one.
    if pending.as_ref().is_some_and(|p| decision != Decision::Install || !p.matches_offer(&offer, kind)) {
        pending.take().unwrap().discard();
        clear_offer()?;
    }
    match decision {
        Decision::UpToDate | Decision::Notify => {
            clear_offer()?;
            let status = if decision == Decision::Notify { Status::Available } else { Status::UpToDate };
            set(status, Some(&version), Some(&notes));
        }
        Decision::Install => {
            // Persist the new offer before staging, so a withdrawn approval
            // cannot survive an interrupted or failed replacement download.
            save_offer(bytes).map_err(|e| e.to_string())?;
            if let Some(p) = pending {
                if p.hash_matches(verify_package) {
                    set(Status::Ready, Some(&version), Some(&notes));
                    return Ok(());
                }
                p.discard();
            }
            set(Status::Downloading(0), Some(&version), Some(&notes));
            let path = download(client, &offer.asset, &updates_dir(), &version, kind,
                |p| set(Status::Downloading(p), None, None))?;
            Pending {
                version: version.clone(), channel: CHANNEL.into(), path: path.display().to_string(),
                sha256: offer.asset.sha256, kind: format!("{kind:?}"), approved: false,
            }.save()?;
            set(Status::Ready, Some(&version), None);
        }
    }
    Ok(())
}

fn file_name(url: &str, version: &str, kind: Kind) -> String {
    let last = url.rsplit('/').next().unwrap_or("").split('?').next().unwrap_or("");
    let safe: String = last.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    if safe.is_empty() || safe.starts_with('.') {
        format!("mdmail-{version}.{}", match kind { Kind::Inno => "exe", Kind::Msi => "msi", Kind::Deb => "deb", _ => "zip" })
    } else { safe }
}

/// Stream the asset to `dir/<version>/<file>`, hashing as it goes; a wrong hash or size
/// deletes it. Returns the verified file. The bytes are written beside the package under the
/// toolkit's staging name (`selfupdate::staged`, `<file>.new`), synced to the disk, and only then
/// renamed into place, so an interrupted download is never mistaken for a package.
fn download(c: &reqwest::blocking::Client, a: &Asset, dir: &Path, version: &str, kind: Kind, progress: impl Fn(u8)) -> Result<PathBuf, String> {
    use std::io::{Read, Write};
    let folder = dir.join(version.replace(['/', '\\'], "_"));
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let path = folder.join(file_name(&a.url, version, kind));
    let part = selfupdate::staged(&path);
    let _ = selfupdate::remove_any(&part);
    let mut r = c.get(asset_request_url(&a.url)).timeout(std::time::Duration::from_secs(10 * 60)).send().map_err(|e| e.to_string())?;
    if !r.status().is_success() { return Err(format!("HTTP {}", r.status().as_u16())); }
    let total = r.content_length().unwrap_or(a.size).max(1);
    let mut f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let (mut got, mut last) = (0u64, 255u8);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match r.read(&mut buf) {
            Ok(n) => n,
            Err(e) => { drop(f); let _ = selfupdate::remove_any(&part); return Err(e.to_string()); }
        };
        if n == 0 { break; }
        h.update(&buf[..n]);
        if let Err(e) = f.write_all(&buf[..n]) { drop(f); let _ = selfupdate::remove_any(&part); return Err(e.to_string()); }
        got += n as u64;
        if got > a.size { break; }
        let p = (got * 100 / total).min(100) as u8;
        if p != last { last = p; progress(p); }
    }
    let hex: String = h.finish().iter().map(|b| format!("{b:02x}")).collect();
    if hex != a.sha256 || got != a.size {
        drop(f);
        let _ = selfupdate::remove_any(&part);
        return Err("The download does not match the GitHub release manifest.".into());
    }
    // On the disk before the rename: after a power loss the name could otherwise be there
    // while the bytes are not.
    if let Err(e) = f.sync_all() { drop(f); let _ = selfupdate::remove_any(&part); return Err(e.to_string()); }
    drop(f);
    std::fs::rename(&part, &path).map_err(|e| { let _ = selfupdate::remove_any(&part); e.to_string() })?;
    Ok(path)
}

/// Removes what an interrupted download left in the updates folder: staged (`.new`) files in a
/// version folder. Files only, and only that name, so a package or pending.json is never touched.
/// Local disk work, no network.
fn clean_staging(dir: &Path) {
    let Ok(folders) = std::fs::read_dir(dir) else { return };
    for folder in folders.flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_dir())) {
        let Ok(entries) = std::fs::read_dir(folder.path()) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let leftover = path.extension().is_some_and(|e| e == "new") && entry.file_type().is_ok_and(|t| t.is_file());
            if leftover { let _ = selfupdate::remove_any(&path); }
        }
    }
}

fn asset_request_url(url: &str) -> String {
    #[cfg(test)]
    if let Some(feed) = loopback_feed() {
        if let Some(name) = url.strip_prefix(hub::RELEASES).and_then(|url| url.rsplit('/').next()) {
            return feed.join(name).unwrap().into();
        }
    }
    url.into()
}

fn verify_package(path: &Path, sha256: &str) -> bool {
    verify_sha256_file(path, sha256).unwrap_or(false)
}

// ---------------- pending install ----------------

/// A verified download waiting for the user's OK (updates/pending.json).
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub version: String,
    pub channel: String,
    pub path: String,
    pub sha256: String,
    pub kind: String,
    /// "Install next time I start": set by the user only.
    pub approved: bool,
}

impl Pending {
    fn file() -> PathBuf { updates_dir().join("pending.json") }

    pub fn load() -> Option<Pending> { Self::load_from(&Self::file()) }

    pub fn load_from(p: &Path) -> Option<Pending> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
        Some(Pending {
            version: v["version"].as_str()?.into(),
            channel: if v["source"] == "hub" { v["channel"].as_str().unwrap_or("").into() } else { String::new() },
            path: v["path"].as_str()?.into(), sha256: v["sha256"].as_str()?.into(),
            kind: v["kind"].as_str().unwrap_or("").into(), approved: v["approved"].as_bool().unwrap_or(false),
        })
    }

    pub fn save(&self) -> Result<(), String> { self.save_to(&Self::file()) }

    pub fn save_to(&self, p: &Path) -> Result<(), String> {
        if let Some(d) = p.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
        std::fs::write(p, json!({"source": "hub", "version": self.version, "channel": self.channel, "path": self.path, "sha256": self.sha256, "kind": self.kind, "approved": self.approved}).to_string())
            .map_err(|e| e.to_string())
    }

    fn eligible(&self, current: &str) -> bool {
        if self.channel != CHANNEL || self.kind != "Inno" { return false; }
        let (Ok(v), Ok(cur)) = (Version::parse(&self.version), Version::parse(current)) else { return false };
        v > cur && !v.is_prerelease()
    }

    fn matches_offer(&self, offer: &Offer, kind: Kind) -> bool {
        let path = Path::new(&self.path);
        kind.can_install() && self.channel == CHANNEL && self.kind == "Inno"
            && self.version == offer.version.to_string() && self.sha256 == offer.asset.sha256
            && path.file_name().and_then(|name| name.to_str()) == offer.asset.url.rsplit('/').next()
            && pending_path_ok(path, &updates_dir(), &self.kind)
            && path.metadata().is_ok_and(|info| info.len() == offer.asset.size)
    }

    fn hash_matches(&self, verify: impl FnOnce(&Path, &str) -> bool) -> bool {
        verify(Path::new(&self.path), &self.sha256)
    }

    fn discard(&self) {
        let _ = std::fs::remove_file(Self::file());
        let path = Path::new(&self.path);
        if pending_path_ok(path, &updates_dir(), &self.kind) { let _ = std::fs::remove_file(path); }
    }
}

/// What starting mdmail should do with a pending update.
#[derive(Debug, PartialEq)]
pub enum StartAction {
    Nothing,
    /// Leftover (installed already, older, missing or altered): delete it.
    Discard,
    /// Approved and still verified: install it.
    Install,
}

fn start_action(
    p: Option<&Pending>, current: &str,
    offered: impl FnOnce(&Pending) -> bool,
    verify: impl FnOnce(&Path, &str) -> bool,
) -> StartAction {
    let Some(p) = p else { return StartAction::Nothing };
    if !p.eligible(current) { return StartAction::Discard; }
    if !p.approved { return StartAction::Nothing; }
    if !offered(p) || !p.hash_matches(verify) { return StartAction::Discard; }
    StartAction::Install
}

fn matches_cached_offer(pending: &Pending) -> bool {
    load_offer().is_some_and(|offer| pending.matches_offer(&offer, current_kind()))
}

/// Only the default profile updates the program: a test, automation or dev profile shares the
/// downloads folder (`data_dir()/updates`) and the installer, and must never install from under
/// the user's own mdmail (`main` gates `on_start` the same way).
pub fn enabled_for(profile: &str) -> bool { crate::profile::is_default(profile) }

/// Whether this process's profile updates the program (see [`enabled_for`]).
pub fn enabled() -> bool { enabled_for(crate::profile::current()) }

/// What a non-default profile answers when asked to approve or install an update.
pub const NOT_THIS_PROFILE: &str = "Updates are installed by the default mdmail profile, not this one.";

/// The user chose "Install next time I start".
pub fn approve_next_start() -> Result<(), String> {
    if !enabled() { return Err(NOT_THIS_PROFILE.into()); }
    let busy = BUSY.lock().unwrap();
    if *busy { return Err("An update check is still running.".into()); }
    let mut p = Pending::load().ok_or("No update is waiting.")?;
    if !p.eligible(VERSION) || !matches_cached_offer(&p) {
        p.discard();
        set(Status::Idle, Some(""), Some(""));
        return Err("The downloaded update no longer matches the verified offer. Check again.".into());
    }
    p.approved = true;
    p.save()
}

/// Restore a staged offer or schedule an approved install without holding up window creation.
pub fn on_start() {
    let _ = prepare_install(false, launch_pending, finish_install);
}

pub fn install_now() -> Result<(), String> {
    if !enabled() { return Err(NOT_THIS_PROFILE.into()); }
    prepare_install(true, launch_pending, finish_install)
}

fn finish_install(result: Result<(), String>) {
    crate::ui::post::hop(move |shell, cx| shell.finish_update_install(cx, result));
}

fn prepare_install(
    manual: bool,
    launch: impl FnOnce(Pending) -> Result<(), String> + Send + 'static,
    finished: impl FnOnce(Result<(), String>) + Send + 'static,
) -> Result<(), String> {
    let mut busy = BUSY.lock().unwrap();
    if *busy { return Err("An update check or install is still running.".into()); }
    let Some(mut pending) = Pending::load() else {
        return if manual { Err("No update is waiting.".into()) } else { Ok(()) };
    };
    if !pending.eligible(VERSION) {
        pending.discard();
        set(Status::Idle, Some(""), Some(""));
        return if manual { Err("The downloaded update no longer matches the current offer. Check again.".into()) } else { Ok(()) };
    }
    if !manual && !pending.approved {
        set(Status::Ready, Some(&pending.version), None);
        return Ok(());
    }
    pending.approved = true;
    *busy = true;
    set(Status::Verifying, Some(&pending.version), None);
    std::thread::spawn(move || {
        let version = pending.version.clone();
        let result = if start_action(Some(&pending), VERSION, matches_cached_offer, verify_package) == StartAction::Install {
            launch(pending)
        } else {
            pending.discard();
            Err("The downloaded update no longer matches the current offer. Check again.".into())
        };
        if let Err(e) = result.as_ref() {
            if e == SETUP_RUNNING {
                set(Status::Ready, Some(&version), None);
            } else {
                set(Status::Idle, Some(""), Some(""));
            }
            *BUSY.lock().unwrap() = false;
        }
        finished(result);
    });
    Ok(())
}

const SETUP_RUNNING: &str = "mdmail Setup is already running. Try again after it finishes.";

#[cfg(windows)]
fn setup_in_progress() -> bool {
    use windows::core::{w, HRESULT};
    use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND};
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

    // Inno Setup creates these for both Hub and direct installs. Access denied also
    // means we cannot safely assume that another session is idle.
    [w!("mdmailSetup"), w!(r"Global\mdmailSetup")].into_iter().any(|name| unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, name) {
            Ok(handle) => { let _ = CloseHandle(handle); true }
            Err(e) => e.code() != HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0),
        }
    })
}

fn launch_pending(mut pending: Pending) -> Result<(), String> {
    if !enabled() { return Err(NOT_THIS_PROFILE.into()); }
    #[cfg(windows)]
    if matches!(pending.kind.as_str(), "Inno" | "Msi") && setup_in_progress() {
        return Err(SETUP_RUNNING.into());
    }
    // Consume the one-time approval before starting the helper. Keep the verified package
    // available for a retry if the helper defers to Hub, times out or setup fails.
    if pending.approved {
        pending.approved = false;
        pending.save()?;
    }
    install(&pending)
}

/// The installer helper: waits until this mdmail (`MDMAIL_PID`) has exited so no file is
/// in use, runs msiexec on `MDMAIL_MSI`, then starts `MDMAIL_EXE` again (the new one, or
/// the old one when the install failed or was cancelled; a reboot-required result 3010 also
/// relaunches). It never ends the app itself: mdmail writes the open draft on quit (up to 15 s,
/// `quit_saving_draft`) and a kill would lose it, so when the process is still there after 120 s
/// the helper exits 1, and the verified package remains ready to retry. Before launching the
/// installer, the helper checks again for concurrent Inno Setup. Paths come in as environment
/// variables and are never spliced into the script.
pub const MSI_SCRIPT: &str = "$ErrorActionPreference='SilentlyContinue'; \
if (Get-Process -Id ([int]$env:MDMAIL_PID) -ErrorAction SilentlyContinue) { \
Wait-Process -Id ([int]$env:MDMAIL_PID) -Timeout 120 -ErrorAction SilentlyContinue; \
if (Get-Process -Id ([int]$env:MDMAIL_PID) -ErrorAction SilentlyContinue) { exit 1 } }; \
foreach ($name in @('mdmailSetup', 'Global\\mdmailSetup')) { \
$mutex = $null; try { if ([Threading.Mutex]::TryOpenExisting($name, [Security.AccessControl.MutexRights]::Synchronize, [ref]$mutex)) { $mutex.Dispose(); exit 2 } } \
catch { exit 2 } }; \
$p = Start-Process -FilePath msiexec.exe -ArgumentList @('/i', ('\"' + $env:MDMAIL_MSI + '\"'), '/passive', '/norestart') -Wait -PassThru; \
Start-Process -FilePath $env:MDMAIL_EXE";

/// The same helper for the Inno setup (packaging/inno/mdmail.iss): waits for this mdmail to
/// exit, runs `MDMAIL_SETUP` silently (no window, no restart; /CLOSEAPPLICATIONS for any other
/// copy of the program still open), then starts `MDMAIL_EXE` again, the new program or the old
/// one when the setup failed. It never ends the app either: still running after 120 s means exit 1
/// and no install, so the draft mdmail is saving is not lost. The helper checks again for
/// concurrent Inno Setup after mdmail exits. The setup's own [Run] entry is skipped
/// when silent, so mdmail starts once. No path is spliced into the script: the arguments are
/// fixed, the paths are environment variables.
pub const INNO_SCRIPT: &str = "$ErrorActionPreference='SilentlyContinue'; \
if (Get-Process -Id ([int]$env:MDMAIL_PID) -ErrorAction SilentlyContinue) { \
Wait-Process -Id ([int]$env:MDMAIL_PID) -Timeout 120 -ErrorAction SilentlyContinue; \
if (Get-Process -Id ([int]$env:MDMAIL_PID) -ErrorAction SilentlyContinue) { exit 1 } }; \
foreach ($name in @('mdmailSetup', 'Global\\mdmailSetup')) { \
$mutex = $null; try { if ([Threading.Mutex]::TryOpenExisting($name, [Security.AccessControl.MutexRights]::Synchronize, [ref]$mutex)) { $mutex.Dispose(); exit 2 } } \
catch { exit 2 } }; \
$setup = Get-Item -LiteralPath $env:MDMAIL_SETUP; \
if (!$setup -or $setup.Length -ne [uint64]$env:MDMAIL_SETUP_SIZE -or \
(Get-FileHash -LiteralPath $env:MDMAIL_SETUP -Algorithm SHA256).Hash -ne $env:MDMAIL_SETUP_SHA256) { \
Start-Process -FilePath $env:MDMAIL_EXE; exit 3 }; \
$p = Start-Process -FilePath $env:MDMAIL_SETUP -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CLOSEAPPLICATIONS') -Wait -PassThru; \
Start-Process -FilePath $env:MDMAIL_EXE";

/// Program, arguments and environment of the helper (built here so it can be tested).
pub fn msi_command(msi: &str, exe: &str, pid: u32) -> (String, Vec<String>, Vec<(String, String)>) {
    helper_command(MSI_SCRIPT, "MDMAIL_MSI", msi, exe, pid)
}

pub fn inno_command(setup: &str, exe: &str, pid: u32) -> (String, Vec<String>, Vec<(String, String)>) {
    helper_command(INNO_SCRIPT, "MDMAIL_SETUP", setup, exe, pid)
}

fn helper_command(script: &str, var: &str, package: &str, exe: &str, pid: u32) -> (String, Vec<String>, Vec<(String, String)>) {
    (powershell_exe(),
     ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-Command", script].map(String::from).to_vec(),
     vec![(var.into(), package.into()), ("MDMAIL_EXE".into(), exe.into()), ("MDMAIL_PID".into(), pid.to_string())])
}

/// Windows PowerShell by full path: `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`.
/// `%SystemRoot%` is expanded here because `Command::new` does not expand environment variables;
/// an install without that file (or without the variable) falls back to a PATH lookup.
pub fn powershell_exe() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let p = format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe");
    if Path::new(&p).is_file() { p } else { "powershell.exe".into() }
}

/// The file named by pending.json must lie inside the
/// updates folder, has the package's extension and no quote or shell character.
pub fn pending_path_ok(path: &Path, dir: &Path, kind: &str) -> bool {
    let ext = match kind { "Inno" => "exe", "Msi" => "msi", _ => return false };
    let text = path.to_string_lossy();
    if text.chars().any(|c| matches!(c, '"' | '%' | '&' | '|' | '<' | '>' | '^' | '`' | '$' | ';') || c.is_control()) { return false; }
    let (Ok(p), Ok(d)) = (path.canonicalize(), dir.canonicalize()) else { return false };
    p.starts_with(&d) && p.extension().is_some_and(|e| e == ext) && p.is_file()
}

fn install(p: &Pending) -> Result<(), String> {
    if !pending_path_ok(Path::new(&p.path), &updates_dir(), &p.kind) {
        return Err("The downloaded update is not where mdmail put it. Check again.".into());
    }
    match p.kind.as_str() {
        "Inno" | "Msi" => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let build = if p.kind == "Inno" { inno_command } else { msi_command };
            let (prog, args, env) = build(&p.path, &exe.display().to_string(), std::process::id());
            let mut cmd = std::process::Command::new(prog);
            cmd.args(args).envs(env);
            if p.kind == "Inno" {
                let offer = load_offer().filter(|offer| p.matches_offer(offer, Kind::Inno))
                    .ok_or("The cached installer offer changed. Check again.")?;
                cmd.env("MDMAIL_SETUP_SIZE", offer.asset.size.to_string())
                    .env("MDMAIL_SETUP_SHA256", offer.asset.sha256);
            }
            #[cfg(windows)]
            { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
            cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
        }
        k => Err(format!("{k} installs can't update themselves.")),
    }
}

/// The status line (Bulwark desktop_updates.status_*).
pub fn status_text(s: &State, kind: Kind) -> String {
    let v = &s.target;
    match &s.status {
        Status::Idle => "Check for a new update.".into(),
        Status::Checking => "Checking for updates…".into(),
        Status::Verifying => "Verifying the downloaded installer…".into(),
        Status::UpToDate => "You have the latest version.".into(),
        Status::Downloading(p) => format!("Downloading version {v}… {p}%"),
        Status::Ready => format!("Version {v} is ready to install."),
        Status::Available => match kind {
            Kind::Deb => format!("Version {v} is available. Your package manager installs it."),
            Kind::Dev => format!("Version {v} is available. This development build does not update itself."),
            _ => format!("Version {v} is available."),
        },
        Status::Error(_) => "Couldn't check for updates. mdmail tries again later.".into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_default_profile_updates() {
        assert!(super::enabled_for("default"));
        for p in ["dev", "auto-8792", "test-1"] { assert!(!super::enabled_for(p), "{p}"); }
        // this test process runs under a throwaway profile: it neither approves nor installs
        assert!(!super::enabled());
        assert_eq!(super::approve_next_start(), Err(super::NOT_THIS_PROFILE.to_string()));
        assert_eq!(super::install_now(), Err(super::NOT_THIS_PROFILE.to_string()));
    }

    use super::*;
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn decisions() {
        let v = |s| Version::parse(s).unwrap();
        let current = v("1.0.0");
        assert_eq!(decide(&current, &v("2.0.0"), Kind::Inno), Decision::Install);
        assert_eq!(decide(&current, &v("2.0.0"), Kind::Zip), Decision::Notify);
        assert_eq!(decide(&current, &v("2.0.0"), Kind::Msi), Decision::Notify);
        assert_eq!(decide(&current, &v("2.0.0-beta.1"), Kind::Inno), Decision::UpToDate);
        assert_eq!(decide(&current, &current, Kind::Inno), Decision::UpToDate);
    }

    #[test]
    fn kinds() {
        let exe = Path::new("mdmail.exe");
        for (marker, kind) in [("inno", Kind::Inno), ("msi", Kind::Msi), ("zip", Kind::Zip), ("deb", Kind::Deb)] {
            assert_eq!(detect_kind(exe, Some(marker)), kind);
        }
        assert_eq!(detect_kind(exe, None), Kind::Dev);
    }

    #[test]
    fn approved_start_requires_the_selected_channels_offer_and_a_matching_hash() {
        let approved = Pending {
            version: "9.0.0".into(), channel: "stable".into(), path: "x".into(),
            sha256: "abc".into(), kind: "Inno".into(), approved: true,
        };
        let good = |_: &Path, _: &str| true;
        let offered = |_: &Pending| true;
        let action = |p: &Pending| start_action(Some(p), "1.0.0", offered, good);
        assert_eq!(action(&approved), StartAction::Install);
        let prerelease = Pending { version: "9.0.0-beta.1".into(), channel: "beta".into(), ..approved.clone() };
        assert_eq!(action(&prerelease), StartAction::Discard);
        assert_eq!(action(&Pending { channel: "stable".into(), ..prerelease }), StartAction::Discard);
        assert_eq!(action(&Pending { channel: String::new(), ..approved.clone() }), StartAction::Discard);
        assert_eq!(start_action(Some(&approved), "1.0.0", |_| false, |_, _| panic!("no offered package")), StartAction::Discard);
        assert_eq!(start_action(Some(&approved), "1.0.0", offered, |_, _| false), StartAction::Discard);
        assert_eq!(start_action(Some(&approved), "9.0.0", offered, good), StartAction::Discard);
    }

    #[test]
    fn unapproved_cold_start_never_reads_the_installer_or_the_feed() {
        let p = Pending {
            version: "9.0.0".into(), channel: "stable".into(), path: "x".into(),
            sha256: "abc".into(), kind: "Inno".into(), approved: false,
        };
        for pending in [None, Some(&p)] {
            let action = start_action(pending, "1.0.0",
                |_| panic!("startup tried to read the cached offer"), |_, _| panic!("startup tried to hash the package"));
            assert_eq!(action, StartAction::Nothing);
        }
    }

    #[test]
    fn pending_round_trip() {
        let dir = std::env::temp_dir().join(format!("mdmail-upd-test-{}", std::process::id()));
        let f = dir.join("pending.json");
        let p = Pending { version: "1.2.3".into(), channel: "stable".into(), path: "C:/x/y.msi".into(), sha256: SHA.into(), kind: "Msi".into(), approved: true };
        p.save_to(&f).unwrap();
        assert_eq!(Pending::load_from(&f), Some(p));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn msi_cmd() {
        // paths with spaces and quotes stay data: they only travel as environment values
        let (prog, args, env) = msi_command(r#"C:\u s\b".msi"#, r"C:\p q\mdmail.exe", 42);
        assert!(prog.ends_with(r"\WindowsPowerShell\v1.0\powershell.exe") || prog == "powershell.exe", "{prog}");
        assert_eq!(args.last().unwrap(), MSI_SCRIPT);
        assert!(!args.iter().any(|a| a.contains("b\".msi") || a.contains("p q")));
        assert_eq!(env, vec![("MDMAIL_MSI".to_string(), r#"C:\u s\b".msi"#.to_string()),
            ("MDMAIL_EXE".to_string(), r"C:\p q\mdmail.exe".to_string()), ("MDMAIL_PID".to_string(), "42".to_string())]);
        // waits for this process before installing, relaunches afterwards
        assert!(MSI_SCRIPT.find("Wait-Process").unwrap() < MSI_SCRIPT.find("msiexec").unwrap());
        assert!(MSI_SCRIPT.rfind("MDMAIL_EXE").unwrap() > MSI_SCRIPT.find("msiexec").unwrap());
        // a process that outlives the wait stops the helper before msiexec: nothing is killed
        assert!(MSI_SCRIPT.find("exit 1").unwrap() < MSI_SCRIPT.find("msiexec").unwrap());
        assert!(!MSI_SCRIPT.contains("Stop-Process") && !MSI_SCRIPT.contains("-Force"));
    }

    #[test]
    fn inno_cmd() {
        let (prog, args, env) = inno_command(r#"C:\u s\b".exe"#, r"C:\p q\mdmail.exe", 42);
        assert!(prog.ends_with(r"\WindowsPowerShell\v1.0\powershell.exe") || prog == "powershell.exe", "{prog}");
        assert_eq!(args.last().unwrap(), INNO_SCRIPT);
        assert!(!args.iter().any(|a| a.contains("b\".exe") || a.contains("p q")));
        assert_eq!(env, vec![("MDMAIL_SETUP".to_string(), r#"C:\u s\b".exe"#.to_string()),
            ("MDMAIL_EXE".to_string(), r"C:\p q\mdmail.exe".to_string()), ("MDMAIL_PID".to_string(), "42".to_string())]);
        // waits for this process, then runs the setup silently, then relaunches
        let (wait, run, relaunch) = (INNO_SCRIPT.find("Wait-Process").unwrap(), INNO_SCRIPT.find("MDMAIL_SETUP").unwrap(), INNO_SCRIPT.rfind("MDMAIL_EXE").unwrap());
        assert!(wait < run && run < relaunch);
        for flag in ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"] { assert!(INNO_SCRIPT.contains(flag), "{flag}"); }
        // the arguments are fixed text: no environment value is spliced into them
        assert!(!INNO_SCRIPT.contains("ArgumentList $env"));
        // mdmail saving its draft is never cut short: still running after the wait, the helper
        // gives up before the setup runs, and the app is left running
        assert!(INNO_SCRIPT.find("exit 1").unwrap() < run);
        assert!(!INNO_SCRIPT.contains("Stop-Process") && !INNO_SCRIPT.contains("-Force"));
    }

    #[test]
    fn pending_paths() {
        let dir = std::env::temp_dir().join(format!("mdmail-pp-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("2.0.0")).unwrap();
        let good = dir.join("2.0.0").join("mdmail 2.0.0.msi");
        std::fs::write(&good, b"x").unwrap();
        std::fs::write(dir.join("evil.exe"), b"x").unwrap();
        assert!(pending_path_ok(&good, &dir, "Msi"));
        assert!(!pending_path_ok(&good, &dir, "Zip"));
        // each kind only runs its own package type
        let setup = dir.join("2.0.0").join("mdmail-Setup-2.0.0.exe");
        std::fs::write(&setup, b"x").unwrap();
        assert!(pending_path_ok(&setup, &dir, "Inno"));
        assert!(!pending_path_ok(&setup, &dir, "Msi"));
        assert!(!pending_path_ok(&good, &dir, "Inno"));
        assert!(!pending_path_ok(&dir.join("evil.exe"), &dir, "Msi"));
        assert!(!pending_path_ok(&dir.join("missing.msi"), &dir, "Msi"));
        assert!(!pending_path_ok(Path::new(r#"C:\x" & calc & ".msi"#), &dir, "Msi"));
        let outside = std::env::temp_dir().join(format!("mdmail-pp-out-{}.msi", std::process::id()));
        std::fs::write(&outside, b"x").unwrap();
        assert!(!pending_path_ok(&outside, &dir, "Msi"));
        assert!(!pending_path_ok(&dir.join("2.0.0").join("..").join("..").join(outside.file_name().unwrap()), &dir, "Msi"));
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names() {
        assert_eq!(file_name("https://x/a/mdmail-Setup-1.2.0.exe?x=1", "1.2.0", Kind::Inno), "mdmail-Setup-1.2.0.exe");
        assert_eq!(file_name("https://x/a/", "1.2.0", Kind::Msi), "mdmail-1.2.0.msi");
        assert_eq!(file_name("https://x/a/", "1.2.0", Kind::Inno), "mdmail-1.2.0.exe");
        assert_eq!(file_name("https://x/a/mdmail-Setup-1.2.0.exe", "1.2.0", Kind::Inno), "mdmail-Setup-1.2.0.exe");
        assert_eq!(file_name("https://x/../..", "1.2.0", Kind::Msi), "mdmail-1.2.0.msi");
    }

    /// The whole path over HTTP: a tiny local server hands out the asset; a good hash is
    /// kept, a bad one is deleted.
    #[test]
    fn download_verifies_hash() {
        
        use std::io::{Read, Write};
        let payload = b"mdmail update payload".to_vec();
        let sha = mdshared_app::update::sha256_hex(&payload);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let p2 = payload.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten().take(2) {
                let mut s = s;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", p2.len());
                let _ = s.write_all(&p2);
            }
        });
        let dir = std::env::temp_dir().join(format!("mdmail-dl-test-{}", std::process::id()));
        let c = http().unwrap();
        let url = format!("http://127.0.0.1:{port}/mdmail.msi");
        let got = download(&c, &Asset { url: url.clone(), sha256: sha, size: payload.len() as u64 }, &dir, "2.0.0", Kind::Msi, |_| {}).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), payload);
        assert!(download(&c, &Asset { url, sha256: SHA.into(), size: payload.len() as u64 }, &dir.join("bad"), "2.0.0", Kind::Msi, |_| {}).is_err());
        assert!(!dir.join("bad").join("2.0.0").join("mdmail.msi.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }


    /// An interrupted download leaves `<package>.new` (the toolkit's staging name); the next check
    /// removes it, and nothing else: a verified package and pending.json stay.
    #[test]
    fn interrupted_staging_is_cleaned_and_packages_are_kept() {
        let dir = std::env::temp_dir().join(format!("mdmail-stage-clean-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("2.0.0");
        std::fs::create_dir_all(&folder).unwrap();
        let setup = folder.join("mdmail-Setup-2.0.0.exe");
        assert_eq!(selfupdate::staged(&setup), folder.join("mdmail-Setup-2.0.0.exe.new"));
        std::fs::write(&setup, b"verified").unwrap();
        std::fs::write(selfupdate::staged(&setup), b"half").unwrap();
        std::fs::write(dir.join("pending.json"), b"{}").unwrap();
        std::fs::write(dir.join("stray.new"), b"not in a version folder").unwrap();
        clean_staging(&dir);
        assert!(!selfupdate::staged(&setup).exists());
        assert_eq!(std::fs::read(&setup).unwrap(), b"verified");
        assert!(dir.join("pending.json").exists() && dir.join("stray.new").exists());
        clean_staging(&dir.join("missing"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Drafts are saved by mdmail's own quit flow before anything is replaced or relaunched: the
    /// update never ends the process itself. Once the helper is started the window quits through
    /// `Shell::quit` (which saves the open and parked drafts first), and the helper waits for the
    /// process instead of killing it.
    #[test]
    fn update_install_leaves_ending_the_process_to_the_quit_flow() {
        let unix = |s: &str| s.replace("\r\n", "\n");
        let updater = unix(include_str!("updater.rs"));
        let code = updater.split("#[cfg(test)]\nmod tests").next().unwrap();
        for forbidden in ["process::exit", "Stop-Process", ".kill()", "TerminateProcess", "-Force"] {
            assert!(!code.contains(forbidden), "{forbidden}");
        }
        let view = unix(include_str!("ui/window/settings_view.rs"));
        let finish = view.split("fn finish_update_install").nth(1).unwrap().split("\n    }\n").next().unwrap();
        assert!(finish.contains("Ok(()) => self.quit_after_update(cx)"), "{finish}");
        assert!(!finish.contains("exit"), "{finish}");
        // the quit after the update is the normal one, once Settings has nothing left to lose
        let after = view.split("fn quit_after_update").nth(1).unwrap().split("\n    }\n").next().unwrap();
        assert!(after.contains("self.quit(cx)") && !after.contains("exit"), "{after}");
        let composing = unix(include_str!("ui/window/composing.rs"));
        let quit = composing.split("fn quit(&mut self").nth(1).unwrap().split("\n    }\n").next().unwrap();
        assert!(quit.contains("compose_save(cx, true)") && quit.contains("quit_when_done"), "{quit}");
    }
    /// A server that sends more than the manifest's size, or closes early: both refused,
    /// nothing left behind.
    #[test]
    fn download_size_limits() {
        
        use std::io::{Read, Write};
        let payload = vec![b'z'; 100_000];
        let sha = mdshared_app::update::sha256_hex(&payload);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let p2 = payload.clone();
        std::thread::spawn(move || {
            for (i, s) in l.incoming().flatten().take(2).enumerate() {
                let mut s = s;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                if i == 0 {
                    // twice the promised size, no length header
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                    let _ = s.write_all(&p2);
                    let _ = s.write_all(&p2);
                } else {
                    // announced in full, cut short
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", p2.len());
                    let _ = s.write_all(&p2[..1000]);
                }
            }
        });
        let dir = std::env::temp_dir().join(format!("mdmail-dl-size-{}", std::process::id()));
        let c = http().unwrap();
        let a = Asset { url: format!("http://127.0.0.1:{port}/mdmail.msi"), sha256: sha, size: payload.len() as u64 };
        assert!(download(&c, &a, &dir.join("over"), "2.0.0", Kind::Msi, |_| {}).is_err());
        assert!(!dir.join("over").join("2.0.0").join("mdmail.msi").exists());
        assert!(!dir.join("over").join("2.0.0").join("mdmail.msi.new").exists());
        assert!(download(&c, &a, &dir.join("short"), "2.0.0", Kind::Msi, |_| {}).is_err());
        assert!(!dir.join("short").join("2.0.0").join("mdmail.msi").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod loopback_test;
