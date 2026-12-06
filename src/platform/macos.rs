//! AppKit and system services used by the macOS desktop.
use std::ffi::{c_char, CStr, CString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const AGENT_ID: &str = "com.kaan88.mdmail";

extern "C" {
    fn mdmail_macos_initialize(notifications: bool);
    fn mdmail_macos_notify(json: *const c_char);
    fn mdmail_macos_title_inset(view: *const std::ffi::c_void) -> f64;
    fn mdmail_macos_badge(unread: i64);
    fn mdmail_macos_default_handler(calendar: bool) -> bool;
    fn mdmail_macos_is_bundled() -> bool;
    fn mdmail_macos_set_default(calendar: bool) -> i32;
    fn mdmail_macos_write_agent(
        path: *const c_char,
        exe: *const c_char,
        profile: *const c_char,
    ) -> bool;
    fn mdmail_macos_proxy(url: *const c_char) -> *mut c_char;
}

pub(crate) fn title_inset(window: &winit::window::Window, windowed: &std::cell::Cell<f32>) -> f32 {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if window.fullscreen().is_some() { return 0.0; }
    let Ok(handle) = window.window_handle() else { return 0.0 };
    let RawWindowHandle::AppKit(view) = handle.as_raw() else { return 0.0 };
    // The AppKit window handle borrows a live NSView on the UI thread.
    let inset = unsafe { mdmail_macos_title_inset(view.ns_view.as_ptr()) as f32 };
    // winit tracks the full-screen transition through the window delegate.
    // AppKit may still report the full-screen style or have no button frames
    // after an exit request. Retain the last measured windowed inset meanwhile.
    if inset > 0.0 { windowed.set(inset); }
    windowed.get()
}

#[no_mangle]
extern "C" fn mdmail_macos_notification_log(message: *const c_char) {
    // The bridge passes a non-null UTF-8 NSString held until this call returns.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let line = format!("{} notifications: {message}", chrono::Local::now().to_rfc3339());
    eprintln!("{line}");
    let dir = crate::config_dir();
    if std::fs::create_dir_all(&dir).is_ok() {
        if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("notifications.log")) {
            let _ = log.write_all(format!("{line}\n").as_bytes());
        }
    }
}

/// Called on the main thread before winit creates its event loop.
pub(crate) fn initialize() {
    unsafe {
        mdmail_macos_initialize(!crate::automation::enabled());
    }
}

#[no_mangle]
extern "C" fn mdmail_reopen_window() -> bool {
    crate::ui::receive_instance_request(crate::instance::Request::ShowWindow)
}

#[no_mangle]
extern "C" fn mdmail_receive_link(value: *const c_char) -> bool {
    // The bridge passes UTF-8 owned by an NSString for the duration of the call.
    if value.is_null() {
        return false;
    }
    let Ok(value) = (unsafe { CStr::from_ptr(value) }).to_str() else {
        return false;
    };
    crate::ui::receive_desktop_link(value)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct ReminderTarget {
    pub event: String,
    pub start_ms: Option<i64>,
}

#[no_mangle]
extern "C" fn mdmail_receive_notification(
    action: *const c_char,
    context: *const c_char,
    profile: *const c_char,
    reminder: *const c_char,
) {
    if action.is_null() || context.is_null() || profile.is_null() {
        return;
    }
    let (action, context, profile) = unsafe {
        (
            CStr::from_ptr(action),
            CStr::from_ptr(context),
            CStr::from_ptr(profile),
        )
    };
    if profile.to_bytes() != crate::profile::current().as_bytes() {
        return;
    }
    let (Ok(action), Ok(context)) = (action.to_str(), context.to_str()) else {
        return;
    };
    let reminder = if reminder.is_null() {
        None
    } else {
        serde_json::from_slice(unsafe { CStr::from_ptr(reminder) }.to_bytes()).ok()
    };
    crate::ui::receive_desktop_notification(
        crate::notify::Activation {
            action: action.into(),
            context: context.into(),
        },
        reminder,
    );
}

pub(crate) fn notify(n: crate::notify::Note) {
    send_notification(n, None);
}

pub(crate) fn notify_reminder(n: crate::notify::Note, due: &crate::reminders::Due) {
    // A notification can outlive its in-memory reminder. Store only enough to
    // select the event on a later launch, without adding the title or calendar.
    let target = ReminderTarget {
        event: due.event.clone(),
        start_ms: due.start_ms,
    };
    send_notification(n, Some(target));
}

fn send_notification(n: crate::notify::Note, reminder: Option<ReminderTarget>) {
    let json = serde_json::json!({
        "id": n.id, "group": n.group, "title": n.title, "body": n.body,
        "context": n.context, "sound": n.sound, "actions": n.actions, "profile": crate::profile::current(),
        "reminder": reminder.and_then(|target| serde_json::to_string(&target).ok()).unwrap_or_default(),
    });
    if let Ok(json) = CString::new(json.to_string()) {
        unsafe {
            mdmail_macos_notify(json.as_ptr());
        }
    }
}

/// Called by the application's main thread along with the tray badge.
pub(crate) fn set_badge(unread: i64) {
    unsafe {
        mdmail_macos_badge(unread);
    }
}

pub(crate) fn is_bundled() -> bool {
    unsafe { mdmail_macos_is_bundled() }
}

pub(crate) fn default_handler(calendar: bool) -> bool {
    unsafe { mdmail_macos_default_handler(calendar) }
}

pub(crate) fn set_default(calendar: bool) -> Result<String, String> {
    if !is_bundled() {
        return Err("Open mdmail.app to set it as a default handler.".into());
    }
    ensure_stable_bundle()?;
    let result = unsafe { mdmail_macos_set_default(calendar) };
    if result != 0 {
        return Err(format!(
            "Launch Services could not set the default handler (macOS error {result})."
        ));
    }
    Ok(if calendar {
        "mdmail now opens calendar links and iCalendar files."
    } else {
        "mdmail now opens mailto: links."
    }
    .into())
}

fn ensure_stable_bundle() -> Result<(), String> {
    use mdshared_app::bundle::{running_blocker, Blocker};
    match running_blocker() {
        Some(reason @ (Blocker::ReadOnlyVolume | Blocker::Translocated)) => Err(reason.to_string()),
        _ => Ok(()),
    }
}

pub(crate) fn agent_path() -> PathBuf {
    std::env::home_dir()
        .expect("macOS user home directory")
        .join("Library/LaunchAgents")
        .join(format!("{AGENT_ID}.plist"))
}

fn gui_domain() -> String {
    format!("gui/{}", unsafe { libc::geteuid() })
}

pub(crate) fn autostart_active(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let out = std::process::Command::new("/bin/launchctl")
        .args(["print-disabled", &gui_domain()])
        .output();
    let label = format!("\"{AGENT_ID}\"");
    !out.is_ok_and(|out| {
        out.status.success()
            && String::from_utf8_lossy(&out.stdout).lines().any(|line| {
                line.split_once("=>").is_some_and(|(key, value)| {
                    key.trim() == label && matches!(value.trim(), "true" | "disabled")
                })
            })
    })
}

pub(crate) fn apply_autostart(
    path: &Path,
    exe: Option<&Path>,
    by_user: bool,
) -> Result<(), String> {
    let Some(exe) = exe else {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
    };
    if !is_bundled() {
        return Err("Open mdmail.app to turn on Start at login.".into());
    }
    ensure_stable_bundle()?;
    std::fs::create_dir_all(path.parent().expect("LaunchAgent directory"))
        .map_err(|e| e.to_string())?;
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let exe = CString::new(exe.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let profile = CString::new(crate::profile::current()).expect("sanitized profile");
    if !unsafe { mdmail_macos_write_agent(path.as_ptr(), exe.as_ptr(), profile.as_ptr()) } {
        return Err("Could not write the mdmail LaunchAgent.".into());
    }
    if by_user {
        let service = format!("{}/{AGENT_ID}", gui_domain());
        let out = std::process::Command::new("/bin/launchctl")
            .args(["enable", &service])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
    }
    Ok(())
}

pub(crate) fn proxy_for(url: &str) -> Option<String> {
    let url = CString::new(url).ok()?;
    let answer = unsafe { mdmail_macos_proxy(url.as_ptr()) };
    if answer.is_null() {
        return None;
    }
    // The bridge returns a strdup allocation, which we own after the call.
    let result = unsafe { CStr::from_ptr(answer) }
        .to_str()
        .ok()
        .map(str::to_owned);
    unsafe {
        libc::free(answer.cast());
    }
    result
}
