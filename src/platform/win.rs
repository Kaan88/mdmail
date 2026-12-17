//! Windows pieces of the platform layer: registry reads/writes in HKCU, the app id that
//! groups toasts, and the taskbar's unread overlay.
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{WM_APP, WM_CLOSE, WM_NCDESTROY};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
/// Task Manager's "Startup apps" switches for the Run values (a value per app; none: on).
const STARTUP_APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// The app id toasts, the taskbar and the Start menu shortcut share. The installer writes the
/// shortcut with this id and registers it under HKCU\Software\Classes\AppUserModelId, with the
/// small notification-icon.png next to the exe as its icon, never the exe itself (Windows'
/// notification host keeps a copy of the whole icon file for every notification; see
/// packaging/inno/mdmail.iss and src/packaging_tests.rs).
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

// ---- Windows worker messages and the installer's quit signal ----

/// Keep external close requests away from winit's proxy target. Call on the event-loop thread.
pub fn protect_winit_helper() {
    protect_helper(winit_helper(), crate::restore::log);
}

fn protect_helper(helper: Option<HWND>, log: impl FnOnce(&str)) {
    let Some(helper) = helper else {
        log("Windows quit: winit's event target window was not found");
        return;
    };
    // Winit needs WS_VISIBLE to get WM_PAINT while Windows is in a native modal loop.
    if !unsafe { SetWindowSubclass(helper, Some(helper_subclass), 0, 0) }.as_bool() {
        log("Windows quit: could not subclass winit's event target window");
    }
}

fn winit_helper() -> Option<HWND> {
    use windows::core::BOOL;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetClassNameW};

    unsafe extern "system" fn find(hwnd: HWND, result: LPARAM) -> BOOL {
        let mut class = [0; 64];
        let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
        if class[..len].iter().copied().eq("Winit Thread Event Target".encode_utf16()) {
            // EnumThreadWindows calls back synchronously with the pointer to `helper` below.
            unsafe { *(result.0 as *mut HWND) = hwnd; }
            return false.into();
        }
        true.into()
    }

    let mut helper = HWND::default();
    unsafe { let _ = EnumThreadWindows(GetCurrentThreadId(), Some(find), LPARAM(&mut helper as *mut HWND as isize)); }
    (!helper.is_invalid()).then_some(helper)
}

unsafe extern "system" fn helper_subclass(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, id: usize, _: usize,
) -> LRESULT {
    match msg {
        WM_CLOSE => return LRESULT(0),
        WM_NCDESTROY => { unsafe { let _ = RemoveWindowSubclass(hwnd, Some(helper_subclass), id); } }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

const WM_OUTBOX_WAKE: u32 = WM_APP + 1;

struct MainDispatch {
    hwnd: std::sync::Arc<std::sync::Mutex<Option<isize>>>,
    // Winit can buffer WindowEvents. Record the origin of every translated or ordinary close.
    closes: std::collections::VecDeque<bool>,
}

thread_local! {
    static MAIN_DISPATCH: std::cell::RefCell<Option<MainDispatch>> = const { std::cell::RefCell::new(None) };
}

/// Install the main-window wake route on its owning UI thread. The returned poster is safe
/// to call from workers. Teardown synchronizes with posts and revokes the window handle.
pub fn main_window_waker(raw: isize) -> Option<impl Fn() -> bool + Send + 'static> {
    use std::sync::{Arc, Mutex};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

    let hwnd = Arc::new(Mutex::new(Some(raw)));
    let installed = MAIN_DISPATCH.with(|slot| {
        if slot.borrow().is_some() || !unsafe { SetWindowSubclass(HWND(raw as *mut _), Some(main_subclass), 0, 0) }.as_bool() {
            return false;
        }
        *slot.borrow_mut() = Some(MainDispatch { hwnd: hwnd.clone(), closes: Default::default() });
        true
    });
    if !installed { return None; }
    Some(move || {
        let live = hwnd.lock().unwrap_or_else(|e| e.into_inner());
        live.is_some_and(|raw| unsafe {
            PostMessageW(Some(HWND(raw as *mut _)), WM_OUTBOX_WAKE, WPARAM(0), LPARAM(0)).is_ok()
        })
    })
}

/// Consume exactly one marker each time winit delivers CloseRequested.
pub fn take_outbox_wake() -> bool {
    MAIN_DISPATCH.with(|slot| {
        slot.borrow_mut().as_mut().and_then(|dispatch| dispatch.closes.pop_front()).unwrap_or(false)
    })
}

unsafe extern "system" fn main_subclass(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, id: usize, _: usize,
) -> LRESULT {
    match msg {
        WM_CLOSE | WM_OUTBOX_WAKE => {
            MAIN_DISPATCH.with(|slot| {
                if let Some(dispatch) = slot.borrow_mut().as_mut() {
                    dispatch.closes.push_back(msg == WM_OUTBOX_WAKE);
                }
            });
            if msg == WM_OUTBOX_WAKE {
                // Winit delivers CloseRequested even for a hidden main window.
                return unsafe { DefSubclassProc(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
        }
        WM_NCDESTROY => {
            if let Some(dispatch) = MAIN_DISPATCH.with(|slot| slot.borrow_mut().take()) {
                *dispatch.hwnd.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            unsafe { let _ = RemoveWindowSubclass(hwnd, Some(main_subclass), id); }
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Name of the auto-reset event a mdmail process listens on for "quit gracefully".
/// The installer (packaging/inno/mdmail.iss Stopmdmail) opens `Local\mdmail.Quit.<pid>` and sets it.
pub fn quit_event_name(pid: u32) -> String { format!(r"Local\mdmail.Quit.{pid}") }

/// Wait for the installer's event and submit the quit through the same outbox as other
/// worker messages. The outbox owns the main-window route and revokes it at teardown.
pub fn start_quit_listener(on_signal: impl Fn() -> bool + Send + 'static) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

    let name = wide(&quit_event_name(std::process::id()));
    let Ok(event) = (unsafe { CreateEventW(None, false, false, PCWSTR(name.as_ptr())) }) else { return };
    // Transfer ownership so the event also closes if spawning fails or the outbox is closed.
    let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
    let _ = std::thread::Builder::new().name("quit-signal".into()).spawn(move || {
        let handle = HANDLE(event.as_raw_handle());
        while unsafe { WaitForSingleObject(handle, INFINITE) } == WAIT_OBJECT_0 {
            if !on_signal() { break; }
        }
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
    fn helper_lookup_and_subclass_failures_are_logged() {
        let mut messages = Vec::new();
        protect_helper(None, |reason| messages.push(reason.to_owned()));
        protect_helper(Some(HWND::default()), |reason| messages.push(reason.to_owned()));
        assert_eq!(messages, [
            "Windows quit: winit's event target window was not found",
            "Windows quit: could not subclass winit's event target window",
        ]);
    }

    #[test]
    fn a_destroyed_main_window_is_retired_from_the_waker() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        };

        // An ordinary hidden Win32 window suffices for the lifetime check.
        let hwnd = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), w!("mdmail wake test"),
                WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        }.unwrap();
        let wake = main_window_waker(hwnd.0 as isize).unwrap();
        let target = MAIN_DISPATCH.with(|slot| slot.borrow().as_ref().unwrap().hwnd.clone());
        assert!(wake());
        unsafe { DestroyWindow(hwnd).unwrap(); }
        assert_eq!(*target.lock().unwrap(), None, "teardown revokes the shared handle");
        assert!(!wake());
    }

    #[test]
    fn helper_ignores_close_and_installer_quit_survives_its_loss() {
        use std::time::{Duration, Instant};
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
        use std::sync::Arc;
        use windows::Win32::UI::WindowsAndMessaging::{
            DestroyWindow, IsWindow, IsWindowVisible, PostMessageW, SendMessageW,
        };
        use winit::application::ApplicationHandler;
        use winit::event::WindowEvent;
        use winit::event_loop::{ActiveEventLoop, EventLoop};
        use winit::platform::pump_events::EventLoopExtPumpEvents;
        use winit::platform::windows::EventLoopBuilderExtWindows;
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use winit::window::{Window, WindowId};

        #[derive(Default)]
        struct TestApp {
            window: Option<Window>,
            proxy_received: usize,
            closes: Vec<bool>,
        }

        impl ApplicationHandler for TestApp {
            fn resumed(&mut self, event_loop: &ActiveEventLoop) {
                self.window = Some(event_loop.create_window(Window::default_attributes().with_visible(false)).unwrap());
            }

            fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
                self.proxy_received += 1;
                let RawWindowHandle::Win32(handle) = self.window.as_ref().unwrap().window_handle().unwrap().as_raw() else {
                    panic!("expected a Win32 window");
                };
                let hwnd = HWND(handle.hwnd.get() as *mut _);
                // Winit buffers all four CloseRequested events while this callback is active.
                for msg in [WM_CLOSE, WM_OUTBOX_WAKE, WM_OUTBOX_WAKE, WM_CLOSE] {
                    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(LPARAM(0))); }
                }
            }

            fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
                if matches!(event, WindowEvent::CloseRequested) {
                    self.closes.push(take_outbox_wake());
                }
            }
        }

        let mut event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
        let mut app = TestApp::default();
        event_loop.pump_app_events(Some(Duration::ZERO), &mut app);
        let RawWindowHandle::Win32(handle) = app.window.as_ref().unwrap().window_handle().unwrap().as_raw() else {
            panic!("expected a Win32 window");
        };
        let main = HWND(handle.hwnd.get() as *mut _);
        let helper = winit_helper().expect("winit's helper exists on the event-loop thread");
        protect_winit_helper();
        assert!(unsafe { IsWindowVisible(helper) }.as_bool(), "winit needs its helper visible for paint during native modal loops");
        let wake = Arc::new(main_window_waker(handle.hwnd.get()).unwrap());
        start_quit_listener(move || wake());

        unsafe {
            PostMessageW(Some(helper), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            PostMessageW(Some(main), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
        let proxy = event_loop.create_proxy();
        proxy.send_event(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !(app.proxy_received == 1 && app.closes.len() == 5) && Instant::now() < deadline {
            event_loop.pump_app_events(Some(Duration::from_millis(20)), &mut app);
        }
        assert!(unsafe { IsWindow(Some(helper)) }.as_bool(), "WM_CLOSE left the helper alive");
        assert_eq!(app.proxy_received, 1, "the protected helper still delivers proxy messages");
        assert_eq!(app.closes, [false, false, true, true, false], "buffered closes keep their source");

        unsafe { DestroyWindow(helper).unwrap(); }
        assert!(!unsafe { IsWindow(Some(helper)) }.as_bool());
        // Winit reports success after enqueueing even when it cannot post the wakeup.
        proxy.send_event(()).unwrap();
        assert!(!unsafe { IsWindowVisible(main) }.as_bool());
        let name = wide(&quit_event_name(std::process::id()));
        let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) }.expect("event exists");
        unsafe { SetEvent(h).unwrap(); CloseHandle(h).unwrap(); }
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.closes.len() == 5 && Instant::now() < deadline {
            event_loop.pump_app_events(Some(Duration::from_millis(20)), &mut app);
        }
        assert_eq!(app.closes.get(5), Some(&true), "the hidden main window received the installer wake");
        assert_eq!(app.proxy_received, 1, "the dead helper did not deliver the queued event");
        assert!(!take_outbox_wake(), "all wake markers were consumed");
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
