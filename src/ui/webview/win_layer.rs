//! Windows: a message page as a composition layer (the toolkit's feature `layers`, J1 in
//! markdown-shared-rs `docs/features/j1-layers-core.md`).
//!
//! WebView2's composition controller has no window to show the page in: it draws into the
//! visual the host hands out (`Cx::layer_target`), the host shows that visual in the window's
//! composition tree under the frame's own pixels that lie over the slot, and the window
//! forwards the pointer to it (`SendMouseInput`). So every menu, tooltip, dialog, toast and scrim
//! draws over the live page as over anything else, and nothing is parked, captured or primed.
//!
//! What stays as with the windowed view (`webview.rs`, wry): the environment (the same user
//! data folder and browser arguments, so a windowed view made after a fallback shares its
//! browser), the settings wry sets, the shell page, `window.ipc`, the navigation hooks, the
//! Files preview's `https://mdmail-file.localhost` documents and the controller's
//! `AcceleratorKeyPressed` (registered by the caller on [`LayerWeb::controller`]).
//!
//! The keyboard: the controller keeps a 0 x 0 `Chrome_WidgetWin_0` child of the window for it,
//! registered with `Cx::register_focus_child`; a press in the page moves the keyboard in with
//! `MoveFocus(PROGRAMMATIC)`.
//!
//! A live resize: a page paints a new size in its own process a picture or more after it is
//! given it, so a slot that grows would show its ground beside the page. A size that grows goes
//! to the page in the draw and the frame is held (`Cx::hold_layers`) until the page says it
//! painted it (`sized:`, from its third animation frame after its `resize`); a size that
//! shrinks goes once the frame is committed (markdown-shared-rs `docs/features/j1-layers-core.md`,
//! "Resize in step").
//!
//! When this is used: [`configure`] at start (the window is made with `Config::layers`) and no
//! screen reader running (WebView2's `AutomationProvider` cannot be put into the window's
//! AccessKit tree: see `docs/webview-seams.md` S9), and while no layer failed. [`give_up`] turns
//! it off for the rest of the run; the window then makes every page a windowed one again.
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mdshared_ui::child_window::Id as ChildId;
use mdshared_ui::cursor::Cursor;
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use mdshared_ui::host::{Cx, LayerId};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2CompositionController, ICoreWebView2Controller, ICoreWebView2Controller2,
    ICoreWebView2Controller3, ICoreWebView2ControllerOptions3, ICoreWebView2Environment, ICoreWebView2Environment10,
    ICoreWebView2Environment3, ICoreWebView2EnvironmentOptions, ICoreWebView2Settings3, ICoreWebView2Settings4,
    ICoreWebView2Settings5, ICoreWebView2Settings6, COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS, COREWEBVIEW2_COLOR,
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL, COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
    COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOUBLE_CLICK, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
    COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOUBLE_CLICK,
    COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP,
    COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOUBLE_CLICK,
    COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
    COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_DOUBLE_CLICK,
    COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_UP,
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
};
use webview2_com::{
    take_pwstr, AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoreWebView2EnvironmentOptions, CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, CursorChangedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
};
use windows::core::{Interface, IUnknown, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_POINTER, HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SystemParametersInfoW, HCURSOR, SPI_GETSCREENREADER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle};

use super::layer_input::{Btn, MouseKind};
use crate::ui::Msg;

// ---- whether pages are layers ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Windowed pages (wry): the window was made without layers, or a layer failed.
    Off,
    /// Layers asked for; no page made yet.
    Wanted,
    /// A page is a layer.
    On,
}

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode::Off) };
    static WHY_OFF: RefCell<String> = const { RefCell::new(String::new()) };
    static ENV: RefCell<Option<ICoreWebView2Environment>> = const { RefCell::new(None) };
    /// The keyboard windows the pages' controllers made, so a new page finds its own.
    static CLAIMED: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    static KEYBOARD_WAIT: Cell<Option<(u64, usize)>> = const { Cell::new(None) };
    static FORCED: Cell<bool> = const { Cell::new(false) };
    /// The pages made so far (each page's `serial`), and the one the keyboard was last moved into.
    static SERIALS: Cell<u64> = const { Cell::new(0) };
    static KEYED: Cell<u64> = const { Cell::new(0) };
}

/// Whether the window should be made with layers (`Config::layers`): not with
/// `MDMAIL_WEBVIEW=windowed`, and not while a screen reader runs (S9: the page's text would be
/// out of reach). `MDMAIL_WEBVIEW=layers` asks for them whatever runs.
pub fn wanted_at_start() -> bool {
    match std::env::var("MDMAIL_WEBVIEW").as_deref() {
        Ok("windowed") | Ok("child") => false,
        Ok("layers") => { FORCED.with(|f| f.set(true)); true }
        _ => !screen_reader(),
    }
}

/// `MDMAIL_WEBVIEW=layers`: layers whatever runs (a screen reader does not turn them off).
pub fn forced() -> bool { FORCED.with(Cell::get) }

/// The window was made with layers (`on`) or without: called once, before the window.
pub fn configure(on: bool) {
    MODE.with(|m| m.set(if on { Mode::Wanted } else { Mode::Off }));
    if !on { WHY_OFF.with(|w| *w.borrow_mut() = "not asked for (MDMAIL_WEBVIEW or a screen reader)".into()); }
}

/// A new page is made as a layer.
pub fn wanted() -> bool { MODE.with(Cell::get) != Mode::Off }

/// A page is a layer now: popups need not park the pages, the pointer goes to them by the window.
pub fn active() -> bool { MODE.with(Cell::get) == Mode::On }

/// Layers are off for the rest of the run (a layer or a page failed, or a screen reader started):
/// pages made from now on are windowed. The caller lets go of the layered ones.
pub fn give_up(why: &str) {
    let was = MODE.with(|m| m.replace(Mode::Off));
    WHY_OFF.with(|w| *w.borrow_mut() = why.to_string());
    // the window lets go of the pages that are layers (after the call that failed returned)
    if was == Mode::On { crate::ui::post::hop(|sh, cx| sh.layers_check(cx)); }
}

/// For the automation's `reader` probe: "layers", "wanted" or "windowed: why".
pub fn status() -> String {
    match MODE.with(Cell::get) {
        Mode::On => "layers".into(),
        Mode::Wanted => "wanted".into(),
        Mode::Off => format!("windowed: {}", WHY_OFF.with(|w| w.borrow().clone())),
    }
}

/// Whether a screen reader says it runs (`SPI_GETSCREENREADER`: Narrator, NVDA, JAWS set it).
pub fn screen_reader() -> bool {
    let mut on = windows::core::BOOL(0);
    // SAFETY: the call writes one BOOL we own.
    let ok = unsafe { SystemParametersInfoW(SPI_GETSCREENREADER, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    ok.is_ok() && on.as_bool()
}

// ---- the environment ---------------------------------------------------------------------------

/// The browser arguments wry gives every environment (its defaults: no mini menu, no
/// SmartScreen, autoplay): the same, so wry's views made after a fallback can share the browser.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required";

fn user_language() -> String {
    use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES, MAX_LOCALE_NAME};
    let mut lang = [0u16; MAX_LOCALE_NAME as usize];
    // SAFETY: the buffer is ours and its length is given.
    unsafe {
        let lcid = GetUserDefaultUILanguage();
        LCIDToLocaleName(lcid as u32, Some(&mut lang), LOCALE_ALLOW_NEUTRAL_NAMES);
    }
    let end = lang.iter().position(|&c| c == 0).unwrap_or(lang.len());
    String::from_utf16_lossy(&lang[..end])
}

/// The environment (made once on this thread, as wry would make it, in mdmail's WebView2 folder).
fn environment() -> Result<ICoreWebView2Environment, String> {
    if let Some(env) = ENV.with(|e| e.borrow().clone()) { return Ok(env); }
    let rx = start_environment(false)?;
    let env = webview2_com::wait_with_pump(rx).map_err(|e| format!("WebView2 environment: {e:?}"))??;
    ENV.with(|e| *e.borrow_mut() = Some(env.clone()));
    Ok(env)
}

type StartupResult<T> = mpsc::Receiver<Result<T, String>>;

fn complete<T>(tx: mpsc::Sender<Result<T, String>>, value: Result<T, String>, wake: bool) {
    if tx.send(value).is_ok() && wake {
        crate::ui::post::hop(|sh, cx| sh.reader_web_start_wake(cx));
    }
}

fn start_environment(wake: bool) -> Result<StartupResult<ICoreWebView2Environment>, String> {
    let dir = HSTRING::from(crate::platform::webview_dir().to_string_lossy().as_ref());
    let (tx, rx) = mpsc::channel();
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: COM calls on this thread; the handler sends once and WebView2 keeps it until then.
    unsafe {
        options.set_additional_browser_arguments(BROWSER_ARGS.into());
        options.set_are_browser_extensions_enabled(false);
        options.set_language(user_language());
        webview2_com::Microsoft::Web::WebView2::Win32::CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &dir,
            &ICoreWebView2EnvironmentOptions::from(options),
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |err, env| {
                let result = err.and_then(|()| env.ok_or_else(|| windows::core::Error::from(E_POINTER)))
                    .map_err(|e| format!("WebView2 environment: {e}"));
                complete(tx, result, wake);
                Ok(())
            })),
        )
        .map_err(|e| format!("WebView2 environment: {e}"))?;
    }
    Ok(rx)
}

fn colour(c: Rgb) -> COREWEBVIEW2_COLOR { COREWEBVIEW2_COLOR { A: 255, R: c[0], G: c[1], B: c[2] } }

/// The composition controller in `parent`, its background `bg` from before it exists (no white
/// frame), made while this thread's messages are pumped (as wry makes its controller).
fn controller(env: &ICoreWebView2Environment, parent: HWND, bg: Rgb) -> Result<ICoreWebView2CompositionController, String> {
    let rx = start_controller(env, parent, bg, false)?;
    webview2_com::wait_with_pump(rx).map_err(|e| format!("WebView2 composition controller: {e:?}"))?.map(StartingController::take)
}

fn start_controller(env: &ICoreWebView2Environment, parent: HWND, bg: Rgb, wake: bool) -> Result<StartupResult<StartingController>, String> {
    let (tx, rx) = mpsc::channel();
    let handler = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(move |err, comp| {
        let result = err.and_then(|()| comp.ok_or_else(|| windows::core::Error::from(E_POINTER)))
            .map(StartingController::new).map_err(|e| format!("WebView2 composition controller: {e}"));
        complete(tx, result, wake);
        Ok(())
    }));
    // SAFETY: COM calls on live objects on this thread; WebView2 keeps the handler until it runs.
    unsafe {
        let options = env.cast::<ICoreWebView2Environment10>().ok().and_then(|e10| {
            let o = e10.CreateCoreWebView2ControllerOptions().ok()?;
            o.cast::<ICoreWebView2ControllerOptions3>().ok()?.SetDefaultBackgroundColor(colour(bg)).ok()?;
            Some((e10, o))
        });
        match options {
            Some((e10, o)) => e10.CreateCoreWebView2CompositionControllerWithOptions(parent, &o, &handler),
            None => env.cast::<ICoreWebView2Environment3>().and_then(|e3| e3.CreateCoreWebView2CompositionController(parent, &handler)),
        }
        .map_err(|e| format!("WebView2 composition controller: {e}"))?;
    }
    Ok(rx)
}

/// Close a controller whose startup was abandoned, including late COM completions.
struct StartingController(Option<ICoreWebView2CompositionController>);

impl StartingController {
    fn new(comp: ICoreWebView2CompositionController) -> Self { Self(Some(comp)) }
    fn get(&self) -> &ICoreWebView2CompositionController { self.0.as_ref().unwrap() }
    fn take(mut self) -> ICoreWebView2CompositionController { self.0.take().unwrap() }
}

impl Drop for StartingController {
    fn drop(&mut self) {
        if let Some(comp) = self.0.take() {
            // WebView2 creates and returns the controller on this STA.
            unsafe { if let Ok(ctl) = comp.cast::<ICoreWebView2Controller>() { let _ = ctl.Close(); } }
        }
    }
}

fn start_script(comp: &ICoreWebView2CompositionController, wake: bool) -> Result<StartupResult<()>, String> {
    let (tx, rx) = mpsc::channel();
    // Install the bridge before navigating to the shell page.
    unsafe {
        comp.cast::<ICoreWebView2Controller>().and_then(|ctl| ctl.CoreWebView2()).and_then(|core| {
            core.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(format!("Object.defineProperty(window, 'ipc', {{ value: Object.freeze({{ postMessage: s => window.chrome.webview.postMessage(s) }}) }}); {SIZED_SCRIPT}")),
                &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |err, _id| {
                    complete(tx, err.map_err(|e| format!("WebView2 script: {e}")), wake);
                    Ok(())
                })),
            )
        }).map_err(|e| format!("WebView2 script: {e}"))?;
    }
    Ok(rx)
}

enum Startup {
    Deferred(StartupResult<()>),
    Environment(StartupResult<ICoreWebView2Environment>),
    Controller(ICoreWebView2Environment, Vec<HWND>, StartupResult<StartingController>),
    Script(ICoreWebView2Environment, Vec<HWND>, StartingController, StartupResult<()>),
}

/// Drive WebView2 startup from the ordinary UI loop. Completion handlers only post a wake;
/// they never dispatch a nested Windows message loop inside a command or a frame.
pub(crate) struct LayerStartup {
    parent: HWND,
    bg: Rgb,
    stage: Startup,
    started: Instant,
}

pub(crate) struct ReadyLayer {
    parent: HWND,
    env: ICoreWebView2Environment,
    before: Vec<HWND>,
    comp: StartingController,
}

impl LayerStartup {
    pub(crate) fn start(cx: &mut Cx<'_, Msg>, bg: Rgb) -> Result<Self, String> {
        let parent = LayerWeb::parent_window(cx)?;
        let delay = crate::automation::enabled().then(|| std::env::var("MDMAIL_DEMO_WEBVIEW_START_DELAY_MS").ok())
            .flatten().and_then(|value| value.parse::<u64>().ok()).filter(|&ms| ms > 0);
        let stage = if let Some(ms) = delay {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(ms.min(12_000)));
                complete(tx, Ok(()), true);
            });
            Startup::Deferred(rx)
        } else {
            Self::initial(parent, bg)?
        };
        trace_start("reader", "requested");
        Ok(Self { parent, bg, stage, started: Instant::now() })
    }

    fn initial(parent: HWND, bg: Rgb) -> Result<Startup, String> {
        if let Some(env) = ENV.with(|e| e.borrow().clone()) {
            Self::controller(parent, bg, env)
        } else {
            Ok(Startup::Environment(start_environment(true)?))
        }
    }

    fn controller(parent: HWND, bg: Rgb, env: ICoreWebView2Environment) -> Result<Startup, String> {
        let before = keyboard_windows(parent);
        let result = start_controller(&env, parent, bg, true)?;
        Ok(Startup::Controller(env, before, result))
    }

    pub(crate) fn poll(&mut self) -> Result<Option<ReadyLayer>, String> {
        let parent = self.parent;
        loop {
            self.stage = match &mut self.stage {
                Startup::Deferred(rx) => {
                    let Some(()) = take_startup(rx)? else { return Ok(None) };
                    Self::initial(parent, self.bg)?
                }
                Startup::Environment(rx) => {
                    let Some(env) = take_startup(rx)? else { return Ok(None) };
                    trace_start("reader environment", &format!("ready after {} ms", self.started.elapsed().as_millis()));
                    ENV.with(|e| *e.borrow_mut() = Some(env.clone()));
                    Self::controller(parent, self.bg, env)?
                }
                Startup::Controller(env, before, rx) => {
                    let Some(comp) = take_startup(rx)? else { return Ok(None) };
                    trace_start("reader controller", &format!("ready after {} ms", self.started.elapsed().as_millis()));
                    let done = start_script(comp.get(), true)?;
                    Startup::Script(env.clone(), before.clone(), comp, done)
                }
                Startup::Script(env, before, comp, rx) => {
                    let Some(()) = take_startup(rx)? else { return Ok(None) };
                    trace_start("reader script", &format!("ready after {} ms", self.started.elapsed().as_millis()));
                    return Ok(Some(ReadyLayer { parent, env: env.clone(), before: before.clone(),
                        comp: StartingController(comp.0.take()) }));
                }
            };
        }
    }
}

pub(crate) fn trace_start(stage: &str, detail: &str) {
    if crate::automation::enabled() && std::env::var_os("MDMAIL_DEMO_WEBVIEW_TRACE").is_some() {
        eprintln!("WebView2 startup {stage}: {detail}");
    }
}

fn take_startup<T>(rx: &StartupResult<T>) -> Result<Option<T>, String> {
    match rx.try_recv() {
        Ok(result) => result.map(Some),
        Err(mpsc::TryRecvError::Empty) => Ok(None),
        Err(mpsc::TryRecvError::Disconnected) => Err("WebView2 startup callback was dropped.".into()),
    }
}

/// For the probe: how long the last page's keyboard window was waited for, and how many new
/// ones were seen (1: registered).
pub fn keyboard_wait() -> Option<(u64, usize)> { KEYBOARD_WAIT.with(Cell::get) }

/// The direct children of `parent` of class `Chrome_WidgetWin_0` (the controllers' keyboard windows).
fn keyboard_windows(parent: HWND) -> Vec<HWND> {
    let mut out = Vec::new();
    let mut after = None;
    // SAFETY: a walk of this window's children by class name; the string is static.
    while let Ok(h) = unsafe { FindWindowExW(Some(parent), after, windows::core::w!("Chrome_WidgetWin_0"), None) } {
        if h.is_invalid() || out.len() > 256 { break; }
        out.push(h);
        after = Some(h);
    }
    out
}

/// `window.ipc.postMessage(body)` from a document at `source`.
pub type Ipc = Rc<dyn Fn(&str, &str)>;
/// A top-level navigation to `url`: true lets it go.
pub type Navigation = Rc<dyn Fn(String) -> bool>;
/// A new window asked for `url` (never made).
pub type NewWindow = Rc<dyn Fn(String)>;
/// The Files view's documents: `(method, uri)` to the reply.
pub type Serve = Rc<dyn Fn(&str, &str) -> Reply>;

/// What the page's events go to (the closures `webview.rs` makes for the windowed view too).
pub struct Hooks {
    /// The shell page, or none (the Files view navigates itself).
    pub html: Option<String>,
    /// `window.ipc.postMessage(body)` from a document at `source`.
    pub ipc: Ipc,
    /// A top-level navigation to `url`: true lets it go.
    pub navigation: Navigation,
    /// A new window asked for `url` (never made).
    pub new_window: NewWindow,
    /// The Files view's documents: `(method, uri)` to the reply, for `https://mdmail-file.localhost/*`.
    pub file: Option<Serve>,
}

/// A document the Files view serves.
pub struct Reply { pub status: u16, pub headers: Vec<(String, String)>, pub body: Body }

/// A served document's bytes: the PDF's are the preview's own (shared, not copied).
pub enum Body { Static(&'static [u8]), Owned(Vec<u8>), Shared(std::sync::Arc<Vec<u8>>) }

impl Body {
    pub fn as_slice(&self) -> &[u8] {
        match self { Body::Static(b) => b, Body::Owned(v) => v, Body::Shared(a) => a.as_slice() }
    }
}

// ---- the page's size against its slot's (resize in step) ---------------------------------------

/// How long a held frame waits for its pages to say they painted (`Cx::hold_layers`; the
/// host's own limit, `MAX_HOLD`, is longer): past it the frame goes without them.
const HOLD: Duration = Duration::from_millis(100);

/// The controller's bounds: left, top, right, bottom (device px of the window).
type Bounds = (i32, i32, i32, i32);

/// Every document of a page (the top one, not the message's frames): after its size changed,
/// from its third animation frame (by when its picture at that size has reached the screen;
/// the second was measured too soon now and then) it says the size, in device px.
const SIZED_SCRIPT: &str = "if (window.top === window) addEventListener('resize', () => { const r = devicePixelRatio, w = Math.round(innerWidth * r), h = Math.round(innerHeight * r); requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(() => window.chrome.webview.postMessage('sized:' + w + ',' + h)))); });";

/// What a page put in a slot of `slot` gets, its bounds as last given `given`: a slot that
/// grows goes to it now (at the slot's corner, which may move with it: the reader's header
/// wraps on a narrow window) and the frame waits for its picture (`hold`, when `may_hold`); a
/// slot that shrinks on a side, only moves, or may not wait goes once the frame is committed
/// (`later`), cut by its slot's clip meanwhile. (The toolkit's `Sizing::next`,
/// `examples/layers/webresize.rs`, except that a slot that only moves never holds, as the page
/// sees no `resize` then and would never say it painted, nor one that shrinks on a side.)
#[derive(Debug, Default, PartialEq, Eq)]
struct Sizing { now: Option<Bounds>, hold: Option<(i32, i32)>, later: Option<Bounds> }

fn sizing(slot: Bounds, given: Bounds, may_hold: bool) -> Sizing {
    let (sw, sh) = (slot.2 - slot.0, slot.3 - slot.1);
    let (gw, gh) = (given.2 - given.0, given.3 - given.1);
    if slot == given || sw <= 0 || sh <= 0 { return Sizing::default(); }
    // only a slot that grows and does not shrink on the other side holds: a frame held while
    // the window narrows shows the last committed frame's pixels, wider than the window now
    // (S3 measured the page past its edge so), and a width that shrinks needs no wait
    let grows = (sw > gw || sh > gh) && sw >= gw && sh >= gh;
    if !(may_hold && grows) { return Sizing { now: None, hold: None, later: Some(slot) }; }
    Sizing { now: Some(slot), hold: Some((sw, sh)), later: None }
}

/// Whether the size a page says it painted is the one waited for (within the rounding of
/// CSS px times the scale). In i64: no size overflows it.
fn painted(want: (i32, i32), got: (i32, i32), scale: f32) -> bool {
    let near = i64::from((scale.ceil() as i32).max(1));
    let off = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs();
    off(want.0, got.0) <= near && off(want.1, got.1) <= near
}

/// `w,h` of a page's `sized:` message, each 1 to 65535 device px (a window's most).
fn parse_sized(s: &str) -> Option<(i32, i32)> {
    let (w, h) = s.split_once(',')?;
    let dim = |v: &str| v.trim().parse::<i32>().ok().filter(|v| (1..=65_535).contains(v));
    Some((dim(w)?, dim(h)?))
}

/// How many holds in a row may run out on a page before it is no longer waited for: a page that
/// is slow (a loaded machine: 100 to 600 ms measured) would otherwise hold every frame of a
/// resize for the whole [`HOLD`], and the window's own pixels (toolbar, list) would trail the
/// border at some 10 frames a second.
const MISSES: u32 = 2;
/// How long the window keeps its size before a page that missed [`MISSES`] holds is waited for
/// again.
const STILL: Duration = Duration::from_secs(1);

/// Whether a page may hold the frame, by the holds it let run out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Patience {
    /// Holds in a row that ran out on this page.
    misses: u32,
    /// The last put at which the window's size (or the slot's width: the divider) changed.
    changed_at: Option<Instant>,
}

impl Patience {
    /// At a put (`now`; `changed`: the window's size or the slot's width changed since the last
    /// one): whether the page may hold. A page that missed [`MISSES`] holds in a row may again
    /// once the window kept its size for [`STILL`].
    fn may_hold(&mut self, now: Instant, changed: bool) -> bool {
        if self.changed_at.is_none_or(|t| now.saturating_duration_since(t) >= STILL) { self.misses = 0; }
        if changed { self.changed_at = Some(now); }
        self.misses < MISSES
    }

    /// A hold ran out of time on the page.
    fn missed(&mut self) { self.misses += 1; }

    /// The page said it painted what a hold waited for.
    fn answered(&mut self) { self.misses = 0; }
}

/// One page's bounds, and what its slot's frame waits for.
struct Sizer {
    ctl: ICoreWebView2Controller,
    serial: u64,
    /// The bounds as last given.
    bounds: Cell<Bounds>,
    /// Bounds that wait for the frame's commit.
    later: Cell<Option<Bounds>>,
    /// The size the held frame waits for this page to paint.
    waiting: Cell<Option<(i32, i32)>>,
    /// The page's document says when it painted: it said so for the size it has (not an older
    /// one, come after its hold ran out) since it loaded, and was not silent through a hold's
    /// whole time. Only then may a frame wait for it. A PDF never says.
    answers: Cell<bool>,
    /// The page said something (a size it painted, an older one too) since the frame was held.
    heard: Cell<bool>,
    /// The holds it let run out ([`MISSES`], [`STILL`]).
    patience: Cell<Patience>,
    /// The window's size at the page's last put (a live resize holds; a scroll does not).
    window: Cell<Option<(f32, f32)>>,
    scale: Cell<f32>,
}

thread_local! {
    static SIZERS: RefCell<Vec<Weak<Sizer>>> = const { RefCell::new(Vec::new()) };
    /// The frame a page held (`Cx::next_frame` during its draw), 0 when none, and the instant its
    /// hold runs out.
    static HELD_FRAME: Cell<u64> = const { Cell::new(0) };
    static HELD_UNTIL: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The page whose own cursor handle the window shows (`LayerWeb::show_cursor`), 0 when none;
    /// and whether it was dropped without the window at hand (`reap` puts the arrow back).
    static RAW_OWNER: Cell<u64> = const { Cell::new(0) };
    static RAW_ORPHANED: Cell<bool> = const { Cell::new(false) };
    /// For the probe: frames held, released by the pages' word, and pages that did not say in time.
    static HOLDS: Cell<(u64, u64, u64)> = const { Cell::new((0, 0, 0)) };
}

/// For the automation's `reader` probe: frames held for a page's picture, released when the
/// pages said they painted, and pages that did not say so in time.
pub fn holds() -> (u64, u64, u64) { HOLDS.with(Cell::get) }

fn count(f: impl FnOnce(&mut (u64, u64, u64))) { HOLDS.with(|h| { let mut v = h.get(); f(&mut v); h.set(v); }); }

fn sizers() -> Vec<Rc<Sizer>> {
    SIZERS.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|w| w.strong_count() > 0);
        s.iter().filter_map(Weak::upgrade).collect()
    })
}

impl Sizer {
    fn set_bounds(&self, b: Bounds) {
        if self.bounds.get() == b || b.2 <= b.0 || b.3 <= b.1 { return; }
        self.bounds.set(b);
        // SAFETY: a COM call on a live controller.
        let _ = unsafe { self.ctl.SetBounds(RECT { left: b.0, top: b.1, right: b.2, bottom: b.3 }) };
    }

    /// During the draw: the page in its slot `d` (device px); `shown` when it shows already.
    fn put(&self, cx: &mut Cx<'_, Msg>, d: Bounds, shown: bool) {
        settle(cx);
        let size = cx.size();
        let resized = self.window.replace(Some(size)).is_some_and(|w| w != size);
        self.waiting.set(None);
        if !shown {
            self.later.set(None);
            self.set_bounds(d);
            return;
        }
        let given = self.bounds.get();
        // a live resize (or a slot made wider: the reader's divider) holds; a card scrolled
        // into view grows too, but its picture is not worth the wait
        let wider = d.2 - d.0 > given.2 - given.0;
        let mut patience = self.patience.get();
        let patient = patience.may_hold(cx.now(), resized || wider);
        self.patience.set(patience);
        let may_hold = cx.layer_capabilities().hold && self.answers.get() && (resized || wider) && patient;
        let s = sizing(d, given, may_hold);
        self.later.set(s.later);
        if let Some(b) = s.now { self.set_bounds(b); }
        if let Some(size) = s.hold {
            let until = cx.now() + HOLD;
            if cx.hold_layers(until).is_ok() {
                self.waiting.set(Some(size));
                self.heard.set(false);
                if HELD_FRAME.with(|f| f.replace(cx.next_frame())) != cx.next_frame() { count(|h| h.0 += 1); }
                HELD_UNTIL.with(|u| u.set(Some(u.get().map_or(until, |t| t.min(until)))));
                // the host commits a hold that runs out without `App::presented`: the sizes
                // that wait for that commit go at this timer (`hold_timer`)
                cx.timer_at(HOLD_TIMER, until + Duration::from_millis(5));
            }
        }
    }

    /// Parked or hidden: nothing waits for the frame.
    fn rest(&self) {
        self.later.set(None);
        self.waiting.set(None);
    }
}

/// A frame drawn after a held one: the hold ended by itself (its time ran out), so what waited
/// for its commit goes.
fn settle(cx: &Cx<'_, Msg>) {
    let f = HELD_FRAME.with(Cell::get);
    if f != 0 && f != cx.next_frame() && !cx.layers_held() { committed(cx.now()); }
}

/// The timer a hold sets for just after its time (`Shell::layers_timer` hands it here).
pub const HOLD_TIMER: &str = "layers-hold";

/// [`HOLD_TIMER`]: a hold that ran out was committed by the host (no `App::presented` came for
/// it), so what waited for the commit goes now; one still held is looked at again shortly.
pub fn hold_timer(cx: &mut Cx<'_, Msg>) {
    if HELD_FRAME.with(Cell::get) == 0 { return; }
    if cx.layers_held() { cx.timer_at(HOLD_TIMER, cx.now() + Duration::from_millis(5)); } else { committed(cx.now()); }
}

/// The frame is committed (seen at `now`): the sizes that waited for it go to the pages. A page
/// a hold waited for until its time ran out missed it ([`Patience`]); one that said nothing at
/// all meanwhile holds no frame again until it says it painted the size it has. A hold
/// committed before its time by something else (a page attached or let go of) is no page's miss.
fn committed(now: Instant) {
    HELD_FRAME.with(|f| f.set(0));
    let ran_out = HELD_UNTIL.with(|u| u.take()).is_some_and(|until| now >= until);
    for s in sizers() {
        if let Some(b) = s.later.take() { s.set_bounds(b); }
        if s.waiting.take().is_some() && ran_out {
            let mut p = s.patience.get();
            p.missed();
            s.patience.set(p);
            if !s.heard.get() { s.answers.set(false); }
            count(|h| h.2 += 1);
        }
    }
}

/// After every present, repeats too (`App::presented`): a frame that is not held is committed.
pub fn presented(cx: &Cx<'_, Msg>) {
    if !cx.layers_held() { committed(cx.now()); }
}

/// Whether a page's word re-arms its holds: only a size it has now (`bounds`), not an older one
/// that comes after its hold ran out.
fn fresh(bounds: Bounds, said: (i32, i32), scale: f32) -> bool {
    painted((bounds.2 - bounds.0, bounds.3 - bounds.1), said, scale)
}

/// Page `serial` says it painted at `w` x `h` device px: once every page the held frame waits
/// for has, the frame goes.
fn page_sized(cx: &mut Cx<'_, Msg>, serial: u64, size: (i32, i32)) {
    let all = sizers();
    let Some(s) = all.iter().find(|s| s.serial == serial) else { return };
    s.heard.set(true);
    if fresh(s.bounds.get(), size, s.scale.get()) { s.answers.set(true); }
    let Some(want) = s.waiting.get() else { return };
    if !painted(want, size, s.scale.get()) { return; }
    s.waiting.set(None);
    let mut p = s.patience.get();
    p.answered();
    s.patience.set(p);
    if all.iter().any(|s| s.waiting.get().is_some()) { return; }
    if cx.release_layers() == Ok(true) { count(|h| h.1 += 1); }
    committed(cx.now());
}

/// One page as a layer.
pub struct LayerWeb {
    ctl: ICoreWebView2Controller,
    comp: ICoreWebView2CompositionController,
    core: ICoreWebView2,
    env: ICoreWebView2Environment,
    parent: HWND,
    layer: LayerId,
    /// The target's generation the page is attached to (`LayerTarget::generation`).
    attached: Cell<Option<u64>>,
    focus: Cell<Option<(ChildId, isize)>>,
    keyboard_pending: RefCell<Option<(Instant, Vec<HWND>)>>,
    /// The controller's bounds (device px of the window), and what waits for the frame.
    sizer: Rc<Sizer>,
    /// The slot in device px as last put (the pointer's origin).
    dev: Cell<(i32, i32, i32, i32)>,
    scale: Cell<f32>,
    visible: Cell<bool>,
    /// Placed in this frame's draw (`put`), and where (logical px).
    put_now: Cell<bool>,
    /// The host refused the slot in this frame (a backdrop key): not asked for again by `place`.
    refused: Cell<bool>,
    slot: Cell<Option<Rect>>,
    cursor: Rc<Cell<Cursor>>,
    /// The page's own cursor's handle (WebView2's), when the toolkit has no name for it.
    raw_cursor: Rc<Cell<Option<isize>>>,
    /// This page among the pages made (never 0): `KEYED` names the one last given the keyboard.
    serial: u64,
}

impl LayerWeb {
    /// Makes the page as a layer of the window, hidden until its first [`Self::put`].
    pub fn create(cx: &mut Cx<'_, Msg>, bg: Rgb, hooks: Hooks) -> Result<LayerWeb, String> {
        let parent = Self::parent_window(cx)?;
        let env = environment()?;
        let before = keyboard_windows(parent);
        let comp = StartingController::new(controller(&env, parent, bg)?);
        let rx = start_script(comp.get(), false)?;
        webview2_com::wait_with_pump(rx).map_err(|e| format!("WebView2 script: {e:?}"))??;
        Self::from_ready(cx, ReadyLayer { parent, env, before, comp }, hooks)
    }

    fn parent_window(cx: &mut Cx<'_, Msg>) -> Result<HWND, String> {
        let parent = cx.window().window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        }).ok_or("no window handle")?;
        // WebView2 draws into a system compositor's visual (`LayerTarget::visual`)
        let can = cx.layer_capabilities();
        if !can.embedding || !can.system { return Err("the window's layers take no system visual".into()); }
        Ok(parent)
    }

    pub(super) fn from_ready(cx: &mut Cx<'_, Msg>, ready: ReadyLayer, hooks: Hooks) -> Result<LayerWeb, String> {
        let ReadyLayer { parent, env, before, comp } = ready;
        let layer = cx.create_layer().map_err(|e| format!("layer: {e}"))?;
        match Self::setup(cx, parent, layer, env, comp.get().clone(), hooks, &before) {
            Ok(web) => {
                let _ = comp.take();
                MODE.with(|m| m.set(Mode::On));
                Ok(web)
            }
            Err(e) => {
                cx.remove_layer(layer);
                Err(e)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn setup(cx: &mut Cx<'_, Msg>, parent: HWND, layer: LayerId, env: ICoreWebView2Environment, comp: ICoreWebView2CompositionController,
        hooks: Hooks, before: &[HWND]) -> Result<LayerWeb, String> {
        let fail = |what: &str| { let what = what.to_string(); move |e: windows::core::Error| format!("WebView2 {what}: {e}") };
        let serial = SERIALS.with(|n| { n.set(n.get() + 1); n.get() });
        // SAFETY: COM calls on live objects on the thread that made them; WebView2 keeps the
        // handlers for the life of the view.
        let (ctl, core, sizer) = unsafe {
            let ctl: ICoreWebView2Controller = comp.cast().map_err(fail("controller"))?;
            let scale = cx.scale();
            let sizer = Rc::new(Sizer {
                ctl: ctl.clone(), serial, bounds: Cell::new((0, 0, 0, 0)), later: Cell::new(None), waiting: Cell::new(None),
                answers: Cell::new(false), heard: Cell::new(false), patience: Cell::new(Patience::default()), window: Cell::new(None), scale: Cell::new(scale),
            });
            SIZERS.with(|s| s.borrow_mut().push(Rc::downgrade(&sizer)));
            if let Ok(c3) = ctl.cast::<ICoreWebView2Controller3>() {
                // the window says the scale (Cx::scale), in raw pixels: the page's px are the slot's
                let _ = c3.SetShouldDetectMonitorScaleChanges(false);
                let _ = c3.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS);
                let _ = c3.SetRasterizationScale(f64::from(scale));
            }
            let _ = ctl.SetIsVisible(false);
            let core = ctl.CoreWebView2().map_err(fail("view"))?;
            // wry's settings (webview2/mod.rs `set_webview_settings`, the defaults mdmail builds with)
            let s = core.Settings().map_err(fail("settings"))?;
            s.SetIsStatusBarEnabled(false).map_err(fail("settings"))?;
            s.SetIsZoomControlEnabled(false).map_err(fail("settings"))?;
            s.SetAreDevToolsEnabled(false).map_err(fail("settings"))?;
            s.SetIsScriptEnabled(true).map_err(fail("settings"))?;
            if let Ok(s4) = s.cast::<ICoreWebView2Settings4>() { let _ = s4.SetIsGeneralAutofillEnabled(true); }
            if let Ok(s5) = s.cast::<ICoreWebView2Settings5>() { let _ = s5.SetIsPinchZoomEnabled(false); }
            if let Ok(s6) = s.cast::<ICoreWebView2Settings6>() { let _ = s6.SetIsSwipeNavigationEnabled(false); }
            let _ = s.cast::<ICoreWebView2Settings3>();
            let mut token = 0i64;
            let ipc = hooks.ipc.clone();
            core.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut source = PWSTR::null();
                args.Source(&mut source)?;
                let source = take_pwstr(source);
                let mut body = PWSTR::null();
                if args.TryGetWebMessageAsString(&mut body).is_ok() {
                    let body = take_pwstr(body);
                    // the page painted a new size (`SIZED_SCRIPT`): the window's, not the page's
                    match body.strip_prefix("sized:") {
                        Some(size) => if let Some(size) = parse_sized(size) {
                            crate::ui::post::hop(move |_, cx| page_sized(cx, serial, size));
                        },
                        None => ipc(&source, &body),
                    }
                }
                Ok(())
            })), &mut token).map_err(fail("messages"))?;
            let nav = hooks.navigation.clone();
            let loading = Rc::downgrade(&sizer);
            core.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                // refused until the address is read and allowed: a failed read lets nothing through
                args.SetCancel(true)?;
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                if nav(take_pwstr(uri)) {
                    args.SetCancel(false)?;
                    // a new document has not said yet that it paints (a PDF never does)
                    if let Some(s) = loading.upgrade() { s.answers.set(false); }
                }
                Ok(())
            })), &mut token).map_err(fail("navigation"))?;
            let new_window = hooks.new_window.clone();
            core.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                // never a window of WebView2's own, whatever the address read gives
                args.SetHandled(true)?;
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                new_window(take_pwstr(uri));
                Ok(())
            })), &mut token).map_err(fail("new windows"))?;
            if let Some(file) = hooks.file.clone() {
                core.AddWebResourceRequestedFilter(&HSTRING::from(format!("{}/*", super::FILE_ORIGIN)), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
                    .map_err(fail("file filter"))?;
                let env2 = env.clone();
                core.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let request = args.Request()?;
                    let mut uri = PWSTR::null();
                    request.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    if !uri.starts_with(&format!("{}/", super::FILE_ORIGIN)) { return Ok(()) }
                    let mut method = PWSTR::null();
                    request.Method(&mut method)?;
                    let reply = file(&take_pwstr(method), &uri);
                    // the stream's one copy of the bytes (the reply shares the preview's)
                    let stream = SHCreateMemStream(Some(reply.body.as_slice()));
                    let headers: String = reply.headers.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\r\n");
                    let reason = if reply.status == 200 { "OK" } else { "Not Found" };
                    let response = env2.CreateWebResourceResponse(stream.as_ref(), i32::from(reply.status), &HSTRING::from(reason), &HSTRING::from(headers))?;
                    args.SetResponse(&response)?;
                    Ok(())
                })), &mut token).map_err(fail("files"))?;
            }
            if let Some(html) = hooks.html.as_deref() { core.NavigateToString(&HSTRING::from(html)).map_err(fail("shell page"))?; }
            (ctl, core, sizer)
        };
        let cursor = Rc::new(Cell::new(Cursor::Default));
        let raw_cursor = Rc::new(Cell::new(None));
        let (seen, seen_raw) = (cursor.clone(), raw_cursor.clone());
        let mut token = 0i64;
        // SAFETY: as above.
        unsafe {
            comp.add_CursorChanged(&CursorChangedEventHandler::create(Box::new(move |sender, _| {
                let Some(sender) = sender else { return Ok(()) };
                let mut id = 0u32;
                sender.SystemCursorId(&mut id)?;
                let c = super::layer_input::cursor_for(id);
                // a cursor the toolkit has no name for (the page's own picture, `cursor: url()`):
                // WebView2's handle, read again at every change (WebView2 owns it)
                let raw = if super::layer_input::named_cursor(id).is_some() { None } else {
                    let mut h = HCURSOR::default();
                    sender.Cursor(&mut h).ok().map(|()| h.0 as isize).filter(|h| *h != 0)
                };
                if seen.get() != c || seen_raw.get() != raw {
                    seen.set(c);
                    seen_raw.set(raw);
                    crate::ui::post::hop(|sh, cx| sh.page_cursor_changed(cx));
                }
                Ok(())
            })), &mut token).map_err(fail("cursor"))?;
        }
        let web = LayerWeb {
            ctl, comp, core, env, parent, layer,
            attached: Cell::new(None), focus: Cell::new(None),
            keyboard_pending: RefCell::new(Some((Instant::now(), before.to_vec()))), sizer, dev: Cell::new((0, 0, 0, 0)),
            scale: Cell::new(cx.scale()), visible: Cell::new(false), put_now: Cell::new(false), refused: Cell::new(false),
            slot: Cell::new(None), cursor, raw_cursor, serial,
        };
        web.attach(cx)?;
        web.find_keyboard(cx);
        Ok(web)
    }

    /// The page goes into the layer's current target (after a make, and after the host's
    /// layers were made again: `Event::LayersRebuilt`).
    fn attach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        let target = cx.layer_target(self.layer).map_err(|e| format!("layer target: {e}"))?;
        // SAFETY: the pointer is the host's live visual, borrowed for the call (`LayerTarget`);
        // WebView2 counts it for as long as it keeps it.
        unsafe {
            let visual = IUnknown::from_raw_borrowed(&target.visual).ok_or("layer target: no visual")?;
            self.comp.SetRootVisualTarget(visual).map_err(|e| format!("root visual: {e}"))?;
        }
        self.attached.set(Some(target.generation));
        cx.commit_layers().map_err(|e| format!("commit: {e}"))
    }

    /// The host's layers were made again: the page lets go of the old target and takes the new.
    pub fn reattach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
        // SAFETY: a COM call on a live controller.
        let _ = unsafe { self.comp.SetRootVisualTarget(None) };
        self.attached.set(None);
        self.attach(cx)
    }

    /// Register the single unclaimed child that appeared during controller startup.
    /// A late child is checked again on placement, with no wait inside a frame.
    fn find_keyboard(&self, cx: &mut Cx<'_, Msg>) {
        let mut pending = self.keyboard_pending.borrow_mut();
        let Some((since, before)) = pending.as_ref() else { return };
        let found: Vec<_> = CLAIMED.with(|claimed| {
            let claimed = claimed.borrow();
            keyboard_windows(self.parent).into_iter()
                .filter(|h| !before.contains(h) && !claimed.contains(&(h.0 as isize))).collect()
        });
        let elapsed = since.elapsed();
        if found.is_empty() && elapsed < Duration::from_secs(1) { return; }
        KEYBOARD_WAIT.with(|k| k.set(Some((elapsed.as_millis() as u64, found.len()))));
        *pending = None;
        let [h] = found[..] else { return };
        let Some(raw) = std::num::NonZeroIsize::new(h.0 as isize) else { return };
        let handle: RawWindowHandle = Win32WindowHandle::new(raw).into();
        if let Ok(id) = cx.register_focus_child(handle) {
            CLAIMED.with(|c| c.borrow_mut().push(h.0 as isize));
            self.focus.set(Some((id, h.0 as isize)));
        }
    }

    pub fn core(&self) -> &ICoreWebView2 { &self.core }
    pub fn parent(&self) -> HWND { self.parent }
    pub fn controller(&self) -> &ICoreWebView2Controller { &self.ctl }
    pub fn environment(&self) -> &ICoreWebView2Environment { &self.env }

    /// During the window's draw, at the place in the frame where the page lies (over what is
    /// under it, under what is over it): the slot (logical px) over the page's ground. Shows
    /// the page and sizes it to the slot. False when the host refused (the page is not shown).
    pub fn put(&self, cx: &mut Cx<'_, Msg>, p: &mut Painter, slot: Rect, ground: Rgb) -> bool {
        self.find_keyboard(cx);
        match cx.place_layer(p, self.layer, slot, ground) {
            Ok(()) => {}
            Err(_) => { self.put_now.set(false); self.refused.set(true); self.slot.set(None); return false; }
        }
        self.put_now.set(true);
        self.slot.set(Some(slot));
        let scale = cx.scale();
        if (scale - self.scale.get()).abs() > f32::EPSILON {
            self.scale.set(scale);
            // SAFETY: a COM call on a live controller.
            unsafe { if let Ok(c3) = self.ctl.cast::<ICoreWebView2Controller3>() { let _ = c3.SetRasterizationScale(f64::from(scale)); } }
        }
        self.sizer.scale.set(scale);
        let d = p.dev_rect(slot);
        self.dev.set(d);
        // A page that shows already: WebView2 paints a new size on its own time, a picture or
        // more later. A size that grows goes now and the frame waits for the page's picture
        // (`Sizer::put`, during a live resize); else the size goes once the frame is committed
        // (`presented`), where a page that shrinks is cut by its slot meanwhile.
        self.sizer.put(cx, d, self.visible.get());
        self.set_visible(true);
        true
    }

    /// The page's layer (`Cx::layer_open_at` answers it).
    pub fn layer(&self) -> LayerId { self.layer }

    /// After the frame: what the window decided for the page. `Shown` was put in the draw
    /// (else the slot is drawn again so the next frame puts it); `Parked` keeps the page alive
    /// at the slot's size, unseen (a conversation card off screen keeps its height); `Hidden`
    /// hides it and lets the page rest.
    pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: super::Place) {
        match place {
            super::Place::Shown => {
                if !self.put_now.get() && !self.refused.get() {
                    let _ = cx.hide_layer(self.layer);
                    self.slot.set(None);
                    cx.request_redraw(slot);
                }
            }
            super::Place::Parked => {
                let _ = cx.hide_layer(self.layer);
                self.slot.set(None);
                self.sizer.rest();
                let s = self.scale.get();
                let (w, h) = ((slot.w * s).round() as i32, (slot.h * s).round() as i32);
                if w > 0 && h > 0 { self.sizer.set_bounds((-w - 4000, -h - 4000, -4000, -4000)); }
                self.set_visible(true);
            }
            super::Place::Hidden => {
                let _ = cx.hide_layer(self.layer);
                self.slot.set(None);
                self.sizer.rest();
                self.set_visible(false);
            }
        }
        self.put_now.set(false);
        self.refused.set(false);
    }

    /// Out of view for a moment (another message laying out under the reader's own ground): the
    /// layer is not drawn, but the page keeps its place and stays visible to WebView2, so it lays
    /// out and draws at full speed (a parked page, moved off the window, is slower to) and comes
    /// back in its slot with nothing to move or resize. Only a page that has a place ([`Self::can_hold`]).
    /// A resize meanwhile: the page's sizes keep going through its `Sizer` (a size that waited
    /// for a commit goes at the commit; a frame held for this page's picture is still released
    /// by its word, as the page keeps painting), and when it is put again it takes its slot's
    /// size as any page does.
    pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
        let _ = cx.hide_layer(self.layer);
        self.slot.set(None);
        self.set_visible(true);
        self.put_now.set(false);
        self.refused.set(false);
    }

    /// During the draw, a page held out of view ([`Self::hold`]) whose slot is known: it takes
    /// the slot's size now, so the message it lays out meanwhile (another header's height, an
    /// attachment row) is laid out as it will show, with no strip of ground at the reveal.
    pub fn size_held(&self, p: &Painter, slot: Rect) {
        self.sizer.later.set(None);
        self.sizer.set_bounds(p.dev_rect(slot));
    }

    /// The page has a place to be held at: it was put in a slot before.
    pub fn can_hold(&self) -> bool {
        let b = self.sizer.bounds.get();
        b.2 > b.0 && b.3 > b.1
    }

    fn set_visible(&self, on: bool) {
        if self.visible.get() == on { return; }
        // SAFETY: a COM call on a live controller.
        if unsafe { self.ctl.SetIsVisible(on) }.is_ok() { self.visible.set(on); }
    }

    /// Whether the page is visible (the Files view starts its document only then).
    pub fn visible(&self) -> bool { self.visible.get() }

    /// The slot the page was put in, while it shows (logical px).
    pub fn slot(&self) -> Option<Rect> { self.slot.get() }

    /// The page's top-left corner, device px of the window.
    pub fn origin(&self) -> (i32, i32) { let b = self.dev.get(); (b.0, b.1) }

    pub fn scale(&self) -> f32 { self.scale.get() }

    /// Shows the page's cursor: its own picture by WebView2's handle where the toolkit has no
    /// name for it, else the toolkit's; one or the other, never both (two cursors a move
    /// flicker). The page that shows its handle is kept ([`RAW_OWNER`]): when it goes, the
    /// window goes back to the arrow rather than keep a handle its WebView2 destroyed.
    pub fn show_cursor(&self, cx: &mut Cx<'_, Msg>) {
        let raw = self.raw_cursor.get().is_some_and(|h| cx.set_raw_cursor(h as *mut std::ffi::c_void));
        RAW_OWNER.with(|o| o.set(if raw { self.serial } else { 0 }));
        if !raw { cx.set_cursor(self.cursor.get()); }
    }

    /// One mouse event at `at` (device px from the page's corner, `layer_input::view_point`).
    pub fn mouse(&self, kind: MouseKind, keys: u32, data: u32, at: (i32, i32)) {
        let kind = mouse_kind(kind);
        // SAFETY: a COM call on a live controller.
        let _ = unsafe { self.comp.SendMouseInput(kind, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys as i32), data, POINT { x: at.0, y: at.1 }) };
    }

    /// Whether the keyboard is in the page: the thread's focus is its keyboard window or a
    /// window in it. When its keyboard window was not found (`find_keyboard`): the keyboard is
    /// in a window inside the host's that no other page claimed, and this page is the one it was
    /// last moved into (a press in it).
    pub fn has_keyboard(&self) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
        use windows::Win32::UI::WindowsAndMessaging::IsChild;
        // SAFETY: queries of this thread's focus and windows.
        unsafe {
            let current = GetFocus();
            if current.is_invalid() { return false; }
            let inside = |h: isize| { let w = HWND(h as *mut _); current == w || IsChild(w, current).as_bool() };
            if let Some((_, h)) = self.focus.get() { return inside(h); }
            KEYED.with(Cell::get) == self.serial && current != self.parent && IsChild(self.parent, current).as_bool()
                && !CLAIMED.with(|c| c.borrow().iter().any(|&h| inside(h)))
        }
    }

    /// The keyboard into the page (`into`), or back to the window.
    pub fn focus(&self, into: bool) {
        // SAFETY: COM and focus calls on this thread's controller and window.
        unsafe {
            if into { let _ = self.ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); }
            else { let _ = SetFocus(Some(self.parent)); }
        }
        if into { KEYED.with(|k| k.set(self.serial)); } else { KEYED.with(|k| if k.get() == self.serial { k.set(0) }); }
    }

    /// The background shown where the page has drawn nothing.
    pub fn set_background(&self, bg: Rgb) {
        // SAFETY: a COM call on a live controller.
        unsafe { if let Ok(c2) = self.ctl.cast::<ICoreWebView2Controller2>() { let _ = c2.SetDefaultBackgroundColor(colour(bg)); } }
    }

    /// Takes the page out: its visual, its controller, its layer and its keyboard window.
    pub fn forget(self, cx: &mut Cx<'_, Msg>) {
        let layer = self.layer;
        // the keyboard window is unregistered while it still lives (`Cx::unregister_child`: before
        // the window is destroyed), then the controller closes (Drop) and the layer goes
        if let Some((id, h)) = self.focus.take() {
            cx.unregister_child(id);
            CLAIMED.with(|c| c.borrow_mut().retain(|x| *x != h));
        }
        drop(self);
        RETIRED.with(|r| r.borrow_mut().retain(|(l, _)| *l != layer));
        cx.remove_layer(layer);
        let _ = cx.commit_layers();
        unshow_orphaned_cursor(cx);
    }
}

/// The page whose own cursor the window showed is gone (its WebView2 destroys the handle): the
/// window shows the arrow until the pointer says otherwise.
fn unshow_orphaned_cursor(cx: &mut Cx<'_, Msg>) {
    if RAW_ORPHANED.with(|o| o.replace(false)) { cx.set_cursor(Cursor::Default); }
}

impl Drop for LayerWeb {
    /// A page let go of without [`LayerWeb::forget`] (a session's pool dropped whole): the
    /// controller closes now, and its layer and keyboard window go at the next draw ([`reap`]).
    fn drop(&mut self) {
        // SAFETY: COM calls on a live controller.
        unsafe {
            let _ = self.comp.SetRootVisualTarget(None);
            let _ = self.ctl.Close();
        }
        let focus = self.focus.take();
        if let Some((_, h)) = focus { CLAIMED.with(|c| c.borrow_mut().retain(|x| *x != h)); }
        RETIRED.with(|r| r.borrow_mut().push((self.layer, focus.map(|f| f.0))));
        if RAW_OWNER.with(|o| o.get()) == self.serial {
            RAW_OWNER.with(|o| o.set(0));
            RAW_ORPHANED.with(|o| o.set(true));
        }
    }
}

thread_local! {
    /// Layers (and keyboard windows) of pages dropped without the window at hand.
    static RETIRED: RefCell<Vec<(LayerId, Option<ChildId>)>> = const { RefCell::new(Vec::new()) };
}

/// A page of another engine is a layer now (`win_servo.rs`): as [`LayerWeb::create`] says.
#[cfg(feature = "servo-reader")]
pub(super) fn layer_made() { MODE.with(|m| m.set(Mode::On)); }

/// A page of another engine was dropped without the window at hand: its layer goes at the
/// next draw ([`reap`]).
#[cfg(feature = "servo-reader")]
pub(super) fn retire(layer: LayerId) { RETIRED.with(|r| r.borrow_mut().push((layer, None))); }

/// At a draw: the layers of pages that were dropped go out of the window.
pub fn reap(cx: &mut Cx<'_, Msg>) {
    unshow_orphaned_cursor(cx);
    let gone = RETIRED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    if gone.is_empty() { return; }
    for (layer, focus) in gone {
        if let Some(id) = focus { cx.unregister_child(id); }
        cx.remove_layer(layer);
    }
    let _ = cx.commit_layers();
}

fn mouse_kind(k: MouseKind) -> COREWEBVIEW2_MOUSE_EVENT_KIND {
    match k {
        MouseKind::Move => COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE,
        MouseKind::Leave => COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
        MouseKind::Wheel => COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL,
        MouseKind::HWheel => COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL,
        MouseKind::Down(Btn::Left) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
        MouseKind::Up(Btn::Left) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
        MouseKind::Double(Btn::Left) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOUBLE_CLICK,
        MouseKind::Down(Btn::Right) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
        MouseKind::Up(Btn::Right) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
        MouseKind::Double(Btn::Right) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOUBLE_CLICK,
        MouseKind::Down(Btn::Middle) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN,
        MouseKind::Up(Btn::Middle) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP,
        MouseKind::Double(Btn::Middle) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOUBLE_CLICK,
        MouseKind::Down(Btn::X1 | Btn::X2) => COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_DOWN,
        MouseKind::Up(Btn::X1 | Btn::X2) => COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_UP,
        MouseKind::Double(Btn::X1 | Btn::X2) => COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_DOUBLE_CLICK,
    }
}

#[cfg(test)]
mod tests {
    use super::{fresh, painted, parse_sized, sizing, Patience, Sizing};
    use std::time::{Duration, Instant};

    #[test]
    fn a_slow_page_stops_holding_the_frame_until_the_window_keeps_its_size() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut p = Patience::default();
        assert!(p.may_hold(at(0), true));
        p.missed();
        assert!(p.may_hold(at(16), true), "one hold run out: still waited for");
        p.missed();
        // two in a row: the rest of the resize goes without waiting for it
        for ms in [32, 48, 400, 900, 1300] { assert!(!p.may_hold(at(ms), true), "{ms} ms"); }
        // nor while the window sits still for less than STILL
        assert!(!p.may_hold(at(2000), false));
        // a second after the last change: waited for again
        assert!(p.may_hold(at(2400), true));
        // an answer in between resets the count
        p.missed();
        p.answered();
        p.missed();
        assert!(p.may_hold(at(2416), true));
    }

    #[test]
    fn only_the_size_a_page_has_rearms_its_holds() {
        // the page's word for the size it has now
        assert!(fresh((0, 0, 909, 600), (909, 600), 1.0));
        // a stale size, come after its hold ran out while the window grew on
        assert!(!fresh((0, 0, 927, 610), (909, 600), 1.0));
    }

    #[test]
    fn a_growing_slot_gives_the_page_its_size_at_once_and_holds_the_frame() {
        let s = sizing((40, 60, 949, 660), (40, 60, 940, 655), true);
        assert_eq!(s, Sizing { now: Some((40, 60, 949, 660)), hold: Some((909, 600)), later: None });
    }

    #[test]
    fn a_shrinking_moving_or_unheld_slot_waits_for_the_commit() {
        let later = |slot| Sizing { now: None, hold: None, later: Some(slot) };
        assert_eq!(sizing((40, 60, 931, 650), (40, 60, 940, 655), true), later((40, 60, 931, 650)));
        // narrower and taller (the window narrows and the header unwraps): no wait
        assert_eq!(sizing((40, 60, 931, 660), (40, 60, 940, 655), true), later((40, 60, 931, 660)));
        // only moved: the page sees no resize and would never say it painted
        assert_eq!(sizing((46, 80, 946, 675), (40, 60, 940, 655), true), later((46, 80, 946, 675)));
        // moved and larger (the reader's header unwraps as the window grows): at its new corner, now
        let s = sizing((40, 32, 949, 655), (40, 60, 940, 655), true);
        assert_eq!(s, Sizing { now: Some((40, 32, 949, 655)), hold: Some((909, 623)), later: None });
        // may not hold (a scroll, a page that does not answer, no hold on this system): as before
        assert_eq!(sizing((40, 60, 949, 660), (40, 60, 940, 655), false), later((40, 60, 949, 660)));
        assert_eq!(sizing((40, 60, 940, 655), (40, 60, 940, 655), true), Sizing::default());
        assert_eq!(sizing((40, 60, 40, 655), (40, 60, 940, 655), true), Sizing::default(), "an empty slot");
    }

    #[test]
    fn the_pages_word_is_read_within_its_rounding() {
        assert_eq!(parse_sized("909,600"), Some((909, 600)));
        assert_eq!(parse_sized("909"), None);
        assert_eq!(parse_sized("a,1"), None);
        assert!(painted((909, 600), (909, 600), 1.0));
        assert!(painted((909, 600), (910, 599), 1.0));
        assert!(!painted((909, 600), (900, 600), 1.0), "an older size");
        assert!(painted((1001, 600), (999, 600), 1.5));
    }

    #[test]
    fn a_sized_word_out_of_range_is_none() {
        assert_eq!(parse_sized("1,65535"), Some((1, 65_535)));
        assert_eq!(parse_sized("0,600"), None);
        assert_eq!(parse_sized("909,-1"), None);
        assert_eq!(parse_sized("65536,600"), None);
        assert_eq!(parse_sized("-2147483648,600"), None);
        assert_eq!(parse_sized("2147483647,2147483647"), None);
        // no size overflows the comparison
        assert!(!painted((i32::MIN, i32::MAX), (i32::MAX, i32::MIN), 1.0));
        assert!(painted((i32::MAX, i32::MIN), (i32::MAX, i32::MIN), 1.0));
    }
}
