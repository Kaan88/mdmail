//! Select XWayland for embedded WebKit and preserve the native text reader fallback.
use mdshared_ui::host::{self, App, Config};

fn wants_x11() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
        && std::env::var_os("WINIT_UNIX_BACKEND").is_none_or(|value| value == "x11")
        && std::env::var_os("GDK_BACKEND").is_none_or(|value| {
            let first = value.as_encoded_bytes().split(|&b| b == b',').next();
            matches!(first, Some(b"x11" | b"*"))
        })
}

pub(super) fn run<A: App>(config: Config, app: A) -> Result<(), String> {
    if wants_x11() {
        // Probe with GTK before winit creates its once-per-process event loop.
        // If DISPLAY cannot connect, the normal host can still start on Wayland.
        gtk::gdk::set_allowed_backends("x11");
        if gtk::init().is_ok() {
            keep_gtk_errors_from_winit();
            return host::run_gtk(config, app).map_err(|e| e.to_string());
        }
    }
    host::run(config.native_children(false), app).map_err(|e| e.to_string())
}

/// GTK's own X connection reports its errors through winit's process-wide Xlib error handler,
/// which winit installs over GDK's when it makes its event loop. winit keeps the last such error
/// and hands it to its next check of its own requests, which panics on some (taking the focus
/// out of the window: "Failed to unfocus input context"). An error WebKitGTK or GDK expected and
/// trapped on GTK's connection (a `glXDestroyWindow` of a window already gone, seen on XWayland)
/// then ended the app at the next click into the mail page (L1). Errors on GTK's connection are
/// GTK's: winit is told they are handled. winit's own connection is left as it was. The first
/// one is still written to stderr, so a real GTK or WebKitGTK X bug is not hidden.
fn keep_gtk_errors_from_winit() {
    use gtk::glib::translate::ToGlibPtr;
    use gtk::prelude::ObjectExt;
    extern "C" {
        fn gdk_x11_display_get_xdisplay(display: *mut gtk::gdk::ffi::GdkDisplay) -> *mut std::ffi::c_void;
    }
    let Some(display) = gtk::gdk::Display::default() else { return };
    if display.type_().name() != "GdkX11Display" { return; }
    // SAFETY: an X11 `GdkDisplay` (checked above) that stays open for the process's life.
    let gtk_x = unsafe { gdk_x11_display_get_xdisplay(display.to_glib_none().0) } as usize;
    if gtk_x == 0 { return; }
    winit::platform::x11::register_xlib_error_hook(Box::new(move |xdisplay, event| {
        if xdisplay as usize != gtk_x { return false; }
        if !event.is_null() && !GTK_ERROR_TOLD.swap(true, std::sync::atomic::Ordering::Relaxed) {
            // SAFETY: winit hands its Xlib error callback's `XErrorEvent`, valid for this call.
            let e = unsafe { &*(event as *const XErrorEvent) };
            eprintln!("mdmail: X error on GTK's connection (left to GTK, later ones not shown): error {} request {}.{}",
                e.error_code, e.request_code, e.minor_code);
        }
        true
    }));
}

/// Whether an X error on GTK's connection was written to stderr yet.
static GTK_ERROR_TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Xlib's `XErrorEvent`, as `<X11/Xlib.h>` lays it out.
#[repr(C)]
struct XErrorEvent {
    kind: std::ffi::c_int,
    display: *mut std::ffi::c_void,
    resource_id: std::ffi::c_ulong,
    serial: std::ffi::c_ulong,
    error_code: std::ffi::c_uchar,
    request_code: std::ffi::c_uchar,
    minor_code: std::ffi::c_uchar,
}
