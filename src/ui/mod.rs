//! The window (docs/UI-TOOLKIT-EVAL.md U4), on the owner's toolkit `mdshared-ui` (its `host`:
//! one undecorated window, its loop, its timers and the worker proxy). U4a is the shell: the
//! title row with the search field, the rail, the sidebar with the account switcher and the
//! folder tree (folding to an icon strip), the splitters, light and dark, the window's place,
//! the timer service, the worker -> UI path, the demo data source and the automation channel's
//! window commands. The message list and the reader are labelled empty panes until U4b.
//!
//! * `window`: the `host::App` (events, drawing, the automation commands);
//! * `layout`: where everything goes, and the sizes kept between runs;
//! * `metrics`: every size and colour, in one value;
//! * `folder_tree`: the folder rows on `outline::Outline`;
//! * `list`: the message list on `sections` (U4b); `reader_pane`: the read-only reader (U4b);
//! * `signin`: the sign-in screen (U4b);
//! * `timers`: the named debounces and ticks; `post`: the worker -> UI path;
//! * `demo`: generated accounts, folders and mail (`MDMAIL_DEMO=1`, automation only);
//! * `shot`: the screenshot writer; `icons`: the line icons;
//! * `background`: automation windows never take focus or come to the front;
//! * `webview`: the reader's HTML view, a WebView2 child (U5); `actions`: what the reader's
//!   buttons, menus and keys do to the list, the counts and the server (U5);
//! * `desk`: the tray icon, taskbar badge and what a notification asks for (U5; run by
//!   `window::system`).
pub mod actions;
pub mod tokens;
pub mod admin_page;
pub(crate) mod assistant_settings;
pub mod background;
pub mod body_menu;
pub mod composer;
mod composer_dialog;
mod composer_format;
mod composer_rich;
mod composer_spell;
pub(crate) mod composer_writing;
mod confirm;
pub mod dialog;
pub mod code_dialog;
pub mod contacts_page;
pub mod ctxtarget;
pub mod files_page;
pub mod calendar_page;
pub mod calendar_editor;
mod calendar_dropdown;
pub mod cal_dialogs;
pub mod demo_cal;
pub mod task_panel;
pub mod repeat_dialog;
pub mod demo;
pub mod demo_admin;
pub mod demo_mock;
pub mod desk;
pub mod elevation;
pub mod empty;
pub mod caret;
pub mod fieldstyle;
pub mod fx;
pub mod kit;
pub mod framerec;
pub mod folder_tree;
pub mod icons;
pub mod layout;
pub mod list;
mod senders;
pub(crate) mod demo_senders;
pub mod metrics;
pub mod popup;
pub mod press;
pub mod post;
pub mod reader_pane;
pub mod thread_view;
pub mod shot;
pub mod settings_page;
mod selection;
pub mod signin;
pub mod skeleton;
pub mod states;
pub mod conn;
pub mod textin;
pub mod timers;
pub mod tips;
pub mod webview;
#[cfg(all(target_os = "linux", feature = "linux-web"))]
mod linux_host;
pub mod window;


/// The window's size at first and its least size, logical px.
pub const SIZE: (f32, f32) = (1280.0, 800.0);
pub const MIN_SIZE: (f32, f32) = (520.0, 480.0);

/// What a worker (or the automation listener) hands the UI thread (see `post`).
pub enum Msg {
    /// A line of the automation channel and where its answer goes.
    Automation(String, std::sync::mpsc::Sender<String>),
    /// Work for the UI thread: a load that landed, a session that came up.
    Run(Box<dyn FnOnce(&mut window::Shell, &mut mdshared_ui::host::Cx<'_, Msg>) + Send>),
    #[cfg(unix)]
    Instance(crate::instance::Request),
    /// A batch of avatar worker answers is ready.
    SenderPictures,
    /// Input or lifecycle events queued from the popped-out composer window.
    PopoutEvents,
    /// Repaint the popped-out composer window after a frame that marked it dirty.
    PopoutDraw,
    /// End the program (the automation channel's `tray quit`).
    Quit,
}

/// Both the early loopback listener and Launch Services can post before the UI attaches.
#[cfg(unix)]
pub(crate) fn receive_instance_request(request: crate::instance::Request) -> bool {
    post::post(Msg::Instance(request))
}

#[cfg(target_os = "macos")]
pub(crate) fn receive_desktop_link(value: &str) -> bool {
    if !crate::protocol_links::accepts(value) { return false; }
    receive_instance_request(crate::instance::Request::Link(value.to_owned()))
}

#[cfg(target_os = "macos")]
pub(crate) fn receive_desktop_notification(
    activation: crate::notify::Activation, reminder: Option<crate::platform::macos::ReminderTarget>,
) {
    post::hop(move |shell, cx| shell.queue_desktop_notification(cx, activation, reminder));
}

/// Opens the window and runs it until it closes. `demo`: the demo data source instead of the
/// remembered session (see `demo::enabled`).
pub fn run(demo: bool) -> std::io::Result<()> {
    // toasts and the taskbar group under the installed app's id (a test run keeps out of it)
    #[cfg(windows)]
    if !crate::automation::enabled() { crate::platform::win::set_process_app_id(); }
    // the toolkit's own shadows (toasts, the palette, the Settings dropdown, date pickers) at
    // mdmail's strength, as `elevation` casts the rest
    elevation::install();
    #[cfg(target_os = "macos")]
    crate::platform::macos::initialize();
    let shell = window::Shell::new(demo);
    let config = mdshared_ui::host::Config::new("mdmail")
        .size(SIZE.0, SIZE.1)
        .min_size(MIN_SIZE.0, MIN_SIZE.1)
        .app_id("mdmail")
        .file_drop_points(true)
        .icon_png(include_bytes!("../../packaging/icons/mdmail-64.png"))
        .dark(shell.dark())
        // Mail and file previews use native children when the host can embed them.
        .native_children(cfg!(any(windows, target_os = "macos", feature = "linux-web")))
        // a test's window never takes the keyboard or comes to the front (`background`)
        .background(background::wanted());
    // Windows: the message pages as composition layers (`webview/win_layer.rs`): menus,
    // tooltips and dialogs draw over the live page. Not while a screen reader runs (S9).
    #[cfg(windows)]
    let config = {
        let layers = webview::win_layer::wanted_at_start();
        webview::win_layer::configure(layers);
        config.layers(layers)
    };
    // Linux and macOS with Servo opt-in: enable composition layers only when Servo is selected.
    #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "servo-reader"))]
    let config = config.layers(webview::servo::wanted());
    // Start Servo initialization off the UI thread with a bounded timeout so the window stays
    // responsive and uses the system reader until Servo is ready (SL-02/SM-02).
    #[cfg(feature = "servo-reader")]
    webview::servo::warm_up();
    #[cfg(all(target_os = "linux", feature = "linux-web"))]
    let res = linux_host::run(config, shell);
    #[cfg(not(all(target_os = "linux", feature = "linux-web")))]
    let res = mdshared_ui::host::run(config, shell);
    post::close();
    // later launches no longer find this instance for their mailto: links
    crate::instance::cleanup();
    // mail writes still on their way get a short time to reach the server; what could not is
    // not done (the next start shows the server's state) and the user is told (`writeq`)
    let left = crate::writeq::global().drain(std::time::Duration::from_secs(3));
    if left > 0 { crate::writeq::tell_not_sent(left); }
    // Stop the Servo engine thread (bounded) after drafts, settings and queued writes have
    // flushed so SpiderMonkey tears down before `exit()` runs shared-library C++ destructors.
    #[cfg(feature = "servo-reader")]
    let _ = webview::servo::shutdown();
    #[cfg(unix)]
    {
        crate::platform::unix_instance::release();
        if res.is_ok() { crate::updater::restart_after_quit()?; }
    }
    res.map_err(std::io::Error::other)
}
