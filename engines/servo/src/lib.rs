//! mdmail's Servo engine, behind the C interface in [`abi`]. mdmail loads this library at run
//! time when its user picks Servo as the message engine; see docs/SERVO-READER-PLAN.md.

pub mod abi;
pub mod engine;

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Text from the host, or empty when the pointer is null.
unsafe fn text(ptr: *const u8, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len) }).into_owned()
}

/// A panic must not unwind into the host: it becomes the fallback value.
fn guard<R>(fallback: R, f: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

unsafe extern "C" fn start(host: *const abi::Host) -> bool {
    if host.is_null() {
        return false;
    }
    let host = unsafe { *host };
    guard(false, || engine::start(host))
}
unsafe extern "C" fn stop() {
    guard((), engine::stop)
}
unsafe extern "C" fn spin() {
    guard((), engine::spin)
}
unsafe extern "C" fn view_new(width: u32, height: u32, scale: f32) -> u64 {
    guard(0, || engine::view_new(width, height, scale))
}
unsafe extern "C" fn view_drop(view: u64) {
    guard((), || engine::view_drop(view))
}
unsafe extern "C" fn load(view: u64, html: *const u8, len: usize) -> u64 {
    let html = unsafe { text(html, len) };
    guard(0, || engine::load(view, html))
}
unsafe extern "C" fn set_remote(view: u64, allow: bool) {
    guard((), || engine::set_remote(view, allow))
}
unsafe extern "C" fn script(view: u64, js: *const u8, len: usize, token: u64) {
    let js = unsafe { text(js, len) };
    guard((), || engine::script(view, js, token))
}
unsafe extern "C" fn resize(view: u64, width: u32, height: u32, scale: f32) {
    guard((), || engine::resize(view, width, height, scale))
}
unsafe extern "C" fn frame(view: u64, out: *mut abi::Frame) -> bool {
    if out.is_null() {
        return false;
    }
    let mut f = abi::Frame::EMPTY;
    let ok = guard(false, || engine::frame(view, &mut f));
    unsafe { *out = f };
    ok
}
unsafe extern "C" fn pointer(view: u64, kind: u32, x: f32, y: f32, button: u32, mods: u32) {
    guard((), || engine::pointer(view, kind, x, y, button, mods))
}
unsafe extern "C" fn wheel(view: u64, dx: f64, dy: f64, unit: u32, x: f32, y: f32, mods: u32) {
    guard((), || engine::wheel(view, dx, dy, unit, x, y, mods))
}
unsafe extern "C" fn key(view: u64, down: bool, key: *const u8, key_len: usize, code: *const u8, code_len: usize, mods: u32, repeat: bool) {
    let (key, code) = unsafe { (text(key, key_len), text(code, code_len)) };
    guard((), || engine::key(view, down, &key, &code, mods, repeat))
}
unsafe extern "C" fn focus(view: u64, focused: bool) {
    guard((), || engine::focus(view, focused))
}
unsafe extern "C" fn set_visible(view: u64, visible: bool) {
    guard((), || engine::set_visible(view, visible))
}

static API: abi::Api = abi::Api {
    version: abi::ABI_VERSION,
    start,
    stop,
    spin,
    view_new,
    view_drop,
    load,
    set_remote,
    script,
    resize,
    frame,
    pointer,
    wheel,
    key,
    focus,
    set_visible,
};

/// The interface's version ([`abi::ABI_SYMBOL`]).
#[unsafe(no_mangle)]
pub extern "C" fn mdmail_servo_abi() -> u32 {
    abi::ABI_VERSION
}

/// The function table ([`abi::API_SYMBOL`]).
#[unsafe(no_mangle)]
pub extern "C" fn mdmail_servo_api() -> *const abi::Api {
    &API
}
