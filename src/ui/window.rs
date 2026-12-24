//! The shell window: the toolkit host's `App`. It keeps the view state (the session, the
//! accounts, the folder tree, the splitters, the focus), turns the host's events into changes of
//! it, and draws it. Work that blocks (a restore, a folder or list load) runs on a worker and
//! comes back through `post::hop`; the window never waits.
//!
//! U4b: the message list (`list`), the reader (`reader_pane`), the search, and the sign-in
//! screen (`signin`). The account switcher's "Add account", "Manage accounts" and "Unified
//! inbox" still only say so. U5: the reader's HTML view, banners, actions, menus, picker,
//! composer placeholder and attachments are in `reading` (window/reading.rs); the tray, badge,
//! notifications, reminders and server notices are in `system` (window/system.rs).
mod centre;
mod assistant_panel;
mod compose_win;
mod composing;
mod dock;
pub(super) mod file_drop;
mod contacts_view;
mod admin_view;
mod files_view;
mod calendar_view;
mod list_head;
mod motion;
mod motion_settings;
mod preload;
mod overlays;
mod reading;
mod page_scroll;
mod scheduled;
mod msgtemplate;
mod body_ctx;
mod searching;
mod settings_view;
mod all_mail_settings;
mod system;
mod tips;
mod status;
use crate::ui::tokens as tk;
use status::{says, AsStatus, Status, StatusAction, UndoOp};
mod toasts;
mod undoing;
mod folder_menu;
mod folder_settings;
mod mail_transfer;
mod copy_account;
mod textboxes;
mod thread_web;
mod page_keys;
// the message pages as composition layers (Windows, and Linux/macOS with Servo)
#[cfg(any(windows, feature = "servo-reader"))]
mod layers;
mod winmenu;
#[cfg(test)]
mod safety_tests;

use crate::ui::textin::UndoPass;
use list_head::{HeadPart, SelAct, Tab};
use reading::{InstantBody, Pick};
use searching::SearchUi;
mod reader_actions;
mod tag_new;
mod connection;

#[cfg(test)]
pub(crate) fn restore_conversation_for_test(client: &Arc<jmap::Client>, plan: crate::mail::ApplyPlan) -> Result<usize, String> {
    let patches = plan.restore_patches.into_iter().map(|(id, mut patch)| {
        patch["__restoreDestination"] = plan.restore_destinations[&id].clone();
        (id, patch)
    }).collect::<Vec<_>>();
    let ids = patches.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
    let (tx, rx) = std::sync::mpsc::channel();
    reader_actions::queue_restore(crate::writeq::global(), client, client.login_key(), &ids, patches,
        reader_actions::RestoreGuard::Conversation, |_| None, move |r| { let _ = tx.send(r); })?;
    rx.recv_timeout(Duration::from_secs(15)).map_err(|e| e.to_string())?
}
use super::folder_tree::{FolderTree, Key};
use super::ctxtarget;
use super::layout::{self, Frame, RailItem};
use super::list::{self as mlist, Hit, MessageList};
use super::popup::{self, Popups};
use super::metrics::{dark_from, Colours, Metrics};
use super::reader_pane::{self as rp, MarkRead, Reader, Tool, ToolbarAt};
use super::signin::{self, Attempt, SignIn};
use super::timers::{refresh_for, Change, Timer, Timers};
use super::{background, demo, icons, kit, post, shot, skeleton, states, Msg};
use crate::{app, jmap, mail, settings};
use mdshared_ui::chrome::WinButton;
#[cfg(not(target_os = "macos"))]
use mdshared_ui::chrome;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::cursor::Cursor;
use mdshared_ui::focus::{self, Focus};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::host::{App, Button, Cx, Event, KeyPress};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::menu::{self, Item, MarkedItem, Menu};
use mdshared_ui::outline;
use mdshared_ui::rows::Nav;
use mdshared_ui::splitter::{self, Axis, Side, Splitter};
use mdshared_ui::textfield::{FieldInput, FieldOutcome};
use mdshared_ui::{glyph, platform, window_state};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The setting that shows the sidebar's account head (lane C's settings row; off by default).
const HEAD_KEY: &str = "sidebarAccountHead";

/// The least time between two asks for the mail storage.
const STORAGE_EVERY: Duration = Duration::from_secs(60);

/// The demo messages opened so far (with the demo's artificial latency, the first open pays it).
fn demo_opened() -> &'static std::sync::Mutex<HashSet<String>> {
    static S: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// What has the keyboard: the panes F6 moves between (`G*`) and the stops inside them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fid {
    EmptyAction,
    TransferCancel,
    GTitle, GRail, GSide, GList, GReader, GAssistant, GSign,
    Search, Rail(RailItem), Head, Compose, Tree, Fold, List, Reader, Assistant, AssistantDrawer,
    /// A part of the sign-in form.
    Sign(signin::Part),
    /// A part of the composer.
    Comp(super::composer::Part),
    WritingCard,
    Writing(super::composer_writing::Control),
    AssistantSettingsCard,
    AssistantSetting(assistant_panel::AssistantSetting),
    /// The Files view, or the composer's Files picker over it.
    Files,
    /// The Calendar screen.
    Calendar,
    /// The Files view's sidebar, the Contacts view and its sidebar.
    FilesSide, Contacts, ContactsSide,
    /// The settings page (U8).
    Settings,
    /// The Stalwart admin view and its sidebar (`window/admin_view.rs`).
    Admin, AdminSide,
    /// A part of the list's head or selection bar.
    ListHead(HeadPart),
    RowActions,
    ReaderTool(Tool),
    ReaderDetails,
    /// The icon-only buttons of the Calendar, Contacts or Files page: one stop, the arrows move
    /// between them (`window/tips.rs`, `page_tools_key`).
    PageTools,
}

/// What the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Title,
    Caption(WinButton),
    Search,
    Rail(RailItem),
    Head,
    Compose,
    /// A row of the folder tree, by its index in `outline.visible()`.
    TreeRow(usize),
    Fold,
    /// A button of the folded strip, by its index in `FolderTree::strip`.
    Strip(usize),
    SideGrip,
    ListGrip,
    /// A row of the message list, by its position.
    ListRow(usize),
    RowControl(usize, mlist::RowAction),
    /// A button of the reader's toolbar.
    Tool(Tool),
    AssistantDrawer,
    /// Another part of the reader (banner buttons, cards, conversation rows).
    Part(rp::Part),
    /// A part of the sign-in form.
    Sign(signin::Part),
    /// A part of the composer.
    Comp(super::composer::Part),
    /// The status line's Undo link (undo send).
    Undo,
    RetryUndoSend(u64),
    /// The Undo link of a mail action's toast (its entry on the undo stack).
    UndoMail(u64),
    /// The action link of the status line's toast (Retry).
    StatusAction(u64),
    /// The close button of a toast (its key).
    ToastClose(u64),
    ToastBody(u64),
    OverlayBody,
    /// A part of the list's head or selection bar.
    ListHead(HeadPart),
    /// The empty list's button ("Go to Archive").
    EmptyAction,
    /// "Retry now" / "Try again" of the error pane.
    RetryNow,
}

/// The kit's key for a target of the window (its hover and press motion).
fn target_key(t: Target) -> u64 { kit::key(("target", format!("{t:?}"))) }

/// Where the list's rows come from in the demo (the server path keeps its own filter).
#[derive(Clone, Debug, PartialEq)]
enum DemoList {
    Folder(String),
    /// A search's hits, as (folder, index) pairs (`demo::search`).
    Search { account: usize, hits: Vec<(String, usize)> },
}

/// The account switcher's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Acct { Switch(usize), Add, Manage, Unified, SignOut }

/// The session the window shows.
enum Session {
    /// The demo data source, on this account.
    Demo { account: usize },
    /// A remembered session is being restored.
    Restoring,
    Live { client: Arc<jmap::Client> },
    /// No session: the sign-in placeholder, with the restore's status line.
    SignIn(String),
}

/// Only the forms survive a rejected session. Account lists and permissions are read again.
struct RejectedEditors {
    view: RailItem,
    contact: Option<Box<super::contacts_page::editor::Editor>>,
    event: Option<Box<super::calendar_editor::Editor>>,
}

/// An account in the switcher.
#[derive(Clone, Debug, PartialEq)]
struct Account {
    name: String,
    email: String,
    unread: i64,
    login: crate::oauth::LoginId,
    needs_attention: bool,
    demo_index: Option<usize>,
}

impl Account {
    fn from_saved(saved: crate::oauth::SavedLogin) -> Self {
        let email = saved.id.user.clone();
        let name = if email.trim().is_empty() { "Unknown account".into() } else { email.clone() };
        Self { name, email, unread: 0, login: saved.id, needs_attention: saved.needs_attention, demo_index: None }
    }
}

struct CheckedReader {
    generation: u64,
    id: String,
    conversation: Option<super::thread_view::CardView>,
    scroll: f64,
}

pub struct Shell {
    m: Metrics,
    #[cfg(target_os = "macos")]
    windowed_title_inset: std::cell::Cell<f32>,
    col: Colours,
    /// The "theme" setting as read at start (or set by the automation channel).
    theme: String,
    system_dark: Option<bool>,
    demo: bool,
    /// Automation mode: the window never takes focus or comes to the front (`background`).
    background: bool,
    session: Session,
    ai: assistant_panel::Panel,
    assistant_configured: bool,
    accounts: Vec<Account>,
    old_signins: bool,
    /// A switch to another live account is running on its worker (a second one waits), and the
    /// message to open once it lands.
    switching: bool,
    switch_status: String,
    /// The status line is the switch's own line (pinned: no toast time, cleared when it ends).
    switch_line: bool,
    /// The Esc hint is on the line (a slow switch), and when the switch began (None: no hint wanted).
    switch_hint: bool,
    switch_since: Option<std::time::Instant>,
    switch_then: Option<crate::notify::MailRef>,
    switch_settings_tab: Option<String>,
    /// A reply or forward of another login's message waits for that login to come up (`composing::answer_in_owner_login`).
    answer_then: Option<(String, super::actions::Kind)>,
    active: usize,
    shared: crate::Shared,
    tree: FolderTree,
    tree_scroll: f32,
    strip_scroll: f32,
    /// The folder tree's scrollbar, and the strip it ran in when last drawn (none: no tree).
    tree_bar: kit::scroll::Scroll,
    tree_bar_at: Option<Rect>,
    /// The list's rows as last drawn (none: no rows), for its scrollbar.
    list_bar_at: Option<Rect>,
    /// The folder whose list is loaded.
    open: Option<String>,
    /// The mail page's list as it was left (a rail switch, `open_calendar`): the ids of all
    /// the rows it had loaded. A return finds mail that arrived while the page was hidden in
    /// an unpinned row sitting above the first of them (`mail_page_returned`); known rows
    /// that moved or went away since are not it, and pinned rows are above the scan anyway.
    left_rows: Option<Vec<String>>,
    view: RailItem,
    /// The view the text boxes were last checked in (`window/textboxes.rs` `text_view_check`).
    text_view: RailItem,
    side: Splitter,
    list: Splitter,
    saved: layout::Saved,
    search: FramedField,
    search_input: FieldInput,
    menu_filter_input: FieldInput,
    folder_picker_input: mdshared_ui::submenu::FolderPickerInput,
    folder_picker_key: Option<KeyName>,
    /// The search's dropdown and Filters panel (`searching`).
    sx: SearchUi,
    over_clear: bool,
    /// The text field the input method is pointed at.
    ime: Option<Fid>,
    /// A page's or an overlay's box has the input method (`page_ime_rect`).
    page_ime: bool,
    /// A sign-out is running on its worker.
    signing_out: bool,
    cal_task_receipts: HashMap<String, HashMap<u64, calendar_view::TaskBatchReceipt>>,
    /// Failed mail writes left the list and folders possibly wrong (`writeq::Stale`).
    writes_stale: crate::writeq::Stale,
    focus: Focus<Fid>,
    hover: Option<Target>,
    pressed: Option<Target>,
    /// Where the pointer was last (the wheel scrolls what is under it).
    pointer: (f32, f32),
    /// Where the last pointer move was (a scrollbar widens as the pointer comes in).
    last_move: (f32, f32),
    /// The list row whose avatar the pointer is on (it shows its check affordance).
    avatar_over: Option<usize>,
    /// How many messages the demo's `arrive` made (their ids).
    arrived: usize,
    /// The reader view behind the check summary, scoped to this visit to the list.
    checks_return: Option<CheckedReader>,
    menu: Option<winmenu::WinMenu>,
    edit_menu_pressed: bool,
    /// The message body's own menu (`window/body_ctx.rs`).
    body: crate::ui::body_menu::BodyUi,
    /// Notices a popup opening (`popup`): the hover under it goes.
    popup_watch: popup::Watch,
    timers: Timers,
    push_types: HashSet<String>,
    pim_reconnect_pending: HashSet<crate::livesync::View>,
    sender_identities_loading: bool,
    sender_identities_again: bool,
    blink: Option<Duration>,
    /// The automation asked the background window to blink its caret (`caret-blink on`).
    caret_blink_bg: bool,
    shots: Vec<(PathBuf, Sender<String>)>,
    status: status::Status,
    file_drop: file_drop::DropUi,
    /// The status line's text as toasts (`window/toasts.rs`).
    toasts: toasts::Toasts,
    /// The tooltip of the control under the pointer or the keyboard (`window/tips.rs`).
    tips: tips::Tips,
    /// Drafts set aside while the user goes elsewhere, and their chips (`window/dock.rs`).
    dock: dock::Dock,
    /// The message list, the reader and how they are placed (Settings > Reading pane:
    /// right, or off, where an opened message takes the list's place until Back).
    mlist: MessageList,
    reader: Reader,
    pane_off: bool,
    responsive: layout::Responsive,
    compact_side_open: bool,
    /// A pane state the automation command `state` forces for the shots (the mockups' empty,
    /// loading and error panes); `Off` always outside the automation mode.
    forced: states::Forced,
    /// The kit's running specimen over the content (`specimen on`, automation only).
    specimen: bool,
    /// A left press is held over the specimen (its live row shows the press).
    specimen_down: bool,
    /// The empty list's button, where it was drawn last.
    empty_btn: Option<Rect>,
    /// The error pane's "Retry now" and "Try again" buttons, while it is drawn.
    retry_btns: Vec<Rect>,
    /// Whether the server answers (`ui::conn`, `window/connection.rs`).
    conn: crate::ui::conn::Conn,
    /// The pane is off and a message took the list's place.
    reading: bool,
    /// The user has engaged with the open message since it opened (scrolled, clicked, selected, or
    /// moved keyboard focus into the reader): narrowing below 760 px keeps the message full-width.
    reader_engaged: bool,
    toolbar: ToolbarAt,
    /// The search the list shows (None: the folder's own list).
    searching: Option<ActiveSearch>,
    open_tag: Option<String>,
    /// The list's tab (All / Unread / Starred).
    tab: Tab,
    /// The list head's parts as last drawn (their widths follow the text).
    head_geo: Vec<(HeadPart, Rect)>,
    /// The head button whose menu is open (drawn pressed).
    head_menu: Option<HeadPart>,
    /// The selection bar's actions that did not fit (its "..." menu).
    sel_hidden: Vec<SelAct>,
    head_hidden: Vec<HeadPart>,
    /// The demo's clock (fixed at its start, so the dates and pages agree) and its list.
    demo_now: i64,
    /// The session whose folders the start-up preload has been started for (`window/preload.rs`).
    preload_for: String,
    /// What moves between frames (`window/motion.rs`).
    fx: motion::Fx,
    sfx: motion_settings::SettingsFx,
    demo_list: Option<DemoList>,
    /// The sign-in form and the server settings a sign-out resets.
    signin: SignIn,
    srv: crate::server_settings::Shared,
    /// The settings page whose server data was last asked for (`settings_server_load`).
    settings_server_tab: String,
    /// The size of the demo's long message (`long BYTES`).
    long_bytes: usize,
    /// The reader's HTML view (made on the first HTML message) and the reader's U5 state.
    web: Option<super::webview::MailWeb>,
    rx: reading::Rx,
    /// The composer (U6), in the content area while it is open (or in `popout` when detached).
    composer: Option<super::composer::Composer>,
    /// Popped-out composer window state (`window/compose_win.rs`, `fx-compose-window.html`).
    popout: Option<compose_win::PopoutState>,
    /// True while `self.menu` was opened from the popped-out composer window.
    menu_popout: bool,
    /// True when the user closed the main window while a popped-out draft stayed open.
    main_closed_while_popout: bool,
    /// The settings view (U8), while it is or was last open.
    settings_page: Option<super::settings_page::Page>,
    /// The Files view and the composer's Files picker (v21).
    files: files_view::FilesUi,
    cal: calendar_view::CalUi,
    /// The Contacts view (v27).
    contacts: contacts_view::ContactsUi,
    rejected_editors: HashMap<String, RejectedEditors>,
    /// The Stalwart admin view (v29, `window/admin_view.rs`).
    admin: admin_view::AdminUi,
    /// The sidebar's account head (setting `sidebarAccountHead`, off by default: accounts switch
    /// from the rail's avatar, as the mockups' mail-3pane).
    show_head: bool,
    /// The mail storage (used, limit) for the sidebar's meter; None: not known, no meter.
    storage: Option<(u64, u64)>,
    /// When the storage was last asked for (a folder reload asks again, at most this often).
    storage_at: Option<std::time::Instant>,
    /// A `g` pressed in the mail view, waiting for its second key (shortcuts::GO_TO_SEQUENCE).
    go_armed: Option<std::time::Instant>,
    /// `go_armed` as it was when the key now handled came (taken at every key).
    go_live: Option<std::time::Instant>,
    /// Its body's caret in the last frame (the input method's place).
    comp_caret: Option<Rect>,
    /// The message just sent, held for undo.
    undo: Option<composing::Sent>,
    /// What Ctrl+Z walks back: mail actions and the held send, newest last (`window/undoing.rs`).
    undo_stack: crate::undo::Stack,
    /// The sidebar's menus, rename field, confirm dialog and mail drags (`window/folder_menu.rs`).
    fm: folder_menu::FolderUi,
    /// The Reschedule picker of a scheduled send and its write (`window/scheduled.rs`).
    sched: scheduled::SchedUi,
    tpl: Option<msgtemplate::TplUi>,
    /// The demo's outbox (nothing goes out).
    demo_out: composing::DemoOut,
    /// What the composer keeps between composers (suggestion sources, quitting, the Undo link).
    comp: composing::CompState,
    /// Tray, badge and what waits on a notification (`system`).
    desk: super::desk::Desk,
    /// The live session's reminder runner.
    reminders: Option<crate::reminders::Runner>,
    /// The reminder runners of the other signed-in logins, by login (G-100): their reminders
    /// ring too, each with the login's own acknowledged state.
    other_reminders: HashMap<String, crate::reminders::Runner>,
    /// Which runner rang which reminder (`reminders::ring_once`): a shared calendar's rings once.
    rang: HashMap<String, (String, i64)>,
    /// The palette, the shortcuts sheet and the notification centre (`overlays`, `centre`).
    ov: overlays::Overlays,
    /// A mailto: link (the start's argument, or one a later launch handed over) waiting for a
    /// session to compose in (`system::mailto_arrived`).
    launches: std::collections::VecDeque<system::Launch>,
    /// When Trash and Junk retention last looked (`system::retention_check`).
    retention_at: Option<std::time::Instant>,
}

/// The line under the list with the reading pane off.
const HINT_H: f32 = 28.0;

/// Whether two rectangles overlap (a pane is drawn only where the frame's damage reaches).
fn meets(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// The smallest rectangle around both.
fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

/// Asks for what a pointer move changed (`fx::Redraw`): its rectangle, or the whole window.
fn redraw_for(cx: &mut Cx<'_, Msg>, d: crate::ui::fx::Redraw) {
    match d {
        crate::ui::fx::Redraw::Nothing => {}
        crate::ui::fx::Redraw::Rect(r) => cx.request_redraw(r),
        crate::ui::fx::Redraw::Whole => cx.request_redraw_all(),
    }
}

/// What the search field's text asks of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SearchStep {
    /// The same search, or no search and no text: nothing.
    Nothing,
    /// The text was emptied: the folder's own list again.
    Restore,
    Run(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveSearch {
    text: String,
    scope: SearchScope,
    date_preset: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SearchScope {
    Account,
    Folder(String),
    Tag(String),
}

impl SearchScope {
    fn for_navigation(id: &str) -> Self {
        if id == "__scheduled" { Self::Account } else { Self::Folder(id.to_owned()) }
    }

    fn live_route(&self) -> (crate::mail_scope::LocalView, Value) {
        use crate::mail_scope::LocalView;
        let mut route = json!({});
        let view = match self {
            Self::Account => LocalView::Account,
            Self::Tag(id) => LocalView::Tag(id.clone()),
            Self::Folder(id) if id == mail::STARRED => LocalView::Starred,
            Self::Folder(id) => {
                if let Some((login, account, folder)) = crate::shared_mail::folder_ref(id) {
                    route = json!({"__sharedAccount": account, "__sharedLogin": login, "filter": {}});
                    LocalView::Folder(folder.to_owned())
                } else { LocalView::Folder(id.clone()) }
            }
        };
        (view, route)
    }
    #[cfg(test)]
    fn filter(&self, text: &str) -> Value {
        self.resolved_filter(&crate::gsearch::parse(text), Vec::new())
    }

    fn resolved_filter(&self, parsed: &crate::gsearch::Parsed, mut tag_terms: Vec<Value>) -> Value {
        use crate::gsearch::{global_filter, mailbox_filter};
        let mut conditions = crate::gsearch::mail_conditions_with(parsed, &[]);
        conditions.append(&mut tag_terms);
        match self {
            Self::Account => global_filter(parsed, conditions, mail::role_id),
            Self::Tag(id) => json!({"operator": "AND", "conditions": [mail::tag_filter(id), global_filter(parsed, conditions, mail::role_id)]}),
            Self::Folder(id) if crate::unified::is_folder(id) => mail::folder_filter(id, Some(&parsed.raw)),
            Self::Folder(id) if id == mail::STARRED => {
                let starred = if parsed.mailbox_role.is_some() { json!({"hasKeyword": "$flagged"}) } else { mail::starred_filter() };
                crate::gsearch::and_all(vec![starred, mailbox_filter(parsed, conditions, None, mail::role_id)])
            }
            Self::Folder(id) => {
                if let Some((login, account, folder)) = crate::shared_mail::folder_ref(id) {
                    let filter = mailbox_filter(parsed, conditions, Some(folder), |role| {
                        crate::shared_mail::destinations(account).into_iter().find(|f| mail::mailbox_role(&f.id) == role)
                            .map(|f| crate::unified::real_id(&f.id).to_string())
                    });
                    json!({"__sharedAccount": account, "__sharedLogin": login, "filter": filter})
                } else { mailbox_filter(parsed, conditions, Some(id), mail::role_id) }
            }
        }
    }
}

#[test]
fn missing_mailbox_role_produces_zero_account_and_tag_writes() {
    mail::install_mailboxes("fixture", "test-r3", vec![json!({"id": "inbox", "role": "inbox"})]);
    for scope in [SearchScope::Account, SearchScope::Tag("blue".into())] {
        let (source, written) = crate::unified::scope_tests::fixture("own-jmap", "fixture", vec![], vec![
            json!({"id": "unread-inbox", "mailboxIds": {"inbox": true}, "keywords": {"$label:blue": true}}),
        ]);
        let filter = scope.filter("in:spam is:unread");
        let request = crate::mail_scope::Request::search(crate::gsearch::parse("in:spam is:unread"), "Spam".into(), &[]);
        let (page, _) = mail::fetch_view(&source.client, filter, 50, &[], None, false, request).unwrap();
        assert_eq!(page.total, 0, "{scope:?}");
        let resolved = page.mail_scope.unwrap();
        assert!(resolved.request.reason.is_some());
        assert!(resolved.prepare(&HashSet::new()).is_err());
        assert_eq!(*written.lock().unwrap(), [], "{scope:?}");
        assert_eq!(crate::ctxmenu::mark_read_by_query(&source.client, scope.filter("is:unread")).unwrap(), 1);
        assert_eq!(*written.lock().unwrap(), [("own-jmap".into(), "unread-inbox".into())]);
    }
    mail::install_mailboxes("fixture", "test-r3", vec![]);
}

#[test]
fn scheduled_direct_and_retained_searches_exclude_spam_and_trash() {
    for retained in [false, true] {
        let mut shell = Shell::new(true);
        shell.open = Some("__scheduled".into());
        let scope = if retained { SearchScope::for_navigation("__scheduled") } else { shell.initial_search_scope() };
        let (local, route) = scope.live_route();
        let request = crate::mail_scope::Request { local: Some(local), query: crate::gsearch::parse("is:unread"), ..Default::default() };
        let boxes = vec![json!({"id":"inbox","role":"inbox"}),json!({"id":"spam","role":"junk"}),json!({"id":"trash","role":"trash"})];
        let m = |id, folder: &str| json!({"id":id,"mailboxIds":{folder:true},"keywords":{}});
        let (source, writes) = crate::unified::scope_tests::fixture("scheduled-fixture", "fixture", boxes,
            vec![m("inbox-hit","inbox"),m("spam-control","spam"),m("trash-control","trash")]);
        let (page, _) = mail::fetch_view(&source.client, route, 50, &[], None, false, request).unwrap();
        page.mail_scope.unwrap().prepare(&Default::default()).unwrap().write();
        assert_eq!(*writes.lock().unwrap(), [("scheduled-fixture".into(), "inbox-hit".into())], "retained={retained}");
        assert_eq!(page.emails.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), ["inbox-hit"]);
    }
}

#[test]
fn folder_navigation_retains_text_before_the_first_debounce() {
    let _settings = crate::settings::CacheScope::new();
    let mut shell = Shell::new(true);
    shell.search.field_mut().set_text("subject:invoice");
    assert!(shell.keep_search_on_navigation());
    let retained = shell.retained_search(SearchScope::for_navigation("archive")).unwrap();
    let (local, route) = retained.scope.live_route();
    let req = crate::mail_scope::Request { local: Some(local), query: crate::gsearch::parse(&retained.text), ..Default::default() };
    let message = |id, folder: &str, subject| json!({"id":id,"mailboxIds":{folder:true},"subject":subject,"keywords":{}});
    let (source, writes) = crate::unified::scope_tests::fixture("navigation-fixture", "fixture",
        vec![json!({"id":"inbox","role":"inbox"}),json!({"id":"archive","role":"archive"})],
        vec![message("archive-hit","archive","invoice"),message("archive-control","archive","budget"),
            message("inbox-control","inbox","invoice")]);
    let (page, _) = mail::fetch_view(&source.client, route, 50, &[], None, false, req).unwrap();
    page.mail_scope.unwrap().prepare(&Default::default()).unwrap().write();
    assert_eq!(*writes.lock().unwrap(), [("navigation-fixture".into(), "archive-hit".into())]);
    assert_eq!(page.emails.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), ["archive-hit"]);
}

#[test]
fn a_folder_only_tag_query_has_no_literal_text_condition() {
    mail::install_mailboxes("fixture", "test-r3", vec![json!({"id": "trash-id", "role": "trash"})]);
    let filter = SearchScope::Tag("blue".into()).filter("in:trash");
    mail::install_mailboxes("fixture", "test-r3", vec![]);
    assert_eq!(filter, json!({"operator": "AND", "conditions": [
        mail::tag_filter("blue"), {"inMailbox": "trash-id"},
    ]}));
}

/// The step for the field's `text` when `running` is the search the list shows.
fn search_step(text: &str, running: Option<&str>) -> SearchStep {
    let t = text.trim();
    match running {
        _ if t.is_empty() && running.is_none() => SearchStep::Nothing,
        Some(_) if t.is_empty() => SearchStep::Restore,
        Some(r) if r == t => SearchStep::Nothing,
        _ => SearchStep::Run(t.to_string()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenMode { Activate, LayoutPreview, RestoreChecks }

impl OpenMode {
    fn selection_starts_read_and_receipt(self) -> bool { self == Self::Activate }
}

impl Shell {
    pub(crate) fn oauth_storage_warning(&mut self, cx: &mut Cx<'_, Msg>, key: &str, warning: &str) {
        if self.accounts.iter().any(|account| account.login.key == key) {
            self.status = warning.as_warning();
            cx.request_redraw_all();
        }
    }
    pub fn new(demo: bool) -> Shell {
        let mut m = Metrics::DEFAULT;
        let prefs = settings::Settings::load();
        m.apply_readability(&prefs);
        let mut mlist = MessageList::new(mail::row_height(&prefs), m.list_head);
        mlist.set_row_scale(m.text_scale);
        let theme = settings::str_pref("theme", "dark");
        let system_dark = crate::platform::system_dark();
        let (mut side, mut list) = layout::splitters(&m);
        let saved = layout::load();
        if let Some(s) = &saved.sidebar { side.apply_setting(s); }
        if let Some(s) = &saved.list { list.apply_setting(s); }
        Shell {
            m,
            #[cfg(target_os = "macos")]
            windowed_title_inset: std::cell::Cell::new(0.0),
            col: Self::colours_for(&theme, system_dark),
            theme,
            system_dark,
            demo,
            background: background::wanted(),
            session: Session::Restoring,
            ai: Default::default(),
            assistant_configured: Self::read_assistant_configured(demo),
            accounts: Vec::new(),
            old_signins: false,
            switching: false,
            switch_status: String::new(),
            switch_line: false,
            switch_hint: false,
            switch_since: None,
            switch_then: None,
            switch_settings_tab: None,
            answer_then: None,
            active: 0,
            shared: Arc::new(std::sync::Mutex::new(None)),
            tree: FolderTree::new(),
            tree_scroll: 0.0,
            strip_scroll: 0.0,
            tree_bar: kit::scroll::Scroll::new(TREE_BAR_TIMER),
            tree_bar_at: None,
            list_bar_at: None,
            open: None,
            left_rows: None,
            view: RailItem::Mail,
            text_view: RailItem::Mail,
            side,
            list,
            saved,
            search: FramedField::new().with_undo().with_icon(icons::SEARCH).with_placeholder("Search mail"),
            search_input: crate::ui::textin::input("mdmail.field.search"),
            menu_filter_input: crate::ui::textin::input("mdmail.field.menu-filter"),
            folder_picker_input: mdshared_ui::submenu::FolderPickerInput::new(
                crate::ui::textin::input(FOLDER_PICKER_TIMER), winmenu::TIMER,
            ),
            folder_picker_key: None,
            sx: SearchUi::new(),
            over_clear: false,
            ime: None,
            page_ime: false,
            signing_out: false,
            cal_task_receipts: HashMap::new(),
            writes_stale: Default::default(),
            focus: Focus::new(),
            hover: None,
            pressed: None,
            pointer: (0.0, 0.0),
            last_move: (-1.0, -1.0),
            avatar_over: None,
            arrived: 0,
            checks_return: None,
            menu: None,
            edit_menu_pressed: false,
            body: Default::default(),
            popup_watch: Default::default(),
            timers: Timers::new(),
            push_types: HashSet::new(),
            pim_reconnect_pending: HashSet::new(),
            sender_identities_loading: false,
            sender_identities_again: false,
            blink: None,
            caret_blink_bg: false,
            shots: Vec::new(),
            status: status::Status::empty(),
            file_drop: file_drop::DropUi::default(),
            toasts: toasts::Toasts::new(),
            tips: tips::Tips::default(),
            dock: dock::Dock::default(),
            mlist,
            reader: Reader::new(),
            pane_off: settings::mail_layout_pref() == "focus",
            responsive: layout::Responsive::default(),
            compact_side_open: false,
            forced: states::Forced::Off,
            specimen: false,
            specimen_down: false,
            empty_btn: None,
            retry_btns: Vec::new(),
            conn: Default::default(),
            reading: false,
            reader_engaged: false,
            toolbar: ToolbarAt::from_setting(&settings::str_pref("toolbarPosition", "top")),
            searching: None,
            open_tag: None,
            tab: Tab::All,
            head_geo: Vec::new(),
            head_menu: None,
            sel_hidden: Vec::new(),
            head_hidden: Vec::new(),
            demo_now: 0,
            preload_for: String::new(),
            fx: motion::Fx::new(),
            sfx: motion_settings::SettingsFx::new(),
            demo_list: None,
            signin: SignIn::default(),
            srv: Default::default(),
            settings_server_tab: String::new(),
            long_bytes: 1_000_000,
            web: None,
            rx: reading::Rx::default(),
            composer: None,
            popout: None,
            menu_popout: false,
            main_closed_while_popout: false,
            settings_page: None,
            files: Default::default(),
            cal: Default::default(),
            contacts: Default::default(),
            rejected_editors: HashMap::new(),
            admin: Default::default(),
            show_head: crate::settings::Settings::load().bool(HEAD_KEY, false),
            storage: None,
            storage_at: None,
            go_armed: None,
            go_live: None,
            comp_caret: None,
            undo: None,
            undo_stack: Default::default(),
            fm: Default::default(),
            sched: Default::default(),
            tpl: None,
            demo_out: composing::DemoOut::default(),
            comp: composing::CompState::default(),
            desk: Shell::desk_new(),
            reminders: None,
            other_reminders: HashMap::new(),
            rang: HashMap::new(),
            ov: Default::default(),
            launches: crate::instance::launch_arg(&std::env::args().skip(1).collect::<Vec<_>>()).into_iter().map(system::Launch::Link).collect(),
            retention_at: None,
        }
    }

    pub fn dark(&self) -> bool { self.col.pal.dark }

    fn list_only(&self) -> bool { self.responsive.list_only(self.pane_off) }

    fn auto_sidebar(&self) -> bool { self.responsive.fold }

    fn base_frame(&self, cx: &Cx<'_, Msg>) -> Frame {
        let (w, h) = layout::client_size(cx);
        #[cfg(target_os = "macos")]
        let metrics = Metrics { mark_w: self.m.mark_w + crate::platform::macos::title_inset(cx.window(), &self.windowed_title_inset), ..self.m };
        #[cfg(not(target_os = "macos"))]
        let metrics = self.m;
        self.layout_frame(w, h, &metrics)
    }

    fn layout_frame(&self, w: f32, h: f32, metrics: &Metrics) -> Frame {
        let auto_fold = self.auto_sidebar().then_some(!self.compact_side_open);
        let mut frame = layout::frame(w, h, metrics, &self.side, &self.list, auto_fold);
        if self.compact_composer(w) {
            frame.side = Rect::default();
            frame.side_grip = Rect::default();
            let body = layout::body(w, h, metrics);
            frame.content = Rect::new(body.x, frame.content.y, body.w, frame.content.h);
            (frame.list, frame.list_grip, frame.reader) = self.list.rects(frame.content, Axis::Horizontal);
            frame.search = layout::search_rect(w, metrics, body.x);
        }
        if self.view == RailItem::Calendar {
            let anchor = layout::frame_search_anchor(metrics, &self.side, frame.content.x, auto_fold);
            frame.search = layout::calendar_search_rect(w, metrics, anchor);
        }
        frame
    }

    fn compact_composer(&self, width: f32) -> bool {
        width < super::composer::COMPACT_WIDTH && self.view == RailItem::Mail && self.composer_in_main()
    }

    fn assistant_other_min(&self) -> f32 {
        if self.list_only() { self.m.reader_min } else { self.m.list_min + self.m.reader_min }
    }

    fn assistant_room(&self, cx: &Cx<'_, Msg>) -> f32 {
        self.base_frame(cx).content.w - self.assistant_other_min()
    }

    fn frame(&self, cx: &Cx<'_, Msg>) -> Frame {
        let mut f = self.base_frame(cx);
        // the reading pane off: the list (or the message opened from it) has the whole content
        if self.list_only() {
            f.list = f.content;
            f.reader = f.content;
            f.list_grip = Rect::default();
        }
        let other = self.assistant_other_min();
        if self.ai_fits_layout(f.content.w - other) {
            let width = self.ai.preferred_width(self.saved.assistant_width);
            let (mail, grip, panel) = layout::assistant_frame(f.content, width, other);
            f.assistant = panel;
            f.assistant_grip = grip;
            if self.reader_drawer_on() {
                for r in [&mut f.assistant, &mut f.assistant_grip] {
                    r.y += self.m.toolbar_h;
                    r.h = (r.h - self.m.toolbar_h).max(0.0);
                }
            }
            if self.list_only() {
                f.list = mail;
                f.reader = mail;
            } else {
                (f.list, f.list_grip, f.reader) = self.list.rects(mail, Axis::Horizontal);
            }
        }
        // Contacts and Settings have a search field beside their own lists.
        if self.signed_out() || matches!(self.view, RailItem::Contacts | RailItem::Settings) { f.search = None; }
        // parked drafts: their dock takes its height off the bottom of the mail view's panes
        if self.dock_shown() {
            let d = dock::DOCK_H.min(f.content.h);
            for r in [&mut f.content, &mut f.list, &mut f.reader, &mut f.list_grip, &mut f.assistant, &mut f.assistant_grip] { r.h = (r.h - d).max(0.0); }
        }
        f
    }

    fn signed_out(&self) -> bool { self.ov.adding || (matches!(self.session, Session::SignIn(_)) && self.view != RailItem::Settings) }

    /// The list pane's rows, under its head.
    fn list_body(&self, f: &Frame) -> Rect {
        // with the pane off a line at the foot says how a message opens
        let foot = if self.pane_off { HINT_H } else { 0.0 };
        let chips = self.chip_row_h();
        let approval = self.approval_notice_h();
        Rect::new(f.list.x, f.list.y + self.m.pane_head + chips + approval, f.list.w,
            (f.list.h - self.m.pane_head - chips - approval - foot).max(0.0))
    }

    /// Whether the list pane is drawn (the mail view, signed in, no message over it).
    fn list_shown(&self) -> bool {
        self.has_folders() && self.view == RailItem::Mail && !self.reading && !self.comp_full()
            && !(self.list_only() && self.ai_compact_approval_open())
    }

    /// Whether the reader is drawn.
    fn reader_shown(&self) -> bool {
        self.has_folders() && self.view == RailItem::Mail && (!self.list_only() || self.reading)
            && !self.composer_in_main() && !(self.searching.is_some() && self.list_flags().0)
            && !self.ai_compact_approval_open()
    }

    /// The retained reader can keep the assistant's context while the list owns mail commands.
    fn command_reader_id(&self) -> Option<&str> {
        self.reader.guard.current().filter(|_| self.reader_shown())
    }

    /// Where the mail commands (the palette, the Ctrl chords) act: the list's selection or checks
    /// when the list is all there is or it has the keyboard; else the reader's scope.
    fn mail_commands_use_list(&self) -> bool {
        self.list_shown() && (!self.reader_shown() || self.list_has_keyboard())
    }

    /// The keyboard is on the message list (its rows, its head, a row's actions).
    fn list_has_keyboard(&self) -> bool {
        matches!(self.focus.focused(), Some(Fid::List | Fid::ListHead(_) | Fid::RowActions))
    }

    /// The displayed account keeps its workers through a pending switch. Completion can
    /// settle that account's busy flags until the view is replaced.
    /// The live session's client, when `c` is still it (a worker's answer for a session that
    /// ended or was replaced meanwhile is dropped).
    fn is_live(&self, c: &Arc<jmap::Client>) -> bool {
        matches!(&self.session, Session::Live { client, .. } if Arc::ptr_eq(client, c))
    }

    /// The user's own addresses, for "me" in the reader's header.
    fn me(&self) -> Vec<String> {
        crate::own_addresses()
    }

    /// Load own addresses even when the composer has never been opened. Identity/get
    /// includes the login's alias identities; the login itself is added by own_addresses.
    fn load_sender_identities(&mut self) {
        let Session::Live { client, .. } = &self.session else { return };
        if !client.has("urn:ietf:params:jmap:submission") { return; }
        if self.sender_identities_loading {
            self.sender_identities_again = true;
            return;
        }
        self.sender_identities_loading = true;
        let client = client.clone();
        let view = crate::livesync::View::Identities;
        let gen = crate::livesync::begin_load(view);
        crate::livesync::set_settings_cache(self.srv.clone());
        settings_view::server_queue(Box::new(move || {
            let result = crate::livesync::load_identities(&client);
            post::hop(move |sh, cx| {
                if !sh.is_live(&client) { return; }
                sh.sender_identities_loading = false;
                let mut again = std::mem::take(&mut sh.sender_identities_again);
                match result {
                    Ok((ids, state)) => {
                        if let Some(pending) = crate::livesync::identities_loaded(&client, ids.clone(), state, gen) {
                            again |= pending;
                            sh.install_sender_identities(cx, &client, &ids);
                        }
                    }
                    Err(_) => { crate::livesync::load_failed(view, &client.state_key(), gen); }
                }
                if again { sh.catch_up_pim(view); }
            });
        }));
    }

    fn install_sender_identities(&mut self, cx: &mut Cx<'_, Msg>, client: &jmap::Client, ids: &[Value]) {
        crate::set_identities(client, ids);
        self.compose_identities_changed(ids);
        if let Some(page) = self.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::ACCOUNT) { page.load(); }
        cx.request_redraw_all();
    }

    fn folded(&self) -> bool {
        if self.auto_sidebar() { !self.compact_side_open } else { self.side.collapsed() == Some(Side::A) }
    }

    pub(super) fn engage_reader(&mut self) {
        if self.reader_shown()
            && self.reader.guard.current().is_some()
            && !matches!(self.reader.shown, rp::Shown::Empty | rp::Shown::Many(_))
        {
            self.reader_engaged = true;
        }
    }

    pub(super) fn clear_reader_engaged(&mut self) {
        self.reader_engaged = false;
    }

    fn sync_reader_engagement_for_focus(&mut self) {
        match self.focus.focused() {
            Some(Fid::Reader | Fid::ReaderTool(_) | Fid::ReaderDetails) => self.engage_reader(),
            Some(Fid::List | Fid::ListHead(_) | Fid::RowActions | Fid::EmptyAction) => self.clear_reader_engaged(),
            _ => {}
        }
    }

    fn should_keep_reader_on_narrow(&self) -> bool {
        self.reader_engaged
            && self.reader.guard.current().is_some()
            && !matches!(self.reader.shown, rp::Shown::Empty | rp::Shown::Many(_))
            && !self.mlist.checking()
    }

    fn resize_layout(&mut self, cx: &mut Cx<'_, Msg>) {
        let responsive = self.responsive.resized(layout::client_size(cx).0);
        if responsive == self.responsive { return; }
        let was_single = self.list_only();
        let was_folded = self.folded();
        let was_reading = self.reading;
        let before = self.focus.focused();
        self.responsive = responsive;
        self.compact_side_open = false;
        if self.folded() && !was_folded {
            self.reveal_strip_selection(self.frame(cx).side);
        }
        self.hover = None;
        self.pressed = None;
        self.side.release();
        self.list.release();
        if !self.list_only() { self.reading = false; }
        if self.view == RailItem::Mail {
            if self.list_only() != was_single {
                self.menu = None;
                self.head_menu = None;
            }
            if self.list_only() && !was_single && !self.composer_in_main() {
                if self.should_keep_reader_on_narrow() {
                    self.reading = true;
                } else {
                    self.dismiss_reader_overlays();
                }
                // If staying in the list, the WebView parks with the hidden pane while keeping the
                // opened message and the assistant's context until the user actually navigates.
            } else if !self.list_only() && was_single && !was_reading && !self.composer_in_main() {
                self.selection_changed_for(cx, OpenMode::LayoutPreview);
            }
            let next = responsive_focus(before, !self.list_only() || self.reading, self.reading, self.folded() && !was_folded);
            if next != before {
                if let Some(next) = next { self.move_layout_focus(next); }
            }
        }
        cx.request_redraw_all();
    }

    fn move_layout_focus(&mut self, to: Fid) {
        let keyboard = self.focus.focused().is_some_and(|id| self.focus.ring_visible(id));
        self.focus.focus(to);
        if keyboard { self.focus.key_used(); }
    }

    // ---------------- the session: demo and real ----------------

    fn start_demo(&mut self, cx: &mut Cx<'_, Msg>) {
        let _ = crate::oauth::open_logins();
        if let Some(note) = crate::fresh_start::take_notice(&crate::config_dir()) {
            self.sign_in_needed(cx, note);
            self.signin.error = false;
            return;
        }
        if crate::oauth::remembered().is_some_and(|v| !crate::restore::can_restore(&v)) {
            self.sign_in_needed(cx, "A saved account needs attention.".into());
            self.manage_accounts(cx);
            return;
        }
        crate::oauth::seed_demo_logins();
        self.demo_now = chrono::Utc::now().timestamp();
        if demo::mockups() { self.seed_centre(); }
        self.accounts = demo::accounts().into_iter().enumerate()
            .map(|(i, a)| Account {
                login: crate::oauth::LoginId::from_entry(&json!({"user":a.email,"server":"https://demo.example.invalid","kind":"password","loginId":format!("00000000-0000-4000-8000-{i:012x}")})),
                name: a.name, email: a.email, unread: demo::inbox_unread(i), needs_attention: false, demo_index: Some(i),
            }).collect();
        for saved in crate::oauth::saved_logins() {
            if let Some(row) = self.accounts.iter_mut().find(|a| a.login.descriptor_eq(&saved.id)) {
                row.login = saved.id;
            } else { self.accounts.push(Account::from_saved(saved)); }
        }
        self.switch_demo(cx, 0);
        self.drain_launches(cx);
    }

    fn demo_login(&self, index: usize) -> String {
        self.accounts.iter().find(|row| row.demo_index == Some(index))
            .map_or_else(|| format!("00000000-0000-4000-8000-{index:012x}"), |row| row.login.key.clone())
    }

    fn demo_switch_error(&self, account: usize) -> bool {
        self.demo && std::env::var("MDMAIL_DEMO_FAIL_SWITCH_ACCOUNT").ok().and_then(|value| value.parse().ok()) == Some(account)
    }

    fn switch_demo(&mut self, cx: &mut Cx<'_, Msg>, account: usize) {
        self.ai.reset();
        let Some(a) = demo::accounts().into_iter().nth(account) else { return };
        self.drop_composer(cx);
        self.session = Session::Demo { account };
        self.active = self.accounts.iter().position(|row| row.demo_index == Some(account)).unwrap_or(usize::MAX);
        crate::set_own_addresses(vec![a.email.clone()]);
        let login = self.rec_account();
        if demo::mockups() { self.contacts_load(false); }
        mail::forget_list();
        mail::install_mailboxes(&a.id, &a.scope, demo::mailboxes(account));
        mail::set_view_login(&login);
        self.storage = Some(demo::mail_quota(account));
        self.tree.clear();
        self.open = None;
        self.tree_scroll = 0.0;
        self.clear_mail_view();
        self.folders_changed(cx);
        self.open_folder(cx, &demo::inbox(account));
        self.prefetch_startup();
        // drafts the last run left unsaved for this account are offered at the dock
        self.recovery_offer(cx);
        self.show_restored_editors(cx, &login);
    }

    fn begin_account_transition(&mut self, cx: &mut Cx<'_, Msg>, status: String) -> Option<u64> {
        self.begin_account_transition_keeping(cx, status, false)
    }

    /// `keep_settings`: the shown account stays (another login is being removed), so Settings
    /// and its drafts are left as they are.
    fn begin_account_transition_keeping(&mut self, cx: &mut Cx<'_, Msg>, status: String, keep_settings: bool) -> Option<u64> {
        if !self.prepare_account_change(cx) { return None; }
        self.drop_pending_open();
        if !keep_settings {
            self.cal_flush_task_ticks_now();
            // what was typed in Settings belongs to the account being left
            self.drop_settings_drafts();
            self.leave_settings();
        }
        if self.ai.open { self.ai_suspend(cx); }
        self.menu = None;
        self.pressed = None;
        self.switching = true;
        // no progress window: the old view stays, input is blocked, and the status line says why
        self.switch_status = status;
        self.switch_hint = false;
        self.switch_since = Some(std::time::Instant::now());
        self.set_switch_line();
        cx.request_redraw_all();
        Some(app::new_attempt())
    }

    /// What the switch says: its status, and after a moment how to cancel.
    fn switch_text(&self) -> String {
        if self.switch_hint { format!("{} Press Esc to cancel.", self.switch_status) } else { self.switch_status.clone() }
    }

    /// Puts the switch's line on the status line (pinned while the switch lasts).
    fn set_switch_line(&mut self) {
        self.status = self.switch_text().as_info();
        self.switch_line = true;
    }

    /// The switch's line is the one on the status line now.
    fn switch_line_shown(&self) -> bool {
        self.switching && self.switch_line && self.status.text() == self.switch_text()
    }

    /// After 2 s the switch's line says how to cancel; returns the wait still to come.
    pub(super) fn switch_hint_due(&mut self) -> Option<Duration> {
        let since = self.switch_since?;
        if !self.switching || self.switch_hint { return None; }
        let wait = Duration::from_secs(2).saturating_sub(since.elapsed());
        if !wait.is_zero() { return Some(wait); }
        let shown = self.switch_line_shown();
        self.switch_hint = true;
        if shown { self.set_switch_line(); }
        None
    }

    fn account_transition_active(&self) -> bool { self.switching || self.signing_out }


    fn capture_shots(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, damage: Rect, w: f32, h: f32) {
        // the automation channel's screenshots: a frame that drew the whole window
        if !self.shots.is_empty() {
            if damage.x <= 0.5 && damage.y <= 0.5 && damage.w >= w - 0.5 && damage.h >= h - 0.5 {
                let (bw, bh) = (p.bmp.width, p.bmp.height);
                for (path, reply) in std::mem::take(&mut self.shots) {
                    let answer = match shot::write_png(&path, bw, bh, &p.bmp.pixels) {
                        Ok(()) => format!("ok {} {bw}x{bh}", path.display()),
                        Err(e) => format!("error {e}"),
                    };
                    let _ = reply.send(answer);
                }
                // spent: when it fires it is no longer ours (`Timers::fired`)
                self.timers.cancel(Timer::Shot);
                self.shots_done();
                self.files_shot_done();
                cx.request_redraw_all();
            } else {
                cx.request_redraw_all();
            }
        }
    }

    fn draw_account_transition(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, damage: Rect) {
        let frame = self.frame(cx);
        self.place_web(cx, &frame);
        self.files_place_preview(cx, p.bmp, damage);
        let pal = self.col.pal;
        p.fill(damage, pal.page);
        let card = mdshared_ui::overlay::dialog_card(420.0, 96.0, cx.size().0, cx.size().1);
        super::elevation::mid(p, card, 8.0, pal.dark);
        p.frame(card, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        p.text_center(Face::Semibold, tk::TEXT_DIALOG_TITLE, Rect::new(card.x + 16.0, card.y + 20.0, card.w - 32.0, 36.0), self.status.text(), pal.text);
        let (w, h) = cx.size();
        self.draw_file_drop_refusal(p, w, h);
        self.capture_shots(cx, p, damage, w, h);
    }

    fn finish_account_transition(&mut self) -> Option<crate::notify::MailRef> {
        if self.switch_line_shown() { self.status.clear(); }
        self.switching = false;
        self.switch_line = false;
        self.switch_hint = false;
        self.switch_since = None;
        self.switch_status.clear();
        self.answer_then = None;
        self.switch_settings_tab = None;
        self.switch_then.take()
    }

    fn cancel_account_transition(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.switching { return; }
        if !app::cancel_pending() {
            let shown = self.switch_line_shown();
            self.switch_status = "Finishing account change…".into();
            self.switch_hint = false;
            self.switch_since = None;
            if shown { self.set_switch_line(); }
            return cx.request_redraw_all();
        }
        self.finish_account_transition();
        let message = "Account change cancelled.".to_owned();
        if matches!(self.session, Session::Restoring) {
            self.sign_in_needed(cx, message);
        } else if self.ov.adding {
            self.add_account_back(cx);
            self.status = message.as_info();
        } else if matches!(self.session, Session::SignIn(_)) {
            if self.signin.can_cancel() {
                let browser = self.signin.sso_busy;
                self.signin.cancel();
                self.signin.error = false;
                let part = if browser { signin::Part::Sso } else { signin::Part::Field(signin::Field::Password) };
                self.focus.focus(Fid::Sign(part));
            } else {
                self.signin.landed(Err(message));
            }
        } else {
            self.status = message.as_info();
        }
        self.drain_launches(cx);
        cx.request_redraw_all();
    }

    /// Start-up signs in only after its saved session and folders are ready.
    fn start_real(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(gen) = self.begin_account_transition(cx, "Restoring account…".into()) else { return; };
        self.session = Session::Restoring;
        std::thread::spawn(move || {
            let old_signins = crate::oauth::has_old_signins();
            post::hop(move |sh, _| { if app::is_attempt(gen) { sh.old_signins = old_signins; } });
            match app::startup() {
            app::Startup::Restore(v, source) => restore_worker(v, Some(source), gen, None),
            startup => { post::hop(move |sh, cx| {
                if !app::is_attempt(gen) { return; }
                sh.finish_account_transition();
                match startup {
                    app::Startup::NeedsAttention => {
                        sh.sign_in_needed(cx, "A saved account needs attention.".into());
                        sh.manage_accounts(cx);
                        if let Some(note) = crate::fresh_start::take_notice(&crate::config_dir()) { sh.status = note.as_info(); }
                    }
                    app::Startup::Unreadable(msg) => {
                        let msg = crate::fresh_start::take_notice(&crate::config_dir()).map_or_else(|| msg.clone(), |note| format!("{msg}\n{note}"));
                        sh.sign_in_needed(cx, msg);
                        sh.signin.retry = true;
                    }
                    app::Startup::Form => {
                        let note = crate::fresh_start::take_notice(&crate::config_dir()).unwrap_or_default();
                        sh.sign_in_needed(cx, note);
                        sh.signin.error = false;
                    }
                    app::Startup::Restore(..) => unreachable!(),
                }
            }); }
            }
        });
    }

    /// All switches to an existing row, including notification clicks, use the same guard.
    fn switch_account(&mut self, cx: &mut Cx<'_, Msg>, i: usize, then: Option<crate::notify::MailRef>) {
        self.switch_account_to(cx, i, then, None);
    }

    fn switch_account_to(&mut self, cx: &mut Cx<'_, Msg>, i: usize, then: Option<crate::notify::MailRef>, settings_tab: Option<String>) {
        let Some(account) = self.accounts.get(i).cloned() else { return; };
        if !self.guard_editor_change(cx, dock::AccountChange::Switch {
            login: account.login.key.clone(), message: then.clone(), settings_tab: settings_tab.clone(),
        }) { return; }
        let Some(gen) = self.begin_account_transition(cx, format!("Switching to {}…", account.name)) else { return; };
        if self.demo {
            let delay = Duration::from_millis(std::env::var("MDMAIL_DEMO_SWITCH_DELAY_MS")
                .ok().and_then(|value| value.parse().ok()).unwrap_or(0));
            let index = account.demo_index;
            let finish = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>| {
                if !app::is_attempt(gen) { return; }
                sh.finish_account_transition();
                if let Some(index) = index {
                    if sh.demo_switch_error(index) {
                        sh.status = says::open_failed(&account.name, "Mailbox/get failed (fixture)");
                        cx.request_redraw_all();
                        return;
                    }
                    sh.switch_demo(cx, index);
                    if let Some(message) = then { sh.open_here(cx, message, true); }
                    if let Some(tab) = settings_tab { sh.open_settings_at(cx, Some(&tab)); }
                }
            };
            if delay.is_zero() { finish(self, cx); }
            else { std::thread::spawn(move || { std::thread::sleep(delay); post::hop(finish); }); }
            return;
        }
        app::before_switch();
        self.switch_then = then;
        self.switch_settings_tab = settings_tab;
        Self::restore_saved_account(account, gen, true);
    }

    fn restore_saved_account(account: Account, gen: u64, switching: bool) {
        std::thread::spawn(move || {
            if !app::is_attempt(gen) { return; }
            if let Some(value) = crate::oauth::saved_entry(&account.login).filter(crate::restore::can_restore) {
                restore_worker(value, None, gen, switching.then_some(account.name));
            } else {
                post::hop(move |sh, cx| {
                    if !app::is_attempt(gen) { return; }
                    sh.finish_account_transition();
                    sh.status = says::sign_in_again(&account.name);
                    cx.request_redraw_all();
                });
            }
        });
    }

    /// "Add account": this session is put aside (its account stays signed in) and the form comes
    /// up; Escape goes back to the account that was shown.
    fn add_account(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.guard_editor_change(cx, dock::AccountChange::Add) { return; }
        if self.begin_account_transition(cx, "Opening sign-in…".into()).is_none() { return; }
        self.finish_account_transition();
        self.signin = SignIn::default();
        self.focus.focus(Fid::Sign(signin::Part::Field(signin::Field::Email)));
        self.ov.adding = true;
        self.signin.error = false;
        self.signin.status = "Sign in to another account. Your other accounts stay signed in. Esc goes back.".into();
        cx.request_redraw_all();
    }

    /// Escape brings back the current account's view.
    fn add_account_back(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ov.adding = false;
        self.signin = SignIn::default();
        self.focus.focus(if self.view == RailItem::Mail { Fid::List } else { Fid::Rail(self.view) });
        cx.request_redraw_all();
    }

    /// "Try again" on the form after a restore that could not reach the server: the saved
    /// sign-in as the store has it now.
    fn retry_restore(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(v) = app::retry_value() { self.resume_account(cx, v); }
        else { self.start_real(cx); }
    }

    fn resume_account(&mut self, cx: &mut Cx<'_, Msg>, value: Value) {
        let label = crate::restore::who(value["user"].as_str().unwrap_or(""), value["server"].as_str().unwrap_or(""));
        let Some(gen) = self.begin_account_transition(cx, format!("Switching to {label}…")) else { return; };
        self.signin.retry = false;
        std::thread::spawn(move || restore_worker(value, None, gen, None));
    }

    /// The session's composer and held message go with the session (nothing of one account
    /// may be saved or sent through another).
    fn drop_composer(&mut self, cx: &mut Cx<'_, Msg>) {
        self.flush_calendar_task(cx);
        // a Retry belongs to the account it was said in
        if self.status.action().is_some() { self.status.clear(); }
        // and the settings view, which shows the account's lines (U8)
        if self.settings_page.take().is_some() && self.view == RailItem::Settings { self.view = RailItem::Mail; }
        self.close_popout_host();
        if let Some(mut c) = self.composer.take() {
            c.cancel_body_ime(cx);
            crate::compose::reset();
            crate::autosave::reset();
        }
        // parked drafts are this account's (on its server: a switch waits until they are saved)
        self.dock = dock::Dock::default();
        self.files_reset(cx);
        self.cal_reset();
        self.contacts_reset();
        crate::avatars::forget_memory();
        crate::set_own_addresses(vec![]);
        self.sender_identities_loading = false;
        self.sender_identities_again = false;
        self.admin_reset();
        crate::compose::clear_identities();
        // a held send still goes out on the server (nothing cancels it here): it counts
        if let Some(u) = self.undo.take() { composing::learn_style(&u); }
        // nothing of one account is undone through another
        self.undo_stack.clear();
        self.clear_send_restore();
        self.comp.rcpt = None;
        self.comp.known_domains = None;
        self.reset_masked_addresses();
        self.comp.ids_pending = None;
        self.comp.quitting = false;
        self.timers.cancel(Timer::QuitWait);
        self.timers.cancel(Timer::Autosave);
        self.timers.cancel(Timer::SendWait);
    }

    fn sign_in_needed(&mut self, cx: &mut Cx<'_, Msg>, status: String) {
        self.drop_composer(cx);
        // the list of the session that ended, and every page of it still on its way
        mail::forget_account_view();
        self.timers.cancel(Timer::Push);
        self.push_types.clear();
        self.stop_runners();
        self.clear_mail_view();
        let generation = app::attempt_generation();
        std::thread::spawn(move || {
            let accounts: Vec<_> = crate::oauth::saved_logins().into_iter().map(Account::from_saved).collect();
            let drafts = crate::recovery::removed().is_ok_and(|(drafts, _)| !drafts.is_empty());
            post::hop(move |sh, cx| {
                if !app::is_attempt(generation) || !matches!(sh.session, Session::SignIn(_)) { return; }
                sh.accounts = accounts;
                sh.signin.manage_accounts = sh.old_signins || !sh.accounts.is_empty() || drafts;
                sh.refresh_account_rows();
                cx.request_redraw_all();
            });
        });
        self.active = usize::MAX;
        self.view = RailItem::Mail;
        self.tree.clear();
        self.open = None;
        self.search_input.close_menu();
        // the form, with the last server and user filled in (login.txt, as the old form did)
        let last = std::fs::read_to_string(crate::config_path()).unwrap_or_default();
        let mut lines = last.lines();
        let (server, user) = (lines.next().unwrap_or("").trim().to_string(), lines.next().unwrap_or("").trim().to_string());
        self.signin = if self.demo { SignIn::new("", "robin@example.com") } else { SignIn::new(&server, &user) };
        self.signin.manage_accounts = self.old_signins || !self.accounts.is_empty();
        if !status.is_empty() {
            if status == crate::jmap::MFA_REQUIRED && !server.is_empty() && !user.is_empty() {
                self.signin.landed(Err(status.clone()));
            } else {
                self.signin.status = status.clone();
                self.signin.error = true;
            }
        }
        self.session = Session::SignIn(status);
        self.timers.arm(Timer::SigninDiscovery, cx.now());
        let part = self.signin.next_focus().unwrap_or_else(|| signin::Part::Field(
            if self.signin.text(signin::Field::Email).is_empty() { signin::Field::Email } else { signin::Field::Password }
        ));
        self.focus.focus(Fid::Sign(part));
        cx.set_title("mdmail");
        self.update_badge(cx);
        cx.request_redraw_all();
    }

    /// What the account that was shown leaves behind when another takes over.
    fn account_left(&mut self, cx: &mut Cx<'_, Msg>) {
        self.drop_composer(cx);
        mail::forget_account_view();
        self.timers.cancel(Timer::Push);
        self.push_types.clear();
        self.tree.clear();
        self.open = None;
        self.tree_scroll = 0.0;
        self.view = RailItem::Mail;
        self.clear_mail_view();
        self.ov = Default::default();
        cx.request_redraw_all();
    }

    /// The list, the search and the reader go back to empty (another account, a sign-out).
    fn clear_mail_view(&mut self) {
        crate::smart_compose::forget_session();
        self.sx.stale();
        self.sx.panel = None;
        self.conn.reset();
        app::LINK_DOWN.store(false, std::sync::atomic::Ordering::SeqCst);
        self.ai.reset();
        self.ai.open = false;
        self.cancel_folder_drag();
        self.fm = Default::default();
        crate::ui::dialog::restart(kit::key("folder-ask"));
        mail::cancel_permanent_delete();
        self.checks_return = None;
        self.mlist.replace(Vec::new());
        self.reader_closed();
        self.reader.clear_recipients();
        #[cfg(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
        {
            // The reader's website store belongs to this account session.
            self.web = None;
            self.rx.shell_ready = false;
            self.rx.place = None;
            self.rx.preview = None;
        }
        self.dismiss_reader_overlays();
        self.rx.cards = Default::default();
        self.rx.carry = None;
        self.reader.clear(0);
        self.reading = false;
        self.searching = None;
        self.open_tag = None;
        self.writes_stale = Default::default();
        self.preload_for.clear();
        self.head_menu = None;
        self.demo_list = None;
        self.search.field_mut().set_text("");
        self.timers.cancel(Timer::Search);
        self.timers.cancel(Timer::MarkRead);
        self.drop_held_activation();
    }

    /// The server turned the session's push down (its sign-in was revoked): the session is
    /// over here too. Not `app::sign_out`, which wipes what the account left on this computer;
    /// the user signs in again and keeps it.
    fn push_rejected(&mut self, cx: &mut Cx<'_, Msg>, c: &Arc<jmap::Client>) {
        if !self.is_live(c) { return; }
        self.end_rejected_session(cx);
    }

    fn suspend_rejected_editors(&mut self) {
        let login = match &self.session {
            Session::Live { client } => client.login_key().to_owned(),
            Session::Demo { account } => self.demo_login(*account),
            _ => return,
        };
        let contact = self.contacts.page.as_mut().and_then(super::contacts_page::Page::take_unsaved_editor);
        let event = self.cal.page.as_mut().and_then(|page| {
            if !page.editor.as_ref().is_some_and(|editor| editor.has_unsaved_changes()) { return None; }
            page.cancel_ask();
            let mut editor = page.editor.take()?;
            editor.busy = false;
            Some(Box::new(editor))
        });
        if contact.is_some() || event.is_some() {
            self.rejected_editors.insert(login, RejectedEditors { view: self.view, contact, event });
        }
    }

    fn restore_rejected_editors(&mut self, login: &str) -> Option<RailItem> {
        let Some(saved) = self.rejected_editors.remove(login) else {
            if !self.rejected_editors.is_empty() {
                self.status = "Unsaved contact or event changes are waiting in the original account.".as_warning();
            }
            return None;
        };
        let view = if saved.event.is_some() && (saved.view == RailItem::Calendar || saved.contact.is_none()) {
            RailItem::Calendar
        } else { RailItem::Contacts };
        if let Some(contact) = saved.contact {
            self.contacts.page.get_or_insert_with(super::contacts_page::Page::new).restore_editor(contact);
        }
        if let Some(event) = saved.event {
            if self.cal.page.is_none() { self.cal.page = Some(self.cal_new_page()); }
            if let Some(page) = self.cal.page.as_mut() { page.editor = Some(*event); }
        }
        Some(view)
    }

    fn show_restored_editors(&mut self, cx: &mut Cx<'_, Msg>, login: &str) {
        let Some(view) = self.restore_rejected_editors(login) else { return };
        let status = std::mem::take(&mut self.status);
        match view {
            RailItem::Calendar => self.open_calendar(),
            RailItem::Contacts => self.open_contacts(cx),
            _ => {}
        }
        self.status = status;
    }

    fn end_rejected_session(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.write_open_composer_recovery() {
            self.status = format!("The server turned the saved sign-in down. {}", crate::recovery::WRITE_FAILED).as_error();
            return cx.request_redraw_all();
        }
        self.suspend_rejected_editors();
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(&self.session, Session::Live { client } if g.as_ref().is_some_and(|c| Arc::ptr_eq(client, c))) { *g = None; }
        }
        // what runs for the session stops (live sync, settings sync, the admin binding, the
        // other accounts' pool); the account's data on this computer stays
        app::end_session_keep_data();
        self.finish_account_transition();
        self.ov.adding = false;
        self.sign_in_needed(cx, "The server turned the saved sign-in down; sign in again.".into());
    }

    /// Sign out of the account shown: the server path wipes it (`app::sign_out`); the demo
    /// just shows the form.
    fn sign_out(&mut self, cx: &mut Cx<'_, Msg>) { self.sign_out_saying(cx, None); }

    fn sign_out_saying(&mut self, cx: &mut Cx<'_, Msg>, why: Option<String>) {
        if !self.guard_editor_change(cx, dock::AccountChange::SignOut) { return; }
        if !self.prepare_account_change(cx) { return; }
        self.drop_pending_open();
        self.drop_settings_drafts();
        self.leave_settings();
        match &self.session {
            Session::Demo { .. } => self.sign_in_needed(cx, String::new()),
            Session::Live { client, .. } => {
                let Some(login) = client.login.clone() else { return; };
                // the wipe and the keychain take a while: a worker does them, the UI thread hears
                if self.signing_out { return; }
                let task_writes = self.cal_before_sign_out();
                self.signing_out = true;
                if !self.cal_has_task_undo(&login.key) { self.status = "Signing out\u{2026}".as_info(); }
                let (st, srv) = (self.shared.clone(), self.srv.clone());
                std::thread::spawn(move || {
                    if let Err(error) = Self::wait_for_task_batches(task_writes, calendar_view::TASK_BATCH_WAIT) {
                        post::hop(move |sh, cx| {
                            sh.cal_account_task_failure(&login.key, format!("Could not save the pending tasks before signing out: {error}"));
                            cx.request_redraw_all();
                        });
                        return;
                    }
                    let out = app::sign_out(&st, &srv, Some(&login));
                    post::hop(move |sh, cx| {
                        sh.signing_out = false;
                        match out {
                            Some(status) if sh.shared.lock().unwrap_or_else(|e| e.into_inner()).is_some() => sh.status = status.as_warning(),
                            Some(status) => sh.sign_in_needed(cx, match why { Some(w) => format!("{status} {w}"), None => status }),
                            None => sh.status = "The sign-out did not apply: the session changed meanwhile.".as_warning(),
                        }
                        cx.request_redraw_all();
                    });
                });
            }
            _ => {}
        }
    }

    fn discover_signin_server(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.signed_out() || self.account_transition_active() { return; }
        if self.timers.deadline(Timer::SigninDiscovery).is_some_and(|at| cx.now() < at) { return; }
        let Some((id, domain, cancelled)) = self.signin.start_discovery() else { return };
        let demo = self.demo;
        std::thread::spawn(move || {
            let host = if demo {
                let host = if domain == "review.example.com" { "provider.example.net" } else { "mail.example.com" };
                Some((host.into(), jmap::ProbeEvidence::Session))
            } else { crate::jmap_discovery::discover(&domain, || !cancelled.load(std::sync::atomic::Ordering::Acquire)) };
            post::hop(move |sh, cx| {
                let found = host.as_ref().map(|(host, evidence)| (host.as_str(), *evidence));
                if sh.signin.discovery_landed(id, found, cx.next_frame()) { cx.request_redraw_all(); }
            });
        });
        cx.request_redraw_all();
    }

    fn submit_signin(&mut self, cx: &mut Cx<'_, Msg>, method: signin::Method) {
        match self.signin.submit(method) {
            Ok(Some(Attempt::PreparePasswordCode { server, user })) => self.prepare_signin_code(cx, server, user),
            Ok(Some(attempt)) => {
                if self.signin.can_cancel() { self.focus.focus(Fid::Sign(signin::Part::Cancel)); }
                self.sign_in(cx, attempt);
            }
            Ok(None) => {
                if let Some(part) = self.signin.next_focus() { self.focus.focus(Fid::Sign(part)); }
                self.discover_signin_server(cx);
            }
            Err(_) => {}
        }
        cx.request_redraw_all();
    }

    fn prepare_signin_code(&mut self, cx: &mut Cx<'_, Msg>, server: String, user: String) {
        let id = self.signin.attempt;
        if self.demo {
            if self.signin.prepared_for(id, Ok(crate::oauth::PreparedPasswordCode::demo())) {
                self.focus.focus(Fid::Sign(signin::Part::Code));
            }
            return;
        }
        let Some(gen) = self.begin_account_transition(cx, "Preparing authenticator sign-in…".into()) else {
            self.signin.prepared_for(id, Err(self.status.text().to_owned()));
            return;
        };
        self.focus.focus(Fid::Sign(signin::Part::Cancel));
        std::thread::spawn(move || {
            let prepared = app::prepare_password_code(&server, &user, gen);
            post::hop(move |sh, cx| {
                if !app::is_attempt(gen) || !sh.signin.prepared_for(id, prepared) { return; }
                // Preparation keeps the account transition open for a later submission.
                let settings_tab = sh.switch_settings_tab.take();
                sh.finish_account_transition();
                sh.switch_settings_tab = settings_tab;
                let part = sh.signin.next_focus().unwrap_or(signin::Part::Field(signin::Field::Password));
                sh.focus.focus(Fid::Sign(part));
                cx.request_redraw_all();
            });
        });
    }

    /// The sign-in form asked for `a`: the demo answers at once (the password "demo"); the
    /// server path signs in on a worker, then brings the session up as a restore does.
    fn sign_in(&mut self, cx: &mut Cx<'_, Msg>, a: Attempt) {
        let (user, server) = match &a {
            Attempt::Form { user, server, .. } | Attempt::Sso { user, server, .. } | Attempt::PasswordCode { user, server, .. } => (user, server),
            Attempt::PreparePasswordCode { .. } => unreachable!("preparation does not open an account"),
        };
        let label = crate::restore::who(user, server);
        let Some(gen) = self.begin_account_transition(cx, format!("Switching to {label}…")) else {
            self.signin.landed(Err(self.status.text().to_string()));
            return;
        };
        if self.demo {
            self.finish_account_transition();
            let res = match &a {
                Attempt::Form { pass, .. } if pass == "demo" => Ok(()),
                Attempt::Form { .. } => Err("Wrong username or password (the demo's password is \"demo\").".to_string()),
                Attempt::Sso { .. } => Err("Single sign-on is not available in the demo.".to_string()),
                Attempt::PasswordCode { .. } => Err("Authenticator sign-in is not available in the demo.".into()),
                Attempt::PreparePasswordCode { .. } => unreachable!("preparation does not open an account"),
            };
            let ok = res.is_ok();
            self.signin.landed(res);
            if ok {
                self.ov.adding = false;
                self.start_demo(cx);
                if self.view == RailItem::Mail { self.focus.focus(Fid::List); }
            }
            cx.request_redraw_all();
            return;
        }
        // every answer lands for this attempt (`landed_for`) while it is the current one, whatever
        // the session generation did meanwhile; the generation only decides whether a session
        // comes up
        let id = self.signin.attempt;
        let repair = self.signin.repair_login.clone();
        let app_password = self.signin.app_password();
        let prepared_code = self.signin.prepared_code();
        std::thread::spawn(move || {
            let fail = move |e: String| {
                post::hop(move |sh, cx| {
                    if app::is_attempt(gen) && sh.signin.landed_for(id, Err(e)) {
                        sh.finish_account_transition();
                        if let Some(part) = sh.signin.next_focus() { sh.focus.focus(Fid::Sign(part)); }
                        cx.request_redraw_all();
                    }
                });
            };
            let (server, user, res) = match a {
                Attempt::Form { server, user, pass, remember } => {
                    let r = app::sign_in_form(&server, &user, &pass, remember).map(|(mut client, entry)| {
                        client.app_password = app_password;
                        (client, entry)
                    });
                    (server, user, r)
                }
                Attempt::PasswordCode { server, user, pass, code, remember } => {
                    let r = prepared_code.as_ref().ok_or_else(|| "Start password and authenticator code sign-in again.".to_owned())
                        .and_then(|prepared| app::sign_in_password_code(prepared, pass, code, remember, gen));
                    (server, user, r)
                }
                Attempt::PreparePasswordCode { .. } => unreachable!("preparation does not open an account"),
                Attempt::Sso { server, user, remember } => {
                    let update = move |event: crate::oauth::BrowserUpdate<'_>| {
                        let (url, note) = match event {
                            crate::oauth::BrowserUpdate::Opened(url) => (Some(url.to_owned()), None),
                            crate::oauth::BrowserUpdate::Note(note) => (None, Some(note.to_owned())),
                        };
                        post::hop(move |sh, cx| {
                            if !app::is_attempt(gen) || sh.signin.attempt != id { return; }
                            sh.signin.browser_url = url;
                            if let Some(note) = note { sh.signin.status = note; }
                            cx.request_redraw_all();
                        });
                    };
                    let r = app::sign_in_sso(&server, &user, "", remember, gen, &update);
                    (server, user, r)
                }
            };
            let (c, entry) = match res {
                Ok(session) => session,
                Err(e) => return fail(e),
            };
            if !app::is_attempt(gen) { return; }
            let load = match mail::fetch_initial_mailboxes(&c) {
                Ok(load) => load,
                Err(error) => {
                    post::hop(move |sh, cx| {
                        if !app::is_attempt(gen) { return; }
                        sh.finish_account_transition();
                        let message = format!("Couldn't open {label}: {error}");
                        if sh.ov.adding {
                            sh.add_account_back(cx);
                            sh.status = message.as_error();
                        } else {
                            sh.signin.landed_for(id, Err(message));
                        }
                        cx.request_redraw_all();
                    });
                    return;
                }
            };
            let session = match app::begin_session_for(c, &server, &user, entry, None, gen, repair.as_deref()) {
                Ok(session) => session,
                Err(e) => return fail(e),
            };
            let saved = crate::oauth::saved_logins();
            post::hop(move |sh, cx| {
                if sh.signin.attempt != id || !app::is_attempt(gen) { return; }
                sh.signin.landed_for(id, Ok(()));
                sh.commit_account_view(cx, session, load, saved);
                if sh.view == RailItem::Mail { sh.focus.focus(Fid::List); }
                cx.request_redraw_all();
            });
        });
    }

    fn commit_account_view(&mut self, cx: &mut Cx<'_, Msg>, session: app::Session, load: mail::MailboxLoad, saved: Vec<crate::oauth::SavedLogin>) {
        let answer = self.answer_then.take();
        let settings_tab = self.switch_settings_tab.take();
        let then = self.finish_account_transition();
        self.account_left(cx);
        self.settings_page = None;
        let login = session.login.key.clone();
        self.session_up(cx, session, load, saved);
        if let Some(message) = then { self.open_here(cx, message, true); }
        // the answer of another login's message: its body is fetched and the composer opens, with
        // the message itself left unopened (opening it would take the focus from the composer)
        if let Some((id, kind)) = answer { self.card_answer_id(cx, kind, &id); }
        self.show_restored_editors(cx, &login);
        if let Some(tab) = settings_tab { self.open_settings_at(cx, Some(&tab)); }
    }

    /// A restored session is up (UI thread): its folders, the accounts, live updates.
    fn session_up(&mut self, cx: &mut Cx<'_, Msg>, s: app::Session, load: mail::MailboxLoad, saved: Vec<crate::oauth::SavedLogin>) {
        self.drop_composer(cx);
        let client = s.client.clone();
        self.accounts = saved.into_iter().map(Account::from_saved).collect();
        self.active = self.accounts.iter().position(|a| a.login.key == s.login.key).unwrap_or_else(|| {
            self.accounts.insert(0, Account {
                login: s.login.clone(), name: s.login.user.clone(), email: client.username.clone(), unread: 0, needs_attention: false, demo_index: None,
            });
            0
        });
        self.accounts[self.active].needs_attention = false;
        self.session = Session::Live { client: client.clone() };
        self.scheduled_filing_tick(cx);
        app::install_session(&self.shared, &s);
        // the Trusted Senders address book of this account (read in the background; files the
        // device's list into it while Privacy > Sync with address book is on). Forced: a load of
        // the last account still running would otherwise drop it, not run it afterwards
        crate::trustbook::refresh(settings_view::trustbook_done(), client.clone(), true);
        crate::server_settings::reset(&self.srv);
        crate::unified::set_active(client.clone());
        crate::settings_sync::begin(client.clone());
        crate::device_sync::active(Some(client.clone()));
        if let Some(notice) = s.notice { self.status = notice.as_warning(); }
        self.pim_reconnect_pending.clear();
        self.load_sender_identities();
        self.contacts_load(false);
        if client.has(crate::calendar::CAL) {
            let source = client.clone();
            std::thread::spawn(move || {
                let recovery = crate::cal_editor::pending_splits(&source);
                post::hop(move |shell, cx| {
                    if shell.is_live(&source) {
                        shell.cal_split_recovery(recovery);
                        cx.request_redraw_all();
                    }
                });
            });
        }
        // the rail's Admin: an admin key kept for this server and account
        self.admin_recheck();
        // a key kept for another server or account hides Admin: say so once per session
        if matches!(self.session, Session::Live { .. }) && !self.admin.key && crate::admin::status() == crate::admin::KeyStatus::OtherServer {
            self.status = format!("Admin is hidden: the Stalwart admin key stored here was entered for a different server or account. Enter the key for this one in {}.", crate::settings::admin_key_place()).as_info();
        }
        self.storage = None;
        self.storage_at = None;
        self.refresh_storage();
        // Trash and Junk retention looks again for this session (`system::retention_check`)
        self.retention_at = None;
        self.retention_check();
        if let Some(inbox) = mail::mailboxes_loaded(&client, load) {
            self.folders_changed(cx);
            if let Some(id) = inbox { self.open_folder(cx, &id); }
            self.prefetch_startup();
        }
        let source = client.clone();
        std::thread::spawn(move || {
            let counts = mail::tag_counts(&source);
            post::hop(move |sh, cx| {
                if sh.is_live(&source) {
                    mail::set_tag_counts(counts);
                    sh.folders_changed(cx);
                }
            });
        });
        let c = client.clone();
        let source = Arc::downgrade(&client);
        let linked = Arc::downgrade(&client);
        app::watch_push(client, move |types| {
            let Some(source) = source.upgrade() else { return };
            post::hop(move |sh, cx| {
                if !sh.is_live(&source) { return; }
                sh.writes_ok();
                if sh.update_revoked_editor() { sh.cal_sync(); }
                sh.push_types.extend(types);
                sh.timers.arm(Timer::Push, cx.now());
            });
        }, move || {
            post::hop(move |sh, cx| sh.push_rejected(cx, &c));
        }, move |link| {
            let Some(source) = linked.upgrade() else { return };
            post::hop(move |sh, cx| { if sh.is_live(&source) { sh.push_link(cx, link); } });
        });
        self.stop_runners();
        self.start_runners(cx);
        // drafts the last run left unsaved for this account are offered at the dock
        self.recovery_offer(cx);
        cx.request_redraw_all();
    }

    /// The active account's (name, email) for the in-tree account row (`Key::Account`).
    /// Suppressed when `sidebarAccountHead` (`show_head`) is on so two account switchers never show at once (SG-4).
    fn tree_account(&self) -> Option<(String, String)> {
        (!self.show_head)
            .then(|| self.accounts.get(self.active).map(|a| (a.name.clone(), a.email.clone())))
            .flatten()
    }

    /// The folders were (re)loaded: the tree, the counts, the title.
    fn folders_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        self.show_head = crate::settings::Settings::load().bool(HEAD_KEY, false);
        let rows = mail::sidebar_folder_rows();
        let inbox = rows.iter().find(|f| mail::mailbox_role(&f.id) == "inbox");
        let inbox_id = inbox.map(|f| f.id.clone());
        let inbox = inbox.map_or(0, |f| f.unread as i64);
        let tags = mail::tag_rows();
        self.tree.set_combined_cross_account(crate::unified::cross_account());
        self.tree.set_account(self.tree_account());
        self.tree.set_favourites(mail::favourite_ids());
        self.tree.sync(&rows, &tags, |f| f.id.starts_with("__") || !mail::mailbox_role(&f.id).is_empty());
        // An aggregate folder can disappear after a settings change.
        if self.open.as_ref().is_some_and(|id| self.tree.folder(id).is_none()
            && crate::unified::is_folder(id))
            || self.open_tag.as_ref().is_some_and(|id| self.tree.tag(id).is_none())
        {
            if let Some(id) = inbox_id { self.open_folder(cx, &id); }
            else {
                self.open = None;
                self.open_tag = None;
                mail::forget_list();
                self.mlist.replace(Vec::new());
                self.close_reader(cx);
                self.reading = false;
            }
        }
        if let Some(a) = self.accounts.get_mut(self.active) { a.unread = inbox; }
        // a folder that went away handed the selection to another: show that one's list
        // (a shared mailbox is not a node in `self.tree`, so never yank it back to a personal folder)
        if self.open.as_deref().is_some_and(|id| !crate::shared_mail::is_shared(id)) {
            self.follow_selection(cx);
        }
        cx.set_title(&mail::window_title());
        self.update_badge(cx);
        cx.request_redraw_all();
    }

    /// The tree moved the selection by itself (folding hid it, its folder went away): the list
    /// follows.
    fn follow_selection(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(id) = self.tree.selected_folder().map(String::from) {
            if self.open.as_deref() != Some(id.as_str()) { self.open_folder(cx, &id); }
        }
    }

    /// Folds the temporarily opened compact sidebar after an explicit user activation
    /// (click or Enter/Space), keeping arrow-key traversal open (SG-2).
    fn finish_compact_activation(&mut self) -> bool {
        if self.auto_sidebar() && self.compact_side_open {
            self.compact_side_open = false;
            return true;
        }
        false
    }

    fn fold_compact_sidebar(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.finish_compact_activation() {
            self.reveal_strip_selection(self.frame(cx).side);
        }
    }

    /// Opens a folder and moves a retained search into it.
    fn open_folder(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        // another folder starts on All
        let changed = self.open.as_deref() != Some(id);
        if changed { self.tab = Tab::All; }
        // Settings > Message list > Clear search when switching folders: off keeps the search and
        // runs it again in the folder opened (the same folder, or an emptied search, still clears)
        let mail_search_visible = self.view == RailItem::Mail;
        let retained = changed.then(|| self.retained_search(SearchScope::for_navigation(id))).flatten();
        // opened from its Favourites row: that row keeps the selection, the tree is not unfolded
        let from_favourite = matches!(self.tree.outline.selected(), Some(Key::Favourite(f)) if f == id);
        if !from_favourite { self.tree.select_folder(id); }
        self.open = Some(id.to_string());
        self.open_tag = None;
        if !from_favourite { self.reveal_selection(cx); }
        if self.folded() { self.reveal_strip_selection(self.frame(cx).side); }
        if let Some(search) = retained {
            self.timers.cancel(Timer::Search);
            return self.load_search(cx, search);
        }
        if self.searching.take().is_some() || mail_search_visible && !self.search.text().is_empty() {
            if mail_search_visible { self.search.field_mut().set_text(""); }
            self.timers.cancel(Timer::Search);
        }
        let demo = self.demo_tabbed(DemoList::Folder(id.to_string()));
        self.load_list(cx, self.folder_list_filter(id), Some(demo));
    }

    fn open_tag(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let retained = (self.open_tag.as_deref() != Some(id)).then(|| self.retained_search(SearchScope::Tag(id.to_owned()))).flatten();
        let key = Key::Tag(id.to_string());
        self.tree.outline.reveal(&key);
        self.tree.outline.select(&key);
        self.reveal_selection(cx);
        self.open = None;
        self.open_tag = Some(id.to_string());
        self.tab = Tab::All;
        self.timers.cancel(Timer::Search);
        if let Some(search) = retained { return self.load_search(cx, search); }
        self.searching = None;
        self.search.field_mut().set_text("");
        self.load_tag(cx, id);
    }

    fn load_tag(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let mut filter = mail::tag_filter(id);
        if let Some(predicate) = self.tab.predicate() {
            filter = json!({"operator": "AND", "conditions": [filter, crate::gsearch::mailbox_search_filter(predicate, None, mail::role_id)]});
        }
        self.load_list(cx, filter, self.demo_tag_list(id));
    }

    fn keep_search_on_navigation(&self) -> bool {
        !self.navigation_search_text().is_empty()
            && !settings::Settings::load().bool("clearSearchOnFolderChange", false)
    }

    /// The mail search a folder or tag click carries along: the field's text while Mail shows it,
    /// otherwise the search Mail last ran (the field then holds another page's query).
    fn navigation_search_text(&self) -> &str {
        if self.view == RailItem::Mail { self.search.text().trim() }
        else { self.search_text().map(str::trim).unwrap_or_default() }
    }

    fn retained_search(&self, scope: SearchScope) -> Option<ActiveSearch> {
        self.keep_search_on_navigation().then(|| {
            let text = self.navigation_search_text().to_owned();
            let date_preset = self.search_preset_for(&text);
            ActiveSearch { text, scope, date_preset }
        })
    }

    fn demo_tag_list(&self, id: &str) -> Option<DemoList> {
        let Session::Demo { account } = self.session else { return None };
        Some(self.demo_tabbed(DemoList::Search { account, hits: demo::tag_hits(account, id, self.demo_now) }))
    }

    /// Starts a new list (a folder's, a search's): the list empties, nothing is open, and the
    /// first page comes from the demo at once or from the server on a worker.
    fn load_list(&mut self, cx: &mut Cx<'_, Msg>, filter: Value, demo_list: Option<DemoList>) {
        let mut request = crate::mail_scope::Request { title: self.list_title(), ..Default::default() };
        if let Some(id) = self.open_tag.as_ref() {
            if !crate::tags::defs_for(&self.rec_account()).iter().any(|tag| &tag.id == id) {
                request.reason = Some(format!("Can't resolve tag “{id}”."));
            }
        }
        if filter["unified"] == true && self.tab != list_head::Tab::All {
            request.query = crate::gsearch::parse(filter["text"].as_str().unwrap_or_default());
        }
        if !self.demo && self.open.as_deref() == Some(mail::STARRED) {
            request.local = Some(crate::mail_scope::LocalView::Starred);
            if let Some(predicate) = self.tab.predicate() { request.query = crate::gsearch::parse(predicate); }
        }
        self.load_view(cx, filter, demo_list, request);
    }

    fn load_view(&mut self, cx: &mut Cx<'_, Msg>, filter: Value, demo_list: Option<DemoList>, request: crate::mail_scope::Request) {
        self.ai_note_list_policy();
        self.fm.mark_read_after_search = None;
        self.store_left_list();
        if matches!(self.fm.ask, Some(folder_menu::Ask::MarkRead { .. })) {
            self.fm.ask = None;
            self.fm.pending_read = None;
        }
        let load = mail::start_view(filter, request);
        crate::search_ui::highlight_query(self.search_text().unwrap_or_default());
        if self.searching.is_some() { mail::mark_search(load.generation); }
        self.desk.open_when_listed = None;
        self.comp.restore_answered = None;
        self.checks_return = None;
        self.mlist.replace(Vec::new());
        if self.reader.guard.current().is_none() { self.ai_context_changed(cx); }
        self.close_reader(cx);
        self.reading = false;
        let demo_list = if mail::list_scope_reason().is_some() { None } else { demo_list };
        self.land_first_page(cx, load, demo_list);
        cx.request_redraw_all();
    }

    /// Read cached sender pictures for the landed list within a small time budget before draw.
    fn warm_list_avatars(&self) {
        if self.signing_out || self.mlist.rows.is_empty() { return; }
        let (client, owner) = match &self.session {
            Session::Live { client, .. } => (Some(client.clone()), client.state_key()),
            Session::Demo { account } => (None, format!("demo:{account}")),
            _ => return,
        };
        let access = crate::avatars::Access::read();
        access.update();
        let junk_folder = self.searching.is_none() && self.open.as_deref().is_some_and(|id| mail::mailbox_role(id) == "junk");
        let scope = crate::avatars::account_scope(&owner);
        crate::avatars::warm(
            self.mlist.rows.iter().map(|r| &r.avatar_sender),
            junk_folder,
            &access,
            self.contacts.sender_photos_loading(),
            client.as_ref(),
            &scope,
        );
    }

    /// A new list's first page is in the list state: the rows from the top.
    fn list_landed(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai_note_list_policy();
        if let Some(scope) = mail::list_scope().filter(|scope| !scope.failures.is_empty()) {
            self.status = format!("Partial results. Refresh before marking all as read. {}", crate::unified::source_errors(&scope.failures)).as_warning();
        }
        self.mlist.replace(mail::list_rows());
        self.warm_list_avatars();
        self.want_search_snippets();
        self.sched_list_read();
        if let Some(id) = self.desk.open_when_listed.take() { self.show_message(cx, &id); }
        self.try_finish_composer_answered_restore(cx);
        if self.fm.mark_read_after_search.take() == Some(mail::list_generation()) && !self.search_pending() {
            self.mark_all_read(cx);
        }
        cx.request_redraw_all();
    }

    /// The same list changed (a page, a sync, a mark): the rows again, the place kept.
    fn list_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai_note_list_policy();
        if self.tab != Tab::All { if let Some(id) = self.reader.guard.current() { mail::keep_listed(id); } }
        let was_empty = self.mlist.rows.is_empty();
        self.mlist.rebuild(mail::list_rows());
        if was_empty { self.warm_list_avatars(); }
        self.want_search_snippets();
        self.sched_list_read();
        self.try_finish_composer_answered_restore(cx);
        // the open message left the list (moved, deleted elsewhere): the reader closes
        if let Some(id) = self.reader.guard.current().map(String::from) {
            if mail::email(&id).is_none() && !self.reading
                && self.comp.restore_answered.as_ref().is_none_or(|(_, rid)| rid != &id)
            {
                self.close_reader(cx);
            }
        }
        cx.request_redraw_all();
    }

    /// Whether the list is ready to ask for its next page (near the end, or emptied while more
    /// remains on the server) and `mail::start_more` gives one.
    fn start_more_if_needed(&mut self) -> Option<mail::MoreLoad> {
        if !(self.mlist.near_end() || self.mlist.rows.is_empty()) || !mail::has_more() || mail::list_loading() { return None; }
        mail::start_more()
    }

    /// Rows folded into similar-emails groups, or removals that emptied the list, can leave a list
    /// shorter than its window: nothing scrolls, so the wheel never asks for the next page. While
    /// all the rows fit, the next page is asked for here, once per loaded length of this list (a
    /// page that brings nothing new or fails does not ask again).
    fn start_short_more(&mut self) -> Option<mail::MoreLoad> {
        let at = (mail::list_generation(), mail::list_counts().1);
        if self.rx.auto_more_at.is_some_and(|prev| prev != at) { self.rx.auto_more_at = None; }
        if self.view != RailItem::Mail || !self.list_shown() || !self.mlist.fits() || !mail::has_more() || mail::list_loading() { return None; }
        if self.rx.auto_more_at == Some(at) { return None; }
        let m = self.start_more_if_needed()?;
        self.rx.auto_more_at = Some(at);
        Some(m)
    }

    fn more_if_short(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(m) = self.start_short_more() { self.fetch_more_page(cx, m); }
    }

    /// The view came near the end of the loaded rows (or removals emptied it): the next page.
    fn more_if_near_end(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(m) = self.start_more_if_needed() { self.fetch_more_page(cx, m); }
    }

    fn fetch_more_page(&mut self, cx: &mut Cx<'_, Msg>, m: mail::MoreLoad) {
        match (&self.session, &self.demo_list) {
            (Session::Demo { account }, Some(src)) => {
                let n = mail::page_size();
                let page = match src {
                    DemoList::Folder(id) => demo::page(*account, id, m.pos(), n, self.demo_now, mail::list_collapsed()),
                    DemoList::Search { account, hits } => demo::search_page(*account, hits, m.pos(), n, self.demo_now, mail::list_collapsed()),
                };
                self.more_landed(cx, &m, Ok((page, Default::default())));
            }
            (Session::Live { client, .. }, _) => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = mail::fetch_more(&c, &m);
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.more_landed(cx, &m, res); } });
                });
            }
            _ => { let _ = mail::more_loaded(&m, Err("no source".into())); }
        }
    }

    fn more_landed(&mut self, cx: &mut Cx<'_, Msg>, m: &mail::MoreLoad, res: mail::MorePage) {
        let (landed, error) = mail::more_loaded(m, res);
        let at = (mail::list_generation(), mail::list_counts().1);
        if self.rx.auto_more_at.is_some_and(|prev| prev != at) { self.rx.auto_more_at = None; }
        match landed {
            mail::MoreLanded::Dropped => { self.rx.auto_more_at = None; }
            mail::MoreLanded::Append(start) => {
                // the rows are taken, not copied; the ones there keep their places
                if !self.mlist.append_with(|rows| mail::append_rows(rows, start)) { self.mlist.rebuild(mail::list_rows()); }
                self.want_search_snippets();
                self.try_finish_composer_answered_restore(cx);
                cx.request_redraw_all();
            }
            mail::MoreLanded::Rebuild => self.list_changed(cx),
        }
        if let Some(error) = error {
            self.status = error.as_error();
            cx.request_redraw_all();
        }
    }

    /// Brings the list up to date after a push (server path): what changed when the states
    /// allow it, else a reload of what is loaded. The place, the selection and the open
    /// message stay (no reveal, no reset).
    fn sync_list(&mut self) {
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        match mail::start_sync(&c) {
            mail::SyncStart::Skip => {}
            mail::SyncStart::Full => { self.reload_list(); }
            mail::SyncStart::Delta(job) => {
                std::thread::spawn(move || {
                    let res = mail::fetch_delta(&c, &job);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        // the open conversation follows (a reply sent elsewhere, a message gone),
                        // fetched again only when the delta touches it
                        let touched = match &res { Ok(Some(d)) => sh.conv_touched(d), _ => true };
                        if mail::list_generation() == job.generation() { match &res { Ok(_) => sh.conn_answered(cx, true), Err(e) => sh.conn_lost(cx, e, true) } }
                        let (full, again) = mail::sync_landed(&c, job, res);
                        sh.list_changed(cx);
                        if touched { sh.conv_refresh(cx); }
                        if full { sh.reload_list(); } else if again { sh.sync_list(); }
                    });
                });
            }
        }
    }

    /// The loaded list read again (live session), the rows kept until the answer. False: no
    /// list to read again (none started).
    fn reload_list(&mut self) -> bool {
        let Session::Live { client, .. } = &self.session else { return false };
        let c = client.clone();
        let Some(job) = mail::start_reload() else { return false };
        std::thread::spawn(move || {
            let res = mail::fetch_view(&c, job.filter.clone(), job.n, &job.loaded, job.unread_first, job.collapse, job.request.clone());
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if mail::list_generation() == job.generation() { match &res { Ok(_) => sh.conn_answered(cx, true), Err(e) => sh.conn_lost(cx, e, true) } }
                mail::reload_landed(&c, &job, res);
                sh.list_changed(cx);
            });
        });
        true
    }

    /// A request was answered: when failed writes left the list stale, the list and folders
    /// are read again, once (`writeq::Stale`).
    fn writes_ok(&mut self) {
        if !self.writes_stale.begin() { return; }
        let Session::Live { client, .. } = &self.session else { return self.writes_stale.landed(true) };
        let c = client.clone();
        // the folders in full: the counts failed writes moved are the server's again
        self.reload_folders_from(true);
        let Some(job) = mail::start_reload() else { return self.writes_stale.landed(true) };
        std::thread::spawn(move || {
            let res = mail::fetch_view(&c, job.filter.clone(), job.n, &job.loaded, job.unread_first, job.collapse, job.request.clone());
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.writes_stale.landed(res.is_ok());
                if mail::list_generation() == job.generation() { match &res { Ok(_) => sh.conn_answered(cx, true), Err(e) => sh.conn_lost(cx, e, true) } }
                mail::reload_landed(&c, &job, res);
                sh.list_changed(cx);
            });
        });
    }

    /// A mail write failed: its counts and rows go back at once (not by a reload against a
    /// server that may not answer), the list is marked stale and read again on the next
    /// answered request; at once when the server did answer (it refused the change).
    fn write_failed(&mut self, cx: &mut Cx<'_, Msg>, deltas: &[(String, i64, i64)], revert: &mail::Revert, e: &str) {
        crate::ui::actions::undo_counts(deltas);
        if mail::settle(revert, false) { self.rows_put_back(); }
        self.writes_stale.failed();
        self.folders_changed(cx);
        if !crate::writeq::unreachable(e) { self.writes_ok(); }
    }

    /// The list's rows (and the reader's star and tags) after a failed write put them back.
    fn rows_put_back(&mut self) {
        self.mlist.rebuild(mail::list_rows());
        self.refresh_retained_header();
    }

    /// Asks the server for the mail storage (live session), at most once per `STORAGE_EVERY`:
    /// at sign-in and with the folder reloads a push brings (new mail, deletes, moves).
    fn refresh_storage(&mut self) {
        let Session::Live { client, .. } = &self.session else { return };
        if self.storage_at.is_some_and(|t| t.elapsed() < STORAGE_EVERY) { return; }
        self.storage_at = Some(std::time::Instant::now());
        let c = client.clone();
        std::thread::spawn(move || {
            let Ok(q) = c.quota() else { return };
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) || sh.storage == q { return; }
                sh.storage = q;
                // the meter took (or gave back) room at the tree's foot: keep the selection seen
                let h = sh.side_parts(sh.frame(cx).side).tree.h;
                sh.scroll_tree(0.0, h);
                sh.reveal_selection(cx);
                cx.request_redraw_all();
            });
        });
    }

    /// Reload the folders after a push (live session).
    fn reload_folders(&mut self) {
        self.reload_folders_from(false);
    }

    /// [`Shell::reload_folders`]; `full`: every folder is read again (Mailbox/get), not only
    /// what changed on the server: counts moved here by writes that then failed never changed
    /// there, so a Mailbox/changes delta would leave them wrong.
    fn reload_folders_from(&mut self, full: bool) {
        self.refresh_storage();
        self.retention_check();
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        let since = if full { None } else { mail::mailboxes_since(&c, false) };
        std::thread::spawn(move || {
            let load = match mail::fetch_mailboxes(&c, since) {
                Ok(l) => l,
                Err(e) => {
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        // the full read after failed writes did not go: the counts stay stale
                        if full { sh.writes_stale.failed(); }
                        sh.conn_lost(cx, &e, false);
                    });
                    return;
                }
            };
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.conn_answered(cx, false);
                if mail::mailboxes_loaded(&c, load).is_some() { sh.folders_changed(cx); }
                // the server answers again: a list left wrong by failed writes is read again
                sh.writes_ok();
            });
        });
    }

    // ---------------- search ----------------

    /// The search field's debounce ran out (or Enter): the text's results replace the list,
    /// or the folder's own list comes back when the text was emptied.
    pub(super) fn run_search(&mut self, cx: &mut Cx<'_, Msg>, record: bool) {
        self.timers.cancel(Timer::Search);
        if self.view != RailItem::Mail { return; }
        match search_step(self.search.text(), self.search_text()) {
            SearchStep::Nothing => {}
            SearchStep::Restore => {
                self.searching = None;
                if let Some(id) = self.open.clone() { self.open_folder(cx, &id); }
                else if let Some(id) = self.open_tag.clone() { self.load_tag(cx, &id); }
            }
            SearchStep::Run(text) => {
                // the history is the profile's: not written by the demo
                if record && !self.demo { crate::search_ui::searched(&self.rec_account(), &text); }
                let scope = self.searching.as_ref().map_or_else(|| self.initial_search_scope(), |s| s.scope.clone());
                let date_preset = self.search_preset_for(&text);
                self.load_search(cx, ActiveSearch { text, scope, date_preset });
            }
        }
    }

    fn search_text(&self) -> Option<&str> {
        self.searching.as_ref().map(|search| search.text.as_str())
    }

    fn search_pending(&self) -> bool { search_step(self.search.text(), self.search_text()) != SearchStep::Nothing }

    fn search_preset_for(&self, text: &str) -> Option<u8> {
        let search = self.searching.as_ref()?;
        search.date_preset.filter(|_| crate::gsearch::parse(&search.text).mail.after == crate::gsearch::parse(text).mail.after)
    }

    fn initial_search_scope(&self) -> SearchScope {
        if let Some(id) = &self.open_tag { return SearchScope::Tag(id.clone()); }
        match self.open.as_deref() {
            Some(id) if crate::unified::is_folder(id) || crate::shared_mail::is_shared(id)
                || (id != "__scheduled" && settings::str_pref("searchDefaultScope", "all") == "folder") =>
                SearchScope::Folder(id.to_string()),
            _ => SearchScope::Account,
        }
    }

    fn load_search(&mut self, cx: &mut Cx<'_, Msg>, search: ActiveSearch) {
        let parsed = crate::gsearch::parse(&search.text);
        let title = self.describe_search_scope(&search.scope, &parsed);
        let profiles: Vec<_> = self.accounts.iter().map(|row| row.login.clone()).collect();
        let mut request = crate::mail_scope::Request::search(parsed, title, &profiles);
        let unified = matches!(&search.scope, SearchScope::Folder(id) if crate::unified::is_folder(id));
        let login = self.rec_account();
        let tag_conditions = if unified { Vec::new() } else {
            if !request.includes(&login) { request.reason.get_or_insert_with(|| "The requested account is outside this view.".into()); }
            if let SearchScope::Tag(id) = &search.scope {
                if !crate::tags::defs_for(&login).iter().any(|tag| &tag.id == id) {
                    request.reason.get_or_insert_with(|| format!("Can't resolve tag “{id}”."));
                }
            }
            match request.tag_conditions(&login) {
                Ok(conditions) => conditions,
                Err(reason) => { request.reason.get_or_insert(reason); Vec::new() }
            }
        };
        let filter = if self.demo || unified {
            search.scope.resolved_filter(&request.query, tag_conditions)
        } else {
            let (view, route) = search.scope.live_route();
            request.local = Some(view);
            route
        };
        if self.demo && crate::gsearch::empty_mail_scope(filter.get("filter").unwrap_or(&filter)) {
            request.reason.get_or_insert_with(|| format!("The requested mailbox is unavailable in this account."));
        }
        if self.demo && request.account.is_some() && !request.includes(&login) && !(unified && crate::unified::cross_account()) {
            request.reason.get_or_insert_with(|| "The requested account is outside this view.".into());
        }
        self.searching = Some(search);
        let hits = if request.reason.is_none() { self.searching.as_ref().and_then(|search| self.demo_search_request(search, &request)) } else { None };
        self.load_view(cx, filter, hits, request);
    }

    fn demo_search(&self, search: &ActiveSearch) -> Option<DemoList> {
        self.demo_search_request(search, &mail::list_request())
    }

    fn demo_search_request(&self, search: &ActiveSearch, request: &crate::mail_scope::Request) -> Option<DemoList> {
        let Session::Demo { mut account } = self.session else { return None };
        let text = &search.text;
        if let Some(login) = &request.account {
            let target = self.accounts.iter().find(|row| &row.login.key == login).and_then(|row| row.demo_index);
            let combined = matches!(&search.scope, SearchScope::Folder(id) if crate::unified::is_folder(id))
                && crate::unified::cross_account();
            let Some(target) = target.filter(|target| *target == account || combined) else {
                return Some(DemoList::Search { account, hits: vec![] });
            };
            account = target;
        }
        let login = self.demo_login(account);
        let run = |folder| demo::search(account, &login, text, self.demo_now, folder);
        if let SearchScope::Folder(id) = &search.scope {
            if crate::unified::is_folder(id) {
                return Some(DemoList::Search { account, hits: demo::unified_hits(account, &login, id, self.demo_now, Some(text)) });
            }
            if id == mail::STARRED {
                return Some(DemoList::Search { account, hits: run(None).into_iter()
                    .filter(|(folder, k)| demo::message(account, folder, *k, self.demo_now)["keywords"]["$flagged"] == true)
                    .collect() });
            }
            return Some(DemoList::Search { account, hits: run(Some(id)) });
        }
        let mut hits = run(None);
        if let SearchScope::Tag(id) = &search.scope {
            hits.retain(|(folder, k)| crate::tags::has(&demo::message(account, folder, *k, self.demo_now), id));
        }
        Some(DemoList::Search { account, hits })
    }

    /// Escape in the search field: the text goes, and with it the results.
    fn clear_search(&mut self, cx: &mut Cx<'_, Msg>) {
        self.search.field_mut().set_text("");
        self.run_search(cx, false);
    }

    // ---------------- the reader ----------------

    /// Nothing open (another list, a selection of several): the pending loads and the delayed
    /// mark are dropped.
    fn close_reader(&mut self, cx: &mut Cx<'_, Msg>) {
        self.close_reader_for(cx, OpenMode::Activate);
    }

    fn close_reader_for(&mut self, cx: &mut Cx<'_, Msg>, mode: OpenMode) {
        self.clear_reader_engaged();
        // the keyboard was in the reader (its cards, a card that went): it goes back to the list
        // rather than staying on "No message selected"
        if self.focus_in_reader() && self.list_shown() { self.focus.focus(Fid::List); }
        self.reader.kb_focus = false;
        if self.reader.guard.current().is_some() { self.reader_context_changed(cx, mode, None); }
        self.drop_pending_open();
        self.reader.clear(self.mlist.selected_count());
        self.reader.many_from = self.selected_from();
        self.reader.many_emails = self.selected_emails();
        self.reader_closed();
        self.timers.cancel(Timer::MarkRead);
        self.drop_held_activation();
        self.timers.cancel(Timer::Open);
    }

    /// The selection summary follows the live selection's count and senders. With
    /// fewer than two selected it is gone (the list lost them, or a delete took them).
    fn sync_many(&mut self, cx: &mut Cx<'_, Msg>) {
        let rp::Shown::Many(n) = self.reader.shown else { return };
        if self.mlist.selected_count() != n { return self.selection_changed(cx); }
        self.reader.many_from = self.selected_from();
        self.reader.many_emails = self.selected_emails();
    }

    /// The emails the selected rows stand for, as their actions (and a confirmation) count them: a
    /// similar-emails group's row each member, a conversation's row each of its messages.
    fn selected_emails(&self) -> usize {
        self.mlist.sel.iter().filter_map(|i| self.mlist.rows.get(i)).map(|r| r.emails.max(1)).sum()
    }

    /// The list's selection changed: one message opens (with the pane on), several show their
    /// count, none empties the reader.
    /// Who the selected messages are from: "A, B and C" (the first three kinds, "and N more" after).
    fn selected_from(&self) -> String {
        let mut names: Vec<&str> = Vec::new();
        for i in self.mlist.sel.iter() {
            if let Some(r) = self.mlist.rows.get(i) { if !names.contains(&r.sender.as_str()) { names.push(&r.sender); } }
        }
        match names.len() {
            0 => String::new(),
            1 => format!("From {}", names[0]),
            2 | 3 => format!("From {} and {}", names[..names.len() - 1].join(", "), names[names.len() - 1]),
            n => format!("From {}, {} and {} more", names[0], names[1], n - 2),
        }
    }

    fn selection_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        self.selection_changed_for(cx, OpenMode::Activate);
    }

    fn selected_draft_preview(&self) -> Option<&str> {
        if !self.rx.layout_preview || self.list_only() || self.mlist.checking() { return None; }
        let id = self.mlist.single()?.id.as_str();
        (self.reader.guard.is_open(id) && self.message_is_draft(id)).then_some(id)
    }

    /// A row click can activate a draft that resize opened as a preview.
    fn activate_list_selection(&mut self, cx: &mut Cx<'_, Msg>) {
        match self.selected_draft_preview().map(String::from) {
            Some(id) => self.open_message(cx, &id),
            None => self.selection_changed(cx),
        }
    }

    fn selection_changed_for(&mut self, cx: &mut Cx<'_, Msg>, mode: OpenMode) {
        // what the list asks for now decides: a message waiting for its page (`defer_open`) that
        // is no longer the one selected goes (the selection back on the message on screen, a
        // check, the list alone); one still selected is asked for again below and waits on
        if self.rx.pending_open.as_ref().is_some_and(|p| self.mlist.single().map(|m| m.id.as_str()) != Some(p.id.as_str()) || self.mlist.checks() || self.list_only()) {
            self.drop_pending_open();
        }
        if !self.mlist.checks() && (mode != OpenMode::RestoreChecks || self.list_only()) {
            self.checks_return = None;
        }
        if self.list_only() { return; }
        // One check leaves the reader on the previously viewed message and the bulk target
        // on the checked row. Returning from the summary restores the same combination.
        if self.mlist.checking() && self.mlist.selected_count() == 1 {
            if matches!(self.reader.shown, rp::Shown::Many(_)) {
                if let Some(id) = self.retained_check_reader().map(str::to_owned) {
                    self.open_selected_message(cx, &id, OpenMode::RestoreChecks);
                } else { self.close_reader_for(cx, mode); }
            }
            return;
        }
        // several checked: the summary takes the reader; the message it showed is remembered
        if self.mlist.checks() {
            if let Some(id) = self.reader.guard.current() {
                if self.reader.is_ready() || self.retained_check_reader() != Some(id) {
                    self.checks_return = Some(CheckedReader {
                        generation: mail::list_generation(),
                        id: id.to_owned(),
                        conversation: self.reader.conv.as_ref().map(super::thread_view::Conv::save_view),
                        scroll: self.reader.check_scroll_offset(),
                    });
                }
            }
        }
        match self.mlist.single().map(|m| m.id.clone()) {
            Some(id) if self.reader.guard.is_open(&id) => {
                if self.reader.is_ready() { self.checks_return = None; }
                self.refresh_retained_header();
            }
            Some(id) => self.open_selected_message(cx, &id, mode),
            None => {
                if !self.mlist.checks() { self.checks_return = None; }
                self.close_reader_for(cx, mode);
            }
        }
    }

    fn open_selected_message(&mut self, cx: &mut Cx<'_, Msg>, id: &str, mode: OpenMode) {
        let automatic = mode.selection_starts_read_and_receipt();
        self.open_message_in(cx, id, automatic, automatic, mode);
    }

    /// Opens message `id` in the reader: the list's copy for the header at once, the full
    /// message from the demo or a worker, and the mark as read by the setting.
    fn open_message(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        self.open_message_with_policy(cx, id, true, true);
    }

    fn open_message_with_policy(&mut self, cx: &mut Cx<'_, Msg>, id: &str, may_mark_read: bool, may_send_receipt: bool) {
        self.open_message_in(cx, id, may_mark_read, may_send_receipt, OpenMode::Activate);
    }

    fn reader_context_changed(&mut self, cx: &mut Cx<'_, Msg>, mode: OpenMode, next_row: Option<&str>) {
        match mode {
            OpenMode::Activate | OpenMode::RestoreChecks => self.ai_context_changed(cx),
            OpenMode::LayoutPreview => self.ai_preview_changed(next_row),
        }
    }

    fn open_message_in(&mut self, cx: &mut Cx<'_, Msg>, id: &str, may_mark_read: bool, may_send_receipt: bool, mode: OpenMode) {
        crate::ui::framerec::stage(|| format!("click {id}"));
        // a start of the HTML view given up for being slow is tried again with this open
        #[cfg(windows)]
        { self.rx.web_start_held = false; }
        // a message whose body is cached waits, out of view, until its page is laid out, and
        // the message on screen stays until then: both change in one frame (`defer_open`)
        if self.defer_open(cx, id, may_mark_read, may_send_receipt, mode) { return; }
        // one cached that cannot wait (nothing on screen to keep, a conversation, a text body)
        // still shows in this call: its header never stands over an empty body for a frame
        let instant = self.instant_body(id, mode);
        self.open_message_now(cx, id, may_mark_read, may_send_receipt, mode, instant);
    }

    /// [`Self::open_message_in`] now. `instant`: the message as the cache holds it, shown in this
    /// call (no worker, so no frame shows its header over an empty body).
    fn open_message_now(&mut self, cx: &mut Cx<'_, Msg>, id: &str, may_mark_read: bool, may_send_receipt: bool, mode: OpenMode, instant: Option<InstantBody>) {
        self.drop_pending_open();
        self.note_travel(id);
        if self.reader.guard.current() != Some(id) {
            self.reader_engaged = self.reading;
            self.reader_context_changed(cx, mode, Some(id));
        } else if self.ai_compact_approval_open() {
            self.ai_compact_back(cx);
        }
        // opened on Unread / Starred: it stays listed once read (or unstarred) this visit
        if self.tab != Tab::All { mail::keep_listed(id); }
        let listed = if id == demo::LONG_ID { None } else { mail::email(id) };
        let me = self.me();
        // the message on screen goes at the click, its page too: the reader's own ground shows
        // until the next one is ready (then its skeleton, after `SHOW_AFTER`), never the one before
        if self.reader.guard.current() != Some(id) {
            #[cfg(feature = "servo-reader")]
            self.upgrade_reader_to_servo_on_open(cx);
            // (a message from the cache shows in this call: its page swaps in over the one on
            // screen, or takes it from view itself, `defer_open`)
            if instant.is_none() { self.page_away(); }
        }
        let seq = self.reader.opening(id, listed.as_ref(), &me);
        // the messages next to it are warmed now, alongside its own load
        self.prefetch_bodies(id, &[]);
        self.rx.layout_preview = mode == OpenMode::LayoutPreview;
        self.timers.cancel(Timer::MarkRead);
        // (an earlier open's held activation never follows this one; a commit's own is kept)
        if !self.rx.mark_on_reveal { self.drop_held_activation(); }
        self.timers.cancel(Timer::Open);
        let plan = if may_mark_read { rp::mark_plan(crate::msgload::mark_delay(&settings::snapshot()), true) } else { MarkRead::Never };
        let hide_inline = settings::bool_pref("hideInlineImageAttachments", true);
        // the mark waits for the message to show: one that fails to load is not marked read
        if let Some(b) = instant {
            crate::ui::framerec::stage(|| format!("instant {id}"));
            let res = Ok((b.m, b.thread, Some((*b.prepared).clone())));
            self.message_landed(cx, seq, id, res, plan, may_send_receipt, hide_inline, b.client, mode);
            // (its page was taken by `show_page` if the message shows one; never by a later show)
            self.drop_page_made();
            return cx.request_redraw_all();
        }
        match &self.session {
            Session::Demo { .. } => {
                let res = self.demo_open_body(id).map(|(m, thread)| (m, thread, None)).ok_or_else(|| "The demo has no such message.".to_string());
                // (`MDMAIL_DEMO_LATENCY_MS`: a message not opened before arrives after the delay, as a server's would)
                let lat = preload::demo_latency();
                let fresh = !lat.is_zero() && demo_opened().lock().map(|mut s| s.insert(id.to_string())).unwrap_or(false);
                if fresh {
                    let id = id.to_string();
                    std::thread::spawn(move || {
                        std::thread::sleep(lat);
                        post::hop(move |sh, cx| sh.message_landed(cx, seq, &id, res, plan, may_send_receipt, hide_inline, None, mode));
                    });
                } else {
                    self.message_landed(cx, seq, id, res, plan, may_send_receipt, hide_inline, None, mode);
                }
            }
            Session::Live { client, .. } => {
                let session = client.clone();
                // read through the row's own login and account (a unified-inbox row of a shared
                // account or another login): never the same id in the active account
                let Some(c) = self.row_client(id) else {
                    let res = Err("That account is not connected.".to_string());
                    return self.message_landed(cx, seq, id, res, plan, may_send_receipt, hide_inline, None, mode);
                };
                let id = id.to_string();
                // the HTML, its inline pictures and the conversation (U5: no longer text only); a
                // similar-emails group stacks its members as a conversation (`crate::similar`):
                // the list's copies, each card's body fetched as it opens
                let group = mail::similar_thread(&id);
                let want_thread = crate::msgload::threading(&settings::snapshot()) && group.is_none();
                let tid = crate::msgload::list_thread(&id);
                let observe = self.ai_reader_observer();
                std::thread::spawn(move || {
                    let res = crate::assistant::tools::mail_observer::reader(&c, observe, || {
                        crate::msgload::fetch_for_open_in(&c, &id, want_thread, tid)
                    }).map(|(m, t)| {
                        let prepared = crate::msgload::prepared_body(&c, &id, &m);
                        let thread = group.unwrap_or_else(|| t.map(|t| t.as_ref().clone()).unwrap_or_default());
                        (m, thread, Some(prepared))
                    });
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&session) { return; }
                        sh.message_landed(cx, seq, &id, res, plan, may_send_receipt, hide_inline, Some(c.clone()), mode);
                    });
                });
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// The demo's message `id` as an open gets it, and its conversation (threading on).
    pub(super) fn demo_open_body(&self, id: &str) -> Option<(Arc<Value>, Vec<Value>)> {
        let mut m = if id == demo::LONG_ID { Some(demo::long_message(self.long_bytes, self.demo_now)) } else { demo::body(id, self.demo_now) };
        if self.rx.reader_fixture {
            if let Some(m) = m.as_mut() { crate::tnef::demo_message(m); }
        }
        // its keywords and folders as the list has them now (marked read or unread, moved), as a
        // server returns them
        if let (Some(listed), Some(m)) = (mail::email(id), m.as_mut()) {
            for k in ["keywords", "mailboxIds"] { if !listed[k].is_null() { m[k] = listed[k].clone(); } }
        }
        if let (Some(b), Some(m)) = (self.rx.demo_bodies.get(id).or(self.rx.demo_body.as_ref()), m.as_mut()) {
            for k in ["subject", "from", "to", "htmlBody", "textBody", "bodyValues", "attachments"] { m[k] = b[k].clone(); }
        }
        let threading = crate::msgload::threading(&settings::snapshot());
        if let Some(latest) = self.rx.demo_thread.last() {
            let mut latest = latest.clone();
            latest["id"] = json!(id);
            m = Some(latest);
        }
        let thread = if threading { self.listed_thread(id) } else { vec![] };
        m.map(|m| (Arc::new(m), thread))
    }

    /// The open message's body landed: the mark as read the setting asked for starts now, and
    /// only if it loaded and is still the one open.
    fn mark_when_shown(&mut self, cx: &mut Cx<'_, Msg>, id: &str, plan: MarkRead) {
        if !self.reader.is_ready() || !self.reader.guard.is_open(id) { return; }
        // its page was not confirmed on screen at the open: the mark waits for its reveal
        if self.rx.mark_on_reveal {
            if let Some(h) = self.rx.held.as_mut().filter(|h| h.id == id) { h.plan = Some(plan); return; }
        }
        match plan {
            MarkRead::Now => self.mark_read(cx, id),
            MarkRead::After(d) => { self.reader.mark.arm(id); self.timers.arm_in(Timer::MarkRead, cx.now(), d); }
            MarkRead::Never => {}
        }
    }

    /// Apply the row and count changes together for reader opens and sent replies.
    fn mark_read_row(&mut self, id: &str, earlier: Option<&serde_json::Value>) -> (Vec<(String, i64, i64)>, mail::Revert) {
        // Prefer the current list state if a sync already delivered this mark.
        // Another account's folders can have the same ids as ours.
        let local = mail::email(id).or_else(|| if earlier.is_none() { mail::conv_message(id) } else { None });
        let deltas = local.as_ref().or(earlier).filter(|m| !mail::foreign(id) && m["keywords"]["$seen"] != true)
            .map(|m| mail::count_deltas(std::slice::from_ref(m), "read", None, false, false)).unwrap_or_default();
        mail::adjust_counts(&deltas);
        let revert = mail::revert_for(&[id.to_string()], "read");
        mail::mark_read_local(&mut self.mlist.rows, id);
        (deltas, revert)
    }

    /// Marks message `id` read: the row at once, the server on a worker (the demo keeps it in
    /// the list state only). The row goes back to unread when the server does not take it.
    fn mark_read(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let revision = self.rx.cards.read_pending(id).then(|| self.reader.guard.revision());
        if let Some(error) = self.shared_action_error(&[id.to_string()], "read", self.open.as_deref().unwrap_or(mail::CONV)) {
            self.restore_failed_card_read(id, revision);
            if revision.is_some() { self.status = error.as_warning(); cx.request_redraw_all(); }
            return;
        }
        let (deltas, revert) = self.mark_read_row(id, None);
        if !deltas.is_empty() { self.folders_changed(cx); }
        if let Session::Live { client, .. } = &self.session {
            // in the account's write lane: a Mark unread pressed right after goes after it; the
            // row's own login and account (`row_client`), never the same id in the active one
            let c = client.clone();
            // that login is not connected: the row is unread again on screen too, nothing is sent
            let Some(owner) = self.row_client(id) else {
                crate::ui::actions::undo_counts(&deltas);
                mail::settle(&revert, false);
                self.rows_put_back();
                self.restore_failed_card_read(id, revision);
                cx.request_redraw_all();
                return;
            };
            let marked_id = id.to_owned();
            crate::writeq::seen(crate::writeq::global(), &owner, id, move |res| {
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    match res {
                        Ok(()) => { mail::settle(&revert, true); sh.writes_ok(); }
                        Err(e) => {
                            sh.write_failed(cx, &deltas, &revert, &e);
                            sh.restore_failed_card_read(&marked_id, revision);
                            sh.status = format!("Could not mark the message read: {e}").as_error();
                        }
                    }
                    cx.request_redraw_all();
                });
            });
        } else {
            mail::settle(&revert, true);
        }
    }

    /// The message after (`older`) or before the open one in the list, opened.
    fn step_message(&mut self, cx: &mut Cx<'_, Msg>, older: bool) {
        if !self.reader_shown() { return; }
        // from the message waiting for its page while it is still wanted (j j goes two on, j k
        // comes back), else from the open one
        let waiting = self.rx.pending_open.as_ref().filter(|_| self.pending_wanted()).map(|p| p.id.clone());
        let at = waiting.as_deref().or(self.command_reader_id()).and_then(|id| self.mlist.index_of(id)).or(self.mlist.sel.cursor());
        let to = match at {
            Some(i) if older => i + 1,
            Some(i) => match i.checked_sub(1) { Some(j) => j, None => return },
            None => 0,
        };
        let Some(id) = self.mlist.rows.get(to).map(|r| r.id.clone()) else { return };
        self.mlist.select_id(&id);
        self.open_message(cx, &id);
        self.more_if_near_end(cx);
    }

    /// Whether reopening `id` in `open_full` can reuse the retained reader (already loaded, not a
    /// draft), and if so the read-activation state (`unread`, `MarkRead` plan) to run on reuse.
    fn retained_reopen(&self, id: &str) -> Option<(bool, MarkRead)> {
        if !(self.reader.guard.is_open(id) && self.reader.is_ready() && !self.message_is_draft(id)) {
            return None;
        }
        let unread = mail::email(id).as_ref()
            .or_else(|| self.rx.msg.as_deref())
            .is_some_and(|m| m["keywords"]["$seen"] != true);
        let plan = rp::mark_plan(crate::msgload::mark_delay(&settings::snapshot()), true);
        Some((unread, plan))
    }

    /// Reconciles cached reader metadata (`rx.msg` keywords/mailboxIds and conversation card
    /// `unread` flags) against the current mail store before re-activating a retained message.
    fn refresh_retained_metadata(&mut self, id: &str) {
        self.refresh_retained_header();
        if let Some(live) = mail::email(id) {
            if let Some(cached) = self.rx.msg.as_mut() {
                let keywords_changed = cached["keywords"] != live["keywords"];
                let mailboxes_changed = live.get("mailboxIds").is_some() && cached["mailboxIds"] != live["mailboxIds"];
                if keywords_changed || mailboxes_changed {
                    let mut updated = (**cached).clone();
                    updated["keywords"] = live["keywords"].clone();
                    if let Some(mb) = live.get("mailboxIds") {
                        updated["mailboxIds"] = mb.clone();
                    }
                    *cached = Arc::new(updated);
                }
            }
        }
        if let Some(conv) = self.reader.conv.as_mut() {
            for card in &mut conv.cards {
                if let Some(live) = mail::email(&card.id).or_else(|| mail::conv_message(&card.id)) {
                    card.unread = live["keywords"]["$seen"] != true;
                }
            }
        }
    }

    /// Re-activates a retained non-draft message on reopen (read tracking and receipt metadata
    /// refresh) without touching its scroll position. Returns `Some((unread, plan))` when reused.
    fn reopen_retained_metadata(&mut self, id: &str) -> Option<(bool, MarkRead)> {
        let (unread, plan) = self.retained_reopen(id)?;
        self.rx.layout_preview = false;
        self.refresh_retained_metadata(id);
        if self.reader.conv.is_some() {
            self.rx.cards.start_read_tracking(plan);
        }
        Some((unread, plan))
    }

    /// The pane is off: the selected message takes the list's place.
    fn open_full(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(id) = self.mlist.single().map(|m| m.id.clone()) else { return };
        self.show_full_reader(cx);
        if let Some((unread, plan)) = self.reopen_retained_metadata(&id) {
            if self.reader.conv.is_none() && unread {
                self.mark_when_shown(cx, &id, plan);
            }
            if let (Some(c), Some(m)) = (self.row_client(&id), self.rx.msg.clone()) {
                if let Some(f) = crate::reader::auto_receipt_followup(c, &m, &id, &settings::snapshot()) {
                    self.followup(f);
                    self.refresh_banners();
                }
            }
        } else {
            self.open_message(cx, &id);
        }
    }

    fn show_full_reader(&mut self, cx: &mut Cx<'_, Msg>) {
        self.reading = true;
        self.reader_engaged = true;
        self.compact_side_open = false;
        self.move_layout_focus(Fid::Reader);
        cx.request_redraw_all();
    }

    /// Leaves full-width reading mode. Returns `true` when the reader had no ready message (e.g.
    /// an in-flight load) and must be closed to invalidate its pending activation.
    fn leave_full_reader(&mut self) -> bool {
        self.drop_pending_open();
        self.dismiss_reader_overlays();
        self.reading = false;
        self.clear_reader_engaged();
        self.reader.mark = rp::PendingMark::default();
        self.timers.cancel(Timer::MarkRead);
        self.drop_held_activation();
        self.timers.cancel(Timer::Open);
        !self.reader.is_ready()
    }

    /// Back from a message shown in the list's place.
    /// Retains a successfully loaded message and its reading position until the user opens another
    /// message; invalidates any in-flight load so it cannot activate behind the list.
    fn back_to_list(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.reader_can_go_back() || self.non_reader_modal() { return; }
        if self.leave_full_reader() {
            self.close_reader(cx);
        }
        if let Some(r) = self.mlist.sel.cursor() { self.mlist.reveal(r); }
        self.move_layout_focus(Fid::List);
        cx.request_redraw_all();
    }

    fn dismiss_reader_overlays(&mut self) {
        if self.menu.as_ref().and_then(winmenu::WinMenu::picker_owner) != Some(winmenu::PickerOwner::Other) {
            self.menu = None;
        }
        self.rx.draft = None;
        self.rx.code = None;
        self.risky_close();
    }

    fn reader_can_go_back(&self) -> bool {
        full_reader_back(self.view, self.reading, self.composer_in_main())
    }

    fn tool(&mut self, cx: &mut Cx<'_, Msg>, t: Tool) {
        if !self.reader_shown() { return; }
        match t {
            Tool::Back => self.back_to_list(cx),
            Tool::Newer => self.step_message(cx, false),
            Tool::Older => self.step_message(cx, true),
            t => self.reader_tool(cx, t),
        }
        cx.request_redraw_all();
    }

    fn full_pim_catch_up(&mut self, cx: &mut Cx<'_, Msg>, view: crate::livesync::View) {
        use crate::livesync::View::*;
        match view {
            Calendar => self.calendar_changed(cx),
            Contacts => self.contacts_load(true),
            Files => self.files_pushed(),
            Identities => self.load_sender_identities(),
        }
    }

    /// On reopening the stream, read each loaded view's changes. The full-load fallback
    /// is limited separately for each collection and doesn't slow down successful deltas.
    fn catch_up_pim(&mut self, view: crate::livesync::View) {
        use crate::livesync::{self as sync, Outcome, View::*};
        let Session::Live { client, .. } = &self.session else { return };
        let client = client.clone();
        let owner = client.state_key();
        match view {
            Calendar if !self.cal.loaded && !self.cal.loading => return,
            Files if !self.files.loaded && !self.files.loading => return,
            Identities if self.sender_identities_loading => { self.sender_identities_again = true; return; }
            _ => {}
        }
        let loading = match view {
            Calendar => self.cal.loading,
            Contacts => self.contacts.loading,
            Files => self.files.loading,
            Identities => false,
        };
        if loading {
            self.pim_reconnect_pending.insert(view);
            return;
        }
        if view == Contacts {
            crate::trustbook::refresh(settings_view::trustbook_done(), client.clone(), true);
        }
        let contacts_refresh = (view == Contacts).then(crate::contacts::begin_refresh);
        let calendar_revision = self.cal.task_revision();
        std::thread::spawn(move || {
            let Some(result) = sync::run_deltas(view, &client) else { return };
            post::hop(move |sh, cx| {
                if !sh.is_live(&client) { return; }
                let result = if view == Calendar { sh.cal.delta_outcome(calendar_revision, result) } else { result };
                let next = sync::settle(view, &owner, &result);
                if let Some(deadline) = next.wake { sh.arm_pim_wake(cx.now(), deadline); }
                if next.full { sh.full_pim_catch_up(cx, view); }
                if let Outcome::Apply(ds) = result {
                    if next.apply {
                        match view {
                            Calendar => sh.apply_calendar_push(cx, &client, &ds),
                            Contacts => sh.apply_contacts_push(ds, contacts_refresh.expect("contacts refresh generation")),
                            Files => sh.apply_files_push(&ds),
                            Identities => if let Some(ids) = sync::apply_identities(&client, &ds) {
                                sh.install_sender_identities(cx, &client, &ids);
                            },
                        }
                        cx.request_redraw_all();
                    }
                }
                if next.rerun { sh.catch_up_pim(view); }
            });
        });
    }

    fn arm_pim_wake(&mut self, now: std::time::Instant, deadline: std::time::Instant) {
        if self.timers.deadline(Timer::PimWake).is_none_or(|armed| deadline < armed) {
            self.timers.arm_in(Timer::PimWake, now, deadline.saturating_duration_since(now));
        }
    }

    fn retry_pim_after_load(&mut self, view: crate::livesync::View) {
        if self.pim_reconnect_pending.remove(&view) { self.catch_up_pim(view); }
    }

    fn push_fired(&mut self, cx: &mut Cx<'_, Msg>) {
        let types = std::mem::take(&mut self.push_types);
        let r = refresh_for(types.iter().map(|s| s.as_str()));
        use crate::livesync::View;
        let reconnect = types.contains("Reconnect");
        if r.identities { self.catch_up_pim(View::Identities); }
        if reconnect {
            if r.contacts { self.catch_up_pim(View::Contacts); }
            if r.files { self.catch_up_pim(View::Files); }
            if r.calendar { self.catch_up_pim(View::Calendar); }
        } else {
            if r.contacts { self.contacts_load(true); }
            if r.files { self.files_pushed(); }
            if r.calendar { self.calendar_changed(cx); }
        }
        if r.folders { self.reload_folders_from(false); }
        if r.new_mail {
            if let Session::Live { client, .. } = &self.session { app::check_new_mail(client.clone()); }
            self.refresh_other_counts();
        }
        // A mailbox change may alter a search binding without changing the Email state.
        if types.contains("Mailbox") && (mail::list_request().local.is_some() || mail::showing_unified()) && !mail::list_loading() {
            self.reload_list();
        } else if r.list || (types.contains("UnifiedRefresh") && mail::showing_aggregate_mail()) {
            self.sync_list();
        }
        cx.request_redraw_all();
    }

    // ---------------- layout state ----------------

    fn save_layout(&mut self, cx: &Cx<'_, Msg>) {
        self.saved.sidebar = Some(self.side.to_setting());
        self.saved.list = Some(self.list.to_setting());
        // a test run's (background) size and maximized state are not the user's next start
        if !self.background {
            if let Some(w) = window_state::capture(cx.window()) { self.saved.window = Some(w.to_setting()); }
        }
        layout::save(&self.saved);
    }

    fn restore_window(&self, cx: &mut Cx<'_, Msg>) {
        let Some(state) = self.saved.window.as_deref().and_then(window_state::WindowState::from_setting) else { return };
        let monitors = window_state::monitors(cx.window());
        if let Some(pl) = window_state::restore(&state, &monitors) {
            mdshared_ui::place::set(cx.window(), pl.rect);
            // maximizing shows the window activated (`ShowWindow`): not for a background window
            if pl.maximized && !self.background { cx.window().set_maximized(true); }
        }
    }

    /// The colours Settings > Appearance chooses: the theme, and the accent over it.
    fn colours_for(theme: &str, system_dark: Option<bool>) -> Colours {
        Colours::resolve(theme, system_dark, &settings::str_pref("accent", "theme"), &settings::str_pref("accentCustom", ""))
    }

    /// A menu's look: the shadow Settings > Appearance chose (the defaults are the toolkit's own
    /// rounded look).
    fn menu_look() -> mdshared_ui::menu::Look {
        let mut a = mdshared_ui::appearance::Appearance::DEFAULT;
        a.shadow = Self::shadow_strength(&settings::str_pref("menuShadow", "normal"));
        a.menu_look()
    }

    /// "none", "soft", "normal" or "strong" as the toolkit's shadow strength (1 is its own).
    /// Measured on toolkit 0ac7189 (#195: a strength other than 1 draws the old shadow at it, the
    /// global scale on top): soft and strong are 98% and 92-99% of the box share mdmail drew for
    /// them before v30-pin (`elevation` tests), so the mapping stays.
    fn shadow_strength(name: &str) -> f32 {
        match name { "none" => 0.0, "soft" => 0.5, "strong" => 2.0, _ => 1.0 }
    }

    /// The page colour of the mail body in light mode: the theme's own (Warm, Cool), Light's when
    /// the theme is dark (Always show emails in light mode). True when it changed.
    fn sync_light_page(&self) -> bool {
        crate::mailview::set_light_page(&light_page_hex(&self.col))
    }

    /// The theme's colours (or, while a page holds them, the wait for it); a hold that defers
    /// the colours defers the window's dark/light mode, which `apply_theme_colours` sets with
    /// them. Runs whether or not the colours changed (a change of Windows' app mode alone).
    fn set_theme(&mut self, cx: &mut Cx<'_, Msg>) {
        self.set_theme_colours(cx);
        #[cfg(windows)]
        self.restore_window_mode(cx);
    }

    fn set_theme_colours(&mut self, cx: &mut Cx<'_, Msg>) {
        // a page made in the old colours never shows: the waiting message opens now, made anew
        self.flush_pending_open(cx);
        let dark = dark_from(&self.theme, self.system_dark);
        let colours = Self::colours_for(&self.theme, self.system_dark);
        cx.request_redraw_all();
        // the same colours asked for again while they wait for the page: the hold goes on
        if self.rx.theme_hold.as_ref().is_some_and(|(c, d)| c.pal == colours.pal && *d == dark) { return; }
        // a second switch before the first settled: the newest colours win
        let held = self.rx.theme_hold.take().is_some();
        if colours.pal == self.col.pal && !held { return; }
        let page_changed = crate::mailview::set_light_page(&light_page_hex(&colours));
        let mut hold = false;
        let page_restyled = crate::set_dark(dark) || page_changed;
        // only the window's colours changed (an accent) while a page still restyles: wait for it too
        if held && !page_restyled && colours.pal != self.col.pal { hold = true; }
        if page_restyled {
            // the page carries the theme's colours (main.rs page): the open message is shown
            // again in the new ones where it was scrolled to, an empty view takes the new page colour
            let bg = crate::mailview::reader_bg();
            if let Some(w) = self.web.as_ref() { w.set_background(&bg); }
            // a page on screen in a single message's reader holds the window's colours until it
            // has drawn in the new ones (R3); a conversation's cards take the window's card fill,
            // so they follow the window as before
            let live = self.rx.place == Some(crate::ui::webview::Place::Shown) && !self.rx.covered && self.reader.conv.is_none() && self.reader_shown();
            match crate::current_page(&settings::snapshot(), self.reader.flip_light).filter(|_| self.reader.html && self.rx.msg.is_some()) {
                Some((html, script, page_bg)) => if self.web.is_some() {
                    // the pages kept in the old colours can never show again
                    self.rx.kept.drop_kept();
                    // (the message the page shows stays under it, at its scroll position; not one
                    // the page showed before this message, which is still on its way)
                    self.page_show(&html, script, &page_bg, true);
                    // a still parked under a popup was the old theme: the page shows again
                    if !self.rx.covered { self.reader.show_still = false; }
                    hold = live && colours.pal != self.col.pal;
                },
                None => if let Some(w) = self.web.as_mut() { w.blank(&bg); self.rx.kept.clear(); },
            }
        }
        if hold {
            self.rx.theme_hold = Some((colours, dark));
            cx.timer_at(THEME_HOLD_TIMER, cx.now() + THEME_HOLD);
        } else {
            self.apply_theme_colours(cx, colours, dark);
        }
    }

    /// The window takes the theme's colours (the pages have theirs already: `set_theme`).
    fn apply_theme_colours(&mut self, cx: &mut Cx<'_, Msg>, colours: Colours, dark: bool) {
        cx.cancel_timer(THEME_HOLD_TIMER);
        self.col = colours;
        cx.set_dark(dark);
        #[cfg(windows)]
        self.restore_window_mode(cx);
        cx.request_redraw_all();
    }

    /// Windows: the window's dark flag (the 1px border and the system menus) back at mdmail's own
    /// theme. winit sets it from Windows' app mode on every setting change (unlock, accent,
    /// taskbar) without remembering what the app asked for, and the toolkit writes it only when
    /// the app's mode changes. Runs on a theme change and when the window gets focus; a "system"
    /// theme follows Windows, so nothing is put back.
    #[cfg(windows)]
    fn restore_window_mode(&self, cx: &Cx<'_, Msg>) {
        if self.theme == "system" { return; }
        if let Some(h) = window_hwnd(cx.window()) { mdshared_ui::platform::style_window(h, self.col.pal.dark); }
    }

    /// The page in the new colours was revealed, or it took too long: the window follows.
    pub(super) fn end_theme_hold(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some((colours, dark)) = self.rx.theme_hold.take() { self.apply_theme_colours(cx, colours, dark); }
    }

    fn toggle_fold(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.auto_sidebar() {
            self.compact_side_open = !self.compact_side_open;
        } else {
            self.side.toggle_collapse(Side::A);
            self.timers.arm(Timer::SaveLayout, cx.now());
        }
        if self.folded() { self.reveal_strip_selection(self.frame(cx).side); }
        self.hover = None;
        cx.request_redraw_all();
    }

    // ---------------- hits ----------------

    fn target(&self, cx: &Cx<'_, Msg>, x: f32, y: f32) -> Option<Target> {
        let (w, _) = cx.size();
        let f = self.frame(cx);
        #[cfg(not(target_os = "macos"))]
        for (n, b) in [(0, WinButton::Close), (1, WinButton::Max), (2, WinButton::Min)] {
            if layout::caption(w, n).contains(x, y) { return Some(Target::Caption(b)); }
        }
        // the search field's hit comes before the title row's, which takes the rest of the row
        if f.search.is_some_and(|r| r.contains(x, y)) { return Some(Target::Search); }
        if f.title.contains(x, y) { return Some(Target::Title); }
        if let Some(t) = self.painted_overlay_target(x, y, self.transfer_pointer_rects(cx)) { return Some(t); }
        // the mail view's own buttons: only while that view is what is drawn
        let mail = self.view == RailItem::Mail && !self.signed_out();
        // the error pane: its buttons; the rail, sidebar and the rest stay live, the list and
        // reader under it are not there (their last geometry is stale)
        let pane = mail && self.conn_pane();
        if pane && self.retry_btns.iter().any(|r| r.contains(x, y)) { return Some(Target::RetryNow); }
        if mail && !pane && self.list_shown() && self.empty_btn.is_some_and(|r| r.contains(x, y)) { return Some(Target::EmptyAction); }
        // signed out: the form is all there is under the title row
        if self.signed_out() { return self.signin.part_at(x, y).map(Target::Sign); }
        if f.side.w > 0.0 && !self.auto_sidebar() && self.side.hit(layout::body(w, cx.size().1, &self.m), Axis::Horizontal, x, y) { return Some(Target::SideGrip); }
        if mail && !pane && !self.list_only() && self.list.hit(f.mail_area(), Axis::Horizontal, x, y) { return Some(Target::ListGrip); }
        if let Some(bar) = self.reader_drawer_bar(&f).filter(|bar| !pane && bar.contains(x, y)) {
            if rp::assistant_drawer_rect(bar).contains(x, y) { return Some(Target::AssistantDrawer); }
            return if self.reader_toolbar() == ToolbarAt::Top { self.reader_toolbar_target(x, y) } else { None };
        }
        if !pane && self.reader_shown() && f.reader.contains(x, y) {
            if let Some(t) = self.reader_toolbar_target(x, y) { return Some(t); }
            if let Some(p) = self.reader.part_at(x, y) { return Some(Target::Part(p)); }
        }
        if !pane && self.list_shown() {
            if let Some(p) = self.head_at(x, y) { return Some(Target::ListHead(p)); }
            let body = self.list_body(&f);
            if body.contains(x, y) && x < body.right() - 8.0 {
                if let Some(Hit::Row(i)) = self.mlist.hit(body, x, y) {
                    let keyboard = self.focus.is_focused(Fid::RowActions) || self.focus.is_focused(Fid::List) && self.focus.ring_visible(Fid::List);
                    let hot = matches!(self.hover, Some(Target::ListRow(r) | Target::RowControl(r, _)) if r == i)
                        || keyboard && self.mlist.sel.cursor() == Some(i);
                    if let (Some(rect), Some(row)) = (self.mlist.row_rect(body, i), self.mlist.rows.get(i)) {
                        if let Some(action) = mlist::RowControls::load().hit(rect, &self.m, row, hot, x, y) {
                            return Some(Target::RowControl(i, action));
                        }
                    }
                    return Some(Target::ListRow(i));
                }
            }
        }
        if f.rail.contains(x, y) {
            return self.rail_items(f.rail).into_iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| Target::Rail(i));
        }
        if f.side.contains(x, y) && self.has_folders() {
            if self.folded() {
                let s = layout::strip_parts(f.side, &self.m);
                if s.unfold.contains(x, y) && self.own_side_drawn() { return Some(Target::Fold); }
                // a view that draws its own sidebar shows only the unfold button when folded:
                // Mail's Compose and folder buttons are not there to hit
                if self.own_side_drawn() { return None; }
                if s.compose.contains(x, y) { return Some(Target::Compose); }
                if s.unfold.contains(x, y) { return Some(Target::Fold); }
                return self.strip_at(s.items, x, y).map(Target::Strip);
            }
            let s = self.side_parts(f.side);
            if s.head.contains(x, y) { return Some(Target::Head); }
            if s.compose.contains(x, y) { return Some(Target::Compose); }
            if s.fold.contains(x, y) { return Some(Target::Fold); }
            return self.tree.outline.row_at(s.tree, self.m.row_pitch, self.tree_scroll, x, y).map(Target::TreeRow);
        }
        None
    }

    fn reader_toolbar(&self) -> ToolbarAt {
        if self.reading && self.responsive.single { ToolbarAt::Top } else { self.toolbar }
    }

    fn reader_tool_pane(&self, f: &Frame) -> Rect {
        if self.reader_toolbar() == ToolbarAt::Top {
            self.reader_drawer_bar(f).map_or(f.reader, |bar| {
                Rect::new(bar.x, bar.y, bar.w, f.reader.h)
            })
        } else {
            f.reader
        }
    }

    fn reader_toolbar_target(&self, x: f32, y: f32) -> Option<Target> {
        if self.reader.on_reply_menu(x, y) { return Some(Target::Part(rp::Part::ReplyMenu)); }
        self.reader.tool_at(x, y).map(Target::Tool)
    }

    /// The open sidebar's parts with the head and meter as set now.
    fn side_parts(&self, side: Rect) -> layout::SideParts {
        layout::side_parts(side, &self.m, self.show_head, self.storage.is_some())
    }

    fn has_folders(&self) -> bool { !self.ov.adding && matches!(self.session, Session::Demo { .. } | Session::Live { .. }) }

    /// Where target `t` is drawn, for a redraw of it alone. None: it reaches further (a tip,
    /// a grip's whole line) and the window is drawn again.
    fn target_rect(&self, cx: &Cx<'_, Msg>, t: Target) -> Option<Rect> {
        let (w, _) = cx.size();
        let f = self.frame(cx);
        let side = self.side_parts(f.side);
        let strip = layout::strip_parts(f.side, &self.m);
        Some(match t {
            // nothing on them changes with the pointer
            Target::Title | Target::Search => Rect::default(),
            Target::Caption(b) => layout::caption(w, match b { WinButton::Close => 0, WinButton::Max => 1, _ => 2 }),
            Target::Rail(i) => self.rail_items(f.rail).into_iter().find(|(x, _)| *x == i)?.1,
            Target::Head if !self.folded() => side.head,
            Target::Compose => if self.folded() { strip.compose } else { side.compose },
            Target::Fold => if self.folded() { strip.unfold } else { side.fold },
            Target::TreeRow(i) => self.tree.outline.rect(side.tree, self.m.row_pitch, self.tree_scroll, i)?,
            Target::ListRow(r) | Target::RowControl(r, _) => self.mlist.row_rect(self.list_body(&f), r)?,
            Target::Tool(t) => self.reader.tool_rect(t)?.inset(-2.0),
            Target::AssistantDrawer => rp::assistant_drawer_rect(self.reader_drawer_bar(&f)?).inset(-2.0),
            Target::Part(rp::Part::ReplyMenu) => self.reader.tool_rect(Tool::ReplyAll)?.inset(-2.0),
            Target::Part(p) => self.reader.part_rect(p)?.inset(-2.0),
            Target::Sign(p) => self.signin.rect(p)?.inset(-4.0),
            Target::Comp(p) => self.composer.as_ref()?.rect(p)?.inset(-4.0),
            // the name's tooltip reaches outside the head
            // their tooltips reach outside the head
            Target::ListHead(_) => return None,
            Target::Head | Target::Strip(_) | Target::SideGrip | Target::ListGrip | Target::Undo | Target::RetryUndoSend(_) | Target::UndoMail(_) | Target::StatusAction(_) | Target::ToastClose(_) | Target::ToastBody(_) | Target::OverlayBody | Target::EmptyAction | Target::RetryNow => return None,
        })
    }

    /// The pointer left target `old` for `new`: both are drawn again, and only they.
    fn redraw_targets(&self, cx: &mut Cx<'_, Msg>, old: Option<Target>, new: Option<Target>) {
        let rects: Vec<Option<Rect>> = [old, new].into_iter().flatten().map(|t| self.target_rect(cx, t)).collect();
        if rects.iter().any(|r| r.is_none()) { return cx.request_redraw_all(); }
        let mut all: Option<Rect> = None;
        for r in rects.into_iter().flatten().filter(|r| r.w > 0.0 && r.h > 0.0) {
            all = Some(all.map_or(r, |a| union(a, r)));
        }
        if let Some(r) = all { cx.request_redraw(r); }
    }

    /// Scrolls the tree so the selected row shows.
    fn reveal_selection(&mut self, cx: &Cx<'_, Msg>) {
        let Some(i) = self.tree.outline.selected_index() else { return };
        let area = self.side_parts(self.frame(cx).side).tree;
        let rows = self.tree.outline.rows(self.m.row_pitch, area.h, self.tree_scroll);
        self.tree_scroll = rows.reveal(i);
    }

    /// The tree's scrollbar strip and what it scrolls, for the tree drawn in `area`.
    fn tree_extent(&self, area: Rect) -> kit::scroll::Extent {
        let content = self.tree.outline.visible().len() as f32 * self.m.row_pitch;
        kit::scroll::Extent { area: Rect::new(area.right() + 1.0, area.y, 6.0, area.h), content: f64::from(content), view: f64::from(area.h), offset: f64::from(self.tree_scroll) }
    }

    /// A popup, a modal or the sign-in owns the pointer: the list's and the tree's bars let go of
    /// a held thumb or track (Ctrl+K in the middle of a drag). None when they are free; else
    /// whether one was held.
    fn scrollbars_blocked(&mut self) -> Option<bool> {
        if !(self.signed_out() || self.popups().any() || self.modal_open() || self.cal_modal()) { return None; }
        let held = self.mlist.bar.holding() || self.tree_bar.holding();
        self.mlist.bar.cancel();
        self.tree_bar.cancel();
        Some(held)
    }

    /// [`Self::scrollbars_blocked`], and the track repeat stops (as `page_scroll` blocks its
    /// bars). True when the bars are blocked.
    fn block_scrollbars(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        let Some(held) = self.scrollbars_blocked() else { return false };
        self.mlist.bar.block(cx);
        self.tree_bar.block(cx);
        if held { cx.request_redraw_all(); }
        true
    }

    /// The list's and the tree's scrollbars take the pointer first (V6): a press on a thumb holds
    /// it and a move drags it, a press on a track pages and repeats while held. True when the
    /// event was a bar's.
    fn scrollbars_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.block_scrollbars(cx) { return false; }
        // Escape lets go of a held thumb or track
        if matches!(event, Event::Key(k) if k.name == Some(KeyName::Escape)) && (self.mlist.bar.holding() || self.tree_bar.holding()) {
            self.mlist.bar.cancel();
            self.tree_bar.cancel();
            cx.request_redraw_all();
            return true;
        }
        // a press for the splitters or a toast over a bar is theirs (a held bar keeps the pointer)
        if let Some((x, y)) = popup::event_point(event, self.pointer) {
            let held = self.mlist.bar.holding() || self.tree_bar.holding();
            if !held && matches!(event, Event::Press { .. } | Event::PointerMove { .. }) {
                let under = self.toast_rects().any(|r| r.contains(x, y))
                    || matches!(self.target(cx, x, y), Some(Target::SideGrip | Target::ListGrip));
                if under { return false; }
            }
        }
        if let Some(body) = self.list_bar_at.filter(|_| self.list_shown()) {
            let ext = self.mlist.extent(body);
            let out = self.mlist.bar.event(cx, ext, event, self.list_surface(body));
            if let Some(o) = out.offset { self.clear_reader_engaged(); self.mlist.set_scroll(o); self.more_if_near_end(cx); }
            if out.taken { return true; }
        }
        if let Some(area) = self.tree_bar_at {
            let ext = self.tree_extent(area);
            let out = self.tree_bar.event(cx, ext, event, Rect::new(area.x, area.y, area.w + 8.0, area.h));
            if let Some(o) = out.offset { self.tree_scroll = o as f32; }
            if out.taken { return true; }
        }
        false
    }

    /// What a scroll of the list draws again: the rows' body (the sticky heading and the bar are
    /// drawn inside it).
    fn list_surface(&self, body: Rect) -> Rect {
        Rect::new(body.x, body.y, body.w, body.h)
    }

    /// The scrollbars' track repeat (a press held on a track).
    fn scrollbars_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        // a modal or popup came up while a track was held: the repeat ends
        if (name == mlist::BAR_TIMER || name == TREE_BAR_TIMER) && self.block_scrollbars(cx) { return true; }
        if name == mlist::BAR_TIMER {
            if let Some(body) = self.list_bar_at {
                let out = self.mlist.bar.timer(cx, self.mlist.extent(body), name, self.list_surface(body));
                if let Some(o) = out.offset { self.clear_reader_engaged(); self.mlist.set_scroll(o); self.more_if_near_end(cx); }
            }
            return true;
        }
        if name == TREE_BAR_TIMER {
            if let Some(area) = self.tree_bar_at {
                let out = self.tree_bar.timer(cx, self.tree_extent(area), name, Rect::new(area.x, area.y, area.w + 8.0, area.h));
                if let Some(o) = out.offset { self.tree_scroll = o as f32; }
            }
            return true;
        }
        false
    }

    fn scroll_tree(&mut self, dy: f32, view: f32) {
        let max = (self.tree.outline.visible().len() as f32 * self.m.row_pitch - view).max(0.0);
        self.tree_scroll = (self.tree_scroll - dy).clamp(0.0, max);
    }

    // ---------------- popups ----------------

    /// The popups open now (`popup`): they own the pointer.
    fn popups(&self) -> Popups {
        let field_menu = if self.signed_out() { self.signin.fields.iter().any(|(_, i)| i.menu_open()) } else { self.search_input.menu_open() || self.sx.panel_menu_open() || (self.view == RailItem::Mail && self.composer_in_main() && self.composer.as_ref().is_some_and(|k| k.any_menu_open())) || self.text_menu_open() };
        let main_menu = self.menu_in_main().then(|| self.menu.as_ref()).flatten();
        Popups {
            modal: main_menu.and_then(winmenu::WinMenu::picker_owner).is_some() || self.rx.tag_new.is_some() || self.rx.draft.is_some() || self.rx.risky.is_some() || self.rx.code.is_some() || self.non_reader_modal(),
            field_menu,
            menu: main_menu.map(|m| m.bounds()).or_else(|| self.sx.rect()).or_else(|| self.ov.centre.as_ref().map(|_| self.centre_rect_now())),
        }
    }

    /// The pointer as the content sees it: nowhere while a popup has it.
    fn content_pointer(&self) -> (f32, f32) {
        if self.popups().over(self.pointer.0, self.pointer.1) { popup::AWAY } else { self.pointer }
    }

    /// A popup has the pointer: nothing under it stays hovered, and what that lit (the row, a
    /// button, a widened scrollbar) is drawn again.
    fn drop_hover(&mut self, cx: &mut Cx<'_, Msg>) {
        let old = self.hover.take();
        self.redraw_targets(cx, old, None);
        if self.over_clear { self.over_clear = false; cx.request_redraw_all(); }
        if self.last_move != popup::AWAY {
            self.last_move = popup::AWAY;
            let f = self.frame(cx);
            for r in [f.list, f.reader, f.side] { cx.request_redraw(r); }
        }
        cx.set_cursor(Cursor::Default);
    }

    /// A popup just opened: the hover goes, and a press or drag under it ends.
    fn popup_opened(&mut self, cx: &mut Cx<'_, Msg>) {
        self.tip_hide();
        self.drop_hover(cx);
        self.pressed = None;
        self.ai_cancel_press();
        self.cancel_folder_drag();
        self.reader.release();
        self.mlist.bar.block(cx);
        self.tree_bar.block(cx);
        if self.side.release() | self.list.release() { self.timers.arm(Timer::SaveLayout, cx.now()); }
        cx.request_redraw_all();
    }

    fn folder_picker_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        use mdshared_ui::submenu::Outcome;
        if self.folder_picker_input.take_dismiss_release(event) { return true; }
        match event {
            Event::Key(k) if !k.repeat => self.folder_picker_key = None,
            Event::Key(k) if self.folder_picker_key.is_some() && k.name == self.folder_picker_key => return true,
            Event::Focus(false) => self.folder_picker_key = None,
            _ => {}
        }
        let Some(winmenu::WinMenu::Tree(cascade, state)) = self.menu.as_mut() else { return false };
        if cascade.folder_picker_level().is_none() { return false; }
        let standalone = state.standalone.is_some();
        let out = self.folder_picker_input.on_event(cx, cascade, event);
        let level_closed = cascade.folder_picker_level().is_none();
        let key = match event { Event::Key(k) => k.name.clone(), _ => None };
        match out {
            Outcome::Chosen(pick) => {
                self.folder_picker_key = key;
                if cascade.keeps_open() { self.menu_keep(cx, pick); } else { self.menu_chose(cx, pick); }
            }
            Outcome::Close | Outcome::Outside => {
                self.menu = None;
                if matches!(event, Event::Press { button: Button::Right, .. }) && !standalone {
                    self.mlist.set_ctx(None);
                    return false;
                }
            }
            Outcome::Ignored if key == Some(KeyName::Tab) => {
                self.menu = None;
                self.folder_picker_key = key;
                if let Event::Key(k) = event {
                    self.focus.key_used();
                    self.focus.tab(k.mods.shift);
                }
                cx.request_redraw_all();
            }
            _ if standalone && level_closed => {
                self.folder_picker_key = key;
                self.menu = None;
                cx.request_redraw_all();
            }
            Outcome::Ignored => {
                return matches!(event, Event::Key(_) | Event::Text(_) | Event::Preedit(_) | Event::Press { .. } | Event::Release { .. })
                    || standalone && matches!(event, Event::Wheel { .. });
            }
            _ => {}
        }
        if matches!(event, Event::PointerMove { .. }) { self.drop_hover(cx); }
        !matches!(event, Event::Resize { .. } | Event::Scale(_) | Event::Focus(false))
    }

    fn menu_filter_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false };
        let level = menu.deepest_mut();
        let rect = level.filter_rect();
        let focused = level.filter_focused();
        let Some(field) = level.filter_field_mut() else { return false };
        let route = match event {
            Event::Key(k) => is_shift_f10(k) && !k.repeat,
            Event::Wheel { .. } => false,
            _ => true,
        };
        if !route && !self.menu_filter_input.menu_open() { return false; }
        let out = field.on_event(cx, &mut self.menu_filter_input, rect, focused, event);
        if matches!(out, FieldOutcome::Edited | FieldOutcome::Focus) { level.hover = None; }
        if out.taken() && matches!(event, Event::PointerMove { .. }) {
            cx.set_cursor(if self.menu_filter_input.menu_open() { Cursor::Default } else { Cursor::Text });
        }
        out.taken()
    }

    /// A pointer event while the window's menu is open. True: it was the menu's, and nothing
    /// under it sees it.
    fn menu_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.menu_filter_event(cx, event) { return true; }
        let owned = if self.menu_in_popout() {
            Popups { modal: false, field_menu: false, menu: self.menu.as_ref().map(|m| m.bounds()) }.owns(event)
        } else {
            self.popups().owns(event)
        };
        let Some(m) = self.menu.as_mut() else { return false };
        match *event {
            Event::PointerMove { x, y } => {
                // beside the menu too: the highlight leaves with the pointer (the toolkit's
                // routing; `owned` also holds while the menu is not placed yet); a cascade's
                // submenu opens when the pointer rests (`winmenu::TIMER`)
                let out = m.route_pointer(x, y, std::time::Instant::now());
                if let Some(at) = m.deadline() { cx.timer_at(winmenu::TIMER, at); }
                if out.changed { cx.request_redraw_all(); }
                if owned || out.over { self.drop_hover(cx); }
                return owned || out.over;
            }
            // a press outside only closes the menu
            Event::Press { x, y, button: Button::Left, .. } => {
                self.edit_menu_pressed = m.contains(x, y) && m.root().items.first().is_some_and(|i| matches!(i.id, Pick::Edit(_)));
                if !m.contains(x, y) { self.menu = None; cx.request_redraw_all(); }
            }
            // a right press outside closes it and goes on to what is under it (another row's,
            // folder's or the page's menu opens there at once, as in Bulwark)
            Event::Press { x, y, button: Button::Right, .. } if !m.contains(x, y) => {
                self.menu = None;
                self.mlist.set_ctx(None);
                if let Some(c) = self.contacts.page.as_mut() { c.set_ctx(None); }
                self.tree.set_ctx(None);
                if let Some(p) = self.files.page.as_mut() { p.set_ctx(None); }
                cx.request_redraw_all();
                return false;
            }
            Event::Release { x, y, button: Button::Left } => {
                let editing = m.root().items.first().is_some_and(|i| matches!(i.id, Pick::Edit(_)));
                if !menu_owns_release(editing, &mut self.edit_menu_pressed) {
                    // Shift+F10 may have opened the edit menu during a selection drag.
                    // Let the field finish the gesture, leaving the menu open.
                    self.settings_event(cx, event);
                    return true;
                }
                if m.contains(x, y) {
                    if let Some((a, keep)) = m.release(x, y) {
                        if keep { self.menu_keep(cx, a); } else { self.menu_chose(cx, a); }
                    }
                    cx.request_redraw_all();
                }
            }
            // over the menu only (the host's wheel event carries no point: the last move's)
            Event::Wheel { dy, .. } => {
                if m.route_wheel(self.pointer.0, self.pointer.1, -dy).changed { cx.request_redraw_all(); }
            }
            _ => {}
        }
        owned
    }

    // ---------------- actions ----------------

    fn flush_calendar_task(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.cal_on() { return; }
        if let Some(act) = self.cal.page.as_mut().map(super::calendar_page::Page::leave_task_field) {
            self.cal_act(cx, act);
        }
    }

    fn set_view(&mut self, cx: &mut Cx<'_, Msg>, view: RailItem) {
        if view != RailItem::Calendar { self.flush_calendar_task(cx); }
        if self.switch_view(view) { cx.request_redraw_all(); }
    }

    /// The rail page changes (a rail switch, a closed Settings, a composer opened from
    /// elsewhere): leaving the mail page remembers what its list showed at its top
    /// (`mail_page_left`); coming back to it, mail that arrived while it was hidden brings
    /// the list back to its top (`mail_page_returned`). True when it scrolled.
    fn switch_view(&mut self, view: RailItem) -> bool {
        if self.view == view { return false; }
        // (a message waiting for its page does not open behind another page)
        if view != RailItem::Mail { self.drop_pending_open(); }
        self.mail_page_left();
        self.timers.cancel(Timer::Search);
        self.search_input.cancel();
        self.sx.geo = None;
        self.sx.closed = true;
        self.sx.active = -1;
        let query = match view {
            RailItem::Mail => self.searching.as_ref().map(|search| search.text.as_str()),
            RailItem::Calendar => self.cal.page.as_ref().map(|page| page.query.as_str()),
            RailItem::Contacts => self.contacts.page.as_ref().map(|page| page.search.text()),
            RailItem::Files => self.files.page.as_ref().map(|page| page.query.as_str()),
            _ => None,
        };
        self.search.field_mut().set_text(query.unwrap_or_default());
        self.view = view;
        view == RailItem::Mail && self.mail_page_returned()
    }

    /// Leaving the mail page for another: the ids of the rows its list had loaded, so the
    /// return knows a row arrived above them while the page was hidden
    /// (`mail_page_returned`). Only a leave from the mail page records it: a hop between two
    /// other pages keeps the first page's snapshot.
    fn mail_page_left(&mut self) {
        if self.view != RailItem::Mail { return; }
        let ids: Vec<String> = self.mlist.rows.iter().map(|r| r.id.clone()).collect();
        self.left_rows = (!ids.is_empty()).then_some(ids);
    }

    /// The mail page came back from another page (the rail, a closed Settings): when an
    /// unpinned row the list did not show sits above the first row below the pinned ones it
    /// did show, mail arrived while the page was hidden and the list comes back to the top.
    /// True when it scrolled.
    fn mail_page_returned(&mut self) -> bool {
        let Some(left) = self.left_rows.take() else { return false };
        // the first row the page showed below its pinned ones: a row it showed that moved or
        // went away since is not mail, and the scan falls through to the next one it showed
        let Some(known) = self.mlist.rows.iter().position(|r| !r.pinned && left.contains(&r.id)) else { return false };
        let came = self.mlist.rows[..known].iter().any(|r| !r.pinned);
        if came { self.mlist.set_scroll(0.0); }
        came
    }

    fn activate(&mut self, cx: &mut Cx<'_, Msg>, t: Target) {
        if matches!(self.session, Session::SignIn(_)) && self.view == RailItem::Settings {
            if let Target::Rail(i) = t {
                if i == RailItem::Mail { self.close_offline_accounts(cx); }
                return;
            }
        }
        // leaving Settings (or opening it afresh) with unsaved edits asks first
        if let Target::Rail(i) = t {
            if i.is_view()
                && !self.settings_may_leave(folder_menu::SettingsLeave::Rail(i), false) { return; }
        }
        match t {
            Target::Caption(WinButton::Close) => self.close_window(cx),
            Target::Caption(WinButton::Max) => cx.toggle_maximize(),
            Target::Caption(WinButton::Min) => { self.rx.cards.clear_read_visibility(); cx.minimize(); }
            Target::Rail(RailItem::Account) => {
                let r = self.rail_items(self.frame(cx).rail).into_iter().find(|(i, _)| *i == RailItem::Account).map(|(_, r)| r);
                if let Some(r) = r { self.open_menu(r, cx.size().1, cx.high_contrast()); }
            }
            Target::Rail(RailItem::Mail) if self.compact_composer(self.frame(cx).title.w) => {
                let frame = self.frame(cx);
                if let Some((_, r)) = self.rail_items(frame.rail).into_iter().find(|(item, _)| *item == RailItem::Mail) {
                    self.open_folder_menu(cx, Rect::new(r.right(), r.y, 0.0, 0.0));
                }
            }
            Target::Rail(RailItem::Assistant) if self.assistant_rail_on() => self.ai_toggle_drawer(cx),
            Target::AssistantDrawer if self.reader_drawer_on() => self.ai_toggle_drawer(cx),
            Target::AssistantDrawer => {},
            Target::Rail(RailItem::Notifications) => self.centre_toggle(cx),
            Target::Rail(RailItem::Settings) => self.open_settings(cx),
            Target::Rail(RailItem::Files) => self.open_files(cx),
            Target::Rail(RailItem::Calendar) => self.open_calendar(),
            Target::Rail(RailItem::Contacts) => self.open_contacts(cx),
            Target::Rail(RailItem::Admin) => self.open_admin(cx),
            Target::Rail(i) if i.is_view() => {
                let notice = self.leave_settings_notice();
                self.set_view(cx, i);
                self.status.clear();
                self.compact_side_open = false;
                if i == RailItem::Mail && !self.composer_in_main() { self.selection_changed(cx); }
                if let Some(notice) = notice { self.status = notice; }
            }
            Target::Rail(_) => {}
            Target::Head => { let r = self.side_parts(self.frame(cx).side).head; self.open_menu(r, cx.size().1, cx.high_contrast()); }
            Target::Compose => self.compose_new(cx, "", "", "", "", ""),
            Target::Fold => self.toggle_fold(cx),
            Target::Strip(i) => {
                if let Some(key) = self.tree.strip().get(i).cloned() { self.open_tree_item(cx, key); }
            }
            Target::Tool(t) => self.tool(cx, t),
            Target::Part(p) => self.reader_part(cx, p),
            Target::Sign(p) => self.sign_part(cx, p),
            Target::Undo => { self.undo_send(cx); }
            Target::RetryUndoSend(key) => self.retry_undo_send(cx, key),
            Target::UndoMail(seq) => { self.undo_entry(cx, seq); }
            Target::StatusAction(key) => self.run_toast_action(cx, key),
            Target::ToastClose(k) => self.close_toast(k),
            Target::ToastBody(_) | Target::OverlayBody => {}
            Target::RetryNow => self.retry_now(cx),
            Target::EmptyAction => {
                if self.search_pending() {
                    self.run_search(cx, false);
                    return;
                }
                if let Some(text) = self.search_text() {
                    if mail::showing_unified() { return; }
                    let parsed = crate::gsearch::parse(text);
                    let query = if parsed.include_trash_and_junk || parsed.mailbox_role.is_some() {
                        crate::search_ui::without_all_operators(text)
                    } else {
                        format!("{text} is:anything")
                    };
                    self.search.field_mut().set_text(&query);
                    self.run_search(cx, false);
                } else if let Some(id) = self.tree.archive_id() { self.open_folder(cx, &id); }
            }
            Target::ListHead(p) => self.head_part(cx, p),
            Target::RowControl(i, action) => self.row_action(cx, i, action),
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// A press on tree row `i`: a section or the chevron folds, a folder opens.
    fn press_row(&mut self, cx: &mut Cx<'_, Msg>, i: usize, x: f32, y: f32, clicks: u32) {
        let Some(row) = self.tree.outline.visible().get(i).cloned() else { return };
        let area = self.side_parts(self.frame(cx).side).tree;
        let chev = if top_system(&row) { tail_chevron(area, &self.m) } else { Rect::new(area.x + 6.0 + (row.depth.max(1) - 1) as f32 * self.m.indent, 0.0, 20.0, 1.0) };
        let on_chev = row.has_children && x >= chev.x && x < chev.right();
        if clicks == 1 && !on_chev && self.arm_folder_drag(cx, i, &row.id, x, y) { return; }
        match &row.id {
            Key::Account => {
                if let Some(r) = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i) {
                    self.open_menu(row_box(r, &self.m), cx.size().1, cx.high_contrast());
                }
                return;
            }
            Key::Section(_) | Key::TagGroup(_) => { self.tree.outline.toggle(&row.id); }
            _ if on_chev || (clicks == 2 && row.has_children) => { self.tree.outline.toggle(&row.id); }
            Key::Folder(id) => { let id = id.clone(); self.activate_tree_item(cx, Key::Folder(id)); }
            Key::Favourite(id) => { let id = id.clone(); self.tree.outline.select(&row.id); self.activate_tree_item(cx, Key::Favourite(id)); }
            Key::Tag(id) => { let id = id.clone(); self.activate_tree_item(cx, Key::Tag(id)); }
        }
        self.finish_tree_press(cx);
    }

    fn finish_tree_press(&mut self, cx: &mut Cx<'_, Msg>) {
        self.follow_selection(cx);
        self.focus.focus(Fid::Tree);
        self.focus.pointer_used();
        cx.request_redraw_all();
    }

    fn open_tree_item(&mut self, cx: &mut Cx<'_, Msg>, key: Key) {
        match key {
            Key::Folder(id) | Key::Favourite(id) => self.open_folder(cx, &id),
            Key::Tag(id) => self.open_tag(cx, &id),
            _ => {}
        }
    }

    /// Explicit activation (click or Enter/Space) of a sidebar folder, favourite, or tag:
    /// opens it and folds a temporarily expanded compact sidebar back to its icon strip (SG-2, SG-9).
    pub(super) fn activate_tree_item(&mut self, cx: &mut Cx<'_, Msg>, key: Key) {
        self.open_tree_item(cx, key);
        self.fold_compact_sidebar(cx);
    }

    fn open_menu(&mut self, anchor: Rect, window_h: f32, high_contrast: bool) {
        // the mockup's popup: an "Accounts" heading, then a two-line row per account (a tile with
        // the initials, the name over the address, the unread count at the right)
        let mut items: Vec<MarkedItem<Pick>> = vec![Item::new(Pick::Acct(Acct::Manage), "Accounts").heading()];
        if !settings::bool_pref("hideAccountSwitcher", false) {
            items.extend(self.accounts.iter().enumerate().map(|(i, a)| {
                let hint = if a.unread > 0 { a.unread.to_string() } else { String::new() };
                Item::new(Pick::Acct(Acct::Switch(i)), menu::escape_access(&a.name)).hint(hint).radio(i == self.active)
                    .detail(if a.needs_attention { "Needs attention".into() } else { a.email.clone() })
                    .lead(menu::Lead::Tile { text: initials(&a.name), fill: self.col.tile(&a.name) })
            }));
        }
        items.push(Item::new(Pick::Acct(Acct::Add), "Add account").icon(icons::PLUS).sep().into());
        items.push(Item::new(Pick::Acct(Acct::Manage), "Manage accounts").icon(icons::GEAR).into());
        items.push(Item::new(Pick::Acct(Acct::Unified), "Unified inbox").checked(crate::unified::enabled()).into());
        if let Some(a) = self.accounts.get(self.active) {
            items.push(Item::new(Pick::Acct(Acct::SignOut), menu::escape_access(&format!("Sign out of {}", a.email))).icon(icons::SIGN_OUT).sep().into());
        }
        // from the rail's avatar the popup stands beside the rail, 14 over the window's foot (the
        // mockup's flyout); from the head it opens under it
        let mut m = if anchor.cx() < self.m.rail_w {
            Menu::new_marked(items, anchor.cx() + 26.0 + 8.0, window_h - 14.0, false).above().min_width(330.0)
        } else {
            Menu::new_marked(items, anchor.x, anchor.bottom(), false).around(anchor).min_width(330.0)
        };
        m.set_high_contrast(high_contrast);
        self.menu = Some(m.into());
    }

    fn menu_chose(&mut self, cx: &mut Cx<'_, Msg>, a: Pick) {
        self.menu = None;
        // one of the message's actions from the body's menu: that menu is done (`window/body_ctx.rs`)
        self.body_other_pick(&a);
        self.drop_hover(cx);
        let a = match a {
            Pick::Acct(a) => a,
            Pick::NavFolder(id) => { if !id.is_empty() && self.park_for_compact_navigation(cx) { self.open_folder(cx, &id); } return; }
            Pick::NavTag(id) => { if !id.is_empty() && self.park_for_compact_navigation(cx) { self.open_tag(cx, &id); } return; }
            Pick::OpenAccountMenu(anchor) => { self.open_menu(anchor, cx.size().1, cx.high_contrast()); return; }
            Pick::Do(c) => return self.mail_cmd(cx, c),
            Pick::SearchChip(term) => return self.remove_search_term(cx, term),
            Pick::ClearSearchFilters => return self.chip_removed(cx, list_head::HeadPart::ClearAll),
            Pick::From(i) => return self.compose_from(cx, i),
            Pick::ComposeFormat(command) => return self.composer_act(cx, super::composer::Part::Format(command)),
            Pick::ComposeAction(part) => return self.composer_act(cx, part),
            Pick::ComposePriority(priority) => return self.set_compose_priority(cx, priority),
            Pick::WritingChoice(choice, i) => return self.composer_writing_choice(cx, choice, i),
            Pick::File(t) => return self.files_tool(cx, t),
            Pick::FilePreview(seq, action) => return self.files_preview_menu_chose(cx, seq, action),
            Pick::FileMove { login, keys, to } => return self.files_picker_move(cx, &login, &keys, &to),
            Pick::RuleFolder { key, editor, folder } => {
                if let Some(folder) = folder { self.settings_rule_folder(cx, &key, &editor, &folder); }
                return;
            }
            Pick::FileSelection(t, selection) => return self.files_selection_tool(cx, t, &selection),
            Pick::ComposeOption(dsn) => return self.compose_option(cx, dsn),
            Pick::FileIn(folder) => {
                if let Some(folder) = folder { self.file_in_chosen(cx, &folder); }
                return;
            }
            Pick::Contact(i) => return self.contacts_menu_chose(cx, i),
            Pick::Centre(a) => return self.centre_act(cx, a),
            Pick::Folder(login, c) => return self.folder_cmd(cx, &login, c),
            Pick::Body(c) => return self.body_chose(cx, c),
            Pick::Edit(a) => return self.settings_edit(cx, a),
            Pick::SettingsAccount(login) => {
                let Some(i) = self.accounts.iter().position(|account| account.login.key == login) else { return };
                if i == self.active || self.view != RailItem::Settings { return; }
                if self.accounts[i].needs_attention {
                    self.manage_accounts(cx);
                } else if let Some(tab) = self.settings_page.as_ref().map(|page| page.tab_id().to_owned()) {
                    self.switch_account_to(cx, i, None, Some(tab));
                }
                return;
            }
            Pick::SettingsKey(key) => return self.settings_row_menu_pick(cx, &key),
            Pick::SettingsTag { login, tag, choice } => return self.settings_tag_pick(cx, &login, &tag, choice),
            Pick::SearchDate(date) => return self.pick_search_date(cx, date),
            Pick::Admin(i) => return self.admin_range(cx, i),
        };
        match a {
            Acct::Switch(i) if self.accounts.get(i).is_some_and(|a| a.needs_attention) => self.manage_accounts(cx),
            Acct::Switch(i) if i == self.active => {}
            Acct::Switch(i) => self.switch_account(cx, i, None),
            Acct::Add => self.add_account(cx),
            Acct::Manage => self.manage_accounts(cx),
            Acct::Unified => {
                settings::set_pref("enableUnifiedMailbox", json!(!crate::unified::enabled()));
                self.settings_applied(cx, "enableUnifiedMailbox");
            }
            Acct::SignOut => {
                if let Some(login) = self.accounts.get(self.active).map(|a| a.login.clone()) {
                    self.request_remove_login(cx, &login, true);
                }
            }
        }
        cx.request_redraw_all();
    }

    fn park_for_compact_navigation(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        !self.compact_composer(self.frame(cx).title.w) || self.park(cx)
    }

    /// Keys for the open account menu.
    fn menu_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) {
        let Some(name) = k.name.clone() else { return };
        // a held key chooses nothing twice: Enter, Space (a tick row that keeps the menu open
        // would flip on every repeat) or an access letter
        if held_menu_key(&name, k.repeat) { return; }
        let Some(m) = self.menu.as_mut() else { return };
        // A window menu owns the chord, but only plain letters select by access key.
        if k.mods.ctrl && matches!(name, KeyName::Char(_)) && m.deepest_mut().filter_field_mut().is_none() { return; }
        match m.key_typed(&name, k.mods, k.text.as_deref(), k.repeat) {
            winmenu::KeyOut::Chose(a, true) => self.menu_keep(cx, a),
            winmenu::KeyOut::Chose(a, false) => self.menu_chose(cx, a),
            winmenu::KeyOut::Close => self.menu = None,
            winmenu::KeyOut::Taken => {}
        }
        if let Some(at) = self.menu.as_ref().and_then(|m| m.deadline()) { cx.timer_at(winmenu::TIMER, at); }
        cx.request_redraw_all();
    }

    /// Shift+F10 or the Menu key with the keyboard on the message list: the menu of the cursor's
    /// row, beside it, targeted exactly as a right press on that row (`MessageList::context_key`:
    /// the selection when the row is in it, else that row alone). A held key opens it once. True:
    /// taken.
    fn list_menu_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        if !is_shift_f10(k) || k.repeat || self.modal_open() { return false; }
        match list_menu_key_target(self.focus.focused(), self.mlist.sel.cursor()) {
            ListMenuKey::Nothing => return false,
            // the keyboard on a row's Actions button: that row's own menu, as Enter there (the
            // button is that row's even when the row is part of a checked selection)
            ListMenuKey::RowActions(i) => {
                self.row_action(cx, i, mlist::RowAction::More);
                cx.request_redraw_all();
                return true;
            }
            ListMenuKey::Context => {}
        }
        let f = self.frame(cx);
        let Some(row) = self.mlist.sel.cursor().and_then(|r| self.mlist.row_rect(self.list_body(&f), r)) else { return false };
        if self.mlist.context_key().is_none() { return false; }
        self.context_menu(cx, (row.x + 80.0, row.cy()), true);
        if self.menu.is_none() { self.mlist.set_ctx(None); }
        cx.request_redraw_all();
        true
    }

    /// Keys that no field took.
    fn key(&mut self, cx: &mut Cx<'_, Msg>, k: KeyPress) {
        // a pending `g` lasts one key: the very next one (in the list or the reader) or nothing
        // (any other key, a menu, a press, the focus moving all drop it)
        self.go_live = self.go_armed.take();
        if self.menu.is_some() { return self.menu_key(cx, &k); }
        // A resize can defer the assistant's hit-testing while it still has keyboard focus.
        // Only the window's focus navigation may fall through from the assistant.
        if self.focus.is_focused(Fid::Assistant) && !matches!(k.name, Some(KeyName::Tab | KeyName::F(6))) { return; }
        // Shift+F10 on the message body: its own menu (`window/body_ctx.rs`)
        if self.body_menu_key(cx, &k) { return; }
        // Shift+F10 (or the Menu key) on the list: the cursor row's menu, as a right click there
        if self.list_menu_key(cx, &k) { return; }
        let Some(name) = k.name.clone() else { return };
        if name == KeyName::Escape && matches!(self.session, Session::SignIn(_)) && self.view == RailItem::Settings {
            return self.close_offline_accounts(cx);
        }
        if self.view == RailItem::Mail {
            match name {
                KeyName::Delete | KeyName::Char('#') if k.repeat => return,
                KeyName::Escape => mail::cancel_permanent_delete(),
                _ => {}
            }
        }
        if self.late_key(cx, &k) { return; }
        let focused = self.focus.focused();
        if name == KeyName::Escape && focused != Some(Fid::Search) && self.reader_shown()
            && self.close_reader_source(cx) { return; }
        if matches!(focused, Some(Fid::Reader | Fid::ReaderDetails)) && self.reader_shown()
            && matches!(name, KeyName::Char('r' | 'R')) && k.mods.alt && !k.mods.ctrl && !k.mods.shift {
            if let Some(i) = self.reader.banners.iter().position(|b| b.key == "replied") {
                if !k.repeat { self.banner_action(cx, i, 0); }
                return;
            }
        }
        if matches!(focused, Some(Fid::Reader | Fid::ReaderDetails)) && self.reader_shown()
            && matches!(name, KeyName::Char('l' | 'L')) && k.mods.alt && !k.mods.ctrl && !k.mods.shift {
            let card = match &self.reader.conv {
                Some(c) => match c.focus_entry() {
                    crate::ui::thread_view::Entry::Card(i) => (i != c.main).then_some(i as u16),
                    _ => return,
                },
                None => None,
            };
            let part = rp::Part::Lighting(card);
            if !k.repeat && self.reader.part_rect(part).is_some() { self.reader_part(cx, part); }
            return;
        }
        // Enter or Space on the keyboard's Actions button: that row's own menu
        if focused == Some(Fid::RowActions) && !k.repeat && matches!(name, KeyName::Enter | KeyName::Space) {
            if let Some(i) = self.mlist.sel.cursor() { self.row_action(cx, i, mlist::RowAction::More); }
            return;
        }
        let plain = k.mods == Mods::default();
        match name {
            KeyName::F(6) => self.focus_next_pane(cx, k.mods.shift),
            KeyName::Tab if !k.mods.ctrl => { self.focus.key_used(); self.focus.tab(k.mods.shift); self.sync_reader_engagement_for_focus(); }
            // Bulwark's "/" puts the keyboard in the search field
            // undo send while the status offers it (not in a text field: there it is the text's)
            // and the last mail actions (one stack, newest first)
            // (`ctrl_z`: the mail stack only where mail has the keyboard, else a held send)
            KeyName::Char('z') if k.mods.ctrl && !k.mods.shift && !k.repeat => { self.ctrl_z(cx, focused); }
            // Escape on the form that "Add account" opened: back to the account that was shown
            KeyName::Escape if self.signed_out() && self.ov.adding && !self.signin.busy => self.add_account_back(cx),
            // (single keys, as the table resolves them: nothing while single-key shortcuts are off)
            KeyName::Char('/') if plain && focused != Some(Fid::Search) && self.frame(cx).search.is_some()
                && crate::shortcuts::resolve_key(crate::shortcuts::Place::Mail, self.key_ctx(), &name, k.mods) == crate::shortcuts::Action::FocusSearch => { self.focus.focus(Fid::Search); self.focus.key_used(); }
            // Bulwark's "c": a new message
            KeyName::Char('c') if plain && !k.repeat && focused != Some(Fid::Search) && self.has_folders() && !self.composer_in_main() && self.view == RailItem::Mail
                && crate::shortcuts::resolve_key(crate::shortcuts::Place::Mail, self.key_ctx(), &name, k.mods) == crate::shortcuts::Action::Compose => {
                self.compose_new(cx, "", "", "", "", "");
            }
            KeyName::Enter if focused == Some(Fid::Search) => {
                if self.cal_on() && !self.cal_modal() && !k.repeat { self.cal_submit_search(cx); }
                else if self.view == RailItem::Mail { self.run_search(cx, true); }
            }
            KeyName::Escape if focused == Some(Fid::Search) && self.view != RailItem::Mail => {
                if (!self.cal_on() || !k.repeat) && self.escape_page_search() { self.title_search_edited(cx); }
            }
            // Escape in the search field clears it (the folder's list comes back), then leaves it
            KeyName::Escape if focused == Some(Fid::Search) => {
                if self.search.text().is_empty() && self.searching.is_none() {
                    self.move_layout_focus(if self.reader_can_go_back() { Fid::Reader } else { Fid::List });
                } else { self.clear_search(cx); }
            }
            KeyName::Escape if self.reader_can_go_back() => {
                if !k.repeat { self.back_to_list(cx); }
            }
            // in a similar-emails group's cards (Enter took the keyboard there), Escape goes back to
            // its row, the group still open: the toolbar and keys act on all of it again
            KeyName::Escape if focused == Some(Fid::Reader) && self.reader.similar && self.reader.kb_focus => {
                self.reader.kb_focus = false;
                self.focus.focus(Fid::List);
                cx.request_redraw_all();
            }
            // Escape leaves check mode / a selection of several (the selection bar's Clear)
            KeyName::Escape if matches!(focused, Some(Fid::List | Fid::ListHead(_))) && self.mlist.checks() => self.leave_checks(cx),
            KeyName::Escape if !self.status.is_empty() => self.status.clear(),
            KeyName::Escape if focused == Some(Fid::List) && self.searching.is_some() => self.clear_search(cx),
            // the help's "Close / Deselect": in the split layout the open message closes and the
            // list's selection goes (the full reader's Escape is Back, above)
            KeyName::Escape if split_escape_deselects(focused, !self.list_only() && !self.reading,
                self.reader_shown() && (self.reader.guard.current().is_some() || !self.mlist.sel.is_empty()), k.repeat) => self.deselect_split(cx, focused),
            KeyName::Escape => {}
            _ => match focused {
                Some(Fid::List) => self.list_key(cx, &name, k.mods),
                Some(Fid::AssistantDrawer) if plain && !k.repeat && matches!(name, KeyName::Enter | KeyName::Space) => {
                    self.activate(cx, Target::AssistantDrawer);
                }
                Some(Fid::ReaderTool(t)) if matches!(name, KeyName::Enter | KeyName::Space) => {
                    if !k.repeat { self.tool(cx, t); }
                }
                Some(Fid::ReaderDetails) if plain && matches!(name, KeyName::Enter | KeyName::Space) => {
                    if !k.repeat && self.reader.part_rect(rp::Part::Details).is_some() { self.reader_part(cx, rp::Part::Details); }
                }
                Some(Fid::Reader | Fid::ReaderTool(_) | Fid::ReaderDetails | Fid::AssistantDrawer) => self.reader_key(cx, &name, k.mods),
                Some(Fid::Sign(p)) => self.sign_key(cx, p, &name),
                Some(Fid::Tree) if !self.folded() => self.tree_key(cx, &name, k.mods),
                Some(Fid::Tree) => self.strip_key(cx, &name),
                Some(Fid::Rail(it)) => match name {
                    KeyName::Enter | KeyName::Space if it != RailItem::Assistant || !k.repeat => {
                        self.activate(cx, Target::Rail(it));
                    }
                    KeyName::Down | KeyName::Up => {
                        let all = RailItem::all(self.admin_on(), self.assistant_rail_on());
                        let i = all.iter().position(|x| *x == it).unwrap_or(0);
                        let j = if name == KeyName::Down { (i + 1) % all.len() } else { (i + all.len() - 1) % all.len() };
                        self.focus.focus(Fid::Rail(all[j]));
                    }
                    _ => {}
                },
                Some(Fid::Head) if matches!(name, KeyName::Enter | KeyName::Space | KeyName::Down) => self.activate(cx, Target::Head),
                Some(Fid::Compose) if matches!(name, KeyName::Enter | KeyName::Space) => self.activate(cx, Target::Compose),
                Some(Fid::Fold) if matches!(name, KeyName::Enter | KeyName::Space) => self.toggle_fold(cx),
                Some(Fid::ListHead(p)) if matches!(name, KeyName::Enter | KeyName::Space) => self.activate(cx, Target::ListHead(p)),
                Some(Fid::EmptyAction) if matches!(name, KeyName::Enter | KeyName::Space) && self.empty_btn.is_some() => self.activate(cx, Target::EmptyAction),
                _ => {}
            },
        }
        if self.cal_on() && focused != Some(Fid::Search) && self.focus.is_focused(Fid::Search) {
            self.focus_title_search();
        }
        cx.request_redraw_all();
    }

    fn tree_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName, mods: Mods) {
        let area = self.side_parts(self.frame(cx).side).tree;
        let page = self.tree.outline.rows(self.m.row_pitch, area.h, self.tree_scroll).page();
        let key = match name {
            KeyName::Up => outline::Key::Up,
            KeyName::Down => outline::Key::Down,
            KeyName::Home => outline::Key::Home,
            KeyName::End => outline::Key::End,
            KeyName::PageUp => outline::Key::PageUp,
            KeyName::PageDown => outline::Key::PageDown,
            KeyName::Left => outline::Key::Left,
            KeyName::Right => outline::Key::Right,
            KeyName::Char('*') if crate::shortcuts::resolve_key(crate::shortcuts::Place::Folders, self.key_ctx(), name, mods) == crate::shortcuts::Action::ExpandAll => outline::Key::ExpandAll,
            KeyName::F(10) if crate::shortcuts::resolve_key(crate::shortcuts::Place::Folders, self.key_ctx(), name, mods) == crate::shortcuts::Action::ContextMenu => { self.tree_context_key(cx); return; }
            KeyName::F(2) => { self.tree_f2(cx); return; }
            KeyName::Enter | KeyName::Space => {
                match self.tree.outline.selected().cloned() {
                    Some(Key::Account) => {
                        if let Some(i) = self.tree.outline.selected_index() {
                            if let Some(r) = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i) {
                                self.open_menu(row_box(r, &self.m), cx.size().1, cx.high_contrast());
                            }
                        }
                    }
                    Some(k @ (Key::Section(_) | Key::TagGroup(_))) => { self.tree.outline.toggle(&k); }
                    Some(key) => self.activate_tree_item(cx, key),
                    None => {}
                }
                return;
            }
            _ => return,
        };
        let before = self.tree.outline.selected().cloned();
        if self.tree.outline.key(key, page) {
            self.reveal_selection(cx);
            // moving the selection opens the folder, as Bulwark's sidebar does on a click
            if self.tree.outline.selected() != before.as_ref() {
                if let Some(key) = self.tree.outline.selected().cloned() { self.open_tree_item(cx, key); }
            }
        }
    }

    fn strip_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName) {
        let strip = self.tree.strip();
        let at = strip.iter().position(|key| self.tree.strip_selected(key));
        let to = match (name, at) {
            (KeyName::Down, Some(i)) => (i + 1).min(strip.len().saturating_sub(1)),
            (KeyName::Up, Some(i)) => i.saturating_sub(1),
            (KeyName::Down | KeyName::Home, None) | (KeyName::Home, _) => 0,
            (KeyName::End, _) => strip.len().saturating_sub(1),
            _ => return,
        };
        if let Some(key) = strip.get(to).cloned() { self.open_tree_item(cx, key); }
    }

    /// Keys in the message list: the cursor moves (with Shift the selection runs), Ctrl+A
    /// selects all, Enter opens (full width with the pane off).
    fn list_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName, mods: Mods) {
        if self.mail_key(cx, name, mods, true) { return; }
        let nav = match name {
            KeyName::Up => Nav::Up,
            KeyName::Down => Nav::Down,
            KeyName::Home => Nav::Home,
            KeyName::End => Nav::End,
            KeyName::PageUp => Nav::PageUp,
            KeyName::PageDown => Nav::PageDown,
            KeyName::Char('a') | KeyName::Char('A') if mods.ctrl => {
                self.clear_reader_engaged();
                self.mlist.select_all();
                return self.selection_changed(cx);
            }
            // Bulwark's x (and Space in the list): the cursor's row checked, in check mode
            KeyName::Char('x') if mods == Mods::default() && settings::bool_pref("singleKeyShortcuts", true) && !self.pane_off => return self.toggle_check(cx),
            KeyName::Space if mods == Mods::default() && !self.pane_off => return self.toggle_check(cx),
            // Bulwark's j and k move the cursor, o opens (single keys: off with singleKeyShortcuts)
            KeyName::Char('j') if mods == Mods::default() && settings::bool_pref("singleKeyShortcuts", true) => Nav::Down,
            KeyName::Char('k') if mods == Mods::default() && settings::bool_pref("singleKeyShortcuts", true) => Nav::Up,
            // Bulwark's n: the next unread message below the current one opens
            KeyName::Char('n') if mods == Mods::default() && settings::bool_pref("singleKeyShortcuts", true) => return self.next_unread(cx),
            KeyName::Char('o') if mods == Mods::default() && settings::bool_pref("singleKeyShortcuts", true) && self.list_only() => return self.open_full(cx),
            KeyName::Enter | KeyName::Space if self.list_only() => {
                // a similar-emails group's row: full width, the keyboard in its cards, as in split
                let group = self.mlist.single().map(|m| m.id.clone()).filter(|id| mail::similar_row_size(id).is_some());
                if let Some(id) = &group { self.rx.ring_on_open = Some(id.clone()); }
                self.open_full(cx);
                if let Some(id) = group { self.ring_into_cards(cx, &id); }
                return;
            }
            KeyName::Char('o') if mods == Mods::default() && settings::bool_pref("singleKeyShortcuts", true) => {
                if let Some(id) = self.mlist.single().map(|m| m.id.clone()) { self.open_message(cx, &id); }
                return;
            }
            KeyName::Enter => {
                let Some(id) = self.mlist.single().map(|m| m.id.clone()) else { return };
                // a similar-emails group's row: Enter goes into its cards (the mockup's option A),
                // where the toolbar and keys act on the card the keyboard is on ("This message")
                if mail::similar_row_size(&id).is_some() {
                    if self.ring_into_cards(cx, &id) { return; }
                    self.rx.ring_on_open = Some(id.clone());
                }
                self.open_message(cx, &id);
                return;
            }
            _ => return,
        };
        // in check mode the arrows move the cursor and leave the checks (x / Space check its row)
        self.clear_reader_engaged();
        if self.mlist.checks() && !mods.shift {
            if self.mlist.key_cursor(nav).is_some() { self.more_if_near_end(cx); }
            return;
        }
        if self.mlist.key(nav, mods.shift).is_some() {
            // The user owns navigation as soon as the cursor moves, even during the open delay.
            self.ai_context_changed(cx);
            self.timers.arm(Timer::Open, cx.now());
            self.more_if_near_end(cx);
        }
    }

    /// `n`: the next unread message below the current one is selected and opened (Bulwark
    /// onNextUnread); nothing happens when there is none.
    fn next_unread(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(r) = self.mlist.next_unread() else {
            self.status = "No more unread messages".as_info();
            return cx.request_redraw_all();
        };
        let Some(id) = self.mlist.rows.get(r).map(|m| m.id.clone()) else { return };
        // in check mode the ticks stay: only the cursor moves (as the arrows there)
        if self.mlist.checks() {
            self.mlist.sel.set_cursor(r);
            self.mlist.reveal(r);
            return cx.request_redraw_all();
        }
        self.mlist.select_id(&id);
        self.open_message(cx, &id);
        self.more_if_near_end(cx);
    }

    /// `x` / Space in the list: the cursor's row checked or unchecked (check mode).
    fn toggle_check(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.mlist.toggle_check() {
            self.clear_reader_engaged();
            self.check_selection_changed(cx);
        }
    }

    /// Check mode ends (Clear, Escape): the checks go and the list's selection is the message the
    /// reader shows again, if it shows one.
    /// Escape in the split layout (`split_escape_deselects`): nothing selected and the reader
    /// closed; the list's cursor stays where it was, and the keyboard goes to the list.
    fn deselect_split(&mut self, cx: &mut Cx<'_, Msg>, focused: Option<Fid>) {
        self.mlist.sel.clear();
        self.mlist.end_checks();
        self.checks_return = None;
        self.selection_changed(cx);
        if focused != Some(Fid::List) { self.move_layout_focus(Fid::List); }
        cx.request_redraw_all();
    }

    pub(super) fn leave_checks(&mut self, cx: &mut Cx<'_, Msg>) {
        self.mlist.sel.clear();
        self.mlist.end_checks();
        self.check_selection_changed(cx);
    }

    fn retained_check_reader(&self) -> Option<&str> {
        let saved = self.checks_return.as_ref()?;
        (saved.generation == mail::list_generation() && self.mlist.index_of(&saved.id).is_some()).then_some(&saved.id)
    }

    /// When the last check goes away, return selection to the reader's row without scrolling it.
    fn check_selection_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.mlist.sel.is_empty() && self.reader_shown() {
            let index = self.command_reader_id().or_else(|| self.retained_check_reader())
                .and_then(|id| self.mlist.index_of(id));
            if let Some(r) = index { self.mlist.sel.select_only(r); }
        }
        self.selection_changed_for(cx, OpenMode::RestoreChecks);
    }

    /// A checked avatar released on its tick removes the check and leaves the reader in sync.
    fn finish_list_tick(&mut self, cx: &mut Cx<'_, Msg>, x: f32, y: f32) -> bool {
        if !self.mlist.release_tick(self.list_body(&self.frame(cx)), x, y) { return false; }
        self.clear_reader_engaged();
        self.check_selection_changed(cx);
        cx.request_redraw_all();
        true
    }

    /// A page (a native child) took the keyboard (`into`), or gave it back: a click into a page
    /// makes the reader the focused part and takes the conversation's ring away.
    pub(super) fn child_focus(&mut self, cx: &mut Cx<'_, Msg>, into: bool) {
        let into = into && self.reader_shown();
        self.rx.web_focus = into;
        if into { self.focus.focus(Fid::Reader); self.reader.kb_focus = false; self.engage_reader(); }
        cx.request_redraw_all();
    }

    /// Keys in the reader: Ctrl+C copies the selected text, Ctrl+A selects it all, the
    /// arrows and pages scroll, Backspace goes back when the message took the list's place.
    fn reader_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName, mods: Mods) {
        if !self.reader_shown() { return; }
        // Enter and Space activate the details link in `key`. Reader shortcuts move off the
        // link so a conversation's keyboard target survives the next draw.
        if self.focus.is_focused(Fid::ReaderDetails) { self.move_layout_focus(Fid::Reader); }
        if mods.ctrl && matches!(name, KeyName::Char('c' | 'C' | 'a' | 'A')) {
            if let Some(mdshared_ui::seltext::Action::Copy(t)) = self.reader.selection_text().key(name, mods) { mail::copy_to_clipboard(&t); }
            // Ctrl+A in a card's text: that text is the latest gesture again
            if matches!(name, KeyName::Char('a' | 'A')) { self.reader.restamp_selection(); cx.request_redraw_all(); }
            return;
        }
        if self.focus.focused() == Some(Fid::Reader) && self.reader.refine_selection(name, mods) {
            // Shift+arrows in a card's text: that text is the latest gesture again
            self.reader.restamp_selection();
            return cx.request_redraw_all();
        }
        // a conversation's keys: the next / previous card, expand or collapse, all (`window/thread_web.rs`)
        if self.conv_key(cx, name, mods) { return; }
        // the action keys answer or act on the card the ring is on
        if self.ring_key(cx, name, mods) { return; }
        if self.mail_key(cx, name, mods, false) { return; }
        // j / k: the next / previous email (as the toolbar's Older / Newer), in a conversation too
        if mods == Mods::default() && settings::bool_pref("singleKeyShortcuts", true) {
            match name {
                KeyName::Char('j') => return self.step_message(cx, true),
                KeyName::Char('k') => return self.step_message(cx, false),
                // a conversation's own n (the next message) came first, in `conv_key`
                KeyName::Char('n') => return self.next_unread(cx),
                _ => {}
            }
        }
        match name {
            KeyName::Backspace if self.reading => self.back_to_list(cx),
            // the page scrolls itself (in a conversation the pane scrolls it)
            KeyName::Up | KeyName::Down | KeyName::PageUp | KeyName::PageDown | KeyName::Home | KeyName::End if self.reader.html && self.reader.conv.is_none() => {
                self.engage_reader();
                if let Some(w) = &self.web { w.scroll(&format!("{name:?}")); }
            }
            _ => {
                if self.reader.scroll_key(name.clone(), mods) { self.engage_reader(); }
            }
        }
    }

    /// The keyboard is somewhere in the reader: its body, its toolbar (More too) or its details.
    fn focus_in_reader(&self) -> bool {
        matches!(self.focus.focused(), Some(Fid::Reader | Fid::ReaderTool(_) | Fid::ReaderDetails))
    }

    /// A pointer press on `t` began: a toolbar button keeps the reader scope shown at that moment
    /// (its label: "This message" with the ring on a card) for its click, then the press takes
    /// the keyboard's ring away from the conversation's cards.
    fn press_began(&mut self, t: Target) {
        self.rx.press_scope = match t { Target::Tool(tool) => self.reader_scope().map(|s| (tool, s)), _ => None };
        // a toolbar button keeps the ring: its scope, its label and the toolbar's buttons stay as
        // they were through the release (the press must land where it began)
        if !matches!(t, Target::Tool(_)) { self.reader.kb_focus = false; }
    }

    /// A part of the sign-in form was pressed (or Enter / Space on it).
    fn sign_part(&mut self, cx: &mut Cx<'_, Msg>, p: signin::Part) {
        use signin::Part;
        if self.signing_out && !matches!(p, Part::Field(_)) { return; }
        if self.signin.busy && !matches!(p, Part::Field(_) | Part::Cancel | Part::ReopenBrowser) { return; }
        match p {
            Part::Cancel => {
                // lets the browser wait go: its answer is dropped
                if self.signin.can_cancel() { self.cancel_account_transition(cx); }
            }
            Part::Retry => self.retry_restore(cx),
            Part::Manage => self.manage_accounts(cx),
            Part::Field(f) => { self.focus.focus(Fid::Sign(Part::Field(f))); }
            Part::ShowPassword => self.signin.toggle_password(),
            Part::Remember => self.signin.remember = !self.signin.remember,
            Part::SignIn => self.submit_signin(cx, self.signin.primary_method()),
            Part::Sso => self.submit_signin(cx, signin::Method::Sso),
            Part::UseCode => { let part = self.signin.start_code(); self.focus.focus(Fid::Sign(part)); }
            Part::UseAppPassword => {
                let part = self.signin.start_app_password();
                self.focus.focus(Fid::Sign(part));
            }
            Part::Code => { self.focus.focus(Fid::Sign(Part::Code)); }
            Part::ReopenBrowser => {
                if let Some(url) = &self.signin.browser_url { crate::oauth::open_browser(url); }
            }
            Part::Change | Part::OtherWays => {
                let part = self.signin.change_method(p == Part::Change);
                self.focus.focus(Fid::Sign(part));
            }
        }
        cx.request_redraw_all();
    }

    /// Keys on the sign-in form that its fields did not take: Enter signs in (from a field or
    /// the button), Space or Enter presses the part with the keyboard.
    fn sign_key(&mut self, cx: &mut Cx<'_, Msg>, p: signin::Part, name: &KeyName) {
        use signin::Part;
        match (p, name) {
            (Part::Field(_) | Part::Code, KeyName::Enter) => self.sign_part(cx, Part::SignIn),
            (Part::Field(_) | Part::Code, _) => {}
            (p, KeyName::Enter | KeyName::Space) => self.sign_part(cx, p),
            _ => {}
        }
    }

    /// The sign-in form's fields get the first refusal of an event while signed out; true
    /// when one took it.
    fn signin_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        use signin::Part;
        if self.signin.busy { return false; }
        if let Event::Press { x, y, button: Button::Left, .. } = event {
            if self.signin.part_at(*x, *y) == Some(Part::Code) {
                self.signin.code_click(*x, *y);
                self.focus.focus(Fid::Sign(Part::Code));
                self.focus.pointer_used();
                cx.request_redraw_all();
                return true;
            }
        }
        if self.focus.is_focused(Fid::Sign(Part::Code)) {
            let edited = match event {
                Event::Key(key) if key.mods.ctrl && key.name == Some(KeyName::Char('v')) => {
                    if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                        let text = zeroize::Zeroizing::new(text);
                        self.signin.code_input(&text);
                    }
                    true
                }
                Event::Key(key) if !key.mods.ctrl && !key.mods.alt => {
                    if key.name.as_ref().is_some_and(|k| self.signin.code_key(k)) { true }
                    else if let Some(text) = key.text.as_deref().filter(|s| s.bytes().any(|b| b.is_ascii_digit())) { self.signin.code_input(text); true }
                    else { false }
                }
                Event::Text(text) => { self.signin.code_input(text); true }
                _ => false,
            };
            if edited { cx.request_redraw_all(); return true; }
        }
        // a field's open edit menu has the pointer, over whatever it covers
        let menu = self.signin.shown().into_iter().find(|f| self.signin.fields[*f as usize].1.menu_open())
            .filter(|_| matches!(event, Event::PointerMove { .. } | Event::Press { .. } | Event::Release { .. } | Event::Wheel { .. }));
        // the show-password button lies over the password field: its press is not the field's
        if let (Event::Press { x, y, .. }, None) = (event, menu) {
            if self.signin.part_at(*x, *y) == Some(Part::ShowPassword) { return false; }
        }
        for f in self.signin.shown().into_iter().filter(|f| menu.is_none_or(|m| m == *f)) {
            let focused = self.focus.is_focused(Fid::Sign(Part::Field(f)));
            // not drawn yet (the form just came up): the focused field still takes the keys
            let Some(r) = self.signin.rect(Part::Field(f)).or(focused.then(Rect::default)) else { continue };
            let (field, input) = &mut self.signin.fields[f as usize];
            let outcome = field.on_event_pass(cx, input, r, focused, event);
            match outcome {
                FieldOutcome::Focus => {
                    self.focus.focus(Fid::Sign(Part::Field(f)));
                    self.focus.pointer_used();
                    cx.request_redraw_all();
                }
                FieldOutcome::Edited => {
                    if matches!(f, signin::Field::Email | signin::Field::Server) {
                        self.signin.address_edited(f);
                        self.timers.arm(Timer::SigninDiscovery, cx.now());
                    }
                    if self.signin.error { self.signin.error = false; self.signin.status.clear(); }
                    self.signin.keep_in_view();
                    cx.request_redraw_all();
                }
                _ => {}
            }
            if outcome.taken() { return true; }
        }
        false
    }

    /// The search field's first refusal of an event; true when it took it.
    /// A dialog is up: the window's own (Move picker, draft, risky attachment) or the composer's.
    fn non_reader_modal(&self) -> bool { (self.fm.ask.is_some() && !self.ask_in_popout()) || self.modal_beside_ask() }

    /// The dialogs whose coming and going the window's popup fade plays: all but the sidebar's
    /// question, which comes and goes with its own presence (`ui::dialog`).
    pub(super) fn slot_modal(&self) -> bool {
        (self.menu_in_main() && self.menu.as_ref().and_then(winmenu::WinMenu::picker_owner).is_some()) || self.rx.tag_new.is_some() || self.rx.draft.is_some() || self.rx.risky.is_some() || self.rx.code.is_some() || self.modal_beside_ask()
    }

    fn modal_beside_ask(&self) -> bool {
        self.ov.modal() || self.admin_modal() || self.sched_modal() || self.tpl_modal()
            || (self.menu_in_main() && self.menu.as_ref().and_then(winmenu::WinMenu::picker_owner) == Some(winmenu::PickerOwner::Other))
    }

    fn modal_open(&self) -> bool { self.popups().modal || (self.composer_in_main() && self.composer_modal()) || self.sched_modal() || self.tpl_modal() }

    /// The composer's send warnings dialog is up: it takes every key and press first
    /// (`warn_event`), and the title row's search, the menus, the list, the reader, the sidebar
    /// and the rail get none.
    fn composer_modal(&self) -> bool { self.composer.as_ref().is_some_and(super::composer::modal_open) }

    fn focus_title_search(&mut self) {
        if self.cal_modal() {
            self.focus.focus(Fid::Calendar);
            return;
        }
        self.dismiss_calendar_search_popups();
        self.focus.focus(Fid::Search);
    }

    fn dismiss_calendar_search_popup(&mut self) -> bool {
        self.cal_on() && self.cal.page.as_mut().is_some_and(|page| page.dismiss_search_popup())
    }

    fn dismiss_calendar_search_popups(&mut self) -> bool {
        let mut dismissed = false;
        while self.dismiss_calendar_search_popup() { dismissed = true; }
        dismissed
    }

    fn escape_page_search(&mut self) -> bool {
        if self.cal_modal() || self.dismiss_calendar_search_popup() || self.search.text().is_empty() { return false; }
        self.search.clear();
        true
    }

    fn search_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let search_rect = self.frame(cx).search;
        let focused = self.focus.is_focused(Fid::Search);
        if self.cal_on() {
            let pressing_search = matches!(event, Event::Press { x, y, .. } if search_rect.is_some_and(|r| r.contains(*x, *y)));
            if self.cal_modal() {
                if focused {
                    self.search_input.cancel();
                    self.focus.focus(Fid::Calendar);
                    cx.request_redraw_all();
                }
                return pressing_search;
            }
            let Some(_) = search_rect else { return false };
            // Own edit menu first. Escape dismisses only the topmost Calendar surface.
            if let Event::Key(k) = event {
                if focused && !self.search_input.menu_open() && k.name == Some(KeyName::Escape) {
                    if k.repeat { return true; }
                    if self.dismiss_calendar_search_popup() { cx.request_redraw_all(); return true; }
                }
            }
            // When a page popup would consume '/', resolve it before transferring focus.
            if !focused && matches!(event, Event::Key(k) if k.name == Some(KeyName::Char('/')) && !k.repeat && k.mods == Mods::default())
                && self.cal.page.as_ref().is_some_and(|p| p.search_popup_open())
                && crate::shortcuts::resolve_key(crate::shortcuts::Place::Mail, self.key_ctx(), &KeyName::Char('/'), Mods::default()) == crate::shortcuts::Action::FocusSearch
            {
                self.focus_title_search();
                self.focus.key_used();
                cx.request_redraw_all();
                return true;
            }
            let editing_search = focused && match event {
                Event::Key(k) => k.name != Some(KeyName::Escape),
                Event::Text(_) | Event::Preedit(_) => true,
                _ => false,
            };
            if (pressing_search || editing_search) && self.dismiss_calendar_search_popups() {
                cx.request_redraw_all();
            }
        }
        let Some(r) = search_rect else { return false };
        let outcome = self.search.on_event_pass(cx, &mut self.search_input, r, focused, event);
        match outcome {
            FieldOutcome::Focus => {
                self.sx.closed = false;
                self.focus_title_search();
                self.focus.pointer_used();
                self.menu = None;
                cx.request_redraw_all();
            }
            FieldOutcome::Edited if self.title_search_edited(cx) => {}
            FieldOutcome::Edited => {
                self.sx.closed = false;
                self.sx.active = -1;
                self.timers.arm(Timer::Search, cx.now());
                cx.request_redraw_all();
            }
            _ => {}
        }
        outcome.taken()
    }

    /// After every event: the host hears of the timers, the input method follows the search
    /// field's focus.
    fn after(&mut self, cx: &mut Cx<'_, Msg>) {
        let monitor = self.ai_link_check_pending();
        if let Some(web) = self.web.as_mut() { web.monitor_link_check(monitor); }
        self.monitor_card_link_checks(monitor);
        self.drain_launches(cx);
        if self.ai.open && !self.ai_available_view() {
            // another page in front of the panel (Settings, Calendar, Contacts, Files, Admin)
            // keeps its chat, draft and any running request: Mail shows it again. The run stops
            // driving the view, and the composer or signing out really closes it.
            if self.ai_page_keeps_panel() { self.ai.supersede_navigation(); }
            else { self.ai_hide(cx); }
        }
        self.ai_sync_width(cx);
        self.dismiss_stale_mail_palette(cx);
        self.dismiss_stale_files_menu(cx);
        if self.reader_seen_menu_needs_refresh() { cx.request_redraw_all(); }
        self.refresh_files_preview_undo();
        self.load_copy_children(cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.sync_picker_query();
            if menu.folder_level().is_some() { self.menu_filter_input.cancel(); }
        }
        if !matches!(self.menu, Some(winmenu::WinMenu::Tree(..))) { self.folder_picker_input.cancel(cx); }
        // the body's menu gone: the page gets the keyboard back (`window/body_ctx.rs`)
        self.body_after(cx);
        // a popup over a page with the keyboard takes it, and gives it back (`window/page_keys.rs`)
        self.page_keys_after(cx);
        if let Some(composer) = &mut self.composer { composer.sync_formatted_body(); }
        // a view left: its text boxes' drags, menus and timers end
        self.text_view_check(cx);
        self.schedule_spelling(cx);
        crate::avatars::Access::read().update();
        if !self.list_shown() { crate::avatars::clear_surface(crate::avatars::Surface::List); }
        if !self.reader_shown() { crate::avatars::clear_surface(crate::avatars::Surface::Reader); }
        // a context menu's target lasts as long as its menu (and the flyouts it opens)
        if self.menu.is_none() {
            self.menu_filter_input.cancel();
            if self.mlist.ctx_row().is_some() { self.mlist.set_ctx(None); cx.request_redraw_all(); }
            if let Some(c) = self.contacts.page.as_mut() { if c.set_ctx(None) { cx.request_redraw_all(); } }
            if self.tree.set_ctx(None) { cx.request_redraw_all(); }
            if let Some(p) = self.files.page.as_mut() { if p.set_ctx(None) { cx.request_redraw_all(); } }
        }
        // the stops follow the state now, not only at the next frame (a key before it lands on
        // what is there)
        let frame = self.frame(cx);
        self.ai_hide_unplaced(cx, &frame);
        if frame.search.is_none() && self.focus.is_focused(Fid::Search) && self.view == RailItem::Mail && self.has_folders() {
            self.move_layout_focus(if self.reading { Fid::Reader } else { Fid::List });
        }
        self.declare_focus(&frame);
        if self.focus.is_focused(Fid::Assistant) && !self.ai_has_keyboard() { self.ai_focus_pane(cx); }
        self.sx_after(cx);
        // (a ring shown after this event is newer than a press in a card's text)
        if self.reader.kb_focus { self.reader.bump_gesture(); }
        self.sync_many(cx);
        // an open similar-emails group follows the list (whatever changed it: a local action, an
        // undo, a sync, a page, the switch)
        self.similar_follow(cx);
        self.more_if_short(cx);
        // the list keeps the reader's message for its next rebuild's selection (`MessageList::open`)
        if self.mlist.open.as_deref() != self.reader.guard.current() { self.mlist.open = self.reader.guard.current().map(String::from); }
        // a press that ended without a click leaves no scope behind for a later button
        if self.pressed.is_none() { self.rx.press_scope = None; }
        let popups = self.popups();
        if self.popup_watch.opened(&popups) { self.popup_opened(cx); }
        // a key moved the keyboard: the control it is on shows its tip after the delay
        if std::mem::take(&mut self.tips.after_key) { self.tip_for_focus(cx); }
        self.tip_timer(cx);
        if self.composer_popped_out() {
            self.paint_popout_now(cx);
            self.arm_popout_tick(cx);
        }
        self.apply_timers(cx);
        // never on the password or the code: an input method must not see (or keep) a secret
        self.sync_ime(cx);
    }

    fn apply_timers(&mut self, cx: &mut Cx<'_, Msg>) {
        for change in self.timers.take_changes() {
            match change {
                Change::Set(t, at) => cx.timer_at(t.name(), at),
                Change::Cancel(t) => { cx.cancel_timer(t.name()); }
            }
        }
    }

    /// The input method follows the caret, including geometry changes while focus stays put.
    /// The host ignores duplicate rectangles and reapplies them when the window's scale changes.
    fn sync_ime(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.menu.as_ref().and_then(winmenu::WinMenu::folder_level).is_some() {
            self.ime = None;
            return;
        }
        let rich = self.composer_in_main() && self.composer.as_ref().is_some_and(|c| c.rich_body_active());
        let rich_has_input = self.composer_in_main()
            && self.focus.focused() == Some(Fid::Comp(super::composer::Part::Body))
            && cx.focused() && self.view == RailItem::Mail && !self.menu_in_main()
            && !self.ai_has_keyboard()
            && self.composer.as_ref().is_some_and(|c| c.writing.is_none() && c.busy.is_none() && c.link_dialog.is_none());
        if self.composer_in_main() {
            if let Some(c) = self.composer.as_mut() {
                if rich_has_input { c.flush_body_ime(cx); } else { c.cancel_body_ime(cx); }
            }
            if let Some(link) = self.composer.as_ref().and_then(|c| c.link_dialog.as_ref()).filter(|_| self.view == RailItem::Mail) {
                self.ime = None;
                cx.set_ime_focus(if cx.focused() { link.ime_rect() } else { None });
                return;
            }
            if let Some(popup) = self.composer.as_ref().and_then(|c| c.writing.as_ref()).filter(|_| self.view == RailItem::Mail) {
                self.ime = None;
                cx.set_ime_focus(if cx.focused() { popup.ime_rect() } else { None });
                return;
            }
        }
        if self.ai_has_keyboard() {
            self.ime = None;
            cx.set_ime_focus(if cx.focused() { self.ai_caret() } else { None });
            return;
        }
        // the sign-in card scrolled or moved: the caret is somewhere else, say so again
        if self.signin.take_moved() { self.ime = None; }
        // a box of an overlay or a page (`page_ime_rect`): its caret is asked every time (the
        // host drops a rectangle it already has), and it gives way when the keyboard leaves it
        if cx.focused() {
            if let Some(area) = self.page_ime_rect(cx) {
                self.ime = None;
                self.page_ime = true;
                cx.set_ime_focus(Some(area));
                return;
            }
        }
        if std::mem::take(&mut self.page_ime) { self.ime = None; cx.set_ime_focus(None); }
        let want = self.focus.focused().filter(|f| matches!(f, Fid::Search | Fid::Comp(super::composer::Part::Field(_) | super::composer::Part::Body | super::composer::Part::Find | super::composer::Part::OverName | super::composer::Part::OverAddr) | Fid::Sign(signin::Part::Field(signin::Field::Email | signin::Field::Server))) && cx.focused());
        if matches!(want, Some(Fid::Comp(super::composer::Part::Body))) {
            if let Some(area) = body_ime_update(self.comp_caret, rich, rich_has_input) {
                self.ime = want;
                cx.set_ime_focus(area);
            }
            return;
        }
        if want == self.ime { return; }
        let caret = match want {
            Some(Fid::Search) => self.frame(cx).search.map(|r| self.search.text_rect(r)),
            Some(Fid::Comp(super::composer::Part::Field(f))) => self.composer.as_ref().and_then(|k| k.rect(super::composer::Part::Field(f)).map(|r| k.fields[f as usize].0.text_rect(r))),
            Some(Fid::Comp(super::composer::Part::Find)) => self.composer.as_ref().and_then(|k| Some(k.find.as_ref()?.0.text_rect(k.rect(super::composer::Part::Find)?))),
            Some(Fid::Comp(p @ (super::composer::Part::OverName | super::composer::Part::OverAddr))) => self.composer.as_ref().and_then(|k| {
                let i = usize::from(p == super::composer::Part::OverAddr);
                crate::ui::textin::framed_ime(&k.over.as_ref()?.get(i)?.0, k.parts_rect(p))
            }),
            Some(Fid::Comp(_)) => None,
            Some(Fid::Sign(p @ signin::Part::Field(f))) => self.signin.rect(p).map(|r| self.signin.fields[f as usize].0.text_rect(r)),
            _ => None,
        };
        if want.is_some() && caret.is_none() { return; }
        self.ime = want;
        cx.set_ime_focus(caret);
    }

    // ---------------- automation ----------------

    /// A line of the automation channel. None: answered later (a screenshot, after the frame).
    fn automation(&mut self, cx: &mut Cx<'_, Msg>, line: &str, reply: &Sender<String>) -> Option<String> {
        let (cmd, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        if cmd == "drop-files" && self.demo { return Some(self.file_drop_command(cx, rest)); }
        if self.account_transition_active() {
            if cmd == "switch-cancel" {
                self.cancel_account_transition(cx);
                return Some("ok".into());
            }
            if cmd == "tray" && self.demo { return self.desk_command(cx, cmd, rest); }
            if !matches!(cmd, "shell" | "screenshot") { return Some("Account change in progress.".into()); }
        }
        let num = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok());
        if cmd == "drop-hover" && self.demo {
            return Some(match rest {
                "enter" | "leave" => { self.file_hover(cx, file_drop::DropSource::Host, rest == "enter"); "ok".into() }
                "state" => format!("hover {}", self.file_drop.hovered()),
                _ => "usage: drop-hover enter|leave|state".into(),
            });
        }
        if super::framerec::recording() { super::framerec::event(&format!("cmd {}", line.trim())); }
        if cmd == "rec" { return Some(super::framerec::command(rest)); }
        // what a test probes or does next sees the message it opened (`defer_open`), except the
        // probe of the switch itself and another open or selection (as a click, it gives the
        // waiting message up, `drop_pending_open`)
        if cmd == "switch-state" {
            match rest {
                "watch" => self.rx.switch_frames = Some(Vec::new()),
                "stop" => self.rx.switch_frames = None,
                // (demo, tests) the kept pages go, the one on screen stays: the next open of any
                // other message waits for its page to be made (`MDMAIL_DEMO_PREP_DELAY_MS`)
                "forget" if self.demo => {
                    self.rx.kept.drop_kept();
                    if let Some(w) = self.web.as_ref() { w.script(&format!("window.__bb.retain({})", json!(self.rx.kept.kept()))); }
                }
                _ => {}
            }
            return Some(self.switch_state().to_string());
        }
        // (a theme change makes the waiting page afresh itself, `set_theme_colours`; keys and text
        // go through the window's input, which decides as for a person's, `opens_pending`; a
        // reply composed is the toolbar's click, on the message on screen)
        if !matches!(cmd, "select" | "open" | "theme" | "key" | "key-repeat" | "type" | "compose") { self.commit_pending_open(cx); }
        if cmd == "fixture-contacts-reload" && self.demo {
            self.contacts_reset();
            self.open_contacts(cx);
            return Some("ok".into());
        }
        if cmd == "composer" { return Some(self.compose_command(cx, rest)); }
        if cmd == "settings" { return Some(self.settings_command(cx, rest)); }
        if cmd == "files" { return Some(self.files_command(cx, rest)); }
        // the pages as composition layers: their state, and a rebuild of the host's side
        #[cfg(any(windows, feature = "servo-reader"))]
        if cmd == "layers" { return Some(self.layers_command(cx, rest)); }
        if cmd == "cal" { return Some(self.cal_command(cx, rest)); }
        if cmd == "contacts" { return Some(self.contacts_command(cx, rest)); }
        if cmd == "body" { return Some(self.body_command(cx, rest)); }
        if cmd == "admin" { return Some(self.admin_command(cx, rest)); }
        if cmd == "assistant" { return Some(self.ai_command(cx, rest)); }
        if let Some(a) = self.reader_command(cx, cmd, rest) { return Some(a); }
        if let Some(a) = self.desk_command(cx, cmd, rest) { return Some(a); }
        let mut args = rest.split_whitespace();
        Some(match cmd {
            "screenshot" if !rest.is_empty() => match shot::check(rest) {
                // the page's pixels are WebView2's: its own picture is drawn in first
                Ok(path) if self.files_shot_waits(path.clone(), reply) || self.shot_waits(path.clone(), reply) => return None,
                Ok(path) => {
                    self.shots.push((path, reply.clone()));
                    // answered with the next whole frame, or with an error when none comes
                    if !self.timers.is_armed(Timer::Shot) { self.timers.arm(Timer::Shot, cx.now()); }
                    cx.request_redraw_all();
                    return None;
                }
                Err(e) => format!("error {e}"),
            },
            "screenshot" => "usage: screenshot PATH".into(),
            "shell" => self.describe(cx).to_string(),
            "fixture-push-rejected" if self.demo => { self.end_rejected_session(cx); "ok".into() }
            "fixture-sign-in" if self.demo && matches!(self.session, Session::SignIn(_)) => {
                self.start_demo(cx);
                "ok".into()
            }
            // says `rest` on the status line, so as a toast (the toasts' probes)
            "toast" if !rest.is_empty() => {
                self.status = rest.into();
                // a line said and nothing else: the strip the toasts stand in, as a window does when the line has no other effect
                if self.files_has_preview() || self.signed_out() { cx.request_redraw_all(); } else {
                    let f = self.frame(cx);
                    let (w, h) = cx.size();
                    cx.request_redraw(toasts::toast_zone(self.toast_page(&f, w, h)));
                }
                "ok".into()
            }
            "toast" => "usage: toast TEXT".into(),
            // the background window's caret blinks (it is steady there, for steady screenshots)
            "caret-blink" => { self.caret_blink_bg = rest.trim() == "on"; cx.request_redraw_all(); format!("caret-blink {}", self.caret_blink_bg) }
            "fold" => {
                let want = match rest { "on" => true, "off" => false, _ => !self.folded() };
                if want != self.folded() { self.toggle_fold(cx); }
                format!("folded {}", self.folded())
            }
            "head" => {
                // the sidebar's account head (the setting, so it outlasts a folder reload)
                let want = match rest { "on" => true, "off" => false, _ => !self.show_head };
                crate::settings::Settings::put(HEAD_KEY, Some(serde_json::Value::Bool(want)));
                self.show_head = want;
                self.folders_changed(cx);
                format!("head {want}")
            }
            // `tags nested|default`: the mockup demo's tags, saved for the account shown (the
            // screens of Settings > Folders > Show tags as a tree)
            "tags" if self.demo && crate::automation::enabled() => {
                let set: Vec<crate::tags::TagDef> = match rest {
                    "nested" => crate::ui::demo_mock::TAGS_NESTED.iter().map(|(id, l, c)| crate::tags::TagDef { id: (*id).into(), label: (*l).into(), color: (*c).into() }).collect(),
                    _ => crate::ui::demo_mock::TAGS.iter().map(|(id, l, c)| crate::tags::TagDef { id: (*id).into(), label: (*l).into(), color: (*c).into() }).collect(),
                };
                let n = set.len();
                crate::tags::save(&set);
                self.folders_changed(cx);
                format!("tags {rest} ({n})")
            }
            "tags" => "usage: tags nested|default".into(),
            // `tagnew open|name TEXT|create|cancel`: the tag picker's New tag card (its probes)
            "tagnew" if !rest.is_empty() => {
                let (sub, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
                match sub {
                    "open" => { let ids = self.targets(false); self.open_tag_new(cx, ids, false); format!("tagnew open ({})", self.rx.tag_new.as_ref().map_or(0, |t| t.ids.len())) }
                    "name" => { if let Some(t) = self.rx.tag_new.as_mut() { t.field.set_text(arg); } format!("name {arg}") }
                    "create" => { self.tag_new_create(cx); self.status.text().to_string() }
                    "cancel" => { self.tag_new_close(cx); "ok".into() }
                    _ => "usage: tagnew open|name TEXT|create|cancel".into(),
                }
            }
            "tagnew" => "usage: tagnew open|name TEXT|create|cancel".into(),
            // accent theme|system|#rrggbb|custom #rrggbb (the setting, saved to the profile in use)
            "accent" if !rest.is_empty() => {
                let (kind, custom) = match rest.strip_prefix("custom ") { Some(c) => ("custom", c.trim()), None => (rest, "") };
                settings::Settings::put(settings::ACCENT_KEY, Some(Value::String(kind.into())));
                if !custom.is_empty() { settings::Settings::put(settings::ACCENT_CUSTOM_KEY, Some(Value::String(custom.into()))); }
                self.set_theme(cx);
                if let Some(p) = self.settings_page.as_mut() { p.load(); }
                format!("accent {:?}", self.col.pal.accent)
            }
            "theme" if ["light", "dark", "system", "warm", "cool"].contains(&rest) => {
                self.theme = rest.into();
                self.system_dark = crate::platform::system_dark();
                self.set_theme(cx);
                // the theme asked for, also while the window waits for the page (`theme_hold`)
                format!("dark {}", self.rx.theme_hold.as_ref().map_or(self.dark(), |(c, _)| c.pal.dark))
            }
            "theme" => "usage: theme light|dark|system|warm|cool".into(),
            "row-action-clock" if self.demo && self.background => {
                if rest == "start" {
                    self.rx.row_action_clock = Some(cx.now());
                    self.mlist.clear_action_paint();
                    cx.request_redraw_all();
                    "ok".into()
                } else if let Some((now, ms)) = self.rx.row_action_clock.zip(rest.parse::<u64>().ok()) {
                    self.rx.row_action_clock = now.checked_add(Duration::from_millis(ms));
                    if self.rx.row_action_clock.is_some() { "ok".into() } else { "error clock overflow".into() }
                } else { "usage: row-action-clock start|MS_TO_ADVANCE".into() }
            }
            "hover" | "click" | "rclick" | "down" | "up" => match (num(args.next()), num(args.next())) {
                (Some(x), Some(y)) => {
                    self.event(cx, Event::PointerMove { x, y });
                    if cmd == "down" { self.event(cx, Event::Press { x, y, button: Button::Left, clicks: 1 }); }
                    if cmd == "up" { self.event(cx, Event::Release { x, y, button: Button::Left }); }
                    if cmd == "click" {
                        self.event(cx, Event::Press { x, y, button: Button::Left, clicks: 1 });
                        self.event(cx, Event::Release { x, y, button: Button::Left });
                    }
                    if cmd == "rclick" {
                        self.event(cx, Event::Press { x, y, button: Button::Right, clicks: 1 });
                        self.event(cx, Event::Release { x, y, button: Button::Right });
                    }
                    "ok".into()
                }
                _ => format!("usage: {cmd} X Y"),
            },
            // `wheel X Y DX DY`: the pointer to X Y, then a wheel of DX DY px (winit's sign: positive
            // DY scrolls up, positive DX moves the content right)
            "wheel" => match (num(args.next()), num(args.next()), num(args.next()), num(args.next())) {
                (Some(x), Some(y), Some(dx), Some(dy)) => {
                    self.event(cx, Event::PointerMove { x, y });
                    self.event(cx, Event::Wheel { dx, dy, precise: false });
                    "ok".into()
                }
                _ => "usage: wheel X Y DX DY".into(),
            },
            "key" | "key-repeat" => match mdshared_ui::keys::parse(rest) {
                Some(chord) => {
                    let text = match &chord.key { KeyName::Char(c) => Some(c.to_string()), _ => None };
                    self.event(cx, Event::Key(KeyPress { name: Some(chord.key), mods: chord.mods, text, repeat: cmd == "key-repeat" }));
                    "ok".into()
                }
                None => format!("unknown key {rest}"),
            },
            "type" => { self.event(cx, Event::Text(rest.to_string())); "ok".into() }
            "focus-lost" if self.demo => {
                self.event(cx, Event::Focus(false));
                "ok".into()
            }
            // the host's word that a held left press was lost (the window lost the keyboard
            // with the button down: `Event::PressLost`)
            "press-lost" if self.demo => {
                self.event(cx, Event::PressLost { button: Button::Left });
                "ok".into()
            }
            // the keyboard's Menu key (`menukey`, or `menukey held` for a repeat of a held key)
            "menukey" => { self.event(cx, Event::MenuKey { mods: Mods::default(), repeat: rest == "held" }); format!("ok menu {}", self.menu.is_some()) }
            // the text box with the keyboard: text, caret, selection, frame, edit menu
            "textbox" => self.textbox_state(cx),
            // undo [list|toast]: Ctrl+Z, the stack, the newest Undo toast's link
            "undo" => { self.reader.bump_gesture(); self.undo_command(cx, rest) }
            // the sidebar: its rows and rects, the confirm dialog's answer, the drag's state
            "tree" | "list-rows" | "list-controls" | "fask" | "drag-state" => self.folder_command(cx, cmd, rest),
            // palette, sheet, centre: open (or close) the overlays, for the shots
            "palette" => { self.palette_toggle(cx); "ok".into() }
            "sheet" => { if self.ov.sheet.is_some() { self.ov.sheet = None; } else { self.sheet_open(cx); } cx.request_redraw_all(); "ok".into() }
            "centre" => { self.centre_toggle(cx); "ok".into() }
            // specimen on|off: every kit control in every state over the content (automation only)
            "specimen" => match rest.trim() {
                v @ ("on" | "off") if crate::automation::enabled() => { self.specimen = v == "on"; cx.request_redraw_all(); "ok".into() }
                _ => "usage: specimen on|off".into(),
            },
            // state off|empty|loading|error: the mockups' pane states, for the shots (automation only)
            "state" => match states::Forced::parse(rest.trim()) {
                Some(f) if crate::automation::enabled() => { self.forced = f; cx.request_redraw_all(); "ok".into() }
                _ => "usage: state off|empty|loading|error".into(),
            },
            // net off|on: every server request (and the demo's list loads) fails as an unreachable
            // server's would, through the real load path; then F5, "Retry now" (automation only)
            "net" => match rest.trim() {
                v @ ("off" | "on") if crate::automation::enabled() => {
                    crate::jmap::simulate_offline(v == "off");
                    "ok".into()
                }
                "state" => format!("{:?} rows={} pane={} stale={} error={}", self.conn.phase(), self.mlist.rows.len(), self.conn_pane(), self.conn_stale(), self.conn.error()),
                _ => "usage: net off|on|state".into(),
            },
            "resize" => match (num(args.next()), num(args.next())) {
                (Some(w), Some(h)) => {
                    // winit's resize of a maximized window restores it outside the host's guard
                    // (it would raise a background window): the host's restore first
                    if cx.window().is_maximized() { cx.restore(); }
                    // W H is the client area; winit sizes the surface (Linux's shadow margin)
                    let (w, h) = layout::surface_size(cx, w as f64, h as f64);
                    let _ = cx.window().request_inner_size(winit::dpi::LogicalSize::new(w, h));
                    "ok".into()
                }
                _ => "usage: resize W H".into(),
            },
            "folder" if self.tree.folder(rest).is_some()
                || (!self.demo && crate::automation::enabled() && crate::shared_mail::is_shared(rest)) => {
                self.open_folder(cx, rest);
                "ok".into()
            }
            "folder" => format!("no folder {rest}"),
            "load-shared" if !self.demo && crate::automation::enabled() => {
                let Session::Live { client } = &self.session else { return Some("error not live".into()); };
                let client = client.clone();
                let reply = reply.clone();
                std::thread::spawn(move || {
                    match crate::shared_mail::fetch(&client, false) {
                        Ok(accounts) => {
                            let login = client.login_key().to_owned();
                            let owner = client.state_key();
                            let folders: Vec<String> = accounts.iter().flat_map(|a| {
                                let acct = a.id.clone();
                                let login = login.clone();
                                a.boxes.iter().filter_map(move |b| {
                                    Some(crate::unified::row_id(&login, Some(&acct), b["id"].as_str()?))
                                })
                            }).collect();
                            post::hop(move |_sh, _cx| {
                                crate::shared_mail::install(owner, login, accounts);
                                let _ = reply.send(serde_json::json!(folders).to_string());
                            });
                        }
                        Err(e) => { let _ = reply.send(format!("error {e}")); }
                    }
                });
                return None;
            }
            "live-signin" if !self.demo && crate::automation::enabled() => {
                let mut parts = rest.split_whitespace();
                let (Some(server), Some(user), Some(pass)) = (parts.next(), parts.next(), parts.next()) else {
                    return Some("usage: live-signin http://127.0.0.1:PORT USER PASS".into());
                };
                if !server.starts_with("http://127.0.0.1:") {
                    return Some("error live-signin only allows loopback http://127.0.0.1:PORT".into());
                }
                self.sign_in(cx, Attempt::Form {
                    server: server.to_string(),
                    user: user.to_string(),
                    pass: pass.to_string(),
                    remember: false,
                });
                "ok".into()
            }
            "live-pool" if !self.demo && crate::automation::enabled() => {
                let mut parts = rest.split_whitespace();
                let (Some(server), Some(user), Some(pass)) = (parts.next(), parts.next(), parts.next()) else {
                    return Some("usage: live-pool http://127.0.0.1:PORT USER PASS".into());
                };
                if !server.starts_with("http://127.0.0.1:") {
                    return Some("error live-pool only allows loopback http://127.0.0.1:PORT".into());
                }
                let reply = reply.clone();
                let (server, user, pass) = (server.to_string(), user.to_string(), pass.to_string());
                std::thread::spawn(move || {
                    let out = match crate::jmap::Client::connect(&server, &user, &pass) {
                        Ok(mut client) => {
                            let id = client.login_descriptor(&server, &user).new();
                            let key = id.key.clone();
                            client.bind_login(id, false);
                            crate::unified::add_pooled(Arc::new(client));
                            format!("ok {key}")
                        }
                        Err(e) => format!("error {e}"),
                    };
                    let _ = reply.send(out);
                });
                return None;
            }
            "enable-unified" if !self.demo && crate::automation::enabled() => {
                settings::Settings::put("enableUnifiedMailbox", Some(Value::Bool(true)));
                settings::Settings::put("unifiedCrossAccount", Some(Value::Bool(true)));
                self.folders_changed(cx);
                "ok".into()
            }
            "close-window" if self.demo && crate::automation::enabled() => { self.close_window(cx); "ok".into() }
            "quit-request" if self.demo && crate::automation::enabled() => { self.quit_asking(cx); "ok".into() }
            "drop-reader" if self.demo && crate::automation::enabled() => {
                let fr = self.frame(cx);
                let at = Some((fr.reader.cx(), fr.reader.cy()));
                match self.files_dropped(cx, file_drop::DropSource::Host, at, vec![std::path::PathBuf::from(rest.trim())]) {
                    None => "ok".into(),
                    Some(note) => format!("refused: {note}"),
                }
            }
            "account" if rest == "manage" => { self.menu_chose(cx, Pick::Acct(Acct::Manage)); "ok".into() }
            "account" => match rest.parse::<usize>() {
                Ok(i) if i < self.accounts.len() => { self.menu_chose(cx, Pick::Acct(Acct::Switch(i))); "ok".into() }
                _ => "usage: account N".into(),
            },
            // where the rail's account avatar is drawn ("X Y", its centre), for a real click on it
            "menu" if rest == "rail-at" => {
                let r = self.rail_items(self.frame(cx).rail).into_iter().find(|(i, _)| *i == RailItem::Account).map(|(_, r)| r).unwrap_or_default();
                format!("{} {}", r.cx(), r.cy())
            }
            "menu" => {
                let r = if self.folded() || !self.show_head || rest == "rail" {
                    self.rail_items(self.frame(cx).rail).into_iter().find(|(i, _)| *i == RailItem::Account).map(|(_, r)| r).unwrap_or_default()
                } else {
                    self.side_parts(self.frame(cx).side).head
                };
                self.open_menu(r, cx.size().1, cx.high_contrast());
                cx.request_redraw_all();
                "ok".into()
            }
            // the message list and the reader (U4b)
            "select" => match self.row_arg(rest) {
                Some(r) => {
                    self.mlist.click(r, Mods::default());
                    self.mlist.reveal(r);
                    self.focus.focus(Fid::List);
                    self.selection_changed(cx);
                    self.more_if_near_end(cx);
                    cx.request_redraw_all();
                    format!("ok {}", self.mlist.rows[r].id)
                }
                None => "usage: select N|ID (a row of the list)".into(),
            },
            "open" => match self.row_arg(rest) {
                Some(r) => {
                    let id = self.mlist.rows[r].id.clone();
                    self.mlist.select_id(&id);
                    if self.list_only() { self.open_full(cx); } else { self.open_message(cx, &id); }
                    format!("ok {id}")
                }
                None => "usage: open N|ID".into(),
            },
            "scroll-list" => match num(args.next()) {
                Some(dy) => {
                    self.mlist.scroll_by(-dy);
                    self.more_if_near_end(cx);
                    cx.request_redraw_all();
                    format!("ok {}", self.mlist.scroll())
                }
                None => "usage: scroll-list DY (px, positive scrolls down)".into(),
            },
            "back" => { self.back_to_list(cx); "ok".into() }
            // the demo: N new messages arrive at the top of the list (as a push's sync brings them)
            "arrive" if self.demo => {
                let n = rest.parse::<usize>().unwrap_or(1).clamp(1, 9);
                let Some(first) = self.mlist.rows.first().and_then(|r| mail::email(&r.id)) else { return Some("no rows".into()) };
                let generation = mail::list_generation();
                let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                let rows: Vec<(usize, Value)> = (0..n).map(|k| {
                    let mut m = first.clone();
                    self.arrived += 1;
                    m["id"] = json!(format!("arrived-{}", self.arrived));
                    m["threadId"] = json!(format!("arrived-t{}", self.arrived));
                    m["subject"] = json!(format!("New message {}", self.arrived));
                    m["from"] = json!([{ "name": "Nadia Arrows", "email": "nadia@example.test" }]);
                    m["preview"] = json!("Just arrived: this row slides in at the top.");
                    m["receivedAt"] = json!(now.clone());
                    m["keywords"] = json!({});
                    (k, m)
                }).collect();
                mail::restore_rows(generation, &rows);
                self.list_changed(cx);
                format!("ok {}", self.mlist.rows.len())
            }
            "filters" => {
                match rest.trim() {
                    "close" => self.close_filters(cx),
                    _ => self.open_filters(cx),
                }
                "ok".into()
            }
            "search" => {
                if self.cal_modal() { return Some("error close the Calendar dialog before searching".into()); }
                self.dismiss_calendar_search_popups();
                self.search.field_mut().set_text(rest);
                if self.title_search_edited(cx) { return Some("ok".into()); }
                self.run_search(cx, false);
                format!("ok {} found", mail::list_counts().0)
            }
            "pane" if ["right", "off"].contains(&rest) => {
                self.pane_off = rest == "off";
                self.reading = false;
                self.close_reader(cx);
                if !self.list_only() { self.selection_changed(cx); }
                cx.request_redraw_all();
                format!("pane {rest}")
            }
            "pane" => "usage: pane right|off".into(),
            "toolbar" if ["top", "below-subject"].contains(&rest) => {
                self.toolbar = ToolbarAt::from_setting(rest);
                cx.request_redraw_all();
                format!("toolbar {}", self.toolbar.setting())
            }
            "toolbar" => "usage: toolbar top|below-subject".into(),
            // Open the sign-in form. The demo's example.com discovery uses a fixture server.
            "signin" if self.demo => {
                self.sign_in_needed(cx, String::new());
                if rest == "review" { self.signin.set_text(signin::Field::Email, "robin@review.example.com"); }
                "ok".into()
            }
            "signin-server" if self.demo && self.signed_out() => self.signin.text(signin::Field::Server).into(),
            "signin-hint" if self.demo && self.signed_out() => self.signin.server_hint().0,
            "signin" => "signin: the demo only".into(),
            "long" if self.demo => {
                self.long_bytes = rest.parse::<usize>().unwrap_or(1_000_000).clamp(1, 20_000_000);
                self.reader.layout_ms = None;
                self.open_message(cx, demo::LONG_ID);
                "ok (the layout time is in `shell` as reader_layout_ms after the next frame)".into()
            }
            "long" => "long: the demo only".into(),
            // the demo reaches no server at all: not the update feed either
            "update-check" if self.demo => "refused: no update check in demo mode".into(),
            _ => crate::automation::command(line),
        })
    }

    /// The window's state for the automation channel's `shell`.
    fn describe(&self, cx: &Cx<'_, Msg>) -> Value {
        let (w, h) = cx.size();
        let (total, loaded) = mail::list_counts();
        let mut v = json!({
            "demo": self.demo,
            "background": self.background,
            "focused": cx.focused(),
            "session": if self.ov.adding { "sign-in" } else { match &self.session {
                Session::Demo { .. } => "demo", Session::Restoring => "restoring", Session::Live { .. } => "live", Session::SignIn(_) => "sign-in",
            } },
            "switching": self.switching.then_some(self.switch_status.as_str()),
            "pending_launches": self.launches.len(),
            "contacts_loading": self.contacts.loading,
            "status": match &self.session { Session::SignIn(s) if self.status.is_empty() => s.clone(), _ => self.status.text().to_string() },
            "size": [w, h],
            "scale": cx.scale(),
            "dark": self.dark(),
            "theme": self.theme,
            "folded": self.folded(),
            "sidebar": self.side.to_setting(),
            "list": self.list.to_setting(),
            "view": self.view.label(),
            // the tooltip showing (`window/tips.rs`) and the parked drafts (`window/dock.rs`)
            "tip": self.tips.model.shown().map(|o| o.text.clone()),
            "parked": self.dock.slots.iter().map(|s| json!({"subject": s.comp.text(super::composer::Fld::Subject), "inline": s.comp.inline.is_some(), "save": format!("{:?}", s.save), "attachments": s.state.attachment_count(), "from": s.comp.from_addr, "fromId": s.comp.from_id, "draft": s.state.draft_id()})).collect::<Vec<_>>(),
            "composer": self.composer.as_ref().map(|k| json!({"title": k.title, "subject": k.text(super::composer::Fld::Subject), "inline": k.inline.is_some(), "popout": self.composer_popped_out(), "fromIndex": k.from_index, "from": crate::compose::from_list().get(k.from_index).cloned(), "fromChosen": k.from_chosen, "fromNote": k.from_note, "attachments": crate::compose::attachment_rows().len(), "attachment_names": crate::compose::attachment_rows().into_iter().map(|a| a.0).collect::<Vec<_>>(), "note": k.note, "autosave": crate::autosave::describe(crate::compose::content_key(&k.saved_form())), "gen": k.gen, "autosave_gen": crate::autosave::gen(), "recovery": k.recovery})),
            "recovery_written": self.dock_rec_debug(),
            "recovered": self.dock.recovered.len(),
            "accounts": self.accounts.iter().map(|a| json!({"name": a.name, "email": a.email, "loginId": a.login.key, "unread": a.unread, "needs_attention": a.needs_attention})).collect::<Vec<_>>(),
            "active": self.active,
            "folder": self.tree.selected_folder(),
            "rows": self.tree.outline.visible().len(),
            "strip": self.tree.strip().len(),
            "list_total": total,
            "list_loaded": loaded,
            "search": self.search.text(),
            "focus": self.focus.focused().map(|f| format!("{f:?}")),
            "menu": self.menu.is_some(),
            // a popup has the pointer (a dialog, a menu, a text box's edit menu): nothing under it lights
            "field_menu": self.popups().field_menu,
            "overlay": if self.ov.pal.is_some() { "palette" } else if self.ov.sheet.is_some() { "sheet" } else if self.ov.centre.is_some() { "centre" } else { "" },
            "bell_unread": self.bell_unread(),
            "timers": super::timers::Timer::ALL.iter().filter(|t| self.timers.is_armed(**t)).map(|t| t.name()).collect::<Vec<_>>(),
        });
        // the list and the reader (U4b): a second object, the macro's recursion has a limit
        let more = json!({
            "open_folder": self.open,
            "searching": self.search_text(),
            "list_rows": self.mlist.rows.len(),
            "list_scroll": self.mlist.scroll(),
            "list_visible": self.mlist.visible_rows().first().zip(self.mlist.visible_rows().last()).map(|(a, b)| [*a, *b]),
            "list_headings": self.mlist.headings().iter().map(|(h, n)| json!([h, n])).collect::<Vec<_>>(),
            // the similar-emails groups among the rows (`crate::similar`): [row id, members]
            // the emails the selection summary counts (a group's row counts each of its messages)
            "reader_emails": self.reader.many_emails,
            "list_similar": self.mlist.rows.iter().filter_map(|r| r.similar_count().map(|n| json!([r.id, n]))).collect::<Vec<_>>(),
            "selected": self.mlist.sel.iter().map(|i| self.mlist.rows.get(i).map(|r| r.id.clone()).unwrap_or_default()).collect::<Vec<_>>(),
            "checks": self.mlist.checks(),
            "unread_selected": self.mlist.single().map(|m| m.unread),
            "pane": if self.pane_off { "off" } else { "right" },
            "listOnly": self.list_only(),
            "readerOverflow": if self.reader_shown() { self.reader.hidden_tools().iter().map(|tool| format!("{tool:?}")).collect::<Vec<_>>() } else { Vec::new() },
            "reading": self.reading,
            "readerEngaged": self.reader_engaged,
            "toolbar": self.toolbar.setting(),
            "reader": match &self.reader.shown {
                rp::Shown::Empty => "empty".to_string(), rp::Shown::Many(n) => format!("{n} selected"), rp::Shown::Loading => "loading".into(),
                rp::Shown::Ready => "ready".into(), rp::Shown::Failed(e) => format!("failed: {e}"),
            },
            "reader_id": self.reader.guard.current(),
            "reader_account": self.reader.guard.current().and_then(|id| self.row_client(id)).map(|c| c.account.clone()),
            "reader_subject": self.reader.head.as_ref().map(|h| h.subject.clone()),
            "reader_body": self.reader.body.text(),
            "reader_html": self.reader.from_html,
            "reader_attachments": self.reader.atts.len(),
            "reader_chars": self.reader.body.text().len(),
            "reader_layout_ms": self.reader.layout_ms,
            "reader_draw_ms": self.reader.draw_ms,
            "mark_pending": self.reader.mark.0,
            // each banner's key and the screen rectangles of its buttons and close button
            "reader_banners": self.reader.banners.iter().enumerate().map(|(i, b)| {
                let rect = |r: Option<Rect>| r.map(|r| [r.x, r.y, r.w, r.h]);
                json!({
                    "key": b.key,
                    "actions": b.actions.iter().enumerate().map(|(k, (id, _, _))| json!({"id": id, "rect": rect(self.reader.part_rect(rp::Part::Banner(i as u8, k as u8)))})).collect::<Vec<_>>(),
                    "close": rect(self.reader.part_rect(rp::Part::BannerClose(i as u8))),
                })
            }).collect::<Vec<_>>(),
            "signin": self.signed_out().then(|| json!({"busy": self.signin.busy, "status": self.signin.status, "error": self.signin.error })),
        });
        if let (Some(a), Value::Object(b)) = (v.as_object_mut(), more) { a.extend(b); }
        v
    }

    /// A row of the list named by its position or its message id.
    fn row_arg(&self, s: &str) -> Option<usize> {
        let s = s.trim();
        match s.parse::<usize>() {
            Ok(i) if i < self.mlist.rows.len() => Some(i),
            Ok(_) => None,
            Err(_) => self.mlist.index_of(s),
        }
    }

    // ---------------- drawing ----------------

    fn focus_next_pane(&mut self, cx: &mut Cx<'_, Msg>, backwards: bool) {
        let was_assistant = self.focus.is_focused(Fid::Assistant);
        self.focus.key_used();
        self.focus.next_group(backwards);
        self.sync_reader_engagement_for_focus();
        if self.focus.is_focused(Fid::Assistant) {
            self.ai_focus_pane(cx);
        } else {
            if was_assistant { self.ai_leave_keyboard(cx); }
            // A background automation window never moves native focus.
            if self.focus.is_focused(Fid::Reader) && self.reader.html && !self.background {
                if let Some(w) = &self.web { w.focus(true); self.rx.web_focus = true; }
            }
        }
        cx.request_redraw_all();
    }

    fn declare_focus(&mut self, frame: &Frame) {
        if self.focus.scope() == Some(Fid::WritingCard)
            && (self.view != RailItem::Mail || !self.composer.as_ref().is_some_and(|c| c.writing.is_some())) {
            self.close_writing_scope();
        }
        let folded = self.folded();
        let has_folders = self.has_folders();
        let (list, reader) = (self.list_shown(), self.reader_shown());
        // an inline reply leaves the list, the folders and the search out of the focus order
        let inline = self.view == RailItem::Mail && self.composer_in_main() && !self.comp_full();
        let keep = |id: Fid| !(inline && composing::inline_skips(id));
        let has_search = frame.search.is_some() && keep(Fid::Search);
        let sign = if self.signed_out() { self.signin.stops() } else { Vec::new() };
        let comp = self.composer.as_ref().filter(|_| self.view == RailItem::Mail && self.composer_in_main()).map(|k| k.stops()).unwrap_or_default();
        let settings_on = self.view == RailItem::Settings && self.settings_page.is_some() && !self.signed_out();
        let head_stops = if list { self.head_stops() } else { Vec::new() };
        let empty_action = list && self.list_flags().0
            && if self.searching.is_some() { !mail::showing_unified() } else { self.empty_btn.is_some() };
        let files_on = !self.signed_out() && ((self.view == RailItem::Files && self.files.page.is_some()) || (self.view == RailItem::Mail && self.composer_in_main() && self.files.picker.is_some()));
        let files_side = ((self.view == RailItem::Files && self.files.page.is_some()) || self.cal_on()) && !self.signed_out() && !folded;
        let cal_on = self.cal_on();
        let contacts_on = self.contacts_owns_side();
        let files_side = files_side || (contacts_on && !folded);
        // the pages' icon buttons: one stop before the page's own (not over the composer's picker)
        let tools = !self.page_tools().is_empty() && (cal_on || contacts_on || (self.view == RailItem::Files && self.files.page.is_some()));
        // the admin view's own sidebar (its sections) takes the side pane as the Files view's does
        let admin = self.admin_on();
        let admin_view = self.admin_view();
        let files_side = files_side || (admin_view && !folded);
        let assistant_rail = self.assistant_rail_on();
        let assistant_drawer = self.reader_drawer_on();
        let assistant = self.ai_panel_visible(frame);
        if self.focus.scope() == Some(Fid::AssistantSettingsCard) && (!assistant || !self.ai_settings_popover_open()) {
            self.ai_close_settings_popover();
        }
        let assistant_settings = self.ai_settings_stops();
        let reader_tools: Vec<_> = [Tool::Back, Tool::More].into_iter().filter(|&t| reader
            && match t { Tool::Back => self.reading, _ => self.reader.is_ready() }
            && self.reader.tool_in_view(t, self.reader_tool_pane(frame)).is_some()).collect();
        let reader_details = reader && self.reader.part_rect(rp::Part::Details).is_some();
        if let Some(Fid::ReaderTool(t)) = self.focus.focused() {
            if reader && !reader_tools.contains(&t) { self.move_layout_focus(Fid::Reader); }
        }
        if reader && !reader_details && self.focus.is_focused(Fid::ReaderDetails) { self.move_layout_focus(Fid::Reader); }
        let f = &mut self.focus;
        f.begin_frame();
        if has_search { f.add_in_group(Fid::GTitle, Fid::Search); }
        // signed out the form is the only thing under the title row
        for p in &sign { f.add_in_group(Fid::GSign, Fid::Sign(*p)); }
        if sign.is_empty() {
            for it in RailItem::all(admin, assistant_rail) { f.add_in_group(Fid::GRail, Fid::Rail(it)); }
        }
        // the settings view's page list and the Files view's own sidebar (drawn and handled by
        // the page, one stop for the whole page) take the side pane: the head, Compose and the
        // tree are not there
        if has_folders && frame.side.w > 0.0 && !(settings_on && !folded) && !files_side {
            if !folded && self.show_head { f.add_in_group(Fid::GSide, Fid::Head); }
            f.add_in_group(Fid::GSide, Fid::Compose);
            if keep(Fid::Tree) { f.add_in_group(Fid::GSide, Fid::Tree); }
            f.add_in_group(Fid::GSide, Fid::Fold);
        }
        // the list and the reader only where they are drawn
        for p in head_stops { if keep(Fid::ListHead(p)) { f.add_in_group(Fid::GList, Fid::ListHead(p)); } }
        if list && keep(Fid::List) { f.add_in_group(Fid::GList, Fid::List); }
        if list && self.mlist.sel.cursor().is_some() && mlist::RowControls::load().shows_more() {
            f.add_in_group(Fid::GList, Fid::RowActions);
        }
        if empty_action { f.add_in_group(Fid::GList, Fid::EmptyAction); }
        if reader {
            for t in reader_tools { f.add_in_group(Fid::GReader, Fid::ReaderTool(t)); }
            if assistant_drawer { f.add_in_group(Fid::GReader, Fid::AssistantDrawer); }
            if reader_details { f.add_in_group(Fid::GReader, Fid::ReaderDetails); }
            f.add_in_group(Fid::GReader, Fid::Reader);
        }
        if assistant {
            f.add_in_group(Fid::GAssistant, Fid::Assistant);
            for setting in assistant_settings { f.add_in(Fid::AssistantSettingsCard, Fid::AssistantSetting(setting)); }
        }
        // the composer takes the list's and the reader's place
        for p in comp { f.add_in_group(Fid::GReader, Fid::Comp(p)); }
        if settings_on { f.add_in_group(Fid::GReader, Fid::Settings); }
        if tools { f.add_in_group(Fid::GReader, Fid::PageTools); }
        if files_on { f.add_in_group(Fid::GReader, Fid::Files); }
        if files_side && !contacts_on && !cal_on && !admin_view { f.add_in_group(Fid::GSide, Fid::FilesSide); }
        if admin_view { f.add_in_group(Fid::GReader, Fid::Admin); }
        if admin_view && !folded { f.add_in_group(Fid::GSide, Fid::AdminSide); }
        if contacts_on { f.add_in_group(Fid::GReader, Fid::Contacts); }
        if contacts_on && !folded { f.add_in_group(Fid::GSide, Fid::ContactsSide); }
        if cal_on { f.add_in_group(Fid::GReader, Fid::Calendar); }
        if self.fm.transfer.as_ref().is_some_and(|job| job.cancellable()) { f.add_in_group(Fid::GReader, Fid::TransferCancel); }
        let writing = self.composer.as_ref().and_then(|c| c.writing.as_ref()).filter(|_| self.view == RailItem::Mail);
        if let Some(popup) = writing {
            let mut stops = popup.stops().peekable();
            if stops.peek().is_none() { f.add_in(Fid::WritingCard, Fid::Writing(popup.focus())); }
            for stop in stops { f.add_in(Fid::WritingCard, Fid::Writing(stop)); }
        }
        f.end_frame();
        if let Some(popup) = writing { f.focus(Fid::Writing(popup.focus())); }
    }

    /// Where the focus ring of `id` goes.
    fn focus_rect(&self, cx: &Cx<'_, Msg>, id: Fid) -> Option<Rect> {
        let f = self.frame(cx);
        match id {
            Fid::Rail(i) => self.rail_items(f.rail).into_iter().find(|(x, _)| *x == i).map(|(_, r)| r),
            Fid::Head => Some(self.side_parts(f.side).head),
            Fid::Comp(p) => self.composer.as_ref().and_then(|k| k.rect(p)),
            Fid::Compose if self.folded() => Some(layout::strip_parts(f.side, &self.m).compose),
            Fid::Compose => Some(self.side_parts(f.side).compose),
            Fid::Fold if self.folded() => Some(layout::strip_parts(f.side, &self.m).unfold),
            Fid::Fold => Some(self.side_parts(f.side).fold),
            Fid::Tree if self.folded() => {
                let s = layout::strip_parts(f.side, &self.m);
                let i = self.tree.strip().iter().position(|key| self.tree.strip_selected(key))?;
                rp::clip_to_view(self.strip_rect(s.items, i)?, s.items)
            }
            Fid::Tree => {
                let area = self.side_parts(f.side).tree;
                let i = self.tree.outline.selected_index()?;
                let r = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i)?;
                Some(row_box(r, &self.m))
            }
            // the list's ring is the cursor row's own (drawn with the rows)
            Fid::List if self.mlist.sel.cursor().is_some() => None,
            Fid::List => Some(f.list.inset(4.0)),
            Fid::Reader => Some(f.reader.inset(4.0)),
            Fid::AssistantDrawer => self.reader_drawer_bar(&f).map(rp::assistant_drawer_rect),
            Fid::ReaderTool(t) => self.reader.tool_in_view(t, self.reader_tool_pane(&f)),
            Fid::ReaderDetails => self.reader.part_rect(rp::Part::Details),
            Fid::ListHead(p) => self.head_rect(p),
            Fid::EmptyAction => self.empty_btn,
            Fid::PageTools => self.page_tool().map(|t| t.2),
            // the form's fields and buttons draw their own focus
            _ => None,
        }
    }

    fn draw_title(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(f.title, pal.title);
        self.search.set_placeholder(self.search_hint());
        #[cfg(target_os = "macos")]
        let inset = crate::platform::macos::title_inset(cx.window(), &self.windowed_title_inset);
        #[cfg(not(target_os = "macos"))]
        let inset = 0.0;
        p.icon(icons::MAIL, m.mark_icon, inset + 22.0, f.title.cy(), pal.accent);
        p.text(Face::Semibold, m.mark_text, inset + 38.0, f.title.cy(), "mdmail", pal.text, m.mark_w - 44.0);
        if let Some(r) = f.search {
            let look = field::Look {
                // a background (automation) window never has the keyboard but is drawn as if it had
                focused: self.focus.is_focused(Fid::Search) && (cx.focused() || self.background),
                hovered_clear: self.over_clear,
                pressed_clear: self.search.clear_held(),
                high_contrast: cx.high_contrast(),
                ..field::Look::default()
            };
            super::fieldstyle::draw_blinking(p, &pal, r, &mut self.search, look, self.focus.ring_visible(Fid::Search));
            // the "/" that puts the keyboard here, while the field is empty and not in use
            if self.search.text().is_empty() && !look.focused {
                let k = Rect::new(r.right() - 30.0, r.y + 6.0, 20.0, r.h - 12.0);
                p.frame(k, tk::RADIUS_SM, pal.bar, pal.line);
                p.text_center(Face::Ui, m.text_small, k, "/", pal.muted);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let w = f.title.w;
            let maximized = cx.maximized();
            for (n, b) in [(0, WinButton::Close), (1, WinButton::Max), (2, WinButton::Min)] {
                let t = Target::Caption(b);
                let r = layout::caption(w, n);
                kit::animate(p, target_key(t), r, self.target_ix(t), |p, h, pr| chrome::draw_win_button(p, &pal, b, r, maximized, h, pr));
            }
            // snap layouts over the maximize button, less the resize band at the top
            let mut max = layout::caption(w, 1);
            if !cx.maximized() { max.y += mdshared_ui::window::EDGE; max.h -= mdshared_ui::window::EDGE; }
            cx.set_maximize_button(Some(max));
        }
    }

    fn button_fill(&self, p: &mut Painter, r: Rect, t: Target, on: bool) {
        let pal = self.col.pal;
        if on {
            p.rbox(r, self.m.radius, pal.on);
        } else {
            kit::fill(p, target_key(t), r, self.m.radius, pal.hover, pal.press, self.target_ix(t));
        }
    }

    /// The pointer's state on target `t`, for the kit: hovered, and pressed while a press that
    /// began on it is held over it.
    fn target_ix(&self, t: Target) -> kit::Ix { kit::Ix::of(self.hover == Some(t), self.pressed == Some(t)) }

    /// A count pill at the top right of a square button.
    /// The kit's `.badge`: 18 high, 11 px semibold, 5 of padding, a pill in the accent (`strong`) or
    /// the hover fill and muted text (`.quiet`); on the rail 2 under the button's top and 1 inside
    /// its right edge, on the folded strip 1 under and 2 outside it.
    fn small_badge(&self, p: &mut Painter, btn: Rect, n: i64, strong: bool, strip: bool) {
        if n <= 0 { return; }
        let text = if n > 999 { "999+".to_string() } else { n.to_string() };
        let w = (p.measure(Face::Semibold, tk::TEXT_LABEL, &text) + 10.0).max(self.m.badge_h);
        let (dy, right) = if strip { (1.0, btn.right() + 2.0) } else { (2.0, btn.right() - 1.0) };
        let r = Rect::new(right - w, btn.y + dy, w, self.m.badge_h);
        let pal = self.col.pal;
        if strong {
            p.rbox(r, r.h / 2.0, pal.accent);
            p.text_center(Face::Semibold, tk::TEXT_LABEL, r, &text, pal.on_accent);
        } else {
            p.rbox(r, r.h / 2.0, pal.hover);
            p.text_center(Face::Semibold, tk::TEXT_LABEL, r, &text, pal.muted);
        }
    }

    /// Where the folded strip's button `i` is (its group breaks counted).
    fn strip_rect(&self, items: Rect, i: usize) -> Option<Rect> {
        let entries = self.tree.strip_entries();
        let (breaks, _) = entries.get(i)?;
        Some(self.scrolled_strip_rect(items, i, *breaks, self.strip_scroll.min(self.strip_limit(items, &entries))))
    }

    fn scrolled_strip_rect(&self, items: Rect, i: usize, breaks: usize, scroll: f32) -> Rect {
        let mut rect = layout::strip_item(items, &self.m, i, breaks);
        rect.y -= scroll;
        rect
    }

    fn strip_scroll_limit(&self, items: Rect) -> f32 {
        self.strip_limit(items, &self.tree.strip_entries())
    }

    fn strip_limit(&self, items: Rect, entries: &[(usize, Key)]) -> f32 {
        let Some((breaks, _)) = entries.last() else { return 0.0 };
        (layout::strip_item(items, &self.m, entries.len() - 1, *breaks).bottom() - items.bottom()).max(0.0)
    }

    fn strip_at(&self, items: Rect, x: f32, y: f32) -> Option<usize> {
        if !items.contains(x, y) { return None; }
        let entries = self.tree.strip_entries();
        let scroll = self.strip_scroll.min(self.strip_limit(items, &entries));
        entries.iter().enumerate().position(|(i, (breaks, _))| self.scrolled_strip_rect(items, i, *breaks, scroll).contains(x, y))
    }

    fn scroll_strip(&mut self, dy: f32, items: Rect) {
        let max = self.strip_scroll_limit(items);
        self.strip_scroll = (self.strip_scroll.min(max) - dy).clamp(0.0, max);
    }

    fn reveal_strip_selection(&mut self, side: Rect) {
        let items = layout::strip_parts(side, &self.m).items;
        let Some(i) = self.tree.strip().iter().position(|key| self.tree.strip_selected(key)) else { return };
        let Some(rect) = self.strip_rect(items, i) else { return };
        let dy = if rect.y < items.y { items.y - rect.y } else { (items.bottom() - rect.bottom()).min(0.0) };
        self.scroll_strip(dy, items);
    }

    fn avatar(&self, p: &mut Painter, r: Rect, name: &str) {
        // the kit's .av: a rounded square (radius 23%), as the list's tiles
        mlist::draw_tile(p, &self.col, r, name, &initials(name));
    }

    fn rail_items(&self, rail: Rect) -> Vec<(RailItem, Rect)> {
        layout::rail_items(rail, &self.m, self.admin_on(), self.assistant_rail_on())
    }

    fn draw_rail(&mut self, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(f.rail, pal.title);
        let inbox_unread = self.accounts.get(self.active).map(|a| a.unread).unwrap_or(0);
        for (it, r) in self.rail_items(f.rail) {
            let t = Target::Rail(it);
            if it == RailItem::Account {
                self.button_fill(p, r, t, false);
                let name = self.accounts.get(self.active).map(|a| a.name.clone()).unwrap_or_default();
                let a = Rect::new(r.cx() - m.rail_avatar / 2.0, r.cy() - m.rail_avatar / 2.0, m.rail_avatar, m.rail_avatar);
                if name.is_empty() { p.icon(it.icon(), m.rail_icon, r.cx(), r.cy(), pal.text); } else { self.avatar(p, a, &name); }
                continue;
            }
            let on = it == self.view && (it.is_view() || it == RailItem::Settings)
                || it == RailItem::Assistant && self.ai_rail_active(f);
            // the kit's .rail-btn: the hover fill, none for a press (`.rail-btn:hover` only)
            if on { self.button_fill(p, r, t, true); } else { kit::nav_fill(p, &pal, target_key(t), r, self.m.radius, self.hover == Some(t)); }
            if on {
                // the kit's .rail-btn.on::before: inside the button's left edge, 12 from its ends
                p.rbox(Rect::new(r.x, r.y + 12.0, m.mark_bar_w, r.h - 24.0), tk::RADIUS_BAR, pal.accent);
            }
            // muted, the selected one in the text colour (the kit's .rail-btn, .rail-btn.on)
            p.icon(it.icon(), m.rail_icon, r.cx(), r.cy(), if on { pal.text } else { pal.muted });
            if it == RailItem::Mail {
                self.small_badge(p, r, inbox_unread, true, false);
                if self.compact_composer(f.title.w) {
                    p.icon(icons::DOWN, 9.0, r.cx(), r.bottom() - 6.0, pal.accent);
                }
            }
            // the kit's .rail-btn .dot: 7 px in the accent, ringed with the title colour, 9 in from the corner
            if (it == RailItem::Notifications && self.bell_unread() > 0)
                || (it == RailItem::Assistant && self.ai_rail_dot(f)) {
                let c = (r.right() - 9.0 - 3.5, r.y + 9.0 + 3.5);
                p.rbox(Rect::new(c.0 - 5.5, c.1 - 5.5, 11.0, 11.0), tk::RADIUS_DOT_LG, pal.title);
                p.rbox(Rect::new(c.0 - 3.5, c.1 - 3.5, 7.0, 7.0), tk::RADIUS_DOT, pal.accent);
            }
        }
    }

    /// The open view draws its own sidebar with its page.
    fn page_draws_side(&self) -> bool {
        self.contacts_owns_side() || (self.view == RailItem::Files && self.files.page.is_some()) || self.cal_on() || self.admin_view()
    }

    /// The view's page draws its own sidebar (Files, Calendar, Admin, Settings; Contacts through
    /// `contacts_side_drawn`): Mail's strip buttons are not drawn, so they are not hit either.
    fn own_side_drawn(&self) -> bool {
        (self.page_draws_side() || (self.view == RailItem::Settings && self.settings_page.is_some())) && !self.signed_out()
    }

    fn draw_sidebar(&mut self, anim: &mut mdshared_ui::anim::Animator, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(f.side, pal.title);
        self.tree_bar_at = None;
        if !self.has_folders() { return; }
        if self.settings_side() { return self.draw_settings_list(p, f, anim); }
        if self.contacts_side_drawn(p, f) { return; }
        // the Files view draws its own sidebar with its page (folded: only the unfold button)
        if self.own_side_drawn() {
            if !self.folded() { return; }
            let s = layout::strip_parts(f.side, &m);
            self.button_fill(p, s.unfold, Target::Fold, false);
            p.icon_rotated(icons::CHEV_DOUBLE, m.icon, s.unfold.cx(), s.unfold.cy(), 180.0, if self.hover == Some(Target::Fold) { pal.text } else { pal.muted });
            return;
        }
        if self.folded() { return self.draw_strip(anim, p, f); }
        let s = self.side_parts(f.side);
        // the account head (when on)
        if self.show_head { self.button_fill(p, s.head, Target::Head, self.menu.is_some()); }
        if let Some(a) = self.accounts.get(self.active).cloned().filter(|_| self.show_head) {
            let av = Rect::new(s.head.x + 8.0, s.head.cy() - m.head_avatar / 2.0, m.head_avatar, m.head_avatar);
            self.avatar(p, av, &a.name);
            let tx = av.right() + 10.0;
            let tw = s.head.right() - 28.0 - tx;
            // The account name and address share a 1.25 line height (kit.css .acct-head).
            p.text(Face::Semibold, m.text, tx, s.head.cy() - m.text_small * 0.625, &a.name, pal.text, tw);
            p.text(Face::Ui, m.text_small, tx, s.head.cy() + m.text * 0.625, &a.email, pal.muted, tw);
            p.icon(glyph::DOWN, 12.0, s.head.right() - 14.0, s.head.cy(), pal.muted);
        }
        self.draw_compose(p, s.compose, false);
        // the tree
        let area = s.tree;
        let clip = p.clip(area);
        let rows = self.tree.outline.rows(m.row_pitch, area.h, self.tree_scroll);
        let visible: Vec<_> = self.tree.outline.visible().to_vec();
        for i in rows.visible() {
            let Some(row) = visible.get(i) else { continue };
            let Some(r) = self.tree.outline.rect(area, m.row_pitch, self.tree_scroll, i) else { continue };
            let b = row_box(r, &m);
            // a favourite's row is lit with its folder's
            let selected = self.tree.outline.selected() == Some(&row.id)
                || matches!(&row.id, Key::Favourite(id) if self.open.as_deref() == Some(id.as_str()) && self.searching.is_none());
            let hot = self.hover == Some(Target::TreeRow(i));
            let rk = kit::key(("tree-row", format!("{:?}", row.id)));
            if matches!(row.id, Key::Account | Key::Section(_)) {
                // the kit's .exp-head:hover and .acct-row:hover: the hover fill, radius 6, no press fill
                kit::nav_fill(p, &pal, rk, b, 6.0, hot);
                if self.tree.ctx() == Some(&row.id) { ctxtarget::mark(p, &pal, b, 6.0); }
            } else {
                kit::row_fill(p, &pal, rk, b, selected, kit::Ix::of(hot, self.pressed == Some(Target::TreeRow(i))));
                // the row a right-click or Shift+F10 menu is open for
                if self.tree.ctx() == Some(&row.id) { ctxtarget::mark(p, &pal, b, 6.0); }
            }
            if i > 0 && combined_row(&visible[i - 1]) && !combined_row(row) {
                p.fill(Rect::new(b.x + 10.0, b.y - 1.0, (b.w - 20.0).max(0.0), 1.0), pal.line);
            }
            // carried mail over it: the drop target lights up (the toolkit's fade)
            let lit = mdshared_ui::dnd::lit(anim, format!("drop:{:?}", row.id).as_str(), self.drop_lit(&row.id));
            self.draw_folder_drop(p, &row.id, b, row.depth);
            if lit > 0.0 {
                mdshared_ui::dnd::draw_lit(p, &pal, b, lit);
                // The drop mark has no label.
                p.rbox_a(Rect::new(b.x + 1.0, b.y + 6.0, 3.0, b.h - 12.0), tk::RADIUS_BAR, pal.accent, lit.min(1.0));
            }
            let x = b.x + row.depth as f32 * m.indent;
            // the top-level system folders (Inbox, Starred, Drafts...) have no chevron gutter, as
            // the mockups: their icons line up, and one with subfolders has its chevron at the
            // row's end instead, left of the count
            let top = top_system(row);
            let combined = combined_row(row);
            // the tags: the mockups' flat list (dot at 18) unless nestedTags, when they take the
            // folder rows' gutter and indent (a tag can hold tags)
            let flat_tag = matches!(row.id, Key::Tag(_) | Key::TagGroup(_)) && !self.tree.tags_nested();
            let tail = if top && row.has_children { m.chevron + 10.0 } else { 0.0 };
            // the kit's .row: 10 of padding, a 12 px chevron, 10 gap, the 16 px icon, 10 gap, the
            // text; a row below a section (depth 1) has its chevron centre at 16 and its icon
            // centre at 40, each level 18 further; a top system folder's icon centre is at 18
            let chev_cx = if top { tail_chevron(b, &m).cx() } else { b.x + 16.0 + (row.depth.max(1) - 1) as f32 * m.indent };
            let id = format!("tree:{:?}", row.id);
            if row.has_children {
                glyph::draw_disclosure_animated(p, anim, id.as_str(), chev_cx, b.cy(), m.chevron, row.expanded, pal.muted);
            }
            let icon_cx = if top || combined || flat_tag { b.x + 18.0 } else { b.x + 40.0 + (row.depth.max(1) - 1) as f32 * m.indent };
            let text_x = icon_cx + 18.0;
            match &row.id {
                Key::Account => {
                    if let Some((name, email)) = self.tree.account() {
                        let (name, email) = (name.to_string(), email.to_string());
                        let av = Rect::new(b.x + 10.0, b.cy() - 10.0, 20.0, 20.0);
                        self.avatar(p, av, &name);
                        let tx = av.right() + 8.0;
                        let tw = (b.right() - 26.0 - tx).max(0.0);
                        p.text(Face::Semibold, m.text, tx, b.cy() - 1.0, &email, pal.text, tw);
                        p.icon(glyph::DOWN, 12.0, b.right() - 16.0, b.cy(), pal.muted);
                    }
                }
                Key::Section(sec) => {
                    p.text(Face::Semibold, m.text_secondary, b.x + 30.0, b.cy() - 1.0, self.tree.section_label(*sec), pal.muted, b.right() - x - 34.0);
                }
                // a level with no tag of its own: the name over the tags under it, no dot
                Key::TagGroup(_) => {
                    p.text(Face::Ui, m.text, text_x, b.cy() - 1.0, &self.tree.label(&row.id), pal.text, b.right() - text_x - 6.0);
                }
                Key::Tag(t) => {
                    let c = self.tree.tag(t).map(|t| rgb_of(t.color)).unwrap_or(pal.muted);
                    p.rbox(Rect::new(icon_cx - 4.0, b.cy() - 4.0, 8.0, 8.0), tk::RADIUS_SM, c);
                    p.text(Face::Ui, m.text, text_x, b.cy() - 1.0, &self.tree.label(&row.id), pal.text, b.right() - text_x - 6.0);
                }
                Key::Folder(fid) | Key::Favourite(fid) => {
                    let folder = self.tree.folder(fid).cloned().unwrap_or_default();
                    let dim_nodrop = self.fm.drag.is_dragging() && combined;
                    let dim = |c: Rgb| if dim_nodrop { mix(c, pal.title, 0.55) } else { c };
                    // muted, the selected row's in the text colour (the kit's .row > .ic, .row.on > .ic)
                    let icon_ink = dim(if folder.muted { pal.faint } else if selected { pal.text } else { pal.muted });
                    draw_sidebar_folder_icon(p, fid, &folder.icon, m.icon, icon_cx, b.cy(), icon_ink);
                    let unread = self.tree.unread(&row.id);
                    let count = if !row.expanded && row.has_children && unread > folder.unread as i64 { unread.to_string() } else { folder.count.clone() };
                    let cw = if count.is_empty() { 0.0 } else { p.measure(Face::Semibold, m.text_small, &count) + 8.0 };
                    let inbox = mail::mailbox_role(fid) == "inbox";
                    // the mockups' names are regular, only an unread Inbox's count is semibold
                    let face = Face::Ui;
                    let label = self.tree.sidebar_label(&row.id);
                    let text_ink = dim(if folder.muted { pal.muted } else { pal.text });
                    p.text(face, m.text, text_x, b.cy() - 1.0, &label, text_ink, b.right() - tail - text_x - cw - 6.0);
                    if !count.is_empty() {
                        // the mockups: the count is muted, but an unread Inbox's is the accent
                        let (face, c) = if unread > 0 && inbox { (Face::Semibold, pal.accent) } else { (Face::Ui, pal.muted) };
                        p.text_right(face, m.text_small, b.right() - tail - 10.0, b.cy() - 1.0, &count, dim(c));
                    }
                }
            }
        }
        p.restore(clip);
        // a thin bar while the tree is longer than its area (a wide one under the pointer)
        self.tree_bar_at = Some(area);
        let near = area.contains(self.content_pointer().0, self.content_pointer().1);
        self.tree_bar.draw(p, &pal, self.tree_extent(area), near);
        // the fold button on its own row, then the storage meter at the foot
        self.button_fill(p, s.fold, Target::Fold, false);
        p.icon(icons::CHEV_DOUBLE, m.icon, s.fold.cx(), s.fold.cy(), if self.hover == Some(Target::Fold) { pal.text } else { pal.muted });
        if let Some(meter) = s.meter {
            let (text, frac) = crate::glance::quota_meter(self.storage);
            let bar = layout::meter_bar(meter);
            let ty = bar.y - 6.0 - 9.0;
            p.text(Face::Ui, tk::TEXT_SMALL, meter.x, ty, "Storage", pal.muted, 60.0);
            p.text_right(Face::Ui, tk::TEXT_SMALL, meter.right(), ty, &text, pal.muted);
            if frac >= 0.0 {
                p.rbox(bar, tk::RADIUS_TRACK, mix(pal.line, pal.text, 0.18));
                if frac > 0.0 { p.rbox(Rect::new(bar.x, bar.y, (bar.w * frac).max(4.0), bar.h), tk::RADIUS_TRACK, pal.accent); }
            }
        }
    }

    fn draw_compose(&self, p: &mut Painter, r: Rect, icon_only: bool) {
        let pal = self.col.pal;
        // the kit's .btn.accent: --accent-hover is 10% of the popup colour over the accent, --accent-press 20%
        let fill = kit::tint(target_key(Target::Compose), r, pal.accent, mix(pal.accent, pal.popup, 0.10), mix(pal.accent, pal.popup, 0.20), self.target_ix(Target::Compose));
        p.rbox(r, self.m.radius, fill);
        if icon_only {
            p.icon(icons::EDIT, self.m.icon, r.cx(), r.cy(), pal.on_accent);
        } else {
            p.icon(icons::EDIT, self.m.icon, r.x + 20.0, r.cy(), pal.on_accent);
            p.text(Face::Semibold, self.m.text, r.x + 36.0, r.cy() - 1.0, "Compose", pal.on_accent, r.w - 40.0);
        }
    }

    fn draw_strip(&mut self, anim: &mut mdshared_ui::anim::Animator, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        let s = layout::strip_parts(f.side, &m);
        self.draw_compose(p, s.compose, true);
        let strip = self.tree.strip_entries();
        let scroll = self.strip_scroll.min(self.strip_limit(s.items, &strip));
        let clip = p.clip(s.items);
        for (i, (breaks, k)) in strip.iter().enumerate() {
            let r = self.scrolled_strip_rect(s.items, i, *breaks, scroll);
            if r.y > s.items.bottom() { break; }
            if r.bottom() <= s.items.y { continue; }
            if i > 0 && *breaks > strip[i - 1].0 {
                // the group break: a 28 px line, 7 above the button (the kit's .hr, margin 6)
                p.fill(Rect::new(s.items.cx() - 14.0, r.y - 7.0, 28.0, 1.0), pal.line);
            }
            let selected = self.tree.strip_selected(k);
            self.button_fill(p, r, Target::Strip(i), selected);
            if self.tree.ctx() == Some(k) { ctxtarget::mark(p, &self.col.pal, r, 6.0); }
            // carried mail over it: the drop target lights up, as in the tree
            let lit = mdshared_ui::dnd::lit(anim, format!("drop-strip:{k:?}").as_str(), self.drop_lit(k));
            if lit > 0.0 { mdshared_ui::dnd::draw_lit(p, &pal, r, lit); }
            if selected {
                p.rbox(Rect::new(r.x, r.y + 7.0, m.mark_bar_w, r.h - 14.0), tk::RADIUS_BAR, pal.accent);
            }
            match k {
                Key::Tag(t) => {
                    let c = self.tree.tag(t).map(|t| rgb_of(t.color)).unwrap_or(pal.muted);
                    p.rbox(Rect::new(r.cx() - 4.0, r.cy() - 4.0, 8.0, 8.0), tk::RADIUS_SM, c);
                }
                Key::Folder(id) => {
                    let folder = self.tree.folder(id).cloned().unwrap_or_default();
                    let dim_nodrop = self.fm.drag.is_dragging() && crate::unified::is_folder(id);
                    let ink = if selected { pal.text } else { pal.muted };
                    let ink = if dim_nodrop { mix(ink, pal.title, 0.55) } else { ink };
                    draw_sidebar_folder_icon(p, id, &folder.icon, m.icon, r.cx(), r.cy(), ink);
                    let inbox = mail::mailbox_role(id) == "inbox";
                    self.small_badge(p, r, self.tree.unread(k), inbox, true);
                }
                Key::Account | Key::Section(_) | Key::Favourite(_) => {}
                Key::TagGroup(_) => {}
            }
        }
        p.restore(clip);
        self.button_fill(p, s.unfold, Target::Fold, false);
        p.icon_rotated(icons::CHEV_DOUBLE, m.icon, s.unfold.cx(), s.unfold.cy(), 180.0, if self.hover == Some(Target::Fold) { pal.text } else { pal.muted });
    }

    /// The content's border (the kit's `.content`): a 1 px line along its top and, with the split
    /// line at its left, a corner of radius 8 (`--radius-card`) where they meet. The kit clips the
    /// content to that corner (`overflow: hidden`): what the content drew in the corner's outside
    /// (a head's fill, a hover, the selection bar) is covered with the title colour here, and the
    /// inside is left as the content drew it.
    fn draw_content_edge(&self, p: &mut Painter, f: &Frame) {
        use mdshared_ui::gfx::Path;
        let pal = self.col.pal;
        let (x, y) = (f.content.x - layout::SPLIT, f.content.y - layout::CONTENT_TOP);
        let r = 8.0;
        p.fill(Rect::new(x + r, y, (f.content.right() - x - r).max(0.0), 1.0), pal.line);
        let clip = p.clip(Rect::new(x, y, r + 1.0, r + 1.0));
        p.fill_path(&Path::svg(&format!("M{x} {y}H{}A{r} {r} 0 0 0 {x} {}Z", x + r, y + r)), pal.title, 1.0);
        let m = r - 0.5;
        p.stroke_path(&Path::svg(&format!("M{} {}A{m} {m} 0 0 0 {} {}", x + r, y + 0.5, x + 0.5, y + r)), 1.0, pal.line, 1.0);
        p.restore(clip);
    }

    fn draw_content(&mut self, p: &mut Painter, f: &Frame, damage: Rect, focused: bool, hc: bool, anim: &mut mdshared_ui::anim::Animator, now: Instant) {
        let pal = self.col.pal;
        let m = self.m;
        // click areas of the mail view are drawn again by it, or gone
        self.empty_btn = None;
        self.retry_btns.clear();
        if !self.list_shown() || self.conn_pane() { self.mlist.clear_action_paint(); }
        p.fill(f.content, pal.page);
        let centre = |p: &mut Painter, r: Rect, lines: &[(&str, Face, Rgb)]| {
            let mut y = r.cy() - (lines.len() as f32 - 1.0) * 11.0;
            for (t, face, c) in lines {
                p.text_center(*face, m.text, Rect::new(r.x + 12.0, y - 10.0, (r.w - 24.0).max(0.0), 20.0), t, *c);
                y += 22.0;
            }
        };
        if let Session::Restoring = &self.session {
            return centre(p, f.content, &[("Signing in\u{2026}", Face::Ui, pal.muted)]);
        }
        if self.view == RailItem::Settings && self.settings_page.is_some() { return self.draw_settings(p, f, anim); }
        if self.admin_view() { return self.draw_admin(p, f, focused); }
        if self.view == RailItem::Files && self.files.page.is_some() { return self.draw_files(p, f, focused); }
        if self.cal_on() { return self.draw_calendar(p, f, focused); }
        if self.view == RailItem::Contacts && self.contacts.page.is_some() { return self.draw_contacts(p, f, focused); }
        if self.view != RailItem::Mail {
            let title = self.view.label().to_string();
            return centre(p, f.content, &[(&title, Face::Semibold, pal.muted)]);
        }
        // the composer's caret shows in the automation's background window too (as the search
        // box's does), for its shots; the pages keep the window's own focus
        if self.composer_in_main() {
            let area = self.comp_area(f);
            self.comp_caret = self.draw_composer(p, area, focused || self.background, hc, self.compact_composer(f.title.w));
        }
        if self.composer_in_main() && self.files.picker.is_some() { self.draw_files_picker(p, f, focused); }
        // a failed load with no rows to show: the bar and the error pane, never an empty state
        if self.conn_pane() { return self.draw_conn_pane(p, f); }
        let (client, owner) = match &self.session {
            Session::Live { client, .. } => (Some(client.clone()), client.state_key()),
            Session::Demo { account } => (None, format!("demo:{account}")),
            _ => (None, String::new()),
        };
        let senders = super::senders::Look {
            access: crate::avatars::Access::read(),
            client,
            scope: crate::avatars::account_scope(&owner),
            // The sign-out worker wipes this login's pictures while the old pane may still paint.
            pictures: !self.signing_out,
            junk_folder: self.searching.is_none() && self.open.as_deref().is_some_and(|id| mail::mailbox_role(id) == "junk"),
            contacts_loading: self.contacts.sender_photos_loading(),
            high_contrast: hc,
        };
        senders.access.update();
        if self.list_shown() && meets(damage, f.list) {
            crate::avatars::paint(crate::avatars::Surface::List, || self.draw_list_pane(p, f, &senders, now, anim.animates()));
        }
        if self.reader_shown() && meets(damage, f.reader) && self.forced == states::Forced::Loading {
            crate::avatars::clear_surface(crate::avatars::Surface::Reader);
            p.fill(f.reader, pal.page);
            states::reader_skeleton(p, &pal, f.reader);
        } else if self.reader_shown() && (meets(damage, f.reader) || self.reader_drawer_bar(f).is_some_and(|bar| meets(damage, bar))) {
            let (px, py) = self.content_pointer();
            let open_ids: Vec<String> = self.command_reader_id().map(String::from).into_iter().collect();
            let look = rp::Look {
                toolbar: self.reader_toolbar(),
                assistant_bar: self.reader_drawer_bar(f),
                back: self.reading,
                focused: self.focus.is_focused(Fid::Reader) && focused,
                pointer_in: f.reader.contains(px, py),
                high_contrast: hc,
                labels: settings::bool_pref("showToolbarLabels", true),
                quick_reply: settings::bool_pref("quickReplyEnabled", true),
                blocked_tools: if self.searching.is_some() {
                    [Tool::Archive, Tool::Delete].into_iter().filter(|&tool| self.shared_tool_error(tool).is_some()).collect()
                } else { Vec::new() },
                selection_actions: if matches!(self.reader.shown, rp::Shown::Many(_)) {
                    self.selection_summary_actions(&self.targets(true))
                } else { [("", false); 5] },
                // Not spam in Junk (`window/reading.rs` names the key and the menus the same way)
                not_spam: self.acting_role(&open_ids) == "junk",
                idle: self.reader_idle(),
                scope: self.reader_scope_label(),
            };
            self.reader.me_name = self.accounts.get(self.active).map(|a| a.name.clone()).unwrap_or_default();
            // the Archive button is Move to Inbox in Archive and Restore in Trash
            rp::set_archive_as(self.scope_archive_label());
            self.reader.hover = match self.hover { Some(Target::Tool(t)) => Some(t), _ => None };
            self.reader.hover_part = match self.hover { Some(Target::Part(p)) => Some(p), _ => None };
            if self.forced == states::Forced::Empty { self.reader.clear(0); }
            // how far each card of a conversation is open (`window/thread_web.rs`)
            // a keyboard ring shows: it is newer than any press in a card's text, which is no longer
            // the keyboard menu's target (`Reader::text_card`)
            if self.reader.kb_focus { self.reader.bump_gesture(); }
            // the keyboard left the reader: the ring goes (the action keys are the open message's)
            if !self.focus.is_focused(Fid::Reader) { self.reader.kb_focus = false; }
            self.conv_motion(anim);
            crate::avatars::paint(crate::avatars::Surface::Reader, || rp::draw(p, &self.col, &m, f.reader, &mut self.reader, &look, &senders));
            // the window changed size: a ringed card that the new layout put out of view loses
            // the ring (the resolver already refuses it as a target; this takes the mark away)
            if std::mem::take(&mut self.rx.ring_layout_check) && self.reader.kb_focus && !self.reader.ring_in_view() {
                self.reader.kb_focus = false;
                // drawn again: the toolbar's label and the card follow
                post::hop(|_, cx| cx.request_redraw_all());
            }
        }
        if !self.list_only() && !self.comp_full() {
            let hot = matches!(self.hover, Some(Target::ListGrip)) || self.list.dragging();
            splitter::draw(p, &pal, self.list.rects(f.mail_area(), Axis::Horizontal), Axis::Horizontal, hot);
        }
    }

    /// The list pane: its head (the folder's name or the search, the counts), the rows.
    fn draw_list_pane(&mut self, p: &mut Painter, f: &Frame, senders: &super::senders::Look, now: Instant, animate_actions: bool) {
        let pal = self.col.pal;
        let m = self.m;
        let head = Rect::new(f.list.x, f.list.y, f.list.w, m.pane_head);
        p.fill(f.list, pal.page);
        self.draw_list_head(p, head);
        if self.conn_stale() {
            // the rows are the last ones that loaded: the strip says so, with Retry now
            self.draw_stale_strip(p, Rect::new(f.list.x, head.bottom(), f.list.w, 28.0));
        } else if !self.selection_bar() {
            self.draw_chip_row(p, Rect::new(f.list.x, head.bottom(), f.list.w, 20.0));
            self.draw_retention_note(p, Rect::new(f.list.x, head.bottom(), f.list.w, 20.0));
        }
        let notice_h = self.approval_notice_h();
        if notice_h > 0.0 {
            self.draw_approval_notice(p, Rect::new(f.list.x, head.bottom() + self.chip_row_h(), f.list.w, notice_h));
        }
        let body = self.list_body(f);
        let hover = match self.hover { Some(Target::ListRow(r) | Target::RowControl(r, _)) => Some(r), _ => None };
        let button_hot = match self.hover { Some(Target::RowControl(_, action)) => Some(action), _ => None };
        let button_focus = self.focus.is_focused(Fid::RowActions).then(|| self.mlist.sel.cursor()).flatten();
        let (px, py) = self.content_pointer();
        self.mlist.set_avatar(m.list_avatar);
        let avatar_hot = hover.filter(|&r| self.mlist.on_tick(body, r, px, py));
        let blocked_buttons = hover.map(|i| self.row_blocked_buttons(i)).unwrap_or_default();
        let look = mlist::Look {
            hover, pressed: self.pressed == self.hover && hover.is_some(),
            ring: self.focus.is_focused(Fid::List) && self.focus.ring_visible(Fid::List),
            checks: self.fx.row_checks.clone(), avatar_hot, button_hot, button_focus, blocked_buttons,
            live_action_clock: self.rx.row_action_clock.is_none(), animate_actions,
        };
        let pointer_in = body.contains(px, py);
        self.empty_btn = None;
        let (empty, loading) = self.list_flags();
        self.list_bar_at = (!empty && !loading).then_some(body);
        if !empty && !loading { mlist::draw(p, &self.col, &m, body, &mut self.mlist, &look, senders, pointer_in, now); }
        else { self.mlist.clear_action_paint(); }
        // the mockups' loading and empty states (A5): a skeleton of the real rows once the load
        // is due (before that the page stays blank: a fast load never shows one)
        if loading {
            p.fill(body, pal.page);
            if let Some(phase) = self.fx.list_skel {
                skeleton::list(p, &self.col, &m, body, self.mlist.row_h(), m.list_head, &self.fx.list_shape, phase);
            }
        } else if empty {
            let folder = self.list_title();
            let (glyph, heading, text, extra) = if let Some(reason) = mail::list_scope_reason() {
                (icons::SEARCH, "No results", reason, states::Extra::None)
            } else if self.searching.is_some() && mail::showing_unified() {
                (icons::SEARCH, "No results", "Try different words.".into(), states::Extra::None)
            } else if let Some(query) = self.search_text() {
                let parsed = crate::gsearch::parse(query);
                let scoped = parsed.include_trash_and_junk || parsed.mailbox_role.is_some();
                let (icon, label) = if scoped { (icons::CROSS, "Clear filters") } else { (icons::SEARCH, "Include Spam and Trash") };
                let hint = if scoped || !self.result_chips().is_empty() { "Try different words or clear your filters." } else { "Try different words or include Spam and Trash." };
                (icons::SEARCH, "No results", hint.into(), states::Extra::Button { icon, label, key: kit::key("search-empty"), ix: kit::Ix::REST })
            } else if folder == "Inbox" && self.tab == Tab::All {
                let extra = if self.tree.archive_id().is_some() { states::Extra::Button { icon: icons::ARCHIVE, label: "Go to Archive", key: kit::key("mail-empty-archive"), ix: kit::Ix::REST } } else { states::Extra::None };
                (states::CHECK_CIRCLE, "All done", "Nothing left in the Inbox. New mail shows up here.".into(), extra)
            } else {
                let (heading, text) = folder_empty_text(self.tab, &folder);
                (icons::FOLDER, heading, text, states::Extra::None)
            };
            self.empty_btn = states::empty(p, &pal, &m, body, glyph, None, heading, &text, extra);
            if self.list_only() && self.searching.is_none() { return; }
        }
        if self.pane_off {
            // the focus layout's hint, as the mockup has it
            let r = Rect::new(body.x, body.bottom(), body.w, HINT_H);
            p.fill(r, pal.bar);
            p.text_center(Face::Ui, m.text_small, r, "Enter or a double click opens the message full width; Esc goes back to the list.", pal.muted);
        }
    }
}

fn folder_empty_text(tab: Tab, folder: &str) -> (&'static str, String) {
    match tab {
        Tab::Unread => ("No unread messages", "Switch to All to see other messages.".into()),
        Tab::Starred => ("No starred messages", "Switch to All to see other messages.".into()),
        Tab::All => ("Nothing here", format!("{} has no messages.", if folder.is_empty() { "This folder" } else { folder })),
    }
}

#[test]
fn empty_tabs_describe_the_filter_instead_of_the_whole_mailbox() {
    assert_eq!(folder_empty_text(Tab::Unread, "Blue").0, "No unread messages");
    assert_eq!(folder_empty_text(Tab::Starred, "Blue").0, "No starred messages");
    assert_eq!(folder_empty_text(Tab::All, "Blue").1, "Blue has no messages.");
}

fn full_reader_back(view: RailItem, reading: bool, composing: bool) -> bool {
    view == RailItem::Mail && reading && !composing
}

/// Whether Escape closes the message and clears the selection (the help's "Close / Deselect"):
/// in the split layout (`split`: the list and the reader side by side), with a message or a
/// selection in the reader (`open`), the keyboard on the list or the reader, not a held key.
/// Popups, check mode, the status line and the search take Escape before this.
fn split_escape_deselects(focused: Option<Fid>, split: bool, open: bool, repeat: bool) -> bool {
    split && open && !repeat && matches!(focused, Some(Fid::List | Fid::Reader | Fid::ReaderTool(_) | Fid::ReaderDetails))
}

/// Back to the list: Alt+Left, on a Mac Command+[ (Option+Left moves by word there), from the
/// toolkit's table (`keys::for_platform`).
fn reader_back_chord(key: &KeyPress) -> bool {
    let Some(name) = &key.name else { return false };
    // Shift is no part of it (Cmd+Shift+[ is no Back on a Mac)
    !key.mods.shift && mdshared_ui::keys::parse(mdshared_ui::keys::for_platform("Alt+Left")).is_some_and(|c| c.matches(name, key.mods))
}

fn responsive_focus(before: Option<Fid>, reader: bool, back: bool, folded: bool) -> Option<Fid> {
    match before {
        Some(Fid::Reader | Fid::ReaderTool(_) | Fid::ReaderDetails | Fid::AssistantDrawer) if !reader => Some(Fid::List),
        Some(Fid::List | Fid::ListHead(_) | Fid::RowActions | Fid::EmptyAction) if back => Some(Fid::Reader),
        Some(Fid::ReaderTool(Tool::Back)) if !back => Some(Fid::Reader),
        Some(Fid::Head) if folded => Some(Fid::Tree),
        _ => before,
    }
}

/// The animator's policy for the "reduceMotion" setting: "on" moves nothing, "off" moves whatever
/// the system says, anything else follows the system.
fn motion_policy(pref: &str) -> mdshared_ui::anim::Policy {
    use mdshared_ui::anim::Policy;
    match pref { "on" => Policy::Never, "off" => Policy::Always, _ => Policy::System }
}

/// An avatar's letters: the first letters of the first two words ("Robin Ashgrove" -> "RA"),
/// else `app::initials` (two letters of one word, "?" for none).
fn initials(name: &str) -> String {
    app::initials(name)
}

/// A top-level system folder row (Inbox, Starred, Drafts, ...: not under "Folders").
fn top_system(row: &mdshared_ui::outline::Row<Key>) -> bool { row.depth == 0 && matches!(row.id, Key::Folder(_)) }

/// A combined-mailbox row under "Across accounts".
fn combined_row(row: &mdshared_ui::outline::Row<Key>) -> bool {
    matches!(&row.id, Key::Folder(id) if crate::unified::is_folder(id))
}

/// The chevron of a top-level system folder with subfolders: at the row's end (x span of `r`).
fn tail_chevron(r: Rect, m: &Metrics) -> Rect { Rect::new(r.right() - m.chevron - 10.0, r.y, m.chevron + 10.0, r.h) }

/// The drawn row inside a row's pitch: at its top, the pitch's 2 px gap below (the kit's .row margin-bottom).
fn row_box(r: Rect, m: &Metrics) -> Rect {
    Rect::new(r.x, r.y, r.w, m.row_h)
}

fn rgb_of(c: crate::ui_types::Color) -> Rgb { [c.red(), c.green(), c.blue()] }

fn fmt_count(n: usize) -> String { mdshared_app::fmt::count(n as u64) }

/// The pre-composed 16 px glyph of each combined view, including its stacked lower-right mark
/// and Unread dot (shared across sidebar rows, folded strip, and grouped folder menu, SG-6).
pub(super) fn combined_folder_glyph(id: &str) -> &'static str {
    match id {
        crate::unified::FOLDER_ID => icons::COMBINED_INBOX,
        crate::unified::UNREAD_FOLDER => icons::COMBINED_UNREAD,
        crate::unified::STARRED_FOLDER => icons::COMBINED_STAR,
        crate::shared_mail::ALL_MAIL => icons::COMBINED_ALL_MAIL,
        _ => icons::COMBINED_INBOX,
    }
}

fn draw_sidebar_folder_icon(p: &mut Painter, id: &str, code: &str, size: f32, x: f32, y: f32, ink: Rgb) {
    if crate::unified::is_folder(id) {
        p.icon(combined_folder_glyph(id), size, x, y, ink);
    } else {
        p.icon(folder_icon(code), size, x, y, ink);
    }
}

/// The line icon for a folder row's icon (`mail::Folder::icon`, the old Segoe glyph codes).
pub(super) fn folder_icon(code: &str) -> &'static str {
    match code {
        "\u{E715}" => icons::INBOX,
        "\u{E70B}" => icons::DRAFT,
        "\u{E724}" => icons::SENT,
        "\u{E7B8}" => icons::ARCHIVE,
        "\u{E8F8}" => icons::SPAM,
        "\u{E74D}" => icons::DELETE,
        "\u{E787}" => icons::CLOCK,
        "\u{E734}" => icons::STAR,
        "\u{EB51}" => icons::HEART,
        "\u{E8A4}" => mdshared_ui::glyph::BOOKMARK,
        "\u{E8EC}" => icons::TAG,
        "\u{E7C1}" => icons::FLAG,
        "\u{E821}" => icons::BRIEFCASE,
        "\u{E716}" => icons::PEOPLE,
        "\u{EA8F}" => icons::BELL,
        "\u{E945}" => icons::LIGHTNING,
        "\u{E774}" => icons::GLOBE,
        "\u{E72E}" => icons::LOCK,
        "\u{E7B3}" => icons::EYE,
        "\u{E8BD}" => icons::MESSAGE,
        "\u{E119}" => icons::MAIL,
        "\u{E8C3}" => icons::UNREAD,
        _ => icons::FOLDER,
    }
}

/// Connect, load folders and commit credentials on the worker. The UI installs the accepted view.
fn restore_worker(v: Value, source: Option<crate::secrets::Source>, gen: u64, label: Option<String>) {
    let Some((result, v)) = app::restore_connect(v, label.is_some(), source, gen) else { return; };
    let id = crate::oauth::LoginId::from_entry(&v);
    let result = result.and_then(|client| {
        let load = mail::fetch_initial_mailboxes(&client).map_err(app::RestoreFailure::retry)?;
        let session = app::begin_session(client, &id.server, &id.user, crate::security::FormEntry::Nothing, Some(&v), gen)
            .map_err(app::RestoreFailure::retry)?;
        Ok((session, load, crate::oauth::saved_logins()))
    });
    post::hop(move |sh, cx| {
        if !app::is_attempt(gen) { return; }
        let fail = |sh: &mut Shell, cx: &mut Cx<'_, Msg>, failure: app::RestoreFailure| {
            let app::RestoreFailure { message, attention, retry } = failure;
            sh.finish_account_transition();
            if let Some(label) = &label {
                sh.status = says::open_failed(&label, &message);
            } else {
                if retry { app::restore_retry_for(v.clone()); }
                let note = crate::fresh_start::take_notice(&crate::config_dir());
                sh.sign_in_needed(cx, note.map_or_else(|| message.clone(), |note| format!("{message}\n{note}")));
                sh.signin.retry = retry;
            }
            if attention {
                if let Some(account) = sh.accounts.iter_mut().find(|account| account.login == id) { account.needs_attention = true; }
                sh.refresh_account_rows();
            }
            cx.request_redraw_all();
        };
        match result {
            Ok((session, load, saved)) => {
                sh.commit_account_view(cx, session, load, saved);
                if let Some(note) = crate::fresh_start::take_notice(&crate::config_dir()) {
                    if sh.status.is_empty() { sh.status = note.as_info(); }
                    else { sh.status.append(&format!(" {note}")); }
                }
            }
            Err(failure) => fail(sh, cx, failure),
        }
    });
}

impl Shell {
    fn demo_approval_automation(&self) -> bool {
        self.background && matches!(self.session, Session::Demo { .. })
    }

    fn approval_input_time(&self, now: std::time::Instant, native: Option<super::code_dialog::InputTime>) -> Option<super::code_dialog::InputTime> {
        native.or_else(|| self.demo_approval_automation().then(|| super::code_dialog::InputTime::new(now, None)))
    }

    fn hardware_input() -> bool {
        #[cfg(windows)]
        {
            use windows::Win32::UI::Input::{GetCurrentInputMessageSource, INPUT_MESSAGE_SOURCE, IMO_HARDWARE};
            let mut source = INPUT_MESSAGE_SOURCE::default();
            (unsafe { GetCurrentInputMessageSource(&mut source) }).is_ok() && source.originId == IMO_HARDWARE
        }
        #[cfg(not(windows))]
        true
    }
}

impl App for Shell {
    type Message = Msg;

    fn presented(&mut self, cx: &mut Cx<'_, Msg>, report: &mdshared_ui::host::Presented) {
        if report.ok && report.on_screen && self.signed_out() && !self.account_transition_active() {
            if let Some(method) = self.signin.server_presented(report.frame) { self.submit_signin(cx, method); }
        }
        self.ai_frame_presented(cx, report);
        // layers: the pages are sized after the frame that moved their slots is on screen
        #[cfg(any(windows, feature = "servo-reader"))]
        self.layers_presented(cx);
        let Some(dialog) = self.rx.code.as_mut() else { return };
        let pointer = if self.background { Some(self.pointer) }
            else { super::code_dialog::native_pointer(cx.window(), cx.scale()) };
        if dialog.frame_done(report, cx.window(), pointer) { cx.request_redraw_all(); }
    }

    fn accessibility(&mut self, cx: &mut Cx<'_, Msg>, tree: &mut mdshared_ui::a11y::Tree) -> mdshared_ui::a11y::accesskit::NodeId {
        use mdshared_ui::a11y::{self, accesskit::Toggled};
        let root = tree.root();
        if self.account_transition_active() {
            let title = if self.switching { self.switch_text() } else { self.status.text().to_owned() };
            tree.add(root, a11y::window(&title, cx.scale(), Vec::new()));
            return root;
        }
        let mut children = Vec::new();
        let mut focus = root;
        for (fid, label, author) in [
            (Fid::Rail(RailItem::Assistant), RailItem::Assistant.label(), "rail.assistant"),
            (Fid::AssistantDrawer, "Assistant panel", "reader.assistant"),
        ] {
            let Some(r) = self.focus_rect(cx, fid) else { continue };
            let id = a11y::id(author);
            let mut node = a11y::button(label, "", r, self.modal_open() || self.cal_modal());
            node.set_toggled(if self.ai_open_intent() { Toggled::True } else { Toggled::False });
            node.set_keyboard_shortcut(super::tips::ASSISTANT_KEY);
            tree.add(id, node);
            children.push(id);
            if self.focus.is_focused(fid) { focus = id; }
        }
        if let Some((region, actual)) = self.ai_accessibility(cx, tree) {
            children.push(region);
            if let Some(actual) = actual { focus = actual; }
        }
        tree.add(root, a11y::window(cx.title(), cx.scale(), children));
        focus
    }

    fn start(&mut self, cx: &mut Cx<'_, Msg>) {
        #[cfg(windows)]
        self.start_windows_post(cx);
        #[cfg(not(windows))]
        post::attach(cx.proxy());
        crate::avatars::sweep_startup();
        crate::set_dark(self.dark());
        self.sync_light_page();
        self.blink = platform::caret_blink_time();
        // Set NOACTIVATE before restoring a background test window.
        if self.background { self.no_activate(cx); }
        self.restore_window(cx);
        self.responsive = layout::Responsive::at(layout::client_size(cx).0);
        if self.background && crate::automation::enabled() {
            if let Some(path) = std::env::var_os("MDMAIL_STARTUP_SHOT").and_then(|p| super::shot::check(&p.to_string_lossy()).ok()) {
                self.shots.push((path, std::sync::mpsc::channel().0));
            }
        }
        crate::msgload::SHARED.with(|s| *s.borrow_mut() = Some(self.shared.clone()));
        if crate::automation::enabled() { crate::automation::listen(); }
        // mailto: links from later launches come here (`instance`, the single-instance handoff)
        #[cfg(not(unix))]
        crate::instance::listen(|crate::instance::Request::Link(url)| {
            post::hop(move |sh, cx| sh.mailto_arrived(cx, url));
            true
        });
        self.start_desktop();
        self.start_hidden(cx);
        if self.demo {
            self.start_demo(cx);
        } else {
            let prefs = settings::Settings::load();
            crate::settings_sync::init(&prefs.prefs, Box::new(|keys| {
                post::hop(move |shell, cx| {
                    shell.synced_mail_view_settings(cx, &keys);
                    // a pulled "Also group similar emails" regroups the list (and an open group) at
                    // once, as switching it here does; actions go by the rows shown either way
                    if keys.iter().any(|k| k == crate::similar::KEY) { shell.settings_applied(cx, crate::similar::KEY); }
                    shell.cal_sync();
                    if let Some(page) = shell.settings_page.as_mut().filter(|p| matches!(p.tab_id(), crate::settings::page::ACCOUNT | crate::settings::page::BACKUP | crate::settings::page::TROUBLESHOOTING | crate::settings::page::ABOUT)) { page.load(); }
                    cx.request_redraw_all();
                });
            }));
            settings::register_live(Arc::new(std::sync::Mutex::new(prefs)));
            crate::device_sync::init(Box::new(|keys| {
                post::hop(move |shell, cx| {
                    shell.synced_mail_view_settings(cx, &keys);
                    for key in keys {
                        if !all_mail_settings::is_mail_view_setting(&key) && crate::retention::role_of_key(&key).is_none() {
                            shell.settings_applied(cx, &key);
                        }
                    }
                    shell.refresh_assistant_rail(cx);
                    shell.cal_sync();
                    if let Some(page) = shell.settings_page.as_mut().filter(|page| page.tab_id() == crate::settings::page::BACKUP || page.tab_id() == crate::settings::page::AI) { page.load(); }
                    cx.request_redraw_all();
                });
            }));
            if crate::updater::enabled() {
                self.timers.arm(Timer::Updates, cx.now());
                crate::updater::check(false);
            }
            self.start_real(cx);
        }
        // the taskbar button is not there before the window shows: the overlay again after it
        self.timers.arm(Timer::Badge, cx.now());
        self.after(cx);
    }

    fn event(&mut self, cx: &mut Cx<'_, Msg>, event: Event) {
        // the one entry every input passes, before any handler can take it (chords, the palette,
        // popups, menus, fields): a press, a wheel, a key or typed text anywhere is a newer gesture
        // than an earlier press in a card's text (`gesture_input`); a press in a card's text, or a
        // key that changes its selection, stamps itself after this
        if gesture_input(&event) { self.reader.bump_gesture(); }
        // a message waiting for its page (`defer_open`) is the open one before a key acts on it (a
        // press or the wheel acts where it lands: on the message on screen, or the list's row);
        // a key that moves through the list opens the next one instead, and the waiting one,
        // never shown, gives way to it
        if self.opens_pending(&event) && self.view == RailItem::Mail && !self.modal_open() && self.composer.is_none() && !self.account_transition_active()
            && !self.files_has_preview() {
            self.commit_pending_open(cx);
        }
        // a new window size: the ring's card is checked against the next layout
        if matches!(event, Event::Resize { .. } | Event::Scale(_)) { self.rx.ring_layout_check = true; }
        #[cfg(windows)]
        if matches!(event, Event::CloseRequested) && crate::platform::win::take_outbox_wake() {
            // A worker message must still run when the window is hidden or input is blocked.
            if let Some(message) = post::receive() { self.message(cx, message); }
            return;
        }
        if interrupts_assistant_link_check(&event) && self.ai_cancel_link_check() {
            cx.request_redraw_all();
        }
        // The recorder must never see paths dragged in from the desktop.
        match event {
            Event::FilesDropped(drop) => {
                self.files_dropped(cx, file_drop::DropSource::Host, drop.at, drop.paths);
                self.after(cx);
                return;
            }
            Event::FileHovered(_) => { self.file_hover(cx, file_drop::DropSource::Host, true); return; }
            Event::FileHoverCancelled => { self.file_hover(cx, file_drop::DropSource::Host, false); return; }
            Event::FileDropped(_) => return,
            // the host made its layers again (a lost graphics device or rebuild): the pages attach again
            #[cfg(any(windows, feature = "servo-reader"))]
            Event::LayersRebuilt => { self.layers_rebuilt(cx); return; }
            // a screen reader started while the pages are layers: they become windowed (S9)
            #[cfg(windows)]
            Event::Focus(true) => self.layers_screen_reader(cx),
            _ => {}
        }
        if self.editor_write_pending() {
            // Escape calls off an account change waiting on Settings' writes
            let esc = matches!(event, Event::Key(ref key) if !key.repeat && matches!(key.name, Some(KeyName::Escape)));
            if matches!(event, Event::Resize { .. } | Event::Scale(_)) || (esc && self.cancel_settings_wait()) { cx.request_redraw_all(); }
            return;
        }
        if self.account_transition_active() {
            self.ai.native_input.take();
            // no window to click: Escape is the way out of a slow switch
            let form_cancel = self.switching && self.signin.can_cancel() && self.signed_out();
            if form_cancel && self.signin.stops().contains(&signin::Part::ReopenBrowser) {
                use signin::Part;
                match &event {
                    Event::Release { x, y, button: Button::Left } if self.signin.part_at(*x, *y) == Some(Part::ReopenBrowser) => {
                        self.sign_part(cx, Part::ReopenBrowser);
                        return;
                    }
                    Event::Key(key) if key.name == Some(KeyName::Tab) => {
                        self.focus.key_used();
                        self.focus.tab(key.mods.shift);
                        cx.request_redraw_all();
                        return;
                    }
                    Event::Key(key) if !key.repeat && matches!(key.name, Some(KeyName::Enter | KeyName::Space))
                        && self.focus.is_focused(Fid::Sign(Part::ReopenBrowser)) => {
                        self.sign_part(cx, Part::ReopenBrowser);
                        return;
                    }
                    _ => {}
                }
            }
            let cancel = match event {
                Event::Key(ref key) => !key.repeat && (matches!(key.name, Some(KeyName::Escape))
                    || form_cancel && matches!(key.name, Some(KeyName::Enter | KeyName::Space)) && self.focus.focused() == Some(Fid::Sign(signin::Part::Cancel))),
                Event::Release { x, y, button: Button::Left } => form_cancel && self.signin.part_at(x, y) == Some(signin::Part::Cancel),
                Event::Resize { .. } | Event::Scale(_) => { cx.request_redraw_all(); false }
                _ => false,
            };
            if cancel { self.cancel_account_transition(cx); }
            return;
        }
        // input while the pages linger under a closing popup's fade: they take it from now on
        if matches!(event, Event::Press { .. } | Event::Wheel { .. } | Event::Key(_)) && !self.popups().any() && !self.rx.web_cover.is_empty() {
            self.rx.linger_cut = true;
            cx.request_redraw_all();
        }
        let native = self.ai.native_input.take();
        self.ai.input = self.approval_input_time(cx.now(), native);
        if let Event::Action(action) = &event {
            use mdshared_ui::a11y::{self, accesskit::Action};
            if self.ai_access_action(cx, action) { self.after(cx); return; }
            let control = if action.target_node == a11y::id("reader.assistant") && self.reader_drawer_on() {
                Some((Fid::AssistantDrawer, Target::AssistantDrawer))
            } else if action.target_node == a11y::id("rail.assistant") && self.assistant_rail_on() {
                Some((Fid::Rail(RailItem::Assistant), Target::Rail(RailItem::Assistant)))
            } else { None };
            if let Some((fid, target)) = control.filter(|_| !self.modal_open() && !self.cal_modal()) {
                match action.action {
                    Action::Click => self.activate(cx, target),
                    Action::Focus => {
                        self.focus.focus(fid);
                        self.focus.key_used();
                    }
                    _ => return,
                }
                self.after(cx);
                cx.request_redraw_all();
            }
            return;
        }
        if matches!(event, Event::Resize { .. } | Event::Scale(_)) {
            if self.focus.is_focused(Fid::PageTools) && self.tips.restore_tool.is_none() {
                self.tips.restore_tool = self.page_tool().map(|t| t.0);
            }
            // ScaleFactorChanged may still see the old physical client pixels. Coalesce it
            // with the native resize before feeding the new logical width into hysteresis.
            if !layout::defer_dpi_resize(&mut self.timers, matches!(event, Event::Scale(_)), cx.now()) {
                self.resize_layout(cx);
            }
            self.timers.arm(Timer::SaveLayout, cx.now());
            self.ai_hide_unplaced(cx, &self.frame(cx));
        }
        // the keyboard's Menu key is Shift+F10 everywhere (toolkit #192): the list row's, the
        // message body's and a conversation card's menus, a text box's edit menu
        let mut event = menu_key_as_shift_f10(event);
        if super::framerec::recording() { super::framerec::event(&format!("event {event:?}")); }
        if let Event::PointerMove { x, y } = event { self.pointer = (x, y); }
        // Route painted overlays before any page or popup can react to the pointer.
        if let Some(action) = self.overlay_pointer(&event, self.transfer_pointer_rects(cx)) {
            self.tip_hide();
            if matches!(event, Event::Press { .. }) {
                self.go_armed = None;
                self.ai_cancel_press();
            }
            if matches!(event, Event::Press { .. } | Event::Release { .. }) {
                self.pressed = None;
                self.rx.pressed_row = None;
            }
            self.drop_hover(cx);
            cx.request_redraw_all();
            match (action, &event) {
                // Send cancellation through the usual pointer routing so the original control
                // lets go, without offering a click to the overlay or anything beneath it.
                (None, Event::Release { button, .. }) => event = Event::PressLost { button: *button },
                (action, _) => {
                    if let Some(target) = action { self.activate(cx, target); }
                    self.after(cx);
                    return;
                }
            }
        }
        if self.cal_on() {
            if let Event::Press { x, y, .. } = event {
                let f = self.frame(cx);
                let side_x = if self.folded() { f.content.x } else { f.side.x };
                let calendar = Rect::new(side_x, f.content.y, f.content.right() - side_x, f.content.h);
                if !calendar.contains(x, y) && self.cal.page.as_mut().is_some_and(|p| p.close_preview()) {
                    cx.request_redraw_all();
                }
            }
        }
        if let Some(c) = self.composer.as_mut() {
            match &event {
                Event::Key(key) if !key.repeat => c.body_menu_choice_key = None,
                Event::Key(key) if c.body_menu_choice_key.as_ref().is_some_and(|name| key.name.as_ref() == Some(name)) => return,
                Event::Focus(false) => c.body_menu_choice_key = None,
                _ => {}
            }
        }
        if let Some(page) = self.cal.page.as_mut() {
            if let Some(dialog) = page.dlg.as_mut() { dialog.observe_dropdown(&event); }
            if let Some(editor) = page.editor.as_mut() { editor.observe_dropdown(&event); }
            if let Some(panel) = page.task_panel.as_mut() { panel.observe_dropdown(&event); }
        }
        self.settings_dismiss_external_popup(cx, &event);
        if matches!(event, Event::Focus(false)) {
            if !self.conv_seen(cx) { self.rx.cards.clear_read_visibility(); }
            if let Some(composer) = self.composer.as_mut() { composer.seal_body_edit(); }
        }
        if matches!(event, Event::Focus(false) | Event::PressLost { .. } | Event::Scale(_))
            && self.cal.page.as_mut().and_then(|p| p.dlg.as_mut()).is_some_and(super::cal_dialogs::Dlg::cancel_bar)
        {
            cx.cancel_timer(super::cal_dialogs::IMPORT_BAR_TIMER);
            cx.request_redraw_all();
        }
        // a page shown as a layer has no window of its own: the pointer and keys over it are its
        #[cfg(feature = "servo-reader")]
        if self.servo_keys(cx, &event) { return; }
        #[cfg(any(windows, feature = "servo-reader"))]
        if self.page_pointer(cx, &event) { return; }
        // a key, typed text or a press: the caret is solid from here and blinks again later
        if matches!(event, Event::Key(_) | Event::Text(_) | Event::Preedit(_) | Event::Press { .. }) { super::caret::restart(); }
        // the tooltip sees every event first (a press, a key or the wheel takes it away)
        self.tip_event(cx, &event);
        if let Event::PointerMove { x, y } = event {
            if let Some(target) = self.painted_overlay_target(x, y, self.transfer_pointer_rects(cx)) {
                if self.hover != Some(target) {
                    self.drop_hover(cx);
                    self.hover = Some(target);
                    cx.request_redraw_all();
                }
                cx.set_cursor(Cursor::Default);
                self.after(cx);
                return;
            }
        }
        // the specimen takes the pointer over the content while it shows (its live row lights)
        if self.specimen {
            let content = self.frame(cx).content;
            match event {
                Event::PointerMove { .. } => cx.request_redraw(content),
                Event::Press { x, y, button: Button::Left, .. } if content.contains(x, y) => { self.specimen_down = true; cx.request_redraw(content); return; }
                Event::Release { button: Button::Left, .. } if self.specimen_down => { self.specimen_down = false; cx.request_redraw(content); return; }
                _ => {}
            }
        }
        // the scrollbars of the list and the tree take the pointer before what is under them
        // (not under a dialog or question: the dimmed page takes nothing)
        if !self.modal_open() && !self.cal_modal() && !self.files_has_preview() && self.scrollbars_event(cx, &event) { self.after(cx); return; }
        if self.page_scroll(cx, kit::scroll::Input::Event(&event)) { self.after(cx); return; }
        let popup_owns_pointer = popup::event_point(&event, self.pointer)
            .is_some_and(|(x, y)| self.popups().over(x, y));
        if matches!(event, Event::Press { .. } | Event::PressLost { .. } | Event::Focus(false)) ||
            (popup_owns_pointer && matches!(event, Event::Release { .. })) {
            self.ai_cancel_press();
        }
        let assistant_key = matches!(event, Event::Key(_)) && self.focus.is_focused(Fid::Assistant);
        let escape = matches!(event, Event::Key(ref k) if k.name == Some(KeyName::Escape));
        if let Event::Key(k) = &event {
            if escape && self.menu_in_main() && self.menu.as_ref().is_some_and(|menu| menu.folder_level().is_none()) {
                if !self.menu_filter_event(cx, &event) { self.menu_key(cx, k); }
                self.after(cx);
                return;
            }
            if reader_back_chord(k) && self.ai_settings_popover_open() {
                self.after(cx);
                return;
            }
            // not from the search box: there the key is the text's (Option+Left by word on a Mac)
            if !assistant_key && self.reader_can_go_back() && reader_back_chord(k) && !self.non_reader_modal() && !self.focus.is_focused(Fid::Search)
                && !self.files_has_preview() {
                if !k.repeat { self.back_to_list(cx); }
                self.after(cx);
                return;
            }
        }
        if self.menu_in_main() && self.folder_picker_event(cx, &event) { self.after(cx); return; }
        if (self.composer_in_main() && self.writing_event(cx, &event)) || self.ai_settings_popover_event(cx, &event) { self.after(cx); return; }
        // a press (the focus moving, another pane, leaving the list) drops a pending `g`
        if matches!(event, Event::Press { .. }) { self.go_armed = None; }
        if self.sched_event(cx, &event) || self.tpl_event(cx, &event) { self.after(cx); return; }
        if self.fm.ask.is_some() && !self.ask_in_popout() && self.folder_ui_event(cx, &event) { self.after(cx); return; }
        if self.files_overlay_event(cx, &event) { self.after(cx); return; }
        // the page-tools stop's arrows and Enter (the pages' icon buttons from the keyboard)
        if self.page_tools_key(cx, &event) { self.after(cx); return; }
        // the palette and the shortcuts sheet are modal: every event is theirs
        if self.palette_event(cx, &event) || self.sheet_event(cx, &event) {
            self.after(cx);
            return;
        }
        // the notification centre, a popover: its card has the pointer, Escape closes it
        if !self.menu_in_main() && self.centre_event(cx, &event) {
            self.after(cx);
            return;
        }
        if self.modal_event(cx, &event) {
            self.after(cx);
            return;
        }
        // the sidebar's confirm dialog and rename field, and mail carried onto the sidebar
        if !self.menu_in_main() && !self.ask_in_popout() && self.folder_ui_event(cx, &event) {
            self.after(cx);
            return;
        }
        // the composer's send warnings dialog is modal: every key and press is its, wherever the
        // keyboard was and whatever view is shown; what it leaves (a resize, the theme, closing
        // the window) goes past every other handler to the window's own below
        let composer_modal = self.composer_in_main() && self.composer_modal();
        if composer_modal && self.warn_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && self.transfer_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !composer_modal && self.menu_in_main() && self.menu_event(cx, &event) {
            self.after(cx);
            return;
        }
        // A toast gets the pointer before the page, except over Calendar's open More menu.
        let over_calendar_more = self.cal_on() && popup::event_point(&event, self.pointer)
            .is_some_and(|(x, y)| self.cal.page.as_ref().is_some_and(|p| p.more_contains(x, y)));
        if toast_first(self.modal_open() || self.cal_modal(), popup_owns_pointer) && !over_calendar_more && self.toast_event(cx, &event) {
            self.ai_cancel_press();
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && self.view == RailItem::Mail && self.composer_in_main()
            && self.composer_body_menu_event(cx, &event)
        {
            self.after(cx);
            return;
        }
        // the parked drafts' chips at the foot of the mail view
        if !self.menu_in_main() && !composer_modal && !self.modal_open() && self.dock_event(cx, &event) {
            self.after(cx);
            return;
        }
        // a press or key for the list, the folders or the search beside a composer parks it first
        if !self.menu_in_main() && !composer_modal && self.inline_guard(cx, &event) {
            self.after(cx);
            return;
        }
        // The search field's edit menu sits over its suggestions.
        if matches!(event, Event::Key(_)) && self.search_input.menu_open() && self.search_event(cx, &event) {
            self.after(cx);
            return;
        }
        // the search's dropdown and Filters panel
        if !self.menu_in_main() && !self.modal_open() && self.sx_event(cx, &event) {
            self.after(cx);
            return;
        }
        // The window's popups have had first refusal. Assistant keys stay with the panel
        // even if its geometry is stale. Other chords still precede ordinary fields.
        if let Event::Key(k) = &event {
            let taken = if self.menu_in_main() {
                self.menu_key(cx, k);
                true
            } else if assistant_key {
                self.ai_event(cx, &event)
            } else {
                (self.composer_in_main() && self.composer_format_key(cx, k)) || self.chord_key(cx, k)
            };
            if taken { self.after(cx); return; }
        }
        // a dialog up (the window's or the composer's) has the keyboard: the title row's search does not
        if !self.menu_in_main() && !self.modal_open() && self.search_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && !self.signed_out() && self.admin_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && !self.signed_out() && self.files_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && !self.signed_out() && self.calendar_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && !self.signed_out() && self.contacts_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && !self.signed_out() && self.settings_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && !self.signed_out() && self.view == RailItem::Mail && self.composer_in_main() && self.composer_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !self.menu_in_main() && !composer_modal && self.signed_out() && self.signin_event(cx, &event) {
            self.after(cx);
            return;
        }
        if !assistant_key && !popup_owns_pointer && self.ai_event(cx, &event) { self.after(cx); return; }
        let (w, h) = cx.size();
        let f = self.frame(cx);
        let body = layout::body(w, h, &self.m);
        match event {
            Event::PointerMove { x, y } => {
                if self.side.dragging() {
                    if self.side.drag(body, Axis::Horizontal, x, y) { cx.request_redraw_all(); }
                } else if self.list.dragging() {
                    if self.list.drag(f.mail_area(), Axis::Horizontal, x, y) { cx.request_redraw_all(); }
                }
                // a selection being dragged out in the reader's body
                if self.reader.selecting && self.reader.drag(x, y) {
                    cx.request_redraw(f.reader);
                    // out past the top or bottom: the edge scroll runs until the pointer is back or
                    // let go (armed once: a move while it runs does not put the next tick off)
                    if !self.reader.edge_armed && self.reader.edge_step() != 0.0 {
                        self.reader.edge_armed = true;
                        cx.timer_at(super::reader_pane::EDGE_TIMER, cx.now() + super::reader_pane::EDGE_TICK);
                    }
                }
                let t = self.target(cx, x, y);
                // the pointer onto or off an avatar (same row): its check affordance comes or goes
                let av = match t { Some(Target::ListRow(r)) if self.mlist.on_tick(self.list_body(&f), r, x, y) => Some(r), _ => None };
                if av != self.avatar_over {
                    for r in [self.avatar_over, av].into_iter().flatten() { if let Some(rr) = self.mlist.row_rect(self.list_body(&f), r) { cx.request_redraw(rr); } }
                    self.avatar_over = av;
                }
                if t != self.hover {
                    let old = std::mem::replace(&mut self.hover, t);
                    self.redraw_targets(cx, old, t);
                    // Genuine pointer movement into list rows counts as browsing the list.
                    if (x, y) != self.last_move
                        && !self.side.dragging() && !self.list.dragging() && !self.reader.selecting
                        && matches!(t, Some(Target::ListRow(_) | Target::RowControl(..)))
                    {
                        self.clear_reader_engaged();
                    }
                    // resting on a folder fetches its list ahead of the click, on a message its body
                    if matches!(t, Some(Target::TreeRow(_) | Target::ListRow(_) | Target::RowControl(..))) { self.timers.arm(Timer::Prefetch, cx.now()); } else { self.timers.cancel(Timer::Prefetch); }
                }
                // the scrollbars widen under the pointer
                let (lx, ly) = self.last_move;
                if self.list_shown() && self.list_body(&f).contains(x, y) != self.list_body(&f).contains(lx, ly) { cx.request_redraw(f.list); }
                if self.reader_shown() && f.reader.contains(x, y) != f.reader.contains(lx, ly) { cx.request_redraw(f.reader); }
                self.last_move = (x, y);
                let over_clear = f.search.and_then(|r| self.search.clear_rect(r)).is_some_and(|c| c.contains(x, y));
                if over_clear != self.over_clear { self.over_clear = over_clear; cx.request_redraw_all(); }
                let grip = self.side.dragging() || self.list.dragging() || matches!(t, Some(Target::SideGrip | Target::ListGrip));
                let in_text = self.signed_out() && matches!(t, Some(Target::Sign(signin::Part::Field(_))));
                let in_body = self.reader_shown() && self.reader.shown == rp::Shown::Ready && self.reader.view().contains(x, y) && t.is_none() && !self.reader.over_bar(x, y);
                let text = t == Some(Target::Search) && !over_clear || self.search_input.is_dragging() || in_text || in_body || self.reader.selecting || self.text_cursor_at(x, y);
                // an event's edge in the calendar's time grid: a drag there resizes it
                let ns = self.cal_on() && self.cal.page.as_ref().is_some_and(|p| p.resize_cursor(x, y));
                // the reader header's clickable parts (and the star beside the sender): a hand
                let hand = matches!(t, Some(Target::Part(p)) if matches!(p, rp::Part::Sender | rp::Part::ToMe | rp::Part::Details | rp::Part::CardDetails(_) | rp::Part::Star));
                cx.set_cursor(if grip { Cursor::ResizeEw } else if ns { Cursor::ResizeNs } else if text { Cursor::Text } else if hand { Cursor::Hand } else { Cursor::Default });
            }
            Event::PointerLeave => {
                self.avatar_over = None;
                let old = self.hover.take();
                self.redraw_targets(cx, old, None);
                self.last_move = popup::AWAY;
            }
            Event::Press { x, y, button: Button::Left, clicks } => {
                let mut t = self.target(cx, x, y);
                if let Some(Target::RowControl(i, action)) = t {
                    let now = self.rx.row_action_clock.unwrap_or_else(|| cx.now());
                    if !self.mlist.action_accepts_press(i, action, (x, y), self.last_move, now) {
                        t = Some(Target::ListRow(i));
                    }
                }
                self.rx.pressed_row = match t {
                    Some(Target::RowControl(i, _)) => self.mlist.rows.get(i).map(|row| row.id.clone()),
                    _ => None,
                };
                // a row's button ("Archive all 2") acts on the messages the row stood for at the press
                self.rx.pressed_frozen = self.rx.pressed_row.as_ref().map(|id| mail::freeze(std::slice::from_ref(id))).unwrap_or_default();
                // the selection bar's (or the selection summary's) buttons act on the selection as
                // it was at the press, and its groups as they were
                self.rx.pressed_sel = match t {
                    Some(Target::ListHead(HeadPart::Sel(_)) | Target::Part(rp::Part::Sel(_))) => { let ids = self.targets(true); Some((mail::freeze(&ids), ids)) }
                    _ => None,
                };
                self.hover = t;
                // a press anywhere but the search field takes the keyboard from it
                if self.focus.is_focused(Fid::Search) && t != Some(Target::Search) { self.focus.blur(); }
                self.focus.pointer_used();
                match t {
                    Some(Target::Title) if clicks == 2 => cx.title_double_click(),
                    // the window is moved by the user's hand only: a synthetic press in a
                    // background window must not start the system's move loop
                    Some(Target::Title) if self.background => {}
                    Some(Target::Title) => cx.drag_window(),
                    Some(Target::ListRow(r)) => {
                        self.clear_reader_engaged();
                        self.focus.focus(Fid::List);
                        // A plain click waits for release so a possible drag never opens mail.
                        let row = self.mlist.row_rect(self.list_body(&f), r).unwrap_or_default();
                        if clicks == 1 && self.drag_press(x, y, r, cx.mods(), row) {
                        } else {
                            self.mlist.click(r, cx.mods());
                            if self.responsive.single && !self.pane_off && cx.mods() == Mods::default()
                                && !self.mlist.checking() && self.mlist.single().is_some()
                            {
                                self.pressed = t;
                                self.rx.pressed_row = self.mlist.rows.get(r).map(|row| row.id.clone());
                            } else if clicks == 2 && self.list_only() && self.mlist.single().is_some() {
                                self.open_full(cx);
                            } else {
                                self.activate_list_selection(cx);
                            }
                        }
                    }
                    Some(Target::SideGrip) if clicks == 2 => { self.side.reset(); self.timers.arm(Timer::SaveLayout, cx.now()); }
                    Some(Target::SideGrip) => { self.side.press(body, Axis::Horizontal, x, y); }
                    Some(Target::ListGrip) if clicks == 2 => { self.list.reset(); self.timers.arm(Timer::SaveLayout, cx.now()); }
                    Some(Target::ListGrip) => { self.list.press(f.mail_area(), Axis::Horizontal, x, y); }
                    Some(Target::TreeRow(i)) => self.press_row(cx, i, x, y, clicks),
                    Some(Target::Strip(_)) => { self.focus.focus(Fid::Tree); self.pressed = t; }
                    Some(Target::Tool(Tool::Delete) | Target::ListHead(HeadPart::Sel(list_head::SelAct::Delete))
                        | Target::RowControl(_, mlist::RowAction::Delete)) if clicks > 1 => { self.pressed = None; }
                    Some(t) => {
                        // The Assistant toggle moves focus as part of opening or closing the panel.
                        if let Target::Rail(i) = t {
                            if i != RailItem::Assistant { self.focus.focus(Fid::Rail(i)); }
                        }
                        // a card, a divider or another part of the reader: the keys (n / p, Enter) are the reader's next
                        if let Target::Part(part) = t {
                            self.focus.focus(if part == rp::Part::Details { Fid::ReaderDetails } else { Fid::Reader });
                            self.engage_reader();
                        } else if matches!(t, Target::Tool(tool) if tool != Tool::Back) {
                            self.engage_reader();
                        } else if matches!(t, Target::RowControl(_, _)) {
                            self.clear_reader_engaged();
                        }
                        self.press_began(t);
                        self.pressed = Some(t);
                    }
                    None => {
                        if self.reader_shown() && f.reader.contains(x, y) {
                            self.reader.kb_focus = false;
                            self.focus.focus(Fid::Reader);
                            self.engage_reader();
                            self.reader.press(x, y, cx.mods(), clicks);
                        } else if self.list_shown() && f.list.contains(x, y) {
                            self.clear_reader_engaged();
                            self.focus.focus(Fid::List);
                        }
                    }
                }
                cx.request_redraw_all();
            }
            // the context menu of a list row (the selection) or of the open message
            Event::Press { x, y, button: Button::Right, .. } => {
                match self.target(cx, x, y) {
                    Some(Target::TreeRow(i)) => self.tree_menu(cx, i, (x, y)),
                    Some(Target::Strip(i)) => {
                        if let Some(key) = self.tree.strip().get(i).cloned() { self.tree_menu_key(cx, key, (x, y)); }
                    }
                    // the row is targeted for the menu (alone, when it is not in the selection):
                    // the selection and the reader stay as they are
                    Some(Target::ListRow(r) | Target::RowControl(r, _)) => {
                        self.clear_reader_engaged();
                        self.mlist.forget_tick();
                        self.mlist.context_press(r);
                        self.focus.focus(Fid::List);
                        self.context_menu(cx, (x, y), true);
                        if self.menu.is_none() { self.mlist.set_ctx(None); }
                        cx.request_redraw_all();
                    }
                    // the text of a plain-text message (drawn here, not in the page): the body's menu
                    // an expanded conversation card's text: the body's menu for that card
                    _ if self.reader_shown() && self.reader.card_text_at(x, y).is_some() => {
                        self.focus.focus(Fid::Reader);
                        self.engage_reader();
                        if let Some(id) = self.reader.card_text_at(x, y) { self.body_text_menu_of(cx, crate::ui::body_menu::BodyPage::Card(id), (x, y), false); }
                    }
                    _ if self.reader_shown() && self.reader.on_text(x, y) => {
                        self.focus.focus(Fid::Reader);
                        self.engage_reader();
                        self.body_text_menu(cx, (x, y), false);
                    }
                    // a card of the conversation other than the open message (its header, a collapsed
                    // row, its edges): that card's own menu, as its ⋯ opens it
                    _ if self.reader_shown() && self.reader.card_at(x, y).is_some_and(|i| self.reader.conv.as_ref().is_some_and(|c| c.main != i)) => {
                        self.focus.focus(Fid::Reader);
                        self.engage_reader();
                        if let Some(i) = self.reader.card_at(x, y) { self.card_menu_at(cx, i, Some((x, y))); }
                    }
                    _ if self.reader_shown() && f.reader.contains(x, y) && self.reader.is_ready() => {
                        self.focus.focus(Fid::Reader);
                        self.engage_reader();
                        self.context_menu(cx, (x, y), false);
                    }
                    _ => {}
                }
            }
            Event::ChildFocus(child) => {
                if child.is_some() { self.page_took_pointer(cx); }
                self.child_focus(cx, child.is_some());
            }
            Event::Release { x, y, button: Button::Left } => {
                if self.side.release() | self.list.release() {
                    self.timers.arm(Timer::SaveLayout, cx.now());
                    cx.request_redraw_all();
                }
                if self.reader.release() { cx.request_redraw(f.reader); }
                // a checked row's avatar released where it was pressed: the row is unchecked (the
                // last one ends check mode, the open message's row selected again)
                self.finish_list_tick(cx, x, y);
                if let Some(t) = self.pressed.take() {
                    let same_row = match t {
                        Target::ListRow(i) | Target::RowControl(i, _) => self.mlist.rows.get(i).is_some_and(|row| Some(&row.id) == self.rx.pressed_row.as_ref()),
                        _ => true,
                    };
                    if same_row && self.target(cx, x, y) == Some(t) {
                        if matches!(t, Target::ListRow(_)) { self.open_full(cx); }
                        // the row's group grew, shrank or formed while the button was held
                        else if matches!(t, Target::RowControl(..)) && !mail::frozen_holds(&self.rx.pressed_frozen) { self.group_changed(cx); }
                        else if self.rx.pressed_sel.as_ref().is_some_and(|(frozen, ids)| self.targets(true) != *ids || !mail::frozen_holds(frozen)) { self.group_changed(cx); }
                        else { self.activate(cx, t); }
                    }
                    cx.request_redraw_all();
                }
                self.rx.pressed_row = None;
                self.rx.pressed_frozen = Default::default();
                self.rx.pressed_sel = None;
            }
            // the sign-in card scrolls in a window too short for it
            Event::Wheel { dy, .. } if self.signed_out() => {
                if self.signin.wheel(dy) {
                    let (px, py) = self.pointer;
                    self.hover = self.target(cx, px, py);
                    cx.request_redraw_all();
                }
            }
            Event::Wheel { dx, dy, .. } => {
                let (px, py) = self.pointer;
                let tree = self.side_parts(f.side).tree;
                if self.list_shown() && self.list_body(&f).contains(px, py) {
                    if self.mlist.scroll_by(dy) {
                        self.clear_reader_engaged();
                        self.hover = self.target(cx, px, py);
                        cx.request_redraw(f.list);
                        self.more_if_near_end(cx);
                    }
                } else if self.reader_shown() && f.reader.contains(px, py) {
                    if self.reader.wheel(dx, dy) { self.engage_reader(); cx.request_redraw(f.reader); }
                } else if self.has_folders() && self.folded() && !self.own_side_drawn() {
                    let strip = layout::strip_parts(f.side, &self.m).items;
                    if strip.contains(px, py) {
                        self.scroll_strip(dy, strip);
                        self.hover = self.target(cx, px, py);
                        cx.request_redraw(f.side);
                    }
                } else if self.has_folders() && !self.folded() && tree.contains(px, py) {
                    self.scroll_tree(dy, tree.h);
                    self.hover = self.target(cx, px, py);
                    cx.request_redraw(f.side);
                }
            }
            Event::Key(k) => self.key(cx, k),
            Event::PressLost { .. } => {
                self.search_input.cancel();
                for (_, input) in self.signin.fields.iter_mut() { input.cancel(); }
                self.side.release();
                self.list.release();
                self.reader.release();
                self.mlist.forget_tick();
                self.pressed = None;
                cx.request_redraw_all();
            }
            Event::Focus(_) | Event::Scale(_) => {
                #[cfg(windows)]
                if matches!(event, Event::Focus(true)) { self.restore_window_mode(cx); }
                // back from another app or client: the filters list is read from the server again
                if matches!(event, Event::Focus(true)) { self.settings_filters_refresh(); }
                cx.request_redraw_all()
            }
            Event::Resize { .. } => {}
            Event::Theme { dark } => {
                self.system_dark = Some(dark);
                self.set_theme(cx);
            }
            Event::CloseRequested => self.close_window(cx),
            _ => {}
        }
        self.after(cx);
    }

    fn timer_fired(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        // layers (Windows): the screen reader's check (S9)
        #[cfg(windows)]
        if self.layers_timer(cx, name) { return; }
        #[cfg(feature = "servo-reader")]
        if self.servo_idle_fired(cx, name) { return; }
        if self.scrollbars_timer(cx, name) { return; }
        if name == "centre-bar" { self.centre_bar_timer(cx, name); return; }
        if name == "files-preview-bar" { self.files_preview_bar_timer(cx, name); return; }
        if name == "merge-confirm-bar" { self.merge_confirm_timer(cx, name); return; }
        if self.page_scroll(cx, kit::scroll::Input::Timer(name)) { self.after(cx); return; }
        if name == super::reader_pane::EDGE_TIMER {
            if self.reader.edge_tick() {
                cx.request_redraw_all();
                cx.timer_at(name, cx.now() + super::reader_pane::EDGE_TICK);
            } else {
                self.reader.edge_armed = false;
            }
            return;
        }
        if name == file_drop::REFUSAL_TIMER {
            if self.file_drop.refusal.take().is_some() { cx.request_redraw_all(); }
            return;
        }
        if name == super::cal_dialogs::IMPORT_BAR_TIMER {
            if self.cal_on() {
                if let Some(d) = self.cal.page.as_mut().filter(|p| !p.has_ask_pub()).and_then(|p| p.dlg.as_mut()) { d.bar_timer(cx); }
            }
            return;
        }
        if name == super::composer_writing::TIMER {
            self.tick_writing(cx);
            return;
        }
        if name == THEME_HOLD_TIMER {
            self.end_theme_hold(cx);
            return;
        }
        if name == files_view::FILES_CLEAR_TIMER {
            self.files_clear_timeout(cx);
            return;
        }
        if name == crate::ui::composer_spell::TIMER {
            self.check_spelling();
            return;
        }
        // the caret's blink changes: only the boxes that show one are drawn again
        if name == super::caret::TIMER {
            for r in super::caret::rects() { cx.request_redraw(r); }
            return;
        }
        // a cascade's submenu: the pointer rested
        if matches!(name, winmenu::TIMER | FOLDER_PICKER_TIMER) {
            if let Some(winmenu::WinMenu::Tree(cascade, _)) = self.menu.as_mut() {
                if cascade.folder_picker_level().is_some() {
                    self.folder_picker_input.on_timer(cx, cascade, name);
                    return self.after(cx);
                }
            }
            if name == FOLDER_PICKER_TIMER { return; }
            let now = std::time::Instant::now();
            if let Some(m) = self.menu.as_mut() {
                if m.tick(now) { cx.request_redraw_all(); }
                if let Some(at) = m.deadline() { cx.timer_at(winmenu::TIMER, at); }
            }
            return self.after(cx);
        }
        if name == self.menu_filter_input.timer() {
            if let Some(level) = self.menu.as_mut().map(winmenu::WinMenu::deepest_mut) {
                let r = level.filter_rect();
                if let Some(field) = level.filter_field_mut() {
                    field.on_timer(cx, &mut self.menu_filter_input, r, name);
                }
            }
            return self.after(cx);
        }
        if self.tag_new_timer(cx, name) { return self.after(cx); }
        if let Some(popup) = self.composer.as_mut().and_then(|c| c.writing.as_mut()) {
            if popup.timer(cx, name) { return self.after(cx); }
        }
        if self.panel_timer(cx, name) { return self.after(cx); }
        if self.ai_timer(cx, name) { return self.after(cx); }
        if self.folder_ui_timer(cx, name) { return self.after(cx); }
        if let Some(r) = self.frame(cx).search {
            if self.search.on_timer(cx, &mut self.search_input, r, name).taken() { return self.after(cx); }
        }
        for f in self.signin.shown() {
            let Some(r) = self.signin.rect(signin::Part::Field(f)) else { continue };
            let (field, input) = &mut self.signin.fields[f as usize];
            if field.on_timer(cx, input, r, name).taken() { return self.after(cx); }
        }
        if let Some(k) = self.composer.as_mut() {
            if k.link_dialog.as_mut().is_some_and(|link| link.timer(cx, name)) { return self.after(cx); }
            for fld in k.shown_fields() {
                let Some(r) = k.rect(super::composer::Part::Field(fld)) else { continue };
                let (field, input) = &mut k.fields[fld as usize];
                if field.on_timer(cx, input, r, name).taken() { return self.after(cx); }
            }
            let scale = self.popout.as_ref().map(|p| p.scale).unwrap_or_else(|| cx.scale());
            let area = k.body_area(&self.m, scale);
            if k.body.on_timer(cx, area, name).taken() { return self.after(cx); }
        }
        // the pages' text boxes, the palette's query, the notes (`window/textboxes.rs`)
        if self.text_timer(cx, name) { return self.after(cx); }
        match self.timers.fired(name, cx.now()) {
            Some(Timer::Push) => self.push_fired(cx),
            Some(Timer::DpiLayout) => self.resize_layout(cx),
            Some(Timer::SaveLayout) => self.save_layout(cx),
            Some(Timer::Prefetch) => self.prefetch_hovered(),
            // the preview's wait or its grace ran out; a grace may hand over to another event's wait
            Some(Timer::CalImportResult) => self.cal_check_import_results(cx, true),
            Some(Timer::TaskTicks) => {
                self.cal_flush_task_ticks();
                cx.request_redraw_all();
            }
            Some(Timer::CalPeek) => {
                let (changed, arm, redraw) = match self.cal.page.as_mut() {
                    Some(p) => {
                        let card = p.peek_rect();
                        let changed = p.peek_fire();
                        (changed, p.take_peek_arm(), if changed { p.peek_redraw(card) } else { crate::ui::fx::Redraw::Nothing })
                    }
                    None => (false, None, crate::ui::fx::Redraw::Nothing),
                };
                if let Some(ms) = arm { self.timers.arm_in(Timer::CalPeek, cx.now(), std::time::Duration::from_millis(ms)); }
                if changed { redraw_for(cx, redraw); }
            }
            Some(Timer::Tip) => self.tip_tick(cx),
            // the typing paused: the search runs (Enter runs it at once and keeps it in the history)
            Some(Timer::Search) => self.run_search(cx, false),
            Some(Timer::SigninDiscovery) => self.discover_signin_server(cx),
            Some(Timer::Open) => { self.selection_changed(cx); cx.request_redraw_all(); }
            Some(Timer::PimWake) => {
                let now = cx.now();
                let (due, next) = crate::livesync::owed_wakes(now);
                if let Some(deadline) = next { self.arm_pim_wake(now, deadline); }
                for view in due { self.catch_up_pim(view); }
            }
            Some(Timer::ConvMark) => {
                if !self.conv_seen(cx) { self.rx.cards.clear_read_visibility(); }
                cx.request_redraw_all();
            }
            Some(Timer::MarkRead) => {
                if let Some(id) = self.reader.mark.fired(&self.reader.guard).filter(|_| self.reader.conv.is_none()) {
                    self.mark_read(cx, &id);
                    if let Some(r) = self.mlist.index_of(&id).and_then(|i| self.mlist.row_rect(self.list_body(&self.frame(cx)), i)) { cx.request_redraw(r); }
                }
            }
            Some(Timer::Shot) => {
                for (_, reply) in std::mem::take(&mut self.shots) {
                    let _ = reply.send("error: no whole frame was drawn within 5 s".into());
                }
            }
            Some(Timer::Toast) => self.toast_tick(cx),
            Some(Timer::FilesUndo) => self.files_undo_expired(cx),
            Some(Timer::FilesThumb) => cx.request_redraw_all(),
            // a held page's limit: the frame drawn now shows it (`page_hold_now`)
            Some(Timer::PageHold) => { self.page_hold_wake(); cx.request_redraw_all(); }
            // the page of a message opened from the cache took too long: it opens as any other
            Some(Timer::OpenHold) => { self.rx.commit_timeout = true; self.commit_pending_open(cx); self.rx.commit_timeout = false; }
            Some(Timer::FrontWatch) => self.front_watch_fired(cx),
            Some(Timer::PrepAhead) => self.prep_ahead(cx),
            #[cfg(windows)]
            Some(Timer::WebStart) => self.reader_web_start_timeout(cx),
            Some(Timer::Risky) => { self.risky_close(); cx.request_redraw_all(); }
            Some(Timer::Badge) => self.badge_timer(cx),
            Some(Timer::Reminders) => self.reminder_tick(cx),
            Some(Timer::Autosave) => self.autosave_tick(cx),
            Some(Timer::Updates) => crate::updater::check(false),
            Some(Timer::Undo) => self.undo_tick(cx),
            Some(Timer::SendWait) => self.send_wait_tick(cx),
            Some(Timer::ScheduledFiling) => self.scheduled_filing_tick(cx),
            Some(Timer::QuitWait) => self.quit_wait_tick(cx),
            Some(Timer::PopoutTick) => self.popout_tick(cx),
            // U6+ the others
            Some(_) | None => {}
        }
        self.after(cx);
    }

    fn message(&mut self, cx: &mut Cx<'_, Msg>, m: Msg) {
        match m {
            Msg::Automation(line, reply) => {
                if !crate::automation::enabled() { return; }
                self.ai.native_input = None;
                if let Some(d) = self.rx.code.as_mut() { d.native_input = None; }
                if let Some(answer) = self.automation(cx, &line, &reply) { let _ = reply.send(answer); }
            }
            Msg::Run(f) => f(self, cx),
            #[cfg(unix)]
            Msg::Instance(request) => match request {
                crate::instance::Request::Link(url) => self.mailto_arrived(cx, url),
                crate::instance::Request::ShowWindow => self.show_main(cx),
            },
            Msg::SenderPictures => { if crate::avatars::take_arrived() { cx.request_redraw_all(); } }
            Msg::PopoutEvents => self.drain_popout_events(cx),
            Msg::PopoutDraw => self.paint_popout_now(cx),
            Msg::Quit => self.quit(cx),
        }
        self.after(cx);
    }

    fn raw(&mut self, cx: &mut Cx<'_, Msg>, event: &winit::event::WindowEvent) {
        if self.account_transition_active() { self.ai.native_input.take(); return; }
        // Stamp the original OS event before host focus reconciliation can dispatch other events.
        use winit::event::WindowEvent;
        let input = matches!(event, WindowEvent::KeyboardInput { is_synthetic: false, .. }
            | WindowEvent::MouseInput { .. } | WindowEvent::CursorMoved { .. } | WindowEvent::MouseWheel { .. })
            .then(|| super::code_dialog::InputTime::native(cx.now()));
        // Window events injected through the OS must not bypass the live approval gate.
        self.ai.native_input = input.filter(|_| self.demo_approval_automation() || Self::hardware_input());
        if let Some(d) = self.rx.code.as_mut() { d.native_input = input; }
        if matches!(event, winit::event::WindowEvent::KeyboardInput { event, .. }
            if event.state == winit::event::ElementState::Released
                && event.logical_key == winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter)) {
            self.files_enter_released();
        }
        if let WindowEvent::KeyboardInput { event, is_synthetic: false, .. } = event {
            if event.state.is_pressed() && cx.focused()
                && self.view == RailItem::Mail && self.menu.is_none() && !self.modal_open()
                && !self.ai_has_keyboard()
                && self.focus.focused() == Some(Fid::Comp(super::composer::Part::Body))
                && self.composer.as_ref().is_some_and(|c| c.rich_body_active() && c.busy.is_none() && c.writing.is_none())
            {
                if let Some(key) = super::composer_rich::insert_shortcut(&event.logical_key, cx.mods(), event.repeat) {
                    self.event(cx, Event::Key(key));
                }
            }
        }
        // the host reduces no move: the window's place is saved after one
        if matches!(event, winit::event::WindowEvent::Moved(_)) {
            self.ai_window_moved(cx);
            self.timers.arm(Timer::SaveLayout, cx.now());
            self.after(cx);
        }
    }

    fn draw(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, damage: Rect) {
        let _selection = super::selection::frame(cx.high_contrast());
        // layers: pages dropped whole (a session's card pool) take their layers along
        #[cfg(windows)]
        super::webview::win_layer::reap(cx);
        #[cfg(all(not(windows), feature = "servo-reader"))]
        super::webview::servo::reap(cx);
        // a switch draws the old view as it was (input is blocked); only a sign-out shows its card
        if self.signing_out && !self.switching {
            // nothing of the window's menu outlives the sign-out card
            self.fx.menu_leaving = None;
            self.fm.ask_shown.clear();
            crate::ui::dialog::restart(kit::key("folder-ask"));
            self.fx.menu_at = None;
            self.draw_account_transition(cx, p, damage);
            return;
        }
        // a view left without an event (a worker's switch): its text boxes let go before the frame
        self.text_view_check(cx);
        // a popup that just opened over the page: its still first, before the frame is shown
        self.update_card_page_intents(self.page_embedding(cx));
        let (w, h) = layout::client_size(cx);
        // the menu's rectangle before the pages are placed: only those it meets are parked
        if self.menu_in_main() {
            if let Some(m) = self.menu.as_mut() { m.place(p, Rect::new(0.0, 0.0, w, h), Self::menu_look(), cx.high_contrast()); }
        }
        #[cfg(target_os = "macos")]
        self.prepare_mac_web_cover(p, w, h);
        self.web_before_draw(cx, p, w, h);
        self.files_before_draw(cx);
        self.refresh_reader_seen_menu();
        // Settings > Accessibility > Reduce motion over the system's wish: the toasts, the chevrons
        // and the spinner then move nothing (the toolkit's animator is told once a frame)
        cx.anim().set_policy(motion_policy(&settings::str_pref("reduceMotion", "system")));
        // the caret of the boxes drawn below: its blink's phase this frame (`ui::caret`)
        // steady with reduced motion, and in the automation's background window (steady shots)
        // unless the automation asked for the blink (`caret-blink on`)
        let typing = cx.focused() || self.background;
        let half = if !cx.anim().animates() || (self.background && !self.caret_blink_bg) { None } else { self.blink };
        super::caret::begin(cx.now(), half, typing, Rect::new(0.0, 0.0, w, h));
        let f = self.frame(cx);
        if f.side.w <= 0.0 && self.tree_bar_at.take().is_some() {
            // A compact draft covers the old scrollbar's position.
            self.tree_bar.block(cx);
        }
        self.ai_hide_unplaced(cx, &f);
        let pal = self.col.pal;
        // an open menu stands where this frame draws it before the motion reads its bounds
        #[cfg(not(target_os = "macos"))]
        if self.menu_in_main() {
            if let Some(m) = self.menu.as_mut() { m.place(p, Rect::new(0.0, 0.0, w, h), Self::menu_look(), cx.high_contrast()); }
        }
        // the kit's frame: every control's hover and press motion (`ui::kit`)
        kit::begin_frame(cx.now(), cx.anim().animates(), cx.high_contrast());
        // what changed since the last frame is saved to blend from, before this one draws
        self.motion_begin(cx, p, &f);
        self.settings_motion_begin(cx, p, &f);
        p.fill(damage, pal.page);
        // each part is drawn only where the damage reaches it (the painter's clip is the damage)
        if meets(damage, f.title) { self.draw_title(cx, p, &f); }
        if self.signed_out() {
            let area = Rect::new(0.0, f.title.bottom(), w, (h - f.title.h).max(0.0));
            let look = signin::Look {
                focus: match self.focus.focused() { Some(Fid::Sign(p)) => Some(p), _ => None },
                ring: self.focus.focused().is_some_and(|id| self.focus.ring_visible(id)),
                hover: match self.hover { Some(Target::Sign(p)) => Some(p), _ => None },
                pressed: match self.pressed { Some(Target::Sign(p)) => Some(p), _ => None },
                caret_on: cx.focused(),
                high_contrast: cx.high_contrast(),
                demo_hint: self.demo.then_some("Demo: any email, the password \u{201c}demo\u{201d}."),
            };
            signin::draw(p, &pal, &self.m, area, &mut self.signin, &look);
        } else {
            if meets(damage, f.rail) { self.draw_rail(p, &f); }
            if f.side.w > 0.0 && (meets(damage, f.side) || meets(damage, f.side_grip)) {
                self.draw_sidebar(cx.anim(), p, &f);
                let hot = matches!(self.hover, Some(Target::SideGrip)) || self.side.dragging();
                if self.auto_sidebar() {
                    p.fill(Rect::new(f.side.right() - layout::SPLIT, f.side.y, layout::SPLIT, f.side.h), pal.line);
                } else {
                    splitter::draw(p, &pal, self.side.rects(layout::body(w, h, &self.m), Axis::Horizontal), Axis::Horizontal, hot);
                }
            }
            let assistant_bar = self.reader_drawer_bar(&f);
            // Contacts, Files, Calendar and Admin draw their own sidebar with the page (`draw_content`):
            // damage in the sidebar alone must reach the page, or the sidebar is drawn empty
            let page_side = meets(damage, f.side) && !self.settings_side() && !self.folded() && !self.signed_out() && self.page_draws_side();
            if meets(damage, f.mail_area()) || page_side || assistant_bar.is_some_and(|bar| meets(damage, bar)) {
                let (focused, hc) = (cx.focused(), cx.high_contrast());
                let now = self.rx.row_action_clock.unwrap_or_else(|| cx.now());
                self.draw_content(p, &f, damage, focused, hc, cx.anim(), now);
                if let Some(Fid::ListHead(part)) = self.focus.focused() {
                    if self.head_hidden.contains(&part) {
                        self.move_layout_focus(Fid::ListHead(HeadPart::More));
                    } else if matches!(part, HeadPart::Sel(action) if self.sel_hidden.contains(&action)) {
                        self.move_layout_focus(Fid::ListHead(HeadPart::SelMore));
                    }
                }
                self.restore_page_tool();
                if self.focus.scope() != Some(Fid::WritingCard) { self.declare_focus(&f); }
                if self.specimen { kit::specimen::draw(p, &pal, f.content, self.pointer, self.pressed.is_some() || self.specimen_down); }
                self.motion_content(cx, p);
                self.settings_motion_content(cx, p);
                if self.view == RailItem::Settings { self.settings_animating(cx, &f); }
            }
            // the pages shown as layers: here in the frame, over the content and under
            // everything drawn from here on (a toast, the tooltip, a dialog, a menu, its scrim)
            #[cfg(any(windows, feature = "servo-reader"))]
            self.put_page_layers(cx, p, &f);
            if let Some(surface) = self.ai_surface(&f) {
                if meets(damage, surface) {
                    self.draw_ai(cx, p, &f);
                }
            }
            if let Some(bar) = assistant_bar.filter(|bar| meets(damage, *bar)) {
                let rect = rp::assistant_drawer_rect(bar);
                self.button_fill(p, rect, Target::AssistantDrawer, self.ai_open_intent());
                p.icon(icons::SIDEBAR_RIGHT, self.m.icon, rect.cx(), rect.cy(), pal.text);
            }
            if meets(damage, f.content) || damage.y < f.content.y { self.draw_content_edge(p, &f); }
            if self.dock_shown() {
                let d = self.dock_rect(&f);
                if meets(damage, d) { self.draw_dock(p, d); }
            }
        }
        // the keyboard's place, when the keyboard was used last (a text box marks its own focus:
        // a second ring around it would double the edge)
        let own_mark = |id: &Fid| matches!(id, Fid::Search | Fid::Comp(super::composer::Part::Field(_) | super::composer::Part::Body | super::composer::Part::Find));
        if let Some(id) = self.focus.focused().filter(|id| !own_mark(id) && self.focus.ring_visible(*id)) {
            if let Some(r) = self.focus_rect(cx, id) { focus::draw_ring(p, &pal, r, self.m.radius); }
        }
        self.draw_hidden_approval(p, &f);
        self.sync_toasts(cx);
        self.refresh_files_preview_undo();
        let mut toast_page = self.toast_page(&f, w, h);
        let preview = self.files_has_preview();
        if !preview { self.draw_toasts(cx, p, toast_page); }
        let transfer = self.draw_transfer(cx, p);
        // the tooltip, every control's (`window/tips.rs`): over the content and the toasts, under
        // the dialogs, menus and popups (none shows while one is open)
        let tip = self.draw_tip(p, w, h);
        let toast_height = if preview { self.preview_toast_height() } else { 0.0 };
        self.draw_files_overlays(cx, p, &f, toast_height);
        // the Files preview's page (layers, Windows): over its own overlay, under the rest
        #[cfg(windows)]
        self.put_files_layer(cx, p);
        if preview {
            toast_page.h -= self.files_toast_offset();
            self.draw_toasts(cx, p, toast_page);
        }
        self.draw_modals(cx, p, damage);
        self.draw_folder_rename(cx, p);
        self.draw_folder_ui(cx, p);
        self.draw_admin_dialog(cx, p);
        self.draw_centre(cx, p);
        self.draw_overlays(cx, p);
        // the tag ticks as the messages have them now (a reopened Tag submenu included)
        self.sync_tag_rows();
        if self.composer_in_main() { self.draw_writing(p, &pal, Rect::new(0.0, 0.0, w, h)); }
        if self.focus.scope() == Some(Fid::WritingCard) { self.declare_focus(&f); }
        self.sync_ime(cx);
        if self.sx.panel.is_some() { self.draw_search_pop(cx, p, &f); }
        // the window's menu comes and goes with the kit's motion: entering from this frame's pixels
        // under it, the same over native content and over an HTML message's still (`kit::menu`)
        let menu_k = kit::key("window-menu");
        if self.menu_in_main() {
            if let Some(m) = self.menu.as_mut() {
                // one elevation for every menu, whichever code opened it: the toolkit's own shadow at
                // the menuShadow setting's strength, times the global scale (`ui::elevation::install`)
                let area = Rect::new(0.0, 0.0, w, h);
                m.place(p, area, Self::menu_look(), cx.high_contrast());
                // a menu that replaced another (a right click on another row while one was open)
                // enters afresh; the same menu filtered, or pushed up from the window's foot, does not
                let at = m.identity();
                if self.fx.menu_at.is_some_and(|a| a != at) { kit::menu::restart(menu_k); }
                self.fx.menu_at = Some(at);
                let t = kit::menu::presence(menu_k, true, m.presence_bounds());
                m.draw_motion(p, &pal, area, Self::menu_look(), cx.high_contrast(), t, menu_k);
                self.fx.menu_leaving = Some(kit::menu::Leaving { levels: m.levels() });
                if let winmenu::WinMenu::Tree(cascade, _) = m {
                    self.folder_picker_input.after_draw(cx, cascade, p, &pal, area);
                }
                self.menu_filter_input.draw_menu(p, &pal, area);
            }
        }
        if !self.menu_in_main() {
            self.fx.menu_at = None;
            if let Some(leaving) = self.fx.menu_leaving.as_mut() {
                let t = kit::menu::presence(menu_k, false, leaving.bounds());
                if t > 0.0 { leaving.draw(p, &pal, Rect::new(0.0, 0.0, w, h), t); } else { self.fx.menu_leaving = None; }
            }
        }
        if !self.menu_in_main() && self.sx.panel.is_none() { self.draw_search_pop(cx, p, &f); }
        else { self.sx.geo = None; }
        self.search_input.draw_menu(p, &pal, Rect::new(0.0, 0.0, w, h));
        if self.composer_in_main() {
            if let Some(k) = self.composer.as_mut() { super::composer::draw_menus(p, &pal, Rect::new(0.0, 0.0, w, h), k); }
        }
        self.draw_sched(p, &pal, Rect::new(0.0, 0.0, w, h), cx.high_contrast());
        self.draw_tpl(p, &pal, Rect::new(0.0, 0.0, w, h), cx.high_contrast());
        if self.composer_in_main() && self.composer.as_ref().is_some_and(|c| c.link_dialog.is_some()) { self.sync_ime(cx); }
        if self.composer_popped_out() && self.popout.as_ref().is_some_and(|p| p.dirty) {
            let _ = cx.proxy().send(Msg::PopoutDraw);
        }
        self.draw_text_menus(p, w, h);
        let faded_popup = self.motion_end(cx, p, &f);
        if let Some(surface) = self.ai_surface(&f) {
            let popups = self.popups();
            let covered = if self.modal_open() || self.cal_modal() || popups.field_menu
                || self.fm.rename.is_some() || self.folder_drag_preview() {
                // Modal scrims, text edit menus and drag previews own the window. The other
                // views' date/file pickers and the composer's popups cannot share this pane.
                vec![surface]
            } else {
                [
                    self.menu.as_ref().map(|menu| menu.bounds()),
                    self.menu.is_none().then(|| self.sx.cover()).flatten(),
                    self.ov.centre.as_ref().map(|_| self.centre_rect_now()),
                    self.dock_shown().then(|| self.dock_rect(&f)),
                    transfer, tip, faded_popup,
                ].into_iter().flatten().chain(self.toast_rects())
                    .filter(|r| r.w > 0.0 && r.h > 0.0 && meets(*r, surface)).collect()
            };
            self.finish_ai_frame(cx, p, &f, damage, covered);
        }
        self.ai_sync_accessibility(cx, &f);
        if self.signed_out() {
            for (_, input) in self.signin.fields.iter_mut() { input.draw_menu(p, &pal, Rect::new(0.0, 0.0, w, h)); }
        }
        // the boxes that showed a caret are drawn again when its blink next changes
        match super::caret::end(damage) {
            Some(at) => cx.timer_at(super::caret::TIMER, at),
            None => { cx.cancel_timer(super::caret::TIMER); }
        }
        if self.file_drop.hovered() && self.file_drop_refusal().is_none() {
            p.outline(Rect::new(1.0, 1.0, w - 2.0, h - 2.0), 0.0, pal.accent);
        }
        self.draw_file_drop_refusal(p, w, h);
        self.capture_shots(cx, p, damage, w, h);
        #[cfg(target_os = "macos")]
        self.finish_mac_web_cover(cx, p, w, h);
        #[cfg(not(target_os = "macos"))]
        self.finish_web_cover(cx, p, w, h);
        // what the kit still moves is drawn again, at the animator's next frame
        if let Some((r, at)) = kit::end_frame() { cx.animating(r); cx.anim().wake_at(at); }
        // the HTML view in its slot (shown, parked under a popup, hidden)
        self.place_web(cx, &f);
        self.files_place_preview(cx, p.bmp, damage);
        // a switch the automation watches (`switch-state watch`): what this frame showed
        self.note_switch_frame();
        // the frame recorder (`rec start`, automation only): the bitmap as this call leaves it
        if super::framerec::recording() {
            super::framerec::frame(cx.now(), [damage.x, damage.y, damage.w, damage.h], p.bmp.width, p.bmp.height, &p.bmp.pixels);
        }
    }
}

/// The hex of the light page for these colours (a dark theme uses Light's).
fn interrupts_assistant_link_check(event: &Event) -> bool {
    matches!(event, Event::Key(_) | Event::Text(_) | Event::Preedit(_) | Event::MenuKey { .. }
        | Event::Action(_) | Event::Press { .. } | Event::FilesDropped(_) | Event::Focus(false))
}

/// The keyboard's Menu key (`Event::MenuKey`, toolkit #192) as the Shift+F10 it stands for: every
/// keyboard menu mdmail opens on Shift+F10 opens on it too, held keys alike (`repeat` is kept).
fn menu_key_as_shift_f10(event: Event) -> Event {
    match event {
        Event::MenuKey { repeat, .. } => Event::Key(KeyPress { name: Some(KeyName::F(10)), mods: Mods { shift: true, ..Mods::default() }, text: None, repeat }),
        e => e,
    }
}

/// The host timer of the folder tree's scrollbar repeat.
const TREE_BAR_TIMER: &str = "mdmail.tree.bar";

/// A held Enter, Space or access key cannot choose a second action in an open menu.
const FOLDER_PICKER_TIMER: &str = "mdmail.field.folder-picker";

fn held_menu_key(name: &KeyName, repeat: bool) -> bool {
    repeat && matches!(name, KeyName::Enter | KeyName::Space | KeyName::Char(_))
}

/// Shift+F10 with neither Ctrl nor Alt: the keyboard's context-menu key.
/// What Shift+F10 (or the Menu key) opens in the message list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListMenuKey {
    /// The cursor row's Actions menu, for that row alone (the keyboard is on its Actions button).
    RowActions(usize),
    /// The right-click rule (`context_key`): the selection when the cursor row is in it.
    Context,
    Nothing,
}

/// The menu key's target in the list: on a row's Actions button that row's own menu, as Enter
/// on it opens; on the list the right-click rule.
fn list_menu_key_target(focus: Option<Fid>, cursor: Option<usize>) -> ListMenuKey {
    match (focus, cursor) {
        (Some(Fid::RowActions), Some(i)) => ListMenuKey::RowActions(i),
        (Some(Fid::List), _) => ListMenuKey::Context,
        _ => ListMenuKey::Nothing,
    }
}

pub(super) fn is_shift_f10(k: &KeyPress) -> bool { k.name == Some(KeyName::F(10)) && k.mods.shift && !k.mods.ctrl && !k.mods.alt }

/// An input that is a reader gesture (`Reader::bump_gesture`), counted at `Shell::event`'s top,
/// before any handler: every pointer press and wheel, every key and every typed text, except the
/// menu request itself (Shift+F10, which reads the target), a modifier alone and Ctrl+C (copying
/// keeps the target).
/// A key that acts on a message: the mail actions (reply, delete, move, flag, mark...) as
/// `shortcuts` resolves them in Mail, and the menu of the message (Shift+F10). A message waiting
/// for its page opens first, so the action is on it. Every other key (moving through the list,
/// next unread, Back and Escape, scrolling, search) goes to its handler with the message on screen
/// open; one that opens or selects another message gives the waiting one up.
pub(super) fn key_acts_on_message(k: &KeyPress, ctx: crate::shortcuts::Ctx) -> bool {
    use crate::shortcuts::{self as keys, Action};
    let Some(name) = &k.name else { return false };
    if is_shift_f10(k) { return !ctx.typing; }
    matches!(keys::resolve_key(keys::Place::Mail, ctx, name, k.mods), Action::Mail(_))
}

fn gesture_input(event: &Event) -> bool {
    match event {
        Event::Press { .. } | Event::Wheel { .. } | Event::Preedit(_) => true,
        Event::Text(t) => t.chars().any(|c| !c.is_control()),
        Event::Key(k) => match &k.name {
            None => false,
            Some(KeyName::Char('c' | 'C')) if k.mods.ctrl && !k.mods.alt && !k.mods.shift => false,
            Some(_) => !is_shift_f10(k),
        },
        _ => false,
    }
}

// Outer None keeps the last native area while a plain body temporarily has no drawn caret.
// The rich body's host composition is explicitly disabled when it loses input.
fn body_ime_update(caret: Option<Rect>, rich: bool, rich_has_input: bool) -> Option<Option<Rect>> {
    if rich { Some(caret.filter(|_| rich_has_input)) } else { caret.map(Some) }
}

/// How long a theme change waits for the open page to draw in its new colours (R3) before the
/// window changes without it. The page takes about 135 ms (audit R3).
const THEME_HOLD: std::time::Duration = std::time::Duration::from_millis(300);
const THEME_HOLD_TIMER: &str = "mdmail.theme-hold";

fn light_page_hex(col: &Colours) -> String {
    let p = if col.pal.dark { crate::ui::metrics::branded(false).page } else { col.pal.page };
    format!("#{:02x}{:02x}{:02x}", p[0], p[1], p[2])
}

#[cfg(test)]
mod list_menu_key_tests {
    use super::{list_menu_key_target, Fid, ListMenuKey};

    /// A, B, C checked, the cursor on B, the keyboard on B's Actions button: Shift+F10 / the Menu
    /// key open B's own Actions menu (what Enter there opens), never the whole selection's.
    #[test]
    fn the_menu_key_on_an_actions_button_is_that_rows_alone() {
        assert_eq!(list_menu_key_target(Some(Fid::RowActions), Some(1)), ListMenuKey::RowActions(1));
        assert_eq!(list_menu_key_target(Some(Fid::List), Some(1)), ListMenuKey::Context, "on the list: the right-click rule");
        assert_eq!(list_menu_key_target(Some(Fid::RowActions), None), ListMenuKey::Nothing);
        assert_eq!(list_menu_key_target(Some(Fid::Reader), Some(1)), ListMenuKey::Nothing);
        assert_eq!(list_menu_key_target(None, Some(1)), ListMenuKey::Nothing);
    }
}

#[cfg(test)]
mod light_page_tests {
    use super::*;

    #[test]
    fn the_mail_page_follows_warm_and_cool_from_the_start() {
        let warm = Colours::resolve("warm", Some(false), "theme", "");
        assert_eq!(light_page_hex(&warm), "#fbf8f3");
        crate::mailview::set_light_page(&light_page_hex(&warm));
        assert_eq!(crate::mailview::light_page(), "#fbf8f3");
        let cool = Colours::resolve("cool", Some(false), "theme", "");
        assert_eq!(light_page_hex(&cool), "#f9fbfd");
        // a dark theme keeps Light's page for light mode
        let dark = Colours::resolve("dark", Some(true), "theme", "");
        assert_eq!(light_page_hex(&dark), light_page_hex(&Colours::resolve("light", Some(false), "theme", "")));
    }
}

fn toast_first(modal: bool, popup_owns_pointer: bool) -> bool { !modal && !popup_owns_pointer }

#[cfg(test)]
mod tests {
    /// Round 10: the gesture count is taken at the window's one input entry, so a palette command
    /// (Ctrl+K, typing, Enter) or a chord (Ctrl+U) counts as plain keys do; only the menu request,
    /// a modifier alone and Ctrl+C leave an earlier press in a card's text the latest gesture.
    #[test]
    fn every_input_but_the_menu_request_a_lone_modifier_and_copy_is_a_gesture() {
        use super::*;
        let key = |name: Option<KeyName>, mods: Mods| Event::Key(KeyPress { name, mods, text: None, repeat: false });
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let shift = Mods { shift: true, ..Default::default() };
        for k in ['k', 'u', 'r'] { assert!(gesture_input(&key(Some(KeyName::Char(k)), ctrl)), "Ctrl+{k}"); }
        assert!(gesture_input(&key(Some(KeyName::Enter), Mods::default())));
        assert!(gesture_input(&key(Some(KeyName::Escape), Mods::default())));
        assert!(gesture_input(&key(Some(KeyName::Right), shift)));
        assert!(gesture_input(&Event::Text("s".into())));
        assert!(!gesture_input(&key(Some(KeyName::F(10)), shift)), "the menu request reads the target");
        assert!(!gesture_input(&key(None, shift)), "a modifier alone");
        assert!(!gesture_input(&key(Some(KeyName::Char('c')), ctrl)), "copying keeps the target");
        assert!(!gesture_input(&Event::Text("\u{3}".into())));
    }

    #[test]
    fn pr65_7_check_restore_suppresses_automatic_receipts() {
        use super::*;
        let client = Arc::new(jmap::Client::fake("https://mx.example.test", "restore-reader", &[], |_| unreachable!()));
        let message = json!({
            "id": "restore-reader-receipt",
            "keywords": {},
            "from": [{"email": "sender@example.test"}],
            "headers": [{"name": "Disposition-Notification-To", "value": "sender@example.test"}],
        });
        let prefs = Arc::new(json!({"readReceiptResponse": "always"}).as_object().unwrap().clone());
        let id = message["id"].as_str().unwrap();
        let followup = |mode: OpenMode| {
            crate::reader::loaded(client.clone(), &message, id, &prefs, mode.selection_starts_read_and_receipt())
        };
        assert!(followup(OpenMode::Activate).auto_receipt.is_some(), "a normal open is eligible to send");
        assert!(followup(OpenMode::RestoreChecks).auto_receipt.is_none(), "restoring the reader must not queue a receipt");
    }

    #[test]
    fn the_reader_acts_in_the_scope_its_label_shows_and_a_toolbar_press_keeps_it() {
        use super::*;
        use super::reading::ReaderScope;
        let _s = crate::settings::CacheScope::new();
        mail::install_mailboxes("acc", "acc", vec![json!({"id": "inbox", "role": "inbox", "name": "Inbox"}), json!({"id": "trash", "role": "trash", "name": "Trash"})]);
        let pay = |id: &str, minute: u32, boxes: &str| {
            let mut row = json!({"id": id, "threadId": format!("t-{id}"), "from": [{"email": "no.reply@pay.example.net"}],
                "subject": "Payment edited", "receivedAt": format!("2024-06-15T12:{minute:02}:00Z"),
                "mailboxIds": {boxes: true}, "keywords": {"$seen": true}});
            crate::thread_rows::attach(&mut row, Vec::new(), "me@example.test");
            row
        };
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        mail::set_rows_for_test(true, vec![pay("m6", 9, "inbox"), pay("m7", 8, "inbox"), pay("m8", 7, "inbox")]);
        sh.mlist.replace(mail::list_rows());
        let thread = mail::similar_thread("m6").unwrap();
        let (cards, _) = super::thread_web::cards_of("m6", &thread);
        sh.reader.guard.begin("m6");
        sh.reader.shown = rp::Shown::Ready;
        sh.reader.conv = Some(crate::ui::thread_view::Conv::new(cards, "m6"));
        sh.reader.similar = true;
        assert!(sh.reader_shown(), "the reader is on screen in this test");
        // the keyboard is not in the cards: the whole group, labelled so
        assert!(matches!(sh.reader_scope(), Some(ReaderScope::Group { ref row, n: 3, .. }) if row == "m6"));
        assert_eq!(sh.reader_scope_label().as_deref(), Some("All 3"));
        assert_eq!(sh.palette_mail_target(), Some((false, vec!["m6".to_string(), "m7".to_string(), "m8".to_string()])),
            "the palette's commands take the whole group, as the toolbar");
        // only the oldest starred: the toolbar's Star shows and does Unstar for the group
        mail::patch_local(&["m8".into()], |m| m["keywords"]["$flagged"] = json!(true));
        assert!(sh.reader_tool_state().0, "the group's star reads every member, as its action does");
        // the ring on the middle card: that message, labelled so
        sh.focus.focus(Fid::Reader);
        sh.reader.kb_focus = true;
        sh.reader.conv.as_mut().unwrap().focus = 1;
        assert_eq!(sh.reader_scope(), Some(ReaderScope::Card("m7".into())));
        assert_eq!(sh.reader_scope_label().as_deref(), Some("This message"));
        assert!(!sh.reader_tool_state().0, "m7 alone is not starred");
        assert_eq!(sh.palette_mail_target(), Some((false, vec!["m7".to_string()])), "the palette's commands take the ring's card too");
        // the ring's card out of view (a smaller window, a scroll): it is no target anywhere. The
        // one resolver refuses it, so the keys (`ring_card`), the keyboard menu, the palette and
        // the toolbar all take the group, as its label says
        sh.reader.set_test_view(mdshared_ui::gfx::Rect::new(0.0, 0.0, 400.0, 200.0));
        sh.reader.set_test_card_geometry(vec![(0, 0.0, 30.0, 60.0), (1, 400.0, 430.0, 600.0), (2, 610.0, 640.0, 700.0)]);
        assert!(sh.reader.kb_focus && !sh.reader.ring_in_view());
        assert_eq!(sh.ring_target(), None);
        assert_eq!(sh.ring_card(), None, "a key never acts on a card that cannot be seen");
        assert!(matches!(sh.reader_scope(), Some(ReaderScope::Group { .. })));
        assert_eq!(sh.reader_scope_label().as_deref(), Some("All 3"));
        assert_eq!(sh.palette_mail_target(), Some((false, vec!["m6".to_string(), "m7".to_string(), "m8".to_string()])));
        // in view again (the window grew back): the card is the target again
        sh.reader.set_test_card_geometry(vec![(0, 0.0, 30.0, 60.0), (1, 68.0, 98.0, 130.0), (2, 138.0, 170.0, 700.0)]);
        assert_eq!(sh.ring_card(), Some((1, "m7".to_string())));
        assert_eq!(sh.reader_scope(), Some(ReaderScope::Card("m7".into())));
        sh.reader.set_test_card_geometry(Vec::new());
        assert!(sh.focus_in_reader());
        sh.focus.focus(Fid::ReaderTool(Tool::More));
        assert!(sh.focus_in_reader(), "a toolbar button is the reader's: closing it gives the list the keyboard");
        // the keyboard on the list: the palette and the chords take the list's rows, not the reader
        sh.focus.focus(Fid::List);
        assert!(sh.mail_commands_use_list(), "the list has the keyboard");
        sh.focus.focus(Fid::Reader);
        assert!(!sh.mail_commands_use_list());
        // the ring's card's one-message rows serve the card: its own message
        assert_eq!(sh.scope_message("m7").map(|m| m["id"].clone()), Some(json!("m7")));
        // a pointer press on Archive keeps the ring (scope, label and toolbar stay through the
        // release) and its click acts on m7 alone
        sh.press_began(Target::Tool(Tool::Archive));
        assert!(sh.reader.kb_focus, "a toolbar press keeps the ring");
        assert_eq!(sh.rx.press_scope, Some((Tool::Archive, ReaderScope::Card("m7".into()))));
        assert_eq!(sh.reader_scope_label().as_deref(), Some("This message"), "the label does not flip under the press");
        // a press elsewhere in the reader takes the ring away
        sh.press_began(Target::Part(rp::Part::Star));
        assert!(!sh.reader.kb_focus && sh.rx.press_scope.is_none());
        assert!(matches!(sh.reader_scope(), Some(ReaderScope::Group { .. })));
        // the ring on a folded divider is no one message: the whole group
        sh.reader.kb_focus = true;
        let mut five = Vec::new();
        for (i, id) in ["d1", "d2", "d3", "d4"].iter().enumerate() {
            five.push(crate::ui::thread_view::Card { id: id.to_string(), received: format!("2024-06-15T11:0{i}:00Z"), ..Default::default() });
        }
        let (mut cards, _) = super::thread_web::cards_of("m6", &thread);
        cards.extend(five);
        let mut conv = crate::ui::thread_view::Conv::new(cards, "m6");
        while !matches!(conv.focus_entry(), crate::ui::thread_view::Entry::More { .. }) { assert!(conv.step(false), "a divider above"); }
        sh.reader.conv = Some(conv);
        assert!(matches!(sh.reader_scope(), Some(ReaderScope::Group { .. })), "never the open message for a divider");
        // an ordinary conversation: the ring's card is the scope too (the toolbar acts where the
        // keyboard is), with no group label
        sh.reader.similar = false;
        let (cards, _) = super::thread_web::cards_of("m6", &thread);
        let mut conv = crate::ui::thread_view::Conv::new(cards, "m6");
        conv.focus = 0;
        sh.reader.conv = Some(conv);
        assert_eq!(sh.reader_scope(), Some(ReaderScope::Card("m8".into())));
        assert_eq!(sh.reader_scope_label(), None);
        // a group's stack shows all its messages, in Trash too (a tag's view): the stack and the
        // scope are the row's
        let trashed: Vec<_> = thread.iter().map(|m| { let mut m = m.clone(); m["mailboxIds"] = json!({"trash": true}); m }).collect();
        assert_eq!(sh.conv_visible("m6", &trashed).0.len(), 3);
        mail::forget_list();
        mail::install_mailboxes("", "", Vec::new());
    }

    #[test]
    fn a_menu_or_a_drag_from_the_list_remembers_the_groups_it_started_on() {
        use super::*;
        let _s = crate::settings::CacheScope::new();
        let pay = |id: &str, minute: u32, pinned: bool| {
            let mut row = json!({"id": id, "threadId": format!("t-{id}"), "from": [{"email": "no.reply@pay.example.net"}],
                "subject": "Payment edited", "receivedAt": format!("2024-06-15T12:{minute:02}:00Z"),
                "mailboxIds": {"inbox": true}, "keywords": {"$seen": true, "$pinned": pinned}});
            crate::thread_rows::attach(&mut row, Vec::new(), "me@example.test");
            row
        };
        let mut sh = Shell::new(true);
        mail::set_rows_for_test(true, vec![pay("m6", 9, true), pay("m7", 8, false), pay("m8", 7, false)]);
        sh.mlist.replace(mail::list_rows());
        // a menu opened on m6 alone, and a drag of the group of two
        sh.set_menu_targets(vec!["m6".into()], true);
        assert!(sh.drag_press(10.0, 10.0, 1, Mods::default(), Rect::new(0.0, 0.0, 300.0, 78.0)));
        assert!(mail::frozen_holds(&sh.rx.menu_frozen) && mail::frozen_holds(&sh.fm.drag_frozen));
        // m6 unpinned meanwhile: the three are one row now; neither the menu nor the drop acts
        mail::patch_local(&["m6".into()], |m| m["keywords"]["$pinned"] = json!(false));
        sh.mlist.rebuild(mail::list_rows());
        assert!(!mail::frozen_holds(&sh.rx.menu_frozen), "the menu's Archive would take three");
        assert!(!mail::frozen_holds(&sh.fm.drag_frozen), "the drop would take one");
        // a menu of the reader (not the list's rows) has nothing to hold
        sh.set_menu_targets(vec!["m6".into()], false);
        assert!(mail::frozen_holds(&sh.rx.menu_frozen));
        mail::forget_list();
    }

    #[test]
    fn pr65_9_saved_reader_expires_with_its_list_generation() {
        use super::*;
        let mut sh = Shell::new(true);
        let first = mail::start_list(json!({"inMailbox": "inbox"}));
        sh.mlist.replace(vec![mail::Mail { id: "retained".into(), ..Default::default() }]);
        sh.checks_return = Some(CheckedReader {
            generation: first.generation, id: "retained".into(), conversation: None, scroll: 0.0,
        });
        assert_eq!(sh.retained_check_reader(), Some("retained"));

        let second = mail::start_list(json!({"inMailbox": "archive"}));
        assert_ne!(second.generation, first.generation);
        // A message may be in both scopes. Its presence does not make the old reader current.
        assert!(sh.mlist.index_of("retained").is_some());
        assert_eq!(sh.retained_check_reader(), None);
    }

    #[test]
    fn pr69_r6_26_visible_toast_gets_pointer_before_composer() {
        assert!(super::toast_first(false, false), "an open mail composer is below the toast");
        assert!(!super::toast_first(false, true), "a covering popup still owns the pointer");
        let events = include_str!("window.rs").split("impl App for Shell").nth(1).unwrap();
        assert!(events.find("self.toast_event(cx, &event)").unwrap() < events.find("self.composer_event(cx, &event)").unwrap());
    }
    #[test]
    fn a_dialog_that_opens_mid_drag_lets_go_of_the_list_and_tree_bars() {
        use super::*;
        use super::folder_menu::Ask;
        let mut sh = Shell::new(true);
        let ext = kit::scroll::Extent { area: Rect::new(300.0, 0.0, 6.0, 400.0), content: 4000.0, view: 400.0, offset: 0.0 };
        let (_, thumb) = ext.bar().unwrap();
        let now = std::time::Instant::now();
        assert!(sh.mlist.bar.press(ext, thumb.cx(), thumb.cy(), now).taken);
        assert!(sh.tree_bar.press(ext, thumb.cx(), thumb.cy(), now).taken);
        assert_eq!(sh.scrollbars_blocked(), None, "nothing over them: the drag goes on");
        assert!(sh.mlist.bar.holding() && sh.tree_bar.holding());
        sh.ask_open(Ask::CancelSend { row: "r".into(), submission: "s".into() });
        assert_eq!(sh.scrollbars_blocked(), Some(true));
        assert!(!sh.mlist.bar.holding() && !sh.tree_bar.holding(), "the dialog has the pointer now");
        assert!(sh.mlist.bar.pointer_move(ext, thumb.cx(), thumb.cy() + 100.0).offset.is_none(), "a move no longer scrolls");
    }

    #[test]
    fn back_to_the_mail_page_scrolls_to_the_top_only_for_mail_that_arrived() {
        use super::*;
        // `switch_view` is what `set_view` and the Settings' close run, and `open_calendar` is
        // the rail's Calendar entry: the switches below are the pages' own code paths (the
        // toolkit's `Cx` has no test harness, so `set_view` itself is not callable here).
        let rows = |first: &str, pinned: usize| (0..30).map(|k| crate::mail::Mail {
            id: if k == 0 { first.into() } else { format!("m{k}") },
            header: if k == 0 { "Today".into() } else { String::new() },
            sender: "Ada".into(),
            pinned: k < pinned,
            ..Default::default()
        }).collect::<Vec<_>>();
        let with_new_above = |base: Vec<crate::mail::Mail>, id: &str| {
            let mut v = base;
            v.insert(0, crate::mail::Mail { id: id.into(), header: "Today".into(), sender: "Ada".into(), ..Default::default() });
            v
        };
        let mut sh = Shell::new(true);
        sh.mlist.set_view(400.0);
        sh.mlist.replace(rows("old", 0));
        sh.mlist.set_scroll(300.0);

        // Mail → Calendar (the rail's own entry) → Mail, nothing arrived: the place stays
        sh.open_calendar();
        assert!(!sh.switch_view(RailItem::Mail));
        assert_eq!(sh.mlist.scroll(), 300.0, "no mail while away: the place stays");
        assert_eq!(sh.left_rows, None, "the snapshot went with the return");

        // Mail → Calendar, mail arrives above while away → Mail: back to the top
        sh.open_calendar();
        sh.mlist.replace(with_new_above(rows("old", 0), "new"));
        sh.mlist.set_scroll(300.0);
        assert!(sh.switch_view(RailItem::Mail), "mail arrived above the row it showed: it scrolls");
        assert_eq!(sh.mlist.scroll(), 0.0);

        // Mail → Settings (the rail switch) → Mail, a row the page showed moved above the
        // rest while away (read elsewhere, an unread-first re-sort): known rows moving is
        // not new mail, the place stays
        sh.mlist.replace(rows("u", 0));
        sh.mlist.set_scroll(300.0);
        sh.switch_view(RailItem::Settings);
        let mut resorted = rows("u", 0);
        resorted.rotate_left(4);
        sh.mlist.replace(resorted);
        sh.mlist.set_scroll(200.0);
        assert!(!sh.switch_view(RailItem::Mail), "known rows re-sorted above are not new mail");
        assert_eq!(sh.mlist.scroll(), 200.0);

        // Mail → Settings → Mail, the row that was at the top deleted elsewhere and nothing
        // arrived: the place stays (the scan falls through to the next row it showed)
        sh.mlist.replace(rows("gone", 0));
        sh.mlist.set_scroll(300.0);
        sh.switch_view(RailItem::Settings);
        sh.mlist.replace(rows("gone", 0).into_iter().skip(1).collect::<Vec<_>>());
        sh.mlist.set_scroll(200.0);
        assert!(!sh.switch_view(RailItem::Mail), "a row going away is not new mail");
        assert_eq!(sh.mlist.scroll(), 200.0);

        // Mail → Settings → Mail, the row that was at the top deleted elsewhere AND mail
        // arrived: the list comes back to its top
        sh.mlist.replace(rows("gone", 0));
        sh.mlist.set_scroll(300.0);
        sh.switch_view(RailItem::Settings);
        sh.mlist.replace(with_new_above(rows("gone", 0).into_iter().skip(1).collect(), "new"));
        sh.mlist.set_scroll(200.0);
        assert!(sh.switch_view(RailItem::Mail), "mail arrived past a deleted row: it scrolls");
        assert_eq!(sh.mlist.scroll(), 0.0);

        // pinned rows keep their place above everything: mail arriving below them scrolls too
        sh.mlist.replace(rows("p", 3));
        sh.mlist.set_scroll(300.0);
        sh.switch_view(RailItem::Files);
        let mut under = rows("p", 3);
        under.insert(3, crate::mail::Mail { id: "under".into(), header: String::new(), sender: "Ada".into(), ..Default::default() });
        sh.mlist.replace(under);
        sh.mlist.set_scroll(300.0);
        assert!(sh.switch_view(RailItem::Mail), "mail under the pinned rows is new all the same");
        assert_eq!(sh.mlist.scroll(), 0.0);

        // Mail → Contacts → Calendar → Mail: the hop between the two pages keeps the snapshot
        sh.mlist.replace(rows("top", 0));
        sh.mlist.set_scroll(100.0);
        sh.switch_view(RailItem::Contacts);
        sh.open_calendar();
        sh.mlist.replace(with_new_above(rows("top", 0), "newer"));
        sh.mlist.set_scroll(80.0);
        assert!(sh.switch_view(RailItem::Mail), "Calendar in between keeps the mail page's snapshot");
        assert_eq!(sh.mlist.scroll(), 0.0);
    }

    #[test]
    fn a_rejected_session_restores_both_dirty_forms_only_to_the_same_login() {
        use super::*;
        let alice = Arc::new(jmap::Client::fake("https://mx.example.test", "alice", &[], |_| unreachable!()));
        let bob = Arc::new(jmap::Client::fake("https://mx.example.test", "bob", &[], |_| unreachable!()));
        for same_login in [true, false] {
            let mut sh = Shell::new(true);
            sh.session = Session::Live { client: alice.clone() };
            sh.view = RailItem::Calendar;
            let mut contact = super::super::contacts_page::Page::new();
            contact.start_new_for("Unsaved contact", "guest@example.test");
            sh.contacts.page = Some(contact);
            let (_, now) = sh.cal_today();
            let mut calendar = sh.cal_new_page();
            let mut event = super::super::calendar_editor::Editor::new_event(now, now + chrono::Duration::hours(1), false,
                &[], vec![], "Etc/UTC".into(), None);
            event.set_title("Unsaved event");
            event.busy = true;
            calendar.editor = Some(event);
            sh.cal.page = Some(calendar);
            sh.suspend_rejected_editors();
            sh.cal_reset();
            sh.contacts_reset();
            sh.session = Session::SignIn("Sign in again".into());
            assert!(sh.cal.page.as_ref().unwrap().editor.is_none());
            assert!(!sh.contacts.page.as_ref().unwrap().editing());

            let login = if same_login { &alice } else { &bob };
            sh.session = Session::Live { client: login.clone() };
            let view = sh.restore_rejected_editors(login.login_key());
            if !same_login {
                assert!(view.is_none());
                assert!(sh.cal.page.as_ref().unwrap().editor.is_none());
                assert!(!sh.contacts.page.as_ref().unwrap().editing());
                assert!(sh.status.contains("waiting in the original account"));
                assert!(sh.rejected_editors.contains_key(alice.login_key()));
                sh.session = Session::Live { client: alice.clone() };
                assert!(matches!(sh.restore_rejected_editors(alice.login_key()), Some(RailItem::Calendar)));
            } else {
                assert!(matches!(view, Some(RailItem::Calendar)));
            }
            assert!(sh.rejected_editors.is_empty());
            let editor = sh.cal.page.as_ref().unwrap().editor.as_ref().unwrap();
            assert_eq!(editor.form().title, "Unsaved event");
            assert!(!editor.busy);
            let super::super::contacts_page::Act::Save(job) = sh.contacts.page.as_mut().unwrap().save() else { panic!("expected the restored contact"); };
            assert_eq!(job.form.given, "Unsaved contact");
        }

    }

    #[test]
    fn a_plain_composer_keeps_ime_while_its_menu_or_busy_state_owns_input() {
        use super::*;
        let first = Rect::new(10.0, 11.0, 1.0, 16.0);
        let next = Rect::new(21.0, 23.0, 1.0, 16.0);
        assert_eq!(body_ime_update(Some(first), false, true), Some(Some(first)));
        assert_eq!(body_ime_update(Some(next), false, false), Some(Some(next)));
        assert_eq!(body_ime_update(None, false, false), None);
        assert_eq!(body_ime_update(Some(next), true, false), Some(None));
    }

    #[test]
    fn cancelling_a_switch_keeps_the_visible_contacts_worker_current() {
        use super::*;
        let mut sh = Shell::new(true);
        let a = Arc::new(jmap::Client::fake("https://mx.example.test/A", "same", &[], |_| Ok(Vec::new())));
        let b = Arc::new(jmap::Client::fake("https://mx.example.test/B", "same", &[], |_| Ok(Vec::new())));
        sh.session = Session::Live { client: a.clone() };
        sh.contacts.loading = true;
        sh.sender_identities_loading = true;
        sh.switching = true;
        assert!(sh.is_live(&a), "the contacts and identity completions can settle during the switch");
        assert!(!sh.is_live(&b));
        if sh.is_live(&a) {
            sh.contacts.loading = false;
            sh.sender_identities_loading = false;
        }
        sh.finish_account_transition();
        assert!(sh.is_live(&a));
        assert!(!sh.contacts.loading && !sh.sender_identities_loading);
    }

    #[test]
    fn hidden_reader_is_context_but_the_list_owns_mail_commands() {
        use super::*;
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.pane_off = false;
        sh.responsive = layout::Responsive::at(1280.0);
        sh.mlist.replace(vec![
            mail::Mail { id: "open".into(), ..Default::default() },
            mail::Mail { id: "highlighted".into(), ..Default::default() },
        ]);
        sh.reader.guard.begin("open");
        sh.mlist.select_id("highlighted");
        assert!(!sh.mail_commands_use_list());
        assert_eq!(sh.targets(false), ["open"]);

        sh.responsive = sh.responsive.resized(700.0);
        assert!(sh.mail_commands_use_list());
        assert_eq!(sh.targets(sh.mail_commands_use_list()), ["highlighted"]);
        assert!(sh.targets(false).is_empty());
        assert_eq!(sh.reader.guard.current(), Some("open"));
        sh.view = RailItem::Files;
        assert!(!sh.mail_commands_use_list());
        assert!(sh.targets(false).is_empty());
    }

    #[test]
    fn a_compact_list_star_refreshes_the_retained_reader_header() {
        use super::*;
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.responsive = layout::Responsive::at(700.0);
        let m = json!({"id": "retained-star", "subject": "A message", "keywords": {}});
        let load = mail::start_list(json!({}));
        assert!(mail::restore_rows(load.generation, &[(0, m.clone())]));
        sh.reader.opening("retained-star", Some(&m), &[]);
        assert!(!sh.reader.head.as_ref().unwrap().flagged);
        assert!(sh.command_reader_id().is_none());

        let ids = vec!["retained-star".to_string()];
        mail::apply_local(&ids, "star", "", "", &ids);
        sh.refresh_retained_header();
        sh.responsive = sh.responsive.resized(1280.0);
        assert!(sh.reader.head.as_ref().unwrap().flagged);
        assert_eq!(sh.reader.guard.current(), Some("retained-star"));
    }

    #[test]
    fn explicit_row_activation_can_promote_the_current_draft_preview() {
        use super::*;
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.pane_off = false;
        sh.mlist.replace(vec![mail::Mail { id: "draft".into(), ..Default::default() }]);
        sh.mlist.select_id("draft");
        sh.reader.guard.begin("draft");
        sh.rx.msg = Some(Arc::new(json!({
            "id": "draft", "keywords": {"$draft": true},
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "Editable draft text."}},
        })));
        assert_eq!(sh.selected_draft_preview(), None);
        sh.rx.layout_preview = true;
        assert_eq!(sh.selected_draft_preview(), Some("draft"));
        sh.reader.guard.begin("different");
        assert_eq!(sh.selected_draft_preview(), None);
    }

    #[test]
    fn move_picker_owned_by_the_reader_is_dismissed_on_back() {
        use super::*;
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.reading = true;
        let picker = |owner| winmenu::WinMenu::picker(
            Item::new(Pick::Do(reading::Cmd::Move), "Move to"), reading::folder_picker([], None), Rect::default(), owner, false,
        );
        sh.menu = Some(picker(winmenu::PickerOwner::Reader));
        assert!(sh.modal_open());
        assert!(!sh.non_reader_modal());
        assert!(sh.reader_can_go_back());
        sh.dismiss_reader_overlays();
        assert!(sh.menu.is_none());

        sh.menu = Some(picker(winmenu::PickerOwner::Other));
        assert!(sh.non_reader_modal());
        sh.dismiss_reader_overlays();
        assert!(sh.menu.is_some());
    }

    #[test]
    fn reader_back_shortcut_ignores_composer_and_other_views() {
        use super::*;
        let alt_left = if mdshared_ui::keys::MAC {
            KeyPress { name: Some(KeyName::Char('[')), mods: Mods { ctrl: true, ..Mods::default() }, text: None, repeat: false }
        } else {
            KeyPress { name: Some(KeyName::Left), mods: Mods { alt: true, ..Mods::default() }, text: None, repeat: false }
        };
        assert!(!reader_back_chord(&KeyPress { mods: Mods { shift: true, ..alt_left.mods }, ..alt_left.clone() }));
        assert!(reader_back_chord(&alt_left));
        assert!(!reader_back_chord(&KeyPress { mods: Mods::default(), ..alt_left.clone() }));
        assert!(full_reader_back(RailItem::Mail, true, false));
        assert!(!full_reader_back(RailItem::Mail, true, true));
        assert!(!full_reader_back(RailItem::Mail, false, false));
        assert!(!full_reader_back(RailItem::Files, true, false));
    }

    /// The help's Esc "Close / Deselect" in the split layout: from the list or the reader, with
    /// something open; not in the full reader or the list alone (Back there), not with nothing
    /// open, not from elsewhere, not for a held key.
    #[test]
    fn escape_in_the_split_layout_closes_and_deselects() {
        use super::*;
        for f in [Fid::List, Fid::Reader, Fid::ReaderTool(Tool::Reply)] {
            assert!(split_escape_deselects(Some(f), true, true, false), "{f:?}");
        }
        assert!(!split_escape_deselects(Some(Fid::List), false, true, false), "not split");
        assert!(!split_escape_deselects(Some(Fid::List), true, false, false), "nothing open");
        assert!(!split_escape_deselects(Some(Fid::List), true, true, true), "held");
        for f in [None, Some(Fid::Search), Some(Fid::Tree), Some(Fid::RowActions)] {
            assert!(!split_escape_deselects(f, true, true, false), "{f:?}");
        }
    }

    #[test]
    fn resizing_moves_focus_from_hidden_panes_and_preserves_visible_controls() {
        use super::*;
        assert_eq!(responsive_focus(Some(Fid::Reader), false, false, true), Some(Fid::List));
        assert_eq!(responsive_focus(Some(Fid::ReaderTool(Tool::More)), false, false, true), Some(Fid::List));
        assert_eq!(responsive_focus(Some(Fid::List), true, true, true), Some(Fid::Reader));
        assert_eq!(responsive_focus(Some(Fid::RowActions), true, true, true), Some(Fid::Reader));
        assert_eq!(responsive_focus(Some(Fid::EmptyAction), true, true, true), Some(Fid::Reader));
        assert_eq!(responsive_focus(Some(Fid::ReaderTool(Tool::Back)), true, false, false), Some(Fid::Reader));
        assert_eq!(responsive_focus(Some(Fid::Reader), true, false, false), Some(Fid::Reader));
        assert_eq!(responsive_focus(Some(Fid::Head), true, false, true), Some(Fid::Tree));
        assert_eq!(responsive_focus(Some(Fid::Search), false, false, true), Some(Fid::Search));
    }

    #[test]
    fn narrowing_keeps_the_reader_open_only_when_the_user_was_reading() {
        use super::*;
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.pane_off = false;
        sh.responsive = layout::Responsive::at(1280.0);
        let msg = json!({"id": "nl-1", "subject": "Twelve small tools", "keywords": {}});
        sh.reader.opening("nl-1", Some(&msg), &[]);
        sh.reader.shown = rp::Shown::Ready;
        // Simply selecting a message from the list does not count as reading it.
        assert!(!sh.reader_engaged);
        assert!(!sh.should_keep_reader_on_narrow());

        // Engaging the reader (scroll, click, selection, or keyboard focus) marks it for narrow.
        sh.engage_reader();
        assert!(sh.reader_engaged);
        assert!(sh.should_keep_reader_on_narrow());

        // Moving back to the list clears engagement.
        sh.clear_reader_engaged();
        assert!(!sh.should_keep_reader_on_narrow());

        // Focus into the reader engages; focus into the list clears.
        sh.focus.focus(Fid::Reader);
        sh.sync_reader_engagement_for_focus();
        assert!(sh.should_keep_reader_on_narrow());
        sh.focus.focus(Fid::List);
        sh.sync_reader_engagement_for_focus();
        assert!(!sh.should_keep_reader_on_narrow());

        // Empty or multi-selection summary never keeps the reader open on narrow.
        sh.engage_reader();
        sh.reader.shown = rp::Shown::Many(2);
        assert!(!sh.should_keep_reader_on_narrow());
        sh.reader.shown = rp::Shown::Empty;
        assert!(!sh.should_keep_reader_on_narrow());
    }

    #[test]
    fn narrow_back_reopen_pending_delayed_draft_and_removal_transitions() {
        use super::*;
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.responsive = layout::Responsive::at(600.0);

        // 1. NR-03a: Back during an in-flight load must close & invalidate the pending load.
        let slow_msg = json!({"id": "slow-unread", "subject": "Slow", "keywords": {}});
        let pending_seq = sh.reader.opening("slow-unread", Some(&slow_msg), &[]);
        assert_eq!(sh.reader.shown, rp::Shown::Loading);
        sh.reading = true;
        sh.reader_engaged = true;
        assert!(sh.leave_full_reader(), "in-flight load must not be retained on Back");
        sh.reader.clear(0);
        assert!(!sh.reader.landed(pending_seq, "slow-unread", Ok(&slow_msg), &[], true),
            "invalidated pending load must not land or activate after Back");
        assert!(sh.reader.guard.current().is_none());

        // 2. NR-03b: Back on a ready unread message retains scroll, cancels MarkRead, and
        //    reopening the same row re-triggers read activation while keeping scroll.
        let unread_msg = json!({
            "id": "unread-1", "subject": "Newsletter", "keywords": {},
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "Body text"}},
        });
        let load = mail::start_list(json!({}));
        assert!(mail::restore_rows(load.generation, &[(0, unread_msg.clone())]));
        let seq = sh.reader.opening("unread-1", Some(&unread_msg), &[]);
        assert!(sh.reader.landed(seq, "unread-1", Ok(&unread_msg), &[], true));
        sh.rx.msg = Some(Arc::new(unread_msg.clone()));
        sh.reader.scroll.set_view((495.0, 600.0));
        sh.reader.scroll.set_content((495.0, 2000.0));
        sh.reader.scroll.set_offset((0.0, 420.0));
        sh.reader.mark.arm("unread-1");
        sh.timers.arm_in(Timer::MarkRead, std::time::Instant::now(), Duration::from_secs(3));
        sh.reading = true;
        sh.reader_engaged = true;

        assert!(!sh.leave_full_reader(), "ready message is retained on Back");
        assert!(!sh.reading && !sh.reader_engaged);
        assert!(!sh.timers.is_armed(Timer::MarkRead), "delayed mark cancelled on Back");
        assert!(sh.reader.mark.0.is_none(), "pending mark cleared on Back");
        assert_eq!(sh.reader.guard.current(), Some("unread-1"));
        assert_eq!(sh.reader.scroll.offset().1, 420.0, "reading scroll retained across Back");

        // Reopening the same row runs the full retained reopen path (metadata refresh + activation).
        let (unread, _plan) = sh.reopen_retained_metadata("unread-1").expect("same row reuses retained reader");
        assert!(unread, "unread message re-activates read policy on reopen");
        assert_eq!(sh.reader.scroll.offset().1, 420.0);

        // NR-03b + NR-11: Updating keywords & mailboxIds in the mail store while retained is
        // reconciled into cached conversation card `unread` flags and `rx.msg` on reopen.
        let mut conv = crate::ui::thread_view::Conv::new(vec![
            crate::ui::thread_view::Card { id: "unread-1".into(), unread: false, ..Default::default() },
        ], "unread-1");
        conv.cards[0].unread = false;
        sh.reader.conv = Some(conv);
        let updated = json!({
            "id": "unread-1", "subject": "Newsletter",
            "keywords": {"$mdnsent": true},
            "mailboxIds": {"junk-box": true},
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "Body text"}},
        });
        let load2 = mail::start_list(json!({}));
        assert!(mail::list_landed_local(load2.generation, crate::jmap::ListPage {
            emails: vec![updated], total: 1, ..Default::default()
        }).is_some());
        let (unread_after, _) = sh.reopen_retained_metadata("unread-1").expect("reopen retained thread");
        assert!(unread_after, "unread status comes from live mail store");
        assert!(sh.reader.conv.as_ref().unwrap().cards[0].unread, "NR-03b: card unread flag refreshed from live store");
        let cached = sh.rx.msg.as_ref().unwrap();
        assert_eq!(cached["keywords"]["$mdnsent"], true, "NR-11: rx.msg keywords reconciled before receipt check");
        assert_eq!(cached["mailboxIds"]["junk-box"], true, "NR-11: rx.msg mailboxIds reconciled before receipt check");
        sh.reader.conv = None;

        // Reopening a different row does not reuse the retained reader.
        assert!(sh.reopen_retained_metadata("other-row").is_none());

        // 3. Draft: never reused as a plain reader view; must route to composer open.
        let draft_msg = json!({"id": "draft-1", "subject": "Draft", "keywords": {"$draft": true}});
        let seq = sh.reader.opening("draft-1", Some(&draft_msg), &[]);
        assert!(sh.reader.landed(seq, "draft-1", Ok(&draft_msg), &[], true));
        sh.rx.msg = Some(Arc::new(draft_msg));
        assert!(sh.retained_reopen("draft-1").is_none(), "drafts must not bypass composer activation");

        // 4. NR-09: Removing the open message (Archive/Delete) closes and detaches the reader.
        sh.reading = true;
        sh.reader.clear(0);
        assert!(sh.leave_full_reader());
        assert!(!sh.reading && sh.reader.guard.current().is_none());
    }
    use super::{motion_policy, search_step, SearchStep, Timer, Timers};
    use std::time::{Duration, Instant};

    /// A held Enter, Space, digit or letter picks nothing in an open menu; the first press does,
    /// and the arrows and Escape repeat.
    #[test]
    fn a_held_key_chooses_nothing_in_a_menu() {
        use super::{held_menu_key, KeyName};
        for k in [KeyName::Enter, KeyName::Space, KeyName::Char('2'), KeyName::Char('h'), KeyName::Char('D')] {
            assert!(held_menu_key(&k, true), "{k:?} held");
            assert!(!held_menu_key(&k, false), "{k:?} pressed");
        }
        for k in [KeyName::Down, KeyName::Up, KeyName::Escape] { assert!(!held_menu_key(&k, true), "{k:?}"); }
    }

    /// The Menu key is Shift+F10 (toolkit #192), with or without other keys held, and a held
    /// Menu key stays a repeat (the menus open on the first press only).
    #[test]
    fn the_menu_key_is_shift_f10() {
        use super::{is_shift_f10, menu_key_as_shift_f10, Event, KeyName, KeyPress, Mods};
        for repeat in [false, true] {
            let Event::Key(k) = menu_key_as_shift_f10(Event::MenuKey { mods: Mods { ctrl: true, ..Mods::default() }, repeat }) else { panic!("not a key") };
            assert!(is_shift_f10(&k) && k.repeat == repeat && k.text.is_none(), "{k:?}");
        }
        // every other event goes through as it was
        let a = Event::Key(KeyPress { name: Some(KeyName::F(10)), mods: Mods::default(), text: None, repeat: false });
        assert!(matches!(menu_key_as_shift_f10(a), Event::Key(k) if !is_shift_f10(&k)));
        assert!(matches!(menu_key_as_shift_f10(Event::Text("x".into())), Event::Text(t) if t == "x"));
        assert!(!is_shift_f10(&KeyPress { name: Some(KeyName::F(10)), mods: Mods { shift: true, alt: true, ..Mods::default() }, text: None, repeat: false }));
    }

    #[test]
    fn the_reduce_motion_setting_picks_the_animators_policy() {
        use mdshared_ui::anim::Policy;
        assert_eq!(motion_policy("on"), Policy::Never);
        assert_eq!(motion_policy("off"), Policy::Always);
        assert_eq!(motion_policy("system"), Policy::System);
        assert_eq!(motion_policy(""), Policy::System);
    }

    #[test]
    fn pr66_9_narrow_tasks_keep_the_search_query_and_clear_control() {
        use super::{layout, Metrics, RailItem, Shell};
        use mdshared_ui::chrome;

        let mut shell = Shell::new(true);
        shell.view = RailItem::Calendar;
        shell.responsive.fold = true;
        let mut page = shell.cal_new_page();
        page.set_view(crate::ui::calendar_page::View::Tasks);
        page.query = "zzznotask".into();
        shell.cal.page = Some(page);
        shell.search.field_mut().set_text("zzznotask");

        let search = shell.layout_frame(440.0, 560.0, &Metrics::DEFAULT).search.expect("the active query has an editable field");
        let clear = shell.search.clear_rect(search).expect("the query can be cleared");
        assert!(search.contains(clear.cx(), clear.cy()));
        assert!(layout::caption(440.0, 2).x - search.right() >= chrome::DRAG_MIN);
        let full = shell.layout_frame(520.0, 560.0, &Metrics::DEFAULT).search.unwrap();
        assert_eq!(full, layout::search_rect(520.0, &Metrics::DEFAULT, 103.0).unwrap());
        shell.view = RailItem::Mail;
        assert!(shell.layout_frame(440.0, 560.0, &Metrics::DEFAULT).search.is_none());
    }

    #[test]
    fn pr66_14_title_search_dismisses_calendar_popups_before_editing() {
        use super::{Fid, RailItem, Shell};

        let mut shell = Shell::new(true);
        shell.view = RailItem::Calendar;
        shell.focus.add(Fid::Search);
        shell.search.field_mut().set_text("lake");
        let mut page = shell.cal_new_page();
        page.open_more();
        shell.cal.page = Some(page);

        shell.focus_title_search();
        assert_eq!(shell.focus.focused(), Some(Fid::Search));
        assert!(!shell.cal.page.as_ref().unwrap().popup_open(), "the title search closes More on focus");
        assert_eq!(shell.search.text(), "lake");

        shell.cal.page.as_mut().unwrap().open_more();
        assert!(!shell.escape_page_search(), "the first Escape is for the popup");
        assert!(!shell.cal.page.as_ref().unwrap().popup_open());
        assert_eq!(shell.search.text(), "lake");
        assert!(shell.escape_page_search());
        assert!(shell.search.text().is_empty());
    }

    #[test]
    fn pr66_19_search_cannot_take_focus_from_a_repeat_draft() {
        use super::{Fid, RailItem, Shell};
        use crate::ui::{calendar_page::View, task_panel::{TaskPanel, TextKey}, textin::{Field, Fields}};

        let mut shell = Shell::new(true);
        shell.view = RailItem::Calendar;
        shell.focus.add(Fid::Search);
        shell.focus.add(Fid::Calendar);
        shell.focus.focus(Fid::Calendar);
        let mut page = shell.cal_new_page();
        page.set_view(View::Tasks);
        let task = crate::cal_extra::TaskItem { id: "task".into(), title: "Book the lake house".into(), ..Default::default() };
        page.tasks.push(task.clone());
        page.select_task(Some(task.id.clone()));
        let mut panel = TaskPanel::new(&task, vec![], page.today, 1);
        panel.open_custom_repeat();
        let mut slots = panel.text_slots();
        let Field::Framed(interval) = &mut slots.iter_mut().find(|slot| slot.key == TextKey::N).unwrap().field else { panic!("interval field") };
        interval.field_mut().set_text("2");
        let draft = panel.custom_rule().unwrap();
        assert_eq!(draft.interval, 2);
        page.task_panel = Some(panel);
        shell.cal.page = Some(page);

        shell.focus_title_search();
        assert_eq!(shell.focus.focused(), Some(Fid::Calendar), "the dialog keeps the keyboard");
        let page = shell.cal.page.as_mut().unwrap();
        page.submit_search("piano".into(), 516.0);
        assert!(page.query.is_empty());
        assert_eq!(page.task_panel.as_ref().and_then(TaskPanel::custom_rule), Some(draft));
    }

    #[test]
    fn pr66_20_search_dismisses_task_title_and_notes_edit_menus() {
        use super::{Fid, RailItem, Shell};
        use crate::ui::{calendar_page::View, task_panel::{TaskPanel, TextKey}, textin::{Field, Fields}};
        use mdshared_ui::{gfx::{Gfx, Rect}, textfield::FieldOutcome};

        let mut shell = Shell::new(true);
        shell.view = RailItem::Calendar;
        shell.focus.add(Fid::Search);
        let mut page = shell.cal_new_page();
        page.set_view(View::Tasks);
        let mut task = crate::cal_extra::TaskItem::default();
        task.form.title = "Book the lake house".into();
        task.form.notes = "Deposit is 30%.".into();
        let mut panel = TaskPanel::new(&task, vec![], page.today, 1);
        let mut slots = panel.text_slots();
        let slot = slots.iter_mut().find(|slot| slot.key == TextKey::Title).unwrap();
        let Field::Framed(title) = &mut slot.field else { panic!("task title field") };
        let area = title.input_area(Rect::new(120.0, 150.0, 300.0, 40.0), 1.0);
        assert_eq!(slot.input.secondary_press(title.field_mut(), &mut Gfx::new(), area, (150.0, 170.0), std::time::Instant::now()), FieldOutcome::Focus);
        assert!(panel.text_menu_open());
        page.task_panel = Some(panel);
        shell.cal.page = Some(page);

        shell.focus_title_search();
        let panel = shell.cal.page.as_mut().unwrap().task_panel.as_mut().unwrap();
        assert!(!panel.text_menu_open(), "the title edit menu closes before search");
        panel.notes.open_context_menu_at((150.0, 300.0));
        assert!(panel.notes.menu_open());

        shell.focus_title_search();
        let panel = shell.cal.page.as_ref().unwrap().task_panel.as_ref().unwrap();
        assert!(!panel.notes.menu_open(), "the notes edit menu closes before search");
        assert_eq!(panel.form().title, task.form.title);
        assert_eq!(panel.form().notes, task.form.notes);
        assert_eq!(shell.focus.focused(), Some(Fid::Search));
    }

    #[test]
    fn pr66_16_calendar_search_width_grows_through_the_compact_transition() {
        use super::{layout, Metrics, RailItem, Shell};
        use mdshared_ui::chrome;

        let mut shell = Shell::new(true);
        shell.view = RailItem::Calendar;
        shell.responsive.fold = true;
        let mut previous: Option<mdshared_ui::gfx::Rect> = None;
        for width in 420..=620 {
            let w = width as f32;
            let frame = shell.layout_frame(w, 560.0, &Metrics::DEFAULT);
            let search = frame.search.expect("search stays visible");
            assert!(search.x >= 98.0);
            assert!(layout::caption(w, 2).x - search.right() >= chrome::DRAG_MIN);
            if width == 463 { assert!(search.w >= 171.0, "keep the existing compact query space"); }
            if let Some(prior) = previous {
                assert!(search.w >= prior.w, "search narrowed at {width} px: {} to {}", prior.w, search.w);
                assert!((search.x - prior.x).abs() <= 1.0, "search jumped at {width} px");
            }
            previous = Some(search);
        }
        assert_eq!(previous, layout::search_rect(620.0, &Metrics::DEFAULT, 103.0));
    }

    #[test]
    fn the_search_waits_for_the_typing_to_pause() {
        // every key moves the search's deadline: one search for a burst of typing
        let t0 = Instant::now();
        let mut t = Timers::new();
        for k in 0..5u64 { t.arm(Timer::Search, t0 + Duration::from_millis(k * 100)); }
        assert_eq!(t.deadline(Timer::Search), Some(t0 + Duration::from_millis(400 + 300)));
        assert_eq!(t.fired(Timer::Search.name(), t0 + Duration::from_millis(700)), Some(Timer::Search));
        assert_eq!(t.fired(Timer::Search.name(), t0 + Duration::from_millis(800)), None, "once");
        // a search cancelled (Enter ran it, Escape cleared it) does not run again when its turn comes
        t.arm(Timer::Search, t0);
        t.cancel(Timer::Search);
        assert_eq!(t.fired(Timer::Search.name(), t0 + Duration::from_secs(1)), None);
    }

    #[test]
    fn what_the_search_text_asks_of_the_list() {
        assert_eq!(search_step("  ", None), SearchStep::Nothing);
        assert_eq!(search_step(" invoice ", None), SearchStep::Run("invoice".into()));
        assert_eq!(search_step("invoice", Some("invoice")), SearchStep::Nothing, "the same search does not run twice");
        assert_eq!(search_step("invoice 2", Some("invoice")), SearchStep::Run("invoice 2".into()));
        assert_eq!(search_step("", Some("invoice")), SearchStep::Restore, "emptied: the folder's own list");
    }

    #[test]
    fn avatar_letters_are_word_initials() {
        assert_eq!(super::initials("Robin Ashgrove"), "RA");
        assert_eq!(super::initials("support@example.org"), "SU");
        assert_eq!(super::initials("Robin (work)"), "RW");
        assert_eq!(super::initials(""), "?");
    }

    #[test]
    fn combined_sidebar_icons_are_distinct_and_render_with_stacked_mark() {
        use mdshared_ui::gfx::{Gfx, Painter};
        use std::collections::HashSet;

        let ids = [
            crate::unified::FOLDER_ID,
            crate::unified::UNREAD_FOLDER,
            crate::unified::STARRED_FOLDER,
            crate::shared_mail::ALL_MAIL,
        ];
        let glyphs: HashSet<&str> = ids.iter().map(|id| super::combined_folder_glyph(id)).collect();
        assert_eq!(glyphs.len(), 4, "each combined view has its own distinct glyph");
        for id in ids {
            assert!(super::combined_folder_glyph(id).contains(super::icons::COMBINED_VIEW_MARK),
                "{id} menu/sidebar glyph must include the stacked mark (SG-6)");
        }
        assert!(super::combined_folder_glyph(crate::unified::UNREAD_FOLDER).contains("M11.3 2.3a0.8 0.8"),
            "combined Unread glyph must include the unread dot (SG-6)");

        let mut gfx = Gfx::new();
        for scale in [1.0_f32, 1.5_f32] {
            for dark in [false, true] {
                let pal = super::Colours::new(dark).pal;
                let mut render = |id: &str, code: &str| {
                    let side = (24.0 * scale).ceil() as u32;
                    let mut bmp = mdshared_text::Bitmap::new(side, side);
                    bmp.clear(pal.title);
                    let mut p = Painter::new(&mut bmp, &mut gfx, scale);
                    super::draw_sidebar_folder_icon(&mut p, id, code, 16.0, 12.0, 12.0, pal.muted);
                    bmp.pixels
                };
                let plain_inbox = render("inbox", "\u{E715}");
                let plain_star = render(crate::mail::STARRED, "\u{E734}");
                let all_inboxes = render(crate::unified::FOLDER_ID, "\u{E715}");
                let all_starred = render(crate::unified::STARRED_FOLDER, "\u{E734}");
                let all_unread = render(crate::unified::UNREAD_FOLDER, "\u{E8C3}");
                let all_mail = render(crate::shared_mail::ALL_MAIL, "\u{E119}");
                assert_ne!(all_inboxes, plain_inbox, "combined All inboxes differs from plain Inbox ({scale}x dark={dark})");
                assert_ne!(all_starred, plain_star, "combined Starred differs from plain Starred ({scale}x dark={dark})");
                assert_ne!(all_inboxes, all_unread);
                assert_ne!(all_inboxes, all_mail);
                assert_ne!(all_unread, all_mail);
            }
        }
    }

    #[test]
    fn sidebar_groups_and_folded_list_head_layout_at_smallest_window_and_150_percent_text() {
        use super::{layout, list_head::HeadPart, winmenu::WinMenu, Key, Metrics, Rect, Session, Shell};
        use mdshared_ui::{gfx::{Gfx, Painter}, menu::Menu};

        let prefs_150 = crate::settings::Settings::with_prefs(
            serde_json::Map::from_iter([("fontSize".into(), serde_json::json!("xx-large"))]),
        );
        let mut m150 = Metrics::DEFAULT;
        m150.apply_readability(&prefs_150);
        assert!((m150.text_scale - 1.5).abs() < 1e-6, "xx-large must exercise 150% text scale, got {}", m150.text_scale);

        for dark in [false, true] {
            for m in [Metrics::DEFAULT, m150] {
                let mut sh = Shell::new(true);
                sh.col = super::Colours::new(dark);
                sh.m = m;
                sh.session = Session::Demo { account: 0 };
                sh.accounts = vec![super::Account {
                    name: "Robin Ashgrove".into(),
                    email: "robin@example.com".into(),
                    unread: 23,
                    login: crate::oauth::LoginId::from_entry(&serde_json::json!({"user": "robin@example.com"})),
                    needs_attention: false,
                    demo_index: Some(0),
                }];
                // SG-4: centralized tree_account suppresses Key::Account when sidebarAccountHead is on.
                sh.show_head = true;
                assert!(sh.tree_account().is_none(), "no duplicate account switcher when show_head is on");
                sh.show_head = false;
                assert!(sh.tree_account().is_some());

                // Formatted count "\u{25CF}" (dot style) exercises SG-5 in the grouped folder menu.
                let rows = vec![
                    crate::mail::Folder { id: crate::unified::FOLDER_ID.into(), name: "All inboxes".into(), unread: 39, count: "\u{25CF}".into(), ..Default::default() },
                    crate::mail::Folder { id: crate::unified::UNREAD_FOLDER.into(), name: "Unread".into(), ..Default::default() },
                    crate::mail::Folder { id: crate::unified::STARRED_FOLDER.into(), name: "Starred across accounts".into(), ..Default::default() },
                    crate::mail::Folder { id: crate::shared_mail::ALL_MAIL.into(), name: "All mail".into(), ..Default::default() },
                    crate::mail::Folder { id: "inbox".into(), name: "Inbox".into(), unread: 23, count: "\u{25CF}".into(), ..Default::default() },
                    crate::mail::Folder { id: "projects".into(), name: "Projects".into(), ..Default::default() },
                ];
                let tags = vec![crate::mail::Tag { id: "work".into(), name: "Work".into(), ..Default::default() }];
                sh.tree.set_combined_cross_account(false);
                sh.tree.set_account(sh.tree_account());
                sh.tree.sync(&rows, &tags, |f| f.id.starts_with("__") || f.id == "inbox");
                sh.open = Some(crate::unified::STARRED_FOLDER.into());
                assert_eq!(sh.list_title(), "Starred across accounts");
                assert_eq!(sh.tree.sidebar_label(&Key::Folder(crate::unified::STARRED_FOLDER.into())), "Starred");

                // Combined views and Account row are not mail drop targets; regular folders are.
                assert!(sh.drop_target_for(&Key::Folder(crate::unified::FOLDER_ID.into())).is_none());
                assert!(sh.drop_target_for(&Key::Folder(crate::unified::STARRED_FOLDER.into())).is_none());
                assert!(sh.drop_target_for(&Key::Account).is_none());
                assert!(sh.drop_target_for(&Key::Folder("projects".into())).is_some());

                // SG-1 / SG-5 / SG-6: folder menu items use scope-aware heading, formatted count, and combined glyph.
                let anchor = Rect::new(60.0, 40.0, 120.0, 32.0);
                let local_menu = Menu::new_marked(sh.build_folder_menu_items(anchor), 0.0, 0.0, false);
                assert_eq!(local_menu.items[0].label, "Combined views");
                assert_eq!(local_menu.items[1].hint, "\u{25CF}", "folder menu must use formatted folder count (SG-5)");
                assert_eq!(local_menu.items[1].icon, super::icons::COMBINED_INBOX, "menu icon must include stacked mark (SG-6)");
                assert_eq!(local_menu.items[2].icon, super::icons::COMBINED_UNREAD, "Unread menu icon must include dot + stacked mark (SG-6)");
                sh.tree.set_combined_cross_account(true);
                let cross_menu = Menu::new_marked(sh.build_folder_menu_items(anchor), 0.0, 0.0, false);
                assert_eq!(cross_menu.items[0].label, "Across accounts");

                // Smallest window (520 x 480): auto-folded strip + folded list head with folder-menu chevron.
                sh.responsive = sh.responsive.resized(520.0);
                assert!(sh.folded());
                let f_folded = sh.layout_frame(520.0, 480.0, &m);
                let strip = layout::strip_parts(f_folded.side, &m);
                assert!(strip.compose.w > 0.0 && strip.items.h > 0.0 && strip.unfold.w > 0.0);
                let head = Rect::new(f_folded.list.x, f_folded.list.y, f_folded.list.w, m.pane_head);
                let mut bmp = mdshared_text::Bitmap::new(520, 480);
                let mut gfx = Gfx::new();
                let mut anim = mdshared_ui::anim::Animator::new();
                bmp.clear(sh.col.pal.page);
                {
                    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                    sh.draw_sidebar(&mut anim, &mut p, &f_folded);
                    sh.draw_list_head(&mut p, head);
                }
                let name_rect = sh.head_rect(HeadPart::Name).expect("list title rect");
                let more_rect = sh.head_rect(HeadPart::More).expect("more button rect");
                assert!(name_rect.right() <= more_rect.x, "folded list title + chevron must not overlap More at 520x480");
                // SG-3: folded list title is a keyboard stop when the folder menu is available.
                assert!(sh.head_stops().contains(&HeadPart::Name), "folded list title must be a keyboard stop (SG-3)");

                // SG-8: render the grouped folder menu in both themes at 100% and 150% text scale.
                let menu_items = sh.build_folder_menu_items(name_rect);
                let mut menu = WinMenu::from(Menu::new_marked(menu_items, name_rect.x, name_rect.bottom() + 2.0, false).around(name_rect).min_width(280.0));
                let before_menu = bmp.pixels.clone();
                {
                    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                    menu.draw(&mut p, &sh.col.pal, Rect::new(0.0, 0.0, 520.0, 480.0), mdshared_ui::menu::Look::default(), false);
                }
                assert_ne!(bmp.pixels, before_menu, "folder menu must paint (dark={dark}, scale={})", m.text_scale);

                // Smallest window (520 x 480) with sidebar temporarily opened via compact_side_open.
                sh.compact_side_open = true;
                assert!(!sh.folded());
                let f_open = sh.layout_frame(520.0, 480.0, &m);
                let parts = sh.side_parts(f_open.side);
                assert!(parts.compose.w > 0.0 && parts.tree.h > 0.0 && parts.fold.w > 0.0);
                let mut bmp_open = mdshared_text::Bitmap::new(520, 480);
                bmp_open.clear(sh.col.pal.page);
                let empty_open = bmp_open.pixels.clone();
                {
                    let mut p = Painter::new(&mut bmp_open, &mut gfx, 1.0);
                    sh.draw_sidebar(&mut anim, &mut p, &f_open);
                    sh.draw_list_head(&mut p, Rect::new(f_open.list.x, f_open.list.y, f_open.list.w, m.pane_head));
                }
                assert_ne!(bmp_open.pixels, empty_open, "open sidebar must paint (dark={dark}, scale={})", m.text_scale);
                assert!(!sh.head_stops().contains(&HeadPart::Name), "unfolded list title is not a folder-menu stop");

                // SG-2: arrow traversal inside the temporarily opened compact sidebar keeps it open;
                // only explicit activation folds it.
                assert!(sh.tree.outline.key(mdshared_ui::outline::Key::Down, 10));
                assert!(sh.compact_side_open, "arrow traversal must not auto-fold compact sidebar (SG-2)");
                assert!(sh.finish_compact_activation(), "explicit activation folds compact sidebar");
                assert!(!sh.compact_side_open);
            }
        }
    }

    #[test]
    fn emptied_live_list_loads_next_page_without_looping() {
        use super::*;
        let c = Arc::new(jmap::Client::fake("https://emptied.example.test", "a", &[], |_| Ok(vec![])));
        let make = |id: &str, src: Option<&str>| {
            let mut m = json!({"id": id, "subject": id, "from": [{"email": format!("{id}@example.test")}], "receivedAt": "2024-06-16T12:00:00Z", "keywords": {}});
            if let Some(s) = src { m["__src"] = json!(s); }
            m
        };
        let mut sh = Shell::new(false);
        sh.session = Session::Live { client: c.clone() };
        sh.view = RailItem::Mail;
        sh.mlist.set_view(600.0);

        // folder, unified view, search, and tag all ask for the next page when emptied while has_more()
        for (filter, src) in [
            (json!({"inMailbox": "mb1"}), None),
            (json!({"unified": true}), Some("acct-a")),
            (json!({"inMailbox": "mb1", "text": "invoice"}), None),
            (json!({"hasKeyword": "$label:blue"}), None),
        ] {
            let load = mail::start_list(filter);
            let page = crate::jmap::ListPage { emails: vec![make("m1", src), make("m2", src)], total: 4, ..Default::default() };
            mail::list_loaded(&c, load.generation, Ok((page, 0))).expect("landed").expect("ok");
            sh.mlist.replace(mail::list_rows());
            sh.rx.auto_more_at = None;
            let ids = vec!["m1".to_string(), "m2".to_string()];
            let revert = mail::revert_for(&ids, "delete");
            mail::remove_local(&ids);
            sh.mlist.rebuild(mail::list_rows());
            assert!(sh.mlist.rows.is_empty() && sh.mlist.fits() && mail::has_more());
            // while the delete write is pending, no page starts and auto_more_at is not poisoned
            assert!(sh.start_short_more().is_none());
            assert_eq!(sh.rx.auto_more_at, None);
            mail::settle(&revert, true);
            let m = sh.start_short_more().expect("emptied list must ask for its next page");
            assert_eq!(m.pos(), 0);
            // a page that brings nothing new must not trigger another request
            let _ = mail::more_loaded(&m, Ok((crate::jmap::ListPage { emails: vec![], total: 2, ..Default::default() }, Default::default())));
            assert!(sh.start_short_more().is_none(), "non-advancing page stops at auto_more_at");
        }

        // a failed page must not be asked for endlessly
        let load = mail::start_list(json!({"inMailbox": "mb2"}));
        let page = crate::jmap::ListPage { emails: vec![make("a1", None)], total: 3, ..Default::default() };
        mail::list_loaded(&c, load.generation, Ok((page, 0))).expect("landed").expect("ok");
        mail::remove_local(&["a1".to_string()]);
        sh.mlist.rebuild(mail::list_rows());
        let m = sh.start_short_more().expect("first try");
        let _ = mail::more_loaded(&m, Err("server error".into()));
        assert!(sh.start_short_more().is_none(), "failed page stops at auto_more_at");

        // after a next page actually arrives, emptying the list a second time loads page 3
        let load = mail::start_list(json!({"inMailbox": "mb3"}));
        let page = crate::jmap::ListPage { emails: vec![make("p1", None)], total: 22, ..Default::default() };
        mail::list_loaded(&c, load.generation, Ok((page, 0))).expect("landed").expect("ok");
        mail::remove_local(&["p1".to_string()]);
        sh.mlist.rebuild(mail::list_rows());
        let m1 = sh.start_short_more().expect("page 2");
        let page2: Vec<_> = (0..20).map(|i| make(&format!("p2_{i}"), None)).collect();
        let page2_ids: Vec<_> = (0..20).map(|i| format!("p2_{i}")).collect();
        let _ = mail::more_loaded(&m1, Ok((crate::jmap::ListPage { emails: page2, total: 21, ..Default::default() }, Default::default())));
        sh.mlist.rebuild(mail::list_rows());
        assert!(!sh.mlist.fits(), "20 rows overflow 600 px");
        assert!(sh.start_short_more().is_none(), "full page does not auto-load, and clears stale auto_more_at");
        assert_eq!(sh.rx.auto_more_at, None);
        mail::remove_local(&page2_ids);
        sh.mlist.rebuild(mail::list_rows());
        let m2 = sh.start_short_more().expect("page 3 after second empty");
        assert_eq!(m2.pos(), 0);
        let _ = mail::more_loaded(&m2, Ok((crate::jmap::ListPage { emails: vec![make("p3", None)], total: 1, ..Default::default() }, Default::default())));

        // a genuinely empty folder asks nothing
        let empty = mail::start_list(json!({"inMailbox": "empty"}));
        mail::list_loaded(&c, empty.generation, Ok((crate::jmap::ListPage { emails: vec![], total: 0, ..Default::default() }, 0))).expect("empty").expect("ok");
        sh.mlist.replace(mail::list_rows());
        assert!(sh.start_short_more().is_none());
        mail::forget_list();
    }
}

#[cfg(windows)]
fn window_hwnd(w: &winit::window::Window) -> Option<isize> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match w.window_handle().ok()?.as_raw() { RawWindowHandle::Win32(h) => Some(h.hwnd.get()), _ => None }
}


fn menu_owns_release(editing: bool, pressed: &mut bool) -> bool {
    let fresh = std::mem::take(pressed);
    !editing || fresh
}

#[test]
fn edit_menu_needs_its_own_press_before_a_pointer_release() {
    let mut pressed = false;
    assert!(!menu_owns_release(true, &mut pressed));
    pressed = true;
    assert!(menu_owns_release(true, &mut pressed));
    assert!(!menu_owns_release(true, &mut pressed));
    assert!(menu_owns_release(false, &mut pressed));
}
