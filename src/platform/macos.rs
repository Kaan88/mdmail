//! AppKit and system services used by the macOS desktop.
use std::ffi::{c_char, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const AGENT_ID: &str = "com.kaan88.mdmail";

extern "C" {
    fn mdmail_macos_initialize(notifications: bool);
    fn mdmail_macos_notify(json: *const c_char);
    fn mdmail_macos_badge(unread: i64);
    fn mdmail_macos_default_handler(calendar: bool) -> bool;
    fn mdmail_macos_is_bundled() -> bool;
    fn mdmail_macos_set_default(calendar: bool) -> i32;
    fn mdmail_macos_write_agent(path: *const c_char, exe: *const c_char, profile: *const c_char) -> bool;
    fn mdmail_macos_proxy(url: *const c_char) -> *mut c_char;
}

/// Called on the main thread before winit creates its event loop.
pub(crate) fn initialize() {
    unsafe { mdmail_macos_initialize(!crate::automation::enabled()); }
}

#[no_mangle]
extern "C" fn mdmail_receive_link(value: *const c_char) -> bool {
    // The bridge passes UTF-8 owned by an NSString for the duration of the call.
    if value.is_null() { return false; }
    let Ok(value) = (unsafe { CStr::from_ptr(value) }).to_str() else { return false; };
    crate::ui::receive_desktop_link(value)
}

#[no_mangle]
extern "C" fn mdmail_receive_notification(action: *const c_char, context: *const c_char, profile: *const c_char) {
    if action.is_null() || context.is_null() || profile.is_null() { return; }
    let (action, context, profile) = unsafe {
        (CStr::from_ptr(action), CStr::from_ptr(context), CStr::from_ptr(profile))
    };
    if profile.to_bytes() != crate::profile::current().as_bytes() { return; }
    let (Ok(action), Ok(context)) = (action.to_str(), context.to_str()) else { return; };
    crate::ui::receive_desktop_notification(crate::notify::Activation { action: action.into(), context: context.into() });
}

pub(crate) fn notify(n: crate::notify::Note) {
    let json = serde_json::json!({
        "id": n.id, "group": n.group, "title": n.title, "body": n.body,
        "context": n.context, "sound": n.sound, "actions": n.actions, "profile": crate::profile::current(),
    });
    if let Ok(json) = CString::new(json.to_string()) {
        unsafe { mdmail_macos_notify(json.as_ptr()); }
    }
}

/// Called by the application's main thread along with the tray badge.
pub(crate) fn set_badge(unread: i64) { unsafe { mdmail_macos_badge(unread); } }

pub(crate) fn is_bundled() -> bool { unsafe { mdmail_macos_is_bundled() } }

pub(crate) fn default_handler(calendar: bool) -> bool {
    unsafe { mdmail_macos_default_handler(calendar) }
}

pub(crate) fn set_default(calendar: bool) -> Result<String, String> {
    if !is_bundled() { return Err("Open mdmail.app to set it as a default handler.".into()); }
    let result = unsafe { mdmail_macos_set_default(calendar) };
    if result != 0 {
        return Err(format!("Launch Services could not set the default handler (macOS error {result})."));
    }
    Ok(if calendar { "mdmail now opens calendar links and iCalendar files." } else { "mdmail now opens mailto: links." }.into())
}

pub(crate) fn agent_path() -> PathBuf {
    std::env::home_dir().expect("macOS user home directory").join("Library/LaunchAgents").join(format!("{AGENT_ID}.plist"))
}

fn gui_domain() -> String { format!("gui/{}", unsafe { libc::geteuid() }) }

pub(crate) fn autostart_active(path: &Path) -> bool {
    if !path.is_file() { return false; }
    let out = std::process::Command::new("/bin/launchctl").args(["print-disabled", &gui_domain()]).output();
    let label = format!("\"{AGENT_ID}\"");
    !out.is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).lines().any(|line| {
        line.split_once("=>").is_some_and(|(key, value)| key.trim() == label && matches!(value.trim(), "true" | "disabled"))
    }))
}

pub(crate) fn apply_autostart(path: &Path, exe: Option<&Path>, by_user: bool) -> Result<(), String> {
    let Some(exe) = exe else {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
    };
    if !is_bundled() { return Err("Open mdmail.app to turn on Start at login.".into()); }
    std::fs::create_dir_all(path.parent().expect("LaunchAgent directory")).map_err(|e| e.to_string())?;
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let exe = CString::new(exe.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let profile = CString::new(crate::profile::current()).expect("sanitized profile");
    if !unsafe { mdmail_macos_write_agent(path.as_ptr(), exe.as_ptr(), profile.as_ptr()) } {
        return Err("Could not write the mdmail LaunchAgent.".into());
    }
    if by_user {
        let service = format!("{}/{AGENT_ID}", gui_domain());
        let out = std::process::Command::new("/bin/launchctl").args(["enable", &service]).output().map_err(|e| e.to_string())?;
        if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()); }
    }
    Ok(())
}

pub(crate) fn proxy_for(url: &str) -> Option<String> {
    let url = CString::new(url).ok()?;
    let answer = unsafe { mdmail_macos_proxy(url.as_ptr()) };
    if answer.is_null() { return None; }
    // The bridge returns a strdup allocation, which we own after the call.
    let result = unsafe { CStr::from_ptr(answer) }.to_str().ok().map(str::to_owned);
    unsafe { libc::free(answer.cast()); }
    result
}
