//! Servo as the message pages' engine (feature `servo-reader`, docs/SERVO-READER-PLAN.md).
//!
//! Servo lives in its own library, `mdmail_servo` (engines/servo, its own workspace: Servo's ICU
//! pins cannot share mdmail's lockfile), loaded at run time behind the C table in
//! `engines/servo/src/abi.rs`. A library that is missing, of another interface version, that
//! fails to start, or that stalls past the initialization timeout leaves the app on its system
//! engine without blocking the UI thread.
//!
//! Initialization (`libloading::Library::new`, `abi::Api::start`) and all Servo engine calls
//! run on a dedicated `"servo-engine"` worker thread (honoring `abi.rs`'s single-thread affinity
//! while keeping the UI thread responsive). Events and copied BGRA frames flow back to the UI
//! thread through a shared queue woken via [`post::hop`].
//!
//! A view shows the same shell as the system engines, in the form WebKitGTK gets
//! ([`crate::mailview::gtk_shell_html`]): its scripts post with an unguessable token (Servo
//! carries every frame's posts the same way, so the token tells the shell's own apart) and route
//! link clicks themselves (`card=true`), since a new window is refused without its address.

#![cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]

#[path = "../../../engines/servo/src/abi.rs"]
mod abi;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

// what the window's input code passes (Windows)
#[allow(unused_imports)]
pub use abi::{BUTTON_BACK, BUTTON_FORWARD, BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT};
#[allow(unused_imports)]
pub use abi::{MOD_ALT, MOD_CONTROL, MOD_META, MOD_SHIFT};
#[allow(unused_imports)]
pub use abi::{POINTER_DOWN, POINTER_LEAVE, POINTER_MOVE, POINTER_UP};
#[allow(unused_imports)]
pub use abi::{WHEEL_LINES, WHEEL_PAGES, WHEEL_PIXELS};

/// Maximum time allowed for loading `mdmail_servo` and starting Servo off the UI thread before
/// giving up and staying on the system engine for the rest of the run.
pub const ENGINE_INIT_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum time allowed for an orderly Servo engine shutdown at process exit before returning so
/// quitting can never hang.
pub const ENGINE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// Maximum time allowed for a newly created Servo view's shell page to post `"shell"` before
/// falling back to the system engine.
pub const SHELL_START_TIMEOUT: Duration = Duration::from_secs(15);

/// The library's file name next to the exe.
#[cfg(windows)]
const FILE: &str = "mdmail_servo.dll";
#[cfg(target_os = "macos")]
const FILE: &str = "libmdmail_servo.dylib";
#[cfg(not(any(windows, target_os = "macos")))]
const FILE: &str = "libmdmail_servo.so";

/// Where the library is: `MDMAIL_SERVO_LIBRARY` (a build or test that keeps it elsewhere), else
/// next to the exe, or in the bundle's sibling library folder (`../lib` in a Linux AppImage,
/// `../Frameworks` in a macOS `.app`).
fn library_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MDMAIL_SERVO_LIBRARY") {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    resolve_library_path(exe.parent()?)
}

fn resolve_library_path(exe_dir: &std::path::Path) -> Option<PathBuf> {
    let beside = exe_dir.join(FILE);
    if beside.is_file() {
        return Some(beside);
    }
    #[cfg(target_os = "linux")]
    if let Some(lib) = exe_dir
        .parent()
        .map(|p| p.join("lib").join(FILE))
        .filter(|p| p.is_file())
    {
        return Some(lib);
    }
    #[cfg(target_os = "macos")]
    if let Some(fw) = exe_dir
        .parent()
        .map(|p| p.join("Frameworks").join(FILE))
        .filter(|p| p.is_file())
    {
        return Some(fw);
    }
    Some(beside)
}

/// An owned premultiplied BGRA frame copied on the Servo engine thread and read on the UI thread.
#[derive(Clone, Debug)]
pub struct FrameBuf {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

/// What one view hears from the engine.
#[derive(Debug, PartialEq)]
pub enum Event<'a> {
    /// The page posted this (`window.ipc.postMessage`).
    Message(&'a str),
    /// The page tried to go there; the engine refused it.
    Navigate(&'a str),
    /// A new frame is ready ([`View::frame`] / [`frame_of`]).
    Frame,
    /// The cursor the page asks for (Servo's number, [`cursor`]).
    Cursor(i64),
    /// Load number `n` finished ([`View::load`]).
    Loaded(u64),
    /// The page's process is gone; the view shows nothing more.
    Crashed(&'a str),
    Capacity,
    /// A script's result as JSON (empty when it failed), by its token.
    Script(u64, &'a str),
    /// A warning or error the page logged.
    Console(&'a str),
}

type Handler = Rc<dyn Fn(Event<'_>)>;

/// Outcome delivered once a bounded off-thread initializer finishes or times out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InitOutcome {
    Ready,
    Failed(String),
    TimedOut(String),
}

/// Non-blocking snapshot returned by [`BoundedInit::begin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InitCheck<T> {
    Ready(T),
    Starting,
    Failed(String),
}

enum InitPhase<T> {
    Untried,
    Starting(Arc<AtomicBool>),
    Ready(T),
    Failed(String),
    TimedOut(String),
}

/// Runs an initializer off the UI thread with an independent wall-clock timeout.
///
/// While initialization is in flight, callers immediately observe [`InitCheck::Starting`] and
/// keep using the system reader. If the initializer stalls past `timeout`, the watchdog marks
/// it timed out and cancels late completion so a hung library load or engine startup can never
/// freeze the UI thread or silently take over later.
pub struct BoundedInit<T> {
    state: Arc<(Mutex<InitPhase<T>>, Condvar)>,
}

impl<T: Clone + Send + Sync + 'static> BoundedInit<T> {
    pub fn new() -> Self {
        Self {
            state: Arc::new((Mutex::new(InitPhase::Untried), Condvar::new())),
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(*self.state.0.lock().unwrap(), InitPhase::Ready(_))
    }

    pub fn is_starting(&self) -> bool {
        matches!(*self.state.0.lock().unwrap(), InitPhase::Starting(_))
    }

    pub fn is_failed(&self) -> bool {
        matches!(
            *self.state.0.lock().unwrap(),
            InitPhase::Failed(_) | InitPhase::TimedOut(_)
        )
    }

    pub fn status(&self, shell_ready: bool) -> String {
        match &*self.state.0.lock().unwrap() {
            InitPhase::Untried => "never tried".into(),
            InitPhase::Starting(_) => "starting".into(),
            InitPhase::Ready(_) => {
                if shell_ready {
                    "running".into()
                } else {
                    "starting".into()
                }
            }
            InitPhase::Failed(e) => format!("failed: {e}"),
            InitPhase::TimedOut(e) => format!("stopped: {e}"),
        }
    }

    /// Starts initialization off-thread on the first call and returns immediately without
    /// blocking the caller.
    pub fn begin(
        &self,
        timeout: Duration,
        init: impl FnOnce(Arc<AtomicBool>) -> Result<T, String> + Send + 'static,
        on_done: impl Fn(InitOutcome) + Send + Sync + 'static,
    ) -> InitCheck<T> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut guard = self.state.0.lock().unwrap();
        match &*guard {
            InitPhase::Ready(v) => return InitCheck::Ready(v.clone()),
            InitPhase::Starting(_) => return InitCheck::Starting,
            InitPhase::Failed(e) | InitPhase::TimedOut(e) => return InitCheck::Failed(e.clone()),
            InitPhase::Untried => *guard = InitPhase::Starting(cancelled.clone()),
        }
        drop(guard);

        let on_done = Arc::new(on_done);

        // Watchdog thread: bounds the initializer even if library load or engine start deadlocks.
        {
            let state = self.state.clone();
            let cancelled = cancelled.clone();
            let on_done = on_done.clone();
            let _ = std::thread::Builder::new()
                .name("servo-init-timeout".into())
                .spawn(move || {
                    let (lock, cv) = &*state;
                    let mut guard = lock.lock().unwrap();
                    let deadline = Instant::now() + timeout;
                    while matches!(*guard, InitPhase::Starting(_)) {
                        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                            break;
                        };
                        if rem.is_zero() {
                            break;
                        }
                        let (g, wait) = cv.wait_timeout(guard, rem).unwrap();
                        guard = g;
                        if wait.timed_out() {
                            break;
                        }
                    }
                    if !matches!(*guard, InitPhase::Starting(_)) {
                        return;
                    }
                    cancelled.store(true, Ordering::Release);
                    let why = "the Servo engine did not initialize in time".to_string();
                    *guard = InitPhase::TimedOut(why.clone());
                    cv.notify_all();
                    drop(guard);
                    on_done(InitOutcome::TimedOut(why));
                });
        }

        // Initializer thread: runs library load + start completely off the UI thread.
        {
            let state = self.state.clone();
            let on_done_init = on_done.clone();
            let spawn = std::thread::Builder::new()
                .name("servo-init".into())
                .spawn(move || {
                    let res = init(cancelled.clone());
                    let (lock, cv) = &*state;
                    let mut guard = lock.lock().unwrap();
                    if !matches!(*guard, InitPhase::Starting(_)) || cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    let outcome = match res {
                        Ok(v) => {
                            *guard = InitPhase::Ready(v);
                            InitOutcome::Ready
                        }
                        Err(e) => {
                            *guard = InitPhase::Failed(e.clone());
                            InitOutcome::Failed(e)
                        }
                    };
                    cv.notify_all();
                    drop(guard);
                    on_done_init(outcome);
                });
            if let Err(e) = spawn {
                let (lock, cv) = &*self.state;
                let mut guard = lock.lock().unwrap();
                if matches!(*guard, InitPhase::Starting(_)) {
                    let why = format!("could not start Servo init thread: {e}");
                    *guard = InitPhase::Failed(why.clone());
                    cv.notify_all();
                    drop(guard);
                    on_done(InitOutcome::Failed(why.clone()));
                    return InitCheck::Failed(why);
                }
            }
        }

        InitCheck::Starting
    }

    /// Cancels an in-flight or not-yet-started initialization (used during shutdown).
    pub fn cancel(&self, why: &str) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        match &*guard {
            InitPhase::Untried => {
                *guard = InitPhase::Failed(why.to_string());
                cv.notify_all();
            }
            InitPhase::Starting(cancelled) => {
                cancelled.store(true, Ordering::Release);
                *guard = InitPhase::Failed(why.to_string());
                cv.notify_all();
            }
            InitPhase::Ready(_) | InitPhase::Failed(_) | InitPhase::TimedOut(_) => {}
        }
    }

    /// Blocks up to `limit` for an in-flight initialization to settle (used by tests).
    #[cfg(test)]
    pub fn wait(&self, limit: Duration) -> Result<T, String> {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        let deadline = Instant::now() + limit;
        while matches!(*guard, InitPhase::Starting(_)) {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return Err("timed out waiting for init".into());
            };
            let (g, wait) = cv.wait_timeout(guard, rem).unwrap();
            guard = g;
            if wait.timed_out() {
                break;
            }
        }
        match &*guard {
            InitPhase::Ready(v) => Ok(v.clone()),
            InitPhase::Failed(e) | InitPhase::TimedOut(e) => Err(e.clone()),
            InitPhase::Untried => Err("init not started".into()),
            InitPhase::Starting(_) => Err("timed out waiting for init".into()),
        }
    }
}

/// Per-view watchdog that fires `on_timeout` if the shell HTML fails to post `"shell"` within
/// `timeout` after the view is created. Cancels immediately on [`Self::mark_ready`] or drop.
pub struct ShellWatchdog {
    state: Arc<(Mutex<bool>, Condvar)>,
}

impl ShellWatchdog {
    pub fn start(timeout: Duration, on_timeout: impl FnOnce() + Send + 'static) -> Self {
        let state = Arc::new((Mutex::new(false), Condvar::new()));
        let watched = state.clone();
        let _ = std::thread::Builder::new()
            .name("servo-shell-timeout".into())
            .spawn(move || {
                let (lock, cv) = &*watched;
                let mut done = lock.lock().unwrap();
                let deadline = Instant::now() + timeout;
                while !*done {
                    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    if rem.is_zero() {
                        break;
                    }
                    let (g, wait) = cv.wait_timeout(done, rem).unwrap();
                    done = g;
                    if wait.timed_out() {
                        break;
                    }
                }
                if !*done {
                    *done = true;
                    drop(done);
                    on_timeout();
                }
            });
        Self { state }
    }

    pub fn mark_ready(&self) {
        let (lock, cv) = &*self.state;
        let mut done = lock.lock().unwrap();
        if !*done {
            *done = true;
            cv.notify_all();
        }
    }
}

impl Drop for ShellWatchdog {
    fn drop(&mut self) {
        self.mark_ready();
    }
}

/// Commands queued from the UI thread to the dedicated `"servo-engine"` worker thread.
enum Cmd {
    ViewNew {
        handle: u64,
        width: u32,
        height: u32,
        scale: f32,
    },
    ViewDrop {
        handle: u64,
    },
    Load {
        handle: u64,
        html: String,
    },
    SetRemote {
        handle: u64,
        allow: bool,
    },
    Script {
        handle: u64,
        js: String,
        token: u64,
    },
    Resize {
        handle: u64,
        width: u32,
        height: u32,
        scale: f32,
    },
    Pointer {
        handle: u64,
        kind: u32,
        x: f32,
        y: f32,
        button: u32,
        mods: u32,
    },
    Wheel {
        handle: u64,
        dx: f64,
        dy: f64,
        unit: u32,
        x: f32,
        y: f32,
        mods: u32,
    },
    Key {
        handle: u64,
        down: bool,
        key: String,
        code: String,
        mods: u32,
        repeat: bool,
    },
    Focus {
        handle: u64,
        focused: bool,
    },
    SetVisible {
        handle: u64,
        visible: bool,
    },
}

/// Events produced on the `"servo-engine"` thread and drained on the UI thread.
enum DeliveredEvent {
    Capacity { handle: u64 },
    Message {
        handle: u64,
        text: String,
    },
    Navigate {
        handle: u64,
        text: String,
    },
    Frame {
        handle: u64,
    },
    Cursor {
        handle: u64,
        value: i64,
    },
    Loaded {
        handle: u64,
        serial: u64,
    },
    Crashed {
        handle: u64,
        reason: String,
    },
    Script {
        handle: u64,
        token: u64,
        result: String,
    },
    Console {
        handle: u64,
        text: String,
    },
}

struct WakeState<C> {
    cmds: VecDeque<C>,
    woken: bool,
    closed: bool,
}

/// Mutex-guarded command and wake queue for the dedicated `"servo-engine"` worker thread.
///
/// Keeping the command queue, pending-wake flag, and closed flag under the exact same [`Mutex`]
/// paired with [`Condvar`] prevents the classic lost-wake race where a wake or close fires
/// between an unlocked predicate read and `Condvar::wait` (SL-13/SM-11).
pub(crate) struct WakeQueue<C> {
    state: Mutex<WakeState<C>>,
    cv: Condvar,
}

impl<C> WakeQueue<C> {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(WakeState {
                cmds: VecDeque::new(),
                woken: false,
                closed: false,
            }),
            cv: Condvar::new(),
        }
    }

    pub(crate) fn push(&self, cmd: C) {
        let mut guard = self.state.lock().unwrap();
        if guard.closed {
            return;
        }
        guard.cmds.push_back(cmd);
        self.cv.notify_one();
    }

    pub(crate) fn wake(&self) {
        let mut guard = self.state.lock().unwrap();
        if guard.closed {
            return;
        }
        guard.woken = true;
        self.cv.notify_one();
    }

    /// Closes the queue and wakes the worker so it exits its loop cleanly.
    pub(crate) fn close(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.closed = true;
        self.cv.notify_all();
    }

    /// Blocks until at least one command or wake is pending (or the queue is closed / `cancelled`
    /// is set), then atomically drains queued commands and clears the pending-wake bit.
    pub(crate) fn take_blocking(&self, cancelled: &AtomicBool) -> Option<(Vec<C>, bool)> {
        let mut guard = self.state.lock().unwrap();
        loop {
            if guard.closed || cancelled.load(Ordering::Acquire) {
                return None;
            }
            if !guard.cmds.is_empty() || guard.woken {
                let cmds: Vec<C> = guard.cmds.drain(..).collect();
                let woken = std::mem::replace(&mut guard.woken, false);
                return Some((cmds, woken));
            }
            guard = self.cv.wait(guard).unwrap();
        }
    }
}

// The UI invalidates immediately. Until the worker has crossed every queued load/hide
// boundary, even an in-progress readback belongs to a superseded frame.
#[derive(Default)]
struct FrameSlot {
    pending: usize,
    frame: Option<Arc<FrameBuf>>,
}

impl FrameSlot {
    fn invalidate(&mut self) {
        self.frame = None;
        self.pending += 1;
    }

    fn publish(&mut self, frame: Arc<FrameBuf>) {
        if self.pending == 0 {
            self.frame = Some(frame);
        }
    }
}

static AT_CAPACITY: AtomicBool = AtomicBool::new(false);

pub fn at_capacity() -> bool {
    AT_CAPACITY.load(Ordering::Acquire)
}

struct WorkerState {
    queue: WakeQueue<Cmd>,
    frames: Mutex<HashMap<u64, FrameSlot>>,
}

impl WorkerState {
    fn new() -> Self {
        Self {
            queue: WakeQueue::new(),
            frames: Mutex::new(HashMap::new()),
        }
    }

    fn send(&self, cmd: Cmd) {
        if let Cmd::Load { handle, .. } | Cmd::SetVisible { handle, visible: false } = &cmd {
            self.frames.lock().unwrap().entry(*handle).or_default().invalidate();
        }
        self.queue.push(cmd);
    }

    fn wake(&self) {
        self.queue.wake();
    }
}

/// Validates the loaded `mdmail_servo` library's ABI version and function table header before
/// starting Servo or creating any views (SL-14/SM-12).
pub(crate) fn validate_abi_table(
    reported_abi: u32,
    table_version: Option<u32>,
) -> Result<(), String> {
    if reported_abi != abi::ABI_VERSION {
        return Err(format!(
            "engine interface {reported_abi}, this build speaks {}",
            abi::ABI_VERSION
        ));
    }
    match table_version {
        Some(v) if v == abi::ABI_VERSION => Ok(()),
        _ => Err("engine table of another version".into()),
    }
}

#[derive(Clone)]
struct EngineClient {
    worker: Arc<WorkerState>,
}

struct WorkerControl {
    worker: Arc<WorkerState>,
    cancelled: Arc<AtomicBool>,
    done: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

struct DoneGuard(Arc<(Mutex<bool>, Condvar)>);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        let (lock, cv) = &*self.0;
        if let Ok(mut done) = lock.lock() {
            *done = true;
            cv.notify_all();
        }
    }
}

static ENGINE_INIT: OnceLock<BoundedInit<EngineClient>> = OnceLock::new();
static WORKER_CONTROL: Mutex<Option<WorkerControl>> = Mutex::new(None);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static PENDING_EVENTS: OnceLock<Mutex<VecDeque<DeliveredEvent>>> = OnceLock::new();
static STOPPED: Mutex<Option<String>> = Mutex::new(None);
static SHELL_READY: AtomicBool = AtomicBool::new(false);
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// A UI-thread event drain asked for and not yet run: one hop for any number of engine events.
static UI_WOKEN: AtomicBool = AtomicBool::new(false);
/// How engine events reach the UI thread; tests spin by hand.
static WAKE_BY_HOP: AtomicBool = AtomicBool::new(true);

fn init_gate() -> &'static BoundedInit<EngineClient> {
    ENGINE_INIT.get_or_init(BoundedInit::new)
}

fn pending_events() -> &'static Mutex<VecDeque<DeliveredEvent>> {
    PENDING_EVENTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

thread_local! {
    static HANDLERS: RefCell<HashMap<u64, Handler>> = RefCell::new(HashMap::new());
    /// On non-Windows platforms, composition layers are used exclusively for Servo pages.
    #[cfg(not(windows))]
    static LAYER_ON: Cell<bool> = const { Cell::new(false) };
    /// Layers of Servo pages dropped without the window at hand (reaped at the next draw).
    #[cfg(not(windows))]
    static RETIRED: RefCell<Vec<mdshared_ui::host::LayerId>> = const { RefCell::new(Vec::new()) };
}

/// `window.ipc.postMessage(body)` from a Servo page (the shell's token already stripped).
#[cfg(not(windows))]
pub type Ipc = Rc<dyn Fn(&str, &str)>;
/// A top-level navigation to `url` refused by Servo: returns whether it would have been allowed.
#[cfg(not(windows))]
pub type Navigation = Rc<dyn Fn(String) -> bool>;

/// Marks that a Servo composition layer is active (non-Windows).
#[cfg(not(windows))]
pub(super) fn layer_made() {
    LAYER_ON.with(|on| on.set(true));
}

/// Whether Servo composition layers are active on this platform (non-Windows).
#[cfg(not(windows))]
pub fn layers_active() -> bool {
    LAYER_ON.with(Cell::get) && wanted()
}

/// Schedules a dropped Servo page's layer to be removed from the host at the next draw.
#[cfg(not(windows))]
pub(super) fn retire(layer: mdshared_ui::host::LayerId) {
    RETIRED.with(|r| r.borrow_mut().push(layer));
}

/// Removes layers of Servo pages that were dropped without the window at hand.
#[cfg(not(windows))]
pub fn reap(cx: &mut mdshared_ui::host::Cx<'_, crate::ui::Msg>) {
    let gone = RETIRED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    if gone.is_empty() {
        return;
    }
    for layer in gone {
        cx.remove_layer(layer);
    }
    let _ = cx.commit_layers();
}

fn push_ui_event(ev: DeliveredEvent) {
    let mut q = pending_events().lock().unwrap();
    if let DeliveredEvent::Frame { handle } = ev {
        if q.iter()
            .any(|e| matches!(e, DeliveredEvent::Frame { handle: h } if *h == handle))
        {
            return;
        }
    }
    q.push_back(ev);
    drop(q);
    if !UI_WOKEN.swap(true, Ordering::AcqRel)
        && WAKE_BY_HOP.load(Ordering::Relaxed)
        && !crate::ui::post::hop(|_, _| drain_events())
    {
        UI_WOKEN.store(false, Ordering::Release);
    }
}

fn load_library_and_start_worker(cancelled: Arc<AtomicBool>) -> Result<EngineClient, String> {
    let path = library_path().ok_or("no path for the engine library")?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<EngineClient, String>>(1);
    let worker = Arc::new(WorkerState::new());
    let done = Arc::new((Mutex::new(false), Condvar::new()));

    // Register the worker under WORKER_CONTROL before releasing the lock so a concurrent
    // `shutdown()` either stops us from spawning at all or is guaranteed to see and stop the
    // spawned worker thread.
    {
        let mut slot = WORKER_CONTROL.lock().unwrap();
        if SHUTTING_DOWN.load(Ordering::Acquire) || cancelled.load(Ordering::Acquire) {
            return Err("the Servo engine is shutting down".into());
        }
        let worker_thread = worker.clone();
        let cancelled_thread = cancelled.clone();
        let done_thread = done.clone();
        let handle = std::thread::Builder::new()
            .name("servo-engine".into())
            .spawn(move || {
                let _done = DoneGuard(done_thread);
                if cancelled_thread.load(Ordering::Acquire) {
                    let _ = tx.send(Err("the Servo engine did not initialize in time".into()));
                    return;
                }
                // SAFETY: `mdmail_servo` is our engine library; once loaded it stays loaded for
                // process lifetime (leaked below) so `Api` function pointers stay valid.
                let lib = match unsafe { libloading::Library::new(&path) } {
                    Ok(lib) => lib,
                    Err(e) => {
                        let _ = tx.send(Err(format!("{}: {e}", path.display())));
                        return;
                    }
                };
                // SAFETY: ABI version is checked before dereferencing the function table.
                let api: &'static abi::Api = match unsafe {
                    let version: Result<libloading::Symbol<unsafe extern "C" fn() -> u32>, _> =
                        lib.get(abi::ABI_SYMBOL);
                    match version {
                        Err(e) => Err(e.to_string()),
                        Ok(version) => {
                            let v = version();
                            match validate_abi_table(v, Some(v)) {
                                Err(e) => Err(e),
                                Ok(()) => match lib
                                    .get::<unsafe extern "C" fn() -> *const abi::Api>(abi::API_SYMBOL)
                                {
                                    Err(e) => Err(e.to_string()),
                                    Ok(table) => {
                                        let ptr = table();
                                        let table_ver = (!ptr.is_null()).then(|| (*ptr).version);
                                        validate_abi_table(v, table_ver).map(|()| &*ptr)
                                    }
                                },
                            }
                        }
                    }
                } {
                    Ok(api) => api,
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                };
                std::mem::forget(lib);
                if cancelled_thread.load(Ordering::Acquire) {
                    let _ = tx.send(Err("the Servo engine did not initialize in time".into()));
                    return;
                }

                let bridge = Arc::new(HostBridge {
                    api,
                    worker: worker_thread.clone(),
                    eid_to_handle: Mutex::new(HashMap::new()),
                });
                // Raw pointer kept alive for process lifetime for Servo's cross-thread `wake` and
                // engine-thread `event` callbacks.
                let bridge_ptr = Arc::into_raw(bridge.clone()) as *mut std::ffi::c_void;
                let host = abi::Host {
                    ctx: bridge_ptr,
                    wake: bridge_wake,
                    event: bridge_event,
                };
                // SAFETY: this thread owns the Servo engine for its entire lifetime.
                if !unsafe { (api.start)(&host) } {
                    let _ = tx.send(Err("Servo did not start".into()));
                    return;
                }
                if cancelled_thread.load(Ordering::Acquire) {
                    // SAFETY: engine thread; `start` succeeded, so tear down Servo before exiting.
                    unsafe { (api.stop)() };
                    let _ = tx.send(Err("the Servo engine did not initialize in time".into()));
                    return;
                }
                let client = EngineClient {
                    worker: worker_thread,
                };
                if tx.send(Ok(client)).is_err() {
                    // SAFETY: engine thread; receiver gone, so tear down Servo before exiting.
                    unsafe { (api.stop)() };
                    return;
                }
                run_worker_loop(api, bridge, cancelled_thread);
            })
            .map_err(|e| format!("could not spawn servo-engine thread: {e}"))?;
        *slot = Some(WorkerControl {
            worker,
            cancelled,
            done,
            handle: Some(handle),
        });
    }

    rx.recv()
        .map_err(|_| "Servo engine thread exited during initialization".to_string())?
}

struct HostBridge {
    api: &'static abi::Api,
    worker: Arc<WorkerState>,
    eid_to_handle: Mutex<HashMap<u64, u64>>,
}

unsafe extern "C" fn bridge_wake(ctx: *mut std::ffi::c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: `ctx` is a leaked `Arc<HostBridge>` alive for the engine's lifetime.
    let bridge = unsafe { &*(ctx as *const HostBridge) };
    bridge.worker.wake();
}

unsafe extern "C" fn bridge_event(
    ctx: *mut std::ffi::c_void,
    eid: u64,
    kind: u32,
    value: i64,
    text: *const u8,
    len: usize,
) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: `ctx` is a leaked `Arc<HostBridge>` alive for the engine's lifetime; called on the
    // engine thread from inside `(api.spin)()`.
    let bridge = unsafe { &*(ctx as *const HostBridge) };
    let Some(handle) = bridge.eid_to_handle.lock().unwrap().get(&eid).copied() else {
        return;
    };
    let text = if text.is_null() || len == 0 {
        String::new()
    } else {
        // SAFETY: the engine passes `len` bytes of UTF-8 valid for the call (abi.rs).
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text, len) }).into_owned()
    };
    let ev = match kind {
        abi::EV_MESSAGE => DeliveredEvent::Message { handle, text },
        abi::EV_NAVIGATE => DeliveredEvent::Navigate { handle, text },
        abi::EV_FRAME => {
            let mut raw = abi::Frame::EMPTY;
            // SAFETY: engine thread, inside `spin` callback (abi.rs allows engine calls here).
            if unsafe { (bridge.api.frame)(eid, &mut raw) }
                && raw.width > 0
                && raw.height > 0
                && !raw.pixels.is_null()
                && raw.stride >= raw.width.saturating_mul(4)
            {
                if let Some(byte_len) = (raw.stride as usize).checked_mul(raw.height as usize) {
                    // SAFETY: `raw.pixels` holds `stride * height` valid bytes until next call.
                    let pixels =
                        unsafe { std::slice::from_raw_parts(raw.pixels, byte_len) }.to_vec();
                    let buf = Arc::new(FrameBuf {
                        pixels,
                        width: raw.width,
                        height: raw.height,
                        stride: raw.stride,
                    });
                    bridge.worker.frames.lock().unwrap().entry(handle).or_default().publish(buf);
                }
            }
            DeliveredEvent::Frame { handle }
        }
        abi::EV_CURSOR => DeliveredEvent::Cursor { handle, value },
        abi::EV_LOADED => DeliveredEvent::Loaded {
            handle,
            serial: value as u64,
        },
        abi::EV_CRASHED => DeliveredEvent::Crashed {
            handle,
            reason: text,
        },
        abi::EV_SCRIPT => DeliveredEvent::Script {
            handle,
            token: value as u64,
            result: text,
        },
        abi::EV_CONSOLE => DeliveredEvent::Console { handle, text },
        _ => return,
    };
    push_ui_event(ev);
}

fn run_worker_loop(api: &'static abi::Api, bridge: Arc<HostBridge>, cancelled: Arc<AtomicBool>) {
    let mut handle_to_eid: HashMap<u64, u64> = HashMap::new();
    let worker = &bridge.worker;
    while let Some((batch, woken)) = worker.queue.take_blocking(&cancelled) {
        let had_work = !batch.is_empty() || woken;
        for cmd in batch {
            match cmd {
                Cmd::ViewNew {
                    handle,
                    width,
                    height,
                    scale,
                } => {
                    // SAFETY: engine thread.
                    let eid = unsafe { (api.view_new)(width, height, scale) };
                    if eid == 0 {
                        AT_CAPACITY.store(true, Ordering::Release);
                        push_ui_event(DeliveredEvent::Capacity { handle });
                    } else {
                        handle_to_eid.insert(handle, eid);
                        bridge.eid_to_handle.lock().unwrap().insert(eid, handle);
                    }
                }
                Cmd::ViewDrop { handle } => {
                    worker.frames.lock().unwrap().remove(&handle);
                    if let Some(eid) = handle_to_eid.remove(&handle) {
                        bridge.eid_to_handle.lock().unwrap().remove(&eid);
                        // SAFETY: engine thread.
                        unsafe { (api.view_drop)(eid) };
                        AT_CAPACITY.store(false, Ordering::Release);
                    }
                }
                Cmd::Load { handle, html } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread; `html` lives for the call.
                        let serial = unsafe { (api.load)(eid, html.as_ptr(), html.len()) };
                        if serial == 0 {
                            push_ui_event(DeliveredEvent::Crashed {
                                handle,
                                reason: "Servo could not load the shell".into(),
                            });
                        }
                        // The next frame call ends the ABI buffer lifetime.
                        let mut discarded = abi::Frame::EMPTY;
                        unsafe { (api.frame)(eid, &mut discarded) };
                    }
                    worker.frames.lock().unwrap().entry(handle).or_default().pending -= 1;
                }
                Cmd::SetRemote { handle, allow } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe { (api.set_remote)(eid, allow) };
                    }
                }
                Cmd::Script { handle, js, token } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe { (api.script)(eid, js.as_ptr(), js.len(), token) };
                    }
                }
                Cmd::Resize {
                    handle,
                    width,
                    height,
                    scale,
                } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe { (api.resize)(eid, width, height, scale) };
                    }
                }
                Cmd::Pointer {
                    handle,
                    kind,
                    x,
                    y,
                    button,
                    mods,
                } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe { (api.pointer)(eid, kind, x, y, button, mods) };
                    }
                }
                Cmd::Wheel {
                    handle,
                    dx,
                    dy,
                    unit,
                    x,
                    y,
                    mods,
                } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe { (api.wheel)(eid, dx, dy, unit, x, y, mods) };
                    }
                }
                Cmd::Key {
                    handle,
                    down,
                    key,
                    code,
                    mods,
                    repeat,
                } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe {
                            (api.key)(
                                eid,
                                down,
                                key.as_ptr(),
                                key.len(),
                                code.as_ptr(),
                                code.len(),
                                mods,
                                repeat,
                            )
                        };
                    }
                }
                Cmd::Focus { handle, focused } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe { (api.focus)(eid, focused) };
                    }
                }
                Cmd::SetVisible { handle, visible } => {
                    if let Some(&eid) = handle_to_eid.get(&handle) {
                        // SAFETY: engine thread.
                        unsafe { (api.set_visible)(eid, visible) };
                        if !visible {
                            // SAFETY: on the engine thread, after hiding the view.
                            let mut discarded = abi::Frame::EMPTY;
                            unsafe { (api.frame)(eid, &mut discarded) };
                        }
                    }
                    if !visible {
                        worker.frames.lock().unwrap().entry(handle).or_default().pending -= 1;
                    }
                }
            }
        }
        if had_work {
            // SAFETY: engine thread; `spin` invokes `bridge_event` only.
            unsafe { (api.spin)() };
        }
    }

    // Orderly teardown on the engine thread before exiting: drop every remaining view and shut down
    // Servo (including SpiderMonkey's helper threads) before `exit()` runs shared-library C++
    // static destructors.
    for (_, eid) in handle_to_eid.drain() {
        bridge.eid_to_handle.lock().unwrap().remove(&eid);
        // SAFETY: engine thread.
        unsafe { (api.view_drop)(eid) };
    }
    worker.frames.lock().unwrap().clear();
    // SAFETY: engine thread; drops Servo and SpiderMonkey before thread/process exit.
    unsafe { (api.stop)() };
}

/// Stops the Servo engine worker thread cleanly within [`ENGINE_SHUTDOWN_TIMEOUT`].
///
/// Must be called before process exit whenever Servo may have been started so SpiderMonkey's
/// background threads are stopped before glibc runs `libmdmail_servo.so`'s C++ static destructors.
/// Returns `true` if the worker was never started or exited cleanly before the deadline; returns
/// `false` if shutdown timed out (never hangs quit).
pub fn shutdown() -> bool {
    shutdown_with_timeout(ENGINE_SHUTDOWN_TIMEOUT)
}

fn wait_for_done(done_pair: &(Mutex<bool>, Condvar), timeout: Duration) -> bool {
    let (lock, cv) = done_pair;
    let mut done = lock.lock().unwrap();
    let deadline = Instant::now() + timeout;
    while !*done {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if rem.is_zero() {
            break;
        }
        let (g, wait) = cv.wait_timeout(done, rem).unwrap();
        done = g;
        if wait.timed_out() {
            break;
        }
    }
    *done
}

/// Stops the Servo engine worker thread cleanly, waiting at most `timeout`.
pub fn shutdown_with_timeout(timeout: Duration) -> bool {
    SHUTTING_DOWN.store(true, Ordering::Release);
    if let Some(gate) = ENGINE_INIT.get() {
        gate.cancel("shutting down");
    }
    let Some(mut ctrl) = WORKER_CONTROL.lock().unwrap().take() else {
        return true;
    };
    ctrl.cancelled.store(true, Ordering::Release);
    ctrl.worker.queue.close();

    let finished = wait_for_done(&ctrl.done, timeout);
    if finished {
        if let Some(handle) = ctrl.handle.take() {
            if std::thread::current().id() != handle.thread().id() {
                let _ = handle.join();
            }
        }
    }
    finished
}

/// Kicks off bounded off-UI-thread Servo initialization without blocking the caller.
///
/// While initialization is in flight, callers keep using the system engine. When initialization
/// completes, the UI thread is notified (`Shell::servo_init_ready` on success, `Shell::servo_check`
/// on timeout or failure).
pub fn warm_up() {
    if !wanted() {
        return;
    }
    let _ = begin_engine_init();
}

fn begin_engine_init() -> InitCheck<EngineClient> {
    init_gate().begin(ENGINE_INIT_TIMEOUT, load_library_and_start_worker, |outcome| match outcome {
        InitOutcome::Ready => {
            // Coordinator decision: no mid-reading migration. Only wake the UI so a text-only
            // transient view (Linux AppImage without WebKitGTK) can pick up Servo and future
            // messages/conversations use Servo on next open.
            if WAKE_BY_HOP.load(Ordering::Relaxed) {
                let _ = crate::ui::post::hop(|sh, cx| sh.servo_init_ready(cx));
            }
        }
        InitOutcome::TimedOut(why) => {
            eprintln!("mdmail: {why}; staying on the system engine");
            if stopped(&why) && WAKE_BY_HOP.load(Ordering::Relaxed) {
                let _ = crate::ui::post::hop(|sh, cx| sh.servo_check(cx));
            }
        }
        InitOutcome::Failed(why) => {
            eprintln!("mdmail: the Servo engine could not start ({why}); staying on the system engine");
            if WAKE_BY_HOP.load(Ordering::Relaxed) {
                let _ = crate::ui::post::hop(|sh, cx| sh.servo_check(cx));
            }
        }
    })
}

/// Whether the Servo engine finished off-thread initialization and is ready to create views.
pub fn is_ready() -> bool {
    init_gate().is_ready() && STOPPED.lock().unwrap().is_none()
}

/// Whether the Servo engine is currently initializing off the UI thread (transient state).
pub fn is_starting() -> bool {
    init_gate().is_starting() && STOPPED.lock().unwrap().is_none()
}

/// Whether the engine started (without trying to start it).
pub fn started() -> bool {
    init_gate().is_ready()
}

/// Marks that a Servo shell page finished starting up.
pub fn mark_running() {
    SHELL_READY.store(true, Ordering::Release);
}

/// For the automation's `reader` probe: "never tried", "starting", "running", "failed: <reason>",
/// or "stopped: <reason>".
pub fn status() -> String {
    if let Some(why) = STOPPED.lock().unwrap().clone() {
        return format!("stopped: {why}");
    }
    init_gate().status(SHELL_READY.load(Ordering::Acquire))
}

/// Delivers queued engine events to this thread's view handlers.
pub fn drain_events() {
    UI_WOKEN.store(false, Ordering::Release);
    let batch: Vec<DeliveredEvent> = pending_events().lock().unwrap().drain(..).collect();
    for ev in batch {
        let (handle, event) = match &ev {
            DeliveredEvent::Message { handle, text } => (*handle, Event::Message(text)),
            DeliveredEvent::Navigate { handle, text } => (*handle, Event::Navigate(text)),
            DeliveredEvent::Frame { handle } => (*handle, Event::Frame),
            DeliveredEvent::Cursor { handle, value } => (*handle, Event::Cursor(*value)),
            DeliveredEvent::Loaded { handle, serial } => (*handle, Event::Loaded(*serial)),
            DeliveredEvent::Capacity { handle } => (*handle, Event::Capacity),
            DeliveredEvent::Crashed { handle, reason } => (*handle, Event::Crashed(reason)),
            DeliveredEvent::Script {
                handle,
                token,
                result,
            } => (*handle, Event::Script(*token, result)),
            DeliveredEvent::Console { handle, text } => (*handle, Event::Console(text)),
        };
        // the handler runs with no borrow held: it may make or drop views
        let Some(h) = HANDLERS.with(|h| h.borrow().get(&handle).cloned()) else {
            continue;
        };
        h(event);
    }
}

/// Drains delivered engine events on the calling thread without poking the worker's wake
/// primitive (so tests exercise Servo's own `bridge_wake` path rather than masking lost wakes).
pub fn spin() {
    drain_events();
}

fn begin_engine_init_if_started() -> InitCheck<EngineClient> {
    match &*init_gate().state.0.lock().unwrap() {
        InitPhase::Ready(c) => InitCheck::Ready(c.clone()),
        InitPhase::Starting(_) => InitCheck::Starting,
        InitPhase::Failed(e) | InitPhase::TimedOut(e) => InitCheck::Failed(e.clone()),
        InitPhase::Untried => InitCheck::Failed("not started".into()),
    }
}

/// The setting of the engine the message pages use (Settings > Reading): its index,
/// 0 the system's (WebView2 / WebKitGTK / WKWebView, the default) and 1 Servo's.
/// It applies from the next start.
pub const ENGINE_KEY: &str = crate::settings::MESSAGE_ENGINE_KEY;

/// Whether Servo is asked for: `MDMAIL_WEBVIEW` (`servo`, or `system` / the platform's own
/// system engine name) over the setting's index.
fn asked(env: Option<&str>, setting: i64) -> bool {
    match env.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("servo") => true,
        Some(v)
            if v.eq_ignore_ascii_case("system")
                || (cfg!(windows) && v.eq_ignore_ascii_case("webview2"))
                || (cfg!(target_os = "linux")
                    && (v.eq_ignore_ascii_case("webkit")
                        || v.eq_ignore_ascii_case("webkitgtk")))
                || (cfg!(target_os = "macos")
                    && (v.eq_ignore_ascii_case("webkit")
                        || v.eq_ignore_ascii_case("wkwebview"))) =>
        {
            false
        }
        _ => setting == 1,
    }
}

/// Whether the message pages are to be Servo's: asked for (the setting, or `MDMAIL_WEBVIEW`, read
/// once a run) and the engine has not failed or timed out.
pub fn wanted() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        asked(
            std::env::var("MDMAIL_WEBVIEW").ok().as_deref(),
            crate::settings::int_pref(ENGINE_KEY, 0),
        )
    }) && !init_gate().is_failed()
        && STOPPED.lock().unwrap().is_none()
}

/// A Servo page crashed or timed out: the message pages are the system engine's for the rest of
/// the run (the plan's step 7). True the first time.
pub fn stopped(why: &str) -> bool {
    let mut s = STOPPED.lock().unwrap();
    if s.is_some() {
        return false;
    }
    *s = Some(if why.is_empty() {
        "a page crashed".into()
    } else {
        why.to_string()
    });
    true
}

/// The newest copied premultiplied BGRA frame of view `handle`, if one has been painted.
pub fn frame_of(handle: u64) -> Option<Arc<FrameBuf>> {
    let InitCheck::Ready(client) = begin_engine_init_if_started() else {
        return None;
    };
    let frame = client.worker.frames.lock().unwrap().get(&handle).and_then(|slot| slot.frame.clone());
    frame
}

/// The longest post the shell's bridge takes (as WebKitGTK's, `linux.rs`).
const POST_LIMIT: usize = 1024 * 1024;

/// A post of the page as the shell's own: what follows the shell's token, or None (a message's
/// own script cannot post as the shell; nor can anything past the size limit).
pub fn shell_post<'a>(m: &'a str, token: &str) -> Option<&'a str> {
    if token.is_empty() {
        return None;
    }
    m.strip_prefix(token).filter(|b| b.len() <= POST_LIMIT)
}

/// What a Servo view must do when the next message's remote-content policy is `want_allow`
/// given whether the view's current document already has remote access (`current_open`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteTransition {
    /// Policy matches the current document (or both stay blocked); no reload needed.
    Keep,
    /// Closing remote access (`true -> false`): tighten the current document's gate in place.
    Tighten,
    /// Opening remote access (`false -> true`): must reload into a fresh Servo `WebView` + `Page`
    /// with a fresh shell token so any still-alive blocked iframe can never ride on the newly
    /// opened gate (SL-03 / SM-03).
    ReloadFreshWebView,
}

pub fn remote_transition(current_open: bool, want_allow: bool) -> RemoteTransition {
    match (current_open, want_allow) {
        (false, false) | (true, true) => RemoteTransition::Keep,
        (true, false) => RemoteTransition::Tighten,
        (false, true) => RemoteTransition::ReloadFreshWebView,
    }
}

/// One mouse event of the window's (`layer_input`) as Servo takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    /// `POINTER_*` with its `BUTTON_*`.
    Pointer { kind: u32, button: u32 },
    /// Device px; positive `dy` shows what is above, positive `dx` what is to the left.
    Wheel { dx: f64, dy: f64 },
}

/// The window's mouse event (`kind`, with `data` the wheel's in `WHEEL_DELTA` a notch, signed
/// as WebView2 takes it) for a page at `scale`: a notch moves the page as far as the window's
/// own lists move ([`mdshared_ui::host::WHEEL_LINE`] logical px).
pub fn mouse(kind: super::layer_input::MouseKind, data: u32, scale: f32) -> Mouse {
    use super::layer_input::{Btn, MouseKind};
    let button = |b: Btn| match b {
        Btn::Left => abi::BUTTON_LEFT,
        Btn::Right => abi::BUTTON_RIGHT,
        Btn::Middle => abi::BUTTON_MIDDLE,
        Btn::X1 => abi::BUTTON_BACK,
        Btn::X2 => abi::BUTTON_FORWARD,
    };
    let px = |d: u32| {
        f64::from(d as i32) / 120.0 * f64::from(mdshared_ui::host::WHEEL_LINE) * f64::from(scale)
    };
    match kind {
        MouseKind::Move => Mouse::Pointer {
            kind: abi::POINTER_MOVE,
            button: abi::BUTTON_LEFT,
        },
        MouseKind::Leave => Mouse::Pointer {
            kind: abi::POINTER_LEAVE,
            button: abi::BUTTON_LEFT,
        },
        // Servo counts a double click itself, from the presses' times and places
        MouseKind::Down(b) | MouseKind::Double(b) => Mouse::Pointer {
            kind: abi::POINTER_DOWN,
            button: button(b),
        },
        MouseKind::Up(b) => Mouse::Pointer {
            kind: abi::POINTER_UP,
            button: button(b),
        },
        // WebView2's wheel: positive scrolls up; its horizontal wheel: positive scrolls right
        MouseKind::Wheel => Mouse::Wheel {
            dx: 0.0,
            dy: px(data),
        },
        MouseKind::HWheel => Mouse::Wheel {
            dx: -px(data),
            dy: 0.0,
        },
    }
}

/// The keys held with a mouse event (`layer_input`'s `MK_` flags) as Servo's modifiers.
pub fn mouse_mods(keys: u32) -> u32 {
    use super::layer_input::{MK_CONTROL, MK_SHIFT};
    (if keys & MK_SHIFT != 0 {
        abi::MOD_SHIFT
    } else {
        0
    }) | (if keys & MK_CONTROL != 0 {
        abi::MOD_CONTROL
    } else {
        0
    })
}

/// A key the window got (by its name and the text it typed), as Servo takes it: its DOM key
/// value and code. None for a key with neither (a modifier alone).
pub fn dom_key(
    name: Option<&mdshared_ui::keys::KeyName>,
    text: Option<&str>,
) -> Option<(String, String)> {
    use mdshared_ui::keys::KeyName as K;
    let named = |key: &str, code: &str| Some((key.to_owned(), code.to_owned()));
    // the text typed, when it is text (Ctrl with a letter types a control character)
    let typed = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
    match name {
        Some(K::Tab) => named("Tab", "Tab"),
        Some(K::Escape) => named("Escape", "Escape"),
        Some(K::Enter) => named("Enter", "Enter"),
        Some(K::Space) => named(" ", "Space"),
        Some(K::Backspace) => named("Backspace", "Backspace"),
        Some(K::Delete) => named("Delete", "Delete"),
        Some(K::Home) => named("Home", "Home"),
        Some(K::End) => named("End", "End"),
        Some(K::PageUp) => named("PageUp", "PageUp"),
        Some(K::PageDown) => named("PageDown", "PageDown"),
        Some(K::Up) => named("ArrowUp", "ArrowUp"),
        Some(K::Down) => named("ArrowDown", "ArrowDown"),
        Some(K::Left) => named("ArrowLeft", "ArrowLeft"),
        Some(K::Right) => named("ArrowRight", "ArrowRight"),
        Some(K::F(n)) => Some((format!("F{n}"), format!("F{n}"))),
        Some(K::Char(c)) => {
            let code = if c.is_ascii_alphabetic() {
                format!("Key{}", c.to_ascii_uppercase())
            } else if c.is_ascii_digit() {
                format!("Digit{c}")
            } else {
                "Unidentified".into()
            };
            Some((typed.map_or_else(|| c.to_string(), str::to_owned), code))
        }
        None => typed.map(|t| (t.to_owned(), "Unidentified".to_owned())),
    }
}

/// The window's modifiers as Servo's (the primary one is Command on a Mac).
pub fn key_mods(m: mdshared_ui::keys::Mods) -> u32 {
    let primary = if mdshared_ui::keys::MAC {
        abi::MOD_META
    } else {
        abi::MOD_CONTROL
    };
    (if m.ctrl { primary } else { 0 })
        | (if m.shift { abi::MOD_SHIFT } else { 0 })
        | (if m.alt { abi::MOD_ALT } else { 0 })
        | (if m.control { abi::MOD_CONTROL } else { 0 })
}

/// How a key press received while a Servo page holds the keyboard is handled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServoKeyAction {
    /// An app accelerator (`Ctrl/Cmd+F`, `Ctrl+K`, `Escape`, `F6`, `Shift+F10`, ...):
    /// route back to the app as `WebEvent::Key` instead of forwarding to the page.
    Accelerator {
        name: mdshared_ui::keys::KeyName,
        mods: mdshared_ui::keys::Mods,
        repeat: bool,
    },
    /// Copy selection (`Ctrl/Cmd+C` or `Ctrl/Cmd+X`; a reader page is read-only).
    Copy,
    /// Forward to Servo (`dom_key` -> `View::press`); the page's shell may handle it or
    /// post a single-key shortcut back via IPC as `WebEvent::Key`.
    Page,
}

/// Classifies a window key press while a Servo page has keyboard focus.
pub fn classify_key(key: &mdshared_ui::host::KeyPress) -> ServoKeyAction {
    if let Some((name, mods)) = key.name.as_ref().and_then(|n| super::accel_of(n, key.mods)) {
        return ServoKeyAction::Accelerator {
            name,
            mods,
            repeat: key.repeat,
        };
    }
    let m = key.mods;
    let copy = m.ctrl
        && !m.shift
        && !m.alt
        && matches!(key.name, Some(mdshared_ui::keys::KeyName::Char('c' | 'x')));
    if copy {
        ServoKeyAction::Copy
    } else {
        ServoKeyAction::Page
    }
}

/// The text selected in the page: in the shell's document, else in a message's frame.
pub const SELECTION_JS: &str = "(function(){try{var s=String(getSelection());if(s)return s;var fs=document.querySelectorAll('iframe');for(var i=0;i<fs.length;i++){try{var t=String(fs[i].contentWindow.getSelection());if(t)return t}catch(e){}}}catch(e){}return ''})()";

/// Reason why [`View::new`] did not return a Servo view right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartError {
    /// The Servo engine is still initializing off the UI thread; keep using the system reader
    /// until `Shell::servo_init_ready` fires.
    Starting,
    /// Initialization failed or timed out; stay on the system reader.
    Failed(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Starting => f.write_str("Servo engine is initializing"),
            Self::Failed(e) => f.write_str(e),
        }
    }
}

/// One page of the engine. Dropped, the page goes.
pub struct View {
    handle: u64,
    client: EngineClient,
    serial: Cell<u64>,
    /// The view's width, height (device px) and scale.
    size: Cell<(f32, f32, f32)>,
    /// The buttons held in the page, and where each went down ([`held_point`]).
    down: RefCell<Vec<(u32, (f32, f32))>>,
}

/// Where a pointer event of a button held in the page goes when the pointer has left the view
/// (a scrollbar or a selection dragged past the edge): Servo drops a point outside the page, the
/// button-up included, so it goes to the nearest point inside. A button-up there stays further
/// from the press than Servo's click distance, so it is no click, as outside the view; that of a
/// press called off ([`super::layer_input::AWAY`]) too, or Servo would hold the button on.
/// (The click distance is 10 times the scale in CSS px, so the scale counts twice here.)
fn held_point(at: (f32, f32), down: (f32, f32), (w, h, scale): (f32, f32, f32), up: bool) -> (f32, f32) {
    if within(at, (w, h)) { return at; }
    let (x, y) = (at.0.min(w - 1.0).max(0.0), at.1.min(h - 1.0).max(0.0));
    let clear = (10.0 * scale + 2.0) * scale;
    if up && (x - down.0).hypot(y - down.1) < clear {
        return (if down.0 + clear < w { down.0 + clear } else { (down.0 - clear).max(0.0) }, y);
    }
    (x, y)
}

fn within(at: (f32, f32), (w, h): (f32, f32)) -> bool {
    at.0 >= 0.0 && at.1 >= 0.0 && at.0 < w && at.1 < h
}

impl View {
    /// Queues a new view of `width` x `height` device px at `scale` on the `"servo-engine"`
    /// worker thread, telling `on` what happens in it. Never blocks the UI thread: if the engine
    /// has not finished initializing off-thread yet, kicks off initialization and returns
    /// [`StartError::Starting`] so the caller stays on the system reader until ready.
    pub fn new(
        width: u32,
        height: u32,
        scale: f32,
        on: impl Fn(Event<'_>) + 'static,
    ) -> Result<View, StartError> {
        let client = match begin_engine_init() {
            InitCheck::Ready(client) => client,
            InitCheck::Starting => return Err(StartError::Starting),
            InitCheck::Failed(e) => return Err(StartError::Failed(e)),
        };
        Ok(Self::from_client(client, width, height, scale, on))
    }

    fn from_client(
        client: EngineClient,
        width: u32,
        height: u32,
        scale: f32,
        on: impl Fn(Event<'_>) + 'static,
    ) -> View {
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        HANDLERS.with(|h| h.borrow_mut().insert(handle, Rc::new(on)));
        client.worker.send(Cmd::ViewNew {
            handle,
            width,
            height,
            scale,
        });
        View {
            handle,
            client,
            serial: Cell::new(0),
            size: Cell::new((width as f32, height as f32, scale)),
            down: RefCell::default(),
        }
    }

    pub fn id(&self) -> u64 {
        self.handle
    }

    /// Shows `html` as the whole page; answers the load's number ([`Event::Loaded`]).
    pub fn load(&self, html: &str) -> u64 {
        let next = self.serial.get() + 1;
        self.serial.set(next);
        self.client.worker.send(Cmd::Load {
            handle: self.handle,
            html: html.to_owned(),
        });
        next
    }

    /// Whether the page may fetch remote (http, https) resources.
    pub fn set_remote(&self, allow: bool) {
        self.client.worker.send(Cmd::SetRemote {
            handle: self.handle,
            allow,
        });
    }

    /// Runs `js` in the page; a nonzero `token` brings its result back ([`Event::Script`]).
    pub fn script(&self, js: &str, token: u64) {
        self.client.worker.send(Cmd::Script {
            handle: self.handle,
            js: js.to_owned(),
            token,
        });
    }

    pub fn resize(&self, width: u32, height: u32, scale: f32) {
        self.size.set((width as f32, height as f32, scale));
        self.client.worker.send(Cmd::Resize {
            handle: self.handle,
            width,
            height,
            scale,
        });
    }

    /// The newest frame: premultiplied BGRA.
    pub fn frame(&self) -> Option<Arc<FrameBuf>> {
        frame_of(self.handle)
    }

    /// One of the window's mouse events ([`mouse`]) at device px from the page's corner.
    pub fn mouse(&self, m: Mouse, at: (f32, f32), mods: u32) {
        match m {
            Mouse::Pointer { kind, button } => {
                let mut down = self.down.borrow_mut();
                let up = kind == abi::POINTER_UP;
                let (w, h, _) = self.size.get();
                let inside = within(at, (w, h));
                // another button pressed outside during a drag is not the page's, nor its release
                if kind == abi::POINTER_DOWN {
                    if !inside && !down.is_empty() { return; }
                    down.retain(|(b, _)| *b != button);
                    down.push((button, at));
                }
                if up && !down.iter().any(|(b, _)| *b == button) { return; }
                // a drag goes on outside the window: the page hears of the leave after it
                if kind == abi::POINTER_LEAVE && !down.is_empty() { return; }
                let held = down.iter().find(|(b, _)| !up || *b == button).map(|(_, p)| *p);
                if up { down.retain(|(b, _)| *b != button); }
                let to = held.map_or(at, |p| held_point(at, p, self.size.get(), up));
                self.pointer(kind, to, button, mods);
                // let go outside the view, the pointer is over nothing in it
                if up && down.is_empty() && !inside {
                    self.pointer(abi::POINTER_LEAVE, at, button, mods);
                }
            }
            Mouse::Wheel { dx, dy } => self.wheel((dx, dy), abi::WHEEL_PIXELS, at, mods),
        }
    }

    /// A pointer event at device px from the page's corner.
    pub fn pointer(&self, kind: u32, (x, y): (f32, f32), button: u32, mods: u32) {
        self.client.worker.send(Cmd::Pointer {
            handle: self.handle,
            kind,
            x,
            y,
            button,
            mods,
        });
    }

    /// A wheel turn at device px; positive `dy` shows what is above.
    pub fn wheel(&self, (dx, dy): (f64, f64), unit: u32, (x, y): (f32, f32), mods: u32) {
        self.client.worker.send(Cmd::Wheel {
            handle: self.handle,
            dx,
            dy,
            unit,
            x,
            y,
            mods,
        });
    }

    /// A key by its DOM key value and code.
    pub fn key(&self, down: bool, key: &str, code: &str, mods: u32, repeat: bool) {
        self.client.worker.send(Cmd::Key {
            handle: self.handle,
            down,
            key: key.to_owned(),
            code: code.to_owned(),
            mods,
            repeat,
        });
    }

    /// A key pressed and let go (the window hears only the press), by its DOM key and code.
    pub fn press(&self, key: &str, code: &str, mods: u32, repeat: bool) {
        self.key(true, key, code, mods, repeat);
        self.key(false, key, code, mods, false);
    }

    pub fn focus(&self, focused: bool) {
        self.client.worker.send(Cmd::Focus {
            handle: self.handle,
            focused,
        });
    }

    pub fn set_visible(&self, visible: bool) {
        self.client.worker.send(Cmd::SetVisible {
            handle: self.handle,
            visible,
        });
    }
}

impl Drop for View {
    fn drop(&mut self) {
        HANDLERS.with(|h| h.borrow_mut().remove(&self.handle));
        self.client.worker.send(Cmd::ViewDrop {
            handle: self.handle,
        });
    }
}

/// The toolkit's cursor for Servo's number (abi.rs, Servo's own order).
pub fn cursor(n: i64) -> mdshared_ui::cursor::Cursor {
    use mdshared_ui::cursor::Cursor;
    match n {
        abi::CURSOR_POINTER => Cursor::Hand,
        abi::CURSOR_TEXT => Cursor::Text,
        _ => Cursor::Default,
    }
}

/// A message page as Servo is given it: when its policy lets no remote content in, the remote
/// sources in its markup are moved aside first, so Servo's speculative parser (which fetches
/// before the policy is read) finds none ([`crate::mailview::quiet_remote`]). The view's own
/// switch refuses the rest ([`View::set_remote`]).
pub fn page(html: &str) -> (Cow<'_, str>, bool) {
    let remote = crate::mailview::page_allows_remote(html);
    let page = if remote {
        Cow::Borrowed(html)
    } else {
        crate::mailview::quiet_remote(html)
    };
    (Cow::Owned(centred(&page)), remote)
}

/// What Chromium and WebKit do and Servo does not: `<td align=center>` centres the blocks in the
/// cell too (a nested table), not only its text. The rule has no weight (`:where`), so any rule
/// of the message's own wins, as over the other engines' hint.
const CENTRING: &str = r#"<style>:where(td[align="center" i],th[align="center" i]){text-align:-webkit-center}</style>"#;

/// `html` with [`CENTRING`] first, after a leading doctype (so the page keeps its mode).
fn centred(html: &str) -> String {
    let start = html.len() - html.trim_start().len();
    let rest = &html[start..];
    let at = if rest
        .get(..9)
        .is_some_and(|d| d.eq_ignore_ascii_case("<!doctype"))
    {
        rest.find('>').map_or(html.len(), |e| start + e + 1)
    } else {
        0
    };
    format!("{}{CENTRING}{}", &html[..at], &html[at..])
}

/// A fresh token for the shell's posts (hex, 32 digits).
pub fn token() -> Result<String, String> {
    let mut t = [0u8; 16];
    getrandom::fill(&mut t).map_err(|e| e.to_string())?;
    Ok(t.iter().map(|b| format!("{b:02x}")).collect())
}

/// A cell the tests use to count wakes and spins by hand.
#[cfg(test)]
pub(crate) fn spin_by_hand() {
    WAKE_BY_HOP.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::webview::layer_input::{Btn, MouseKind};
    use std::sync::mpsc;

    #[test]
    fn queued_hide_and_replacement_reject_late_readback() {
        let mut slot = FrameSlot::default();
        let frame = Arc::new(FrameBuf { pixels: vec![0; 4], width: 1, height: 1, stride: 4 });
        slot.publish(frame.clone());
        slot.invalidate();
        slot.invalidate();
        assert!(slot.frame.is_none());
        slot.pending -= 1;
        slot.publish(frame.clone());
        assert!(slot.frame.is_none());
        slot.pending -= 1;
        slot.publish(frame);
        assert!(slot.frame.is_some());
    }

    /// Spins until `until` holds or the time runs out.
    fn spin_until(limit: Duration, mut until: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while !until() {
            if start.elapsed() > limit {
                return false;
            }
            spin();
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }

    /// SL-02/SM-02: a deliberately stalled initializer (e.g. hung dlopen / engine start) must
    /// never block the caller, must keep the system reader while starting, must trip the init
    /// watchdog independently of any shell-ready timer, and must ignore late completion once
    /// timed out.
    #[test]
    fn stalled_engine_initializer_times_out_off_the_ui_thread() {
        let gate: BoundedInit<u32> = BoundedInit::new();
        let (unblock_tx, unblock_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<InitOutcome>();
        let t0 = Instant::now();

        let first = gate.begin(
            Duration::from_millis(80),
            move |_cancelled| {
                // Deliberately stall until the test releases us well after the timeout.
                let _ = unblock_rx.recv();
                Ok(42)
            },
            move |outcome| {
                let _ = done_tx.send(outcome);
            },
        );
        assert_eq!(
            first,
            InitCheck::Starting,
            "begin() must return immediately without blocking"
        );
        assert!(
            t0.elapsed() < Duration::from_millis(50),
            "UI thread must not wait for init"
        );
        assert_eq!(gate.status(false), "starting");
        // Subsequent checks while still starting also stay non-blocking (keep system reader).
        assert_eq!(
            gate.begin(Duration::from_millis(80), |_| Ok(99), |_| {}),
            InitCheck::Starting
        );

        let outcome = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watchdog fires");
        assert!(
            matches!(outcome, InitOutcome::TimedOut(ref why) if why.contains("initialize")),
            "expected TimedOut, got {outcome:?}"
        );
        assert!(gate.is_failed());
        assert!(!gate.is_ready());
        assert!(gate.status(false).starts_with("stopped:"));

        // Releasing the stalled initializer later must not overwrite the timed-out state or emit
        // a second outcome.
        let _ = unblock_tx.send(());
        std::thread::sleep(Duration::from_millis(30));
        assert!(gate.is_failed());
        assert!(!gate.is_ready());
        assert!(
            done_rx.try_recv().is_err(),
            "late initializer must not fire on_done again"
        );
    }

    /// SL-02/SM-02: a missing shell-ready (`"shell"`) event trips the shell watchdog separately
    /// from engine initialization, while a timely `"shell"` post or view drop cancels it cleanly.
    #[test]
    fn missing_shell_ready_event_times_out_separately_from_engine_init() {
        // 1. Engine init itself succeeds quickly off-thread.
        let gate: BoundedInit<&'static str> = BoundedInit::new();
        let (init_tx, init_rx) = mpsc::channel();
        assert_eq!(
            gate.begin(
                Duration::from_secs(2),
                |_| Ok("engine-ok"),
                move |o| {
                    let _ = init_tx.send(o);
                }
            ),
            InitCheck::Starting
        );
        assert_eq!(
            init_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            InitOutcome::Ready
        );
        assert_eq!(
            gate.begin(Duration::from_secs(2), |_| Err("unused".into()), |_| {}),
            InitCheck::Ready("engine-ok")
        );

        // 2. Shell watchdog with no `"shell"` post fires promptly.
        let (shell_tx, shell_rx) = mpsc::channel();
        let _watchdog = ShellWatchdog::start(Duration::from_millis(60), move || {
            let _ = shell_tx.send("shell-timeout");
        });
        assert_eq!(
            shell_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "shell-timeout"
        );

        // 3. Marking ready cancels the shell watchdog before it can fire.
        let (ok_tx, ok_rx) = mpsc::channel();
        let ready_watchdog = ShellWatchdog::start(Duration::from_millis(60), move || {
            let _ = ok_tx.send("should-not-fire");
        });
        ready_watchdog.mark_ready();
        assert!(ok_rx.recv_timeout(Duration::from_millis(120)).is_err());

        // 4. Dropping the view cancels the shell watchdog before it can fire.
        let (drop_tx, drop_rx) = mpsc::channel();
        let dropped = ShellWatchdog::start(Duration::from_millis(60), move || {
            let _ = drop_tx.send("should-not-fire");
        });
        drop(dropped);
        assert!(drop_rx.recv_timeout(Duration::from_millis(120)).is_err());
    }

    /// SL-03/SM-03: remote-content transition policy never opens a blocked document's gate in
    /// place; blocked -> allowed always requires reloading into a fresh Servo WebView.
    #[test]
    fn remote_transition_reloads_on_blocked_to_allowed() {
        assert_eq!(remote_transition(false, false), RemoteTransition::Keep);
        assert_eq!(
            remote_transition(false, true),
            RemoteTransition::ReloadFreshWebView
        );
        assert_eq!(remote_transition(true, true), RemoteTransition::Keep);
        assert_eq!(remote_transition(true, false), RemoteTransition::Tighten);
    }

    /// SL-13/SM-11: `WakeQueue` protects its wake bit under the condvar's mutex, so a wake
    /// sent before or concurrently with `take_blocking` is never lost.
    #[test]
    fn wake_queue_never_loses_a_wake() {
        use std::sync::Barrier;

        let q = Arc::new(WakeQueue::<u32>::new());
        let cancelled = Arc::new(AtomicBool::new(false));

        // 1. Pre-pending wake before waiting returns immediately and resets the bit.
        q.wake();
        let (cmds, woken) = q.take_blocking(&cancelled).expect("pending wake delivered");
        assert!(cmds.is_empty() && woken);

        // 2. Concurrent barrier stress: producer wakes right as consumer enters wait.
        const ROUNDS: usize = 200;
        let barrier = Arc::new(Barrier::new(2));
        let (done_tx, done_rx) = mpsc::channel();
        let q_prod = q.clone();
        let b_prod = barrier.clone();
        let producer = std::thread::spawn(move || {
            for _ in 0..ROUNDS {
                b_prod.wait();
                q_prod.wake();
            }
        });
        let q_cons = q.clone();
        let c_cons = cancelled.clone();
        let b_cons = barrier.clone();
        let consumer = std::thread::spawn(move || {
            for _ in 0..ROUNDS {
                b_cons.wait();
                let (_, woken) = q_cons
                    .take_blocking(&c_cons)
                    .expect("wake must not be lost");
                assert!(woken);
            }
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("lost wake detected: consumer hung waiting for condvar");
        producer.join().unwrap();
        consumer.join().unwrap();
    }

    /// SL-14/SM-12: ABI v3 rejects older v1/v2 engine libraries before starting Servo or creating
    /// any views.
    #[test]
    fn abi_version_rejects_older_engine_libraries() {
        assert_eq!(abi::ABI_VERSION, 3);
        for old in [1, 2] {
            let err = validate_abi_table(old, Some(old))
                .expect_err("older library must be rejected");
            assert!(
                err.contains(&format!("engine interface {old}")) && err.contains("3"),
                "{err}"
            );
        }
        assert!(
            validate_abi_table(3, Some(2)).is_err(),
            "mismatched table version rejected"
        );
        assert!(validate_abi_table(3, None).is_err(), "null table rejected");
        assert!(
            validate_abi_table(3, Some(3)).is_ok(),
            "matching v3 table accepted"
        );

        // Through BoundedInit, a rejected older engine fails before creating any view.
        let gate: BoundedInit<u32> = BoundedInit::new();
        let (tx, rx) = mpsc::channel();
        let _ = gate.begin(
            Duration::from_secs(2),
            |_| validate_abi_table(2, Some(2)).map(|()| 1),
            move |outcome| {
                let _ = tx.send(outcome);
            },
        );
        let outcome = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            matches!(outcome, InitOutcome::Failed(ref e) if e.contains("engine interface 2")),
            "expected Failed for v2 library, got {outcome:?}"
        );
        assert!(gate.is_failed());
        assert!(!gate.is_ready());
    }

    #[test]
    fn wake_queue_close_wakes_blocked_worker_and_stops_loop() {
        let q = Arc::new(WakeQueue::<u32>::new());
        let cancelled = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let (exited_tx, exited_rx) = mpsc::channel();
        let q_worker = q.clone();
        let c_worker = cancelled.clone();
        let handle = std::thread::spawn(move || {
            let _ = started_tx.send(());
            let res = q_worker.take_blocking(&c_worker);
            let _ = exited_tx.send(res.is_none());
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        q.close();
        assert!(
            exited_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("closed queue wakes blocked worker")
        );
        handle.join().unwrap();
        // Further pushes or wakes after close are ignored.
        q.push(1);
        q.wake();
        assert!(q.take_blocking(&cancelled).is_none());
    }

    #[test]
    fn bounded_init_cancel_aborts_in_flight_init() {
        let gate: BoundedInit<u32> = BoundedInit::new();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let saw_cancelled = Arc::new(AtomicBool::new(false));
        let saw_clone = saw_cancelled.clone();

        assert_eq!(
            gate.begin(
                Duration::from_secs(10),
                move |cancelled| {
                    let _ = started_tx.send(());
                    let _ = release_rx.recv();
                    saw_clone.store(cancelled.load(Ordering::Acquire), Ordering::Release);
                    Ok(7)
                },
                move |outcome| {
                    let _ = done_tx.send(outcome);
                },
            ),
            InitCheck::Starting
        );
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        gate.cancel("shutting down");
        assert!(gate.is_failed());
        assert!(!gate.is_ready());
        let _ = release_tx.send(());
        std::thread::sleep(Duration::from_millis(30));
        assert!(saw_cancelled.load(Ordering::Acquire));
        assert!(
            done_rx.try_recv().is_err(),
            "cancelled init must not fire on_done"
        );
    }

    #[test]
    fn shutdown_wait_is_bounded_on_stalled_worker_and_prompt_when_done() {
        // 1. A stalled worker never hangs shutdown past the timeout.
        let stalled = Arc::new((Mutex::new(false), Condvar::new()));
        let t0 = Instant::now();
        assert!(!wait_for_done(&stalled, Duration::from_millis(60)));
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "bounded wait took {:?}",
            t0.elapsed()
        );

        // 2. A worker that drops its DoneGuard wakes the waiter promptly.
        let active = Arc::new((Mutex::new(false), Condvar::new()));
        let active_worker = active.clone();
        let t1 = Instant::now();
        let handle = std::thread::spawn(move || {
            let _guard = DoneGuard(active_worker);
            std::thread::sleep(Duration::from_millis(20));
        });
        assert!(wait_for_done(&active, Duration::from_secs(2)));
        assert!(
            t1.elapsed() < Duration::from_secs(1),
            "prompt wakeup took {:?}",
            t1.elapsed()
        );
        handle.join().unwrap();
    }

    /// SL-15/SM-10: replacing a shell watchdog for a rotated-token reload cancels the old
    /// generation's watchdog while bounding the new reload generation independently.
    #[test]
    fn rearmed_shell_watchdog_cancels_previous_generation_and_bounds_reload() {
        let (tx, rx) = mpsc::channel::<u64>();
        let tx1 = tx.clone();
        let slot: RefCell<Option<ShellWatchdog>> = RefCell::new(Some(ShellWatchdog::start(
            Duration::from_millis(60),
            move || {
                let _ = tx1.send(1);
            },
        )));
        // Reload replaces gen 1 with gen 2 before gen 1 can expire.
        let tx2 = tx.clone();
        *slot.borrow_mut() = Some(ShellWatchdog::start(Duration::from_millis(80), move || {
            let _ = tx2.send(2);
        }));
        let fired = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("gen 2 watchdog fires");
        assert_eq!(
            fired, 2,
            "gen 1 watchdog must be cancelled when gen 2 is armed"
        );
        assert!(
            rx.recv_timeout(Duration::from_millis(80)).is_err(),
            "only gen 2 should have fired"
        );
    }

    /// The reader's own shell in Servo: it starts, shows a message in its frame, measures and
    /// reveals it, as the system engines do. Needs the engine library built
    /// (`cd engines/servo && cargo build --release`) and named by `MDMAIL_SERVO_LIBRARY`; without
    /// it the test says so and passes.
    #[test]
    fn the_shell_runs_in_servo() {
        if std::env::var_os("MDMAIL_SERVO_LIBRARY").is_none() {
            eprintln!("skipped: MDMAIL_SERVO_LIBRARY names no Servo engine library");
            return;
        }
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            // SAFETY: set before Servo starts, on the only thread that reads it now
            unsafe { std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir()) };
        }
        struct EngineShutdownGuard;
        impl Drop for EngineShutdownGuard {
            fn drop(&mut self) {
                let stopped = shutdown();
                if !std::thread::panicking() {
                    assert!(stopped, "Servo engine did not shut down cleanly within timeout");
                }
            }
        }
        let _shutdown = EngineShutdownGuard;

        spin_by_hand();
        let _ = begin_engine_init();
        let _ = init_gate()
            .wait(Duration::from_secs(30))
            .expect("the engine starts");
        let token = token().unwrap();
        let nonce = token.clone();
        let heard: Rc<RefCell<Vec<String>>> = Rc::default();
        let other: Rc<RefCell<Vec<String>>> = Rc::default();
        let (h, o, t) = (heard.clone(), other.clone(), token.clone());
        let view = View::new(800, 600, 1.0, move |ev| match ev {
            Event::Message(m) => match m.strip_prefix(&t) {
                Some(m) => h.borrow_mut().push(m.to_owned()),
                None => o.borrow_mut().push(m.to_owned()),
            },
            Event::Crashed(r) => o.borrow_mut().push(format!("crashed {r}")),
            Event::Console(c) => o.borrow_mut().push(format!("console {c}")),
            Event::Loaded(n) => o.borrow_mut().push(format!("loaded {n}")),
            Event::Script(n, r) => o.borrow_mut().push(format!("script {n} {r}")),
            _ => {}
        })
        .expect("the engine starts");
        view.load(&crate::mailview::servo_shell_html(&token, true));
        assert!(
            spin_until(Duration::from_secs(30), || heard
                .borrow()
                .iter()
                .any(|m| m == "shell")),
            "the shell says it is up: {:?} {:?}",
            heard.borrow(),
            other.borrow()
        );

        // a message page as the reader builds it, remote content blocked by its policy
        let mail = "<!doctype html><html><head><meta charset=utf-8><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:; script-src 'none'\"></head>\
<body><p style=\"font-size:40px;color:#000\">Hello from Servo</p><img src=\"https://example.com/x.png\"></body></html>";
        let (shown, remote) = page(mail);
        assert!(!remote);
        assert!(
            !shown.contains(" src=\"https://example.com")
                && shown.contains("data-blocked-src=\"https://example.com"),
            "remote sources are moved aside before Servo sees them"
        );
        view.set_remote(remote);
        let js = format!(
            "window.__bb.show(1,{},{},{},[])",
            serde_json::Value::from(shown.as_ref()),
            serde_json::Value::from("#ffffff"),
            serde_json::Value::from(crate::mailview::mail_sandbox(false))
        );
        view.script(&js, 0);
        assert!(
            spin_until(Duration::from_secs(30), || heard
                .borrow()
                .iter()
                .any(|m| m.starts_with("ready:1:"))),
            "the message lays out: {:?} {:?}",
            heard.borrow(),
            other.borrow()
        );
        view.script("window.__bb.reveal(1,false)", 0);
        assert!(
            spin_until(Duration::from_secs(30), || heard
                .borrow()
                .iter()
                .any(|m| m == "revealed:1")),
            "and shows: {:?}",
            heard.borrow()
        );
        assert!(
            heard.borrow().iter().any(|m| m.starts_with("height:1:")),
            "the shell measures it: {:?}",
            heard.borrow()
        );
        assert!(
            other
                .borrow()
                .iter()
                .all(|m| !m.starts_with("crashed") && m.contains(' ')),
            "nothing posts without the token: {:?}",
            other.borrow()
        );

        // the frame shows the message: dark text on the white page (once Servo has painted the
        // reveal, which a busy machine takes a while for)
        let dark = || {
            view.frame().map_or(0, |f| {
                f.pixels
                    .as_chunks::<4>().0.iter()
                    .filter(|p| p[0] < 100 && p[1] < 100 && p[2] < 100)
                    .count()
            })
        };
        spin_until(Duration::from_secs(20), || dark() > 200);
        let dark = dark();
        assert!(dark > 200, "the text is drawn ({dark} dark pixels)");

        // a drag across the text selects it, and the window reads the selection for a copy
        let picked: Rc<RefCell<Vec<(u64, String)>>> = Rc::default();
        {
            // the scripts' results come to the view's handler: watch them from here on
            let p = picked.clone();
            let h = HANDLERS
                .with(|h| h.borrow().get(&view.id()).cloned())
                .unwrap();
            HANDLERS.with(|hs| {
                hs.borrow_mut().insert(
                    view.id(),
                    Rc::new(move |ev: Event<'_>| {
                        if let Event::Script(n, v) = ev {
                            p.borrow_mut().push((n, v.to_owned()));
                        }
                        h(ev);
                    }),
                )
            });
        }
        let read = |js: &str, token: u64| -> String {
            view.script(js, token);
            assert!(
                spin_until(Duration::from_secs(10), || picked
                    .borrow()
                    .iter()
                    .any(|(n, _)| *n == token)),
                "the selection is read"
            );
            let v = picked
                .borrow()
                .iter()
                .find(|(n, _)| *n == token)
                .map(|(_, v)| v.clone())
                .unwrap();
            v
        };
        let selected = |token| serde_json::from_str::<String>(&read(SELECTION_JS, token)).expect("selection string");
        assert_eq!(selected(1), "", "nothing is selected yet");

        // A reveal and a paint are not input acknowledgements. The worker drains
        // commands in batches and Servo can coalesce moves. Observe actual events
        // in the current document before sending the next phase of one real drag.
        // The script only observes, it never sets the selection or dispatches input.
        let mut token = 2;
        let rect = read(r#"(()=>{
            const f=window.__bb.cur(), d=f.contentDocument;
            const frame=f.getBoundingClientRect(), line=d.querySelector('p').getBoundingClientRect();
            const state=window.__dragProbe={over:false,down:false,x:-1};
            d.addEventListener('mousemove', e=>{
                state.over=true;
                if(state.down) state.x=e.clientX+frame.left;
            },true);
            d.addEventListener('mousedown', ()=>{state.down=true},true);
            return [frame.left+line.left,frame.top+line.top,frame.left+line.right,frame.top+line.bottom];
        })()"#, token);
        let [x0, y0, x1, y1]: [f32; 4] = serde_json::from_str(&rect).expect("message paragraph bounds");
        let mid = (y0 + y1) / 2.0;
        // Ignore ink outside the line (including a blocked image or a scrollbar).
        let (mut left, mut right) = (u32::MAX, 0);
        {
            let f = view.frame().unwrap();
            for y in y0 as u32..(y1.ceil() as u32).min(f.height) {
                for x in x0 as u32..(x1.ceil() as u32).min(f.width) {
                    let p = &f.pixels[(y * f.stride + x * 4) as usize..][..4];
                    if p[0] < 100 && p[1] < 100 && p[2] < 100 && p[3] > 0 {
                        left = left.min(x);
                        right = right.max(x);
                    }
                }
            }
        }
        assert!(left < right, "the message line has ink");
        let mut acknowledged = |js: &str| {
            token += 1;
            read(js, token) == "true"
        };
        let start = left as f32 - 2.0;
        let end = right as f32 + 2.0;
        let mut offset = 0.0;
        assert!(spin_until(Duration::from_secs(10), || {
            offset = 1.0 - offset;
            view.pointer(abi::POINTER_MOVE, (start + offset, mid), abi::BUTTON_LEFT, 0);
            acknowledged("window.__dragProbe.over")
        }), "the message receives pointer motion");
        view.pointer(abi::POINTER_DOWN, (start, mid), abi::BUTTON_LEFT, 0);
        assert!(spin_until(Duration::from_secs(10), || acknowledged("window.__dragProbe.down")),
            "the press reached the message before dragging");
        for i in 1..=10 {
            let x = start + (end - start) * i as f32 / 10.0;
            view.pointer(abi::POINTER_MOVE, (x, mid), abi::BUTTON_LEFT, 0);
            let reached = format!("window.__dragProbe.x >= {}", x - 1.0);
            assert!(spin_until(Duration::from_secs(3), || acknowledged(&reached)),
                "the message received held move {i}");
        }
        view.pointer(abi::POINTER_UP, (end, mid), abi::BUTTON_LEFT, 0);
        let mut got = String::new();
        spin_until(Duration::from_secs(10), || {
            token += 1;
            got = selected(token);
            got.contains("Hello from Servo")
        });
        assert!(
            got.contains("Hello from Servo"),
            "a drag selects the text: {got:?}"
        );
        assert!(spin_until(Duration::from_secs(5), || heard.borrow().iter().any(|m| m == "sel:1:1")),
            "the Servo card reports the selection: {:?}", heard.borrow());
        // Keep the selected owner offscreen while all seven remaining contexts are
        // occupied. A rejected ninth view must not stop the worker or break Copy.
        view.set_visible(false);
        assert!(view.frame().is_none());
        let full = Rc::new(Cell::new(false));
        let mut others = Vec::new();
        for _ in 0..8 {
            let flag = full.clone();
            others.push(View::new(16, 16, 1.0, move |ev| match ev {
                Event::Capacity => flag.set(true),
                Event::Crashed(why) => panic!("capacity reported as crash: {why}"),
                _ => {}
            }).unwrap());
        }
        assert!(spin_until(Duration::from_secs(10), || full.get()));
        token += 1;
        assert_eq!(selected(token), got);
        drop(others);
        view.set_visible(true);
        assert!(spin_until(Duration::from_secs(10), || view.frame().is_some()));
        // a click clears it; Ctrl+A in the message selects the message
        view.pointer(
            abi::POINTER_DOWN,
            (left as f32 + 5.0, mid),
            abi::BUTTON_LEFT,
            0,
        );
        view.pointer(
            abi::POINTER_UP,
            (left as f32 + 5.0, mid),
            abi::BUTTON_LEFT,
            0,
        );
        assert!(
            spin_until(Duration::from_secs(10), || {
                token += 1;
                selected(token).is_empty()
            }),
            "a click clears the selection"
        );
        assert!(spin_until(Duration::from_secs(5), || heard.borrow().iter().any(|m| m == "sel:1:0")),
            "clearing the selection releases the card: {:?}", heard.borrow());
        view.focus(true);
        let (key, code) =
            dom_key(Some(&mdshared_ui::keys::KeyName::Char('a')), Some("\u{1}")).unwrap();
        assert_eq!((key.as_str(), code.as_str()), ("a", "KeyA"));
        view.press(
            &key,
            &code,
            key_mods(mdshared_ui::keys::Mods {
                ctrl: true,
                ..Default::default()
            }),
            false,
        );
        got.clear();
        spin_until(Duration::from_secs(10), || {
            token += 1;
            got = selected(token);
            got.contains("Servo")
        });
        assert!(
            got.contains("Hello from Servo"),
            "Ctrl+A selects the message: {got:?}"
        );

        // a right-click in the message: the body menu's script reports what is under it, for the
        // window's own menu, as from WebView2
        view.pointer(
            abi::POINTER_MOVE,
            (left as f32 + 20.0, mid),
            abi::BUTTON_RIGHT,
            0,
        );
        view.pointer(
            abi::POINTER_DOWN,
            (left as f32 + 20.0, mid),
            abi::BUTTON_RIGHT,
            0,
        );
        view.pointer(
            abi::POINTER_UP,
            (left as f32 + 20.0, mid),
            abi::BUTTON_RIGHT,
            0,
        );
        assert!(
            spin_until(Duration::from_secs(10), || heard
                .borrow()
                .iter()
                .any(|m| m.starts_with("ctx:"))),
            "a right-click reports the menu's hit: {:?} {:?}",
            heard.borrow(),
            other.borrow()
        );
        drop(view);

        // the window's wheel scrolls a page the way it scrolls the window's own lists: a notch
        // down shows what is below
        let results: Rc<RefCell<Vec<(u64, String)>>> = Rc::default();
        let loaded: Rc<RefCell<Vec<u64>>> = Rc::default();
        let (r, l) = (results.clone(), loaded.clone());
        let tall = View::new(400, 300, 1.0, move |ev| match ev {
            Event::Script(n, v) => r.borrow_mut().push((n, v.to_owned())),
            Event::Loaded(n) => l.borrow_mut().push(n),
            _ => {}
        })
        .unwrap();
        let n = tall.load("<!doctype html><body style=\"margin:0\"><div style=\"height:5000px;width:3000px\">tall</div></body>");
        assert!(
            spin_until(Duration::from_secs(30), || loaded.borrow().contains(&n)),
            "the tall page loads"
        );
        assert!(spin_until(Duration::from_secs(10), || tall
            .frame()
            .is_some()));
        let tokens = Cell::new(0u64);
        let scrolled = || {
            tokens.set(tokens.get() + 1);
            let token = tokens.get();
            tall.script("[window.scrollX, window.scrollY]", token);
            assert!(spin_until(Duration::from_secs(10), || results
                .borrow()
                .iter()
                .any(|(n, _)| *n == token)));
            let v = results
                .borrow()
                .iter()
                .find(|(n, _)| *n == token)
                .unwrap()
                .1
                .clone();
            serde_json::from_str::<(f64, f64)>(&v).unwrap_or_else(|_| panic!("a position: {v}"))
        };
        tall.mouse(mouse(MouseKind::Move, 0, 1.0), (100.0, 100.0), 0);
        // one notch down (WebView2's wheel: negative scrolls down)
        tall.mouse(
            mouse(MouseKind::Wheel, (-120i32) as u32, 1.0),
            (100.0, 100.0),
            0,
        );
        let mut at = (0.0, 0.0);
        spin_until(Duration::from_secs(5), || {
            at = scrolled();
            at.1 > 0.0
        });
        assert!(
            at.1 > 0.0 && at.0 == 0.0,
            "a notch down scrolls down: {at:?}"
        );
        // a notch of the horizontal wheel to the right shows what is to the right
        tall.mouse(mouse(MouseKind::HWheel, 120, 1.0), (100.0, 100.0), 0);
        spin_until(Duration::from_secs(5), || {
            at = scrolled();
            at.0 > 0.0
        });
        assert!(at.0 > 0.0, "a notch right scrolls right: {at:?}");
        drop(tall);

        // a message that grows after it showed (a late picture, table or font) says so at once,
        // with no input (Servo checked the shell's own observer before the message laid out)
        let (grew, posted) = grows_after_show(&crate::mailview::servo_shell_html(&nonce, false), &nonce);
        assert!(grew, "the growth is reported with no input: {posted:?}");

        let shell = crate::mailview::servo_shell_html(&nonce, false);
        copy_code_takes_a_click(&shell, &nonce);
        a_wide_message_has_a_horizontal_bar(&shell, &nonce);
        a_long_message_has_a_vertical_bar(&shell, &nonce);
        for scale in [1.25, 1.5, 2.0] { bars_and_held_links_at(&shell, &nonce, scale); }
    }

    /// The reader's shell in a Servo view, as the window drives it. Points and pixels are CSS px.
    struct Reader {
        view: View,
        scale: f32,
        heard: Rc<RefCell<Vec<String>>>,
        results: Rc<RefCell<HashMap<u64, String>>>,
        token: Cell<u64>,
        wobble: Cell<f32>,
    }

    impl Reader {
        fn new(shell: &str, token: &str, (w, h): (u32, u32), scale: f32) -> Reader {
            let heard: Rc<RefCell<Vec<String>>> = Rc::default();
            let results: Rc<RefCell<HashMap<u64, String>>> = Rc::default();
            let (he, re, t) = (heard.clone(), results.clone(), token.to_owned());
            let px = |v: u32| (v as f32 * scale).round() as u32;
            let view = View::new(px(w), px(h), scale, move |ev| match ev {
                Event::Message(m) => if let Some(m) = m.strip_prefix(&t) { he.borrow_mut().push(m.to_owned()) },
                Event::Script(n, v) => { re.borrow_mut().insert(n, v.to_owned()); }
                _ => {}
            }).unwrap();
            view.load(shell);
            let r = Reader { view, scale, heard, results, token: Cell::new(0), wobble: Cell::new(0.0) };
            r.wait("shell");
            r
        }

        fn said(&self, what: &str) -> bool { self.heard.borrow().iter().any(|m| m == what) }

        fn began(&self, what: &str) -> bool { self.heard.borrow().iter().any(|m| m.starts_with(what)) }

        fn wait(&self, what: &str) {
            assert!(spin_until(Duration::from_secs(30), || self.began(what)), "{what}: {:?}", self.heard.borrow());
        }

        /// Shows a message with `body` on white.
        fn show(&self, n: u32, body: &str) {
            let html = if body.starts_with("<html") { format!("<!doctype html>{body}") } else {
                format!("<!doctype html><html><body style=\"margin:0;background:#fff\">{body}</body></html>")
            };
            let (shown, _) = page(&html);
            self.run(&format!("window.__bb.show({n},{},\"#ffffff\",{},[])", serde_json::Value::from(shown.as_ref()),
                serde_json::Value::from(crate::mailview::mail_sandbox(false))));
            self.wait(&format!("ready:{n}:"));
            self.run(&format!("window.__bb.reveal({n},false)"));
            self.wait(&format!("revealed:{n}"));
        }

        fn run(&self, js: &str) { self.view.script(js, 0); }

        fn read<T: serde::de::DeserializeOwned>(&self, js: &str) -> T {
            self.token.set(self.token.get() + 1);
            let n = self.token.get();
            self.view.script(js, n);
            assert!(spin_until(Duration::from_secs(10), || self.results.borrow().contains_key(&n)), "{js}");
            let v = self.results.borrow()[&n].clone();
            serde_json::from_str(&v).unwrap_or_else(|_| panic!("{js}: {v}"))
        }

        /// How far the message is scrolled.
        fn at(&self) -> (f64, f64) { self.read("[window.__bb.cur().contentWindow.scrollX,window.__bb.cur().contentWindow.scrollY]") }

        /// The width the message is laid out in.
        fn inner(&self) -> f64 { self.read("window.__bb.cur().contentWindow.innerWidth") }

        fn mouse(&self, kind: MouseKind, data: u32, (x, y): (f32, f32)) {
            self.view.mouse(mouse(kind, data, self.scale), (x * self.scale, y * self.scale), 0);
            // (Servo puts a frame's later moves in the place of its first, before the button-up:
            // a hand takes longer)
            if matches!(kind, MouseKind::Up(_)) { idle(60); }
        }

        fn press(&self, at: (f32, f32)) {
            self.mouse(MouseKind::Move, 0, at);
            self.mouse(MouseKind::Down(Btn::Left), 0, at);
            self.mouse(MouseKind::Up(Btn::Left), 0, at);
        }

        /// The held pointer moved to `to` until `there`. (A drag is many moves: the first may come
        /// before the page is ready for them.)
        fn drag(&self, to: (f32, f32), there: impl Fn((f64, f64)) -> bool) -> bool {
            spin_until(Duration::from_secs(10), || {
                self.wobble.set(1.0 - self.wobble.get());
                self.mouse(MouseKind::Move, 0, (to.0 + self.wobble.get(), to.1 + self.wobble.get()));
                there(self.at())
            })
        }

        /// The run of a thumb's pixels along row `y` (`down`: along column `y`): its start and end.
        /// (The light palette's thumb at .55, or .85 under the pointer, over the white page.)
        fn thumb(&self, y: f32, down: bool) -> Option<(f32, f32)> {
            let f = self.view.frame()?;
            let (len, across) = if down { (f.height, f.width) } else { (f.width, f.height) };
            let line = (y * self.scale) as u32;
            if line >= across { return None; }
            let on = |i: &u32| {
                let (x, y) = if down { (line, *i) } else { (*i, line) };
                f.pixels[(y * f.stride + x * 4) as usize..][..3].iter().all(|p| (134..235).contains(p))
            };
            let first = (0..len).find(on)?;
            (first..len).take_while(on).last().map(|last| (first as f32 / self.scale, last as f32 / self.scale))
        }

        /// The horizontal thumb (in a view 300 high) and the vertical one (800 wide).
        fn across(&self) -> Option<(f32, f32)> { self.thumb(295.0, false).filter(|t| t.0 < 788.0) }
        fn down(&self) -> Option<(f32, f32)> { self.thumb(795.0, true).filter(|t| t.0 < 288.0) }
    }

    fn soon(what: impl Fn() -> bool) -> bool { spin_until(Duration::from_secs(10), what) }

    fn idle(ms: u64) { spin_until(Duration::from_millis(ms), || false); }

    fn near(a: impl Into<f64>, b: f64, by: f64) -> bool { (a.into() - b).abs() <= by }

    /// A click on the shell's "Copy code" button, drawn over the message's frame, posts the block's
    /// text for the app's preview (Servo gave the click to the message under the button). A button
    /// that would reach over a bar does not show.
    fn copy_code_takes_a_click(shell: &str, token: &str) {
        let r = Reader::new(shell, token, (800, 300), 1.0);
        r.show(1, "<pre style=\"font:16px/24px monospace\"><code>one\ntwo\nthree</code></pre>");
        r.run("window.__saw=[];['mousedown','mouseup','click'].forEach(function(n){document.addEventListener(n,function(e){window.__saw.push(n+' '+e.target.tagName+' '+e.isTrusted)},true)})");
        // (once it is drawn, the pointer finds it)
        let clicked = soon(|| {
            r.press(r.read("(function(){var c=window.__bb.codes()[0];return [c.x+c.w/2,c.y+c.h/2]})()"));
            spin_until(Duration::from_millis(300), || r.began("code:"))
        });
        assert!(clicked, "the button takes the click: {:?} {}", r.heard.borrow(), r.read::<serde_json::Value>("[window.__saw.slice(0,9),window.__bb.codes()]"));
        assert!(r.said("code:[1,\"one\\ntwo\\nthree\"]"), "{:?}", r.heard.borrow());

        r.show(2, "<div style=\"width:1600px\"><pre style=\"margin:200px 0 0\"><code>a</code></pre><pre style=\"position:absolute;top:275px;margin:0;width:1600px;height:60px\"><code>b</code></pre></div>");
        let codes: Vec<(bool, f64)> = r.read("window.__bb.codes().map(function(c){return [c.shown,c.x+c.w]})");
        assert!(codes[0].0 && codes[0].1 <= 788.0 && !codes[1].0, "{codes:?}");
    }

    /// A message wider than its view shows a horizontal scrollbar at the bottom of the view, as the
    /// system engines draw one (Servo paints none): it follows the wheel, its thumb drags (past the
    /// view's edge too), its track pages, it covers none of the message, and a message that fits
    /// has none. A message larger both ways has both bars, beside each other.
    fn a_wide_message_has_a_horizontal_bar(shell: &str, token: &str) {
        let r = Reader::new(shell, token, (800, 300), 1.0);

        // 2000 px wide and 400 high in a view of 800 by 300: the bars take 12 px below and beside it
        r.show(1, "<div style=\"width:2000px;height:395px;background:#fff\"></div><div style=\"width:2000px;height:5px;background:#00f\"></div>");
        assert!(r.said("height:1:413:1"), "the page's height counts the bar: {:?}", r.heard.borrow());
        assert!(soon(|| r.across().is_some()), "a wide message shows a bar");
        let rest = r.across().unwrap();
        assert!(rest.0 <= 3.0 && near(rest.1, 310.0, 4.0), "the thumb says how much shows: {rest:?}");
        assert!(r.thumb(290.0, false).is_none(), "3 px thin at rest");
        assert!(soon(|| r.down().is_some_and(|t| t.0 <= 3.0 && near(t.1, 207.0, 4.0))), "and one beside it: {:?}", r.down());

        // the wheel pans the page, and the thumb follows
        r.mouse(MouseKind::Move, 0, (400.0, 100.0));
        r.mouse(MouseKind::HWheel, 120, (400.0, 100.0));
        assert!(soon(|| r.at().0 > 0.0 && r.across().is_some_and(|t| t.0 > rest.0 + 5.0)), "the thumb follows the wheel");
        r.run("window.__bb.cur().contentWindow.scrollTo(0,0)");
        assert!(soon(|| r.across() == Some(rest)), "and a pan by script: {:?}", r.across());

        // under the pointer the thumb is 8 px; a drag pans, also once the pointer left the view
        // and the window, until the button is let go
        r.mouse(MouseKind::Move, 0, (100.0, 294.0));
        assert!(soon(|| r.thumb(290.0, false).is_some()), "wider under the pointer");
        r.mouse(MouseKind::Down(Btn::Left), 0, (100.0, 294.0));
        assert!(r.drag((150.0, 200.0), |at| near(at.0, 127.0, 5.0)), "the thumb drags over the message: {:?}", r.at());
        r.mouse(MouseKind::Leave, 0, (150.0, 310.0));
        assert!(r.drag((340.0, 350.0), |at| near(at.0, 608.0, 5.0)), "and outside the window: {:?}", r.at());
        r.mouse(MouseKind::Up(Btn::Left), 0, (340.0, 350.0));
        r.mouse(MouseKind::Move, 0, (500.0, 200.0));
        idle(500);
        assert!(near(r.at().0, 608.0, 5.0), "let go there, the drag is over: {:?}", r.at());
        assert!(soon(|| r.thumb(290.0, false).is_none()), "and the thumb is thin again");

        // a press on the thumb that the window loses (a menu, another window) is over as well
        let away = crate::ui::webview::layer_input::AWAY;
        r.mouse(MouseKind::Move, 0, (400.0, 294.0));
        r.mouse(MouseKind::Down(Btn::Left), 0, (400.0, 294.0));
        r.mouse(MouseKind::Up(Btn::Left), 0, (away.0 as f32, away.1 as f32));
        r.mouse(MouseKind::Leave, 0, (away.0 as f32, away.1 as f32));
        for x in 0..20 { r.mouse(MouseKind::Move, 0, (410.0 + x as f32 * 10.0, 200.0)); idle(20); }
        assert!(near(r.at().0, 608.0, 5.0), "a lost press drags nothing: {:?}", r.at());

        // the wheel over the bar scrolls the message too
        r.run("window.__bb.cur().contentWindow.scrollTo(0,0)");
        r.mouse(MouseKind::Move, 0, (600.0, 294.0));
        r.mouse(MouseKind::HWheel, 120, (600.0, 294.0));
        r.mouse(MouseKind::Wheel, (-120i32) as u32, (600.0, 294.0));
        assert!(soon(|| { let at = r.at(); at.0 > 0.0 && at.1 > 0.0 }), "the wheel over the bar: {:?}", r.at());

        // a press on the track pages towards it; at the end it goes no further
        for _ in 0..3 { r.press((780.0, 294.0)); }
        assert!(soon(|| near(r.at().0, 1212.0, 1.0)), "the track pages to the end: {:?}", r.at());
        assert!(soon(|| r.across().is_some_and(|t| near(t.1, 786.0, 3.0))), "the thumb is at its end: {:?}", r.across());

        // in a conversation the reader scrolls the page: its last lines stand over the bar, and
        // there is no vertical one
        r.run("window.__bb.conv(true);window.__bb.at(113)");
        let blue = |y: u32| r.view.frame().is_some_and(|f| { let p = &f.pixels[(y * f.stride + 400 * 4) as usize..][..3]; p[0] > 200 && p[2] < 60 });
        assert!(soon(|| (282..287).all(blue)), "the message's end is above the bar");
        assert!(soon(|| r.across().is_some() && near(r.at().0, 1200.0, 1.0)), "the bar stays, and the pan: {:?}", r.at());
        assert!(soon(|| r.down().is_none()), "the reader draws the vertical one: {:?}", r.down());
        r.run("window.__bb.conv(false)");

        // a right-to-left page starts at its right end and drags to its left one; where the body is
        // left to right, the bar starts where the page does
        r.show(2, "<style>html{direction:rtl}</style><div style=\"width:1600px;height:100px\"></div>");
        assert!(soon(|| r.across().is_some_and(|t| near(t.0, 400.0, 4.0) && t.1 >= 796.0)), "{:?}", r.across());
        r.mouse(MouseKind::Move, 0, (600.0, 294.0));
        r.mouse(MouseKind::Down(Btn::Left), 0, (600.0, 294.0));
        assert!(r.drag((500.0, 200.0), |at| near(at.0, -200.0, 5.0)), "{:?}", r.at());
        r.mouse(MouseKind::Up(Btn::Left), 0, (500.0, 200.0));
        r.show(3, "<html dir=rtl><body dir=ltr style=\"margin:0;background:#fff\"><div style=\"width:1600px;height:100px\"></div></body></html>");
        r.run("window.__bb.cur().contentWindow.scrollTo(-9999,0)");
        let left = soon(|| r.at().0 < 0.0);
        assert!(soon(|| r.across().is_some_and(|t| t.0 <= 3.0)), "at its left end: {:?} {left}", r.across());

        // a page that fits, or one that hides what is wider, has none; one that widens later gets one
        r.show(4, "<div id=g style=\"width:300px;height:100px\"></div>");
        assert!(soon(|| r.across().is_none()), "no bar where the page fits");
        assert!(r.said("height:4:101:0"), "nor room for one: {:?}", r.heard.borrow());
        r.run("window.__bb.cur().contentDocument.getElementById('g').style.cssText='width:1600px;height:140px'");
        assert!(soon(|| r.across().is_some()), "the page grew wider");
        assert!(soon(|| r.said("resize:4:153:1")), "{:?}", r.heard.borrow());
        // the view as wide as the page: the bar goes
        r.view.resize(1700, 300, 1.0);
        assert!(soon(|| r.view.frame().is_some_and(|f| f.width == 1700) && r.across().is_none()), "the page fits again");
        r.view.resize(800, 300, 1.0);
        r.show(5, "<style>html{overflow-x:hidden}</style><div style=\"width:1600px;height:100px\"></div>");
        assert!(soon(|| r.across().is_none()), "a page that hides its overflow does not pan");

        // the next message's ground has no bar on it while it lays out
        r.show(6, "<div style=\"width:1600px;height:100px\"></div>");
        assert!(soon(|| r.across().is_some()));
        r.run("window.__bb.away(\"#ffffff\")");
        assert!(soon(|| r.across().is_none()), "the bar goes with its message");
    }

    /// A message longer than its view has a vertical scrollbar at the right edge, and is laid out
    /// beside it, as in the system engines; near the limit it neither comes and goes nor flickers.
    fn a_long_message_has_a_vertical_bar(shell: &str, token: &str) {
        let r = Reader::new(shell, token, (800, 300), 1.0);

        r.show(1, "<div style=\"height:1000px\"></div>");
        assert!(r.said("height:1:1001:0"), "{:?}", r.heard.borrow());
        assert!(soon(|| r.down().is_some_and(|t| t.0 <= 3.0 && near(t.1, 90.0, 3.0))), "a long message shows a bar: {:?}", r.down());
        assert!(near(r.inner(), 788.0, 0.1), "the message is laid out beside it");
        assert!(r.across().is_none(), "and has no horizontal one");
        assert!(r.thumb(790.0, true).is_none(), "3 px thin at rest");

        // it follows the wheel and the keys
        r.mouse(MouseKind::Move, 0, (400.0, 100.0));
        r.mouse(MouseKind::Wheel, (-120i32) as u32, (400.0, 100.0));
        assert!(soon(|| r.at().1 > 0.0 && r.down().is_some_and(|t| t.0 > 5.0)), "the thumb follows the wheel: {:?}", r.at());
        r.press((400.0, 100.0));
        r.view.focus(true);
        // (a key sent in the same instant as the click may come before the click's focus)
        let ended = soon(|| {
            r.view.press("End", "End", 0, false);
            spin_until(Duration::from_millis(500), || near(r.at().1, 701.0, 1.0) && r.down().is_some_and(|t| t.1 >= 296.0))
        });
        assert!(ended, "and the keys: {:?}", r.at());
        r.run("window.__bb.cur().contentWindow.scrollTo(0,0)");
        assert!(soon(|| r.down().is_some_and(|t| t.0 <= 3.0)));

        // the thumb drags, also outside the window; the track pages; the wheel over it scrolls
        r.mouse(MouseKind::Move, 0, (794.0, 20.0));
        assert!(soon(|| r.thumb(790.0, true).is_some()), "wider under the pointer");
        r.mouse(MouseKind::Down(Btn::Left), 0, (794.0, 20.0));
        assert!(r.drag((600.0, 120.0), |at| near(at.1, 334.0, 6.0)), "the thumb drags over the message: {:?}", r.at());
        r.mouse(MouseKind::Leave, 0, (810.0, 120.0));
        assert!(r.drag((900.0, 170.0), |at| near(at.1, 501.0, 6.0)), "and beside the window: {:?}", r.at());
        r.mouse(MouseKind::Up(Btn::Left), 0, (900.0, 170.0));
        r.mouse(MouseKind::Move, 0, (400.0, 100.0));
        idle(500);
        assert!(near(r.at().1, 501.0, 6.0), "let go there, the drag is over: {:?}", r.at());
        r.press((794.0, 5.0));
        assert!(soon(|| near(r.at().1, 501.0 - 262.5, 8.0)), "the track pages up: {:?}", r.at());
        r.mouse(MouseKind::Wheel, 120, (794.0, 5.0));
        assert!(soon(|| r.at().1 < 225.0), "the wheel over the bar: {:?}", r.at());

        // a drag goes on over a Copy code button (it stays at the top of a block that is on screen)
        r.show(7, "<pre style=\"margin:0;height:1000px\"><code>code</code></pre>");
        r.run("window.__bb.cur().contentWindow.scrollTo(0,9999)");
        assert!(soon(|| near(r.at().1, 701.0, 1.0) && r.down().is_some_and(|t| t.1 >= 296.0)), "{:?}", r.down());
        r.mouse(MouseKind::Move, 0, (794.0, 215.0));
        r.mouse(MouseKind::Down(Btn::Left), 0, (794.0, 215.0));
        assert!(r.drag((750.0, 13.0), |at| near(at.1, 27.0, 8.0)), "over the button: {:?}", r.at());
        let on: bool = r.read("(function(){var c=window.__bb.codes()[0];return c.shown&&c.x<750&&c.x+c.w>751&&c.y<13&&c.y+c.h>14})()");
        assert!(on, "the button is there");
        assert!(r.drag((600.0, 115.0), |at| near(at.1, 367.0, 8.0)), "and on from it: {:?}", r.at());
        r.mouse(MouseKind::Up(Btn::Left), 0, (600.0, 115.0));
        assert!(!r.began("code:"), "the button was not clicked");

        // a selection dragged out of the view goes to its edge, and ends where the button is let go
        r.show(8, &format!("<style>html{{overflow:hidden}}</style><div style=\"font:16px/30px monospace\">{}</div>", (1..=12).map(|i| format!("line{i}<br>")).collect::<String>()));
        idle(200);
        let picked = || r.read::<String>(SELECTION_JS);
        r.mouse(MouseKind::Move, 0, (1.0, 15.0));
        r.mouse(MouseKind::Down(Btn::Left), 0, (1.0, 15.0));
        idle(60);
        let all = soon(|| {
            r.wobble.set(1.0 - r.wobble.get());
            r.mouse(MouseKind::Move, 0, (30.0 + r.wobble.get(), 340.0));
            let t = picked();
            t.contains("line1") && t.contains("line9")
        });
        assert!(all, "{:?}", picked());
        r.mouse(MouseKind::Up(Btn::Left), 0, (30.0, 340.0));
        for x in 0..10 { r.mouse(MouseKind::Move, 0, (40.0 - x as f32 * 3.0, 45.0)); idle(20); }
        assert!(picked().contains("line9"), "let go outside, it is over: {:?}", picked());

        // let go outside, the pointer is over nothing in the message: no link shows its address,
        // whether it left the window, came back and went again, or was let go over another pane
        r.show(9, "<a href=\"https://example.com/a\" style=\"display:block;height:299px;background:#fff\">a link</a>");
        let tip = || r.read::<bool>("[].some.call(document.body.children,function(d){return d.style.borderRadius==='999px'&&d.style.display!=='none'})");
        idle(200);
        r.mouse(MouseKind::Move, 0, (400.0, 200.0));
        assert!(soon(tip), "a link under the pointer shows its address");
        for window_left in [true, false] {
            r.mouse(MouseKind::Move, 0, (400.0, 296.0));
            r.mouse(MouseKind::Down(Btn::Left), 0, (400.0, 296.0));
            r.mouse(MouseKind::Move, 0, (400.0, 310.0));
            if window_left { r.mouse(MouseKind::Leave, 0, (400.0, 310.0)); }
            r.mouse(MouseKind::Move, 0, (410.0, 250.0));
            r.mouse(MouseKind::Move, 0, (410.0, 310.0));
            r.mouse(MouseKind::Up(Btn::Left), 0, (410.0, 310.0));
            idle(1000);
            assert!(!tip(), "let go outside, window left {window_left}");
        }
        // a second button pressed and let go outside meanwhile opens no menu
        r.mouse(MouseKind::Move, 0, (400.0, 200.0));
        r.mouse(MouseKind::Down(Btn::Left), 0, (400.0, 200.0));
        r.mouse(MouseKind::Move, 0, (400.0, 310.0));
        r.mouse(MouseKind::Down(Btn::Right), 0, (400.0, 310.0));
        r.mouse(MouseKind::Up(Btn::Right), 0, (400.0, 310.0));
        r.mouse(MouseKind::Up(Btn::Left), 0, (400.0, 310.0));
        idle(300);
        assert!(!r.began("ctx:"), "{:?}", r.heard.borrow());

        // where two bars were there for each other, neither is left over
        r.show(10, "<div style=\"width:795px;height:400px\"></div>");
        assert!(soon(|| r.across().is_some() && r.down().is_some()), "the one beside it makes the other");
        r.run("window.__bb.conv(true)");
        assert!(soon(|| r.across().is_none() && r.down().is_none() && near(r.inner(), 800.0, 0.1)), "none in a conversation: {:?}", r.across());
        r.run("window.__bb.conv(false)");
        r.show(11, "<div style=\"width:750px;height:298px\"></div>");
        r.view.resize(700, 300, 1.0);
        assert!(soon(|| near(r.inner(), 688.0, 0.1)), "both: {}", r.inner());
        r.view.resize(900, 300, 1.0);
        assert!(soon(|| near(r.inner(), 900.0, 0.1)), "and none in a wider view: {}", r.inner());
        r.view.resize(800, 300, 1.0);

        // a page that fits, or one that hides what is longer, has none
        r.show(2, "<div style=\"height:100px\"></div>");
        assert!(soon(|| r.down().is_none()) && near(r.inner(), 800.0, 0.1), "none where the page fits");
        r.show(3, "<style>html{overflow:hidden}</style><div style=\"height:1000px\"></div>");
        assert!(soon(|| r.down().is_none()) && near(r.inner(), 800.0, 0.1), "none where it does not scroll");

        // a page that just fits, and would not beside a bar, has none
        let boxes = "<div style=\"display:inline-block;width:100px;height:140px\"></div>".repeat(16);
        r.show(4, &format!("<div style=\"font-size:0;line-height:0\">{boxes}</div>"));
        idle(900);
        assert!(r.down().is_none() && near(r.inner(), 800.0, 0.1));
        assert!(!r.began("resize:4:"), "measured once: {:?}", r.heard.borrow());
        // a page that is longer when wider settles with its bar
        r.show(5, "<style>#a{height:100px}@media(min-width:795px){#a{height:400px}}</style><div id=a></div>");
        r.run("window.__turns=0;window.__bb.cur().contentWindow.addEventListener('resize',function(){window.__turns++})");
        idle(900);
        assert!(near(r.inner(), 788.0, 0.1) && r.read::<f64>("window.__turns") <= 1.0, "it settles: {} turns", r.read::<f64>("window.__turns"));

        // a short message in a slot of its own height that grows: the slot grows with it, and the
        // message is never laid out narrower meanwhile; without the room it gets its bar
        r.show(6, "<div id=g style=\"height:100px\"></div>");
        r.view.resize(800, 102, 1.0);
        assert!(soon(|| near(r.read::<f64>("window.innerHeight"), 102.0, 0.1)));
        r.run("window.__least=800;window.__bb.cur().contentWindow.addEventListener('resize',function(){window.__least=Math.min(window.__least,window.__bb.cur().contentWindow.innerWidth)})");
        r.run("window.__bb.cur().contentDocument.getElementById('g').style.height='200px'");
        assert!(soon(|| r.said("resize:6:201:0")), "{:?}", r.heard.borrow());
        r.view.resize(800, 202, 1.0);
        idle(600);
        assert!(near(r.read::<f64>("window.__least"), 800.0, 0.1), "no bar on the way");
        r.run("window.__bb.cur().contentDocument.getElementById('g').style.height='280px'");
        assert!(soon(|| near(r.inner(), 788.0, 0.1) && r.down().is_some()), "a slot that stays short gets the bar");
    }

    /// On a scaled display both bars keep their place, size and drag in the page's own px, and a
    /// link pressed at the edge and let go just outside the view is not followed.
    fn bars_and_held_links_at(shell: &str, token: &str, scale: f32) {
        let r = Reader::new(shell, token, (800, 300), scale);
        r.show(1, "<div style=\"width:2000px;height:1000px\"></div>");
        assert!(soon(|| r.across().is_some_and(|t| near(t.1, 310.0, 4.0))), "{scale}: {:?}", r.across());
        assert!(soon(|| r.down().is_some_and(|t| near(t.1, 82.0, 4.0))), "{scale}: {:?}", r.down());
        assert!(r.thumb(291.0, false).is_none() && r.thumb(791.0, true).is_none(), "{scale}: thin at rest");
        r.mouse(MouseKind::Move, 0, (794.0, 20.0));
        r.mouse(MouseKind::Down(Btn::Left), 0, (794.0, 20.0));
        assert!(r.drag((700.0, 120.0), |at| near(at.1, 346.0, 7.0) && at.0 == 0.0), "{scale}: {:?}", r.at());
        r.mouse(MouseKind::Up(Btn::Left), 0, (700.0, 120.0));
        r.mouse(MouseKind::Move, 0, (100.0, 294.0));
        r.mouse(MouseKind::Down(Btn::Left), 0, (100.0, 294.0));
        assert!(r.drag((150.0, 340.0), |at| near(at.0, 127.0, 6.0) && near(at.1, 346.0, 7.0)), "{scale}: {:?}", r.at());
        r.mouse(MouseKind::Up(Btn::Left), 0, (150.0, 340.0));

        r.show(2, "<a href=\"https://example.com/edge\" style=\"display:block;height:299px;background:#fff\">a link</a>");
        idle(200);
        for outside in [(400.0, 305.0), (400.0, 340.0), (415.0, 302.0)] {
            r.mouse(MouseKind::Move, 0, (400.0, 296.0));
            r.mouse(MouseKind::Down(Btn::Left), 0, (400.0, 296.0));
            r.mouse(MouseKind::Move, 0, outside);
            r.mouse(MouseKind::Up(Btn::Left), 0, outside);
            idle(200);
            assert!(!r.began("link:"), "{scale}: let go outside is no click: {:?}", r.heard.borrow());
        }
        r.press((400.0, 296.0));
        assert!(soon(|| r.said("link:2:https://example.com/edge")), "{scale}: a click inside is: {:?}", r.heard.borrow());
    }

    #[test]
    fn a_held_press_outside_the_view_goes_to_its_edge_and_is_no_click() {
        let size = (800.0, 300.0, 1.0);
        assert_eq!(held_point((10.0, 20.0), (5.0, 5.0), size, true), (10.0, 20.0), "inside: as it is");
        assert_eq!(held_point((400.0, 350.0), (100.0, 294.0), size, false), (400.0, 299.0));
        assert_eq!(held_point((-5.0, 900.0), (100.0, 294.0), size, false), (0.0, 299.0));
        // let go just past a link at the edge, or called off: further from the press than Servo's
        // click distance, which is 10 times the scale in CSS px
        let away = crate::ui::webview::layer_input::AWAY;
        for scale in [1.0f32, 1.25, 1.5, 2.0, 3.0] {
            let (w, h) = (800.0 * scale, 300.0 * scale);
            // (the last two: the view shrank since the press)
            for down in [(100.0, 294.0), (795.0, 294.0), (3.0, 2.0), (400.0, 299.0), (804.0, 290.0), (1200.0, 500.0)] {
                let down = (down.0 * scale, down.1 * scale);
                let mut outs = vec![(away.0 as f32, away.1 as f32), (down.0, h + 4.0), (down.0 + 15.0 * scale, h + 1.0), (w + 2.0, down.1), (down.0, -1.0)];
                outs.retain(|p| !within(*p, (w, h)));
                for out in outs {
                    let to = held_point(out, down, (w, h, scale), true);
                    assert!(within(to, (w, h)), "{scale} {down:?} {out:?}: {to:?}");
                    let far = (to.0 - down.0).hypot(to.1 - down.1) / scale;
                    assert!(far > 10.0 * scale, "{scale} {down:?} {out:?}: {to:?} is {far} px away");
                }
            }
        }
    }

    /// A message that grows after it showed (a late picture, table or font), in a slot sized as
    /// the reader sizes it: to the page's first height, then to the pane's room once the shell
    /// reports the new one. The report comes with no input, and the page is drawn down the whole
    /// slot. Returns whether the growth was reported, and what the shell posted.
    fn grows_after_show(shell: &str, token: &str) -> (bool, Vec<String>) {
        let heard: Rc<RefCell<Vec<String>>> = Rc::default();
        let (h, t) = (heard.clone(), token.to_owned());
        let view = View::new(800, 600, 1.0, move |ev| if let Event::Message(m) = ev {
            if let Some(m) = m.strip_prefix(&t) { h.borrow_mut().push(m.to_owned()) }
        }).unwrap();
        view.load(shell);
        assert!(spin_until(Duration::from_secs(30), || heard.borrow().iter().any(|m| m == "shell")));
        let mail = "<!doctype html><html><body style=\"margin:0;background:#fff\"><div id=g style=\"height:100px;background:#000\"></div></body></html>";
        let (shown, _) = page(mail);
        view.script(&format!("window.__bb.show(1,{},{},{},[])", serde_json::Value::from(shown.as_ref()),
            serde_json::Value::from("#ffffff"), serde_json::Value::from(crate::mailview::mail_sandbox(false))), 0);
        assert!(spin_until(Duration::from_secs(30), || heard.borrow().iter().any(|m| m.starts_with("ready:1:"))), "{:?}", heard.borrow());
        view.script("window.__bb.reveal(1,false)", 0);
        assert!(spin_until(Duration::from_secs(30), || heard.borrow().iter().any(|m| m == "revealed:1")), "{:?}", heard.borrow());
        let first: u32 = heard.borrow().iter().find_map(|m| m.strip_prefix("height:1:")?.split(':').next()?.parse().ok())
            .unwrap_or_else(|| panic!("a first height: {:?}", heard.borrow()));
        assert!((100..110).contains(&first), "the page is 100 px high at first: {first}");
        // the slot takes the first height; nothing else happens for a while
        view.resize(800, first + 1, 1.0);
        spin_until(Duration::from_secs(1), || false);
        // the page grows on its own, as when a picture or a table lays out late: nothing asks for
        // its layout (reading it would lay it out ahead of the observers and hide the fault)
        view.script("window.__bb.cur().contentDocument.getElementById('g').style.height='1000px'", 0);
        let grew = spin_until(Duration::from_secs(5), || heard.borrow().iter().any(|m| m.starts_with("resize:1:")));
        if grew {
            let h: u32 = heard.borrow().iter().find_map(|m| m.strip_prefix("resize:1:")?.split(':').next()?.parse().ok()).unwrap();
            assert!(h >= 1000, "the new height is the grown page's: {h}");
            // the slot takes the pane's room: the page is drawn down all of it
            view.resize(800, 600, 1.0);
            let dark_at = |y: u32| view.frame().is_some_and(|f| f.height == 600 && {
                let p = &f.pixels[(y * f.stride + 400 * 4) as usize..][..4];
                p[0] < 60 && p[1] < 60 && p[2] < 60
            });
            assert!(spin_until(Duration::from_secs(10), || dark_at(550) && dark_at(50)), "the grown page is drawn down the slot");
        }
        let posted = heard.borrow().clone();
        (grew, posted)
    }

    /// Helper invoked in an isolated child process by [`servo_engine_exits_cleanly_in_child_process`].
    #[test]
    fn servo_engine_exit_child() {
        if std::env::var_os("MDMAIL_SERVO_EXIT_CHILD").as_deref() != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            // SAFETY: set before Servo starts, on the only thread that reads it now.
            unsafe { std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir()) };
        }
        spin_by_hand();
        let _ = begin_engine_init();
        let _ = init_gate()
            .wait(Duration::from_secs(30))
            .expect("the engine starts in child process");
        let heard: Rc<RefCell<Vec<String>>> = Rc::default();
        let h = heard.clone();
        let view = View::new(400, 300, 1.0, move |ev| {
            if let Event::Message(m) = ev {
                h.borrow_mut().push(m.to_owned());
            }
        })
        .expect("view created in child process");
        view.load(
            "<!doctype html><html><head><meta charset=utf-8></head>\
             <body><script>window.ipc.postMessage('child-ok')</script><p>hi</p></body></html>",
        );
        assert!(
            spin_until(Duration::from_secs(30), || heard
                .borrow()
                .iter()
                .any(|m| m == "child-ok")),
            "child page executed JS and posted IPC: {:?}",
            heard.borrow()
        );
        drop(view);
        assert!(
            shutdown(),
            "Servo engine worker did not shut down within timeout in child process"
        );
    }

    /// Regression guard for the Linux process-exit SIGSEGV (`MutexImpl::~MutexImpl`): starts the
    /// real Servo engine in a child process, executes JS (initializing SpiderMonkey), shuts down
    /// the engine, and asserts that the child process exits cleanly with status 0.
    #[test]
    fn servo_engine_exits_cleanly_in_child_process() {
        if std::env::var_os("MDMAIL_SERVO_LIBRARY").is_none() {
            eprintln!("skipped: MDMAIL_SERVO_LIBRARY names no Servo engine library");
            return;
        }
        let exe = std::env::current_exe().expect("current test binary path");
        let out = std::process::Command::new(exe)
            .env("MDMAIL_SERVO_EXIT_CHILD", "1")
            .args([
                "--exact",
                "ui::webview::servo::tests::servo_engine_exit_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .output()
            .expect("spawn child test process");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "child process did not exit cleanly (status={:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
            out.status
        );
        assert!(
            stdout.contains("1 passed"),
            "expected child test to run and pass:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            !stderr.contains("MutexImpl") && !stderr.contains("pthread_mutex_destroy"),
            "unexpected SpiderMonkey mutex teardown error on exit:\n{stderr}"
        );
    }

    #[test]
    fn the_centring_rule_goes_first_after_the_doctype() {
        assert_eq!(centred("<p>x"), format!("{CENTRING}<p>x"));
        assert_eq!(
            centred("\n <!DOCTYPE html>\n<html>"),
            format!("\n <!DOCTYPE html>{CENTRING}\n<html>")
        );
        assert_eq!(
            centred("<!doctype html PUBLIC \"x\"><b>"),
            format!("<!doctype html PUBLIC \"x\">{CENTRING}<b>")
        );
        assert_eq!(centred(""), CENTRING);
        // the remote switch is read before, from the message's own markup
        let (p, remote) = page("<!DOCTYPE html><img src=\"https://e.test/a.png\">");
        assert!(p.starts_with("<!DOCTYPE html><style>") && !remote);
    }

    #[test]
    fn the_environment_says_before_the_setting() {
        assert!(!asked(None, 0));
        assert!(asked(None, 1));
        assert!(!asked(None, 7), "an unknown index is the system's");
        assert!(asked(Some("Servo"), 0));
        assert!(!asked(Some("system"), 1));
        #[cfg(windows)]
        {
            assert!(!asked(Some("WebView2"), 1));
            // Non-Windows WebKit aliases must not override the setting on Windows (SL-08).
            assert!(asked(Some("WebKitGTK"), 1));
            assert!(asked(Some("WKWebView"), 1));
            assert!(asked(Some("webkit"), 1));
        }
        #[cfg(target_os = "linux")]
        {
            assert!(!asked(Some("WebKitGTK"), 1));
            assert!(!asked(Some("webkit"), 1));
            assert!(asked(Some("WebView2"), 1));
            assert!(asked(Some("WKWebView"), 1));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(!asked(Some("WKWebView"), 1));
            assert!(!asked(Some("webkit"), 1));
            assert!(asked(Some("WebView2"), 1));
            assert!(asked(Some("WebKitGTK"), 1));
        }
        assert!(asked(Some(""), 1), "an empty variable leaves the setting");
    }

    #[test]
    fn library_path_falls_back_to_beside_exe() {
        let dir = std::env::temp_dir().join("mdmail-servo-path-nonexistent");
        assert_eq!(resolve_library_path(&dir), Some(dir.join(FILE)));
    }

    #[test]
    fn only_the_shells_own_posts_pass() {
        assert_eq!(shell_post("abcready:1:#fff", "abc"), Some("ready:1:#fff"));
        assert_eq!(shell_post("ready:1:#fff", "abc"), None);
        assert_eq!(shell_post("abc", ""), None, "no token, no posts");
        assert_eq!(
            shell_post(&format!("abc{}", "x".repeat(POST_LIMIT + 1)), "abc"),
            None
        );
    }

    #[test]
    fn the_windows_mouse_as_servo_takes_it() {
        use crate::ui::webview::layer_input::{Btn, MouseKind, MK_CONTROL, MK_LBUTTON, MK_SHIFT};
        assert_eq!(
            mouse(MouseKind::Down(Btn::Left), 0, 1.0),
            Mouse::Pointer {
                kind: abi::POINTER_DOWN,
                button: abi::BUTTON_LEFT
            }
        );
        assert_eq!(
            mouse(MouseKind::Double(Btn::Right), 0, 1.0),
            Mouse::Pointer {
                kind: abi::POINTER_DOWN,
                button: abi::BUTTON_RIGHT
            }
        );
        assert_eq!(
            mouse(MouseKind::Up(Btn::X1), 0, 1.0),
            Mouse::Pointer {
                kind: abi::POINTER_UP,
                button: abi::BUTTON_BACK
            }
        );
        assert_eq!(
            mouse(MouseKind::Leave, 0, 1.0),
            Mouse::Pointer {
                kind: abi::POINTER_LEAVE,
                button: abi::BUTTON_LEFT
            }
        );
        let line = f64::from(mdshared_ui::host::WHEEL_LINE);
        assert_eq!(
            mouse(MouseKind::Wheel, 120, 2.0),
            Mouse::Wheel {
                dx: 0.0,
                dy: line * 2.0
            }
        );
        assert_eq!(
            mouse(MouseKind::Wheel, (-240i32) as u32, 1.0),
            Mouse::Wheel {
                dx: 0.0,
                dy: -2.0 * line
            }
        );
        assert_eq!(
            mouse(MouseKind::HWheel, 120, 1.0),
            Mouse::Wheel { dx: -line, dy: 0.0 }
        );
        assert_eq!(
            mouse_mods(MK_LBUTTON | MK_SHIFT | MK_CONTROL),
            abi::MOD_SHIFT | abi::MOD_CONTROL
        );
        assert_eq!(mouse_mods(MK_LBUTTON), 0);
    }
}
