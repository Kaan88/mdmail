//! Windows pieces of the platform layer: registry reads/writes in HKCU, the app id that
//! groups toasts, and the taskbar's unread overlay.
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND};
use windows::Win32::System::Registry::*;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
/// Task Manager's "Startup apps" switches for the Run values (a value per app; none: on).
const STARTUP_APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// The app id toasts, the taskbar and the Start menu shortcut share. The MSI writes the
/// shortcut with this id and registers it under HKCU\Software\Classes\AppUserModelId.
pub const APP_ID: &str = "mdmail.Mail";

/// Hold the per-session "mdmail is running" mutex for the life of the process. False when
/// another mdmail already holds it (the update installer must not run under it).
pub fn first_instance() -> bool {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    // one per profile: a test or automation run must not count as the user's mdmail
    let shared = wide(r"Local\mdmail.Instance");
    let name = match crate::profile::current() {
        p if crate::profile::is_default(p) => shared.clone(),
        p => wide(&format!(r"Local\mdmail.Instance.{p}")),
    };
    // Any profile also holds the shared name, so the installer never replaces a running mdmail.
    // And when the shared name was already held (the user's mdmail, or another profile's, is
    // running), a non-default profile is not "first" either: the update in the shared data_dir()
    // must never be installed from under a running mdmail by a test, automation or dev run.
    let mut other_running = false;
    if !crate::profile::is_default(crate::profile::current()) {
        if unsafe { CreateMutexW(None, false, PCWSTR(shared.as_ptr())) }.is_ok() {
            other_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        }
    }
    // the per-profile "a mdmail of this profile runs" mutex (see `other_of_profile_running`)
    PROFILE_FIRST.store(hold_profile_mutex(), std::sync::atomic::Ordering::SeqCst);
    // the handles are leaked on purpose: Windows releases them when the process ends
    let mine = match unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) } {
        Ok(_) => { let e = unsafe { GetLastError() }; e != ERROR_ALREADY_EXISTS }
        Err(_) => true,
    };
    mine && !other_running
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---- who else uses this profile's folders (the WebView's profile folder above all) ----
//
// Every process holds a named mutex per profile from its start (`Local\mdmail.Profile.<name>`,
// default profile `...default`). The WebView folder, the temp folder and the config folder
// are the profile's, so another process holding the same name may have them open. A
// process cannot tell itself from another by opening the name (its own handle counts), so the
// check lets go of its own handle for a moment, opens the name, and takes it again.

/// The raw handle this process holds on its profile's mutex (0: none).
static PROFILE_MUTEX: std::sync::Mutex<isize> = std::sync::Mutex::new(0);
/// Whether this process created the profile's mutex (no other process of the profile at start).
static PROFILE_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn profile_mutex_name(profile: &str) -> Vec<u16> { wide(&format!(r"Local\mdmail.Profile.{profile}")) }

/// Take this process's hold on the profile mutex; true when nobody held it before.
fn hold_profile_mutex() -> bool {
    let (mut held, first) = hold(&profile_mutex_name(crate::profile::current()));
    let mut slot = PROFILE_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::swap(&mut *slot, &mut held);
    first
}

/// Create (or open) the named mutex: its raw handle and whether this call created it.
fn hold(name: &[u16]) -> (isize, bool) {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    match unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) } {
        Ok(h) => { let first = unsafe { GetLastError() } != ERROR_ALREADY_EXISTS; (h.0 as isize, first) }
        Err(_) => (0, true),
    }
}

/// Whether any other process has the named mutex, given this process's own handle in `own`
/// (released while looking and taken again after).
fn held_by_another(name: &[u16], own: &mut isize) -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Threading::OpenMutexW;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    if *own != 0 { unsafe { let _ = CloseHandle(HANDLE(*own as *mut _)); } *own = 0; }
    let other = match unsafe { OpenMutexW(windows::Win32::System::Threading::SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE), false, PCWSTR(name.as_ptr())) } {
        Ok(h) => { unsafe { let _ = CloseHandle(h); } true }
        Err(_) => false,
    };
    *own = hold(name).0;
    other
}

/// Whether this process was the first of its profile to start (decided once, atomically).
pub fn first_of_profile() -> bool { PROFILE_FIRST.load(std::sync::atomic::Ordering::SeqCst) }

/// Live: whether another mdmail process of this profile is running now.
pub fn other_of_profile_running() -> bool {
    let mut slot = PROFILE_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    held_by_another(&profile_mutex_name(crate::profile::current()), &mut slot)
}


/// Lets the process `pid` (the running mdmail a mailto: link is handed to) bring its window to
/// the front: Windows gives the foreground only to the process the user just started, and this
/// one hands that right on.
pub fn allow_foreground(pid: u32) {
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    if pid != 0 { unsafe { let _ = AllowSetForegroundWindow(pid); } }
}

/// WebView2 policy keys that hold settings: (root, how many values and subkeys) for HKCU and HKLM
/// `Software\Policies\Microsoft\Edge\WebView2` (a policy can add browser switches, such as a
/// debugging port, to every WebView2 of the user). Nothing of their values is read.
pub fn webview2_policy_overrides() -> Vec<(&'static str, u32)> {
    let path = wide("Software\\Policies\\Microsoft\\Edge\\WebView2");
    let mut out = Vec::new();
    for (name, root) in [("HKCU", HKEY_CURRENT_USER), ("HKLM", HKEY_LOCAL_MACHINE)] {
        let mut key = HKEY::default();
        if unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) }.is_err() { continue; }
        let (mut subkeys, mut values) = (0u32, 0u32);
        let ok = unsafe { RegQueryInfoKeyW(key, None, None, None, Some(&mut subkeys), None, None, Some(&mut values), None, None, None, None) }.is_ok();
        unsafe { let _ = RegCloseKey(key); }
        if ok && subkeys + values > 0 { out.push((name, subkeys + values)); }
    }
    out
}

/// A background (automation) window can't be activated: WS_EX_NOACTIVATE, so a click in it, the
/// HTML view taking the keyboard (WebView2 moves focus into its own child window) or anything
/// else that would activate the top-level window leaves the foreground where it is.
pub fn no_activate(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE};
    let h = HWND(hwnd as *mut _);
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
    }
}

/// Flashes the window's taskbar button until it is activated, when it is not the foreground
/// window (Windows kept the foreground from it).
pub fn flash_unless_foreground(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{FlashWindowEx, GetForegroundWindow, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY};
    let h = HWND(hwnd as *mut _);
    if unsafe { GetForegroundWindow() } == h { return; }
    let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: h, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 0, dwTimeout: 0 };
    unsafe { let _ = FlashWindowEx(&info); }
}

fn read_dword(key: &str, value: &str) -> Option<u32> {
    let (k, v) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_DWORD, None,
            Some(&mut data as *mut u32 as *mut _), Some(&mut size))
    };
    r.is_ok().then_some(data)
}

pub(crate) fn read_string(key: &str, value: Option<&str>) -> Option<String> {
    let k = wide(key);
    let v = value.map(wide);
    let vp = v.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null());
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), vp, RRF_RT_REG_SZ, None, None, Some(&mut size)).is_err() { return None; }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut size = (buf.len() * 2) as u32;
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), vp, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).ok().ok()?;
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

/// HKCU\...\Themes\Personalize AppsUseLightTheme (missing on old Windows: None).
pub fn apps_use_light_theme() -> Option<bool> {
    read_dword(PERSONALIZE, "AppsUseLightTheme").map(|v| v != 0)
}

/// The Run value mdmail starts at sign-in with.
pub fn run_value(name: &str) -> Option<String> {
    read_string(RUN_KEY, Some(name))
}

/// Whether the user turned the Run value `name` off in Task Manager's Startup apps (Windows then
/// does not start it, though the value is there).
pub fn startup_disabled(name: &str) -> bool {
    read_binary(STARTUP_APPROVED, name).is_some_and(|b| approved_off(&b))
}

/// A StartupApproved value says off: its first byte is odd (02 / 06 on, 03 / 07 off).
pub fn approved_off(b: &[u8]) -> bool { b.first().is_some_and(|x| x & 1 == 1) }

fn read_binary(key: &str, value: &str) -> Option<Vec<u8>> {
    let (k, v) = (wide(key), wide(value));
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_BINARY, None, None, Some(&mut size)).is_err() { return None; }
        let mut buf = vec![0u8; size as usize];
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).ok().ok()?;
        buf.truncate(size as usize);
        Some(buf)
    }
}

/// Write (Some) or remove (None) the Run value. `by_user`: the user just turned the toggle on,
/// so a Startup apps "off" they had set goes too (the toggle is the newer word); a settings
/// import or anything else leaves that choice alone.
pub fn set_run_value(name: &str, command: Option<&str>, by_user: bool) -> Result<(), String> {
    set_run_in(RUN_KEY, STARTUP_APPROVED, name, command, by_user)
}

/// [`set_run_value`] on given keys (tests use throwaway ones).
fn set_run_in(run: &str, approved: &str, name: &str, command: Option<&str>, by_user: bool) -> Result<(), String> {
    set_string_in(run, name, command)?;
    if command.is_some() && by_user { delete_value(approved, name)?; }
    Ok(())
}

fn delete_value(key: &str, name: &str) -> Result<(), String> {
    let (k, n) = (wide(key), wide(name));
    let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr())) };
    if r.is_ok() || r == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(r.to_hresult().message().to_string()) }
}

/// Write (Some) or remove (None) the string value `name` of HKCU\`key`.
pub(crate) fn set_string_in(key: &str, name: &str, command: Option<&str>) -> Result<(), String> {
    let (k, n) = (wide(key), wide(name));
    unsafe {
        match command {
            Some(cmd) => {
                let data: Vec<u8> = wide(cmd).iter().flat_map(|c| c.to_le_bytes()).collect();
                RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), REG_SZ.0, Some(data.as_ptr() as *const _), data.len() as u32)
                    .ok().map_err(|e| e.to_string())
            }
            None => {
                let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()));
                if r.is_ok() || r == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(r.to_hresult().message().to_string()) }
            }
        }
    }
}

pub(crate) fn delete_registry_tree(key: &str) -> Result<(), String> {
    let key = wide(key);
    let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
    if result.is_ok() || result == ERROR_FILE_NOT_FOUND { Ok(()) }
    else { Err(result.to_hresult().message().to_string()) }
}

/// Remove an empty HKCU key, including only the key itself. Preserve any values or subkeys.
pub(crate) fn delete_empty_registry_key(key: &str) -> Result<(), String> {
    let key = wide(key);
    let (mut opened, mut subkeys, mut values) = (HKEY::default(), 0u32, 0u32);
    unsafe {
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), None, KEY_READ, &mut opened);
        if status == ERROR_FILE_NOT_FOUND { return Ok(()); }
        status.ok().map_err(|e| e.to_string())?;
        let info = RegQueryInfoKeyW(opened, None, None, None, Some(&mut subkeys), None, None, Some(&mut values), None, None, None, None);
        let _ = RegCloseKey(opened);
        info.ok().map_err(|e| e.to_string())?;
        if subkeys != 0 || values != 0 { return Ok(()); }
        let status = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
        if status == ERROR_FILE_NOT_FOUND { Ok(()) } else { status.ok().map_err(|e| e.to_string()) }
    }
}

/// Whether the installer registered APP_ID (read-only). Toasts under an unregistered id are
/// dropped by Windows, so without it they go out under PowerShell's id like before.
pub fn app_id_registered() -> bool {
    read_string(&format!(r"Software\Classes\AppUserModelId\{APP_ID}"), Some("DisplayName")).is_some()
}

/// Give this process the installed app id, so the taskbar button, its overlay and the
/// toasts belong together. Process-wide and not stored anywhere.
pub fn set_process_app_id() {
    if app_id_registered() {
        unsafe { let _ = windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID)); }
    }
}

/// Work areas (screen minus the taskbar) of the connected monitors as (x, y, width, height)
/// in physical virtual-desktop pixels, in the system's order.
pub fn monitor_work_areas() -> Vec<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<(i32, i32, i32, i32)>) };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
            let r = info.rcWork;
            out.push((r.left, r.top, r.right - r.left, r.bottom - r.top));
        }
        true.into()
    }
    let mut out: Vec<(i32, i32, i32, i32)> = Vec::new();
    unsafe { let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut out as *mut _ as isize)); }
    out
}

/// The unread overlay on the taskbar button (None clears it). `rgba` is a square icon.
pub fn set_overlay(hwnd: isize, rgba: Option<(&[u8], u32)>, label: &str) {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{CreateIcon, DestroyIcon, HICON};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(tb) = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER) else { return };
        if tb.HrInit().is_err() { return; }
        let hwnd = HWND(hwnd as *mut _);
        match rgba {
            Some((px, size)) => {
                // BGRA plus an AND mask from the inverted alpha, like winit and tray-icon do
                let mut bgra = px.to_vec();
                let mut mask = Vec::with_capacity(px.len() / 4);
                for p in bgra.chunks_exact_mut(4) {
                    p.swap(0, 2);
                    mask.push(p[3].wrapping_sub(u8::MAX));
                }
                let Ok(icon): Result<HICON, _> = CreateIcon(None, size as i32, size as i32, 1, 32, mask.as_ptr(), bgra.as_ptr()) else { return };
                let _ = tb.SetOverlayIcon(hwnd, icon, &HSTRING::from(label));
                let _ = DestroyIcon(icon);
            }
            None => { let _ = tb.SetOverlayIcon(hwnd, HICON::default(), PCWSTR::null()); }
        }
    }
}

// ---- the quit signal (the installer asks a running mdmail to quit, tray or not) ----

/// Name of the auto-reset event a mdmail process listens on for "quit gracefully".
/// The installer (packaging/inno/mdmail.iss Stopmdmail) opens `Local\mdmail.Quit.<pid>` and sets it.
pub fn quit_event_name(pid: u32) -> String { format!(r"Local\mdmail.Quit.{pid}") }

/// Create this process's quit event and wait for it on a background thread. Each signal calls
/// `on_signal` on that thread (it must hand the work to the UI thread itself). A failure to create
/// the event only means the installer falls back to closing the window.
pub fn start_quit_listener(on_signal: fn()) {
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    let name = wide(&quit_event_name(std::process::id()));
    // auto-reset, not signalled; the handle lives as long as the process
    let Ok(h) = (unsafe { CreateEventW(None, false, false, PCWSTR(name.as_ptr())) }) else { return };
    let raw = h.0 as isize;
    let _ = std::thread::Builder::new().name("quit-signal".into()).spawn(move || loop {
        let h = HANDLE(raw as *mut _);
        if unsafe { WaitForSingleObject(h, INFINITE) } != WAIT_OBJECT_0 { return; }
        on_signal();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_event_name_is_session_local_and_per_pid() {
        assert_eq!(quit_event_name(4242), r"Local\mdmail.Quit.4242");
        assert_ne!(quit_event_name(1), quit_event_name(2));
    }

    #[test]
    fn quit_event_can_be_signalled_from_outside() {
        use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
        use std::sync::atomic::{AtomicBool, Ordering};
        static HIT: AtomicBool = AtomicBool::new(false);
        start_quit_listener(|| HIT.store(true, Ordering::SeqCst));
        let name = wide(&quit_event_name(std::process::id()));
        let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) }.expect("event exists");
        unsafe { SetEvent(h).unwrap(); let _ = windows::Win32::Foundation::CloseHandle(h); }
        for _ in 0..100 { if HIT.load(Ordering::SeqCst) { break; } std::thread::sleep(std::time::Duration::from_millis(50)); }
        assert!(HIT.load(Ordering::SeqCst), "the listener ran");
    }

    #[test]
    fn another_holder_is_told_from_my_own_hold() {
        let name = wide(&format!(r"Local\mdmail.Test.{}", std::process::id()));
        // nobody holds it: my own hold does not count as another process
        let (mut own, first) = hold(&name);
        assert!(first && own != 0);
        assert!(!held_by_another(&name, &mut own));
        assert!(own != 0, "my hold is taken again after the look");
        // a second holder (a handle apart from mine, standing for another process) does count
        let (other, first) = hold(&name);
        assert!(!first);
        assert!(held_by_another(&name, &mut own));
        // once it is gone, only mine is left
        unsafe { let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(other as *mut _)); }
        assert!(!held_by_another(&name, &mut own));
        unsafe { let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(own as *mut _)); }
    }

    #[test]
    fn monitor_work_areas_are_real_rectangles() {
        // a session without a display may list none; any listed monitor has a size
        assert!(super::monitor_work_areas().iter().all(|&(_, _, w, h)| w > 0 && h > 0));
    }

    #[test]
    fn a_string_value_round_trips_in_a_throwaway_key() {
        // never the real Run key: a key of this test's own, removed after
        let key = format!(r"Software\mdmail-test-{}", std::process::id());
        super::set_string_in(&key, "mdmail", Some(r#""C:\x\mdmail.exe" --autostart"#)).unwrap();
        assert_eq!(super::read_string(&key, Some("mdmail")).as_deref(), Some(r#""C:\x\mdmail.exe" --autostart"#));
        super::set_string_in(&key, "mdmail", None).unwrap();
        assert!(super::read_string(&key, Some("mdmail")).is_none());
        // removing what is not there is fine
        super::set_string_in(&key, "mdmail", None).unwrap();
        let k = super::wide(&key);
        unsafe { let _ = super::RegDeleteKeyW(super::HKEY_CURRENT_USER, PCWSTR(k.as_ptr())); }
    }

    #[test]
    fn only_the_users_own_flip_undoes_a_startup_apps_off() {
        // throwaway keys of this test, never the real Run / StartupApproved
        let run = format!(r"Software\mdmail-test-run-{}", std::process::id());
        let approved = format!(r"Software\mdmail-test-approved-{}", std::process::id());
        let off = [3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let put_off = || unsafe {
            let (k, n) = (super::wide(&approved), super::wide("mdmail"));
            let _ = super::RegSetKeyValueW(super::HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), super::REG_BINARY.0, Some(off.as_ptr() as *const _), off.len() as u32);
        };
        put_off();
        // an import (or anything but the toggle) writes the Run value and leaves the user's "off"
        super::set_run_in(&run, &approved, "mdmail", Some("x --autostart"), false).unwrap();
        assert!(super::read_binary(&approved, "mdmail").is_some_and(|b| super::approved_off(&b)));
        // the user's own flip on: the "off" goes
        super::set_run_in(&run, &approved, "mdmail", Some("x --autostart"), true).unwrap();
        assert!(super::read_binary(&approved, "mdmail").is_none());
        super::set_run_in(&run, &approved, "mdmail", None, true).unwrap();
        for key in [&run, &approved] {
            let k = super::wide(key);
            unsafe { let _ = super::RegDeleteKeyW(super::HKEY_CURRENT_USER, PCWSTR(k.as_ptr())); }
        }
    }

    #[test]
    fn task_managers_switch_reads_odd_as_off() {
        assert!(!super::approved_off(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!super::approved_off(&[6, 0]));
        assert!(super::approved_off(&[3, 0, 0, 0, 0x10, 0x20]));
        assert!(super::approved_off(&[7]));
        assert!(!super::approved_off(&[]));
        assert!(!super::startup_disabled("mdmail-test-value-that-does-not-exist"));
    }

    #[test]
    fn reads_without_writing() {
        // present on every Windows 10/11 desktop; reading never changes anything
        let _ = super::apps_use_light_theme();
        assert!(super::run_value("mdmail-test-value-that-does-not-exist").is_none());
    }
}

/// The proxy WinHTTP finds for `url` (`http://host:port`), as WebView2 would: the user's proxy
/// settings, their proxy script or automatic detection first (WPAD), then the fixed proxy and
/// its bypass list. None: a direct connection. Blocking.
pub fn proxy_for(url: &str) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows::Win32::Networking::WinHttp::*;
    let https = url.trim().to_ascii_lowercase().starts_with("https:");
    let host = reqwest::Url::parse(url).ok()?.host_str()?.trim_matches(['[', ']']).to_string();
    // a string WinHTTP gave the caller: read, then freed with GlobalFree
    fn take(p: PWSTR) -> Option<String> {
        if p.is_null() { return None; }
        // SAFETY: a NUL-terminated string WinHTTP allocated for the caller, freed once here.
        let s = unsafe { p.to_string() }.ok();
        unsafe { let _ = GlobalFree(Some(HGLOBAL(p.0 as _))); }
        s.filter(|s| !s.trim().is_empty())
    }
    let mut ie = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: fills the struct; its strings are taken (and freed) right after.
    let have = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut ie) }.is_ok();
    let (auto, script, manual, bypass) = if have { (ie.fAutoDetect.as_bool(), take(ie.lpszAutoConfigUrl), take(ie.lpszProxy), take(ie.lpszProxyBypass)) } else { (false, None, None, None) };
    if auto || script.is_some() {
        let agent = wide("mdmail");
        // SAFETY: a WinHTTP session for the proxy lookup only, closed below.
        let session = unsafe { WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0) };
        if !session.is_null() {
            let script_w = script.as_deref().map(wide);
            let mut opts = WINHTTP_AUTOPROXY_OPTIONS {
                dwFlags: (if auto { WINHTTP_AUTOPROXY_AUTO_DETECT } else { 0 }) | (if script_w.is_some() { WINHTTP_AUTOPROXY_CONFIG_URL } else { 0 }),
                dwAutoDetectFlags: if auto { WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A } else { 0 },
                lpszAutoConfigUrl: script_w.as_ref().map(|w| PCWSTR(w.as_ptr())).unwrap_or(PCWSTR::null()),
                fAutoLogonIfChallenged: true.into(),
                ..Default::default()
            };
            let mut info = WINHTTP_PROXY_INFO::default();
            let url_w = wide(url);
            // SAFETY: the session, the URL and the options live across the call; the answer's strings are taken below.
            let ok = unsafe { WinHttpGetProxyForUrl(session, PCWSTR(url_w.as_ptr()), &mut opts, &mut info) }.is_ok();
            // SAFETY: the session opened above.
            unsafe { let _ = WinHttpCloseHandle(session); }
            if ok {
                let (list, byp) = (take(info.lpszProxy), take(info.lpszProxyBypass));
                if info.dwAccessType != WINHTTP_ACCESS_TYPE_NAMED_PROXY || byp.as_deref().is_some_and(|b| super::bypassed(&host, b)) { return None; }
                return list.and_then(|l| super::pick_proxy(&l, https));
            }
        }
    }
    let manual = manual?;
    if bypass.as_deref().is_some_and(|b| super::bypassed(&host, b)) { return None; }
    super::pick_proxy(&manual, https)
}

// ---------------- the window's dark/light mode, kept at mdmail's own ----------------
//
// Mica and Acrylic take the window's DWM dark flag (DWMWA_USE_IMMERSIVE_DARK_MODE). winit sets
// that flag from Windows' app mode on every WM_SETTINGCHANGE (unlock, accent, taskbar, ...), and
// does not remember a theme the app asked for. A subclass runs winit's handler first, then puts
// mdmail's mode back, so a light theme in Windows dark mode keeps light Mica.

use std::sync::atomic::{AtomicU8, Ordering};

/// 0: follow Windows (nothing is put back), 1: light, 2: dark.
static WINDOW_MODE: AtomicU8 = AtomicU8::new(0);
const MODE_SUBCLASS_ID: usize = 0x6d64_6d6d; // "mdmm"

/// What the window's mode is held at; `None` follows Windows. Installs the subclass on first
/// use (UI thread) and applies the mode now.
pub fn hold_window_mode(hwnd: isize, dark: Option<bool>) {
    use windows::Win32::UI::Shell::SetWindowSubclass;
    WINDOW_MODE.store(match dark { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::SeqCst);
    // SAFETY: the window belongs to this thread; setting the same subclass id again only
    // replaces the entry.
    unsafe { let _ = SetWindowSubclass(HWND(hwnd as *mut _), Some(mode_subclass), MODE_SUBCLASS_ID, 0); }
    reassert_window_mode(hwnd);
}

/// Writes the held mode to the window again (a no-op when Windows is followed).
pub fn reassert_window_mode(hwnd: isize) {
    match WINDOW_MODE.load(Ordering::SeqCst) {
        1 => mdshared_ui::platform::style_window(hwnd, false),
        2 => mdshared_ui::platform::style_window(hwnd, true),
        _ => {}
    }
}

unsafe extern "system" fn mode_subclass(
    hwnd: HWND, msg: u32, wparam: windows::Win32::Foundation::WPARAM, lparam: windows::Win32::Foundation::LPARAM, _id: usize, _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{WM_NCDESTROY, WM_SETTINGCHANGE};
    // SAFETY: the arguments are the ones this procedure was called with.
    let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    if msg == WM_SETTINGCHANGE { reassert_window_mode(hwnd.0 as isize); }
    if msg == WM_NCDESTROY {
        // SAFETY: removes this subclass from the window being destroyed.
        unsafe { let _ = RemoveWindowSubclass(hwnd, Some(mode_subclass), MODE_SUBCLASS_ID); }
    }
    result
}

#[cfg(test)]
mod mode_tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWINDOWATTRIBUTE};
    use windows::Win32::UI::WindowsAndMessaging::*;

    fn dark_flag(h: HWND) -> bool {
        let mut v: u32 = 9;
        // SAFETY: v is a live 4-byte buffer.
        unsafe { DwmGetWindowAttribute(h, DWMWINDOWATTRIBUTE(20), &mut v as *mut u32 as *mut _, 4).unwrap() };
        v == 1
    }

    #[test]
    fn a_setting_change_does_not_reset_the_held_mode() {
        // SAFETY: a plain top-level STATIC window, never shown, destroyed at the end.
        let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("mode test"), WS_OVERLAPPEDWINDOW, 0, 0, 100, 100, None, None, None, None).unwrap() };
        hold_window_mode(h.0 as isize, Some(false));
        assert!(!dark_flag(h));
        for held_dark in [false, true] {
            hold_window_mode(h.0 as isize, Some(held_dark));
            // what winit does on a setting change: Windows' mode over the window's
            mdshared_ui::platform::style_window(h.0 as isize, !held_dark);
            assert_eq!(dark_flag(h), !held_dark);
            // SAFETY: a message to our own window.
            unsafe { SendMessageW(h, WM_SETTINGCHANGE, None, None) };
            assert_eq!(dark_flag(h), held_dark, "held {held_dark}");
        }
        // following Windows puts nothing back
        hold_window_mode(h.0 as isize, None);
        mdshared_ui::platform::style_window(h.0 as isize, true);
        // SAFETY: as above.
        unsafe { SendMessageW(h, WM_SETTINGCHANGE, None, None) };
        assert!(dark_flag(h));
        // SAFETY: destroys our own window (the subclass removes itself).
        unsafe { let _ = DestroyWindow(h); }
        WINDOW_MODE.store(0, Ordering::SeqCst);
    }
}
