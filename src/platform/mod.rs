//! Platform layer: everything that differs between Windows and Linux sits behind these
//! functions, so the rest of mdmail stays the same on both.
//!
//! | what                 | Windows                                 | Linux                                              |
//! |----------------------|-----------------------------------------|----------------------------------------------------|
//! | email view           | none until the new UI (pages and policy: mailview.rs) | same                                 |
//! | secrets              | Credential Manager (keyring)            | Secret Service (keyring, zbus)                     |
//! | system light/dark    | registry `AppsUseLightTheme`            | XDG portal `color-scheme`, then gsettings          |
//! | spell checking       | ISpellChecker (rte/spell.rs)            | hunspell `-a` pipe (platform/hunspell.rs) or none  |
//! | notifications        | WinRT toasts with app id and group      | freedesktop notifications (D-Bus) with actions     |
//! | start at login       | HKCU `...\CurrentVersion\Run` value     | `~/.config/autostart/mdmail.desktop`             |
//! | folders              | %APPDATA% / %LOCALAPPDATA%              | $XDG_CONFIG_HOME / $XDG_DATA_HOME                  |
use std::path::{Path, PathBuf};

pub mod hunspell;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod dns;
#[cfg(unix)]
pub mod unix_instance;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod win;

/// The computer's IANA time zone, for calendar times and assistant prompts.
pub fn local_tz() -> String {
    iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into())
}

/// Settings, sessions and caches that belong to the user (roams on Windows), per profile.
pub fn config_dir() -> PathBuf {
    let root = app_config_dir();
    match crate::profile::subdir(crate::profile::current()) {
        Some(sub) => root.join(sub),
        None => root,
    }
}

/// The config folder of the default profile (other profiles live below it, see `profile.rs`).
fn app_config_dir() -> PathBuf {
    // a test process never writes to the user's real folders: its own throwaway root
    #[cfg(test)]
    { return test_root().join("config"); }
    #[cfg(all(not(test), windows))]
    {
        let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
        PathBuf::from(base).join("mdmail")
    }
    #[cfg(all(not(test), target_os = "macos"))]
    { macos_dir("Application Support") }
    #[cfg(all(not(test), not(any(windows, target_os = "macos"))))]
    {
        xdg_dir("XDG_CONFIG_HOME", ".config").join("mdmail")
    }
}

/// A fresh root for each unit-test process, even when the operating system reuses a PID.
#[cfg(test)]
fn test_root() -> &'static PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let mut nonce = [0; 8];
        getrandom::fill(&mut nonce).expect("generate test directory suffix");
        let suffix = u64::from_ne_bytes(nonce);
        std::env::temp_dir().join(format!("mdmail-test-{}-{suffix:016x}", std::process::id()))
    })
}

/// Large machine-local data: downloaded updates (shared by every profile, `data_dir()/updates`)
/// and the mail view's WebView profile (see [`webview_dir`]).
pub fn data_dir() -> PathBuf {
    #[cfg(test)]
    { return test_root().join("data"); }
    #[cfg(all(not(test), windows))]
    {
        let base = std::env::var("LOCALAPPDATA").or_else(|_| std::env::var("APPDATA")).unwrap_or_else(|_| ".".into());
        PathBuf::from(base).join("mdmail")
    }
    #[cfg(all(not(test), target_os = "macos"))]
    { macos_dir("Caches") }
    #[cfg(all(not(test), not(any(windows, target_os = "macos"))))]
    {
        xdg_dir("XDG_DATA_HOME", ".local/share").join("mdmail")
    }
}

// ---- what belongs to one profile, outside the config folder ----
//
// The config folder is per profile already. The mail view's WebView folder, the folder mail
// attachments are opened from and the print file are not: they each get a name per profile,
// so one profile's sign-out (which deletes them) can never reach another's. The default
// profile keeps the names every earlier version used.

/// The WebView user-data folder of a profile: `<data>/webview-v6` (default, where 0.1.0 and 0.1.1
/// put it) or `<data>/profiles/<profile>/webview-v6`.
pub fn webview_dir_for(profile: &str, data: &Path) -> PathBuf {
    match crate::profile::subdir(profile) {
        Some(sub) => data.join(sub).join("webview-v6"),
        None => data.join("webview-v6"),
    }
}

/// Where attachments and files opened in another program are written: `<temp>/mdmail`
/// (default) or `<temp>/mdmail-<profile>`.
pub fn temp_folder_for(profile: &str, temp: &Path) -> PathBuf {
    if crate::profile::is_default(profile) { temp.join("mdmail") } else { temp.join(format!("mdmail-{profile}")) }
}

/// The file versions before 0.7 wrote the last printed message to: `<temp>/mdmail-print.html`
/// (default) or `<temp>/mdmail-print-<profile>.html`. Printing is gone; sign-out still removes
/// one left behind (signout.rs).
pub fn print_file_for(profile: &str, temp: &Path) -> PathBuf {
    if crate::profile::is_default(profile) { temp.join("mdmail-print.html") } else { temp.join(format!("mdmail-print-{profile}.html")) }
}

/// This process's WebView folder.
pub fn webview_dir() -> PathBuf { webview_dir_for(crate::profile::current(), &data_dir()) }

/// The name a cleared WebView profile is moved to before it is deleted (`EBWebView.old-<pid>`).
#[cfg(windows)]
const OLD_WEBVIEW_PREFIX: &str = "EBWebView.old-";

/// Windows, at start, before the first view is made: the WebView2 browsing data of mdmail's own
/// WebView folder `dir` (a `webview-v6` folder, [`webview_dir`]) is set aside, so cookies and
/// storage of remote content the user allowed in one session leave nothing for the next, as the
/// incognito stores of macOS and Linux do. Only its `EBWebView` folder, and only when nothing
/// holds it: a WebView2 process still holding the profile's `lockfile` (another mdmail of the
/// profile, or the last one's still going) leaves it as it is. The caller calls it only as the
/// first mdmail of the profile. The folder is moved in one step (a move fails while any file in
/// it is open, so it is never half taken); [`remove_old_webview_profiles`] deletes it. The
/// folder set aside, or None when nothing was done. Never fails the start.
#[cfg(windows)]
pub fn clear_webview_profile(dir: &Path) -> Option<PathBuf> {
    use std::os::windows::fs::OpenOptionsExt;
    if !dir.is_absolute() || dir.file_name().is_none_or(|n| n != "webview-v6") { return None; }
    let eb = dir.join("EBWebView");
    if !eb.is_dir() { return None; }
    // a running WebView2 keeps its `lockfile` open without sharing
    let lock = eb.join("lockfile");
    if lock.exists() && std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&lock).is_err() { return None; }
    let old = dir.join(format!("{OLD_WEBVIEW_PREFIX}{}", std::process::id()));
    if old.exists() { let _ = std::fs::remove_dir_all(&old); }
    std::fs::rename(&eb, &old).ok().map(|_| old)
}

/// Deletes the WebView profiles [`clear_webview_profile`] set aside in `dir`, this start's and
/// any an earlier start could not finish. Nothing uses them: errors are left for the next start.
#[cfg(windows)]
pub fn remove_old_webview_profiles(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().starts_with(OLD_WEBVIEW_PREFIX) && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// This process's folder for files opened from mail.
pub fn mail_temp_dir() -> PathBuf { temp_folder_for(crate::profile::current(), &std::env::temp_dir()) }

#[cfg(all(not(test), target_os = "macos"))]
fn macos_dir(folder: &str) -> PathBuf {
    std::env::home_dir().expect("macOS user home directory").join("Library").join(folder).join("mdmail")
}

#[cfg(all(not(test), not(any(windows, target_os = "macos"))))]
fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var(var) {
        Ok(v) if v.starts_with('/') => PathBuf::from(v),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(fallback),
    }
}

/// Where secrets are kept, for setting descriptions.
/// Whether this is the only mdmail running in this session (Windows: a named mutex held
/// until exit). Elsewhere always true for now.
pub fn first_instance() -> bool {
    #[cfg(windows)]
    { win::first_instance() }
    #[cfg(unix)]
    { unix_instance::first_instance() }
    #[cfg(not(any(unix, windows)))]
    { true }
}

/// Windows: write to the console of the process that started this one, when it has one (a GUI-
/// subsystem exe has none of its own, and no console window opens). Elsewhere stdout is there.
pub fn attach_parent_console() {
    #[cfg(windows)]
    // SAFETY: AttachConsole has no preconditions; failure (no parent console) leaves stdout unset
    unsafe { let _ = windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS); }
}

/// Whether this is the first mdmail of this profile to start (Windows: decided by the
/// profile's own mutex, so a second instance of another profile does not count). Elsewhere
/// always true for now.
pub fn first_of_profile() -> bool {
    #[cfg(windows)]
    { win::first_of_profile() }
    #[cfg(unix)]
    { unix_instance::first_of_profile() }
    #[cfg(not(any(unix, windows)))]
    { true }
}

/// Live, at the moment of asking: is another mdmail process of this profile running, one that
/// may have this profile's WebView folder open? Windows: the profile's named mutex, see
/// `win.rs`. Elsewhere there is no such check yet, so the answer is the cautious one, true:
/// sign-out then leaves the WebView folder for the next start's sweep instead of deleting a
/// folder another process might still use.
pub fn other_of_profile_running() -> bool {
    #[cfg(windows)]
    { win::other_of_profile_running() }
    #[cfg(unix)]
    { unix_instance::other_of_profile_running() }
    #[cfg(not(any(unix, windows)))]
    { true }
}

pub fn keystore_name() -> &'static str {
    if cfg!(windows) { "Windows Credential Manager" }
    else if cfg!(target_os = "macos") { "macOS Keychain" }
    else { "your system keyring (Secret Service)" }
}

/// The spell checker's name, for setting descriptions.
pub fn spell_engine_name() -> &'static str {
    if cfg!(windows) { "the Windows spell checker" } else { "hunspell (when installed)" }
}

/// Extensions of files that run code (or carry macros, or point at something that does): never
/// opened from mail without a question.
const RISKY_EXTENSIONS: &[&str] = &[
    "exe", "com", "scr", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "lnk", "url", "msi", "msp", "cpl", "jar", "reg",
    "docm", "xlsm", "pptm", "pif", "msc", "gadget", "scf", "inf", "ps1xml", "psm1", "wsc", "ws", "dll", "sys", "appx", "msix", "application", "dotm", "xlam", "ppam", "sldm",
    "iso", "img", "vhd", "vhdx", "one", "xll", "appref-ms", "settingcontent-ms", "chm", "cab", "py", "pyw",
];

/// macOS and Linux file types that run code or point at something that does (F27). Checked on
/// every OS: a Windows user asked about one loses nothing.
const UNIX_RISKY_EXTENSIONS: &[&str] = &[
    "desktop", "appimage", "sh", "bash", "zsh", "csh", "ksh", "fish", "run", "bin", "command", "tool", "terminal",
    "inetloc", "fileloc", "webloc", "pkg", "mpkg", "dmg", "app", "workflow", "scpt", "scptd", "applescript",
    "osax", "prefpane", "kext", "jnlp", "deb", "rpm", "flatpakref", "snap", "pl", "rb",
];

/// Whether opening an attachment called `name` could run a program: the denylist (the last
/// extension, so `invoice.pdf.exe` and a name with trailing dots or spaces, which Windows drops,
/// count), or on Windows the shell's own verdict for the extension (`AssocIsDangerous`).
pub fn risky_attachment(name: &str) -> bool {
    let n = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    let Some(ext) = n.rsplit_once('.').map(|(_, e)| e) else { return false };
    if RISKY_EXTENSIONS.contains(&ext) || UNIX_RISKY_EXTENSIONS.contains(&ext) { return true; }
    #[cfg(windows)]
    {
        let w: Vec<u16> = format!(".{ext}").encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: a NUL-terminated UTF-16 string that outlives the call.
        return unsafe { windows::Win32::UI::Shell::AssocIsDangerous(windows::core::PCWSTR(w.as_ptr())) }.as_bool();
    }
    #[cfg(not(windows))]
    false
}

/// A new, empty folder inside the mail temp folder for one opened file (never an overwrite, never
/// "file in use" from an earlier open of the same name).
pub fn fresh_open_dir() -> std::io::Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let base = mail_temp_dir();
    std::fs::create_dir_all(&base)?;
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    loop {
        let dir = base.join(format!("open-{:x}-{:x}-{}", t, std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Marks a file as coming from the internet (Mark of the Web: the `Zone.Identifier` stream, zone 3),
/// so Windows' own checks (SmartScreen, Office Protected View) apply to it. A disk without alternate
/// streams (FAT) gives an error; the caller decides.
#[cfg(windows)]
pub fn mark_from_internet(path: &Path) -> std::io::Result<()> {
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    std::fs::write(PathBuf::from(stream), b"[ZoneTransfer]
ZoneId=3
")
}

/// macOS: the `com.apple.quarantine` attribute, so Gatekeeper asks before the file (or what it
/// unpacks to) runs. Set with the system's `xattr` tool to keep this free of FFI. Not built or
/// run yet (F27): only the Windows build is tested here.
#[cfg(target_os = "macos")]
pub fn mark_from_internet(path: &Path) -> std::io::Result<()> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let ok = std::process::Command::new("/usr/bin/xattr")
        .arg("-w").arg("com.apple.quarantine").arg(format!("0083;{secs:x};mdmail;")).arg(path)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .status()?.success();
    if ok { Ok(()) } else { Err(std::io::Error::other("xattr failed")) }
}

/// Linux has no common "from the internet" mark: the risky-type question covers it.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn mark_from_internet(_path: &Path) -> std::io::Result<()> { Ok(()) }

/// Writes a file the user saved from mail and marks it as downloaded ([`mark_from_internet`]).
/// A disk without alternate streams keeps the file unmarked: the user chose to save it there.
/// A zip carries the mark to what Explorer extracts from it.
pub fn save_from_internet(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)?;
    let _ = mark_from_internet(path);
    Ok(())
}

/// Open a web address or a folder with the system's default handler.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open").args(["--", url]).spawn();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// The local map-app URI for searching `query` on this computer (nothing is sent from mdmail).
pub fn map_url(query: &str) -> Option<String> {
    let q = query.trim();
    if q.is_empty() { return None; }
    #[cfg(windows)]
    let base = "bingmaps:";
    #[cfg(target_os = "macos")]
    let base = "maps:";
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = "geo:0,0";
    let mut url = reqwest::Url::parse(base).ok()?;
    url.query_pairs_mut().append_pair("q", q);
    Some(url.into())
}

/// Open the local map app to search for `query` as written.
pub fn open_map(query: &str) -> bool {
    let Some(url) = map_url(query) else { return false };
    open_url(&url);
    true
}

/// Plain text to the clipboard.
pub fn copy_text(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("clip.exe");
        cmd.creation_flags(0x0800_0000);
        let Ok(mut child) = cmd.stdin(std::process::Stdio::piped()).spawn() else { return false };
        let ok = child.stdin.take().is_some_and(|mut s| s.write_all(text.as_bytes()).is_ok());
        ok && child.wait().is_ok_and(|s| s.success())
    }
    #[cfg(not(windows))]
    {
        arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())).is_ok()
    }
}

/// UTF-16 with the closing NUL that CF_UNICODETEXT wants.
pub fn utf16z(text: &str) -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() }

/// A secret (an app password, an API key, a TOTP link) to the clipboard, kept out of Windows'
/// clipboard history, cloud clipboard and clipboard monitors: the text is set together with the
/// `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory` (0) and
/// `CanUploadToCloudClipboard` (0) formats. Elsewhere it is the plain clipboard (a history there
/// is the desktop's own).
pub fn copy_secret(text: &str) -> bool { set_clipboard(text, true) }

/// Text to the clipboard exactly as given (Copy code's preview, v32-copycode): set as
/// CF_UNICODETEXT through the Win32 clipboard, not piped through `clip.exe` (which reads its input
/// in a code page and could change it). Refused (false) for text holding a NUL: the clipboard's
/// text ends at the first one. Elsewhere it is the plain clipboard.
pub fn copy_exact(text: &str) -> bool {
    if text.contains('\0') { return false; }
    #[cfg(windows)]
    { set_clipboard(text, false) }
    #[cfg(not(windows))]
    { copy_text(text) }
}

/// The clipboard's Unicode text (tests: what Copy code wrote, read back).
#[cfg(all(windows, test))]
pub fn clipboard_text() -> Option<String> {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalSize(mem: *mut c_void) -> usize;
    }
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(std::ptr::null_mut()) != 0 { opened = true; break; }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        if !opened { return None; }
        let h = GetClipboardData(13);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let units = std::slice::from_raw_parts(p, GlobalSize(h) / 2);
                let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
                out = String::from_utf16(&units[..end]).ok();
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

/// Sets `text` as the clipboard's Unicode text; `private`: also the formats that keep it out of
/// clipboard history, the cloud clipboard and clipboard monitors.
fn set_clipboard(text: &str, private: bool) -> bool {
    #[cfg(windows)]
    {
        let private_formats: [(&str, &[u8]); 3] = [
            ("ExcludeClipboardContentFromMonitorProcessing", &[1, 0, 0, 0]),
            ("CanIncludeInClipboardHistory", &[0; 4]), ("CanUploadToCloudClipboard", &[0; 4]),
        ];
        write_windows_clipboard(text, if private { &private_formats } else { &[] }, false)
    }
    #[cfg(not(windows))]
    {
        let _ = private;
        copy_text(text)
    }
}

#[cfg(windows)]
pub(crate) fn clipboard_formats() -> (bool, bool, bool) {
    #[link(name = "user32")]
    extern "system" {
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
    }
    unsafe {
        let available = |format| format != 0 && IsClipboardFormatAvailable(format) != 0;
        (
            available(13), // CF_UNICODETEXT
            available(RegisterClipboardFormatW(utf16z("HTML Format").as_ptr())),
            available(17) || available(RegisterClipboardFormatW(utf16z("PNG").as_ptr())), // CF_DIBV5
        )
    }
}

/// Calls `read` with the full raw UTF-8 bytes of the Windows `"HTML Format"` clipboard payload
/// (up to the first NUL), including the CF_HTML header and `<head>` styles that arboard strips.
#[cfg(windows)]
pub(crate) fn with_clipboard_html<R>(read: impl FnOnce(&[u8]) -> R) -> Option<R> {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalSize(mem: *mut c_void) -> usize;
    }
    unsafe {
        let fmt = RegisterClipboardFormatW(utf16z("HTML Format").as_ptr());
        if fmt == 0 || IsClipboardFormatAvailable(fmt) == 0 { return None; }
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(std::ptr::null_mut()) != 0 { opened = true; break; }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        if !opened { return None; }
        let h = GetClipboardData(fmt);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h) as *const u8;
            if !p.is_null() {
                let slice = std::slice::from_raw_parts(p, GlobalSize(h));
                let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                out = Some(read(&slice[..end]));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

#[cfg(windows)]
pub(crate) fn copy_clipboard_png(html: &str, plain: &str, png: &[u8]) -> bool {
    const START: &str = "<html><body><!--StartFragment-->";
    const END: &str = "<!--EndFragment--></body></html>";
    fn header(html: usize, end: usize, start_frag: usize, end_frag: usize) -> String {
        format!("Version:1.0\r\nStartHTML:{html:010}\r\nEndHTML:{end:010}\r\nStartFragment:{start_frag:010}\r\nEndFragment:{end_frag:010}\r\n")
    }
    let start_html = header(0, 0, 0, 0).len();
    let start_frag = start_html + START.len();
    let end_frag = start_frag + html.len();
    let header = header(start_html, end_frag + END.len(), start_frag, end_frag);
    let data = format!("{header}{START}{html}{END}\0");
    write_windows_clipboard(plain, &[("PNG", png), ("HTML Format", data.as_bytes())], true)
}

#[cfg(windows)]
fn write_windows_clipboard(text: &str, formats: &[(&str, &[u8])], require_formats: bool) -> bool {
        use std::ffi::c_void;
        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(owner: *mut c_void) -> i32;
            fn CloseClipboard() -> i32;
            fn EmptyClipboard() -> i32;
            fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
            fn RegisterClipboardFormatW(name: *const u16) -> u32;
            fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32,
                parent: *mut c_void, menu: *mut c_void, inst: *mut c_void, param: *mut c_void) -> *mut c_void;
            fn DestroyWindow(hwnd: *mut c_void) -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
            fn GlobalLock(mem: *mut c_void) -> *mut c_void;
            fn GlobalUnlock(mem: *mut c_void) -> i32;
            fn GlobalFree(mem: *mut c_void) -> *mut c_void;
        }
        const GMEM_MOVEABLE: u32 = 2;
        const CF_UNICODETEXT: u32 = 13;
        // a movable block holding `bytes`; None when memory is short
        unsafe fn block(bytes: &[u8]) -> Option<*mut c_void> {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if h.is_null() { return None; }
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() { GlobalFree(h); return None; }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(h);
            Some(h)
        }
        unsafe {
            // EmptyClipboard with no owner window makes SetClipboardData fail: the clipboard is
            // opened for a message-only window (parent HWND_MESSAGE, -3) of this thread
            let class = utf16z("STATIC");
            let owner = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, -3isize as *mut c_void,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            let mut opened = false;
            for _ in 0..10 {
                if OpenClipboard(owner) != 0 { opened = true; break; }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            if !opened { if !owner.is_null() { DestroyWindow(owner); } return false; }
            if EmptyClipboard() == 0 {
                CloseClipboard();
                if !owner.is_null() { DestroyWindow(owner); }
                return false;
            }
            let wide: Vec<u8> = utf16z(text).iter().flat_map(|u| u.to_le_bytes()).collect();
            let mut ok = false;
            if let Some(h) = block(&wide) {
                // the clipboard owns the block once it is set; on failure it is ours to free
                if SetClipboardData(CF_UNICODETEXT, h).is_null() { GlobalFree(h); } else { ok = true; }
            }
            if ok {
                for (name, bytes) in formats {
                    let f = RegisterClipboardFormatW(utf16z(name).as_ptr());
                    let written = f != 0 && block(bytes).is_some_and(|h| {
                        if SetClipboardData(f, h).is_null() { GlobalFree(h); false } else { true }
                    });
                    if require_formats && !written {
                        ok = false;
                    }
                }
            }
            CloseClipboard();
            if !owner.is_null() { DestroyWindow(owner); }
            ok
        }
}

/// The system's app theme: Some(true) for dark, None when it can't be told.
pub fn system_dark() -> Option<bool> {
    #[cfg(windows)]
    {
        win::apps_use_light_theme().map(|light| !light)
    }
    #[cfg(not(windows))]
    {
        let run = |cmd: &str, args: &[&str]| -> Option<String> {
            let o = std::process::Command::new(cmd).args(args).output().ok()?;
            o.status.success().then(|| String::from_utf8_lossy(&o.stdout).to_string())
        };
        // org.freedesktop.appearance color-scheme: 0 no preference, 1 dark, 2 light
        let portal = |method: &str| run("dbus-send", &["--session", "--print-reply=literal", "--reply-timeout=1000", "--dest=org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop", &format!("org.freedesktop.portal.Settings.{method}"), "string:org.freedesktop.appearance", "string:color-scheme"]);
        if let Some(v) = portal("ReadOne").or_else(|| portal("Read")).and_then(|o| parse_portal_scheme(&o)) {
            return Some(v);
        }
        if let Some(v) = run("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]).and_then(|o| parse_gsettings_scheme(&o)) {
            return Some(v);
        }
        run("gsettings", &["get", "org.gnome.desktop.interface", "gtk-theme"]).map(|o| o.to_lowercase().contains("dark"))
    }
}

/// dbus-send's literal reply to Settings.ReadOne/Read: "variant uint32 1" (or a variant in a
/// variant from older portals). 1 dark, 2 light, 0 no preference (None).
#[cfg_attr(windows, allow(dead_code))]
pub fn parse_portal_scheme(out: &str) -> Option<bool> {
    let n: u32 = out.split_whitespace().skip_while(|w| *w != "uint32").nth(1)?.parse().ok()?;
    match n { 1 => Some(true), 2 => Some(false), _ => None }
}

/// `gsettings get org.gnome.desktop.interface color-scheme`: 'prefer-dark' | 'prefer-light' | 'default'.
#[cfg_attr(windows, allow(dead_code))]
pub fn parse_gsettings_scheme(out: &str) -> Option<bool> {
    let v = out.trim().trim_matches('\'');
    match v { "prefer-dark" => Some(true), "prefer-light" => Some(false), _ => None }
}

// ---------------- start at login ----------------

/// What turning "Start when you sign in" on or off writes. Built separately from applying it
/// so the exact change can be tested without touching the computer.
#[derive(Debug, Clone, PartialEq)]
pub enum Autostart {
    /// HKCU\Software\Microsoft\Windows\CurrentVersion\Run, value `name`: the command, or removed (None).
    WindowsRun { name: String, command: Option<String> },
    /// An XDG autostart entry: written, or removed (None).
    DesktopFile { path: PathBuf, contents: Option<String> },
    #[cfg(target_os = "macos")]
    LaunchAgent { path: PathBuf, program: Option<PathBuf> },
}

/// Argument the login entry starts mdmail with ("Start in the tray" applies only then).
pub const AUTOSTART_ARG: &str = "--autostart";

/// The program to start: the AppImage itself when running from one (its mount point changes
/// every run), else this executable.
pub fn launcher_path() -> PathBuf {
    if let Some(p) = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()) { return PathBuf::from(p); }
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mdmail"))
}

#[cfg(target_os = "macos")]
pub fn autostart_plan(enable: bool, exe: &Path) -> Autostart {
    Autostart::LaunchAgent { path: macos::agent_path(), program: enable.then(|| exe.to_path_buf()) }
}

#[cfg(not(target_os = "macos"))]
pub fn autostart_plan(enable: bool, exe: &std::path::Path) -> Autostart {
    if cfg!(windows) {
        Autostart::WindowsRun { name: "mdmail".into(), command: enable.then(|| format!("\"{}\" {AUTOSTART_ARG}", exe.display())) }
    } else {
        let path = std::env::var("XDG_CONFIG_HOME").ok().filter(|v| v.starts_with('/')).map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config"))
            .join("autostart").join("mdmail.desktop");
        let exec = exe.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
        Autostart::DesktopFile {
            path,
            contents: enable.then(|| format!(
                "[Desktop Entry]\nType=Application\nName=mdmail\nComment=Mail, calendar and contacts\nExec=\"{exec}\" {AUTOSTART_ARG}\nIcon=mdmail\nTerminal=false\nX-GNOME-Autostart-enabled=true\n")),
        }
    }
}

/// Whether a Run value's command is the one `autostart_plan` writes (quotes and case aside the
/// same program and argument).
pub fn same_command(have: &str, want: &str) -> bool {
    let norm = |s: &str| s.trim().to_lowercase().replace('/', "\\");
    norm(have) == norm(want)
}

/// Whether mdmail really starts at sign-in now: its Run value starts this program and Task
/// Manager's Startup apps has not turned it off (Windows), or its autostart file is there
/// (Linux). Read only.
pub fn autostart_active() -> bool {
    match autostart_plan(true, &launcher_path()) {
        Autostart::WindowsRun { name, command } => {
            #[cfg(windows)]
            { win::run_value(&name).is_some_and(|v| command.as_deref().is_some_and(|c| same_command(&v, c))) && !win::startup_disabled(&name) }
            #[cfg(not(windows))]
            { let _ = (name, command); false }
        }
        Autostart::DesktopFile { path, .. } => path.exists(),
        #[cfg(target_os = "macos")]
        Autostart::LaunchAgent { path, .. } => macos::autostart_active(&path),
    }
}

/// Write the plan. Only ever called from the user's own toggle in Settings.
pub fn apply_autostart(plan: &Autostart, by_user: bool) -> Result<(), String> {
    match plan {
        Autostart::WindowsRun { name, command } => {
            #[cfg(windows)]
            { win::set_run_value(name, command.as_deref(), by_user) }
            #[cfg(not(windows))]
            { let _ = (name, command, by_user); Err("not on Windows".into()) }
        }
        #[cfg(target_os = "macos")]
        Autostart::LaunchAgent { path, program } => macos::apply_autostart(path, program.as_deref(), by_user),
        Autostart::DesktopFile { path, contents } => match contents {
            Some(c) => {
                if let Some(d) = path.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
                std::fs::write(path, c).map_err(|e| e.to_string())
            }
            None => match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
        },
    }
}

/// The proxy the system uses for `url` (`http://host:port`), None for a direct connection: on
/// Windows the user's proxy settings, a proxy script and automatic detection included (WinHTTP,
/// as WebView2 follows them). Blocking (a proxy script may be fetched): call it on a worker.
pub fn proxy_for(url: &str) -> Option<String> {
    #[cfg(windows)]
    { win::proxy_for(url) }
    #[cfg(target_os = "macos")]
    { macos::proxy_for(url) }
    #[cfg(not(any(windows, target_os = "macos")))]
    { let _ = url; None }
}

/// The proxy for a URL from a Windows proxy list: `host:port` entries separated by `;` or white
/// space, each maybe for one scheme (`http=`, `https=`; `socks=` and others are not used). An
/// https URL takes an `https=` or a plain entry, an http URL an `http=` or a plain one.
pub fn pick_proxy(list: &str, https: bool) -> Option<String> {
    let entries: Vec<&str> = list.split([';', ' ', '\t', '\r', '\n']).map(str::trim).filter(|e| !e.is_empty()).collect();
    let want = if https { "https=" } else { "http=" };
    let pick = entries.iter().find_map(|e| e.strip_prefix(want))
        .or_else(|| entries.iter().copied().find(|e| !e.contains('=')))?;
    let hp = pick.trim().trim_start_matches("http://");
    let ok = !hp.is_empty() && hp.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']' | '_'));
    ok.then(|| format!("http://{hp}"))
}

/// Whether `host` is in a Windows proxy bypass list (`;` separated, `*` wildcards, `<local>` for
/// names without a dot).
pub fn bypassed(host: &str, list: &str) -> bool {
    fn glob(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => glob(&p[1..], s) || (!s.is_empty() && glob(p, &s[1..])),
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => glob(&p[1..], &s[1..]),
            _ => false,
        }
    }
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    list.split([';', ' ', '\t']).map(str::trim).filter(|e| !e.is_empty()).any(|e| {
        let e = e.to_ascii_lowercase();
        let e = e.trim_start_matches("http://").trim_start_matches("https://");
        if e == "<local>" { return !host.contains('.') && !host.contains(':'); }
        glob(e.as_bytes(), host.as_bytes())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proxy_is_picked_for_the_scheme_and_bypassed_by_the_list() {
        assert_eq!(pick_proxy("proxy.example:8080", true), Some("http://proxy.example:8080".into()));
        assert_eq!(pick_proxy("http=h1:80;https=h2:443", true), Some("http://h2:443".into()));
        assert_eq!(pick_proxy("http=h1:80;https=h2:443", false), Some("http://h1:80".into()));
        assert_eq!(pick_proxy("http=h1:80", true), None, "only an http proxy: https goes direct");
        assert_eq!(pick_proxy("socks=s:1080", true), None);
        assert_eq!(pick_proxy("a:1; b:2", true), Some("http://a:1".into()));
        assert_eq!(pick_proxy("", true), None);
        assert_eq!(pick_proxy("h:1/x", true), None);
        assert!(bypassed("intranet", "<local>"));
        assert!(!bypassed("news.example.net", "<local>"));
        assert!(bypassed("img.example.com", "*.example.com;<local>"));
        assert!(bypassed("10.1.2.3", "10.*"));
        assert!(!bypassed("example.org", "*.example.com"));
    }

    #[test]
    fn clipboard_text_is_utf16_with_a_nul() {
        assert_eq!(utf16z(""), vec![0]);
        assert_eq!(utf16z("aé"), vec![0x61, 0xe9, 0]);
    }

    #[test]
    fn portal_reply() {
        assert_eq!(parse_portal_scheme("   variant       uint32 1\n"), Some(true));
        assert_eq!(parse_portal_scheme("   variant       variant       uint32 2\n"), Some(false));
        assert_eq!(parse_portal_scheme("   variant       uint32 0\n"), None);
        assert_eq!(parse_portal_scheme("Error org.freedesktop.portal.Error.NotFound"), None);
    }

    #[test]
    fn gsettings_reply() {
        assert_eq!(parse_gsettings_scheme("'prefer-dark'\n"), Some(true));
        assert_eq!(parse_gsettings_scheme("'prefer-light'"), Some(false));
        assert_eq!(parse_gsettings_scheme("'default'"), None);
    }

    #[test]
    fn autostart_plans() {
        let exe = std::path::Path::new(if cfg!(windows) { r"C:\Apps\mdmail\mdmail.exe" } else { "/opt/mdmail.AppImage" });
        match autostart_plan(true, exe) {
            #[cfg(target_os = "macos")]
            Autostart::LaunchAgent { path, program } => {
                assert!(path.ends_with("Library/LaunchAgents/com.kaan88.mdmail.plist"));
                assert_eq!(program.as_deref(), Some(exe));
            }
            Autostart::WindowsRun { name, command } => {
                assert_eq!(name, "mdmail");
                assert_eq!(command.as_deref(), Some(r#""C:\Apps\mdmail\mdmail.exe" --autostart"#));
            }
            Autostart::DesktopFile { path, contents } => {
                assert!(path.ends_with("autostart/mdmail.desktop"));
                let c = contents.unwrap();
                assert!(c.contains("Exec=\"/opt/mdmail.AppImage\" --autostart\n"), "{c}");
                assert!(c.starts_with("[Desktop Entry]\nType=Application\n"));
            }
        }
        match autostart_plan(false, exe) {
            #[cfg(target_os = "macos")]
            Autostart::LaunchAgent { program, .. } => assert!(program.is_none()),
            Autostart::WindowsRun { command, .. } => assert!(command.is_none()),
            Autostart::DesktopFile { contents, .. } => assert!(contents.is_none()),
        }
    }

    #[test]
    fn folders() {
        // a test process runs under its own throwaway profile, never the user's folder
        assert!(config_dir().starts_with(app_config_dir()));
        assert!(config_dir().ends_with(crate::profile::test_profile()));
        // and in a throwaway root of its own, not under %APPDATA% / %LOCALAPPDATA%
        assert!(config_dir().starts_with(std::env::temp_dir()) && data_dir().starts_with(std::env::temp_dir()));
        assert!(data_dir().ends_with("data") && data_dir().starts_with(test_root()));
    }

    #[test]
    fn webview_temp_and_print_names_are_per_profile() {
        let (data, temp) = (Path::new("/d"), Path::new("/t"));
        // Attachments and printing keep their names. The fresh account store starts a new WebView.
        assert_eq!(webview_dir_for("default", data), data.join("webview-v6"));
        assert_eq!(temp_folder_for("default", temp), temp.join("mdmail"));
        assert_eq!(print_file_for("default", temp), temp.join("mdmail-print.html"));
        // any other profile has its own, none of them inside or equal to the default's
        let w = webview_dir_for("dev", data);
        assert_eq!(w, data.join("profiles").join("dev").join("webview-v6"));
        assert_ne!(w, webview_dir_for("default", data));
        assert_ne!(w, webview_dir_for("qa", data));
        assert!(!w.starts_with(data.join("webview-v6")) && !data.join("webview-v6").starts_with(&w));
        assert_eq!(temp_folder_for("dev", temp), temp.join("mdmail-dev"));
        assert!(!temp_folder_for("dev", temp).starts_with(temp.join("mdmail")));
        assert_eq!(print_file_for("dev", temp), temp.join("mdmail-print-dev.html"));
        assert_ne!(print_file_for("dev", temp), print_file_for("qa", temp));
        // this process is a test profile: its own names
        assert!(webview_dir().ends_with(Path::new("profiles").join(crate::profile::test_profile()).join("webview-v6")));
        assert!(mail_temp_dir().ends_with(format!("mdmail-{}", crate::profile::test_profile())));
    }

    /// The last session's WebView2 browsing data goes at start: only `EBWebView` of a
    /// `webview-v6` folder, never while its lockfile is held, and what an earlier start left is
    /// deleted too.
    #[cfg(windows)]
    #[test]
    fn the_webview_profile_is_cleared_at_start_unless_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = test_root().join("webview-clear").join("webview-v6");
        let eb = dir.join("EBWebView");
        std::fs::create_dir_all(eb.join("Default")).unwrap();
        std::fs::write(eb.join("Default").join("Cookies"), "c").unwrap();
        std::fs::write(eb.join("lockfile"), "").unwrap();
        std::fs::write(dir.join("keep.txt"), "k").unwrap();
        std::fs::create_dir_all(dir.join("EBWebView.old-1")).unwrap();
        // held as a running WebView2 holds it: nothing moves
        let held = std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(eb.join("lockfile")).unwrap();
        assert_eq!(clear_webview_profile(&dir), None);
        assert!(eb.join("Default").join("Cookies").exists());
        drop(held);
        // a file open inside (no lockfile): the move fails and nothing is half deleted
        std::fs::remove_file(eb.join("lockfile")).unwrap();
        let open = std::fs::File::open(eb.join("Default").join("Cookies")).unwrap();
        assert_eq!(clear_webview_profile(&dir), None);
        assert!(eb.join("Default").join("Cookies").exists());
        drop(open);
        // free: set aside, then deleted with the earlier start's leftover; the rest stays
        let old = clear_webview_profile(&dir).expect("set aside");
        assert!(!eb.exists() && old.join("Default").join("Cookies").exists());
        remove_old_webview_profiles(&dir);
        assert!(!old.exists() && !dir.join("EBWebView.old-1").exists());
        assert!(dir.join("keep.txt").exists());
        assert_eq!(clear_webview_profile(&dir), None, "nothing left");
        // only mdmail's own folder
        let other = test_root().join("webview-clear").join("other");
        std::fs::create_dir_all(other.join("EBWebView")).unwrap();
        assert_eq!(clear_webview_profile(&other), None);
        assert!(other.join("EBWebView").exists());
        let _ = std::fs::remove_dir_all(test_root().join("webview-clear"));
    }

    #[test]
    fn risky_attachments() {
        for n in ["a.exe", "A.SCR", "x.pdf.exe", "setup.msi", "m.docm", "run.ps1", "x.js", "link.lnk", "web.url", "a.exe.", "a.exe ", "r.reg", "t.jar", "q.HTA", "weird name.vbs",
            "a.iso", "a.img", "a.vhd", "a.vhdx", "a.one", "a.xll", "a.appref-ms", "a.settingcontent-ms", "a.chm", "a.cab", "a.py", "a.PYW", "invoice.pdf.hta",
            "x.desktop", "x.AppImage", "x.sh", "x.command", "x.terminal", "x.inetloc", "x.pkg", "x.dmg", "x.app", "x.webloc"] {
            assert!(risky_attachment(n), "{n}");
        }
        for n in ["notes.txt", "photo.jpg", "a.pdf", "noextension", "exe", "report.docx", ".hidden"] {
            assert!(!risky_attachment(n) || cfg!(windows), "{n}");
        }
        assert!(!risky_attachment("noextension") && !risky_attachment("exe"));
    }

    #[test]
    fn saved_files_carry_the_mark_of_the_web() {
        let d = fresh_open_dir().unwrap();
        let f = d.join("saved.zip");
        std::fs::write(&f, b"older").unwrap();
        save_from_internet(&f, b"newer").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"newer");
        if cfg!(windows) {
            let mut z = f.as_os_str().to_os_string();
            z.push(":Zone.Identifier");
            assert!(std::fs::read_to_string(z).unwrap().contains("ZoneId=3"));
        } else {
            assert!(!d.join("saved.zip:Zone.Identifier").exists());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn each_open_gets_its_own_folder_and_the_mark_of_the_web() {
        let a = fresh_open_dir().unwrap();
        let b = fresh_open_dir().unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with(mail_temp_dir()) && a.is_dir());
        let f = a.join("x.txt");
        std::fs::write(&f, b"x").unwrap();
        if cfg!(windows) {
            mark_from_internet(&f).unwrap();
            let mut z = f.as_os_str().to_os_string();
            z.push(":Zone.Identifier");
            assert_eq!(std::fs::read_to_string(z).unwrap(), "[ZoneTransfer]
ZoneId=3
");
        }
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn map_url_encodes_room_query_and_skips_blank() {
        assert_eq!(map_url("   "), None);
        let url = map_url("Room 2, third floor & west").unwrap();
        assert!(url.contains("q=Room+2%2C+third+floor+%26+west") || url.contains("q=Room%202%2C%20third%20floor%20%26%20west"), "unexpected url: {url}");
        if cfg!(windows) { assert!(url.starts_with("bingmaps:?")); }
    }
}
