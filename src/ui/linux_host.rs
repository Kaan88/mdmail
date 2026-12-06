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

pub(crate) fn prepare() {
    if wants_x11() && std::env::var_os("GDK_BACKEND").is_none() {
        // SAFETY: main calls this before spawning workers or initializing GTK or winit.
        unsafe {
            std::env::set_var("GDK_BACKEND", "x11");
        }
    }
}

pub(super) fn run<A: App>(config: Config, app: A) -> Result<(), String> {
    if wants_x11() {
        // Probe with GTK before winit creates its once-per-process event loop.
        // If DISPLAY cannot connect, the normal host can still start on Wayland.
        gtk::gdk::set_allowed_backends("x11");
        if gtk::init().is_ok() {
            return host::run_gtk(config, app).map_err(|e| e.to_string());
        }
    }
    host::run(config.native_children(false), app).map_err(|e| e.to_string())
}
