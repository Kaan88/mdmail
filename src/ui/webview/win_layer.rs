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
//! When this is used: [`configure`] at start (the window is made with `Config::layers`) and no
//! screen reader running (WebView2's `AutomationProvider` cannot be put into the window's
//! AccessKit tree: see `docs/webview-seams.md` S9), and while no layer failed. [`give_up`] turns
//! it off for the rest of the run; the window then makes every page a windowed one again.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;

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
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SystemParametersInfoW, SPI_GETSCREENREADER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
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
                let _ = tx.send(err.and_then(|()| env.ok_or_else(|| windows::core::Error::from(E_POINTER))));
                Ok(())
            })),
        )
        .map_err(|e| format!("WebView2 environment: {e}"))?;
    }
    let env = webview2_com::wait_with_pump(rx).map_err(|e| format!("WebView2 environment: {e:?}"))?.map_err(|e| format!("WebView2 environment: {e}"))?;
    ENV.with(|e| *e.borrow_mut() = Some(env.clone()));
    Ok(env)
}

fn colour(c: Rgb) -> COREWEBVIEW2_COLOR { COREWEBVIEW2_COLOR { A: 255, R: c[0], G: c[1], B: c[2] } }

/// The composition controller in `parent`, its background `bg` from before it exists (no white
/// frame), made while this thread's messages are pumped (as wry makes its controller).
fn controller(env: &ICoreWebView2Environment, parent: HWND, bg: Rgb) -> Result<ICoreWebView2CompositionController, String> {
    let (tx, rx) = mpsc::channel();
    let handler = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(move |err, comp| {
        let _ = tx.send(err.and_then(|()| comp.ok_or_else(|| windows::core::Error::from(E_POINTER))));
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
    webview2_com::wait_with_pump(rx).map_err(|e| format!("WebView2 composition controller: {e:?}"))?.map_err(|e| format!("WebView2 composition controller: {e}"))
}

/// This thread's messages pumped for about `d` (a thread posts a message to end the wait).
fn pump_for(d: std::time::Duration) {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_NULL};
    // SAFETY: the id of this thread.
    let me = unsafe { GetCurrentThreadId() };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        std::thread::sleep(d);
        let _ = tx.send(());
        // SAFETY: a message with no window to the thread that waits; WM_NULL does nothing.
        let _ = unsafe { PostThreadMessageW(me, WM_NULL, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0)) };
    });
    let _ = webview2_com::wait_with_pump(rx);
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
    /// Device px of the window: the controller's bounds.
    bounds: Cell<(i32, i32, i32, i32)>,
    /// The slot in device px as last put (the pointer's origin), and bounds that wait for the
    /// frame's present (`presented`).
    dev: Cell<(i32, i32, i32, i32)>,
    pending: Cell<Option<(i32, i32, i32, i32)>>,
    scale: Cell<f32>,
    visible: Cell<bool>,
    /// Placed in this frame's draw (`put`), and where (logical px).
    put_now: Cell<bool>,
    /// The host refused the slot in this frame (a backdrop key): not asked for again by `place`.
    refused: Cell<bool>,
    slot: Cell<Option<Rect>>,
    cursor: Rc<Cell<Cursor>>,
    /// This page among the pages made (never 0): `KEYED` names the one last given the keyboard.
    serial: u64,
}

impl LayerWeb {
    /// Makes the page as a layer of the window, hidden until its first [`Self::put`].
    pub fn create(cx: &mut Cx<'_, Msg>, bg: Rgb, hooks: Hooks) -> Result<LayerWeb, String> {
        let parent = cx.window().window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        }).ok_or("no window handle")?;
        let layer = cx.create_layer().map_err(|e| format!("layer: {e}"))?;
        match Self::make(cx, parent, layer, bg, hooks) {
            Ok(web) => {
                MODE.with(|m| m.set(Mode::On));
                Ok(web)
            }
            Err(e) => {
                cx.remove_layer(layer);
                Err(e)
            }
        }
    }

    fn make(cx: &mut Cx<'_, Msg>, parent: HWND, layer: LayerId, bg: Rgb, hooks: Hooks) -> Result<LayerWeb, String> {
        let env = environment()?;
        let before = keyboard_windows(parent);
        let comp = controller(&env, parent, bg)?;
        let made = Self::setup(cx, parent, layer, env, comp.clone(), hooks, &before);
        if made.is_err() {
            // a controller that is not kept is closed, not left to its last reference
            // SAFETY: COM calls on the live controller just made.
            unsafe {
                let _ = comp.SetRootVisualTarget(None);
                if let Ok(ctl) = comp.cast::<ICoreWebView2Controller>() { let _ = ctl.Close(); }
            }
        }
        made
    }

    #[allow(clippy::too_many_arguments)]
    fn setup(cx: &mut Cx<'_, Msg>, parent: HWND, layer: LayerId, env: ICoreWebView2Environment, comp: ICoreWebView2CompositionController,
        hooks: Hooks, before: &[HWND]) -> Result<LayerWeb, String> {
        let fail = |what: &str| { let what = what.to_string(); move |e: windows::core::Error| format!("WebView2 {what}: {e}") };
        // SAFETY: COM calls on live objects on the thread that made them; WebView2 keeps the
        // handlers for the life of the view.
        let (ctl, core) = unsafe {
            let ctl: ICoreWebView2Controller = comp.cast().map_err(fail("controller"))?;
            let scale = cx.scale();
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
            // window.ipc, as wry defines it
            // (waited for, as wry waits: the shell page must not load before it is in place)
            let (tx, rx) = mpsc::channel();
            core.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from("Object.defineProperty(window, 'ipc', { value: Object.freeze({ postMessage: s => window.chrome.webview.postMessage(s) }) });"),
                &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |err, _id| {
                    let _ = tx.send(err);
                    Ok(())
                })),
            ).map_err(fail("script"))?;
            webview2_com::wait_with_pump(rx).map_err(|e| format!("WebView2 script: {e:?}"))?.map_err(fail("script"))?;
            let ipc = hooks.ipc.clone();
            core.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut source = PWSTR::null();
                args.Source(&mut source)?;
                let source = take_pwstr(source);
                let mut body = PWSTR::null();
                if args.TryGetWebMessageAsString(&mut body).is_ok() { ipc(&source, &take_pwstr(body)); }
                Ok(())
            })), &mut token).map_err(fail("messages"))?;
            let nav = hooks.navigation.clone();
            core.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                // refused until the address is read and allowed: a failed read lets nothing through
                args.SetCancel(true)?;
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                if nav(take_pwstr(uri)) { args.SetCancel(false)?; }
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
            (ctl, core)
        };
        let cursor = Rc::new(Cell::new(Cursor::Default));
        let seen = cursor.clone();
        let mut token = 0i64;
        // SAFETY: as above.
        unsafe {
            comp.add_CursorChanged(&CursorChangedEventHandler::create(Box::new(move |sender, _| {
                let Some(sender) = sender else { return Ok(()) };
                let mut id = 0u32;
                sender.SystemCursorId(&mut id)?;
                let c = super::layer_input::cursor_for(id);
                if seen.get() != c {
                    seen.set(c);
                    crate::ui::post::hop(|sh, cx| sh.page_cursor_changed(cx));
                }
                Ok(())
            })), &mut token).map_err(fail("cursor"))?;
        }
        let web = LayerWeb {
            ctl, comp, core, env, parent, layer,
            attached: Cell::new(None), focus: Cell::new(None), bounds: Cell::new((0, 0, 0, 0)), dev: Cell::new((0, 0, 0, 0)), pending: Cell::new(None),
            scale: Cell::new(cx.scale()), visible: Cell::new(false), put_now: Cell::new(false), refused: Cell::new(false),
            slot: Cell::new(None), cursor, serial: SERIALS.with(|n| { n.set(n.get() + 1); n.get() }),
        };
        web.attach(cx)?;
        web.find_keyboard(cx, before);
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

    /// The controller's keyboard window, registered as a focus child: the one `Chrome_WidgetWin_0`
    /// child of the window that came with this controller. Pages are made one at a time (the
    /// make waits for its controller), so a window that was not there before this make and that
    /// no page claimed is this controller's; it is waited for (the messages pumped) for up to a
    /// second. Two such windows, or none, register nothing: the page's keyboard then reads as
    /// the window losing the keyboard, never as another page's.
    fn find_keyboard(&self, cx: &mut Cx<'_, Msg>, before: &[HWND]) {
        let claimed = CLAIMED.with(|c| c.borrow().clone());
        let fresh = || -> Vec<HWND> {
            keyboard_windows(self.parent).into_iter().filter(|h| !before.contains(h) && !claimed.contains(&(h.0 as isize))).collect()
        };
        let mut found = fresh();
        let t0 = std::time::Instant::now();
        while found.is_empty() && t0.elapsed() < std::time::Duration::from_secs(1) {
            pump_for(std::time::Duration::from_millis(15));
            found = fresh();
        }
        KEYBOARD_WAIT.with(|k| k.set(Some((t0.elapsed().as_millis() as u64, found.len()))));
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
        let d = p.dev_rect(slot);
        self.dev.set(d);
        // A page that shows already is sized after the frame's present (`presented`): WebView2
        // draws and commits on its own, and sized during the draw it could show its new size a
        // frame before the window's pixels and the slot's clip move with the frame. Late, a page
        // that shrinks is cut by its slot and one that grows shows its own ground at the edge.
        if self.visible.get() { if self.bounds.get() != d { self.pending.set(Some(d)); } } else { self.set_bounds(d); }
        self.set_visible(true);
        true
    }

    /// The frame was presented: a size that waited for it goes to the page.
    pub fn presented(&self) {
        if let Some(b) = self.pending.take() { self.set_bounds(b); }
    }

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
                let s = self.scale.get();
                let (w, h) = ((slot.w * s).round() as i32, (slot.h * s).round() as i32);
                if w > 0 && h > 0 { self.set_bounds((-w - 4000, -h - 4000, -4000, -4000)); }
                self.set_visible(true);
            }
            super::Place::Hidden => {
                let _ = cx.hide_layer(self.layer);
                self.slot.set(None);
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
    pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
        let _ = cx.hide_layer(self.layer);
        self.slot.set(None);
        self.set_visible(true);
        self.put_now.set(false);
        self.refused.set(false);
    }

    /// The page has a place to be held at: it was put in a slot before.
    pub fn can_hold(&self) -> bool {
        let b = self.bounds.get();
        b.2 > b.0 && b.3 > b.1
    }

    fn set_bounds(&self, b: (i32, i32, i32, i32)) {
        if self.bounds.get() == b || b.2 <= b.0 || b.3 <= b.1 { return; }
        self.bounds.set(b);
        // SAFETY: a COM call on a live controller.
        let _ = unsafe { self.ctl.SetBounds(RECT { left: b.0, top: b.1, right: b.2, bottom: b.3 }) };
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

    /// The cursor the page asks for.
    pub fn cursor(&self) -> Cursor { self.cursor.get() }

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
    }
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
    }
}

thread_local! {
    /// Layers (and keyboard windows) of pages dropped without the window at hand.
    static RETIRED: RefCell<Vec<(LayerId, Option<ChildId>)>> = const { RefCell::new(Vec::new()) };
}

/// At a draw: the layers of pages that were dropped go out of the window.
pub fn reap(cx: &mut Cx<'_, Msg>) {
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
