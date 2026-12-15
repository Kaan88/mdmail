//! The C interface between mdmail and its Servo engine library (`mdmail_servo`).
//!
//! This file is shared: the library compiles it as its own module and mdmail includes it with
//! `#[path]`, so both sides read the same types. It uses only `core`, and every change to a type
//! or function here raises [`ABI_VERSION`]: mdmail refuses a library whose version differs and
//! stays on the system engine.
//!
//! The library keeps one Servo per process, on the thread that called `start`. Every function
//! but `abi` and the host's `wake` callback must be called on that thread. Text crosses as
//! UTF-8 pointer and length, valid only for the call.

#![allow(dead_code)]

use core::ffi::c_void;

/// The version of this interface; see the module docs.
///
/// - v1: initial C interface.
/// - v2: `set_remote(view, true)` stages remote permission for the next `load()` (which mints a
///   fresh document/WebView) instead of opening an already-live blocked document in place;
///   `set_remote(view, false)` still tightens immediately.
/// - v3: adds `stop()` to drop remaining views and shut down Servo cleanly on the engine thread
///   before process exit.
pub const ABI_VERSION: u32 = 3;

/// The symbol that returns [`ABI_VERSION`] (an `unsafe extern "C" fn() -> u32`). It never changes.
pub const ABI_SYMBOL: &[u8] = b"mdmail_servo_abi\0";
/// The symbol that returns the function table (an `unsafe extern "C" fn() -> *const Api`).
pub const API_SYMBOL: &[u8] = b"mdmail_servo_api\0";

/// What the app gives the engine at start.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Host {
    pub ctx: *mut c_void,
    /// Called from any thread when the engine has work: the app calls `spin` on the engine's
    /// thread soon after.
    pub wake: unsafe extern "C" fn(ctx: *mut c_void),
    /// One event from a view (the `EV_*` kinds), called on the engine's thread from inside
    /// `spin`, never from inside another call. The app may call back into the engine from it.
    pub event: unsafe extern "C" fn(ctx: *mut c_void, view: u64, kind: u32, value: i64, text: *const u8, len: usize),
}

/// The page posted `window.ipc.postMessage(text)`.
pub const EV_MESSAGE: u32 = 1;
/// The page (or a frame in it) tried to go to `text`; the engine refused it. The app decides
/// what a link does (open it in the browser, or nothing).
pub const EV_NAVIGATE: u32 = 2;
/// A new frame is ready: `frame` reads it.
pub const EV_FRAME: u32 = 3;
/// The pointer's cursor changed; `value` is the cursor's number (`CURSOR_*`).
pub const EV_CURSOR: u32 = 4;
/// The page finished loading (`value` is the load's serial, from `load`).
pub const EV_LOADED: u32 = 5;
/// The view's content process crashed; `text` is the reason. The view shows nothing more.
pub const EV_CRASHED: u32 = 6;
/// A script's result: `value` is the token given to `script`, `text` the result as JSON, or
/// empty when the script failed.
pub const EV_SCRIPT: u32 = 7;
/// A warning or error the page logged (for the app's log only).
pub const EV_CONSOLE: u32 = 8;

/// Cursor numbers (Servo's own order).
pub const CURSOR_NONE: i64 = 0;
pub const CURSOR_DEFAULT: i64 = 1;
pub const CURSOR_POINTER: i64 = 2;
pub const CURSOR_TEXT: i64 = 9;

/// Pointer kinds for `pointer`.
pub const POINTER_MOVE: u32 = 0;
pub const POINTER_DOWN: u32 = 1;
pub const POINTER_UP: u32 = 2;
pub const POINTER_LEAVE: u32 = 3;

/// Buttons for `pointer`.
pub const BUTTON_LEFT: u32 = 0;
pub const BUTTON_MIDDLE: u32 = 1;
pub const BUTTON_RIGHT: u32 = 2;
pub const BUTTON_BACK: u32 = 3;
pub const BUTTON_FORWARD: u32 = 4;

/// Modifier bits for `pointer`, `wheel` and `key`.
pub const MOD_SHIFT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_ALT: u32 = 4;
pub const MOD_META: u32 = 8;

/// Wheel units for `wheel`.
pub const WHEEL_PIXELS: u32 = 0;
pub const WHEEL_LINES: u32 = 1;
pub const WHEEL_PAGES: u32 = 2;

/// A frame read back from a view: premultiplied BGRA, rows top-down, `stride` bytes apart.
/// The pixels stay valid until the next `frame` call for that view or the view's `drop`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Frame {
    pub pixels: *const u8,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

impl Frame {
    pub const EMPTY: Frame = Frame { pixels: core::ptr::null(), width: 0, height: 0, stride: 0 };
}

/// The engine's functions. Views are numbered from 1; 0 is never a view.
#[repr(C)]
pub struct Api {
    /// [`ABI_VERSION`] again, so a table read through the wrong layout shows it.
    pub version: u32,
    /// Starts Servo on this thread. False if it could not (no GL, a second call on another
    /// thread); the app then stays on its system engine.
    pub start: unsafe extern "C" fn(host: *const Host) -> bool,
    /// Drops all remaining views and shuts down Servo on this thread before thread/process exit.
    /// Idempotent; safe to call when `start` did not run or already stopped.
    pub stop: unsafe extern "C" fn(),
    /// Runs Servo's pending work and delivers the views' events to the host.
    pub spin: unsafe extern "C" fn(),
    /// A new view of `width` x `height` device pixels at `scale` device pixels per CSS pixel,
    /// showing nothing yet; 0 if it could not be made.
    pub view_new: unsafe extern "C" fn(width: u32, height: u32, scale: f32) -> u64,
    pub view_drop: unsafe extern "C" fn(view: u64),
    /// Shows `html` as the view's whole page (served from memory, never from the network).
    /// Returns the load's serial, reported again by `EV_LOADED`.
    pub load: unsafe extern "C" fn(view: u64, html: *const u8, len: usize) -> u64,
    /// Whether the page may fetch http(s) resources (remote pictures and styles). Off at first.
    pub set_remote: unsafe extern "C" fn(view: u64, allow: bool),
    /// Runs `js` in the page; with a nonzero `token` its result comes back as `EV_SCRIPT`.
    pub script: unsafe extern "C" fn(view: u64, js: *const u8, len: usize, token: u64),
    pub resize: unsafe extern "C" fn(view: u64, width: u32, height: u32, scale: f32),
    /// Reads the view's newest frame into `out`; false if it has none.
    pub frame: unsafe extern "C" fn(view: u64, out: *mut Frame) -> bool,
    /// A pointer event at (`x`, `y`) device pixels from the view's top left.
    pub pointer: unsafe extern "C" fn(view: u64, kind: u32, x: f32, y: f32, button: u32, mods: u32),
    /// A wheel turn at (`x`, `y`); positive `dy` scrolls the content up (shows what is above).
    pub wheel: unsafe extern "C" fn(view: u64, dx: f64, dy: f64, unit: u32, x: f32, y: f32, mods: u32),
    /// A key: `key` is the DOM key value ("a", "Enter"), `code` the DOM code ("KeyA").
    pub key: unsafe extern "C" fn(view: u64, down: bool, key: *const u8, key_len: usize, code: *const u8, code_len: usize, mods: u32, repeat: bool),
    pub focus: unsafe extern "C" fn(view: u64, focused: bool),
    /// Whether the view is shown; a hidden view paints nothing.
    pub set_visible: unsafe extern "C" fn(view: u64, visible: bool),
}
